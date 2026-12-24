//! What transporters remember between sends: the ways out of the network from each sending
//! transporter (`PathfinderCache`), and the stacks on their way to each inventory
//! (`TransporterManager`'s flowing stacks).
//!
//! Adapted: there is no network object to hang the cache on. A search from a transporter keeps
//! its whole cheapest-path tree, and every block it looked at is remembered too. The
//! `block_changed` hook, a transporter's load, unload and tick (which sees its own modes, paint
//! and redstone) forget the blocks that changed and only the trees that looked at them.

use crate::transporters::{colors_join, flight_of, offset, passes, side_index, Connection, Flight, Node, Route, Transit};
use mod_api::{Compound, Direction, LevelRef};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

type Pos = [i32; 3];

/// How many transporters a search looks through (Mekanism has no limit).
pub const SEARCH_LIMIT: usize = 65_536;
/// How many blocks all kept trees of a level may hold before the least used go.
const TREE_BLOCKS: usize = 1_000_000;
/// How many blocks of a level are remembered before starting over.
const SEEN_BLOCKS: usize = 1_000_000;

/// What a search found at a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seen {
    Node(Node),
    /// Something that may take items, now or without its block changing.
    Inventory,
    /// Nothing items can go into until its block changes.
    Nothing,
}

/// A way out of the network: by `side` (in mode `mode`) of the transporter at `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct End {
    pub at: Pos,
    pub side: Direction,
    pub mode: Connection,
    pub cost: u64,
    len: usize,
}

impl End {
    pub fn dest(&self) -> Pos {
        offset(self.at, self.side)
    }
    pub fn face(&self) -> Direction {
        self.side.opposite()
    }
}

/// The cheapest paths from one transporter to everything it reaches.
#[derive(Debug, Default)]
pub struct Tree {
    /// Each transporter reached: cost, transporters crossed before it, and the one before it.
    best: HashMap<Pos, (u64, usize, Option<Pos>)>,
    /// Every block looked at: the tree holds as long as none of them changes.
    seen: HashSet<Pos>,
    /// The inventories next to the network, cheapest first, then shortest.
    pub ends: Vec<End>,
}

impl Tree {
    /// Searches from `start` through at most `limit` transporters (`TransporterPathfinder`: a
    /// path's score is the cost of the transporters after the start, plus one block to the
    /// destination). Two transporters join where neither side is `none` and their paints agree;
    /// a stack painted `color` crosses only unpainted transporters and those of its colour.
    pub fn search(start: Pos, limit: usize, color: Option<u8>, mut look: impl FnMut(Pos) -> Seen) -> Self {
        let mut tree = Self::default();
        tree.seen.insert(start);
        let Seen::Node(first) = look(start) else { return tree };
        let mut nodes = HashMap::from([(start, first)]);
        let mut done = HashSet::new();
        let mut open = BinaryHeap::from([Reverse((0u64, 0usize, start))]);
        tree.best.insert(start, (0, 0, None));
        while let Some(Reverse((cost, len, at))) = open.pop() {
            if !done.insert(at) {
                continue;
            }
            if done.len() > limit {
                break;
            }
            let here = nodes[&at];
            for side in Direction::ALL {
                let mode = here.sides[side_index(side)];
                if mode == Connection::None {
                    continue;
                }
                let next = offset(at, side);
                let found = nodes.get(&next).map_or_else(|| look(next), |n| Seen::Node(*n));
                tree.seen.insert(next);
                match found {
                    Seen::Node(n) => {
                        nodes.insert(next, n);
                        if n.sides[side_index(side.opposite())] == Connection::None || !passes(n.color, color) || !colors_join(here.color, n.color) {
                            continue;
                        }
                        let (c, l) = (cost + n.cost, len + 1);
                        if tree.best.get(&next).is_none_or(|b| (c, l) < (b.0, b.1)) {
                            tree.best.insert(next, (c, l, Some(at)));
                            open.push(Reverse((c, l, next)));
                        }
                    }
                    Seen::Inventory => tree.ends.push(End { at, side, mode, cost: cost + 2, len }),
                    Seen::Nothing => {}
                }
            }
        }
        tree.ends.sort_by_key(|e| (e.cost, e.len));
        tree
    }

    /// The whole way to `end`.
    pub fn route(&self, end: &End) -> Route {
        let mut path = vec![end.at];
        let mut back = self.best.get(&end.at).and_then(|b| b.2);
        while let Some(p) = back {
            path.push(p);
            back = self.best.get(&p).and_then(|b| b.2);
        }
        path.reverse();
        Route { path, dest: end.dest(), face: end.face(), side: end.mode, cost: end.cost }
    }
}

/// What is remembered of one level.
#[derive(Default)]
pub struct Cache {
    seen: HashMap<Pos, Seen>,
    /// By the transporter searched from and the stack's paint, with when it was last used.
    trees: HashMap<(Pos, Option<u8>), (u64, Arc<Tree>)>,
    uses: u64,
}

impl Cache {
    /// The block at `pos` changed: forget it and the trees that looked at it.
    pub fn forget(&mut self, pos: Pos) {
        if self.seen.remove(&pos).is_some() {
            self.trees.retain(|_, (_, t)| !t.seen.contains(&pos));
        }
    }

    /// The transporter at `pos` is `now`: whatever was found there before no longer holds if
    /// it was anything else.
    pub fn note(&mut self, pos: Pos, now: Node) {
        if self.seen.get(&pos).is_some_and(|s| *s != Seen::Node(now)) {
            self.forget(pos);
        }
    }

    /// `block_changed` at `pos`. A state change of the same block (a furnace lighting) matters
    /// only where nothing could take items before.
    pub fn block_changed(&mut self, pos: Pos, same_block: bool) {
        if !same_block || self.seen.get(&pos) == Some(&Seen::Nothing) {
            self.forget(pos);
        }
    }

    pub fn tree(&mut self, start: Pos, color: Option<u8>) -> Option<Arc<Tree>> {
        self.uses += 1;
        let (used, tree) = self.trees.get_mut(&(start, color))?;
        *used = self.uses;
        Some(tree.clone())
    }

    pub fn keep(&mut self, start: Pos, color: Option<u8>, tree: Arc<Tree>) {
        let mut blocks: usize = self.trees.values().map(|(_, t)| t.seen.len()).sum::<usize>() + tree.seen.len();
        while blocks > TREE_BLOCKS {
            let Some(oldest) = self.trees.iter().min_by_key(|(_, (used, _))| *used).map(|(k, _)| *k) else { break };
            blocks -= self.trees.remove(&oldest).map_or(0, |(_, t)| t.seen.len());
        }
        self.uses += 1;
        self.trees.insert((start, color), (self.uses, tree));
    }
}

/// The stacks heading for inventories, by the transporter carrying them. Each transporter
/// replaces its own entry when it loads and ticks; it goes when the transporter does.
#[derive(Default)]
pub struct Flights<L> {
    carried: HashMap<(L, Pos), Vec<Flight>>,
    /// The transporters carrying something to each inventory.
    to: HashMap<(L, Pos), HashSet<Pos>>,
}

impl<L: Copy + Eq + std::hash::Hash> Flights<L> {
    pub fn set(&mut self, level: L, pos: Pos, flights: Vec<Flight>) {
        if self.carried.get(&(level, pos)).map_or(flights.is_empty(), |old| *old == flights) {
            return;
        }
        for ((dest, _), _, _) in self.carried.remove(&(level, pos)).unwrap_or_default() {
            if let Some(from) = self.to.get_mut(&(level, dest)) {
                from.remove(&pos);
                if from.is_empty() {
                    self.to.remove(&(level, dest));
                }
            }
        }
        for ((dest, _), _, _) in &flights {
            self.to.entry((level, *dest)).or_default().insert(pos);
        }
        if !flights.is_empty() {
            self.carried.insert((level, pos), flights);
        }
    }

    pub fn add(&mut self, level: L, pos: Pos, flight: Flight) {
        self.to.entry((level, flight.0 .0)).or_default().insert(pos);
        self.carried.entry((level, pos)).or_default().push(flight);
    }

    pub fn drop_one(&mut self, level: L, pos: Pos, flight: &Flight) {
        let Some(mut list) = self.carried.get(&(level, pos)).cloned() else { return };
        if let Some(i) = list.iter().position(|f| f == flight) {
            list.remove(i);
            self.set(level, pos, list);
        }
    }

    /// What is on its way to the inventory at `dest`, by any face.
    pub fn to(&self, level: L, dest: Pos) -> Vec<(Direction, Compound, u32)> {
        let Some(from) = self.to.get(&(level, dest)) else { return Vec::new() };
        from.iter()
            .filter_map(|pos| self.carried.get(&(level, *pos)))
            .flatten()
            .filter(|((d, _), _, _)| *d == dest)
            .map(|((_, face), item, count)| (*face, item.clone(), *count))
            .collect()
    }
}

static CACHES: Mutex<Option<HashMap<LevelRef, Cache>>> = Mutex::new(None);
static FLIGHTS: Mutex<Option<Flights<LevelRef>>> = Mutex::new(None);

fn lock<T>(of: &'static Mutex<T>) -> MutexGuard<'static, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

fn with_cache<R>(level: LevelRef, f: impl FnOnce(&mut Cache) -> R) -> R {
    f(lock(&CACHES).get_or_insert_with(HashMap::new).entry(level).or_default())
}

fn with_flights<R>(f: impl FnOnce(&mut Flights<LevelRef>) -> R) -> R {
    f(lock(&FLIGHTS).get_or_insert_with(|| Flights { carried: HashMap::new(), to: HashMap::new() }))
}

/// The paths from `start` for a stack painted `color`: the kept ones, or a new search. `look`
/// reads the world (called without any lock held).
pub fn tree(level: LevelRef, start: Pos, color: Option<u8>, mut look: impl FnMut(Pos) -> Seen) -> Arc<Tree> {
    if let Some(tree) = with_cache(level, |c| c.tree(start, color)) {
        return tree;
    }
    with_cache(level, |c| {
        if c.seen.len() > SEEN_BLOCKS {
            *c = Cache::default();
        }
    });
    let tree = Arc::new(Tree::search(start, SEARCH_LIMIT, color, |pos| {
        if let Some(seen) = with_cache(level, |c| c.seen.get(&pos).copied()) {
            return seen;
        }
        let seen = look(pos);
        with_cache(level, |c| c.seen.insert(pos, seen));
        seen
    }));
    with_cache(level, |c| c.keep(start, color, tree.clone()));
    tree
}

/// A transporter ticks at `pos` as `node`.
pub fn note(level: LevelRef, pos: Pos, node: Node) {
    with_cache(level, |c| c.note(pos, node));
}

/// The `block_changed` hook. The change is told by dimension name, so every level forgets the
/// position: a search too many at worst.
pub fn block_changed(pos: Pos, same_block: bool) {
    if let Some(levels) = lock(&CACHES).as_mut() {
        for cache in levels.values_mut() {
            cache.block_changed(pos, same_block);
        }
    }
}

/// The transporter at `pos` came with its chunk (or was placed) carrying `list`: its stacks
/// count towards their destinations from now on, before anything ticks.
pub fn loaded(level: LevelRef, pos: Pos, list: &[Transit]) {
    with_cache(level, |c| c.forget(pos));
    record_flights(level, pos, list);
}

/// The transporter at `pos` is gone (broken, or its chunk unloaded).
pub fn gone(level: LevelRef, pos: Pos) {
    with_cache(level, |c| c.forget(pos));
    with_flights(|f| f.set(level, pos, Vec::new()));
}

/// A transporter at `pos` was replaced, in a level known by name only: every level drops what
/// was carried there. One still there in another level says so again on its next tick.
pub fn carrier_gone(pos: Pos) {
    with_flights(|f| {
        let levels: Vec<LevelRef> = f.carried.keys().filter(|(_, p)| *p == pos).map(|(l, _)| *l).collect();
        for level in levels {
            f.set(level, pos, Vec::new());
        }
    });
}

pub fn record_flights(level: LevelRef, pos: Pos, list: &[Transit]) {
    let flights = list.iter().filter_map(flight_of).collect();
    with_flights(|f| f.set(level, pos, flights));
}

pub fn add_flight(level: LevelRef, pos: Pos, s: &Transit) {
    if let Some(flight) = flight_of(s) {
        with_flights(|f| f.add(level, pos, flight));
    }
}

/// Takes `s`'s own reservation out of `pos`'s entry (it arrived, moved on, or looks for a new
/// way).
pub fn drop_flight(level: LevelRef, pos: Pos, s: &Transit) {
    if let Some(flight) = flight_of(s) {
        with_flights(|f| f.drop_one(level, pos, &flight));
    }
}

/// What is already on its way to the inventory at `dest`, and the face each enters by.
pub fn flights_to(level: LevelRef, dest: Pos) -> Vec<(Direction, Compound, u32)> {
    with_flights(|f| f.to(level, dest))
}

/// The world closed (`PathfinderCache.reset`, `TransporterManager.reset`).
pub fn clear() {
    *lock(&CACHES) = None;
    *lock(&FLIGHTS) = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transporters::{Heading, transporters};
    use std::time::Instant;

    fn basic() -> Node {
        Node { cost: transporters()[0].1.cost, sides: [Connection::Normal; 6], color: None }
    }

    /// The search every send did before the cache.
    fn uncached(start: Pos, limit: usize, node: impl Fn(Pos) -> Option<Node>) -> Vec<Route> {
        let mut nodes = HashMap::from([(start, node(start).unwrap())]);
        let mut best: HashMap<Pos, (u64, Option<Pos>)> = HashMap::from([(start, (0, None))]);
        let mut open = BinaryHeap::from([Reverse((0u64, 0usize, start))]);
        let mut done: Vec<Pos> = Vec::new();
        let mut out = Vec::new();
        while let Some(Reverse((cost, len, at))) = open.pop() {
            if done.contains(&at) || best.get(&at).is_some_and(|b| b.0 < cost) {
                continue;
            }
            done.push(at);
            if done.len() > limit {
                break;
            }
            for side in Direction::ALL {
                let next = offset(at, side);
                match nodes.get(&next).copied().or_else(|| node(next)) {
                    Some(n) => {
                        nodes.insert(next, n);
                        let c = cost + n.cost;
                        if best.get(&next).is_none_or(|b| c < b.0) {
                            best.insert(next, (c, Some(at)));
                            open.push(Reverse((c, len + 1, next)));
                        }
                    }
                    None => {
                        let mut path = vec![at];
                        let mut back = best[&at].1;
                        while let Some(p) = back {
                            path.push(p);
                            back = best[&p].1;
                        }
                        path.reverse();
                        out.push(Route { path, dest: next, face: side.opposite(), side: Connection::Normal, cost: cost + 2 });
                    }
                }
            }
        }
        out.sort_by(|a, b| a.cost.cmp(&b.cost).then(a.path.len().cmp(&b.path.len())));
        out
    }

    /// A 63×63 grid of lines (every other row and column), 3,008 transporters, with an inventory
    /// on top of every 40th.
    fn grid() -> (HashMap<Pos, Node>, HashSet<Pos>) {
        let mut nodes = HashMap::new();
        for x in 0..63 {
            for z in 0..63 {
                if x % 2 == 0 || z % 2 == 0 {
                    nodes.insert([x, 0, z], basic());
                }
            }
        }
        let mut at: Vec<Pos> = nodes.keys().copied().collect();
        at.sort_unstable();
        let chests = at.iter().skip(39).step_by(40).map(|p| offset(*p, Direction::Up)).collect();
        (nodes, chests)
    }

    fn look(nodes: &HashMap<Pos, Node>, chests: &HashSet<Pos>, pos: Pos) -> Seen {
        match nodes.get(&pos) {
            Some(n) => Seen::Node(*n),
            None if chests.contains(&pos) => Seen::Inventory,
            None => Seen::Nothing,
        }
    }

    #[test]
    fn a_kept_tree_routes_a_large_network_like_a_search_and_far_cheaper() {
        let (nodes, chests) = grid();
        assert_eq!(nodes.len(), 63 * 63 - 31 * 31);
        let start = [0, 0, 0];

        let clock = Instant::now();
        let before: Vec<Route> = uncached(start, 4_096, |p| nodes.get(&p).copied());
        let old = clock.elapsed();
        let before: Vec<Route> = before.into_iter().filter(|r| chests.contains(&r.dest)).collect();

        let mut cache = Cache::default();
        let clock = Instant::now();
        cache.keep(start, None, Arc::new(Tree::search(start, SEARCH_LIMIT, None, |p| look(&nodes, &chests, p))));
        let first = clock.elapsed();
        let clock = Instant::now();
        for _ in 0..1_000 {
            let tree = cache.tree(start, None).unwrap();
            std::hint::black_box(tree.route(&tree.ends[0]));
        }
        let near = clock.elapsed() / 1_000;
        let tree = cache.tree(start, None).unwrap();
        let clock = Instant::now();
        let far = tree.route(tree.ends.last().unwrap());
        let far_time = clock.elapsed();
        println!(
            "{} transporters, {} inventories: a send before {old:?}; now {first:?} for the first, then {near:?} (to the farthest, {} blocks: {far_time:?})",
            nodes.len(),
            chests.len(),
            far.path.len()
        );

        assert_eq!(tree.ends.len(), chests.len());
        for (end, route) in tree.ends.iter().zip(&before) {
            assert_eq!((end.cost, tree.route(end).path.len()), (route.cost, route.path.len()));
        }
        assert!(near * 100 < old, "a kept tree must be far cheaper than a search");
    }

    #[test]
    fn an_inventory_at_the_end_of_a_long_line_is_found() {
        // 5,000 transporters: past the old limit, and past thousands of open sides next to air.
        let nodes: HashMap<Pos, Node> = (0..5_000).map(|x| ([x, 0, 0], basic())).collect();
        let chests = HashSet::from([[5_000, 0, 0]]);
        let tree = Tree::search([0, 0, 0], SEARCH_LIMIT, None, |p| look(&nodes, &chests, p));
        assert_eq!(tree.ends.len(), 1);
        assert_eq!(tree.route(&tree.ends[0]).path.len(), 5_000);
    }

    #[test]
    fn only_what_a_tree_looked_at_forgets_it() {
        let nodes: HashMap<Pos, Node> = (0..3).map(|x| ([x, 0, 0], basic())).collect();
        let chests = HashSet::from([[3, 0, 0]]);
        let mut cache = Cache::default();
        let fill = |cache: &mut Cache| {
            let tree = Tree::search([0, 0, 0], SEARCH_LIMIT, None, |p| {
                let seen = look(&nodes, &chests, p);
                cache.seen.insert(p, seen);
                seen
            });
            cache.keep([0, 0, 0], None, Arc::new(tree));
        };
        let kept = |cache: &mut Cache| cache.tree([0, 0, 0], None).is_some();
        fill(&mut cache);
        cache.block_changed([9, 0, 0], false);
        assert!(kept(&mut cache), "a block elsewhere");
        cache.block_changed([3, 0, 0], true);
        assert!(kept(&mut cache), "an inventory changing state");
        cache.note([1, 0, 0], basic());
        assert!(kept(&mut cache), "a transporter ticking as it was");
        cache.block_changed([1, 1, 0], false);
        assert!(!kept(&mut cache), "a block placed next to the line");
        fill(&mut cache);
        cache.note([1, 0, 0], Node { color: Some(3), ..basic() });
        assert!(!kept(&mut cache), "a transporter painted");
        fill(&mut cache);
        cache.block_changed([2, 0, 0], false);
        assert!(!kept(&mut cache), "a transporter broken");
        assert!(cache.tree([0, 0, 0], Some(3)).is_none(), "each paint has its own tree");
    }

    #[test]
    fn stacks_loaded_in_transit_count_towards_their_destination() {
        let mut item = Compound::new();
        item.insert("id".into(), mod_api::Tag::String("minecraft:cobblestone".into()));
        let s = Transit { item: item.clone(), count: 8, progress: 0, path: vec![[0, 0, 0], [1, 0, 0], [2, 0, 0]], heading: Heading::Dest, home: None, origin: None, color: None, idle: None };
        let flight = flight_of(&s).unwrap();
        let mut flights = Flights { carried: HashMap::new(), to: HashMap::new() };
        flights.set(0, [0, 0, 0], vec![flight.clone(), flight.clone()]);
        assert_eq!(flights.to(0, [2, 0, 0]), vec![(Direction::West, item.clone(), 8); 2]);
        assert!(flights.to(1, [2, 0, 0]).is_empty(), "another level");
        // One moves on to the next transporter: still two on their way.
        flights.drop_one(0, [0, 0, 0], &flight);
        flights.add(0, [1, 0, 0], flight);
        assert_eq!(flights.to(0, [2, 0, 0]).len(), 2);
        flights.set(0, [0, 0, 0], Vec::new());
        flights.set(0, [1, 0, 0], Vec::new());
        assert!(flights.to.is_empty() && flights.carried.is_empty());
    }
}
