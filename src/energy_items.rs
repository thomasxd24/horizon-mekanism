//! Items that hold Mekanism energy: the energy tablet and the energy cubes as items.
//!
//! The joules sit in the item's `mekanism:energy` component, the id Mekanism's loot tables copy
//! from its block entities (`data/mekanism/loot_table/blocks/*_energy_cube.json`). Its value
//! here is one long; Mekanism's own encoding isn't in its data, so a stack carried over from a
//! Java world reads as empty (PORT.md, `assumed`).

use crate::config::{self, gear};
use mod_api::{Host, ItemKey, ItemStack, Registrar, Tag};
use std::sync::OnceLock;

static KEYS: OnceLock<Vec<(ItemKey, Holds)>> = OnceLock::new();

/// Resolves the energy items' keys once, at registration.
pub fn register(r: &mut dyn Registrar) {
    let keys: Vec<(ItemKey, Holds)> = ENERGY_ITEMS.iter().map(|(id, holds)| (r.item_key(id), *holds)).collect();
    for (key, _) in &keys {
        r.item_part(*key, Bar);
    }
    let _ = KEYS.set(keys);
}

pub const COMPONENT: &str = "mekanism:energy";

/// What an energy item holds when full, and how fast it charges.
#[derive(Clone, Copy)]
pub enum Holds {
    /// `GearConfig`'s `maxEnergy` and `chargeRate` (percent of the maximum a tick).
    Gear(&'static config::Int, &'static config::Float),
    /// `EnergyCubeTier`: its capacity and output.
    Cube(usize),
}

impl Holds {
    pub fn capacity(self) -> i64 {
        match self {
            Self::Gear(max, _) => max.get(),
            Self::Cube(tier) => config::tiers::ENERGY_CUBE_CAPACITY[tier].get(),
        }
    }
    fn rate(self) -> i64 {
        match self {
            Self::Gear(max, percent) => rate_of(max.get(), percent.get()),
            Self::Cube(tier) => config::tiers::ENERGY_CUBE_OUTPUT[tier].get(),
        }
    }
}

/// `EnergyUtils.calculateRate`: `percent` of the capacity a tick, at least 1.
pub fn rate_of(capacity: i64, percent: f64) -> i64 {
    ((capacity as f64 * percent / 100.0) as i64).clamp(1, i64::from(i32::MAX))
}

/// Item id and what it holds.
pub const ENERGY_ITEMS: [(&str, Holds); 11] = [
    ("mekanism:electric_bow", Holds::Gear(&gear::ELECTRIC_BOW_MAX_ENERGY, &gear::ELECTRIC_BOW_CHARGE_RATE)),
    ("mekanism:portable_teleporter", Holds::Gear(&gear::PORTABLE_TELEPORTER_MAX_ENERGY, &gear::PORTABLE_TELEPORTER_CHARGE_RATE)),
    ("mekanism:atomic_disassembler", Holds::Gear(&gear::DISASSEMBLER_MAX_ENERGY, &gear::DISASSEMBLER_CHARGE_RATE)),
    ("mekanism:energy_tablet", Holds::Gear(&gear::TABLET_MAX_ENERGY, &gear::TABLET_CHARGE_RATE)),
    ("mekanism:free_runners", Holds::Gear(&gear::FREE_RUNNER_MAX_ENERGY, &gear::FREE_RUNNER_CHARGE_RATE)),
    ("mekanism:free_runners_armored", Holds::Gear(&gear::FREE_RUNNER_MAX_ENERGY, &gear::FREE_RUNNER_CHARGE_RATE)),
    ("mekanism:basic_energy_cube", Holds::Cube(0)),
    ("mekanism:advanced_energy_cube", Holds::Cube(1)),
    ("mekanism:elite_energy_cube", Holds::Cube(2)),
    ("mekanism:ultimate_energy_cube", Holds::Cube(3)),
    ("mekanism:creative_energy_cube", Holds::Cube(4)),
];

struct Energy;
impl mod_api::Component for Energy {
    type Value = i64;
    fn id(&self) -> &str {
        COMPONENT
    }
    fn decode(&self, value: &Tag) -> Option<i64> {
        match value {
            Tag::Long(v) => Some(*v),
            Tag::Int(v) => Some(i64::from(*v)),
            _ => None,
        }
    }
    fn encode(&self, value: i64) -> Tag {
        Tag::Long(value)
    }
}

/// The joules a stack holds, if it carries Mekanism energy.
pub fn stored(stack: &ItemStack) -> Option<i64> {
    stack.get(&Energy).map(|v| v.max(0))
}

/// How much an item of this kind holds when full, if it holds Mekanism energy at all.
pub fn capacity(_: &dyn Host, stack: &ItemStack) -> Option<i64> {
    capacity_of(stack)
}

/// [`capacity`] without a host (crafting assembles without one).
pub fn capacity_of(stack: &ItemStack) -> Option<i64> {
    if let Some(cap) = crate::modules::capacity_of(stack) {
        return Some(cap);
    }
    holds(stack).map(Holds::capacity)
}

fn holds(stack: &ItemStack) -> Option<Holds> {
    KEYS.get()?.iter().find(|(key, _)| *key == stack.item()).map(|(_, h)| *h)
}

/// The most joules an item takes a tick.
fn charge_rate(stack: &ItemStack, capacity: i64) -> i64 {
    match crate::modules::kind_of(stack) {
        Some(kind) => rate_of(capacity, kind.charge_rate()),
        None => holds(stack).map_or(i64::MAX, Holds::rate),
    }
}

/// Takes up to `max` joules out of a stack holding `stored`: what came, and the stack after.
/// A creative cube gives without emptying.
pub fn discharge(stack: &ItemStack, stored: i64, max: i64) -> (i64, ItemStack) {
    let taken = stored.min(max).max(0);
    if stored == i64::MAX {
        return (taken, stack.clone());
    }
    let mut out = stack.clone();
    let _ = out.set(&Energy, stored - taken);
    (taken, out)
}

/// The stack holding `energy` joules.
pub fn with_stored(stack: &ItemStack, energy: i64) -> ItemStack {
    let mut out = stack.clone();
    let _ = out.set(&Energy, energy.max(0));
    out
}

/// `ItemEnergized`'s bar: the share charged, in Mekanism's energy colour (`energyColor`).
pub fn bar(stored: i64, capacity: i64) -> (i32, u32) {
    let share = if capacity <= 0 { 0.0 } else { stored.clamp(0, capacity) as f64 / capacity as f64 };
    ((13.0 * share).round() as i32, 0x3C_FE_9A)
}

pub(crate) struct Bar;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Bar {
    fn item_bar(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ItemBarEvent<'_>) {
        let Some(cap) = capacity(host, event.stack) else { return };
        if cap == i64::MAX {
            return;
        }
        let (width, color) = bar(stored(event.stack).unwrap_or(0), cap);
        // `ClientConfig.energyColor`.
        *event.bar = Some((width, crate::settings::client_color(host, &gear_color_key(), color)));
    }
}

fn gear_color_key() -> String {
    config::client::ENERGY_COLOR.0.key()
}

/// Puts up to `max` joules into a stack: what went, and the stack after.
pub fn charge(host: &dyn Host, stack: &ItemStack, max: i64) -> (i64, ItemStack) {
    let Some(cap) = capacity(host, stack) else { return (0, stack.clone()) };
    let now = stored(stack).unwrap_or(0);
    let went = plan_charge(now, cap, max.min(charge_rate(stack, cap)));
    let mut out = stack.clone();
    if went > 0 {
        let _ = out.set(&Energy, now + went);
    }
    (went, out)
}

/// What a charge of up to `max` puts into an item holding `now` of `capacity`.
pub fn plan_charge(now: i64, capacity: i64, max: i64) -> i64 {
    (capacity - now).clamp(0, max.max(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charging_stops_at_capacity() {
        assert_eq!(plan_charge(0, 1_000, 300), 300);
        assert_eq!(plan_charge(900, 1_000, 300), 100);
        assert_eq!(plan_charge(1_000, 1_000, 300), 0);
        assert_eq!(plan_charge(0, 1_000, -5), 0);
    }

    #[test]
    fn energy_items_name_mekanism_items() {
        let items = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon");
        for (id, holds) in ENERGY_ITEMS {
            let name = id.split(':').nth(1).unwrap();
            assert!(items.join(format!("item/{name}.json")).exists() || items.join(format!("block/{name}.json")).exists(), "{id}");
            assert!(holds.capacity() > 0);
        }
    }

    #[test]
    fn gear_charges_a_percent_a_tick() {
        assert_eq!(ENERGY_ITEMS.map(|(_, h)| h.capacity())[..6], [128, 1_000, 1_500, 1_250, 430, 430]);
        assert_eq!(ENERGY_ITEMS.map(|(_, h)| h.rate())[..6], [1, 10, 15, 12, 4, 4]);
        assert_eq!(rate_of(10, 1.0), 1, "never nothing");
        assert_eq!(rate_of(i64::MAX, 100.0), i64::from(i32::MAX));
    }
}
