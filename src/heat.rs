//! Heat: thermodynamic conductors, the resistive heater and the fuelwood heater.
//!
//! Mekanism keeps heat in "heat capacitors": stored heat, a heat capacity (temperature is heat
//! over capacity), an inverse conduction and an inverse insulation coefficient. Each tick a
//! holder gives heat to every cooler neighbour that holds heat (calorimetry, slowed by both
//! sides' inverse conduction), then loses heat to the air on each of its six sides
//! (`ITileHeatHandler`, `HeatAPI`; values in `docs/SOURCE_FACTS.md`, Heat).
//!
//! Heat has no game capability, so this mod declares `mekanism:heat` ([`HEAT`]) as it declares
//! `mekanism:chemical`. Every heat holder of this mod keeps its heat in its block entity's `heat`
//! (a double) and answers the capability from it; neighbours change it through the host, inside
//! the caller's transaction. Conductors form networks that move their heat together once the
//! level's block entities have ticked ([`tick_networks`], `HeatNetwork.onUpdate`).

use crate::entity_data::EntityData;
use crate::machine::Stack;
use crate::transfer;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, CapabilityKey, Compound, Direction, Host, HostTransaction,
    LevelRef, LevelSide, ModContainer, Registrar, Screen, ScreenDrawEvent, ScreenEvent, ServerHost, Tag,
    Transaction,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// `HeatAPI.AMBIENT_TEMP`, kelvin.
pub const AMBIENT: f64 = 300.0;
/// `HeatAPI.AIR_INVERSE_COEFFICIENT`.
pub const AIR_INVERSE: f64 = 10_000.0;
/// Changes smaller than this are ignored (`HeatAPI.EPSILON`, Mojang's `Constants.EPSILON`;
/// `assumed` 1e-6, its value isn't in the sources read).
pub const EPSILON: f64 = 1e-6;

/// The air's temperature for a biome of base temperature `biome` (`HeatAPI.getAmbientTemp`):
/// plains (0.8) is 300 K, each unit of biome temperature 25 K.
pub fn ambient_for(biome: f32) -> f64 {
    AMBIENT + 25.0 * (f64::from(biome).clamp(-5.0, 5.0) - 0.8)
}

/// A holder's heat constants.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    pub capacity: f64,
    pub inverse_conduction: f64,
    pub inverse_insulation: f64,
}

/// Thermodynamic conductor tiers: inverse conduction, heat capacity, inverse insulation
/// (`ConductorTier`).
pub fn conductors() -> [(&'static str, Spec); 4] {
    std::array::from_fn(|i| (crate::config::TIERS[i], conductor(i)))
}

/// A conductor of `tier` as the settings have it now.
pub fn conductor(tier: usize) -> Spec {
    use crate::config::tiers;
    Spec {
        capacity: tiers::CONDUCTOR_HEAT_CAPACITY[tier].get(),
        inverse_conduction: tiers::CONDUCTOR_INVERSE_CONDUCTION[tier].get(),
        inverse_insulation: tiers::CONDUCTOR_INSULATION[tier].get(),
    }
}

/// Both heaters (`TileEntityResistiveHeater`, `TileEntityFuelwoodHeater`).
pub const HEATER: Spec = Spec { capacity: 100.0, inverse_conduction: 5.0, inverse_insulation: 10.0 };
/// Resistive heater: FE a tick (`BASE_USAGE`) and its buffer, usage × 4 (`AttributeEnergy`, no
/// process ticks). Heat per FE is `resistiveEfficiency`.
pub const RESISTIVE_USAGE: i64 = 100;
pub const RESISTIVE_BUFFER: i64 = RESISTIVE_USAGE * 4;

/// A heat holder's state: its stored heat and constants.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capacitor {
    pub heat: f64,
    pub spec: Spec,
}

impl Capacitor {
    /// At `temperature` kelvin.
    pub fn at(spec: Spec, temperature: f64) -> Self {
        Self { heat: spec.capacity * temperature, spec }
    }

    pub fn temperature(&self) -> f64 {
        self.heat / self.spec.capacity
    }

    /// Adds `amount` (negative takes), never below zero (`BasicHeatCapacitor.handleHeat`).
    pub fn handle(&mut self, amount: f64) {
        if amount.abs() > EPSILON {
            self.heat = (self.heat + amount).max(0.0);
        }
    }
}

/// What a neighbour shows of itself: temperature, heat capacity, inverse conduction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sink {
    pub temperature: f64,
    pub capacity: f64,
    pub inverse_conduction: f64,
}

/// Heat `from` gives `sink` this tick (`ITileHeatHandler.simulateAdjacent`, one side): none to a
/// neighbour as warm or warmer; otherwise the share that brings both to their common
/// temperature, divided by both inverse conductions.
pub fn to_neighbour(from: &Capacitor, sink: &Sink) -> f64 {
    let temperature = from.temperature();
    if temperature <= sink.temperature {
        return 0.0;
    }
    let capacity = from.spec.capacity;
    let settled = (temperature * capacity + sink.temperature * sink.capacity) / (capacity + sink.capacity);
    let inverse = sink.inverse_conduction + from.spec.inverse_conduction;
    (temperature - settled) / inverse * capacity
}

/// Heat one side loses to the air at `ambient` (`ITileHeatHandler.simulateEnvironment`):
/// negative when the air is warmer, which warms the holder.
pub fn to_air(from: &Capacitor, ambient: f64) -> f64 {
    let inverse = AIR_INVERSE + from.spec.inverse_insulation + from.spec.inverse_conduction;
    (from.temperature() - ambient) / inverse * from.spec.capacity
}

/// One tick of a holder's losses: heat to each neighbour that takes it (`sinks`, applied to the
/// neighbour by the caller with the returned amounts), then to the air on all six sides.
pub fn simulate(c: &mut Capacitor, sinks: &[Sink], ambient: f64) -> Vec<f64> {
    let mut given = Vec::with_capacity(sinks.len());
    for sink in sinks {
        let heat = to_neighbour(c, sink);
        c.handle(-heat);
        given.push(heat);
    }
    cool(c, &[ambient; 6]);
    given
}

/// Heat to or from the air on each side in turn, each side at its own temperature
/// (`ITileHeatHandler.simulateEnvironment`). Returns the kelvin lost, counting only the sides
/// that cooled the holder.
pub fn cool(c: &mut Capacitor, air: &[f64; 6]) -> f64 {
    let mut lost = 0.0;
    for ambient in air {
        let heat = to_air(c, *ambient);
        c.handle(-heat);
        lost += (heat / c.spec.capacity).max(0.0);
    }
    lost
}

/// A block's heat as other blocks reach it (Mekanism's `IHeatHandler`).
pub trait HeatHandler: Send + Sync {
    fn temperature(&self, host: &mut dyn ServerHost) -> f64;
    fn heat_capacity(&self, host: &mut dyn ServerHost) -> f64;
    fn inverse_conduction(&self, host: &mut dyn ServerHost) -> f64;
    /// Adds `amount` of heat (negative takes); false if it couldn't.
    fn handle_heat(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: f64) -> bool;
}

/// Mekanism's heat capability (`Capabilities.HEAT`).
pub const HEAT: CapabilityKey<dyn HeatHandler> = CapabilityKey::new("mekanism:heat");

pub(crate) fn double(nbt: &Compound, key: &str) -> Option<f64> {
    match nbt.get(&key.into()) {
        Some(Tag::Double(bits)) => Some(f64::from_bits(*bits)),
        Some(Tag::Float(bits)) => Some(f64::from(f32::from_bits(*bits))),
        Some(Tag::Int(v)) => Some(f64::from(*v)),
        _ => None,
    }
    .filter(|v| v.is_finite())
}

pub(crate) fn put_double(nbt: &mut Compound, key: &str, value: f64) {
    nbt.insert(key.into(), Tag::Double(value.to_bits()));
}

/// The air's temperature at `pos`, by its biome's temperature there, which falls with height
/// (`HeatAPI.getAmbientTemp`, `Biome.getTemperature(pos, seaLevel)`).
pub fn ambient_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> f64 {
    level.temperature_at(host, pos).map_or(AMBIENT, ambient_for)
}

/// Saved air temperatures beside a holder, in `Direction::ALL`'s order.
const SIDE_AMBIENT: [&str; 6] = ["ambient_down", "ambient_up", "ambient_north", "ambient_south", "ambient_west", "ambient_east"];

/// The air's temperature at a holder and beside each of its sides (`CachedAmbientTemperature`),
/// read once and kept in its saved compound. A holder of an older world has only `ambient`, by
/// its biome's base temperature: all are read again. Air in an unloaded chunk counts as the
/// holder's own until it can be read.
pub fn ambients(host: &dyn Host, level: LevelRef, pos: [i32; 3], nbt: &mut Compound) -> (f64, [f64; 6]) {
    if let Some(own) = double(nbt, "ambient") {
        let kept = SIDE_AMBIENT.map(|k| double(nbt, k));
        if kept.iter().all(Option::is_some) {
            return (own, kept.map(|v| v.unwrap_or(own)));
        }
    }
    let own = ambient_at(host, level, pos);
    put_double(nbt, "ambient", own);
    let mut air = [own; 6];
    for (i, side) in Direction::ALL.into_iter().enumerate() {
        if let Some(t) = level.temperature_at(host, transfer::offset(pos, side)) {
            air[i] = ambient_for(t);
            put_double(nbt, SIDE_AMBIENT[i], air[i]);
        }
    }
    (own, air)
}

/// A holder's capacitor from its saved compound: `heat`, or the air's temperature when new.
pub fn read(nbt: &Compound, spec: Spec) -> Capacitor {
    let ambient = double(nbt, "ambient").unwrap_or(AMBIENT);
    match double(nbt, "heat") {
        Some(heat) => Capacitor { heat: heat.max(0.0), spec },
        None => Capacitor::at(spec, ambient),
    }
}

pub fn write(nbt: &mut Compound, c: &Capacitor) {
    put_double(nbt, "heat", c.heat);
}

/// [`HEAT`] for a block entity of this mod: its saved `heat`.
struct SavedHeat {
    at: BlockSide,
    spec: Spec,
}

impl SavedHeat {
    fn capacitor(&self, host: &mut dyn ServerHost) -> Option<(mod_api::BlockEntityRef, Capacitor)> {
        let entity = host.block_entity(self.at.level, self.at.pos)?;
        let mut data = entity.data(&*host)?;
        if double(&data, "heat").is_none() && double(&data, "ambient").is_none() {
            // Not ticked yet: at the air's temperature (`BasicHeatCapacitor.getHeat`).
            put_double(&mut data, "ambient", ambient_at(&*host, self.at.level, self.at.pos));
        }
        Some((entity, read(&data, self.spec)))
    }
}

impl HeatHandler for SavedHeat {
    fn temperature(&self, host: &mut dyn ServerHost) -> f64 {
        self.capacitor(host).map_or(AMBIENT, |(_, c)| c.temperature())
    }
    fn heat_capacity(&self, _: &mut dyn ServerHost) -> f64 {
        self.spec.capacity
    }
    fn inverse_conduction(&self, _: &mut dyn ServerHost) -> f64 {
        self.spec.inverse_conduction.max(1.0)
    }
    fn handle_heat(&self, host: &mut dyn ServerHost, _: &Transaction, amount: f64) -> bool {
        let Some((entity, mut c)) = self.capacitor(host) else { return false };
        c.handle(amount);
        let mut data = Compound::new();
        write(&mut data, &c);
        entity.merge(host, data).is_ok()
    }
}

/// Which of a conductor's sides pass heat: those not set to `none`.
fn open_sides(nbt: &Compound) -> [bool; 6] {
    crate::transporters::connections(nbt).map(|t| t != crate::transporters::Connection::None)
}

/// Gives block entity type `be` Mekanism's heat capability over its saved `heat` (another
/// module's heat holder, e.g. the heat generator).
pub fn provide(r: &mut dyn Registrar, be: &mod_api::BlockEntityTypeKey, spec: Spec) {
    r.block_entity_capability_offer(&HEAT, be, crate::transfer::always(move |at| Box::new(SavedHeat { at, spec }) as Box<dyn HeatHandler>));
}

/// One tick of a heat holder at `pos` (`ITileHeatHandler.simulate`): heat to the cooler
/// neighbours on its `open` sides, one after another, each read after the last was given its
/// heat (a multiblock touched twice), then to the `air`. Returns the kelvin passed on to the
/// neighbours `counts` accepts (`countsAsAdjacent`) and lost to the air (`HeatTransfer`).
fn exchange(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], c: &mut Capacitor, open: [bool; 6], air: &[f64; 6], counts: impl Fn([i32; 3]) -> bool) -> (f64, f64) {
    let mut transfer = 0.0;
    for (i, side) in Direction::ALL.into_iter().enumerate() {
        if !open[i] {
            continue;
        }
        let at = transfer::offset(pos, side);
        let Some(cap) = level.capability(host, &HEAT, at, Some(side.opposite())) else { continue };
        let sink = Sink { temperature: cap.temperature(host), capacity: cap.heat_capacity(host), inverse_conduction: cap.inverse_conduction(host) };
        let heat = to_neighbour(c, &sink);
        c.handle(-heat);
        if heat > EPSILON {
            let _: Result<bool, ()> = host.transaction(|h, tx| Ok(cap.handle_heat(h, tx, heat)));
        }
        if counts(at) {
            transfer += heat / c.spec.capacity;
        }
    }
    (transfer, cool(c, air))
}

/// A conductor waiting for its network's update: where, its constants, its open sides.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Member {
    pos: [i32; 3],
    spec: Spec,
    open: [bool; 6],
}

/// The networks `members` form: conductors side by side, both open to each other. Members come
/// sorted by position, and networks by their first member, whatever order they ticked in.
/// Adapted: Mekanism walks a network's identity-hashed set, so its order changes from one
/// session to the next; this is one of the orders it can take, always the same one.
fn networks(mut members: Vec<Member>) -> Vec<Vec<Member>> {
    members.sort_by_key(|m| m.pos);
    members.dedup_by_key(|m| m.pos);
    let index: HashMap<[i32; 3], usize> = members.iter().enumerate().map(|(i, m)| (m.pos, i)).collect();
    let mut seen = vec![false; members.len()];
    let mut out = Vec::new();
    for first in 0..members.len() {
        if std::mem::replace(&mut seen[first], true) {
            continue;
        }
        let mut net = vec![first];
        let mut next = 0;
        while next < net.len() {
            let m = members[net[next]];
            next += 1;
            for (i, side) in Direction::ALL.into_iter().enumerate() {
                let Some(&other) = index.get(&transfer::offset(m.pos, side)) else { continue };
                let joined = m.open[i] && members[other].open[crate::transporters::side_index(side.opposite())];
                if joined && !std::mem::replace(&mut seen[other], true) {
                    net.push(other);
                }
            }
        }
        net.sort_unstable();
        out.push(net.into_iter().map(|i| members[i]).collect());
    }
    out
}

/// What a heat network did in its last update (`HeatNetwork`): its conductors' mean temperature,
/// and the kelvin they passed on and lost to the air.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NetworkStats {
    pub mean: f64,
    pub transferred: f64,
    pub lost: f64,
}

impl NetworkStats {
    /// Percent of the heat moved that wasn't lost, to two decimals (`HeatNetwork.getFlowInfo`);
    /// None when none moved.
    pub fn efficiency(&self) -> Option<f64> {
        let moved = self.transferred + self.lost;
        (moved != 0.0).then(|| (self.transferred / moved * 10_000.0).round() / 100.0)
    }
}

/// The conductors that ticked since their level's last network update.
static TICKED: Mutex<Option<HashMap<String, Vec<Member>>>> = Mutex::new(None);
/// Conductors' networks' last update, by conductor.
type StatsByPos = HashMap<[i32; 3], NetworkStats>;
/// [`StatsByPos`] of each dimension.
static STATS: Mutex<Option<HashMap<String, StatsByPos>>> = Mutex::new(None);

/// The last update of the heat network the conductor at `pos` is in.
pub fn network_stats(dimension: &str, pos: [i32; 3]) -> Option<NetworkStats> {
    STATS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(dimension)?.get(&pos).copied()
}

/// Updates `level`'s heat networks once its block entities have ticked (`HeatNetwork.onUpdate`):
/// every conductor in turn passes heat on and loses some to the air, on the heat the ones before
/// it left; the temperatures are read once all have. So the result doesn't depend on the order
/// conductors tick in.
pub fn tick_networks(host: &mut dyn ServerHost, level: LevelRef) {
    let dimension = host.dimension().to_owned();
    if host.level(&dimension) != Some(level) {
        return;
    }
    let ticked = TICKED.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|t| t.remove(&dimension)).unwrap_or_default();
    let mut all = HashMap::new();
    for net in networks(ticked) {
        let within: HashSet<[i32; 3]> = net.iter().map(|m| m.pos).collect();
        let mut stats = NetworkStats::default();
        for m in &net {
            // Broken since it ticked: nothing to update.
            if !level.block(&*host, m.pos).is_some_and(is_conductor) {
                continue;
            }
            let Some(entity) = host.block_entity(level, m.pos) else { continue };
            let Some(mut data) = entity.data(&*host) else { continue };
            let (_, air) = ambients(&*host, level, m.pos, &mut data);
            let before = read(&data, m.spec);
            let mut c = before;
            // `countsAsAdjacent`: as the Java has it, only heat to the network's own conductors.
            let (transferred, lost) = exchange(host, level, m.pos, &mut c, m.open, &air, |p| within.contains(&p));
            stats.transferred += transferred;
            stats.lost += lost;
            if c != before {
                let mut heat = Compound::new();
                write(&mut heat, &c);
                let _ = entity.merge(host, heat);
            }
        }
        let mut sum = 0.0;
        for m in &net {
            let at = BlockSide { level, pos: m.pos, side: None };
            sum += SavedHeat { at, spec: m.spec }.temperature(host);
        }
        stats.mean = sum / net.len() as f64;
        all.extend(net.iter().map(|m| (m.pos, stats)));
    }
    let mut kept = STATS.lock().unwrap_or_else(|e| e.into_inner());
    kept.get_or_insert_default().insert(dimension, all);
}

/// Kelvin a tick as menu data: ten-thousandths, two slots.
fn rate_data(v: f64) -> [i32; 2] {
    crate::machine::split_data((v * 10_000.0).round().clamp(0.0, i64::MAX as f64) as i64)
}

fn rate_of(d: &[i32]) -> f64 {
    crate::machine::join_data(d[0], d[1]) as f64 / 10_000.0
}

/// `GuiHeatTab` of a heater: temperature, passed on and lost a tick.
fn heater_tab_tooltip(host: &dyn mod_api::ClientHost, at: [f32; 2], temperature: f64, transfer: f64, loss: f64) -> Vec<String> {
    if !crate::mb_screen::inside(at, crate::gui::HEAT_TAB) {
        return Vec::new();
    }
    let k = crate::units::change;
    vec![
        crate::mb_screen::tr(host, "temperature.mekanism.long", &[&crate::units::temperature(temperature)]),
        crate::mb_screen::tr(host, "gui.mekanism.transferred_rate", &[&k(transfer)]),
        crate::mb_screen::tr(host, "gui.mekanism.dissipated", &[&k(loss)]),
        crate::units::line(host),
    ]
}

#[derive(Clone, Copy)]
enum Kind {
    /// A thermodynamic conductor of this tier.
    Conductor(usize),
    Resistive,
    Fuelwood,
}

impl Kind {
    fn spec(self) -> Spec {
        match self {
            Kind::Conductor(tier) => conductor(tier),
            Kind::Resistive | Kind::Fuelwood => HEATER,
        }
    }
}

/// The temperature a conductor's clients last heard of.
const SHOWN_TEMP: &str = "shown_temp";

/// Fuelwood heater menu data: burn time left, burn time of the item, temperature in K, then the
/// kelvin passed on and lost a tick (ten-thousandths, two slots each).
pub(crate) const DATA: usize = 7;

/// The resistive heater's menu and text field id.
pub const RESISTIVE_ID: &str = "mekanism:resistive_heater";
/// Resistive heater menu data: energy (2), usage (2), temperature in K, energy used this tick
/// (2), its position (6, for the usage field), the redstone control, then the kelvin passed on
/// and lost a tick (ten-thousandths, two slots each).
pub(crate) const RESISTIVE_DATA: usize = 18;
const R_TRANSFER: usize = 14;
const R_POS: usize = 7;
const R_REDSTONE: usize = 13;
/// `GuiResistiveHeater`: the energy slot, the power bar, the inner screen and the usage field.
const R_SLOT: [f32; 2] = [15.0, 35.0];
const R_POWER: [f32; 4] = [164.0, 15.0, 6.0, 54.0];
const R_FIELD: [f32; 4] = [50.0, 51.0, 76.0, 12.0];
/// `setMaxLength(7)`: the most the field takes.
const MAX_USAGE: i64 = 9_999_999;

/// A resistive heater's energy per tick (`getEnergyPerTick`), saved as `usage`.
pub fn usage(nbt: &Compound) -> i64 {
    match nbt.get(&"usage".into()) {
        Some(Tag::Int(v)) => i64::from(*v).clamp(0, MAX_USAGE),
        Some(Tag::Long(v)) => (*v).clamp(0, MAX_USAGE),
        _ => RESISTIVE_USAGE,
    }
}

/// `updateEnergyUsage`: the buffer holds four ticks' worth.
pub fn buffer_of(usage: i64) -> i64 {
    usage * 4
}

/// A typed energy usage for the resistive heater at `pos` (`setEnergyUsageFromPacket`).
pub fn set_usage(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    let Some(level) = crate::text_input::near(host, player, pos, RESISTIVE_ID) else { return };
    let Ok(v) = text.trim().parse::<i64>() else { return };
    let Some(be) = host.block_entity(level, pos) else { return };
    let mut patch = Compound::new();
    patch.insert("usage".into(), Tag::Int(v.clamp(0, MAX_USAGE) as i32));
    let _ = be.merge(host, patch);
}

/// The resistive heater's energy as cables reach it: only on its left and right
/// (`RelativeSide.LEFT`, `RIGHT`), up to four ticks of its usage.
struct HeaterPower {
    at: BlockSide,
}

impl HeaterPower {
    fn open(&self, host: &mut dyn ServerHost) -> Option<(mod_api::BlockEntityRef, i64, i64)> {
        let be = host.block_entity(self.at.level, self.at.pos)?;
        let data = be.data(&*host)?;
        Some((be, int(&data, "energy"), buffer_of(usage(&data))))
    }

    fn reachable(&self, host: &dyn Host) -> bool {
        let Some(side) = self.at.side else { return true };
        let Some(facing) = self.at.level.block_property(host, self.at.pos, "facing").and_then(|f| transfer::direction(&f)) else { return true };
        matches!(crate::sides::relative(facing, side), crate::sides::Relative::Left | crate::sides::Relative::Right)
    }
}

impl mod_api::EnergyHandler for HeaterPower {
    fn amount(&self, host: &mut dyn ServerHost) -> u32 {
        self.open(host).map_or(0, |(_, e, _)| e.clamp(0, i64::from(u32::MAX)) as u32)
    }
    fn capacity(&self, host: &mut dyn ServerHost) -> u32 {
        self.open(host).map_or(0, |(_, _, c)| c.clamp(0, i64::from(u32::MAX)) as u32)
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, amount: u32) -> u32 {
        if !self.reachable(&*host) {
            return 0;
        }
        let Some((be, energy, cap)) = self.open(host) else { return 0 };
        let went = i64::from(amount).min(cap - energy).max(0);
        if went == 0 {
            return 0;
        }
        let mut patch = Compound::new();
        patch.insert("energy".into(), Tag::Int((energy + went).min(i64::from(i32::MAX)) as i32));
        if be.merge(host, patch).is_ok() { went as u32 } else { 0 }
    }
    fn extract(&self, _: &mut dyn ServerHost, _: &Transaction, _: u32) -> u32 {
        0
    }
}

struct Holder(Kind);

#[mod_api::horizon_part]
impl mod_api::BlockPart for Holder {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Holder {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        if matches!(self.0, Kind::Resistive) {
            nbt.insert("energy".into(), Tag::Int(0));
        }
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        matches!(self.0, Kind::Conductor(_)).then(|| {
            let mut tag = crate::transmitter_model::update_tag(&event.entity.nbt);
            if let Some(t) = event.entity.nbt.get(&SHOWN_TEMP.into()) {
                tag.insert("temp".into(), t.clone());
            }
            tag
        })
    }

    /// A conductor: its arms and its heat (`RenderThermodynamicConductor`).
    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        if matches!(self.0, Kind::Conductor(_)) {
            crate::transmitter_model::submit_kept(host, event);
            let _ = crate::transmitter_model::submit_heat(host, event);
        }
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        let (_, air) = ambients(&*host, level, pos, &mut fields.nbt);
        let mut c = read(&fields.nbt, self.0.spec());
        let mut active = None;
        match self.0 {
            // Its network moves its heat once every block entity has ticked.
            Kind::Conductor(tier) => {
                let member = Member { pos, spec: conductor(tier), open: open_sides(&fields.nbt) };
                let mut ticked = TICKED.lock().unwrap_or_else(|e| e.into_inner());
                ticked.get_or_insert_default().entry(host.dimension().to_owned()).or_default().push(member);
            }
            Kind::Resistive => {
                // `onUpdateServer`: the energy slot charges it, then it turns its usage (or what
                // it has) into heat. A lowered usage shrinks the buffer, voiding the rest
                // (`setMaxEnergy` clamps).
                let usage = usage(&fields.nbt);
                let cap = buffer_of(usage);
                let mut energy = int(&fields.nbt, "energy").clamp(0, cap);
                fields.items.resize(fields.items.len().max(R_UPGRADES[1] + 1), None);
                crate::upgrade_install::tick(&*host, RESISTIVE_ID, &mut fields.items, R_UPGRADES, &mut fields.nbt);
                crate::upgrade_install::send(host, pos, &mut fields.nbt);
                crate::machines::charge_from_slot(&*host, &mut fields.items, 0, &mut energy, cap);
                // `if (canFunction())`: held by redstone, it uses nothing.
                let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
                let used = if can_function { energy.min(usage) } else { 0 };
                if used > 0 {
                    c.handle(used as f64 * crate::config::general::RESISTIVE_HEATER_EFFICIENCY.get());
                }
                energy -= used;
                fields.nbt.insert("energy".into(), Tag::Int(energy as i32));
                active = Some(used > 0);
                if crate::mb_screen::viewed(host.dimension(), pos) {
                    fields.data.resize(fields.data.len().max(RESISTIVE_DATA), 0);
                    let [e0, e1] = crate::machine::split_data(energy);
                    let [u0, u1] = crate::machine::split_data(usage);
                    let [d0, d1] = crate::machine::split_data(used);
                    let mut d = vec![e0, e1, u0, u1, 0, d0, d1];
                    for v in pos {
                        d.push(v >> 16);
                        d.push(v & 0xFFFF);
                    }
                    d.push(crate::redstone::data(&fields.nbt));
                    fields.data[..R_TRANSFER].copy_from_slice(&d);
                }
            }
            Kind::Fuelwood => {
                if fields.items.is_empty() {
                    fields.items.resize(1, None);
                }
                if fields.data.len() < DATA {
                    fields.data.resize(DATA, 0);
                }
                let mut burn = int(&fields.nbt, "burn_time");
                let mut max = int(&fields.nbt, "max_burn_time");
                if burn == 0 {
                    max = 0;
                    if let Some(stack) = fields.items[0].clone()
                        && let Some(time) = host.item_burn_time(stack.item()).map(|t| t / 2).filter(|t| *t > 0)
                    {
                        // The fuel is used up; a lava bucket leaves its bucket.
                        let left = stack.count().saturating_sub(1);
                        fields.items[0] = if left > 0 {
                            Some(stack.with_count(left))
                        } else {
                            BUCKETS.get().filter(|(_, lava)| *lava == stack.item()).map(|(bucket, _)| mod_api::ItemStack::of(*bucket))
                        };
                        burn = i64::from(time);
                        max = burn;
                    }
                }
                active = Some(burn > 0);
                if burn > 0 {
                    let ticks = burn.min(crate::config::general::FUELWOOD_TICK_MULTIPLIER.get());
                    burn -= ticks;
                    c.handle(crate::config::general::HEAT_PER_FUEL_TICK.get() * ticks as f64);
                }
                fields.nbt.insert("burn_time".into(), Tag::Int(burn as i32));
                fields.nbt.insert("max_burn_time".into(), Tag::Int(max as i32));
            }
        }
        let (transfer, loss) = match self.0 {
            Kind::Conductor(_) => (0.0, 0.0),
            Kind::Resistive | Kind::Fuelwood => exchange(host, level, pos, &mut c, [true; 6], &air, |_| true),
        };
        write(&mut fields.nbt, &c);
        if matches!(self.0, Kind::Resistive) && fields.data.len() >= RESISTIVE_DATA {
            fields.data[4] = c.temperature().clamp(0.0, f64::from(i32::MAX)) as i32;
            fields.data[R_TRANSFER..R_TRANSFER + 2].copy_from_slice(&rate_data(transfer));
            fields.data[R_TRANSFER + 2..R_TRANSFER + 4].copy_from_slice(&rate_data(loss));
        }
        if matches!(self.0, Kind::Fuelwood) {
            fields.data[0] = int(&fields.nbt, "burn_time").clamp(0, 0xFFFF) as i32;
            fields.data[1] = int(&fields.nbt, "max_burn_time").clamp(0, 0xFFFF) as i32;
            fields.data[2] = c.temperature().clamp(0.0, 65_535.0) as i32;
            fields.data[3..5].copy_from_slice(&rate_data(transfer));
            fields.data[5..7].copy_from_slice(&rate_data(loss));
        }
        if let Some(active) = active {
            crate::active::show(host, level, pos, active);
        }
        if matches!(self.0, Kind::Conductor(_)) {
            // `ThermodynamicConductor.onContentsChanged`: clients hear of a temperature that
            // moved by more than a twentieth.
            let t = c.temperature();
            let shown = match fields.nbt.get(&SHOWN_TEMP.into()) {
                Some(Tag::Double(b)) => Some(f64::from_bits(*b)),
                _ => None,
            };
            if shown.is_none_or(|s| (t - s).abs() > t / 20.0) {
                fields.nbt.insert(SHOWN_TEMP.into(), Tag::Double(t.to_bits()));
                host.block_entity_sync(pos);
            }
        }
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        let slot = match self.0 {
            Kind::Fuelwood => [15.0, 29.0],
            Kind::Resistive => R_SLOT,
            Kind::Conductor(_) => return None,
        };
        let mut slots = vec![Some(slot)];
        if matches!(self.0, Kind::Resistive) {
            // The upgrades live in the upgrade window: their real slots sit off the screen.
            slots.extend([Some([-10_000.0, -10_000.0]); 2]);
        }
        Some(Screen { width: 176.0, height: 166.0, slots: crate::machine::screen_slots(slots), inventory_y: 84.0, inventory_x: 8.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        if !matches!(self.0, Kind::Resistive) {
            return;
        }
        let mut fields = (*event.entity).clone();
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, R_UPGRADES, event.context) || crate::redstone::press(&mut fields.nbt, event.context.id) {
            *event.entity = fields;
        }
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if matches!(self.0, Kind::Resistive) {
            crate::text_input::set_focus(RESISTIVE_ID, crate::mb_screen::inside(event.at, R_FIELD));
            return crate::machine_screen::click(&resistive_spec(), event.at, event.right);
        }
        None
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if matches!(self.0, Kind::Resistive) && event.data.len() >= RESISTIVE_DATA {
            let d = event.data;
            event.lines.extend(crate::machine_screen::tooltip(host, &resistive_spec(), 0, 0, 0, event.at, crate::redstone::shown(d[R_REDSTONE])));
            if crate::machine_screen::window_covers(&resistive_spec(), event.at) || !event.lines.is_empty() {
                return;
            }
            event.lines.extend(heater_tab_tooltip(host, event.at, f64::from(d[4]), rate_of(&d[R_TRANSFER..]), rate_of(&d[R_TRANSFER + 2..])));
            event.lines.extend(crate::gui::warning_tooltip(host, event.at, 176.0, &resistive_warnings(d)));
            if crate::mb_screen::inside(event.at, crate::machine_screen::ENERGY_TAB) {
                // `GuiEnergyTab`: used last tick, and what the buffer still needs.
                let energy = crate::machine::join_data(d[0], d[1]).max(0);
                let cap = buffer_of(crate::machine::join_data(d[2], d[3])).max(0);
                let used = crate::machine::join_data(d[5], d[6]).max(0);
                event.lines.push(crate::mb_screen::tr(host, "gui.mekanism.using", &[&crate::mb_screen::joules(used as u64)]));
                event.lines.push(crate::mb_screen::tr(host, "gui.mekanism.needed", &[&crate::mb_screen::joules((cap - energy).max(0) as u64)]));
            }
        }
        if matches!(self.0, Kind::Fuelwood) && event.data.len() >= DATA {
            let d = event.data;
            event.lines.extend(heater_tab_tooltip(host, event.at, f64::from(d[2]), rate_of(&d[3..]), rate_of(&d[5..])));
        }
        if matches!(self.0, Kind::Resistive) && event.data.len() >= RESISTIVE_DATA && crate::mb_screen::inside(event.at, R_POWER) {
            let d = event.data;
            let energy = crate::machine::join_data(d[0], d[1]).max(0) as u64;
            let cap = buffer_of(crate::machine::join_data(d[2], d[3])).max(0) as u64;
            event.lines.push(format!("{} / {}", crate::mb_screen::joules(energy), crate::mb_screen::joules(cap)));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        if matches!(self.0, Kind::Resistive) {
            draw_resistive(host, event);
            return;
        }
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &[Some([15.0, 29.0])], |_| crate::gui::SlotKind::Normal, [8.0, 84.0]);
        let draw = &mut *event.draw;
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        // `GuiFuelwoodHeater`: the title, the inner screen (temperature, fuel), the flame and
        // the heat tab.
        let title = tr("block.mekanism.fuelwood_heater", &[]);
        let w = draw.text_width(&title);
        draw.text(&title, [ox + (176.0 - w) / 2.0, oy + 6.0], crate::gui::TEXT, false);
        draw.text(&tr("container.inventory", &[]), [ox + 8.0, oy + 72.0], crate::gui::TEXT, false);
        let lines = [tr("temperature.mekanism.long", &[&crate::units::temperature(f64::from(d[2]))]), tr("gui.mekanism.fuel", &[&d[0].to_string()])];
        crate::mb_screen::inner_screen(draw, [ox + 48.0, oy + 23.0, 80.0, 28.0], &lines, 0.8);
        // `ProgressType.FLAME` at 144, 31: the burn time left, from the bottom.
        let r = [ox + 144.0, oy + 31.0, 13.0, 13.0];
        if draw.sprite("mekanism:progress/flame/empty", [0.0, 0.0, 13.0, 13.0], r, None) {
            let f = if d[1] > 0 && d[0] > 0 { (13.0 * d[0] as f32 / d[1] as f32).ceil().min(13.0) } else { 0.0 };
            if f > 0.0 {
                draw.sprite("mekanism:progress/flame/full", [0.0, 13.0 - f, 13.0, f], [r[0], r[1] + 13.0 - f, 13.0, f], None);
            }
        }
        crate::gui::heat_tab(draw, [ox, oy]);
    }
}

/// `GuiResistiveHeater`: energy slot, inner screen (temperature, usage), usage field, power bar.
fn draw_resistive(host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
    let [ox, oy] = event.origin;
    crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &[Some(R_SLOT)], |_| crate::gui::SlotKind::Power, [8.0, 84.0]);
    let d = event.data;
    if d.len() < RESISTIVE_DATA {
        return;
    }
    let pos: [i32; 3] = std::array::from_fn(|i| (d[R_POS + 2 * i] << 16) | (d[R_POS + 2 * i + 1] & 0xFFFF));
    crate::text_input::attach(RESISTIVE_ID, pos, 7, |c| c.is_ascii_digit());
    let draw = &mut *event.draw;
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let energy = crate::machine::join_data(d[0], d[1]);
    let usage = crate::machine::join_data(d[2], d[3]);
    let lines = [
        tr("temperature.mekanism.long", &[&crate::units::temperature(f64::from(d[4]))]),
        tr("gui.mekanism.usage", &[&crate::mb_screen::joules(usage.max(0) as u64)]),
    ];
    crate::mb_screen::inner_screen(draw, [ox + 48.0, oy + 23.0, 80.0, 26.0], &lines, 0.7);
    crate::security::field(draw, [ox + R_FIELD[0], oy + R_FIELD[1], R_FIELD[2], R_FIELD[3]], RESISTIVE_ID);
    let cap = buffer_of(usage).max(1);
    crate::gui::power_bar(draw, [ox + R_POWER[0], oy + R_POWER[1], R_POWER[2], R_POWER[3]], (energy as f64 / cap as f64) as f32);
    // The title, inventory label, upgrade window (muffling), redstone and security tabs.
    crate::machine_screen::draw(host, resistive_spec(), draw, event.origin, crate::redstone::shown(d[R_REDSTONE]));
    // `GuiEnergyTab`, `GuiHeatTab` and `GuiWarningTab` (right, by the heat tab).
    crate::gui::energy_tab(draw, [ox + crate::machine_screen::ENERGY_TAB[0], oy + crate::machine_screen::ENERGY_TAB[1], 26.0, 26.0]);
    crate::gui::heat_tab(draw, event.origin);
    crate::gui::warning_tab(draw, event.origin, 176.0, &resistive_warnings(d));
}

/// The resistive heater's upgrade input and output (`AttributeUpgradeSupport.MUFFLING_ONLY`).
const R_UPGRADES: [usize; 2] = [1, 2];

fn resistive_spec() -> crate::machine_screen::Spec {
    // `GuiResistiveHeater`: the inventory label 2 lower than vanilla's.
    crate::machine_screen::Spec { inventory_label: [8.0, 74.0], ..crate::machine_screen::Spec::with("resistive_heater", 0, R_UPGRADES, false) }
}

/// Only a muffling upgrade goes in the resistive heater's upgrade slot.
struct HeaterUpgradeSlot;

#[mod_api::horizon_part]
impl mod_api::MenuPart for HeaterUpgradeSlot {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, RESISTIVE_ID, R_UPGRADES, event);
    }
}

/// `GuiResistiveHeater`'s power bar warnings: empty while it should use energy, or holding less
/// than a tick's usage.
fn resistive_warnings(d: &[i32]) -> Vec<&'static str> {
    let energy = crate::machine::join_data(d[0], d[1]);
    let usage = crate::machine::join_data(d[2], d[3]);
    let mut out = Vec::new();
    if energy <= 0 && usage > 0 {
        out.push("no_energy");
    }
    if usage > energy {
        out.push("no_energy.reduced_rate");
    }
    out
}

fn int(nbt: &Compound, key: &str) -> i64 {
    match nbt.get(&key.into()) {
        Some(Tag::Int(v)) => i64::from(*v),
        Some(Tag::Long(v)) => *v,
        _ => 0,
    }
}

static CONDUCTOR_BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();
/// The empty bucket and the lava bucket, which leaves it when burnt.
static BUCKETS: OnceLock<(mod_api::ItemKey, mod_api::ItemKey)> = OnceLock::new();

/// Whether `block` is a thermodynamic conductor.
pub fn is_conductor(block: BlockKey) -> bool {
    CONDUCTOR_BLOCKS.get().is_some_and(|l| l.contains(&block))
}

pub fn register(r: &mut dyn Registrar) {
    let _ = BUCKETS.set((r.item_key("minecraft:bucket"), r.item_key("minecraft:lava_bucket")));
    let mut holders: Vec<(String, Kind)> = conductors().iter().enumerate().map(|(i, (t, _))| (format!("mekanism:{t}_thermodynamic_conductor"), Kind::Conductor(i))).collect();
    let _ = CONDUCTOR_BLOCKS.set(holders.iter().map(|(id, _)| r.block_key(id)).collect());
    holders.push(("mekanism:resistive_heater".into(), Kind::Resistive));
    holders.push(("mekanism:fuelwood_heater".into(), Kind::Fuelwood));
    for (id, kind) in holders {
        let block = r.block_key(&id);
        match kind {
            Kind::Resistive => {
                // The energy slot (`EnergyInventorySlot.fillOrConvert` at 15, 35), then the
                // upgrade (out of automation's reach).
                r.block_container(
                    &block,
                    ModContainer { slots: 3, faces: std::array::from_fn(|_| vec![0]), inputs: vec![0], outputs: vec![], menu: Some(id.clone()), ..Default::default() },
                );
                r.menu_part(&id, HeaterUpgradeSlot);
                crate::use_prediction::open_menu(r, block);
            }
            Kind::Fuelwood => {
                r.block_container(
                    &block,
                    ModContainer { slots: 1, faces: std::array::from_fn(|_| vec![0]), inputs: vec![0], outputs: vec![], menu: Some(id.clone()), ..Default::default() },
                );
                crate::use_prediction::open_menu(r, block);
            }
            Kind::Conductor(_) => {}
        }
        let name = id.split(':').nth(1).unwrap_or(&id).to_owned();
        let be = r.block_entity_type(&crate::mek_id(&name)).blocks(&[id.as_str()]).build();
        crate::machine_sound::attach(r, &be, &id);
        if matches!(kind, Kind::Conductor(_)) {
            // `TileEntityThermodynamicConductor`: no handler on a side set to `none`.
            r.block_entity_capability_offer(&HEAT, &be, move |level, pos, side, offer| {
                if let (Some(side), Some(data)) = (side, level.block_entity_data_at(pos))
                    && !open_sides(&data)[crate::transporters::side_index(side)]
                {
                    return;
                }
                offer.offer(move |_, at| Box::new(SavedHeat { at, spec: kind.spec() }) as Box<dyn HeatHandler>);
            });
        } else {
            provide(r, &be, kind.spec());
        }
        if matches!(kind, Kind::Resistive) {
            r.block_entity_capability_offer(&mod_api::ENERGY, &be, crate::transfer::always(|at| Box::new(HeaterPower { at }) as Box<dyn mod_api::EnergyHandler>));
        }
        r.block_entity_part(&be, Holder(kind)).expect("mekanism heat type");
        if !matches!(kind, Kind::Conductor(_)) {
            crate::security_tab::secured(&be);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASIC: Spec = Spec { capacity: 1.0, inverse_conduction: 5.0, inverse_insulation: 10.0 };

    #[test]
    fn plains_air_is_300_kelvin_and_deserts_are_warmer() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-4;
        assert!(near(ambient_for(0.8), 300.0));
        assert!(near(ambient_for(2.0), 330.0));
        assert!(near(ambient_for(99.0), 300.0 + 25.0 * 4.2));
    }

    #[test]
    fn resistive_heater_usage_sets_its_buffer() {
        let mut nbt = Compound::new();
        assert_eq!((usage(&nbt), buffer_of(usage(&nbt))), (100, 400));
        nbt.insert("usage".into(), Tag::Int(25_000));
        assert_eq!(buffer_of(usage(&nbt)), 100_000);
        nbt.insert("usage".into(), Tag::Int(i32::MAX));
        assert_eq!(usage(&nbt), 9_999_999);
        // Energy reaches it only on its left and right.
        use crate::sides::{relative, Relative};
        assert!(matches!(relative(Direction::North, Direction::West), Relative::Left | Relative::Right));
        assert!(matches!(relative(Direction::North, Direction::East), Relative::Left | Relative::Right));
        assert!(!matches!(relative(Direction::West, Direction::West), Relative::Left | Relative::Right));
    }

    #[test]
    fn heat_flows_only_to_cooler_neighbours() {
        let hot = Capacitor::at(BASIC, 1_000.0);
        let cold = Sink { temperature: 300.0, capacity: 1.0, inverse_conduction: 5.0 };
        // Equal capacities settle at 650 K; both conductions of 5 slow it to a tenth: 35.
        assert!((to_neighbour(&hot, &cold) - 35.0).abs() < 1e-9);
        let warmer = Sink { temperature: 1_200.0, ..cold };
        assert_eq!(to_neighbour(&hot, &warmer), 0.0);
    }

    #[test]
    fn insulation_keeps_heat_in() {
        let mut basic = Capacitor::at(BASIC, 1_000.0);
        assert_eq!(conductors()[0].1, BASIC);
        let mut ultimate = Capacitor::at(conductors()[3].1, 1_000.0);
        simulate(&mut basic, &[], AMBIENT);
        simulate(&mut ultimate, &[], AMBIENT);
        // Basic: 6 × 700 / 10,015 lost; ultimate: 6 × 700 / 110,005.
        assert!((1_000.0 - basic.temperature() - 0.4193).abs() < 1e-3);
        assert!(1_000.0 - ultimate.temperature() < 0.04);
        // Cold holders warm up from the air.
        let mut cold = Capacitor::at(BASIC, 200.0);
        simulate(&mut cold, &[], AMBIENT);
        assert!(cold.temperature() > 200.0);
    }

    #[test]
    fn air_cools_with_height_and_each_side_has_its_own() {
        // Plains 80 blocks above where cooling starts: 0.8 - 80 × 0.05 / 40 = 0.7, so 297.5 K.
        assert!((ambient_for(0.7) - 297.5).abs() < 1e-4);
        // `simulateEnvironment`, side by side: t -= (t - air) / 10,015.
        let mut c = Capacitor::at(BASIC, 1_000.0);
        let lost = cool(&mut c, &[297.5, 297.5, 302.0, 302.0, 302.0, 302.0]);
        assert!((c.temperature() - 999.581_033_383_514_4).abs() < 1e-9);
        assert!((lost - 0.418_966_616_485_6).abs() < 1e-9);
        // Air that warms the holder isn't a loss.
        assert_eq!(cool(&mut Capacitor::at(BASIC, 200.0), &[300.0; 6]), 0.0);
    }

    fn member(x: i32) -> Member {
        Member { pos: [x, 0, 0], spec: BASIC, open: [true; 6] }
    }

    /// `HeatNetwork.onUpdate` over a line along x, in the order `networks` gives.
    fn update(ticked: Vec<Member>, line: &mut [Capacitor]) {
        for m in networks(ticked).into_iter().flatten() {
            let x = m.pos[0] as usize;
            let mut c = line[x];
            for side in [Direction::West, Direction::East] {
                let Some(near) = usize::try_from(transfer::offset(m.pos, side)[0]).ok().and_then(|n| line.get_mut(n)) else { continue };
                let heat = to_neighbour(&c, &Sink { temperature: near.temperature(), capacity: 1.0, inverse_conduction: 5.0 });
                c.handle(-heat);
                near.handle(heat);
            }
            cool(&mut c, &[AMBIENT; 6]);
            line[x] = c;
        }
    }

    #[test]
    fn a_networks_result_does_not_depend_on_tick_order() {
        let start = [Capacitor::at(BASIC, 1_000.0), Capacitor::at(BASIC, 300.0)];
        let mut line = start;
        update(vec![member(0), member(1)], &mut line);
        // The first gives 35 K, then keeps 300 + 665 × (1 - 1/10,015)^6; the second loses from
        // the 335 K it was brought to: 300 + 35 × (1 - 1/10,015)^6.
        assert!((line[0].temperature() - 964.601_697_041_777_4).abs() < 1e-9);
        assert!((line[1].temperature() - 334.979_036_686_409_36).abs() < 1e-9);
        let mut other = start;
        update(vec![member(1), member(0)], &mut other);
        assert_eq!(line, other);
    }

    #[test]
    fn a_closed_side_splits_a_network() {
        assert_eq!(networks(vec![member(2), member(0), member(1), member(1)]), vec![vec![member(0), member(1), member(2)]]);
        // Closing only the east side of the first is enough; a gap splits too.
        let mut closed = member(0);
        closed.open[crate::transporters::side_index(Direction::East)] = false;
        assert_eq!(networks(vec![member(3), member(1), closed]), vec![vec![closed], vec![member(1)], vec![member(3)]]);
    }

    #[test]
    fn network_efficiency_is_what_was_not_lost() {
        assert_eq!(NetworkStats { mean: 300.0, transferred: 35.0, lost: 5.0 }.efficiency(), Some(87.5));
        assert_eq!(NetworkStats::default().efficiency(), None);
    }

    #[test]
    fn a_line_of_conductors_carries_a_heaters_heat() {
        // A heater at 1,000 K feeding a line of 5 basic conductors, each ticking in turn.
        let mut heater = Capacitor::at(HEATER, 1_000.0);
        let mut line = [Capacitor::at(BASIC, AMBIENT); 5];
        for _ in 0..200 {
            heater.handle(100.0 * crate::config::general::RESISTIVE_HEATER_EFFICIENCY.get());
            let sink = Sink { temperature: line[0].temperature(), capacity: 1.0, inverse_conduction: 5.0 };
            let given = simulate(&mut heater, &[sink], AMBIENT);
            line[0].handle(given[0]);
            for i in 0..line.len() {
                let next = line.get(i + 1).map(|n| Sink { temperature: n.temperature(), capacity: 1.0, inverse_conduction: 5.0 });
                let given = simulate(&mut line[i], next.as_slice(), AMBIENT);
                if let Some(&g) = given.first() {
                    line[i + 1].handle(g);
                }
            }
        }
        // Warmer near the heater, every conductor above the air.
        for pair in line.windows(2) {
            assert!(pair[0].temperature() > pair[1].temperature());
        }
        assert!(line[4].temperature() > AMBIENT + 1.0);
    }
}
