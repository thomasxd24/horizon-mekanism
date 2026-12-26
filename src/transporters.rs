//! Logistical transporters: items travelling between inventories, and the configurator's
//! connection modes on transmitters.
//!
//! Mekanism (`LogisticalTransporterBase`, `TransporterStack`, `TransporterPathfinder`, values in
//! `docs/SOURCE_FACTS.md`): a transporter holds stacks in transit, each with a path to an
//! inventory and a progress from 0 (entering) through 50 (the middle) to 100 (leaving), raised by
//! the tier's speed each tick. At 100 a stack moves into the next transporter, or into its
//! destination; what the destination refuses goes elsewhere, else back home, else waits. A side
//! set to `pull` takes up to the tier's pull amount from the inventory there every 10 ticks
//! (3 when there was nothing, backing off up to 40 after failures). Anything that inserts into a
//! transporter (a hopper) sends the items on in the same way. The destination is the inventory
//! the cheapest path reaches, each transporter costing 50 ÷ its speed (a restrictive transporter
//! 1,000), ties going to the shorter path.
//!
//! There is no network object: a stack's path is worked out over the transporters reachable
//! from where it is (`transporter_paths` keeps what a search found until a block changes), and
//! each transporter keeps its stacks in its block entity's `transit` list, handing them to the
//! next one's list. A stack nothing takes, not even its home, wanders the line until something
//! does (`TransporterPathfinder.IdlePath`). Clients get each stack's item, progress and direction
//! when the list changes and move it along between updates.

use crate::entity_data::EntityData;
use crate::machine::Stack;
use crate::transfer;
use crate::transporter_paths::{self as paths, add_flight, drop_flight, record_flights, Seen, Tree};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, Direction, Host, HostTransaction, InteractionResult,
    ItemDisplayContext, ItemResource, ItemStack, LevelRef, LevelSide, Registrar, ResourceHandler, ServerHost, Tag, Transaction,
    ITEMS,
};
use std::sync::{Arc, OnceLock};

/// A transmitter side's mode, which the configurator steps through (`ConnectionType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Normal,
    Push,
    Pull,
    None,
}

impl Connection {
    fn of(byte: u8) -> Self {
        match byte {
            1 => Connection::Push,
            2 => Connection::Pull,
            3 => Connection::None,
            _ => Connection::Normal,
        }
    }
    fn byte(self) -> u8 {
        self as u8
    }
    /// The configurator's next mode.
    pub fn next(self) -> Self {
        Connection::of((self.byte() + 1) % 4)
    }
    /// Others may insert into it (`canAccept`).
    pub fn can_accept(self) -> bool {
        matches!(self, Connection::Normal | Connection::Pull)
    }
    /// It sends out on this side (`canSendTo`).
    pub fn can_send(self) -> bool {
        matches!(self, Connection::Normal | Connection::Push)
    }
    fn name(self) -> &'static str {
        match self {
            Connection::Normal => "normal",
            Connection::Push => "push",
            Connection::Pull => "pull",
            Connection::None => "none",
        }
    }
}

/// Where `side` is in `Direction::ALL` (down, up, north, south, west, east).
pub fn side_index(side: Direction) -> usize {
    Direction::ALL.iter().position(|d| *d == side).unwrap_or(0)
}

/// The names of `Direction::ALL`, as the block's state properties.
pub const SIDE_NAMES: [&str; 6] = ["down", "up", "north", "south", "west", "east"];

/// The box a painted stack travels in.
const BOX: &str = "mekanism:block/transporter_box";

/// A transmitter's side modes, saved as `connections` (all `normal` when unset).
pub fn connections(nbt: &Compound) -> [Connection; 6] {
    let mut out = [Connection::Normal; 6];
    if let Some(Tag::ByteArray(bytes)) = nbt.get(&"connections".into()) {
        for (slot, b) in out.iter_mut().zip(bytes) {
            *slot = Connection::of(*b);
        }
    }
    out
}

fn connections_tag(types: &[Connection; 6]) -> Tag {
    Tag::ByteArray(types.iter().map(|c| c.byte()).collect())
}

/// A transporter tier: items a pull takes, progress a tick (100 is a block), and what a path
/// through it costs (`TransporterTier`; `getCost` is ultimate's speed over its own).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tier {
    pub pull: u32,
    pub speed: i32,
    /// Twice Mekanism's cost, so every tier's is whole.
    pub cost: u64,
}

/// One of `TierConfig`'s four transporter tiers.
fn tier(i: usize) -> Tier {
    use crate::config::tiers::{TRANSPORTER_PULL, TRANSPORTER_SPEED};
    let speed = TRANSPORTER_SPEED[i].get();
    Tier { pull: TRANSPORTER_PULL[i].get() as u32, speed: speed as i32, cost: (2 * TRANSPORTER_SPEED[3].get() / speed).max(1) as u64 }
}

pub fn transporters() -> [(&'static str, Tier); 6] {
    [
        ("mekanism:basic_logistical_transporter", tier(0)),
        ("mekanism:advanced_logistical_transporter", tier(1)),
        ("mekanism:elite_logistical_transporter", tier(2)),
        ("mekanism:ultimate_logistical_transporter", tier(3)),
        // Basic, at a cost of 1,000 (`RestrictiveTransporter`).
        ("mekanism:restrictive_transporter", Tier { cost: 2_000, ..tier(0) }),
        // Basic, each side gated by redstone (`DiversionTransporter`, see `diversion`).
        ("mekanism:diversion_transporter", tier(0)),
    ]
}

const DIVERSION: &str = "mekanism:diversion_transporter";

/// A diversion transporter's side modes (`DiversionControl`: 0 always, 1 with a signal, 2
/// without), saved as `diversion`.
pub fn diversion(nbt: &Compound) -> [u8; 6] {
    let mut out = [0; 6];
    if let Some(Tag::ByteArray(bytes)) = nbt.get(&"diversion".into()) {
        for (slot, b) in out.iter_mut().zip(bytes) {
            *slot = (*b).min(2);
        }
    }
    out
}

/// `modeReqsMet`: whether a side in `mode` connects while the transporter is `powered`.
pub fn diversion_allows(mode: u8, powered: bool) -> bool {
    match mode {
        1 => powered,
        2 => !powered,
        _ => true,
    }
}

/// The sides as they act now: a diversion transporter's sides whose redstone condition isn't
/// met act as `none` (`canConnect`, `exposesInsertCap`).
pub fn sides_now(host: &dyn Host, level: LevelRef, pos: [i32; 3], nbt: &Compound) -> [Connection; 6] {
    let mut sides = connections(nbt);
    let modes = diversion(nbt);
    if modes.iter().any(|m| *m != 0) && level.block(host, pos).is_some_and(|b| b.id(host) == DIVERSION) {
        let powered = level.has_neighbor_signal(host, pos);
        for (side, mode) in sides.iter_mut().zip(modes) {
            if !diversion_allows(mode, powered) {
                *side = Connection::None;
            }
        }
    }
    sides
}

/// Where a diversion transporter keeps the sides its clients draw.
const SHOWN: &str = "shown";

/// What `SHOWN` has to become for `sides` (as they act now), if it isn't already. A transporter
/// without side modes has none.
fn shown_sides(nbt: &Compound, sides: &[Connection; 6]) -> Option<Tag> {
    let had = nbt.get(&SHOWN.into());
    if had.is_none() && diversion(nbt) == [0; 6] {
        return None;
    }
    let want = connections_tag(sides);
    (had != Some(&want)).then_some(want)
}

/// The pull back-off after `failures` failed pulls in a row: e^n ticks, at most 40.
pub fn pull_delay(failures: u32) -> i32 {
    (f64::from(failures).exp() as i32).min(40)
}

/// A transporter as a path search sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Node {
    pub cost: u64,
    pub sides: [Connection; 6],
    /// Its paint (an index into `COLORS`), if any.
    pub color: Option<u8>,
}

/// Mekanism's `EnumColor`, in its order: the translation suffix and RGB. Transporters and
/// sorter filters are painted with these.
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

/// `TransporterUtils.increment`: none, then each colour, then none again.
pub fn next_color(color: Option<u8>) -> Option<u8> {
    match color {
        None => Some(0),
        Some(c) if usize::from(c) + 1 >= COLORS.len() => None,
        Some(c) => Some(c + 1),
    }
}

/// A saved paint (`color`, a byte; absent or negative for none).
pub fn color_of(nbt: &Compound) -> Option<u8> {
    match nbt.get(&"color".into()) {
        Some(Tag::Byte(b)) if *b >= 0 && (*b as usize) < COLORS.len() => Some(*b as u8),
        _ => None,
    }
}

/// Whether a stack painted `stack` may cross a transporter painted `transporter`
/// (`TransporterPathfinder`: a painted transporter carries only its own colour).
pub fn passes(transporter: Option<u8>, stack: Option<u8>) -> bool {
    transporter.is_none() || transporter == stack
}

/// Two transporters join unless both are painted and differ (`isValidTransmitterBasic`).
pub fn colors_join(a: Option<u8>, b: Option<u8>) -> bool {
    a.is_none() || b.is_none() || a == b
}

/// A way from a transporter to a block next to the network: the transporters to cross (the
/// start first), the block, the face of the block it enters by, the mode of the last
/// transporter's side towards it, and its cost.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub path: Vec<[i32; 3]>,
    pub dest: [i32; 3],
    pub face: Direction,
    pub side: Connection,
    pub cost: u64,
}

pub fn offset(pos: [i32; 3], side: Direction) -> [i32; 3] {
    transfer::offset(pos, side)
}

fn between(from: [i32; 3], to: [i32; 3]) -> Option<Direction> {
    Direction::ALL.into_iter().find(|d| offset(from, *d) == to)
}

/// The way a stack nothing takes wanders from `start`, and the side it wanders towards
/// (`TransporterPathfinder.IdlePath`): straight on in `dir` while it can, else straight along
/// the first other side with a transporter, turning back only as a last resort. With no
/// transporter around, towards any connected side but the one it moves to (`moving`). `None`
/// when no side is connected.
pub fn idle_path(start: [i32; 3], dir: Option<Direction>, moving: Direction, color: Option<u8>, mut node: impl FnMut([i32; 3]) -> Option<Node>) -> Option<(Vec<[i32; 3]>, Direction)> {
    let first = node(start)?;
    let mut step = |from: Node, at: [i32; 3], side: Direction| {
        node(offset(at, side)).filter(|n| {
            from.sides[side_index(side)] != Connection::None && n.sides[side_index(side.opposite())] != Connection::None && passes(n.color, color) && colors_join(from.color, n.color)
        })
    };
    let back = dir.map(Direction::opposite);
    let ahead = dir.into_iter().chain(Direction::ALL.into_iter().filter(|d| Some(*d) != back)).chain(back);
    for side in ahead {
        let (mut path, mut from) = (vec![start], first);
        while let Some(n) = step(from, path[path.len() - 1], side) {
            path.push(offset(path[path.len() - 1], side));
            from = n;
        }
        if path.len() > 1 {
            return Some((path, side));
        }
    }
    let closest = dir.unwrap_or(moving);
    let side = Direction::ALL.into_iter().find(|d| *d != closest && first.sides[side_index(*d)] != Connection::None)?;
    Some((vec![start, offset(start, side)], side))
}

/// Where a stack is heading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heading {
    /// To an inventory that takes it.
    Dest,
    /// Back to where it came from, as nothing else takes it.
    Home,
    /// Nowhere: it waits in its transporter and looks again each pass.
    Idle,
}

/// A stack in transit.
#[derive(Clone, Debug, PartialEq)]
pub struct Transit {
    /// The item, as saved (`ItemStack::to_nbt` of one).
    pub item: Compound,
    pub count: u32,
    pub progress: i32,
    /// The transporters it crosses, from the one it entered the line at, then its destination.
    pub path: Vec<[i32; 3]>,
    pub heading: Heading,
    /// The inventory it came from, and that inventory's face towards the line.
    pub home: Option<([i32; 3], Direction)>,
    /// Where it came into the first transporter of its path from.
    pub origin: Option<[i32; 3]>,
    /// Its paint (`TransporterStack.color`), if any.
    pub color: Option<u8>,
    /// The side it wanders towards while nothing takes it (`TransporterStack.idleDir`).
    pub idle: Option<Direction>,
}

impl Transit {
    fn index(&self, pos: [i32; 3]) -> Option<usize> {
        self.path.iter().position(|p| *p == pos)
    }
    /// The block it goes to after `pos`.
    pub fn next(&self, pos: [i32; 3]) -> Option<[i32; 3]> {
        let i = self.index(pos)?;
        self.path.get(i + 1).copied()
    }
    /// The block it came into `pos` from.
    pub fn prev(&self, pos: [i32; 3]) -> Option<[i32; 3]> {
        match self.index(pos)? {
            0 => self.origin,
            i => self.path.get(i - 1).copied(),
        }
    }
    /// Whether `next(pos)` is its destination rather than a transporter.
    pub fn is_final(&self, pos: [i32; 3]) -> bool {
        self.heading != Heading::Idle && self.index(pos).is_some_and(|i| i + 2 == self.path.len())
    }
    /// The way it moves through `pos` now (`TransporterStack.getSide`).
    fn moving(&self, pos: [i32; 3]) -> Direction {
        let side = if self.progress < 50 { self.prev(pos).and_then(|p| between(p, pos)) } else { self.next(pos).and_then(|n| between(pos, n)) };
        side.unwrap_or(Direction::Down)
    }
    /// It enters the transporter after `pos`: the way behind it is forgotten.
    fn passed(&mut self, pos: [i32; 3]) {
        if let Some(i) = self.index(pos) {
            self.path.drain(..=i);
            self.origin = Some(pos);
        }
    }

    fn write(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("item".into(), Tag::Compound(self.item.clone()));
        c.insert("count".into(), Tag::Int(self.count as i32));
        c.insert("progress".into(), Tag::Int(self.progress));
        c.insert("path".into(), Tag::IntArray(self.path.iter().flatten().copied().collect()));
        c.insert("heading".into(), Tag::Byte(self.heading as i8));
        if let Some((p, face)) = self.home {
            c.insert("home".into(), Tag::IntArray(vec![p[0], p[1], p[2], side_index(face) as i32]));
        }
        if let Some(p) = self.origin {
            c.insert("origin".into(), Tag::IntArray(p.to_vec()));
        }
        if let Some(color) = self.color {
            c.insert("color".into(), Tag::Byte(color as i8));
        }
        if let Some(side) = self.idle {
            c.insert("idle".into(), Tag::Byte(side_index(side) as i8));
        }
        c
    }

    fn read(c: &Compound) -> Option<Self> {
        let Some(Tag::Compound(item)) = c.get(&"item".into()) else { return None };
        let int = |k: &str| match c.get(&k.into()) {
            Some(Tag::Int(v)) => Some(*v),
            _ => None,
        };
        let ints = |k: &str| match c.get(&k.into()) {
            Some(Tag::IntArray(v)) => v.clone(),
            _ => Vec::new(),
        };
        let count = int("count").filter(|c| *c > 0)? as u32;
        let path: Vec<[i32; 3]> = ints("path").as_chunks::<3>().0.to_vec();
        let heading = match c.get(&"heading".into()) {
            Some(Tag::Byte(1)) => Heading::Home,
            Some(Tag::Byte(2)) => Heading::Idle,
            _ => Heading::Dest,
        };
        let home = match ints("home").as_slice() {
            [x, y, z, f] => Direction::ALL.get(*f as usize).map(|d| ([*x, *y, *z], *d)),
            _ => None,
        };
        let origin = match ints("origin").as_slice() {
            [x, y, z] => Some([*x, *y, *z]),
            _ => None,
        };
        let idle = match c.get(&"idle".into()) {
            Some(Tag::Byte(b)) => usize::try_from(*b).ok().and_then(|i| Direction::ALL.get(i)).copied(),
            _ => None,
        };
        Some(Self { item: item.clone(), count, progress: int("progress").unwrap_or(0).clamp(0, 100), path, heading, home, origin, color: color_of(c), idle })
    }
}

/// A stack on its way to an inventory: the inventory and its face, the item and how many.
pub type Flight = (([i32; 3], Direction), Compound, u32);

/// Where `s` is heading, if to an inventory or home (`Path.hasTarget`): the inventory and its
/// face toward the line.
pub fn flight_of(s: &Transit) -> Option<Flight> {
    if s.heading == Heading::Idle || s.path.len() < 2 {
        return None;
    }
    let dest = s.path[s.path.len() - 1];
    let face = between(dest, s.path[s.path.len() - 2])?;
    Some(((dest, face), s.item.clone(), s.count))
}

pub fn read_transit(nbt: &Compound) -> Vec<Transit> {
    match nbt.get(&"transit".into()) {
        Some(Tag::List(list)) => list.iter().filter_map(|t| if let Tag::Compound(c) = t { Transit::read(c) } else { None }).collect(),
        _ => Vec::new(),
    }
}

fn transit_tag(list: &[Transit]) -> Tag {
    Tag::List(list.iter().map(|t| Tag::Compound(t.write())).collect())
}

/// How far a stack at `progress` moves this tick: the new progress, whether it passed the
/// middle, and whether it reached the far side.
pub fn advance(progress: i32, speed: i32) -> (i32, bool, bool) {
    let next = progress + speed;
    (next, progress < 50 && next >= 50, next >= 100)
}

/// Where a stack at `progress` is drawn, from the block's corner: from the side it came in by
/// to the middle, then on to the side it leaves by.
pub fn draw_position(progress: f32, from: Option<Direction>, to: Option<Direction>) -> [f32; 3] {
    let (side, along) = if progress < 50.0 { (from, (50.0 - progress) / 100.0) } else { (to, (progress - 50.0) / 100.0) };
    let n = side.map_or([0, 0, 0], |d| d.normal());
    [0.5 + n[0] as f32 * along, 0.5 + n[1] as f32 * along, 0.5 + n[2] as f32 * along]
}

/// The transporters, in [`transporters`]' order: the tier's numbers are read when used.
static KEYS: OnceLock<Vec<BlockKey>> = OnceLock::new();
static CONDUCTOR_KEYS: OnceLock<Vec<BlockKey>> = OnceLock::new();

fn tier_of(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Tier> {
    let block = level.block(host, pos)?;
    KEYS.get()?.iter().position(|k| *k == block).map(|i| transporters()[i].1)
}

/// The `block_changed` hook: forgets the paths past the block, and what a transporter there
/// carried.
pub fn block_changed(event: &mod_api::BlockChangedEvent) {
    let (old, new) = (event.old.block(), event.new.block());
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    paths::block_changed(pos, old == new);
    if old != new && KEYS.get().is_some_and(|keys| keys.contains(&old)) {
        paths::carrier_gone(pos);
    }
}

/// A ticking transporter: its position, path cost, sides and paint.
type Ticking = Option<([i32; 3], u64, [Connection; 6], Option<u8>)>;

thread_local! {
    /// The transporter ticking now, and its sides: while it ticks it is out of the world, so
    /// `block_entity` finds nothing at its own position.
    static TICKING: std::cell::Cell<Ticking> = const { std::cell::Cell::new(None) };
    /// The block sending into a line now. A machine ejecting from its own tick is out of the
    /// world too: seen as nothing, lines feeding it would never find it again (the search's
    /// result is kept until its block changes).
    static SENDING: std::cell::Cell<Option<[i32; 3]>> = const { std::cell::Cell::new(None) };
}

fn node_at(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<Node> {
    if let Some((at, cost, sides, color)) = TICKING.with(|t| t.get())
        && at == pos
    {
        return Some(Node { cost, sides, color });
    }
    let tier = tier_of(&*host, level, pos)?;
    let data = host.block_entity(level, pos)?.data(&*host)?;
    Some(Node { cost: tier.cost, sides: sides_now(&*host, level, pos, &data), color: color_of(&data) })
}

/// What a path search sees at `pos`.
fn look(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Seen {
    if let Some(node) = node_at(host, level, pos) {
        return Seen::Node(node);
    }
    if SENDING.with(std::cell::Cell::get) == Some(pos) {
        return Seen::Inventory;
    }
    // A block entity may offer its inventory later without its block changing, and so may
    // whatever an unloaded chunk holds.
    let maybe = level.block(&*host, pos).is_none()
        || host.block_entity(level, pos).is_some()
        || Direction::ALL.into_iter().any(|face| level.capability(host, &ITEMS, pos, Some(face)).is_some());
    if maybe { Seen::Inventory } else { Seen::Nothing }
}

/// The paths from `start` for a stack painted `color`.
fn tree(host: &mut dyn ServerHost, level: LevelRef, start: [i32; 3], color: Option<u8>) -> Arc<Tree> {
    paths::tree(level, start, color, |p| look(host, level, p))
}

/// How much of `count` of `resource` the inventory at `pos` takes through `face`, tried and
/// undone. `color` is the stack's paint, checked against the face's input colour; `None` when
/// forced (sent home). `predict` counts what is already on its way there first.
#[allow(clippy::too_many_arguments)]
fn would_take(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], face: Direction, resource: &ItemResource, count: u32, color: Option<Option<u8>>, predict: bool) -> u32 {
    if let Some(color) = color
        && !crate::sides::accepts_color(host, level, pos, face, color)
    {
        return 0;
    }
    let Some(cap) = level.capability(host, &ITEMS, pos, Some(face)) else { return 0 };
    // What is already heading there goes in first (`TransporterManager.getPredictedInsert`),
    // whatever face it enters by, as faces may share slots.
    let ahead: Vec<(Direction, ItemResource, u32)> = if predict { paths::flights_to(level, pos) } else { Vec::new() }
        .into_iter()
        .filter_map(|(f, item, n)| ItemStack::from_nbt(&*host, &item).map(|s| (f, ItemResource::of(&s), n)))
        .collect();
    let tried: Result<(), u32> = host.transaction(|h, tx| {
        for (f, r, n) in &ahead {
            let went = cap.insert_any(h, tx, r, *n);
            // No room even for what is coming, unless it comes to slots this face doesn't reach.
            if went < *n && (went > 0 || *f == face) {
                return Err(0);
            }
        }
        Err(cap.insert_any(h, tx, resource, count))
    });
    tried.err().unwrap_or(0).min(count)
}

/// The cheapest inventory next to the line at `start` that takes some of the stack (not its
/// home face), and how much it takes.
fn find_destination(host: &mut dyn ServerHost, level: LevelRef, start: [i32; 3], resource: &ItemResource, count: u32, home: Option<([i32; 3], Direction)>, color: Option<u8>) -> Option<(Route, u32)> {
    destinations(host, level, start, resource, count, home, color, 1, false).into_iter().next()
}

/// The inventories next to the line that take at least `min` of the stack, cheapest first: the
/// first only, or (`all`) every one (`TransporterPathfinder.getPaths`).
#[allow(clippy::too_many_arguments)]
fn destinations(host: &mut dyn ServerHost, level: LevelRef, start: [i32; 3], resource: &ItemResource, count: u32, home: Option<([i32; 3], Direction)>, color: Option<u8>, min: u32, all: bool) -> Vec<(Route, u32)> {
    let tree = tree(host, level, start, color);
    let mut out = Vec::new();
    for end in tree.ends.iter().filter(|e| e.mode.can_send() && Some((e.dest(), e.face())) != home) {
        let took = would_take(host, level, end.dest(), end.face(), resource, count, Some(color), true);
        if took >= min.max(1) {
            out.push((tree.route(end), took));
            if !all {
                break;
            }
        }
    }
    out
}

/// A round-robin outputter's pick among `dests` (`getNewRRPath`): the stored target when it is
/// among them, else the first; and the target to store for next time (the one after it).
pub fn pick_round_robin<T: PartialEq + Copy>(dests: &[T], target: Option<T>) -> Option<(usize, T)> {
    let n = dests.len();
    if n == 0 {
        return None;
    }
    if n > 1
        && let Some(i) = target.and_then(|t| dests.iter().position(|d| *d == t))
    {
        return Some((i, dests[(i + 1) % n]));
    }
    Some((0, if n > 1 { dests[1] } else { dests[0] }))
}

/// A way back to `home` that takes the stack, through any side not set to `none`.
fn find_home(host: &mut dyn ServerHost, level: LevelRef, start: [i32; 3], resource: &ItemResource, count: u32, home: ([i32; 3], Direction), color: Option<u8>) -> Option<Route> {
    let tree = tree(host, level, start, color);
    let end = tree.ends.iter().find(|e| (e.dest(), e.face()) == home)?;
    // Sent home, a stack goes back whatever its colour (`force`).
    (would_take(host, level, home.0, home.1, resource, count, None, false) > 0).then(|| tree.route(end))
}

fn resource_of(host: &dyn Host, s: &Transit) -> Option<(ItemStack, ItemResource)> {
    let stack = ItemStack::from_nbt(host, &s.item)?;
    let resource = ItemResource::of(&stack);
    Some((stack, resource))
}

/// A new path for `s` from `pos`: a destination, else home, else wandering (`recalculate`).
/// False when it can go nowhere at all: it drops out of the line.
fn recalculate(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], s: &mut Transit) -> bool {
    drop_flight(level, pos, s);
    let moving = s.moving(pos);
    let Some((_, resource)) = resource_of(&*host, s) else {
        s.path = vec![pos];
        s.heading = Heading::Idle;
        return true;
    };
    if let Some((route, _)) = find_destination(host, level, pos, &resource, s.count, s.home, s.color) {
        s.path = route.path;
        s.path.push(route.dest);
        s.heading = Heading::Dest;
        s.idle = None;
        add_flight(level, pos, s);
        return true;
    }
    if let Some(home) = s.home {
        if let Some(route) = find_home(host, level, pos, &resource, s.count, home, s.color) {
            s.path = route.path;
            s.path.push(route.dest);
            s.heading = Heading::Home;
            s.idle = None;
            add_flight(level, pos, s);
            return true;
        }
        s.home = None;
    }
    s.heading = Heading::Idle;
    let Some((path, side)) = idle_path(pos, s.idle, moving, s.color, |p| node_at(host, level, p)) else { return false };
    s.path = path;
    s.idle = Some(side);
    true
}

/// Puts `s` into the transporter at `pos`'s list (it has entered it).
fn hand_to(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], s: Transit) -> bool {
    let Some(entity) = host.block_entity(level, pos) else { return false };
    let Some(data) = entity.data(&*host) else { return false };
    let mut list = read_transit(&data);
    list.push(s.clone());
    let mut patch = Compound::new();
    patch.insert("transit".into(), transit_tag(&list));
    patch.insert("synced".into(), Tag::Long(level.game_time(&*host).unwrap_or(0)));
    if entity.merge(host, patch).is_err() {
        return false;
    }
    add_flight(level, pos, &s);
    level.send_block_updated(host, pos);
    true
}

fn drop_stack(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], s: &Transit) {
    if let Some((stack, _)) = resource_of(&*host, s) {
        let _ = level.pop_resource(host, pos, stack.with_count(s.count));
    }
}

/// Whether the transporters at `a` and `b` join (neither side `none`).
fn joined(host: &mut dyn ServerHost, level: LevelRef, a: [i32; 3], a_sides: &[Connection; 6], b: [i32; 3], color: Option<u8>) -> bool {
    let Some(side) = between(a, b) else { return false };
    a_sides[side_index(side)] != Connection::None
        && node_at(host, level, b).is_some_and(|n| n.sides[side_index(side.opposite())] != Connection::None && passes(n.color, color))
}

/// One pull from the inventory on `side`: the first item (from the last slot) that some
/// destination takes, up to `pull` of it. `None` when there was nothing to pull.
fn try_pull(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], side: Direction, pull: u32, color: Option<u8>) -> Option<Option<Transit>> {
    let source = offset(pos, side);
    let face = side.opposite();
    let cap = level.capability(host, &ITEMS, source, Some(face))?;
    let mut tried: Vec<ItemResource> = Vec::new();
    let mut any = false;
    for slot in (0..cap.size(host)).rev() {
        let Some(resource) = cap.resource(host, slot) else { continue };
        if cap.amount(host, slot) == 0 || tried.contains(&resource) {
            continue;
        }
        tried.push(resource.clone());
        let r = resource.clone();
        let can: Result<(), u32> = host.transaction(|h, tx| Err(cap.extract(h, tx, slot, &r, pull)));
        let can = can.err().unwrap_or(0).min(pull);
        if can == 0 {
            continue;
        }
        any = true;
        let home = Some((source, face));
        let Some((route, took)) = find_destination(host, level, pos, &resource, can, home, color) else { continue };
        let got: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, slot, &resource, took)));
        let got = got.unwrap_or(0);
        if got == 0 {
            continue;
        }
        let item = resource.to_stack(1).and_then(|s| s.to_nbt(&*host))?;
        let mut path = route.path;
        path.push(route.dest);
        let s = Transit { item, count: got, progress: 0, path, heading: Heading::Dest, home, origin: Some(source), color, idle: None };
        // Counted at once: another side may pull for the same inventory this tick.
        add_flight(level, pos, &s);
        return Some(Some(s));
    }
    any.then_some(None)
}

/// The transporter at this place in [`transporters`].
struct Transporter(usize);

impl Transporter {
    fn tier(&self) -> Tier {
        transporters()[self.0].1
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for Transporter {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Transporter {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        nbt.insert("transit".into(), Tag::List(Vec::new()));
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_on_load(&self, host: mod_api::HostSide, event: &mut mod_api::BlockEntityOnLoadEvent) {
        if let mod_api::HostSide::Server(host) = host {
            let list = event.entity.data(&*host).map(|d| read_transit(&d)).unwrap_or_default();
            paths::loaded(event.level, event.pos, &list);
        }
    }

    fn on_chunk_unloaded(&self, host: mod_api::HostSide, event: &mut mod_api::OnChunkUnloadedEvent<'_>) {
        if let mod_api::HostSide::Server(host) = host
            && let Some(level) = host.level(host.dimension())
        {
            paths::gone(level, event.pos);
        }
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = event.entity.nbt.clone();
        let mut nbt = before.clone();
        let sides = sides_now(&*host, level, pos, &nbt);
        let color = color_of(&nbt);
        let mut list = read_transit(&nbt);
        let mut changed = false;
        let tier = self.tier();
        TICKING.with(|t| t.set(Some((pos, tier.cost, sides, color))));
        paths::note(level, pos, Node { cost: tier.cost, sides, color });
        struct Clear;
        impl Drop for Clear {
            fn drop(&mut self) {
                TICKING.with(|t| t.set(None));
            }
        }
        let _clear = Clear;

        // A diversion transporter's arms follow its redstone (`onNeighborBlockChange`): clients
        // are told the sides as they act now.
        if let Some(shown) = shown_sides(&nbt, &sides) {
            let mut old = Compound::new();
            old.insert("connections".into(), nbt.get(&SHOWN.into()).cloned().unwrap_or_else(|| connections_tag(&[Connection::Normal; 6])));
            let old = connections(&old);
            for (i, side) in Direction::ALL.into_iter().enumerate() {
                // The transporter beside loses or gets back its arm toward this side.
                if (old[i] == Connection::None) != (sides[i] == Connection::None) {
                    crate::transmitter_model::touch_neighbour(host, level, pos, side);
                }
            }
            nbt.insert(SHOWN.into(), shown);
            changed = true;
        }

        // Pulling from inventories on `pull` sides.
        if sides.contains(&Connection::Pull) {
            let int = |k: &str| match nbt.get(&k.into()) {
                Some(Tag::Int(v)) => *v,
                _ => 0,
            };
            let mut delay = int("delay");
            let mut failures = int("failures").max(0) as u32;
            if delay > 0 {
                delay -= 1;
            } else {
                delay = 3;
                for side in Direction::ALL.into_iter().filter(|d| sides[side_index(*d)] == Connection::Pull) {
                    match try_pull(host, level, pos, side, tier.pull, color) {
                        Some(Some(s)) => {
                            list.push(s);
                            changed = true;
                            delay = 10;
                            failures = 0;
                        }
                        Some(None) => {
                            failures += 1;
                            delay = pull_delay(failures);
                        }
                        None => {}
                    }
                }
            }
            nbt.insert("delay".into(), Tag::Int(delay));
            nbt.insert("failures".into(), Tag::Int(failures.min(64) as i32));
        }

        // Moving what is in transit.
        let mut kept = Vec::with_capacity(list.len());
        for mut s in list {
            if s.index(pos).is_none() {
                s.path = vec![pos];
                s.heading = Heading::Idle;
            }
            let (progress, middle, end) = advance(s.progress, tier.speed);
            s.progress = progress;
            if end {
                let mut bounced = None;
                if let Some(next) = s.next(pos) {
                    let side = between(pos, next);
                    if s.is_final(pos) {
                        let open = side.is_some_and(|d| if s.heading == Heading::Home { sides[side_index(d)] != Connection::None } else { sides[side_index(d)].can_send() });
                        let went = match (open, side, resource_of(&*host, &s)) {
                            (true, Some(d), Some((_, resource))) if s.heading == Heading::Home || crate::sides::accepts_color(host, level, next, d.opposite(), s.color) => match level.capability(host, &ITEMS, next, Some(d.opposite())) {
                                Some(cap) => {
                                    let count = s.count;
                                    let r: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert_any(h, tx, &resource, count)));
                                    r.unwrap_or(0).min(count)
                                }
                                None => 0,
                            },
                            _ => 0,
                        };
                        changed = true;
                        drop_flight(level, pos, &s);
                        if went == s.count {
                            continue;
                        }
                        s.count -= went;
                        add_flight(level, pos, &s);
                    } else if joined(host, level, pos, &sides, next, s.color) {
                        let mut moving = s.clone();
                        moving.progress %= 100;
                        moving.passed(pos);
                        if hand_to(host, level, next, moving) {
                            drop_flight(level, pos, &s);
                            changed = true;
                            continue;
                        }
                    }
                    bounced = Some(next);
                }
                changed = true;
                if !recalculate(host, level, pos, &mut s) {
                    drop_stack(host, level, pos, &s);
                    continue;
                }
                // Turned back at the next block, it comes in again from there; otherwise it
                // starts again from the middle.
                s.progress = if bounced.is_some() { 0 } else { 50 };
                if bounced.is_some() {
                    s.origin = bounced;
                }
            } else if middle {
                // Past the middle: make sure the way on is still open, and its end still takes it
                // (`TransporterUtils.canInsert`).
                let open = match s.next(pos) {
                    None => false,
                    Some(next) if s.is_final(pos) => {
                        let home = s.heading == Heading::Home;
                        between(pos, next).is_some_and(|d| {
                            let mode = sides[side_index(d)];
                            (if home { mode != Connection::None } else { mode.can_send() })
                                && resource_of(&*host, &s).is_some_and(|(_, r)| would_take(host, level, next, d.opposite(), &r, s.count, (!home).then_some(s.color), false) > 0)
                        })
                    }
                    // Wandering in a transporter with none around it.
                    Some(next) if s.heading == Heading::Idle && s.path.len() == 2 && tier_of(&*host, level, next).is_none() => between(pos, next).is_some_and(|d| sides[side_index(d)].can_send()),
                    Some(next) => joined(host, level, pos, &sides, next, s.color),
                };
                if !open {
                    changed = true;
                    if !recalculate(host, level, pos, &mut s) {
                        drop_stack(host, level, pos, &s);
                        continue;
                    }
                }
            }
            kept.push(s);
        }
        record_flights(level, pos, &kept);
        nbt.insert("transit".into(), transit_tag(&kept));
        if changed {
            nbt.insert("synced".into(), Tag::Long(level.game_time(&*host).unwrap_or(0)));
            level.send_block_updated(host, pos);
        }
        if nbt == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            event.entity.nbt = nbt;
        }
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let pos = event.pos;
        let nbt = &event.entity.nbt;
        let view: Vec<Tag> = read_transit(nbt)
            .iter()
            .map(|s| {
                let dir = |p: Option<[i32; 3]>| p.and_then(|p| between(pos, p)).map_or(-1, |d| side_index(d) as i8);
                let mut c = Compound::new();
                let mut item = s.item.clone();
                item.insert("count".into(), Tag::Int(s.count.min(99) as i32));
                c.insert("item".into(), Tag::Compound(item));
                c.insert("progress".into(), Tag::Int(s.progress));
                c.insert("from".into(), Tag::Byte(dir(s.prev(pos))));
                c.insert("to".into(), Tag::Byte(dir(s.next(pos))));
                if let Some(color) = s.color {
                    c.insert("color".into(), Tag::Byte(color as i8));
                }
                Tag::Compound(c)
            })
            .collect();
        let mut tag = crate::transmitter_model::update_tag(nbt);
        if let Some(shown) = nbt.get(&SHOWN.into()) {
            tag.insert("connections".into(), shown.clone());
        }
        tag.insert("view".into(), Tag::List(view));
        tag.insert("synced".into(), nbt.get(&"synced".into()).cloned().unwrap_or(Tag::Long(0)));
        if let Some(color) = color_of(nbt) {
            tag.insert("color".into(), Tag::Byte(color as i8));
        }
        Some(tag)
    }

    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        // Arms by side mode, and paint: Mekanism's coloured glass over every side
        // (`TransmitterBlockStateModel`'s glass parts, tinted by `EnumColor`).
        let drawn = crate::transmitter_model::submit(host, event, color_of(&event.entity.nbt));
        let nbt = &event.entity.nbt;
        let view = match nbt.get(&"view".into()) {
            Some(Tag::List(view)) if !view.is_empty() && crate::transmitter_model::contents_drawn() => view,
            _ => {
                // Nothing moving: what was drawn stays until the block entity changes.
                if drawn {
                    event.draw.keep();
                }
                return;
            }
        };
        let synced = match nbt.get(&"synced".into()) {
            Some(Tag::Long(t)) => *t,
            _ => 0,
        };
        let draw = &mut *event.draw;
        let elapsed = ((draw.game_time() - synced).clamp(0, 200)) as f32 + draw.partial();
        for (i, entry) in view.iter().enumerate() {
            let Tag::Compound(c) = entry else { continue };
            let Some(Tag::Compound(item)) = c.get(&"item".into()) else { continue };
            let Some(stack) = ItemStack::from_nbt(host, item) else { continue };
            let progress = match c.get(&"progress".into()) {
                Some(Tag::Int(p)) => *p as f32,
                _ => 0.0,
            };
            let dir = |k: &str| match c.get(&k.into()) {
                Some(Tag::Byte(b)) if *b >= 0 => Direction::ALL.get(*b as usize).copied(),
                _ => None,
            };
            let to = dir("to");
            // A stack with nowhere to go waits in the middle.
            let limit = if to.is_some() { 100.0 } else { 50.0 };
            let at = draw_position((progress + self.tier().speed as f32 * elapsed).min(limit), dir("from"), to);
            draw.push();
            draw.translate(at);
            if let Some(Tag::Byte(c)) = c.get(&"color".into())
                && let Some((_, rgb)) = COLORS.get(*c as usize)
            {
                // A painted stack travels in a box of its colour (`RenderLogisticalTransporter`).
                draw.cube([-3.0, -3.0, -3.0], [3.0, 3.0, 3.0], [Some(mod_api::CubeFace::new(BOX)); 6], *rgb);
            }
            draw.scale([0.6, 0.6, 0.6]);
            draw.item(&stack, ItemDisplayContext::Fixed, None, i as i32);
            draw.pop();
        }
    }
}

/// A sneaking right-click with a configurator on a transporter or conductor steps the side the
/// player points at (the arm under the cursor, else the face clicked) to its next mode
/// (`onSneakRightClick`); on a transporter's core, where that face is connected, it paints the
/// transporter the next colour instead (`onConfigure`). None for another block or a player not
/// sneaking.
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], hit: &mod_api::BlockHit, player: u128) -> Option<InteractionResult> {
    let player = host.player(player)?;
    if player.entity().is_shift_key_down(&*host) != Some(true) {
        return divert(host, pos, hit, player);
    }
    let level = player.level(&*host)?;
    let block = level.block(&*host, pos)?;
    let transporter = KEYS.get()?.contains(&block);
    let core = if transporter {
        0.25
    } else if CONDUCTOR_KEYS.get()?.contains(&block) {
        0.1875
    } else if let Some(core) = crate::logistics::arm_core(block) {
        core
    } else if block.id(&*host).ends_with("_universal_cable") {
        // Cables take the modes too; they only change the arms drawn (B58).
        0.1875
    } else {
        return None;
    };
    let local = [0, 1, 2].map(|i| hit.point[i] - f64::from(pos[i]) - 0.5);
    let side = side_pointed_at(local, hit.face, core)?;
    let entity = host.block_entity(level, pos)?;
    let data = entity.data(&*host)?;
    let mut types = connections(&data);
    let i = side_index(side);
    let name = player.name(&*host).unwrap_or_default();
    if transporter && on_core(local, core) && types[i] != Connection::None {
        let color = next_color(color_of(&data));
        let mut patch = Compound::new();
        patch.insert("color".into(), Tag::Byte(color.map_or(-1, |c| c as i8)));
        let _ = entity.merge(host, patch);
        level.send_block_updated(host, pos);
        let shown = match color {
            Some(c) => format!("{{\"translate\":\"color.mekanism.{}\",\"color\":\"#{:06X}\"}}", COLORS[usize::from(c)].0, COLORS[usize::from(c)].1),
            None => "{\"translate\":\"gui.mekanism.none\",\"color\":\"white\"}".to_owned(),
        };
        let _ = host.commands().run_command(&format!("title {name} actionbar {{\"translate\":\"configurator.mekanism.toggle_color\",\"color\":\"gray\",\"with\":[{shown}]}}"));
        return Some(InteractionResult::Success);
    }
    types[i] = types[i].next();
    let mut patch = Compound::new();
    patch.insert("connections".into(), connections_tag(&types));
    let _ = entity.merge(host, patch);
    // Clients draw the side's new arm.
    level.send_block_updated(host, pos);
    crate::transmitter_model::touch_neighbour(host, level, pos, side);
    let mode = types[i].name();
    let _ = host.commands().run_command(&format!(
        "title {name} actionbar {{\"translate\":\"configurator.mekanism.mode_change\",\"with\":[{{\"translate\":\"connection.mekanism.{mode}\"}}]}}"
    ));
    Some(InteractionResult::Success)
}

/// A configurator click (not sneaking) on a diversion transporter steps the side pointed at
/// through always, with a signal and without (`DiversionTransporter.onRightClick`).
fn divert(host: &mut dyn ServerHost, pos: [i32; 3], hit: &mod_api::BlockHit, player: mod_api::PlayerRef) -> Option<InteractionResult> {
    let level = player.level(&*host)?;
    if level.block(&*host, pos)?.id(&*host) != DIVERSION {
        return None;
    }
    let local = [0, 1, 2].map(|i| hit.point[i] - f64::from(pos[i]) - 0.5);
    let side = side_pointed_at(local, hit.face, 0.25)?;
    let entity = host.block_entity(level, pos)?;
    let data = entity.data(&*host)?;
    let mut modes = diversion(&data);
    let i = side_index(side);
    modes[i] = (modes[i] + 1) % 3;
    let mut patch = Compound::new();
    patch.insert("diversion".into(), Tag::ByteArray(modes.to_vec()));
    let _ = entity.merge(host, patch);
    let key = ["disabled", "high", "low"][usize::from(modes[i])];
    let name = player.name(&*host).unwrap_or_default();
    let _ = host.commands().run_command(&format!(
        "title {name} actionbar {{\"translate\":\"transmitter.mekanism.configurator.toggle_diverter\",\"color\":\"gray\",\"with\":[{{\"translate\":\"transmitter.mekanism.control.{key}.desc\",\"color\":\"red\"}}]}}"
    ));
    Some(InteractionResult::Success)
}

/// The side a click at `local` (from the block's middle) points at: the arm it hit when it is
/// outside the core of half-size `core`, else the face clicked.
pub fn side_pointed_at(local: [f64; 3], face: [i32; 3], core: f64) -> Option<Direction> {
    let (axis, far) = (0..3).map(|i| (i, local[i].abs())).fold((0, 0.0), |b, (i, v)| if v > b.1 { (i, v) } else { b });
    if far > core + 1e-3 {
        let mut n = [0; 3];
        n[axis] = if local[axis] > 0.0 { 1 } else { -1 };
        return Direction::ALL.into_iter().find(|d| d.normal() == n);
    }
    Direction::ALL.into_iter().find(|d| d.normal() == face)
}

/// Whether a click at `local` is on the core rather than an arm.
pub fn on_core(local: [f64; 3], core: f64) -> bool {
    local.iter().all(|v| v.abs() <= core + 1e-3)
}

/// A transporter's items for inserting (`TransporterItemHandler`): it takes up to its pull
/// amount from whatever inserts on a side that accepts, when somewhere on the line takes it.
struct Input {
    at: BlockSide,
    tier: Tier,
}

impl ResourceHandler<ItemResource> for Input {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, _: &mut dyn ServerHost, _: usize) -> Option<ItemResource> {
        None
    }
    fn amount(&self, _: &mut dyn ServerHost, _: usize) -> u32 {
        0
    }
    fn capacity(&self, _: &mut dyn ServerHost, _: usize, _: &ItemResource) -> u32 {
        self.tier.pull
    }
    fn is_valid(&self, _: &mut dyn ServerHost, _: usize, _: &ItemResource) -> bool {
        true
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &ItemResource, amount: u32) -> u32 {
        let Some(side) = self.at.side else { return 0 };
        insert(host, self.at.level, self.at.pos, side, resource, amount.min(self.tier.pull), None)
    }
    fn extract(&self, _: &mut dyn ServerHost, _: &Transaction, _: usize, _: &ItemResource, _: u32) -> u32 {
        0
    }
}

/// Sends up to `amount` of `resource` into the transporter at `pos` from the block on its `side`
/// (`LogisticalTransporterBase.insert`), painted `color`, or the transporter's own paint when
/// `None`: what some inventory on the line takes. Returns how much went in.
pub fn insert(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], side: Direction, resource: &ItemResource, amount: u32, color: Option<u8>) -> u32 {
    insert_with(host, level, pos, side, resource, amount, color, 1, None)
}

/// [`insert`] for an outputter that needs at least `min` to go (a sorter filter's size range) and
/// may send round robin (`rr`: the target it stored, updated here).
#[allow(clippy::too_many_arguments)]
pub fn insert_with(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    side: Direction,
    resource: &ItemResource,
    amount: u32,
    color: Option<u8>,
    min: u32,
    rr: Option<&mut Option<([i32; 3], Direction)>>,
) -> u32 {
    if tier_of(&*host, level, pos).is_none() {
        return 0;
    }
    let Some(entity) = host.block_entity(level, pos) else { return 0 };
    let Some(data) = entity.data(&*host) else { return 0 };
    if !sides_now(&*host, level, pos, &data)[side_index(side)].can_accept() {
        return 0;
    }
    let color = color.or_else(|| color_of(&data));
    if !passes(color_of(&data), color) {
        return 0;
    }
    let source = offset(pos, side);
    let home = Some((source, side.opposite()));
    SENDING.with(|s| s.set(Some(source)));
    let mut found = destinations(host, level, pos, resource, amount, home, color, min, rr.is_some());
    SENDING.with(|s| s.set(None));
    let pick = match rr {
        Some(target) => {
            let keys: Vec<([i32; 3], Direction)> = found.iter().map(|(r, _)| (r.dest, r.face)).collect();
            let Some((i, next)) = pick_round_robin(&keys, *target) else { return 0 };
            *target = Some(next);
            i
        }
        None => 0,
    };
    if pick >= found.len() {
        return 0;
    }
    let (route, took) = found.swap_remove(pick);
    let Some(item) = resource.to_stack(1).and_then(|s| s.to_nbt(&*host)) else { return 0 };
    let mut path = route.path;
    path.push(route.dest);
    let s = Transit { item, count: took, progress: 0, path, heading: Heading::Dest, home, origin: Some(source), color, idle: None };
    if hand_to(host, level, pos, s) { took } else { 0 }
}

/// Whether a transporter is at `pos`.
pub fn is_transporter(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    tier_of(host, level, pos).is_some()
}

/// A broken transporter drops what it carried (`preRemoveSideEffects`).
pub fn break_block(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let Some(level) = host.level(host.dimension()) else { return };
    if tier_of(&*host, level, pos).is_none() {
        return;
    }
    let Some(entity) = host.block_entity(level, pos) else { return };
    let Some(data) = entity.data(&*host) else { return };
    let list = read_transit(&data);
    if list.is_empty() {
        return;
    }
    let mut patch = Compound::new();
    patch.insert("transit".into(), Tag::List(Vec::new()));
    let _ = entity.merge(host, patch);
    for s in &list {
        drop_stack(host, level, pos, s);
    }
}

pub fn register(r: &mut dyn Registrar) {
    let mut keys = Vec::new();
    for (i, (id, _)) in transporters().into_iter().enumerate() {
        let block = r.block_key(id);
        keys.push(block);
        let name = id.split(':').nth(1).unwrap_or(id);
        let be = r.block_entity_type(&crate::mek_id(name)).blocks(&[id]).build();
        r.block_entity_capability_offer(&ITEMS, &be, crate::transfer::always(move |at| Box::new(Input { at, tier: transporters()[i].1 }) as Box<dyn ResourceHandler<ItemResource>>));
        r.block_entity_part(&be, Transporter(i)).expect("mekanism transporter type");
        crate::config::ber_range(r, &be);
    }
    let _ = KEYS.set(keys);
    // Conductors take the configurator's modes too (`none` cuts them off).
    let _ = CONDUCTOR_KEYS.set(crate::config::TIERS[..4].iter().map(|t| r.block_key(&format!("mekanism:{t}_thermodynamic_conductor"))).collect());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Every way out of the network, each open side next to anything counting.
    fn routes(start: [i32; 3], limit: usize, color: Option<u8>, mut node: impl FnMut([i32; 3]) -> Option<Node>) -> Vec<Route> {
        let tree = Tree::search(start, limit, color, |p| node(p).map_or(Seen::Inventory, Seen::Node));
        tree.ends.iter().map(|e| tree.route(e)).collect()
    }

    fn line(map: &HashMap<[i32; 3], Node>) -> impl FnMut([i32; 3]) -> Option<Node> + '_ {
        |p| map.get(&p).copied()
    }

    fn node(t: Tier) -> Node {
        Node { cost: t.cost, sides: [Connection::Normal; 6], color: None }
    }

    #[test]
    fn tiers_follow_mekanism() {
        let pulls: Vec<u32> = transporters().iter().map(|t| t.1.pull).collect();
        let speeds: Vec<i32> = transporters().iter().map(|t| t.1.speed).collect();
        assert_eq!(pulls, [1, 16, 32, 64, 1, 1]);
        assert_eq!(speeds, [5, 10, 20, 50, 5, 5]);
        // Cost 50 ÷ speed, doubled: basic 10, ultimate 1; restrictive 1,000.
        let costs: Vec<u64> = transporters().iter().map(|t| t.1.cost).collect();
        assert_eq!(costs, [20, 10, 5, 2, 2_000, 20]);
        // A basic stack takes 20 ticks a block, an ultimate one 2.
        assert_eq!((100 / transporters()[0].1.speed, 100 / transporters()[3].1.speed), (20, 2));
    }

    #[test]
    fn pulls_back_off_up_to_two_seconds() {
        assert_eq!((1..=5).map(pull_delay).collect::<Vec<_>>(), [2, 7, 20, 40, 40]);
    }

    #[test]
    fn the_cheapest_inventory_wins_and_restrictive_lines_are_a_last_resort() {
        // Two lines leave (0,0,0): east through three basic transporters, west through one
        // restrictive one. Every block beyond them could be an inventory.
        let basic = transporters()[0].1;
        let mut map = HashMap::new();
        map.insert([0, 0, 0], node(basic));
        for x in 1..=3 {
            map.insert([x, 0, 0], node(basic));
        }
        map.insert([-1, 0, 0], node(transporters()[4].1));
        let found = routes([0, 0, 0], 100, None, line(&map));
        // Next to the start itself: cost of one block only.
        assert_eq!(found[0].path, vec![[0, 0, 0]]);
        let east = found.iter().find(|r| r.dest == [4, 0, 0]).unwrap();
        let west = found.iter().find(|r| r.dest == [-2, 0, 0]).unwrap();
        assert_eq!(east.path, vec![[0, 0, 0], [1, 0, 0], [2, 0, 0], [3, 0, 0]]);
        assert_eq!(east.face, Direction::West);
        assert!(east.cost < west.cost);
    }

    #[test]
    fn a_side_set_to_none_cuts_the_line() {
        let basic = transporters()[0].1;
        let mut map = HashMap::new();
        let mut cut = node(basic);
        cut.sides[side_index(Direction::East)] = Connection::None;
        map.insert([0, 0, 0], cut);
        map.insert([1, 0, 0], node(basic));
        let found = routes([0, 0, 0], 100, None, line(&map));
        assert!(found.iter().all(|r| r.dest != [2, 0, 0] && r.dest != [1, 0, 0]));
    }

    #[test]
    fn painted_transporters_carry_only_their_colour() {
        // (0,0,0) unpainted; east a red line, west a blue one.
        let basic = transporters()[0].1;
        let mut map = HashMap::new();
        map.insert([0, 0, 0], node(basic));
        let mut red = node(basic);
        red.color = Some(12);
        let mut blue = node(basic);
        blue.color = Some(1);
        map.insert([1, 0, 0], red);
        map.insert([-1, 0, 0], blue);
        let dests = |c: Option<u8>| routes([0, 0, 0], 100, c, line(&map)).into_iter().map(|r| r.dest).collect::<Vec<_>>();
        let red_stack = dests(Some(12));
        assert!(red_stack.contains(&[2, 0, 0]) && !red_stack.contains(&[-2, 0, 0]));
        let plain = dests(None);
        assert!(!plain.contains(&[2, 0, 0]) && !plain.contains(&[-2, 0, 0]));
        assert!(colors_join(None, Some(3)) && !colors_join(Some(1), Some(3)));
        assert_eq!(next_color(None), Some(0));
        assert_eq!(next_color(Some(17)), None);
        assert!(on_core([0.1, 0.25, 0.0], 0.25) && !on_core([0.4, 0.25, 0.0], 0.25));
    }

    #[test]
    fn stacks_cross_a_block_in_100_progress_and_turn_in_the_middle() {
        assert_eq!(advance(45, 5), (50, true, false));
        assert_eq!(advance(95, 5), (100, false, true));
        let from = Some(Direction::West);
        let to = Some(Direction::Up);
        assert_eq!(draw_position(0.0, from, to), [0.0, 0.5, 0.5]);
        assert_eq!(draw_position(50.0, from, to), [0.5, 0.5, 0.5]);
        assert_eq!(draw_position(100.0, from, to), [0.5, 1.0, 0.5]);
    }

    #[test]
    fn a_stack_nothing_takes_wanders_the_line() {
        let basic = transporters()[0].1;
        // A line of four going east, and one north of its second.
        let mut map: HashMap<[i32; 3], Node> = (0..4).map(|x| ([x, 0, 0], node(basic))).collect();
        map.insert([1, 0, -1], node(basic));
        let go = |at, dir| idle_path(at, dir, Direction::East, None, line(&map));
        let east = vec![[0, 0, 0], [1, 0, 0], [2, 0, 0], [3, 0, 0]];
        assert_eq!(go([0, 0, 0], None), Some((east, Direction::East)));
        // At the end it turns back; past a junction it goes straight on.
        assert_eq!(go([3, 0, 0], Some(Direction::East)).unwrap().1, Direction::West);
        assert_eq!(go([1, 0, 0], Some(Direction::West)), Some((vec![[1, 0, 0], [0, 0, 0]], Direction::West)));
        // Coming down the branch it takes a side of the line, not the branch again.
        assert_eq!(go([1, 0, 0], Some(Direction::South)).unwrap().1, Direction::West);
        // Alone, it bounces between connected sides, and with none it falls out.
        let mut alone = node(basic);
        let one = |n: Node, dir| idle_path([0, 0, 0], dir, Direction::Down, None, move |p| (p == [0, 0, 0]).then_some(n));
        assert_eq!(one(alone, None), Some((vec![[0, 0, 0], [0, 1, 0]], Direction::Up)));
        assert_eq!(one(alone, Some(Direction::Up)).unwrap().1, Direction::Down);
        alone.sides = [Connection::None; 6];
        assert_eq!(one(alone, None), None);
    }

    #[test]
    fn a_stack_heading_for_an_inventory_reserves_its_face() {
        let mut item = Compound::new();
        item.insert("id".into(), Tag::String("minecraft:cobblestone".into()));
        // Two transporters going east, then the chest east of the second.
        let mut s = Transit { item: item.clone(), count: 8, progress: 0, path: vec![[0, 0, 0], [1, 0, 0], [2, 0, 0]], heading: Heading::Dest, home: None, origin: None, color: None, idle: None };
        let flight = Some((([2, 0, 0], Direction::West), item, 8));
        assert_eq!(flight_of(&s), flight);
        // Going home counts too; wandering doesn't.
        s.heading = Heading::Home;
        assert_eq!(flight_of(&s), flight);
        // Past a transporter, what is behind it is forgotten.
        s.passed([0, 0, 0]);
        assert_eq!((s.path.len(), s.prev([1, 0, 0]), flight_of(&s)), (2, Some([0, 0, 0]), flight));
        s.heading = Heading::Idle;
        assert_eq!(flight_of(&s), None);
        s.heading = Heading::Dest;
        s.path.truncate(1);
        assert_eq!(flight_of(&s), None);
    }

    #[test]
    fn side_names_follow_direction_order() {
        assert_eq!(SIDE_NAMES.iter().map(|n| crate::transfer::direction(n).map(side_index)).collect::<Vec<_>>(), (0..6).map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn transit_round_trips_through_nbt() {
        let mut item = Compound::new();
        item.insert("id".into(), Tag::String("minecraft:cobblestone".into()));
        let s = Transit { item, count: 16, progress: 35, path: vec![[0, 1, 2], [1, 1, 2], [2, 1, 2]], heading: Heading::Home, home: Some(([-1, 1, 2], Direction::East)), origin: Some([-1, 1, 2]), color: Some(4), idle: Some(Direction::West) };
        let back = read_transit(&{
            let mut c = Compound::new();
            c.insert("transit".into(), transit_tag(std::slice::from_ref(&s)));
            c
        });
        assert_eq!(back, vec![s.clone()]);
        assert_eq!(s.next([0, 1, 2]), Some([1, 1, 2]));
        assert!(s.is_final([1, 1, 2]));
        assert_eq!(s.prev([0, 1, 2]), Some([-1, 1, 2]));
    }

    #[test]
    fn the_configurator_steps_normal_push_pull_none() {
        let mut c = Connection::Normal;
        let mut seen = vec![];
        for _ in 0..4 {
            c = c.next();
            seen.push(c);
        }
        assert_eq!(seen, [Connection::Push, Connection::Pull, Connection::None, Connection::Normal]);
        // A click on the core's top face is the top; one on the east arm's top is east.
        assert_eq!(side_pointed_at([0.0, 0.25, 0.0], [0, 1, 0], 0.25), Some(Direction::Up));
        assert_eq!(side_pointed_at([0.4, 0.25, 0.0], [0, 1, 0], 0.25), Some(Direction::East));
    }

    #[test]
    fn diversion_sides_follow_redstone() {
        // Clients hear of the sides once per change, and only where a mode was ever set.
        let mut set = Compound::new();
        let mut sides = [Connection::Normal; 6];
        assert_eq!(shown_sides(&set, &sides), None);
        set.insert("diversion".into(), Tag::ByteArray(vec![1, 0, 0, 0, 0, 0]));
        sides[0] = Connection::None;
        let shown = shown_sides(&set, &sides).unwrap();
        set.insert(SHOWN.into(), shown);
        assert_eq!(shown_sides(&set, &sides), None);
        assert!(shown_sides(&set, &[Connection::Normal; 6]).is_some());
        let mut nbt = Compound::new();
        assert_eq!(diversion(&nbt), [0; 6]);
        nbt.insert("diversion".into(), Tag::ByteArray(vec![0, 1, 2, 7]));
        assert_eq!(diversion(&nbt), [0, 1, 2, 2, 0, 0]);
        assert!(diversion_allows(0, false) && diversion_allows(0, true));
        assert!(diversion_allows(1, true) && !diversion_allows(1, false));
        assert!(diversion_allows(2, false) && !diversion_allows(2, true));
    }
}
