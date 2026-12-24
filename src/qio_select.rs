//! The QIO frequency select screen (`GuiQIOTileFrequencySelect`, `GuiQIOItemFrequencySelect` with
//! `GuiFrequencySelector` and `ColorButton`), and what it changes: a frequency's colour
//! (`QIOFrequency.color`). The frequencies themselves, their modes, makers and deletion are
//! [`crate::frequencies`]'.
//!
//! Adapted: Horizon has no second screen for a block, so it opens beside the block's own screen,
//! at Mekanism's size and with its parts where Mekanism has them; the back button closes it.
//! An "X" takes a block off its frequency (Mekanism can only delete it or pick another).

use crate::entangloporter::Key;
use crate::frequencies::{DATA, LIST, PRIVATE, PUBLIC, SCROLL_DOWN, SCROLL_UP, SHOW, TRUSTED, WINDOW_DATA, current, listed_row, mode_key, owner_line, prefix, row_text, wrap};
use crate::mb_screen::{self, inside};
use crate::teleporter::{COLORS, step_color};
use mod_api::{Compound, DrawContext, Tag};
use std::cell::{Cell, RefCell};

pub const KIND: &str = "qio";
/// World data: each frequency's colour.
const COLORS_SECTION: &str = "frequency_colors_qio";
/// `QIOFrequency.color` at first: `EnumColor.INDIGO`, registered as light blue.
const DEFAULT_COLOR: &str = "light_blue";
/// The block's colour (`TileEntityQIOComponent.lastColor`), for its tint.
pub const BLOCK_COLOR: &str = "qio_color";

/// Buttons: the colour steps. The rest are [`crate::frequencies::press`]'s.
const NEXT_COLOR: i32 = 710;
const PREVIOUS_COLOR: i32 = 711;
/// Server buttons this window answers.
pub fn is_button(id: i32) -> bool {
    matches!(id, NEXT_COLOR | PREVIOUS_COLOR) || crate::frequencies::is_button(id)
}

/// A frequency's colour, as a place in [`COLORS`].
pub fn color_of(key: &Key) -> usize {
    match crate::world_data::section(COLORS_SECTION).as_ref().and_then(|c| c.get(&key.encode().as_str().into())) {
        Some(Tag::Byte(b)) => (*b.max(&0) as usize).min(COLORS.len() - 1),
        _ => COLORS.iter().position(|(name, _)| *name == DEFAULT_COLOR).unwrap_or(0),
    }
}

fn set_color(key: &Key, color: usize) {
    let mut c = crate::world_data::section(COLORS_SECTION).unwrap_or_default();
    c.insert(key.encode().as_str().into(), Tag::Byte(color as i8));
    crate::world_data::set_section(COLORS_SECTION, c);
}

/// `key` was deleted: made again, it starts with the default colour.
pub fn forget_color(key: &Key) {
    let Some(mut c) = crate::world_data::section(COLORS_SECTION) else { return };
    if c.remove(&key.encode().as_str().into()).is_some() {
        crate::world_data::set_section(COLORS_SECTION, c);
    }
}

/// [`crate::frequencies::window_data`] with the frequency's colour over the "has one" flag (so
/// the menu's data count stays what it was).
pub fn window_data(nbt: &Compound, viewer: u128, pos: [i32; 3], name: &dyn Fn(u128) -> String) -> Vec<i32> {
    let mut d = crate::frequencies::window_data(KIND, nbt, viewer, pos, name);
    if let Some(k) = crate::frequencies::of(nbt) {
        d[6] = 1 | (color_of(&k) as i32) << 1;
    }
    d
}

/// A button of the window pressed by `player`; whether it did something. The list is
/// `viewer`'s, the block's owner.
pub fn press(nbt: &mut Compound, id: i32, player: u128, viewer: u128) -> bool {
    match id {
        NEXT_COLOR | PREVIOUS_COLOR => {
            // `PacketSetFrequencyColor`: the owner only (anyone for one whose maker isn't known).
            let Some(k) = crate::frequencies::of(nbt).filter(|k| crate::frequencies::maker(KIND, k).is_none_or(|o| o == player)) else { return false };
            set_color(&k, step_color(color_of(&k), id == NEXT_COLOR));
            true
        }
        _ => crate::frequencies::press(KIND, nbt, id, player, viewer),
    }
}

/// `TileEntityQIOComponent.onUpdateServer`, after [`crate::frequencies::prune`]: the block takes
/// its frequency's colour.
pub fn update_block(nbt: &mut Compound) {
    match crate::frequencies::of(nbt) {
        Some(k) => {
            nbt.insert(BLOCK_COLOR.into(), Tag::Byte(color_of(&k) as i8));
        }
        None => {
            nbt.remove(&BLOCK_COLOR.into());
        }
    }
}

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
    /// The name and mode picked in the list (`GuiTextScrollList.getSelection`).
    static SELECTED: RefCell<Option<(String, i32)>> = const { RefCell::new(None) };
    /// `GuiConfirmationDialog` is up.
    static CONFIRM: Cell<bool> = const { Cell::new(false) };
}

/// The screen closed: nothing is selected.
pub fn closed() {
    CONFIRM.set(false);
    SELECTED.set(None);
}

/// The selected one, while it is in sight (`d`: the frequency data): its row, name and mode, and
/// whether the list's owner made it.
fn selected(d: &[i32]) -> Option<(usize, (String, i32), bool)> {
    let picked = SELECTED.with_borrow(Clone::clone)?;
    (0..LIST).find_map(|i| listed_row(d, i).filter(|(n, m, _)| (n, m) == (&picked.0, &picked.1)).map(|(n, m, mine)| (i, (n, m), mine)))
}

/// The frequency's colour in the window data.
fn color(d: &[i32]) -> Option<(&'static str, u32)> {
    let v = *d.get(6)?;
    (v != 0).then(|| COLORS[((v >> 1).max(0) as usize).min(COLORS.len() - 1)])
}

/// The tab on a QIO screen's right edge (`GuiQIOFrequencyTab`) and the window it opens.
pub struct Window {
    pub menu: &'static str,
    pub width: f32,
}

impl Window {
    fn tab(&self) -> [f32; 4] {
        [self.width, 32.0, 24.0, 24.0]
    }
    /// `DEFAULT_IMAGE_WIDTH`, `DEFAULT_IMAGE_HEIGHT - 11`.
    fn frame(&self) -> [f32; 4] {
        [self.width + 26.0, 0.0, 176.0, 155.0]
    }
    /// A rectangle given from the window's corner.
    fn at(&self, x: f32, y: f32, w: f32, h: f32) -> [f32; 4] {
        [self.width + 26.0 + x, y, w, h]
    }
    /// A rectangle given from `GuiFrequencySelector`'s corner (27, 17).
    fn part(&self, x: f32, y: f32, w: f32, h: f32) -> [f32; 4] {
        self.at(27.0 + x, 17.0 + y, w, h)
    }
    fn back(&self) -> [f32; 4] {
        self.at(6.0, 6.0, 14.0, 14.0)
    }
    /// `publicButton`, `trustedButton` and `privateButton`.
    fn mode(&self, mode: i32) -> [f32; 4] {
        let x = match mode {
            PUBLIC => 0.0,
            TRUSTED => 42.0,
            _ => 84.0,
        };
        self.part(x, 0.0, 38.0, 20.0)
    }
    fn list(&self) -> [f32; 4] {
        self.part(0.0, 22.0, 122.0, 42.0)
    }
    fn row(&self, i: usize) -> [f32; 4] {
        self.part(1.0, 23.0 + 8.0 * i as f32, 111.0, 8.0)
    }
    fn up(&self) -> [f32; 4] {
        self.part(112.0, 23.0, 9.0, 10.0)
    }
    fn down(&self) -> [f32; 4] {
        self.part(112.0, 53.0, 9.0, 10.0)
    }
    fn leave(&self) -> [f32; 4] {
        self.part(112.0, 66.0, 10.0, 10.0)
    }
    fn field(&self) -> [f32; 4] {
        self.part(23.0, 99.0, 98.0, 11.0)
    }
    fn set(&self) -> [f32; 4] {
        self.part(0.0, 113.0, 50.0, 18.0)
    }
    fn delete(&self) -> [f32; 4] {
        self.part(52.0, 113.0, 50.0, 18.0)
    }
    fn color(&self) -> [f32; 4] {
        self.part(105.0, 114.0, 16.0, 16.0)
    }
    fn dialog(&self) -> [f32; 4] {
        self.at(13.0, 40.0, 150.0, 66.0)
    }
    fn confirm(&self) -> [f32; 4] {
        self.at(22.0, 84.0, 60.0, 16.0)
    }
    fn cancel(&self) -> [f32; 4] {
        self.at(94.0, 84.0, 60.0, 16.0)
    }

    /// A click on the tab or in the open window (`d`: the window data).
    pub fn click(&self, at: [f32; 2], right: bool, d: &[i32]) -> Option<i32> {
        let nothing = Some(crate::sides::button::NOTHING);
        if inside(at, self.tab()) {
            OPEN.with(|o| o.set(!o.get()));
            closed();
            return nothing;
        }
        if !OPEN.get() || !inside(at, self.frame()) || d.len() < WINDOW_DATA {
            crate::text_input::set_focus(self.menu, false);
            return None;
        }
        // The frequency data, after the block's position.
        let d = &d[6..];
        if CONFIRM.get() {
            // The dialog takes every click until it is answered.
            let picked = selected(d);
            if inside(at, self.cancel()) {
                CONFIRM.set(false);
            } else if inside(at, self.confirm()) {
                closed();
                return picked.filter(|(_, _, mine)| *mine).map(|(i, ..)| 205 + i as i32).or(nothing);
            }
            return nothing;
        }
        let shown = d[1] >> 2;
        if inside(at, self.field()) {
            crate::text_input::set_prefix(self.menu, prefix(shown));
            crate::text_input::set_rules(self.menu, 16, crate::frequencies::valid_char);
            crate::text_input::set_focus(self.menu, true);
            return nothing;
        }
        crate::text_input::set_focus(self.menu, false);
        if inside(at, self.back()) {
            OPEN.set(false);
            return nothing;
        }
        for mode in [PUBLIC, TRUSTED, PRIVATE] {
            if inside(at, self.mode(mode)) && mode != shown {
                SELECTED.set(None);
                return Some(SHOW + mode);
            }
        }
        if inside(at, self.color()) && d[0] != 0 {
            return Some(if right { PREVIOUS_COLOR } else { NEXT_COLOR });
        }
        if inside(at, self.leave()) && d[0] != 0 {
            return Some(199);
        }
        if inside(at, self.up()) {
            return Some(SCROLL_UP);
        }
        if inside(at, self.down()) {
            return Some(SCROLL_DOWN);
        }
        if inside(at, self.set()) {
            let i = selected(d).filter(|(_, k, _)| current(d).as_ref() != Some(k)).map(|(i, ..)| 200 + i as i32);
            return i.or(nothing);
        }
        if inside(at, self.delete()) {
            CONFIRM.set(selected(d).is_some_and(|(_, _, mine)| mine));
            return nothing;
        }
        if inside(at, self.list()) {
            let row = (0..LIST).find(|&i| inside(at, self.row(i))).and_then(|i| listed_row(d, i));
            SELECTED.set(row.map(|(name, mode, _)| (name, mode)));
        }
        nothing
    }

    pub fn tooltip(&self, host: &dyn mod_api::ClientHost, at: [f32; 2], d: &[i32], lines: &mut Vec<String>) {
        let tr = |k: &str| mb_screen::tr(host, k, &[]);
        if inside(at, self.tab()) {
            lines.push(tr("qio.mekanism.set_frequency"));
        }
        if !OPEN.get() || CONFIRM.get() || d.len() < WINDOW_DATA {
            return;
        }
        if let Some(mode) = [PUBLIC, TRUSTED, PRIVATE].into_iter().find(|m| inside(at, self.mode(*m))) {
            lines.push(tr(mode_key(mode)));
        } else if inside(at, self.color()) {
            // `ColorButton`: the colour's name, "None" without a frequency.
            lines.push(tr(&color(d).map_or("gui.mekanism.none".into(), |(name, _)| format!("color.mekanism.{name}"))));
        }
    }

    pub fn draw(&self, host: &dyn mod_api::ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], d: &[i32]) {
        if d.len() < WINDOW_DATA {
            return;
        }
        let at = |r: [f32; 4]| [origin[0] + r[0], origin[1] + r[1], r[2], r[3]];
        let tr = |k: &str| mb_screen::tr(host, k, &[]);
        let pos: [i32; 3] = std::array::from_fn(|i| (d[2 * i] << 16) | (d[2 * i + 1] & 0xFFFF));
        crate::text_input::attach(self.menu, pos, 16, crate::frequencies::valid_char);
        let t = at(self.tab());
        mb_screen::panel(draw, t);
        if !draw.sprite("mekanism:button/frequency", [0.0, 0.0, 18.0, 18.0], [t[0] + 3.0, t[1] + 3.0, 18.0, 18.0], None) {
            draw.text("F", [t[0] + 9.0, t[1] + 8.0], 0xFF_40_40_40, false);
        }
        if !OPEN.get() {
            return;
        }
        let color = color(d);
        let d = &d[6..];
        let shown = d[1] >> 2;
        crate::text_input::set_default_prefix(self.menu, prefix(shown));
        let f = at(self.frame());
        mb_screen::panel(draw, f);
        // `renderTitleTextWithOffset`, clear of the back button.
        draw.text_scaled(&tr("qio.mekanism.qio_frequency_select"), [f[0] + 23.0, f[1] + 5.0], 0xFF_40_40_40, false, 0.9);
        icon(draw, at(self.back()), "mekanism:button/back", "<", true);
        for (mode, sprite) in [(PUBLIC, "mekanism:security/button_public"), (TRUSTED, "mekanism:security/button_trusted"), (PRIVATE, "mekanism:security/button_private")] {
            icon(draw, at(self.mode(mode)), sprite, &tr(mode_key(mode)), mode != shown);
        }

        let l = at(self.list());
        draw.fill(l, 0xFF_00_00_00);
        draw.fill([l[0] + 1.0, l[1] + 1.0, l[2] - 2.0, l[3] - 2.0], 0xFF_8B_8B_8B);
        let picked = selected(d);
        for i in 0..LIST {
            let Some(text) = row_text(d, i) else { continue };
            let r = at(self.row(i));
            if picked.as_ref().is_some_and(|(p, ..)| *p == i) {
                draw.fill(r, 0xFF_5A_5A_5A);
            }
            // Long ones shrink to the row (Mekanism scrolls them).
            let scale = (18.0 / text.chars().count().max(1) as f32).clamp(0.5, 0.75);
            draw.text_scaled(&text, [r[0] + 2.0, r[1] + 1.0], 0xFF_FF_FF_FF, false, scale);
        }
        mb_screen::button(draw, at(self.up()), "^", true, 0xFF_40_40_40);
        mb_screen::button(draw, at(self.down()), "v", true, 0xFF_40_40_40);

        let now = current(d);
        let none = tr("gui.mekanism.none");
        let name = now.as_ref().map_or(none.as_str(), |(n, _)| n.as_str());
        let mode = now.as_ref().map_or(none.clone(), |(_, m)| tr(mode_key(*m)));
        let [x, y, ..] = at(self.part(0.0, 0.0, 0.0, 0.0));
        draw.text_scaled(&mb_screen::tr(host, "frequency.mekanism.format", &[name]), [x, y + 68.0], 0xFF_40_40_40, false, 0.8);
        draw.text_scaled(&owner_line(host, d), [x, y + 78.0], 0xFF_40_40_40, false, 0.8);
        draw.text_scaled(&mb_screen::tr(host, "tooltip.mekanism.security", &[&mode]), [x, y + 88.0], 0xFF_40_40_40, false, 0.8);
        mb_screen::button(draw, at(self.leave()), "X", now.is_some(), 0xFF_A0_00_00);
        draw.text_scaled(&tr("gui.mekanism.set"), [x, y + 101.0], 0xFF_40_40_40, false, 0.8);
        crate::security::field(draw, at(self.field()), self.menu);

        let can_set = picked.as_ref().is_some_and(|(_, k, _)| now.as_ref() != Some(k));
        mb_screen::button(draw, at(self.set()), &tr("button.mekanism.set"), can_set, 0xFF_40_40_40);
        mb_screen::button(draw, at(self.delete()), &tr("button.mekanism.delete"), picked.is_some_and(|(_, _, mine)| mine), 0xFF_40_40_40);
        // The colour in its slot frame; without a frequency the slot is empty.
        let c = at(self.color());
        draw.fill([c[0] - 1.0, c[1] - 1.0, 18.0, 18.0], 0xFF_37_37_37);
        draw.fill(c, color.map_or(0xFF_8B_8B_8B, |(_, rgb)| 0xFF00_0000 | rgb));

        if CONFIRM.get() {
            let r = at(self.dialog());
            mb_screen::panel(draw, r);
            for (i, line) in wrap(&tr("frequency.mekanism.delete_confirm"), 34).iter().enumerate() {
                draw.text_scaled(line, [r[0] + 6.0, r[1] + 6.0 + 9.0 * i as f32], 0xFF_40_40_40, false, 0.75);
            }
            mb_screen::button(draw, at(self.confirm()), &tr("button.mekanism.confirm"), true, 0xFF_A0_00_00);
            mb_screen::button(draw, at(self.cancel()), &tr("button.mekanism.cancel"), true, 0xFF_40_40_40);
        }
    }
}

/// An icon button (`MekanismButton.iconBuilder`); its label where the sprite is missing.
fn icon(draw: &mut dyn DrawContext, r: [f32; 4], sprite: &str, label: &str, active: bool) {
    crate::gui::button_frame(draw, r, active);
    if !draw.sprite(sprite, [0.0, 0.0, r[2], r[3]], r, None) {
        draw.text_scaled(label, [r[0] + 3.0, r[1] + r[3] / 2.0 - 3.0], 0xFF_FF_FF_FF, true, 0.7);
    }
}

/// `QIOBlockTintSource`: a placed QIO block takes its frequency's colour, white without one.
pub struct BlockTint;

/// The colour a block entity's client data holds.
fn tint(nbt: Option<&Compound>) -> u32 {
    match nbt.and_then(|c| c.get(&BLOCK_COLOR.into())) {
        Some(Tag::Byte(b)) => 0xFF00_0000 | COLORS[(b.max(&0).unsigned_abs() as usize).min(COLORS.len() - 1)].1,
        _ => 0xFFFF_FFFF,
    }
}

impl mod_api::BlockTintSource for BlockTint {
    fn color(&self, _: &mod_api::BlockState, _: &dyn mod_api::BlockMetadata) -> u32 {
        0xFFFF_FFFF
    }
    fn color_in_world(&self, _: &mod_api::BlockState, _: &dyn mod_api::BlockMetadata, level: &dyn mod_api::BlockAndTintGetter, pos: [i32; 3]) -> u32 {
        tint(level.model_data(pos))
    }
}

const _: () = assert!(WINDOW_DATA == 6 + DATA);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frequencies::{add, all, deleted, maker, prune};

    fn key(owner: Option<u128>, name: &str) -> Key {
        Key { owner, trusted: false, name: name.into() }
    }

    fn on(k: &Key) -> Compound {
        let mut c = Compound::new();
        c.insert("frequency".into(), Tag::String(k.encode().as_str().into()));
        c
    }

    fn data(nbt: &Compound, viewer: u128) -> Vec<i32> {
        window_data(nbt, viewer, [0; 3], &|_| "Someone".into())
    }

    #[test]
    fn the_owner_steps_the_colour_and_deletes() {
        let _world = crate::world_data::test_guard();
        let (me, other) = (7001, 7002);
        let k = key(None, "select-a");
        add(KIND, &k, me);
        let mut nbt = on(&k);
        assert_eq!(COLORS[color_of(&k)], ("light_blue", 0x559EFF));
        assert!(!press(&mut nbt, NEXT_COLOR, other, me));
        assert!(press(&mut nbt, NEXT_COLOR, me, me));
        let next = color_of(&k);
        assert_eq!(COLORS[next].0, "lime");
        update_block(&mut nbt);
        assert_eq!(tint(Some(&nbt)), 0xFF00_0000 | COLORS[next].1);
        assert_eq!(data(&nbt, me)[6], 1 | (next as i32) << 1);

        // Other tests' public ones may be listed too: scroll until it is in sight.
        let row = |nbt: &Compound| (0..LIST).find(|i| listed_row(&data(nbt, me)[6..], *i).is_some_and(|(n, ..)| n == k.name));
        while row(&nbt).is_none() {
            assert!(press(&mut nbt, SCROLL_DOWN, me, me));
        }
        let at = 205 + row(&nbt).unwrap() as i32;
        assert!(!press(&mut nbt, at, other, me));
        let mut elsewhere = nbt.clone();
        assert!(press(&mut nbt, at, me, me));
        assert!(crate::frequencies::of(&nbt).is_none() && deleted(KIND, &k) && !all(KIND).contains(&k));
        // Another block on it loses it on its next tick, and its tint with it.
        prune(KIND, &mut elsewhere, false);
        update_block(&mut elsewhere);
        assert!(crate::frequencies::of(&elsewhere).is_none());
        assert_eq!(tint(Some(&elsewhere)), 0xFFFF_FFFF);
        // Made again, it is its new maker's, in the default colour.
        add(KIND, &k, other);
        assert!(!deleted(KIND, &k) && maker(KIND, &k) == Some(other));
        assert_eq!(COLORS[color_of(&k)].0, DEFAULT_COLOR);
    }

    #[test]
    fn each_mode_lists_its_own() {
        let _world = crate::world_data::test_guard();
        let me = 7003;
        add(KIND, &key(Some(me), "select-mine"), me);
        add(KIND, &Key { trusted: true, ..key(Some(me), "select-trusted") }, me);
        let mut nbt = Compound::new();
        for (mode, name) in [(PRIVATE, "select-mine"), (TRUSTED, "select-trusted")] {
            assert!(press(&mut nbt, SHOW + mode, me, me));
            let d = data(&nbt, me);
            assert_eq!((d.len(), d[6], d[7] >> 2), (WINDOW_DATA, 0, mode));
            assert_eq!(listed_row(&d[6..], 0), Some((name.to_owned(), mode, true)));
            assert_eq!(listed_row(&d[6..], 1), None);
        }
    }

    #[test]
    fn clicks_select_then_set_or_delete() {
        let _world = crate::world_data::test_guard();
        let me = 7004;
        add(KIND, &key(Some(me), "select-click"), me);
        let mut nbt = Compound::new();
        press(&mut nbt, SHOW + PRIVATE, me, me);
        let d = data(&nbt, me);
        let w = Window { menu: "test", width: 176.0 };
        let mid = |r: [f32; 4]| [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0];
        let nothing = Some(crate::sides::button::NOTHING);
        assert_eq!(w.click(mid(w.set()), false, &d), None);
        assert_eq!(w.click(mid(w.tab()), false, &d), nothing);
        assert_eq!(w.click(mid(w.set()), false, &d), nothing);
        assert_eq!(w.click(mid(w.mode(PRIVATE)), false, &d), nothing);
        assert_eq!(w.click(mid(w.mode(TRUSTED)), false, &d), Some(SHOW + TRUSTED));
        assert_eq!(w.click(mid(w.row(0)), false, &d), nothing);
        assert_eq!(w.click(mid(w.set()), false, &d), Some(200));
        // Deleting asks first.
        assert_eq!(w.click(mid(w.delete()), false, &d), nothing);
        assert_eq!(w.click(mid(w.set()), false, &d), nothing);
        assert_eq!(w.click(mid(w.confirm()), false, &d), Some(205));
        assert_eq!(w.click(mid(w.color()), true, &d), nothing);
    }
}
