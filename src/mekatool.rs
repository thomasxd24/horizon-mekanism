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
//! Adapted: shearing a mob costs no energy (vanilla's shears path does the shearing); farming
//! uses the game's own tool transformations, so blocks a hoe, shovel or axe turn the same way.

use crate::modules::{self, Container, Kind, EFFICIENCY};
use mod_api::{BlockFace, Hand, HostSide, InteractionResult, ItemStack, PlayerBreakSpeedEvent, PlayerRef, ServerHost, Tag};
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

/// `ModuleVeinMiningUnit.findPositions`: breadth first from `initial` through the 26 neighbours
/// of the same block, expanding from ores always and from others while within `extended`
/// distance, up to `initial + 128 per kind` blocks. `same(a, b)` says whether `b` holds the block
/// at `a`; `ore(p)` whether the block at `p` is an ore.
pub fn vein(initial: &[[i32; 3]], kinds: usize, extended: u32, mut same: impl FnMut([i32; 3], [i32; 3]) -> bool, mut ore: impl FnMut([i32; 3]) -> bool) -> Vec<([i32; 3], u32)> {
    let max = initial.len() + vein_count() * kinds;
    let mut found: Vec<([i32; 3], u32)> = Vec::new();
    let mut seen: BTreeSet<[i32; 3]> = initial.iter().copied().collect();
    let mut layer: Vec<[i32; 3]> = initial.to_vec();
    let mut dist = 0u32;
    while !layer.is_empty() {
        let mut next = Vec::new();
        for p in layer {
            found.push((p, dist));
            if found.len() >= max {
                return found;
            }
            if ore(p) || extended > dist {
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        for dz in -1..=1 {
                            let q = [p[0] + dx, p[1] + dy, p[2] + dz];
                            if !seen.contains(&q) && same(p, q) {
                                seen.insert(q);
                                next.push(q);
                            }
                        }
                    }
                }
            }
        }
        layer = next;
        dist += 1;
    }
    found
}

/// The bolts Mekanism draws over a vein (`PacketLightningRender`, `TOOL_AOE`): from each block
/// found past the first layer back to a touching block one step nearer the start.
pub fn bolts(found: &[([i32; 3], u32)]) -> Vec<([i32; 3], [i32; 3])> {
    let touching = |a: [i32; 3], b: [i32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() <= 1);
    found
        .iter()
        .filter(|(_, d)| *d > 0)
        .filter_map(|&(p, d)| found.iter().find(|&&(q, e)| e + 1 == d && touching(p, q)).map(|&(q, _)| (q, p)))
        .collect()
}

/// At most this many bolts are drawn for one use.
const MAX_BOLTS: usize = 128;

/// Draws bolts between block centres (or the given points) as electric sparks along each
/// (Mekanism: its own lightning renderer).
pub fn draw_bolts(host: &mut dyn ServerHost, links: &[([f64; 3], [f64; 3])]) {
    let dim = host.dimension().to_owned();
    for (a, b) in links.iter().take(MAX_BOLTS) {
        let mid: [f64; 3] = std::array::from_fn(|i| (a[i] + b[i]) / 2.0);
        let spread: [f64; 3] = std::array::from_fn(|i| (b[i] - a[i]).abs() / 4.0);
        let _ = host.commands().run_command(&format!(
            "execute in {dim} run particle minecraft:electric_spark {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} 0 4 force",
            mid[0], mid[1], mid[2], spread[0], spread[1], spread[2]
        ));
    }
}

fn centre(p: [i32; 3]) -> [f64; 3] {
    p.map(|v| f64::from(v) + 0.5)
}

/// The face of block `pos` a ray from `eye` along `dir` enters by (`getTargetSide`).
pub fn entry_face(eye: [f64; 3], dir: [f64; 3], pos: [i32; 3]) -> Option<BlockFace> {
    let mut t_enter = f64::NEG_INFINITY;
    let mut face = None;
    let mut t_exit = f64::INFINITY;
    for a in 0..3 {
        let lo = f64::from(pos[a]);
        let hi = lo + 1.0;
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
    if t_enter > t_exit || t_exit < 0.0 { None } else { face }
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
    event.new_speed = event.original_speed * destroy_speed(&Container::of(&stack), energy(&stack), hardness);
}

/// `mineBlock`: a block broken with the tool costs its energy, then the blasting and vein mining
/// units break the rest.
pub fn destroyed(host: &mut dyn ServerHost, pos: [i32; 3], hardness: f32, roll: f64) {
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
        if mode != 1 || roll < config::MEKATOOL_SLOW_ENERGY_CHANCE.get() {
            held -= required.min(held);
        }
    }
    let base = usage(mode);
    if !creative && held >= destroy_energy(base, hardness) + silk {
        held = area(host, player, pos, &c, base, silk, held, roll);
    }
    if !creative
        && let Some(now) = living.hand_item(&*host, Hand::Main).filter(is_tool) {
            let _ = living.set_hand_item(host, Hand::Main, Some(crate::energy_items::with_stored(&now, held)));
        }
}

/// `IBlastingItem.canBlastBlock`: not air, not a liquid, not a bounding block, breakable.
pub fn blastable(host: &dyn mod_api::Host, level: mod_api::LevelRef, p: [i32; 3]) -> bool {
    let states = mod_api::HostBlockStates::block_states(host);
    let Some(state) = level.block_state(host, p) else { return false };
    let air = states.is_air(state).unwrap_or(true);
    let hard = states.destroy_speed(state).unwrap_or(-1.0);
    let liquid = hard >= 100.0 && states.replaceable(state).unwrap_or(false);
    let bounding = state.block().id(host) == "mekanism:bounding_block";
    !air && !liquid && !bounding && hard > 0.0
}

/// `ItemMekaTool.getBlastedBlocks`: the blocks a blast from `pos` takes with the held tool's
/// enabled blasting unit (none while sneaking or at radius 0), the aimed block first.
pub fn blasted_blocks(host: &dyn mod_api::Host, entity: mod_api::EntityRef, stack: &ItemStack, pos: [i32; 3]) -> Vec<[i32; 3]> {
    if !is_tool(stack) || entity.is_shift_key_down(host).unwrap_or(false) {
        return Vec::new();
    }
    let c = Container::of(stack);
    let Some(m) = c.enabled("mekanism:blasting_unit") else { return Vec::new() };
    let r = modules::BLAST_RADIUS[m.choice("blast_radius")];
    let (Some(level), Some(eye), Some(rot)) = (entity.level(host), entity.eye_position(host), entity.rotation(host)) else { return Vec::new() };
    if r <= 0 || !blastable(host, level, pos) {
        return Vec::new();
    }
    let Some(face) = entry_face(eye, view(rot), pos) else { return Vec::new() };
    let mut out = vec![pos];
    out.extend(blast_plane(pos, face, r).into_iter().filter(|p| *p != pos && blastable(host, level, *p)));
    out
}

/// The block the local player's crosshair outlines, and when (`block_highlight`).
static HIGHLIGHT: std::sync::Mutex<Option<([i32; 3], std::time::Instant)>> = std::sync::Mutex::new(None);

/// `block_highlight`: notes the aimed block for [`outline_area`].
pub fn highlighted(pos: [i32; 3]) {
    *HIGHLIGHT.lock().unwrap() = Some((pos, std::time::Instant::now()));
}

/// `RenderTickHandler.onBlockHover`: the outline of every other block a blast from the aimed
/// block takes, drawn as vanilla's block outline (black, 40%).
pub fn outline_area(host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderLevelStageEvent<'_>) {
    if event.stage != mod_api::RenderLevelStage::AfterTranslucentBlocks {
        return;
    }
    let Some((pos, at)) = *HIGHLIGHT.lock().unwrap() else { return };
    if at.elapsed() > std::time::Duration::from_millis(100) {
        return;
    }
    let Some(player) = host.local_player() else { return };
    let Some(living) = host.living(player.entity()) else { return };
    let Some(stack) = living.hand_item(host, Hand::Main) else { return };
    let blocks = blasted_blocks(host, player.entity(), &stack, pos);
    let mut lines = Vec::new();
    for p in blocks.iter().filter(|p| **p != pos) {
        let [x, y, z] = p.map(f64::from);
        let c = |i: usize| [x + (i & 1) as f64, y + ((i >> 1) & 1) as f64, z + ((i >> 2) & 1) as f64];
        for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
            lines.push(mod_api::WorldLine::new(c(a), c(b), 0x66_00_00_00, 2.0, mod_api::WorldDepth::Tested));
        }
    }
    if !lines.is_empty() {
        let _ = event.draw.lines(&lines);
    }
}

/// The extra blocks of a blast or vein: breaks what the energy pays for, returns what is left.
#[allow(clippy::too_many_arguments)]
fn area(host: &mut dyn ServerHost, player: PlayerRef, pos: [i32; 3], c: &Container, base: i64, silk: i64, held: i64, roll: f64) -> i64 {
    let Some(level) = player.entity().level(&*host) else { return held };
    let mut blocks: Vec<[i32; 3]> = Vec::new();
    let sneaking = player.entity().is_shift_key_down(&*host).unwrap_or(false);
    if let Some(m) = c.enabled("mekanism:blasting_unit").filter(|_| !sneaking) {
        let r = modules::BLAST_RADIUS[m.choice("blast_radius")];
        let eye = player.entity().eye_position(&*host);
        let rot = player.entity().rotation(&*host);
        if r > 0
            && let (Some(eye), Some(rot)) = (eye, rot)
            && let Some(face) = entry_face(eye, view(rot), pos)
        {
            // The mined block is air now; it was blastable to be mined.
            blocks.push(pos);
            blocks.extend(blast_plane(pos, face, r).into_iter().filter(|p| *p != pos && blastable(&*host, level, *p)));
        }
    }
    let vein_unit = c.enabled("mekanism:vein_mining_unit");
    if blocks.is_empty() && vein_unit.is_none() {
        return held;
    }
    // The mined block is gone: vein mining follows the block noted when the break started.
    let mined = LAST_MINED.lock().unwrap().take().filter(|(_, at)| *at == pos).map(|(k, _)| k);
    // `canVeinBlock`: a bounding block starts no vein.
    if blocks.is_empty() && mined.is_some_and(|k| host.block_key("mekanism:bounding_block") == Some(k)) {
        return held;
    }
    let found: Vec<([i32; 3], u32)> = match vein_unit {
        Some(m) => {
            let extended = if config::MEKATOOL_EXTENDED_MINING.get() && m.flag("extended_mode") { modules::MINING_RANGE[m.choice("mining_range")] as u32 } else { 0 };
            let start = if blocks.is_empty() { vec![pos] } else { blocks.clone() };
            let mut kind_at: BTreeMap<[i32; 3], Option<mod_api::BlockKey>> = BTreeMap::new();
            let mut kind = |p: [i32; 3]| -> Option<mod_api::BlockKey> {
                if p == pos {
                    return mined;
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
            let kind = std::cell::RefCell::new(kind);
            vein(
                &start,
                kinds.len().max(1),
                extended,
                |a, b| {
                    let mut k = kind.borrow_mut();
                    let ka = k(a);
                    ka.is_some() && k(b) == ka
                },
                |p| kind.borrow_mut()(p).is_some_and(|k| ores.contains(&k)),
            )
        }
        None => blocks.iter().map(|p| (*p, 0)).collect(),
    };
    if vein_unit.is_some() {
        let links: Vec<_> = bolts(&found).into_iter().map(|(a, b)| (centre(a), centre(b))).collect();
        draw_bolts(host, &links);
    }
    let slow = excavation(c) == 1;
    break_found(host, player, level, pos, found, base, silk, held, |i| !slow || mod_roll(roll, i) < config::MEKATOOL_SLOW_ENERGY_CHANCE.get())
}

/// `ItemAtomicDisassembler.mineBlock`'s vein mining: with an ore mined, the same ores joined to it
/// break too, for `held` joules; returns what is left.
pub fn disassembler_vein(host: &mut dyn ServerHost, player: PlayerRef, pos: [i32; 3], base: i64, held: i64) -> i64 {
    let mined = LAST_MINED.lock().unwrap().take().filter(|(_, at)| *at == pos).map(|(k, _)| k);
    let Some(mined) = mined.filter(|k| host.block_in_tag(*k, ORE_TAG).unwrap_or(false)) else { return held };
    let Some(level) = player.entity().level(&*host) else { return held };
    let found = vein(&[pos], 1, 0, |_, q| level.block_state(&*host, q).is_some_and(|s| s.block() == mined), |_| true);
    let links: Vec<_> = bolts(&found).into_iter().map(|(a, b)| (centre(a), centre(b))).collect();
    draw_bolts(host, &links);
    break_found(host, player, level, pos, found, base, 0, held, |_| true)
}

/// `MekanismUtils.veinMineArea`: breaks the blocks found but the mined one, each for `silk` plus,
/// when `pays`, its energy; returns what is left.
#[allow(clippy::too_many_arguments)]
fn break_found(host: &mut dyn ServerHost, player: PlayerRef, level: mod_api::LevelRef, pos: [i32; 3], found: Vec<([i32; 3], u32)>, base: i64, silk: i64, mut held: i64, pays: impl Fn(usize) -> bool) -> i64 {
    BREAKING.store(true, Ordering::Relaxed);
    for (i, (p, dist)) in found.into_iter().enumerate() {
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
        let total = silk + if pays(i) { cost } else { 0 };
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

fn mod_roll(roll: f64, i: usize) -> f64 {
    ((roll * 1_000.0 + i as f64 * 0.618_033_988_75) % 1.0).abs()
}

/// The block the player last started breaking with the tool (`break_block`), so vein mining
/// knows what the mined block was once it is gone.
static LAST_MINED: std::sync::Mutex<Option<(mod_api::BlockKey, [i32; 3])>> = std::sync::Mutex::new(None);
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
    *LAST_MINED.lock().unwrap() = level.block_state(&*host, pos).map(|s| (s.block(), pos));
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
        let flags = mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS;
        let at = |p: [i32; 3]| [f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.5, f64::from(p[2]) + 0.5];
        if level.set_block(host, event.pos, first.state, flags) != Ok(true) {
            return None;
        }
        held -= cost;
        let _ = level.play_sound(host, &first.sound, at(event.pos), mod_api::SoundSource::Blocks, 1.0, 1.0);
        let mut links = Vec::new();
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
            if level.set_block(host, p, next.state, flags) == Ok(true) {
                held -= cost;
                let _ = level.play_sound(host, &next.sound, at(p), mod_api::SoundSource::Blocks, 1.0, 1.0);
                links.push((at(event.pos), at(p)));
            }
        }
        draw_bolts(host, &links);
        if !creative {
            write_hand(host, player, event.hand, crate::energy_items::with_stored(event.stack, held));
        }
        return Some(InteractionResult::Success);
    }
    None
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
        let HostSide::Server(host) = host else { return None };
        let c = Container::of(event.stack);
        farm(host, event, &c).or_else(|| trim(host, event, &c))
    }

    /// `ModuleDispenseBehavior` with the shearing unit (`onDispense`): shears the first mob in
    /// front for 1 J; with nothing to shear the tool stays in the dispenser.
    fn dispense_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::DispenseItemEvent<'_>) -> Option<mod_api::Dispensed> {
        let c = Container::of(event.stack);
        c.enabled("mekanism:shearing_unit")?;
        let level = host.level(event.dimension)?;
        let d = event.facing.normal();
        let front = [event.pos[0] + d[0], event.pos[1] + d[1], event.pos[2] + d[2]];
        let min = front.map(f64::from);
        let max = min.map(|v| v + 1.0);
        let held = energy(event.stack);
        if let Some(cost) = shear_cost(false, held, shear_entity_usage()) {
            for e in level.entities_in(&*host, min, max).unwrap_or_default() {
                if host.mob(e).is_some_and(|m| m.shear(host)) {
                    return Some((Some(crate::energy_items::with_stored(event.stack, held - cost)), 1000));
                }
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

/// The mode key with the tool in the main hand (`changeMode`). True when the tool was there.
pub fn change_mode(host: &mut dyn ServerHost, player: PlayerRef, back: bool) -> bool {
    let Some(living) = host.living(player.entity()) else { return false };
    let Some(stack) = living.hand_item(&*host, Hand::Main) else { return false };
    if !is_tool(&stack) {
        return false;
    }
    let mut c = Container::of(&stack);
    let msgs = modules::change_mode(&mut c, if back { -1 } else { 1 });
    if msgs.is_empty() {
        return true;
    }
    let _ = living.set_hand_item(host, Hand::Main, Some(modules::rewrite(&stack, &c)));
    for json in msgs {
        crate::configurator::actionbar(host, player, &json);
    }
    true
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let key = r.item_key(Kind::Tool.item_id());
    r.item_part(key, MekaTool);
    let _ = FARM_KEYS.set(FARM_TOOLS.iter().map(|id| r.item_key(id)).collect());
    let _ = SHEARS_KEY.set(r.item_key("minecraft:shears"));
}

static SHEARS_KEY: std::sync::OnceLock<mod_api::ItemKey> = std::sync::OnceLock::new();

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

/// `ModuleShearingUnit.onItemUse`: trims what shears trim (vines and the like) for 1 J.
fn trim(host: &mut dyn ServerHost, event: &mod_api::UseOnEvent<'_>, c: &Container) -> Option<InteractionResult> {
    c.enabled("mekanism:shearing_unit")?;
    let player = host.player(event.player)?;
    let level = player.level(&*host)?;
    let shears = ItemStack::of(*SHEARS_KEY.get()?);
    let cut = level.block_transform(&*host, player, event.hand, &shears, event.pos, event.hit)?;
    let held = energy(event.stack);
    let creative = player.is_creative(&*host).unwrap_or(false);
    let cost = shear_cost(creative, held, shear_trim_usage())?;
    let flags = mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS;
    if level.set_block(host, event.pos, cut.state, flags) != Ok(true) {
        return None;
    }
    if !cut.sound.is_empty() {
        let _ = level.play_sound(host, &cut.sound, centre(event.pos), mod_api::SoundSource::Blocks, 1.0, 1.0);
    }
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
    fn bolts_join_each_block_to_one_a_step_nearer() {
        let found = vec![([0, 0, 0], 0), ([1, 0, 0], 1), ([0, 1, 0], 1), ([2, 1, 0], 2), ([5, 5, 5], 2)];
        let b = bolts(&found);
        assert_eq!(b, vec![([0, 0, 0], [1, 0, 0]), ([0, 0, 0], [0, 1, 0]), ([1, 0, 0], [2, 1, 0])]);
        assert!(bolts(&found[..1]).is_empty());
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
        assert_eq!(entry_face([0.5, 3.0, 0.5], [0.0, -1.0, 0.0], [0, 0, 0]), Some(BlockFace::Up));
        assert_eq!(entry_face([-2.0, 0.5, 0.5], [1.0, 0.0, 0.0], [0, 0, 0]), Some(BlockFace::West));
        assert_eq!(entry_face([0.5, 0.5, 3.0], [0.0, 0.0, -1.0], [0, 0, 0]), Some(BlockFace::South));
        assert_eq!(entry_face([5.0, 5.0, 5.0], [1.0, 0.0, 0.0], [0, 0, 0]), None);
    }

    #[test]
    fn veins_follow_ores_and_extended_range() {
        // A line of ore along x from 0 to 9, stone elsewhere.
        let ore_at = |p: [i32; 3]| p[1] == 0 && p[2] == 0 && (0..10).contains(&p[0]);
        let same = |a: [i32; 3], b: [i32; 3]| ore_at(a) == ore_at(b) && (ore_at(b) || (b[1] == 0 && b[2] == 0));
        let found = vein(&[[0, 0, 0]], 1, 0, same, ore_at);
        assert_eq!(found.len(), 10);
        assert_eq!(found.last().unwrap(), &([9, 0, 0], 9));
        // Not ore and not extended: only the block itself.
        let found = vein(&[[-5, 0, 0]], 1, 0, |_, _| true, |_| false);
        assert_eq!(found, vec![([-5, 0, 0], 0)]);
        // Extended 1: the 26 neighbours too.
        assert_eq!(vein(&[[0, 0, 0]], 1, 1, |_, _| true, |_| false).len(), 27);
        // Capped at initial + 128 per kind.
        assert_eq!(vein(&[[0, 0, 0]], 1, 0, |_, _| true, |_| true).len(), 129);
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
    fn mode_change_messages_translate() {
        let j = modules::mode_change_json("efficiency", "16");
        assert!(j.contains("module.mekanism.efficiency") && j.contains("\"text\":\"16\""));
        let j = modules::mode_change_json("jetpack_mode", "#jetpack.mekanism.hover");
        assert!(j.contains("\"translate\":\"jetpack.mekanism.hover\""));
    }
}
