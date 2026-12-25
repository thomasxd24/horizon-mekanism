//! The laser and the laser amplifier (`TileEntityBasicLaser`, `TileEntityLaser`,
//! `TileEntityLaserAmplifier`, `TileEntityLaserReceptor`).
//!
//! A laser takes energy (80, four ticks of its use) and fires 20 a tick out of its front, up to
//! 64 blocks, at the first block in the way. A laser amplifier takes what lasers fire into it
//! (up to 5,000,000) and fires all it holds the same way each tick its redstone control lets it;
//! a sneaking configurator click steps that control through ignored, normal, inverted and pulse
//! (Mekanism sets it in the amplifier's screen). Entities in the beam are set on fire and hurt,
//! half a heart for every 2,500 it carries, each taking from the beam what it took in damage.
//! What is left hits the block: an amplifier takes what fits, a fusion reactor's laser focus
//! matrix takes it all as heat, and any other block is dug once 100,000 per point of hardness
//! has hit it, dropping as to an atomic disassembler, with chips flying from it meanwhile. Each
//! tick's beam goes to the level's players, whose clients draw it for 5 ticks ([`draw`]).
//!
//! The laser tractor beam (`TileEntityLaserTractorBeam`) takes beams as an amplifier does (up to
//! 5,000,000) and fires all it holds every tick; what its beam digs, and dropped items its beam
//! touches, go into its 27 slots, the rest dropping two blocks in front of it. With an
//! experience containment upgrade in its upgrade slot, the experience of what it digs is kept
//! (`storedExperience`) until a player takes it with the screen's button; without one, dug
//! blocks drop their experience as usual.

use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockFace, BlockKey, BlockShapeKind, BlockState, ClipBlock, ClipFluid, Compound, Direction, Host, Identifier, InteractionResult, LevelRef, LevelSide, ModEnergyBuffer, PayloadCodec, PayloadId,
    PipelineBlend, PipelineDrawError, PipelineQuad, PipelineTexture, RandomSource as _, Registrar, RenderPipeline, RenderPipelineRef, ServerHost, Tag, ToClient, WorldDepth,
};
use crate::machine::Stack as _;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// `usage.laser`, and the storage machines get: four ticks of it (`AttributeEnergy`).
pub fn laser_usage() -> i64 {
    crate::config::usage::LASER.get()
}
pub fn laser_storage() -> i64 {
    laser_usage() * 4
}
/// `storage.laserAmplifier`.
pub fn amplifier_storage() -> i64 {
    crate::config::storage::LASER_AMPLIFIER.get()
}
/// `storage.laserTractorBeam`.
pub fn tractor_storage() -> i64 {
    crate::config::storage::LASER_TRACTOR_BEAM.get()
}
/// The tractor beam's slots: three rows of nine from 8,16.
pub(crate) const TRACTOR_SLOTS: usize = 27;
/// The tractor beam's upgrade input and output (`AttributeUpgradeSupport.XP_CONTAINMENT_ONLY`).
const UPGRADES: [usize; 2] = [TRACTOR_SLOTS, TRACTOR_SLOTS + 1];
const XP_UPGRADE: &str = "mekanism:xp_containment";
/// The tractor beam's menu data: energy (4), whether the upgrade is in, stored experience (2).
pub(crate) const TRACTOR_DATA: usize = 7;
/// The screen's button that gives the stored experience (`GuiXpContainmentTab`).
/// `GuiXpContainmentTab(false, 90, false)`: on the right edge at 90 - 28 (no recipe book),
/// 26 × 18.
const XP_TAB: [f32; 4] = [176.0, 62.0, 26.0, 18.0];
/// `SpecialColors.TAB_XP_CONTAINMENT`.
pub(crate) const XP_TAB_COLOR: u32 = 0xFF_80_FF_20;
/// The menu button that collects the stored experience (`GuiInteraction.COLLECT_XP`).
const XP_COLLECT: i32 = 0;

fn tractor_spec() -> crate::machine_screen::Spec {
    crate::machine_screen::Spec { redstone: false, ..crate::machine_screen::Spec::with("laser_tractor_beam", 0, UPGRADES, false) }
}
/// `general.laserRange`.
pub fn range() -> i32 {
    crate::config::general::LASER_RANGE.get() as i32
}
/// `general.laserEnergyPerHardness`, `general.laserEnergyPerDamage`.
pub fn energy_per_hardness() -> f64 {
    crate::config::general::LASER_ENERGY_PER_HARDNESS.get() as f64
}
pub fn energy_per_damage() -> f64 {
    crate::config::general::LASER_ENERGY_PER_DAMAGE.get() as f64
}
/// `RedstoneControl`, in Mekanism's order.
const CONTROLS: [&str; 4] = ["disabled", "high", "low", "pulse"];

struct Keys {
    laser: BlockKey,
    amplifier: BlockKey,
    tractor: BlockKey,
    disassembler: mod_api::ItemKey,
    chip: mod_api::ParticleKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

/// Whether `block` is the laser amplifier (its redstone control rides on configuration cards).
pub fn is_amplifier(block: mod_api::BlockKey) -> bool {
    KEYS.get().is_some_and(|k| k.amplifier == block)
}

/// Whether an amplifier with redstone control `control` may fire (`canFunction`).
pub fn can_fire(control: &str, powered: bool, was_powered: bool) -> bool {
    match control {
        "high" => powered,
        "low" => !powered,
        "pulse" => powered && !was_powered,
        _ => true,
    }
}

fn text(data: &Compound, key: &str) -> Option<String> {
    match data.get(&key.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// `getEnergyScale`: the beam's width, 0.1 to 0.6.
pub fn beam_width(energy: i64) -> f64 {
    (energy as f64 / laser_usage() as f64 / 10.0).min(0.6)
}

/// The angle between where something at `at` looks (`yaw`, its head's) and `from`
/// (`TileEntityBasicLaser.getAngle`).
fn angle_to(yaw: f32, at: [f64; 3], from: [f64; 3]) -> f64 {
    let r = f64::from(yaw).to_radians();
    let to = [from[0] - at[0], from[2] - at[2]];
    let far = to[0].hypot(to[1]);
    if far < 1e-4 {
        return std::f64::consts::FRAC_PI_2;
    }
    ((-r.sin() * to[0] + r.cos() * to[1]) / far).clamp(-1.0, 1.0).acos()
}

fn number(t: &Tag) -> Option<f64> {
    Some(match t {
        Tag::Byte(v) => f64::from(*v),
        Tag::Short(v) => f64::from(*v),
        Tag::Int(v) => f64::from(*v),
        Tag::Long(v) => *v as f64,
        Tag::Float(v) => f64::from(f32::from_bits(*v)),
        Tag::Double(v) => f64::from_bits(*v),
        _ => return None,
    })
}

/// An item's `minecraft:blocks_attacks`, as far as a laser asks it.
#[derive(Debug, PartialEq)]
struct Blocks {
    /// Each reduction's widest angle in degrees, the damage types it is for, base and factor.
    reductions: Vec<(f64, Option<Tag>, f32, f32)>,
    /// `item_damage`: threshold, base and factor.
    wear: [f32; 3],
    bypassed_by: Option<Tag>,
}

impl Blocks {
    fn read(tag: &Tag) -> Option<Self> {
        let Tag::Compound(c) = tag else { return None };
        let num = |c: &Compound, key: &str, or: f64| c.get(&key.into()).and_then(number).unwrap_or(or);
        let reductions = match c.get(&"damage_reductions".into()) {
            Some(Tag::List(list)) => list
                .iter()
                .filter_map(|t| match t {
                    Tag::Compound(c) => Some((num(c, "horizontal_blocking_angle", 90.0), c.get(&"type".into()).cloned(), num(c, "base", 0.0) as f32, num(c, "factor", 0.0) as f32)),
                    _ => None,
                })
                .collect(),
            _ => vec![(90.0, None, 0.0, 1.0)],
        };
        let wear = match c.get(&"item_damage".into()) {
            Some(Tag::Compound(c)) => [num(c, "threshold", 0.0), num(c, "base", 0.0), num(c, "factor", 0.0)].map(|v| v as f32),
            _ => [1.0, 0.0, 1.0],
        };
        Some(Self { reductions, wear, bypassed_by: c.get(&"bypassed_by".into()).cloned() })
    }

    /// `resolveBlockedDamage`: how much of `damage` from `angle` it takes.
    fn blocked(&self, damage: f32, angle: f64, of_type: impl Fn(&Tag) -> bool) -> f32 {
        let all: f32 = self
            .reductions
            .iter()
            .filter(|(widest, kind, ..)| angle <= widest.to_radians() && kind.as_ref().is_none_or(&of_type))
            .map(|(_, _, base, factor)| (base + factor * damage).clamp(0.0, damage))
            .sum();
        all.clamp(0.0, damage)
    }

    /// `ItemDamageFunction.apply`: its wear for blocking `damage`.
    fn wear(&self, damage: f32) -> i32 {
        let [threshold, base, factor] = self.wear;
        if damage < threshold { 0 } else { (base + factor * damage).floor() as i32 }
    }
}

const DAMAGE: &str = "mekanism:laser";

/// Whether the laser's damage type is in `set`: an id, a `#tag` or a list of ids.
fn damage_in(host: &dyn Host, set: &Tag) -> bool {
    match set {
        Tag::String(s) => match s.to_string_lossy().strip_prefix('#') {
            Some(tag) => mod_api::Identifier::parse(tag).ok().and_then(|t| host.tags().key(&t)).is_some_and(|t| host.tags().damage_type_in_tag(DAMAGE, t) == Some(true)),
            None => s.to_string_lossy() == DAMAGE,
        },
        Tag::List(list) => list.iter().any(|t| damage_in(host, t)),
        _ => false,
    }
}

/// `damageShield`: how much of `damage` from `from` the raised shield of `living` takes, which
/// wears for it. None without one, and for one that says nothing of what goes past it.
fn damage_shield(host: &mut dyn ServerHost, level: LevelRef, living: mod_api::LivingRef, from: [f64; 3], damage: f32) -> Option<f32> {
    if living.is_blocking(&*host) != Some(true) {
        return None;
    }
    let entity = living.entity();
    let hand = living.used_item_hand(&*host)?;
    let shield = living.hand_item(&*host, hand)?;
    let blocks = Blocks::read(&crate::dictionary::component(&*host, &shield, "minecraft:blocks_attacks")?)?;
    if blocks.bypassed_by.as_ref().is_none_or(|set| damage_in(&*host, set)) {
        return None;
    }
    let yaw = entity.head_yaw(&*host).or_else(|| entity.rotation(&*host).map(|r| r[0]))?;
    let blocked = blocks.blocked(damage, angle_to(yaw, entity.position(&*host)?, from), |set| damage_in(&*host, set));
    // `hurtBlockingItem`: only a player's wears.
    let player = entity.uuid(host).and_then(|u| host.player(u));
    if let Some(player) = player {
        let wear = blocks.wear(blocked);
        if wear > 0 {
            let id = shield.item().id(&*host).to_string();
            let _ = player.award_stat(host, mod_api::StatType::Used, &id, 1);
            if let Ok(after) = shield.hurt_and_break(host, level, wear, Some(player)) {
                let _ = living.set_hand_item(host, hand, after);
            }
        }
        let _ = player.award_stat(host, mod_api::StatType::Custom, "minecraft:damage_blocked_by_shield", (blocked * 10.0).round() as i32);
    }
    Some(blocked)
}

/// `Entity.igniteForTicks`.
fn ignite(host: &mut dyn ServerHost, e: mod_api::EntityRef, living: Option<mod_api::LivingRef>, ticks: f64) {
    let burns = living.and_then(|l| l.attribute_value(&*host, "minecraft:burning_time")).unwrap_or(1.0);
    let ticks = (f64::from(ticks as i32) * burns).ceil() as i32;
    if e.fire_ticks(&*host).is_none_or(|now| now < ticks) {
        let _ = e.set_remaining_fire_ticks(host, ticks);
    }
    if e.ticks_frozen(&*host).is_some_and(|t| t > 0) {
        let _ = e.set_ticks_frozen(host, 0);
    }
}

/// `particles/laser.json`'s texture (tools/convert.py puts it on the block atlas).
const BEAM_SPRITE: &str = "mekanism:particle/laser";
/// The pipeline the beams draw with.
const BEAM_PIPELINE: &str = "mekanism:laser";
/// `LaserParticle`'s lifetime, in ticks.
const BEAM_LIFE: i64 = 5;
/// `LaserFeatureRenderer`'s colour (0x1AFF0000; the texture is red already) and its alpha.
const BEAM_RGB: u32 = 0xFF_00_00;
const BEAM_ALPHA: f64 = 26.0 / 255.0;
/// No more beams than this wait for a frame.
const MOST_BEAMS: usize = 1_024;
/// The quads left to beams in a view (4,096 for all effects drawn so).
const MOST_BEAM_QUADS: usize = 1_000;

/// One piece of a beam (`LaserParticleData`): its ends and its width.
#[derive(PayloadCodec, Clone, Copy, Debug, PartialEq)]
pub struct Beam {
    x: f64,
    y: f64,
    z: f64,
    tx: f64,
    ty: f64,
    tz: f64,
    scale: f64,
}

impl Beam {
    fn new(from: [f64; 3], to: [f64; 3], scale: f64) -> Self {
        Self { x: from[0], y: from[1], z: from[2], tx: to[0], ty: to[1], tz: to[2], scale }
    }

    fn key(&self) -> [u64; 7] {
        [self.x, self.y, self.z, self.tx, self.ty, self.tz, self.scale].map(f64::to_bits)
    }
}

static TOKEN: OnceLock<ToClient<Beam>> = OnceLock::new();
/// Client: beams received since the last frame.
static WAITING: Mutex<Vec<Beam>> = Mutex::new(Vec::new());
/// Client: the beams alive, and the dimension they are in.
static BEAMS: Mutex<Option<(String, Beams)>> = Mutex::new(None);
static BUILT: Mutex<Option<RenderPipelineRef>> = Mutex::new(None);

/// `sendLaserDataToPlayers`: shows a piece of beam to every player of the level.
fn show_beam(host: &mut dyn ServerHost, level: LevelRef, from: [f64; 3], to: [f64; 3], scale: f64) {
    if let Some(token) = TOKEN.get() {
        let _ = token.send_in_level(host, level, &Beam::new(from, to, scale));
    }
}

/// The beams alive (`LaserParticle`s), and the ticks at which the copies of each came.
#[derive(Default)]
struct Beams(HashMap<[u64; 7], (Beam, Vec<i64>)>);

impl Beams {
    /// One more copy; a laser sends one a tick, so no more than its lifetime's worth are kept.
    fn take(&mut self, beam: Beam, now: i64) {
        let (_, born) = self.0.entry(beam.key()).or_insert_with(|| (beam, Vec::new()));
        born.push(now);
        if born.len() > BEAM_LIFE as usize {
            born.remove(0);
        }
    }

    fn age(&mut self, now: i64) {
        self.0.retain(|_, (_, born)| {
            born.retain(|b| (0..BEAM_LIFE).contains(&(now - b)));
            !born.is_empty()
        });
    }

    fn quads(&self) -> Vec<PipelineQuad> {
        self.0.values().flat_map(|(b, born)| beam_quads([b.x, b.y, b.z], [b.tx, b.ty, b.tz], b.scale).map(|q| PipelineQuad::spanning(q, beam_color(born.len())))).collect()
    }
}

/// The colour of `copies` beams laid over each other, drawn as one.
fn beam_color(copies: usize) -> u32 {
    let alpha = 1.0 - (1.0 - BEAM_ALPHA).powi(copies as i32);
    ((alpha * 255.0).round() as u32) << 24 | BEAM_RGB
}

/// The beam's two crossed quads (`LaserParticleGroup`: turned 45° and 135° about the beam;
/// `LaserFeatureRenderer`: `scale` blocks to each side), corners from the far end's left.
pub fn beam_quads(from: [f64; 3], to: [f64; 3], scale: f64) -> [[[f64; 3]; 4]; 2] {
    let axis = (0..3).max_by(|a, b| (to[*a] - from[*a]).abs().total_cmp(&(to[*b] - from[*b]).abs())).unwrap_or(1);
    let half = scale * std::f64::consts::FRAC_1_SQRT_2;
    [1.0, -1.0].map(|turn| {
        let corner = |mut p: [f64; 3], side: f64| {
            p[(axis + 1) % 3] += side * half;
            p[(axis + 2) % 3] += side * turn * half;
            p
        };
        [corner(to, -1.0), corner(from, -1.0), corner(from, 1.0), corner(to, 1.0)]
    })
}

/// `register_render_pipelines`: the texture in the beam's colour, laid over the frame, hidden
/// behind the world, writing no depth.
pub fn register_pipelines(event: &mut mod_api::RegisterRenderPipelinesEvent<'_>) {
    let id = |s: &str| Identifier::parse(s).expect("a valid id");
    event.pipelines.push(RenderPipeline::new(id(BEAM_PIPELINE), id("mekanism:sps"), PipelineBlend::Translucent, WorldDepth::Tested).optional().textured(PipelineTexture::Sprite(id(BEAM_SPRITE))));
}

/// `submit_custom_geometry`: takes in the beams received and draws those alive.
pub fn draw(host: &dyn mod_api::ClientHost, event: &mut mod_api::SubmitCustomGeometryEvent<'_>) {
    let now = event.view.game_time;
    let mut shown = BEAMS.lock().unwrap_or_else(|e| e.into_inner());
    let (dimension, beams) = shown.get_or_insert_default();
    if *dimension != host.dimension() {
        *dimension = host.dimension().to_owned();
        beams.0.clear();
    }
    for beam in std::mem::take(&mut *WAITING.lock().unwrap_or_else(|e| e.into_inner())) {
        beams.take(beam, now);
    }
    beams.age(now);
    let mut quads = beams.quads();
    if quads.is_empty() {
        return;
    }
    quads.truncate(MOST_BEAM_QUADS);
    // The pipeline is found again after a resource reload.
    let mut built = BUILT.lock().unwrap_or_else(|e| e.into_inner());
    for _ in 0..2 {
        let found = built.or_else(|| host.render_assets().render_pipeline(&Identifier::parse(BEAM_PIPELINE).ok()?).ok());
        let Some(pipeline) = found else { return };
        *built = found;
        match event.draw.pipeline_quads(pipeline, &quads) {
            Err(PipelineDrawError::Pipeline(_)) => *built = None,
            _ => return,
        }
    }
}

/// Where a chip starts on `face` of a block with outline `bounds`, for three rolls of 0 to 1
/// (`ClientLevel.addBreakingBlockEffects`), from the block's corner.
fn chip_at(bounds: [f64; 6], face: BlockFace, roll: [f64; 3]) -> [f64; 3] {
    let mut p: [f64; 3] = std::array::from_fn(|i| roll[i] * (bounds[i + 3] - bounds[i] - 0.2) + 0.1 + bounds[i]);
    match face {
        BlockFace::Down => p[1] = bounds[1] - 0.1,
        BlockFace::Up => p[1] = bounds[4] + 0.1,
        BlockFace::North => p[2] = bounds[2] - 0.1,
        BlockFace::South => p[2] = bounds[5] + 0.1,
        BlockFace::West => p[0] = bounds[0] - 0.1,
        // East.
        _ => p[0] = bounds[3] + 0.1,
    }
    p
}

/// `PacketHitBlockEffect`: a chip of the block being dug flies from the face hit.
fn chip(host: &mut dyn ServerHost, level: LevelRef, at: [i32; 3], state: BlockState, face: BlockFace) {
    let Some(keys) = KEYS.get() else { return };
    let bounds = level
        .block_shape(&*host, state, at, BlockShapeKind::Outline)
        .unwrap_or_default()
        .into_iter()
        .reduce(|a, b| std::array::from_fn(|i| if i < 3 { a[i].min(b[i]) } else { a[i].max(b[i]) }))
        .unwrap_or([0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
    let Some(roll) = level.with_random(host, |r| std::array::from_fn(|_| r.next_double())) else { return };
    let p = chip_at(bounds, face, roll);
    let _ = level.send_particles_forced(host, &mod_api::ParticleOptions::simple(keys.chip), Some(state), std::array::from_fn(|i| f64::from(at[i]) + p[i]), [0.0; 3], 0.0, 1);
}

/// The box the beam fills from `from` to `to` (`getLaserBox`).
fn beam_box(facing: Direction, from: [f64; 3], to: [f64; 3], width: f64) -> ([f64; 3], [f64; 3]) {
    let axis = facing.normal().iter().position(|v| *v != 0).unwrap_or(0);
    let mut min = [0.0; 3];
    let mut max = [0.0; 3];
    for i in 0..3 {
        let grow = if i == axis { 0.0 } else { width / 2.0 };
        min[i] = from[i].min(to[i]) - grow;
        max[i] = from[i].max(to[i]) + grow;
    }
    (min, max)
}

/// Puts as much of `stack` as fits into `items`, stacking first, then into empty slots
/// (`IMekanismResourceHandler.insert`). What didn't fit.
pub fn collect<S: crate::machine::Stack>(items: &mut [Option<S>], stack: &S, max: u32) -> u32 {
    let mut left = stack.count();
    for pass in 0..2 {
        for slot in items.iter_mut() {
            if left == 0 {
                return 0;
            }
            let room = match slot {
                Some(held) if pass == 0 && held.stacks_with(stack) => max.saturating_sub(held.count()),
                None if pass == 1 => max,
                _ => continue,
            };
            let n = room.min(left);
            if n > 0 {
                crate::machine::put(slot, &stack.with_count(n));
                left -= n;
            }
        }
    }
    left
}

/// A beam's catch for a tractor beam: its slots, and where what doesn't fit drops.
struct Catch<'a> {
    items: &'a mut Vec<Option<mod_api::ItemStack>>,
    drop_at: [i32; 3],
    /// Whether experience is contained, and how much is.
    contain: bool,
    experience: i64,
}

/// Experience kept after `got` more (`Integer.MAX_VALUE` at most).
pub fn contained(stored: i64, got: i64) -> i64 {
    (stored + got.max(0)).min(i64::from(i32::MAX))
}

fn experience_of(nbt: &Compound) -> i64 {
    match nbt.get(&"experience".into()) {
        Some(Tag::Int(v)) => i64::from(*v),
        _ => 0,
    }
}

impl Catch<'_> {
    fn take(&mut self, host: &dyn Host, stack: mod_api::ItemStack) -> u32 {
        self.items.resize(self.items.len().max(TRACTOR_SLOTS), None);
        let max = host.max_stack_size(stack.item()).unwrap_or(64).max(1);
        collect(&mut self.items[..TRACTOR_SLOTS], &stack, max)
    }
}

/// Fires `energy` out of the front of the laser at `pos` (`TileEntityBasicLaser.fireLaser`),
/// keeping its digging in `nbt`; a tractor beam's catch goes into `catch`. True when an entity
/// was in the beam (`setEmittingRedstone(!hitEntities.isEmpty())`).
fn fire(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], facing: Direction, energy: i64, nbt: &mut Compound, mut catch: Option<&mut Catch<'_>>) -> bool {
    let Some(keys) = KEYS.get() else { return false };
    let n = facing.normal();
    let centre = |p: [i32; 3]| [f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.5, f64::from(p[2]) + 0.5];
    let along = |d: f64| {
        let c = centre(pos);
        [c[0] + f64::from(n[0]) * d, c[1] + f64::from(n[1]) * d, c[2] + f64::from(n[2]) * d]
    };
    let mut from = along(0.501);
    let mut to = along(0.501 + f64::from(range()) - 0.002);
    // By outlines, so through the empty part of slabs, torches and grass. None (an unloaded
    // chunk in the way) hits nothing.
    let hit = level.clip(&*host, from, to, ClipBlock::Outline, ClipFluid::None).filter(|h| !h.miss);
    if let Some(h) = &hit {
        to = h.location;
    }
    // Entities in the beam, nearest first.
    let mut remaining = energy;
    let mut width = beam_width(energy);
    let (min, max) = beam_box(facing, from, to, width);
    let mut entities: Vec<(f64, mod_api::EntityRef, [f64; 3])> = level
        .entities_in(&*host, min, max)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| {
            let p = e.position(&*host)?;
            Some(((0..3).map(|i| (p[i] - from[i]).powi(2)).sum::<f64>(), e, p))
        })
        .collect();
    entities.retain(|(_, e, _)| e.uuid(host).and_then(|u| host.player(u)).is_none_or(|p| p.is_spectator(&*host) != Some(true)));
    entities.sort_by(|a, b| a.0.total_cmp(&b.0));
    let found = !entities.is_empty();
    // The box of what is left of a beam that got narrower on its way.
    let mut narrowed: Option<([f64; 3], [f64; 3])> = None;
    for (_, e, p) in entities {
        if let Some((min, max)) = narrowed
            && e.bounding_box(&*host).is_some_and(|[a, b]| !(0..3).all(|i| a[i] < max[i] && b[i] > min[i]))
        {
            continue;
        }
        // Where the beam is beside the entity.
        let here: [f64; 3] = std::array::from_fn(|i| if n[i] == 0 { from[i] } else { p[i] });
        // One immune to lasers takes them all.
        if e.invulnerable_to_damage(&*host, DAMAGE) == Some(true) {
            remaining = 0;
            to = here;
            break;
        }
        // A tractor beam takes dropped items it touches (`handleHitItem`).
        if let (Some(c), Some(item)) = (catch.as_mut(), host.item_entity(e))
            && let Some(stack) = item.stack(&*host)
        {
            let left = c.take(&*host, stack.clone());
            if left == 0 {
                let _ = e.discard(host);
                continue;
            }
            let _ = item.set_stack(host, stack.with_count(left));
        }
        let living = host.living(e);
        if let Some(l) = living
            && let Some(blocked) = damage_shield(host, level, l, from, (remaining as f64 / energy_per_damage()) as f32)
        {
            if let Some(uuid) = e.uuid(host).filter(|u| host.player(*u).is_some()) {
                crate::advancements::fire(host, uuid, "mekanism:block_laser");
            }
            remaining = (remaining - (energy_per_damage() * f64::from(blocked)) as i64).max(0);
            if remaining == 0 {
                to = here;
                break;
            }
        }
        // Worn MekaSuit pieces with a laser dissipation unit soak up part of the beam and let part
        // through (`ILaserDissipation`).
        let (dissipation, refraction) = living.map_or((0.0, 0.0), |l| crate::mekasuit::laser_shares(&*host, l));
        if dissipation > 0.0 {
            remaining = (remaining as f64 * (1.0 - dissipation.min(1.0))) as i64;
            if remaining == 0 {
                to = here;
                break;
            }
        }
        let value = remaining as f64 * (1.0 - refraction.clamp(0.0, 1.0)) / energy_per_damage();
        let mut damage = value as f32;
        let mut took = refraction > 0.0;
        if damage > 0.0 {
            if e.fire_immune(&*host) == Some(false) {
                ignite(host, e, living, value);
            }
            let health = living.and_then(|l| l.health(&*host));
            let player = e.uuid(host).filter(|u| host.player(*u).is_some());
            let totems = player.and_then(|u| crate::hardcore::totems(&*host, u));
            if e.hurt(host, "mekanism:laser", damage, None, None) == Some(true) {
                if let (Some(l), Some(before)) = (living, health) {
                    let after = l.health(&*host).unwrap_or(0.0);
                    damage = (before - after).clamp(0.0, damage);
                    // A player hurt (or killed) by the laser: `mekanism:damage` (laser_death). A
                    // totem used in a hardcore world counts as a death.
                    if let Some(uuid) = player {
                        let killed = after <= 0.0 || e.is_alive(&*host) == Some(false) || crate::hardcore::totem_used(&*host, uuid, totems);
                        crate::advancements::fire_damage(host, uuid, "mekanism:laser", killed);
                    }
                }
                remaining = (remaining - (energy_per_damage() * f64::from(damage)) as i64).max(0);
                if remaining == 0 {
                    to = here;
                    break;
                }
                took = true;
            }
        }
        // The beam goes on narrower behind an entity that took of it.
        let left = beam_width(remaining);
        if took && width - left > 0.01 {
            show_beam(host, level, from, here, width);
            width = left;
            from = here;
            narrowed = Some(beam_box(facing, from, to, width));
        }
    }
    show_beam(host, level, from, to, width);
    let target = hit.filter(|_| remaining > 0).and_then(|h| Some((h.block, level.block_state(&*host, h.block)?, h.face)));
    let Some((at, state, face)) = target else {
        nbt.remove(&"digging".into());
        return found;
    };
    let block = state.block();
    let digging = match nbt.get(&"digging".into()) {
        Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
        _ => None,
    };
    let mut progress = match nbt.get(&"dig_progress".into()) {
        Some(Tag::Long(v)) if digging == Some(at) => *v,
        _ => 0,
    };
    if block == keys.amplifier || block == keys.tractor {
        let cap = if block == keys.amplifier { amplifier_storage() } else { tractor_storage() };
        let Some(be) = host.block_entity(level, at) else { return found };
        let data = be.data(&*host).unwrap_or_default();
        let now = crate::power::energy_of(&data);
        let went = remaining.min(cap - now).max(0);
        if went > 0 {
            let mut patch = Compound::new();
            crate::power::set_energy(&mut patch, now + went);
            let _ = be.merge_data(host, patch);
        }
    } else if crate::fusion::receive_laser(host, level, at, remaining as u64).is_none() {
        // Any other block is dug.
        let hardness = mod_api::HostBlockStates::block_states(&*host).destroy_speed(state).unwrap_or(-1.0);
        if hardness >= 0.0 {
            progress += remaining;
            if (progress as f64) < f64::from(hardness) * energy_per_hardness() {
                chip(host, level, at, state, face);
            } else if !crate::settings::server_bool(&*host, crate::settings::WORLD_DAMAGE, true) {
                // `aestheticWorldDamage`, on by default: off, it digs for nothing.
                progress = 0;
            } else if crate::obsidian_tnt::light(host, level, at) {
                progress = 0;
            } else {
                let tool = mod_api::ItemStack::of(keys.disassembler);
                match catch.as_mut() {
                    // `handleBreakBlock`: the drops go into the slots, the rest out in front.
                    Some(c) => {
                        // The drops come back; the experience spawns as orbs, which a contained
                        // beam takes back at once.
                        let dim = host.dimension().to_owned();
                        let lo = [f64::from(at[0]) - 0.5, f64::from(at[1]) - 0.5, f64::from(at[2]) - 0.5];
                        let hi = [f64::from(at[0]) + 1.5, f64::from(at[1]) + 1.5, f64::from(at[2]) + 1.5];
                        let before: Vec<u32> = if c.contain { host.experience_orbs(&dim, lo, hi).iter().map(|o| o.id).collect() } else { Vec::new() };
                        let drops = level.destroy_block(host, at, true, Some(&tool), true).ok().flatten().unwrap_or_default();
                        if c.contain {
                            for orb in host.experience_orbs(&dim, lo, hi) {
                                if !before.contains(&orb.id) {
                                    c.experience = contained(c.experience, i64::from(orb.value) * i64::from(orb.count));
                                    host.set_experience_orb(&dim, orb.id, Some(0), None, Some(6000));
                                }
                            }
                        }
                        for d in drops {
                            let left = c.take(&*host, d.clone());
                            if left > 0 {
                                let _ = level.pop_resource(host, c.drop_at, d.with_count(left));
                            }
                        }
                    }
                    None => {
                        let _ = level.destroy_block(host, at, true, Some(&tool), false);
                    }
                }
                progress = 0;
            }
        }
    }
    nbt.insert("digging".into(), Tag::IntArray(vec![at[0], at[1], at[2]]));
    nbt.insert("dig_progress".into(), Tag::Long(progress));
    found
}

/// The laser amplifier's settings (`TileEntityLaserAmplifier`): what it fires is what it holds
/// clamped to `min`..=`max`, every `delay` + 1 ticks; its redstone output mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Amp {
    pub min: i64,
    pub max: i64,
    pub delay: i64,
    pub ticks: i64,
    pub output: usize,
}

/// `RedstoneOutput`, saved as `output_mode`.
pub const OUTPUTS: [&str; 3] = ["off", "entity_detection", "energy_contents"];

impl Amp {
    pub fn read(nbt: &Compound) -> Self {
        let int = |k: &str, d: i64| match nbt.get(&k.into()) {
            Some(Tag::Int(v)) => i64::from(*v),
            Some(Tag::Long(v)) => *v,
            _ => d,
        };
        let output = text(nbt, "output_mode").and_then(|m| OUTPUTS.iter().position(|o| *o == m)).unwrap_or(0);
        let mut a = Amp { min: 0, max: amplifier_storage(), delay: int("delay", 0).max(0), ticks: int("ticks", 0), output };
        a.set_min(int("min", 0));
        a.set_max(int("max", amplifier_storage()));
        a
    }

    pub fn write(&self, nbt: &mut Compound) {
        nbt.insert("min".into(), Tag::Int(self.min as i32));
        nbt.insert("max".into(), Tag::Int(self.max as i32));
        nbt.insert("delay".into(), Tag::Int(self.delay.min(i64::from(i32::MAX)) as i32));
        nbt.insert("ticks".into(), Tag::Int(self.ticks.min(i64::from(i32::MAX)) as i32));
        nbt.insert("output_mode".into(), Tag::String(OUTPUTS[self.output.min(2)].into()));
    }

    /// `updateMinThreshold`: at most the capacity, pushing the maximum up with it.
    pub fn set_min(&mut self, v: i64) {
        self.min = v.clamp(0, amplifier_storage());
        self.max = self.max.max(self.min);
    }

    /// `updateMaxThreshold`: at most the capacity, pulling the minimum down with it.
    pub fn set_max(&mut self, v: i64) {
        self.max = v.clamp(0, amplifier_storage());
        self.min = self.min.min(self.max);
    }

    /// `onUpdateServer`'s count and `toFire`: what fires this tick, if anything (0 when it holds
    /// less than that, as the extraction fails).
    pub fn step(&mut self, stored: i64, may: bool) -> i64 {
        if self.ticks < self.delay {
            self.ticks += 1;
        } else {
            self.ticks = 0;
        }
        if self.ticks < self.delay || !may {
            return 0;
        }
        let firing = stored.clamp(0, amplifier_storage()).clamp(self.min, self.max);
        if firing > stored { 0 } else { firing }
    }

    /// `getRedstoneLevel`: the energy's fill, or 15 while an entity is in the beam.
    pub fn signal(&self, stored: i64, saw_entity: bool) -> u8 {
        match OUTPUTS[self.output.min(2)] {
            "energy_contents" => crate::comparator::from_contents(stored.max(0) as u128, amplifier_storage() as u128),
            "entity_detection" if saw_entity => 15,
            _ => 0,
        }
    }
}

/// Amplifiers' signals and fronts, by dimension: `AttributeRedstoneEmitter` gives the signal out
/// of every face but the front.
type Signals = std::collections::HashMap<String, std::collections::HashMap<[i32; 3], (u8, Direction)>>;
static SIGNALS: std::sync::Mutex<Option<Signals>> = std::sync::Mutex::new(None);

fn set_signal(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], signal: u8, front: Direction) {
    let changed = {
        let mut guard = SIGNALS.lock().unwrap();
        let map = guard.get_or_insert_with(Default::default).entry(host.dimension().to_owned()).or_default();
        map.insert(pos, (signal, front)).map(|(s, _)| s) != Some(signal)
    };
    // The comparator reads the same level (`Attributes.COMPARATOR`); `notifyComparatorChange`
    // updates every neighbour, which the comparator report does.
    crate::comparator::report(host, level, pos, signal);
    if changed && let Some(state) = level.block_state(&*host, pos) {
        let _ = level.update_neighbors(host, pos, state, mod_api::NeighbourUpdate::Neighbours);
    }
}

struct AmplifierSignal;

#[mod_api::horizon_part]
impl mod_api::BlockPart for AmplifierSignal {
    fn is_signal_source(&self, _: &dyn mod_api::LevelHost, event: &mut mod_api::IsSignalSourceEvent) {
        event.source = true;
    }

    fn block_signal(&self, _: &dyn mod_api::LevelHost, event: &mut mod_api::BlockSignalEvent) {
        let p = event.pos;
        let guard = SIGNALS.lock().unwrap();
        if let Some(&(signal, front)) = guard.as_ref().and_then(|m| m.get(&event.dimension.key().to_string())?.get(&[p.x, p.y, p.z]))
            && event.face.opposite() != front
        {
            event.signal = i32::from(signal);
        }
    }
}

struct Laser;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Laser {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Laser {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    /// A removed tractor beam's stored experience drops as orbs (`preRemoveSideEffects`), on the
    /// next server tick.
    fn pre_remove_side_effects(&self, _: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::PreRemoveSideEffectsEvent<'_>) {
        drop_experience_later([event.pos.x, event.pos.y, event.pos.z], experience_of(&event.entity.nbt));
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = matches!(event.block, "mekanism:laser" | "mekanism:laser_amplifier" | "mekanism:laser_tractor_beam");
    }

    /// A laser fires 20 a tick when it has it; an amplifier fires all it holds when its
    /// redstone control lets it (`TileEntityBasicLaser.onUpdateServer`).
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let Some(keys) = KEYS.get() else { return };
        let pos = event.pos;
        let Some(facing) = level.block_property(&*host, pos, "facing").and_then(|f| crate::transfer::direction(&f)) else { return };
        // Worlds of older versions have the beam saved, which nothing reads now.
        if event.entity.nbt.remove(&"beam".into()).is_some() {
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        let stored = crate::power::energy_of(&event.entity.nbt);
        let block = level.block(&*host, pos);
        let amplifier = block == Some(keys.amplifier);
        let tractor = block == Some(keys.tractor);
        let mut saw_entity = false;
        if tractor {
            let was = (*event.entity).clone();
            let mut fields = was.clone();
            fields.items.resize(fields.items.len().max(UPGRADES[1] + 1), None);
            crate::upgrade_install::tick(&*host, "laser_tractor_beam", &mut fields.items, UPGRADES, &mut fields.nbt);
            crate::upgrade_install::send(host, pos, &mut fields.nbt);
            if fields != was {
                *event.entity = fields;
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
        let firing = if tractor {
            stored.clamp(0, tractor_storage())
        } else if amplifier {
            let control = text(&event.entity.nbt, "redstone_control").unwrap_or_else(|| CONTROLS[0].into());
            let powered = level.has_neighbor_signal(&*host, pos);
            let was = matches!(event.entity.nbt.get(&"powered".into()), Some(Tag::Byte(1)));
            if was != powered {
                event.entity.nbt.insert("powered".into(), Tag::Byte(i8::from(powered)));
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
            let mut amp = Amp::read(&event.entity.nbt);
            let before = amp;
            let firing = amp.step(stored, can_fire(&control, powered, was));
            if amp != before {
                amp.write(&mut event.entity.nbt);
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
            firing
        } else if stored >= laser_usage() {
            laser_usage()
        } else {
            0
        };
        if !amplifier && !tractor {
            // The laser's `active` state (`setActive`): clients play its hum from it.
            crate::active::show(host, level, pos, firing > 0);
        }
        if firing > 0 {
            crate::power::set_energy(&mut event.entity.nbt, stored - firing);
            *event.reply = mod_api::BlockEntityTickReply::Changed;
            if tractor {
                let n = facing.normal();
                let mut fields = (*event.entity).clone();
                let mut data = std::mem::take(&mut fields.nbt);
                let contain = has_upgrade(&data);
                let experience = experience_of(&data);
                let mut catch = Catch { items: &mut fields.items, drop_at: [pos[0] + 2 * n[0], pos[1] + 2 * n[1], pos[2] + 2 * n[2]], contain, experience };
                fire(host, level, pos, facing, firing, &mut data, Some(&mut catch));
                let kept = catch.experience;
                if kept != experience {
                    data.insert("experience".into(), Tag::Int(kept as i32));
                }
                fields.nbt = data;
                *event.entity = fields;
            } else {
                saw_entity = fire(host, level, pos, facing, firing, &mut event.entity.nbt, None);
            }
        } else {
            // Digging starts over once the laser stops.
            if event.entity.nbt.remove(&"digging".into()).is_some() {
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
        if amplifier {
            let amp = Amp::read(&event.entity.nbt);
            let now = crate::power::energy_of(&event.entity.nbt);
            set_signal(host, level, pos, amp.signal(now, saw_entity), facing);
            if crate::mb_screen::viewed(host.dimension(), pos) {
                let e = crate::mb_screen::split64(now.max(0) as u64);
                let control = text(&event.entity.nbt, "redstone_control").and_then(|c| CONTROLS.iter().position(|k| *k == c)).unwrap_or(0);
                let p = pos.map(|c| [c >> 16, c & 0xFFFF]);
                let shown = [
                    e[0], e[1], e[2], e[3], amp.min as i32, amp.max as i32, amp.delay.min(i64::from(i32::MAX)) as i32, amp.output as i32, control as i32,
                    p[0][0], p[0][1], p[1][0], p[1][1], p[2][0], p[2][1],
                ];
                if event.entity.data.len() < AMP_DATA || event.entity.data[..AMP_DATA] != shown {
                    let mut fields = (*event.entity).clone();
                    fields.data.resize(fields.data.len().max(AMP_DATA), 0);
                    fields.data[..AMP_DATA].copy_from_slice(&shown);
                    *event.entity = fields;
                    *event.reply = mod_api::BlockEntityTickReply::Changed;
                }
            }
        }
        if tractor {
            // `getRedstoneLevel`: the catch slots' mean fill.
            let n = event.entity.items.len().min(TRACTOR_SLOTS);
            let signal = crate::comparator::from_items(&*host, &event.entity.items[..n]);
            crate::comparator::report(host, level, pos, signal);
            let e = crate::mb_screen::split64(crate::power::energy_of(&event.entity.nbt).max(0) as u64);
            let [x0, x1] = crate::machine::split_data(experience_of(&event.entity.nbt));
            let shown = [e[0], e[1], e[2], e[3], i32::from(has_upgrade(&event.entity.nbt)), x0, x1];
            if event.entity.data.len() < TRACTOR_DATA || event.entity.data[..TRACTOR_DATA] != shown {
                let mut fields = (*event.entity).clone();
                fields.data.resize(fields.data.len().max(TRACTOR_DATA), 0);
                fields.data[..TRACTOR_DATA].copy_from_slice(&shown);
                *event.entity = fields;
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let mut tag = Compound::new();
        crate::security_tab::tag_into(&event.entity.nbt, &mut tag);
        Some(tag)
    }

    /// The tractor beam's experience button (0): the stored experience goes to the player
    /// (`popExperience`). The amplifier's settings (10 to 19, [`amp_press`]).
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        // The amplifier's: its redstone tab and settings (10 to 19); the tractor beam's: the
        // upgrade window's uninstall and the experience.
        let id = event.context.id;
        if [crate::redstone::button::NEXT, crate::redstone::button::PREVIOUS].contains(&id) || (AMP_BUTTON_ID..AMP_BUTTON_ID + 10).contains(&id) {
            let mut fields = (*event.entity).clone();
            if crate::redstone::press(&mut fields.nbt, id) || (id >= AMP_BUTTON_ID && amp_press(&mut fields.nbt, id - AMP_BUTTON_ID)) {
                *event.entity = fields;
            }
            return;
        }
        let mut fields = (*event.entity).clone();
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, UPGRADES, event.context) {
            *event.entity = fields;
            return;
        }
        if event.context.id != XP_COLLECT {
            return;
        }
        let stored = experience_of(&event.entity.nbt);
        let Some(player) = host.player(event.context.player) else { return };
        if stored <= 0 || !player.give_experience_points(host, stored as u32) {
            return;
        }
        let mut fields = (*event.entity).clone();
        fields.nbt.insert("experience".into(), Tag::Int(0));
        *event.entity = fields;
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if event.block == AMPLIFIER {
            // `GuiTextField`s: a click focuses one, which sends with its prefix on Enter.
            let field = AMP_FIELDS.iter().find(|(_, r, _)| crate::mb_screen::inside(event.at, *r));
            crate::text_input::set_focus(AMPLIFIER, field.is_some());
            if let Some((prefix, _, max)) = field {
                crate::text_input::set_prefix(AMPLIFIER, prefix);
                crate::text_input::set_rules(AMPLIFIER, *max, |c| c.is_ascii_digit());
                return None;
            }
            if crate::mb_screen::inside(event.at, AMP_TAB) {
                return Some(AMP_BUTTON_ID + if event.right { AMP_OUTPUT_BACK } else { AMP_OUTPUT_NEXT });
            }
            return crate::redstone::click(176.0, event.at, event.right);
        }
        if let Some(b) = crate::machine_screen::click(&tractor_spec(), event.at, event.right) {
            return Some(b);
        }
        (event.data.get(4) == Some(&1) && crate::mb_screen::inside(event.at, XP_TAB)).then_some(XP_COLLECT)
    }

    fn screen(&self, _: &dyn Host, event: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        if event.block == AMPLIFIER {
            return Some(mod_api::Screen { width: 176.0, height: 166.0, slots: Vec::new(), inventory_x: 8.0, inventory_y: 84.0, own_background: true, own_labels: true, ..Default::default() });
        }
        (event.block == "mekanism:laser_tractor_beam").then(|| mod_api::Screen {
            width: TRACTOR_SCREEN[0],
            height: TRACTOR_SCREEN[1],
            slots: crate::machine::screen_slots(tractor_slots()),
            inventory_x: 8.0,
            inventory_y: 84.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if event.block == AMPLIFIER {
            if event.data.len() >= AMP_DATA {
                let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
                let e = crate::mb_screen::join64(&event.data[..4]);
                // `GuiEnergyTab`: what it stores.
                if crate::mb_screen::inside(event.at, crate::machine_screen::ENERGY_TAB) {
                    event.lines.push(tr("gui.mekanism.storing", &[&crate::mb_screen::joules(e)]));
                }
                // `GuiAmplifierTab` (`MekanismLang.REDSTONE_OUTPUT`) and `GuiRedstoneControlTab`.
                if crate::mb_screen::inside(event.at, AMP_TAB) {
                    event.lines.push(tr("laser_amplifier.mekanism.redstone_output", &[&output_name(host, event.data[7])]));
                }
                event.lines.extend(crate::redstone::tooltip(host, 176.0, event.at, crate::redstone::shown(event.data[8])));
            }
            crate::gui::screen_tooltip(host, event);
            return;
        }
        event.lines.extend(crate::machine_screen::tooltip(host, &tractor_spec(), 0, 0, 0, event.at, 0));
        if crate::machine_screen::window_covers(&tractor_spec(), event.at) || !event.lines.is_empty() {
            return;
        }
        if event.data.get(4) == Some(&1) && crate::mb_screen::inside(event.at, XP_TAB) {
            // `GuiXpContainmentTab` (`MekanismLang.XP_CONTAINMENT_TAB`).
            event.lines.push(crate::mb_screen::tr(host, "tab.mekanism.xp_containment", &[]));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        if event.block == AMPLIFIER {
            draw_amplifier(host, event);
            return;
        }
        let [ox, oy] = event.origin;
        let slots: Vec<Option<[f32; 2]>> = tractor_slots().into_iter().map(|s| s.filter(|p| p[0] >= 0.0)).collect();
        crate::gui::background(&mut *event.draw, event.origin, TRACTOR_SCREEN, &slots, |_| crate::gui::SlotKind::Normal, [8.0, 84.0]);
        let draw = &mut *event.draw;
        // `GuiMekanismTile`: title, inventory label, the upgrade window (XP containment) and the
        // security tab; no power bar or redstone tab, as in Mekanism.
        crate::machine_screen::draw(host, tractor_spec(), draw, event.origin, 0);
        // `GuiXpContainmentTab` (right, 62, tinted) while the upgrade is in.
        if event.data.get(4) == Some(&1) {
            let [x, y, w, h] = XP_TAB;
            crate::gui::side_tab(draw, [ox + x, oy + y, w, h], false, XP_TAB_COLOR, "mekanism:tab/xp_containment");
        }
    }
}

pub const AMPLIFIER: &str = "mekanism:laser_amplifier";
/// Menu data: energy (4), min, max, delay, output mode, redstone control, position (6).
const AMP_DATA: usize = 15;
const AMP_BUTTON_ID: i32 = 10;
/// `GuiEnergyGauge` (STANDARD) at 6, 10.
const AMP_GAUGE: [f32; 4] = [6.0, 10.0, 18.0, 60.0];
/// `GuiAmplifierTab`: the right edge at 109, 26 × 18.
const AMP_TAB: [f32; 4] = [176.0, 109.0, 26.0, 18.0];
/// The output mode buttons (`NEXT_MODE`, `PREVIOUS_MODE`), after [`AMP_BUTTON_ID`].
const AMP_OUTPUT_NEXT: i32 = 6;
const AMP_OUTPUT_BACK: i32 = 8;
/// Where the block's position sits in the menu data (for the text fields).
const AMP_POS: usize = 9;
/// `GuiLaserAmplifier`'s text fields at `TEXT_BOX_START` 96: delay (4 digits), min and max
/// (10 digits), as (prefix sent, rect, length).
const AMP_FIELDS: [(&str, [f32; 4], usize); 3] = [("delay:", [96.0, 28.0, 36.0, 11.0], 4), ("min:", [96.0, 43.0, 72.0, 11.0], 10), ("max:", [96.0, 58.0, 72.0, 11.0], 10)];
const THRESHOLD_STEP: i64 = 100_000;

/// One amplifier button: changes its saved settings; false when nothing changed.
pub fn amp_press(nbt: &mut Compound, button: i32) -> bool {
    let mut a = Amp::read(nbt);
    let before = a;
    match button {
        0 => a.set_min(a.min - THRESHOLD_STEP),
        1 => a.set_min(a.min + THRESHOLD_STEP),
        2 => a.set_max(a.max - THRESHOLD_STEP),
        3 => a.set_max(a.max + THRESHOLD_STEP),
        4 => a.delay = (a.delay - 1).max(0),
        5 => a.delay += 1,
        AMP_OUTPUT_NEXT => a.output = (a.output + 1) % OUTPUTS.len(),
        AMP_OUTPUT_BACK => a.output = (a.output + OUTPUTS.len() - 1) % OUTPUTS.len(),
        7 => {
            let now = text(nbt, "redstone_control").unwrap_or_else(|| CONTROLS[0].into());
            let next = CONTROLS[(CONTROLS.iter().position(|c| *c == now).unwrap_or(0) + 1) % CONTROLS.len()];
            nbt.insert("redstone_control".into(), Tag::String(next.into()));
            return true;
        }
        _ => return false,
    }
    if a == before {
        return false;
    }
    a.write(nbt);
    true
}

/// `RedstoneOutput`'s name (`MekanismLang.OFF`, `ENTITY_DETECTION`, `ENERGY_CONTENTS`).
fn output_name(host: &dyn mod_api::ClientHost, mode: i32) -> String {
    match OUTPUTS[(mode.max(0) as usize).min(2)] {
        "off" => crate::mb_screen::tr(host, "boolean.mekanism.off", &[]),
        mode => crate::mb_screen::tr(host, &format!("laser_amplifier.mekanism.{mode}"), &[]),
    }
}

/// `GuiLaserAmplifier`: the energy gauge, title from its right edge, delay, min and max with
/// their typed fields, the energy, amplifier (output mode), redstone and security tabs.
fn draw_amplifier(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
    let [ox, oy] = event.origin;
    crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &[], |_| crate::gui::SlotKind::Normal, [8.0, 84.0]);
    let d = event.data;
    if d.len() < AMP_DATA {
        return;
    }
    let pos: [i32; 3] = std::array::from_fn(|i| (d[AMP_POS + 2 * i] << 16) | (d[AMP_POS + 2 * i + 1] & 0xFFFF));
    crate::text_input::attach(AMPLIFIER, pos, 10, |c| c.is_ascii_digit());
    let draw = &mut *event.draw;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let e = crate::mb_screen::join64(&d[..4]);
    crate::gui::gauge_of(draw, at(AMP_GAUGE), (e as f64 / amplifier_storage() as f64) as f32, 0xFF_3C_FE_9A, crate::gui::Fill::Energy);
    crate::gui::retip(crate::gui::Tip::Energy(e, amplifier_storage() as u64));
    // `renderTitleTextWithOffset(start)`: centred right of the gauge.
    let start = AMP_GAUGE[0] + AMP_GAUGE[2];
    let title = tr("block.mekanism.laser_amplifier", &[]);
    let w = draw.text_width(&title);
    draw.text(&title, [ox + start + (176.0 - start - w) / 2.0, oy + 6.0], crate::gui::TEXT, false);
    draw.text(&tr("container.inventory", &[]), [ox + 8.0, oy + 72.0], crate::gui::TEXT, false);
    let joules = |v: i32| crate::mb_screen::joules(v.max(0) as u64);
    let delay = if d[6] > 0 { tr("gui.mekanism.delay", &[&d[6].to_string()]) } else { tr("gui.mekanism.no_delay", &[]) };
    let rows = [(delay, 30.0), (tr("gui.mekanism.min", &[&joules(d[4])]), 45.0), (tr("gui.mekanism.max", &[&joules(d[5])]), 60.0)];
    for (line, y) in rows {
        let width = draw.text_width(&line);
        let scale = ((AMP_FIELDS[0].1[0] - start - 2.0) / width.max(1.0)).min(1.0);
        draw.text_scaled(&line, [ox + start, oy + y], crate::gui::TEXT, false, scale);
    }
    let (typed, focused) = crate::text_input::shown(AMPLIFIER);
    let prefix = crate::text_input::prefix(AMPLIFIER);
    for (p, r, _) in AMP_FIELDS {
        let mine = focused && prefix == p;
        let r = at(r);
        draw.fill(r, if mine { 0xFF_FF_FF_FF } else { 0xFF_A0_A0_A0 });
        draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], 0xFF_00_00_00);
        if mine {
            crate::text_input::draw_text(draw, &typed, true, r, [2.0, 2.0], 0.8, 0xFF_E0_E0_E0);
        }
    }
    crate::gui::energy_tab(draw, at([crate::machine_screen::ENERGY_TAB[0], crate::machine_screen::ENERGY_TAB[1], 26.0, 26.0]));
    let overlay = ["mekanism:amplifier/off", "mekanism:amplifier/entity", "mekanism:amplifier/contents"][(d[7].max(0) as usize).min(2)];
    // `SpecialColors.TAB_LASER_AMPLIFIER`: white.
    crate::gui::side_tab(draw, at(AMP_TAB), false, crate::gui::tab_color::PLAIN, overlay);
    crate::redstone::draw_tab(draw, event.origin, 176.0, crate::redstone::shown(d[8]));
    crate::security_tab::machine_screen();
}

/// A value typed in an amplifier's field (`delay:`, `min:` or `max:` and digits): Mekanism's
/// `SET_TIME`, `MIN_THRESHOLD`, `MAX_THRESHOLD` (an int, so a number past it is dropped).
pub fn set_amp_text(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    let Some(level) = crate::text_input::near(host, player, pos, AMPLIFIER) else { return };
    let Some((key, value)) = text.split_once(':') else { return };
    let Ok(v) = value.trim().parse::<i32>() else { return };
    let Some(be) = host.block_entity(level, pos) else { return };
    let mut nbt = be.data(&*host).unwrap_or_default();
    let mut a = Amp::read(&nbt);
    let v = i64::from(v.max(0));
    match key {
        "delay" => a.delay = v,
        "min" => a.set_min(v),
        "max" => a.set_max(v),
        _ => return,
    }
    a.write(&mut nbt);
    let mut patch = Compound::new();
    for k in ["min", "max", "delay"] {
        if let Some(t) = nbt.get(&k.into()) {
            patch.insert(k.into(), t.clone());
        }
    }
    let _ = be.merge_data(host, patch);
}

/// Experience of removed tractor beams to drop: where, and how much.
static DROP_XP: std::sync::Mutex<Vec<(String, [i32; 3], i64)>> = std::sync::Mutex::new(Vec::new());

/// Drops `xp` at `pos` as orbs on the next server tick (a removed block's stored experience).
pub fn drop_experience_later(pos: [i32; 3], xp: i64) {
    drop_experience_in("", pos, xp);
}

/// [`drop_experience_later`] in a known `dimension` ("" for the overworld).
pub fn drop_experience_in(dimension: &str, pos: [i32; 3], xp: i64) {
    if xp > 0 {
        let dimension = if dimension.is_empty() { "minecraft:overworld" } else { dimension };
        DROP_XP.lock().unwrap().push((dimension.to_owned(), pos, xp));
    }
}

/// Drops the experience of tractor beams (and digital miners) removed since the last tick (`ExperienceOrb.award`),
/// in the overworld: the removal names no dimension.
pub fn tick(host: &mut dyn ServerHost) {
    let pending = std::mem::take(&mut *DROP_XP.lock().unwrap());
    for (dimension, pos, xp) in pending {
        let mut left = xp;
        while left > 0 {
            let orb = left.min(32_767);
            left -= orb;
            let _ = host.commands().run_command(&format!("execute in {dimension} run summon minecraft:experience_orb {}.5 {}.5 {}.5 {{Value:{orb}s}}", pos[0], pos[1], pos[2]));
        }
    }
}

/// The tractor beam's screen: its slots and energy (`GuiLaserTractorBeam`).
const TRACTOR_SCREEN: [f32; 2] = [176.0, 166.0];

fn tractor_slots() -> Vec<Option<[f32; 2]>> {
    let mut slots: Vec<Option<[f32; 2]>> = (0..TRACTOR_SLOTS).map(|i| Some([8.0 + (i % 9) as f32 * 18.0, 16.0 + (i / 9) as f32 * 18.0])).collect();
    // The upgrades live in the upgrade window, so their real slots sit off the screen.
    slots.extend([Some([-10_000.0, -10_000.0]); 2]);
    slots
}

/// Whether the tractor beam has an experience containment upgrade installed.
fn has_upgrade(nbt: &Compound) -> bool {
    crate::upgrade_install::Component::read(nbt).is_some_and(|c| c.has(XP_UPGRADE))
}

/// Only the experience containment upgrade goes in the upgrade slot, nothing else in the catch.
struct TractorSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for TractorSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, "laser_tractor_beam", UPGRADES, event);
    }
}

/// A sneaking configurator click in a configurating mode on an amplifier steps its redstone
/// control and says it.
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let keys = KEYS.get()?;
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    if player.entity().is_shift_key_down(&*host) != Some(true) || level.block(&*host, pos) != Some(keys.amplifier) {
        return None;
    }
    let be = host.block_entity(level, pos)?;
    let data = be.data(&*host).unwrap_or_default();
    let now = text(&data, "redstone_control").unwrap_or_else(|| CONTROLS[0].into());
    let next = CONTROLS[(CONTROLS.iter().position(|c| *c == now).unwrap_or(0) + 1) % CONTROLS.len()];
    let mut patch = Compound::new();
    patch.insert("redstone_control".into(), Tag::String(next.into()));
    be.merge_data(host, patch).ok()?;
    crate::configurator::actionbar(host, player, &format!("{{\"translate\":\"redstone_control.mekanism.{next}\",\"color\":\"gray\"}}"));
    Some(InteractionResult::Success)
}

pub fn register(r: &mut dyn Registrar) {
    let keys = Keys {
        laser: r.block_key("mekanism:laser"),
        amplifier: r.block_key("mekanism:laser_amplifier"),
        tractor: r.block_key("mekanism:laser_tractor_beam"),
        // `ItemAtomicDisassembler.fullyChargedStack`: loot looks at the item, not its charge.
        disassembler: r.item_key("mekanism:atomic_disassembler"),
        chip: r.particle_key("minecraft:block"),
    };
    let token = r.payload_handlers().registrar("2").play_to_client_typed::<Beam>(PayloadId("mekanism:laser_beam".into()), |value, _| {
        let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
        if waiting.len() < MOST_BEAMS {
            waiting.push(value);
        }
        Ok(())
    });
    let _ = TOKEN.set(token);
    // Lasers take energy at the back only (`provide_back_energy` below); amplifiers take only beams
    // and give to cables on every side.
    r.block_energy(
        &keys.laser,
        ModEnergyBuffer { capacity: crate::energy::clamp_i32(laser_storage()), max_insert: crate::energy::clamp_i32(laser_storage()), max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() },
    );
    r.block_energy(
        &keys.amplifier,
        ModEnergyBuffer {
            capacity: crate::energy::clamp_i32(amplifier_storage()),
            max_insert: 0,
            max_extract: crate::energy::clamp_i32(amplifier_storage()),
            insert_faces: [false; 6],
            extract_faces: [true; 6],
            ..Default::default()
        },
    );
    r.block_energy(
        &keys.tractor,
        ModEnergyBuffer { capacity: crate::energy::clamp_i32(tractor_storage()), max_insert: 0, max_extract: 0, insert_faces: [false; 6], extract_faces: [false; 6], ..Default::default() },
    );
    let all: Vec<usize> = (0..TRACTOR_SLOTS).collect();
    r.block_container(
        &keys.tractor,
        mod_api::ModContainer {
            slots: TRACTOR_SLOTS + 2,
            faces: std::array::from_fn(|_| all.clone()),
            inputs: vec![],
            outputs: all.clone(),
            menu: Some("mekanism:laser_tractor_beam".to_owned()),
            ..Default::default()
        },
    );
    crate::use_prediction::open_menu(r, keys.tractor);
    // The amplifier's screen (`withGui(LASER_AMPLIFIER)`); Horizon menus have at least one slot,
    // which the screen leaves out. Its redstone output (`AttributeRedstoneEmitter`).
    r.block_container(&keys.amplifier, mod_api::ModContainer { slots: 1, menu: Some(AMPLIFIER.to_owned()), ..Default::default() });
    crate::use_prediction::open_menu(r, keys.amplifier);
    r.block_part(keys.amplifier, AmplifierSignal);
    r.menu_part("mekanism:laser_tractor_beam", TractorSlots);
    let _ = KEYS.set(keys);
    for name in ["laser", "laser_amplifier", "laser_tractor_beam"] {
        let id = format!("mekanism:{name}");
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, Laser).expect("mekanism laser type");
        crate::machine_sound::attach(r, &kind, &id);
        if name == "laser" {
            crate::sides::provide_back_energy(r, &kind);
        } else {
            crate::security_tab::secured(&kind);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct S(&'static str, u32);
    impl crate::machine::Stack for S {
        fn count(&self) -> u32 {
            self.1
        }
        fn with_count(&self, count: u32) -> Self {
            S(self.0, count)
        }
        fn stacks_with(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    #[test]
    fn a_shield_takes_what_its_component_says() {
        // Looking south (yaw 0) at a laser to the south, and to the north.
        let ahead = angle_to(0.0, [0.0, 64.0, 0.0], [0.0, 64.0, 5.0]);
        let behind = angle_to(0.0, [0.0, 64.0, 0.0], [0.0, 64.0, -5.0]);
        assert!(ahead < 1e-6 && behind > 3.1);
        // Yaw 90 looks west (-x).
        assert!(angle_to(90.0, [0.0, 64.0, 0.0], [-5.0, 64.0, 0.0]) < 1e-6);
        // Vanilla's shield: everything within 90 degrees, no wear under 3.
        let float = |v: f32| Tag::Float(v.to_bits());
        let of = |fields: &[(&str, Tag)]| Tag::Compound(fields.iter().map(|(k, v)| ((*k).into(), v.clone())).collect());
        let shield = of(&[("item_damage", of(&[("threshold", float(3.0)), ("base", float(1.0)), ("factor", float(1.0))])), ("bypassed_by", Tag::String("#minecraft:bypasses_shield".into()))]);
        let shield = Blocks::read(&shield).unwrap();
        assert_eq!((shield.blocked(8.4, ahead, |_| true), shield.blocked(8.4, behind, |_| true)), (8.4, 0.0));
        assert_eq!((shield.wear(2.0), shield.wear(8.4)), (0, 9));
        // One that takes half, two at least, from lasers only, all around.
        let half = of(&[("damage_reductions", Tag::List(vec![of(&[("horizontal_blocking_angle", float(180.0)), ("type", Tag::String(DAMAGE.into())), ("base", float(2.0)), ("factor", float(0.5))])]))]);
        let half = Blocks::read(&half).unwrap();
        assert_eq!((half.blocked(8.0, behind, |_| true), half.blocked(8.0, behind, |_| false), half.blocked(1.0, ahead, |_| true)), (6.0, 0.0, 1.0));
        assert!(half.bypassed_by.is_none() && half.wear(0.5) == 0 && half.wear(2.7) == 2);
    }

    #[test]
    fn a_beam_is_two_crossed_quads() {
        // 2 blocks north (-z), half a block to each side.
        for q in beam_quads([0.5, 0.5, 0.0], [0.5, 0.5, -2.0], 0.5) {
            assert_eq!(q.map(|c| c[2]), [-2.0, 0.0, 0.0, -2.0]);
            // Half a block to each side of the middle, across the diagonal.
            let across = [q[2][0] - q[1][0], q[2][1] - q[1][1]];
            assert!((across[0].hypot(across[1]) - 1.0).abs() < 1e-6);
        }
        assert_eq!(beam_quads([0.5, 1.0, 0.5], [0.5, 2.0, 0.5], 0.1)[0][0][1], 2.0);
    }

    #[test]
    fn a_beam_lives_five_ticks_and_its_copies_overlap() {
        let beam = Beam::new([0.0; 3], [0.0, 0.0, 9.0], 0.1);
        let mut beams = Beams::default();
        for now in 100..110 {
            beams.take(beam, now);
            beams.age(now);
        }
        let quads = beams.quads();
        assert_eq!((quads.len(), quads[0].color), (2, beam_color(5)), "one a tick: five at a time");
        assert_eq!((beam_color(1), beam_color(5)), (0x1A_FF_00_00, 0x6A_FF_00_00));
        beams.take(Beam::new([0.0; 3], [0.0, 0.0, 9.0], 0.05), 109);
        assert_eq!(beams.quads().len(), 4, "a narrower one is another");
        beams.age(113);
        assert_eq!(beams.quads()[0].color, beam_color(1));
        beams.age(114);
        assert!(beams.0.is_empty());
        beams.take(beam, 500);
        beams.age(3);
        assert!(beams.0.is_empty(), "another world's clock");
    }

    #[test]
    fn chips_fly_from_the_face_hit() {
        let slab = [0.0, 0.0, 0.0, 1.0, 0.5, 1.0];
        let up = chip_at(slab, BlockFace::Up, [0.0, 0.5, 1.0]);
        assert!([0.1, 0.6, 0.9].iter().zip(up).all(|(a, b)| (a - b).abs() < 1e-9), "{up:?}");
        assert_eq!(chip_at(slab, BlockFace::West, [0.5; 3])[0], -0.1);
        assert!((chip_at(slab, BlockFace::South, [0.5; 3])[2] - 1.1).abs() < 1e-9);
    }

    #[test]
    fn contained_experience_stops_at_the_int_limit() {
        assert_eq!(contained(5, 7), 12);
        assert_eq!(contained(5, -3), 5);
        assert_eq!(contained(i64::from(i32::MAX) - 1, 10), i64::from(i32::MAX));
    }

    #[test]
    fn a_tractor_beam_stacks_its_catch_first_and_says_what_is_left() {
        let mut items: Vec<Option<S>> = vec![None, Some(S("dirt", 60)), Some(S("stone", 64))];
        // Tops up the dirt stack, then the empty slot.
        assert_eq!(collect(&mut items, &S("dirt", 10), 64), 0);
        assert_eq!(items, vec![Some(S("dirt", 6)), Some(S("dirt", 64)), Some(S("stone", 64))]);
        // No room for more than fits.
        assert_eq!(collect(&mut items, &S("stone", 70), 64), 70);
        assert_eq!(collect(&mut items, &S("dirt", 70), 64), 12);
        assert_eq!(tractor_slots()[26], Some([152.0, 52.0]));
    }

    #[test]
    fn amplifier_thresholds_delay_and_output_follow_mekanism() {
        let mut nbt = Compound::new();
        let mut a = Amp::read(&nbt);
        assert_eq!((a.min, a.max, a.delay, a.output), (0, amplifier_storage(), 0, 0));
        // Defaults: everything it holds, every tick.
        assert_eq!(a.step(1_234, true), 1_234);
        assert_eq!(a.step(1_234, false), 0);
        // Min above the max pushes the max; firing below the min fails.
        a.set_max(1_000);
        a.set_min(2_000);
        assert_eq!((a.min, a.max), (2_000, 2_000));
        assert_eq!(a.step(1_500, true), 0);
        assert_eq!(a.step(5_000, true), 2_000);
        // A delay of 2 fires every third tick.
        a.delay = 2;
        let fired: Vec<bool> = (0..6).map(|_| a.step(5_000, true) > 0).collect();
        assert_eq!(fired, [false, true, false, false, true, false]);
        // Output modes.
        assert_eq!(a.signal(amplifier_storage(), true), 0);
        a.output = 1;
        assert_eq!((a.signal(0, true), a.signal(0, false)), (15, 0));
        a.output = 2;
        assert_eq!((a.signal(amplifier_storage(), false), a.signal(0, true)), (15, 0));
        // Buttons: thresholds by 100 kJ, the mode cycles; saved and read back.
        assert!(amp_press(&mut nbt, 1));
        assert!(amp_press(&mut nbt, AMP_OUTPUT_NEXT));
        assert!(!amp_press(&mut nbt, 4));
        let back = Amp::read(&nbt);
        assert_eq!((back.min, back.output), (100_000, 1));
    }

    #[test]
    fn amplifiers_fire_as_their_redstone_control_says() {
        assert!(can_fire("disabled", false, false));
        assert!(can_fire("high", true, true) && !can_fire("high", false, false));
        assert!(can_fire("low", false, true) && !can_fire("low", true, false));
        assert!(can_fire("pulse", true, false) && !can_fire("pulse", true, true));
        assert_eq!(laser_storage(), 80);
    }

    #[test]
    fn the_beam_widens_with_its_energy_and_spans_its_length() {
        assert!((beam_width(20) - 0.1).abs() < 1e-9);
        assert!((beam_width(5_000_000) - 0.6).abs() < 1e-9);
        let (min, max) = beam_box(Direction::South, [0.5, 0.5, 1.001], [0.5, 0.5, 5.0], 0.2);
        assert_eq!((min, max), ([0.4, 0.4, 1.001], [0.6, 0.6, 5.0]));
    }
}
