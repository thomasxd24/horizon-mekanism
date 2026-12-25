//! Mekanism's chemical and fluid machines in the game: ore processing past ×2 (oxidizer,
//! dissolution chamber, washer, crystallizer), the chemical infuser, electrolytic separator,
//! rotary condensentrator, isotopic centrifuge, solar neutron activator, pressurized reaction
//! chamber, pigment machines, painting machine and antiprotonic nucleosynthesizer.
//!
//! The rules are in `chem_engine.rs`; this file reads and writes the block entity, moves
//! chemicals and fluids to and from neighbours, and draws the screen.
//!
//! Numbers: energy use from Mekanism's `UsageConfig` (the separator's is twice hydrogen's energy
//! density, 2 × 2 J), timings and tank sizes from each `TileEntity<Machine>`'s constants.

use crate::chem_engine::{self as engine, ChemDef, Inv, Layout, Power, Rotary, Timing, World};
use crate::chem_recipe::{self, ChemRecipe};
use crate::chemical::ChemicalTank;
use crate::energy::Upgrades;
use crate::machine;
use crate::{machines, tanks, transfer};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Direction, Host, ItemStack, LevelSide, MenuContainer,
    MenuSlotRulesEvent, ModContainer, ModEnergyBuffer, ModFluidTanks, Registrar, Screen, ScreenDrawEvent, ScreenEvent,
    ServerHost,
};
use std::collections::HashMap;
use std::sync::RwLock;

type Recipe = ChemRecipe<mod_api::Ingredient, ItemStack>;

const T: u64 = 10_000;
const F: u32 = 10_000;

/// Item slots shared by most layouts.
const fn electric(item_in: Option<usize>, item_out: Option<usize>, first: usize) -> (Option<usize>, Option<usize>, Option<usize>, [usize; 2], usize) {
    (item_in, item_out, Some(first), [first + 1, first + 2], first + 3)
}

macro_rules! layout {
    ($slots:expr, chems: $chems:expr, chem_in: $ci:expr, chem_out: $co:expr, fluids: $f:expr, fluid_in: $fi:expr, fluid_out: $fo:expr) => {{
        let (item_in, item_out, energy, upgrades, slots) = $slots;
        Layout { item_in, item_out, energy, upgrades, slots, chems: $chems, chem_in: $ci, chem_out: $co, fluids: $f, fluid_in: $fi, fluid_out: $fo }
    }};
}

pub const CHEM_MACHINES: [ChemDef; 14] = [
    ChemDef {
        id: "mekanism:chemical_oxidizer",
        recipe_types: &["mekanism:oxidizing"],
        base_usage: 15,
        timing: Timing::Ticks(100),
        power: Power::Electric,
        layout: layout!(electric(Some(0), None, 1), chems: &[T], chem_in: &[], chem_out: &[0], fluids: &[], fluid_in: None, fluid_out: None),
    },
    ChemDef {
        id: "mekanism:chemical_dissolution_chamber",
        recipe_types: &["mekanism:dissolution"],
        base_usage: 16,
        timing: Timing::Ticks(100),
        power: Power::Electric,
        layout: layout!(electric(Some(0), None, 1), chems: &[T, T], chem_in: &[0], chem_out: &[1], fluids: &[], fluid_in: None, fluid_out: None),
    },
    ChemDef {
        id: "mekanism:chemical_washer",
        recipe_types: &["mekanism:washing"],
        base_usage: 5,
        timing: Timing::PerTick,
        power: Power::Electric,
        layout: layout!(electric(None, None, 0), chems: &[T, T], chem_in: &[0], chem_out: &[1], fluids: &[F], fluid_in: Some(0), fluid_out: None),
    },
    ChemDef {
        id: "mekanism:chemical_crystallizer",
        recipe_types: &["mekanism:crystallizing"],
        base_usage: 15,
        timing: Timing::Ticks(200),
        power: Power::Electric,
        layout: layout!(electric(None, Some(0), 1), chems: &[T], chem_in: &[0], chem_out: &[], fluids: &[], fluid_in: None, fluid_out: None),
    },
    ChemDef {
        id: "mekanism:chemical_infuser",
        recipe_types: &["mekanism:chemical_infusing"],
        base_usage: 15,
        timing: Timing::PerTick,
        power: Power::Electric,
        layout: layout!(electric(None, None, 0), chems: &[T, T, T], chem_in: &[0, 1], chem_out: &[2], fluids: &[], fluid_in: None, fluid_out: None),
    },
    ChemDef {
        id: "mekanism:electrolytic_separator",
        recipe_types: &["mekanism:separating"],
        base_usage: 4,
        timing: Timing::PerTick,
        power: Power::Electric,
        // `TileEntityElectrolyticSeparator.MAX_GAS` 2,400, `MAX_FLUID` 24,000.
        layout: layout!(electric(None, None, 0), chems: &[2_400, 2_400], chem_in: &[], chem_out: &[0, 1], fluids: &[24_000], fluid_in: Some(0), fluid_out: None),
    },
    ChemDef {
        id: "mekanism:rotary_condensentrator",
        recipe_types: &["mekanism:rotary"],
        base_usage: 2,
        timing: Timing::PerTick,
        power: Power::Electric,
        layout: layout!(electric(None, None, 0), chems: &[T], chem_in: &[0], chem_out: &[0], fluids: &[F], fluid_in: Some(0), fluid_out: Some(0)),
    },
    ChemDef {
        id: "mekanism:isotopic_centrifuge",
        recipe_types: &["mekanism:centrifuging"],
        base_usage: 8,
        timing: Timing::PerTick,
        power: Power::Electric,
        layout: layout!(electric(None, None, 0), chems: &[T, T], chem_in: &[0], chem_out: &[1], fluids: &[], fluid_in: None, fluid_out: None),
    },
    ChemDef {
        id: "mekanism:solar_neutron_activator",
        recipe_types: &["mekanism:activating"],
        base_usage: 0,
        timing: Timing::PerTick,
        power: Power::Sun,
        layout: Layout { item_in: None, item_out: None, energy: None, upgrades: [0, 1], slots: 2, chems: &[T, T], chem_in: &[0], chem_out: &[1], fluids: &[], fluid_in: None, fluid_out: None },
    },
    ChemDef {
        id: "mekanism:pressurized_reaction_chamber",
        recipe_types: &["mekanism:reaction"],
        base_usage: 2,
        timing: Timing::Ticks(100),
        power: Power::Electric,
        layout: layout!(electric(Some(0), Some(1), 2), chems: &[T, T], chem_in: &[0], chem_out: &[1], fluids: &[F], fluid_in: Some(0), fluid_out: None),
    },
    ChemDef {
        id: "mekanism:pigment_extractor",
        recipe_types: &["mekanism:pigment_extracting"],
        base_usage: 5,
        timing: Timing::Ticks(100),
        power: Power::Electric,
        // `TileEntityPigmentExtractor.MAX_PIGMENT` 20,000.
        layout: layout!(electric(Some(0), None, 1), chems: &[20_000], chem_in: &[], chem_out: &[0], fluids: &[], fluid_in: None, fluid_out: None),
    },
    ChemDef {
        id: "mekanism:pigment_mixer",
        recipe_types: &["mekanism:pigment_mixing"],
        base_usage: 5,
        timing: Timing::PerTick,
        power: Power::Electric,
        // `TileEntityPigmentMixer.MAX_INPUT_PIGMENT` 1,000, `MAX_OUTPUT_PIGMENT` 2,000.
        layout: layout!(electric(None, None, 0), chems: &[1_000, 1_000, 2_000], chem_in: &[0, 1], chem_out: &[2], fluids: &[], fluid_in: None, fluid_out: None),
    },
    ChemDef {
        id: "mekanism:painting_machine",
        recipe_types: &["mekanism:painting"],
        base_usage: 5,
        timing: Timing::Ticks(200),
        power: Power::Electric,
        // `TileEntityPaintingMachine.MAX_PIGMENT` 15,000.
        layout: layout!(electric(Some(0), Some(1), 2), chems: &[15_000], chem_in: &[0], chem_out: &[], fluids: &[], fluid_in: None, fluid_out: None),
    },
    ChemDef {
        id: "mekanism:antiprotonic_nucleosynthesizer",
        recipe_types: &["mekanism:nucleosynthesizing"],
        base_usage: 15,
        timing: Timing::Ticks(400),
        power: Power::Electric,
        layout: layout!(electric(Some(0), Some(1), 2), chems: &[T], chem_in: &[0], chem_out: &[], fluids: &[], fluid_in: None, fluid_out: None),
    },
];

/// Recipes by type, as of the last reload, and each fluid's tags.
struct Loaded {
    recipes: HashMap<&'static str, Vec<Recipe>>,
    /// The ids of `recipes`, in the same order.
    ids: HashMap<&'static str, Vec<String>>,
    /// The crystallizing recipes with the items their `typeDisplay` shows.
    crystals: Vec<(Recipe, Option<mod_api::Ingredient>)>,
}

static LOADED: RwLock<Option<Loaded>> = RwLock::new(None);
static FLUID_TAGS: RwLock<Option<HashMap<String, Vec<String>>>> = RwLock::new(None);

/// Reads the chemical machines' recipes again (on every tag update, after a data reload).
pub fn load_recipes(host: &dyn Host) {
    let codec = machines::GameItems(host);
    let mut recipes: HashMap<&'static str, Vec<Recipe>> = HashMap::new();
    let mut ids: HashMap<&'static str, Vec<String>> = HashMap::new();
    for def in &CHEM_MACHINES {
        for &kind in def.recipe_types {
            let (names, list): (Vec<String>, Vec<Recipe>) = host
                .recipes_of_type(kind)
                .iter()
                .filter_map(|r| {
                    crate::xp_containment::learn(&r.id, &r.json);
                    Some((r.id.clone(), chem_recipe::parse(&codec, kind, &r.json)?))
                })
                .unzip();
            ids.insert(kind, names);
            recipes.insert(kind, list);
        }
    }
    let crystals = host
        .recipes_of_type("mekanism:crystallizing")
        .iter()
        .filter_map(|r| {
            // `typeDisplay`: a tag of the items the chemical comes from.
            let shows = r.json["typeDisplay"].get("tag").and_then(|tag| crate::recipe::ItemCodec::ingredient(&codec, tag));
            Some((chem_recipe::parse(&codec, "mekanism:crystallizing", &r.json)?, shows))
        })
        .collect();
    *LOADED.write().unwrap() = Some(Loaded { recipes, ids, crystals });
    *TAG_FLUIDS.write().unwrap() = tag_fluids(host);
    *CRYSTAL_SHOWN.write().unwrap() = None;
    *FLUID_TAGS.write().unwrap() = Some(HashMap::new());
}

/// [`engine::apply`], counting the recipe for its experience (`RecipeCacheLookupMonitor`).
fn apply_counted(def: &'static ChemDef, loaded: &Loaded, recipe: &Recipe, inv: &mut Inv<ItemStack>, rotary: Rotary, ops: u64, nbt: &mut Compound) {
    let out = def.layout.item_out;
    let before = crate::xp_containment::held(&inv.items, out);
    engine::apply(def, recipe, inv, rotary, ops);
    let outputs = out.map(|i| (before, crate::xp_containment::held(&inv.items, [i])));
    let id = def.recipe_types.iter().find_map(|t| {
        let i = loaded.recipes.get(t)?.iter().position(|r| std::ptr::eq(r, recipe))?;
        loaded.ids.get(t)?.get(i)
    });
    if let Some(id) = id {
        crate::xp_containment::made(nbt, id, i32::try_from(ops).unwrap_or(i32::MAX), 0, outputs);
    }
}

struct GameWorld<'a>(&'a dyn Host);

impl World<mod_api::Ingredient, ItemStack> for GameWorld<'_> {
    fn item_matches(&self, ingredient: &mod_api::Ingredient, stack: &ItemStack) -> bool {
        ingredient.test(self.0, stack)
    }
    fn max_stack(&self, stack: &ItemStack) -> u32 {
        self.0.max_stack_size(stack.item()).unwrap_or(64)
    }
    fn fluid_in_tag(&self, fluid: &str, tag: &str) -> bool {
        if let Some(known) = FLUID_TAGS.read().unwrap().as_ref().and_then(|m| m.get(fluid).cloned()) {
            return known.iter().any(|t| t == tag);
        }
        // First ask for this fluid since the reload: its tags, kept until the next one.
        let host = self.0;
        let names: Vec<String> = host
            .fluid_key(fluid)
            .and_then(|key| host.tags().fluid_tags(key))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| host.tags().name(t).map(|id| id.to_string()))
            .collect();
        let hit = names.iter().any(|t| t == tag);
        if let Some(map) = FLUID_TAGS.write().unwrap().as_mut() {
            map.insert(fluid.to_owned(), names);
        }
        hit
    }
}

/// Whether fluid `fluid` is in fluid tag `tag`, cached until the next reload.
pub(crate) fn fluid_in_tag(host: &dyn Host, fluid: &str, tag: &str) -> bool {
    GameWorld(host).fluid_in_tag(fluid, tag)
}

/// Whether input tank `k` (left 0, right 1) of `def` takes `chemical`: some recipe of the
/// machine uses it there.
fn accepts(def: &ChemDef, k: usize, chemical: &str) -> bool {
    let guard = LOADED.read().unwrap();
    let Some(loaded) = guard.as_ref() else { return false };
    def.recipe_types.iter().flat_map(|t| loaded.recipes.get(t).into_iter().flatten()).any(|r| {
        let inputs = chem_recipe::chemical_inputs(r);
        match inputs.get(k) {
            Some(ing) => ing.test(chemical),
            // One-input recipes feed the first tank.
            None => false,
        }
    })
}

/// What a chemical machine keeps in its saved compound besides its slots.
#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    energy: i64,
    progress: u32,
    used_so_far: u32,
}

fn read_int(nbt: &Compound, key: &str) -> i64 {
    match nbt.get(&key.into()) {
        Some(mod_api::Tag::Int(v)) => i64::from(*v),
        Some(mod_api::Tag::Long(v)) => *v,
        _ => 0,
    }
}

impl State {
    fn read(nbt: &Compound) -> Self {
        Self {
            energy: read_int(nbt, "energy").max(0),
            progress: read_int(nbt, "progress").clamp(0, i64::from(u32::MAX)) as u32,
            used_so_far: read_int(nbt, "used_so_far").clamp(0, i64::from(u32::MAX)) as u32,
        }
    }
    fn write(&self, nbt: &mut Compound) {
        nbt.insert("energy".into(), mod_api::Tag::Int(crate::energy::clamp_i32(self.energy)));
        nbt.insert("progress".into(), mod_api::Tag::Int(self.progress.min(i32::MAX as u32) as i32));
        nbt.insert("used_so_far".into(), mod_api::Tag::Int(self.used_so_far.min(i32::MAX as u32) as i32));
    }
}

/// The most energy a chemical machine holds for a recipe using `usage` joules a tick over
/// `ticks` (before upgrades): four ticks of its upgraded use or one operation's worth, whichever
/// is more (`MachineEnergyContainer.updateEnergy`).
fn max_energy(def: &ChemDef, usage: u32, ticks: u32, upgrades: &Upgrades) -> i64 {
    crate::energy::block_energy_per_tick(def.id, usage, upgrades).saturating_mul(crate::energy::storage_multiplier(crate::energy::ticks_required(ticks, upgrades), 1))
}

/// What the machine's item holds (`LazyUsageStorage`; `LazySeparatorStorage` with hydrogen in a
/// tank: twice as much for each speed upgrade).
pub fn item_energy(def: &ChemDef, saved: &Compound, upgrades: &Upgrades) -> i64 {
    let hydrogen = || crate::tanks::read_chemicals(saved, def.layout.chems).iter().any(|t| t.amount > 0 && t.chemical.as_deref() == Some("mekanism:hydrogen"));
    if is_separator(def) && hydrogen() {
        return i64::from(def.usage()) * crate::energy::STORAGE_MULTIPLIER * (1 << upgrades.speed.min(crate::energy::MAX_UPGRADES));
    }
    max_energy(def, def.usage(), own_ticks(def), upgrades)
}

/// The machine's own ticks an operation.
fn own_ticks(def: &ChemDef) -> u32 {
    match def.timing {
        Timing::Ticks(t) => t,
        Timing::PerTick => 1,
    }
}

/// The buffer the game holds: room for any recipe and upgrades. What a machine really takes is
/// its own, kept as [`crate::sides::note_energy_capacity`].
fn buffer_capacity(def: &ChemDef) -> i32 {
    if own_recipe_energy(def) {
        return i32::MAX;
    }
    let n = crate::energy::MAX_UPGRADES;
    let most = (0..=n)
        .flat_map(|speed| (0..=n).map(move |energy| Upgrades { speed, energy, ..Default::default() }))
        .map(|u| max_energy(def, def.usage(), own_ticks(def), &u))
        .max()
        .unwrap_or(0);
    crate::energy::clamp_i32(most)
}

/// Whether the recipe changes the machine's energy (`onCachedRecipeChanged` updating its
/// container): a separation's multiplier and hydrogen, a reaction's own joules and duration, a
/// nucleosynthesis' duration.
fn own_recipe_energy(def: &ChemDef) -> bool {
    is_separator(def) || def.id == NUCLEO || def.recipe_types.contains(&"mekanism:reaction")
}

/// The separator's last recipe's joules an operation, 0 when it made no hydrogen.
const HYDROGEN_USE: &str = "hydrogen_use";
/// The cached recipe's joules a tick and ticks, before upgrades; absent without one.
const RECIPE_USE: &str = "recipe_use";
const RECIPE_TICKS: &str = "recipe_ticks";

/// `ElectroSeparatorEnergyContainer.calculateBufferMultiplier` making hydrogen at `per_op`
/// joules an operation: four ticks of the most operations.
fn hydrogen_energy(per_op: i64, upgrades: &Upgrades) -> i64 {
    per_op * crate::energy::storage_multiplier(1, 1) * i64::from(engine::per_tick_limit(upgrades))
}

/// Menu data slots: progress, ticks, energy (2), max energy (2), then three per chemical tank
/// and three per fluid tank (fill in thousandths, tint in two halves).
pub mod data {
    pub const PROGRESS: usize = 0;
    pub const TICKS: usize = 1;
    pub const ENERGY: usize = 2;
    pub const MAX_ENERGY: usize = 4;
    pub const TANKS: usize = 6;
    /// Each tank: fill in thousandths, tint (2), what it holds (`chemical::resource_index`),
    /// amount in mB (2).
    pub const PER_TANK: usize = 6;
}

pub fn data_count(def: &ChemDef) -> usize {
    data::TANKS + data::PER_TANK * (def.layout.chems.len() + def.layout.fluids.len())
}

/// With the side configuration's slots after the tanks, then the separator's two dump modes or
/// the condensentrator's mode, then [`extra`]'s.
pub fn data_total(def: &ChemDef) -> usize {
    extra_at(def) + extra::COUNT
}

/// What the screens show beyond the tanks, last in the data slots.
pub mod extra {
    /// `chem_engine::issues` and `ISSUE_ENERGY`.
    pub const ISSUES: usize = 0;
    /// The recipe's chemical output's tint (two slots, 0 without one), for the coloured arrows.
    pub const TINT: usize = 1;
    /// What the crystallizer's screen shows (`crystal_shown`), or the nucleosynthesizer's
    /// process rate in percent.
    pub const SHOWN: usize = 3;
    pub const COUNT: usize = 4;
}

fn extra_at(def: &ChemDef) -> usize {
    data_count(def) + crate::sides::MENU_SLOTS + if is_separator(def) { 2 } else { usize::from(is_rotary(def)) }
}

const NUCLEO: &str = "mekanism:antiprotonic_nucleosynthesizer";

fn is_separator(def: &ChemDef) -> bool {
    def.id == "mekanism:electrolytic_separator"
}

fn is_rotary(def: &ChemDef) -> bool {
    def.id == "mekanism:rotary_condensentrator"
}

/// The rotary condensentrator's direction (`TileEntityRotaryCondensentrator.mode`, saved as
/// `mode`: true decondensentrates, fluid to chemical; false, the default, condensentrates),
/// flipped by its screen's toggle button.
pub mod rotary {
    pub const KEY: &str = "mode";
    /// `ToggleButton` at (4, 4).
    pub const BUTTON: [f32; 4] = [4.0, 4.0, 18.0, 18.0];
    /// Its menu button id.
    pub const ID: i32 = 62;
}

fn rotary_mode(nbt: &Compound) -> Rotary {
    match nbt.get(&rotary::KEY.into()) {
        Some(mod_api::Tag::Byte(1)) => Rotary::Decondensentrate,
        _ => Rotary::Condensentrate,
    }
}

/// The electrolytic separator's dump modes (`dumpLeft`, `dumpRight`: `GasMode`), saved as
/// `dump_left` and `dump_right`, for its first and second output tank.
pub mod dump {
    use crate::logistics::DumpMode;
    use mod_api::Compound;

    pub const KEYS: [&str; 2] = ["dump_left", "dump_right"];
    /// `GuiGasMode` buttons, left output then right (7, 72 and 159, 72).
    pub const BUTTONS: [[f32; 4]; 2] = [[7.0, 72.0, 10.0, 10.0], [159.0, 72.0, 10.0, 10.0]];
    /// Menu button ids.
    pub const IDS: [i32; 2] = [60, 61];
    /// `BASE_DUMP_RATE`: mB a tick while dumping, times the speed upgrades' operations.
    pub const BASE_RATE: u64 = 8;
    /// `general.chemicalAutoEjectRate`: the most dumped as excess a tick.
    pub fn excess_rate() -> u64 {
        crate::config::general::CHEMICAL_AUTO_EJECT_RATE.get() as u64
    }

    pub fn mode(nbt: &Compound, k: usize) -> DumpMode {
        match nbt.get(&KEYS[k].into()) {
            Some(mod_api::Tag::String(s)) => DumpMode::ALL.into_iter().find(|m| m.name() == s.to_string_lossy()).unwrap_or(DumpMode::Idle),
            _ => DumpMode::Idle,
        }
    }

    /// `ChemicalUtils.dump`: how much a tank of `amount` in `capacity` voids this tick.
    pub fn dumped(mode: DumpMode, amount: u64, capacity: u64, rate: u64) -> u64 {
        match mode {
            DumpMode::Idle => 0,
            DumpMode::Dumping => rate.min(amount),
            DumpMode::DumpingExcess => amount.saturating_sub(target(capacity)).min(excess_rate()),
        }
    }

    /// `getDumpingExcessTarget`: `dumpExcessKeepRatio` of the capacity.
    pub fn target(capacity: u64) -> u64 {
        (capacity as f64 * crate::logistics::keep_ratio()) as u64
    }
}

/// A fluid's colour on the screen: water and lava as vanilla draws them, Mekanism's fluids
/// in their chemical's tint.
pub(crate) fn fluid_tint(fluid: &str) -> u32 {
    match fluid {
        "minecraft:water" => 0xFF_3F_76_E4,
        "minecraft:lava" => 0xFF_FF_80_00,
        other => crate::chemical::tint(other),
    }
}

/// What a chemical item slot does (`ChemicalInventorySlot`): `Fill` empties an item into its
/// tank, `Drain` fills an item from it, `Rotary` either, by the condensentrator's direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChemSlot {
    Fill,
    Drain,
    Rotary,
}

/// The machine's chemical item slots, after the layout's own: (menu slot, tank, kind), one per
/// tank as Mekanism's tiles add them (its reaction chamber has none, its washer only the slurry
/// output's).
pub fn chem_slots(def: &ChemDef) -> Vec<(usize, usize, ChemSlot)> {
    let l = &def.layout;
    let tanks: Vec<usize> = match def.id {
        "mekanism:pressurized_reaction_chamber" => Vec::new(),
        "mekanism:chemical_washer" => vec![1],
        _ => (0..l.chems.len()).collect(),
    };
    tanks
        .into_iter()
        .enumerate()
        .map(|(n, k)| {
            let kind = match (l.chem_in.contains(&k), l.chem_out.contains(&k)) {
                (true, true) => ChemSlot::Rotary,
                (true, false) => ChemSlot::Fill,
                _ => ChemSlot::Drain,
            };
            (l.slots + n, k, kind)
        })
        .collect()
}

/// The item side configuration (`AttachedSideConfig` and each tile's `setupItemIO*Config`) over
/// the layout's slots and the chemical item slots; none for a machine without either.
pub fn item_slots(def: &ChemDef) -> crate::sides::ItemSlots {
    use crate::sides::{DataType, ItemSlots, Relative, NO_ENERGY, TWO_INPUT_ITEM, TWO_OUTPUT_ITEM};
    let l = &def.layout;
    let chem = chem_slots(def);
    let of = |kind: ChemSlot| chem.iter().filter(|(_, _, k)| *k == kind).map(|(s, _, _)| *s).collect::<Vec<_>>();
    let (fills, drains) = (of(ChemSlot::Fill), of(ChemSlot::Drain));
    let mut layout = ItemSlots {
        inputs: l.item_in.into_iter().collect(),
        outputs: l.item_out.into_iter().collect(),
        energy: l.energy.unwrap_or(NO_ENERGY),
        chemical: chem
            .iter()
            .map(|(s, _, k)| {
                // A slot filling its tank empties the item; one draining it fills the item.
                (*s, match k {
                    ChemSlot::Fill => Some(false),
                    ChemSlot::Drain => Some(true),
                    ChemSlot::Rotary => None,
                })
            })
            .collect(),
        ..Default::default()
    };
    let no_top = |mut sides: [DataType; 6]| {
        sides[Relative::Top as usize] = DataType::None;
        sides
    };
    let name = def.id.strip_prefix("mekanism:").unwrap_or(def.id);
    match name {
        // `setupItemIOExtraConfig(input, output, chemical input, energy)`: `EXTRA_MACHINE`.
        "chemical_dissolution_chamber" | "painting_machine" | "antiprotonic_nucleosynthesizer" => {
            layout.extra = fills.first().copied();
            layout.outputs.extend(&drains);
        }
        // `TWO_INPUT_ITEM`: each input tank's slot its own type.
        "chemical_infuser" | "pigment_mixer" => {
            layout.numbered = vec![(DataType::Input1, vec![fills[0]]), (DataType::Input2, vec![fills[1]])];
            layout.outputs.extend(&drains);
            layout.preset = Some(TWO_INPUT_ITEM);
        }
        // `TWO_OUTPUT_ITEM`, its fluid slot the input.
        "electrolytic_separator" => {
            layout.numbered = vec![(DataType::Output1, vec![drains[0]]), (DataType::Output2, vec![drains[1]])];
            layout.preset = Some(TWO_OUTPUT_ITEM);
            layout.input_both = true;
        }
        // `MACHINE` with the chemical slots as the inputs and outputs (`setupItemIOConfig`).
        _ => {
            layout.inputs.extend(&fills);
            layout.inputs.extend(of(ChemSlot::Rotary));
            layout.outputs.extend(&drains);
        }
    }
    match name {
        "isotopic_centrifuge" => layout.preset = Some(no_top(layout.defaults())),
        // `without(OUT_NO_EJECT, TOP)`: no energy slot.
        "solar_neutron_activator" => layout.preset = Some(no_top(layout.defaults())),
        _ => {}
    }
    // The fluid slot is an input; the slots finished containers go to are outputs.
    if let Some(f) = fluid_slots(def) {
        layout.inputs.push(f.input);
        layout.fluid.push(f.input);
        layout.outputs.extend(f.output);
        layout.outputs.extend(f.chem_output);
    }
    layout
}

/// The machine's fluid item slots, after its chemical ones.
pub fn fluid_slots(def: &ChemDef) -> Option<crate::chem_fluid_slots::FluidSlots> {
    crate::chem_fluid_slots::fluid_slots(def, def.layout.slots + chem_slots(def).len())
}

/// Every menu slot: the layout's, the chemical item slots and the fluid item slots.
pub fn total_slots(def: &ChemDef) -> usize {
    def.layout.slots + chem_slots(def).len() + fluid_slots(def).map_or(0, |f| f.count())
}

/// The tanks a crafted machine's item holds (`MekanismBlocks`' and `GeneratorsBlocks`' attachment
/// containers), for `component_recipes`.
pub struct ItemTanks {
    pub chemicals: Vec<u64>,
    pub fluids: Vec<u64>,
    of: TanksOf,
}

enum TanksOf {
    Chem(&'static ChemDef),
    Machine(&'static crate::machine::MachineDef),
    /// The pump's, plenisher's and liquifier's tank takes any fluid.
    Any,
    /// A heat or bio-generator's tank takes this fluid only.
    Fluid(&'static str),
    /// A gas-burning generator's tank takes fuels.
    Fuel,
}

impl ItemTanks {
    /// Whether tank `i` takes `chemical`: an input tank what its recipes use (either side's for
    /// the infuser and pigment mixer), an output tank anything. No tank of an item takes a
    /// radioactive chemical (`ChemicalAttributeValidator.DEFAULT`).
    pub fn takes_chemical(&self, i: usize, chemical: &str) -> bool {
        if crate::radiation::radioactivity(chemical) > 0.0 {
            return false;
        }
        match self.of {
            TanksOf::Chem(def) => !def.layout.chem_in.contains(&i) || (0..def.layout.chem_in.len()).any(|k| accepts(def, k, chemical)),
            TanksOf::Machine(def) => crate::machines::RECIPES.read().unwrap().as_ref().is_some_and(|all| {
                def.recipe_types.iter().flat_map(|k| all.get(k).into_iter().flatten()).any(|r| r.chemical().is_some_and(|c| c.ingredient.test(chemical)))
            }),
            TanksOf::Fuel => crate::fuel_generators::GAS_FUELS.iter().any(|f| f.chemical == chemical),
            TanksOf::Any | TanksOf::Fluid(_) => true,
        }
    }

    /// Whether the fluid tank takes `fluid`: what the machine's recipes use, or its fuel.
    pub fn takes_fluid(&self, fluid: &str) -> bool {
        match self.of {
            TanksOf::Chem(def) => recipes_use_fluid(def, fluid, &|f, tag| TAG_FLUIDS.read().unwrap().get(tag).is_some_and(|ids| ids.contains(f))),
            TanksOf::Fluid(only) => fluid == only,
            _ => true,
        }
    }
}

/// `id`'s tanks; none for a block whose item has none in Mekanism. The chemical and fluid tanks
/// aren't here: their own items know their capacity.
pub fn item_tanks(id: &str) -> Option<ItemTanks> {
    if let Some(def) = CHEM_MACHINES.iter().find(|d| d.id == id) {
        return Some(ItemTanks { chemicals: def.layout.chems.to_vec(), fluids: def.layout.fluids.iter().map(|f| u64::from(*f)).collect(), of: TanksOf::Chem(def) });
    }
    if ["mekanism:electric_pump", "mekanism:fluidic_plenisher"].contains(&id) {
        return Some(ItemTanks { chemicals: Vec::new(), fluids: vec![u64::from(crate::pump::TANK)], of: TanksOf::Any });
    }
    let fluid = |capacity: u32, of: TanksOf| Some(ItemTanks { chemicals: Vec::new(), fluids: vec![u64::from(capacity)], of });
    match id {
        crate::liquifier::ID => return fluid(crate::liquifier::TANK, TanksOf::Any),
        "mekanismgenerators:heat_generator" => return fluid(crate::fuel_generators::LAVA_TANK, TanksOf::Fluid("minecraft:lava")),
        "mekanismgenerators:bio_generator" => return fluid(crate::fuel_generators::BIO_TANK, TanksOf::Fluid("mekanismgenerators:bioethanol")),
        "mekanismgenerators:gas_burning_generator" => {
            return Some(ItemTanks { chemicals: vec![crate::fuel_generators::GAS_TANK], fluids: Vec::new(), of: TanksOf::Fuel });
        }
        _ => {}
    }
    let name = id.strip_prefix("mekanism:")?;
    // A factory's one tank holds its machine's times its processes, of what the machine takes.
    if name.ends_with("_factory") {
        let factory = crate::factories::all().into_iter().find(|f| f.id == name)?;
        let chemicals = Some(factory.tank_capacity()).filter(|c| *c > 0).into_iter().collect();
        return Some(ItemTanks { chemicals, fluids: Vec::new(), of: TanksOf::Machine(factory.machine) });
    }
    let def = crate::machine::MACHINES.iter().find(|d| d.id == name)?;
    let chemicals = if def.chemical_capacity > 0 { vec![def.chemical_capacity] } else { Vec::new() };
    Some(ItemTanks { chemicals, fluids: Vec::new(), of: TanksOf::Machine(def) })
}

/// The fluids of each tag the machines' recipes name, since the last reload: crafting has no
/// host to ask.
static TAG_FLUIDS: std::sync::LazyLock<RwLock<HashMap<String, std::collections::HashSet<String>>>> = std::sync::LazyLock::new(Default::default);

/// `TAG_FLUIDS` for the recipes just loaded.
fn tag_fluids(host: &dyn Host) -> HashMap<String, std::collections::HashSet<String>> {
    fn tags(i: &chem_recipe::FluidIngredient, out: &mut Vec<String>) {
        match i {
            chem_recipe::FluidIngredient::Tag(tag) => out.push(tag.clone()),
            chem_recipe::FluidIngredient::Any(list) => list.iter().for_each(|i| tags(i, out)),
            chem_recipe::FluidIngredient::Id(_) => {}
        }
    }
    let mut names = Vec::new();
    if let Some(loaded) = LOADED.read().unwrap().as_ref() {
        loaded.recipes.values().flatten().filter_map(fluid_input).for_each(|f| tags(&f.ingredient, &mut names));
    }
    names.sort();
    names.dedup();
    let tags = host.tags();
    let members = |name: &str| mod_api::Identifier::parse(name).ok().and_then(|id| tags.key(&id)).and_then(|k| tags.fluids(k)).unwrap_or_default();
    names.into_iter().map(|n| (n.clone(), members(&n).into_iter().map(|k| k.id(host)).collect())).collect()
}

/// The fluid a recipe takes.
fn fluid_input<I, O>(r: &ChemRecipe<I, O>) -> Option<&chem_recipe::SizedFluid> {
    match r {
        ChemRecipe::FluidChemicalToChemical { fluid, .. } | ChemRecipe::Reaction { fluid, .. } => Some(fluid),
        ChemRecipe::FluidToChemicals { input, .. } => Some(input),
        ChemRecipe::Rotary { fluid_in, .. } => fluid_in.as_ref(),
        _ => None,
    }
}

fn uses_fluid(host: &dyn Host, def: &ChemDef, fluid: &str) -> bool {
    recipes_use_fluid(def, fluid, &|f, tag| fluid_in_tag(host, f, tag))
}

fn recipes_use_fluid(def: &ChemDef, fluid: &str, in_tag: &dyn Fn(&str, &str) -> bool) -> bool {
    let guard = LOADED.read().unwrap();
    let Some(loaded) = guard.as_ref() else { return false };
    def.recipe_types.iter().flat_map(|t| loaded.recipes.get(t).into_iter().flatten()).any(|r| {
        fluid_input(r).is_some_and(|i| i.ingredient.test(fluid, in_tag))
    })
}

/// Moves fluid between the fluid item slot's container and the tank (`FluidInventorySlot`
/// `fillTankFromSlot` / `drainTankIntoSlot`).
fn fluid_slot_tick(host: &mut dyn ServerHost, def: &ChemDef, inv: &mut Inv<ItemStack>, rotary: Rotary) {
    let Some(slots) = fluid_slots(def) else { return };
    if inv.items.get(slots.input).is_none_or(Option::is_none) {
        return;
    }
    let tank = &mut inv.fluids[0];
    let inside = tank.fluid.clone().filter(|_| tank.amount > 0);
    if crate::chem_fluid_slots::drains(def, rotary) {
        if let Some(fluid) = inside {
            let went = crate::chem_fluid_slots::fill_from_tank(host, &mut inv.items, slots.input, slots.output, &fluid, tank.amount);
            tank.extract(went);
        }
        return;
    }
    let room = tank.capacity.saturating_sub(tank.amount);
    let moved = crate::chem_fluid_slots::empty_into_tank(host, &mut inv.items, slots.input, slots.output, |h, id| match &inside {
        Some(f) if f != id => 0,
        Some(_) => room,
        None if uses_fluid(h, def, id) => room,
        None => 0,
    });
    if let Some((id, amount)) = moved {
        tank.insert(&id, amount, false);
    }
}

/// What automation may put into the fluid slot of machine `N` of [`CHEM_MACHINES`].
fn fluid_slot_rule<const N: usize>(host: &mut dyn ServerHost, at: mod_api::BlockSide, slot: usize, resource: &mod_api::ItemResource) -> bool {
    let def = &CHEM_MACHINES[N];
    if fluid_slots(def).is_none_or(|f| f.input != slot) {
        return true;
    }
    let Some(stack) = resource.to_stack(1) else { return false };
    let Some(held) = crate::chem_fluid_slots::read(host, &stack) else { return false };
    fluid_item_fits(&*host, def, &held, fluid_tank_now(&*host, def, Some((at.level, at.pos))))
}

/// The fluid tank and direction of the machine at `at`; none on a client, which isn't told
/// what the block entity saves.
fn fluid_tank_now(host: &dyn Host, def: &ChemDef, at: Option<(mod_api::LevelRef, [i32; 3])>) -> Option<(tanks::FluidTank, Rotary)> {
    let (level, pos) = at?;
    let data = host.block_entity(level, pos)?.data(host).filter(|d| d.contains_key(&"fluids".into()))?;
    Some((tanks::read_fluids(&data, def.layout.fluids).into_iter().next()?, rotary_mode(&data)))
}

/// Whether a container belongs in the fluid slot (`FluidInventorySlot.fill` / `rotary`), by the
/// tank and direction the machine has `now`. A client doesn't know them: there, a container
/// that could ever fit does, until the server answers.
fn fluid_item_fits(host: &dyn Host, def: &ChemDef, held: &crate::chem_fluid_slots::Held, now: Option<(tanks::FluidTank, Rotary)>) -> bool {
    use crate::chem_fluid_slots::{drains, fits};
    let uses = |f: &str| uses_fluid(host, def, f);
    match now {
        Some((tank, rotary)) => fits(held, &tank, drains(def, rotary), uses),
        None => is_rotary(def) || fits(held, &tanks::FluidTank::new(1), false, uses),
    }
}

/// Moves chemicals between the chemical item slots' items and their tanks (`ChemicalInventorySlot`
/// `fillTank` / `drainTank`): an item is emptied into an input tank only of a chemical the
/// machine uses there.
fn chem_slot_tick(host: &mut dyn ServerHost, def: &ChemDef, inv: &mut Inv<ItemStack>, rotary: Rotary) {
    let l = &def.layout;
    let output = fluid_slots(def).and_then(|f| f.chem_output);
    for (slot, k, kind) in chem_slots(def) {
        let Some(stack) = inv.items.get(slot).cloned().flatten() else { continue };
        let fills = match kind {
            ChemSlot::Fill => true,
            ChemSlot::Drain => false,
            ChemSlot::Rotary => rotary == Rotary::Condensentrate,
        };
        let tank = &mut inv.chems[k];
        if fills {
            let input = l.chem_in.iter().position(|&i| i == k).unwrap_or(0);
            let room = tank.capacity.saturating_sub(tank.amount);
            let takes = |id: &str| (tank.amount == 0 || tank.chemical.as_deref() == Some(id)) && accepts(def, input, id);
            if let Some((id, took, emptied)) = crate::item_chemicals::empty(host, &stack, room, takes)
                && settle_chemical(host, &mut inv.items, slot, output, emptied, true)
            {
                tank.insert(&id, took, false);
            }
        } else if let Some(chemical) = tank.chemical.clone().filter(|_| tank.amount > 0)
            && let Some((went, filled)) = crate::item_chemicals::pour(host, &stack, &chemical, tank.amount)
            && settle_chemical(host, &mut inv.items, slot, output, filled, false)
        {
            tank.extract(went, false);
        }
    }
}

/// Puts a chemical item back after a transfer: into its slot, or once done (empty after
/// `emptying`, else full) into the output slot of a machine that has one
/// (`InOutSlotResourceItemAccess`). False when that slot is taken, and nothing moves.
fn settle_chemical(host: &mut dyn ServerHost, items: &mut [Option<ItemStack>], slot: usize, output: Option<usize>, after: ItemStack, emptying: bool) -> bool {
    let done = output.is_some() && crate::item_chemicals::done(host, &after, !emptying);
    match output.filter(|_| done) {
        Some(o) if items[o].is_some() => false,
        Some(o) => {
            items[slot] = None;
            items[o] = Some(after);
            true
        }
        None => {
            items[slot] = Some(after);
            true
        }
    }
}

struct ChemMachine(&'static ChemDef, std::sync::Arc<crate::sides::BlockSides>);

#[mod_api::horizon_part]
impl mod_api::BlockPart for ChemMachine {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for ChemMachine {
    /// `TileEntityRecipeMachine.preRemoveSideEffects`: the contained experience drops.
    fn pre_remove_side_effects(&self, _: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::PreRemoveSideEffectsEvent<'_>) {
        crate::xp_containment::pre_remove(&event.entity.nbt, [event.pos.x, event.pos.y, event.pos.z]);
    }

    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let l = &self.0.layout;
        let mut nbt = Compound::new();
        State::default().write(&mut nbt);
        tanks::write_chemicals(&mut nbt, &l.chems.iter().map(|&c| ChemicalTank::new(c)).collect::<Vec<_>>());
        if !l.fluids.is_empty() {
            tanks::write_fluids(&mut nbt, &l.fluids.iter().map(|&c| tanks::FluidTank::new(c)).collect::<Vec<_>>());
        }
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        tick(self.0, &self.1, host, event);
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, self.0.layout.upgrades, event.context) {
            *event.entity = fields;
            return;
        }
        if is_separator(self.0)
            && let Some(k) = dump::IDS.iter().position(|&id| id == event.context.id)
        {
            let next = dump::mode(&fields.nbt, k).next();
            fields.nbt.insert(dump::KEYS[k].into(), mod_api::Tag::String(next.name().into()));
            *event.entity = fields;
            return;
        }
        if is_rotary(self.0) && event.context.id == rotary::ID {
            let flipped = rotary_mode(&fields.nbt) == Rotary::Condensentrate;
            fields.nbt.insert(rotary::KEY.into(), mod_api::Tag::Byte(i8::from(flipped)));
            *event.entity = fields;
            return;
        }
        if crate::sides::press(&mut fields.nbt, &self.1, event.context.id) {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(screen_for(self.0))
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if let Some(b) = crate::machine_screen::click(&spec(self.0), event.at, event.right) {
            return Some(b);
        }
        if let Some(b) = crate::side_screen::screen_click(host, event, data_count(self.0), mek(self.0).size[0]) {
            return Some(b);
        }
        if is_separator(self.0) {
            return dump::BUTTONS.iter().position(|b| crate::mb_screen::inside(event.at, *b)).map(|k| dump::IDS[k]);
        }
        if is_rotary(self.0) && crate::mb_screen::inside(event.at, rotary::BUTTON) {
            return Some(rotary::ID);
        }
        None
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() >= data_count(self.0) + crate::sides::MENU_SLOTS {
            event.lines.extend(crate::gui::warning_tooltip(host, event.at, mek(self.0).size[0], &warnings(issues_of(self.0, d))));
            let energy = machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]);
            let max = machine::join_data(d[data::MAX_ENERGY], d[data::MAX_ENERGY + 1]);
            let running = u32::from(d[data::PROGRESS] > 0);
            let redstone = crate::sides::shown_redstone(&d[data_count(self.0)..]);
            if is_separator(self.0) {
                let at = extra_at(self.0) + extra::TINT;
                let used = d.get(at..at + 2).map_or(0, |u| machine::join_data(u[0], u[1]));
                event.lines.extend(crate::machine_screen::tooltip_used(host, &spec(self.0), used, energy, max, event.at, redstone));
            } else {
                event.lines.extend(crate::machine_screen::tooltip(host, &spec(self.0), running, energy, max, event.at, redstone));
            }
            if crate::machine_screen::window_covers(&spec(self.0), event.at) {
                return;
            }
        }
        crate::side_screen::screen_tooltip(host, event, data_count(self.0), mek(self.0).size[0]);
        if is_rotary(self.0) && crate::mb_screen::inside(event.at, rotary::BUTTON) {
            event.lines.push(crate::mb_screen::tr(host, "condensentrator.mekanism.toggle", &[]));
        }
        let at = data_count(self.0) + crate::sides::MENU_SLOTS;
        if is_separator(self.0) && event.data.len() >= at + 2 {
            for (k, b) in dump::BUTTONS.iter().enumerate() {
                if crate::mb_screen::inside(event.at, *b) {
                    let mode = crate::logistics::DumpMode::ALL[event.data[at + k].clamp(0, 2) as usize];
                    event.lines.push(crate::mb_screen::tr(host, &format!("chemical_mode.mekanism.{}", mode.name()), &[]));
                }
            }
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        draw(host, self.0, event);
        let redstone = crate::sides::shown_redstone(event.data.get(data_count(self.0)..).unwrap_or(&[]));
        crate::machine_screen::draw(host, spec(self.0), &mut *event.draw, event.origin, redstone);
        let at = data_count(self.0) + crate::sides::MENU_SLOTS;
        if is_rotary(self.0) {
            // `ToggleButton`: flipped while decondensentrating.
            let flipped = event.data.get(at).is_some_and(|v| *v != 0);
            let b = rotary::BUTTON;
            let [ox, oy] = event.origin;
            let sprite = if flipped { "mekanism:button/toggle_flipped" } else { "mekanism:button/toggle" };
            crate::gui::whole(&mut *event.draw, sprite, [ox + b[0], oy + b[1], b[2], b[3]], None);
            // The mode where the inventory label would be (4, imageHeight - 92).
            let key = if flipped { "condensentrator.mekanism.decondensentrating" } else { "condensentrator.mekanism.condensentrating" };
            let text = crate::mb_screen::tr(host, key, &[]);
            event.draw.text(&text, [ox + 4.0, oy + 74.0], crate::gui::TEXT, false);
        }
        if is_separator(self.0) && event.data.len() >= at + 2 {
            // `GuiGasMode`: the button's colour says the mode (grey idle, orange excess, red all).
            let [ox, oy] = event.origin;
            for (k, b) in dump::BUTTONS.iter().enumerate() {
                let mode = event.data[at + k].clamp(0, 2) as usize;
                let color = [0xFF_60_60_60, 0xFF_E0_80_20, 0xFF_C0_20_20][mode];
                crate::mb_screen::button(&mut *event.draw, [ox + b[0], oy + b[1], b[2], b[3]], "", true, 0xFF_40_40_40);
                event.draw.fill([ox + b[0] + 3.0, oy + b[1] + 3.0, b[2] - 6.0, b[3] - 6.0], color);
            }
        }
        crate::side_screen::screen_draw(host, event, data_count(self.0), mek(self.0).size[0]);
    }
}

/// What a chemical machine's comparator reads (`getRedstoneLevel`): the input tank of the solar
/// neutron activator, isotopic centrifuge and washer (its slurry), the separator's fluid, the
/// rotary condensentrator's fluid while decondensentrating and its chemical otherwise; every
/// other one its item slots (`TileEntityMekanism.getRedstoneLevel`), upgrades left out.
fn comparator_level(def: &ChemDef, inv: &Inv<ItemStack>, rotary: Rotary, host: &dyn Host) -> u8 {
    use crate::comparator::{from_contents, from_items};
    let l = &def.layout;
    let chem = |i: Option<&usize>| i.and_then(|&i| inv.chems.get(i)).map_or(0, |t| from_contents(u128::from(t.amount), u128::from(t.capacity)));
    let fluid = || inv.fluids.first().map_or(0, |t| from_contents(u128::from(t.amount), u128::from(t.capacity)));
    match def.id {
        "mekanism:solar_neutron_activator" | "mekanism:isotopic_centrifuge" | "mekanism:chemical_washer" => chem(l.chem_in.first()),
        "mekanism:electrolytic_separator" => fluid(),
        "mekanism:rotary_condensentrator" if rotary == Rotary::Decondensentrate => fluid(),
        "mekanism:rotary_condensentrator" => chem(Some(&0)),
        _ => {
            let items: Vec<Option<ItemStack>> = inv.items.iter().enumerate().filter(|(i, _)| !l.upgrades.contains(i)).map(|(_, s)| s.clone()).collect();
            from_items(host, &items)
        }
    }
}

fn tick(def: &'static ChemDef, sides: &crate::sides::BlockSides, server: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
    let l = &def.layout;
    let before = (*event.entity).clone();
    let mut fields = before.clone();
    if fields.items.len() < total_slots(def) {
        fields.items.resize(total_slots(def), None);
    }
    let count = data_count(def);
    if fields.data.len() < data_total(def) {
        fields.data.resize(data_total(def), 0);
    }
    let mut state = State::read(&fields.nbt);
    let mut inv = Inv {
        items: std::mem::take(&mut fields.items),
        chems: tanks::read_chemicals(&fields.nbt, l.chems),
        fluids: tanks::read_fluids(&fields.nbt, l.fluids),
    };
    let pos = event.pos;
    let level = server.level(server.dimension());
    let installed = crate::upgrade_install::tick(&*server, def.id, &mut inv.items, l.upgrades, &mut fields.nbt);
    crate::xp_containment::tick(server, pos, &mut fields.nbt, installed.has(crate::xp_containment::UPGRADE));
    crate::upgrade_install::send(server, pos, &mut fields.nbt);
    let rotary = rotary_mode(&fields.nbt);
    fluid_slot_tick(server, def, &mut inv, rotary);
    let host: &dyn Host = &*server;
    let upgrades = if def.power == Power::Electric { installed.upgrades() } else { Upgrades::default() };
    // `isMakingHydrogen`: a separator without its last recipe saved goes by its tanks
    // (`checkHydrogenOnLoad`).
    let hydrogen_use = if !is_separator(def) {
        0
    } else if fields.nbt.contains_key(&HYDROGEN_USE.into()) {
        read_int(&fields.nbt, HYDROGEN_USE).max(0)
    } else if l.chem_out.iter().any(|&i| inv.chems[i].amount > 0 && inv.chems[i].chemical.as_deref() == Some("mekanism:hydrogen")) {
        i64::from(def.usage())
    } else {
        0
    };
    // `AttributeEnergy`: usage × max(ticks, 4), by the recipe cached last tick.
    let cap = if hydrogen_use > 0 {
        hydrogen_energy(hydrogen_use, &upgrades)
    } else {
        let of = |key: &str, own: u32| match read_int(&fields.nbt, key) {
            v if v > 0 => v as u32,
            _ => own,
        };
        max_energy(def, of(RECIPE_USE, def.usage()), of(RECIPE_TICKS, own_ticks(def)), &upgrades)
    }
    .min(i64::from(buffer_capacity(def)));
    crate::sides::note_energy_capacity(&mut fields.nbt, cap);
    if let Some(slot) = l.energy {
        machines::charge_from_slot(host, &mut inv.items, slot, &mut state.energy, cap);
    }
    state.energy = state.energy.clamp(0, cap);
    chem_slot_tick(server, def, &mut inv, rotary);
    let host: &dyn Host = &*server;
    // `canFunction`: held by redstone, no recipe runs and the progress waits.
    let can_function = match level {
        Some(level) => crate::redstone::check(host, level, pos, &mut fields.nbt),
        None => true,
    };

    let mut active = false;
    let mut ticks_required = 0;
    let energy_before = state.energy;
    let mut issues = 0;
    let mut out_tint = 0;
    let mut shown = 0;
    // `TileEntityExponentialMachine.clientEnergyUsed`: what this tick's operations cost.
    let mut used = 0;
    // `TileEntityElectrolyticSeparator.canFunction`: not while both outputs dump their excess
    // and both are at the level they keep.
    let modes = if is_separator(def) { [dump::mode(&fields.nbt, 0), dump::mode(&fields.nbt, 1)] } else { [crate::logistics::DumpMode::Idle; 2] };
    let held = is_separator(def)
        && modes.iter().all(|m| *m == crate::logistics::DumpMode::DumpingExcess)
        && l.chem_out.iter().all(|&i| inv.chems[i].amount >= dump::target(inv.chems[i].capacity));
    if !held && can_function {
        let guard = LOADED.read().unwrap();
        if let Some(loaded) = guard.as_ref() {
            let world = GameWorld(host);
            let found = def
                .recipe_types
                .iter()
                .flat_map(|t| loaded.recipes.get(t).into_iter().flatten())
                .find(|r| engine::possible(def, r, &inv, &world, rotary, 1) > 0);
            if own_recipe_energy(def) {
                let all = def.recipe_types.iter().flat_map(|t| loaded.recipes.get(t).into_iter().flatten());
                let cached = found.or_else(|| engine::cached(def, all, &inv, &world, rotary));
                let hydrogen = cached.filter(|r| engine::makes_hydrogen(r)).map_or(0, |r| engine::recipe_usage(def, r));
                let uses = cached.map_or(0, |r| engine::recipe_usage(def, r));
                let ticks = cached.and_then(|r| engine::base_ticks(def, r)).unwrap_or(0);
                for (key, v) in [(HYDROGEN_USE, hydrogen), (RECIPE_USE, uses), (RECIPE_TICKS, ticks)] {
                    fields.nbt.insert(key.into(), mod_api::Tag::Int(v.min(i32::MAX as u32) as i32));
                }
            }
            match found {
                None => {
                    state.progress = 0;
                    state.used_so_far = 0;
                    let all = def.recipe_types.iter().flat_map(|t| loaded.recipes.get(t).into_iter().flatten());
                    issues = engine::issues(def, all, &inv, &world, rotary);
                }
                Some(recipe) => {
                    let per_tick = engine::energy_per_tick(def, recipe, &upgrades);
                    if state.energy < per_tick {
                        issues = engine::ISSUE_ENERGY;
                    }
                    if let ChemRecipe::ItemToChemical { output, .. } | ChemRecipe::ChemicalsToChemical { output, .. } = recipe {
                        out_tint = crate::chemical::tint(&output.id);
                    }
                    match engine::base_ticks(def, recipe) {
                        // Timed: one operation over its ticks.
                        Some(base) => {
                            // `NucleosynthesizerRecipeCacheLookupMonitor`: the fuller its energy,
                            // the more steps the nucleosynthesizer runs in one tick.
                            for run in 0..nucleo_steps(def, state.energy, per_tick) {
                                if run > 0 && engine::possible(def, recipe, &inv, &world, rotary, 1) == 0 {
                                    break;
                                }
                                ticks_required = crate::energy::ticks_required(base, &upgrades);
                                let mut can_run = true;
                                let mut chemical_now = 0;
                                let mut units = 0;
                                if let Some(chemical) = engine::per_tick_chemical(recipe) {
                                    units = crate::energy::chemical_use(def.id, base, &upgrades, true, state.used_so_far, state.progress);
                                    chemical_now = chemical.amount * u64::from(units);
                                    let tank = l.chem_in.first().map(|&i| &inv.chems[i]);
                                    if tank.is_none_or(|t| t.amount < chemical_now) {
                                        can_run = false;
                                    }
                                }
                                let step = machine::process(&mut state.energy, &mut state.progress, per_tick, ticks_required, can_run && sunny(def, server, pos) > 0);
                                if matches!(step, machine::Step::Running | machine::Step::Finished) && chemical_now > 0 {
                                    if let Some(&i) = l.chem_in.first() {
                                        inv.chems[i].extract(chemical_now, false);
                                    }
                                    state.used_so_far += units;
                                }
                                active |= matches!(step, machine::Step::Running | machine::Step::Finished);
                                if step == machine::Step::Finished {
                                    apply_counted(def, loaded, recipe, &mut inv, rotary, 1, &mut fields.nbt);
                                    state.used_so_far = 0;
                                }
                            }
                        }
                        // Per tick: as many operations as upgrades, inputs and outputs allow.
                        None => {
                            let limit = match def.power {
                                Power::Electric => u64::from(engine::per_tick_limit(&upgrades)),
                                Power::Sun => sunny(def, server, pos),
                            };
                            let ops = engine::possible(def, recipe, &inv, &world, rotary, limit);
                            // `CachedRecipe.consumeEnergyPerOperation`.
                            let each = !is_separator(def) || engine::makes_hydrogen(recipe);
                            let (ops, cost, short) = engine::energy_limited(ops, state.energy, per_tick, each);
                            issues |= short;
                            if ops > 0 {
                                state.energy -= cost;
                                used = cost;
                                apply_counted(def, loaded, recipe, &mut inv, rotary, ops, &mut fields.nbt);
                                active = true;
                            }
                        }
                    }
                }
            }
        }
    }

    // What the crystallizer's screen shows of its chemical, whether or not it can run now.
    if let ("mekanism:chemical_crystallizer", Some(id)) = (def.id, inv.chems[0].chemical.as_deref().filter(|_| inv.chems[0].amount > 0)) {
        shown = crystal_shown(&*server, id);
    }
    if def.id == NUCLEO {
        shown = process_rate(energy_before - state.energy, i64::from(def.base_usage));
    }

    // `handleTank`: the separator voids what its outputs' dump modes say.
    if is_separator(def) {
        let rate = dump::BASE_RATE * u64::from(engine::per_tick_limit(&upgrades));
        for (k, &i) in l.chem_out.iter().enumerate() {
            let tank = &mut inv.chems[i];
            let gone = dump::dumped(modes[k], tank.amount, tank.capacity, rate);
            if gone > 0 {
                tank.extract(gone, false);
            }
        }
    }

    // Outputs go to whatever takes them next door through the faces set to eject them
    // (Mekanism's ejecting, on for every chemical machine's preset; not out of a separator
    // tank that dumps everything).
    if let Some(level) = level {
        let config = crate::sides::chem_config_of(def.id);
        let facing = crate::sides::facing(&*server, level, pos);
        for (k, &i) in l.chem_out.iter().enumerate() {
            if modes.get(k) == Some(&crate::logistics::DumpMode::Dumping) {
                continue;
            }
            let out_sides = config.as_ref().map(|c| crate::sides::eject_sides(&fields.nbt, facing, c, i)).unwrap_or_default();
            let mut tank = inv.chems[i].clone();
            if def.id == "mekanism:rotary_condensentrator" && rotary == Rotary::Condensentrate {
                break;
            }
            // `TileComponentEjector`: at most `chemicalAutoEjectRate` a tick.
            let max = tank.capacity.min(crate::config::general::CHEMICAL_AUTO_EJECT_RATE.get() as u64);
            transfer::emit_chemical(server, level, pos, &out_sides, &mut tank, max);
            inv.chems[i] = tank;
        }
        if let Some(i) = l.fluid_out
            && !(def.id == "mekanism:rotary_condensentrator" && rotary == Rotary::Decondensentrate)
        {
            let out_sides = sides.fluid.as_ref().map(|c| crate::sides::fluid_eject_sides(&fields.nbt, facing, c, i)).unwrap_or_else(|| Direction::ALL.to_vec());
            let mut tank = inv.fluids[i].clone();
            let max = tank.capacity.min(crate::config::general::FLUID_AUTO_EJECT_RATE.fluid_amount());
            transfer::emit_fluid(server, level, pos, &out_sides, &mut tank, max);
            inv.fluids[i] = tank;
        }
        if let Some(items) = &sides.items {
            crate::sides::eject_items(server, level, pos, &fields.nbt, items, &mut inv.items);
        }
        crate::active::show(server, level, pos, active);
    }

    if let Some(level) = level {
        let signal = comparator_level(def, &inv, rotary, &*server);
        crate::comparator::report(server, level, pos, signal);
    }
    fields.items = inv.items;
    state.write(&mut fields.nbt);
    tanks::write_chemicals(&mut fields.nbt, &inv.chems);
    crate::radiation::track(server, pos, &mut fields.nbt, &inv.chems);
    if !l.fluids.is_empty() {
        tanks::write_fluids(&mut fields.nbt, &inv.fluids);
    }
    let [e0, e1] = machine::split_data(state.energy);
    let [m0, m1] = machine::split_data(cap);
    // A machine working every tick shows its arrow full while active (`getActive`).
    let (shown_progress, shown_ticks) = match def.timing {
        Timing::PerTick => (i32::from(active), 1),
        Timing::Ticks(_) => (state.progress.min(0xFFFF) as i32, ticks_required.min(0xFFFF) as i32),
    };
    let mut values = vec![shown_progress, shown_ticks, e0, e1, m0, m1];
    let permille = |amount: u64, capacity: u64| (amount.min(capacity) * 1000).checked_div(capacity).unwrap_or(0) as i32;
    for t in &inv.chems {
        let id = t.chemical.as_deref().filter(|_| t.amount > 0);
        let [t0, t1] = machine::split_data(i64::from(id.map_or(0, crate::chemical::tint)));
        let [a0, a1] = machine::split_data(t.amount.min(i64::MAX as u64) as i64);
        values.extend([permille(t.amount, t.capacity), t0, t1, crate::chemical::resource_index(id), a0, a1]);
    }
    for t in &inv.fluids {
        let id = t.fluid.as_deref().filter(|_| t.amount > 0);
        let [t0, t1] = machine::split_data(i64::from(id.map_or(0, fluid_tint)));
        let [a0, a1] = machine::split_data(i64::from(t.amount));
        values.extend([permille(u64::from(t.amount), u64::from(t.capacity)), t0, t1, crate::chemical::resource_index(id), a0, a1]);
    }
    fields.data[..count].copy_from_slice(&values);
    let sides_end = count + crate::sides::MENU_SLOTS;
    fields.data[count..sides_end].copy_from_slice(&crate::sides::menu_data(&fields.nbt, sides));
    if is_separator(def) {
        fields.data[sides_end] = modes[0] as i32;
        fields.data[sides_end + 1] = modes[1] as i32;
    }
    if is_rotary(def) {
        fields.data[sides_end] = i32::from(rotary == Rotary::Decondensentrate);
    }
    let at = extra_at(def);
    // The separator has no tinted arrow: it sends the joules it used instead.
    let [t0, t1] = machine::split_data(if is_separator(def) { used } else { i64::from(out_tint) });
    fields.data[at..at + extra::COUNT].copy_from_slice(&[issues, t0, t1, shown]);
    if fields == before {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
    } else {
        *event.entity = fields;
    }
}

/// How many steps the nucleosynthesizer runs this tick: the root of how many ticks its energy
/// lasts, at least one; every other timed machine runs one.
fn nucleo_steps(def: &ChemDef, energy: i64, per_tick: i64) -> u32 {
    if def.id != NUCLEO || per_tick <= 0 {
        return 1;
    }
    ((energy as f64 / per_tick as f64).sqrt() as u32).max(1)
}

/// `getProcessRate` in percent: what a tick used over what one step uses.
fn process_rate(used: i64, per_step: i64) -> i32 {
    (used.max(0) * 100 / per_step.max(1)).min(0x7FFF) as i32
}

/// The item registry in order, which both sides share.
static ITEMS_IN_ORDER: std::sync::OnceLock<Vec<mod_api::ItemKey>> = std::sync::OnceLock::new();

fn item_index(host: &dyn Host, item: mod_api::ItemKey) -> Option<i32> {
    ITEMS_IN_ORDER.get_or_init(|| host.item_keys()).iter().position(|k| *k == item).map(|i| i as i32 + 1)
}

/// What the crystallizer's screen shows for the chemical `id`, by chemical, until the next
/// reload: the items of its recipe's `typeDisplay` (the ores a slurry is of), or its output
/// negated, as [`item_index`]es.
static CRYSTAL_SHOWN: RwLock<Option<HashMap<String, Vec<i32>>>> = RwLock::new(None);

/// The item the crystallizer shows for `id` now: a type item each second in turn
/// (`GuiSequencedSlotDisplay`), else the output's index negated; 0 without a recipe.
fn crystal_shown(host: &dyn Host, id: &str) -> i32 {
    let pick = |list: &Vec<i32>| {
        let second = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as usize);
        if list.is_empty() { 0 } else { list[second % list.len()] }
    };
    if let Some(list) = CRYSTAL_SHOWN.read().unwrap().as_ref().and_then(|m| m.get(id)) {
        return pick(list);
    }
    let mut list = Vec::new();
    if let Some(loaded) = LOADED.read().unwrap().as_ref() {
        let found = loaded.crystals.iter().find_map(|(r, shows)| match r {
            ChemRecipe::ChemicalToItem { input, output } if input.ingredient.test(id) => Some((output, shows)),
            _ => None,
        });
        if let Some((output, shows)) = found {
            if let Some(shows) = shows {
                let fits = |k: &mod_api::ItemKey| ItemStack::new(*k, 1).is_some_and(|s| GameWorld(host).item_matches(shows, &s));
                list.extend(host.item_keys().into_iter().filter(fits).filter_map(|k| item_index(host, k)));
            }
            if list.is_empty() {
                list.extend(item_index(host, output.item()).map(|i| -i));
            }
        }
    }
    let shown = pick(&list);
    CRYSTAL_SHOWN.write().unwrap().get_or_insert_default().insert(id.to_owned(), list);
    shown
}

fn item_at(host: &dyn Host, index: i32) -> Option<mod_api::ItemKey> {
    ITEMS_IN_ORDER.get_or_init(|| host.item_keys()).get(usize::try_from(index).ok()?.checked_sub(1)?).copied()
}

/// For the solar neutron activator, how many operations the sun allows this tick: up to 64 at
/// noon under open sky (the wiki's peak), a fifth of that in rain, none at night. Other machines
/// always may.
///
/// Mekanism asks the sky at the block above (`canSeeSun(worldPosition.above())`), which is the
/// activator's own bounding block: Mekanism's lets sky light through, but the port's is a
/// stone-templated block that dims it by one, so the sky is asked one block higher, just over
/// the activator.
fn sunny(def: &ChemDef, host: &dyn ServerHost, pos: [i32; 3]) -> u64 {
    if def.power != Power::Sun {
        return u64::MAX;
    }
    let host: &dyn Host = host;
    let Some(level) = host.level(host.dimension()) else { return 0 };
    if level.can_see_sky(host, [pos[0], pos[1] + 2, pos[2]]) != Some(true) {
        return 0;
    }
    let mut factor = level.day_time(host).map_or(0.0, crate::power::sun_brightness);
    if level.is_raining(host) == Some(true) {
        factor *= 0.2;
    }
    (crate::config::general::MAX_SOLAR_NEUTRON_ACTIVATOR_RATE.get() as f64 * factor) as u64
}

pub fn register(r: &mut dyn Registrar) {
    for def in &CHEM_MACHINES {
        let l = &def.layout;
        let block = r.block_key(def.id);
        // Item side configuration (Mekanism's `MACHINE` preset) for the machines with an energy
        // slot: their item input and output, and the energy slot.
        let item_sides = Some(item_slots(def));
        let (inputs, outputs) = match &item_sides {
            Some(s) => crate::sides::container_slots(s),
            None => (l.item_in.into_iter().collect(), l.item_out.into_iter().collect()),
        };
        let all: Vec<usize> = (0..total_slots(def)).collect();
        r.block_container(
            &block,
            ModContainer {
                slots: total_slots(def),
                faces: std::array::from_fn(|_| all.clone()),
                inputs,
                outputs,
                menu: Some(def.id.to_owned()),
                ..Default::default()
            },
        );
        if def.power == Power::Electric {
            let cap = buffer_capacity(def);
            r.block_energy(
                &block,
                ModEnergyBuffer { capacity: cap, max_insert: cap, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() },
            );
        }
        if !l.fluids.is_empty() {
            let tanks_all: Vec<usize> = (0..l.fluids.len()).collect();
            let mut fluids = ModFluidTanks::default();
            fluids.tanks = l.fluids.iter().map(|&c| c.min(i32::MAX as u32) as i32).collect();
            fluids.faces = std::array::from_fn(|_| tanks_all.clone());
            fluids.inputs = l.fluid_in.into_iter().collect();
            fluids.outputs = l.fluid_out.into_iter().collect();
            r.block_fluids(&block, fluids);
        }
        let name = def.id.split(':').nth(1).unwrap_or(def.id);
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[def.id]).build();
        crate::machine_sound::attach(r, &kind, def.id);
        let items = match item_sides {
            Some(s) => {
                let rule: Option<crate::sides::InsertRule> = match def.id {
                    "mekanism:chemical_washer" => Some(fluid_slot_rule::<2>),
                    "mekanism:electrolytic_separator" => Some(fluid_slot_rule::<5>),
                    "mekanism:rotary_condensentrator" => Some(fluid_slot_rule::<6>),
                    _ => None,
                };
                Some(crate::sides::provide_with_rule(r, block, &kind, s, machines::charges, rule))
            }
            None => {
                if def.power == Power::Electric {
                    crate::sides::provide_energy(r, block, &kind);
                }
                None
            }
        };
        let fluid = crate::sides::fluid_config(def.id).map(std::sync::Arc::new);
        if let Some(f) = &fluid {
            crate::sides::provide_fluids(r, block, &kind, f.clone());
        }
        let block_sides = crate::sides::BlockSides { items, fluid, chem: crate::sides::chem_config_of(def.id), energy: def.power == Power::Electric, qe: false };
        r.block_entity_part(&kind, ChemMachine(def, std::sync::Arc::new(block_sides))).expect("mekanism chemical machine type");
        if def.id == "mekanism:pigment_mixer" {
            r.block_entity_part(&kind, crate::looks::PigmentMixerLook).expect("mekanism pigment mixer look");
        }
        let ins: Vec<usize> = l.chem_in.to_vec();
        let chem_sides = crate::sides::chem_config(def.id).expect("chemical machine side configuration");
        transfer::provide_sided(
            r,
            block,
            &kind,
            transfer::ChemicalPorts {
                capacities: l.chems.to_vec(),
                inputs: ins.clone(),
                outputs: l.chem_out.to_vec(),
                accepts: Box::new(move |tank, chemical| ins.iter().position(|&i| i == tank).is_some_and(|k| accepts(def, k, chemical))),
            },
            chem_sides,
        );
        r.menu_part(def.id, ChemSlots(def));
        crate::use_prediction::open_menu(r, block);
        crate::security_tab::secured(&kind);
    }
}

/// Mekanism's screen for one chemical machine (`Gui<Machine>` and its tile's slots).
struct Mek {
    size: [f32; 2],
    title_y: f32,
    /// The inventory label (None: its GUI class never calls `renderInventoryText`; the rotary
    /// condensentrator has its mode text there instead).
    inventory_label: Option<[f32; 2]>,
    /// (gauge: chemical tank k, or the fluid tank after them; x, y; height: STANDARD 60,
    /// SMALL_MED 48, SMALL 30).
    gauges: &'static [(usize, f32, f32, f32)],
    item_in: [f32; 2],
    item_out: [f32; 2],
    energy: [f32; 2],
    /// The chemical item slot of tank k.
    chem_slots: &'static [(usize, [f32; 2])],
    /// `ProgressType` sprite folder, x, y.
    progress: &'static [(&'static str, f32, f32)],
    /// `GuiHorizontalPowerBar` (115, 75) or `GuiVerticalPowerBar`, with its border; none on the
    /// solar neutron activator and the nucleosynthesizer (an energy gauge).
    power: Option<[f32; 4]>,
}

const H_POWER: Option<[f32; 4]> = Some([115.0, 75.0, 54.0, 6.0]);
const fn v_power(x: f32, y: f32) -> Option<[f32; 4]> {
    Some([x, y, 6.0, 54.0])
}
const NONE: [f32; 2] = [0.0, 0.0];
const LR: &str = "large_right";

/// The layouts, from each machine's GUI class and tile (`getInitialInventory`).
fn mek(def: &ChemDef) -> Mek {
    let base = Mek { size: [176.0, 166.0], title_y: 6.0, inventory_label: Some([8.0, 72.0]), gauges: &[], item_in: NONE, item_out: NONE, energy: NONE, chem_slots: &[], progress: &[], power: H_POWER };
    match def.id {
        "mekanism:chemical_oxidizer" | "mekanism:pigment_extractor" => Mek {
            title_y: if def.id == "mekanism:chemical_oxidizer" { 5.0 } else { 6.0 },
            gauges: &[(0, 131.0, 13.0, 60.0)],
            item_in: [26.0, 36.0],
            energy: [152.0, 14.0],
            chem_slots: &[(0, [152.0, 55.0])],
            progress: &[(LR, 64.0, 40.0)],
            ..base
        },
        "mekanism:chemical_dissolution_chamber" => Mek {
            title_y: 4.0,
            inventory_label: None,
            gauges: &[(0, 7.0, 4.0, 60.0), (1, 131.0, 13.0, 60.0)],
            item_in: [28.0, 36.0],
            energy: [152.0, 14.0],
            chem_slots: &[(0, [8.0, 65.0]), (1, [152.0, 55.0])],
            progress: &[(LR, 64.0, 40.0)],
            ..base
        },
        "mekanism:chemical_washer" => Mek {
            title_y: 4.0,
            inventory_label: None,
            gauges: &[(0, 28.0, 13.0, 60.0), (2, 7.0, 13.0, 60.0), (1, 131.0, 13.0, 60.0)],
            energy: [152.0, 14.0],
            chem_slots: &[(1, [152.0, 56.0])],
            progress: &[(LR, 64.0, 39.0)],
            ..base
        },
        "mekanism:chemical_crystallizer" => Mek {
            title_y: 4.0,
            inventory_label: None,
            gauges: &[(0, 7.0, 4.0, 60.0)],
            item_out: [129.0, 57.0],
            energy: [152.0, 5.0],
            chem_slots: &[(0, [8.0, 65.0])],
            progress: &[(LR, 53.0, 61.0)],
            power: v_power(157.0, 23.0),
            ..base
        },
        "mekanism:chemical_infuser" | "mekanism:pigment_mixer" => Mek {
            title_y: 5.0,
            inventory_label: Some([8.0, 74.0]),
            gauges: &[(0, 25.0, 13.0, 60.0), (2, 79.0, 4.0, 60.0), (1, 133.0, 13.0, 60.0)],
            energy: [154.0, 14.0],
            chem_slots: &[(0, [6.0, 56.0]), (1, [154.0, 56.0]), (2, [80.0, 65.0])],
            progress: &[("small_right", 47.0, 39.0), ("small_left", 101.0, 39.0)],
            ..base
        },
        "mekanism:electrolytic_separator" => Mek {
            inventory_label: None,
            gauges: &[(2, 5.0, 10.0, 60.0), (0, 58.0, 18.0, 30.0), (1, 100.0, 18.0, 30.0)],
            energy: [143.0, 35.0],
            chem_slots: &[(0, [59.0, 52.0]), (1, [101.0, 52.0])],
            progress: &[("bidirectional", 80.0, 30.0)],
            power: v_power(164.0, 15.0),
            ..base
        },
        "mekanism:rotary_condensentrator" => Mek {
            title_y: 4.0,
            inventory_label: None,
            gauges: &[(1, 133.0, 13.0, 60.0), (0, 25.0, 13.0, 60.0)],
            energy: [155.0, 5.0],
            chem_slots: &[(0, [5.0, 25.0])],
            // Only the current mode's arrow (`skipBackgroundIfInactive`): see [`draw`].
            progress: &[(LR, 64.0, 39.0), ("large_left", 64.0, 39.0)],
            ..base
        },
        "mekanism:isotopic_centrifuge" | "mekanism:solar_neutron_activator" => Mek {
            title_y: 4.0,
            inventory_label: Some([8.0, 74.0]),
            gauges: &[(0, 25.0, 13.0, 60.0), (1, 133.0, 13.0, 60.0)],
            energy: [155.0, 14.0],
            chem_slots: &[(0, [5.0, 56.0]), (1, [155.0, 56.0])],
            progress: &[(LR, 64.0, 39.0)],
            power: if def.power == Power::Electric { H_POWER } else { None },
            ..base
        },
        "mekanism:pressurized_reaction_chamber" => Mek {
            size: [176.0, 171.0],
            inventory_label: Some([8.0, 77.0]),
            gauges: &[(2, 5.0, 15.0, 60.0), (0, 28.0, 15.0, 60.0), (1, 140.0, 45.0, 30.0)],
            item_in: [54.0, 40.0],
            item_out: [116.0, 40.0],
            energy: [141.0, 22.0],
            progress: &[("right", 77.0, 43.0)],
            power: v_power(163.0, 21.0),
            ..base
        },
        "mekanism:painting_machine" => Mek {
            title_y: 4.0,
            inventory_label: Some([8.0, 74.0]),
            gauges: &[(0, 25.0, 13.0, 60.0)],
            item_in: [45.0, 35.0],
            item_out: [116.0, 35.0],
            energy: [144.0, 35.0],
            chem_slots: &[(0, [6.0, 56.0])],
            progress: &[(LR, 64.0, 39.0)],
            power: v_power(164.0, 15.0),
            ..base
        },
        // `GuiAntiprotonicNucleosynthesizer`: 196 × 193, an energy gauge for a power bar and a
        // rate bar for an arrow.
        "mekanism:antiprotonic_nucleosynthesizer" => Mek {
            size: [196.0, 193.0],
            inventory_label: Some([8.0, 100.0]),
            gauges: &[(0, 5.0, 18.0, 48.0)],
            item_in: [26.0, 40.0],
            item_out: [152.0, 40.0],
            energy: [173.0, 69.0],
            chem_slots: &[(0, [6.0, 69.0])],
            power: None,
            ..base
        },
        _ => base,
    }
}

/// `GuiDynamicHorizontalRateBar` and `GuiEnergyGauge` of the nucleosynthesizer.
const NUCLEO_RATE: [f32; 4] = [5.0, 88.0, 185.0, 10.0];
const NUCLEO_ENERGY: [f32; 4] = [172.0, 18.0, 18.0, 48.0];
const NUCLEO_SCREEN: [f32; 4] = [45.0, 18.0, 104.0, 68.0];

/// Slot positions by index, from [`mek`]; the upgrade slots wait off the screen.
fn slot_positions(def: &ChemDef) -> Vec<Option<[f32; 2]>> {
    let l = &def.layout;
    let m = mek(def);
    let mut out = vec![None; total_slots(def)];
    for (slot, k, _) in chem_slots(def) {
        out[slot] = m.chem_slots.iter().find(|(t, _)| *t == k).map(|(_, p)| *p);
    }
    if let Some(i) = l.item_in {
        out[i] = Some(m.item_in);
    }
    if let Some(i) = l.item_out {
        out[i] = Some(m.item_out);
    }
    if let Some(i) = l.energy {
        out[i] = Some(m.energy);
    }
    if let Some(f) = fluid_slots(def) {
        let [input, output, chem_output] = crate::chem_fluid_slots::positions(def);
        out[f.input] = Some(input);
        for (slot, at) in [(f.output, output), (f.chem_output, chem_output)] {
            if let Some(i) = slot {
                out[i] = Some(at);
            }
        }
    }
    // In the upgrade window (`machine_screen.rs`), so off the screen; not `None`: Horizon
    // refuses every click on a slot a screen hides.
    out[l.upgrades[0]] = OFF_SCREEN;
    out[l.upgrades[1]] = OFF_SCREEN;
    out
}

const OFF_SCREEN: Option<[f32; 2]> = Some([-10_000.0, -10_000.0]);

/// The shared machine frame: title, inventory label, energy, upgrade and redstone tabs.
fn spec(def: &'static ChemDef) -> crate::machine_screen::Spec {
    let m = mek(def);
    let mut spec = crate::machine_screen::Spec::chemical(def, m.size[0], m.size[1]);
    spec.title_y = m.title_y;
    // Titles kept clear of a gauge (`renderTitleTextWithOffset`).
    spec.title_span = match def.id {
        "mekanism:chemical_dissolution_chamber" => Some((25.0, m.size[0], false)),
        "mekanism:electrolytic_separator" => Some((23.0, m.size[0], false)),
        "mekanism:chemical_crystallizer" => Some((25.0, 152.0, false)),
        "mekanism:chemical_infuser" | "mekanism:pigment_mixer" => Some((1.0, 79.0, true)),
        _ => None,
    };
    // No label (the rotary condensentrator's mode text stands there): drawn off the screen.
    spec.inventory_label = m.inventory_label.unwrap_or([-10_000.0, -10_000.0]);
    spec
}

fn screen_for(def: &ChemDef) -> Screen {
    let m = mek(def);
    Screen {
        width: m.size[0],
        height: m.size[1],
        slots: crate::machine::screen_slots(slot_positions(def)),
        inventory_y: m.size[1] - 82.0,
        inventory_x: 8.0,
        own_background: true,
        own_labels: true,
        ..Default::default()
    }
}

/// The [`extra::ISSUES`] bits a screen's data holds.
fn issues_of(def: &ChemDef, d: &[i32]) -> i32 {
    d.get(extra_at(def) + extra::ISSUES).copied().unwrap_or(0)
}

/// The warning tab's lines for `issues`, as `gui.mekanism.issues.<key>`, in `WarningType`'s
/// order.
fn warnings(issues: i32) -> Vec<&'static str> {
    [
        (engine::ISSUE_MISMATCH, "input_doesnt_produce_output"),
        (0xF, "no_recipe"),
        (0xF << engine::ISSUE_FULL, "no_space"),
        (engine::ISSUE_ENERGY, "no_energy"),
        (engine::ISSUE_REDUCED, "no_energy.reduced_rate"),
    ]
    .into_iter()
    .filter(|(bits, _)| issues & bits != 0)
    .map(|(_, key)| key)
    .collect()
}

/// The two ends of a pigment machine's arrow (`PigmentColorDetails`): `tank(k)` is the tint of
/// what tank `k` holds, `recipe` the running recipe's output tint. None for a plain arrow.
fn arrow_colors(def: &ChemDef, arrow: usize, tank: impl Fn(usize) -> Option<u32>, recipe: Option<u32>) -> Option<(u32, u32)> {
    const WHITE: u32 = 0xFFFF_FFFF;
    match def.id {
        "mekanism:pigment_extractor" => Some((WHITE, tank(0).or(recipe).unwrap_or(WHITE))),
        "mekanism:pigment_mixer" => Some((tank(arrow).unwrap_or(WHITE), tank(2).or(recipe).unwrap_or(WHITE))),
        "mekanism:painting_machine" => Some((tank(0).unwrap_or(WHITE), WHITE)),
        _ => None,
    }
}

/// `GuiCrystallizerScreen`: 31, 13, 115 × 42, with a dark slot at its top right.
const CRYSTAL_SCREEN: [f32; 4] = [31.0, 13.0, 115.0, 42.0];

/// An item's name by its id.
fn item_name(host: &dyn mod_api::ClientHost, id: &str) -> String {
    let key = id.replacen(':', ".", 1);
    host.translate(&format!("item.{key}")).or_else(|| host.translate(&format!("block.{key}"))).unwrap_or_else(|| id.to_owned())
}

/// How many bolts the nucleosynthesizer's screen shows at `rate` percent (`boltSupplier`).
fn bolt_count(rate: i32) -> usize {
    (rate as f32 / 800.0).ceil().clamp(0.0, 20.0) as usize
}

/// One bolt from (47, 50) to (147, 50) of the screen, by `seed`, seen from the front: its
/// corners and the size of the segment ending there (`BoltEffect.generate` with 15 segments and
/// `BoltRenderInfo`'s defaults: 0.1 parallel and spread noise, a sine spread, no memory, and no
/// branches, whose chances are 0 here).
///
/// Adapted: a corner never leaves the inner screen.
fn bolt(seed: u32) -> Vec<([f32; 2], f32)> {
    let mut rng = crate::sps_render::Rng::new(u64::from(seed));
    let mut points = vec![([47.0, 50.0], 1.0)];
    let mut progress = 0.0_f32;
    loop {
        progress += (1.0 - 0.1 + rng.float() * 0.2) / 15.0;
        let size = 0.5 + (1.0 - progress) * 0.5;
        if progress >= 1.0 {
            points.push(([147.0, 50.0], size));
            return points;
        }
        // `findRandomOrthogonalVector` of a line along x: a direction in the y-z plane.
        let (y, z) = (rng.float() - 0.5, rng.float() - 0.5);
        let across = y / y.hypot(z).max(1e-6);
        let most = 0.1 * (std::f32::consts::PI * progress).sin() * 100.0;
        points.push(([47.0 + 100.0 * progress, 50.0 + (across * most * rng.gaussian()).clamp(-31.0, 31.0)], size));
    }
}

/// Draws the bolts: `BoltRenderInfo`'s colour (0.45, 0.45, 0.5), a new shape every tick. From
/// the front `createQuads`' two ribbons cover 0 to 0.71 and 0.35 to 1.06 of a segment's size
/// above its line, twice as bright where they overlap.
///
/// Adapted: screens can't blend additively, so bolts crossing each other don't add up, and the
/// tick comes from the clock.
fn draw_bolts(draw: &mut dyn mod_api::DrawContext, origin: [f32; 2], count: usize) {
    let tick = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| (d.as_millis() / 50) as u32);
    for n in 0..count {
        let points = bolt(tick.wrapping_mul(31).wrapping_add(n as u32 + 1));
        for (low, high, argb) in [(0.0, 1.06, 0xFF_73_73_80), (0.35, 0.71, 0xFF_E6_E6_FF)] {
            for p in points.windows(2) {
                let [([ax, ay], sa), ([bx, by], sb)] = [p[0], p[1]].map(|([x, y], s)| ([origin[0] + x, origin[1] + y], s));
                draw.quad([[ax, ay - high * sa], [ax, ay - low * sa], [bx, by - low * sb], [bx, by - high * sb]], argb);
            }
        }
    }
}

/// Mekanism's panel, slots, gauges, arrows and power bar for this machine.
fn draw(host: &dyn mod_api::ClientHost, def: &ChemDef, event: &mut ScreenDrawEvent<'_>) {
    let d = event.data;
    if d.len() < data_count(def) {
        return;
    }
    let [ox, oy] = event.origin;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let l = &def.layout;
    let m = mek(def);
    let chem = chem_slots(def);
    let fluid = fluid_slots(def);
    if def.id == "mekanism:chemical_washer" {
        // `GuiSideHolder` (-26, 66, 57 tall) behind the fluid slots.
        crate::gui::slot_holder(&mut *event.draw, at([-26.0, 66.0, 26.0, 57.0]), true);
    }
    crate::gui::background(&mut *event.draw, event.origin, m.size, &slot_positions(def), |i| {
        if let Some((_, _, kind)) = chem.iter().find(|(s, _, _)| *s == i) {
            match kind {
                ChemSlot::Fill | ChemSlot::Rotary => crate::gui::SlotKind::Input,
                ChemSlot::Drain => crate::gui::SlotKind::Output,
            }
        } else if let Some(f) = fluid.filter(|f| i >= f.input) {
            if i == f.input { crate::gui::SlotKind::Input } else { crate::gui::SlotKind::Output }
        } else if Some(i) == l.item_in {
            crate::gui::SlotKind::Input
        } else if Some(i) == l.item_out {
            crate::gui::SlotKind::Output
        } else if Some(i) == l.energy {
            crate::gui::SlotKind::Power
        } else {
            crate::gui::SlotKind::Normal
        }
    }, [8.0, m.size[1] - 82.0]);
    let draw = &mut *event.draw;
    let issues = issues_of(def, d);
    // `slot.warning`: the item input too few, the item output full.
    for (bit, slot, place) in [(engine::ISSUE_ITEM, l.item_in, m.item_in), (engine::ISSUE_FULL + engine::ISSUE_ITEM, l.item_out, m.item_out)] {
        if issues & (1 << bit) != 0 && slot.is_some() {
            draw.sprite("mekanism:slot/warning", [0.0, 0.0, 18.0, 18.0], at([place[0] - 1.0, place[1] - 1.0, 18.0, 18.0]), None);
        }
    }
    if def.id == "mekanism:chemical_washer" {
        // `TextureWidget.downArrow` from the full container to the empty one.
        draw.sprite("mekanism:arrow/down", [0.0, 0.0, 8.0, 9.0], at([-17.0, 90.0, 8.0, 9.0]), None);
    }
    let tank_at = |k: usize| data::TANKS + data::PER_TANK * k;
    for &(k, x, y, h) in m.gauges {
        let at_k = tank_at(k);
        if at_k + 5 >= d.len() {
            continue;
        }
        let fill = d[at_k].clamp(0, 1000) as f32 / 1000.0;
        let tint = machine::join_data(d[at_k + 1], d[at_k + 2]) as u32;
        let warning = issues & ((1 << k) | (1 << (engine::ISSUE_FULL + k))) != 0;
        crate::gui::gauge_warned(draw, at([x, y, 18.0, h]), fill, tint, crate::gui::Fill::of_resource(d[at_k + 3], k < l.chems.len()), warning);
        crate::gui::tank(if k < l.chems.len() { k as u8 } else { crate::dropper::FLUID_TANK + (k - l.chems.len()) as u8 });
        // `GuiChemicalGauge`/`GuiFluidGauge`: what it holds and how much.
        let amount = machine::join_data(d[at_k + 4], d[at_k + 5]).max(0) as u64;
        let name = crate::chemical::resource_name(host, d[at_k + 3], k < l.chems.len());
        crate::gui::retip(crate::gui::Tip::Amount { key: name, amount });
    }
    let fraction = if d[data::TICKS] > 0 { (d[data::PROGRESS].max(0) as f32 / d[data::TICKS] as f32).min(1.0) } else { 0.0 };
    let decondensentrating = is_rotary(def) && d.get(data_count(def) + crate::sides::MENU_SLOTS).is_some_and(|v| *v != 0);
    for (n, &(kind, x, y)) in m.progress.iter().enumerate() {
        if is_rotary(def) && (n == 1) != decondensentrating {
            continue;
        }
        let holds = |k: usize| (d[tank_at(k) + 3] != 0).then(|| machine::join_data(d[tank_at(k) + 1], d[tank_at(k) + 2]) as u32);
        let recipe = match d.get(extra_at(def) + extra::TINT..extra_at(def) + extra::TINT + 2) {
            Some(&[t0, t1]) if (t0, t1) != (0, 0) => Some(machine::join_data(t0, t1) as u32),
            _ => None,
        };
        match arrow_colors(def, n, holds, recipe) {
            // `GuiProgress.warning`: the whole arrow, uncoloured.
            _ if issues & engine::ISSUE_MISMATCH != 0 => crate::gui::progress_warned(draw, kind, [ox + x, oy + y], fraction),
            Some((from, to)) => crate::gui::progress_colored(draw, kind, [ox + x, oy + y], fraction, from, to),
            None => crate::gui::progress_of(draw, kind, [ox + x, oy + y], fraction),
        }
    }
    let energy = machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]) as f32;
    let max = machine::join_data(d[data::MAX_ENERGY], d[data::MAX_ENERGY + 1]).max(1) as f32;
    let shown = d.get(extra_at(def) + extra::SHOWN).copied().unwrap_or(0);
    if let Some(bar) = m.power {
        if bar[2] > bar[3] {
            crate::gui::horizontal_bar(draw, at(bar), energy / max, 0xFF_3C_FE_9A);
        } else {
            crate::gui::power_bar(draw, at(bar), energy / max);
        }
        if issues & (engine::ISSUE_ENERGY | engine::ISSUE_REDUCED) != 0 {
            crate::gui::bar_warning(draw, at(bar), energy / max);
        }
        crate::gui::retip(crate::gui::Tip::Energy(energy.max(0.0) as u64, max as u64));
    }
    if def.id == "mekanism:chemical_crystallizer" {
        // The chemical and what it crystallizes to, or that nothing takes it.
        let mut lines = Vec::new();
        let item = item_at(host, shown.abs());
        if let Some(name) = crate::chemical::resource_name(host, d[tank_at(0) + 3], true) {
            lines.push(name);
            lines.push(match item {
                Some(item) => crate::mb_screen::tr(host, "generic.mekanism.parenthesis", &[&item_name(host, &item.id(host))]),
                None => crate::mb_screen::tr(host, "gui.mekanism.no_recipe", &[]),
            });
        }
        crate::mb_screen::inner_screen(draw, at(CRYSTAL_SCREEN), &lines, 0.8);
        draw.sprite("mekanism:slot/dark", [0.0, 0.0, 18.0, 18.0], at([128.0, 13.0, 18.0, 18.0]), None);
        if let Some(item) = item.filter(|_| shown > 0) {
            draw.item(item, [ox + 129.0, oy + 14.0], 16.0);
        }
    }
    if def.id == NUCLEO {
        crate::gui::gauge_warned(draw, at(NUCLEO_ENERGY), energy / max, 0xFF_C0_20_20, crate::gui::Fill::Energy, issues & engine::ISSUE_ENERGY != 0);
        crate::gui::retip(crate::gui::Tip::Energy(energy.max(0.0) as u64, max as u64));
        crate::mb_screen::inner_screen(draw, at(NUCLEO_SCREEN), &[], 0.8);
        // `PROCESS_RATE`, centred at the bottom of the screen, and the bolts across it.
        let percent = crate::mb_screen::tr(host, "generic.mekanism.percent", &[&shown.to_string()]).replace("%%", "%");
        let text = crate::mb_screen::tr(host, "gui.mekanism.process_rate", &[&percent]);
        let wide = draw.text_width(&text) * 0.8;
        let [sx, sy, sw, sh] = NUCLEO_SCREEN;
        draw.text_scaled(&text, [ox + sx + (sw - wide) / 2.0, oy + sy + sh - 2.0 - 7.2], 0xFF_3C_FE_9A, false, 0.8);
        draw_bolts(draw, event.origin, bolt_count(shown));
        // The rate bar: the operation's progress, purple.
        crate::gui::horizontal_bar(draw, at(NUCLEO_RATE), fraction, 0xFF_64_1E_AA);
        if issues & engine::ISSUE_MISMATCH != 0 {
            crate::gui::bar_warning(draw, at(NUCLEO_RATE), fraction);
        }
        crate::gui::retip(crate::gui::Tip::Progress(fraction));
    }
    crate::gui::warning_tab(draw, event.origin, m.size[0], &warnings(issues));
}

/// Upgrade slots take only upgrades.
struct ChemSlots(&'static ChemDef);

#[mod_api::horizon_part]
impl mod_api::MenuPart for ChemSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main {
            return;
        }
        crate::upgrade_install::slot_rule(host, self.0.id, self.0.layout.upgrades, event);
        if self.0.layout.item_out == Some(event.slot) {
            event.may_place = false;
        }
        // Chemical item slots take only items that hold a chemical.
        if let Some(f) = fluid_slots(self.0).filter(|f| event.slot >= f.input) {
            event.may_place &= event.slot == f.input && {
                let at = host.level(host.dimension()).zip(event.context.pos);
                match crate::chem_fluid_slots::known(host, event.stack) {
                    Some(held) => fluid_item_fits(host, self.0, &held, fluid_tank_now(host, self.0, at)),
                    None => crate::chem_fluid_slots::is_other_container(host, event.stack),
                }
            };
        } else if event.slot >= self.0.layout.slots {
            let empties = chem_slots(self.0).iter().any(|(slot, _, kind)| *slot == event.slot && matches!(kind, ChemSlot::Fill));
            event.may_place &= if empties { crate::item_chemicals::empties(host, event.stack) } else { crate::item_chemicals::fits(host, event.stack) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::serde_json::Value;

    /// Every chemical machine's menu type matches its layout and its block exists.
    #[test]
    fn menu_types_and_blocks_match_the_chemical_machines() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for def in &CHEM_MACHINES {
            let (ns, name) = def.id.split_once(':').unwrap();
            assert!(root.join(format!("data/{ns}/horizon/block/{name}.json")).exists(), "{}: no block", def.id);
            let path = root.join(format!("data/{ns}/horizon/menu/{name}.json"));
            let json: Value = mod_api::serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{} missing", path.display()))).unwrap();
            assert_eq!(json["slots"].as_u64(), Some(total_slots(def) as u64), "{}: slots", def.id);
            assert!(json["data_slots"].as_u64().unwrap_or(0) >= data_total(def) as u64, "{}: data slots", def.id);
            let results: Vec<usize> = json["results"].as_array().map(|a| a.iter().map(|v| v.as_u64().unwrap() as usize).collect()).unwrap_or_default();
            assert_eq!(results, def.layout.item_out.into_iter().collect::<Vec<_>>(), "{}: results", def.id);
            let at = slot_positions(def);
            assert_eq!(at.iter().filter(|s| s.is_some()).count(), total_slots(def), "{}: every slot drawn", def.id);
            // They lie in the panel, apart (the upgrade slots wait off the screen).
            let screen = screen_for(def);
            crate::gui::assert_slots_inside(def.id, [screen.width, screen.height], screen.inventory_y, &at);
            // Nor does one lie over the inventory label.
            if let Some([lx, ly]) = mek(def).inventory_label {
                let over = |p: &[f32; 2]| p[0] >= 0.0 && p[0] - 1.0 < lx + 54.0 && p[0] + 17.0 > lx && p[1] - 1.0 < ly + 8.0 && p[1] + 17.0 > ly;
                assert!(!at.iter().flatten().any(over), "{}: a slot over the inventory label", def.id);
            }
            // Each machine's recipe types are registered.
            for t in def.recipe_types {
                assert!(crate::generated::RECIPE_TYPES.contains(t), "{t}");
            }
        }
    }

    #[test]
    fn layouts_are_consistent() {
        // (Also checks the separator's dump rules here, as `ChemicalUtils.dump` has them.)
        use crate::logistics::DumpMode;
        assert_eq!(dump::dumped(DumpMode::Idle, 2_400, 2_400, 8), 0);
        assert_eq!(dump::dumped(DumpMode::Dumping, 2_400, 2_400, 8 * 4), 32);
        assert_eq!(dump::dumped(DumpMode::Dumping, 5, 2_400, 8), 5);
        // Excess: down to 85% (2,040 of 2,400), at most 1,024 a tick.
        assert_eq!(dump::dumped(DumpMode::DumpingExcess, 2_400, 2_400, 8), 360);
        assert_eq!(dump::dumped(DumpMode::DumpingExcess, 2_000, 2_400, 8), 0);
        assert_eq!(dump::dumped(DumpMode::DumpingExcess, 24_000, 24_000, 8), 1_024);
        for def in &CHEM_MACHINES {
            let l = &def.layout;
            for &i in l.chem_in.iter().chain(l.chem_out) {
                assert!(i < l.chems.len(), "{}", def.id);
            }
            for i in l.fluid_in.iter().chain(&l.fluid_out) {
                assert!(*i < l.fluids.len(), "{}", def.id);
            }
            let mut used: Vec<usize> = l.item_in.into_iter().chain(l.item_out).chain(l.energy).chain(l.upgrades).collect();
            let n = used.len();
            used.sort();
            used.dedup();
            assert_eq!(used.len(), n, "{}: slots overlap", def.id);
            assert_eq!(*used.last().unwrap() + 1, l.slots, "{}", def.id);
        }
    }

    #[test]
    fn chemical_item_slots_follow_mekanisms_tiles() {
        // The nucleosynthesizer's steps a tick and the rate and bolts they show.
        let nucleo = CHEM_MACHINES.iter().find(|d| d.id == NUCLEO).unwrap();
        assert_eq!((nucleo_steps(nucleo, 6_000, 15), nucleo_steps(nucleo, 0, 15), nucleo_steps(&CHEM_MACHINES[0], 6_000, 15)), (20, 1, 1));
        assert_eq!((process_rate(300, 15), bolt_count(2_000), bolt_count(100), bolt_count(0)), (2_000, 3, 1, 0));
        for seed in 0..50 {
            let b = bolt(seed);
            assert!((14..=18).contains(&b.len()) && b.iter().all(|(p, _)| (18.0..86.0).contains(&p[1])));
            assert!(b[0].0 == [47.0, 50.0] && b[b.len() - 1].0 == [147.0, 50.0]);
            assert!(b.windows(2).all(|w| w[0].0[0] < w[1].0[0]));
        }
        assert_eq!(warnings(1 | engine::ISSUE_ENERGY), ["no_recipe", "no_energy"]);
        assert_eq!(warnings(1 << (engine::ISSUE_FULL + 2)), ["no_space"]);
        assert_eq!(warnings(engine::ISSUE_MISMATCH | engine::ISSUE_REDUCED), ["input_doesnt_produce_output", "no_energy.reduced_rate"]);
        // Hydrogen: four ticks of 256 operations with eight speed upgrades, all in the buffer.
        let separator = CHEM_MACHINES.iter().find(|d| is_separator(d)).unwrap();
        let most = hydrogen_energy(i64::from(separator.base_usage), &Upgrades { speed: 8, ..Default::default() });
        assert_eq!(most, i64::from(separator.base_usage) * 1024);
        assert!(i64::from(buffer_capacity(separator)) >= most);
        // A reaction's own joules go through the upgrades with the machine's, over its duration.
        let chamber = CHEM_MACHINES.iter().find(|d| d.id.ends_with("pressurized_reaction_chamber")).unwrap();
        assert_eq!(max_energy(chamber, chamber.usage() + 10, 60, &Upgrades::default()), i64::from(chamber.usage() + 10) * 60);
        assert_eq!(max_energy(chamber, 10, 60, &Upgrades { speed: 8, ..Default::default() }), 1_000 * 6);
        // Only the pigment machines' arrows are coloured.
        let colors = |id: &str, n| arrow_colors(CHEM_MACHINES.iter().find(|d| d.id.ends_with(id)).unwrap(), n, |k| Some(k as u32), None);
        assert_eq!(colors("pigment_mixer", 1), Some((1, 2)));
        assert_eq!(colors("painting_machine", 0), Some((0, 0xFFFF_FFFF)));
        assert_eq!(colors("chemical_oxidizer", 0), None);
        let def = |id: &str| CHEM_MACHINES.iter().find(|d| d.id == id).unwrap();
        let kinds = |id: &str| chem_slots(def(id)).into_iter().map(|(_, k, kind)| (k, kind)).collect::<Vec<_>>();
        assert_eq!(kinds("mekanism:chemical_oxidizer"), [(0, ChemSlot::Drain)]);
        assert_eq!(kinds("mekanism:chemical_infuser"), [(0, ChemSlot::Fill), (1, ChemSlot::Fill), (2, ChemSlot::Drain)]);
        assert_eq!(kinds("mekanism:electrolytic_separator"), [(0, ChemSlot::Drain), (1, ChemSlot::Drain)]);
        assert_eq!(kinds("mekanism:rotary_condensentrator"), [(0, ChemSlot::Rotary)]);
        assert_eq!(kinds("mekanism:chemical_washer"), [(1, ChemSlot::Drain)]);
        assert!(kinds("mekanism:pressurized_reaction_chamber").is_empty());
        // They come after the layout's own slots.
        let oxidizer = def("mekanism:chemical_oxidizer");
        assert_eq!(chem_slots(oxidizer)[0].0, oxidizer.layout.slots);
    }

    #[test]
    fn item_presets_follow_mekanisms_attached_side_config() {
        use crate::sides::DataType::*;
        let def = |id: &str| CHEM_MACHINES.iter().find(|d| d.id == id).unwrap();
        // Front, left, right, back, top, bottom.
        assert_eq!(item_slots(def("mekanism:chemical_infuser")).defaults(), [Output, Input1, Input2, Energy, None, None]);
        assert_eq!(item_slots(def("mekanism:electrolytic_separator")).defaults(), [Input, Output1, Output2, Energy, None, None]);
        assert_eq!(item_slots(def("mekanism:chemical_dissolution_chamber")).defaults(), [Input, Input, Output, Energy, Input, Extra]);
        assert_eq!(item_slots(def("mekanism:chemical_oxidizer")).defaults(), [Input, Input, Output, Energy, Input, Input]);
        assert_eq!(item_slots(def("mekanism:isotopic_centrifuge")).defaults(), [Input, Input, Output, Energy, None, Input]);
        assert_eq!(item_slots(def("mekanism:solar_neutron_activator")).defaults(), [Input, Input, Output, Input, None, Input]);
        // The oxidizer's output face reaches its chemical slot; the infuser's input 1 its left slot.
        let oxidizer = item_slots(def("mekanism:chemical_oxidizer"));
        assert_eq!(oxidizer.reach(Output).0, vec![chem_slots(def("mekanism:chemical_oxidizer"))[0].0]);
        let infuser = item_slots(def("mekanism:chemical_infuser"));
        let slots = chem_slots(def("mekanism:chemical_infuser"));
        assert_eq!(infuser.reach(Input1).0, vec![slots[0].0]);
        assert_eq!(infuser.reach(InputOutput).0.len(), 3);
        assert!(!infuser.supports(Extra));
    }
}
