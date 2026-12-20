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

/// `mekanism:damage`'s test (`MekanismDamageTrigger`): the damage type matches, and the
/// criterion either doesn't ask for a kill or the player died.
struct Damage {
    damage: &'static str,
    killed: bool,
}

impl CriterionTest for Damage {
    fn test(&self, criterion: &dyn CriterionContext) -> Result<bool, CriterionTestError> {
        Ok(damage_matches(&criterion.conditions_json(), self.damage, self.killed))
    }
}

/// `mekanism:sps_experiment`'s test (`SPSExperimentTrigger`): the criterion's `type` names the
/// entity's type or a tag holding it.
struct EntityType {
    kind: String,
    in_tag: Vec<String>,
}

impl CriterionTest for EntityType {
    fn test(&self, criterion: &dyn CriterionContext) -> Result<bool, CriterionTestError> {
        Ok(type_matches(&criterion.conditions_json(), &self.kind, &self.in_tag))
    }
}

/// Whether conditions `{"type": "<id>" | "#<tag>"}` pass for an entity of `kind` in the tags
/// `in_tag`; no type passes everything.
pub fn type_matches(conditions: &str, kind: &str, in_tag: &[String]) -> bool {
    let Ok(c) = mod_api::serde_json::from_str::<mod_api::serde_json::Value>(conditions) else { return false };
    match c["type"].as_str() {
        None => true,
        Some(t) => match t.strip_prefix('#') {
            Some(tag) => in_tag.iter().any(|x| x == tag),
            None => t == kind,
        },
    }
}

/// Fires `trigger` with an entity-type test for an entity of `kind` (the tags its criteria
/// name are looked up here, where the host is at hand).
pub fn fire_entity(host: &mut dyn ServerHost, player: u128, trigger: &str, kind: &str) {
    let in_tag: Vec<String> = ["c:creepers"].into_iter().filter(|t| host.entity_type_in_tag(kind, t)).map(str::to_owned).collect();
    let Some(player) = host.player(player) else { return };
    let Ok(id) = Identifier::parse(trigger) else { return };
    let _ = player.trigger_criterion(host, &id, Arc::new(EntityType { kind: kind.to_owned(), in_tag }));
}

/// Whether a `mekanism:damage` criterion's `conditions` pass for `damage`, the player dead or not.
pub fn damage_matches(conditions: &str, damage: &str, killed: bool) -> bool {
    let Ok(c) = mod_api::serde_json::from_str::<mod_api::serde_json::Value>(conditions) else { return false };
    let wants_kill = c["killed"].as_bool().unwrap_or(false);
    (!wants_kill || killed) && c["damage"].as_str() == Some(damage)
}

/// Fires `mekanism:damage` for a player hurt by Mekanism's `damage` type; `killed` when it died.
pub fn fire_damage(host: &mut dyn ServerHost, player: u128, damage: &'static str, killed: bool) {
    let Some(player) = host.player(player) else { return };
    let Ok(id) = Identifier::parse("mekanism:damage") else { return };
    let _ = player.trigger_criterion(host, &id, Arc::new(Damage { damage, killed }));
}

/// The triggers Mekanism's advancements use, and whether the port fires them yet.
#[cfg_attr(not(test), allow(dead_code))]
pub const TRIGGERS: [(&str, bool); 12] = [
    ("mekanism:logged_in", true),
    ("mekanism:use_tier_installer", true),
    ("mekanism:alloy_upgrade", true),
    ("mekanism:use_gauge_dropper", true),
    ("mekanism:configuration_card", true),
    ("mekanism:damage", true),
    ("mekanism:unbox_cardboard_box", true),
    ("mekanism:change_robit_skin", false),
    ("mekanism:view_vibrations", true),
    ("mekanism:sps_experiment", true),
    ("mekanism:block_laser", true),
    ("mekanism:teleport", false),
];

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::serde_json::Value;

    #[test]
    fn damage_criteria_need_their_type_and_a_death_when_they_ask_for_one() {
        let death = r#"{"damage":"mekanism:laser","killed":true}"#;
        let hurt = r#"{"damage":"mekanism:radiation","killed":false}"#;
        assert!(!damage_matches(death, "mekanism:laser", false));
        assert!(damage_matches(death, "mekanism:laser", true));
        assert!(!damage_matches(death, "mekanism:radiation", true));
        assert!(damage_matches(hurt, "mekanism:radiation", false));
        assert!(!damage_matches(hurt, "mekanism:laser", false));
        let creepers = vec!["c:creepers".to_owned()];
        assert!(type_matches(r##"{"type":"#c:creepers"}"##, "minecraft:creeper", &creepers));
        assert!(!type_matches(r##"{"type":"#c:creepers"}"##, "minecraft:pig", &[]));
        assert!(type_matches(r#"{"type":"minecraft:pig"}"#, "minecraft:pig", &[]));
        assert!(!type_matches(r#"{"type":"minecraft:pig"}"#, "minecraft:villager", &[]));
    }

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
