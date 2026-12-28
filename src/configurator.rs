//! The configurator (`ItemConfigurator`): its modes, the key that switches them, and what each
//! does to a block.
//!
//! The mode is the item's `mekanism:configurator_mode` component, by Mekanism's serialized names;
//! a configurator without one is in `configurate_items`. Mekanism's "Item Mode Switch" key (N by
//! default; with sneak, backwards) asks the server to step the mode of the configurator in hand,
//! which says the new one on the action bar (`PacketModeChange`, `changeMode`).
//!
//! A plain click on a Mekanism block reaches the block first (`BlockTile.useItemOn`): in rotate
//! mode it turns the block (`tryWrenchRotate`); otherwise the block opens its screen.
//! A sneaking click goes to the item, the block passed over (vanilla's secondary use), where the
//! mode acts (`ItemConfigurator.useOn`): a configurating mode steps a machine's face or a
//! transmitter's side, empty drops the block's items, rotate turns its front away from the
//! clicked face, and wrench dismantles it into the player's inventory (`tryWrenchDismantle`).

use mod_api::{
    BlockKey, ClientTickPostEvent, HostTransaction, Compound, Direction, Hand, HostSide, InteractionResult, ItemKey, ItemStack, LevelRef, PayloadCodec, PayloadId, PlayerRef,
    Registrar, ServerHost, Tag, ToServer, UseItemOnEvent, UseOnEvent,
};
use std::sync::OnceLock;

/// The component holding the mode.
pub const COMPONENT: &str = "mekanism:configurator_mode";

/// The modes in Mekanism's order (`ConfiguratorMode`), which the key steps through.
pub const MODES: [&str; 8] = [
    "configurate_items",
    "configurate_fluids",
    "configurate_chemicals",
    "configurate_energy",
    "configurate_heat",
    "empty",
    "rotate",
    "wrench",
];

static CONFIGURATOR: OnceLock<ItemKey> = OnceLock::new();
static MODE_CHANGE: OnceLock<ToServer<ModeChange>> = OnceLock::new();
/// The blocks a wrench or rotate click turns: Mekanism's directional blocks.
static TURNABLE: OnceLock<Vec<(BlockKey, bool)>> = OnceLock::new();

/// The key's id within the mod, and the mod's id.
const KEY: &str = "mode";
const MOD: &str = crate::MOD_ID;

/// `PacketModeChange`: step the mode of the item in the main hand, or the off hand, backwards
/// with sneak; `quiet` when the client already shows it.
#[derive(PayloadCodec)]
pub struct ModeChange {
    back: bool,
    off: bool,
    quiet: bool,
}

/// The configurator's mode in `stack`.
pub fn mode(stack: &ItemStack) -> String {
    let nbt = stack.components().map(|c| c.as_nbt());
    match nbt.as_ref().and_then(|n| n.get(&COMPONENT.into())) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => MODES[0].into(),
    }
}

/// The mode `shift` steps from `mode`, wrapping (`ConfiguratorMode.adjust`).
pub fn adjust(mode: &str, shift: i32) -> &'static str {
    let at = MODES.iter().position(|m| *m == mode).unwrap_or(0) as i32;
    MODES[(at + shift).rem_euclid(MODES.len() as i32) as usize]
}

/// The mode's name as Mekanism shows it, in its colour (`ConfiguratorMode.getTextComponent`).
pub(crate) fn mode_json(mode: &str) -> String {
    let (key, rgb) = match mode {
        "empty" => ("configurator.mekanism.empty".to_owned(), "#C9071F"),
        "rotate" => ("configurator.mekanism.rotate".to_owned(), "#FFDD4F"),
        "wrench" => ("configurator.mekanism.wrench".to_owned(), "#D55ECB"),
        m => {
            let t = m.strip_prefix("configurate_").unwrap_or("items");
            return format!("{{\"translate\":\"configurator.mekanism.configurate\",\"color\":\"#75FF89\",\"with\":[{{\"translate\":\"transmission.mekanism.{t}\"}}]}}");
        }
    };
    format!("{{\"translate\":\"{key}\",\"color\":\"{rgb}\"}}")
}

/// Shows `json` on `player`'s action bar.
pub(crate) fn actionbar(host: &mut dyn ServerHost, player: PlayerRef, json: &str) {
    let name = player.name(&*host).unwrap_or_default();
    let _ = host.commands().run_command(&format!("title {name} actionbar {json}"));
}

/// Steps the mode of the configurator in one of `player`'s hands (`changeMode`).
fn change_mode(host: &mut dyn ServerHost, player: PlayerRef, step: crate::status_overlay::Step) -> Option<()> {
    let configurator = *CONFIGURATOR.get()?;
    let living = host.living(player.entity())?;
    let mut stack = living.hand_item(&*host, step.hand).filter(|s| s.item() == configurator)?;
    let next = adjust(&mode(&stack), step.shift());
    let mut patch = Compound::new();
    patch.insert(COMPONENT.into(), Tag::String(next.into()));
    stack.apply_components(&patch).ok()?;
    living.set_hand_item(host, step.hand, Some(stack)).ok()?;
    let text = mode_json(next);
    crate::status_overlay::changed(host, player, step, &format!("{{\"translate\":\"configurator.mekanism.configure_state\",\"color\":\"gray\",\"with\":[{text}]}}"));
    Some(())
}

/// Items whose mode the mode key and sneak-scrolling change (`IModeItem`).
const MODE_ITEMS: [&str; 6] = ["mekanism:configurator", "mekanism:atomic_disassembler", "mekanism:meka_tool", "mekanism:electric_bow", "mekanism:flamethrower", "mekanismadditions:walkie_talkie"];

fn is_mode_item(id: &str) -> bool {
    MODE_ITEMS.contains(&id) || (id.starts_with("mekanism:") && id.ends_with("_fluid_tank"))
}

/// Whole scroll steps not sent yet (`ScrollIncrementer`).
static SCROLLED: std::sync::Mutex<f64> = std::sync::Mutex::new(0.0);

/// Steps of `delta` once added to what was left, and what is left (`ScrollIncrementer.scroll`):
/// a change of direction drops the rest.
fn scroll_steps(left: f64, delta: f64) -> (i32, f64) {
    let left = if left != 0.0 && left.signum() != delta.signum() { 0.0 } else { left };
    let total = left + delta;
    let steps = total.trunc();
    (steps as i32, total - steps)
}

/// Sneaking, scrolling with a mode item in the main hand changes its mode instead of the hotbar
/// slot (`ClientTickHandler.onMouseEvent`, `allowModeScroll`).
pub fn mouse_scrolling(host: &mut dyn mod_api::ClientHost, event: &mut mod_api::MouseScrollingEvent) -> mod_api::Flow {
    let delta = event.scroll[1];
    if delta == 0.0 || !crate::settings::client_bool(&*host, crate::settings::MODE_SCROLL, true) {
        return mod_api::Flow::Continue;
    }
    let Some(player) = host.local_player() else { return mod_api::Flow::Continue };
    if player.entity().is_shift_key_down(&*host) != Some(true) {
        return mod_api::Flow::Continue;
    }
    let held = host.living(player.entity()).and_then(|l| l.hand_item(&*host, Hand::Main));
    if !held.is_some_and(|s| is_mode_item(&s.item().id(&*host))) {
        return mod_api::Flow::Continue;
    }
    let steps = {
        let mut left = SCROLLED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (steps, rest) = scroll_steps(*left, delta);
        *left = rest;
        steps
    };
    if let Some(token) = MODE_CHANGE.get() {
        if steps != 0 {
            crate::status_overlay::show();
        }
        for _ in 0..steps.unsigned_abs().min(8) {
            let _ = token.send(host, &ModeChange { back: steps < 0, off: false, quiet: true });
        }
    }
    mod_api::Flow::Cancel
}

/// Whether the mode key steps the mode of a held item (`MekanismKeyHandler.handModeSwitchKey`):
/// the main hand's, or the off hand's when the main hand has no mode item. One with a radial
/// menu isn't stepped by the key. Gives whether it is the off hand's.
fn key_steps(host: &dyn mod_api::ClientHost) -> Option<bool> {
    let living = host.local_player().and_then(|p| host.living(p.entity()))?;
    let mode_item = |hand: Hand| living.hand_item(host, hand).filter(|s| held_mode_item(host, s));
    let (stack, off) = mode_item(Hand::Main).map(|s| (s, false)).or_else(|| Some((mode_item(Hand::Off)?, true)))?;
    (!crate::radial::has_ring(host, &stack)).then_some(off)
}

/// `IModeItem.isModeItem` in a hand: a Meka-Tool only with an enabled module that has modes
/// (`handlesAnyModeChange`).
fn held_mode_item(host: &dyn mod_api::ClientHost, stack: &ItemStack) -> bool {
    let id = stack.item().id(host);
    if id == "mekanism:meka_tool" {
        return crate::modules::Container::of(stack).modules.iter().any(|m| m.enabled && m.def().is_some_and(|d| d.mode_key));
    }
    is_mode_item(&id)
}

/// Client side: each press of the mode key asks the server to step the mode, backwards with
/// sneak held. For items with a radial menu it opens that instead (`radial.rs`).
pub fn client_tick(host: &mut dyn mod_api::ClientHost, _: &mut ClientTickPostEvent) {
    let mut clicks = 0;
    while host.consume_click(MOD, KEY) {
        clicks += 1;
    }
    crate::radial::key_tick(host, clicks, |host| {
        let Some(off) = key_steps(&*host) else { return };
        let back = host.mapping("key.sneak").ok().flatten().is_some_and(|m| m.down);
        if let Some(token) = MODE_CHANGE.get() {
            let _ = token.send(host, &ModeChange { back, off, quiet: false });
        }
    });
}

/// The block's facing, and whether it turns all six ways.
fn facing(host: &dyn mod_api::Host, level: LevelRef, pos: [i32; 3]) -> Option<(Direction, bool)> {
    let block = level.block(host, pos)?;
    let six = TURNABLE.get()?.iter().find(|(k, _)| *k == block)?.1;
    let f = level.block_property(host, pos, "facing").and_then(|f| crate::transfer::direction(&f))?;
    Some((f, six))
}

/// The next facing a wrench turns to (`MekanismUtils.rotate`).
pub fn rotated(facing: Direction, six: bool) -> Direction {
    if six {
        return match facing {
            Direction::Up => Direction::North,
            Direction::Down => Direction::South,
            Direction::North => Direction::East,
            Direction::South => Direction::West,
            Direction::West => Direction::Up,
            Direction::East => Direction::Down,
        };
    }
    match facing {
        Direction::North => Direction::East,
        Direction::East => Direction::South,
        Direction::South => Direction::West,
        Direction::West => Direction::North,
        other => other,
    }
}

fn direction_name(d: Direction) -> &'static str {
    match d {
        Direction::Down => "down",
        Direction::Up => "up",
        Direction::North => "north",
        Direction::South => "south",
        Direction::West => "west",
        Direction::East => "east",
    }
}

/// Faces the block at `pos` toward `to`, if it can face that way and has a block entity
/// (`TileEntityMekanism.setFacing`).
fn turn(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], to: Direction) -> bool {
    let Some((_, six)) = facing(&*host, level, pos) else { return false };
    if host.block_entity(level, pos).is_none() || (!six && matches!(to, Direction::Up | Direction::Down)) {
        return false;
    }
    host.set_block_property(pos, "facing", direction_name(to))
}

/// A plain rotate or wrench click turns a Mekanism block (`BlockTile.useItemOn`, `tryWrench`).
struct Wrench;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Wrench {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let stack = click.stack?;
        // Only rotate mode turns on a plain click (`WRENCH_ROTATE`); wrench mode dismantles on
        // a sneaking click and otherwise lets the block open its screen.
        if Some(stack.item()) != CONFIGURATOR.get().copied() || mode(stack) != "rotate" {
            return None;
        }
        let level = host.player(click.player)?.level(&*host)?;
        if !crate::security_tab::may_use(host, level, click.pos, click.player) {
            return Some(InteractionResult::Fail);
        }
        let (now, six) = facing(&*host, level, click.pos)?;
        let mut to = rotated(now, six);
        // `TileEntityLogisticalSorter.tryWrenchRotate`: with nothing behind it, it turns its
        // back to an inventory.
        if level.block(&*host, click.pos).is_some_and(|b| b.id(&*host) == crate::sorter::ID)
            && let Some(toward) = crate::sorter::auto_facing(host, level, click.pos, now, &Direction::ALL)
        {
            to = toward;
        }
        turn(host, level, click.pos, to).then_some(InteractionResult::Success)
    }
}

/// Drops every item the block entity at `pos` holds and empties its slots (`EMPTY` mode).
fn empty(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<InteractionResult> {
    let entity = host.block_entity(level, pos)?;
    let count = (0..64u32).take_while(|i| entity.item_slot(&*host, *i).is_ok()).count() as u32;
    if count == 0 {
        return None;
    }
    let mut dropped = Vec::new();
    for i in 0..count {
        if let Ok(Some(stack)) = entity.item_slot(&*host, i) {
            dropped.push(stack);
        }
    }
    let _: Result<(), ()> = host.transaction(|h, tx| {
        for i in 0..count {
            let _ = entity.set_item_slot(h, tx, i, None);
        }
        Ok(())
    });
    for stack in dropped {
        let _ = level.pop_resource(host, pos, stack);
    }
    Some(InteractionResult::Success)
}

/// Takes the block at `pos` into `player`'s inventory, with what it keeps, whatever their game
/// mode (`WorldUtils.dismantleBlock`: no experience, and the drops ignore the block-drops rule).
fn dismantle(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], player: PlayerRef, tool: &ItemStack) -> Option<InteractionResult> {
    let drops = level.block_drops(host, pos, Some(tool), Some(player.entity())).ok()??;
    if !level.remove_block(host, pos, false) {
        return None;
    }
    for stack in drops {
        let _ = player.give_stack(host, stack);
    }
    Some(InteractionResult::Success)
}

/// A sneaking click: the configurator's mode acts on the block (`ItemConfigurator.useOn`).
struct Configurator;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Configurator {
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let mode = mode(event.stack);
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let id = level.block(&*host, event.pos)?.id(&*host);
        if !id.starts_with("mekanism") {
            return None;
        }
        // `ItemConfigurator.useOn`: nothing on a block the player may not access.
        if !crate::security_tab::may_use(host, level, event.pos, event.player) {
            return Some(InteractionResult::Fail);
        }
        match mode.as_str() {
            "empty" => {
                // A creative bin isn't emptied this way (`ContainerType.ITEM.clearContents` is
                // for creative players only); other bins keep their own count.
                if id.ends_with("_bin") {
                    return None;
                }
                empty(host, level, event.pos)
            }
            "rotate" => {
                let side = Direction::ALL.into_iter().find(|d| d.normal() == event.face)?;
                turn(host, level, event.pos, side.opposite()).then_some(InteractionResult::Success)
            }
            // `tryWrenchDismantle` acts only while sneaking.
            "wrench" if player.entity().is_shift_key_down(&*host) == Some(true) => dismantle(host, level, event.pos, player, event.stack),
            "wrench" => None,
            _ => {
                if let Some(done) = crate::transporters::configure(host, event.pos, &event.hit, event.player) {
                    return Some(done);
                }
                if let Some(done) = crate::induction::configure(host, event.pos, event.player) {
                    return Some(done);
                }
                if let Some(done) = crate::sps::configure(host, event.pos, event.player) {
                    return Some(done);
                }
                if let Some(done) = crate::boiler::configure(host, event.pos, event.player) {
                    return Some(done);
                }
                if let Some(done) = crate::fission::configure(host, event.pos, event.player) {
                    return Some(done);
                }
                if let Some(done) = crate::fusion::configure(host, event.pos, event.player) {
                    return Some(done);
                }
                if let Some(done) = crate::laser::configure(host, event.pos, event.player) {
                    return Some(done);
                }
                if let Some(done) = crate::waste_barrel::configure(host, event.pos, event.player) {
                    return Some(done);
                }
                crate::sides::click(host, event.pos, event.face, event.player, &mode)
            }
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let configurator = r.item_key("mekanism:configurator");
    let _ = CONFIGURATOR.set(configurator);
    r.item_part(configurator, Configurator);
    r.register_key_mapping(
        mod_api::KeyRegistration::new(KEY, "key.keyboard.n")
            .label("key.mekanism.mode")
            .category("key.category.mekanism.main")
            .context(mod_api::KeyConflictContext::InGame),
    );
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<ModeChange>(PayloadId("mekanism:mode_change".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        let step = crate::status_overlay::Step { hand: if value.off { Hand::Off } else { Hand::Main }, back: value.back, quiet: value.quiet };
        if !crate::fluid_tank_item::change_mode(host, player, step)
            && !crate::disassembler::change_mode(host, player, step)
            && !crate::mekatool::change_mode(host, player, step)
            && !crate::weapons::change_mode(host, player, step)
            && !crate::walkie::change_mode(host, player, step)
        {
            change_mode(host, player, step);
        }
        Ok(())
    });
    let _ = MODE_CHANGE.set(token);
    let mut turnable = Vec::new();
    for id in crate::generated::HORIZONTAL_FACING {
        let key = r.block_key(id);
        r.block_part(key, Wrench);
        turnable.push((key, false));
    }
    for id in crate::generated::ALL_FACING {
        let key = r.block_key(id);
        r.block_part(key, Wrench);
        turnable.push((key, true));
    }
    let _ = TURNABLE.set(turnable);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_counts_whole_steps_and_drops_the_rest_on_a_turn() {
        assert_eq!(scroll_steps(0.0, 1.0), (1, 0.0));
        assert_eq!(scroll_steps(0.0, 0.5), (0, 0.5));
        assert_eq!(scroll_steps(0.5, 0.5), (1, 0.0));
        assert_eq!(scroll_steps(0.5, -1.0), (-1, 0.0));
        assert!(is_mode_item("mekanism:basic_fluid_tank"));
        assert!(!is_mode_item("mekanism:basic_chemical_tank"));
    }

    #[test]
    fn the_mode_key_steps_forward_and_back_and_wraps() {
        assert_eq!(adjust("configurate_items", 1), "configurate_fluids");
        assert_eq!(adjust("wrench", 1), "configurate_items");
        assert_eq!(adjust("configurate_items", -1), "wrench");
        assert_eq!(adjust("unknown", 1), "configurate_fluids");
    }

    #[test]
    fn a_wrench_turns_four_way_blocks_clockwise_and_six_way_through_all() {
        assert_eq!(rotated(Direction::North, false), Direction::East);
        assert_eq!(rotated(Direction::West, false), Direction::North);
        let mut d = Direction::North;
        let mut seen = Vec::new();
        for _ in 0..6 {
            d = rotated(d, true);
            seen.push(d);
        }
        assert_eq!(seen, [Direction::East, Direction::Down, Direction::South, Direction::West, Direction::Up, Direction::North]);
    }
}
