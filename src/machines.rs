//! The basic machines in the game: block entity types, containers, energy buffers, the
//! processing tick, menus and screens. The logic they run is in `machine.rs`, `energy.rs`,
//! `chemical.rs` and `recipe.rs`.

use crate::chemical::ChemicalTank;
use crate::energy::Upgrades;
use crate::machine::{self, data, Layout, MachineDef, Stack, Step, MACHINES};
use crate::recipe::{self, ItemCodec, MachineRecipe};
use mod_api::serde_json::Value;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, InteractionResult, ItemStack, LevelSide, MenuContainer,
    MenuSlotRulesEvent, ModContainer, ModEnergyBuffer, Registrar, Screen, ScreenDrawEvent, ScreenEvent, ServerHost, Tag,
    UseWithoutItemEvent,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

type Recipe = MachineRecipe<mod_api::Ingredient, ItemStack>;

/// Every recipe of the types the machines read, by type, as of the last reload.
static RECIPES: RwLock<Option<HashMap<&'static str, Vec<Recipe>>>> = RwLock::new(None);

struct GameItems<'a>(&'a dyn Host);
impl ItemCodec for GameItems<'_> {
    type In = mod_api::Ingredient;
    type Out = ItemStack;
    fn ingredient(&self, json: &Value) -> Option<Self::In> {
        if json.is_null() {
            return None;
        }
        self.0.recipe_ingredient(&json.to_string()).ok().flatten()
    }
    fn result(&self, json: &Value) -> Option<Self::Out> {
        self.0.recipe_result(&json.to_string()).ok().flatten()
    }
}

/// Reads the machines' recipes again (on every tag update, which follows a data reload).
pub fn load_recipes(host: &dyn Host) {
    let codec = GameItems(host);
    let mut by_type: HashMap<&'static str, Vec<Recipe>> = HashMap::new();
    let kinds = MACHINES.iter().flat_map(|m| m.recipe_types.iter().chain(m.fill_types));
    for &kind in kinds {
        if by_type.contains_key(kind) {
            continue;
        }
        let list = host
            .recipes_of_type(kind)
            .iter()
            .filter_map(|r| recipe::parse(&codec, kind, &r.json))
            .collect();
        by_type.insert(kind, list);
    }
    *RECIPES.write().unwrap() = Some(by_type);
}

impl Stack for ItemStack {
    fn count(&self) -> u32 {
        ItemStack::count(self)
    }
    fn with_count(&self, count: u32) -> Self {
        let mut s = self.clone();
        let _ = s.set_count(count);
        s
    }
    fn stacks_with(&self, other: &Self) -> bool {
        self.is_stackable_with(other)
    }
}

pub fn register(r: &mut dyn Registrar) {
    for def in &MACHINES {
        let id = format!("mekanism:{}", def.id);
        let block = r.block_key(&id);
        let slots = def.layout.slots();
        let mut inputs = vec![slots.input];
        inputs.extend(slots.extra);
        let all: Vec<usize> = (0..slots.count).collect();
        r.block_container(
            &block,
            ModContainer {
                slots: slots.count,
                faces: std::array::from_fn(|_| all.clone()),
                inputs,
                outputs: slots.outputs.to_vec(),
                menu: Some(id.clone()),
                ..Default::default()
            },
        );
        r.block_energy(
            &block,
            ModEnergyBuffer {
                capacity: def.buffer_capacity(),
                max_insert: def.buffer_capacity(),
                max_extract: 0,
                insert_faces: [true; 6],
                extract_faces: [false; 6],
                ..Default::default()
            },
        );
        let kind = r.block_entity_type(def.id).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, Machine(def)).expect("mekanism machine type");
        r.menu_part(&id, MachineSlots(def));
        // Horizon opens a container's menu on right-click only for blocks whose vanilla template
        // is a container (chest, barrel, furnace...). The machines copy `minecraft:iron_block`,
        // so their use has to open the menu itself, as Mekanism's `BlockMekanism.useWithoutItem`.
        r.block_part(block, OpenMenu);
    }
}

/// Right-clicking a machine opens its menu (`ServerPlayer.openMenu` on its block entity).
struct OpenMenu;

#[mod_api::horizon_part]
impl mod_api::BlockPart for OpenMenu {
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        open_machine_menu(host, event.click.pos, event.click.player)
    }
}

/// Opens the menu of the machine at `pos` for player `player`. `None` (the click passes on)
/// when there is no block entity or no such player; otherwise the click is spent, whether the
/// game opened the menu or refused it (another mod cancelled it, a client without the menu
/// type), as a chest's is.
fn open_machine_menu(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let player = host.player(player)?;
    let level = player.level(host)?;
    let entity = host.block_entity(level, pos)?;
    let _ = player.open_menu(host, entity);
    Some(InteractionResult::Success)
}

/// What a machine keeps in its saved compound besides its slots.
#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    energy: i64,
    progress: u32,
    used_so_far: u32,
    tank: ChemicalTank,
}

fn int(nbt: &Compound, key: &str) -> i64 {
    match nbt.get(&key.into()) {
        Some(Tag::Int(v)) => i64::from(*v),
        Some(Tag::Long(v)) => *v,
        _ => 0,
    }
}

impl State {
    fn read(nbt: &Compound, capacity: u64) -> Self {
        let mut tank = ChemicalTank::new(capacity);
        if let Some(Tag::Compound(c)) = nbt.get(&"chemical".into())
            && let Some(Tag::String(id)) = c.get(&"id".into())
        {
            tank.chemical = Some(id.to_string_lossy());
            tank.amount = int(c, "amount").max(0) as u64;
        }
        Self {
            energy: int(nbt, "energy"),
            progress: int(nbt, "progress").max(0) as u32,
            used_so_far: int(nbt, "used_so_far").max(0) as u32,
            tank,
        }
    }

    fn write(&self, nbt: &mut Compound) {
        nbt.insert("energy".into(), Tag::Int(crate::energy::clamp_i32(self.energy)));
        nbt.insert("progress".into(), Tag::Int(self.progress as i32));
        nbt.insert("used_so_far".into(), Tag::Int(self.used_so_far as i32));
        match &self.tank.chemical {
            Some(id) if self.tank.amount > 0 => {
                let mut c = Compound::new();
                c.insert("id".into(), Tag::String(id.as_str().into()));
                c.insert("amount".into(), Tag::Long(self.tank.amount as i64));
                nbt.insert("chemical".into(), Tag::Compound(c));
            }
            _ => {
                nbt.remove(&"chemical".into());
            }
        }
    }
}

/// The upgrades in a machine's upgrade slots: `mekanism:upgrade` items with their
/// `mekanism:upgrade_type` component, a stack's count being how many are installed.
fn upgrades_in(items: &[Option<ItemStack>], slots: [usize; 2], host: &dyn Host) -> Upgrades {
    let mut up = Upgrades::default();
    for i in slots {
        let Some(stack) = items.get(i).and_then(Option::as_ref) else { continue };
        let Some(kind) = upgrade_type(host, stack) else { continue };
        let n = stack.count();
        match kind.as_str() {
            "mekanism:speed" => up.speed += n,
            "mekanism:energy" => up.energy += n,
            "mekanism:chemical" => up.chemical += n,
            "mekanism:muffling" => up.muffling += n,
            _ => {}
        }
    }
    up
}

fn upgrade_type(host: &dyn Host, stack: &ItemStack) -> Option<String> {
    let nbt = stack.to_nbt(host)?;
    if !matches!(nbt.get(&"id".into()), Some(Tag::String(id)) if id.to_string_lossy() == "mekanism:upgrade") {
        return None;
    }
    let Some(Tag::Compound(components)) = nbt.get(&"components".into()) else { return None };
    match components.get(&"mekanism:upgrade_type".into()) {
        Some(Tag::String(kind)) => Some(kind.to_string_lossy()),
        _ => None,
    }
}

static RNG: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);
/// A roll in [0, 1) for the sawmill's secondary output.
fn roll() -> f64 {
    let mut x = RNG.load(Ordering::Relaxed);
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    RNG.store(x, Ordering::Relaxed);
    (x >> 11) as f64 / (1u64 << 53) as f64
}

struct Machine(&'static MachineDef);

#[mod_api::horizon_part]
impl mod_api::BlockPart for Machine {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Machine {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        State { tank: ChemicalTank::new(self.0.chemical_capacity), ..Default::default() }.write(&mut nbt);
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let def = self.0;
        let server = host;
        let host: &dyn Host = &*server;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        let slots = def.layout.slots();
        if fields.items.len() < slots.count {
            fields.items.resize(slots.count, None);
        }
        if fields.data.len() < data::COUNT {
            fields.data.resize(data::COUNT, 0);
        }
        let mut state = State::read(&fields.nbt, def.chemical_capacity);
        let upgrades = upgrades_in(&fields.items, slots.upgrades, host);
        let ticks_required = def.ticks_required(&upgrades);
        let per_tick = def.energy_per_tick(&upgrades);
        // The buffer Horizon fills holds the most any upgrades need; Mekanism's own capacity
        // follows the upgrades installed, so cap what this machine keeps to that.
        state.energy = state.energy.min(def.max_energy(&upgrades)).max(0);

        let mut active = false;
        let guard = RECIPES.read().unwrap();
        if let Some(recipes) = guard.as_ref() {
            fill_tank(def, recipes, host, &mut fields.items, &mut state);
            let found = find_recipe(def, recipes, host, &fields.items, &state);
            let can_run = found.is_some_and(|r| outputs_fit(def, r, &fields.items, host));
            let base_total = crate::energy::base_chemical_usage(def.base_ticks, &upgrades, def.chemical_upgrades);
            // Chemical a per-tick recipe uses this tick, checked before the energy is spent.
            let mut chemical_now = 0;
            let mut units = 0;
            let mut can_run = can_run;
            if let Some(Recipe::ItemChemicalToItem { chemical, per_tick: true, .. }) = found {
                units = crate::energy::constant_use(base_total, state.used_so_far, ticks_required, state.progress);
                chemical_now = chemical.amount * u64::from(units);
                if state.tank.amount < chemical_now {
                    can_run = false;
                }
            }
            let step = machine::process(&mut state.energy, &mut state.progress, per_tick, ticks_required, can_run);
            if matches!(step, Step::Running | Step::Finished) && chemical_now > 0 {
                state.tank.extract(chemical_now, false);
                state.used_so_far += units;
            }
            active = matches!(step, Step::Running | Step::Finished);
            match (step, found) {
                (Step::Finished, Some(recipe)) => finish(def, recipe, &mut fields.items, &mut state),
                (Step::Idle, _) => state.used_so_far = 0,
                _ => {}
            }
        }
        drop(guard);

        // Mekanism's `active` block state lights the machine's front while it runs.
        let active_text = if active { "true" } else { "false" };
        if let Some(level) = host.level(host.dimension())
            && level.block_property(host, event.pos, "active").is_some_and(|v| v != active_text)
        {
            server.set_block_property(event.pos, "active", active_text);
        }
        state.write(&mut fields.nbt);
        let [e0, e1] = machine::split_data(state.energy);
        let [m0, m1] = machine::split_data(def.max_energy(&upgrades));
        let [t0, t1] = machine::split_data(i64::from(state.tank.chemical.as_deref().map_or(0, crate::chemical::tint)));
        let values = [
            state.progress as i32,
            ticks_required.min(0xFFFF) as i32,
            e0,
            e1,
            m0,
            m1,
            state.tank.amount.min(0xFFFF) as i32,
            def.chemical_capacity.min(0xFFFF) as i32,
            t0,
            t1,
        ];
        fields.data[..data::COUNT].copy_from_slice(&values);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(screen_for(self.0.layout))
    }

    fn screen_draw(&self, _: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        draw(self.0, event);
    }
}

/// Fills the chemical tank from the item in the extra slot, when the item converts to a
/// chemical one of this machine's recipes uses (`ItemStackToChemicalRecipe`).
fn fill_tank(def: &MachineDef, recipes: &HashMap<&str, Vec<Recipe>>, host: &dyn Host, items: &mut [Option<ItemStack>], state: &mut State) {
    if def.layout != Layout::ItemChemical {
        return;
    }
    let Some(slot) = def.layout.slots().extra else { return };
    let Some(stack) = items[slot].clone() else { return };
    for kind in def.fill_types {
        for r in recipes.get(kind).into_iter().flatten() {
            let Recipe::ItemToChemical { input, output } = r else { continue };
            if stack.count() < input.count || !input.ingredient.test(host, &stack) {
                continue;
            }
            let used = def.recipe_types.iter().flat_map(|k| recipes.get(k).into_iter().flatten()).any(|m| {
                m.chemical().is_some_and(|c| c.ingredient.test(&output.id))
            });
            if used && state.tank.insert(&output.id, output.amount, true) == output.amount {
                state.tank.insert(&output.id, output.amount, false);
                machine::take(&mut items[slot], input.count);
                return;
            }
        }
    }
}

fn find_recipe<'a>(def: &MachineDef, recipes: &'a HashMap<&str, Vec<Recipe>>, host: &dyn Host, items: &[Option<ItemStack>], state: &State) -> Option<&'a Recipe> {
    let slots = def.layout.slots();
    let input = items[slots.input].as_ref()?;
    def.recipe_types.iter().flat_map(|k| recipes.get(k).into_iter().flatten()).find(|r| {
        let main = r.input();
        if input.count() < main.count || !main.ingredient.test(host, input) {
            return false;
        }
        match r {
            Recipe::Combining { extra, .. } => slots.extra.and_then(|i| items[i].as_ref()).is_some_and(|s| s.count() >= extra.count && extra.ingredient.test(host, s)),
            Recipe::ItemChemicalToItem { chemical, per_tick, .. } => {
                state.tank.holds(&chemical.ingredient) && (*per_tick || state.tank.amount >= chemical.amount)
            }
            _ => true,
        }
    })
}

fn outputs_fit(def: &MachineDef, recipe: &Recipe, items: &[Option<ItemStack>], host: &dyn Host) -> bool {
    let outs = def.layout.slots().outputs;
    let max = |s: &ItemStack| host.max_stack_size(s.item()).unwrap_or(64);
    match recipe {
        Recipe::ItemToItem { output, .. } | Recipe::ItemChemicalToItem { output, .. } | Recipe::Combining { output, .. } => {
            machine::fits(&items[outs[0]], output, max(output))
        }
        Recipe::Sawing { main, secondary, .. } => {
            main.as_ref().is_none_or(|m| machine::fits(&items[outs[0]], m, max(m)))
                && secondary.as_ref().is_none_or(|s| machine::fits(&items[outs[1]], s, max(s)))
        }
        Recipe::ItemToChemical { .. } => false,
    }
}

/// Applies a finished operation: takes the inputs, gives the outputs.
fn finish(def: &MachineDef, recipe: &Recipe, items: &mut [Option<ItemStack>], state: &mut State) {
    let slots = def.layout.slots();
    machine::take(&mut items[slots.input], recipe.input().count);
    match recipe {
        Recipe::ItemToItem { output, .. } => machine::put(&mut items[slots.outputs[0]], output),
        Recipe::ItemChemicalToItem { output, chemical, per_tick, .. } => {
            if !per_tick {
                state.tank.extract(chemical.amount, false);
            }
            machine::put(&mut items[slots.outputs[0]], output);
        }
        Recipe::Combining { extra, output, .. } => {
            if let Some(i) = slots.extra {
                machine::take(&mut items[i], extra.count);
            }
            machine::put(&mut items[slots.outputs[0]], output);
        }
        Recipe::Sawing { main, secondary, chance, .. } => {
            if let Some(m) = main {
                machine::put(&mut items[slots.outputs[0]], m);
            }
            if let Some(s) = secondary
                && roll() < *chance
            {
                machine::put(&mut items[slots.outputs[1]], s);
            }
        }
        Recipe::ItemToChemical { .. } => {}
    }
    state.used_so_far = 0;
}

/// Slot positions on the machine screen, in GUI pixels from its top left.
fn slot_positions(layout: Layout) -> Vec<Option<[f32; 2]>> {
    match layout {
        Layout::ItemToItem => vec![Some([56.0, 17.0]), Some([116.0, 35.0]), Some([56.0, 53.0]), Some([8.0, 8.0]), Some([8.0, 26.0])],
        Layout::ItemChemical => {
            vec![Some([56.0, 17.0]), Some([30.0, 53.0]), Some([116.0, 35.0]), Some([56.0, 53.0]), Some([8.0, 8.0]), Some([8.0, 26.0])]
        }
        Layout::Combining => {
            vec![Some([56.0, 17.0]), Some([30.0, 35.0]), Some([116.0, 35.0]), Some([56.0, 53.0]), Some([8.0, 8.0]), Some([8.0, 26.0])]
        }
        Layout::Sawing => {
            vec![Some([56.0, 17.0]), Some([116.0, 35.0]), Some([134.0, 35.0]), Some([56.0, 53.0]), Some([8.0, 8.0]), Some([8.0, 26.0])]
        }
    }
}

fn screen_for(layout: Layout) -> Screen {
    Screen {
        width: 176.0,
        height: 166.0,
        slots: slot_positions(layout),
        inventory_y: 84.0,
        inventory_x: 8.0,
        ..Default::default()
    }
}

/// Mekanism's look in plain shapes: a progress arrow, the energy bar on the right and the
/// chemical gauge on the left (Mekanism's GUI textures are drawn by its Java widgets).
fn draw(def: &MachineDef, event: &mut ScreenDrawEvent<'_>) {
    let d = event.data;
    if d.len() < data::COUNT {
        return;
    }
    let [ox, oy] = event.origin;
    let progress = d[data::PROGRESS].max(0) as f32;
    let ticks = d[data::TICKS].max(1) as f32;
    let energy = machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]) as f32;
    let max_energy = machine::join_data(d[data::MAX_ENERGY], d[data::MAX_ENERGY + 1]).max(1) as f32;
    let draw = &mut *event.draw;
    // Progress arrow between input and output.
    let (x, y, w, h) = (ox + 79.0, oy + 38.0, 24.0, 8.0);
    draw.fill([x, y, w, h], 0xFF_37_37_37);
    draw.fill([x, y, w * (progress / ticks).min(1.0), h], 0xFF_3C_D3_3C);
    // Energy bar.
    let (x, y, w, h) = (ox + 160.0, oy + 8.0, 8.0, 68.0);
    let filled = h * (energy / max_energy).min(1.0);
    draw.fill([x, y, w, h], 0xFF_37_37_37);
    draw.fill([x, y + h - filled, w, filled], 0xFF_D0_30_30);
    // Chemical gauge.
    if def.chemical_capacity > 0 {
        let amount = d[data::CHEMICAL].max(0) as f32;
        let max = d[data::CHEMICAL_MAX].max(1) as f32;
        let tint = machine::join_data(d[data::CHEMICAL_TINT], d[data::CHEMICAL_TINT + 1]) as u32;
        let (x, y, w, h) = (ox + 30.0, oy + 8.0, 16.0, 42.0);
        let filled = h * (amount / max).min(1.0);
        draw.fill([x, y, w, h], 0xFF_37_37_37);
        draw.fill([x, y + h - filled, w, filled], 0xFF00_0000 | (tint & 0x00FF_FFFF));
    }
    let title = def.id.replace('_', " ");
    draw.text(&title, [ox + 70.0, oy + 6.0], 0xFF_40_40_40, false);
}

/// Which items a machine's slots take: only upgrades in the upgrade slots.
struct MachineSlots(&'static MachineDef);

#[mod_api::horizon_part]
impl mod_api::MenuPart for MachineSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main {
            return;
        }
        let slots = self.0.layout.slots();
        let upgrade = upgrade_type(host, event.stack).is_some();
        if slots.upgrades.contains(&event.slot) {
            event.may_place &= upgrade;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::testing::FakeHost;

    const POS: [i32; 3] = [0, 64, 0];
    const PLAYER: u128 = 7;

    /// A fake world in the `World` phase with a player online and a machine at `POS`.
    fn world(with_entity: bool) -> FakeHost {
        mod_api::__private::initialize().unwrap();
        let mut host = FakeHost::new();
        let level = host.level.level();
        host.players.join(PLAYER, 1, level);
        host.level.set_block(POS, "mekanism:enrichment_chamber");
        if with_entity {
            host.level.block_entity(POS).with_items(5);
        }
        host
    }

    /// Right-clicking a machine asks the game to open its block entity's menu for the player
    /// (`ServerPlayer.openMenu`). The fake host has no menus, so it panics naming the call: the
    /// use got all the way there. Before the fix nothing handled the use and no menu opened.
    #[test]
    #[should_panic(expected = "player_open_menu")]
    fn use_opens_the_machine_menu() {
        let _phase = mod_api::__private::PhaseOwner::scope(mod_api::__private::ModPhase::World);
        let mut host = world(true);
        open_machine_menu(&mut host, POS, PLAYER);
    }

    /// No block entity (or no such player): the click passes on to the item, nothing opens.
    #[test]
    fn use_without_block_entity_passes() {
        let _phase = mod_api::__private::PhaseOwner::scope(mod_api::__private::ModPhase::World);
        let mut host = world(false);
        assert_eq!(open_machine_menu(&mut host, POS, PLAYER), None);
        let mut host = world(true);
        assert_eq!(open_machine_menu(&mut host, POS, PLAYER + 1), None);
    }

    /// Horizon drops a container's menu silently unless its menu type has exactly the
    /// container's slot count; the screen needs a place for each slot and the data slots the
    /// tick writes. Every machine's `menu/<id>.json` must match its layout.
    #[test]
    fn menu_types_match_the_machines() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon/menu");
        for def in &MACHINES {
            let path = root.join(format!("{}.json", def.id));
            let json: Value = mod_api::serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let slots = def.layout.slots();
            assert_eq!(json["slots"].as_u64(), Some(slots.count as u64), "{}: slots", def.id);
            assert!(json["data_slots"].as_u64().unwrap_or(0) >= data::COUNT as u64, "{}: data slots", def.id);
            let results: Vec<usize> = json["results"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect();
            assert_eq!(results, slots.outputs, "{}: results", def.id);
            assert_eq!(screen_for(def.layout).slots.len(), slots.count, "{}: screen slots", def.id);
        }
    }
}
