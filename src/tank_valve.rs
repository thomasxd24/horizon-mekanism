//! The fluids of a fluid tank and of a mechanical pipe as other blocks reach them, and the fluid
//! tank's valve (`TileEntityFluidTank.ValveJournal`): fluid put in through its top is drawn
//! falling from the lid for a second.
//!
//! They are the block entity's saved `fluids`, not the game's own block tank, which holds at most
//! 1,000,000 mB: a tier's capacity is a setting, and the creative tank's is 2^31-1.
//!
//! Adapted: Mekanism's journal follows the transaction; here the top face notes what came in and
//! the tank's next tick believes it when the tank holds more than before, so an insertion that
//! was only tried, or taken back, shows nothing.

use crate::entity_data::EntityData;
use crate::tanks::{self, FluidTank};
use mod_api::{BlockEntityTypeKey, BlockSide, Compound, Direction, FLUIDS, FluidResource, FluidStack, LevelRef, Registrar, ResourceHandler, ServerHost, Tag, Transaction};
use std::collections::HashMap;
use std::sync::Mutex;

/// `SharedConstants.TICKS_PER_SECOND`: how long it runs after the last insertion.
pub const TICKS: i32 = 20;
/// The valve's fluid, also what clients get.
pub const FLUID: &str = "valve";
const LEFT: &str = "valve_ticks";

type Place = (LevelRef, [i32; 3]);
/// What came in through a tank's top since its last tick, and what it held before.
static NOTED: Mutex<Option<HashMap<Place, (String, u32)>>> = Mutex::new(None);

/// Answers a fluid tank's `FLUIDS` up to what `tier` holds now, the top face noting insertions
/// (`ValveFluidTankWrapper`).
pub fn provide(r: &mut dyn Registrar, kind: &BlockEntityTypeKey, tier: usize) {
    r.block_entity_capability_offer(&FLUIDS, kind, crate::transfer::always(move |at| Box::new(Tank(at, tier)) as Box<dyn ResourceHandler<FluidResource>>));
}

/// The one saved tank of the block at `at`.
pub(crate) fn open(host: &dyn mod_api::Host, at: BlockSide, capacity: u32) -> Option<FluidTank> {
    let data = host.block_entity(at.level, at.pos)?.data(host)?;
    Some(tanks::held_fluids(&data, &[capacity]).remove(0))
}

/// Saves that tank, telling clients when `tell`; undone with the transaction.
pub(crate) fn save(host: &mut dyn ServerHost, at: BlockSide, tank: &FluidTank, tell: bool) -> bool {
    let Some(entity) = host.block_entity(at.level, at.pos) else { return false };
    let mut patch = Compound::new();
    tanks::write_fluids(&mut patch, std::slice::from_ref(tank));
    (if tell { entity.merge(host, patch) } else { entity.merge_quiet(host, patch) }).is_ok()
}

/// What a tank holds, as a resource.
pub(crate) fn resource_of(host: &dyn mod_api::Host, tank: &FluidTank) -> Option<FluidResource> {
    let id = tank.fluid.as_deref().filter(|_| tank.amount > 0)?;
    Some(FluidResource::of(&FluidStack::new(host.fluid_key(id)?, 1)))
}

/// The id a tank saves `resource` by; none for one with components, which a saved tank can't keep.
pub(crate) fn id_of(host: &dyn mod_api::Host, resource: &FluidResource) -> Option<String> {
    if resource.to_stack(1).has_components() {
        return None;
    }
    resource.fluid().key().map(|k| k.id(host).to_string()).filter(|id| id != "minecraft:empty")
}

/// How full clients draw a tank: its fluid and the hundredths it is filled.
fn drawn(tank: &FluidTank) -> (Option<&str>, u64) {
    (tank.fluid.as_deref().filter(|_| tank.amount > 0), (u64::from(tank.amount) * 100).div_ceil(u64::from(tank.capacity.max(1))))
}

/// A fluid tank as one face reaches it; without a side it is a player's hand.
struct Tank(BlockSide, usize);

/// `FluidTankFluidTank.insert`: what goes in, and what the tank holds then. A creative tank fills
/// up with the first fluid a player puts in, and else keeps what it has.
pub fn put(tank: &FluidTank, creative: bool, by_hand: bool, id: &str, amount: u32) -> (u32, FluidTank) {
    let mut after = tank.clone();
    let went = after.insert(id, amount, false);
    if !creative {
        return (went, after);
    }
    if tank.amount == 0 && by_hand && went > 0 {
        after.amount = after.capacity;
        return (amount, after);
    }
    (went, tank.clone())
}

impl Tank {
    fn capacity(&self) -> u32 {
        crate::logistics::fluid_tank(self.1).0.min(i32::MAX as u32)
    }

    fn creative(&self) -> bool {
        self.1 == crate::config::CREATIVE
    }

    /// What goes in, here and in the tanks above.
    fn fill(&self, host: &mut dyn ServerHost, resource: &FluidResource, amount: u32) -> u32 {
        let Some(id) = id_of(&*host, resource) else { return 0 };
        let Some(tank) = open(&*host, self.0, self.capacity()) else { return 0 };
        let (mut went, after) = put(&tank, self.creative(), self.0.side.is_none(), &id, amount);
        if after != tank && !save(host, self.0, &after, drawn(&after) != drawn(&tank)) {
            return 0;
        }
        if went > 0 && self.0.side == Some(Direction::Up) {
            let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
            noted.get_or_insert_default().entry((self.0.level, self.0.pos)).or_insert((id.clone(), tank.amount));
        }
        // What is left over goes on to the tank above.
        if went < amount && after.fluid.as_deref() == Some(id.as_str()) {
            let [x, y, z] = self.0.pos;
            if let Some(tier) = crate::logistics::fluid_tank_tier(&*host, self.0.level, [x, y + 1, z]) {
                let above = BlockSide { pos: [x, y + 1, z], side: Some(Direction::Down), ..self.0 };
                went += Tank(above, tier).fill(host, resource, amount - went);
            }
        }
        went
    }
}

impl ResourceHandler<FluidResource> for Tank {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, _: usize) -> Option<FluidResource> {
        resource_of(&*host, &open(&*host, self.0, self.capacity())?)
    }
    fn amount(&self, host: &mut dyn ServerHost, _: usize) -> u32 {
        open(&*host, self.0, self.capacity()).map_or(0, |t| t.amount)
    }
    fn capacity(&self, _: &mut dyn ServerHost, _: usize, _: &FluidResource) -> u32 {
        self.capacity()
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        if index == 0 { self.fill(host, resource, amount) } else { 0 }
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some(id) = id_of(&*host, resource).filter(|_| index == 0) else { return 0 };
        let Some(tank) = open(&*host, self.0, self.capacity()).filter(|t| t.fluid.as_deref() == Some(id.as_str())) else { return 0 };
        let mut after = tank.clone();
        let came = after.extract(amount);
        // A creative tank gives without emptying.
        if came == 0 || self.creative() || save(host, self.0, &after, drawn(&after) != drawn(&tank)) { came } else { 0 }
    }
}

/// The valve a tick on: started over by what came in when the tank now `held` more, else one
/// tick closer to its end (`TileEntityFluidTank.onUpdateServer`).
pub fn next(valve: Option<(String, i32)>, noted: Option<(String, u32)>, held: u32) -> Option<(String, i32)> {
    match noted {
        Some((id, before)) if held > before => Some((id, TICKS)),
        _ => valve.map(|(id, left)| (id, left - 1)).filter(|(_, left)| *left > 0),
    }
}

/// The fluid a tank's valve shows.
pub fn fluid(nbt: &Compound) -> Option<String> {
    match nbt.get(&FLUID.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// Runs the valve of the tank at `pos`, which `held` this much as its tick began.
pub fn tick(level: LevelRef, pos: [i32; 3], nbt: &mut Compound, held: u32) {
    let noted = NOTED.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|n| n.remove(&(level, pos)));
    let left = match nbt.get(&LEFT.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    let valve = fluid(nbt).map(|id| (id, left));
    if valve.is_none() && noted.is_none() {
        return;
    }
    match next(valve, noted, held) {
        Some((id, left)) => {
            nbt.insert(FLUID.into(), Tag::String(id.as_str().into()));
            nbt.insert(LEFT.into(), Tag::Int(left));
        }
        None => {
            nbt.remove(&FLUID.into());
            nbt.remove(&LEFT.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_creative_tank_fills_by_hand_and_voids_the_rest() {
        let empty = FluidTank::new(i32::MAX as u32);
        let (went, full) = put(&empty, true, true, "minecraft:lava", 1_000);
        assert_eq!((went, full.amount, full.fluid.as_deref()), (1_000, i32::MAX as u32, Some("minecraft:lava")));
        assert_eq!(put(&empty, true, false, "minecraft:lava", 1_000), (1_000, empty.clone()), "a pipe's is gone");
        assert_eq!(put(&full, true, true, "minecraft:lava", 1_000).0, 0, "full");
        assert_eq!(put(&full, true, true, "minecraft:water", 1_000).0, 0);
    }

    #[test]
    fn a_tank_takes_more_than_the_games_own_block_tank() {
        let (went, tank) = put(&FluidTank::new(5_000_000), false, false, "minecraft:water", 7_000_000);
        assert_eq!((went, tank.amount), (5_000_000, 5_000_000));
        assert_eq!(drawn(&tank), (Some("minecraft:water"), 100));
        assert_eq!(drawn(&FluidTank::new(10)), (None, 0));
    }

    #[test]
    fn the_valve_runs_a_second_after_the_last_insertion() {
        let water = || "minecraft:water".to_owned();
        assert_eq!(next(None, Some((water(), 0)), 250), Some((water(), 20)));
        // Tried or taken back: the tank holds no more.
        assert_eq!(next(None, Some((water(), 250)), 250), None);
        assert_eq!(next(Some((water(), 20)), None, 250), Some((water(), 19)));
        assert_eq!(next(Some((water(), 1)), None, 250), None);
        assert_eq!(next(Some((water(), 3)), Some((water(), 100)), 200), Some((water(), 20)));
    }
}
