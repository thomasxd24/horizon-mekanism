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
//! Its mode, its shooter and its motion are its attachment, saved with it.
//!
//! Adapted: the client gets every move from the server instead of flying the flame itself; a
//! block doesn't react to it as to a projectile (`BlockState.onProjectileHit`: targets, bells,
//! chorus flowers). Horizon places a general entity only through a colliding move (its
//! `teleport_to` answers true and does nothing for one), where Mekanism's flies through whatever
//! its middle clears: so the entity's own box is all but a point, and Mekanism's 0.5 by 0.5
//! blocks (`SIZE`) count only where its tick measures them.

// The tick's helpers serve the native build's entity part only.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use crate::weapons::{Mode, look};
use mod_api::{
    AttachmentCodec, AttachmentError, AttachmentType, BlockFace, ClipBlock, ClipFluid, Compound, EntityRef, EntitySpawn, Hand, Holder, Host, Identifier, ItemStack, LevelRef, MainHand, PlayerRef, RecipeInput,
    RandomSource, Registrar, ServerHost, SpawnBody, Tag,
};
use std::sync::{Arc, OnceLock};

pub const ENTITY: &str = "mekanism:flame";
/// `EntityFlame.LIFESPAN`, in ticks.
pub const LIFESPAN: i32 = 80;
/// `EntityFlame.DAMAGE`.
const DAMAGE: f32 = 10.0;
/// `shootFromRotation`'s power (blocks a tick) and inaccuracy.
const POWER: f64 = 0.5;
const INACCURACY: f64 = 0.0172275;
/// `EntityFlame`'s width and height, for its tick.
const SIZE: f64 = 0.5;
/// The width and height the entity is declared with: it must not catch on blocks beside its path.
const BODY: f64 = 0.01;
/// `gear.flamethrower.destroyItems`.
const DESTROYS_ITEMS: bool = true;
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
    sync: false,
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
    let flame = Flame { mode, owner: me.uuid(host), left_owner: false, motion: add(shot, own) };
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

/// `EntityFlame.tick`, `age` ticks after it was shot.
pub fn tick(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef, age: i32) {
    let saved = STATE.get_existing(host.attachments(), Holder::Entity(e.id())).ok().flatten();
    let (Some(mut flame), Some(at)) = (saved.as_ref().and_then(Flame::read), e.position(&*host)) else {
        let _ = e.discard(host);
        return;
    };
    if age > LIFESPAN {
        let _ = e.discard(host);
        return;
    }
    let owner = flame.owner.and_then(|u| level.entity_by_uuid(&*host, mod_api::EntityUuid(u)));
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
        if !spared && !invulnerable {
            hit_entity(host, level, &flame, e, owner, target);
            let _ = e.discard(host);
            return;
        }
    }
    if let Some(hit) = block {
        hit_block(host, level, &flame, at, Some(e), &hit);
        let _ = e.discard(host);
        return;
    }
    if e.move_self(host, std::array::from_fn(|i| to[i] - at[i])) {
        let _ = e.set_velocity(host, flame.motion);
    } else {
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
                smoke(host, level, block_of(at));
            }
            let _ = e.play_sound(host, EXTINGUISH, 1.0, 1.0);
            return;
        }
    }
    // `burn`: 10 flamethrower damage, then 5 s on fire.
    if (!is_item || DESTROYS_ITEMS) && target.hurt(host, "mekanism:flamethrower", DAMAGE, Some(e), owner) == Some(true) {
        target.set_remaining_fire_ticks(host, 100);
    }
}

/// `EntityFlame.onHitBlock`; `at` is where the flame is, `e` none before it is in the world.
fn hit_block(host: &mut dyn ServerHost, level: LevelRef, flame: &Flame, at: [f64; 3], e: Option<EntityRef>, hit: &mod_api::ClipHit) {
    let pos = hit.block;
    if level.fluid_state(&*host, pos).is_some_and(|f| !f.is_empty()) {
        smoke(host, level, block_of(at));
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
            if let Some(player) = flame.owner.and_then(|u| host.player(u)) {
                smelt_block(host, level, pos, player);
            }
        }
        Mode::Inferno => {
            let shooter = flame.owner.and_then(|u| host.player(u));
            set_alight(host, level, pos, hit.face, shooter);
        }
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
/// Adapted: `EventHooks.onBlockPlace`, which lets protection refuse what the shooter places, is
/// the shooter's own leave to build there. Setting TNT off fires no event in Java either.
fn set_alight(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], face: BlockFace, shooter: Option<PlayerRef>) {
    let id = block_id(&*host, level, pos);
    // `FIRESTARTER_LIGHT`: campfires, candles and candle cakes.
    if (id.ends_with("campfire") || id.ends_with("candle") || id.ends_with("candle_cake")) && may_place(&*host, shooter, pos) && light(host, level, pos) {
        return;
    }
    let n = face_normal(face);
    let side = add_i(pos, n);
    // `BaseFireBlock.canBePlacedAt`: air, where fire holds or lights a portal.
    if block_id(&*host, level, side).ends_with("air") {
        let below = block_id(&*host, level, add_i(side, [0, -1, 0]));
        let fire = if matches!(below.as_str(), "minecraft:soul_sand" | "minecraft:soul_soil") { "minecraft:soul_fire" } else { "minecraft:fire" };
        if holds_fire(&*host, level, side, fire) {
            if may_place(&*host, shooter, side) {
                set_block(host, side, fire);
            }
            return;
        }
        let framed = [BlockFace::Down, BlockFace::Up, BlockFace::North, BlockFace::South, BlockFace::West, BlockFace::East].iter().any(|f| block_id(&*host, level, add_i(side, face_normal(*f))) == "minecraft:obsidian");
        if framed && may_place(&*host, shooter, side) {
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

/// Whether the shooter may change the block at `pos`: not in adventure, nor where they may not
/// touch the world. A flame without a player behind it may.
fn may_place(host: &dyn Host, shooter: Option<PlayerRef>, pos: [i32; 3]) -> bool {
    shooter.is_none_or(|p| p.may_build(host) != Some(false) && p.may_interact(host, pos) != Some(false))
}

fn holds_fire(host: &dyn Host, level: LevelRef, pos: [i32; 3], fire: &str) -> bool {
    let Some(state) = host.block_state_id(fire) else { return false };
    level.can_survive(host, pos, state) == Ok(true)
}

/// Sets `lit` on an unlit, dry block. True when it did.
fn light(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    let Some(state) = level.block_state(&*host, pos) else { return false };
    let Some(text) = host.block_state_string(state) else { return false };
    if !text.contains("lit=false") || text.contains("waterlogged=true") {
        return false;
    }
    let Some(lit) = host.block_state_id(&text.replace("lit=false", "lit=true")) else { return false };
    level.set_block(host, pos, lit, mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS) == Ok(true)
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
/// it breaks into that item.
fn smelt_block(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], player: PlayerRef) {
    let Some(state) = level.block_state(&*host, pos) else { return };
    let id = state.block().id(&*host).to_string();
    let Some(item) = Identifier::parse(&id).ok().and_then(|i| host.item_key(&i)) else { return };
    let Some(stack) = ItemStack::new(item, 1) else { return };
    // `fireBlockBreak`.
    if !may_place(&*host, Some(player), pos) {
        return;
    }
    let Some(out) = smelted(&*host, level, &stack) else { return };
    let out_id = out.item().id(&*host).to_string();
    if host.block_key(&out_id).is_some() {
        set_block(host, pos, &out_id);
    } else {
        let _ = level.remove_block(host, pos, false);
        if let Ok(Some(drop)) = level.spawn_item(host, f64::from(pos[0]) + 0.5, f64::from(pos[1]) + 0.5, f64::from(pos[2]) + 0.5, out, 0) {
            let _ = drop.set_velocity(host, [0.0; 3]);
        }
    }
    let _ = level.block_break_effect(host, pos, state);
    smoke(host, level, pos);
}

/// `spawnParticlesAt`: ten puffs of smoke about the block's corner.
fn smoke(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    let Some(key) = SMOKE.get() else { return };
    let puffs = level.with_random(host, |r| std::array::from_fn::<[f64; 3], 10, _>(|_| std::array::from_fn(|_| r.next_double() - 0.5)));
    for puff in puffs.unwrap_or_default() {
        let at = add(pos.map(f64::from), puff);
        let _ = level.send_particles(host, &mod_api::ParticleOptions::simple(*key), None, at, [0.0; 3], 0.0, 1);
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

/// How many steps the flame fades in over its life: one each half tick.
const FADES: usize = 160;
/// The part of `render/flame.png` the model shows: `FlameModel`'s 16 by 4 box at texture offset
/// 0, 0 (its front, then its back), 5 texels high at its 0.8 texture scale.
const TEXELS: [usize; 2] = [32, 5];

/// The flame's texture once for each step of its fade, one under the other: a textured quad
/// takes no alpha of its own (`state.tintColor`).
fn faded_texture() -> Vec<u8> {
    let mut rgba = Vec::with_capacity(TEXELS[0] * TEXELS[1] * FADES * 4);
    for step in 0..FADES {
        let alpha = 1.0 - step as f32 / FADES as f32;
        for row in crate::generated::FLAME_ROWS {
            for texel in row {
                let [r, g, b, a] = texel.to_be_bytes();
                rgba.extend([r, g, b, (f32::from(a) * alpha) as u8]);
            }
        }
    }
    rgba
}

static TEXTURE: OnceLock<Option<mod_api::RenderTypeRef>> = OnceLock::new();

/// Client tick: makes the texture, once.
pub fn client_tick(host: &mut dyn mod_api::ClientHost) {
    if TEXTURE.get().is_some() {
        return;
    }
    let made = Identifier::parse("mekanism:render/flame").ok().and_then(|id| match host.create_dynamic_texture(&id, TEXELS[0] as u32, (TEXELS[1] * FADES) as u32, &faded_texture()) {
        Ok(()) => Some(host.render_assets().entity_translucent(&id)),
        Err(e) => {
            eprintln!("[mekanism] no flame texture: {e:?}");
            None
        }
    });
    let _ = TEXTURE.set(made);
}

struct Renderer;

impl mod_api::EntityRenderer for Renderer {
    /// `RenderFlame.submit`: two crossed quads along the flight, fading out over its life.
    fn submit(&self, entity: &mod_api::EntityRenderState, draw: &mut dyn mod_api::BlockEntityDrawContext) -> Result<(), String> {
        let Some(texture) = TEXTURE.get().copied().flatten() else { return Ok(()) };
        let life = entity.age / LIFESPAN as f32;
        if life >= 1.0 {
            return Ok(());
        }
        let step = (life.max(0.0) * FADES as f32) as usize;
        let (v0, v1) = (step as f32 / FADES as f32, (step + 1) as f32 / FADES as f32);
        // The model's box, -12 to 4 by -2 to 2 texels, at its 0.9 scale.
        let [x0, x1, y] = [-12.0, 4.0, 2.0].map(|t: f32| t * 0.9 / 16.0);
        draw.push();
        draw.rotate_about([0.0, 1.0, 0.0], entity.yaw - 90.0, [0.0; 3]);
        draw.rotate_about([0.0, 0.0, 1.0], entity.pitch, [0.0; 3]);
        for turn in [45.0, 135.0] {
            draw.push();
            draw.rotate_about([1.0, 0.0, 0.0], turn, [0.0; 3]);
            // The box's front and back faces, both seen from both sides (no culling).
            for (u0, u1) in [(0.0, 0.5), (1.0, 0.5)] {
                let corners = [[x0, -y, 0.0], [x0, y, 0.0], [x1, y, 0.0], [x1, -y, 0.0]];
                draw.textured_quad(texture, corners, [[u0, v0], [u0, v1], [u1, v1], [u1, v0]], 0xFF_FF_FF);
            }
            draw.pop();
        }
        draw.pop();
        Ok(())
    }
}

pub fn register_renderers(event: &mut mod_api::RegisterEntityRenderersEvent<'_>) {
    event.renderers.register(ENTITY.to_owned(), Arc::new(Renderer));
}

pub fn register(r: &mut dyn Registrar) {
    let _ = SMOKE.set(r.particle_key("minecraft:smoke"));
    // Mekanism sends its place once a second and lets the client fly it; here each tick.
    let _ = r.declare_general_entity(ENTITY, mod_api::GeneralEntityCategory::Misc, BODY, BODY, mod_api::GeneralSavePolicy::Save, true, 4, 1, 1, &[]);
    #[cfg(not(target_arch = "wasm32"))]
    r.entity_part(ENTITY, Part);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips() {
        for owner in [None, Some(0x0123_4567_89AB_CDEF_FEDC_BA98_7654_3210)] {
            let f = Flame { mode: Mode::Inferno, owner, left_owner: true, motion: [0.1, -0.25, 0.4] };
            assert_eq!(Flame::read(&f.write()), Some(f));
        }
        assert_eq!(Flame::read(&Compound::new()), None);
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
    fn the_texture_fades_out() {
        let t = faded_texture();
        let one = TEXELS[0] * TEXELS[1] * 4;
        assert_eq!(t.len(), one * FADES);
        let most = |step: usize| t[step * one..(step + 1) * one].iter().skip(3).step_by(4).max().copied().unwrap();
        assert_eq!((most(0), most(80)), (255, 127));
        assert!(most(FADES - 1) < 3);
    }
}
