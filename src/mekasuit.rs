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
//!   and motorized servo (attributes), geothermal generator (charges in lava or fire and takes
//!   fire damage).
//! - Boots: hydraulic propulsion (step assist), magnetic attraction (pulls item drops), frost
//!   walker and soul surfer (enchantments).
//! - Any piece: radiation shielding (the hazmat piece's shielding).
//!
//! Head, chest, legs and feet mode keys (V, G, J, B) step or switch the modules that follow
//! them.
//!
//! Adapted: armour's share comes off before armour rather than after it; vision enhancement is
//! night vision; locomotive boosting, the hydraulic jump boost, gravitational boost, nutritional
//! injection and the HUD (dosimeter, geiger) are not ported (PORT.md).

use crate::modules::{self, Container, Kind};
use mod_api::{EquipmentSlot, HostSide, ItemStack, PlayerRef, ServerHost};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// `ItemMekaSuitArmor.getAbsorption`.
pub fn absorption(kind: Kind) -> f32 {
    match kind {
        Kind::Helmet | Kind::Feet => 0.15,
        Kind::Chest => 0.4,
        Kind::Legs => 0.3,
        Kind::Tool => 0.0,
    }
}

/// `mekaSuit*EnergyUsageDamage`: joules per point of damage absorbed, every piece.
pub const DAMAGE_USAGE: f32 = 1.0;
/// `mekaSuitEnergyUsageMagicReduce`, `mekaSuitElytraEnergyUsage`,
/// `mekaSuitEnergyUsageVisionEnhancement`, `mekaSuitEnergyUsagePotionTick`,
/// `mekaSuitEnergyUsageItemAttraction`, `mekaSuitEnergyUsageGravitationalModulation`,
/// `mekaSuitInventoryChargeRate`, `solarRechargingRate`, `geothermalChargingRate`,
/// `heatDamageReductionRatio`.
pub const MAGIC_USAGE: f32 = 1_000.0;
pub const ELYTRA_USAGE: i64 = 32_000;
pub const VISION_USAGE: i64 = 500;
pub const POTION_USAGE: i64 = 40_000;
pub const ATTRACTION_USAGE: f64 = 250.0;
pub const GRAVITY_USAGE: i64 = 1_000;
pub const INVENTORY_CHARGE: i64 = 10_000;
pub const SOLAR_RATE: f64 = 500.0;
pub const GEOTHERMAL_RATE: f64 = 10.0;
pub const HEAT_REDUCTION: f32 = 0.8;
/// Hydrogen's `fuelEnergyDensity` (2 J/mB), twice over per unit of breath.
pub const BREATH_USAGE: i64 = 4;

const SLOTS: [(EquipmentSlot, Kind); 4] = [(EquipmentSlot::Head, Kind::Helmet), (EquipmentSlot::Chest, Kind::Chest), (EquipmentSlot::Legs, Kind::Legs), (EquipmentSlot::Feet, Kind::Feet)];

/// `#mekanism:mekasuit_always_supported` and `#mekanism:is_preventable_magic` as shipped (a test
/// checks them against the tag files; the game's damage type tags aren't readable from a mod).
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

fn in_tag(tag: &[&str], id: &str) -> bool {
    tag.contains(&id)
}

/// The share of a hit of `damage_type` the suit's armour takes (`MekaSuitAbsorption` data map,
/// `mekaSuitUnspecifiedDamageRatio`), `None` when it takes none.
pub fn armor_ratio(damage_type: &str) -> Option<f32> {
    if TECHNICAL.contains(&damage_type) || (!in_tag(&ALWAYS_SUPPORTED, damage_type) && BYPASSES_ARMOR.contains(&damage_type)) {
        return None;
    }
    Some(if damage_type == "minecraft:sonic_boom" { 0.75 } else { 1.0 })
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
            ratio += absorb_one(&mut energy[i], amount, absorption(kind) * r, ratio, DAMAGE_USAGE);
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
pub fn module_absorbs(c: &Container, damage_type: &str) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    if c.enabled("mekanism:inhalation_purification_unit").is_some() && in_tag(&PREVENTABLE_MAGIC, damage_type) {
        out.push((1.0, MAGIC_USAGE));
    }
    if let Some(m) = c.enabled("mekanismgenerators:geothermal_generator_unit")
        && IS_FIRE.contains(&damage_type)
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

/// `onEntityAttacked`: the worn suit takes its share of the hit; the joules are billed on the
/// wearer's next tick.
pub fn incoming_damage(event: &mut mod_api::LivingIncomingDamageEvent<'_>) -> mod_api::Flow {
    let worn = WORN.lock().unwrap();
    let Some(suit) = worn.get(&event.entity) else { return mod_api::Flow::Continue };
    let amount = event.container.new_damage();
    if amount <= 0.0 {
        return mod_api::Flow::Continue;
    }
    let ty = event.source.damage_type;
    let mut bills = BILLS.lock().unwrap();
    let owed = bills.entry(event.entity).or_insert([0; 4]);
    let pieces: [Piece; 4] = std::array::from_fn(|i| {
        let (kind, energy, c) = &suit[i];
        Piece { kind: *kind, energy: (energy - owed[i]).max(0), modules: module_absorbs(c, ty) }
    });
    let (ratio, used) = damage_absorbed(&pieces, amount, armor_ratio(ty));
    for i in 0..4 {
        owed[i] += used[i];
    }
    if ratio >= 1.0 {
        return mod_api::Flow::Cancel;
    }
    if ratio > 0.0 {
        event.container.set_new_damage(amount * (1.0 - ratio));
    }
    mod_api::Flow::Continue
}

fn energy(stack: &ItemStack) -> i64 {
    crate::energy_items::stored(stack).unwrap_or(0)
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

/// The geothermal generator's joules a tick: by how far above ambient (300 K) the lava (1,300 K)
/// around the legs is, 200 K when only burning.
pub fn geothermal(count: u8, in_lava: bool, on_fire: bool) -> i64 {
    let degrees = if in_lava { 1_000.0 } else if on_fire { 200.0 } else { 0.0 };
    (f64::from(count) * GEOTHERMAL_RATE * degrees) as i64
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
        return None;
    }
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
                    let room = crate::gear::TANK_CAPACITY.saturating_sub(have);
                    let fill = (2 * rate as u64).min(room);
                    if fill > 0 {
                        *chest = crate::gear::with_hydrogen(chest, have + fill);
                    }
                }
            }
        }
        if helmet.enabled("mekanism:vision_enhancement_unit").is_some() && use_energy(&mut energies[0], VISION_USAGE)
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
                if !use_energy(&mut energies[0], POTION_USAGE) {
                    break;
                }
                let left = e.duration - 9;
                let _ = living.remove_effect(host, e.id);
                if left > 0 {
                    let _ = living.add_effect(host, &mod_api::ActiveEffect::new(e.id, left, e.amplifier, e.ambient, e.visible, e.show_icon));
                }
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
    }
    // Pants: the geothermal generator.
    if let Some(m) = containers[2].enabled("mekanismgenerators:geothermal_generator_unit")
        && energies[2] < caps[2]
    {
        let gain = geothermal(m.amount, entity.is_in_lava(&*host).unwrap_or(false), entity.is_on_fire(&*host).unwrap_or(false));
        energies[2] = (energies[2] + gain).min(caps[2]);
    }
    // Bodyarmor: gravitational modulation and charge distribution.
    if stacks[1].is_some() {
        let flight = containers[1].enabled("mekanism:gravitational_modulating_unit").is_some() && energies[1] >= GRAVITY_USAGE;
        if !creative && !player.is_spectator(&*host).unwrap_or(false)
            && let Some(mut a) = player.abilities(&*host) {
                if flight && a.flying {
                    use_energy(&mut energies[1], GRAVITY_USAGE);
                }
                let allowed = flight && energies[1] >= GRAVITY_USAGE;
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
            let usage = (ATTRACTION_USAGE * range).ceil() as i64;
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
    let mut budget = (*energy).min(INVENTORY_CHARGE);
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
        Some(energy(event.stack) >= ELYTRA_USAGE && !hovering(&c, event.stack))
    }

    fn item_glide_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::ItemGlideTickEvent<'_>) -> mod_api::Flow {
        if Container::of(event.stack).enabled("mekanism:elytra_unit").is_none() {
            return mod_api::Flow::Continue;
        }
        if let Some(living) = event.entity {
            let held = energy(event.stack);
            let _ = living.set_equipment(host, EquipmentSlot::Chest, Some(crate::energy_items::with_stored(event.stack, held - ELYTRA_USAGE.min(held))));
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
    if let HostSide::Server(host) = host {
        server_tick(host, player);
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let key = r.item_key(Kind::Chest.item_id());
    r.item_part(key, Bodyarmor);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suit(energy: i64) -> [Piece; 4] {
        [Kind::Helmet, Kind::Chest, Kind::Legs, Kind::Feet].map(|k| Piece { kind: Some(k), energy, modules: vec![] })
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
        assert_eq!(armor_ratio("minecraft:mob_attack"), Some(1.0));
        assert_eq!(armor_ratio("minecraft:fall"), Some(1.0), "always supported");
        assert_eq!(armor_ratio("minecraft:sonic_boom"), Some(0.75));
        assert_eq!(armor_ratio("minecraft:starve"), None, "bypasses armour");
        assert_eq!(armor_ratio("minecraft:generic_kill"), None, "technical");
        // Inhalation purification stops magic at 1,000 J a point.
        let mut c = Container::default();
        c.install(Kind::Helmet, "mekanism:inhalation_purification_unit", 1);
        assert_eq!(module_absorbs(&c, "minecraft:magic"), vec![(1.0, 1_000.0)]);
        let mut pieces = suit(0);
        pieces[0].energy = 10_000;
        pieces[0].modules = module_absorbs(&c, "minecraft:magic");
        let (ratio, used) = damage_absorbed(&pieces, 4.0, armor_ratio("minecraft:magic"));
        assert!((ratio - 1.0).abs() < 1e-6);
        assert_eq!(used[0], 4_000);
        let mut l = Container::default();
        l.install(Kind::Legs, "mekanismgenerators:geothermal_generator_unit", 4);
        assert_eq!(module_absorbs(&l, "minecraft:lava"), vec![(0.4, 0.0)]);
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
        assert_eq!(geothermal(1, true, false), 10_000);
        assert_eq!(geothermal(2, false, true), 4_000);
        assert_eq!(geothermal(8, false, false), 0);
    }

    #[test]
    fn shielding_needs_the_unit() {
        // Without the registry the kinds aren't known, so only the hazmat table is checked here.
        assert_eq!(crate::radiation::shielding("mekanism:hazmat_gown"), 0.4);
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
}
