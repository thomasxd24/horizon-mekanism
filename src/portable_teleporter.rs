//! The portable teleporter's screen (`GuiPortableTeleporter`, `PortableTeleporterContainer`):
//! using the item opens the teleporter frequencies ([`crate::freq_select`]); the item keeps the
//! pick. The teleport button works while the status is ready and closes the screen. The client
//! then counts `portableTeleporterDelay` (a setting, 0 as in Mekanism) down with 100 portal
//! particles a tick around the player (`ClientTickHandler.portableTeleport`), and asks the server
//! for the jump to the frequency's nearest teleporter (`PacketPortableTeleporterTeleport`,
//! [`crate::teleporter::portable_jump`]).

use crate::entangloporter::Key;
use crate::teleporter::{self, Link as LINK, Status};
use mod_api::{ClientHost, Hand, Host, ItemStack, MenuReplace, PayloadCodec, PayloadId, PlayerRef, Registrar, ServerHost, Text, ToClient, ToServer};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

pub const ID: &str = "mekanism:portable_teleporter";
/// Horizon's menus have at least one slot; this one stays off the screen, empty.
pub const SLOTS: usize = 1;
const W: f32 = 176.0;
const H: f32 = 172.0;
const OFF: [f32; 2] = [-10_000.0, -10_000.0];
const SELECTOR: crate::freq_select::Selector = crate::freq_select::Selector { menu: ID, y: 14.0, color: true, size: [W, H] };
const POWER: [f32; 4] = [158.0, 26.0, 6.0, 54.0];
/// `GuiPortableTeleporter`'s teleport button.
const TELEPORT: [f32; 4] = [42.0, 147.0, 92.0, 20.0];
const TELEPORT_BUTTON: i32 = 190;
/// Portal particles a tick while the delay runs.
const PARTICLES: usize = 100;

/// A player's open screen.
struct Open {
    window: i32,
    hand: Hand,
    sent: Option<Info>,
}
static OPEN: Mutex<BTreeMap<u128, Open>> = Mutex::new(BTreeMap::new());

/// What the screen shows.
#[derive(PayloadCodec, Clone, PartialEq)]
pub struct Info {
    energy: i32,
    /// [`Status`] as a number.
    status: i32,
    /// The hand holding it, 0 the main one.
    hand: i32,
    /// The ticks a jump waits.
    delay: i32,
}

/// `PacketPortableTeleporterTeleport`.
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Teleport {
    hand: i32,
    /// [`Key::encode`].
    key: String,
}

/// A jump the client counts down to (`TeleportData`).
struct Waiting {
    ticks: i32,
    teleport: Teleport,
}
static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);

static INFO_TOKEN: OnceLock<ToClient<Info>> = OnceLock::new();
static TELEPORT_TOKEN: OnceLock<ToServer<Teleport>> = OnceLock::new();
static PORTAL: OnceLock<mod_api::ParticleKey> = OnceLock::new();
static MENU_KEY: OnceLock<mod_api::MenuKey> = OnceLock::new();
static SHOWN: Mutex<Option<Info>> = Mutex::new(None);

/// The frequency a link names.
fn named(link: &str) -> Option<Key> {
    crate::frequencies::of_link(link)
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

/// The frequency of `stack` (`FrequencyType.getFrequency(identity, player)`): one that exists and
/// `player` may use.
fn key_of(stack: &ItemStack, player: u128) -> Option<Key> {
    named(&stack.get(&LINK)?).filter(|k| k.usable_by(player) && crate::frequencies::all(teleporter::KIND).contains(k))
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
    claim_or(host, player, hand, |host, security| {
        open(host, player, hand)?;
        crate::security_tab::send_item_info(host, player.uuid(), security);
        Some(())
    })
}

/// `ItemSecurityUtils.claimOrOpenGui`: the first use makes the item in `hand` the player's; then
/// it opens for those its security lets in.
pub fn claim_or(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand, open: impl FnOnce(&mut dyn ServerHost, &crate::personal::Security) -> Option<()>) -> Option<mod_api::InteractionResult> {
    use mod_api::InteractionResult;
    let mut stack = host.living(player.entity())?.hand_item(&*host, hand)?;
    let security = crate::security::item_security(&stack);
    if security.owner.is_none() {
        crate::security::set_item_security(&mut stack, Some(crate::personal::Security { owner: Some(player.uuid()), mode: 0 }));
        teleporter::set_held(host, player, hand, stack);
        let _ = player.tell(host, crate::readers::log_format("#CFCFCF", "owner.mekanism.now_own"));
        return Some(InteractionResult::SuccessServer);
    }
    if !crate::security::can_access(host, &security, player.uuid()) {
        // `SecurityUtils.displayNoAccess`.
        let _ = player.tell(host, crate::readers::log_format("#FF383C", "security.mekanism.no_access"));
        return Some(InteractionResult::Fail);
    }
    if stack.count() > 1 {
        return Some(InteractionResult::Pass);
    }
    open(host, &security)?;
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
    OPEN.lock().unwrap().insert(player.uuid(), Open { window, hand, sent: None });
    send(host, player.uuid());
    crate::freq_select::opened(host, player.uuid(), ID, teleporter::KIND, crate::freq_select::Target::Item, window);
    Some(())
}

/// The frequency of the teleporter whose screen `player` has open.
pub fn picked(host: &mut dyn ServerHost, uuid: u128) -> Option<Key> {
    let hand = OPEN.lock().unwrap().get(&uuid).map(|o| o.hand)?;
    let player = host.player(uuid)?;
    key_of(&held(host, player, hand)?, uuid)
}

/// `key` picked on the screen: the item's.
pub fn pick(host: &mut dyn ServerHost, uuid: u128, key: &Key) {
    let Some(hand) = OPEN.lock().unwrap().get(&uuid).map(|o| o.hand) else { return };
    let Some(player) = host.player(uuid) else { return };
    let Some(mut stack) = held(host, player, hand) else { return };
    if stack.set(&LINK, crate::frequencies::link(key)).is_ok() {
        teleporter::set_held(host, player, hand, stack);
        send(host, uuid);
    }
}

/// Sends the open screen's data when it changed; closes it when the item left the hand.
fn send(host: &mut dyn ServerHost, uuid: u128) {
    let Some(hand) = OPEN.lock().unwrap().get(&uuid).map(|o| o.hand) else { return };
    let Some(player) = host.player(uuid) else {
        OPEN.lock().unwrap().remove(&uuid);
        return;
    };
    let Some(stack) = held(host, player, hand) else {
        close(host, player);
        OPEN.lock().unwrap().remove(&uuid);
        return;
    };
    let link = key_of(&stack, uuid).map(|k| crate::frequencies::link(&k));
    let energy = crate::energy_items::stored(&stack).unwrap_or(0);
    let info = Info {
        energy: energy as i32,
        status: status_of(&*host, player, link.as_deref(), energy) as i32,
        hand: i32::from(hand == Hand::Off),
        delay: crate::server_config::get().portable_teleporter_delay,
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

/// `PacketPortableTeleporterTeleport.handle`: the item must be in the hand, alone, and the
/// player allowed to use it and the frequency.
fn received(host: &mut dyn ServerHost, uuid: u128, t: &Teleport) -> Option<()> {
    let player = host.player(uuid)?;
    let hand = if t.hand == 0 { Hand::Main } else { Hand::Off };
    let stack = held(host, player, hand)?;
    if !crate::security::can_access(host, &crate::security::item_security(&stack), uuid) {
        return None;
    }
    let key = Key::decode(&t.key).filter(|k| k.usable_by(uuid) && crate::frequencies::all(teleporter::KIND).contains(k))?;
    teleporter::portable_jump(host, player, hand, &stack, &crate::frequencies::link(&key))?;
    close(host, player);
    Some(())
}

/// Every fifth server tick: the open screens' data.
pub fn tick(host: &mut dyn ServerHost) {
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

/// `ClientTickHandler.onTick`: the portal particles around the player while their jump waits, and
/// the jump once its time has come.
pub fn client_tick(host: &mut dyn ClientHost) {
    let Some(player) = host.local_player() else {
        *WAITING.lock().unwrap() = None;
        return;
    };
    if host.is_paused() {
        return;
    }
    let (particles, due) = step(&mut WAITING.lock().unwrap());
    if particles && let (Some(key), Some(at)) = (PORTAL.get(), player.entity().position(&*host)) {
        let options = mod_api::ParticleOptions::simple(*key);
        for _ in 0..PARTICLES {
            let r = std::array::from_fn(|_| crate::gear::fx_random());
            let _ = host.add_particle(&options, particle_at(at, r), [0.0, 1.0, 0.0]);
        }
    }
    if let (Some(teleport), Some(token)) = (due, TELEPORT_TOKEN.get()) {
        let _ = token.send(host, &teleport);
    }
}

/// A tick of the waiting jump: whether it shows particles, and the jump when it is due. One
/// without a delay goes at once.
fn step(waiting: &mut Option<Waiting>) -> (bool, Option<Teleport>) {
    let Some(w) = waiting else { return (false, None) };
    let particles = w.ticks > 0;
    w.ticks -= 1;
    let due = w.ticks <= 0;
    (particles, if due { waiting.take().map(|w| w.teleport) } else { None })
}

struct Screen;

/// The colour of a status's text (`TeleporterStatus`): errors dark red. The ready one gives its
/// green to `translate`, which only takes it as an argument, so it stays white.
fn status_color(status: i32) -> Option<u32> {
    (status != Status::Ready as i32).then_some(0xC9_07_1F)
}

/// `GuiTeleporterStatus.updateTooltip`, over the screen.
pub fn status_tip(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderForegroundEvent<'_>) {
    let mouse = event.screen.mouse;
    let at = [mouse[0] - event.screen.rect[0], mouse[1] - event.screen.rect[1]];
    if event.screen.menu != Some(ID) || !crate::mb_screen::inside(at, teleporter::STATUS) {
        return;
    }
    let status = SHOWN.lock().unwrap().as_ref().map_or(Status::NoFrequency as i32, |i| i.status);
    let text = Text::literal(crate::mb_screen::tr(host, teleporter::status_key(status), &[]));
    let text = match status_color(status) {
        Some(rgb) => crate::tooltips::styled(text, rgb),
        None => text,
    };
    let _ = event.draw.gui_tooltip(&[text], mouse);
}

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

    /// The teleport button (`ClientTickHandler.portableTeleport`): the server closes the screen, the
    /// client counts the delay.
    fn menu_screen_click(&self, _: &dyn ClientHost, event: &mut mod_api::MenuScreenClickEvent<'_>) -> Option<i32> {
        let info = SHOWN.lock().unwrap().clone()?;
        if event.right || !crate::mb_screen::inside(event.at, TELEPORT) || info.status != Status::Ready as i32 {
            return None;
        }
        let key = crate::freq_select::current(ID)?;
        *WAITING.lock().unwrap() = Some(Waiting { ticks: info.delay, teleport: Teleport { hand: info.hand, key } });
        Some(TELEPORT_BUTTON)
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenTooltipEvent<'_>) {
        SELECTOR.tooltip(host, event.at, event.lines);
        // The status has its colour, which these lines can't: [`status_tip`].
        if !crate::mb_screen::inside(event.at, teleporter::STATUS)
            && let Some(tip) = crate::gui::tip_at(event.at)
        {
            event.lines.extend(crate::gui::tip_lines(host, &tip));
        }
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        crate::gui::background(&mut *event.draw, event.origin, [W, H], &[], |_| crate::gui::SlotKind::Normal, OFF);
        let draw = &mut *event.draw;
        crate::gui::title(draw, event.origin, &crate::mb_screen::tr(host, "item.mekanism.portable_teleporter", &[]), [24.0, W], 4.0);
        SELECTOR.draw(host, draw, event.origin);
        let info = SHOWN.lock().unwrap().clone().unwrap_or(Info { energy: 0, status: Status::NoFrequency as i32, hand: 0, delay: 0 });
        teleporter::draw_status(draw, event.origin, info.status);
        let capacity = crate::config::gear::PORTABLE_TELEPORTER_MAX_ENERGY.get().max(1);
        let level = info.energy as f32 / capacity as f32;
        crate::gui::power_bar(draw, at(POWER), level);
        crate::gui::retip(crate::gui::Tip::Stored(info.energy.max(0) as u64));
        if info.status == Status::NeedsEnergy as i32 {
            crate::gui::bar_warning(draw, at(POWER), level);
        }
        let label = crate::mb_screen::tr(host, "button.mekanism.teleport", &[]);
        crate::miner_config::text_button(draw, at(TELEPORT), &label, info.status == Status::Ready as i32);
    }

    fn menu_button_click(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonClickEvent<'_>) {
        if event.context.id == TELEPORT_BUTTON
            && let Some(player) = host.player(event.context.player)
        {
            close(host, player);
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
    let teleport = r.payload_handlers().registrar("1").play_to_server_typed::<Teleport>(PayloadId("mekanism:portable_teleporter_teleport".into()), |value, cx| {
        let uuid = cx.player().map_err(|e| format!("{e:?}"))?.uuid();
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        let _ = received(host, uuid, &value);
        Ok(())
    });
    let _ = TELEPORT_TOKEN.set(teleport);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_errors_are_coloured() {
        assert_eq!(status_color(Status::Ready as i32), None);
        for s in [Status::NoFrequency, Status::NoDestination, Status::NeedsEnergy] {
            assert_eq!(status_color(s as i32), Some(0xC9_07_1F));
        }
    }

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
    fn a_jump_waits_out_its_delay() {
        let jump = |ticks| Some(Waiting { ticks, teleport: Teleport { hand: 1, key: "public:base".into() } });
        let mut now = jump(0);
        let (particles, due) = step(&mut now);
        assert!(!particles && due.is_some_and(|t| t.hand == 1 && t.key == "public:base") && now.is_none());
        let mut later = jump(2);
        assert_eq!(step(&mut later), (true, None));
        assert!(matches!(step(&mut later), (true, Some(_))) && step(&mut later) == (false, None));
    }

    #[test]
    fn particles_start_around_the_players_feet() {
        assert_eq!(particle_at([10.0, 64.0, -3.0], [0.0; 3]), [9.5, 62.0, -3.5]);
        assert_eq!(particle_at([10.0, 64.0, -3.0], [1.0; 3]), [10.5, 64.0, -2.5]);
    }

    #[test]
    fn the_screens_parts_do_not_overlap() {
        let parts = [[27.0, 14.0, 122.0, 131.0], teleporter::STATUS, POWER, TELEPORT];
        for (i, a) in parts.iter().enumerate() {
            assert!(a[0] + a[2] <= W && a[1] + a[3] <= H);
            for b in &parts[i + 1..] {
                assert!(a[0] + a[2] <= b[0] || b[0] + b[2] <= a[0] || a[1] + a[3] <= b[1] || b[1] + b[3] <= a[1], "{a:?} {b:?}");
            }
        }
    }
}
