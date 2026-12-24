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
/// what fits; an item with an energy conversion recipe (redstone) is used up whole once its
/// joules fit, as Mekanism's energy slot does.
pub(crate) fn charge_from_slot(host: &dyn Host, items: &mut [Option<ItemStack>], slot: usize, energy: &mut i64, capacity: i64) {
    let Some(stack) = items.get(slot).cloned().flatten() else { return };
    let room = capacity - *energy;
    if room <= 0 {
        return;
    }
    if let Some(stored) = crate::energy_items::stored(&stack) {
        let (taken, rest) = crate::energy_items::discharge(&stack, stored, room);
        if taken > 0 {
            *energy += taken;
            items[slot] = Some(rest);
        }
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
    if let Some(stored) = crate::energy_items::stored(stack) {
        return stored > 0;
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
    let _ = player.open_menu(host, entity);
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

/// The upgrades in a machine's upgrade slots: `mekanism:upgrade` items with their
/// `mekanism:upgrade_type` component, a stack's count being how many are installed.
pub(crate) fn upgrades_in(items: &[Option<ItemStack>], slots: [usize; 2], host: &dyn Host) -> Upgrades {
    let mut up = Upgrades::default();
    for i in slots {
        let Some(stack) = items.get(i).and_then(Option::as_ref) else { continue };
        let Some(kind) = upgrade_type(host, stack) else { continue };
        add_upgrade(&mut up, &kind, stack.count());
    }
    clamp_upgrades(up)
}

/// What the upgrade slots hold, kind and count (`None`: empty, not an upgrade, or the same slot
/// twice for a block with one).
pub(crate) fn upgrade_slots(items: &[Option<ItemStack>], slots: [usize; 2], host: &dyn Host) -> [Option<(String, u32)>; 2] {
    let one = |i: usize| items.get(i).and_then(Option::as_ref).and_then(|s| Some((upgrade_type(host, s)?, s.count())));
    [one(slots[0]), if slots[1] == slots[0] { None } else { one(slots[1]) }]
}

/// [`upgrades_in`] counting only what is installed (`upgrade_install.rs`), after this tick's
/// install step, which `nbt` keeps (and [`crate::sides::menu_data`] shows the install arrow
/// from).
pub(crate) fn installed_upgrades(items: &[Option<ItemStack>], slots: [usize; 2], nbt: &mut Compound, host: &dyn Host) -> Upgrades {
    let now = upgrade_slots(items, slots, host);
    let prev = crate::upgrade_install::Install::read(nbt);
    let st = crate::upgrade_install::step(prev.clone(), &now, upgrade_max);
    if prev.as_ref() != Some(&st) {
        st.write(nbt);
    }
    let mut up = Upgrades::default();
    for (i, slot) in now.iter().enumerate() {
        let Some((kind, count)) = slot else { continue };
        add_upgrade(&mut up, kind, st.installed(i, kind, *count));
    }
    clamp_upgrades(up)
}

fn add_upgrade(up: &mut Upgrades, kind: &str, n: u32) {
    let n = n.min(upgrade_max(kind));
    match kind {
        "mekanism:speed" => up.speed += n,
        "mekanism:energy" => up.energy += n,
        "mekanism:chemical" => up.chemical += n,
        "mekanism:muffling" => up.muffling += n,
        _ => {}
    }
}

fn clamp_upgrades(mut up: Upgrades) -> Upgrades {
    up.speed = up.speed.min(upgrade_max("speed"));
    up.energy = up.energy.min(upgrade_max("energy"));
    up.chemical = up.chemical.min(upgrade_max("chemical"));
    up.muffling = up.muffling.min(upgrade_max("muffling"));
    up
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
        if fields.data.len() < DATA_SLOTS {
            fields.data.resize(DATA_SLOTS, 0);
        }
        let mut state = State::read(&fields.nbt, def.chemical_capacity);
        let upgrades = installed_upgrades(&fields.items, slots.upgrades, &mut fields.nbt, host);
        let ticks_required = def.ticks_required(&upgrades);
        let per_tick = def.energy_per_tick(&upgrades);
        // The buffer Horizon fills holds the most any upgrades need; Mekanism's own capacity
        // follows the upgrades installed, so cap what this machine keeps to that.
        state.energy = state.energy.min(def.max_energy(&upgrades)).max(0);
        charge_from_slot(host, &mut fields.items, slots.energy, &mut state.energy, def.max_energy(&upgrades));
        // `CachedRecipe.setCanHolderFunction(this::canFunction)`: held by redstone, the machine
        // does nothing this tick and keeps its progress.
        let can_function = crate::redstone::check_here(server, event.pos, &mut fields.nbt);

        let mut active = false;
        let guard = RECIPES.read().unwrap();
        if let Some(recipes) = guard.as_ref().filter(|_| can_function) {
            let proc = Proc::of(&slots);
            fill_tank(def, recipes, host, &mut fields.items, &mut state.tank, slots.extra);
            let found = find_recipe(def, recipes, host, &fields.items, &state.tank, proc);
            let can_run = found.is_some_and(|r| outputs_fit(r, &fields.items, host, proc));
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
                (Step::Finished, Some(recipe)) => {
                    finish(recipe, &mut fields.items, &mut state.tank, proc);
                    state.used_so_far = 0;
                }
                (Step::Idle, _) => state.used_so_far = 0,
                _ => {}
            }
        }
        drop(guard);

        // Mekanism's `active` block state lights the machine's front while it runs.
        let active_text = if active { "true" } else { "false" };
        if let Some(level) = host.level(host.dimension()) {
            if level.block_property(host, event.pos, "active").is_some_and(|v| v != active_text) {
                server.set_block_property(event.pos, "active", active_text);
            }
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
        let [t0, t1] = [crate::chemical::resource_index(state.tank.chemical.as_deref().filter(|_| state.tank.amount > 0)), 0];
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
        if crate::machine_screen::press(host, &mut fields.items, upgrades, event.context) || crate::sides::press(&mut fields.nbt, &self.1, event.context.id) {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(screen_for(self.0.layout))
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::machine_screen::click(&crate::machine_screen::Spec::machine(self.0), event.at, event.right).or_else(|| crate::side_screen::screen_click(host, event, SIDE_DATA, 176.0))
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() >= data::COUNT {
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
        let redstone = crate::sides::shown_redstone(&event.data[SIDE_DATA.min(event.data.len())..]);
        crate::machine_screen::installing(crate::sides::shown_install(&event.data[SIDE_DATA.min(event.data.len())..]));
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

/// Applies a finished operation: takes the inputs, gives the outputs.
pub(crate) fn finish(recipe: &Recipe, items: &mut [Option<ItemStack>], tank: &mut ChemicalTank, proc: Proc) {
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

/// Where the upgrade slots sit: off the screen, as Mekanism keeps them in the upgrade window
/// (`machine_screen.rs`). Not `None`: Horizon refuses every click on a slot a screen hides.
const OFF_SCREEN: Option<[f32; 2]> = Some([-10_000.0, -10_000.0]);

/// Slot positions on the machine screen, in GUI pixels from its top left.
fn slot_positions(layout: Layout) -> Vec<Option<[f32; 2]>> {
    match layout {
        Layout::ItemToItem => vec![Some([56.0, 17.0]), Some([116.0, 35.0]), Some([56.0, 53.0]), OFF_SCREEN, OFF_SCREEN],
        Layout::ItemChemical => {
            vec![Some([56.0, 17.0]), Some([30.0, 53.0]), Some([116.0, 35.0]), Some([56.0, 53.0]), OFF_SCREEN, OFF_SCREEN]
        }
        Layout::Combining => {
            vec![Some([56.0, 17.0]), Some([30.0, 35.0]), Some([116.0, 35.0]), Some([56.0, 53.0]), OFF_SCREEN, OFF_SCREEN]
        }
        Layout::Sawing => {
            vec![Some([56.0, 17.0]), Some([116.0, 35.0]), Some([134.0, 35.0]), Some([56.0, 53.0]), OFF_SCREEN, OFF_SCREEN]
        }
    }
}

fn screen_for(layout: Layout) -> Screen {
    Screen {
        width: 176.0,
        height: 166.0,
        slots: crate::machine::screen_slots(slot_positions(layout)),
        inventory_y: 84.0,
        inventory_x: 8.0,
        own_background: true,
        own_labels: true,
        ..Default::default()
    }
}

/// Mekanism's look from its sprites: panel and coloured slots, a progress bar, the energy bar
/// on the right and the chemical gauge on the left.
fn draw(host: &dyn mod_api::ClientHost, def: &MachineDef, event: &mut ScreenDrawEvent<'_>) {
    let d = event.data;
    if d.len() < data::COUNT {
        return;
    }
    let [ox, oy] = event.origin;
    let slots = def.layout.slots();
    let mut shown = slot_positions(def.layout);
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
    // `GuiElectricMachine`: the up arrow from the energy slot to the input, the progress bar
    // between input and output, and the vertical power bar on the right.
    if matches!(def.layout, Layout::ItemToItem) && !draw.sprite("mekanism:arrow/up", [0.0, 0.0, 8.0, 10.0], [ox + 68.0, oy + 38.0, 8.0, 10.0], None) {
        draw.fill([ox + 71.0, oy + 39.0, 2.0, 8.0], 0xFF_37_37_37);
    }
    crate::gui::progress(draw, [ox + 86.0, oy + 38.0], progress / ticks);
    crate::gui::power_bar(draw, [ox + 164.0, oy + 16.0, 6.0, 54.0], energy / max_energy);
    crate::gui::retip(crate::gui::Tip::Energy(energy.max(0.0) as u64, max_energy as u64));
    // Chemical gauge.
    if def.chemical_capacity > 0 {
        let amount = d[data::CHEMICAL].max(0) as f32;
        let max = d[data::CHEMICAL_MAX].max(1) as f32;
        let id = crate::chemical::resource_at(d[data::CHEMICAL_ID]);
        let tint = id.map_or(0, crate::chemical::tint);
        crate::gui::gauge_of(draw, [ox + 30.0, oy + 8.0, 16.0, 42.0], amount / max, tint, crate::gui::Fill::of_resource(d[data::CHEMICAL_ID], true));
        // `GuiChemicalGauge`: the chemical's name and amount.
        let name = crate::chemical::resource_name(host, d[data::CHEMICAL_ID], true);
        crate::gui::retip(crate::gui::Tip::Amount { key: name, amount: amount as u64 });
    }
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
        if slots.upgrades.contains(&event.slot) {
            event.may_place &= upgrade_fits(host, self.0.id, event.stack);
        }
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
            assert_eq!(screen_for(def.layout).slots.len(), slots.count, "{}: screen slots", def.id);
        }
    }
}
