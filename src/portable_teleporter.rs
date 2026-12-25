//! The portable teleporter's screen (`GuiPortableTeleporter`, `PortableTeleporterContainer`):
//! using the item opens the teleporter frequencies the player may use (public ones and their
//! own private ones) to pick, name, leave or colour; the item keeps the pick. The teleport
//! button works while the status is ready, closes the screen and, after `portableTeleporterDelay`
//! (a setting, 0 as in Mekanism), sends the player to the frequency's nearest teleporter
//! (`PacketPortableTeleporterTeleport`, [`crate::teleporter::portable_jump`]). While the delay
//! runs the player sees 100 portal particles a tick around them (`ClientTickHandler`).
//!
//! Adapted: the server counts the delay (Mekanism: the client, then a packet); the status is
//! text on the screen (Mekanism: an icon with a tooltip); a teleporter linked by an item in its
//! slot (from before named frequencies) is still linked by using the item on it.

use crate::entangloporter::Key;
use crate::teleporter::{self, COLORS, Link as LINK, Status};
use mod_api::{ClientHost, Compound, Hand, Host, ItemStack, MenuReplace, PayloadCodec, PayloadId, PlayerRef, Registrar, ServerHost, Tag, Text, ToClient};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

pub const ID: &str = "mekanism:portable_teleporter";
/// Horizon's menus have at least one slot; this one stays off the screen, empty.
pub const SLOTS: usize = 1;
const W: f32 = 176.0;
const H: f32 = 172.0;
const OFF: [f32; 2] = [-10_000.0, -10_000.0];
const PANEL: crate::frequencies::Panel = crate::frequencies::Panel { at: [8.0, 14.0] };
const STATUS: [f32; 4] = [8.0, 90.0, 126.0, 29.0];
const COLOR_BUTTON: [f32; 4] = [138.0, 92.0, 18.0, 18.0];
const POWER: [f32; 4] = [160.0, 88.0, 8.0, 54.0];
/// `GuiPortableTeleporter`'s teleport button.
const TELEPORT: [f32; 4] = [42.0, 147.0, 92.0, 20.0];
const TELEPORT_BUTTON: i32 = 190;
const NEXT_COLOR: i32 = 197;
const PREVIOUS_COLOR: i32 = 198;
/// Portal particles a tick while the delay runs.
const PARTICLES: usize = 100;

/// A player's open screen.
struct Open {
    window: i32,
    hand: Hand,
    /// The list's scroll, as [`crate::frequencies`] reads it.
    nbt: Compound,
    sent: Option<Info>,
}
static OPEN: Mutex<BTreeMap<u128, Open>> = Mutex::new(BTreeMap::new());

/// A jump waiting for its delay (`TeleportData`).
struct Waiting {
    hand: Hand,
    freq: String,
    ticks: i32,
}
static WAITING: Mutex<BTreeMap<u128, Waiting>> = Mutex::new(BTreeMap::new());

/// What the screen shows.
#[derive(PayloadCodec, Clone, PartialEq)]
pub struct Info {
    energy: i32,
    /// [`Status`] as a number.
    status: i32,
    /// The named frequency's colour, or -1.
    color: i32,
    /// The item naming an item-slot frequency, else empty.
    item: String,
    /// The frequency list ([`crate::frequencies::menu_data`]).
    freq: Vec<i32>,
}

/// Tells the client its delay started: the ticks to draw particles for.
#[derive(PayloadCodec)]
pub struct Delay {
    ticks: i32,
}

static INFO_TOKEN: OnceLock<ToClient<Info>> = OnceLock::new();
static DELAY_TOKEN: OnceLock<ToClient<Delay>> = OnceLock::new();
static PORTAL: OnceLock<mod_api::ParticleKey> = OnceLock::new();
static MENU_KEY: OnceLock<mod_api::MenuKey> = OnceLock::new();
static SHOWN: Mutex<Option<Info>> = Mutex::new(None);
static PARTICLE_TICKS: AtomicU32 = AtomicU32::new(0);

/// The named frequency a link names, else none (an item-slot one).
fn named(link: &str) -> Option<Key> {
    Key::decode(link.strip_prefix("named|")?)
}

/// `FrequencyType.getFrequency(identity, player)`: whether `player` may use the linked one.
pub fn may_use(link: &str, player: u128) -> bool {
    named(link).is_none_or(|k| k.usable_by(player))
}

/// The status's order of checks (`PortableTeleporterContainer.addContainerTrackers`): `active`
/// is whether any teleporter runs on the frequency, `cost` what the nearest one costs (none
/// when creative, or when there is none to go to).
pub fn status(linked: bool, active: bool, cost: Option<i64>, energy: i64) -> Status {
    if !linked {
        Status::NoFrequency
    } else if !active {
        Status::NoDestination
    } else if cost.is_some_and(|c| energy < c) {
        Status::NeedsEnergy
    } else {
        Status::Ready
    }
}

/// The portable teleporter in `hand`.
fn held(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> Option<ItemStack> {
    let stack = host.living(player.entity())?.hand_item(&*host, hand)?;
    (stack.item().id(&*host) == ID && stack.count() == 1).then_some(stack)
}

fn link_of(stack: &ItemStack, player: u128) -> Option<String> {
    stack.get(&LINK).filter(|l| may_use(l, player) && listed(l))
}

/// Whether the named frequency of a link still exists (`FrequencyLookup.getFrequency`).
fn listed(link: &str) -> bool {
    named(link).is_none_or(|k| crate::frequencies::all(teleporter::KIND).contains(&k))
}

/// Closes `player`'s open screen (`player.closeContainer()`).
fn close(host: &mut dyn ServerHost, player: PlayerRef) {
    if let Some(menu) = player.container_menu(&*host) {
        let _ = menu.close_container(host);
    }
}

fn status_of(host: &dyn Host, player: PlayerRef, link: Option<&str>, energy: i64) -> Status {
    let Some(link) = link else { return status(false, false, None, energy) };
    let cost = teleporter::portable_target(host, player, link).map(|t| t.cost);
    status(true, !teleporter::active(host, player, link).is_empty(), cost, energy)
}

/// `ItemSecurityUtils.claimOrOpenGui`: the first use makes the item the player's; then its
/// screen opens for whoever may access it, unless it is stacked.
pub fn claim_or_open(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> Option<mod_api::InteractionResult> {
    use mod_api::InteractionResult;
    let mut stack = host.living(player.entity())?.hand_item(&*host, hand)?;
    let security = crate::security::item_security(&stack);
    if security.owner.is_none() {
        crate::security::set_item_security(&mut stack, Some(crate::personal::Security { owner: Some(player.uuid()), mode: 0 }));
        teleporter::set_held(host, player, hand, stack);
        let _ = player.tell(host, Text::translate("owner.mekanism.now_own", vec![]));
        return Some(InteractionResult::SuccessServer);
    }
    if !crate::security::can_access(host, &security, player.uuid()) {
        crate::configurator::actionbar(host, player, "{\"translate\":\"security.mekanism.no_access\",\"color\":\"red\"}");
        return Some(InteractionResult::Fail);
    }
    if stack.count() > 1 {
        return Some(InteractionResult::Pass);
    }
    open(host, player, hand)?;
    crate::security_tab::send_item_info(host, player.uuid(), &security);
    Some(InteractionResult::SuccessServer)
}

/// A click on the security tab: the owner steps the held item's mode.
pub fn cycle_security(host: &mut dyn ServerHost, uuid: u128, back: bool) -> Option<()> {
    let hand = OPEN.lock().unwrap().get(&uuid).map(|o| o.hand)?;
    let player = host.player(uuid)?;
    let mut stack = held(host, player, hand)?;
    let mut security = crate::security::item_security(&stack);
    if security.owner != Some(uuid) {
        return None;
    }
    security.mode = crate::security_tab::step_mode(security.mode, back);
    crate::security::set_item_security(&mut stack, Some(security));
    teleporter::set_held(host, player, hand, stack);
    crate::security_tab::send_item_info(host, uuid, &security);
    Some(())
}

/// Opens the screen for the item in `hand`.
pub fn open(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> Option<()> {
    let key = match MENU_KEY.get() {
        Some(k) => *k,
        None => {
            let k = host.menu_keys().into_iter().find(|k| k.id(&*host) == ID)?;
            *MENU_KEY.get_or_init(|| k)
        }
    };
    let title = Text::translate("item.mekanism.portable_teleporter", vec![]);
    let window = player.open_mod_menu(host, key, title, Vec::new(), None, MenuReplace::CloseFirst).ok()??;
    OPEN.lock().unwrap().insert(player.uuid(), Open { window, hand, nbt: Compound::new(), sent: None });
    send(host, player.uuid());
    Some(())
}

/// Sends the open screen's data when it changed; closes it when the item left the hand.
fn send(host: &mut dyn ServerHost, uuid: u128) {
    let Some((hand, mut nbt)) = OPEN.lock().unwrap().get(&uuid).map(|o| (o.hand, o.nbt.clone())) else { return };
    let Some(player) = host.player(uuid) else {
        OPEN.lock().unwrap().remove(&uuid);
        return;
    };
    let Some(stack) = held(host, player, hand) else {
        close(host, player);
        OPEN.lock().unwrap().remove(&uuid);
        return;
    };
    let link = link_of(&stack, uuid);
    let energy = crate::energy_items::stored(&stack).unwrap_or(0);
    let key = link.as_deref().and_then(named);
    if let Some(k) = &key {
        nbt.insert("frequency".into(), Tag::String(k.encode().as_str().into()));
    }
    let item = match (&key, &link) {
        (None, Some(l)) => l.split('|').next().unwrap_or_default().to_owned(),
        _ => String::new(),
    };
    let info = Info {
        energy: energy as i32,
        status: status_of(&*host, player, link.as_deref(), energy) as i32,
        color: key.as_ref().map_or(-1, |k| teleporter::color_of(k) as i32),
        item,
        freq: crate::frequencies::menu_data(teleporter::KIND, &nbt, uuid, &|p| crate::frequencies::player_name(&*host, p)),
    };
    {
        let mut all = OPEN.lock().unwrap();
        let Some(o) = all.get_mut(&uuid) else { return };
        if o.sent.as_ref() == Some(&info) {
            return;
        }
        o.sent = Some(info.clone());
    }
    if let Some(token) = INFO_TOKEN.get() {
        let _ = token.send(host, player, &info);
    }
}

/// Links the item in the hand of the open screen (none: leaves the frequency).
fn set_link(host: &mut dyn ServerHost, uuid: u128, link: Option<String>) {
    let Some(hand) = OPEN.lock().unwrap().get(&uuid).map(|o| o.hand) else { return };
    let Some(player) = host.player(uuid) else { return };
    let Some(mut stack) = held(host, player, hand) else { return };
    match link {
        Some(l) => {
            let _ = stack.set(&LINK, l);
        }
        None => stack.remove(&LINK),
    }
    teleporter::set_held(host, player, hand, stack);
    send(host, uuid);
}

/// A frequency typed into the screen: made if new, and the item's.
pub fn set_frequency(host: &mut dyn ServerHost, player: u128, _: [i32; 3], text: &str) {
    if !OPEN.lock().unwrap().contains_key(&player) {
        return;
    }
    let Some(key) = crate::frequencies::parse(text, player) else { return };
    crate::frequencies::add(teleporter::KIND, &key, player);
    set_link(host, player, Some(crate::frequencies::link(&key)));
}

/// The teleport button (`ClientTickHandler.portableTeleport`): closes the screen, then jumps at
/// once or after the delay.
fn press_teleport(host: &mut dyn ServerHost, uuid: u128) -> Option<()> {
    let hand = OPEN.lock().unwrap().get(&uuid).map(|o| o.hand)?;
    let player = host.player(uuid)?;
    let stack = held(host, player, hand)?;
    let freq = link_of(&stack, uuid)?;
    let energy = crate::energy_items::stored(&stack).unwrap_or(0);
    if status_of(&*host, player, Some(&freq), energy) != Status::Ready {
        return None;
    }
    close(host, player);
    OPEN.lock().unwrap().remove(&uuid);
    let ticks = crate::server_config::get().portable_teleporter_delay;
    if ticks <= 0 {
        return jump(host, uuid, hand, &freq);
    }
    WAITING.lock().unwrap().insert(uuid, Waiting { hand, freq, ticks });
    if let Some(token) = DELAY_TOKEN.get() {
        let _ = token.send(host, player, &Delay { ticks });
    }
    Some(())
}

/// `PacketPortableTeleporterTeleport.handle`: the item must still be in the hand.
fn jump(host: &mut dyn ServerHost, uuid: u128, hand: Hand, freq: &str) -> Option<()> {
    let player = host.player(uuid)?;
    let stack = held(host, player, hand)?;
    if !may_use(freq, uuid) || !listed(freq) {
        return None;
    }
    teleporter::portable_jump(host, player, hand, &stack, freq)
}

/// Counts the waiting jumps down one tick; those due.
fn due(waiting: &mut BTreeMap<u128, Waiting>) -> Vec<(u128, Waiting)> {
    for w in waiting.values_mut() {
        w.ticks -= 1;
    }
    let done: Vec<u128> = waiting.iter().filter(|(_, w)| w.ticks <= 0).map(|(u, _)| *u).collect();
    done.into_iter().filter_map(|u| waiting.remove(&u).map(|w| (u, w))).collect()
}

/// Every server tick: the jumps whose delay ended; every fifth, the open screens' data.
pub fn tick(host: &mut dyn ServerHost) {
    let ready = due(&mut WAITING.lock().unwrap());
    for (uuid, w) in ready {
        let _ = jump(host, uuid, w.hand, &w.freq);
    }
    static TICKS: AtomicU32 = AtomicU32::new(0);
    if TICKS.fetch_add(1, Ordering::Relaxed).is_multiple_of(5) {
        let open: Vec<u128> = OPEN.lock().unwrap().keys().copied().collect();
        for uuid in open {
            send(host, uuid);
        }
    }
}

pub fn closed(event: &mod_api::MenuClosedEvent) {
    let mut all = OPEN.lock().unwrap();
    if all.get(&event.uuid).is_some_and(|o| o.window == event.window) {
        all.remove(&event.uuid);
    }
}

/// Where a portal particle starts (`ClientTickHandler`), from three randoms in 0..1.
fn particle_at(player: [f64; 3], r: [f64; 3]) -> [f64; 3] {
    [player[0] + r[0] - 0.5, player[1] + r[1] * 2.0 - 2.0, player[2] + r[2] - 0.5]
}

/// The portal particles around the local player while their delay runs.
pub fn client_tick(host: &mut dyn ClientHost) {
    let Some(player) = host.local_player() else {
        PARTICLE_TICKS.store(0, Ordering::Relaxed);
        return;
    };
    let left = PARTICLE_TICKS.load(Ordering::Relaxed);
    if left == 0 || host.is_paused() {
        return;
    }
    PARTICLE_TICKS.store(left - 1, Ordering::Relaxed);
    let (Some(key), Some(at)) = (PORTAL.get(), player.entity().position(&*host)) else { return };
    let options = mod_api::ParticleOptions::simple(*key);
    for _ in 0..PARTICLES {
        let r = std::array::from_fn(|_| crate::gear::fx_random());
        let _ = host.add_particle(&options, particle_at(at, r), [0.0, 1.0, 0.0]);
    }
}

struct Screen;

#[mod_api::horizon_part]
impl mod_api::MenuPart for Screen {
    /// The hidden slot takes nothing (a shift-click would put a stack there).
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main {
            event.may_place = false;
        }
    }

    /// No inventory on the screen (`IEmptyContainer`).
    fn menu_screen(&self, _: &dyn ClientHost, _: &mut mod_api::MenuScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen { width: W, height: H, slots: crate::machine::screen_slots(vec![Some(OFF); SLOTS]), inventory_x: OFF[0], inventory_y: OFF[1], own_background: true, own_labels: true, ..Default::default() })
    }

    fn menu_screen_click(&self, _: &dyn ClientHost, event: &mut mod_api::MenuScreenClickEvent<'_>) -> Option<i32> {
        let shown = SHOWN.lock().unwrap().clone();
        let info = shown?;
        if crate::mb_screen::inside(event.at, TELEPORT) {
            return (info.status == Status::Ready as i32).then_some(TELEPORT_BUTTON);
        }
        if crate::mb_screen::inside(event.at, COLOR_BUTTON) {
            return (info.color >= 0).then_some(if event.right { PREVIOUS_COLOR } else { NEXT_COLOR });
        }
        PANEL.click(ID, event.at, &info.freq)
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenTooltipEvent<'_>) {
        if crate::mb_screen::inside(event.at, COLOR_BUTTON) {
            let color = SHOWN.lock().unwrap().as_ref().map_or(-1, |i| i.color);
            let key = match usize::try_from(color).ok().and_then(|c| COLORS.get(c)) {
                Some((name, _)) => format!("color.mekanism.{name}"),
                None => "gui.mekanism.none".to_owned(),
            };
            event.lines.push(crate::mb_screen::tr(host, &key, &[]));
        } else if let Some(tip) = crate::gui::tip_at(event.at) {
            event.lines.extend(crate::gui::tip_lines(host, &tip));
        }
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        crate::gui::background(&mut *event.draw, event.origin, [W, H], &[], |_| crate::gui::SlotKind::Normal, OFF);
        let draw = &mut *event.draw;
        crate::text_input::attach(ID, [0, 0, 0], 16, crate::frequencies::valid_char);
        crate::gui::title(draw, event.origin, &crate::mb_screen::tr(host, "item.mekanism.portable_teleporter", &[]), [0.0, W], 4.0);
        let shown = SHOWN.lock().unwrap().clone();
        let Some(info) = shown else { return };
        PANEL.draw(host, draw, event.origin, ID, &info.freq);
        let name = if info.item.is_empty() { crate::frequencies::current_line(host, &info.freq) } else { info.item.clone() };
        let mut lines = vec![name, crate::mb_screen::tr(host, teleporter::status_key(info.status), &[])];
        if info.item.is_empty() {
            lines.push(crate::frequencies::owner_line(host, &info.freq));
        }
        crate::mb_screen::inner_screen(draw, at(STATUS), &lines, 0.8);
        let ready = info.status == Status::Ready as i32;
        if !ready {
            draw.fill([ox + STATUS[0] + 1.0, oy + STATUS[1] + 12.0, 2.0, 8.0], 0xFF_FF_55_55);
        }
        crate::mb_screen::button(draw, at(COLOR_BUTTON), "", info.color >= 0, 0xFF_40_40_40);
        if let Some(&(_, rgb)) = usize::try_from(info.color).ok().and_then(|c| COLORS.get(c)) {
            let b = at(COLOR_BUTTON);
            draw.fill([b[0] + 3.0, b[1] + 3.0, b[2] - 6.0, b[3] - 6.0], 0xFF00_0000 | rgb);
        }
        let capacity = crate::config::gear::PORTABLE_TELEPORTER_MAX_ENERGY.get().max(1);
        crate::gui::power_bar(draw, at(POWER), info.energy as f32 / capacity as f32);
        crate::gui::retip(crate::gui::Tip::Energy(info.energy.max(0) as u64, capacity as u64));
        crate::mb_screen::button(draw, at(TELEPORT), &crate::mb_screen::tr(host, "button.mekanism.teleport", &[]), ready, 0xFF_40_40_40);
    }

    fn menu_button_click(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonClickEvent<'_>) {
        let (uuid, id) = (event.context.player, event.context.id);
        if id == TELEPORT_BUTTON {
            let _ = press_teleport(host, uuid);
            return;
        }
        let Some((hand, mut nbt)) = OPEN.lock().unwrap().get(&uuid).map(|o| (o.hand, o.nbt.clone())) else { return };
        let Some(player) = host.player(uuid) else { return };
        let Some(stack) = held(host, player, hand) else { return };
        let key = link_of(&stack, uuid).as_deref().and_then(named);
        if matches!(id, NEXT_COLOR | PREVIOUS_COLOR) {
            if let Some(k) = &key {
                teleporter::set_color(k, teleporter::step_color(teleporter::color_of(k), id == NEXT_COLOR));
                send(host, uuid);
            }
            return;
        }
        if id == 199 {
            set_link(host, uuid, None);
            return;
        }
        // The list opens on the item's frequency's mode.
        if let Some(k) = &key {
            nbt.insert("frequency".into(), Tag::String(k.encode().as_str().into()));
        }
        if crate::frequencies::press(teleporter::KIND, &mut nbt, id, uuid, uuid) {
            // The pick goes to the item; the scroll stays with the open screen.
            let picked = crate::frequencies::of(&nbt);
            nbt.remove(&"frequency".into());
            if let Some(o) = OPEN.lock().unwrap().get_mut(&uuid) {
                o.nbt = nbt;
            }
            if picked == key {
                send(host, uuid);
            } else {
                set_link(host, uuid, picked.map(|k| crate::frequencies::link(&k)));
            }
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    r.menu_part(ID, Screen);
    let _ = PORTAL.set(r.particle_key("minecraft:portal"));
    let info = r.payload_handlers().registrar("1").play_to_client_typed::<Info>(PayloadId("mekanism:portable_teleporter_info".into()), |info, _| {
        *SHOWN.lock().unwrap() = Some(info);
        Ok(())
    });
    let _ = INFO_TOKEN.set(info);
    let delay = r.payload_handlers().registrar("1").play_to_client_typed::<Delay>(PayloadId("mekanism:portable_teleporter_delay".into()), |delay, _| {
        PARTICLE_TICKS.store(delay.ticks.max(0) as u32, Ordering::Relaxed);
        Ok(())
    });
    let _ = DELAY_TOKEN.set(delay);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_checks_frequency_then_destination_then_energy() {
        assert_eq!(status(false, true, Some(1), 0), Status::NoFrequency);
        assert_eq!(status(true, false, None, 1_000), Status::NoDestination);
        assert_eq!(status(true, true, Some(101), 100), Status::NeedsEnergy);
        assert_eq!(status(true, true, Some(100), 100), Status::Ready);
        // Creative: no cost.
        assert_eq!(status(true, true, None, 0), Status::Ready);
    }

    #[test]
    fn only_the_owner_uses_a_private_frequency() {
        let link = |owner| crate::frequencies::link(&Key { owner, trusted: false, name: "home".into() });
        assert!(may_use(&link(None), 7));
        assert!(may_use(&link(Some(7)), 7));
        assert!(!may_use(&link(Some(8)), 7));
        assert!(may_use("minecraft:stick|", 7));
    }

    #[test]
    fn a_jump_waits_out_its_delay() {
        let mut w = BTreeMap::from([(1, Waiting { hand: Hand::Main, freq: "a".into(), ticks: 2 }), (2, Waiting { hand: Hand::Off, freq: "b".into(), ticks: 1 })]);
        let first = due(&mut w);
        assert_eq!(first.iter().map(|(u, _)| *u).collect::<Vec<_>>(), [2]);
        assert_eq!(due(&mut w).len(), 1);
        assert!(w.is_empty() && due(&mut w).is_empty());
    }

    #[test]
    fn particles_start_around_the_players_feet() {
        assert_eq!(particle_at([10.0, 64.0, -3.0], [0.0; 3]), [9.5, 62.0, -3.5]);
        assert_eq!(particle_at([10.0, 64.0, -3.0], [1.0; 3]), [10.5, 64.0, -2.5]);
    }

    #[test]
    fn the_screens_parts_do_not_overlap() {
        let parts = [[8.0, 14.0, 160.0, 70.0], STATUS, COLOR_BUTTON, POWER, TELEPORT];
        for (i, a) in parts.iter().enumerate() {
            assert!(a[0] + a[2] <= W && a[1] + a[3] <= H);
            for b in &parts[i + 1..] {
                assert!(a[0] + a[2] <= b[0] || b[0] + b[2] <= a[0] || a[1] + a[3] <= b[1] || b[1] + b[3] <= a[1], "{a:?} {b:?}");
            }
        }
    }
}
