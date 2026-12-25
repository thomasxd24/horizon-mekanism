//! The dictionary (`ItemDictionary`) and the network reader (`ItemNetworkReader`).
//!
//! The dictionary prints the tags of what it is used on in chat: a block's block, fluid and
//! block entity tags, a mob's entity type tags, the fluid looked at; sneak-using it lists the
//! item tags of the item in the other hand (Mekanism opens a screen to drop items into). Every
//! list is every tag the game holds the thing in, any mod's (`Tags::*_tags`); only where the
//! game has no tag tables yet does it fall back to the names vanilla and this mod know
//! (`generated::*_TAGS`).
//!
//! The network reader prints what a transmitter's network holds. Transmitters here have no
//! network object (`networks.rs`), so it follows the line as they do: the connected
//! transmitters of the same kind that can hold the same, how many, the sides on which they touch
//! a block that takes part (`NetworkAcceptorCache.getAcceptorCount`), the sum of what they hold,
//! what they could hold more (needed) and in all (capacity, each tier's own), and what the
//! network sent out on its last tick (`prevTransferAmount`), plus the temperature of a heat
//! block. Shift writes energy out in full.

use crate::generated::{BLOCK_TAGS, ENTITY_TYPE_TAGS, FLUID_TAGS, ITEM_TAGS};
use mod_api::{ClipBlock, ClipFluid, Direction, Hand, Host, HostSide, Identifier, InteractionResult, LevelRef, PlayerRef, Registrar, ServerHost, Text};
use crate::transporters::side_index;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

pub const DICTIONARY: &str = "mekanism:dictionary";
pub const NETWORK_READER: &str = "mekanism:network_reader";
/// What each network last handed to the blocks along it, kept at the member that ran it:
/// (dimension, pos) → (game time, amount).
type Flows = HashMap<(String, [i32; 3]), (i64, u64)>;
static FLOW: Mutex<Option<Flows>> = Mutex::new(None);

/// The network run by the transmitter at `pos` handed `amount` to other blocks this tick
/// (`prevTransferAmount`).
pub fn flowed(host: &dyn Host, level: LevelRef, pos: [i32; 3], amount: u64) {
    let now = level.game_time(host).unwrap_or(0);
    let mut f = FLOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let map = f.get_or_insert_with(HashMap::new);
    if map.len() > 65_536 {
        map.retain(|_, (t, _)| now - *t <= 1);
    }
    map.insert((host.dimension().to_owned(), pos), (now, amount));
}

/// The last tick a network with these members ran: any of them may have run it.
fn latest(flows: impl Iterator<Item = (i64, u64)>, now: i64) -> u64 {
    flows.filter(|(t, _)| (0..=1).contains(&(now - t))).max_by_key(|(t, _)| *t).map_or(0, |(_, n)| n)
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

/// One transmitter as the walk sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Piece {
    /// The sides it joins on.
    pub open: [bool; 6],
    pub color: Option<u8>,
    /// What it holds, if anything, and how much of how much.
    pub resource: Option<String>,
    pub stored: u64,
    pub capacity: u64,
}

/// What a walk of one network found.
#[derive(Debug, Default, PartialEq)]
pub struct Line {
    pub members: Vec<[i32; 3]>,
    /// The blocks beside it, not transmitters, and the side of theirs it touches.
    pub touched: Vec<([i32; 3], Direction)>,
    pub resource: Option<String>,
    pub stored: u64,
    pub capacity: u64,
}

/// What stands beside a transmitter.
pub enum Beside {
    /// One of its kind.
    Same(Piece),
    /// A transmitter of another kind, which never takes part.
    Other,
    Block,
}

/// Follows the network from `start` (`Transmitter.canConnectMutual`,
/// `isValidTransmitterBasic`).
pub fn walk(start: [i32; 3], look: impl Fn([i32; 3]) -> Beside) -> Line {
    let Beside::Same(first) = look(start) else { return Line::default() };
    let mut line = Line { members: vec![start], resource: first.resource.clone(), stored: first.stored, capacity: first.capacity, ..Line::default() };
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([(start, first)]);
    while let Some((pos, piece)) = queue.pop_front() {
        for d in Direction::ALL {
            let at = step(pos, d);
            if !piece.open[side_index(d)] || seen.contains(&at) {
                continue;
            }
            match look(at) {
                Beside::Block => line.touched.push((at, d.opposite())),
                Beside::Other => {}
                Beside::Same(next) => {
                    let other = next.resource.is_some() && line.resource.is_some() && next.resource != line.resource;
                    if !next.open[side_index(d.opposite())] || other || !crate::transporters::colors_join(piece.color, next.color) {
                        continue;
                    }
                    seen.insert(at);
                    line.members.push(at);
                    line.stored += next.stored;
                    line.capacity += next.capacity;
                    if line.resource.is_none() {
                        line.resource = next.resource.clone();
                    }
                    queue.push_back((at, next));
                }
            }
        }
    }
    line
}

/// The network the transmitter of family `fam` at `pos` is part of, its touched blocks only
/// those that take part (`Transmitter.getAcceptor`).
fn survey(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], fam: usize) -> Line {
    let mut line = {
        let h: &dyn Host = &*host;
        walk(pos, |at| match family_at(h, level, at) {
            None => Beside::Block,
            Some(f) if f != fam => Beside::Other,
            Some(_) => {
                let nbt = h.block_entity(level, at).and_then(|e| e.data(h)).unwrap_or_default();
                let open = crate::transporters::connections(&nbt).map(|c| c != crate::transporters::Connection::None);
                let (resource, stored) = match fam {
                    0 => (None, crate::networks::Medium::Energy.held(&nbt).1),
                    1 => crate::networks::Medium::Fluid.held(&nbt),
                    2 => crate::networks::Medium::Chemical.held(&nbt),
                    _ => (None, 0),
                };
                let color = if fam == 4 { crate::transporters::color_of(&nbt) } else { None };
                let capacity = level.block(h, at).map_or(0, |b| capacity_of(&b.id(h), fam));
                Beside::Same(Piece { open, color, resource, stored, capacity })
            }
        })
    };
    line.touched.retain(|(at, side)| {
        let side = Some(*side);
        match fam {
            0 => level.capability(host, &mod_api::ENERGY, *at, side).is_some(),
            1 => level.capability(host, &mod_api::FLUIDS, *at, side).is_some(),
            2 => level.capability(host, &crate::transfer::CHEMICAL, *at, side).is_some(),
            3 => level.capability(host, &crate::heat::HEAT, *at, side).is_some(),
            _ => level.capability(host, &mod_api::ITEMS, *at, side).is_some(),
        }
    });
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

/// The name of what a network carries (a fluid's block's name, a chemical's own).
fn name_of(id: &str, fam: usize) -> Text {
    let kind = if fam == 1 { "block" } else { "chemical" };
    Text::translate(format!("{kind}.{}", id.replacen(':', ".", 1)), vec![])
}

/// `EnergyDisplay`: short, or in full.
fn energy(v: u64, full: bool) -> String {
    if full && v < i64::MAX as u64 { format!("{} FE", crate::mb_screen::format(v)) } else { crate::mb_screen::joules(v) }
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
    let shown = crate::units::server(&*host, kelvin, true);
    say(host, player, gray("network_reader.mekanism.temperature", vec![Text::literal(shown)]));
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
            let line = survey(host, level, pos, fam);
            let shift = sneaking(&*host, player);
            let now = level.game_time(&*host).unwrap_or(0);
            let flow = {
                let dimension = host.dimension().to_owned();
                let flows = FLOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                latest(line.members.iter().filter_map(|p| flows.as_ref()?.get(&(dimension.clone(), *p)).copied()), now)
            };
            say(host, player, gray("network_reader.mekanism.transmitters", vec![Text::literal(line.members.len().to_string())]));
            say(host, player, gray("network_reader.mekanism.acceptors", vec![Text::literal(line.touched.len().to_string())]));
            let needed = line.capacity.saturating_sub(line.stored);
            if fam <= 2 {
                // `FluidNetwork.getNeededInfo` counts buckets.
                let needed = match fam {
                    0 => Text::literal(energy(needed, shift)),
                    1 => Text::translate("network.mekanism.fluid_needed", vec![Text::literal(buckets(needed))]),
                    _ => Text::literal(needed.to_string()),
                };
                say(host, player, gray("network_reader.mekanism.needed", vec![needed]));
                // `DynamicBufferedResourceNetwork.getStoredInfo`: what it is and how much.
                let stored = match &line.resource {
                    _ if fam == 0 => Text::literal(energy(line.stored, shift)),
                    Some(id) if line.stored > 0 => Text::translate("network.mekanism.mb_stored", vec![name_of(id, fam), Text::literal(line.stored.to_string())]),
                    _ => Text::translate("gui.mekanism.none", vec![]),
                };
                say(host, player, gray("network_reader.mekanism.buffer", vec![stored]));
                let (key, flow) = if fam == 0 { ("generic.mekanism.per_tick", energy(flow, shift)) } else { ("network.mekanism.mb_per_tick", flow.to_string()) };
                say(host, player, gray("network_reader.mekanism.throughput", vec![Text::translate(key, vec![Text::literal(flow)])]));
            }
            if fam <= 2 {
                // `getNetworkReaderCapacity`: the bare number, for energy too.
                say(host, player, gray("network_reader.mekanism.capacity", vec![Text::literal(line.capacity.to_string())]));
            }
            if let Some(stats) = crate::heat::network_stats(host.dimension(), pos) {
                // `HeatNetwork.getStoredInfo`, `getFlowInfo`.
                let mean = Text::literal(crate::units::server(&*host, stats.mean, true));
                let k = {
                    let h: &dyn Host = &*host;
                    [stats.transferred, stats.lost].map(|v| Text::literal(crate::units::server(h, v, false)))
                };
                say(host, player, gray("network_reader.mekanism.buffer", vec![Text::translate("network.mekanism.heat_stored", vec![mean])]));
                let flow = match stats.efficiency() {
                    Some(e) => Text::translate("network.mekanism.heat_flow.efficiency", vec![k[0].clone(), k[1].clone(), Text::translate("generic.mekanism.percent", vec![Text::literal(e.to_string())])]),
                    None => Text::translate("network.mekanism.heat_flow", k.to_vec()),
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
            // `displayConnectedNetworks`: each network touching the block, and on which of its sides.
            let mut told: Vec<(usize, HashSet<[i32; 3]>)> = Vec::new();
            for d in Direction::ALL {
                let at = step(pos, d);
                let Some(fam) = family_at(&*host, level, at) else { continue };
                if told.iter().any(|(f, members)| *f == fam && members.contains(&at)) {
                    continue;
                }
                let line = survey(host, level, at, fam);
                let sides: Vec<Direction> = Direction::ALL.into_iter().filter(|d| line.touched.contains(&(pos, *d))).collect();
                told.push((fam, line.members.into_iter().collect()));
                if sides.is_empty() {
                    continue;
                }
                border(host, player, Text::translate(FAMILIES[fam].1, vec![]));
                let names = sides
                    .iter()
                    .map(|d| Text::translate(format!("direction.mekanism.{}", format!("{d:?}").to_lowercase()), vec![]))
                    .reduce(|a, b| Text::translate("generic.mekanism.with_comma", vec![a, b]))
                    .unwrap_or_else(|| Text::literal(""));
                say(host, player, gray("network_reader.mekanism.connected", vec![Text::translate("generic.mekanism.square_bracket", vec![names])]));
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
    fn a_walk_follows_one_network() {
        // Three pipes along x, the middle one touching a machine above; a machine at each end;
        // beyond a side turned off another pipe, and one of another fluid.
        let water = |n| Piece { open: [true; 6], resource: Some("minecraft:water".into()), stored: n, capacity: 100, color: None };
        let look = |p: [i32; 3]| match p {
            [0, 0, 0] => Beside::Same(Piece { resource: None, stored: 0, ..water(0) }),
            [1, 0, 0] => Beside::Same(Piece { open: [true, true, true, false, true, true], ..water(10) }),
            [2, 0, 0] => Beside::Same(water(7)),
            [1, 0, 1] | [1, 0, -1] => Beside::Same(Piece { open: [false; 6], ..water(50) }),
            [2, 0, 1] => Beside::Same(Piece { resource: Some("minecraft:lava".into()), ..water(3) }),
            [2, 0, -1] => Beside::Other,
            _ => Beside::Block,
        };
        let line = walk([0, 0, 0], look);
        assert_eq!(line.members, vec![[0, 0, 0], [1, 0, 0], [2, 0, 0]]);
        assert_eq!((line.stored, line.capacity, line.resource.as_deref()), (17, 300, Some("minecraft:water")));
        assert!(line.touched.contains(&([-1, 0, 0], Direction::East)) && line.touched.contains(&([1, 1, 0], Direction::Down)));
        assert!(!line.touched.iter().any(|(p, _)| *p == [2, 0, -1] || *p == [2, 0, 1]));
        // Two networks' members ran on the last ticks: the latest counts, once.
        assert_eq!(latest([(9, 70), (10, 50), (3, 999)].into_iter(), 10), 50);
        assert_eq!((energy(1_500_000, false), energy(1_500_000, true)), ("1.5 MFE".to_owned(), "1,500,000 FE".to_owned()));
        // Each tier's own capacity.
        assert_eq!(capacity_of("mekanism:elite_universal_cable", 0), 1_024_000);
        assert_eq!(capacity_of("mekanism:ultimate_mechanical_pipe", 1), 128_000);
        assert_eq!(capacity_of("mekanism:basic_pressurized_tube", 2), 4_000);
        assert_eq!((buckets(2_000), buckets(1_500)), ("2.0".to_owned(), "1.5".to_owned()));
        assert_eq!(matching(&["a", "b", "c"], |t| t != "b"), vec!["a", "c"]);
    }
}
