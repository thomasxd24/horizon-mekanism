//! Security on every machine (`ISecurityTile`, `GuiSecurityTab`): a machine placed by a player is
//! theirs; its screen opens for its owner, for everyone while public, for the owner's trusted
//! players while trusted, and for operators. The owner's security desk can override every mode
//! (`security.rs`). A tab on the screen's right edge shows the mode and the owner; the owner
//! clicks it to step public → private → trusted.
//!
//! The screen learns the mode from a small payload sent when the menu opens (the machines' own
//! menu data stays theirs), and the click goes back as another payload with the block's
//! position.
//!
//! The configurator, configuration card, installers and cardboard box ask [`may_use`]. A machine
//! without an owner is open to all, as in Mekanism; its multiblocks have no security at all
//! (`MekanismBlockTypes`: no `Attributes.SECURITY`).
//!
//! Breaking (`BlockMekanism.getDestroyProgress`): a player who may not access a secured block
//! digs it at speed 0, on the server and on their own client. Clients learn each block's owner
//! and mode from its update tag ([`SecurityTag`], [`tag_into`]) and the owners' frequencies
//! (override, trusted list) from a payload sent at login and on every desk change, so the
//! client never predicts a break the server refuses.

use crate::entity_data::EntityData;
use crate::personal::{Security, MODES};
use crate::security::Frequency;
use mod_api::{BlockEntityTypeKey, ClientHost, Compound, Flow, HostSide, PayloadCodec, PayloadId, Registrar, ServerHost, ToClient, ToServer};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// What the open screen's tab shows.
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Info {
    pos: Vec<i32>,
    mode: i32,
    owner: String,
    mine: bool,
}

/// A click on the tab: step the mode of the machine at `pos`, backwards on a right click.
#[derive(PayloadCodec)]
pub struct Cycle {
    pos: Vec<i32>,
    back: bool,
}

/// Every owner's frequency, for clients: `modes[i]` is the mode plus 4 while overridden, and
/// `trusted` holds `"<owner>:<player>"` pairs (hex uuids).
#[derive(PayloadCodec, Clone, Debug, Default, PartialEq)]
pub struct Frequencies {
    owners: Vec<String>,
    modes: Vec<i32>,
    trusted: Vec<String>,
    /// The server lets this player into every secured block.
    open: bool,
    /// Protection is off on the server (`allowProtection`): tooltips show everything public.
    unprotected: bool,
}

static INFO_TOKEN: OnceLock<ToClient<Info>> = OnceLock::new();
static FREQ_TOKEN: OnceLock<ToClient<Frequencies>> = OnceLock::new();
/// The frequencies the server last sent (client side).
static CLIENT_FREQUENCIES: Mutex<Option<(bool, HashMap<u128, Frequency>)>> = Mutex::new(None);
/// Block entity types whose blocks are secured, given [`SecurityTag`] once every other Part is on.
static SECURED: Mutex<Vec<BlockEntityTypeKey>> = Mutex::new(Vec::new());
static CYCLE_TOKEN: OnceLock<ToServer<Cycle>> = OnceLock::new();
/// The open screen's security (client side).
static SHOWN: Mutex<Option<Info>> = Mutex::new(None);
/// A click waiting for the next client tick to go to the server.
static PENDING: Mutex<Option<(Vec<i32>, bool)>> = Mutex::new(None);

/// The tab, from the screen panel's top right corner (below the side and frequency tabs).
pub const TAB: [f32; 4] = [0.0, 62.0, 26.0, 26.0];
/// Where `GuiSecurityTab` sits on a configurable machine's screen (`GuiMekanismTile`: right
/// edge, y 34, under the upgrade tab).
pub const MACHINE_TAB_Y: f32 = 34.0;

thread_local! {
    /// A machine screen drew this frame and wants Mekanism's place for the tab.
    static MACHINE_FRAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The tab's y the last frame drew it at (what a click finds).
    static DRAWN_Y: std::cell::Cell<f32> = const { std::cell::Cell::new(TAB[1]) };
}

/// Block entity type `kind` holds a secured block: its update tag carries the security.
pub fn secured(kind: &BlockEntityTypeKey) {
    SECURED.lock().unwrap().push(*kind);
}

/// Copies the owner and mode of a block entity's saved data `nbt` into its update tag `tag`.
pub fn tag_into(nbt: &Compound, tag: &mut Compound) {
    for key in ["owner", "security"] {
        if let Some(v) = nbt.get(&key.into()) {
            tag.insert(key.into(), v.clone());
        }
    }
    crate::upgrade_install::tag_into(nbt, tag);
}

/// [`tag_into`] for a Part's update tag that may be `None`.
pub fn with_security(nbt: &Compound, tag: Option<Compound>) -> Option<Compound> {
    // A QIO block's colour, for its tint (`qio_select::BlockTint`).
    let tag = match nbt.get(&crate::qio_select::BLOCK_COLOR.into()) {
        Some(c) => {
            let mut tag = tag.unwrap_or_default();
            tag.insert(crate::qio_select::BLOCK_COLOR.into(), c.clone());
            Some(tag)
        }
        None => tag,
    };
    let tag = match nbt.get(&crate::radiation::MOTES.into()) {
        Some(n) => {
            let mut tag = tag.unwrap_or_default();
            tag.insert(crate::radiation::MOTES.into(), n.clone());
            Some(tag)
        }
        None => tag,
    };
    if !nbt.contains_key(&"owner".into()) && !nbt.contains_key(&crate::upgrade_install::KEY.into()) {
        return tag;
    }
    let mut tag = tag.unwrap_or_default();
    tag_into(nbt, &mut tag);
    Some(tag)
}

/// The update tag of a secured block entity no other Part answers for.
struct SecurityTag;

#[mod_api::horizon_part]
impl mod_api::BlockPart for SecurityTag {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for SecurityTag {
    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        with_security(&event.entity.nbt, None)
    }
}

/// Attaches [`SecurityTag`] to the secured types, after their own Parts (the first Part with
/// an update tag wins, and those that have one add the security themselves).
pub fn attach_tags(r: &mut dyn Registrar) {
    let kinds = std::mem::take(&mut *SECURED.lock().unwrap());
    for kind in kinds {
        let _ = r.block_entity_part(&kind, SecurityTag);
    }
}

fn encode_frequencies(all: &[(u128, Frequency)]) -> Frequencies {
    let mut out = Frequencies::default();
    for (owner, f) in all {
        out.owners.push(format!("{owner:032x}"));
        out.modes.push(f.mode as i32 + if f.overridden { 4 } else { 0 });
        out.trusted.extend(f.trusted.iter().map(|(id, _)| format!("{owner:032x}:{id:032x}")));
    }
    out
}

fn decode_frequencies(p: &Frequencies) -> HashMap<u128, Frequency> {
    let hex = |s: &str| u128::from_str_radix(s, 16).ok();
    let mut map: HashMap<u128, Frequency> = p
        .owners
        .iter()
        .zip(&p.modes)
        .filter_map(|(o, m)| Some((hex(o)?, Frequency { mode: (m & 3).clamp(0, 2) as usize, overridden: m & 4 != 0, trusted: Vec::new() })))
        .collect();
    for pair in &p.trusted {
        if let Some((o, t)) = pair.split_once(':')
            && let (Some(o), Some(t)) = (hex(o), hex(t))
            && let Some(f) = map.get_mut(&o)
        {
            f.trusted.push((t, String::new()));
        }
    }
    map
}

/// Sends every owner's frequency to `player`, or to every player when `None`.
pub fn send_frequencies(host: &mut dyn ServerHost, player: Option<u128>) {
    let Some(token) = FREQ_TOKEN.get() else { return };
    let mut payload = encode_frequencies(&crate::security::all_frequencies());
    let targets: Vec<_> = match player {
        Some(p) => host.player(p).into_iter().collect(),
        None => host.players().server_players(),
    };
    let protection = crate::settings::server_bool(&*host, crate::settings::ALLOW_PROTECTION, true);
    let bypass = crate::settings::server_bool(&*host, crate::settings::OPS_BYPASS, false);
    for p in targets {
        payload.open = !protection || (bypass && host.operator_level(p.uuid()).unwrap_or(0) >= 2);
        payload.unprotected = !protection;
        let _ = token.send(host, p, &payload);
    }
}

/// The saved (server) or synced (client) data of the block entity `entity` digs at `pos`,
/// when it has an owner.
fn owned_data(host: &dyn mod_api::Host, entity: mod_api::EntityRef, pos: [i32; 3]) -> Option<Compound> {
    let level = entity.level(host)?;
    // A bounding block answers for its machine.
    let pos = crate::bounding::broken_main(host, level, pos).unwrap_or(pos);
    let nbt = host.block_entity(level, pos)?.data(host)?;
    nbt.contains_key(&"owner".into()).then_some(nbt)
}

/// `player_break_speed`: Mekanism's `getDestroyProgress` gives 0 on a secured block the
/// player may not access; here the speed goes to 0 and the event is cancelled.
pub fn break_speed(host: HostSide<'_>, event: &mut mod_api::PlayerBreakSpeedEvent) {
    let allowed = match host {
        HostSide::Server(h) => {
            let Some(entity) = h.entity(event.player) else { return };
            let Some(nbt) = owned_data(&*h, entity, event.pos) else { return };
            let Some(player) = h.players().server_players().into_iter().find(|p| p.entity() == entity) else { return };
            crate::security::can_access(h, &Security::read(&nbt), player.uuid())
        }
        HostSide::Client(h) => {
            let Some(player) = h.local_player().filter(|p| p.entity().id() == event.player) else { return };
            let Some(nbt) = owned_data(&*h, player.entity(), event.pos) else { return };
            client_allows(&Security::read(&nbt), player.uuid())
        }
    };
    if !allowed {
        event.new_speed = 0.0;
        event.cancelled = true;
    }
}

/// Whether the server this client is on has protection off.
static CLIENT_UNPROTECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether security counts at all, as the server last said (client side).
pub fn client_protection() -> bool {
    !CLIENT_UNPROTECTED.load(std::sync::atomic::Ordering::Relaxed)
}

/// `owner`'s frequency as the server last sent it (client side).
pub fn client_frequency(owner: u128) -> Option<Frequency> {
    CLIENT_FREQUENCIES.lock().unwrap().as_ref().and_then(|(_, map)| map.get(&owner).cloned())
}

/// `CommonWorldTickHandler.onBlockBreak`: a player who may not access a secured block, or the
/// machine a bounding block is part of, can't break it, in creative neither.
pub fn may_break(host: &mut dyn ServerHost, pos: [i32; 3]) -> bool {
    let Some(player) = host.players().acting_player() else { return true };
    let Some(nbt) = owned_data(&*host, player.entity(), pos) else { return true };
    crate::security::can_access(host, &Security::read(&nbt), player.uuid())
}

/// `canAccess` on a client, from what the server sent: everything is open to a player the
/// server lets through anyway (protection off, or an operator while operators bypass).
fn client_allows(security: &Security, player: u128) -> bool {
    let Some(owner) = security.owner else { return true };
    let guard = CLIENT_FREQUENCIES.lock().unwrap();
    let Some((open, map)) = guard.as_ref() else { return crate::security::allows(security, None, player) };
    *open || crate::security::allows(security, map.get(&owner), player)
}

/// Called from a machine screen's draw each frame: the tab goes to [`MACHINE_TAB_Y`].
pub fn machine_screen() {
    MACHINE_FRAME.with(|m| m.set(true));
}

/// The mode after `mode` (`SecurityMode.getNext`).
pub fn next_mode(mode: usize) -> usize {
    (mode + 1) % MODES.len()
}

/// `SecurityMode.getPrevious`.
pub fn step_mode(mode: usize, back: bool) -> usize {
    if back { (mode + MODES.len() - 1) % MODES.len() } else { next_mode(mode) }
}

/// `SecurityUtils.moreRestrictive`.
pub fn more_restrictive(old: usize, new: usize) -> bool {
    match new {
        0 => false,
        1 => old != 1,
        _ => old == 0,
    }
}

/// `set_placed_by` for a machine: its placer owns it, public, unless it already has an owner
/// (a block that keeps its data when broken).
pub fn own(host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
    let Some(uuid) = event.placer.and_then(|p| p.uuid(host)) else { return };
    let Some(be) = host.block_entity(event.level, event.pos) else { return };
    if Security::read(&be.data(&*host).unwrap_or_default()).owner.is_some() {
        return;
    }
    let mut patch = Compound::new();
    Security { owner: Some(uuid), mode: 0 }.write(&mut patch);
    let _ = be.merge(host, patch);
    host.block_entity_sync(event.pos);
}

/// Whether `player` may open the machine whose saved data is `nbt`; told why not when they
/// may not.
pub fn may_open(host: &mut dyn ServerHost, nbt: &Compound, player: u128) -> bool {
    let security = Security::read(nbt);
    if crate::security::can_access(host, &security, player) {
        return true;
    }
    if let Some(p) = host.player(player) {
        crate::configurator::actionbar(host, p, "{\"translate\":\"security.mekanism.no_access\",\"color\":\"red\"}");
    }
    false
}

/// `IBlockSecurityUtils.canAccessOrDisplayError` for the block at `pos`: a block without a
/// block entity or security is open to all; otherwise `player` is told when they may not.
pub fn may_use(host: &mut dyn ServerHost, level: mod_api::LevelRef, pos: [i32; 3], player: u128) -> bool {
    let Some(nbt) = host.block_entity(level, pos).and_then(|be| be.data(&*host)) else { return true };
    may_open(host, &nbt, player)
}

/// Tells `player`'s screen the security of the machine at `pos`.
pub fn send_info(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], nbt: &Compound) {
    send(host, player, pos.to_vec(), &Security::read(nbt));
}

/// [`send_info`] for the item whose screen `player` has open (`GuiSecurityTab` with a hand).
pub fn send_item_info(host: &mut dyn ServerHost, player: u128, security: &Security) {
    send(host, player, Vec::new(), security);
}

/// [`send_info`] for the Robit `entity`, whose screen `player` has open: its id stands for a place.
pub fn send_entity_info(host: &mut dyn ServerHost, player: u128, entity: u32, security: &Security) {
    send(host, player, vec![entity as i32], security);
}

fn send(host: &mut dyn ServerHost, player: u128, pos: Vec<i32>, security: &Security) {
    // A machine without an owner still tells its position (gauge clicks need it); no tab shows.
    let name = security.owner.and_then(|o| host.profile_by_uuid(o)).map(|p| p.name).unwrap_or_default();
    let mode = if security.owner.is_some() { security.mode as i32 } else { -1 };
    let info = Info { pos, mode, owner: name, mine: security.owner == Some(player) };
    if let (Some(token), Some(p)) = (INFO_TOKEN.get(), host.player(player)) {
        let _ = token.send(host, p, &info);
    }
}

fn cycle(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], back: bool) -> Option<()> {
    let p = host.player(player)?;
    let level = p.level(&*host)?;
    let here = p.entity().position(&*host)?;
    if (0..3).any(|i| (here[i] - f64::from(pos[i]) - 0.5).abs() > 10.0) {
        return None;
    }
    let be = host.block_entity(level, pos)?;
    let data = be.data(&*host)?;
    let mut security = Security::read(&data);
    if security.owner != Some(player) {
        return None;
    }
    let old = security.mode;
    security.mode = step_mode(old, back);
    let mut patch = Compound::new();
    security.write(&mut patch);
    be.merge(host, patch).ok()?;
    host.block_entity_sync(pos);
    let data = be.data(&*host)?;
    send_info(host, player, pos, &data);
    changed(host, be, old, &security);
    Some(())
}

/// `BlockSecurityUtils.securityChanged`: whoever may not look any more is put out.
pub fn changed(host: &mut dyn ServerHost, be: mod_api::BlockEntityRef, old: usize, security: &Security) {
    if !more_restrictive(old, security.mode) {
        return;
    }
    for viewer in be.viewers(&*host).unwrap_or_default() {
        let uuid = viewer.uuid();
        if !crate::security::can_access(host, security, uuid) {
            host.close_menu(uuid);
        }
    }
}

fn tab_rect(screen: &mod_api::ScreenView<'_>) -> [f32; 4] {
    let [x, y, w, _] = screen.rect;
    [x + w + TAB[0], y + DRAWN_Y.with(std::cell::Cell::get), TAB[2], TAB[3]]
}

fn shown_for(screen: &mod_api::ScreenView<'_>) -> Option<Info> {
    screen.menu.filter(|m| m.starts_with("mekanism") || crate::robit_screen::is_page(Some(m)))?;
    SHOWN.lock().unwrap().clone()
}

/// Draws the tab, and its tooltip under the pointer.
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderPostEvent<'_>) {
    let y = if crate::robit_screen::is_page(event.screen.menu) {
        crate::robit_screen::SECURITY_Y
    } else if MACHINE_FRAME.with(|m| m.replace(false)) {
        MACHINE_TAB_Y
    } else {
        TAB[1]
    };
    DRAWN_Y.with(|d| d.set(y));
    let Some(info) = shown_for(event.screen).filter(|i| i.mode >= 0) else { return };
    let r = tab_rect(event.screen);
    let draw = &mut *event.draw;
    let mode = (info.mode.clamp(0, 2)) as usize;
    let icon = ["mekanism:security/public", "mekanism:security/private", "mekanism:security/protected"][mode];
    crate::gui::side_tab(draw, r, false, crate::gui::tab_color::SECURITY, icon);
    if crate::mb_screen::inside(event.screen.mouse, r) {
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let lines = [tr(&format!("security.mekanism.{}.mode", MODES[mode]), &[]), tr("robit.mekanism.owner", &[&info.owner])];
        let w = lines.iter().map(|l| l.len() as f32 * 5.0).fold(0.0, f32::max) + 8.0;
        let [mx, my] = event.screen.mouse;
        draw.fill([mx + 10.0, my - 4.0, w, 24.0], 0xF0_10_00_10);
        for (i, l) in lines.iter().enumerate() {
            draw.text_scaled(l, [mx + 14.0, my + 10.0 * i as f32], 0xFF_FF_FF_FF, false, 0.8);
        }
    }
}

/// A click on the tab: the owner steps the mode.
pub fn clicked(_: &dyn ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    let Some(info) = shown_for(event.screen).filter(|i| i.mode >= 0) else { return Flow::Continue };
    if event.button > 1 || !crate::mb_screen::inside(event.screen.mouse, tab_rect(event.screen)) {
        return Flow::Continue;
    }
    if info.mine {
        *PENDING.lock().unwrap() = Some((info.pos, event.button == 1));
    }
    Flow::Cancel
}

/// Sends a click the tab took.
pub fn client_tick(host: &mut dyn ClientHost) {
    let pending = PENDING.lock().unwrap().take();
    if let (Some((pos, back)), Some(token)) = (pending, CYCLE_TOKEN.get()) {
        let _ = token.send(host, &Cycle { pos, back });
    }
}

/// The open machine screen's block (client side).
pub fn shown_pos() -> Option<[i32; 3]> {
    let info = SHOWN.lock().unwrap();
    match info.as_ref()?.pos[..] {
        [x, y, z] => Some([x, y, z]),
        _ => None,
    }
}

/// The screen closed: its tab goes.
pub fn closed() {
    *SHOWN.lock().unwrap() = None;
}

pub fn register(r: &mut dyn Registrar) {
    let info = r.payload_handlers().registrar("1").play_to_client_typed::<Info>(PayloadId("mekanism:security_info".into()), |info, _| {
        *SHOWN.lock().unwrap() = Some(info);
        Ok(())
    });
    let _ = INFO_TOKEN.set(info);
    let freq = r.payload_handlers().registrar("1").play_to_client_typed::<Frequencies>(PayloadId("mekanism:security_frequencies".into()), |p, _| {
        *CLIENT_FREQUENCIES.lock().unwrap() = Some((p.open, decode_frequencies(&p)));
        CLIENT_UNPROTECTED.store(p.unprotected, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    });
    let _ = FREQ_TOKEN.set(freq);
    let cycle_token = r.payload_handlers().registrar("1").play_to_server_typed::<Cycle>(PayloadId("mekanism:security_cycle".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        match value.pos[..] {
            [x, y, z] => {
                let _ = cycle(host, player.uuid(), [x, y, z], value.back);
            }
            // An entity: the Robit whose screen is open.
            [_] => {
                let _ = crate::robit_menu::cycle_security(host, player.uuid(), value.back);
            }
            // No position: the item whose screen is open.
            [] => {
                let _ = crate::portable_teleporter::cycle_security(host, player.uuid(), value.back);
            }
            _ => {}
        }
        Ok(())
    });
    let _ = CYCLE_TOKEN.set(cycle_token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_steps_public_private_trusted() {
        assert_eq!(next_mode(0), 1);
        assert_eq!(next_mode(1), 2);
        assert_eq!(next_mode(2), 0);
        assert_eq!(MODES[next_mode(0)], "private");
        assert_eq!([0, 1, 2].map(|m| step_mode(m, true)), [2, 0, 1]);
        assert!(more_restrictive(0, 1) && more_restrictive(2, 1) && more_restrictive(0, 2));
        assert!(!more_restrictive(1, 2) && !more_restrictive(1, 0) && !more_restrictive(1, 1));
        // The tab sits below the side configuration (6) and frequency or transporter (32) tabs.
        const { assert!(TAB[1] >= 32.0 + 26.0) };
    }

    #[test]
    fn frequencies_reach_clients_whole() {
        let owner = 0xabc_u128;
        let f = Frequency { mode: 2, overridden: true, trusted: vec![(7, "Wil".into()), (9, "Walid".into())] };
        let g = Frequency { mode: 1, overridden: false, trusted: vec![] };
        let back = decode_frequencies(&encode_frequencies(&[(owner, f.clone()), (5, g.clone())]));
        assert_eq!(back[&owner].mode, 2);
        assert!(back[&owner].overridden && back[&owner].is_trusted(7) && back[&owner].is_trusted(9));
        assert!(!back[&owner].is_trusted(5));
        assert_eq!(back[&5], g);
    }

    #[test]
    fn the_update_tag_carries_owner_and_mode_only_when_owned() {
        let mut nbt = Compound::new();
        assert_eq!(with_security(&nbt, None), None);
        Security { owner: Some(3), mode: 1 }.write(&mut nbt);
        nbt.insert("items".into(), mod_api::Tag::Int(4));
        let tag = with_security(&nbt, Some(Compound::new())).unwrap();
        assert_eq!(Security::read(&tag), Security { owner: Some(3), mode: 1 });
        assert!(!tag.contains_key(&"items".into()));
        // A stranger digs a private block at speed 0 on a client that knows its frequency.
        assert!(!crate::security::allows(&Security::read(&tag), None, 8));
    }
}
