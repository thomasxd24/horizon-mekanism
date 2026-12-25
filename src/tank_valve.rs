//! The fluid tank's valve (`TileEntityFluidTank.ValveJournal`): fluid put in through its top is
//! drawn falling from the lid for a second.
//!
//! Adapted: Mekanism's journal follows the transaction; here the top face notes what came in and
//! the tank's next tick believes it when the tank holds more than before, so an insertion that
//! was only tried, or taken back, shows nothing.

use crate::networks::inner;
use mod_api::{BlockEntityTypeKey, BlockSide, Compound, Direction, FLUIDS, FluidResource, LevelRef, Registrar, ResourceHandler, ServerHost, Tag, Transaction};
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

/// Answers a fluid tank's `FLUIDS` with the game's own handler up to what `tier` holds now, the
/// top face noting insertions (`ValveFluidTankWrapper`).
pub fn provide(r: &mut dyn Registrar, kind: &BlockEntityTypeKey, tier: usize) {
    r.block_entity_capability_offer_before_game(&FLUIDS, kind, move |_, _, _, offer| {
        if !crate::networks::asking_inner() {
            offer.offer(move |_, at| Box::new(Tank(at, tier)) as Box<dyn ResourceHandler<FluidResource>>);
        }
    });
}

/// The game's own tank as one face reaches it, up to what its tier holds now; the top notes
/// what comes in for the valve.
struct Tank(BlockSide, usize);

impl ResourceHandler<FluidResource> for Tank {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        inner(host, self.0, &FLUIDS).map_or(0, |f| f.size(host))
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<FluidResource> {
        inner(host, self.0, &FLUIDS).and_then(|f| f.resource(host, index))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        inner(host, self.0, &FLUIDS).map_or(0, |f| f.amount(host, index))
    }
    fn capacity(&self, host: &mut dyn ServerHost, index: usize, resource: &FluidResource) -> u32 {
        inner(host, self.0, &FLUIDS).map_or(0, |f| f.capacity(host, index, resource).min(crate::logistics::fluid_tank(self.1).0))
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some(tank) = inner(host, self.0, &FLUIDS) else { return 0 };
        let before = tank.amount(host, index);
        let room = crate::logistics::fluid_tank(self.1).0.saturating_sub(before);
        if room == 0 {
            return 0;
        }
        let went = tank.insert(host, tx, index, resource, amount.min(room));
        if went > 0
            && self.0.side == Some(Direction::Up)
            && let Some(key) = resource.fluid().key()
        {
            let id = key.id(&*host).to_string();
            let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
            noted.get_or_insert_default().entry((self.0.level, self.0.pos)).or_insert((id, before));
        }
        went
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        inner(host, self.0, &FLUIDS).map_or(0, |f| f.extract(host, tx, index, resource, amount))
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
