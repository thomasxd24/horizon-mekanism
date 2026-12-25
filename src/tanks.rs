//! What tanks hold, as a block entity saves it.
//!
//! Chemical tanks are this mod's own: a list under `chemicals`, one compound per tank in tank
//! order (`{id, amount}`, an empty tank as `mekanism:empty`), so tank numbers stay in place.
//! Fluid tanks are Horizon's (`ModFluidTanks`): a list under `fluids` of `{Fluid, Amount}`,
//! which the game's `FLUIDS` capability reads and fills, so pipes, buckets and other mods meet
//! the machine through it.

use crate::chemical::ChemicalTank;
use mod_api::{Compound, Tag};

pub(crate) const EMPTY_CHEMICAL: &str = "mekanism:empty";
const EMPTY_FLUID: &str = "minecraft:empty";

fn int(c: &Compound, key: &str) -> i64 {
    match c.get(&key.into()) {
        Some(Tag::Int(v)) => i64::from(*v),
        Some(Tag::Long(v)) => *v,
        _ => 0,
    }
}

fn string(c: &Compound, key: &str) -> Option<String> {
    match c.get(&key.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// [`held_chemicals`], each tank cut to its capacity.
pub fn read_chemicals(nbt: &Compound, capacities: &[u64]) -> Vec<ChemicalTank> {
    let mut tanks = held_chemicals(nbt, capacities);
    tanks.iter_mut().for_each(|t| t.amount = t.amount.min(t.capacity));
    tanks
}

/// The chemical tanks in `nbt`, with the capacities given (a save with fewer tanks reads the
/// rest as empty; one with more keeps only those that still exist). A tank holding more than a
/// lowered capacity keeps it and takes no more (`IResourceContainer.deserialize`).
pub fn held_chemicals(nbt: &Compound, capacities: &[u64]) -> Vec<ChemicalTank> {
    let mut tanks: Vec<ChemicalTank> = capacities.iter().map(|&c| ChemicalTank::new(c)).collect();
    if let Some(Tag::List(list)) = nbt.get(&"chemicals".into()) {
        for (tank, tag) in tanks.iter_mut().zip(list.iter()) {
            let Tag::Compound(c) = tag else { continue };
            let id = string(c, "id").filter(|id| id != EMPTY_CHEMICAL);
            let amount = int(c, "amount").max(0) as u64;
            if let Some(id) = id
                && amount > 0
            {
                tank.chemical = Some(id);
                tank.amount = amount;
            }
        }
    }
    tanks
}

/// `read_chemicals`' writer.
pub fn write_chemicals(nbt: &mut Compound, tanks: &[ChemicalTank]) {
    nbt.insert("chemicals".into(), chemicals_tag(tanks));
}

/// The `chemicals` list alone, for merging into another block entity's data.
pub fn chemicals_tag(tanks: &[ChemicalTank]) -> Tag {
    let list = tanks
        .iter()
        .map(|t| {
            let mut c = Compound::new();
            let id = t.chemical.as_deref().filter(|_| t.amount > 0).unwrap_or(EMPTY_CHEMICAL);
            c.insert("id".into(), Tag::String(id.into()));
            c.insert("amount".into(), Tag::Long(if id == EMPTY_CHEMICAL { 0 } else { t.amount as i64 }));
            Tag::Compound(c)
        })
        .collect();
    Tag::List(list)
}

/// One fluid tank: what it holds, in millibuckets, and how much it may.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FluidTank {
    pub fluid: Option<String>,
    pub amount: u32,
    pub capacity: u32,
}

impl FluidTank {
    pub fn new(capacity: u32) -> Self {
        Self { fluid: None, amount: 0, capacity }
    }

    pub fn room(&self) -> u32 {
        self.capacity.saturating_sub(self.amount)
    }

    /// How much of `fluid` goes in (all of it fitting, or what room there is).
    pub fn insert(&mut self, fluid: &str, amount: u32, simulate: bool) -> u32 {
        if self.amount > 0 && self.fluid.as_deref() != Some(fluid) {
            return 0;
        }
        let moved = amount.min(self.room());
        if !simulate && moved > 0 {
            self.fluid = Some(fluid.to_owned());
            self.amount += moved;
        }
        moved
    }

    /// Takes up to `amount`.
    pub fn extract(&mut self, amount: u32) -> u32 {
        let moved = amount.min(self.amount);
        self.amount -= moved;
        if self.amount == 0 {
            self.fluid = None;
        }
        moved
    }
}

/// [`held_fluids`], each tank cut to its capacity.
pub fn read_fluids(nbt: &Compound, capacities: &[u32]) -> Vec<FluidTank> {
    let mut tanks = held_fluids(nbt, capacities);
    tanks.iter_mut().for_each(|t| t.amount = t.amount.min(t.capacity));
    tanks
}

/// The fluid tanks in `nbt`, in Horizon's `ModFluidTanks` save format, keeping what is over a
/// lowered capacity ([`held_chemicals`]).
pub fn held_fluids(nbt: &Compound, capacities: &[u32]) -> Vec<FluidTank> {
    let mut tanks: Vec<FluidTank> = capacities.iter().map(|&c| FluidTank::new(c)).collect();
    if let Some(Tag::List(list)) = nbt.get(&"fluids".into()) {
        for (tank, tag) in tanks.iter_mut().zip(list.iter()) {
            let Tag::Compound(c) = tag else { continue };
            let fluid = string(c, "Fluid").filter(|f| f != EMPTY_FLUID);
            let amount = int(c, "Amount").clamp(0, i64::from(u32::MAX)) as u32;
            if let Some(fluid) = fluid
                && amount > 0
            {
                tank.fluid = Some(fluid);
                tank.amount = amount;
            }
        }
    }
    tanks
}

/// `read_fluids`' writer.
pub fn write_fluids(nbt: &mut Compound, tanks: &[FluidTank]) {
    let list = tanks
        .iter()
        .map(|t| {
            let mut c = Compound::new();
            let fluid = t.fluid.as_deref().filter(|_| t.amount > 0).unwrap_or(EMPTY_FLUID);
            c.insert("Fluid".into(), Tag::String(fluid.into()));
            c.insert("Amount".into(), Tag::Int(if fluid == EMPTY_FLUID { 0 } else { t.amount.min(i32::MAX as u32) as i32 }));
            Tag::Compound(c)
        })
        .collect();
    nbt.insert("fluids".into(), Tag::List(list));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chemical_tanks_round_trip_and_keep_their_places() {
        let mut tanks = vec![ChemicalTank::new(100), ChemicalTank::new(200)];
        tanks[1].insert("mekanism:oxygen", 150, false);
        let mut nbt = Compound::new();
        write_chemicals(&mut nbt, &tanks);
        let back = read_chemicals(&nbt, &[100, 200]);
        assert_eq!(back, tanks);
        assert!(back[0].is_empty());
    }

    #[test]
    fn a_smaller_tank_cuts_what_the_save_held() {
        let mut tanks = vec![ChemicalTank::new(1000)];
        tanks[0].insert("mekanism:hydrogen", 900, false);
        let mut nbt = Compound::new();
        write_chemicals(&mut nbt, &tanks);
        assert_eq!(read_chemicals(&nbt, &[500])[0].amount, 500);
        // Held, it stays, but takes no more until it is under the capacity again.
        let mut kept = held_chemicals(&nbt, &[500]).remove(0);
        assert_eq!((kept.amount, kept.room(), kept.insert("mekanism:hydrogen", 10, false)), (900, 0, 0));
        kept.extract(450, false);
        assert_eq!(kept.insert("mekanism:hydrogen", 100, false), 50);
        // Missing tanks read empty.
        assert_eq!(read_chemicals(&nbt, &[500, 10])[1], ChemicalTank::new(10));
    }

    #[test]
    fn fluid_tanks_use_horizons_format() {
        let mut tanks = vec![FluidTank::new(10_000), FluidTank::new(1_000)];
        assert_eq!(tanks[0].insert("minecraft:water", 12_000, false), 10_000);
        assert_eq!(tanks[0].insert("minecraft:lava", 1, false), 0);
        let mut nbt = Compound::new();
        write_fluids(&mut nbt, &tanks);
        let Some(Tag::List(list)) = nbt.get(&"fluids".into()) else { panic!("no fluids list") };
        let Tag::Compound(first) = &list[0] else { panic!() };
        assert_eq!(first.get(&"Fluid".into()), Some(&Tag::String("minecraft:water".into())));
        assert_eq!(first.get(&"Amount".into()), Some(&Tag::Int(10_000)));
        let Tag::Compound(second) = &list[1] else { panic!() };
        assert_eq!(second.get(&"Fluid".into()), Some(&Tag::String("minecraft:empty".into())));
        assert_eq!(read_fluids(&nbt, &[10_000, 1_000]), tanks);
        assert_eq!(tanks[0].extract(10_001), 10_000);
        assert_eq!(tanks[0].fluid, None);
    }
}
