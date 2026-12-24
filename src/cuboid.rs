//! Mekanism's hollow cuboid multiblocks (`CuboidStructureValidator`, `StructureHelper
//! .fetchCuboid`): a cuboid 3 to 18 blocks along each axis, a frame block on every edge, a frame
//! or face block (a valve, port or structural glass) on every other wall block, and inside only
//! air or the blocks the multiblock takes there.
//!
//! Horizon's `CuboidPattern` finds the shell: from the block asked about it follows the
//! connected frame (the casing) and wall blocks (the casing, valves or ports and glass, block tag
//! `mekanism:cuboid_walls/<kind>`), takes their bounds and checks the frame and walls; the
//! inside is then checked here, as air or the blocks the multiblock takes (one matcher can't
//! say both). [`find`] does the same walk itself, for unit tests and a multiblock with no
//! pattern registered. A result is kept for a second, so a pipe or cable on a valve doesn't walk
//! the walls every tick, and forgotten when a block breaks.

use mod_api::{BlockKey, CellMatcher, CuboidPattern, Direction, Host, LevelRef};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};

/// The smallest and largest cuboid along each axis.
pub const MIN: i32 = 3;
pub const MAX: i32 = 18;
/// How long a found shape is trusted, in game ticks.
const TRUST: i64 = 20;

/// What a block is to a multiblock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// Its casing: on edges and walls.
    Frame,
    /// A valve, port or glass: on walls only.
    Face,
    /// A block it takes inside (an induction cell).
    Inner,
    Air,
    Other,
    /// Not loaded or outside the world: the shape can't be checked.
    Unknown,
}

impl Cell {
    fn is_structure(self) -> bool {
        matches!(self, Cell::Frame | Cell::Face)
    }
}

/// A formed cuboid: its lowest and highest corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cuboid {
    pub min: [i32; 3],
    pub max: [i32; 3],
}

impl Cuboid {
    pub fn volume(&self) -> u64 {
        (0..3).map(|i| (self.max[i] - self.min[i] + 1) as u64).product()
    }

    /// The positions inside the walls.
    pub fn inside(&self) -> impl Iterator<Item = [i32; 3]> + '_ {
        let (a, b) = (self.min, self.max);
        (a[0] + 1..b[0]).flat_map(move |x| (a[1] + 1..b[1]).flat_map(move |y| (a[2] + 1..b[2]).map(move |z| [x, y, z])))
    }

    /// The wall `pos` sits in, as the direction out of the cuboid (`VoxelCuboid.getSide`); none
    /// on an edge or off the walls.
    pub fn side(&self, pos: [i32; 3]) -> Option<Direction> {
        let mut out = None;
        for (i, (lo, hi)) in [(Direction::West, Direction::East), (Direction::Down, Direction::Up), (Direction::North, Direction::South)].into_iter().enumerate() {
            let d = if pos[i] == self.min[i] {
                lo
            } else if pos[i] == self.max[i] {
                hi
            } else {
                continue;
            };
            if out.is_some() {
                return None;
            }
            out = Some(d);
        }
        out
    }
}

/// The bounds of the blocks connected to `start` for which `part` holds, as long as they stay
/// within [`MAX`] along each axis (`StructureHelper.fetchCuboid`'s walk).
pub fn walk(start: [i32; 3], mut part: impl FnMut([i32; 3]) -> bool) -> Option<([i32; 3], [i32; 3])> {
    if !part(start) {
        return None;
    }
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([start]);
    let (mut min, mut max) = (start, start);
    while let Some(p) = queue.pop_front() {
        for d in Direction::ALL {
            let n = d.normal();
            let q = [p[0] + n[0], p[1] + n[1], p[2] + n[2]];
            if seen.contains(&q) || !part(q) {
                continue;
            }
            for i in 0..3 {
                min[i] = min[i].min(q[i]);
                max[i] = max[i].max(q[i]);
                if max[i] - min[i] + 1 > MAX {
                    return None;
                }
            }
            seen.insert(q);
            queue.push_back(q);
        }
    }
    Some((min, max))
}

/// The cuboid the frame or face block at `start` belongs to, if it forms one, reading blocks
/// through `cell`.
pub fn find(start: [i32; 3], mut cell: impl FnMut([i32; 3]) -> Cell) -> Option<Cuboid> {
    let (min, max) = walk(start, |p| cell(p).is_structure())?;
    if (0..3).any(|i| max[i] - min[i] + 1 < MIN) {
        return None;
    }
    for x in min[0]..=max[0] {
        for y in min[1]..=max[1] {
            for z in min[2]..=max[2] {
                let on = [x == min[0] || x == max[0], y == min[1] || y == max[1], z == min[2] || z == max[2]];
                let walls = on.iter().filter(|b| **b).count();
                let c = cell([x, y, z]);
                let ok = match walls {
                    0 => matches!(c, Cell::Air | Cell::Inner),
                    1 => c.is_structure(),
                    _ => c == Cell::Frame,
                };
                if !ok {
                    return None;
                }
            }
        }
    }
    Some(Cuboid { min, max })
}

/// Found shapes by multiblock, level and asking position, with the game time they were found.
type Found = HashMap<(&'static str, LevelRef, [i32; 3]), (i64, Option<Cuboid>)>;
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

/// Each multiblock's shell pattern, by kind.
static PATTERNS: OnceLock<Mutex<HashMap<&'static str, CuboidPattern>>> = OnceLock::new();

fn patterns() -> &'static Mutex<HashMap<&'static str, CuboidPattern>> {
    PATTERNS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Finds multiblock `kind`'s shell with Horizon's `CuboidPattern`: `casing` on the edges, any
/// block of `#mekanism:cuboid_walls/<kind>` on the walls, 3 to 18 a side.
pub fn register_pattern(kind: &'static str, casing: BlockKey) {
    let walls = CellMatcher::Tag(format!("mekanism:cuboid_walls/{kind}"));
    let pattern = CuboidPattern::new([MIN; 3], [MAX; 3], CellMatcher::Block(casing), walls, CellMatcher::Any).expect("cuboid sides within Horizon's limits");
    patterns().lock().unwrap().insert(kind, pattern);
}

/// The cuboid by `kind`'s pattern, with its inside checked through `cell`; `None` without a
/// pattern.
fn find_by_pattern(kind: &str, host: &dyn Host, level: LevelRef, pos: [i32; 3], mut cell: impl FnMut([i32; 3]) -> Cell) -> Option<Option<Cuboid>> {
    let found = {
        let map = patterns().lock().unwrap();
        let pattern = map.get(kind)?;
        pattern.find_level(level, host, pos)
    };
    let Some(m) = found else { return Some(None) };
    let cuboid = Cuboid { min: m.min(), max: m.max() };
    let inside_ok = cuboid.inside().all(|p| matches!(cell(p), Cell::Air | Cell::Inner));
    Some(inside_ok.then_some(cuboid))
}

/// The cuboid of multiblock `kind` the block at `pos` is part of, found with `cell` unless
/// found in the last second: by its pattern (`register_pattern`), else by [`find`].
pub fn cached(kind: &'static str, host: &dyn Host, level: LevelRef, pos: [i32; 3], mut cell: impl FnMut([i32; 3]) -> Cell) -> Option<Cuboid> {
    cached_with(kind, host, level, pos, || match find_by_pattern(kind, host, level, pos, &mut cell) {
        Some(found) => found,
        None => find(pos, cell),
    })
}

/// The shape of multiblock `kind` the block at `pos` is part of, found with `find` unless found
/// in the last second.
pub fn cached_with(kind: &'static str, host: &dyn Host, level: LevelRef, pos: [i32; 3], find: impl FnOnce() -> Option<Cuboid>) -> Option<Cuboid> {
    let now = level.game_time(host).unwrap_or(0);
    if let Some((at, found)) = FOUND.lock().unwrap().get_or_insert_with(HashMap::new).get(&(kind, level, pos)).copied()
        && now >= at
        && now - at < TRUST
    {
        return found;
    }
    let found = find();
    let mut cache = FOUND.lock().unwrap();
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() > 4096 {
        map.clear();
    }
    map.insert((kind, level, pos), (now, found));
    found
}

/// Forgets every found shape: a block broke.
pub fn forget() {
    if let Some(map) = FOUND.lock().unwrap().as_mut() {
        map.clear();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A world holding a hollow cuboid of frame from `min` to `max`, air inside, with `faces`
    /// set into its walls.
    pub fn world(min: [i32; 3], max: [i32; 3], faces: &[[i32; 3]]) -> HashMap<[i32; 3], Cell> {
        let mut w = HashMap::new();
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    let walls = [x == min[0] || x == max[0], y == min[1] || y == max[1], z == min[2] || z == max[2]].iter().filter(|b| **b).count();
                    w.insert([x, y, z], if walls == 0 { Cell::Air } else { Cell::Frame });
                }
            }
        }
        for f in faces {
            w.insert(*f, Cell::Face);
        }
        w
    }

    pub fn look(w: &HashMap<[i32; 3], Cell>) -> impl FnMut([i32; 3]) -> Cell + '_ {
        |p| w.get(&p).copied().unwrap_or(Cell::Air)
    }

    #[test]
    fn a_hollow_cuboid_forms_from_any_of_its_blocks() {
        let w = world([0, 0, 0], [4, 3, 5], &[[2, 1, 0], [0, 2, 2]]);
        let want = Cuboid { min: [0, 0, 0], max: [4, 3, 5] };
        assert_eq!(find([0, 0, 0], look(&w)), Some(want));
        assert_eq!(find([2, 1, 0], look(&w)), Some(want));
        assert_eq!(find([0, 2, 2], look(&w)), Some(want));
        assert_eq!(want.volume(), 5 * 4 * 6);
        assert_eq!(want.inside().count(), 3 * 2 * 4);
        assert_eq!(want.side([2, 1, 0]), Some(Direction::North));
        assert_eq!(want.side([4, 1, 2]), Some(Direction::East));
        assert_eq!(want.side([0, 0, 2]), None);
    }

    #[test]
    fn edges_must_be_frame_and_the_inside_air_or_inner() {
        // A face block on an edge.
        let w = world([0, 0, 0], [3, 3, 3], &[[1, 1, 0], [0, 0, 1]]);
        assert_eq!(find([1, 1, 0], look(&w)), None);
        // Another block inside; an inner one is fine.
        let mut w = world([0, 0, 0], [3, 3, 3], &[[1, 1, 0]]);
        w.insert([1, 1, 1], Cell::Other);
        assert_eq!(find([1, 1, 0], look(&w)), None);
        w.insert([1, 1, 1], Cell::Inner);
        assert!(find([1, 1, 0], look(&w)).is_some());
        // A hole in a wall.
        let mut w = world([0, 0, 0], [3, 3, 3], &[[1, 1, 0]]);
        w.insert([2, 2, 0], Cell::Air);
        assert_eq!(find([1, 1, 0], look(&w)), None);
    }

    #[test]
    fn sizes_run_from_three_to_eighteen() {
        let w = world([0, 0, 0], [1, 2, 2], &[]);
        assert_eq!(find([0, 0, 0], look(&w)), None);
        let w = world([0, 0, 0], [17, 2, 2], &[]);
        assert!(find([0, 0, 0], look(&w)).is_some());
        let w = world([0, 0, 0], [18, 2, 2], &[]);
        assert_eq!(find([0, 0, 0], look(&w)), None);
    }
}
