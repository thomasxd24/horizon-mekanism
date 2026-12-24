//! The dictionary (`ItemDictionary`) and the network reader (`ItemNetworkReader`).
//!
//! The dictionary prints the tags of what it is used on in chat: a block's block, fluid and
//! block entity tags, a mob's entity type tags, the fluid looked at; sneak-using it lists the
//! item tags of the item in the other hand (Mekanism opens a screen to drop items into). Every
//! list is every tag the game holds the thing in, any mod's (`Tags::*_tags`); only where the
//! game has no tag tables yet does it fall back to the names vanilla and this mod know
//! (`generated::*_TAGS`).
//!
//! The network reader prints what a transmitter line holds. Transmitters here have no network
//! object (`power.rs`, `logistics.rs`), so it walks the connected transmitters of the same kind:
//! their count, the blocks they touch, the sum of what they hold, what they could hold more
//! (needed) and in all (capacity, each tier's own), and what left the line into other blocks
//! on the last tick (throughput), plus the temperature of a heat block.

use crate::generated::{BLOCK_TAGS, ENTITY_TYPE_TAGS, FLUID_TAGS, ITEM_TAGS};
use mod_api::{ClipBlock, ClipFluid, Direction, Hand, Host, HostSide, Identifier, InteractionResult, LevelRef, PlayerRef, Registrar, ServerHost, Text};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

pub const DICTIONARY: &str = "mekanism:dictionary";
pub const NETWORK_READER: &str = "mekanism:network_reader";
/// The most transmitters a reading walks.
const MAX_WALK: usize = 4096;

/// What each transmitter last handed to blocks outside its line: (dimension, pos) → (game
/// time, amount).
type Flows = HashMap<(String, [i32; 3]), (i64, u64)>;
static FLOW: Mutex<Option<Flows>> = Mutex::new(None);

/// A transmitter at `pos` handed `amount` to other blocks this tick (`prevTransferAmount`).
pub fn flowed(host: &dyn Host, level: LevelRef, pos: [i32; 3], amount: u64) {
    let Ok(mut f) = FLOW.lock() else { return };
    let map = f.get_or_insert_with(HashMap::new);
    let key = (host.dimension().to_owned(), pos);
    if amount == 0 {
        map.remove(&key);
        return;
    }
    let now = level.game_time(host).unwrap_or(0);
    map.insert(key, (now, amount));
}

/// What a transmitter handed on the last tick or this one.
fn flow_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> u64 {
    let now = level.game_time(host).unwrap_or(0);
    FLOW.lock().ok().and_then(|f| f.as_ref()?.get(&(host.dimension().to_owned(), pos)).copied()).filter(|(t, _)| now - t <= 1).map_or(0, |(_, a)| a)
}

fn say(host: &mut dyn ServerHost, player: PlayerRef, line: Text) {
    let _ = player.tell(host, line);
}

fn gray(key: &str, args: Vec<Text>) -> Text {
    Text::translate(key, args)
}

/// `sendTagsToPlayer`: the heading and one line per tag; false when there are none.
fn send_tags<S: AsRef<str>>(host: &mut dyn ServerHost, player: PlayerRef, found: &str, tags: &[S]) -> bool {
    if tags.is_empty() {
        return false;
    }
    say(host, player, Text::translate(found, vec![]));
    for t in tags {
        say(host, player, Text::translate("dictionary.mekanism.key", vec![Text::literal(t.as_ref())]));
    }
    true
}

fn no_key(host: &mut dyn ServerHost, player: PlayerRef) {
    say(host, player, Text::translate("dictionary.mekanism.no_key", vec![]));
}

/// The tags among `all` that `is_in` says hold.
pub fn matching<'a>(all: &[&'a str], is_in: impl Fn(&str) -> bool) -> Vec<&'a str> {
    all.iter().copied().filter(|t| is_in(t)).collect()
}

/// Tag names, sorted; `None` (no tag tables) falls back to the names this mod knows.
fn named(host: &dyn Host, tags: Option<Vec<mod_api::TagKey>>, known: &[&str], is_in: impl Fn(&str) -> bool) -> Vec<String> {
    match tags {
        Some(list) => {
            let mut names: Vec<String> = list.into_iter().filter_map(|t| host.tags().name(t).map(|id| id.to_string())).collect();
            names.sort();
            names
        }
        None => matching(known, is_in).into_iter().map(str::to_owned).collect(),
    }
}

fn block_tags(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Vec<String> {
    let Some(block) = level.block(host, pos) else { return Vec::new() };
    named(host, host.tags().block_tags(block), &BLOCK_TAGS, |t| host.block_in_tag(block, t) == Some(true))
}

fn fluid_tags(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Vec<String> {
    let Some(state) = level.fluid_state(host, pos).filter(|f| !f.is_empty()) else { return Vec::new() };
    let id = state.fluid.id(host);
    named(host, host.fluid_key(&id).and_then(|k| host.tags().fluid_tags(k)), &FLUID_TAGS, |t| host.fluid_in_tag(&id, t) == Some(true))
}

/// `RegistryUtils.getBEHolder(tile.getType()).tags()`; no fallback list (no block entity type
/// tags are named anywhere).
fn block_entity_type_tags(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Vec<String> {
    let Some(kind) = host.block_entity(level, pos).and_then(|be| be.kind(host)) else { return Vec::new() };
    named(host, host.tags().block_entity_type_tags(&kind.id(host)), &[], |_| false)
}

/// `entity.getType().getTags()`.
fn entity_type_tags(host: &dyn Host, kind: &str) -> Vec<String> {
    named(host, host.tags().entity_type_tags(kind), &ENTITY_TYPE_TAGS, |t| host.entity_type_in_tag(kind, t))
}

fn item_tags(host: &dyn Host, item: mod_api::ItemKey) -> Vec<String> {
    named(host, host.tags().item_tags(item), &ITEM_TAGS, |t| {
        let Ok(id) = Identifier::parse(t) else { return false };
        host.tags().key(&id).and_then(|k| host.tags().is_in_tag(item, k)) == Some(true)
    })
}

fn sneaking(host: &dyn Host, player: PlayerRef) -> bool {
    player.entity().is_crouching(host) == Some(true)
}

fn look(rotation: [f32; 2]) -> [f64; 3] {
    let (yaw, pitch) = (f64::from(rotation[0]).to_radians(), f64::from(rotation[1]).to_radians());
    [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()]
}

struct Dictionary;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Dictionary {
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let has_entity = host.block_entity(level, event.pos).is_some();
        if !has_entity && sneaking(&*host, player) {
            return None;
        }
        let blocks = block_tags(&*host, level, event.pos);
        let fluids = fluid_tags(&*host, level, event.pos);
        let entities = block_entity_type_tags(&*host, level, event.pos);
        let any_block = send_tags(host, player, "dictionary.mekanism.tags_found.block", &blocks);
        let any_fluid = send_tags(host, player, "dictionary.mekanism.tags_found.fluid", &fluids);
        let any_entity = send_tags(host, player, "dictionary.mekanism.tags_found.block_entity_type", &entities);
        if !any_block && !any_fluid && !any_entity {
            no_key(host, player);
        }
        Some(InteractionResult::Success)
    }

    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if sneaking(&*host, player) {
            let other = if event.hand == Hand::Main { Hand::Off } else { Hand::Main };
            let held = host.living(player.entity())?.hand_item(&*host, other);
            let tags = held.map(|s| item_tags(&*host, s.item())).unwrap_or_default();
            if !send_tags(host, player, "dictionary.mekanism.item", &tags) {
                no_key(host, player);
            }
            return Some(InteractionResult::SuccessServer);
        }
        // The fluid looked at (`player.pick(range, 1, true)`).
        let level = player.level(&*host)?;
        let eye = player.entity().eye_position(&*host)?;
        let dir = look(player.entity().rotation(&*host)?);
        let to = std::array::from_fn(|i| eye[i] + dir[i] * 4.5);
        let hit = level.clip(&*host, eye, to, ClipBlock::Outline, ClipFluid::Any).filter(|h| !h.miss)?;
        if level.fluid_state(&*host, hit.block).is_none_or(|f| f.is_empty()) {
            return None;
        }
        let fluids = fluid_tags(&*host, level, hit.block);
        if !send_tags(host, player, "dictionary.mekanism.tags_found.fluid", &fluids) {
            no_key(host, player);
        }
        Some(InteractionResult::SuccessServer)
    }

    fn item_interact_mob(&self, host: HostSide<'_>, event: &mut mod_api::ItemInteractMobEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        // The hook names no player: the nearest one holding a dictionary in that hand.
        let target = host.entity(event.entity as u32)?;
        let at = target.position(&*host)?;
        let level = host.level(host.dimension())?;
        let near = level.entities_in(&*host, std::array::from_fn(|i| at[i] - 8.0), std::array::from_fn(|i| at[i] + 8.0)).unwrap_or_default();
        let players: Vec<PlayerRef> = near.into_iter().filter_map(|e| e.uuid(host).and_then(|u| host.player(u))).collect();
        let player = players.into_iter().find(|p| host.living(p.entity()).and_then(|l| l.hand_item(&*host, event.hand)).is_some_and(|s| s.item() == event.stack.item()))?;
        if sneaking(&*host, player) {
            return None;
        }
        let kind = event.kind.to_owned();
        let tags = entity_type_tags(&*host, &kind);
        if !send_tags(host, player, "dictionary.mekanism.tags_found.entity_type", &tags) {
            no_key(host, player);
        }
        Some(InteractionResult::Success)
    }
}

/// The transmitter families a network reader walks, by block id suffix.
const FAMILIES: [(&str, &str); 5] = [
    ("universal_cable", "transmission.mekanism.energy"),
    ("mechanical_pipe", "transmission.mekanism.fluids"),
    ("pressurized_tube", "transmission.mekanism.chemicals"),
    ("thermodynamic_conductor", "transmission.mekanism.heat"),
    ("transporter", "transmission.mekanism.items"),
];

/// The family a block id belongs to.
pub fn family(id: &str) -> Option<usize> {
    let path = id.split_once(':').map_or(id, |(_, p)| p);
    FAMILIES.iter().position(|(suffix, _)| path.ends_with(suffix))
}

fn family_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<usize> {
    level.block(host, pos).and_then(|b| family(&b.id(host)))
}

fn step(pos: [i32; 3], d: Direction) -> [i32; 3] {
    let n = d.normal();
    [pos[0] + n[0], pos[1] + n[1], pos[2] + n[2]]
}

/// What a walk of one line found.
#[derive(Debug, Default, PartialEq)]
pub struct Line {
    pub transmitters: usize,
    pub acceptors: usize,
    pub stored: u64,
    pub capacity: u64,
    pub flow: u64,
}

/// Walks the line from `start` through neighbours `same` says are of its family; `acceptor`
/// says whether a neighbour outside it takes part (a block entity); `held` gives each
/// transmitter's amount, capacity and last flow out.
pub fn walk(start: [i32; 3], same: impl Fn([i32; 3]) -> bool, acceptor: impl Fn([i32; 3]) -> bool, held: impl Fn([i32; 3]) -> [u64; 3]) -> Line {
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([start]);
    let mut touched = HashSet::new();
    let mut line = Line::default();
    while let Some(pos) = queue.pop_front() {
        line.transmitters += 1;
        let [stored, capacity, flow] = held(pos);
        line.stored += stored;
        line.capacity += capacity;
        line.flow += flow;
        for d in Direction::ALL {
            let next = step(pos, d);
            if seen.contains(&next) {
                continue;
            }
            if same(next) {
                if seen.len() < MAX_WALK {
                    seen.insert(next);
                    queue.push_back(next);
                }
            } else if acceptor(next) {
                touched.insert(next);
            }
        }
    }
    line.acceptors = touched.len();
    line
}

/// A transmitter's capacity by its tier (`CableTier`, `PipeTier`, `TubeTier`).
pub fn capacity_of(id: &str, fam: usize) -> u64 {
    let tier = id.split_once(':').map_or(id, |(_, p)| p).split('_').next().unwrap_or("");
    match fam {
        0 => crate::energy::cable_capacity().iter().find(|(t, _)| *t == tier).map_or(0, |(_, c)| *c as u64),
        1 => crate::logistics::pipes().iter().find(|(t, ..)| *t == tier).map_or(0, |(_, c, _)| u64::from(*c)),
        2 => crate::logistics::tubes().iter().find(|(t, _)| *t == tier).map_or(0, |(_, c)| *c),
        _ => 0,
    }
}

fn held(host: &dyn Host, level: LevelRef, pos: [i32; 3], fam: usize) -> [u64; 3] {
    let Some(nbt) = host.block_entity(level, pos).and_then(|e| e.data(host)) else { return [0; 3] };
    let stored = match fam {
        0 => crate::power::energy_of(&nbt).max(0) as u64,
        1 => crate::tanks::read_fluids(&nbt, &[u32::MAX]).iter().map(|t| u64::from(t.amount)).sum(),
        2 => crate::tanks::read_chemicals(&nbt, &[u64::MAX]).iter().map(|t| t.amount).sum(),
        _ => 0,
    };
    let capacity = level.block(host, pos).map_or(0, |b| capacity_of(&b.id(host), fam));
    [stored, capacity, flow_at(host, level, pos)]
}

/// The name of what the transmitter at `pos` carries, if anything (its fluid block's name, the
/// chemical's own).
fn carried(host: &dyn Host, level: LevelRef, pos: [i32; 3], fam: usize) -> Option<Text> {
    let nbt = host.block_entity(level, pos)?.data(host)?;
    let (kind, id) = match fam {
        1 => ("block", crate::tanks::read_fluids(&nbt, &[u32::MAX]).into_iter().find(|t| t.amount > 0)?.fluid?),
        2 => ("chemical", crate::tanks::read_chemicals(&nbt, &[u64::MAX]).into_iter().find(|t| t.amount > 0)?.chemical?),
        _ => return None,
    };
    Some(Text::translate(format!("{kind}.{}", id.replacen(':', ".", 1)), vec![]))
}

/// Millibuckets as buckets, as Java writes the float.
fn buckets(mb: u64) -> String {
    format!("{:?}", mb as f32 / 1_000.0)
}

fn border(host: &mut dyn ServerHost, player: PlayerRef, title: Text) {
    say(host, player, Text::translate("network_reader.mekanism.border", vec![Text::literal("-------------"), Text::translate("generic.mekanism.square_bracket", vec![title])]));
}

fn end_border(host: &mut dyn ServerHost, player: PlayerRef) {
    say(host, player, Text::translate("network_reader.mekanism.border", vec![Text::literal("[=======]"), Text::literal("")]));
}

fn temperature(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], side: Option<Direction>) -> Option<f64> {
    let cap = level.capability(host, &crate::heat::HEAT, pos, side)?;
    Some(cap.temperature(host))
}

fn say_temperature(host: &mut dyn ServerHost, player: PlayerRef, kelvin: f64) {
    say(host, player, gray("network_reader.mekanism.temperature", vec![Text::literal(format!("{kelvin:.2} K"))]));
}

struct NetworkReader;

#[mod_api::horizon_part]
impl mod_api::ItemPart for NetworkReader {
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let pos = event.pos;
        host.block_entity(level, pos)?;
        let opposite = Direction::ALL.into_iter().find(|d| d.normal() == event.face.map(|v| -v));
        let mekanism = Text::translate("constants.mekanism.mod_name", vec![]);
        if let Some(fam) = family_at(&*host, level, pos) {
            border(host, player, mekanism);
            let name = std::cell::RefCell::new(None);
            let line = {
                let h: &dyn Host = &*host;
                walk(pos, |p| family_at(h, level, p) == Some(fam), |p| h.block_entity(level, p).is_some(), |p| {
                    let found = held(h, level, p, fam);
                    if found[0] > 0 && name.borrow().is_none() {
                        *name.borrow_mut() = carried(h, level, p, fam);
                    }
                    found
                })
            };
            say(host, player, gray("network_reader.mekanism.transmitters", vec![Text::literal(line.transmitters.to_string())]));
            say(host, player, gray("network_reader.mekanism.acceptors", vec![Text::literal(line.acceptors.to_string())]));
            let show = |v: u64| match fam {
                0 => Some(crate::mb_screen::joules(v)),
                1 | 2 => Some(v.to_string()),
                _ => None,
            };
            if let Some(b) = show(line.capacity.saturating_sub(line.stored)) {
                // `FluidNetwork.getNeededInfo` counts buckets.
                let needed = if fam == 1 { Text::translate("network.mekanism.fluid_needed", vec![Text::literal(buckets(line.capacity.saturating_sub(line.stored)))]) } else { Text::literal(b) };
                say(host, player, gray("network_reader.mekanism.needed", vec![needed]));
            }
            if let Some(b) = show(line.stored) {
                // `DynamicBufferedResourceNetwork.getStoredInfo`: what it is and how much.
                let stored = match name.into_inner() {
                    _ if fam == 0 => Text::literal(b),
                    Some(name) if line.stored > 0 => Text::translate("network.mekanism.mb_stored", vec![name, Text::literal(b)]),
                    _ => Text::translate("gui.mekanism.none", vec![]),
                };
                say(host, player, gray("network_reader.mekanism.buffer", vec![stored]));
            }
            if let Some(b) = show(line.flow) {
                let key = if fam == 0 { "generic.mekanism.per_tick" } else { "network.mekanism.mb_per_tick" };
                say(host, player, gray("network_reader.mekanism.throughput", vec![Text::translate(key, vec![Text::literal(b)])]));
            }
            if fam <= 2 {
                // `getNetworkReaderCapacity`: the bare number, for energy too.
                say(host, player, gray("network_reader.mekanism.capacity", vec![Text::literal(line.capacity.to_string())]));
            }
            if let Some(stats) = crate::heat::network_stats(host.dimension(), pos) {
                // `HeatNetwork.getStoredInfo`, `getFlowInfo`.
                let k = |v: f64| Text::literal(format!("{} K", crate::gui::kelvin(v)));
                say(host, player, gray("network_reader.mekanism.buffer", vec![Text::translate("network.mekanism.heat_stored", vec![k(stats.mean)])]));
                let flow = match stats.efficiency() {
                    Some(e) => Text::translate("network.mekanism.heat_flow.efficiency", vec![k(stats.transferred), k(stats.lost), Text::translate("generic.mekanism.percent", vec![Text::literal(e.to_string())])]),
                    None => Text::translate("network.mekanism.heat_flow", vec![k(stats.transferred), k(stats.lost)]),
                };
                say(host, player, gray("network_reader.mekanism.throughput", vec![flow]));
            }
            if let Some(t) = temperature(host, level, pos, opposite) {
                say_temperature(host, player, t);
            }
            end_border(host, player);
        } else if let Some(t) = temperature(host, level, pos, opposite) {
            border(host, player, mekanism);
            say_temperature(host, player, t);
            end_border(host, player);
        } else {
            // `displayConnectedNetworks`: each transmitter kind touching the block, and on which sides.
            let mut sides: Vec<(usize, Vec<Direction>)> = Vec::new();
            for d in Direction::ALL {
                if let Some(fam) = family_at(&*host, level, step(pos, d)) {
                    match sides.iter_mut().find(|(f, _)| *f == fam) {
                        Some((_, list)) => list.push(d),
                        None => sides.push((fam, vec![d])),
                    }
                }
            }
            for (fam, list) in sides {
                border(host, player, Text::translate(FAMILIES[fam].1, vec![]));
                let names = list.iter().map(|d| format!("{d:?}").to_lowercase()).collect::<Vec<_>>().join(", ");
                say(host, player, gray("network_reader.mekanism.connected", vec![Text::translate("generic.mekanism.square_bracket", vec![Text::literal(names)])]));
                end_border(host, player);
            }
        }
        Some(InteractionResult::Consume)
    }
}

pub fn register(r: &mut dyn Registrar) {
    let dictionary = r.item_key(DICTIONARY);
    r.item_part(dictionary, Dictionary);
    let reader = r.item_key(NETWORK_READER);
    r.item_part(reader, NetworkReader);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_by_id() {
        assert_eq!(family("mekanism:basic_universal_cable"), Some(0));
        assert_eq!(family("mekanism:ultimate_mechanical_pipe"), Some(1));
        assert_eq!(family("mekanism:elite_pressurized_tube"), Some(2));
        assert_eq!(family("mekanism:basic_thermodynamic_conductor"), Some(3));
        assert_eq!(family("mekanism:restrictive_transporter"), Some(4));
        assert_eq!(family("mekanism:basic_logistical_transporter"), Some(4));
        assert_eq!(family("mekanism:energy_cube"), None);
    }

    #[test]
    fn a_walk_counts_a_line_and_what_it_touches() {
        // Three cables along x, a machine at each end and one beside the middle.
        let cables = [[0, 0, 0], [1, 0, 0], [2, 0, 0]];
        let machines = [[-1, 0, 0], [3, 0, 0], [1, 1, 0]];
        let line = walk([0, 0, 0], |p| cables.contains(&p), |p| machines.contains(&p), |p| [10, 100, u64::from(p == [2, 0, 0]) * 7]);
        assert_eq!(line, Line { transmitters: 3, acceptors: 3, stored: 30, capacity: 300, flow: 7 });
        // Each tier's own capacity.
        assert_eq!(capacity_of("mekanism:elite_universal_cable", 0), 1_024_000);
        assert_eq!(capacity_of("mekanism:ultimate_mechanical_pipe", 1), 128_000);
        assert_eq!(capacity_of("mekanism:basic_pressurized_tube", 2), 4_000);
        assert_eq!((buckets(2_000), buckets(1_500)), ("2.0".to_owned(), "1.5".to_owned()));
        assert_eq!(matching(&["a", "b", "c"], |t| t != "b"), vec!["a", "c"]);
    }
}
