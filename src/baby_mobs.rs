//! Additions' baby mobs (`EntityBabyCreeper` and its six siblings, `AdditionsEntityTypes`,
//! `BabyEntitySpawnBiomeModifier`, `BabyEntitySpawnStructureModifier`).
//!
//! The entity types themselves are data (tools/gen_baby_mobs.py): each vanilla mob as a template,
//! always a baby, in Mekanism's smaller box and giving 2.5 times the experience. Here is what the
//! classes add:
//!
//! - `setupBabyModifiers`: half the speed and health, a quarter of the attack damage.
//! - The four archers' arrows do a quarter of the damage (`getArrow`, `arrowDamageMultiplier`).
//! - A baby creeper's blast has half the radius (`explodeCreeper`).
//! - Wherever a parent may spawn, its baby may too, at 0.05 of the weight in groups of half the
//!   size (`SpawnConfig.getSpawnersToAdd`), in a biome's list or a structure's.
//!
//! `AdditionsConfig`'s `baby_mobs` values are settings ([`Config`]). Adapted: the two spawn cost
//! percentages stay at 1, since the costs are data (`neoforge/biome_modifier/baby_*_cost_*`), and
//! the values Mekanism reads at world start (spawning, size, weight) apply at once.

use mod_api::{AttributeModifier, AttributeOperation, Compound, EquipmentSlot, ExplosionInteraction, ExplosionSettings, Host, Identifier, ModifierLifetime, Registrar, ServerHost, SettingSpec, SpawnEntry};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};

/// `BabyType`: the parent's type and the baby's.
pub(crate) const BABIES: [(&str, &str); 7] = [
    ("minecraft:bogged", "mekanismadditions:baby_bogged"),
    ("minecraft:creeper", CREEPER),
    ("minecraft:enderman", "mekanismadditions:baby_enderman"),
    ("minecraft:parched", "mekanismadditions:baby_parched"),
    ("minecraft:skeleton", "mekanismadditions:baby_skeleton"),
    ("minecraft:stray", "mekanismadditions:baby_stray"),
    ("minecraft:wither_skeleton", "mekanismadditions:baby_wither_skeleton"),
];
const CREEPER: &str = "mekanismadditions:baby_creeper";

/// One baby's `SpawnConfig`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spawn {
    /// `shouldSpawn`.
    enabled: bool,
    /// `disableArmorSpawning`.
    no_armor: bool,
    /// `weightPercentage` and `sizePercentage`.
    weight: f64,
    size: f64,
}

/// `AdditionsConfig`'s `baby_mobs`: the arrows' multiplier and each baby's spawning, in `BABIES`'
/// order.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Config {
    arrow_damage: f64,
    spawns: [Spawn; 7],
}

const DEFAULTS: Config = Config { arrow_damage: 0.25, spawns: [Spawn { enabled: true, no_armor: false, weight: 0.05, size: 0.5 }; 7] };
static CONFIG: RwLock<Config> = RwLock::new(DEFAULTS);

const ARROW_KEY: &str = "baby_arrow_damage_multiplier";

fn config() -> Config {
    *CONFIG.read().unwrap()
}

/// `baby_creeper` of the baby at `i`: what its settings' keys start with.
fn name(i: usize) -> &'static str {
    BABIES[i].1.trim_start_matches("mekanismadditions:")
}

/// The values from settings' stored texts, a missing or unreadable one its default.
fn parse(read: impl Fn(&str) -> Option<String>) -> Config {
    let number = |key: &str, max: f64, default: f64| read(key).and_then(|t| t.trim().parse::<f64>().ok()).filter(|v| v.is_finite()).map_or(default, |v| v.clamp(0.0, max));
    let flag = |key: &str, default: bool| crate::settings::parse(read(key).as_deref(), default);
    Config {
        arrow_damage: number(ARROW_KEY, 10.0, DEFAULTS.arrow_damage).max(0.1),
        spawns: std::array::from_fn(|i| {
            let (name, default) = (name(i), DEFAULTS.spawns[i]);
            Spawn {
                enabled: flag(&format!("{name}_should_spawn"), default.enabled),
                no_armor: is_archer(BABIES[i].1) && flag(&format!("{name}_disable_armor_spawning"), default.no_armor),
                weight: number(&format!("{name}_weight_percentage"), 100.0, default.weight),
                size: number(&format!("{name}_size_percentage"), 10.0, default.size),
            }
        }),
    }
}

fn specs() -> Vec<SettingSpec> {
    let mut out = vec![SettingSpec::range(ARROW_KEY, "Baby mobs' arrow damage multiplier (server)", 0.1, 10.0, 0.01, DEFAULTS.arrow_damage)];
    for (i, (_, kind)) in BABIES.iter().enumerate() {
        let (name, default) = (name(i), DEFAULTS.spawns[i]);
        let label = name.replace('_', " ").replacen('b', "B", 1);
        out.push(SettingSpec::toggle(format!("{name}_should_spawn"), format!("{label}: spawns (server)"), default.enabled));
        // `BabyType.hasArmor`.
        if is_archer(kind) {
            out.push(SettingSpec::toggle(format!("{name}_disable_armor_spawning"), format!("{label}: never in armor (server)"), default.no_armor));
        }
        out.push(SettingSpec::range(format!("{name}_size_percentage"), format!("{label}: group size to its parent's (server)"), 0.0, 10.0, 0.01, default.size));
        out.push(SettingSpec::range(format!("{name}_weight_percentage"), format!("{label}: spawn weight to its parent's (server)"), 0.0, 100.0, 0.01, default.weight));
    }
    out
}

pub fn register(r: &mut dyn Registrar) {
    for spec in specs() {
        let _ = r.register_setting(spec);
    }
}

/// Reads the settings where the world runs (called by [`crate::server_config::refresh`]).
pub fn refresh(host: &dyn Host) {
    let new = parse(|key| host.setting(crate::MOD_ID, key));
    *CONFIG.write().unwrap() = new;
}

/// `BABY_SPEED_NERF_MODIFIER`, `BABY_HEALTH_NERF_MODIFIER` and `BABY_ATTACK_NERF_MODIFIER`.
const MODIFIERS: [(&str, &str, f64, AttributeOperation); 3] = [
    ("minecraft:movement_speed", "minecraft:baby", -0.5, AttributeOperation::AddMultipliedBase),
    ("minecraft:max_health", "minecraft:baby_health", -0.5, AttributeOperation::AddMultipliedTotal),
    ("minecraft:attack_damage", "minecraft:baby_attack", -0.75, AttributeOperation::AddMultipliedTotal),
];

fn is_baby(kind: &str) -> bool {
    BABIES.iter().any(|(_, baby)| *baby == kind)
}

/// The babies whose class overrides `getArrow`.
pub fn is_archer(kind: &str) -> bool {
    matches!(kind.strip_prefix("mekanismadditions:baby_"), Some("bogged" | "parched" | "skeleton" | "stray"))
}

/// `setupBabyModifiers`. A baby loaded with its chunk has them saved; adding them again does
/// nothing. A creeper has no attack damage to lower.
pub fn joined(host: &mut dyn ServerHost, event: &mod_api::EntityJoinLevelEvent<'_>) {
    if !is_baby(event.kind) {
        return;
    }
    if event.kind == SKELETON {
        FREEZING.lock().unwrap().insert(event.entity, (event.dimension.to_owned(), Freezing::default()));
    }
    let Some(living) = host.entity(event.entity).and_then(|e| host.living(e)) else { return };
    for (attribute, id, amount, operation) in MODIFIERS {
        if let Ok(id) = Identifier::parse(id) {
            living.add_attribute_modifier(host, attribute, AttributeModifier::new(id, amount, operation), ModifierLifetime::Permanent);
        }
    }
    // `LivingEntity.onAttributeUpdated`: no more health than its new maximum.
    if let (Some(health), Some(max)) = (living.health(&*host), living.max_health(&*host))
        && health > max
    {
        let _ = living.set_health(host, max);
    }
    // `depopulateDefaultEquipmentSlots`.
    let no_armor = BABIES.iter().position(|(_, baby)| *baby == event.kind).is_some_and(|i| config().spawns[i].no_armor);
    if no_armor && !event.loaded_from_disk {
        for slot in [EquipmentSlot::Head, EquipmentSlot::Chest, EquipmentSlot::Legs, EquipmentSlot::Feet] {
            let _ = living.set_equipment(host, slot, None);
        }
    }
}

/// `getArrow` of the archers.
pub fn launched(host: &mut dyn ServerHost, event: &mod_api::ProjectileLaunchEvent<'_>) {
    if event.player.is_some() {
        return;
    }
    let Some(arrow) = host.entity(event.entity).and_then(|e| host.projectile(e)) else { return };
    let archer = arrow.owner(&*host).and_then(|o| o.kind(&*host)).is_some_and(|k| is_archer(&k.id(&*host)));
    if let (true, Some(damage)) = (archer, arrow.base_damage(&*host)) {
        arrow.set_base_damage(host, damage * config().arrow_damage);
    }
}

/// Set while a baby creeper's smaller blast goes off, so that one isn't halved again.
static HALVED: AtomicBool = AtomicBool::new(false);

/// `EntityBabyCreeper.explodeCreeper`: true when the blast was a baby creeper's and went off at
/// half the radius instead (3 becomes 1.5, a charged one's 6 becomes 3).
pub fn exploded(host: &mut dyn ServerHost, explosion: &mod_api::ExplosionStart<'_>) -> bool {
    if HALVED.load(Ordering::Relaxed) {
        return false;
    }
    let Some(creeper) = explosion.source.and_then(|id| host.entity(id)) else { return false };
    if !creeper.kind(&*host).is_some_and(|k| k.id(&*host) == CREEPER) {
        return false;
    }
    let Some(level) = host.level(explosion.dimension) else { return false };
    HALVED.store(true, Ordering::Relaxed);
    let done = level.explode(host, Some(creeper), explosion.center, explosion.radius * 0.5, explosion.fire, ExplosionInteraction::Mob, ExplosionSettings::default());
    HALVED.store(false, Ordering::Relaxed);
    done.is_ok()
}

/// `ScaledIntProvider.scaleValue` and the weight's `Mth.ceil`.
fn scale(value: u32, by: f64) -> u32 {
    (f64::from(value) * by).ceil() as u32
}

/// `SpawnConfig.getSpawnersToAdd`: a baby's entry for each of its parent's.
pub fn add_spawns(category: &str, entries: &mut Vec<SpawnEntry>) {
    add_spawns_with(&config(), category, entries);
}

fn add_spawns_with(config: &Config, category: &str, entries: &mut Vec<SpawnEntry>) {
    if category != "monster" {
        return;
    }
    for i in 0..entries.len() {
        let parent = &entries[i];
        let Some(which) = BABIES.iter().position(|(kind, _)| *kind == parent.entity) else { continue };
        let spawn = config.spawns[which];
        let entry = SpawnEntry {
            entity: BABIES[which].1.to_owned(),
            weight: scale(parent.weight, spawn.weight),
            min: scale(parent.min, spawn.size),
            max: scale(parent.max, spawn.size),
            constant: parent.constant,
        };
        if spawn.enabled && entry.weight > 0 && entry.max > 0 {
            entries.push(entry);
        }
    }
}

const SKELETON: &str = "mekanismadditions:baby_skeleton";

/// Vanilla's `ConversionTracker` of a `Skeleton`: how long it has stood in powder snow, and how
/// long it still shakes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Freezing {
    afflicted: i32,
    converting: Option<i32>,
}

impl Freezing {
    /// `ConversionTracker.tick`: true when it converts now.
    fn tick(&mut self, in_snow: bool) -> bool {
        if !in_snow {
            *self = Self { afflicted: -1, converting: None };
            return false;
        }
        if let Some(left) = &mut self.converting {
            *left -= 1;
            return *left < 0;
        }
        self.afflicted += 1;
        if self.afflicted >= 140 {
            self.converting = Some(300);
        }
        false
    }
}

/// The loaded baby skeletons, with the level each is in.
static FREEZING: Mutex<BTreeMap<u32, (String, Freezing)>> = Mutex::new(BTreeMap::new());

/// What a converted mob keeps (`Mob.convertTo` with `ConversionParams.single(mob, true, true)`).
const KEPT: [&str; 17] = [
    "equipment",
    "drop_chances",
    "CustomName",
    "CustomNameVisible",
    "PersistenceRequired",
    "CanPickUpLoot",
    "LeftHanded",
    "active_effects",
    "Rotation",
    "Motion",
    "Fire",
    "OnGround",
    "fall_distance",
    "Silent",
    "NoGravity",
    "Invulnerable",
    "Tags",
];

/// `EntityBabySkeleton` keeps `Skeleton`'s freezing: after 140 ticks in powder snow it shakes for
/// 300 more and becomes a stray. That is vanilla's grown `minecraft:stray`, not a baby one:
/// Mekanism doesn't override the conversion.
///
/// Adapted: Horizon has neither the conversion nor a call for one, so the stray is spawned with
/// the skeleton's gear and the skeleton discarded. It doesn't shake, and the time starts again
/// when its chunk loads.
pub fn tick(host: &mut dyn ServerHost, level: mod_api::LevelRef) {
    let dimension = host.dimension().to_string();
    if host.level(&dimension) != Some(level) {
        return;
    }
    let here: Vec<u32> = FREEZING.lock().unwrap().iter().filter(|(_, (d, _))| *d == dimension).map(|(id, _)| *id).collect();
    for id in here {
        let entity = host.entity(id).filter(|e| e.kind(&*host).is_some_and(|k| k.id(&*host) == SKELETON));
        let Some(entity) = entity else {
            FREEZING.lock().unwrap().remove(&id);
            continue;
        };
        if entity.is_alive(&*host) != Some(true) || host.mob(entity).and_then(|m| m.no_ai(&*host)) == Some(true) {
            continue;
        }
        let snow = in_powder_snow(&*host, level, entity) && !wears_leather(&*host, entity);
        let done = FREEZING.lock().unwrap().get_mut(&id).is_some_and(|(_, f)| f.tick(snow));
        if done {
            FREEZING.lock().unwrap().remove(&id);
            become_stray(host, level, &dimension, entity);
        }
    }
}

/// `Entity.isInPowderSnow`: a block of it touches the box.
fn in_powder_snow(host: &dyn ServerHost, level: mod_api::LevelRef, entity: mod_api::EntityRef) -> bool {
    let Some([min, max]) = entity.bounding_box(host) else { return false };
    let span = |i: usize| (min[i] + 1e-5).floor() as i32..=(max[i] - 1e-5).floor() as i32;
    span(0).any(|x| span(1).any(|y| span(2).any(|z| level.block_state(host, [x, y, z]).is_some_and(|s| s.block().id(host) == "minecraft:powder_snow"))))
}

/// `LivingEntity.isWearingFreezeImmuneWearables`: `#minecraft:freeze_immune_wearables`, whose
/// pieces for a skeleton are the leather armour.
fn wears_leather(host: &dyn ServerHost, entity: mod_api::EntityRef) -> bool {
    let Some(living) = host.living(entity) else { return false };
    [EquipmentSlot::Head, EquipmentSlot::Chest, EquipmentSlot::Legs, EquipmentSlot::Feet]
        .into_iter()
        .any(|slot| living.equipment(host, slot).is_some_and(|s| s.item().id(host).starts_with("minecraft:leather_")))
}

fn become_stray(host: &mut dyn ServerHost, level: mod_api::LevelRef, dimension: &str, skeleton: mod_api::EntityRef) -> Option<u32> {
    let (nbt, at) = (skeleton.nbt(host)?, skeleton.position(&*host)?);
    let mut kept = Compound::new();
    for key in KEPT {
        if let Some(value) = nbt.get(&key.into()) {
            kept.insert(key.into(), value.clone());
        }
    }
    let stray = host.summon(dimension, "minecraft:stray", at, kept)?;
    let silent = skeleton.is_silent(&*host) == Some(true);
    skeleton.discard(host);
    if !silent {
        // `SoundEvents.SKELETON_CONVERTED_TO_STRAY`.
        level.level_event(host, 1048, at.map(|v| v.floor() as i32), 0);
    }
    Some(stray)
}

/// The game test `additions/baby_freezes`: a baby skeleton with a bow and a name at `at` becomes
/// a stray that has both, and is gone.
pub fn freezes(host: &mut dyn ServerHost, level: mod_api::LevelRef, at: [f64; 3]) -> Result<(), String> {
    let dimension = host.dimension().to_string();
    let mut nbt = Compound::new();
    nbt.insert("CustomName".into(), mod_api::Tag::String("Frosty".into()));
    let (mut bow, mut worn) = (Compound::new(), Compound::new());
    bow.insert("id".into(), mod_api::Tag::String("minecraft:bow".into()));
    bow.insert("count".into(), mod_api::Tag::Int(1));
    worn.insert("mainhand".into(), mod_api::Tag::Compound(bow));
    nbt.insert("equipment".into(), mod_api::Tag::Compound(worn));
    let id = host.summon(&dimension, SKELETON, at, nbt).ok_or("no baby skeleton spawned")?;
    let skeleton = host.entity(id).ok_or("the baby skeleton is gone")?;
    let stray = become_stray(host, level, &dimension, skeleton).ok_or("no stray spawned")?;
    let stray = host.entity(stray).ok_or("the stray is gone")?;
    let kind = stray.kind(&*host).map(|k| k.id(&*host).to_string());
    let bow = host.living(stray).and_then(|l| l.equipment(&*host, EquipmentSlot::MainHand)).is_some_and(|s| s.item().id(&*host) == "minecraft:bow");
    let named = stray.nbt(host).is_some_and(|n| n.contains_key(&"CustomName".into()));
    let left = host.entity(id).is_some_and(|e| e.is_alive(&*host) == Some(true));
    let _ = stray.discard(host);
    if kind.as_deref() == Some("minecraft:stray") && bow && named && !left { Ok(()) } else { Err(format!("became {kind:?}, bow {bow}, name {named}, skeleton left {left}")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(entity: &str, weight: u32, min: u32, max: u32) -> SpawnEntry {
        SpawnEntry { entity: entity.to_owned(), weight, min, max, constant: min == max }
    }

    #[test]
    fn babies_spawn_beside_their_parents_only() {
        // A plains-like list, and the fortress' five wither skeletons.
        let mut entries = vec![entry("minecraft:zombie", 95, 4, 4), entry("minecraft:creeper", 100, 4, 4), entry("minecraft:enderman", 10, 1, 4), entry("minecraft:wither_skeleton", 8, 5, 5)];
        add_spawns("monster", &mut entries);
        let added: Vec<_> = entries[4..].iter().map(|e| (e.entity.as_str(), e.weight, e.min, e.max, e.constant)).collect();
        assert_eq!(
            added,
            [
                (CREEPER, 5, 2, 2, true),
                ("mekanismadditions:baby_enderman", 1, 1, 2, false),
                ("mekanismadditions:baby_wither_skeleton", 1, 3, 3, true),
            ]
        );
    }

    #[test]
    fn other_categories_keep_their_lists() {
        let mut entries = vec![entry("minecraft:creeper", 100, 4, 4)];
        add_spawns("creature", &mut entries);
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn powder_snow_turns_a_skeleton_after_440_ticks_and_leaving_it_starts_over() {
        let ticks = |f: &mut Freezing| (1..1000).find(|_| f.tick(true));
        let mut f = Freezing::default();
        assert_eq!(ticks(&mut f), Some(140 + 301));
        let mut f = Freezing::default();
        for _ in 0..400 {
            assert!(!f.tick(true));
        }
        assert!(!f.tick(false));
        assert_eq!(ticks(&mut f), Some(141 + 301));
    }

    #[test]
    fn settings_are_mekanisms_and_change_the_spawns() {
        assert_eq!(parse(|_| None), DEFAULTS);
        let specs = specs();
        assert_eq!(specs.len(), 1 + 7 * 3 + 4);
        assert!(specs.iter().all(|s| s.check().is_ok()));
        let config = parse(|key| match key {
            "baby_creeper_should_spawn" => Some("false".into()),
            "baby_skeleton_weight_percentage" => Some("0.5".into()),
            "baby_skeleton_size_percentage" => Some("99".into()),
            "baby_wither_skeleton_disable_armor_spawning" | "baby_stray_disable_armor_spawning" => Some("true".into()),
            _ => None,
        });
        assert_eq!(config.spawns.map(|s| s.no_armor), [false, false, false, false, false, true, false]);
        let mut entries = vec![entry("minecraft:creeper", 100, 4, 4), entry("minecraft:skeleton", 100, 1, 2)];
        add_spawns_with(&config, "monster", &mut entries);
        let added: Vec<_> = entries[2..].iter().map(|e| (e.entity.as_str(), e.weight, e.min, e.max)).collect();
        assert_eq!(added, [("mekanismadditions:baby_skeleton", 50, 10, 20)]);
    }

    #[test]
    fn only_the_archers_have_weaker_arrows() {
        let archers = BABIES.iter().filter(|(_, baby)| is_archer(baby)).count();
        assert_eq!(archers, 4);
        assert!(!is_archer("minecraft:skeleton") && !is_archer("mekanismadditions:baby_wither_skeleton"));
    }
}
