//! The effect of a multiblock forming (`TileEntityMultiblock.doMultiblockSparkle`,
//! `SparkleAnimation`): red dust over the six sides of its box, or "Multiblock Formed" over the
//! hotbar with `rendering.particle.multiblockFormation` off, for a player within 40 blocks.
//!
//! Every ticking block of a formed multiblock reports its box here ([`seen`]). The box is newly
//! formed when nothing reported it for five ticks (`unformedTicks`) before the last block change
//! inside it, and that change is recent; the clients near by are then told. A structure that was
//! only loaded has no such change, so it shows nothing.

use mod_api::text::TextStyle;
use mod_api::{BlockChangedEvent, ClientHost, LevelDimension, LevelRef, ParticleKey, ParticleOptions, PayloadCodec, PayloadId, Registrar, ServerHost, Text, ToClient};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};

/// A structure has to be unformed this many ticks before forming shows again (`unformedTicks`).
const UNFORMED: i64 = 5;
/// How long after a block change a structure may still be found: the shapes and a matrix's rates
/// are each kept for a second (`cuboid.rs`, `induction.rs`).
const RECENT: i64 = 45;
/// No more block changes than this are remembered.
const MOST_CHANGES: usize = 8_192;
/// No more formations than this wait for a client tick.
const MOST_WAITING: usize = 256;
/// How far off a formation is sent; the client checks the 40 blocks itself.
const RANGE: f64 = 64.0;
/// 40 blocks, squared.
const SHOWN_SQUARED: i64 = 1_600;
/// Particles on each side of the box.
const PER_SIDE: usize = 100;
/// `EnumColor.INDIGO`.
const INDIGO: &str = "#559EFF";

/// A multiblock formed: the block that found it, and its lowest and highest corners.
#[derive(PayloadCodec)]
pub struct Formed {
    x: i32,
    y: i32,
    z: i32,
    min_x: i32,
    min_y: i32,
    min_z: i32,
    max_x: i32,
    max_y: i32,
    max_z: i32,
}

/// A block that became another one.
struct Change {
    dimension: LevelDimension,
    pos: [i32; 3],
    at: i64,
}

/// When each formed box was last reported, by level and corners.
type Structures = HashMap<(LevelRef, [i32; 3], [i32; 3]), i64>;

static TOKEN: OnceLock<ToClient<Formed>> = OnceLock::new();
static DUST: OnceLock<ParticleKey> = OnceLock::new();
/// Server ticks counted by [`server_tick`].
static TICK: AtomicI64 = AtomicI64::new(0);
static STRUCTURES: Mutex<Option<Structures>> = Mutex::new(None);
/// The recent block changes, oldest first.
static CHANGES: Mutex<VecDeque<Change>> = Mutex::new(VecDeque::new());
/// Client: formations received since the last tick.
static WAITING: Mutex<Vec<Formed>> = Mutex::new(Vec::new());

/// The `block_changed` hook: remembers where a block became another one.
pub fn block_changed(event: &BlockChangedEvent) {
    if event.old.block() == event.new.block() {
        return;
    }
    let mut changes = CHANGES.lock().unwrap();
    if changes.len() >= MOST_CHANGES {
        changes.pop_front();
    }
    changes.push_back(Change { dimension: event.dimension, pos: [event.pos.x, event.pos.y, event.pos.z], at: TICK.load(Ordering::Relaxed) });
}

/// The end of a server tick: counts it and forgets what is too old to matter.
pub fn server_tick() {
    let now = TICK.fetch_add(1, Ordering::Relaxed) + 1;
    let mut changes = CHANGES.lock().unwrap();
    while changes.front().is_some_and(|c| now - c.at > RECENT) {
        changes.pop_front();
    }
    drop(changes);
    if now % 200 == 0
        && let Some(map) = STRUCTURES.lock().unwrap().as_mut()
    {
        // Past `RECENT` no remembered change can be too close to the last report.
        map.retain(|_, last| now - *last <= RECENT + UNFORMED);
    }
}

/// The world closed.
pub fn clear() {
    CHANGES.lock().unwrap().clear();
    *STRUCTURES.lock().unwrap() = None;
}

/// Whether a box reported at `now`, last reported at `last`, has just formed by the block that
/// changed in it at `change`.
fn just_formed(last: Option<i64>, change: Option<i64>, now: i64) -> bool {
    change.is_some_and(|c| now - c <= RECENT && last.is_none_or(|l| c - l >= UNFORMED))
}

fn inside(min: [i32; 3], max: [i32; 3], p: [i32; 3]) -> bool {
    (0..3).all(|i| min[i] <= p[i] && p[i] <= max[i])
}

/// Server: the block at `pos` ticks as part of a formed multiblock from `min` to `max`. If it
/// has just formed, the players near by are told.
pub fn seen(host: &mut dyn ServerHost, level: LevelRef, min: [i32; 3], max: [i32; 3], pos: [i32; 3]) {
    let now = TICK.load(Ordering::Relaxed);
    let last = STRUCTURES.lock().unwrap().get_or_insert_with(HashMap::new).insert((level, min, max), now);
    if last.is_some_and(|l| now - l < UNFORMED) {
        return;
    }
    let Some(dimension) = level.dimension().id(&*host) else { return };
    let change = CHANGES.lock().unwrap().iter().rev().find(|c| inside(min, max, c.pos) && c.dimension.key().to_string() == dimension).map(|c| c.at);
    if !just_formed(last, change, now) {
        return;
    }
    let Some(token) = TOKEN.get() else { return };
    let formed = Formed {
        x: pos[0],
        y: pos[1],
        z: pos[2],
        min_x: min[0],
        min_y: min[1],
        min_z: min[2],
        max_x: max[0],
        max_y: max[1],
        max_z: max[2],
    };
    let _ = token.send_near(host, level, pos.map(f64::from), RANGE, None, &formed);
}

/// Whether a player standing at `player` is within 40 blocks of `pos` (`BlockPos.distSqr`).
fn near(pos: [i32; 3], player: [f64; 3]) -> bool {
    let squared: i64 = (0..3).map(|i| i64::from(pos[i]) - player[i].floor() as i64).map(|d| d * d).sum();
    squared <= SHOWN_SQUARED
}

/// `SparkleAnimation.run`: 100 spots on each side of the box from `min` to `max`, 0.01 out of
/// it, in Mekanism's order: north, south, west, east, bottom, top. `random` draws from [0, 1).
fn spots(min: [i32; 3], max: [i32; 3], mut random: impl FnMut() -> f64) -> Vec<[f64; 3]> {
    let size: [f64; 3] = std::array::from_fn(|i| f64::from(max[i] - min[i] + 1));
    let origin = size.map(|s| s / 2.0);
    let [ox, oy, oz] = origin;
    // Each side's displacement, width, height, and the cosine and sine of its yaw and pitch, all
    // quarter turns.
    type Side = ([f64; 3], f64, f64, [f64; 2], [f64; 2]);
    let sides: [Side; 6] = [
        ([ox, oy, oz], size[0], size[1], [1.0, 0.0], [1.0, 0.0]),
        ([ox, oy, oz], size[0], size[1], [-1.0, 0.0], [1.0, 0.0]),
        ([oz, oy, ox], size[2], size[1], [0.0, 1.0], [1.0, 0.0]),
        ([oz, oy, ox], size[2], size[1], [0.0, -1.0], [1.0, 0.0]),
        ([ox, oz, oy], size[0], size[2], [1.0, 0.0], [0.0, 1.0]),
        ([ox, oz, oy], size[0], size[2], [1.0, 0.0], [0.0, -1.0]),
    ];
    let mut out = Vec::with_capacity(sides.len() * PER_SIDE);
    for (displacement, width, height, [yaw_cos, yaw_sin], [pitch_cos, pitch_sin]) in sides {
        for _ in 0..PER_SIDE {
            let x = width * random() - displacement[0];
            let y = height * random() - displacement[1];
            let z = -0.01 - displacement[2];
            // `Vec3.yRot`, then `Vec3.xRot`.
            let (x, z) = (x * yaw_cos + z * yaw_sin, z * yaw_cos - x * yaw_sin);
            let (y, z) = (y * pitch_cos + z * pitch_sin, z * pitch_cos - y * pitch_sin);
            out.push([x + ox + f64::from(min[0]), y + oy + f64::from(min[1]), z + oz + f64::from(min[2])]);
        }
    }
    out
}

/// Client: shows the formations received.
pub fn client_tick(host: &mut dyn ClientHost) {
    let waiting = std::mem::take(&mut *WAITING.lock().unwrap());
    if waiting.is_empty() {
        return;
    }
    let Some(player) = host.local_player().and_then(|p| p.entity().position(&*host)) else { return };
    for f in waiting {
        if !near([f.x, f.y, f.z], player) {
            continue;
        }
        if !crate::config::client::ENABLE_MULTIBLOCK_FORMATION_PARTICLES.get() {
            let mut style = TextStyle::default();
            style.color = Some(INDIGO.to_owned());
            let _ = host.show_action_bar(Text::translate("multiblock.mekanism.formed.chat", vec![]).with_style(style));
            continue;
        }
        let Some(dust) = DUST.get() else { continue };
        // `DustParticleOptions.REDSTONE`.
        let options = ParticleOptions::dust(*dust, [1.0, 0.0, 0.0], 1.0);
        for at in spots([f.min_x, f.min_y, f.min_z], [f.max_x, f.max_y, f.max_z], crate::gear::fx_random) {
            let _ = host.add_particle(&options, at, [0.0; 3]);
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let _ = DUST.set(r.particle_key("minecraft:dust"));
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Formed>(PayloadId("mekanism:multiblock_formed".into()), |value, _| {
        let mut waiting = WAITING.lock().unwrap();
        if waiting.len() < MOST_WAITING {
            waiting.push(value);
        }
        Ok(())
    });
    let _ = TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether every one of `spots` has `axis` at `value` and lies on the box in the others.
    fn on_side(spots: &[[f64; 3]], axis: usize, value: f64, min: [f64; 3], max: [f64; 3]) -> bool {
        spots.iter().all(|p| (0..3).all(|i| if i == axis { (p[i] - value).abs() < 1e-9 } else { p[i] >= min[i] - 1e-9 && p[i] <= max[i] + 1e-9 }))
    }

    #[test]
    fn a_hundred_sparkles_cover_each_side_in_mekanisms_order() {
        let mut n = 0u32;
        let random = || {
            n += 1;
            f64::from(n * 37 % 101) / 101.0
        };
        // 5 by 4 by 7 blocks, so a side with its axes swapped would leave the box.
        let all = spots([10, 60, -20], [14, 63, -14], random);
        assert_eq!(all.len(), 600);
        assert_eq!(n, 1_200, "two draws a particle");
        let (min, max) = ([10.0, 60.0, -20.0], [15.0, 64.0, -13.0]);
        let sides = [(2, -20.01), (2, -12.99), (0, 9.99), (0, 15.01), (1, 59.99), (1, 64.01)];
        for (side, (axis, value)) in all.chunks(PER_SIDE).zip(sides) {
            assert!(on_side(side, axis, value, min, max), "axis {axis} at {value}");
        }
    }

    #[test]
    fn the_draws_run_from_each_sides_own_corner() {
        // All draws 0: the corner every side starts at.
        let all = spots([0, 0, 0], [2, 3, 4], || 0.0);
        let first: Vec<[f64; 3]> = all.iter().step_by(PER_SIDE).copied().collect();
        let want = [[0.0, 0.0, -0.01], [3.0, 0.0, 5.01], [-0.01, 0.0, 5.0], [3.01, 0.0, 0.0], [0.0, -0.01, 5.0], [0.0, 4.01, 0.0]];
        for (got, want) in first.iter().zip(want) {
            assert!((0..3).all(|i| (got[i] - want[i]).abs() < 1e-9), "{got:?} is not {want:?}");
        }
    }

    #[test]
    fn only_a_structure_a_block_change_formed_sparkles() {
        assert!(just_formed(None, Some(100), 100), "new");
        assert!(just_formed(None, Some(100), 121), "found a second later");
        assert!(!just_formed(None, None, 100), "loaded");
        assert!(!just_formed(None, Some(10), 100), "loaded long after a change");
        assert!(!just_formed(Some(99), Some(100), 100), "changed inside while formed");
        assert!(!just_formed(Some(96), Some(100), 100), "unformed for four ticks");
        assert!(just_formed(Some(95), Some(100), 100), "unformed for five ticks");
    }

    #[test]
    fn a_player_sees_it_within_forty_blocks() {
        assert!(near([0, 64, 0], [40.9, 64.5, 0.5]));
        assert!(!near([0, 64, 0], [41.0, 64.0, 0.0]));
        assert!(!near([0, 64, 0], [40.0, 65.0, 0.0]));
        assert!(near([0, 64, 0], [-39.5, 64.0, 0.0]) && !near([0, 64, 0], [-40.5, 64.0, 0.0]));
    }
}
