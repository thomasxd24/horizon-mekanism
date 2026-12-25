//! What the vanilla axe, shovel and hoe change blocks into, on the client.
//!
//! In Java both sides ask `getToolModifiedState`, and the client's answer swings the arm and keeps
//! the off hand from acting. Horizon answers `block_transform` on the server only, so the server
//! sends each player the conditions of the loaded `block_transformer/{axe,shovel,hoe}.json`, a data
//! pack's too, and the client tests them on the clicked block.
//!
//! Adapted: a condition of a kind not listed in [`holds`] counts as not met.

use mod_api::serde_json::{Value, json};
use mod_api::{BlockKey, Host, LevelRef, PackType, PayloadCodec, PayloadId, Registrar, ServerHost, ToClient};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// The tools, in the order the farming unit tries them.
pub const TOOLS: [&str; 3] = ["axe", "shovel", "hoe"];

/// The conditions, a JSON list for each of [`TOOLS`]: `no` the faces a transformer refuses, `n` its
/// wear, `if` the predicates of which one has to hold.
#[derive(PayloadCodec, Clone, Debug, Default, PartialEq)]
pub struct Rules {
    tools: Vec<String>,
}

static TOKEN: OnceLock<ToClient<Rules>> = OnceLock::new();
static LOADED: Mutex<Option<Rules>> = Mutex::new(None);
static CHANGED: AtomicBool = AtomicBool::new(false);
static CLIENT: Mutex<Vec<Value>> = Mutex::new(Vec::new());

/// A `block_transformer` file as the conditions it sends.
fn conditions(file: &Value) -> Value {
    let one = |t: &Value| {
        let provider = &t["block_state_provider"];
        let rules = provider["rules"].as_array();
        let ifs: Vec<Value> = match rules {
            // Any other provider, or one with a fallback, always gives a state.
            Some(rules) if provider["fallback"].is_null() => rules.iter().map(|r| r["if_true"].clone()).collect(),
            _ => vec![json!({"type": "minecraft:true"})],
        };
        json!({"no": t["disallowed_faces"], "n": t["item_damage_per_use"].as_i64().unwrap_or(1), "if": ifs})
    };
    file.as_array().map(|a| a.iter().map(one).collect()).unwrap_or_else(|| json!([one(file)]))
}

/// `tags_updated` on the server: the data is loaded.
pub fn load(host: &dyn Host) {
    let read = |tool: &&str| {
        let id = mod_api::Identifier::parse(&format!("minecraft:block_transformer/{tool}.json")).ok()?;
        let file: Value = mod_api::serde_json::from_slice(&host.resource(PackType::ServerData, &id)?).ok()?;
        Some(conditions(&file).to_string())
    };
    let tools = TOOLS.iter().map(|t| read(t).unwrap_or_else(|| "[]".into())).collect();
    *LOADED.lock().unwrap() = Some(Rules { tools });
    CHANGED.store(true, Ordering::Relaxed);
}

/// Sends the rules to `player`, or to every player when `None`.
pub fn send(host: &mut dyn ServerHost, player: Option<u128>) {
    let (Some(token), Some(rules)) = (TOKEN.get(), LOADED.lock().unwrap().clone()) else { return };
    let targets: Vec<_> = match player {
        Some(p) => host.player(p).into_iter().collect(),
        None => host.players().server_players(),
    };
    for p in targets {
        let _ = token.send(host, p, &rules);
    }
}

/// `server_tick`: after a reload the players get the new rules.
pub fn server_tick(host: &mut dyn ServerHost) {
    if CHANGED.swap(false, Ordering::Relaxed) {
        send(host, None);
    }
}

pub fn register(r: &mut dyn Registrar) {
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Rules>(PayloadId("mekanism:farm_rules".into()), |p, _| {
        *CLIENT.lock().unwrap() = p.tools.iter().map(|t| mod_api::serde_json::from_str(t).unwrap_or_default()).collect();
        Ok(())
    });
    let _ = TOKEN.set(token);
}

/// What the predicates ask about the blocks around the clicked one, by offset.
trait Around {
    fn is(&self, at: [i32; 3], block: &str) -> Option<bool>;
    fn tagged(&self, at: [i32; 3], tag: &str) -> Option<bool>;
    fn replaceable(&self, at: [i32; 3]) -> Option<bool>;
}

struct Clicked<'a> {
    host: &'a dyn Host,
    level: LevelRef,
    pos: [i32; 3],
}

impl Clicked<'_> {
    fn at(&self, off: [i32; 3]) -> [i32; 3] {
        std::array::from_fn(|i| self.pos[i] + off[i])
    }

    fn block(&self, off: [i32; 3]) -> Option<BlockKey> {
        self.level.block(self.host, self.at(off))
    }
}

impl Around for Clicked<'_> {
    fn is(&self, at: [i32; 3], block: &str) -> Option<bool> {
        Some(self.block(at)?.id(self.host) == block)
    }

    fn tagged(&self, at: [i32; 3], tag: &str) -> Option<bool> {
        self.host.block_in_tag(self.block(at)?, tag)
    }

    fn replaceable(&self, at: [i32; 3]) -> Option<bool> {
        mod_api::HostBlockStates::block_states(self.host).replaceable(self.level.block_state(self.host, self.at(at))?)
    }
}

/// Whether block predicate `p` holds; `None` for a kind this doesn't know.
fn holds(p: &Value, around: &dyn Around) -> Option<bool> {
    let off = std::array::from_fn(|i| p["offset"][i].as_i64().unwrap_or(0) as i32);
    let full = |id: &str| if id.contains(':') { id.to_owned() } else { format!("minecraft:{id}") };
    let each = |stop: bool| {
        let mut out = Some(!stop);
        for q in p["predicates"].as_array()? {
            match holds(q, around) {
                Some(v) if v == stop => return Some(stop),
                Some(_) => {}
                None => out = None,
            }
        }
        out
    };
    let block = |id: &str| match id.strip_prefix('#') {
        Some(tag) => around.tagged(off, &full(tag)),
        None => around.is(off, &full(id)),
    };
    let kind = p["type"].as_str()?;
    match kind.strip_prefix("minecraft:").unwrap_or(kind) {
        "true" => Some(true),
        "all_of" => each(false),
        "any_of" => each(true),
        "not" => holds(&p["predicate"], around).map(|v| !v),
        "matching_block_tag" => around.tagged(off, &full(p["tag"].as_str()?)),
        "matching_blocks" => match &p["blocks"] {
            Value::String(id) => block(id),
            Value::Array(ids) => Some(ids.iter().filter_map(Value::as_str).any(|id| block(id) == Some(true))),
            _ => None,
        },
        "replaceable" => around.replaceable(off),
        _ => None,
    }
}

/// The wear of the transformer of `rules` that takes a click on `face`.
fn matching(rules: &Value, face: &str, around: &dyn Around) -> Option<i64> {
    let takes = |t: &&Value| {
        let refused = t["no"].as_array().is_some_and(|no| no.iter().any(|f| f == face));
        !refused && t["if"].as_array().is_some_and(|ifs| ifs.iter().any(|p| holds(p, around) == Some(true)))
    };
    rules.as_array()?.iter().find(takes).map(|t| t["n"].as_i64().unwrap_or(1).max(1))
}

/// On the client: the wear on tool `tool` (index in [`TOOLS`]) for changing the block at `pos`
/// clicked on `face`, `None` when it doesn't change it.
pub fn changes(host: &dyn Host, level: LevelRef, pos: [i32; 3], face: [i32; 3], tool: usize) -> Option<i64> {
    let face = match face {
        [0, -1, 0] => "down",
        [0, 1, 0] => "up",
        [0, 0, -1] => "north",
        [0, 0, 1] => "south",
        [-1, 0, 0] => "west",
        _ => "east",
    };
    matching(CLIENT.lock().unwrap().get(tool)?, face, &Clicked { host, level, pos })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clicked block under another.
    struct Two(&'static str, &'static str);

    impl Around for Two {
        fn is(&self, at: [i32; 3], block: &str) -> Option<bool> {
            Some(block == if at == [0, 1, 0] { self.1 } else { self.0 })
        }

        fn tagged(&self, at: [i32; 3], tag: &str) -> Option<bool> {
            let block = if at == [0, 1, 0] { self.1 } else { self.0 };
            Some(match tag {
                "minecraft:turns_into_farmland" => ["minecraft:dirt", "a_mod:loam"].contains(&block),
                "minecraft:air" => block == "minecraft:air",
                _ => false,
            })
        }

        fn replaceable(&self, _: [i32; 3]) -> Option<bool> {
            None
        }
    }

    /// The shape of vanilla's `block_transformer/hoe.json`.
    fn hoe() -> Value {
        let air = json!({"type": "minecraft:matching_block_tag", "offset": [0, 1, 0], "tag": "minecraft:air"});
        let soil = json!({"type": "minecraft:all_of", "predicates": [{"type": "minecraft:matching_block_tag", "tag": "minecraft:turns_into_farmland"}, air]});
        conditions(&json!([
            {"block_state_provider": {"type": "minecraft:rule_based", "rules": [{"if_true": soil, "then": {"id": "minecraft:farmland"}}]}, "disallowed_faces": ["down"], "item_damage_per_use": 1},
            {"block_state_provider": {"type": "minecraft:rule_based", "rules": [{"if_true": {"type": "minecraft:matching_blocks", "blocks": "minecraft:rooted_dirt"}, "then": {}}]}, "item_damage_per_use": 2},
        ]))
    }

    #[test]
    fn a_hoes_rules_answer_as_the_server_does() {
        let hoe: Value = mod_api::serde_json::from_str(&hoe().to_string()).unwrap();
        assert_eq!(matching(&hoe, "up", &Two("minecraft:dirt", "minecraft:air")), Some(1));
        assert_eq!(matching(&hoe, "up", &Two("a_mod:loam", "minecraft:air")), Some(1), "another mod's soil, by its tag");
        assert_eq!(matching(&hoe, "down", &Two("minecraft:dirt", "minecraft:air")), None);
        assert_eq!(matching(&hoe, "up", &Two("minecraft:dirt", "minecraft:stone")), None);
        assert_eq!(matching(&hoe, "down", &Two("minecraft:rooted_dirt", "minecraft:stone")), Some(2));
        assert_eq!(matching(&hoe, "up", &Two("minecraft:stone", "minecraft:air")), None);
    }

    #[test]
    fn unknown_conditions_never_hold() {
        let two = Two("minecraft:dirt", "minecraft:air");
        let odd = json!({"type": "a_mod:odd"});
        assert_eq!(holds(&odd, &two), None);
        assert_eq!(holds(&json!({"type": "minecraft:not", "predicate": odd}), &two), None);
        assert_eq!(holds(&json!({"type": "any_of", "predicates": [odd, {"type": "true"}]}), &two), Some(true));
        assert_eq!(holds(&json!({"type": "all_of", "predicates": [odd, {"type": "true"}]}), &two), None);
        // A provider without rules always changes the block.
        let plain = conditions(&json!({"block_state_provider": {"id": "minecraft:stone"}}));
        assert_eq!(matching(&plain, "up", &two), Some(1));
    }
}
