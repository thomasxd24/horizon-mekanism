//! The Module Tweaker (`MekanismKeyHandler.moduleTweakerKey`, `GuiModuleTweaker`,
//! `ModuleTweakerContainer`, `GuiMekaSuitHelmetOptions`).
//!
//! The backslash key, with a module item (MekaSuit piece, Meka-Tool) worn, in the hotbar or in
//! the off hand, opens Mekanism's tweaker: the armour slots down the left (head to feet), the
//! off hand under them and the hotbar along the bottom, each module item selectable and the
//! others greyed (`isTweakableItem`); the selected item's module list (`GuiModuleScrollList`);
//! the selected module's controls (`GuiModuleScreen`: enabled, mode key, every setting); and
//! for a MekaSuit helmet the Options button, whose
//! window (`GuiMekaSuitHelmetOptions`) sets the HUD's three colours, its opacity and jitter and
//! the compass, kept as the client settings the HUD reads (`settings.rs`). Up and down, left
//! and right move that window's sliders, else step the selected item, as in Mekanism.
//!
//! The controls are the shared widgets of [`crate::widgets`]: switches as radio buttons, options
//! on a bar with a draggable arrow, colours (the colour modulation unit's and the HUD's) in the
//! colour picker window. A changed setting goes to the server as [`Set`]
//! (`PacketUpdateModuleSettings`). Picking the colour modulation unit's colour shows the armour
//! beside the picker, the selected piece (worn or not) in the colour being picked; dragging and
//! the wheel turn it.
//!
//! Adapted: that preview is the player as they stand (Mekanism: an armour stand), with a plain
//! MekaSuit piece in each empty armour slot and only a Meka-Tool in hand. The menu is a
//! mod menu with no block: its one slot and the player's inventory sit off the screen, which
//! draws the items itself.

use crate::modules::{self, Container};
use crate::widgets::{self, Align, COLOR_WINDOW, ColorPress, ColorWindow, ENABLED, MODE_KEY, ModulePress, RENDER_HUD, SETTING, inside, settings, tr};
use crate::windows;
use mod_api::{ClientHost, EquipmentSlot, Flow, ItemStack, MenuReplace, PayloadCodec, PayloadId, Registrar, ServerHost, Text, ToServer};
use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

pub const ID: &str = "mekanism:module_tweaker";
const KEY: &str = "module_tweaker";
const W: f32 = 176.0 + 90.0;
const H: f32 = 166.0 + 20.0;
/// Inventory numbering (`player_inventory_changed`): 0..9 the hotbar, 36..40 the armour from
/// feet to head, 40 the off hand.
const HEAD: u32 = 39;
const OFFHAND: u32 = 40;
/// Where the screen draws each selectable slot (`ModuleTweakerContainer.addInventorySlots`).
fn slots() -> Vec<(u32, [f32; 2])> {
    let mut out: Vec<(u32, [f32; 2])> = (0..4).map(|i| (HEAD - i, [8.0, 8.0 + 18.0 * i as f32])).collect();
    out.extend((0..9).map(|i| (i, [58.0 + 18.0 * i as f32, 161.0])));
    out.push((OFFHAND, [8.0, 16.0 + 18.0 * 4.0]));
    out
}
const LIST: [f32; 4] = [30.0, 20.0, 120.0, 116.0];
const PANEL: [f32; 4] = [150.0, 20.0, 108.0, 134.0];
const OPTIONS: [f32; 4] = [31.0, 137.0, 118.0, 16.0];
/// `GuiMekaSuitHelmetOptions`: 140 × 140, centred when it first opens.
const WINDOW: [f32; 4] = [(W - 140.0) / 2.0, (H - 140.0) / 2.0, 140.0, 140.0];
/// `WindowType.MEKA_SUIT_HELMET`, for [`windows`].
const HELMET_WINDOW: &str = "mekasuit_helmet";
const CLOSE: [f32; 4] = [6.0, 6.0, 8.0, 8.0];
const SWATCHES: [f32; 3] = [12.0, 61.0, 110.0];
const SWATCH_Y: f32 = 32.0;
const OPACITY: [f32; 4] = [10.0, 62.0, 120.0, 12.0];
const JITTER: [f32; 4] = [10.0, 87.0, 120.0, 12.0];
const COMPASS: [f32; 4] = [7.0, 112.0, 126.0, 16.0];

/// `PacketOpenGui(MODULE_TWEAKER)`.
#[derive(PayloadCodec)]
pub struct Open {
    unused: u8,
}

/// `PacketUpdateModuleSettings`: control `control` ([`widgets::ENABLED`], [`widgets::MODE_KEY`]
/// or a setting) of module `row` of the item in inventory slot `slot` becomes `value`.
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Set {
    slot: u8,
    row: u8,
    control: u8,
    value: i32,
}

/// What the open colour window edits.
#[derive(Clone, Copy)]
enum Target {
    Module { slot: u32, row: usize, control: u8 },
    /// The HUD's regular, warning or danger colour.
    Hud(usize),
}

/// What the held mouse button drags.
#[derive(Clone, Copy)]
enum Hold {
    Option { slot: u32, row: usize, control: u8, options: usize, last: usize },
    Scroll(i32),
    List(i32),
    Opacity,
    Jitter,
}

/// What the Tab key can reach (`isValidLeaf`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Control {
    ColorClose,
    ColorText,
    ColorConfirm,
    Close,
    Swatch(usize),
    Opacity,
    Jitter,
    Compass,
    Options,
}

static OPEN_TOKEN: OnceLock<ToServer<Open>> = OnceLock::new();
static SET_TOKEN: OnceLock<ToServer<Set>> = OnceLock::new();
static MENU_KEY: OnceLock<mod_api::MenuKey> = OnceLock::new();

thread_local! {
    static SELECTED: Cell<Option<u32>> = const { Cell::new(None) };
    static ROW_SELECTED: Cell<Option<usize>> = const { Cell::new(None) };
    static WINDOW_OPEN: Cell<bool> = const { Cell::new(false) };
    static SCROLL: Cell<f32> = const { Cell::new(0.0) };
    static LIST_SCROLL: Cell<f32> = const { Cell::new(0.0) };
    static HOLD: Cell<Option<Hold>> = const { Cell::new(None) };
    static COLOR: RefCell<Option<(Target, ColorWindow)>> = const { RefCell::new(None) };
    static MOUSE: Cell<[f32; 2]> = const { Cell::new([-1.0, -1.0]) };
    /// The screen's top left corner on the whole GUI.
    static ORIGIN: Cell<[f32; 2]> = const { Cell::new([0.0, 0.0]) };
    /// The control with the keyboard's focus.
    static FOCUS: Cell<Option<Control>> = const { Cell::new(None) };
    /// Changes waiting for the next client tick, which may send.
    static PENDING: RefCell<Vec<Set>> = const { RefCell::new(Vec::new()) };
}

/// `isTweakableItem`: a module container.
fn tweakable(stack: &ItemStack) -> bool {
    modules::kind_of(stack).is_some()
}

/// The player's slots by `Inventory`'s numbers (server side).
fn inventory(host: &dyn mod_api::Host, player: mod_api::PlayerRef) -> Vec<(u32, ItemStack)> {
    player.inventory_slots(host).unwrap_or_default()
}

/// The same numbers on the local client, which can't read `inventory_slots`: the hotbar from
/// its own inventory copy, the armour and off hand from the player's equipment.
fn local_inventory(host: &dyn ClientHost, player: mod_api::PlayerRef) -> Vec<(u32, ItemStack)> {
    let mut out: Vec<(u32, ItemStack)> = host
        .local_inventory()
        .unwrap_or_default()
        .into_iter()
        .take(9)
        .enumerate()
        .filter_map(|(i, s)| Some((i as u32, s?)))
        .collect();
    if let Some(living) = host.living(player.entity()) {
        for (slot, at) in [(EquipmentSlot::Feet, 36), (EquipmentSlot::Legs, 37), (EquipmentSlot::Chest, 38), (EquipmentSlot::Head, 39), (EquipmentSlot::OffHand, OFFHAND)] {
            if let Some(s) = living.equipment(host, slot) {
                out.push((at, s));
            }
        }
    }
    out
}

fn stack_in(all: &[(u32, ItemStack)], slot: u32) -> Option<&ItemStack> {
    all.iter().find(|(i, _)| *i == slot).map(|(_, s)| s)
}

/// Queues a change; a later one to the same control replaces it.
fn send(slot: u32, row: usize, control: u8, value: i32) {
    let set = Set { slot: slot as u8, row: row as u8, control, value };
    PENDING.with_borrow_mut(|p| {
        p.retain(|s| (s.slot, s.row, s.control) != (set.slot, set.row, set.control));
        p.push(set);
    });
}

/// Sets control `control` of module `row` of container `c`; false when it can't be.
pub fn apply(c: &mut Container, row: usize, control: u8, value: i32) -> bool {
    let Some(m) = c.modules.get(row).cloned() else { return false };
    let Some(def) = m.def() else { return false };
    match control {
        ENABLED if def.can_disable => c.set_enabled(&m.id, value != 0),
        MODE_KEY if def.mode_key => c.set_mode_key(&m.id, value != 0),
        RENDER_HUD => c.set_hud(&m.id, value != 0),
        s if s >= SETTING => settings(def, m.amount).get(usize::from(s - SETTING)).is_some_and(|cfg| c.set_value(&m.id, cfg.name(), value)),
        _ => false,
    }
}

fn open(host: &mut dyn ServerHost, player: mod_api::PlayerRef) {
    if !inventory(&*host, player).iter().any(|(i, s)| (*i < 9 || *i >= 36) && tweakable(s)) {
        return;
    }
    let key = match MENU_KEY.get() {
        Some(k) => *k,
        None => {
            let Some(k) = host.menu_keys().into_iter().find(|k| k.id(&*host) == ID) else { return };
            *MENU_KEY.get_or_init(|| k)
        }
    };
    let title = Text::translate("module.mekanism.module_tweaker", vec![]);
    let _ = player.open_mod_menu(host, key, title, Vec::new(), None, MenuReplace::CloseFirst);
}

/// Client tick: the tweaker key (`MekanismKeyHandler.moduleTweakerKey`, backslash).
pub fn client_tick(host: &mut dyn ClientHost) {
    crate::station::client_tick(host);
    for set in PENDING.take() {
        if let Some(token) = SET_TOKEN.get() {
            let _ = token.send(host, &set);
        }
    }
    while host.consume_click(crate::MOD_ID, KEY) {
        let Some(player) = host.local_player() else { continue };
        if !local_inventory(&*host, player).iter().any(|(i, s)| (*i < 9 || *i >= 36) && tweakable(s)) {
            continue;
        }
        closed();
        if let Some(token) = OPEN_TOKEN.get() {
            let _ = token.send(host, &Open { unused: 0 });
        }
    }
}

/// Forgets what the screen had open and selected.
pub fn closed() {
    SELECTED.with(|s| s.set(None));
    select_row(None);
    LIST_SCROLL.with(|s| s.set(0.0));
    close_options();
    HOLD.with(|h| h.set(None));
    close_color();
}

fn select_row(row: Option<usize>) {
    ROW_SELECTED.with(|r| r.set(row));
    SCROLL.with(|s| s.set(0.0));
}

/// `GuiColorWindow.close`.
fn close_color() {
    COLOR.with_borrow_mut(|c| *c = None);
    FOCUS.set(None);
}

/// `GuiWindow.close` of the options window.
fn close_options() {
    WINDOW_OPEN.set(false);
    FOCUS.set(None);
}

/// `openOptions`.
fn open_options() {
    windows::reopen(HELMET_WINDOW, WINDOW, ORIGIN.get());
    WINDOW_OPEN.set(true);
    FOCUS.set(None);
}

/// Opens the colour window on `argb`.
fn open_color(target: Target, argb: u32, alpha: bool, preview: bool) {
    let window = ColorWindow::new([W, H], argb, alpha, preview);
    windows::reopen(COLOR_WINDOW, window.first(), ORIGIN.get());
    COLOR.with_borrow_mut(|c| *c = Some((target, window)));
    FOCUS.set(None);
}

/// Where the options window is.
fn options_rect() -> [f32; 4] {
    windows::place(HELMET_WINDOW, WINDOW)
}

/// `getWindowHovering`: whether `at` is on an open window.
fn over_window(at: [f32; 2]) -> bool {
    COLOR.with_borrow(|c| c.as_ref().is_some_and(|(_, w)| inside(at, w.rect()))) || WINDOW_OPEN.get() && inside(at, options_rect())
}

/// The armour slots without a piece, from the head down.
fn empty_armour(all: &[(u32, ItemStack)]) -> [bool; 4] {
    std::array::from_fn(|i| stack_in(all, HEAD - i as u32).is_none())
}

/// The selected inventory slot: the one chosen, else the first tweakable one (`select` at init).
fn selected(all: &[(u32, ItemStack)]) -> Option<u32> {
    let chosen = SELECTED.with(Cell::get).filter(|s| stack_in(all, *s).is_some_and(tweakable));
    chosen.or_else(|| slots().into_iter().map(|(i, _)| i).find(|i| stack_in(all, *i).is_some_and(tweakable)))
}

/// Steps the selection to the previous or next tweakable slot (`keyPressed`: up/left, down/right).
fn step_selection(all: &[(u32, ItemStack)], forward: bool) {
    let order: Vec<u32> = slots().into_iter().map(|(i, _)| i).filter(|i| stack_in(all, *i).is_some_and(tweakable)).collect();
    if order.is_empty() {
        return;
    }
    let at = selected(all).and_then(|s| order.iter().position(|i| *i == s)).unwrap_or(0);
    let next = if forward { (at + 1) % order.len() } else { (at + order.len() - 1) % order.len() };
    SELECTED.with(|s| s.set(Some(order[next])));
    select_row(None);
}

fn is_helmet(host: &dyn ClientHost, stack: &ItemStack) -> bool {
    stack.item().id(host) == "mekanism:mekasuit_helmet"
}

/// The helmet options' values (`MekanismConfig.client`).
fn hud_colors(host: &dyn ClientHost) -> [u32; 3] {
    use crate::settings::{HUD_COLOR, HUD_DANGER_COLOR, HUD_WARNING_COLOR, client_color};
    [client_color(host, HUD_COLOR, 0x40_F5_F0), client_color(host, HUD_WARNING_COLOR, 0xFF_DD_4F), client_color(host, HUD_DANGER_COLOR, 0xFF_38_3C)]
}

/// The HUD's opacity (0 to 1) and jitter (1 to 100) as set.
fn hud_sliders(host: &dyn ClientHost) -> (f64, f64) {
    use crate::settings::{HUD_JITTER, HUD_OPACITY, client_f64};
    (client_f64(host, HUD_OPACITY, 0.4).clamp(0.0, 1.0), client_f64(host, HUD_JITTER, 6.0).clamp(1.0, 100.0))
}

fn draw_options(host: &dyn ClientHost, draw: &mut dyn mod_api::DrawContext, origin: [f32; 2]) {
    let [ox, oy] = origin;
    let place = options_rect();
    let win = [ox + place[0], oy + place[1], place[2], place[3]];
    let at = |r: [f32; 4]| [win[0] + r[0], win[1] + r[1], r[2], r[3]];
    crate::gui::floating_window(draw, win);
    let lit = FOCUS.get() == Some(Control::Close) || COLOR.with_borrow(Option::is_none) && inside(MOUSE.get(), at(CLOSE));
    crate::gui::close_button(draw, at(CLOSE), lit);
    let ms = widgets::visible_ms();
    let text = |draw: &mut dyn mod_api::DrawContext, text: &str, x: f32, y: f32, width: f32, (align, scale): (Align, f32)| {
        widgets::scroll_text(draw, ms, text, [win[0] + x, win[1] + y, width], align, scale, crate::gui::TEXT);
    };
    crate::gui::title(draw, [win[0], win[1]], &tr(host, "gui.mekanism.helmet_options"), [12.0, win[2]], 6.0);
    text(draw, &tr(host, "gui.mekanism.hud_overlay"), 7.0, 20.0, win[2] - 14.0, (Align::Left, 1.0));
    for ((x, color), label) in SWATCHES.iter().zip(hud_colors(host)).zip(["gui.mekanism.default", "gui.mekanism.warning", "gui.mekanism.danger"]) {
        let r = at([*x, SWATCH_Y, 18.0, 18.0]);
        widgets::color_slot(draw, [r[0], r[1]], 0xFF_00_00_00 | color);
        text(draw, &tr(host, label), x - 6.0, 52.0, 32.0, (Align::Center, 0.8));
    }
    let (opacity, jitter) = hud_sliders(host);
    for (r, value, label) in [
        (OPACITY, opacity, tr(host, "gui.mekanism.opacity").replace("%1$s", &((opacity * 100.0).round() as i64).to_string())),
        (JITTER, (jitter - 1.0) / 99.0, tr(host, "gui.mekanism.jitter").replace("%1$s", &(jitter as i64).to_string())),
    ] {
        let s = at(r);
        widgets::slider(draw, [s[0], s[1]], s[2], value);
        text(draw, &label.replace("%%", "%"), 4.0, r[1] + 13.0, win[2] - 8.0, (Align::Center, 0.8));
    }
    let compass = crate::settings::client_bool(host, crate::settings::HUD_COMPASS, true);
    let on = tr(host, if compass { "boolean.mekanism.on" } else { "boolean.mekanism.off" });
    crate::miner_config::text_button(draw, at(COMPASS), &format!("{}: {on}", tr(host, "gui.mekanism.compass")), true);
}

/// A left press inside the open options window (relative to the screen): it changes the
/// settings, or drags the window by its top.
fn options_click(host: &dyn ClientHost, at: [f32; 2]) {
    use crate::settings as s;
    let win = options_rect();
    let rel = [at[0] - win[0], at[1] - win[1]];
    if inside(rel, CLOSE) {
        crate::gui::click_sound(host);
        close_options();
        return;
    }
    for (i, (x, now)) in SWATCHES.iter().zip(hud_colors(host)).enumerate() {
        if inside(rel, [*x, SWATCH_Y, 18.0, 18.0]) {
            open_color(Target::Hud(i), now, false, false);
            return;
        }
    }
    if inside(rel, OPACITY) {
        HOLD.with(|h| h.set(Some(Hold::Opacity)));
        slide(host, OPACITY, at);
    } else if inside(rel, JITTER) {
        HOLD.with(|h| h.set(Some(Hold::Jitter)));
        slide(host, JITTER, at);
    } else if inside(rel, COMPASS) {
        // `GuiScreenSwitch`.
        crate::gui::beep(host, s::toggle_client(host, s::HUD_COMPASS, true));
    } else {
        windows::press(HELMET_WINDOW, win, ORIGIN.get(), at);
    }
}

/// Moves the opacity or jitter slider to `at` (relative to the screen).
fn slide(host: &dyn ClientHost, r: [f32; 4], at: [f32; 2]) {
    set_slider(host, r == OPACITY, widgets::slider_value(at[0] - options_rect()[0] - r[0], r[2]));
}

/// Keeps the opacity, or the jitter, whose slider is at `v` (0 to 1).
fn set_slider(host: &dyn ClientHost, opacity: bool, v: f64) {
    use crate::settings as s;
    let (key, value) = if opacity { (s::HUD_OPACITY, v) } else { (s::HUD_JITTER, 99.0 * v + 1.0) };
    host.set_setting(crate::MOD_ID, key, &value.to_string());
}

/// `GuiSlider.keyPressed` for the window's sliders, the last one first (`checkChildren`): which
/// moves (true: the opacity) and to where; `None` when both are at that end.
fn slider_step(opacity: f64, jitter: f64, forward: bool) -> Option<(bool, f64)> {
    let step = if forward { 0.01 } else { -0.01 };
    let free = |v: f64| if forward { v < 1.0 } else { v > 0.0 };
    let (which, v) = [(false, (jitter - 1.0) / 99.0), (true, opacity)].into_iter().find(|(_, v)| free(*v))?;
    Some((which, (v + step).clamp(0.0, 1.0)))
}

/// An arrow key in the options window; whether a slider took it.
fn slider_key(host: &dyn ClientHost, forward: bool) -> bool {
    let (opacity, jitter) = hud_sliders(host);
    let step = slider_step(opacity, jitter, forward);
    if let Some((which, v)) = step {
        set_slider(host, which, v);
    }
    step.is_some()
}

/// Whether `screen` is the tweaker; the mouse relative to it.
fn mouse_in(screen: &mod_api::ScreenView<'_>) -> Option<[f32; 2]> {
    let at = [screen.mouse[0] - screen.rect[0], screen.mouse[1] - screen.rect[1]];
    (screen.menu == Some(ID)).then_some(at)
}

pub fn clicked(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    let Some(at) = mouse_in(event.screen) else { return Flow::Continue };
    ORIGIN.set([event.screen.rect[0], event.screen.rect[1]]);
    // GLFW's shift bit.
    if press(host, at, event.button, event.modifiers & 1 != 0) { Flow::Cancel } else { Flow::Continue }
}

/// `GuiMekanism.mouseClicked`: a press of `button` at `at` goes to the top window, else the
/// screen; whether it was taken. Buttons click by themselves, so that Horizon doesn't click for
/// the controls that are silent (`MekanismWidget.playDownSound`).
fn press(host: &dyn ClientHost, at: [f32; 2], button: i32, shift: bool) -> bool {
    FOCUS.set(None);
    if COLOR.with_borrow(Option::is_some) {
        // `InteractionStrategy.NONE`.
        if button == 0 {
            color_click(host, at, shift);
        }
        return true;
    }
    if WINDOW_OPEN.get() {
        if inside(at, options_rect()) {
            if button == 0 {
                options_click(host, at);
            }
            return true;
        }
        if !over_inventory(at) {
            return true;
        }
    }
    (0..=1).contains(&button) && screen_click(host, at, button == 1)
}

/// `InteractionStrategy.CONTAINER`: the bottom 90 pixels of the screen stay open to presses
/// beside a window.
fn over_inventory(at: [f32; 2]) -> bool {
    inside(at, [0.0, H - 90.0, W, 90.0])
}

/// A left press while the colour window is open.
fn color_click(host: &dyn ClientHost, at: [f32; 2], shift: bool) {
    let Some((press, rect)) = COLOR.with_borrow_mut(|c| c.as_mut().map(|(_, w)| (w.press(at, shift), w.rect()))) else { return };
    match press {
        ColorPress::Stay => {}
        ColorPress::Grip => windows::press(COLOR_WINDOW, rect, ORIGIN.get(), at),
        ColorPress::Close | ColorPress::Confirm => color_button(host, press == ColorPress::Confirm),
    }
}

/// The colour window's close button, or Confirm, which takes the colour first.
fn color_button(host: &dyn ClientHost, confirm: bool) {
    crate::gui::click_sound(host);
    let picked = COLOR.with_borrow(|c| c.as_ref().map(|(t, w)| (*t, w.argb()))).filter(|_| confirm);
    match picked {
        Some((Target::Module { slot, row, control }, argb)) => send(slot, row, control, argb as i32),
        Some((Target::Hud(i), argb)) => {
            use crate::settings as s;
            let key = [s::HUD_COLOR, s::HUD_WARNING_COLOR, s::HUD_DANGER_COLOR][i];
            host.set_setting(crate::MOD_ID, key, &format!("#{:06X}", argb & 0xFF_FF_FF));
        }
        None => {}
    }
    close_color();
}

/// A press on the screen itself; whether it was on one of its controls.
fn screen_click(host: &dyn ClientHost, at: [f32; 2], right: bool) -> bool {
    let Some(player) = host.local_player() else { return false };
    let all = local_inventory(host, player);
    if let Some(slot) = slot_at(at) {
        // `ModuleTweakerSlotWidget.clickSlot`.
        if stack_in(&all, slot).is_some_and(tweakable) {
            SELECTED.with(|s| s.set(Some(slot)));
            select_row(None);
            let _ = host.play_local_sound(&mod_api::SoundPlay::ui("mekanism:gui.digital_beep_on"), 0);
        }
        return true;
    }
    if ![OPTIONS, LIST, PANEL].iter().any(|r| inside(at, *r)) {
        return false;
    }
    if right {
        return true;
    }
    let Some(stack) = selected(&all).and_then(|s| stack_in(&all, s)) else { return true };
    if inside(at, OPTIONS) {
        if is_helmet(host, stack) {
            crate::gui::click_sound(host);
            open_options();
        }
        return true;
    }
    let count = Container::of(stack).modules.len();
    match widgets::list_press(LIST, count, LIST_SCROLL.with(Cell::get), at) {
        Some(widgets::ListPress::Select(row)) => select_row(row),
        Some(widgets::ListPress::Scroll(offset)) => HOLD.with(|h| h.set(Some(Hold::List(offset)))),
        None if inside(at, PANEL) => module_click(host, at),
        None => {}
    }
    true
}

/// The inventory slot drawn under `at`.
fn slot_at(at: [f32; 2]) -> Option<u32> {
    slots().into_iter().find(|(_, p)| inside(at, [p[0] - 1.0, p[1] - 1.0, 18.0, 18.0])).map(|(slot, _)| slot)
}

/// Dragging: the colour window's pickers, numbers and preview, an option bar's arrow, the scroll
/// bar, the sliders.
pub fn dragged(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseDraggedPreEvent<'_>) -> Flow {
    let Some(at) = mouse_in(event.screen) else { return Flow::Continue };
    if COLOR.with_borrow_mut(|c| c.as_mut().map(|(_, w)| w.drag(at, event.delta[0]))).is_some() {
        return Flow::Cancel;
    }
    match HOLD.with(Cell::get) {
        None => return Flow::Continue,
        Some(Hold::Option { slot, row, control, options, last }) => {
            let to = widgets::enum_at(at[0] - PANEL[0] - 2.0, PANEL[2], options);
            if to != last {
                HOLD.with(|h| h.set(Some(Hold::Option { slot, row, control, options, last: to })));
                send(slot, row, control, to as i32);
            }
        }
        Some(Hold::Scroll(offset)) => SCROLL.with(|s| s.set(widgets::scroll_drag(PANEL, at[1], offset))),
        Some(Hold::List(offset)) => LIST_SCROLL.with(|s| s.set(widgets::scroll_drag(LIST, at[1], offset))),
        Some(Hold::Opacity) => slide(host, OPACITY, at),
        Some(Hold::Jitter) => slide(host, JITTER, at),
    }
    Flow::Cancel
}

pub fn released(screen: &mod_api::ScreenView<'_>) {
    if screen.menu == Some(ID) {
        HOLD.with(|h| h.set(None));
        COLOR.with_borrow_mut(|c| c.iter_mut().for_each(|(_, w)| w.release()));
    }
}

/// The wheel over the module list and the module screen, or the colour window's preview.
pub fn scrolled(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseScrolledPreEvent<'_>) -> Flow {
    let Some(at) = mouse_in(event.screen) else { return Flow::Continue };
    if let Some(turned) = COLOR.with_borrow_mut(|c| c.as_mut().map(|(_, w)| w.scroll(at, event.scroll[1]))) {
        return if turned { Flow::Cancel } else { Flow::Continue };
    }
    if WINDOW_OPEN.with(Cell::get) {
        return Flow::Continue;
    }
    if inside(at, LIST) {
        let count = shown_item(host).map_or(0, |(_, c)| c.modules.len());
        LIST_SCROLL.with(|s| s.set(widgets::list_step(LIST[3], count, s.get(), event.scroll[1])));
        return Flow::Cancel;
    }
    if !inside(at, PANEL) {
        return Flow::Continue;
    }
    let Some((_, c, row)) = shown_module(host) else { return Flow::Continue };
    let (_, full) = widgets::module_elements(&|k| tr(host, k), &c, row);
    SCROLL.with(|s| s.set(widgets::scroll_step(full, PANEL[3], s.get(), event.scroll[1])));
    Flow::Cancel
}

/// Typing in the colour window.
pub fn char_typed(_: &dyn ClientHost, event: &mut mod_api::ScreenCharTypedPreEvent<'_>) -> Flow {
    if event.screen.menu != Some(ID) || COLOR.with_borrow_mut(|c| c.as_mut().map(|(_, w)| w.char_typed(event.c))).is_none() {
        return Flow::Continue;
    }
    Flow::Cancel
}

/// The selected item's slot and modules.
fn shown_item(host: &dyn ClientHost) -> Option<(u32, Container)> {
    let all = local_inventory(host, host.local_player()?);
    let slot = selected(&all)?;
    Some((slot, Container::of(stack_in(&all, slot)?)))
}

/// The selected item's slot and modules, and the selected module's row.
fn shown_module(host: &dyn ClientHost) -> Option<(u32, Container, usize)> {
    let (slot, c) = shown_item(host)?;
    let row = ROW_SELECTED.with(Cell::get).filter(|r| *r < c.modules.len())?;
    Some((slot, c, row))
}

/// A press in the module screen.
fn module_click(host: &dyn ClientHost, at: [f32; 2]) {
    let Some((slot, c, row)) = shown_module(host) else { return };
    let (elements, full) = widgets::module_elements(&|k| tr(host, k), &c, row);
    let Some(press) = widgets::module_press(&elements, full, PANEL, SCROLL.with(Cell::get), at) else { return };
    match press {
        ModulePress::Toggle(control, on) => {
            crate::gui::beep(host, on);
            send(slot, row, control, i32::from(on));
        }
        ModulePress::Hold(control, options) => {
            let last = widgets::enum_at(at[0] - PANEL[0] - 2.0, PANEL[2], options);
            HOLD.with(|h| h.set(Some(Hold::Option { slot, row, control, options, last })));
        }
        ModulePress::Choose(control, to) => send(slot, row, control, to as i32),
        ModulePress::Color(control, argb) => open_color(Target::Module { slot, row, control }, argb, true, true),
        ModulePress::Scroll(offset) => HOLD.with(|h| h.set(Some(Hold::Scroll(offset)))),
    }
}

struct Screen;

#[mod_api::horizon_part]
impl mod_api::MenuPart for Screen {
    fn menu_screen(&self, _: &dyn ClientHost, _: &mut mod_api::MenuScreenEvent<'_>) -> Option<mod_api::Screen> {
        // The one real slot and the player's inventory off the screen (the screen draws the
        // items itself).
        Some(mod_api::Screen {
            width: W,
            height: H,
            slots: crate::machine::screen_slots(vec![Some([-10_000.0, -10_000.0])]),
            inventory_x: -10_000.0,
            inventory_y: -10_000.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn menu_screen_click(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenClickEvent<'_>) -> Option<i32> {
        // Only a controller's press comes here, the mouse's was taken in `clicked`. No button is
        // given back: Horizon would click for it.
        press(host, event.at, i32::from(event.right), false);
        None
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenTooltipEvent<'_>) {
        let color = COLOR.with_borrow(|c| c.as_ref().filter(|(_, w)| inside(event.at, w.rect())).map(|(_, w)| w.tooltip(host, event.at)));
        if let Some(tip) = color {
            event.lines.extend(tip);
            return;
        }
        if over_window(event.at) {
            let win = options_rect();
            let rel = [event.at[0] - win[0], event.at[1] - win[1]];
            if inside(rel, CLOSE) {
                event.lines.push(tr(host, "gui.mekanism.close"));
            }
            // `GuiColorPickerSlot.updateTooltip`: the colour in hex.
            for (x, color) in SWATCHES.iter().zip(hud_colors(host)) {
                if inside(rel, [*x, SWATCH_Y, 18.0, 18.0]) {
                    event.lines.push(widgets::color_tooltip(host, color));
                }
            }
            return;
        }
        if let Some((_, c)) = shown_item(host) {
            event.lines.extend(widgets::list_tooltip(host, LIST, &widgets::ListItem::all(&c), LIST_SCROLL.with(Cell::get), event.at));
        }
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let draw = &mut *event.draw;
        ORIGIN.set(event.origin);
        windows::gui(draw.size());
        let mouse = MOUSE.get();
        let on = [mouse[0] - ox, mouse[1] - oy];
        let focus = FOCUS.get();
        crate::gui::window(draw, [ox, oy, W, H]);
        // `renderTitleTextWithOffset(24)`: centred right of the armour column.
        let title = tr(host, "module.mekanism.module_tweaker");
        crate::gui::title(draw, [ox, oy], &title, [24.0, W], 6.0);
        let Some(player) = host.local_player() else { return };
        let all = local_inventory(host, player);
        let sel = selected(&all);
        for (slot, p) in slots() {
            crate::gui::slot_frame(draw, [ox + p[0] - 1.0, oy + p[1] - 1.0], crate::gui::SlotKind::Normal);
            let stack = stack_in(&all, slot);
            if let Some(s) = stack {
                draw.gui_draw_item_with(s, [ox + p[0], oy + p[1]], None);
            }
            if !stack.is_some_and(tweakable) {
                draw.fill([ox + p[0], oy + p[1], 16.0, 16.0], 0xCC_33_33_33);
            } else if sel == Some(slot) {
                // `SlotOverlay.SELECT`.
                draw.fill([ox + p[0], oy + p[1], 16.0, 16.0], 0x60_3C_FE_9A);
            }
        }
        crate::gui::holder(draw, at([30.0, 136.0, 120.0, 18.0]));
        let stack = sel.and_then(|s| stack_in(&all, s));
        let helmet = stack.is_some_and(|s| is_helmet(host, s));
        let lit = focus == Some(Control::Options) || inside(on, OPTIONS) && !over_window(on);
        crate::gui::text_button(draw, at(OPTIONS), &tr(host, "button.mekanism.options"), helmet, lit);
        let c = stack.map(Container::of).unwrap_or_default();
        let row = ROW_SELECTED.with(Cell::get).filter(|r| *r < c.modules.len());
        widgets::module_list(host, draw, at(LIST), &widgets::ListItem::all(&c), row, LIST_SCROLL.with(Cell::get), MOUSE.with(Cell::get));
        widgets::module_screen(host, draw, at(PANEL), &c, row, SCROLL.with(Cell::get), MOUSE.with(Cell::get));
        if WINDOW_OPEN.with(Cell::get) {
            draw_options(host, draw, event.origin);
        }
        COLOR.with_borrow_mut(|open| {
            let Some((target, window)) = open else { return };
            if WINDOW_OPEN.get() {
                crate::gui::window_blur(draw, at(options_rect()));
            }
            let hovered = window.button_at(on);
            window.lit = [
                focus == Some(Control::ColorClose) || hovered == Some(ColorPress::Close),
                focus == Some(Control::ColorConfirm) || hovered == Some(ColorPress::Confirm),
            ];
            window.draw(host, draw, event.origin);
            if window.preview {
                // `GuiEntityPreview`: the player in the `ArmorPreview`'s outfit, the edited piece
                // in the colour picked so far (`updatePreviewColor`), facing the viewer until
                // turned.
                let p = at(window.preview_rect());
                crate::mb_screen::inner_screen(draw, p, &[], 1.0);
                let look = mod_api::GuiEntityLook::Turned { yaw: window.turn(), pitch: 0.0 };
                let view = mod_api::GuiEntityView::new([p[0], p[1], p[0] + p[2], p[1] + p[3]], 45.0, 0.0625, look);
                let edited = match target {
                    Target::Module { slot, .. } => stack_in(&all, *slot).and_then(|s| crate::mekasuit_model::Preview::of(host, s, window.argb())),
                    Target::Hud(_) => None,
                };
                crate::mekasuit_model::previewing(edited, empty_armour(&all), || {
                    let _ = draw.entity(&mod_api::GuiEntity::existing(player.entity()), view);
                });
            }
        });
        if let Some(Control::Swatch(i)) = focus {
            // A focused widget shows its tooltip too (`canDisplayTooltip`).
            let win = options_rect();
            let tip = Text::literal(widgets::color_tooltip(host, hud_colors(host)[i]));
            let _ = draw.gui_tooltip(&[tip], [ox + win[0] + SWATCHES[i], oy + win[1] + SWATCH_Y + 18.0]);
        }
        // `WindowAwareSlotWidget`: the item's tooltip, unless a window lies over the slot.
        if !over_window(on)
            && let Some(stack) = slot_at(on).and_then(|s| stack_in(&all, s))
        {
            let advanced = host.gui_options().advanced_item_tooltips;
            let lines: Vec<Text> = mod_api::ItemResource::of(stack)
                .tooltip(host, advanced, false)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|e| match e {
                    mod_api::TooltipElement::Text(text, _) => Some(text),
                    _ => None,
                })
                .collect();
            let _ = draw.gui_tooltip(&lines, mouse);
        }
    }
}

/// `PacketUpdateModuleSettings.handle`, on the server.
fn set(host: &mut dyn ServerHost, player: mod_api::PlayerRef, set: &Set) {
    let slot = u32::from(set.slot);
    let all = inventory(&*host, player);
    let Some(stack) = stack_in(&all, slot).filter(|s| tweakable(s)).cloned() else { return };
    let mut c = Container::of(&stack);
    if apply(&mut c, usize::from(set.row), set.control, set.value) {
        let _ = player.set_inventory_slot(host, slot, Some(modules::rewrite(&stack, &c)));
    }
}

/// Where the mouse is, for the radio buttons' hover.
pub fn frame(screen: &mod_api::ScreenView<'_>) {
    if screen.menu == Some(ID) {
        MOUSE.with(|m| m.set(screen.mouse));
    }
}

/// The controls Tab goes through, in order: those of the top window, then the screen's own
/// (`GuiMekanism.nextFocusPath`).
fn controls(color: bool, options: bool, helmet: bool) -> Vec<Control> {
    let mut out = if color {
        vec![Control::ColorClose, Control::ColorText, Control::ColorConfirm]
    } else if options {
        vec![Control::Close, Control::Swatch(0), Control::Swatch(1), Control::Swatch(2), Control::Opacity, Control::Jitter, Control::Compass]
    } else {
        Vec::new()
    };
    if helmet {
        out.push(Control::Options);
    }
    out
}

/// Whether the Options button can be pressed.
fn helmet_selected(host: &dyn ClientHost) -> bool {
    let Some(player) = host.local_player() else { return false };
    let all = local_inventory(host, player);
    selected(&all).and_then(|s| stack_in(&all, s)).is_some_and(|s| is_helmet(host, s))
}

/// Tab, or Shift and Tab with `back`: the next control gets the focus; false when there is none.
fn step_focus(host: &dyn ClientHost, back: bool) -> bool {
    let typing = COLOR.with_borrow(|c| c.as_ref().is_some_and(|(_, w)| w.text_focused()));
    let all = controls(COLOR.with_borrow(Option::is_some), WINDOW_OPEN.get(), helmet_selected(host));
    let now = if typing { Some(Control::ColorText) } else { FOCUS.get() };
    let next = crate::gui::next_focus(all.len(), now.and_then(|c| all.iter().position(|o| *o == c)), back).map(|i| all[i]);
    FOCUS.set(next);
    COLOR.with_borrow_mut(|c| {
        if let Some((_, w)) = c {
            w.focus_text(next == Some(Control::ColorText));
        }
    });
    next.is_some()
}

/// Enter or Space on the focused control: buttons are pressed, the others don't take it
/// (`AbstractButton.keyPressed`).
fn press_focused(host: &dyn ClientHost) -> bool {
    match FOCUS.get() {
        Some(Control::ColorClose) => color_button(host, false),
        Some(Control::ColorConfirm) => color_button(host, true),
        Some(Control::Close) => {
            crate::gui::click_sound(host);
            close_options();
        }
        Some(Control::Options) if helmet_selected(host) => {
            crate::gui::click_sound(host);
            open_options();
        }
        _ => return false,
    }
    true
}

/// Escape closes the top window; the colour window's numbers take the editing keys while they
/// have the focus; the arrow keys move the options' sliders, else step the selected item
/// (`GuiMekanism.keyPressed`, `GuiModuleTweaker.keyPressed`). Tab moves the focus and Enter
/// presses the focused button. Any other key goes on to the game, which closes the screen on the
/// inventory key.
pub fn key_pressed(host: &dyn ClientHost, event: &mut mod_api::ScreenKeyPressedPreEvent<'_>) -> Flow {
    if event.screen.menu != Some(ID) {
        return crate::station::key_pressed(event);
    }
    let escape = event.key == "key.keyboard.escape";
    let arrow = match event.key {
        "key.keyboard.right" | "key.keyboard.down" => Some(true),
        "key.keyboard.left" | "key.keyboard.up" => Some(false),
        _ => None,
    };
    if event.key == "key.keyboard.tab" {
        return if step_focus(host, event.modifiers & 1 != 0) { Flow::Cancel } else { Flow::Continue };
    }
    if crate::gui::is_selection(event.key) && press_focused(host) {
        return Flow::Cancel;
    }
    if COLOR.with_borrow(Option::is_some) {
        if escape {
            close_color();
            return Flow::Cancel;
        }
        let took = COLOR.with_borrow_mut(|c| c.as_mut().is_some_and(|(_, w)| w.key(host, event.key, event.modifiers)));
        if took {
            return Flow::Cancel;
        }
    }
    if WINDOW_OPEN.with(Cell::get) {
        if escape {
            close_options();
            return Flow::Cancel;
        }
        if arrow.is_some_and(|forward| slider_key(host, forward)) {
            return Flow::Cancel;
        }
    }
    let Some(forward) = arrow else { return Flow::Continue };
    let Some(player) = host.local_player() else { return Flow::Continue };
    step_selection(&local_inventory(host, player), forward);
    Flow::Cancel
}

pub fn register(r: &mut dyn Registrar) {
    r.register_key_mapping(
        mod_api::KeyRegistration::new(KEY, "key.keyboard.backslash")
            .label("key.mekanism.module_tweaker")
            .category("key.category.mekanism.main")
            .context(mod_api::KeyConflictContext::InGame),
    );
    r.menu_part(ID, Screen);
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<Open>(PayloadId("mekanism:open_module_tweaker".into()), |_, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        open(host, player);
        Ok(())
    });
    let _ = OPEN_TOKEN.set(token);
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<Set>(PayloadId("mekanism:update_module_settings".into()), |payload, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        set(host, player, &payload);
        Ok(())
    });
    let _ = SET_TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;
    use modules::Kind;

    #[test]
    fn the_off_hand_is_the_last_slot() {
        let order: Vec<u32> = slots().into_iter().map(|(i, _)| i).collect();
        assert_eq!(order, [39, 38, 37, 36, 0, 1, 2, 3, 4, 5, 6, 7, 8, 40]);
        assert_eq!((slot_at([9.0, 89.0]), slot_at([59.0, 162.0]), slot_at([40.0, 89.0])), (Some(OFFHAND), Some(0), None));
    }

    #[test]
    fn the_hotbar_stays_open_beside_the_options() {
        assert!(over_inventory([60.0, 165.0]) && over_inventory([265.0, 96.0]));
        assert!(!over_inventory([60.0, 95.0]) && !over_inventory([266.0, 165.0]) && !over_inventory([60.0, 186.0]));
        assert!(!over_window([100.0, 60.0]));
        open_options();
        assert!(over_window([100.0, 60.0]) && !over_window([60.0, 165.0]));
        open_color(Target::Hud(0), 0xFF_FF_FF, false, false);
        close_options();
        assert!(over_window([60.0, 100.0]));
        closed();
        assert!(!over_window([60.0, 100.0]));
    }

    #[test]
    fn tab_goes_through_the_top_window_then_the_screen() {
        let all = controls(false, true, true);
        assert_eq!((all[0], all[7], all.len()), (Control::Close, Control::Options, 8));
        assert_eq!(controls(true, true, false), [Control::ColorClose, Control::ColorText, Control::ColorConfirm]);
        assert!(controls(false, false, false).is_empty());
        let next = crate::gui::next_focus;
        assert_eq!([next(3, None, false), next(3, Some(2), false), next(3, Some(0), true), next(3, None, true)], [Some(0), Some(0), Some(2), Some(2)]);
        assert_eq!((next(3, Some(1), false), next(3, Some(1), true), next(0, None, false)), (Some(2), Some(0), None));
    }

    #[test]
    fn arrows_move_the_jitter_then_the_opacity() {
        let near = |step: Option<(bool, f64)>, which: bool, to: f64| step.is_some_and(|(w, v)| w == which && (v - to).abs() < 1e-9);
        assert!(near(slider_step(0.4, 50.5, true), false, 0.51));
        assert!(near(slider_step(0.4, 1.0, true), false, 0.01));
        assert!(near(slider_step(0.4, 1.0, false), true, 0.39));
        assert!(near(slider_step(0.995, 100.0, true), true, 1.0));
        assert_eq!(slider_step(1.0, 100.0, true), None);
        assert_eq!(slider_step(0.0, 1.0, false), None);
    }

    #[test]
    fn a_dragged_control_sends_its_last_value() {
        send(HEAD, 0, SETTING, 1);
        send(HEAD, 1, SETTING, 3);
        send(HEAD, 0, SETTING, 2);
        let sent: Vec<_> = PENDING.take().into_iter().map(|s| (s.slot, s.row, s.control, s.value)).collect();
        assert_eq!(sent, [(39, 1, SETTING, 3), (39, 0, SETTING, 2)]);
    }

    #[test]
    fn controls_set_switches_options_and_colours() {
        let mut c = Container::default();
        c.install(Kind::Chest, "mekanism:jetpack_unit", 2);
        c.install(Kind::Chest, "mekanism:color_modulation_unit", 1);
        assert!(apply(&mut c, 0, SETTING, 1));
        assert_eq!(c.setting("mekanism:jetpack_unit", "jetpack_mode"), Some(1));
        // Out of range: refused, nothing changes.
        assert!(!apply(&mut c, 0, SETTING, 99) && !apply(&mut c, 0, SETTING, -1));
        assert_eq!(c.setting("mekanism:jetpack_unit", "jetpack_mode"), Some(1));
        assert!(apply(&mut c, 0, ENABLED, 0));
        assert!(c.enabled("mekanism:jetpack_unit").is_none());
        assert_eq!(c.color("mekanism:color_modulation_unit", "color"), Some(0xFFFF_FFFF));
        assert!(apply(&mut c, 1, SETTING, 0x80_12_34_56_u32 as i32));
        assert_eq!(c.color("mekanism:color_modulation_unit", "color"), Some(0x80_12_34_56));
        // The colour modulation unit can't be switched off (`canDisable` false).
        assert!(!apply(&mut c, 1, ENABLED, 0));
        assert!(!apply(&mut c, 5, ENABLED, 0));
    }
}
