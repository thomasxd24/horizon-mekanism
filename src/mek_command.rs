//! `/mek` (`CommandMek`): `radiation` (add, addEntity, get, heal, reduce, removeAll), `tp` and
//! `tpop`, `testrules`, `debug`. Every subcommand needs operator level 2 (`nodeOpCommand`).
//! `build`, `chunk`, `retrogen` and `givegear` are not ported.

use mod_api::{Command, CommandArgumentValue, CommandInvocation, CommandSource, EntityRef, Flow, GameRuleValue, ServerHost, Text};
use std::collections::HashMap;
use std::sync::Mutex;

/// `MekanismPermissions.nodeOpCommand`: `Commands.LEVEL_GAMEMASTERS`.
const OP: u8 = 2;
/// The magnitude argument's range (`doubleArg(Double.MIN_VALUE, 10_000)`).
const MAX_MAGNITUDE: f64 = 10_000.0;

pub fn usages() -> Vec<Command> {
    [
        "mek radiation add <magnitude:number> [location:vec3]",
        "mek radiation addEntity <magnitude:number>",
        "mek radiation addEntity <targets:entities> <magnitude:number>",
        "mek radiation get [location:vec3]",
        "mek radiation heal [targets:entities]",
        "mek radiation reduce <magnitude:number>",
        "mek radiation reduce <targets:entities> <magnitude:number>",
        "mek radiation removeAll",
        "mek tp <location:vec3>",
        "mek tpop",
        "mek testrules",
        "mek debug",
    ]
    .iter()
    .map(|u| Command::op(u, OP))
    .collect()
}

/// `TpCommand`'s stack of saved positions, per player.
static TP_STACK: Mutex<Option<HashMap<u128, Vec<[i32; 3]>>>> = Mutex::new(None);
/// `MekanismAPI.debug`.
static DEBUG: Mutex<bool> = Mutex::new(false);

fn number(c: &CommandInvocation, name: &str) -> Option<f64> {
    c.arguments.iter().find(|a| a.name == name).and_then(|a| match a.value {
        CommandArgumentValue::Number(v) => Some(v),
        CommandArgumentValue::Integer(v) => Some(f64::from(v)),
        _ => None,
    })
}

fn vec3(c: &CommandInvocation, name: &str) -> Option<[f64; 3]> {
    c.arguments.iter().find(|a| a.name == name).and_then(|a| match a.value {
        CommandArgumentValue::Vec3(v) => Some(v),
        _ => None,
    })
}

fn entities(c: &CommandInvocation, name: &str) -> Option<Vec<EntityRef>> {
    c.arguments.iter().find(|a| a.name == name).and_then(|a| match &a.value {
        CommandArgumentValue::Entities(v) => Some(v.clone()),
        CommandArgumentValue::Entity(e) => Some(vec![*e]),
        _ => None,
    })
}

fn block(p: [f64; 3]) -> [i32; 3] {
    p.map(|v| v.floor() as i32)
}

fn pos_text(p: [i32; 3]) -> Text {
    Text::translate("generic.mekanism.block_pos", p.iter().map(|v| Text::literal(v.to_string())).collect())
}

fn sv(v: f64) -> Text {
    Text::literal(crate::radiation::display(v, "Sv/h"))
}

fn say(host: &mut dyn ServerHost, key: &str, args: Vec<Text>) {
    let _ = host.commands().feedback_broadcast(Text::translate(key, args));
}

fn fail(host: &mut dyn ServerHost, key: &str) {
    let _ = host.commands().failure(Text::translate(key, vec![]));
}

/// The player the command runs as (`getPlayerOrException`).
fn source_player(host: &mut dyn ServerHost, c: &CommandInvocation) -> Option<EntityRef> {
    let e = c.entity?;
    e.uuid(host).filter(|u| host.player(*u).is_some()).map(|_| e)
}

/// `run_mod_command`: runs a `/mek` usage; anything else passes on.
pub fn run(host: &mut dyn ServerHost, source: &CommandSource, c: &CommandInvocation) -> Flow {
    let _ = source;
    let words: Vec<&str> = c.literals.iter().map(String::as_str).collect();
    if words.first() != Some(&"mek") {
        return Flow::Continue;
    }
    match words.get(1..).unwrap_or_default() {
        ["radiation", rest @ ..] => radiation(host, c, rest),
        ["tp"] => tp(host, c),
        ["tpop"] => tpop(host, c),
        ["testrules"] => test_rules(host),
        ["debug"] => {
            let on = {
                let mut d = DEBUG.lock().unwrap();
                *d = !*d;
                *d
            };
            say(host, "command.mekanism.debug", vec![Text::translate(if on { "boolean.mekanism.on_caps" } else { "boolean.mekanism.off_caps" }, vec![])]);
        }
        _ => return Flow::Continue,
    }
    Flow::Cancel
}

fn radiation(host: &mut dyn ServerHost, c: &CommandInvocation, rest: &[&str]) {
    let magnitude = number(c, "magnitude").map(|m| m.clamp(f64::MIN_POSITIVE, MAX_MAGNITUDE));
    let dimension = host.dimension().to_owned();
    match rest {
        ["add"] => {
            let Some(m) = magnitude else { return };
            let at = block(vec3(c, "location").unwrap_or(c.position));
            crate::radiation::radiate(host, at, m);
            say(host, "command.mekanism.radiation.add", vec![sv(m), pos_text(at), Text::literal(dimension)]);
        }
        ["get"] => {
            let at = block(vec3(c, "location").unwrap_or(c.position));
            let level = crate::radiation::level_at(host, at);
            say(host, "command.mekanism.radiation.get", vec![pos_text(at), Text::literal(dimension), sv(level)]);
        }
        ["removeAll"] => {
            crate::radiation::clear_sources(host);
            say(host, "command.mekanism.radiation.remove_all", vec![]);
        }
        ["addEntity"] | ["heal"] | ["reduce"] => {
            let targets = entities(c, "targets");
            let own = targets.is_none();
            let list = match targets {
                Some(t) => t,
                None => match source_player(host, c) {
                    Some(p) => vec![p],
                    None => return,
                },
            };
            let mut done = 0;
            let mut total = 0.0;
            let living: Vec<EntityRef> = list.iter().copied().filter(|e| host.living(*e).is_some()).collect();
            for e in living {
                let now = crate::radiation::dose_of(host, e);
                let next = match rest[0] {
                    "addEntity" => now + magnitude.unwrap_or(0.0),
                    "heal" => crate::radiation::BASELINE,
                    _ => (now - magnitude.unwrap_or(0.0)).max(crate::radiation::BASELINE),
                };
                crate::radiation::set_dose(host, e, next);
                total = now - next;
                done += 1;
            }
            let m = magnitude.unwrap_or(0.0);
            match (rest[0], own, done) {
                (_, _, 0) => {}
                ("addEntity", true, _) => say(host, "command.mekanism.radiation.add_entity", vec![sv(m)]),
                ("addEntity", false, n) => say(host, "command.mekanism.radiation.add_entity.target.multiple", vec![sv(m), Text::literal(n.to_string())]),
                ("heal", true, _) => say(host, "command.mekanism.radiation.clear", vec![]),
                ("heal", false, n) => say(host, "command.mekanism.radiation.clear.entity.multiple", vec![Text::literal(n.to_string())]),
                (_, true, _) => say(host, "command.mekanism.radiation.reduce", vec![sv(total)]),
                (_, false, n) => say(host, "command.mekanism.radiation.reduce.target", vec![Text::literal(format!("{n}")), sv(m)]),
            }
        }
        _ => {}
    }
}

fn tp(host: &mut dyn ServerHost, c: &CommandInvocation) {
    let (Some(e), Some(to)) = (source_player(host, c), vec3(c, "location")) else { return };
    let Some(uuid) = e.uuid(host) else { return };
    let Some(from) = e.position(&*host) else { return };
    TP_STACK.lock().unwrap().get_or_insert_with(HashMap::new).entry(uuid).or_default().push(block(from));
    if e.teleport_to(host, to, None) {
        let shown = Text::translate("generic.mekanism.block_pos", to.iter().map(|v| Text::literal(v.to_string())).collect());
        say(host, "command.mekanism.tp", vec![shown]);
    }
}

fn tpop(host: &mut dyn ServerHost, c: &CommandInvocation) {
    let Some(e) = source_player(host, c) else { return };
    let Some(uuid) = e.uuid(host) else { return };
    let (top, left) = {
        let mut guard = TP_STACK.lock().unwrap();
        let stack = guard.get_or_insert_with(HashMap::new).entry(uuid).or_default();
        (stack.pop(), stack.len())
    };
    let Some(to) = top else {
        fail(host, "command.mekanism.error.tpop.empty");
        return;
    };
    let at = [f64::from(to[0]) + 0.5, f64::from(to[1]), f64::from(to[2]) + 0.5];
    if e.teleport_to(host, at, None) {
        say(host, "command.mekanism.tpop", vec![pos_text(to), Text::literal(left.to_string())]);
    }
}

/// `TestRulesCommand`: keep inventory, no spawning, frozen time and weather, no mob griefing,
/// noon and clear skies.
fn test_rules(host: &mut dyn ServerHost) {
    let Some(level) = host.level("minecraft:overworld") else { return };
    for (rule, on) in [
        ("keep_inventory", true),
        ("spawn_mobs", false),
        ("spawn_monsters", false),
        ("spawn_patrols", false),
        ("spawn_phantoms", false),
        ("spawn_wandering_traders", false),
        ("advance_time", false),
        ("advance_weather", false),
        ("mob_griefing", false),
    ] {
        let _ = level.set_game_rule(host, rule, GameRuleValue::Bool(on));
    }
    let _ = level.set_clock_time(host, 6_000);
    let _ = level.set_weather(host, 0, 0, false, false);
    say(host, "command.mekanism.testrules", vec![]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mek_usage_needs_operator_level_two() {
        let u = usages();
        assert!(u.iter().all(|c| c.usage.starts_with("mek ") && c.level == OP));
        assert!(u.iter().any(|c| c.usage == "mek radiation removeAll"));
        assert_eq!(block([1.7, -0.2, 3.0]), [1, -1, 3]);
    }
}
