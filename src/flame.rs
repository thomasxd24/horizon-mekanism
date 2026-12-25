//! The flamethrower's flame (`EntityFlame`, `RenderFlame`, `FlameModel`).
//!
//! A general entity type of the port's (`mekanism:flame`): each tick of use
//! shoots one from beside the hand, flying 0.5 blocks a tick (plus the shooter's own motion)
//! straight on for 80 ticks. It ends on the first entity or block in its way:
//!
//! - an entity takes 10 damage and burns 5 s; in Heat mode a dropped stack over 5 s old smelts,
//!   or burns when nothing comes of it;
//! - a block smelts in Heat mode (into its block, or dropping its item); in Inferno mode it
//!   lights (campfire, candle), or catches fire on the side hit, or TNT goes off;
//! - a fluid puts it out.
//!
//! In every mode the block hit first reacts as to any projectile (`BlockState.onProjectileHit`):
//! targets, bells, chorus flowers, decorated pots, big dripleaves and amethyst. The flame itself
//! isn't on fire, so TNT, campfires and candles leave that to Inferno.
//!
//! Its mode, its shooter and its motion are its attachment, saved with it.
//!
//! Adapted: Horizon doesn't move a mod's general entity, so the entity itself stays where it was
//! shot; the server ([`tick`]) and the client ([`draw`]) each work out from its motion where the
//! flame is. A target's and a dripleaf's ticks are kept here ([`tick_resets`]), as the API can't
//! schedule one from an entity's tick. A target hit counts for vanilla's own `target_hit`
//! advancement ([`bullseye`]); the API fires no vanilla trigger for others.

// The tick's helpers serve the native build's entity part only.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use crate::weapons::{Mode, look};
use mod_api::{
    AttachmentCodec, AttachmentError, AttachmentQueries, AttachmentType, BlockFace, ClipBlock, ClipFluid, Compound, EntityRef, EntitySpawn, Hand, Holder, Host, Identifier, ItemStack, LevelRef, MainHand, ModelRef, PlayerRef, RecipeInput,
    BlockKey, BlockState, BlockUpdateFlags, GameEventContext, RandomSource, Registrar, ServerHost, SoundSource, SpawnBody, StatType, Tag,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

pub const ENTITY: &str = "mekanism:flame";
/// `EntityFlame.LIFESPAN`, in ticks.
pub const LIFESPAN: i32 = 80;
/// `EntityFlame.DAMAGE`.
const DAMAGE: f32 = 10.0;
/// `shootFromRotation`'s power (blocks a tick) and inaccuracy.
const POWER: f64 = 0.5;
const INACCURACY: f64 = 0.0172275;
/// `EntityFlame`'s width and height.
const SIZE: f64 = 0.5;
const EYE_HEIGHT: f64 = 0.13;
/// How old a dropped stack must be to smelt or burn in Heat mode.
const ITEM_AGE: i32 = 100;
const EXTINGUISH: &str = "minecraft:block.fire.extinguish";

static SMOKE: OnceLock<mod_api::ParticleKey> = OnceLock::new();

fn encode(c: &Compound) -> Result<Compound, AttachmentError> {
    Ok(c.clone())
}

fn decode(c: &Compound) -> Result<Compound, AttachmentError> {
    Ok(c.clone())
}

/// A flame's [`Flame`].
static STATE: AttachmentType<Compound> = AttachmentType {
    namespace: "mekanism",
    name: "flame",
    default: Compound::new,
    codec: Some(AttachmentCodec { encode, decode }),
    copy_on_death: false,
    sync: true,
};

/// The tick count at which a dropped stack was last smelted (`smeltItem` sets its `tickCount`
/// back to 0). Not saved, as `tickCount` isn't.
static SMELTED_AT: AttachmentType<i32> = AttachmentType {
    namespace: "mekanism",
    name: "flame_smelted_at",
    default: || 0,
    codec: None,
    copy_on_death: false,
    sync: false,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flame {
    pub mode: Mode,
    pub owner: Option<u128>,
    /// `Projectile.leftOwner`: once out of its shooter's way, it can hit them too.
    pub left_owner: bool,
    pub motion: [f64; 3],
    /// The game time it was shot at.
    pub born: i64,
}

impl Flame {
    fn write(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("mode".into(), Tag::String(self.mode.name().into()));
        if let Some(u) = self.owner {
            c.insert("owner".into(), Tag::LongArray(vec![(u >> 64) as i64, u as i64]));
        }
        c.insert("left_owner".into(), Tag::Byte(i8::from(self.left_owner)));
        c.insert("motion".into(), Tag::LongArray(self.motion.iter().map(|v| v.to_bits() as i64).collect()));
        c.insert("born".into(), Tag::Long(self.born));
        c
    }

    /// None for a flame with no state (`/summon`): it has nowhere to go.
    fn read(c: &Compound) -> Option<Self> {
        let Some(Tag::LongArray(m)) = c.get(&"motion".into()) else { return None };
        let motion: Vec<f64> = m.iter().map(|v| f64::from_bits(*v as u64)).collect();
        Some(Self {
            mode: match c.get(&"mode".into()) {
                Some(Tag::String(s)) => Mode::parse(&s.to_string_lossy()),
                _ => Mode::Combat,
            },
            owner: match c.get(&"owner".into()) {
                Some(Tag::LongArray(u)) if u.len() == 2 => Some((u128::from(u[0] as u64) << 64) | u128::from(u[1] as u64)),
                _ => None,
            },
            left_owner: matches!(c.get(&"left_owner".into()), Some(Tag::Byte(1))),
            born: match c.get(&"born".into()) {
                Some(Tag::Long(t)) => *t,
                _ => 0,
            },
            motion: motion.try_into().ok().filter(|m: &[f64; 3]| m.iter().all(|v| v.is_finite()))?,
        })
    }
}

/// `Vec3.yRot`.
fn y_rot(v: [f64; 3], angle: f64) -> [f64; 3] {
    let (s, c) = angle.sin_cos();
    [v[0] * c + v[2] * s, v[1], v[2] * c - v[0] * s]
}

/// The yaw and pitch `Projectile.shoot` gives a projectile moving along `m` (pitch up positive).
fn facing(m: [f64; 3]) -> [f32; 2] {
    [m[0].atan2(m[2]).to_degrees() as f32, m[1].atan2(m[0].hypot(m[2])).to_degrees() as f32]
}

/// `AABB.clip`: how far along `from`-`to` (0 to 1) the segment enters the box; none when it
/// starts inside.
fn enters(min: [f64; 3], max: [f64; 3], from: [f64; 3], to: [f64; 3]) -> Option<f64> {
    let (mut near, mut far) = (f64::NEG_INFINITY, f64::INFINITY);
    for i in 0..3 {
        let d = to[i] - from[i];
        if d.abs() < 1e-7 {
            if from[i] < min[i] || from[i] > max[i] {
                return None;
            }
            continue;
        }
        let (a, b) = ((min[i] - from[i]) / d, (max[i] - from[i]) / d);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    (near <= far && near > 0.0 && near < 1.0).then_some(near)
}

/// `ProjectileUtil.computeMargin`: how much wider than their box things are to hit.
fn margin(age: i32) -> f64 {
    (f64::from(age - 2) / 20.0).clamp(0.0, 0.3)
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}

fn along(at: [f64; 3], motion: [f64; 3], ticks: f64) -> [f64; 3] {
    std::array::from_fn(|i| at[i] + motion[i] * ticks)
}

fn block_of(at: [f64; 3]) -> [i32; 3] {
    at.map(|v| v.floor() as i32)
}

/// `EntityFlame.create`: one tick's flame from `player`'s hand.
pub fn shoot(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand, mode: Mode) {
    let me = player.entity();
    let (Some(eye), Some(rotation), Some(level)) = (me.eye_position(&*host), me.rotation(&*host), player.level(&*host)) else { return };
    let from = add(eye, [0.0, -0.1, 0.0]);
    let right = (me.main_arm(&*host) != Some(MainHand::Left)) == (hand == Hand::Main);
    let dir = look(rotation);
    let angle = 10_f64.to_radians();
    let at = add(from, y_rot(dir, if right { -angle } else { angle }));
    // `Projectile.shoot`: a triangular spread on each axis; the shooter's motion comes on top
    // (`shootFromRotation`), after the flame has its rotation.
    let spread = level.with_random(host, |r| std::array::from_fn::<f64, 3, _>(|_| INACCURACY * (r.next_double() - r.next_double()))).unwrap_or([0.0; 3]);
    let shot = add(dir, spread).map(|v| v * POWER);
    let mut own = me.velocity(&*host).unwrap_or([0.0; 3]);
    if me.on_ground(&*host) == Some(true) {
        own[1] = 0.0;
    }
    let flame = Flame { mode, owner: me.uuid(host), left_owner: false, motion: add(shot, own), born: level.game_time(&*host).unwrap_or(0) };
    // Not through a wall one block thick: what is between the eye and the start is hit at once.
    if let Some(hit) = level.clip(&*host, from, at, ClipBlock::Collider, ClipFluid::None).filter(|h| !h.miss) {
        hit_block(host, level, &flame, at, None, &hit);
        return;
    }
    let _ = spawn(host, level, at, facing(shot), &flame);
}

pub fn spawn(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3], rotation: [f32; 2], flame: &Flame) -> Option<EntityRef> {
    let mut how = EntitySpawn::new(SpawnBody::General);
    how.velocity = flame.motion;
    how.rotation = Some(rotation);
    let e = level.spawn_entity(host, ENTITY, at, &how)?;
    if STATE.set(host.attachments(), Holder::Entity(e.id()), flame.write()).is_err() {
        let _ = e.discard(host);
        return None;
    }
    Some(e)
}

/// `EntityFlame.tick`, `age` ticks after it was shot. Horizon never moves an entity of a mod's type
/// (`move_self` refuses it), so the entity stays where it was shot and the flame is `age - 1` steps
/// of its motion further, for the server here and for the client in [`draw`].
pub fn tick(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef, age: i32) {
    let saved = STATE.get_existing(host.attachments(), Holder::Entity(e.id())).ok().flatten();
    let (Some(mut flame), Some(at)) = (saved.as_ref().and_then(Flame::read), e.position(&*host)) else {
        let _ = e.discard(host);
        return;
    };
    let at = along(at, flame.motion, f64::from(age - 1));
    if age > LIFESPAN {
        let _ = e.discard(host);
        return;
    }
    let owner = flame.owner.and_then(|u| level.entity_by_uuid(&*host, mod_api::EntityUuid(u)));
    // `Projectile.tick`: heard once, from its shooter.
    if age == 1 {
        let _ = level.game_event(host, "minecraft:projectile_shoot", at, GameEventContext { source_entity: owner, affected_state: None });
    }
    // The box it sweeps this tick, a block wider all round (`expandTowards`, `inflate`).
    let half = SIZE / 2.0;
    let low = [at[0] - half, at[1], at[2] - half];
    let high = [at[0] + half, at[1] + SIZE, at[2] + half];
    let min = std::array::from_fn(|i| low[i] + flame.motion[i].min(0.0) - 1.0);
    let max = std::array::from_fn(|i| high[i] + flame.motion[i].max(0.0) + 1.0);
    if !flame.left_owner && owner.is_none_or(|o| out_of_the_way(&*host, o, min, max)) {
        flame.left_owner = true;
        let _ = STATE.set(host.attachments(), Holder::Entity(e.id()), flame.write());
    }
    let mut to = add(at, flame.motion);
    let mut block = level.clip(&*host, at, to, ClipBlock::Collider, ClipFluid::Any).filter(|h| !h.miss);
    if let Some(hit) = &block {
        to = hit.location;
    }
    if let Some(target) = first_entity(&*host, level, e, &flame, owner, (at, to), (min, max), margin(age)) {
        let shooter = owner.and_then(|o| player_of(host, o));
        let victim = player_of(host, target);
        let spared = matches!((shooter, victim), (Some(s), Some(v)) if s.can_harm(&*host, v) == Some(false));
        let invulnerable = victim.and_then(|v| v.abilities(&*host)).is_some_and(|a| a.invulnerable);
        // It flies through a player it can't harm, and through the block behind them.
        block = None;
        if !spared {
            if !invulnerable {
                hit_entity(host, level, &flame, e, owner, target);
            }
            // `Projectile.onHit`, also for one it does nothing to.
            let place = target.position(&*host).unwrap_or(at);
            let _ = level.game_event(host, "minecraft:projectile_land", place, GameEventContext { source_entity: Some(e), affected_state: None });
            if !invulnerable {
                let _ = e.discard(host);
                return;
            }
        }
    }
    if let Some(hit) = block {
        hit_block(host, level, &flame, at, Some(e), &hit);
        let _ = e.discard(host);
    }
}

fn player_of(host: &mut dyn ServerHost, e: EntityRef) -> Option<PlayerRef> {
    let uuid = e.uuid(host)?;
    host.player(uuid)
}

/// `Projectile.checkLeftOwner`: neither its shooter nor who rides with them is in the box.
fn out_of_the_way(host: &dyn Host, owner: EntityRef, min: [f64; 3], max: [f64; 3]) -> bool {
    let root = owner.root_vehicle(host).unwrap_or(owner);
    let mut all = root.indirect_passengers(host).unwrap_or_default();
    all.push(root);
    !all.iter().any(|e| e.bounding_box(host).is_some_and(|[a, b]| (0..3).all(|i| a[i] < max[i] && b[i] > min[i])))
}

/// `Entity.isPickable`, for what isn't a living entity.
fn pickable(kind: &str) -> bool {
    let name = kind.strip_prefix("minecraft:").unwrap_or(kind);
    name.ends_with("_boat")
        || name.ends_with("_raft")
        || name.ends_with("minecart")
        || name.ends_with("fireball")
        || matches!(name, "armor_stand" | "item_frame" | "glow_item_frame" | "painting" | "leash_knot" | "end_crystal" | "shulker_bullet" | "tnt" | "falling_block" | "interaction")
}

/// The nearest entity the flame meets from `path.0` to `path.1` (`getEntityHitResult`): dropped
/// items, and what a projectile can hit (`canHitEntity`).
#[allow(clippy::too_many_arguments)]
fn first_entity(host: &dyn Host, level: LevelRef, me: EntityRef, flame: &Flame, owner: Option<EntityRef>, path: ([f64; 3], [f64; 3]), area: ([f64; 3], [f64; 3]), margin: f64) -> Option<EntityRef> {
    let mut first: Option<(f64, EntityRef)> = None;
    for e in level.entities_in(host, area.0, area.1).unwrap_or_default() {
        if e == me || e.is_alive(host) == Some(false) {
            continue;
        }
        let Some([min, max]) = e.bounding_box(host) else { continue };
        let Some(t) = enters(min.map(|v| v - margin), max.map(|v| v + margin), path.0, path.1) else { continue };
        if first.is_some_and(|(best, _)| best <= t) {
            continue;
        }
        let kind = e.kind(host).map(|k| k.id(host).to_string()).unwrap_or_default();
        let hits = kind == "minecraft:item" || {
            let own = !flame.left_owner && owner.is_some_and(|o| o == e || o.is_passenger_of_same_vehicle(host, e) == Some(true));
            !own && (host.living(e).is_some() || pickable(&kind)) && e.spectator(host) != Some(true)
        };
        if hits {
            first = Some((t, e));
        }
    }
    first.map(|(_, e)| e)
}

/// `EntityFlame.onHitEntity`, past its checks on players.
fn hit_entity(host: &mut dyn ServerHost, level: LevelRef, flame: &Flame, e: EntityRef, owner: Option<EntityRef>, target: EntityRef) {
    if target.fire_immune(&*host) == Some(true) {
        return;
    }
    let is_item = host.item_entity(target).is_some();
    if is_item && flame.mode == Mode::Heat {
        let ticks = target.tick_count(&*host).unwrap_or(0);
        let since = SMELTED_AT.get_existing(host.attachments(), Holder::Entity(target.id())).ok().flatten().unwrap_or(0);
        if ticks - since <= ITEM_AGE {
            return;
        }
        if smelt_item(host, level, target) {
            let _ = SMELTED_AT.set(host.attachments(), Holder::Entity(target.id()), ticks);
            if let Some(at) = target.position(&*host) {
                smoke(host, level, block_of(at), 1);
            }
            let _ = e.play_sound(host, EXTINGUISH, 1.0, 1.0);
            return;
        }
    }
    // `burn`: 10 flamethrower damage, then 5 s on fire.
    if (!is_item || crate::config::gear::FLAMETHROWER_DESTROY_ITEMS.get()) && target.hurt(host, "mekanism:flamethrower", DAMAGE, Some(e), owner) == Some(true) {
        target.set_remaining_fire_ticks(host, 100);
    }
}

/// `EntityFlame.onHitBlock`; `at` is where the flame is, `e` none before it is in the world.
fn hit_block(host: &mut dyn ServerHost, level: LevelRef, flame: &Flame, at: [f64; 3], e: Option<EntityRef>, hit: &mod_api::ClipHit) {
    let pos = hit.block;
    let shooter = flame.owner.and_then(|u| host.player(u));
    projectile_hit(host, level, shooter, e, hit);
    // `Projectile.onHit`.
    let context = GameEventContext { source_entity: e, affected_state: level.block_state(&*host, pos) };
    let _ = level.game_event(host, "minecraft:projectile_land", pos.map(|v| f64::from(v) + 0.5), context);
    if level.fluid_state(&*host, pos).is_some_and(|f| !f.is_empty()) {
        smoke(host, level, block_of(at), 1);
        match e {
            Some(e) => {
                let _ = e.play_sound(host, EXTINGUISH, 1.0, 1.0);
            }
            None => {
                let _ = level.play_sound(host, EXTINGUISH, at, mod_api::SoundSource::Neutral, 1.0, 1.0);
            }
        }
        return;
    }
    // `aestheticWorldDamage`: off, the flame changes no block.
    if !crate::settings::server_bool(&*host, crate::settings::WORLD_DAMAGE, true) {
        return;
    }
    match flame.mode {
        Mode::Combat => {}
        Mode::Heat => {
            if let Some(player) = shooter {
                smelt_block(host, level, pos, hit.face, player);
            }
        }
        Mode::Inferno => set_alight(host, level, pos, hit.face, shooter),
    }
}

/// A block tick a hit is owed (`Level.scheduleTick`).
struct Reset {
    dimension: String,
    pos: [i32; 3],
    block: BlockKey,
    due: i64,
}

static RESETS: Mutex<Vec<Reset>> = Mutex::new(Vec::new());

/// Ticks the block at `pos` in `delay` ticks, unless it already waits for one.
fn schedule(host: &dyn Host, level: LevelRef, pos: [i32; 3], block: BlockKey, delay: i64) {
    let dimension = host.dimension().to_owned();
    let due = level.game_time(host).unwrap_or(0) + delay;
    let mut resets = RESETS.lock().unwrap_or_else(|e| e.into_inner());
    if !resets.iter().any(|r| r.pos == pos && r.block == block && r.dimension == dimension) {
        resets.push(Reset { dimension, pos, block, due });
    }
}

/// `level_tick_post`: the ticks due in `level`. One in an unloaded chunk waits for it.
pub fn tick_resets(host: &mut dyn ServerHost, level: LevelRef) {
    let now = level.game_time(&*host).unwrap_or(0);
    run_resets(host, level, |due| due <= now);
}

/// `server_stopping`: what is still owed happens now, as it isn't saved.
pub fn settle_resets(host: &mut dyn ServerHost) {
    if let Some(level) = host.level(host.dimension()) {
        run_resets(host, level, |_| true);
    }
    RESETS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

fn run_resets(host: &mut dyn ServerHost, level: LevelRef, is_due: impl Fn(i64) -> bool) {
    if RESETS.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return;
    }
    let dimension = host.dimension().to_owned();
    if host.level(&dimension) != Some(level) {
        return;
    }
    let mut ready = vec![];
    RESETS.lock().unwrap_or_else(|e| e.into_inner()).retain(|r| {
        if r.dimension != dimension || !is_due(r.due) {
            return true;
        }
        let Some(state) = level.block_state(&*host, r.pos) else { return true };
        if state.block() == r.block {
            ready.push(r.pos);
        }
        false
    });
    // The lock is free again: a tick may set off anything.
    for pos in ready {
        let _ = level.block_tick(host, pos);
    }
}

/// Property `key` of a state's text (`minecraft:bell[attachment=floor,facing=north]`).
fn property<'a>(state: &'a str, key: &str) -> Option<&'a str> {
    let (_, all) = state.strip_suffix(']')?.split_once('[')?;
    all.split(',').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v)
}

/// The state's text with property `key` at `value`; none without that property.
fn with_property(state: &str, key: &str, value: &str) -> Option<String> {
    property(state, key)?;
    let (block, all) = state.strip_suffix(']')?.split_once('[')?;
    let all: Vec<String> = all.split(',').map(|p| if p.split_once('=').is_some_and(|(k, _)| k == key) { format!("{key}={value}") } else { p.to_owned() }).collect();
    Some(format!("{block}[{}]", all.join(",")))
}

/// `minecraft:adventure/bullseye`: the middle of a target from at least 30 blocks away on the level.
fn bullseye(power: i32, shooter: Option<[f64; 3]>, at: [f64; 3]) -> bool {
    power == 15 && shooter.is_some_and(|s| (s[0] - at[0]).hypot(s[2] - at[2]) >= 30.0)
}

/// `TargetBlock.getRedstoneStrength`: by how near the middle of `face` the hit is.
fn target_power(face: BlockFace, at: [f64; 3]) -> i32 {
    let [x, y, z] = at.map(|v| (v - v.floor() - 0.5).abs());
    let off = match face {
        BlockFace::Down | BlockFace::Up => x.max(z),
        BlockFace::North | BlockFace::South => x.max(y),
        _ => y.max(z),
    };
    ((15.0 * ((0.5 - off) / 0.5).clamp(0.0, 1.0)).ceil() as i32).max(1)
}

/// `BellBlock.isProperHit`; `y` is how high in its block the bell is hit.
fn rings(state: &str, face: BlockFace, y: f64) -> bool {
    let hit_z = match face {
        BlockFace::North | BlockFace::South => true,
        BlockFace::West | BlockFace::East => false,
        _ => return false,
    };
    if y > f64::from(0.8124_f32) {
        return false;
    }
    let along_z = matches!(property(state, "facing"), Some("north" | "south"));
    match property(state, "attachment") {
        Some("floor") => along_z == hit_z,
        Some("single_wall" | "double_wall") => along_z != hit_z,
        Some("ceiling") => true,
        _ => false,
    }
}

/// `Direction.get3DDataValue`.
fn face_index(face: BlockFace) -> i32 {
    match face {
        BlockFace::Down => 0,
        BlockFace::Up => 1,
        BlockFace::North => 2,
        BlockFace::South => 3,
        BlockFace::West => 4,
        _ => 5,
    }
}

/// `Projectile.mayInteract` and `mayBreak` (a flame is one of `#impact_projectiles`).
fn may_shatter(host: &dyn Host, level: LevelRef, shooter: Option<PlayerRef>, pos: [i32; 3]) -> bool {
    matches!(level.game_rule(host, "minecraft:projectiles_can_break_blocks"), Ok(Some(mod_api::GameRuleValue::Bool(true)))) && shooter.is_none_or(|p| p.may_interact(host, pos) != Some(false))
}

/// `Projectile.onHitBlock`: what the block hit does about any projectile
/// (`BlockState.onProjectileHit`).
fn projectile_hit(host: &mut dyn ServerHost, level: LevelRef, shooter: Option<PlayerRef>, e: Option<EntityRef>, hit: &mod_api::ClipHit) {
    let pos = hit.block;
    let Some(state) = level.block_state(&*host, pos) else { return };
    let id = state.block().id(&*host).to_string();
    let middle = pos.map(|v| f64::from(v) + 0.5);
    let both = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    match id.as_str() {
        "minecraft:target" => {
            let Some(text) = host.block_state_string(state) else { return };
            // Lit already: it waits for its tick (`hasScheduledTick`).
            if property(&text, "power") == Some("0")
                && let Some(lit) = with_property(&text, "power", &target_power(hit.face, hit.location).to_string()).and_then(|t| host.block_state_id(&t))
            {
                let _ = level.set_block(host, pos, lit, both);
                schedule(&*host, level, pos, state.block(), 8);
            }
            if let Some(p) = shooter {
                let _ = p.award_stat(host, StatType::Custom, "minecraft:target_hit", 1);
                if bullseye(target_power(hit.face, hit.location), p.entity().position(&*host), hit.location)
                    && let Ok(id) = Identifier::parse("minecraft:adventure/bullseye")
                {
                    let _ = p.award_advancement(host, &id, Some("bullseye"));
                }
            }
        }
        "minecraft:bell" => {
            let Some(text) = host.block_state_string(state) else { return };
            if !rings(&text, hit.face, hit.location[1] - f64::from(pos[1])) {
                return;
            }
            let _ = level.block_event(host, pos, state.block(), 1, face_index(hit.face));
            let _ = level.play_sound(host, "minecraft:block.bell.use", middle, SoundSource::Blocks, 2.0, 1.0);
            let _ = level.game_event(host, "minecraft:block_change", middle, GameEventContext { source_entity: shooter.map(|p| p.entity()), affected_state: None });
            if let Some(p) = shooter {
                let _ = p.award_stat(host, StatType::Custom, "minecraft:bell_ring", 1);
            }
        }
        "minecraft:chorus_flower" | "minecraft:decorated_pot" => {
            if !may_shatter(&*host, level, shooter, pos) {
                return;
            }
            // A cracked pot drops its sherds.
            let cracked = host.block_state_string(state).and_then(|t| with_property(&t, "cracked", "true")).and_then(|t| host.block_state_id(&t));
            if let Some(cracked) = cracked {
                let _ = level.set_block(host, pos, cracked, BlockUpdateFlags::INVISIBLE | BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS);
            }
            let _ = level.destroy_block_with_entity(host, pos, true, e, None, false);
        }
        "minecraft:big_dripleaf" => {
            let Some(text) = host.block_state_string(state) else { return };
            let Some(full) = with_property(&text, "tilt", "full").and_then(|t| host.block_state_id(&t)) else { return };
            if full != state {
                let _ = level.set_block(host, pos, full, BlockUpdateFlags::CLIENTS);
                let _ = level.game_event(host, "minecraft:block_change", middle, GameEventContext { source_entity: e, affected_state: None });
            }
            let pitch = level.with_random(host, |r| 0.8 + 0.4 * r.next_double()).unwrap_or(1.0) as f32;
            let _ = level.play_sound(host, "minecraft:block.big_dripleaf.tilt_down", middle, SoundSource::Blocks, 1.0, pitch);
            schedule(&*host, level, pos, state.block(), 100);
        }
        "minecraft:amethyst_block" | "minecraft:budding_amethyst" | "minecraft:amethyst_cluster" | "minecraft:large_amethyst_bud" | "minecraft:medium_amethyst_bud" | "minecraft:small_amethyst_bud" => {
            for sound in ["minecraft:block.amethyst_block.hit", "minecraft:block.amethyst_block.chime"] {
                let pitch = level.with_random(host, |r| 0.5 + 1.2 * r.next_double()).unwrap_or(1.0) as f32;
                let _ = level.play_sound(host, sound, middle, SoundSource::Blocks, 1.0, pitch);
            }
        }
        _ => {}
    }
}

fn face_normal(face: BlockFace) -> [i32; 3] {
    match face {
        BlockFace::Down => [0, -1, 0],
        BlockFace::Up => [0, 1, 0],
        BlockFace::North => [0, 0, -1],
        BlockFace::South => [0, 0, 1],
        BlockFace::West => [-1, 0, 0],
        _ => [1, 0, 0],
    }
}

fn block_id(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> String {
    level.block(host, pos).map(|b| b.id(host).to_string()).unwrap_or_default()
}

fn set_block(host: &mut dyn ServerHost, pos: [i32; 3], what: &str) {
    let dim = host.dimension().to_owned();
    let _ = host.commands().run_command(&format!("execute in {dim} run setblock {} {} {} {what}", pos[0], pos[1], pos[2]));
}

/// Inferno's part of `onHitBlock`: lights the block, sets fire on the side hit, or sets TNT off.
/// Setting TNT off fires no event in Java either.
fn set_alight(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], face: BlockFace, shooter: Option<PlayerRef>) {
    let id = block_id(&*host, level, pos);
    // `FIRESTARTER_LIGHT`: campfires, candles and candle cakes.
    if (id.ends_with("campfire") || id.ends_with("candle") || id.ends_with("candle_cake"))
        && let Some(lit) = lit_state(&*host, level, pos)
        && may_place(host, shooter, pos, face, lit)
        && level.set_block(host, pos, lit, BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS) == Ok(true)
    {
        return;
    }
    let n = face_normal(face);
    let side = add_i(pos, n);
    // `BaseFireBlock.canBePlacedAt`: air, where fire holds or lights a portal.
    if block_id(&*host, level, side).ends_with("air") {
        let below = block_id(&*host, level, add_i(side, [0, -1, 0]));
        let fire = if matches!(below.as_str(), "minecraft:soul_sand" | "minecraft:soul_soil") { "minecraft:soul_fire" } else { "minecraft:fire" };
        let Some(state) = host.block_state_id(fire) else { return };
        if level.can_survive(&*host, side, state) == Ok(true) {
            if may_place(host, shooter, side, face, state) {
                set_block(host, side, fire);
            }
            return;
        }
        let framed = [BlockFace::Down, BlockFace::Up, BlockFace::North, BlockFace::South, BlockFace::West, BlockFace::East].iter().any(|f| block_id(&*host, level, add_i(side, face_normal(*f))) == "minecraft:obsidian");
        if framed && may_place(host, shooter, side, face, state) {
            set_block(host, side, fire);
            // Nothing lit: the frame wasn't one.
            if block_id(&*host, level, side) != fire {
                return;
            }
            set_block(host, side, "minecraft:air");
        }
    }
    // `onCaughtFire` does something for TNT only.
    if id == "minecraft:tnt" || id == crate::obsidian_tnt::ID {
        crate::obsidian_tnt::primed(host, pos);
        let _ = level.remove_block(host, pos, false);
        let dim = host.dimension().to_owned();
        let at = [f64::from(pos[0]) + 0.5, f64::from(pos[1]), f64::from(pos[2]) + 0.5];
        let _ = host.commands().run_command(&format!("execute in {dim} run summon minecraft:tnt {} {} {} {{fuse:80s}}", at[0], at[1], at[2]));
        let _ = level.play_sound(host, "minecraft:entity.tnt.primed", at, mod_api::SoundSource::Blocks, 1.0, 1.0);
    }
}

fn add_i(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}

/// `EventHooks.onBlockPlace`: whether nothing refuses the shooter `state` at `pos`. A flame
/// without a player behind it has nobody to ask for.
fn may_place(host: &mut dyn ServerHost, shooter: Option<PlayerRef>, pos: [i32; 3], face: BlockFace, state: BlockState) -> bool {
    shooter.is_none_or(|p| p.place_canceled(host, pos, face, state) != Some(true))
}

/// The unlit, dry block at `pos` lit.
fn lit_state(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<BlockState> {
    let text = host.block_state_string(level.block_state(host, pos)?)?;
    if property(&text, "lit") != Some("false") || property(&text, "waterlogged") == Some("true") {
        return None;
    }
    host.block_state_id(&with_property(&text, "lit", "true")?)
}

fn smelted(host: &dyn Host, level: LevelRef, stack: &ItemStack) -> Option<ItemStack> {
    let id = Identifier::parse("minecraft:smelting").ok()?;
    level.recipe_for(host, &id, &RecipeInput::Single(stack.clone())).ok()?.map(|m| m.output)
}

/// `EntityFlame.smeltItem`: a dropped stack becomes what it smelts into, all of it.
fn smelt_item(host: &mut dyn ServerHost, level: LevelRef, item: EntityRef) -> bool {
    let Some(entity) = host.item_entity(item) else { return false };
    let Some(stack) = entity.stack(&*host) else { return false };
    let Some(out) = smelted(&*host, level, &stack) else { return false };
    let n = out.count() * stack.count();
    entity.set_stack(host, crate::machine::Stack::with_count(&out, n)) == Ok(true)
}

/// `EntityFlame.smeltBlock`: a block whose item smelts into a block becomes it; into an item,
/// or into a block the shooter may not place, it breaks into that item.
fn smelt_block(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], face: BlockFace, player: PlayerRef) {
    let Some(state) = level.block_state(&*host, pos) else { return };
    let id = state.block().id(&*host).to_string();
    // Broken by the hit itself.
    if id.ends_with(":air") {
        return;
    }
    let Some(item) = Identifier::parse(&id).ok().and_then(|i| host.item_key(&i)) else { return };
    let Some(stack) = ItemStack::new(item, 1) else { return };
    // `fireBlockBreak`.
    if player.break_canceled(host, pos) == Some(true) {
        return;
    }
    let Some(out) = smelted(&*host, level, &stack) else { return };
    let out_id = out.item().id(&*host).to_string();
    if let Some(made) = host.block_state_id(&out_id)
        && may_place(host, Some(player), pos, face, made)
    {
        set_block(host, pos, &out_id);
    } else {
        let _ = level.remove_block(host, pos, false);
        if let Ok(Some(drop)) = level.spawn_item(host, f64::from(pos[0]) + 0.5, f64::from(pos[1]) + 0.5, f64::from(pos[2]) + 0.5, out, 0) {
            let _ = drop.set_velocity(host, [0.0; 3]);
        }
    }
    let _ = level.block_break_effect(host, pos, state);
    smoke(host, level, pos, 3);
}

/// `spawnParticlesAt`: ten puffs of smoke about the block's corner, of `count` particles each (3
/// from its `ServerLevel` form, for a smelted block; 1 from the other).
fn smoke(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], count: i32) {
    let Some(key) = SMOKE.get() else { return };
    let puffs = level.with_random(host, |r| std::array::from_fn::<[f64; 3], 10, _>(|_| std::array::from_fn(|_| r.next_double() - 0.5)));
    for puff in puffs.unwrap_or_default() {
        let at = add(pos.map(f64::from), puff);
        let _ = level.send_particles(host, &mod_api::ParticleOptions::simple(*key), None, at, [0.0; 3], 0.0, count);
    }
}

/// The flame's own tick. Entity parts attach in the native build.
#[cfg(not(target_arch = "wasm32"))]
struct Part;

#[cfg(not(target_arch = "wasm32"))]
#[mod_api::horizon_part]
impl mod_api::EntityPart for Part {
    fn general_entity_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::GeneralEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let age = event.entity.tick_count(&*host).unwrap_or(LIFESPAN + 1);
        tick(host, level, event.entity, age);
    }
}

/// Two crossed planes with `FlameModel`'s 16 by 4 box's front and back, along +x about the block's
/// middle (written by `tools/convert.py`).
const MODEL: &str = "mekanism:item/render_flame";
static MODEL_REF: Mutex<Option<ModelRef>> = Mutex::new(None);

/// `standalone_models`.
pub fn standalone_models(event: &mut mod_api::StandaloneModelsEvent<'_>) {
    event.models.push(MODEL.to_owned());
}

/// `model_baking_completed`: the new handle.
pub fn resolve(host: &dyn mod_api::ClientHost) {
    let made = Identifier::parse(MODEL).ok().and_then(|id| host.render_assets().model(&id).ok());
    *MODEL_REF.lock().unwrap_or_else(|e| e.into_inner()) = made;
}

/// Which way a flame of `rotation` points (`RenderFlame.submit`): [`facing`] back.
fn pointing([yaw, pitch]: [f32; 2]) -> [f64; 3] {
    let (sy, cy) = f64::from(yaw).to_radians().sin_cos();
    let (sp, cp) = f64::from(pitch).to_radians().sin_cos();
    [sy * cp, sp, cy * cp]
}

/// How far the way of a flame this client knows of was searched for blocks, in ticks of its
/// life, and when it meets one.
#[derive(Clone, Copy, Debug, Default)]
struct Path {
    ticks: f64,
    ends: Option<f64>,
}

impl Path {
    /// Whether it still flies at `age`. `meets` tells how far (0 to 1) between two ages a block
    /// is in its way; it is asked once a tick of flight.
    fn flies(&mut self, age: f64, meets: impl FnOnce(f64, f64) -> Option<f64>) -> bool {
        let next = age.ceil();
        if self.ends.is_none() && next > self.ticks {
            self.ends = meets(self.ticks, next).map(|t| self.ticks + (next - self.ticks) * t);
            self.ticks = next;
        }
        self.ends.is_none_or(|end| age < end)
    }
}

static PATHS: Mutex<Option<HashMap<u32, Path>>> = Mutex::new(None);

/// Whether Java shows a flame `off` from the camera: within its tracking range on the level
/// (4 chunks) and `Entity.shouldRenderAtSqrDistance` of its half block box.
fn in_sight(off: [f64; 3], render_distance: i32, entity_distance: f32) -> bool {
    let scale = (f64::from(render_distance) / 8.0).clamp(1.0, 2.5) * f64::from(entity_distance);
    off[0].hypot(off[2]) <= 64.0 && off.iter().map(|v| v * v).sum::<f64>() < (SIZE * 64.0 * scale).powi(2)
}

/// Where the model goes for a flame at `at` pointing along `motion`: the instance's origin and its
/// 3 by 4 matrix (rows), at the model's 0.9 scale and its box 4 texels behind the flame's place.
fn pose(at: [f64; 3], motion: [f64; 3]) -> ([f64; 3], [f32; 12]) {
    let length = motion.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-9);
    let x = motion.map(|v| v / length);
    let flat = x[0].hypot(x[2]);
    let z = if flat < 1e-6 { [0.0, 0.0, 1.0] } else { [-x[2] / flat, 0.0, x[0] / flat] };
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    let m: [[f64; 3]; 3] = std::array::from_fn(|row| [x[row], y[row], z[row]].map(|v| v * 0.9));
    // The model's middle (half a block each way) lands 4 texels behind the flame.
    let origin = std::array::from_fn(|row| at[row] - m[row][0] * (0.5 + 4.0 / 16.0) - m[row][1] * 0.5 - m[row][2] * 0.5);
    (origin, std::array::from_fn(|i| if i % 4 == 3 { 0.0 } else { m[i / 4][i % 4] as f32 }))
}

/// `submit_custom_geometry`: `RenderFlame.submit` for every flame this client knows of, up to the
/// block it meets, fading out over its life, in the light where it is.
pub fn draw(host: &dyn mod_api::ClientHost, event: &mut mod_api::SubmitCustomGeometryEvent<'_>) {
    let Some(model) = *MODEL_REF.lock().unwrap_or_else(|e| e.into_inner()) else { return };
    let Some(level) = host.level(host.dimension()) else { return };
    let Ok(flames) = host.query(&STATE) else { return };
    let options = host.graphics_options();
    let mut paths = PATHS.lock().unwrap_or_else(|e| e.into_inner());
    let paths = paths.get_or_insert_default();
    let mut known = HashSet::new();
    let mut copies = vec![];
    for row in flames.iter().filter_map(Result::ok) {
        let mod_api::AttachmentHolder::Entity(e) = row.holder else { continue };
        if e.level(host).is_some_and(|l| l != level) {
            continue;
        }
        let (Some(flame), Some(from)) = (Flame::read(row.value), e.position(host)) else { continue };
        let age = ((event.view.game_time - flame.born) as f64 + f64::from(event.view.partial_tick)).max(0.0);
        let life = age / f64::from(LIFESPAN);
        if life >= 1.0 {
            continue;
        }
        known.insert(e.id());
        let meets = |a: f64, b: f64| {
            let (start, end) = (along(from, flame.motion, a), along(from, flame.motion, b));
            let hit = level.clip(host, start, end, ClipBlock::Collider, ClipFluid::Any).filter(|h| !h.miss)?;
            let way = |p: [f64; 3]| (0..3).map(|i| (p[i] - start[i]).powi(2)).sum::<f64>().sqrt();
            Some(way(hit.location) / way(end).max(1e-9))
        };
        if !paths.entry(e.id()).or_default().flies(age, meets) {
            continue;
        }
        let at = along(from, flame.motion, age);
        if !in_sight(std::array::from_fn(|i| at[i] - event.view.camera[i]), options.render_distance, options.entity_distance) {
            continue;
        }
        // `shootFromRotation` turns it before the shooter's own motion comes on top.
        let (origin, transform) = pose(at, e.rotation(host).map_or(flame.motion, pointing));
        // `getLightProbePosition`: at its eyes.
        let probe = block_of(add(at, [0.0, EYE_HEIGHT, 0.0]));
        let light = |layer, dark| level.brightness(host, layer, probe).unwrap_or(dark).clamp(0, 15) as u8;
        let light = mod_api::LightCoords::new(light(mod_api::LightLayer::Block, 0), light(mod_api::LightLayer::Sky, 15)).unwrap_or(mod_api::LightCoords::FULL_BRIGHT);
        let alpha = ((1.0 - life) * 255.0) as u32;
        copies.push(mod_api::ModelInstance::new(origin, transform, 0xFFFF_FFFF, light, mod_api::Overlay::NONE).with_color(alpha << 24 | 0xFF_FF_FF));
    }
    paths.retain(|id, _| known.contains(id));
    if !copies.is_empty() {
        let _ = event.draw.draw_model_instances(model, &copies);
    }
}

pub fn register(r: &mut dyn Registrar) {
    let _ = SMOKE.set(r.particle_key("minecraft:smoke"));
    // The entity stays where it was shot, so its box is in nothing's way, and it is tracked 3
    // chunks further than Java's 4: the flame gets 40 blocks away from it ([`in_sight`]).
    let _ = r.declare_general_entity(ENTITY, mod_api::GeneralEntityCategory::Misc, SIZE, SIZE, mod_api::GeneralSavePolicy::Save, true, 7, 1, 1, &[]);
    #[cfg(not(target_arch = "wasm32"))]
    r.entity_part(ENTITY, Part);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bullseye_is_thirty_blocks_off_on_the_level() {
        assert!(bullseye(15, Some([0.0, 90.0, 0.0]), [30.0, 64.0, 0.0]));
        assert!(!bullseye(15, Some([0.0, 90.0, 0.0]), [29.0, 64.0, 0.0]));
        assert!(!bullseye(14, Some([0.0; 3]), [40.0, 0.0, 0.0]) && !bullseye(15, None, [0.0; 3]));
    }

    #[test]
    fn state_round_trips() {
        for owner in [None, Some(0x0123_4567_89AB_CDEF_FEDC_BA98_7654_3210)] {
            let f = Flame { mode: Mode::Inferno, owner, left_owner: true, motion: [0.1, -0.25, 0.4], born: 77 };
            assert_eq!(Flame::read(&f.write()), Some(f));
        }
        assert_eq!(Flame::read(&Compound::new()), None);
    }

    #[test]
    fn state_text_is_read_and_changed() {
        let bell = "minecraft:bell[attachment=floor,facing=north,powered=false]";
        assert_eq!(property(bell, "facing"), Some("north"));
        assert_eq!(property(bell, "power"), None, "not a part of a name");
        assert_eq!(property("minecraft:stone", "facing"), None);
        assert_eq!(with_property(bell, "facing", "east").as_deref(), Some("minecraft:bell[attachment=floor,facing=east,powered=false]"));
        assert_eq!(with_property("minecraft:target[power=0]", "power", "12").as_deref(), Some("minecraft:target[power=12]"));
        assert_eq!(with_property(bell, "lit", "true"), None);
    }

    #[test]
    fn a_target_powers_by_the_distance_from_its_middle() {
        assert_eq!(target_power(BlockFace::North, [10.5, 64.5, 3.0]), 15);
        assert_eq!(target_power(BlockFace::North, [10.75, 64.5, 3.0]), 8);
        assert_eq!(target_power(BlockFace::Up, [-0.5, 65.0, -3.0]), 1, "the edge");
        assert_eq!(target_power(BlockFace::East, [11.0, 64.5, -3.5]), 15);
    }

    #[test]
    fn a_bell_rings_on_its_open_sides() {
        let bell = |attachment: &str| format!("minecraft:bell[attachment={attachment},facing=north,powered=false]");
        assert!(rings(&bell("floor"), BlockFace::South, 0.5));
        assert!(!rings(&bell("floor"), BlockFace::East, 0.5));
        assert!(rings(&bell("single_wall"), BlockFace::East, 0.5));
        assert!(!rings(&bell("double_wall"), BlockFace::North, 0.5));
        assert!(rings(&bell("ceiling"), BlockFace::West, 0.5));
        assert!(!rings(&bell("ceiling"), BlockFace::West, 0.9), "its bar");
        assert!(!rings(&bell("ceiling"), BlockFace::Up, 0.5));
    }

    #[test]
    fn starts_on_the_hands_side() {
        // Looking south (+z), the right hand is to the west (-x).
        let right = y_rot(look([0.0, 0.0]), -10_f64.to_radians());
        assert!(right[0] < -0.17 && right[2] > 0.98, "{right:?}");
    }

    #[test]
    fn faces_where_it_flies() {
        assert_eq!(facing([0.5, 0.0, 0.0]), [90.0, 0.0]);
        assert_eq!(facing([0.0, 0.5, 0.0])[1], 90.0);
        for dir in [[0.6, 0.0, 0.8], [-0.36, 0.8, -0.48], [0.0, -1.0, 0.0]] {
            let back = pointing(facing(dir));
            assert!((0..3).all(|i| (back[i] - dir[i]).abs() < 1e-6), "{dir:?} {back:?}");
        }
    }

    #[test]
    fn it_is_drawn_up_to_the_block_it_meets() {
        // A wall 2.5 ticks of flight away.
        let wall = |a: f64, b: f64| (a..b).contains(&2.5).then_some((2.5 - a) / (b - a));
        let mut path = Path::default();
        assert!(path.flies(0.2, wall) && path.flies(1.9, wall) && path.flies(2.4, wall));
        assert!(path.flies(2.45, |_, _| panic!("once a tick")));
        assert!(!path.flies(2.6, wall) && !path.flies(7.0, wall));
        assert!(!Path::default().flies(9.3, wall), "first seen past it");
    }

    #[test]
    fn it_is_seen_from_as_far_as_java_shows_it() {
        assert!(in_sight([31.0, 0.0, 0.0], 8, 1.0) && !in_sight([33.0, 0.0, 0.0], 8, 1.0));
        assert!(in_sight([60.0, 0.0, 0.0], 16, 1.0) && !in_sight([65.0, 0.0, 0.0], 32, 1.0));
    }

    #[test]
    fn meets_a_box_from_outside_only() {
        let (min, max) = ([1.0, 0.0, 0.0], [2.0, 1.0, 1.0]);
        assert_eq!(enters(min, max, [0.0, 0.5, 0.5], [2.0, 0.5, 0.5]), Some(0.5));
        assert_eq!(enters(min, max, [0.0, 0.5, 0.5], [0.5, 0.5, 0.5]), None, "short of it");
        assert_eq!(enters(min, max, [0.0, 1.5, 0.5], [2.0, 1.5, 0.5]), None, "over it");
        assert_eq!(enters(min, max, [1.5, 0.5, 0.5], [3.0, 0.5, 0.5]), None, "inside it");
        assert_eq!((margin(1), margin(6), margin(80)), (0.0, 0.2, 0.3));
    }

    #[test]
    fn the_model_points_along_its_flight() {
        for motion in [[0.5, 0.0, 0.0], [0.0, 0.5, 0.0], [0.1, -0.3, 0.4]] {
            let at = [10.0, 64.0, -3.0];
            let (origin, m) = pose(at, motion);
            let put = |p: [f64; 3]| -> [f64; 3] { std::array::from_fn(|r| origin[r] + (0..3).map(|c| f64::from(m[r * 4 + c]) * p[c]).sum::<f64>()) };
            // The front of the box (x 12 of 16, its middle otherwise) is 4 texels before the flame's place.
            let (front, back) = (put([1.0, 0.5, 0.5]), put([0.0, 0.5, 0.5]));
            let length = motion.iter().map(|v| v * v).sum::<f64>().sqrt();
            for i in 0..3 {
                assert!((front[i] - back[i] - 0.9 * motion[i] / length).abs() < 1e-5, "{motion:?}");
                assert!((front[i] - at[i] - 0.225 * motion[i] / length).abs() < 1e-5, "{motion:?}");
            }
        }
    }
}
