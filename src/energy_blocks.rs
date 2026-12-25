//! What a block's item holds of the energy its block kept (`addAttachedContainerCapabilities`
//! with `EnergyContainerBuilder`): a machine's can be charged but not drained, a generator's the
//! other way round. Its capacity goes by the upgrades and settings it keeps. Items of the laser
//! amplifier, tractor beam, SPS port and induction cells answer nothing.

use crate::energy::{self, Upgrades};
use crate::energy_items::Outside;
use mod_api::{Compound, ItemKey, ItemStack, Registrar, Tag};
use std::sync::OnceLock;

/// How much a block's item holds, by what the item keeps (`mekanism:saved_data`).
type Capacity = Box<dyn Fn(&Compound, &Upgrades) -> i64 + Send + Sync>;

struct Block {
    item: ItemKey,
    generator: bool,
    capacity: Capacity,
}

static BLOCKS: OnceLock<Vec<Block>> = OnceLock::new();

/// Every such block: whether it is a generator, and its capacity (`LazyUsageStorage` and kin).
fn table() -> Vec<(String, bool, Capacity)> {
    let mut out: Vec<(String, bool, Capacity)> = Vec::new();
    let mut machine = |id: &str, capacity: Capacity| out.push((id.to_owned(), false, capacity));
    for def in &crate::machine::MACHINES {
        machine(&format!("mekanism:{}", def.id), Box::new(|_, u| def.max_energy(u)));
    }
    for def in crate::factories::all() {
        machine(&format!("mekanism:{}", def.id), Box::new(move |_, u| def.max_energy(u)));
    }
    for def in &crate::chem_machines::CHEM_MACHINES {
        machine(def.id, Box::new(|saved, u| crate::chem_machines::item_energy(def, saved, u)));
    }
    let mut usage = |id: &str, usage: fn() -> u32, ticks: u32| machine(id, Box::new(move |_, u| energy::max_energy(usage(), ticks, 1, u)));
    usage(crate::pump::ID, crate::pump::base_usage, crate::pump::BASE_TICKS);
    usage(crate::plenisher::ID, crate::plenisher::base_usage, crate::plenisher::BASE_TICKS);
    usage(crate::liquifier::ID, crate::liquifier::base_usage, crate::liquifier::BASE_TICKS);
    usage(crate::assemblicator::ID, crate::assemblicator::usage, crate::assemblicator::TICKS as u32);
    machine(crate::miner::ID, Box::new(crate::miner::item_energy));
    machine(crate::stabilizer::ID, Box::new(|_, u| crate::stabilizer::item_energy(u.energy)));
    machine("mekanism:resistive_heater", Box::new(|saved, _| crate::heat::buffer_of(crate::heat::usage(saved))));
    machine("mekanism:chargepad", Box::new(|_, _| crate::chargepad::storage()));
    machine("mekanism:laser", Box::new(|_, _| crate::laser::laser_storage()));
    machine(crate::seismic::VIBRATOR, Box::new(|_, _| crate::seismic::usage() * energy::STORAGE_MULTIPLIER));
    machine(crate::station::ID, Box::new(|_, _| crate::station::capacity()));
    machine(crate::teleporter::ID, Box::new(|_, _| crate::teleporter::capacity()));
    out.extend(crate::fuel_generators::item_energy().into_iter().chain(crate::power::GENERATOR_ENERGY).map(|(id, most)| (id.to_owned(), true, Box::new(move |_: &Compound, _: &Upgrades| most) as Capacity)));
    out
}

pub fn register(r: &mut dyn Registrar) {
    let blocks: Vec<Block> = table()
        .into_iter()
        .map(|(id, generator, capacity)| {
            crate::energy_items::provide(r, &id);
            Block { item: r.item_key(&id), generator, capacity }
        })
        .collect();
    let _ = BLOCKS.set(blocks);
}

/// How the item of such a block takes and gives energy; none for any other item.
pub fn outside(stack: &ItemStack) -> Option<Outside> {
    let block = BLOCKS.get()?.iter().find(|b| b.item == stack.item())?;
    let saved = match stack.components().and_then(|c| c.as_nbt().get(&crate::keep::COMPONENT.into())) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    let upgrades = crate::upgrade_install::Component::read(&saved).map(|c| c.upgrades()).unwrap_or_default();
    let capacity = (block.capacity)(&saved, &upgrades);
    // `gear.baseItemChargeRate`.
    let rate = crate::energy_items::rate_of(capacity, crate::config::gear::BASE_ITEM_CHARGE_RATE.get());
    Some(Outside { capacity, rate, takes: !block.generator, gives: block.generator })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_block_exists_and_holds_what_its_kept_upgrades_give() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let table = table();
        for (id, _, capacity) in &table {
            let (ns, name) = id.split_once(':').unwrap();
            assert!(root.join(format!("mekanism/horizon/block/{name}.json")).exists() || root.join(format!("{ns}/horizon/block/{name}.json")).exists(), "{id}");
            assert!(capacity(&Compound::new(), &Upgrades::default()) > 0 || id.ends_with("solar_neutron_activator"), "{id}");
        }
        let of = |id: &str| table.iter().find(|(t, ..)| t == id).unwrap();
        let (crusher, none) = (of("mekanism:crusher"), Compound::new());
        let fast = Upgrades { speed: 8, ..Default::default() };
        assert!((crusher.2)(&none, &fast) > (crusher.2)(&none, &Upgrades::default()));
        assert!(!crusher.1 && of("mekanismgenerators:wind_generator").1);
        // A stabilizer's item holds a tenth of its most, more with energy upgrades.
        assert_eq!((of("mekanism:dimensional_stabilizer").2)(&none, &Upgrades { energy: 8, ..Default::default() }), crate::stabilizer::usage() * 25 * 4);
        let mut silk = Compound::new();
        silk.insert("silk_touch".into(), Tag::Int(1));
        assert!((of("mekanism:digital_miner").2)(&silk, &Upgrades::default()) > (of("mekanism:digital_miner").2)(&none, &Upgrades::default()));
    }
}
