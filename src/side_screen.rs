//! The side configuration window (`GuiSideConfiguration`, opened from `GuiSideConfigurationTab`)
//! that machine, factory and chemical machine screens share.
//!
//! A tab on the screen's right edge opens it; it sits left of the screen (Mekanism draws it over
//! the screen, but Horizon would hand clicks there to the slots underneath). It shows the
//! transmissions the block configures as icons to pick from, the picked one's six faces in
//! Mekanism's cross (top; left, front, right; back, bottom), coloured by data type, its eject
//! state with the auto-eject button, and the clear button.
//!
//! A face click steps its type on, a right click back, a sneaking click sets it to none
//! (`SideDataButton`); auto-eject toggles ejecting; clear sets every face of the transmission
//! to none, with sneak every face of every one (`PacketBatchConfiguration`). Each press is a
//! menu button the server applies with [`crate::sides::press`]. Which transmission is shown and
//! whether the window is open live on the client only.

use crate::sides::{button, shown, DataType, Transmission};
use mod_api::{ClientHost, DrawContext};
use std::cell::Cell;

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
    static PICKED: Cell<usize> = const { Cell::new(0) };
}

/// The window's top left and size, relative to the screen's top left.
const WINDOW: [f32; 4] = [-160.0, 0.0, 156.0, 134.0];
/// The tab's size; it sits on the screen's right edge.
const TAB: [f32; 2] = [24.0, 24.0];
const FACE: f32 = 22.0;
/// Face buttons by relative side (front, left, right, back, top, bottom), from the window's top
/// left: Mekanism's cross, 14 lower for the transmission icons.
const FACES: [[f32; 2]; 6] = [[67.0, 83.0], [44.0, 83.0], [90.0, 83.0], [44.0, 106.0], [67.0, 60.0], [67.0, 106.0]];
const EJECT: [f32; 4] = [122.0, 41.0, 14.0, 14.0];
const CLEAR: [f32; 4] = [136.0, 112.0, 14.0, 14.0];
const SIDE_NAMES: [&str; 6] = ["front", "left", "right", "back", "top", "bottom"];

fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

fn tab(width: f32) -> [f32; 4] {
    [width, 6.0, TAB[0], TAB[1]]
}

fn in_window(r: [f32; 4]) -> [f32; 4] {
    [WINDOW[0] + r[0], WINDOW[1] + r[1], r[2], r[3]]
}

/// The transmissions the block configures, in Mekanism's tab order.
fn supported(d: &[i32]) -> Vec<Transmission> {
    Transmission::ALL.into_iter().filter(|t| shown(d, *t).is_some()).collect()
}

/// The transmission shown: the one picked if the block has it, else its first.
fn picked(d: &[i32]) -> Option<Transmission> {
    let all = supported(d);
    let want = Transmission::ALL[PICKED.with(Cell::get) % Transmission::ALL.len()];
    all.iter().copied().find(|t| *t == want).or_else(|| all.first().copied())
}

fn transmission_icon(k: usize) -> [f32; 4] {
    in_window([6.0 + 22.0 * k as f32, 18.0, 20.0, 20.0])
}

/// What a press at `at` (screen pixels) does: a menu button id for the server, or `None` when it
/// isn't on the tab or the open window. `d` is the block's side data.
pub fn click(d: &[i32], at: [f32; 2], right: bool, sneak: bool, width: f32) -> Option<i32> {
    if supported(d).is_empty() {
        return None;
    }
    if inside(at, tab(width)) {
        OPEN.with(|o| o.set(!o.get()));
        return Some(button::NOTHING);
    }
    if !OPEN.with(Cell::get) || !inside(at, WINDOW) {
        return None;
    }
    for (k, t) in supported(d).into_iter().enumerate() {
        if inside(at, transmission_icon(k)) {
            PICKED.with(|p| p.set(t as usize));
            return Some(button::NOTHING);
        }
    }
    let t = picked(d)?;
    let base = button::BUTTONS + 100 * t as i32;
    if inside(at, in_window(EJECT)) {
        return Some(base + button::EJECT);
    }
    if inside(at, in_window(CLEAR)) {
        return Some(base + if sneak { button::CLEAR_ALL } else { button::CLEAR });
    }
    for (face, [x, y]) in FACES.iter().enumerate() {
        if inside(at, in_window([*x, *y, FACE, FACE])) {
            let how = if sneak {
                2
            } else if right {
                1
            } else {
                0
            };
            return Some(base + 10 * face as i32 + how);
        }
    }
    Some(button::NOTHING)
}

/// The side data in a screen's menu data `data`, which starts at `offset`.
pub fn slice(data: &[i32], offset: usize) -> &[i32] {
    data.get(offset..offset + crate::sides::MENU_SLOTS).unwrap_or(&[])
}

/// [`click`] for a screen hook: the block's side data starts at `offset` of the menu data.
pub fn screen_click(host: &dyn ClientHost, event: &mod_api::ScreenClickEvent<'_>, offset: usize, width: f32) -> Option<i32> {
    click(slice(event.data, offset), event.at, event.right, sneaking(host), width)
}

/// [`tooltip`] for a screen hook.
pub fn screen_tooltip(host: &dyn ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>, offset: usize, width: f32) {
    let lines = tooltip(host, slice(event.data, offset), event.at, width);
    event.lines.extend(lines);
}

/// [`draw`] for a screen hook.
pub fn screen_draw(host: &dyn ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>, offset: usize, width: f32) {
    let d = slice(event.data, offset);
    draw(host, &mut *event.draw, event.origin, width, d);
}

/// Whether the sneak key is held, which turns a face click into "none" and clear into clear all.
pub fn sneaking(host: &dyn ClientHost) -> bool {
    host.mapping("key.sneak").ok().flatten().is_some_and(|m| m.down)
}

/// Tooltip lines for a hover at `at`: the face's side and type, or the buttons' names.
pub fn tooltip(host: &dyn ClientHost, d: &[i32], at: [f32; 2], width: f32) -> Vec<String> {
    let tr = |key: &str| host.translate(key).unwrap_or_else(|| key.to_owned());
    if supported(d).is_empty() {
        return Vec::new();
    }
    if inside(at, tab(width)) {
        return vec![tr("configuration.mekanism.side")];
    }
    if !OPEN.with(Cell::get) {
        return Vec::new();
    }
    for (k, t) in supported(d).into_iter().enumerate() {
        if inside(at, transmission_icon(k)) {
            return vec![tr(&format!("transmission.mekanism.{}", t.lang()))];
        }
    }
    let Some(t) = picked(d) else { return Vec::new() };
    let Some((faces, _, can_eject)) = shown(d, t) else { return Vec::new() };
    if inside(at, in_window(EJECT)) {
        return vec![tr(if can_eject { "auto.mekanism.eject" } else { "configuration.mekanism.no_eject.tooltip" })];
    }
    if inside(at, in_window(CLEAR)) {
        return vec![tr("configuration.mekanism.side.clear")];
    }
    for (face, [x, y]) in FACES.iter().enumerate() {
        if inside(at, in_window([*x, *y, FACE, FACE])) {
            return vec![tr(&format!("side.mekanism.{}", SIDE_NAMES[face])), tr(&format!("side_data.mekanism.{}", faces[face].name()))];
        }
    }
    Vec::new()
}

/// Draws the tab, and the window when open, for a screen `width` wide at `origin`.
pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], width: f32, d: &[i32]) {
    let all = supported(d);
    if all.is_empty() {
        return;
    }
    let [ox, oy] = origin;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let t = tab(width);
    panel(draw, at(t));
    draw.sprite("mekanism:button/configuration", [0.0, 0.0, 18.0, 18.0], at([t[0] + 3.0, t[1] + 3.0, 18.0, 18.0]), None);
    if !OPEN.with(Cell::get) {
        return;
    }
    let Some(current) = picked(d) else { return };
    let Some((faces, ejecting, can_eject)) = shown(d, current) else { return };
    let tr = |key: &str| host.translate(key).unwrap_or_else(|| key.to_owned());
    panel(draw, at(WINDOW));
    let name = tr(&format!("transmission.mekanism.{}", current.lang()));
    let title = tr("configuration.mekanism.config_type").replace("%1$s", &name).replace("%s", &name);
    draw.text_scaled(&title, [ox + WINDOW[0] + 6.0, oy + WINDOW[1] + 6.0], 0xFF_40_40_40, false, 0.8);
    for (k, t) in all.iter().enumerate() {
        let r = at(transmission_icon(k));
        draw.fill(r, if *t == current { 0xFF_FF_FF_FF } else { 0xFF_8B_8B_8B });
        if !draw.sprite(&format!("mekanism:transmission/{}", t.lang()), [0.0, 0.0, 18.0, 18.0], [r[0] + 1.0, r[1] + 1.0, 18.0, 18.0], None) {
            draw.text_scaled(&name_initial(&tr(&format!("transmission.mekanism.{}", t.lang()))), [r[0] + 6.0, r[1] + 6.0], 0xFF_40_40_40, false, 0.8);
        }
    }
    // The eject readout (`GuiInnerScreen`) and its button.
    let screen = at(in_window([38.0, 42.0, 80.0, 12.0]));
    draw.fill(screen, 0xFF_1A_2A_1A);
    let on = tr(if ejecting { "boolean.mekanism.on" } else { "boolean.mekanism.off" });
    let line = if can_eject { tr("gui.mekanism.eject").replace("%1$s", &on).replace("%s", &on) } else { tr("configuration.mekanism.no_eject") };
    draw.text_scaled(&line, [screen[0] + 3.0, screen[1] + 3.0], 0xFF_3C_FE_9A, false, 0.65);
    icon_button(draw, at(in_window(EJECT)), "mekanism:button/auto_eject", can_eject);
    icon_button(draw, at(in_window(CLEAR)), "mekanism:button/clear_sides", true);
    for (face, [x, y]) in FACES.iter().enumerate() {
        let r = at(in_window([*x, *y, FACE, FACE]));
        draw.fill(r, 0xFF_37_37_37);
        draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], faces[face].argb());
        let letter = name_initial(&tr(&format!("side.mekanism.{}", SIDE_NAMES[face])));
        draw.text_scaled(&letter, [r[0] + 8.0, r[1] + 7.0], 0xFF_FF_FF_FF, true, 0.9);
    }
    let slots = tr("configuration.mekanism.slots");
    draw.text_scaled(&slots, [ox + WINDOW[0] + 6.0, oy + WINDOW[1] + 122.0], 0xFF_40_40_40, false, 0.6);
}

fn name_initial(s: &str) -> String {
    s.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default()
}

fn panel(draw: &mut dyn DrawContext, r: [f32; 4]) {
    let mut ok = true;
    for (src, to) in crate::gui::nine_slice([16.0, 16.0], 4.0, r) {
        ok &= draw.sprite("mekanism:base", src, to, None);
    }
    if !ok {
        draw.fill(r, 0xFF_C6_C6_C6);
    }
}

fn icon_button(draw: &mut dyn DrawContext, r: [f32; 4], sprite: &str, active: bool) {
    draw.fill(r, if active { 0xFF_8B_8B_8B } else { 0xFF_55_55_55 });
    if !draw.sprite(sprite, [0.0, 0.0, 14.0, 14.0], r, None) {
        draw.fill([r[0] + 4.0, r[1] + 4.0, r[2] - 8.0, r[3] - 8.0], 0xFF_37_37_37);
    }
}

impl DataType {
    /// The data type's colour as ARGB (`DataType.getColor`).
    pub fn argb(self) -> u32 {
        let hex = self.rgb().trim_start_matches('#');
        0xFF00_0000 | u32::from_str_radix(hex, 16).unwrap_or(0xCF_CF_CF)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sides::{menu_data, press, BlockSides, ChemSides, ItemSlots};
    use mod_api::Compound;
    use std::sync::Arc;

    fn machine() -> BlockSides {
        BlockSides {
            items: Some(Arc::new(ItemSlots { inputs: vec![0], outputs: vec![2], energy: 3, extra: Some(1), cube: false })),
            chem: crate::sides::chem_config("mekanism:purification_chamber").map(Arc::new),
            fluid: None::<Arc<ChemSides>>,
            energy: true,
            qe: false,
        }
    }

    #[test]
    fn the_window_reads_what_the_menu_data_says() {
        let sides = machine();
        let d = menu_data(&Compound::new(), &sides);
        assert!(d.iter().all(|v| (0..0x8000).contains(v)), "fits a signed short");
        let (items, eject, can) = shown(&d, Transmission::Item).unwrap();
        assert_eq!(items, ItemSlots { inputs: vec![0], outputs: vec![2], energy: 3, extra: Some(1), cube: false }.defaults());
        assert!(!eject && can, "items can eject and don't by default");
        let (_, _, can) = shown(&d, Transmission::Chemical).unwrap();
        assert!(!can, "an input-only chemical configuration can't eject");
        assert!(shown(&d, Transmission::Fluid).is_none());
        assert!(shown(&d, Transmission::Heat).is_none());
        assert_eq!(supported(&d), vec![Transmission::Item, Transmission::Chemical, Transmission::Energy]);
    }

    #[test]
    fn face_buttons_step_back_clear_and_eject() {
        let sides = machine();
        let mut data = Compound::new();
        let item = button::BUTTONS + 100 * Transmission::Item as i32;
        // The front (an input) steps on to output, back to input, then to none.
        assert!(press(&mut data, &sides, item));
        let faces = |data: &Compound| shown(&menu_data(data, &sides), Transmission::Item).unwrap().0;
        assert_eq!(faces(&data)[0], DataType::Output);
        press(&mut data, &sides, item + 1);
        assert_eq!(faces(&data)[0], DataType::Input);
        press(&mut data, &sides, item + 2);
        assert_eq!(faces(&data)[0], DataType::None);
        // The bottom (extra) steps back to energy.
        press(&mut data, &sides, item + 10 * 5 + 1);
        assert_eq!(faces(&data)[5], DataType::Energy, "bottom (extra) back to energy");
        press(&mut data, &sides, item + button::EJECT);
        assert!(shown(&menu_data(&data, &sides), Transmission::Item).unwrap().1);
        assert!(crate::sides::ejecting(&data, Transmission::Item, false));
        press(&mut data, &sides, item + button::CLEAR);
        assert_eq!(faces(&data), [DataType::None; 6]);
        press(&mut data, &sides, button::BUTTONS + 100 * Transmission::Energy as i32 + button::CLEAR_ALL);
        assert_eq!(shown(&menu_data(&data, &sides), Transmission::Energy).unwrap().0, [DataType::None; 6]);
        assert!(!press(&mut data, &sides, 5), "other buttons pass");
    }

    #[test]
    fn clicks_find_the_tab_icons_faces_and_buttons() {
        let d = menu_data(&Compound::new(), &machine());
        OPEN.with(|o| o.set(false));
        assert_eq!(click(&d, [80.0, 80.0], false, false, 176.0), None, "a closed window takes nothing");
        assert_eq!(click(&d, [180.0, 10.0], false, false, 176.0), Some(button::NOTHING));
        assert!(OPEN.with(Cell::get));
        // The second icon is chemicals.
        assert_eq!(click(&d, [WINDOW[0] + 30.0, 25.0], false, false, 176.0), Some(button::NOTHING));
        assert_eq!(picked(&d), Some(Transmission::Chemical));
        let chem = button::BUTTONS + 100 * Transmission::Chemical as i32;
        let [fx, fy] = FACES[4];
        assert_eq!(click(&d, [WINDOW[0] + fx + 3.0, fy + 3.0], true, false, 176.0), Some(chem + 41));
        assert_eq!(click(&d, [WINDOW[0] + CLEAR[0] + 1.0, CLEAR[1] + 1.0], false, true, 176.0), Some(chem + button::CLEAR_ALL));
        assert_eq!(click(&d, [WINDOW[0] + 2.0, 2.0], false, false, 176.0), Some(button::NOTHING), "the window swallows its clicks");
        assert_eq!(click(&d, [180.0, 10.0], false, false, 176.0), Some(button::NOTHING));
        assert!(!OPEN.with(Cell::get));
    }
}
