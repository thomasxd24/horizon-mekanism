//! The module system of the MekaSuit and the Meka-Tool (`ModuleContainer`, `Module`,
//! `ModuleData`, `MekanismModules`, `GeneratorsModules`, the `supported_modules` data map,
//! `ModuleEnergyUnit`).
//!
//! A module item (`mekanism:module` with its `mekanism:module_type`) is installed into a
//! MekaSuit piece or the Meka-Tool at the modification station. What a stack has installed sits
//! in its `mekanism:module_container` component: each module with how many are installed,
//! whether it is enabled, whether the mode key changes it, and its settings. Energy units double
//! the item's capacity each; exclusive modules switch the others sharing a flag off when they
//! are installed or switched on (`ExclusiveFlag`).
//!
//! Assumed: Mekanism encodes the component with its own codecs (settings as a list of named
//! configs); here it is a compound of the same facts, so a stack carried over from a Java world
//! reads as having no modules (PORT.md).

use mod_api::{Compound, ItemKey, ItemStack, Registrar, Tag};
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub const CONTAINER: &str = "mekanism:module_container";
pub const MODULE_TYPE: &str = "mekanism:module_type";
pub const MODULE_ITEM: &str = "mekanism:module";

/// The items that hold modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Tool,
    Helmet,
    Chest,
    Legs,
    Feet,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Tool, Kind::Helmet, Kind::Chest, Kind::Legs, Kind::Feet];

    pub fn item_id(self) -> &'static str {
        match self {
            Kind::Tool => "mekanism:meka_tool",
            Kind::Helmet => "mekanism:mekasuit_helmet",
            Kind::Chest => "mekanism:mekasuit_bodyarmor",
            Kind::Legs => "mekanism:mekasuit_pants",
            Kind::Feet => "mekanism:mekasuit_boots",
        }
    }

    /// `GearConfig`: `mekaToolBaseEnergyCapacity`, `mekaSuitBase*EnergyCapacity`.
    pub fn base_capacity(self) -> i64 {
        use crate::config::gear;
        match self {
            Kind::Tool => &gear::MEKATOOL_BASE_ENERGY_CAPACITY,
            Kind::Helmet => &gear::MEKASUIT_BASE_HELMET_ENERGY_CAPACITY,
            Kind::Chest => &gear::MEKASUIT_BASE_CHESTPLATE_ENERGY_CAPACITY,
            Kind::Legs => &gear::MEKASUIT_BASE_LEGGINGS_ENERGY_CAPACITY,
            Kind::Feet => &gear::MEKASUIT_BASE_BOOTS_ENERGY_CAPACITY,
        }
        .get()
    }

    /// `GearConfig`'s charge rates: percent of the capacity a tick.
    pub fn charge_rate(self) -> f64 {
        use crate::config::gear;
        match self {
            Kind::Tool => &gear::MEKATOOL_BASE_CHARGE_RATE,
            Kind::Helmet => &gear::MEKASUIT_BASE_HELMET_CHARGE_RATE,
            Kind::Chest => &gear::MEKASUIT_BASE_CHESTPLATE_CHARGE_RATE,
            Kind::Legs => &gear::MEKASUIT_BASE_LEGGINGS_CHARGE_RATE,
            Kind::Feet => &gear::MEKASUIT_BASE_BOOTS_CHARGE_RATE,
        }
        .get()
    }

    fn bit(self) -> u8 {
        match self {
            Kind::Tool => TOOL,
            Kind::Helmet => HELMET,
            Kind::Chest => CHEST,
            Kind::Legs => LEGS,
            Kind::Feet => FEET,
        }
    }
}

const TOOL: u8 = 1;
const HELMET: u8 = 2;
const CHEST: u8 = 4;
const LEGS: u8 = 8;
const FEET: u8 = 16;
const ARMOR: u8 = HELMET | CHEST | LEGS | FEET;
const ALL: u8 = TOOL | ARMOR;

/// `ExclusiveFlag`.
pub mod excl {
    pub const INTERACT_ENTITY: u8 = 1;
    pub const INTERACT_BLOCK: u8 = 2;
    pub const OVERRIDE_DROPS: u8 = 4;
    pub const OVERRIDE_JUMP: u8 = 8;
    pub const INTERACT_ANY: u8 = INTERACT_ENTITY | INTERACT_BLOCK;
}

/// How many of an enum option's values the installed count opens (`createBounded`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    All,
    /// The installed count plus this many.
    Installed(u8),
}

/// One setting of a module (`ModuleConfig`), by the name Mekanism saves and translates
/// (`module.mekanism.<name>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cfg {
    Enum { name: &'static str, values: &'static [&'static str], default: usize, open: Open },
    /// A switch, present once at least `min` modules are installed.
    Bool { name: &'static str, default: bool, min: u8 },
    Color { name: &'static str, default: u32 },
}

impl Cfg {
    pub fn name(&self) -> &'static str {
        match self {
            Cfg::Enum { name, .. } | Cfg::Bool { name, .. } | Cfg::Color { name, .. } => name,
        }
    }

    /// Whether the setting exists with `installed` modules.
    pub fn present(&self, installed: u8) -> bool {
        !matches!(self, Cfg::Bool { min, .. } if installed < *min)
    }

    /// How many values an enum setting may take with `installed` modules.
    pub fn open(&self, installed: u8) -> usize {
        match self {
            Cfg::Enum { values, open: Open::All, .. } => values.len(),
            Cfg::Enum { values, open: Open::Installed(n), .. } => values.len().min(usize::from(installed) + usize::from(*n)),
            Cfg::Bool { .. } => 2,
            Cfg::Color { .. } => 1,
        }
    }

    fn default_value(&self) -> Value {
        match self {
            Cfg::Enum { values, default, .. } => Value::Text(values[*default].to_owned()),
            Cfg::Bool { default, .. } => Value::Flag(*default),
            Cfg::Color { default, .. } => Value::Int(*default as i32),
        }
    }
}

/// `ModuleData`: one module type.
#[derive(Debug)]
pub struct Def {
    pub id: &'static str,
    pub max: u8,
    fits: u8,
    pub rarity: &'static str,
    /// `noDisable`: always on.
    pub can_disable: bool,
    /// `disabledByDefault`.
    pub enabled_default: bool,
    pub exclusive: u8,
    /// `handlesModeChange`, and whether the mode key changes it when installed
    /// (`modeChangeDisabledByDefault`).
    pub mode_key: bool,
    pub mode_key_default: bool,
    pub configs: &'static [Cfg],
}

impl Def {
    pub fn fits(&self, kind: Kind) -> bool {
        self.fits & kind.bit() != 0
    }

    /// `rendersHUD`: it has a line on a HUD, which its own switch hides.
    pub fn renders_hud(&self) -> bool {
        RENDERS_HUD.contains(&self.id)
    }

    pub fn path(&self) -> &'static str {
        self.id.split_once(':').map_or(self.id, |(_, p)| p)
    }

    pub fn namespace(&self) -> &'static str {
        self.id.split_once(':').map_or("mekanism", |(n, _)| n)
    }
}

pub const EXCAVATION: &[&str] = &["off", "slow", "normal", "fast", "super_fast", "extreme"];
pub const DAMAGE: &[&str] = &["off", "low", "med", "high", "extreme", "max"];
pub const FIVE: &[&str] = &["off", "low", "med", "high", "ultra"];
pub const RADIUS: &[&str] = &["off", "low", "med", "high", "extreme"];
pub const JETPACK: &[&str] = &["normal", "hover", "vector", "disabled"];
pub const THRUST: &[&str] = &["half", "normal", "fast", "faster", "fastest"];

const fn def(id: &'static str, max: u8, fits: u8, rarity: &'static str) -> Def {
    Def { id, max, fits, rarity, can_disable: true, enabled_default: true, exclusive: 0, mode_key: false, mode_key_default: false, configs: &[] }
}

/// Every module, in Mekanism's registration order (`MekanismModules`, then `GeneratorsModules`).
pub static MODULES: [Def; 33] = [
    Def { can_disable: false, ..def("mekanism:energy_unit", 8, ALL, "uncommon") },
    Def { can_disable: false, configs: &[Cfg::Color { name: "color", default: 0xFFFF_FFFF }], ..def("mekanism:color_modulation_unit", 1, ARMOR, "uncommon") },
    def("mekanism:laser_dissipation_unit", 1, ARMOR, "uncommon"),
    def("mekanism:radiation_shielding_unit", 1, ARMOR, "uncommon"),
    Def {
        mode_key: true,
        mode_key_default: true,
        configs: &[Cfg::Enum { name: "efficiency", values: EXCAVATION, default: 2, open: Open::Installed(2) }],
        ..def("mekanism:excavation_escalation_unit", 4, TOOL, "uncommon")
    },
    Def { configs: &[Cfg::Enum { name: "bonus_attack_damage", values: DAMAGE, default: 2, open: Open::Installed(2) }], ..def("mekanism:attack_amplification_unit", 4, TOOL, "uncommon") },
    Def {
        exclusive: excl::INTERACT_BLOCK,
        configs: &[Cfg::Enum { name: "farming_radius", values: FIVE, default: 1, open: Open::Installed(1) }],
        ..def("mekanism:farming_unit", 4, TOOL, "uncommon")
    },
    Def { exclusive: excl::INTERACT_ENTITY | excl::INTERACT_BLOCK, ..def("mekanism:shearing_unit", 1, TOOL, "uncommon") },
    Def { exclusive: excl::OVERRIDE_DROPS, ..def("mekanism:silk_touch_unit", 1, TOOL, "rare") },
    Def { exclusive: excl::OVERRIDE_DROPS, ..def("mekanism:fortune_unit", 3, TOOL, "rare") },
    Def {
        mode_key: true,
        mode_key_default: true,
        configs: &[Cfg::Enum { name: "blast_radius", values: RADIUS, default: 1, open: Open::Installed(1) }],
        ..def("mekanism:blasting_unit", 4, TOOL, "rare")
    },
    Def {
        mode_key: true,
        mode_key_default: true,
        configs: &[Cfg::Bool { name: "extended_mode", default: false, min: 0 }, Cfg::Enum { name: "mining_range", values: RADIUS, default: 1, open: Open::Installed(1) }],
        ..def("mekanism:vein_mining_unit", 4, TOOL, "rare")
    },
    Def { exclusive: excl::INTERACT_ANY, configs: &[Cfg::Bool { name: "teleportation_requires_block", default: true, min: 0 }], ..def("mekanism:teleportation_unit", 1, TOOL, "epic") },
    Def { configs: &[Cfg::Bool { name: "breathing.held", default: true, min: 0 }], ..def("mekanism:electrolytic_breathing_unit", 4, HELMET, "uncommon") },
    Def {
        configs: &[
            Cfg::Bool { name: "purification.beneficial", default: false, min: 0 },
            Cfg::Bool { name: "purification.neutral", default: false, min: 0 },
            Cfg::Bool { name: "purification.harmful", default: true, min: 0 },
        ],
        ..def("mekanism:inhalation_purification_unit", 1, HELMET, "rare")
    },
    Def { mode_key: true, mode_key_default: true, enabled_default: false, ..def("mekanism:vision_enhancement_unit", 4, HELMET, "rare") },
    def("mekanism:nutritional_injection_unit", 1, HELMET, "rare"),
    def("mekanism:dosimeter_unit", 1, CHEST, "uncommon"),
    def("mekanism:geiger_unit", 1, CHEST, "uncommon"),
    Def {
        mode_key: true,
        mode_key_default: true,
        exclusive: excl::OVERRIDE_JUMP,
        configs: &[
            Cfg::Enum { name: "jetpack_mode", values: JETPACK, default: 0, open: Open::All },
            Cfg::Enum { name: "jetpack_mult", values: THRUST, default: 1, open: Open::Installed(1) },
            Cfg::Enum { name: "jetpack_mult.hover", values: THRUST, default: 1, open: Open::Installed(1) },
        ],
        ..def("mekanism:jetpack_unit", 4, CHEST, "rare")
    },
    Def {
        configs: &[Cfg::Bool { name: "charge_suit", default: true, min: 0 }, Cfg::Bool { name: "charge_inventory", default: false, min: 0 }],
        ..def("mekanism:charge_distribution_unit", 1, CHEST, "rare")
    },
    Def {
        mode_key: true,
        mode_key_default: true,
        exclusive: excl::OVERRIDE_JUMP,
        configs: &[Cfg::Enum { name: "speed_boost", values: FIVE, default: 1, open: Open::All }],
        ..def("mekanism:gravitational_modulating_unit", 1, CHEST, "epic")
    },
    Def { mode_key: true, mode_key_default: false, ..def("mekanism:elytra_unit", 1, CHEST, "epic") },
    Def {
        mode_key: true,
        mode_key_default: true,
        configs: &[Cfg::Enum { name: "sprint_boost", values: FIVE, default: 1, open: Open::Installed(1) }],
        ..def("mekanism:locomotive_boosting_unit", 4, LEGS, "rare")
    },
    def("mekanism:gyroscopic_stabilization_unit", 1, LEGS, "rare"),
    Def { configs: &[Cfg::Bool { name: "swim_boost", default: true, min: 4 }], ..def("mekanism:hydrostatic_repulsor_unit", 4, LEGS, "rare") },
    def("mekanism:motorized_servo_unit", 5, LEGS, "rare"),
    Def {
        configs: &[
            Cfg::Enum { name: "jump_boost", values: FIVE, default: 1, open: Open::Installed(1) },
            Cfg::Enum { name: "step_assist", values: FIVE, default: 1, open: Open::Installed(1) },
        ],
        ..def("mekanism:hydraulic_propulsion_unit", 4, FEET, "rare")
    },
    Def {
        mode_key: true,
        mode_key_default: true,
        configs: &[Cfg::Enum { name: "range", values: FIVE, default: 1, open: Open::Installed(1) }],
        ..def("mekanism:magnetic_attraction_unit", 4, FEET, "rare")
    },
    def("mekanism:frost_walker_unit", 2, FEET, "rare"),
    def("mekanism:soul_surfer_unit", 3, FEET, "rare"),
    def("mekanismgenerators:solar_recharging_unit", 8, HELMET, "rare"),
    def("mekanismgenerators:geothermal_generator_unit", 8, LEGS, "rare"),
];

pub fn def_of(id: &str) -> Option<&'static Def> {
    MODULES.iter().find(|d| d.id == id)
}

pub fn index_of(id: &str) -> Option<usize> {
    MODULES.iter().position(|d| d.id == id)
}

/// The modules `MekanismModules` marks `rendersHUD`.
const RENDERS_HUD: [&str; 10] = [
    "mekanism:excavation_escalation_unit",
    "mekanism:attack_amplification_unit",
    "mekanism:blasting_unit",
    "mekanism:vein_mining_unit",
    "mekanism:vision_enhancement_unit",
    "mekanism:nutritional_injection_unit",
    "mekanism:dosimeter_unit",
    "mekanism:geiger_unit",
    "mekanism:jetpack_unit",
    "mekanism:gravitational_modulating_unit",
];

/// A setting's value as saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Flag(bool),
    Int(i32),
}

/// One installed module (`Module`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub id: String,
    pub amount: u8,
    pub enabled: bool,
    pub mode_key: bool,
    /// `render_hud`: whether the helmet's or the tool's HUD speaks of it ([`RENDERS_HUD`]).
    pub hud: bool,
    pub config: BTreeMap<String, Value>,
}

impl Installed {
    fn new(d: &Def, amount: u8) -> Self {
        let config = d.configs.iter().filter(|c| c.present(amount)).map(|c| (c.name().to_owned(), c.default_value())).collect();
        Installed { id: d.id.to_owned(), amount, enabled: d.enabled_default || !d.can_disable, mode_key: d.mode_key && d.mode_key_default, hud: d.renders_hud(), config }
    }

    pub fn def(&self) -> Option<&'static Def> {
        def_of(&self.id)
    }

    /// The index of an enum setting's value, kept within what the installed count opens.
    pub fn choice(&self, name: &str) -> usize {
        let Some(cfg) = self.def().and_then(|d| d.configs.iter().find(|c| c.name() == name)) else { return 0 };
        let Cfg::Enum { values, default, .. } = cfg else { return 0 };
        let at = match self.config.get(name) {
            Some(Value::Text(t)) => values.iter().position(|v| v == t).unwrap_or(*default),
            Some(Value::Int(i)) => usize::try_from(*i).unwrap_or(*default),
            _ => *default,
        };
        at.min(cfg.open(self.amount).saturating_sub(1))
    }

    pub fn flag(&self, name: &str) -> bool {
        match self.config.get(name) {
            Some(Value::Flag(b)) => *b,
            Some(Value::Int(i)) => *i != 0,
            _ => false,
        }
    }

    pub fn int(&self, name: &str) -> Option<i32> {
        match self.config.get(name) {
            Some(Value::Int(i)) => Some(*i),
            _ => None,
        }
    }

    /// Settings refreshed for the installed count: new ones at their defaults, ones no longer
    /// present gone, enum values clamped.
    fn refresh(&mut self) {
        let Some(d) = self.def() else { return };
        let mut next = BTreeMap::new();
        for c in d.configs {
            if !c.present(self.amount) {
                continue;
            }
            let v = match c {
                Cfg::Enum { values, .. } => Value::Text(values[self.choice(c.name())].to_owned()),
                _ => self.config.get(c.name()).cloned().unwrap_or_else(|| c.default_value()),
            };
            next.insert(c.name().to_owned(), v);
        }
        self.config = next;
    }

    fn to_tag(&self) -> Tag {
        let mut c = Compound::new();
        c.insert("type".into(), Tag::String(self.id.as_str().into()));
        c.insert("amount".into(), Tag::Int(i32::from(self.amount)));
        // `ModuleConfigListCodec`: records in the module's own order, the switches first.
        let mut cfg = Vec::new();
        let mut push = |name: &str, value: Tag| {
            let mut record = Compound::new();
            record.insert("name".into(), Tag::String(format!("mekanism:{name}").as_str().into()));
            record.insert("value".into(), value);
            cfg.push(Tag::Compound(record));
        };
        let def = self.def();
        push("enabled", Tag::Byte(self.enabled as i8));
        if def.is_some_and(|d| d.mode_key) {
            push("handle_mode_change", Tag::Byte(self.mode_key as i8));
        }
        if def.is_some_and(Def::renders_hud) {
            push("render_hud", Tag::Byte(self.hud as i8));
        }
        for c in def.map_or(&[][..], |d| d.configs) {
            let Some(v) = self.config.get(c.name()) else { continue };
            let t = match v {
                Value::Text(s) => Tag::String(s.as_str().into()),
                Value::Flag(b) => Tag::Byte(*b as i8),
                Value::Int(i) => Tag::Int(*i),
            };
            push(c.name(), t);
        }
        c.insert("config".into(), Tag::List(cfg));
        Tag::Compound(c)
    }

    fn from_tag(tag: &Tag) -> Option<Self> {
        let Tag::Compound(c) = tag else { return None };
        let id = match c.get(&"type".into()) {
            Some(Tag::String(s)) => s.to_string_lossy().to_string(),
            _ => return None,
        };
        let d = def_of(&id)?;
        let int = |k: &str| match c.get(&k.into()) {
            Some(Tag::Int(v)) => Some(*v),
            Some(Tag::Byte(v)) => Some(i32::from(*v)),
            _ => None,
        };
        let amount = int("amount").unwrap_or(1).clamp(1, i32::from(d.max)) as u8;
        let mut config = BTreeMap::new();
        let mut put = |k: &str, v: &Tag| {
            let v = match v {
                Tag::String(s) => Value::Text(s.to_string_lossy().to_string()),
                Tag::Byte(b) => Value::Flag(*b != 0),
                Tag::Int(i) => Value::Int(*i),
                _ => return,
            };
            config.insert(k.to_owned(), v);
        };
        match c.get(&"config".into()) {
            // Mekanism's own: `{name, value}` records.
            Some(Tag::List(records)) => {
                for t in records {
                    let Tag::Compound(record) = t else { continue };
                    if let (Some(Tag::String(name)), Some(v)) = (record.get(&"name".into()), record.get(&"value".into())) {
                        let name = name.to_string_lossy();
                        put(name.strip_prefix("mekanism:").unwrap_or(&name), v);
                    }
                }
            }
            // Stacks saved by the port before it took Mekanism's layout.
            Some(Tag::Compound(cfg)) => cfg.iter().for_each(|(k, v)| put(&k.to_string_lossy(), v)),
            _ => {}
        }
        let mut switch = |k: &str| match config.remove(k) {
            Some(Value::Flag(b)) => Some(b),
            _ => int(k).map(|v| v != 0),
        };
        let [enabled, mode_key, hud] = ["enabled", "handle_mode_change", "render_hud"].map(&mut switch);
        let mut m = Installed {
            id,
            amount,
            enabled: !d.can_disable || enabled.unwrap_or(true),
            mode_key: d.mode_key && mode_key.unwrap_or(d.mode_key_default),
            hud: d.renders_hud() && hud.unwrap_or(true),
            config,
        };
        m.refresh();
        Some(m)
    }
}

/// What a stack has installed (`ModuleContainer`), in installation order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Container {
    pub modules: Vec<Installed>,
}

struct Raw;
impl mod_api::Component for Raw {
    type Value = Tag;
    fn id(&self) -> &str {
        CONTAINER
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

impl Container {
    pub fn from_tag(tag: &Tag) -> Self {
        let Tag::Compound(c) = tag else { return Container::default() };
        let Some(Tag::List(list)) = c.get(&"modules".into()) else { return Container::default() };
        let mut out = Container::default();
        for t in list {
            if let Some(m) = Installed::from_tag(t)
                && out.get(&m.id).is_none() {
                    out.modules.push(m);
                }
        }
        out
    }

    pub fn to_tag(&self) -> Tag {
        let mut c = Compound::new();
        c.insert("modules".into(), Tag::List(self.modules.iter().map(Installed::to_tag).collect()));
        let mut levels = Compound::new();
        for (id, level) in enchantments(self) {
            levels.insert(id.into(), Tag::Int(level as i32));
        }
        c.insert("enchantments".into(), Tag::Compound(levels));
        Tag::Compound(c)
    }

    pub fn of(stack: &ItemStack) -> Self {
        stack.get(&Raw).map(|t| Container::from_tag(&t)).unwrap_or_default()
    }

    /// The stack with this container (the component removed when empty).
    pub fn write(&self, stack: &ItemStack) -> ItemStack {
        let mut out = stack.clone();
        if self.modules.is_empty() {
            out.remove(&Raw);
        } else {
            let _ = out.set(&Raw, self.to_tag());
        }
        out
    }

    pub fn get(&self, id: &str) -> Option<&Installed> {
        self.modules.iter().find(|m| m.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Installed> {
        self.modules.iter_mut().find(|m| m.id == id)
    }

    pub fn count(&self, id: &str) -> u8 {
        self.get(id).map_or(0, |m| m.amount)
    }

    /// The module when installed and enabled (`getIfEnabled`).
    pub fn enabled(&self, id: &str) -> Option<&Installed> {
        self.get(id).filter(|m| m.enabled)
    }

    /// `canInstall`: the item supports it and there is room for one more.
    pub fn can_install(&self, kind: Kind, id: &str) -> bool {
        def_of(id).is_some_and(|d| d.fits(kind) && self.count(id) < d.max)
    }

    /// `addModule`: installs up to `n`; how many went in.
    pub fn install(&mut self, kind: Kind, id: &str, n: u8) -> u8 {
        let Some(d) = def_of(id).filter(|d| d.fits(kind)) else { return 0 };
        let added = match self.get_mut(id) {
            Some(m) => {
                let added = n.min(d.max - m.amount);
                m.amount += added;
                m.refresh();
                added
            }
            None => {
                let added = n.min(d.max);
                if added == 0 {
                    return 0;
                }
                self.modules.push(Installed::new(d, added));
                added
            }
        };
        if added > 0 && self.enabled(id).is_some() {
            self.disable_exclusives(id);
        }
        added
    }

    /// `removeModule`: takes out up to `n`; how many came out.
    pub fn remove(&mut self, id: &str, n: u8) -> u8 {
        let Some(at) = self.modules.iter().position(|m| m.id == id) else { return 0 };
        let m = &mut self.modules[at];
        let taken = n.min(m.amount);
        m.amount -= taken;
        if m.amount == 0 {
            self.modules.remove(at);
        } else {
            m.refresh();
        }
        taken
    }

    /// Switches the other enabled modules sharing an exclusive flag with `id` off
    /// (`disableOtherExclusives`).
    fn disable_exclusives(&mut self, id: &str) {
        let flags = def_of(id).map_or(0, |d| d.exclusive);
        if flags == 0 {
            return;
        }
        for m in &mut self.modules {
            if m.id != id && m.def().is_some_and(|d| d.can_disable && d.exclusive & flags != 0) {
                m.enabled = false;
            }
        }
    }

    /// `toggleEnabled`: switches a module on or off. False when it can't be switched.
    pub fn set_enabled(&mut self, id: &str, on: bool) -> bool {
        let Some(m) = self.get_mut(id) else { return false };
        if !m.def().is_some_and(|d| d.can_disable) {
            return false;
        }
        m.enabled = on;
        if on {
            self.disable_exclusives(id);
        }
        true
    }

    pub fn set_mode_key(&mut self, id: &str, on: bool) -> bool {
        let Some(m) = self.get_mut(id) else { return false };
        if !m.def().is_some_and(|d| d.mode_key) {
            return false;
        }
        m.mode_key = on;
        true
    }

    /// `render_hud`: whether a HUD speaks of the module.
    pub fn set_hud(&mut self, id: &str, on: bool) -> bool {
        let Some(m) = self.get_mut(id) else { return false };
        if !m.def().is_some_and(Def::renders_hud) {
            return false;
        }
        m.hud = on;
        true
    }

    /// Steps setting `name` of module `id` by `shift` within the values it may take, wrapping;
    /// a switch flips. False when there is no such setting.
    pub fn cycle(&mut self, id: &str, name: &str, shift: i32) -> bool {
        let Some(m) = self.get_mut(id) else { return false };
        let Some(cfg) = m.def().and_then(|d| d.configs.iter().find(|c| c.name() == name)).copied() else { return false };
        if !cfg.present(m.amount) {
            return false;
        }
        let v = match cfg {
            Cfg::Enum { values, .. } => {
                let open = cfg.open(m.amount).max(1) as i32;
                Value::Text(values[(m.choice(name) as i32 + shift).rem_euclid(open) as usize].to_owned())
            }
            Cfg::Bool { .. } => Value::Flag(!m.flag(name)),
            Cfg::Color { .. } => return false,
        };
        m.config.insert(name.to_owned(), v);
        true
    }

    /// A colour setting's ARGB value (its default when unset).
    pub fn color(&self, id: &str, name: &str) -> Option<u32> {
        let m = self.get(id)?;
        let Cfg::Color { default, .. } = *m.def()?.configs.iter().find(|c| c.name() == name)? else { return None };
        Some(m.int(name).map_or(default, |v| v as u32))
    }

    /// Sets setting `name` of module `id` to `value` (`PacketUpdateModuleSettings`): an enum's
    /// index, a switch's 0 or 1, a colour's ARGB. False when there is no such setting or value.
    pub fn set_value(&mut self, id: &str, name: &str, value: i32) -> bool {
        let Some(m) = self.get_mut(id) else { return false };
        let Some(cfg) = m.def().and_then(|d| d.configs.iter().find(|c| c.name() == name)).copied() else { return false };
        if !cfg.present(m.amount) {
            return false;
        }
        let v = match cfg {
            Cfg::Enum { values, .. } => match usize::try_from(value) {
                Ok(i) if i < cfg.open(m.amount) => Value::Text(values[i].to_owned()),
                _ => return false,
            },
            Cfg::Bool { .. } => match value {
                0 | 1 => Value::Flag(value == 1),
                _ => return false,
            },
            Cfg::Color { .. } => Value::Int(value),
        };
        m.config.insert(name.to_owned(), v);
        true
    }

    /// The setting's value as the index of its choice (a switch as 0 or 1), for the screen.
    pub fn setting(&self, id: &str, name: &str) -> Option<usize> {
        let m = self.get(id)?;
        let cfg = m.def()?.configs.iter().find(|c| c.name() == name)?;
        if !cfg.present(m.amount) {
            return None;
        }
        Some(match cfg {
            Cfg::Enum { .. } => m.choice(name),
            Cfg::Bool { .. } => usize::from(m.flag(name)),
            Cfg::Color { .. } => 0,
        })
    }
}

/// `ExcavationMode` efficiencies, `BlastRadius` radii, `ExcavationRange` ranges,
/// `FarmingRadius` diameters, `SprintBoost` boosts, `ThrustMultiplier` multipliers and
/// `MagneticAttractionUnit.Range` ranges, by index.
pub const EFFICIENCY: [f32; 6] = [0.0, 4.0, 16.0, 32.0, 64.0, 128.0];
pub const BLAST_RADIUS: [i32; 5] = [0, 1, 2, 3, 4];
pub const MINING_RANGE: [i32; 5] = [0, 2, 4, 6, 8];
pub const FARMING: [i32; 5] = [0, 1, 3, 5, 7];
pub const SPRINT_BOOST: [f64; 5] = [0.0, 0.05, 0.1, 0.25, 0.5];
pub const THRUST_MULT: [f64; 5] = [0.5, 1.0, 2.0, 3.0, 4.0];
pub const MAGNET_RANGE: [f64; 5] = [0.0, 1.0, 3.0, 5.0, 10.0];

/// How the screen shows choice `index` of setting `name`: a number, an area, or a translation
/// key (prefixed with `#`).
pub fn value_label(name: &str, index: usize) -> String {
    let i = index;
    let num = |v: f64| if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") };
    match name {
        "efficiency" => num(f64::from(EFFICIENCY[i.min(5)])),
        "bonus_attack_damage" => num(ATTACK_DAMAGE[i.min(5)]),
        "farming_radius" => num(f64::from(FARMING[i.min(4)])),
        "blast_radius" => {
            let d = 2 * BLAST_RADIUS[i.min(4)] + 1;
            format!("{d}x{d}")
        }
        "mining_range" => num(f64::from(MINING_RANGE[i.min(4)])),
        "jetpack_mode" => format!("#jetpack.mekanism.{}", JETPACK[i.min(3)]),
        "jetpack_mult" | "jetpack_mult.hover" => num(THRUST_MULT[i.min(4)]),
        "speed_boost" | "sprint_boost" => num(SPRINT_BOOST[i.min(4)]),
        "jump_boost" => num(JUMP_BOOST[i.min(4)]),
        "step_assist" => num(STEP_ASSIST[i.min(4)]),
        "range" => num(MAGNET_RANGE[i.min(4)]),
        _ => if i == 0 { "#boolean.mekanism.off".to_owned() } else { "#boolean.mekanism.on".to_owned() },
    }
}

/// The setting the mode key steps for a module, or `None` for those it switches on and off
/// (`changeMode` of each module).
fn mode_setting(id: &str) -> Option<&'static str> {
    match id {
        "mekanism:excavation_escalation_unit" => Some("efficiency"),
        "mekanism:blasting_unit" => Some("blast_radius"),
        "mekanism:vein_mining_unit" => Some("extended_mode"),
        "mekanism:jetpack_unit" => Some("jetpack_mode"),
        "mekanism:locomotive_boosting_unit" => Some("sprint_boost"),
        _ => None,
    }
}

/// The mode key on a module holder (`IModuleContainerItem.changeMode`): every module that
/// follows the key steps its mode (enabled ones) or is switched (vision enhancement, magnetic
/// attraction, gravitational modulation, elytra). The action bar messages, in order.
pub fn change_mode(c: &mut Container, shift: i32) -> Vec<String> {
    let mut out = Vec::new();
    let ids: Vec<(String, bool)> = c.modules.iter().filter(|m| m.mode_key).map(|m| (m.id.clone(), m.enabled)).collect();
    for (id, enabled) in ids {
        match mode_setting(&id) {
            Some(name) if enabled => {
                if name == "extended_mode" && (shift % 2 == 0 || !crate::config::gear::MEKATOOL_EXTENDED_MINING.get()) {
                    continue;
                }
                let before = c.setting(&id, name);
                c.cycle(&id, name, shift);
                let after = c.setting(&id, name);
                if after != before {
                    let label = after.map(|i| value_label(name, i)).unwrap_or_default();
                    out.push(mode_change_json(name, &label));
                }
            }
            Some(_) => {}
            None => {
                if c.set_enabled(&id, !enabled) {
                    let d = def_of(&id).unwrap_or(&MODULES[0]);
                    let state = if enabled { "#module.mekanism.disabled_lower" } else { "#module.mekanism.enabled_lower" };
                    out.push(mode_change_json_key(&format!("module.{}.{}", d.namespace(), d.path()), state));
                }
            }
        }
    }
    out
}

/// `module.mekanism.mode_change` for setting `name`: "<setting> bumped to: <value>" (a value
/// starting with `#` is a translation key).
pub fn mode_change_json(name: &str, label: &str) -> String {
    mode_change_json_key(&format!("module.mekanism.{name}"), label)
}

fn mode_change_json_key(what: &str, label: &str) -> String {
    let value = match label.strip_prefix('#') {
        Some(key) => format!("{{\"translate\":\"{key}\",\"color\":\"aqua\"}}"),
        None => format!("{{\"text\":\"{label}\",\"color\":\"aqua\"}}"),
    };
    format!("{{\"translate\":\"module.mekanism.mode_change\",\"color\":\"gray\",\"with\":[{{\"translate\":\"{what}\",\"color\":\"dark_purple\"}},{value}]}}")
}

/// `ModuleEnergyUnit.getEnergyCapacity`: the base doubled for each energy unit.
pub fn capacity(kind: Kind, c: &Container) -> i64 {
    let units = u32::from(c.count("mekanism:energy_unit"));
    kind.base_capacity().saturating_mul(1i64 << units.min(40))
}

static KEYS: OnceLock<Vec<(ItemKey, Kind)>> = OnceLock::new();
static MODULE_KEY: OnceLock<ItemKey> = OnceLock::new();

/// Every module holder with every module it takes at its most, charged full
/// (`GiveGearCommand.createPrototypes`).
pub fn full_gear() -> Vec<ItemStack> {
    let Some(keys) = KEYS.get() else { return Vec::new() };
    let mut out = Vec::new();
    for kind in Kind::ALL {
        let Some((key, _)) = keys.iter().find(|(_, k)| *k == kind) else { continue };
        let Some(stack) = ItemStack::new(*key, 1) else { continue };
        let mut c = Container::of(&stack);
        for d in MODULES.iter().filter(|d| d.fits(kind)) {
            if c.can_install(kind, d.id) {
                c.install(kind, d.id, d.max);
            }
        }
        let charged = crate::energy_items::with_stored(&rewrite(&stack, &c), capacity(kind, &c));
        out.push(rewrite(&charged, &c));
    }
    out
}

/// Which module holder a stack is, if any.
pub fn kind_of(stack: &ItemStack) -> Option<Kind> {
    KEYS.get()?.iter().find(|(k, _)| *k == stack.item()).map(|(_, kind)| *kind)
}

/// The energy a module holder holds when full, if the stack is one.
pub fn capacity_of(stack: &ItemStack) -> Option<i64> {
    kind_of(stack).map(|k| capacity(k, &Container::of(stack)))
}

/// The module type a module item carries.
pub fn module_type(stack: &ItemStack) -> Option<String> {
    if MODULE_KEY.get() != Some(&stack.item()) {
        return None;
    }
    struct Type;
    impl mod_api::Component for Type {
        type Value = String;
        fn id(&self) -> &str {
            MODULE_TYPE
        }
        fn decode(&self, value: &Tag) -> Option<String> {
            match value {
                Tag::String(s) => Some(s.to_string_lossy().to_string()),
                _ => None,
            }
        }
        fn encode(&self, value: String) -> Tag {
            Tag::String(value.as_str().into())
        }
    }
    stack.get(&Type).filter(|id| def_of(id).is_some())
}

/// `count` module items of type `id`, as their recipes make them.
pub fn module_stack(id: &str, count: u32) -> Option<ItemStack> {
    let d = def_of(id)?;
    let mut stack = ItemStack::new(*MODULE_KEY.get()?, count)?;
    let mut patch = Compound::new();
    patch.insert(MODULE_TYPE.into(), Tag::String(id.into()));
    patch.insert("minecraft:rarity".into(), Tag::String(d.rarity.into()));
    stack.apply_components(&patch).ok()?;
    Some(stack)
}

/// The stack after a module change: the settings written, the energy kept within the new
/// capacity (`ModuleEnergyUnit.onRemoved`) and the attribute modifiers the modules give.
pub fn rewrite(stack: &ItemStack, c: &Container) -> ItemStack {
    let Some(kind) = kind_of(stack) else { return c.write(stack) };
    let mut out = c.write(stack);
    if let Some(stored) = crate::energy_items::stored(&out) {
        let cap = capacity(kind, c);
        if stored > cap {
            out = crate::energy_items::with_stored(&out, cap);
        }
    }
    let energy = crate::energy_items::stored(&out).unwrap_or(0);
    let mut patch = Compound::new();
    patch.insert("minecraft:attribute_modifiers".into(), Tag::List(attribute_modifiers(kind, c, energy)));
    let _ = out.apply_components(&patch);
    out
}

/// `MekanismArmorMaterials.mekaSuit` with `MekanismStartupConfig`'s defaults (netherite's):
/// armour per piece, toughness 3 and knockback resistance 0.1.
pub fn armor(kind: Kind) -> Option<(f64, &'static str, &'static str)> {
    match kind {
        Kind::Helmet => Some((3.0, "minecraft:armor.helmet", "head")),
        Kind::Chest => Some((8.0, "minecraft:armor.chestplate", "chest")),
        Kind::Legs => Some((6.0, "minecraft:armor.leggings", "legs")),
        Kind::Feet => Some((3.0, "minecraft:armor.boots", "feet")),
        Kind::Tool => None,
    }
}

/// `AttackDamage`'s damage by index.
pub const ATTACK_DAMAGE: [f64; 6] = [0.0, 4.0, 8.0, 16.0, 24.0, 32.0];

/// The bonus attack amplification adds, and the joules a hit costs, with `energy` held
/// (`ItemMekaTool.adjustAttributes`, `hurtEnemy`).
pub fn attack_bonus(c: &Container, energy: i64) -> (f64, i64) {
    let Some(m) = c.enabled("mekanism:attack_amplification_unit") else { return (0.0, 0) };
    let unit = ATTACK_DAMAGE[m.choice("bonus_attack_damage")];
    if unit <= 0.0 {
        return (0.0, 0);
    }
    // `mekaToolEnergyUsageWeapon`: joules per 4 damage of attack amplification.
    let cost = (crate::config::gear::MEKATOOL_ENERGY_USAGE_WEAPON.get() as f64 * (unit / 4.0)) as i64;
    if energy < cost {
        (unit * energy.max(0) as f64 / cost.max(1) as f64, cost)
    } else {
        (unit, cost)
    }
}

/// `HydraulicPropulsionUnit.StepAssist` and `JumpBoost` by index.
pub const STEP_ASSIST: [f64; 5] = [0.0, 0.5, 1.0, 1.5, 2.0];
pub const JUMP_BOOST: [f64; 5] = [0.0, 0.5, 1.0, 3.0, 5.0];

/// The attribute modifiers of a module holder with these modules: the MekaSuit's armour and
/// what its modules add (`adjustAttributes` of the gyroscopic stabilization, hydrostatic
/// repulsor, motorized servo, soul surfer and hydraulic propulsion units), or the Meka-Tool's
/// attack with `energy` held.
pub fn attribute_modifiers(kind: Kind, c: &Container, energy: i64) -> Vec<Tag> {
    let m = crate::gear::modifier;
    let mut out = Vec::new();
    if kind == Kind::Tool {
        let (bonus, _) = attack_bonus(c, energy);
        let base = crate::config::gear::MEKATOOL_BASE_DAMAGE.get() as f64;
        out.push(m("attack_damage", "minecraft:base_attack_damage", base + bonus, "mainhand"));
        out.push(m("attack_speed", "minecraft:base_attack_speed", crate::config::gear::MEKATOOL_ATTACK_SPEED.get(), "mainhand"));
        return out;
    }
    let Some((armor, id, slot)) = armor(kind) else { return out };
    out.push(m("armor", id, armor, slot));
    out.push(m("armor_toughness", id, 3.0, slot));
    out.push(m("knockback_resistance", id, 0.1, slot));
    let n = |module: &str| c.enabled(module).map_or(0.0, |m| f64::from(m.amount));
    match kind {
        Kind::Legs => {
            if c.enabled("mekanism:gyroscopic_stabilization_unit").is_some() {
                out.push(m("submerged_mining_speed", "mekanism:submerged_mining_speed", 1.0, "legs"));
            }
            let water = n("mekanism:hydrostatic_repulsor_unit");
            if water > 0.0 {
                out.push(m("water_movement_efficiency", "mekanism:water_movement", (water / 3.0).min(1.0), "legs"));
            }
            let servo = n("mekanism:motorized_servo_unit");
            if servo > 0.0 {
                out.push(m("sneaking_speed", "mekanism:motorized_servo", (0.15 * servo).min(1.0), "legs"));
            }
        }
        Kind::Feet => {
            let surf = n("mekanism:soul_surfer_unit");
            if surf > 0.0 {
                out.push(m("movement_efficiency", "mekanism:movement_efficiency", (surf / 3.0).min(1.0), "feet"));
            }
            let step = step_assist(c);
            if step > 0.0 {
                out.push(m("step_height", "mekanism:step_assist", step, "feet"));
            }
        }
        _ => {}
    }
    out
}

/// `ModuleHydraulicPropulsionUnit.getStepHeight` of boots, 0 without the unit. While sneaking
/// `mekasuit::server_tick` takes it off again.
pub fn step_assist(c: &Container) -> f64 {
    c.enabled("mekanism:hydraulic_propulsion_unit").map_or(0.0, |p| STEP_ASSIST[p.choice("step_assist")])
}

/// The enchantment levels modules give (`EnchantmentAwareModule`): silk touch and fortune on the
/// Meka-Tool, frost walker and soul speed on the boots, at the installed count.
pub fn enchantments(c: &Container) -> Vec<(&'static str, u32)> {
    let mut out = Vec::new();
    for (module, ench) in [
        ("mekanism:silk_touch_unit", "minecraft:silk_touch"),
        ("mekanism:fortune_unit", "minecraft:fortune"),
        ("mekanism:frost_walker_unit", "minecraft:frost_walker"),
        ("mekanism:soul_surfer_unit", "minecraft:soul_speed"),
    ] {
        if let Some(m) = c.enabled(module) {
            out.push((ench, u32::from(m.amount)));
        }
    }
    out
}

/// What gameplay sees enchanted on a module holder (`getAllEnchantments`).
pub fn get_enchantment_level(event: &mut mod_api::GetEnchantmentLevelEvent<'_>) {
    if kind_of(event.stack).is_none() {
        return;
    }
    let c = Container::of(event.stack);
    for (ench, level) in enchantments(&c) {
        let Ok(id) = mod_api::Identifier::parse(ench) else { continue };
        if event.target.is_none_or(|t| *t == id) {
            event.enchantments.upgrade(id, level);
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let keys: Vec<(ItemKey, Kind)> = Kind::ALL.iter().map(|k| (r.item_key(k.item_id()), *k)).collect();
    for (key, _) in &keys {
        r.item_part(*key, crate::energy_items::Bar);
    }
    let _ = KEYS.set(keys);
    let _ = MODULE_KEY.set(r.item_key(MODULE_ITEM));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_matches_mekanisms_supported_modules_and_recipes() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut made = std::collections::BTreeSet::new();
        for ns in ["mekanism", "mekanismgenerators"] {
            for e in std::fs::read_dir(root.join(format!("data/{ns}/recipe"))).unwrap() {
                let text = std::fs::read_to_string(e.unwrap().path()).unwrap_or_default();
                if let Some(at) = text.find("\"mekanism:module_type\": \"") {
                    let rest = &text[at + 25..];
                    made.insert(rest[..rest.find('"').unwrap()].to_owned());
                }
            }
        }
        let ours: std::collections::BTreeSet<String> = MODULES.iter().map(|d| d.id.to_owned()).collect();
        assert_eq!(made, ours, "every module has a recipe and every recipe a module");
        // Max stacks and slots as `MekanismModules` registers them.
        assert_eq!(def_of("mekanism:energy_unit").unwrap().max, 8);
        assert!(def_of("mekanism:energy_unit").unwrap().fits(Kind::Tool) && def_of("mekanism:energy_unit").unwrap().fits(Kind::Feet));
        assert!(def_of("mekanism:jetpack_unit").unwrap().fits(Kind::Chest) && !def_of("mekanism:jetpack_unit").unwrap().fits(Kind::Legs));
        assert!(def_of("mekanismgenerators:geothermal_generator_unit").unwrap().fits(Kind::Legs));
        assert_eq!(def_of("mekanism:motorized_servo_unit").unwrap().max, 5);
    }

    #[test]
    fn installing_counts_up_to_the_max_and_only_where_it_fits() {
        let mut c = Container::default();
        assert_eq!(c.install(Kind::Tool, "mekanism:jetpack_unit", 1), 0);
        assert!(!c.can_install(Kind::Tool, "mekanism:jetpack_unit"));
        assert_eq!(c.install(Kind::Tool, "mekanism:energy_unit", 5), 5);
        assert_eq!(c.install(Kind::Tool, "mekanism:energy_unit", 5), 3);
        assert!(!c.can_install(Kind::Tool, "mekanism:energy_unit"));
        assert_eq!(capacity(Kind::Tool, &c), 2_500 * 256);
        assert_eq!(c.remove("mekanism:energy_unit", 2), 2);
        assert_eq!(capacity(Kind::Tool, &c), 2_500 * 64);
        assert_eq!(c.remove("mekanism:energy_unit", 9), 6);
        assert!(c.modules.is_empty());
    }

    #[test]
    fn exclusive_modules_switch_each_other_off() {
        let mut c = Container::default();
        c.install(Kind::Tool, "mekanism:silk_touch_unit", 1);
        c.install(Kind::Tool, "mekanism:fortune_unit", 1);
        assert!(c.enabled("mekanism:fortune_unit").is_some());
        assert!(c.enabled("mekanism:silk_touch_unit").is_none(), "fortune turned silk touch off");
        assert!(c.set_enabled("mekanism:silk_touch_unit", true));
        assert!(c.enabled("mekanism:fortune_unit").is_none());
        // Energy units can't be switched off.
        c.install(Kind::Tool, "mekanism:energy_unit", 1);
        assert!(!c.set_enabled("mekanism:energy_unit", false));
        // Vision enhancement starts off.
        assert_eq!(c.install(Kind::Tool, "mekanism:vision_enhancement_unit", 1), 0, "not on the tool");
        let mut h = Container::default();
        h.install(Kind::Helmet, "mekanism:vision_enhancement_unit", 1);
        assert!(h.enabled("mekanism:vision_enhancement_unit").is_none());
    }

    #[test]
    fn settings_open_with_the_installed_count() {
        let mut c = Container::default();
        c.install(Kind::Tool, "mekanism:excavation_escalation_unit", 1);
        let m = c.get("mekanism:excavation_escalation_unit").unwrap();
        assert_eq!(m.choice("efficiency"), 2, "normal");
        // One unit opens off, slow, normal: stepping up wraps to off.
        assert!(c.cycle("mekanism:excavation_escalation_unit", "efficiency", 1));
        assert_eq!(c.setting("mekanism:excavation_escalation_unit", "efficiency"), Some(0));
        c.install(Kind::Tool, "mekanism:excavation_escalation_unit", 3);
        for _ in 0..5 {
            c.cycle("mekanism:excavation_escalation_unit", "efficiency", 1);
        }
        assert_eq!(c.setting("mekanism:excavation_escalation_unit", "efficiency"), Some(5), "extreme");
        // Taking units out clamps the choice.
        c.remove("mekanism:excavation_escalation_unit", 3);
        assert_eq!(c.setting("mekanism:excavation_escalation_unit", "efficiency"), Some(2));
        // The swim boost switch exists with four repulsors only.
        let mut l = Container::default();
        l.install(Kind::Legs, "mekanism:hydrostatic_repulsor_unit", 3);
        assert_eq!(l.setting("mekanism:hydrostatic_repulsor_unit", "swim_boost"), None);
        l.install(Kind::Legs, "mekanism:hydrostatic_repulsor_unit", 1);
        assert_eq!(l.setting("mekanism:hydrostatic_repulsor_unit", "swim_boost"), Some(1));
    }

    #[test]
    fn the_container_round_trips_through_nbt() {
        let mut c = Container::default();
        c.install(Kind::Chest, "mekanism:jetpack_unit", 2);
        c.cycle("mekanism:jetpack_unit", "jetpack_mode", 1);
        c.install(Kind::Chest, "mekanism:elytra_unit", 1);
        c.set_mode_key("mekanism:jetpack_unit", false);
        let back = Container::from_tag(&c.to_tag());
        assert_eq!(back, c);
        assert_eq!(back.get("mekanism:jetpack_unit").unwrap().choice("jetpack_mode"), 1);
        assert!(!back.get("mekanism:elytra_unit").unwrap().mode_key, "the elytra's mode key starts off");
        assert_eq!(Container::from_tag(&Tag::Int(3)), Container::default());
    }

    #[test]
    fn stacks_of_mekanism_and_of_the_older_port_are_read() {
        let text = |s: &str| Tag::String(s.into());
        let compound = |pairs: Vec<(&str, Tag)>| pairs.into_iter().map(|(k, v)| (k.into(), v)).collect::<Compound>();
        let record = |name: &str, v: Tag| Tag::Compound(compound(vec![("name", text(name)), ("value", v)]));
        // `ModuleContainer.CODEC`'s layout.
        let java = Tag::Compound(compound(vec![
            ("modules", Tag::List(vec![Tag::Compound(compound(vec![
                ("type", text("mekanism:jetpack_unit")),
                ("amount", Tag::Int(2)),
                ("config", Tag::List(vec![
                    record("mekanism:enabled", Tag::Byte(0)),
                    record("mekanism:handle_mode_change", Tag::Byte(0)),
                    record("mekanism:render_hud", Tag::Byte(0)),
                    record("mekanism:jetpack_mode", text("vector")),
                    record("mekanism:jetpack_mult", text("fast")),
                    record("mekanism:jetpack_mult.hover", text("normal")),
                ])),
            ]))])),
            ("enchantments", Tag::Compound(Compound::new())),
        ]));
        let c = Container::from_tag(&java);
        let m = c.get("mekanism:jetpack_unit").unwrap();
        assert_eq!((m.amount, m.enabled, m.mode_key, m.hud), (2, false, false, false));
        assert_eq!((m.choice("jetpack_mode"), m.choice("jetpack_mult")), (2, 2));
        assert_eq!(c.to_tag(), java, "and written back the same");
        let old = Tag::Compound(compound(vec![("modules", Tag::List(vec![Tag::Compound(compound(vec![
            ("type", text("mekanism:jetpack_unit")),
            ("amount", Tag::Int(2)),
            ("enabled", Tag::Byte(0)),
            ("handle_mode_change", Tag::Byte(0)),
            ("config", Tag::Compound(compound(vec![("jetpack_mode", text("vector")), ("jetpack_mult", text("fast"))]))),
        ]))]))]));
        let o = Container::from_tag(&old);
        let m = o.get("mekanism:jetpack_unit").unwrap();
        assert_eq!((m.enabled, m.mode_key, m.hud, m.choice("jetpack_mode"), m.choice("jetpack_mult")), (false, false, true, 2, 2));
        // Boots with frost walkers name the enchantment they give.
        let mut boots = Container::default();
        boots.install(Kind::Feet, "mekanism:frost_walker_unit", 2);
        let Tag::Compound(t) = boots.to_tag() else { panic!() };
        assert_eq!(t.get(&"enchantments".into()), Some(&Tag::Compound(compound(vec![("minecraft:frost_walker", Tag::Int(2))]))));
    }

    #[test]
    fn the_mode_key_steps_modes_and_switches_toggles() {
        let mut c = Container::default();
        c.install(Kind::Chest, "mekanism:jetpack_unit", 1);
        c.install(Kind::Chest, "mekanism:elytra_unit", 1);
        let msgs = change_mode(&mut c, 1);
        assert_eq!(msgs.len(), 1, "the elytra doesn't follow the key by default");
        assert!(msgs[0].contains("jetpack.mekanism.hover"));
        c.set_mode_key("mekanism:elytra_unit", true);
        let msgs = change_mode(&mut c, -1);
        assert_eq!(msgs.len(), 2);
        assert_eq!(c.get("mekanism:jetpack_unit").unwrap().choice("jetpack_mode"), 0);
        assert!(c.enabled("mekanism:elytra_unit").is_none(), "switched off");
        let mut h = Container::default();
        h.install(Kind::Helmet, "mekanism:vision_enhancement_unit", 1);
        change_mode(&mut h, 1);
        assert!(h.enabled("mekanism:vision_enhancement_unit").is_some(), "vision switched on while off");
        let mut t = Container::default();
        t.install(Kind::Tool, "mekanism:vein_mining_unit", 1);
        assert!(change_mode(&mut t, 2).is_empty(), "an even step leaves extended mode");
        assert_eq!(change_mode(&mut t, 1).len(), 1);
        assert!(t.get("mekanism:vein_mining_unit").unwrap().flag("extended_mode"));
    }

    #[test]
    fn attack_amplification_needs_energy() {
        let mut c = Container::default();
        assert_eq!(attack_bonus(&c, 1_000), (0.0, 0));
        c.install(Kind::Tool, "mekanism:attack_amplification_unit", 1);
        // Med: 8 damage for 4 J.
        assert_eq!(attack_bonus(&c, 1_000), (8.0, 4));
        assert_eq!(attack_bonus(&c, 2), (4.0, 4));
        let mods = attribute_modifiers(Kind::Tool, &c, 1_000);
        let Tag::Compound(first) = &mods[0] else { panic!() };
        assert_eq!(first.get(&"amount".into()), Some(&Tag::Double(12.0f64.to_bits())));
    }

    #[test]
    fn suit_modules_add_their_attributes() {
        let mut c = Container::default();
        c.install(Kind::Legs, "mekanism:motorized_servo_unit", 5);
        c.install(Kind::Legs, "mekanism:hydrostatic_repulsor_unit", 2);
        let ids: Vec<String> = attribute_modifiers(Kind::Legs, &c, 0)
            .iter()
            .filter_map(|t| match t {
                Tag::Compound(c) => match c.get(&"type".into()) {
                    Some(Tag::String(s)) => Some(s.to_string_lossy().to_string()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["minecraft:armor", "minecraft:armor_toughness", "minecraft:knockback_resistance", "minecraft:water_movement_efficiency", "minecraft:sneaking_speed"]);
        let mut f = Container::default();
        f.install(Kind::Feet, "mekanism:hydraulic_propulsion_unit", 1);
        assert_eq!(attribute_modifiers(Kind::Feet, &f, 0).len(), 4, "armour three and step assist");
        assert_eq!(enchantments(&f), vec![]);
        f.install(Kind::Feet, "mekanism:frost_walker_unit", 2);
        assert_eq!(enchantments(&f), vec![("minecraft:frost_walker", 2)]);
    }
}
