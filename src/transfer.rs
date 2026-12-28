//! Moving chemicals and fluids between blocks.
//!
//! Chemicals have no game capability, so this mod declares its own, `mekanism:chemical`
//! ([`CHEMICAL`]), and answers it for every block entity that has chemical tanks. Its handler
//! reads the neighbour's saved `chemicals` and merges the changed list back through the host,
//! inside the caller's transaction, so an abort puts the tanks back. Other mods can look the
//! capability up by name and use the same trait.
//!
//! Fluids use the game's `FLUIDS` capability, which answers for every block declaring
//! `ModFluidTanks` (and vanilla's own fluid holders).
//!
//! A block entity can't reach its own capability during its own tick (docs/API_GAPS.md, gap 7),
//! so a tick edits its own tanks directly and only asks its neighbours.

use crate::entity_data::EntityData;
use crate::chemical::{ChemicalStack, ChemicalTank};
use crate::chemical_api::{CHEMICAL_V1, ChemicalAmount, MekanismChemicalV1};
use crate::sides::ChemSides;
use crate::tanks;
use mod_api::{
    BlockSide, CapabilityKey, Compound, Direction, FluidResource, FluidStack, Host, HostTransaction, LevelRef,
    Registrar, ServerHost, Transaction, FLUIDS,
};
use std::sync::Arc;

/// A block entity capability provider that answers on every face (and without one) with the
/// handler `build` makes for the side asked (the SDK's offer form).
pub fn always<T: ?Sized + 'static>(
    build: impl Fn(BlockSide) -> Box<T> + Clone + Send + Sync + 'static,
) -> impl Fn(&dyn mod_api::LevelHost, [i32; 3], Option<Direction>, &mut mod_api::CapabilityOffer<'_, T>) + Send + Sync + 'static {
    move |_, _, _, offer| {
        let build = build.clone();
        offer.offer(move |_, at| build(at));
    }
}

/// `always`, but only on the faces `on` accepts (`None` is a call without a side).
pub fn only_on<T: ?Sized + 'static>(
    on: impl Fn(Option<Direction>) -> bool + Send + Sync + 'static,
    build: impl Fn(BlockSide) -> Box<T> + Clone + Send + Sync + 'static,
) -> impl Fn(&dyn mod_api::LevelHost, [i32; 3], Option<Direction>, &mut mod_api::CapabilityOffer<'_, T>) + Send + Sync + 'static {
    move |_, _, side, offer| {
        if on(side) {
            let build = build.clone();
            offer.offer(move |_, at| build(at));
        }
    }
}

/// A block's chemical tanks as one side reaches them (the chemical counterpart of
/// `ResourceHandler<FluidResource>`).
pub trait ChemicalHandler: Send + Sync {
    /// How many tanks it has.
    fn tanks(&self, host: &mut dyn ServerHost) -> usize;
    /// What tank `tank` holds.
    fn contents(&self, host: &mut dyn ServerHost, tank: usize) -> Option<ChemicalStack>;
    /// Puts up to `amount` of `chemical` in wherever it goes: how much went.
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, chemical: &str, amount: u64) -> u64;
    /// Takes up to `amount` out of the first tank that gives anything (of `chemical` only, when
    /// one is named): what came.
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, chemical: Option<&str>, amount: u64)
        -> Option<ChemicalStack>;
    /// Tank `tank` itself, for the gauge dropper (`AutomationType.MANUAL`: a player may empty
    /// an input tank, not fill an output one): lets `edit` change it, with whether it takes
    /// `offer`, and saves. `None` when there is no such tank.
    fn by_hand(&self, _: &mut dyn ServerHost, _tank: usize, _offer: Option<&str>, _: crate::dropper::Edit<'_>) -> Option<bool> {
        None
    }
}

/// Mekanism's chemical capability (`Capabilities.CHEMICAL`).
pub const CHEMICAL: CapabilityKey<dyn ChemicalHandler> = CapabilityKey::new("mekanism:chemical");

/// Whether automation may extract from a tank. Kept off the existing native handler contract.
pub(crate) trait ChemicalPermissions: ChemicalHandler {
    fn can_extract(&self, _: &mut dyn ServerHost, _: usize) -> bool { false }
}

/// Wrap the very same handler, keeping the native-only dropper closure out of the wire contract.
pub(crate) struct ChemicalExtension<H>(pub H);

impl<H: ChemicalPermissions> MekanismChemicalV1 for ChemicalExtension<H> {
    fn tanks(&self, host: &mut dyn ServerHost) -> u32 {
        u32::try_from(self.0.tanks(host)).unwrap_or(u32::MAX)
    }

    fn contents(&self, host: &mut dyn ServerHost, tank: u32) -> Option<ChemicalAmount> {
        let tank = tank as usize;
        if tank >= self.0.tanks(host) { return None; }
        self.0.contents(host, tank).filter(|s| s.amount > 0).map(|s| ChemicalAmount { id: s.id, amount: s.amount })
    }

    fn can_extract(&self, host: &mut dyn ServerHost, tank: u32) -> bool {
        let tank = tank as usize;
        tank < self.0.tanks(host) && self.0.can_extract(host, tank)
    }

    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, id: &str, amount: u64) -> u64 {
        if amount == 0 || id == crate::tanks::EMPTY_CHEMICAL || host.transaction_current().as_ref() != Some(tx) { return 0; }
        self.0.insert(host, tx, id, amount)
    }

    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, id: Option<&str>, amount: u64) -> Option<ChemicalAmount> {
        if amount == 0 || host.transaction_current().as_ref() != Some(tx) { return None; }
        self.0.extract(host, tx, id, amount).filter(|s| s.amount > 0).map(|s| ChemicalAmount { id: s.id, amount: s.amount })
    }

    fn radioactivity(&self, _: &mut dyn ServerHost, id: &str) -> Option<f64> {
        use std::{collections::BTreeSet, sync::OnceLock};
        static IDS: OnceLock<BTreeSet<String>> = OnceLock::new();
        let ids = IDS.get_or_init(|| crate::chemical::ids().into_iter().collect());
        (id != crate::tanks::EMPTY_CHEMICAL && ids.contains(id)).then(|| crate::radiation::radioactivity(id))
    }
}

/// Register both faces of the API together; a new native provider must not forget its Wasm twin.
pub(crate) fn provide_chemical<H: ChemicalPermissions + 'static>(
    r: &mut dyn Registrar,
    kind: &mod_api::BlockEntityTypeKey,
    on: impl Fn(Option<Direction>) -> bool + Clone + Send + Sync + 'static,
    build: impl Fn(BlockSide) -> H + Clone + Send + Sync + 'static,
) {
    let native = build.clone();
    r.block_entity_capability_offer(&CHEMICAL, kind, only_on(on.clone(), move |at| Box::new(native(at)) as Box<dyn ChemicalHandler>));
    r.block_entity_capability_offer(&CHEMICAL_V1, kind, only_on(on, move |at| Box::new(ChemicalExtension(build(at))) as Box<dyn MekanismChemicalV1>));
}

/// Whether tank `tank` takes `chemical`.
pub type Accepts = Box<dyn Fn(usize, &str) -> bool + Send + Sync>;

/// Which of a block's chemical tanks other blocks may fill and drain.
pub struct ChemicalPorts {
    pub capacities: Vec<u64>,
    /// Tanks a fill may reach.
    pub inputs: Vec<usize>,
    /// Tanks a drain may take from.
    pub outputs: Vec<usize>,
    /// Whether tank `tank` takes `chemical` (a machine's input tank takes only what one of its
    /// recipes uses).
    pub accepts: Accepts,
}

impl ChemicalPorts {
    /// Fills the first input tank that takes `chemical`; how much went.
    pub fn fill(&self, tanks: &mut [ChemicalTank], chemical: &str, amount: u64) -> u64 {
        self.fill_through(&self.inputs, tanks, chemical, amount)
    }

    /// Fills the first of `through` that is an input tank and takes `chemical`.
    fn fill_through(&self, through: &[usize], tanks: &mut [ChemicalTank], chemical: &str, amount: u64) -> u64 {
        for &i in through.iter().filter(|i| self.inputs.contains(i)) {
            let Some(tank) = tanks.get_mut(i) else { continue };
            if !(self.accepts)(i, chemical) {
                continue;
            }
            let went = tank.insert(chemical, amount, false);
            if went > 0 {
                return went;
            }
        }
        0
    }

    /// Drains the first output tank holding something (of `chemical`, if named).
    pub fn drain(&self, tanks: &mut [ChemicalTank], chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        self.drain_through(&self.outputs, tanks, chemical, amount)
    }

    /// Drains the first of `through` that is an output tank holding something.
    fn drain_through(&self, through: &[usize], tanks: &mut [ChemicalTank], chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        for &i in through.iter().filter(|i| self.outputs.contains(i)) {
            let Some(tank) = tanks.get_mut(i) else { continue };
            if tank.is_empty() || chemical.is_some_and(|c| tank.chemical.as_deref() != Some(c)) {
                continue;
            }
            return tank.extract(amount, false);
        }
        None
    }
}

/// [`CHEMICAL`] for a block entity of this mod: its saved tanks.
struct SavedChemicals {
    at: BlockSide,
    ports: Arc<ChemicalPorts>,
    sides: Option<Arc<ChemSides>>,
    /// A tube: its push and none sides take nothing in (`networks::side_accepts`).
    tube: bool,
    /// The capacity of a tiered block's one tank, read when used.
    live: Option<Live>,
}

/// A tier's capacity as the settings have it now, and the tier.
pub type Live = (fn(usize) -> u64, usize);

impl SavedChemicals {
    fn read(&self, host: &mut dyn ServerHost) -> Option<(mod_api::BlockEntityRef, Vec<ChemicalTank>)> {
        let entity = host.block_entity(self.at.level, self.at.pos)?;
        let data = entity.data(&*host)?;
        let list = match self.live {
            Some((capacity, tier)) => tanks::held_chemicals(&data, &[capacity(tier)]),
            None => tanks::read_chemicals(&data, &self.ports.capacities),
        };
        Some((entity, list))
    }

    /// The tanks the face asked through reaches, to fill and to drain (`ChemicalSlotInfo`):
    /// every input and output without a side or a configuration.
    fn reach(&self, host: &mut dyn ServerHost) -> (Vec<usize>, Vec<usize>) {
        let (Some(side), Some(sides)) = (self.at.side, &self.sides) else {
            return (self.ports.inputs.clone(), self.ports.outputs.clone());
        };
        let t = crate::sides::type_at(host, self.at, side, crate::sides::Transmission::Chemical, sides.defaults);
        match sides.reach(t) {
            Some(info) => (
                if info.fill { info.tanks.clone() } else { Vec::new() },
                if info.drain { info.tanks.clone() } else { Vec::new() },
            ),
            None => (Vec::new(), Vec::new()),
        }
    }

    fn write(&self, host: &mut dyn ServerHost, entity: mod_api::BlockEntityRef, list: &[ChemicalTank]) -> bool {
        let mut data = Compound::new();
        data.insert("chemicals".into(), tanks::chemicals_tag(list));
        entity.merge(host, data).is_ok()
    }
}

impl ChemicalHandler for SavedChemicals {
    fn tanks(&self, host: &mut dyn ServerHost) -> usize {
        let (fill, drain) = self.reach(host);
        if fill.is_empty() && drain.is_empty() {
            return 0;
        }
        self.ports.capacities.len()
    }

    fn contents(&self, host: &mut dyn ServerHost, tank: usize) -> Option<ChemicalStack> {
        let (_, list) = self.read(host)?;
        let t = list.get(tank)?;
        Some(ChemicalStack { id: t.chemical.clone()?, amount: t.amount })
    }

    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: &str, amount: u64) -> u64 {
        if self.tube && !crate::networks::side_accepts(&*host, self.at) {
            return 0;
        }
        let (fill, _) = self.reach(host);
        let Some((entity, mut list)) = self.read(host) else { return 0 };
        let went = self.ports.fill_through(&fill, &mut list, chemical, amount);
        if went > 0 && !self.write(host, entity, &list) {
            return 0;
        }
        went
    }

    fn by_hand(&self, host: &mut dyn ServerHost, tank: usize, offer: Option<&str>, edit: crate::dropper::Edit<'_>) -> Option<bool> {
        let (entity, mut list) = self.read(host)?;
        let t = list.get_mut(tank)?;
        let takes = offer.is_some_and(|c| self.ports.inputs.contains(&tank) && (self.ports.accepts)(tank, c));
        let mut own = crate::dropper::Own { id: t.chemical.clone(), amount: t.amount, capacity: t.capacity, fluid: false, takes, creative: false };
        let changed = edit(&mut own);
        (t.chemical, t.amount) = (own.id, own.amount);
        Some(changed && self.write(host, entity, &list))
    }

    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let (_, drain) = self.reach(host);
        let (entity, mut list) = self.read(host)?;
        let out = self.ports.drain_through(&drain, &mut list, chemical, amount)?;
        if out.amount > 0 && !self.write(host, entity, &list) {
            return None;
        }
        Some(out)
    }
}

impl ChemicalPermissions for SavedChemicals {
    fn can_extract(&self, host: &mut dyn ServerHost, tank: usize) -> bool {
        self.ports.outputs.contains(&tank) && self.reach(host).1.contains(&tank)
    }
}

/// Answers [`CHEMICAL`] for block entities of `kind` with `ports`.
pub fn provide(r: &mut dyn Registrar, kind: &mod_api::BlockEntityTypeKey, ports: ChemicalPorts) {
    provide_with(r, kind, ports, None, false, None);
}

/// One tank any chemical goes into and out of.
fn open_tank((capacity, tier): Live) -> ChemicalPorts {
    ChemicalPorts { capacities: vec![capacity(tier)], inputs: vec![0], outputs: vec![0], accepts: Box::new(|_, _| true) }
}

/// [`provide`] for a pressurized tube, whose push and none sides refuse inserts.
pub fn provide_tube(r: &mut dyn Registrar, kind: &mod_api::BlockEntityTypeKey, live: Live) {
    provide_with(r, kind, open_tank(live), None, true, Some(live));
}

/// [`provide_sided`] for a chemical tank.
pub fn provide_tank(r: &mut dyn Registrar, block: mod_api::BlockKey, kind: &mod_api::BlockEntityTypeKey, live: Live, sides: ChemSides) {
    let sides = Arc::new(sides);
    crate::sides::register_chemicals(block, sides.clone());
    provide_with(r, kind, open_tank(live), Some(sides), false, Some(live));
}

/// [`provide`], each face narrowed by `sides` (Mekanism's chemical side configuration), which
/// the configurator then changes on `block`.
pub fn provide_sided(r: &mut dyn Registrar, block: mod_api::BlockKey, kind: &mod_api::BlockEntityTypeKey, ports: ChemicalPorts, sides: ChemSides) {
    let sides = Arc::new(sides);
    crate::sides::register_chemicals(block, sides.clone());
    provide_with(r, kind, ports, Some(sides), false, None);
}

fn provide_with(r: &mut dyn Registrar, kind: &mod_api::BlockEntityTypeKey, ports: ChemicalPorts, sides: Option<Arc<ChemSides>>, tube: bool, live: Option<Live>) {
    let ports = Arc::new(ports);
    provide_chemical(r, kind, |_| true, move |at| SavedChemicals { at, ports: ports.clone(), sides: sides.clone(), tube, live });
}

pub fn offset(pos: [i32; 3], side: Direction) -> [i32; 3] {
    let n = side.normal();
    [pos[0] + n[0], pos[1] + n[1], pos[2] + n[2]]
}

pub fn direction(name: &str) -> Option<Direction> {
    Some(match name {
        "down" => Direction::Down,
        "up" => Direction::Up,
        "north" => Direction::North,
        "south" => Direction::South,
        "west" => Direction::West,
        "east" => Direction::East,
        _ => return None,
    })
}

/// Pushes up to `max` of `tank` into the chemical handlers on `sides`, sharing it evenly
/// (Mekanism's `ChemicalUtil.emit`). Returns what left, already taken out of `tank`.
pub fn emit_chemical(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut ChemicalTank, max: u64) -> u64 {
    let Some(chemical) = tank.chemical.clone().filter(|_| tank.amount > 0) else { return 0 };
    let budget = tank.amount.min(max);
    if budget == 0 {
        return 0;
    }
    let targets: Vec<_> = sides
        .iter()
        .filter_map(|&side| level.capability(host, &CHEMICAL, offset(pos, side), Some(side.opposite())))
        .collect();
    if targets.is_empty() {
        return 0;
    }
    let mut moved = 0u64;
    let mut open: Vec<usize> = (0..targets.len()).collect();
    // Even shares; what a full target couldn't take goes round again to the others.
    while !open.is_empty() && moved < budget {
        let left = budget - moved;
        let n = open.len() as u64;
        let mut still = Vec::new();
        let mut gave = 0;
        for (k, &i) in open.iter().enumerate() {
            let share = left / n + u64::from((k as u64) < left % n);
            if share == 0 {
                continue;
            }
            let went: Result<u64, ()> = host.transaction(|h, tx| Ok(targets[i].insert(h, tx, &chemical, share)));
            let went = went.unwrap_or(0).min(share);
            gave += went;
            if went == share {
                still.push(i);
            }
        }
        moved += gave;
        if gave == 0 {
            break;
        }
        open = still;
    }
    tank.extract(moved, false);
    moved
}

/// Pulls up to `max` from the chemical handlers on `sides` into `tank` (a tube's intake).
pub fn pull_chemical(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut ChemicalTank, max: u64, skip: impl Fn(&dyn Host, [i32; 3]) -> bool) -> u64 {
    let mut pulled = 0;
    for &side in sides {
        let room = tank.room().min(max - pulled);
        if room == 0 {
            break;
        }
        let at = offset(pos, side);
        if skip(&*host, at) {
            continue;
        }
        let Some(cap) = level.capability(host, &CHEMICAL, at, Some(side.opposite())) else { continue };
        let want = tank.chemical.clone().filter(|_| tank.amount > 0);
        let got: Result<Option<ChemicalStack>, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, want.as_deref(), room)));
        if let Ok(Some(stack)) = got
            && stack.amount > 0
        {
            let went = tank.insert(&stack.id, stack.amount, false);
            pulled += went;
        }
    }
    pulled
}

/// Pushes up to `max` of fluid tank `tank` into the fluid handlers on `sides`. Returns what
/// left, already taken out of `tank`.
pub fn emit_fluid(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut tanks::FluidTank, max: u32) -> u32 {
    let Some(fluid) = tank.fluid.clone().filter(|_| tank.amount > 0) else { return 0 };
    let Some(key) = host.fluid_key(&fluid) else { return 0 };
    let resource = FluidResource::of(&FluidStack::new(key, 1));
    let mut moved = 0;
    for &side in sides {
        let want = tank.amount.min(max).saturating_sub(moved);
        if want == 0 {
            break;
        }
        let Some(cap) = level.capability(host, &FLUIDS, offset(pos, side), Some(side.opposite())) else { continue };
        let went: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert_any(h, tx, &resource, want)));
        moved += went.unwrap_or(0).min(want);
    }
    tank.extract(moved);
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only_oxygen_in_first(tank: usize, chemical: &str) -> bool {
        tank != 0 || chemical == "mekanism:oxygen"
    }

    #[test]
    fn ports_fill_inputs_that_accept_and_drain_outputs() {
        let ports = ChemicalPorts { capacities: vec![100, 100], inputs: vec![0], outputs: vec![1], accepts: Box::new(only_oxygen_in_first) };
        let mut list = vec![ChemicalTank::new(100), ChemicalTank::new(100)];
        assert_eq!(ports.fill(&mut list, "mekanism:hydrogen", 50), 0);
        assert_eq!(ports.fill(&mut list, "mekanism:oxygen", 150), 100);
        // Output tank 1 is empty: nothing drains, and the input can't be drained.
        assert_eq!(ports.drain(&mut list, None, 10), None);
        list[1].insert("mekanism:chlorine", 30, false);
        assert_eq!(ports.drain(&mut list, Some("mekanism:oxygen"), 10), None);
        assert_eq!(ports.drain(&mut list, None, 100).map(|s| s.amount), Some(30));
        assert!(list[1].is_empty());
        assert_eq!(list[0].amount, 100);
    }
}

/// Chemical tanks kept in block entity data, through the SDK's fake host (horizon#25227).
#[cfg(all(test, host_tests))]
mod host_tests {
    use super::*;
    use mod_api::testing::FakeHost;

    const POS: [i32; 3] = [0, 64, 0];

    fn tank_at(host: &mut FakeHost) -> SavedChemicals {
        mod_api::__private::initialize().unwrap();
        host.level.set_block(POS, "mekanism:basic_chemical_tank");
        host.level.block_entity(POS);
        let ports = ChemicalPorts { capacities: vec![64_000], inputs: vec![0], outputs: vec![0], accepts: Box::new(|_, _| true) };
        SavedChemicals { at: BlockSide { level: host.level.level(), pos: POS, side: None }, ports: Arc::new(ports), sides: None, tube: false, live: None }
    }

    /// A fill writes the `chemicals` list into the block entity's data, and a drain reads it back.
    #[test]
    fn host_tests_a_filled_tank_saves_its_chemical_and_drains_it() {
        let _phase = mod_api::__private::PhaseOwner::scope(mod_api::__private::ModPhase::World);
        let mut host = FakeHost::new();
        let tank = tank_at(&mut host);
        let went = host.transaction(|h, tx| Ok::<_, ()>(tank.insert(h, tx, "mekanism:hydrogen", 70_000))).unwrap();
        assert_eq!(went, 64_000);
        let data = host.level.block_entity_at(POS).unwrap().data.clone();
        assert_eq!(tanks::read_chemicals(&data, &[64_000])[0].amount, 64_000);
        assert_eq!(tank.contents(&mut host, 0).map(|s| (s.id, s.amount)), Some(("mekanism:hydrogen".to_owned(), 64_000)));
        let out = host.transaction(|h, tx| Ok::<_, ()>(tank.extract(h, tx, Some("mekanism:oxygen"), 10))).unwrap();
        assert_eq!(out, None);
        let out = host.transaction(|h, tx| Ok::<_, ()>(tank.extract(h, tx, None, 4_000))).unwrap();
        assert_eq!(out.map(|s| s.amount), Some(4_000));
        assert_eq!(tank.contents(&mut host, 0).map(|s| s.amount), Some(60_000));
    }

    /// Data written by an earlier save (a `/data merge`, or the world loading) is what the tank holds.
    #[test]
    fn host_tests_saved_data_is_what_the_tank_holds() {
        let _phase = mod_api::__private::PhaseOwner::scope(mod_api::__private::ModPhase::World);
        let mut host = FakeHost::new();
        let tank = tank_at(&mut host);
        let mut list = vec![ChemicalTank::new(64_000)];
        list[0].insert("mekanism:oxygen", 1_234, false);
        host.level.block_entity(POS).data.insert("chemicals".into(), tanks::chemicals_tag(&list));
        assert_eq!(tank.contents(&mut host, 0).map(|s| (s.id, s.amount)), Some(("mekanism:oxygen".to_owned(), 1_234)));
    }
}
