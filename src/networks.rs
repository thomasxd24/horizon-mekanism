//! Transmitter networks: universal cables, mechanical pipes and pressurized tubes joined into
//! one network that shares one buffer, as Mekanism's `DynamicBufferedNetwork`.
//!
//! Mekanism keeps a network object holding the buffer (the sum of its members' capacities) and
//! each tick offers all of it at once, split evenly, to every acceptor on the network
//! (`EnergyNetwork.onUpdate`, `DynamicBufferedResourceNetwork.onUpdate`); the transmitters'
//! pull sides first fill it from the blocks beside them (`pullFromAcceptors`). Members keep
//! their share of the buffer when saved.
//!
//! Here each member still saves its own share (its `energy`, `fluids` or `chemicals`, which the
//! game's capabilities read and fill), and the network is worked out by whichever member ticks
//! first in a game tick, the leader: it walks the connected members, adds up their shares into
//! the buffer, pulls, emits, and splits what is left back over the members in proportion to
//! their capacities. The leader writes its own share; every other member applies its new share
//! on its own tick that same game tick, as the difference from what the leader read, so what a
//! machine put into it in between is kept.
//!
//! Two members join when neither of the sides they touch is set to none (`canConnectMutual`),
//! and pipes or tubes holding different fluids or chemicals don't join (a network holds one).
//! Other transmitters are never acceptors. A side gives out when it is normal or push
//! (`ConnectionType.canSendTo`), pulls when it is pull, and lets others insert only when normal
//! or pull (`canAccept`, see [`provide_sided`]).

use crate::chemical::ChemicalTank;
use crate::tanks::{self, FluidTank};
use crate::transfer::CHEMICAL;
use crate::transporters::{connections, side_index, Connection};
use mod_api::{
    BlockKey, BlockSide, Compound, Direction, EnergyHandler, FluidResource, FluidStack, Host, HostTransaction, LevelRef,
    Registrar, ResourceHandler, ServerHost, Transaction, ENERGY, FLUIDS,
};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

/// Pending shares kept before old ones are dropped.
const MAX_PENDING: usize = 65_536;
/// The fill clients see, in thousandths.
pub const UNIT: u64 = 1000;
/// Energy has no id; members of a cable network hold this one.
const ENERGY_ID: &str = "energy";

/// What a network carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Medium {
    Energy,
    Fluid,
    Chemical,
}

impl Medium {
    fn index(self) -> usize {
        self as usize
    }

    /// What a member holds: the resource (none when empty) and how much.
    pub fn held(self, nbt: &Compound) -> (Option<String>, u64) {
        match self {
            Medium::Energy => {
                let e = crate::power::energy_of(nbt).max(0) as u64;
                ((e > 0).then(|| ENERGY_ID.to_owned()), e)
            }
            Medium::Fluid => {
                let t = tanks::read_fluids(nbt, &[u32::MAX]).remove(0);
                (t.fluid.filter(|_| t.amount > 0), u64::from(t.amount))
            }
            Medium::Chemical => {
                let t = tanks::read_chemicals(nbt, &[u64::MAX]).remove(0);
                (t.chemical.filter(|_| t.amount > 0), t.amount)
            }
        }
    }

    /// Saves what a member holds.
    pub fn write(self, nbt: &mut Compound, resource: Option<&str>, amount: u64, capacity: u64) {
        let resource = resource.filter(|_| amount > 0);
        match self {
            Medium::Energy => crate::power::set_energy(nbt, amount.min(i64::MAX as u64) as i64),
            Medium::Fluid => {
                let capacity = capacity.min(u64::from(u32::MAX)) as u32;
                let mut t = FluidTank::new(capacity);
                if let Some(r) = resource {
                    t.insert(r, amount.min(u64::from(capacity)) as u32, false);
                }
                tanks::write_fluids(nbt, &[t]);
            }
            Medium::Chemical => {
                let mut t = ChemicalTank::new(capacity);
                if let Some(r) = resource {
                    t.insert(r, amount.min(capacity), false);
                }
                tanks::write_chemicals(nbt, &[t]);
            }
        }
    }
}

/// A member block: its capacity and how much a pull side takes a tick.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub capacity: u64,
    pub pull: u64,
}

/// What a transmitter of `tier` holds and pulls as the settings have it now (`CableTier`,
/// `PipeTier`, `TubeTier`).
pub fn spec(medium: Medium, tier: usize) -> Spec {
    match medium {
        // `UniversalCable.pullFromAcceptors` pulls up to the network's room, not a tier rate.
        Medium::Energy => {
            let capacity = crate::energy::cable_buffer(tier) as u64;
            Spec { capacity, pull: capacity }
        }
        Medium::Fluid => {
            let (capacity, pull) = crate::logistics::pipe(tier);
            Spec { capacity: u64::from(capacity), pull: u64::from(pull) }
        }
        Medium::Chemical => {
            let (capacity, pull) = crate::logistics::tube(tier);
            Spec { capacity, pull }
        }
    }
}

/// The members of each medium's networks and their tiers.
static TIERS: Mutex<[Vec<(BlockKey, usize)>; 3]> = Mutex::new([Vec::new(), Vec::new(), Vec::new()]);

/// Makes `block`, of `tier`, a member of `medium`'s networks.
pub fn add_member(medium: Medium, block: BlockKey, tier: usize) {
    TIERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[medium.index()].push((block, tier));
}

fn spec_of(medium: Medium, block: BlockKey) -> Option<Spec> {
    let tier = TIERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[medium.index()].iter().find(|(b, _)| *b == block)?.1;
    Some(spec(medium, tier))
}

fn member_at(host: &dyn Host, level: LevelRef, medium: Medium, at: [i32; 3]) -> Option<Spec> {
    spec_of(medium, level.block(host, at)?)
}

/// A share the leader worked out for a member, applied on the member's tick.
#[derive(Clone, Debug)]
struct Pending {
    tick: i64,
    read: u64,
    share: u64,
    resource: Option<String>,
    fill: u64,
    moved: bool,
}

type Key = (String, [i32; 3]);
static PENDING: Mutex<Option<HashMap<Key, Pending>>> = Mutex::new(None);

/// A member's tick: its new contents, and what clients see of its network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub resource: Option<String>,
    pub amount: u64,
    /// How full the network is, in thousandths (at least 1 while it holds anything).
    pub fill: u64,
    /// Whether the network gave anything out this tick.
    pub moved: bool,
    /// What the network holds.
    pub id: Option<String>,
}

/// One member's turn: applies the share its network's leader gave it this tick, or leads the
/// network when it is the first member to tick. `nbt` is the member's data, `capacity` its own.
pub fn tick(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], medium: Medium, nbt: &Compound, capacity: u64) -> Outcome {
    let dim = host.dimension().to_owned();
    let now = level.game_time(&*host).unwrap_or(0);
    let (held, amount) = medium.held(nbt);
    let given = {
        let pending = PENDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.as_ref().and_then(|p| p.get(&(dim.clone(), pos))).filter(|p| p.tick == now).cloned()
    };
    if let Some(p) = given {
        return apply(&p, held, amount, capacity);
    }
    lead(host, level, pos, medium, nbt, capacity, dim, now)
}

/// A member's contents after its share: what it holds now, less what the leader read, plus the
/// share (so what came in since stays).
fn apply(p: &Pending, held: Option<String>, amount: u64, capacity: u64) -> Outcome {
    // Something else went into it since (another fluid in an empty pipe): keep that.
    if held.is_some() && p.resource.is_some() && held != p.resource {
        return Outcome { resource: held, amount, fill: p.fill, moved: p.moved, id: p.resource.clone() };
    }
    let new = (i128::from(amount) + i128::from(p.share) - i128::from(p.read)).clamp(0, i128::from(capacity)) as u64;
    let resource = if new == 0 { None } else { p.resource.clone().or(held) };
    Outcome { resource, amount: new, fill: p.fill, moved: p.moved, id: p.resource.clone() }
}

/// A walked member.
struct Member {
    pos: [i32; 3],
    spec: Spec,
    amount: u64,
}

/// A side of the network facing a block that is not one of its transmitters.
struct Edge {
    at: [i32; 3],
    side: Direction,
    pull: u64,
}

#[allow(clippy::too_many_arguments)]
fn lead(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], medium: Medium, nbt: &Compound, capacity: u64, dim: String, now: i64) -> Outcome {
    let me = member_at(&*host, level, medium, pos).unwrap_or(Spec { capacity, pull: 0 });
    let (mut resource, amount) = medium.held(nbt);
    let mut members = vec![Member { pos, spec: Spec { capacity, ..me }, amount }];
    let mut arms = vec![connections(nbt)];
    let mut emit_to = Vec::new();
    let mut pull_from = Vec::new();
    let mut seen = HashSet::from([pos]);
    let mut queue = VecDeque::from([0usize]);
    let handled = |at: [i32; 3]| {
        let pending = PENDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.as_ref().and_then(|p| p.get(&(dim.clone(), at))).is_some_and(|p| p.tick == now)
    };
    while let Some(i) = queue.pop_front() {
        let from = members[i].pos;
        let from_arms = arms[i];
        let pull = members[i].spec.pull;
        for d in Direction::ALL {
            let arm = from_arms[side_index(d)];
            if arm == Connection::None {
                continue;
            }
            let at = crate::transfer::offset(from, d);
            if seen.contains(&at) {
                continue;
            }
            if let Some(spec) = member_at(&*host, level, medium, at) {
                // Another transmitter: a member, or nothing (never an acceptor).
                if handled(at) {
                    continue;
                }
                let Some(data) = host.block_entity(level, at).and_then(|e| e.data(&*host)) else { continue };
                let their = connections(&data);
                if their[side_index(d.opposite())] == Connection::None {
                    continue;
                }
                let (theirs, amount) = medium.held(&data);
                if let (Some(r), Some(t)) = (&resource, &theirs)
                    && r != t
                {
                    continue;
                }
                if resource.is_none() {
                    resource = theirs;
                }
                seen.insert(at);
                members.push(Member { pos: at, spec, amount });
                arms.push(their);
                queue.push_back(members.len() - 1);
            } else if arm.can_send() {
                emit_to.push(Edge { at, side: d, pull });
            } else if arm == Connection::Pull {
                pull_from.push(Edge { at, side: d, pull });
            }
        }
    }
    // A lowered capacity cuts the network's buffer, as when Mekanism's networks form
    // (`DynamicBufferedNetwork.updateCapacity`, `clampBuffer`).
    let capacity_sum = members.iter().fold(0u64, |n, m| n.saturating_add(m.spec.capacity));
    let mut buffer = members.iter().fold(0u64, |n, m| n.saturating_add(m.amount)).min(capacity_sum);
    // `pullFromAcceptors`: each pull side takes up to its tier's rate of what the network still
    // has room for (cables: all the room).
    for e in &pull_from {
        let room = capacity_sum - buffer;
        if room == 0 {
            break;
        }
        let want = if medium == Medium::Energy { room } else { room.min(e.pull) };
        if let Some((r, got)) = pull(host, level, medium, e, resource.as_deref(), want) {
            buffer += got.min(room);
            resource = Some(r);
        }
    }
    // The whole buffer offered at once, evenly, to every acceptor.
    let mut moved = 0;
    if let Some(r) = resource.clone().filter(|_| buffer > 0) {
        moved = emit(host, level, medium, &emit_to, &r, buffer);
        buffer -= moved;
    }
    crate::readers::flowed(&*host, level, pos, moved);
    if buffer == 0 && medium != Medium::Energy {
        resource = None;
    }
    let fill = if buffer == 0 || capacity_sum == 0 { 0 } else { ((u128::from(buffer) * u128::from(UNIT)) / u128::from(capacity_sum)).max(1) as u64 };
    let caps: Vec<u64> = members.iter().map(|m| m.spec.capacity).collect();
    let shares = shares(buffer, &caps);
    {
        let mut pending = PENDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let map = pending.get_or_insert_with(HashMap::new);
        if map.len() + members.len() > MAX_PENDING {
            map.retain(|_, p| p.tick >= now);
        }
        for (m, share) in members.iter().zip(&shares) {
            map.insert(
                (dim.clone(), m.pos),
                Pending { tick: now, read: m.amount, share: *share, resource: resource.clone(), fill, moved: moved > 0 },
            );
        }
    }
    let own = shares.first().copied().unwrap_or(0);
    Outcome { resource: resource.clone().filter(|_| own > 0), amount: own, fill, moved: moved > 0, id: resource }
}

/// `buffer` split over members of `capacities` in proportion, the remainder one by one to the
/// first with room (`DynamicBufferedNetwork`'s per-transmitter share).
pub fn shares(buffer: u64, capacities: &[u64]) -> Vec<u64> {
    let total: u128 = capacities.iter().map(|c| u128::from(*c)).sum();
    if total == 0 {
        return vec![0; capacities.len()];
    }
    let buffer = u128::from(buffer).min(total);
    let mut out: Vec<u64> = capacities.iter().map(|c| (buffer * u128::from(*c) / total) as u64).collect();
    let mut left = (buffer - out.iter().map(|s| u128::from(*s)).sum::<u128>()) as u64;
    for (s, c) in out.iter_mut().zip(capacities) {
        if left == 0 {
            break;
        }
        let add = left.min(c - *s);
        *s += add;
        left -= add;
    }
    out
}

/// Offers `total` to `n` acceptors evenly; what one refuses goes to the others
/// (`EnergyUtils.emit`, `ResourceUtils.emit`). `give(i, amount)` returns what went in.
pub fn split_emit(total: u64, n: usize, mut give: impl FnMut(usize, u64) -> u64) -> u64 {
    let mut left = total;
    let mut open: Vec<usize> = (0..n).collect();
    while left > 0 && !open.is_empty() {
        let k = open.len() as u64;
        let (base, extra) = (left / k, left % k);
        let mut next = Vec::new();
        let mut gave = 0;
        for (j, &i) in open.iter().enumerate() {
            let share = base + u64::from((j as u64) < extra);
            if share == 0 {
                next.push(i);
                continue;
            }
            let went = give(i, share).min(share);
            gave += went;
            if went == share {
                next.push(i);
            }
        }
        if gave == 0 {
            break;
        }
        left -= gave;
        open = next;
    }
    total - left
}

fn emit(host: &mut dyn ServerHost, level: LevelRef, medium: Medium, to: &[Edge], resource: &str, total: u64) -> u64 {
    match medium {
        Medium::Energy => {
            let caps: Vec<_> = to.iter().filter_map(|e| level.capability(host, &ENERGY, e.at, Some(e.side.opposite()))).collect();
            split_emit(total, caps.len(), |i, amount| {
                let amount = amount.min(u64::from(u32::MAX)) as u32;
                let went: Result<u32, ()> = host.transaction(|h, tx| Ok(caps[i].insert(h, tx, amount)));
                u64::from(went.unwrap_or(0))
            })
        }
        Medium::Fluid => {
            let Some(key) = host.fluid_key(resource) else { return 0 };
            let r = FluidResource::of(&FluidStack::new(key, 1));
            let caps: Vec<_> = to.iter().filter_map(|e| level.capability(host, &FLUIDS, e.at, Some(e.side.opposite()))).collect();
            split_emit(total, caps.len(), |i, amount| {
                let amount = amount.min(u64::from(u32::MAX)) as u32;
                let went: Result<u32, ()> = host.transaction(|h, tx| Ok(caps[i].insert_any(h, tx, &r, amount)));
                u64::from(went.unwrap_or(0))
            })
        }
        Medium::Chemical => {
            let caps: Vec<_> = to.iter().filter_map(|e| level.capability(host, &CHEMICAL, e.at, Some(e.side.opposite()))).collect();
            split_emit(total, caps.len(), |i, amount| {
                let went: Result<u64, ()> = host.transaction(|h, tx| Ok(caps[i].insert(h, tx, resource, amount)));
                went.unwrap_or(0)
            })
        }
    }
}

/// Takes up to `want` from the block on a pull side: of the network's resource, or any when it
/// is empty (`getTypeToExtract`).
fn pull(host: &mut dyn ServerHost, level: LevelRef, medium: Medium, e: &Edge, held: Option<&str>, want: u64) -> Option<(String, u64)> {
    match medium {
        Medium::Energy => {
            let cap = level.capability(host, &ENERGY, e.at, Some(e.side.opposite()))?;
            let want = want.min(u64::from(u32::MAX)) as u32;
            let took: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, want)));
            let took = u64::from(took.unwrap_or(0));
            (took > 0).then(|| (ENERGY_ID.to_owned(), took))
        }
        Medium::Fluid => {
            let cap = level.capability(host, &FLUIDS, e.at, Some(e.side.opposite()))?;
            let want = want.min(u64::from(u32::MAX)) as u32;
            for i in 0..cap.size(host) {
                if cap.amount(host, i) == 0 {
                    continue;
                }
                let Some(resource) = cap.resource(host, i) else { continue };
                let Some(key) = resource.fluid().key() else { continue };
                let id = key.id(&*host);
                if held.is_some_and(|h| h != id) {
                    continue;
                }
                let took: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, i, &resource, want)));
                let took = took.unwrap_or(0).min(want);
                if took > 0 {
                    return Some((id, u64::from(took)));
                }
            }
            None
        }
        Medium::Chemical => {
            let cap = level.capability(host, &CHEMICAL, e.at, Some(e.side.opposite()))?;
            let took: Result<Option<crate::chemical::ChemicalStack>, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, held, want)));
            took.ok().flatten().filter(|s| s.amount > 0).map(|s| (s.id, s.amount.min(want)))
        }
    }
}

thread_local! {
    /// Set while a side's view asks the game for the member's own handler.
    static INNER: Cell<bool> = const { Cell::new(false) };
}

/// Whether a member's side lets others insert (`ConnectionType.canAccept`: normal or pull).
fn accepts(host: &dyn Host, at: BlockSide) -> bool {
    let Some(side) = at.side else { return true };
    let Some(data) = host.block_entity(at.level, at.pos).and_then(|e| e.data(host)) else { return true };
    connections(&data)[side_index(side)].can_accept()
}

/// Answers a cable's `ENERGY` or a pipe's `FLUIDS` on each face by its mode: a push or none side
/// takes nothing in; otherwise the game's own buffer answers for a cable and the saved tank for a
/// pipe, up to what `tier` holds now.
pub fn provide_sided(r: &mut dyn Registrar, medium: Medium, kind: &mod_api::BlockEntityTypeKey, tier: usize) {
    match medium {
        Medium::Energy => r.block_entity_capability_offer_before_game(&ENERGY, kind, move |_, _, _, offer| {
            if INNER.with(Cell::get) {
                return;
            }
            offer.offer(move |_, at| Box::new(SidedEnergy(at, tier)) as Box<dyn EnergyHandler>);
        }),
        Medium::Fluid => {
            r.block_entity_capability_offer(&FLUIDS, kind, crate::transfer::always(move |at| Box::new(SidedFluids(at, tier)) as Box<dyn ResourceHandler<FluidResource>>));
        }
        // Tubes' chemical handler is the mod's own (`transfer::provide_tube`).
        Medium::Chemical => {}
    }
}

/// The game's handler of a member's face, asked without this module's view.
pub(crate) fn inner<T: ?Sized + 'static>(host: &mut dyn ServerHost, at: BlockSide, key: &mod_api::CapabilityKey<T>) -> Option<mod_api::Capability<T>> {
    INNER.with(|c| c.set(true));
    let found = at.level.capability(host, key, at.pos, at.side);
    INNER.with(|c| c.set(false));
    found
}

/// A cable's face, and its tier.
struct SidedEnergy(BlockSide, usize);

impl EnergyHandler for SidedEnergy {
    fn amount(&self, host: &mut dyn ServerHost) -> u32 {
        inner(host, self.0, &ENERGY).map_or(0, |e| e.amount(host))
    }
    fn capacity(&self, host: &mut dyn ServerHost) -> u32 {
        inner(host, self.0, &ENERGY).map_or(0, |e| e.capacity(host).min(crate::energy::cable_buffer(self.1) as u32))
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u32) -> u32 {
        if !accepts(&*host, self.0) {
            return 0;
        }
        let Some(e) = inner(host, self.0, &ENERGY) else { return 0 };
        let room = (crate::energy::cable_buffer(self.1) as u32).saturating_sub(e.amount(host));
        if room == 0 { 0 } else { e.insert(host, tx, amount.min(room)) }
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u32) -> u32 {
        inner(host, self.0, &ENERGY).map_or(0, |e| e.extract(host, tx, amount))
    }
}

/// A pipe's face, and its tier.
struct SidedFluids(BlockSide, usize);

impl SidedFluids {
    fn open(&self, host: &dyn Host) -> Option<crate::tanks::FluidTank> {
        crate::tank_valve::open(host, self.0, crate::logistics::pipe(self.1).0.min(i32::MAX as u32))
    }
}

impl ResourceHandler<FluidResource> for SidedFluids {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, _: usize) -> Option<FluidResource> {
        crate::tank_valve::resource_of(&*host, &self.open(&*host)?)
    }
    fn amount(&self, host: &mut dyn ServerHost, _: usize) -> u32 {
        self.open(&*host).map_or(0, |t| t.amount)
    }
    fn capacity(&self, host: &mut dyn ServerHost, _: usize, _: &FluidResource) -> u32 {
        self.open(&*host).map_or(0, |t| t.capacity)
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        if index != 0 || !accepts(&*host, self.0) {
            return 0;
        }
        let (Some(id), Some(mut tank)) = (crate::tank_valve::id_of(&*host, resource), self.open(&*host)) else { return 0 };
        let went = tank.insert(&id, amount, false);
        // The pipe's next tick tells clients what its line holds.
        if went > 0 && crate::tank_valve::save(host, self.0, &tank, false) { went } else { 0 }
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        let (Some(id), Some(mut tank)) = (crate::tank_valve::id_of(&*host, resource), self.open(&*host)) else { return 0 };
        if index != 0 || tank.fluid.as_deref() != Some(id.as_str()) {
            return 0;
        }
        let came = tank.extract(amount);
        if came > 0 && crate::tank_valve::save(host, self.0, &tank, false) { came } else { 0 }
    }
}

/// Whether a tube's face lets others insert, for its chemical handler.
pub(crate) fn side_accepts(host: &dyn Host, at: BlockSide) -> bool {
    accepts(host, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The advanced tiers only: other tests read the others' defaults.
    #[test]
    fn a_changed_setting_changes_what_a_transmitter_holds() {
        use crate::config::tiers;
        let all = [
            (Medium::Energy, &tiers::CABLE_CAPACITY[1], &tiers::CABLE_CAPACITY[1]),
            (Medium::Fluid, &tiers::PIPE_CAPACITY[1], &tiers::PIPE_PULL[1]),
            (Medium::Chemical, &tiers::TUBE_CAPACITY[1], &tiers::TUBE_PULL[1]),
        ];
        for (medium, capacity, pull) in all {
            let before = spec(medium, 1);
            pull.0.read(Some("77"));
            capacity.0.read(Some("12345"));
            let now = spec(medium, 1);
            pull.0.read(None);
            capacity.0.read(None);
            assert_eq!(now.capacity, 12_345, "{medium:?}");
            assert_eq!(now.pull, if medium == Medium::Energy { 12_345 } else { 77 }, "{medium:?}");
            assert_eq!((spec(medium, 1).capacity, spec(medium, 1).pull), (before.capacity, before.pull));
        }
    }

    #[test]
    fn shares_follow_capacity() {
        assert_eq!(shares(90, &[10, 20, 60]), vec![10, 20, 60]);
        assert_eq!(shares(45, &[10, 20, 60]), vec![5, 10, 30]);
        // The remainder goes one by one to the first members with room.
        assert_eq!(shares(10, &[3, 3, 3, 3]).iter().sum::<u64>(), 10);
        assert_eq!(shares(1_000, &[10, 10]), vec![10, 10]);
        assert_eq!(shares(5, &[]), Vec::<u64>::new());
    }

    #[test]
    fn emit_splits_evenly_and_passes_on_what_one_refuses() {
        let rooms = [10u64, 1_000, 1_000];
        let mut got = [0u64; 3];
        let went = split_emit(300, 3, |i, a| {
            let take = a.min(rooms[i] - got[i]);
            got[i] += take;
            take
        });
        assert_eq!(went, 300);
        assert_eq!(got, [10, 145, 145]);
        // Nobody takes anything: nothing goes.
        assert_eq!(split_emit(50, 2, |_, _| 0), 0);
        // Less than one each.
        let mut got = [0u64; 3];
        assert_eq!(split_emit(2, 3, |i, a| { got[i] += a; a }), 2);
        assert_eq!(got.iter().sum::<u64>(), 2);
    }

    #[test]
    fn a_member_keeps_what_came_in_after_the_leader_read_it() {
        let p = Pending { tick: 5, read: 100, share: 40, resource: Some("minecraft:water".into()), fill: 400, moved: true };
        // 30 came in from a machine since the leader read 100.
        let o = apply(&p, Some("minecraft:water".into()), 130, 1_000);
        assert_eq!((o.amount, o.resource.as_deref()), (70, Some("minecraft:water")));
        // Emptied: no resource left.
        let p = Pending { share: 0, ..p };
        assert_eq!(apply(&p, Some("minecraft:water".into()), 100, 1_000).resource, None);
        // Never over its own capacity.
        let p = Pending { tick: 5, read: 0, share: 900, resource: Some("energy".into()), fill: 900, moved: false };
        assert_eq!(apply(&p, Some("energy".into()), 500, 1_000).amount, 1_000);
    }
}
