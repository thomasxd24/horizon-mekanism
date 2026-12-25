//! Mekanism's bounding blocks (`BlockBounding`, `AttributeHasBounding`): the blocks a tall or wide
//! machine fills besides its own, so its model is solid and nothing is built into it.
//!
//! - A machine is placed only where all its bounding spots can be replaced (`getStateForPlacement`
//!   with `isValidReplaceableBlock`), and fills them with `mekanism:bounding_block` once placed
//!   (`placeBoundingBlocks`).
//! - Removing the machine removes its bounding blocks: each one whose machine is gone turns to air
//!   when a neighbour changes, which runs through all of them (`removeBoundingBlocks`).
//! - Breaking a bounding block breaks the machine, with its drop (`onDestroyedByPlayer`), and using
//!   one opens the machine's screen (`useWithoutItem`).
//!
//! Adapted: Mekanism's bounding block keeps its machine's position in a block entity; here the
//! machine is found by looking for one whose footprint covers the block, so a bounding block
//! needs no data. Its `shape` state is the part of the machine's shape over it (`proxyShape`),
//! cut from the machine's `BlockShapes` by tools/convert.py, and aiming at any of its blocks
//! outlines the whole machine ([`outline`]). What the machine offers through them is in
//! `bounding_ports.rs`. An explosion that breaks one breaks the machine (`onExplosionHit`), at the
//! machine's own resistance and with the explosion's drop rules.

use mod_api::{BlockState, Flow, InteractionResult, LevelHost, LevelTicksHost, LevelWriteHost, OnPlaceEvent, Registrar, ServerHost, StateForPlacementEvent, UpdateShapeEvent, UseWithoutItemEvent};
use crate::mekatool::Edges;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const BOUNDING: &str = "mekanism:bounding_block";

#[path = "generated/bounding_shapes.rs"]
mod shapes;

/// The `shape` state of the bounding block at `offset` from `machine` facing `facing`.
fn shape_of(machine: &str, facing: &str, offset: [i32; 3]) -> &'static str {
    shapes::SHAPES.iter().find(|(m, f, o, _)| *m == machine && *f == facing && *o == offset).map_or("full", |s| s.3)
}

/// `state`, a bounding block's at `pos`, shaped by its machine at `main`.
fn shaped(level: &dyn LevelHost, state: BlockState, main: [i32; 3], pos: [i32; 3]) -> Option<BlockState> {
    let machine = level.block_state(main)?;
    let facing = level.state_property(machine, "facing").unwrap_or("north");
    let shape = shape_of(level.state_block(machine)?, facing, [pos[0] - main[0], pos[1] - main[1], pos[2] - main[2]]);
    level.state_with_property(state, "shape", shape)
}

/// The shapes Mekanism gives `AttributeHasBounding` (`MekanismBlockTypes`, `GeneratorsBlockTypes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Footprint {
    /// `ABOVE_ONLY`: the block above.
    Above,
    /// Digital miner: 3 × 3 around it, two high.
    Miner,
    /// Modification station: above, to its right and above that.
    Station,
    /// Wind generator: the four blocks above.
    Wind,
    /// Advanced solar generator: above, and the 3 × 3 above that.
    Solar,
}

/// The machines with bounding blocks.
pub const MACHINES: [(&str, Footprint); 9] = [
    ("mekanism:digital_miner", Footprint::Miner),
    ("mekanism:modification_station", Footprint::Station),
    ("mekanism:solar_neutron_activator", Footprint::Above),
    ("mekanism:seismic_vibrator", Footprint::Above),
    ("mekanism:security_desk", Footprint::Above),
    ("mekanism:isotopic_centrifuge", Footprint::Above),
    ("mekanism:pigment_mixer", Footprint::Above),
    ("mekanismgenerators:wind_generator", Footprint::Wind),
    ("mekanismgenerators:advanced_solar_generator", Footprint::Solar),
];

pub fn footprint_of(block: &str) -> Option<Footprint> {
    MACHINES.iter().find(|(id, _)| *id == block).map(|(_, f)| *f)
}

/// `MekanismUtils.getRight`: the facing turned counter-clockwise, as an x/z step.
fn right_of(facing: &str) -> [i32; 2] {
    match facing {
        "north" => [-1, 0],
        "south" => [1, 0],
        "east" => [0, -1],
        _ => [0, 1], // west
    }
}

/// The offsets from the machine of its bounding blocks, for a machine facing `facing`.
pub fn offsets(footprint: Footprint, facing: &str) -> Vec<[i32; 3]> {
    match footprint {
        Footprint::Above => vec![[0, 1, 0]],
        Footprint::Miner => {
            let mut out = Vec::with_capacity(17);
            for x in -1..=1 {
                for y in 0..=1 {
                    for z in -1..=1 {
                        if (x, y, z) != (0, 0, 0) {
                            out.push([x, y, z]);
                        }
                    }
                }
            }
            out
        }
        Footprint::Station => {
            let [rx, rz] = right_of(facing);
            vec![[0, 1, 0], [rx, 0, rz], [rx, 1, rz]]
        }
        Footprint::Wind => (1..=4).map(|y| [0, y, 0]).collect(),
        Footprint::Solar => {
            let mut out = vec![[0, 1, 0]];
            for x in -1..=1 {
                for z in -1..=1 {
                    out.push([x, 2, z]);
                }
            }
            out
        }
    }
}

fn add(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// The machine a bounding block at `pos` belongs to: one whose footprint covers it, read through
/// `machine_at` (the footprint and facing of the machine at a position, if one stands there).
pub fn main_of(pos: [i32; 3], machine_at: impl Fn([i32; 3]) -> Option<(Footprint, String)>) -> Option<[i32; 3]> {
    // Every footprint reaches at most one block sideways and four up.
    for dy in 0..=4 {
        for dx in -1..=1 {
            for dz in -1..=1 {
                let at = [pos[0] - dx, pos[1] - dy, pos[2] - dz];
                if let Some((footprint, facing)) = machine_at(at)
                    && offsets(footprint, &facing).contains(&[dx, dy, dz])
                {
                    return Some(at);
                }
            }
        }
    }
    None
}

fn machine_at(level: &dyn LevelHost, pos: [i32; 3]) -> Option<(Footprint, String)> {
    let state = level.block_state(pos)?;
    let footprint = footprint_of(level.state_block(state)?)?;
    Some((footprint, level.state_property(state, "facing").unwrap_or("north").to_owned()))
}

/// The machine of the bounding block at `pos` in a live level.
pub fn main_in(level: &dyn LevelHost, pos: [i32; 3]) -> Option<[i32; 3]> {
    main_of(pos, |at| machine_at(level, at))
}

fn replaceable(level: &dyn LevelHost, pos: [i32; 3]) -> bool {
    let Some(state) = level.block_state(pos) else { return false };
    if let Some(yes) = level.block_states().replaceable(state) {
        return yes;
    }
    matches!(level.state_block(state), Some("minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"))
}

fn bounding_spots(level: &dyn LevelHost, pos: [i32; 3], state: BlockState) -> Option<Vec<[i32; 3]>> {
    let footprint = footprint_of(level.state_block(state)?)?;
    let facing = level.state_property(state, "facing").unwrap_or("north");
    Some(offsets(footprint, facing).into_iter().map(|o| add(pos, o)).collect())
}

/// On the machines: room is needed to place one, and it fills its bounding spots.
struct Machine;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Machine {
    fn state_for_placement(&self, level: &dyn LevelHost, event: &mut StateForPlacementEvent<'_>) -> Option<Option<BlockState>> {
        let p = event.context.pos;
        let spots = bounding_spots(level, [p.x, p.y, p.z], event.state)?;
        if spots.iter().all(|s| replaceable(level, *s)) {
            return None;
        }
        Some(None)
    }

    fn on_place(&self, level: &mut dyn LevelWriteHost, event: &mut OnPlaceEvent) -> Flow {
        let p = event.pos;
        let pos = [p.x, p.y, p.z];
        let (Some(spots), Some(bounding)) = (bounding_spots(&*level, pos, event.state), level.block_state_id(BOUNDING)) else { return Flow::Continue };
        for spot in spots {
            if replaceable(&*level, spot) {
                let bounding = shaped(&*level, bounding, pos, spot).unwrap_or(bounding);
                level.set_block(spot, bounding, mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS);
            }
        }
        Flow::Continue
    }
}

/// On the bounding block: gone with its machine, a click opens the machine, and an explosion or a
/// comparator goes through to it.
struct Bounding;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Bounding {
    fn update_shape(&self, level: &mut dyn LevelTicksHost, event: &mut UpdateShapeEvent) -> Option<BlockState> {
        let p = event.pos;
        let pos = [p.x, p.y, p.z];
        if let Some(main) = main_in(&*level, pos) {
            // Also gives bounding blocks saved before they had shapes theirs.
            return shaped(&*level, event.state, main, pos).filter(|s| *s != event.state);
        }
        level.block_state_id("minecraft:air")
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        let main = main_of(event.click.pos, |at| machine_in(&*host, level, at))?;
        crate::machines::open_machine_menu(host, main, event.click.player)
    }

    fn explosion_resistance(&self, level: &dyn LevelHost, event: &mut mod_api::ExplosionResistanceEvent<'_>) -> Option<f32> {
        let main = main_in(level, [event.pos.x, event.pos.y, event.pos.z])?;
        level.block_states().explosion_resistance(level.block_state(main)?)
    }

    fn on_block_exploded(&self, host: &mut dyn ServerHost, event: &mut mod_api::OnBlockExplodedEvent<'_>) {
        if let Some(main) = host.level(host.dimension()).and_then(|l| broken_main(&*host, l, [event.pos.x, event.pos.y, event.pos.z])) {
            // The drop's `survives_explosion`.
            use mod_api::RandomSource;
            let decay = event.explosion.interaction == mod_api::BlockInteraction::DestroyWithDecay;
            let chance = if decay { 1.0 / event.explosion.radius.max(1e-3) } else { 1.0 };
            let drops = chance >= 1.0 || host.level(host.dimension()).and_then(|l| l.with_random(host, |r| r.next_float())).is_none_or(|roll| roll <= chance);
            break_main(host, main, drops);
        }
    }

    fn has_analog_output(&self, _: &dyn LevelHost, event: &mut mod_api::HasAnalogOutputEvent) {
        event.output = true;
    }

    fn analog_output(&self, level: &dyn LevelHost, event: &mut mod_api::AnalogOutputEvent) {
        let p = event.pos;
        event.output = crate::bounding_ports::comparator_level(level, &event.dimension.key().to_string(), [p.x, p.y, p.z]);
    }
}

/// A broken bounding block's machine, to break with it (`BlockBounding.onDestroyedByPlayer`).
pub fn broken_main(host: &dyn mod_api::Host, level: mod_api::LevelRef, pos: [i32; 3]) -> Option<[i32; 3]> {
    let state = level.block_state(host, pos)?;
    if state.block().id(host) != BOUNDING {
        return None;
    }
    main_of(pos, |at| machine_in(host, level, at))
}

fn machine_in(host: &dyn mod_api::Host, level: mod_api::LevelRef, pos: [i32; 3]) -> Option<(Footprint, String)> {
    let state = level.block_state(host, pos)?;
    let footprint = footprint_of(&state.block().id(host))?;
    Some((footprint, level.block_property(host, pos, "facing").unwrap_or_else(|| "north".to_owned())))
}

/// Breaks the machine at `main`, its drop keeping its contents as if broken itself.
pub fn break_main(host: &mut dyn ServerHost, main: [i32; 3], drops: bool) {
    crate::bins::break_block(host, main);
    crate::keep::break_block(host, main);
    if let Some(level) = host.level(host.dimension()) {
        let _ = level.destroy_block(host, main, drops, None, false);
    }
}

static KEY: OnceLock<mod_api::BlockKey> = OnceLock::new();
/// The spots whose bounding block another block took the place of, this tick.
static REPLACED: Mutex<Vec<(mod_api::LevelKey, [i32; 3])>> = Mutex::new(Vec::new());

/// `block_changed`: notes a bounding block that turned into something else for [`tick`].
pub fn block_changed(event: &mod_api::BlockChangedEvent) {
    let Some(key) = KEY.get() else { return };
    if event.old.block() == *key && event.new.block() != *key {
        REPLACED.lock().unwrap_or_else(|e| e.into_inner()).push((event.dimension.key(), [event.pos.x, event.pos.y, event.pos.z]));
    }
}

/// A bounding block replaced by something else takes its machine with it, without a drop
/// (`TileEntityBoundingBlock.preRemoveSideEffects`).
pub fn tick(host: &mut dyn ServerHost) {
    let replaced = std::mem::take(&mut *REPLACED.lock().unwrap_or_else(|e| e.into_inner()));
    for (dimension, pos) in replaced {
        let Some(level) = host.level(&dimension.to_string()) else { continue };
        // The machine is gone already when the bounding block went with it.
        let Some(main) = main_of(pos, |at| machine_in(&*host, level, at)) else { continue };
        if level.block_state(&*host, pos).is_some_and(|s| Some(&s.block()) != KEY.get())
            && let Some(air) = host.block_state_id("minecraft:air")
        {
            let _ = level.set_block(host, main, air, mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS);
        }
    }
}

/// The machine of the block aimed at, its state, and when.
static AIMED: Mutex<Option<([i32; 3], BlockState, Instant)>> = Mutex::new(None);
/// The machines' outlines, from the machine's corner.
static OUTLINES: Mutex<Option<HashMap<BlockState, Arc<Edges>>>> = Mutex::new(None);

/// `block_highlight`: whether the block at `pos` is part of a machine with bounding blocks, which
/// [`outline`] then outlines as a whole.
pub fn highlighted(host: &dyn mod_api::ClientHost, pos: [i32; 3]) -> bool {
    let aimed = || {
        let level = host.local_player()?.entity().level(host)?;
        let main = broken_main(host, level, pos).or_else(|| machine_in(host, level, pos).map(|_| pos))?;
        Some((main, level.block_state(host, main)?, Instant::now()))
    };
    let aimed = aimed();
    let found = aimed.is_some();
    *AIMED.lock().unwrap_or_else(|e| e.into_inner()) = aimed;
    found
}

/// The outline of the machine aimed at, as the game draws a block's (its shape's edges, black, 40%).
pub fn outline(host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderLevelStageEvent<'_>) {
    if event.stage != mod_api::RenderLevelStage::AfterTranslucentBlocks {
        return;
    }
    // Taken: each frame that aims at a machine says so again, however long it takes to draw.
    let Some((main, state, at)) = AIMED.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    if at.elapsed() > Duration::from_secs(1) {
        return;
    }
    let edges = {
        let mut known = OUTLINES.lock().unwrap_or_else(|e| e.into_inner());
        let known = known.get_or_insert_default();
        match known.get(&state) {
            Some(e) => e.clone(),
            None => {
                let Some(edges) = machine_edges(host, main, state).map(Arc::new) else { return };
                known.insert(state, edges.clone());
                edges
            }
        }
    };
    let width = crate::mekatool::outline_width(host.window_size().map_or(0, |[w, _]| w));
    let at = |v: [f64; 3]| std::array::from_fn(|a| f64::from(main[a]) + v[a]);
    let lines: Vec<_> = edges.iter().map(|(a, b)| mod_api::WorldLine::new(at(*a), at(*b), 0x66_00_00_00, width, mod_api::WorldDepth::Tested)).collect();
    let _ = event.draw.lines(&lines);
}

/// The edges of the machine at `main` and all its bounding blocks as one shape.
fn machine_edges(host: &dyn mod_api::ClientHost, main: [i32; 3], state: BlockState) -> Option<Edges> {
    let level = host.local_player()?.entity().level(host)?;
    let (footprint, facing) = machine_in(host, level, main)?;
    let mut boxes = host.state_outline(state)?;
    for o in offsets(footprint, &facing) {
        // Its blocks may not all have come yet.
        let part = level.block_state(host, add(main, o)).filter(|s| s.block().id(host) == BOUNDING)?;
        boxes.extend(host.state_outline(part)?.iter().map(|b| std::array::from_fn(|i| b[i] + f64::from(o[i % 3]))));
    }
    Some(crate::mekatool::shape_edges(&boxes))
}

pub fn register(r: &mut dyn Registrar) {
    for (id, _) in MACHINES {
        let key = r.block_key(id);
        r.block_part(key, Machine);
    }
    let key = r.block_key(BOUNDING);
    let _ = KEY.set(key);
    r.block_part(key, Bounding);
    // Its use opens the menu of the machine it belongs to.
    crate::use_prediction::opens_on_use(key);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn footprints_match_mekanism() {
        // Every shape is one of a spot the machine fills, whatever way it faces.
        for (machine, facing, offset, _) in shapes::SHAPES {
            assert!(offsets(footprint_of(machine).unwrap(), facing).contains(&offset), "{machine} {facing} {offset:?}");
        }
        assert_ne!(shape_of("mekanism:digital_miner", "north", [0, 1, 1]), "full");
        // `BlockShapes` covers every spot of the wind and advanced solar generators.
        for (machine, footprint) in [("mekanismgenerators:wind_generator", Footprint::Wind), ("mekanismgenerators:advanced_solar_generator", Footprint::Solar)] {
            for facing in ["north", "south", "west", "east"] {
                for o in offsets(footprint, facing) {
                    assert_ne!(shape_of(machine, facing, o), "full", "{machine} {facing} {o:?}");
                }
            }
        }
        assert_eq!(shape_of("minecraft:stone", "north", [0, 1, 0]), "full");
        assert_eq!(offsets(Footprint::Above, "north"), vec![[0, 1, 0]]);
        assert_eq!(offsets(Footprint::Miner, "east").len(), 17);
        assert!(!offsets(Footprint::Miner, "east").contains(&[0, 0, 0]));
        assert_eq!(offsets(Footprint::Wind, "south"), vec![[0, 1, 0], [0, 2, 0], [0, 3, 0], [0, 4, 0]]);
        assert_eq!(offsets(Footprint::Solar, "north").len(), 10);
        // Facing north, the station's right is west.
        assert_eq!(offsets(Footprint::Station, "north"), vec![[0, 1, 0], [-1, 0, 0], [-1, 1, 0]]);
        assert_eq!(offsets(Footprint::Station, "east")[1], [0, 0, -1]);
    }

    #[test]
    fn every_bounding_block_finds_its_machine_and_no_other() {
        for (id, footprint) in MACHINES {
            for facing in ["north", "south", "east", "west"] {
                let mut world = BTreeMap::new();
                world.insert([10, 64, 10], (footprint, facing.to_owned()));
                for o in offsets(footprint, facing) {
                    let pos = add([10, 64, 10], o);
                    assert_eq!(main_of(pos, |at| world.get(&at).cloned()), Some([10, 64, 10]), "{id} {facing} {o:?}");
                }
                // A spot beside the footprint has no machine.
                assert_eq!(main_of([12, 64, 10], |at| world.get(&at).cloned()), None, "{id}");
            }
        }
    }

    #[test]
    fn footprints_are_connected_so_removal_runs_through_them() {
        // Each bounding block touches the machine or another bounding block by a face, so the
        // neighbour updates of one turning to air reach them all.
        for (id, footprint) in MACHINES {
            let mut spots = offsets(footprint, "north");
            let mut reached = vec![[0, 0, 0]];
            while !spots.is_empty() {
                let before = spots.len();
                spots.retain(|s| {
                    let touches = reached.iter().any(|r| (0..3).map(|a| (s[a] - r[a]).abs()).sum::<i32>() == 1);
                    if touches {
                        reached.push(*s);
                    }
                    !touches
                });
                assert!(spots.len() < before, "{id}: {spots:?} not reached");
            }
        }
    }
}
