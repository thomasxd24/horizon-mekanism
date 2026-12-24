//! Additions' balloons (`EntityBalloon`, `ItemBalloon`, `BalloonRenderer`).
//!
//! - Using a balloon lets one go beside you; it rises 0.04 blocks a tick (`EntityBalloon.tick`'s
//!   free branch: motion times 1.02, capped at 0.2, then its vertical motion reset to 0.04).
//! - Sneak-using it on a block with two free blocks above ties it there (`useOn`): it stays until
//!   the block goes.
//! - Sneak-using it on a living entity ties it to that entity (`interactLivingEntity`): it rides
//!   0.8 blocks over the entity's head and pulls it up to float one block over the ground below
//!   it, or lets it down when higher (`getTargetElevation`), never for a player flying.
//! - Hitting it, or leaving the world's height, pops it (`pop`).
//!
//! The balloon is a general entity type of the port's (`mekanismadditions:balloon`, 0.4 by 0.45
//! blocks); its colour and what it is tied to are its attachment, synced so clients draw
//! Mekanism's free or latched balloon model in its colour.
//!
//! Two things draw it. Where the client runs the world itself, Horizon calls [`Renderer`]. On a
//! server's client it doesn't: general entities arrive in a table of their own there, which
//! Horizon's entity drawing never reads. So [`draw_remote`] draws the model at each balloon the
//! client knows of and [`Renderer`] was not just asked for.
//!
//! Adapted: no dispenser behaviour; no dust particles when it pops (the sound plays); its
//! ground under a tied entity is found as the first non-air block below, taken as a full block.

// The tick's helpers serve the native build's entity part only.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use mod_api::{
    AttachmentCodec, AttachmentError, AttachmentHolder, AttachmentQueries, AttachmentType, ClientHost, Compound, EntityRef, EntitySpawn, Holder, HostSide, Identifier, InteractionResult, LevelRef,
    ModelRef, Registrar, ServerHost, SpawnBody, Tag,
};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

pub const ENTITY: &str = "mekanismadditions:balloon";
const POP_SOUND: &str = "mekanismadditions:entity.balloon.pop";
/// The rise of a free balloon each tick (0.04 times 1.02, `EntityBalloon.tick`).
pub const RISE: f64 = 0.04 * 1.02;
/// How far above a tied entity's head it floats (`getAddedHeight`).
pub const ABOVE_HEAD: f64 = 0.8;
/// How far off its place over a flying player a balloon may be held by blocks.
const LEFT_BEHIND: f64 = 2.0;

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

/// One block above the first solid block under `at` (`getTargetElevation`).
fn target_elevation(host: &dyn mod_api::Host, level: LevelRef, at: [f64; 3]) -> f64 {
    let (x, z) = (at[0].floor() as i32, at[2].floor() as i32);
    let mut y = at[1].floor() as i32;
    let bottom = level.height(host).map_or(-64, |(min, _)| min);
    while y > bottom {
        if !is_air(host, level, [x, y, z]) {
            return f64::from(y) + 2.0;
        }
        y -= 1;
    }
    0.0
}

fn spawn(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3], colour: u32, tie: Tie) -> bool {
    let Some(e) = level.spawn_entity(host, ENTITY, at, &EntitySpawn::new(SpawnBody::General)) else { return false };
    STATE.set(host.attachments(), Holder::Entity(e.id()), state(colour, tie)).is_ok()
}

fn pop(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef) {
    if let Some(at) = e.position(&*host) {
        let _ = level.play_sound(host, POP_SOUND, at, mod_api::SoundSource::Neutral, 1.0, 1.0);
    }
    let _ = e.discard(host);
}

/// Puts a balloon at `want` (`setPos`). `EntityRef::teleport_to` answers true but leaves an
/// entity of a mod's type where it is, so it moves there; blocks can hold it back, which
/// `setPos` doesn't care about, so one left behind is replaced by its copy over there.
fn follow(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef, want: [f64; 3], (colour, tie): (u32, Tie)) {
    let Some(at) = e.position(&*host) else { return };
    let _ = e.move_self(host, std::array::from_fn(|i| want[i] - at[i]));
    let left_behind = e.position(&*host).is_none_or(|p| (0..3).any(|i| (want[i] - p[i]).abs() > LEFT_BEHIND));
    if left_behind && spawn(host, level, want, colour, tie) {
        let _ = e.discard(host);
    }
}

/// The game test of [`follow`]: a balloon at `at` told to be two blocks higher is there.
pub(crate) fn follows(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3]) -> Result<(), String> {
    let e = level.spawn_entity(host, ENTITY, at, &EntitySpawn::new(SpawnBody::General)).ok_or("no balloon spawned")?;
    let want = [at[0], at[1] + 2.0, at[2]];
    follow(host, level, e, want, (0xFF_FF_FF, Tie::Free));
    let found = e.position(&*host);
    let _ = e.discard(host);
    match found {
        Some(p) if (0..3).all(|i| (p[i] - want[i]).abs() < 1e-3) => Ok(()),
        p => Err(format!("the balloon is at {p:?}, expected {want:?}")),
    }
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
    let tied = host.query(&STATE).ok().is_some_and(|q| q.iter().filter_map(Result::ok).any(|row| read(row.value).1 == Tie::Entity(uuid)));
    if tied {
        return Some(InteractionResult::Success);
    }
    let at = target.position(&*host)?;
    let height = target.dimensions(&*host).map_or(1.8, |d| d[1]);
    if spawn(host, level, [at[0], at[1] + height + 1.7, at[2]], colour, Tie::Entity(uuid)) {
        consume(host, player, event.hand);
    }
    Some(InteractionResult::Success)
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
    /// Lets a balloon go beside the player (`ItemBalloon.use`).
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return Some(InteractionResult::Success) };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let at = player.entity().position(&*host)?;
        let yaw = player.entity().rotation(&*host).map_or(0.0_f32, |r| r[0]).to_radians();
        // `new Vec3(right ? -0.4 : 0.4, 0, 0.3).yRot(-yBodyRot)`, then `create` adds (0.5, 3, 0.5).
        let side = if event.hand == mod_api::Hand::Main { -0.4 } else { 0.4 };
        let (s, c) = (f64::from(-yaw).sin(), f64::from(-yaw).cos());
        let shift = [side * c + 0.3 * s, 0.0, -side * s + 0.3 * c];
        let pos = [at[0] + shift[0], at[1] - 1.25 + 3.0, at[2] + shift[2]];
        if !spawn(host, level, pos, self.colour, Tie::Free) {
            return Some(InteractionResult::Fail);
        }
        consume(host, player, event.hand);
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
        if is_air(&*host, level, pos) {
            pos[1] -= 1;
        }
        let above = |d: i32| [pos[0], pos[1] + d, pos[2]];
        if is_air(&*host, level, pos) || !is_air(&*host, level, above(1)) || !is_air(&*host, level, above(2)) {
            return Some(InteractionResult::Fail);
        }
        let near = level.entities_in(&*host, [f64::from(pos[0]), f64::from(pos[1]), f64::from(pos[2])], [f64::from(pos[0]) + 1.0, f64::from(pos[1]) + 3.0, f64::from(pos[2]) + 1.0]).unwrap_or_default();
        if near.iter().any(|e| e.kind(&*host).is_some_and(|k| k.id(&*host) == ENTITY)) {
            return Some(InteractionResult::Fail);
        }
        let at = [f64::from(pos[0]) + 0.5, f64::from(pos[1]) + 1.8, f64::from(pos[2]) + 0.5];
        if spawn(host, level, at, self.colour, Tie::Block(pos)) {
            consume(host, player, event.hand);
        }
        Some(InteractionResult::Success)
    }
}

/// The balloon's own tick (`EntityBalloon.tick`). Entity parts attach in the native build.
#[cfg(not(target_arch = "wasm32"))]
struct Balloon;

#[cfg(not(target_arch = "wasm32"))]
#[mod_api::horizon_part]
impl mod_api::EntityPart for Balloon {
    fn general_entity_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::GeneralEntityTickEvent<'_>) {
        let e = event.entity;
        let Some(level) = host.level(host.dimension()) else { return };
        let Some(at) = e.position(&*host) else { return };
        let (min, max) = level.height(&*host).unwrap_or((-64, 320));
        if at[1] < f64::from(min) - 64.0 || at[1] >= f64::from(max) {
            return pop(host, level, e);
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
                let Some(there) = target.position(&*host) else { return };
                let height = target.dimensions(&*host).map_or(1.8, |d| d[1]);
                let want = [there[0], there[1] + height + ABOVE_HEAD, there[2]];
                let player = target.uuid(host).and_then(|u| host.player(u));
                let flying = player.and_then(|p| p.abilities(&*host)).is_some_and(|a| a.flying);
                if flying {
                    follow(host, level, e, want, (colour, tie));
                    return;
                }
                let _ = e.move_self(host, [want[0] - at[0], want[1] - at[1], want[2] - at[2]]);
                let v = target.velocity(&*host).unwrap_or([0.0; 3]);
                let vy = lift(there[1], target_elevation(&*host, level, there), v[1]);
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
                let _ = e.move_self(host, [0.0, RISE, 0.0]);
            }
        }
    }
}

/// Mekanism's balloon model (`balloon_free.json`, `balloon_latched.json`): the string, then the
/// knot, the neck and the balloon, in 16ths of a block, tinted with the colour.
const STRING_FREE: ([f32; 3], [f32; 3], [f32; 4]) = ([4.5, 3.0, 8.0], [8.5, 19.0, 8.0], [12.0, 0.0, 16.0, 16.0]);
const STRING_LATCHED: ([f32; 3], [f32; 3], [f32; 4]) = ([7.5, 3.0, 8.0], [8.5, 19.0, 8.0], [0.0, 0.0, 1.0, 16.0]);
/// Box, then its faces' uvs (down, up, north, south, west, east; none for a face not drawn).
type BalloonBox = ([f32; 3], [f32; 3], [Option<[f32; 4]>; 6]);
const BODY: [BalloonBox; 3] = [
    ([7.5, 20.0, 7.5], [8.5, 20.5, 8.5], [None, None, Some([0.0, 0.0, 1.0, 1.0]), Some([0.0, 0.0, 1.0, 1.0]), Some([0.0, 0.0, 1.0, 1.0]), Some([0.0, 0.0, 1.0, 1.0])]),
    ([7.0, 19.0, 7.0], [9.0, 20.0, 9.0], [Some([8.0, 2.0, 10.0, 4.0]), Some([3.0, 7.0, 5.0, 9.0]), Some([3.0, 7.0, 5.0, 8.0]), Some([3.0, 7.0, 5.0, 8.0]), Some([3.0, 7.0, 5.0, 8.0]), Some([3.0, 7.0, 5.0, 8.0])]),
    ([5.0, 20.5, 5.0], [11.0, 27.5, 11.0], [Some([6.0, 0.0, 12.0, 6.0]), Some([0.0, 0.0, 6.0, 6.0]), Some([0.0, 6.0, 6.0, 13.0]), Some([0.0, 6.0, 6.0, 13.0]), Some([6.0, 6.0, 12.0, 13.0]), Some([6.0, 6.0, 12.0, 13.0])]),
];
const SPRITE: &str = "mekanismadditions:entity/balloon";
const STRING_SPRITE: &str = "mekanismadditions:entity/balloon_string";

struct Renderer;

impl mod_api::EntityRenderer for Renderer {
    fn submit(&self, entity: &mod_api::EntityRenderState, draw: &mut dyn mod_api::BlockEntityDrawContext) -> Result<(), String> {
        let now = draw.game_time();
        lock(&DRAWN).insert(entity.id, now);
        let colour = match entity.values.get("mekanismadditions:color") {
            Some(Tag::Int(c)) => *c as u32 & 0xFF_FF_FF,
            _ => 0xFF_FF_FF,
        };
        let latched = matches!(entity.values.get("mekanismadditions:latched"), Some(Tag::Byte(1)));
        // `BalloonRenderer.submit`: the model's block corner at (-0.5, -1, -0.5).
        draw.push();
        draw.translate([-0.5, -1.0, -0.5]);
        draw.unlit(true);
        let (from, to, uv) = if latched { STRING_LATCHED } else { STRING_FREE };
        let flipped = [uv[2], uv[1], uv[0], uv[3]];
        let s = |uv: [f32; 4]| Some(mod_api::CubeFace::new(STRING_SPRITE).with_uv(uv));
        draw.cube(from, to, [None, None, s(uv), s(flipped), None, None], 0xFF_FF_FF);
        for (from, to, faces) in BODY {
            let faces = faces.map(|f| f.map(|uv| mod_api::CubeFace::new(SPRITE).with_uv(uv)));
            draw.cube(from, to, faces, colour);
        }
        draw.unlit(false);
        draw.pop();
        Ok(())
    }
}

/// Notes each balloon's colour and whether it is tied on its frame.
struct Values;

impl mod_api::EntityRenderStateModifier for Values {
    fn modify(&self, host: &dyn mod_api::ClientHost, entity: EntityRef, values: &mut mod_api::EntityRenderStateValues) -> Result<(), String> {
        let found = host.query(&STATE).ok().and_then(|q| q.get(mod_api::AttachmentHolder::Entity(entity)).ok().flatten());
        let (colour, tie) = found.as_ref().map_or((0xFF_FF_FF, Tie::Free), read);
        values.set("mekanismadditions:color", Tag::Int(colour as i32));
        values.set("mekanismadditions:latched", Tag::Byte(i8::from(tie != Tie::Free)));
        Ok(())
    }
}

pub fn register_renderers(event: &mut mod_api::RegisterEntityRenderersEvent<'_>) {
    event.renderers.register(ENTITY.to_owned(), Arc::new(Renderer));
}

const FREE_MODEL: &str = "mekanismadditions:item/balloon_free";
const LATCHED_MODEL: &str = "mekanismadditions:item/balloon_latched";

/// The free and the latched model (`AdditionsModelCache.BALLOON_FREE`, `BALLOON`).
static MODELS: Mutex<Option<[ModelRef; 2]>> = Mutex::new(None);
/// When (in game time) [`Renderer`] last drew each balloon, by entity id.
static DRAWN: LazyLock<Mutex<HashMap<u32, i64>>> = LazyLock::new(Mutex::default);
/// Where [`draw_remote`] saw each entity it follows, by id.
static SEEN: LazyLock<Mutex<HashMap<u32, Seen>>> = LazyLock::new(Mutex::default);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// An entity's last two places: a server's client knows only the last one it was told, so the
/// steps between ticks are smoothed here.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seen {
    tick: i64,
    before: [f64; 3],
    at: [f64; 3],
}

impl Seen {
    /// The entity stands at `at` in tick `now`; a jump of over 8 blocks is not smoothed.
    fn step(last: Option<Self>, now: i64, at: [f64; 3]) -> Self {
        match last {
            Some(s) if s.tick == now => Self { at, ..s },
            Some(s) if (0..3).all(|i| (s.at[i] - at[i]).abs() <= 8.0) => Self { tick: now, before: s.at, at },
            _ => Self { tick: now, before: at, at },
        }
    }

    fn place(&self, partial: f64) -> [f64; 3] {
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

/// `submit_custom_geometry`: the balloons of a server this client plays on, as
/// `BalloonRenderer` draws them: over the entity it is tied to, else where it is.
pub fn draw_remote(host: &dyn ClientHost, event: &mut mod_api::SubmitCustomGeometryEvent<'_>) {
    let Some(models) = *lock(&MODELS) else { return };
    let Some(level) = host.level(host.dimension()) else { return };
    let Ok(balloons) = host.query(&STATE) else { return };
    let (now, partial) = (event.view.game_time, f64::from(event.view.partial_tick));
    let mut seen = lock(&SEEN);
    let mut drawn = lock(&DRAWN);
    drawn.retain(|_, tick| (now - *tick).abs() <= 5);
    let mut copies = [vec![], vec![]];
    for row in balloons.iter().filter_map(Result::ok) {
        let AttachmentHolder::Entity(e) = row.holder else { continue };
        if drawn.contains_key(&e.id()) || e.level(host).is_some_and(|l| l != level) {
            continue;
        }
        let mut place = |e: EntityRef| {
            let step = Seen::step(seen.get(&e.id()).copied(), now, e.position(host)?);
            seen.insert(e.id(), step);
            Some(step.place(partial))
        };
        let (colour, tie) = read(row.value);
        let over = match tie {
            Tie::Entity(uuid) => level.entity_by_uuid(host, mod_api::EntityUuid(uuid)).and_then(|t| {
                let [x, y, z] = place(t)?;
                Some([x, y + t.dimensions(host).map_or(1.8, |d| d[1]) + ABOVE_HEAD, z])
            }),
            _ => None,
        };
        let Some(at) = over.or_else(|| place(e)) else { continue };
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

pub fn register_modifiers(event: &mut mod_api::RegisterEntityRenderStateModifiersEvent<'_>) {
    event.modifiers.register(ENTITY.to_owned(), Arc::new(Values));
}

pub fn register(r: &mut dyn Registrar) {
    // The full id: a bare path lands in the mod's own namespace (`mekanism:balloon`), which left
    // `mekanismadditions:balloon` (the renderer's and the spawner's id) with no entity type.
    let _ = r.declare_general_entity(ENTITY, mod_api::GeneralEntityCategory::Misc, 0.4, 0.45, mod_api::GeneralSavePolicy::Save, true, 10, 1, 1, &[]);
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
    fn state_round_trips_colour_and_tie() {
        for tie in [Tie::Free, Tie::Block([3, -60, 7]), Tie::Entity(0x0123_4567_89AB_CDEF_FEDC_BA98_7654_3210)] {
            assert_eq!(read(&state(0xC9071F, tie)), (0xC9071F, tie));
        }
        assert_eq!(colour_of("mekanismadditions:dark_red_balloon"), Some(0xC9071F));
        assert_eq!(colour_of("mekanismadditions:balloon"), None);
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
