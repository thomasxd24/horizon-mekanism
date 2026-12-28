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
//! lowest corner; a plain click on its casing or a valve opens its screen.

use crate::entity_data::EntityData;
use crate::chemical::ChemicalStack;
use crate::cuboid::{self, Cell, Cuboid};
use crate::heat::{self, HeatHandler, HEAT};
use crate::transfer::ChemicalHandler;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, FluidResource, FluidStack, Host, InteractionResult, LevelRef,
    LevelSide, Registrar, ResourceHandler, ServerHost, Tag, Transaction, UseItemOnEvent, FLUIDS,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};

/// `HeatUtils.BASE_BOIL_TEMP`.
pub const BOIL_TEMP: f64 = 373.15;
/// `CASING_HEAT_CAPACITY`, per wall block.
pub const CASING_HEAT_CAPACITY: f64 = 50.0;
/// `HeatAPI.AIR_INVERSE_COEFFICIENT` + `CASING_INVERSE_INSULATION_COEFFICIENT` + `CASING_INVERSE_CONDUCTION_COEFFICIENT`.
const LOSS_INVERSE: f64 = 10_000.0 + 100_000.0 + 1.0;
/// `boilerWaterConductivity`: the `boiler_water_conductivity` setting (`server_config.rs`).
fn water_conductivity() -> f64 {
    crate::server_config::get().boiler_water_conductivity
}
/// `superheatingHeatTransfer`, per element.
fn superheating() -> f64 {
    general::SUPERHEATING_HEAT_TRANSFER.get()
}
/// `maxEnergyPerSteam`, the water's thermal enthalpy.
/// At least 1: Mekanism allows 0, which would divide by zero.
pub fn water_enthalpy() -> f64 {
    crate::config::general::MAX_ENERGY_PER_STEAM.get().max(1) as f64
}
/// `HeatUtils.getSteamEnergyEfficiency`.
const STEAM_EFFICIENCY: f64 = 0.2;
/// `boilerWaterPerTank`, `boilerSteamPerTank`.
use crate::config::general;
const STEAM: &str = "mekanism:steam";
const HOT_SODIUM: &str = "mekanism:superheated_sodium";
const SODIUM: &str = "mekanism:sodium";
/// `boilerHeatedCoolantPerTank`, `boilerCooledCoolantPerTank`.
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
    /// The height of the dispersers' layer.
    pub disperser_y: i32,
    pub elements: u32,
    pub water_volume: u64,
    pub steam_volume: u64,
}

impl Boiler {
    pub fn water_capacity(&self) -> u64 {
        self.water_volume * general::BOILER_WATER_PER_TANK.get() as u64
    }
    pub fn steam_capacity(&self) -> u64 {
        self.steam_volume * general::BOILER_STEAM_PER_TANK.get() as u64
    }
    /// The superheated coolant tank goes with the water cavity, the cooled one with the steam.
    pub fn hot_capacity(&self) -> u64 {
        self.water_volume * general::BOILER_HEATED_COOLANT_PER_TANK.get() as u64
    }
    pub fn cooled_capacity(&self) -> u64 {
        self.steam_volume * general::BOILER_COOLED_COOLANT_PER_TANK.get() as u64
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
        (superheating() * f64::from(self.elements) / water_enthalpy() * STEAM_EFFICIENCY) as u64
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
    Some(Boiler { cuboid, disperser_y: y, elements: elements.len() as u32, water_volume: water_volume as u64, steam_volume })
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
    /// `lastMaxBoil`: what the heat could boil this tick.
    pub max_boil: u64,
    /// Superheated sodium in, sodium out.
    pub hot: u64,
    pub cooled: u64,
    /// `lastEnvironmentLoss`: kelvin lost to the air last tick.
    pub loss: f64,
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
            max_boil: long("max_boil"),
            hot: long("hot"),
            cooled: long("cooled"),
            loss: heat::double(c, "loss").unwrap_or(0.0),
        }
    }

    /// Every key: the patch is merged into the corner's data.
    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        for (k, v) in [("water", self.water), ("steam", self.steam), ("boil_rate", self.boil_rate), ("max_boil", self.max_boil), ("hot", self.hot), ("cooled", self.cooled)] {
            c.insert(k.into(), Tag::Long(v.min(i64::MAX as u64) as i64));
        }
        heat::put_double(&mut c, "temperature", self.temperature.unwrap_or(0.0));
        heat::put_double(&mut c, "loss", self.loss);
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
    }

    /// One tick (`BoilerMultiblockData.tick`): loses heat to the air, then boils what it can.
    pub fn run(&mut self, boiler: &Boiler, ambient: f64) {
        let capacity = boiler.heat_capacity();
        let mut t = self.temperature.unwrap_or(ambient);
        // `simulateEnvironment`.
        let lost = (t - ambient) / LOSS_INVERSE;
        t -= lost;
        self.loss = lost.max(0.0);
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
        self.max_boil = 0;
        if t >= BOIL_TEMP && self.water > 0 {
            let available = ((t - BOIL_TEMP) * capacity * water_conductivity()).min(superheating() * f64::from(boiler.elements));
            let most = (STEAM_EFFICIENCY * available / water_enthalpy()).floor() as u64;
            self.max_boil = most;
            let boiled = most.min(boiler.steam_capacity().saturating_sub(self.steam)).min(self.water);
            if boiled > 0 {
                self.water -= boiled;
                self.steam += boiled;
                t -= boiled as f64 * water_enthalpy() / STEAM_EFFICIENCY / capacity;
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

/// What the corner draws (`RenderThermoelectricBoiler`): the water below the dispersers, the
/// steam above them.
pub fn layers(boiler: &Boiler, s: &State) -> Vec<crate::mb_render::Layer> {
    let (min, max) = (boiler.cuboid.min, boiler.cuboid.max);
    let (length, width) = (max[0] - min[0] - 1, max[2] - min[2] - 1);
    let water_height = boiler.disperser_y - min[1] - 1;
    let steam_from = boiler.disperser_y + 1 - min[1];
    let steam_height = max[1] - 1 - boiler.disperser_y;
    let water = crate::mb_render::Layer::of([1, 1, 1], [length, water_height, width], Some("minecraft:water"), false, s.water, boiler.water_capacity());
    let steam = crate::mb_render::Layer::of([1, steam_from, 1], [length, steam_height, width], Some(STEAM), true, s.steam, boiler.steam_capacity());
    water.into_iter().chain(steam).collect()
}

/// Whether each boiler's elements glow, by dimension and lowest corner.
type HotMap = HashMap<(String, [i32; 3]), bool>;
static HOT: Mutex<Option<HotMap>> = Mutex::new(None);

/// `BoilerMultiblockData.hotMap`: a boiler at or above boiling (less 0.01) lights its
/// superheating elements (`TileEntitySuperheatingElement`, `ACTIVE_LIGHT`). The elements are
/// set when that changes, and when the boiler is first seen.
pub fn is_hot(temperature: f64) -> bool {
    temperature >= BOIL_TEMP - 0.01
}

fn light_elements(host: &mut dyn ServerHost, level: LevelRef, boiler: &Boiler, temperature: f64) {
    let hot = is_hot(temperature);
    let key = (host.dimension().to_owned(), boiler.cuboid.min);
    let was = HOT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert_with(HashMap::new).insert(key, hot);
    if was == Some(hot) {
        return;
    }
    let Some(keys) = KEYS.get() else { return };
    let (a, b) = (boiler.cuboid.min, boiler.cuboid.max);
    for x in a[0] + 1..b[0] {
        for y in a[1] + 1..b[1] {
            for z in a[2] + 1..b[2] {
                let p = [x, y, z];
                if level.block(&*host, p) == Some(keys.element) {
                    crate::active::show(host, level, p, hot);
                }
            }
        }
    }
}

fn open(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<(Boiler, mod_api::BlockEntityRef, State)> {
    let boiler = boiler_at(&*host, level, pos)?;
    let corner = host.block_entity(level, boiler.cuboid.min)?;
    let data = corner.data(&*host).unwrap_or_default();
    Some((boiler, corner, State::read(&data)))
}

fn save(host: &mut dyn ServerHost, corner: mod_api::BlockEntityRef, state: &State) -> bool {
    corner.merge(host, state.write()).is_ok()
}

/// The gauge dropper on tank `index` of the boiler at `pos`, in the screen's order: heated
/// coolant, water, steam, coolant.
pub fn gauge(host: &mut dyn ServerHost, at: (LevelRef, [i32; 3]), index: u8, offer: Option<(&str, bool)>, edit: crate::dropper::Edit<'_>) -> Option<bool> {
    let (boiler, corner, mut s) = open(host, at.0, at.1)?;
    let water = offer.is_some_and(|(id, fluid)| fluid && crate::chem_machines::fluid_in_tag(&*host, id, "minecraft:water"));
    let (id, amount, capacity, fluid, takes) = match index {
        0 => (HOT_SODIUM, &mut s.hot, boiler.hot_capacity(), false, offer == Some((HOT_SODIUM, false))),
        1 => ("minecraft:water", &mut s.water, boiler.water_capacity(), true, water),
        2 => (STEAM, &mut s.steam, boiler.steam_capacity(), false, false),
        3 => (SODIUM, &mut s.cooled, boiler.cooled_capacity(), false, false),
        _ => return None,
    };
    let changed = crate::dropper::on_fixed(id, amount, capacity, fluid, takes, edit);
    Some(changed && save(host, corner, &s))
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

impl crate::transfer::ChemicalPermissions for Chemicals {
    fn can_extract(&self, host: &mut dyn ServerHost, tank: usize) -> bool {
        let level = self.at.level;
        matches!((tank, mode(&*host, level, self.at.pos).as_str()), (0, "output_steam") | (2, "output_coolant"))
            && open(host, level, self.at.pos).is_some()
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
        let level = player.level(&*host)?;
        boiler_at(&*host, level, event.click.pos)?;
        // Any item opens the screen, as an empty hand does.
        Some(InteractionResult::TryWithEmptyHand)
    }

    /// A formed boiler's casing or valve opens its screen (`GuiThermoelectricBoiler`).
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        if boiler_at(&*host, level, event.click.pos).is_some() { None } else { Some(InteractionResult::Pass) }
    }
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
        if crate::mb_cache::due(host, level, "boiler", pos, &event.entity.nbt)
            && let Some(b) = boiler_at(&*host, level, pos)
            && crate::mb_cache::restore(host, level, "boiler", b.cuboid.min, b.cuboid.max, b.cuboid.min, pos, &mut event.entity.nbt)
        {
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        if crate::mb_screen::viewed(host.dimension(), pos) {
            show(host, level, pos, event);
        }
        let is_valve = level.block(&*host, pos) == Some(keys.valve);
        if is_valve {
            // `BoilerMultiblockData.getMultiblockRedstoneLevel`: the water tank's fill.
            let signal = open(host, level, pos).map_or(0, |(b, _, s)| crate::comparator::from_contents(u128::from(s.water), u128::from(b.water_capacity())));
            crate::comparator::report(host, level, pos, signal);
        }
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
        let Some(boiler) = boiler_at(&*host, level, pos) else {
            if crate::mb_render::has(&event.entity.nbt) {
                crate::mb_render::write(&mut event.entity.nbt, &[]);
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
            return;
        };
        let own = pos == boiler.cuboid.min;
        crate::sparkle::seen(host, level, boiler.cuboid.min, boiler.cuboid.max, pos);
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
            light_elements(host, level, &boiler, s.temperature.unwrap_or(air));
            let valves = crate::mb_render::active_valves(&*host, level, &boiler.cuboid, pos);
            if crate::mb_render::write(&mut event.entity.nbt, &layers(&boiler, &s)) | crate::mb_render::write_valves(&mut event.entity.nbt, &valves) {
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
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

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        Some(crate::mb_render::update_tag(&event.entity.nbt))
    }

    /// The water and steam inside (`RenderThermoelectricBoiler`), drawn by the corner.
    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        crate::mb_render::submit(host, &event.entity.nbt, &mut *event.draw);
    }

    /// The contents reach across the structure, not only the corner block.
    fn block_entity_render_bounding_box(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntityRenderBoundingBoxEvent<'_>) {
        if let Some(b) = crate::mb_render::render_box(&event.entity.nbt, []) {
            *event.bounds = b;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen { width: WIDTH, height: 166.0, slots: Vec::new(), inventory_y: 84.0, inventory_x: 29.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if crate::mb_screen::inside(event.at, STAT_TAB) {
            STATS.with(|s| s.set(!s.get()));
            GRAPHS.with(|g| *g.borrow_mut() = Graphs::default());
        }
        None
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let f = crate::mb_screen::format;
        if crate::mb_screen::inside(event.at, STAT_TAB) {
            event.lines.push(tr(if STATS.with(|s| s.get()) { "tab.mekanism.main" } else { "boiler.mekanism.stats" }, &[]));
            return;
        }
        // `GuiHeatTab`: what the boiler loses to the air.
        let lines = crate::gui::heat_tab_tooltip(host, event.at, v.loss);
        if !lines.is_empty() {
            event.lines.extend(lines);
            return;
        }
        if STATS.with(|s| s.get()) {
            // `GuiGraph.updateTooltip`: the value of the hovered column.
            for (r, key, max) in [(BOIL_GRAPH, "boiler.mekanism.boil_rate", false), (MAX_GRAPH, "boiler.mekanism.max_boil", true)] {
                let column = (event.at[0] - r[0] - 1.0).floor() as isize;
                if crate::mb_screen::inside(event.at, r) && column >= 0 {
                    let value = GRAPHS.with(|g| {
                        let g = g.borrow();
                        if max { g.max.get(column as usize).copied() } else { g.boil.get(column as usize).copied() }
                    });
                    if let Some(value) = value {
                        event.lines.push(tr(key, &[&f(value)]));
                    }
                }
            }
            return;
        }
        for (i, (r, label)) in GAUGES.iter().zip(["fission.mekanism.heated_coolant_tank", "boiler.mekanism.water_tank", "boiler.mekanism.steam_tank", "boiler.mekanism.coolant_tank"]).enumerate() {
            if crate::mb_screen::inside(event.at, *r) {
                let t = &v.tanks[i];
                event.lines.push(tr(label, &[]));
                event.lines.push(if t.kind == 0 { tr("gui.mekanism.empty", &[]) } else { format!("{}: {} mB", t.name(host), f(t.amount)) });
            }
        }
        if crate::mb_screen::inside(event.at, BOIL_BAR) {
            event.lines.push(tr("boiler.mekanism.boil_rate", &[&f(v.boil_rate)]));
        }
        if crate::mb_screen::inside(event.at, MAX_BAR) {
            event.lines.push(tr("boiler.mekanism.max_boil", &[&f(v.max_boil)]));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        let [ox, oy] = event.origin;
        crate::gui::background(&mut *event.draw, event.origin, [WIDTH, 166.0], &[], |_| crate::gui::SlotKind::Normal, [29.0, 84.0]);
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let f = crate::mb_screen::format;
        // The stats tab (`GuiBoilerTab`) and the heat tab (`GuiHeatTab`), both on the left edge.
        let stats = STATS.with(|s| s.get());
        let icon = if stats { "mekanism:transmission/chemicals" } else { "mekanism:button/stats" };
        crate::gui::side_tab(draw, at(STAT_TAB), true, crate::gui::tab_color::PLAIN, icon);
        crate::gui::heat_tab(draw, [ox, oy]);
        if stats {
            // `GuiBoilerStats`: the tanks' sizes and what the superheaters can boil.
            // Only the title: the stats screen has no inventory label.
            crate::gui::title(draw, [ox, oy], &tr("boiler.mekanism.stats", &[]), [0.0, WIDTH], 6.0);
            let rows: [(f32, f32, String, u32); 5] = [
                (0.0, 26.0, tr("boiler.mekanism.max_water", &[&f(v.tanks[1].capacity)]), 0xFF_40_40_40),
                (0.0, 35.0, tr("boiler.mekanism.max_steam", &[&f(v.tanks[2].capacity)]), 0xFF_40_40_40),
                (0.0, 49.0, tr("boiler.mekanism.heat_transfer", &[]), 0xFF_20_20_80),
                (6.0, 58.0, tr("boiler.mekanism.heaters", &[&v.elements.to_string()]), 0xFF_40_40_40),
                (0.0, 72.0, tr("boiler.mekanism.capacity", &[&f(v.capacity)]), 0xFF_40_40_40),
            ];
            for (x, y, text, colour) in rows {
                draw.text_scaled(&text, [ox + 8.0 + x, oy + y], colour, false, 1.0);
            }
            let (boil, max) = GRAPHS.with(|g| {
                let mut g = g.borrow_mut();
                g.sample(v.boil_rate, v.max_boil);
                (g.boil.clone(), g.max.clone())
            });
            graph(draw, at(BOIL_GRAPH), &boil, None);
            // Fixed at what the superheaters could heat, before the steam efficiency.
            graph(draw, at(MAX_GRAPH), &max, Some((superheating() * v.elements as f64 / water_enthalpy()) as u64));
            return;
        }
        for (i, (r, t)) in GAUGES.iter().zip(&v.tanks).enumerate() {
            t.gauge(draw, at(*r), t.tint);
            crate::gui::tank(i as u8);
        }
        let bar = |draw: &mut dyn mod_api::DrawContext, r: [f32; 4], level: f64| {
            let r = at(r);
            draw.fill(r, 0xFF_37_37_37);
            let h = (level.clamp(0.0, 1.0) * f64::from(r[3] - 2.0)) as f32;
            draw.fill([r[0] + 1.0, r[1] + r[3] - 1.0 - h, r[2] - 2.0, h], 0xFF_FF_6A_00);
        };
        bar(draw, BOIL_BAR, if v.max_boil == 0 { 0.0 } else { v.boil_rate as f64 / v.max_boil as f64 });
        bar(draw, MAX_BAR, if v.capacity == 0 { 0.0 } else { v.max_boil as f64 / v.capacity as f64 });
        let lines = vec![
            tr("temperature.mekanism.long", &[&crate::units::temperature(v.temperature)]),
            tr("boiler.mekanism.boil_rate", &[&f(v.boil_rate)]),
            tr("boiler.mekanism.max_boil", &[&f(v.max_boil)]),
        ];
        crate::mb_screen::inner_screen(draw, at([54.0, 23.0, 110.0, 40.0]), &lines, 0.7);
        // `GuiThermoelectricBoiler`: the title at y 5, the inventory label at (29, 74).
        crate::gui::title(draw, [ox, oy], &tr("boiler.mekanism.thermoelectric_boiler", &[]), [0.0, WIDTH], 5.0);
        crate::gui::inventory_label(draw, [ox, oy], &tr("container.inventory", &[]), [29.0, 74.0]);
    }
}

/// The screen (`GuiThermoelectricBoiler`), 218 wide: superheated sodium and water gauges on the
/// left, steam and sodium on the right, a boil rate bar and a max boil bar.
const WIDTH: f32 = 218.0;
const GAUGES: [[f32; 4]; 4] = [[6.0, 13.0, 18.0, 60.0], [26.0, 13.0, 18.0, 60.0], [174.0, 13.0, 18.0, 60.0], [194.0, 13.0, 18.0, 60.0]];
const BOIL_BAR: [f32; 4] = [44.0, 13.0, 8.0, 60.0];
const MAX_BAR: [f32; 4] = [166.0, 13.0, 8.0, 60.0];
/// `GuiBoilerTab` (`GuiTabElementType`: the left edge at 6), `GuiHeatTab` on the left at 109.
const STAT_TAB: [f32; 4] = [-26.0, 6.0, 26.0, 26.0];

/// The stats page's graphs (`GuiLongGraph`): boil rate at 7,82 and max boil at 7,121.
const BOIL_GRAPH: [f32; 4] = [7.0, 82.0, 162.0, 38.0];
const MAX_GRAPH: [f32; 4] = [7.0, 121.0, 162.0, 38.0];
/// One column per value inside the border.
const GRAPH_COLUMNS: usize = 160;

thread_local! {
    /// Whether this client shows the stats page (`GuiBoilerStats`).
    static STATS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GRAPHS: std::cell::RefCell<Graphs> = std::cell::RefCell::new(Graphs::default());
}

/// The values the graphs have seen, one a tick (50 ms) while the page is open.
#[derive(Default)]
struct Graphs {
    boil: Vec<u64>,
    max: Vec<u64>,
    last: Option<std::time::Instant>,
}

impl Graphs {
    fn sample(&mut self, boil: u64, max: u64) {
        let now = std::time::Instant::now();
        if self.last.is_some_and(|t| now.duration_since(t).as_millis() < 50) {
            return;
        }
        self.last = Some(now);
        for (list, v) in [(&mut self.boil, boil), (&mut self.max, max)] {
            if list.len() == GRAPH_COLUMNS {
                list.remove(0);
            }
            list.push(v);
        }
    }
}

/// `GuiGraph.drawBackground` on an inner screen: each value a column, its top a bright pixel and
/// its body fading in from the left; the scale is `fixed` or the largest value seen (at least 10).
pub(crate) fn graph(draw: &mut dyn mod_api::DrawContext, r: [f32; 4], values: &[u64], fixed: Option<u64>) {
    crate::mb_screen::inner_screen(draw, r, &[], 1.0);
    let scale = fixed.unwrap_or_else(|| values.iter().copied().max().unwrap_or(0).max(10)).max(1);
    let height = r[3] - 2.0;
    let size = values.len().max(1) as f32;
    for (i, v) in values.iter().enumerate() {
        let h = ((*v).min(scale) as f64 * f64::from(height) / scale as f64) as i32 as f32;
        let x = r[0] + 1.0 + i as f32;
        let y = r[1] + 1.0 + height - h;
        let alpha = ((0.2 + 0.8 * i as f32 / size) * 255.0) as u32;
        draw.fill([x, y, 1.0, h], alpha << 24 | 0x24_AF_5A);
        draw.fill([x, y, 1.0, 1.0], 0xFF_28_FF_74);
    }
}

/// Menu data: temperature (hundredths of a kelvin), boil rate, max boil, boil capacity (two
/// slots each), the four tanks, then the superheaters (two slots) and the heat lost to the air
/// (ten-thousandths of a kelvin, two slots).
pub const DATA: usize = 8 + 4 * crate::mb_screen::TANK + 4;

pub struct Shown {
    pub temperature: f64,
    pub boil_rate: u64,
    pub max_boil: u64,
    pub capacity: u64,
    pub tanks: Vec<crate::mb_screen::Tank>,
    pub elements: u64,
    pub loss: f64,
}

impl Shown {
    pub fn read(d: &[i32]) -> Option<Self> {
        if d.len() < DATA {
            return None;
        }
        let j = |i: usize| crate::machine::join_data(d[i], d[i + 1]) as u64;
        let t = crate::mb_screen::TANK;
        let tanks = (0..4).map(|k| crate::mb_screen::Tank::read(&d[8 + k * t..8 + (k + 1) * t])).collect::<Option<Vec<_>>>()?;
        let end = 8 + 4 * t;
        Some(Shown { temperature: j(0) as f64 / 100.0, boil_rate: j(2), max_boil: j(4), capacity: j(6), tanks, elements: j(end), loss: j(end + 2) as f64 / 10_000.0 })
    }
}

/// Puts what the screen shows in the menu data of the block at `pos`.
fn show(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], event: &mut BlockEntityTickEvent<'_>) {
    let Some(boiler) = boiler_at(&*host, level, pos) else { return };
    let s = if pos == boiler.cuboid.min {
        State::read(&event.entity.nbt)
    } else {
        State::read(&host.block_entity(level, boiler.cuboid.min).and_then(|e| e.data(&*host)).unwrap_or_default())
    };
    let t = s.temperature.unwrap_or_else(|| ambient(&*host, level, &boiler));
    let chem = |id: &str, amount: u64, capacity: u64| crate::mb_screen::Tank {
        kind: if amount > 0 { 2 } else { 0 },
        amount,
        capacity,
        tint: crate::chemical::tint(id),
        id: id.to_owned(),
    };
    let water = crate::mb_screen::Tank {
        kind: i32::from(s.water > 0),
        amount: s.water,
        capacity: boiler.water_capacity(),
        tint: crate::chem_machines::fluid_tint("minecraft:water"),
        id: "minecraft:water".to_owned(),
    };
    let mut values = Vec::with_capacity(DATA);
    for v in [(t * 100.0).round().max(0.0) as u64, s.boil_rate, s.max_boil, boiler.boil_capacity()] {
        values.extend(crate::machine::split_data(v.min(i64::MAX as u64) as i64));
    }
    for tank in [chem(HOT_SODIUM, s.hot, boiler.hot_capacity()), water, chem(STEAM, s.steam, boiler.steam_capacity()), chem(SODIUM, s.cooled, boiler.cooled_capacity())] {
        values.extend(tank.write());
    }
    values.extend(crate::machine::split_data(i64::from(boiler.elements)));
    values.extend(crate::machine::split_data((s.loss * 10_000.0).round().clamp(0.0, i64::MAX as f64) as i64));
    if event.entity.data.len() < DATA {
        event.entity.data.resize(DATA, 0);
    }
    if event.entity.data[..DATA] != values[..] {
        event.entity.data[..DATA].copy_from_slice(&values);
        *event.reply = mod_api::BlockEntityTickReply::Changed;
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
    crate::cuboid::register_pattern("boiler", casing);
    let valve = r.block_key("mekanism:boiler_valve");
    let glass = r.block_key("mekanism:structural_glass");
    let disperser = r.block_key("mekanism:pressure_disperser");
    let element = r.block_key("mekanism:superheating_element");
    let air = [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")];
    crate::mb_cache::add_family("boiler", vec![casing], &[KEY], |h, l, p| boiler_at(h, l, p).map(|b| b.cuboid.min));
    let _ = KEYS.set(Keys { casing, valve, glass, disperser, element, air });
    for (name, block) in [("boiler_casing", casing), ("boiler_valve", valve)] {
        let id = format!("mekanism:{name}");
        // Horizon menus have at least one slot; the screen leaves it out, so nothing reaches it.
        r.block_container(&block, mod_api::ModContainer { slots: 1, menu: Some("mekanism:thermoelectric_boiler".to_owned()), ..Default::default() });
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, BoilerBlock).expect("mekanism boiler type");
        crate::config::ber_range(r, &kind);
        r.block_entity_capability_offer(&HEAT, &kind, crate::transfer::always(|at| Box::new(BoilerHeat { at }) as Box<dyn HeatHandler>));
        if name == "boiler_valve" {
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
    fn elements_glow_from_boiling_less_a_hundredth() {
        assert!(is_hot(373.14));
        assert!(!is_hot(373.13));
    }

    #[test]
    fn the_screen_reads_back_rates_and_four_tanks() {
        let mut d = Vec::new();
        for v in [37_315i64, 1_200, 4_000, 6_400_000] {
            d.extend(crate::machine::split_data(v));
        }
        let steam = crate::mb_screen::Tank { kind: 2, amount: 90_000, capacity: 3_200_000, tint: 0xFF_C8_C8_C8, id: STEAM.into() };
        for t in [crate::mb_screen::Tank::default(), crate::mb_screen::Tank::default(), steam.clone(), crate::mb_screen::Tank::default()] {
            d.extend(t.write());
        }
        d.extend(crate::machine::split_data(12));
        d.extend(crate::machine::split_data(1_234));
        assert_eq!(d.len(), DATA);
        let v = Shown::read(&d).unwrap();
        assert_eq!(v.elements, 12);
        assert!((v.loss - 0.1234).abs() < 1e-9);
        assert!((v.temperature - 373.15).abs() < 1e-9);
        assert_eq!((v.boil_rate, v.max_boil, v.capacity), (1_200, 4_000, 6_400_000));
        assert_eq!(v.tanks[2], steam);
    }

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
