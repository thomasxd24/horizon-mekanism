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
//! recipe works, data-pack ones included.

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
pub const USAGE: i64 = 5;
/// `BASE_TICKS_REQUIRED`.
pub const TICKS: i32 = 40;
const CAPACITY: i64 = USAGE * TICKS as i64;

pub const FORMULA: usize = 0;
pub const INPUTS: std::ops::Range<usize> = 1..19;
pub const GRID: std::ops::Range<usize> = 19..28;
pub const OUTPUTS: std::ops::Range<usize> = 28..34;
pub const ENERGY_SLOT: usize = 34;
pub const SLOTS: usize = 35;

/// Menu buttons.
const ENCODE: i32 = 0;
const CRAFT_ONE: i32 = 1;
const CRAFT_ALL: i32 = 2;
const FILL_EMPTY: i32 = 3;
const AUTO: i32 = 4;

/// Menu data: auto, has a recipe, operating ticks, has a formula, energy (4), side config.
const SIDE_DATA: usize = 8;
const DATA: usize = SIDE_DATA + sides::MENU_SLOTS;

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
    let Some(Tag::List(list)) = stack.get(&FormulaComponent) else { return None };
    let ids: Vec<String> = list
        .iter()
        .map(|t| match t {
            Tag::String(s) => s.to_string_lossy(),
            _ => String::new(),
        })
        .collect();
    let f: Formula = ids.try_into().ok()?;
    f.iter().any(|s| !s.is_empty()).then_some(f)
}

fn formula_tag(f: &Formula) -> Tag {
    Tag::List(f.iter().map(|s| Tag::String(s.as_str().into())).collect())
}

fn id_of(host: &dyn Host, stack: &Option<ItemStack>) -> String {
    stack.as_ref().map(|s| s.item().id(host).to_string()).unwrap_or_default()
}

fn grid_ids(host: &dyn Host, items: &[Option<ItemStack>]) -> Formula {
    std::array::from_fn(|i| id_of(host, &items[GRID.start + i]))
}

/// Whether the grid holds the formula's items in place (`RecipeFormula.matches`, by item).
pub fn grid_matches(grid: &Formula, f: &Formula) -> bool {
    grid == f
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

/// `moveItemsToGrid`: every grid slot not holding its formula item is emptied into the inputs
/// and refilled with one from them. False when some position couldn't be filled.
pub fn fill_grid(host: &dyn Host, items: &mut [Option<ItemStack>], f: &Formula) -> bool {
    let mut ok = true;
    for (k, want) in f.iter().enumerate() {
        let i = GRID.start + k;
        if id_of(host, &items[i]) == *want {
            continue;
        }
        if !clear_slot(host, items, i) {
            ok = false;
            continue;
        }
        if want.is_empty() {
            continue;
        }
        let Some(from) = INPUTS.clone().find(|j| id_of(host, &items[*j]) == *want) else {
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

fn flag(nbt: &Compound, key: &str) -> bool {
    matches!(nbt.get(&key.into()), Some(Tag::Byte(1)))
}

fn set_flag(nbt: &mut Compound, key: &str, on: bool) {
    nbt.insert(key.into(), Tag::Byte(i8::from(on)));
}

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
        let mut stored = crate::power::energy_of(&fields.nbt).clamp(0, CAPACITY);
        crate::machines::charge_from_slot(&*host, &mut fields.items, ENERGY_SLOT, &mut stored, CAPACITY);
        let formula = fields.items[FORMULA].as_ref().and_then(formula_of);
        let mut auto = flag(&fields.nbt, "auto");
        if auto && formula.is_none() {
            auto = false;
        }
        let mut ticks = int(&fields.nbt, "operating");
        let mut has_recipe = false;
        let running = auto && !level.has_neighbor_signal(&*host, pos);
        if let (true, Some(f)) = (running, &formula) {
            let in_place = grid_matches(&grid_ids(&*host, &fields.items), f) || fill_grid(&*host, &mut fields.items, f);
            has_recipe = in_place && craft_result(&*host, level, &fields.items).is_some();
            if !has_recipe {
                ticks = 0;
            } else if ticks >= TICKS {
                if craft_once(&*host, level, &mut fields.items) {
                    ticks = 0;
                    fill_grid(&*host, &mut fields.items, f);
                }
            } else if stored >= USAGE {
                stored -= USAGE;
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
        let mut d = vec![i32::from(auto), i32::from(has_recipe), ticks, i32::from(formula.is_some())];
        d.extend(crate::mb_screen::split64(stored as u64));
        fields.data[..SIDE_DATA].copy_from_slice(&d);
        if let Some(s) = SIDES.get() {
            fields.data[SIDE_DATA..DATA].copy_from_slice(&sides::menu_data(&fields.nbt, s));
        }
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
        let formula = fields.items[FORMULA].as_ref().and_then(formula_of);
        let auto = flag(&fields.nbt, "auto");
        match event.context.id {
            ENCODE => {
                // `encodeFormula`: a blank formula and a grid that crafts something.
                let Some(stack) = fields.items[FORMULA].clone() else { return };
                if formula.is_some() || auto || craft_result(&*host, level, &fields.items).is_none() {
                    return;
                }
                let mut stack = stack;
                if stack.set(&FormulaComponent, formula_tag(&grid_ids(&*host, &fields.items))).is_err() {
                    return;
                }
                fields.items[FORMULA] = Some(stack);
            }
            CRAFT_ONE | CRAFT_ALL if !auto => {
                let times = if event.context.id == CRAFT_ONE { 1 } else { 64 * 9 };
                for _ in 0..times {
                    if let Some(f) = &formula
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
            FILL_EMPTY if !auto => match &formula {
                Some(f) => {
                    fill_grid(&*host, &mut fields.items, f);
                }
                None => empty_grid(&*host, &mut fields.items),
            },
            AUTO => {
                if auto {
                    set_flag(&mut fields.nbt, "auto", false);
                    fields.nbt.insert("operating".into(), Tag::Int(0));
                } else if let Some(f) = &formula {
                    // Items not in the formula's places go back to the inputs first.
                    for (k, want) in f.iter().enumerate() {
                        let i = GRID.start + k;
                        if id_of(&*host, &fields.items[i]) != *want {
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
        Some(mod_api::Screen { width: 176.0, height: 230.0, slots: machine::screen_slots(slot_positions()), inventory_x: 8.0, inventory_y: 148.0, own_background: true, ..Default::default() })
    }

    fn screen_click(&self, host: &dyn ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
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
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let on_off = |b: i32| tr(if b != 0 { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[]);
        let line = match BUTTONS.iter().find(|(_, r)| crate::mb_screen::inside(event.at, *r)).map(|(id, _)| *id) {
            Some(ENCODE) => Some(tr("assemblicator.mekanism.encode_formula", &[])),
            Some(CRAFT_ONE) => Some(tr("assemblicator.mekanism.craft_single", &[])),
            Some(CRAFT_ALL) => Some(tr("assemblicator.mekanism.craft_available", &[])),
            Some(FILL_EMPTY) => Some(tr(if d[3] != 0 { "assemblicator.mekanism.fill" } else { "assemblicator.mekanism.empty" }, &[])),
            Some(AUTO) => Some(tr("assemblicator.mekanism.auto_mode_toggle", &[&on_off(d[0])])),
            _ if crate::mb_screen::inside(event.at, POWER_BAR) => {
                Some(format!("{} / {}", crate::mb_screen::joules(crate::mb_screen::join64(&d[4..8])), crate::mb_screen::joules(CAPACITY as u64)))
            }
            _ => None,
        };
        if let Some(l) = line {
            event.lines.push(l);
        }
        crate::side_screen::screen_tooltip(host, event, SIDE_DATA, 176.0);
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
        crate::gui::power_bar(draw, at(POWER_BAR), (crate::mb_screen::join64(&d[4..8]) as f64 / CAPACITY as f64) as f32);
        crate::gui::progress(draw, [ox + 86.0, oy + 43.0], d[2] as f32 / TICKS as f32);
        // The recipe check (`SlotOverlay.CHECK` / `X`).
        let mark = at([88.0, 22.0, 18.0, 18.0]);
        draw.fill(mark, 0xFF_37_37_37);
        let (glyph, color) = if d[1] != 0 { ("✔", 0xFF_3C_D3_3C) } else { ("✘", 0xFF_D3_3C_3C) };
        draw.text(glyph, [mark[0] + 5.0, mark[1] + 5.0], color, false);
        let auto = d[0] != 0;
        let has_formula = d[3] != 0;
        for (id, r) in BUTTONS {
            let (label, enabled) = match id {
                ENCODE => ("E", !auto && !has_formula),
                CRAFT_ONE => ("1", !auto),
                CRAFT_ALL => ("∞", !auto),
                FILL_EMPTY => (if has_formula { "↓" } else { "↑" }, !auto),
                _ => (if auto { "A" } else { "M" }, has_formula),
            };
            crate::mb_screen::button(draw, at(r), label, enabled, if id == AUTO && auto { 0xFF_2F_7F_2F } else { 0xFF_40_40_40 });
        }
        let title = crate::mb_screen::tr(host, "container.mekanism.formulaic_assemblicator", &[]);
        draw.text_scaled(&title, [ox + 8.0, oy + 5.0], 0xFF_40_40_40, false, 0.8);
        crate::side_screen::screen_draw(host, event, SIDE_DATA, 176.0);
    }
}

const POWER_BAR: [f32; 4] = [159.0, 15.0, 6.0, 54.0];
const BUTTONS: [(i32, [f32; 4]); 5] = [
    (ENCODE, [7.0, 45.0, 14.0, 14.0]),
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
    p
}

fn slot_kind(i: usize) -> crate::gui::SlotKind {
    use crate::gui::SlotKind;
    match i {
        FORMULA => SlotKind::Extra,
        ENERGY_SLOT => SlotKind::Power,
        i if INPUTS.contains(&i) => SlotKind::Input,
        i if OUTPUTS.contains(&i) => SlotKind::Output,
        _ => SlotKind::Normal,
    }
}

/// The crafting formula: sneak-use clears it, its name says Encoded, its tooltip lists the
/// ingredients.
struct FormulaItem;

#[mod_api::horizon_part]
impl mod_api::ItemPart for FormulaItem {
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.entity().is_crouching(&*host) != Some(true) || formula_of(event.stack).is_none() {
            return None;
        }
        let mut stack = event.stack.clone();
        stack.remove(&FormulaComponent);
        let living = host.living(player.entity())?;
        let _ = living.set_hand_item(host, event.hand, Some(stack));
        Some(InteractionResult::SuccessServer)
    }

    fn item_name(&self, _: &dyn Host, event: &mut mod_api::ItemNameEvent<'_>) {
        if formula_of(event.stack).is_some() {
            *event.name = Some(Text::translate("item.mekanism.crafting_formula", vec![]).append(Text::literal(" ")).append(Text::translate("crafting_formula.mekanism.encoded", vec![])));
        }
    }

    fn tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::TooltipEvent<'_>) {
        let Some(f) = formula_of(event.stack) else { return };
        event.lines.push((Text::translate("crafting_formula.mekanism.ingredients", vec![]), 0xFF_55_FF_55));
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
            event.lines.push((Text::literal(format!("- {name} ({n})")), 0xFF_AA_AA_AA));
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    let layout = ItemSlots { inputs: INPUTS.collect(), outputs: OUTPUTS.collect(), energy: ENERGY_SLOT, extra: Some(FORMULA), pair: false, ..Default::default() };
    let (inputs, outputs) = sides::container_slots(&layout);
    let all: Vec<usize> = (0..SLOTS).collect();
    r.block_container(&block, ModContainer { slots: SLOTS, faces: std::array::from_fn(|_| all.clone()), inputs, outputs, menu: Some(ID.to_owned()), ..Default::default() });
    r.block_energy(&block, ModEnergyBuffer { capacity: CAPACITY as i32, max_insert: CAPACITY as i32, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() });
    let be = r.block_entity_type("formulaic_assemblicator").blocks(&[ID]).build();
    let items = sides::provide(r, block, &be, layout, crate::machines::charges);
    let _ = SIDES.set(Arc::new(BlockSides { items: Some(items), chem: None, fluid: None, energy: true, qe: false }));
    r.block_entity_part(&be, Assemblicator).expect("mekanism formulaic assemblicator type");
    r.block_part(block, crate::machines::OpenMenu);
    let formula = r.item_key(FORMULA_ITEM);
    r.item_part(formula, FormulaItem);
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_formula_matches_by_item_in_place() {
        let mut f: Formula = Default::default();
        f[0] = "minecraft:oak_planks".into();
        f[3] = "minecraft:oak_planks".into();
        let mut grid = f.clone();
        assert!(grid_matches(&grid, &f));
        grid.swap(0, 1);
        assert!(!grid_matches(&grid, &f));
    }
}
