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

/// Mekanism: Tools' materials, in `MaterialType`'s order.
const MATERIALS: [&str; 6] = ["bronze", "lapis_lazuli", "osmium", "refined_glowstone", "refined_obsidian", "steel"];

/// What Mekanism: Tools adds to vanilla's tools and combat tabs
/// (`ToolsCreativeTabs.addToExistingTabs`); nothing for any other tab.
pub fn tools_in_vanilla_tab(tab: &str) -> Vec<String> {
    let each = |kinds: &[&str]| -> Vec<String> {
        MATERIALS.iter().flat_map(|m| kinds.iter().map(move |k| format!("mekanismtools:{m}_{k}"))).collect()
    };
    match tab {
        "minecraft:tools_and_utilities" => {
            let mut out = each(&["axe", "hoe", "paxel", "pickaxe", "shovel"]);
            out.extend(["wood", "stone", "copper", "iron", "gold", "diamond", "netherite"].map(|m| format!("mekanismtools:{m}_paxel")));
            out
        }
        "minecraft:combat" => [
            &["sword"][..],
            &["spear"],
            &["axe"],
            &["shield"],
            &["helmet", "chestplate", "leggings", "boots"],
            &["horse_armor"],
            &["nautilus_armor"],
        ]
        .into_iter()
        .flat_map(each)
        .collect(),
        _ => Vec::new(),
    }
}

/// Mekanism's upgrade types (`MekanismUpgrades`), in its registration order.
pub const UPGRADES: [&str; 8] = ["speed", "energy", "filter", "muffling", "chemical", "anchor", "stone_generator", "xp_containment"];

/// The items also listed full (`ContainerType.getFilledVariant`): of energy (`ItemEnergized`,
/// `ItemElectricBow`, `ItemFreeRunners`, `ItemMekaSuitArmor`, `ItemBlockEnergyCube`)...
pub const CHARGED: [&str; 15] = [
    "mekanism:energy_tablet",
    "mekanism:portable_teleporter",
    "mekanism:electric_bow",
    "mekanism:atomic_disassembler",
    "mekanism:meka_tool",
    "mekanism:free_runners",
    "mekanism:free_runners_armored",
    "mekanism:mekasuit_helmet",
    "mekanism:mekasuit_bodyarmor",
    "mekanism:mekasuit_pants",
    "mekanism:mekasuit_boots",
    "mekanism:basic_energy_cube",
    "mekanism:advanced_energy_cube",
    "mekanism:elite_energy_cube",
    "mekanism:ultimate_energy_cube",
];
/// ...and of their chemical (`IChemicalItem.addItems`).
pub const FILLED: [(&str, &str); 4] = [
    ("mekanism:jetpack", "mekanism:hydrogen"),
    ("mekanism:jetpack_armored", "mekanism:hydrogen"),
    ("mekanism:scuba_tank", "mekanism:oxygen"),
    ("mekanism:flamethrower", "mekanism:hydrogen"),
];

struct Keys {
    charged: Vec<ItemKey>,
    filled: Vec<(ItemKey, &'static str)>,
    upgrade: ItemKey,
    fluid_tank: ItemKey,
    chemical_tank: ItemKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

pub fn register(r: &mut dyn Registrar) {
    let _ = KEYS.set(Keys {
        charged: CHARGED.iter().map(|id| r.item_key(id)).collect(),
        filled: FILLED.iter().map(|(id, chemical)| (r.item_key(id), *chemical)).collect(),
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

/// The fluids a creative fluid tank comes filled with (`addFilledTanks`): every source of the
/// fluid registry's `entries` but the empty and `hidden` ones. Without a registry, the fluids
/// known here that the game has.
pub fn tank_fluids(entries: Option<Vec<String>>, hidden: impl Fn(&str) -> bool, has_fluid: impl Fn(&str) -> bool) -> Vec<String> {
    let Some(all) = entries.filter(|e| !e.is_empty()) else {
        return crate::chemical::FLUIDS.iter().filter(|f| has_fluid(f)).map(|f| (*f).to_owned()).collect();
    };
    // A flowing fluid is named after its source.
    let flows = |f: &str| ["flowing_", "_flowing"].iter().any(|word| f.contains(word) && all.contains(&f.replacen(word, "", 1)));
    all.iter().filter(|f| *f != "minecraft:empty" && !flows(f) && !hidden(f)).cloned().collect()
}

/// Every chemical but the empty one (none is hidden from recipe viewers).
pub fn tank_chemicals() -> Vec<String> {
    crate::chemical::ids().into_iter().filter(|c| c != crate::tanks::EMPTY_CHEMICAL).collect()
}

/// The stacks the tab lists after its declared items, in Mekanism's order: upgrades, modules,
/// then the prefilled tanks, a fluid tank for each of `fluids`.
pub fn stacks(fluids: &[String]) -> Vec<ItemStack> {
    let mut out: Vec<ItemStack> = UPGRADES.iter().filter_map(|k| upgrade_stack(k, 1)).collect();
    out.extend(crate::modules::MODULES.iter().filter_map(|d| crate::modules::module_stack(d.id, 1)));
    let Some(keys) = KEYS.get() else { return out };
    out.extend(keys.charged.iter().filter_map(|key| {
        let stack = ItemStack::new(*key, 1)?;
        let capacity = crate::energy_items::capacity_of(&stack)?;
        Some(crate::energy_items::with_stored(&stack, capacity))
    }));
    out.extend(keys.filled.iter().filter_map(|(key, chemical)| {
        let (went, stack) = crate::chem_items::fill(&ItemStack::new(*key, 1)?, chemical, u64::MAX);
        (went > 0).then_some(stack)
    }));
    if let Some((capacity, _)) = crate::fluid_tank_item::tank_info(keys.fluid_tank).filter(|_| config::PREFILLED_FLUID_TANKS.get()) {
        for fluid in fluids {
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
        let tools = tools_in_vanilla_tab(event.tab);
        event.items.extend(tools.iter().filter_map(|id| ItemStack::new(host.item_key(&mod_api::Identifier::parse(id).ok()?)?, 1)));
        return;
    }
    let entries = host.registry_entries("minecraft:fluid").map(|ids| ids.iter().map(ToString::to_string).collect());
    let hidden = |f: &str| host.registry_entry("minecraft:fluid", f).and_then(|e| host.registry_entry_in_tag(&e, "c:hidden_from_recipe_viewers")) == Some(true);
    event.items.extend(stacks(&tank_fluids(entries, hidden, |f| host.fluid_key(f).is_some())));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_join_vanillas_tabs() {
        let combat = tools_in_vanilla_tab("minecraft:combat");
        let utilities = tools_in_vanilla_tab("minecraft:tools_and_utilities");
        assert!(combat.contains(&"mekanismtools:steel_axe".to_owned()));
        assert!(utilities.contains(&"mekanismtools:netherite_paxel".to_owned()));
        assert!(tools_in_vanilla_tab("minecraft:redstone_blocks").is_empty());
        let own = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanismtools/horizon/creative_tab/mekanismtools.json")).unwrap();
        for id in combat.iter().chain(&utilities) {
            assert!(own.contains(&format!("\"{id}\"")), "{id} is no item");
        }
    }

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
        let fluids = tank_fluids(None, |_| false, |f| f != "minecraft:milk");
        let has = |f: &str| fluids.iter().any(|x| x == f);
        assert!(has("minecraft:water") && has("mekanism:brine") && !has("minecraft:milk"));
        let registry = ["minecraft:empty", "minecraft:flowing_water", "minecraft:water", "other:oil", "other:oil_flowing", "other:secret"].map(String::from).to_vec();
        assert_eq!(tank_fluids(Some(registry), |f| f == "other:secret", |_| true), ["minecraft:water", "other:oil"]);
        let chemicals = tank_chemicals();
        assert!(chemicals.iter().any(|c| c == "mekanism:hydrogen") && chemicals.iter().any(|c| c == "mekanism:clean_iron"));
        assert!(!chemicals.iter().any(|c| c == crate::tanks::EMPTY_CHEMICAL));
    }
}
