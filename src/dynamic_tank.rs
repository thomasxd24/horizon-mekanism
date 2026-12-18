//! The dynamic tank (`TankMultiblockData`, `TankValidator`): a hollow cuboid of dynamic tank
//! casing, valves and structural glass that holds one fluid or one chemical.
//!
//! The shape is Mekanism's `CuboidStructureValidator`: 3 to 18 blocks along each axis, every
//! edge a dynamic tank casing, every other wall block a casing, valve or structural glass, and
//! air inside. It holds 16,000 mB per block of the whole cuboid, walls included
//! (`setShape`, `dynamicTankFluidPerTank`), of one fluid or one chemical at a time
//! (`MergedTank`).
//!
//! Horizon's `Pattern` matches one fixed shape, so the tank finds its cuboid itself
//! (docs/API_GAPS.md, the cuboid multiblock gap): from the block asked about, it walks the
//! connected casing, valves and glass, takes their bounds and checks every block in them. A
//! result is kept for a second, so a pipe on a valve doesn't walk the walls every tick.
//!
//! The contents live in the block entity of the cuboid's lowest corner (a casing, as every
//! corner is), not in a world-wide cache as Mekanism keeps them, so breaking that corner loses
//! them; breaking any other block keeps them for when the same cuboid forms again.
//!
//! Valves answer `FLUIDS` and this mod's `mekanism:chemical` on every face. A click with a
//! bucket or other fluid container on any casing or valve fills or empties it
//! (`TileEntityDynamicTank.onActivate`); any other plain click says what it holds, where
//! Mekanism opens its screen.

use crate::chemical::ChemicalStack;
use crate::transfer::{ChemicalHandler, CHEMICAL};
use mod_api::{
    fluid_util, BlockEntityEvent, BlockKey, BlockSide, Compound, Direction, FluidResource, FluidStack, Host, InteractionResult, LevelRef, LevelSide,
    Registrar, ResourceHandler, ServerHost, Tag, Transaction, UseItemOnEvent, FLUIDS,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};

/// The smallest and largest cuboid along each axis (`CuboidStructureValidator`).
pub const MIN: i32 = 3;
pub const MAX: i32 = 18;
/// Millibuckets per block of the cuboid (`dynamicTankFluidPerTank`: 16 buckets).
pub const PER_BLOCK: u64 = 16_000;
/// Where the corner keeps the contents.
const KEY: &str = "dynamic_tank";
/// How long a found shape is trusted, in game ticks.
const TRUST: i64 = 20;

/// What a block is to the tank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Casing,
    Valve,
    Glass,
    Air,
    Other,
    /// Not loaded or outside the world: the shape can't be checked.
    Unknown,
}

impl Cell {
    fn is_structure(self) -> bool {
        matches!(self, Cell::Casing | Cell::Valve | Cell::Glass)
    }
}

/// A formed tank: its lowest and highest corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cuboid {
    pub min: [i32; 3],
    pub max: [i32; 3],
}

impl Cuboid {
    pub fn volume(&self) -> u64 {
        (0..3).map(|i| (self.max[i] - self.min[i] + 1) as u64).product()
    }

    pub fn capacity(&self) -> u64 {
        self.volume() * PER_BLOCK
    }
}

/// The cuboid the structure block at `start` belongs to, if it forms one (`StructureHelper
/// .fetchCuboid` and `CuboidStructureValidator.validate`), reading blocks through `cell`.
pub fn find(start: [i32; 3], mut cell: impl FnMut([i32; 3]) -> Cell) -> Option<Cuboid> {
    if !cell(start).is_structure() {
        return None;
    }
    // Every connected casing, valve and glass, as long as the bounds stay within the limit.
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([start]);
    let (mut min, mut max) = (start, start);
    while let Some(p) = queue.pop_front() {
        for d in Direction::ALL {
            let n = d.normal();
            let q = [p[0] + n[0], p[1] + n[1], p[2] + n[2]];
            if seen.contains(&q) || !cell(q).is_structure() {
                continue;
            }
            for i in 0..3 {
                min[i] = min[i].min(q[i]);
                max[i] = max[i].max(q[i]);
                if max[i] - min[i] + 1 > MAX {
                    return None;
                }
            }
            seen.insert(q);
            queue.push_back(q);
        }
    }
    if (0..3).any(|i| max[i] - min[i] + 1 < MIN) {
        return None;
    }
    for x in min[0]..=max[0] {
        for y in min[1]..=max[1] {
            for z in min[2]..=max[2] {
                let on = [x == min[0] || x == max[0], y == min[1] || y == max[1], z == min[2] || z == max[2]];
                let walls = on.iter().filter(|b| **b).count();
                let c = cell([x, y, z]);
                let ok = match walls {
                    0 => c == Cell::Air,
                    1 => c.is_structure(),
                    _ => c == Cell::Casing,
                };
                if !ok {
                    return None;
                }
            }
        }
    }
    Some(Cuboid { min, max })
}

struct Keys {
    casing: BlockKey,
    valve: BlockKey,
    glass: BlockKey,
    air: [BlockKey; 3],
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn cell_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Cell {
    let Some(keys) = KEYS.get() else { return Cell::Unknown };
    match level.block(host, pos) {
        None => Cell::Unknown,
        Some(k) if k == keys.casing => Cell::Casing,
        Some(k) if k == keys.valve => Cell::Valve,
        Some(k) if k == keys.glass => Cell::Glass,
        Some(k) if keys.air.contains(&k) => Cell::Air,
        Some(_) => Cell::Other,
    }
}

/// Found shapes by level and asking position, with the game time they were found.
type Found = HashMap<(LevelRef, [i32; 3]), (i64, Option<Cuboid>)>;
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

/// The tank the block at `pos` is part of, if formed.
pub fn tank_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Cuboid> {
    let now = level.game_time(host).unwrap_or(0);
    if let Some((at, found)) = FOUND.lock().unwrap().get_or_insert_with(HashMap::new).get(&(level, pos)).copied()
        && now >= at
        && now - at < TRUST
    {
        return found;
    }
    let found = find(pos, |p| cell_at(host, level, p));
    let mut cache = FOUND.lock().unwrap();
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() > 4096 {
        map.clear();
    }
    map.insert((level, pos), (now, found));
    found
}

/// Forgets every found shape: a tank block changed.
pub fn forget() {
    if let Some(map) = FOUND.lock().unwrap().as_mut() {
        map.clear();
    }
}

/// What a tank holds: one fluid or one chemical, by id, and how much.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub fluid: Option<String>,
    pub chemical: Option<String>,
    pub amount: u64,
}

impl Contents {
    pub fn read(data: &Compound) -> Self {
        let Some(Tag::Compound(c)) = data.get(&KEY.into()) else { return Self::default() };
        let text = |k: &str| match c.get(&k.into()) {
            Some(Tag::String(s)) => Some(s.to_string_lossy()),
            _ => None,
        };
        let amount = match c.get(&"amount".into()) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            Some(Tag::Int(v)) => (*v).max(0) as u64,
            _ => 0,
        };
        let out = Contents { fluid: text("fluid"), chemical: text("chemical"), amount };
        if out.amount == 0 { Self::default() } else { out }
    }

    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        if self.amount > 0 {
            if let Some(f) = &self.fluid {
                c.insert("fluid".into(), Tag::String(f.as_str().into()));
            }
            if let Some(g) = &self.chemical {
                c.insert("chemical".into(), Tag::String(g.as_str().into()));
            }
            c.insert("amount".into(), Tag::Long(self.amount as i64));
        }
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
    }

    /// Puts up to `amount` of fluid `fluid` (or chemical, with `chemical`) in a tank of
    /// `capacity`: how much went. A tank holding the other kind, or another of the same kind,
    /// takes none (`MergedTank`).
    pub fn fill(&mut self, id: &str, chemical: bool, amount: u64, capacity: u64) -> u64 {
        let (same, other) = if chemical { (&self.chemical, &self.fluid) } else { (&self.fluid, &self.chemical) };
        if self.amount > 0 && (other.is_some() || same.as_deref() != Some(id)) {
            return 0;
        }
        let went = amount.min(capacity.saturating_sub(self.amount));
        if went > 0 {
            if chemical {
                self.chemical = Some(id.to_owned());
                self.fluid = None;
            } else {
                self.fluid = Some(id.to_owned());
                self.chemical = None;
            }
            self.amount += went;
        }
        went
    }

    /// Takes up to `amount` of what it holds out, if it is fluid (or chemical) `id` (any, when
    /// none is named): how much came.
    pub fn drain(&mut self, id: Option<&str>, chemical: bool, amount: u64) -> u64 {
        let held = if chemical { &self.chemical } else { &self.fluid };
        if self.amount == 0 || held.is_none() || id.is_some_and(|i| held.as_deref() != Some(i)) {
            return 0;
        }
        let came = amount.min(self.amount);
        self.amount -= came;
        if self.amount == 0 {
            *self = Self::default();
        }
        came
    }
}

/// The tank at `at` (formed), its contents and the corner keeping them.
fn open(host: &mut dyn ServerHost, at: &BlockSide) -> Option<(Cuboid, mod_api::BlockEntityRef, Contents)> {
    let tank = tank_at(&*host, at.level, at.pos)?;
    let corner = host.block_entity(at.level, tank.min)?;
    let data = corner.data(&*host).unwrap_or_default();
    Some((tank, corner, Contents::read(&data)))
}

fn save(host: &mut dyn ServerHost, corner: mod_api::BlockEntityRef, contents: &Contents) -> bool {
    corner.merge_data(host, contents.write()).is_ok()
}

/// The tank's fluid side as `FLUIDS` sees it: one tank.
struct Fluids {
    at: BlockSide,
}

impl ResourceHandler<FluidResource> for Fluids {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, _: usize) -> Option<FluidResource> {
        let (_, _, c) = open(host, &self.at)?;
        let key = host.fluid_key(c.fluid.as_deref()?)?;
        Some(FluidResource::of(&FluidStack::new(key, 1)))
    }
    fn amount(&self, host: &mut dyn ServerHost, _: usize) -> u32 {
        open(host, &self.at).filter(|(_, _, c)| c.fluid.is_some()).map_or(0, |(_, _, c)| c.amount.min(u64::from(u32::MAX)) as u32)
    }
    fn capacity(&self, host: &mut dyn ServerHost, _: usize, _: &FluidResource) -> u32 {
        tank_at(&*host, self.at.level, self.at.pos).map_or(0, |t| t.capacity().min(u64::from(u32::MAX)) as u32)
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some(key) = resource.fluid().key() else { return 0 };
        let id = key.id(&*host);
        let Some((tank, corner, mut c)) = open(host, &self.at) else { return 0 };
        let went = c.fill(&id, false, u64::from(amount), tank.capacity());
        if went > 0 && !save(host, corner, &c) {
            return 0;
        }
        went as u32
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some(key) = resource.fluid().key() else { return 0 };
        let id = key.id(&*host);
        let Some((_, corner, mut c)) = open(host, &self.at) else { return 0 };
        let came = c.drain(Some(&id), false, u64::from(amount));
        if came > 0 && !save(host, corner, &c) {
            return 0;
        }
        came as u32
    }
}

/// The tank's chemical side as this mod's `mekanism:chemical` sees it.
struct Chemicals {
    at: BlockSide,
}

impl ChemicalHandler for Chemicals {
    fn tanks(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn contents(&self, host: &mut dyn ServerHost, _: usize) -> Option<ChemicalStack> {
        let (_, _, c) = open(host, &self.at)?;
        Some(ChemicalStack { id: c.chemical?, amount: c.amount })
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: &str, amount: u64) -> u64 {
        let Some((tank, corner, mut c)) = open(host, &self.at) else { return 0 };
        let went = c.fill(chemical, true, amount, tank.capacity());
        if went > 0 && !save(host, corner, &c) {
            return 0;
        }
        went
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let (_, corner, mut c) = open(host, &self.at)?;
        let id = c.chemical.clone()?;
        let came = c.drain(chemical, true, amount);
        if came == 0 || !save(host, corner, &c) {
            return None;
        }
        Some(ChemicalStack { id, amount: came })
    }
}

/// The casing, valves and glass: their block entity, and the click.
struct TankBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for TankBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        let level = player.level(&*host)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        let tank = tank_at(&*host, level, click.pos)?;
        // A fluid container fills from or empties into the tank, through its handler without a
        // side (`getDirectFluidHandler`), which every casing and valve answers.
        if fluid_util::interact_with_fluid_handler(host, player, click.hand, level, click.pos, None) {
            return Some(InteractionResult::Success);
        }
        say(host, player, level, tank)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        let tank = tank_at(&*host, level, event.click.pos)?;
        say(host, player, level, tank)
    }
}

/// Says what the tank holds, where Mekanism's screen shows it.
fn say(host: &mut dyn ServerHost, player: mod_api::PlayerRef, level: LevelRef, tank: Cuboid) -> Option<InteractionResult> {
    let data = host.block_entity(level, tank.min).and_then(|e| e.data(&*host)).unwrap_or_default();
    let c = Contents::read(&data);
    let name = match (&c.fluid, &c.chemical) {
        (Some(f), _) => format!("{{\"translate\":\"block.{}\"}}", f.replacen(':', ".", 1)),
        (_, Some(g)) => format!("{{\"translate\":\"chemical.{}\"}}", g.replacen(':', ".", 1)),
        _ => "{\"translate\":\"gui.mekanism.empty\"}".to_owned(),
    };
    let amount = format!("{} / {}", c.amount, tank.capacity());
    crate::configurator::actionbar(
        host,
        player,
        &format!("{{\"translate\":\"generic.mekanism.stored.mb\",\"color\":\"gray\",\"with\":[{name},\"{amount}\"]}}"),
    );
    Some(InteractionResult::Success)
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for TankBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }
}

pub fn register(r: &mut dyn Registrar) {
    let casing = r.block_key("mekanism:dynamic_tank");
    let valve = r.block_key("mekanism:dynamic_valve");
    let glass = r.block_key("mekanism:structural_glass");
    let air = [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")];
    let _ = KEYS.set(Keys { casing, valve, glass, air });
    for (name, block) in [("dynamic_tank", casing), ("dynamic_valve", valve)] {
        let id = format!("mekanism:{name}");
        let kind = r.block_entity_type(name).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, TankBlock).expect("mekanism dynamic tank type");
        let is_valve = block == valve;
        // Valves answer on every face; a casing only without a side (a bucket click).
        r.block_entity_capability(&FLUIDS, &kind, move |_, at| {
            (is_valve || at.side.is_none()).then(|| Box::new(Fluids { at }) as Box<dyn ResourceHandler<FluidResource>>)
        });
        r.block_entity_capability(&CHEMICAL, &kind, move |_, at| {
            (is_valve || at.side.is_none()).then(|| Box::new(Chemicals { at }) as Box<dyn ChemicalHandler>)
        });
    }
    r.block_part(glass, TankBlock);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A world holding a hollow cuboid from `min` to `max`, with `valve` and `glass` set into
    /// its walls.
    fn world(min: [i32; 3], max: [i32; 3], valve: [i32; 3], glass: [i32; 3]) -> HashMap<[i32; 3], Cell> {
        let mut w = HashMap::new();
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    let walls = [x == min[0] || x == max[0], y == min[1] || y == max[1], z == min[2] || z == max[2]].iter().filter(|b| **b).count();
                    w.insert([x, y, z], if walls == 0 { Cell::Air } else { Cell::Casing });
                }
            }
        }
        w.insert(valve, Cell::Valve);
        w.insert(glass, Cell::Glass);
        w
    }

    fn look(w: &HashMap<[i32; 3], Cell>) -> impl FnMut([i32; 3]) -> Cell + '_ {
        |p| w.get(&p).copied().unwrap_or(Cell::Air)
    }

    #[test]
    fn a_hollow_cuboid_forms_from_any_of_its_blocks() {
        let w = world([0, 0, 0], [4, 3, 5], [2, 1, 0], [0, 2, 2]);
        let want = Cuboid { min: [0, 0, 0], max: [4, 3, 5] };
        assert_eq!(find([0, 0, 0], look(&w)), Some(want));
        assert_eq!(find([2, 1, 0], look(&w)), Some(want));
        assert_eq!(find([0, 2, 2], look(&w)), Some(want));
        assert_eq!(want.volume(), 5 * 4 * 6);
        assert_eq!(want.capacity(), 120 * 16_000);
    }

    #[test]
    fn edges_must_be_casing_and_the_inside_air() {
        // Glass on an edge.
        let w = world([0, 0, 0], [3, 3, 3], [1, 1, 0], [0, 0, 1]);
        assert_eq!(find([1, 1, 0], look(&w)), None);
        // A block inside.
        let mut w = world([0, 0, 0], [3, 3, 3], [1, 1, 0], [0, 1, 1]);
        w.insert([1, 1, 1], Cell::Other);
        assert_eq!(find([1, 1, 0], look(&w)), None);
        // A hole in a wall.
        let mut w = world([0, 0, 0], [3, 3, 3], [1, 1, 0], [0, 1, 1]);
        w.insert([2, 2, 0], Cell::Air);
        assert_eq!(find([1, 1, 0], look(&w)), None);
    }

    #[test]
    fn sizes_run_from_three_to_eighteen() {
        let w = world([0, 0, 0], [1, 2, 2], [1, 1, 0], [0, 1, 1]);
        assert_eq!(find([0, 0, 0], look(&w)), None);
        let w = world([0, 0, 0], [17, 2, 2], [1, 1, 0], [0, 1, 1]);
        assert!(find([0, 0, 0], look(&w)).is_some());
        let w = world([0, 0, 0], [18, 2, 2], [1, 1, 0], [0, 1, 1]);
        assert_eq!(find([0, 0, 0], look(&w)), None);
    }

    #[test]
    fn the_tank_holds_one_fluid_or_one_chemical() {
        let mut c = Contents::default();
        assert_eq!(c.fill("minecraft:water", false, 1000, 5000), 1000);
        assert_eq!(c.fill("minecraft:lava", false, 1000, 5000), 0);
        assert_eq!(c.fill("mekanism:hydrogen", true, 1000, 5000), 0);
        assert_eq!(c.fill("minecraft:water", false, 9000, 5000), 4000);
        assert_eq!(c.drain(Some("minecraft:lava"), false, 100), 0);
        assert_eq!(c.drain(None, true, 100), 0);
        assert_eq!(c.drain(None, false, 6000), 5000);
        assert_eq!(c, Contents::default());
        assert_eq!(c.fill("mekanism:hydrogen", true, 1000, 5000), 1000);
        assert_eq!(Contents::read(&c.write()), c);
    }
}
