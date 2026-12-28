//! The fission reactor (`FissionReactorValidator`, `FissionReactorMultiblockData`,
//! `TileEntityFissionReactorPort`, `TileEntityFissionReactorLogicAdapter`).
//!
//! Shape: a cuboid of fission reactor casing with ports, logic adapters and structural or reactor
//! glass in its walls. Inside, air and columns of fission fuel assemblies, each column an unbroken run
//! with one control rod assembly right on top.
//!
//! While active it burns up to 0.1 mB of fissile fuel a tick (Mekanism's default rate limit,
//! at most 1 mB per assembly), each mB giving 1,000,000 heat and 1 mB of nuclear waste. It
//! holds 1,000 heat per wall block, loses a little to the air, and turns its heat above
//! 373.15 K into steam from water (0.5 of it, 50 a mB) or superheated sodium from sodium (all of
//! it, 5 a mB), scaled by how much surface its assemblies show (up to 4 a block). Above
//! 1,200 K it is damaged, up to 100 %; fully damaged and hot, each tick it may melt down: for
//! five seconds explosions of radius 8 go off inside it, breaking at least one wall, and its
//! steam or superheated sodium is lost and it switches off.
//!
//! Ports have three modes, stepped by a sneaking configurator click: input takes fissile fuel,
//! water or sodium; output waste gives and pushes nuclear waste; output coolant gives and
//! pushes steam or superheated sodium. A logic adapter's own screen picks its mode: activation
//! turns the reactor on and off by redstone (high, low or pulse, its redstone tab), the others
//! give a signal on an alarm. The reactor keeps its state in its lowest corner; a click on a
//! formed reactor's casing or port opens its screen (`GuiFissionReactor`): the four tanks,
//! status, burn and heating rates, temperature and damage, activate and SCRAM, the heat graph,
//! and a stats page with the typed rate limit.

use crate::entity_data::EntityData;
use crate::chemical::ChemicalStack;
use crate::cuboid::{self, Cell, Cuboid};
use crate::transfer::ChemicalHandler;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, Direction, FluidResource, FluidStack, Host, InteractionResult,
    LevelRef, LevelSide, Registrar, ResourceHandler, ServerHost, Tag, Transaction, UseItemOnEvent, FLUIDS,
};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// `INVERSE_INSULATION_COEFFICIENT` + `INVERSE_CONDUCTION_COEFFICIENT` + `HeatAPI.AIR_INVERSE_COEFFICIENT`.
const LOSS_INVERSE: f64 = 10_000.0 + 10.0 + 10_000.0;
/// `fissionCasingHeatCapacity`, per wall block.
pub const CASING_HEAT_CAPACITY: f64 = 1_000.0;
/// `energyPerFissionFuel`: heat a mB of fuel gives.
pub const HEAT_PER_FUEL: f64 = 1_000_000.0;
/// `defaultBurnRate`, `burnPerAssembly`, `maxFuelPerAssembly`.
pub const DEFAULT_RATE: f64 = 0.1;
const BURN_PER_ASSEMBLY: f64 = 1.0;
pub const FUEL_PER_ASSEMBLY: u64 = 8_000;
/// `fissionCooledCoolantPerTank`, `fissionHeatedCoolantPerTank`.
pub const COOLANT_PER_BLOCK: u64 = 100_000;
pub const HEATED_PER_BLOCK: u64 = 1_000_000;
/// `fissionSurfaceAreaTarget`.
const SURFACE_TARGET: f64 = 4.0;
/// `HeatUtils.BASE_BOIL_TEMP`.
const BOIL_TEMP: f64 = 373.15;
/// `MIN_DAMAGE_TEMPERATURE`, `MAX_DAMAGE_TEMPERATURE`, `MAX_DAMAGE`.
pub const MIN_DAMAGE_TEMP: f64 = 1_200.0;
const MAX_DAMAGE_TEMP: f64 = 1_800.0;
pub const MAX_DAMAGE: f64 = 100.0;
/// `fissionMeltdownChance`, `fissionMeltdownRadius`, `EXPLOSION_CHANCE`.
const MELTDOWN_CHANCE: f64 = 0.001;
pub const MELTDOWN_RADIUS: f32 = 8.0;
const EXPLOSION_CHANCE: f64 = 1.0 / 512_000.0;
/// `Meltdown.DURATION`.
const MELTDOWN_TICKS: u32 = 100;
const FUEL: &str = "mekanism:fissile_fuel";
const WASTE: &str = "mekanism:nuclear_waste";
const STEAM: &str = "mekanism:steam";
const WATER: &str = "minecraft:water";
const SODIUM: &str = "mekanism:sodium";
const HOT_SODIUM: &str = "mekanism:superheated_sodium";
const KEY: &str = "fission";

/// A coolant the reactor heats: what it becomes, the heat a mB takes, and how much of the
/// heat it can use (`waterConductivity`; sodium's `CooledCoolant` data).
fn coolant(id: &str) -> Option<(&'static str, f64, f64)> {
    match id {
        WATER => Some((STEAM, crate::boiler::water_enthalpy() / 0.2, 0.5)),
        SODIUM => Some((HOT_SODIUM, 5.0, 1.0)),
        _ => None,
    }
}

/// What a block inside a reactor is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inner {
    Fuel,
    Rod,
    Air,
}

/// A formed reactor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reactor {
    pub cuboid: Cuboid,
    pub assemblies: u32,
    pub surface: u32,
}

impl Reactor {
    fn walls(&self) -> u64 {
        let (a, b) = (self.cuboid.min, self.cuboid.max);
        let d = |i: usize| (b[i] - a[i] - 1).max(0) as u64;
        self.cuboid.volume() - d(0) * d(1) * d(2)
    }
    pub fn heat_capacity(&self) -> f64 {
        CASING_HEAT_CAPACITY * self.walls() as f64
    }
    pub fn fuel_capacity(&self) -> u64 {
        u64::from(self.assemblies) * FUEL_PER_ASSEMBLY
    }
    pub fn coolant_capacity(&self) -> u64 {
        self.cuboid.volume() * COOLANT_PER_BLOCK
    }
    pub fn heated_capacity(&self) -> u64 {
        self.cuboid.volume() * HEATED_PER_BLOCK
    }
    pub fn max_burn(&self) -> f64 {
        f64::from(self.assemblies) * BURN_PER_ASSEMBLY
    }
    /// `getBoilEfficiency`.
    pub fn boil_efficiency(&self) -> f64 {
        if self.assemblies == 0 {
            return 0.0;
        }
        (f64::from(self.surface) / f64::from(self.assemblies) / SURFACE_TARGET).min(1.0)
    }
}

/// Checks the inside of `cuboid` as `FissionReactorValidator.postcheck` does.
pub fn shape(cuboid: Cuboid, mut inner: impl FnMut([i32; 3]) -> Inner) -> Option<Reactor> {
    let mut columns: BTreeMap<(i32, i32), (Vec<i32>, Vec<i32>)> = BTreeMap::new();
    let mut fuel = HashSet::new();
    let mut surface = 0i64;
    for p in cuboid.inside() {
        match inner(p) {
            Inner::Fuel => {
                columns.entry((p[0], p[2])).or_default().0.push(p[1]);
                surface += 6;
                for d in Direction::ALL {
                    let n = d.normal();
                    if fuel.contains(&[p[0] + n[0], p[1] + n[1], p[2] + n[2]]) {
                        surface -= 2;
                    }
                }
                fuel.insert(p);
            }
            Inner::Rod => columns.entry((p[0], p[2])).or_default().1.push(p[1]),
            Inner::Air => {}
        }
    }
    if columns.is_empty() {
        return None;
    }
    for (fuels, rods) in columns.values_mut() {
        if rods.len() != 1 || fuels.is_empty() {
            return None;
        }
        fuels.sort_unstable();
        if fuels.windows(2).any(|w| w[1] != w[0] + 1) || rods[0] != fuels[fuels.len() - 1] + 1 {
            return None;
        }
    }
    Some(Reactor { cuboid, assemblies: fuel.len() as u32, surface: surface as u32 })
}

/// The fuel columns inside `cuboid`: each `[x, y, z, height]` of its lowest assembly, in blocks
/// from the cuboid's corner, and how many assemblies tall (`FormedAssembly`).
pub fn columns(cuboid: Cuboid, mut inner: impl FnMut([i32; 3]) -> Inner) -> Vec<[i32; 4]> {
    let mut cols: BTreeMap<(i32, i32), (i32, i32)> = BTreeMap::new();
    for p in cuboid.inside() {
        if inner(p) == Inner::Fuel {
            let e = cols.entry((p[0], p[2])).or_insert((p[1], 0));
            e.0 = e.0.min(p[1]);
            e.1 += 1;
        }
    }
    let m = cuboid.min;
    cols.into_iter().map(|((x, z), (y, h))| [x - m[0], y - m[1], z - m[2], h]).collect()
}

const GLOW: &str = "glow";
/// `RenderFissionReactor.GLOW_ARGB`: 0.6 alpha of 0x76E0EC.
const GLOW_ARGB: u32 = 0x99_76_E0_EC;

fn glow_of(nbt: &Compound) -> Vec<[i32; 4]> {
    match nbt.get(&GLOW.into()) {
        Some(Tag::IntArray(v)) => v.as_chunks::<4>().0.to_vec(),
        _ => Vec::new(),
    }
}

/// Sets the glowing columns in `nbt`; whether they changed.
fn set_glow(nbt: &mut Compound, cols: &[[i32; 4]]) -> bool {
    if glow_of(nbt) == cols {
        return false;
    }
    if cols.is_empty() {
        nbt.remove(&GLOW.into());
    } else {
        nbt.insert(GLOW.into(), Tag::IntArray(cols.iter().flatten().copied().collect()));
    }
    true
}

/// The corners of `c` (`getBounds().isOnCorner`): the casings that play the reactor's sound.
fn corners(c: &Cuboid) -> [[i32; 3]; 8] {
    let (a, b) = (c.min, c.max);
    let mut out = [a; 8];
    for (i, o) in out.iter_mut().enumerate() {
        *o = [if i & 1 == 0 { a[0] } else { b[0] }, if i & 2 == 0 { a[1] } else { b[1] }, if i & 4 == 0 { a[2] } else { b[2] }];
    }
    out
}

/// What the corner draws (`RenderFissionReactor`): the coolant filling the inside, the heated
/// coolant over it a little further in.
pub fn layers(reactor: &Reactor, s: &State) -> Vec<crate::mb_render::Layer> {
    let (a, b) = (reactor.cuboid.min, reactor.cuboid.max);
    let size = [b[0] - a[0] - 1, b[1] - a[1] - 1, b[2] - a[2] - 1];
    let water = s.coolant.as_deref() == Some(WATER);
    let coolant = crate::mb_render::Layer::of([1, 1, 1], size, s.coolant.as_deref(), !water, s.coolant_amount, reactor.coolant_capacity());
    let heated = crate::mb_render::Layer::of([1, 1, 1], size, s.heated.as_deref(), true, s.heated_amount, reactor.heated_capacity()).map(crate::mb_render::Layer::shrunk);
    coolant.into_iter().chain(heated).collect()
}

/// The reactor's tanks, heat and switches.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub fuel: u64,
    pub waste: u64,
    /// Water or sodium, and how much.
    pub coolant: Option<String>,
    pub coolant_amount: u64,
    /// Steam or superheated sodium, and how much.
    pub heated: Option<String>,
    pub heated_amount: u64,
    pub temperature: Option<f64>,
    pub damage: f64,
    pub burn_remaining: f64,
    pub partial_waste: f64,
    pub active: bool,
    pub force_disabled: bool,
    /// The burn rate it is set to (`rateLimit`), 0.1 mB/t until changed.
    pub rate_limit: f64,
    /// The last tick's burn and boil rates, for the screen.
    pub burn_rate: f64,
    pub boil_rate: u64,
    /// Waste made this tick that didn't fit the tank (not saved).
    pub vented_waste: u64,
    /// `lastEnvironmentLoss`: kelvin lost to the air last tick.
    pub loss: f64,
}

impl Default for State {
    /// A new reactor: empty, off, set to burn 0.1 mB/t.
    fn default() -> Self {
        State {
            fuel: 0,
            waste: 0,
            coolant: None,
            coolant_amount: 0,
            heated: None,
            heated_amount: 0,
            temperature: None,
            damage: 0.0,
            burn_remaining: 0.0,
            partial_waste: 0.0,
            active: false,
            force_disabled: false,
            rate_limit: DEFAULT_RATE,
            burn_rate: 0.0,
            boil_rate: 0,
            vented_waste: 0,
            loss: 0.0,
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
        let text = |k: &str| match c.get(&k.into()) {
            Some(Tag::String(s)) => Some(s.to_string_lossy()).filter(|s| !s.is_empty()),
            _ => None,
        };
        let flag = |k: &str| matches!(c.get(&k.into()), Some(Tag::Byte(1)));
        let double = |k: &str| crate::heat::double(c, k).unwrap_or(0.0);
        State {
            fuel: long("fuel"),
            waste: long("waste"),
            coolant: text("coolant"),
            coolant_amount: long("coolant_amount"),
            heated: text("heated"),
            heated_amount: long("heated_amount"),
            temperature: crate::heat::double(c, "temperature").filter(|t| *t > 0.0),
            damage: double("damage"),
            burn_remaining: double("burn_remaining"),
            partial_waste: double("partial_waste"),
            active: flag("active"),
            force_disabled: flag("force_disabled"),
            rate_limit: crate::heat::double(c, "rate_limit").unwrap_or(DEFAULT_RATE),
            burn_rate: double("burn_rate"),
            boil_rate: long("boil_rate"),
            vented_waste: 0,
            loss: double("loss"),
        }
    }

    /// Every key: the patch is merged into the corner's data.
    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        for (k, v) in [("fuel", self.fuel), ("waste", self.waste), ("coolant_amount", self.coolant_amount), ("heated_amount", self.heated_amount), ("boil_rate", self.boil_rate)] {
            c.insert(k.into(), Tag::Long(v.min(i64::MAX as u64) as i64));
        }
        c.insert("coolant".into(), Tag::String(self.coolant.as_deref().unwrap_or_default().into()));
        c.insert("heated".into(), Tag::String(self.heated.as_deref().unwrap_or_default().into()));
        for (k, v) in [
            ("temperature", self.temperature.unwrap_or(0.0)),
            ("damage", self.damage),
            ("burn_remaining", self.burn_remaining),
            ("partial_waste", self.partial_waste),
            ("burn_rate", self.burn_rate),
            ("rate_limit", self.rate_limit),
            ("loss", self.loss),
        ] {
            crate::heat::put_double(&mut c, k, v);
        }
        c.insert("active".into(), Tag::Byte(i8::from(self.active)));
        c.insert("force_disabled".into(), Tag::Byte(i8::from(self.force_disabled)));
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
    }

    /// `setRateLimit`: kept between 0 and the reactor's max burn rate, to hundredths.
    pub fn set_rate_limit(&mut self, reactor: &Reactor, rate: f64) {
        self.rate_limit = ((rate * 100.0).round() / 100.0).clamp(0.0, reactor.max_burn());
    }

    /// `setActive`: a force-disabled reactor can't be turned on.
    pub fn set_active(&mut self, active: bool) {
        if !active || !self.force_disabled {
            self.active = active;
        }
    }

    /// One tick (`FissionReactorMultiblockData.tick`, `handleDamage`); `roll` is a random number
    /// in [0, 1) for the meltdown chance. True when it melts down.
    pub fn run(&mut self, reactor: &Reactor, ambient: f64, roll: f64) -> bool {
        let capacity = reactor.heat_capacity();
        self.vented_waste = 0;
        let mut t = self.temperature.unwrap_or(ambient);
        // `burnFuel`.
        self.burn_rate = 0.0;
        if self.active {
            let mut stored = self.fuel as f64 + self.burn_remaining;
            let burn = self.rate_limit.min(stored).min(reactor.max_burn());
            stored -= burn;
            self.fuel = (stored as u64).min(reactor.fuel_capacity());
            self.burn_remaining = stored % 1.0;
            t += burn * HEAT_PER_FUEL / capacity;
            self.partial_waste += burn;
            let made = self.partial_waste.floor();
            if made > 0.0 {
                self.partial_waste %= 1.0;
                let total = self.waste + made as u64;
                self.waste = total.min(reactor.fuel_capacity());
                self.vented_waste = total - self.waste;
            }
            self.burn_rate = burn;
        }
        // `handleCoolant`.
        self.boil_rate = 0;
        if let Some((hot, enthalpy, conductivity)) = self.coolant.as_deref().and_then(coolant).filter(|_| self.coolant_amount > 0) {
            let heat = reactor.boil_efficiency() * (t - BOIL_TEMP) * capacity * conductivity;
            let boiled = ((heat / enthalpy).max(0.0) as u64).min(self.coolant_amount);
            if boiled > 0 {
                self.coolant_amount -= boiled;
                if self.coolant_amount == 0 {
                    self.coolant = None;
                }
                // Heated coolant past the tank is dumped.
                if self.heated.as_deref().is_none_or(|h| h == hot) {
                    self.heated = Some(hot.into());
                    self.heated_amount = (self.heated_amount + boiled).min(reactor.heated_capacity());
                }
                t -= boiled as f64 * enthalpy / capacity;
                self.boil_rate = boiled;
            }
        }
        // `simulateEnvironment`: only heat lost counts as `lastEnvironmentLoss`.
        let lost = (t - ambient) / LOSS_INVERSE;
        t -= lost;
        self.loss = lost.max(0.0);
        self.temperature = Some(t);
        // `handleDamage`, with meltdowns on (Mekanism's default).
        if t > MIN_DAMAGE_TEMP {
            self.damage += t.min(MAX_DAMAGE_TEMP) / (MIN_DAMAGE_TEMP * 10.0);
        } else {
            self.damage = (self.damage - (MIN_DAMAGE_TEMP - t) / (MIN_DAMAGE_TEMP * 100.0)).max(0.0);
        }
        if self.damage >= MAX_DAMAGE && t >= MIN_DAMAGE_TEMP {
            if self.force_disabled || roll < self.damage / MAX_DAMAGE * MELTDOWN_CHANCE {
                self.force_disabled = false;
                self.melted();
                return true;
            }
        } else if self.damage < MAX_DAMAGE && t < MIN_DAMAGE_TEMP {
            self.force_disabled = false;
        }
        false
    }

    /// `meltdownHappened`: the heated coolant is lost and it switches off.
    fn melted(&mut self) {
        self.heated = None;
        self.heated_amount = 0;
        self.active = false;
    }
}

struct Keys {
    casing: BlockKey,
    port: BlockKey,
    adapter: BlockKey,
    glass: [BlockKey; 2],
    fuel: BlockKey,
    rod: BlockKey,
    air: [BlockKey; 3],
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn cell_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Cell {
    let Some(k) = KEYS.get() else { return Cell::Unknown };
    match level.block(host, pos) {
        None => Cell::Unknown,
        Some(b) if b == k.casing => Cell::Frame,
        Some(b) if b == k.port || b == k.adapter || k.glass.contains(&b) => Cell::Face,
        Some(b) if b == k.fuel || b == k.rod => Cell::Inner,
        Some(b) if k.air.contains(&b) => Cell::Air,
        Some(_) => Cell::Other,
    }
}

/// The reactor the block at `pos` is part of, if formed.
pub fn reactor_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Reactor> {
    let k = KEYS.get()?;
    let cuboid = cuboid::cached("fission", host, level, pos, |p| cell_at(host, level, p))?;
    shape(cuboid, |p| match level.block(host, p) {
        Some(b) if b == k.fuel => Inner::Fuel,
        Some(b) if b == k.rod => Inner::Rod,
        _ => Inner::Air,
    })
}

fn open(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<(Reactor, mod_api::BlockEntityRef, State)> {
    let reactor = reactor_at(&*host, level, pos)?;
    let corner = host.block_entity(level, reactor.cuboid.min)?;
    let data = corner.data(&*host).unwrap_or_default();
    Some((reactor, corner, State::read(&data)))
}

fn save(host: &mut dyn ServerHost, corner: mod_api::BlockEntityRef, state: &State) -> bool {
    corner.merge(host, state.write()).is_ok()
}

/// The gauge dropper on tank `index` of the reactor at `pos`, in the screen's order: coolant
/// (water or sodium), fuel, heated coolant, waste.
pub fn gauge(host: &mut dyn ServerHost, at: (LevelRef, [i32; 3]), index: u8, offer: Option<(&str, bool)>, edit: crate::dropper::Edit<'_>) -> Option<bool> {
    let (reactor, corner, mut s) = open(host, at.0, at.1)?;
    let changed = match index {
        0 => {
            let takes = match offer {
                Some((id, true)) => crate::chem_machines::fluid_in_tag(&*host, id, WATER),
                Some((id, false)) => id == SODIUM,
                None => false,
            };
            let fluid = s.coolant.as_deref() == Some(WATER);
            let mut own = crate::dropper::Own { id: s.coolant.clone(), amount: s.coolant_amount, capacity: reactor.coolant_capacity(), fluid, takes, creative: false };
            let changed = edit(&mut own);
            s.coolant = if own.fluid { own.id.map(|_| WATER.to_owned()) } else { own.id };
            s.coolant_amount = own.amount;
            changed
        }
        1 => crate::dropper::on_fixed(FUEL, &mut s.fuel, reactor.fuel_capacity(), false, offer == Some((FUEL, false)), edit),
        2 => {
            let mut own = crate::dropper::Own { id: s.heated.clone(), amount: s.heated_amount, capacity: reactor.heated_capacity(), fluid: false, takes: false, creative: false };
            let changed = edit(&mut own);
            (s.heated, s.heated_amount) = (own.id, own.amount);
            changed
        }
        3 => crate::dropper::on_fixed(WASTE, &mut s.waste, u64::MAX, false, false, edit),
        _ => return None,
    };
    Some(changed && save(host, corner, &s))
}

fn ambient(host: &dyn Host, level: LevelRef, reactor: &Reactor) -> f64 {
    let (a, b) = (reactor.cuboid.min, reactor.cuboid.max);
    let corners = [[a[0], a[1], a[2]], [b[0], a[1], a[2]], [a[0], b[1], a[2]], [a[0], a[1], b[2]], [b[0], b[1], a[2]], [b[0], a[1], b[2]], [a[0], b[1], b[2]], [b[0], b[1], b[2]]];
    corners.iter().map(|p| crate::heat::ambient_at(host, level, *p)).sum::<f64>() / 8.0
}

fn mode(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> String {
    level.block_property(host, pos, "mode").unwrap_or_else(|| "input".into())
}

/// Ports on input take water.
struct Water {
    at: BlockSide,
}

impl ResourceHandler<FluidResource> for Water {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, _: usize) -> Option<FluidResource> {
        let (_, _, s) = open(host, self.at.level, self.at.pos)?;
        (s.coolant.as_deref() == Some(WATER) && s.coolant_amount > 0).then_some(())?;
        Some(FluidResource::of(&FluidStack::new(host.fluid_key(WATER)?, 1)))
    }
    fn amount(&self, host: &mut dyn ServerHost, _: usize) -> u32 {
        open(host, self.at.level, self.at.pos).map_or(0, |(_, _, s)| if s.coolant.as_deref() == Some(WATER) { s.coolant_amount.min(u64::from(u32::MAX)) as u32 } else { 0 })
    }
    fn capacity(&self, host: &mut dyn ServerHost, _: usize, _: &FluidResource) -> u32 {
        reactor_at(&*host, self.at.level, self.at.pos).map_or(0, |r| r.coolant_capacity().min(u64::from(u32::MAX)) as u32)
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &FluidResource, amount: u32) -> u32 {
        let level = self.at.level;
        if mode(&*host, level, self.at.pos) != "input" {
            return 0;
        }
        let Some(key) = resource.fluid().key() else { return 0 };
        let id = key.id(&*host);
        if !crate::chem_machines::fluid_in_tag(&*host, &id, WATER) {
            return 0;
        }
        let Some((reactor, corner, mut s)) = open(host, level, self.at.pos) else { return 0 };
        if s.coolant.as_deref().is_some_and(|c| c != WATER) {
            return 0;
        }
        let went = u64::from(amount).min(reactor.coolant_capacity().saturating_sub(s.coolant_amount));
        if went == 0 {
            return 0;
        }
        s.coolant = Some(WATER.into());
        s.coolant_amount += went;
        if !save(host, corner, &s) {
            return 0;
        }
        crate::mb_render::valve_used(&*host, level, self.at.pos);
        went as u32
    }
    fn extract(&self, _: &mut dyn ServerHost, _: &Transaction, _: usize, _: &FluidResource, _: u32) -> u32 {
        0
    }
}

/// Ports' chemicals: fuel and sodium in on input, waste out on output waste, steam or
/// superheated sodium out on output coolant.
struct Chemicals {
    at: BlockSide,
}

impl ChemicalHandler for Chemicals {
    fn tanks(&self, _: &mut dyn ServerHost) -> usize {
        4
    }
    fn contents(&self, host: &mut dyn ServerHost, tank: usize) -> Option<ChemicalStack> {
        let (_, _, s) = open(host, self.at.level, self.at.pos)?;
        let (id, amount) = match tank {
            0 => (Some(FUEL.to_owned()), s.fuel),
            1 => (s.coolant.filter(|c| c != WATER), s.coolant_amount),
            2 => (Some(WASTE.to_owned()), s.waste),
            _ => (s.heated, s.heated_amount),
        };
        Some(ChemicalStack { id: id?, amount }).filter(|c| c.amount > 0)
    }

    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: &str, amount: u64) -> u64 {
        let level = self.at.level;
        if mode(&*host, level, self.at.pos) != "input" {
            return 0;
        }
        let Some((reactor, corner, mut s)) = open(host, level, self.at.pos) else { return 0 };
        let went = match chemical {
            FUEL => {
                let went = amount.min(reactor.fuel_capacity().saturating_sub(s.fuel));
                s.fuel += went;
                went
            }
            SODIUM if s.coolant.as_deref().is_none_or(|c| c == SODIUM) => {
                let went = amount.min(reactor.coolant_capacity().saturating_sub(s.coolant_amount));
                s.coolant = Some(SODIUM.into());
                s.coolant_amount += went;
                went
            }
            _ => 0,
        };
        if went > 0 && save(host, corner, &s) { went } else { 0 }
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let level = self.at.level;
        let m = mode(&*host, level, self.at.pos);
        let (_, corner, mut s) = open(host, level, self.at.pos)?;
        let (id, came) = match m.as_str() {
            "output_waste" if chemical.is_none_or(|c| c == WASTE) => {
                let came = amount.min(s.waste);
                s.waste -= came;
                (WASTE.to_owned(), came)
            }
            "output_coolant" => {
                let id = s.heated.clone()?;
                if chemical.is_some_and(|c| c != id) {
                    return None;
                }
                let came = amount.min(s.heated_amount);
                s.heated_amount -= came;
                if s.heated_amount == 0 {
                    s.heated = None;
                }
                (id, came)
            }
            _ => return None,
        };
        (came > 0 && save(host, corner, &s)).then_some(ChemicalStack { id, amount: came })
    }
}

impl crate::transfer::ChemicalPermissions for Chemicals {
    fn can_extract(&self, host: &mut dyn ServerHost, tank: usize) -> bool {
        let level = self.at.level;
        matches!((tank, mode(&*host, level, self.at.pos).as_str()), (2, "output_waste") | (3, "output_coolant"))
            && open(host, level, self.at.pos).is_some()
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
        let level = player.level(&*host)?;
        reactor_at(&*host, level, event.click.pos)?;
        // Any item opens the screen, as an empty hand does.
        Some(InteractionResult::TryWithEmptyHand)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        if reactor_at(&*host, level, event.click.pos).is_some() { None } else { Some(InteractionResult::Pass) }
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for ReactorBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// The casing at the lowest corner runs the reactor through its own tick data.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        if crate::mb_screen::viewed(host.dimension(), pos) || crate::mb_page::viewed(host.dimension(), pos) {
            show(host, level, pos, event);
        }
        // An adapter of no formed reactor is idle.
        if KEYS.get().is_some_and(|k| level.block(&*host, pos) == Some(k.adapter)) {
            let reactor = reactor_at(&*host, level, pos);
            if reactor.is_none() && signal_side(host.dimension(), pos).is_some() {
                set_signal(host, level, pos, None, None);
            }
            if crate::mb_screen::viewed(host.dimension(), pos) {
                let nbt = &event.entity.nbt;
                let logic = adapter_logic(nbt);
                // `getStatusServer`: outputting while its alarm holds, powered while it runs the
                // reactor by redstone.
                let status = match &reactor {
                    Some(_) if signal_side(host.dimension(), pos).is_some() => 1,
                    Some(_) if LOGIC[logic] == "activation" && adapter_can_function(nbt) => 2,
                    _ => 0,
                };
                let values = [logic as i32, status, adapter_control(nbt) as i32];
                if event.entity.data.len() < A_DATA {
                    event.entity.data.resize(A_DATA, 0);
                }
                if event.entity.data[..A_DATA] != values {
                    event.entity.data[..A_DATA].copy_from_slice(&values);
                    *event.reply = mod_api::BlockEntityTickReply::Changed;
                }
            }
            return;
        }
        if KEYS.get().is_none_or(|k| level.block(&*host, pos) != Some(k.casing)) {
            return;
        }
        // A corner left playing by a reactor that broke or stopped burning falls silent.
        if crate::machine_sound::flagged(&event.entity.nbt) && level.game_time(&*host).unwrap_or(0) % 20 == 0 {
            let still = reactor_at(&*host, level, pos).is_some_and(|r| {
                let data = if r.cuboid.min == pos { Some(event.entity.nbt.clone()) } else { host.block_entity(level, r.cuboid.min).and_then(|be| be.data(&*host)) };
                corners(&r.cuboid).contains(&pos) && data.is_some_and(|d| State::read(&d).burn_rate > 0.0)
            });
            if !still && crate::machine_sound::set_flag_in(&mut event.entity.nbt, false) {
                host.block_entity_sync(pos);
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
        let part = |p: [i32; 3]| matches!(cell_at(&*host, level, p), Cell::Frame | Cell::Face);
        if part([pos[0] - 1, pos[1], pos[2]]) || part([pos[0], pos[1] - 1, pos[2]]) || part([pos[0], pos[1], pos[2] - 1]) {
            return;
        }
        let Some(reactor) = reactor_at(&*host, level, pos) else {
            // No reactor any more: nothing inside to draw.
            let drawn = crate::mb_render::write(&mut event.entity.nbt, &[]);
            if set_glow(&mut event.entity.nbt, &[]) || drawn {
                *event.reply = mod_api::BlockEntityTickReply::Changed;
                host.block_entity_sync(pos);
            }
            return;
        };
        if reactor.cuboid.min != pos {
            return;
        }
        crate::sparkle::seen(host, level, reactor.cuboid.min, reactor.cuboid.max, pos);
        let Some(keys) = KEYS.get() else { return };
        let mut s = State::read(&event.entity.nbt);
        let before = s.clone();
        let faces: Vec<([i32; 3], Direction)> = wall_faces(&reactor.cuboid).filter_map(|p| Some((p, reactor.cuboid.side(p)?))).collect();
        // Logic adapters on activation follow their redstone when it changes (`onPowerChange`).
        let adapters: Vec<[i32; 3]> = faces.iter().map(|(p, _)| *p).filter(|p| level.block(&*host, *p) == Some(keys.adapter)).collect();
        for p in &adapters {
            let Some(be) = host.block_entity(level, *p) else { continue };
            let data = be.data(&*host).unwrap_or_default();
            if !matches!(data.get(&"logic".into()), Some(Tag::String(m)) if m.to_string_lossy() == "activation") {
                continue;
            }
            let powered = level.has_neighbor_signal(&*host, *p);
            let was = matches!(data.get(&"powered".into()), Some(Tag::Byte(1)));
            if was != powered {
                // `canFunction` by the adapter's redstone control (high, low or pulse).
                s.set_active(crate::redstone::can_function(adapter_control(&data), powered, was));
                let mut patch = Compound::new();
                patch.insert("powered".into(), Tag::Byte(i8::from(powered)));
                let _ = be.merge(host, patch);
            }
        }
        let air = ambient(&*host, level, &reactor);
        let now = level.game_time(&*host).unwrap_or(0) as u64;
        // Adapters in an alarm mode give their signal out of the reactor (`getStatusServer`),
        // read before this tick's burn as Mekanism's adapters tick before the structure.
        for p in &adapters {
            let logic = host.block_entity(level, *p).and_then(|be| be.data(&*host)).map_or(0, |d| adapter_logic(&d));
            let out = outputting(logic, &s, &reactor, air).then(|| reactor.cuboid.side(*p)).flatten();
            set_signal(host, level, *p, out, reactor.cuboid.side(*p));
        }
        let roll = (now.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 11) as f64 / (1u64 << 53) as f64;
        let melted = s.run(&reactor, air, roll);
        let (a, b) = (reactor.cuboid.min, reactor.cuboid.max);
        let center = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2, (a[2] + b[2]) / 2];
        // Waste with no room escapes as radiation (`burnFuel`); a meltdown releases the waste tank's ×50.
        crate::radiation::radiate(host, center, s.vented_waste as f64 * crate::radiation::radioactivity(WASTE));
        if melted {
            let heat = s.temperature.unwrap_or(air) * reactor.heat_capacity();
            meltdown(level, reactor.cuboid, heat);
            crate::radiation::radiate(host, center, s.waste as f64 * crate::radiation::radioactivity(WASTE) * crate::radiation::MELTDOWN_MULTIPLIER);
        }
        // Output ports push their chemicals out of their faces.
        let ports: Vec<([i32; 3], Direction)> = faces.iter().copied().filter(|(p, _)| level.block(&*host, *p) == Some(keys.port)).collect();
        for (p, side) in &ports {
            let (id, amount) = match mode(&*host, level, *p).as_str() {
                "output_waste" => (Some(WASTE.to_owned()), &mut s.waste),
                "output_coolant" => (s.heated.clone(), &mut s.heated_amount),
                _ => continue,
            };
            let Some(id) = id.filter(|_| *amount > 0) else { continue };
            let mut tank = crate::chemical::ChemicalTank::new(*amount);
            tank.insert(&id, *amount, false);
            crate::transfer::emit_chemical(host, level, *p, &[*side], &mut tank, *amount);
            *amount = tank.amount;
        }
        if s.heated_amount == 0 {
            s.heated = None;
        }
        // Clients: the corners play the reactor's sound while it burns, the corner draws its
        // coolant and, while burning, its glowing fuel columns (`RenderFissionReactor`).
        let burning = s.burn_rate > 0.0;
        let mut shown = crate::machine_sound::set_flag_in(&mut event.entity.nbt, burning);
        for c in corners(&reactor.cuboid) {
            if c != pos {
                crate::machine_sound::set_flag(host, level, c, burning);
            }
        }
        let glowing = !glow_of(&event.entity.nbt).is_empty();
        if burning != glowing || (burning && now.is_multiple_of(20)) {
            let cols = if burning {
                columns(reactor.cuboid, |p| match level.block(&*host, p) {
                    Some(b) if b == keys.fuel => Inner::Fuel,
                    _ => Inner::Air,
                })
            } else {
                Vec::new()
            };
            shown |= set_glow(&mut event.entity.nbt, &cols);
        }
        if shown {
            host.block_entity_sync(pos);
        }
        // The fill goes out with the block entity's changes, as the boiler's does.
        let valves = crate::mb_render::active_valves(&*host, level, &reactor.cuboid, pos);
        if crate::mb_render::write(&mut event.entity.nbt, &layers(&reactor, &s)) | crate::mb_render::write_valves(&mut event.entity.nbt, &valves) || shown {
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        if s != before {
            for (k, v) in s.write().iter() {
                event.entity.nbt.insert(k.clone(), v.clone());
            }
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let mut tag = crate::mb_render::update_tag(&event.entity.nbt);
        crate::machine_sound::copy_flag(&event.entity.nbt, &mut tag);
        set_glow(&mut tag, &glow_of(&event.entity.nbt));
        Some(tag)
    }

    /// The coolant inside and, while it burns, a full-bright glow round each fuel column up to
    /// the lower part of its control rod (`RenderFissionReactor`).
    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        let draw = &mut *event.draw;
        let cols = glow_of(&event.entity.nbt);
        if !cols.is_empty()
            && let Some(key) = host.fluid_key("mekanism:hydrogen")
        {
            let light = draw.light();
            draw.set_light(0xF0F0);
            for [x, y, z, h] in cols {
                let top = (h as f32 + 0.625) * 0.99;
                let (x, y, z) = (x as f32, y as f32, z as f32);
                let bounds = [x + 0.05, y + 0.01, z + 0.05, x + 0.95, y + top, z + 0.95];
                let _ = draw.fluid_box(&FluidStack::new(key, 1), bounds, mod_api::FluidBoxOptions::new(true, 0.0).with_argb(GLOW_ARGB));
            }
            draw.set_light(light);
        }
        crate::mb_render::submit(host, &event.entity.nbt, draw);
    }

    fn block_entity_render_bounding_box(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntityRenderBoundingBoxEvent<'_>) {
        let cols = glow_of(&event.entity.nbt).into_iter().map(|[x, y, z, h]| [x as f32, y as f32, z as f32, x as f32 + 1.0, y as f32 + h as f32 + 1.0, z as f32 + 1.0]);
        if let Some(b) = crate::mb_render::render_box(&event.entity.nbt, cols) {
            *event.bounds = b;
        }
    }

    /// 0 activate, 1 SCRAM, 2 to 5 the rate limit by -1, -0.1, +0.1, +1 mB/t.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.context.pos;
        if KEYS.get().is_some_and(|k| level.block(&*host, pos) == Some(k.adapter)) {
            let mut fields = (*event.entity).clone();
            if adapter_press(&mut fields.nbt, event.context.id) {
                *event.entity = fields;
            }
            return;
        }
        // `GuiFissionReactorTab`: the stats screen.
        if crate::mb_page::press(host, event.context.player, pos, event.context.id) {
            return;
        }
        let Some(reactor) = reactor_at(&*host, level, pos) else { return };
        let own = pos == reactor.cuboid.min;
        let mut fields = (*event.entity).clone();
        let mut s = if own {
            State::read(&fields.nbt)
        } else {
            State::read(&host.block_entity(level, reactor.cuboid.min).and_then(|e| e.data(&*host)).unwrap_or_default())
        };
        press(&mut s, &reactor, event.context.id);
        if own {
            for (k, v) in s.write().iter() {
                fields.nbt.insert(k.clone(), v.clone());
            }
            *event.entity = fields;
        } else if let Some(corner) = host.block_entity(level, reactor.cuboid.min) {
            let _ = corner.merge(host, s.write());
        }
    }

    fn screen(&self, _: &dyn Host, event: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        if event.block == ADAPTER {
            return Some(mod_api::Screen { width: A_WIDTH, height: 232.0, slots: Vec::new(), inventory_y: 149.0, inventory_x: 17.0, own_background: true, own_labels: true, ..Default::default() });
        }
        Some(mod_api::Screen { width: WIDTH, height: HEIGHT, slots: Vec::new(), inventory_y: 173.0, inventory_x: 17.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if event.block == ADAPTER {
            return adapter_click(event.at, event.right);
        }
        if crate::mb_screen::inside(event.at, STAT_TAB) {
            return Some(crate::mb_page::BUTTON + crate::mb_page::FISSION_STATS as i32);
        }
        BUTTONS.iter().position(|r| crate::mb_screen::inside(event.at, *r)).map(|i| i as i32)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if event.block == ADAPTER {
            adapter_tooltip(host, event);
            return;
        }
        let Some(v) = Shown::read(event.data) else { return };
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        if crate::mb_screen::inside(event.at, STAT_TAB) {
            event.lines.push(tr("reactor.mekanismgenerators.stats", &[]));
            return;
        }
        event.lines.extend(crate::gui::heat_tab_tooltip(host, event.at, v.loss));
        if let Some(i) = graph_column(event.at) {
            // `GuiGraph.updateTooltip`: the hovered column's temperature.
            if let Some(t) = HISTORY.with(|h| h.borrow().0.get(i).copied()) {
                event.lines.push(crate::units::temperature(t as f64 / 100.0));
            }
        }
        let labels = ["fission.mekanismgenerators.coolant_tank", "fission.mekanismgenerators.fuel_tank", "fission.mekanismgenerators.heated_coolant_tank", "fission.mekanismgenerators.waste_tank"];
        for (i, r) in GAUGES.iter().enumerate() {
            if crate::mb_screen::inside(event.at, *r) {
                let t = &v.tanks[i];
                event.lines.push(tr(labels[i], &[]));
                event.lines.push(if t.kind == 0 { tr("gui.mekanism.empty", &[]) } else { format!("{}: {} mB", t.name(host), crate::mb_screen::format(t.amount)) });
            }
        }
        if crate::mb_screen::inside(event.at, BUTTONS[0]) && v.force_disabled {
            event.lines.push(tr("fission.mekanismgenerators.force_disabled", &[]));
        }
        if crate::mb_screen::inside(event.at, TEMP_BAR) {
            event.lines.push(crate::units::temperature(v.temperature));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        if event.block == ADAPTER {
            draw_adapter(host, event);
            return;
        }
        let Some(v) = Shown::read(event.data) else { return };
        let [ox, oy] = event.origin;
        crate::gui::background(&mut *event.draw, event.origin, [WIDTH, HEIGHT], &[], |_| crate::gui::SlotKind::Normal, [17.0, 173.0]);
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        // `GuiFissionReactorTab` on the left edge, `GuiHeatTab` below it.
        crate::gui::side_tab(draw, at(STAT_TAB), true, crate::gui::tab_color::PLAIN, "mekanism:button/stats");
        crate::gui::heat_tab(draw, [ox, oy]);
        for (i, (r, t)) in GAUGES.iter().zip(&v.tanks).enumerate() {
            t.gauge(draw, at(*r), t.tint);
            crate::gui::tank(i as u8);
        }
        let status = tr(if v.active { "boolean.mekanism.active" } else { "boolean.mekanism.disabled" }, &[]);
        let lines = vec![
            tr("status.mekanism.format", &[&status]),
            tr("gui.mekanismgenerators.gas_burning_generator.burn_rate", &[&format!("{}", v.burn_rate)]),
            tr("fission.mekanismgenerators.heating_rate", &[&crate::mb_screen::format(v.boil_rate)]),
            tr("temperature.mekanism.long", &[&crate::units::temperature(v.temperature)]),
            tr("fission.mekanismgenerators.damage", &[&format!("{:.0}%", v.damage)]),
        ];
        crate::mb_screen::inner_screen(draw, at([45.0, 17.0, 105.0, 56.0]), &lines, 0.7);
        let labels = [tr("fission.mekanismgenerators.activate", &[]), tr("fission.mekanismgenerators.scram", &[])];
        let enabled = [!v.active && !v.force_disabled, v.active];
        let colors = [0xFF_00_AA_00, 0xFF_AA_00_00];
        for (i, r) in BUTTONS.iter().enumerate() {
            let r = at(*r);
            draw.fill(r, 0xFF_37_37_37);
            draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], if enabled[i] { 0xFF_C6_C6_C6 } else { 0xFF_8B_8B_8B });
            let scale = 0.8;
            let w = labels[i].chars().count() as f32 * 6.0 * scale;
            draw.text_scaled(&labels[i], [r[0] + (r[2] - w) / 2.0, r[1] + (r[3] - 7.0) / 2.0], if enabled[i] { colors[i] } else { 0xFF_55_55_55 }, false, scale);
        }
        // `GuiBigLight`.
        draw.fill(at([173.0, 76.0, 14.0, 14.0]), if v.active { 0xFF_3C_FE_9A } else { 0xFF_2A_2A_2A });
        // The temperature bar against 1,800 K.
        let bar = at(TEMP_BAR);
        draw.fill(bar, 0xFF_37_37_37);
        let w = ((v.temperature / MAX_DAMAGE_TEMP).clamp(0.0, 1.0) * f64::from(bar[2] - 2.0)) as f32;
        draw.fill([bar[0] + 1.0, bar[1] + 1.0, w, bar[3] - 2.0], if v.temperature >= MIN_DAMAGE_TEMP { 0xFF_FF_38_3C } else { 0xFF_FF_6A_00 });
        // `GuiDoubleGraph` at 5,123: the temperature a tick, scaled to at least 1,600 K.
        let history = HISTORY.with(|h| {
            let mut h = h.borrow_mut();
            h.sample((v.temperature * 100.0).round().max(0.0) as u64);
            h.0.clone()
        });
        let scale = history.iter().copied().max().unwrap_or(0).max(160_000);
        crate::boiler::graph(draw, at(GRAPH), &history, Some(scale));
        // `GuiFissionReactor`: the title at y 5, the inventory label at (6, imageHeight - 92).
        crate::gui::title(draw, [ox, oy], &tr("fission.mekanismgenerators.fission_reactor", &[]), [0.0, WIDTH], 5.0);
        crate::gui::inventory_label(draw, [ox, oy], &tr("container.inventory", &[]), [6.0, HEIGHT - 92.0]);
    }
}

/// The stats screen (`GuiFissionReactorStats`).
pub static STATS_PAGE: crate::mb_page::Page = crate::mb_page::Page {
    id: ID,
    title: "fission.mekanismgenerators.stats",
    size: [S_WIDTH, 166.0],
    draw: draw_stats,
    tooltip: |host, at, data, lines| {
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        if crate::mb_screen::inside(at, STAT_TAB) {
            lines.push(tr("tab.mekanism.main", &[]));
        }
        let Some(v) = Shown::read(data) else { return };
        lines.extend(crate::gui::heat_tab_tooltip(host, at, v.loss));
        if crate::mb_screen::inside(at, BURN_BAR) {
            lines.push(tr("gui.mekanismgenerators.gas_burning_generator.burn_rate", &[&format!("{}", v.burn_rate)]));
        }
    },
    click: |at, _| {
        if crate::mb_screen::inside(at, STAT_TAB) {
            return Some(crate::mb_page::MAIN);
        }
        if crate::mb_screen::inside(at, CHECKMARK) {
            if crate::text_input::has_text(ID) {
                crate::text_input::submit(ID);
            }
        } else {
            crate::text_input::set_focus(ID, crate::mb_screen::inside(at, RATE_FIELD));
        }
        None
    },
    formed: |host, level, pos| reactor_at(host, level, pos).is_some(),
};

/// `GuiFissionReactorStats`: heat and fuel statistics, the burn rate bar and the rate limit
/// field (typed, sent with Enter or its checkmark button).
fn draw_stats(host: &dyn mod_api::ClientHost, draw: &mut dyn mod_api::DrawContext, [ox, oy]: [f32; 2], data: &[i32]) {
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let f = |n: i64| crate::mb_screen::format(n.max(0) as u64);
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    crate::gui::side_tab(draw, at(STAT_TAB), true, crate::gui::tab_color::PLAIN, "mekanism:button/radioactive");
    crate::gui::heat_tab(draw, [ox, oy]);
    crate::gui::title(draw, [ox, oy], &tr("fission.mekanismgenerators.stats", &[]), [0.0, S_WIDTH], 6.0);
    let Some(v) = Shown::read(data) else { return };
    let heading = 0xFF_20_20_80;
    let rows: [(f32, String, u32); 8] = [
        (20.0, tr("fission.mekanismgenerators.heat_statistics", &[]), heading),
        (32.0, tr("fission.mekanismgenerators.heat_capacity", &[&f(v.heat_capacity)]), crate::gui::TEXT),
        (42.0, tr("fission.mekanismgenerators.surface_area", &[&f(i64::from(v.surface))]), crate::gui::TEXT),
        (52.0, tr("fission.mekanismgenerators.boil_efficiency", &[&format!("{}", v.boil_efficiency)]), crate::gui::TEXT),
        (68.0, tr("fission.mekanismgenerators.fuel_statistics", &[]), heading),
        (80.0, tr("fission.mekanismgenerators.max_burn_rate", &[&f(v.max_burn as i64)]), crate::gui::TEXT),
        (90.0, tr("fission.mekanismgenerators.rate_limit", &[&format!("{}", v.rate_limit)]), crate::gui::TEXT),
        (104.0, tr("fission.mekanismgenerators.burn_rate", &[]), crate::gui::TEXT),
    ];
    for (y, text, colour) in rows {
        draw.text_scaled(&text, [ox + 6.0, oy + y], colour, false, 1.0);
    }
    let bar = [ox + BURN_BAR[0], oy + BURN_BAR[1], BURN_BAR[2], BURN_BAR[3]];
    draw.fill(bar, 0xFF_37_37_37);
    let level = if v.max_burn > 0.0 { (v.burn_rate / v.max_burn).min(1.0) } else { 0.0 };
    draw.fill([bar[0] + 1.0, bar[1] + 1.0, (level * f64::from(bar[2] - 2.0)) as f32, bar[3] - 2.0], 0xFF_FF_6A_00);
    let label = tr("fission.mekanismgenerators.set_rate_limit", &[]);
    let w = draw.text_width(&label);
    draw.text(&label, [ox + RATE_FIELD[0] - 2.0 - w, oy + 130.0], crate::gui::TEXT, false);
    // `setMaxLength`: the max burn's digits less one, a point and two decimals.
    let digits = ((v.max_burn as i64 - 1).max(0).to_string().len() + 3).max(4);
    crate::text_input::attach(ID, v.pos, digits, |c| c.is_ascii_digit() || c == '.');
    crate::security::field(draw, at(RATE_FIELD), ID);
    crate::gui::image_button(draw, at(CHECKMARK), "mekanism:button/checkmark", crate::text_input::has_text(ID));
}

/// The stats screen's menu, and its text field's key.
pub const ID: &str = "mekanismgenerators:fission_reactor_stats";

/// A typed rate limit from the stats page (`setRateLimit`, `INJECTION_RATE`): between 0 and the
/// max burn rate, rounded to hundredths; anything else is ignored.
pub fn set_rate_limit(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    let Some(p) = host.player(player) else { return };
    let Some(level) = p.level(&*host) else { return };
    let Some(here) = p.entity().position(&*host) else { return };
    if (0..3).any(|i| (here[i] - f64::from(pos[i]) - 0.5).abs() > 10.0) {
        return;
    }
    let Ok(limit) = text.trim().parse::<f64>() else { return };
    let Some(reactor) = reactor_at(&*host, level, pos) else { return };
    if !(0.0..=reactor.max_burn()).contains(&limit) {
        return;
    }
    let Some(corner) = host.block_entity(level, reactor.cuboid.min) else { return };
    let mut s = State::read(&corner.data(&*host).unwrap_or_default());
    s.set_rate_limit(&reactor, limit);
    let _ = corner.merge(host, s.write());
}

/// The graph's column under `at`, if any.
fn graph_column(at: [f32; 2]) -> Option<usize> {
    let column = (at[0] - GRAPH[0] - 1.0).floor();
    (crate::mb_screen::inside(at, GRAPH) && column >= 0.0).then_some(column as usize)
}

/// The main page's temperature history, one value a tick (50 ms) while it shows.
#[derive(Default)]
struct History(Vec<u64>, Option<std::time::Instant>);

impl History {
    fn sample(&mut self, v: u64) {
        let now = std::time::Instant::now();
        if self.1.is_some_and(|t| now.duration_since(t).as_millis() < 50) {
            return;
        }
        self.1 = Some(now);
        if self.0.len() >= GRAPH[2] as usize - 2 {
            self.0.remove(0);
        }
        self.0.push(v);
    }
}

thread_local! {
    static HISTORY: std::cell::RefCell<History> = std::cell::RefCell::new(History::default());
}

/// A screen button pressed (`GeneratorsGuiInteraction.FISSION_ACTIVE`, `setRateLimit`).
pub fn press(s: &mut State, reactor: &Reactor, id: i32) {
    match id {
        0 => s.set_active(true),
        1 => s.set_active(false),
        2..=5 => {
            let step = [-1.0, -0.1, 0.1, 1.0][(id - 2) as usize];
            s.set_rate_limit(reactor, s.rate_limit + step);
        }
        _ => {}
    }
}

/// The screen (`GuiFissionReactor`), 195 by 255.
const WIDTH: f32 = 195.0;
const HEIGHT: f32 = 255.0;
const GAUGES: [[f32; 4]; 4] = [[6.0, 13.0, 18.0, 60.0], [25.0, 13.0, 18.0, 60.0], [152.0, 13.0, 18.0, 60.0], [171.0, 13.0, 18.0, 60.0]];
const TEMP_BAR: [f32; 4] = [5.0, 102.0, WIDTH - 12.0, 8.0];
/// `GuiFissionReactorTab` (-26, 6), the heat graph, and the stats page's burn bar and field.
const STAT_TAB: [f32; 4] = [-26.0, 6.0, 26.0, 26.0];
const GRAPH: [f32; 4] = [5.0, 123.0, WIDTH - 10.0, 38.0];
/// The stats screen is as wide as the inventory (`DEFAULT_IMAGE_WIDTH`).
const S_WIDTH: f32 = 176.0;
const BURN_BAR: [f32; 4] = [5.0, 114.0, S_WIDTH - 12.0, 8.0];
const RATE_FIELD: [f32; 4] = [77.0, 128.0, 54.0, 12.0];
/// `GuiTextField.addCheckmarkButton`: a square at the field's right end.
const CHECKMARK: [f32; 4] = [119.0, 128.0, 12.0, 12.0];
/// Activate and SCRAM.
const BUTTONS: [[f32; 4]; 2] = [[6.0, 75.0, 81.0, 16.0], [89.0, 75.0, 81.0, 16.0]];
/// Menu data: active, force disabled, burn rate, rate limit, max burn (thousandths, two slots
/// each), boil rate (four), temperature (hundredths, two), damage
/// (hundredths of a percent, two), then coolant, fuel, heated coolant and waste, then the heat
/// lost to the air (ten-thousandths of a kelvin, two), the stats page's heat capacity (two),
/// fuel surface and boil efficiency (thousandths), and the opened block's position (six, for
/// the rate limit field).
pub const DATA: usize = 16 + 4 * crate::mb_screen::TANK + 2 + 4 + 6;
const D_STATS: usize = 16 + 4 * crate::mb_screen::TANK + 2;
const D_POS: usize = D_STATS + 4;

pub struct Shown {
    pub active: bool,
    pub force_disabled: bool,
    pub burn_rate: f64,
    pub rate_limit: f64,
    pub max_burn: f64,
    pub boil_rate: u64,
    pub temperature: f64,
    pub damage: f64,
    pub tanks: Vec<crate::mb_screen::Tank>,
    pub loss: f64,
    pub heat_capacity: i64,
    pub surface: i32,
    pub boil_efficiency: f64,
    pub pos: [i32; 3],
}

impl Shown {
    pub fn read(d: &[i32]) -> Option<Self> {
        if d.len() < DATA {
            return None;
        }
        let j = |i: usize| crate::machine::join_data(d[i], d[i + 1]) as f64;
        let t = crate::mb_screen::TANK;
        let tanks = (0..4).map(|k| crate::mb_screen::Tank::read(&d[16 + k * t..16 + (k + 1) * t])).collect::<Option<Vec<_>>>()?;
        Some(Shown {
            active: d[0] != 0,
            force_disabled: d[1] != 0,
            burn_rate: j(2) / 1000.0,
            rate_limit: j(4) / 1000.0,
            max_burn: j(6) / 1000.0,
            boil_rate: crate::mb_screen::join64(&d[8..12]),
            temperature: j(12) / 100.0,
            damage: j(14) / 100.0,
            tanks,
            loss: j(16 + 4 * t) / 10_000.0,
            heat_capacity: crate::machine::join_data(d[D_STATS], d[D_STATS + 1]),
            surface: d[D_STATS + 2],
            boil_efficiency: f64::from(d[D_STATS + 3]) / 1000.0,
            pos: std::array::from_fn(|i| (d[D_POS + 2 * i] << 16) | (d[D_POS + 2 * i + 1] & 0xFFFF)),
        })
    }
}

/// The screen's data for a reactor in state `s` at `temperature`.
pub fn values(s: &State, reactor: &Reactor, temperature: f64) -> Vec<i32> {
    let mut v = vec![i32::from(s.active), i32::from(s.force_disabled)];
    for x in [s.burn_rate * 1000.0, s.rate_limit * 1000.0, reactor.max_burn() * 1000.0] {
        v.extend(crate::machine::split_data(x.round() as i64));
    }
    v.extend(crate::mb_screen::split64(s.boil_rate));
    v.extend(crate::machine::split_data((temperature * 100.0).round() as i64));
    v.extend(crate::machine::split_data((s.damage / MAX_DAMAGE * 10_000.0).round() as i64));
    let chem = |id: &str, amount: u64, capacity: u64| crate::mb_screen::Tank {
        kind: if amount > 0 { 2 } else { 0 },
        amount,
        capacity,
        tint: crate::chemical::tint(id),
        id: id.to_owned(),
    };
    let coolant = match s.coolant.as_deref().filter(|_| s.coolant_amount > 0) {
        Some(WATER) => crate::mb_screen::Tank { kind: 1, amount: s.coolant_amount, capacity: reactor.coolant_capacity(), tint: crate::chem_machines::fluid_tint(WATER), id: WATER.into() },
        Some(c) => chem(c, s.coolant_amount, reactor.coolant_capacity()),
        None => crate::mb_screen::Tank { capacity: reactor.coolant_capacity(), ..Default::default() },
    };
    v.extend(coolant.write());
    v.extend(chem(FUEL, s.fuel, reactor.fuel_capacity()).write());
    v.extend(chem(s.heated.as_deref().unwrap_or(STEAM), s.heated_amount, reactor.heated_capacity()).write());
    v.extend(chem(WASTE, s.waste, reactor.fuel_capacity()).write());
    v.extend(crate::machine::split_data((s.loss * 10_000.0).round().clamp(0.0, i64::MAX as f64) as i64));
    // `GuiFissionReactorStats`: heat capacity as a whole number, boil efficiency to thousandths.
    v.extend(crate::machine::split_data(reactor.heat_capacity() as i64));
    v.push(reactor.surface as i32);
    v.push((reactor.boil_efficiency() * 1000.0).round() as i32);
    v.extend([0; 6]);
    v
}

fn show(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], event: &mut BlockEntityTickEvent<'_>) {
    let Some(reactor) = reactor_at(&*host, level, pos) else {
        crate::mb_page::close(host, pos);
        return;
    };
    let s = if pos == reactor.cuboid.min {
        State::read(&event.entity.nbt)
    } else {
        State::read(&host.block_entity(level, reactor.cuboid.min).and_then(|e| e.data(&*host)).unwrap_or_default())
    };
    let t = s.temperature.unwrap_or_else(|| ambient(&*host, level, &reactor));
    let mut v = values(&s, &reactor, t);
    for (i, c) in pos.into_iter().enumerate() {
        v[D_POS + 2 * i] = c >> 16;
        v[D_POS + 2 * i + 1] = c & 0xFFFF;
    }
    crate::mb_page::update(host, pos, &v);
    if event.entity.data.len() < DATA {
        event.entity.data.resize(DATA, 0);
    }
    if event.entity.data[..DATA] != v[..] {
        event.entity.data[..DATA].copy_from_slice(&v);
        *event.reply = mod_api::BlockEntityTickReply::Changed;
    }
}

/// A meltdown under way (`Meltdown`): Mekanism keeps them in the level's data.
struct Meltdown {
    level: LevelRef,
    bounds: Cuboid,
    magnitude: f64,
    ticks: u32,
    wall: bool,
}

static MELTDOWNS: Mutex<Vec<Meltdown>> = Mutex::new(Vec::new());
static RANDOM: Mutex<u64> = Mutex::new(0x2545_F491_4F6C_DD1D);

fn meltdown(level: LevelRef, bounds: Cuboid, magnitude: f64) {
    MELTDOWNS.lock().unwrap().push(Meltdown { level, bounds, magnitude, ticks: 0, wall: false });
}

/// A xorshift step: Mekanism's rolls come from the level's random source.
fn next_random() -> u64 {
    let mut r = RANDOM.lock().unwrap();
    *r ^= *r << 13;
    *r ^= *r >> 7;
    *r ^= *r << 17;
    *r
}

/// One server tick of every meltdown (`Meltdown.update`): about every tenth tick, while the
/// heat makes it likely, an explosion of radius 8 with fire at a random block of the reactor; the
/// first also breaks the wall block nearest it. Each lasts five seconds.
pub fn tick_meltdowns(host: &mut dyn ServerHost) {
    let mut list = std::mem::take(&mut *MELTDOWNS.lock().unwrap());
    for m in &mut list {
        m.ticks += 1;
        let roll = (next_random() >> 11) as f64 / (1u64 << 53) as f64;
        if !next_random().is_multiple_of(10) || roll >= m.magnitude * EXPLOSION_CHANCE {
            continue;
        }
        let (a, b) = (m.bounds.min, m.bounds.max);
        let pick = |i: usize| a[i] + (next_random() % (b[i] - a[i] + 1) as u64) as i32;
        let at = [pick(0), pick(1), pick(2)];
        let center = [f64::from(at[0]), f64::from(at[1]), f64::from(at[2])];
        let _ = m.level.explode(host, None, center, MELTDOWN_RADIUS, true, mod_api::ExplosionInteraction::Block, mod_api::ExplosionSettings::default());
        if !m.wall {
            // `getCloserWall` on each axis: a corner of the reactor.
            let wall: Vec<i32> = (0..3).map(|i| if (center[i] - f64::from(a[i])).abs() < (center[i] - f64::from(b[i])).abs() { a[i] } else { b[i] }).collect();
            let _ = m.level.destroy_block(host, [wall[0], wall[1], wall[2]], true, None, false);
            m.wall = true;
        }
    }
    list.retain(|m| m.ticks < MELTDOWN_TICKS);
    MELTDOWNS.lock().unwrap().extend(list);
}

fn wall_faces(c: &Cuboid) -> impl Iterator<Item = [i32; 3]> + '_ {
    let (a, b) = (c.min, c.max);
    (a[0]..=b[0]).flat_map(move |x| (a[1]..=b[1]).flat_map(move |y| (a[2]..=b[2]).map(move |z| [x, y, z]))).filter(|p| c.side(*p).is_some())
}

/// `FissionReactorLogic`, in Mekanism's order, saved as `logic`.
pub const LOGIC: [&str; 6] = ["disabled", "activation", "temperature", "critical_waste_level", "damaged", "depleted"];
/// `fissionExcessWasteRatio`'s default.
pub const EXCESS_WASTE_RATIO: f64 = 0.9;

fn adapter_logic(nbt: &Compound) -> usize {
    match nbt.get(&"logic".into()) {
        Some(Tag::String(m)) => LOGIC.iter().position(|l| *l == m.to_string_lossy()).unwrap_or(0),
        _ => 0,
    }
}

/// The adapter's menu and screen (`GuiFissionReactorLogicAdapter`, 20 wider than the default).
pub const ADAPTER: &str = "mekanismgenerators:fission_reactor_logic_adapter";
const A_WIDTH: f32 = 196.0;
/// Adapter menu data: the logic, the status (idle, outputting, powered), the redstone control.
pub const A_DATA: usize = 3;
/// Menu buttons: 20 + i picks the logic.
const A_LOGIC_BUTTON: i32 = 20;
/// `GuiElementHolder` 26,31 130×90, four buttons of 128×22 from 27,32, the scroll bar at 156,31.
const A_HOLDER: [f32; 4] = [26.0, 31.0, 130.0, 90.0];
const A_SHOWN: usize = 4;
const A_SCROLL: [f32; 4] = [156.0, 31.0, 14.0, 90.0];

fn a_button(row: usize) -> [f32; 4] {
    [27.0, 32.0 + 22.0 * row as f32, 128.0, 22.0]
}

/// `FissionReactorLogic`'s icons (gunpowder, flint and steel, redstone) and colours.
static ICONS: OnceLock<[mod_api::ItemKey; 3]> = OnceLock::new();
const LOGIC_COLOR: [u32; 6] = [0xFF_40_40_40, 0xFF_30_FF_F9, 0xFF_FF_38_3C, 0xFF_FF_38_3C, 0xFF_FF_38_3C, 0xFF_FF_38_3C];

/// The adapter's redstone control: high, low or pulse (`supportsMode` refuses disabled, which
/// `supportedOrNextType` turns into high).
fn adapter_control(nbt: &Compound) -> usize {
    crate::redstone::mode(nbt).max(1)
}

fn adapter_can_function(nbt: &Compound) -> bool {
    crate::redstone::can_function(adapter_control(nbt), crate::redstone::powered(nbt), false)
}

/// A press on the adapter's screen: a logic, or the redstone tab cycling past disabled.
fn adapter_press(nbt: &mut Compound, id: i32) -> bool {
    if (A_LOGIC_BUTTON..A_LOGIC_BUTTON + LOGIC.len() as i32).contains(&id) {
        nbt.insert("logic".into(), Tag::String(LOGIC[(id - A_LOGIC_BUTTON) as usize].into()));
        return true;
    }
    let now = adapter_control(nbt);
    let next = match id {
        crate::redstone::button::NEXT => now % 3 + 1,
        crate::redstone::button::PREVIOUS => (now + 1) % 3 + 1,
        _ => return false,
    };
    crate::redstone::set_mode(nbt, next);
    true
}

thread_local! {
    /// The first logic shown in the adapter's list, and when its screen was last drawn.
    static A_TOP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static A_DRAWN: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

fn adapter_click(at: [f32; 2], right: bool) -> Option<i32> {
    if let Some(id) = crate::redstone::click(A_WIDTH, at, right) {
        return Some(id);
    }
    if crate::mb_screen::inside(at, A_SCROLL) {
        // The bar jumps to where it was pressed.
        let f = ((at[1] - A_SCROLL[1]) / A_SCROLL[3]).clamp(0.0, 1.0);
        A_TOP.with(|t| t.set((f * (LOGIC.len() - A_SHOWN) as f32).round() as usize));
        return None;
    }
    let top = A_TOP.with(|t| t.get());
    (0..A_SHOWN).find(|row| crate::mb_screen::inside(at, a_button(*row))).map(|row| A_LOGIC_BUTTON + (top + row) as i32)
}

/// The mouse wheel over the adapter's screen scrolls its list.
pub fn scrolled(event: &mut mod_api::ScreenMouseScrolledPreEvent<'_>) -> mod_api::Flow {
    if !A_DRAWN.with(|d| d.get()).is_some_and(|t| t.elapsed().as_millis() < 250) {
        return mod_api::Flow::Continue;
    }
    let by: isize = if event.scroll[1] > 0.0 { -1 } else if event.scroll[1] < 0.0 { 1 } else { 0 };
    A_TOP.with(|t| t.set(t.get().saturating_add_signed(by).min(LOGIC.len() - A_SHOWN)));
    mod_api::Flow::Cancel
}

fn adapter_tooltip(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
    let d = event.data;
    if d.len() < A_DATA {
        return;
    }
    if let Some(line) = crate::redstone::tooltip(host, A_WIDTH, event.at, d[2].clamp(1, 3) as usize) {
        event.lines.push(line);
        return;
    }
    let top = A_TOP.with(|t| t.get());
    for row in 0..A_SHOWN {
        if crate::mb_screen::inside(event.at, a_button(row)) && top + row < LOGIC.len() {
            let mode = LOGIC[top + row];
            let pct = format!("{}%", (EXCESS_WASTE_RATIO * 100.0).round());
            event.lines.push(crate::mb_screen::tr(host, &format!("description.mekanismgenerators.reactor.logic.{mode}"), &[&pct]));
        }
    }
    crate::gui::screen_tooltip(host, event);
}

fn draw_adapter(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
    A_DRAWN.with(|d| d.set(Some(std::time::Instant::now())));
    let [ox, oy] = event.origin;
    crate::gui::background(&mut *event.draw, event.origin, [A_WIDTH, 232.0], &[], |_| crate::gui::SlotKind::Normal, [17.0, 149.0]);
    let d = event.data;
    if d.len() < A_DATA {
        return;
    }
    let draw = &mut *event.draw;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let logic = (d[0].max(0) as usize).min(LOGIC.len() - 1);
    crate::gui::title(draw, [ox, oy], &tr("block.mekanismgenerators.fission_reactor_logic_adapter", &[]), [0.0, A_WIDTH], 6.0);
    // Mekanism's adapter screen has no inventory; this one shows it, so it gets its label.
    crate::gui::inventory_label(draw, [ox, oy], &tr("container.inventory", &[]), [17.0, 149.0 - 11.0]);
    crate::gui::holder(draw, at(A_HOLDER));
    let top = A_TOP.with(|t| t.get()).min(LOGIC.len() - A_SHOWN);
    for row in 0..A_SHOWN {
        let i = top + row;
        let r = at(a_button(row));
        let colour = LOGIC_COLOR[i];
        let sprite = if i == logic { "mekanism:list/selected" } else { "mekanism:list/base" };
        if !draw.sprite(sprite, [0.0, 0.0, 128.0, 22.0], r, Some(colour)) {
            draw.fill(r, if i == logic { 0xFF_5A_A0_5A } else { 0xFF_C6_C6_C6 });
        }
        crate::gui::slot_frame(draw, [r[0] + 3.0, r[1] + 3.0], crate::gui::SlotKind::Normal);
        if let Some(icons) = ICONS.get() {
            let icon = icons[match i { 0 => 0, 1 => 1, _ => 2 }];
            draw.item_stack(&mod_api::ItemStack::of(icon), [r[0] + 3.0, r[1] + 3.0], 16.0);
        }
        draw.text(&tr(&format!("reactor.mekanismgenerators.logic.{}", LOGIC[i]), &[]), [r[0] + 22.0, r[1] + 7.0], 0xFF_FF_FF_FF, false);
    }
    let scroll = top as f32 / (LOGIC.len() - A_SHOWN) as f32;
    crate::gui::scroll_bar(draw, [ox + A_SCROLL[0] + 5.0, oy + A_SCROLL[1] + 1.0, 4.0, A_SCROLL[3] - 2.0], scroll);
    let mode = tr(&format!("reactor.mekanismgenerators.logic.{}", LOGIC[logic]), &[]);
    let line = tr("reactor.mekanismgenerators.logic.redstone_output_mode", &[&mode]);
    draw.text(&line, [ox + (A_WIDTH - draw.text_width(&line)) / 2.0, oy + 123.0], crate::gui::TEXT, false);
    let status = tr(
        match d[1] {
            1 => "reactor.mekanismgenerators.logic.outputting",
            2 => "reactor.mekanismgenerators.logic.powered",
            _ => "chemical_mode.mekanism.idle",
        },
        &[],
    );
    let line = tr("status.mekanism.format", &[&status]);
    draw.text(&line, [ox + (A_WIDTH - draw.text_width(&line)) / 2.0, oy + 136.0], crate::gui::TEXT, false);
    crate::redstone::draw_tab(draw, event.origin, A_WIDTH, d[2].clamp(1, 3) as usize);
}

/// `getStatusServer() == OUTPUTTING` for a formed reactor in state `s`.
pub fn outputting(logic: usize, s: &State, reactor: &Reactor, air: f64) -> bool {
    match LOGIC.get(logic).copied().unwrap_or("disabled") {
        "temperature" => s.temperature.unwrap_or(air) >= MIN_DAMAGE_TEMP,
        "critical_waste_level" => s.waste >= (reactor.fuel_capacity() as f64 * EXCESS_WASTE_RATIO) as u64,
        "damaged" => s.damage >= MAX_DAMAGE,
        "depleted" => s.fuel == 0,
        _ => false,
    }
}

/// Which adapters give a signal, and out of which side, by dimension.
type Signals = std::collections::HashMap<String, std::collections::HashMap<[i32; 3], Direction>>;
static SIGNALS: std::sync::Mutex<Option<Signals>> = std::sync::Mutex::new(None);

fn signal_side(dimension: &str, pos: [i32; 3]) -> Option<Direction> {
    SIGNALS.lock().unwrap().as_ref()?.get(dimension)?.get(&pos).copied()
}

/// Records an adapter's signal and, on a change, updates the block outside it and that block's
/// neighbours (`onUpdateServer`).
fn set_signal(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], out: Option<Direction>, outside: Option<Direction>) {
    let dimension = host.dimension().to_owned();
    let changed = {
        let mut guard = SIGNALS.lock().unwrap();
        let map = guard.get_or_insert_with(Default::default).entry(dimension).or_default();
        let before = map.get(&pos).copied();
        match out {
            Some(side) => map.insert(pos, side),
            None => map.remove(&pos),
        };
        before != out
    };
    if changed && let Some(state) = level.block_state(&*host, pos) {
        let _ = level.update_neighbors(host, pos, state, mod_api::NeighbourUpdate::Neighbours);
        if let Some(side) = out.or(outside) {
            let n = side.normal();
            let _ = level.update_neighbors(host, [pos[0] + n[0], pos[1] + n[1], pos[2] + n[2]], state, mod_api::NeighbourUpdate::Neighbours);
        }
    }
}

/// The adapter's redstone: a full signal toward the block outside the reactor while its mode
/// holds (`getRedstoneLevel`).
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

/// A sneaking configurator click in a configurating mode: steps a port to its next mode
/// (`TileEntityFissionReactorPort.onSneakRightClick`).
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let keys = KEYS.get()?;
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    if player.entity().is_shift_key_down(&*host) != Some(true) {
        return None;
    }
    let block = level.block(&*host, pos)?;
    let json = if block == keys.port {
        let (next, color) = match mode(&*host, level, pos).as_str() {
            "input" => ("output_waste", "#A17649"),
            "output_waste" => ("output_coolant", "#00F3D0"),
            _ => ("input", "#75FF89"),
        };
        host.set_block_property(pos, "mode", next);
        format!("{{\"translate\":\"fission.mekanismgenerators.port_mode_change\",\"color\":\"gray\",\"with\":[{{\"translate\":\"fission.mekanismgenerators.port_mode_{next}\",\"color\":\"{color}\"}}]}}")
    } else {
        return None;
    };
    crate::configurator::actionbar(host, player, &json);
    Some(InteractionResult::Success)
}

pub fn register(r: &mut dyn Registrar) {
    let g = |r: &mut dyn Registrar, n: &str| r.block_key(&format!("mekanismgenerators:{n}"));
    let keys = Keys {
        casing: {
            let casing = g(r, "fission_reactor_casing");
            crate::cuboid::register_pattern("fission", casing);
            casing
        },
        port: g(r, "fission_reactor_port"),
        adapter: g(r, "fission_reactor_logic_adapter"),
        glass: [r.block_key("mekanism:structural_glass"), r.block_key("mekanismgenerators:reactor_glass")],
        fuel: g(r, "fission_fuel_assembly"),
        rod: g(r, "control_rod_assembly"),
        air: [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")],
    };
    r.block_part(keys.adapter, AdapterSignal);
    let _ = KEYS.set(keys);
    let _ = ICONS.set([r.item_key("minecraft:gunpowder"), r.item_key("minecraft:flint_and_steel"), r.item_key("minecraft:redstone")]);
    for name in ["fission_reactor_casing", "fission_reactor_port", "fission_reactor_logic_adapter"] {
        let id = format!("mekanismgenerators:{name}");
        let block = r.block_key(&id);
        // Horizon menus have at least one slot; the screen leaves it out, so nothing reaches it.
        let menu = if name == "fission_reactor_logic_adapter" { ADAPTER } else { "mekanismgenerators:fission_reactor" };
        r.block_container(&block, mod_api::ModContainer { slots: 1, menu: Some(menu.to_owned()), ..Default::default() });
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, ReactorBlock).expect("mekanism fission type");
        crate::config::ber_range(r, &kind);
        crate::machine_sound::attach(r, &kind, &id);
        if name == "fission_reactor_port" {
            r.block_entity_capability_offer(&FLUIDS, &kind, crate::transfer::always(|at| Box::new(Water { at }) as Box<dyn ResourceHandler<FluidResource>>));
            crate::transfer::provide_chemical(r, &kind, |_| true, |at| Chemicals { at });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn logic_adapter_modes_alarm_as_mekanism() {
        let reactor = Reactor { cuboid: Cuboid { min: [0, 0, 0], max: [4, 4, 4] }, assemblies: 3, surface: 14 };
        let at = |name: &str| LOGIC.iter().position(|l| *l == name).unwrap();
        let calm = State { fuel: 100, temperature: Some(300.0), ..State::default() };
        for (logic, name) in LOGIC.iter().enumerate() {
            assert!(!outputting(logic, &calm, &reactor, 300.0), "{name}");
        }
        assert!(outputting(at("temperature"), &State { temperature: Some(1_200.0), ..calm.clone() }, &reactor, 300.0));
        // 90% of the waste tank (the fuel tank's size).
        let full = (reactor.fuel_capacity() as f64 * 0.9) as u64;
        assert!(outputting(at("critical_waste_level"), &State { waste: full, ..calm.clone() }, &reactor, 300.0));
        assert!(!outputting(at("critical_waste_level"), &State { waste: full - 1, ..calm.clone() }, &reactor, 300.0));
        assert!(outputting(at("damaged"), &State { damage: 100.0, ..calm.clone() }, &reactor, 300.0));
        assert!(outputting(at("depleted"), &State { fuel: 0, ..calm.clone() }, &reactor, 300.0));
        // Activation drives the reactor; it gives no signal.
        assert!(!outputting(at("activation"), &State { fuel: 0, ..calm }, &reactor, 300.0));
    }

    #[test]
    fn the_rate_limit_sets_the_burn_and_the_screen_reads_it_back() {
        let reactor = Reactor { cuboid: Cuboid { min: [0, 0, 0], max: [4, 4, 4] }, assemblies: 3, surface: 14 };
        let mut s = State { fuel: 8_000, active: true, ..State::default() };
        press(&mut s, &reactor, 5);
        press(&mut s, &reactor, 5);
        press(&mut s, &reactor, 3);
        assert!((s.rate_limit - 2.0).abs() < 1e-9);
        // At most the reactor's max burn (one a fuel assembly).
        press(&mut s, &reactor, 5);
        press(&mut s, &reactor, 5);
        assert!((s.rate_limit - 3.0).abs() < 1e-9);
        s.run(&reactor, 300.0, 0.5);
        assert!((s.burn_rate - 3.0).abs() < 1e-9);
        press(&mut s, &reactor, 1);
        assert!(!s.active);
        let v = Shown::read(&values(&s, &reactor, 512.5)).unwrap();
        assert!((v.rate_limit - 3.0).abs() < 1e-9 && (v.max_burn - 3.0).abs() < 1e-9 && (v.burn_rate - 3.0).abs() < 1e-9);
        assert!((v.temperature - 512.5).abs() < 1e-9);
        assert_eq!((v.active, v.tanks[1].amount, v.tanks[0].kind), (false, s.fuel, 0));
    }

    fn reactor(inside: &HashMap<[i32; 3], Inner>) -> Option<Reactor> {
        shape(Cuboid { min: [0, 0, 0], max: [4, 4, 4] }, |p| inside.get(&p).copied().unwrap_or(Inner::Air))
    }

    #[test]
    fn each_fuel_column_is_unbroken_with_one_control_rod_right_on_top() {
        let mut w = HashMap::from([([2, 1, 2], Inner::Fuel), ([2, 2, 2], Inner::Fuel), ([2, 3, 2], Inner::Rod)]);
        let r = reactor(&w).expect("forms");
        assert_eq!((r.assemblies, r.surface), (2, 10));
        assert!((r.boil_efficiency() - 1.0).abs() < 1e-9);
        assert_eq!(r.fuel_capacity(), 16_000);
        // 5 × 5 × 5 less 3 × 3 × 3 inside: 98 walls.
        assert!((r.heat_capacity() - 98_000.0).abs() < 1e-9);
        // A neighbouring column: four assemblies of two each in a 2 by 2 block share faces.
        w.extend([([1, 1, 2], Inner::Fuel), ([1, 2, 2], Inner::Fuel), ([1, 3, 2], Inner::Rod)]);
        assert_eq!(reactor(&w).unwrap().surface, 16);
        // A rod without fuel, fuel without a rod, a gap under the rod.
        assert_eq!(reactor(&HashMap::from([([2, 3, 2], Inner::Rod)])), None);
        assert_eq!(reactor(&HashMap::from([([2, 1, 2], Inner::Fuel)])), None);
        assert_eq!(reactor(&HashMap::from([([2, 1, 2], Inner::Fuel), ([2, 3, 2], Inner::Rod)])), None);
        assert_eq!(reactor(&HashMap::new()), None);
    }

    #[test]
    fn burning_heats_it_and_water_carries_the_heat_off_as_steam() {
        let r = reactor(&HashMap::from([([2, 1, 2], Inner::Fuel), ([2, 2, 2], Inner::Rod)])).unwrap();
        let mut s = State { fuel: 8_000, coolant: Some(WATER.into()), coolant_amount: 1_000_000, ..State::default() };
        // Off: nothing burns.
        s.run(&r, 300.0, 0.5);
        assert_eq!((s.fuel, s.burn_rate), (8_000, 0.0));
        s.set_active(true);
        for _ in 0..10 {
            s.run(&r, 300.0, 0.5);
        }
        // 0.1 mB a tick: about 1 mB of fuel gone and 1 mB of waste after ten ticks (fractions
        // carried as Mekanism does), 1,000,000 heat.
        assert!((s.fuel as f64 + s.burn_remaining - 7_999.0).abs() < 1e-6);
        assert!((s.waste as f64 + s.partial_waste - 1.0).abs() < 1e-6);
        let t = s.temperature.unwrap();
        assert!((t - (300.0 + 1_000_000.0 / 98_000.0)).abs() < 0.05, "{t}");
        // Hot enough: the heat over 373.15 K goes into steam at 50 a mB, half of it usable.
        s.temperature = Some(400.0);
        s.run(&r, 300.0, 0.5);
        let heat = (400.0 + 100_000.0 / 98_000.0 - BOIL_TEMP) * 98_000.0 * 0.5;
        assert_eq!(s.boil_rate, (heat / 50.0) as u64);
        assert_eq!(s.heated.as_deref(), Some(STEAM));
        assert_eq!(State::read(&s.write()), s);
    }

    #[test]
    fn heat_over_twelve_hundred_kelvin_damages_it_until_it_melts_down() {
        let r = reactor(&HashMap::from([([2, 1, 2], Inner::Fuel), ([2, 2, 2], Inner::Rod)])).unwrap();
        let mut s = State { temperature: Some(1_800.0), active: true, heated: Some(STEAM.into()), heated_amount: 500, ..State::default() };
        assert!(!s.run(&r, 300.0, 0.5));
        assert!((s.damage - 0.15).abs() < 0.01);
        // Fully damaged and hot: a roll under damage / 100 × 0.001 melts it down, losing its
        // steam and switching it off.
        s.damage = MAX_DAMAGE;
        s.temperature = Some(1_800.0);
        assert!(!s.run(&r, 300.0, 0.5));
        assert!(s.run(&r, 300.0, 0.0));
        assert!(!s.active && s.heated_amount == 0);
        // Cooler, it repairs.
        let damaged = s.damage;
        s.temperature = Some(300.0);
        assert!(!s.run(&r, 300.0, 0.0));
        assert!(s.damage < damaged);
    }
}
