//! The oredictionificator's filter list (`GuiOredictionificator`, `FilterButton`) and its filter
//! window (`GuiOredictionificatorFilter`): the server sends each viewer the filters, a filter is
//! made or edited on the client, its tag typed and its output picked, and sent back when saved.

use crate::mb_screen::{inside, tr};
use crate::miner_config as list;
use crate::oredictionificator::{self as machine, Filter, H, ID, W};
use mod_api::{ClientHost, DrawContext, Flow, Host, Identifier, PayloadCodec, PayloadId, Registrar, ServerHost, ToClient};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The list's rows (`FILTER_COUNT`).
const ROWS: usize = 3;
const HOLDER: [f32; 4] = [9.0, 17.0, 204.0, 68.0];
const NEW_HOLDER: [f32; 4] = [9.0, 85.0, 204.0, 22.0];
const NEW: [f32; 4] = [10.0, 86.0, 202.0, 20.0];
const SCROLL: [f32; 4] = [213.0, 17.0, 6.0, 90.0];

/// The window's key in `windows.rs`, and its first place.
const WINDOW: &str = "oredict_filter";
const FIRST: [f32; 4] = crate::windows::centred([W, H], [162.0, 100.0]);
const SCREEN: [f32; 4] = [29.0, 18.0, 126.0, 52.0];
const TEXT: [f32; 4] = [31.0, 56.0, 122.0, 12.0];
const SLOT: [f32; 4] = [7.0, 18.0, 18.0, 18.0];
const PREVIOUS: [f32; 4] = [3.0, 38.0, 12.0, 12.0];
const NEXT: [f32; 4] = [16.0, 38.0, 12.0, 12.0];
const DELETE: [f32; 4] = [20.0, 72.0, 60.0, 20.0];
const SAVE: [f32; 4] = [82.0, 72.0, 60.0, 20.0];
/// `SorterFilter.MAX_LENGTH`.
pub(crate) const MAX_TEXT: usize = 48;
/// What marks a text typed in the window's field.
const PREFIX: &str = "tag:";
/// `filterSaveFailed` shows its reason for five seconds.
const SHOWN: Duration = Duration::from_secs(5);

/// A filter as a viewer sees it.
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Row {
    tag: String,
    /// The item it gives (`getResult`), empty when its tag has none.
    out: String,
    enabled: bool,
}

/// The filters of the machine at `pos`.
#[derive(PayloadCodec)]
pub struct Shown {
    pos: Vec<i32>,
    hash: i32,
    rows: Vec<Row>,
}

static TOKEN: OnceLock<ToClient<Shown>> = OnceLock::new();

/// What the machine's menu data says of the filters: another number once they changed.
pub fn hash(filters: &[Filter]) -> i32 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    for f in filters {
        (&f.tag, &f.selected, f.enabled).hash(&mut h);
    }
    // 0 is an empty screen's.
    (h.finish() >> 33) as i32 | 1
}

/// Server: shows `player` the filters of the machine at `pos`.
pub fn show(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], filters: &[Filter]) {
    let rows = filters
        .iter()
        .map(|f| Row { tag: f.tag.clone(), out: machine::result(f, &machine::tag_members(&*host, &f.tag)).cloned().unwrap_or_default(), enabled: f.enabled })
        .collect();
    if let (Some(token), Some(player)) = (TOKEN.get(), host.player(player)) {
        let _ = token.send(host, player, &Shown { pos: pos.to_vec(), hash: hash(filters), rows });
    }
}

pub fn register(r: &mut dyn Registrar) {
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Shown>(PayloadId("mekanism:oredict_filters".into()), |shown, _| {
        let mut list = LIST.lock().unwrap_or_else(|e| e.into_inner());
        if shown.pos[..] == list.pos {
            (list.hash, list.rows) = (shown.hash, shown.rows);
        }
        Ok(())
    });
    let _ = TOKEN.set(token);
}

/// Client: the list of the open screen.
#[derive(Default)]
struct List {
    pos: [i32; 3],
    hash: i32,
    rows: Vec<Row>,
    asked: Option<Instant>,
    top: usize,
    drawn: bool,
}

static LIST: Mutex<List> = Mutex::new(List { pos: [0; 3], hash: 0, rows: Vec::new(), asked: None, top: 0, drawn: false });

impl List {
    fn most(&self) -> usize {
        self.rows.len().saturating_sub(ROWS)
    }
    fn top(&self) -> usize {
        self.top.min(self.most())
    }
}

/// Row `i`'s button, its slot and its switch.
fn row(i: usize) -> [f32; 4] {
    [10.0, 18.0 + 22.0 * i as f32, 202.0, 22.0]
}
fn row_slot(i: usize) -> [f32; 4] {
    let [x, y, ..] = row(i);
    [x + 2.0, y + 2.0, 18.0, 18.0]
}
fn row_radio(i: usize) -> [f32; 4] {
    let [x, y, w, h] = row(i);
    [x + w - 12.0, y + h / 2.0 - 4.0, 8.0, 8.0]
}

/// `GENERIC_WITH_PARENTHESIS`: an item and the mod it is from.
fn with_mod(host: &dyn ClientHost, out: &str) -> String {
    format!("{} ({})", machine::item_name(host, out), out.split(':').next().unwrap_or(""))
}

/// The list as the machine's screen draws it, `hash` as its menu data has it.
pub fn draw_list(host: &dyn ClientHost, draw: &mut dyn DrawContext, [ox, oy]: [f32; 2], pos: [i32; 3], hash: i32) {
    crate::windows::gui(draw.size());
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let mut l = LIST.lock().unwrap_or_else(|e| e.into_inner());
    if l.pos != pos {
        *l = List { pos, ..List::default() };
    }
    l.drawn = true;
    if l.hash != hash && l.asked.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
        l.asked = Some(Instant::now());
        crate::text_input::send(ID, pos, "list|||".into());
    }
    crate::gui::holder(draw, at(HOLDER));
    crate::gui::holder(draw, at(NEW_HOLDER));
    let (top, most) = (l.top(), l.most());
    let bar = at(SCROLL);
    crate::gui::scroll_bar(draw, [bar[0] + 1.0, bar[1] + 1.0, 4.0, bar[3] - 2.0], if most == 0 { 0.0 } else { top as f32 / most as f32 });
    for (i, f) in l.rows.iter().skip(top).take(ROWS).enumerate() {
        let r = at(row(i));
        crate::sorter_filters::row_background(draw, r);
        let slot = at(row_slot(i));
        crate::gui::slot_frame(draw, [slot[0] + 1.0, slot[1] + 1.0], crate::gui::SlotKind::Normal);
        if f.enabled && f.out.is_empty() {
            // `INVALID_OREDICTIONIFICATOR_FILTER`.
            crate::machines::slot_warning(draw, [0.0; 2], Some([slot[0] + 1.0, slot[1] + 1.0]));
        }
        if let Some(key) = Identifier::parse(&f.out).ok().and_then(|id| host.item_key(&id)) {
            draw.item(key, [slot[0] + 1.0, slot[1] + 1.0], 16.0);
        }
        let radio = row_radio(i);
        let width = radio[0] - row(i)[0] - 26.0;
        crate::sorter_filters::fitted(draw, &f.tag, [r[0] + 22.0, r[1] + 3.0], width, crate::gui::TEXT, 1.0);
        if !f.out.is_empty() {
            crate::sorter_filters::fitted(draw, &with_mod(host, &f.out), [r[0] + 22.0, r[1] + 13.0], width, crate::gui::TEXT, 0.7);
        }
        draw.sprite(if f.enabled { "mekanism:button/radio/selected" } else { "mekanism:button/radio/base" }, [0.0, 0.0, 8.0, 8.0], at(radio), None);
    }
    list::text_button(draw, at(NEW), &tr(host, "button.mekanism.new_filter", &[]), true);
}

/// `screen_render_foreground`: the open window, over the items.
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderForegroundEvent<'_>) {
    if event.screen.menu == Some(ID) && std::mem::take(&mut LIST.lock().unwrap_or_else(|e| e.into_inner()).drawn) {
        draw(host, &mut *event.draw, [event.screen.rect[0], event.screen.rect[1]]);
    }
}

/// A press anywhere while the window is open goes to it, or to the player's slots; else one on
/// the list.
pub fn clicked(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    if event.screen.menu != Some(ID) {
        return Flow::Continue;
    }
    let [ox, oy, ..] = event.screen.rect;
    let at = [event.screen.mouse[0] - ox, event.screen.mouse[1] - oy];
    if is_open() {
        let window = crate::windows::place(WINDOW, FIRST);
        if !inside(at, window) {
            return if inside(at, [0.0, H - 90.0, W, 90.0]) { Flow::Continue } else { Flow::Cancel };
        }
        if event.button == 0 {
            crate::windows::press(WINDOW, window, [ox, oy], at);
            click(host, at);
        }
        return Flow::Cancel;
    }
    if event.button != 0 {
        return Flow::Continue;
    }
    let mut l = LIST.lock().unwrap_or_else(|e| e.into_inner());
    let pos = l.pos;
    if inside(at, NEW) {
        crate::gui::click_sound(host);
        drop(l);
        open(pos, None, "");
        return Flow::Cancel;
    }
    if inside(at, SCROLL) {
        let t = ((at[1] - SCROLL[1]) / SCROLL[3]).clamp(0.0, 1.0);
        l.top = (t * l.most() as f32).round() as usize;
        return Flow::Cancel;
    }
    let top = l.top();
    let Some((i, f)) = (0..ROWS).find(|i| inside(at, row(*i))).and_then(|i| Some((i, l.rows.get(top + i)?.clone()))) else { return Flow::Continue };
    drop(l);
    if inside(at, row_radio(i)) {
        // `RadioButton.playDownSound`.
        crate::gui::beep(host, !f.enabled);
        crate::text_input::send(ID, pos, format!("toggle{}|{}||", top + i, f.tag));
    } else {
        crate::gui::click_sound(host);
        open(pos, Some((top + i, f.tag)), &f.out);
    }
    Flow::Cancel
}

/// Escape closes the window, not the screen (`GuiWindow.keyPressed`).
pub fn key_pressed(event: &mut mod_api::ScreenKeyPressedPreEvent<'_>) -> Flow {
    if event.key != "key.keyboard.escape" || event.screen.menu != Some(ID) || !is_open() {
        return Flow::Continue;
    }
    close();
    Flow::Cancel
}

/// The wheel scrolls the list.
pub fn scrolled(event: &mut mod_api::ScreenMouseScrolledPreEvent<'_>) -> Flow {
    if event.screen.menu != Some(ID) || is_open() {
        return Flow::Continue;
    }
    let mut l = LIST.lock().unwrap_or_else(|e| e.into_inner());
    let top = l.top();
    l.top = if event.scroll[1] > 0.0 { top.saturating_sub(1) } else { (top + 1).min(l.most()) };
    Flow::Cancel
}

struct Window {
    pos: [i32; 3],
    /// The filter edited: its place and its tag as shown; `None` for a new one.
    orig: Option<(usize, String)>,
    tag: String,
    selected: Option<String>,
    failed: Option<(&'static str, Instant)>,
}

static WINDOW_OPEN: Mutex<Option<Window>> = Mutex::new(None);

/// Opens the window for a new filter, or for the one at `orig` (place, tag) that gives `out`.
fn open(pos: [i32; 3], orig: Option<(usize, String)>, out: &str) {
    let tag = orig.as_ref().map(|(_, t)| t.clone()).unwrap_or_default();
    *WINDOW_OPEN.lock().unwrap() = Some(Window { pos, orig, tag, selected: (!out.is_empty()).then(|| out.to_owned()), failed: None });
    crate::windows::forget(WINDOW);
    crate::text_input::set_text(ID, "");
    crate::text_input::set_focus(ID, true);
}

pub fn is_open() -> bool {
    WINDOW_OPEN.lock().unwrap().is_some()
}

fn close() {
    if WINDOW_OPEN.lock().unwrap().take().is_some() {
        crate::text_input::set_text(ID, "");
        crate::text_input::set_focus(ID, false);
    }
}

/// The screen closed.
pub fn closed() {
    close();
    *LIST.lock().unwrap_or_else(|e| e.into_inner()) = List::default();
}

impl Window {
    /// What Save sends, or why it can't (`validateAndSave`).
    fn save(&self) -> Result<String, &'static str> {
        if self.tag.is_empty() {
            return Err("filter.mekanism.tag.no_key");
        }
        let selected = self.selected.as_deref().unwrap_or("");
        Ok(match &self.orig {
            None => format!("add||{}|{selected}", self.tag),
            // An unchanged tag stays the server's.
            Some((i, old)) => format!("edit{i}|{old}|{}|{selected}", if *old == self.tag { "" } else { &self.tag }),
        })
    }

    fn delete(&self) -> Option<String> {
        self.orig.as_ref().map(|(i, old)| format!("delete{i}|{old}||"))
    }

    /// `setText`: takes a typed tag over, or notes why not.
    fn set_tag(&mut self, text: &str, exists: impl Fn(&str) -> bool, members: impl Fn(&str) -> Vec<String>) {
        let checked = if text.is_empty() { Err("filter.mekanism.tag.no_key") } else { machine::parse_filter(text, exists) };
        match checked {
            Ok(tag) if tag == self.tag => self.fail("filter.mekanism.tag.same_key"),
            Ok(tag) => {
                self.selected = members(&tag).first().cloned();
                self.tag = tag;
                self.failed = None;
            }
            Err(key) => self.fail(key),
        }
    }

    fn fail(&mut self, key: &'static str) {
        self.failed = Some((key, Instant::now()));
    }

    fn step(&mut self, members: &[String], back: bool) {
        let f = Filter { tag: self.tag.clone(), selected: self.selected.clone(), enabled: true };
        self.selected = machine::step(&f, members, back).or(self.selected.take());
    }
}

/// A press while the window is open (`at` from the screen's top left).
fn click(host: &dyn ClientHost, at: [f32; 2]) {
    let [x, y, ..] = crate::windows::place(WINDOW, FIRST);
    let at = [at[0] - x, at[1] - y];
    let mut guard = WINDOW_OPEN.lock().unwrap();
    let Some(w) = guard.as_mut() else { return };
    crate::text_input::set_focus(ID, inside(at, TEXT));
    let sent = if inside(at, crate::gui::checkmark(TEXT)) {
        crate::text_input::submit(ID);
        return;
    } else if inside(at, PREVIOUS) || inside(at, NEXT) {
        crate::gui::click_sound(host);
        w.step(&machine::tag_members(host, &w.tag), inside(at, PREVIOUS));
        return;
    } else if inside(at, SAVE) {
        crate::gui::click_sound(host);
        // What is still in the field is entered first (`GuiTextFilter.validateAndSave`).
        let typed = crate::text_input::shown(ID).0;
        if !typed.is_empty() {
            w.set_tag(&typed, |t| machine::tag_exists(host, t), |t| machine::tag_members(host, t));
            if w.failed.is_some() {
                return;
            }
        }
        match w.save() {
            Ok(text) => Some(text),
            Err(key) => return w.fail(key),
        }
    } else if inside(at, DELETE) {
        crate::gui::click_sound(host);
        w.delete()
    } else if inside(at, list::CLOSE) {
        None
    } else {
        return;
    };
    if let Some(text) = sent {
        crate::text_input::send(ID, w.pos, text);
    }
    drop(guard);
    close();
}

/// Enter in the window's field.
pub fn entered(host: &dyn ClientHost, text: &str) {
    let text = text.strip_prefix(PREFIX).unwrap_or(text);
    if let Some(w) = WINDOW_OPEN.lock().unwrap().as_mut() {
        w.set_tag(text, |t| machine::tag_exists(host, t), |t| machine::tag_members(host, t));
        // A refused text stays in the field.
        if w.failed.is_some() {
            crate::text_input::set_text(ID, text);
        }
        crate::text_input::set_focus(ID, true);
    }
}

pub fn tooltip(host: &dyn ClientHost, at: [f32; 2], lines: &mut Vec<String>) {
    let [x, y, ..] = crate::windows::place(WINDOW, FIRST);
    if !is_open() {
        let l = LIST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(f) = (0..ROWS).find(|i| inside(at, row_radio(*i))).and_then(|i| l.rows.get(l.top() + i)) {
            let state = tr(host, if f.enabled { "module.mekanism.enabled_lower" } else { "module.mekanism.disabled_lower" }, &[]);
            lines.push(tr(host, "filter.mekanism.state", &[&state]));
        }
        return;
    }
    let at = [at[0] - x, at[1] - y];
    if inside(at, PREVIOUS) {
        lines.push(tr(host, "oredictionificator.mekanism.last_item", &[]));
    } else if inside(at, NEXT) {
        lines.push(tr(host, "oredictionificator.mekanism.next_item", &[]));
    }
}

fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, [ox, oy]: [f32; 2]) {
    let mut guard = WINDOW_OPEN.lock().unwrap();
    let Some(w) = guard.as_mut() else { return };
    crate::text_input::set_prefix(ID, PREFIX);
    let [wx, wy, ww, wh] = crate::windows::place(WINDOW, FIRST);
    let at = |r: [f32; 4]| [ox + wx + r[0], oy + wy + r[1], r[2], r[3]];
    let tr = |k: &str, args: &[&str]| tr(host, k, args);
    let frame = at([0.0, 0.0, ww, wh]);
    crate::gui::window(draw, frame);
    let name = tr("filter.mekanism.oredictionificator", &[]);
    let title = tr(if w.orig.is_none() { "filter.mekanism.new" } else { "filter.mekanism.edit" }, &[&name]);
    list::centred(draw, &title, frame[0] + 9.0, frame[2] - 9.0, frame[1] + 6.0);
    list::close_button(draw, at(list::CLOSE));
    w.failed = w.failed.take().filter(|(_, since)| since.elapsed() < SHOWN);
    let (status, tint) = w.failed.as_ref().map_or_else(|| (tr("status.mekanism.ok", &[]), 0xFF_00_AA_00), |(k, _)| (tr(k, &[]), 0xFF_AA_00_00));
    let label = tr("status.mekanism.format", &[""]);
    let slot = at(SLOT);
    crate::gui::slot_frame(draw, [slot[0] + 1.0, slot[1] + 1.0], crate::gui::SlotKind::Normal);
    let mut lines = vec![label.clone()];
    if !w.tag.is_empty() {
        let id = w.selected.as_deref().and_then(|s| Identifier::parse(s).ok());
        if let Some(key) = id.as_ref().and_then(|id| host.item_key(id)) {
            draw.item(key, [slot[0] + 1.0, slot[1] + 1.0], 16.0);
        }
        if let Some(out) = &w.selected {
            lines.push(with_mod(host, out));
        }
        lines.push(w.tag.clone());
    }
    let screen = at(SCREEN);
    crate::mb_screen::inner_screen(draw, screen, &[], 0.8);
    for (i, line) in lines.iter().enumerate() {
        crate::sorter_filters::fitted(draw, line, [screen[0] + 3.0, screen[1] + 3.0 + 9.0 * i as f32], screen[2] - 5.0, 0xFF_3C_FE_9A, 0.8);
    }
    let x = screen[0] + 3.0 + draw.text_width(&label) * 0.8;
    crate::sorter_filters::fitted(draw, &status, [x, screen[1] + 3.0], screen[0] + screen[2] - 2.0 - x, tint, 0.8);
    let (text, focused) = crate::text_input::shown(ID);
    list::text_field(draw, at(TEXT), &text, focused);
    crate::gui::draw_checkmark(draw, at(TEXT), true, !text.is_empty());
    crate::gui::image_button(draw, at(PREVIOUS), "mekanism:button/left", true);
    crate::gui::image_button(draw, at(NEXT), "mekanism:button/right", true);
    list::text_button(draw, at(DELETE), &tr(if w.orig.is_none() { "button.mekanism.cancel" } else { "button.mekanism.delete" }, &[]), true);
    list::text_button(draw, at(SAVE), &tr("button.mekanism.save", &[]), true);
}

/// What a saved or deleted filter does to the machine's list on the server, or why it can't
/// (`PacketNewFilter`, `PacketEditFilter`). False when there is nothing to change.
pub fn apply(host: &dyn Host, filters: &mut Vec<Filter>, text: &str) -> Result<bool, &'static str> {
    edit(filters, text, |t| machine::tag_exists(host, t), |t| machine::tag_members(host, t))
}

fn edit(filters: &mut Vec<Filter>, text: &str, exists: impl Fn(&str) -> bool, members: impl Fn(&str) -> Vec<String>) -> Result<bool, &'static str> {
    let parts: Vec<&str> = text.split('|').collect();
    let [op, old, tag, selected] = parts[..] else { return Ok(false) };
    let picked = |tag: &str| members(tag).into_iter().find(|m| m == selected);
    if op == "add" {
        let tag = machine::parse_filter(tag, exists)?;
        let new = Filter { selected: picked(&tag), tag, enabled: true };
        // A set in Mekanism (`FilterManager.addFilter`).
        if filters.contains(&new) {
            return Ok(false);
        }
        filters.push(new);
        return Ok(true);
    }
    let place = |digits: &str| {
        let i = digits.parse::<usize>().ok()?;
        // Another player may have changed the list meanwhile.
        filters.get(i).is_some_and(|f| f.tag == old).then_some(i)
    };
    if let Some(i) = op.strip_prefix("delete").and_then(place) {
        filters.remove(i);
        return Ok(true);
    }
    if let Some(i) = op.strip_prefix("toggle").and_then(place) {
        filters[i].enabled = !filters[i].enabled;
        return Ok(true);
    }
    let Some(i) = op.strip_prefix("edit").and_then(place) else { return Ok(false) };
    if !tag.is_empty() {
        filters[i].tag = machine::parse_filter(tag, exists)?;
        filters[i].selected = None;
    }
    if let Some(s) = picked(&filters[i].tag) {
        filters[i].selected = Some(s);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exists(tag: &str) -> bool {
        ["c:ingots/tin", "c:ingots/lead", "c:gems/ruby"].contains(&tag)
    }
    fn members(tag: &str) -> Vec<String> {
        let metal = tag.rsplit('/').next().unwrap();
        ["mekanism", "other"].iter().map(|m| format!("{m}:ingot_{metal}")).collect()
    }
    fn window(orig: Option<(usize, String)>) -> Window {
        let tag = orig.as_ref().map(|(_, t)| t.clone()).unwrap_or_default();
        Window { pos: [0; 3], orig, tag, selected: None, failed: None }
    }

    #[test]
    fn a_new_filter_needs_a_supported_tag_and_keeps_its_output() {
        let mut w = window(None);
        assert_eq!(w.save(), Err("filter.mekanism.tag.no_key"));
        w.set_tag("gems/ruby", exists, members);
        assert_eq!(w.failed.as_ref().map(|f| f.0), Some("filter.mekanism.oredictionificator.unsupported_tag"));
        w.set_tag("Ingots/Tin", exists, members);
        assert!(w.failed.is_none());
        w.step(&members("c:ingots/tin"), false);
        w.set_tag("c:ingots/tin", exists, members);
        assert_eq!(w.failed.as_ref().map(|f| f.0), Some("filter.mekanism.tag.same_key"));
        let mut filters = Vec::new();
        assert_eq!(edit(&mut filters, &w.save().unwrap(), exists, members), Ok(true));
        assert_eq!(filters, [Filter { tag: "c:ingots/tin".into(), selected: Some("other:ingot_tin".into()), enabled: true }]);
    }

    #[test]
    fn an_edit_keeps_the_switch_and_a_stale_one_changes_nothing() {
        let mut filters = vec![Filter { tag: "c:ingots/tin".into(), selected: None, enabled: false }];
        let mut w = window(Some((0, "c:ingots/tin".into())));
        w.set_tag("ingots/lead", exists, members);
        let text = w.save().unwrap();
        assert_eq!(edit(&mut filters, &text, exists, members), Ok(true));
        assert_eq!(filters, [Filter { tag: "c:ingots/lead".into(), selected: Some("mekanism:ingot_lead".into()), enabled: false }]);
        // The list changed since the window opened.
        assert_eq!(edit(&mut filters, &text, exists, members), Ok(false));
        assert_eq!(edit(&mut filters, &w.delete().unwrap(), exists, members), Ok(false));
        let gone = window(Some((0, "c:ingots/lead".into()))).delete().unwrap();
        assert_eq!(edit(&mut filters, &gone, exists, members), Ok(true));
        assert!(filters.is_empty());
    }
}
