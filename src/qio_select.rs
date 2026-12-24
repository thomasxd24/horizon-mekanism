//! The QIO frequency select screen (`GuiQIOTileFrequencySelect`, `GuiQIOItemFrequencySelect` with
//! `GuiFrequencySelector` and `ColorButton`), and what it changes: a frequency's colour
//! (`QIOFrequency.color`), and deleting one.
//!
//! Adapted: Horizon has no second screen for a block, so it opens beside the block's own screen,
//! at Mekanism's size and with its parts where Mekanism has them; the back button closes it.
//! There is no trusted mode (this port's frequencies are public or private), no owner line, and
//! an "X" takes a block off its frequency (Mekanism can only delete it or pick another).

use crate::entangloporter::Key;
use crate::frequencies::{DATA, LIST, NAME, SCROLL_DOWN, SCROLL_UP, WINDOW_DATA};
use crate::mb_screen::{self, inside};
use crate::teleporter::{COLORS, step_color};
use mod_api::{Compound, DrawContext, Tag};
use std::cell::{Cell, RefCell};

const KIND: &str = "qio";
/// World data: each frequency's colour, who made it, and the deleted ones (a block still naming
/// one has no frequency until someone makes it again).
const COLORS_SECTION: &str = "frequency_colors_qio";
const OWNERS_SECTION: &str = "frequency_owners_qio";
const DELETED_SECTION: &str = "frequency_deleted_qio";
/// `QIOFrequency.color` at first: `EnumColor.INDIGO`, registered as light blue.
const DEFAULT_COLOR: &str = "light_blue";
/// Which list a block shows (`GuiFrequencySelector.securityMode`), saved on it as the scroll is.
const PRIVATE: &str = "frequency_private";
/// The block's colour (`TileEntityQIOComponent.lastColor`), for its tint.
pub const BLOCK_COLOR: &str = "qio_color";

/// Buttons: 700 + i deletes listed one i, the colour steps, the public and private lists. The
/// rest are [`crate::frequencies::press_in`]'s.
const DELETE: i32 = 700;
const NEXT_COLOR: i32 = 710;
const PREVIOUS_COLOR: i32 = 711;
const SHOW_PUBLIC: i32 = 720;
const SHOW_PRIVATE: i32 = 721;
/// Server buttons this window answers (199 and 200 + i leave and pick).
pub fn is_button(id: i32) -> bool {
    matches!(id, SCROLL_UP | SCROLL_DOWN | NEXT_COLOR | PREVIOUS_COLOR | SHOW_PUBLIC | SHOW_PRIVATE | 199..210) || (DELETE..DELETE + LIST as i32).contains(&id)
}

/// The first listed entry in the window data, and the flags kept in an entry's first value over
/// its kind (1 private, 2 public).
const D_LIST: usize = 6 + 2 + NAME;
const KIND_BITS: i32 = 3;
const DELETABLE: i32 = 4;
/// On the first entry, even when empty: the private list is shown.
const PRIVATE_LIST: i32 = 8;

fn get(section: &str, key: &Key) -> Option<Tag> {
    crate::world_data::section(section)?.get(&key.encode().as_str().into()).cloned()
}

fn put(section: &str, key: &Key, value: Option<Tag>) {
    let mut c = crate::world_data::section(section).unwrap_or_default();
    match value {
        Some(v) => {
            c.insert(key.encode().as_str().into(), v);
        }
        None => {
            c.remove(&key.encode().as_str().into());
        }
    }
    crate::world_data::set_section(section, c);
}

/// A frequency's colour, as a place in [`COLORS`].
pub fn color_of(key: &Key) -> usize {
    match get(COLORS_SECTION, key) {
        Some(Tag::Byte(b)) => (b.max(0) as usize).min(COLORS.len() - 1),
        _ => COLORS.iter().position(|(name, _)| *name == DEFAULT_COLOR).unwrap_or(0),
    }
}

/// Whether `key` was deleted and not made again.
pub fn deleted(key: &Key) -> bool {
    get(DELETED_SECTION, key).is_some()
}

/// `player` sets a block to `key` by name: a new frequency is theirs, and a deleted one is new.
pub fn named_by(key: &Key, player: u128) {
    if !crate::frequencies::all(KIND).contains(key) {
        put(OWNERS_SECTION, key, Some(Tag::String(player.to_string().as_str().into())));
    }
    if deleted(key) {
        put(DELETED_SECTION, key, None);
    }
}

/// Who made `key` (`Frequency.ownerMatches`); None for a public one from before this was kept.
fn owner(key: &Key) -> Option<u128> {
    key.owner.or_else(|| match get(OWNERS_SECTION, key)? {
        Tag::String(s) => s.to_string_lossy().parse().ok(),
        _ => None,
    })
}

/// `FrequencyManager.remove` by its owner: off the list, and off every block and dashboard on it.
/// The items stay in the drives.
fn delete(key: &Key, player: u128) -> bool {
    if owner(key) != Some(player) {
        return false;
    }
    let mut keys = crate::frequencies::all(KIND);
    if !keys.remove(key) {
        return false;
    }
    let mut c = Compound::new();
    c.insert("keys".into(), Tag::List(keys.iter().map(|k| Tag::String(k.encode().as_str().into())).collect()));
    crate::world_data::set_section(&format!("frequencies_{KIND}"), c);
    put(COLORS_SECTION, key, None);
    put(OWNERS_SECTION, key, None);
    put(DELETED_SECTION, key, Some(Tag::Byte(1)));
    true
}

fn shows_private(nbt: &Compound) -> bool {
    matches!(nbt.get(&PRIVATE.into()), Some(Tag::Byte(b)) if *b != 0)
}

/// The list the window shows `player`.
fn list(nbt: &Compound, player: u128) -> Vec<Key> {
    let private = shows_private(nbt);
    crate::frequencies::listed(KIND, player).into_iter().filter(|k| k.owner.is_some() == private).collect()
}

fn top(nbt: &Compound, len: usize) -> usize {
    let at = match nbt.get(&"frequency_scroll".into()) {
        Some(Tag::Int(v)) => (*v).max(0) as usize,
        _ => 0,
    };
    at.min(len.saturating_sub(LIST))
}

/// [`crate::frequencies::window_data`] with the shown list only, and the frequency's colour over
/// the "has one" flag (so the menu's data count stays what it was).
pub fn window_data(nbt: &Compound, viewer: u128, pos: [i32; 3]) -> Vec<i32> {
    let mut d = crate::frequencies::window_data(KIND, nbt, viewer, pos);
    if let Some(k) = crate::frequencies::of(nbt) {
        d[6] = 1 | (color_of(&k) as i32) << 1;
    }
    d[D_LIST..WINDOW_DATA].fill(0);
    let all = list(nbt, viewer);
    for (i, k) in all.iter().skip(top(nbt, all.len())).take(LIST).enumerate() {
        let at = D_LIST + i * (NAME + 1);
        d[at] = 1 + i32::from(k.owner.is_none()) + if owner(k) == Some(viewer) { DELETABLE } else { 0 };
        d[at + 1..at + 1 + NAME].copy_from_slice(&mb_screen::pack_text(&k.name)[..NAME]);
    }
    if shows_private(nbt) {
        d[D_LIST] |= PRIVATE_LIST;
    }
    d
}

/// A button of the window pressed by `player`; whether it did something.
pub fn press(nbt: &mut Compound, id: i32, player: u128) -> bool {
    match id {
        SHOW_PUBLIC | SHOW_PRIVATE => {
            nbt.insert(PRIVATE.into(), Tag::Byte(i8::from(id == SHOW_PRIVATE)));
            nbt.remove(&"frequency_scroll".into());
            true
        }
        NEXT_COLOR | PREVIOUS_COLOR => {
            // `PacketSetFrequencyColor`: the owner only.
            let Some(k) = crate::frequencies::of(nbt).filter(|k| owner(k).is_none_or(|o| o == player)) else { return false };
            put(COLORS_SECTION, &k, Some(Tag::Byte(step_color(color_of(&k), id == NEXT_COLOR) as i8)));
            true
        }
        _ if (DELETE..DELETE + LIST as i32).contains(&id) => {
            let all = list(nbt, player);
            let Some(k) = all.get(top(nbt, all.len()) + (id - DELETE) as usize) else { return false };
            if !delete(k, player) {
                return false;
            }
            if crate::frequencies::of(nbt).as_ref() == Some(k) {
                nbt.remove(&"frequency".into());
            }
            true
        }
        _ => crate::frequencies::press_in(&list(nbt, player), nbt, id),
    }
}

/// `TileEntityQIOComponent.onUpdateServer`: the block takes its frequency's colour; a deleted
/// frequency leaves it.
pub fn update_block(nbt: &mut Compound) {
    let mut key = crate::frequencies::of(nbt);
    if key.as_ref().is_some_and(deleted) {
        nbt.remove(&"frequency".into());
        key = None;
    }
    match key {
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
    /// The name picked in the list (`GuiTextScrollList.getSelection`).
    static SELECTED: RefCell<Option<String>> = const { RefCell::new(None) };
    /// `GuiConfirmationDialog` is up.
    static CONFIRM: Cell<bool> = const { Cell::new(false) };
}

/// One listed frequency, read from the window data.
struct Listed {
    name: String,
    public: bool,
    deletable: bool,
}

fn listed(d: &[i32], i: usize) -> Option<Listed> {
    let at = D_LIST + i * (NAME + 1);
    let kind = *d.get(at)?;
    (kind & KIND_BITS != 0).then(|| Listed {
        name: mb_screen::unpack_text(&d[at + 1..at + 1 + NAME]),
        public: kind & KIND_BITS == 2,
        deletable: kind & DELETABLE != 0,
    })
}

/// The selected one's row, while it is in sight.
fn selected(d: &[i32]) -> Option<(usize, Listed)> {
    let name = SELECTED.with_borrow(Clone::clone)?;
    (0..LIST).find_map(|i| listed(d, i).filter(|l| l.name == name).map(|l| (i, l)))
}

fn current(d: &[i32]) -> Option<(String, bool)> {
    (d[6] != 0).then(|| (mb_screen::unpack_text(&d[8..8 + NAME]), d[7] != 0))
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
    fn public(&self) -> [f32; 4] {
        self.part(0.0, 0.0, 38.0, 20.0)
    }
    fn private(&self) -> [f32; 4] {
        self.part(84.0, 0.0, 38.0, 20.0)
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
            CONFIRM.set(false);
            SELECTED.with_borrow_mut(|s| *s = None);
            return nothing;
        }
        if !OPEN.get() || !inside(at, self.frame()) || d.len() < WINDOW_DATA {
            crate::text_input::set_focus(self.menu, false);
            return None;
        }
        if CONFIRM.get() {
            // The dialog takes every click until it is answered.
            let picked = selected(d);
            if inside(at, self.cancel()) {
                CONFIRM.set(false);
            } else if inside(at, self.confirm()) {
                CONFIRM.set(false);
                SELECTED.with_borrow_mut(|s| *s = None);
                return picked.filter(|(_, l)| l.deletable).map(|(i, _)| DELETE + i as i32).or(nothing);
            }
            return nothing;
        }
        let private = d[D_LIST] & PRIVATE_LIST != 0;
        if inside(at, self.field()) {
            crate::text_input::set_prefix(self.menu, if private { "private:" } else { "public:" });
            crate::text_input::set_rules(self.menu, 16, crate::frequencies::valid_char);
            crate::text_input::set_focus(self.menu, true);
            return nothing;
        }
        crate::text_input::set_focus(self.menu, false);
        if inside(at, self.back()) {
            OPEN.set(false);
            return nothing;
        }
        for (r, id, active) in [(self.public(), SHOW_PUBLIC, private), (self.private(), SHOW_PRIVATE, !private)] {
            if inside(at, r) && active {
                SELECTED.with_borrow_mut(|s| *s = None);
                return Some(id);
            }
        }
        if inside(at, self.color()) && d[6] != 0 {
            return Some(if right { PREVIOUS_COLOR } else { NEXT_COLOR });
        }
        if inside(at, self.leave()) && d[6] != 0 {
            return Some(199);
        }
        if inside(at, self.up()) {
            return Some(SCROLL_UP);
        }
        if inside(at, self.down()) {
            return Some(SCROLL_DOWN);
        }
        if inside(at, self.set()) {
            let i = selected(d).filter(|(_, l)| current(d).as_ref() != Some(&(l.name.clone(), l.public))).map(|(i, _)| 200 + i as i32);
            return i.or(nothing);
        }
        if inside(at, self.delete()) {
            CONFIRM.set(selected(d).is_some_and(|(_, l)| l.deletable));
            return nothing;
        }
        if inside(at, self.list()) {
            let row = (0..LIST).find(|&i| inside(at, self.row(i))).and_then(|i| listed(d, i));
            SELECTED.with_borrow_mut(|s| *s = row.map(|l| l.name));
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
        if inside(at, self.public()) {
            lines.push(tr("security.mekanism.public"));
        } else if inside(at, self.private()) {
            lines.push(tr("security.mekanism.private"));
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
        let private = d[D_LIST] & PRIVATE_LIST != 0;
        crate::text_input::set_default_prefix(self.menu, if private { "private:" } else { "public:" });
        let f = at(self.frame());
        mb_screen::panel(draw, f);
        // `renderTitleTextWithOffset`, clear of the back button.
        draw.text_scaled(&tr("qio.mekanism.qio_frequency_select"), [f[0] + 23.0, f[1] + 5.0], 0xFF_40_40_40, false, 0.9);
        icon(draw, at(self.back()), "mekanism:button/back", "<", true);
        icon(draw, at(self.public()), "mekanism:security/button_public", &tr("security.mekanism.public"), private);
        icon(draw, at(self.private()), "mekanism:security/button_private", &tr("security.mekanism.private"), !private);

        let l = at(self.list());
        draw.fill(l, 0xFF_00_00_00);
        draw.fill([l[0] + 1.0, l[1] + 1.0, l[2] - 2.0, l[3] - 2.0], 0xFF_8B_8B_8B);
        let picked = selected(d);
        for i in 0..LIST {
            let Some(entry) = listed(d, i) else { continue };
            let r = at(self.row(i));
            if picked.as_ref().is_some_and(|(p, _)| *p == i) {
                draw.fill(r, 0xFF_5A_5A_5A);
            }
            draw.text_scaled(&entry.name, [r[0] + 2.0, r[1] + 1.0], 0xFF_FF_FF_FF, false, 0.75);
        }
        mb_screen::button(draw, at(self.up()), "^", true, 0xFF_40_40_40);
        mb_screen::button(draw, at(self.down()), "v", true, 0xFF_40_40_40);

        let now = current(d);
        let none = tr("gui.mekanism.none");
        let name = now.as_ref().map_or(none.as_str(), |(n, _)| n.as_str());
        let mode = match &now {
            Some((_, true)) => tr("security.mekanism.public"),
            Some((_, false)) => tr("security.mekanism.private"),
            None => none.clone(),
        };
        let [x, y, ..] = at(self.part(0.0, 0.0, 0.0, 0.0));
        draw.text_scaled(&mb_screen::tr(host, "frequency.mekanism.format", &[name]), [x, y + 68.0], 0xFF_40_40_40, false, 0.8);
        draw.text_scaled(&mb_screen::tr(host, "tooltip.mekanism.security", &[&mode]), [x, y + 88.0], 0xFF_40_40_40, false, 0.8);
        mb_screen::button(draw, at(self.leave()), "X", now.is_some(), 0xFF_A0_00_00);
        draw.text_scaled(&tr("gui.mekanism.set"), [x, y + 101.0], 0xFF_40_40_40, false, 0.8);
        crate::security::field(draw, at(self.field()), self.menu);

        let can_set = picked.as_ref().is_some_and(|(_, p)| now.as_ref() != Some(&(p.name.clone(), p.public)));
        mb_screen::button(draw, at(self.set()), &tr("button.mekanism.set"), can_set, 0xFF_40_40_40);
        mb_screen::button(draw, at(self.delete()), &tr("button.mekanism.delete"), picked.is_some_and(|(_, p)| p.deletable), 0xFF_40_40_40);
        // The colour in its slot frame; without a frequency the slot is empty.
        let c = at(self.color());
        draw.fill([c[0] - 1.0, c[1] - 1.0, 18.0, 18.0], 0xFF_37_37_37);
        draw.fill(c, color(d).map_or(0xFF_8B_8B_8B, |(_, rgb)| 0xFF00_0000 | rgb));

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

/// `text` in lines of at most `width` characters, broken between words.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let line = lines.last_mut().expect("never empty");
        if line.is_empty() {
            line.push_str(word);
        } else if line.chars().count() + 1 + word.chars().count() <= width {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(word.to_owned());
        }
    }
    lines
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

    fn key(owner: Option<u128>, name: &str) -> Key {
        Key { owner, name: name.into() }
    }

    fn on(k: &Key) -> Compound {
        let mut c = Compound::new();
        c.insert("frequency".into(), Tag::String(k.encode().as_str().into()));
        c
    }

    fn make(k: &Key, player: u128) {
        named_by(k, player);
        crate::frequencies::add(KIND, k);
    }

    #[test]
    fn the_owner_steps_the_colour_and_deletes() {
        let _world = crate::world_data::test_guard();
        let (me, other) = (7001, 7002);
        let k = key(None, "select-a");
        make(&k, me);
        let mut nbt = on(&k);
        assert_eq!(COLORS[color_of(&k)], ("light_blue", 0x559EFF));
        assert!(!press(&mut nbt, NEXT_COLOR, other));
        assert!(press(&mut nbt, NEXT_COLOR, me));
        let next = color_of(&k);
        assert_eq!(COLORS[next].0, "lime");
        update_block(&mut nbt);
        assert_eq!(tint(Some(&nbt)), 0xFF00_0000 | COLORS[next].1);
        assert_eq!(window_data(&nbt, me, [0; 3])[6], 1 | (next as i32) << 1);

        let i = list(&nbt, me).iter().position(|l| *l == k).unwrap();
        nbt.insert("frequency_scroll".into(), Tag::Int(i as i32));
        let at = DELETE + (i - top(&nbt, list(&nbt, me).len())) as i32;
        assert!(!press(&mut nbt, at, other));
        let mut elsewhere = nbt.clone();
        assert!(press(&mut nbt, at, me));
        assert!(crate::frequencies::of(&nbt).is_none() && deleted(&k));
        // Another block on it loses it on its next tick, and its tint with it.
        update_block(&mut elsewhere);
        assert!(crate::frequencies::of(&elsewhere).is_none());
        assert_eq!(tint(Some(&elsewhere)), 0xFFFF_FFFF);
        make(&k, other);
        assert!(!deleted(&k) && owner(&k) == Some(other));
    }

    #[test]
    fn each_mode_lists_its_own() {
        let _world = crate::world_data::test_guard();
        let me = 7003;
        make(&key(Some(me), "select-mine"), me);
        make(&key(None, "select-all"), me);
        let mut nbt = Compound::new();
        assert!(list(&nbt, me).iter().all(|k| k.owner.is_none()));
        assert!(press(&mut nbt, SHOW_PRIVATE, me));
        assert_eq!(list(&nbt, me), [key(Some(me), "select-mine")]);
        let d = window_data(&nbt, me, [0; 3]);
        assert_eq!(d.len(), WINDOW_DATA);
        assert!(d[D_LIST] & PRIVATE_LIST != 0 && d[6] == 0);
        assert!(listed(&d, 0).is_some_and(|l| l.name == "select-mine" && !l.public && l.deletable));
    }

    #[test]
    fn clicks_select_then_set_or_delete() {
        let _world = crate::world_data::test_guard();
        let me = 7004;
        make(&key(Some(me), "select-click"), me);
        let mut nbt = Compound::new();
        press(&mut nbt, SHOW_PRIVATE, me);
        let d = window_data(&nbt, me, [0; 3]);
        let w = Window { menu: "test", width: 176.0 };
        let mid = |r: [f32; 4]| [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0];
        let nothing = Some(crate::sides::button::NOTHING);
        assert_eq!(w.click(mid(w.set()), false, &d), None);
        assert_eq!(w.click(mid(w.tab()), false, &d), nothing);
        assert_eq!(w.click(mid(w.set()), false, &d), nothing);
        assert_eq!(w.click(mid(w.row(0)), false, &d), nothing);
        assert_eq!(w.click(mid(w.set()), false, &d), Some(200));
        // Deleting asks first.
        assert_eq!(w.click(mid(w.delete()), false, &d), nothing);
        assert_eq!(w.click(mid(w.set()), false, &d), nothing);
        assert_eq!(w.click(mid(w.confirm()), false, &d), Some(DELETE));
        assert_eq!(w.click(mid(w.color()), true, &d), nothing);
    }
}
