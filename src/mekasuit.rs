//! The MekaSuit (`ItemMekaSuitArmor`, `CommonPlayerTickHandler`) and its modules' worn
//! behaviour.
//!
//! Four energy armour pieces (helmet 400 J, bodyarmor 600 J, pants 500 J, boots 400 J, doubled
//! per energy unit) with netherite's armour. Worn and charged they take a share of each hit
//! (helmet and boots 15%, bodyarmor 40%, pants 30%) at 1 J per point of damage, for every damage
//! type armour stops plus Mekanism's `mekasuit_always_supported` ones (fall, wither, freezing...;
//! the warden's sonic boom at 75%). The boots also take falls at 1 J per half heart. Modules:
//!
//! - Helmet: electrolytic breathing (air from water or rain, filling a jetpack unit with
//!   hydrogen), inhalation purification (speeds bad effects away, stops magic damage), vision
//!   enhancement (night vision), solar recharging.
//! - Bodyarmor: jetpack unit (24,000 mB of hydrogen, modes and thrust multipliers), elytra unit
//!   (glides, 32,000 J a wear tick), charge distribution (evens energy across the suit and charges
//!   held items), gravitational modulation (creative flight while charged).
//! - Pants: locomotive boosting (energy only), gyroscopic stabilization, hydrostatic repulsor
//!   and motorized servo (attributes), the hydrostatic repulsor's swim boost (four units: twice
//!   the water acceleration for 500 J a tick in water), geothermal generator (charges in lava or
//!   fire and takes fire damage).
//! - Boots: hydraulic propulsion (step assist), magnetic attraction (pulls item drops), frost
//!   walker and soul surfer (enchantments).
//! - Any piece: radiation shielding (the hazmat piece's shielding).
//!
//! Head, chest, legs and feet mode keys (V, G, J, B) step or switch the modules that follow
//! them.
//!
//! - Helmet: nutritional injection (paste filled in the liquifier's container slot, 128,000 mB,
//!   feeds a hungry survival player at 50 mB and 20,000 J a point).
//! - Bodyarmor: gravitational modulation's speed boost with the boost key while flying (four
//!   times the flight's energy).
//!
//! Adapted: a hit the suit takes whole is cancelled before armour, so it is billed on its damage
//! before armour; vision enhancement is night vision.

use crate::modules::{self, Container, Kind};
use mod_api::{EquipmentSlot, HostSide, ItemStack, PayloadCodec, PayloadId, PlayerRef, ServerHost, ToServer};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

/// `ItemMekaSuitArmor.getAbsorption`.
pub fn absorption(kind: Kind) -> f32 {
    match kind {
        Kind::Helmet | Kind::Feet => 0.15,
        Kind::Chest => 0.4,
        Kind::Legs => 0.3,
        Kind::Tool => 0.0,
    }
}

/// `mekaSuit*EnergyUsageDamage`: joules per point of damage a piece absorbs.
pub fn damage_usage(kind: Kind) -> f32 {
    match kind {
        Kind::Helmet => &config::MEKASUIT_HELMET_ENERGY_USAGE_DAMAGE,
        Kind::Legs => &config::MEKASUIT_LEGGINGS_ENERGY_USAGE_DAMAGE,
        Kind::Feet => &config::MEKASUIT_BOOTS_ENERGY_USAGE_DAMAGE,
        _ => &config::MEKASUIT_CHESTPLATE_ENERGY_USAGE_DAMAGE,
    }
    .get() as f32
}
use crate::config::gear as config;
/// `solarRechargingRate`.
pub const SOLAR_RATE: f64 = 500.0;
/// `ModuleGravitationalModulatingUnit.BOOST_ENERGY_MULTIPLIER`.
pub const FLIGHT_BOOST_MULTIPLIER: i64 = 4;
/// `mekaSuitNutritionalMaxStorage`, the helmet's paste.
pub fn nutrition_capacity() -> u32 {
    config::MEKASUIT_NUTRITIONAL_MAX_STORAGE.fluid_amount()
}

/// `ModuleNutritionalInjectionUnit.tickServer`: the food points a player at `level` gets from
/// `paste` mB and `energy` J (50 mB and 20,000 J a point, up to full).
pub fn injected(level: i32, paste: u32, energy: i64) -> i32 {
    let missing = (crate::liquifier::MAX_FOOD - level).max(0);
    let by_paste = (paste / crate::liquifier::per_food()) as i32;
    let by_energy = (energy / config::MEKASUIT_ENERGY_USAGE_NUTRITIONAL_INJECTION.get().max(1)).min(i64::from(i32::MAX)) as i32;
    missing.min(by_paste).min(by_energy)
}
pub const GEOTHERMAL_RATE: f64 = 10.0;
pub const HEAT_REDUCTION: f32 = 0.8;
/// Hydrogen's `fuelEnergyDensity` (2 J/mB), twice over per unit of breath.
pub const BREATH_USAGE: i64 = 4;
/// `mekaSuitEnergyUsageHydrostaticRepulsion`: joules a tick the swim boost draws in water, and
/// what the pants must hold for it to work.
pub fn swim_usage() -> i64 {
    config::MEKASUIT_ENERGY_USAGE_HYDROSTATIC_REPULSION.get()
}
/// `ModuleHydrostaticRepulsorUnit.BOOST_STACKS`.
pub const SWIM_BOOST_UNITS: u8 = 4;
/// NeoForge's `SWIM_SPEED` (base 1) with the unit's +1 modifier: `LivingEntity.travelInWater`
/// multiplies the water acceleration (after water movement efficiency) by it.
pub const SWIM_SPEED: f32 = 2.0;

/// `ModuleHydrostaticRepulsorUnit.isSwimBoost`: four units or more, swim boost on.
pub fn swim_boost(c: &Container) -> bool {
    c.enabled("mekanism:hydrostatic_repulsor_unit").is_some_and(|m| m.amount >= SWIM_BOOST_UNITS && m.flag("swim_boost"))
}

/// `adjustAttributes`: the pants add the swim speed modifier while they hold a tick's joules.
pub fn swim_boosted(c: &Container, energy: i64) -> bool {
    swim_boost(c) && energy >= swim_usage()
}

/// The fluids `#minecraft:swimmable` holds (water), as the travel hook names them.
pub fn swimmable(fluid: &str) -> bool {
    matches!(fluid.strip_prefix("minecraft:").unwrap_or(fluid), "water" | "flowing_water")
}

/// The locomotive boosting unit's push forward this tick and its joules
/// (`ModuleLocomotiveBoostingUnit.tick`): a fifth in the air, a fifth again in water.
pub fn sprint_boost(boost: f64, on_ground: bool, in_water: bool) -> (f64, i64) {
    if boost <= 0.0 {
        return (0.0, 0);
    }
    let mut push = boost;
    if !on_ground {
        push /= 5.0;
    }
    if in_water {
        push /= 5.0;
    }
    (push, (config::MEKASUIT_ENERGY_USAGE_SPRINT_BOOST.get() as f64 * 10.0 * boost) as i64)
}

/// `Entity.moveRelative(speed, (0, 0, 1))`: forward along the yaw.
pub fn forward(yaw: f32, speed: f64) -> [f64; 3] {
    let r = f64::from(yaw).to_radians();
    [-r.sin() * speed, 0.0, r.cos() * speed]
}

/// The hydraulic propulsion unit's jump (`onLivingJump`): the extra upward speed with the boost
/// key held (its square root while sprint boosting), and its joules.
pub fn jump_boost(boost: f64, sprint_boosting: bool) -> (f64, i64) {
    if boost <= 0.0 {
        return (0.0, 0);
    }
    let usage = (config::MEKASUIT_BASE_JUMP_ENERGY_USAGE.get() as f64 * 10.0 * boost).ceil() as i64;
    (if sprint_boosting { boost.sqrt() } else { boost }, usage)
}

/// `KeySync.BOOST`: the client holds the boost key, or let go.
#[derive(PayloadCodec)]
pub struct Boost {
    down: bool,
}

/// The client jumped with the hydraulic boost: the server pays for it.
#[derive(PayloadCodec)]
pub struct Jumped {
    sprint: bool,
}

const BOOST_KEY: &str = "key_boost";
static BOOST: OnceLock<ToServer<Boost>> = OnceLock::new();
static JUMPED: OnceLock<ToServer<Jumped>> = OnceLock::new();
/// Server: the players holding the boost key.
static BOOSTING: Mutex<BTreeSet<u128>> = Mutex::new(BTreeSet::new());
/// Client: the boost key's last state sent, whether it is down, the local player's entity id,
/// the jump boost its boots can pay for now (as f32 bits, 0 for none), whether it is sprint
/// boosting, and a boosted jump not yet reported.
static SENT_BOOST: Mutex<Option<bool>> = Mutex::new(None);
static LOCAL_BOOST: AtomicBool = AtomicBool::new(false);
static LOCAL_ID: AtomicU32 = AtomicU32::new(u32::MAX);
static LOCAL_JUMP: AtomicU32 = AtomicU32::new(0);
static LOCAL_SPRINTING: AtomicBool = AtomicBool::new(false);
static LOCAL_JUMPED: AtomicBool = AtomicBool::new(false);
/// Client: the local player's pants give the swim boost now.
static LOCAL_SWIM: AtomicBool = AtomicBool::new(false);
/// Server: the players (entity ids) whose pants give the swim boost now.
static SWIM_BOOSTED: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

const SLOTS: [(EquipmentSlot, Kind); 4] = [(EquipmentSlot::Head, Kind::Helmet), (EquipmentSlot::Chest, Kind::Chest), (EquipmentSlot::Legs, Kind::Legs), (EquipmentSlot::Feet, Kind::Feet)];

/// `#mekanism:mekasuit_always_supported` and `#mekanism:is_preventable_magic` as shipped (a test
/// checks them against the tag files): the fallback when the game's loaded tags don't answer.
const ALWAYS_SUPPORTED: [&str; 13] = [
    "minecraft:on_fire",
    "minecraft:in_wall",
    "minecraft:cramming",
    "minecraft:cactus",
    "minecraft:fall",
    "minecraft:ender_pearl",
    "minecraft:fly_into_wall",
    "minecraft:generic",
    "minecraft:wither",
    "minecraft:dragon_breath",
    "minecraft:freeze",
    "minecraft:stalagmite",
    "minecraft:sonic_boom",
];
const PREVENTABLE_MAGIC: [&str; 2] = ["minecraft:magic", "minecraft:indirect_magic"];
/// Vanilla's `#minecraft:bypasses_armor`, `#minecraft:is_fire` and NeoForge's
/// `#c:is_technical` damage types.
const BYPASSES_ARMOR: [&str; 19] = [
    "minecraft:on_fire",
    "minecraft:in_wall",
    "minecraft:cramming",
    "minecraft:drown",
    "minecraft:fly_into_wall",
    "minecraft:generic",
    "minecraft:wither",
    "minecraft:dragon_breath",
    "minecraft:starve",
    "minecraft:fall",
    "minecraft:ender_pearl",
    "minecraft:freeze",
    "minecraft:stalagmite",
    "minecraft:magic",
    "minecraft:indirect_magic",
    "minecraft:out_of_world",
    "minecraft:generic_kill",
    "minecraft:sonic_boom",
    "minecraft:outside_border",
];
const IS_FIRE: [&str; 7] = ["minecraft:in_fire", "minecraft:campfire", "minecraft:on_fire", "minecraft:lava", "minecraft:hot_floor", "minecraft:fireball", "minecraft:unattributed_fireball"];
const TECHNICAL: [&str; 2] = ["minecraft:generic_kill", "minecraft:outside_border"];

/// The damage type tags the suit reads for a hit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DamageTags {
    pub always_supported: bool,
    pub preventable_magic: bool,
    pub bypasses_armor: bool,
    pub is_fire: bool,
    pub technical: bool,
    pub sonic_boom: bool,
}

/// `damage_type`'s tags, from the game's loaded damage type tags where it answers, else from the
/// lists above (vanilla's and Mekanism's own tag files).
pub fn classify(damage_type: &str, tags: Option<&dyn mod_api::Tags>) -> DamageTags {
    let check = |tag: &str, fallback: &[&str]| -> bool {
        tags.and_then(|t| {
            let id = mod_api::Identifier::parse(tag).ok()?;
            let key = t.key(&id)?;
            t.damage_type_in_tag(damage_type, key)
        })
        .unwrap_or_else(|| fallback.contains(&damage_type))
    };
    DamageTags {
        always_supported: check("mekanism:mekasuit_always_supported", &ALWAYS_SUPPORTED),
        preventable_magic: check("mekanism:is_preventable_magic", &PREVENTABLE_MAGIC),
        bypasses_armor: check("minecraft:bypasses_armor", &BYPASSES_ARMOR),
        is_fire: check("minecraft:is_fire", &IS_FIRE),
        // NeoForge's `c:is_technical`, which Horizon may not define: the list decides then.
        technical: TECHNICAL.contains(&damage_type) || tags.is_some() && check("c:is_technical", &TECHNICAL),
        sonic_boom: damage_type == "minecraft:sonic_boom",
    }
}

/// The share of a hit the suit's armour takes (`MekaSuitAbsorption` data map,
/// `mekaSuitUnspecifiedDamageRatio`), `None` when it takes none.
pub fn armor_ratio(t: &DamageTags) -> Option<f32> {
    if t.technical || (!t.always_supported && t.bypasses_armor) {
        return None;
    }
    Some(if t.sonic_boom { 0.75 } else { config::MEKASUIT_UNSPECIFIED_DAMAGE_RATIO.get() as f32 })
}

/// A worn piece, as the absorption sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Piece {
    pub kind: Option<Kind>,
    pub energy: i64,
    /// `(absorption, joules per point)` its enabled modules take of this hit.
    pub modules: Vec<(f32, f32)>,
}

/// `absorbDamage`: the share taken out of what is left, paid from `energy`.
fn absorb_one(energy: &mut i64, amount: f32, absorption: f32, current: f32, cost: f32) -> f32 {
    let absorption = absorption.min(1.0 - current);
    let to_absorb = amount * absorption;
    if to_absorb <= 0.0 {
        return 0.0;
    }
    let usage = (cost * to_absorb).ceil() as i64;
    if usage == 0 {
        return absorption;
    }
    let used = usage.min(*energy).max(0);
    *energy -= used;
    if used == usage {
        absorption
    } else if used > 0 {
        absorption * used as f32 / usage as f32
    } else {
        0.0
    }
}

/// `getDamageAbsorbed`: the share of `amount` the worn suit takes, and the joules each piece
/// pays. Modules first, then the armour by its share.
pub fn damage_absorbed(pieces: &[Piece; 4], amount: f32, armor: Option<f32>) -> (f32, [i64; 4]) {
    if amount <= 0.0 {
        return (0.0, [0; 4]);
    }
    let mut energy: [i64; 4] = std::array::from_fn(|i| pieces[i].energy);
    let mut ratio = 0.0f32;
    'modules: for (i, p) in pieces.iter().enumerate() {
        if p.kind.is_none() {
            continue;
        }
        for (a, cost) in &p.modules {
            ratio += absorb_one(&mut energy[i], amount, *a, ratio, *cost);
            if ratio >= 1.0 {
                break 'modules;
            }
        }
    }
    if ratio < 1.0
        && let Some(r) = armor.filter(|r| *r > 0.0)
    {
        for (i, p) in pieces.iter().enumerate() {
            let Some(kind) = p.kind else { continue };
            ratio += absorb_one(&mut energy[i], amount, absorption(kind) * r, ratio, damage_usage(kind));
            if ratio >= 1.0 {
                break;
            }
        }
    }
    let used = std::array::from_fn(|i| pieces[i].energy - energy[i]);
    (ratio.min(1.0), used)
}

/// The modules of a piece that take a hit of `damage_type` (`getDamageAbsorbInfo`): inhalation
/// purification takes preventable magic, the geothermal generator fire.
pub fn module_absorbs(c: &Container, t: &DamageTags) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    if c.enabled("mekanism:inhalation_purification_unit").is_some() && t.preventable_magic {
        out.push((config::MEKASUIT_MAGIC_DAMAGE_RATIO.get() as f32, config::MEKASUIT_ENERGY_USAGE_MAGIC_REDUCE.get() as f32));
    }
    if let Some(m) = c.enabled("mekanismgenerators:geothermal_generator_unit")
        && t.is_fire
    {
        out.push((HEAT_REDUCTION * f32::from(m.amount) / 8.0, 0.0));
    }
    out
}

/// The suit each server player wore this tick (by entity id), for the hits before the next.
/// A worn piece: its kind, energy and modules.
type Worn = (Option<Kind>, i64, Container);
static WORN: Mutex<BTreeMap<i32, [Worn; 4]>> = Mutex::new(BTreeMap::new());
/// Joules each piece owes for hits it took, by entity id.
static BILLS: Mutex<BTreeMap<i32, [i64; 4]>> = Mutex::new(BTreeMap::new());
/// The wearer's armour value and toughness this tick, by entity id.
static ARMOR: Mutex<BTreeMap<i32, [f32; 2]>> = Mutex::new(BTreeMap::new());
/// The last hit a suit took whole (`lastHurt`) and the ticks its `invulnerableTime` has left
/// before another as big counts, by entity id.
static STOPPED: Mutex<BTreeMap<i32, (f32, u8)>> = Mutex::new(BTreeMap::new());
/// `invulnerableTime` 20, of which a hit no bigger is ignored while more than 10 are left.
const COOLDOWN: u8 = 10;

/// `CombatRules.getDamageAfterAbsorb`: what armour `[value, toughness]` leaves of `damage`, with
/// Breach `breach` on the weapon (`modifyArmorEffectiveness`: 15% a level).
pub fn after_armor(damage: f32, armor: [f32; 2], breach: i32) -> f32 {
    let [value, toughness] = [armor[0].floor(), armor[1]];
    let effective = (value - damage / (2.0 + toughness / 4.0)).clamp(value * 0.2, 20.0) / 25.0;
    damage * (1.0 - (effective - 0.15 * breach as f32).clamp(0.0, 1.0))
}

/// `onEntityAttacked`, first half: a suit that takes a hit whole stops it here, without the
/// knock and the flash (`setShouldCauseSideEffects(false)`, which Horizon doesn't act on), paid
/// for what the armour would leave of it. Within half a second only what a hit has more than the
/// last counts (`LivingEntity.hurtServer`'s `lastHurt`), which a stopped hit doesn't tell the
/// game. The joules are billed on the wearer's next tick. Any other hit is left to
/// [`damage_pre`].
pub fn incoming_damage(level: &dyn mod_api::LevelRandomHost, event: &mut mod_api::LivingIncomingDamageEvent<'_>) -> mod_api::Flow {
    let tags = classify(event.source.damage_type, Some(level.tags()));
    if crate::gear::masked(event.entity) && tags.preventable_magic {
        return mod_api::Flow::Cancel;
    }
    let damage = event.container.new_damage();
    let last = STOPPED.lock().unwrap().get(&event.entity).filter(|(_, left)| *left > 0).map_or(0.0, |(d, _)| *d);
    if damage <= last {
        return mod_api::Flow::Cancel;
    }
    let breach = event.weapon.map_or(0, |w| w.enchantments().iter().find(|(id, _)| id.as_str() == "minecraft:breach").map_or(0, |(_, l)| *l as i32));
    let armor = if tags.bypasses_armor { [0.0; 2] } else { ARMOR.lock().unwrap().get(&event.entity).copied().unwrap_or_default() };
    if absorb(&tags, event.entity, after_armor(damage - last, armor, breach), true) < 1.0 {
        return mod_api::Flow::Continue;
    }
    let left = if last > 0.0 { STOPPED.lock().unwrap().get(&event.entity).map_or(COOLDOWN, |(_, l)| *l) } else { COOLDOWN };
    STOPPED.lock().unwrap().insert(event.entity, (damage, left));
    mod_api::Flow::Cancel
}

/// `onEntityAttacked`'s armour reduction: the suit takes its share of what the armour left of
/// the hit. Here the enchantments and effects have had theirs too; each takes a part of what
/// it is given, so the order doesn't change what is left, and what they took is put back for
/// the joules.
pub fn damage_pre(level: &dyn mod_api::LevelRandomHost, event: &mut mod_api::LivingDamagePreEvent<'_>) {
    use mod_api::Reduction::{Enchantments, InnateResistance, MobEffects};
    let c = &mut *event.container;
    let left = c.new_damage();
    let after_armor = left + [Enchantments, MobEffects, InnateResistance].map(|r| c.reduction(r).max(0.0)).iter().sum::<f32>();
    let ratio = absorb(&classify(event.source.damage_type, Some(level.tags())), event.entity, after_armor, false);
    if ratio > 0.0 {
        c.set_new_damage((left * (1.0 - ratio)).max(0.0));
    }
}

/// The share of `amount` the entity's worn suit takes, its joules billed; with `whole`, nothing
/// unless it takes it all.
fn absorb(tags: &DamageTags, entity: i32, amount: f32, whole: bool) -> f32 {
    if amount <= 0.0 {
        return 0.0;
    }
    let worn = WORN.lock().unwrap();
    let Some(suit) = worn.get(&entity) else { return 0.0 };
    let mut bills = BILLS.lock().unwrap();
    let owed = bills.entry(entity).or_insert([0; 4]);
    let pieces: [Piece; 4] = std::array::from_fn(|i| {
        let (kind, energy, c) = &suit[i];
        Piece { kind: *kind, energy: (energy - owed[i]).max(0), modules: module_absorbs(c, tags) }
    });
    let (ratio, used) = damage_absorbed(&pieces, amount, armor_ratio(tags));
    if whole && ratio < 1.0 {
        return 0.0;
    }
    for i in 0..4 {
        owed[i] += used[i];
    }
    ratio
}

fn energy(stack: &ItemStack) -> i64 {
    crate::energy_items::stored(stack).unwrap_or(0)
}

/// `CommonPlayerTickHandler.isGravitationalModulationOn`: `player` flies on their bodyarmor's
/// gravitational modulation, with the energy for it.
pub fn gravitational_modulation_on(host: &dyn mod_api::Host, player: mod_api::PlayerRef) -> bool {
    player.abilities(host).is_some_and(|a| a.flying)
        && player.is_creative(host) != Some(true)
        && player.is_spectator(host) != Some(true)
        && host.living(player.entity()).and_then(|l| l.equipment(host, EquipmentSlot::Chest)).is_some_and(|chest| {
            modules::kind_of(&chest) == Some(Kind::Chest)
                && Container::of(&chest).enabled("mekanism:gravitational_modulating_unit").is_some()
                && energy(&chest) >= config::MEKASUIT_ENERGY_USAGE_GRAVITATIONAL_MODULATION.get()
        })
}

/// `ChargeDistributionUnit.chargeSuit`: the joules spread evenly over the pieces, each up to its
/// capacity, the rest to those with room (`EmitUtils.sendToAcceptors`).
pub fn distribute(total: i64, caps: &[i64]) -> Vec<i64> {
    let mut out = vec![0i64; caps.len()];
    let mut left = total;
    let mut open: Vec<usize> = (0..caps.len()).collect();
    while left > 0 && !open.is_empty() {
        let share = (left / open.len() as i64).max(1);
        let mut next = Vec::new();
        for &i in &open {
            if left == 0 {
                break;
            }
            let give = share.min(caps[i] - out[i]).min(left);
            out[i] += give;
            left -= give;
            if out[i] < caps[i] {
                next.push(i);
            }
        }
        if next.len() == open.len() && share == 1 && left > 0 && next.is_empty() {
            break;
        }
        open = next;
    }
    out
}

/// The solar recharging unit's joules a tick (`ModuleSolarRechargingUnit`): 500 a unit at noon
/// under open sky, less as the sun sets or in rain.
pub fn solar(count: u8, sky: bool, day_time: i64, raining: bool) -> i64 {
    if !sky {
        return 0;
    }
    let mut factor = crate::power::sun_brightness(day_time);
    if raining {
        factor *= 0.2;
    }
    (SOLAR_RATE * factor * factor * f64::from(count)) as i64
}

/// NeoForge's `fluid_temperatures` data map (`data/neoforge/data_maps/fluid/`), in kelvin.
struct Temperatures;
impl mod_api::DataMap for Temperatures {
    type Entry = mod_api::FluidKey;
    type Value = f64;
    fn id(&self) -> &str {
        "neoforge:fluid_temperatures"
    }
    fn decode(&self, value: &mod_api::Tag) -> Option<f64> {
        kelvin(value)
    }
}

/// `FluidTemperature`: `{"temperature": 1300}`, or the number alone.
fn kelvin(value: &mod_api::Tag) -> Option<f64> {
    use mod_api::Tag;
    match value {
        Tag::Compound(c) => match c.get(&"temperature".into())? {
            Tag::Compound(_) => None,
            number => kelvin(number),
        },
        Tag::Int(v) => Some(f64::from(*v)),
        Tag::Long(v) => Some(*v as f64),
        Tag::Double(v) => Some(f64::from_bits(*v)),
        _ => None,
    }
}

/// `data_map_types`.
pub fn data_map_types(event: &mut mod_api::DataMapTypesEvent<'_>) {
    event.types.push(mod_api::DataMap::ty(&Temperatures));
}

/// How hot a fluid is without a data pack's word: lava and Mekanism's own fluids above ambient
/// (300 K).
const HOT_FLUIDS: [(&str, f64); 8] = [
    ("minecraft:lava", 1_300.0),
    ("mekanism:lithium", 454.0),
    ("mekanism:sodium", 371.0),
    ("mekanism:steam", 373.0),
    ("mekanism:sulfur_trioxide", 318.0),
    ("mekanism:superheated_sodium", 2_000.0),
    ("mekanism:uranium_hexafluoride", 337.0),
    ("mekanism:uranium_oxide", 3_138.0),
];

/// A fluid's id without `flowing_` (`FluidState.typeHolder`).
fn still(fluid: &str) -> String {
    fluid.replacen(":flowing_", ":", 1)
}

/// A still fluid's temperature: the data map's, else [`HOT_FLUIDS`]' or ambient.
fn temperature(mapped: Option<f64>, fluid: &str) -> f64 {
    mapped.or_else(|| HOT_FLUIDS.iter().find(|(hot, _)| *hot == fluid).map(|(_, kelvin)| *kelvin)).unwrap_or(300.0)
}

/// [`temperature`] of `fluid` with the world's data packs.
fn fluid_temperature(host: &dyn mod_api::Host, fluid: &str) -> f64 {
    let id = mod_api::DataMap::id(&Temperatures);
    let mapped = mod_api::data_map_value(host, "minecraft:fluid", fluid, id).ok().flatten();
    temperature(mapped.and_then(|v| mod_api::DataMap::decode(&Temperatures, &v)), fluid)
}

/// `MekanismUtils.getFluidsIn` with `FluidInDetails.getMaxHeight`: how deep each fluid stands in
/// the box's lowest `legs` blocks. `fluid` answers a block's fluid and how high it stands there.
pub fn fluids_in(bounds: [[f64; 3]; 2], legs: f64, fluid: &dyn Fn([i32; 3]) -> Option<(String, f64)>) -> BTreeMap<String, f64> {
    let min = bounds[0].map(|v| v + 0.001);
    let mut max = bounds[1].map(|v| v - 0.001);
    max[1] = max[1].min(min[1] + legs);
    let from = min.map(|v| v.floor() as i32);
    let to = max.map(|v| v.ceil() as i32);
    let mut deepest = BTreeMap::new();
    for x in from[0]..to[0] {
        for z in from[2]..to[2] {
            let mut column: BTreeMap<String, f64> = BTreeMap::new();
            for y in from[1]..to[1] {
                let Some((id, height)) = fluid([x, y, z]) else { continue };
                let top = f64::from(y) + height;
                if min[1] <= top {
                    *column.entry(id).or_default() += top.min(max[1]) - min[1].max(f64::from(y));
                }
            }
            for (id, height) in column {
                let most = deepest.entry(id).or_insert(height);
                *most = height.max(*most);
            }
        }
    }
    deepest
}

/// The geothermal generator's joules a tick (`ModuleGeothermalGeneratorUnit.tickServer`): by how
/// far above ambient the hottest fluid around the legs is, times the part of them it covers; at
/// least 200 degrees when burning.
pub fn geothermal(count: u8, fluids: &BTreeMap<String, f64>, kelvin: &dyn Fn(&str) -> f64, legs: f64, on_fire: bool) -> i64 {
    let mut degrees = if on_fire { 200.0 } else { 0.0_f64 };
    for (id, height) in fluids {
        // Barely in it doesn't count.
        if *height >= 0.25 {
            degrees = degrees.max((kelvin(id) - 300.0) * height / legs);
        }
    }
    (f64::from(count) * GEOTHERMAL_RATE * degrees) as i64
}

/// How deep each fluid stands around an entity's legs.
fn leg_fluids(host: &dyn mod_api::Host, entity: mod_api::EntityRef, legs: f64) -> BTreeMap<String, f64> {
    let (Some(level), Some(bounds)) = (host.level(host.dimension()), entity.bounding_box(host)) else { return BTreeMap::new() };
    let id_at = |pos: [i32; 3]| level.fluid_state(host, pos).filter(|f| !f.is_empty()).map(|f| (still(&f.fluid.id(host).to_string()), f.amount));
    fluids_in(bounds, legs, &|pos| {
        let (id, amount) = id_at(pos)?;
        // `FlowingFluid.getHeight`: full under more of the same fluid.
        let covered = id_at([pos[0], pos[1] + 1, pos[2]]).is_some_and(|(above, _)| above == id);
        Some((id, if covered { 1.0 } else { f64::from(amount) / 9.0 }))
    })
}

/// `speedUpEffectSafely`, nine times: the effect runs out nine ticks sooner.
/// `shouldSpeedUpEffect`: not one of `#mekanism:speed_up_blacklist`.
/// Adapted: the API can't shorten an effect, so it is taken away and given again; the hearts
/// that would go or come with that (absorption, health boost) are put back.
pub fn speed_up(host: &mut dyn ServerHost, living: mod_api::LivingRef, e: &mod_api::ActiveEffect) {
    if !crate::effect_tags::should_speed_up(&*host, &e.id.id(&*host)) {
        return;
    }
    let left = e.duration - 9;
    let hearts = (living.health(&*host), living.absorption(&*host));
    let _ = living.remove_effect(host, e.id);
    if left <= 0 {
        return;
    }
    let _ = living.add_effect(host, &mod_api::ActiveEffect::new(e.id, left, e.amplifier, e.ambient, e.visible, e.show_icon));
    if let Some(health) = hearts.0.filter(|h| *h > 0.0 && living.health(&*host) != Some(*h)) {
        let _ = living.set_health(host, health);
    }
    if let Some(absorption) = hearts.1.filter(|a| living.absorption(&*host) != Some(*a)) {
        let _ = living.set_absorption(host, absorption);
    }
}

/// `#mekanism:mekasuit_reduced_visibility`: the mobs the suit hides its wearer from.
const REDUCED_VISIBILITY: &str = "mekanism:mekasuit_reduced_visibility";

/// The suit's `MOB_VISIBILITY` component: each worn piece takes a tenth off how far those mobs
/// see its wearer from.
pub fn visibility(host: &dyn mod_api::Host, event: &mut mod_api::LivingVisibilityEvent) {
    let Some(kind) = event.looking.and_then(|e| e.kind(host)) else { return };
    let pieces = SLOTS.iter().filter(|(slot, kind)| event.entity.equipment(host, *slot).is_some_and(|s| modules::kind_of(&s) == Some(*kind))).count();
    if pieces > 0 && host.entity_type_in_tag(&kind.id(host).to_string(), REDUCED_VISIBILITY) {
        event.visibility *= hidden(pieces);
    }
}

/// How visible that many pieces leave the wearer.
fn hidden(pieces: usize) -> f64 {
    0.9_f64.powi(pieces as i32)
}

/// Server: what the worn suit's modules do each tick, then the snapshot the next hits read.
pub fn server_tick(host: &mut dyn ServerHost, player: PlayerRef) -> Option<()> {
    let living = host.living(player.entity())?;
    let entity = player.entity();
    let id = entity.id() as i32;
    let creative = player.is_creative(&*host).unwrap_or(false);
    let mut stacks: [Option<ItemStack>; 4] = std::array::from_fn(|i| living.equipment(&*host, SLOTS[i].0).filter(|s| modules::kind_of(s) == Some(SLOTS[i].1)));
    if stacks.iter().all(Option::is_none) {
        WORN.lock().unwrap().remove(&id);
        BILLS.lock().unwrap().remove(&id);
        SWIM_BOOSTED.lock().unwrap().remove(&entity.id());
        ARMOR.lock().unwrap().remove(&id);
        STOPPED.lock().unwrap().remove(&id);
        return None;
    }
    {
        let mut stopped = STOPPED.lock().unwrap();
        if let Some((_, left)) = stopped.get_mut(&id) {
            *left = left.saturating_sub(1);
        }
    }
    let armor = ["minecraft:armor", "minecraft:armor_toughness"].map(|a| living.attribute_value(&*host, a).unwrap_or(0.0) as f32);
    ARMOR.lock().unwrap().insert(id, armor);
    let original = stacks.clone();
    let mut energies: [i64; 4] = std::array::from_fn(|i| stacks[i].as_ref().map_or(0, energy));
    let caps: [i64; 4] = std::array::from_fn(|i| stacks[i].as_ref().and_then(modules::capacity_of).unwrap_or(0));
    let containers: [Container; 4] = std::array::from_fn(|i| stacks[i].as_ref().map(Container::of).unwrap_or_default());
    // Hits since the last tick.
    if let Some(owed) = BILLS.lock().unwrap().remove(&id) {
        for i in 0..4 {
            energies[i] = (energies[i] - owed[i]).max(0);
        }
    }
    let level = entity.level(&*host);
    let use_energy = |e: &mut i64, n: i64| -> bool {
        if creative {
            return true;
        }
        if *e >= n {
            *e -= n;
            true
        } else {
            false
        }
    };
    // Helmet.
    let helmet = &containers[0];
    if stacks[0].is_some() {
        if let Some(m) = helmet.enabled("mekanism:electrolytic_breathing_unit") {
            let water = entity.eye_fluid(&*host).flatten().is_some_and(|f| f.contains("water"));
            let rain = level.and_then(|l| l.is_raining_at(&*host, entity.position(&*host).map(|p| [p[0].floor() as i32, p[1].floor() as i32 + 1, p[2].floor() as i32])?)).unwrap_or(false);
            let rate = if water { 1i64 << m.amount } else if rain { (1i64 << m.amount) / 2 } else { 0 };
            if rate > 0 {
                let air = entity.air_supply(&*host).unwrap_or(0);
                let max = entity.max_air_supply(&*host).unwrap_or(300);
                let oxygen = (max - air).clamp(0, rate as i32);
                let affordable = if creative { rate } else { energies[0] / BREATH_USAGE };
                let oxygen = oxygen.min(affordable as i32);
                if oxygen > 0 && use_energy(&mut energies[0], i64::from(oxygen) * BREATH_USAGE) {
                    entity.set_air_supply(host, air + oxygen);
                }
                // Hydrogen into a jetpack unit.
                if let Some(chest) = stacks[1].as_mut()
                    && containers[1].get("mekanism:jetpack_unit").is_some()
                {
                    let have = crate::gear::hydrogen(chest);
                    let room = crate::gear::suit_hydrogen_capacity(chest).saturating_sub(have);
                    let fill = (2 * rate as u64).min(room);
                    if fill > 0 {
                        *chest = crate::gear::with_hydrogen(chest, have + fill);
                    }
                }
            }
        }
        if helmet.enabled("mekanism:vision_enhancement_unit").is_some() && use_energy(&mut energies[0], config::MEKASUIT_ENERGY_USAGE_VISION_ENHANCEMENT.get())
            && let Some(key) = host.effect_key("minecraft:night_vision") {
                let current = living.effects(&*host).unwrap_or_default().into_iter().find(|e| e.id == key).map_or(0, |e| e.duration);
                if current < 220 {
                    let _ = living.add_effect(host, &mod_api::ActiveEffect::new(key, 300, 0, true, false, false));
                }
            }
        if let Some(m) = helmet.enabled("mekanism:inhalation_purification_unit") {
            let wants = |cat: Option<mod_api::EffectCategory>| match cat {
                Some(mod_api::EffectCategory::Beneficial) => m.flag("purification.beneficial"),
                Some(mod_api::EffectCategory::Harmful) => m.flag("purification.harmful"),
                Some(mod_api::EffectCategory::Neutral) => m.flag("purification.neutral"),
                _ => false,
            };
            let effects = living.effects(&*host).unwrap_or_default();
            for e in effects {
                if e.duration <= 0 || !wants(e.id.category(&*host)) {
                    continue;
                }
                if !use_energy(&mut energies[0], config::MEKASUIT_ENERGY_USAGE_POTION_TICK.get()) {
                    break;
                }
                speed_up(host, living, &e);
            }
        }
        if let Some(m) = helmet.enabled("mekanismgenerators:solar_recharging_unit")
            && energies[0] < caps[0]
            && let Some(level) = level
            && let Some(p) = entity.eye_position(&*host)
        {
            let at = [p[0].floor() as i32, (p[1] + 0.2).floor() as i32, p[2].floor() as i32];
            let gain = solar(m.amount, level.can_see_sky(&*host, at) == Some(true), level.day_time(&*host).unwrap_or(6_000), level.is_raining(&*host) == Some(true));
            energies[0] = (energies[0] + gain).min(caps[0]);
        }
        // Nutritional injection: paste in the helmet feeds a hungry player (survival only).
        if helmet.enabled("mekanism:nutritional_injection_unit").is_some()
            && !creative
            && !player.is_spectator(&*host).unwrap_or(false)
            && let Some(food) = player.food(&*host)
            && let Some(stack) = stacks[0].as_mut()
        {
            let paste = crate::liquifier::paste_in(stack);
            let points = injected(food.level, paste, energies[0]);
            if points > 0 {
                let (level, saturation) = crate::liquifier::eat(food.level, food.saturation, points);
                let _ = player.set_food_level(host, level);
                let _ = player.set_saturation(host, saturation);
                energies[0] -= i64::from(points) * config::MEKASUIT_ENERGY_USAGE_NUTRITIONAL_INJECTION.get();
                *stack = crate::liquifier::with_paste(stack, paste - points as u32 * crate::liquifier::per_food());
            }
        }
    }
    // Pants: the geothermal generator.
    if let Some(m) = containers[2].enabled("mekanismgenerators:geothermal_generator_unit")
        && energies[2] < caps[2]
    {
        let legs = if entity.is_crouching(&*host) == Some(true) { 0.6 } else { 0.7 };
        let gain = geothermal(m.amount, &leg_fluids(&*host, entity, legs), &|fluid| fluid_temperature(&*host, fluid), legs, entity.is_on_fire(&*host).unwrap_or(false));
        energies[2] = (energies[2] + gain).min(caps[2]);
    }
    // Pants: locomotive boosting, paid while sprinting (the client pushes itself).
    if let Some(m) = containers[2].enabled("mekanism:locomotive_boosting_unit")
        && entity.is_sprinting(&*host).unwrap_or(false)
        && !living.is_gliding(&*host).unwrap_or(false)
    {
        let (_, usage) = sprint_boost(modules::SPRINT_BOOST[m.choice("sprint_boost")], true, false);
        use_energy(&mut energies[2], usage);
    }
    // Pants: the hydrostatic repulsor's swim boost draws its joules in water (`tickServer`:
    // `useAllEnergy` with no wearer: all 500 J or none, creative pays too), and works while a
    // tick's are left.
    if stacks[2].is_some() && swim_boost(&containers[2]) && energies[2] >= swim_usage() && entity.is_in_water(&*host).unwrap_or(false) {
        energies[2] -= swim_usage();
    }
    {
        let mut boosted = SWIM_BOOSTED.lock().unwrap();
        if stacks[2].is_some() && swim_boosted(&containers[2], energies[2]) {
            boosted.insert(entity.id());
        } else {
            boosted.remove(&entity.id());
        }
    }
    // Bodyarmor: gravitational modulation and charge distribution.
    if stacks[1].is_some() {
        let gravity_usage = config::MEKASUIT_ENERGY_USAGE_GRAVITATIONAL_MODULATION.get();
        let flight = containers[1].enabled("mekanism:gravitational_modulating_unit").is_some() && energies[1] >= gravity_usage;
        if !creative && !player.is_spectator(&*host).unwrap_or(false)
            && let Some(mut a) = player.abilities(&*host) {
                if flight && a.flying {
                    use_energy(&mut energies[1], gravity_usage);
                    let mut boosted = false;
                    // The boost key held: the speed boost costs four times the flight
                    // (`BOOST_ENERGY_MULTIPLIER`); the client pushes itself.
                    if let Some(m) = containers[1].enabled("mekanism:gravitational_modulating_unit")
                        && modules::SPRINT_BOOST[m.choice("speed_boost")] > 0.0
                        && BOOSTING.lock().unwrap().contains(&player.uuid())
                    {
                        let extra = (FLIGHT_BOOST_MULTIPLIER - 1) * gravity_usage;
                        boosted = energies[1] >= extra;
                        use_energy(&mut energies[1], extra);
                    }
                    crate::vibrations::gravity(host, player, boosted);
                }
                let allowed = flight && energies[1] >= gravity_usage;
                if a.may_fly != allowed {
                    a.may_fly = allowed;
                    if !allowed {
                        a.flying = false;
                    }
                    let _ = player.set_abilities(host, a);
                }
            }
        if let Some(m) = containers[1].enabled("mekanism:charge_distribution_unit") {
            if m.flag("charge_inventory") {
                charge_held(host, player, &mut energies[1]);
            }
            if m.flag("charge_suit") {
                let worn: Vec<usize> = (0..4).filter(|i| stacks[*i].is_some()).collect();
                if worn.len() > 1 {
                    let total: i64 = worn.iter().map(|i| energies[*i]).sum();
                    let shares = distribute(total, &worn.iter().map(|i| caps[*i]).collect::<Vec<_>>());
                    for (k, i) in worn.iter().enumerate() {
                        energies[*i] = shares[k];
                    }
                }
            }
        }
    }
    // Boots: magnetic attraction.
    if let Some(m) = containers[3].enabled("mekanism:magnetic_attraction_unit") {
        let range = modules::MAGNET_RANGE[m.choice("range")];
        if range > 0.0 {
            let usage = (config::MEKASUIT_ENERGY_USAGE_ITEM_ATTRACTION.get() as f64 * range).ceil() as i64;
            attract(host, player, 4.0 + range, usage, &mut energies[3], creative);
        }
    }
    // Write what changed.
    for i in 0..4 {
        let Some(stack) = stacks[i].as_ref() else { continue };
        let mut next = stack.clone();
        if energy(&next) != energies[i] {
            next = crate::energy_items::with_stored(&next, energies[i]);
        }
        if Some(&next) != original[i].as_ref() {
            let _ = living.set_equipment(host, SLOTS[i].0, Some(next.clone()));
            stacks[i] = Some(next);
        }
    }
    let snapshot: [Worn; 4] = std::array::from_fn(|i| (stacks[i].as_ref().map(|_| SLOTS[i].1), energies[i], containers[i].clone()));
    WORN.lock().unwrap().insert(id, snapshot);
    Some(())
}

/// `chargeInventory`: up to 10,000 J a tick into the held items, then the rest of the inventory.
fn charge_held(host: &mut dyn ServerHost, player: PlayerRef, energy: &mut i64) {
    let mut budget = (*energy).min(config::MEKASUIT_INVENTORY_CHARGE_RATE.get());
    if budget <= 0 {
        return;
    }
    let selected = player.selected_slot(&*host).unwrap_or(0) as u32;
    let mut slots = player.inventory_slots(&*host).unwrap_or_default();
    // Held first (main hand, off hand), then the rest; not the armour.
    slots.retain(|(s, _)| *s < 36 || *s == 40);
    slots.sort_by_key(|(s, _)| if *s == selected { 0 } else if *s == 40 { 1 } else { 2 + *s });
    for (slot, stack) in slots {
        if budget <= 0 {
            break;
        }
        if modules::kind_of(&stack).is_some_and(|k| k != Kind::Tool) {
            continue;
        }
        let (went, charged) = crate::energy_items::charge(&*host, &stack, budget);
        if went > 0 && player.set_inventory_slot(host, slot, Some(charged)).is_ok() {
            budget -= went;
            *energy -= went;
        }
    }
}

/// `ModuleMagneticAttractionUnit.tickServer`: pulls item drops within reach towards the player,
/// paying for each.
fn attract(host: &mut dyn ServerHost, player: PlayerRef, size: f64, usage: i64, energy: &mut i64, creative: bool) {
    let entity = player.entity();
    let (Some(level), Some(at)) = (entity.level(&*host), entity.position(&*host)) else { return };
    if !creative && *energy < usage {
        return;
    }
    let min = [at[0] - size, at[1] - size, at[2] - size];
    let max = [at[0] + size, at[1] + 1.8 + size, at[2] + size];
    let Some(found) = level.entities_in(&*host, min, max) else { return };
    let motion = entity.velocity(&*host).unwrap_or([0.0; 3]);
    for e in found {
        let Some(item) = host.item_entity(e) else { continue };
        if item.pickup_delay(&*host).unwrap_or(1) > 0 {
            continue;
        }
        let Some(p) = e.position(&*host) else { continue };
        let diff = [at[0] - p[0], at[1] - p[1], at[2] - p[2]];
        if diff.iter().map(|d| d * d).sum::<f64>() < 1e-6 {
            continue;
        }
        if !creative {
            if *energy < usage {
                break;
            }
            *energy -= usage;
        }
        let v: [f64; 3] = std::array::from_fn(|a| (diff[a].min(1.0) - motion[a]) * 0.2);
        let _ = e.set_velocity(host, v);
        crate::lightning::send(host, level, crate::lightning::Preset::MagneticAttraction(e.id()), [at[0], at[1] + 0.2, at[2]], p);
    }
}

/// The elytra unit: the bodyarmor glides while it is on and charged, paying each wear tick.
struct Bodyarmor;

fn hovering(c: &Container, stack: &ItemStack) -> bool {
    c.enabled("mekanism:jetpack_unit").is_some_and(|m| m.choice("jetpack_mode") == 1) && crate::gear::hydrogen(stack) > 0
}

#[mod_api::horizon_part]
impl mod_api::ItemPart for Bodyarmor {
    fn item_can_glide(&self, _: &dyn mod_api::Host, event: &mut mod_api::ItemCanGlideEvent<'_>) -> Option<bool> {
        let c = Container::of(event.stack);
        c.enabled("mekanism:elytra_unit")?;
        Some(energy(event.stack) >= config::MEKASUIT_ELYTRA_ENERGY_USAGE.get() && !hovering(&c, event.stack))
    }

    fn item_glide_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::ItemGlideTickEvent<'_>) -> mod_api::Flow {
        if Container::of(event.stack).enabled("mekanism:elytra_unit").is_none() {
            return mod_api::Flow::Continue;
        }
        if let Some(living) = event.entity {
            let held = energy(event.stack);
            let _ = living.set_equipment(host, EquipmentSlot::Chest, Some(crate::energy_items::with_stored(event.stack, held - config::MEKASUIT_ELYTRA_ENERGY_USAGE.get().min(held))));
        }
        mod_api::Flow::Cancel
    }
}

/// A mode key on a worn MekaSuit piece. True when one was worn there.
pub fn change_mode(host: &mut dyn ServerHost, player: PlayerRef, slot: EquipmentSlot, back: bool) -> bool {
    let Some(living) = host.living(player.entity()) else { return false };
    let Some(stack) = living.equipment(&*host, slot).filter(|s| modules::kind_of(s).is_some_and(|k| k != Kind::Tool)) else { return false };
    let mut c = Container::of(&stack);
    let msgs = modules::change_mode(&mut c, if back { -1 } else { 1 });
    if msgs.is_empty() {
        return true;
    }
    let _ = living.set_equipment(host, slot, Some(modules::rewrite(&stack, &c)));
    for json in msgs {
        crate::configurator::actionbar(host, player, &json);
    }
    true
}

/// `ItemMekaSuitArmor`'s laser dissipation and refraction per piece, with the laser dissipation
/// unit enabled.
pub fn laser_piece(kind: Kind) -> (f64, f64) {
    match kind {
        Kind::Helmet => (0.15, 0.2),
        Kind::Chest => (0.3, 0.4),
        Kind::Legs => (0.1875, 0.25),
        Kind::Feet => (0.1125, 0.15),
        Kind::Tool => (0.0, 0.0),
    }
}

/// What the worn armour dissipates and refracts of a laser beam (`TileEntityBasicLaser`).
pub fn laser_shares(host: &dyn mod_api::Host, living: mod_api::LivingRef) -> (f64, f64) {
    let mut out = (0.0, 0.0);
    for (slot, _) in SLOTS {
        let Some(stack) = living.equipment(host, slot) else { continue };
        let Some(kind) = modules::kind_of(&stack) else { continue };
        if Container::of(&stack).enabled("mekanism:laser_dissipation_unit").is_none() {
            continue;
        }
        let (d, r) = laser_piece(kind);
        out.0 += d;
        out.1 += r;
        if out.0 >= 1.0 {
            break;
        }
    }
    out
}

/// The radiation shielding a worn piece gives (`RadiationShieldingHandler` with the radiation
/// shielding unit: the hazmat piece's).
pub fn shielding(stack: &ItemStack) -> f64 {
    let Some(kind) = modules::kind_of(stack) else { return 0.0 };
    if Container::of(stack).enabled("mekanism:radiation_shielding_unit").is_none() {
        return 0.0;
    }
    let hazmat = match kind {
        Kind::Helmet => "mekanism:hazmat_mask",
        Kind::Chest => "mekanism:hazmat_gown",
        Kind::Legs => "mekanism:hazmat_pants",
        Kind::Feet => "mekanism:hazmat_boots",
        Kind::Tool => return 0.0,
    };
    crate::radiation::shielding(hazmat)
}

pub fn player_tick_post(host: HostSide<'_>, player: PlayerRef) {
    match host {
        HostSide::Server(host) => {
            server_tick(host, player);
        }
        HostSide::Client(host) => {
            client_tick(host, player);
        }
    }
}

/// Client: the boost key, the sprint boost's push, and what a jump may add.
fn client_tick(host: &mut dyn mod_api::ClientHost, player: PlayerRef) -> Option<()> {
    if host.local_player()? != player {
        return None;
    }
    let entity = player.entity();
    LOCAL_ID.store(entity.id(), Ordering::Relaxed);
    let down = host.is_down(crate::MOD_ID, BOOST_KEY);
    LOCAL_BOOST.store(down, Ordering::Relaxed);
    {
        let mut sent = SENT_BOOST.lock().unwrap();
        if *sent != Some(down) {
            if let Some(token) = BOOST.get() {
                let _ = token.send(host, &Boost { down });
            }
            *sent = Some(down);
        }
    }
    if LOCAL_JUMPED.swap(false, Ordering::Relaxed)
        && let Some(token) = JUMPED.get()
    {
        let _ = token.send(host, &Jumped { sprint: LOCAL_SPRINTING.load(Ordering::Relaxed) });
    }
    let living = host.living(entity)?;
    let legs = living.equipment(&*host, EquipmentSlot::Legs).filter(|s| modules::kind_of(s) == Some(Kind::Legs));
    LOCAL_SWIM.store(legs.as_ref().is_some_and(|l| swim_boosted(&Container::of(l), energy(l))), Ordering::Relaxed);
    let mut boosting = false;
    if let Some(legs) = legs
        && let Some(m) = Container::of(&legs).enabled("mekanism:locomotive_boosting_unit")
        && entity.is_sprinting(&*host).unwrap_or(false)
        && !host.local_is_fall_flying()
    {
        let in_water = entity.is_in_water(&*host).unwrap_or(false);
        let (push, usage) = sprint_boost(modules::SPRINT_BOOST[m.choice("sprint_boost")], host.local_is_on_ground(), in_water);
        if push > 0.0 && energy(&legs) >= usage {
            boosting = true;
            let yaw = host.local_rotation().unwrap_or([0.0, 0.0])[0];
            let v = entity.velocity(&*host)?;
            let f = forward(yaw, push);
            host.set_local_player_velocity([v[0] + f[0], v[1], v[2] + f[2]]);
        }
    }
    LOCAL_SPRINTING.store(boosting, Ordering::Relaxed);
    // Gravitational modulation's speed boost while flying with the boost key (`tickClient`:
    // `moveRelative(boost, (0, 0, 1))`).
    let chest = living.equipment(&*host, EquipmentSlot::Chest).filter(|s| modules::kind_of(s) == Some(Kind::Chest));
    if down
        && let Some(chest) = chest
        && let Some(m) = Container::of(&chest).enabled("mekanism:gravitational_modulating_unit")
        && player.abilities(&*host).is_some_and(|a| a.flying)
        && player.is_creative(&*host) != Some(true)
    {
        let boost = modules::SPRINT_BOOST[m.choice("speed_boost")];
        if boost > 0.0 && energy(&chest) >= FLIGHT_BOOST_MULTIPLIER * config::MEKASUIT_ENERGY_USAGE_GRAVITATIONAL_MODULATION.get() {
            let yaw = host.local_rotation().unwrap_or([0.0, 0.0])[0];
            let v = entity.velocity(&*host)?;
            let f = forward(yaw, boost);
            host.set_local_player_velocity([v[0] + f[0], v[1], v[2] + f[2]]);
        }
    }
    let boots = living.equipment(&*host, EquipmentSlot::Feet).filter(|s| modules::kind_of(s) == Some(Kind::Feet));
    let jump = boots
        .and_then(|b| {
            let m = Container::of(&b).enabled("mekanism:hydraulic_propulsion_unit")?.clone();
            let (up, usage) = jump_boost(modules::JUMP_BOOST[m.choice("jump_boost")], boosting);
            (up > 0.0 && energy(&b) >= usage).then_some(up as f32)
        })
        .unwrap_or(0.0);
    LOCAL_JUMP.store(jump.to_bits(), Ordering::Relaxed);
    Some(())
}

/// `onLivingJump` on the client: the local player's jump with the boost key held goes higher.
pub fn jump_velocity(context: &dyn mod_api::LoopContext, event: &mut mod_api::LivingJumpVelocityEvent<'_>) {
    if !matches!(context.side(), mod_api::LoopSide::Client) || event.entity != LOCAL_ID.load(Ordering::Relaxed) || !LOCAL_BOOST.load(Ordering::Relaxed) {
        return;
    }
    let up = f32::from_bits(LOCAL_JUMP.load(Ordering::Relaxed));
    if up > 0.0 {
        event.velocity[1] += f64::from(up);
        LOCAL_JUMPED.store(true, Ordering::Relaxed);
    }
}

/// The hydrostatic repulsor's swim boost (NeoForge's `SWIM_SPEED` +1): a player whose pants
/// give it accelerates twice as fast in water, on the side that moves it.
pub fn fluid_travel(context: &dyn mod_api::LoopContext, event: &mut mod_api::LivingFluidTravelEvent<'_>) {
    if !swimmable(event.fluid) {
        return;
    }
    let boosted = match context.side() {
        mod_api::LoopSide::Client => event.entity == LOCAL_ID.load(Ordering::Relaxed) && LOCAL_SWIM.load(Ordering::Relaxed),
        mod_api::LoopSide::Server => SWIM_BOOSTED.lock().unwrap().contains(&event.entity),
        _ => false,
    };
    if boosted {
        event.acceleration *= SWIM_SPEED;
    }
}

/// Server: the boosted jump's joules from the boots.
fn pay_jump(host: &mut dyn ServerHost, player: PlayerRef, sprint: bool) -> Option<()> {
    if !BOOSTING.lock().unwrap().contains(&player.uuid()) || player.is_creative(&*host).unwrap_or(false) {
        return None;
    }
    let living = host.living(player.entity())?;
    let boots = living.equipment(&*host, EquipmentSlot::Feet).filter(|s| modules::kind_of(s) == Some(Kind::Feet))?;
    let m = Container::of(&boots).enabled("mekanism:hydraulic_propulsion_unit")?.clone();
    let (_, usage) = jump_boost(modules::JUMP_BOOST[m.choice("jump_boost")], sprint);
    let held = energy(&boots);
    let _ = living.set_equipment(host, EquipmentSlot::Feet, Some(crate::energy_items::with_stored(&boots, held - usage.min(held))));
    Some(())
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let key = r.item_key(Kind::Chest.item_id());
    r.item_part(key, Bodyarmor);
    r.register_key_mapping(
        mod_api::KeyRegistration::new(BOOST_KEY, "key.keyboard.left.control")
            .label(&format!("key.mekanism.{BOOST_KEY}"))
            .category("key.category.mekanism.main")
            .context(mod_api::KeyConflictContext::InGame),
    );
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<Boost>(PayloadId("mekanism:boost".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let mut set = BOOSTING.lock().unwrap();
        if value.down {
            set.insert(player.uuid());
        } else {
            set.remove(&player.uuid());
        }
        Ok(())
    });
    let _ = BOOST.set(token);
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<Jumped>(PayloadId("mekanism:boosted_jump".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        pay_jump(host, player, value.sprint);
        Ok(())
    });
    let _ = JUMPED.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suit(energy: i64) -> [Piece; 4] {
        [Kind::Helmet, Kind::Chest, Kind::Legs, Kind::Feet].map(|k| Piece { kind: Some(k), energy, modules: vec![] })
    }

    #[test]
    fn the_helmet_feeds_what_paste_and_energy_cover() {
        // At 14 food: six points missing.
        assert_eq!(injected(14, 128_000, 10_000_000), 6);
        // 120 mB covers two points, 50,000 J two.
        assert_eq!(injected(14, 120, 10_000_000), 2);
        assert_eq!(injected(14, 128_000, 50_000), 2);
        assert_eq!(injected(20, 128_000, 10_000_000), 0);
        assert_eq!(injected(0, 0, 10_000_000), 0);
    }

    #[test]
    fn a_charged_suit_takes_the_whole_hit() {
        let (ratio, used) = damage_absorbed(&suit(1_000), 10.0, Some(1.0));
        assert!((ratio - 1.0).abs() < 1e-6, "{ratio}");
        // 15% + 40% + 30% + 15% of 10 at 1 J a point, rounded up.
        assert_eq!(used, [2, 4, 3, 2]);
    }

    #[test]
    fn empty_or_partial_suits_take_less() {
        let (ratio, _) = damage_absorbed(&suit(0), 10.0, Some(1.0));
        assert_eq!(ratio, 0.0);
        let mut pieces = suit(1_000);
        pieces[1].kind = None;
        let (ratio, _) = damage_absorbed(&pieces, 10.0, Some(1.0));
        assert!((ratio - 0.6).abs() < 1e-6);
        // Half the joules the bodyarmor needs: half its share.
        let mut pieces = suit(0);
        pieces[1].energy = 2;
        let (ratio, used) = damage_absorbed(&pieces, 10.0, Some(1.0));
        assert!((ratio - 0.2).abs() < 1e-6, "{ratio}");
        assert_eq!(used, [0, 2, 0, 0]);
    }

    #[test]
    fn damage_types_follow_mekanisms_tags() {
        let ratio = |ty: &str| armor_ratio(&classify(ty, None));
        assert_eq!(ratio("minecraft:mob_attack"), Some(1.0));
        assert_eq!(ratio("minecraft:fall"), Some(1.0), "always supported");
        assert_eq!(ratio("minecraft:sonic_boom"), Some(0.75));
        assert_eq!(ratio("minecraft:starve"), None, "bypasses armour");
        assert_eq!(ratio("minecraft:generic_kill"), None, "technical");
        // Inhalation purification stops magic at 1,000 J a point.
        let mut c = Container::default();
        c.install(Kind::Helmet, "mekanism:inhalation_purification_unit", 1);
        assert_eq!(module_absorbs(&c, &classify("minecraft:magic", None)), vec![(1.0, 1_000.0)]);
        let mut pieces = suit(0);
        pieces[0].energy = 10_000;
        pieces[0].modules = module_absorbs(&c, &classify("minecraft:magic", None));
        let (ratio, used) = damage_absorbed(&pieces, 4.0, armor_ratio(&classify("minecraft:magic", None)));
        assert!((ratio - 1.0).abs() < 1e-6);
        assert_eq!(used[0], 4_000);
        let mut l = Container::default();
        l.install(Kind::Legs, "mekanismgenerators:geothermal_generator_unit", 4);
        assert_eq!(module_absorbs(&l, &classify("minecraft:lava", None)), vec![(0.4, 0.0)]);
    }

    #[test]
    fn charge_spreads_evenly_within_capacity() {
        assert_eq!(distribute(900, &[1_000, 1_000, 1_000]), vec![300, 300, 300]);
        assert_eq!(distribute(900, &[100, 1_000, 1_000]), vec![100, 400, 400]);
        assert_eq!(distribute(5_000, &[100, 200]), vec![100, 200]);
        assert_eq!(distribute(0, &[100, 200]), vec![0, 0]);
    }

    #[test]
    fn generators_follow_sun_and_heat() {
        assert_eq!(solar(2, true, 6_000, false), 1_000);
        assert_eq!(solar(2, false, 6_000, false), 0);
        assert_eq!(solar(1, true, 18_000, false), 0);
        let deep = |id: &str, height: f64| BTreeMap::from([(id.to_owned(), height)]);
        let own = |fluid: &str| temperature(None, fluid);
        assert_eq!(geothermal(1, &deep("minecraft:lava", 0.7), &own, 0.7, false), 10_000);
        assert_eq!(geothermal(1, &deep("minecraft:lava", 0.35), &own, 0.7, true), 5_000, "half in");
        assert_eq!(geothermal(1, &deep("minecraft:lava", 0.2), &own, 0.7, false), 0, "barely in");
        assert_eq!(geothermal(1, &deep("mekanism:superheated_sodium", 0.7), &own, 0.7, false), 17_000);
        assert_eq!(geothermal(1, &deep("mekanism:steam", 0.7), &own, 0.7, true), 2_000, "the fire is hotter");
        assert_eq!(geothermal(2, &BTreeMap::new(), &own, 0.7, true), 4_000);
        assert_eq!(geothermal(8, &deep("minecraft:water", 0.7), &own, 0.7, false), 0);
        assert_eq!(geothermal(1, &deep("other:molten_iron", 0.7), &|f| temperature(Some(1_800.0), f), 0.7, false), 15_000, "a data pack's");
    }

    #[test]
    fn fluid_temperatures_decode_and_override_the_defaults() {
        use mod_api::Tag;
        let record = |t: Tag| Tag::Compound([("temperature".into(), t)].into_iter().collect());
        assert_eq!(kelvin(&record(Tag::Int(1_800))), Some(1_800.0));
        assert_eq!(kelvin(&Tag::Int(500)), Some(500.0));
        assert_eq!(kelvin(&Tag::Compound(mod_api::Compound::new())), None);
        assert_eq!(kelvin(&record(record(Tag::Int(1)))), None);
        assert_eq!(temperature(Some(400.0), "minecraft:lava"), 400.0);
        assert_eq!(temperature(None, "minecraft:lava"), 1_300.0);
        assert_eq!(temperature(None, "other:molten_iron"), 300.0);
    }

    #[test]
    fn fluids_are_measured_up_to_the_legs() {
        let bounds = [[0.2, 64.0, 0.2], [0.8, 65.8, 0.8]];
        let of = |height: f64| move |pos: [i32; 3]| (pos == [0, 64, 0]).then(|| ("minecraft:lava".to_owned(), height));
        let deep = |height: f64| fluids_in(bounds, 0.7, &of(height))["minecraft:lava"];
        assert!((deep(8.0 / 9.0) - 0.7).abs() < 1e-9);
        assert!((deep(3.0 / 9.0) - (3.0 / 9.0 - 0.001)).abs() < 1e-9);
        // Two columns of one fluid: the deeper one counts, not both.
        let wide = [[0.8, 64.0, 0.2], [1.4, 65.8, 0.8]];
        let both = fluids_in(wide, 0.7, &|pos| (pos[1] == 64).then(|| ("minecraft:lava".to_owned(), if pos[0] == 0 { 0.3 } else { 0.5 })));
        assert!((both["minecraft:lava"] - 0.499).abs() < 1e-9);
        assert_eq!(still("minecraft:flowing_lava"), "minecraft:lava");
    }

    #[test]
    fn a_full_suit_hides_about_a_third() {
        assert_eq!(hidden(0), 1.0);
        assert!((hidden(4) - 0.6561).abs() < 1e-9);
    }

    #[test]
    fn a_hit_is_billed_once() {
        // `CombatRules.getDamageAfterAbsorb` of netherite (20, 12): 10 damage leaves 2.8.
        assert!((after_armor(10.0, [20.0, 12.0], 0) - 2.8).abs() < 1e-4);
        assert!((after_armor(10.0, [20.0, 12.0], 4) - 8.8).abs() < 1e-4);
        assert_eq!(after_armor(10.0, [0.0, 0.0], 0), 10.0);
        let id = -4_242;
        let tags = classify("minecraft:mob_attack", None);
        // A lone charged chestplate can't stop a hit whole: nothing is taken before the armour.
        let worn = |e: i64| std::array::from_fn(|i| if i == 1 { (Some(Kind::Chest), e, Container::default()) } else { (None, 0, Container::default()) });
        WORN.lock().unwrap().insert(id, worn(1_000_000_000));
        assert_eq!(absorb(&tags, id, 10.0, true), 0.0);
        assert_eq!(BILLS.lock().unwrap().get(&id).copied(), Some([0; 4]));
        let ratio = absorb(&tags, id, 4.0, false);
        assert!((ratio - absorption(Kind::Chest)).abs() < 1e-6);
        let billed = BILLS.lock().unwrap().remove(&id).unwrap();
        assert_eq!(billed[1], (damage_usage(Kind::Chest) * 4.0 * ratio).ceil() as i64);
        WORN.lock().unwrap().remove(&id);
    }

    #[test]
    fn shielding_needs_the_unit() {
        // Without the registry the kinds aren't known, so only the hazmat table is checked here.
        assert_eq!(crate::radiation::shielding("mekanism:hazmat_gown"), 0.4);
    }

    #[test]
    fn a_full_dissipating_suit_stops_three_quarters_of_a_laser() {
        let total: (f64, f64) = [Kind::Helmet, Kind::Chest, Kind::Legs, Kind::Feet].iter().map(|k| laser_piece(*k)).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        assert!((total.0 - 0.75).abs() < 1e-9 && (total.1 - 1.0).abs() < 1e-9, "{total:?}");
    }

    #[test]
    fn boosts_follow_mekanisms_numbers() {
        assert_eq!(sprint_boost(0.1, true, false), (0.1, 100));
        let (air_water, _) = sprint_boost(0.5, false, true);
        assert!((air_water - 0.02).abs() < 1e-9);
        assert_eq!(sprint_boost(0.0, true, false), (0.0, 0));
        assert_eq!(jump_boost(1.0, false), (1.0, 10_000));
        assert_eq!(jump_boost(4.0, true).0, 2.0);
        let f = forward(0.0, 1.0);
        assert!((f[2] - 1.0).abs() < 1e-9 && f[0].abs() < 1e-9, "yaw 0 faces south (+z)");
        let f = forward(90.0, 1.0);
        assert!((f[0] + 1.0).abs() < 1e-9, "yaw 90 faces west (-x)");
    }

    #[test]
    fn the_damage_lists_match_the_tag_files() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/tags/damage_type");
        for (file, list) in [("mekasuit_always_supported.json", &ALWAYS_SUPPORTED[..]), ("is_preventable_magic.json", &PREVENTABLE_MAGIC[..])] {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            let values: Vec<&str> = text.split('"').filter(|s| s.starts_with("minecraft:")).collect();
            assert_eq!(values, list, "{file}");
        }
    }

    #[test]
    fn the_swim_boost_needs_four_units_the_setting_and_a_ticks_joules() {
        let mut c = Container::default();
        c.install(Kind::Legs, "mekanism:hydrostatic_repulsor_unit", 3);
        assert!(!swim_boost(&c), "three units only give water movement efficiency");
        c.install(Kind::Legs, "mekanism:hydrostatic_repulsor_unit", 1);
        assert!(swim_boost(&c), "swim_boost defaults on at four");
        assert!(swim_boosted(&c, swim_usage()));
        assert!(!swim_boosted(&c, swim_usage() - 1));
        assert!(swimmable("minecraft:water") && swimmable("minecraft:flowing_water"));
        assert!(!swimmable("minecraft:lava") && !swimmable("mekanism:heavy_water"));
    }
}
