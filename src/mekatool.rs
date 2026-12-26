//! The Meka-Tool (`ItemMekaTool` and its modules' tool behaviour).
//!
//! An energy tool (2,500 J, doubled per energy unit) that breaks anything a pickaxe, axe, shovel,
//! hoe or sword can, with drops. It digs at efficiency 4, or the excavation escalation unit's
//! (slow 4 to extreme 128), each block costing that mode's joules (half for blocks with no
//! hardness; slow mode only half the time), with silk touch 10 J more; short of energy it digs
//! slower in proportion. Its modules:
//!
//! - Blasting unit: breaks the plane around the mined block on the face hit (3x3 to 9x9), unless
//!   sneaking.
//! - Vein mining unit: also breaks the connected ores of the same block (up to 128 more per
//!   kind), or every connected same block within the mining range in extended mode; farther
//!   blocks cost more (`0.5 * distance^2`, ores `^1.5`).
//! - Silk touch and ore refinement (fortune) units: the enchantments at the installed count.
//! - Attack amplification unit: up to 32 more damage, 2 J per 4 a hit.
//! - Farming unit: tills, flattens or strips a square around the block used on (1 J each).
//! - Shearing unit: shears sheep, mooshrooms, snow golems, leads and plants; trims vines.
//! - Teleportation unit: use teleports to the block looked at up to 100 blocks away, 1 J a
//!   block.
//!
//! The mode key (N, sneak for back) steps the first installed module that handles it.
//!
//! Adapted: farming uses the game's own tool transformations, so blocks a hoe, shovel or axe turn
//! the same way; a bee with
//! nectar let out by a dispenser leaves it in the hive; the blast's outlines don't follow the
//! high contrast option.

use crate::entity_data::EntityData;
use crate::modules::{self, Container, Kind, EFFICIENCY};
use mod_api::{
    BlockFace, BlockState, BlockTransformPreview, EntityRef, GameEventContext, Hand, HostSide, InteractionResult, ItemStack, LeashHolder, LevelRef, PlayerBreakSpeedEvent, PlayerRef, RandomSource, ServerHost, Tag,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

pub fn base_efficiency() -> f32 {
    config::MEKATOOL_BASE_EFFICIENCY.get() as f32
}
/// `mekaToolEnergyUsage`, `...Fast`, `...SuperFast`, `...Extreme`, `...Silk`,
/// `mekaToolSlowEnergyChance`, `...Teleport`, `...Hoe`/`Shovel`/`Axe`, `mekaToolMaxTeleportReach`,
/// `disassemblerMiningCount`.
use crate::config::gear as config;
pub fn usage(mode: usize) -> i64 {
    match mode {
        0 => 0,
        1 | 2 => config::MEKATOOL_ENERGY_USAGE.get(),
        3 => config::MEKATOOL_ENERGY_USAGE_FAST.get(),
        4 => config::MEKATOOL_ENERGY_USAGE_SUPER_FAST.get(),
        _ => config::MEKATOOL_ENERGY_USAGE_EXTREME.get(),
    }
}
pub fn silk_usage() -> i64 {
    config::MEKATOOL_ENERGY_USAGE_SILK.get()
}
/// What the farming unit's use costs as this vanilla tool.
fn farm_usage(tool: &str) -> i64 {
    match tool {
        t if t.ends_with("_hoe") => config::MEKATOOL_ENERGY_USAGE_HOE.get(),
        t if t.ends_with("_shovel") => config::MEKATOOL_ENERGY_USAGE_SHOVEL.get(),
        _ => config::MEKATOOL_ENERGY_USAGE_AXE.get(),
    }
}
/// `mekaToolEnergyUsageShearEntity`, `mekaToolEnergyUsageShearTrim`.
pub fn shear_entity_usage() -> i64 {
    config::MEKATOOL_ENERGY_USAGE_SHEAR_ENTITY.get()
}
pub fn shear_trim_usage() -> i64 {
    config::MEKATOOL_ENERGY_USAGE_SHEAR_TRIM.get()
}
/// `disassemblerMiningCount`, which `ModuleVeinMiningUnit` reads too.
pub fn vein_count() -> usize {
    config::DISASSEMBLER_MINING_COUNT.get() as usize
}
const ORE_TAG: &str = "mekanism:atomic_disassembler_ore";

/// Set while the tool breaks the extra blocks itself, so their breaks aren't billed again.
static BREAKING: AtomicBool = AtomicBool::new(false);

/// Whether the blocks breaking now are a vein's or blast's extra ones.
pub fn is_breaking() -> bool {
    BREAKING.load(Ordering::Relaxed)
}

/// The excavation mode's index (`ExcavationMode`), normal without the unit.
pub fn excavation(c: &Container) -> usize {
    c.enabled("mekanism:excavation_escalation_unit").map_or(2, |m| m.choice("efficiency"))
}

/// `getDestroyEnergy`.
pub fn destroy_energy(base: i64, hardness: f32) -> i64 {
    if hardness == 0.0 { (base / 2).max(1) } else { base }
}

/// `getDestroySpeed`.
pub fn destroy_speed(c: &Container, energy: i64, hardness: f32) -> f32 {
    let mode = excavation(c);
    let silk = c.enabled("mekanism:silk_touch_unit").is_some();
    let mut energy = energy;
    if silk {
        if energy < silk_usage() {
            return 0.0;
        }
        energy -= silk_usage();
    }
    let required = destroy_energy(usage(mode), hardness);
    if energy < required {
        return base_efficiency() * energy.max(0) as f32 / required.max(1) as f32;
    }
    if c.enabled("mekanism:excavation_escalation_unit").is_some() { EFFICIENCY[mode] } else { base_efficiency() }
}

/// The joules breaking a vein block `distance` blocks from where mining started costs
/// (`ItemMekaTool.mineBlock`'s vein energy).
pub fn vein_energy(base: i64, hardness: f32, distance: u32, ore: bool) -> i64 {
    let d = f64::from(distance);
    let mult = 0.5 * if ore { d.powf(1.5) } else { d * d };
    (destroy_energy(base, hardness) as f64 * mult).ceil() as i64
}

/// `IBlastingItem.findPositions`'s plane around `pos` for the face hit: a square on the top or
/// bottom; on a side, from one below up to `2r - 1` above.
pub fn blast_plane(pos: [i32; 3], face: BlockFace, r: i32) -> Vec<[i32; 3]> {
    let (lo, hi) = match face {
        BlockFace::Up | BlockFace::Down => ([-r, 0, -r], [r, 0, r]),
        BlockFace::East | BlockFace::West => ([0, -1, -r], [0, 2 * r - 1, r]),
        _ => ([-r, -1, 0], [r, 2 * r - 1, 0]),
    };
    let mut out = Vec::new();
    for x in lo[0]..=hi[0] {
        for y in lo[1]..=hi[1] {
            for z in lo[2]..=hi[2] {
                out.push([pos[0] + x, pos[1] + y, pos[2] + z]);
            }
        }
    }
    out
}

/// The blocks a search found, with how many steps from the start each is.
type Found = Vec<([i32; 3], u32)>;
/// The steps it took, from each block to the next: Mekanism draws a bolt for each.
type Links = Vec<([i32; 3], [i32; 3])>;

/// `ModuleVeinMiningUnit.findPositions`: breadth first from `initial` through the 26 neighbours
/// of the same block, expanding from ores always and from others while within `extended`
/// distance, up to `initial + 128 per kind` blocks. `same(a, b)` says whether `b` holds the block
/// at `a` (within the world border); `ore(p)` whether the block at `p` is an ore.
pub fn vein(initial: &[[i32; 3]], kinds: usize, extended: u32, mut same: impl FnMut([i32; 3], [i32; 3]) -> bool, mut ore: impl FnMut([i32; 3]) -> bool) -> (Found, Links) {
    let max = initial.len() + vein_count() * kinds;
    let mut found = Found::new();
    let mut links = Links::new();
    let mut seen: BTreeSet<[i32; 3]> = initial.iter().copied().collect();
    let mut layer: Vec<[i32; 3]> = initial.to_vec();
    let mut dist = 0u32;
    while !layer.is_empty() {
        let mut next = Vec::new();
        for p in layer {
            found.push((p, dist));
            if found.len() >= max {
                return (found, links);
            }
            if ore(p) || extended > dist {
                // `BlockPos.betweenClosed`: x first, then y, then z.
                for dz in -1..=1 {
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let q = [p[0] + dx, p[1] + dy, p[2] + dz];
                            if !seen.contains(&q) && same(p, q) {
                                seen.insert(q);
                                next.push(q);
                                links.push((p, q));
                            }
                        }
                    }
                }
            }
        }
        layer = next;
        dist += 1;
    }
    (found, links)
}

/// Shows a bolt between the centres of each two blocks linked to the clients near by
/// (`LightningPreset.TOOL_AOE`), at most as many as a client takes in at once.
fn vein_bolts(host: &mut dyn ServerHost, level: LevelRef, links: &[([i32; 3], [i32; 3])]) {
    for (a, b) in links.iter().take(crate::lightning::MOST) {
        crate::lightning::send(host, level, crate::lightning::Preset::ToolAoe, centre(*a), centre(*b));
    }
}

fn centre(p: [i32; 3]) -> [f64; 3] {
    p.map(|v| f64::from(v) + 0.5)
}

/// Whether the block is inside the level's border (`WorldBorder.isWithinBounds`), `[x0, z0, x1,
/// z1]`; a client has none to ask.
fn within(border: Option<[f64; 4]>, p: [i32; 3]) -> bool {
    let (x, z) = (f64::from(p[0]), f64::from(p[2]));
    border.is_none_or(|[x0, z0, x1, z1]| x >= x0 && x < x1 && z >= z0 && z < z1)
}

/// `VoxelShape.bounds`: the box around all of a shape's; none for an empty shape.
fn outline_bounds(boxes: &[[f64; 6]]) -> Option<[f64; 6]> {
    boxes.iter().copied().reduce(|a, b| std::array::from_fn(|i| if i < 3 { a[i].min(b[i]) } else { a[i].max(b[i]) }))
}

/// The face of the box `lo` to `hi` a ray from `eye` along `dir` enters by (`getTargetSide`);
/// none from inside it.
pub fn entry_face(eye: [f64; 3], dir: [f64; 3], lo: [f64; 3], hi: [f64; 3]) -> Option<BlockFace> {
    let mut t_enter = f64::NEG_INFINITY;
    let mut face = None;
    let mut t_exit = f64::INFINITY;
    for a in 0..3 {
        let (lo, hi) = (lo[a], hi[a]);
        if dir[a].abs() < 1e-12 {
            if eye[a] < lo || eye[a] > hi {
                return None;
            }
            continue;
        }
        let (t1, t2) = ((lo - eye[a]) / dir[a], (hi - eye[a]) / dir[a]);
        let (near, far) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
        if near > t_enter {
            t_enter = near;
            face = Some(match (a, dir[a] > 0.0) {
                (0, true) => BlockFace::West,
                (0, false) => BlockFace::East,
                (1, true) => BlockFace::Down,
                (1, false) => BlockFace::Up,
                (_, true) => BlockFace::North,
                (_, false) => BlockFace::South,
            });
        }
        t_exit = t_exit.min(far);
    }
    if t_enter > t_exit || t_enter <= 0.0 { None } else { face }
}

fn view(rotation: [f32; 2]) -> [f64; 3] {
    let [yaw, pitch] = rotation;
    let f = f64::from(pitch).to_radians();
    let g = -f64::from(yaw).to_radians();
    [g.sin() * f.cos(), -f.sin(), g.cos() * f.cos()]
}

fn is_tool(stack: &ItemStack) -> bool {
    modules::kind_of(stack) == Some(Kind::Tool)
}

fn energy(stack: &ItemStack) -> i64 {
    crate::energy_items::stored(stack).unwrap_or(0)
}

/// `player_break_speed`: the tool's speed (its `minecraft:tool` rules give 1).
pub fn break_speed(host: HostSide<'_>, event: &mut PlayerBreakSpeedEvent) {
    let host: &dyn mod_api::Host = match &host {
        HostSide::Server(h) => &**h,
        HostSide::Client(h) => &**h,
    };
    let Some(entity) = host.entity(event.player) else { return };
    let Some(stack) = host.living(entity).and_then(|l| l.hand_item(host, Hand::Main)) else { return };
    if !is_tool(&stack) {
        return;
    }
    let hardness = entity
        .level(host)
        .and_then(|l| l.block_state(host, event.pos))
        .and_then(|s| mod_api::HostBlockStates::block_states(host).destroy_speed(s))
        .unwrap_or(1.0);
    let c = Container::of(&stack);
    event.new_speed = event.original_speed * destroy_speed(&c, energy(&stack), hardness) * blast_slowdown(host, entity, &c, event.pos, hardness);
}

/// `CommonPlayerTickHandler.getBreakSpeed`: a blast is mined as slowly as its hardest block.
fn blast_slowdown(host: &dyn mod_api::Host, entity: EntityRef, c: &Container, pos: [i32; 3], hardness: f32) -> f32 {
    let blocks = entity.level(host).and_then(|level| {
        let blocks = blast(host, entity, c, pos, level.block_state(host, pos)?)?;
        Some(blocks.into_iter().filter_map(|p| mod_api::HostBlockStates::block_states(host).destroy_speed(level.block_state(host, p)?)).collect::<Vec<f32>>())
    });
    hardest_scale(hardness, &blocks.unwrap_or_default())
}

/// The mined block's hardness over the hardest one's.
pub fn hardest_scale(mined: f32, blasted: &[f32]) -> f32 {
    let most = blasted.iter().copied().fold(mined, f32::max);
    if most > 0.0 { mined / most } else { 1.0 }
}

/// Whether a cost asked only some of the time is due (`Level.getRandom().nextDouble() < odds`).
pub fn lucky(host: &mut dyn ServerHost, player: PlayerRef, odds: f64) -> bool {
    let Some(level) = player.level(&*host) else { return true };
    level.with_random(host, |r| r.next_double()).unwrap_or(0.0) < odds
}

/// `mineBlock`: a block broken with the tool costs its energy, then the blasting and vein mining
/// units break the rest.
pub fn destroyed(host: &mut dyn ServerHost, pos: [i32; 3], hardness: f32) {
    if BREAKING.load(Ordering::Relaxed) {
        return;
    }
    let Some(player) = host.acting_player() else { return };
    let Some(living) = host.living(player.entity()) else { return };
    let Some(stack) = living.hand_item(&*host, Hand::Main) else { return };
    if !is_tool(&stack) {
        return;
    }
    let c = Container::of(&stack);
    let mode = excavation(&c);
    if mode == 0 {
        return;
    }
    let creative = player.is_creative(&*host).unwrap_or(false);
    let silk = if c.enabled("mekanism:silk_touch_unit").is_some() { silk_usage() } else { 0 };
    let mut held = energy(&stack);
    if !creative {
        if held < silk {
            return;
        }
        held -= silk;
        let required = destroy_energy(usage(mode), hardness);
        if mode != 1 || lucky(host, player, config::MEKATOOL_SLOW_ENERGY_CHANCE.get()) {
            held -= required.min(held);
        }
    }
    let base = usage(mode);
    // Silk touch's joules are asked for, and paid for each extra block, without its unit too.
    if !creative && held >= destroy_energy(base, hardness) + silk_usage() {
        held = area(host, player, pos, &c, base, held);
    }
    if !creative
        && let Some(now) = living.hand_item(&*host, Hand::Main).filter(is_tool) {
            let _ = living.set_hand_item(host, Hand::Main, Some(crate::energy_items::with_stored(&now, held)));
        }
}

fn is_bounding(host: &dyn mod_api::Host, state: BlockState) -> bool {
    state.block().id(host) == "mekanism:bounding_block"
}

/// `IBlastingItem.canBlastBlock`: not air, not a liquid, not a bounding block, breakable and with
/// some hardness.
fn blastable(host: &dyn mod_api::Host, state: BlockState) -> bool {
    let states = mod_api::HostBlockStates::block_states(host);
    let air = states.is_air(state).unwrap_or(true);
    let hard = states.destroy_speed(state).unwrap_or(-1.0);
    let liquid = hard >= 100.0 && states.replaceable(state).unwrap_or(false);
    !air && !liquid && !is_bounding(host, state) && hard > 0.0
}

/// `ItemMekaTool.getBlastedBlocks`: the blocks a blast from the `state` mined at `pos` takes with
/// the enabled blasting unit, that block first; none while sneaking or at radius 0.
fn blast(host: &dyn mod_api::Host, entity: EntityRef, c: &Container, pos: [i32; 3], state: BlockState) -> Option<Vec<[i32; 3]>> {
    if entity.is_shift_key_down(host).unwrap_or(false) {
        return None;
    }
    let r = modules::BLAST_RADIUS[c.enabled("mekanism:blasting_unit")?.choice("blast_radius")];
    if r <= 0 || !blastable(host, state) {
        return None;
    }
    let [x0, y0, z0, x1, y1, z1] = outline_bounds(&host.state_outline(state)?)?;
    let at = |v: [f64; 3]| std::array::from_fn(|a| f64::from(pos[a]) + v[a]);
    let face = entry_face(entity.eye_position(host)?, view(entity.rotation(host)?), at([x0, y0, z0]), at([x1, y1, z1]))?;
    let level = entity.level(host)?;
    let border = level.world_border(host);
    // The mined block may be gone already.
    let mut out = vec![pos];
    out.extend(blast_plane(pos, face, r).into_iter().filter(|p| *p != pos && within(border, *p) && level.block_state(host, *p).is_some_and(|s| blastable(host, s))));
    Some(out)
}

pub type Edges = Vec<([f64; 3], [f64; 3])>;

/// `VoxelShape.forAllEdges`: the edges of the union of a shape's boxes, each as long as it runs.
pub fn shape_edges(boxes: &[[f64; 6]]) -> Edges {
    // Where the boxes cut each axis: the cell `i` lies between the cuts `i - 1` and `i`.
    let cuts: [Vec<f64>; 3] = std::array::from_fn(|a| {
        let mut v: Vec<f64> = boxes.iter().flat_map(|b| [b[a], b[a + 3]]).collect();
        v.sort_by(f64::total_cmp);
        v.dedup_by(|x, y| (*x - *y).abs() < 1e-7);
        v
    });
    // The cells the boxes fill, with an empty layer around them.
    let size: [usize; 3] = std::array::from_fn(|a| cuts[a].len() + 1);
    let index = |c: [usize; 3]| (c[0] * size[1] + c[1]) * size[2] + c[2];
    let mut filled = vec![false; size.iter().product()];
    for b in boxes {
        let cells: [std::ops::Range<usize>; 3] = std::array::from_fn(|a| {
            let cut = |v: f64| cuts[a].partition_point(|c| *c < v - 1e-7);
            cut(b[a]) + 1..cut(b[a + 3]) + 1
        });
        for x in cells[0].clone() {
            for y in cells[1].clone() {
                for z in cells[2].clone() {
                    filled[index([x, y, z])] = true;
                }
            }
        }
    }
    let full = |cell: [usize; 3]| filled[index(cell)];
    let mut out = Edges::new();
    for a in 0..3 {
        let (b, c) = ((a + 1) % 3, (a + 2) % 3);
        for i in 0..cuts[b].len() {
            for j in 0..cuts[c].len() {
                let point = |k: usize| {
                    let mut p = [0.0; 3];
                    (p[a], p[b], p[c]) = (cuts[a][k], cuts[b][i], cuts[c][j]);
                    p
                };
                let mut from = None;
                // One past the last cell, which is empty and ends what still runs.
                for k in 1..=cuts[a].len() {
                    let around = [(0, 0), (0, 1), (1, 1), (1, 0)].map(|(di, dj)| {
                        let mut cell = [0; 3];
                        (cell[a], cell[b], cell[c]) = (k, i + di, j + dj);
                        full(cell)
                    });
                    let count = around.iter().filter(|f| **f).count();
                    let edge = count == 1 || count == 3 || (count == 2 && around[0] == around[2]);
                    match (edge, from) {
                        (true, None) => from = Some(k - 1),
                        (false, Some(start)) => {
                            out.push((point(start), point(k - 1)));
                            from = None;
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    out
}

/// Vanilla's outline width (`Window.getAppropriateLineWidth`).
pub fn outline_width(window: u32) -> f32 {
    (window as f32 / 1920.0 * 2.5).max(2.5)
}

/// Whether `options.txt` has the high contrast block outline on.
fn high_contrast(options: &str) -> bool {
    options.lines().any(|l| l.trim() == "highContrastBlockOutline:true")
}

/// The option as last read from the file, which the game writes when the options screen closes.
fn high_contrast_now(host: &dyn mod_api::ClientHost) -> bool {
    static READ: std::sync::Mutex<Option<(std::time::Instant, bool)>> = std::sync::Mutex::new(None);
    let mut read = READ.lock().unwrap();
    match *read {
        Some((at, on)) if at.elapsed() < std::time::Duration::from_secs(1) => on,
        _ => {
            let on = std::fs::read_to_string(host.instance_dir().join("options.txt")).is_ok_and(|t| high_contrast(&t));
            *read = Some((std::time::Instant::now(), on));
            on
        }
    }
}

/// The outline's strokes, back to front: vanilla's thin one, or the two of high contrast
/// (`LevelRenderer.submitBlockOutline`).
fn strokes(high_contrast: bool) -> &'static [(u32, Option<f32>)] {
    if high_contrast { &[(0xFF00_0000, Some(7.0)), (0xFF57_FFE1, None)] } else { &[(0x6600_0000, None)] }
}

/// A shulker box as far out as its lid is (`Shulker.getProgressAabb`): a client gives a state's
/// outline without its place, but a ray meets the lid where it is.
fn lid_out(host: &dyn mod_api::ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<[f64; 6]> {
    let facing = level.block_property(host, pos, "facing").and_then(|f| crate::transfer::direction(&f))?;
    let n = facing.normal().map(f64::from);
    let c = centre(pos);
    let from = std::array::from_fn(|i| c[i] + n[i] * 1.49);
    let hit = level.clip(host, from, c, mod_api::ClipBlock::Outline, mod_api::ClipFluid::None).filter(|h| !h.miss && h.block == pos)?;
    let out = (0..3).map(|i| (hit.location[i] - c[i]) * n[i]).sum::<f64>() - 0.5;
    Some(lid_box(n, out.clamp(0.0, 0.5)))
}

/// A full block grown by `out` towards `n`.
fn lid_box(n: [f64; 3], out: f64) -> [f64; 6] {
    std::array::from_fn(|i| if i < 3 { (n[i] * out).min(0.0) } else { 1.0 + (n[i - 3] * out).max(0.0) })
}

/// The block the local player's crosshair outlines, and when (`block_highlight`).
static HIGHLIGHT: std::sync::Mutex<Option<([i32; 3], std::time::Instant)>> = std::sync::Mutex::new(None);

/// `block_highlight`: notes the aimed block for [`outline_area`].
pub fn highlighted(pos: [i32; 3]) {
    *HIGHLIGHT.lock().unwrap() = Some((pos, std::time::Instant::now()));
}

/// `RenderTickHandler.onBlockHover`: the outline of every other block a blast from the aimed
/// block takes, drawn as vanilla's block outline (its shape's edges, black, 40%, or high contrast).
pub fn outline_area(host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderLevelStageEvent<'_>) {
    if event.stage != mod_api::RenderLevelStage::AfterTranslucentBlocks {
        return;
    }
    let Some((pos, at)) = HIGHLIGHT.lock().unwrap().take() else { return };
    if at.elapsed() > std::time::Duration::from_secs(1) {
        return;
    }
    let Some(player) = host.local_player() else { return };
    let Some(living) = host.living(player.entity()) else { return };
    let Some(stack) = living.hand_item(host, Hand::Main) else { return };
    if !is_tool(&stack) {
        return;
    }
    let Some(level) = player.entity().level(host) else { return };
    let Some(state) = level.block_state(host, pos) else { return };
    let Some(blocks) = blast(host, player.entity(), &Container::of(&stack), pos, state) else { return };
    let width = outline_width(host.window_size().map_or(0, |[w, _]| w));
    let mut shapes: Vec<(BlockState, Edges)> = Vec::new();
    let mut lines = Vec::new();
    for p in blocks.iter().filter(|p| **p != pos) {
        let Some(state) = level.block_state(host, *p) else { continue };
        let id = state.block().id(host).to_string();
        let lid = id.ends_with("shulker_box").then(|| lid_out(host, level, *p)).flatten().map(|b| shape_edges(&[b]));
        let i = shapes.iter().position(|(s, _)| *s == state).unwrap_or_else(|| {
            shapes.push((state, shape_edges(&host.state_outline(state).unwrap_or_default())));
            shapes.len() - 1
        });
        let offset = state_offset(&id, *p);
        let at = |v: [f64; 3]| std::array::from_fn(|a| f64::from(p[a]) + offset[a] + v[a]);
        lines.extend(lid.as_ref().unwrap_or(&shapes[i].1).iter().map(|(a, b)| (at(*a), at(*b))));
    }
    for (colour, thick) in strokes(high_contrast_now(host)) {
        let stroke = |(a, b): &([f64; 3], [f64; 3])| mod_api::WorldLine::new(*a, *b, *colour, thick.unwrap_or(width), mod_api::WorldDepth::Tested);
        if !lines.is_empty() {
            let _ = event.draw.lines(&lines.iter().map(stroke).collect::<Vec<_>>());
        }
    }
}

/// How far off its place a block's shape stands there (`BlockState.getOffset` of the blocks whose
/// shape follows it): bamboo and small flowers up to a quarter, dripstone up to an eighth.
fn state_offset(block: &str, pos: [i32; 3]) -> [f64; 3] {
    const FLOWERS: [&str; 19] = [
        "dandelion", "golden_dandelion", "open_eyeblossom", "closed_eyeblossom", "poppy", "blue_orchid", "allium", "azure_bluet", "red_tulip", "orange_tulip",
        "white_tulip", "pink_tulip", "oxeye_daisy", "cornflower", "lily_of_the_valley", "wither_rose", "torchflower", "bamboo_sapling", "mangrove_propagule",
    ];
    let most = match block.strip_prefix("minecraft:") {
        Some("pointed_dripstone" | "sulfur_spike") => 0.125,
        Some(b) if b == "bamboo" || FLOWERS.contains(&b) => 0.25,
        _ => return [0.0; 3],
    };
    // `Mth.getSeed(x, 0, z)`.
    let seed = i64::from(pos[0].wrapping_mul(3_129_871)) ^ i64::from(pos[2]).wrapping_mul(116_129_781);
    let seed = seed.wrapping_mul(seed).wrapping_mul(42_317_861).wrapping_add(seed.wrapping_mul(11)) >> 16;
    let part = |bits: i64| (f64::from((bits & 15) as f32 / 15.0) - 0.5) * 0.5;
    [part(seed).clamp(-most, most), 0.0, part(seed >> 8).clamp(-most, most)]
}

/// The extra blocks of a blast or vein: breaks what the energy pays for, returns what is left.
fn area(host: &mut dyn ServerHost, player: PlayerRef, pos: [i32; 3], c: &Container, base: i64, held: i64) -> i64 {
    let Some(level) = player.entity().level(&*host) else { return held };
    // The mined block is gone: this goes by the state noted when it was about to break.
    let Some(state) = LAST_MINED.lock().unwrap().take().filter(|(_, at)| *at == pos).map(|(s, _)| s) else { return held };
    let blocks = blast(&*host, player.entity(), c, pos, state).unwrap_or_default();
    let vein_unit = c.enabled("mekanism:vein_mining_unit");
    if blocks.is_empty() && vein_unit.is_none() {
        return held;
    }
    // `canVeinBlock`: a bounding block starts no vein.
    if blocks.is_empty() && is_bounding(&*host, state) {
        return held;
    }
    let (found, links) = match vein_unit {
        Some(m) => {
            let extended = if config::MEKATOOL_EXTENDED_MINING.get() && m.flag("extended_mode") { modules::MINING_RANGE[m.choice("mining_range")] as u32 } else { 0 };
            let start = if blocks.is_empty() { vec![pos] } else { blocks.clone() };
            let mut kind_at: BTreeMap<[i32; 3], Option<mod_api::BlockKey>> = BTreeMap::new();
            let mut kind = |p: [i32; 3]| -> Option<mod_api::BlockKey> {
                if p == pos {
                    return Some(state.block());
                }
                *kind_at.entry(p).or_insert_with(|| level.block_state(&*host, p).map(|s| s.block()))
            };
            let mut kinds: Vec<mod_api::BlockKey> = Vec::new();
            for p in &start {
                if let Some(k) = kind(*p).filter(|k| !kinds.contains(k)) {
                    kinds.push(k);
                }
            }
            let ores: Vec<mod_api::BlockKey> = kinds.iter().copied().filter(|k| host.block_in_tag(*k, ORE_TAG).unwrap_or(false)).collect();
            let border = level.world_border(&*host);
            let kind = std::cell::RefCell::new(kind);
            vein(
                &start,
                kinds.len().max(1),
                extended,
                |a, b| {
                    if !within(border, b) {
                        return false;
                    }
                    let mut k = kind.borrow_mut();
                    let ka = k(a);
                    ka.is_some() && k(b) == ka
                },
                |p| kind.borrow_mut()(p).is_some_and(|k| ores.contains(&k)),
            )
        }
        None => (blocks.iter().map(|p| (*p, 0)).collect(), Links::new()),
    };
    vein_bolts(host, level, &links);
    let odds = if excavation(c) == 1 { config::MEKATOOL_SLOW_ENERGY_CHANCE.get() } else { 1.0 };
    break_found(host, player, level, pos, found, base, silk_usage(), held, odds)
}

/// `ItemAtomicDisassembler.mineBlock`'s vein mining: with an ore mined, the same ores joined to it
/// break too, for `held` joules; returns what is left.
pub fn disassembler_vein(host: &mut dyn ServerHost, player: PlayerRef, pos: [i32; 3], base: i64, held: i64) -> i64 {
    let mined = LAST_MINED.lock().unwrap().take().filter(|(_, at)| *at == pos).map(|(s, _)| s.block());
    let Some(mined) = mined.filter(|k| host.block_in_tag(*k, ORE_TAG).unwrap_or(false)) else { return held };
    let Some(level) = player.entity().level(&*host) else { return held };
    let border = level.world_border(&*host);
    let (found, links) = vein(&[pos], 1, 0, |_, q| within(border, q) && level.block_state(&*host, q).is_some_and(|s| s.block() == mined), |_| true);
    vein_bolts(host, level, &links);
    break_found(host, player, level, pos, found, base, 0, held, 1.0)
}

/// `MekanismUtils.veinMineArea`: breaks the blocks found but the mined one, each for `silk` plus,
/// `odds` of the time, its energy; returns what is left.
#[allow(clippy::too_many_arguments)]
fn break_found(host: &mut dyn ServerHost, player: PlayerRef, level: LevelRef, pos: [i32; 3], found: Found, base: i64, silk: i64, mut held: i64, odds: f64) -> i64 {
    BREAKING.store(true, Ordering::Relaxed);
    for (p, dist) in found {
        if p == pos {
            continue;
        }
        let Some(state) = level.block_state(&*host, p) else { continue };
        let states = mod_api::HostBlockStates::block_states(&*host);
        if states.is_air(state).unwrap_or(true) {
            continue;
        }
        let hardness = states.destroy_speed(state).unwrap_or(-1.0);
        if hardness < 0.0 {
            continue;
        }
        if held < silk {
            break;
        }
        let ore = host.block_in_tag(state.block(), ORE_TAG).unwrap_or(false);
        let cost = if dist == 0 { destroy_energy(base, hardness) } else { vein_energy(base, hardness, dist, ore) };
        let total = silk + if odds >= 1.0 || lucky(host, player, odds) { cost } else { 0 };
        if held < total {
            continue;
        }
        if player.destroy_block(host, p, false) {
            held -= total;
        }
    }
    BREAKING.store(false, Ordering::Relaxed);
    held
}

/// The block the player last started breaking with the tool (`break_block`), so blasting and vein
/// mining know what the mined block was once it is gone.
static LAST_MINED: std::sync::Mutex<Option<(BlockState, [i32; 3])>> = std::sync::Mutex::new(None);
static FARM_KEYS: std::sync::OnceLock<Vec<mod_api::ItemKey>> = std::sync::OnceLock::new();

/// `break_block`: notes what a Meka-Tool, or a disassembler set to vein mining, is about to break.
pub fn breaking(host: &mut dyn ServerHost, pos: [i32; 3]) {
    if BREAKING.load(Ordering::Relaxed) {
        return;
    }
    let Some(player) = host.acting_player() else { return };
    let Some(stack) = host.living(player.entity()).and_then(|l| l.hand_item(&*host, Hand::Main)) else { return };
    let vein_disassembler = stack.item().id(&*host) == crate::disassembler::ID && crate::disassembler::mode(&stack) == crate::disassembler::Mode::Vein;
    if !is_tool(&stack) && !vein_disassembler {
        return;
    }
    let Some(level) = player.entity().level(&*host) else { return };
    *LAST_MINED.lock().unwrap() = level.block_state(&*host, pos).map(|s| (s, pos));
}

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

/// The vanilla tools whose transformations the farming unit uses, in Mekanism's order (axe,
/// shovel, hoe).
const FARM_TOOLS: [&str; 3] = ["minecraft:netherite_axe", "minecraft:netherite_shovel", "minecraft:netherite_hoe"];

/// The farming unit's square for a tool: flat for the shovel and hoe, across the face for the
/// axe (`FlatToolAOEData`, `AxeToolAOEData`).
pub fn farm_area(pos: [i32; 3], face: [i32; 3], radius: i32, axe: bool) -> Vec<[i32; 3]> {
    let span = if axe {
        match face {
            [x, _, _] if x != 0 => [0, radius, radius],
            [_, y, _] if y != 0 => [radius, 0, radius],
            _ => [radius, radius, 0],
        }
    } else {
        [radius, 0, radius]
    };
    let mut out = Vec::new();
    for x in -span[0]..=span[0] {
        for y in -span[1]..=span[1] {
            for z in -span[2]..=span[2] {
                out.push([pos[0] + x, pos[1] + y, pos[2] + z]);
            }
        }
    }
    out
}

fn farm(host: &mut dyn ServerHost, event: &mod_api::UseOnEvent<'_>, c: &Container) -> Option<InteractionResult> {
    let m = c.enabled("mekanism:farming_unit")?;
    let diameter = modules::FARMING[m.choice("farming_radius")];
    if diameter == 0 {
        return None;
    }
    let player = host.player(event.player)?;
    let level = player.level(&*host)?;
    let creative = player.is_creative(&*host).unwrap_or(false);
    let mut held = energy(event.stack);
    for (i, key) in FARM_KEYS.get()?.iter().enumerate() {
        let usage = if creative { 0 } else { farm_usage(FARM_TOOLS[i]) };
        let tool = ItemStack::of(*key);
        let Some(first) = level.block_transform(&*host, player, event.hand, &tool, event.pos, event.hit) else { continue };
        let cost = usage * i64::from(first.durability.max(1));
        if held < cost {
            continue;
        }
        held -= cost;
        let farming = Farming { player, level, stack: event.stack, face: event.face, axe: i == 0 };
        farming.apply(host, event.pos, &first);
        for p in farm_area(event.pos, event.face, (diameter - 1) / 2, i == 0) {
            if p == event.pos {
                continue;
            }
            if held < cost {
                break;
            }
            let mut hit = event.hit;
            hit.point = std::array::from_fn(|a| hit.point[a] + f64::from(p[a] - event.pos[a]));
            let Some(next) = level.block_transform(&*host, player, event.hand, &tool, p, hit) else { continue };
            if next.state != first.state {
                continue;
            }
            held -= cost;
            farming.apply(host, p, &next);
            farming.bolt(host, event.pos, p);
        }
        if !creative {
            write_hand(host, player, event.hand, crate::energy_items::with_stored(event.stack, held));
        }
        return Some(InteractionResult::Success);
    }
    None
}

const BLOCK_CHANGE: &str = "minecraft:block_change";
const SHEAR: &str = "minecraft:shear";

/// The tick each player (by UUID) last farmed or trimmed: Java's client knows the click is spent
/// and never asks for the item's own use, Horizon's may.
static WORKED: std::sync::Mutex<BTreeMap<u128, i64>> = std::sync::Mutex::new(BTreeMap::new());

/// Whether a use at `now` is the same click as the work at `worked`: a held button clicks every
/// four ticks, and the second packet may come a tick late.
pub fn same_click(worked: Option<i64>, now: i64) -> bool {
    worked.is_some_and(|t| (0..=1).contains(&(now - t)))
}

fn game_time(host: &dyn mod_api::Host, player: PlayerRef) -> i64 {
    player.level(host).and_then(|l| l.game_time(host)).unwrap_or(0)
}

/// Whether [`farm`] or [`trim`] will take the click, as the client works it out from the rules the
/// server sent (`farm_rules.rs`), with the module on and the energy for it.
fn client_works(host: &dyn mod_api::Host, event: &mod_api::UseOnEvent<'_>, c: &Container) -> Option<InteractionResult> {
    let player = host.player(event.player)?;
    let level = player.level(host)?;
    let creative = player.is_creative(host).unwrap_or(false);
    let held = energy(event.stack);
    let farming = c.enabled("mekanism:farming_unit").is_some_and(|m| modules::FARMING[m.choice("farming_radius")] > 0);
    // A shield in the off hand is raised instead (`playerHasBlockingItemUseIntent`).
    let shield = event.hand == Hand::Main
        && !player.entity().is_shift_key_down(host).unwrap_or(false)
        && host.living(player.entity()).and_then(|l| l.hand_item(host, Hand::Off)).is_some_and(|s| s.item().id(host) == "minecraft:shield");
    let farms = || {
        (0..FARM_TOOLS.len()).any(|i| {
            crate::farm_rules::changes(host, level, event.pos, event.face, i).is_some_and(|wear| creative || held >= farm_usage(FARM_TOOLS[i]) * wear)
        })
    };
    let trims = || {
        c.enabled("mekanism:shearing_unit").is_some()
            && shear_cost(creative, held, shear_trim_usage()).is_some()
            && level.block(host, event.pos).is_some_and(|b| grows(&b.id(host).to_string(), level.block_property(host, event.pos, "age").as_deref()))
    };
    (farming && !shield && farms() || trims()).then_some(InteractionResult::Success)
}

/// Whether shears trim this block: the growing tip of a plant below its top age
/// (`GrowingPlantHeadBlock`, `ItemAbilities.SHEARS_TRIM`).
pub fn grows(block: &str, age: Option<&str>) -> bool {
    matches!(block, "minecraft:kelp" | "minecraft:cave_vines" | "minecraft:twisting_vines" | "minecraft:weeping_vines") && age.is_some_and(|a| a != "25")
}

/// Who farms, where, with what, and the face they clicked.
struct Farming<'a> {
    player: PlayerRef,
    level: LevelRef,
    stack: &'a ItemStack,
    face: [i32; 3],
    axe: bool,
}

impl Farming<'_> {
    /// `ModuleFarmingUnit.applyTransform`.
    fn apply(&self, host: &mut dyn ServerHost, pos: [i32; 3], cut: &BlockTransformPreview) {
        let level = self.level;
        let old = level.block_state(&*host, pos).and_then(|s| host.block_state_string(s)).unwrap_or_default();
        let _ = self.player.trigger_item_used_on_block(host, pos, self.stack);
        if let Some(table) = &cut.loot {
            let drops = level.roll_loot(host, table, centre(pos), Some(self.stack), Some(self.player.entity())).ok().flatten().unwrap_or_default();
            for stack in drops {
                pop_from_face(host, level, pos, self.face, stack);
            }
        }
        let _ = level.set_block(host, pos, cut.state, mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS);
        if !cut.sound.is_empty() {
            let _ = level.play_sound(host, &cut.sound, centre(pos), mod_api::SoundSource::Blocks, 1.0, 1.0);
        }
        self.changed(host, pos, cut, Some(cut.state));
        // The other half of a double copper chest turns with it.
        if let Some(other) = other_half(&old, pos) {
            let state = level.block_state(&*host, other);
            self.changed(host, other, cut, state);
            self.bolt(host, pos, other);
        }
    }

    /// The particles and the game event of a block changed.
    fn changed(&self, host: &mut dyn ServerHost, pos: [i32; 3], cut: &BlockTransformPreview, state: Option<BlockState>) {
        if let Some(id) = transform_event(&cut.particle) {
            self.level.level_event(host, id, pos, 0);
        }
        self.level.game_event(host, BLOCK_CHANGE, centre(pos), GameEventContext { source_entity: Some(self.player.entity()), affected_state: state });
    }

    fn bolt(&self, host: &mut dyn ServerHost, from: [i32; 3], to: [i32; 3]) {
        let at = |p| lightning_pos(p, self.face, self.axe);
        crate::lightning::send(host, self.level, crate::lightning::Preset::ToolAoe, at(from), at(to));
    }
}

/// `IToolAOEData.getLightningPos`: the middle of the clicked face for the axe, else just under the
/// block's top.
fn lightning_pos(pos: [i32; 3], face: [i32; 3], axe: bool) -> [f64; 3] {
    let c = centre(pos);
    if axe { std::array::from_fn(|a| c[a] + 0.5 * f64::from(face[a])) } else { [c[0], f64::from(pos[1]) + 0.94, c[2]] }
}

/// The level event of a transformation's particles (`TransformParticle`).
fn transform_event(particle: &str) -> Option<i32> {
    match particle.strip_prefix("minecraft:").unwrap_or(particle) {
        "wax_on" => Some(3003),
        "wax_off" => Some(3004),
        "scrape" => Some(3005),
        id => id.parse().ok(),
    }
}

/// A property of a state written as `block[key=value,...]`.
fn property<'a>(state: &'a str, key: &str) -> Option<&'a str> {
    let (_, all) = state.split_once('[')?;
    all.trim_end_matches(']').split(',').find_map(|p| p.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
}

/// `ChestBlock.getConnectedBlockPos` of a copper chest: where the other half of a double one is.
fn other_half(state: &str, pos: [i32; 3]) -> Option<[i32; 3]> {
    if !state.split('[').next()?.ends_with("copper_chest") {
        return None;
    }
    // The way clockwise of the facing.
    let (x, z) = match property(state, "facing")? {
        "north" => (1, 0),
        "east" => (0, 1),
        "south" => (-1, 0),
        "west" => (0, -1),
        _ => return None,
    };
    match property(state, "type")? {
        "left" => Some([pos[0] + x, pos[1], pos[2] + z]),
        "right" => Some([pos[0] - x, pos[1], pos[2] - z]),
        _ => None,
    }
}

/// Where `Block.popResourceFromFace` puts a drop off the clicked face, and its motion; `draw`
/// gives a random 0 to 1.
fn face_drop(pos: [i32; 3], face: [i32; 3], mut draw: impl FnMut() -> f64) -> ([f64; 3], [f64; 3]) {
    let at = std::array::from_fn(|a| {
        let off = if face[a] == 0 { draw() * 0.5 - 0.25 } else { f64::from(face[a]) * 0.625 };
        f64::from(pos[a]) + 0.5 + off - if a == 1 { 0.125 } else { 0.0 }
    });
    let motion = std::array::from_fn(|a| match (face[a], a) {
        (0, 1) => draw() * 0.1,
        (0, _) => draw() * 0.2 - 0.1,
        (f, 1) => f64::from(f) * 0.1 + 0.1,
        (f, _) => f64::from(f) * 0.1,
    });
    (at, motion)
}

/// `Block.popResourceFromFace`, unless the `block_drops` game rule is off.
fn pop_from_face(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], face: [i32; 3], stack: ItemStack) {
    let Some((at, motion)) = level.with_random(host, |r| face_drop(pos, face, || r.next_double())) else { return };
    if matches!(host.game_rule("minecraft:block_drops"), Ok(mod_api::GameRuleValue::Bool(false))) {
        return;
    }
    let _ = level.spawn_item_with_motion(host, at[0], at[1], at[2], stack, motion, 10);
}

fn write_hand(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand, stack: ItemStack) {
    if let Some(living) = host.living(player.entity()) {
        let _ = living.set_hand_item(host, hand, Some(stack));
    }
}

/// `use` with the teleportation unit: to the block looked at, when two blocks of air (or
/// liquid) stand on it and it is at least ~2 blocks away.
fn teleport(host: &mut dyn ServerHost, event: &mod_api::UseItemEvent<'_>, c: &Container) -> Option<InteractionResult> {
    let m = c.enabled("mekanism:teleportation_unit")?;
    let player = host.player(event.player)?;
    if same_click(WORKED.lock().unwrap().get(&player.uuid()).copied(), game_time(&*host, player)) {
        return None;
    }
    let level = player.level(&*host)?;
    let entity = player.entity();
    let hit = entity.pick_with_fluids(&*host, config::MEKATOOL_MAX_TELEPORT_REACH.get() as f64, false)?;
    if hit.miss && m.flag("teleportation_requires_block") {
        return None;
    }
    let pos = hit.block;
    let states = mod_api::HostBlockStates::block_states(&*host);
    let free = |p: [i32; 3]| {
        level.block_state(&*host, p).is_some_and(|s| {
            states.is_air(s).unwrap_or(false) || (states.replaceable(s).unwrap_or(false) && states.destroy_speed(s).unwrap_or(0.0) >= 100.0)
        })
    };
    if !free([pos[0], pos[1] + 1, pos[2]]) || !free([pos[0], pos[1] + 2, pos[2]]) {
        return None;
    }
    let here = entity.position(&*host)?;
    let d2 = (0..3).map(|a| (here[a] - f64::from(pos[a])).powi(2)).sum::<f64>();
    if d2 < 5.0 {
        return None;
    }
    let creative = player.is_creative(&*host).unwrap_or(false);
    let held = energy(event.stack);
    let needed = (config::MEKATOOL_ENERGY_USAGE_TELEPORT.get() as f64 * d2.sqrt()).ceil() as i64;
    if !creative && held < needed {
        return None;
    }
    let target = [f64::from(pos[0]) + 0.5, f64::from(pos[1]) + 1.5, f64::from(pos[2]) + 0.5];
    if !entity.teleport_to(host, target, None) {
        return None;
    }
    entity.reset_fall_distance(host);
    // `PacketPortalFX(pos.above())`: the two blocks the player now stands in.
    crate::portal_fx::send(host, level, [pos[0], pos[1] + 1, pos[2]], [0, 1, 0]);
    let _ = level.play_sound(host, "minecraft:entity.player.teleport", target, mod_api::SoundSource::Players, 1.0, 1.0);
    if !creative {
        write_hand(host, player, event.hand, crate::energy_items::with_stored(event.stack, held - needed));
    }
    Some(InteractionResult::Success)
}

/// The shear abilities the shearing unit grants (`ItemAbilities.DEFAULT_SHEARS_ACTIONS`).
pub const SHEAR_ACTIONS: [&str; 6] = ["shears_dig", "shears_harvest", "shears_remove_armor", "shears_carve", "shears_disarm", "shears_trim"];

/// `canPerformAction`: what the enabled modules let the tool do.
pub fn can_perform(c: &Container, energy: i64, ability: &str) -> Option<bool> {
    if c.enabled("mekanism:shearing_unit").is_some() && SHEAR_ACTIONS.contains(&ability) {
        let mode = excavation(c);
        let silk = if c.enabled("mekanism:silk_touch_unit").is_some() { silk_usage() } else { 0 };
        return Some(match ability {
            "shears_disarm" | "shears_dig" => mode != 0 && energy >= destroy_energy(usage(mode), 0.0) + silk,
            "shears_trim" => energy >= 1,
            _ => true,
        });
    }
    if c.enabled("mekanism:farming_unit").is_some() && ability == "shovel_douse" {
        return Some(true);
    }
    None
}

struct MekaTool;

#[mod_api::horizon_part]
impl mod_api::ItemPart for MekaTool {
    fn hurt_enemy(&self, host: &mut dyn ServerHost, event: &mut mod_api::HurtEnemyEvent<'_>) {
        let (bonus, cost) = modules::attack_bonus(&Container::of(event.stack), energy(event.stack));
        if bonus <= 0.0 || cost <= 0 {
            return;
        }
        let Some(player) = host.acting_player() else { return };
        let held = energy(event.stack);
        write_hand(host, player, Hand::Main, crate::energy_items::with_stored(event.stack, held - cost.min(held)));
    }

    /// Keeps the hit's damage in step with the energy held.
    fn inventory_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::InventoryTickEvent<'_>) {
        if !event.selected {
            return;
        }
        let want = Tag::List(modules::attribute_modifiers(Kind::Tool, &Container::of(event.stack), energy(event.stack)));
        if event.stack.get(&Raw("minecraft:attribute_modifiers")).as_ref() == Some(&want) {
            return;
        }
        let Some(player) = host.acting_player() else { return };
        let mut stack = event.stack.clone();
        let mut patch = mod_api::Compound::new();
        patch.insert("minecraft:attribute_modifiers".into(), want);
        if stack.apply_components(&patch).is_ok() {
            write_hand(host, player, Hand::Main, stack);
        }
    }

    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        teleport(host, event, &Container::of(event.stack))
    }

    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let c = Container::of(event.stack);
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return client_works(&*host, event, &c),
        };
        let done = farm(host, event, &c).or_else(|| trim(host, event, &c))?;
        if let Some(player) = host.player(event.player) {
            WORKED.lock().unwrap().insert(player.uuid(), game_time(&*host, player));
        }
        Some(done)
    }

    /// `ModuleDispenseBehavior` with the shearing unit (`onDispense`): shears a full hive in front
    /// or cuts something's leads for free, or shears the first mob for 1 J; with nothing to shear
    /// the tool stays in the dispenser.
    fn dispense_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::DispenseItemEvent<'_>) -> Option<mod_api::Dispensed> {
        let c = Container::of(event.stack);
        c.enabled("mekanism:shearing_unit")?;
        let level = host.level(event.dimension)?;
        let d = event.facing.normal();
        let front = [event.pos[0] + d[0], event.pos[1] + d[1], event.pos[2] + d[2]];
        if shear_hive(host, level, front, event.stack) {
            return Some((Some(event.stack.clone()), 1000));
        }
        let min = front.map(f64::from);
        let max = min.map(|v| v + 1.0);
        let held = energy(event.stack);
        let cost = shear_cost(false, held, shear_entity_usage());
        // `Leashable.leashableLeashedTo` looks this far for what something holds.
        let near = level.entities_in(&*host, min.map(|v| v - 16.0), max.map(|v| v + 16.0)).unwrap_or_default();
        if cut_leads(host, level, LeashHolder::Knot(front), centre(front), &near) {
            return Some((Some(event.stack.clone()), 1000));
        }
        for e in level.entities_in(&*host, min, max).unwrap_or_default() {
            let at = e.position(&*host).unwrap_or(centre(front));
            if cut_leads(host, level, LeashHolder::Entity(e), at, &near) {
                return Some((Some(event.stack.clone()), 1000));
            }
            if let Some(cost) = cost
                && host.mob(e).is_some_and(|m| m.shear(host))
            {
                e.game_event(host, SHEAR);
                return Some((Some(crate::energy_items::with_stored(event.stack, held - cost)), 1000));
            }
        }
        Some((Some(event.stack.clone()), 1001))
    }

    fn can_perform_action(&self, _: &dyn mod_api::Host, event: &mut mod_api::CanPerformActionEvent<'_>) {
        if let Some(can) = can_perform(&Container::of(event.stack), energy(event.stack), event.ability) {
            event.can_perform = can;
        }
    }
}

/// The mode key with the tool in a hand (`changeMode`). True when the tool was there. Its
/// modules always tell on the action bar (`Module.displayModeChange`).
pub fn change_mode(host: &mut dyn ServerHost, player: PlayerRef, step: crate::status_overlay::Step) -> bool {
    let Some(living) = host.living(player.entity()) else { return false };
    let Some(stack) = living.hand_item(&*host, step.hand) else { return false };
    if !is_tool(&stack) {
        return false;
    }
    let mut c = Container::of(&stack);
    let msgs = modules::change_mode(&mut c, step.shift());
    if msgs.is_empty() {
        return true;
    }
    let _ = living.set_hand_item(host, step.hand, Some(modules::rewrite(&stack, &c)));
    for json in msgs.into_iter().filter(|_| !step.quiet) {
        crate::configurator::actionbar(host, player, &json);
    }
    true
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let key = r.item_key(Kind::Tool.item_id());
    r.item_part(key, MekaTool);
    let _ = FARM_KEYS.set(FARM_TOOLS.iter().map(|id| r.item_key(id)).collect());
}


/// What a shearing use costs: nothing in creative, else `usage` when the tool holds it.
pub fn shear_cost(creative: bool, held: i64, usage: i64) -> Option<i64> {
    if creative {
        Some(0)
    } else if held >= usage {
        Some(usage)
    } else {
        None
    }
}

/// `ShearsDispenseItemBehavior.tryShearBeehive`: a full hive or nest gives its honeycomb
/// and lets its bees out.
pub(crate) fn shear_hive(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], tool: &ItemStack) -> bool {
    let Some(state) = level.block_state(&*host, pos) else { return false };
    if host.block_in_tag(state.block(), "minecraft:beehives") != Some(true) {
        return false;
    }
    let Some(text) = host.block_state_string(state) else { return false };
    if property(&text, "honey_level") != Some("5") {
        return false;
    }
    let Some(empty) = host.block_state_id(&text.replace("honey_level=5", "honey_level=0")) else { return false };
    let _ = level.play_sound(host, "minecraft:block.beehive.shear", centre(pos), mod_api::SoundSource::Blocks, 1.0, 1.0);
    for stack in level.roll_loot(host, "minecraft:harvest/beehive", centre(pos), Some(tool), None).ok().flatten().unwrap_or_default() {
        let _ = level.pop_resource(host, pos, stack);
    }
    let _ = level.set_block(host, pos, empty, mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS);
    free_bees(host, level, pos);
    level.game_event(host, SHEAR, centre(pos), GameEventContext::default());
    true
}

/// `BeehiveBlock.releaseBeesAndResetHoneyLevel` with `BEE_RELEASED`: every bee inside has done its
/// time, so the hive's own tick lets it out where there is room. None at night or in the rain.
fn free_bees(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    if level.environment_value(&*host, "minecraft:gameplay/bees_stay_in_hive", centre(pos)) == Some(mod_api::EnvironmentValue::Bool(true)) {
        return;
    }
    let Some(entity) = host.block_entity(level, pos) else { return };
    let Some(mut data) = entity.data(&*host) else { return };
    if time_served(&mut data) {
        let _ = entity.replace(host, data);
    }
}

/// Ends the time of every bee in a hive's `data`. False when it holds none.
fn time_served(data: &mut mod_api::Compound) -> bool {
    let Some(Tag::List(bees)) = data.get_mut(&"bees".into()) else { return false };
    let mut any = false;
    for bee in bees.iter_mut() {
        if let Tag::Compound(bee) = bee {
            let least = match bee.get(&"min_ticks_in_hive".into()) {
                Some(Tag::Int(n)) => *n,
                _ => 0,
            };
            bee.insert("ticks_in_hive".into(), Tag::Int(least.saturating_add(1)));
            any = true;
        }
    }
    any
}

/// `Entity.shearOffAllLeashConnections`: drops the leads `holder`, at `at`, is on or holds, those
/// of the entities in `near`. True when there was one.
fn cut_leads(host: &mut dyn ServerHost, level: LevelRef, holder: LeashHolder, at: [f64; 3], near: &[EntityRef]) -> bool {
    let mut cut = false;
    for e in near {
        let Some(held_by) = e.leash_holder(&*host).filter(|h| *h != LeashHolder::Unleashed) else { continue };
        if held_by == holder || holder == LeashHolder::Entity(*e) {
            cut |= e.detach_leash(host, true);
        }
    }
    if cut {
        level.game_event(host, SHEAR, at, GameEventContext::default());
        let _ = level.play_sound(host, "minecraft:item.shears.snip", at, mod_api::SoundSource::Neutral, 1.0, 1.0);
    }
    cut
}

/// `ModuleShearingUnit.onItemUse`: stops the tip of a growing plant (kelp and the vines) for 1 J.
fn trim(host: &mut dyn ServerHost, event: &mod_api::UseOnEvent<'_>, c: &Container) -> Option<InteractionResult> {
    c.enabled("mekanism:shearing_unit")?;
    let player = host.player(event.player)?;
    let level = player.level(&*host)?;
    // `GrowingPlantHeadBlock.getMaxAgeState`.
    let old = level.block_state(&*host, event.pos).and_then(|s| host.block_state_string(s))?;
    if !grows(old.split('[').next()?, property(&old, "age")) {
        return None;
    }
    let cut = crate::flame::with_property(&old, "age", "25").and_then(|t| host.block_state_id(&t))?;
    let held = energy(event.stack);
    let creative = player.is_creative(&*host).unwrap_or(false);
    let cost = shear_cost(creative, held, shear_trim_usage())?;
    let flags = mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS;
    let _ = player.trigger_item_used_on_block(host, event.pos, event.stack);
    if level.set_block(host, event.pos, cut, flags) != Ok(true) {
        return None;
    }
    let _ = level.play_sound(host, "minecraft:block.growing_plant.crop", centre(event.pos), mod_api::SoundSource::Blocks, 1.0, 1.0);
    level.game_event(host, BLOCK_CHANGE, centre(event.pos), GameEventContext { source_entity: Some(player.entity()), affected_state: Some(cut) });
    if cost > 0 {
        write_hand(host, player, event.hand, crate::energy_items::with_stored(event.stack, held - cost));
    }
    Some(InteractionResult::Success)
}

/// `player_shear_entity` (`ModuleShearingUnit.onInteract`): shearing a mob with the tool costs
/// 1 J, and without it the mob isn't sheared.
pub fn shearing_entity(host: &mut dyn ServerHost, event: &mut mod_api::PlayerShearEntityEvent<'_>) {
    let Some(player) = host.player(event.player) else { return };
    let Some(living) = host.living(player.entity()) else { return };
    let hand = if event.off_hand { Hand::Off } else { Hand::Main };
    let Some(stack) = living.hand_item(&*host, hand).filter(is_tool) else { return };
    if Container::of(&stack).enabled("mekanism:shearing_unit").is_none() {
        return;
    }
    let held = energy(&stack);
    match shear_cost(player.is_creative(&*host).unwrap_or(false), held, shear_entity_usage()) {
        None => event.cancelled = true,
        Some(0) => {}
        Some(cost) => {
            let _ = living.set_hand_item(host, hand, Some(crate::energy_items::with_stored(&stack, held - cost)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(mods: &[(&str, u8)]) -> Container {
        let mut c = Container::default();
        for (id, n) in mods {
            c.install(Kind::Tool, id, *n);
        }
        c
    }

    #[test]
    fn a_blast_goes_at_the_hardest_blocks_speed() {
        assert_eq!(hardest_scale(1.5, &[1.5, 3.0, 0.5]), 0.5);
        assert_eq!(hardest_scale(3.0, &[1.5, 0.5]), 1.0);
        assert_eq!(hardest_scale(0.0, &[]), 1.0);
    }

    #[test]
    fn a_click_that_worked_does_not_teleport() {
        assert!(same_click(Some(100), 100) && same_click(Some(100), 101));
        assert!(!same_click(Some(100), 104) && !same_click(None, 0) && !same_click(Some(100), 5));
    }

    #[test]
    fn an_outline_follows_the_option_and_the_lid() {
        assert!(high_contrast("fov:0.0\nhighContrastBlockOutline:true\n") && !high_contrast("highContrastBlockOutline:false") && !high_contrast(""));
        assert_eq!(strokes(false).len(), 1);
        assert_eq!(strokes(true)[0], (0xFF00_0000, Some(7.0)));
        assert_eq!(lid_box([0.0, 1.0, 0.0], 0.25), [0.0, 0.0, 0.0, 1.0, 1.25, 1.0]);
        assert_eq!(lid_box([-1.0, 0.0, 0.0], 0.5), [-0.5, 0.0, 0.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn shears_trim_the_tips_of_growing_plants() {
        assert!(grows("minecraft:kelp", Some("3")) && grows("minecraft:cave_vines", Some("0")));
        assert!(!grows("minecraft:kelp", Some("25")), "already stopped");
        assert!(!grows("minecraft:kelp_plant", None) && !grows("minecraft:wheat", Some("3")));
        assert_eq!(crate::flame::with_property("minecraft:cave_vines[age=3,berries=true]", "age", "25").as_deref(), Some("minecraft:cave_vines[age=25,berries=true]"));
    }

    #[test]
    fn the_farm_tools_are_those_the_client_has_rules_for() {
        for (tool, kind) in FARM_TOOLS.iter().zip(crate::farm_rules::TOOLS) {
            assert!(tool.ends_with(&format!("_{kind}")), "{tool}");
        }
    }

    #[test]
    fn a_sheared_hives_bees_have_done_their_time() {
        let bee = |least: i32| Tag::Compound([("ticks_in_hive".into(), Tag::Int(3)), ("min_ticks_in_hive".into(), Tag::Int(least))].into_iter().collect());
        let mut data: mod_api::Compound = [("bees".into(), Tag::List(vec![bee(600), bee(2400)]))].into_iter().collect();
        assert!(time_served(&mut data));
        let Some(Tag::List(bees)) = data.get(&"bees".into()) else { panic!("no bees") };
        let ticks: Vec<_> = bees.iter().map(|b| if let Tag::Compound(b) = b { b.get(&"ticks_in_hive".into()).cloned() } else { None }).collect();
        assert_eq!(ticks, [Some(Tag::Int(601)), Some(Tag::Int(2401))]);
        assert!(!time_served(&mut mod_api::Compound::new()));
    }

    #[test]
    fn speed_follows_the_excavation_mode_and_energy() {
        let plain = tool(&[]);
        assert_eq!(destroy_speed(&plain, 100, 1.5), 4.0);
        assert_eq!(destroy_speed(&plain, 0, 1.5), 0.0);
        let mut fast = tool(&[("mekanism:excavation_escalation_unit", 4)]);
        assert_eq!(destroy_speed(&fast, 100, 1.5), 16.0, "normal by default");
        for _ in 0..3 {
            fast.cycle("mekanism:excavation_escalation_unit", "efficiency", 1);
        }
        assert_eq!(excavation(&fast), 5);
        assert_eq!(destroy_speed(&fast, 100, 1.5), 128.0);
        // Extreme needs 15 J; with 3 it digs at the base speed scaled.
        assert!((destroy_speed(&fast, 3, 1.5) - 4.0 * 3.0 / 15.0).abs() < 1e-6);
        let silk = tool(&[("mekanism:silk_touch_unit", 1)]);
        assert_eq!(destroy_speed(&silk, 9, 1.5), 0.0, "silk touch needs 10 J first");
        assert_eq!(destroy_speed(&silk, 11, 1.5), 4.0);
    }

    #[test]
    fn bamboo_and_flowers_stand_off_their_place() {
        assert_eq!(state_offset("minecraft:stone", [5, 60, 9]), [0.0; 3]);
        assert_eq!(state_offset("minecraft:bamboo", [0, 60, 0]), [-0.25, 0.0, -0.25]);
        for x in 0..50 {
            let [a, y, b] = state_offset("minecraft:pointed_dripstone", [x, 1, 7 - x]);
            assert!(a.abs() <= 0.125 && y == 0.0 && b.abs() <= 0.125);
            assert_eq!(state_offset("minecraft:poppy", [x, 1, 3]), state_offset("minecraft:poppy", [x, 90, 3]));
        }
        assert!((0..50).any(|x| state_offset("minecraft:bamboo", [x, 0, 0]) != [-0.25, 0.0, -0.25]));
    }

    #[test]
    fn shapes_outline_their_union() {
        let cube = shape_edges(&[[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]]);
        assert_eq!(cube.len(), 12);
        assert!(cube.contains(&([0.0, 0.0, 0.0], [1.0, 0.0, 0.0])));
        // Two halves side by side are one cube, their seam no edge.
        let halves = shape_edges(&[[0.0, 0.0, 0.0, 1.0, 0.5, 1.0], [0.0, 0.5, 0.0, 1.0, 1.0, 1.0]]);
        assert_eq!(halves, cube);
        // Stairs: an L's 6 corners, twice, and an edge along from each.
        let stairs = [[0.0, 0.0, 0.0, 1.0, 0.5, 1.0], [0.0, 0.5, 0.5, 1.0, 1.0, 1.0]];
        assert_eq!(shape_edges(&stairs).len(), 18);
        assert!(shape_edges(&[]).is_empty());
        assert_eq!(outline_bounds(&stairs), Some([0.0, 0.0, 0.0, 1.0, 1.0, 1.0]));
        assert_eq!(outline_bounds(&[]), None);
        assert_eq!((outline_width(0), outline_width(1920), outline_width(3840)), (2.5, 2.5, 5.0));
    }

    #[test]
    fn the_border_keeps_blocks_in() {
        let border = Some([-8.0, -8.0, 8.0, 8.0]);
        assert!(within(border, [-8, 0, 7]) && within(None, [100, 0, 0]));
        assert!(!within(border, [8, 0, 0]) && !within(border, [0, 0, -9]));
    }

    #[test]
    fn shearing_costs_a_joule_outside_creative() {
        assert_eq!(shear_cost(false, 5, shear_entity_usage()), Some(1));
        assert_eq!(shear_cost(false, 0, shear_entity_usage()), None);
        assert_eq!(shear_cost(true, 0, shear_trim_usage()), Some(0));
    }

    #[test]
    fn blast_planes_follow_the_face() {
        assert_eq!(blast_plane([0, 0, 0], BlockFace::Up, 1).len(), 9);
        let side = blast_plane([0, 10, 0], BlockFace::North, 1);
        assert_eq!(side.len(), 9);
        assert!(side.contains(&[0, 9, 0]) && side.contains(&[1, 11, 0]) && !side.contains(&[0, 12, 0]));
        assert_eq!(blast_plane([0, 0, 0], BlockFace::East, 2).len(), 25);
    }

    #[test]
    fn rays_enter_by_the_near_face() {
        let (lo, hi) = ([0.0; 3], [1.0; 3]);
        assert_eq!(entry_face([0.5, 3.0, 0.5], [0.0, -1.0, 0.0], lo, hi), Some(BlockFace::Up));
        assert_eq!(entry_face([-2.0, 0.5, 0.5], [1.0, 0.0, 0.0], lo, hi), Some(BlockFace::West));
        assert_eq!(entry_face([0.5, 0.5, 3.0], [0.0, 0.0, -1.0], lo, hi), Some(BlockFace::South));
        assert_eq!(entry_face([5.0, 5.0, 5.0], [1.0, 0.0, 0.0], lo, hi), None);
        assert_eq!(entry_face([0.5; 3], [1.0, 0.0, 0.0], lo, hi), None, "from inside");
        // Down at a slab from the side: a full block would be entered by its west face.
        let (eye, dir) = ([-1.0, 1.5, 0.5], [1.0, -0.6, 0.0]);
        assert_eq!(entry_face(eye, dir, lo, hi), Some(BlockFace::West));
        assert_eq!(entry_face(eye, dir, lo, [1.0, 0.5, 1.0]), Some(BlockFace::Up));
    }

    #[test]
    fn veins_follow_ores_and_extended_range() {
        // A line of ore along x from 0 to 9, stone elsewhere.
        let ore_at = |p: [i32; 3]| p[1] == 0 && p[2] == 0 && (0..10).contains(&p[0]);
        let same = |a: [i32; 3], b: [i32; 3]| ore_at(a) == ore_at(b) && (ore_at(b) || (b[1] == 0 && b[2] == 0));
        let (found, links) = vein(&[[0, 0, 0]], 1, 0, same, ore_at);
        assert_eq!(found.len(), 10);
        assert_eq!(found.last().unwrap(), &([9, 0, 0], 9));
        assert_eq!(links.len(), 9);
        assert_eq!(links[1], ([1, 0, 0], [2, 0, 0]));
        // Not ore and not extended: only the block itself.
        let (found, links) = vein(&[[-5, 0, 0]], 1, 0, |_, _| true, |_| false);
        assert_eq!((found, links), (vec![([-5, 0, 0], 0)], vec![]));
        // Extended 1: the 26 neighbours too.
        assert_eq!(vein(&[[0, 0, 0]], 1, 1, |_, _| true, |_| false).0.len(), 27);
        // Capped at initial + 128 per kind.
        assert_eq!(vein(&[[0, 0, 0]], 1, 0, |_, _| true, |_| true).0.len(), 129);
        assert_eq!(vein_energy(5, 1.5, 2, false), 10);
        assert_eq!(vein_energy(5, 1.5, 4, true), 20);
    }

    #[test]
    fn modules_grant_their_abilities() {
        let c = tool(&[("mekanism:shearing_unit", 1)]);
        assert_eq!(can_perform(&c, 100, "shears_harvest"), Some(true));
        assert_eq!(can_perform(&c, 0, "shears_dig"), Some(false));
        assert_eq!(can_perform(&c, 100, "sword_sweep"), None);
        assert_eq!(can_perform(&tool(&[("mekanism:farming_unit", 1)]), 0, "shovel_douse"), Some(true));
        assert_eq!(can_perform(&tool(&[]), 100, "shears_harvest"), None);
    }

    #[test]
    fn farming_squares() {
        assert_eq!(farm_area([0, 0, 0], [0, 1, 0], 1, false).len(), 9);
        let axe = farm_area([0, 0, 0], [1, 0, 0], 1, true);
        assert!(axe.iter().all(|p| p[0] == 0) && axe.len() == 9);
    }

    #[test]
    fn double_copper_chests_have_another_half() {
        let chest = |facing: &str, kind: &str| other_half(&format!("minecraft:waxed_copper_chest[facing={facing},type={kind},waterlogged=false]"), [0, 5, 0]);
        assert_eq!(chest("north", "left"), Some([1, 5, 0]));
        assert_eq!(chest("north", "right"), Some([-1, 5, 0]));
        assert_eq!(chest("east", "left"), Some([0, 5, 1]));
        assert_eq!(chest("west", "right"), Some([0, 5, 1]));
        assert_eq!(chest("south", "single"), None);
        assert_eq!(other_half("minecraft:chest[facing=north,type=left]", [0, 5, 0]), None);
        assert_eq!(property("minecraft:beehive[facing=north,honey_level=5]", "honey_level"), Some("5"));
        assert_eq!(property("minecraft:stone", "honey_level"), None);
    }

    #[test]
    fn farming_effects_follow_the_tool_and_face() {
        assert_eq!(lightning_pos([1, 2, 3], [0, 0, -1], true), [1.5, 2.5, 3.0]);
        assert_eq!(lightning_pos([1, 0, 3], [0, 1, 0], false), [1.5, 0.94, 3.5]);
        assert_eq!((transform_event("wax_off"), transform_event("minecraft:scrape"), transform_event("none")), (Some(3004), Some(3005), None));
        let (at, motion) = face_drop([0, 0, 0], [1, 0, 0], || 0.5);
        assert_eq!(at, [1.125, 0.375, 0.5]);
        assert_eq!(motion, [0.1, 0.05, 0.0]);
    }

    #[test]
    fn mode_change_messages_translate() {
        let j = modules::mode_change_json("efficiency", "16");
        assert!(j.contains("module.mekanism.efficiency") && j.contains("\"text\":\"16\""));
        let j = modules::mode_change_json("jetpack_mode", "#jetpack.mekanism.hover");
        assert!(j.contains("\"translate\":\"jetpack.mekanism.hover\""));
    }
}
