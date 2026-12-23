//! The Module Tweaker (`MekanismKeyHandler.moduleTweakerKey`, `GuiModuleTweaker`,
//! `ModuleTweakerContainer`, `GuiMekaSuitHelmetOptions`).
//!
//! The backslash key, with a module item (MekaSuit piece, Meka-Tool) worn, in the hotbar or in
//! the off hand, opens Mekanism's tweaker: the armour slots down the left (head to feet), the
//! off hand under them and the hotbar along the bottom, each module item selectable and the
//! others greyed (`isTweakableItem`); the selected item's module list (`GuiModuleScrollList`);
//! the selected module's controls (`GuiModuleScreen`: enabled, mode key, every setting) with
//! the player in their armour under them; and for a MekaSuit helmet the Options button, whose
//! window (`GuiMekaSuitHelmetOptions`) sets the HUD's three colours, its opacity and jitter and
//! the compass, kept as the client settings the HUD reads (`settings.rs`). Up and down, left
//! and right step the selected item as in Mekanism.
//!
//! Adapted: settings are buttons (left click forward, right click back) instead of Mekanism's
//! sliders and dropdowns; colours (the colour modulation unit's and the HUD's) step through
//! [`modules::PALETTE`] instead of a colour picker; the preview is the player as they stand
//! (Mekanism: an armour stand showing the selected piece). The menu is a mod menu with no
//! block: its one slot and the player's inventory sit off the screen, which draws the
//! items itself.

use crate::modules::{self, Cfg, Container};
use mod_api::{ClientHost, EquipmentSlot, Flow, ItemStack, MenuReplace, PayloadCodec, PayloadId, Registrar, ServerHost, Text, ToServer};
use std::cell::Cell;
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
    out.push((OFFHAND, [8.0, 16.0 + 18.0 * 4.0]));
    out.extend((0..9).map(|i| (i, [58.0 + 18.0 * i as f32, 161.0])));
    out
}
const LIST: [f32; 4] = [30.0, 20.0, 116.0, 114.0];
const ROW: f32 = 9.0;
const PANEL: [f32; 4] = [150.0, 20.0, 108.0, 134.0];
const CONTROL_H: f32 = 13.0;
const PREVIEW: [f32; 4] = [150.0, 96.0, 108.0, 58.0];
const OPTIONS: [f32; 4] = [31.0, 137.0, 118.0, 16.0];
/// `GuiMekaSuitHelmetOptions`: 140 × 140, centred.
const WINDOW: [f32; 4] = [(W - 140.0) / 2.0, (H - 140.0) / 2.0, 140.0, 140.0];
const CLOSE: [f32; 4] = [6.0, 6.0, 8.0, 8.0];
const SWATCHES: [f32; 3] = [12.0, 61.0, 110.0];
const SWATCH_Y: f32 = 32.0;
const OPACITY: [f32; 4] = [10.0, 62.0, 120.0, 10.0];
const JITTER: [f32; 4] = [10.0, 87.0, 120.0, 10.0];
const COMPASS: [f32; 4] = [7.0, 112.0, 126.0, 16.0];

/// Server buttons: `BASE + slot * SLOT + row * ROW_STEP + control`, plus [`BACK`] for a right
/// click. Controls: 0 enabled, 1 mode key, 2.. the module's settings in config order.
const BASE: i32 = 1_000_000;
const SLOT: i32 = 100_000;
const ROW_STEP: i32 = 1_000;
const BACK: i32 = 500;
const ENABLED: i32 = 0;
const MODE_KEY: i32 = 1;
const SETTING: i32 = 2;

/// `PacketOpenGui(MODULE_TWEAKER)`.
#[derive(PayloadCodec)]
pub struct Open {
    unused: u8,
}

static OPEN_TOKEN: OnceLock<ToServer<Open>> = OnceLock::new();
static MENU_KEY: OnceLock<mod_api::MenuKey> = OnceLock::new();

thread_local! {
    static SELECTED: Cell<Option<u32>> = const { Cell::new(None) };
    static ROW_SELECTED: Cell<Option<usize>> = const { Cell::new(None) };
    static WINDOW_OPEN: Cell<bool> = const { Cell::new(false) };
}

/// The module item's settings the screen shows for a module with `amount` installed.
pub fn settings(def: &modules::Def, amount: u8) -> Vec<&'static Cfg> {
    def.configs.iter().filter(|c| c.present(amount)).collect()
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

/// The button id for `control` of module `row` of the item in inventory slot `slot`.
pub fn encode(slot: u32, row: usize, control: i32, back: bool) -> i32 {
    BASE + slot as i32 * SLOT + row as i32 * ROW_STEP + control + if back { BACK } else { 0 }
}

/// [`encode`] read back.
pub fn decode(id: i32) -> Option<(u32, usize, i32, bool)> {
    if id < BASE {
        return None;
    }
    let rest = id - BASE;
    let slot = (rest / SLOT) as u32;
    let row = ((rest % SLOT) / ROW_STEP) as usize;
    let c = rest % ROW_STEP;
    let (control, back) = if c >= BACK { (c - BACK, true) } else { (c, false) };
    (slot <= OFFHAND).then_some((slot, row, control, back))
}

/// What a control does to module `row` of container `c`; false when nothing changed.
pub fn apply(c: &mut Container, row: usize, control: i32, back: bool) -> bool {
    let Some(m) = c.modules.get(row).cloned() else { return false };
    let Some(def) = m.def() else { return false };
    match control {
        ENABLED if def.can_disable => c.set_enabled(&m.id, !m.enabled),
        MODE_KEY if def.mode_key => c.set_mode_key(&m.id, !m.mode_key),
        s if s >= SETTING => {
            let Some(cfg) = settings(def, m.amount).get((s - SETTING) as usize).copied() else { return false };
            let shift = if back { -1 } else { 1 };
            match cfg {
                Cfg::Color { .. } => c.step_color(&m.id, cfg.name(), shift),
                _ => c.cycle(&m.id, cfg.name(), shift),
            }
        }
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
    while host.consume_click(crate::MOD_ID, KEY) {
        let Some(player) = host.local_player() else { continue };
        if !local_inventory(&*host, player).iter().any(|(i, s)| (*i < 9 || *i >= 36) && tweakable(s)) {
            continue;
        }
        SELECTED.with(|s| s.set(None));
        ROW_SELECTED.with(|r| r.set(None));
        WINDOW_OPEN.with(|w| w.set(false));
        if let Some(token) = OPEN_TOKEN.get() {
            let _ = token.send(host, &Open { unused: 0 });
        }
    }
}

fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

fn tr(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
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
    ROW_SELECTED.with(|r| r.set(None));
}

fn control_rect(i: usize) -> [f32; 4] {
    [PANEL[0], PANEL[1] + (CONTROL_H + 1.0) * i as f32, PANEL[2], CONTROL_H]
}

/// The controls the selected module shows: (control id, label key or text, current value text).
fn controls(host: &dyn ClientHost, c: &Container, row: usize) -> Vec<(i32, String, Option<u32>)> {
    let Some(m) = c.modules.get(row) else { return Vec::new() };
    let Some(def) = m.def() else { return Vec::new() };
    let on = |b: bool| tr(host, if b { "boolean.mekanism.on" } else { "boolean.mekanism.off" });
    let mut out = Vec::new();
    if def.can_disable {
        out.push((ENABLED, format!("{}: {}", tr(host, "module.mekanism.enabled"), on(m.enabled)), None));
    }
    if def.mode_key {
        out.push((MODE_KEY, format!("{}: {}", tr(host, "module.mekanism.handle_mode_change"), on(m.mode_key)), None));
    }
    for (i, cfg) in settings(def, m.amount).into_iter().enumerate() {
        let name = tr(host, &format!("module.mekanism.{}", cfg.name()));
        match cfg {
            Cfg::Color { .. } => out.push((SETTING + i as i32, name, c.color(&m.id, cfg.name()))),
            _ => {
                let value = modules::value_label(cfg.name(), c.setting(&m.id, cfg.name()).unwrap_or(0));
                let value = match value.strip_prefix('#') {
                    Some(key) => tr(host, key),
                    None => value,
                };
                out.push((SETTING + i as i32, format!("{name}: {value}"), None));
            }
        }
    }
    out
}

fn is_helmet(host: &dyn ClientHost, stack: &ItemStack) -> bool {
    stack.item().id(host) == "mekanism:mekasuit_helmet"
}

/// The helmet options' values (`MekanismConfig.client`).
fn hud_colors(host: &dyn ClientHost) -> [u32; 3] {
    use crate::settings::{HUD_COLOR, HUD_DANGER_COLOR, HUD_WARNING_COLOR, client_color};
    [client_color(host, HUD_COLOR, 0x40_F5_F0), client_color(host, HUD_WARNING_COLOR, 0xFF_DD_4F), client_color(host, HUD_DANGER_COLOR, 0xFF_38_3C)]
}

fn draw_options(host: &dyn ClientHost, draw: &mut dyn mod_api::DrawContext, origin: [f32; 2]) {
    let [ox, oy] = origin;
    let win = [ox + WINDOW[0], oy + WINDOW[1], WINDOW[2], WINDOW[3]];
    let at = |r: [f32; 4]| [win[0] + r[0], win[1] + r[1], r[2], r[3]];
    crate::gui::window(draw, win);
    let close = at(CLOSE);
    if !draw.sprite("mekanism:button/close", [0.0, 0.0, 12.0, 12.0], close, None) {
        draw.text("x", [close[0] + 1.0, close[1]], crate::gui::TEXT, false);
    }
    let title = tr(host, "gui.mekanism.helmet_options");
    let w = draw.text_width(&title);
    draw.text(&title, [win[0] + (win[2] - w) / 2.0, win[1] + 6.0], crate::gui::TEXT, false);
    draw.text(&tr(host, "gui.mekanism.hud_overlay"), [win[0] + 7.0, win[1] + 20.0], crate::gui::TEXT, false);
    for ((x, color), label) in SWATCHES.iter().zip(hud_colors(host)).zip(["gui.mekanism.default", "gui.mekanism.warning", "gui.mekanism.danger"]) {
        let r = at([*x, SWATCH_Y, 18.0, 18.0]);
        crate::gui::slot_frame(draw, [r[0] + 1.0, r[1] + 1.0], crate::gui::SlotKind::Normal);
        draw.fill([r[0] + 2.0, r[1] + 2.0, 14.0, 14.0], 0xFF_00_00_00 | color);
        let text = tr(host, label);
        let tw = draw.text_width(&text) * 0.8;
        draw.text_scaled(&text, [r[0] + 9.0 - tw / 2.0, win[1] + 52.0], crate::gui::TEXT, false, 0.8);
    }
    let opacity = crate::settings::client_f64(host, crate::settings::HUD_OPACITY, 0.4).clamp(0.0, 1.0);
    let jitter = crate::settings::client_f64(host, crate::settings::HUD_JITTER, 6.0).clamp(1.0, 100.0);
    for (r, value, label) in [
        (OPACITY, opacity, tr(host, "gui.mekanism.opacity").replace("%1$s", &((opacity * 100.0).round() as i64).to_string())),
        (JITTER, (jitter - 1.0) / 99.0, tr(host, "gui.mekanism.jitter").replace("%1$s", &(jitter as i64).to_string())),
    ] {
        let s = at(r);
        crate::gui::holder(draw, s);
        let knob = s[0] + 1.0 + (s[2] - 6.0) * value as f32;
        draw.fill([knob, s[1] + 1.0, 4.0, s[3] - 2.0], 0xFF_3C_FE_9A);
        let label = label.replace("%%", "%");
        let tw = draw.text_width(&label) * 0.8;
        draw.text_scaled(&label, [win[0] + (win[2] - tw) / 2.0, s[1] + 13.0], crate::gui::TEXT, false, 0.8);
    }
    let compass = crate::settings::client_bool(host, crate::settings::HUD_COMPASS, true);
    let on = tr(host, if compass { "boolean.mekanism.on" } else { "boolean.mekanism.off" });
    crate::mb_screen::button(draw, at(COMPASS), &format!("{}: {on}", tr(host, "gui.mekanism.compass")), true, 0xFF_40_40_40);
}

/// A press inside the open options window (relative to the screen): it changes the settings.
fn options_click(host: &dyn ClientHost, at: [f32; 2], right: bool) {
    use crate::settings as s;
    let rel = [at[0] - WINDOW[0], at[1] - WINDOW[1]];
    if inside(rel, CLOSE) {
        WINDOW_OPEN.with(|w| w.set(false));
        return;
    }
    let keys = [s::HUD_COLOR, s::HUD_WARNING_COLOR, s::HUD_DANGER_COLOR];
    for ((x, key), now) in SWATCHES.iter().zip(keys).zip(hud_colors(host)) {
        if inside(rel, [*x, SWATCH_Y, 18.0, 18.0]) {
            let palette = modules::PALETTE.map(|c| c & 0xFF_FF_FF);
            let i = palette.iter().position(|c| *c == now).map_or(-1, |i| i as i32);
            let next = palette[(i + if right { -1 } else { 1 }).rem_euclid(palette.len() as i32) as usize];
            host.set_setting(crate::MOD_ID, key, &format!("#{next:06X}"));
            return;
        }
    }
    let fraction = |r: [f32; 4]| ((rel[0] - r[0] - 3.0) / (r[2] - 6.0)).clamp(0.0, 1.0) as f64;
    if inside(rel, OPACITY) {
        host.set_setting(crate::MOD_ID, s::HUD_OPACITY, &format!("{:.2}", (fraction(OPACITY) * 20.0).round() / 20.0));
    } else if inside(rel, JITTER) {
        host.set_setting(crate::MOD_ID, s::HUD_JITTER, &format!("{}", (99.0 * fraction(JITTER) + 1.0).round()));
    } else if inside(rel, COMPASS) {
        s::toggle_client(host, s::HUD_COMPASS, true);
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
        let nothing = Some(crate::sides::button::NOTHING);
        let at = event.at;
        if WINDOW_OPEN.with(Cell::get) {
            if inside(at, WINDOW) {
                options_click(host, at, event.right);
            }
            return nothing;
        }
        let player = host.local_player()?;
        let all = local_inventory(host, player);
        for (slot, p) in slots() {
            if inside(at, [p[0] - 1.0, p[1] - 1.0, 18.0, 18.0]) {
                if stack_in(&all, slot).is_some_and(tweakable) {
                    SELECTED.with(|s| s.set(Some(slot)));
                    ROW_SELECTED.with(|r| r.set(None));
                    let _ = host.play_local_sound(&mod_api::SoundPlay::ui("mekanism:gui.digital_beep_on"), 0);
                }
                return nothing;
            }
        }
        let slot = selected(&all)?;
        let stack = stack_in(&all, slot)?;
        if inside(at, OPTIONS) {
            if is_helmet(host, stack) {
                WINDOW_OPEN.with(|w| w.set(true));
            }
            return nothing;
        }
        let c = Container::of(stack);
        if inside(at, LIST) {
            let row = ((at[1] - LIST[1] - 1.0) / ROW).floor().max(0.0) as usize;
            if row < c.modules.len() {
                ROW_SELECTED.with(|r| r.set(Some(row)));
            }
            return nothing;
        }
        let row = ROW_SELECTED.with(Cell::get)?;
        let id = controls(host, &c, row).into_iter().enumerate().find(|(i, _)| inside(at, control_rect(*i))).map(|(_, (id, _, _))| id)?;
        Some(encode(slot, row, id, event.right))
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let draw = &mut *event.draw;
        crate::gui::window(draw, [ox, oy, W, H]);
        // `renderTitleTextWithOffset(24)`: centred right of the armour column.
        let title = tr(host, "module.mekanism.module_tweaker");
        let w = draw.text_width(&title);
        draw.text(&title, [ox + 24.0 + (W - 24.0 - w) / 2.0, oy + 6.0], crate::gui::TEXT, false);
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
        let list = at(LIST);
        crate::gui::holder(draw, list);
        crate::gui::holder(draw, at([30.0, 136.0, 120.0, 18.0]));
        let stack = sel.and_then(|s| stack_in(&all, s));
        let helmet = stack.is_some_and(|s| is_helmet(host, s));
        crate::mb_screen::button(draw, at(OPTIONS), &tr(host, "button.mekanism.options"), helmet, 0xFF_40_40_40);
        crate::gui::holder(draw, at(PANEL));
        let Some(stack) = stack else { return };
        let c = Container::of(stack);
        let row = ROW_SELECTED.with(Cell::get).filter(|r| *r < c.modules.len());
        if c.modules.is_empty() {
            draw.text_scaled(&tr(host, "module.mekanism.installed.none"), [list[0] + 3.0, list[1] + 3.0], crate::gui::TEXT, false, 0.6);
        }
        for (i, m) in c.modules.iter().enumerate().take((LIST[3] / ROW) as usize) {
            let Some(def) = m.def() else { continue };
            let y = list[1] + 1.0 + ROW * i as f32;
            if row == Some(i) {
                draw.fill([list[0] + 1.0, y, list[2] - 2.0, ROW], 0xFF_89_89_89);
            }
            let color = if m.enabled { crate::gui::TEXT } else { 0xFF_8A_8A_8A };
            let name = tr(host, &format!("module.{}.{}", def.namespace(), def.path()));
            draw.text_scaled(&name, [list[0] + 3.0, y + 2.0], color, false, 0.6);
            draw.text_scaled(&format!("x{}", m.amount), [list[0] + list[2] - 14.0, y + 2.0], color, false, 0.6);
        }
        if let Some(row) = row {
            for (i, (_, label, color)) in controls(host, &c, row).into_iter().enumerate() {
                let r = at(control_rect(i));
                crate::mb_screen::button(draw, r, &label, true, 0xFF_40_40_40);
                if let Some(argb) = color {
                    draw.fill([r[0] + r[2] - 12.0, r[1] + 2.0, 10.0, r[3] - 4.0], argb | 0xFF_00_00_00);
                }
            }
        }
        // The player in their armour (`ArmorPreview`).
        let p = at(PREVIEW);
        let view = mod_api::GuiEntityView::new([p[0], p[1], p[0] + p[2], p[1] + p[3]], 24.0, 0.0625, mod_api::GuiEntityLook::Turned { yaw: 210.0, pitch: 0.0 });
        let _ = draw.entity(&mod_api::GuiEntity::existing(player.entity()), view);
        if WINDOW_OPEN.with(Cell::get) {
            draw_options(host, draw, event.origin);
        }
    }

    fn menu_button_click(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonClickEvent<'_>) {
        let Some((slot, row, control, back)) = decode(event.context.id) else { return };
        let Some(player) = host.player(event.context.player) else { return };
        let all = inventory(&*host, player);
        let Some(stack) = stack_in(&all, slot).filter(|s| tweakable(s)).cloned() else { return };
        let mut c = Container::of(&stack);
        if apply(&mut c, row, control, back) {
            let _ = player.set_inventory_slot(host, slot, Some(modules::rewrite(&stack, &c)));
        }
    }
}

/// Arrow keys step the selected item (`GuiModuleTweaker.keyPressed`).
pub fn key_pressed(host: &dyn ClientHost, event: &mut mod_api::ScreenKeyPressedPreEvent<'_>) -> Flow {
    if event.screen.menu != Some(ID) || WINDOW_OPEN.with(Cell::get) {
        return Flow::Continue;
    }
    let forward = match event.key {
        "key.keyboard.right" | "key.keyboard.down" => true,
        "key.keyboard.left" | "key.keyboard.up" => false,
        _ => return Flow::Continue,
    };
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use modules::Kind;

    #[test]
    fn buttons_encode_and_decode() {
        for (slot, row, control, back) in [(HEAD, 0, ENABLED, false), (OFFHAND, 9, SETTING + 3, true), (8, 4, MODE_KEY, false)] {
            assert_eq!(decode(encode(slot, row, control, back)), Some((slot, row, control, back)));
        }
        assert_eq!(decode(crate::sides::button::NOTHING), None);
    }

    #[test]
    fn controls_toggle_step_and_colour() {
        let mut c = Container::default();
        c.install(Kind::Chest, "mekanism:jetpack_unit", 2);
        c.install(Kind::Chest, "mekanism:color_modulation_unit", 1);
        assert!(apply(&mut c, 0, SETTING, false));
        assert_eq!(c.setting("mekanism:jetpack_unit", "jetpack_mode"), Some(1));
        assert!(apply(&mut c, 0, SETTING, true));
        assert_eq!(c.setting("mekanism:jetpack_unit", "jetpack_mode"), Some(0));
        assert!(apply(&mut c, 0, ENABLED, false));
        assert!(c.enabled("mekanism:jetpack_unit").is_none());
        assert_eq!(c.color("mekanism:color_modulation_unit", "color"), Some(0xFFFF_FFFF));
        assert!(apply(&mut c, 1, SETTING, false));
        assert_eq!(c.color("mekanism:color_modulation_unit", "color"), Some(modules::PALETTE[1]));
        assert!(apply(&mut c, 1, SETTING, true) && apply(&mut c, 1, SETTING, true));
        assert_eq!(c.color("mekanism:color_modulation_unit", "color"), Some(*modules::PALETTE.last().unwrap()));
        // The colour modulation unit can't be switched off (`canDisable` false).
        assert!(!apply(&mut c, 1, ENABLED, false));
        assert!(!apply(&mut c, 5, ENABLED, false));
    }
}
