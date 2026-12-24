//! The fusion reactor (`FusionReactorValidator`, `FusionReactorMultiblockData`,
//! `TileEntityFusionReactorPort`, `TileEntityLaserFocusMatrix`) and the hohlraum
//! (`ItemHohlraum`).
//!
//! Shape: a 5 by 5 by 5 cube whose faces follow Mekanism's grid: the corners and the blocks
//! next to them free, the middle of each edge fusion reactor frame, and each face's middle
//! cross frame, ports, logic adapters, laser focus matrices or reactor or structural glass, with
//! the controller in the middle of the top face. Inside, air.
//!
//! Heat comes from lasers: a laser hitting a focus matrix of a formed reactor heats its plasma,
//! 0.2 K for every unit of energy before it burns and a tenth of that after. Once the plasma is
//! at 100,000,000 K a full hohlraum in the controller (10 mB of D-T fuel) lights it: it then
//! injects deuterium and tritium as D-T fuel at its injection rate (2 mB/t, stepped by 2 with
//! a sneaking configurator click on the controller), burns as much fuel as the plasma is over
//! 100,000,000 K (each mB adding 100,000 K), and goes out when it burns nothing. The plasma
//! heats the casing by a fifth of the difference; water (up to 1,000,000 mB per injection rate)
//! turns 0.3 of the casing's heat over the air into steam, 50 heat a mB; and 0.1 of it goes to
//! the air, 2 % of that into energy, up to 1,000 a tick.
//!
//! Ports switch between input and output on a sneaking configurator click: on input they take
//! deuterium, tritium, D-T fuel (1,000 mB each) and water; on output they give and push steam
//! and energy. While it burns it hurts anything inside it for 50,000 a tick. A click on the
//! controller opens its screen: the reactor slot for the hohlraum, then (formed) tabs to the
//! heat, fuel (with the typed injection rate) and stats pages, an energy and a heat tab; the
//! other blocks have none, as in Mekanism. A logic adapter opens its own (redstone mode:
//! disabled, ready for ignition, heat capacity met, insufficient fuel; active cooling) and gives
//! a full signal out of the reactor while its mode holds. A creative player's click on a
//! focus matrix sets the plasma hot enough to burn, as in Mekanism. The reactor keeps its state
//! in the controller, which runs it.
//!
//! A hohlraum used on a block that gives D-T fuel (a chemical tank) fills from it, where
//! Mekanism fills it in a tank's slot.

use crate::chemical::ChemicalStack;
use crate::cuboid::Cuboid;
use crate::transfer::{ChemicalHandler, CHEMICAL};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, Direction, EnergyHandler, FluidResource, FluidStack, Host, HostSide, HostTransaction,
    InteractionResult, ItemKey, ItemStack, LevelRef, LevelSide, Registrar, ResourceHandler, ServerHost, Tag, Transaction, UseItemOnEvent, UseOnEvent,
    ENERGY, FLUIDS,
};
use std::sync::OnceLock;

/// `fusionFuelBurnTemp`, `energyPerFusionFuel`.
pub const BURN_TEMP: f64 = 100_000_000.0;
pub const ENERGY_PER_FUEL: f64 = 10_000_000.0;
/// `PLASMA_HEAT_CAPACITY`, `CASE_HEAT_CAPACITY`, `PLASMA_CASE_CONDUCTIVITY`.
const PLASMA_HEAT_CAPACITY: f64 = 100.0;
const CASE_HEAT_CAPACITY: f64 = 1.0;
/// `INVERSE_INSULATION`.
const CASE_INVERSE_INSULATION: f64 = 100_000.0;
const PLASMA_CASE_CONDUCTIVITY: f64 = 0.2;
/// `fusionThermocoupleEfficiency`, `fusionCasingThermalConductivity`, `fusionWaterHeatingRatio`.
const THERMOCOUPLE_EFFICIENCY: f64 = 0.02;
const CASING_CONDUCTIVITY: f64 = 0.1;
const WATER_HEATING_RATIO: f64 = 0.3;
/// `DEFAULT_AIR_COOL_MAX_THERMOCOUPLE_AT_98`, `fusionMaxPassiveGen`.
const AIR_COOL_MAX: f64 = 980_000_001.0 * 0.02;
const MAX_PASSIVE_GEN: f64 = 1_000.0;
/// `fusionFuelCapacity`, `fusionEnergyCapacity`, `fusionWaterPerInjection`,
/// `fusionSteamPerInjection`, `fusionJoulesPerEnergy`.
pub const FUEL_CAPACITY: u64 = 1_000;
pub const ENERGY_CAPACITY: u64 = 1_000_000_000;
pub const WATER_PER_INJECTION: u64 = 1_000_000;
pub const STEAM_PER_INJECTION: u64 = 100_000_000;
const JOULES_PER_ENERGY: f64 = 20.0;
/// `DEFAULT_INJECTION_RATE`, `MAX_INJECTION`.
pub const DEFAULT_RATE: u32 = 2;
const MAX_RATE: u32 = 98;
/// `HeatUtils`: water's enthalpy and the steam efficiency.
use crate::boiler::water_enthalpy;
const STEAM_EFFICIENCY: f64 = 0.2;
/// `hohlraumMaxGas`.
pub const HOHLRAUM_CAPACITY: u64 = 10;
const EPSILON: f64 = 1e-6;

const DEUTERIUM: &str = "mekanismgenerators:deuterium";
const TRITIUM: &str = "mekanismgenerators:tritium";
const FUEL: &str = "mekanismgenerators:fusion_fuel";
const STEAM: &str = "mekanism:steam";
const WATER: &str = "minecraft:water";
const KEY: &str = "fusion";

/// `FusionReactorValidator.ALLOWED_GRID`: 0 free, 1 frame, 2 any part.
const GRID: [[u8; 5]; 5] = [[0, 0, 1, 0, 0], [0, 1, 2, 1, 0], [1, 2, 2, 2, 1], [0, 1, 2, 1, 0], [0, 0, 1, 0, 0]];

/// What a block is to the reactor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Frame,
    Controller,
    /// A port, logic adapter, focus matrix or glass.
    Face,
    Air,
    Other,
    Unknown,
}

/// The fusion reactor the block at `start` is part of, if it forms one.
pub fn find(start: [i32; 3], mut part: impl FnMut([i32; 3]) -> Part) -> Option<Cuboid> {
    let shell = |p: Part| matches!(p, Part::Frame | Part::Controller | Part::Face);
    let (min, max) = crate::cuboid::walk(start, |p| shell(part(p)))?;
    if (0..3).any(|i| max[i] - min[i] != 4) {
        return None;
    }
    let cuboid = Cuboid { min, max };
    let controller = [min[0] + 2, max[1], min[2] + 2];
    for x in min[0]..=max[0] {
        for y in min[1]..=max[1] {
            for z in min[2]..=max[2] {
                let p = [x, y, z];
                let here = part(p);
                let rel = [x - min[0], y - min[1], z - min[2]];
                let wall = (0..3).find(|&i| rel[i] == 0 || rel[i] == 4);
                let Some(axis) = wall else {
                    if here != Part::Air {
                        return None;
                    }
                    continue;
                };
                // The grid read on the face the block is in (symmetric, so order doesn't matter).
                let others: Vec<usize> = (0..3).filter(|&i| i != axis).map(|i| rel[i] as usize).collect();
                match GRID[others[0]][others[1]] {
                    0 => {}
                    _ if (p == controller) != (here == Part::Controller) => return None,
                    1 if here != Part::Frame => return None,
                    _ if !shell(here) => return None,
                    _ => {}
                }
            }
        }
    }
    Some(cuboid)
}

/// The reactor's tanks, heat and switches.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub plasma: Option<f64>,
    pub case: Option<f64>,
    pub burning: bool,
    pub rate: u32,
    pub deuterium: u64,
    pub tritium: u64,
    pub fuel: u64,
    pub water: u64,
    pub steam: u64,
    pub energy: u64,
    /// D-T fuel in the hohlraum in the controller, if one is in.
    pub hohlraum: Option<u64>,
    /// Laser energy the focus matrices took since the reactor last ran.
    pub laser: u64,
    pub last_burned: u64,
    pub passive: u64,
}

impl Default for State {
    fn default() -> Self {
        State {
            plasma: None,
            case: None,
            burning: false,
            rate: DEFAULT_RATE,
            deuterium: 0,
            tritium: 0,
            fuel: 0,
            water: 0,
            steam: 0,
            energy: 0,
            hohlraum: None,
            laser: 0,
            last_burned: 0,
            passive: 0,
        }
    }
}

impl State {
    pub fn read(data: &Compound) -> Self {
        let Some(Tag::Compound(c)) = data.get(&KEY.into()) else { return Self::default() };
        let long = |k: &str| match c.get(&k.into()) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            _ => 0,
        };
        State {
            plasma: crate::heat::double(c, "plasma").filter(|t| *t > 0.0),
            case: crate::heat::double(c, "case").filter(|t| *t > 0.0),
            burning: matches!(c.get(&"burning".into()), Some(Tag::Byte(1))),
            rate: match c.get(&"rate".into()) {
                Some(Tag::Int(v)) => (*v).clamp(0, MAX_RATE as i32) as u32,
                _ => DEFAULT_RATE,
            },
            deuterium: long("deuterium"),
            tritium: long("tritium"),
            fuel: long("fuel"),
            water: long("water"),
            steam: long("steam"),
            energy: long("energy"),
            hohlraum: match c.get(&"hohlraum".into()) {
                Some(Tag::Long(v)) if *v >= 0 => Some(*v as u64),
                _ => None,
            },
            laser: long("laser"),
            last_burned: long("last_burned"),
            passive: long("passive"),
        }
    }

    /// Every key: the patch is merged into the controller's data.
    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        for (k, v) in [
            ("deuterium", self.deuterium),
            ("tritium", self.tritium),
            ("fuel", self.fuel),
            ("water", self.water),
            ("steam", self.steam),
            ("energy", self.energy),
            ("laser", self.laser),
            ("last_burned", self.last_burned),
            ("passive", self.passive),
        ] {
            c.insert(k.into(), Tag::Long(v.min(i64::MAX as u64) as i64));
        }
        c.insert("hohlraum".into(), Tag::Long(self.hohlraum.map_or(-1, |v| v as i64)));
        c.insert("rate".into(), Tag::Int(self.rate as i32));
        c.insert("burning".into(), Tag::Byte(i8::from(self.burning)));
        crate::heat::put_double(&mut c, "plasma", self.plasma.unwrap_or(0.0));
        crate::heat::put_double(&mut c, "case", self.case.unwrap_or(0.0));
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
    }

    pub fn water_capacity(&self) -> u64 {
        u64::from(self.rate) * WATER_PER_INJECTION
    }
    pub fn steam_capacity(&self) -> u64 {
        u64::from(self.rate) * STEAM_PER_INJECTION
    }

    /// `setInjectionRate`: the water and steam tanks follow it.
    pub fn set_rate(&mut self, rate: u32) {
        self.rate = rate.min(MAX_RATE);
        self.water = self.water.min(self.water_capacity());
        self.steam = self.steam.min(self.steam_capacity());
    }

    /// `addTemperatureFromEnergyInput`.
    fn heat_from_laser(&mut self, energy: u64, ambient: f64) {
        if energy == 0 {
            return;
        }
        let added = energy as f64 * JOULES_PER_ENERGY / PLASMA_HEAT_CAPACITY;
        *self.plasma.get_or_insert(ambient) += if self.burning { added } else { added * 10.0 };
    }

    /// One tick (`FusionReactorMultiblockData.tick`, `transferHeat`) with nothing next to its
    /// ports taking heat.
    #[cfg(test)]
    pub fn run(&mut self, ambient: f64) {
        self.run_with(ambient, |_| {});
    }

    /// One tick; `adjacent` is given the casing's temperature after the water boiled and
    /// takes what the ports pass to their neighbours (`simulateAdjacent`), before the air.
    pub fn run_with(&mut self, ambient: f64, adjacent: impl FnOnce(&mut f64)) {
        let laser = std::mem::take(&mut self.laser);
        self.heat_from_laser(laser, ambient);
        let mut plasma = self.plasma.unwrap_or(ambient);
        let mut case = self.case.unwrap_or(ambient);
        let mut burned = 0;
        if plasma >= BURN_TEMP {
            // `vaporiseHohlraum`: a full hohlraum lights it.
            if !self.burning
                && let Some(held) = self.hohlraum.filter(|h| *h >= HOHLRAUM_CAPACITY)
            {
                let needed = FUEL_CAPACITY - self.fuel;
                let went = held.min(needed);
                if needed == 0 || went > 0 {
                    self.fuel += went;
                    self.hohlraum = None;
                    self.burning = true;
                }
            }
            if self.burning {
                // `injectFuel`.
                let needed = FUEL_CAPACITY - self.fuel;
                let available = 2 * self.deuterium.min(self.tritium);
                let mut inject = needed.min(available).min(u64::from(self.rate));
                inject -= inject % 2;
                if inject > 0 {
                    self.deuterium -= inject / 2;
                    self.tritium -= inject / 2;
                    self.fuel += inject;
                }
                // `burnFuel`.
                burned = ((plasma - BURN_TEMP).max(0.0) as u64).min(self.fuel);
                self.fuel -= burned;
                plasma += ENERGY_PER_FUEL * burned as f64 / PLASMA_HEAT_CAPACITY;
            }
            if burned == 0 {
                self.burning = false;
            }
        } else {
            self.burning = false;
        }
        self.last_burned = burned;
        // Plasma to casing.
        let to_case = PLASMA_CASE_CONDUCTIVITY * (plasma - case);
        if to_case.abs() > EPSILON {
            plasma -= to_case / PLASMA_HEAT_CAPACITY;
            case += to_case / CASE_HEAT_CAPACITY;
        }
        // Casing to water.
        if self.water > 0 {
            let to_water = WATER_HEATING_RATIO * (case - ambient);
            if to_water > EPSILON {
                let boil = (STEAM_EFFICIENCY * to_water / water_enthalpy()) as u64;
                let boiled = boil.min(self.steam_capacity().saturating_sub(self.steam)).min(self.water);
                if boiled > 0 {
                    self.water -= boiled;
                    self.steam += boiled;
                    case -= boiled as f64 * water_enthalpy() / STEAM_EFFICIENCY / CASE_HEAT_CAPACITY;
                }
            }
        }
        adjacent(&mut case);
        // Casing to air, some of it made into energy.
        let to_air = CASING_CONDUCTIVITY * (case - ambient);
        self.passive = 0;
        if to_air.abs() > EPSILON {
            case -= to_air / CASE_HEAT_CAPACITY;
            let made = (to_air * THERMOCOUPLE_EFFICIENCY / AIR_COOL_MAX * MAX_PASSIVE_GEN).max(0.0) as u64;
            self.passive = made;
            self.energy = (self.energy + made).min(ENERGY_CAPACITY);
        }
        self.plasma = Some(plasma);
        self.case = Some(case);
    }
}

struct Keys {
    frame: BlockKey,
    controller: BlockKey,
    port: BlockKey,
    adapter: BlockKey,
    matrix: BlockKey,
    glass: [BlockKey; 2],
    air: [BlockKey; 3],
    hohlraum: ItemKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn part_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Part {
    let Some(k) = KEYS.get() else { return Part::Unknown };
    match level.block(host, pos) {
        None => Part::Unknown,
        Some(b) if b == k.frame => Part::Frame,
        Some(b) if b == k.controller => Part::Controller,
        Some(b) if b == k.port || b == k.adapter || b == k.matrix || k.glass.contains(&b) => Part::Face,
        Some(b) if k.air.contains(&b) => Part::Air,
        Some(_) => Part::Other,
    }
}

/// The reactor the block at `pos` is part of, if formed.
pub fn reactor_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Cuboid> {
    crate::cuboid::cached_with("fusion", host, level, pos, || find(pos, |p| part_at(host, level, p)))
}

fn controller(c: &Cuboid) -> [i32; 3] {
    [c.min[0] + 2, c.max[1], c.min[2] + 2]
}

fn open(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<(Cuboid, mod_api::BlockEntityRef, State)> {
    let reactor = reactor_at(&*host, level, pos)?;
    let be = host.block_entity(level, controller(&reactor))?;
    let data = be.data(&*host).unwrap_or_default();
    Some((reactor, be, State::read(&data)))
}

fn save(host: &mut dyn ServerHost, be: mod_api::BlockEntityRef, state: &State) -> bool {
    be.merge_data(host, state.write()).is_ok()
}

/// The gauge dropper on tank `index` of the reactor at `pos`: deuterium, tritium, D-T fuel,
/// water, steam.
pub fn gauge(host: &mut dyn ServerHost, at: (LevelRef, [i32; 3]), index: u8, offer: Option<(&str, bool)>, edit: crate::dropper::Edit<'_>) -> Option<bool> {
    let (_, be, mut s) = open(host, at.0, at.1)?;
    let water = offer.is_some_and(|(id, fluid)| fluid && crate::chem_machines::fluid_in_tag(&*host, id, WATER));
    let (water_capacity, steam_capacity) = (s.water_capacity(), s.steam_capacity());
    let (id, amount, capacity, fluid, takes) = match index {
        0 => (DEUTERIUM, &mut s.deuterium, FUEL_CAPACITY, false, offer == Some((DEUTERIUM, false))),
        1 => (TRITIUM, &mut s.tritium, FUEL_CAPACITY, false, offer == Some((TRITIUM, false))),
        2 => (FUEL, &mut s.fuel, FUEL_CAPACITY, false, offer == Some((FUEL, false))),
        3 => (WATER, &mut s.water, water_capacity, true, water),
        4 => (STEAM, &mut s.steam, steam_capacity, false, false),
        _ => return None,
    };
    let changed = crate::dropper::on_fixed(id, amount, capacity, fluid, takes, edit);
    Some(changed && save(host, be, &s))
}

fn ambient(host: &dyn Host, level: LevelRef, c: &Cuboid) -> f64 {
    let (a, b) = (c.min, c.max);
    let corners = [[a[0], a[1], a[2]], [b[0], a[1], a[2]], [a[0], b[1], a[2]], [a[0], a[1], b[2]], [b[0], b[1], a[2]], [b[0], a[1], b[2]], [a[0], b[1], b[2]], [b[0], b[1], b[2]]];
    corners.iter().map(|p| crate::heat::ambient_at(host, level, *p)).sum::<f64>() / 8.0
}

/// A laser hitting the block at `pos`: a focus matrix of a formed reactor takes it all
/// (`TileEntityLaserFocusMatrix.receiveLaserEnergy`). None when the block isn't a matrix.
pub fn receive_laser(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], energy: u64) -> Option<u64> {
    let keys = KEYS.get()?;
    if level.block(&*host, pos) != Some(keys.matrix) {
        return None;
    }
    let Some((_, be, mut s)) = open(host, level, pos) else { return Some(0) };
    s.laser = s.laser.saturating_add(energy);
    Some(if save(host, be, &s) { energy } else { 0 })
}

fn is_output(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    level.block_property(host, pos, "active").as_deref() == Some("true")
}

/// Input ports take water.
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
        Some(FluidResource::of(&FluidStack::new(host.fluid_key(WATER)?, 1)))
    }
    fn amount(&self, host: &mut dyn ServerHost, _: usize) -> u32 {
        open(host, self.at.level, self.at.pos).map_or(0, |(_, _, s)| s.water.min(u64::from(u32::MAX)) as u32)
    }
    fn capacity(&self, host: &mut dyn ServerHost, _: usize, _: &FluidResource) -> u32 {
        open(host, self.at.level, self.at.pos).map_or(0, |(_, _, s)| s.water_capacity().min(u64::from(u32::MAX)) as u32)
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &FluidResource, amount: u32) -> u32 {
        let level = self.at.level;
        if is_output(&*host, level, self.at.pos) {
            return 0;
        }
        let Some(key) = resource.fluid().key() else { return 0 };
        let id = key.id(&*host);
        if !crate::chem_machines::fluid_in_tag(&*host, &id, WATER) {
            return 0;
        }
        let Some((_, be, mut s)) = open(host, level, self.at.pos) else { return 0 };
        let went = u64::from(amount).min(s.water_capacity().saturating_sub(s.water));
        if went == 0 {
            return 0;
        }
        s.water += went;
        if save(host, be, &s) { went as u32 } else { 0 }
    }
    fn extract(&self, _: &mut dyn ServerHost, _: &Transaction, _: usize, _: &FluidResource, _: u32) -> u32 {
        0
    }
}

/// Ports' chemicals: deuterium, tritium and D-T fuel in on input, steam out on output.
struct Chemicals {
    at: BlockSide,
}

impl ChemicalHandler for Chemicals {
    fn tanks(&self, _: &mut dyn ServerHost) -> usize {
        4
    }
    fn contents(&self, host: &mut dyn ServerHost, tank: usize) -> Option<ChemicalStack> {
        let (_, _, s) = open(host, self.at.level, self.at.pos)?;
        let (id, amount) = [(DEUTERIUM, s.deuterium), (TRITIUM, s.tritium), (FUEL, s.fuel), (STEAM, s.steam)][tank.min(3)];
        (amount > 0).then(|| ChemicalStack { id: id.into(), amount })
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: &str, amount: u64) -> u64 {
        let level = self.at.level;
        if is_output(&*host, level, self.at.pos) {
            return 0;
        }
        let Some((_, be, mut s)) = open(host, level, self.at.pos) else { return 0 };
        let tank = match chemical {
            DEUTERIUM => &mut s.deuterium,
            TRITIUM => &mut s.tritium,
            FUEL => &mut s.fuel,
            _ => return 0,
        };
        let went = amount.min(FUEL_CAPACITY.saturating_sub(*tank));
        *tank += went;
        if went > 0 && save(host, be, &s) { went } else { 0 }
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let level = self.at.level;
        if !is_output(&*host, level, self.at.pos) || chemical.is_some_and(|c| c != STEAM) {
            return None;
        }
        let (_, be, mut s) = open(host, level, self.at.pos)?;
        let came = amount.min(s.steam);
        if came == 0 {
            return None;
        }
        s.steam -= came;
        save(host, be, &s).then(|| ChemicalStack { id: STEAM.into(), amount: came })
    }
}

/// Output ports give energy.
/// A port's heat (`FusionReactorMultiblockData.heatCapacitor`): the casing, so a heat holder
/// outside can push heat in or draw it out, as Mekanism's ports offer the reactor's capacitor.
struct CaseHeat {
    at: BlockSide,
}

impl crate::heat::HeatHandler for CaseHeat {
    fn temperature(&self, host: &mut dyn ServerHost) -> f64 {
        let level = self.at.level;
        let Some((reactor, _, s)) = open(host, level, self.at.pos) else { return crate::heat::AMBIENT };
        s.case.unwrap_or_else(|| ambient(&*host, level, &reactor))
    }
    fn heat_capacity(&self, _: &mut dyn ServerHost) -> f64 {
        CASE_HEAT_CAPACITY
    }
    fn inverse_conduction(&self, _: &mut dyn ServerHost) -> f64 {
        1.0 / CASING_CONDUCTIVITY
    }
    fn handle_heat(&self, host: &mut dyn ServerHost, _: &Transaction, amount: f64) -> bool {
        let level = self.at.level;
        let Some((reactor, be, mut s)) = open(host, level, self.at.pos) else { return false };
        let t = s.case.unwrap_or_else(|| ambient(&*host, level, &reactor));
        s.case = Some((t + amount / CASE_HEAT_CAPACITY).max(0.0));
        save(host, be, &s)
    }
}

struct Power {
    at: BlockSide,
}

impl EnergyHandler for Power {
    fn amount(&self, host: &mut dyn ServerHost) -> u32 {
        open(host, self.at.level, self.at.pos).map_or(0, |(_, _, s)| s.energy.min(u64::from(u32::MAX)) as u32)
    }
    fn capacity(&self, _: &mut dyn ServerHost) -> u32 {
        ENERGY_CAPACITY as u32
    }
    fn insert(&self, _: &mut dyn ServerHost, _: &Transaction, _: u32) -> u32 {
        0
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, amount: u32) -> u32 {
        if !is_output(&*host, self.at.level, self.at.pos) {
            return 0;
        }
        let Some((_, be, mut s)) = open(host, self.at.level, self.at.pos) else { return 0 };
        let came = u64::from(amount).min(s.energy);
        if came == 0 {
            return 0;
        }
        s.energy -= came;
        if save(host, be, &s) { came as u32 } else { 0 }
    }
}

struct ReactorBlock;

/// The plasma temperature the controller sends, and its unit (`RenderFusionReactor.SCALE`).
const SHOWN: &str = "plasma_shown";
const PLASMA_SCALE: f64 = 100_000_000.0;

/// `RenderFusionReactor.submit`: each core's colour (`EnumColor` red, pink, orange), scale at
/// `temp` (hundreds of millions of kelvin) and the multipliers and shifts of its two turns.
pub fn plasma_parts(temp: f32) -> [(u32, f32, f32, f32, f32, f32); 3] {
    let sin = |degrees: f32| (degrees % 360.0).to_radians().sin();
    // Mekanism's own 3.14, not pi.
    let k = 314.0 / 100.0;
    [
        (0xFF_FF_38_3C, 1.0 + 0.7 * sin(k * temp + 135.0), -6.0, -7.0, 0.0, 36.0),
        (0xFF_D5_5E_CB, 1.0 + 0.8 * sin(3.0 * temp), 4.0, 4.0, 0.0, 36.0),
        (0xFF_FF_A1_60, 1.0 - 0.9 * sin(4.0 * temp + 90.0), 5.0, -3.0, -35.0, 106.0),
    ]
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for ReactorBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        // Only the controller has a screen (`withGui` on `FUSION_REACTOR_CONTROLLER`): any item
        // opens it, as an empty hand does.
        if KEYS.get().is_some_and(|k| level.block(&*host, event.click.pos) == Some(k.controller)) {
            return Some(InteractionResult::TryWithEmptyHand);
        }
        None
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        click(host, player, event.click.pos)
    }
}

/// A creative player's click on a focus matrix heats the plasma to burn
/// (`TileEntityLaserFocusMatrix.onRightClick`); any other click says the reactor's state.
fn click(host: &mut dyn ServerHost, player: mod_api::PlayerRef, pos: [i32; 3]) -> Option<InteractionResult> {
    let level = player.level(&*host)?;
    let keys = KEYS.get()?;
    if level.block(&*host, pos) == Some(keys.matrix) && player.is_creative(&*host) == Some(true) {
        let (_, be, mut s) = open(host, level, pos)?;
        s.plasma = Some(f64::from(s.rate) * ENERGY_PER_FUEL + BURN_TEMP);
        save(host, be, &s);
        return Some(InteractionResult::Success);
    }
    // The controller opens its screen, formed or not; the other blocks have none.
    if level.block(&*host, pos) == Some(keys.controller) { None } else { Some(InteractionResult::Pass) }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for ReactorBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        // Every part fills its screen's data while someone looks; the controller runs the reactor.
        event.ticks = true;
    }

    /// The controller runs the reactor through its own tick data.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let Some(keys) = KEYS.get() else { return };
        let block = level.block(&*host, pos);
        if block == Some(keys.adapter) {
            adapter_tick(host, level, pos, event);
            return;
        }
        if crate::mb_screen::viewed(host.dimension(), pos) || crate::mb_page::viewed(host.dimension(), pos) {
            show(host, level, pos, event);
        }
        if block != Some(keys.controller) {
            return;
        }
        let Some(reactor) = reactor_at(&*host, level, pos) else {
            if level.block_property(&*host, pos, "active").as_deref() == Some("true") {
                host.set_block_property(pos, "active", "false");
            }
            return;
        };
        let mut s = State::read(&event.entity.nbt);
        let before = s.clone();
        let air = ambient(&*host, level, &reactor);
        // The reactor slot (85,39): a full hohlraum there lights the plasma. One put in by a
        // click before the slot existed moves into it.
        if event.entity.items.is_empty() {
            event.entity.items.push(None);
        }
        if event.entity.items[0].is_none()
            && let Some(held) = s.hohlraum
            && !event.entity.nbt.contains_key(&"hohlraum_slot".into())
        {
            let mut stack = ItemStack::of(keys.hohlraum);
            let _ = stack.set(&Contents, held);
            event.entity.items[0] = Some(stack);
        }
        if let std::collections::btree_map::Entry::Vacant(e) = event.entity.nbt.entry("hohlraum_slot".into()) {
            e.insert(Tag::Byte(1));
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        s.hohlraum = event.entity.items[0].as_ref().filter(|i| i.item() == keys.hohlraum).map(hohlraum_fuel).filter(|f| *f >= HOHLRAUM_CAPACITY);
        let held_before = s.hohlraum.is_some();
        // Every port's outside neighbour that holds heat (`updateEjectors`' heat handlers,
        // `TileEntityMultiblock.getAdjacent`): the casing passes it heat as any heat holder.
        let mut handlers = Vec::new();
        let mut sinks = Vec::new();
        for x in reactor.min[0]..=reactor.max[0] {
            for y in reactor.min[1]..=reactor.max[1] {
                for z in reactor.min[2]..=reactor.max[2] {
                    let p = [x, y, z];
                    let Some(side) = reactor.side(p) else { continue };
                    if level.block(&*host, p) != Some(keys.port) {
                        continue;
                    }
                    let Some(cap) = level.capability(host, &crate::heat::HEAT, crate::transfer::offset(p, side), Some(side.opposite())) else { continue };
                    sinks.push(crate::heat::Sink { temperature: cap.temperature(host), capacity: cap.heat_capacity(host), inverse_conduction: cap.inverse_conduction(host) });
                    handlers.push(cap);
                }
            }
        }
        let mut given = Vec::new();
        let mut before_air = 0.0;
        let steam_before = s.steam;
        s.run_with(air, |case| {
            let spec = crate::heat::Spec { capacity: CASE_HEAT_CAPACITY, inverse_conduction: 1.0 / CASING_CONDUCTIVITY, inverse_insulation: CASE_INVERSE_INSULATION };
            let mut c = crate::heat::Capacitor { heat: *case * CASE_HEAT_CAPACITY, spec };
            for sink in &sinks {
                let heat = crate::heat::to_neighbour(&c, sink);
                c.handle(-heat);
                given.push(heat);
            }
            *case = c.temperature();
            before_air = *case;
        });
        // `vaporiseHohlraum` emptied the slot.
        if held_before && s.hohlraum.is_none() {
            event.entity.items[0] = None;
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        // `lastTransferLoss`, `lastEnvironmentLoss` for the heat tab.
        // `simulateAdjacent` plus what boiled the water (`lostToWater`).
        let boiled = s.steam.saturating_sub(steam_before) as f64;
        let transfer = (given.iter().sum::<f64>() + boiled * water_enthalpy() / STEAM_EFFICIENCY) / CASE_HEAT_CAPACITY;
        let dissipated = CASING_CONDUCTIVITY * (before_air - air) / CASE_HEAT_CAPACITY;
        for (k, v) in [("transfer", transfer), ("dissipated", dissipated)] {
            if crate::heat::double(&event.entity.nbt, k).is_none_or(|old| (old - v).abs() > 1e-4) {
                crate::heat::put_double(&mut event.entity.nbt, k, v);
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
        for (cap, heat) in handlers.iter().zip(given) {
            if heat > crate::heat::EPSILON {
                let _: Result<bool, ()> = host.transaction(|h, tx| Ok(cap.handle_heat(h, tx, heat)));
            }
        }
        // Output ports push steam and energy out of their faces.
        let ports: Vec<([i32; 3], Direction)> = (reactor.min[0]..=reactor.max[0])
            .flat_map(|x| (reactor.min[1]..=reactor.max[1]).flat_map(move |y| (reactor.min[2]..=reactor.max[2]).map(move |z| [x, y, z])))
            .filter_map(|p| Some((p, reactor.side(p)?)))
            .filter(|(p, _)| level.block(&*host, *p) == Some(keys.port) && is_output(&*host, level, *p))
            .collect();
        for (p, side) in &ports {
            if s.steam > 0 {
                let mut tank = crate::chemical::ChemicalTank::new(s.steam);
                tank.insert(STEAM, s.steam, false);
                crate::transfer::emit_chemical(host, level, *p, &[*side], &mut tank, s.steam);
                s.steam = tank.amount;
            }
            if s.energy > 0 {
                let left = s.energy.min(i64::MAX as u64) as i64;
                let moved = crate::power::push(host, level, *p, &[*side], left, left);
                s.energy -= moved.max(0) as u64;
            }
        }
        // `kill`: a burning reactor hurts everything inside it, items included, every tick.
        if s.burning {
            let (a, b) = (reactor.min, reactor.max);
            let min = [f64::from(a[0] + 1), f64::from(a[1] + 1), f64::from(a[2] + 1)];
            let max = [f64::from(b[0]), f64::from(b[1]), f64::from(b[2])];
            for e in level.entities_in(&*host, min, max).unwrap_or_default() {
                let _ = e.hurt(host, "mekanismgenerators:fusion", 50_000.0, None, None);
            }
        }
        // What the controller's clients draw (`RenderFusionReactor`): the plasma in hundreds of
        // millions of kelvin while it burns, sent when it moves by one.
        let shown = if s.burning { (s.plasma.unwrap_or(0.0) / PLASMA_SCALE).round() as i32 } else { -1 };
        if !matches!(event.entity.nbt.get(&SHOWN.into()), Some(Tag::Int(v)) if *v == shown) {
            event.entity.nbt.insert(SHOWN.into(), Tag::Int(shown));
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        let lit = if s.burning { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").as_deref() != Some(lit) {
            host.set_block_property(pos, "active", lit);
        }
        if s != before {
            for (k, v) in s.write().iter() {
                event.entity.nbt.insert(k.clone(), v.clone());
            }
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let mut tag = Compound::new();
        if let Some(v) = event.entity.nbt.get(&SHOWN.into()) {
            tag.insert(SHOWN.into(), v.clone());
        }
        Some(tag)
    }

    /// The burning plasma (`RenderFusionReactor`): three energy cores, red, magenta and orange,
    /// spinning about the middle of the reactor and swelling with its temperature.
    fn block_entity_submit(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        let temp = match event.entity.nbt.get(&SHOWN.into()) {
            Some(Tag::Int(v)) if *v >= 0 => *v as f32,
            _ => return,
        };
        let Some(core) = crate::visuals::core_model() else { return };
        let draw = &mut *event.draw;
        let t = draw.animation_time() as f32;
        draw.push();
        draw.translate([0.5, -1.5, 0.5]);
        for (argb, scale, m1, m2, s1, s2) in plasma_parts(temp) {
            draw.push();
            draw.scale([scale; 3]);
            draw.rotate_about([0.0, 1.0, 0.0], t * m1 + s1, [0.0; 3]);
            let r = std::f32::consts::FRAC_1_SQRT_2;
            draw.rotate_about([0.0, r, r], t * m2 + s2, [0.0; 3]);
            let _ = draw.terrain_model_colored(core, mod_api::TerrainModelOptions::default(), argb);
            draw.pop();
        }
        draw.pop();
    }

    fn block_entity_render_bounding_box(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntityRenderBoundingBoxEvent<'_>) {
        if event.entity.nbt.contains_key(&SHOWN.into()) {
            *event.bounds = [-2.0, -4.0, -2.0, 3.0, 1.0, 3.0];
        }
    }

    /// The adapter's screen: 0 toggles active cooling, 10 to 13 pick its redstone mode. The
    /// reactor's injection rate is typed on its fuel page ([`set_injection`]).
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let Some(keys) = KEYS.get() else { return };
        if level.block(&*host, event.context.pos) != Some(keys.adapter) {
            // `GuiFusionReactorTab`: the heat, fuel and stats screens.
            crate::mb_page::press(host, event.context.player, event.context.pos, event.context.id);
            return;
        }
        let mut fields = (*event.entity).clone();
        let mut a = Adapter::read(&fields.nbt);
        match event.context.id {
            0 => a.active_cooled = !a.active_cooled,
            id @ 10..=13 => a.logic = (id - 10) as usize,
            _ => return,
        }
        a.write(&mut fields.nbt);
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, event: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        if event.block == ADAPTER {
            return Some(mod_api::Screen { width: WIDTH, height: 232.0, slots: Vec::new(), inventory_y: 149.0, inventory_x: 17.0, own_background: true, own_labels: true, ..Default::default() });
        }
        // `GuiFusionReactorController`: 186 wide, the reactor slot, the inventory 5 to the right.
        Some(mod_api::Screen {
            width: C_WIDTH,
            height: 166.0,
            slots: crate::machine::screen_slots(vec![Some(REACTOR_SLOT)]),
            inventory_y: 84.0,
            inventory_x: 13.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if event.block == ADAPTER {
            if crate::mb_screen::inside(event.at, COOLING) {
                return Some(0);
            }
            return (0..4).find(|i| crate::mb_screen::inside(event.at, mode_button(*i))).map(|i| 10 + i as i32);
        }
        page_click(event.at, event.data, 0)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        if event.block == ADAPTER {
            if crate::mb_screen::inside(event.at, COOLING) {
                event.lines.push(tr("reactor.mekanismgenerators.logic.toggle_cooling", &[]));
            }
            for (i, mode) in LOGIC.iter().enumerate() {
                if crate::mb_screen::inside(event.at, mode_button(i)) {
                    event.lines.push(host.translate(&format!("description.mekanismgenerators.reactor.logic.{mode}")).unwrap_or_default());
                }
            }
            return;
        }
        page_tooltip(host, event.at, event.data, &mut *event.lines, 0);
        if event.lines.is_empty() {
            crate::gui::screen_tooltip(host, event);
        }
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        if event.block == ADAPTER {
            draw_adapter(host, event);
            return;
        }
        crate::gui::background(&mut *event.draw, event.origin, [C_WIDTH, 166.0], &[Some(REACTOR_SLOT)], |_| crate::gui::SlotKind::Normal, [13.0, 84.0]);
        page_draw(host, &mut *event.draw, event.origin, event.data, 0);
    }
}

const ADAPTER: &str = "mekanismgenerators:fusion_reactor_logic_adapter";
/// The logic adapter's screen width.
const WIDTH: f32 = 196.0;
/// Menu data: burning, injection rate, plasma and case temperature, energy, passive
/// generation, last burned (four slots each), the hohlraum's fuel (-1 for none), five tanks,
/// then formed, heat passed on and lost to the air (ten-thousandths of a kelvin, two each) and
/// the controller's position (six, for the injection rate field).
pub const DATA: usize = EXTRA + 11;
const EXTRA: usize = 23 + 5 * crate::mb_screen::TANK;

/// `UnitDisplayUtils.getTemperatureDisplay` in kelvin: an SI prefix, two decimals cut, no
/// space ("100MK").
pub fn si_kelvin(t: f64) -> String {
    const PREFIXES: [(&str, f64); 14] = [
        ("f", 1e-15), ("p", 1e-12), ("n", 1e-9), ("µ", 1e-6), ("m", 1e-3), ("", 1.0), ("k", 1e3),
        ("M", 1e6), ("G", 1e9), ("T", 1e12), ("P", 1e15), ("E", 1e18), ("Z", 1e21), ("Y", 1e24),
    ];
    if t == 0.0 {
        return "0K".to_owned();
    }
    let a = t.abs();
    let i = (0..PREFIXES.len()).find(|&i| (i == 0 && a < PREFIXES[0].1) || i + 1 >= PREFIXES.len() || (a >= PREFIXES[i].1 && a < PREFIXES[i + 1].1)).unwrap_or(PREFIXES.len() - 1);
    let (symbol, scale) = PREFIXES[i];
    let rounded = ((t / scale) * 100.0).trunc() / 100.0;
    let mut text = format!("{rounded}");
    if let Some(stripped) = text.strip_suffix(".0") {
        text = stripped.to_owned();
    }
    format!("{text}{symbol}K")
}

pub struct Shown {
    pub burning: bool,
    pub rate: u32,
    pub plasma: f64,
    pub case: f64,
    pub energy: u64,
    pub passive: u64,
    pub last_burned: u64,
    pub tanks: Vec<crate::mb_screen::Tank>,
    pub formed: bool,
    pub transfer: f64,
    pub dissipated: f64,
    pub pos: [i32; 3],
}

impl Shown {
    pub fn read(d: &[i32]) -> Option<Self> {
        if d.len() < DATA {
            return None;
        }
        let w = |i: usize| crate::mb_screen::join64(&d[i..i + 4]);
        let t = crate::mb_screen::TANK;
        let tanks = (0..5).map(|k| crate::mb_screen::Tank::read(&d[23 + k * t..23 + (k + 1) * t])).collect::<Option<Vec<_>>>()?;
        Some(Shown {
            burning: d[0] != 0,
            rate: d[1].max(0) as u32,
            plasma: w(2) as f64,
            case: w(6) as f64,
            energy: w(10),
            passive: w(14),
            last_burned: w(18),
            tanks,
            formed: d[EXTRA] != 0,
            transfer: crate::machine::join_data(d[EXTRA + 1], d[EXTRA + 2]) as f64 / 10_000.0,
            dissipated: crate::machine::join_data(d[EXTRA + 3], d[EXTRA + 4]) as f64 / 10_000.0,
            pos: std::array::from_fn(|i| crate::machine::join_data(d[EXTRA + 5 + 2 * i], d[EXTRA + 6 + 2 * i]) as u32 as i32),
        })
    }
}

/// The reactor screen's data for `s` with the air at `air`.
pub fn values(s: &State, air: f64) -> Vec<i32> {
    let mut v = vec![i32::from(s.burning), s.rate as i32];
    for x in [s.plasma.unwrap_or(air).max(0.0) as u64, s.case.unwrap_or(air).max(0.0) as u64, s.energy, s.passive, s.last_burned] {
        v.extend(crate::mb_screen::split64(x));
    }
    v.push(s.hohlraum.map_or(-1, |h| h.min(0x7FFF) as i32));
    let tank = |kind: i32, id: &str, amount: u64, capacity: u64| crate::mb_screen::Tank {
        kind: if amount > 0 { kind } else { 0 },
        amount,
        capacity,
        tint: if kind == 1 { crate::chem_machines::fluid_tint(id) } else { crate::chemical::tint(id) },
        id: id.to_owned(),
    };
    for t in [
        tank(2, DEUTERIUM, s.deuterium, FUEL_CAPACITY),
        tank(2, TRITIUM, s.tritium, FUEL_CAPACITY),
        tank(2, FUEL, s.fuel, FUEL_CAPACITY),
        tank(1, WATER, s.water, s.water_capacity()),
        tank(2, STEAM, s.steam, s.steam_capacity()),
    ] {
        v.extend(t.write());
    }
    v
}

/// The controller's screen data while someone looks: the reactor's, or zeros but its position
/// while it isn't formed.
fn show(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], event: &mut BlockEntityTickEvent<'_>) {
    let reactor = reactor_at(&*host, level, pos).filter(|r| controller(r) == pos);
    if reactor.is_none() {
        crate::mb_page::close(host, pos);
    }
    let mut v = match &reactor {
        Some(r) => values(&State::read(&event.entity.nbt), ambient(&*host, level, r)),
        None => vec![0; EXTRA],
    };
    v.resize(EXTRA, 0);
    v.push(i32::from(reactor.is_some()));
    for k in ["transfer", "dissipated"] {
        let x = crate::heat::double(&event.entity.nbt, k).unwrap_or(0.0).max(0.0);
        v.extend(crate::machine::split_data((x * 10_000.0).round().min(i64::MAX as f64) as i64));
    }
    for c in pos {
        v.extend(crate::machine::split_data(i64::from(c as u32)));
    }
    crate::mb_page::update(host, pos, &v);
    put_data(event, &v);
}

fn put_data(event: &mut BlockEntityTickEvent<'_>, v: &[i32]) {
    if event.entity.data.len() < v.len() {
        event.entity.data.resize(v.len(), 0);
    }
    if event.entity.data[..v.len()] != *v {
        event.entity.data[..v.len()].copy_from_slice(v);
        *event.reply = mod_api::BlockEntityTickReply::Changed;
    }
}

// ------------------------------------------------------------------ logic adapter

/// `FusionReactorLogic`, in Mekanism's order.
pub const LOGIC: [&str; 4] = ["disabled", "ready", "capacity", "depleted"];
const COOLING: [f32; 4] = [26.0, 19.0, 11.0, 11.0];

fn mode_button(i: usize) -> [f32; 4] {
    [27.0, 32.0 + 22.0 * i as f32, 128.0, 20.0]
}

/// A logic adapter's settings (`TileEntityFusionReactorLogicAdapter`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Adapter {
    pub logic: usize,
    pub active_cooled: bool,
}

impl Adapter {
    pub fn read(nbt: &Compound) -> Self {
        let logic = match nbt.get(&"logic".into()) {
            Some(Tag::String(m)) => LOGIC.iter().position(|l| *l == m.to_string_lossy()).unwrap_or(0),
            _ => 0,
        };
        Adapter { logic, active_cooled: matches!(nbt.get(&"active_cooled".into()), Some(Tag::Byte(1))) }
    }

    pub fn write(&self, nbt: &mut Compound) {
        nbt.insert("logic".into(), Tag::String(LOGIC[self.logic.min(3)].into()));
        nbt.insert("active_cooled".into(), Tag::Byte(i8::from(self.active_cooled)));
    }

    /// `checkMode`: whether it gives a signal for a reactor in state `s`.
    pub fn outputting(&self, s: &State, air: f64) -> bool {
        let plasma = s.plasma.unwrap_or(air);
        match LOGIC[self.logic.min(3)] {
            "ready" => plasma >= ignition_temperature(self.active_cooled),
            "capacity" => plasma >= max_plasma_temperature(s, self.active_cooled),
            "depleted" => {
                let portion = u64::from(s.rate / 2);
                s.fuel == 0 && (portion == 0 || s.deuterium < portion || s.tritium < portion)
            }
            _ => false,
        }
    }
}

/// `getIgnitionTemperature`: water cooled when `active`.
pub fn ignition_temperature(active: bool) -> f64 {
    let k = if active { WATER_HEATING_RATIO } else { 0.0 };
    let c = PLASMA_CASE_CONDUCTIVITY + k + CASING_CONDUCTIVITY;
    BURN_TEMP * ENERGY_PER_FUEL * c / (ENERGY_PER_FUEL * c - PLASMA_CASE_CONDUCTIVITY * (k + CASING_CONDUCTIVITY))
}

/// `getMinInjectionRate`: the least even rate that keeps the plasma burning.
pub fn min_injection(active: bool) -> u32 {
    let k = if active { WATER_HEATING_RATIO } else { 0.0 };
    let c = k + CASING_CONDUCTIVITY;
    let a_min = BURN_TEMP * PLASMA_CASE_CONDUCTIVITY * c / (ENERGY_PER_FUEL * (PLASMA_CASE_CONDUCTIVITY + c) - PLASMA_CASE_CONDUCTIVITY * c);
    2 * (a_min / 2.0).ceil() as u32
}

/// `getMaxCasingTemperature`.
pub fn max_casing(rate: u32, last_burned: u64, active: bool) -> f64 {
    let k = if active { WATER_HEATING_RATIO } else { 0.0 };
    ENERGY_PER_FUEL * u64::from(rate).max(last_burned) as f64 / (k + CASING_CONDUCTIVITY)
}

/// `calculatePassiveGen` of the casing at `casing` kelvin in air at `ambient`.
pub fn passive_of(casing: f64, ambient: f64) -> u64 {
    (CASING_CONDUCTIVITY * (casing - ambient) * THERMOCOUPLE_EFFICIENCY / AIR_COOL_MAX * MAX_PASSIVE_GEN).max(0.0) as u64
}

/// `getSteamPerTick(false)`: the steam a water-cooled casing at `casing` kelvin makes.
pub fn steam_per_tick(casing: f64) -> u64 {
    (STEAM_EFFICIENCY * WATER_HEATING_RATIO * casing / water_enthalpy()).clamp(0.0, f64::from(i32::MAX)) as u64
}

/// `getMaxPlasmaTemperature`.
pub fn max_plasma_temperature(s: &State, active: bool) -> f64 {
    max_plasma(s.rate, s.last_burned, active)
}

fn max_plasma(rate: u32, last_burned: u64, active: bool) -> f64 {
    let k = if active { WATER_HEATING_RATIO } else { 0.0 };
    let rate = u64::from(rate).max(last_burned) as f64;
    rate * ENERGY_PER_FUEL / PLASMA_CASE_CONDUCTIVITY * (PLASMA_CASE_CONDUCTIVITY + k + CASING_CONDUCTIVITY) / (k + CASING_CONDUCTIVITY)
}

/// Which adapters give a signal, and out of which side, by dimension.
type Signals = std::collections::HashMap<String, std::collections::HashMap<[i32; 3], Direction>>;
static SIGNALS: std::sync::Mutex<Option<Signals>> = std::sync::Mutex::new(None);

fn signal_side(dimension: &str, pos: [i32; 3]) -> Option<Direction> {
    SIGNALS.lock().unwrap().as_ref()?.get(dimension)?.get(&pos).copied()
}

fn adapter_tick(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], event: &mut BlockEntityTickEvent<'_>) {
    let a = Adapter::read(&event.entity.nbt);
    let found = reactor_at(&*host, level, pos).and_then(|r| {
        let s = State::read(&host.block_entity(level, controller(&r))?.data(&*host).unwrap_or_default());
        Some((r, s))
    });
    let out = found.as_ref().and_then(|(r, s)| a.outputting(s, ambient(&*host, level, r)).then(|| r.side(pos)).flatten());
    let dimension = host.dimension().to_owned();
    let changed = {
        let mut guard = SIGNALS.lock().unwrap();
        let map = guard.get_or_insert_with(Default::default).entry(dimension.clone()).or_default();
        let before = map.get(&pos).copied();
        match out {
            Some(side) => map.insert(pos, side),
            None => map.remove(&pos),
        };
        before != out
    };
    if changed && let Some(state) = level.block_state(&*host, pos) {
        let _ = level.update_neighbors(host, pos, state, mod_api::NeighbourUpdate::Neighbours);
        if let Some(side) = out.or(found.as_ref().and_then(|(r, _)| r.side(pos))) {
            let n = side.normal();
            let _ = level.update_neighbors(host, [pos[0] + n[0], pos[1] + n[1], pos[2] + n[2]], state, mod_api::NeighbourUpdate::Neighbours);
        }
    }
    if crate::mb_screen::viewed(&dimension, pos) {
        put_data(event, &[a.logic as i32, i32::from(a.active_cooled), i32::from(out.is_some())]);
    }
}

fn draw_adapter(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
    let d = event.data;
    if d.len() < 3 {
        return;
    }
    let [ox, oy] = event.origin;
    crate::gui::background(&mut *event.draw, event.origin, [WIDTH, 232.0], &[], |_| crate::gui::SlotKind::Normal, [17.0, 149.0]);
    let draw = &mut *event.draw;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let logic = (d[0].max(0) as usize).min(3);
    let cooled = d[1] != 0;
    // `GuiFusionReactorLogicAdapter.renderTitleText`; Mekanism's adapter shows no inventory, this
    // one does, so it gets its label.
    crate::gui::title(draw, [ox, oy], &tr("block.mekanismgenerators.fusion_reactor_logic_adapter", &[]), [0.0, WIDTH], 6.0);
    crate::gui::inventory_label(draw, [ox, oy], &tr("container.inventory", &[]), [17.0, 149.0 - 11.0]);
    let c = at(COOLING);
    draw.fill(c, 0xFF_37_37_37);
    draw.fill([c[0] + 1.0, c[1] + 1.0, c[2] - 2.0, c[3] - 2.0], if cooled { 0xFF_3C_FE_9A } else { 0xFF_8B_8B_8B });
    let on = tr(if cooled { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[]);
    draw.text_scaled(&tr("reactor.mekanismgenerators.logic.active_cooling", &[&on]), [ox + 40.0, oy + 21.0], 0xFF_40_40_40, false, 0.75);
    for (i, mode) in LOGIC.iter().enumerate() {
        let r = at(mode_button(i));
        draw.fill(r, 0xFF_37_37_37);
        draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], if i == logic { 0xFF_5A_A0_5A } else { 0xFF_C6_C6_C6 });
        draw.text_scaled(&tr(&format!("reactor.mekanismgenerators.logic.{mode}"), &[]), [r[0] + 6.0, r[1] + 6.0], 0xFF_20_20_20, false, 0.8);
    }
    let mode = tr(&format!("reactor.mekanismgenerators.logic.{}", LOGIC[logic]), &[]);
    draw.text_scaled(&tr("reactor.mekanismgenerators.logic.redstone_output_mode", &[&mode]), [ox + 8.0, oy + 123.0], 0xFF_40_40_40, false, 0.75);
    let status = tr(if d[2] != 0 { "reactor.mekanismgenerators.logic.outputting" } else { "chemical_mode.mekanism.idle" }, &[]);
    draw.text_scaled(&tr("status.mekanism.format", &[&status]), [ox + 8.0, oy + 136.0], 0xFF_40_40_40, false, 0.75);
}

/// The adapter's redstone: a full signal out of the reactor while its mode holds
/// (`getRedstoneLevel`: only toward a block outside the reactor).
struct AdapterSignal;

#[mod_api::horizon_part]
impl mod_api::BlockPart for AdapterSignal {
    fn is_signal_source(&self, _: &dyn mod_api::LevelHost, event: &mut mod_api::IsSignalSourceEvent) {
        event.source = true;
    }

    fn block_signal(&self, _: &dyn mod_api::LevelHost, event: &mut mod_api::BlockSignalEvent) {
        let p = event.pos;
        if signal_side(&event.dimension.key().to_string(), [p.x, p.y, p.z]) == Some(event.face.opposite()) {
            event.signal = 15;
        }
    }
}

/// A sneaking configurator click in a configurating mode: switches a port between input and
/// output (`TileEntityFusionReactorPort.onSneakRightClick`), or steps the controller's
/// injection rate by 2 up to 98 and back to 0 (Mekanism sets it in the reactor's screen).
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let keys = KEYS.get()?;
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    if player.entity().is_shift_key_down(&*host) != Some(true) {
        return None;
    }
    let block = level.block(&*host, pos)?;
    let json = if block == keys.port {
        let output = is_output(&*host, level, pos);
        host.set_block_property(pos, "active", if output { "false" } else { "true" });
        let (key, color) = if output { ("boolean.mekanism.input", "#75FF89") } else { ("boolean.mekanism.output", "#FF383C") };
        format!("{{\"translate\":\"reactor.mekanismgenerators.configurator.port_eject\",\"color\":\"gray\",\"with\":[{{\"translate\":\"{key}\",\"color\":\"{color}\"}}]}}")
    } else if block == keys.controller {
        let (_, be, mut s) = open(host, level, pos)?;
        let next = if s.rate >= MAX_RATE { 0 } else { s.rate + 2 };
        s.set_rate(next);
        save(host, be, &s).then_some(())?;
        format!("{{\"translate\":\"reactor.mekanismgenerators.fuel.injection_rate\",\"color\":\"gray\",\"with\":[\"{next}\"]}}")
    } else {
        return None;
    };
    crate::configurator::actionbar(host, player, &json);
    Some(InteractionResult::Success)
}

/// The component Mekanism keeps item chemicals in.
pub const COMPONENT: &str = "mekanism:chemicals";

/// The D-T fuel a hohlraum holds, in Mekanism's `mekanism:chemicals` component.
struct Contents;
impl mod_api::Component for Contents {
    type Value = u64;
    fn id(&self) -> &str {
        COMPONENT
    }
    fn decode(&self, value: &Tag) -> Option<u64> {
        let Tag::List(list) = value else { return None };
        list.iter().find_map(|t| match t {
            Tag::Compound(c) => match (c.get(&"id".into()), c.get(&"amount".into())) {
                (Some(Tag::String(id)), Some(Tag::Long(a))) if id.to_string_lossy() == FUEL => Some((*a).max(0) as u64),
                _ => None,
            },
            _ => None,
        })
    }
    fn encode(&self, value: u64) -> Tag {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(FUEL.into()));
        c.insert("amount".into(), Tag::Long(value as i64));
        Tag::List(if value > 0 { vec![Tag::Compound(c)] } else { Vec::new() })
    }
}

pub fn hohlraum_fuel(stack: &ItemStack) -> u64 {
    stack.get(&Contents).unwrap_or(0)
}

struct Hohlraum;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Hohlraum {
    /// On a block that gives D-T fuel it fills (on the controller it opens the screen, where
    /// the reactor slot takes it).
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let keys = KEYS.get()?;
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let stack = event.stack.clone();
        let held = hohlraum_fuel(&stack);
        let slot = match event.hand {
            mod_api::Hand::Main => player.selected_slot(&*host)? as u32,
            _ => 40,
        };
        if level.block(&*host, event.pos) == Some(keys.controller) {
            return None;
        }
        let room = HOHLRAUM_CAPACITY.saturating_sub(held);
        if room == 0 {
            return None;
        }
        let side = Direction::ALL.into_iter().find(|d| d.normal() == event.face)?;
        let cap = level.capability(host, &CHEMICAL, event.pos, Some(side))?;
        let got: Result<Option<ChemicalStack>, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, Some(FUEL), room)));
        let came = got.ok().flatten().filter(|c| c.id == FUEL && c.amount > 0)?;
        let mut filled = stack;
        let _ = filled.set(&Contents, held + came.amount);
        let _ = player.set_inventory_slot(host, slot, Some(filled));
        Some(InteractionResult::Success)
    }
}

pub fn register(r: &mut dyn Registrar) {
    let g = |r: &mut dyn Registrar, n: &str| r.block_key(&format!("mekanismgenerators:{n}"));
    let keys = Keys {
        frame: g(r, "fusion_reactor_frame"),
        controller: g(r, "fusion_reactor_controller"),
        port: g(r, "fusion_reactor_port"),
        adapter: g(r, "fusion_reactor_logic_adapter"),
        matrix: g(r, "laser_focus_matrix"),
        glass: [g(r, "reactor_glass"), r.block_key("mekanism:structural_glass")],
        air: [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")],
        hohlraum: r.item_key("mekanismgenerators:hohlraum"),
    };
    r.item_part(keys.hohlraum, Hohlraum);
    r.menu_part(ID, ReactorSlot);
    r.block_part(keys.adapter, AdapterSignal);
    let _ = KEYS.set(keys);
    for name in ["fusion_reactor_controller", "fusion_reactor_frame", "fusion_reactor_port", "fusion_reactor_logic_adapter", "laser_focus_matrix"] {
        let id = format!("mekanismgenerators:{name}");
        let block = r.block_key(&id);
        // The controller's menu holds the reactor slot; the adapter's one slot is left out of its
        // screen. The other blocks have no screen (`withGui` only on these two).
        match name {
            "fusion_reactor_controller" => r.block_container(&block, mod_api::ModContainer { slots: 1, menu: Some(ID.to_owned()), ..Default::default() }),
            "fusion_reactor_logic_adapter" => r.block_container(&block, mod_api::ModContainer { slots: 1, menu: Some(ADAPTER.to_owned()), ..Default::default() }),
            _ => {}
        }
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id.as_str()]).build();
        crate::machine_sound::attach(r, &kind, &id);
        r.block_entity_part(&kind, ReactorBlock).expect("mekanism fusion type");
        crate::config::ber_range(r, &kind);
        if name == "fusion_reactor_port" {
            r.block_entity_capability_offer(&FLUIDS, &kind, crate::transfer::always(|at| Box::new(Water { at }) as Box<dyn ResourceHandler<FluidResource>>));
            r.block_entity_capability_offer(&CHEMICAL, &kind, crate::transfer::always(|at| Box::new(Chemicals { at }) as Box<dyn ChemicalHandler>));
            r.block_entity_capability_offer(&ENERGY, &kind, crate::transfer::always(|at| Box::new(Power { at }) as Box<dyn EnergyHandler>));
            r.block_entity_capability_offer(&crate::heat::HEAT, &kind, crate::transfer::always(|at| Box::new(CaseHeat { at }) as Box<dyn crate::heat::HeatHandler>));
        }
    }
}

// ------------------------------------------------------------------ the controller's screen

/// `GuiFusionReactorController` (page 0) and its info screens (`GuiFusionReactorHeat`, `…Fuel`,
/// `…Stats`: pages 1 to 3, menus of their own in `mb_page.rs`), 186 × 166.
const C_WIDTH: f32 = 186.0;
const REACTOR_SLOT: [f32; 2] = [85.0, 39.0];
/// `FusionReactorTab`: heat, fuel and stats at y 6, 34 and 62 on the left edge.
const PAGE_TABS: [[f32; 4]; 3] = [[-26.0, 6.0, 26.0, 26.0], [-26.0, 34.0, 26.0, 26.0], [-26.0, 62.0, 26.0, 26.0]];
const PAGE_ICONS: [&str; 3] = ["mekanism:transmission/heat", "mekanismgenerators:button/fuel", "mekanism:button/stats"];
const PAGE_TIPS: [&str; 3] = ["reactor.mekanismgenerators.heat", "reactor.mekanismgenerators.fuel", "reactor.mekanismgenerators.stats"];
const BACK: [f32; 4] = [6.0, 6.0, 14.0, 14.0];
/// Heat page: plasma and case number gauges, water, steam and energy gauges.
const PLASMA_GAUGE: [f32; 4] = [12.0, 50.0, 18.0, 60.0];
const CASE_GAUGE: [f32; 4] = [66.0, 50.0, 18.0, 60.0];
const WATER_GAUGE: [f32; 4] = [120.0, 84.0, 18.0, 30.0];
const STEAM_GAUGE: [f32; 4] = [156.0, 84.0, 18.0, 30.0];
const ENERGY_GAUGE: [f32; 4] = [120.0, 46.0, 18.0, 30.0];
/// Fuel page: deuterium, D-T fuel and tritium, the injection rate field.
const DEUTERIUM_GAUGE: [f32; 4] = [30.0, 64.0, 18.0, 30.0];
const FUEL_GAUGE: [f32; 4] = [84.0, 50.0, 18.0, 60.0];
const TRITIUM_GAUGE: [f32; 4] = [138.0, 64.0, 18.0, 30.0];
const RATE_FIELD: [f32; 4] = [103.0, 115.0, 26.0, 11.0];
/// The fuel screen's menu, and its text field's key.
pub const ID: &str = "mekanismgenerators:fusion_reactor_fuel";

/// The heat, fuel and stats screens.
pub static PAGES: [crate::mb_page::Page; 3] = [
    crate::mb_page::Page {
        id: "mekanismgenerators:fusion_reactor_heat",
        title: "reactor.mekanismgenerators.fusion_reactor",
        size: [C_WIDTH, 166.0],
        draw: |host, draw, origin, data| page_draw(host, draw, origin, data, 1),
        tooltip: |host, at, data, lines| page_tooltip(host, at, data, lines, 1),
        click: |at, data| page_click(at, data, 1),
        formed: is_formed,
    },
    crate::mb_page::Page {
        id: ID,
        title: "reactor.mekanismgenerators.fusion_reactor",
        size: [C_WIDTH, 166.0],
        draw: |host, draw, origin, data| page_draw(host, draw, origin, data, 2),
        tooltip: |host, at, data, lines| page_tooltip(host, at, data, lines, 2),
        click: |at, data| page_click(at, data, 2),
        formed: is_formed,
    },
    crate::mb_page::Page {
        id: "mekanismgenerators:fusion_reactor_stats",
        title: "reactor.mekanismgenerators.fusion_reactor",
        size: [C_WIDTH, 166.0],
        draw: |host, draw, origin, data| page_draw(host, draw, origin, data, 3),
        tooltip: |host, at, data, lines| page_tooltip(host, at, data, lines, 3),
        click: |at, data| page_click(at, data, 3),
        formed: is_formed,
    },
];

/// Whether `pos` is the controller of a formed reactor.
fn is_formed(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    reactor_at(host, level, pos).is_some_and(|r| controller(&r) == pos)
}

/// The tabs a page shows: every page but its own; none on an unformed controller.
fn tabs(page: usize, formed: bool) -> Vec<usize> {
    if !formed { Vec::new() } else { (0..3).filter(|t| *t + 1 != page).collect() }
}

fn page_click(at: [f32; 2], data: &[i32], now: usize) -> Option<i32> {
    if now != 0 && crate::mb_screen::inside(at, BACK) {
        return Some(crate::mb_page::MAIN);
    }
    if now == 2 {
        crate::text_input::set_focus(ID, crate::mb_screen::inside(at, RATE_FIELD));
    }
    let v = Shown::read(data)?;
    let tab = tabs(now, v.formed).into_iter().find(|t| crate::mb_screen::inside(at, PAGE_TABS[*t]))?;
    Some(crate::mb_page::BUTTON + (crate::mb_page::FUSION + tab) as i32)
}

fn page_tooltip(host: &dyn mod_api::ClientHost, at: [f32; 2], data: &[i32], lines: &mut Vec<String>, now: usize) {
    let Some(v) = Shown::read(data) else { return };
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let k = si_kelvin;
    for t in tabs(now, v.formed) {
        if crate::mb_screen::inside(at, PAGE_TABS[t]) {
            lines.push(tr(PAGE_TIPS[t], &[]));
            return;
        }
    }
    if now != 0 && crate::mb_screen::inside(at, BACK) {
        lines.push(tr("gui.mekanism.back", &[]));
        return;
    }
    if v.formed && crate::mb_screen::inside(at, crate::machine_screen::ENERGY_TAB) {
        lines.push(tr("gui.mekanism.storing", &[&crate::mb_screen::joules(v.energy)]));
        lines.push(tr("gui.mekanismgenerators.producing.amount", &[&crate::mb_screen::joules(v.passive)]));
        return;
    }
    if v.formed && crate::mb_screen::inside(at, crate::gui::HEAT_TAB) {
        lines.push(tr("gui.mekanism.transferred_rate", &[&k(v.transfer)]));
        lines.push(tr("gui.mekanism.dissipated", &[&k(v.dissipated)]));
        return;
    }
    let tank = |i: usize| -> String {
        let t = &v.tanks[i];
        if t.kind == 0 { tr("gui.mekanism.empty", &[]) } else { format!("{}: {} mB", t.name(host), crate::mb_screen::format(t.amount)) }
    };
    match now {
        1 => {
            if crate::mb_screen::inside(at, PLASMA_GAUGE) {
                lines.push(tr("reactor.mekanismgenerators.heat.plasma", &[&k(v.plasma)]));
            } else if crate::mb_screen::inside(at, CASE_GAUGE) {
                lines.push(tr("reactor.mekanismgenerators.heat.case", &[&k(v.case)]));
            } else if crate::mb_screen::inside(at, WATER_GAUGE) {
                lines.push(tank(3));
            } else if crate::mb_screen::inside(at, STEAM_GAUGE) {
                lines.push(tank(4));
            } else if crate::mb_screen::inside(at, ENERGY_GAUGE) {
                lines.push(tr("generic.mekanism.fraction", &[&crate::mb_screen::joules(v.energy), &crate::mb_screen::joules(ENERGY_CAPACITY)]));
            }
        }
        2 => {
            for (i, r) in [DEUTERIUM_GAUGE, TRITIUM_GAUGE, FUEL_GAUGE].iter().enumerate() {
                if crate::mb_screen::inside(at, *r) {
                    lines.push(tank(i));
                }
            }
        }
        _ => {}
    }
}

/// Draws page `page` over its panel.
fn page_draw(host: &dyn mod_api::ClientHost, draw: &mut dyn mod_api::DrawContext, [ox, oy]: [f32; 2], data: &[i32], page: usize) {
    let Some(v) = Shown::read(data) else { return };
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let title = tr("reactor.mekanismgenerators.fusion_reactor", &[]);
    let tw = draw.text_width(&title);
    if page == 0 {
        draw.text(&title, [ox + (C_WIDTH - tw) / 2.0, oy + 5.0], crate::gui::TEXT, false);
        draw.text(&tr("container.inventory", &[]), [ox + 13.0, oy + 72.0], crate::gui::TEXT, false);
        if v.formed {
            draw.text(&tr("multiblock.mekanism.formed", &[]), [ox + 13.0, oy + 16.0], crate::gui::TEXT, false);
        }
    } else {
        // `renderTitleTextWithOffset(18)`: centred right of the back button.
        draw.text(&title, [ox + 18.0 + (C_WIDTH - 36.0 - tw) / 2.0, oy + 5.0], crate::gui::TEXT, false);
        crate::mb_screen::button(draw, at(BACK), "", true, crate::gui::TEXT);
        draw.sprite("mekanism:button/back", [0.0, 0.0, 14.0, 14.0], at(BACK), None);
    }
    if !v.formed {
        return;
    }
    let colours = [0xFF_FF_6A_00, 0xFF_DD_DD_00, crate::gui::tab_color::PLAIN];
    for t in tabs(page, true) {
        crate::gui::side_tab(draw, at(PAGE_TABS[t]), true, colours[t], PAGE_ICONS[t]);
    }
    crate::gui::heat_tab(draw, [ox, oy]);
    crate::gui::energy_tab(draw, at(crate::machine_screen::ENERGY_TAB));
    let arrow = |draw: &mut dyn mod_api::DrawContext, x: f32, y: f32, on: bool, left: bool| {
        let kind = if left { "small_left" } else { "small_right" };
        draw.sprite(&format!("mekanism:progress/{kind}/empty"), [0.0, 0.0, 28.0, 8.0], [ox + x, oy + y, 28.0, 8.0], None);
        if on {
            draw.sprite(&format!("mekanism:progress/{kind}/full"), [0.0, 0.0, 28.0, 8.0], [ox + x, oy + y, 28.0, 8.0], None);
        }
    };
    let gauge = |draw: &mut dyn mod_api::DrawContext, r: [f32; 4], t: &crate::mb_screen::Tank| t.gauge(draw, at(r), t.tint | 0xFF_00_00_00);
    match page {
        1 => {
            // `GuiFusionReactorHeat`: lava-filled gauges against the air-cooled max plasma.
            let max = max_plasma(v.rate, v.last_burned, false).max(1.0);
            let lava = 0xFF_FF_6A_00;
            for (r, heat) in [(PLASMA_GAUGE, v.plasma), (CASE_GAUGE, v.case)] {
                crate::gui::gauge_of(draw, at(r), (heat / max).min(1.0) as f32, lava, crate::gui::Fill::Fluid("minecraft:lava"));
            }
            arrow(draw, 34.0, 76.0, v.plasma > v.case, false);
            arrow(draw, 88.0, 61.0, v.case > 0.0, false);
            let steam = &v.tanks[4];
            arrow(draw, 88.0, 91.0, v.case > 0.0 && v.tanks[3].amount > 0 && steam.amount < steam.capacity, false);
            gauge(draw, WATER_GAUGE, &v.tanks[3]);
            crate::gui::tank(3);
            gauge(draw, STEAM_GAUGE, steam);
            crate::gui::tank(4);
            crate::gui::gauge_of(draw, at(ENERGY_GAUGE), (v.energy as f64 / ENERGY_CAPACITY as f64) as f32, 0xFF_3C_FE_9A, crate::gui::Fill::Energy);
        }
        2 => {
            // `GuiFusionReactorFuel`.
            gauge(draw, DEUTERIUM_GAUGE, &v.tanks[0]);
            crate::gui::tank(0);
            gauge(draw, FUEL_GAUGE, &v.tanks[2]);
            crate::gui::tank(2);
            gauge(draw, TRITIUM_GAUGE, &v.tanks[1]);
            crate::gui::tank(1);
            arrow(draw, 52.0, 76.0, v.burning, false);
            arrow(draw, 106.0, 76.0, v.burning, true);
            let rate = tr("reactor.mekanismgenerators.fuel.injection_rate", &[&v.rate.to_string()]);
            draw.text(&rate, [ox + (C_WIDTH - draw.text_width(&rate)) / 2.0, oy + 35.0], crate::gui::TEXT, false);
            let edit = tr("reactor.mekanismgenerators.fuel.edit_rate", &[]);
            draw.text(&edit, [ox + 101.0 - draw.text_width(&edit), oy + 117.0], crate::gui::TEXT, false);
            // `setInitialFocus(injectionRateField)`.
            if crate::text_input::attach(ID, v.pos, 2, |c| c.is_ascii_digit()) {
                crate::text_input::set_focus(ID, true);
            }
            crate::security::field(draw, at(RATE_FIELD), ID);
        }
        3 => {
            // `GuiFusionReactorStats`.
            let mut y = 26.0;
            for (key, active, colour) in [("reactor.mekanismgenerators.stats.passive", false, 0xFF_00_AA_00), ("reactor.mekanismgenerators.stats.active", true, 0xFF_00_00_AA)] {
                draw.text(&tr(key, &[]), [ox + 6.0, oy + y], colour, false);
                let casing = max_casing(v.rate, v.last_burned, active);
                let mut lines = vec![
                    tr("reactor.mekanismgenerators.stats.min_inject", &[&min_injection(active).to_string()]),
                    tr("reactor.mekanismgenerators.stats.ignition", &[&si_kelvin(ignition_temperature(active))]),
                    tr("reactor.mekanismgenerators.stats.max_plasma", &[&si_kelvin(max_plasma(v.rate, v.last_burned, active))]),
                    tr("reactor.mekanismgenerators.stats.max_casing", &[&si_kelvin(casing)]),
                    tr("reactor.mekanismgenerators.stats.passive_generation", &[&crate::mb_screen::joules(passive_of(casing, crate::heat::AMBIENT))]),
                ];
                if active {
                    lines.push(tr("reactor.mekanismgenerators.stats.steam_production", &[&crate::mb_screen::format(steam_per_tick(casing))]));
                }
                for line in lines {
                    y += 10.0;
                    draw.text_scaled(&line, [ox + 10.0, oy + y], crate::gui::TEXT, false, 1.0);
                }
                y += 16.0;
            }
        }
        _ => {}
    }
}

/// A typed injection rate from the fuel page (`setInjectionRateFromPacket`): made even and
/// kept within 0 to 98, on a formed reactor only.
pub fn set_injection(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    let Some(level) = crate::text_input::near(host, player, pos, "mekanismgenerators:fusion_reactor_controller") else { return };
    let Ok(rate) = text.trim().parse::<u32>() else { return };
    if reactor_at(&*host, level, pos).is_none() {
        return;
    }
    let Some(be) = host.block_entity(level, pos) else { return };
    let mut s = State::read(&be.data(&*host).unwrap_or_default());
    s.set_rate(rate - rate % 2);
    save(host, be, &s);
}

/// The reactor slot takes only a full hohlraum (`REACTION_STARTER` with a full tank).
struct ReactorSlot;

#[mod_api::horizon_part]
impl mod_api::MenuPart for ReactorSlot {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main && event.slot == 0 {
            event.may_place &= KEYS.get().is_some_and(|k| event.stack.item() == k.hohlraum) && hohlraum_fuel(event.stack) >= HOHLRAUM_CAPACITY;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plasma_swells_with_its_temperature() {
        let cold = plasma_parts(0.0);
        assert!((cold[0].1 - (1.0 + 0.7 * 135f32.to_radians().sin())).abs() < 1e-5);
        assert!((cold[1].1 - 1.0).abs() < 1e-6 && (cold[2].1 - 0.1).abs() < 1e-5);
        assert_eq!([cold[0].0, cold[1].0, cold[2].0], [0xFF_FF_38_3C, 0xFF_D5_5E_CB, 0xFF_FF_A1_60]);
        // 30 (3 billion K): the pink core at sin(90°).
        assert!((plasma_parts(30.0)[1].1 - 1.8).abs() < 1e-5);
    }
    use std::collections::HashMap;

    #[test]
    fn temperatures_read_as_mekanisms() {
        assert_eq!(si_kelvin(1.0e8), "100MK");
        assert_eq!(si_kelvin(300.0), "300K");
        assert_eq!(si_kelvin(1_234_567.0), "1.23MK");
        assert_eq!(si_kelvin(0.0), "0K");
    }

    #[test]
    fn the_stats_match_mekanisms_formulas() {
        assert_eq!((min_injection(false), min_injection(true)), (2, 2));
        assert!((max_casing(2, 0, false) - 2.0e8).abs() < 1e-3);
        assert!((max_casing(2, 4, true) - 1.0e8).abs() < 1e-3);
        assert_eq!(passive_of(2.0e8, 300.0), 20);
        assert_eq!(steam_per_tick(max_casing(2, 0, true)), 300_000);
    }

    #[test]
    fn logic_adapters_follow_mekanisms_modes() {
        // Air cooled it ignites a hair over 100 MK; water cooling raises it a hair more.
        let air = ignition_temperature(false);
        assert!(air > BURN_TEMP && air < ignition_temperature(true));
        let mut s = State { plasma: Some(air + 0.3), ..State::default() };
        let mut a = Adapter { logic: 1, active_cooled: false };
        assert!(a.outputting(&s, 300.0));
        a.active_cooled = true;
        assert!(!a.outputting(&s, 300.0));
        // Capacity: 2 mB/t air cooled peaks at 2 * 1e7 / 0.2 * 0.3 / 0.1 = 300 MK.
        a = Adapter { logic: 2, active_cooled: false };
        assert!((max_plasma_temperature(&s, false) - 3.0e8).abs() < 1.0);
        s.plasma = Some(3.0e8);
        assert!(a.outputting(&s, 300.0));
        // Depleted: no fuel and less than half the injection rate of either.
        a.logic = 3;
        s.deuterium = 5;
        s.tritium = 0;
        assert!(a.outputting(&s, 300.0));
        s.tritium = 1;
        assert!(!a.outputting(&s, 300.0));
        assert!(!Adapter::default().outputting(&s, 300.0));
        let mut nbt = Compound::new();
        Adapter { logic: 3, active_cooled: true }.write(&mut nbt);
        assert_eq!(Adapter::read(&nbt), Adapter { logic: 3, active_cooled: true });
        // The screen's data reads back.
        s.energy = 5_000_000_000;
        let mut d = values(&s, 300.0);
        d.resize(DATA, 0);
        d[EXTRA] = 1;
        d[EXTRA + 5] = 7;
        let v = Shown::read(&d).unwrap();
        assert_eq!((v.rate, v.energy, v.tanks[0].amount, v.formed, v.pos[0]), (2, 5_000_000_000, 5, true, 7));
        assert_eq!(v.plasma, 3.0e8);
    }

    /// A reactor from the origin: every grid spot frame, the cross a port, the controller on top.
    fn world() -> HashMap<[i32; 3], Part> {
        let mut w = HashMap::new();
        for x in 0..5 {
            for y in 0..5 {
                for z in 0..5 {
                    let rel = [x, y, z];
                    let part = match (0..3).find(|&i| rel[i] == 0 || rel[i] == 4) {
                        None => Part::Air,
                        Some(axis) => {
                            let o: Vec<usize> = (0..3).filter(|&i| i != axis).map(|i| rel[i] as usize).collect();
                            match GRID[o[0]][o[1]] {
                                0 => continue,
                                1 => Part::Frame,
                                _ => Part::Face,
                            }
                        }
                    };
                    w.insert(rel, part);
                }
            }
        }
        w.insert([2, 4, 2], Part::Controller);
        w
    }

    #[test]
    fn a_reactor_is_mekanisms_rounded_five_cube_with_its_controller_on_top() {
        let mut w = world();
        let look = |w: &HashMap<[i32; 3], Part>| find([2, 0, 2], |p| w.get(&p).copied().unwrap_or(Part::Air));
        assert_eq!(look(&w), Some(Cuboid { min: [0, 0, 0], max: [4, 4, 4] }));
        // The corners are free.
        w.insert([0, 0, 0], Part::Other);
        assert!(look(&w).is_some());
        // A face block where frame must be, the controller elsewhere, something inside.
        let mut bad = world();
        bad.insert([0, 2, 0], Part::Face);
        assert_eq!(look(&bad), None);
        let mut bad = world();
        bad.insert([2, 4, 2], Part::Face);
        bad.insert([2, 0, 2], Part::Controller);
        assert_eq!(look(&bad), None);
        let mut bad = world();
        bad.insert([2, 2, 2], Part::Other);
        assert_eq!(look(&bad), None);
    }

    #[test]
    fn ports_pass_casing_heat_to_neighbours_before_the_air() {
        let hot = State { case: Some(1_000.0), plasma: Some(1_000.0), ..State::default() };
        let (mut alone, mut beside) = (hot.clone(), hot);
        alone.run(300.0);
        let mut seen = None;
        beside.run_with(300.0, |case| {
            seen = Some(*case);
            *case -= 100.0;
        });
        // The neighbour sees the casing before the air cools it, and what it takes is gone.
        assert_eq!(seen, Some(1_000.0));
        assert!(beside.case.unwrap() < alone.case.unwrap() - 50.0);
    }

    #[test]
    fn lasers_heat_the_plasma_and_a_full_hohlraum_lights_it() {
        let mut s = State { deuterium: 1_000, tritium: 1_000, water: 1_000_000, ..State::default() };
        // 1,000 energy cold: 20 J each over a heat capacity of 100, tenfold before it burns.
        s.laser = 1_000;
        s.run(300.0);
        assert!(s.plasma.unwrap() > 2_000.0 && s.plasma.unwrap() < 2_300.0, "{:?}", s.plasma);
        assert!(!s.burning);
        // Hot enough but no hohlraum: nothing burns.
        s.plasma = Some(BURN_TEMP + 2.0 * ENERGY_PER_FUEL);
        s.run(300.0);
        assert!(!s.burning);
        s.plasma = Some(BURN_TEMP + 2.0 * ENERGY_PER_FUEL);
        s.hohlraum = Some(HOHLRAUM_CAPACITY);
        s.run(300.0);
        assert!(s.burning && s.hohlraum.is_none());
        // 10 mB from the hohlraum, 2 injected: 1 each of deuterium and tritium; 12 mB burn, the
        // plasma being 20,000,000 K over.
        assert_eq!((s.deuterium, s.tritium, s.last_burned, s.fuel), (999, 999, 12, 0));
        assert_eq!(State::read(&s.write()), s);
    }

    #[test]
    fn a_burning_reactor_settles_making_steam_and_energy() {
        let mut s = State { deuterium: 1_000, tritium: 1_000, water: 2_000_000, hohlraum: Some(10), ..State::default() };
        s.plasma = Some(BURN_TEMP + 2.0 * ENERGY_PER_FUEL);
        for _ in 0..200 {
            s.run(300.0);
        }
        assert!(s.burning);
        assert!(s.steam > 0 && s.energy > 0, "{s:?}");
        // The water tank follows the injection rate.
        s.set_rate(0);
        assert_eq!((s.water, s.steam), (0, 0));
    }
}
