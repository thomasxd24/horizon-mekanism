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
//! - Where a biome gives a parent a spawn cost, its baby has one too ([`costs`]).
//!
//! `AdditionsConfig`'s `baby_mobs` values are settings ([`Config`]). Adapted: the values Mekanism
//! reads at world start (spawning, size, weight) apply at once, the two spawn cost percentages
//! when the game starts, and the costs are of the vanilla biomes' ([`PARENT_COSTS`]).

use mod_api::{
    AttributeModifier, AttributeOperation, BiomeModifier, BiomeModifierOperation, Compound, EquipmentSlot, ExplosionInteraction, ExplosionSettings, Host, Identifier, ModifierLifetime, Registrar,
    ServerHost, SettingSpec, SpawnEntry,
};
use mod_api::{AttachmentCodec, AttachmentError, AttachmentHolder, AttachmentQueries, AttachmentType, Holder, Tag};
use std::collections::{BTreeMap, BTreeSet};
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
    /// `spawnCostPerEntityPercentage` and `maxSpawnCostPercentage`.
    cost: f64,
    max_cost: f64,
}

/// `AdditionsConfig`'s `baby_mobs`: the arrows' multiplier and each baby's spawning, in `BABIES`'
/// order.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Config {
    arrow_damage: f64,
    spawns: [Spawn; 7],
}

const DEFAULTS: Config = Config { arrow_damage: 0.25, spawns: [Spawn { enabled: true, no_armor: false, weight: 0.05, size: 0.5, cost: 1.0, max_cost: 1.0 }; 7] };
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
                cost: number(&format!("{name}_spawn_cost_per_entity_percentage"), 100.0, default.cost),
                max_cost: number(&format!("{name}_max_spawn_cost_percentage"), 100.0, default.max_cost),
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
        out.push(SettingSpec::range(format!("{name}_spawn_cost_per_entity_percentage"), format!("{label}: spawn cost per mob to its parent's (server, after a restart)"), 0.0, 100.0, 0.01, default.cost));
        out.push(SettingSpec::range(format!("{name}_max_spawn_cost_percentage"), format!("{label}: highest spawn cost to its parent's (server, after a restart)"), 0.0, 100.0, 0.01, default.max_cost));
    }
    out
}

pub fn register(r: &mut dyn Registrar, context: &mod_api::RegistrationContext) {
    // `EntityTypeDeferredRegister.registerEntityAttributes`: each baby starts from its parent's
    // set (`Bogged::createAttributes` ...). Without it the game has no attribute map for the type,
    // so a held sword's modifiers were refused, and logged, on every tick (#70).
    for (parent, baby) in BABIES {
        if let Err(why) = r.declare_entity_attributes(baby, parent, vec![]) {
            eprintln!("[mekanism] no attributes for {baby}: {why:?}");
        }
    }
    for spec in specs() {
        let _ = r.register_setting(spec);
    }
    let config = parse(|key| context.setting(crate::MOD_ID, key).unwrap_or_else(|_| crate::config::stored(key)));
    for (path, modifier) in costs(&config) {
        if let Err(why) = r.declare_biome_modifier(&path, modifier) {
            eprintln!("[mekanism] no spawn cost {path}: {why:?}");
        }
    }
}

/// The spawn costs vanilla's biomes give the babies' parents: the parent, the biome, the charge
/// and the energy budget. Horizon can't tell a mod a biome's costs before it is built.
const PARENT_COSTS: [(&str, &str, f64, f64); 3] = [
    ("minecraft:enderman", "minecraft:soul_sand_valley", 0.7, 0.15),
    ("minecraft:enderman", "minecraft:warped_forest", 1.0, 0.12),
    ("minecraft:skeleton", "minecraft:soul_sand_valley", 0.7, 0.15),
];

/// `BabyEntitySpawnBiomeModifier.modify`: each baby's cost where its parent has one, by the
/// modifier's path. A baby that doesn't spawn has it too, since spawning can be turned on later.
fn costs(config: &Config) -> Vec<(String, BiomeModifier)> {
    let one = |(parent, biome, charge, budget): &(&str, &str, f64, f64)| {
        let i = BABIES.iter().position(|(p, _)| p == parent)?;
        let spawn = config.spawns[i];
        let operation = BiomeModifierOperation::AddSpawnCosts { entity_types: vec![BABIES[i].1.to_owned()], energy_budget: budget * spawn.max_cost, charge: charge * spawn.cost };
        // In the mod's own namespace: Horizon refuses any other.
        let path = format!("{}_cost_{}", name(i), biome.trim_start_matches("minecraft:"));
        Some((path, BiomeModifier { biomes: vec![(*biome).to_owned()], operation }))
    };
    PARENT_COSTS.iter().filter_map(one).collect()
}

/// Reads the settings where the world runs (called by [`crate::server_config::refresh`]).
pub fn refresh(host: &dyn Host) {
    let new = parse(|key| host.setting(crate::MOD_ID, key));
    *CONFIG.write().unwrap() = new;
    // Tags change with a reload only, but nothing here tells when.
    let mut lists = BLACKLISTS.lock().unwrap();
    if lists.age.is_multiple_of(10) {
        lists.biomes = listed(host, "minecraft:worldgen/biome");
        lists.structures = listed(host, "minecraft:worldgen/structure");
    }
    lists.age = lists.age.wrapping_add(1);
}

/// Each baby's biomes or structures, in `BABIES`' order.
type PerBaby = [BTreeSet<String>; 7];

/// `BabyType.biomeBlacklist` and `structureBlacklist`: what `#mekanismadditions:blacklist/baby_*`
/// names, read every ten seconds.
struct Blacklists {
    age: u32,
    biomes: PerBaby,
    structures: PerBaby,
}

static BLACKLISTS: Mutex<Blacklists> = Mutex::new(Blacklists { age: 0, biomes: [const { BTreeSet::new() }; 7], structures: [const { BTreeSet::new() }; 7] });

fn listed(host: &dyn Host, registry: &str) -> PerBaby {
    let mut out = PerBaby::default();
    for id in host.registry_entries(registry).unwrap_or_default().iter().map(ToString::to_string) {
        let Some(entry) = host.registry_entry(registry, &id) else { continue };
        for (i, set) in out.iter_mut().enumerate() {
            if host.registry_entry_in_tag(&entry, &format!("mekanismadditions:blacklist/{}", name(i))) == Some(true) {
                set.insert(id.clone());
            }
        }
    }
    out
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
    let Some(living) = host.entity(event.entity).and_then(|e| host.living(e)) else { return };
    if event.kind == CREEPER {
        FUSES.lock().unwrap().insert(event.entity, Fuse::default());
    }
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

/// A baby creeper's fuse on the server, worked out as the game does: it can't be read.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fuse {
    /// `getSwellDir` and `swell`.
    dir: i32,
    swell: i32,
    /// What the clients were told. None once loaded: the world has saved the last one's.
    told: Option<Swell>,
}

impl Default for Fuse {
    fn default() -> Self {
        Self { dir: -1, swell: 0, told: None }
    }
}

/// How a baby creeper swells, as its clients know it: `at` ticks at game time `since`, changing
/// by `dir` a tick up to `max` (`maxSwell`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swell {
    at: i32,
    dir: i32,
    since: i64,
    max: i32,
}

impl Default for Swell {
    fn default() -> Self {
        Self { at: 0, dir: -1, since: 0, max: 30 }
    }
}

impl Swell {
    fn ticks(&self, now: i64) -> i32 {
        let passed = (now - self.since).clamp(0, 1 << 20) as i32;
        (self.at + self.dir * passed).clamp(0, self.max.max(0))
    }

    /// `Creeper.getSwelling`.
    pub fn swelling(&self, now: i64, partial: f32) -> f32 {
        let (old, new) = (self.ticks(now - 1) as f32, self.ticks(now) as f32);
        // A fuse of two ticks divides by zero in vanilla.
        (old + (new - old) * partial) / (self.max - 2).max(1) as f32
    }

    fn save(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("at".into(), Tag::Int(self.at));
        c.insert("dir".into(), Tag::Int(self.dir));
        c.insert("since".into(), Tag::Long(self.since));
        c.insert("max".into(), Tag::Int(self.max));
        c
    }

    fn load(c: &Compound) -> Self {
        let int = |key: &str, default| if let Some(Tag::Int(v)) = c.get(&key.into()) { *v } else { default };
        let since = if let Some(Tag::Long(v)) = c.get(&"since".into()) { *v } else { 0 };
        Self { at: int("at", 0), dir: int("dir", -1).clamp(-1, 1), since, max: int("max", 30) }
    }
}

fn copy(c: &Compound) -> Result<Compound, AttachmentError> {
    Ok(c.clone())
}

/// A baby creeper's [`Swell`], synced to the clients.
static SWELL: AttachmentType<Compound> = AttachmentType {
    namespace: "mekanismadditions",
    name: "baby_creeper_swell",
    default: Compound::new,
    codec: Some(AttachmentCodec { encode: copy, decode: copy }),
    copy_on_death: false,
    sync: true,
};

static FUSES: Mutex<BTreeMap<u32, Fuse>> = Mutex::new(BTreeMap::new());

/// `SwellGoal.canUse` and `tick`: the new `swellDir`. `target` is the square of how far the
/// target is and whether the creeper sees it.
fn swell_dir(dir: i32, target: Option<(f64, bool)>) -> i32 {
    if dir <= 0 && !target.is_some_and(|(far, _)| far < 9.0) {
        return dir;
    }
    if target.is_some_and(|(far, sees)| far <= 49.0 && sees) { 1 } else { -1 }
}

/// `entity_tick_listened`: whether a baby creeper is loaded.
pub fn ticks_wanted() -> bool {
    !FUSES.lock().unwrap().is_empty()
}

/// `entity_leave_level`.
pub fn left(entity: u32) {
    FUSES.lock().unwrap().remove(&entity);
}

/// `entity_tick_post`: `Creeper.tick`'s fuse, told to the clients when it turns.
pub fn ticked(host: &mut dyn ServerHost, event: &mod_api::EntityTickPostEvent<'_>) {
    if event.kind != CREEPER {
        return;
    }
    let Some(mut fuse) = FUSES.lock().unwrap().get(&event.entity).copied() else { return };
    let Some(creeper) = host.entity(event.entity) else { return };
    let Some(now) = host.level(event.dimension).and_then(|l| l.game_time(&*host)) else { return };
    if creeper.is_alive(&*host) != Some(true) {
        return;
    }
    let target = host.mob(creeper).and_then(|m| m.target(&*host)).map(|t| t.entity()).filter(|t| t.is_alive(&*host) == Some(true));
    let target = target.and_then(|t| {
        let far = creeper.distance_to_sqr(&*host, t.position(&*host)?)?;
        let sees = far <= 49.0 && host.living(creeper)?.has_line_of_sight(&*host, t)?;
        Some((far, sees))
    });
    let Some(nbt) = creeper.nbt(host) else { return };
    let ignited = matches!(nbt.get(&"ignited".into()), Some(Tag::Byte(b)) if *b != 0);
    let max = if let Some(Tag::Short(v)) = nbt.get(&"Fuse".into()) { i32::from(*v) } else { 30 };
    fuse.dir = if ignited { 1 } else { swell_dir(fuse.dir, target) };
    fuse.swell = (fuse.swell + fuse.dir).clamp(0, max.max(0));
    if fuse.told.is_none_or(|t| t.max != max || t.ticks(now) != fuse.swell) {
        let swell = Swell { at: fuse.swell, dir: fuse.dir, since: now, max };
        fuse.told = Some(swell);
        let _ = SWELL.set(host.attachments(), Holder::Entity(event.entity), swell.save());
    }
    if let Some(kept) = FUSES.lock().unwrap().get_mut(&event.entity) {
        *kept = fuse;
    }
}

/// Every baby creeper's swelling this client was told of.
pub fn swells(host: &dyn Host) -> Vec<(u32, Swell)> {
    let Ok(rows) = host.query(&SWELL) else { return vec![] };
    let known = rows.iter().filter_map(Result::ok).filter_map(|row| match row.holder {
        AttachmentHolder::Entity(e) => Some((e.id(), Swell::load(row.value))),
        _ => None,
    });
    known.collect()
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

/// `potential_spawns`: a baby's entry for each of its parent's, where no blacklist forbids it.
pub fn potential_spawns(host: &dyn Host, event: &mut mod_api::PotentialSpawnsEvent<'_>) {
    if event.category == "monster" {
        let barred = barred(host, event.dimension, event.pos, event.entries);
        add_spawns(&config(), barred, event.category, event.entries);
    }
}

/// Which babies the biome or the structure whose list this is forbids. A structure's own list
/// stands in for the biome's (`ChunkGenerator.getMobsAt`), so the biome counts only while the
/// list has its spawners.
fn barred(host: &dyn Host, dimension: &str, pos: [i32; 3], entries: &[SpawnEntry]) -> [bool; 7] {
    let lists = BLACKLISTS.lock().unwrap();
    let mut out = [false; 7];
    if lists.biomes.iter().chain(&lists.structures).all(BTreeSet::is_empty) {
        return out;
    }
    let Some(level) = host.level(dimension) else { return out };
    let Some(biome) = level.biome_at(host, pos) else { return out };
    let own = level.biome_spawners(host, &biome).unwrap_or_default().into_iter().find(|s| s.category == "monster").map(|s| s.entries).unwrap_or_default();
    if same_parents(&own, entries) {
        return std::array::from_fn(|i| lists.biomes[i].contains(&biome));
    }
    for at in level.structures_at(host, pos).unwrap_or_default() {
        for (i, barred) in out.iter_mut().enumerate() {
            *barred |= lists.structures[i].contains(&at.structure);
        }
    }
    out
}

/// Whether two lists spawn the babies' parents alike.
fn same_parents(a: &[SpawnEntry], b: &[SpawnEntry]) -> bool {
    let parents = |list: &[SpawnEntry]| -> Vec<(String, u32, u32, u32)> {
        list.iter().filter(|e| BABIES.iter().any(|(parent, _)| *parent == e.entity)).map(|e| (e.entity.clone(), e.weight, e.min, e.max)).collect()
    };
    parents(a) == parents(b)
}

/// `SpawnConfig.getSpawnersToAdd`, without the `barred` babies.
fn add_spawns(config: &Config, barred: [bool; 7], category: &str, entries: &mut Vec<SpawnEntry>) {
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
        if spawn.enabled && !barred[which] && entry.weight > 0 && entry.max > 0 {
            entries.push(entry);
        }
    }
}

const SKELETON: &str = "mekanismadditions:baby_skeleton";
const STRAY: &str = "mekanismadditions:baby_stray";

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

/// Whether this conversion is a freezing baby skeleton's.
fn freezing(kind: &str, outcome: &str) -> bool {
    kind == SKELETON && outcome == "minecraft:stray"
}

/// `EntityBabySkeleton`'s `freezingTracker.convertsTo`: true when the mob about to convert is a
/// baby skeleton, which becomes a baby stray instead of a grown one.
///
/// The freezing itself is the game's, as the baby's template is the skeleton: 140 ticks in powder
/// snow and 300 more of shaking, whatever it wears, both saved with it. Adapted: a mod can't
/// change the outcome, so that conversion is cancelled and the baby stray summoned with the
/// skeleton's gear.
pub fn converting(host: &mut dyn ServerHost, event: &mod_api::LivingConversionPreEvent<'_>) -> bool {
    if !freezing(event.kind, event.outcome) {
        return false;
    }
    let dimension = host.dimension().to_string();
    if let (Some(level), Some(skeleton)) = (host.level(&dimension), host.entity(event.entity)) {
        let _ = become_stray(host, level, &dimension, skeleton);
    }
    true
}

fn become_stray(host: &mut dyn ServerHost, level: mod_api::LevelRef, dimension: &str, skeleton: mod_api::EntityRef) -> Option<u32> {
    let (nbt, at) = (skeleton.nbt(host)?, skeleton.position(&*host)?);
    let mut kept = Compound::new();
    for key in KEPT {
        if let Some(value) = nbt.get(&key.into()) {
            kept.insert(key.into(), value.clone());
        }
    }
    let stray = host.summon(dimension, STRAY, at, kept)?;
    let silent = skeleton.is_silent(&*host) == Some(true);
    skeleton.discard(host);
    if !silent {
        // `SoundEvents.SKELETON_CONVERTED_TO_STRAY`.
        level.level_event(host, 1048, at.map(|v| v.floor() as i32), 0);
    }
    Some(stray)
}

/// The game test `additions/baby_freezes`: a baby skeleton with a bow and a name at `at` becomes
/// a baby stray that has both, and is gone.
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
    if kind.as_deref() == Some(STRAY) && bow && named && !left { Ok(()) } else { Err(format!("became {kind:?}, bow {bow}, name {named}, skeleton left {left}")) }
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
        add_spawns(&DEFAULTS, [false; 7], "monster", &mut entries);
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
        add_spawns(&DEFAULTS, [false; 7], "creature", &mut entries);
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn a_blacklisted_baby_does_not_spawn() {
        let mut entries = vec![entry("minecraft:creeper", 100, 4, 4), entry("minecraft:skeleton", 100, 4, 4)];
        let barred = std::array::from_fn(|i| BABIES[i].1 == CREEPER);
        add_spawns(&DEFAULTS, barred, "monster", &mut entries);
        assert_eq!(entries[2..].iter().map(|e| e.entity.as_str()).collect::<Vec<_>>(), [SKELETON]);
    }

    #[test]
    fn a_structures_list_is_told_from_its_biomes() {
        let nether = [entry("minecraft:enderman", 1, 4, 4), entry("minecraft:ghast", 50, 4, 4)];
        let fortress = [entry("minecraft:blaze", 10, 2, 3), entry("minecraft:wither_skeleton", 8, 5, 5)];
        // Another mod's zombie doesn't matter.
        let more = [entry("minecraft:zombie", 5, 1, 1), entry("minecraft:enderman", 1, 4, 4)];
        assert!(same_parents(&nether, &more) && !same_parents(&nether, &fortress));
    }

    #[test]
    fn only_a_baby_skeletons_freezing_is_taken_over() {
        assert!(freezing(SKELETON, "minecraft:stray"));
        assert!(!freezing("minecraft:skeleton", "minecraft:stray") && !freezing(SKELETON, "minecraft:zombie"));
    }

    #[test]
    fn settings_are_mekanisms_and_change_the_spawns() {
        assert_eq!(parse(|_| None), DEFAULTS);
        let specs = specs();
        assert_eq!(specs.len(), 1 + 7 * 5 + 4);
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
        add_spawns(&config, [false; 7], "monster", &mut entries);
        let added: Vec<_> = entries[2..].iter().map(|e| (e.entity.as_str(), e.weight, e.min, e.max)).collect();
        assert_eq!(added, [("mekanismadditions:baby_skeleton", 50, 10, 20)]);
    }

    #[test]
    fn babies_cost_their_parents_share() {
        let cost = |config: &Config| -> Vec<(String, f64, f64)> {
            costs(config)
                .into_iter()
                .map(|(path, m)| {
                    assert_eq!(m.check(), Ok(()));
                    let BiomeModifierOperation::AddSpawnCosts { energy_budget, charge, .. } = m.operation else { panic!("{path} is no cost") };
                    (path, charge, energy_budget)
                })
                .collect()
        };
        let row = |path: &str, charge, budget| (path.to_owned(), charge, budget);
        assert_eq!(
            cost(&DEFAULTS),
            [row("baby_enderman_cost_soul_sand_valley", 0.7, 0.15), row("baby_enderman_cost_warped_forest", 1.0, 0.12), row("baby_skeleton_cost_soul_sand_valley", 0.7, 0.15)]
        );
        let config = parse(|key| match key {
            "baby_enderman_spawn_cost_per_entity_percentage" => Some("2".into()),
            "baby_enderman_max_spawn_cost_percentage" => Some("0.5".into()),
            _ => None,
        });
        assert_eq!(cost(&config)[1..], [row("baby_enderman_cost_warped_forest", 2.0, 0.06), row("baby_skeleton_cost_soul_sand_valley", 0.7, 0.15)]);
    }

    #[test]
    fn only_the_archers_have_weaker_arrows() {
        let archers = BABIES.iter().filter(|(_, baby)| is_archer(baby)).count();
        assert_eq!(archers, 4);
        assert!(!is_archer("minecraft:skeleton") && !is_archer("mekanismadditions:baby_wither_skeleton"));
    }

    #[test]
    fn a_creeper_swells_near_its_target_until_it_is_far_or_hidden() {
        assert_eq!(swell_dir(-1, None), -1);
        assert_eq!(swell_dir(-1, Some((9.0, true))), -1, "not within three blocks");
        assert_eq!(swell_dir(-1, Some((8.9, true))), 1);
        assert_eq!(swell_dir(1, Some((49.0, true))), 1, "goes on up to seven blocks");
        assert_eq!((swell_dir(1, Some((49.1, true))), swell_dir(1, Some((4.0, false))), swell_dir(1, None)), (-1, -1, -1));
    }

    #[test]
    fn clients_carry_a_swelling_on() {
        let up = Swell { at: 1, dir: 1, since: 100, max: 30 };
        assert_eq!((up.ticks(100), up.ticks(110), up.ticks(500)), (1, 11, 30));
        assert_eq!(up.swelling(110, 0.5), 10.5 / 28.0);
        let down = Swell { at: 5, dir: -1, since: 100, max: 30 };
        assert_eq!((down.ticks(103), down.ticks(200)), (2, 0));
        assert_eq!(Swell::load(&up.save()), up);
        assert_eq!(Swell::load(&Compound::new()), Swell::default());
        assert_eq!(Swell::default().swelling(1000, 0.3), 0.0);
    }
}
