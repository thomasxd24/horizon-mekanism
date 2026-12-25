//! The oredictionificator (`TileEntityOredictionificator`): turns an item into another item of
//! the same tag, so other mods' copies of a metal become one item.
//!
//! Each filter names an item tag (`c:ingots/tin`) and picks one of its members as the output
//! (`OredictionificatorItemFilter`). Every tick an item in the input slot that is in an enabled
//! filter's tag moves, as many as the output takes, to the output slot as the filter's item. Only
//! tags under the configured prefixes may be filters (`validOredictionificatorFilters`, by
//! default `c:ingots/`, `ores/`, `dusts/`, `nuggets/`, `storage_blocks/` and `raw_materials/`).
//! Automation puts in only items a filter converts; by hand any item with such a tag goes in.
//! Items follow its side configuration (`OUT_NO_EJECT`: input everywhere, output on the right,
//! no ejecting until switched on), set with the configurator or the side tab. Redstone control
//! (`canFunction`, the tab on the right) can hold the converting.
//!
//! The screen lists the filters three at a time (Mekanism's `FILTER_COUNT`), each with its
//! output's icon and name, the previous and next output buttons (`previous` / `next`), an
//! on/off switch and a delete button; a new filter is typed into the field and added with
//! Enter (Mekanism: a filter window with the same text field and checks).

use crate::mb_screen::{self, TEXT};
use crate::machine::Stack;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockSide, Compound, Host, Identifier, ItemResource, LevelSide, ModContainer, Registrar, Screen,
    ScreenDrawEvent, ScreenEvent, ServerHost, Tag,
};
use std::sync::OnceLock;

pub const ID: &str = "mekanism:oredictionificator";
pub const INPUT: usize = 0;
pub const OUTPUT: usize = 1;
pub(crate) const SLOTS: usize = 2;
/// Mekanism keeps any number; the screen pages through these.
pub const MAX_FILTERS: usize = 32;
/// Rows the screen shows (`FILTER_COUNT`).
const ROWS: usize = 3;
/// A filter: the tag, the member picked as output (the first when none or gone), on or off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub tag: String,
    pub selected: Option<String>,
    pub enabled: bool,
}

/// Whether `tag` is under a valid prefix (`isPossibleFilter`).
pub fn possible_filter(tag: &str) -> bool {
    tag.split_once(':').is_some_and(|(ns, path)| crate::config::oredict_valid(ns, path))
}

/// Why a typed tag can't be a filter (`GuiOredictionificatorFilter.setText`), or the tag.
/// `exists` says whether an item tag of that name is bound.
pub fn parse_filter(text: &str, exists: impl Fn(&str) -> bool) -> Result<String, &'static str> {
    let lower = text.trim().to_lowercase();
    let (ns, path) = match lower.split_once(':') {
        Some((ns, path)) => (ns.to_owned(), path.to_owned()),
        None => ("c".to_owned(), lower.clone()),
    };
    if ns.contains('/') {
        return Err("filter.mekanism.oredictionificator.invalid_namespace");
    }
    if path.contains(':') || path.is_empty() || ns.is_empty() {
        return Err("filter.mekanism.oredictionificator.invalid_path");
    }
    let tag = format!("{ns}:{path}");
    if possible_filter(&tag) && exists(&tag) {
        Ok(tag)
    } else {
        Err("filter.mekanism.oredictionificator.unsupported_tag")
    }
}

/// The output a filter gives from its tag's `members`: the picked one while it is a member,
/// else the first (`getResult`).
pub fn result<'a>(filter: &Filter, members: &'a [String]) -> Option<&'a String> {
    filter.selected.as_ref().and_then(|s| members.iter().find(|m| *m == s)).or_else(|| members.first())
}

/// The member after (or before) the current output, wrapping (`next` / `previous`).
pub fn step(filter: &Filter, members: &[String], back: bool) -> Option<String> {
    if members.is_empty() {
        return None;
    }
    let n = members.len();
    let at = filter.selected.as_ref().and_then(|s| members.iter().position(|m| m == s));
    let i = match (at, back) {
        (None, _) => 0,
        (Some(i), false) => (i + 1) % n,
        (Some(i), true) => (i + n - 1) % n,
    };
    Some(members[i].clone())
}

pub fn read_filters(nbt: &Compound) -> Vec<Filter> {
    let Some(Tag::List(list)) = nbt.get(&"filters".into()) else { return Vec::new() };
    list.iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else { return None };
            let text = |k: &str| match c.get(&k.into()) {
                Some(Tag::String(s)) => Some(s.to_string_lossy()),
                _ => None,
            };
            Some(Filter { tag: text("tag")?, selected: text("selected"), enabled: !matches!(c.get(&"enabled".into()), Some(Tag::Byte(0))) })
        })
        .take(MAX_FILTERS)
        .collect()
}

pub fn write_filters(nbt: &mut Compound, filters: &[Filter]) {
    let list: Vec<Tag> = filters
        .iter()
        .map(|f| {
            let mut c = Compound::new();
            c.insert("tag".into(), Tag::String(f.tag.as_str().into()));
            if let Some(s) = &f.selected {
                c.insert("selected".into(), Tag::String(s.as_str().into()));
            }
            c.insert("enabled".into(), Tag::Byte(i8::from(f.enabled)));
            Tag::Compound(c)
        })
        .collect();
    nbt.insert("filters".into(), Tag::List(list));
}

pub fn tag_members(host: &dyn Host, tag: &str) -> Vec<String> {
    let Ok(id) = Identifier::parse(tag) else { return Vec::new() };
    let tags = host.tags();
    let Some(key) = tags.key(&id) else { return Vec::new() };
    tags.items(key).unwrap_or_default().into_iter().map(|k| k.id(host)).collect()
}

fn in_tag(host: &dyn Host, item: mod_api::ItemKey, tag: &str) -> bool {
    let Ok(id) = Identifier::parse(tag) else { return false };
    let tags = host.tags();
    tags.key(&id).and_then(|k| tags.is_in_tag(item, k)) == Some(true)
}

pub fn tag_exists(host: &dyn Host, tag: &str) -> bool {
    let Ok(id) = Identifier::parse(tag) else { return false };
    host.tags().item_tag_names().is_some_and(|names| names.contains(&id))
}

/// Whether a filter still works: a bound tag under a valid prefix (`checkValidity`).
fn valid(host: &dyn Host, f: &Filter) -> bool {
    possible_filter(&f.tag) && tag_exists(host, &f.tag)
}

/// What `item` becomes: the first enabled filter whose tag holds it and gives an output.
fn convert(host: &dyn Host, filters: &[Filter], item: mod_api::ItemKey) -> Option<String> {
    filters.iter().filter(|f| f.enabled && possible_filter(&f.tag) && in_tag(host, item, &f.tag)).find_map(|f| result(f, &tag_members(host, &f.tag)).cloned())
}

/// Whether `item` has a tag that could be a filter (`hasFilterableTags`): what goes in by hand.
fn filterable(host: &dyn Host, item: mod_api::ItemKey) -> bool {
    host.tags().item_tags(item).unwrap_or_default().into_iter().any(|t| host.tags().name(t).is_some_and(|n| possible_filter(&n.to_string())))
}

/// The input's automation rule (`hasResult`): only items an enabled filter converts.
fn accepts(host: &mut dyn ServerHost, at: BlockSide, slot: usize, resource: &ItemResource) -> bool {
    if slot != INPUT {
        return true;
    }
    let Some(stack) = resource.to_stack(1) else { return false };
    let data = host.block_entity(at.level, at.pos).and_then(|e| e.data(&*host)).unwrap_or_default();
    convert(&*host, &read_filters(&data), stack.item()).is_some()
}

/// Menu data: filter count, first shown, worked this tick, any enabled filter broken, the
/// position (6), the rows (flags, tag, output id), then the side configuration.
const D_COUNT: usize = 0;
const D_FIRST: usize = 1;
const D_DID: usize = 2;
const D_BROKEN: usize = 3;
const D_POS: usize = 4;
const D_ROWS: usize = 10;
const ROW: usize = 1 + 2 * TEXT;
const SIDE_DATA: usize = D_ROWS + ROWS * ROW;
pub(crate) const DATA: usize = SIDE_DATA + crate::sides::MENU_SLOTS;

const W: f32 = 176.0;
const H: f32 = 210.0;
const INV_Y: f32 = 128.0;
const SCREEN_SLOTS: [Option<[f32; 2]>; SLOTS] = [Some([26.0, 98.0]), Some([134.0, 98.0])];
const NEW: [f32; 4] = [8.0, 78.0, 116.0, 16.0];
const UP: [f32; 4] = [128.0, 79.0, 18.0, 14.0];
const DOWN: [f32; 4] = [150.0, 79.0, 18.0, 14.0];

fn row(i: usize) -> [f32; 4] {
    [8.0, 16.0 + 20.0 * i as f32, 160.0, 20.0]
}

/// The warning tab's lines (`WarningType.INVALID_OREDICTIONIFICATOR_FILTER`).
fn broken(d: &[i32]) -> &'static [&'static str] {
    if d[D_BROKEN] != 0 { &["invalid_oredictionificator_filter"] } else { &[] }
}

/// The buttons of row `i`: previous, next, on/off, delete.
fn row_buttons(i: usize) -> [[f32; 4]; 4] {
    let y = row(i)[1] + 3.0;
    [[112.0, y, 12.0, 14.0], [125.0, y, 12.0, 14.0], [139.0, y, 14.0, 14.0], [155.0, y, 12.0, 14.0]]
}

/// An item's name by its id, an item's or a block's.
pub fn item_name(host: &dyn mod_api::ClientHost, id: &str) -> String {
    let k = id.replacen(':', ".", 1);
    host.translate(&format!("item.{k}")).or_else(|| host.translate(&format!("block.{k}"))).unwrap_or_else(|| id.to_owned())
}

/// The machine's place in the menu's data.
fn shown_pos(d: &[i32]) -> [i32; 3] {
    std::array::from_fn(|i| (d[D_POS + 2 * i] << 16) | (d[D_POS + 2 * i + 1] & 0xFFFF))
}

static SIDES: OnceLock<std::sync::Arc<crate::sides::BlockSides>> = OnceLock::new();

fn first_shown(nbt: &Compound, count: usize) -> usize {
    let first = match nbt.get(&"first".into()) {
        Some(Tag::Int(v)) => (*v).max(0) as usize,
        _ => 0,
    };
    first.min(count.saturating_sub(ROWS))
}

fn menu_data(host: &dyn Host, pos: [i32; 3], nbt: &Compound, did: bool) -> Vec<i32> {
    let filters = read_filters(nbt);
    let first = first_shown(nbt, filters.len());
    let mut d = vec![0; DATA];
    d[D_COUNT] = filters.len() as i32;
    d[D_FIRST] = first as i32;
    d[D_DID] = i32::from(did);
    d[D_BROKEN] = i32::from(filters.iter().any(|f| f.enabled && !valid(host, f)));
    for (i, v) in pos.iter().enumerate() {
        d[D_POS + 2 * i] = v >> 16;
        d[D_POS + 2 * i + 1] = v & 0xFFFF;
    }
    for (r, f) in filters.iter().skip(first).take(ROWS).enumerate() {
        let at = D_ROWS + r * ROW;
        let ok = valid(host, f);
        d[at] = 1 | (i32::from(f.enabled) << 1) | (i32::from(ok) << 2);
        d[at + 1..at + 1 + TEXT].copy_from_slice(&mb_screen::pack_text(&f.tag));
        let out = if ok { result(f, &tag_members(host, &f.tag)).cloned().unwrap_or_default() } else { String::new() };
        d[at + 1 + TEXT..at + ROW].copy_from_slice(&mb_screen::pack_text(&out));
    }
    if let Some(s) = SIDES.get() {
        d[SIDE_DATA..DATA].copy_from_slice(&crate::sides::menu_data(nbt, s));
    }
    d
}

struct Oredictionificator;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Oredictionificator {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Oredictionificator {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        write_filters(&mut nbt, &[]);
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(SLOTS), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        let filters = read_filters(&fields.nbt);
        let mut did = false;
        // `if (canFunction() && !inputSlot.isEmpty())`.
        let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
        if can_function
            && let Some(input) = fields.items[INPUT].clone()
            && let Some(out_id) = convert(&*host, &filters, input.item())
            && let Some(out_key) = Identifier::parse(&out_id).ok().and_then(|id| host.item_key(&id))
        {
            let max = host.max_stack_size(out_key).unwrap_or(64);
            let one = mod_api::ItemStack::of(out_key);
            let room = match &fields.items[OUTPUT] {
                None => max,
                Some(o) if crate::machine::fits(&fields.items[OUTPUT], &one, max) => max.saturating_sub(o.count()),
                Some(_) => 0,
            };
            let n = room.min(input.count());
            if n > 0 {
                crate::machine::take(&mut fields.items[INPUT], n);
                crate::machine::put(&mut fields.items[OUTPUT], &one.with_count(n));
                did = true;
            }
        }
        if let Some(sides) = SIDES.get()
            && let Some(items) = &sides.items
        {
            crate::sides::eject_items(host, level, pos, &fields.nbt.clone(), items, &mut fields.items);
        }
        if mb_screen::viewed(host.dimension(), pos) {
            let d = menu_data(&*host, pos, &fields.nbt, did);
            fields.data[..DATA].copy_from_slice(&d);
        }
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    /// 300 + row toggles, 310 + row previous output, 320 + row next, 330 + row deletes; 340 and
    /// 341 page up and down; the side configuration's.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        let id = event.context.id;
        let mut filters = read_filters(&fields.nbt);
        let first = first_shown(&fields.nbt, filters.len());
        match id {
            300..340 => {
                let i = first + (id % 10) as usize;
                if i >= filters.len() || id % 10 >= ROWS as i32 {
                    return;
                }
                match id / 10 {
                    30 => filters[i].enabled = !filters[i].enabled,
                    31 | 32 => {
                        let members = tag_members(&*host, &filters[i].tag);
                        filters[i].selected = step(&filters[i], &members, id / 10 == 31).or(filters[i].selected.take());
                    }
                    _ => {
                        filters.remove(i);
                    }
                }
                write_filters(&mut fields.nbt, &filters);
            }
            340 | 341 => {
                let next = if id == 340 { first.saturating_sub(1) } else { first + 1 };
                fields.nbt.insert("first".into(), Tag::Int(next.min(filters.len().saturating_sub(ROWS)) as i32));
            }
            _ => {
                let Some(s) = SIDES.get() else { return };
                if !crate::sides::press(&mut fields.nbt, s, id) {
                    return;
                }
            }
        }
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen { width: W, height: H, slots: crate::machine::screen_slots(SCREEN_SLOTS.to_vec()), inventory_x: 8.0, inventory_y: INV_Y, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if let Some(b) = crate::side_screen::screen_click(host, event, SIDE_DATA, W) {
            return Some(b);
        }
        if let Some(b) = crate::redstone::click(W, event.at, event.right) {
            return Some(b);
        }
        if crate::oredict_filter::is_open() {
            crate::oredict_filter::click(host, event.at);
            return None;
        }
        if event.data.len() < DATA {
            return None;
        }
        if mb_screen::inside(event.at, NEW) {
            if event.data[D_COUNT] < MAX_FILTERS as i32 {
                crate::oredict_filter::open(shown_pos(event.data), None, "");
            }
            return None;
        }
        if mb_screen::inside(event.at, UP) {
            return Some(340);
        }
        if mb_screen::inside(event.at, DOWN) {
            return Some(341);
        }
        for r in 0..ROWS {
            if event.data.get(D_ROWS + r * ROW).is_none_or(|v| *v == 0) {
                continue;
            }
            if let Some(b) = row_buttons(r).iter().position(|b| mb_screen::inside(event.at, *b)) {
                // `RadioButton.playDownSound`.
                if b == 2 {
                    crate::gui::beep(host, event.data[D_ROWS + r * ROW] & 2 == 0);
                }
                return Some(match b {
                    0 => 310,
                    1 => 320,
                    2 => 300,
                    _ => 330,
                } + r as i32);
            }
            // The rest of a row opens the filter (`GuiOredictionificator.onClick`).
            if mb_screen::inside(event.at, row(r)) {
                let base = D_ROWS + r * ROW;
                let tag = mb_screen::unpack_text(&event.data[base + 1..base + 1 + TEXT]);
                let out = mb_screen::unpack_text(&event.data[base + 1 + TEXT..base + ROW]);
                crate::oredict_filter::open(shown_pos(event.data), Some((event.data[D_FIRST] as usize + r, tag)), &out);
                return None;
            }
        }
        None
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        crate::side_screen::screen_tooltip(host, event, SIDE_DATA, W);
        if event.data.len() >= DATA {
            event.lines.extend(crate::redstone::tooltip(host, W, event.at, crate::sides::shown_redstone(&event.data[SIDE_DATA..])));
            event.lines.extend(crate::gui::warning_tooltip(host, event.at, W, broken(event.data)));
        }
        let tr = |k: &str| mb_screen::tr(host, k, &[]);
        if crate::oredict_filter::is_open() {
            crate::oredict_filter::tooltip(host, event.at, event.lines);
            return;
        }
        for r in 0..ROWS {
            if event.data.get(D_ROWS + r * ROW).is_none_or(|v| *v == 0) {
                continue;
            }
            let b = row_buttons(r);
            if mb_screen::inside(event.at, b[0]) {
                event.lines.push(tr("oredictionificator.mekanism.last_item"));
            } else if mb_screen::inside(event.at, b[1]) {
                event.lines.push(tr("oredictionificator.mekanism.next_item"));
            }
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let kinds = [crate::gui::SlotKind::Input, crate::gui::SlotKind::Output];
        crate::gui::background(&mut *event.draw, event.origin, [W, H], &SCREEN_SLOTS, |i| kinds[i], [8.0, INV_Y]);
        crate::text_input::attach(ID, shown_pos(d), 40, valid_char);
        let draw = &mut *event.draw;
        let tr = |k: &str| mb_screen::tr(host, k, &[]);
        // `GuiOredictionificator`: the title at y 6. Adapted: Mekanism's 236 wide panel has its
        // inventory and the label 30 further right; this one is 176 wide, so both start at 8.
        crate::gui::title(draw, event.origin, &tr("container.mekanism.oredictionificator"), [0.0, W], 6.0);
        crate::gui::inventory_label(draw, event.origin, &tr("container.inventory"), [8.0, H - 94.0]);
        let list = at([8.0, 15.0, 160.0, 62.0]);
        draw.fill(list, 0xFF_00_00_00);
        draw.fill([list[0] + 1.0, list[1] + 1.0, list[2] - 2.0, list[3] - 2.0], 0xFF_8B_8B_8B);
        for r in 0..ROWS {
            let base = D_ROWS + r * ROW;
            let flags = d[base];
            if flags == 0 {
                continue;
            }
            let rr = at(row(r));
            let enabled = flags & 2 != 0;
            let ok = flags & 4 != 0;
            if enabled && !ok {
                draw.fill([rr[0] + 1.0, rr[1] + 1.0, rr[2] - 2.0, rr[3] - 2.0], 0xFF_A0_50_50);
            }
            let tag = mb_screen::unpack_text(&d[base + 1..base + 1 + TEXT]);
            let out = mb_screen::unpack_text(&d[base + 1 + TEXT..base + ROW]);
            let key = Identifier::parse(&out).ok().and_then(|id| host.item_key(&id));
            if let Some(k) = key {
                draw.item(k, [rr[0] + 2.0, rr[1] + 2.0], 16.0);
            }
            let name = if out.is_empty() {
                tr("gui.mekanism.none")
            } else {
                item_name(host, &out)
            };
            let shade = if enabled { 0xFF_FF_FF_FF } else { 0xFF_50_50_50 };
            draw.text_scaled(&tag, [rr[0] + 20.0, rr[1] + 3.0], shade, false, 0.7);
            draw.text_scaled(&name, [rr[0] + 20.0, rr[1] + 11.0], shade, false, 0.7);
            let b = row_buttons(r);
            mb_screen::button(draw, at(b[0]), "<", ok, 0xFF_40_40_40);
            mb_screen::button(draw, at(b[1]), ">", ok, 0xFF_40_40_40);
            mb_screen::button(draw, at(b[2]), if enabled { "On" } else { "Off" }, true, if enabled { 0xFF_00_80_00 } else { 0xFF_80_00_00 });
            mb_screen::button(draw, at(b[3]), "X", true, 0xFF_A0_00_00);
        }
        if d[D_COUNT] == 0 {
            draw.text_scaled(&tr("filter.mekanism.oredictionificator"), [ox + 12.0, oy + 20.0], 0xFF_30_30_30, false, 0.7);
        }
        crate::miner_config::text_button(draw, at(NEW), &tr("button.mekanism.new_filter"), d[D_COUNT] < MAX_FILTERS as i32);
        let first = d[D_FIRST];
        for (rect, sprite, on) in [(UP, "mekanism:button/arrow_up", first > 0), (DOWN, "mekanism:button/arrow_down", first + (ROWS as i32) < d[D_COUNT])] {
            let r = at(rect);
            crate::gui::button_frame(draw, r, on);
            draw.sprite(sprite, [0.0, 0.0, 6.0, 6.0], [r[0] + (r[2] - 6.0) / 2.0, r[1] + (r[3] - 6.0) / 2.0, 6.0, 6.0], None);
        }
        crate::gui::warning_tab(draw, event.origin, W, broken(d));
        crate::gui::progress(draw, [ox + 64.0, oy + 102.0], if d[D_DID] != 0 { 1.0 } else { 0.0 });
        crate::redstone::draw_tab(draw, event.origin, W, crate::sides::shown_redstone(&d[SIDE_DATA..]));
        crate::oredict_filter::draw(host, draw, event.origin);
        crate::side_screen::screen_draw(host, event, SIDE_DATA, W);
    }
}

/// Only items with a filterable tag go in by hand (`hasFilterableTags`); nothing goes into the
/// output.
struct OdSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for OdSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container != mod_api::MenuContainer::Main {
            return;
        }
        match event.slot {
            INPUT => event.may_place &= filterable(host, event.stack.item()),
            OUTPUT => event.may_place = false,
            _ => {}
        }
    }
}

/// Characters of a tag name.
pub fn valid_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '/' | '.' | '-')
}

/// What the filter window of the oredictionificator at `pos` sent: a filter added, changed or
/// deleted, or the reason it can't be on the action bar.
pub fn edit_filter(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    let Some(level) = crate::text_input::near(host, player, pos, ID) else { return };
    let Some(be) = host.block_entity(level, pos) else { return };
    let data = be.data(&*host).unwrap_or_default();
    let mut filters = read_filters(&data);
    match crate::oredict_filter::apply(&*host, &mut filters, text) {
        Ok(true) => {}
        Ok(false) => return,
        Err(key) => {
            if let Some(p) = host.player(player) {
                crate::configurator::actionbar(host, p, &format!("{{\"translate\":\"{key}\",\"color\":\"red\"}}"));
            }
            return;
        }
    }
    let mut patch = Compound::new();
    write_filters(&mut patch, &filters);
    let _ = be.merge_data(host, patch);
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    r.block_container(
        &block,
        ModContainer {
            slots: SLOTS,
            faces: std::array::from_fn(|_| vec![INPUT, OUTPUT]),
            inputs: vec![INPUT],
            outputs: vec![OUTPUT],
            menu: Some(ID.to_owned()),
            ..Default::default()
        },
    );
    let be = r.block_entity_type(&crate::mek_id("oredictionificator")).blocks(&[ID]).build();
    let layout = crate::sides::ItemSlots { inputs: vec![INPUT], outputs: vec![OUTPUT], energy: crate::sides::NO_ENERGY, extra: None, pair: false, ..Default::default() };
    let items = crate::sides::provide_with_rule(r, block, &be, layout, |_, _| false, Some(accepts));
    let _ = SIDES.set(std::sync::Arc::new(crate::sides::BlockSides { items: Some(items), ..Default::default() }));
    r.block_entity_part(&be, Oredictionificator).expect("mekanism oredictionificator type");
    crate::own_block_part(r, block, Oredictionificator);
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
    r.menu_part(ID, OdSlots);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(tag: &str, selected: Option<&str>) -> Filter {
        Filter { tag: tag.into(), selected: selected.map(Into::into), enabled: true }
    }

    #[test]
    fn typed_tags_become_filters_under_the_valid_prefixes() {
        let exists = |t: &str| t == "c:ingots/tin" || t == "c:gems/diamond";
        assert_eq!(parse_filter("c:ingots/tin", exists), Ok("c:ingots/tin".into()));
        // No namespace means `c`, as Mekanism's field.
        assert_eq!(parse_filter("Ingots/Tin", exists), Ok("c:ingots/tin".into()));
        assert_eq!(parse_filter("c:gems/diamond", exists), Err("filter.mekanism.oredictionificator.unsupported_tag"));
        assert_eq!(parse_filter("c:ingots/lead", exists), Err("filter.mekanism.oredictionificator.unsupported_tag"));
        assert_eq!(parse_filter("a/b:ingots/tin", exists), Err("filter.mekanism.oredictionificator.invalid_namespace"));
        assert_eq!(parse_filter("c:ingots:tin", exists), Err("filter.mekanism.oredictionificator.invalid_path"));
        assert!(possible_filter("c:raw_materials/osmium") && !possible_filter("minecraft:ingots/iron"));
    }

    #[test]
    fn outputs_step_through_the_tag_and_fall_back_to_the_first() {
        let members: Vec<String> = ["mekanism:ingot_tin", "othermod:tin_ingot", "third:tin"].map(String::from).to_vec();
        assert_eq!(result(&f("c:ingots/tin", None), &members), Some(&members[0]));
        assert_eq!(result(&f("c:ingots/tin", Some("third:tin")), &members), Some(&members[2]));
        assert_eq!(result(&f("c:ingots/tin", Some("gone:tin")), &members), Some(&members[0]));
        assert_eq!(result(&f("c:ingots/tin", None), &[]), None);
        assert_eq!(step(&f("t", Some("third:tin")), &members, false).as_deref(), Some("mekanism:ingot_tin"));
        assert_eq!(step(&f("t", Some("mekanism:ingot_tin")), &members, true).as_deref(), Some("third:tin"));
        assert_eq!(step(&f("t", None), &members, true).as_deref(), Some("mekanism:ingot_tin"));
        assert_eq!(step(&f("t", None), &[], false), None);
    }

    #[test]
    fn filters_round_trip_and_the_screen_data_fits() {
        let mut off = f("c:dusts/lead", None);
        off.enabled = false;
        let filters = vec![f("c:ingots/tin", Some("mekanism:ingot_tin")), off];
        let mut nbt = Compound::new();
        write_filters(&mut nbt, &filters);
        assert_eq!(read_filters(&nbt), filters);
        nbt.insert("first".into(), Tag::Int(9));
        assert_eq!(first_shown(&nbt, 2), 0);
        assert_eq!(first_shown(&nbt, 5), 2);
        const { assert!(DATA < 250) };
        // The longest default tag fits the packed text.
        assert!("c:storage_blocks/raw_osmium".len() <= 2 * TEXT);
        // Rows, the field and the page buttons don't overlap the slots.
        assert!(row(ROWS - 1)[1] + 20.0 <= NEW[1]);
        assert!(NEW[1] + NEW[3] <= SCREEN_SLOTS[0].unwrap()[1]);
        // Nor do the slots reach the inventory label.
        assert!(SCREEN_SLOTS.iter().flatten().all(|p| p[1] + 17.0 <= H - 94.0));
        crate::gui::assert_slots_inside("oredictionificator", [W, H], INV_Y, &SCREEN_SLOTS);
    }
}
