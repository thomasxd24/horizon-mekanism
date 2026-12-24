//! What Mekanism's creative tab lists beyond one stack per item (`MekanismCreativeTabs`,
//! `CreativeTabDeferredRegister.addToDisplay`, `ICustomCreativeTabContents`):
//! - every upgrade type as its own `mekanism:upgrade` stack (`ItemUpgrade.addItems`, which adds no
//!   plain upgrade) and every module type as its own `mekanism:module` stack, each with its
//!   `mekanism:upgrade_type` / `mekanism:module_type`, so each shows its own icon and type line;
//! - a creative fluid tank filled with each source fluid and a creative chemical tank filled with
//!   each chemical (`addFilledTanks`, `prefilledFluidTanks` and `prefilledChemicalTanks` on by
//!   default).
//!
//! A tab declared in data (`data/mekanism/horizon/creative_tab/mekanism.json`) lists item ids
//! only, so these stacks come from `build_creative_mode_tab_contents`, after the tab's own items,
//! and join the search tab. `tools/convert.py` leaves the plain upgrade and module out of the
//! declaration, as Mekanism lists neither.

use crate::config::general as config;
use mod_api::{Compound, ItemKey, ItemStack, Registrar, Tag};
use std::sync::OnceLock;

/// The tab the stacks join: the `mekanism` module's own.
pub const TAB: &str = "mekanism:mekanism";

/// Mekanism's upgrade types (`MekanismUpgrades`), in its registration order.
pub const UPGRADES: [&str; 8] = ["speed", "energy", "filter", "muffling", "chemical", "anchor", "stone_generator", "xp_containment"];

struct Keys {
    upgrade: ItemKey,
    fluid_tank: ItemKey,
    chemical_tank: ItemKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

pub fn register(r: &mut dyn Registrar) {
    let _ = KEYS.set(Keys {
        upgrade: r.item_key("mekanism:upgrade"),
        fluid_tank: r.item_key("mekanism:creative_fluid_tank"),
        chemical_tank: r.item_key("mekanism:creative_chemical_tank"),
    });
}

/// `count` upgrades of type `kind` (`speed` or `mekanism:speed`), as `IUpgradeHelper.asStack`
/// makes them.
pub fn upgrade_stack(kind: &str, count: u32) -> Option<ItemStack> {
    let kind = kind.strip_prefix("mekanism:").unwrap_or(kind);
    if !UPGRADES.contains(&kind) {
        return None;
    }
    let mut stack = ItemStack::new(KEYS.get()?.upgrade, count)?;
    let mut patch = Compound::new();
    patch.insert("mekanism:upgrade_type".into(), Tag::String(format!("mekanism:{kind}").as_str().into()));
    stack.apply_components(&patch).ok()?;
    Some(stack)
}

/// `key`'s stack with `saved` as its kept block data (`mekanism:saved_data`).
fn with_saved(key: ItemKey, saved: Compound) -> Option<ItemStack> {
    let mut stack = ItemStack::new(key, 1)?;
    let mut patch = Compound::new();
    patch.insert(crate::keep::COMPONENT.into(), Tag::Compound(saved));
    stack.apply_components(&patch).ok()?;
    Some(stack)
}

/// The fluids a creative fluid tank comes filled with: vanilla's sources (milk when the game has
/// it as a fluid) and Mekanism's, in registry order.
pub fn tank_fluids(has_fluid: impl Fn(&str) -> bool) -> Vec<&'static str> {
    crate::chemical::FLUIDS.iter().copied().filter(|f| has_fluid(f)).collect()
}

/// Every chemical but the empty one (none is hidden from recipe viewers).
pub fn tank_chemicals() -> Vec<String> {
    crate::chemical::ids().into_iter().filter(|c| c != crate::tanks::EMPTY_CHEMICAL).collect()
}

/// The stacks the tab lists after its declared items, in Mekanism's order: upgrades, modules,
/// then the prefilled tanks.
pub fn stacks(has_fluid: impl Fn(&str) -> bool) -> Vec<ItemStack> {
    let mut out: Vec<ItemStack> = UPGRADES.iter().filter_map(|k| upgrade_stack(k, 1)).collect();
    out.extend(crate::modules::MODULES.iter().filter_map(|d| crate::modules::module_stack(d.id, 1)));
    let Some(keys) = KEYS.get() else { return out };
    if let Some((capacity, _)) = crate::fluid_tank_item::tank_info(keys.fluid_tank).filter(|_| config::PREFILLED_FLUID_TANKS.get()) {
        for fluid in tank_fluids(has_fluid) {
            out.extend(with_saved(keys.fluid_tank, crate::fluid_tank_item::with_fluid(Compound::new(), fluid, capacity, capacity)));
        }
    }
    let capacity = ItemStack::new(keys.chemical_tank, 1).and_then(|s| crate::chem_items::holds(&s)).map_or(0, |h| h.capacity);
    if capacity > 0 && config::PREFILLED_CHEMICAL_TANKS.get() {
        for chemical in tank_chemicals() {
            out.extend(with_saved(keys.chemical_tank, crate::chem_items::with_saved_tank(Compound::new(), &chemical, capacity)));
        }
    }
    out
}

/// `build_creative_mode_tab_contents`.
pub fn build(host: &dyn mod_api::ClientHost, event: &mut mod_api::BuildCreativeModeTabContentsEvent<'_>) {
    if event.tab != TAB {
        return;
    }
    event.items.extend(stacks(|f| host.fluid_key(f).is_some()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_are_mekanisms_and_have_recipes() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for kind in UPGRADES {
            let recipe = std::fs::read_to_string(root.join(format!("data/mekanism/recipe/upgrade/{kind}.json"))).unwrap();
            assert!(recipe.contains(&format!("\"mekanism:upgrade_type\": \"mekanism:{kind}\"")), "{kind}");
        }
        let lang = std::fs::read_to_string(root.join("assets/mekanism/lang/en_us.json")).unwrap();
        for kind in UPGRADES {
            assert!(lang.contains(&format!("\"upgrade.mekanism.{kind}\"")), "{kind} has no name");
        }
    }

    #[test]
    fn the_tab_declares_no_plain_upgrade_or_module() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let tab = std::fs::read_to_string(root.join("data/mekanism/horizon/creative_tab/mekanism.json")).unwrap();
        assert!(!tab.contains("\"mekanism:upgrade\""));
        assert!(!tab.contains("\"mekanism:module\""));
        assert!(tab.contains("\"mekanism:module_base\""));
    }

    #[test]
    fn tanks_come_filled_with_every_fluid_and_chemical() {
        let fluids = tank_fluids(|f| f != "minecraft:milk");
        assert!(fluids.contains(&"minecraft:water") && fluids.contains(&"mekanism:brine") && !fluids.contains(&"minecraft:milk"));
        let chemicals = tank_chemicals();
        assert!(chemicals.iter().any(|c| c == "mekanism:hydrogen") && chemicals.iter().any(|c| c == "mekanism:clean_iron"));
        assert!(!chemicals.iter().any(|c| c == crate::tanks::EMPTY_CHEMICAL));
    }
}
