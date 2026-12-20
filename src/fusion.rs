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
//! and energy. While it burns it hurts anything inside it for 50,000 a tick. A click on any
//! part says what the reactor holds; a creative player's click on a
//! focus matrix sets the plasma hot enough to burn, as in Mekanism. The reactor keeps its state
//! in the controller, which runs it.
//!
//! A hohlraum used on a block that gives D-T fuel (a chemical tank) fills from it, where
//! Mekanism fills it in a tank's slot; used on the controller it goes in.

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
const WATER_ENTHALPY: f64 = 10.0;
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

    /// One tick (`FusionReactorMultiblockData.tick`, `transferHeat`).
    pub fn run(&mut self, ambient: f64) {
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
                let boil = (STEAM_EFFICIENCY * to_water / WATER_ENTHALPY) as u64;
                let boiled = boil.min(self.steam_capacity().saturating_sub(self.steam)).min(self.water);
                if boiled > 0 {
                    self.water -= boiled;
                    self.steam += boiled;
                    case -= boiled as f64 * WATER_ENTHALPY / STEAM_EFFICIENCY / CASE_HEAT_CAPACITY;
                }
            }
        }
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

#[mod_api::horizon_part]
impl mod_api::BlockPart for ReactorBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        if let Some(stack) = event.click.stack.filter(|s| KEYS.get().is_some_and(|k| s.item() == k.hohlraum))
            && let Some(done) = insert_hohlraum(host, player, event.click.pos, stack, event.click.hand)
        {
            return Some(done);
        }
        click(host, player, event.click.pos)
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
    say(host, player, pos)
}

fn kelvin(t: f64) -> String {
    if t >= 1e6 { format!("{:.2}E{} K", t / 10f64.powi(t.log10().floor() as i32), t.log10().floor() as i32) } else { format!("{t:.1} K") }
}

/// Says the reactor's state, where Mekanism's screen shows it.
fn say(host: &mut dyn ServerHost, player: mod_api::PlayerRef, pos: [i32; 3]) -> Option<InteractionResult> {
    let level = player.level(&*host)?;
    let (reactor, _, s) = open(host, level, pos)?;
    let air = ambient(&*host, level, &reactor);
    let mb = |chem: &str, have: u64, cap: u64| {
        let name = if chem == WATER { "{\"translate\":\"block.minecraft.water\"}".to_owned() } else { format!("{{\"translate\":\"chemical.{}\"}}", chem.replacen(':', ".", 1)) };
        format!("{{\"translate\":\"generic.mekanism.stored.mb\",\"with\":[{name},\"{have} / {cap}\"]}}")
    };
    let json = format!(
        "[{{\"translate\":\"reactor.mekanismgenerators.fusion_reactor\",\"color\":\"gray\"}},\" (\",{{\"translate\":\"{}\"}},\"): \",{{\"translate\":\"reactor.mekanismgenerators.heat.plasma\",\"with\":[\"{}\"]}},\", \",{{\"translate\":\"reactor.mekanismgenerators.heat.case\",\"with\":[\"{}\"]}},\", \",{{\"translate\":\"reactor.mekanismgenerators.fuel.injection_rate\",\"with\":[\"{}\"]}},\", \",{},\", \",{},\", \",{},\", \",{},\", \",{},\", \",{{\"translate\":\"gui.mekanism.energy\",\"with\":[\"{} / {} J\"]}},\", \",{{\"translate\":\"reactor.mekanismgenerators.stats.passive_generation\",\"with\":[\"{} J\"]}},\", \",{{\"translate\":\"item.mekanismgenerators.hohlraum\"}},\": {}\"]",
        if s.burning { "boolean.mekanism.active" } else { "boolean.mekanism.off" },
        kelvin(s.plasma.unwrap_or(air)),
        kelvin(s.case.unwrap_or(air)),
        s.rate,
        mb(DEUTERIUM, s.deuterium, FUEL_CAPACITY),
        mb(TRITIUM, s.tritium, FUEL_CAPACITY),
        mb(FUEL, s.fuel, FUEL_CAPACITY),
        mb(WATER, s.water, s.water_capacity()),
        mb(STEAM, s.steam, s.steam_capacity()),
        s.energy,
        ENERGY_CAPACITY,
        s.passive,
        s.hohlraum.map_or("-".to_owned(), |h| format!("{h} / {HOHLRAUM_CAPACITY} mB")),
    );
    crate::configurator::actionbar(host, player, &json);
    Some(InteractionResult::Success)
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for ReactorBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = event.block == "mekanismgenerators:fusion_reactor_controller";
    }

    /// The controller runs the reactor through its own tick data.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let Some(reactor) = reactor_at(&*host, level, pos) else {
            if level.block_property(&*host, pos, "active").as_deref() == Some("true") {
                host.set_block_property(pos, "active", "false");
            }
            return;
        };
        let Some(keys) = KEYS.get() else { return };
        let mut s = State::read(&event.entity.nbt);
        let before = s.clone();
        let air = ambient(&*host, level, &reactor);
        s.run(air);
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

/// A full hohlraum used on the controller goes in (Mekanism's reactor slot takes only full
/// ones) when none is there.
fn insert_hohlraum(host: &mut dyn ServerHost, player: mod_api::PlayerRef, pos: [i32; 3], stack: &ItemStack, hand: mod_api::Hand) -> Option<InteractionResult> {
    let keys = KEYS.get()?;
    let level = player.level(&*host)?;
    if level.block(&*host, pos) != Some(keys.controller) {
        return None;
    }
    let held = hohlraum_fuel(stack);
    let (_, be, mut s) = open(host, level, pos)?;
    if held < HOHLRAUM_CAPACITY || s.hohlraum.is_some() {
        return None;
    }
    s.hohlraum = Some(held);
    save(host, be, &s).then_some(())?;
    let slot = match hand {
        mod_api::Hand::Main => player.selected_slot(&*host)? as u32,
        _ => 40,
    };
    let _ = player.set_inventory_slot(host, slot, None);
    Some(InteractionResult::Success)
}

struct Hohlraum;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Hohlraum {
    /// On the controller a full hohlraum goes in (Mekanism's reactor slot takes only full ones);
    /// on a block that gives D-T fuel it fills.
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
            return insert_hohlraum(host, player, event.pos, &stack, event.hand);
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
    let _ = KEYS.set(keys);
    for name in ["fusion_reactor_controller", "fusion_reactor_frame", "fusion_reactor_port", "fusion_reactor_logic_adapter", "laser_focus_matrix"] {
        let id = format!("mekanismgenerators:{name}");
        let kind = r.block_entity_type(name).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, ReactorBlock).expect("mekanism fusion type");
        if name == "fusion_reactor_port" {
            r.block_entity_capability(&FLUIDS, &kind, crate::transfer::always(|at| Box::new(Water { at }) as Box<dyn ResourceHandler<FluidResource>>));
            r.block_entity_capability(&CHEMICAL, &kind, crate::transfer::always(|at| Box::new(Chemicals { at }) as Box<dyn ChemicalHandler>));
            r.block_entity_capability(&ENERGY, &kind, crate::transfer::always(|at| Box::new(Power { at }) as Box<dyn EnergyHandler>));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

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
