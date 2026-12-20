//! Comparator output (`IComparatorSupport`, `Attributes.COMPARATOR`): how full a block is, 0 to
//! 15, read by a comparator beside it.
//!
//! Horizon asks a block's comparator output from a `LevelHost`, which can't read a mod block
//! entity's data by position. So each block's server tick works out its level
//! (`getRedstoneLevel`) and reports it here; when it changes, the comparators beside it are
//! told to read again (`notifyComparatorChange`), and `analog_output` answers from what was
//! reported. A block not yet ticked since the world loaded reads 0 for that first tick.

use mod_api::{AnalogOutputEvent, HasAnalogOutputEvent, LevelHost, LevelRef, NeighbourUpdate, Registrar, ServerHost};
use std::collections::HashMap;
use std::sync::Mutex;

/// Reported levels by position, per dimension.
type Levels = HashMap<&'static str, HashMap<[i32; 3], u8>>;

static LEVELS: Mutex<Option<Levels>> = Mutex::new(None);

/// `Mth.lerpDiscrete(fraction, 0, 15)`: 0 when empty, else 1 to 15.
pub fn lerp_discrete(fraction: f64) -> u8 {
    let f = fraction.clamp(0.0, 1.0);
    if f <= 0.0 {
        return 0;
    }
    (f * 14.0).floor() as u8 + 1
}

/// `MekanismUtils.redstoneLevelFromContents` and `ResourceContainerType.getRedstoneSignalFromContainer`.
pub fn from_contents(amount: u128, capacity: u128) -> u8 {
    if capacity == 0 || amount == 0 {
        return 0;
    }
    lerp_discrete((amount.min(capacity) as f64) / capacity as f64)
}

/// `getRedstoneSignalFromContainers`: the mean fill of the containers with a capacity (empty
/// ones count as empty).
pub fn from_containers(containers: &[(u128, u128)]) -> u8 {
    let counted: Vec<f64> = containers.iter().filter(|(_, c)| *c > 0).map(|&(a, c)| (a.min(c) as f64) / c as f64).collect();
    if counted.is_empty() {
        return 0;
    }
    lerp_discrete(counted.iter().sum::<f64>() / counted.len() as f64)
}

/// An item inventory's level (`ContainerType.ITEM`): each slot against its stack's own limit,
/// an empty slot against 64.
pub fn from_items(host: &dyn mod_api::Host, items: &[Option<mod_api::ItemStack>]) -> u8 {
    let containers: Vec<(u128, u128)> = items
        .iter()
        .map(|s| match s {
            Some(stack) => {
                let limit = host.max_stack_size(stack.item()).unwrap_or(64);
                (u128::from(stack.count()), u128::from(limit.max(1)))
            }
            None => (0, 64),
        })
        .collect();
    from_containers(&containers)
}

/// Reports the block at `pos`'s comparator level after its tick, telling the comparators beside
/// it when it changed.
pub fn report(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], signal: u8) {
    let dimension = host.dimension();
    let changed = {
        let mut guard = LEVELS.lock().unwrap();
        let map = guard.get_or_insert_with(HashMap::new);
        map.entry(dimension).or_default().insert(pos, signal) != Some(signal)
    };
    if changed && let Some(state) = level.block_state(&*host, pos) {
        let _ = level.update_neighbors(host, pos, state, NeighbourUpdate::OutputSignal);
    }
}

/// The level last reported for `pos`.
pub fn level_at(dimension: &str, pos: [i32; 3]) -> u8 {
    LEVELS.lock().unwrap().as_ref().and_then(|m| m.get(dimension)?.get(&pos).copied()).unwrap_or(0)
}

struct Comparator;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Comparator {
    fn has_analog_output(&self, _: &dyn LevelHost, event: &mut HasAnalogOutputEvent) {
        event.output = true;
    }

    fn analog_output(&self, _: &dyn LevelHost, event: &mut AnalogOutputEvent) {
        let p = event.pos;
        event.output = i32::from(level_at(&event.dimension.key().to_string(), [p.x, p.y, p.z]));
    }
}

/// The blocks whose ticks report a comparator level: the nine machines, the factories, energy
/// cubes, chemical and fluid tanks, bins and the waste barrel (Mekanism's `COMPARATOR`
/// attribute on each).
pub fn ids() -> Vec<String> {
    let mut out: Vec<String> = crate::machine::MACHINES.iter().map(|m| format!("mekanism:{}", m.id)).collect();
    out.extend(crate::factories::all().into_iter().map(|f| format!("mekanism:{}", f.id)));
    for tier in ["basic", "advanced", "elite", "ultimate", "creative"] {
        for kind in ["energy_cube", "chemical_tank", "fluid_tank", "bin"] {
            out.push(format!("mekanism:{tier}_{kind}"));
        }
    }
    out.push("mekanism:radioactive_waste_barrel".into());
    out.push("mekanism:dimensional_stabilizer".into());
    out
}

/// Gives [`ids`] comparator output from what their ticks report.
pub fn register(r: &mut dyn Registrar) {
    for id in ids() {
        let key = r.block_key(&id);
        r.block_part(key, Comparator);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_follow_minecrafts_lerp_discrete() {
        assert_eq!(from_contents(0, 1_000), 0);
        assert_eq!(from_contents(1, 1_000), 1);
        assert_eq!(from_contents(500, 1_000), 8);
        assert_eq!(from_contents(999, 1_000), 14);
        assert_eq!(from_contents(1_000, 1_000), 15);
        assert_eq!(from_contents(5, 0), 0);
        // Slots are averaged, empty ones counting as empty.
        assert_eq!(from_containers(&[(64, 64), (0, 64)]), 8);
        assert_eq!(from_containers(&[(0, 0)]), 0);
    }

    #[test]
    fn comparator_blocks_exist() {
        let blocks = include_str!("generated/blocks.json");
        let ids = ids();
        assert_eq!(ids.len(), 9 + 36 + 20 + 2);
        for id in ids {
            assert!(blocks.contains(&format!("\"{id}\"")), "{id}");
        }
    }
}
