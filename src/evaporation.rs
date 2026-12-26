//! The thermal evaporation plant (`EvaporationValidator`, `EvaporationMultiblockData`): a tower
//! 4 by 4 blocks and 3 to 18 high that turns water into brine and brine into lithium with heat.
//!
//! Shape: thermal evaporation blocks on every edge of the bottom and sides; blocks, valves or
//! the one controller on the other wall blocks; on the top layer, any of those on the edges, the
//! corners left free (for advanced solar generators) and the 2 by 2 middle open; air inside.
//! The tower finds itself from any of its blocks by walking the connected blocks
//! (`crate::cuboid::walk`), and its controller runs it.
//!
//! Each tick: every advanced solar generator on a top corner that sees the sun adds 0.2 K; the
//! tower then moves toward the air's temperature by 0.02 × √(difference) K (the average of its
//! eight corners' biomes). Heat from heaters and conductors reaches it through every block, by
//! a heat capacity of 100 per layer. Its rate is (min(T, 3000) − 300) × 0.4 × height ÷ 18
//! operations a tick; below one, one operation every ⌈1 ÷ rate⌉ ticks. An operation turns
//! 10 mB of input into 1 mB of output (the `mekanism:evaporating` recipes).
//!
//! Valves take recipe inputs into a tank of 64,000 mB per inner block (4 × height) and give
//! out of a 10,000 mB output tank. Everything is kept in the block entity of the tower's lowest
//! corner. A click on the controller opens its screen (`GuiThermalEvaporationController`): input
//! and output gauges, height, temperature and production, the heat bar, and four slots that
//! empty fluid containers into the input tank and fill them from the output tank. A click on
//! another of its blocks says its temperature and tanks.

use crate::entity_data::EntityData;
use crate::chem_recipe::{FluidOut, SizedFluid};
use crate::heat::{self, HeatHandler, HEAT};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, FluidResource, FluidStack, Host, InteractionResult, LevelRef,
    LevelSide, Registrar, ResourceHandler, ServerHost, Tag, Transaction, UseItemOnEvent, FLUIDS,
};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, RwLock};

pub const WIDTH: i32 = 4;
pub const MIN_HEIGHT: i32 = 3;
pub const MAX_HEIGHT: i32 = 18;
/// `evaporationFluidPerTank`: input millibuckets per inner block.
pub fn fluid_per_tank() -> u64 {
    crate::config::general::EVAPORATION_FLUID_PER_TANK.get() as u64
}
/// `evaporationOutputTankCapacity`.
pub fn output_capacity() -> u64 {
    crate::config::general::EVAPORATION_OUTPUT_TANK_CAPACITY.get() as u64
}
/// `evaporationHeatCapacity` per layer, `evaporationHeatDissipation`, `evaporationSolarMultiplier`
/// and `evaporationTempMultiplier`: settings (`server_config.rs`).
fn config() -> crate::server_config::Values {
    crate::server_config::get()
}
/// `EvaporationMultiblockData.MAX_MULTIPLIER_TEMP`.
pub const MAX_MULTIPLIER_TEMP: f64 = 3_000.0;

/// What a block is to the tower.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Block,
    Valve,
    Controller,
    Air,
    Other,
    Unknown,
}

impl Part {
    fn casing(self) -> bool {
        matches!(self, Part::Block | Part::Valve | Part::Controller)
    }
}

/// A formed tower: its lowest and highest corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Tower {
    pub min: [i32; 3],
    pub max: [i32; 3],
}

impl Tower {
    pub fn height(&self) -> i32 {
        self.max[1] - self.min[1] + 1
    }
    /// The volume over four, times 64,000 mB (`EvaporationMultiblockData.setVolume`).
    pub fn input_capacity(&self) -> u64 {
        (WIDTH * WIDTH * self.height() / 4) as u64 * fluid_per_tank()
    }
    pub fn heat_capacity(&self) -> f64 {
        config().evaporation_heat_capacity * f64::from(self.height())
    }
    /// The top corners, where solar generators heat it (`updateSolars`).
    pub fn solar_spots(&self) -> [[i32; 3]; 4] {
        let m = self.max;
        [m, [m[0] - 3, m[1], m[2]], [m[0], m[1], m[2] - 3], [m[0] - 3, m[1], m[2] - 3]]
    }
    fn corners(&self) -> impl Iterator<Item = [i32; 3]> + '_ {
        (0..8).map(move |i| {
            let pick = |bit: i32, axis: usize| if i & bit == 0 { self.min[axis] } else { self.max[axis] };
            [pick(1, 0), pick(2, 1), pick(4, 2)]
        })
    }
}

/// The tower the block at `start` belongs to, if it forms one, reading blocks through `part`.
pub fn find(start: [i32; 3], mut part: impl FnMut([i32; 3]) -> Part) -> Option<Tower> {
    let (min, max) = crate::cuboid::walk(start, |p| part(p).casing())?;
    if max[0] - min[0] + 1 != WIDTH || max[2] - min[2] + 1 != WIDTH {
        return None;
    }
    let height = max[1] - min[1] + 1;
    if !(MIN_HEIGHT..=MAX_HEIGHT).contains(&height) {
        return None;
    }
    let mut controllers = 0;
    for x in min[0]..=max[0] {
        for y in min[1]..=max[1] {
            for z in min[2]..=max[2] {
                let (xw, zw) = (x == min[0] || x == max[0], z == min[2] || z == max[2]);
                if y == max[1] && xw && zw {
                    continue;
                }
                let p = part([x, y, z]);
                controllers += usize::from(p == Part::Controller);
                let ok = if y == max[1] {
                    if xw || zw { p.casing() } else { p == Part::Air }
                } else {
                    match usize::from(xw) + usize::from(zw) + usize::from(y == min[1]) {
                        0 => p == Part::Air,
                        1 => p.casing(),
                        _ => p == Part::Block,
                    }
                };
                if !ok {
                    return None;
                }
            }
        }
    }
    (controllers == 1).then_some(Tower { min, max })
}

/// One tick of the tower's temperature (`simulateEnvironment`): the solar heat, then the move
/// toward the air's temperature.
pub fn environment(temperature: f64, ambient: f64, solars: usize) -> f64 {
    let t = temperature + solars as f64 * config().evaporation_solar_multiplier;
    let difference = (t - ambient).abs();
    if difference < 0.001 {
        return ambient;
    }
    let step = config().evaporation_heat_dissipation * difference.sqrt();
    (if t > ambient { t - step } else { t + step }).max(0.0)
}

/// What [`environment`] reports as `lastEnvironmentLoss`: the kelvin lost to the air after the
/// solar heat, none when it warmed or settled at the air's temperature.
pub fn environment_loss(temperature: f64, ambient: f64, solars: usize, after: f64) -> f64 {
    let t = temperature + solars as f64 * config().evaporation_solar_multiplier;
    if (t - ambient).abs() < 0.001 { 0.0 } else { (t - after).max(0.0) }
}

/// Operations a tick by temperature and height (`tempMultiplier`).
pub fn multiplier(temperature: f64, height: i32) -> f64 {
    (temperature.min(MAX_MULTIPLIER_TEMP) - heat::AMBIENT) * config().evaporation_temp_multiplier * (f64::from(height) / f64::from(MAX_HEIGHT))
}

/// The ticks one round takes and the operations it does at `multiplier`.
pub fn pace(multiplier: f64) -> (u32, u32) {
    if multiplier > 0.0 && multiplier < 1.0 {
        ((1.0 / multiplier).ceil() as u32, 1)
    } else {
        (1, multiplier.max(0.0) as u32)
    }
}

/// `lastGain`: the mB a tick an active tower shows, Mekanism's rounding.
pub fn gain(multiplier: f64) -> f64 {
    if multiplier > 0.0 && multiplier < 1.0 { 1.0 / (1.0 / multiplier).ceil() } else { multiplier.max(0.0) }
}

/// An evaporating recipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    pub input: SizedFluid,
    pub output: FluidOut,
}

/// The tower's tanks, temperature and progress.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub input: Option<String>,
    pub input_amount: u64,
    pub output: Option<String>,
    pub output_amount: u64,
    pub temperature: Option<f64>,
    pub progress: u32,
}

const KEY: &str = "evaporation";

impl State {
    pub fn read(data: &Compound) -> Self {
        let Some(Tag::Compound(c)) = data.get(&KEY.into()) else { return Self::default() };
        let text = |k: &str| match c.get(&k.into()) {
            Some(Tag::String(s)) => Some(s.to_string_lossy()).filter(|s| !s.is_empty()),
            _ => None,
        };
        let long = |k: &str| match c.get(&k.into()) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            Some(Tag::Int(v)) => (*v).max(0) as u64,
            _ => 0,
        };
        let mut s = State {
            input: text("input"),
            input_amount: long("input_amount"),
            output: text("output"),
            output_amount: long("output_amount"),
            temperature: heat::double(c, "temperature"),
            progress: long("progress") as u32,
        };
        if s.input_amount == 0 {
            s.input = None;
        }
        if s.output_amount == 0 {
            s.output = None;
        }
        s
    }

    /// Every key, empty ones too: the patch is merged into the corner's data, so a key left out
    /// would keep its old value.
    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        let input = self.input.as_deref().filter(|_| self.input_amount > 0);
        let output = self.output.as_deref().filter(|_| self.output_amount > 0);
        c.insert("input".into(), Tag::String(input.unwrap_or_default().into()));
        c.insert("input_amount".into(), Tag::Long(if input.is_some() { self.input_amount as i64 } else { 0 }));
        c.insert("output".into(), Tag::String(output.unwrap_or_default().into()));
        c.insert("output_amount".into(), Tag::Long(if output.is_some() { self.output_amount as i64 } else { 0 }));
        if let Some(t) = self.temperature {
            heat::put_double(&mut c, "temperature", t);
        }
        c.insert("progress".into(), Tag::Int(self.progress as i32));
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
    }

    /// One tick of the recipe at `multiplier` (`OneInputCachedRecipe` with the tower's
    /// `setRequiredTicks` and `setBaselineMaxOperations`): how many operations finished.
    pub fn process(&mut self, recipe: &Recipe, multiplier: f64) -> u32 {
        let (ticks, most) = pace(multiplier);
        let by_input = self.input_amount / u64::from(recipe.input.amount);
        let room = if self.output.as_deref().is_none_or(|o| o == recipe.output.id) { output_capacity().saturating_sub(self.output_amount) } else { 0 };
        let by_output = room / u64::from(recipe.output.amount.max(1));
        let operations = u64::from(most).min(by_input).min(by_output) as u32;
        if operations == 0 {
            return 0;
        }
        if self.progress + 1 < ticks {
            self.progress += 1;
            return 0;
        }
        self.progress = 0;
        self.input_amount -= u64::from(operations) * u64::from(recipe.input.amount);
        if self.input_amount == 0 {
            self.input = None;
        }
        self.output = Some(recipe.output.id.clone());
        self.output_amount += u64::from(operations) * u64::from(recipe.output.amount);
        operations
    }
}

struct Keys {
    block: BlockKey,
    valve: BlockKey,
    controller: BlockKey,
    air: [BlockKey; 3],
    solar: BlockKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();
static RECIPES: RwLock<Vec<Recipe>> = RwLock::new(Vec::new());

/// Reads the evaporating recipes again (after a data reload).
pub fn load_recipes(host: &dyn Host) {
    let list = host
        .recipes_of_type("mekanism:evaporating")
        .iter()
        .filter_map(|r| Some(Recipe { input: SizedFluid::from_json(&r.json["input"])?, output: FluidOut::from_json(&r.json["output"])? }))
        .collect();
    *RECIPES.write().unwrap() = list;
}

fn recipe_for(host: &dyn Host, fluid: &str) -> Option<Recipe> {
    RECIPES.read().unwrap().iter().find(|r| r.input.ingredient.test(fluid, &|f, tag| crate::chem_machines::fluid_in_tag(host, f, tag))).cloned()
}

fn part_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Part {
    let Some(keys) = KEYS.get() else { return Part::Unknown };
    match level.block(host, pos) {
        None => Part::Unknown,
        Some(k) if k == keys.block => Part::Block,
        Some(k) if k == keys.valve => Part::Valve,
        Some(k) if k == keys.controller => Part::Controller,
        Some(k) if keys.air.contains(&k) => Part::Air,
        Some(_) => Part::Other,
    }
}

/// Found towers by level and asking position, with the game time they were found.
type Found = HashMap<(LevelRef, [i32; 3]), (i64, Option<Tower>)>;
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

/// The tower the block at `pos` is part of, if formed (kept for a second, forgotten when a
/// block breaks with the cuboids).
pub fn tower_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Tower> {
    let now = level.game_time(host).unwrap_or(0);
    if let Some((at, found)) = FOUND.lock().unwrap().get_or_insert_with(HashMap::new).get(&(level, pos)).copied()
        && now >= at
        && now - at < 20
    {
        return found;
    }
    let found = find(pos, |p| part_at(host, level, p));
    let mut cache = FOUND.lock().unwrap();
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() > 4096 {
        map.clear();
    }
    map.insert((level, pos), (now, found));
    found
}

pub fn forget() {
    if let Some(map) = FOUND.lock().unwrap().as_mut() {
        map.clear();
    }
}

/// The tower at `at`, its corner and its state.
fn open(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<(Tower, mod_api::BlockEntityRef, State)> {
    let tower = tower_at(&*host, level, pos)?;
    let corner = host.block_entity(level, tower.min)?;
    let data = corner.data(&*host).unwrap_or_default();
    Some((tower, corner, State::read(&data)))
}

fn save(host: &mut dyn ServerHost, corner: mod_api::BlockEntityRef, state: &State) -> bool {
    corner.merge(host, state.write()).is_ok()
}

/// The gauge dropper on tank `index` of the tower at `pos`: input, output.
pub fn gauge(host: &mut dyn ServerHost, at: (LevelRef, [i32; 3]), index: u8, offer: Option<(&str, bool)>, edit: crate::dropper::Edit<'_>) -> Option<bool> {
    let (tower, corner, mut s) = open(host, at.0, at.1)?;
    let takes = index == 0 && offer.is_some_and(|(id, fluid)| fluid && recipe_for(&*host, id).is_some());
    let (id, amount, capacity) = match index {
        0 => (&mut s.input, &mut s.input_amount, tower.input_capacity()),
        1 => (&mut s.output, &mut s.output_amount, output_capacity()),
        _ => return None,
    };
    let mut own = crate::dropper::Own { id: id.clone(), amount: *amount, capacity, fluid: true, takes, creative: false };
    let changed = edit(&mut own);
    (*id, *amount) = (own.id, own.amount);
    Some(changed && save(host, corner, &s))
}

/// The air's temperature around the tower: the average over its corners
/// (`calculateAverageAmbientTemperature`).
fn ambient(host: &dyn Host, level: LevelRef, tower: &Tower) -> f64 {
    tower.corners().map(|p| heat::ambient_at(host, level, p)).sum::<f64>() / 8.0
}

/// The valves' fluids: recipe inputs go into the input tank, the output tank gives out.
struct Fluids {
    at: BlockSide,
}

impl ResourceHandler<FluidResource> for Fluids {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        2
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<FluidResource> {
        let (_, _, s) = open(host, self.at.level, self.at.pos)?;
        let id = if index == 0 { s.input? } else { s.output? };
        Some(FluidResource::of(&FluidStack::new(host.fluid_key(&id)?, 1)))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        open(host, self.at.level, self.at.pos).map_or(0, |(_, _, s)| (if index == 0 { s.input_amount } else { s.output_amount }).min(u64::from(u32::MAX)) as u32)
    }
    fn capacity(&self, host: &mut dyn ServerHost, index: usize, _: &FluidResource) -> u32 {
        tower_at(&*host, self.at.level, self.at.pos).map_or(0, |t| (if index == 0 { t.input_capacity() } else { output_capacity() }).min(u64::from(u32::MAX)) as u32)
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        if index != 0 {
            return 0;
        }
        let Some(key) = resource.fluid().key() else { return 0 };
        let id = key.id(&*host);
        let Some((tower, corner, mut s)) = open(host, self.at.level, self.at.pos) else { return 0 };
        if s.input.as_deref().is_some_and(|f| f != id) || recipe_for(&*host, &id).is_none() {
            return 0;
        }
        let went = u64::from(amount).min(tower.input_capacity().saturating_sub(s.input_amount));
        if went == 0 {
            return 0;
        }
        s.input = Some(id);
        s.input_amount += went;
        if !save(host, corner, &s) {
            return 0;
        }
        crate::mb_render::valve_used(&*host, self.at.level, self.at.pos);
        went as u32
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        if index != 1 {
            return 0;
        }
        let Some(key) = resource.fluid().key() else { return 0 };
        let id = key.id(&*host);
        let Some((_, corner, mut s)) = open(host, self.at.level, self.at.pos) else { return 0 };
        if s.output.as_deref() != Some(id.as_str()) {
            return 0;
        }
        let came = u64::from(amount).min(s.output_amount);
        s.output_amount -= came;
        if s.output_amount == 0 {
            s.output = None;
        }
        if came == 0 || !save(host, corner, &s) {
            return 0;
        }
        crate::mb_render::valve_used(&*host, self.at.level, self.at.pos);
        came as u32
    }
}

/// The tower's heat as every one of its blocks shows it (the blocks' `getInitialHeatCapacitor`
/// answers the multiblock's).
struct TowerHeat {
    at: BlockSide,
}

impl HeatHandler for TowerHeat {
    fn temperature(&self, host: &mut dyn ServerHost) -> f64 {
        let level = self.at.level;
        let Some((tower, _, s)) = open(host, level, self.at.pos) else { return heat::AMBIENT };
        s.temperature.unwrap_or_else(|| ambient(&*host, level, &tower))
    }
    fn heat_capacity(&self, host: &mut dyn ServerHost) -> f64 {
        tower_at(&*host, self.at.level, self.at.pos).map_or(config().evaporation_heat_capacity, |t| t.heat_capacity())
    }
    fn inverse_conduction(&self, _: &mut dyn ServerHost) -> f64 {
        // `HeatAPI.DEFAULT_INVERSE_CONDUCTION`.
        1.0
    }
    fn handle_heat(&self, host: &mut dyn ServerHost, _: &Transaction, amount: f64) -> bool {
        let level = self.at.level;
        let Some((tower, corner, mut s)) = open(host, level, self.at.pos) else { return false };
        let t = s.temperature.unwrap_or_else(|| ambient(&*host, level, &tower));
        s.temperature = Some((t + amount / tower.heat_capacity()).max(0.0));
        save(host, corner, &s)
    }
}

/// The tower's blocks: their block entity, the controller's tick and the click.
struct TowerBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for TowerBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        if KEYS.get().is_some_and(|k| level.block(&*host, event.click.pos) == Some(k.controller)) {
            return Some(InteractionResult::TryWithEmptyHand);
        }
        None
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        // The controller of a formed tower opens its screen (its menu).
        if KEYS.get().is_some_and(|k| level.block(&*host, event.click.pos) == Some(k.controller)) {
            return if tower_at(&*host, level, event.click.pos).is_some() { None } else { Some(InteractionResult::Pass) };
        }
        // Other tower blocks and valves pass (`BlockBasicMultiblock`): no screen, nothing said.
        None
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for TowerBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    /// A plain block only remembers its tower (`mb_cache.rs`).
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// The controller runs the tower (`EvaporationMultiblockData.tick`).
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        if crate::mb_cache::due(host, level, "evaporation", event.pos, &event.entity.nbt)
            && let Some(t) = tower_at(&*host, level, event.pos)
            && crate::mb_cache::restore(host, level, "evaporation", t.min, t.max, t.min, event.pos, &mut event.entity.nbt)
        {
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        // A valve only reports its comparator level: the input tank's fill
        // (`EvaporationMultiblockData.getMultiblockRedstoneLevel`).
        if crate::comparator::is_block(&*host, level, event.pos, "mekanism:thermal_evaporation_valve") {
            let signal = open(host, level, event.pos).map_or(0, |(t, _, s)| crate::comparator::from_contents(u128::from(s.input_amount), u128::from(t.input_capacity())));
            crate::comparator::report(host, level, event.pos, signal);
            return;
        }
        if !crate::comparator::is_block(&*host, level, event.pos, "mekanism:thermal_evaporation_controller") {
            return;
        }
        // The slots of a tower whose controller was broken come back to the new one.
        if let Some(t) = tower_at(&*host, level, event.pos) {
            let entity = &mut *event.entity;
            if crate::mb_slots::settle(host, "evaporation", t.min, t.max, event.pos, event.pos, &mut entity.items, &mut entity.nbt) {
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
        let Some((tower, corner, mut s)) = open(host, level, event.pos) else {
            if crate::mb_render::has(&event.entity.nbt) {
                crate::mb_render::write(&mut event.entity.nbt, &[]);
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
            crate::active::show(host, level, event.pos, false);
            return;
        };
        // `setActive(multiblock.isFormed())` (`TileEntityThermalEvaporationController`).
        crate::active::show(host, level, event.pos, true);
        let original = s.clone();
        crate::sparkle::seen(host, level, tower.min, tower.max, event.pos);
        // `EvaporationMultiblockData.tick`: the output slot pair first, then the input pair.
        let before_fields = (*event.entity).clone();
        let mut fields = before_fields.clone();
        if fields.items.len() < SLOTS {
            fields.items.resize(SLOTS, None);
        }
        if fields.data.len() < DATA {
            fields.data.resize(DATA, 0);
        }
        if fields.items.iter().any(Option::is_some) {
            if let Some(out) = s.output.clone()
                && let crate::mb_screen::Moved::Gave(n) = crate::mb_screen::fill_item(host, &mut fields.items, 2, 3, &out, s.output_amount)
            {
                s.output_amount -= n.min(s.output_amount);
                if s.output_amount == 0 {
                    s.output = None;
                }
            }
            let (held, amount, cap) = (s.input.clone(), s.input_amount, tower.input_capacity());
            let room = |h: &dyn Host, id: &str| {
                if held.as_deref().is_some_and(|f| f != id) || recipe_for(h, id).is_none() { 0 } else { cap.saturating_sub(amount) }
            };
            if let crate::mb_screen::Moved::Took(id, n) = crate::mb_screen::empty_item(host, &mut fields.items, 0, 1, room) {
                s.input = Some(id);
                s.input_amount += n;
            }
        }
        let Some(keys) = KEYS.get() else { return };
        let air = ambient(&*host, level, &tower);
        let solars = tower
            .solar_spots()
            .into_iter()
            .filter(|p| level.block(&*host, *p) == Some(keys.solar) && crate::power::sees_sun(&*host, level, *p))
            .count();
        let before = s.clone();
        let start = s.temperature.unwrap_or(air);
        let t = environment(start, air, solars);
        let loss = environment_loss(start, air, solars, t);
        s.temperature = Some(t);
        let m = multiplier(t, tower.height());
        let mut active = false;
        let mut warnings = 0;
        if let Some(recipe) = s.input.as_deref().and_then(|f| recipe_for(&*host, f)) {
            let room = output_capacity().saturating_sub(s.output_amount);
            let same = s.output.as_deref().is_none_or(|o| o == recipe.output.id);
            let enough = s.input_amount >= u64::from(recipe.input.amount);
            let fits = same && room >= u64::from(recipe.output.amount);
            active = m > 0.0 && enough && fits;
            // The recipe's errors (`hasWarning`): not enough input, no room for the output.
            warnings = (i32::from(!enough) * WARN_INPUT) | (i32::from(!fits) * WARN_OUTPUT);
            s.process(&recipe, m);
        }
        let _ = before;
        if s != original {
            save(host, corner, &s);
        }
        // The screen's data.
        let temp = crate::machine::split_data((t * 100.0).round() as i64);
        let production = crate::machine::split_data((if active { gain(m) } else { 0.0 } * 100.0).round() as i64);
        let tank = |kind: bool, id: &Option<String>, amount: u64, capacity: u64| crate::mb_screen::Tank {
            kind: i32::from(kind && id.is_some()),
            amount,
            capacity,
            tint: id.as_deref().map_or(0, crate::chem_machines::fluid_tint),
            id: id.clone().unwrap_or_default(),
        };
        let mut values = vec![temp[0], temp[1], tower.height(), production[0], production[1]];
        values.extend(tank(true, &s.input, s.input_amount, tower.input_capacity()).write());
        values.extend(tank(true, &s.output, s.output_amount, output_capacity()).write());
        values.extend(crate::machine::split_data((loss * 10_000.0).round().clamp(0.0, i64::MAX as f64) as i64));
        values.push(warnings);
        fields.data[..DATA].copy_from_slice(&values);
        // The input fluid inside (`RenderThermalEvaporationPlant`), drawn by the controller.
        let p = event.pos;
        let from = [tower.min[0] + 1 - p[0], tower.min[1] + 1 - p[1], tower.min[2] + 1 - p[2]];
        let layer = crate::mb_render::Layer::of(from, [WIDTH - 2, tower.height() - 2, WIDTH - 2], s.input.as_deref(), false, s.input_amount, tower.input_capacity());
        crate::mb_render::write(&mut fields.nbt, &layer.into_iter().collect::<Vec<_>>());
        let cuboid = crate::cuboid::Cuboid { min: tower.min, max: tower.max };
        crate::mb_render::write_valves(&mut fields.nbt, &crate::mb_render::active_valves(&*host, level, &cuboid, p));
        if fields != before_fields {
            *event.entity = fields;
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        Some(crate::mb_render::update_tag(&event.entity.nbt))
    }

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
        Some(mod_api::Screen {
            width: 196.0,
            height: 166.0,
            slots: crate::machine::screen_slots(SLOT_AT.iter().map(|p| Some(*p)).collect()),
            inventory_y: 84.0,
            inventory_x: 18.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        for (r, t) in [(IN_GAUGE, &v.input), (OUT_GAUGE, &v.output)] {
            if crate::mb_screen::inside(event.at, r) {
                event.lines.push(if t.kind == 0 {
                    crate::mb_screen::tr(host, "gui.mekanism.empty", &[])
                } else {
                    format!("{}: {} mB", t.name(host), crate::mb_screen::format(t.amount))
                });
            }
        }
        if crate::mb_screen::inside(event.at, HEAT_BAR) {
            event.lines.push(crate::units::temperature(v.temperature));
        }
        event.lines.extend(crate::gui::heat_tab_tooltip(host, event.at, v.loss));
        event.lines.extend(crate::gui::warning_tooltip(host, event.at, 196.0, &v.warnings()));
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        let [ox, oy] = event.origin;
        let slots: Vec<Option<[f32; 2]>> = SLOT_AT.iter().map(|p| Some(*p)).collect();
        crate::gui::background(&mut *event.draw, event.origin, [196.0, 166.0], &slots, |i| if i % 2 == 0 { crate::gui::SlotKind::Input } else { crate::gui::SlotKind::Output }, [18.0, 84.0]);
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        v.input.gauge(draw, at(IN_GAUGE), v.input.tint);
        crate::gui::tank(0);
        v.output.gauge(draw, at(OUT_GAUGE), v.output.tint);
        crate::gui::tank(1);
        let lines = vec![
            tr("multiblock.mekanism.formed", &[]),
            tr("evaporation.mekanism.height", &[&v.height.to_string()]),
            tr("temperature.mekanism.long", &[&crate::units::temperature(v.temperature)]),
            tr("evaporation.mekanism.fluid_production", &[&format!("{}", (v.production * 100.0).round() / 100.0)]),
        ];
        crate::mb_screen::inner_screen(draw, at([48.0, 19.0, 100.0, 40.0]), &lines, 0.7);
        // `GuiHorizontalRateBar`: the temperature against 3,000 K.
        let bar = at(HEAT_BAR);
        draw.fill(bar, 0xFF_37_37_37);
        let w = ((v.temperature / MAX_MULTIPLIER_TEMP).clamp(0.0, 1.0) * f64::from(bar[2] - 2.0)) as f32;
        draw.fill([bar[0] + 1.0, bar[1] + 1.0, w, bar[3] - 2.0], 0xFF_FF_6A_00);
        for x in [32.0, 156.0] {
            draw.sprite("mekanism:arrow/down", [0.0, 0.0, 8.0, 9.0], at([x, 39.0, 8.0, 9.0]), None);
        }
        // `GuiThermalEvaporationController`: the title between the gauges, the inventory label at (18, 74).
        let span = [IN_GAUGE[0] + IN_GAUGE[2], OUT_GAUGE[0]];
        crate::gui::title(draw, [ox, oy], &tr("evaporation.mekanism.evaporation_plant", &[]), span, 6.0);
        crate::gui::inventory_label(draw, [ox, oy], &tr("container.inventory", &[]), [18.0, 74.0]);
        // `GuiHeatTab` (what the tower loses to the air) and `GuiWarningTab` on the right.
        crate::gui::heat_tab(draw, [ox, oy]);
        crate::gui::warning_tab(draw, [ox, oy], 196.0, &v.warnings());
    }
}

/// The controller's slots: fill input, its output, drain output, its output
/// (`EvaporationMultiblockData`, 28,20 28,51 152,20 152,51).
const SLOT_AT: [[f32; 2]; 4] = [[28.0, 20.0], [28.0, 51.0], [152.0, 20.0], [152.0, 51.0]];
const SLOTS: usize = 4;
/// Menu data: temperature (hundredths of a kelvin, two slots), height, production (hundredths
/// of a mB a tick, two slots), the input tank and the output tank, the heat lost to the air
/// (ten-thousandths of a kelvin, two slots) and the warnings.
pub const DATA: usize = 5 + 2 * crate::mb_screen::TANK + 3;
/// Warning bits: the recipe lacks input (`NOT_ENOUGH_INPUT`), the output has no room.
const WARN_INPUT: i32 = 1;
const WARN_OUTPUT: i32 = 2;
const IN_GAUGE: [f32; 4] = [6.0, 13.0, 18.0, 60.0];
const OUT_GAUGE: [f32; 4] = [172.0, 13.0, 18.0, 60.0];
const HEAT_BAR: [f32; 4] = [58.0, 62.0, 80.0, 8.0];

/// What the controller's screen shows, read back from menu data.
pub struct Shown {
    pub temperature: f64,
    pub height: i32,
    pub production: f64,
    pub input: crate::mb_screen::Tank,
    pub output: crate::mb_screen::Tank,
    pub loss: f64,
    pub warnings: i32,
}

impl Shown {
    /// `GuiThermalEvaporationController`'s warnings, as `gui.mekanism.issues.<key>`.
    pub fn warnings(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.warnings & WARN_INPUT != 0 {
            out.push("no_recipe");
        }
        if self.warnings & WARN_OUTPUT != 0 {
            out.push("no_space");
        }
        out
    }
}

impl Shown {
    pub fn read(d: &[i32]) -> Option<Self> {
        if d.len() < DATA {
            return None;
        }
        let t = crate::mb_screen::TANK;
        Some(Shown {
            temperature: crate::machine::join_data(d[0], d[1]) as f64 / 100.0,
            height: d[2],
            production: crate::machine::join_data(d[3], d[4]) as f64 / 100.0,
            input: crate::mb_screen::Tank::read(&d[5..5 + t])?,
            output: crate::mb_screen::Tank::read(&d[5 + t..5 + 2 * t])?,
            loss: crate::machine::join_data(d[5 + 2 * t], d[6 + 2 * t]) as f64 / 10_000.0,
            warnings: d[7 + 2 * t],
        })
    }
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key("mekanism:thermal_evaporation_block");
    let valve = r.block_key("mekanism:thermal_evaporation_valve");
    let controller = r.block_key("mekanism:thermal_evaporation_controller");
    let air = [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")];
    let solar = r.block_key("mekanismgenerators:advanced_solar_generator");
    crate::mb_cache::add_family("evaporation", vec![block], &[KEY], |h, l, p| tower_at(h, l, p).map(|t| t.min));
    let _ = KEYS.set(Keys { block, valve, controller, air, solar });
    r.block_container(
        &controller,
        mod_api::ModContainer { slots: SLOTS, inputs: vec![0, 2], outputs: vec![1, 3], menu: Some("mekanism:thermal_evaporation_controller".to_owned()), ..Default::default() },
    );
    for name in ["thermal_evaporation_block", "thermal_evaporation_valve", "thermal_evaporation_controller"] {
        let id = format!("mekanism:{name}");
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, TowerBlock).expect("mekanism evaporation type");
        crate::config::ber_range(r, &kind);
        r.block_entity_capability_offer(&HEAT, &kind, crate::transfer::always(|at| Box::new(TowerHeat { at }) as Box<dyn HeatHandler>));
        if name == "thermal_evaporation_valve" {
            r.block_entity_capability_offer(&FLUIDS, &kind, crate::transfer::always(|at| Box::new(Fluids { at }) as Box<dyn ResourceHandler<FluidResource>>));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::chem_recipe::FluidIngredient;

    /// A world with a tower from `min`, 4 by `height` by 4, a controller on the north wall.
    fn world(min: [i32; 3], height: i32) -> HashMap<[i32; 3], Part> {
        let max = [min[0] + 3, min[1] + height - 1, min[2] + 3];
        let mut w = HashMap::new();
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    let (xw, zw) = (x == min[0] || x == max[0], z == min[2] || z == max[2]);
                    let part = if y == max[1] {
                        if xw && zw {
                            Part::Other
                        } else if xw || zw {
                            Part::Block
                        } else {
                            Part::Air
                        }
                    } else if xw || zw || y == min[1] {
                        Part::Block
                    } else {
                        Part::Air
                    };
                    w.insert([x, y, z], part);
                }
            }
        }
        w.insert([min[0] + 1, min[1] + 1, min[2]], Part::Controller);
        w.insert([min[0] + 2, min[1] + 1, min[2]], Part::Valve);
        w
    }

    /// Merges `patch` into `data` as the game's `merge_data` does: compounds deeply.
    pub fn merge(data: &mut Compound, patch: &Compound) {
        for (k, v) in patch.iter() {
            match (data.get_mut(k), v) {
                (Some(Tag::Compound(d)), Tag::Compound(p)) => merge(d, p),
                _ => {
                    data.insert(k.clone(), v.clone());
                }
            }
        }
    }

    fn look(w: &HashMap<[i32; 3], Part>) -> impl FnMut([i32; 3]) -> Part + '_ {
        |p| w.get(&p).copied().unwrap_or(Part::Air)
    }

    #[test]
    fn a_tower_is_four_wide_three_to_eighteen_high_with_one_controller() {
        let w = world([0, 0, 0], 3);
        let want = Tower { min: [0, 0, 0], max: [3, 2, 3] };
        assert_eq!(find([1, 1, 0], look(&w)), Some(want));
        assert_eq!(find([2, 1, 0], look(&w)), Some(want));
        assert_eq!(want.input_capacity(), 12 * 64_000);
        assert_eq!(find([0, 0, 0], look(&world([0, 0, 0], 18))).map(|t| t.height()), Some(18));
        assert_eq!(find([0, 0, 0], look(&world([0, 0, 0], 2))), None);
        // Two controllers.
        let mut w = world([0, 0, 0], 4);
        w.insert([3, 1, 1], Part::Controller);
        assert_eq!(find([0, 0, 0], look(&w)), None);
        // None.
        let mut w = world([0, 0, 0], 4);
        w.insert([1, 1, 0], Part::Block);
        assert_eq!(find([0, 0, 0], look(&w)), None);
        // A valve on an edge, or a block in the open middle of the top.
        let mut w = world([0, 0, 0], 4);
        w.insert([0, 1, 0], Part::Valve);
        assert_eq!(find([1, 1, 0], look(&w)), None);
        let mut w = world([0, 0, 0], 4);
        w.insert([1, 3, 1], Part::Block);
        assert_eq!(find([1, 1, 0], look(&w)), None);
    }

    #[test]
    fn the_tower_cools_toward_the_air_and_solars_warm_it() {
        assert_eq!(environment(300.0, 300.0, 0), 300.0);
        let t = environment(400.0, 300.0, 0);
        assert!((t - (400.0 - 0.02 * 100f64.sqrt())).abs() < 1e-9);
        let t = environment(300.0, 300.0, 4);
        assert!((t - (300.8 - 0.02 * 0.8f64.sqrt())).abs() < 1e-9);
        // The loss is what the air took after the sun's heat, none while warming.
        assert!((environment_loss(300.0, 300.0, 4, t) - 0.02 * 0.8f64.sqrt()).abs() < 1e-9);
        assert_eq!(environment_loss(200.0, 300.0, 0, environment(200.0, 300.0, 0)), 0.0);
    }

    #[test]
    fn the_screen_shows_mekanisms_production_and_tanks() {
        // Below one operation a tick, one every ceil(1/m) ticks.
        assert!((gain(0.3) - 0.25).abs() < 1e-9);
        assert!((gain(2.5) - 2.5).abs() < 1e-9);
        assert_eq!(gain(-1.0), 0.0);
        let tank = crate::mb_screen::Tank { kind: 1, amount: 64_000, capacity: 1_152_000, tint: 0xFF_3F_76_E4, id: "minecraft:water".into() };
        let mut d = vec![30_015, 0, 18, 250, 0];
        d.extend(tank.write());
        d.extend(crate::mb_screen::Tank::default().write());
        d.extend([2_000, 0, WARN_OUTPUT]);
        let v = Shown::read(&d).unwrap();
        assert_eq!(v.warnings(), ["no_space"]);
        assert!((v.temperature - 300.15).abs() < 1e-9);
        assert_eq!((v.height, v.input, v.output.kind), (18, tank, 0));
        assert!((v.production - 2.5).abs() < 1e-9);
        assert!((v.loss - 0.2).abs() < 1e-9);
    }

    #[test]
    fn hotter_and_taller_towers_run_faster() {
        assert_eq!(multiplier(300.0, 18), 0.0);
        assert!((multiplier(400.0, 9) - 20.0).abs() < 1e-9);
        assert!((multiplier(5_000.0, 18) - 1080.0).abs() < 1e-9);
        assert_eq!(pace(0.0), (1, 0));
        assert_eq!(pace(0.3), (4, 1));
        assert_eq!(pace(2.7), (1, 2));
    }

    #[test]
    fn ten_millibuckets_become_one_until_the_output_is_full() {
        let recipe = Recipe {
            input: SizedFluid { ingredient: FluidIngredient::Tag("minecraft:water".into()), amount: 10 },
            output: FluidOut { id: "mekanism:brine".into(), amount: 1 },
        };
        let mut s = State { input: Some("minecraft:water".into()), input_amount: 1_000, ..State::default() };
        assert_eq!(s.process(&recipe, 0.5), 0);
        assert_eq!(s.progress, 1);
        assert_eq!(s.process(&recipe, 0.5), 1);
        assert_eq!((s.input_amount, s.output_amount, s.progress), (990, 1, 0));
        assert_eq!(s.process(&recipe, 30.0), 30);
        assert_eq!((s.input_amount, s.output_amount), (690, 31));
        s.output_amount = output_capacity() - 2;
        assert_eq!(s.process(&recipe, 30.0), 2);
        assert_eq!(s.process(&recipe, 30.0), 0);
        let read = State::read(&s.write());
        assert_eq!(read, s);
        // Emptied, the patch still names every key, so merging it clears the old amounts.
        let full = s.write();
        s.output_amount = 0;
        s.input_amount = 0;
        let mut merged = full.clone();
        merge(&mut merged, &s.write());
        assert_eq!(State::read(&merged).output_amount, 0);
        assert_eq!(State::read(&merged).input, None);
    }
}
