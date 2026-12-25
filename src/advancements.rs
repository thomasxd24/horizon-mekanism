//! Mekanism's own advancement triggers (`mekanism:logged_in`, `mekanism:use_tier_installer`...).
//!
//! Horizon (c666da0) refuses the world's data when an advancement file names a trigger type
//! vanilla doesn't have, so `PlayerRef::trigger_criterion` can't be used: the converter turns
//! each criterion of a Mekanism trigger into `minecraft:impossible` and lists it, with its
//! trigger and conditions, in `generated::MOD_CRITERIA`. Each feature fires its trigger where it
//! happens and the criteria whose conditions pass are granted (`award_advancement`), as the
//! game grants a trigger's; the ones whose feature isn't ported yet never fire (PORT.md B6).

use crate::generated::MOD_CRITERIA;
use mod_api::{Identifier, PlayerRef, ServerHost};

/// Grants `player` every criterion of `trigger` whose conditions JSON `pass`es.
pub fn award(host: &mut dyn ServerHost, player: PlayerRef, trigger: &str, pass: impl Fn(&str) -> bool) {
    for (advancement, criterion, t, conditions) in MOD_CRITERIA {
        if t != trigger || !pass(conditions) {
            continue;
        }
        if let Ok(id) = Identifier::parse(advancement) {
            let _ = player.award_advancement(host, &id, Some(criterion));
        }
    }
}

/// Fires `trigger` for `player`, every listening criterion passing.
pub fn fire(host: &mut dyn ServerHost, player: u128, trigger: &str) {
    let Some(player) = host.player(player) else { return };
    award(host, player, trigger, |_| true);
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

/// Fires `trigger` with an entity-type test for an entity of `kind` (`SPSExperimentTrigger`:
/// the criterion's `type` names the entity's type or a tag holding it; the tags its criteria
/// name are looked up here, where the host is at hand).
pub fn fire_entity(host: &mut dyn ServerHost, player: u128, trigger: &str, kind: &str) {
    let in_tag: Vec<String> = ["c:creepers"].into_iter().filter(|t| host.entity_type_in_tag(kind, t)).map(str::to_owned).collect();
    let Some(player) = host.player(player) else { return };
    award(host, player, trigger, |c| type_matches(c, kind, &in_tag));
}

/// Whether a `mekanism:damage` criterion's `conditions` pass for `damage`, the player dead or not.
pub fn damage_matches(conditions: &str, damage: &str, killed: bool) -> bool {
    let Ok(c) = mod_api::serde_json::from_str::<mod_api::serde_json::Value>(conditions) else { return false };
    let wants_kill = c["killed"].as_bool().unwrap_or(false);
    (!wants_kill || killed) && c["damage"].as_str() == Some(damage)
}

/// Fires `mekanism:damage` (`MekanismDamageTrigger`) for a player hurt by Mekanism's `damage`
/// type; `killed` when it died.
pub fn fire_damage(host: &mut dyn ServerHost, player: u128, damage: &'static str, killed: bool) {
    let Some(player) = host.player(player) else { return };
    award(host, player, "mekanism:damage", |c| damage_matches(c, damage, killed));
}

/// Whether a `mekanism:use_gauge_dropper` criterion's `conditions` pass for `action` (`fill`,
/// `drain` or `dump`): the same action, or `any`.
pub fn action_matches(conditions: &str, action: &str) -> bool {
    let Ok(c) = mod_api::serde_json::from_str::<mod_api::serde_json::Value>(conditions) else { return false };
    c["action"].as_str().is_some_and(|want| want == "any" || want == action)
}

/// Fires `mekanism:use_gauge_dropper` (`UseGaugeDropperTrigger`) for `action`.
pub fn fire_dropper(host: &mut dyn ServerHost, player: u128, action: &str) {
    let Some(player) = host.player(player) else { return };
    award(host, player, "mekanism:use_gauge_dropper", |c| action_matches(c, action));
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
    fn dropper_criteria_ask_for_one_action_or_any() {
        assert!(action_matches(r#"{"action":"any"}"#, "dump"));
        assert!(action_matches(r#"{"action":"fill"}"#, "fill"));
        assert!(!action_matches(r#"{"action":"fill"}"#, "drain"));
    }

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
    fn advancement_files_name_only_vanilla_triggers_and_every_mod_criterion_is_known() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/advancement");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let json: Value = mod_api::serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            for criterion in json["criteria"].as_object().unwrap().values() {
                let trigger = criterion["trigger"].as_str().unwrap();
                assert!(trigger.starts_with("minecraft:"), "{}: {trigger}", path.display());
            }
        }
        for (advancement, criterion, trigger, conditions) in MOD_CRITERIA {
            assert!(TRIGGERS.iter().any(|t| t.0 == trigger), "{advancement} {criterion}: {trigger}");
            assert!(mod_api::serde_json::from_str::<Value>(conditions).is_ok(), "{advancement} {criterion}");
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("data/mekanism/advancement/{}.json", advancement.trim_start_matches("mekanism:")));
            let json: Value = mod_api::serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
            assert_eq!(json["criteria"][criterion]["trigger"], "minecraft:impossible", "{advancement} {criterion}");
        }
    }
}
