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
use mod_api::{
    AttachmentCodec, AttachmentError, AttachmentType, Compound, EquipmentSlot, Holder, HostSide, ItemStack, PayloadCodec, PayloadId, PlayerRef, ServerHost, Tag, ToServer,
};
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
/// Vanilla's `#minecraft:bypasses_shield` beside `#minecraft:bypasses_armor`.
const BYPASSES_SHIELD: [&str; 11] = [
    "minecraft:cactus",
    "minecraft:campfire",
    "minecraft:dry_out",
    "minecraft:falling_anvil",
    "minecraft:falling_stalactite",
    "minecraft:hot_floor",
    "minecraft:sulfur_cube_hot",
    "minecraft:in_fire",
    "minecraft:lava",
    "minecraft:lightning_bolt",
    "minecraft:sweet_berry_bush",
];

/// The damage type tags the suit reads for a hit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DamageTags {
    pub always_supported: bool,
    pub preventable_magic: bool,
    pub bypasses_armor: bool,
    pub is_fire: bool,
    /// `#minecraft:damages_helmet`: a quarter less with something on the head.
    pub damages_helmet: bool,
    pub technical: bool,
    pub sonic_boom: bool,
    pub bypasses_shield: bool,
    /// The ratio the data packs' `mekanism:mekasuit_absorption` gives this damage type.
    pub mapped: Option<f32>,
    /// Whether the data packs' map was read: Mekanism's own values stand in while it wasn't.
    pub map_read: bool,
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
    let map = ABSORPTIONS.lock().unwrap();
    DamageTags {
        always_supported: check("mekanism:mekasuit_always_supported", &ALWAYS_SUPPORTED),
        preventable_magic: check("mekanism:is_preventable_magic", &PREVENTABLE_MAGIC),
        bypasses_armor: check("minecraft:bypasses_armor", &BYPASSES_ARMOR),
        is_fire: check("minecraft:is_fire", &IS_FIRE),
        damages_helmet: check("minecraft:damages_helmet", &["minecraft:falling_anvil", "minecraft:falling_block", "minecraft:falling_stalactite"]),
        // NeoForge's `c:is_technical`, which Horizon may not define: the list decides then.
        technical: TECHNICAL.contains(&damage_type) || tags.is_some() && check("c:is_technical", &TECHNICAL),
        sonic_boom: damage_type == "minecraft:sonic_boom",
        bypasses_shield: check("minecraft:bypasses_shield", &BYPASSES_SHIELD) || check("minecraft:bypasses_armor", &BYPASSES_ARMOR),
        mapped: map.get(damage_type).copied(),
        map_read: !map.is_empty(),
    }
}

/// The data map `mekanism:mekasuit_absorption` (`MekaSuitAbsorption`): the share of a damage
/// type the suit's armour takes.
const ABSORPTION_MAP: &str = "mekanism:mekasuit_absorption";
const DAMAGE_TYPES: &str = "minecraft:damage_type";
/// The map as the data packs last left it: the damage hooks have no host to ask.
static ABSORPTIONS: Mutex<BTreeMap<String, f32>> = Mutex::new(BTreeMap::new());

/// `MekaSuitAbsorption.CODEC`: `{"absorption": 0.75}` or the number alone, 0 to 1.
fn mapped_absorption(value: &mod_api::Tag) -> Option<f32> {
    use mod_api::Tag;
    let ratio = match value {
        Tag::Compound(c) => match c.get(&"absorption".into())? {
            Tag::Compound(_) => return None,
            number => return mapped_absorption(number),
        },
        Tag::Int(v) => *v as f32,
        Tag::Long(v) => *v as f32,
        Tag::Double(v) => f64::from_bits(*v) as f32,
        _ => return None,
    };
    (0.0..=1.0).contains(&ratio).then_some(ratio)
}

/// `data_maps_updated`: reads the suit's absorption map again.
pub fn data_maps_updated(host: HostSide<'_>, event: &mod_api::DataMapsUpdatedEvent<'_>) {
    if event.registry != DAMAGE_TYPES {
        return;
    }
    let host: &dyn mod_api::Host = match &host {
        HostSide::Server(h) => &**h,
        HostSide::Client(h) => &**h,
    };
    // A client has no maps to read, and in its own world must not empty the server's.
    let Ok(entries) = mod_api::data_map_entries(host, DAMAGE_TYPES, ABSORPTION_MAP) else { return };
    *ABSORPTIONS.lock().unwrap() = entries.into_iter().filter_map(|(id, v)| Some((id, mapped_absorption(&v)?))).collect();
}

/// The share of a hit the suit's armour takes (`MekaSuitAbsorption` data map,
/// `mekaSuitUnspecifiedDamageRatio`), `None` when it takes none.
pub fn armor_ratio(t: &DamageTags) -> Option<f32> {
    if t.technical || (!t.always_supported && t.bypasses_armor) {
        return None;
    }
    // Mekanism's own file (`data_maps/damage_type/mekasuit_absorption.json`), before it is read.
    Some(t.mapped.unwrap_or(match t {
        DamageTags { map_read: true, .. } => config::MEKASUIT_UNSPECIFIED_DAMAGE_RATIO.get() as f32,
        DamageTags { sonic_boom: true, .. } => 0.75,
        DamageTags { always_supported: true, .. } => 1.0,
        _ => config::MEKASUIT_UNSPECIFIED_DAMAGE_RATIO.get() as f32,
    }))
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
/// The wearers holding up a shield this tick, by entity id.
static BLOCKING: Mutex<BTreeSet<i32>> = Mutex::new(BTreeSet::new());
/// The piercing arrow that last hit one of them, by its entity id: no shield stops it
/// (`LivingEntity.applyItemBlocking`).
static PIERCING: Mutex<Option<u32>> = Mutex::new(None);
/// The mobs wearing a piece, by entity id: only while there are any does the game tell of
/// entity ticks.
static MOBS: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());
/// `invulnerableTime` 20, of which a hit no bigger is ignored while more than 10 are left.
const COOLDOWN: u8 = 10;

/// `BlocksAttacks.resolveBlockedDamage` with a shield's 90 degrees: whether a hit from `source`
/// comes from the side `victim` looks to. One from nowhere doesn't.
pub fn shield_faces(victim: &mod_api::Victim, source: Option<[f64; 3]>) -> bool {
    let Some(from) = source else { return false };
    let to = [from[0] - victim.position[0], from[2] - victim.position[2]];
    victim.view[0] * to[0] + victim.view[2] * to[1] >= 0.0
}

/// `hears_projectile_impacts`: only while a wearer holds up a shield.
pub fn hears_impacts() -> bool {
    !BLOCKING.lock().unwrap().is_empty()
}

/// `projectile_impact`: notes an arrow that goes through shields before its hit is told.
pub fn impact(host: &mut dyn ServerHost, event: &mod_api::ProjectileImpactEvent<'_>) {
    let Some(hit) = event.entity.and_then(|e| i32::try_from(e).ok()) else { return };
    if !BLOCKING.lock().unwrap().contains(&hit) {
        return;
    }
    let pierces = host.entity(event.projectile).and_then(|e| host.projectile(e)).and_then(|p| p.pierce_level(&*host).ok()).is_some_and(|l| l > 0);
    *PIERCING.lock().unwrap() = pierces.then_some(event.projectile);
}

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
    // `LivingEntity.hurtServer` takes the helmet's quarter off before any armour.
    let helmet = WORN.lock().unwrap().get(&event.entity).is_some_and(|w| w[0].0.is_some());
    let damage = event.container.new_damage() * if tags.damages_helmet && helmet { 0.75 } else { 1.0 };
    // `LivingEntity.hurtServer` lets a raised shield take the hit before any armour: what it
    // leaves comes to `damage_pre`. A piercing arrow goes through it.
    let pierces = event.source.direct > 0 && PIERCING.lock().unwrap().is_some_and(|p| i64::from(p) == i64::from(event.source.direct));
    if !pierces && BLOCKING.lock().unwrap().contains(&event.entity) && !tags.bypasses_shield && shield_faces(event.victim, event.source.position) {
        return mod_api::Flow::Continue;
    }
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
    event.types.push(mod_api::DataMapType::new(ABSORPTION_MAP, DAMAGE_TYPES));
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
    fluids_between(min, max, fluid)
}

/// `MekanismUtils.getFluidsIn` over the box `min` to `max`.
fn fluids_between(min: [f64; 3], max: [f64; 3], fluid: &dyn Fn([i32; 3]) -> Option<(String, f64)>) -> BTreeMap<String, f64> {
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
    fluids_in(bounds, legs, &|pos| fluid_at(host, level, pos))
}

/// The fluid of a block and how high it stands there (`FlowingFluid.getHeight`: full under more
/// of the same fluid).
fn fluid_at(host: &dyn mod_api::Host, level: mod_api::LevelRef, pos: [i32; 3]) -> Option<(String, f64)> {
    let id_at = |pos: [i32; 3]| level.fluid_state(host, pos).filter(|f| !f.is_empty()).map(|f| (still(&f.fluid.id(host).to_string()), f.amount));
    let (id, amount) = id_at(pos)?;
    let covered = id_at([pos[0], pos[1] + 1, pos[2]]).is_some_and(|(above, _)| above == id);
    Some((id, if covered { 1.0 } else { f64::from(amount) / 9.0 }))
}

/// `ModuleElectrolyticBreathingUnit.tickServer`'s box: the mask's breathing unit, 0.27 to 0.14
/// under eyes `eye` high, in the middle of the wearer.
pub fn mask_box(bounds: [[f64; 3]; 2], eye: f64) -> [[f64; 3]; 2] {
    let (low, high) = (bounds[0].map(|v| v + 0.001), bounds[1].map(|v| v - 0.001));
    let at = |under: f64| [(low[0] + high[0]) / 2.0, (low[1] + eye - under).min(high[1]), (low[2] + high[2]) / 2.0];
    [at(0.27), at(0.14)]
}

/// Whether the mask is deep enough in what the breathing unit separates
/// (`#mekanism:breathing_unit_can_separate`).
fn mask_in_water(host: &dyn mod_api::Host, entity: mod_api::EntityRef) -> bool {
    let (Some(level), Some(bounds), Some(eye)) = (host.level(host.dimension()), entity.bounding_box(host), entity.eye_height(host)) else { return false };
    let [min, max] = mask_box(bounds, eye);
    fluids_between(min, max, &|pos| fluid_at(host, level, pos))
        .iter()
        .any(|(id, height)| *height >= 0.11 && host.fluid_in_tag(id, "mekanism:breathing_unit_can_separate").unwrap_or(id == "minecraft:water"))
}

/// The units of water a breathing unit splits for `hydrogen` mB and `oxygen` breath
/// (`max(ceil(hydrogen / 2), oxygen)`), each [`BREATH_USAGE`] joules.
pub fn separated(hydrogen: u64, oxygen: i64) -> i64 {
    (hydrogen.div_ceil(2) as i64).max(oxygen)
}

/// An effect as it is saved, with the weaker one under it that shows once it ends
/// (`MobEffectInstance.hiddenEffect`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layered {
    duration: i32,
    amplifier: i32,
    ambient: bool,
    visible: bool,
    icon: bool,
}

/// `effect` in an entity's saved data, the strongest first, then what is hidden under it.
fn layers(nbt: &Compound, effect: &str) -> Vec<Layered> {
    use mod_api::Tag;
    let Some(Tag::List(all)) = nbt.get(&"active_effects".into()) else { return Vec::new() };
    let is = |t: &&Tag| matches!(t, Tag::Compound(c) if matches!(c.get(&"id".into()), Some(Tag::String(s)) if s.to_string_lossy() == effect));
    let mut at = all.iter().find(is);
    let mut out = Vec::new();
    while let Some(Tag::Compound(c)) = at {
        let byte = |key: &str| match c.get(&key.into()) {
            Some(Tag::Byte(v)) => Some(*v),
            _ => None,
        };
        let duration = match c.get(&"duration".into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        let visible = byte("show_particles") != Some(0);
        out.push(Layered {
            duration,
            amplifier: i32::from(byte("amplifier").unwrap_or(0) as u8),
            ambient: byte("ambient") == Some(1),
            visible,
            icon: byte("show_icon").map_or(visible, |v| v != 0),
        });
        at = c.get(&"hidden_effect".into());
    }
    out
}

/// `MobEffectInstance.tickDownDuration` and `downgradeToHiddenEffect`, `ticks` times: each layer
/// runs out sooner, and those that ended are gone. An infinite one (-1) stays.
fn ticked_down(layers: Vec<Layered>, ticks: i32) -> Vec<Layered> {
    let sooner = |l: Layered| match l.duration {
        ..0 => Some(l),
        left if left > ticks => Some(Layered { duration: left - ticks, ..l }),
        _ => None,
    };
    layers.into_iter().filter_map(sooner).collect()
}

/// `speedUpEffectSafely`, nine times: the effect and those hidden under it run out nine ticks
/// sooner. `shouldSpeedUpEffect`: not one of `#mekanism:speed_up_blacklist`.
/// Adapted: the API can't shorten an effect, so it is taken away and given again, the weakest
/// layer first (`MobEffectInstance.update` hides it under the next); the hearts that would go or
/// come with that (absorption, health boost) are put back.
pub fn speed_up(host: &mut dyn ServerHost, living: mod_api::LivingRef, e: &mod_api::ActiveEffect) {
    const TICKS: i32 = 9;
    let id = e.id.id(&*host).to_string();
    if !crate::effect_tags::should_speed_up(&*host, &id) {
        return;
    }
    let mut all = living.entity().nbt(host).map(|nbt| layers(&nbt, &id)).unwrap_or_default();
    if all.is_empty() {
        all.push(Layered { duration: e.duration, amplifier: e.amplifier, ambient: e.ambient, visible: e.visible, icon: e.show_icon });
    }
    let hearts = (living.health(&*host), living.absorption(&*host));
    let _ = living.remove_effect(host, e.id);
    let left = ticked_down(all, TICKS);
    if left.is_empty() {
        return;
    }
    for l in left.iter().rev() {
        let _ = living.add_effect(host, &mod_api::ActiveEffect::new(e.id, l.duration, l.amplifier, l.ambient, l.visible, l.icon));
    }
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

/// Players (by UUID) whose flight this mod gave.
static FLYERS: Mutex<BTreeSet<u128>> = Mutex::new(BTreeSet::new());
/// Players (by UUID) who logged in and had no tick since.
static ARRIVED: Mutex<BTreeSet<u128>> = Mutex::new(BTreeSet::new());

/// Saved with a player: whether the flight they have is the suit's. None for a player last saved
/// before this was kept.
static FLIGHT: AttachmentType<bool> = AttachmentType {
    namespace: "mekanism",
    name: "mekasuit_flight",
    default: || false,
    codec: Some(AttachmentCodec { encode: encode_flight, decode: decode_flight }),
    copy_on_death: true,
    sync: false,
};

fn encode_flight(ours: &bool) -> Result<Compound, AttachmentError> {
    let mut out = Compound::new();
    out.insert("ours".into(), Tag::Byte(i8::from(*ours)));
    Ok(out)
}

fn decode_flight(c: &Compound) -> Result<bool, AttachmentError> {
    match c.get(&"ours".into()) {
        Some(Tag::Byte(b)) => Ok(*b != 0),
        _ => Err(AttachmentError::Decode),
    }
}

fn save_flight(host: &mut dyn ServerHost, player: u128, ours: bool) {
    let _ = FLIGHT.set(host.attachments(), Holder::Player(player), ours);
}

/// Players (by UUID) whose night vision this mod gave.
static SEEING: Mutex<BTreeSet<u128>> = Mutex::new(BTreeSet::new());
/// What each sneaking wearer's step height is lowered by, by entity id.
static SNEAK_STEP: Mutex<BTreeMap<u32, f64>> = Mutex::new(BTreeMap::new());
/// The longest night vision [`server_tick`] gives.
const VISION_TICKS: i32 = 300;

/// `!MekanismUtils.isPlayingMode`: modules cost a creative or spectating player nothing
/// (`Module.useAllEnergy`).
fn free(host: &dyn mod_api::Host, player: PlayerRef) -> bool {
    player.is_creative(host) == Some(true) || player.is_spectator(host) == Some(true)
}

/// What to do about a player's flight: `(may fly now, ours after)`. Flight another mod gave
/// (`may_fly` and not `ours`) is left alone.
pub fn flight_change(wants: bool, ours: bool, may_fly: bool) -> (bool, bool) {
    if wants { (true, ours || !may_fly) } else { (may_fly && !ours, false) }
}

/// Gives or takes the suit's flight (`CREATIVE_FLIGHT` in Java, gone with the piece).
fn update_flight(host: &mut dyn ServerHost, player: PlayerRef, wants: bool) {
    let id = player.uuid();
    let Some(mut a) = player.abilities(&*host) else { return };
    let mut flyers = FLYERS.lock().unwrap();
    let had = flyers.contains(&id);
    let (may, ours) = flight_change(wants, had, a.may_fly);
    if ours {
        flyers.insert(id);
    } else {
        flyers.remove(&id);
    }
    drop(flyers);
    if ours != had {
        save_flight(host, id, ours);
    }
    if may != a.may_fly {
        a.may_fly = may;
        a.flying &= may;
        let _ = player.set_abilities(host, a);
    }
}

/// `player_logged_in`: their first tick reads whose the flight saved with them is.
pub fn logged_in(_: &dyn mod_api::Host, player: u128) {
    ARRIVED.lock().unwrap().insert(player);
}

/// Whether the flight a player logged in with is the suit's, by the saved `mark`. A player saved
/// before there was one has the suit's if they wear the modulating `unit`.
fn flight_is_ours(mark: Option<bool>, unit: bool, may_fly: bool) -> bool {
    may_fly && mark.unwrap_or(unit)
}

/// The first tick after [`logged_in`]: takes the flight the suit gave before for its own, so it
/// goes with the suit.
fn settle_flight(host: &mut dyn ServerHost, player: PlayerRef, chest: Option<&ItemStack>) {
    let id = player.uuid();
    if !ARRIVED.lock().unwrap().remove(&id) {
        return;
    }
    let mark = FLIGHT.get_existing(host.attachments(), Holder::Player(id)).ok().flatten();
    let unit = chest.is_some_and(|c| Container::of(c).enabled("mekanism:gravitational_modulating_unit").is_some());
    let ours = flight_is_ours(mark, unit, player.abilities(&*host).is_some_and(|a| a.may_fly));
    if ours {
        FLYERS.lock().unwrap().insert(id);
    } else {
        FLYERS.lock().unwrap().remove(&id);
    }
    if mark != Some(ours) {
        save_flight(host, id, ours);
    }
}

/// `ClientTickHandler`: night vision goes with the vision enhancement, unless a longer one than
/// ours runs.
fn end_vision(host: &mut dyn ServerHost, living: mod_api::LivingRef, player: PlayerRef) {
    if !SEEING.lock().unwrap().remove(&player.uuid()) {
        return;
    }
    let Some(key) = host.effect_key("minecraft:night_vision") else { return };
    if living.effects(&*host).unwrap_or_default().iter().any(|e| e.id == key && (0..=VISION_TICKS).contains(&e.duration)) {
        let _ = living.remove_effect(host, key);
    }
}

/// `CommonPlayerTickHandler.getStepBoost`: no step assist while sneaking. The boots' own modifier
/// stays on the item, so one as large the other way stands against it. `worn` is the step height
/// the boots give, the suit's or free runners'.
fn sneak_step(host: &mut dyn ServerHost, living: mod_api::LivingRef, entity: mod_api::EntityRef, worn: f64) {
    let step = if entity.is_shift_key_down(&*host).unwrap_or(false) { worn } else { 0.0 };
    let had = SNEAK_STEP.lock().unwrap().get(&entity.id()).copied().unwrap_or(0.0);
    if step == had {
        return;
    }
    let Ok(id) = mod_api::Identifier::parse("mekanism:sneaking_step_assist") else { return };
    if step > 0.0 {
        let against = mod_api::AttributeModifier::new(id, -step, mod_api::AttributeOperation::AddValue);
        living.replace_attribute_modifier(host, "minecraft:step_height", against, mod_api::ModifierLifetime::Transient);
        SNEAK_STEP.lock().unwrap().insert(entity.id(), step);
    } else {
        living.remove_attribute_modifier(host, "minecraft:step_height", &id);
        SNEAK_STEP.lock().unwrap().remove(&entity.id());
    }
}

/// The worn pieces, by [`SLOTS`].
fn worn_pieces(host: &dyn mod_api::Host, living: mod_api::LivingRef) -> [Option<ItemStack>; 4] {
    std::array::from_fn(|i| living.equipment(host, SLOTS[i].0).filter(|s| modules::kind_of(s) == Some(SLOTS[i].1)))
}

/// Forgets what the damage hooks know of an entity.
fn forget(id: i32) {
    WORN.lock().unwrap().remove(&id);
    BILLS.lock().unwrap().remove(&id);
    ARMOR.lock().unwrap().remove(&id);
    STOPPED.lock().unwrap().remove(&id);
    BLOCKING.lock().unwrap().remove(&id);
}

/// Notes what the damage hooks read of a wearer: its armour and its shield.
fn note_defence(host: &dyn mod_api::Host, living: mod_api::LivingRef, id: i32) {
    let armor = ["minecraft:armor", "minecraft:armor_toughness"].map(|a| living.attribute_value(host, a).unwrap_or(0.0) as f32);
    ARMOR.lock().unwrap().insert(id, armor);
    let blocking = living.is_blocking(host) == Some(true);
    let mut all = BLOCKING.lock().unwrap();
    if blocking {
        all.insert(id);
    } else {
        all.remove(&id);
    }
}

/// A tick less of the last stopped hit's `invulnerableTime`.
fn cool_down(id: i32) {
    if let Some((_, left)) = STOPPED.lock().unwrap().get_mut(&id) {
        *left = left.saturating_sub(1);
    }
}

/// A mob in the suit (`getDamageAbsorbed` takes any `LivingEntity`): pays for the hits it took
/// and notes the suit for the next. False once it wears none.
fn note_mob(host: &mut dyn ServerHost, entity: u32) -> bool {
    let id = entity as i32;
    let Some(living) = host.entity(entity).and_then(|e| host.living(e)) else { return false };
    let stacks = worn_pieces(&*host, living);
    if stacks.iter().all(Option::is_none) {
        return false;
    }
    note_defence(&*host, living, id);
    let owed = BILLS.lock().unwrap().remove(&id).unwrap_or_default();
    let snapshot: [Worn; 4] = std::array::from_fn(|i| {
        let Some(stack) = &stacks[i] else { return (None, 0, Container::default()) };
        let held = energy(stack);
        let left = (held - owed[i]).max(0);
        if left != held {
            let _ = living.set_equipment(host, SLOTS[i].0, Some(crate::energy_items::with_stored(stack, left)));
        }
        (Some(SLOTS[i].1), left, Container::of(stack))
    });
    WORN.lock().unwrap().insert(id, snapshot);
    true
}

/// `living_equipment_change`: a mob that puts a piece on is looked after from now on.
pub fn equipment_change(host: &mut dyn ServerHost, event: &mod_api::LivingEquipmentChangeEvent<'_>) {
    if event.kind != "minecraft:player" && event.to.is_some_and(|s| modules::kind_of(s).is_some_and(|k| k != Kind::Tool)) && note_mob(host, event.entity) {
        MOBS.lock().unwrap().insert(event.entity);
    }
}

/// `entity_tick_listened`: only with a mob in the suit about.
pub fn entity_ticks_wanted() -> bool {
    !MOBS.lock().unwrap().is_empty()
}

/// `entity_tick_post`.
pub fn entity_tick(host: &mut dyn ServerHost, entity: u32) {
    let worn = MOBS.lock().unwrap().contains(&entity);
    if !worn {
        return;
    }
    cool_down(entity as i32);
    if !note_mob(host, entity) {
        entity_left(entity);
    }
}

/// `entity_leave_level`.
pub fn entity_left(entity: u32) {
    let worn = MOBS.lock().unwrap().remove(&entity);
    if worn {
        forget(entity as i32);
    }
}

/// Server: what the worn suit's modules do each tick, then the snapshot the next hits read.
pub fn server_tick(host: &mut dyn ServerHost, player: PlayerRef) -> Option<()> {
    let living = host.living(player.entity())?;
    let entity = player.entity();
    let id = entity.id() as i32;
    // Creative and spectator pay nothing, and fly by their mode.
    let creative = free(&*host, player);
    let mut stacks = worn_pieces(&*host, living);
    settle_flight(host, player, stacks[1].as_ref());
    if creative {
        let had = FLYERS.lock().unwrap().remove(&player.uuid());
        if had {
            save_flight(host, player.uuid(), false);
        }
    } else if stacks[1].is_none() {
        update_flight(host, player, false);
    }
    if stacks[0].is_none() {
        end_vision(host, living, player);
    }
    let step = match &stacks[3] {
        Some(boots) => modules::step_assist(&Container::of(boots)),
        None => living.equipment(&*host, EquipmentSlot::Feet).map_or(0.0, |s| crate::gear::free_runner_step(&s)),
    };
    sneak_step(host, living, entity, step);
    if stacks.iter().all(Option::is_none) {
        forget(id);
        SWIM_BOOSTED.lock().unwrap().remove(&entity.id());
        return None;
    }
    cool_down(id);
    note_defence(&*host, living, id);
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
            // `Entity.isInRain`: at the feet's block or the head's.
            let rain = || {
                let (Some(level), Some(p)) = (level, entity.position(&*host)) else { return false };
                let top = entity.bounding_box(&*host).map_or(p[1] + 1.0, |b| b[1][1]);
                [p[1], top].iter().any(|y| level.is_raining_at(&*host, [p[0].floor() as i32, y.floor() as i32, p[2].floor() as i32]) == Some(true))
            };
            let most = 1i64 << m.amount;
            let rate = if mask_in_water(&*host, entity) { most } else if rain() { most / 2 } else { 0 };
            // `getEnergyRateLimit`.
            let rate = if creative { rate } else { rate.min(energies[0] / BREATH_USAGE) };
            if rate > 0 {
                let air = entity.air_supply(&*host).unwrap_or(0);
                let max = entity.max_air_supply(&*host).unwrap_or(300);
                let oxygen = (max - air).clamp(0, rate as i32);
                let mut left = 2 * rate as u64;
                let mut hydrogen = 0;
                let mut fill = |stack: &ItemStack| {
                    let (went, after) = crate::chem_items::fill(stack, "mekanism:hydrogen", left.min(crate::chem_items::rate(stack)));
                    left -= went;
                    hydrogen += went;
                    (went > 0).then_some(after)
                };
                // Into a jetpack unit, or whatever else worn there holds hydrogen.
                if let Some(chest) = stacks[1].as_mut() {
                    if let Some(after) = fill(chest) {
                        *chest = after;
                    }
                } else if let Some(after) = living.equipment(&*host, EquipmentSlot::Chest).and_then(|c| fill(&c)) {
                    let _ = living.set_equipment(host, EquipmentSlot::Chest, Some(after));
                }
                if m.flag("breathing.held")
                    && let Some(after) = living.hand_item(&*host, mod_api::Hand::Main).and_then(|h| fill(&h))
                {
                    let _ = living.set_hand_item(host, mod_api::Hand::Main, Some(after));
                }
                use_energy(&mut energies[0], separated(hydrogen, i64::from(oxygen)) * BREATH_USAGE);
                if oxygen > 0 {
                    entity.set_air_supply(host, air + oxygen);
                }
            }
        }
        if helmet.enabled("mekanism:vision_enhancement_unit").is_some() && use_energy(&mut energies[0], config::MEKASUIT_ENERGY_USAGE_VISION_ENHANCEMENT.get()) {
            if let Some(key) = host.effect_key("minecraft:night_vision") {
                // Below 0 it never ends.
                let current = living.effects(&*host).unwrap_or_default().into_iter().find(|e| e.id == key).map_or(0, |e| if e.duration < 0 { i32::MAX } else { e.duration });
                if current < 220 {
                    let _ = living.add_effect(host, &mod_api::ActiveEffect::new(key, VISION_TICKS, 0, true, false, false));
                    SEEING.lock().unwrap().insert(player.uuid());
                }
            }
        } else {
            end_vision(host, living, player);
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
                if e.duration <= 0 || !wants(e.id.category(&*host)) || !crate::effect_tags::should_speed_up(&*host, &e.id.id(&*host)) {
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
        if !creative
            && let Some(a) = player.abilities(&*host) {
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
                update_flight(host, player, flight && energies[1] >= gravity_usage);
            }
        if let Some(m) = containers[1].enabled("mekanism:charge_distribution_unit") {
            if m.flag("charge_inventory") {
                charge_held(host, player, &mut energies[1]);
            }
            if m.flag("charge_suit") {
                // Any armour with Mekanism's energy container takes part, as free runners do.
                let others: [Option<(ItemStack, i64)>; 4] = std::array::from_fn(|i| {
                    let stack = living.equipment(&*host, SLOTS[i].0).filter(|_| stacks[i].is_none())?;
                    let cap = crate::energy_items::capacity_of(&stack)?;
                    Some((stack, cap))
                });
                let worn: Vec<usize> = (0..4).filter(|i| stacks[*i].is_some() || others[*i].is_some()).collect();
                if worn.len() > 1 {
                    let total: i64 = worn.iter().map(|i| others[*i].as_ref().map_or(energies[*i], |(s, _)| energy(s))).sum();
                    let shares = distribute(total, &worn.iter().map(|i| others[*i].as_ref().map_or(caps[*i], |(_, cap)| *cap)).collect::<Vec<_>>());
                    for (k, i) in worn.iter().enumerate() {
                        match &others[*i] {
                            Some((stack, _)) if energy(stack) != shares[k] => {
                                let _ = living.set_equipment(host, SLOTS[*i].0, Some(crate::energy_items::with_stored(stack, shares[k])));
                            }
                            Some(_) => {}
                            None => energies[*i] = shares[k],
                        }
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
    let (Some(level), Some(at), Some([low, high])) = (entity.level(&*host), entity.position(&*host), entity.bounding_box(&*host)) else { return };
    if !creative && *energy < usage {
        return;
    }
    let (min, max) = (low.map(|v| v - size), high.map(|v| v + size));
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
    let free = free(&*host, player);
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
        if push > 0.0 && (free || energy(&legs) >= usage) {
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
            (up > 0.0 && (free || energy(&b) >= usage)).then_some(up as f32)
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
    fn a_hidden_effect_is_sped_up_with_the_one_over_it() {
        use mod_api::Tag;
        let layer = |duration: i32, amplifier: i8| {
            let mut c = Compound::new();
            c.insert("duration".into(), Tag::Int(duration));
            c.insert("amplifier".into(), Tag::Byte(amplifier));
            c
        };
        let mut poison = layer(20, 1);
        poison.insert("id".into(), Tag::String("minecraft:poison".into()));
        poison.insert("hidden_effect".into(), Tag::Compound(layer(600, 0)));
        let mut nbt = Compound::new();
        nbt.insert("active_effects".into(), Tag::List([Tag::Compound(poison)].into_iter().collect()));
        let found = layers(&nbt, "minecraft:poison");
        assert_eq!(found.iter().map(|l| (l.duration, l.amplifier, l.visible, l.icon)).collect::<Vec<_>>(), [(20, 1, true, true), (600, 0, true, true)]);
        assert!(layers(&nbt, "minecraft:wither").is_empty());
        let durations = |ticks| ticked_down(found.clone(), ticks).iter().map(|l| l.duration).collect::<Vec<_>>();
        assert_eq!(durations(9), [11, 591]);
        assert_eq!(durations(20), [580], "the weaker one is left");
        let infinite = Layered { duration: -1, ..found[0] };
        assert_eq!(ticked_down(vec![infinite], 9), [infinite]);
    }

    #[test]
    fn only_flight_of_our_own_is_taken() {
        assert_eq!(flight_change(true, false, false), (true, true), "given");
        assert_eq!(flight_change(true, true, true), (true, true));
        assert_eq!(flight_change(true, false, true), (true, false), "another mod's stays theirs");
        assert_eq!(flight_change(false, true, true), (false, false), "taken with the piece");
        assert_eq!(flight_change(false, false, true), (true, false), "another mod's is left");
        assert_eq!(flight_change(false, false, false), (false, false));
    }

    #[test]
    fn flight_at_login_is_ours_by_its_mark() {
        assert!(flight_is_ours(Some(true), false, true));
        assert!(!flight_is_ours(Some(false), true, true), "another mod's");
        assert!(!flight_is_ours(Some(true), true, false), "none left to take");
        assert!(!flight_is_ours(None, false, true), "saved before the mark, without the unit");
        assert!(flight_is_ours(None, true, true), "saved before the mark, with it");
        for ours in [false, true] {
            assert_eq!(decode_flight(&encode_flight(&ours).unwrap()).unwrap(), ours);
        }
    }

    #[test]
    fn a_shield_stops_what_comes_from_the_front() {
        let victim = mod_api::Victim { position: [0.0, 64.0, 0.0], view: [0.0, -0.5, 0.8] };
        assert!(shield_faces(&victim, Some([1.0, 70.0, 3.0])));
        assert!(!shield_faces(&victim, Some([1.0, 64.0, -3.0])));
        assert!(!shield_faces(&victim, None));
        assert!(classify("minecraft:magic", None).bypasses_shield && !classify("minecraft:mob_attack", None).bypasses_shield);
    }

    #[test]
    fn absorption_follows_the_data_map() {
        use mod_api::Tag;
        let number = |v: f64| Tag::Double(v.to_bits());
        let record = |t: Tag| Tag::Compound([("absorption".into(), t)].into_iter().collect());
        assert_eq!(mapped_absorption(&record(number(0.5))), Some(0.5));
        assert_eq!(mapped_absorption(&number(0.25)), Some(0.25));
        assert_eq!(mapped_absorption(&Tag::Int(1)), Some(1.0));
        assert_eq!(mapped_absorption(&number(1.5)), None);
        let boom = classify("minecraft:sonic_boom", None);
        assert_eq!(armor_ratio(&DamageTags { mapped: Some(0.1), ..boom }), Some(0.1));
        assert_eq!(armor_ratio(&boom), Some(0.75));
    }

    #[test]
    fn the_breathing_unit_works_under_the_eyes() {
        let bounds = [[0.2, 64.0, 0.2], [0.8, 65.8, 0.8]];
        let [min, max] = mask_box(bounds, 1.62);
        assert!((min[1] - 65.351).abs() < 1e-9 && (max[1] - 65.481).abs() < 1e-9);
        let deep = |height: f64| fluids_between(min, max, &|pos| (pos == [0, 65, 0]).then(|| ("minecraft:water".to_owned(), height))).get("minecraft:water").copied().unwrap_or(0.0);
        assert!(deep(0.5) >= 0.11, "the water ends under the eyes");
        assert!(deep(0.4) < 0.11);
        assert_eq!(separated(5, 1), 3);
        assert_eq!(separated(2, 4), 4);
        assert_eq!(separated(0, 0), 0);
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
