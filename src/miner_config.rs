//! The digital miner's configuration screen (`GuiDigitalMinerConfig`, its own menu type
//! `mekanism:digital_miner_config`, `DigitalMinerConfigContainer`) and its filters
//! (`MinerFilter`: `MinerItemStackFilter`, `MinerTagFilter`, `MinerModIDFilter`).
//!
//! The screen opens from the miner's Config button while no search has run, and goes back with
//! its back button. Its left inner screen shows the filter count, the radius and the Y range, each
//! with a typed field under it (Enter sends; `setRadiusFromPacket`, `setMinYFromPacket`,
//! `setMaxYFromPacket` clamp them), the inverse switch, inverse mode's replacement slot and its
//! "requires replacement" toggle. The right side lists the filters four at a time
//! (`GuiFilterHolder`: a scroll bar, each filter's item, name, on/off radio and up and down
//! arrows, shift to move to the top or bottom) above the New Filter button, which opens the
//! filter select window (`GuiMinerFilerSelect`) and then the filter's own window
//! (`GuiMinerItemStackFilter`, `GuiMinerTagFilter`, `GuiMinerModIDFilter`): its item slot (a click
//! with an item sets it, shift clears it; for a mod id filter the item's namespace), the typed tag
//! or mod id, the replacement block slot, "requires replacement", Save and Delete (Cancel for a new
//! filter), and the status line.
//!
//! Filters hold item ids, not items (ghost slots, as in Mekanism), and there may be any number.
//! The state the screen shows lives on the server per player (which window is open, the filter
//! being edited); each change is sent back whole (`mekanism:miner_config`).
//!
//! Adapted: no drag and drop from recipe viewers (`easyMinerFilters` is off by default anyway);
//! windows sit where Mekanism first places them and can't be dragged; the status line resets on
//! the next action instead of after five seconds; a tag or mod id is not checked against the
//! registry for matches (`TEXT_FILTER_NO_MATCHES`).

use crate::filters::{Filter, Mode};
use mod_api::{ClientHost, Compound, DrawContext, Host, Identifier, ItemStack, MenuReplace, PayloadCodec, PayloadId, Registrar, ServerHost, Tag, Text, ToClient};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const ID: &str = "mekanism:digital_miner_config";
/// The miner's NBT key for its filters.
pub const KEY: &str = "miner_filters";
/// The menu's one container slot (kept off the screen); the player's inventory follows.
pub const SLOTS: usize = 1;

/// A miner filter: an item, a block tag or a mod id, with its replacement block
/// (`replaceTarget`), whether mining waits for it (`requiresReplacement`) and whether it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinerFilter {
    pub mode: Mode,
    /// The item id of an item filter.
    pub item: String,
    /// The tag or mod id of a tag or mod id filter.
    pub text: String,
    /// The replacement block's item id, empty for none.
    pub replace: String,
    pub requires: bool,
    pub enabled: bool,
}

impl MinerFilter {
    pub fn new(mode: Mode) -> Self {
        MinerFilter { mode, item: String::new(), text: String::new(), replace: String::new(), requires: false, enabled: true }
    }

    /// `hasFilter`: the item or text is set.
    pub fn has_filter(&self) -> bool {
        match self.mode {
            Mode::Item => !self.item.is_empty(),
            _ => !self.text.is_empty(),
        }
    }

    /// The shared filter matching rules (`crate::filters::matches`).
    pub fn as_filter(&self) -> Filter {
        Filter { mode: self.mode, text: self.text.clone(), requires: self.requires }
    }

    fn to_tag(&self) -> Tag {
        let mut c = Compound::new();
        c.insert("type".into(), Tag::Byte(self.mode as i8));
        c.insert("item".into(), Tag::String(self.item.as_str().into()));
        c.insert("text".into(), Tag::String(self.text.as_str().into()));
        c.insert("replace".into(), Tag::String(self.replace.as_str().into()));
        c.insert("requires".into(), Tag::Byte(i8::from(self.requires)));
        c.insert("enabled".into(), Tag::Byte(i8::from(self.enabled)));
        Tag::Compound(c)
    }

    fn of_tag(tag: &Tag) -> Option<Self> {
        let Tag::Compound(c) = tag else { return None };
        let s = |k: &str| match c.get(&k.into()) {
            Some(Tag::String(v)) => v.to_string_lossy(),
            _ => String::new(),
        };
        let b = |k: &str, d: bool| match c.get(&k.into()) {
            Some(Tag::Byte(v)) => *v != 0,
            Some(Tag::Int(v)) => *v != 0,
            _ => d,
        };
        let mode = match c.get(&"type".into()) {
            Some(Tag::Byte(v)) => Mode::of(i32::from(*v)),
            Some(Tag::Int(v)) => Mode::of(*v),
            _ => Mode::Item,
        };
        Some(MinerFilter { mode, item: s("item"), text: s("text"), replace: s("replace"), requires: b("requires", false), enabled: b("enabled", true) })
    }

    /// One line for the screen's payload: fields apart by `\u{1}`.
    pub fn encode(&self) -> String {
        format!("{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}", self.mode as i32, self.item, self.text, self.replace, u8::from(self.requires), u8::from(self.enabled))
    }

    pub fn decode(s: &str) -> Option<Self> {
        let p: Vec<&str> = s.split('\u{1}').collect();
        let [mode, item, text, replace, requires, enabled] = p[..] else { return None };
        Some(MinerFilter {
            mode: Mode::of(mode.parse().ok()?),
            item: item.to_owned(),
            text: text.to_owned(),
            replace: replace.to_owned(),
            requires: requires == "1",
            enabled: enabled == "1",
        })
    }
}

/// The miner's filters (none when it has never saved any).
pub fn read(nbt: &Compound) -> Vec<MinerFilter> {
    match nbt.get(&KEY.into()) {
        Some(Tag::List(list)) => list.iter().filter_map(MinerFilter::of_tag).collect(),
        _ => Vec::new(),
    }
}

pub fn write(nbt: &mut Compound, filters: &[MinerFilter]) {
    nbt.insert(KEY.into(), Tag::List(filters.iter().map(MinerFilter::to_tag).collect()));
}

pub fn encode_all(filters: &[MinerFilter]) -> String {
    filters.iter().map(MinerFilter::encode).collect::<Vec<_>>().join("\u{2}")
}

pub fn decode_all(s: &str) -> Vec<MinerFilter> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split('\u{2}').filter_map(MinerFilter::decode).collect()
}

/// The filters of a miner saved before filters were a list (`filter_config` with seven rows,
/// their items and replacement blocks in menu slots): the rows that named something.
pub fn from_legacy(rows: &[Filter], items: &[String], replaces: &[String]) -> Vec<MinerFilter> {
    let mut out = Vec::new();
    for (i, f) in rows.iter().enumerate() {
        let mut m = MinerFilter::new(f.mode);
        m.requires = f.requires;
        m.replace = replaces.get(i).cloned().unwrap_or_default();
        match f.mode {
            Mode::Item => m.item = items.get(i).cloned().unwrap_or_default(),
            _ => m.text = f.text.clone(),
        }
        if m.has_filter() {
            out.push(m);
        }
    }
    out
}

/// `FilterManager`'s moves: `to` is -2 top, -1 up, 1 down, 2 bottom.
pub fn move_filter<T>(filters: &mut Vec<T>, index: usize, to: i32) {
    if index >= filters.len() {
        return;
    }
    let f = filters.remove(index);
    let at = match to {
        -2 => 0,
        -1 => index.saturating_sub(1),
        1 => (index + 1).min(filters.len()),
        _ => filters.len(),
    };
    filters.insert(at, f);
}

pub fn item_stack(host: &dyn Host, id: &str) -> Option<ItemStack> {
    if id.is_empty() {
        return None;
    }
    Identifier::parse(id).ok().and_then(|i| host.item_key(&i)).map(ItemStack::of)
}

// ---- Layout (`GuiFilterHolder`, 276 × 254) -------------------------------------------------

pub(crate) const W: f32 = 276.0;
pub(crate) const H: f32 = 254.0;
pub(crate) const INV: [f32; 2] = [58.0, 172.0];
const BACK: [f32; 4] = [5.0, 5.0, 11.0, 11.0];
pub(crate) const LEFT_SCREEN: [f32; 4] = [9.0, 17.0, 85.0, 140.0];
const FIELDS: [[f32; 4]; 3] = [[13.0, 45.0, 38.0, 11.0], [13.0, 71.0, 38.0, 11.0], [13.0, 98.0, 38.0, 11.0]];
/// The inverse switch (`GuiDigitalSwitch`, `LEFT_ICON`: icon left, switch 15 in).
const INVERSE: [f32; 4] = [10.0, 115.0, 30.0, 16.0];
const INVERSE_SLOT: [f32; 4] = [13.0, 135.0, 18.0, 18.0];
const INVERSE_REQUIRES: [f32; 4] = [35.0, 137.0, 14.0, 14.0];
pub(crate) const HOLDER: [f32; 4] = [95.0, 17.0, 158.0, 118.0];
pub(crate) const NEW_BORDER: [f32; 4] = [95.0, 135.0, 158.0, 22.0];
pub(crate) const NEW_BUTTON: [f32; 4] = [96.0, 136.0, 156.0, 20.0];
pub(crate) const SCROLL: [f32; 4] = [253.0, 17.0, 6.0, 140.0];
/// Filters shown at once (`GuiFilterHolder.FILTER_COUNT`) and a button's height.
pub(crate) const ROWS: usize = 4;
const ROW_H: f32 = 29.0;
/// The filter select window (152 × 90, 20 down, centred) and the filter window (173 × 90, 30
/// down, centred).
pub(crate) const SELECT: [f32; 4] = [62.0, 20.0, 152.0, 90.0];
const EDIT: [f32; 4] = [51.0, 30.0, 173.0, 90.0];

pub(crate) fn add(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0] + b[0], a[1] + b[1], b[2], b[3]]
}

pub(crate) fn row(i: usize) -> [f32; 4] {
    [96.0, 18.0 + ROW_H * i as f32, 156.0, ROW_H]
}

/// A filter button's parts: its slot, on/off radio, up and down arrows (`MovableFilterButton`).
pub(crate) fn row_parts(i: usize) -> [[f32; 4]; 4] {
    let r = row(i);
    [[r[0] + 2.0, r[1] + 2.0, 18.0, 18.0], [r[0] + r[2] - 8.0 - 17.0, r[1] + 10.0, 8.0, 8.0], [r[0] + r[2] - 14.0, r[1] + 6.0, 11.0, 7.0], [r[0] + r[2] - 14.0, r[1] + 15.0, 11.0, 7.0]]
}

pub(crate) fn select_button(i: usize) -> [f32; 4] {
    add(SELECT, [12.0, 19.0 + 20.0 * i as f32, 128.0, 20.0])
}

pub(crate) const CLOSE: [f32; 4] = [6.0, 6.0, 8.0, 8.0];
pub(crate) const EDIT_BACK: [f32; 4] = [6.0, 6.0, 11.0, 11.0];
pub(crate) const EDIT_SLOT: [f32; 4] = [7.0, 18.0, 18.0, 18.0];
pub(crate) const EDIT_SCREEN: [f32; 4] = [29.0, 18.0, 116.0, 42.0];
const EDIT_DELETE: [f32; 4] = [25.0, 62.0, 60.0, 20.0];
const EDIT_SAVE: [f32; 4] = [87.0, 62.0, 60.0, 20.0];
const EDIT_REPLACE: [f32; 4] = [148.0, 18.0, 18.0, 18.0];
const EDIT_REQUIRES: [f32; 4] = [148.0, 45.0, 14.0, 14.0];
pub(crate) const EDIT_TEXT: [f32; 4] = [31.0, 46.0, 112.0, 12.0];

/// Menu buttons.
mod button {
    pub const NOTHING: i32 = 9_999;
    pub const BACK: i32 = 1;
    pub const NEW_FILTER: i32 = 2;
    pub const INVERSE: i32 = 3;
    pub const INVERSE_REQUIRES: i32 = 4;
    pub const INVERSE_SET: i32 = 5;
    pub const INVERSE_CLEAR: i32 = 6;
    /// `10 + mode`: a new filter of that kind.
    pub const SELECT: i32 = 10;
    pub const CLOSE: i32 = 13;
    pub const BACK_TO_SELECT: i32 = 14;
    pub const SAVE: i32 = 15;
    pub const DELETE: i32 = 16;
    pub const SLOT_SET: i32 = 17;
    pub const SLOT_CLEAR: i32 = 18;
    pub const REPLACE_SET: i32 = 19;
    pub const REPLACE_CLEAR: i32 = 20;
    pub const REQUIRES: i32 = 21;
    /// `+ index`: edit, toggle, move up, to the top, down, to the bottom.
    pub const EDIT: i32 = 1_000;
    pub const TOGGLE: i32 = 2_000;
    pub const UP: i32 = 3_000;
    pub const TOP: i32 = 4_000;
    pub const DOWN: i32 = 5_000;
    pub const BOTTOM: i32 = 6_000;
}

/// Which window is over the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Popup {
    #[default]
    None,
    Select,
    Edit,
}

/// A player's open config screen, on the server.
#[derive(Clone, Debug, Default)]
struct Session {
    pos: [i32; 3],
    popup: Popup,
    /// The filter being edited and its index (None: a new one).
    edit: Option<(Option<usize>, MinerFilter)>,
    /// A lang key the filter window's status shows (empty: all OK).
    status: String,
}

static SESSIONS: Mutex<Option<HashMap<u128, Session>>> = Mutex::new(None);

fn with_session<T>(uuid: u128, f: impl FnOnce(&mut Session) -> T) -> Option<T> {
    let mut s = SESSIONS.lock().ok()?;
    s.as_mut()?.get_mut(&uuid).map(f)
}

/// What the screen shows (`mekanism:miner_config`).
#[derive(PayloadCodec)]
pub struct Info {
    radius: i32,
    min_y: i32,
    max_y: i32,
    inverse: bool,
    inverse_requires: bool,
    inverse_replace: String,
    filters: String,
    popup: i32,
    edit: String,
    edit_new: bool,
    status: String,
}

static INFO_TOKEN: OnceLock<ToClient<Info>> = OnceLock::new();
static SHOWN: Mutex<Option<Info>> = Mutex::new(None);
static MENU_KEY: OnceLock<mod_api::MenuKey> = OnceLock::new();

fn miner_data(host: &mut dyn ServerHost, uuid: u128, pos: [i32; 3]) -> Option<(mod_api::BlockEntityRef, Compound)> {
    let level = host.player(uuid)?.level(&*host)?;
    if level.block(&*host, pos) != host.block_key(crate::miner::ID) {
        return None;
    }
    let be = host.block_entity(level, pos)?;
    let data = be.data(&*host)?;
    Some((be, data))
}

/// Sends the screen's state to `uuid`.
fn refresh(host: &mut dyn ServerHost, uuid: u128) {
    let Some(session) = with_session(uuid, |s| s.clone()) else { return };
    let Some((_, data)) = miner_data(host, uuid, session.pos) else { return };
    let s = crate::miner::State::read(&data);
    let (edit_new, edit) = match &session.edit {
        Some((i, f)) => (i.is_none(), f.encode()),
        None => (false, String::new()),
    };
    let info = Info {
        radius: s.radius,
        min_y: s.min_y,
        max_y: s.max_y,
        inverse: s.inverse,
        inverse_requires: s.inverse_requires,
        inverse_replace: s.inverse_replace.clone(),
        filters: encode_all(&read(&data)),
        popup: session.popup as i32,
        edit,
        edit_new,
        status: session.status,
    };
    if let (Some(token), Some(player)) = (INFO_TOKEN.get(), host.player(uuid)) {
        let _ = token.send(host, player, &info);
    }
}

/// Every player with the config of the miner at `pos` open sees the change.
fn refresh_all(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let viewers: Vec<u128> = SESSIONS.lock().ok().and_then(|s| s.as_ref().map(|m| m.iter().filter(|(_, s)| s.pos == pos).map(|(u, _)| *u).collect())).unwrap_or_default();
    for uuid in viewers {
        refresh(host, uuid);
    }
}

/// Opens the config screen of the miner at `pos` for `uuid` (`ClickedTileButton.DIGITAL_MINER_CONFIG`).
pub fn open(host: &mut dyn ServerHost, uuid: u128, pos: [i32; 3]) {
    let Some(player) = host.player(uuid) else { return };
    let key = match MENU_KEY.get() {
        Some(k) => *k,
        None => {
            let Some(k) = host.menu_keys().into_iter().find(|k| k.id(&*host) == ID) else { return };
            *MENU_KEY.get_or_init(|| k)
        }
    };
    let title = Text::translate("miner.mekanism.config", vec![]);
    if !matches!(player.open_mod_menu(host, key, title, Vec::new(), Some(pos), MenuReplace::InPlace), Ok(Some(_))) {
        return;
    }
    if let Ok(mut s) = SESSIONS.lock() {
        s.get_or_insert_with(HashMap::new).insert(uuid, Session { pos, ..Default::default() });
    }
    refresh(host, uuid);
}

/// Changes the miner's saved data: `f` gets its state and filters and says whether anything
/// changed; a change restarts a search (`configurationDataSet`).
fn change(host: &mut dyn ServerHost, uuid: u128, pos: [i32; 3], f: impl FnOnce(&mut crate::miner::State, &mut Vec<MinerFilter>) -> bool) -> bool {
    let Some((be, data)) = miner_data(host, uuid, pos) else { return false };
    let mut s = crate::miner::State::read(&data);
    let mut filters = read(&data);
    if !f(&mut s, &mut filters) {
        return false;
    }
    s.reconfigured();
    let mut patch = Compound::new();
    s.write(&mut patch);
    write(&mut patch, &filters);
    let _ = be.merge_data(host, patch);
    true
}

fn world_range(host: &mut dyn ServerHost, uuid: u128) -> (i32, i32) {
    host.player(uuid).and_then(|p| p.level(&*host)).and_then(|l| l.height(&*host)).map_or((-64, 319), |(min, h)| (min, min + h - 1))
}

/// A typed value or filter text (`mekanism:text_entry`): `radius:`, `min:`, `max:`, `text:`.
pub fn text(host: &mut dyn ServerHost, uuid: u128, pos: [i32; 3], text: &str) {
    if with_session(uuid, |s| s.pos == pos) != Some(true) {
        return;
    }
    let Some((kind, value)) = text.split_once(':') else { return };
    let (bottom, top) = world_range(host, uuid);
    match kind {
        "radius" | "min" | "max" => {
            let Ok(v) = value.trim().parse::<i32>() else { return };
            change(host, uuid, pos, |s, _| {
                match kind {
                    "radius" => s.radius = v.clamp(0, crate::miner::max_radius()),
                    "min" => s.min_y = v.clamp(bottom, s.max_y),
                    _ => s.max_y = v.clamp(s.min_y, top),
                }
                true
            });
        }
        "text" => {
            let value = value.to_lowercase();
            if value.chars().count() > 2 * crate::filters::TEXT_SLOTS || !value.chars().all(crate::filters::valid_char) {
                return;
            }
            with_session(uuid, |s| {
                let Some((_, f)) = s.edit.as_mut() else { return };
                s.status = if value.is_empty() {
                    no_filter_key(f.mode).to_owned()
                } else if value == f.text {
                    if f.mode == Mode::Tag { "filter.mekanism.tag.same_key".into() } else { "filter.mekanism.modid.same_id".into() }
                } else {
                    f.text = value;
                    String::new()
                };
            });
        }
        _ => return,
    }
    refresh_all(host, pos);
}

/// `getNoFilterSaveError`.
fn no_filter_key(mode: Mode) -> &'static str {
    match mode {
        Mode::Item => "filter.mekanism.item.no_item",
        Mode::Tag => "filter.mekanism.tag.no_key",
        Mode::Mod => "filter.mekanism.modid.no_id",
    }
}

/// A button of the config screen, on the server.
fn press(host: &mut dyn ServerHost, uuid: u128, pos: [i32; 3], id: i32, carried: Option<ItemStack>) {
    let is_block = |host: &dyn Host, st: &ItemStack| host.item_block(st.item()).is_some();
    let carried_id = carried.as_ref().map(|c| c.item().id(&*host));
    match id {
        button::BACK => {
            if let Some((be, _)) = miner_data(host, uuid, pos)
                && let Some(player) = host.player(uuid)
            {
                let _ = player.open_menu(host, be);
            }
            return;
        }
        button::NEW_FILTER => {
            with_session(uuid, |s| {
                s.popup = Popup::Select;
                s.edit = None;
            });
        }
        button::INVERSE => {
            change(host, uuid, pos, |s, _| {
                s.inverse = !s.inverse;
                true
            });
        }
        button::INVERSE_REQUIRES => {
            change(host, uuid, pos, |s, _| {
                s.inverse_requires = !s.inverse_requires;
                true
            });
        }
        button::INVERSE_SET | button::INVERSE_CLEAR => {
            let target = if id == button::INVERSE_CLEAR {
                String::new()
            } else {
                match &carried {
                    Some(c) if is_block(&*host, c) => carried_id.clone().unwrap_or_default(),
                    _ => return,
                }
            };
            change(host, uuid, pos, |s, _| {
                let changed = s.inverse_replace != target;
                s.inverse_replace = target;
                changed
            });
        }
        i if (button::SELECT..button::SELECT + 3).contains(&i) => {
            with_session(uuid, |s| {
                s.popup = Popup::Edit;
                s.edit = Some((None, MinerFilter::new(Mode::of(i - button::SELECT))));
                s.status.clear();
            });
        }
        button::CLOSE => {
            with_session(uuid, |s| {
                s.popup = Popup::None;
                s.edit = None;
                s.status.clear();
            });
        }
        button::BACK_TO_SELECT => {
            with_session(uuid, |s| {
                s.popup = Popup::Select;
                s.edit = None;
                s.status.clear();
            });
        }
        button::SAVE | button::DELETE => {
            let Some(Some((index, filter))) = with_session(uuid, |s| s.edit.clone()) else { return };
            if id == button::SAVE && !filter.has_filter() {
                with_session(uuid, |s| s.status = no_filter_key(filter.mode).to_owned());
            } else {
                change(host, uuid, pos, |_, filters| {
                    match (id, index) {
                        (button::SAVE, None) => filters.push(filter.clone()),
                        (button::SAVE, Some(i)) if i < filters.len() => filters[i] = filter.clone(),
                        (button::DELETE, Some(i)) if i < filters.len() => {
                            filters.remove(i);
                        }
                        _ => return false,
                    }
                    true
                });
                with_session(uuid, |s| {
                    s.popup = Popup::None;
                    s.edit = None;
                    s.status.clear();
                });
            }
        }
        button::SLOT_SET | button::SLOT_CLEAR | button::REPLACE_SET | button::REPLACE_CLEAR | button::REQUIRES => {
            let block = carried.as_ref().is_some_and(|c| is_block(&*host, c));
            let namespace = carried_id.as_deref().and_then(|i| i.split_once(':')).map(|(ns, _)| ns.to_owned());
            with_session(uuid, |s| {
                let Some((_, f)) = s.edit.as_mut() else { return };
                match id {
                    button::SLOT_SET => match f.mode {
                        // `GuiItemStackFilter`: any item; `GuiModIDFilter`: its namespace.
                        Mode::Item => {
                            if let Some(c) = &carried_id {
                                f.item = c.clone();
                                s.status.clear();
                            }
                        }
                        Mode::Mod => {
                            if let Some(ns) = namespace {
                                if ns == f.text {
                                    s.status = "filter.mekanism.modid.same_id".into();
                                } else {
                                    f.text = ns;
                                    s.status.clear();
                                }
                            }
                        }
                        Mode::Tag => {}
                    },
                    button::SLOT_CLEAR => {
                        if f.mode == Mode::Item {
                            f.item.clear();
                        }
                    }
                    // `NOT_EMPTY_BLOCK`: the replacement must be a block.
                    button::REPLACE_SET if block => f.replace = carried_id.clone().unwrap_or_default(),
                    button::REPLACE_CLEAR => f.replace.clear(),
                    button::REQUIRES => f.requires = !f.requires,
                    _ => {}
                }
            });
        }
        i if (button::EDIT..button::BOTTOM + 1_000).contains(&i) => {
            let (kind, index) = (i / 1_000 * 1_000, (i % 1_000) as usize);
            if kind == button::EDIT {
                let Some((_, data)) = miner_data(host, uuid, pos) else { return };
                let Some(f) = read(&data).get(index).cloned() else { return };
                with_session(uuid, |s| {
                    s.popup = Popup::Edit;
                    s.edit = Some((Some(index), f));
                    s.status.clear();
                });
            } else {
                change(host, uuid, pos, |_, filters| {
                    if index >= filters.len() {
                        return false;
                    }
                    match kind {
                        button::TOGGLE => filters[index].enabled = !filters[index].enabled,
                        button::UP => move_filter(filters, index, -1),
                        button::TOP => move_filter(filters, index, -2),
                        button::DOWN => move_filter(filters, index, 1),
                        _ => move_filter(filters, index, 2),
                    }
                    true
                });
            }
        }
        _ => return,
    }
    refresh_all(host, pos);
}

/// `menu_clicked`: the inventory works as usual (pick up and put down), so an item can be
/// carried to the filter slots.
pub fn clicked(host: &mut dyn ServerHost, event: &mut mod_api::MenuClickedEvent) {
    if with_session(event.uuid, |_| ()).is_none() || event.mode != 0 {
        return;
    }
    let Some(player) = host.player(event.uuid) else { return };
    let Some(inv) = (match event.slot - SLOTS as i32 {
        s @ 0..27 => Some(s as u32 + 9),
        s @ 27..36 => Some(s as u32 - 27),
        _ => None,
    }) else {
        return;
    };
    let Some((place, held)) = crate::portable_qio::cursor(host, event.uuid) else { return };
    let stack = player.inventory_slots(&*host).and_then(|all| all.into_iter().find(|(i, _)| *i == inv)).map(|(_, s)| s);
    let (now, carried) = crate::portable_qio::pickup(stack, held, event.button == 1, |s| host.max_stack_size(s.item()).unwrap_or(64));
    if crate::portable_qio::set_cursor(host, &place, carried) {
        let _ = player.set_inventory_slot(host, inv, now);
    }
}

/// `menu_closed`.
pub fn closed(event: &mod_api::MenuClosedEvent) {
    if let Ok(mut s) = SESSIONS.lock()
        && let Some(m) = s.as_mut()
    {
        m.remove(&event.uuid);
    }
}

// ---- Client ------------------------------------------------------------------------------

/// Which text field has focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Radius,
    Min,
    Max,
    Text,
}

impl Field {
    fn prefix(self) -> &'static str {
        match self {
            Field::Radius => "radius:",
            Field::Min => "min:",
            Field::Max => "max:",
            Field::Text => "text:",
        }
    }
}

fn digit(c: char) -> bool {
    c.is_ascii_digit()
}

fn digit_or_negative(c: char) -> bool {
    c.is_ascii_digit() || c == '-'
}

thread_local! {
    static FOCUS: std::cell::Cell<Option<Field>> = const { std::cell::Cell::new(None) };
    static TOP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn focus(field: Option<Field>) {
    FOCUS.with(|f| f.set(field));
    match field {
        Some(f) => {
            let (max, ok): (usize, fn(char) -> bool) = match f {
                Field::Radius => (2, digit),
                Field::Min | Field::Max => (4, digit_or_negative),
                Field::Text => (2 * crate::filters::TEXT_SLOTS, crate::filters::valid_char),
            };
            crate::text_input::set_prefix(ID, f.prefix());
            crate::text_input::set_rules(ID, max, ok);
            crate::text_input::set_focus(ID, true);
        }
        None => crate::text_input::set_focus(ID, false),
    }
}

fn shown() -> Option<(Info, Vec<MinerFilter>)> {
    let g = SHOWN.lock().ok()?;
    let i = g.as_ref()?;
    let info = Info {
        radius: i.radius,
        min_y: i.min_y,
        max_y: i.max_y,
        inverse: i.inverse,
        inverse_requires: i.inverse_requires,
        inverse_replace: i.inverse_replace.clone(),
        filters: String::new(),
        popup: i.popup,
        edit: i.edit.clone(),
        edit_new: i.edit_new,
        status: i.status.clone(),
    };
    Some((info, decode_all(&i.filters)))
}

/// The top filter shown for `count` filters.
fn scroll_top(count: usize) -> usize {
    TOP.with(|s| s.get()).min(count.saturating_sub(ROWS))
}

/// A press on the screen (`at` from its top left): the button it sends.
fn click(at: [f32; 2], info: &Info, filters: &[MinerFilter], shift: bool) -> i32 {
    let inside = |r: [f32; 4]| crate::mb_screen::inside(at, r);
    let was = FOCUS.with(|f| f.get());
    focus(None);
    match info.popup {
        1 => {
            if inside(add(SELECT, CLOSE)) {
                return button::CLOSE;
            }
            return (0..3).find(|&i| inside(select_button(i))).map_or(button::NOTHING, |i| button::SELECT + i as i32);
        }
        2 => {
            let Some(f) = MinerFilter::decode(&info.edit) else { return button::NOTHING };
            if inside(add(EDIT, if info.edit_new { EDIT_BACK } else { CLOSE })) {
                return if info.edit_new { button::BACK_TO_SELECT } else { button::CLOSE };
            }
            if inside(add(EDIT, EDIT_SLOT)) {
                return if shift { button::SLOT_CLEAR } else { button::SLOT_SET };
            }
            if inside(add(EDIT, EDIT_REPLACE)) {
                return if shift { button::REPLACE_CLEAR } else { button::REPLACE_SET };
            }
            if inside(add(EDIT, EDIT_REQUIRES)) {
                return button::REQUIRES;
            }
            if inside(add(EDIT, EDIT_SAVE)) {
                return button::SAVE;
            }
            if inside(add(EDIT, EDIT_DELETE)) {
                return if info.edit_new { button::CLOSE } else { button::DELETE };
            }
            if f.mode != Mode::Item && inside(add(EDIT, EDIT_TEXT)) {
                focus(Some(Field::Text));
            } else if was == Some(Field::Text) && !inside(EDIT) {
                // A click off the window keeps the text field.
                focus(was);
            }
            return button::NOTHING;
        }
        _ => {}
    }
    if inside(BACK) {
        return button::BACK;
    }
    for (i, r) in FIELDS.iter().enumerate() {
        if inside(*r) {
            focus(Some([Field::Radius, Field::Min, Field::Max][i]));
            return button::NOTHING;
        }
    }
    if inside(INVERSE) {
        return button::INVERSE;
    }
    if inside(INVERSE_SLOT) {
        return if shift { button::INVERSE_CLEAR } else { button::INVERSE_SET };
    }
    if inside(INVERSE_REQUIRES) {
        return button::INVERSE_REQUIRES;
    }
    if inside(NEW_BUTTON) {
        return button::NEW_FILTER;
    }
    if inside(SCROLL) {
        let steps = filters.len().saturating_sub(ROWS);
        let t = ((at[1] - SCROLL[1]) / SCROLL[3]).clamp(0.0, 1.0);
        TOP.with(|s| s.set((t * steps as f32).round() as usize));
        return button::NOTHING;
    }
    let top = scroll_top(filters.len());
    for i in 0..ROWS {
        let index = top + i;
        if index >= filters.len() || !inside(row(i)) {
            continue;
        }
        let [_, radio, up, down] = row_parts(i);
        let n = index as i32;
        if inside(radio) {
            return button::TOGGLE + n;
        }
        if index > 0 && inside(up) {
            return (if shift { button::TOP } else { button::UP }) + n;
        }
        if index + 1 < filters.len() && inside(down) {
            return (if shift { button::BOTTOM } else { button::DOWN }) + n;
        }
        return button::EDIT + n;
    }
    button::NOTHING
}

/// The wheel over the filter list scrolls it.
pub fn scrolled(event: &mut mod_api::ScreenMouseScrolledPreEvent<'_>) -> mod_api::Flow {
    if event.screen.menu != Some(ID) {
        return mod_api::Flow::Continue;
    }
    let [ox, oy, ..] = event.screen.rect;
    let at = [event.screen.mouse[0] - ox, event.screen.mouse[1] - oy];
    let count = SHOWN.lock().ok().and_then(|g| g.as_ref().map(|i| decode_all(&i.filters).len())).unwrap_or(0);
    if !crate::mb_screen::inside(at, [HOLDER[0], HOLDER[1], HOLDER[2] + SCROLL[2], SCROLL[3]]) {
        return mod_api::Flow::Continue;
    }
    let top = scroll_top(count);
    let next = if event.scroll[1] > 0.0 { top.saturating_sub(1) } else { (top + 1).min(count.saturating_sub(ROWS)) };
    TOP.with(|s| s.set(next));
    mod_api::Flow::Cancel
}

fn tr(host: &dyn ClientHost, key: &str, args: &[&str]) -> String {
    crate::mb_screen::tr(host, key, args)
}

fn yes_no(host: &dyn ClientHost, b: bool) -> String {
    tr(host, if b { "boolean.mekanism.yes" } else { "boolean.mekanism.no" }, &[])
}

/// `TranslationButton`: Mekanism's button frame with its label centred.
pub(crate) fn text_button(draw: &mut dyn DrawContext, r: [f32; 4], label: &str, active: bool) {
    crate::gui::button_frame(draw, r, active);
    let w = draw.text_width(label);
    draw.text(label, [r[0] + (r[2] - w) / 2.0, r[1] + (r[3] - 8.0) / 2.0], if active { 0xFF_FF_FF_FF } else { 0xFF_A0_A0_A0 }, true);
}

/// `GuiTextField` with the digital border: `text` (with a cursor while focused).
pub(crate) fn text_field(draw: &mut dyn DrawContext, r: [f32; 4], text: &str, focused: bool) {
    draw.fill(r, if focused { 0xFF_3C_FE_9A } else { 0xFF_1F_6B_45 });
    draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], 0xFF_0B_1B_12);
    crate::text_input::draw_text(draw, text, focused, r, [3.0, (r[3] - 6.0) / 2.0], 0.75, 0xFF_3C_FE_9A);
}

/// `GuiSlot` with a ghost item.
pub(crate) fn ghost_slot(host: &dyn ClientHost, draw: &mut dyn DrawContext, r: [f32; 4], id: &str) {
    crate::gui::slot_frame(draw, [r[0] + 1.0, r[1] + 1.0], crate::gui::SlotKind::Normal);
    if let Some(stack) = item_stack(host, id) {
        draw.gui_draw_item_with(&stack, [r[0] + 1.0, r[1] + 1.0], None);
    }
}

/// `GuiDigitalSwitch` (`LEFT_ICON`): the icon, then on over off.
fn switch(host: &dyn ClientHost, draw: &mut dyn DrawContext, r: [f32; 4], icon: &str, on: bool) {
    draw.sprite(icon, [0.0, 0.0, 5.0, 5.0], [r[0] + 5.0, r[1] + 6.0, 5.0, 5.0], None);
    let x = r[0] + 15.0;
    for (i, (label, lit)) in [(tr(host, "boolean.mekanism.on_caps", &[]), on), (tr(host, "boolean.mekanism.off_caps", &[]), !on)].into_iter().enumerate() {
        let y = r[1] + 9.0 * i as f32;
        let sprite = if lit { "mekanism:switch/selected" } else { "mekanism:switch/unselected" };
        if !draw.sprite(sprite, [0.0, 0.0, 15.0, 8.0], [x, y, 15.0, 8.0], None) {
            draw.fill([x, y, 15.0, 8.0], if lit { 0xFF_3C_FE_9A } else { 0xFF_1F_3B_2A });
        }
        let w = draw.text_width(&label) * 0.6;
        draw.text_scaled(&label, [x + (15.0 - w) / 2.0, y + 2.0], 0xFF_10_10_10, false, 0.6);
    }
}

/// `TooltipToggleButton` with the exclamation icon.
fn toggle(draw: &mut dyn DrawContext, r: [f32; 4], on: bool) {
    crate::gui::button_frame(draw, r, true);
    if !on {
        draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], 0x60_00_00_00);
    }
    draw.sprite("mekanism:button/exclamation", [0.0, 0.0, 16.0, 16.0], [r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], None);
}

pub(crate) fn close_button(draw: &mut dyn DrawContext, r: [f32; 4]) {
    if !draw.sprite("mekanism:button/close", [0.0, 0.0, 12.0, 12.0], r, None) {
        draw.text("x", [r[0] + 1.0, r[1]], crate::gui::TEXT, false);
    }
}

pub(crate) fn centred(draw: &mut dyn DrawContext, text: &str, x: f32, w: f32, y: f32) {
    let tw = draw.text_width(text);
    draw.text(text, [x + (w - tw) / 2.0, y], crate::gui::TEXT, false);
}

/// The descriptor a filter button shows: the item's name, the tag or the mod id.
fn descriptor(host: &dyn ClientHost, f: &MinerFilter) -> String {
    match f.mode {
        Mode::Item => crate::tooltips::name_of(host, &f.item),
        _ => f.text.clone(),
    }
}

/// The item a filter button shows: the item, or the replacement for a tag or mod id.
fn icon(f: &MinerFilter) -> &str {
    if f.mode == Mode::Item { &f.item } else { &f.replace }
}

fn draw_screen(host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], pos: [i32; 3]) {
    let [ox, oy] = origin;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    crate::gui::background(draw, origin, [W, H], &[], |_| crate::gui::SlotKind::Normal, INV);
    crate::text_input::attach(ID, pos, 4, digit_or_negative);
    let Some((info, filters)) = shown() else { return };
    // Escape lets the field go (`text_input`), so it shows no cursor then.
    let focused = FOCUS.with(|f| f.get()).filter(|_| crate::text_input::shown(ID).1);
    // Title right of the back button, the inventory label 50 in.
    crate::gui::image_button(draw, at(BACK), "mekanism:button/back", true);
    crate::gui::title(draw, origin, &tr(host, "miner.mekanism.config", &[]), [14.0, W], 6.0);
    crate::gui::inventory_label(draw, origin, &tr(host, "container.inventory", &[]), [INV[0], H - 94.0]);
    // The left screen.
    crate::mb_screen::inner_screen(draw, at(LEFT_SCREEN), &[], 0.8);
    let green = 0xFF_3C_FE_9A;
    let line = |draw: &mut dyn DrawContext, text: &str, y: f32| draw.text_scaled(text, [ox + LEFT_SCREEN[0] + 2.0, oy + LEFT_SCREEN[1] + y], green, false, 0.8);
    line(draw, &tr(host, "filter.mekanism.filter.count", &[&filters.len().to_string()]), 5.0);
    line(draw, &tr(host, "miner.mekanism.radius", &[&info.radius.to_string()]), 18.0);
    line(draw, &tr(host, "gui.mekanism.digital_miner.min", &[&info.min_y.to_string()]), 44.0);
    line(draw, &tr(host, "gui.mekanism.digital_miner.max", &[&info.max_y.to_string()]), 71.0);
    for (i, r) in FIELDS.iter().enumerate() {
        let field = [Field::Radius, Field::Min, Field::Max][i];
        let text = if focused == Some(field) { crate::text_input::shown(ID).0 } else { String::new() };
        text_field(draw, at(*r), &text, focused == Some(field));
    }
    switch(host, draw, at(INVERSE), "mekanism:switch/inverse", info.inverse);
    ghost_slot(host, draw, at(INVERSE_SLOT), &info.inverse_replace);
    toggle(draw, at(INVERSE_REQUIRES), info.inverse_requires);
    // The filter list.
    crate::gui::holder(draw, at(HOLDER));
    crate::gui::holder(draw, at(NEW_BORDER));
    let top = scroll_top(filters.len());
    let steps = filters.len().saturating_sub(ROWS);
    crate::gui::scroll_bar(draw, [ox + SCROLL[0] + 1.0, oy + SCROLL[1] + 1.0, 4.0, SCROLL[3] - 2.0], if steps == 0 { 0.0 } else { top as f32 / steps as f32 });
    for i in 0..ROWS {
        let Some(f) = filters.get(top + i) else { break };
        let r = at(row(i));
        if !draw.sprite("mekanism:list/filter/base", [0.0, 0.0, 156.0, 29.0], r, None) {
            draw.fill(r, 0xFF_8B_8B_8B);
        }
        // `MovableFilterButton`: indigo item, green tag, red mod id filters at 30%.
        let tint = match f.mode {
            Mode::Item => 0x4D_55_00_FF,
            Mode::Tag => 0x4D_55_FF_55,
            Mode::Mod => 0x4D_FF_55_55,
        };
        draw.fill(r, tint);
        let [slot, radio, up, down] = row_parts(i);
        ghost_slot(host, draw, at(slot), icon(f));
        let text = descriptor(host, f);
        draw.text_scaled(&text, [r[0] + 19.0 + 3.0, r[1] + 3.0], crate::gui::TEXT, false, 0.8);
        let kind = tr(host, ["filter.mekanism.item", "filter.mekanism.tag", "filter.mekanism.modid"][f.mode as usize], &[]);
        draw.text_scaled(&kind, [r[0] + 22.0, r[1] + 14.0], crate::gui::TEXT, false, 0.6);
        let radio_sprite = if f.enabled { "mekanism:button/radio/selected" } else { "mekanism:button/radio/base" };
        draw.sprite(radio_sprite, [0.0, 0.0, 8.0, 8.0], at(radio), None);
        if top + i > 0 {
            draw.sprite("mekanism:button/filter_arrow/up", [0.0, 0.0, 11.0, 7.0], at(up), None);
        }
        if top + i + 1 < filters.len() {
            draw.sprite("mekanism:button/filter_arrow/down", [0.0, 0.0, 11.0, 7.0], at(down), None);
        }
    }
    text_button(draw, at(NEW_BUTTON), &tr(host, "button.mekanism.new_filter", &[]), info.popup == 0);
    // The windows.
    match info.popup {
        1 => {
            let w = at(SELECT);
            crate::gui::window(draw, w);
            centred(draw, &tr(host, "filter.mekanism.select.title", &[]), w[0], w[2], w[1] + 6.0);
            close_button(draw, at(add(SELECT, CLOSE)));
            crate::gui::holder(draw, at(add(SELECT, [11.0, 18.0, 130.0, 62.0])));
            for (i, key) in ["button.mekanism.itemstack_filter", "button.mekanism.tag_filter", "button.mekanism.modid_filter"].iter().enumerate() {
                text_button(draw, at(select_button(i)), &tr(host, key, &[]), true);
            }
        }
        2 => {
            let Some(f) = MinerFilter::decode(&info.edit) else { return };
            let w = at(EDIT);
            crate::gui::window(draw, w);
            let name = tr(host, ["filter.mekanism.item", "filter.mekanism.tag", "filter.mekanism.modid"][f.mode as usize], &[]);
            let title = tr(host, if info.edit_new { "filter.mekanism.new" } else { "filter.mekanism.edit" }, &[&name]);
            centred(draw, &title, w[0] + 9.0, w[2] - 9.0, w[1] + 6.0);
            if info.edit_new {
                crate::gui::image_button(draw, at(add(EDIT, EDIT_BACK)), "mekanism:button/back", true);
            } else {
                close_button(draw, at(add(EDIT, CLOSE)));
            }
            ghost_slot(host, draw, at(add(EDIT, EDIT_SLOT)), if f.mode == Mode::Item { &f.item } else { "" });
            let (status, colour) = if info.status.is_empty() { (tr(host, "status.mekanism.ok", &[]), 0xFF_00_AA_00) } else { (tr(host, &info.status, &[]), 0xFF_AA_00_00) };
            let second = match f.mode {
                Mode::Item if f.item.is_empty() => String::new(),
                Mode::Item => crate::tooltips::name_of(host, &f.item),
                Mode::Tag => tr(host, "filter.mekanism.tag.key", &[&f.text]),
                Mode::Mod => tr(host, "filter.mekanism.modid.id", &[&f.text]),
            };
            // "Status: " in the screen's green, the status itself green or red.
            let screen = at(add(EDIT, EDIT_SCREEN));
            let label = tr(host, "status.mekanism.format", &[""]);
            crate::mb_screen::inner_screen(draw, screen, &[label.clone(), second], 0.8);
            let x = screen[0] + 3.0 + draw.text_width(&label) * 0.8;
            draw.text_scaled(&status, [x, screen[1] + 3.0], colour, false, 0.8);
            if f.mode != Mode::Item {
                let text = if focused == Some(Field::Text) { crate::text_input::shown(ID).0 } else { String::new() };
                text_field(draw, at(add(EDIT, EDIT_TEXT)), &text, focused == Some(Field::Text));
            }
            text_button(draw, at(add(EDIT, EDIT_DELETE)), &tr(host, if info.edit_new { "button.mekanism.cancel" } else { "button.mekanism.delete" }, &[]), true);
            text_button(draw, at(add(EDIT, EDIT_SAVE)), &tr(host, "button.mekanism.save", &[]), true);
            ghost_slot(host, draw, at(add(EDIT, EDIT_REPLACE)), &f.replace);
            toggle(draw, at(add(EDIT, EDIT_REQUIRES)), f.requires);
        }
        _ => {}
    }
}

fn tooltip(host: &dyn ClientHost, at: [f32; 2], lines: &mut Vec<String>) {
    let Some((info, filters)) = shown() else { return };
    let inside = |r: [f32; 4]| crate::mb_screen::inside(at, r);
    match info.popup {
        1 => {
            if inside(add(SELECT, CLOSE)) {
                lines.push(tr(host, "gui.mekanism.close", &[]));
            }
            return;
        }
        2 => {
            let Some(f) = MinerFilter::decode(&info.edit) else { return };
            if inside(add(EDIT, EDIT_REQUIRES)) {
                lines.push(tr(host, "miner.mekanism.require_replace", &[&yes_no(host, f.requires)]));
            } else if inside(add(EDIT, EDIT_REPLACE)) && !f.replace.is_empty() {
                lines.push(crate::tooltips::name_of(host, &f.replace));
            } else if inside(add(EDIT, EDIT_SLOT)) && f.mode == Mode::Item && !f.item.is_empty() {
                lines.push(crate::tooltips::name_of(host, &f.item));
            } else if inside(add(EDIT, if info.edit_new { EDIT_BACK } else { CLOSE })) {
                lines.push(tr(host, if info.edit_new { "gui.mekanism.back" } else { "gui.mekanism.close" }, &[]));
            }
            return;
        }
        _ => {}
    }
    if inside(BACK) {
        lines.push(tr(host, "gui.mekanism.back", &[]));
    } else if inside(INVERSE) {
        lines.push(tr(host, "miner.mekanism.inverse", &[]));
    } else if inside(INVERSE_REQUIRES) {
        lines.push(tr(host, "miner.mekanism.require_replace.inverse", &[&yes_no(host, info.inverse_requires)]));
    } else if inside(INVERSE_SLOT) && !info.inverse_replace.is_empty() {
        lines.push(crate::tooltips::name_of(host, &info.inverse_replace));
    }
    let top = scroll_top(filters.len());
    for i in 0..ROWS {
        let Some(f) = filters.get(top + i) else { break };
        let [_, radio, up, down] = row_parts(i);
        if inside(radio) {
            let state = tr(host, if f.enabled { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[]);
            lines.push(tr(host, "filter.mekanism.state", &[&state]));
        } else if inside(up) && top + i > 0 {
            lines.push(tr(host, "gui.mekanism.move_up", &[]));
            lines.push(tr(host, "gui.mekanism.move_up.shift", &[]));
        } else if inside(down) && top + i + 1 < filters.len() {
            lines.push(tr(host, "gui.mekanism.move_down", &[]));
            lines.push(tr(host, "gui.mekanism.move_down.shift", &[]));
        }
    }
}

struct ConfigScreen;

#[mod_api::horizon_part]
impl mod_api::MenuPart for ConfigScreen {
    fn menu_screen(&self, _: &dyn ClientHost, _: &mut mod_api::MenuScreenEvent<'_>) -> Option<mod_api::Screen> {
        FOCUS.with(|f| f.set(None));
        TOP.with(|s| s.set(0));
        Some(mod_api::Screen { width: W, height: H, slots: crate::machine::screen_slots(vec![Some([-10_000.0, -10_000.0])]), inventory_x: INV[0], inventory_y: INV[1], own_background: true, own_labels: true, ..Default::default() })
    }

    fn menu_screen_click(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenClickEvent<'_>) -> Option<i32> {
        if event.right {
            return None;
        }
        let (info, filters) = shown()?;
        let id = click(event.at, &info, &filters, crate::side_screen::sneaking(host));
        // `GuiDigitalSwitch` beeps.
        if id == button::INVERSE {
            crate::gui::beep(host, !info.inverse);
        }
        // So does a filter's `RadioButton`.
        if let Some(f) = usize::try_from(id - button::TOGGLE).ok().and_then(|i| filters.get(i)) {
            crate::gui::beep(host, !f.enabled);
        }
        Some(id)
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenTooltipEvent<'_>) {
        tooltip(host, event.at, event.lines);
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let pos = host.screen_pos().unwrap_or([0, 0, 0]);
        draw_screen(host, &mut *event.draw, event.origin, pos);
    }

    fn menu_button_click(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonClickEvent<'_>) {
        let Some(pos) = event.context.pos.or_else(|| with_session(event.context.player, |s| s.pos)) else { return };
        if event.context.id == button::NOTHING {
            return;
        }
        press(host, event.context.player, pos, event.context.id, event.carried.clone());
    }

    /// `stillValid`: within eight blocks of the miner.
    fn blockless_menu_still_valid(&self, _: &dyn mod_api::LoopContext, event: &mut mod_api::BlocklessMenuStillValidEvent<'_>) {
        if let Some(p) = event.pos {
            let d2: f64 = (0..3).map(|i| (event.eye[i] - (f64::from(p[i]) + 0.5)).powi(2)).sum();
            if d2 > 64.0 {
                event.valid = false;
            }
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    r.menu_part(ID, ConfigScreen);
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Info>(PayloadId("mekanism:miner_config".into()), |info, _| {
        *SHOWN.lock().unwrap() = Some(info);
        Ok(())
    });
    let _ = INFO_TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_round_trip_in_nbt_and_the_payload() {
        let mut a = MinerFilter::new(Mode::Item);
        a.item = "minecraft:diamond_ore".into();
        a.replace = "minecraft:stone".into();
        a.requires = true;
        let mut b = MinerFilter::new(Mode::Tag);
        b.text = "c:ores/*".into();
        b.enabled = false;
        let list = vec![a, b];
        let mut nbt = Compound::new();
        write(&mut nbt, &list);
        assert_eq!(read(&nbt), list);
        assert_eq!(decode_all(&encode_all(&list)), list);
        assert!(decode_all("").is_empty());
        assert!(read(&Compound::new()).is_empty());
    }

    #[test]
    fn legacy_rows_become_filters() {
        let rows = vec![
            Filter { mode: Mode::Item, text: String::new(), requires: true },
            Filter::default(),
            Filter { mode: Mode::Mod, text: "create".into(), requires: false },
        ];
        let items = vec!["minecraft:iron_ore".to_owned(), String::new(), "minecraft:dirt".into()];
        let replaces = vec!["minecraft:cobblestone".to_owned()];
        let out = from_legacy(&rows, &items, &replaces);
        assert_eq!(out.len(), 2, "empty rows are dropped");
        assert_eq!((out[0].item.as_str(), out[0].replace.as_str(), out[0].requires), ("minecraft:iron_ore", "minecraft:cobblestone", true));
        assert_eq!((out[1].mode, out[1].text.as_str(), out[1].item.as_str()), (Mode::Mod, "create", ""));
    }

    #[test]
    fn filters_move_up_down_top_and_bottom() {
        let named = |n: &str| {
            let mut f = MinerFilter::new(Mode::Mod);
            f.text = n.into();
            f
        };
        let mut l: Vec<MinerFilter> = ["a", "b", "c", "d"].iter().map(|n| named(n)).collect();
        let order = |l: &[MinerFilter]| l.iter().map(|f| f.text.clone()).collect::<String>();
        move_filter(&mut l, 2, -1);
        assert_eq!(order(&l), "acbd");
        move_filter(&mut l, 3, -2);
        assert_eq!(order(&l), "dacb");
        move_filter(&mut l, 0, 1);
        assert_eq!(order(&l), "adcb");
        move_filter(&mut l, 1, 2);
        assert_eq!(order(&l), "acbd");
        move_filter(&mut l, 3, 1);
        assert_eq!(order(&l), "acbd", "the last stays last");
        move_filter(&mut l, 9, 1);
        assert_eq!(l.len(), 4);
    }

    #[test]
    fn the_layout_matches_gui_filter_holder() {
        // Four 29-high buttons fill the 118-high holder; the new filter button sits under it.
        assert_eq!(row(ROWS - 1)[1] + ROW_H, HOLDER[1] + HOLDER[3] - 1.0);
        assert_eq!(NEW_BUTTON[1], HOLDER[1] + HOLDER[3] + 1.0);
        // The windows stay on the screen and above the inventory.
        for w in [SELECT, EDIT] {
            assert!(w[0] >= 0.0 && w[0] + w[2] <= W && w[1] + w[3] < INV[1] - 12.0, "{w:?}");
        }
        for r in [EDIT_SLOT, EDIT_SCREEN, EDIT_DELETE, EDIT_SAVE, EDIT_REPLACE, EDIT_REQUIRES, EDIT_TEXT] {
            assert!(r[0] + r[2] <= EDIT[2] && r[1] + r[3] <= EDIT[3], "{r:?}");
        }
        assert!(select_button(2)[1] + 20.0 <= SELECT[1] + SELECT[3]);
    }

    #[test]
    fn clicks_find_their_buttons() {
        let info = Info { radius: 10, min_y: 0, max_y: 60, inverse: false, inverse_requires: false, inverse_replace: String::new(), filters: String::new(), popup: 0, edit: String::new(), edit_new: false, status: String::new() };
        let mut f = MinerFilter::new(Mode::Tag);
        f.text = "c:ores".into();
        let filters = vec![f.clone(), f.clone(), f];
        let mid = |r: [f32; 4]| [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0];
        assert_eq!(click(mid(BACK), &info, &filters, false), button::BACK);
        assert_eq!(click(mid(NEW_BUTTON), &info, &filters, false), button::NEW_FILTER);
        assert_eq!(click(mid(INVERSE_SLOT), &info, &filters, true), button::INVERSE_CLEAR);
        let [_, radio, up, down] = row_parts(1);
        assert_eq!(click(mid(radio), &info, &filters, false), button::TOGGLE + 1);
        assert_eq!(click(mid(up), &info, &filters, true), button::TOP + 1);
        assert_eq!(click(mid(down), &info, &filters, false), button::DOWN + 1);
        assert_eq!(click([row(2)[0] + 40.0, row(2)[1] + 5.0], &info, &filters, false), button::EDIT + 2);
        assert_eq!(click(mid(row(3)), &info, &filters, false), button::NOTHING, "no fourth filter");
        let select = Info { popup: 1, ..info };
        assert_eq!(click(mid(select_button(1)), &select, &filters, false), button::SELECT + 1);
        assert_eq!(click(mid(NEW_BUTTON), &select, &filters, false), button::NOTHING, "the window takes the press");
        let edit = Info { popup: 2, edit: MinerFilter::new(Mode::Item).encode(), edit_new: true, ..select };
        assert_eq!(click(mid(add(EDIT, EDIT_SAVE)), &edit, &filters, false), button::SAVE);
        assert_eq!(click(mid(add(EDIT, EDIT_DELETE)), &edit, &filters, false), button::CLOSE, "cancel for a new filter");
        assert_eq!(click(mid(add(EDIT, EDIT_BACK)), &edit, &filters, false), button::BACK_TO_SELECT);
        assert_eq!(click(mid(add(EDIT, EDIT_REPLACE)), &edit, &filters, true), button::REPLACE_CLEAR);
    }
}
