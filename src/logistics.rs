//! Moving chemicals and fluids: pressurized tubes, mechanical pipes, chemical tanks and fluid
//! tanks.
//!
//! As with universal cables (`power.rs`), there is no network object: each tube or pipe keeps
//! its own buffer and passes it on every tick, freely into anything that is not a tube or pipe
//! and down the gradient into tubes and pipes, which carries a chemical or fluid along a line.
//! Machines and tanks push their outputs into them. Each arm has a mode, set with a sneaking
//! configurator click on it (`ConnectionType`): normal and push arms pass the line's contents
//! on, a pull arm takes from the block beside it instead (`BufferedResourceTransmitter
//! .pullFromAcceptors`), and a none arm does neither.

use crate::chemical::ChemicalTank;
use crate::tanks::{self, FluidTank};
use crate::transfer::{self, ChemicalPorts, CHEMICAL};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, Compound, Direction, FluidResource, FluidStack, Host, HostTransaction,
    LevelRef, LevelSide, ModFluidTanks, Registrar, ServerHost, FLUIDS,
};
use std::sync::OnceLock;

/// Tube tiers: mB a tube holds and passes on each tick (`assumed`, PORT.md).
pub const TUBES: [(&str, u64); 4] = [("basic", 4_000), ("advanced", 16_000), ("elite", 256_000), ("ultimate", 1_024_000)];
/// Tube tiers' transfer rate, which is what a pull arm takes a tick (`TubeTier`).
pub const TUBE_PULL: [u64; 4] = [750, 2_000, 64_000, 256_000];
/// Pipe tiers: mB a pipe holds, and mB it passes on each tick (Mekanism wiki, Mechanical Pipe).
pub const PIPES: [(&str, u32, u32); 4] = [("basic", 2_000, 250), ("advanced", 8_000, 1_000), ("elite", 32_000, 8_000), ("ultimate", 128_000, 32_000)];
/// Chemical tank tiers: capacity and output per tick, mB (Mekanism wiki, Chemical Tanks).
pub const CHEMICAL_TANKS: [(&str, u64, u64); 5] = [
    ("basic", 64_000, 1_000),
    ("advanced", 256_000, 16_000),
    ("elite", 1_024_000, 128_000),
    ("ultimate", 8_192_000, 512_000),
    ("creative", u64::MAX / 2, u64::MAX / 2),
];
/// Fluid tank tiers: capacity and output per tick, mB (`assumed`, PORT.md).
pub const FLUID_TANKS: [(&str, u32, u32); 5] = [
    ("basic", 32_000, 1_000),
    ("advanced", 64_000, 4_000),
    ("elite", 128_000, 16_000),
    ("ultimate", 256_000, 64_000),
    ("creative", i32::MAX as u32, i32::MAX as u32),
];

static TUBE_BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();
static PIPE_BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();

/// How much each receiver may take from a holder with `mine`: one of the same kind takes half
/// the difference so two settle, others what fits (as `power::plan_push`).
pub fn plan(budget: u64, mine: u64, receivers: &[(bool, u64, u64)]) -> Vec<u64> {
    let as_i64 = |v: u64| v.min(i64::MAX as u64) as i64;
    let rx: Vec<(bool, i64, i64)> = receivers.iter().map(|&(same, amount, room)| (same, as_i64(amount), as_i64(room))).collect();
    crate::power::plan_push(as_i64(budget), as_i64(mine), &rx).into_iter().map(|v| v.max(0) as u64).collect()
}

fn is(level: LevelRef, host: &dyn Host, at: [i32; 3], list: &OnceLock<Vec<BlockKey>>) -> bool {
    let Some(block) = level.block(host, at) else { return false };
    list.get().is_some_and(|l| l.contains(&block))
}

#[derive(Clone, Copy)]
enum Kind {
    Tube { capacity: u64, pull: u64 },
    Pipe { capacity: u32, rate: u32 },
    ChemicalTank { capacity: u64, rate: u64, creative: bool },
    FluidTank { capacity: u32, rate: u32, creative: bool },
}

struct Holder(Kind);

#[mod_api::horizon_part]
impl mod_api::BlockPart for Holder {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Holder {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        match self.0 {
            Kind::Tube { capacity, .. } | Kind::ChemicalTank { capacity, .. } => tanks::write_chemicals(&mut nbt, &[ChemicalTank::new(capacity)]),
            Kind::Pipe { capacity, .. } | Kind::FluidTank { capacity, .. } => tanks::write_fluids(&mut nbt, &[FluidTank::new(capacity)]),
        }
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = event.entity.nbt.clone();
        let mut nbt = before.clone();
        match self.0 {
            Kind::Tube { capacity, pull } => {
                let mut tank = tanks::read_chemicals(&nbt, &[capacity]).remove(0);
                let (push, pulls) = arms(&nbt);
                pull_chemical(host, level, pos, &pulls, &mut tank, pull);
                push_chemical(host, level, pos, &push, &mut tank, capacity);
                tanks::write_chemicals(&mut nbt, &[tank]);
            }
            Kind::ChemicalTank { capacity, rate, creative } => {
                let mut tank = tanks::read_chemicals(&nbt, &[capacity]).remove(0);
                let facing = crate::sides::facing(&*host, level, pos);
                let config = crate::sides::chem_config_of("basic_chemical_tank"); // every tier has the same preset
                let out_sides = config.map(|c| crate::sides::eject_sides(&nbt, facing, &c, 0)).unwrap_or_default();
                let held = tank.clone();
                transfer::emit_chemical(host, level, pos, &out_sides, &mut tank, rate);
                if creative {
                    tank = held;
                }
                crate::comparator::report(host, level, pos, crate::comparator::from_contents(u128::from(tank.amount), u128::from(tank.capacity)));
                tanks::write_chemicals(&mut nbt, &[tank]);
            }
            Kind::Pipe { capacity, rate } => {
                let mut tank = tanks::read_fluids(&nbt, &[capacity]).remove(0);
                let (push, pulls) = arms(&nbt);
                pull_fluid(host, level, pos, &pulls, &mut tank, rate);
                push_fluid(host, level, pos, &push, &mut tank, rate);
                tanks::write_fluids(&mut nbt, &[tank]);
            }
            Kind::FluidTank { capacity, rate, creative } => {
                let mut tank = tanks::read_fluids(&nbt, &[capacity]).remove(0);
                let held = tank.clone();
                transfer::emit_fluid(host, level, pos, &[Direction::Down], &mut tank, rate);
                if creative {
                    tank = held;
                }
                crate::comparator::report(host, level, pos, crate::comparator::from_contents(u128::from(tank.amount), u128::from(tank.capacity)));
                tanks::write_fluids(&mut nbt, &[tank]);
            }
        }
        if nbt == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            event.entity.nbt = nbt;
        }
    }
}

/// The arms that pass the contents on (normal and push) and those that pull.
fn arms(nbt: &Compound) -> (Vec<Direction>, Vec<Direction>) {
    use crate::transporters::{connections, side_index, Connection};
    let types = connections(nbt);
    let of = |want: &[Connection]| Direction::ALL.into_iter().filter(|d| want.contains(&types[side_index(*d)])).collect();
    (of(&[Connection::Normal, Connection::Push]), of(&[Connection::Pull]))
}

/// A tube's pull: up to `rate` (and the room left) from each pull arm's block, of the chemical
/// it holds or any when empty.
fn pull_chemical(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut ChemicalTank, rate: u64) {
    for &side in sides {
        let room = (tank.capacity - tank.amount).min(rate);
        if room == 0 {
            return;
        }
        let at = transfer::offset(pos, side);
        if is(level, &*host, at, &TUBE_BLOCKS) {
            continue;
        }
        let Some(cap) = level.capability(host, &CHEMICAL, at, Some(side.opposite())) else { continue };
        let want = tank.chemical.clone().filter(|_| tank.amount > 0);
        let took: Result<Option<crate::chemical::ChemicalStack>, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, want.as_deref(), room)));
        if let Ok(Some(stack)) = took {
            tank.insert(&stack.id, stack.amount, false);
        }
    }
}

/// A pipe's pull, as a tube's.
fn pull_fluid(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut FluidTank, rate: u32) {
    for &side in sides {
        let room = (tank.capacity - tank.amount).min(rate);
        if room == 0 {
            return;
        }
        let at = transfer::offset(pos, side);
        if is(level, &*host, at, &PIPE_BLOCKS) {
            continue;
        }
        let Some(cap) = level.capability(host, &FLUIDS, at, Some(side.opposite())) else { continue };
        // The first fluid it holds that it gives and this pipe can take (`getTypeToExtract`).
        let held = tank.fluid.clone().filter(|_| tank.amount > 0);
        for i in 0..cap.size(host) {
            if cap.amount(host, i) == 0 {
                continue;
            }
            let Some(resource) = cap.resource(host, i) else { continue };
            let Some(key) = resource.fluid().key() else { continue };
            let id = key.id(&*host);
            if held.as_deref().is_some_and(|h| h != id) {
                continue;
            }
            let took: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, i, &resource, room)));
            let took = took.unwrap_or(0).min(room);
            if took > 0 {
                tank.insert(&id, took, false);
                break;
            }
        }
    }
}

/// The block's arm core half-size for the configurator, if it is a tube (small, 5 to 11 of 16)
/// or a pipe (large, 4 to 12) (`BlockSmallTransmitter`, `BlockLargeTransmitter`).
pub(crate) fn arm_core(block: BlockKey) -> Option<f64> {
    if TUBE_BLOCKS.get().is_some_and(|l| l.contains(&block)) {
        Some(0.1875)
    } else if PIPE_BLOCKS.get().is_some_and(|l| l.contains(&block)) {
        Some(0.25)
    } else {
        None
    }
}

/// A tube's push: other tubes down the gradient, anything else what it takes.
fn push_chemical(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut ChemicalTank, rate: u64) {
    let Some(chemical) = tank.chemical.clone().filter(|_| tank.amount > 0) else { return };
    let mut targets = Vec::new();
    for &side in sides {
        let at = transfer::offset(pos, side);
        let Some(cap) = level.capability(host, &CHEMICAL, at, Some(side.opposite())) else { continue };
        let tube = is(level, &*host, at, &TUBE_BLOCKS);
        let (amount, room) = if tube {
            match cap.contents(host, 0) {
                Some(s) if s.id != chemical && s.amount > 0 => continue,
                Some(s) => (s.amount, u64::MAX),
                None => (0, u64::MAX),
            }
        } else {
            (0, u64::MAX)
        };
        targets.push((cap, tube, amount, room));
    }
    if targets.is_empty() {
        return;
    }
    let shares = plan(tank.amount.min(rate), tank.amount, &targets.iter().map(|t| (t.1, t.2, t.3)).collect::<Vec<_>>());
    let mut moved = 0;
    for ((cap, ..), share) in targets.iter().zip(shares) {
        if share == 0 {
            continue;
        }
        let went: Result<u64, ()> = host.transaction(|h, tx| Ok(cap.insert(h, tx, &chemical, share)));
        moved += went.unwrap_or(0).min(share);
    }
    tank.extract(moved, false);
}

/// A pipe's push, as a tube's.
fn push_fluid(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut FluidTank, rate: u32) {
    let Some(fluid) = tank.fluid.clone().filter(|_| tank.amount > 0) else { return };
    let Some(key) = host.fluid_key(&fluid) else { return };
    let resource = FluidResource::of(&FluidStack::new(key, 1));
    let mut targets = Vec::new();
    for &side in sides {
        let at = transfer::offset(pos, side);
        let Some(cap) = level.capability(host, &FLUIDS, at, Some(side.opposite())) else { continue };
        let pipe = is(level, &*host, at, &PIPE_BLOCKS);
        let amount = if pipe {
            let held = cap.resource(host, 0);
            if held.as_ref().is_some_and(|r| r != &resource) && cap.amount(host, 0) > 0 {
                continue;
            }
            u64::from(cap.amount(host, 0))
        } else {
            0
        };
        targets.push((cap, pipe, amount));
    }
    if targets.is_empty() {
        return;
    }
    let shares = plan(u64::from(tank.amount.min(rate)), u64::from(tank.amount), &targets.iter().map(|t| (t.1, t.2, u64::MAX)).collect::<Vec<_>>());
    let mut moved = 0u32;
    for ((cap, ..), share) in targets.iter().zip(shares) {
        let share = share.min(u64::from(u32::MAX)) as u32;
        if share == 0 {
            continue;
        }
        let went: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert_any(h, tx, &resource, share)));
        moved += went.unwrap_or(0).min(share);
    }
    tank.extract(moved);
}

fn any_chemical(_: usize, _: &str) -> bool {
    true
}

pub fn register(r: &mut dyn Registrar) {
    let mut tubes = Vec::new();
    let mut pipes = Vec::new();
    let mut holders: Vec<(String, Kind)> = Vec::new();
    for ((tier, capacity), pull) in TUBES.into_iter().zip(TUBE_PULL) {
        let id = format!("mekanism:{tier}_pressurized_tube");
        tubes.push(r.block_key(&id));
        holders.push((id, Kind::Tube { capacity, pull }));
    }
    for (tier, capacity, rate) in PIPES {
        let id = format!("mekanism:{tier}_mechanical_pipe");
        pipes.push(r.block_key(&id));
        holders.push((id, Kind::Pipe { capacity, rate }));
    }
    for (tier, capacity, rate) in CHEMICAL_TANKS {
        holders.push((format!("mekanism:{tier}_chemical_tank"), Kind::ChemicalTank { capacity, rate, creative: tier == "creative" }));
    }
    for (tier, capacity, rate) in FLUID_TANKS {
        holders.push((format!("mekanism:{tier}_fluid_tank"), Kind::FluidTank { capacity, rate, creative: tier == "creative" }));
    }
    let _ = TUBE_BLOCKS.set(tubes);
    let _ = PIPE_BLOCKS.set(pipes);
    for (id, kind) in holders {
        let block = r.block_key(&id);
        let name = id.split(':').nth(1).unwrap_or(&id).to_owned();
        let be = r.block_entity_type(&name).blocks(&[id.as_str()]).build();
        match kind {
            Kind::Tube { capacity, .. } => {
                transfer::provide(r, &be, ChemicalPorts { capacities: vec![capacity], inputs: vec![0], outputs: vec![0], accepts: Box::new(any_chemical) });
            }
            Kind::ChemicalTank { capacity, .. } => {
                let sides = crate::sides::chem_config(&id).expect("chemical tank side configuration");
                transfer::provide_sided(r, block, &be, ChemicalPorts { capacities: vec![capacity], inputs: vec![0], outputs: vec![0], accepts: Box::new(any_chemical) }, sides);
            }
            Kind::Pipe { capacity, .. } | Kind::FluidTank { capacity, .. } => {
                let mut fluids = ModFluidTanks::default();
                fluids.tanks = vec![capacity.min(i32::MAX as u32) as i32];
                fluids.faces = std::array::from_fn(|_| vec![0]);
                fluids.inputs = vec![0];
                fluids.outputs = vec![0];
                r.block_fluids(&block, fluids);
            }
        }
        r.block_entity_part(&be, Holder(kind)).expect("mekanism logistics type");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tubes_settle_and_feed_machines() {
        // A tube with 1000 next to an empty tube gives half the difference.
        assert_eq!(plan(1_000, 1_000, &[(true, 0, u64::MAX)]), vec![500]);
        // Never uphill.
        assert_eq!(plan(1_000, 100, &[(true, 600, u64::MAX)]), vec![0]);
        // A machine and a tube share the budget.
        assert_eq!(plan(100, 1_000, &[(false, 0, u64::MAX), (true, 0, u64::MAX)]).iter().sum::<u64>(), 100);
    }

    #[test]
    fn tiers_name_mekanism_blocks() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon/block");
        for (t, ..) in TUBES {
            assert!(root.join(format!("{t}_pressurized_tube.json")).exists());
        }
        for (t, ..) in PIPES {
            assert!(root.join(format!("{t}_mechanical_pipe.json")).exists());
        }
        for (t, ..) in CHEMICAL_TANKS {
            assert!(root.join(format!("{t}_chemical_tank.json")).exists());
        }
        for (t, ..) in FLUID_TANKS {
            assert!(root.join(format!("{t}_fluid_tank.json")).exists());
        }
    }
}
