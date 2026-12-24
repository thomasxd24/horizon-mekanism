//! Item, tag and mod id filters (`MinerFilter` / `QIOFilter` and their item stack, tag and mod id
//! kinds) and the window that sets them, shared by the digital miner and the QIO importer and
//! exporter.
//!
//! A filter is an item filter (the item in its filter slot), a tag filter (a tag name, `*` and `?`
//! wildcards) or a mod id filter (a namespace, wildcards), with an optional "requires
//! replacement" flag the miner uses. The window sits left of the screen and opens from a tab on
//! the screen's right edge (Mekanism: a filter list with a window per filter); each row has a mode
//! button, the text (typed for tag and mod id filters, the item's id for item filters) and, for the
//! miner, an R toggle. Typed text goes to the server as `filter:<row>:<text>` through
//! `text_input`.

use mod_api::{Compound, DrawContext, Host, ItemStack, Tag};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

thread_local! {
    /// Item tag names by item id: tags don't change while a world runs.
    static ITEM_TAGS: RefCell<BTreeMap<String, Vec<String>>> = const { RefCell::new(BTreeMap::new()) };
}

/// The item's tag names.
pub fn item_tags(host: &dyn Host, stack: &ItemStack) -> Vec<String> {
    let id = stack.item().id(host);
    if let Some(t) = ITEM_TAGS.with(|m| m.borrow().get(&id).cloned()) {
        return t;
    }
    let names: Vec<String> = host.tags().item_tags(stack.item()).unwrap_or_default().into_iter().filter_map(|t| host.tags().name(t).map(|n| n.to_string())).collect();
    ITEM_TAGS.with(|m| m.borrow_mut().insert(id, names.clone()));
    names
}

/// What a filter's text starts as when its mode changes: the item's first tag, or its namespace.
pub fn default_text(host: &dyn Host, item: Option<&ItemStack>, mode: Mode) -> String {
    let Some(stack) = item else { return String::new() };
    match mode {
        Mode::Item => String::new(),
        Mode::Tag => item_tags(host, stack).into_iter().min().unwrap_or_default(),
        Mode::Mod => stack.item().id(host).split_once(':').map(|(ns, _)| ns.to_owned()).unwrap_or_default(),
    }
}

/// Menu data slots a filter's text takes: up to 32 characters.
pub const TEXT_SLOTS: usize = 16;
/// What typed filter text starts with on its way to the server.
pub const PREFIX: &str = "filter:";

/// What a filter matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Item,
    Tag,
    Mod,
}

impl Mode {
    pub fn of(b: i32) -> Self {
        match b {
            1 => Mode::Tag,
            2 => Mode::Mod,
            _ => Mode::Item,
        }
    }
    pub fn next(self) -> Self {
        match self {
            Mode::Item => Mode::Tag,
            Mode::Tag => Mode::Mod,
            Mode::Mod => Mode::Item,
        }
    }
}

/// A filter's settings; an item filter's item is its filter slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub mode: Mode,
    pub text: String,
    pub requires: bool,
}

fn byte(c: &Compound, k: &str) -> i32 {
    match c.get(&k.into()) {
        Some(Tag::Byte(b)) => i32::from(*b),
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

/// The item id an item filter matches, with `slot` the item in its filter slot: the slot's,
/// else the one a configuration card pasted (the filter's text). A pasted one marked `=` goes
/// before what the slot held when it was pasted (`=` alone: no item).
pub fn item_of(f: &Filter, slot: Option<String>) -> Option<String> {
    let id = match (f.text.strip_prefix('='), slot) {
        (Some(id), _) => id.to_owned(),
        (None, Some(id)) => id,
        (None, None) => f.text.clone(),
    };
    Some(id).filter(|id| !id.is_empty())
}

/// Drops the `=` of item filters whose slot is empty by now, so that the next item put in
/// counts; whether any had one.
pub fn settle(filters: &mut [Filter], slot_empty: impl Fn(usize) -> bool) -> bool {
    let mut any = false;
    for (i, f) in filters.iter_mut().enumerate() {
        if f.mode == Mode::Item && f.text.starts_with('=') && slot_empty(i) {
            f.text.remove(0);
            any = true;
        }
    }
    any
}

/// The `n` filters saved under `filter_config`, missing ones as item filters.
pub fn read(nbt: &Compound, n: usize) -> Vec<Filter> {
    let mut out = vec![Filter::default(); n];
    if let Some(Tag::List(list)) = nbt.get(&"filter_config".into()) {
        for (f, t) in out.iter_mut().zip(list) {
            let Tag::Compound(c) = t else { continue };
            f.mode = Mode::of(byte(c, "mode"));
            f.requires = byte(c, "requires") != 0;
            if let Some(Tag::String(text)) = c.get(&"text".into()) {
                f.text = text.to_string_lossy();
            }
        }
    }
    out
}

pub fn write(nbt: &mut Compound, filters: &[Filter]) {
    let list = filters
        .iter()
        .map(|f| {
            let mut c = Compound::new();
            c.insert("mode".into(), Tag::Byte(f.mode as i8));
            c.insert("requires".into(), Tag::Byte(i8::from(f.requires)));
            c.insert("text".into(), Tag::String(f.text.as_str().into()));
            Tag::Compound(c)
        })
        .collect();
    nbt.insert("filter_config".into(), Tag::List(list));
}

/// `WildcardMatcher.matches`: `*` any run of characters, `?` any one.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Whether filter `f` matches a thing with id `id` and tags `tags` (`canFilter`): an item filter
/// by the id `item` names, a tag filter by one of the tags, a mod id filter by the namespace.
pub fn matches(f: &Filter, item: Option<&str>, id: &str, tags: &[String]) -> bool {
    match f.mode {
        Mode::Item => item == Some(id),
        Mode::Tag => !f.text.is_empty() && tags.iter().any(|t| glob(&f.text, t)),
        Mode::Mod => !f.text.is_empty() && glob(&f.text, id.split_once(':').map_or("minecraft", |(ns, _)| ns)),
    }
}

/// Characters of a tag or mod id filter, with the wildcards.
pub fn valid_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '/' | '.' | '-' | '*' | '?')
}

/// Parses typed text `filter:<row>:<text>` for `rows` filters.
pub fn parse_typed(text: &str, rows: usize) -> Option<(usize, String)> {
    let rest = text.strip_prefix(PREFIX)?;
    let (n, t) = rest.split_once(':')?;
    let n = n.parse::<usize>().ok().filter(|n| *n < rows)?;
    (t.chars().count() <= 2 * TEXT_SLOTS && t.chars().all(valid_char)).then(|| (n, t.to_lowercase()))
}

/// The menu data of `filters`: one flags slot each (mode, plus 4 when it requires replacement),
/// then each one's text (`item_ids[i]` for an item filter).
pub fn menu_data(filters: &[Filter], item_ids: &[String]) -> Vec<i32> {
    let mut d: Vec<i32> = filters.iter().map(|f| f.mode as i32 | (i32::from(f.requires) << 2)).collect();
    for (i, f) in filters.iter().enumerate() {
        let text = match f.mode {
            Mode::Item => item_ids.get(i).cloned().unwrap_or_default(),
            _ => f.text.clone(),
        };
        d.extend_from_slice(&crate::mb_screen::pack_text(&text)[..TEXT_SLOTS]);
    }
    d
}

/// The data slots [`menu_data`] takes for `rows` filters.
pub const fn data_len(rows: usize) -> usize {
    rows * (1 + TEXT_SLOTS)
}

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
    /// The filter whose text the field edits.
    static FOCUS: Cell<Option<usize>> = const { Cell::new(None) };
}

/// The filter window of one screen.
pub struct Window {
    pub menu: &'static str,
    pub rows: usize,
    /// Whether rows have the flag toggle (the miner's "requires replacement", the sorter's
    /// "allow default").
    pub requires: bool,
    /// The flag's label and tooltip key (`%1$s` gets on or off).
    pub flag: (&'static str, &'static str),
    /// Room at each row's end for the screen's own controls (the sorter's size range).
    pub extra: f32,
    /// The screen's width: the tab sits on its right edge.
    pub width: f32,
    /// Menu buttons: `mode + row` steps a row's mode, `requires + row` toggles R.
    pub mode_button: i32,
    pub requires_button: i32,
    /// A button that does nothing on the server.
    pub nothing: i32,
}

fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    crate::mb_screen::inside(at, r)
}

impl Window {
    pub fn tab(&self) -> [f32; 4] {
        [self.width, 6.0, 24.0, 24.0]
    }

    pub fn frame(&self) -> [f32; 4] {
        [-164.0 - self.extra, 0.0, 160.0 + self.extra, 24.0 + self.pitch() * (self.rows + self.extra_rows()) as f32]
    }

    /// Rows are closer when there are many (the sorter's twelve).
    fn pitch(&self) -> f32 {
        if self.rows > 9 { 17.0 } else { 22.0 }
    }

    fn extra_rows(&self) -> usize {
        usize::from(self.requires)
    }

    /// Row `i`: mode button, text, R toggle.
    pub fn row(&self, i: usize) -> [[f32; 4]; 3] {
        let [x, y0, ..] = self.frame();
        let y = y0 + 18.0 + self.pitch() * i as f32;
        let text_w = if self.requires { 98.0 } else { 116.0 };
        [[x + 6.0, y, 28.0, 14.0], [x + 36.0, y, text_w, 14.0], [x + 138.0, y, 16.0, 14.0]]
    }

    /// A wide button under the rows (the miner's inverse "requires replacement").
    pub fn footer(&self) -> [f32; 4] {
        let [x, y0, ..] = self.frame();
        [x + 6.0, y0 + 18.0 + self.pitch() * self.rows as f32, 148.0, 14.0]
    }

    pub fn is_open(&self) -> bool {
        OPEN.with(Cell::get)
    }

    /// A click on the tab or in the open window: a menu button, or `None` when it isn't there.
    /// `flags` are the rows' flag slots; `footer` is the button the footer sends.
    pub fn click(&self, flags: &[i32], at: [f32; 2], footer: Option<i32>) -> Option<i32> {
        if inside(at, self.tab()) {
            OPEN.with(|o| o.set(!o.get()));
            self.unfocus();
            return Some(self.nothing);
        }
        if !self.is_open() || !inside(at, self.frame()) {
            return None;
        }
        self.unfocus();
        for i in 0..self.rows {
            let [mode, text, requires] = self.row(i);
            if inside(at, mode) {
                return Some(self.mode_button + i as i32);
            }
            if self.requires && inside(at, requires) {
                return Some(self.requires_button + i as i32);
            }
            if inside(at, text) && Mode::of(flags.get(i).copied().unwrap_or(0) & 3) != Mode::Item {
                FOCUS.with(|f| f.set(Some(i)));
                crate::text_input::set_prefix(self.menu, &format!("{PREFIX}{i}:"));
                crate::text_input::set_rules(self.menu, 2 * TEXT_SLOTS, valid_char);
                crate::text_input::set_focus(self.menu, true);
                return Some(self.nothing);
            }
        }
        if let Some(b) = footer
            && inside(at, self.footer())
        {
            return Some(b);
        }
        Some(self.nothing)
    }

    /// Lets go of the text field (a click elsewhere).
    pub fn unfocus(&self) {
        if FOCUS.with(|f| f.replace(None)).is_some() {
            crate::text_input::set_focus(self.menu, false);
            crate::text_input::set_prefix(self.menu, "");
        }
    }

    pub fn tooltip(&self, host: &dyn mod_api::ClientHost, d: &[i32], at: [f32; 2], lines: &mut Vec<String>) {
        let tr = |key: &str, arg: &str| host.translate(key).map_or_else(|| arg.to_owned(), |t| t.replace("%1$s", arg).replace("%s", arg));
        if inside(at, self.tab()) {
            lines.push(tr("filter.mekanism.filters", "Filters:"));
        }
        if !self.is_open() {
            return;
        }
        for i in 0..self.rows {
            let [mode, _, requires] = self.row(i);
            let flags = d.get(i).copied().unwrap_or(0);
            if inside(at, mode) {
                lines.push(tr(["filter.mekanism.item", "filter.mekanism.tag", "filter.mekanism.modid"][(flags & 3).clamp(0, 2) as usize], ""));
            }
            if self.requires && inside(at, requires) {
                let on = if flags & 4 != 0 { tr("boolean.mekanism.on", "on") } else { tr("boolean.mekanism.off", "off") };
                let label = tr(self.flag.1, &on);
                lines.push(if label.contains(&on) { label } else { format!("{label}: {on}") });
            }
        }
    }

    /// Draws the tab, and the window when open; `d` is [`menu_data`]'s slots, `pos` the block's
    /// position for the text field.
    pub fn draw(&self, host: &dyn mod_api::ClientHost, draw: &mut dyn DrawContext, [ox, oy]: [f32; 2], d: &[i32], pos: [i32; 3]) {
        crate::text_input::attach(self.menu, pos, 2 * TEXT_SLOTS, valid_char);
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |key: &str, arg: &str| host.translate(key).map_or_else(|| arg.to_owned(), |t| t.replace("%1$s", arg).replace("%s", arg));
        let panel = |draw: &mut dyn DrawContext, r: [f32; 4]| {
            draw.fill(r, 0xFF_55_55_55);
            draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], 0xFF_C6_C6_C6);
        };
        let tab = self.tab();
        panel(draw, at(tab));
        if !crate::gui::whole(draw, "mekanism:button/sorting", at([tab[0] + 6.0, tab[1] + 6.0, 12.0, 12.0]), None) {
            draw.text_scaled("Fi", [ox + tab[0] + 7.0, oy + tab[1] + 8.0], 0xFF_40_40_40, false, 0.9);
        }
        if !self.is_open() || d.len() < data_len(self.rows) {
            return;
        }
        let frame = self.frame();
        panel(draw, at(frame));
        draw.text_scaled(&tr("filter.mekanism.filters", "Filters:"), [ox + frame[0] + 6.0, oy + frame[1] + 5.0], 0xFF_40_40_40, false, 0.8);
        let focus = FOCUS.with(Cell::get);
        for i in 0..self.rows {
            let [mode_r, text_r, req_r] = self.row(i);
            let flags = d[i];
            let mode = Mode::of(flags & 3);
            let label = match mode {
                Mode::Item => "Item",
                Mode::Tag => "Tag",
                Mode::Mod => "Mod",
            };
            crate::mb_screen::button(draw, at(mode_r), label, true, 0xFF_40_40_40);
            let t = at(text_r);
            draw.fill(t, if focus == Some(i) { 0xFF_FF_FF_FF } else { 0xFF_A0_A0_A0 });
            draw.fill([t[0] + 1.0, t[1] + 1.0, t[2] - 2.0, t[3] - 2.0], 0xFF_00_00_00);
            let at_text = self.rows + i * TEXT_SLOTS;
            let saved = crate::mb_screen::unpack_text(&d[at_text..at_text + TEXT_SLOTS]);
            let shown = if focus == Some(i) {
                crate::text_input::shown(self.menu).0
            } else if saved.is_empty() {
                match mode {
                    Mode::Item => tr("filter.mekanism.item.no_item", "No item"),
                    Mode::Tag => tr("filter.mekanism.tag.no_key", "No tag"),
                    Mode::Mod => tr("filter.mekanism.modid.no_id", "No ID"),
                }
            } else {
                saved
            };
            crate::text_input::draw_text(draw, &shown, focus == Some(i), t, [3.0, 4.0], 0.6, 0xFF_E0_E0_E0);
            if self.requires {
                crate::mb_screen::button(draw, at(req_r), self.flag.0, true, if flags & 4 != 0 { 0xFF_00_80_00 } else { 0xFF_60_60_60 });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_item_filter_goes_before_the_slots_item_until_that_is_taken() {
        let slot = || Some("minecraft:dirt".to_owned());
        assert_eq!(item_of(&Filter::default(), slot()), slot());
        assert_eq!(item_of(&Filter::default(), None), None);
        let mut f = [Filter { text: "=minecraft:stone".into(), ..Default::default() }];
        assert_eq!(item_of(&f[0], slot()).as_deref(), Some("minecraft:stone"));
        assert!(!settle(&mut f, |_| false));
        assert!(settle(&mut f, |_| true));
        assert_eq!(item_of(&f[0], None).as_deref(), Some("minecraft:stone"));
        assert_eq!(item_of(&f[0], slot()), slot(), "a new item sets the filter");
        assert_eq!(item_of(&Filter { text: "=".into(), ..Default::default() }, slot()), None);
    }

    #[test]
    fn wildcards_and_kinds_match() {
        assert!(glob("c:ores/*", "c:ores/iron"));
        assert!(glob("*:ores/?ron", "c:ores/iron"));
        assert!(!glob("c:ores/*", "c:ingots/iron"));
        assert!(glob("*", ""));
        assert!(!glob("mekanism", "mekanismgenerators"));
        let tags = vec!["c:ores".to_owned(), "c:ores/iron".to_owned()];
        let tag = Filter { mode: Mode::Tag, text: "c:ores/*".into(), requires: false };
        assert!(matches(&tag, None, "minecraft:iron_ore", &tags));
        assert!(!matches(&tag, None, "minecraft:stone", &[]));
        assert!(!matches(&Filter { mode: Mode::Tag, ..Default::default() }, None, "minecraft:iron_ore", &tags), "no text: off");
        let m = Filter { mode: Mode::Mod, text: "mek*".into(), requires: false };
        assert!(matches(&m, None, "mekanism:osmium_ore", &[]));
        assert!(!matches(&m, None, "minecraft:iron_ore", &[]));
        assert!(matches(&Filter::default(), Some("minecraft:iron_ore"), "minecraft:iron_ore", &[]));
        assert!(!matches(&Filter::default(), None, "minecraft:iron_ore", &[]));
    }

    #[test]
    fn filters_round_trip_and_typed_text_parses() {
        let mut f = vec![Filter::default(); 9];
        f[2] = Filter { mode: Mode::Tag, text: "c:ores/*".into(), requires: true };
        let mut nbt = Compound::new();
        write(&mut nbt, &f);
        assert_eq!(read(&nbt, 9), f);
        assert_eq!(read(&Compound::new(), 3), vec![Filter::default(); 3]);
        assert_eq!(parse_typed("filter:2:C:Ores/*", 9), Some((2, "c:ores/*".into())));
        assert_eq!(parse_typed("filter:9:x", 9), None);
        assert_eq!(parse_typed("public:abc", 9), None);
        assert_eq!(parse_typed("filter:0:a b", 9), None);
        let d = menu_data(&f, &["minecraft:stone".into()]);
        assert_eq!(d.len(), data_len(9));
        assert_eq!(d[2], 1 | 4);
        assert_eq!(crate::mb_screen::unpack_text(&d[9..9 + TEXT_SLOTS]), "minecraft:stone");
        assert_eq!(crate::mb_screen::unpack_text(&d[9 + 2 * TEXT_SLOTS..9 + 3 * TEXT_SLOTS]), "c:ores/*");
    }

    #[test]
    fn the_window_sends_row_buttons() {
        let w = Window { menu: "test:menu", rows: 3, requires: true, flag: ("R", "x"), extra: 0.0, width: 176.0, mode_button: 20, requires_button: 30, nothing: 999 };
        let flags = [0, 1, 2];
        OPEN.with(|o| o.set(false));
        let tab = w.tab();
        assert_eq!(w.click(&flags, [tab[0] + 1.0, tab[1] + 1.0], None), Some(999));
        assert!(w.is_open());
        let [mode, text, req] = w.row(1);
        assert_eq!(w.click(&flags, [mode[0] + 1.0, mode[1] + 1.0], None), Some(21));
        assert_eq!(w.click(&flags, [req[0] + 1.0, req[1] + 1.0], None), Some(31));
        assert_eq!(w.click(&flags, [text[0] + 1.0, text[1] + 1.0], None), Some(999));
        assert_eq!(FOCUS.with(Cell::get), Some(1));
        let [_, text0, _] = w.row(0);
        w.click(&flags, [text0[0] + 1.0, text0[1] + 1.0], None);
        assert_eq!(FOCUS.with(Cell::get), None, "an item filter isn't typed");
        let foot = w.footer();
        assert_eq!(w.click(&flags, [foot[0] + 1.0, foot[1] + 1.0], Some(40)), Some(40));
        assert_eq!(w.click(&flags, [50.0, 50.0], None), None);
        OPEN.with(|o| o.set(false));
    }
}
