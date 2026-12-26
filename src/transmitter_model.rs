//! Transmitter models: Mekanism's own OBJ arms, chosen per side from the block entity
//! (`TransmitterBlockStateModel`, `Transmitter.getVisualConnectionStatus`).
//!
//! The converter writes one model per OBJ group (`<side><STATUS>`, the others hidden) under
//! `block/transmitter_gen/<name>/`, plus the transporters' glass. The blockstate draws the core's
//! cap on each side that isn't joined. The joined sides depend on the configurator's mode, which
//! lives in the block entity, so this renderer draws them: the plain arm (`NORMAL`), the push or
//! pull arm toward a block that isn't a transmitter, or the cap for a side set to none. Painted
//! transporters get Mekanism's glass over every side, tinted with the paint.

use crate::entity_data::EntityData;
use crate::transporters::{connections, Connection, COLORS, SIDE_NAMES};
use mod_api::{BlockEntitySubmitEvent, ClientHost, Compound, Direction, Identifier, ModelRef, TerrainModelOptions};
use std::collections::HashMap;
use std::sync::Mutex;

/// Mekanism's `VisualConnectionStatus` without the contiguous variants, as its OBJ names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    None,
    Normal,
    Push,
    Pull,
}

impl Status {
    pub const ALL: [Status; 4] = [Status::None, Status::Normal, Status::Push, Status::Pull];

    fn name(self) -> &'static str {
        match self {
            Status::None => "none",
            Status::Normal => "normal",
            Status::Push => "push",
            Status::Pull => "pull",
        }
    }
}

/// What a side shows (`getVisualConnectionStatus`): the cap when it isn't joined or is set to
/// none, the plain arm toward another transmitter, else its mode's arm.
pub fn status(joined: bool, mode: Connection, toward_transmitter: bool) -> Status {
    match (joined, mode) {
        (false, _) | (true, Connection::None) => Status::None,
        _ if toward_transmitter => Status::Normal,
        (true, Connection::Push) => Status::Push,
        (true, Connection::Pull) => Status::Pull,
        (true, Connection::Normal) => Status::Normal,
    }
}

/// Every transmitter block (`mekanism:` ids) and whether it has Mekanism's glass.
pub fn transmitters() -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for tier in ["basic", "advanced", "elite", "ultimate"] {
        for kind in ["universal_cable", "mechanical_pipe", "pressurized_tube", "thermodynamic_conductor"] {
            out.push((format!("mekanism:{tier}_{kind}"), false));
        }
        out.push((format!("mekanism:{tier}_logistical_transporter"), true));
    }
    out.push(("mekanism:restrictive_transporter".into(), false));
    out.push(("mekanism:diversion_transporter".into(), false));
    out
}

/// The model id of `block`'s `side` in `status` (`glass` for the glass part).
pub fn model_id(block: &str, side: usize, status: Status, glass: bool) -> String {
    let (ns, name) = block.split_once(':').unwrap_or(("mekanism", block));
    let prefix = if glass { "glass_" } else { "" };
    format!("{ns}:block/transmitter_gen/{name}/{prefix}{}_{}", SIDE_NAMES[side], status.name())
}

/// Whether `block` shows contiguous caps (every transmitter but the diversion transporter,
/// whose blockstate sets `hideContiguousJoin` to false).
pub fn has_contiguous(block: &str) -> bool {
    block != "mekanism:diversion_transporter"
}

/// The contiguous cap model of `block`'s `side`.
pub fn contig_id(block: &str, side: usize, glass: bool) -> String {
    let (ns, name) = block.split_once(':').unwrap_or(("mekanism", block));
    let prefix = if glass { "glass_" } else { "" };
    format!("{ns}:block/transmitter_gen/{name}/{prefix}{}_contig", SIDE_NAMES[side])
}

/// Whether an unjoined `side`'s cap is contiguous (`TransmitterModelData.getVisualStatus`):
/// `Some(false)` for `NONE_CONTIGUOUS` (both of the first perpendicular pair joined, neither of
/// the second), `Some(true)` for `NONE_CONTIGUOUS_ROTATED` (the reverse), else `None`. Sides in
/// `Direction::ALL` order: down, up, north, south, west, east.
pub fn contiguous(side: usize, joined: [bool; 6]) -> Option<bool> {
    let ((a, b), (c, d)) = match side {
        0 | 1 => ((2, 3), (5, 4)),
        2 | 3 => ((1, 0), (5, 4)),
        _ => ((1, 0), (2, 3)),
    };
    let (first, second) = ((joined[a], joined[b]), (joined[c], joined[d]));
    match (first, second) {
        ((true, true), (false, false)) => Some(false),
        ((false, false), (true, true)) => Some(true),
        _ => None,
    }
}

fn all_model_ids() -> Vec<String> {
    let mut out = Vec::new();
    for side in 0..6 {
        for status in Status::ALL {
            out.push(contents_id(side, status));
            out.push(heat_contents_id(side, status));
            for sprite in CONTENTS_SPRITES {
                out.extend(look_contents_id(sprite, side, status));
            }
        }
    }
    for (block, glass) in transmitters() {
        for side in 0..6 {
            for status in Status::ALL {
                out.push(model_id(&block, side, status, false));
                if glass {
                    out.push(model_id(&block, side, status, true));
                }
            }
            if has_contiguous(&block) {
                out.push(contig_id(&block, side, false));
                if glass {
                    out.push(contig_id(&block, side, true));
                }
            }
        }
    }
    out
}

static MODELS: Mutex<Option<HashMap<String, ModelRef>>> = Mutex::new(None);

/// `standalone_models`: every part model, baked once per resource load.
pub fn standalone_models(event: &mut mod_api::StandaloneModelsEvent<'_>) {
    event.models.extend(all_model_ids());
}

/// `model_baking_completed`: the new handles (a reload invalidates the old ones).
pub fn resolve(host: &dyn ClientHost) {
    let assets = host.render_assets();
    let mut map = HashMap::new();
    for id in all_model_ids() {
        if let Ok(parsed) = Identifier::parse(&id)
            && let Ok(model) = assets.model(&parsed)
        {
            map.insert(id, model);
        }
    }
    *MODELS.lock().unwrap_or_else(|e| e.into_inner()) = Some(map);
}

/// What clients need of a transmitter's block entity: its side modes.
pub fn update_tag(nbt: &Compound) -> Compound {
    let mut tag = Compound::new();
    if let Some(c) = nbt.get(&"connections".into()) {
        tag.insert("connections".into(), c.clone());
    }
    tag
}

fn is_transmitter(id: &str) -> bool {
    transmitters().iter().any(|(b, _)| b == id)
}

/// What side `i` shows now, and whether that holds until this block or its block entity changes
/// (what `keep` needs: it doesn't watch neighbours).
///
/// Another transmitter whose side toward this one is set to none (or that a diversion transporter
/// holds shut) joins from neither end (`Transmitter.canConnectMutual`).
fn side_look(host: &dyn ClientHost, pos: [i32; 3], i: usize, joined: bool, mode: Connection) -> (Status, bool) {
    let at = crate::transporters::offset(pos, Direction::ALL[i]);
    let level = host.client_session().client_level().filter(|_| joined);
    let toward = level.and_then(|l| l.block(host, at)).is_some_and(|b| is_transmitter(&b.id(host)));
    let shut = toward
        && level.and_then(|l| host.block_entity(l, at)).and_then(|e| e.data(host)).is_some_and(|nbt| connections(&nbt)[i ^ 1] == Connection::None);
    look(joined, mode, toward, shut)
}

/// [`side_look`] from what it read: `toward` a transmitter, whose own side is `shut`.
pub fn look(joined: bool, mode: Connection, toward: bool, shut: bool) -> (Status, bool) {
    if shut {
        return (Status::None, false);
    }
    (status(joined, mode, toward), status(joined, mode, true) == status(joined, mode, false))
}

/// Counts the changes of the sides of the transmitters around one.
const NEAR: &str = "near";

/// Has the transmitter on `side` of `pos` drawn again: its arm follows this one's side too, and
/// a kept drawing only goes when its own block entity changes.
pub fn touch_neighbour(host: &mut dyn mod_api::ServerHost, level: mod_api::LevelRef, pos: [i32; 3], side: Direction) {
    let at = crate::transporters::offset(pos, side);
    if !level.block(&*host, at).is_some_and(|b| is_transmitter(&b.id(&*host))) {
        return;
    }
    let Some(entity) = host.block_entity(level, at) else { return };
    let count = match entity.data(&*host).and_then(|d| d.get(&NEAR.into()).cloned()) {
        Some(mod_api::Tag::Int(n)) => n,
        _ => 0,
    };
    let mut patch = Compound::new();
    patch.insert(NEAR.into(), mod_api::Tag::Int(count.wrapping_add(1)));
    let _ = entity.merge(host, patch);
    level.send_block_updated(host, at);
}

/// `RenderTransmitterBase.shouldRenderTransmitter`: with the `opaqueTransmitters` client option
/// what a transmitter holds isn't drawn.
pub fn contents_drawn() -> bool {
    !crate::config::client::OPAQUE_TRANSMITTERS.get()
}

/// Draws the joined sides' arms (and, painted `color`, the glass) of the transmitter in `event`.
/// Returns whether all of it was drawn, so the caller may `keep` it.
pub fn submit(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>, color: Option<u8>) -> bool {
    let guard = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(models) = guard.as_ref() else { return false };
    let states = mod_api::HostBlockStates::block_states(host);
    let modes = connections(&event.entity.nbt);
    let glass = color.filter(|_| transmitters().iter().any(|(b, g)| *g && b == event.block));
    let mut complete = true;
    let all_joined: [bool; 6] = std::array::from_fn(|i| event.state.property(&states, SIDE_NAMES[i]).ok().flatten() == Some("true"));
    for (i, side) in Direction::ALL.into_iter().enumerate() {
        let joined = all_joined[i];
        // An unjoined side in a straight run: the contiguous cap, turned 270° about the side for
        // the rotated one (`makeIconStatusTransform`); the blockstate leaves its plain cap out.
        if !joined
            && has_contiguous(event.block)
            && let Some(rotated) = contiguous(i, all_joined)
        {
            let n = side.normal();
            let axis = [-n[0] as f32, -n[1] as f32, -n[2] as f32];
            event.draw.push();
            if rotated {
                event.draw.rotate_about(axis, 270.0, [0.5; 3]);
            }
            match models.get(&contig_id(event.block, i, false)) {
                Some(model) => complete &= event.draw.terrain_model(*model, TerrainModelOptions::default()).is_ok(),
                None => complete = false,
            }
            if let Some(c) = glass {
                let argb = 0xFE00_0000 | COLORS[usize::from(c)].1;
                match models.get(&contig_id(event.block, i, true)) {
                    Some(model) => complete &= event.draw.terrain_model_colored(*model, TerrainModelOptions::default(), argb).is_ok(),
                    None => complete = false,
                }
            }
            event.draw.pop();
            continue;
        }
        let (shown, settled) = side_look(host, event.pos, i, joined, modes[i]);
        complete &= settled;
        if joined {
            match models.get(&model_id(event.block, i, shown, false)) {
                Some(model) => complete &= event.draw.terrain_model(*model, TerrainModelOptions::default()).is_ok(),
                None => complete = false,
            }
        }
        if let Some(c) = glass {
            let argb = 0xFE00_0000 | COLORS[usize::from(c)].1;
            match models.get(&model_id(event.block, i, shown, true)) {
                Some(model) => complete &= event.draw.terrain_model_colored(*model, TerrainModelOptions::default(), argb).is_ok(),
                None => complete = false,
            }
        }
    }
    complete
}

/// Fill stages of a pipe's contents (`RenderMechanicalPipe.STAGES`).
pub const STAGES: u32 = 100;
const OFFSET: f32 = 0.02;
const HEIGHT: f32 = 0.45;

/// The stage a pipe holding `amount` of `capacity` shows (`ModelRenderer.getStage`, at least 3),
/// 0 when empty; a tube always shows full (`RenderPressurizedTube` draws the whole contents
/// model).
pub fn stage(amount: u64, capacity: u64, chemical: bool) -> u32 {
    if amount == 0 || capacity == 0 {
        return 0;
    }
    if chemical {
        return STAGES - 1;
    }
    let scale = amount.min(capacity) as f64 / capacity as f64;
    ((scale * f64::from(STAGES - 1)) as u32).clamp(3, STAGES - 1)
}

/// The boxes of a pipe's contents (`RenderMechanicalPipe.submit`), in block space, for the
/// joined sides (in `Direction::ALL` order: down, up, north, south, west, east) at `stage`:
/// the core, wide when any horizontal side or fewer than two vertical sides are joined, and an
/// arm to each side joined plainly (`modelled` ones, pushing or pulling, have a contents model).
pub fn contents_boxes(joined: [bool; 6], modelled: [bool; 6], stage: u32) -> Vec<[f32; 6]> {
    let r = stage as f32 / STAGES as f32 * HEIGHT;
    let (lo, hi) = (0.25 + OFFSET, 0.75 - OFFSET);
    let top = lo + r;
    let horizontal = joined[2..].iter().any(|&j| j);
    let vertical = joined[..2].iter().filter(|&&j| j).count();
    let (min, max) = if horizontal || vertical < 2 { (lo, hi) } else { (0.5 - r / 2.0, 0.5 + r / 2.0) };
    let mut out = vec![[min, lo, min, max, top, max]];
    let (c0, c1) = (0.5 - r / 2.0, 0.5 + r / 2.0);
    for (i, j) in joined.into_iter().enumerate() {
        if !j || modelled[i] {
            continue;
        }
        out.push(match i {
            0 => [c0, 0.0, c0, c1, lo, c1],
            1 => [c0, top, c0, c1, 1.0, c1],
            2 => [lo, lo, 0.0, hi, top, lo],
            3 => [lo, lo, hi, hi, top, 1.0],
            4 => [0.0, lo, lo, lo, top, hi],
            _ => [hi, lo, lo, 1.0, top, hi],
        });
    }
    out
}

/// What clients need of a pipe's or tube's contents: what it holds and its stage, changing
/// only when the stage does.
pub fn contents_tag(tag: &mut Compound, id: Option<&str>, amount: u64, capacity: u64, chemical: bool) {
    let stage = stage(amount, capacity, chemical);
    if let (Some(id), true) = (id, stage > 0) {
        tag.insert("contents".into(), mod_api::Tag::String(id.into()));
        tag.insert("stage".into(), mod_api::Tag::Int(stage as i32));
        if chemical {
            // `RenderPressurizedTube`: the chemical's tint, as opaque as the tube is full (at least 0.2).
            let scale = (amount.min(capacity) as f32 / capacity.max(1) as f32).max(0.2);
            let scale = (scale * ALPHA_STEPS).ceil() / ALPHA_STEPS;
            let argb = ((scale * 255.0) as u32) << 24 | (crate::chemical::tint(id) & 0x00FF_FFFF);
            tag.insert("argb".into(), mod_api::Tag::Int(argb as i32));
        }
    }
}

/// Draws the contents [`contents_tag`] describes: a tube's as the contents model in its
/// chemical's texture (`RenderPressurizedTube`), a pipe's as boxes and, on pushing and pulling
/// sides, the contents model in its fluid's (`RenderMechanicalPipe`). Returns whether all of it
/// was drawn.
fn submit_contents(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) -> bool {
    if !contents_drawn() {
        return true;
    }
    let nbt = &event.entity.nbt;
    let (Some(mod_api::Tag::String(id)), Some(mod_api::Tag::Int(stage))) = (nbt.get(&"contents".into()), nbt.get(&"stage".into())) else { return true };
    let (id, stage) = (id.to_string_lossy(), (*stage).max(0) as u32);
    let argb = match nbt.get(&"argb".into()) {
        Some(mod_api::Tag::Int(v)) => Some(*v as u32),
        _ => None,
    };
    if let Some(argb) = argb {
        let sprite = crate::chemical::icon(&id);
        return submit_contents_model(host, event, argb, 0, |side, status| look_contents_id(sprite, side, status));
    }
    let Some(key) = host.fluid_key(&id) else { return true };
    let look = host.fluid_look(&mod_api::FluidStack::new(key, 1));
    let states = mod_api::HostBlockStates::block_states(host);
    let joined: [bool; 6] = std::array::from_fn(|i| event.state.property(&states, SIDE_NAMES[i]).ok().flatten() == Some("true"));
    let modes = connections(nbt);
    // Another mod's fluid has no contents model in its own texture: its sides stay boxes.
    let has_model = look.as_ref().is_some_and(|l| look_contents_id(&l.sprite, 0, Status::Push).is_some());
    let moves = |status: Status| matches!(status, Status::Push | Status::Pull);
    let modelled: [bool; 6] = std::array::from_fn(|i| has_model && joined[i] && moves(side_look(host, event.pos, i, true, modes[i]).0));
    let options = mod_api::FluidBoxOptions::new(true, 0.0);
    for b in contents_boxes(joined, modelled, stage) {
        let _ = event.draw.fluid_box(&mod_api::FluidStack::new(key, 1), b, options);
    }
    let Some(look) = look.filter(|_| modelled.contains(&true)) else { return true };
    submit_contents_model(host, event, look.tint, look.light, |side, status| look_contents_id(&look.sprite, side, status).filter(|_| moves(status)))
}

/// Tells clients a transmitter's look changed when what they draw of it does (`before` and
/// `after` are its update tags): the stage of a pipe's fill moves in whole hundredths, as
/// Mekanism's networks only send a scale that moved by a visible step.
pub fn sync_if_changed(host: &mut dyn mod_api::ServerHost, pos: [i32; 3], before: &Compound, after: &Compound) {
    if before != after {
        host.block_entity_sync(pos);
    }
}

/// A tube's chemical opacity steps (`RenderPressurizedTube`'s alpha, in twentieths so clients
/// hear of it only when it visibly changes).
const ALPHA_STEPS: f32 = 20.0;

/// Steps of a cable's glow (`EnergyNetwork.computeContentScale` moves by 0.02 a tick).
pub const GLOW_STEPS: i64 = 50;
/// Opacity levels clients get of a cable's glow.
const GLOW_LEVELS: i64 = 10;

/// A cable's glow after a tick (`EnergyNetwork.computeContentScale`): at least its fill, rising
/// a step while energy passes through it, else falling a step toward its fill.
pub fn cable_glow(prev: i64, stored: i64, capacity: i64, moved: bool) -> i64 {
    let fill = if capacity <= 0 || stored <= 0 { 0 } else { (stored.min(capacity).saturating_mul(GLOW_STEPS) + capacity - 1) / capacity };
    let glow = prev.clamp(0, GLOW_STEPS).max(fill);
    if moved { (glow + 1).min(GLOW_STEPS) } else { (glow - 1).max(fill) }
}

/// The level clients draw a cable's `glow` at, 0 for none.
pub fn glow_level(glow: i64) -> i64 {
    (glow.clamp(0, GLOW_STEPS) * GLOW_LEVELS + GLOW_STEPS - 1) / GLOW_STEPS
}

/// What clients need of a cable: its side modes and how bright its energy shows.
pub fn cable_update_tag(nbt: &Compound) -> Compound {
    let mut tag = update_tag(nbt);
    let glow = match nbt.get(&"glow".into()) {
        Some(mod_api::Tag::Long(v)) => *v,
        _ => 0,
    };
    let level = glow_level(glow);
    if level > 0 {
        tag.insert("energy".into(), mod_api::Tag::Int(level as i32));
    }
    tag
}

/// The contents model of `side` in `status` (`TransmitterContentsManager`'s OBJ group
/// `<side><TYPE>`, split by the converter).
pub fn contents_id(side: usize, status: Status) -> String {
    format!("mekanism:block/transmitter_gen/contents/{}_{}", SIDE_NAMES[side], status.name())
}

/// The textures the converter made contents models in: the fluids' still sprites, and every
/// chemical's.
const CONTENTS_SPRITES: [&str; 10] = {
    let mut out = ["block/water_still"; 10];
    out[1] = "block/lava_still";
    let mut i = 0;
    while i < crate::chemical::ICONS.len() {
        out[i + 2] = crate::chemical::ICONS[i];
        i += 1;
    }
    out
};

/// The contents model of `side` in `status` drawn in `sprite`, if the converter made one.
pub fn look_contents_id(sprite: &str, side: usize, status: Status) -> Option<String> {
    let sprite = CONTENTS_SPRITES.iter().find(|s| **s == sprite)?;
    let folder = sprite.trim_start_matches("mekanism:").replace('/', "_");
    Some(format!("mekanism:block/transmitter_gen/contents_look/{folder}/{}_{}", SIDE_NAMES[side], status.name()))
}

/// The heat contents model of `side` in `status` (the contents in `mek_liquid/heat`).
pub fn heat_contents_id(side: usize, status: Status) -> String {
    format!("mekanism:block/transmitter_gen/contents_heat/{}_{}", SIDE_NAMES[side], status.name())
}

/// `HeatUtils.getColorFromTemp` for a conductor (`ConductorTier` base colour 0.2 grey): the
/// black-body colour of `temperature` + 300 K, as opaque as `temperature` / 1,000 K, over it.
pub fn heat_argb(temperature: f64) -> u32 {
    let t = ((temperature + 300.0) / 100.0).clamp(10.0, 400.0);
    let red = if t <= 66.0 { 1.0 } else { 329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2) / 255.0 };
    let green = if t <= 66.0 { 99.470_802_586_1 * t.ln() - 161.119_568_166_1 } else { 288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2) } / 255.0;
    let blue = if t >= 66.0 {
        1.0
    } else if t <= 19.0 {
        0.0
    } else {
        (138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7) / 255.0
    };
    let a = (temperature / 1_000.0).clamp(0.0, 1.0);
    // `blendOnto` the opaque base, rounded to channels (`Color.argb`).
    let mix = |c: f64| ((c.clamp(0.0, 1.0) * a + 0.2 * (1.0 - a)) * 255.0).round() as u32;
    0xFF00_0000 | mix(red) << 16 | mix(green) << 8 | mix(blue)
}

/// A cable's energy colour at glow `level` (`ARGB.white(network.currentScale)`): white, as
/// opaque as it is full.
pub fn energy_argb(level: i64) -> u32 {
    let alpha = (level.clamp(0, GLOW_LEVELS) * 255 / GLOW_LEVELS) as u32;
    alpha << 24 | 0xFF_FFFF
}

/// Light coordinates of full block and sky light (`LightCoordsUtil.FULL_BRIGHT`).
const FULL_BRIGHT: u32 = 0xF0F0;

/// Draws a cable's energy (`RenderUniversalCable`, `RenderTransmitterBase.submit`): the contents
/// model with each side's connection type, in the energy texture, full bright, white with the
/// fill as its alpha (see-through as it empties). Returns whether all of it was drawn.
fn submit_energy(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) -> bool {
    let Some(mod_api::Tag::Int(level)) = event.entity.nbt.get(&"energy".into()).cloned() else { return true };
    let level = i64::from(level).clamp(0, GLOW_LEVELS);
    if level == 0 {
        return true;
    }
    submit_contents_model(host, event, energy_argb(level), 15, |side, status| Some(contents_id(side, status)))
}

/// Draws a conductor's heat (`RenderThermodynamicConductor`): the contents model in the heat
/// texture, full bright, coloured by its temperature. Returns whether all of it was drawn.
pub fn submit_heat(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) -> bool {
    let Some(mod_api::Tag::Double(bits)) = event.entity.nbt.get(&"temp".into()).cloned() else { return true };
    submit_contents_model(host, event, heat_argb(f64::from_bits(bits)), 15, |side, status| Some(heat_contents_id(side, status)))
}

/// The light of contents that `glow` (`LightCoordsUtil.lightCoordsWithEmission`): full bright at
/// 15, else the block's with at least that much block light (sky light in bits 0..8, block light
/// in 8..16).
pub fn contents_light(light: u32, glow: u8) -> u32 {
    if glow >= 15 { FULL_BRIGHT } else { (light & 0xFF) | (light & 0xFF00).max(u32::from(glow) << 12) }
}

/// Draws the contents model with each side's connection type, tinted `argb` and glowing `glow`.
/// A side without an `id` draws nothing.
fn submit_contents_model(
    host: &dyn ClientHost,
    event: &mut BlockEntitySubmitEvent<'_>,
    argb: u32,
    glow: u8,
    id: impl Fn(usize, Status) -> Option<String>,
) -> bool {
    let guard = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(models) = guard.as_ref() else { return false };
    let states = mod_api::HostBlockStates::block_states(host);
    let modes = connections(&event.entity.nbt);
    let options = TerrainModelOptions::default().with_shade(mod_api::TerrainShade::Off);
    let mut complete = true;
    if !contents_drawn() {
        return true;
    }
    let light = event.draw.light();
    event.draw.set_light(contents_light(light, glow));
    event.draw.push();
    // The OBJ is centred on the origin.
    event.draw.translate([0.5; 3]);
    for i in 0..6 {
        let joined = event.state.property(&states, SIDE_NAMES[i]).ok().flatten() == Some("true");
        let (shown, settled) = side_look(host, event.pos, i, joined, modes[i]);
        complete &= settled;
        let Some(id) = id(i, shown) else { continue };
        match models.get(&id) {
            Some(model) => complete &= event.draw.terrain_model_colored(*model, options, argb).is_ok(),
            None => complete = false,
        }
    }
    event.draw.pop();
    event.draw.set_light(light);
    complete
}

/// The `block_entity_submit` of a universal cable: its arms and its energy.
pub fn submit_cable(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
    let complete = submit(host, event, None);
    if submit_energy(host, event) && complete {
        event.draw.keep();
    }
}

/// The `block_entity_update_tag` and `block_entity_submit` of a pipe or tube: its arms and
/// what it holds.
pub fn submit_with_contents(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
    let complete = submit(host, event, None);
    if submit_contents(host, event) && complete {
        event.draw.keep();
    }
}

/// The `block_entity_update_tag` and `block_entity_submit` of a transmitter that draws nothing
/// else (cables, pipes, tubes, conductors).
pub fn submit_kept(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
    if submit(host, event, None) {
        event.draw.keep();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arms_follow_the_neighbours_side_and_kind() {
        // A pushing arm shows its end toward a machine, not toward a transmitter: not kept.
        assert_eq!(look(true, Connection::Push, false, false), (Status::Push, false));
        assert_eq!(look(true, Connection::Push, true, false), (Status::Normal, false));
        // A plain arm is the same toward both: kept.
        assert_eq!(look(true, Connection::Normal, true, false), (Status::Normal, true));
        assert_eq!(look(false, Connection::Pull, false, false), (Status::None, true));
        // The transmitter there shut its side: no arm from this end either.
        assert_eq!(look(true, Connection::Normal, true, true), (Status::None, false));
    }

    use mod_api::Tag;

    #[test]
    fn straight_runs_get_contiguous_caps() {
        // A north-south run: the up and down caps are contiguous, the east and west ones rotated.
        let run = [false, false, true, true, false, false];
        assert_eq!(contiguous(1, run), Some(false));
        assert_eq!(contiguous(0, run), Some(false));
        assert_eq!(contiguous(5, run), Some(true));
        // A corner isn't a run.
        assert_eq!(contiguous(1, [false, false, true, false, true, false]), None);
        // A vertical run: every horizontal cap is contiguous.
        let up = [true, true, false, false, false, false];
        assert!((2..6).all(|s| contiguous(s, up) == Some(false)));
        assert!(!has_contiguous("mekanism:diversion_transporter"));
        let root = env!("CARGO_MANIFEST_DIR");
        for (block, glass) in transmitters() {
            for side in 0..6 {
                for g in [false, glass] {
                    let id = contig_id(&block, side, g);
                    let path = format!("{root}/assets/mekanism/models/{}.json", id.split_once(':').unwrap().1);
                    assert_eq!(std::path::Path::new(&path).exists(), has_contiguous(&block), "{path}");
                }
            }
        }
    }

    #[test]
    fn cables_glow_while_energy_passes() {
        // Passing energy brightens a step a tick, an idle empty cable dims back to nothing.
        assert_eq!(cable_glow(0, 0, 1_000, true), 1);
        assert_eq!(cable_glow(GLOW_STEPS, 0, 1_000, true), GLOW_STEPS);
        assert_eq!(cable_glow(3, 0, 1_000, false), 2);
        assert_eq!(cable_glow(0, 500, 1_000, false), 25);
        assert_eq!(glow_level(0), 0);
        assert_eq!(glow_level(1), 1);
        assert_eq!(glow_level(GLOW_STEPS), GLOW_LEVELS);
        let mut nbt = Compound::new();
        assert!(!cable_update_tag(&nbt).contains_key(&"energy".into()));
        nbt.insert("glow".into(), Tag::Long(GLOW_STEPS));
        assert_eq!(cable_update_tag(&nbt).get(&"energy".into()), Some(&Tag::Int(GLOW_LEVELS as i32)));
        assert_eq!(energy_argb(GLOW_LEVELS), 0xFFFF_FFFF);
        assert_eq!(energy_argb(GLOW_LEVELS / 2) >> 24, 127);
        assert_eq!(contents_id(0, Status::Normal), "mekanism:block/transmitter_gen/contents/down_normal");
    }

    #[test]
    fn pipe_contents_follow_mekanisms_boxes() {
        assert_eq!(stage(0, 1_000, false), 0);
        assert_eq!(stage(1, 1_000, false), 3);
        assert_eq!(stage(500, 1_000, false), 49);
        assert_eq!(stage(1_000, 1_000, false), 99);
        assert_eq!(stage(1, 1_000, true), 99);
        // Alone: the wide core only.
        for sprite in CONTENTS_SPRITES {
            let id = look_contents_id(sprite, 1, Status::Pull).unwrap();
            let path = format!("{}/assets/mekanism/models/{}.json", env!("CARGO_MANIFEST_DIR"), id.trim_start_matches("mekanism:"));
            assert!(std::path::Path::new(&path).is_file(), "{path}");
        }
        assert_eq!(look_contents_id("other:goo", 0, Status::Push), None);
        assert_eq!([contents_light(0x30F0, 0), contents_light(0x30F0, 8), contents_light(0, 15)], [0x30F0, 0x80F0, FULL_BRIGHT]);
        // A pushing side is the contents model's.
        assert_eq!(contents_boxes([true; 6], [true, false, false, false, false, false], 50).len(), 6);
        let b = contents_boxes([false; 6], [false; 6], 50);
        assert_eq!(b.len(), 1);
        assert!((b[0][0] - 0.27).abs() < 1e-6 && (b[0][4] - (0.27 + 0.225)).abs() < 1e-6);
        // A vertical run: a narrow core and two arms.
        let b = contents_boxes([true, true, false, false, false, false], [false; 6], 50);
        assert_eq!(b.len(), 3);
        assert!((b[0][0] - (0.5 - 0.1125)).abs() < 1e-6);
        assert_eq!((b[1][1], b[2][4]), (0.0, 1.0));
        // East arm runs to the block's edge.
        let b = contents_boxes([false, false, false, false, false, true], [false; 6], 99);
        assert_eq!(b[1][3], 1.0);
    }

    fn connections_tag(modes: &[Connection; 6]) -> Tag {
        Tag::ByteArray(modes.iter().map(|c| *c as u8).collect())
    }

    #[test]
    fn sides_show_mekanisms_visual_status() {
        // Not joined: the cap, whatever the mode.
        assert_eq!(status(false, Connection::Push, false), Status::None);
        // Joined but set to none: the cap too.
        assert_eq!(status(true, Connection::None, false), Status::None);
        // Toward a machine: the mode's arm.
        assert_eq!(status(true, Connection::Push, false), Status::Push);
        assert_eq!(status(true, Connection::Pull, false), Status::Pull);
        assert_eq!(status(true, Connection::Normal, false), Status::Normal);
        // Toward another transmitter: always the plain arm.
        assert_eq!(status(true, Connection::Pull, true), Status::Normal);
    }

    #[test]
    fn conductors_glow_with_their_heat() {
        // At ambient: 30% of a deep orange over the grey.
        assert_eq!(heat_argb(300.0), 0xFF_70_38_24);
        // Cold: the grey alone; very hot: opaque blue-white.
        assert_eq!(heat_argb(0.0), 0xFF_33_33_33);
        let hot = heat_argb(50_000.0);
        assert_eq!(hot & 0xFF, 0xFF);
        assert!(hot >> 16 & 0xFF > 0x90);
    }

    #[test]
    fn model_ids_follow_the_converter() {
        assert_eq!(model_id("mekanism:basic_universal_cable", 5, Status::Push, false), "mekanism:block/transmitter_gen/basic_universal_cable/east_push");
        assert_eq!(model_id("mekanism:elite_logistical_transporter", 1, Status::None, true), "mekanism:block/transmitter_gen/elite_logistical_transporter/glass_up_none");
        let all = transmitters();
        assert_eq!(all.len(), 22);
        assert_eq!(all.iter().filter(|(_, g)| *g).count(), 4);
        // 22 × 6 × 4 parts plus the glass of 4 × 6 × 4, and the contiguous caps of all but the
        // diversion transporter (21 × 6, glass 4 × 6), and the contents' 6 × 4: energy, heat and
        // ten chemical and fluid textures.
        assert_eq!(all_model_ids().len(), 22 * 24 + 4 * 24 + 21 * 6 + 4 * 6 + 24 * 12);
    }

    #[test]
    fn every_part_model_was_converted() {
        for id in all_model_ids() {
            let (ns, path) = id.split_once(':').unwrap();
            let file = format!("{}/assets/{ns}/models/{path}.json", env!("CARGO_MANIFEST_DIR"));
            assert!(std::path::Path::new(&file).exists(), "{file}");
        }
    }

    #[test]
    fn update_tags_carry_the_modes() {
        let mut nbt = Compound::new();
        nbt.insert("connections".into(), connections_tag(&[Connection::Push, Connection::Pull, Connection::None, Connection::Normal, Connection::Normal, Connection::Normal]));
        nbt.insert("energy".into(), Tag::Int(5));
        let tag = update_tag(&nbt);
        assert_eq!(connections(&tag)[..3], [Connection::Push, Connection::Pull, Connection::None]);
        assert!(!tag.contains_key(&"energy".into()));
    }
}
