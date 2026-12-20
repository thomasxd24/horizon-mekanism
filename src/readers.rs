//! The dictionary (`ItemDictionary`) and the network reader (`ItemNetworkReader`).
//!
//! The dictionary prints the tags of what it is used on in chat: a block's block, fluid and
//! block entity tags, a mob's entity type tags, the fluid looked at; sneak-using it lists the
//! item tags of the item in the other hand (Mekanism opens a screen to drop items into). Tags
//! are checked against every tag vanilla and this mod name (`generated::*_TAGS`).
//!
//! The network reader prints what a transmitter line holds. Transmitters here have no network
//! object (`power.rs`, `logistics.rs`), so it walks the connected transmitters of the same kind:
//! their count, the blocks they touch and the sum of what they hold, plus the temperature of a
//! heat block.

use crate::generated::{BLOCK_TAGS, ENTITY_TYPE_TAGS, FLUID_TAGS, ITEM_TAGS};
use mod_api::{ClipBlock, ClipFluid, Direction, Hand, Host, HostSide, Identifier, InteractionResult, LevelRef, PlayerRef, Registrar, ServerHost, Text};
use std::collections::{HashSet, VecDeque};

pub const DICTIONARY: &str = "mekanism:dictionary";
pub const NETWORK_READER: &str = "mekanism:network_reader";
/// The most transmitters a reading walks.
const MAX_WALK: usize = 4096;

fn say(host: &mut dyn ServerHost, player: PlayerRef, line: Text) {
    let _ = player.tell(host, line);
}

fn gray(key: &str, args: Vec<Text>) -> Text {
    Text::translate(key, args)
}

/// `sendTagsToPlayer`: the heading and one line per tag; false when there are none.
fn send_tags(host: &mut dyn ServerHost, player: PlayerRef, found: &str, tags: &[&str]) -> bool {
    if tags.is_empty() {
        return false;
    }
    say(host, player, Text::translate(found, vec![]));
    for t in tags {
        say(host, player, Text::translate("dictionary.mekanism.key", vec![Text::literal(*t)]));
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

fn block_tags(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Vec<&'static str> {
    let Some(block) = level.block(host, pos) else { return Vec::new() };
    matching(&BLOCK_TAGS, |t| host.block_in_tag(block, t) == Some(true))
}

fn fluid_tags(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Vec<&'static str> {
    let Some(state) = level.fluid_state(host, pos).filter(|f| !f.is_empty()) else { return Vec::new() };
    let id = state.fluid.id(host);
    matching(&FLUID_TAGS, |t| host.fluid_in_tag(&id, t) == Some(true))
}

fn item_tags(host: &dyn Host, item: mod_api::ItemKey) -> Vec<&'static str> {
    matching(&ITEM_TAGS, |t| {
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
        let any_block = send_tags(host, player, "dictionary.mekanism.tags_found.block", &blocks);
        let any_fluid = send_tags(host, player, "dictionary.mekanism.tags_found.fluid", &fluids);
        if !any_block && !any_fluid {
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
        let tags = matching(&ENTITY_TYPE_TAGS, |t| host.entity_type_in_tag(&kind, t));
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
}

/// Walks the line from `start` through neighbours `same` says are of its family; `acceptor`
/// says whether a neighbour outside it takes part (a block entity).
pub fn walk(start: [i32; 3], same: impl Fn([i32; 3]) -> bool, acceptor: impl Fn([i32; 3]) -> bool, held: impl Fn([i32; 3]) -> u64) -> Line {
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([start]);
    let mut touched = HashSet::new();
    let mut line = Line::default();
    while let Some(pos) = queue.pop_front() {
        line.transmitters += 1;
        line.stored += held(pos);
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

fn held(host: &dyn Host, level: LevelRef, pos: [i32; 3], fam: usize) -> u64 {
    let Some(nbt) = host.block_entity(level, pos).and_then(|e| e.data(host)) else { return 0 };
    match fam {
        0 => crate::power::energy_of(&nbt).max(0) as u64,
        1 => crate::tanks::read_fluids(&nbt, &[u32::MAX]).iter().map(|t| u64::from(t.amount)).sum(),
        2 => crate::tanks::read_chemicals(&nbt, &[u64::MAX]).iter().map(|t| t.amount).sum(),
        _ => 0,
    }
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
            let line = {
                let h: &dyn Host = &*host;
                walk(pos, |p| family_at(h, level, p) == Some(fam), |p| h.block_entity(level, p).is_some(), |p| held(h, level, p, fam))
            };
            say(host, player, gray("network_reader.mekanism.transmitters", vec![Text::literal(line.transmitters.to_string())]));
            say(host, player, gray("network_reader.mekanism.acceptors", vec![Text::literal(line.acceptors.to_string())]));
            let buffer = match fam {
                0 => Some(crate::mb_screen::joules(line.stored)),
                1 | 2 => Some(format!("{} mB", line.stored)),
                _ => None,
            };
            if let Some(b) = buffer {
                say(host, player, gray("network_reader.mekanism.buffer", vec![Text::literal(b)]));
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
        let line = walk([0, 0, 0], |p| cables.contains(&p), |p| machines.contains(&p), |_| 10);
        assert_eq!(line, Line { transmitters: 3, acceptors: 3, stored: 30 });
        assert_eq!(matching(&["a", "b", "c"], |t| t != "b"), vec!["a", "c"]);
    }
}
