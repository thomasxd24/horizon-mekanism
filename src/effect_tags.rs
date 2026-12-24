//! `#mekanism:speed_up_blacklist` (`MekanismAPITags.MobEffects.SPEED_UP_BLACKLIST`): the effects
//! the scuba gear and the purification unit don't speed up (`MekanismUtils.shouldSpeedUpEffect`).
//!
//! Empty as shipped, for data packs to fill. The API can't test an effect against a tag, so a
//! reload listener reads the tag files of `tags/mob_effect` itself and follows tags in tags.
//!
//! Adapted: a listener is given one file per tag, the topmost pack's, so where several packs
//! add to the tag only the last one's entries count (vanilla adds them up).

use mod_api::serde_json::{self, Value};
use mod_api::{FileToIdConverter, Identifier, ReloadApply, ReloadResourceError, ServerReloadContext, ServerReloadListener};
use std::collections::BTreeSet;
use std::sync::RwLock;

const TAG: &str = "mekanism:speed_up_blacklist";

static BLACKLIST: RwLock<BTreeSet<String>> = RwLock::new(BTreeSet::new());

/// An id with its namespace.
fn full(id: &str) -> String {
    if id.contains(':') { id.to_owned() } else { format!("minecraft:{id}") }
}

/// The ids in `tag`, through the tags it names; `read` gives a tag's file.
fn members(tag: &str, read: &dyn Fn(&str) -> Option<Value>) -> BTreeSet<String> {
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

struct Listener;

impl ServerReloadListener for Listener {
    fn prepare(&self, context: &ServerReloadContext) -> Result<Box<dyn ReloadApply>, ReloadResourceError> {
        let read = |id: &str| serde_json::from_slice(context.read(&Identifier::parse(id).ok()?)?).ok();
        let found = members(TAG, &read);
        Ok(<dyn ReloadApply>::new(move || *BLACKLIST.write().unwrap() = found))
    }
}

pub fn add_listener(event: &mut mod_api::AddServerReloadListenersEvent<'_>) {
    let (Ok(id), Ok(files)) = (Identifier::parse(TAG), FileToIdConverter::json("tags/mob_effect")) else { return };
    let _ = event.listeners.add_listener(id, files, std::sync::Arc::new(Listener));
}

/// `shouldSpeedUpEffect`.
pub fn should_speed_up(effect: &str) -> bool {
    !BLACKLIST.read().unwrap().contains(&full(effect))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(should_speed_up("minecraft:poison"));
    }
}
