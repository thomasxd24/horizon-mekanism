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
//! pushes steam or superheated sodium. A logic adapter switched to activation (a sneaking
//! configurator click steps it between disabled and activation) turns the reactor on and off
//! with redstone. The reactor keeps its state in its lowest corner; a plain click on a casing,
//! port or adapter says what it holds, where Mekanism opens a screen.

use crate::chemical::ChemicalStack;
use crate::cuboid::{self, Cell, Cuboid};
use crate::transfer::{ChemicalHandler, CHEMICAL};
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
        WATER => Some((STEAM, 10.0 / 0.2, 0.5)),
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

/// The reactor's tanks, heat and switches.
#[derive(Clone, Debug, Default, PartialEq)]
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
    /// The last tick's burn and boil rates, for the click.
    pub burn_rate: f64,
    pub boil_rate: u64,
    /// Waste made this tick that didn't fit the tank (not saved).
    pub vented_waste: u64,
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
            burn_rate: double("burn_rate"),
            boil_rate: long("boil_rate"),
            vented_waste: 0,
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
        ] {
            crate::heat::put_double(&mut c, k, v);
        }
        c.insert("active".into(), Tag::Byte(i8::from(self.active)));
        c.insert("force_disabled".into(), Tag::Byte(i8::from(self.force_disabled)));
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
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
            let burn = DEFAULT_RATE.min(stored).min(reactor.max_burn());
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
        // `simulateEnvironment`.
        t -= (t - ambient) / LOSS_INVERSE;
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
    corner.merge_data(host, state.write()).is_ok()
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
        if save(host, corner, &s) { went as u32 } else { 0 }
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

struct ReactorBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for ReactorBlock {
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

fn chem_name(id: &Option<String>) -> String {
    match id.as_deref() {
        Some(WATER) => "{\"translate\":\"block.minecraft.water\"}".to_owned(),
        Some(c) => format!("{{\"translate\":\"chemical.{}\"}}", c.replacen(':', ".", 1)),
        None => "{\"translate\":\"gui.mekanism.empty\"}".to_owned(),
    }
}

/// Says the reactor's state, where Mekanism's screen shows it.
fn say(host: &mut dyn ServerHost, player: mod_api::PlayerRef, pos: [i32; 3]) -> Option<InteractionResult> {
    let level = player.level(&*host)?;
    let (reactor, _, s) = open(host, level, pos)?;
    let t = s.temperature.unwrap_or_else(|| ambient(&*host, level, &reactor));
    let mb = |name: String, have: u64, cap: u64| format!("{{\"translate\":\"generic.mekanism.stored.mb\",\"with\":[{name},\"{have} / {cap}\"]}}");
    let json = format!(
        "[{{\"translate\":\"fission.mekanismgenerators.fission_reactor\",\"color\":\"gray\"}},\" (\",{{\"translate\":\"{}\"}},\"): \",{{\"translate\":\"temperature.mekanism.short\",\"with\":[\"{:.1} K\"]}},\", \",{{\"translate\":\"fission.mekanismgenerators.damage\",\"with\":[\"{}%\"]}},\", \",{},\", \",{},\", \",{},\", \",{},\", \",{{\"translate\":\"fission.mekanismgenerators.burn_rate\"}},\" {} mB/t, \",{{\"translate\":\"fission.mekanismgenerators.heating_rate\",\"with\":[\"{}\"]}}]",
        if s.active { "boolean.mekanism.active" } else { "reactor.mekanismgenerators.logic.disabled" },
        t,
        (s.damage / MAX_DAMAGE * 100.0).round(),
        mb(chem_name(&Some(FUEL.into())), s.fuel, reactor.fuel_capacity()),
        mb(chem_name(&s.coolant), s.coolant_amount, reactor.coolant_capacity()),
        mb(chem_name(&s.heated), s.heated_amount, reactor.heated_capacity()),
        mb(chem_name(&Some(WASTE.into())), s.waste, reactor.fuel_capacity()),
        s.burn_rate,
        s.boil_rate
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
        event.ticks = event.block == "mekanismgenerators:fission_reactor_casing";
    }

    /// The casing at the lowest corner runs the reactor through its own tick data.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let part = |p: [i32; 3]| matches!(cell_at(&*host, level, p), Cell::Frame | Cell::Face);
        if part([pos[0] - 1, pos[1], pos[2]]) || part([pos[0], pos[1] - 1, pos[2]]) || part([pos[0], pos[1], pos[2] - 1]) {
            return;
        }
        let Some(reactor) = reactor_at(&*host, level, pos) else { return };
        if reactor.cuboid.min != pos {
            return;
        }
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
            if matches!(data.get(&"powered".into()), Some(Tag::Byte(1))) != powered {
                s.set_active(powered);
                let mut patch = Compound::new();
                patch.insert("powered".into(), Tag::Byte(i8::from(powered)));
                let _ = be.merge_data(host, patch);
            }
        }
        let air = ambient(&*host, level, &reactor);
        let now = level.game_time(&*host).unwrap_or(0) as u64;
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
        if s != before {
            for (k, v) in s.write().iter() {
                event.entity.nbt.insert(k.clone(), v.clone());
            }
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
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

/// A sneaking configurator click in a configurating mode: steps a port to its next mode
/// (`TileEntityFissionReactorPort.onSneakRightClick`), or a logic adapter between disabled and
/// activation (Mekanism sets it in the adapter's screen).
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
    } else if block == keys.adapter {
        let be = host.block_entity(level, pos)?;
        let data = be.data(&*host).unwrap_or_default();
        let on = matches!(data.get(&"logic".into()), Some(Tag::String(m)) if m.to_string_lossy() == "activation");
        let next = if on { "disabled" } else { "activation" };
        let mut patch = Compound::new();
        patch.insert("logic".into(), Tag::String(next.into()));
        // Read the redstone afresh once switched on.
        patch.insert("powered".into(), Tag::Byte(0));
        be.merge_data(host, patch).ok()?;
        format!("{{\"translate\":\"tooltip.mekanism.mode\",\"color\":\"gray\",\"with\":[{{\"translate\":\"reactor.mekanismgenerators.logic.{next}\",\"color\":\"#75FF89\"}}]}}")
    } else {
        return None;
    };
    crate::configurator::actionbar(host, player, &json);
    Some(InteractionResult::Success)
}

pub fn register(r: &mut dyn Registrar) {
    let g = |r: &mut dyn Registrar, n: &str| r.block_key(&format!("mekanismgenerators:{n}"));
    let keys = Keys {
        casing: g(r, "fission_reactor_casing"),
        port: g(r, "fission_reactor_port"),
        adapter: g(r, "fission_reactor_logic_adapter"),
        glass: [r.block_key("mekanism:structural_glass"), r.block_key("mekanismgenerators:reactor_glass")],
        fuel: g(r, "fission_fuel_assembly"),
        rod: g(r, "control_rod_assembly"),
        air: [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")],
    };
    let _ = KEYS.set(keys);
    for name in ["fission_reactor_casing", "fission_reactor_port", "fission_reactor_logic_adapter"] {
        let id = format!("mekanismgenerators:{name}");
        let kind = r.block_entity_type(name).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, ReactorBlock).expect("mekanism fission type");
        if name == "fission_reactor_port" {
            r.block_entity_capability(&FLUIDS, &kind, crate::transfer::always(|at| Box::new(Water { at }) as Box<dyn ResourceHandler<FluidResource>>));
            r.block_entity_capability(&CHEMICAL, &kind, crate::transfer::always(|at| Box::new(Chemicals { at }) as Box<dyn ChemicalHandler>));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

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
