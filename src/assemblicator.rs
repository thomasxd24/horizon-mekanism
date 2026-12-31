//! The formulaic assemblicator (`TileEntityFormulaicAssemblicator`) and the crafting formula
//! (`ItemCraftingFormula`).
//!
//! The assemblicator is a crafting table with storage: a 3×3 grid, 18 input slots, 6 output
//! slots, a formula slot and an energy slot. By hand it crafts what the grid makes (one, or all
//! it can). With an encoded formula in its slot, Fill Grid pulls each ingredient from the inputs
//! into its place, and Auto-Mode keeps refilling the grid and crafts one item every two seconds
//! for 5 J a tick. Encode Formula writes the grid into a blank formula; sneak-using a formula
//! clears it.
//!
//! Matching goes through the game's crafting matcher (`level.recipe_for`), so every crafting
//! recipe works, data-pack ones included. A formula position takes the formula's own item, or any
//! other with which the formula's recipe still matches (`RecipeFormula.isIngredientInPos`). With
//! a formula, the inputs take only such ingredients (`isValidIngredient`), from automation, by
//! hand and from the grid.
//!
//! Stock Control (`stockControl`) keeps two input slots per ingredient the formula uses, in
//! order, and sorts the inputs into them (`buildStockControlMap`, `organizeStock`). Speed and
//! energy upgrades go in two upgrade slots (`recalculateUpgrades`: fewer ticks, more or less
//! energy).
//!
//! "The formula's recipe still matches" is asked as "the matcher finds the formula's recipe": the
//! two differ only for items that fit two recipes at once.

use crate::machine::{self, Stack};
use crate::sides::{self, BlockSides, ItemSlots};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, ClientHost, Compound, Host, HostSide, Identifier, InteractionResult, ItemStack, LevelRef, LevelSide, ModContainer,
    ModEnergyBuffer, RecipeInput, Registrar, ServerHost, Tag, Text,
};
use std::sync::{Arc, OnceLock};

pub const ID: &str = "mekanism:formulaic_assemblicator";
pub const FORMULA_ITEM: &str = "mekanism:crafting_formula";
/// The formula's ingredients, by position (`FormulaComponent`).
pub const COMPONENT: &str = "mekanism:formula";
/// `usage.formulaicAssemblicator`.
pub fn usage() -> u32 {
    crate::config::usage::FORMULAIC_ASSEMBLICATOR.get() as u32
}
/// `BASE_TICKS_REQUIRED`.
pub const TICKS: i32 = 40;

pub const FORMULA: usize = 0;
pub const INPUTS: std::ops::Range<usize> = 1..19;
pub const GRID: std::ops::Range<usize> = 19..28;
pub const OUTPUTS: std::ops::Range<usize> = 28..34;
pub const ENERGY_SLOT: usize = 34;
/// Upgrades (speed, energy).
pub const UPGRADES: [usize; 2] = [35, 36];
pub const SLOTS: usize = 37;

/// Menu buttons.
const ENCODE: i32 = 0;
const CRAFT_ONE: i32 = 1;
const CRAFT_ALL: i32 = 2;
const FILL_EMPTY: i32 = 3;
const AUTO: i32 = 4;
const STOCK: i32 = 5;

/// Menu data: auto, has a recipe, operating ticks, has a formula, energy (4), ticks required,
/// capacity (2), stock control, the grid positions to mark (`checkValidity`), flags, then the side
/// config.
const D_TICKS: usize = 8;
const D_CAPACITY: usize = 9;
const D_STOCK: usize = 11;
const D_WRONG: usize = 12;
const D_FLAGS: usize = 13;
/// `usedEnergy`; the buffer can't pay a tick of a craft (`WarningType.NOT_ENOUGH_ENERGY`).
const USED: i32 = 1;
const STARVED: i32 = 2;
const SIDE_DATA: usize = 14;
pub(crate) const DATA: usize = SIDE_DATA + sides::MENU_SLOTS;

/// `MekanismLang.INVALID`.
const INVALID_KEY: &str = "tooltip.mekanism.invalid";

struct FormulaComponent;
impl mod_api::Component for FormulaComponent {
    type Value = Tag;
    fn id(&self) -> &str {
        COMPONENT
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

/// What a formula lays in the grid, one of each (`FormulaComponent.inventory`).
pub type Formula = [Option<ItemStack>; 9];

/// Whether a formula's component says its recipe is gone (`FormulaComponent.invalid`).
fn invalid(tag: &Tag) -> bool {
    matches!(tag, Tag::Compound(c) if matches!(c.get(&"invalid".into()), Some(Tag::Byte(b)) if *b != 0))
}

/// The component's nine item tags, unless it is empty: `{items, invalid}`, or a bare list of ids
/// from before formulas kept their items' components.
fn item_tags(tag: &Tag) -> Option<Vec<Compound>> {
    let list = match tag {
        Tag::List(list) => list,
        Tag::Compound(c) => match c.get(&"items".into()) {
            Some(Tag::List(list)) => list,
            _ => return None,
        },
        _ => return None,
    };
    let items: Vec<Compound> = list
        .iter()
        .map(|t| match t {
            Tag::Compound(c) => c.clone(),
            Tag::String(s) if !s.to_string_lossy().is_empty() => {
                let mut c = Compound::new();
                c.insert("id".into(), Tag::String(s.clone()));
                c
            }
            _ => Compound::new(),
        })
        .collect();
    (items.len() == 9 && items.iter().any(|c| !c.is_empty())).then_some(items)
}

/// What a formula's component lists.
pub fn read_formula(host: &dyn Host, tag: &Tag) -> Option<Formula> {
    let items = item_tags(tag)?;
    Some(std::array::from_fn(|i| {
        let mut c = items[i].clone();
        if c.is_empty() {
            return None;
        }
        c.insert("count".into(), Tag::Int(1));
        ItemStack::from_nbt(host, &c)
    }))
}

/// A formula's component: `ItemResource`s (an item and its components, `{}` for none).
fn formula_tag(host: &dyn Host, f: &Formula) -> Option<Tag> {
    let mut items = Vec::new();
    for s in f {
        items.push(Tag::Compound(match s {
            Some(s) => {
                let mut c = s.with_count(1).to_nbt(host)?;
                c.remove(&"count".into());
                c
            }
            None => Compound::new(),
        }));
    }
    Some(with_state(Tag::List(items), false))
}

/// A component of `items` that is invalid or not.
pub(crate) fn with_state(items: Tag, invalid: bool) -> Tag {
    let mut c = Compound::new();
    c.insert("items".into(), items);
    c.insert("invalid".into(), Tag::Byte(i8::from(invalid)));
    Tag::Compound(c)
}

/// `FormulaComponent.asInvalid`.
fn as_invalid(tag: &Tag) -> Tag {
    let items = match tag {
        Tag::Compound(c) => c.get(&"items".into()).cloned(),
        list => Some(list.clone()),
    };
    with_state(items.unwrap_or_else(|| Tag::List(Vec::new())), true)
}

/// A formula whose recipe is there (`RecipeFormula`).
struct Loaded {
    items: Formula,
    recipe: Identifier,
    /// What was asked before: a position, an item, and whether the recipe takes it there.
    known: std::sync::Mutex<Vec<(usize, ItemStack, bool)>>,
}

/// How many answers a formula keeps.
const KNOWN: usize = 2_048;

/// The formulas looked up since the recipes were last loaded: the formula item, and its recipe if
/// there is one.
static LOADED: std::sync::Mutex<Vec<(ItemStack, Option<Arc<Loaded>>)>> = std::sync::Mutex::new(Vec::new());

/// Recipes or tags were loaded anew (`flushTagAndRecipeCaches`).
pub fn recipes_changed() {
    LOADED.lock().unwrap().clear();
}

/// The crafting recipe nine slots make: its name, output and what stays behind.
fn recipe_of(host: &dyn Host, level: LevelRef, slots: Vec<Option<ItemStack>>) -> Option<mod_api::RecipeMatch> {
    let id = Identifier::parse("minecraft:crafting").ok()?;
    level.recipe_for(host, &id, &RecipeInput::Crafting { width: 3, height: 3, slots }).ok()?
}

/// The formula in `slot` (`checkFormula`): none for a blank or invalid one, and `Some(None)` when
/// its recipe is gone.
fn loaded(host: &dyn Host, level: LevelRef, slot: &Option<ItemStack>) -> Option<Option<Arc<Loaded>>> {
    let stack = slot.as_ref()?;
    let tag = stack.get(&FormulaComponent).filter(|t| !invalid(t) && item_tags(t).is_some())?;
    if let Some((_, l)) = LOADED.lock().unwrap().iter().find(|(s, _)| s.stacks_with(stack)) {
        return Some(l.clone());
    }
    let found = read_formula(host, &tag).and_then(|items| {
        let recipe = recipe_of(host, level, items.to_vec())?.recipe;
        Some(Arc::new(Loaded { items, recipe, known: std::sync::Mutex::new(Vec::new()) }))
    });
    let mut all = LOADED.lock().unwrap();
    if all.len() >= 256 {
        all.remove(0);
    }
    all.push((stack.with_count(1), found.clone()));
    Some(found)
}

impl Loaded {
    /// `isIngredientInPos`: whether position `i` takes `stack`.
    fn takes_at(&self, host: &dyn Host, level: LevelRef, i: usize, stack: &ItemStack) -> bool {
        let Some(own) = &self.items[i] else { return false };
        if own.stacks_with(stack) {
            return true;
        }
        if let Some((_, _, ok)) = self.known.lock().unwrap().iter().find(|(k, s, _)| *k == i && s.stacks_with(stack)) {
            return *ok;
        }
        let mut with = self.items.to_vec();
        with[i] = Some(stack.with_count(1));
        let ok = recipe_of(host, level, with).is_some_and(|m| m.recipe == self.recipe);
        let mut known = self.known.lock().unwrap();
        if known.len() >= KNOWN {
            known.clear();
        }
        known.push((i, stack.with_count(1), ok));
        ok
    }

    /// Whether position `i` holds what it should: an empty one nothing.
    fn right_at(&self, host: &dyn Host, level: LevelRef, i: usize, held: &Option<ItemStack>) -> bool {
        match held {
            Some(s) => self.takes_at(host, level, i, s),
            None => self.items[i].is_none(),
        }
    }

    /// `isValidIngredient`: whether some position takes `stack`.
    fn uses(&self, host: &dyn Host, level: LevelRef, stack: &ItemStack) -> bool {
        self.items.iter().flatten().any(|own| own.stacks_with(stack)) || (0..9).any(|i| self.takes_at(host, level, i, stack))
    }

    /// `stockControlMap`: what each input slot is kept for.
    fn stock(&self) -> Vec<Option<ItemStack>> {
        let mut kinds: Vec<&ItemStack> = Vec::new();
        let uses: Vec<Option<usize>> = self
            .items
            .iter()
            .map(|s| {
                let s = s.as_ref()?;
                Some(kinds.iter().position(|k| k.stacks_with(s)).unwrap_or_else(|| {
                    kinds.push(s);
                    kinds.len() - 1
                }))
            })
            .collect();
        stock_map(&uses).into_iter().map(|k| k.map(|k| kinds[k].clone())).collect()
    }
}

/// What the inputs take: anything without a formula; with one its ingredients, and with stock
/// control only a slot's own item in the slots kept for one.
struct Rule<'a> {
    host: &'a dyn Host,
    level: LevelRef,
    formula: Option<&'a Loaded>,
    stock: Option<Vec<Option<ItemStack>>>,
}

impl<'a> Rule<'a> {
    fn new(host: &'a dyn Host, level: LevelRef, formula: Option<&'a Loaded>, stock: bool) -> Self {
        Self { host, level, formula, stock: formula.filter(|_| stock).map(Loaded::stock) }
    }

    fn takes(&self, slot: usize, stack: &ItemStack) -> bool {
        let Some(f) = self.formula else { return true };
        if let Some(Some(own)) = self.stock.as_ref().and_then(|m| m.get(slot - INPUTS.start)) {
            return own.stacks_with(stack);
        }
        f.uses(self.host, self.level, stack)
    }
}

/// `buildStockControlMap`: two input slots per use of each kind of ingredient, in the formula's
/// order of first appearance; the rest uncontrolled.
pub fn stock_map(uses: &[Option<usize>]) -> Vec<Option<usize>> {
    let mut order: Vec<(usize, usize)> = Vec::new();
    for kind in uses.iter().flatten() {
        match order.iter_mut().find(|(x, _)| x == kind) {
            Some((_, n)) => *n += 1,
            None => order.push((*kind, 1)),
        }
    }
    let mut map: Vec<Option<usize>> = order.into_iter().flat_map(|(kind, n)| std::iter::repeat_n(Some(kind), 2 * n)).collect();
    map.resize(INPUTS.len(), None);
    map
}

/// What a slot holds: its kind, how many, and how many a slot takes of it.
type Held = Option<(usize, u32, u32)>;

/// `organizeStock`: what each input slot holds after sorting `held` into the controlled slots,
/// then the uncontrolled ones (as a kind and count). `None` when something wouldn't fit.
pub fn organize(map: &[Option<usize>], held: &[Held]) -> Option<Vec<Option<(usize, u32)>>> {
    // Totals by kind, in order of appearance.
    let mut totals: Vec<(usize, u32, u32)> = Vec::new();
    for (kind, n, max) in held.iter().flatten() {
        match totals.iter_mut().find(|t| t.0 == *kind) {
            Some(t) => t.1 += n,
            None => totals.push((*kind, *n, *max)),
        }
    }
    let mut out: Vec<Option<(usize, u32)>> = vec![None; map.len()];
    let mut empty: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for (i, want) in map.iter().enumerate() {
        let Some(want) = want else {
            empty.push_front(i);
            continue;
        };
        match totals.iter_mut().find(|t| t.0 == *want && t.1 > 0) {
            Some(t) => {
                let n = t.1.min(t.2);
                t.1 -= n;
                out[i] = Some((t.0, n));
            }
            None => empty.push_back(i),
        }
    }
    for t in totals.iter_mut() {
        while t.1 > 0 {
            let i = empty.pop_front()?;
            let n = t.1.min(t.2);
            t.1 -= n;
            out[i] = Some((t.0, n));
        }
    }
    Some(out)
}

/// The insert rule for automation (`InputInventorySlot`'s validator).
fn accepts(host: &mut dyn ServerHost, at: mod_api::BlockSide, slot: usize, resource: &mod_api::ItemResource) -> bool {
    let Some(stack) = resource.to_stack(1) else { return false };
    if !INPUTS.contains(&slot) {
        return slot != FORMULA || stack.item().id(&*host) == FORMULA_ITEM;
    }
    input_takes(&*host, at.level, at.pos, slot, &stack)
}

/// Whether input slot `slot` of the assemblicator at `pos` takes `stack`.
fn input_takes(host: &dyn Host, level: LevelRef, pos: [i32; 3], slot: usize, stack: &ItemStack) -> bool {
    let Some(entity) = host.block_entity(level, pos) else { return true };
    let formula = loaded(host, level, &entity.item_slot(host, FORMULA as u32).ok().flatten()).flatten();
    let stock = formula.is_some() && entity.data(host).is_some_and(|nbt| flag(&nbt, "stock"));
    Rule::new(host, level, formula.as_deref(), stock).takes(slot, stack)
}

/// The same rules in the screen, and only upgrades in the upgrade slots.
struct AsmSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for AsmSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container != mod_api::MenuContainer::Main {
            return;
        }
        let id = event.stack.item().id(host);
        match event.slot {
            FORMULA => event.may_place &= id == FORMULA_ITEM,
            i if UPGRADES.contains(&i) => {
                crate::upgrade_install::slot_rule(host, "formulaic_assemblicator", UPGRADES, event);
            }
            i if INPUTS.contains(&i) => {
                // A client's guess: the server knows the recipes.
                if let (Some(pos), Some(level)) = (event.context.pos, host.level(host.dimension())) {
                    event.may_place &= input_takes(host, level, pos, i, event.stack);
                }
            }
            // `FormulaicCraftingSlot`: closed to hands while Auto-Mode fills it.
            i if GRID.contains(&i) => {
                let entity = event.context.pos.zip(host.level(host.dimension())).and_then(|(pos, level)| host.block_entity(level, pos));
                event.may_place &= !entity.and_then(|e| e.data(host)).is_some_and(|nbt| flag(&nbt, "auto"));
            }
            i if OUTPUTS.contains(&i) => event.may_place = false,
            _ => {}
        }
    }
}

/// The most any upgrades make the buffer hold.
fn max_capacity() -> i64 {
    (0..=crate::energy::MAX_UPGRADES)
        .flat_map(|speed| (0..=crate::energy::MAX_UPGRADES).map(move |energy| crate::energy::Upgrades { speed, energy, ..Default::default() }))
        .map(|u| crate::energy::max_energy(usage(), TICKS as u32, 1, &u))
        .max()
        .unwrap_or(0)
}

/// What the grid crafts now: the output and what stays behind. With a formula only its recipe
/// counts, wherever in the grid it lies (`recalculateRecipe`).
fn craft_result(host: &dyn Host, level: LevelRef, items: &[Option<ItemStack>], formula: Option<&Loaded>) -> Option<(ItemStack, Vec<Option<ItemStack>>)> {
    let slots: Vec<Option<ItemStack>> = items[GRID].iter().map(|s| s.as_ref().map(|s| s.with_count(1))).collect();
    if slots.iter().all(Option::is_none) {
        return None;
    }
    let found = recipe_of(host, level, slots)?;
    formula.is_none_or(|f| f.recipe == found.recipe).then_some((found.output, found.remainders))
}

fn max_of(host: &dyn Host, stack: &ItemStack) -> u32 {
    host.max_stack_size(stack.item()).unwrap_or(64)
}

/// Puts as much of `stack` as fits into the `slots` that take it, stacking first, then empty
/// slots: what's left.
fn insert_into(items: &mut [Option<ItemStack>], slots: std::ops::Range<usize>, stack: &ItemStack, max: u32, takes: impl Fn(usize) -> bool) -> u32 {
    let mut left = stack.count();
    let slots: Vec<usize> = slots.filter(|i| takes(*i)).collect();
    for pass in 0..2 {
        for &i in &slots {
            if left == 0 {
                return 0;
            }
            let room = match &items[i] {
                Some(held) if pass == 0 && held.stacks_with(stack) => max.saturating_sub(held.count()),
                None if pass == 1 => max,
                _ => 0,
            };
            let n = room.min(left);
            if n > 0 {
                machine::put(&mut items[i], &stack.with_count(n));
                left -= n;
            }
        }
    }
    left
}

/// One craft (`doSingleCraft`): the output and the remainders go to the outputs, all or
/// nothing, and each grid slot gives one; a formula then refills the grid.
fn craft_once(host: &dyn Host, level: LevelRef, items: &mut [Option<ItemStack>], rule: &Rule<'_>) -> bool {
    let Some((output, remainders)) = craft_result(host, level, items, rule.formula) else { return false };
    let mut after = items.to_vec();
    if insert_into(&mut after, OUTPUTS, &output, max_of(host, &output), |_| true) > 0 {
        return false;
    }
    for r in remainders.iter().flatten() {
        if r.count() > 0 && insert_into(&mut after, OUTPUTS, r, max_of(host, r), |_| true) > 0 {
            return false;
        }
    }
    for i in GRID {
        machine::take(&mut after[i], 1);
    }
    items.clone_from_slice(&after);
    fill_grid(items, rule);
    true
}

/// `craftSingle`: the grid is filled first when it isn't the formula's recipe.
fn craft_single(host: &dyn Host, level: LevelRef, items: &mut [Option<ItemStack>], rule: &Rule<'_>) -> bool {
    if rule.formula.is_some() && craft_result(host, level, items, rule.formula).is_none() && !fill_grid(items, rule) {
        return false;
    }
    craft_once(host, level, items, rule)
}

/// `moveItemsToGrid`: every grid slot not holding an item its position takes is emptied into
/// the inputs, whole or not at all, and refilled with one from them. False when some position
/// couldn't be put right.
fn fill_grid(items: &mut [Option<ItemStack>], rule: &Rule<'_>) -> bool {
    let Some(f) = rule.formula else { return true };
    let mut ok = true;
    for k in 0..9 {
        let i = GRID.start + k;
        if f.right_at(rule.host, rule.level, k, &items[i]) {
            continue;
        }
        if let Some(held) = items[i].clone() {
            let mut after = items.to_vec();
            if insert_into(&mut after, INPUTS, &held, max_of(rule.host, &held), |j| rule.takes(j, &held)) > 0 {
                ok = false;
                continue;
            }
            after[i] = None;
            items.clone_from_slice(&after);
        }
        let from = INPUTS.clone().find(|j| items[*j].as_ref().is_some_and(|s| f.takes_at(rule.host, rule.level, k, s)));
        let Some(from) = from else {
            // Mekanism also fails a position that should be empty and now is.
            ok = false;
            continue;
        };
        let one = items[from].as_ref().map(|s| s.with_count(1));
        machine::take(&mut items[from], 1);
        items[i] = one;
    }
    ok
}

/// `moveItemsToInput`: what the inputs have room for, of everything in the grid (`force`) or of
/// what the formula doesn't want there.
fn empty_grid(items: &mut [Option<ItemStack>], rule: &Rule<'_>, force: bool) {
    for (k, i) in GRID.enumerate() {
        let Some(held) = items[i].clone() else { continue };
        if !force && rule.formula.is_none_or(|f| f.takes_at(rule.host, rule.level, k, &held)) {
            continue;
        }
        let left = insert_into(items, INPUTS, &held, max_of(rule.host, &held), |j| rule.takes(j, &held));
        machine::take(&mut items[i], held.count() - left);
    }
}

/// Sorts the inputs into the stock control map's slots.
fn organize_inputs(host: &dyn Host, items: &mut [Option<ItemStack>], map: &[Option<ItemStack>]) {
    let mut kinds: Vec<ItemStack> = Vec::new();
    let mut kind = |s: &ItemStack| {
        kinds.iter().position(|k| k.stacks_with(s)).unwrap_or_else(|| {
            kinds.push(s.clone());
            kinds.len() - 1
        })
    };
    let map: Vec<Option<usize>> = map.iter().map(|s| s.as_ref().map(&mut kind)).collect();
    let held: Vec<Held> = items[INPUTS].iter().map(|s| s.as_ref().map(|s| (kind(s), s.count(), max_of(host, s)))).collect();
    let Some(plan) = organize(&map, &held) else { return };
    for (i, p) in INPUTS.zip(plan) {
        items[i] = p.map(|(k, n)| kinds[k].with_count(n));
    }
}

/// The formula and the inputs of each assemblicator with stock control as last sorted: sorted
/// again only once they changed (`needsOrganize`), as sorting moves loose items around.
type Sorted = (Option<ItemStack>, Vec<Option<ItemStack>>);
type At = (String, [i32; 3]);
static SORTED: std::sync::Mutex<Vec<(At, Sorted)>> = std::sync::Mutex::new(Vec::new());

/// Sorts the inputs of the assemblicator at `pos` when they need it.
fn keep_sorted(host: &dyn Host, pos: [i32; 3], items: &mut [Option<ItemStack>], rule: &Rule<'_>) {
    let mut all = SORTED.lock().unwrap();
    let at = all.iter().position(|((d, p), _)| *p == pos && d == host.dimension());
    let Some(map) = &rule.stock else {
        if let Some(at) = at {
            all.swap_remove(at);
        }
        return;
    };
    if at.is_some_and(|at| all[at].1.0 == items[FORMULA] && all[at].1.1 == items[INPUTS]) {
        return;
    }
    organize_inputs(host, items, map);
    let now = (items[FORMULA].clone(), items[INPUTS].to_vec());
    match at {
        Some(at) => all[at].1 = now,
        None => all.push(((host.dimension().to_owned(), pos), now)),
    }
}

fn flag(nbt: &Compound, key: &str) -> bool {
    matches!(nbt.get(&key.into()), Some(Tag::Byte(1)))
}

fn set_flag(nbt: &mut Compound, key: &str, on: bool) {
    nbt.insert(key.into(), Tag::Byte(i8::from(on)));
}

/// Crafts owed to redstone pulses (`pulseOperations`, saved as `pulse`).
const PULSE: &str = "pulse";

fn int(nbt: &Compound, key: &str) -> i32 {
    match nbt.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

static SIDES: OnceLock<Arc<BlockSides>> = OnceLock::new();

struct Assemblicator;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Assemblicator {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Assemblicator {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(SLOTS), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        let upgrades = crate::upgrade_install::tick(&*host, "formulaic_assemblicator", &mut fields.items, UPGRADES, &mut fields.nbt).upgrades();
        crate::upgrade_install::send(host, pos, &mut fields.nbt);
        let ticks_required = crate::energy::ticks_required(TICKS as u32, &upgrades) as i32;
        let capacity = crate::energy::max_energy(usage(), TICKS as u32, 1, &upgrades);
        crate::sides::note_energy_capacity(&mut fields.nbt, capacity);
        let usage = crate::energy::energy_per_tick(usage(), &upgrades);
        let mut stored = crate::power::energy_of(&fields.nbt).clamp(0, capacity);
        crate::machines::charge_from_slot(&*host, &mut fields.items, ENERGY_SLOT, &mut stored, capacity);
        // `checkFormula`: a formula whose recipe is gone turns invalid.
        let found = loaded(&*host, level, &fields.items[FORMULA]);
        if matches!(found, Some(None))
            && let Some(stack) = fields.items[FORMULA].as_mut()
            && let Some(tag) = stack.get(&FormulaComponent)
        {
            let _ = stack.set(&FormulaComponent, as_invalid(&tag));
        }
        let formula = found.flatten();
        let stock = flag(&fields.nbt, "stock");
        let rule = Rule::new(&*host, level, formula.as_deref(), stock);
        keep_sorted(&*host, pos, &mut fields.items, &rule);
        let mut auto = flag(&fields.nbt, "auto");
        if auto && formula.is_none() {
            auto = false;
        }
        let mut ticks = int(&fields.nbt, "operating");
        let mut has_recipe = false;
        // `pulseOperations`: each pulse in PULSE mode owes one craft, kept until it is done.
        let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
        let pulse_mode = crate::redstone::mode(&fields.nbt) == 3;
        let mut pulses = if !pulse_mode { 0 } else { int(&fields.nbt, PULSE) + i32::from(can_function) };
        let running = auto && ((pulse_mode && pulses > 0) || can_function);
        let mut flags = 0;
        if running && formula.is_some() {
            has_recipe = craft_result(&*host, level, &fields.items, rule.formula).is_some() || fill_grid(&mut fields.items, &rule);
            if !has_recipe {
                ticks = 0;
            } else if ticks >= ticks_required {
                if craft_once(&*host, level, &mut fields.items, &rule) {
                    ticks = 0;
                    pulses = (pulses - 1).max(0);
                }
            } else if stored >= usage {
                stored -= usage;
                ticks += 1;
                flags |= USED;
            }
        } else {
            ticks = 0;
        }
        // What only the screen shows: the check mark and the grid's marks.
        let mut wrong = 0;
        if crate::mb_screen::viewed(host.dimension(), pos) {
            has_recipe = has_recipe || craft_result(&*host, level, &fields.items, rule.formula).is_some();
            if auto && has_recipe && usage > stored {
                flags |= STARVED;
            }
            if let Some(f) = &formula {
                for k in 0..9 {
                    let held = &fields.items[GRID.start + k];
                    if f.items[k].is_some() && !f.right_at(&*host, level, k, held) {
                        wrong |= 1 << k;
                    }
                }
            }
        }
        drop(rule);
        sides::eject_items(host, level, pos, &fields.nbt.clone(), SIDES.get().and_then(|s| s.items.as_deref()).expect("assemblicator slots"), &mut fields.items);
        crate::power::set_energy(&mut fields.nbt, stored);
        set_flag(&mut fields.nbt, "auto", auto);
        fields.nbt.insert("operating".into(), Tag::Int(ticks));
        if pulses != 0 || fields.nbt.contains_key(&PULSE.into()) {
            fields.nbt.insert(PULSE.into(), Tag::Int(pulses));
        }
        let mut d = vec![i32::from(auto), i32::from(has_recipe), ticks, i32::from(formula.is_some())];
        d.extend(crate::mb_screen::split64(stored as u64));
        d.push(ticks_required);
        d.extend(machine::split_data(capacity));
        d.extend([i32::from(stock), wrong, flags]);
        fields.data[..SIDE_DATA].copy_from_slice(&d);
        if let Some(s) = SIDES.get() {
            fields.data[SIDE_DATA..DATA].copy_from_slice(&sides::menu_data(&fields.nbt, s));
        }
        // `TileEntityMekanism.getRedstoneLevel`: the inventory slots' mean fill (upgrades aren't
        // inventory slots).
        let n = fields.items.len().min(UPGRADES[0]);
        let signal = crate::comparator::from_items(&*host, &fields.items[..n]);
        crate::comparator::report(host, level, event.pos, signal);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let mut fields = (*event.entity).clone();
        fields.items.resize(fields.items.len().max(SLOTS), None);
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, UPGRADES, event.context) {
            *event.entity = fields;
            return;
        }
        let formula = loaded(&*host, level, &fields.items[FORMULA]).flatten();
        let auto = flag(&fields.nbt, "auto");
        let rule = Rule::new(&*host, level, formula.as_deref(), flag(&fields.nbt, "stock"));
        match event.context.id {
            // `toggleStockControl`: only with a formula; the next tick sorts.
            STOCK if formula.is_some() => {
                let on = !flag(&fields.nbt, "stock");
                set_flag(&mut fields.nbt, "stock", on);
            }
            ENCODE => {
                // `encodeFormula`: a blank formula and a grid that crafts something.
                let Some(mut stack) = fields.items[FORMULA].clone() else { return };
                if stack.get(&FormulaComponent).is_some_and(|t| item_tags(&t).is_some()) || craft_result(&*host, level, &fields.items, None).is_none() {
                    return;
                }
                let grid: Formula = std::array::from_fn(|k| fields.items[GRID.start + k].clone());
                let Some(tag) = formula_tag(&*host, &grid) else { return };
                if stack.set(&FormulaComponent, tag).is_err() {
                    return;
                }
                fields.items[FORMULA] = Some(stack);
            }
            CRAFT_ONE => {
                craft_single(&*host, level, &mut fields.items, &rule);
            }
            CRAFT_ALL => while craft_single(&*host, level, &mut fields.items, &rule) {},
            FILL_EMPTY if formula.is_some() => {
                fill_grid(&mut fields.items, &rule);
            }
            FILL_EMPTY => empty_grid(&mut fields.items, &rule, true),
            AUTO => {
                if auto {
                    set_flag(&mut fields.nbt, "auto", false);
                    fields.nbt.insert("operating".into(), Tag::Int(0));
                } else if formula.is_some() {
                    empty_grid(&mut fields.items, &rule, false);
                    set_flag(&mut fields.nbt, "auto", true);
                }
            }
            id => {
                let Some(s) = SIDES.get() else { return };
                if !sides::press(&mut fields.nbt, s, id) {
                    return;
                }
            }
        }
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen { width: 176.0, height: 230.0, slots: machine::screen_slots(slot_positions()), inventory_x: 8.0, inventory_y: 148.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_click(&self, host: &dyn ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if let Some(b) = crate::machine_screen::click(&spec(), event.at, event.right) {
            return Some(b);
        }
        if let Some(b) = crate::side_screen::screen_click(host, event, SIDE_DATA, 176.0) {
            return Some(b);
        }
        BUTTONS.iter().find(|(_, r)| crate::mb_screen::inside(event.at, *r)).map(|(id, _)| *id)
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let capacity = machine::join_data(d[D_CAPACITY], d[D_CAPACITY + 1]);
        let stored = crate::mb_screen::join64(&d[4..8]) as i64;
        let redstone = sides::shown_redstone(&d[SIDE_DATA..]);
        event.lines.extend(crate::machine_screen::tooltip(host, &spec(), u32::from(d[D_FLAGS] & USED != 0), stored, capacity, event.at, redstone));
        if crate::machine_screen::window_covers(&spec(), event.at) || !event.lines.is_empty() {
            return;
        }
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let on_off = |b: i32| tr(if b != 0 { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[]);
        let line = match BUTTONS.iter().find(|(_, r)| crate::mb_screen::inside(event.at, *r)).map(|(id, _)| *id) {
            Some(ENCODE) => Some(tr("assemblicator.mekanism.encode_formula", &[])),
            Some(CRAFT_ONE) => Some(tr("assemblicator.mekanism.craft_single", &[])),
            Some(CRAFT_ALL) => Some(tr("assemblicator.mekanism.craft_available", &[])),
            Some(FILL_EMPTY) => Some(tr(if d[3] != 0 { "assemblicator.mekanism.fill" } else { "assemblicator.mekanism.empty" }, &[])),
            Some(AUTO) => Some(tr("assemblicator.mekanism.auto_mode_toggle", &[&on_off(d[0])])),
            Some(STOCK) => Some(tr("assemblicator.mekanism.stock_control", &[&on_off(d[D_STOCK])])),
            _ if d[D_FLAGS] & STARVED != 0 && !crate::gui::warning_tooltip(host, event.at, 176.0, &["no_energy"]).is_empty() => {
                event.lines.extend(crate::gui::warning_tooltip(host, event.at, 176.0, &["no_energy"]));
                None
            }
            _ if crate::mb_screen::inside(event.at, POWER_BAR) => Some(format!(
                "{} / {}",
                crate::mb_screen::joules(crate::mb_screen::join64(&d[4..8])),
                crate::mb_screen::joules(machine::join_data(d[D_CAPACITY], d[D_CAPACITY + 1]).max(0) as u64)
            )),
            _ => None,
        };
        if let Some(l) = line {
            event.lines.push(l);
        }
        crate::side_screen::screen_tooltip(host, event, SIDE_DATA, 176.0);
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let positions = slot_positions();
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 230.0], &positions, slot_kind, [8.0, 148.0]);
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let capacity = machine::join_data(d[D_CAPACITY], d[D_CAPACITY + 1]).max(1);
        let energy = (crate::mb_screen::join64(&d[4..8]) as f64 / capacity as f64) as f32;
        crate::gui::power_bar(draw, at(POWER_BAR), energy);
        if d[D_FLAGS] & STARVED != 0 {
            crate::gui::bar_warning(draw, at(POWER_BAR), energy);
        }
        // What the formula wants where the grid doesn't hold it (`checkValidity`), under the
        // slot's own item.
        let slot = |i: usize| host.local_player().and_then(|p| p.container_menu(host)).and_then(|m| m.slot(host, i)).flatten();
        let formula = slot(FORMULA).and_then(|s| s.get(&FormulaComponent));
        if d[D_WRONG] != 0
            && let Some(f) = formula.as_ref().and_then(|t| read_formula(host, t))
        {
            for (k, item) in f.iter().enumerate().filter(|(k, _)| d[D_WRONG] & (1 << k) != 0) {
                if let (Some([x, y]), Some(item)) = (positions[GRID.start + k], item) {
                    draw.fill([ox + x, oy + y, 16.0, 16.0], WRONG);
                    draw.item_stack(item, [ox + x, oy + y], 16.0);
                }
            }
        }
        let blank = slot(FORMULA).is_some_and(|s| s.item().id(host) == FORMULA_ITEM) && formula.is_none_or(|t| item_tags(&t).is_none());
        // `GuiSlot(SlotType.OUTPUT)` behind the six outputs.
        crate::gui::slot_area(draw, at([115.0, 16.0, 36.0, 54.0]), crate::gui::SlotKind::Output);
        // `ProgressType.TALL_RIGHT` (20 × 15) at 86,43.
        let progress = (d[2] as f32 / d[D_TICKS].max(1) as f32).clamp(0.0, 1.0);
        let bar = at([86.0, 43.0, 20.0, 15.0]);
        crate::gui::hover(bar, crate::gui::Tip::Progress(progress));
        draw.sprite("mekanism:progress/tall_right/empty", [0.0, 0.0, 20.0, 15.0], bar, None);
        let w = (20.0 * progress).round();
        if w > 0.0 {
            draw.sprite("mekanism:progress/tall_right/full", [0.0, 0.0, w, 15.0], [bar[0], bar[1], w, 15.0], None);
        }
        // The recipe check (`GuiSlot` at 88,22 with `SlotOverlay.CHECK` or `X`).
        let mark = at([88.0, 22.0, 18.0, 18.0]);
        crate::gui::slot_frame(draw, [mark[0] + 1.0, mark[1] + 1.0], crate::gui::SlotKind::Normal);
        let overlay = if d[1] != 0 { "mekanism:slot/overlay/check" } else { "mekanism:slot/overlay/x" };
        draw.sprite(overlay, [0.0, 0.0, 18.0, 18.0], mark, None);
        let auto = d[0] != 0;
        let has_formula = d[3] != 0;
        for (id, r) in BUTTONS {
            let (icon, enabled) = match id {
                ENCODE => ("mekanism:button/encode_formula", !auto && d[1] != 0 && !has_formula && blank),
                CRAFT_ONE => ("mekanism:button/craft_single", !auto && d[1] != 0),
                CRAFT_ALL => ("mekanism:button/craft_available", !auto && d[1] != 0),
                // `ToggleButton(empty, fill)`: fill while it has a formula.
                FILL_EMPTY => (if has_formula { "mekanism:button/fill" } else { "mekanism:button/empty" }, !auto),
                STOCK => ("mekanism:button/stock_control", has_formula),
                _ => ("mekanism:button/auto_toggle", has_formula),
            };
            crate::gui::image_button(draw, at(r), icon, enabled);
        }
        crate::machine_screen::draw(host, spec(), draw, event.origin, sides::shown_redstone(&d[SIDE_DATA..]));
        if d[D_FLAGS] & STARVED != 0 {
            crate::gui::warning_tab(draw, event.origin, 176.0, &["no_energy"]);
        }
        crate::side_screen::screen_draw(host, event, SIDE_DATA, 176.0);
    }
}

/// `GuiSlot.INVALID_SLOT_COLOR`: `EnumColor.DARK_RED` at 80%.
const WRONG: u32 = 0xCC_C9_07_1F;
const POWER_BAR: [f32; 4] = [159.0, 15.0, 6.0, 54.0];
const BUTTONS: [(i32, [f32; 4]); 6] = [
    (ENCODE, [7.0, 45.0, 14.0, 14.0]),
    (STOCK, [26.0, 75.0, 16.0, 16.0]),
    (FILL_EMPTY, [44.0, 75.0, 16.0, 16.0]),
    (CRAFT_ONE, [71.0, 75.0, 16.0, 16.0]),
    (CRAFT_ALL, [89.0, 75.0, 16.0, 16.0]),
    (AUTO, [107.0, 75.0, 16.0, 16.0]),
];

/// Mekanism's slot positions, by slot index.
fn slot_positions() -> Vec<Option<[f32; 2]>> {
    let mut p = vec![None; SLOTS];
    p[FORMULA] = Some([6.0, 26.0]);
    for (k, i) in INPUTS.enumerate() {
        p[i] = Some([8.0 + 18.0 * (k % 9) as f32, 98.0 + 18.0 * (k / 9) as f32]);
    }
    for (k, i) in GRID.enumerate() {
        p[i] = Some([26.0 + 18.0 * (k % 3) as f32, 17.0 + 18.0 * (k / 3) as f32]);
    }
    for (k, i) in OUTPUTS.enumerate() {
        p[i] = Some([116.0 + 18.0 * (k % 2) as f32, 17.0 + 18.0 * (k / 2) as f32]);
    }
    p[ENERGY_SLOT] = Some([152.0, 76.0]);
    // The upgrades live in the upgrade window, so their real slots sit off the screen.
    p[UPGRADES[0]] = Some([-10_000.0, -10_000.0]);
    p[UPGRADES[1]] = Some([-10_000.0, -10_000.0]);
    p
}

/// The machine frame: title, inventory label at 136, energy tab, upgrade window, redstone and
/// security tabs.
fn spec() -> crate::machine_screen::Spec {
    crate::machine_screen::Spec { id: "formulaic_assemblicator", base_usage: usage(), upgrades: UPGRADES, width: 176.0, height: 230.0, title_y: 6.0, inventory_label: [8.0, 136.0], energy_tab: true, redstone: true, title_span: None }
}

fn slot_kind(i: usize) -> crate::gui::SlotKind {
    use crate::gui::SlotKind;
    match i {
        FORMULA => SlotKind::Extra,
        i if UPGRADES.contains(&i) => SlotKind::Extra,
        ENERGY_SLOT => SlotKind::Power,
        i if INPUTS.contains(&i) => SlotKind::Input,
        i if OUTPUTS.contains(&i) => SlotKind::Output,
        _ => SlotKind::Normal,
    }
}

/// The crafting formula: sneak-use clears it, its name says Encoded or Invalid, its tooltip lists
/// the ingredients.
struct FormulaItem;

#[mod_api::horizon_part]
impl mod_api::ItemPart for FormulaItem {
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.entity().is_crouching(&*host) != Some(true) {
            return None;
        }
        let mut stack = event.stack.clone();
        stack.remove(&FormulaComponent);
        let living = host.living(player.entity())?;
        let _ = living.set_hand_item(host, event.hand, Some(stack));
        Some(InteractionResult::SuccessServer)
    }

    fn item_name(&self, _: &dyn Host, event: &mut mod_api::ItemNameEvent<'_>) {
        if let Some(tag) = event.stack.get(&FormulaComponent).filter(|t| item_tags(t).is_some()) {
            let (key, color) = if invalid(&tag) { (INVALID_KEY, "#C9071F") } else { ("crafting_formula.mekanism.encoded", "#59C15F") };
            let state = crate::mek_build::colored(Text::translate(key, vec![]), color);
            *event.name = Some(Text::translate("item.mekanism.crafting_formula", vec![]).append(Text::literal(" ")).append(state));
        }
    }

    fn tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::TooltipEvent<'_>) {
        let Some(f) = event.stack.get(&FormulaComponent).and_then(|t| read_formula(host, &t)) else { return };
        // `EnumColor.GRAY`, both.
        event.lines.push((Text::translate("crafting_formula.mekanism.ingredients", vec![]), 0xFF_CF_CF_CF));
        let mut counts: Vec<(&ItemStack, u32)> = Vec::new();
        for s in f.iter().flatten() {
            match counts.iter_mut().find(|(i, _)| i.stacks_with(s)) {
                Some((_, n)) => *n += 1,
                None => counts.push((s, 1)),
            }
        }
        for (s, n) in counts {
            let name = host.hover_name_text(s).ok().and_then(|t| host.text_string(&t).ok()).unwrap_or_default();
            event.lines.push((Text::literal(format!("- {name} ({n})")), 0xFF_CF_CF_CF));
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    let layout = ItemSlots { inputs: INPUTS.collect(), outputs: OUTPUTS.collect(), energy: ENERGY_SLOT, extra: Some(FORMULA), pair: false, ..Default::default() };
    let (inputs, outputs) = sides::container_slots(&layout);
    let all: Vec<usize> = (0..ENERGY_SLOT + 1).collect();
    r.block_container(&block, ModContainer { slots: SLOTS, faces: std::array::from_fn(|_| all.clone()), inputs, outputs, menu: Some(ID.to_owned()), ..Default::default() });
    let most = crate::energy::clamp_i32(max_capacity());
    r.block_energy(&block, ModEnergyBuffer { capacity: most, max_insert: most, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() });
    let be = r.block_entity_type(&crate::mek_id("formulaic_assemblicator")).blocks(&[ID]).build();
    let items = sides::provide_with_rule(r, block, &be, layout, crate::machines::charges, Some(accepts));
    r.menu_part(ID, AsmSlots);
    let _ = SIDES.set(Arc::new(BlockSides { items: Some(items), chem: None, fluid: None, energy: true, qe: false }));
    r.block_entity_part(&be, Assemblicator).expect("mekanism formulaic assemblicator type");
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
    let formula = r.item_key(FORMULA_ITEM);
    r.item_part(formula, FormulaItem);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slots_lie_in_the_panel() {
        crate::gui::assert_slots_inside("formulaic_assemblicator", [176.0, 230.0], 148.0, &slot_positions());
    }

    #[test]
    fn formulas_keep_their_items_and_old_lists_are_read() {
        let old = Tag::List((0..9).map(|i| Tag::String(if i == 4 { "minecraft:oak_log" } else { "" }.into())).collect());
        let items = item_tags(&old).unwrap();
        assert!(items[0].is_empty());
        assert_eq!(items[4].get(&"id".into()), Some(&Tag::String("minecraft:oak_log".into())));
        assert!(!invalid(&old));
        let gone = as_invalid(&old);
        assert!(invalid(&gone));
        assert_eq!(item_tags(&gone).unwrap(), items);
        assert_eq!(as_invalid(&gone), gone);
        assert!(!invalid(&with_state(old, false)));
        assert!(item_tags(&with_state(Tag::List(vec![Tag::Compound(Compound::new()); 9]), false)).is_none(), "nothing in it: blank");
        let lang = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/mekanism/lang/en_us.json")).unwrap();
        assert!(lang.contains(&format!("\"{INVALID_KEY}\"")));
    }

    #[test]
    fn the_slots_are_mekanisms() {
        let p = slot_positions();
        assert_eq!(p.len(), SLOTS);
        assert!(p.iter().all(Option::is_some));
        assert_eq!(p[GRID.start], Some([26.0, 17.0]));
        assert_eq!(p[INPUTS.end - 1], Some([152.0, 116.0]));
        assert_eq!(p[OUTPUTS.end - 1], Some([134.0, 53.0]));
        const { assert!(DATA < 200) };
    }

    #[test]
    fn stock_control_keeps_two_slots_per_use_and_sorts_into_them() {
        let (a, b, c) = (0, 1, 2);
        let map = stock_map(&[Some(a), Some(b), Some(a), None, None, None, None, None, None]);
        assert_eq!(map.len(), 18);
        assert_eq!(&map[..6], &[Some(a), Some(a), Some(a), Some(a), Some(b), Some(b)]);
        assert!(map[6..].iter().all(Option::is_none));
        let mut held = vec![None; 18];
        held[10] = Some((b, 70, 64));
        held[3] = Some((c, 5, 64));
        held[0] = Some((a, 10, 64));
        let plan = organize(&map, &held).unwrap();
        assert_eq!(plan[0], Some((a, 10)));
        assert_eq!(plan[1], None, "no more a");
        assert_eq!((plan[4], plan[5]), (Some((b, 64)), Some((b, 6))));
        // c goes to the uncontrolled slots, the last first (`addFirst`).
        assert_eq!(plan[17], Some((c, 5)));
        assert_eq!(plan.iter().flatten().map(|(_, n)| n).sum::<u32>(), 10 + 70 + 5);
    }

    #[test]
    fn upgrades_speed_it_up_and_grow_the_buffer() {
        let none = crate::energy::Upgrades::default();
        assert_eq!(crate::energy::ticks_required(TICKS as u32, &none), 40);
        assert_eq!(crate::energy::max_energy(usage(), TICKS as u32, 1, &none), 200);
        let fast = crate::energy::Upgrades { speed: 8, ..Default::default() };
        assert_eq!(crate::energy::ticks_required(TICKS as u32, &fast), 4);
        assert!(max_capacity() >= crate::energy::max_energy(usage(), TICKS as u32, 1, &fast));
    }
}
