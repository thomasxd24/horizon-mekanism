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
//! recipe works, data-pack ones included. A formula position takes any item the recipe takes
//! there (`RecipeFormula.isValidFormulaSlot`): the formula's own item, or one sharing a tag with
//! it that still makes the same output. With a formula, the inputs take only such ingredients
//! (`isValidIngredient`), from automation and by hand.
//!
//! Stock Control (`stockControl`) keeps two input slots per ingredient the formula uses, in
//! order, and sorts the inputs into them (`buildStockControlMap`, `organizeStock`). Speed and
//! energy upgrades go in two upgrade slots (`recalculateUpgrades`: fewer ticks, more or less
//! energy).
//!
//! Adapted: alternative ingredients are looked for among the members of the formula items' own
//! tags (Mekanism asks the recipe's ingredient directly); upgrades go in two slots on the
//! screen, not an upgrade tab.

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
/// capacity (2), stock control, then the side config.
const D_TICKS: usize = 8;
const D_CAPACITY: usize = 9;
const D_STOCK: usize = 11;
const SIDE_DATA: usize = 12;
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

/// A formula: the item id at each grid position ("" for none).
pub type Formula = [String; 9];

/// The formula `stack` encodes, if any.
pub fn formula_of(stack: &ItemStack) -> Option<Formula> {
    read_formula(&stack.get(&FormulaComponent)?).filter(|(_, state)| *state != FormulaState::Invalid).map(|(f, _)| f)
}

/// What a formula's component says of its recipe (`FormulaComponent.invalid`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaState {
    /// A plain list: its items alone (without their components) weren't seen to make anything,
    /// or it is from before that was noted. Never turned invalid.
    Plain,
    /// Its items made something when it was encoded: once they don't, it is invalid.
    Checked,
    /// The recipe is gone: the assemblicator ignores it.
    Invalid,
}

/// The component's items and state: a list of ids, or `{items, invalid}`.
pub fn read_formula(tag: &Tag) -> Option<(Formula, FormulaState)> {
    let (list, state) = match tag {
        Tag::List(list) => (list, FormulaState::Plain),
        Tag::Compound(c) => {
            let Some(Tag::List(list)) = c.get(&"items".into()) else { return None };
            let invalid = matches!(c.get(&"invalid".into()), Some(Tag::Byte(b)) if *b != 0);
            (list, if invalid { FormulaState::Invalid } else { FormulaState::Checked })
        }
        _ => return None,
    };
    let ids: Vec<String> = list
        .iter()
        .map(|t| match t {
            Tag::String(s) => s.to_string_lossy(),
            _ => String::new(),
        })
        .collect();
    let f: Formula = ids.try_into().ok()?;
    f.iter().any(|s| !s.is_empty()).then_some((f, state))
}

pub fn formula_tag(f: &Formula, state: FormulaState) -> Tag {
    let items = Tag::List(f.iter().map(|s| Tag::String(s.as_str().into())).collect());
    if state == FormulaState::Plain {
        return items;
    }
    let mut c = Compound::new();
    c.insert("items".into(), items);
    c.insert("invalid".into(), Tag::Byte(i8::from(state == FormulaState::Invalid)));
    Tag::Compound(c)
}

fn id_of(host: &dyn Host, stack: &Option<ItemStack>) -> String {
    stack.as_ref().map(|s| s.item().id(host).to_string()).unwrap_or_default()
}

fn grid_ids(host: &dyn Host, items: &[Option<ItemStack>]) -> Formula {
    std::array::from_fn(|i| id_of(host, &items[GRID.start + i]))
}

/// The items each formula position takes ("" for an empty one): its own, then alternatives.
pub type Accepted = [Vec<String>; 9];

/// Whether the grid holds, at each position, an item the formula takes there
/// (`RecipeFormula.matches`).
pub fn grid_matches(grid: &Formula, ok: &Accepted) -> bool {
    grid.iter().zip(ok).all(|(id, take)| if take.is_empty() { id.is_empty() } else { take.contains(id) })
}

/// Every item some position takes (`isValidIngredient`).
pub fn ingredient_ok(ok: &Accepted, id: &str) -> bool {
    ok.iter().any(|t| t.iter().any(|x| x == id))
}

/// `buildStockControlMap`: two input slots per use of each ingredient, in the formula's order of
/// first appearance; the rest uncontrolled ("").
pub fn stock_map(f: &Formula) -> Vec<String> {
    let mut order: Vec<(&str, usize)> = Vec::new();
    for id in f.iter().filter(|s| !s.is_empty()) {
        match order.iter_mut().find(|(x, _)| x == id) {
            Some((_, n)) => *n += 1,
            None => order.push((id, 1)),
        }
    }
    let mut map: Vec<String> = order.into_iter().flat_map(|(id, n)| std::iter::repeat_n(id.to_owned(), 2 * n)).collect();
    map.resize(INPUTS.len(), String::new());
    map
}

/// `organizeStock`: what each input slot holds after sorting `held` (item, count, stack size)
/// into the controlled slots, then the uncontrolled ones (as the input slot index, count).
/// `None` when something wouldn't fit.
pub fn organize(map: &[String], held: &[(String, u32, u32)]) -> Option<Vec<Option<(usize, u32)>>> {
    // Totals by item, in order of appearance.
    let mut totals: Vec<(String, u32, u32, usize)> = Vec::new();
    for (k, (id, n, max)) in held.iter().enumerate() {
        if id.is_empty() || *n == 0 {
            continue;
        }
        match totals.iter_mut().find(|t| t.0 == *id) {
            Some(t) => t.1 += n,
            None => totals.push((id.clone(), *n, *max, k)),
        }
    }
    let mut out: Vec<Option<(usize, u32)>> = vec![None; map.len()];
    let mut empty: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for (i, want) in map.iter().enumerate() {
        if want.is_empty() {
            empty.push_front(i);
            continue;
        }
        match totals.iter_mut().find(|t| t.0 == *want && t.1 > 0) {
            Some(t) => {
                let n = t.1.min(t.2);
                t.1 -= n;
                out[i] = Some((t.3, n));
            }
            None => empty.push_back(i),
        }
    }
    for t in totals.iter_mut() {
        while t.1 > 0 {
            let i = empty.pop_front()?;
            let n = t.1.min(t.2);
            t.1 -= n;
            out[i] = Some((t.3, n));
        }
    }
    Some(out)
}

thread_local! {
    /// What each formula's positions take, by formula (worked out once: it asks the recipe).
    static ACCEPTED: std::cell::RefCell<std::collections::HashMap<Formula, Accepted>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// What the assemblicator at a position takes in its inputs: its formula's ingredients and its
/// stock control map (read by the insert and menu rules, which can't see the level).
static RULES: std::sync::Mutex<Vec<([i32; 3], Option<Rules>)>> = std::sync::Mutex::new(Vec::new());

/// A formula's accepted items and the stock control map, if on.
type Rules = (Accepted, Option<Vec<String>>);

fn set_rules(pos: [i32; 3], rules: Option<Rules>) {
    let mut all = RULES.lock().unwrap();
    match all.iter_mut().find(|(p, _)| *p == pos) {
        Some(e) => e.1 = rules,
        None => all.push((pos, rules)),
    }
}

/// Whether input slot `slot` of the assemblicator at `pos` takes item `id`.
fn input_takes(pos: [i32; 3], slot: usize, id: &str) -> bool {
    let all = RULES.lock().unwrap();
    let Some((_, Some((ok, stock)))) = all.iter().find(|(p, _)| *p == pos) else { return true };
    if let Some(map) = stock
        && let Some(want) = map.get(slot - INPUTS.start).filter(|w| !w.is_empty())
    {
        return want == id;
    }
    ingredient_ok(ok, id)
}

fn stack_of_id(host: &dyn Host, id: &str) -> Option<ItemStack> {
    let key = host.item_key(&Identifier::parse(id).ok()?)?;
    Some(ItemStack::of(key))
}

fn formula_output(host: &dyn Host, level: LevelRef, stacks: &[Option<ItemStack>]) -> Option<String> {
    let id = Identifier::parse("minecraft:crafting").ok()?;
    let found = level.recipe_for(host, &id, &RecipeInput::Crafting { width: 3, height: 3, slots: stacks.to_vec() }).ok()??;
    Some(found.output.item().id(host))
}

/// Whether formula `f`'s items make something (`RecipeFormula.valid`); true when the game can't
/// tell.
fn makes_something(host: &dyn Host, level: LevelRef, f: &Formula) -> bool {
    let Ok(id) = Identifier::parse("minecraft:crafting") else { return true };
    let slots = f.iter().map(|id| if id.is_empty() { None } else { stack_of_id(host, id) }).collect();
    !matches!(level.recipe_for(host, &id, &RecipeInput::Crafting { width: 3, height: 3, slots }), Ok(None))
}

/// The formulas found valid at each assemblicator: asked once while one stays in
/// (`lastFormulaStack`).
static VALID: std::sync::Mutex<Vec<([i32; 3], Formula)>> = std::sync::Mutex::new(Vec::new());

/// `checkFormula`: a formula put in whose recipe is gone turns invalid (`asInvalid`).
fn check_formula(host: &dyn Host, level: LevelRef, pos: [i32; 3], slot: &mut Option<ItemStack>) {
    let read = slot.as_ref().and_then(|s| s.get(&FormulaComponent)).and_then(|t| read_formula(&t));
    let mut valid = VALID.lock().unwrap();
    let Some((f, FormulaState::Checked)) = read else {
        valid.retain(|(p, _)| *p != pos);
        return;
    };
    if valid.iter().any(|(p, known)| *p == pos && *known == f) {
        return;
    }
    valid.retain(|(p, _)| *p != pos);
    if makes_something(host, level, &f) {
        valid.push((pos, f));
    } else if let Some(stack) = slot {
        let _ = stack.set(&FormulaComponent, formula_tag(&f, FormulaState::Invalid));
    }
}

/// What formula `f`'s positions take: each its own item and the members of its item's tags with
/// which the recipe still makes the same output.
fn accepted(host: &dyn Host, level: LevelRef, f: &Formula) -> Accepted {
    if let Some(a) = ACCEPTED.with(|m| m.borrow().get(f).cloned()) {
        return a;
    }
    let stacks: Vec<Option<ItemStack>> = f.iter().map(|id| if id.is_empty() { None } else { stack_of_id(host, id) }).collect();
    let out = formula_output(host, level, &stacks);
    let mut a: Accepted = std::array::from_fn(|k| if f[k].is_empty() { Vec::new() } else { vec![f[k].clone()] });
    if let Some(out) = out {
        for k in 0..9 {
            let Some(own) = stacks[k].as_ref() else { continue };
            let mut tried: Vec<String> = vec![f[k].clone()];
            for tag in host.tags().item_tags(own.item()).unwrap_or_default() {
                for item in host.tags().items(tag).unwrap_or_default().into_iter().take(64) {
                    let id = item.id(host);
                    if tried.contains(&id) || tried.len() > 256 {
                        continue;
                    }
                    tried.push(id.clone());
                    let mut with = stacks.clone();
                    with[k] = Some(ItemStack::of(item));
                    if formula_output(host, level, &with).as_deref() == Some(out.as_str()) {
                        a[k].push(id);
                    }
                }
            }
        }
    }
    ACCEPTED.with(|m| m.borrow_mut().insert(f.clone(), a.clone()));
    a
}

/// The insert rule for automation (`InputInventorySlot`'s validator).
fn accepts(host: &mut dyn ServerHost, at: mod_api::BlockSide, slot: usize, resource: &mod_api::ItemResource) -> bool {
    if !INPUTS.contains(&slot) {
        return slot != FORMULA || resource.to_stack(1).is_some_and(|s| s.item().id(&*host) == FORMULA_ITEM);
    }
    resource.to_stack(1).is_some_and(|s| input_takes(at.pos, slot, &s.item().id(&*host)))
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
                if let Some(pos) = event.context.pos {
                    event.may_place &= input_takes(pos, i, &id);
                }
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

/// What the grid crafts now: the output and what stays behind.
fn craft_result(host: &dyn Host, level: LevelRef, items: &[Option<ItemStack>]) -> Option<(ItemStack, Vec<Option<ItemStack>>)> {
    let slots: Vec<Option<ItemStack>> = items[GRID].iter().map(|s| s.as_ref().map(|s| s.with_count(1))).collect();
    if slots.iter().all(Option::is_none) {
        return None;
    }
    let id = Identifier::parse("minecraft:crafting").ok()?;
    let found = level.recipe_for(host, &id, &RecipeInput::Crafting { width: 3, height: 3, slots }).ok()??;
    Some((found.output, found.remainders))
}

fn max_of(host: &dyn Host, stack: &ItemStack) -> u32 {
    host.max_stack_size(stack.item()).unwrap_or(64)
}

/// Puts as much of `stack` as fits into `slots`, stacking first, then empty slots: what's left.
pub fn insert_into(items: &mut [Option<ItemStack>], slots: std::ops::Range<usize>, stack: &ItemStack, max: u32) -> u32 {
    let mut left = stack.count();
    for pass in 0..2 {
        for i in slots.clone() {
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
/// nothing, and each grid slot gives one.
fn craft_once(host: &dyn Host, level: LevelRef, items: &mut [Option<ItemStack>]) -> bool {
    let Some((output, remainders)) = craft_result(host, level, items) else { return false };
    let mut after = items.to_vec();
    if insert_into(&mut after, OUTPUTS, &output, max_of(host, &output)) > 0 {
        return false;
    }
    for r in remainders.iter().flatten() {
        if r.count() > 0 && insert_into(&mut after, OUTPUTS, r, max_of(host, r)) > 0 {
            return false;
        }
    }
    for i in GRID {
        machine::take(&mut after[i], 1);
    }
    items.clone_from_slice(&after);
    true
}

/// Moves what's in grid slot `i` back to the inputs, if it all fits.
fn clear_slot(host: &dyn Host, items: &mut [Option<ItemStack>], i: usize) -> bool {
    let Some(held) = items[i].clone() else { return true };
    let mut after = items.to_vec();
    after[i] = None;
    if insert_into(&mut after, INPUTS, &held, max_of(host, &held)) > 0 {
        return false;
    }
    items.clone_from_slice(&after);
    true
}

/// `moveItemsToGrid`: every grid slot not holding an item its position takes is emptied into
/// the inputs and refilled with one from them. False when some position couldn't be filled.
pub fn fill_grid(host: &dyn Host, items: &mut [Option<ItemStack>], take: &Accepted) -> bool {
    let mut ok = true;
    for (k, want) in take.iter().enumerate() {
        let i = GRID.start + k;
        let here = id_of(host, &items[i]);
        if (want.is_empty() && here.is_empty()) || want.contains(&here) {
            continue;
        }
        if !clear_slot(host, items, i) {
            ok = false;
            continue;
        }
        if want.is_empty() {
            continue;
        }
        let Some(from) = INPUTS.clone().find(|j| want.contains(&id_of(host, &items[*j]))) else {
            ok = false;
            continue;
        };
        let one = items[from].as_ref().map(|s| s.with_count(1));
        machine::take(&mut items[from], 1);
        items[i] = one;
    }
    ok
}

/// `emptyGrid` / `moveItemsToInput(true)`.
fn empty_grid(host: &dyn Host, items: &mut [Option<ItemStack>]) {
    for i in GRID {
        clear_slot(host, items, i);
    }
}

/// Sorts the inputs into the stock control map's slots.
fn organize_inputs(host: &dyn Host, items: &mut [Option<ItemStack>], map: &[String]) {
    let held: Vec<(String, u32, u32)> = INPUTS.map(|i| items[i].as_ref().map_or((String::new(), 0, 0), |s| (s.item().id(host), s.count(), max_of(host, s)))).collect();
    let Some(plan) = organize(map, &held) else { return };
    let before: Vec<Option<ItemStack>> = items[INPUTS].to_vec();
    let after: Vec<Option<ItemStack>> = plan.iter().map(|p| p.and_then(|(from, n)| before[from].as_ref().map(|s| s.with_count(n)))).collect();
    let same = before.iter().zip(&after).all(|(a, b)| match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.stacks_with(b) && a.count() == b.count(),
        _ => false,
    });
    if !same {
        items[INPUTS].clone_from_slice(&after);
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
        check_formula(&*host, level, pos, &mut fields.items[FORMULA]);
        let formula = fields.items[FORMULA].as_ref().and_then(formula_of);
        let take = formula.as_ref().map(|f| accepted(&*host, level, f));
        let stock = flag(&fields.nbt, "stock");
        let map = formula.as_ref().filter(|_| stock).map(stock_map);
        if let Some(map) = &map {
            organize_inputs(&*host, &mut fields.items, map);
        }
        set_rules(pos, take.clone().map(|t| (t, map.clone())));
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
        if let (true, Some(f)) = (running, &take) {
            let in_place = grid_matches(&grid_ids(&*host, &fields.items), f) || fill_grid(&*host, &mut fields.items, f);
            has_recipe = in_place && craft_result(&*host, level, &fields.items).is_some();
            if !has_recipe {
                ticks = 0;
            } else if ticks >= ticks_required {
                if craft_once(&*host, level, &mut fields.items) {
                    ticks = 0;
                    pulses = (pulses - 1).max(0);
                    fill_grid(&*host, &mut fields.items, f);
                }
            } else if stored >= usage {
                stored -= usage;
                ticks += 1;
            }
        } else {
            ticks = 0;
            // The check mark: only worth a lookup while someone looks.
            if crate::mb_screen::viewed(host.dimension(), pos) {
                has_recipe = craft_result(&*host, level, &fields.items).is_some();
            }
        }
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
        d.push(i32::from(stock));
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
        let formula = fields.items[FORMULA].as_ref().and_then(formula_of);
        let take = formula.as_ref().map(|f| accepted(&*host, level, f));
        let auto = flag(&fields.nbt, "auto");
        match event.context.id {
            STOCK => {
                let on = !flag(&fields.nbt, "stock");
                set_flag(&mut fields.nbt, "stock", on);
            }
            ENCODE => {
                // `encodeFormula`: a blank formula and a grid that crafts something.
                let Some(stack) = fields.items[FORMULA].clone() else { return };
                let encoded = stack.get(&FormulaComponent).is_some_and(|t| read_formula(&t).is_some());
                if encoded || auto || craft_result(&*host, level, &fields.items).is_none() {
                    return;
                }
                let mut stack = stack;
                // The formula keeps ids only: one whose recipe asks for components can't be
                // checked again later.
                let f = grid_ids(&*host, &fields.items);
                let state = if makes_something(&*host, level, &f) { FormulaState::Checked } else { FormulaState::Plain };
                if stack.set(&FormulaComponent, formula_tag(&f, state)).is_err() {
                    return;
                }
                fields.items[FORMULA] = Some(stack);
            }
            CRAFT_ONE | CRAFT_ALL if !auto => {
                let times = if event.context.id == CRAFT_ONE { 1 } else { 64 * 9 };
                for _ in 0..times {
                    if let Some(f) = &take
                        && !grid_matches(&grid_ids(&*host, &fields.items), f)
                        && !fill_grid(&*host, &mut fields.items, f)
                    {
                        break;
                    }
                    if !craft_once(&*host, level, &mut fields.items) {
                        break;
                    }
                }
            }
            FILL_EMPTY if !auto => match &take {
                Some(f) => {
                    fill_grid(&*host, &mut fields.items, f);
                }
                None => empty_grid(&*host, &mut fields.items),
            },
            AUTO => {
                if auto {
                    set_flag(&mut fields.nbt, "auto", false);
                    fields.nbt.insert("operating".into(), Tag::Int(0));
                } else if let Some(f) = &take {
                    // Items not in the formula's places go back to the inputs first.
                    for (k, want) in f.iter().enumerate() {
                        let i = GRID.start + k;
                        let here = id_of(&*host, &fields.items[i]);
                        if !(want.contains(&here) || want.is_empty() && here.is_empty()) {
                            clear_slot(&*host, &mut fields.items, i);
                        }
                    }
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
        event.lines.extend(crate::machine_screen::tooltip(host, &spec(), u32::from(d[2] > 0), stored, capacity, event.at, redstone));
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
        crate::gui::power_bar(draw, at(POWER_BAR), (crate::mb_screen::join64(&d[4..8]) as f64 / capacity as f64) as f32);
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
                ENCODE => ("mekanism:button/encode_formula", !auto && !has_formula),
                CRAFT_ONE => ("mekanism:button/craft_single", !auto),
                CRAFT_ALL => ("mekanism:button/craft_available", !auto),
                // `ToggleButton(empty, fill)`: fill while it has a formula.
                FILL_EMPTY => (if has_formula { "mekanism:button/fill" } else { "mekanism:button/empty" }, !auto),
                STOCK => ("mekanism:button/stock_control", has_formula),
                _ => ("mekanism:button/auto_toggle", has_formula),
            };
            crate::gui::image_button(draw, at(r), icon, enabled);
        }
        crate::machine_screen::draw(host, spec(), draw, event.origin, sides::shown_redstone(&d[SIDE_DATA..]));
        crate::side_screen::screen_draw(host, event, SIDE_DATA, 176.0);
    }
}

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
    crate::machine_screen::Spec { id: "formulaic_assemblicator", base_usage: usage(), upgrades: UPGRADES, width: 176.0, title_y: 6.0, inventory_label: [8.0, 136.0], energy_tab: true, redstone: true, title_span: None }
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
        if player.entity().is_crouching(&*host) != Some(true) || event.stack.get(&FormulaComponent).is_none() {
            return None;
        }
        let mut stack = event.stack.clone();
        stack.remove(&FormulaComponent);
        let living = host.living(player.entity())?;
        let _ = living.set_hand_item(host, event.hand, Some(stack));
        Some(InteractionResult::SuccessServer)
    }

    fn item_name(&self, _: &dyn Host, event: &mut mod_api::ItemNameEvent<'_>) {
        if let Some((_, state)) = event.stack.get(&FormulaComponent).and_then(|t| read_formula(&t)) {
            let key = if state == FormulaState::Invalid { INVALID_KEY } else { "crafting_formula.mekanism.encoded" };
            *event.name = Some(Text::translate("item.mekanism.crafting_formula", vec![]).append(Text::literal(" ")).append(Text::translate(key, vec![])));
        }
    }

    fn tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::TooltipEvent<'_>) {
        let Some((f, _)) = event.stack.get(&FormulaComponent).and_then(|t| read_formula(&t)) else { return };
        // `EnumColor.GRAY`, both.
        event.lines.push((Text::translate("crafting_formula.mekanism.ingredients", vec![]), 0xFF_CF_CF_CF));
        let mut counts: Vec<(String, u32)> = Vec::new();
        for id in f.iter().filter(|s| !s.is_empty()) {
            match counts.iter_mut().find(|(i, _)| i == id) {
                Some((_, n)) => *n += 1,
                None => counts.push((id.clone(), 1)),
            }
        }
        for (id, n) in counts {
            let key = id.replacen(':', ".", 1);
            let name = host.translate(&format!("item.{key}")).or_else(|| host.translate(&format!("block.{key}"))).unwrap_or(id);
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
    fn formulas_keep_their_state_and_old_lists_are_read() {
        let mut f = Formula::default();
        f[4] = "minecraft:oak_log".into();
        for state in [FormulaState::Plain, FormulaState::Checked, FormulaState::Invalid] {
            assert_eq!(read_formula(&formula_tag(&f, state)), Some((f.clone(), state)));
        }
        assert!(matches!(formula_tag(&f, FormulaState::Plain), Tag::List(_)));
        assert_eq!(read_formula(&formula_tag(&Formula::default(), FormulaState::Checked)), None);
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
    fn a_formula_matches_what_each_position_takes() {
        let mut f: Formula = Default::default();
        f[0] = "minecraft:oak_planks".into();
        f[3] = "minecraft:oak_planks".into();
        let mut take: Accepted = Default::default();
        take[0] = vec!["minecraft:oak_planks".into(), "minecraft:birch_planks".into()];
        take[3] = take[0].clone();
        let mut grid = f.clone();
        assert!(grid_matches(&grid, &take));
        grid[3] = "minecraft:birch_planks".into();
        assert!(grid_matches(&grid, &take), "any planks the recipe takes");
        grid.swap(0, 1);
        assert!(!grid_matches(&grid, &take));
        assert!(ingredient_ok(&take, "minecraft:birch_planks"));
        assert!(!ingredient_ok(&take, "minecraft:stone"));
    }

    #[test]
    fn stock_control_keeps_two_slots_per_use_and_sorts_into_them() {
        let mut f: Formula = Default::default();
        f[0] = "a".into();
        f[1] = "b".into();
        f[2] = "a".into();
        let map = stock_map(&f);
        assert_eq!(map.len(), 18);
        assert_eq!(&map[..6], &["a", "a", "a", "a", "b", "b"]);
        assert!(map[6..].iter().all(String::is_empty));
        let mut held = vec![(String::new(), 0, 0); 18];
        held[10] = ("b".into(), 70, 64);
        held[3] = ("c".into(), 5, 64);
        held[0] = ("a".into(), 10, 64);
        let plan = organize(&map, &held).unwrap();
        assert_eq!(plan[0], Some((0, 10)));
        assert_eq!(plan[1], None, "no more a");
        assert_eq!(plan[4], Some((10, 64)));
        assert_eq!(plan[5], Some((10, 6)));
        // c goes to the uncontrolled slots, the last first (`addFirst`).
        assert_eq!(plan[17], Some((3, 5)));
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
