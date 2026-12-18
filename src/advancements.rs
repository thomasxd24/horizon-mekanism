//! Mekanism's own advancement triggers (`mekanism:logged_in`, `mekanism:use_tier_installer`...).
//!
//! Horizon fires a mod's trigger with `PlayerRef::trigger_criterion`; the advancement files in
//! `data/mekanism/advancement/` name the triggers and their conditions. Each feature fires its
//! trigger where it happens; the ones whose feature isn't ported yet never fire (PORT.md B6).

use mod_api::{CriterionContext, CriterionTest, CriterionTestError, Identifier, ServerHost};
use std::sync::Arc;

/// Passes every criterion: for triggers whose conditions the port doesn't read (none, or
/// `"action": "any"`).
struct Any;

impl CriterionTest for Any {
    fn test(&self, _: &dyn CriterionContext) -> Result<bool, CriterionTestError> {
        Ok(true)
    }
}

/// Fires `trigger` for `player`, every listening criterion passing.
pub fn fire(host: &mut dyn ServerHost, player: u128, trigger: &str) {
    let Some(player) = host.player(player) else { return };
    let Ok(id) = Identifier::parse(trigger) else { return };
    let _ = player.trigger_criterion(host, &id, Arc::new(Any));
}

/// The triggers Mekanism's advancements use, and whether the port fires them yet.
#[cfg_attr(not(test), allow(dead_code))]
pub const TRIGGERS: [(&str, bool); 12] = [
    ("mekanism:logged_in", true),
    ("mekanism:use_tier_installer", true),
    ("mekanism:alloy_upgrade", false),
    ("mekanism:use_gauge_dropper", false),
    ("mekanism:configuration_card", false),
    ("mekanism:damage", false),
    ("mekanism:unbox_cardboard_box", false),
    ("mekanism:change_robit_skin", false),
    ("mekanism:view_vibrations", false),
    ("mekanism:sps_experiment", false),
    ("mekanism:block_laser", false),
    ("mekanism:teleport", false),
];

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::serde_json::Value;

    #[test]
    fn every_trigger_the_advancements_name_is_known() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/advancement");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let json: Value = mod_api::serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            for criterion in json["criteria"].as_object().unwrap().values() {
                let trigger = criterion["trigger"].as_str().unwrap();
                assert!(
                    trigger.starts_with("minecraft:") || TRIGGERS.iter().any(|t| t.0 == trigger),
                    "{}: {trigger}",
                    path.display()
                );
            }
        }
    }
}
