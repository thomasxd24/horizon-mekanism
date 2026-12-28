//! Standalone Horizon SDK contract. Add-ons may copy this file without linking Mekanism.

use mod_api::{CapabilityKey, ItemCapabilityKey, ServerHost, Transaction};

#[derive(Clone, Debug, Default, PartialEq, Eq, mod_api::Wire)]
pub struct ChemicalAmount {
    pub id: String,
    pub amount: u64,
}

/// A block's tanks as reached from a particular face, or the container at an item place.
/// Amounts are millibuckets. Writes use the caller's current transaction.
#[mod_api::extension]
pub trait MekanismChemicalV1: Send + Sync {
    fn tanks(&self, host: &mut dyn ServerHost) -> u32;
    fn contents(&self, host: &mut dyn ServerHost, tank: u32) -> Option<ChemicalAmount>;
    /// Face and tank permission, not a promise of stock, throughput, or space for a split item.
    fn can_extract(&self, host: &mut dyn ServerHost, tank: u32) -> bool;
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, id: &str, amount: u64) -> u64;
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, id: Option<&str>, amount: u64)
        -> Option<ChemicalAmount>;
    /// Sv/h per mB. Zero for a known stable chemical, `None` for unknown IDs or the empty marker.
    fn radioactivity(&self, host: &mut dyn ServerHost, id: &str) -> Option<f64>;
}

pub const CHEMICAL_V1: CapabilityKey<dyn MekanismChemicalV1> = CapabilityKey::extension("mekanism:chemical_v1");
pub const ITEM_CHEMICAL_V1: ItemCapabilityKey<dyn MekanismChemicalV1> = ItemCapabilityKey::extension("mekanism:item_chemical_v1");
