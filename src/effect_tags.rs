//! `#mekanism:speed_up_blacklist` (`MekanismAPITags.MobEffects.SPEED_UP_BLACKLIST`): the effects
//! the scuba gear and the purification unit don't speed up (`MekanismUtils.shouldSpeedUpEffect`).
//! Empty as shipped, for data packs to fill.

use mod_api::serde_json::Value;
use mod_api::Host;
use std::collections::BTreeSet;

const TAG: &str = "mekanism:speed_up_blacklist";

/// An id with its namespace.
fn full(id: &str) -> String {
    if id.contains(':') { id.to_owned() } else { format!("minecraft:{id}") }
}

/// The ids in `tag`, through the tags it names; `read` gives a tag's file.
pub(crate) fn members(tag: &str, read: &dyn Fn(&str) -> Option<Value>) -> BTreeSet<String> {
    let (mut out, mut seen, mut todo) = (BTreeSet::new(), BTreeSet::new(), vec![full(tag)]);
    while let Some(tag) = todo.pop() {
        if !seen.insert(tag.clone()) {
            continue;
        }
        let Some(file) = read(&tag) else { continue };
        for entry in file["values"].as_array().into_iter().flatten() {
            // An entry is an id, or `{id, required}`.
            let Some(id) = entry.as_str().or_else(|| entry["id"].as_str()) else { continue };
            match id.strip_prefix('#') {
                Some(inner) => todo.push(full(inner)),
                None => {
                    out.insert(full(id));
                }
            }
        }
    }
    out
}

/// `shouldSpeedUpEffect`.
pub fn should_speed_up(host: &dyn Host, effect: &str) -> bool {
    let entry = host.registry_entry("minecraft:mob_effect", effect);
    !entry.is_some_and(|e| host.registry_entry_in_tag(&e, TAG) == Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::serde_json;

    #[test]
    fn a_tags_members_come_through_its_tags() {
        let read = |id: &str| {
            Some(match id {
                "mekanism:speed_up_blacklist" => serde_json::json!({"values": ["minecraft:wither", "speed", "#my:more", {"id": "other:gone", "required": false}]}),
                // Tags naming each other end.
                "my:more" => serde_json::json!({"values": ["my:glow", "#mekanism:speed_up_blacklist"]}),
                _ => return None,
            })
        };
        let want = ["minecraft:speed", "minecraft:wither", "my:glow", "other:gone"].map(String::from);
        assert_eq!(members(TAG, &read), BTreeSet::from(want));
        assert!(members(TAG, &|_| None).is_empty());
    }
}
