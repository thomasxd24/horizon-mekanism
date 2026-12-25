//! Mekanism's config options as settings (Options > Mods > Mekanism, or a dedicated server's data
//! folder), from the table `tools/gen_config.py` reads out of Mekanism's config classes: the same
//! defaults, the same ranges, the comments as tooltips.
//!
//! The code reads the cached values (`usage::LASER.get()`). The world's side fills them once a
//! second ([`refresh`]), so a change needs no restart unless [`Entry::restart`] says so.
//! In tests they are Mekanism's defaults.
//!
//! Only options the code reads are settings ([`wired`]): the table holds the others too, but one
//! that changes nothing isn't shown.
//!
//! Adapted: a setting's row is a slider, which stops at 100 times the default where Mekanism
//! allows numbers up to 2^63; the client doesn't get a dedicated server's values, so its bars are
//! drawn with its own.

use mod_api::{Host, Registrar, SettingSpec};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The config file (class) of an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum File {
    General,
    Usage,
    Storage,
    Gear,
    Tiers,
    World,
    Client,
    Startup,
}

impl File {
    const fn prefix(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Usage => "usage",
            Self::Storage => "storage",
            Self::Gear => "gear",
            Self::Tiers => "tiers",
            Self::World => "world",
            Self::Client => "client",
            Self::Startup => "startup",
        }
    }
}

/// An option's default and range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bool(bool),
    Int { default: i64, min: i64, max: i64 },
    Float { default: f64, min: f64, max: f64 },
    Color(u32),
    Choice(usize, &'static [&'static str]),
    List(&'static [&'static str]),
}

/// One option: where Mekanism keeps it, its default and range, and its current value.
pub struct Entry {
    pub file: File,
    /// Mekanism's path in that file (`teleporter.base`).
    pub path: &'static str,
    pub kind: Kind,
    pub comment: &'static str,
    /// The value's bits: an `i64`, an `f64`, or a small number.
    bits: AtomicU64,
    /// A list's stored entries; `None` for its default and for every other kind.
    list: std::sync::Mutex<Option<Vec<String>>>,
}

impl Entry {
    const fn new(file: File, path: &'static str, kind: Kind, comment: &'static str) -> Self {
        let bits = match kind {
            Kind::Bool(on) => on as u64,
            Kind::Int { default, .. } => default as u64,
            Kind::Float { default, .. } => default.to_bits(),
            Kind::Color(c) => c as u64,
            Kind::Choice(at, _) => at as u64,
            Kind::List(_) => 0,
        };
        Self { file, path, kind, comment, bits: AtomicU64::new(bits), list: std::sync::Mutex::new(None) }
    }

    /// The setting's key: the file and Mekanism's path in snake case (`usage.digital_miner`). A
    /// key over Horizon's 64 characters goes without the path's middle part.
    pub fn key(&self) -> String {
        let mut key = format!("{}.", self.file.prefix());
        let mut before = '.';
        for c in self.path.chars() {
            if c.is_ascii_uppercase() && (before.is_ascii_lowercase() || before.is_ascii_digit()) {
                key.push('_');
            }
            key.push(c.to_ascii_lowercase());
            before = c;
        }
        if key.len() > 64 {
            key = key.replace(".damage_absorption.", ".");
        }
        key
    }

    /// The row's label: the path's words (`Teleporter: dimension penalty`).
    fn label(&self) -> String {
        let key = self.key();
        let words = key.split_once('.').map_or("", |(_, path)| path).replace('.', ": ").replace('_', " ");
        let mut chars = words.chars();
        chars.next().map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
    }

    /// Takes a stored text, clamped to Mekanism's range; an unreadable one is the default.
    pub fn read(&self, stored: Option<&str>) {
        let text = stored.map(str::trim);
        let number = || text.and_then(|t| t.parse::<f64>().ok()).filter(|v| v.is_finite());
        let bits = match self.kind {
            Kind::Bool(default) => crate::settings::parse(text, default) as u64,
            Kind::Int { default, min, max } => {
                // Whole numbers first: past 2^53 an `f64` would round them.
                let v = text.and_then(|t| t.parse::<i64>().ok()).or_else(|| number().map(|v| v.round() as i64));
                v.unwrap_or(default).clamp(min, max) as u64
            }
            Kind::Float { default, min, max } => number().unwrap_or(default).clamp(min, max).to_bits(),
            Kind::Choice(default, options) => number().map(|v| v as usize).filter(|at| *at < options.len()).unwrap_or(default) as u64,
            Kind::List(_) => {
                *self.list.lock().unwrap() = text.map(list_of);
                return;
            }
            Kind::Color(_) => return,
        };
        self.bits.store(bits, Ordering::Relaxed);
    }

    /// The setting's row; `None` for a kind a settings page has no row for.
    fn spec(&self) -> Option<SettingSpec> {
        let (key, label) = (self.key(), self.label());
        let spec = match self.kind {
            Kind::Bool(default) => SettingSpec::toggle(key, label, default),
            Kind::Int { default, min, max } => {
                let most = max.min(default.saturating_mul(100).max(100));
                SettingSpec::range(key, label, min as f64, most as f64, 1.0, default as f64)
            }
            Kind::Float { default, min, max } => {
                let most = max.min((default * 100.0).max(1.0));
                SettingSpec::range(key, label, min, most, ((most - min) / 10_000.0).min(0.01), default)
            }
            Kind::Choice(default, options) => SettingSpec::choice(key, label, options.iter().copied(), default),
            Kind::Color(default) => SettingSpec::color(key, label, default),
            Kind::List(_) => return None,
        };
        let restart = if self.restart() { " Restart the game or server after a change." } else { "" };
        Some(spec.tooltip(format!("{}{restart}", self.comment)))
    }

    /// Whether part of what it sets is declared once, while the game starts: a block's energy
    /// buffer (`Registrar::block_energy`) can't change afterwards. The tiers' numbers are read
    /// when used, as Mekanism's tiers read their `CachedLongValue`.
    pub fn restart(&self) -> bool {
        match self.file {
            File::Usage => !self.path.starts_with("teleporter."),
            File::Storage | File::Startup => true,
            _ => RESTART.iter().any(|(file, path)| *file == self.file && *path == self.path),
        }
    }
}

/// The other files' options that size something declared once.
const RESTART: &[(File, &str)] = &[
    (File::Client, "rendering.berRange"),
    (File::General, "digital_miner.silkMultiplier"),
    (File::General, "digital_miner.maxRadius"),
    (File::General, "maxUpgradeMultiplier"),
    (File::Gear, "jetpack.capacity"),
    (File::Gear, "scuba_tank.capacity"),
    (File::Gear, "flamethrower.capacity"),
    (File::Gear, "mekasuit.jetpackMaxStorage"),
    (File::Gear, "gauge_dropper.capacity"),
];

pub struct Bool(pub Entry);
pub struct Int(pub Entry);
pub struct Float(pub Entry);
pub struct Color(pub Entry);
pub struct Choice(pub Entry);
pub struct List(pub Entry);

impl Bool {
    const fn new(file: File, path: &'static str, default: bool, comment: &'static str) -> Self {
        Self(Entry::new(file, path, Kind::Bool(default), comment))
    }
    pub fn get(&self) -> bool {
        self.0.bits.load(Ordering::Relaxed) != 0
    }
}

impl Int {
    const fn new(file: File, path: &'static str, default: i64, min: i64, max: i64, comment: &'static str) -> Self {
        Self(Entry::new(file, path, Kind::Int { default, min, max }, comment))
    }
    pub fn get(&self) -> i64 {
        self.0.bits.load(Ordering::Relaxed) as i64
    }
    /// Adapted: a fluid amount is 32-bit in the game, Mekanism's options go to 2^63.
    pub fn fluid_amount(&self) -> u32 {
        crate::energy::clamp_i32(self.get()) as u32
    }
}

/// `BaseTier`'s names, in the order of [`tiers`]' arrays.
pub const TIERS: [&str; 5] = ["basic", "advanced", "elite", "ultimate", "creative"];
/// The creative tier's place in [`TIERS`].
pub const CREATIVE: usize = 4;

impl Float {
    const fn new(file: File, path: &'static str, default: f64, min: f64, max: f64, comment: &'static str) -> Self {
        Self(Entry::new(file, path, Kind::Float { default, min, max }, comment))
    }
    pub fn get(&self) -> f64 {
        f64::from_bits(self.0.bits.load(Ordering::Relaxed))
    }
}

impl Color {
    const fn new(file: File, path: &'static str, default: u32, comment: &'static str) -> Self {
        Self(Entry::new(file, path, Kind::Color(default), comment))
    }
}

impl Choice {
    /// The option's place in the choice's list.
    pub fn get(&self) -> usize {
        self.0.bits.load(Ordering::Relaxed) as usize
    }
    const fn new(file: File, path: &'static str, default: usize, options: &'static [&'static str], comment: &'static str) -> Self {
        Self(Entry::new(file, path, Kind::Choice(default, options), comment))
    }
}

impl List {
    const fn new(file: File, path: &'static str, default: &'static [&'static str], comment: &'static str) -> Self {
        Self(Entry::new(file, path, Kind::List(default), comment))
    }
    /// The stored list, none while it is the default one.
    pub fn stored(&self) -> Option<Vec<String>> {
        self.0.list.lock().unwrap().clone()
    }
    /// Whether the stored list names `value`, else the default one.
    pub fn has(&self, value: &str) -> bool {
        let Kind::List(default) = self.0.kind else { return false };
        match &*self.0.list.lock().unwrap() {
            Some(list) => list.iter().any(|v| v == value),
            None => default.contains(&value),
        }
    }
}

/// A stored list's entries: Mekanism's own notation (`["a", "b"]`) or words between commas or
/// spaces.
fn list_of(text: &str) -> Vec<String> {
    text.split([',', '[', ']', '"', '\'']).flat_map(str::split_whitespace).map(str::to_owned).collect()
}

/// The lists read here. A settings page has no kind of row for one, so a list is set in the
/// setting's file (`horizon-mods/.horizon-mod-data/<mod>/general.cardboard_box.mod_blacklist`,
/// `general.oredictionificator.validItemFilters.c`).
static LISTS: [&List; 2] = [&general::CARDBOARD_MOD_BLACKLIST, &general::VALID_OREDICTIONIFICATOR_FILTERS];

/// `VerticalAnchor`'s kinds and `HeightShape`, as `WorldConfig` names them.
const ANCHORS: [&str; 3] = ["ABSOLUTE", "ABOVE_BOTTOM", "BELOW_TOP"];
const SHAPES: [&str; 2] = ["TRAPEZOID", "UNIFORM"];

/// `WorldConfig.OreVeinConfig`: one vein of an ore.
pub struct OreVein {
    /// The placed feature.
    pub feature: &'static str,
    pub ore_generates: &'static Bool,
    pub generates: Bool,
    pub per_chunk: Int,
    pub max_size: Int,
    pub air_discard: Float,
    pub shape: Choice,
    pub plateau: Int,
    pub min: (Choice, Int),
    pub max: (Choice, Int),
}

impl OreVein {
    fn each(&'static self, f: &mut dyn FnMut(&'static Entry)) {
        for e in [&self.generates.0, &self.per_chunk.0, &self.max_size.0, &self.air_discard.0, &self.shape.0, &self.plateau.0, &self.min.0.0, &self.min.1.0, &self.max.0.0, &self.max.1.0] {
            f(e);
        }
    }
}

#[allow(dead_code)] // the whole of Mekanism's config; `wired` names what the port reads
mod table {
    use super::{ANCHORS, Bool, Choice, Color, Entry, File, Float, Int, List, OreVein, SHAPES};
    include!("generated/config.rs");
}
pub use table::*;

/// Whether the code reads this option through [`table`], which is what makes it a setting.
pub fn wired(e: &Entry) -> bool {
    match e.file {
        File::Usage => true,
        File::Tiers | File::Storage => true,
        File::General => GENERAL.contains(&e.path),
        File::Gear => GEAR.contains(&e.path),
        File::Client => CLIENT.contains(&e.path),
        File::World | File::Startup => true,
    }
}

/// `GeneralConfig`'s options read here (`settings.rs` and `server_config.rs` hold older ones).
const GENERAL: &[&str] = &[
    "alphaWarning",
    "blockDeactivationDelay",
    "cardboard_box.strictUnboxing",
    "prefilled.fluidTanks",
    "prefilled.chemicalTanks",
    "energy_conversion.maxEnergyPerSteam",
    "maxUpgradeMultiplier",
    "maxSolarNeutronActivatorRate",
    "pump.pumpInfiniteFluidSources",
    "digital_miner.maxRadius",
    "radiation.wasteBarrelCapacity",
    "auto_eject.dumpExcessKeepRatio",
    "auto_eject.fluid",
    "auto_eject.chemical",
    "nutritional_paste.saturation",
    "nutritional_paste.mbPerFood",
    "digital_miner.silkMultiplier",
    "digital_miner.ticksPerMine",
    "sps.inputPerAntimatter",
    "quantum_entangloporter.energyBuffer",
    "quantum_entangloporter.fluidBuffer",
    "quantum_entangloporter.chemicalBuffer",
    "sps.energyPerInput",
    "sps.outputTankCapacity",
    "boiler.waterPerTank",
    "boiler.steamPerTank",
    "boiler.heatedCoolantPerTank",
    "boiler.cooledCoolantPerTank",
    "boiler.superheatingHeatTransfer",
    "dynamic_tank.mBPerTank",
    "thermal_evaporation.fluidPerTank",
    "thermal_evaporation.outputTankCapacity",
    "heater.resistiveEfficiency",
    "heater.heatPerFuelTick",
    "heater.fuelwoodTickMultiplier",
    "pump.maxPlenisherNodes",
    "pump.range",
    "pump.heavyWaterAmount",
    "laser.range",
    "laser.energyPerHardness",
    "laser.energyPerDamage",
];

/// `ClientConfig`'s options read here.
const CLIENT: &[&str] = &[
    "rendering.energyColor",
    "rendering.berRange",
    "hud.renderMekaSuitEnergyBar",
    "hud.avoidSoundSubtitleOverlap",
    "rendering.particle.machineEffects",
    "rendering.particle.multiblockFormation",
    "rendering.particle.radiationParticleRadius",
    "rendering.particle.radiationParticleCount",
    "rendering.particle.magneticAttraction",
    "rendering.particle.toolAOE",
    "accessibility.whiteRadialText",
    "accessibility.opaqueTransmitters",
];

/// `GearConfig`'s options read here.
const GEAR: &[&str] = &[
    "baseItemChargeRate",
    "jetpack.fillRate",
    "scuba_tank.fillRate",
    "flamethrower.fillRate",
    "canteen.transferRate",
    "gauge_dropper.transferRate",
    "gauge_dropper.capacity",
    "atomic_disassembler.attackSpeed",
    "mekatool.baseDamage",
    "mekatool.attackSpeed",
    "mekasuit.nutritionalTransferRate",
    "mekasuit.jetpackTransferRate",
    "mekasuit.damage_absorption.unspecifiedDamageReductionRatio",
    "mekasuit.damage_absorption.fallDamageReductionRatio",
    "mekasuit.energy_usage.fall",
    "atomic_disassembler.slowMode",
    "atomic_disassembler.fastMode",
    "atomic_disassembler.slowEnergyChance",
    "atomic_disassembler.miningCount",
    "atomic_disassembler.veinMining",
    "mekatool.extendedMining",
    "mekatool.energy_usage.normal",
    "mekatool.energy_usage.fast",
    "mekatool.energy_usage.super_fast",
    "mekatool.energy_usage.extreme",
    "mekatool.energy_usage.weapon",
    "mekatool.energy_usage.hoe",
    "mekatool.energy_usage.shovel",
    "mekatool.energy_usage.axe",
    "mekatool.energy_usage.shearEntity",
    "mekatool.energy_usage.shearTrim",
    "jetpack.capacity",
    "scuba_tank.capacity",
    "flamethrower.capacity",
    "canteen.maxStorage",
    "mekasuit.nutritionalMaxStorage",
    "mekasuit.jetpackMaxStorage",
    "atomic_disassembler.maxEnergy",
    "atomic_disassembler.chargeRate",
    "electric_bow.maxEnergy",
    "electric_bow.chargeRate",
    "robit.maxEnergy",
    "robit.chargeRate",
    "energy_tablet.maxEnergy",
    "energy_tablet.chargeRate",
    "free_runner.maxEnergy",
    "free_runner.chargeRate",
    "portable_teleporter.maxEnergy",
    "portable_teleporter.chargeRate",
    "mekatool.baseEnergyCapacity",
    "mekatool.chargeRate",
    "mekasuit.baseHelmetEnergyCapacity",
    "mekasuit.helmetChargeRate",
    "mekasuit.baseChestplateEnergyCapacity",
    "mekasuit.chestplateChargeRate",
    "mekasuit.baseLeggingsEnergyCapacity",
    "mekasuit.leggingsChargeRate",
    "mekasuit.baseBootsEnergyCapacity",
    "mekasuit.bootsChargeRate",
    "atomic_disassembler.energyUsage",
    "atomic_disassembler.fastEnergyUsage",
    "atomic_disassembler.energyUsageWeapon",
    "atomic_disassembler.minDamage",
    "atomic_disassembler.maxDamage",
    "electric_bow.energyUsage",
    "electric_bow.energyUsageFlame",
    "free_runner.fallEnergyCost",
    "free_runner.fallDamageReductionRatio",
    "portable_teleporter.base",
    "portable_teleporter.distance",
    "portable_teleporter.dimensionPenalty",
    "mekatool.baseEfficiency",
    "mekatool.maxTeleportReach",
    "mekatool.energy_usage.silk",
    "mekatool.energy_usage.slowEnergyChance",
    "mekatool.energy_usage.teleport",
    "mekasuit.inventoryChargeRate",
    "mekasuit.damage_absorption.magicDamageReductionRatio",
    "mekasuit.energy_usage.magicReduce",
    "mekasuit.energy_usage.jump",
    "mekasuit.energy_usage.elytra",
    "mekasuit.energy_usage.energyUsagePotionTick",
    "mekasuit.energy_usage.sprintBoost",
    "mekasuit.energy_usage.gravitationalModulation",
    "mekasuit.energy_usage.visionEnhancement",
    "mekasuit.energy_usage.hydrostaticRepulsion",
    "mekasuit.energy_usage.nutritionalInjection",
    "mekasuit.energy_usage.itemAttraction",
    "mekasuit.energy_usage.helmetDamage",
    "mekasuit.energy_usage.chestplateDamage",
    "mekasuit.energy_usage.leggingsDamage",
    "mekasuit.energy_usage.bootsDamage",
    "mekasuit.gravitationalVibrations",
    "flamethrower.destroyItems",
];

fn each_wired(f: &mut dyn FnMut(&'static Entry)) {
    for p in &OREDICT_PREFIXES {
        f(&p.0);
    }
    each(&mut |e| {
        if wired(e) {
            f(e);
        }
    });
}

/// `MekanismConfig.usage`'s value for a machine by its block's name; `base` for one without.
pub fn machine_usage(id: &str, base: u32) -> u32 {
    let option = match id.strip_prefix("mekanism:").unwrap_or(id) {
        "enrichment_chamber" => &usage::ENRICHMENT_CHAMBER,
        "osmium_compressor" => &usage::OSMIUM_COMPRESSOR,
        "combiner" => &usage::COMBINER,
        "crusher" => &usage::CRUSHER,
        "metallurgic_infuser" => &usage::METALLURGIC_INFUSER,
        "purification_chamber" => &usage::PURIFICATION_CHAMBER,
        "energized_smelter" => &usage::ENERGIZED_SMELTER,
        "chemical_injection_chamber" => &usage::CHEMICAL_INJECTION_CHAMBER,
        "precision_sawmill" => &usage::PRECISION_SAWMILL,
        "rotary_condensentrator" => &usage::ROTARY_CONDENSENTRATOR,
        "chemical_oxidizer" => &usage::CHEMICAL_OXIDIZER,
        "chemical_infuser" => &usage::CHEMICAL_INFUSER,
        "chemical_dissolution_chamber" => &usage::CHEMICAL_DISSOLUTION_CHAMBER,
        "chemical_washer" => &usage::CHEMICAL_WASHER,
        "chemical_crystallizer" => &usage::CHEMICAL_CRYSTALLIZER,
        "pressurized_reaction_chamber" => &usage::PRESSURIZED_REACTION_BASE,
        "isotopic_centrifuge" => &usage::ISOTOPIC_CENTRIFUGE,
        "antiprotonic_nucleosynthesizer" => &usage::ANTIPROTONIC_NUCLEOSYNTHESIZER,
        "pigment_extractor" => &usage::PIGMENT_EXTRACTOR,
        "pigment_mixer" => &usage::PIGMENT_MIXER,
        "painting_machine" => &usage::PAINTING_MACHINE,
        _ => return base,
    };
    option.get() as u32
}

const fn prefix(path: &'static str) -> Bool {
    Bool::new(File::General, path, true, "Whether the Oredictionificator takes tags with this prefix (one of Mekanism's validItemFilters).")
}

/// `validOredictionificatorFilters`. Adapted: a mod's settings have no text or list, so each of
/// Mekanism's prefixes is a switch; other ones go in the list's file ([`LISTS`]).
static OREDICT_PREFIXES: [Bool; 6] = [
    prefix("oredictionificator.validItemFilters.c.ingots"),
    prefix("oredictionificator.validItemFilters.c.ores"),
    prefix("oredictionificator.validItemFilters.c.dusts"),
    prefix("oredictionificator.validItemFilters.c.nuggets"),
    prefix("oredictionificator.validItemFilters.c.storage_blocks"),
    prefix("oredictionificator.validItemFilters.c.raw_materials"),
];

/// Whether a filter may name the tag `<ns>:<path>`: by the stored list, else by the switches,
/// which are of `c`'s tags. A listed prefix with no namespace is of `c` too.
pub fn oredict_valid(ns: &str, path: &str) -> bool {
    const NAMES: [&str; 6] = ["ingots/", "ores/", "dusts/", "nuggets/", "storage_blocks/", "raw_materials/"];
    match general::VALID_OREDICTIONIFICATOR_FILTERS.stored() {
        Some(list) => listed(&list, ns, path),
        None => ns == "c" && NAMES.into_iter().zip(&OREDICT_PREFIXES).any(|(name, on)| on.get() && path.starts_with(name)),
    }
}

/// `TileEntityOredictionificator.isPossibleFilter` over the list's prefixes.
fn listed(list: &[String], ns: &str, path: &str) -> bool {
    list.iter().any(|p| {
        let (of, prefix) = p.split_once(':').unwrap_or(("c", p));
        of == ns && path.starts_with(prefix)
    })
}

static TICKS: AtomicU32 = AtomicU32::new(0);

/// Reads the settings where the world runs, once a second (called every server tick).
pub fn refresh(host: &dyn Host) {
    if TICKS.fetch_add(1, Ordering::Relaxed).is_multiple_of(20) {
        each_wired(&mut |e| {
            // `gameRestart()`: the start-up options keep the value the game started with.
            if e.file != File::Startup {
                e.read(host.setting(crate::MOD_ID, &e.key()).as_deref());
            }
        });
        for list in LISTS {
            let key = list.0.key();
            list.0.read(host.setting(crate::MOD_ID, &key).or_else(|| stored(&key)).as_deref());
        }
    }
}

/// `MekanismTileEntityRenderer.getViewDistance`: `berRange`. Horizon asks each block once.
struct BerRange;

static CLIENT_TICKS: AtomicU32 = AtomicU32::new(0);

/// Reads the client options (`ClientConfig`) once a second, also while playing on a server.
pub fn refresh_client(host: &dyn mod_api::ClientHost) {
    if CLIENT_TICKS.fetch_add(1, Ordering::Relaxed).is_multiple_of(20) {
        each_wired(&mut |e| {
            if e.file == File::Client {
                e.read(host.setting(crate::MOD_ID, &e.key()).as_deref());
            }
        });
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for BerRange {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for BerRange {
    fn block_entity_view_distance(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntityViewDistanceEvent<'_>) {
        event.distance = client::BER_RANGE.get() as f64;
    }
}

/// Block entities whose renderer is a `MekanismTileEntityRenderer`.
pub fn ber_range(r: &mut dyn Registrar, kind: &mod_api::BlockEntityTypeKey) {
    r.block_entity_part(kind, BerRange).expect("mekanism renderer type");
}

pub fn register(r: &mut dyn Registrar, context: &mod_api::RegistrationContext) {
    each_wired(&mut |e| {
        let key = e.key();
        let value = context.setting(crate::MOD_ID, &key).unwrap_or_else(|_| stored(&key));
        e.read(value.as_deref());
        if let Some(spec) = e.spec() {
            let _ = r.register_setting(spec);
        }
    });
}

/// A setting's stored text from its file, where the registration has no snapshot of them.
/// Horizon keeps one file per key in `horizon-mods/.horizon-mod-data/<mod>/` of the working
/// directory (`Game::game_dir`). A dedicated server is the same engine, started in the server's
/// folder (`horizon-server-launch`: `--dedicated`, `current_dir`), so it is
/// `<server>/horizon-mods/.horizon-mod-data/mekanism/<key>` there.
pub(crate) fn stored(key: &str) -> Option<String> {
    std::fs::read_to_string(std::path::Path::new("horizon-mods/.horizon-mod-data").join(crate::MOD_ID).join(key)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listed_prefix_may_name_its_namespace() {
        let list = list_of("[\"ingots/\", \"forge:dusts/\"]");
        assert!(listed(&list, "c", "ingots/tin") && listed(&list, "forge", "dusts/tin"));
        assert!(!listed(&list, "forge", "ingots/tin") && !listed(&list, "c", "dusts/tin"));
    }

    /// Every option the code reads (`NAME.get()`) is a setting.
    #[test]
    fn every_option_is_read() {
        fn read_in(dir: &std::path::Path, out: &mut std::collections::BTreeSet<String>) {
            for path in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
                if path.is_dir() {
                    if !path.ends_with("generated") {
                        read_in(&path, out);
                    }
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("config.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for (at, _) in text.match_indices(".get()") {
                        out.extend(text[..at].rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).next().map(str::to_owned));
                    }
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut read = std::collections::BTreeSet::new();
        read_in(&src, &mut read);
        // `pub static NAME: Kind = Kind::new(File::General, "path", ...`
        let table = std::fs::read_to_string(src.join("generated/config.rs")).unwrap();
        let names: std::collections::BTreeMap<String, &str> = table
            .lines()
            .filter_map(|line| {
                let (name, rest) = line.trim().strip_prefix("pub static ")?.split_once(": ")?;
                let (file, rest) = rest.split_once("File::")?.1.split_once(", \"")?;
                Some((format!("{file} {}", rest.split_once('"')?.0), name))
            })
            .collect();
        let mut found = 0;
        each(&mut |e| {
            if names.get(&format!("{:?} {}", e.file, e.path)).is_some_and(|name| read.contains(*name)) {
                found += 1;
                assert!(wired(e), "{} is read but is no setting", e.key());
            }
        });
        assert!(found > 100, "only {found} options found in the code");
    }

    #[test]
    fn a_stored_list_is_read() {
        assert_eq!(list_of("[\"create\", \"ae2\"]"), ["create", "ae2"]);
        assert_eq!(list_of("create ae2,botania"), ["create", "ae2", "botania"]);
        let list = List::new(File::General, "test.list", &["minecraft"], "");
        assert!(list.has("minecraft"));
        list.0.read(Some("[\"create\"]"));
        assert!(list.has("create") && !list.has("minecraft"));
        list.0.read(None);
        assert!(!list.has("create"));
    }

    #[test]
    fn tier_settings_apply_without_a_restart() {
        each(&mut |e| assert!(e.file != File::Tiers || !e.restart(), "{}", e.key()));
    }

    #[test]
    fn every_setting_is_accepted_once() {
        let mut keys = std::collections::BTreeSet::new();
        each_wired(&mut |e| {
            let spec = e.spec().expect("a wired option has a row");
            assert!(spec.check().is_ok(), "{}: {:?}", e.key(), spec.check());
            assert!(keys.insert(e.key()), "{} twice", e.key());
        });
        assert!(keys.contains("usage.teleporter.dimension_penalty"));
        for key in &keys {
            assert!(!keys.iter().any(|k| k.starts_with(&format!("{key}."))), "{key} is a prefix of another");
        }
    }

    #[test]
    fn a_stored_value_is_clamped_to_mekanisms_range() {
        let int = Int::new(File::Usage, "a.bC", 5, 0, i64::MAX, "");
        assert_eq!((int.0.key().as_str(), int.get()), ("usage.a.b_c", 5));
        for (text, value) in [("12", 12), ("7.0", 7), ("-3", 0), ("9223372036854775807", i64::MAX), ("nonsense", 5)] {
            int.0.read(Some(text));
            assert_eq!(int.get(), value, "{text}");
        }
        int.0.read(None);
        assert_eq!(int.get(), 5);
        let float = Float::new(File::Gear, "x", 0.5, 0.0, 1.0, "");
        float.0.read(Some("4"));
        assert_eq!(float.get(), 1.0);
    }

    /// The machine tables' own numbers are the config's defaults.
    #[test]
    fn machine_usages_default_to_the_tables() {
        for m in crate::machine::MACHINES {
            assert_eq!(machine_usage(m.id, m.base_usage), m.base_usage, "{}", m.id);
        }
        for m in crate::chem_machines::CHEM_MACHINES {
            assert_eq!(m.usage(), m.base_usage, "{}", m.id);
        }
    }
}
