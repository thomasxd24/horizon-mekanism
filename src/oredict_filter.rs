//! The oredictionificator's filter window (`GuiOredictionificatorFilter`): a filter made or edited
//! on the client, its tag typed and its output picked, and sent to the server when saved.
//! Adapted: the window is higher up and 5 pixels shorter than Mekanism's, so it ends above the
//! machine's two slots (the game draws their items over it).

use crate::mb_screen::{inside, tr};
use crate::miner_config as list;
use crate::oredictionificator::{self as machine, Filter, ID, MAX_FILTERS};
use mod_api::{ClientHost, DrawContext, Host, Identifier};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const WINDOW: [f32; 4] = [12.0, 2.0, 152.0, 95.0];
const SCREEN: [f32; 4] = [29.0, 18.0, 116.0, 52.0];
const TEXT: [f32; 4] = [31.0, 56.0, 112.0, 12.0];
const CHECK: [f32; 4] = [131.0, 56.0, 12.0, 12.0];
const SLOT: [f32; 4] = [7.0, 18.0, 18.0, 18.0];
const PREVIOUS: [f32; 4] = [3.0, 38.0, 12.0, 12.0];
const NEXT: [f32; 4] = [16.0, 38.0, 12.0, 12.0];
const DELETE: [f32; 4] = [15.0, 72.0, 60.0, 20.0];
const SAVE: [f32; 4] = [77.0, 72.0, 60.0, 20.0];
/// What marks a text typed in the window's field.
const PREFIX: &str = "tag:";
/// `filterSaveFailed` shows its reason for five seconds.
const SHOWN: Duration = Duration::from_secs(5);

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
pub fn open(pos: [i32; 3], orig: Option<(usize, String)>, out: &str) {
    let tag = orig.as_ref().map(|(_, t)| t.clone()).unwrap_or_default();
    *WINDOW_OPEN.lock().unwrap() = Some(Window { pos, orig, tag, selected: (!out.is_empty()).then(|| out.to_owned()), failed: None });
    crate::text_input::set_text(ID, "");
    crate::text_input::set_focus(ID, true);
}

pub fn is_open() -> bool {
    WINDOW_OPEN.lock().unwrap().is_some()
}

pub fn closed() {
    if WINDOW_OPEN.lock().unwrap().take().is_some() {
        crate::text_input::set_text(ID, "");
        crate::text_input::set_focus(ID, false);
    }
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
            // An unchanged tag stays the server's (a long one is cut in the menu's data).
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
pub fn click(host: &dyn ClientHost, at: [f32; 2]) {
    let at = [at[0] - WINDOW[0], at[1] - WINDOW[1]];
    let mut guard = WINDOW_OPEN.lock().unwrap();
    let Some(w) = guard.as_mut() else { return };
    crate::text_input::set_focus(ID, inside(at, TEXT));
    let sent = if inside(at, CHECK) {
        crate::text_input::submit(ID);
        return;
    } else if inside(at, PREVIOUS) || inside(at, NEXT) {
        w.step(&machine::tag_members(host, &w.tag), inside(at, PREVIOUS));
        return;
    } else if inside(at, SAVE) {
        match w.save() {
            Ok(text) => Some(text),
            Err(key) => return w.fail(key),
        }
    } else if inside(at, DELETE) {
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
    closed();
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
    let at = [at[0] - WINDOW[0], at[1] - WINDOW[1]];
    if inside(at, PREVIOUS) {
        lines.push(tr(host, "oredictionificator.mekanism.last_item", &[]));
    } else if inside(at, NEXT) {
        lines.push(tr(host, "oredictionificator.mekanism.next_item", &[]));
    }
}

pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, [ox, oy]: [f32; 2]) {
    let mut guard = WINDOW_OPEN.lock().unwrap();
    let Some(w) = guard.as_mut() else { return };
    crate::text_input::set_prefix(ID, PREFIX);
    let at = |r: [f32; 4]| [ox + WINDOW[0] + r[0], oy + WINDOW[1] + r[1], r[2], r[3]];
    let tr = |k: &str, args: &[&str]| tr(host, k, args);
    let frame = at([0.0, 0.0, WINDOW[2], WINDOW[3]]);
    crate::gui::window(draw, frame);
    let name = tr("filter.mekanism.oredictionificator", &[]);
    let title = tr(if w.orig.is_none() { "filter.mekanism.new" } else { "filter.mekanism.edit" }, &[&name]);
    list::centred(draw, &title, frame[0] + 9.0, frame[2] - 9.0, frame[1] + 6.0);
    list::close_button(draw, at(list::CLOSE));
    w.failed = w.failed.take().filter(|(_, since)| since.elapsed() < SHOWN);
    let (status, tint) = w.failed.as_ref().map_or_else(|| (tr("status.mekanism.ok", &[]), 0xFF_00_AA_00), |(k, _)| (tr(k, &[]), 0xFF_AA_00_00));
    let label = tr("status.mekanism.format", &[""]);
    let slot = at(SLOT);
    crate::gui::holder(draw, slot);
    let mut lines = vec![label.clone()];
    if !w.tag.is_empty() {
        let id = w.selected.as_deref().and_then(|s| Identifier::parse(s).ok());
        if let Some(key) = id.as_ref().and_then(|id| host.item_key(id)) {
            draw.item(key, [slot[0] + 1.0, slot[1] + 1.0], 16.0);
        }
        if let Some(out) = &w.selected {
            // `GENERIC_WITH_PARENTHESIS`: the item and the mod it is from.
            lines.push(format!("{} ({})", machine::item_name(host, out), out.split(':').next().unwrap_or("")));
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
    let check = at(CHECK);
    draw.sprite("mekanism:button/checkmark_digital", [0.0, 0.0, 18.0, 18.0], check, None);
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
        if filters.len() >= MAX_FILTERS {
            return Ok(false);
        }
        let tag = machine::parse_filter(tag, exists)?;
        filters.push(Filter { selected: picked(&tag), tag, enabled: true });
        return Ok(true);
    }
    let place = |digits: &str| {
        let i = digits.parse::<usize>().ok()?;
        // Another player may have changed the list meanwhile.
        filters.get(i).is_some_and(|f| f.tag.starts_with(old)).then_some(i)
    };
    if let Some(i) = op.strip_prefix("delete").and_then(place) {
        filters.remove(i);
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
