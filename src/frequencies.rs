//! Named frequencies for the teleporter and QIO (`FrequencyManager`, `GuiTeleporter`'s and
//! `GuiQIOFrequencySelect`'s list): a name, public or private to its owner, picked from a list
//! or made by typing a name in the block's screen. The world keeps the names per kind; a block
//! keeps its own as `frequency` (`public:<name>` or `<owner>:<name>`), as the quantum
//! entangloporter does. The frequency item in the block's slot still works when no name is set
//! (the port's first workaround).

use crate::entangloporter::Key;
use crate::mb_screen;
use mod_api::{Compound, DrawContext, Tag};
use std::collections::BTreeSet;
use std::sync::Mutex;

/// Names a frequency list keeps on screen.
pub const LIST: usize = 5;
/// Data slots of a name (two characters each, 16 at most).
pub const NAME: usize = 8;
/// Menu data: has one, public; its name; the listed ones (1 private, 2 public, then the name).
pub const DATA: usize = 2 + NAME + LIST * (NAME + 1);
const D_NAME: usize = 2;
const D_LIST: usize = D_NAME + NAME;

/// The list of `kind` (`teleporter`, `qio`) as saved in the world data.
fn section(kind: &str) -> String {
    format!("frequencies_{kind}")
}

/// The saved names of `kind`.
pub fn all(kind: &str) -> BTreeSet<Key> {
    let Some(c) = crate::world_data::section(&section(kind)) else { return BTreeSet::new() };
    match c.get(&"keys".into()) {
        Some(Tag::List(list)) => list
            .iter()
            .filter_map(|t| match t {
                Tag::String(s) => Key::decode(&s.to_string_lossy()),
                _ => None,
            })
            .collect(),
        _ => BTreeSet::new(),
    }
}

static LOCK: Mutex<()> = Mutex::new(());

/// Saves `key` in the list of `kind` (made by a player naming it).
pub fn add(kind: &str, key: &Key) {
    let _guard = LOCK.lock().unwrap();
    let mut keys = all(kind);
    if keys.insert(key.clone()) {
        let mut c = Compound::new();
        c.insert("keys".into(), Tag::List(keys.iter().map(|k| Tag::String(k.encode().as_str().into())).collect()));
        crate::world_data::set_section(&section(kind), c);
    }
}

/// The ones `player` may pick: public ones and their own, by name.
pub fn listed(kind: &str, player: u128) -> Vec<Key> {
    all(kind).into_iter().filter(|k| k.usable_by(player)).collect()
}

/// The block's named frequency.
pub fn of(nbt: &Compound) -> Option<Key> {
    match nbt.get(&"frequency".into()) {
        Some(Tag::String(s)) => Key::decode(&s.to_string_lossy()),
        _ => None,
    }
}

/// The text a named frequency links by (kept apart from the item-slot ones).
pub fn link(key: &Key) -> String {
    format!("named|{}", key.encode())
}

/// Parses the screen's entry (`public:<name>` or `private:<name>`) by `player`.
pub fn parse(text: &str, player: u128) -> Option<Key> {
    let (mode, name) = text.split_once(':')?;
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 16 {
        return None;
    }
    Some(Key { owner: (mode == "private").then_some(player), name: name.to_owned() })
}

/// The block's frequency part of its menu data, for `viewer` (or its owner).
pub fn menu_data(kind: &str, nbt: &Compound, viewer: u128) -> Vec<i32> {
    let mut d = vec![0; DATA];
    if let Some(k) = of(nbt) {
        d[0] = 1;
        d[1] = i32::from(k.owner.is_none());
        d[D_NAME..D_NAME + NAME].copy_from_slice(&mb_screen::pack_text(&k.name)[..NAME]);
    }
    for (i, k) in listed(kind, viewer).iter().skip(scroll(nbt)).take(LIST).enumerate() {
        let at = D_LIST + i * (NAME + 1);
        d[at] = 1 + i32::from(k.owner.is_none());
        d[at + 1..at + 1 + NAME].copy_from_slice(&mb_screen::pack_text(&k.name)[..NAME]);
    }
    d
}

/// How far the block's frequency list is scrolled (`GuiFrequencySelector`'s scroll bar).
fn scroll(nbt: &Compound) -> usize {
    match nbt.get(&SCROLL.into()) {
        Some(Tag::Int(v)) => (*v).max(0) as usize,
        _ => 0,
    }
}

const SCROLL: &str = "frequency_scroll";
/// Buttons that scroll the list up and down a row.
pub const SCROLL_UP: i32 = 195;
pub const SCROLL_DOWN: i32 = 196;

/// Buttons: 195 and 196 scroll, 199 leaves the frequency, 200 + i picks listed one i.
pub fn press(kind: &str, nbt: &mut Compound, id: i32, player: u128) -> bool {
    press_in(&listed(kind, player), nbt, id)
}

/// [`press`] with the player's list.
pub fn press_in(list: &[Key], nbt: &mut Compound, id: i32) -> bool {
    let top = scroll(nbt).min(list.len().saturating_sub(LIST));
    match id {
        SCROLL_UP | SCROLL_DOWN => {
            let next = if id == SCROLL_UP { top.saturating_sub(1) } else { (top + 1).min(list.len().saturating_sub(LIST)) };
            let changed = next != scroll(nbt);
            nbt.insert(SCROLL.into(), Tag::Int(next as i32));
            changed
        }
        199 => nbt.remove(&"frequency".into()).is_some(),
        200..210 => {
            let Some(k) = list.get(top + (id - 200) as usize).cloned() else { return false };
            nbt.insert("frequency".into(), Tag::String(k.encode().as_str().into()));
            true
        }
        _ => false,
    }
}

/// Where the panel's parts sit, from its top left (`at`, 160 wide, 70 high).
pub struct Panel {
    pub at: [f32; 2],
}

impl Panel {
    fn row(&self, i: usize) -> [f32; 4] {
        [self.at[0] + 1.0, self.at[1] + 1.0 + 10.0 * i as f32, 158.0, 10.0]
    }
    pub fn field(&self) -> [f32; 4] {
        [self.at[0], self.at[1] + 55.0, 100.0, 12.0]
    }
    fn mode(&self) -> [f32; 4] {
        [self.at[0] + 102.0, self.at[1] + 54.0, 42.0, 14.0]
    }
    fn leave(&self) -> [f32; 4] {
        [self.at[0] + 146.0, self.at[1] + 54.0, 14.0, 14.0]
    }
    fn up(&self) -> [f32; 4] {
        [self.at[0] + 150.0, self.at[1] + 1.0, 9.0, 10.0]
    }
    fn down(&self) -> [f32; 4] {
        [self.at[0] + 150.0, self.at[1] + 41.0, 9.0, 10.0]
    }

    /// A click: focuses the field, flips public and private, or a button (199, 200 + i).
    pub fn click(&self, menu: &'static str, public: &Mutex<bool>, at: [f32; 2], d: &[i32]) -> Option<i32> {
        let focused = mb_screen::inside(at, self.field());
        if focused {
            crate::text_input::set_prefix(menu, if *public.lock().unwrap() { "public:" } else { "private:" });
            crate::text_input::set_rules(menu, 16, valid_char);
            crate::text_input::set_focus(menu, true);
            return None;
        }
        crate::text_input::set_focus(menu, false);
        if mb_screen::inside(at, self.mode()) {
            let mut p = public.lock().unwrap();
            *p = !*p;
            crate::text_input::set_prefix(menu, if *p { "public:" } else { "private:" });
            return None;
        }
        if mb_screen::inside(at, self.leave()) {
            return Some(199);
        }
        if mb_screen::inside(at, self.up()) {
            return Some(SCROLL_UP);
        }
        if mb_screen::inside(at, self.down()) {
            return Some(SCROLL_DOWN);
        }
        (0..LIST).find(|i| mb_screen::inside(at, self.row(*i))).filter(|i| d.get(D_LIST + i * (NAME + 1)).is_some_and(|v| *v > 0)).map(|i| 200 + i as i32)
    }

    /// Draws the list (the block's own highlighted), the name field, the public/private
    /// switch and the leave button; `d` is the frequency data, `origin` the screen's corner.
    pub fn draw(&self, host: &dyn mod_api::ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], menu: &'static str, public: &Mutex<bool>, d: &[i32]) {
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |k: &str| mb_screen::tr(host, k, &[]);
        let public_now = *public.lock().unwrap();
        crate::text_input::set_default_prefix(menu, if public_now { "public:" } else { "private:" });
        let list = at([self.at[0], self.at[1], 160.0, 52.0]);
        draw.fill(list, 0xFF_00_00_00);
        draw.fill([list[0] + 1.0, list[1] + 1.0, list[2] - 2.0, list[3] - 2.0], 0xFF_8B_8B_8B);
        let current = (d[0] != 0).then(|| (mb_screen::unpack_text(&d[D_NAME..D_NAME + NAME]), d[1] != 0));
        for i in 0..LIST {
            let base = D_LIST + i * (NAME + 1);
            if d[base] == 0 {
                continue;
            }
            let name = mb_screen::unpack_text(&d[base + 1..base + 1 + NAME]);
            let is_public = d[base] == 2;
            let r = at(self.row(i));
            if current.as_ref() == Some(&(name.clone(), is_public)) {
                draw.fill(r, 0xFF_5A_5A_5A);
            }
            let mode = tr(if is_public { "security.mekanism.public" } else { "security.mekanism.private" });
            draw.text_scaled(&format!("{name} ({mode})"), [r[0] + 2.0, r[1] + 1.0], 0xFF_FF_FF_FF, false, 0.7);
        }
        // The list scrolls a row at a time (Mekanism: a scroll bar).
        mb_screen::button(draw, at(self.up()), "^", true, 0xFF_40_40_40);
        mb_screen::button(draw, at(self.down()), "v", true, 0xFF_40_40_40);
        crate::security::field(draw, at(self.field()), menu);
        let mode = tr(if public_now { "security.mekanism.public" } else { "security.mekanism.private" });
        mb_screen::button(draw, at(self.mode()), &mode, true, 0xFF_40_40_40);
        mb_screen::button(draw, at(self.leave()), "X", current.is_some(), 0xFF_A0_00_00);
    }
}

/// Menu data of a frequency window: the block's position (6), then [`menu_data`].
pub const WINDOW_DATA: usize = 6 + DATA;

pub fn window_data(kind: &str, nbt: &Compound, viewer: u128, pos: [i32; 3]) -> Vec<i32> {
    let mut d = Vec::with_capacity(WINDOW_DATA);
    for v in pos {
        d.push(v >> 16);
        d.push(v & 0xFFFF);
    }
    d.extend(menu_data(kind, nbt, viewer));
    d
}

thread_local! {
    static OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A frequency tab on a screen's right edge (below the side configuration tab) that opens the
/// frequency panel in a window right of the screen (`GuiQIOFrequencyTab`, which opens
/// `GuiQIOFrequencySelect`; Horizon has no second screen, so it is a window).
pub struct Window {
    pub menu: &'static str,
    pub width: f32,
}

impl Window {
    fn tab(&self) -> [f32; 4] {
        [self.width, 32.0, 24.0, 24.0]
    }
    fn frame(&self) -> [f32; 4] {
        [self.width + 26.0, 0.0, 168.0, 88.0]
    }
    fn panel(&self) -> Panel {
        Panel { at: [self.width + 30.0, 14.0] }
    }

    /// A click on the tab or in the open window (`d`: the window data).
    pub fn click(&self, public: &Mutex<bool>, at: [f32; 2], d: &[i32]) -> Option<i32> {
        if mb_screen::inside(at, self.tab()) {
            OPEN.with(|o| o.set(!o.get()));
            return Some(crate::sides::button::NOTHING);
        }
        if !OPEN.with(std::cell::Cell::get) || !mb_screen::inside(at, self.frame()) {
            crate::text_input::set_focus(self.menu, false);
            return None;
        }
        Some(self.panel().click(self.menu, public, at, d.get(6..).unwrap_or_default()).unwrap_or(crate::sides::button::NOTHING))
    }

    pub fn draw(&self, host: &dyn mod_api::ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], public: &Mutex<bool>, d: &[i32]) {
        if d.len() < WINDOW_DATA {
            return;
        }
        let [ox, oy] = origin;
        let pos: [i32; 3] = std::array::from_fn(|i| (d[2 * i] << 16) | (d[2 * i + 1] & 0xFFFF));
        crate::text_input::attach(self.menu, pos, 16, valid_char);
        let t = self.tab();
        mb_screen::panel(draw, [ox + t[0], oy + t[1], t[2], t[3]]);
        draw.text("F", [ox + t[0] + 9.0, oy + t[1] + 8.0], if d[6] != 0 { 0xFF_20_80_20 } else { 0xFF_40_40_40 }, false);
        if !OPEN.with(std::cell::Cell::get) {
            return;
        }
        let f = self.frame();
        mb_screen::panel(draw, [ox + f[0], oy + f[1], f[2], f[3]]);
        let title = mb_screen::tr(host, "qio.mekanism.set_frequency", &[]);
        draw.text_scaled(&title, [ox + f[0] + 4.0, oy + f[1] + 4.0], 0xFF_40_40_40, false, 0.8);
        self.panel().draw(host, draw, origin, self.menu, public, &d[6..]);
    }
}

/// `set_placed_by` for a block with a frequency: its placer owns it, so its screen lists their
/// private frequencies.
pub fn own(host: &mut dyn mod_api::ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
    let Some(uuid) = event.placer.and_then(|p| p.uuid(host)) else { return };
    let Some(be) = host.block_entity(event.level, event.pos) else { return };
    let mut patch = Compound::new();
    crate::personal::Security { owner: Some(uuid), mode: 0 }.write(&mut patch);
    let _ = be.merge_data(host, patch);
    host.block_entity_sync(event.pos);
}

/// The block's owner (0: none).
pub fn owner(nbt: &Compound) -> u128 {
    crate::personal::Security::read(nbt).owner.unwrap_or(0)
}

/// Sets the block at `pos` (one of `ids`) to the frequency `player` typed, saved in `kind`'s list.
pub fn set_typed(host: &mut dyn mod_api::ServerHost, kind: &str, ids: &[&str], player: u128, pos: [i32; 3], text: &str) {
    let Some(level) = ids.iter().find_map(|id| crate::text_input::near(host, player, pos, id)) else { return };
    let Some(key) = parse(text, player) else { return };
    add(kind, &key);
    let Some(be) = host.block_entity(level, pos) else { return };
    let mut patch = Compound::new();
    patch.insert("frequency".into(), Tag::String(key.encode().as_str().into()));
    let _ = be.merge_data(host, patch);
}

/// The current one as a line: `name (Public)`, or none.
pub fn current_line(host: &dyn mod_api::ClientHost, d: &[i32]) -> String {
    if d.len() < DATA || d[0] == 0 {
        return mb_screen::tr(host, "frequency.mekanism.none", &[]);
    }
    let name = mb_screen::unpack_text(&d[D_NAME..D_NAME + NAME]);
    let mode = mb_screen::tr(host, if d[1] != 0 { "security.mekanism.public" } else { "security.mekanism.private" }, &[]);
    format!("{name} ({mode})")
}

/// Characters of a frequency name.
pub fn valid_char(c: char) -> bool {
    c.is_ascii_graphic() || c == ' '
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_frequencies_are_picked_by_whoever_may_use_them() {
        let me = 7u128;
        let other = 9u128;
        let public = parse("public:base", me).unwrap();
        let mine = parse("private:home", me).unwrap();
        assert_eq!(public.owner, None);
        assert_eq!(mine.owner, Some(me));
        assert!(mine.usable_by(me) && !mine.usable_by(other) && public.usable_by(other));
        assert!(parse("public:", me).is_none() && parse("public:12345678901234567", me).is_none() && parse("nocolon", me).is_none());
        let list = vec![public.clone(), mine.clone()];
        let mut nbt = Compound::new();
        assert!(press_in(&list, &mut nbt, 201));
        assert_eq!(of(&nbt), Some(mine.clone()));
        assert!(press_in(&list, &mut nbt, 199));
        assert_eq!(of(&nbt), None);
        assert!(!press_in(&list, &mut nbt, 205));
        // Seven names: the list scrolls by a row, at most two, and picks from where it is.
        let seven: Vec<Key> = (0..7).map(|i| Key { owner: None, name: format!("f{i}") }).collect();
        let mut nbt = Compound::new();
        assert!(!press_in(&seven, &mut nbt, SCROLL_UP));
        assert!(press_in(&seven, &mut nbt, SCROLL_DOWN));
        assert!(press_in(&seven, &mut nbt, SCROLL_DOWN));
        assert!(!press_in(&seven, &mut nbt, SCROLL_DOWN));
        assert!(press_in(&seven, &mut nbt, 200));
        assert_eq!(of(&nbt).map(|k| k.name), Some("f2".to_owned()));
        assert_ne!(link(&public), link(&mine));
        const { assert!(DATA < 64) };
    }
}
