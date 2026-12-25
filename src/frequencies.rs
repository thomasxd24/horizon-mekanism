//! Named frequencies for the teleporter, QIO and quantum entangloporter (`FrequencyManager`,
//! `GuiFrequencySelector`): a name, public, trusted (its owner's and whoever they trust at their
//! security desk) or private, picked from the list of one of the three modes or made by typing
//! a name in the block's screen; its maker can delete it. The world keeps the names per kind,
//! and who made the public ones; a block keeps its own as `frequency` (`public:<name>`,
//! `trusted-<owner>:<name>` or `<owner>:<name>`). The frequency item in the block's slot still
//! works when no name is set (the port's first workaround).
//!
//! Adapted: the list and buttons share a smaller panel than Mekanism's 132 × 121 element, so
//! rows are scrolled by buttons, and an extra button leaves the frequency. Which mode is shown
//! is kept by the block, not by each viewer. Makers are named while they are online or in the
//! server's user cache.

use crate::entangloporter::Key;
use crate::mb_screen;
use mod_api::{Compound, DrawContext, Tag};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

/// Names a frequency list keeps on screen.
pub const LIST: usize = 5;
/// Data slots of a name (two characters each, 16 at most).
pub const NAME: usize = 8;
/// Menu data: has one; its mode, plus 4 × the shown mode; its name; the listed ones (0 none,
/// else 1 + mode, plus 4 when the list's owner made it; then the name); its maker's name, then
/// the listed ones' makers'.
pub const DATA: usize = D_MAKERS + (1 + LIST) * MAKER;
const D_NAME: usize = 2;
const D_LIST: usize = D_NAME + NAME;
const D_MAKERS: usize = D_LIST + LIST * (NAME + 1);
/// Data slots of a maker's name: four ASCII characters each, 16 at most (a menu has 256 slots,
/// which the QIO exporter's nearly fill).
const MAKER: usize = 4;

/// Modes, as the menu data has them ([`Key::mode`]).
pub const PRIVATE: i32 = 0;
pub const PUBLIC: i32 = 1;
pub const TRUSTED: i32 = 2;

/// The typed text's prefix of `mode`.
pub fn prefix(mode: i32) -> &'static str {
    match mode {
        PRIVATE => "private:",
        TRUSTED => "trusted:",
        _ => "public:",
    }
}

pub fn mode_key(mode: i32) -> &'static str {
    match mode {
        PRIVATE => "security.mekanism.private",
        TRUSTED => "security.mekanism.trusted",
        _ => "security.mekanism.public",
    }
}

/// The list of `kind` (`teleporter`, `qio`) as saved in the world data.
fn section(kind: &str) -> String {
    format!("frequencies_{kind}")
}

/// The names of `kind`; the entangloporter's are kept with what they hold.
pub fn all(kind: &str) -> BTreeSet<Key> {
    if kind == crate::entangloporter::KIND {
        return crate::entangloporter::keys();
    }
    crate::world_data::section(&section(kind)).map(|c| read_keys(&c)).unwrap_or_default()
}

fn read_keys(c: &Compound) -> BTreeSet<Key> {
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

/// Who made the public ones, by encoded key (worlds from before 0.5.0 have none).
fn read_owners(c: &Compound) -> BTreeMap<String, u128> {
    let Some(Tag::Compound(owners)) = c.get(&"owners".into()) else { return BTreeMap::new() };
    owners
        .iter()
        .filter_map(|(k, v)| match v {
            Tag::String(s) => Some((k.to_string_lossy().to_string(), u128::from_str_radix(&s.to_string_lossy(), 16).ok()?)),
            _ => None,
        })
        .collect()
}

fn write_section(keys: &BTreeSet<Key>, owners: &BTreeMap<String, u128>) -> Compound {
    let mut c = Compound::new();
    c.insert("keys".into(), Tag::List(keys.iter().map(|k| Tag::String(k.encode().as_str().into())).collect()));
    let mut o = Compound::new();
    for (k, v) in owners {
        o.insert(k.as_str().into(), Tag::String(format!("{v:032x}").as_str().into()));
    }
    c.insert("owners".into(), Tag::Compound(o));
    c
}

/// Whether `player` made `key` (`Frequency.ownerMatches`).
fn made_by(key: &Key, owners: &BTreeMap<String, u128>, player: u128) -> bool {
    player != 0 && key.owner.or_else(|| owners.get(&key.encode()).copied()) == Some(player)
}

/// The deleted ones, saved with the world so that a block which was unloaded then still leaves its
/// frequency when it loads, and the ones known to be listed.
#[derive(Default)]
struct Session {
    generation: u64,
    /// The kinds whose deleted ones were read from the world.
    read: BTreeSet<String>,
    deleted: BTreeSet<(String, Key)>,
    known: BTreeSet<(String, Key)>,
}
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn session<T>(f: impl FnOnce(&mut Session) -> T) -> T {
    let generation = crate::world_data::generation();
    let mut guard = SESSION.lock().unwrap();
    let s = guard.get_or_insert_with(Session::default);
    if s.generation != generation {
        *s = Session { generation, ..Session::default() };
    }
    f(s)
}

fn deleted_section(kind: &str) -> String {
    format!("{}_deleted", section(kind))
}

/// Reads the deleted ones of `kind` once a world.
fn read_deleted(s: &mut Session, kind: &str) {
    if s.read.contains(kind) {
        return;
    }
    s.read.insert(kind.to_owned());
    let saved = crate::world_data::section(&deleted_section(kind)).map(|c| read_keys(&c)).unwrap_or_default();
    s.deleted.extend(saved.into_iter().map(|k| (kind.to_owned(), k)));
}

/// Notes `key` as deleted or, named again, as not.
fn set_deleted(s: &mut Session, kind: &str, key: &Key, gone: bool) {
    read_deleted(s, kind);
    let entry = (kind.to_owned(), key.clone());
    let changed = if gone { s.deleted.insert(entry) } else { s.deleted.remove(&entry) };
    if changed {
        let keys = s.deleted.iter().filter(|(k, _)| k == kind).map(|(_, key)| key.clone()).collect();
        crate::world_data::set_section(&deleted_section(kind), write_section(&keys, &BTreeMap::new()));
    }
}

/// Who made `key`; None for a public one from before 0.5.0.
pub fn maker(kind: &str, key: &Key) -> Option<u128> {
    key.owner.or_else(|| read_owners(&crate::world_data::section(&section(kind))?).get(&key.encode()).copied())
}

/// Saves `key` in the list of `kind` (named by `player`, who becomes a public one's maker when
/// it has none).
pub fn add(kind: &str, key: &Key, player: u128) {
    let _guard = LOCK.lock().unwrap();
    session(|s| {
        set_deleted(s, kind, key, false);
        s.known.insert((kind.to_owned(), key.clone()));
    });
    let c = crate::world_data::section(&section(kind)).unwrap_or_default();
    let (mut keys, mut owners) = (read_keys(&c), read_owners(&c));
    let mut changed = false;
    if kind == crate::entangloporter::KIND {
        crate::entangloporter::ensure(key);
    } else {
        changed = keys.insert(key.clone());
    }
    if key.owner.is_none() && player != 0 && !owners.contains_key(&key.encode()) {
        owners.insert(key.encode(), player);
        changed = true;
    }
    if changed {
        crate::world_data::set_section(&section(kind), write_section(&keys, &owners));
    }
}

/// `FrequencyLookup.remove`: deletes `key` if `player` made it; its blocks leave it.
pub fn delete(kind: &str, key: &Key, player: u128) -> bool {
    let _guard = LOCK.lock().unwrap();
    let c = crate::world_data::section(&section(kind)).unwrap_or_default();
    let (mut keys, mut owners) = (read_keys(&c), read_owners(&c));
    if !made_by(key, &owners, player) {
        return false;
    }
    keys.remove(key);
    owners.remove(&key.encode());
    crate::world_data::set_section(&section(kind), write_section(&keys, &owners));
    session(|s| {
        s.known.remove(&(kind.to_owned(), key.clone()));
        set_deleted(s, kind, key, true);
    });
    if kind == crate::entangloporter::KIND {
        crate::entangloporter::forget(key);
    } else if kind == crate::teleporter::KIND {
        crate::teleporter::set_color(key, crate::teleporter::DEFAULT_COLOR);
    } else if kind == crate::qio_select::KIND {
        crate::qio_select::forget_color(key);
    }
    true
}

/// Whether `key` was deleted and not named again.
pub fn deleted(kind: &str, key: &Key) -> bool {
    session(|s| {
        read_deleted(s, kind);
        s.deleted.contains(&(kind.to_owned(), key.clone()))
    })
}

/// `TileComponentFrequency.updateFrequency`, each tick of a block: it leaves a deleted
/// frequency and a trusted one whose owner stopped trusting the block's owner; one missing from
/// the list goes back in (`FrequencyLookup.validateAndUpdate`). With the screen closed the list
/// returns to the frequency's own mode.
pub fn prune(kind: &str, nbt: &mut Compound, viewed: bool) {
    if !viewed {
        nbt.remove(&VIEW.into());
        nbt.remove(&SCROLL.into());
    }
    let Some(key) = of(nbt) else { return };
    let owner = owner(nbt);
    if deleted(kind, &key) || (key.trusted && owner != 0 && !key.usable_by(owner)) {
        nbt.remove(&"frequency".into());
    } else if !session(|s| s.known.contains(&(kind.to_owned(), key.clone()))) {
        add(kind, &key, owner);
    }
}

/// The ones `player` may pick: public ones, their own, and trusted ones of who trusts them.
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

/// The name of the frequency an item in the port's old frequency slot stood for, from its link
/// (`<item id>|<its custom name's tag>`): the item's name, else its id's path.
pub fn item_name(link: &str) -> String {
    let (id, tag) = link.split_once('|').unwrap_or((link, ""));
    let quoted = |s: &str| s.split('"').nth(1).map(str::to_owned);
    let named = tag.split_once("\"text\"").and_then(|(_, rest)| quoted(rest)).or_else(|| quoted(tag));
    let name = named.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| id.rsplit(':').next().unwrap_or(id).to_owned());
    let name: String = name.chars().filter(|c| valid_char(*c)).take(16).collect();
    let name = name.trim();
    if name.is_empty() { "item".to_owned() } else { name.to_owned() }
}

/// The frequency slot is gone, as in Mekanism: a block that was linked by the item in it (`item`)
/// goes on by the public frequency of that name, and gives the item back on top of it.
pub fn adopt_item(host: &mut dyn mod_api::ServerHost, level: mod_api::LevelRef, pos: [i32; 3], kind: &str, nbt: &mut Compound, item: &mut Option<mod_api::ItemStack>) {
    let Some(stack) = item.take() else { return };
    if of(nbt).is_none() {
        let key = Key { owner: None, trusted: false, name: item_name(&crate::teleporter::frequency(&*host, &stack)) };
        add(kind, &key, owner(nbt));
        nbt.insert("frequency".into(), Tag::String(key.encode().as_str().into()));
    }
    let _ = level.pop_resource(host, [pos[0], pos[1] + 1, pos[2]], stack);
}

/// Parses the screen's entry (`public:<name>` or `private:<name>`) by `player`.
pub fn parse(text: &str, player: u128) -> Option<Key> {
    let (mode, name) = text.split_once(':')?;
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 16 {
        return None;
    }
    let trusted = mode == "trusted";
    Some(Key { owner: (trusted || mode == "private").then_some(player), trusted, name: name.to_owned() })
}

/// The mode whose frequencies are listed: the one picked, else the frequency's, else public.
fn view(nbt: &Compound) -> i32 {
    match nbt.get(&VIEW.into()) {
        Some(Tag::Int(v)) => (*v).clamp(PRIVATE, TRUSTED),
        _ => of(nbt).map_or(PUBLIC, |k| k.mode()),
    }
}

/// A player's name as the server knows it (`MekanismUtils.getLastKnownUsername`).
pub fn player_name(host: &dyn mod_api::ServerHost, player: u128) -> String {
    host.profile_by_uuid(player).map(|p| p.name).filter(|n| !n.is_empty()).unwrap_or_else(|| "???".into())
}

fn pack_maker(name: &str) -> [i32; MAKER] {
    let mut d = [0; MAKER];
    for (i, c) in name.chars().take(4 * MAKER).enumerate() {
        let c = if c.is_ascii_graphic() { c as i32 } else { '?' as i32 };
        d[i / 4] |= c << (7 * (i % 4));
    }
    d
}

/// The maker's name at `i` of the menu data: 0 the block's own frequency's, 1 + row the listed
/// ones'. None when nobody is known to have made it.
pub fn maker_name(d: &[i32], i: usize) -> Option<String> {
    let at = D_MAKERS + i * MAKER;
    let name: String = d.get(at..at + MAKER)?.iter().flat_map(|v| (0..4).map(move |c| (v >> (7 * c)) as u8 & 0x7F)).take_while(|c| *c != 0).map(char::from).collect();
    (!name.is_empty()).then_some(name)
}

/// Listed row `i`'s text (`GuiFrequencySelector.updateButtons`): all but private ones name their
/// maker.
pub fn row_text(d: &[i32], i: usize) -> Option<String> {
    let (name, mode, _) = listed_row(d, i)?;
    Some(match maker_name(d, 1 + i).filter(|_| mode != PRIVATE) {
        Some(maker) => format!("{name} ({maker})"),
        None => name,
    })
}

/// `GuiFrequencySelector`'s owner line (`OwnerDisplay`), "None" without a frequency.
pub fn owner_line(host: &dyn mod_api::ClientHost, d: &[i32]) -> String {
    match maker_name(d, 0) {
        Some(name) => mb_screen::tr(host, "owner.mekanism.format", &[&name]),
        None if current(d).is_some() => mb_screen::tr(host, "owner.mekanism.none", &[]),
        None => mb_screen::tr(host, "owner.mekanism.format", &[&mb_screen::tr(host, "gui.mekanism.none", &[])]),
    }
}

/// The block's frequency part of its menu data, for `viewer` (or its owner); `name` gives
/// players' names ([`player_name`]).
pub fn menu_data(kind: &str, nbt: &Compound, viewer: u128, name: &dyn Fn(u128) -> String) -> Vec<i32> {
    let owners = crate::world_data::section(&section(kind)).map(|c| read_owners(&c)).unwrap_or_default();
    let mut list = listed(kind, viewer);
    list.retain(|k| k.mode() == view(nbt));
    let mut d = data_of(&list, nbt, |k| made_by(k, &owners, viewer));
    let top = scroll(nbt).min(list.len().saturating_sub(LIST));
    let own = of(nbt);
    let rows = list.iter().skip(top).take(LIST).enumerate().map(|(i, k)| (1 + i, k));
    for (i, k) in own.iter().map(|k| (0, k)).chain(rows) {
        if let Some(maker) = k.owner.or_else(|| owners.get(&k.encode()).copied()) {
            let at = D_MAKERS + i * MAKER;
            d[at..at + MAKER].copy_from_slice(&pack_maker(&name(maker)));
        }
    }
    d
}

fn data_of(list: &[Key], nbt: &Compound, mine: impl Fn(&Key) -> bool) -> Vec<i32> {
    let mut d = vec![0; DATA];
    d[1] = view(nbt) * 4;
    if let Some(k) = of(nbt) {
        d[0] = 1;
        d[1] += k.mode();
        d[D_NAME..D_NAME + NAME].copy_from_slice(&mb_screen::pack_text(&k.name)[..NAME]);
    }
    let top = scroll(nbt).min(list.len().saturating_sub(LIST));
    for (i, k) in list.iter().skip(top).take(LIST).enumerate() {
        let at = D_LIST + i * (NAME + 1);
        d[at] = 1 + k.mode() + 4 * i32::from(mine(k));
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
const VIEW: &str = "frequency_view";
/// Buttons that list the private, public and trusted ones (191 + mode).
pub const SHOW: i32 = 191;
/// Buttons that scroll the list up and down a row.
pub const SCROLL_UP: i32 = 195;
pub const SCROLL_DOWN: i32 = 196;

/// Whether button `id` is the frequency list's.
pub fn is_button(id: i32) -> bool {
    matches!(id, SHOW..=193 | SCROLL_UP | SCROLL_DOWN | 199..210)
}

/// Buttons: 191..=193 show a mode, 195 and 196 scroll, 199 leaves the frequency, 200 + i picks
/// listed one i, 205 + i deletes it (if `player` made it). The list is `viewer`'s, the block's
/// owner, as [`menu_data`] sent it.
pub fn press(kind: &str, nbt: &mut Compound, id: i32, player: u128, viewer: u128) -> bool {
    if !is_button(id) {
        return false;
    }
    let mut list = listed(kind, viewer);
    list.retain(|k| k.mode() == view(nbt));
    if let 205..210 = id {
        let top = scroll(nbt).min(list.len().saturating_sub(LIST));
        let Some(key) = list.get(top + (id - 205) as usize) else { return false };
        if !delete(kind, key, player) {
            return false;
        }
        if of(nbt).as_ref() == Some(key) {
            // The list stays on the mode it shows.
            nbt.insert(VIEW.into(), Tag::Int(key.mode()));
            nbt.remove(&"frequency".into());
        }
        return true;
    }
    press_in(&list, nbt, id)
}

/// [`press`] with the shown list.
fn press_in(list: &[Key], nbt: &mut Compound, id: i32) -> bool {
    let top = scroll(nbt).min(list.len().saturating_sub(LIST));
    match id {
        SHOW..=193 => {
            nbt.insert(VIEW.into(), Tag::Int(id - SHOW));
            nbt.remove(&SCROLL.into());
            true
        }
        SCROLL_UP | SCROLL_DOWN => {
            let next = if id == SCROLL_UP { top.saturating_sub(1) } else { (top + 1).min(list.len().saturating_sub(LIST)) };
            let changed = next != scroll(nbt);
            nbt.insert(SCROLL.into(), Tag::Int(next as i32));
            changed
        }
        199 => nbt.remove(&"frequency".into()).is_some(),
        200..205 => {
            let Some(k) = list.get(top + (id - 200) as usize).cloned() else { return false };
            nbt.insert("frequency".into(), Tag::String(k.encode().as_str().into()));
            true
        }
        _ => false,
    }
}

/// The row clicked in a screen's list, by menu, name and mode, and whether its deletion waits
/// for the confirmation (client side).
#[derive(Clone, PartialEq)]
struct Selected {
    menu: &'static str,
    name: String,
    mode: i32,
    confirming: bool,
}
static SELECTED: Mutex<Option<Selected>> = Mutex::new(None);

/// The screen closed: nothing is selected.
pub fn closed() {
    *SELECTED.lock().unwrap() = None;
}

/// Listed row `i` of the menu data: its name, mode, and whether the list's owner made it.
pub fn listed_row(d: &[i32], i: usize) -> Option<(String, i32, bool)> {
    let base = D_LIST + i * (NAME + 1);
    let v = *d.get(base).filter(|v| **v > 0)?;
    Some((mb_screen::unpack_text(d.get(base + 1..base + 1 + NAME)?), (v & 3) - 1, v & 4 != 0))
}

/// The selected one's row, if still listed.
fn selected_row(d: &[i32], s: &Selected) -> Option<(usize, bool)> {
    (0..LIST).find_map(|i| listed_row(d, i).filter(|(n, m, _)| *n == s.name && *m == s.mode).map(|(_, _, mine)| (i, mine)))
}

/// The block's own frequency in the menu data: name and mode.
pub fn current(d: &[i32]) -> Option<(String, i32)> {
    (d.len() >= DATA && d[0] != 0).then(|| (mb_screen::unpack_text(&d[D_NAME..D_NAME + NAME]), d[1] & 3))
}

/// `text` in lines of at most `max` characters.
pub fn wrap(text: &str, max: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if l.chars().count() + 1 + word.chars().count() <= max => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

/// Where the panel's parts sit, from its top left (`at`, 160 wide, 70 high).
pub struct Panel {
    pub at: [f32; 2],
}

impl Panel {
    /// Public, trusted, private from the left, as in `GuiFrequencySelector`.
    fn mode(&self, mode: i32) -> [f32; 4] {
        let column = match mode {
            PUBLIC => 0.0,
            TRUSTED => 1.0,
            _ => 2.0,
        };
        [self.at[0] + 54.0 * column, self.at[1], 52.0, 12.0]
    }
    fn row(&self, i: usize) -> [f32; 4] {
        [self.at[0] + 1.0, self.at[1] + 14.0 + 8.0 * i as f32, 148.0, 8.0]
    }
    pub fn field(&self) -> [f32; 4] {
        [self.at[0], self.at[1] + 57.0, 78.0, 12.0]
    }
    fn set(&self) -> [f32; 4] {
        [self.at[0] + 80.0, self.at[1] + 56.0, 24.0, 14.0]
    }
    fn delete(&self) -> [f32; 4] {
        [self.at[0] + 106.0, self.at[1] + 56.0, 38.0, 14.0]
    }
    fn leave(&self) -> [f32; 4] {
        [self.at[0] + 146.0, self.at[1] + 56.0, 14.0, 14.0]
    }
    fn up(&self) -> [f32; 4] {
        [self.at[0] + 150.0, self.at[1] + 14.0, 9.0, 10.0]
    }
    fn down(&self) -> [f32; 4] {
        [self.at[0] + 150.0, self.at[1] + 44.0, 9.0, 10.0]
    }
    fn confirm(&self) -> [f32; 4] {
        [self.at[0] + 20.0, self.at[1] + 50.0, 56.0, 14.0]
    }
    fn cancel(&self) -> [f32; 4] {
        [self.at[0] + 84.0, self.at[1] + 50.0, 56.0, 14.0]
    }

    /// A click: focuses the field, selects a row, asks before deleting, or a button of [`press`].
    pub fn click(&self, menu: &'static str, at: [f32; 2], d: &[i32]) -> Option<i32> {
        if d.len() < DATA {
            return None;
        }
        let mut selected = SELECTED.lock().unwrap();
        if selected.as_ref().is_some_and(|s| s.menu != menu) {
            *selected = None;
        }
        // `GuiConfirmationDialog` takes every click while it is open.
        if let Some(s) = selected.as_mut().filter(|s| s.confirming) {
            if mb_screen::inside(at, self.confirm()) {
                let row = selected_row(d, s).filter(|(_, mine)| *mine);
                *selected = None;
                return row.map(|(i, _)| 205 + i as i32);
            }
            if mb_screen::inside(at, self.cancel()) {
                s.confirming = false;
            }
            return None;
        }
        let focused = mb_screen::inside(at, self.field());
        if focused {
            crate::text_input::set_prefix(menu, prefix(d[1] >> 2));
            crate::text_input::set_rules(menu, 16, valid_char);
            crate::text_input::set_focus(menu, true);
            return None;
        }
        crate::text_input::set_focus(menu, false);
        if let Some(m) = [PRIVATE, PUBLIC, TRUSTED].into_iter().find(|m| mb_screen::inside(at, self.mode(*m))) {
            *selected = None;
            crate::text_input::set_prefix(menu, prefix(m));
            return Some(SHOW + m);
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
        if mb_screen::inside(at, self.set()) {
            let s = selected.as_ref().filter(|s| current(d) != Some((s.name.clone(), s.mode)))?;
            return selected_row(d, s).map(|(i, _)| 200 + i as i32);
        }
        if mb_screen::inside(at, self.delete()) {
            let s = selected.as_mut()?;
            s.confirming = selected_row(d, s).is_some_and(|(_, mine)| mine);
            return None;
        }
        if let Some((name, mode, _)) = (0..LIST).find(|i| mb_screen::inside(at, self.row(*i))).and_then(|i| listed_row(d, i)) {
            *selected = Some(Selected { menu, name, mode, confirming: false });
        }
        None
    }

    /// Draws the mode buttons, the list (the selected one highlighted, the block's own in
    /// green), the name field, and the set, delete and leave buttons; `d` is the frequency
    /// data, `origin` the screen's corner.
    pub fn draw(&self, host: &dyn mod_api::ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], menu: &'static str, d: &[i32]) {
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |k: &str| mb_screen::tr(host, k, &[]);
        let shown = d[1] >> 2;
        let selected = SELECTED.lock().unwrap().clone().filter(|s| s.menu == menu);
        let row = selected.as_ref().and_then(|s| selected_row(d, s));
        if let Some(s) = selected.as_ref().filter(|s| s.confirming && row.is_some()) {
            mb_screen::panel(draw, at([self.at[0], self.at[1], 160.0, 70.0]));
            draw.text_scaled(&s.name, [ox + self.at[0] + 6.0, oy + self.at[1] + 5.0], 0xFF_A0_00_00, false, 0.8);
            for (i, line) in wrap(&tr("frequency.mekanism.delete_confirm"), 40).iter().take(4).enumerate() {
                draw.text_scaled(line, [ox + self.at[0] + 6.0, oy + self.at[1] + 15.0 + 8.0 * i as f32], 0xFF_40_40_40, false, 0.7);
            }
            mb_screen::button(draw, at(self.confirm()), &tr("button.mekanism.delete"), true, 0xFF_A0_00_00);
            mb_screen::button(draw, at(self.cancel()), &tr("gui.cancel"), true, 0xFF_40_40_40);
            return;
        }
        crate::text_input::set_default_prefix(menu, prefix(shown));
        for m in [PUBLIC, TRUSTED, PRIVATE] {
            mb_screen::button(draw, at(self.mode(m)), &tr(mode_key(m)), m != shown, 0xFF_40_40_40);
        }
        let list = at([self.at[0], self.at[1] + 13.0, 160.0, 42.0]);
        draw.fill(list, 0xFF_00_00_00);
        draw.fill([list[0] + 1.0, list[1] + 1.0, list[2] - 2.0, list[3] - 2.0], 0xFF_8B_8B_8B);
        let current = current(d);
        for i in 0..LIST {
            let Some((name, mode, _)) = listed_row(d, i) else { continue };
            let r = at(self.row(i));
            if row.is_some_and(|(at, _)| at == i) {
                draw.fill(r, 0xFF_5A_5A_5A);
            }
            let color = if current.as_ref() == Some(&(name.clone(), mode)) { 0xFF_80_FF_80 } else { 0xFF_FF_FF_FF };
            draw.text_scaled(&row_text(d, i).unwrap_or(name), [r[0] + 2.0, r[1] + 1.0], color, false, 0.7);
        }
        // The list scrolls a row at a time (Mekanism: a scroll bar).
        mb_screen::button(draw, at(self.up()), "^", true, 0xFF_40_40_40);
        mb_screen::button(draw, at(self.down()), "v", true, 0xFF_40_40_40);
        crate::security::field(draw, at(self.field()), menu);
        let can_set = row.is_some() && selected.is_some_and(|s| current != Some((s.name, s.mode)));
        mb_screen::button(draw, at(self.set()), &tr("button.mekanism.set"), can_set, 0xFF_40_40_40);
        mb_screen::button(draw, at(self.delete()), &tr("button.mekanism.delete"), row.is_some_and(|(_, mine)| mine), 0xFF_40_40_40);
        mb_screen::button(draw, at(self.leave()), "X", current.is_some(), 0xFF_A0_00_00);
    }
}

/// Menu data of a frequency window: the block's position (6), then [`menu_data`].
pub const WINDOW_DATA: usize = 6 + DATA;

pub fn window_data(kind: &str, nbt: &Compound, viewer: u128, pos: [i32; 3], name: &dyn Fn(u128) -> String) -> Vec<i32> {
    let mut d = Vec::with_capacity(WINDOW_DATA);
    for v in pos {
        d.push(v >> 16);
        d.push(v & 0xFFFF);
    }
    d.extend(menu_data(kind, nbt, viewer, name));
    d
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
    add(kind, &key, player);
    let Some(be) = host.block_entity(level, pos) else { return };
    let mut patch = Compound::new();
    patch.insert("frequency".into(), Tag::String(key.encode().as_str().into()));
    let _ = be.merge_data(host, patch);
}

/// The current one as a line: `name (Public)`, or none.
pub fn current_line(host: &dyn mod_api::ClientHost, d: &[i32]) -> String {
    match current(d) {
        Some((name, mode)) => format!("{name} ({})", mb_screen::tr(host, mode_key(mode), &[])),
        None => mb_screen::tr(host, "frequency.mekanism.none", &[]),
    }
}

/// Characters of a frequency name.
pub fn valid_char(c: char) -> bool {
    c.is_ascii_graphic() || c == ' '
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_frequency_item_names_a_frequency() {
        assert_eq!(item_name("minecraft:paper|"), "paper");
        assert_eq!(item_name(r#"minecraft:paper|String("Base 1")"#), "Base 1");
        assert_eq!(item_name(r#"minecraft:paper|Compound({"color": String("red"), "text": String("Home")})"#), "Home");
        assert_eq!(item_name(r#"minecraft:paper|String("a very long name of an item")"#).chars().count(), 16);
    }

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
        assert!(!press_in(&list, &mut nbt, 204));
        // Seven names: the list scrolls by a row, at most two, and picks from where it is.
        let seven: Vec<Key> = (0..7).map(|i| Key { owner: None, trusted: false, name: format!("f{i}") }).collect();
        let mut nbt = Compound::new();
        assert!(!press_in(&seven, &mut nbt, SCROLL_UP));
        assert!(press_in(&seven, &mut nbt, SCROLL_DOWN));
        assert!(press_in(&seven, &mut nbt, SCROLL_DOWN));
        assert!(!press_in(&seven, &mut nbt, SCROLL_DOWN));
        assert!(press_in(&seven, &mut nbt, 200));
        assert_eq!(of(&nbt).map(|k| k.name), Some("f2".to_owned()));
        assert_ne!(link(&public), link(&mine));
    }

    #[test]
    fn makers_are_named_but_for_private_ones() {
        let _world = crate::world_data::test_guard();
        let kind = "test_makers";
        let (public, private) = (parse("public:spawn", 7).unwrap(), parse("private:base", 7).unwrap());
        add(kind, &public, 7);
        add(kind, &private, 7);
        add(kind, &parse("public:unowned", 0).unwrap(), 0);
        let mut nbt = Compound::new();
        nbt.insert("frequency".into(), Tag::String(public.encode().as_str().into()));
        let name = |id: u128| if id == 7 { "Sixteen_Letters_".to_owned() } else { String::new() };
        let d = menu_data(kind, &nbt, 7, &name);
        assert_eq!(maker_name(&d, 0).as_deref(), Some("Sixteen_Letters_"));
        assert_eq!(row_text(&d, 0).as_deref(), Some("spawn (Sixteen_Letters_)"));
        assert_eq!(row_text(&d, 1).as_deref(), Some("unowned"));
        assert!(row_text(&d, 2).is_none());
        press(kind, &mut nbt, SHOW + PRIVATE, 7, 7);
        assert_eq!(row_text(&menu_data(kind, &nbt, 7, &name), 0).as_deref(), Some("base"));
    }

    #[test]
    fn old_lists_load_and_only_the_maker_deletes() {
        // A world from before 0.5.0: names only.
        let mut old = Compound::new();
        let hex = format!("{:032x}:home", 7);
        old.insert("keys".into(), Tag::List(["public:base", &hex].iter().map(|s| Tag::String((*s).into())).collect()));
        let keys = read_keys(&old);
        let public = parse("public:base", 7).unwrap();
        let mine = parse("private:home", 7).unwrap();
        assert_eq!(keys, [public.clone(), mine.clone()].into_iter().collect());
        let mut owners = read_owners(&old);
        assert!(!made_by(&public, &owners, 7) && made_by(&mine, &owners, 7) && !made_by(&mine, &owners, 9));
        owners.insert(public.encode(), 9);
        let new = write_section(&keys, &owners);
        assert_eq!((read_keys(&new), read_owners(&new)), (keys, owners.clone()));
        assert!(made_by(&public, &owners, 9) && !made_by(&public, &owners, 7) && !made_by(&public, &BTreeMap::new(), 0));
    }

    #[test]
    fn a_deleted_frequency_leaves_its_blocks_and_a_missing_one_returns() {
        let kind = "unit_test";
        let key = parse("public:gone", 7).unwrap();
        let mut block = Compound::new();
        crate::personal::Security { owner: Some(7), mode: 0 }.write(&mut block);
        block.insert("frequency".into(), Tag::String(key.encode().as_str().into()));
        // An old world's block whose name has no known maker: its owner becomes it.
        prune(kind, &mut block, true);
        assert_eq!(listed(kind, 9), vec![key.clone()]);
        assert!(!press(kind, &mut block, 205, 9, 7), "not its maker");
        let mut other = block.clone();
        assert!(press(kind, &mut block, 205, 7, 7));
        assert!(of(&block).is_none() && all(kind).is_empty());
        prune(kind, &mut other, true);
        assert!(of(&other).is_none() && all(kind).is_empty());
        // After a restart a block that was unloaded still leaves it.
        *SESSION.lock().unwrap() = None;
        assert!(deleted(kind, &key));
        // Named again, it works again; a trusted one is lost with the trust.
        add(kind, &key, 9);
        assert!(!deleted(kind, &key) && !delete(kind, &key, 7));
        let trusted = parse("trusted:t", 9).unwrap();
        block.insert("frequency".into(), Tag::String(trusted.encode().as_str().into()));
        prune(kind, &mut block, false);
        assert!(of(&block).is_none());
    }

    #[test]
    fn rows_are_selected_then_set_or_deleted_once_confirmed() {
        let menu = "test:frequency_panel";
        let panel = Panel { at: [8.0, 14.0] };
        let mid = |r: [f32; 4]| [r[0] + 2.0, r[1] + 2.0];
        let list = [parse("trusted:a", 7).unwrap(), parse("trusted:b", 9).unwrap()];
        let mut nbt = Compound::new();
        assert_eq!(view(&nbt), PUBLIC);
        assert!(press_in(&[], &mut nbt, SHOW + TRUSTED));
        let d = data_of(&list, &nbt, |k| k.owner == Some(7));
        assert_eq!(listed_row(&d, 0), Some(("a".into(), TRUSTED, true)));
        assert_eq!(listed_row(&d, 1), Some(("b".into(), TRUSTED, false)));
        assert_eq!(panel.click(menu, mid(panel.mode(PRIVATE)), &d), Some(SHOW + PRIVATE));
        assert_eq!(panel.click(menu, mid(panel.set()), &d), None, "nothing selected");
        assert_eq!(panel.click(menu, mid(panel.row(1)), &d), None);
        assert_eq!(panel.click(menu, mid(panel.set()), &d), Some(201));
        // Another's: no dialog, so the confirm button's place does nothing.
        assert_eq!(panel.click(menu, mid(panel.delete()), &d), None);
        assert_eq!(panel.click(menu, [90.0, 66.0], &d), None);
        assert_eq!(panel.click(menu, mid(panel.row(0)), &d), None);
        assert_eq!(panel.click(menu, mid(panel.delete()), &d), None);
        assert_eq!(panel.click(menu, mid(panel.set()), &d), None, "the dialog takes the click");
        assert_eq!(panel.click(menu, mid(panel.confirm()), &d), Some(205));
        // The picked one is no longer settable.
        assert!(press_in(&list, &mut nbt, 200));
        let d = data_of(&list, &nbt, |_| true);
        assert_eq!(current(&d), Some(("a".into(), TRUSTED)));
        panel.click(menu, mid(panel.row(0)), &d);
        assert_eq!(panel.click(menu, mid(panel.set()), &d), None);
        closed();
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
    }
}
