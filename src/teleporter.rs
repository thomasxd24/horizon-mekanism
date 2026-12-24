//! The teleporter (`TileEntityTeleporter`, `TeleporterFrequency`).
//!
//! A teleporter with a frame of teleporter frame blocks around the two blocks beside it (any
//! side, upright or turned, `hasFrame`) sends what walks into the frame to the nearest other
//! teleporter on its frequency, in this dimension first, then in others. Each entity costs 100 J
//! plus 2 J a block, or 1,000 J plus 2 J a block of scaled distance to another dimension, times
//! one plus its passengers (`calculateEnergyCost`); the teleporter holds 1,000 J. It arrives on the
//! destination's own frame spot, facing out of a sideways frame, and isn't sent back until it
//! leaves that frame. Players get Mekanism's `teleport` advancement trigger.
//!
//! The frequency is named in the teleporter's screen (public or private, `frequencies.rs`); with
//! none named, the item in its frequency slot links teleporters (the same item with the same
//! name, the port's first workaround).
//!
//! A named frequency has a colour (purple at first), stepped with the colour button on the
//! screen; a ready teleporter draws its portal across the frame in that colour
//! (`RenderTeleporter`). An anchor upgrade in its upgrade slot keeps its chunk loaded
//! (`TileComponentChunkLoader`).
//!
//! Adapted: teleporters are found while loaded (Mekanism also keeps them in a saved frequency
//! list), so a destination in an unloaded chunk without an anchor isn't found; the portal is two
//! flat faces of Mekanism's texture, tinted opaque (Mekanism: 75% alpha); no particles shown.

use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, ItemStack, LevelRef, LevelSide, ModContainer, ModEnergyBuffer, Registrar, Screen, ScreenDrawEvent,
    ScreenEvent, ServerHost, Tag,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

pub const ID: &str = "mekanism:teleporter";
pub const FRAME: &str = "mekanism:teleporter_frame";
/// `UsageConfig.teleporterBase`, `teleporterDistance`, `teleporterDimensionPenalty`; `StorageConfig.teleporter`.
pub fn costs() -> Costs {
    use crate::config::usage::{TELEPORTER_BASE, TELEPORTER_DIMENSION_PENALTY, TELEPORTER_DISTANCE};
    (TELEPORTER_BASE.get(), TELEPORTER_DISTANCE.get() as f64, TELEPORTER_DIMENSION_PENALTY.get())
}
pub fn capacity() -> i64 {
    crate::config::storage::TELEPORTER.get()
}
/// Ticks a destination waits after receiving (`teleDelay`).
const DELAY: i32 = 5;

pub mod slot {
    pub const ENERGY: usize = 0;
    pub const FREQUENCY: usize = 1;
    /// The upgrade input and output.
    pub const UPGRADES: [usize; 2] = [2, 3];
    pub const COUNT: usize = 4;
}

/// `EnumColor`: lang name and RGB, in Mekanism's order (purple, 5, is a frequency's first).
pub const COLORS: [(&str, u32); 18] = [
    ("black", 0x404040),
    ("blue", 0x366BD0),
    ("green", 0x59C15F),
    ("cyan", 0x00F3D0),
    ("dark_red", 0xC9071F),
    ("purple", 0xA460D9),
    ("orange", 0xFFA160),
    ("light_gray", 0xCFCFCF),
    ("gray", 0x7A7A7A),
    ("light_blue", 0x559EFF),
    ("lime", 0x75FF89),
    ("aqua", 0x30FFF9),
    ("red", 0xFF383C),
    ("magenta", 0xD55ECB),
    ("yellow", 0xFFDD4F),
    ("white", 0xFFFFFF),
    ("brown", 0xA17649),
    ("pink", 0xFFBCC4),
];
pub const DEFAULT_COLOR: usize = 5;

/// The colour step of the colour button (`getNext`, `getPrevious`).
pub fn step_color(color: usize, next: bool) -> usize {
    if next { (color + 1) % COLORS.len() } else { (color + COLORS.len() - 1) % COLORS.len() }
}

const COLOR_SECTION: &str = "frequency_colors_teleporter";

/// A named frequency's colour.
pub fn color_of(key: &crate::entangloporter::Key) -> usize {
    match crate::world_data::section(COLOR_SECTION).and_then(|c| c.get(&key.encode().as_str().into()).cloned()) {
        Some(Tag::Byte(b)) => (b as usize).min(COLORS.len() - 1),
        _ => DEFAULT_COLOR,
    }
}

pub(crate) fn set_color(key: &crate::entangloporter::Key, color: usize) {
    let mut c = crate::world_data::section(COLOR_SECTION).unwrap_or_default();
    c.insert(key.encode().as_str().into(), Tag::Byte(color as i8));
    crate::world_data::set_section(COLOR_SECTION, c);
}

/// The portal model was refused once (logged; flat faces are drawn instead).
static PORTAL_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Full block and sky light, as `draw.light` packs it.
const FULL_BRIGHT: u32 = 0xF0F0;

/// The portal's colour: the frequency's RGB at 75% alpha (`MekanismRenderer.getColorARGB`).
pub fn portal_argb(rgb: u32) -> u32 {
    (((0.75f32 * 255.0) as u32) << 24) | (rgb & 0xFF_FF_FF)
}

/// The box the portal fills, from the teleporter (`RenderTeleporter.setBounds`): two blocks
/// along the frame's side, one across, 0.46 to 0.54 on the third axis.
pub fn portal_bounds(dir: [i32; 3], rotated: bool) -> ([f32; 3], [f32; 3]) {
    let alt = alt_axis(dir, rotated);
    let positive = dir.iter().sum::<i32>() > 0;
    let (lo, hi) = if positive { (1.0, 3.0) } else { (-2.0, 0.0) };
    let mut min = [0.46f32; 3];
    let mut max = [0.54f32; 3];
    for i in 0..3 {
        if dir[i] != 0 {
            min[i] = lo;
            max[i] = hi;
        } else if alt[i] != 0 {
            min[i] = 0.0;
            max[i] = 1.0;
        }
    }
    (min, max)
}

/// `TeleporterStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ready = 1,
    NoFrame = 2,
    NoDestination = 3,
    NeedsEnergy = 4,
    NoFrequency = 5,
}

/// The six directions as steps.
pub const DIRECTIONS: [[i32; 3]; 6] = [[0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]];

fn add(a: [i32; 3], b: [i32; 3], k: i32) -> [i32; 3] {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

/// The frame blocks for a frame on side `dir` (`hasFrame`): pairs either side of the two inner
/// spots and of the end, and the end itself.
fn alt_axis(dir: [i32; 3], rotated: bool) -> [i32; 3] {
    if rotated {
        if dir[2] != 0 { [1, 0, 0] } else { [0, 0, 1] }
    } else if dir[1] != 0 {
        [1, 0, 0]
    } else {
        [0, 1, 0]
    }
}

pub fn frame_blocks(dir: [i32; 3], rotated: bool) -> Vec<[i32; 3]> {
    let alt = alt_axis(dir, rotated);
    let mut out = Vec::with_capacity(9);
    for k in 0..=3 {
        let c = add([0, 0, 0], dir, k);
        out.push(add(c, alt, -1));
        out.push(add(c, alt, 1));
    }
    out.push(add([0, 0, 0], dir, 3));
    out
}

/// `getFrameDirection`: the first side with a frame, upright then turned.
pub fn frame_direction(is_frame: impl Fn([i32; 3]) -> bool) -> Option<[i32; 3]> {
    frame_of(is_frame).map(|(d, _)| d)
}

/// The frame's side and whether it is turned.
pub fn frame_of(is_frame: impl Fn([i32; 3]) -> bool) -> Option<([i32; 3], bool)> {
    DIRECTIONS.into_iter().find_map(|d| [false, true].into_iter().find(|r| frame_blocks(d, *r).into_iter().all(&is_frame)).map(|r| (d, r)))
}

/// `getTeleporterTargetPos`: where entities arrive, from the teleporter.
/// The second block of the portal particles (`sendTeleportParticles`): up for a frame above,
/// below or missing, else the frame's side.
pub fn particle_side(frame: Option<[i32; 3]>) -> [i32; 3] {
    match frame {
        Some(d) if d[1] == 0 => d,
        _ => [0, 1, 0],
    }
}

pub fn target_offset(frame: Option<[i32; 3]>) -> [i32; 3] {
    match frame {
        None => [0, 1, 0],
        Some([0, -1, 0]) => [0, -2, 0],
        Some(d) => d,
    }
}

/// `alignPlayer` for a sideways frame: the yaw facing the frame's far end.
pub fn arrival_yaw(frame: Option<[i32; 3]>) -> Option<f32> {
    match frame? {
        [0, 0, -1] => Some(180.0),
        [0, 0, 1] => Some(0.0),
        [-1, 0, 0] => Some(90.0),
        [1, 0, 0] => Some(270.0),
        _ => None,
    }
}

/// `calculateEnergyCost` for an entity at `from` going to `to`; `scales` are the coordinate
/// scales of the two dimensions when they differ.
pub fn energy_cost(from: [f64; 3], to: [i32; 3], scales: Option<(f64, f64)>, passengers: usize) -> i64 {
    cost_with(costs(), from, to, scales, passengers)
}

/// Base, per-block and other-dimension costs.
pub type Costs = (i64, f64, i64);
/// `GearConfig.portableTeleporterBase`, `portableTeleporterDistance`, `portableTeleporterDimensionPenalty`.
pub fn portable_costs() -> Costs {
    use crate::config::gear::{PORTABLE_TELEPORTER_BASE, PORTABLE_TELEPORTER_DIMENSION_PENALTY, PORTABLE_TELEPORTER_DISTANCE};
    (PORTABLE_TELEPORTER_BASE.get(), PORTABLE_TELEPORTER_DISTANCE.get() as f64, PORTABLE_TELEPORTER_DIMENSION_PENALTY.get())
}
pub fn cost_with((base, per_block, penalty): Costs, from: [f64; 3], to: [i32; 3], scales: Option<(f64, f64)>, passengers: usize) -> i64 {
    let to = to.map(f64::from);
    let distance_cost = match scales {
        None => (per_block * ((from[0] - to[0]).powi(2) + (from[1] - to[1]).powi(2) + (from[2] - to[2]).powi(2)).sqrt()).round() as i64,
        Some((current, target)) => {
            let dy = from[1] - to[1];
            let (dx, dz) = if current <= target {
                let s = current / target;
                (from[0] * s - to[0], from[2] * s - to[2])
            } else {
                let s = target / current;
                (from[0] - to[0] * s, from[2] - to[2] * s)
            };
            penalty + (per_block * (dx * dx + dy * dy + dz * dz).sqrt()).round() as i64
        }
    };
    let cost = base.saturating_add(distance_cost.min(i64::from(i32::MAX)));
    cost.saturating_mul(1 + passengers as i64).min(i64::from(i32::MAX))
}

/// A teleporter somewhere: dimension and position.
pub type Place = (String, [i32; 3]);

/// `TeleporterFrequency.getClosestCoords`: the nearest other one in this dimension, else the
/// first in another.
pub fn closest<'a>(here: &Place, others: impl Iterator<Item = &'a Place>) -> Option<Place> {
    let mut best: Option<(f64, &Place)> = None;
    let mut elsewhere = None;
    for p in others {
        if p == here {
            continue;
        }
        if p.0 == here.0 {
            let d: f64 = (0..3).map(|i| f64::from(p.1[i] - here.1[i]).powi(2)).sum();
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, p));
            }
        } else if elsewhere.is_none() {
            elsewhere = Some(p);
        }
    }
    best.map(|(_, p)| p).or(elsewhere).cloned()
}

/// The loaded teleporters by frequency, with the game time each last ticked.
static FREQUENCIES: Mutex<BTreeMap<String, BTreeMap<Place, i64>>> = Mutex::new(BTreeMap::new());

/// Per teleporter: who just arrived (not sent back while in the frame), and the receive delay.
#[derive(Default)]
struct Arrivals {
    entities: BTreeSet<u32>,
    delay: i32,
}
static ARRIVALS: Mutex<BTreeMap<Place, Arrivals>> = Mutex::new(BTreeMap::new());

struct Raw(&'static str);
impl mod_api::Component for Raw {
    type Value = Tag;
    fn id(&self) -> &str {
        self.0
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

/// The frequency an item names: its id and its custom name.
pub(crate) fn frequency(host: &dyn Host, stack: &ItemStack) -> String {
    let name = stack.get(&Raw("minecraft:custom_name")).map(|t| format!("{t:?}")).unwrap_or_default();
    format!("{}|{name}", stack.item().id(host))
}

fn frame_in(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<[i32; 3]> {
    frame_direction(|o| level.block_state(host, add(pos, o, 1)).is_some_and(|s| s.block().id(host) == FRAME))
}

fn passengers(host: &dyn Host, entity: mod_api::EntityRef) -> usize {
    entity.passengers(host).map_or(0, |list| list.iter().map(|p| 1 + passengers(host, *p)).sum())
}

/// Sends what stands in the frame (only when `can_function`); returns the status.
fn tick(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], energy: &mut i64, freq: Option<String>, can_function: bool) -> Status {
    let dim = host.dimension().to_owned();
    let here: Place = (dim.clone(), pos);
    let now = level.game_time(&*host).unwrap_or(0);
    let frame = frame_in(&*host, level, pos);
    let destination = {
        let mut all = FREQUENCIES.lock().unwrap();
        for list in all.values_mut() {
            list.remove(&here);
        }
        let Some(freq) = freq else { return Status::NoFrequency };
        let list = all.entry(freq).or_default();
        list.insert(here.clone(), now);
        list.retain(|_, t| now - *t <= 20);
        closest(&here, list.keys())
    };
    let Some(frame) = frame else { return Status::NoFrame };
    let Some(dest) = destination else { return Status::NoDestination };
    let mut arrivals = ARRIVALS.lock().unwrap();
    let mine = arrivals.entry(here.clone()).or_default();
    // In the frame: the two blocks beside the teleporter.
    let a = add(pos, frame, 1);
    let b = add(pos, frame, 2);
    let min = [0, 1, 2].map(|i| f64::from(a[i].min(b[i])));
    let max = [0, 1, 2].map(|i| f64::from(a[i].max(b[i]) + 1));
    let inside = level.entities_in(&*host, min, max).unwrap_or_default();
    mine.entities.retain(|e| inside.iter().any(|i| i.id() == *e));
    if mine.delay > 0 {
        mine.delay -= 1;
        return Status::Ready;
    }
    let mut waiting = Vec::new();
    for e in inside {
        if mine.entities.contains(&e.id()) || e.is_passenger(&*host).unwrap_or(false) {
            continue;
        }
        let player = e.uuid(host).and_then(|u| host.player(u));
        if player.is_some_and(|p| p.is_spectator(&*host).unwrap_or(false)) {
            continue;
        }
        waiting.push(e);
    }
    drop(arrivals);
    let Some(dest_level) = host.level(&dest.0) else { return Status::NoDestination };
    let scales = (dest.0 != dim).then(|| {
        let scale = |l: LevelRef| l.dimension_type(&*host).map_or(1.0, |t| t.coordinate_scale);
        (scale(level), scale(dest_level))
    });
    let costs: Vec<i64> = waiting.iter().map(|e| e.position(&*host).map_or(i64::MAX, |p| energy_cost(p, dest.1, scales, passengers(&*host, *e)))).collect();
    if costs.iter().fold(0i64, |s, c| s.saturating_add(*c)) > *energy {
        return Status::NeedsEnergy;
    }
    // `canFunction()`: held by redstone, ready but sending nothing.
    if !can_function {
        return Status::Ready;
    }
    let dest_frame = frame_in(&*host, dest_level, dest.1);
    let to = add(dest.1, target_offset(dest_frame), 1);
    let at = [f64::from(to[0]) + 0.5, f64::from(to[1]), f64::from(to[2]) + 0.5];
    for (entity, cost) in waiting.into_iter().zip(costs) {
        let from = entity.position(&*host);
        let uuid = entity.uuid(host);
        let player = uuid.and_then(|u| host.player(u));
        let rotation = player.and(arrival_yaw(dest_frame)).map(|yaw| [yaw, entity.rotation(&*host).map_or(0.0, |r| r[1])]);
        let moved = if dest.0 == dim { entity.teleport_to(host, at, rotation) } else { entity.teleport_to_level(host, &dest.0, at, rotation) };
        if !moved {
            continue;
        }
        *energy -= cost;
        {
            let mut arrivals = ARRIVALS.lock().unwrap();
            let theirs = arrivals.entry(dest.clone()).or_default();
            theirs.entities.insert(entity.id());
            theirs.delay = DELAY;
        }
        let sound = if player.is_some() { "minecraft:entity.player.teleport" } else { "minecraft:entity.enderman.teleport" };
        if let Some(from) = from
            && (dest.0 != dim || (0..3).map(|i| (from[i] - at[i]).powi(2)).sum::<f64>() >= 25.0)
        {
            let _ = level.play_sound(host, sound, from, mod_api::SoundSource::Neutral, 1.0, 1.0);
        }
        let _ = dest_level.play_sound(host, sound, at, mod_api::SoundSource::Neutral, 1.0, 1.0);
        // `sendTeleportParticles`: at the arrival spot and the frame's next one.
        crate::portal_fx::send(host, dest_level, to, particle_side(dest_frame));
        if let Some(u) = uuid
            && player.is_some()
        {
            crate::advancements::fire(host, u, "mekanism:teleport");
        }
    }
    Status::Ready
}

struct Teleporter;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Teleporter {
    /// Its placer owns it, so its screen lists their private frequencies.
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        crate::frequencies::own(host, event);
    }
}

/// Menu data: energy (2), status, position (6), then the frequency panel, then the colour,
/// then the redstone control.
const D_POS: usize = 3;
const D_FREQ: usize = D_POS + 6;
const D_COLOR: usize = D_FREQ + crate::frequencies::DATA;
const D_REDSTONE: usize = D_COLOR + 1;
pub(crate) const DATA: usize = D_REDSTONE + 1;
/// The colour button (`ColorButton`), right of the status screen.
const COLOR_BUTTON: [f32; 4] = [138.0, 116.0, 18.0, 18.0];
/// Saved portal for clients: frame side (index in `DIRECTIONS`), turned, RGB.
const PORTAL: &str = "portal";
pub(crate) const KIND: &str = "teleporter";
const PANEL: crate::frequencies::Panel = crate::frequencies::Panel { at: [8.0, 14.0] };
static PUBLIC: Mutex<bool> = Mutex::new(true);

/// The frequency a teleporter links by: its named one, else its slot's item.
fn linked(host: &dyn Host, nbt: &Compound, item: Option<&ItemStack>) -> Option<String> {
    crate::frequencies::of(nbt).map(|k| crate::frequencies::link(&k)).or_else(|| item.map(|s| frequency(host, s)))
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Teleporter {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        nbt.insert("energy".into(), Tag::Long(0));
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(slot::COUNT), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        let mut energy = match fields.nbt.get(&"energy".into()) {
            Some(Tag::Long(v)) => *v,
            Some(Tag::Int(v)) => i64::from(*v),
            _ => 0,
        }
        .clamp(0, capacity());
        crate::machines::charge_from_slot(&*host, &mut fields.items, slot::ENERGY, &mut energy, capacity());
        let freq = linked(&*host, &fields.nbt, fields.items[slot::FREQUENCY].as_ref());
        let can_function = crate::redstone::check(&*host, level, event.pos, &mut fields.nbt);
        let status = tick(host, level, event.pos, &mut energy, freq, can_function);
        fields.nbt.insert("energy".into(), Tag::Long(energy));
        // The portal clients draw, while ready.
        let named = crate::frequencies::of(&fields.nbt);
        let color = named.as_ref().map_or(DEFAULT_COLOR, color_of);
        let portal = (status == Status::Ready)
            .then(|| frame_of(|o| level.block_state(&*host, add(event.pos, o, 1)).is_some_and(|s| s.block().id(&*host) == FRAME)))
            .flatten()
            .map(|(d, r)| vec![DIRECTIONS.iter().position(|x| *x == d).unwrap_or(1) as i32, i32::from(r), COLORS[color].1 as i32]);
        let had = match fields.nbt.get(&PORTAL.into()) {
            Some(Tag::IntArray(v)) => Some(v.clone()),
            _ => None,
        };
        // `TileEntityTeleporter.getRedstoneLevel`: full while its portal shows.
        crate::comparator::report(host, level, event.pos, if portal.is_some() { 15 } else { 0 });
        if had != portal {
            match &portal {
                Some(v) => fields.nbt.insert(PORTAL.into(), Tag::IntArray(v.clone())),
                None => fields.nbt.remove(&PORTAL.into()),
            };
        }
        // An anchor upgrade keeps its chunk loaded.
        let anchored = crate::upgrade_install::tick(&*host, "teleporter", &mut fields.items, slot::UPGRADES, &mut fields.nbt).has("mekanism:anchor");
        crate::upgrade_install::send(host, event.pos, &mut fields.nbt);
        let want = if anchored { vec![[event.pos[0] >> 4, event.pos[2] >> 4]] } else { vec![] };
        crate::stabilizer::keep_forced(host, level, event.pos, &mut fields.nbt, &want);
        let [e0, e1] = crate::machine::split_data(energy);
        fields.data[..3].copy_from_slice(&[e0, e1, status as i32]);
        if crate::mb_screen::viewed(host.dimension(), event.pos) {
            for (i, v) in event.pos.iter().enumerate() {
                fields.data[D_POS + 2 * i] = v >> 16;
                fields.data[D_POS + 2 * i + 1] = v & 0xFFFF;
            }
            let owner = crate::frequencies::owner(&fields.nbt);
            fields.data[D_FREQ..D_COLOR].copy_from_slice(&crate::frequencies::menu_data(KIND, &fields.nbt, owner));
            fields.data[D_COLOR] = if named.is_some() { color as i32 } else { -1 };
            fields.data[D_REDSTONE] = crate::redstone::data(&fields.nbt);
        }
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn pre_remove_side_effects(&self, _: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::PreRemoveSideEffectsEvent<'_>) {
        crate::stabilizer::pre_remove(&event.entity.nbt, [event.pos.x, event.pos.y, event.pos.z]);
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let mut tag = Compound::new();
        if let Some(p) = event.entity.nbt.get(&PORTAL.into()) {
            tag.insert(PORTAL.into(), p.clone());
        }
        crate::security_tab::tag_into(&event.entity.nbt, &mut tag);
        Some(tag)
    }

    /// The portal across the frame (`RenderTeleporter`): a translucent cuboid in the frequency's
    /// colour at 75% alpha (`getColorARGB(color, 0.75F)`), lit fully. Two flat faces when the
    /// portal model isn't baked.
    fn block_entity_submit(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        let Some(Tag::IntArray(v)) = event.entity.nbt.get(&PORTAL.into()) else { return };
        let &[d, r, rgb] = v.as_slice() else { return };
        let Some(dir) = DIRECTIONS.get(d.max(0) as usize).copied() else { return };
        let (min, max) = portal_bounds(dir, r != 0);
        if let Some(model) = crate::visuals::portal_model() {
            let draw = &mut *event.draw;
            let light = draw.light();
            draw.set_light(FULL_BRIGHT);
            draw.push();
            draw.translate(min);
            draw.scale([0, 1, 2].map(|i| max[i] - min[i]));
            let drawn = draw.terrain_model_colored(model, mod_api::TerrainModelOptions::default(), portal_argb(rgb as u32));
            draw.pop();
            draw.set_light(light);
            match drawn {
                Ok(()) => return,
                Err(e) => {
                    if !PORTAL_REFUSED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        eprintln!("[mekanism] teleporter portal model refused ({e:?}); drawing flat faces");
                    }
                }
            }
        }
        let thin = (0..3).find(|i| max[*i] - min[*i] < 0.5).unwrap_or(2);
        let (u, w) = match thin {
            0 => (2, 1),
            1 => (0, 2),
            _ => (0, 1),
        };
        let draw = &mut *event.draw;
        draw.unlit(true);
        for plane in [min[thin], max[thin]] {
            let at = |a: f32, b: f32| {
                let mut p = [0.0; 3];
                p[thin] = plane;
                p[u] = a;
                p[w] = b;
                p
            };
            let front = [at(min[u], max[w]), at(min[u], min[w]), at(max[u], min[w]), at(max[u], max[w])];
            let back = [front[3], front[2], front[1], front[0]];
            for corners in [front, back] {
                draw.quad("mekanism:block/teleporter_portal", corners, [0.0, 0.0, 16.0, 16.0], rgb as u32 & 0xFF_FF_FF);
            }
        }
        draw.unlit(false);
    }

    /// 199 leaves the named frequency, 200 + i picks listed one i; 197 and 198 step its colour.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        {
            let mut fields = (*event.entity).clone();
            if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, slot::UPGRADES, event.context) {
                *event.entity = fields;
                return;
            }
        }
        if matches!(event.context.id, 197 | 198) {
            if let Some(k) = crate::frequencies::of(&event.entity.nbt) {
                set_color(&k, step_color(color_of(&k), event.context.id == 197));
            }
            return;
        }
        let mut fields = (*event.entity).clone();
        if crate::redstone::press(&mut fields.nbt, event.context.id) || crate::frequencies::press(KIND, &mut fields.nbt, event.context.id, event.context.player) {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen { width: 176.0, height: 220.0, slots: crate::machine::screen_slots(SCREEN_SLOTS.to_vec()), inventory_y: 138.0, inventory_x: 8.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if let Some(b) = crate::machine_screen::click(&spec(), event.at, event.right) {
            return Some(b);
        }
        if crate::mb_screen::inside(event.at, COLOR_BUTTON) {
            return (event.data.get(D_COLOR).is_some_and(|c| *c >= 0)).then_some(if event.right { 198 } else { 197 });
        }
        PANEL.click(ID, &PUBLIC, event.at, event.data.get(D_FREQ..).unwrap_or_default())
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if let Some(&v) = event.data.get(D_REDSTONE) {
            event.lines.extend(crate::machine_screen::tooltip(host, &spec(), 0, 0, 0, event.at, crate::redstone::shown(v)));
        }
        if crate::machine_screen::window_covers(&spec(), event.at) || !event.lines.is_empty() {
            return;
        }
        if crate::mb_screen::inside(event.at, COLOR_BUTTON) {
            let line = match event.data.get(D_COLOR).copied().filter(|c| *c >= 0) {
                Some(c) => crate::mb_screen::tr(host, &format!("color.mekanism.{}", COLORS[(c as usize).min(COLORS.len() - 1)].0), &[]),
                None => crate::mb_screen::tr(host, "gui.mekanism.none", &[]),
            };
            event.lines.push(line);
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let kinds = [crate::gui::SlotKind::Power, crate::gui::SlotKind::Extra, crate::gui::SlotKind::Normal];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 220.0], &SCREEN_SLOTS[..2], |i| kinds[i], [8.0, 138.0]);
        let pos: [i32; 3] = std::array::from_fn(|i| (d[D_POS + 2 * i] << 16) | (d[D_POS + 2 * i + 1] & 0xFFFF));
        crate::text_input::attach(ID, pos, 16, crate::frequencies::valid_char);
        let draw = &mut *event.draw;
        PANEL.draw(host, draw, event.origin, ID, &PUBLIC, &d[D_FREQ..]);
        let energy = crate::machine::join_data(d[0], d[1]) as f32;
        crate::gui::power_bar(draw, [ox + 160.0, oy + 86.0, 8.0, 48.0], energy / capacity() as f32);
        let key = status_key(d[2]);
        let text = host.translate(key).unwrap_or_else(|| key.to_owned());
        let lines = [crate::frequencies::current_line(host, &d[D_FREQ..]), text];
        crate::mb_screen::inner_screen(draw, [ox + 30.0, oy + 86.0, 126.0, 26.0], &lines, 0.8);
        if d[2] != 1 {
            draw.fill([ox + 31.0, oy + 98.0, 2.0, 8.0], 0xFF_FF_55_55);
        }
        // The colour button: the frequency's colour, or blank with none named.
        let b = [ox + COLOR_BUTTON[0], oy + COLOR_BUTTON[1], COLOR_BUTTON[2], COLOR_BUTTON[3]];
        crate::mb_screen::button(draw, b, "", d[D_COLOR] >= 0, 0xFF_40_40_40);
        if let Some(&(_, rgb)) = usize::try_from(d[D_COLOR]).ok().and_then(|c| COLORS.get(c)) {
            draw.fill([b[0] + 3.0, b[1] + 3.0, b[2] - 6.0, b[3] - 6.0], 0xFF00_0000 | rgb);
        }
        // The title, inventory label, upgrade window (anchor), redstone and security tabs.
        crate::machine_screen::draw(host, spec(), draw, event.origin, crate::redstone::shown(d[D_REDSTONE]));
    }
}

/// The machine frame; the anchor upgrade lives in the upgrade window.
fn spec() -> crate::machine_screen::Spec {
    crate::machine_screen::Spec { title_y: 4.0, inventory_label: [8.0, 127.0], ..crate::machine_screen::Spec::with("teleporter", 0, slot::UPGRADES, false) }
}

/// The lang key of a [`Status`] number.
pub(crate) fn status_key(status: i32) -> &'static str {
    match status {
        1 => "teleporter.mekanism.ready",
        2 => "teleporter.mekanism.no_frame",
        3 => "teleporter.mekanism.no_destination",
        4 => "teleporter.mekanism.needs_energy",
        _ => "frequency.mekanism.none",
    }
}

/// The frequency a portable teleporter was linked to.
pub const LINK: &str = "mekanism:frequency_link";

pub(crate) struct Link;
impl mod_api::Component for Link {
    type Value = String;
    fn id(&self) -> &str {
        LINK
    }
    fn decode(&self, value: &Tag) -> Option<String> {
        match value {
            Tag::String(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        }
    }
    fn encode(&self, value: String) -> Tag {
        Tag::String(value.as_str().into())
    }
}

/// The portable teleporter (`ItemPortableTeleporter`, `PacketPortableTeleporterTeleport`).
struct Portable;

pub(crate) fn set_held(host: &mut dyn ServerHost, player: mod_api::PlayerRef, hand: mod_api::Hand, stack: ItemStack) {
    if let Some(living) = host.living(player.entity()) {
        let _ = living.set_hand_item(host, hand, Some(stack));
    }
}

/// `TeleporterFrequency.getActiveCoords`: the teleporters on `freq` that ticked within the last
/// second (an unloaded one is left out).
pub(crate) fn active(host: &dyn Host, player: mod_api::PlayerRef, freq: &str) -> Vec<Place> {
    let now = player.level(host).and_then(|l| l.game_time(host)).unwrap_or(0);
    FREQUENCIES.lock().unwrap().get(freq).map_or_else(Vec::new, |list| list.iter().filter(|(_, t)| now - **t <= 20).map(|(p, _)| p.clone()).collect())
}

/// Where a portable teleporter would send its player, and for how much energy.
pub(crate) struct Target {
    from: Place,
    at: [f64; 3],
    dest: Place,
    pub cost: i64,
}

/// The nearest teleporter on `freq` for `player` (`getClosestCoords`, `calculateEnergyCost`;
/// free outside survival and adventure).
pub(crate) fn portable_target(host: &dyn Host, player: mod_api::PlayerRef, freq: &str) -> Option<Target> {
    let dim = player.dimension(host)?.to_string();
    let at = player.entity().position(host)?;
    let from: Place = (dim, at.map(|v| v.floor() as i32));
    let dest = closest(&from, active(host, player, freq).iter())?;
    let scales = if dest.0 == from.0 {
        None
    } else {
        let scale = |l: LevelRef| l.dimension_type(host).map_or(1.0, |t| t.coordinate_scale);
        Some((scale(player.level(host)?), scale(host.level(&dest.0)?)))
    };
    let playing = !matches!(player.game_mode(host), Some(mod_api::GameMode::Creative | mod_api::GameMode::Spectator));
    let cost = if playing { cost_with(PORTABLE_COSTS, at, dest.1, scales, 0) } else { 0 };
    Some(Target { from, at, dest, cost })
}

/// `PacketPortableTeleporterTeleport.handle`: sends `player` to the nearest teleporter on
/// `freq`, paid from `stack` (in `hand`).
pub(crate) fn portable_jump(host: &mut dyn ServerHost, player: mod_api::PlayerRef, hand: mod_api::Hand, stack: &ItemStack, freq: &str) -> Option<()> {
    let Target { from, at, dest, cost } = portable_target(&*host, player, freq)?;
    let entity = player.entity();
    let level = player.level(&*host)?;
    let dest_level = host.level(&dest.0)?;
    if dest_level.block_state(&*host, dest.1)?.block().id(&*host) != ID {
        return None;
    }
    let stored = crate::energy_items::stored(stack).unwrap_or(0);
    if stored < cost {
        return None;
    }
    let dest_frame = frame_in(&*host, dest_level, dest.1);
    let to = add(dest.1, target_offset(dest_frame), 1);
    let target = [f64::from(to[0]) + 0.5, f64::from(to[1]), f64::from(to[2]) + 0.5];
    let rotation = arrival_yaw(dest_frame).map(|yaw| [yaw, entity.rotation(&*host).map_or(0.0, |r| r[1])]);
    if entity.is_passenger(&*host).unwrap_or(false) {
        let _ = entity.stop_riding(host);
    }
    let moved = if dest.0 == from.0 { entity.teleport_to(host, target, rotation) } else { entity.teleport_to_level(host, &dest.0, target, rotation) };
    if !moved {
        return None;
    }
    // `PacketPortalFX(player.blockPosition())`: where the player left.
    crate::portal_fx::send(host, level, from.1, [0, 1, 0]);
    {
        let mut arrivals = ARRIVALS.lock().unwrap();
        let theirs = arrivals.entry(dest.clone()).or_default();
        theirs.entities.insert(entity.id());
        theirs.delay = DELAY;
    }
    if cost > 0 {
        set_held(host, player, hand, crate::energy_items::with_stored(stack, stored - cost));
    }
    if dest.0 != from.0 || (0..3).map(|i| (at[i] - target[i]).powi(2)).sum::<f64>() >= 25.0 {
        let _ = level.play_sound(host, "minecraft:entity.player.teleport", at, mod_api::SoundSource::Players, 1.0, 1.0);
    }
    let _ = dest_level.play_sound(host, "minecraft:entity.player.teleport", target, mod_api::SoundSource::Players, 1.0, 1.0);
    // `sendTeleportParticles`: where the player arrived.
    crate::portal_fx::send(host, dest_level, to, particle_side(dest_frame));
    Some(())
}

#[mod_api::horizon_part]
impl mod_api::ItemPart for Portable {
    /// Used on a teleporter (sneaking, as its screen opens otherwise): takes its frequency, when
    /// the player may use it. The only way to one named by the item in the teleporter's slot.
    fn use_on(&self, host: mod_api::HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<mod_api::InteractionResult> {
        let mod_api::HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        if level.block_state(&*host, event.pos)?.block().id(&*host) != ID {
            return None;
        }
        let entity = host.block_entity(level, event.pos)?;
        let nbt = entity.data(&*host).unwrap_or_default();
        let item = entity.item_slot(&*host, slot::FREQUENCY as u32).ok().flatten();
        let freq = linked(&*host, &nbt, item.as_ref())?;
        if !crate::portable_teleporter::may_use(&freq, event.player) {
            return None;
        }
        let shown = match crate::frequencies::of(&nbt) {
            Some(k) => k.name,
            None => freq.split('|').next().unwrap_or_default().to_owned(),
        };
        let mut stack = event.stack.clone();
        stack.set(&Link, freq).ok()?;
        set_held(host, player, event.hand, stack);
        let _ = player.tell(host, mod_api::Text::translate("frequency.mekanism.format", vec![mod_api::Text::literal(shown)]));
        Some(mod_api::InteractionResult::Success)
    }

    /// Used in the air: opens its screen (`getContainerType()::tryOpenGui`).
    fn use_item(&self, host: mod_api::HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<mod_api::InteractionResult> {
        let mod_api::HostSide::Server(host) = host else { return Some(mod_api::InteractionResult::Consume) };
        let player = host.player(event.player)?;
<<<<<<< ours
        let freq = event.stack.get(&Link)?;
        let entity = player.entity();
        let dim = host.dimension().to_owned();
        let at = entity.position(&*host)?;
        let here: Place = (dim.clone(), at.map(|v| v.floor() as i32));
        let dest = {
            let all = FREQUENCIES.lock().unwrap();
            closest(&here, all.get(&freq)?.keys())?
        };
        let level = player.level(&*host)?;
        let dest_level = host.level(&dest.0)?;
        let scales = (dest.0 != dim).then(|| {
            let scale = |l: LevelRef| l.dimension_type(&*host).map_or(1.0, |t| t.coordinate_scale);
            (scale(level), scale(dest_level))
        });
        let playing = !matches!(player.game_mode(&*host), Some(mod_api::GameMode::Creative | mod_api::GameMode::Spectator));
        let cost = if playing { cost_with(portable_costs(), at, dest.1, scales, 0) } else { 0 };
        let held = crate::energy_items::stored(event.stack).unwrap_or(0);
        if held < cost {
            return Some(mod_api::InteractionResult::Fail);
        }
        let dest_frame = frame_in(&*host, dest_level, dest.1);
        let to = add(dest.1, target_offset(dest_frame), 1);
        let target = [f64::from(to[0]) + 0.5, f64::from(to[1]), f64::from(to[2]) + 0.5];
        let rotation = arrival_yaw(dest_frame).map(|yaw| [yaw, entity.rotation(&*host).map_or(0.0, |r| r[1])]);
        if entity.is_passenger(&*host).unwrap_or(false) {
            let _ = entity.stop_riding(host);
        }
        let left = at.map(|v| v.floor() as i32);
        let moved = if dest.0 == dim { entity.teleport_to(host, target, rotation) } else { entity.teleport_to_level(host, &dest.0, target, rotation) };
        if !moved {
            return Some(mod_api::InteractionResult::Fail);
        }
        // `PacketPortalFX(player.blockPosition())`: where the player left.
        crate::portal_fx::send(host, level, left, [0, 1, 0]);
        {
            let mut arrivals = ARRIVALS.lock().unwrap();
            let theirs = arrivals.entry(dest.clone()).or_default();
            theirs.entities.insert(entity.id());
            theirs.delay = DELAY;
        }
        if cost > 0 {
            set_held(host, player, event.hand, crate::energy_items::with_stored(event.stack, held - cost));
        }
        if dest.0 != dim || (0..3).map(|i| (at[i] - target[i]).powi(2)).sum::<f64>() >= 25.0 {
            let _ = level.play_sound(host, "minecraft:entity.player.teleport", at, mod_api::SoundSource::Players, 1.0, 1.0);
        }
        let _ = dest_level.play_sound(host, "minecraft:entity.player.teleport", target, mod_api::SoundSource::Players, 1.0, 1.0);
        Some(mod_api::InteractionResult::Success)
||||||| base
        let freq = event.stack.get(&Link)?;
        let entity = player.entity();
        let dim = host.dimension().to_owned();
        let at = entity.position(&*host)?;
        let here: Place = (dim.clone(), at.map(|v| v.floor() as i32));
        let dest = {
            let all = FREQUENCIES.lock().unwrap();
            closest(&here, all.get(&freq)?.keys())?
        };
        let level = player.level(&*host)?;
        let dest_level = host.level(&dest.0)?;
        let scales = (dest.0 != dim).then(|| {
            let scale = |l: LevelRef| l.dimension_type(&*host).map_or(1.0, |t| t.coordinate_scale);
            (scale(level), scale(dest_level))
        });
        let playing = !matches!(player.game_mode(&*host), Some(mod_api::GameMode::Creative | mod_api::GameMode::Spectator));
        let cost = if playing { cost_with(PORTABLE_COSTS, at, dest.1, scales, 0) } else { 0 };
        let held = crate::energy_items::stored(event.stack).unwrap_or(0);
        if held < cost {
            return Some(mod_api::InteractionResult::Fail);
        }
        let dest_frame = frame_in(&*host, dest_level, dest.1);
        let to = add(dest.1, target_offset(dest_frame), 1);
        let target = [f64::from(to[0]) + 0.5, f64::from(to[1]), f64::from(to[2]) + 0.5];
        let rotation = arrival_yaw(dest_frame).map(|yaw| [yaw, entity.rotation(&*host).map_or(0.0, |r| r[1])]);
        if entity.is_passenger(&*host).unwrap_or(false) {
            let _ = entity.stop_riding(host);
        }
        let left = at.map(|v| v.floor() as i32);
        let moved = if dest.0 == dim { entity.teleport_to(host, target, rotation) } else { entity.teleport_to_level(host, &dest.0, target, rotation) };
        if !moved {
            return Some(mod_api::InteractionResult::Fail);
        }
        // `PacketPortalFX(player.blockPosition())`: where the player left.
        crate::portal_fx::send(host, level, left, [0, 1, 0]);
        {
            let mut arrivals = ARRIVALS.lock().unwrap();
            let theirs = arrivals.entry(dest.clone()).or_default();
            theirs.entities.insert(entity.id());
            theirs.delay = DELAY;
        }
        if cost > 0 {
            set_held(host, player, event.hand, crate::energy_items::with_stored(event.stack, held - cost));
        }
        if dest.0 != dim || (0..3).map(|i| (at[i] - target[i]).powi(2)).sum::<f64>() >= 25.0 {
            let _ = level.play_sound(host, "minecraft:entity.player.teleport", at, mod_api::SoundSource::Players, 1.0, 1.0);
        }
        let _ = dest_level.play_sound(host, "minecraft:entity.player.teleport", target, mod_api::SoundSource::Players, 1.0, 1.0);
        Some(mod_api::InteractionResult::Success)
=======
        crate::portable_teleporter::open(host, player, event.hand)?;
        Some(mod_api::InteractionResult::SuccessServer)
>>>>>>> theirs
    }
}

/// The upgrade slot sits off the screen (it is in the upgrade window).
const SCREEN_SLOTS: [Option<[f32; 2]>; 4] = [Some([8.0, 116.0]), Some([8.0, 86.0]), Some([-10_000.0, -10_000.0]), Some([-10_000.0, -10_000.0])];

/// Only an anchor upgrade goes in the upgrade slot.
struct TeleporterSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for TeleporterSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, "teleporter", slot::UPGRADES, event);
    }
}

/// A frequency typed into a teleporter's screen: made if new, and the teleporter's.
pub fn set_frequency(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    crate::frequencies::set_typed(host, KIND, &[ID], player, pos, text);
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    r.block_container(
        &block,
        ModContainer {
            slots: slot::COUNT,
            faces: std::array::from_fn(|_| vec![slot::ENERGY]),
            inputs: vec![slot::ENERGY],
            outputs: vec![],
            menu: Some(ID.to_owned()),
            ..Default::default()
        },
    );
    let cap = crate::energy::clamp_i32(capacity());
    r.block_energy(&block, ModEnergyBuffer { capacity: cap, max_insert: cap, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() });
    let be = r.block_entity_type(&crate::mek_id(ID)).blocks(&[ID]).build();
    r.block_entity_part(&be, Teleporter).expect("mekanism teleporter type");
    crate::config::ber_range(r, &be);
    crate::own_block_part(r, block, Teleporter);
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
    r.menu_part(ID, TeleporterSlots);
    let portable = r.item_key("mekanism:portable_teleporter");
    r.item_part(portable, Portable);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portal_fills_the_frame_and_colours_cycle() {
        // Frame above (upright, not turned): x 0..1, y 1..3, thin on z.
        assert_eq!(portal_bounds([0, 1, 0], false), ([0.0, 1.0, 0.46], [1.0, 3.0, 0.54]));
        // Turned: thin on x instead.
        assert_eq!(portal_bounds([0, 1, 0], true), ([0.46, 1.0, 0.0], [0.54, 3.0, 1.0]));
        // Frame to the west, lying: x -2..0, y 0..1, thin on z.
        assert_eq!(portal_bounds([-1, 0, 0], false), ([-2.0, 0.0, 0.46], [0.0, 1.0, 0.54]));
        let up = frame_blocks([0, 1, 0], true);
        assert_eq!(frame_of(|o| up.contains(&o)), Some(([0, 1, 0], true)));
        assert_eq!(COLORS[DEFAULT_COLOR].0, "purple");
        assert_eq!(step_color(17, true), 0);
        assert_eq!(step_color(0, false), 17);
    }

    #[test]
    fn a_frame_upright_or_turned_is_found_on_any_side() {
        // An upright frame to the north: the pairs run along y.
        let blocks: BTreeSet<[i32; 3]> = frame_blocks([0, 0, -1], false).into_iter().collect();
        assert_eq!(blocks.len(), 9);
        assert!(blocks.contains(&[0, -1, 0]) && blocks.contains(&[0, 1, -3]) && blocks.contains(&[0, 0, -3]));
        assert_eq!(frame_direction(|p| blocks.contains(&p)), Some([0, 0, -1]));
        // The same frame turned lies flat (pairs along x).
        let turned: BTreeSet<[i32; 3]> = frame_blocks([0, 0, -1], true).into_iter().collect();
        assert!(turned.contains(&[-1, 0, -1]));
        assert_eq!(frame_direction(|p| turned.contains(&p)), Some([0, 0, -1]));
        // The usual build: frame above the teleporter, 3 wide.
        let up: BTreeSet<[i32; 3]> = frame_blocks([0, 1, 0], false).into_iter().collect();
        assert!(up.contains(&[-1, 0, 0]) && up.contains(&[1, 3, 0]) && up.contains(&[0, 3, 0]));
        assert_eq!(frame_direction(|p| up.contains(&p)), Some([0, 1, 0]));
        // A missing block breaks it.
        assert_eq!(frame_direction(|p| up.contains(&p) && p != [1, 2, 0]), None);
    }

    #[test]
    fn energy_cost_is_base_plus_distance_times_riders() {
        assert_eq!(energy_cost([0.0, 64.0, 0.0], [0, 64, 100], None, 0), 300);
        assert_eq!(energy_cost([0.0, 64.0, 0.0], [0, 64, 100], None, 1), 600);
        // To the nether (scale 8) from the overworld at x 800: as if at x 100 there.
        assert_eq!(energy_cost([800.0, 64.0, 0.0], [100, 64, 0], Some((1.0, 8.0)), 0), 1_100);
        // Back: the nether at x 100 is the overworld's 800.
        assert_eq!(energy_cost([100.0, 64.0, 0.0], [800, 64, 0], Some((8.0, 1.0)), 0), 1_100);
    }

    #[test]
    fn the_portable_teleporter_pays_its_own_rates() {
        assert_eq!(cost_with(portable_costs(), [0.0, 64.0, 0.0], [0, 64, 100], None, 0), 200);
        assert_eq!(cost_with(portable_costs(), [800.0, 64.0, 0.0], [100, 64, 0], Some((1.0, 8.0)), 0), 1_100);
    }

    #[test]
    fn the_nearest_teleporter_here_wins_then_another_dimension() {
        let here: Place = ("minecraft:overworld".into(), [0, 64, 0]);
        let far: Place = ("minecraft:overworld".into(), [100, 64, 0]);
        let near: Place = ("minecraft:overworld".into(), [10, 64, 0]);
        let nether: Place = ("minecraft:the_nether".into(), [1, 64, 0]);
        assert_eq!(closest(&here, [here.clone(), far.clone(), near.clone(), nether.clone()].iter()), Some(near));
        assert_eq!(closest(&here, [here.clone(), nether.clone()].iter()), Some(nether));
        assert_eq!(closest(&here, [here.clone()].iter()), None);
    }

    #[test]
    fn arrivals_land_in_the_frame_facing_out() {
        assert_eq!(target_offset(None), [0, 1, 0]);
        assert_eq!(target_offset(Some([0, 1, 0])), [0, 1, 0]);
        assert_eq!(target_offset(Some([0, -1, 0])), [0, -2, 0]);
        assert_eq!(target_offset(Some([1, 0, 0])), [1, 0, 0]);
        assert_eq!(arrival_yaw(Some([0, 0, -1])), Some(180.0));
        assert_eq!(arrival_yaw(Some([0, 1, 0])), None);
    }
}
