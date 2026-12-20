//! The thermoelectric boiler (`BoilerValidator`, `BoilerMultiblockData`, `TileEntityBoilerValve`):
//! a cuboid of boiler casing, valves and structural glass that boils water into steam with heat.
//!
//! Shape: a cuboid 3 to 18 along each side, edges casing, walls casing, valves or glass, and
//! inside one full layer of pressure dispersers with superheating elements below it, all
//! touching, and air elsewhere. Below the dispersers is the water cavity, above them the steam
//! cavity: water holds 16,000 mB and steam 160,000 mB per block of each (Mekanism counts the
//! walls and floor beside the water and the walls and roof beside the steam).
//!
//! Heat: the boiler holds 50 heat per wall block and takes it from heaters through any of its
//! blocks; it loses a little to the air. Above 373.15 K it boils, per tick, the least of what
//! its heat above boiling allows (70 % of it, 10 J per mB at 20 % efficiency) and 16,000,000 per
//! superheating element, cooling by 50 per mB boiled.
//!
//! Superheated sodium, from a fission reactor, heats it too: each tick 0.4 of it, scaled by how
//! far the boiler is below 100,000 K, turns back into sodium, giving 5 heat a mB.
//!
//! Valves have three modes, switched by a sneaking configurator click: input takes water and
//! superheated sodium, output steam gives steam and output coolant gives sodium, each pushed out
//! of the valve's face. The boiler keeps its state in its
//! lowest corner; a plain click on any of its blocks says what it holds, where Mekanism opens a
//! screen.

use crate::chemical::ChemicalStack;
use crate::cuboid::{self, Cell, Cuboid};
use crate::heat::{self, HeatHandler, HEAT};
use crate::transfer::{ChemicalHandler, CHEMICAL};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, FluidResource, FluidStack, Host, InteractionResult, LevelRef,
    LevelSide, Registrar, ResourceHandler, ServerHost, Tag, Transaction, UseItemOnEvent, FLUIDS,
};
use std::collections::{HashSet, VecDeque};
use std::sync::OnceLock;

/// `HeatUtils.BASE_BOIL_TEMP`.
pub const BOIL_TEMP: f64 = 373.15;
/// `CASING_HEAT_CAPACITY`, per wall block.
pub const CASING_HEAT_CAPACITY: f64 = 50.0;
/// `HeatAPI.AIR_INVERSE_COEFFICIENT` + `CASING_INVERSE_INSULATION_COEFFICIENT` + `CASING_INVERSE_CONDUCTION_COEFFICIENT`.
const LOSS_INVERSE: f64 = 10_000.0 + 100_000.0 + 1.0;
/// `boilerWaterConductivity`.
const WATER_CONDUCTIVITY: f64 = 0.7;
/// `superheatingHeatTransfer`, per element.
const SUPERHEATING: f64 = 16_000_000.0;
/// `maxEnergyPerSteam`, the water's thermal enthalpy.
const WATER_ENTHALPY: f64 = 10.0;
/// `HeatUtils.getSteamEnergyEfficiency`.
const STEAM_EFFICIENCY: f64 = 0.2;
/// `boilerWaterPerTank`, `boilerSteamPerTank`.
pub const WATER_PER_BLOCK: u64 = 16_000;
pub const STEAM_PER_BLOCK: u64 = 160_000;
const STEAM: &str = "mekanism:steam";
const HOT_SODIUM: &str = "mekanism:superheated_sodium";
const SODIUM: &str = "mekanism:sodium";
/// `boilerHeatedCoolantPerTank`, `boilerCooledCoolantPerTank`.
pub const HOT_COOLANT_PER_BLOCK: u64 = 256_000;
pub const COOLED_COOLANT_PER_BLOCK: u64 = 256_000;
/// Superheated sodium's `HeatedCoolant` data: enthalpy, conductivity (the default 0.4) and
/// temperature (the default 100,000 K).
const SODIUM_ENTHALPY: f64 = 5.0;
const SODIUM_CONDUCTIVITY: f64 = 0.4;
const SODIUM_TEMP: f64 = 100_000.0;
const KEY: &str = "boiler";

/// A formed boiler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Boiler {
    pub cuboid: Cuboid,
    pub elements: u32,
    pub water_volume: u64,
    pub steam_volume: u64,
}

impl Boiler {
    pub fn water_capacity(&self) -> u64 {
        self.water_volume * WATER_PER_BLOCK
    }
    pub fn steam_capacity(&self) -> u64 {
        self.steam_volume * STEAM_PER_BLOCK
    }
    /// The superheated coolant tank goes with the water cavity, the cooled one with the steam.
    pub fn hot_capacity(&self) -> u64 {
        self.water_volume * HOT_COOLANT_PER_BLOCK
    }
    pub fn cooled_capacity(&self) -> u64 {
        self.steam_volume * COOLED_COOLANT_PER_BLOCK
    }
    /// 50 per wall block (`onCreated`: `CASING_HEAT_CAPACITY * locations.size()`).
    pub fn heat_capacity(&self) -> f64 {
        let (a, b) = (self.cuboid.min, self.cuboid.max);
        let d = |i: usize| (b[i] - a[i] - 1).max(0) as u64;
        let walls = self.cuboid.volume() - d(0) * d(1) * d(2);
        CASING_HEAT_CAPACITY * walls as f64
    }
    /// `getBoilCapacity`.
    pub fn boil_capacity(&self) -> u64 {
        (SUPERHEATING * f64::from(self.elements) / WATER_ENTHALPY * STEAM_EFFICIENCY) as u64
    }
}

/// What a block inside a boiler is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inner {
    Disperser,
    Element,
    Air,
}

/// Checks the inside of `cuboid` as `BoilerValidator.postcheck` does and measures its cavities.
pub fn shape(cuboid: Cuboid, mut inner: impl FnMut([i32; 3]) -> Inner) -> Option<Boiler> {
    let (min, max) = (cuboid.min, cuboid.max);
    let mut dispersers = Vec::new();
    let mut elements = Vec::new();
    for p in cuboid.inside() {
        match inner(p) {
            Inner::Disperser => dispersers.push(p),
            Inner::Element => elements.push(p),
            Inner::Air => {}
        }
    }
    let first = *dispersers.first()?;
    let start = *elements.first()?;
    let y = first[1];
    // One full layer of dispersers, and no others.
    let layer = ((max[0] - min[0] - 1) * (max[2] - min[2] - 1)) as usize;
    if dispersers.len() != layer || dispersers.iter().any(|p| p[1] != y) {
        return None;
    }
    // The elements all touch one another, below the dispersers.
    let set: HashSet<[i32; 3]> = elements.iter().copied().collect();
    if elements.iter().any(|p| p[1] >= y) || connected(start, |p| set.contains(&p)) != elements.len() {
        return None;
    }
    // The water cavity: air and wall blocks under the dispersers, the floor too, all
    // connected (`isAirOrFrame` from the first one, `waterChecker`).
    let water = |p: [i32; 3]| {
        p[1] >= min[1] && p[1] < y && p[0] >= min[0] && p[0] <= max[0] && p[2] >= min[2] && p[2] <= max[2] && !set.contains(&p)
    };
    let above_floor = (min[0]..=max[0])
        .flat_map(|x| (min[1] + 1..y).flat_map(move |yy| (min[2]..=max[2]).map(move |z| [x, yy, z])))
        .filter(|p| !set.contains(p))
        .collect::<Vec<_>>();
    let from = *above_floor.last()?;
    let water_volume = connected(from, water);
    if above_floor.len() > water_volume {
        return None;
    }
    let steam_volume = ((max[0] - min[0] + 1) * (max[2] - min[2] + 1) * (max[1] - y)) as u64;
    Some(Boiler { cuboid, elements: elements.len() as u32, water_volume: water_volume as u64, steam_volume })
}

/// How many blocks for which `ok` holds are connected to `start` (`FormationProtocol.explore`).
fn connected(start: [i32; 3], ok: impl Fn([i32; 3]) -> bool) -> usize {
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([start]);
    while let Some(p) = queue.pop_front() {
        for d in mod_api::Direction::ALL {
            let n = d.normal();
            let q = [p[0] + n[0], p[1] + n[1], p[2] + n[2]];
            if ok(q) && seen.insert(q) {
                queue.push_back(q);
            }
        }
    }
    seen.len()
}

/// The boiler's tanks and heat.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub water: u64,
    pub steam: u64,
    pub temperature: Option<f64>,
    pub boil_rate: u64,
    /// Superheated sodium in, sodium out.
    pub hot: u64,
    pub cooled: u64,
}

impl State {
    pub fn read(data: &Compound) -> Self {
        let Some(Tag::Compound(c)) = data.get(&KEY.into()) else { return Self::default() };
        let long = |k: &str| match c.get(&k.into()) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            _ => 0,
        };
        State {
            water: long("water"),
            steam: long("steam"),
            temperature: heat::double(c, "temperature").filter(|t| *t > 0.0),
            boil_rate: long("boil_rate"),
            hot: long("hot"),
            cooled: long("cooled"),
        }
    }

    /// Every key: the patch is merged into the corner's data.
    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        for (k, v) in [("water", self.water), ("steam", self.steam), ("boil_rate", self.boil_rate), ("hot", self.hot), ("cooled", self.cooled)] {
            c.insert(k.into(), Tag::Long(v.min(i64::MAX as u64) as i64));
        }
        heat::put_double(&mut c, "temperature", self.temperature.unwrap_or(0.0));
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
    }

    /// One tick (`BoilerMultiblockData.tick`): loses heat to the air, then boils what it can.
    pub fn run(&mut self, boiler: &Boiler, ambient: f64) {
        let capacity = boiler.heat_capacity();
        let mut t = self.temperature.unwrap_or(ambient);
        // `simulateEnvironment`.
        t -= (t - ambient) / LOSS_INVERSE;
        // Superheated sodium gives its heat: a share by its conductivity and how far the
        // boiler is below its temperature, turning back into sodium.
        if self.hot > 0 {
            let portion = SODIUM_CONDUCTIVITY * self.hot as f64;
            let to_cool = (portion * (1.0 - t / SODIUM_TEMP)).round().max(0.0) as u64;
            let cooled = to_cool.min(self.hot).min(boiler.cooled_capacity().saturating_sub(self.cooled));
            if cooled > 0 {
                self.hot -= cooled;
                self.cooled += cooled;
                t += cooled as f64 * SODIUM_ENTHALPY / capacity;
            }
        }
        self.boil_rate = 0;
        if t >= BOIL_TEMP && self.water > 0 {
            let available = ((t - BOIL_TEMP) * capacity * WATER_CONDUCTIVITY).min(SUPERHEATING * f64::from(boiler.elements));
            let most = (STEAM_EFFICIENCY * available / WATER_ENTHALPY).floor() as u64;
            let boiled = most.min(boiler.steam_capacity().saturating_sub(self.steam)).min(self.water);
            if boiled > 0 {
                self.water -= boiled;
                self.steam += boiled;
                t -= boiled as f64 * WATER_ENTHALPY / STEAM_EFFICIENCY / capacity;
            }
            self.boil_rate = boiled;
        }
        self.temperature = Some(t);
    }
}

struct Keys {
    casing: BlockKey,
    valve: BlockKey,
    glass: BlockKey,
    disperser: BlockKey,
    element: BlockKey,
    air: [BlockKey; 3],
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn cell_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Cell {
    let Some(keys) = KEYS.get() else { return Cell::Unknown };
    match level.block(host, pos) {
        None => Cell::Unknown,
        Some(k) if k == keys.casing => Cell::Frame,
        Some(k) if k == keys.valve || k == keys.glass => Cell::Face,
        Some(k) if k == keys.disperser || k == keys.element => Cell::Inner,
        Some(k) if keys.air.contains(&k) => Cell::Air,
        Some(_) => Cell::Other,
    }
}

/// The boiler the block at `pos` is part of, if formed.
pub fn boiler_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Boiler> {
    let keys = KEYS.get()?;
    let cuboid = cuboid::cached("boiler", host, level, pos, |p| cell_at(host, level, p))?;
    shape(cuboid, |p| match level.block(host, p) {
        Some(k) if k == keys.disperser => Inner::Disperser,
        Some(k) if k == keys.element => Inner::Element,
        _ => Inner::Air,
    })
}

fn open(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<(Boiler, mod_api::BlockEntityRef, State)> {
    let boiler = boiler_at(&*host, level, pos)?;
    let corner = host.block_entity(level, boiler.cuboid.min)?;
    let data = corner.data(&*host).unwrap_or_default();
    Some((boiler, corner, State::read(&data)))
}

fn save(host: &mut dyn ServerHost, corner: mod_api::BlockEntityRef, state: &State) -> bool {
    corner.merge_data(host, state.write()).is_ok()
}

/// The air's temperature around the boiler: the average over its corners.
fn ambient(host: &dyn Host, level: LevelRef, boiler: &Boiler) -> f64 {
    let (a, b) = (boiler.cuboid.min, boiler.cuboid.max);
    let corners = [[a[0], a[1], a[2]], [b[0], a[1], a[2]], [a[0], b[1], a[2]], [a[0], a[1], b[2]], [b[0], b[1], a[2]], [b[0], a[1], b[2]], [a[0], b[1], b[2]], [b[0], b[1], b[2]]];
    corners.iter().map(|p| heat::ambient_at(host, level, *p)).sum::<f64>() / 8.0
}

fn mode(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> String {
    level.block_property(host, pos, "mode").unwrap_or_else(|| "input".into())
}

/// A valve on input takes water into the boiler.
struct Water {
    at: BlockSide,
}

impl ResourceHandler<FluidResource> for Water {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, _: usize) -> Option<FluidResource> {
        let (_, _, s) = open(host, self.at.level, self.at.pos)?;
        (s.water > 0).then_some(())?;
        Some(FluidResource::of(&FluidStack::new(host.fluid_key("minecraft:water")?, 1)))
    }
    fn amount(&self, host: &mut dyn ServerHost, _: usize) -> u32 {
        open(host, self.at.level, self.at.pos).map_or(0, |(_, _, s)| s.water.min(u64::from(u32::MAX)) as u32)
    }
    fn capacity(&self, host: &mut dyn ServerHost, _: usize, _: &FluidResource) -> u32 {
        boiler_at(&*host, self.at.level, self.at.pos).map_or(0, |b| b.water_capacity().min(u64::from(u32::MAX)) as u32)
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &FluidResource, amount: u32) -> u32 {
        let level = self.at.level;
        if mode(&*host, level, self.at.pos) != "input" {
            return 0;
        }
        let Some(key) = resource.fluid().key() else { return 0 };
        let id = key.id(&*host);
        if !crate::chem_machines::fluid_in_tag(&*host, &id, "minecraft:water") {
            return 0;
        }
        let Some((boiler, corner, mut s)) = open(host, level, self.at.pos) else { return 0 };
        let went = u64::from(amount).min(boiler.water_capacity().saturating_sub(s.water));
        if went == 0 {
            return 0;
        }
        s.water += went;
        if save(host, corner, &s) { went as u32 } else { 0 }
    }
    fn extract(&self, _: &mut dyn ServerHost, _: &Transaction, _: usize, _: &FluidResource, _: u32) -> u32 {
        0
    }
}

/// Valves' chemicals: superheated sodium in on input, steam out on output steam, sodium out
/// on output coolant.
struct Chemicals {
    at: BlockSide,
}

impl ChemicalHandler for Chemicals {
    fn tanks(&self, _: &mut dyn ServerHost) -> usize {
        3
    }
    fn contents(&self, host: &mut dyn ServerHost, tank: usize) -> Option<ChemicalStack> {
        let (_, _, s) = open(host, self.at.level, self.at.pos)?;
        let (id, amount) = [(STEAM, s.steam), (HOT_SODIUM, s.hot), (SODIUM, s.cooled)][tank.min(2)];
        (amount > 0).then(|| ChemicalStack { id: id.into(), amount })
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: &str, amount: u64) -> u64 {
        let level = self.at.level;
        if chemical != HOT_SODIUM || mode(&*host, level, self.at.pos) != "input" {
            return 0;
        }
        let Some((boiler, corner, mut s)) = open(host, level, self.at.pos) else { return 0 };
        let went = amount.min(boiler.hot_capacity().saturating_sub(s.hot));
        if went == 0 {
            return 0;
        }
        s.hot += went;
        if save(host, corner, &s) { went } else { 0 }
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let level = self.at.level;
        let id = match mode(&*host, level, self.at.pos).as_str() {
            "output_steam" => STEAM,
            "output_coolant" => SODIUM,
            _ => return None,
        };
        if chemical.is_some_and(|c| c != id) {
            return None;
        }
        let (_, corner, mut s) = open(host, level, self.at.pos)?;
        let have = if id == STEAM { &mut s.steam } else { &mut s.cooled };
        let came = amount.min(*have);
        if came == 0 {
            return None;
        }
        *have -= came;
        save(host, corner, &s).then(|| ChemicalStack { id: id.into(), amount: came })
    }
}

/// The boiler's heat as every casing and valve shows it.
struct BoilerHeat {
    at: BlockSide,
}

impl HeatHandler for BoilerHeat {
    fn temperature(&self, host: &mut dyn ServerHost) -> f64 {
        let level = self.at.level;
        let Some((boiler, _, s)) = open(host, level, self.at.pos) else { return heat::AMBIENT };
        s.temperature.unwrap_or_else(|| ambient(&*host, level, &boiler))
    }
    fn heat_capacity(&self, host: &mut dyn ServerHost) -> f64 {
        boiler_at(&*host, self.at.level, self.at.pos).map_or(CASING_HEAT_CAPACITY, |b| b.heat_capacity())
    }
    fn inverse_conduction(&self, _: &mut dyn ServerHost) -> f64 {
        // `CASING_INVERSE_CONDUCTION_COEFFICIENT`.
        1.0
    }
    fn handle_heat(&self, host: &mut dyn ServerHost, _: &Transaction, amount: f64) -> bool {
        let level = self.at.level;
        let Some((boiler, corner, mut s)) = open(host, level, self.at.pos) else { return false };
        let t = s.temperature.unwrap_or_else(|| ambient(&*host, level, &boiler));
        s.temperature = Some((t + amount / boiler.heat_capacity()).max(0.0));
        save(host, corner, &s)
    }
}

struct BoilerBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for BoilerBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        say(host, player, event.click.pos)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        say(host, player, event.click.pos)
    }
}

/// Says the boiler's temperature, tanks and boil rate, where Mekanism's screen shows them.
fn say(host: &mut dyn ServerHost, player: mod_api::PlayerRef, pos: [i32; 3]) -> Option<InteractionResult> {
    let level = player.level(&*host)?;
    let (boiler, _, s) = open(host, level, pos)?;
    let t = s.temperature.unwrap_or_else(|| ambient(&*host, level, &boiler));
    let json = format!(
        "[{{\"translate\":\"boiler.mekanism.thermoelectric_boiler\",\"color\":\"gray\"}},\": \",{{\"translate\":\"temperature.mekanism.short\",\"with\":[\"{:.1} K\"]}},\", \",{{\"translate\":\"generic.mekanism.stored.mb\",\"with\":[{{\"translate\":\"block.minecraft.water\"}},\"{} / {}\"]}},\", \",{{\"translate\":\"generic.mekanism.stored.mb\",\"with\":[{{\"translate\":\"chemical.mekanism.steam\"}},\"{} / {}\"]}},\", \",{{\"translate\":\"boiler.mekanism.boil_rate\",\"with\":[\"{}\"]}},\", \",{{\"translate\":\"boiler.mekanism.capacity\",\"with\":[\"{}\"]}}]",
        t,
        s.water,
        boiler.water_capacity(),
        s.steam,
        boiler.steam_capacity(),
        s.boil_rate,
        boiler.boil_capacity()
    );
    crate::configurator::actionbar(host, player, &json);
    Some(InteractionResult::Success)
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for BoilerBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    /// The casing at the lowest corner runs the boiler; output valves tick to push steam.
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        // Nothing of this block's own data changes unless it is the corner running the boiler.
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let Some(keys) = KEYS.get() else { return };
        let is_valve = level.block(&*host, pos) == Some(keys.valve);
        let valve_mode = if is_valve { mode(&*host, level, pos) } else { String::new() };
        if is_valve && valve_mode == "input" {
            return;
        }
        // Only the lowest corner runs the boiler: a casing with no boiler block west, below or
        // north of it, checked before the boiler is looked up.
        let part = |p: [i32; 3]| matches!(cell_at(&*host, level, p), Cell::Frame | Cell::Face);
        if !is_valve && (part([pos[0] - 1, pos[1], pos[2]]) || part([pos[0], pos[1] - 1, pos[2]]) || part([pos[0], pos[1], pos[2] - 1])) {
            return;
        }
        let Some(boiler) = boiler_at(&*host, level, pos) else { return };
        let own = pos == boiler.cuboid.min;
        // The ticking corner reads its own data from the tick, not through the host.
        let (corner, mut s) = if own {
            (None, State::read(&event.entity.nbt))
        } else {
            let Some(corner) = host.block_entity(level, boiler.cuboid.min) else { return };
            let data = corner.data(&*host).unwrap_or_default();
            (Some(corner), State::read(&data))
        };
        let before = s.clone();
        if own {
            let air = ambient(&*host, level, &boiler);
            s.run(&boiler, air);
        }
        if is_valve && let Some(side) = boiler.cuboid.side(pos) {
            let (id, have) = if valve_mode == "output_steam" { (STEAM, &mut s.steam) } else { (SODIUM, &mut s.cooled) };
            if *have > 0 {
                let mut tank = crate::chemical::ChemicalTank::new(*have);
                tank.insert(id, *have, false);
                crate::transfer::emit_chemical(host, level, pos, &[side], &mut tank, *have);
                *have = tank.amount;
            }
        }
        if s == before {
            return;
        }
        match corner {
            // The corner's own data goes back from this tick.
            None => {
                for (k, v) in s.write().iter() {
                    event.entity.nbt.insert(k.clone(), v.clone());
                }
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
            Some(corner) => {
                save(host, corner, &s);
            }
        }
    }
}

/// A sneaking configurator click in a configurating mode on a boiler valve: steps it to the
/// next mode and says it (`TileEntityBoilerValve.onSneakRightClick`).
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let keys = KEYS.get()?;
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    if level.block(&*host, pos)? != keys.valve || player.entity().is_shift_key_down(&*host) != Some(true) {
        return None;
    }
    let (next, color) = match mode(&*host, level, pos).as_str() {
        "input" => ("output_steam", "#FF383C"),
        "output_steam" => ("output_coolant", "#00F3D0"),
        _ => ("input", "#75FF89"),
    };
    host.set_block_property(pos, "mode", next);
    crate::configurator::actionbar(
        host,
        player,
        &format!("{{\"translate\":\"boiler.mekanism.valve_mode_change\",\"color\":\"gray\",\"with\":[{{\"translate\":\"boiler.mekanism.valve_mode_{next}\",\"color\":\"{color}\"}}]}}"),
    );
    Some(InteractionResult::Success)
}

pub fn register(r: &mut dyn Registrar) {
    let casing = r.block_key("mekanism:boiler_casing");
    let valve = r.block_key("mekanism:boiler_valve");
    let glass = r.block_key("mekanism:structural_glass");
    let disperser = r.block_key("mekanism:pressure_disperser");
    let element = r.block_key("mekanism:superheating_element");
    let air = [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")];
    let _ = KEYS.set(Keys { casing, valve, glass, disperser, element, air });
    for name in ["boiler_casing", "boiler_valve"] {
        let id = format!("mekanism:{name}");
        let kind = r.block_entity_type(name).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, BoilerBlock).expect("mekanism boiler type");
        r.block_entity_capability(&HEAT, &kind, crate::transfer::always(|at| Box::new(BoilerHeat { at }) as Box<dyn HeatHandler>));
        if name == "boiler_valve" {
            r.block_entity_capability(&FLUIDS, &kind, crate::transfer::always(|at| Box::new(Water { at }) as Box<dyn ResourceHandler<FluidResource>>));
            r.block_entity_capability(&CHEMICAL, &kind, crate::transfer::always(|at| Box::new(Chemicals { at }) as Box<dyn ChemicalHandler>));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A 5 by `h` by 5 boiler from the origin: dispersers at `layer`, elements at `elements`.
    fn boiler(h: i32, layer: i32, elements: &[[i32; 3]]) -> Option<Boiler> {
        let cuboid = Cuboid { min: [0, 0, 0], max: [4, h - 1, 4] };
        let mut inside = HashMap::new();
        for x in 1..4 {
            for z in 1..4 {
                inside.insert([x, layer, z], Inner::Disperser);
            }
        }
        for e in elements {
            inside.insert(*e, Inner::Element);
        }
        shape(cuboid, |p| inside.get(&p).copied().unwrap_or(Inner::Air))
    }

    #[test]
    fn a_boiler_needs_a_full_disperser_layer_and_touching_elements_below_it() {
        let b = boiler(7, 3, &[[2, 1, 2], [2, 2, 2]]).expect("forms");
        assert_eq!(b.elements, 2);
        // Water: 5 × 5 × 3 (floor and walls included) less the two elements; steam: 5 × 5 × 3.
        assert_eq!(b.water_volume, 73);
        assert_eq!(b.steam_volume, 75);
        assert_eq!(b.water_capacity(), 73 * 16_000);
        assert_eq!(b.steam_capacity(), 75 * 160_000);
        // 5 × 7 × 5 less 3 × 5 × 3 inside: 130 wall blocks.
        assert!((b.heat_capacity() - 6_500.0).abs() < 1e-9);
        assert_eq!(b.boil_capacity(), 640_000);
        // No elements, an element above the dispersers, apart elements.
        assert_eq!(boiler(7, 3, &[]), None);
        assert_eq!(boiler(7, 3, &[[2, 4, 2]]), None);
        assert_eq!(boiler(7, 3, &[[1, 1, 1], [3, 1, 3]]), None);
        // A gap in the layer.
        let cuboid = Cuboid { min: [0, 0, 0], max: [4, 6, 4] };
        assert_eq!(shape(cuboid, |p| if p == [2, 1, 2] { Inner::Element } else if p[1] == 3 && p != [1, 3, 1] { Inner::Disperser } else { Inner::Air }), None);
    }

    #[test]
    fn it_boils_with_heat_above_a_hundred_degrees_and_cools_doing_it() {
        let b = boiler(7, 3, &[[2, 1, 2]]).unwrap();
        let mut s = State { water: 10_000, ..State::default() };
        s.run(&b, 300.0);
        assert_eq!(s.boil_rate, 0);
        // 10 K over: 10 × 6,500 × 0.7 = 45,500 heat, × 0.2 ÷ 10 = 910 mB.
        s.temperature = Some(BOIL_TEMP + 10.0);
        s.run(&b, BOIL_TEMP + 10.0);
        assert_eq!((s.boil_rate, s.water, s.steam), (910, 9_090, 910));
        // 910 mB × 50 = 45,500 heat back out of 6,500 capacity: 7 K.
        assert!((s.temperature.unwrap() - (BOIL_TEMP + 3.0)).abs() < 1e-6);
        // Hot enough to hit the element's limit: 16,000,000 × 0.2 ÷ 10.
        let mut hot = State { water: 1_000_000, temperature: Some(100_000.0), ..State::default() };
        hot.run(&b, 300.0);
        assert_eq!(hot.boil_rate, 320_000);
        // Superheated sodium: 0.4 × 10,000 × (1 − T ÷ 100,000) cools, 5 heat a mB.
        let mut sodium = State { hot: 10_000, temperature: Some(300.0), ..State::default() };
        sodium.run(&b, 300.0);
        assert_eq!((sodium.hot, sodium.cooled), (6_012, 3_988));
        assert!((sodium.temperature.unwrap() - (300.0 + 3_988.0 * 5.0 / 6_500.0)).abs() < 1e-6);
        assert_eq!(State::read(&hot.write()), hot);
    }
}
