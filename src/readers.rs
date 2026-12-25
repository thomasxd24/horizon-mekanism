//! The dictionary (`ItemDictionary`) and the network reader (`ItemNetworkReader`).
//!
//! The dictionary prints the tags of what it is used on in chat: a block's block, fluid and
//! block entity tags, a mob's entity type tags, the fluid looked at; sneak-using it in the air
//! opens its screen (`dictionary.rs`). Every list is every tag the game holds the thing in, any
//! mod's (`Tags::*_tags`); only where the game has no tag tables yet does it fall back to the
//! names vanilla and this mod know (`generated::*_TAGS`).
//!
//! The network reader prints what a transmitter's network holds. Transmitters here have no
//! network object (`networks.rs`), so it walks the joined transmitters of the same kind: their
//! count, the faces they send to that take part (acceptors), the sum of what they hold, what
//! they could hold more (needed) and in all (capacity), and what left the network on the last
//! tick (throughput); a heat network's numbers are its last update's (`heat::network_stats`).

use crate::generated::{BLOCK_TAGS, ENTITY_TYPE_TAGS, FLUID_TAGS, ITEM_TAGS};
use crate::mek_build::colored;
use crate::networks::Medium;
use crate::transporters::{colors_join, side_index, Connection};
use mod_api::{
    BlockKey, ClipBlock, ClipFluid, Direction, Host, HostSide, Identifier, InteractionResult, ItemKey, LevelRef, PlayerRef, Registrar, ServerHost, Text, ENERGY, FLUIDS, ITEMS,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

pub const DICTIONARY: &str = "mekanism:dictionary";
pub const NETWORK_READER: &str = "mekanism:network_reader";

/// `EnumColor`'s `DARK_BLUE`, `DARK_GREEN`, `GRAY` and `DARK_GRAY`.
const DARK_BLUE: &str = "#366BD0";
const DARK_GREEN: &str = "#59C15F";
const GRAY: &str = "#CFCFCF";
const DARK_GRAY: &str = "#7A7A7A";

/// Flows kept before stale ones are dropped.
const MAX_FLOWS: usize = 65_536;

/// What each network last handed out, by the transmitter that led it: (dimension, pos) → (game
/// time, amount).
type Flows = HashMap<(String, [i32; 3]), (i64, u64)>;
static FLOW: Mutex<Option<Flows>> = Mutex::new(None);

/// The network the transmitter at `pos` leads handed `amount` to other blocks this tick
/// (`prevTransferAmount`). Nothing is kept too: the leader may have been another a tick ago.
pub fn flowed(host: &dyn Host, level: LevelRef, pos: [i32; 3], amount: u64) {
    let now = level.game_time(host).unwrap_or(0);
    let Ok(mut f) = FLOW.lock() else { return };
    let map = f.get_or_insert_with(HashMap::new);
    if map.len() > MAX_FLOWS {
        map.retain(|_, (t, _)| now - *t <= 1);
    }
    map.insert((host.dimension().to_owned(), pos), (now, amount));
}

/// What a transmitter's network handed out on the last tick or this one, and when.
fn flow_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<(i64, u64)> {
    let now = level.game_time(host).unwrap_or(0);
    let flows = FLOW.lock().ok()?;
    flows.as_ref()?.get(&(host.dimension().to_owned(), pos)).copied().filter(|(t, _)| now - t <= 1)
}

fn say(host: &mut dyn ServerHost, player: PlayerRef, line: Text) {
    let _ = player.tell(host, line);
}

/// `MekanismUtils.logFormat`: `[Mekanism]` in blue, then the message in `color`.
pub(crate) fn log_format(color: &str, key: &str) -> Text {
    let name = Text::translate("constants.mekanism.mod_name", vec![]);
    colored(Text::translate("constants.mekanism.log_format", vec![name, colored(Text::translate(key, vec![]), color)]), DARK_BLUE)
}

/// `sendTagsToPlayer`: the heading and one line per tag; false when there are none.
fn send_tags(host: &mut dyn ServerHost, player: PlayerRef, found: &str, tags: &[String]) -> bool {
    if tags.is_empty() {
        return false;
    }
    say(host, player, log_format(GRAY, found));
    for t in tags {
        say(host, player, colored(Text::translate("dictionary.mekanism.key", vec![Text::literal(t.as_str())]), DARK_GREEN));
    }
    true
}

fn no_key(host: &mut dyn ServerHost, player: PlayerRef) {
    say(host, player, log_format(GRAY, "dictionary.mekanism.no_key"));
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

/// The block tags `block` is in.
pub(crate) fn tags_of_block(host: &dyn Host, block: BlockKey) -> Vec<String> {
    named(host, host.tags().block_tags(block), &BLOCK_TAGS, |t| host.block_in_tag(block, t) == Some(true))
}

/// The fluid tags `fluid` is in.
pub(crate) fn tags_of_fluid(host: &dyn Host, fluid: &str) -> Vec<String> {
    named(host, host.fluid_key(fluid).and_then(|k| host.tags().fluid_tags(k)), &FLUID_TAGS, |t| host.fluid_in_tag(fluid, t) == Some(true))
}

/// `RegistryUtils.getBEHolder(type).tags()`; no fallback list (no block entity type tags are
/// named anywhere).
pub(crate) fn tags_of_block_entity_type(host: &dyn Host, kind: &str) -> Vec<String> {
    named(host, host.tags().block_entity_type_tags(kind), &[], |_| false)
}

/// `entity.getType().getTags()`.
pub(crate) fn entity_type_tags(host: &dyn Host, kind: &str) -> Vec<String> {
    named(host, host.tags().entity_type_tags(kind), &ENTITY_TYPE_TAGS, |t| host.entity_type_in_tag(kind, t))
}

/// The item tags `item` is in.
pub(crate) fn item_tags(host: &dyn Host, item: ItemKey) -> Vec<String> {
    named(host, host.tags().item_tags(item), &ITEM_TAGS, |t| {
        let Ok(id) = Identifier::parse(t) else { return false };
        host.tags().key(&id).and_then(|k| host.tags().is_in_tag(item, k)) == Some(true)
    })
}

/// The fluid at `pos`, if any.
fn fluid_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<String> {
    level.fluid_state(host, pos).filter(|f| !f.is_empty()).map(|f| f.fluid.id(host))
}

fn sneaking(host: &dyn Host, player: PlayerRef) -> bool {
    player.entity().is_shift_key_down(host) == Some(true)
}

fn look(rotation: [f32; 2]) -> [f64; 3] {
    let (yaw, pitch) = (f64::from(rotation[0]).to_radians(), f64::from(rotation[1]).to_radians());
    [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()]
}

/// The fluid `player` looks at (`player.pick(player.blockInteractionRange(), 1, true)`).
fn fluid_looked_at(host: &dyn Host, player: PlayerRef) -> Option<String> {
    let level = player.level(host)?;
    let eye = player.entity().eye_position(host)?;
    let dir = look(player.entity().rotation(host)?);
    let range = host.living(player.entity()).and_then(|l| l.attribute_value(host, "minecraft:block_interaction_range")).unwrap_or(4.5);
    let to = std::array::from_fn(|i| eye[i] + dir[i] * range);
    let hit = level.clip(host, eye, to, ClipBlock::Outline, ClipFluid::Any).filter(|h| !h.miss)?;
    fluid_at(host, level, hit.block)
}

struct Dictionary;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Dictionary {
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        // A block without a block entity passes while sneaking, on both sides: the item is then
        // used in the air.
        let taken = |host: &dyn Host| -> Option<(PlayerRef, LevelRef)> {
            let player = host.player(event.player)?;
            let level = player.level(host)?;
            (host.block_entity(level, event.pos).is_some() || !sneaking(host, player)).then_some((player, level))
        };
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return taken(&*host).map(|_| InteractionResult::Success),
        };
        let (player, level) = taken(&*host)?;
        let blocks = level.block(&*host, event.pos).map(|b| tags_of_block(&*host, b)).unwrap_or_default();
        let fluids = fluid_at(&*host, level, event.pos).map(|f| tags_of_fluid(&*host, &f)).unwrap_or_default();
        let kind = host.block_entity(level, event.pos).and_then(|be| be.kind(&*host)).map(|k| k.id(&*host));
        let entities = kind.map(|k| tags_of_block_entity_type(&*host, &k)).unwrap_or_default();
        let any_block = send_tags(host, player, "dictionary.mekanism.tags_found.block", &blocks);
        let any_fluid = send_tags(host, player, "dictionary.mekanism.tags_found.fluid", &fluids);
        let any_entity = send_tags(host, player, "dictionary.mekanism.tags_found.block_entity_type", &entities);
        if !any_block && !any_fluid && !any_entity {
            no_key(host, player);
        }
        Some(InteractionResult::Success)
    }

    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => {
                let host: &dyn Host = &*host;
                let player = host.player(event.player)?;
                return (sneaking(host, player) || fluid_looked_at(host, player).is_some()).then_some(InteractionResult::SuccessServer);
            }
        };
        let player = host.player(event.player)?;
        if sneaking(&*host, player) {
            let _ = crate::dictionary::open(host, player, event.hand);
            return Some(InteractionResult::SuccessServer);
        }
        let fluid = fluid_looked_at(&*host, player)?;
        let tags = tags_of_fluid(&*host, &fluid);
        if !send_tags(host, player, "dictionary.mekanism.tags_found.fluid", &tags) {
            no_key(host, player);
        }
        Some(InteractionResult::SuccessServer)
    }

    fn item_interact_mob(&self, host: HostSide<'_>, event: &mut mod_api::ItemInteractMobEvent<'_>) -> Option<InteractionResult> {
        used_on_entity(host, event.kind)
    }
}

/// `ItemDictionary.interactLivingEntity`: the tags of the entity's type, unless sneaking.
fn used_on_entity(host: HostSide<'_>, kind: &str) -> Option<InteractionResult> {
    let host = match host {
        HostSide::Server(host) => host,
        HostSide::Client(host) => {
            let player = host.local_player()?;
            return (!sneaking(&*host, player)).then_some(InteractionResult::Success);
        }
    };
    let player = host.acting_player()?;
    if sneaking(&*host, player) {
        return None;
    }
    let tags = entity_type_tags(&*host, kind);
    if !send_tags(host, player, "dictionary.mekanism.tags_found.entity_type", &tags) {
        no_key(host, player);
    }
    Some(InteractionResult::Success)
}

/// Whether an entity is living but no mob, which `item_interact_mob` leaves out.
fn living_but_no_mob(kind: &str) -> bool {
    matches!(kind, "minecraft:player" | "minecraft:armor_stand" | "minecraft:mannequin")
}

/// `entity_interact`: the dictionary used on another player or an armour stand.
pub fn interact(host: HostSide<'_>, event: &mod_api::EntityInteractEvent<'_>) -> Option<InteractionResult> {
    let item = event.stack.filter(|_| living_but_no_mob(event.kind))?.item();
    let id = match &host {
        HostSide::Server(host) => item.id(&**host),
        HostSide::Client(host) => item.id(&**host),
    };
    if id != DICTIONARY {
        return None;
    }
    used_on_entity(host, event.kind)
}

/// The transmitter families a network reader walks, by block id suffix.
const FAMILIES: [(&str, &str); 5] = [
    ("universal_cable", "transmission.mekanism.energy"),
    ("mechanical_pipe", "transmission.mekanism.fluids"),
    ("pressurized_tube", "transmission.mekanism.chemicals"),
    ("thermodynamic_conductor", "transmission.mekanism.heat"),
    ("transporter", "transmission.mekanism.items"),
];
const CABLE: usize = 0;
const PIPE: usize = 1;
const TUBE: usize = 2;
const CONDUCTOR: usize = 3;

/// The family a block id belongs to.
pub fn family(id: &str) -> Option<usize> {
    let path = id.split_once(':').map_or(id, |(_, p)| p);
    FAMILIES.iter().position(|(suffix, _)| path.ends_with(suffix))
}

fn family_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<usize> {
    level.block(host, pos).and_then(|b| family(&b.id(host)))
}

/// A transmitter as a walk sees it.
#[derive(Clone, Debug)]
pub struct Node {
    pub sides: [Connection; 6],
    /// A transporter's paint.
    pub color: Option<u8>,
    /// What it holds, if anything.
    pub contents: Option<String>,
    pub stored: u64,
    pub capacity: u64,
    /// What its network last handed out, and when, if it led it.
    pub flow: Option<(i64, u64)>,
}

/// What a walk of one network found.
#[derive(Debug, Default)]
pub struct Line {
    pub members: HashSet<[i32; 3]>,
    /// The blocks its sending sides face, each with the face touched. Those that have the
    /// network's capability there are its acceptors.
    pub edges: Vec<([i32; 3], Direction)>,
    pub contents: Option<String>,
    pub stored: u64,
    pub capacity: u64,
    pub flow: u64,
    flow_time: Option<i64>,
}

impl Line {
    fn add(&mut self, pos: [i32; 3], node: &Node) {
        self.members.insert(pos);
        if self.contents.is_none() {
            self.contents.clone_from(&node.contents);
        }
        self.stored = self.stored.saturating_add(node.stored);
        self.capacity = self.capacity.saturating_add(node.capacity);
        // Only the last tick's: a network's leader may change from one tick to the next.
        if let Some((time, amount)) = node.flow {
            if self.flow_time.is_none_or(|t| t < time) {
                self.flow_time = Some(time);
                self.flow = amount;
            } else if self.flow_time == Some(time) {
                self.flow = self.flow.saturating_add(amount);
            }
        }
    }
}

/// Walks the network of the transmitter at `start`; `node` reads the transmitter of its family
/// at a position. Two join when neither side between them is none, their paints agree and they
/// don't hold different things. `conductors`: the members are each other's acceptors too
/// (`ThermodynamicConductor.isValidAcceptor`).
pub fn walk(start: [i32; 3], conductors: bool, node: impl Fn([i32; 3]) -> Option<Node>) -> Line {
    let mut line = Line::default();
    let Some(first) = node(start) else { return line };
    line.add(start, &first);
    let mut queue = VecDeque::from([(start, first.sides, first.color)]);
    let mut read = HashMap::from([(start, Some(first))]);
    while let Some((pos, sides, color)) = queue.pop_front() {
        for side in Direction::ALL {
            let arm = sides[side_index(side)];
            if arm == Connection::None {
                continue;
            }
            let at = crate::transfer::offset(pos, side);
            let face = side.opposite();
            let Some(next) = read.entry(at).or_insert_with(|| node(at)) else {
                if arm.can_send() {
                    line.edges.push((at, face));
                }
                continue;
            };
            if next.sides[side_index(face)] == Connection::None {
                continue;
            }
            if conductors && arm.can_send() {
                line.edges.push((at, face));
            }
            let differ = matches!((&line.contents, &next.contents), (Some(a), Some(b)) if a != b);
            if differ || !colors_join(color, next.color) || line.members.contains(&at) {
                continue;
            }
            line.add(at, next);
            queue.push_back((at, next.sides, next.color));
        }
    }
    line
}

/// A transmitter's capacity by its tier (`CableTier`, `PipeTier`, `TubeTier`).
pub fn capacity_of(id: &str, fam: usize) -> u64 {
    let tier = id.split_once(':').map_or(id, |(_, p)| p).split('_').next().unwrap_or("");
    match fam {
        CABLE => crate::energy::cable_capacity().iter().find(|(t, _)| *t == tier).map_or(0, |(_, c)| *c as u64),
        PIPE => crate::logistics::pipes().iter().find(|(t, ..)| *t == tier).map_or(0, |(_, c, _)| u64::from(*c)),
        TUBE => crate::logistics::tubes().iter().find(|(t, _)| *t == tier).map_or(0, |(_, c)| *c),
        _ => 0,
    }
}

/// The transmitter of family `fam` at `pos`, if there is one.
fn node_at(host: &dyn Host, level: LevelRef, pos: [i32; 3], fam: usize) -> Option<Node> {
    let id = level.block(host, pos)?.id(host);
    if family(&id) != Some(fam) {
        return None;
    }
    let nbt = host.block_entity(level, pos).and_then(|e| e.data(host)).unwrap_or_default();
    let (contents, stored) = match fam {
        CABLE => Medium::Energy.held(&nbt),
        PIPE => Medium::Fluid.held(&nbt),
        TUBE => Medium::Chemical.held(&nbt),
        _ => (None, 0),
    };
    Some(Node {
        sides: crate::transporters::sides_now(host, level, pos, &nbt),
        color: crate::transporters::color_of(&nbt),
        contents,
        stored,
        capacity: capacity_of(&id, fam),
        flow: if fam <= TUBE { flow_at(host, level, pos) } else { None },
    })
}

fn network_at(host: &dyn Host, level: LevelRef, pos: [i32; 3], fam: usize) -> Line {
    walk(pos, fam == CONDUCTOR, |p| node_at(host, level, p, fam))
}

/// Whether the block at `at` takes part in family `fam`'s networks on `face`.
fn is_acceptor(host: &mut dyn ServerHost, level: LevelRef, at: [i32; 3], face: Direction, fam: usize) -> bool {
    let side = Some(face);
    match fam {
        CABLE => level.capability(host, &ENERGY, at, side).is_some(),
        PIPE => level.capability(host, &FLUIDS, at, side).is_some(),
        TUBE => level.capability(host, &crate::transfer::CHEMICAL, at, side).is_some(),
        CONDUCTOR => level.capability(host, &crate::heat::HEAT, at, side).is_some(),
        _ => level.capability(host, &ITEMS, at, side).is_some(),
    }
}

/// The name of what a network holds: its fluid block's, or the chemical's own.
fn resource_name(id: &str, fam: usize) -> Text {
    let kind = if fam == PIPE { "block" } else { "chemical" };
    Text::translate(format!("{kind}.{}", id.replacen(':', ".", 1)), vec![])
}

/// A float as Java's `Float.toString` writes it.
fn java_float(v: f32) -> String {
    if v == 0.0 || (1e-3..1e7).contains(&v.abs()) {
        return format!("{v:?}");
    }
    let text = format!("{v:E}");
    match text.split_once('E') {
        Some((digits, power)) if !digits.contains('.') => format!("{digits}.0E{power}"),
        _ => text,
    }
}

/// Millibuckets as buckets.
fn buckets(mb: u64) -> String {
    java_float(mb as f32 / 1_000.0)
}

/// `EnergyDisplay`: the whole number when `full`.
fn energy(v: u64, full: bool) -> Text {
    let whole = full && v < i64::MAX as u64;
    Text::literal(if whole { format!("{} FE", crate::mb_screen::format(v)) } else { crate::mb_screen::joules(v) })
}

fn kelvin(host: &dyn Host, v: f64, zero: bool) -> Text {
    Text::literal(crate::units::server(host, v, zero))
}

fn bracket(inner: Text) -> Text {
    Text::translate("generic.mekanism.square_bracket", vec![inner])
}

/// `displayBorder`: `title` in blue between two dashed lines.
fn border(host: &mut dyn ServerHost, player: PlayerRef, title: Text) {
    say(host, player, colored(Text::translate("network_reader.mekanism.border", vec![Text::literal("-------------"), colored(title, DARK_BLUE)]), GRAY));
}

fn mekanism_border(host: &mut dyn ServerHost, player: PlayerRef) {
    border(host, player, bracket(Text::translate("constants.mekanism.mod_name", vec![])));
}

fn end_border(host: &mut dyn ServerHost, player: PlayerRef) {
    border(host, player, Text::literal("[=======]"));
}

/// One of the reader's lines: `network_reader.mekanism.<key>` in grey, its value darker.
fn entry(host: &mut dyn ServerHost, player: PlayerRef, key: &str, value: Text) {
    say(host, player, colored(Text::translate(format!("network_reader.mekanism.{key}"), vec![colored(value, DARK_GRAY)]), GRAY));
}

/// `compileList`: `[a, b, c]`.
fn compile_list(keys: impl IntoIterator<Item = String>) -> Text {
    let all = keys.into_iter().map(|k| Text::translate(k, vec![])).reduce(|list, next| Text::translate("generic.mekanism.with_comma", vec![list, next]));
    bracket(all.unwrap_or_default())
}

fn temperature(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], side: Option<Direction>) -> Option<f64> {
    let cap = level.capability(host, &crate::heat::HEAT, pos, side)?;
    Some(cap.temperature(host))
}

/// `displayTransmitterInfo`.
fn transmitter_info(host: &mut dyn ServerHost, player: PlayerRef, level: LevelRef, pos: [i32; 3], fam: usize, side: Option<Direction>) {
    let full = sneaking(&*host, player);
    let line = network_at(&*host, level, pos, fam);
    let acceptors = line.edges.iter().filter(|(at, face)| is_acceptor(host, level, *at, *face, fam)).count();
    let needed = line.capacity.saturating_sub(line.stored);
    mekanism_border(host, player);
    entry(host, player, "transmitters", Text::literal(line.members.len().to_string()));
    entry(host, player, "acceptors", Text::literal(acceptors.to_string()));
    if fam == CABLE {
        entry(host, player, "needed", energy(needed, full));
        entry(host, player, "buffer", energy(line.stored, full));
        entry(host, player, "throughput", Text::translate("generic.mekanism.per_tick", vec![energy(line.flow, full)]));
    } else if fam <= TUBE {
        // `FluidNetwork.getNeededInfo` counts buckets.
        let needed = if fam == PIPE { Text::translate("network.mekanism.fluid_needed", vec![Text::literal(buckets(needed))]) } else { Text::literal(needed.to_string()) };
        entry(host, player, "needed", needed);
        let stored = match &line.contents {
            Some(id) if line.stored > 0 => Text::translate("network.mekanism.mb_stored", vec![resource_name(id, fam), Text::literal(line.stored.to_string())]),
            _ => Text::translate("gui.mekanism.none", vec![]),
        };
        entry(host, player, "buffer", stored);
        entry(host, player, "throughput", Text::translate("network.mekanism.mb_per_tick", vec![Text::literal(line.flow.to_string())]));
    } else if fam == CONDUCTOR {
        let stats = crate::heat::network_stats(host.dimension(), pos).unwrap_or_default();
        let mean = kelvin(&*host, stats.mean, true);
        entry(host, player, "buffer", Text::translate("network.mekanism.heat_stored", vec![mean]));
        let (moved, lost) = (kelvin(&*host, stats.transferred, false), kelvin(&*host, stats.lost, false));
        let flow = match stats.efficiency() {
            Some(e) => Text::translate("network.mekanism.heat_flow.efficiency", vec![moved, lost, Text::translate("generic.mekanism.percent", vec![Text::literal(java_float(e as f32))])]),
            None => Text::translate("network.mekanism.heat_flow", vec![moved, lost]),
        };
        entry(host, player, "throughput", flow);
    }
    if fam <= TUBE {
        // `getNetworkReaderCapacity`: the bare number, for energy too.
        entry(host, player, "capacity", Text::literal(line.capacity.to_string()));
    }
    if let Some(t) = temperature(host, level, pos, side) {
        let t = kelvin(&*host, t, true);
        entry(host, player, "temperature", t);
    }
    end_border(host, player);
}

/// `displayConnectedNetworks`: each network the block at `pos` is an acceptor of, and the
/// block's faces it touches.
fn connected_networks(host: &mut dyn ServerHost, player: PlayerRef, level: LevelRef, pos: [i32; 3]) {
    let mut shown: Vec<(usize, HashSet<[i32; 3]>)> = Vec::new();
    for d in Direction::ALL {
        let at = crate::transfer::offset(pos, d);
        let Some(fam) = family_at(&*host, level, at) else { continue };
        if shown.iter().any(|(f, members)| *f == fam && members.contains(&at)) {
            continue;
        }
        let line = network_at(&*host, level, at, fam);
        let mut faces: Vec<usize> = line.edges.iter().filter(|(to, face)| *to == pos && is_acceptor(host, level, pos, *face, fam)).map(|(_, face)| side_index(*face)).collect();
        if faces.is_empty() {
            continue;
        }
        faces.sort_unstable();
        border(host, player, compile_list([FAMILIES[fam].1.to_owned()]));
        entry(host, player, "connected", compile_list(faces.into_iter().map(|i| format!("direction.mekanism.{}", crate::transporters::SIDE_NAMES[i]))));
        end_border(host, player);
        shown.push((fam, line.members));
    }
}

struct NetworkReader;

#[mod_api::horizon_part]
impl mod_api::ItemPart for NetworkReader {
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let pos = event.pos;
        // A bounding block has a block entity in Mekanism, so its faces are read too.
        if host.block_entity(level, pos).is_none() {
            crate::bounding::broken_main(&*host, level, pos)?;
        }
        let opposite = Direction::ALL.into_iter().find(|d| d.normal() == event.face.map(|v| -v));
        if let Some(fam) = family_at(&*host, level, pos) {
            transmitter_info(host, player, level, pos, fam, opposite);
        } else if let Some(t) = temperature(host, level, pos, opposite) {
            mekanism_border(host, player);
            let t = kelvin(&*host, t, true);
            entry(host, player, "temperature", t);
            end_border(host, player);
        } else {
            connected_networks(host, player, level, pos);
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

    fn node() -> Node {
        Node { sides: [Connection::Normal; 6], color: None, contents: None, stored: 0, capacity: 100, flow: None }
    }

    fn holding(id: &str, stored: u64) -> Node {
        Node { contents: Some(id.to_owned()), stored, ..node() }
    }

    /// `node` with its side towards `side` set to `to`.
    fn set(mut node: Node, side: Direction, to: Connection) -> Node {
        node.sides[side_index(side)] = to;
        node
    }

    /// A walk from the first of `nodes`, which lie along x.
    fn along_x(nodes: &[Node], conductors: bool) -> Line {
        walk([0, 0, 0], conductors, |p| if p[1] == 0 && p[2] == 0 { usize::try_from(p[0]).ok().and_then(|i| nodes.get(i).cloned()) } else { None })
    }

    #[test]
    fn the_dictionary_reads_players_and_armour_stands() {
        assert!(living_but_no_mob("minecraft:player") && living_but_no_mob("minecraft:armor_stand"));
        assert!(!living_but_no_mob("minecraft:cow") && !living_but_no_mob("minecraft:boat"));
    }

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
    fn a_walk_sums_a_network_and_lists_the_faces_it_sends_to() {
        let line = along_x(&[holding("energy", 10), node(), holding("energy", 20)], false);
        assert_eq!((line.members.len(), line.stored, line.capacity), (3, 30, 300));
        // Four sides around each and the two ends.
        assert_eq!(line.edges.len(), 14);
        assert!(line.edges.contains(&([-1, 0, 0], Direction::East)));
        assert!(line.edges.contains(&([3, 0, 0], Direction::West)));
    }

    #[test]
    fn a_block_touched_twice_counts_by_face() {
        // Two cables around a corner, both touching [1, 1, 0].
        let cables = [[0, 0, 0], [1, 0, 0], [0, 1, 0]];
        let line = walk([0, 0, 0], false, |p| cables.contains(&p).then(node));
        assert_eq!(line.edges.iter().filter(|(at, _)| *at == [1, 1, 0]).count(), 2);
    }

    #[test]
    fn only_sending_sides_face_acceptors() {
        let one = set(set(node(), Direction::Up, Connection::Pull), Direction::Down, Connection::None);
        let line = along_x(&[set(one, Direction::North, Connection::Push)], false);
        assert_eq!(line.edges.len(), 4);
        assert!(!line.edges.iter().any(|(at, _)| *at == [0, 1, 0] || *at == [0, -1, 0]));
    }

    #[test]
    fn a_none_side_paint_or_contents_split_a_network() {
        let len = |nodes: &[Node]| along_x(nodes, false).members.len();
        assert_eq!(len(&[node(), set(node(), Direction::West, Connection::None)]), 1);
        assert_eq!(len(&[set(node(), Direction::East, Connection::None), node()]), 1);
        assert_eq!(len(&[set(node(), Direction::East, Connection::Pull), node()]), 2);
        let painted = |c| Node { color: Some(c), ..node() };
        assert_eq!(len(&[painted(1), painted(2)]), 1);
        assert_eq!(len(&[painted(1), node(), painted(2)]), 3);
        // An empty pipe between water and lava joins only the first.
        assert_eq!(len(&[holding("minecraft:water", 1), node(), holding("minecraft:lava", 1)]), 2);
        // Another network's transmitter is no acceptor.
        assert!(!along_x(&[painted(1), painted(2)], false).edges.iter().any(|(at, _)| *at == [1, 0, 0]));
    }

    #[test]
    fn conductors_count_each_other() {
        let line = along_x(&[node(), node()], true);
        assert_eq!(line.members.len(), 2);
        assert_eq!(line.edges.len(), 12);
        let line = along_x(&[node(), set(node(), Direction::West, Connection::None)], true);
        assert_eq!(line.edges.len(), 5);
    }

    #[test]
    fn the_flow_is_the_last_ticks_alone() {
        let led = |time, amount| Node { flow: Some((time, amount)), ..node() };
        assert_eq!(along_x(&[led(4, 100), led(5, 7)], false).flow, 7);
        assert_eq!(along_x(&[led(5, 0), led(4, 100)], false).flow, 0);
        assert_eq!(along_x(&[led(5, 3), node(), led(5, 7)], false).flow, 10);
    }

    #[test]
    fn a_walk_has_no_limit() {
        let line = walk([0, 0, 0], false, |p| ((0..5_000).contains(&p[0]) && p[1] == 0 && p[2] == 0).then(node));
        assert_eq!(line.members.len(), 5_000);
    }

    #[test]
    fn numbers_are_written_as_java_does() {
        // Each tier's own capacity.
        assert_eq!(capacity_of("mekanism:elite_universal_cable", 0), 1_024_000);
        assert_eq!(capacity_of("mekanism:ultimate_mechanical_pipe", 1), 128_000);
        assert_eq!(capacity_of("mekanism:basic_pressurized_tube", 2), 4_000);
        assert_eq!((buckets(0), buckets(1), buckets(2_000), buckets(1_500)), ("0.0".to_owned(), "0.001".to_owned(), "2.0".to_owned(), "1.5".to_owned()));
        assert_eq!(java_float(12_800_000.0), "1.28E7");
        assert_eq!(java_float(20_000_000.0), "2.0E7");
        assert_eq!(java_float(57.35), "57.35");
        assert_eq!(energy(1_500_000, true), Text::literal("1,500,000 FE"));
        assert_eq!(energy(1_500_000, false), Text::literal("1.5 MFE"));
        assert_eq!(matching(&["a", "b", "c"], |t| t != "b"), vec!["a", "c"]);
    }
}
