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
//! Adapted: only opening the screen is guarded (Mekanism also guards the configurator and
//! wrench, and keeps automation out of private machines only through its own capability
//! checks); machines placed before this change have no owner and stay public.

use crate::personal::{Security, MODES};
use mod_api::{ClientHost, Compound, Flow, PayloadCodec, PayloadId, Registrar, ServerHost, ToClient, ToServer};
use std::sync::{Mutex, OnceLock};

/// What the open screen's tab shows.
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Info {
    pos: Vec<i32>,
    mode: i32,
    owner: String,
    mine: bool,
}

/// A click on the tab: step the mode of the machine at `pos`.
#[derive(PayloadCodec)]
pub struct Cycle {
    pos: Vec<i32>,
}

static INFO_TOKEN: OnceLock<ToClient<Info>> = OnceLock::new();
static CYCLE_TOKEN: OnceLock<ToServer<Cycle>> = OnceLock::new();
/// The open screen's security (client side).
static SHOWN: Mutex<Option<Info>> = Mutex::new(None);
/// A click waiting for the next client tick to go to the server.
static PENDING: Mutex<Option<[i32; 3]>> = Mutex::new(None);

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

/// Called from a machine screen's draw each frame: the tab goes to [`MACHINE_TAB_Y`].
pub fn machine_screen() {
    MACHINE_FRAME.with(|m| m.set(true));
}

/// The mode after `mode` (`SecurityMode.getNext`).
pub fn next_mode(mode: usize) -> usize {
    (mode + 1) % MODES.len()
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
    let _ = be.merge_data(host, patch);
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
    let security = Security::read(nbt);
    // A machine without an owner still tells its position (gauge clicks need it); no tab shows.
    let name = security.owner.and_then(|o| host.profile_by_uuid(o)).map(|p| p.name).unwrap_or_default();
    let mode = if security.owner.is_some() { security.mode as i32 } else { -1 };
    let info = Info { pos: pos.to_vec(), mode, owner: name, mine: security.owner == Some(player) };
    if let (Some(token), Some(p)) = (INFO_TOKEN.get(), host.player(player)) {
        let _ = token.send(host, p, &info);
    }
}

fn cycle(host: &mut dyn ServerHost, player: u128, pos: [i32; 3]) -> Option<()> {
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
    security.mode = next_mode(security.mode);
    let mut patch = Compound::new();
    security.write(&mut patch);
    be.merge_data(host, patch).ok()?;
    let data = be.data(&*host)?;
    send_info(host, player, pos, &data);
    Some(())
}

fn tab_rect(screen: &mod_api::ScreenView<'_>) -> [f32; 4] {
    let [x, y, w, _] = screen.rect;
    [x + w + TAB[0], y + DRAWN_Y.with(std::cell::Cell::get), TAB[2], TAB[3]]
}

fn shown_for(screen: &mod_api::ScreenView<'_>) -> Option<Info> {
    screen.menu.filter(|m| m.starts_with("mekanism"))?;
    SHOWN.lock().unwrap().clone()
}

/// Draws the tab, and its tooltip under the pointer.
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderPostEvent<'_>) {
    let y = if MACHINE_FRAME.with(|m| m.replace(false)) { MACHINE_TAB_Y } else { TAB[1] };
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
    if event.button != 0 || !crate::mb_screen::inside(event.screen.mouse, tab_rect(event.screen)) {
        return Flow::Continue;
    }
    if info.mine
        && let &[x, y, z] = &info.pos[..]
    {
        *PENDING.lock().unwrap() = Some([x, y, z]);
    }
    Flow::Cancel
}

/// Sends a click the tab took.
pub fn client_tick(host: &mut dyn ClientHost) {
    let pending = PENDING.lock().unwrap().take();
    if let (Some(pos), Some(token)) = (pending, CYCLE_TOKEN.get()) {
        let _ = token.send(host, &Cycle { pos: pos.to_vec() });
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
    let cycle_token = r.payload_handlers().registrar("1").play_to_server_typed::<Cycle>(PayloadId("mekanism:security_cycle".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        if let &[x, y, z] = &value.pos[..] {
            let _ = cycle(host, player.uuid(), [x, y, z]);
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
        // The tab sits below the side configuration (6) and frequency or transporter (32) tabs.
        const { assert!(TAB[1] >= 32.0 + 26.0) };
    }
}
