//! Additions' balloons (`EntityBalloon`, `ItemBalloon`, `BalloonRenderer`).
//!
//! - Using a balloon lets one go beside you; it rises 0.04 blocks a tick (`EntityBalloon.tick`'s
//!   free branch: motion times 1.02, capped at 0.2, then its vertical motion reset to 0.04).
//! - Sneak-using it on a block with two free blocks above ties it there (`useOn`): it stays until
//!   the block goes.
//! - Sneak-using it on a living entity ties it to that entity (`interactLivingEntity`): it rides
//!   0.8 blocks over the entity's head and pulls it up to float one block over the ground below
//!   it, or lets it down when higher (`getTargetElevation`), never for a player flying.
//! - Hitting it, a projectile, a blast, lava, fire or a cactus (`hurtServer`), or leaving the
//!   world's height, pops it (`pop`).
//!
//! The balloon is a general entity type of the port's (`mekanismadditions:balloon`, 0.4 by 0.725
//! blocks: `makeBoundingBox` lifts its 0.45 high box by 0.275, and a declared box starts at the
//! feet); its colour and what it is tied to are its attachment, synced so clients draw
//! Mekanism's free or latched balloon model in its colour.
//!
//! Horizon never moves an entity of a mod's type: `teleport_to` answers true and `move_self` false,
//! both leaving it in place. So a balloon's attachment says how it moves from there ([`Drift`]: up,
//! and away from who walks into it) or where it is held back ([`HELD`]), [`draw`] shows it there,
//! and once it is far from its entity that is replaced by its copy over there ([`relocate`]): a
//! free one once a second, or four times with a player near enough to hit it. What is in its way
//! stops it as `Entity.move` does ([`collide`]), so it rests under ceilings, and one tied to a mob
//! that walks under a lintel pulls it down (`EntityBalloon.tick`).
//!
//! Clients of a server aren't asked to draw such entities, so [`draw`] does it for every client.
//!
//! Horizon's projectiles fly through a mod's entities and its blasts leave them alone, so a
//! balloon looks for the projectiles that crossed it ([`struck`]) and for the blasts around it
//! ([`blown`]).

// The tick's helpers serve the native build's entity part only.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use mod_api::{
    AttachmentCodec, AttachmentError, AttachmentHolder, AttachmentQueries, AttachmentType, ClientHost, Compound, EntityRef, EntitySpawn, Holder, HostSide, Identifier, InteractionResult, LevelRef,
    ModelRef, Registrar, ServerHost, SpawnBody, Tag,
};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

pub const ENTITY: &str = "mekanismadditions:balloon";
const POP_SOUND: &str = "mekanismadditions:entity.balloon.pop";
/// The rise of a free balloon each tick (0.04 times 1.02, `EntityBalloon.tick`).
pub const RISE: f64 = 0.04 * 1.02;
/// How far above a tied entity's head it floats (`getAddedHeight`).
pub const ABOVE_HEAD: f64 = 0.8;
/// How far off its place over a tied entity a balloon's box may be (it is drawn in its place).
const LEFT_BEHIND: f64 = 0.5;
/// How many ticks a free balloon rises between two copies of it.
const CLIMB: i64 = 20;
/// The same with a player within [`NEAR`] blocks, so that its box is where it is drawn.
const CLIMB_NEAR: i64 = 5;
const NEAR: f64 = 8.0;
/// A balloon's box: its width, and its bottom and top over its feet (`makeBoundingBox`, `OFFSET`).
const WIDTH: f64 = 0.4;
const BOTTOM: f64 = 0.275;
const TOP: f64 = 0.725;
/// How far a projectile may have flown in a tick to be found.
const SWEEP: f64 = 4.0;
/// `ProjectileUtil`'s margin round what a projectile may hit.
const MARGIN: f64 = 0.3;
/// `minecraft:dust`, the specks of a popped balloon.
static DUST: std::sync::OnceLock<mod_api::ParticleKey> = std::sync::OnceLock::new();

/// The 18 balloon items and their colours (`EnumColor`, as the items' tints).
pub const COLOURS: [(&str, u32); 18] = [
    ("aqua", 0x30FFF9),
    ("black", 0x404040),
    ("blue", 0x366BD0),
    ("brown", 0xA17649),
    ("cyan", 0x00F3D0),
    ("dark_red", 0xC9071F),
    ("gray", 0x7A7A7A),
    ("green", 0x59C15F),
    ("light_blue", 0x559EFF),
    ("light_gray", 0xCFCFCF),
    ("lime", 0x75FF89),
    ("magenta", 0xD55ECB),
    ("orange", 0xFFA160),
    ("pink", 0xFFBCC4),
    ("purple", 0xA460D9),
    ("red", 0xFF383C),
    ("white", 0xFFFFFF),
    ("yellow", 0xFFDD4F),
];

fn encode(c: &Compound) -> Result<Compound, AttachmentError> {
    Ok(c.clone())
}

fn decode(c: &Compound) -> Result<Compound, AttachmentError> {
    Ok(c.clone())
}

/// A balloon's state: `color` (0xRRGGBB), and `pos` (the block it is tied to) or `entity` (the
/// UUID of the entity it is tied to, as two longs).
static STATE: AttachmentType<Compound> = AttachmentType {
    namespace: "mekanismadditions",
    name: "balloon",
    default: Compound::new,
    codec: Some(AttachmentCodec { encode, decode }),
    copy_on_death: false,
    sync: true,
};

/// What a balloon is tied to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tie {
    Free,
    Block([i32; 3]),
    Entity(u128),
}

pub fn state(colour: u32, tie: Tie) -> Compound {
    let mut c = Compound::new();
    c.insert("color".into(), Tag::Int(colour as i32));
    match tie {
        Tie::Free => {}
        Tie::Block(p) => {
            c.insert("pos".into(), Tag::IntArray(p.to_vec()));
        }
        Tie::Entity(u) => {
            c.insert("entity".into(), Tag::LongArray(vec![(u >> 64) as i64, u as i64]));
        }
    }
    c
}

pub fn read(c: &Compound) -> (u32, Tie) {
    let colour = match c.get(&"color".into()) {
        Some(Tag::Int(v)) => *v as u32,
        _ => 0xFFFFFF,
    };
    let tie = match (c.get(&"pos".into()), c.get(&"entity".into())) {
        (Some(Tag::IntArray(p)), _) if p.len() == 3 => Tie::Block([p[0], p[1], p[2]]),
        (_, Some(Tag::LongArray(u))) if u.len() == 2 => Tie::Entity((u128::from(u[0] as u64) << 64) | u128::from(u[1] as u64)),
        _ => Tie::Free,
    };
    (colour, tie)
}

/// The vertical motion that brings a tied entity at `y` to `target` (`EntityBalloon.tick`).
pub fn lift(y: f64, target: f64, vy: f64) -> f64 {
    if y - 1e-5 < target {
        (vy * 1.015).max(0.04)
    } else if y - 0.1 > target {
        (vy * 1.015).min(-0.04)
    } else {
        0.0
    }
}

fn is_air(host: &dyn mod_api::Host, level: LevelRef, pos: [i32; 3]) -> bool {
    level.block_state(host, pos).is_none_or(|s| matches!(s.block().id(host).as_str(), "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"))
}

/// One block above the highest there is to stand on at or under `at` (`getTargetElevation`).
fn target_elevation(host: &dyn mod_api::Host, level: LevelRef, at: [f64; 3]) -> f64 {
    let (x, z) = (at[0].floor() as i32, at[2].floor() as i32);
    (1..=at[1].floor() as i32).rev().find_map(|y| boxes_of(host, level, [x, y, z]).into_iter().map(|b| b[4]).reduce(f64::max).filter(|top| *top > f64::from(y))).map_or(0.0, |top| top + 1.0)
}

fn spawn(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3], colour: u32, tie: Tie) -> bool {
    spawn_as(host, level, at, state(colour, tie)).is_some()
}

fn spawn_as(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3], state: Compound) -> Option<EntityRef> {
    let e = level.spawn_entity(host, ENTITY, at, &EntitySpawn::new(SpawnBody::General))?;
    STATE.set(host.attachments(), Holder::Entity(e.id()), state).ok()?;
    Some(e)
}

/// `Entity.travel`'s drag of a free balloon's sideways motion.
const DRAG: f64 = 0.98;
/// Where a balloon tied to an entity is while something holds it back.
const HELD: &str = "held";

/// How a free balloon moves from its entity: at game time `since` it was `off` from there, going
/// `vel` sideways a tick, and up unless something is over it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drift {
    since: i64,
    off: [f64; 3],
    vel: [f64; 2],
    up: bool,
}

impl Drift {
    fn new(since: i64) -> Self {
        Self { since, off: [0.0; 3], vel: [0.0; 2], up: true }
    }

    fn read(c: &Compound) -> Option<Self> {
        let Some(Tag::Long(since)) = c.get(&"rising".into()) else { return None };
        let off = doubles(c, "off").unwrap_or_default();
        let vel = doubles(c, "vel").unwrap_or_default();
        Some(Self { since: *since, off, vel, up: !matches!(c.get(&"still".into()), Some(Tag::Byte(1))) })
    }

    fn state(self, colour: u32) -> Compound {
        let mut c = state(colour, Tie::Free);
        c.insert("rising".into(), Tag::Long(self.since));
        c.insert("off".into(), bits(&self.off));
        c.insert("vel".into(), bits(&self.vel));
        c.insert("still".into(), Tag::Byte(i8::from(!self.up)));
        c
    }

    /// How far it is from its entity `partial` into tick `now`.
    fn at(&self, now: i64, partial: f64) -> [f64; 3] {
        let t = ((now - self.since) as f64 + partial).clamp(0.0, CLIMB as f64);
        let slide = (1.0 - DRAG.powf(t)) / (1.0 - DRAG);
        [self.off[0] + self.vel[0] * slide, self.off[1] + if self.up { RISE * t } else { 0.0 }, self.off[2] + self.vel[1] * slide]
    }

    /// Its sideways motion in tick `now`.
    fn motion(&self, now: i64) -> [f64; 2] {
        self.vel.map(|v| v * DRAG.powi((now - self.since).clamp(0, CLIMB) as i32))
    }
}

fn bits(v: &[f64]) -> Tag {
    Tag::LongArray(v.iter().map(|v| v.to_bits() as i64).collect())
}

fn doubles<const N: usize>(c: &Compound, key: &str) -> Option<[f64; N]> {
    let Some(Tag::LongArray(v)) = c.get(&key.into()) else { return None };
    let v: [i64; N] = v.as_slice().try_into().ok()?;
    let v = v.map(|v| f64::from_bits(v as u64));
    v.iter().all(|v| v.is_finite()).then_some(v)
}

/// A balloon's box at `at`.
fn bounds(at: [f64; 3]) -> [f64; 6] {
    let half = WIDTH / 2.0;
    [at[0] - half, at[1] + BOTTOM, at[2] - half, at[0] + half, at[1] + TOP, at[2] + half]
}

/// `Entity.collide` without steps: how far `of` gets on its way `by` between `boxes`, up or down
/// first, then along the longer of the other two.
fn collide(mut of: [f64; 6], by: [f64; 3], boxes: &[[f64; 6]]) -> [f64; 3] {
    let mut went = [0.0; 3];
    for axis in if by[0].abs() < by[2].abs() { [1, 2, 0] } else { [1, 0, 2] } {
        let mut step = by[axis];
        for b in boxes {
            if (0..3).any(|i| i != axis && (of[i + 3] - 1e-7 <= b[i] || of[i] + 1e-7 >= b[i + 3])) {
                continue;
            }
            if step > 0.0 && b[axis] >= of[axis + 3] - 1e-7 {
                step = step.min((b[axis] - of[axis + 3]).max(0.0));
            } else if step < 0.0 && b[axis + 3] <= of[axis] + 1e-7 {
                step = step.max((b[axis + 3] - of[axis]).min(0.0));
            }
        }
        went[axis] = step;
        of[axis] += step;
        of[axis + 3] += step;
    }
    went
}

/// The most blocks [`walls`] looks at for one step.
const MOST_BLOCKS: i64 = 4_096;

/// The collision boxes a balloon at `at` may meet on its way `by`; none to tell for a longer way.
fn walls(host: &dyn mod_api::Host, level: LevelRef, at: [f64; 3], by: [f64; 3]) -> Option<Vec<[f64; 6]>> {
    let b = bounds(at);
    let lo: [i32; 3] = std::array::from_fn(|i| (b[i] + by[i].min(0.0) - 1e-7).floor() as i32);
    let hi: [i32; 3] = std::array::from_fn(|i| (b[i + 3] + by[i].max(0.0) + 1e-7).floor() as i32);
    if (0..3).map(|i| i64::from(hi[i] - lo[i]) + 1).try_fold(1_i64, i64::checked_mul).is_none_or(|n| n > MOST_BLOCKS) {
        return None;
    }
    let mut out = Vec::new();
    // A block below too: a fence is half a block higher than its own.
    for y in lo[1] - 1..=hi[1] {
        for x in lo[0]..=hi[0] {
            for z in lo[2]..=hi[2] {
                out.extend(boxes_of(host, level, [x, y, z]));
            }
        }
    }
    Some(out)
}

/// The collision boxes of the block at `pos`, in the level.
fn boxes_of(host: &dyn mod_api::Host, level: LevelRef, pos: [i32; 3]) -> Vec<[f64; 6]> {
    let Some(state) = level.block_state(host, pos).filter(|_| !is_air(host, level, pos)) else { return Vec::new() };
    let boxes = level.block_shape(host, state, pos, mod_api::BlockShapeKind::Collision).unwrap_or_default();
    boxes.into_iter().map(|b| std::array::from_fn(|i| b[i] + f64::from(pos[i % 3]))).collect()
}

fn pop(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef) {
    let shown = place(host, level, e);
    if let Some(at) = shown {
        let _ = level.play_sound(host, POP_SOUND, at, mod_api::SoundSource::Neutral, 1.0, 1.0);
        // Ten specks of the balloon's colour around its middle.
        let holder = Holder::Entity(e.id());
        if let (Some(dust), Ok(Some(saved))) = (DUST.get(), STATE.get_existing(host.attachments(), holder)) {
            let (colour, _) = read(&saved);
            let rgb = [16, 8, 0].map(|s| ((colour >> s) & 0xFF) as f32 / 255.0);
            let options = mod_api::ParticleOptions::dust(*dust, rgb, 1.0);
            for _ in 0..10 {
                let speck = [at[0] + spread(), at[1] + (BOTTOM + TOP) / 2.0 + spread(), at[2] + spread()];
                let _ = level.send_particles(host, &options, None, speck, [0.0; 3], 0.0, 1);
            }
        }
    }
    if let Some(at) = shown {
        level.game_event(host, "minecraft:entity_damage", at, mod_api::GameEventContext { source_entity: Some(e), affected_state: None });
    }
    let _ = e.discard(host);
}

/// Where a balloon is drawn: over the entity it is tied to, else as far as it has drifted.
fn place(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef) -> Option<[f64; 3]> {
    let saved = STATE.get_existing(host.attachments(), Holder::Entity(e.id())).ok().flatten().unwrap_or_default();
    let host = &*host;
    let [x, y, z] = e.position(host)?;
    if let Tie::Entity(uuid) = read(&saved).1
        && let Some(over) = doubles(&saved, HELD).or_else(|| level.entity_by_uuid(host, mod_api::EntityUuid(uuid)).and_then(|t| over(host, t)))
    {
        return Some(over);
    }
    let d = Drift::read(&saved).zip(level.game_time(host)).map_or([0.0; 3], |(d, now)| d.at(now, 0.0));
    Some([x + d[0], y + d[1], z + d[2]])
}

/// Where a balloon tied to `target` floats (`getAddedHeight`).
fn over(host: &dyn ServerHost, target: EntityRef) -> Option<[f64; 3]> {
    let [x, y, z] = target.position(host)?;
    Some([x, y + target.dimensions(host).map_or(1.8, |d| d[1]) + ABOVE_HEAD, z])
}

/// Whether the way `from` one point `to` another meets the box of a balloon at `at`, grown by
/// `margin`.
fn crosses(from: [f64; 3], to: [f64; 3], at: [f64; 3], margin: f64) -> bool {
    let half = WIDTH / 2.0 + margin;
    let min = [at[0] - half, at[1] + BOTTOM - margin, at[2] - half];
    let max = [at[0] + half, at[1] + TOP + margin, at[2] + half];
    let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
    for i in 0..3 {
        let step = to[i] - from[i];
        if step.abs() < 1e-9 {
            if from[i] < min[i] || from[i] > max[i] {
                return false;
            }
            continue;
        }
        let (a, b) = ((min[i] - from[i]) / step, (max[i] - from[i]) / step);
        enter = enter.max(a.min(b));
        leave = leave.min(a.max(b));
    }
    enter <= leave
}

/// Projectiles whose hit hurts nothing but the living, or nothing at all.
fn harmless(kind: &str) -> bool {
    matches!(
        kind,
        "minecraft:fishing_bobber" | "minecraft:firework_rocket" | "minecraft:splash_potion" | "minecraft:lingering_potion" | "minecraft:experience_bottle" | "minecraft:eye_of_ender"
    )
}

/// Whether a balloon looks at an entity as a projectile. A trident counts by its kind: where the
/// game has no projectile handle for one, only its owner is unknown.
fn strikes(kind: &str, projectile: bool) -> bool {
    (projectile || kind == "minecraft:trident") && !harmless(kind)
}

/// `hurtServer` by a projectile: one that crossed the balloon this tick, with who shot it.
fn struck(host: &dyn ServerHost, level: LevelRef, at: [f64; 3]) -> Option<(EntityRef, Option<EntityRef>)> {
    let around = level.entities_in(host, at.map(|v| v - SWEEP), at.map(|v| v + SWEEP))?;
    around.into_iter().find_map(|e| {
        let projectile = host.projectile(e);
        let (from, to) = (e.previous_position(host)?, e.position(host)?);
        // One stuck in a block hits nothing.
        let still = (0..3).all(|i| (to[i] - from[i]).abs() < 1e-4);
        if still || !crosses(from, to, at, MARGIN) || !strikes(&e.kind(host)?.id(host), projectile.is_some()) {
            return None;
        }
        Some((e, projectile.and_then(|p| p.owner(host))))
    })
}

/// What a projectile that popped a balloon does next: an arrow is gone unless it pierces, so is
/// what breaks on a hit; the rest fly on.
fn spent(host: &mut dyn ServerHost, e: EntityRef) {
    let kind = e.kind(&*host).map(|k| k.id(&*host)).unwrap_or_default();
    let gone = match kind.as_str() {
        "minecraft:arrow" | "minecraft:spectral_arrow" => host.projectile(e).is_some_and(|p| p.pierce_level(&*host).is_ok_and(|n| n <= 0)),
        "minecraft:snowball" | "minecraft:egg" | "minecraft:llama_spit" | "minecraft:shulker_bullet" => true,
        _ => false,
    };
    if gone {
        let _ = e.discard(host);
    }
}

/// Blocks that hurt whatever is in them.
fn hurts(block: &str) -> bool {
    matches!(block, "minecraft:lava" | "minecraft:fire" | "minecraft:soul_fire" | "minecraft:cactus")
}

/// `CriteriaTriggers.PLAYER_KILLED_ENTITY`, whose one listener for a balloon is this advancement.
fn credit(host: &mut dyn ServerHost, player: Option<mod_api::PlayerRef>) {
    if let (Some(player), Ok(id)) = (player, Identifier::parse("mekanismadditions:pop_pop")) {
        let _ = player.award_advancement(host, &id, Some("pop"));
    }
}

fn player_of(host: &mut dyn ServerHost, e: Option<EntityRef>) -> Option<mod_api::PlayerRef> {
    let uuid = e?.uuid(host)?;
    host.player(uuid)
}

/// The blast about to go off: its centre, its radius and who caused it.
struct Blast {
    center: [f64; 3],
    radius: f64,
    owner: Option<u32>,
}

static BLAST: Mutex<Option<Blast>> = Mutex::new(None);

/// `explosion_start`: keeps what [`blown`] isn't told. A wind burst hurts nothing.
pub fn blast(host: &dyn ServerHost, explosion: &mod_api::ExplosionStart<'_>) {
    let wind = explosion.interaction == mod_api::BlockInteraction::TriggerBlock
        || explosion.source.and_then(|id| host.entity(id)).and_then(|e| e.kind(host)).is_some_and(|k| k.id(host).ends_with("wind_charge"));
    *lock(&BLAST) = (!wind).then(|| Blast { center: explosion.center, radius: f64::from(explosion.radius), owner: explosion.owner });
}

/// Whether a blast of `radius` at `center` reaches `at` (`ServerExplosion.hurtEntities`).
fn reaches(center: [f64; 3], radius: f64, at: [f64; 3]) -> bool {
    (0..3).map(|i| (at[i] - center[i]).powi(2)).sum::<f64>().sqrt() <= radius * 2.0
}

/// `explosion_detonate`: the balloons in reach pop, through walls too, as `hurtServer` doesn't ask
/// how much a blast hurts.
pub fn blown(host: &mut dyn ServerHost, event: &mut mod_api::ExplosionDetonateEvent<'_>) {
    let Some(blast) = lock(&BLAST).take().filter(|b| b.center == event.center) else { return };
    let Some(level) = host.level(event.dimension) else { return };
    let mut hit = Vec::new();
    event.entities.retain(|e| {
        let balloon = e.kind(&*host).is_some_and(|k| k.id(&*host) == ENTITY);
        if balloon && place(host, level, *e).is_some_and(|at| reaches(blast.center, blast.radius, at)) {
            hit.push(*e);
        }
        !balloon
    });
    if hit.is_empty() {
        return;
    }
    for e in hit {
        pop(host, level, e);
    }
    let owner = blast.owner.and_then(|id| host.entity(id));
    let player = player_of(host, owner).or_else(|| event.tnt_owner.and_then(|uuid| host.player(uuid)));
    credit(host, player);
}

/// `0.6 * random.nextFloat() - 0.3`.
fn spread() -> f64 {
    0.6 * crate::radiation::roll() - 0.3
}

/// Where a dispenser at `pos` facing `side` lets a balloon go: `BalloonDispenserBehavior`'s
/// offset, then the (0.5, 3, 0.5) `EntityBalloon.create` adds.
fn dispensed_at(pos: [i32; 3], side: mod_api::Direction) -> [f64; 3] {
    use mod_api::Direction::{Down, East, North, South, Up, West};
    let d = match side {
        Up => [0.0, -0.5, 0.0],
        Down => [0.0, -4.0, 0.0],
        North => [0.0, -1.5, -0.5],
        South => [0.0, -1.5, 0.5],
        West => [-0.5, -1.5, 0.0],
        East => [0.5, -1.5, 0.0],
    };
    [f64::from(pos[0]) + d[0] + 0.5, f64::from(pos[1]) + d[1] + 3.0, f64::from(pos[2]) + d[2] + 0.5]
}

/// Whether a balloon is tied to the entity `uuid` (`isLatchedTo`).
fn has_balloon(host: &mut dyn ServerHost, uuid: u128) -> bool {
    host.query(&STATE).ok().is_some_and(|q| q.iter().filter_map(Result::ok).any(|row| read(row.value).1 == Tie::Entity(uuid)))
}

/// Puts a balloon at `want` (`setPos`): its copy over there, in `state`.
fn relocate(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef, want: [f64; 3], state: Compound) -> Option<EntityRef> {
    let copy = spawn_as(host, level, want, state)?;
    let _ = e.discard(host);
    Some(copy)
}

/// Where each balloon tied to an entity was in its last tick: its entity may have teleported.
static PLACES: Mutex<Vec<(u32, [f64; 3], i64)>> = Mutex::new(Vec::new());

fn last_place(id: u32, now: i64) -> Option<[f64; 3]> {
    PLACES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _, then)| *i == id && (now - then).abs() < 20).map(|(_, at, _)| *at)
}

/// Keeps a tied balloon, `saved`, about `at`, held there or over its entity.
fn follow(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef, saved: &Compound, at: [f64; 3], held: bool) {
    let (colour, tie) = read(saved);
    let mut new = state(colour, tie);
    if held {
        new.insert(HELD.into(), bits(&at));
    }
    let Some(stands) = e.position(&*host) else { return };
    let mut id = e.id();
    if (0..3).any(|i| (at[i] - stands[i]).abs() > LEFT_BEHIND) {
        id = relocate(host, level, e, at, new).map_or(id, |copy| copy.id());
    } else if new != *saved {
        let _ = STATE.set(host.attachments(), Holder::Entity(id), new);
    }
    if let Some(now) = level.game_time(&*host) {
        let mut places = PLACES.lock().unwrap_or_else(|e| e.into_inner());
        places.retain(|(_, _, then)| (now - then).abs() < 20);
        match places.iter_mut().find(|(i, ..)| *i == id) {
            Some(place) => *place = (id, at, now),
            None => places.push((id, at, now)),
        }
    }
}

/// The push a living entity gives a balloon `apart` from it on the ground (`Entity.push`).
fn shove(apart: [f64; 2]) -> [f64; 2] {
    let far = apart[0].abs().max(apart[1].abs());
    if far < 0.01 {
        return [0.0; 2];
    }
    let far = far.sqrt();
    apart.map(|v| v / far * (1.0 / far).min(1.0) * 0.05)
}

/// What the living around a free balloon at `at` push it by this tick (`LivingEntity.pushEntities`).
fn shoved(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3]) -> [f64; 2] {
    let b = bounds(at);
    let mut sum = [0.0; 2];
    for e in level.entities_in(&*host, [b[0], b[1], b[2]], [b[3], b[4], b[5]]).unwrap_or_default() {
        // Armour stands and bats push nothing.
        if e.kind(&*host).is_none_or(|k| matches!(k.id(&*host).as_str(), "minecraft:armor_stand" | "minecraft:bat")) || host.living(e).is_none() || e.is_alive(&*host) != Some(true) || e.uuid(host).and_then(|u| host.player(u)).is_some_and(|p| p.is_spectator(&*host) == Some(true)) {
            continue;
        }
        if let Some(from) = e.position(&*host) {
            let push = shove([at[0] - from[0], at[2] - from[2]]);
            sum = [sum[0] + push[0], sum[1] + push[1]];
        }
    }
    sum
}

/// How many of the ticks since `since` a free balloon has climbed when its copy is due, `None`
/// while it isn't. A time that can't be, after a `/time set`, counts as a whole climb.
fn climbed(since: i64, now: i64, near: impl FnOnce() -> bool) -> Option<i64> {
    match now - since {
        t if !(0..CLIMB).contains(&t) => Some(CLIMB),
        t if t >= CLIMB_NEAR && near() => Some(t),
        _ => None,
    }
}

/// Whether a player is close enough to hit something at `at`.
fn player_near(host: &dyn ServerHost, level: LevelRef, at: [f64; 3]) -> bool {
    level.online_players(host).unwrap_or_default().into_iter().filter_map(|p| p.entity().position(host)).any(|p| (0..3).map(|i| (p[i] - at[i]).powi(2)).sum::<f64>() < NEAR * NEAR)
}

/// A free balloon's tick (`EntityBalloon.tick`): it drifts on until something is in its way or
/// pushes it, and once its climb is over its copy goes on from there.
fn rise(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef, saved: &Compound, from: [f64; 3], now: i64) -> Option<EntityRef> {
    let (colour, _) = read(saved);
    let drift = Drift::read(saved);
    let d = drift.unwrap_or(Drift::new(now));
    let off = d.at(now, 0.0);
    let at = std::array::from_fn(|i| from[i] + off[i]);
    let (motion, push) = (d.motion(now), shoved(host, level, at));
    let vel = [motion[0] + push[0], motion[1] + push[1]].map(|v| if v.abs() < 1e-4 { 0.0 } else { v });
    let way = [vel[0], RISE, vel[1]];
    let went = walls(&*host, level, at, way).map_or(way, |boxes| collide(bounds(at), way, &boxes));
    let free = |i: usize| (went[i] - way[i]).abs() < 1e-9;
    // As much as it still rises under a ceiling it rises at once: less than a tick's.
    let rest = if free(1) { 0.0 } else { went[1] };
    let new = Drift { since: now, off: [off[0], off[1] + rest, off[2]], vel: [if free(0) { vel[0] } else { 0.0 }, if free(2) { vel[1] } else { 0.0 }], up: free(1) };
    if drift.is_some() && climbed(d.since, now, || player_near(&*host, level, at)).is_some() && (off.iter().any(|v| v.abs() > 1e-6) || new.up) {
        let to = [at[0], at[1] + rest, at[2]];
        return relocate(host, level, e, to, Drift { off: [0.0; 3], ..new }.state(colour));
    }
    if drift.is_none() || push != [0.0; 2] || new.up != d.up || rest > 1e-6 || new.vel != vel {
        let _ = STATE.set(host.attachments(), Holder::Entity(e.id()), new.state(colour));
    }
    Some(e)
}

/// The game test of [`rise`]: a balloon let go at `at` is as high as it should be after a second.
pub(crate) fn follows(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3]) -> Result<(), String> {
    let mut e = spawn_as(host, level, at, state(0xFF_FF_FF, Tie::Free)).ok_or("no balloon spawned")?;
    for now in 0..=CLIMB {
        let saved = STATE.get_existing(host.attachments(), Holder::Entity(e.id())).ok().flatten().unwrap_or_default();
        let here = e.position(&*host).ok_or("the balloon has no place")?;
        e = rise(host, level, e, &saved, here, now).ok_or("the balloon's copy did not spawn")?;
    }
    let want = [at[0], at[1] + RISE * CLIMB as f64, at[2]];
    let found = e.position(&*host);
    if !found.is_some_and(|p| (0..3).all(|i| (p[i] - want[i]).abs() < 1e-3)) {
        let _ = e.discard(host);
        return Err(format!("the balloon is at {found:?}, expected {want:?}"));
    }
    // A block put over it stops it right under.
    let lid = [at[0].floor() as i32, (want[1] + TOP).floor() as i32 + 1, at[2].floor() as i32];
    let stone = host.block_state_id("minecraft:stone").ok_or("no stone")?;
    let _ = level.set_block(host, lid, stone, mod_api::BlockUpdateFlags::CLIENTS);
    let mut shown = want;
    for now in CLIMB + 1..CLIMB * 4 {
        let saved = STATE.get_existing(host.attachments(), Holder::Entity(e.id())).ok().flatten().unwrap_or_default();
        let here = e.position(&*host).ok_or("the balloon has no place")?;
        let d = Drift::read(&saved).ok_or("the balloon doesn't drift")?.at(now, 0.0);
        shown = std::array::from_fn(|i| here[i] + d[i]);
        e = rise(host, level, e, &saved, here, now).ok_or("the balloon's copy did not spawn")?;
    }
    let _ = e.discard(host);
    level.remove_block(host, lid, false);
    let under = f64::from(lid[1]) - TOP;
    if (shown[1] - under).abs() < 1e-3 { Ok(()) } else { Err(format!("under a block at {lid:?} the balloon is at {shown:?}, expected {under}")) }
}

/// The game test `additions/balloon_popped_by_arrow`: the arrow in flight around `at` pops a
/// balloon put in its way and is spent, and leaves one two blocks beside it.
pub(crate) fn shot(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3]) -> Result<(), String> {
    let around = level.entities_in(&*host, at.map(|v| v - 2.5), at.map(|v| v + 2.5)).unwrap_or_default();
    let arrow = around.into_iter().find(|e| e.kind(&*host).is_some_and(|k| k.id(&*host) == "minecraft:arrow")).ok_or("no arrow flies here")?;
    let [x, y, z] = arrow.position(&*host).ok_or("the arrow has no place")?;
    let put = |z| [x, y - (BOTTOM + TOP) / 2.0, z];
    let hit = spawn_as(host, level, put(z), state(0xFF_FF_FF, Tie::Free)).ok_or("no balloon spawned")?;
    let missed = spawn_as(host, level, put(z + 2.0), state(0xFF_FF_FF, Tie::Free)).ok_or("no second balloon spawned")?;
    let past = struck_at(host, level, missed, put(z + 2.0));
    let popped = struck_at(host, level, hit, put(z));
    let left = [hit, missed, arrow].map(|e| e.is_alive(&*host) == Some(true));
    let _ = missed.discard(host);
    if popped && !past && left == [false, true, false] { Ok(()) } else { Err(format!("popped {popped}, the other {past}; alive: balloon, other, arrow {left:?}")) }
}

/// `entity_interact`: sneak-using a balloon on a living entity ties one to it.
pub fn interact(host: HostSide<'_>, event: &mut mod_api::EntityInteractEvent<'_>) -> Option<InteractionResult> {
    // The server answers alone; the client keeps its own prediction.
    let HostSide::Server(host) = host else { return None };
    let colour = colour_of(&event.stack?.item().id(&*host))?;
    let player = host.players().acting_player()?;
    if player.entity().is_crouching(&*host) != Some(true) || event.kind == ENTITY {
        return None;
    }
    let level = player.level(&*host)?;
    let target = host.entity(event.entity as u32)?;
    host.living(target)?;
    let uuid = target.uuid(host)?;
    // One balloon an entity (`isLatchedTo`).
    if has_balloon(host, uuid) {
        return Some(InteractionResult::Success);
    }
    let at = target.position(&*host)?;
    let height = target.dimensions(&*host).map_or(1.8, |d| d[1]);
    let from = [at[0], at[1] + height + 1.7, at[2]];
    if spawn(host, level, from, colour, Tie::Entity(uuid)) {
        consume(host, player, event.hand);
        placed(host, level, from, Some(player));
    }
    Some(InteractionResult::Success)
}

/// `GameEvent.ENTITY_PLACE`.
fn placed(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3], by: Option<mod_api::PlayerRef>) {
    level.game_event(host, "minecraft:entity_place", at, mod_api::GameEventContext { source_entity: by.map(|p| p.entity()), affected_state: None });
}

fn consume(host: &mut dyn ServerHost, player: mod_api::PlayerRef, hand: mod_api::Hand) {
    if player.game_mode(&*host) == Some(mod_api::GameMode::Creative) {
        return;
    }
    let Some(living) = host.living(player.entity()) else { return };
    let Some(held) = living.hand_item(&*host, hand) else { return };
    let left = held.count().saturating_sub(1);
    let _ = living.set_hand_item(host, hand, (left > 0).then(|| crate::machine::Stack::with_count(&held, left)));
}

/// `attack_entity`: a hit pops a balloon. True when it was one.
pub fn attacked(host: &mut dyn ServerHost, event: &mod_api::AttackEntityEvent<'_>) -> bool {
    if event.kind != ENTITY {
        return false;
    }
    if let (Some(level), Some(e)) = (host.level(event.dimension), host.entity(event.entity as u32)) {
        pop(host, level, e);
        let player = host.acting_player();
        credit(host, player);
    }
    true
}

fn colour_of(item: &str) -> Option<u32> {
    let name = item.strip_prefix("mekanismadditions:")?.strip_suffix("_balloon")?;
    COLOURS.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

struct Item {
    colour: u32,
}

#[mod_api::horizon_part]
impl mod_api::ItemPart for Item {
    /// `BalloonDispenserBehavior`: ties a balloon to a living entity in front without one, else
    /// lets it go in front of the dispenser.
    fn dispense_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::DispenseItemEvent<'_>) -> Option<mod_api::Dispensed> {
        let level = host.level(event.dimension)?;
        let d = event.facing.normal();
        let min: [f64; 3] = std::array::from_fn(|i| f64::from(event.pos[i] + d[i]));
        let mut done = false;
        for e in level.entities_in(&*host, min, min.map(|v| v + 1.0)).unwrap_or_default() {
            if host.living(e).is_none() {
                continue;
            }
            let (Some(uuid), Some(at)) = (e.uuid(host), e.position(&*host)) else { continue };
            let spectator = host.player(uuid).is_some_and(|p| p.is_spectator(&*host) == Some(true));
            if spectator || has_balloon(host, uuid) {
                continue;
            }
            let height = e.dimensions(&*host).map_or(1.8, |d| d[1]);
            if spawn(host, level, [at[0], at[1] + height + 1.7, at[2]], self.colour, Tie::Entity(uuid)) {
                done = true;
                break;
            }
        }
        if !done {
            let at = dispensed_at(event.pos, event.facing);
            done = spawn(host, level, at, self.colour, Tie::Free);
            if done {
                // Where the event is, before `create` adds its (0.5, 3, 0.5).
                placed(host, level, [at[0] - 0.5, at[1] - 3.0, at[2] - 0.5], None);
            }
        }
        let left = event.stack.count().saturating_sub(u32::from(done));
        Some(((left > 0).then(|| crate::machine::Stack::with_count(event.stack, left)), if done { 1000 } else { 1001 }))
    }

    /// Lets a balloon go beside the player (`ItemBalloon.use`).
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return Some(InteractionResult::Success) };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let at = player.entity().position(&*host)?;
        let yaw = player.entity().body_yaw(&*host).or_else(|| player.entity().rotation(&*host).map(|r| r[0])).unwrap_or(0.0).to_radians();
        // `new Vec3(right ? -0.4 : 0.4, 0, 0.3).yRot(-yBodyRot)`, then `create` adds (0.5, 3, 0.5).
        let left_handed = player.entity().main_arm(&*host) == Some(mod_api::MainHand::Left);
        let side = if (event.hand == mod_api::Hand::Main) != left_handed { -0.4 } else { 0.4 };
        let (s, c) = (f64::from(-yaw).sin(), f64::from(-yaw).cos());
        let shift = [side * c + 0.3 * s, 0.0, -side * s + 0.3 * c];
        let pos = [at[0] + shift[0], at[1] - 1.25 + 3.0, at[2] + shift[2]];
        if !spawn(host, level, pos, self.colour, Tie::Free) {
            return Some(InteractionResult::Fail);
        }
        consume(host, player, event.hand);
        placed(host, level, [at[0] + shift[0], at[1], at[2] + shift[2]], Some(player));
        Some(InteractionResult::SuccessServer)
    }

    /// Sneak-used on a block: ties a balloon over it (`ItemBalloon.useOn`).
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.entity().is_crouching(&*host) != Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        let mut pos = event.pos;
        let low = pos.map(f64::from);
        let near = level.entities_in(&*host, low, [low[0] + 1.0, low[1] + 3.0, low[2] + 1.0]).unwrap_or_default();
        if near.iter().any(|e| e.kind(&*host).is_some_and(|k| k.id(&*host) == ENTITY)) {
            return Some(InteractionResult::Fail);
        }
        // `WorldUtils.isValidReplaceableBlock`: air, water, grass, snow and such.
        let gives_way = |pos: [i32; 3]| level.block_state(&*host, pos).is_some_and(|s| mod_api::HostBlockStates::block_states(&*host).replaceable(s) == Some(true));
        if gives_way(pos) {
            pos[1] -= 1;
        }
        let above = |d: i32| [pos[0], pos[1] + d, pos[2]];
        // `Block.canSupportCenter`.
        let holds = level.block_face_sturdy(&*host, pos, mod_api::BlockFace::Up, mod_api::SupportType::Center) == Some(true);
        if !holds || !gives_way(above(1)) || !gives_way(above(2)) {
            return Some(InteractionResult::Fail);
        }
        level.remove_block(host, above(1), false);
        level.remove_block(host, above(2), false);
        let at = [f64::from(pos[0]) + 0.5, f64::from(pos[1]) + 1.8, f64::from(pos[2]) + 0.5];
        if spawn(host, level, at, self.colour, Tie::Block(pos)) {
            consume(host, player, event.hand);
            placed(host, level, pos.map(f64::from), Some(player));
        }
        Some(InteractionResult::Success)
    }
}

/// The balloon's own tick (`EntityBalloon.tick`). Entity parts attach in the native build.
#[cfg(not(target_arch = "wasm32"))]
struct Balloon;

/// Pops the balloon `e`, seen at `shown`, when a projectile crossed it this tick.
fn struck_at(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef, shown: [f64; 3]) -> bool {
    let Some((projectile, owner)) = struck(&*host, level, shown) else { return false };
    pop(host, level, e);
    spent(host, projectile);
    let player = player_of(host, owner);
    credit(host, player);
    true
}

#[cfg(not(target_arch = "wasm32"))]
#[mod_api::horizon_part]
impl mod_api::EntityPart for Balloon {
    fn general_entity_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::GeneralEntityTickEvent<'_>) {
        let e = event.entity;
        let Some(level) = host.level(host.dimension()) else { return };
        let Some(at) = e.position(&*host) else { return };
        let (min, max) = level.height(&*host).unwrap_or((-64, 320));
        if let Some(shown) = place(host, level, e) {
            // `isOutsideBuildHeight`.
            if shown[1] < f64::from(min) || shown[1] >= f64::from(max) {
                return pop(host, level, e);
            }
            if struck_at(host, level, e, shown) {
                return;
            }
            let middle = [shown[0], shown[1] + (BOTTOM + TOP) / 2.0, shown[2]].map(|v| v.floor() as i32);
            if level.block(&*host, middle).is_some_and(|b| hurts(&b.id(&*host))) {
                return pop(host, level, e);
            }
        }
        let saved = STATE.get_existing(host.attachments(), Holder::Entity(e.id())).ok().flatten().unwrap_or_default();
        let (colour, tie) = read(&saved);
        match tie {
            Tie::Block(pos) => {
                if is_air(&*host, level, pos) {
                    let _ = STATE.set(host.attachments(), Holder::Entity(e.id()), state(colour, Tie::Free));
                }
            }
            Tie::Entity(uuid) => {
                let target = level.entity_by_uuid(&*host, mod_api::EntityUuid(uuid)).filter(|t| t.is_alive(&*host) == Some(true));
                let Some(target) = target else {
                    let _ = STATE.set(host.attachments(), Holder::Entity(e.id()), state(colour, Tie::Free));
                    return;
                };
                let (Some(there), Some(want)) = (target.position(&*host), over(&*host, target)) else { return };
                let player = target.uuid(host).and_then(|u| host.player(u));
                let flying = player.and_then(|p| p.abilities(&*host)).is_some_and(|a| a.flying);
                if flying {
                    return follow(host, level, e, &saved, want, false);
                }
                // It moves to its place over the entity from where it was, as far as it can.
                let held = doubles::<3>(&saved, HELD);
                let now = level.game_time(&*host).unwrap_or(0);
                let was = held.or_else(|| last_place(e.id(), now)).or_else(|| {
                    let before = target.previous_position(&*host)?;
                    Some(std::array::from_fn(|i| want[i] - there[i] + before[i]))
                });
                let was = was.unwrap_or(want);
                let way: [f64; 3] = std::array::from_fn(|i| want[i] - was[i]);
                let went = match walls(&*host, level, was, way) {
                    Some(boxes) => collide(bounds(was), way, &boxes),
                    // Too far to look: a teleport takes it along, one caught far off stays.
                    None if held.is_some() => [0.0; 3],
                    None => way,
                };
                let blocked = |i: usize| (went[i] - way[i]).abs() > 1e-7;
                let at: [f64; 3] = std::array::from_fn(|i| was[i] + went[i]);
                follow(host, level, e, &saved, at, (0..3).any(blocked));
                let v = target.velocity(&*host).unwrap_or([0.0; 3]);
                let mut goal = target_elevation(&*host, level, there);
                if blocked(1) {
                    goal = goal.min(at[1] - (want[1] - there[1]));
                }
                let vy = lift(there[1], goal, v[1]);
                match player {
                    Some(p) => {
                        let _ = p.set_velocity(host, [v[0], vy, v[2]]);
                    }
                    None => {
                        let _ = target.set_velocity(host, [v[0], vy, v[2]]);
                    }
                }
            }
            Tie::Free => {
                let now = level.game_time(&*host).unwrap_or(0);
                let _ = rise(host, level, e, &saved, at, now);
            }
        }
    }
}

const FREE_MODEL: &str = "mekanismadditions:item/balloon_free";
const LATCHED_MODEL: &str = "mekanismadditions:item/balloon_latched";

/// The free and the latched model (`AdditionsModelCache.BALLOON_FREE`, `BALLOON`).
static MODELS: Mutex<Option<[ModelRef; 2]>> = Mutex::new(None);
/// Where [`draw`] saw each entity it follows, by id.
static SEEN: LazyLock<Mutex<HashMap<u32, Seen>>> = LazyLock::new(Mutex::default);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// An entity's last two places: a server's client knows only the last one it was told, so the
/// steps between ticks are smoothed here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Seen {
    pub(crate) tick: i64,
    before: [f64; 3],
    at: [f64; 3],
}

impl Seen {
    /// The entity stands at `at` in tick `now`; a jump of over 8 blocks is not smoothed.
    pub(crate) fn step(last: Option<Self>, now: i64, at: [f64; 3]) -> Self {
        match last {
            Some(s) if s.tick == now => Self { at, ..s },
            Some(s) if (0..3).all(|i| (s.at[i] - at[i]).abs() <= 8.0) => Self { tick: now, before: s.at, at },
            _ => Self { tick: now, before: at, at },
        }
    }

    pub(crate) fn place(&self, partial: f64) -> [f64; 3] {
        std::array::from_fn(|i| self.before[i] + (self.at[i] - self.before[i]) * partial)
    }
}

/// `standalone_models`.
pub fn standalone_models(event: &mut mod_api::StandaloneModelsEvent<'_>) {
    event.models.extend([FREE_MODEL.to_owned(), LATCHED_MODEL.to_owned()]);
}

/// `model_baking_completed`: the new handles.
pub fn resolve(host: &dyn ClientHost) {
    let assets = host.render_assets();
    let model = |id: &str| assets.model(&Identifier::parse(id).ok()?).ok();
    *lock(&MODELS) = model(FREE_MODEL).zip(model(LATCHED_MODEL)).map(|(free, latched)| [free, latched]);
}

/// `submit_custom_geometry`: the balloons this client knows of, as `BalloonRenderer` draws them:
/// over the entity it is tied to, else where it is or has risen to.
pub fn draw(host: &dyn ClientHost, event: &mut mod_api::SubmitCustomGeometryEvent<'_>) {
    let Some(models) = *lock(&MODELS) else { return };
    let Some(level) = host.level(host.dimension()) else { return };
    let Ok(balloons) = host.query(&STATE) else { return };
    let (now, partial) = (event.view.game_time, f64::from(event.view.partial_tick));
    let mut seen = lock(&SEEN);
    let mut copies = [vec![], vec![]];
    for row in balloons.iter().filter_map(Result::ok) {
        let AttachmentHolder::Entity(e) = row.holder else { continue };
        if e.level(host).is_some_and(|l| l != level) {
            continue;
        }
        let mut place = |e: EntityRef| {
            let step = Seen::step(seen.get(&e.id()).copied(), now, e.position(host)?);
            seen.insert(e.id(), step);
            Some(step.place(partial))
        };
        let (colour, tie) = read(row.value);
        let over = match tie {
            Tie::Entity(_) if let Some(held) = doubles(row.value, HELD) => {
                let step = Seen::step(seen.get(&e.id()).copied(), now, held);
                seen.insert(e.id(), step);
                Some(step.place(partial))
            }
            Tie::Entity(uuid) => level.entity_by_uuid(host, mod_api::EntityUuid(uuid)).and_then(|t| {
                let [x, y, z] = place(t)?;
                Some([x, y + t.dimensions(host).map_or(1.8, |d| d[1]) + ABOVE_HEAD, z])
            }),
            _ => None,
        };
        let still = || e.position(host).map(|p| {
                let d = Drift::read(row.value).map_or([0.0; 3], |d| d.at(now, partial));
                std::array::from_fn(|i| p[i] + d[i])
            });
        let Some(at) = over.or_else(still) else { continue };
        let sky = level.brightness(host, mod_api::LightLayer::Sky, at.map(|v| v.floor() as i32)).unwrap_or(15).clamp(0, 15);
        // `getBlockLightLevel`: always the brightest.
        let light = mod_api::LightCoords::new(15, sky as u8).unwrap_or(mod_api::LightCoords::FULL_BRIGHT);
        // `BalloonRenderer.submit`: the model's block corner at (-0.5, -1, -0.5).
        let identity = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        copies[usize::from(tie != Tie::Free)].push(mod_api::ModelInstance::new([at[0] - 0.5, at[1] - 1.0, at[2] - 0.5], identity, 0xFF00_0000 | colour, light, mod_api::Overlay::NONE));
    }
    seen.retain(|_, s| s.tick == now);
    for (model, copies) in models.into_iter().zip(copies) {
        if !copies.is_empty() {
            let _ = event.draw.draw_model_instances(model, &copies);
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let _ = DUST.set(r.particle_key("minecraft:dust"));
    // The full id: a bare path lands in the mod's own namespace (`mekanism:balloon`), which left
    // `mekanismadditions:balloon` (the renderer's and the spawner's id) with no entity type.
    let _ = r.declare_general_entity(ENTITY, mod_api::GeneralEntityCategory::Misc, WIDTH, TOP, mod_api::GeneralSavePolicy::Save, true, 10, 1, 1, &[]);
    // `EntityBalloon.isPickable`: off by default, and then no player can hit it.
    let _ = r.set_general_entity_pickable(ENTITY, true);
    #[cfg(not(target_arch = "wasm32"))]
    r.entity_part(ENTITY, Balloon);
    for (name, colour) in COLOURS {
        let key = r.item_key(&format!("mekanismadditions:{name}_balloon"));
        r.item_part(key, Item { colour });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_arrow_through_a_balloon_hits_it() {
        let at = [0.5, 64.0, 0.5];
        assert!(crosses([-2.0, 64.5, 0.5], [1.5, 64.5, 0.5], at, 0.0), "through it");
        assert!(!crosses([-2.0, 64.5, 0.5], [-1.0, 64.5, 0.5], at, 0.0), "short of it");
        assert!(!crosses([-2.0, 64.1, 0.5], [1.5, 64.1, 0.5], at, 0.0), "under its box");
        assert!(crosses([-2.0, 64.1, 0.5], [1.5, 64.1, 0.5], at, MARGIN), "within a projectile's margin");
        assert!(crosses([0.5, 60.0, 0.5], [0.5, 66.0, 0.5], at, 0.0), "from below");
        assert!(!harmless("minecraft:arrow") && harmless("minecraft:splash_potion"));
    }

    #[test]
    fn a_trident_strikes_without_a_projectile_handle() {
        assert!(strikes("minecraft:trident", true) && strikes("minecraft:trident", false) && strikes("minecraft:arrow", true));
        assert!(!strikes("minecraft:item", false) && !strikes("minecraft:splash_potion", true));
    }

    #[test]
    fn a_blast_reaches_twice_its_radius() {
        assert!(reaches([0.0; 3], 4.0, [8.0, 0.0, 0.0]) && !reaches([0.0; 3], 4.0, [8.0, 1.0, 0.0]));
    }

    #[test]
    fn a_balloon_near_a_player_moves_more_often() {
        assert_eq!((climbed(100, 104, || true), climbed(100, 105, || true), climbed(100, 105, || false)), (None, Some(5), None));
        assert_eq!((climbed(100, 120, || false), climbed(100, 50, || true)), (Some(CLIMB), Some(CLIMB)));
    }

    #[test]
    fn a_dispenser_lets_balloons_go_on_its_front() {
        use mod_api::Direction;
        assert_eq!(dispensed_at([0, 64, 0], Direction::Up), [0.5, 66.5, 0.5]);
        assert_eq!(dispensed_at([0, 64, 0], Direction::Down), [0.5, 63.0, 0.5]);
        assert_eq!(dispensed_at([0, 64, 0], Direction::North), [0.5, 65.5, 0.0]);
        assert_eq!(dispensed_at([0, 64, 0], Direction::East), [1.0, 65.5, 0.5]);
    }

    #[test]
    fn state_round_trips_colour_and_tie() {
        for tie in [Tie::Free, Tie::Block([3, -60, 7]), Tie::Entity(0x0123_4567_89AB_CDEF_FEDC_BA98_7654_3210)] {
            assert_eq!(read(&state(0xC9071F, tie)), (0xC9071F, tie));
        }
        assert_eq!(colour_of("mekanismadditions:dark_red_balloon"), Some(0xC9071F));
        assert_eq!(colour_of("mekanismadditions:balloon"), None);
    }

    #[test]
    fn a_free_balloon_rises_for_a_second_between_copies() {
        let d = Drift::new(100);
        let c = d.state(0x40_40_40);
        assert_eq!((read(&c), Drift::read(&c)), ((0x40_40_40, Tie::Free), Some(d)));
        assert_eq!(Drift::read(&state(0x40_40_40, Tie::Free)), None);
        assert!((d.at(110, 0.5)[1] - RISE * 10.5).abs() < 1e-9);
        assert_eq!((d.at(130, 0.0)[1], d.at(99, 0.0)[1]), (RISE * CLIMB as f64, 0.0));
        // One let go before the drift was kept.
        let mut old = state(1, Tie::Free);
        old.insert("rising".into(), Tag::Long(100));
        assert_eq!(Drift::read(&old), Some(d));
    }

    #[test]
    fn a_pushed_balloon_slides_and_slows() {
        let d = Drift { vel: [0.05, 0.0], ..Drift::new(0) };
        // Tick by tick: move, then slow down.
        let (mut x, mut v) = (0.0, 0.05);
        for _ in 0..12 {
            x += v;
            v *= DRAG;
        }
        assert!((d.at(12, 0.0)[0] - x).abs() < 1e-9 && (d.motion(12)[0] - v).abs() < 1e-9);
        // `Entity.push`: 0.05 at most, away.
        assert!((shove([1.5, 0.0])[0] - 0.05).abs() < 1e-9 && shove([-0.3, 0.0])[0] < 0.0);
        assert_eq!(shove([0.005, 0.0]), [0.0; 2]);
    }

    #[test]
    fn blocks_stop_a_balloon() {
        let ceiling = [[0.0, 66.0, 0.0, 1.0, 67.0, 1.0]];
        let at = [0.5, 65.0, 0.5];
        let up = collide(bounds(at), [0.0, 0.8, 0.0], &ceiling);
        assert!((up[1] - 0.275).abs() < 1e-9, "{up:?}");
        assert_eq!(collide(bounds(at), [0.0, 0.1, 0.0], &ceiling)[1], 0.1);
        // Its corner catches one beside it as well.
        assert!(collide(bounds([1.1, 65.0, 0.5]), [0.0, 0.8, 0.0], &ceiling)[1] < 0.3);
        assert_eq!(collide(bounds([1.3, 65.0, 0.5]), [0.0, 0.8, 0.0], &ceiling)[1], 0.8);
        // A lintel ahead holds one back while what is under it goes on.
        let lintel = [[1.0, 65.0, 0.0, 2.0, 67.0, 1.0]];
        let held = collide(bounds(at), [0.6, 0.0, 0.0], &lintel);
        assert!((held[0] - 0.3).abs() < 1e-9, "{held:?}");
    }

    #[test]
    fn a_tied_entity_floats_one_block_over_the_ground() {
        assert_eq!(lift(64.0, 66.0, 0.0), 0.04, "below: pulled up at least 0.04");
        assert!((lift(64.0, 66.0, 0.2) - 0.203).abs() < 1e-9, "keeps rising faster");
        assert_eq!(lift(66.5, 66.0, 0.0), -0.04, "above: let down");
        assert_eq!(lift(66.05, 66.0, 0.3), 0.0, "there: held");
    }

    #[test]
    fn a_remote_balloon_is_smoothed_between_ticks() {
        let s = Seen::step(None, 10, [0.0, 64.0, 0.0]);
        assert_eq!(s.place(0.5), [0.0, 64.0, 0.0]);
        let s = Seen::step(Some(s), 11, [1.0, 64.0, 0.0]);
        let s = Seen::step(Some(s), 11, [1.0, 64.0, 0.0]);
        assert_eq!(s.place(0.5), [0.5, 64.0, 0.0], "a second frame of the tick keeps the step");
        assert_eq!(Seen::step(Some(s), 12, [99.0, 64.0, 0.0]).place(0.0), [99.0, 64.0, 0.0], "a teleport jumps");
    }
}
