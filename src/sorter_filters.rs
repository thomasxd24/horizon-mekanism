//! The logistical sorter's filters (`SorterFilter`: `SorterItemStackFilter`, `SorterTagFilter`,
//! `SorterModIDFilter`) and their screen (`GuiLogisticalSorter`): a scrolling list of any number
//! of filters (on/off, up and down arrows, shift to move to the top or bottom) above the New
//! Filter button, which opens the choice of kind (`GuiSorterFilerSelect`) and then the filter's
//! window (`GuiSorterItemStackFilter`, `GuiSorterTagFilter`, `GuiSorterModIDFilter`). The QIO
//! importer and exporter have the same list, three shown, with plainer windows
//! (`GuiQIOFilterHandler`, `QIOFilter`): [`Owner`] says whose it is.
//!
//! As in Mekanism the windows live on the client: a filter being edited reaches the server only
//! with Save (`PacketNewFilter`, `PacketEditFilter`) or Delete. The list itself comes in a
//! payload the client asks for whenever the hash in the menu data isn't its list's.
//!
//! The windows are drawn over the screen's items and dragged by their top (`windows.rs`); a tag
//! or mod id filter's slot shows the items it matches in turn, one a second
//! (`GuiSequencedSlotDisplay`).

use crate::entity_data::EntityData;
use crate::filters::{Filter, Mode};
use crate::miner_config as list;
use mod_api::{ClientHost, Compound, DrawContext, Host, ItemStack, PayloadCodec, PayloadId, Registrar, ServerHost, Tag, ToClient, ToServer};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The block entity data key of the filter list.
pub const KEY: &str = "sorter_filters";
/// `Item.ABSOLUTE_MAX_STACK_SIZE`.
pub const MAX_STACK: u32 = 99;
/// `BaseFilter.MAX_LENGTH`.
const MAX_TEXT: usize = 48;
/// The longest item (as SNBT) a filter takes, so that it fits a payload's string.
const MAX_ITEM: usize = 30_000;
/// The key its windows are placed by.
const WINDOW: &str = "filter";

/// Whose filters they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Owner {
    #[default]
    Sorter,
    Importer,
    Exporter,
}

impl Owner {
    const ALL: [Owner; 3] = [Owner::Sorter, Owner::Importer, Owner::Exporter];

    fn id(self) -> &'static str {
        match self {
            Owner::Sorter => crate::sorter::ID,
            Owner::Importer => "mekanism:qio_importer",
            Owner::Exporter => "mekanism:qio_exporter",
        }
    }
    fn qio(self) -> bool {
        self != Owner::Sorter
    }
    /// Filters shown at once (`FILTER_COUNT`).
    fn rows(self) -> usize {
        if self.qio() { 3 } else { list::ROWS }
    }
    fn size(self) -> [f32; 2] {
        if self.qio() { [236.0, 240.0] } else { SIZE }
    }
    fn holder(self) -> [f32; 4] {
        if self.qio() { [9.0, 30.0, 204.0, 68.0] } else { list::HOLDER }
    }
    fn new_border(self) -> [f32; 4] {
        if self.qio() { [9.0, 98.0, 204.0, 22.0] } else { list::NEW_BORDER }
    }
    fn new_button(self) -> [f32; 4] {
        if self.qio() { [10.0, 99.0, 202.0, 20.0] } else { list::NEW_BUTTON }
    }
    fn scroll(self) -> [f32; 4] {
        if self.qio() { [213.0, 30.0, 6.0, 90.0] } else { list::SCROLL }
    }
    fn row(self, i: usize) -> [f32; 4] {
        if self.qio() { [10.0, 31.0 + 22.0 * i as f32, 202.0, 22.0] } else { list::row(i) }
    }
    /// `MovableFilterButton`'s slot, on/off button and arrows.
    fn row_parts(self, i: usize) -> [[f32; 4]; 4] {
        if !self.qio() {
            return list::row_parts(i);
        }
        let r = self.row(i);
        [[r[0] + 2.0, r[1] + 2.0, 18.0, 18.0], [r[0] + r[2] - 25.0, r[1] + 7.0, 8.0, 8.0], [r[0] + r[2] - 14.0, r[1] + 3.0, 11.0, 7.0], [r[0] + r[2] - 14.0, r[1] + 12.0, 11.0, 7.0]]
    }
    /// The choice of kind, where it is now.
    fn select(self) -> [f32; 4] {
        crate::windows::place(WINDOW, crate::windows::centred(self.size(), [152.0, 90.0]))
    }
    /// A filter's window: `SORTER_FILTER_WIDTH` × 90, centred; the QIO's
    /// (`GuiQIOItemStackFilter`, `GuiQIOTagFilter`) 185 or 152 wide.
    fn edit(self, mode: Mode) -> [f32; 4] {
        let first = match (self.qio(), mode) {
            (false, _) => EDIT,
            (true, Mode::Item) => crate::windows::centred(self.size(), [185.0, 90.0]),
            (true, _) => crate::windows::centred(self.size(), [152.0, 90.0]),
        };
        crate::windows::place(WINDOW, first)
    }
    /// `getLeftButtonX`: Delete (or Cancel), and Save 62 further.
    fn buttons(self, mode: Mode) -> [[f32; 4]; 2] {
        let x = match (self.qio(), mode) {
            (false, _) => 24.0,
            (true, Mode::Item) => 29.0,
            (true, _) => 15.0,
        };
        [[x, 62.0, 60.0, 20.0], [x + 62.0, 62.0, 60.0, 20.0]]
    }
    fn fuzzy(self) -> [f32; 4] {
        if self.qio() { ALLOW } else { FUZZY }
    }
}

/// One `SorterFilter`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SorterFilter {
    pub mode: Mode,
    /// An item filter's item, one of it with its components, as SNBT.
    pub item: String,
    /// The tag or mod id (wildcards).
    pub text: String,
    pub enabled: bool,
    /// Items it names may still go out by auto-eject.
    pub allow_default: bool,
    pub size_mode: bool,
    pub min: u32,
    pub max: u32,
    pub color: Option<u8>,
    /// An item filter that ignores components.
    pub fuzzy: bool,
}

impl SorterFilter {
    pub fn new(mode: Mode) -> Self {
        SorterFilter { mode, item: String::new(), text: String::new(), enabled: true, allow_default: false, size_mode: false, min: 0, max: 0, color: None, fuzzy: false }
    }

    /// `hasFilter`.
    pub fn has_filter(&self) -> bool {
        if self.mode == Mode::Item { !self.item.is_empty() } else { !self.text.is_empty() }
    }

    /// The least and most that go at once (`mapInventory`; `getMin` of the eject).
    pub fn range(&self, single: bool) -> (u32, u32) {
        match (single, self.size_mode) {
            (true, _) => (1, 1),
            (false, true) => (self.min, self.max),
            (false, false) => (1, MAX_STACK),
        }
    }

    /// Whether it names an item: `id` with `tags`; `item` is the filter's own item id and
    /// `same` whether the two stacks agree with their components.
    pub fn names(&self, item: Option<&str>, id: &str, tags: &[String], same: bool) -> bool {
        match self.mode {
            Mode::Item => item == Some(id) && (self.fuzzy || same),
            mode => self.has_filter() && crate::filters::matches(&Filter { mode, text: self.text.clone(), requires: false }, None, id, tags),
        }
    }

    fn to_tag(&self) -> Tag {
        let mut c = Compound::new();
        c.insert("type".into(), Tag::Byte(self.mode as i8));
        c.insert("item".into(), Tag::String(self.item.as_str().into()));
        c.insert("text".into(), Tag::String(self.text.as_str().into()));
        for (k, v) in [("enabled", self.enabled), ("allow_default", self.allow_default), ("size", self.size_mode), ("fuzzy", self.fuzzy)] {
            c.insert(k.into(), Tag::Byte(i8::from(v)));
        }
        c.insert("min".into(), Tag::Int(self.min as i32));
        c.insert("max".into(), Tag::Int(self.max as i32));
        c.insert("color".into(), Tag::Byte(self.color.map_or(-1, |c| c as i8)));
        Tag::Compound(c)
    }

    fn of_tag(tag: &Tag) -> Option<Self> {
        let Tag::Compound(c) = tag else { return None };
        let int = |k: &str, d: i32| match c.get(&k.into()) {
            Some(Tag::Byte(v)) => i32::from(*v),
            Some(Tag::Int(v)) => *v,
            _ => d,
        };
        let s = |k: &str| match c.get(&k.into()) {
            Some(Tag::String(v)) => v.to_string_lossy(),
            _ => String::new(),
        };
        Some(SorterFilter {
            mode: Mode::of(int("type", 0)),
            item: s("item"),
            text: s("text"),
            enabled: int("enabled", 1) != 0,
            allow_default: int("allow_default", 0) != 0,
            size_mode: int("size", 0) != 0,
            min: int("min", 0).max(0) as u32,
            max: int("max", 0).max(0) as u32,
            color: color(int("color", -1)),
            fuzzy: int("fuzzy", 0) != 0,
        })
    }

    /// One string for the payloads: fields apart by `\u{1}`.
    pub fn encode(&self) -> String {
        let flags = u8::from(self.enabled) | u8::from(self.allow_default) << 1 | u8::from(self.size_mode) << 2 | u8::from(self.fuzzy) << 3;
        let color = self.color.map_or(-1, i32::from);
        format!("{}\u{1}{flags}\u{1}{}\u{1}{}\u{1}{color}\u{1}{}\u{1}{}", self.mode as i32, self.min, self.max, self.text, self.item)
    }

    pub fn decode(s: &str) -> Option<Self> {
        let p: Vec<&str> = s.splitn(7, '\u{1}').collect();
        let [mode, flags, min, max, c, text, item] = p[..] else { return None };
        let flags: u8 = flags.parse().ok()?;
        Some(SorterFilter {
            mode: Mode::of(mode.parse().ok()?),
            item: item.to_owned(),
            text: text.to_owned(),
            enabled: flags & 1 != 0,
            allow_default: flags & 2 != 0,
            size_mode: flags & 4 != 0,
            fuzzy: flags & 8 != 0,
            min: min.parse().ok()?,
            max: max.parse().ok()?,
            color: color(c.parse().ok()?),
        })
    }
}

fn color(v: i32) -> Option<u8> {
    (0..crate::transporters::COLORS.len() as i32).contains(&v).then_some(v as u8)
}

pub fn read(nbt: &Compound) -> Vec<SorterFilter> {
    match nbt.get(&KEY.into()) {
        Some(Tag::List(l)) => l.iter().filter_map(SorterFilter::of_tag).collect(),
        _ => Vec::new(),
    }
}

pub fn write(nbt: &mut Compound, filters: &[SorterFilter]) {
    nbt.insert(KEY.into(), Tag::List(filters.iter().map(SorterFilter::to_tag).collect()));
}

/// What the menu data carries of the list (FNV-1a), so a client knows when its own is old.
pub fn hash(filters: &[SorterFilter]) -> i32 {
    let mut h = 0x811C_9DC5_u32;
    for f in filters {
        for b in f.encode().bytes().chain([0]) {
            h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
    }
    h as i32
}

/// How many filters (and slots for their items) a sorter had before the list.
pub const LEGACY: usize = 12;
const LEGACY_KEYS: [&str; 5] = ["filter_config", "filter_colors", "allow_default", "size_min", "size_max"];

/// The filters of a sorter saved with twelve rows: `items` are the filter slots' items as SNBT.
/// Items matched by id alone then, so they become fuzzy filters; empty rows go.
pub fn from_legacy(nbt: &Compound, items: &[String]) -> Vec<SorterFilter> {
    let bytes = |k: &str| match nbt.get(&k.into()) {
        Some(Tag::ByteArray(b)) => b.iter().map(|v| *v as i8).collect(),
        _ => Vec::new(),
    };
    let (colors, allow, min, max) = (bytes("filter_colors"), bytes("allow_default"), bytes("size_min"), bytes("size_max"));
    let at = |b: &[i8], i: usize, d: i8| i32::from(b.get(i).copied().unwrap_or(d));
    let rows = crate::filters::read(nbt, LEGACY);
    let mut out: Vec<SorterFilter> = Vec::new();
    for (i, row) in rows.into_iter().enumerate() {
        let max = at(&max, i, 0).clamp(0, 64) as u32;
        let f = SorterFilter {
            item: if row.mode == Mode::Item { items.get(i).cloned().unwrap_or_default() } else { String::new() },
            text: if row.mode == Mode::Item { String::new() } else { row.text },
            allow_default: at(&allow, i, 0) != 0,
            size_mode: max > 0,
            min: (at(&min, i, 0).max(0) as u32).min(max),
            max,
            color: color(at(&colors, i, -1)),
            fuzzy: row.mode == Mode::Item,
            ..SorterFilter::new(row.mode)
        };
        if f.has_filter() && !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// Moves a sorter's twelve filter rows into the list on its first tick, and gives the items in
/// the old filter slots back on top of it (the slots stay, empty and out of sight).
pub fn migrate(host: &mut dyn ServerHost, level: mod_api::LevelRef, pos: [i32; 3], nbt: &mut Compound, items: &mut [Option<ItemStack>]) {
    if !nbt.contains_key(&KEY.into()) {
        let snbt: Vec<String> = items.iter().take(LEGACY).map(|s| s.as_ref().and_then(|s| one(&*host, s)).unwrap_or_default()).collect();
        let filters = from_legacy(nbt, &snbt);
        write(nbt, &filters);
        for k in LEGACY_KEYS {
            nbt.remove(&k.into());
        }
    }
    for slot in items.iter_mut().take(LEGACY) {
        if let Some(stack) = slot.take() {
            let _ = level.pop_resource(host, [pos[0], pos[1] + 1, pos[2]], stack);
        }
    }
}

/// One of `stack`, as SNBT.
pub fn one(host: &dyn Host, stack: &ItemStack) -> Option<String> {
    let mut one = stack.clone();
    one.set_count(1).ok()?;
    host.item_to_snbt(&one).filter(|s| s.len() <= MAX_ITEM)
}

// ---- Payloads ------------------------------------------------------------------------------

/// The filters of the block at `pos`.
#[derive(PayloadCodec)]
pub struct Shown {
    pos: Vec<i32>,
    filters: Vec<String>,
}

/// A change to the filters of the block at `pos`, or a request for them.
#[derive(PayloadCodec)]
pub struct Edit {
    pos: Vec<i32>,
    op: i32,
    index: i32,
    /// The filter as the client knew it, and what it becomes.
    old: String,
    new: String,
}

mod op {
    pub const REQUEST: i32 = 0;
    pub const NEW: i32 = 1;
    pub const EDIT: i32 = 2;
    pub const DELETE: i32 = 3;
    pub const TOGGLE: i32 = 4;
    pub const UP: i32 = 5;
    pub const TOP: i32 = 6;
    pub const DOWN: i32 = 7;
    pub const BOTTOM: i32 = 8;
}

static TO_CLIENT: OnceLock<ToClient<Shown>> = OnceLock::new();
static TO_SERVER: OnceLock<ToServer<Edit>> = OnceLock::new();

/// Applies one change; whether it did anything (`FilterManager`, `SortableFilterManager`).
pub fn apply(filters: &mut Vec<SorterFilter>, op: i32, index: usize, old: Option<&SorterFilter>, new: Option<SorterFilter>) -> bool {
    match op {
        op::NEW => match new {
            Some(f) if !filters.contains(&f) => {
                filters.push(f);
                true
            }
            _ => false,
        },
        op::EDIT | op::DELETE => {
            let Some(at) = filters.iter().position(|f| Some(f) == old) else { return false };
            match new.filter(|_| op == op::EDIT) {
                None if op == op::EDIT => false,
                Some(f) if f == filters[at] => false,
                // `HashList.replace`: a filter that exists already isn't kept twice.
                Some(f) if !filters.contains(&f) => {
                    filters[at] = f;
                    true
                }
                _ => {
                    filters.remove(at);
                    true
                }
            }
        }
        _ if index >= filters.len() => false,
        op::TOGGLE => {
            filters[index].enabled = !filters[index].enabled;
            true
        }
        op::UP | op::TOP | op::DOWN | op::BOTTOM => {
            list::move_filter(filters, index, match op {
                op::UP => -1,
                op::TOP => -2,
                op::DOWN => 1,
                _ => 2,
            });
            true
        }
        _ => false,
    }
}

/// A filter from a client, if it is one its window could save.
fn checked(host: &dyn Host, owner: Owner, s: &str) -> Option<SorterFilter> {
    let mut f = SorterFilter::decode(s)?;
    if owner.qio() {
        // A `QIOFilter` has none of these.
        f = SorterFilter { allow_default: false, size_mode: false, min: 0, max: 0, color: None, ..f };
    }
    if f.min > f.max || f.max > MAX_STACK {
        return None;
    }
    if f.mode == Mode::Item {
        f.text.clear();
        f.item = one(host, &host.item_from_snbt(&f.item)?)?;
    } else {
        f.item.clear();
        f.fuzzy = false;
        if f.text.chars().count() > MAX_TEXT || !f.text.chars().all(crate::filters::valid_char) {
            return None;
        }
    }
    f.has_filter().then_some(f)
}

fn received(host: &mut dyn ServerHost, uuid: u128, edit: &Edit) {
    let [x, y, z] = edit.pos[..] else { return };
    let pos = [x, y, z];
    let Some((owner, level)) = Owner::ALL.into_iter().find_map(|o| Some((o, crate::text_input::near(host, uuid, pos, o.id())?))) else { return };
    let Some(be) = host.block_entity(level, pos) else { return };
    let mut filters = read(&be.data(&*host).unwrap_or_default());
    if edit.op != op::REQUEST {
        let (old, new) = (SorterFilter::decode(&edit.old), checked(&*host, owner, &edit.new));
        if apply(&mut filters, edit.op, usize::try_from(edit.index).unwrap_or(usize::MAX), old.as_ref(), new) {
            let mut patch = Compound::new();
            write(&mut patch, &filters);
            let _ = be.merge(host, patch);
        }
    }
    if let (Some(token), Some(player)) = (TO_CLIENT.get(), host.player(uuid)) {
        let _ = token.send(host, player, &Shown { pos: pos.to_vec(), filters: filters.iter().map(SorterFilter::encode).collect() });
    }
}

// ---- Screen (`GuiFilterHolder`) -------------------------------------------------------------

pub const SIZE: [f32; 2] = [list::W, list::H];
pub const INV: [f32; 2] = list::INV;
const SINGLE: [f32; 4] = [12.0, 46.0, 14.0, 14.0];
const ROUND_ROBIN: [f32; 4] = [12.0, 76.0, 14.0, 14.0];
const AUTO: [f32; 4] = [12.0, 106.0, 14.0, 14.0];
/// The default colour's slot (its button is the 16 × 16 inside).
const DEFAULT: [f32; 4] = [12.0, 136.0, 18.0, 18.0];
const EDIT: [f32; 4] = crate::windows::centred(SIZE, [200.0, 90.0]);
const COLOR: [f32; 4] = [7.0, 43.0, 18.0, 18.0];
const ALLOW: [f32; 4] = [148.0, 18.0, 11.0, 11.0];
const MIN: [f32; 4] = [174.0, 31.0, 20.0, 11.0];
const MAX: [f32; 4] = [174.0, 43.0, 20.0, 11.0];
const SIZE_MODE: [f32; 4] = [148.0, 56.0, 11.0, 11.0];
const FUZZY: [f32; 4] = [148.0, 68.0, 11.0, 11.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Text,
    Min,
    Max,
}

const FIELDS: [(Field, [f32; 4]); 3] = [(Field::Text, list::EDIT_TEXT), (Field::Min, MIN), (Field::Max, MAX)];

/// The window over the screen.
#[derive(Clone, Debug, Default, PartialEq)]
enum Popup {
    #[default]
    None,
    Select,
    /// The filter as it was (None: a new one) and as edited.
    Edit(Option<SorterFilter>, SorterFilter),
}

/// The open screen, on the client.
#[derive(Default)]
struct Client {
    owner: Owner,
    pos: [i32; 3],
    /// The sorter sends one item at a time (`isSingleItem`), for the size mode's lines.
    single: bool,
    /// Drawn this frame: its window goes over the screen's items (`screen_render_foreground`).
    drawn: bool,
    /// The items the last tag or mod id filters match.
    matching: std::collections::HashMap<(i32, String), Vec<String>>,
    filters: Vec<SorterFilter>,
    /// The hash of `filters` (None: none came yet).
    hash: Option<i32>,
    asked: Option<Instant>,
    top: usize,
    popup: Popup,
    field: Option<Field>,
    /// What the text, min and max fields hold.
    values: [String; 3],
    /// Why saving failed (a lang key), for five seconds.
    status: Option<(&'static str, Instant)>,
    queue: Vec<Edit>,
}

static CLIENT: Mutex<Option<Client>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Client) -> T) -> T {
    let mut g = CLIENT.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Client::default))
}

impl Client {
    fn send(&mut self, op: i32, index: usize, old: String, new: String) {
        self.queue.push(Edit { pos: self.pos.to_vec(), op, index: index as i32, old, new });
    }

    fn fail(&mut self, key: &'static str) {
        self.status = Some((key, Instant::now()));
    }

    fn status(&self) -> Option<&'static str> {
        self.status.filter(|(_, at)| at.elapsed() < Duration::from_secs(5)).map(|(k, _)| k)
    }

    /// Lets the focused field go, keeping what it holds.
    fn blur(&mut self) {
        if let Some(f) = self.field.take() {
            self.values[f as usize] = crate::text_input::typed(self.owner.id());
            crate::text_input::set_focus(self.owner.id(), false);
        }
    }

    fn focus(&mut self, field: Field) {
        self.blur();
        self.field = Some(field);
        let (max, ok): (usize, fn(char) -> bool) = if field == Field::Text { (MAX_TEXT, text_char) } else { (2, |c| c.is_ascii_digit()) };
        // With a prefix Enter sends an empty text too.
        let id = self.owner.id();
        crate::text_input::set_prefix(id, crate::filters::PREFIX);
        crate::text_input::set_rules(id, max, ok);
        crate::text_input::set_text(id, &self.values[field as usize]);
        crate::text_input::set_focus(id, true);
    }

    fn open(&mut self, popup: Popup) {
        self.blur();
        self.status = None;
        self.values = Default::default();
        if let Popup::Edit(_, f) = &popup {
            self.values = [String::new(), f.min.to_string(), f.max.to_string()];
        }
        self.popup = popup;
        crate::windows::forget(WINDOW);
        // `GuiTextFilter.init`: ready to type.
        if matches!(&self.popup, Popup::Edit(_, f) if f.mode != Mode::Item) {
            self.focus(Field::Text);
        }
    }

    /// The open window's place, from the screen's corner.
    fn window(&self) -> Option<[f32; 4]> {
        match &self.popup {
            Popup::None => None,
            Popup::Select => Some(self.owner.select()),
            Popup::Edit(_, f) => Some(self.owner.edit(f.mode)),
        }
    }

    /// `GuiTextFilter.setText`: the typed tag or mod id becomes the filter's. `known` says
    /// whether anything has it.
    fn set_text(&mut self, known: impl FnOnce(Mode, &str) -> bool) -> bool {
        let text = self.values[0].to_lowercase();
        let Popup::Edit(_, f) = &mut self.popup else { return false };
        let tag = f.mode == Mode::Tag;
        let error = if text.is_empty() {
            Some(no_filter(f.mode))
        } else if text == f.text {
            Some(if tag { "filter.mekanism.tag.same_key" } else { "filter.mekanism.modid.same_id" })
        } else if !known(f.mode, &text) {
            Some("filter.mekanism.no_matches")
        } else {
            None
        };
        if let Some(e) = error {
            self.fail(e);
            return false;
        }
        f.text = text;
        self.values[0].clear();
        self.status = None;
        true
    }

    /// `validateAndSaveSorterFilter`.
    fn save(&mut self, known: impl FnOnce(Mode, &str) -> bool) {
        self.blur();
        if !self.values[0].is_empty() && !self.set_text(known) {
            return;
        }
        let Popup::Edit(orig, mut f) = self.popup.clone() else { return };
        if !f.has_filter() {
            return self.fail(no_filter(f.mode));
        }
        if self.owner.qio() {
            return self.store(orig, &f);
        }
        let (Ok(min), Ok(max)) = (self.values[1].parse::<u32>(), self.values[2].parse::<u32>()) else { return self.fail("filter.mekanism.sorter.size_missing") };
        if min > max {
            return self.fail("filter.mekanism.sorter.max_less_than_min");
        }
        if max > MAX_STACK {
            return self.fail("filter.mekanism.sorter.over_sized");
        }
        (f.min, f.max) = (min, max);
        self.store(orig, &f);
    }

    /// `saveFilter`.
    fn store(&mut self, orig: Option<SorterFilter>, f: &SorterFilter) {
        match orig {
            Some(o) => self.send(op::EDIT, 0, o.encode(), f.encode()),
            None => self.send(op::NEW, 0, String::new(), f.encode()),
        }
        self.open(Popup::None);
    }

    fn scroll_top(&self) -> usize {
        self.top.min(self.filters.len().saturating_sub(self.owner.rows()))
    }
}

/// What the text field takes (`GuiTextFilter` lowers capitals).
fn text_char(c: char) -> bool {
    crate::filters::valid_char(c.to_ascii_lowercase())
}

/// `getNoFilterSaveError`.
fn no_filter(mode: Mode) -> &'static str {
    match mode {
        Mode::Item => "filter.mekanism.item.no_item",
        Mode::Tag => "filter.mekanism.tag.no_key",
        Mode::Mod => "filter.mekanism.modid.no_id",
    }
}

/// The items filter `f`'s tag or mod id matches (`TagCache.getTagItems`, `getModIdItems`).
fn matching(host: &dyn ClientHost, mode: Mode, text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    match mode {
        _ if text.is_empty() => {}
        Mode::Item => {}
        Mode::Mod => out.extend(host.item_ids().iter().map(ToString::to_string).filter(|id| crate::filters::glob(text, id.split(':').next().unwrap_or_default()))),
        Mode::Tag => {
            let tags = host.tags();
            for name in tags.item_tag_names().unwrap_or_default() {
                if !crate::filters::glob(text, &name.to_string()) {
                    continue;
                }
                for item in tags.key(&name).and_then(|k| tags.items(k)).unwrap_or_default() {
                    let id = item.id(host);
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
            }
        }
    }
    out
}

/// Whether anything matches (`hasMatchingTargets`); while no tags are known, any does.
fn known(host: &dyn ClientHost, mode: Mode, text: &str) -> bool {
    mode == Mode::Tag && host.tags().item_tag_names().is_none_or(|n| n.is_empty()) || !matching(host, mode, text).is_empty()
}

fn shift(host: &dyn ClientHost) -> bool {
    host.is_key_down("key.keyboard.left.shift") || host.is_key_down("key.keyboard.right.shift")
}

/// A press anywhere while a window is open: on the window it goes to it, over the player's slots
/// (the lowest 90 pixels) it goes on, and elsewhere it does nothing
/// (`GuiWindow.mouseClickedPre`, `InteractionStrategy.CONTAINER`).
pub fn clicked(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> mod_api::Flow {
    let [ox, oy, ..] = event.screen.rect;
    let at = [event.screen.mouse[0] - ox, event.screen.mouse[1] - oy];
    let Some((window, [w, h])) = with(|c| (event.screen.menu == Some(c.owner.id())).then(|| c.window().map(|r| (r, c.owner.size()))).flatten()) else { return mod_api::Flow::Continue };
    if !crate::mb_screen::inside(at, window) {
        return if crate::mb_screen::inside(at, [0.0, h - 90.0, w, 90.0]) { mod_api::Flow::Continue } else { mod_api::Flow::Cancel };
    }
    if event.button > 1 {
        return mod_api::Flow::Cancel;
    }
    if event.button == 0 {
        crate::windows::press(WINDOW, window, [ox, oy], at);
    }
    click(host, at, event.button == 1);
    mod_api::Flow::Cancel
}

/// Escape closes the window, not the screen (`GuiWindow.keyPressed`).
pub fn key_pressed(event: &mut mod_api::ScreenKeyPressedPreEvent<'_>) -> mod_api::Flow {
    if event.key != "key.keyboard.escape" {
        return mod_api::Flow::Continue;
    }
    with(|c| {
        if event.screen.menu != Some(c.owner.id()) || c.popup == Popup::None {
            return mod_api::Flow::Continue;
        }
        c.open(Popup::None);
        mod_api::Flow::Cancel
    })
}

/// A press on the screen (`at` from its top left): the menu button it sends.
/// A QIO block's own buttons are its screen's ([`crate::sides::button::NOTHING`] otherwise).
pub fn click(host: &dyn ClientHost, at: [f32; 2], right: bool) -> i32 {
    let shift = shift(host);
    let carried = || host.screen_menu().and_then(|m| m.carried(host)).flatten();
    let (id, toggled) = with(|c| {
        let queued = c.queue.len();
        let id = pressed(c, at, right, shift, || carried().and_then(|s| Some((one(host, &s)?, s.item().id(host)))), |m, t| known(host, m, t));
        let edit = c.queue.get(queued).filter(|e| e.op == op::TOGGLE);
        (id, edit.and_then(|e| c.filters.get(e.index as usize)).map(|f| !f.enabled))
    });
    // A filter's `RadioButton` beeps.
    if let Some(on) = toggled {
        crate::gui::beep(host, on);
    }
    id
}

/// `carried` is the held stack as SNBT and its id.
fn pressed(c: &mut Client, at: [f32; 2], right: bool, shift: bool, carried: impl FnOnce() -> Option<(String, String)>, known: impl FnOnce(Mode, &str) -> bool) -> i32 {
    use crate::sorter::button;
    let inside = |r: [f32; 4]| crate::mb_screen::inside(at, r);
    c.blur();
    match &mut c.popup {
        Popup::Select => {
            let w = c.owner.select();
            if inside(list::add(w, list::CLOSE)) {
                c.open(Popup::None);
            } else if let Some(i) = (0..3).find(|&i| inside(select_button(w, i))) {
                c.open(Popup::Edit(None, SorterFilter::new(Mode::of(i as i32))));
            }
            return button::NOTHING;
        }
        Popup::Edit(orig, f) => {
            let (owner, w) = (c.owner, c.owner.edit(f.mode));
            let inside = |r: [f32; 4]| inside(list::add(w, r));
            let sorter = !owner.qio();
            let [delete, save] = owner.buttons(f.mode);
            if sorter && inside(COLOR) {
                f.color = if right {
                    crate::sorter::step_color(f.color, true)
                } else if shift {
                    None
                } else {
                    crate::sorter::step_color(f.color, false)
                };
            } else if right {
            } else if inside(if orig.is_none() { list::EDIT_BACK } else { list::CLOSE }) {
                let next = if orig.is_none() { Popup::Select } else { Popup::None };
                c.open(next);
            } else if inside(list::EDIT_SLOT) {
                match (f.mode, shift) {
                    (Mode::Item, true) => f.item.clear(),
                    (Mode::Item, false) => {
                        if let Some((snbt, _)) = carried() {
                            f.item = snbt;
                        }
                    }
                    (Mode::Mod, false) => {
                        if let Some((_, id)) = carried() {
                            f.text = id.split(':').next().unwrap_or_default().to_owned();
                        }
                    }
                    _ => {}
                }
            } else if sorter && inside(ALLOW) {
                f.allow_default = !f.allow_default;
            } else if sorter && inside(SIZE_MODE) {
                f.size_mode = !f.size_mode;
            } else if f.mode == Mode::Item && inside(owner.fuzzy()) {
                f.fuzzy = !f.fuzzy;
            } else if inside(delete) {
                if let Some(o) = orig {
                    let old = o.encode();
                    c.send(op::DELETE, 0, old, String::new());
                }
                c.open(Popup::None);
            } else if f.mode != Mode::Item && inside(crate::gui::checkmark(list::EDIT_TEXT)) {
                c.set_text(known);
                c.focus(Field::Text);
            } else if inside(save) {
                c.save(known);
            } else {
                let text = f.mode != Mode::Item;
                if let Some((field, _)) = FIELDS.iter().find(|(field, r)| (if *field == Field::Text { text } else { sorter }) && inside(*r)) {
                    c.focus(*field);
                }
            }
            return button::NOTHING;
        }
        Popup::None => {}
    }
    if c.owner == Owner::Sorter && inside(DEFAULT) {
        return if right {
            button::DEFAULT_BACK
        } else if shift {
            button::DEFAULT_CLEAR
        } else {
            button::DEFAULT
        };
    }
    if right {
        return button::NOTHING;
    }
    for (r, b) in [(SINGLE, button::SINGLE), (ROUND_ROBIN, button::ROUND_ROBIN), (AUTO, button::AUTO)] {
        if c.owner == Owner::Sorter && inside(r) {
            return b;
        }
    }
    let (owner, rows) = (c.owner, c.owner.rows());
    if inside(owner.new_button()) {
        c.open(Popup::Select);
    } else if inside(owner.scroll()) {
        let steps = c.filters.len().saturating_sub(rows);
        let bar = owner.scroll();
        let t = ((at[1] - bar[1]) / bar[3]).clamp(0.0, 1.0);
        c.top = (t * steps as f32).round() as usize;
    } else if let Some(i) = (0..rows).find(|i| inside(owner.row(*i))) {
        let index = c.scroll_top() + i;
        let Some(f) = c.filters.get(index).cloned() else { return button::NOTHING };
        let [_, radio, up, down] = owner.row_parts(i);
        let op = if inside(radio) {
            op::TOGGLE
        } else if index > 0 && inside(up) {
            if shift { op::TOP } else { op::UP }
        } else if index + 1 < c.filters.len() && inside(down) {
            if shift { op::BOTTOM } else { op::DOWN }
        } else {
            c.open(Popup::Edit(Some(f.clone()), f));
            return button::NOTHING;
        };
        c.send(op, index, String::new(), String::new());
    }
    button::NOTHING
}

/// Enter in a field of the sorter's, importer's or exporter's window (`text_input`): the tag or
/// mod id is taken over; a size stays. False when `menu` has no window field focused.
pub fn entered(host: &dyn ClientHost, menu: &str, text: &str) -> bool {
    let text = text.strip_prefix(crate::filters::PREFIX).unwrap_or(text);
    with(|c| {
        if menu != c.owner.id() {
            return false;
        }
        let Some(field) = c.field.take() else { return false };
        c.values[field as usize] = text.to_owned();
        if field == Field::Text {
            c.set_text(|m, t| known(host, m, t));
        }
        c.focus(field);
        true
    })
}

/// The wheel over the filter list scrolls it.
pub fn scrolled(event: &mut mod_api::ScreenMouseScrolledPreEvent<'_>) -> mod_api::Flow {
    if event.screen.menu != Some(with(|c| c.owner.id())) {
        return mod_api::Flow::Continue;
    }
    let [ox, oy, ..] = event.screen.rect;
    let at = [event.screen.mouse[0] - ox, event.screen.mouse[1] - oy];
    let (holder, bar) = with(|c| (c.owner.holder(), c.owner.scroll()));
    let area = [holder[0], holder[1], holder[2] + bar[2], bar[3]];
    if !crate::mb_screen::inside(at, area) {
        return mod_api::Flow::Continue;
    }
    with(|c| {
        if c.popup == Popup::None {
            let top = c.scroll_top();
            c.top = if event.scroll[1] > 0.0 { top.saturating_sub(1) } else { top + 1 };
            c.top = c.scroll_top();
        }
    });
    mod_api::Flow::Cancel
}

/// A screen closed: its window doesn't come back with the next one.
pub fn closed() {
    with(|c| {
        c.blur();
        c.popup = Popup::None;
        c.top = 0;
        c.matching.clear();
        crate::windows::forget(WINDOW);
    });
}

/// Sends what the screen left waiting.
pub fn client_tick(host: &mut dyn ClientHost) {
    let queue = with(|c| std::mem::take(&mut c.queue));
    if let Some(token) = TO_SERVER.get() {
        for e in &queue {
            let _ = token.send(host, e);
        }
    }
}

/// The screen's menu data: the default colour (0 none, else index + 1) and its switches.
pub struct Data {
    pub pos: [i32; 3],
    pub hash: i32,
    pub default: i32,
    pub auto: bool,
    pub single: bool,
    pub round_robin: bool,
}

/// `ColorButton`: the colour, or an empty slot.
fn color_slot(draw: &mut dyn DrawContext, r: [f32; 4], color: Option<u8>) {
    let inner = [r[0] + 1.0, r[1] + 1.0];
    crate::gui::slot_frame(draw, inner, crate::gui::SlotKind::Normal);
    if let Some(c) = color {
        draw.fill([inner[0], inner[1], 16.0, 16.0], 0xFF_00_00_00 | crate::transporters::COLORS[usize::from(c)].1);
    }
}

fn item_slot(draw: &mut dyn DrawContext, r: [f32; 4], item: Option<ItemStack>) {
    let at = [r[0] + 1.0, r[1] + 1.0];
    crate::gui::slot_frame(draw, at, crate::gui::SlotKind::Normal);
    if let Some(stack) = item {
        draw.gui_draw_item_with(&stack, at, None);
    }
}

fn item_name(host: &dyn ClientHost, snbt: &str) -> String {
    if snbt.is_empty() {
        return String::new();
    }
    host.item_from_snbt(snbt).map(|s| crate::tooltips::name_of(host, &s.item().id(host))).unwrap_or_default()
}

fn color_name(host: &dyn ClientHost, color: Option<u8>) -> String {
    let key = color.map_or("gui.mekanism.none".to_owned(), |c| format!("color.mekanism.{}", crate::transporters::COLORS[usize::from(c)].0));
    crate::mb_screen::tr(host, &key, &[])
}

/// `text` in `width`, scrolling when it is longer (`drawScrollingString`).
pub(crate) fn fitted(draw: &mut dyn DrawContext, text: &str, at: [f32; 2], width: f32, color: u32, scale: f32) {
    crate::gui::scroll_text(draw, text, at, width, color, scale);
}

/// A kind's button in the choice at `w`.
fn select_button(w: [f32; 4], i: usize) -> [f32; 4] {
    list::add(w, [12.0, 19.0 + 20.0 * i as f32, 128.0, 20.0])
}

/// The filter's item, or the ones its tag or mod id matches in turn.
fn shown_item(host: &dyn ClientHost, matching: &std::collections::HashMap<(i32, String), Vec<String>>, f: &SorterFilter) -> Option<ItemStack> {
    if f.mode == Mode::Item {
        return host.item_from_snbt(&f.item).filter(|_| !f.item.is_empty());
    }
    let items = matching.get(&(f.mode as i32, f.text.clone())).filter(|l| !l.is_empty())?;
    let id = &items[crate::gui::seconds_open() as usize % items.len()];
    host.item_key(&mod_api::Identifier::parse(id).ok()?).map(ItemStack::of)
}

pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], d: &Data) {
    draw_sorter(host, draw, origin, d);
    with(|c| c.single = d.single);
    draw_list(host, draw, origin, Owner::Sorter, d.pos, d.hash);
}

/// The filter list of the block at `pos`, `hash` as its menu data has it: what a screen draws
/// after its own background.
pub fn draw_list(host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], owner: Owner, pos: [i32; 3], hash: i32) {
    crate::text_input::attach(owner.id(), pos, 2, text_char);
    crate::windows::gui(draw.size());
    with(|c| {
        if (c.owner, c.pos) != (owner, pos) {
            let queue = std::mem::take(&mut c.queue);
            *c = Client { owner, pos, queue, single: c.single, ..Default::default() };
        }
        c.drawn = true;
        if c.hash != Some(hash) && c.asked.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
            c.asked = Some(Instant::now());
            c.send(op::REQUEST, 0, String::new(), String::new());
        }
        let edited = if let Popup::Edit(_, f) = &c.popup { Some(f) } else { None };
        let (top, rows) = (c.scroll_top(), owner.rows());
        for f in c.filters.iter().skip(top).take(rows).chain(edited).filter(|f| f.mode != Mode::Item && !f.text.is_empty()) {
            c.matching.entry((f.mode as i32, f.text.clone())).or_insert_with(|| matching(host, f.mode, &f.text));
        }
        draw_rows(host, draw, origin, c);
    });
}

fn draw_sorter(host: &dyn ClientHost, draw: &mut dyn DrawContext, [ox, oy]: [f32; 2], d: &Data) {
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let on_off = |b: bool| tr(if b { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[]);
    crate::gui::background(draw, [ox, oy], SIZE, &[], |_| crate::gui::SlotKind::Normal, INV);
    crate::mb_screen::inner_screen(draw, at(list::LEFT_SCREEN), &[], 0.8);
    let [sx, sy, sw, _] = at(list::LEFT_SCREEN);
    for (text, x, y) in [
        (tr("filter.mekanism.filter.count", &[&with(|c| c.filters.len()).to_string()]), 0.0, 4.0),
        (tr("logistical_sorter.mekanism.single_item", &[]), 0.0, 19.0),
        (on_off(d.single), 14.0, 32.0),
        (tr("logistical_sorter.mekanism.round_robin", &[]), 0.0, 49.0),
        (on_off(d.round_robin), 14.0, 62.0),
        (tr("logistical_sorter.mekanism.auto_eject", &[]), 0.0, 79.0),
        (on_off(d.auto), 14.0, 92.0),
        (tr("logistical_sorter.mekanism.default", &[]), 0.0, 109.0),
    ] {
        fitted(draw, &text, [sx + x + 5.0, sy + y], sw - x - 7.0, 0xFF_3C_FE_9A, 0.8);
    }
    crate::gui::image_button(draw, at(SINGLE), "mekanism:button/single", true);
    crate::gui::image_button(draw, at(ROUND_ROBIN), "mekanism:button/round_robin", true);
    crate::gui::image_button(draw, at(AUTO), "mekanism:button/auto_eject", true);
    color_slot(draw, at(DEFAULT), color(d.default - 1));
}

/// The filter list and its New Filter button (`GuiFilterHolder`, `GuiQIOFilterHandler`).
fn draw_rows(host: &dyn ClientHost, draw: &mut dyn DrawContext, [ox, oy]: [f32; 2], c: &Client) {
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let owner = c.owner;
    crate::gui::holder(draw, at(owner.holder()));
    crate::gui::holder(draw, at(owner.new_border()));
    let (top, steps) = (c.scroll_top(), c.filters.len().saturating_sub(owner.rows()));
    let bar = at(owner.scroll());
    crate::gui::scroll_bar(draw, [bar[0] + 1.0, bar[1] + 1.0, 4.0, bar[3] - 2.0], if steps == 0 { 0.0 } else { top as f32 / steps as f32 });
    for (i, f) in c.filters.iter().skip(top).take(owner.rows()).enumerate() {
        let r = at(owner.row(i));
        row_background(draw, r);
        // `MovableFilterButton`: indigo item, green tag, red mod id filters at 30%.
        draw.fill(r, [0x4D_55_00_FF, 0x4D_55_FF_55, 0x4D_FF_55_55][f.mode as usize]);
        let [slot, radio, up, down] = owner.row_parts(i);
        item_slot(draw, at(slot), shown_item(host, &c.matching, f));
        let text = if f.mode == Mode::Item { item_name(host, &f.item) } else { f.text.clone() };
        fitted(draw, &text, [r[0] + 22.0, r[1] + 3.0], r[2] - 50.0, crate::gui::TEXT, 1.0);
        if owner == Owner::Sorter {
            // `FilterButton`: a sorter filter's colour and its name.
            draw.fill([r[0] + 22.0, r[1] + 13.0, 6.0, 6.0], 0xFF_39_39_39);
            let inner = f.color.map_or(0xFF_8B_8B_8B, |c| 0xFF_00_00_00 | crate::transporters::COLORS[usize::from(c)].1);
            draw.fill([r[0] + 23.0, r[1] + 14.0, 4.0, 4.0], inner);
            fitted(draw, &color_name(host, f.color), [r[0] + 30.0, r[1] + 13.0], 98.0, crate::gui::TEXT, 0.7);
        }
        draw.sprite(if f.enabled { "mekanism:button/radio/selected" } else { "mekanism:button/radio/base" }, [0.0, 0.0, 8.0, 8.0], at(radio), None);
        if top + i > 0 {
            draw.sprite("mekanism:button/filter_arrow/up", [0.0, 0.0, 11.0, 7.0], at(up), None);
        }
        if top + i + 1 < c.filters.len() {
            draw.sprite("mekanism:button/filter_arrow/down", [0.0, 0.0, 11.0, 7.0], at(down), None);
        }
    }
    list::text_button(draw, at(owner.new_button()), &tr("button.mekanism.new_filter", &[]), true);
}

/// `list/filter/base`: a nine slice of a 200 × 20 sprite where the button isn't 156 × 29.
pub(crate) fn row_background(draw: &mut dyn DrawContext, r: [f32; 4]) {
    let drawn = if r[2] == 156.0 { draw.sprite("mekanism:list/filter/base", [0.0, 0.0, 156.0, 29.0], r, None) } else { crate::gui::sliced(draw, "mekanism:list/filter/base", [156.0, 29.0], 1.0, r) };
    if !drawn {
        draw.fill(r, 0xFF_8B_8B_8B);
    }
}

/// The open window, over everything but tooltips and the held item (`screen_render_foreground`).
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderForegroundEvent<'_>) {
    let origin = [event.screen.rect[0], event.screen.rect[1]];
    with(|c| {
        if std::mem::take(&mut c.drawn) && event.screen.menu == Some(c.owner.id()) {
            draw_window(host, &mut *event.draw, origin, c);
        }
    });
}

fn draw_window(host: &dyn ClientHost, draw: &mut dyn DrawContext, [ox, oy]: [f32; 2], c: &Client) {
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let on_off = |b: bool| tr(if b { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[]);
    let (owner, id) = (c.owner, c.owner.id());
    match &c.popup {
        Popup::None => {}
        Popup::Select => {
            let own = owner.select();
            let w = at(own);
            crate::gui::window(draw, w);
            list::centred(draw, &tr("filter.mekanism.select.title", &[]), w[0], w[2], w[1] + 6.0);
            list::close_button(draw, at(list::add(own, list::CLOSE)));
            crate::gui::holder(draw, at(list::add(own, [11.0, 18.0, 130.0, 62.0])));
            for (i, key) in ["button.mekanism.itemstack_filter", "button.mekanism.tag_filter", "button.mekanism.modid_filter"].iter().enumerate() {
                list::text_button(draw, at(select_button(own, i)), &tr(key, &[]), true);
            }
        }
        Popup::Edit(orig, f) => {
            let own = owner.edit(f.mode);
            let w = at(own);
            let at = |r: [f32; 4]| at(list::add(own, r));
            let sorter = !owner.qio();
            crate::gui::window(draw, w);
            let name = tr(["filter.mekanism.item", "filter.mekanism.tag", "filter.mekanism.modid"][f.mode as usize], &[]);
            list::centred(draw, &tr(if orig.is_none() { "filter.mekanism.new" } else { "filter.mekanism.edit" }, &[&name]), w[0] + 9.0, w[2] - 9.0, w[1] + 6.0);
            if orig.is_none() {
                crate::gui::image_button(draw, at(list::EDIT_BACK), "mekanism:button/back", true);
            } else {
                list::close_button(draw, at(list::CLOSE));
            }
            item_slot(draw, at(list::EDIT_SLOT), shown_item(host, &c.matching, f));
            if sorter {
                color_slot(draw, at(COLOR), f.color);
            }
            let second = match f.mode {
                Mode::Item => item_name(host, &f.item),
                Mode::Tag => tr("filter.mekanism.tag.key", &[&f.text]),
                Mode::Mod => tr("filter.mekanism.modid.id", &[&f.text]),
            };
            let (status, tint) = c.status().map_or_else(|| (tr("status.mekanism.ok", &[]), 0xFF_00_AA_00), |k| (tr(k, &[&MAX_STACK.to_string()]), 0xFF_AA_00_00));
            let screen = at(list::EDIT_SCREEN);
            let label = tr("status.mekanism.format", &[""]);
            crate::mb_screen::inner_screen(draw, screen, std::slice::from_ref(&label), 0.8);
            fitted(draw, &second, [screen[0] + 3.0, screen[1] + 12.2], screen[2] - 6.0, 0xFF_3C_FE_9A, 0.8);
            let x = screen[0] + 3.0 + draw.text_width(&label) * 0.8;
            fitted(draw, &status, [x, screen[1] + 3.0], screen[0] + screen[2] - 2.0 - x, tint, 0.8);
            // Escape lets a field go (`text_input`): no cursor then.
            for (field, r) in FIELDS {
                if if field == Field::Text { f.mode == Mode::Item } else { !sorter } {
                    continue;
                }
                let focused = c.field == Some(field);
                let text = if focused { crate::text_input::shown(id).0 } else { c.values[field as usize].clone() };
                let focused = focused && crate::text_input::shown(id).1;
                if field == Field::Text {
                    // `configureDigitalInput`: the check mark is another way to enter it.
                    let r = at(r);
                    draw.sprite("mekanism:digital_text_input", [0.0, 0.0, 4.0, 7.0], [r[0] + 2.0, r[1] + 2.0, 4.0, 7.0], None);
                    crate::text_input::draw_text(draw, &text, focused, [r[0] + 8.0, r[1], r[2] - r[3] - 8.0, r[3]], [2.0, 3.0], 0.8, 0xFF_3C_FE_9A);
                    let some = if focused { crate::text_input::has_text(id) } else { !text.is_empty() };
                    crate::gui::draw_checkmark(draw, r, true, some);
                } else {
                    list::text_field(draw, at(r), &text, focused);
                }
            }
            let [delete, save] = owner.buttons(f.mode);
            list::text_button(draw, at(delete), &tr(if orig.is_none() { "button.mekanism.cancel" } else { "button.mekanism.delete" }, &[]), true);
            list::text_button(draw, at(save), &tr("button.mekanism.save", &[]), true);
            let label = |draw: &mut dyn DrawContext, text: &str, x: f32, y: f32, width: f32, color: u32| fitted(draw, text, [w[0] + x, w[1] + y], width, color, 0.8);
            if sorter {
                crate::gui::image_button(draw, at(ALLOW), "mekanism:button/default", true);
                crate::gui::image_button(draw, at(SIZE_MODE), "mekanism:button/silk_touch", true);
                label(draw, &on_off(f.allow_default), 161.0, 21.0, 37.0, crate::gui::TEXT);
                label(draw, &tr("gui.mekanism.min", &[""]), 148.0, 33.0, 25.0, crate::gui::TEXT);
                label(draw, &tr("gui.mekanism.max", &[""]), 148.0, 45.0, 25.0, crate::gui::TEXT);
                if c.single && f.size_mode {
                    label(draw, &tr("filter.mekanism.sorter.size_mode.on", &[&on_off(true)]), 161.0, 59.0, 37.0, 0xFF_FF_55_55);
                } else {
                    label(draw, &on_off(f.size_mode), 161.0, 59.0, 37.0, crate::gui::TEXT);
                }
            }
            if f.mode == Mode::Item {
                let r = owner.fuzzy();
                crate::gui::image_button(draw, at(r), "mekanism:button/fuzzy", true);
                label(draw, &on_off(f.fuzzy), 161.0, r[1] + 3.0, w[2] - 163.0, crate::gui::TEXT);
            }
        }
    }
}

/// The tooltips of the open window, or of the rows and what `d` has of the sorter's own buttons.
pub fn tooltip(host: &dyn ClientHost, at: [f32; 2], d: Option<&Data>, lines: &mut Vec<String>) {
    let inside = |r: [f32; 4]| crate::mb_screen::inside(at, r);
    let tr = |k: &str| crate::mb_screen::tr(host, k, &[]);
    with(|c| match &c.popup {
        Popup::Select => {
            if inside(list::add(c.owner.select(), list::CLOSE)) {
                lines.push(tr("gui.mekanism.close"));
            }
        }
        Popup::Edit(orig, f) => {
            let w = c.owner.edit(f.mode);
            let inside = |r: [f32; 4]| inside(list::add(w, r));
            let sorter = !c.owner.qio();
            if orig.is_some() && inside(list::CLOSE) {
                lines.push(tr("gui.mekanism.close"));
            } else if sorter && inside(COLOR) {
                lines.push(color_name(host, f.color));
            } else if sorter && inside(ALLOW) {
                lines.push(tr("filter.mekanism.allow_default"));
            } else if sorter && inside(SIZE_MODE) {
                lines.push(tr(if c.single && f.enabled { "filter.mekanism.sorter.size_mode.conflict" } else { "filter.mekanism.sorter.size_mode" }));
            } else if f.mode == Mode::Item && inside(c.owner.fuzzy()) {
                lines.push(tr("filter.mekanism.fuzzy_mode"));
            } else if inside(list::EDIT_SLOT)
                && let Some(item) = shown_item(host, &c.matching, f)
            {
                lines.push(crate::tooltips::name_of(host, &item.item().id(host)));
            }
        }
        Popup::None => {
            let sorter = |r| d.is_some() && inside(r);
            for (r, key) in [
                (SINGLE, "logistical_sorter.mekanism.single_item.description"),
                (ROUND_ROBIN, "logistical_sorter.mekanism.round_robin.description"),
                (AUTO, "logistical_sorter.mekanism.auto_eject.description"),
            ] {
                if sorter(r) {
                    lines.push(tr(key));
                }
            }
            if sorter(DEFAULT) {
                lines.push(color_name(host, color(d.map_or(0, |d| d.default) - 1)));
            }
            let top = c.scroll_top();
            for (i, f) in c.filters.iter().skip(top).take(c.owner.rows()).enumerate() {
                let [_, radio, up, down] = c.owner.row_parts(i);
                if inside(radio) {
                    let state = tr(if f.enabled { "module.mekanism.enabled_lower" } else { "module.mekanism.disabled_lower" });
                    lines.push(crate::mb_screen::tr(host, "filter.mekanism.state", &[&state]));
                } else if inside(up) && top + i > 0 {
                    lines.extend([tr("gui.mekanism.move_up"), tr("gui.mekanism.move_up.shift")]);
                } else if inside(down) && top + i + 1 < c.filters.len() {
                    lines.extend([tr("gui.mekanism.move_down"), tr("gui.mekanism.move_down.shift")]);
                }
            }
        }
    });
}

pub fn register(r: &mut dyn Registrar) {
    let to_client = r.payload_handlers().registrar("1").play_to_client_typed::<Shown>(PayloadId("mekanism:sorter_filters".into()), |shown, _| {
        with(|c| {
            if shown.pos[..] == c.pos {
                c.filters = shown.filters.iter().filter_map(|s| SorterFilter::decode(s)).collect();
                c.hash = Some(hash(&c.filters));
            }
        });
        Ok(())
    });
    let _ = TO_CLIENT.set(to_client);
    let to_server = r.payload_handlers().registrar("1").play_to_server_typed::<Edit>(PayloadId("mekanism:sorter_filter_edit".into()), |edit, cx| {
        let uuid = cx.player().map_err(|e| format!("{e:?}"))?.uuid();
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        received(host, uuid, &edit);
        Ok(())
    });
    let _ = TO_SERVER.set(to_server);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(text: &str) -> SorterFilter {
        SorterFilter { text: text.into(), ..SorterFilter::new(Mode::Tag) }
    }

    #[test]
    fn filters_round_trip_in_nbt_and_the_payloads() {
        let item = SorterFilter { item: "{id:\"minecraft:stone\",count:1}".into(), fuzzy: true, color: Some(3), size_mode: true, min: 2, max: 99, ..SorterFilter::new(Mode::Item) };
        let all: Vec<_> = (0..40).map(|i| tag(&format!("c:t{i}"))).chain([item, SorterFilter { enabled: false, allow_default: true, ..tag("c:*") }]).collect();
        let mut nbt = Compound::new();
        write(&mut nbt, &all);
        assert_eq!(read(&nbt), all, "more than twelve");
        assert!(all.iter().all(|f| SorterFilter::decode(&f.encode()).as_ref() == Some(f)));
        assert_ne!(hash(&all), hash(&all[1..]));
        assert_eq!(SorterFilter::decode("junk"), None);
    }

    #[test]
    fn twelve_legacy_rows_become_filters() {
        let mut nbt = Compound::new();
        let mut rows = vec![Filter::default(); LEGACY];
        rows[3] = Filter { mode: Mode::Tag, text: "c:ingots".into(), requires: false };
        rows[11] = Filter { mode: Mode::Mod, text: "mekanism".into(), requires: false };
        crate::filters::write(&mut nbt, &rows);
        let bytes = |i: usize, v: u8, rest: u8| {
            let mut b = vec![rest; LEGACY];
            b[i] = v;
            Tag::ByteArray(b)
        };
        nbt.insert("filter_colors".into(), bytes(3, 5, 255));
        nbt.insert("allow_default".into(), bytes(11, 1, 0));
        nbt.insert("size_min".into(), bytes(1, 4, 0));
        nbt.insert("size_max".into(), bytes(1, 16, 0));
        let mut items = vec![String::new(); LEGACY];
        items[1] = "stone".into();
        assert_eq!(
            from_legacy(&nbt, &items),
            [
                SorterFilter { item: "stone".into(), fuzzy: true, size_mode: true, min: 4, max: 16, ..SorterFilter::new(Mode::Item) },
                SorterFilter { color: Some(5), ..tag("c:ingots") },
                SorterFilter { text: "mekanism".into(), allow_default: true, ..SorterFilter::new(Mode::Mod) },
            ]
        );
        assert!(from_legacy(&Compound::new(), &[]).is_empty());
    }

    #[test]
    fn fuzzy_ignores_components_and_sizes_follow_the_modes() {
        let mut f = SorterFilter { item: "x".into(), ..SorterFilter::new(Mode::Item) };
        assert!(f.names(Some("a:b"), "a:b", &[], true));
        assert!(!f.names(Some("a:b"), "a:b", &[], false), "other components");
        f.fuzzy = true;
        assert!(f.names(Some("a:b"), "a:b", &[], false));
        assert!(!f.names(Some("a:b"), "a:c", &[], false));
        assert!(tag("c:ingots/*").names(None, "a:b", &["c:ingots/iron".into()], false));
        assert_eq!(f.range(false), (1, 99));
        (f.size_mode, f.min, f.max) = (true, 4, 16);
        assert_eq!(f.range(false), (4, 16));
        assert_eq!(f.range(true), (1, 1), "single item overrides size mode");
    }

    #[test]
    fn changes_follow_the_filter_manager() {
        let (a, b, c) = (tag("a"), tag("b"), tag("c"));
        let mut l = vec![a.clone(), b.clone()];
        assert!(!apply(&mut l, op::NEW, 0, None, Some(a.clone())), "no duplicates");
        assert!(apply(&mut l, op::NEW, 0, None, Some(c.clone())));
        assert!(apply(&mut l, op::BOTTOM, 0, None, None));
        assert_eq!(l, [b.clone(), c.clone(), a.clone()]);
        assert!(apply(&mut l, op::UP, 1, None, None));
        assert_eq!(l, [c.clone(), b.clone(), a.clone()]);
        assert!(apply(&mut l, op::TOGGLE, 0, None, None) && !l[0].enabled);
        assert!(!apply(&mut l, op::EDIT, 0, Some(&c), Some(tag("d"))), "it changed meanwhile");
        assert!(!apply(&mut l, op::EDIT, 0, Some(&b), None), "a refused filter leaves the old one");
        assert!(apply(&mut l, op::EDIT, 0, Some(&b), Some(tag("d"))));
        assert_eq!(l[1], tag("d"));
        assert!(apply(&mut l, op::EDIT, 0, Some(&a), Some(tag("d"))), "one that exists replaces both");
        assert_eq!(l.len(), 2);
        assert!(apply(&mut l, op::DELETE, 0, Some(&tag("d")), None));
        assert!(!apply(&mut l, op::TOGGLE, 5, None, None));
    }

    #[test]
    fn a_filter_is_made_and_saved_through_the_windows() {
        let mid = |r: [f32; 4]| [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0];
        let mut c = Client::default();
        let press = |c: &mut Client, r: [f32; 4]| pressed(c, mid(r), false, false, || Some(("stone".into(), "minecraft:stone".into())), |_, _| true);
        press(&mut c, list::NEW_BUTTON);
        assert_eq!(c.popup, Popup::Select);
        press(&mut c, list::select_button(0));
        let e = |r| list::add(EDIT, r);
        let [delete, save] = Owner::Sorter.buttons(Mode::Item);
        press(&mut c, e(save));
        assert_eq!(c.status(), Some("filter.mekanism.item.no_item"));
        for r in [list::EDIT_SLOT, FUZZY, ALLOW, SIZE_MODE, COLOR] {
            press(&mut c, e(r));
        }
        c.values[1] = "9".into();
        c.values[2] = "8".into();
        press(&mut c, e(save));
        assert_eq!(c.status(), Some("filter.mekanism.sorter.max_less_than_min"));
        c.values[2] = String::new();
        press(&mut c, e(save));
        assert_eq!(c.status(), Some("filter.mekanism.sorter.size_missing"));
        c.values[2] = "16".into();
        press(&mut c, e(save));
        assert_eq!(c.popup, Popup::None);
        let sent = c.queue.pop().unwrap();
        let f = SorterFilter::decode(&sent.new).unwrap();
        assert_eq!(sent.op, op::NEW);
        assert_eq!(f, SorterFilter { item: "stone".into(), fuzzy: true, allow_default: true, size_mode: true, min: 9, max: 16, color: Some(0), ..SorterFilter::new(Mode::Item) });
        // Its row: toggle, no way up from the top, and a press on it edits it.
        c.filters = vec![f.clone(), tag("a")];
        let [_, radio, _, down] = list::row_parts(0);
        press(&mut c, radio);
        press(&mut c, down);
        assert_eq!(c.queue.iter().map(|e| e.op).collect::<Vec<_>>(), [op::TOGGLE, op::DOWN]);
        press(&mut c, list::row_parts(0)[0]);
        assert_eq!(c.popup, Popup::Edit(Some(f.clone()), f));
        press(&mut c, e(delete));
        assert_eq!(c.queue.pop().unwrap().op, op::DELETE);
    }
}
