//! The basic machines in the game: block entity types, containers, energy buffers, the
//! processing tick, menus and screens. The logic they run is in `machine.rs`, `energy.rs`,
//! `chemical.rs` and `recipe.rs`.

use crate::chemical::ChemicalTank;
use crate::machine::{self, data, Layout, MachineDef, Stack, Step, MACHINES};
use crate::recipe::{self, ItemCodec, MachineRecipe};
use mod_api::serde_json::Value;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, InteractionResult, ItemStack, LevelSide,
    MenuSlotRulesEvent, ModContainer, ModEnergyBuffer, Registrar, Screen, ScreenDrawEvent, ScreenEvent, ServerHost, Tag,
    UseWithoutItemEvent,
};
use crate::sides::{BlockSides, MENU_SLOTS};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// Where the side configuration's menu data starts, and the menu's data slot count.
const SIDE_DATA: usize = data::COUNT;
pub(crate) const DATA_SLOTS: usize = SIDE_DATA + MENU_SLOTS;

type Recipe = MachineRecipe<mod_api::Ingredient, ItemStack>;

/// Every recipe of the types the machines read, by type, as of the last reload.
pub(crate) static RECIPES: RwLock<Option<HashMap<&'static str, Vec<Recipe>>>> = RwLock::new(None);
/// The ids of [`RECIPES`], in the same order.
static RECIPE_IDS: RwLock<Option<HashMap<&'static str, Vec<String>>>> = RwLock::new(None);

pub(crate) struct GameItems<'a>(pub(crate) &'a dyn Host);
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
    let mut all_ids: HashMap<&'static str, Vec<String>> = HashMap::new();
    let kinds = MACHINES.iter().flat_map(|m| m.recipe_types.iter().chain(m.fill_types));
    for &kind in kinds {
        if by_type.contains_key(kind) {
            continue;
        }
        let (ids, list): (Vec<String>, Vec<Recipe>) = host
            .recipes_of_type(kind)
            .iter()
            .filter_map(|r| {
                crate::xp_containment::learn(&r.id, &r.json);
                Some((r.id.clone(), recipe::parse(&codec, kind, &r.json)?))
            })
            .unzip();
        all_ids.insert(kind, ids);
        by_type.insert(kind, list);
    }
    *RECIPES.write().unwrap() = Some(by_type);
    *RECIPE_IDS.write().unwrap() = Some(all_ids);
    let conversions = host
        .recipes_of_type("mekanism:energy_conversion")
        .iter()
        .filter_map(|r| {
            let input = &r.json["input"];
            let ingredient = codec.ingredient(&input["ingredient"])?;
            let count = input["count"].as_u64().unwrap_or(1).clamp(1, 64) as u32;
            let joules = r.json["output"].as_i64().filter(|j| *j > 0)?;
            Some(EnergyConversion { ingredient, count, joules })
        })
        .collect();
    *CONVERSIONS.write().unwrap() = conversions;
}

/// `mekanism:energy_conversion`: an item a machine's energy slot burns for joules.
struct EnergyConversion {
    ingredient: mod_api::Ingredient,
    count: u32,
    joules: i64,
}

static CONVERSIONS: RwLock<Vec<EnergyConversion>> = RwLock::new(Vec::new());

/// Charges a machine from the item in its energy slot: an item that holds Mekanism energy gives
/// what fits, at its rate; an item with an energy conversion recipe (redstone) is used up whole once its
/// joules fit, as Mekanism's energy slot does.
pub(crate) fn charge_from_slot(host: &dyn Host, items: &mut [Option<ItemStack>], slot: usize, energy: &mut i64, capacity: i64) {
    let Some(stack) = items.get(slot).cloned().flatten() else { return };
    let room = capacity - *energy;
    if room <= 0 {
        return;
    }
    let (taken, rest) = crate::energy_items::drain(&stack, room);
    if taken > 0 {
        *energy += taken;
        items[slot] = Some(rest);
        return;
    }
    let conversions = CONVERSIONS.read().unwrap();
    for c in conversions.iter() {
        if stack.count() >= c.count && c.joules <= room && c.ingredient.test(host, &stack) {
            *energy += c.joules;
            machine::take(&mut items[slot], c.count);
            return;
        }
    }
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
        let sides = crate::sides::ItemSlots { inputs: vec![slots.input], outputs: slots.outputs.to_vec(), energy: slots.energy, extra: slots.extra, pair: false, ..Default::default() };
        let (inputs, outputs) = crate::sides::container_slots(&sides);
        let all: Vec<usize> = (0..slots.count).collect();
        r.block_container(
            &block,
            ModContainer {
                slots: slots.count,
                faces: std::array::from_fn(|_| all.clone()),
                inputs,
                outputs,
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
        let kind = r.block_entity_type(&crate::mek_id(def.id)).blocks(&[id.as_str()]).build();
        crate::machine_sound::attach(r, &kind, &id);
        let items = crate::sides::provide(r, block, &kind, sides, charges);
        let chem = if def.chemical_capacity > 0 { crate::sides::chem_config_of(def.id) } else { None };
        let block_sides = Arc::new(BlockSides { items: Some(items), chem, fluid: None, energy: true, qe: false });
        r.block_entity_part(&kind, Machine(def, block_sides)).expect("mekanism machine type");
        if def.chemical_capacity > 0 {
            // Tubes fill the chemical tank directly, with what one of the machine's recipes uses.
            // The compressor and infuser let their tank be drained (`allowExtractingChemical`).
            let chem_sides = crate::sides::chem_config(def.id).expect("advanced machine side configuration");
            let outputs = if chem_sides.supports(crate::sides::DataType::Output) { vec![0] } else { vec![] };
            crate::transfer::provide_sided(
                r,
                block,
                &kind,
                crate::transfer::ChemicalPorts {
                    capacities: vec![def.chemical_capacity],
                    inputs: vec![0],
                    outputs,
                    accepts: Box::new(move |_, chemical| uses_chemical(def, chemical)),
                },
                chem_sides,
            );
        }
        r.menu_part(&id, MachineSlots(def));
        // Horizon opens a container's menu on right-click only for blocks whose vanilla template
        // is a container (chest, barrel, furnace...). The machines copy `minecraft:iron_block`,
        // so their use has to open the menu itself, as Mekanism's `BlockMekanism.useWithoutItem`.
        crate::use_prediction::open_menu(r, block);
        crate::security_tab::secured(&kind);
    }
}

/// Whether `stack` charges a machine from its energy slot: it holds Mekanism energy, or an
/// energy conversion recipe takes it (`EnergyInventorySlot.fillOrConvert`'s insert rule; such an
/// item also stays in the slot against automation).
pub(crate) fn charges(host: &dyn Host, stack: &ItemStack) -> bool {
    if crate::energy_items::drain(stack, i64::MAX).0 > 0 {
        return true;
    }
    CONVERSIONS.read().unwrap().iter().any(|c| c.ingredient.test(host, stack))
}

/// Whether one of `def`'s recipes takes `chemical`.
pub(crate) fn uses_chemical(def: &MachineDef, chemical: &str) -> bool {
    let guard = RECIPES.read().unwrap();
    let Some(recipes) = guard.as_ref() else { return false };
    def.recipe_types.iter().flat_map(|k| recipes.get(k).into_iter().flatten()).any(|r| r.chemical().is_some_and(|c| c.ingredient.test(chemical)))
}

/// Right-clicking a machine opens its menu (`ServerPlayer.openMenu` on its block entity).
pub(crate) struct OpenMenu;

#[mod_api::horizon_part]
impl mod_api::BlockPart for OpenMenu {
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        open_machine_menu(host, event.click.pos, event.click.player)
    }

    /// The placer owns the machine (`ISecurityTile`, `security_tab.rs`).
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        crate::security_tab::own(host, event);
    }
}

/// Opens the menu of the machine at `pos` for player `player`. `None` (the click passes on)
/// when there is no block entity or no such player; otherwise the click is spent, whether the
/// game opened the menu or refused it (another mod cancelled it, a client without the menu
/// type), as a chest's is.
pub(crate) fn open_machine_menu(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let uuid = player;
    let player = host.player(player)?;
    let level = player.level(host)?;
    let entity = host.block_entity(level, pos)?;
    let data = entity.data(&*host).unwrap_or_default();
    if !crate::security_tab::may_open(host, &data, uuid) {
        return Some(InteractionResult::Success);
    }
    // The QIO dashboard's menu is each viewer's own.
    if crate::qio_dashboard::open_block(host, uuid, level, pos).is_none() {
        let _ = player.open_menu(host, entity);
    }
    crate::security_tab::send_info(host, uuid, pos, &data);
    Some(InteractionResult::Success)
}

/// Where one process of a machine or factory finds its items: its input, the extra input
/// (combiner) or chemical item slot, and its main and secondary output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Proc {
    pub input: usize,
    pub extra: Option<usize>,
    pub outputs: [Option<usize>; 2],
}

impl Proc {
    pub(crate) fn of(slots: &machine::Slots) -> Self {
        Self { input: slots.input, extra: slots.extra, outputs: [slots.outputs.first().copied(), slots.outputs.get(1).copied()] }
    }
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
        let mut tank = crate::tanks::read_chemicals(nbt, &[capacity]).remove(0);
        // Saves from before the `chemicals` list kept one tank under `chemical`.
        if tank.is_empty()
            && let Some(Tag::Compound(c)) = nbt.get(&"chemical".into())
            && let Some(Tag::String(id)) = c.get(&"id".into())
        {
            tank.chemical = Some(id.to_string_lossy());
            tank.amount = (int(c, "amount").max(0) as u64).min(capacity);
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
        nbt.remove(&"chemical".into());
        crate::tanks::write_chemicals(nbt, std::slice::from_ref(&self.tank));
    }
}

/// Whether `block` (a path or `mekanism:` id; a factory takes its machine's) takes upgrade kind
/// `kind`: Mekanism's `AttributeUpgradeSupport` per block and the `upgrade_support` upgrade tags
/// (`default_machine`: speed, energy, muffling, experience containment; `default_advanced_machine`
/// adds chemical; `simple_machine`: speed and energy).
pub(crate) fn supports_upgrade(block: &str, kind: &str) -> bool {
    const SIMPLE: &[&str] = &["speed", "energy"];
    const DEFAULT: &[&str] = &["speed", "energy", "muffling", "xp_containment"];
    const ADVANCED: &[&str] = &["speed", "energy", "muffling", "xp_containment", "chemical"];
    let path = block.rsplit(':').next().unwrap_or(block);
    let kind = kind.strip_prefix("mekanism:").unwrap_or(kind);
    let list: &[&str] = match path {
        "purification_chamber" | "chemical_injection_chamber" | "chemical_dissolution_chamber" => ADVANCED,
        p if p.ends_with("_purifying_factory") || p.ends_with("_injecting_factory") => ADVANCED,
        "formulaic_assemblicator" | "fluidic_plenisher" => SIMPLE,
        "electric_pump" => &["speed", "energy", "filter"],
        "digital_miner" => &["speed", "energy", "anchor", "stone_generator", "xp_containment"],
        "solar_neutron_activator" | "laser_tractor_beam" => &["xp_containment"],
        "teleporter" | "quantum_entangloporter" => &["anchor"],
        "resistive_heater" | "logistical_sorter" => &["muffling"],
        "antiprotonic_nucleosynthesizer" => &["muffling", "xp_containment"],
        "dimensional_stabilizer" => &["energy"],
        "qio_importer" | "qio_exporter" => &["speed"],
        "heat_generator" | "bio_generator" | "solar_generator" | "wind_generator" | "gas_burning_generator" | "advanced_solar_generator" => &["muffling"],
        _ => DEFAULT,
    };
    list.contains(&kind)
}

/// The most of upgrade kind `kind` a block holds (`Upgrade.max`: speed, energy and chemical 8,
/// the others 1).
pub(crate) fn upgrade_max(kind: &str) -> u32 {
    match kind.strip_prefix("mekanism:").unwrap_or(kind) {
        "speed" | "energy" | "chemical" => 8,
        _ => 1,
    }
}

/// Whether `stack` may go in an upgrade slot of `block`: an upgrade the block supports.
pub(crate) fn upgrade_fits(host: &dyn Host, block: &str, stack: &ItemStack) -> bool {
    upgrade_type(host, stack).is_some_and(|kind| supports_upgrade(block, &kind))
}

pub(crate) fn upgrade_type(host: &dyn Host, stack: &ItemStack) -> Option<String> {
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
pub(crate) fn roll() -> f64 {
    let mut x = RNG.load(Ordering::Relaxed);
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    RNG.store(x, Ordering::Relaxed);
    (x >> 11) as f64 / (1u64 << 53) as f64
}

struct Machine(&'static MachineDef, Arc<BlockSides>);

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

    /// `TileEntityRecipeMachine.preRemoveSideEffects`: the contained experience drops.
    fn pre_remove_side_effects(&self, _: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::PreRemoveSideEffectsEvent<'_>) {
        crate::xp_containment::pre_remove(&event.entity.nbt, [event.pos.x, event.pos.y, event.pos.z]);
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let def = self.0;
        let server = host;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        let slots = def.layout.slots();
        if fields.items.len() < slots.count {
            fields.items.resize(slots.count, None);
        }
        if fields.data.len() < DATA_SLOTS {
            fields.data.resize(DATA_SLOTS, 0);
        }
        let mut state = State::read(&fields.nbt, def.chemical_capacity);
        let installed = crate::upgrade_install::tick(&*server, def.id, &mut fields.items, slots.upgrades, &mut fields.nbt);
        let upgrades = installed.upgrades();
        crate::xp_containment::tick(server, event.pos, &mut fields.nbt, installed.has(crate::xp_containment::UPGRADE));
        crate::upgrade_install::send(server, event.pos, &mut fields.nbt);
        let host: &dyn Host = &*server;
        let ticks_required = def.ticks_required(&upgrades);
        let per_tick = def.energy_per_tick(&upgrades);
        let capacity = def.max_energy(&upgrades);
        crate::sides::note_energy_capacity(&mut fields.nbt, capacity);
        state.energy = state.energy.clamp(0, capacity);
        charge_from_slot(host, &mut fields.items, slots.energy, &mut state.energy, def.max_energy(&upgrades));
        // `CachedRecipe.setCanHolderFunction(this::canFunction)`: held by redstone, the machine
        // does nothing this tick and keeps its progress.
        let can_function = crate::redstone::check_here(server, event.pos, &mut fields.nbt);

        let mut active = false;
        let mut issues = 0;
        let guard = RECIPES.read().unwrap();
        if let Some(recipes) = guard.as_ref().filter(|_| can_function) {
            let proc = Proc::of(&slots);
            fill_tank(def, recipes, host, &mut fields.items, &mut state.tank, slots.extra);
            let found = find_recipe(def, recipes, host, &fields.items, &state.tank, proc);
            let can_run = found.is_some_and(|r| outputs_fit(r, &fields.items, host, proc));
            let use_now = crate::energy::chemical_use(def.id, def.base_ticks, &upgrades, def.chemical_upgrades, state.used_so_far, state.progress);
            issues = recipe_issues(def, recipes, host, &fields.items, &state.tank, proc, u64::from(use_now), state.energy < per_tick);
            // Chemical a per-tick recipe uses this tick, checked before the energy is spent.
            let mut chemical_now = 0;
            let mut units = 0;
            let mut can_run = can_run;
            if let Some(Recipe::ItemChemicalToItem { chemical, per_tick: true, .. }) = found {
                units = use_now;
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
                (Step::Finished, Some(recipe)) => {
                    finish(recipe, &mut fields.items, &mut state.tank, proc, recipes, &mut fields.nbt, 0);
                    state.used_so_far = 0;
                }
                (Step::Idle, _) => state.used_so_far = 0,
                _ => {}
            }
        }
        drop(guard);

        // Mekanism's `active` block state lights the machine's front while it runs.
        if let Some(level) = host.level(host.dimension()) {
            crate::active::show(server, level, event.pos, active);
            if let Some(items) = &self.1.items {
                crate::sides::eject_items(server, level, event.pos, &fields.nbt, items, &mut fields.items);
            }
            // `TileEntityMekanism.getRedstoneLevel`: the inventory's slots (upgrades are not in it).
            let signal = crate::comparator::from_items(&*server, &fields.items[..slots.upgrades[0].min(fields.items.len())]);
            crate::comparator::report(server, level, event.pos, signal);
        }
        state.write(&mut fields.nbt);
        let [e0, e1] = machine::split_data(state.energy);
        let [m0, m1] = machine::split_data(def.max_energy(&upgrades));
        // What the tank holds, by its index (clients take the tint and name from it).
        let held = crate::chemical::resource_index(state.tank.chemical.as_deref().filter(|_| state.tank.amount > 0));
        let values = [
            state.progress as i32,
            ticks_required.min(0xFFFF) as i32,
            e0,
            e1,
            m0,
            m1,
            state.tank.amount.min(0xFFFF) as i32,
            def.chemical_capacity.min(0xFFFF) as i32,
            held,
            issues,
        ];
        fields.data[..data::COUNT].copy_from_slice(&values);
        fields.data[SIDE_DATA..DATA_SLOTS].copy_from_slice(&crate::sides::menu_data(&fields.nbt, &self.1));
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        let upgrades = self.0.layout.slots().upgrades;
        if event.context.id == DUMP_ID {
            // `TileEntityMetallurgicInfuser.dump`.
            if dump_button(self.0).is_some() {
                crate::radiation::dump_or_clear(host, event.context.pos, &mut fields.nbt);
                *event.entity = fields;
            }
            return;
        }
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, upgrades, event.context) || crate::sides::press(&mut fields.nbt, &self.1, event.context.id) {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(screen_for(self.0))
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::machine_screen::click(&crate::machine_screen::Spec::machine(self.0), event.at, event.right)
            .or_else(|| crate::side_screen::screen_click(host, event, SIDE_DATA, 176.0))
            .or_else(|| dump_button(self.0).filter(|r| crate::mb_screen::inside(event.at, *r)).map(|_| DUMP_ID))
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() >= data::COUNT {
            event.lines.extend(crate::gui::warning_tooltip(host, event.at, 176.0, &warnings(d[data::ISSUES])));
            let energy = machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]);
            let max = machine::join_data(d[data::MAX_ENERGY], d[data::MAX_ENERGY + 1]);
            let running = u32::from(d[data::PROGRESS] > 0);
            let redstone = crate::sides::shown_redstone(&d[SIDE_DATA.min(d.len())..]);
            let lines = crate::machine_screen::tooltip(host, &crate::machine_screen::Spec::machine(self.0), running, energy, max, event.at, redstone);
            event.lines.extend(lines);
        }
        crate::side_screen::screen_tooltip(host, event, SIDE_DATA, 176.0);
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        draw(host, self.0, event);
        if let Some(r) = dump_button(self.0) {
            draw_dump_button(&mut *event.draw, event.origin, r);
        }
        let redstone = crate::sides::shown_redstone(&event.data[SIDE_DATA.min(event.data.len())..]);
        crate::machine_screen::draw(host, crate::machine_screen::Spec::machine(self.0), &mut *event.draw, event.origin, redstone);
        crate::side_screen::screen_draw(host, event, SIDE_DATA, 176.0);
    }
}

/// Fills the chemical tank from the item in the extra slot, when the item converts to a
/// chemical one of this machine's recipes uses (`ItemStackToChemicalRecipe`).
pub(crate) fn fill_tank(def: &MachineDef, recipes: &HashMap<&str, Vec<Recipe>>, host: &dyn Host, items: &mut [Option<ItemStack>], tank: &mut ChemicalTank, extra: Option<usize>) {
    if def.layout != Layout::ItemChemical {
        return;
    }
    let Some(slot) = extra else { return };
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
            if used && tank.insert(&output.id, output.amount, true) == output.amount {
                tank.insert(&output.id, output.amount, false);
                machine::take(&mut items[slot], input.count);
                return;
            }
        }
    }
}

pub(crate) fn find_recipe<'a>(def: &MachineDef, recipes: &'a HashMap<&str, Vec<Recipe>>, host: &dyn Host, items: &[Option<ItemStack>], tank: &ChemicalTank, proc: Proc) -> Option<&'a Recipe> {
    let input = items[proc.input].as_ref()?;
    def.recipe_types.iter().flat_map(|k| recipes.get(k).into_iter().flatten()).find(|r| {
        let main = r.input();
        if input.count() < main.count || !main.ingredient.test(host, input) {
            return false;
        }
        match r {
            Recipe::Combining { extra, .. } => proc.extra.and_then(|i| items[i].as_ref()).is_some_and(|s| s.count() >= extra.count && extra.ingredient.test(host, s)),
            Recipe::ItemChemicalToItem { chemical, per_tick, .. } => {
                tank.holds(&chemical.ingredient) && (*per_tick || tank.amount >= chemical.amount)
            }
            _ => true,
        }
    })
}

pub(crate) fn outputs_fit(recipe: &Recipe, items: &[Option<ItemStack>], host: &dyn Host, proc: Proc) -> bool {
    let fits = |slot: Option<usize>, out: &ItemStack, max: u32| slot.is_some_and(|i| machine::fits(&items[i], out, max));
    let max = |s: &ItemStack| host.max_stack_size(s.item()).unwrap_or(64);
    match recipe {
        Recipe::ItemToItem { output, .. } | Recipe::ItemChemicalToItem { output, .. } | Recipe::Combining { output, .. } => {
            fits(proc.outputs[0], output, max(output))
        }
        Recipe::Sawing { main, secondary, .. } => {
            main.as_ref().is_none_or(|m| fits(proc.outputs[0], m, max(m)))
                && secondary.as_ref().is_none_or(|s| fits(proc.outputs[1], s, max(s)))
        }
        Recipe::ItemToChemical { .. } => false,
    }
}

/// Why a machine or a factory's process doesn't run (`CachedRecipe.OperationTracker.RecipeError`),
/// as bits of its menu data.
pub(crate) mod warn {
    /// `NOT_ENOUGH_INPUT`.
    pub const INPUT: i32 = 1;
    /// `NOT_ENOUGH_OUTPUT_SPACE`, and the sawmill's `NOT_ENOUGH_SPACE_SECONDARY_OUTPUT_ERROR`.
    pub const OUTPUT: i32 = 1 << 1;
    pub const SECOND_OUTPUT: i32 = 1 << 2;
    /// `INPUT_DOESNT_PRODUCE_OUTPUT`.
    pub const MISMATCH: i32 = 1 << 3;
    /// `NOT_ENOUGH_SECONDARY_INPUT`: the combiner's second item or the chemical.
    pub const EXTRA: i32 = 1 << 4;
    /// `NOT_ENOUGH_ENERGY`.
    pub const ENERGY: i32 = 1 << 5;
    /// `GLOBAL_ERROR_TYPES` of a factory: one for all its processes.
    pub const GLOBAL: i32 = EXTRA | ENERGY;
}

/// The warning tab's lines for `issues`, as `gui.mekanism.issues.<key>`, in `WarningType`'s
/// order.
pub(crate) fn warnings(issues: i32) -> Vec<&'static str> {
    [
        (warn::MISMATCH, "input_doesnt_produce_output"),
        (warn::INPUT | warn::EXTRA, "no_recipe"),
        (warn::OUTPUT | warn::SECOND_OUTPUT, "no_space"),
        (warn::ENERGY, "no_energy"),
    ]
    .into_iter()
    .filter(|(bits, _)| issues & bits != 0)
    .map(|(_, key)| key)
    .collect()
}

/// `OutputHelper.calculateOperationsCanSupport` for one `out` into a slot that holds `held`
/// (which stacks to `held_max`): no room is `full`, another item in the way a mismatch.
fn output_issue<S: machine::Stack>(held: Option<&S>, held_max: u32, out: &S, full: i32) -> i32 {
    match held {
        None => 0,
        Some(h) if h.count() >= held_max => full,
        Some(h) if !h.stacks_with(out) => warn::MISMATCH,
        Some(h) if h.count() + out.count() > held_max => full,
        Some(_) => 0,
    }
}

/// The [`warn`] bits of the recipe whose inputs are all there in kind; without one, none. All of
/// its errors at once, as Mekanism finds them while the screen is open
/// (`TileEntityRecipeMachine.shouldRecheckAllErrors`). `units` is what a per-tick recipe
/// multiplies its chemical by this tick, `no_energy` whether a tick's joules are missing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn recipe_issues(
    def: &MachineDef, recipes: &HashMap<&str, Vec<Recipe>>, host: &dyn Host, items: &[Option<ItemStack>], tank: &ChemicalTank, proc: Proc, units: u64, no_energy: bool,
) -> i32 {
    let Some(input) = items[proc.input].as_ref() else { return 0 };
    let extra = proc.extra.and_then(|i| items[i].as_ref());
    let in_kind = |r: &&Recipe| {
        r.input().ingredient.test(host, input)
            && match r {
                Recipe::Combining { extra: e, .. } => extra.is_some_and(|s| e.ingredient.test(host, s)),
                Recipe::ItemChemicalToItem { chemical, .. } => tank.holds(&chemical.ingredient),
                _ => true,
            }
    };
    // The recipe that runs, else the first that only lacks amounts.
    let found = find_recipe(def, recipes, host, items, tank, proc)
        .or_else(|| def.recipe_types.iter().flat_map(|k| recipes.get(k).into_iter().flatten()).find(in_kind));
    let Some(recipe) = found else { return 0 };
    let mut out = if no_energy { warn::ENERGY } else { 0 };
    if input.count() < recipe.input().count {
        out |= warn::INPUT;
    }
    let short = match recipe {
        Recipe::Combining { extra: e, .. } => extra.is_none_or(|s| s.count() < e.count),
        Recipe::ItemChemicalToItem { chemical, per_tick, .. } => tank.amount < chemical.amount * if *per_tick { units } else { 1 },
        _ => false,
    };
    if short {
        out |= warn::EXTRA;
    }
    let output = |slot: Option<usize>, stack: &ItemStack, full: i32| {
        let held = slot.and_then(|i| items[i].as_ref());
        output_issue(held, held.and_then(|h| host.max_stack_size(h.item())).unwrap_or(64), stack, full)
    };
    out | match recipe {
        Recipe::ItemToItem { output: o, .. } | Recipe::ItemChemicalToItem { output: o, .. } | Recipe::Combining { output: o, .. } => output(proc.outputs[0], o, warn::OUTPUT),
        Recipe::Sawing { main, secondary, .. } => {
            main.as_ref().map_or(0, |m| output(proc.outputs[0], m, warn::OUTPUT)) | secondary.as_ref().map_or(0, |s| output(proc.outputs[1], s, warn::SECOND_OUTPUT))
        }
        Recipe::ItemToChemical { .. } => 0,
    }
}

/// `slot.warning`: the warning frame over the slot whose item is at `place`.
pub(crate) fn slot_warning(draw: &mut dyn mod_api::DrawContext, origin: [f32; 2], place: Option<[f32; 2]>) {
    if let Some([x, y]) = place {
        draw.sprite("mekanism:slot/warning", [0.0, 0.0, 18.0, 18.0], [origin[0] + x - 1.0, origin[1] + y - 1.0, 18.0, 18.0], None);
    }
}

/// Applies a finished operation (takes the inputs, gives the outputs) and counts its recipe for
/// the experience of process `p` (`RecipeCacheLookupMonitor`).
pub(crate) fn finish(
    recipe: &Recipe, items: &mut [Option<ItemStack>], tank: &mut ChemicalTank, proc: Proc, recipes: &HashMap<&'static str, Vec<Recipe>>, nbt: &mut Compound, p: usize,
) {
    let before = crate::xp_containment::held(items, proc.outputs.into_iter().flatten());
    apply(recipe, items, tank, proc);
    let after = crate::xp_containment::held(items, proc.outputs.into_iter().flatten());
    let ids = RECIPE_IDS.read().unwrap();
    let id = recipes.iter().find_map(|(kind, list)| {
        let i = list.iter().position(|r| std::ptr::eq(r, recipe))?;
        ids.as_ref()?.get(kind)?.get(i)
    });
    if let Some(id) = id {
        crate::xp_containment::made(nbt, id, 1, p, Some((before, after)));
    }
}

fn apply(recipe: &Recipe, items: &mut [Option<ItemStack>], tank: &mut ChemicalTank, proc: Proc) {
    machine::take(&mut items[proc.input], recipe.input().count);
    let put = |items: &mut [Option<ItemStack>], slot: Option<usize>, out: &ItemStack| {
        if let Some(i) = slot {
            machine::put(&mut items[i], out);
        }
    };
    match recipe {
        Recipe::ItemToItem { output, .. } => put(items, proc.outputs[0], output),
        Recipe::ItemChemicalToItem { output, chemical, per_tick, .. } => {
            if !per_tick {
                tank.extract(chemical.amount, false);
            }
            put(items, proc.outputs[0], output);
        }
        Recipe::Combining { extra, output, .. } => {
            if let Some(i) = proc.extra {
                machine::take(&mut items[i], extra.count);
            }
            put(items, proc.outputs[0], output);
        }
        Recipe::Sawing { main, secondary, chance, .. } => {
            if let Some(m) = main {
                put(items, proc.outputs[0], m);
            }
            if let Some(sec) = secondary
                && roll() < *chance
            {
                put(items, proc.outputs[1], sec);
            }
        }
        Recipe::ItemToChemical { .. } => {}
    }
}

const SMELTER: &str = "energized_smelter";

/// Whether a smelting recipe takes `stack`.
pub(crate) fn smelts(host: &dyn Host, stack: &ItemStack) -> bool {
    let recipes = RECIPES.read().unwrap();
    recipes.as_ref().and_then(|r| r.get("minecraft:smelting")).is_some_and(|all| all.iter().any(|r| r.input().ingredient.test(host, stack)))
}

/// A tick of smelting outside a block (the Robit's `recipeCacheLookupMonitor`), from slot
/// `slots[0]` into `slots[1]` at the energized smelter's use; `nbt` keeps the experience.
pub(crate) fn smelt_step(host: &dyn Host, items: &mut [Option<ItemStack>], slots: [usize; 2], energy: &mut i64, progress: &mut u32, ticks: u32, nbt: &mut Compound) {
    let recipes = RECIPES.read().unwrap();
    let (Some(recipes), Some(def)) = (recipes.as_ref(), machine::MACHINES.iter().find(|m| m.id == SMELTER)) else { return };
    let proc = Proc { input: slots[0], extra: None, outputs: [Some(slots[1]), None] };
    let mut tank = ChemicalTank::new(0);
    let recipe = find_recipe(def, recipes, host, items, &tank, proc);
    let can_run = recipe.is_some_and(|r| outputs_fit(r, items, host, proc));
    let per_tick = crate::config::usage::ENERGIZED_SMELTER.get();
    if machine::process(energy, progress, per_tick, ticks, can_run) == machine::Step::Finished
        && let Some(recipe) = recipe
    {
        finish(recipe, items, &mut tank, proc, recipes, nbt, 0);
    }
}

/// The [`warn`] bits of [`smelt_step`]'s recipe.
pub(crate) fn smelt_issues(host: &dyn Host, items: &[Option<ItemStack>], slots: [usize; 2], energy: i64) -> i32 {
    let recipes = RECIPES.read().unwrap();
    let (Some(recipes), Some(def)) = (recipes.as_ref(), machine::MACHINES.iter().find(|m| m.id == SMELTER)) else { return 0 };
    let proc = Proc { input: slots[0], extra: None, outputs: [Some(slots[1]), None] };
    recipe_issues(def, recipes, host, items, &ChemicalTank::new(0), proc, 1, energy < crate::config::usage::ENERGIZED_SMELTER.get())
}

/// Where the upgrade slots sit: off the screen, as Mekanism keeps them in the upgrade window
/// (`machine_screen.rs`). Not `None`: Horizon refuses every click on a slot a screen hides.
const OFF_SCREEN: Option<[f32; 2]> = Some([-10_000.0, -10_000.0]);

/// Slot positions on the machine screen, in GUI pixels from its top left.
fn slot_positions(def: &MachineDef) -> Vec<Option<[f32; 2]>> {
    match def.layout {
        Layout::ItemToItem => vec![Some([56.0, 17.0]), Some([116.0, 35.0]), Some([56.0, 53.0]), OFF_SCREEN, OFF_SCREEN],
        // `TileEntityMetallurgicInfuser`, else `TileEntityAdvancedElectricMachine`.
        Layout::ItemChemical if is_infuser(def) => {
            vec![Some([51.0, 43.0]), Some([17.0, 35.0]), Some([109.0, 43.0]), Some([143.0, 35.0]), OFF_SCREEN, OFF_SCREEN]
        }
        Layout::ItemChemical => {
            vec![Some([64.0, 17.0]), Some([64.0, 53.0]), Some([116.0, 35.0]), Some([39.0, 35.0]), OFF_SCREEN, OFF_SCREEN]
        }
        Layout::Combining => {
            vec![Some([56.0, 17.0]), Some([30.0, 35.0]), Some([116.0, 35.0]), Some([56.0, 53.0]), OFF_SCREEN, OFF_SCREEN]
        }
        Layout::Sawing => {
            vec![Some([56.0, 17.0]), Some([116.0, 35.0]), Some([134.0, 35.0]), Some([56.0, 53.0]), OFF_SCREEN, OFF_SCREEN]
        }
    }
}

/// The metallurgic infuser has a screen of its own (`GuiMetallurgicInfuser`).
fn is_infuser(def: &MachineDef) -> bool {
    def.id == "metallurgic_infuser"
}

/// The dump button's id (clear of the sort and side configuration ids).
pub(crate) const DUMP_ID: i32 = 70;

/// `dumpButton(16, 59)` of `GuiMetallurgicInfuser`, 21 × 10; the compressor, purification and
/// injection chambers have none (`GuiAdvancedElectricMachine`).
fn dump_button(def: &MachineDef) -> Option<[f32; 4]> {
    is_infuser(def).then_some([16.0, 59.0, 21.0, 10.0])
}

/// `GuiMekanismTile.dumpButton`: the icon alone, at `r` of the screen.
pub(crate) fn draw_dump_button(draw: &mut dyn mod_api::DrawContext, [ox, oy]: [f32; 2], r: [f32; 4]) {
    let at = [ox + r[0], oy + r[1], r[2], r[3]];
    if !draw.sprite("mekanism:button/dump", [0.0, 0.0, 21.0, 10.0], at, None) {
        crate::mb_screen::button(draw, at, "", true, 0xFF_40_40_40);
    }
}

/// The chemical bar with its frame: `GuiMetallurgicInfuser`'s 4 × 52 at (7, 15), else
/// `GuiAdvancedElectricMachine`'s 6 × 12 at (68, 36), between its two item slots.
fn chemical_bar_rect(def: &MachineDef) -> [f32; 4] {
    if is_infuser(def) { [7.0, 15.0, 6.0, 54.0] } else { [68.0, 36.0, 8.0, 14.0] }
}

fn screen_for(def: &MachineDef) -> Screen {
    Screen {
        width: 176.0,
        height: 166.0,
        slots: crate::machine::screen_slots(slot_positions(def)),
        inventory_y: 84.0,
        inventory_x: 8.0,
        own_background: true,
        own_labels: true,
        ..Default::default()
    }
}

/// Mekanism's look from its sprites: panel and coloured slots, a progress bar, the energy bar
/// on the right and the chemical bar.
fn draw(host: &dyn mod_api::ClientHost, def: &MachineDef, event: &mut ScreenDrawEvent<'_>) {
    let d = event.data;
    if d.len() < data::COUNT {
        return;
    }
    let [ox, oy] = event.origin;
    let slots = def.layout.slots();
    let mut shown = slot_positions(def);
    for i in slots.upgrades {
        shown[i] = None;
    }
    crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &shown, |i| {
        if i == slots.input {
            crate::gui::SlotKind::Input
        } else if slots.outputs.contains(&i) {
            crate::gui::SlotKind::Output
        } else if i == slots.energy {
            crate::gui::SlotKind::Power
        } else if Some(i) == slots.extra {
            crate::gui::SlotKind::Extra
        } else {
            crate::gui::SlotKind::Normal
        }
    }, [8.0, 84.0]);
    let progress = d[data::PROGRESS].max(0) as f32;
    let ticks = d[data::TICKS].max(1) as f32;
    let energy = machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]) as f32;
    let max_energy = machine::join_data(d[data::MAX_ENERGY], d[data::MAX_ENERGY + 1]).max(1) as f32;
    let draw = &mut *event.draw;
    let issues = d[data::ISSUES];
    for (bit, slot) in [
        (warn::INPUT, Some(slots.input)),
        (warn::EXTRA, slots.extra.filter(|_| def.chemical_capacity == 0)),
        (warn::OUTPUT, slots.outputs.first().copied()),
        (warn::SECOND_OUTPUT, slots.outputs.get(1).copied()),
    ] {
        if issues & bit != 0 {
            slot_warning(draw, event.origin, slot.and_then(|i| shown[i]));
        }
    }
    // `GuiElectricMachine`: the up arrow from the energy slot to the input, the progress bar
    // between input and output, and the vertical power bar on the right.
    if matches!(def.layout, Layout::ItemToItem) && !draw.sprite("mekanism:arrow/up", [0.0, 0.0, 8.0, 10.0], [ox + 68.0, oy + 38.0, 8.0, 10.0], None) {
        draw.fill([ox + 71.0, oy + 39.0, 2.0, 8.0], 0xFF_37_37_37);
    }
    let (kind, at) = if is_infuser(def) { ("right", [ox + 72.0, oy + 47.0]) } else { ("bar", [ox + 86.0, oy + 38.0]) };
    if issues & warn::MISMATCH != 0 {
        crate::gui::progress_warned(draw, kind, at, progress / ticks);
    } else {
        crate::gui::progress_of(draw, kind, at, progress / ticks);
    }
    let bar = [ox + 164.0, oy + if is_infuser(def) { 15.0 } else { 16.0 }, 6.0, 54.0];
    crate::gui::power_bar(draw, bar, energy / max_energy);
    if issues & warn::ENERGY != 0 {
        crate::gui::bar_warning(draw, bar, energy / max_energy);
    }
    crate::gui::retip(crate::gui::Tip::Energy(energy.max(0.0) as u64, max_energy as u64));
    // `GuiChemicalBar`.
    if def.chemical_capacity > 0 {
        let amount = d[data::CHEMICAL].max(0) as f32;
        let max = d[data::CHEMICAL_MAX].max(1) as f32;
        let id = crate::chemical::resource_at(d[data::CHEMICAL_ID]);
        let tint = id.map_or(0, crate::chemical::tint);
        let fill = crate::gui::Fill::of_resource(d[data::CHEMICAL_ID], true);
        let [x, y, w, h] = chemical_bar_rect(def);
        crate::gui::chemical_bar(draw, [ox + x, oy + y, w, h], amount / max, tint, fill, issues & warn::EXTRA != 0);
        crate::gui::tank(0);
        // Its tooltip: the chemical's name and amount.
        let name = crate::chemical::resource_name(host, d[data::CHEMICAL_ID], true);
        crate::gui::retip(crate::gui::Tip::Amount { key: name, amount: amount as u64 });
    }
    crate::gui::warning_tab(draw, event.origin, 176.0, &warnings(issues));
}

/// Which items a machine's slots take: only upgrades in the upgrade slots.
struct MachineSlots(&'static MachineDef);

#[mod_api::horizon_part]
impl mod_api::MenuPart for MachineSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, self.0.id, self.0.layout.slots().upgrades, event);
    }
}

#[cfg(test)]
mod warning_tests {
    use super::*;

    #[derive(Clone)]
    struct S(&'static str, u32);
    impl machine::Stack for S {
        fn count(&self) -> u32 {
            self.1
        }
        fn with_count(&self, count: u32) -> Self {
            S(self.0, count)
        }
        fn stacks_with(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    #[test]
    fn an_output_is_full_or_holds_something_else() {
        let issue = |held: Option<S>, out: S| output_issue(held.as_ref(), 64, &out, warn::OUTPUT);
        assert_eq!(issue(None, S("dust", 2)), 0);
        assert_eq!(issue(Some(S("dust", 62)), S("dust", 2)), 0);
        assert_eq!(issue(Some(S("dust", 63)), S("dust", 2)), warn::OUTPUT);
        assert_eq!(issue(Some(S("ingot", 1)), S("dust", 2)), warn::MISMATCH);
        // A full slot has no room, whatever is in it.
        assert_eq!(issue(Some(S("ingot", 64)), S("dust", 2)), warn::OUTPUT);
    }

    #[test]
    fn warnings_keep_mekanisms_order_and_merge_kinds() {
        assert_eq!(warnings(0), Vec::<&str>::new());
        assert_eq!(warnings(warn::INPUT | warn::EXTRA), ["no_recipe"]);
        assert_eq!(warnings(warn::ENERGY | warn::SECOND_OUTPUT | warn::MISMATCH), ["input_doesnt_produce_output", "no_space", "no_energy"]);
    }
}

/// Tests on the SDK's fake host. The launcher refuses any SDK feature request, even under
/// `[dev-dependencies]`, so these build only from `tools/host_tests.py`, which turns on `testing`.
#[cfg(all(test, host_tests))]
mod host_tests {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_go_only_where_mekanism_supports_them() {
        // `default_machine`: no chemical upgrade in the osmium compressor or crusher.
        assert!(supports_upgrade("osmium_compressor", "mekanism:speed"));
        assert!(!supports_upgrade("osmium_compressor", "mekanism:chemical"));
        assert!(!supports_upgrade("crusher", "mekanism:anchor"));
        // `default_advanced_machine`, also for their factories.
        assert!(supports_upgrade("purification_chamber", "mekanism:chemical"));
        assert!(supports_upgrade("mekanism:elite_injecting_factory", "mekanism:chemical"));
        assert!(supports_upgrade("mekanism:chemical_dissolution_chamber", "mekanism:chemical"));
        assert!(!supports_upgrade("mekanism:chemical_oxidizer", "mekanism:chemical"));
        // Special lists.
        assert!(!supports_upgrade("mekanism:antiprotonic_nucleosynthesizer", "mekanism:speed"));
        assert!(supports_upgrade("mekanism:solar_neutron_activator", "mekanism:xp_containment"));
        assert!(!supports_upgrade("mekanism:solar_neutron_activator", "mekanism:speed"));
        assert!(supports_upgrade("electric_pump", "mekanism:filter"));
        assert_eq!((upgrade_max("mekanism:speed"), upgrade_max("mekanism:muffling")), (8, 1));
    }

    /// A machine saved before the `chemicals` list keeps its chemical, cut to its tank, and
    /// writes it back in the new place.
    #[test]
    fn old_saves_keep_their_chemical() {
        let mut nbt = Compound::new();
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String("mekanism:osmium".into()));
        c.insert("amount".into(), Tag::Long(500));
        nbt.insert("chemical".into(), Tag::Compound(c));
        let state = State::read(&nbt, 210);
        assert_eq!((state.tank.chemical.as_deref(), state.tank.amount), (Some("mekanism:osmium"), 210));
        let mut out = Compound::new();
        state.write(&mut out);
        assert!(!out.contains_key(&"chemical".into()));
        assert_eq!(State::read(&out, 210).tank, state.tank);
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
            assert!(json["data_slots"].as_u64().unwrap_or(0) >= DATA_SLOTS as u64, "{}: data slots", def.id);
            let results: Vec<usize> = json["results"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect();
            assert_eq!(results, slots.outputs, "{}: results", def.id);
            let screen = screen_for(def);
            assert_eq!(screen.slots.len(), slots.count, "{}: screen slots", def.id);
            crate::gui::assert_slots_inside(def.id, [screen.width, screen.height], screen.inventory_y, &screen.slots);
            // The chemical bar keeps clear of the title (y 6 to 14) and of every slot.
            if def.chemical_capacity > 0 {
                let [x, y, w, h] = chemical_bar_rect(def);
                let bars = [Some([x, y, w, h]), dump_button(def)];
                assert_eq!(bars[1].is_some(), def.id == "metallurgic_infuser");
                assert!(y >= 14.0, "{}: the chemical bar over the title", def.id);
                for [x, y, w, h] in bars.into_iter().flatten() {
                    for [sx, sy] in screen.slots.iter().flatten() {
                        assert!(sx + 17.0 <= x || sx - 1.0 >= x + w || sy + 17.0 <= y || sy - 1.0 >= y + h, "{}: the chemical bar or dump button over a slot", def.id);
                    }
                }
            }
        }
    }
}
