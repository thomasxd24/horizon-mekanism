//! `/mek` (`CommandMek`): `radiation` (add, addEntity, get, heal, reduce, removeAll), `tp` and
//! `tpop`, `testrules`, `debug`, `givegear`, `retrogen` and `chunk` (watch, unwatch, clear, flush).
//! Every subcommand needs operator level 2 (`nodeOpCommand`).
//!
//! `build` is in `mek_build`.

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
        "mek givegear",
        "mek givegear <targets:entities>",
        "mek retrogen",
        "mek retrogen <from:column_pos>",
        "mek retrogen <from:column_pos> <to:column_pos>",
        "mek chunk watch",
        "mek chunk watch <pos:column_pos>",
        "mek chunk watch <pos:column_pos> <name:word>",
        "mek chunk watch <name:word>",
        "mek chunk unwatch",
        "mek chunk unwatch <pos:column_pos>",
        "mek chunk clear",
        "mek chunk flush",
        "mek build remove",
    ]
    .iter()
    .map(|u| Command::op(u, OP))
    .chain(crate::mek_build::STRUCTURES.iter().flat_map(|(name, _)| {
        [format!("mek build {name}"), format!("mek build {name} <start:block_pos>"), format!("mek build {name} empty"), format!("mek build {name} empty <start:block_pos>")]
            .into_iter()
            .map(|u| Command::op(&u, OP))
    }))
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

fn column(c: &CommandInvocation, name: &str) -> Option<[i32; 2]> {
    c.arguments.iter().find(|a| a.name == name).and_then(|a| match a.value {
        CommandArgumentValue::ColumnPos(v) => Some(v),
        _ => None,
    })
}

fn word(c: &CommandInvocation, name: &str) -> Option<String> {
    c.arguments.iter().find(|a| a.name == name).and_then(|a| match &a.value {
        CommandArgumentValue::String(v) => Some(v.clone()),
        _ => None,
    })
}

fn block_pos(c: &CommandInvocation, name: &str) -> Option<[i32; 3]> {
    c.arguments.iter().find(|a| a.name == name).and_then(|a| match a.value {
        CommandArgumentValue::BlockPos(v) => Some(v),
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
        ["givegear"] => give_gear(host, c),
        ["retrogen"] => retrogen(host, c),
        ["chunk", sub] => chunk(host, c, sub),
        ["build", "remove"] => crate::mek_build::remove(host, c),
        ["build", name, rest @ ..] if matches!(rest, [] | ["empty"]) => crate::mek_build::build(host, c, name, rest == ["empty"], block_pos(c, "start")),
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

/// `GiveGearCommand`: every module holder, fully kitted and charged, to the source player or the
/// players named.
fn give_gear(host: &mut dyn ServerHost, c: &CommandInvocation) {
    let gear = crate::modules::full_gear();
    if gear.is_empty() {
        fail(host, "command.mekanism.give_gear.no_containers");
        return;
    }
    let targets: Vec<EntityRef> = match entities(c, "targets") {
        Some(t) => t,
        None => match source_player(host, c) {
            Some(p) => vec![p],
            None => return,
        },
    };
    let players: Vec<mod_api::PlayerRef> = targets.iter().filter_map(|e| e.uuid(host).and_then(|u| host.player(u))).collect();
    for p in &players {
        for stack in &gear {
            let _ = p.give_stack(host, stack.clone());
        }
    }
    match players.as_slice() {
        [] => {}
        [one] => {
            let name = one.name(&*host).unwrap_or_default();
            say(host, "command.mekanism.give_gear.success.single", vec![Text::literal(name)]);
        }
        many => say(host, "command.mekanism.give_gear.success.multiple", vec![Text::literal(many.len().to_string())]),
    }
}

/// The chunks a block column range covers.
fn chunks_between(a: [i32; 2], b: [i32; 2]) -> Vec<[i32; 2]> {
    let (x0, x1) = (a[0].min(b[0]) >> 4, a[0].max(b[0]) >> 4);
    let (z0, z1) = (a[1].min(b[1]) >> 4, a[1].max(b[1]) >> 4);
    let mut out = Vec::new();
    for x in x0..=x1 {
        for z in z0..=z1 {
            out.push([x, z]);
            if out.len() >= 65_536 {
                return out;
            }
        }
    }
    out
}

fn chunk_text(c: [i32; 2]) -> Text {
    Text::translate("generic.mekanism.with_comma", vec![Text::literal(c[0].to_string()), Text::literal(c[1].to_string())])
}

/// `ForceRetrogenCommand`: queues the loaded chunks from `from` to `to` (or the source's) for
/// retrogen, whether done before or not.
fn retrogen(host: &mut dyn ServerHost, c: &CommandInvocation) {
    let here = block(c.position);
    let from = column(c, "from").unwrap_or([here[0], here[2]]);
    let to = column(c, "to").unwrap_or(from);
    let dimension = host.dimension().to_owned();
    match crate::retrogen::force(host, &chunks_between(from, to)) {
        None => fail(host, "command.mekanism.error.retrogen.disabled"),
        Some(q) if q.is_empty() => fail(host, "command.mekanism.error.retrogen.failure"),
        Some(q) => {
            for chunk in q {
                say(host, "command.mekanism.retrogen.chunk_queued", vec![chunk_text(chunk), Text::literal(dimension.clone())]);
            }
        }
    }
}

/// Watched chunks and their names (`ChunkCommand.chunkWatchers`), in any dimension.
static WATCHED: Mutex<Option<HashMap<[i32; 2], Option<String>>>> = Mutex::new(None);

/// A watch message: `key` or its `.named` form.
fn watch_text(key: &str, chunk: [i32; 2], name: Option<&str>, extra: Vec<Text>) -> Text {
    let mut args = Vec::new();
    let key = match name {
        Some(n) => {
            args.push(Text::literal(n));
            format!("{key}.named")
        }
        None => key.to_owned(),
    };
    args.push(chunk_text(chunk));
    args.extend(extra);
    Text::translate(&key, args)
}

fn chunk(host: &mut dyn ServerHost, c: &CommandInvocation, sub: &str) {
    let here = block(c.position);
    let at = column(c, "pos").unwrap_or([here[0], here[2]]);
    let chunk = [at[0] >> 4, at[1] >> 4];
    let mut guard = WATCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    match sub {
        "watch" => {
            let name = word(c, "name");
            map.insert(chunk, name.clone());
            drop(guard);
            let _ = host.commands().feedback_broadcast(watch_text("command.mekanism.chunk.watch", chunk, name.as_deref(), vec![]));
        }
        "unwatch" => match map.remove(&chunk) {
            Some(name) => {
                drop(guard);
                let _ = host.commands().feedback_broadcast(watch_text("command.mekanism.chunk.unwatch", chunk, name.as_deref(), vec![]));
            }
            None => {
                drop(guard);
                let _ = host.commands().failure(Text::translate("command.mekanism.error.watch.not_watched", vec![chunk_text(chunk)]));
            }
        },
        "clear" => {
            let n = map.len();
            map.clear();
            drop(guard);
            say(host, "command.mekanism.chunk.clear", vec![Text::literal(n.to_string())]);
        }
        "flush" => {
            drop(guard);
            let dimension = host.dimension().to_owned();
            let count = host.level(&dimension).and_then(|l| l.loaded_chunks(&*host)).map_or(0, |c| c.len());
            let player = source_player(host, c).and_then(|e| e.uuid(host));
            FLUSHES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Flush { dimension, player, count, ticks: 0 });
        }
        _ => {}
    }
}

/// A `chunk flush` that waits for its answer.
struct Flush {
    dimension: String,
    player: Option<u128>,
    /// The chunks loaded when it ran.
    count: usize,
    ticks: u8,
}

/// Ticks the game takes at most to unload what no ticket holds.
const SWEEP: u8 = 10;
static FLUSHES: Mutex<Vec<Flush>> = Mutex::new(Vec::new());

/// `chunk flush` on the server's `level_tick_post`: Mekanism ticks the chunk source once more
/// (`ServerChunkCache.tick`, its `queueUnloadAll` is commented out) and tells how many chunks that
/// unloaded. Here nothing asks for that tick, but the game drops what no ticket holds by itself,
/// every few updates: the answer waits for that.
pub fn tick(host: &mut dyn ServerHost, level: mod_api::LevelRef) {
    let done: Vec<Flush> = {
        let mut all = FLUSHES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if all.is_empty() {
            return;
        }
        for flush in all.iter_mut().filter(|f| f.dimension == host.dimension()) {
            flush.ticks += 1;
        }
        let (done, left) = std::mem::take(&mut *all).into_iter().partition(|f| f.ticks > SWEEP);
        *all = left;
        done
    };
    for flush in done {
        let now = level.loaded_chunks(&*host).map_or(0, |c| c.len());
        let text = Text::translate("command.mekanism.chunk.flush", vec![Text::literal(flush.count.saturating_sub(now).to_string())]);
        match flush.player.and_then(|p| host.player(p)) {
            Some(player) => {
                let _ = player.tell(host, text);
            }
            None => {
                let _ = host.commands().feedback_broadcast(text);
            }
        }
    }
}

/// A watched chunk changed (`ChunkCommand.handleChunkEvent`, `onTicketLevelChange`): every player
/// in its dimension is told.
pub fn chunk_event(host: &mut dyn ServerHost, dimension: &str, chunk: [i32; 2], key: &str, extra: Vec<Text>) {
    let name = {
        let guard = WATCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.as_ref().and_then(|m| m.get(&chunk)) {
            Some(n) => n.clone(),
            None => return,
        }
    };
    let Some(level) = host.level(dimension) else { return };
    let text = watch_text(key, chunk, name.as_deref(), extra);
    for p in host.players().server_players() {
        if p.level(&*host) == Some(level) {
            let _ = p.tell(host, text.clone());
        }
    }
}

/// A ticket level as Mekanism prints it (`ChunkLevel`; 66, `MAX_LEVEL`, once unloaded).
pub fn ticket_level(l: mod_api::ChunkTicketLevel) -> i32 {
    match l {
        mod_api::ChunkTicketLevel::Loaded(n) => i32::from(n),
        _ => 66,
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
        assert!(u.iter().any(|c| c.usage == "mek givegear"));
    }

    #[test]
    fn a_column_range_covers_its_chunks() {
        assert_eq!(chunks_between([0, 0], [0, 0]), vec![[0, 0]]);
        assert_eq!(chunks_between([20, -1], [0, 15]), vec![[0, -1], [0, 0], [1, -1], [1, 0]]);
    }
}
