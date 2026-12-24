//! QIO (`QIOFrequency`, `QIODriveData`, `TileEntityQIODriveArray`, `TileEntityQIODashboard`,
//! `TileEntityQIOImporter`, `TileEntityQIOExporter`, `TileEntityQIORedstoneAdapter`).
//!
//! - Items live in QIO drives: base 16,000 items of 128 types, hyper-dense 128,000 / 256,
//!   time-dilating 1,024,000 / 1,024, supermassive 16,000,000,000 / 8,192. A drive keeps its
//!   items in `mekanism:drive_contents` wherever it goes.
//! - A drive array holds 12 drives and puts them on its frequency; every QIO block on that
//!   frequency sees all of them.
//! - The dashboard shows what the frequency holds, most first, 45 types a page: take items out of
//!   its slots, put items in its deposit slot.
//! - The importer pulls a stack (one type) every half second from the inventory behind it into
//!   the frequency, only what its filters name when it has any. The exporter pushes a stack of
//!   what its filters name into the inventory behind it.
//! - The redstone adapter gives a signal while the frequency holds at least as many of its
//!   target item as the target slot holds.
//!
//! Frequencies are named (public or private) in each block's frequency window, a tab on the
//! screen's right edge (`frequencies.rs`); with none named, the item in the block's frequency
//! slot links them (the port's first workaround).
//!
//! Importer and exporter filters (`QIOItemStackFilter`, `QIOTagFilter`, `QIOModIDFilter`) are set
//! in a filter window (`filters.rs`): each of nine is the item in its slot (matched by id, as
//! Mekanism's fuzzy mode), a typed item tag or a typed mod id, wildcards allowed. Without any,
//! the importer takes everything and the exporter nothing, each switchable ("Import / Export
//! Without Filter"). Speed upgrades in their upgrade slot move more each time
//! (`TileEntityQIOFilterHandler`: 64 items and 1 type, plus half that per upgrade).
//!
//! The dashboard has a search field (`GuiQIOItemViewer`'s search: words in the item's id,
//! `@mod`, `#tag`) and a crafting grid (`QIOCraftingWindow`): what it makes shows in its result
//! slot; taking the result uses one of each ingredient and refills the grid from the frequency.
//!
//! Adapted: one crafting grid (Mekanism: three windows); search matches item ids, not
//! translated names or tooltips; the view is sorted by name A to Z (Mekanism's default) with no
//! choice of order, and names are custom names or item ids (the server knows no translations);
//! only loaded drive arrays count. The portable
//! dashboard is `portable_qio.rs`.

use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Flow, Host, ItemResource, ItemStack, LevelRef, LevelSide, ModContainer, Registrar, Screen,
    HostTransaction, ScreenDrawEvent, ScreenEvent, ServerHost, Tag,
};
use crate::machine::Stack;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub const DRIVE_ARRAY: &str = "mekanism:qio_drive_array";
pub const DASHBOARD: &str = "mekanism:qio_dashboard";
pub const IMPORTER: &str = "mekanism:qio_importer";
pub const EXPORTER: &str = "mekanism:qio_exporter";
pub const REDSTONE_ADAPTER: &str = "mekanism:qio_redstone_adapter";
pub const CONTENTS: &str = "mekanism:drive_contents";

/// `MekanismItems.registerQIODrive`: id, items, types.
pub const DRIVES: [(&str, u64, usize); 4] = [
    ("mekanism:qio_drive_base", 16_000, 128),
    ("mekanism:qio_drive_hyper_dense", 128_000, 256),
    ("mekanism:qio_drive_time_dilating", 1_024_000, 1_024),
    ("mekanism:qio_drive_supermassive", 16_000_000_000, 8_192),
];
pub(crate) const DRIVE_SLOTS: usize = 12;
/// `TileEntityQIOImporter.MAX_DELAY`, `TileEntityQIOFilterHandler.BASE_TRANSIT_COUNT`.
const DELAY: i32 = 10;
const TRANSIT: u32 = 64;
const FILTERS: usize = 9;
pub const VIEW: usize = 45;

/// What a drive holds: each item (a one-item stack's saved form) and how many.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contents(pub Vec<(Compound, u64)>);

impl Contents {
    pub fn total(&self) -> u64 {
        self.0.iter().map(|(_, n)| n).sum()
    }

    /// `QIODriveData.add`: how many of `count` fit in a drive of `cap` items and `types`.
    pub fn add(&mut self, item: &Compound, count: u64, cap: u64, types: usize) -> u64 {
        let room = cap.saturating_sub(self.total()).min(count);
        if room == 0 {
            return 0;
        }
        let types_now = self.0.len();
        match self.0.iter_mut().find(|(i, _)| i == item) {
            Some((_, n)) => *n += room,
            None if types_now < types => self.0.push((item.clone(), room)),
            None => return 0,
        }
        room
    }

    /// `QIODriveData.remove`: how many of `count` came out.
    pub fn remove(&mut self, item: &Compound, count: u64) -> u64 {
        let Some(at) = self.0.iter().position(|(i, _)| i == item) else { return 0 };
        let took = self.0[at].1.min(count);
        self.0[at].1 -= took;
        if self.0[at].1 == 0 {
            self.0.remove(at);
        }
        took
    }

    pub fn read(tag: Option<&Tag>) -> Self {
        let Some(Tag::List(list)) = tag else { return Self::default() };
        Contents(
            list.iter()
                .filter_map(|t| match t {
                    Tag::Compound(c) => match (c.get(&"item".into()), c.get(&"count".into())) {
                        (Some(Tag::Compound(i)), Some(Tag::Long(n))) if *n > 0 => Some((i.clone(), *n as u64)),
                        _ => None,
                    },
                    _ => None,
                })
                .collect(),
        )
    }

    pub fn tag(&self) -> Tag {
        Tag::List(
            self.0
                .iter()
                .map(|(i, n)| {
                    let mut c = Compound::new();
                    c.insert("item".into(), Tag::Compound(i.clone()));
                    c.insert("count".into(), Tag::Long(*n as i64));
                    Tag::Compound(c)
                })
                .collect(),
        )
    }
}

/// Adds `list`'s counts into `into`, by item.
pub fn merge(into: &mut Vec<(Compound, u64)>, list: &[(Compound, u64)]) {
    for (item, n) in list {
        match into.iter_mut().find(|(i, _)| i == item) {
            Some((_, m)) => *m += n,
            None => into.push((item.clone(), *n)),
        }
    }
}

/// `ListSortType` in Mekanism's order (name, count, mod, item id): its label and description
/// lang keys. Name, ascending is the default (`CachedSortingData.SERVER`).
pub const SORTS: [(&str, &str); 4] = [
    ("qio.mekanism.sort_name", "qio.mekanism.sort_name_desc"),
    ("qio.mekanism.sort_count", "qio.mekanism.sort_count_desc"),
    ("qio.mekanism.sort_mod", "qio.mekanism.sort_mod_desc"),
    ("qio.mekanism.sort_registry_name", "qio.mekanism.sort_registry_name.desc"),
];

/// Sorts rows of (name, item id, count, _) with `ListSortType`'s comparators
/// (`QIOItemViewerContainer.java:780-790`): name; count then name; mod then name; id
/// (namespace, then path) then count, the count or name tie-break staying ascending when
/// descending. Names are compared without case.
pub fn sort_rows<T>(rows: &mut [(String, String, u64, T)], sort: usize, descending: bool) {
    let split = |id: &str| -> (String, String) {
        let (n, p) = id.split_once(':').unwrap_or(("minecraft", id));
        (n.to_owned(), p.to_owned())
    };
    rows.sort_by(|a, b| {
        let name = || a.0.to_lowercase().cmp(&b.0.to_lowercase());
        let flip = |o: std::cmp::Ordering| if descending { o.reverse() } else { o };
        match sort {
            1 => flip(a.2.cmp(&b.2)).then_with(name),
            2 => flip(split(&a.1).0.cmp(&split(&b.1).0)).then_with(name),
            3 => flip(split(&a.1).cmp(&split(&b.1))).then(a.2.cmp(&b.2)),
            _ => flip(name()),
        }
    });
}

/// What the dashboard sorts an item by: its custom name, else its id's path
/// (`minecraft:iron_ingot` reads `iron ingot`).
pub fn sort_name(host: &dyn ServerHost, item: &Compound) -> String {
    let stack = ItemStack::from_nbt(host, item);
    let plain = !item.contains_key(&"components".into());
    let id = match item.get(&"id".into()) {
        Some(Tag::String(id)) => id.to_string_lossy(),
        _ => String::new(),
    };
    if plain && let Some(name) = NAMES.with(|n| n.borrow().1.get(&id).cloned()) {
        return name;
    }
    if let Some(name) = stack.as_ref().and_then(|s| host.text_string(&host.hover_name_text(s).ok()?).ok()).filter(|n| !n.is_empty()) {
        if plain {
            NAMES.with(|n| {
                let mut n = n.borrow_mut();
                if n.0.elapsed().as_secs() > 60 {
                    *n = (std::time::Instant::now(), BTreeMap::new());
                }
                n.1.insert(id, name.clone());
            });
        }
        return name;
    }
    id.split(':').next_back().unwrap_or_default().replace('_', " ")
}

/// Names of items without components, and since when: dropped each minute as new ones come, so
/// another language takes hold.
type Names = (std::time::Instant, BTreeMap<String, String>);

thread_local! {
    static NAMES: std::cell::RefCell<Names> = std::cell::RefCell::new((std::time::Instant::now(), BTreeMap::new()));
}

struct Raw(&'static str);
impl mod_api::Component for Raw {
    type Value = Tag;
    fn id(&self) -> &str {
        self.0
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

fn drive_of(host: &dyn Host, stack: &ItemStack) -> Option<(u64, usize)> {
    let id = stack.item().id(host);
    DRIVES.iter().find(|(d, _, _)| *d == id).map(|(_, c, t)| (*c, *t))
}

fn contents(stack: &ItemStack) -> Contents {
    Contents::read(stack.get(&Raw(CONTENTS)).as_ref())
}

fn with_contents(stack: &ItemStack, c: &Contents) -> ItemStack {
    let mut out = stack.clone();
    let _ = out.set(&Raw(CONTENTS), c.tag());
    out
}

/// One item's saved form, as a single item.
pub(crate) fn key_of(host: &dyn Host, stack: &ItemStack) -> Option<Compound> {
    ItemResource::of(stack).to_stack(1)?.to_nbt(host)
}

pub(crate) fn stack_of(host: &dyn Host, key: &Compound, count: u32) -> Option<ItemStack> {
    let mut s = ItemStack::from_nbt(host, key)?;
    s.set_count(count).ok()?;
    Some(s)
}

/// Loaded drive arrays by frequency, with the game time each last ticked.
type Place = (String, [i32; 3]);
static ARRAYS: Mutex<BTreeMap<String, BTreeMap<Place, i64>>> = Mutex::new(BTreeMap::new());

fn arrays(freq: &str) -> Vec<Place> {
    ARRAYS.lock().unwrap().get(freq).map(|m| m.keys().cloned().collect()).unwrap_or_default()
}

/// Every drive on `freq`: where it is and what it is.
fn drives(host: &dyn Host, freq: &str) -> Vec<(LevelRef, [i32; 3], u32, ItemStack)> {
    let mut out = Vec::new();
    for (dim, pos) in arrays(freq) {
        let Some(level) = host.level(&dim) else { continue };
        let Some(entity) = host.block_entity(level, pos) else { continue };
        for slot in 0..DRIVE_SLOTS as u32 {
            if let Ok(Some(stack)) = entity.item_slot(host, slot)
                && drive_of(host, &stack).is_some()
            {
                out.push((level, pos, slot, stack));
            }
        }
    }
    out
}

/// Everything on `freq`, and the item and type capacity of its drives.
pub fn stored(host: &dyn Host, freq: &str) -> (Vec<(Compound, u64)>, u64, usize) {
    let mut all = Vec::new();
    let (mut items, mut types) = (0, 0);
    for (_, _, _, stack) in drives(host, freq) {
        let (c, t) = drive_of(host, &stack).unwrap_or_default();
        items += c;
        types += t;
        merge(&mut all, &contents(&stack).0);
    }
    (all, items, types)
}

fn write_drive(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], slot: u32, stack: ItemStack) -> bool {
    let Some(entity) = host.block_entity(level, pos) else { return false };
    let r: Result<bool, ()> = host.transaction(|h, tx| Ok(entity.set_item_slot(h, tx, slot, Some(stack)).unwrap_or(false)));
    r.unwrap_or(false)
}

/// `QIOFrequency.addItem`: drives that already hold the item first.
pub fn add(host: &mut dyn ServerHost, freq: &str, item: &Compound, count: u64) -> u64 {
    let mut list = drives(&*host, freq);
    list.sort_by_key(|(_, _, _, s)| !contents(s).0.iter().any(|(i, _)| i == item));
    let mut left = count;
    for (level, pos, slot, stack) in list {
        if left == 0 {
            break;
        }
        let (cap, types) = drive_of(&*host, &stack).unwrap_or_default();
        let mut c = contents(&stack);
        let went = c.add(item, left, cap, types);
        if went > 0 && write_drive(host, level, pos, slot, with_contents(&stack, &c)) {
            left -= went;
        }
    }
    count - left
}

/// `QIOFrequency.removeItem`.
pub fn remove(host: &mut dyn ServerHost, freq: &str, item: &Compound, count: u64) -> u64 {
    let mut left = count;
    for (level, pos, slot, stack) in drives(&*host, freq) {
        if left == 0 {
            break;
        }
        let mut c = contents(&stack);
        let took = c.remove(item, left);
        if took > 0 && write_drive(host, level, pos, slot, with_contents(&stack, &c)) {
            left -= took;
        }
    }
    count - left
}

/// The frequency a QIO block is on: its named one, else its frequency slot's item.
fn freq_in(host: &dyn Host, nbt: &Compound, items: &[Option<ItemStack>], slot: usize) -> Option<String> {
    if let Some(k) = crate::frequencies::of(nbt).filter(|k| !crate::frequencies::deleted(KIND, k)) {
        return Some(crate::frequencies::link(&k));
    }
    items.get(slot)?.as_ref().map(|s| crate::teleporter::frequency(host, s))
}

const KIND: &str = "qio";
const IDS: [&str; 5] = [DRIVE_ARRAY, DASHBOARD, IMPORTER, EXPORTER, REDSTONE_ADAPTER];

/// The frequency of the QIO block at `pos`, if one is there and on a frequency.
pub fn block_frequency(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<String> {
    let id = level.block_state(host, pos)?.block().id(host);
    let slot = match id.as_str() {
        DRIVE_ARRAY => ARRAY_FREQ,
        DASHBOARD => DASH_FREQ,
        IMPORTER | EXPORTER => IO_FREQ,
        REDSTONE_ADAPTER => RA_FREQ,
        _ => return None,
    };
    let be = host.block_entity(level, pos)?;
    let nbt = be.data(host).unwrap_or_default();
    let item = be.item_slot(host, slot as u32).ok().flatten();
    freq_in(host, &nbt, std::slice::from_ref(&item), 0)
}

/// A frequency typed in a QIO block's frequency window.
pub fn set_frequency(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    if let Some(digits) = text.strip_prefix(COUNT_PREFIX) {
        let _ = set_adapter_count(host, player, pos, digits);
        return;
    }
    if let Some(query) = text.strip_prefix(SEARCH_PREFIX) {
        let _ = set_search(host, player, pos, query);
        return;
    }
    if let Some((sort, descending)) = parse_sort(text) {
        let _ = set_sort(host, player, pos, sort, descending);
        return;
    }
    if text.starts_with(crate::filters::PREFIX) {
        let _ = set_filter_text(host, player, pos, text);
        return;
    }
    crate::frequencies::set_typed(host, KIND, &IDS, player, pos, text);
}

/// What the dashboard's search field sends.
const SEARCH_PREFIX: &str = "search:";
/// What a dashboard's screen sends with its player's sort type and direction.
const SORT_PREFIX: &str = "sort:";

fn sort_text(sort: usize, descending: bool) -> String {
    format!("{SORT_PREFIX}{sort}:{}", u8::from(descending))
}

pub fn parse_sort(text: &str) -> Option<(usize, bool)> {
    let (sort, descending) = text.strip_prefix(SORT_PREFIX)?.split_once(':')?;
    Some((sort.parse().ok().filter(|s| *s < SORTS.len())?, descending == "1"))
}

/// The list is built on the server, for everyone at the block: it follows the player who opened
/// it or changed the sorting last.
fn set_sort(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], sort: usize, descending: bool) -> Option<()> {
    let level = crate::text_input::near(host, player, pos, DASHBOARD)?;
    let be = host.block_entity(level, pos)?;
    let mut patch = Compound::new();
    patch.insert("sort".into(), Tag::Int(sort as i32));
    patch.insert("descending".into(), Tag::Byte(i8::from(descending)));
    be.merge_data(host, patch).ok().map(|_| ())
}

fn set_search(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], query: &str) -> Option<()> {
    let level = crate::text_input::near(host, player, pos, DASHBOARD)?;
    let be = host.block_entity(level, pos)?;
    let mut patch = Compound::new();
    patch.insert("search".into(), Tag::String(query.trim().to_lowercase().as_str().into()));
    // A new search starts on the first page.
    patch.insert("row".into(), Tag::Int(0));
    be.merge_data(host, patch).ok().map(|_| ())
}

fn set_filter_text(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) -> Option<()> {
    let (n, typed) = crate::filters::parse_typed(text, FILTERS)?;
    let level = [IMPORTER, EXPORTER].iter().find_map(|id| crate::text_input::near(host, player, pos, id))?;
    let be = host.block_entity(level, pos)?;
    let data = be.data(&*host)?;
    let mut config = crate::filters::read(&data, FILTERS);
    if config[n].mode == crate::filters::Mode::Item {
        return None;
    }
    config[n].text = typed;
    let mut patch = Compound::new();
    crate::filters::write(&mut patch, &config);
    be.merge_data(host, patch).ok().map(|_| ())
}

/// Whether an item matches a dashboard search (`SearchQueryParser`, simplified): each word must
/// be in the item's id (underscores as spaces), `@word` in its namespace, `#word` in one of its
/// tags.
pub fn search_matches(query: &Search, name: &str, id: &str, tags: &[String]) -> bool {
    let ns = id.split_once(':').map_or("minecraft", |(ns, _)| ns);
    let name = name.to_lowercase();
    query.is_empty()
        || query.iter().any(|parts| {
            parts.iter().all(|(kind, keys)| {
                keys.iter().any(|k| match kind {
                    '@' => ns.contains(k.as_str()),
                    '#' => tags.iter().any(|t| t.contains(k.as_str())),
                    _ => name.contains(k.as_str()),
                })
            })
        })
}

/// Queries of which one must match; each is a list of kinds (`~` a name, or a prefix) with the
/// keys of which one must match. Empty: everything (`ISearchQuery.INVALID`).
pub type Search = Vec<Vec<(char, Vec<String>)>>;

const PREFIXES: [char; 4] = ['~', '@', '$', '#'];

/// `SearchQueryParser.parse`: `|` between queries, `@mod`, `#tag`, `$tooltip`, else a name with
/// its spaces; a key may be quoted, or a list in parentheses.
pub fn parse_search(text: &str) -> Search {
    parse_queries(&text.to_lowercase().chars().collect::<Vec<_>>()).unwrap_or_default()
}

fn parse_queries(q: &[char]) -> Option<Search> {
    let mut all: Search = Vec::new();
    let mut cur: Vec<(char, Vec<String>)> = Vec::new();
    let mut i = 0;
    while i < q.len() {
        match q[i] {
            '|' => {
                if !cur.is_empty() {
                    all.push(std::mem::take(&mut cur));
                }
                i += 1;
                continue;
            }
            ' ' => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let kind = if PREFIXES.contains(&q[i]) { q[i] } else { '~' };
        i += usize::from(PREFIXES.contains(&q[i]));
        let Some(&c) = q.get(i) else { break };
        let keys = match c {
            '(' => read_list(q, &mut i)?,
            '"' | '\'' => vec![read_quote(q, &mut i)?],
            _ => {
                let start = i;
                while i < q.len() && !['|', '(', '"', '\''].contains(&q[i]) && !PREFIXES.contains(&q[i]) && !(kind != '~' && q[i] == ' ') {
                    i += 1;
                }
                vec![q[start..i].iter().collect::<String>().trim().to_owned()]
            }
        };
        if !keys.is_empty() {
            // A later key list of the same kind replaces the earlier one.
            cur.retain(|(k, _)| *k != kind);
            cur.push((kind, keys));
        }
    }
    if !cur.is_empty() {
        all.push(cur);
    }
    Some(all)
}

/// The text in quotes from `i` on, `i` then past its end; none when never closed.
fn read_quote(q: &[char], i: &mut usize) -> Option<String> {
    let len = q[*i + 1..].iter().position(|c| *c == q[*i])?;
    let text = q[*i + 1..*i + 1 + len].iter().collect();
    *i += len + 2;
    Some(text)
}

/// The keys between parentheses, apart by `|`; none when never closed.
fn read_list(q: &[char], i: &mut usize) -> Option<Vec<String>> {
    let mut keys = Vec::new();
    let mut key = String::new();
    *i += 1;
    loop {
        match *q.get(*i)? {
            c @ (')' | '|') => {
                if !key.trim().is_empty() {
                    keys.push(key.trim().to_owned());
                }
                key.clear();
                *i += 1;
                if c == ')' {
                    return Some(keys);
                }
            }
            '"' | '\'' => keys.push(read_quote(q, i)?),
            c => {
                key.push(c);
                *i += 1;
            }
        }
    }
}

use crate::filters::item_tags;

/// Every tick: the block's colour, and the frequency window's data at `at` while someone has the
/// screen open.
fn window(host: &dyn ServerHost, fields: &mut mod_api::item::containers::ModBlockEntityFields, pos: [i32; 3], at: usize) {
    let viewed = crate::mb_screen::viewed(host.dimension(), pos);
    crate::frequencies::prune(KIND, &mut fields.nbt, viewed);
    crate::qio_select::update_block(&mut fields.nbt);
    if viewed {
        let d = crate::qio_select::window_data(&fields.nbt, crate::frequencies::owner(&fields.nbt), pos, &|p| crate::frequencies::player_name(host, p));
        fields.data[at..at + crate::frequencies::WINDOW_DATA].copy_from_slice(&d);
    }
}

fn press(event: &mut mod_api::MenuButtonEvent<'_>) -> bool {
    let mut fields = (*event.entity).clone();
    let owner = crate::frequencies::owner(&fields.nbt);
    if crate::qio_select::press(&mut fields.nbt, event.context.id, event.context.player, owner) {
        *event.entity = fields;
        return true;
    }
    false
}

fn window_of(id: &'static str) -> crate::qio_select::Window {
    crate::qio_select::Window { menu: id, width: if id == DASHBOARD { WIDTH } else { 176.0 } }
}

fn resize(fields: &mut mod_api::item::containers::ModBlockEntityFields, slots: usize, data: usize) {
    let (n, m) = (fields.items.len().max(slots), fields.data.len().max(data));
    fields.items.resize(n, None);
    fields.data.resize(m, 0);
}

fn finish(before: &mod_api::item::containers::ModBlockEntityFields, fields: mod_api::item::containers::ModBlockEntityFields, event: &mut BlockEntityTickEvent<'_>) {
    if &fields == before {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
    } else {
        *event.entity = fields;
    }
}

fn set_active(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], on: bool) {
    let want = if on { "true" } else { "false" };
    if level.block_property(&*host, pos, "active").as_deref() != Some(want) {
        host.set_block_property(pos, "active", want);
    }
}

fn split(v: u64) -> [i32; 2] {
    crate::machine::split_data(v.min(i64::MAX as u64) as i64)
}

fn join(d: &[i32], i: usize) -> u64 {
    crate::machine::join_data(d[i], d[i + 1]).max(0) as u64
}

pub(crate) fn grid(x: f32, y: f32, cols: usize, n: usize) -> Vec<Option<[f32; 2]>> {
    (0..n).map(|i| Some([x + (i % cols) as f32 * 18.0, y + (i / cols) as f32 * 18.0])).collect()
}

// ------------------------------------------------------------------ drive array

struct DriveArray;

/// `GuiQIODriveArray`: 40 taller than a plain screen, the drives from (34, 70), the frequency's
/// inner screen at (15, 19). The port's frequency item slot hangs off the left edge, in the
/// holder the redstone adapter also has.
const ARRAY_SIZE: [f32; 2] = [176.0, 206.0];
const ARRAY_SCREEN: [f32; 4] = [15.0, 19.0, ARRAY_SIZE[0] - 32.0, 46.0];
/// The items and types bars (`GuiDigitalBar`, 50 wide), in `GuiQIOFrequencyDataScreen`.
const ARRAY_BARS: [[f32; 4]; 2] = [
    [ARRAY_SCREEN[0] + 11.0, ARRAY_SCREEN[1] + 20.0, 50.0, 8.0],
    [ARRAY_SCREEN[0] + 83.0, ARRAY_SCREEN[1] + 20.0, 50.0, 8.0],
];

fn array_slots() -> Vec<Option<[f32; 2]>> {
    let mut slots = grid(34.0, 70.0, 6, DRIVE_SLOTS);
    slots.push(Some(RA_SLOTS[0]));
    slots
}

/// `TextUtils.format`: thousands separated by commas.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for DriveArray {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        crate::frequencies::own(host, event);
    }
}

const ARRAY_FREQ: usize = DRIVE_SLOTS;
const ARRAY_OWN: usize = 8;
pub(crate) const ARRAY_DATA: usize = ARRAY_OWN + crate::frequencies::WINDOW_DATA;

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for DriveArray {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        crate::security_tab::with_security(&event.entity.nbt, Some(crate::visuals::drives_update_tag(&event.entity.nbt)))
    }

    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        crate::visuals::drives_submit(host, event);
    }

    fn can_place_item(&self, event: &mut mod_api::CanPlaceItemEvent<'_>) -> Option<bool> {
        if (event.slot as usize) < DRIVE_SLOTS {
            return Some(DRIVE_KEYS.get().is_some_and(|k| k.contains(&event.stack.item())));
        }
        None
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        resize(&mut fields, DRIVE_SLOTS + 1, ARRAY_DATA);
        let here: Place = (host.dimension().to_owned(), event.pos);
        let now = level.game_time(&*host).unwrap_or(0);
        let freq = freq_in(&*host, &fields.nbt, &fields.items, ARRAY_FREQ);
        {
            let mut all = ARRAYS.lock().unwrap();
            for list in all.values_mut() {
                list.remove(&here);
                list.retain(|_, t| now - *t <= 20);
            }
            if let Some(f) = &freq {
                all.entry(f.clone()).or_default().insert(here, now);
            }
        }
        let mut has_drive = false;
        let mut statuses = vec![0u8; DRIVE_SLOTS];
        for (slot, stack) in fields.items[..DRIVE_SLOTS].iter().enumerate() {
            let Some(stack) = stack else { continue };
            if let Some((c, t)) = drive_of(&*host, stack) {
                let held = contents(stack);
                let (count, kinds) = (held.total(), held.0.len() as u64);
                statuses[slot] = crate::visuals::drive_status(Some((count, c, kinds, t as u64)), freq.is_some());
                has_drive |= c > 0;
            }
        }
        // `DriveStatus` per slot, for the drives drawn on the face.
        fields.nbt.insert("drives".into(), Tag::ByteArray(statuses));
        // What the whole frequency holds, for the screen (`GuiQIOFrequencyDataScreen`).
        if crate::mb_screen::viewed(host.dimension(), event.pos) {
            let (held, cap, cap_types) = freq.as_ref().map(|f| stored(&*host, f)).unwrap_or_default();
            let [a, b] = split(held.iter().map(|(_, n)| n).sum());
            let [c, d] = split(cap);
            let [e, f] = split(held.len() as u64);
            let [g, h] = split(cap_types as u64);
            fields.data[..ARRAY_OWN].copy_from_slice(&[a, b, c, d, e, f, g, h]);
        }
        window(&*host, &mut fields, event.pos, ARRAY_OWN);
        set_active(host, level, event.pos, freq.is_some() && has_drive);
        finish(&before, fields, event);
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen {
            width: ARRAY_SIZE[0],
            height: ARRAY_SIZE[1],
            slots: crate::machine::screen_slots(array_slots()),
            inventory_y: 124.0,
            inventory_x: 8.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < ARRAY_DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        crate::gui::slot_holder(&mut *event.draw, at(RA_FREQ_HOLDER), true);
        crate::gui::background(&mut *event.draw, event.origin, ARRAY_SIZE, &array_slots(), |_| crate::gui::SlotKind::Normal, [8.0, 124.0]);
        let tr = |k: &str| host.translate(k).unwrap_or_else(|| k.to_owned());
        // `GuiQIOFrequencyDataScreen`: the frequency's name (nothing without one), then a bar
        // and its label for the items and for the types.
        let own = &d[ARRAY_OWN..];
        let line = if own[6] != 0 {
            crate::mb_screen::tr(host, "frequency.mekanism.format", &[&crate::mb_screen::unpack_text(&own[8..8 + crate::frequencies::NAME])])
        } else {
            String::new()
        };
        crate::mb_screen::inner_screen(&mut *event.draw, at(ARRAY_SCREEN), &[line], 0.8);
        for (i, (bar, key)) in ARRAY_BARS.into_iter().zip(["qio.mekanism.items", "qio.mekanism.types"]).enumerate() {
            let (held, cap) = (join(d, 4 * i), join(d, 4 * i + 2));
            crate::gui::digital_bar(&mut *event.draw, at(bar), if cap == 0 { 0.0 } else { (held as f64 / cap as f64) as f32 });
            let label = tr(key);
            let w = event.draw.text_width(&label) * 0.8;
            event.draw.text_scaled(&label, [ox + bar[0] + (bar[2] - w) / 2.0, oy + bar[1] + 12.0], 0xFF_3C_FE_9A, false, 0.8);
        }
        // `GuiMekanismTile`: the title at y 6, the inventory label 94 above the bottom.
        crate::gui::title(&mut *event.draw, event.origin, &tr("block.mekanism.qio_drive_array"), [0.0, 176.0], 6.0);
        crate::gui::inventory_label(&mut *event.draw, event.origin, &tr("container.inventory"), [8.0, ARRAY_SIZE[1] - 94.0]);
        window_of(DRIVE_ARRAY).draw(host, &mut *event.draw, event.origin, &d[ARRAY_OWN..]);
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        window_of(DRIVE_ARRAY).tooltip(host, event.at, event.data.get(ARRAY_OWN..).unwrap_or_default(), event.lines);
        let d = event.data;
        // The bars' tooltips, only with a frequency.
        if d.len() < ARRAY_DATA || d[ARRAY_OWN + 6] == 0 && join(d, 2) == 0 {
            return;
        }
        for (i, (bar, key)) in ARRAY_BARS.into_iter().zip(["qio.mekanism.items_detail", "qio.mekanism.types_detail"]).enumerate() {
            if crate::mb_screen::inside(event.at, bar) {
                event.lines.push(crate::mb_screen::tr(host, key, &[&grouped(join(d, 4 * i)), &grouped(join(d, 4 * i + 2))]));
            }
        }
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        window_of(DRIVE_ARRAY).click(event.at, event.right, event.data.get(ARRAY_OWN..).unwrap_or_default())
    }

    fn menu_button(&self, _: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        press(event);
    }
}

static DRIVE_KEYS: std::sync::OnceLock<Vec<mod_api::ItemKey>> = std::sync::OnceLock::new();

// ------------------------------------------------------------------ dashboard

struct Dashboard;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Dashboard {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        crate::frequencies::own(host, event);
    }
}

const DASH_FREQ: usize = 0;
const DEPOSIT: usize = 1;
const FIRST_VIEW: usize = 2;
/// The crafting grid shown and its result slot (`QIOCraftingWindow`).
const CRAFT_GRID: std::ops::Range<usize> = FIRST_VIEW + VIEW..FIRST_VIEW + VIEW + 9;
const CRAFT_RESULT: usize = FIRST_VIEW + VIEW + 9;
/// The other two crafting windows' grids, off the screen (`MAX_CRAFTING_WINDOWS` 3).
const STORED_GRIDS: std::ops::Range<usize> = CRAFT_RESULT + 1..CRAFT_RESULT + 1 + 18;
pub const CRAFTING_WINDOWS: usize = 3;
pub(crate) const DASH_SLOTS: usize = STORED_GRIDS.end;
/// First row shown, rows, items (2), capacity (2), types, type capacity, then the search text.
const DASH_SEARCH: usize = 8;
const DASH_OWN: usize = DASH_SEARCH + crate::filters::TEXT_SLOTS;
/// After the frequency window's data: the sort type, its direction and the crafting window shown.
const DASH_SORT: usize = DASH_OWN + crate::frequencies::WINDOW_DATA;
const DASH_DESCENDING: usize = DASH_SORT + 1;
const DASH_WINDOW: usize = DASH_SORT + 2;
pub(crate) const DASH_DATA: usize = DASH_SORT + 3;
/// `16 + slotsX * 18 + 18`: the list and its scroll bar.
pub const WIDTH: f32 = 16.0 + COLUMNS as f32 * 18.0 + 18.0;
pub const DASH_H: f32 = 280.0;
const DASH_INV_Y: f32 = 198.0;

pub const COLUMNS: usize = 9;
/// The item rows a dashboard shows at most (its menu has a slot for each) and at least
/// (`QIOItemViewerContainer.SLOTS_Y_MIN`).
pub const MAX_ROWS: usize = VIEW / COLUMNS;
pub const MIN_ROWS: usize = 2;
/// The GUI's height in GUI pixels, kept by [`client_tick`]; 0 where there is no window.
static GUI_HEIGHT: AtomicU32 = AtomicU32::new(0);
/// The rows the open block dashboard was laid out with (a screen is laid out once, on opening).
static BLOCK_ROWS: AtomicUsize = AtomicUsize::new(MAX_ROWS);

/// Keeps the GUI's height for the next dashboard: `BlockEntityPart::screen` has no client host.
pub fn client_tick(host: &dyn mod_api::ClientHost) {
    if let (Some([_, h]), Some(scale)) = (host.window_size(), host.gui_scale()) {
        GUI_HEIGHT.store(h.div_ceil(scale.max(1)), Ordering::Relaxed);
    }
    crate::qio_scroll::client_tick(host);
}

/// The most rows the window has room for (`QIOItemViewerContainer.getSlotsYMax`).
pub fn rows_max() -> usize {
    rows_for(GUI_HEIGHT.load(Ordering::Relaxed))
}

/// The rows a dashboard opened now shows: the player's setting, as far as the window allows.
pub fn rows_now() -> usize {
    crate::qio_scroll::tall().min(rows_max())
}

/// The rows that fit a GUI `height` high (0: unknown, all of them). Adapted:
/// `QIOItemViewerContainer.getSlotsYMax` leaves room for Mekanism's lower part, where the
/// crafting grid floats in a window; here the grid is part of the screen.
pub fn rows_for(height: u32) -> usize {
    if height == 0 {
        return MAX_ROWS;
    }
    let over = (DASH_H - height as f32).max(0.0);
    MAX_ROWS.saturating_sub((over / 18.0).ceil() as usize).max(MIN_ROWS)
}

/// How far up what lies under the item list moves with `rows` rows shown.
pub fn lift(rows: usize) -> f32 {
    (MAX_ROWS - rows.min(MAX_ROWS)) as f32 * 18.0
}

/// The item list's slots: `rows` rows, the others far off the screen.
pub fn view_slots(rows: usize) -> Vec<Option<[f32; 2]>> {
    let mut s = grid(8.0, 22.0, COLUMNS, VIEW);
    s[(rows * COLUMNS).min(VIEW)..].fill(Some([-10_000.0, -10_000.0]));
    s
}

/// The first row shown of a list of `types` types, `row` asked for: past its end (the list
/// shrank), its last rows.
pub fn clamp_row(row: usize, types: usize) -> usize {
    let total = types.div_ceil(COLUMNS).max(1);
    if row < total { row } else { total.saturating_sub(MAX_ROWS) }
}

/// A block dashboard's saved first row; older worlds saved a page of five rows.
fn saved_row(nbt: &Compound) -> usize {
    match nbt.get(&"row".into()) {
        Some(Tag::Int(r)) => (*r).max(0) as usize,
        _ => nbt_int(nbt, "page").max(0) as usize * MAX_ROWS,
    }
}
const SEARCH_FIELD: [f32; 4] = [30.0, 4.0, 66.0, 12.0];
/// Buttons: the sort type (`GuiDropdown`, stepped here), its direction (`GuiDigitalIconToggle`),
/// and a tab per crafting window (`GuiCraftingWindowTab`).
pub const SORT_BUTTON: i32 = 2;
pub const DIRECTION_BUTTON: i32 = 3;
pub const WINDOW_BUTTON: i32 = 4;
/// `GuiTargetDirectionTab`: what a shift-click fills first (`toggleTargetDirection`).
pub const TARGET_BUTTON: i32 = 740;
const TARGET_TAB: [f32; 4] = [-26.0, 60.0, 26.0, 26.0];
/// Server buttons: 730 + i sorts by type i (picked in the dropdown [`SORT_BUTTON`] opens).
const SORT_PICK: i32 = 730;
/// The sort type `id` picks.
pub fn picked_sort(id: i32) -> Option<usize> {
    usize::try_from(id - SORT_PICK).ok().filter(|i| *i < SORTS.len())
}
/// Right of the crafting result: the window tabs in a row, "Sort:" under them, then the buttons.
pub const SORT_RECT: [f32; 4] = [122.0, 166.0, 34.0, 12.0];
pub const DIRECTION_RECT: [f32; 4] = [157.0, 166.0, 12.0, 12.0];
pub fn window_tab(i: usize) -> [f32; 4] {
    [123.0 + 16.0 * i as f32, 136.0, 14.0, 14.0]
}

/// The three crafting windows' grids from the slots: the one shown in [`CRAFT_GRID`], the others
/// in order in [`STORED_GRIDS`].
pub fn crafting_windows<T: Clone>(items: &[Option<T>], shown: usize) -> Vec<Vec<Option<T>>> {
    let mut stored = items[STORED_GRIDS].chunks(9);
    (0..CRAFTING_WINDOWS).map(|w| if w == shown { items[CRAFT_GRID].to_vec() } else { stored.next().map(<[_]>::to_vec).unwrap_or_else(|| vec![None; 9]) }).collect()
}

/// Lays the windows back into the slots with `shown` in [`CRAFT_GRID`].
pub fn place_crafting_windows<T: Clone>(items: &mut [Option<T>], windows: &[Vec<Option<T>>], shown: usize) {
    let mut at = STORED_GRIDS.start;
    for (w, grid) in windows.iter().enumerate() {
        if w == shown {
            items[CRAFT_GRID].clone_from_slice(grid);
        } else {
            items[at..at + 9].clone_from_slice(grid);
            at += 9;
        }
    }
}

fn nbt_int(nbt: &Compound, key: &str) -> i32 {
    match nbt.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        Some(Tag::Byte(v)) => i32::from(*v),
        _ => 0,
    }
}

thread_local! {
    static SEARCHING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What the grid makes now: the output and what stays behind (`QIOCraftingWindow.updateOutputSlot`).
pub(crate) fn craft_output(host: &dyn Host, level: LevelRef, grid: &[Option<ItemStack>]) -> Option<(ItemStack, Vec<Option<ItemStack>>)> {
    let slots: Vec<Option<ItemStack>> = grid.iter().map(|s| s.as_ref().map(|s| s.with_count(1))).collect();
    if slots.iter().all(Option::is_none) {
        return None;
    }
    let id = mod_api::Identifier::parse("minecraft:crafting").ok()?;
    let found = level.recipe_for(host, &id, &mod_api::RecipeInput::Crafting { width: 3, height: 3, slots }).ok()??;
    Some((found.output, found.remainders))
}

/// After a craft: each grid slot gives one, a remainder takes its place when it emptied, and an
/// emptied slot is refilled from the frequency (`QIOCraftingWindow`'s replenishing). Returns
/// remainders that didn't fit, for the frequency.
pub fn after_craft(grid: &mut [Option<ItemStack>], remainders: &[Option<ItemStack>], mut refill: impl FnMut(&ItemStack) -> bool) -> Vec<ItemStack> {
    let mut spill = Vec::new();
    for (i, slot) in grid.iter_mut().enumerate() {
        let Some(held) = slot.clone() else { continue };
        crate::machine::take(slot, 1);
        let rem = remainders.get(i).cloned().flatten().filter(|r| r.count() > 0);
        if slot.is_none() {
            if let Some(r) = rem {
                *slot = Some(r);
                continue;
            }
            if refill(&held) {
                *slot = Some(held.with_count(1));
            }
        } else if let Some(r) = rem {
            spill.push(r);
        }
    }
    spill
}

fn read_view(nbt: &Compound) -> Vec<Option<(Compound, u32)>> {
    let mut out = vec![None; VIEW];
    if let Some(Tag::List(list)) = nbt.get(&"view".into()) {
        for t in list {
            let Tag::Compound(c) = t else { continue };
            let (Some(Tag::Int(slot)), Some(Tag::Compound(item)), Some(Tag::Int(n))) = (c.get(&"slot".into()), c.get(&"item".into()), c.get(&"count".into())) else { continue };
            if let Some(v) = out.get_mut(*slot as usize) {
                *v = Some((item.clone(), *n as u32));
            }
        }
    }
    out
}

fn view_tag(view: &[Option<(Compound, u32)>]) -> Tag {
    Tag::List(
        view.iter()
            .enumerate()
            .filter_map(|(i, v)| {
                let (item, n) = v.as_ref()?;
                let mut c = Compound::new();
                c.insert("slot".into(), Tag::Int(i as i32));
                c.insert("item".into(), Tag::Compound(item.clone()));
                c.insert("count".into(), Tag::Int(*n as i32));
                Some(Tag::Compound(c))
            })
            .collect(),
    )
}

/// How many of each shown item the player took since the last tick: what was shown less what is
/// still there.
pub fn taken(shown: &[Option<(Compound, u32)>], now: &[Option<(Compound, u32)>]) -> Vec<(Compound, u64)> {
    let mut out = Vec::new();
    for (was, is) in shown.iter().zip(now) {
        let Some((item, n)) = was else { continue };
        let left = match is {
            Some((i, m)) if i == item => *m,
            _ => 0,
        };
        if left < *n {
            out.push((item.clone(), u64::from(n - left)));
        }
    }
    out
}

/// How often a shift-click crafts at most (`QIOCraftingWindow.calculateMaxCraftAmount`): as
/// often as the grid holds ingredients, or, with a single one somewhere, up to a stack of the
/// result, refilled from the frequency (`linked`).
pub fn shift_crafts(grid: &[u32], out: u32, max: u32, linked: bool) -> u32 {
    let least = grid.iter().copied().filter(|n| *n > 0).min().unwrap_or(1);
    match least {
        2.. => least,
        _ if linked => (max / out.max(1)).max(1),
        _ => 1,
    }
}

/// How many of `stack` still fit the player's main inventory and hotbar.
pub fn room_for(host: &dyn Host, player: mod_api::PlayerRef, stack: &ItemStack, max: u32) -> u32 {
    let held: Vec<ItemStack> = player.inventory_slots(host).unwrap_or_default().into_iter().filter(|(i, _)| *i < 36).map(|(_, s)| s).collect();
    let empty = 36 - held.len().min(36) as u32;
    empty * max + held.iter().filter(|s| s.stacks_with(stack)).map(|s| max.saturating_sub(s.count())).sum::<u32>()
}

/// The dashboard's menu: a double click collects nothing from the crafting windows not shown.
struct DashboardSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for DashboardSlots {
    fn menu_slot_pickup(&self, _: &dyn Host, event: &mut mod_api::MenuSlotPickupEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main && STORED_GRIDS.contains(&event.slot) {
            event.may_pickup = false;
        }
    }
}

/// Who shift-clicked the crafting result of the dashboard at (dimension, position), for its
/// next tick.
static SHIFTED: Mutex<BTreeMap<(String, [i32; 3]), u128>> = Mutex::new(BTreeMap::new());

/// The dashboards at these positions got a shift-click that fills the crafting window first,
/// until their next tick; for each, the grid slots already full.
static WINDOW_FIRST: Mutex<BTreeMap<[i32; 3], [bool; 9]>> = Mutex::new(BTreeMap::new());

/// Whether the crafting grid has room for a stack (`insertItem`: onto the same item, else in an
/// empty slot).
fn grid_takes<T>(grid: &[Option<T>], full: &[bool], same: impl Fn(&T) -> bool) -> bool {
    grid.iter().zip(full).any(|(s, full)| s.as_ref().is_none_or(|s| same(s) && !full))
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Dashboard {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    /// `VirtualCraftingOutputSlot.shiftClickSlot`: the game moves the result shown, and the next
    /// tick crafts the rest of the batch. Adapted: a mod's `ItemStack` can't be empty, so this
    /// hook has no way to say it took the whole stack.
    fn menu_quick_move(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuQuickMoveEvent<'_>) -> Flow {
        if event.slot == CRAFT_RESULT
            && let Some(player) = host.players().acting_player()
        {
            SHIFTED.lock().unwrap().insert((host.dimension().to_owned(), event.pos), player.uuid());
        }
        // `QIOItemViewerContainer.quickMoveStack`: into the crafting window before the
        // frequency; `can_place_item` then closes the deposit slot to what the grid takes.
        if event.slot >= event.container_slots && nbt_int(&event.entity.nbt, INTO_WINDOW) != 0 {
            let full = std::array::from_fn(|i| {
                let held = event.entity.items.get(CRAFT_GRID.start + i).and_then(Option::as_ref);
                held.is_some_and(|s| s.count() >= host.max_stack_size(s.item()).unwrap_or(64))
            });
            WINDOW_FIRST.lock().unwrap().insert(event.pos, full);
        }
        Flow::Continue
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn can_place_item(&self, event: &mut mod_api::CanPlaceItemEvent<'_>) -> Option<bool> {
        let slot = event.slot as usize;
        // The crafting window's own output still goes to the frequency.
        let same = |s: &ItemStack| s.stacks_with(event.stack);
        if slot == DEPOSIT
            && let Some(full) = WINDOW_FIRST.lock().unwrap().get(&[event.pos.x, event.pos.y, event.pos.z])
            && let Some(grid) = event.entity.items.get(CRAFT_GRID)
            && !event.entity.items.get(CRAFT_RESULT).is_some_and(|r| r.as_ref().is_some_and(same))
            && grid_takes(grid, full, same)
        {
            return Some(false);
        }
        // With a named frequency the frequency item slot does nothing: a shift-click goes past it
        // into the deposit slot, so into the frequency (`QIOItemViewerContainer.quickMoveStack`).
        Some(slot == DEPOSIT || slot == DASH_FREQ && crate::frequencies::of(&event.entity.nbt).is_none() || CRAFT_GRID.contains(&slot))
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let id = event.context.id;
        if id == crate::qio_scroll::REOPEN {
            crate::machines::open_machine_menu(host, event.context.pos, event.context.player);
            return;
        }
        if id == TARGET_BUTTON || (WINDOW_BUTTON..WINDOW_BUTTON + CRAFTING_WINDOWS as i32).contains(&id) {
            let mut fields = (*event.entity).clone();
            resize(&mut fields, DASH_SLOTS, DASH_DATA);
            match id {
                TARGET_BUTTON => {
                    let now = nbt_int(&fields.nbt, INTO_WINDOW) != 0;
                    fields.nbt.insert(INTO_WINDOW.into(), Tag::Byte(i8::from(!now)));
                }
                _ => {
                    // Another crafting window: its grid comes into the shown slots.
                    let from = (nbt_int(&fields.nbt, "craft_window").max(0) as usize).min(CRAFTING_WINDOWS - 1);
                    let to = (id - WINDOW_BUTTON) as usize;
                    let windows = crafting_windows(&fields.items, from);
                    place_crafting_windows(&mut fields.items, &windows, to);
                    fields.items[CRAFT_RESULT] = None;
                    fields.nbt.remove(&"craft_shown".into());
                    fields.nbt.insert("craft_window".into(), Tag::Int(to as i32));
                    fields.data[DASH_WINDOW] = to as i32;
                }
            }
            *event.entity = fields;
            return;
        }
        let mut fields = (*event.entity).clone();
        resize(&mut fields, DASH_SLOTS, DASH_DATA);
        let Some(next) = crate::qio_scroll::asked(id, fields.data[1].max(1) as usize) else {
            press(event);
            return;
        };
        fields.data[0] = next as i32;
        fields.nbt.insert("row".into(), Tag::Int(next as i32));
        *event.entity = fields;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        resize(&mut fields, DASH_SLOTS, DASH_DATA);
        let freq = freq_in(&*host, &fields.nbt, &fields.items, DASH_FREQ);
        window(&*host, &mut fields, event.pos, DASH_OWN);
        let shown = read_view(&fields.nbt);
        let shifted = SHIFTED.lock().unwrap().remove(&(host.dimension().to_owned(), event.pos));
        WINDOW_FIRST.lock().unwrap().remove(&event.pos);
        let into_window = nbt_int(&fields.nbt, INTO_WINDOW) != 0;
        let Some(freq) = freq else {
            for s in &mut fields.items[FIRST_VIEW..FIRST_VIEW + VIEW] {
                *s = None;
            }
            fields.items[CRAFT_RESULT] = None;
            fields.nbt.insert("view".into(), Tag::List(Vec::new()));
            fields.data[..DASH_OWN].fill(0);
            fields.data[DASH_DESCENDING] = pack_flags(nbt_int(&fields.nbt, "descending") != 0, into_window);
            set_active(host, level, event.pos, false);
            return finish(&before, fields, event);
        };
        // Items taken out of the view leave the frequency.
        let now: Vec<Option<(Compound, u32)>> = fields.items[FIRST_VIEW..FIRST_VIEW + VIEW]
            .iter()
            .map(|s| s.as_ref().and_then(|s| Some((key_of(&*host, s)?, s.count()))))
            .collect();
        for (item, n) in taken(&shown, &now) {
            remove(host, &freq, &item, n);
        }
        // The deposit slot empties into it.
        if let Some(stack) = fields.items[DEPOSIT].clone()
            && let Some(key) = key_of(&*host, &stack)
        {
            let went = add(host, &freq, &key, u64::from(stack.count())) as u32;
            let left = stack.count() - went.min(stack.count());
            fields.items[DEPOSIT] = if left == 0 { None } else { stack_of(&*host, &key, left) };
        }
        // The crafting grid: a taken result uses one of each ingredient.
        let shown_result = match fields.nbt.get(&"craft_shown".into()) {
            Some(Tag::Compound(c)) => Some(c.clone()),
            _ => None,
        };
        let shown_count = match fields.nbt.get(&"craft_count".into()) {
            Some(Tag::Int(n)) => *n as u32,
            _ => 0,
        };
        let result_now = fields.items[CRAFT_RESULT].as_ref().and_then(|s| Some((key_of(&*host, s)?, s.count())));
        if let Some(was) = shown_result
            && !result_now.as_ref().is_some_and(|(k, n)| *k == was && *n >= shown_count)
            && let Some((first, mut remainders)) = craft_output(&*host, level, &fields.items[CRAFT_GRID])
        {
            // Part of a result taken (a double click collecting): the rest isn't lost.
            if let Some((k, n)) = result_now.as_ref().filter(|(k, _)| *k == was) {
                add(host, &freq, k, u64::from(*n));
            }
            let mut grid = fields.items[CRAFT_GRID].to_vec();
            let max = host.max_stack_size(first.item()).unwrap_or(64);
            let counts: Vec<u32> = grid.iter().map(|s| s.as_ref().map_or(0, |s| s.count())).collect();
            let player = shifted.and_then(|u| host.player(u));
            // The craft just taken, then, for a shift-click, the others of its batch
            // (`QIOCraftingWindow.performCraft`), while the result stays the same and fits.
            let mut left = if player.is_some() { shift_crafts(&counts, first.count(), max, true) } else { 1 };
            loop {
                let spill = after_craft(&mut grid, &remainders, |held| key_of(&*host, held).is_some_and(|k| remove(host, &freq, &k, 1) == 1));
                for r in spill {
                    if let Some(k) = key_of(&*host, &r) {
                        add(host, &freq, &k, u64::from(r.count()));
                    }
                }
                left -= 1;
                let Some(player) = player.filter(|_| left > 0) else { break };
                let Some((out, rest)) = craft_output(&*host, level, &grid) else { break };
                if !out.stacks_with(&first) || out.count() != first.count() || room_for(&*host, player, &out, max) < out.count() || player.give_stack(host, out).is_err() {
                    break;
                }
                remainders = rest;
            }
            fields.items[CRAFT_GRID].clone_from_slice(&grid);
        }
        match craft_output(&*host, level, &fields.items[CRAFT_GRID]) {
            Some((out, _)) => {
                fields.nbt.insert("craft_shown".into(), key_of(&*host, &out).map_or(Tag::Compound(Compound::new()), Tag::Compound));
                fields.nbt.insert("craft_count".into(), Tag::Int(out.count() as i32));
                fields.items[CRAFT_RESULT] = Some(out);
            }
            None => {
                fields.nbt.remove(&"craft_shown".into());
                fields.items[CRAFT_RESULT] = None;
            }
        }
        let (all, cap, cap_types) = stored(&*host, &freq);
        let total: u64 = all.iter().map(|(_, n)| n).sum();
        let types = all.len();
        let query = match fields.nbt.get(&"search".into()) {
            Some(Tag::String(q)) => q.to_string_lossy(),
            _ => String::new(),
        };
        let (sort, descending) = ((nbt_int(&fields.nbt, "sort").max(0) as usize).min(SORTS.len() - 1), nbt_int(&fields.nbt, "descending") != 0);
        let search = parse_search(&query);
        let mut rows: Vec<(String, String, u64, Compound)> = all
            .into_iter()
            .filter_map(|(item, n)| {
                let st = ItemStack::from_nbt(&*host, &item)?;
                let id = st.item().id(&*host);
                let name = sort_name(&*host, &item);
                (search.is_empty() || search_matches(&search, &name, &id, &item_tags(&*host, &st))).then_some((name, id, n, item))
            })
            .collect();
        sort_rows(&mut rows, sort, descending);
        let list: Vec<(Compound, u64)> = rows.into_iter().map(|(_, _, n, item)| (item, n)).collect();
        let total_rows = list.len().div_ceil(COLUMNS).max(1);
        let row = clamp_row(saved_row(&fields.nbt), list.len());
        let first = row * COLUMNS;
        let mut view = vec![None; VIEW];
        for (i, (item, n)) in list.iter().skip(first).take(VIEW).enumerate() {
            let max = ItemStack::from_nbt(&*host, item).and_then(|s| host.max_stack_size(s.item())).unwrap_or(64);
            let shown_n = (*n).min(u64::from(max)) as u32;
            fields.items[FIRST_VIEW + i] = stack_of(&*host, item, shown_n);
            view[i] = Some((item.clone(), shown_n));
        }
        for s in &mut fields.items[FIRST_VIEW + list.len().saturating_sub(first).min(VIEW)..FIRST_VIEW + VIEW] {
            *s = None;
        }
        fields.nbt.insert("view".into(), view_tag(&view));
        let [a, b] = split(total);
        let [c, d] = split(cap);
        fields.data[..DASH_SEARCH].copy_from_slice(&[row as i32, total_rows as i32, a, b, c, d, types as i32, cap_types as i32]);
        fields.data[DASH_SEARCH..DASH_OWN].copy_from_slice(&crate::mb_screen::pack_text(&query)[..crate::filters::TEXT_SLOTS]);
        fields.data[DASH_SORT] = sort as i32;
        fields.data[DASH_DESCENDING] = pack_flags(descending, into_window);
        fields.data[DASH_WINDOW] = nbt_int(&fields.nbt, "craft_window").clamp(0, CRAFTING_WINDOWS as i32 - 1);
        set_active(host, level, event.pos, true);
        finish(&before, fields, event);
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        screen_opened();
        let rows = rows_now();
        BLOCK_ROWS.store(rows, Ordering::Relaxed);
        let up = lift(rows);
        Some(Screen { width: WIDTH, height: DASH_H - up, slots: crate::machine::screen_slots(dash_slots(rows)), inventory_y: DASH_INV_Y - up, inventory_x: 8.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if SEARCHING.with(|s| s.replace(false)) {
            crate::text_input::set_focus(DASHBOARD, false);
            crate::text_input::set_prefix(DASHBOARD, "");
        }
        if let Some(b) = window_of(DASHBOARD).click(event.at, event.right, event.data.get(DASH_OWN..).unwrap_or_default()) {
            return Some(b);
        }
        if crate::mb_screen::inside(event.at, SEARCH_FIELD) {
            SEARCHING.with(|s| s.set(true));
            focus_search(DASHBOARD);
            return Some(crate::sides::button::NOTHING);
        }
        let rows = BLOCK_ROWS.load(Ordering::Relaxed);
        controls_click(host, event.at, rows).or_else(|| crate::qio_scroll::click(host, event.at, rows))
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() >= DASH_DATA {
            window_of(DASHBOARD).tooltip(host, event.at, &d[DASH_OWN..], event.lines);
            auto_focus_tooltip(host, event.at, event.lines);
            let (descending, into_window) = flags(d[DASH_DESCENDING]);
            target_tooltip(host, event.at, into_window, event.lines);
            crate::qio_scroll::tooltip(host, event.at, BLOCK_ROWS.load(Ordering::Relaxed), event.lines);
            let at = [event.at[0], event.at[1] + lift(BLOCK_ROWS.load(Ordering::Relaxed))];
            sort_and_window_tooltip(host, at, d[DASH_SORT], descending, event.lines);
        }
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DASH_DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let rows = BLOCK_ROWS.load(Ordering::Relaxed);
        let slots = dash_slots(rows);
        // What lies under the item list is placed for five rows, then moved up as one.
        let low = [ox, oy - lift(rows)];
        crate::gui::background(
            &mut *event.draw,
            event.origin,
            [WIDTH, DASH_H - lift(rows)],
            &slots,
            |i| if i == CRAFT_RESULT { crate::gui::SlotKind::Output } else { crate::gui::SlotKind::Extra },
            [8.0, DASH_INV_Y - lift(rows)],
        );
        let draw = &mut *event.draw;
        // The search field (`GuiQIOItemViewer`), then the crafting arrow.
        let pos: [i32; 3] = std::array::from_fn(|i| (d[DASH_OWN + 2 * i] << 16) | (d[DASH_OWN + 2 * i + 1] & 0xFFFF));
        crate::text_input::attach(DASHBOARD, pos, 2 * crate::filters::TEXT_SLOTS, crate::frequencies::valid_char);
        if pos != [0; 3] {
            send_sort(host, DASHBOARD, pos);
        }
        target_tab(draw, event.origin, flags(d[DASH_DESCENDING]).1);
        if let Some(focus) = opening(host) {
            SEARCHING.with(|s| s.set(focus));
            if focus {
                focus_search(DASHBOARD);
            }
        }
        auto_focus_tab(host, draw, event.origin);
        let f = [ox + SEARCH_FIELD[0], oy + SEARCH_FIELD[1], SEARCH_FIELD[2], SEARCH_FIELD[3]];
        let searching = SEARCHING.with(std::cell::Cell::get);
        draw.fill(f, if searching { 0xFF_FF_FF_FF } else { 0xFF_A0_A0_A0 });
        draw.fill([f[0] + 1.0, f[1] + 1.0, f[2] - 2.0, f[3] - 2.0], 0xFF_00_00_00);
        let saved = crate::mb_screen::unpack_text(&d[DASH_SEARCH..DASH_OWN]);
        let text = if searching {
            crate::text_input::shown(DASHBOARD).0
        } else if saved.is_empty() {
            host.translate("qio.mekanism.list_search").unwrap_or_else(|| "Search:".into())
        } else {
            saved
        };
        crate::text_input::draw_text(draw, &text, searching, f, [3.0, 3.0], 0.65, 0xFF_E0_E0_E0);
        crate::gui::progress(draw, [ox + 66.0, low[1] + 154.0], 0.0);
        crate::qio_scroll::draw(host, draw, event.origin, DASHBOARD, d[0], d[1], rows);
        let items = host.translate("qio.mekanism.items").unwrap_or_else(|| "Items".into());
        let types = host.translate("qio.mekanism.types").unwrap_or_else(|| "Types".into());
        draw.text_scaled(&format!("{items}: {} / {}", join(d, 2), join(d, 4)), [ox + 8.0, low[1] + 116.0], 0xFF_40_40_40, false, 0.7);
        draw.text_scaled(&format!("{types}: {} / {}", d[6], d[7]), [ox + 8.0, low[1] + 124.0], 0xFF_40_40_40, false, 0.7);
        dashboard_labels(host, draw, low);
        draw_sort_and_windows(host, draw, low, d[DASH_SORT], flags(d[DASH_DESCENDING]).0, d[DASH_WINDOW]);
        window_of(DASHBOARD).draw(host, draw, event.origin, &d[DASH_OWN..]);
    }
}

/// Both dashboards' labels. Their title row holds the frequency slot, the search field and the
/// deposit controls, so there is no room for `renderTitleText`; the inventory label sits between the crafting grid and the
/// inventory (Mekanism's `imageHeight - 93` would cut the grid's last row here).
pub fn dashboard_labels(host: &dyn mod_api::ClientHost, draw: &mut dyn mod_api::DrawContext, origin: [f32; 2]) {
    let label = host.translate("container.inventory").unwrap_or_else(|| "Inventory".into());
    // The grid's frames end at 189 and the inventory's begin at 197.
    crate::gui::inventory_label(draw, origin, &label, [8.0, DASH_INV_Y - 8.0]);
}

/// The dashboards' auto focus tab (`GuiToggleClientConfigTab` at y 6, on the right).
const AUTO_FOCUS_TAB: [f32; 4] = [WIDTH, 6.0, 26.0, 18.0];
/// A dashboard was opened (or resized) and not drawn since.
static OPENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// The sort type dropdown is open (`GuiDropdown.isOpen`).
    static DROPDOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn auto_focus(host: &dyn Host) -> bool {
    host.setting(crate::MOD_ID, crate::settings::QIO_AUTO_FOCUS).is_none_or(|v| v != "false")
}

/// A dashboard's screen is made.
pub fn screen_opened() {
    OPENING.store(true, Ordering::Relaxed);
    SORT_CHANGED.store(true, Ordering::Relaxed);
}

/// The player's sorting is to be sent: a dashboard was opened, or the sorting changed.
static SORT_CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The player's sort type and direction (`MekanismConfig.client.qioItemViewerSortType`,
/// `qioItemViewerSortDirection`).
fn own_sort(host: &dyn mod_api::ClientHost) -> (usize, bool) {
    let sort = host.setting_choice(crate::settings::QIO_SORT).unwrap_or(0) as usize;
    (sort.min(SORTS.len() - 1), crate::settings::client_bool(host, crate::settings::QIO_DESCENDING, false))
}

/// Sends the player's sorting for the open dashboard when it is due.
pub fn send_sort(host: &dyn mod_api::ClientHost, menu: &'static str, pos: [i32; 3]) {
    if SORT_CHANGED.swap(false, Ordering::Relaxed) {
        let (sort, descending) = own_sort(host);
        crate::text_input::send(menu, pos, sort_text(sort, descending));
    }
}

/// The block's NBT: shift-clicks fill the crafting window before the frequency. Absent, the
/// frequency comes first (`TileEntityQIODashboard.DEFAULT_INSERT_INTO_FREQUENCY`).
const INTO_WINDOW: &str = "insert_into_window";

fn pack_flags(descending: bool, into_window: bool) -> i32 {
    i32::from(descending) | i32::from(into_window) << 1
}

fn flags(d: i32) -> (bool, bool) {
    (d & 1 != 0, d & 2 != 0)
}

/// `GuiTargetDirectionTab`, at the left.
pub fn target_tab(draw: &mut dyn mod_api::DrawContext, origin: [f32; 2], into_window: bool) {
    let [x, y, w, h] = TARGET_TAB;
    let r = [origin[0] + x, origin[1] + y, w, h];
    crate::mb_screen::panel(draw, r);
    let sprite = if into_window { "mekanism:button/crafting_in" } else { "mekanism:button/crafting_out" };
    if !draw.sprite(sprite, [0.0, 0.0, 18.0, 18.0], [r[0] + 4.0, r[1] + 4.0, 18.0, 18.0], None) {
        draw.text(if into_window { ">" } else { "<" }, [r[0] + 10.0, r[1] + 9.0], 0xFF_40_40_40, false);
    }
}

/// The tab's tooltip says what a click on it will do.
pub fn target_tooltip(host: &dyn mod_api::ClientHost, at: [f32; 2], into_window: bool, lines: &mut Vec<String>) {
    if crate::mb_screen::inside(at, TARGET_TAB) {
        let key = if into_window { "qio.mekanism.transfer.to_frequency" } else { "qio.mekanism.transfer.to_window" };
        lines.push(crate::mb_screen::tr(host, key, &[]));
    }
}

/// On a dashboard's first draw: whether its search field takes the typing (`setInitialFocus`).
pub fn opening(host: &dyn mod_api::ClientHost) -> Option<bool> {
    if !OPENING.swap(false, Ordering::Relaxed) {
        return None;
    }
    DROPDOWN.set(false);
    Some(auto_focus(host))
}

/// Gives the typing to `menu`'s search field.
pub fn focus_search(menu: &'static str) {
    crate::text_input::set_prefix(menu, SEARCH_PREFIX);
    crate::text_input::set_rules(menu, 2 * crate::filters::TEXT_SLOTS, crate::frequencies::valid_char);
    crate::text_input::set_focus(menu, true);
}

pub fn auto_focus_tab(host: &dyn mod_api::ClientHost, draw: &mut dyn mod_api::DrawContext, origin: [f32; 2]) {
    let [x, y, w, h] = AUTO_FOCUS_TAB;
    let r = [origin[0] + x, origin[1] + y, w, h];
    crate::mb_screen::panel(draw, r);
    let on = auto_focus(host);
    let sprite = if on { "mekanism:button/searchbar_autofocus_on" } else { "mekanism:button/searchbar_autofocus_off" };
    if !crate::gui::whole(draw, sprite, [r[0] + 7.0, r[1] + 3.0, 12.0, 12.0], None) {
        draw.text("S", [r[0] + 10.0, r[1] + 5.0], if on { 0xFF_20_80_20 } else { 0xFF_40_40_40 }, false);
    }
}

/// The tab's tooltip says what a click on it will do, as `GuiQIOItemViewer` has it.
pub fn auto_focus_tooltip(host: &dyn mod_api::ClientHost, at: [f32; 2], lines: &mut Vec<String>) {
    if crate::mb_screen::inside(at, AUTO_FOCUS_TAB) {
        let key = if auto_focus(host) { "qio.mekanism.search.focus.manual" } else { "qio.mekanism.search.focus.auto" };
        lines.push(crate::mb_screen::tr(host, key, &[]));
    }
}

/// The open dropdown's option `i`: above its button, clear of the inventory's slots (Mekanism
/// opens it downward, over them).
fn sort_option(i: usize) -> [f32; 4] {
    let [x, y, w, _] = SORT_RECT;
    [x, y - 8.0 * (SORTS.len() - i) as f32, w, 8.0]
}

/// What a click at `at` does with the dropdown `open`: the server button, and whether it is open
/// after (`GuiDropdown.onClick`: an option or anywhere else closes it).
fn dropdown_click(at: [f32; 2], open: bool) -> (Option<i32>, bool) {
    if open && let Some(i) = (0..SORTS.len()).find(|&i| crate::mb_screen::inside(at, sort_option(i))) {
        return (Some(SORT_PICK + i as i32), false);
    }
    match sort_and_window_click(at) {
        Some(SORT_BUTTON) => (Some(crate::sides::button::NOTHING), !open),
        other => (other, false),
    }
}

/// A click on the controls both dashboards share: the auto focus tab, the sort type dropdown and
/// direction, the crafting window tabs. The dropdown and the direction beep on
/// (`playDownSound`: `BEEP_ON` whichever way they go).
pub fn controls_click(host: &dyn mod_api::ClientHost, at: [f32; 2], rows: usize) -> Option<i32> {
    if crate::mb_screen::inside(at, AUTO_FOCUS_TAB) {
        host.set_setting(crate::MOD_ID, crate::settings::QIO_AUTO_FOCUS, if auto_focus(host) { "false" } else { "true" });
        return Some(crate::sides::button::NOTHING);
    }
    if crate::mb_screen::inside(at, TARGET_TAB) {
        return Some(TARGET_BUTTON);
    }
    let was = DROPDOWN.get();
    let (button, open) = dropdown_click([at[0], at[1] + lift(rows)], was);
    DROPDOWN.set(open);
    if open != was && button.is_some() || button == Some(DIRECTION_BUTTON) {
        crate::gui::beep(host, true);
    }
    // The sorting is the player's own setting (`QIOItemViewerContainer.setSortType`,
    // `setSortDirection`); the next draw sends it.
    if let Some(sort) = button.and_then(picked_sort) {
        host.set_setting(crate::MOD_ID, crate::settings::QIO_SORT, &sort.to_string());
    } else if button == Some(DIRECTION_BUTTON) {
        crate::settings::toggle_client(host, crate::settings::QIO_DESCENDING, false);
    } else {
        return button;
    }
    SORT_CHANGED.store(true, Ordering::Relaxed);
    Some(crate::sides::button::NOTHING)
}

/// A click on the sort buttons or a crafting window tab (both dashboards).
pub fn sort_and_window_click(at: [f32; 2]) -> Option<i32> {
    if crate::mb_screen::inside(at, SORT_RECT) {
        return Some(SORT_BUTTON);
    }
    if crate::mb_screen::inside(at, DIRECTION_RECT) {
        return Some(DIRECTION_BUTTON);
    }
    (0..CRAFTING_WINDOWS).find(|&i| crate::mb_screen::inside(at, window_tab(i))).map(|i| WINDOW_BUTTON + i as i32)
}

/// The sort buttons' and tabs' tooltips: the sort type's description, the direction's.
pub fn sort_and_window_tooltip(host: &dyn mod_api::ClientHost, at: [f32; 2], sort: i32, descending: bool, lines: &mut Vec<String>) {
    let tr = |k: &str| host.translate(k).unwrap_or_else(|| k.to_owned());
    if DROPDOWN.get() && let Some(i) = (0..SORTS.len()).find(|&i| crate::mb_screen::inside(at, sort_option(i))) {
        lines.push(tr(SORTS[i].1));
    } else if crate::mb_screen::inside(at, SORT_RECT) {
        lines.push(tr(SORTS[(sort.max(0) as usize).min(SORTS.len() - 1)].1));
    } else if crate::mb_screen::inside(at, DIRECTION_RECT) {
        lines.push(tr(if descending { "qio.mekanism.sort_descending_desc" } else { "qio.mekanism.sort_ascending_desc" }));
    } else if let Some(i) = (0..CRAFTING_WINDOWS).find(|&i| crate::mb_screen::inside(at, window_tab(i))) {
        lines.push(tr("gui.mekanism.crafting.window").replace("%1$s", &(i + 1).to_string()));
    }
}

/// "Sort:", the sort type and direction buttons, and the crafting window tabs (the shown one
/// lit), as `GuiQIOItemViewer` lays them out under the item list.
pub fn draw_sort_and_windows(host: &dyn mod_api::ClientHost, draw: &mut dyn mod_api::DrawContext, origin: [f32; 2], sort: i32, descending: bool, window: i32) {
    let [ox, oy] = origin;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str| host.translate(k).unwrap_or_else(|| k.to_owned());
    let label = tr("qio.mekanism.list_sort");
    draw.text_scaled(&label, [ox + SORT_RECT[0], oy + SORT_RECT[1] - 8.0], 0xFF_40_40_40, false, 0.7);
    let r = at(SORT_RECT);
    crate::gui::button_frame(draw, r, true);
    let name = tr(SORTS[(sort.max(0) as usize).min(SORTS.len() - 1)].0);
    let nw = draw.text_width(&name) * 0.7;
    draw.text_scaled(&name, [r[0] + (r[2] - nw) / 2.0, r[1] + 3.0], 0xFF_FF_FF_FF, true, 0.7);
    let r = at(DIRECTION_RECT);
    crate::gui::button_frame(draw, r, true);
    let arrow = if descending { "mekanism:button/arrow_down" } else { "mekanism:button/arrow_up" };
    if !draw.sprite(arrow, [0.0, 0.0, 6.0, 6.0], [r[0] + 3.0, r[1] + 3.0, 6.0, 6.0], None) {
        draw.text(if descending { "v" } else { "^" }, [r[0] + 3.0, r[1] + 2.0], 0xFF_FF_FF_FF, true);
    }
    for i in 0..CRAFTING_WINDOWS {
        let r = at(window_tab(i));
        crate::gui::button_frame(draw, r, i as i32 != window);
        let n = (i + 1).to_string();
        draw.text(&n, [r[0] + 4.0, r[1] + 3.0], if i as i32 == window { 0xFF_FF_FF_A0 } else { 0xFF_FF_FF_FF }, true);
    }
    if DROPDOWN.get() {
        for (i, (name, _)) in SORTS.iter().enumerate() {
            let r = at(sort_option(i));
            draw.fill(r, if i as i32 == sort { 0xFF_5A_5A_5A } else { 0xFF_20_20_20 });
            draw.text_scaled(&tr(name), [r[0] + 2.0, r[1] + 1.0], 0xFF_FF_FF_FF, false, 0.7);
        }
    }
}

fn dash_slots(rows: usize) -> Vec<Option<[f32; 2]>> {
    let up = lift(rows);
    let mut s = vec![Some([8.0, 4.0]), Some([152.0, 118.0 - up])];
    s.extend(view_slots(rows));
    s.extend(grid(8.0, 136.0 - up, 3, 9));
    s.push(Some([100.0, 154.0 - up]));
    s.extend(std::iter::repeat_n(Some([-10_000.0, -10_000.0]), STORED_GRIDS.len()));
    s
}

// ------------------------------------------------------------------ importer and exporter

const IO_FREQ: usize = 0;
const IO_FILTERS: std::ops::Range<usize> = 1..1 + FILTERS;
/// Speed upgrades (`AttributeUpgradeSupport.QIO_FILTER_HANDLER`).
const IO_UPGRADE: usize = 1 + FILTERS;
/// The upgrade output; the input is [`IO_UPGRADE`].
const IO_UPGRADES: [usize; 2] = [IO_UPGRADE, IO_UPGRADE + 1];
pub(crate) const IO_SLOTS: usize = IO_UPGRADE + 2;
/// Menu data: the frequency window's, then "without filter", then the filters', then the
/// redstone control, then the exporter's round robin.
const IO_WITHOUT: usize = crate::frequencies::WINDOW_DATA;
const IO_FILTER_DATA: usize = IO_WITHOUT + 1;
const IO_REDSTONE: usize = IO_FILTER_DATA + crate::filters::data_len(FILTERS);
const IO_RR: usize = IO_REDSTONE + 1;
pub(crate) const IO_DATA: usize = IO_RR + 1;
/// Menu buttons: filter modes, "without filter", and the window's nothing.
const IO_MODE: i32 = 500;
const IO_WITHOUT_BUTTON: i32 = 520;
const IO_RR_BUTTON: i32 = 521;
const IO_TOGGLE: [f32; 4] = [8.0, 16.0, 160.0, 11.0];
/// The exporter's round robin switch (`GuiQIOExporter`'s second `GuiScreenSwitch`), under the
/// filters, left of the upgrade slot.
const IO_RR_TOGGLE: [f32; 4] = [36.0, 54.0, 110.0, 11.0];

/// The exporter's round robin: on, and the transporter target it sent to last
/// (`roundRobin`, `rrTarget`).
fn read_rr(nbt: &Compound) -> (bool, Option<([i32; 3], mod_api::Direction)>) {
    let on = matches!(nbt.get(&"round_robin".into()), Some(Tag::Byte(1)));
    let target = match nbt.get(&"rr_target".into()) {
        Some(Tag::IntArray(t)) => match t[..] {
            [x, y, z, f] => mod_api::Direction::ALL.get(f as usize).map(|d| ([x, y, z], *d)),
            _ => None,
        },
        _ => None,
    };
    (on, target)
}

fn write_rr_target(nbt: &mut Compound, target: Option<([i32; 3], mod_api::Direction)>) {
    match target {
        Some((p, d)) => {
            let f = mod_api::Direction::ALL.iter().position(|x| *x == d).unwrap_or(0) as i32;
            nbt.insert("rr_target".into(), Tag::IntArray(vec![p[0], p[1], p[2], f]));
        }
        None => {
            nbt.remove(&"rr_target".into());
        }
    }
}

fn io_window(id: &'static str) -> crate::filters::Window {
    crate::filters::Window { menu: id, rows: FILTERS, requires: false, flag: ("", ""), extra: 0.0, width: 176.0, mode_button: IO_MODE, requires_button: IO_MODE + 10, nothing: crate::sides::button::NOTHING }
}

/// `getUpgradeEffect`: 64 items and 1 type, plus half that per speed upgrade.
pub fn transit(speed: u32) -> (u32, u32) {
    let effect = |base: f32| (base + base * speed as f32 / 2.0).round() as u32;
    (effect(TRANSIT as f32), effect(1.0))
}

/// The importer's or exporter's enabled filters.
struct IoFilters {
    filters: Vec<(crate::filters::Filter, Option<String>)>,
    without: bool,
}

impl IoFilters {
    fn read(host: &dyn Host, nbt: &Compound, items: &[Option<ItemStack>], without_default: bool) -> Self {
        let config = crate::filters::read(nbt, FILTERS);
        let mut filters = Vec::new();
        for (i, f) in config.into_iter().enumerate() {
            match f.mode {
                crate::filters::Mode::Item => {
                    let slot = items.get(IO_FILTERS.start + i).and_then(Option::as_ref).map(|st| st.item().id(host));
                    if let Some(id) = crate::filters::item_of(&f, slot) {
                        filters.push((f, Some(id)));
                    }
                }
                _ if f.text.is_empty() => {}
                _ => filters.push((f, None)),
            }
        }
        let without = match nbt.get(&"without_filter".into()) {
            Some(Tag::Byte(b)) => *b != 0,
            _ => without_default,
        };
        IoFilters { filters, without }
    }

    /// Whether a stack passes (`QIOFilter.canFilter`, or "without filter" when there are none).
    fn passes(&self, host: &dyn Host, stack: &ItemStack) -> bool {
        if self.filters.is_empty() {
            return self.without;
        }
        let id = stack.item().id(host);
        let needs_tags = self.filters.iter().any(|(f, _)| f.mode == crate::filters::Mode::Tag);
        let tags = if needs_tags { item_tags(host, stack) } else { Vec::new() };
        self.filters.iter().any(|(f, item)| crate::filters::matches(f, item.as_deref(), &id, &tags))
    }
}

/// `tryImport`: up to `types` types, `count` items in all, from the last slot back.
fn import(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], freq: &str, filters: &IoFilters, (count, types): (u32, u32)) {
    let facing = crate::sides::facing(&*host, level, pos);
    let behind = crate::transfer::offset(pos, facing.opposite());
    let Some(cap) = level.capability(host, &mod_api::ITEMS, behind, Some(facing)) else { return };
    let mut left = count;
    let mut moved: Vec<Compound> = Vec::new();
    for slot in (0..cap.size(host)).rev() {
        if left == 0 {
            return;
        }
        let Some(resource) = cap.resource(host, slot) else { continue };
        if cap.amount(host, slot) == 0 {
            continue;
        }
        let Some(stack) = resource.to_stack(1) else { continue };
        if !filters.passes(&*host, &stack) {
            continue;
        }
        let Some(key) = key_of(&*host, &stack) else { continue };
        if !moved.contains(&key) && moved.len() as u32 >= types {
            continue;
        }
        let r = resource.clone();
        let can: Result<(), u32> = host.transaction(|h, tx| Err(cap.extract(h, tx, slot, &r, left)));
        let can = can.err().unwrap_or(0);
        if can == 0 {
            continue;
        }
        let went = add(host, freq, &key, u64::from(can)) as u32;
        if went > 0 {
            let _: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, slot, &resource, went)));
            left -= went.min(left);
            if !moved.contains(&key) {
                moved.push(key);
            }
        }
    }
}

/// `tryEject`: up to `types` types, `count` items in all, of what the filters pass. Into a
/// transporter it sends as the transporter's own outputters do, round robin over its
/// destinations when `rr` is given (`recalculateRRPath`, the target kept in it).
fn export(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], freq: &str, filters: &IoFilters, (count, types): (u32, u32), mut rr: Option<&mut Option<([i32; 3], mod_api::Direction)>>) {
    if filters.filters.is_empty() && !filters.without {
        return;
    }
    let facing = crate::sides::facing(&*host, level, pos);
    let behind = crate::transfer::offset(pos, facing.opposite());
    let transporter = crate::transporters::is_transporter(&*host, level, behind);
    let Some(cap) = level.capability(host, &mod_api::ITEMS, behind, Some(facing)) else { return };
    let (all, _, _) = stored(&*host, freq);
    let (mut left, mut kinds) = (count, 0);
    for (key, n) in all {
        if left == 0 || kinds >= types {
            return;
        }
        let Some(stack) = stack_of(&*host, &key, 1) else { continue };
        if !filters.passes(&*host, &stack) {
            continue;
        }
        let resource = ItemResource::of(&stack);
        let want = n.min(u64::from(left)) as u32;
        if transporter {
            // Taken first, and what no destination wanted goes back to the frequency.
            let took = remove(host, freq, &key, u64::from(want)) as u32;
            if took == 0 {
                continue;
            }
            let sent = crate::transporters::insert_with(host, level, behind, facing, &resource, took, None, 1, rr.as_deref_mut());
            if sent < took {
                add(host, freq, &key, u64::from(took - sent));
            }
            if sent > 0 {
                left -= sent.min(left);
                kinds += 1;
            }
            continue;
        }
        let r = resource.clone();
        let fits: Result<(), u32> = host.transaction(|h, tx| Err(cap.insert_any(h, tx, &r, want)));
        let fits = fits.err().unwrap_or(0).min(want);
        if fits == 0 {
            continue;
        }
        let took = remove(host, freq, &key, u64::from(fits)) as u32;
        if took > 0 {
            let _: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert_any(h, tx, &resource, took)));
            left -= took.min(left);
            kinds += 1;
        }
    }
}

struct Mover {
    export: bool,
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for Mover {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        crate::frequencies::own(host, event);
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Mover {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        resize(&mut fields, IO_SLOTS, IO_DATA);
        let freq = freq_in(&*host, &fields.nbt, &fields.items, IO_FREQ);
        window(&*host, &mut fields, event.pos, 0);
        set_active(host, level, event.pos, freq.is_some());
        // Importers take everything without a filter by default, exporters nothing.
        let filters = IoFilters::read(&*host, &fields.nbt, &fields.items, !self.export);
        let speed = crate::upgrade_install::tick(&*host, "qio_importer", &mut fields.items, IO_UPGRADES, &mut fields.nbt).upgrades().speed;
        crate::upgrade_install::send(host, event.pos, &mut fields.nbt);
        let mut config = crate::filters::read(&fields.nbt, FILTERS);
        if crate::filters::settle(&mut config, |i| fields.items[IO_FILTERS.start + i].is_none()) {
            crate::filters::write(&mut fields.nbt, &config);
        }
        let ids: Vec<String> = IO_FILTERS
            .zip(&config)
            .map(|(i, f)| crate::filters::item_of(f, fields.items[i].as_ref().map(|st| st.item().id(&*host))).unwrap_or_default())
            .collect();
        fields.data[IO_WITHOUT] = i32::from(filters.without);
        fields.data[IO_FILTER_DATA..IO_REDSTONE].copy_from_slice(&crate::filters::menu_data(&config, &ids));
        // `frequency != null && canFunction()`: else the delay waits too.
        let can_function = crate::redstone::check(&*host, level, event.pos, &mut fields.nbt);
        fields.data[IO_REDSTONE] = crate::redstone::data(&fields.nbt);
        if let Some(freq) = freq.as_ref().filter(|_| can_function) {
            let delay = match fields.nbt.get(&"delay".into()) {
                Some(Tag::Int(d)) => *d,
                _ => 0,
            };
            let delay = if delay > 0 {
                delay - 1
            } else {
                let amounts = transit(speed);
                if self.export {
                    let (on, mut target) = read_rr(&fields.nbt);
                    export(host, level, event.pos, freq, &filters, amounts, on.then_some(&mut target));
                    write_rr_target(&mut fields.nbt, target);
                } else {
                    import(host, level, event.pos, freq, &filters, amounts)
                }
                DELAY
            };
            fields.nbt.insert("delay".into(), Tag::Int(delay));
        }
        fields.data[IO_RR] = i32::from(read_rr(&fields.nbt).0);
        finish(&before, fields, event);
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen { width: 176.0, height: 166.0, slots: crate::machine::screen_slots(io_slots()), inventory_y: 84.0, inventory_x: 8.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let d = event.data;
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &io_slots(), |_| crate::gui::SlotKind::Extra, [8.0, 84.0]);
        let id = if self.export { EXPORTER } else { IMPORTER };
        // `GuiQIOFilterHandler`: the title at y 6. Adapted: Mekanism's 236 wide panel has its
        // inventory and the label 30 further right; this one is 176 wide, so both start at 8.
        let tr = |k: &str| host.translate(k).unwrap_or_else(|| k.to_owned());
        let title = tr(if self.export { "block.mekanism.qio_exporter" } else { "block.mekanism.qio_importer" });
        crate::gui::title(&mut *event.draw, event.origin, &title, [0.0, 176.0], 6.0);
        crate::gui::inventory_label(&mut *event.draw, event.origin, &tr("container.inventory"), [8.0, 72.0]);
        if d.len() >= IO_DATA {
            let pos: [i32; 3] = std::array::from_fn(|i| (d[2 * i] << 16) | (d[2 * i + 1] & 0xFFFF));
            io_window(id).draw(host, &mut *event.draw, event.origin, &d[IO_FILTER_DATA..], pos);
            // "Import / Export Without Filter" (`GuiQIOImporter`'s toggle).
            let key = if self.export { "qio.mekanism.export_without_filter" } else { "qio.mekanism.import_without_filter" };
            let label = host.translate(key).unwrap_or_else(|| key.to_owned());
            let on = d[IO_WITHOUT] != 0;
            let state = host.translate(if on { "boolean.mekanism.on" } else { "boolean.mekanism.off" }).unwrap_or_default();
            let r = [ox + IO_TOGGLE[0], oy + IO_TOGGLE[1], IO_TOGGLE[2], IO_TOGGLE[3]];
            crate::mb_screen::button(&mut *event.draw, r, &format!("{label} {state}"), true, if on { 0xFF_00_70_00 } else { 0xFF_60_60_60 });
            if self.export {
                let label = host.translate("qio.mekanism.exporter.round_robin").unwrap_or_default();
                let on = d[IO_RR] != 0;
                let state = host.translate(if on { "boolean.mekanism.on" } else { "boolean.mekanism.off" }).unwrap_or_default();
                let r = [ox + IO_RR_TOGGLE[0], oy + IO_RR_TOGGLE[1], IO_RR_TOGGLE[2], IO_RR_TOGGLE[3]];
                crate::mb_screen::button(&mut *event.draw, r, &format!("{label} {state}"), true, if on { 0xFF_00_70_00 } else { 0xFF_60_60_60 });
            }
        }
        window_of(id).draw(host, &mut *event.draw, event.origin, event.data);
        if let Some(&v) = d.get(IO_REDSTONE) {
            crate::redstone::draw_tab(&mut *event.draw, event.origin, 176.0, crate::redstone::shown(v));
        }
        crate::machine_screen::draw_tab(io_spec(self.export), &mut *event.draw, event.origin);
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        let id = if self.export { EXPORTER } else { IMPORTER };
        // `GuiScreenSwitch`: beeps off when it was on.
        let beep = |slot: usize| crate::gui::beep(host, event.data.get(slot).is_none_or(|v| *v == 0));
        if let Some(b) = crate::machine_screen::click(&io_spec(self.export), event.at, event.right) {
            return Some(b);
        }
        if let Some(b) = io_window(id).click(event.data.get(IO_FILTER_DATA..).unwrap_or_default(), event.at, None) {
            return Some(b);
        }
        if crate::mb_screen::inside(event.at, IO_TOGGLE) {
            beep(IO_WITHOUT);
            return Some(IO_WITHOUT_BUTTON);
        }
        if self.export && crate::mb_screen::inside(event.at, IO_RR_TOGGLE) {
            beep(IO_RR);
            return Some(IO_RR_BUTTON);
        }
        window_of(id).click(event.at, event.right, event.data)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let id = if self.export { EXPORTER } else { IMPORTER };
        if self.export && crate::mb_screen::inside(event.at, IO_RR_TOGGLE) {
            event.lines.push(host.translate("qio.mekanism.exporter.round_robin.description").unwrap_or_default());
        }
        window_of(id).tooltip(host, event.at, event.data, event.lines);
        io_window(id).tooltip(host, event.data.get(IO_FILTER_DATA..).unwrap_or_default(), event.at, event.lines);
        if let Some(&v) = event.data.get(IO_REDSTONE) {
            event.lines.extend(crate::machine_screen::tooltip(host, &io_spec(self.export), 0, 0, 0, event.at, crate::redstone::shown(v)));
        }
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let id = event.context.id;
        let mut fields = (*event.entity).clone();
        if crate::redstone::press(&mut fields.nbt, id) || crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, IO_UPGRADES, event.context) {
            *event.entity = fields;
            return;
        }
        if id == IO_WITHOUT_BUTTON {
            let mut fields = (*event.entity).clone();
            let now = match fields.nbt.get(&"without_filter".into()) {
                Some(Tag::Byte(b)) => *b != 0,
                _ => !self.export,
            };
            fields.nbt.insert("without_filter".into(), Tag::Byte(i8::from(!now)));
            *event.entity = fields;
            return;
        }
        if id == IO_RR_BUTTON && self.export {
            // `toggleRoundRobin`: the stored target goes.
            let mut fields = (*event.entity).clone();
            let on = read_rr(&fields.nbt).0;
            fields.nbt.insert("round_robin".into(), Tag::Byte(i8::from(!on)));
            write_rr_target(&mut fields.nbt, None);
            *event.entity = fields;
            return;
        }
        if (IO_MODE..IO_MODE + FILTERS as i32).contains(&id) {
            let mut fields = (*event.entity).clone();
            let n = (id - IO_MODE) as usize;
            let mut config = crate::filters::read(&fields.nbt, FILTERS);
            config[n].mode = config[n].mode.next();
            // A new tag or mod id filter starts from the item in its slot.
            let item = fields.items.get(IO_FILTERS.start + n).cloned().flatten();
            config[n].text = crate::filters::default_text(&*host, item.as_ref(), config[n].mode);
            crate::filters::write(&mut fields.nbt, &config);
            *event.entity = fields;
            return;
        }
        press(event);
    }
}

fn io_slots() -> Vec<Option<[f32; 2]>> {
    // The filters over the inventory's nine columns, the frequency item's slot under them.
    let mut s = vec![Some([8.0, 52.0])];
    s.extend((0..FILTERS).map(|i| Some([8.0 + 18.0 * i as f32, 30.0])));
    // The speed upgrades live in the upgrade window: their real slots sit off the screen.
    s.extend([Some([-10_000.0, -10_000.0]); 2]);
    s
}

fn io_spec(export: bool) -> crate::machine_screen::Spec {
    crate::machine_screen::Spec::with(if export { "qio_exporter" } else { "qio_importer" }, 0, IO_UPGRADES, false)
}

/// Only speed upgrades go in an importer's or exporter's upgrade input.
struct IoSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for IoSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, "qio_importer", IO_UPGRADES, event);
    }
}

// ------------------------------------------------------------------ redstone adapter

const RA_FREQ: usize = 0;
/// Where the target was a real item: kept so the menu's slots keep their places, empty and off
/// the screen. The target is a ghost (`TileEntityQIORedstoneAdapter.itemType`), saved under
/// [`RA_ITEM`].
const TARGET: usize = 1;
pub const RA_ITEM: &str = "item_type";
/// Buttons: the ghost slot takes the type of the held item, or is cleared (shift, nothing held).
const RA_SET: i32 = 750;
const RA_CLEAR: i32 = 751;
/// The ghost slot's frame (`GuiSlot` at 7, 30).
const RA_GHOST: [f32; 4] = [7.0, 30.0, 18.0, 18.0];

/// The type the adapter watches, as a single item.
fn watched(host: &dyn Host, nbt: &Compound) -> Option<ItemStack> {
    match nbt.get(&RA_ITEM.into()) {
        Some(Tag::Compound(c)) => stack_of(host, c, 1),
        _ => None,
    }
}

/// Nothing goes into the slot the target used to sit in.
struct AdapterSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for AdapterSlots {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main && event.slot == TARGET {
            event.may_place = false;
        }
    }
}

/// The adapter's menu data after the frequency window's: inverted, fuzzy, trigger count (2),
/// stored count (2), the target item's id (text).
pub mod ra {
    pub const INVERTED: usize = crate::frequencies::WINDOW_DATA;
    pub const FUZZY: usize = INVERTED + 1;
    pub const COUNT: usize = FUZZY + 1;
    pub const STORED: usize = COUNT + 2;
    pub const TARGET: usize = STORED + 2;
    pub const DATA: usize = TARGET + crate::mb_screen::TEXT;
}

/// Buttons: the inversion toggle and fuzzy mode (`INVERSE_BUTTON`, `QIO_REDSTONE_ADAPTER_FUZZY`).
const RA_INVERT: i32 = 60;
const RA_FUZZY: i32 = 61;
/// What the trigger count field sends (`QIO_REDSTONE_ADAPTER_COUNT`).
const COUNT_PREFIX: &str = "count:";

/// `GuiQIORedstoneAdapter`: 176 × 192.
const RA_SIZE: [f32; 2] = [176.0, 192.0];
/// The target slot (`GuiSlot` at 7, 30); the port's frequency item slot in a holder on the left.
const RA_SLOTS: [[f32; 2]; 2] = [[-20.0, 31.0], [-10_000.0, -10_000.0]];
const RA_FREQ_HOLDER: [f32; 4] = [-26.0, 26.0, 26.0, 26.0];
const RA_TOGGLE: [f32; 4] = [9.0, 64.0, 14.0, 14.0];
const RA_FUZZY_BUTTON: [f32; 4] = [9.0, 80.0, 14.0, 14.0];
const RA_FREQ_SCREEN: [f32; 4] = [7.0, 16.0, 161.0, 12.0];
const RA_INFO: [f32; 4] = [27.0, 30.0, 141.0, 64.0];
const RA_FIELD: [f32; 4] = [29.0, 80.0, 137.0, 12.0];

struct RedstoneAdapter;

#[mod_api::horizon_part]
impl mod_api::BlockPart for RedstoneAdapter {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        crate::frequencies::own(host, event);
    }

    fn is_signal_source(&self, _: &dyn mod_api::LevelHost, event: &mut mod_api::IsSignalSourceEvent) {
        event.source = true;
    }

    /// `getRedstoneLevel(side)`: 15 while emitting, on every side but its back.
    fn block_signal(&self, level: &dyn mod_api::LevelHost, event: &mut mod_api::BlockSignalEvent) {
        if level.state_property(event.state, "emitting") != Some("true") {
            return;
        }
        // `face` is vanilla's `getSignal` direction, which Mekanism compares with
        // `getOppositeDirection()`.
        let back = level.state_property(event.state, "facing").and_then(crate::transfer::direction).map(|f| f.opposite());
        if back != Some(event.face) {
            event.signal = 15;
        }
    }
}

/// `TileEntityQIORedstoneAdapter.onUpdateServer`: emitting while more than none and at least
/// `count` are stored, flipped when inverted.
pub fn signal(stored: u64, count: u64, inverted: bool) -> bool {
    (stored > 0 && stored >= count) != inverted
}

fn long(nbt: &Compound, key: &str) -> u64 {
    match nbt.get(&key.into()) {
        Some(Tag::Long(v)) => (*v).max(0) as u64,
        Some(Tag::Int(v)) => (*v).max(0) as u64,
        _ => 0,
    }
}

fn flag(nbt: &Compound, key: &str) -> bool {
    matches!(nbt.get(&key.into()), Some(Tag::Byte(1)))
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for RedstoneAdapter {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        resize(&mut fields, 2, ra::DATA);
        let freq = freq_in(&*host, &fields.nbt, &fields.items, RA_FREQ);
        let online = freq.is_some();
        window(&*host, &mut fields, event.pos, 0);
        let (inverted, fuzzy, count) = (flag(&fields.nbt, "inverse"), flag(&fields.nbt, "fuzzy"), long(&fields.nbt, "amount"));
        // Older worlds hold the target itself: its type stays watched and the item is given back,
        // beside the adapter.
        if let Some(old) = fields.items[TARGET].clone() {
            if !fields.nbt.contains_key(&RA_ITEM.into())
                && let Some(key) = key_of(&*host, &old)
            {
                fields.nbt.insert(RA_ITEM.into(), Tag::Compound(key));
            }
            let [x, y, z] = event.pos.map(|v| f64::from(v) + 0.5);
            if let Ok(Some(_)) = level.spawn_item(host, x, y, z, old, 0) {
                fields.items[TARGET] = None;
            }
        }
        let target = watched(&*host, &fields.nbt);
        // `getStored`: the item's exact type, or with fuzzy mode every type of its item.
        let stored = match (&freq, target.as_ref()) {
            (Some(freq), Some(target)) => {
                let (all, _, _) = stored(&*host, freq);
                if fuzzy {
                    let item = target.item();
                    all.iter().filter(|(k, _)| stack_of(&*host, k, 1).is_some_and(|s| s.item() == item)).map(|(_, n)| *n).sum()
                } else {
                    let key = key_of(&*host, target);
                    all.iter().find(|(i, _)| Some(i) == key.as_ref()).map_or(0, |(_, n)| *n)
                }
            }
            _ => 0,
        };
        // Only while online (`getActive`).
        let on = online && signal(stored, count, inverted);
        if crate::mb_screen::viewed(host.dimension(), event.pos) {
            fields.data[ra::INVERTED] = i32::from(inverted);
            fields.data[ra::FUZZY] = i32::from(fuzzy);
            fields.data[ra::COUNT..ra::COUNT + 2].copy_from_slice(&crate::machine::split_data(count as i64));
            fields.data[ra::STORED..ra::STORED + 2].copy_from_slice(&crate::machine::split_data(stored.min(i64::MAX as u64) as i64));
            let id = target.as_ref().map(|s| s.item().id(&*host)).unwrap_or_default();
            fields.data[ra::TARGET..ra::DATA].copy_from_slice(&crate::mb_screen::pack_text(&id));
        }
        // `TileEntityQIOComponent`: online with a frequency; `EMITTING` picks the lit model
        // (`QIORedstoneAdapterModel`), an `emitting` state here.
        set_active(host, level, event.pos, online);
        let want = if on { "true" } else { "false" };
        if level.block_property(&*host, event.pos, "emitting").as_deref() != Some(want) {
            host.set_block_property(event.pos, "emitting", want);
        }
        finish(&before, fields, event);
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen {
            width: RA_SIZE[0],
            height: RA_SIZE[1],
            slots: crate::machine::screen_slots(RA_SLOTS.iter().copied().map(Some).collect()),
            inventory_y: RA_SIZE[1] - 82.0,
            inventory_x: 8.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        crate::gui::slot_holder(&mut *event.draw, at(RA_FREQ_HOLDER), true);
        crate::gui::background(&mut *event.draw, event.origin, RA_SIZE, &RA_SLOTS.map(Some), |_| crate::gui::SlotKind::Normal, [8.0, RA_SIZE[1] - 82.0]);
        window_of(REDSTONE_ADAPTER).draw(host, &mut *event.draw, event.origin, event.data);
        let d = event.data;
        if d.len() < ra::DATA {
            return;
        }
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let draw = &mut *event.draw;
        // `GuiQIOFilterHandler.getFrequencyText`.
        let named = d.get(6).is_some_and(|v| *v != 0);
        let freq = if named {
            let name = crate::mb_screen::unpack_text(&d[6 + 2..6 + 2 + crate::frequencies::NAME]);
            tr("frequency.mekanism.format", &[&name])
        } else {
            tr("frequency.mekanism.none", &[])
        };
        crate::mb_screen::inner_screen(draw, at(RA_FREQ_SCREEN), &[freq], 0.8);
        let inverted = d[ra::INVERTED] != 0;
        let count = crate::machine::join_data(d[ra::COUNT], d[ra::COUNT + 1]);
        let stored = crate::machine::join_data(d[ra::STORED], d[ra::STORED + 1]);
        // The target's name from its id (an item's, else its block's).
        let id = crate::mb_screen::unpack_text(&d[ra::TARGET..ra::DATA]);
        let target = (!id.is_empty()).then(|| {
            let key = id.replacen(':', ".", 1);
            host.translate(&format!("item.{key}")).or_else(|| host.translate(&format!("block.{key}"))).unwrap_or(id.clone())
        });
        crate::miner_config::ghost_slot(host, draw, at(RA_GHOST), &id);
        let mut lines = vec![target.clone().unwrap_or_else(|| tr("qio.mekanism.item_type_undefined", &[]))];
        let trigger = tr("qio.mekanism.trigger_count", &[]);
        lines.push(tr(if inverted { "generic.mekanism.less_than" } else { "generic.mekanism.greater_equal" }, &[&trigger, &count.to_string()]));
        if target.is_some() && named {
            lines.push(tr("qio.mekanism.stored_count", &[&stored.to_string()]));
        }
        let fuzzy = tr(if d[ra::FUZZY] != 0 { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[]);
        lines.push(tr("qio.mekanism.fuzzy_mode", &[&fuzzy]));
        crate::mb_screen::inner_screen(draw, at(RA_INFO), &lines, 0.8);
        // `ToggleButton` (inverted) and the fuzzy `MekanismImageButton`.
        let sprite = if inverted { "mekanism:button/toggle_flipped" } else { "mekanism:button/toggle" };
        crate::gui::whole(draw, sprite, at(RA_TOGGLE), None);
        crate::gui::image_button(draw, at(RA_FUZZY_BUTTON), "mekanism:button/fuzzy", true);
        // The trigger count field (`GuiTextField`, digits, 10 long).
        let (typed, focused) = crate::text_input::shown(REDSTONE_ADAPTER);
        let mine = focused && crate::text_input::prefix(REDSTONE_ADAPTER) == COUNT_PREFIX;
        let r = at(RA_FIELD);
        draw.fill(r, if mine { 0xFF_FF_FF_FF } else { 0xFF_A0_A0_A0 });
        draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], 0xFF_00_00_00);
        if mine {
            crate::text_input::draw_text(draw, &typed, true, r, [2.0, 2.0], 0.8, 0xFF_E0_E0_E0);
        }
        let title = tr("container.mekanism.qio_redstone_adapter", &[]);
        let w = draw.text_width(&title);
        draw.text(&title, [ox + (RA_SIZE[0] - w) / 2.0, oy + 6.0], crate::gui::TEXT, false);
        draw.text(&tr("container.inventory", &[]), [ox + 8.0, oy + RA_SIZE[1] - 94.0], crate::gui::TEXT, false);
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if let Some(b) = window_of(REDSTONE_ADAPTER).click(event.at, event.right, event.data) {
            return Some(b);
        }
        if crate::mb_screen::inside(event.at, RA_FIELD) {
            crate::text_input::set_focus(REDSTONE_ADAPTER, true);
            crate::text_input::set_prefix(REDSTONE_ADAPTER, COUNT_PREFIX);
            crate::text_input::set_rules(REDSTONE_ADAPTER, 10, |c| c.is_ascii_digit());
            return Some(crate::sides::button::NOTHING);
        }
        if crate::mb_screen::inside(event.at, RA_GHOST) {
            // `GuiQIORedstoneAdapter`: a held item sets the type, shift with nothing held clears
            // it (the server knows what is held).
            let shift = crate::side_screen::sneaking(host);
            crate::gui::beep(host, !shift);
            return Some(if shift { RA_CLEAR } else { RA_SET });
        }
        if crate::mb_screen::inside(event.at, RA_TOGGLE) {
            crate::gui::beep(host, true);
            return Some(RA_INVERT);
        }
        if crate::mb_screen::inside(event.at, RA_FUZZY_BUTTON) {
            crate::gui::beep(host, true);
            return Some(RA_FUZZY);
        }
        None
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        window_of(REDSTONE_ADAPTER).tooltip(host, event.at, event.data, event.lines);
        if crate::mb_screen::inside(event.at, RA_TOGGLE) {
            event.lines.push(crate::mb_screen::tr(host, "redstone_adapter.mekanism.toggle_signal", &[]));
        } else if crate::mb_screen::inside(event.at, RA_FUZZY_BUTTON) {
            event.lines.push(crate::mb_screen::tr(host, "filter.mekanism.fuzzy_mode", &[]));
        }
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        if [RA_SET, RA_CLEAR].contains(&event.context.id) {
            let held = crate::portable_qio::cursor(host, event.context.player).and_then(|(_, held)| held);
            let mut fields = (*event.entity).clone();
            match (event.context.id, held) {
                (RA_SET, Some(stack)) => match key_of(&*host, &stack) {
                    Some(key) => fields.nbt.insert(RA_ITEM.into(), Tag::Compound(key)),
                    None => return,
                },
                (RA_CLEAR, None) => fields.nbt.remove(&RA_ITEM.into()),
                _ => return,
            };
            *event.entity = fields;
            return;
        }
        let key = match event.context.id {
            RA_INVERT => "inverse",
            RA_FUZZY => "fuzzy",
            _ => {
                press(event);
                return;
            }
        };
        let mut fields = (*event.entity).clone();
        let now = flag(&fields.nbt, key);
        fields.nbt.insert(key.into(), Tag::Byte(i8::from(!now)));
        *event.entity = fields;
    }
}

/// The typed trigger count (`QIO_REDSTONE_ADAPTER_COUNT`: at most `Integer.MAX_VALUE`).
fn set_adapter_count(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], digits: &str) -> Option<()> {
    let level = crate::text_input::near(host, player, pos, REDSTONE_ADAPTER)?;
    let count = digits.trim().parse::<u64>().ok()?.min(i32::MAX as u64);
    let be = host.block_entity(level, pos)?;
    let mut patch = Compound::new();
    patch.insert("amount".into(), Tag::Long(count as i64));
    be.merge_data(host, patch).ok().map(|_| ())
}

fn container(r: &mut dyn Registrar, id: &str, slots: usize) -> mod_api::BlockKey {
    let block = r.block_key(id);
    r.block_container(&block, ModContainer { slots, faces: std::array::from_fn(|_| Vec::new()), inputs: vec![], outputs: vec![], menu: Some(id.to_owned()), ..Default::default() });
    block
}

pub fn register(r: &mut dyn Registrar) {
    let _ = DRIVE_KEYS.set(DRIVES.iter().map(|(id, _, _)| r.item_key(id)).collect());
    let block = container(r, DRIVE_ARRAY, DRIVE_SLOTS + 1);
    let be = r.block_entity_type(&crate::mek_id(DRIVE_ARRAY)).blocks(&[DRIVE_ARRAY]).build();
    r.block_entity_part(&be, DriveArray).expect("mekanism qio drive array type");
    crate::own_block_part(r, block, DriveArray);
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);

    let block = container(r, DASHBOARD, DASH_SLOTS);
    let be = r.block_entity_type(&crate::mek_id(DASHBOARD)).blocks(&[DASHBOARD]).build();
    r.block_entity_part(&be, Dashboard).expect("mekanism qio dashboard type");
    crate::own_block_part(r, block, Dashboard);
    r.menu_part(DASHBOARD, DashboardSlots);
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);

    for (id, export) in [(IMPORTER, false), (EXPORTER, true)] {
        let block = container(r, id, IO_SLOTS);
        r.menu_part(id, IoSlots);
        let be = r.block_entity_type(&crate::mek_id(id)).blocks(&[id]).build();
        r.block_entity_part(&be, Mover { export }).expect("mekanism qio importer/exporter type");
        crate::own_block_part(r, block, Mover { export });
        crate::use_prediction::open_menu(r, block);
        crate::security_tab::secured(&be);
    }

    let block = container(r, REDSTONE_ADAPTER, 2);
    r.menu_part(REDSTONE_ADAPTER, AdapterSlots);
    let be = r.block_entity_type(&crate::mek_id(REDSTONE_ADAPTER)).blocks(&[REDSTONE_ADAPTER]).build();
    r.block_entity_part(&be, RedstoneAdapter).expect("mekanism qio redstone adapter type");
    crate::own_block_part(r, block, RedstoneAdapter);
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str) -> Compound {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(id.into()));
        c.insert("count".into(), Tag::Int(1));
        c
    }

    #[test]
    fn a_drive_holds_up_to_its_items_and_types() {
        let mut d = Contents::default();
        assert_eq!(d.add(&item("a"), 10, 16, 2), 10);
        assert_eq!(d.add(&item("b"), 10, 16, 2), 6, "only 6 items of room left");
        assert_eq!(d.add(&item("c"), 1, 100, 2), 0, "no third type");
        assert_eq!(d.add(&item("a"), 1, 100, 2), 1, "a known type still fits");
        assert_eq!(d.total(), 17);
        assert_eq!(d.remove(&item("b"), 100), 6);
        assert_eq!(d.0.len(), 1, "an emptied type is forgotten");
        assert_eq!(Contents::read(Some(&d.tag())), d);
    }

    #[test]
    fn the_dashboard_sees_what_was_taken_from_its_view() {
        let shown = vec![Some((item("a"), 64)), Some((item("b"), 5)), Some((item("c"), 3)), None];
        let now = vec![Some((item("a"), 32)), None, Some((item("c"), 3)), None];
        assert_eq!(taken(&shown, &now), vec![(item("a"), 32), (item("b"), 5)]);
    }

    #[test]
    fn the_view_lists_by_name_and_merges_drives() {
        let mut all = vec![(item("b"), 5)];
        merge(&mut all, &[(item("a"), 9), (item("b"), 1)]);
        let name = |c: &Compound| match c.get(&"id".into()) {
            Some(Tag::String(id)) => id.to_string_lossy(),
            _ => String::new(),
        };
        assert_eq!(all, vec![(item("b"), 6), (item("a"), 9)]);
        let mut rows: Vec<(String, String, u64, ())> = all.iter().map(|(c, n)| (name(c), name(c), *n, ())).collect();
        sort_rows(&mut rows, 0, false);
        assert_eq!(rows.iter().map(|r| r.2).collect::<Vec<_>>(), [9, 6]);
    }

    #[test]
    fn sorting_follows_list_sort_type() {
        let row = |name: &str, id: &str, n: u64| (name.to_owned(), id.to_owned(), n, ());
        let mut rows = vec![row("Stone", "minecraft:stone", 5), row("osmium ingot", "mekanism:osmium_ingot", 50), row("Apple", "minecraft:apple", 5)];
        let names = |r: &[(String, String, u64, ())]| r.iter().map(|r| r.0.clone()).collect::<Vec<_>>();
        sort_rows(&mut rows, 0, false);
        assert_eq!(names(&rows), ["Apple", "osmium ingot", "Stone"], "names ignore case");
        sort_rows(&mut rows, 0, true);
        assert_eq!(names(&rows), ["Stone", "osmium ingot", "Apple"]);
        // Count: ties by name, still A to Z when descending.
        sort_rows(&mut rows, 1, false);
        assert_eq!(names(&rows), ["Apple", "Stone", "osmium ingot"]);
        sort_rows(&mut rows, 1, true);
        assert_eq!(names(&rows), ["osmium ingot", "Apple", "Stone"]);
        sort_rows(&mut rows, 2, false);
        assert_eq!(names(&rows), ["osmium ingot", "Apple", "Stone"]);
        sort_rows(&mut rows, 2, true);
        assert_eq!(names(&rows), ["Apple", "Stone", "osmium ingot"]);
        sort_rows(&mut rows, 3, false);
        assert_eq!(names(&rows), ["osmium ingot", "Apple", "Stone"]);
    }

    #[test]
    fn crafting_windows_swap_through_the_shown_grid() {
        for sorting in [(0, false), (3, true)] {
            assert_eq!(parse_sort(&sort_text(sorting.0, sorting.1)), Some(sorting));
            assert_eq!(flags(pack_flags(sorting.1, !sorting.1)), (sorting.1, !sorting.1));
        }
        assert_eq!((parse_sort("sort:4:0"), parse_sort("search:a")), (None, None));
        let grid = [Some('a'), Some('b')];
        assert!(grid_takes(&grid, &[false, false], |s| *s == 'b') && !grid_takes(&grid, &[false, true], |s| *s == 'b'));
        assert!(grid_takes(&[Some('a'), None], &[true, false], |_| false));
        // The sort button opens the dropdown; an option picks and closes, a click elsewhere closes.
        let mid = |r: [f32; 4]| [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0];
        assert_eq!(dropdown_click(mid(SORT_RECT), false), (Some(crate::sides::button::NOTHING), true));
        assert_eq!(dropdown_click(mid(sort_option(2)), true), (Some(SORT_PICK + 2), false));
        assert_eq!(dropdown_click(mid(sort_option(2)), false), (None, false));
        assert_eq!(dropdown_click([1.0, 1.0], true), (None, false));
        assert_eq!((picked_sort(SORT_PICK + 3), picked_sort(SORT_PICK + 4), picked_sort(2)), (Some(3), None, None));
        assert_eq!(dash_slots(MAX_ROWS).len(), DASH_SLOTS);
        // Stand-ins: a window's grid is told apart by which slots hold something.
        let mark = |n: usize| -> Vec<Option<u8>> { (0..9).map(|i| (i == n).then_some(1)).collect() };
        let mut items: Vec<Option<u8>> = vec![None; DASH_SLOTS];
        place_crafting_windows(&mut items, &[mark(0), mark(1), mark(2)], 0);
        assert!(items[CRAFT_GRID.start].is_some() && items[STORED_GRIDS.start + 1].is_some() && items[STORED_GRIDS.start + 9 + 2].is_some());
        let windows = crafting_windows(&items, 0);
        place_crafting_windows(&mut items, &windows, 2);
        assert!(items[CRAFT_GRID.start + 2].is_some(), "window 3 is shown");
        assert_eq!(crafting_windows(&items, 2), windows, "nothing lost or moved between windows");
        assert_eq!(sort_and_window_click([window_tab(1)[0] + 1.0, window_tab(1)[1] + 1.0]), Some(WINDOW_BUTTON + 1));
        assert_eq!(sort_and_window_click([SORT_RECT[0] + 1.0, SORT_RECT[1] + 1.0]), Some(SORT_BUTTON));
        // The buttons stay clear of the slots the screen shows.
        for p in dash_slots(MAX_ROWS).into_iter().flatten().filter(|p| p[0] >= 0.0) {
            assert_eq!(sort_and_window_click([p[0] + 8.0, p[1] + 8.0]), None, "{p:?}");
        }
    }

    #[test]
    fn drives_match_mekanisms_sizes_and_the_adapter_needs_its_count() {
        assert_eq!(DRIVES[0], ("mekanism:qio_drive_base", 16_000, 128));
        assert_eq!(DRIVES[3].1, 16_000_000_000);
        assert!(signal(10, 10, false));
        assert!(!signal(9, 10, false));
        // A count of 0 still needs something stored; inverted flips it.
        assert!(signal(5, 0, false));
        assert!(!signal(0, 0, false));
        assert!(signal(9, 10, true));
        assert!(!signal(10, 10, true));
    }

    #[test]
    fn dashboard_search_reads_names_mods_and_tags() {
        let tags = vec!["c:ingots/iron".to_owned(), "minecraft:beacon_payment_items".to_owned()];
        // The name as the language has it, not the id.
        let iron = |q: &str| search_matches(&parse_search(q), "Lingot de fer", "minecraft:iron_ingot", &tags);
        assert!(iron("lingot de") && iron("FER") && iron(""));
        assert!(!iron("iron") && !iron("fer lingot"));
        assert!(iron("@mine") && !iron("@mek"));
        assert!(iron("#ingots") && !iron("#ores"));
        assert!(iron("@mine fer") && iron("fer @mine") && !iron("@mek fer"));
        assert!(iron("or|fer") && iron("@mek | #ingots") && !iron("or|cuivre"));
        assert!(iron("(or|fer)") && iron("@(mek|minecraft) 'de fer'") && !iron("'or'"));
        // Unfinished queries: everything, as `ISearchQuery.INVALID`.
        assert!(iron("(or") && iron("\"or") && iron("@"));
    }

    #[test]
    fn shift_clicks_craft_as_a_crafting_table_or_up_to_a_stack() {
        assert_eq!(shift_crafts(&[16, 0, 12], 4, 64, true), 12);
        assert_eq!(shift_crafts(&[1, 0, 12], 4, 64, true), 16);
        assert_eq!(shift_crafts(&[1], 3, 64, true), 21);
        assert_eq!(shift_crafts(&[1], 1, 1, true), 1);
        assert_eq!(shift_crafts(&[1], 4, 64, false), 1);
    }

    #[test]
    fn speed_upgrades_raise_the_transit() {
        assert_eq!(transit(0), (64, 1));
        assert_eq!(transit(1), (96, 2));
        assert_eq!(transit(8), (320, 5));
    }

    #[test]
    fn io_slots_and_data_fit() {
        assert_eq!(io_slots().len(), IO_SLOTS);
        assert_eq!(array_slots().len(), DRIVE_SLOTS + 1);
        crate::gui::assert_slots_inside("qio_importer", [176.0, 166.0], 84.0, &io_slots());
        crate::gui::assert_slots_inside("qio_drive_array", ARRAY_SIZE, 124.0, &array_slots());
        crate::gui::assert_slots_inside("qio_redstone_adapter", RA_SIZE, RA_SIZE[1] - 82.0, &RA_SLOTS.map(Some));
        // The toggles lie between the slots, and nothing reaches the label at y 72.
        assert!(io_slots()[1..=FILTERS].iter().flatten().all(|p| p[1] > IO_TOGGLE[1] + IO_TOGGLE[3] && p[1] + 17.0 <= IO_RR_TOGGLE[1]));
        assert!(io_slots().iter().flatten().all(|p| p[1] + 17.0 <= 72.0));
        const { assert!(IO_DATA <= 256 && DASH_DATA <= 256) };
        for rows in MIN_ROWS..=MAX_ROWS {
            assert_eq!(dash_slots(rows).len(), DASH_SLOTS);
            // The stored crafting windows and the rows left out sit off the screen.
            let all: Vec<[f32; 2]> = dash_slots(rows).into_iter().flatten().filter(|p| p[0] >= 0.0).collect();
            assert_eq!(all.len(), STORED_GRIDS.start - (MAX_ROWS - rows) * COLUMNS);
            for (i, a) in all.iter().enumerate() {
                for b in &all[i + 1..] {
                    assert!((a[0] - b[0]).abs() >= 18.0 || (a[1] - b[1]).abs() >= 18.0, "{a:?} {b:?}");
                }
                assert!(a[1] + 18.0 <= DASH_INV_Y - lift(rows), "{a:?} above the inventory");
            }
        }
    }

    #[test]
    fn short_windows_show_fewer_rows() {
        assert_eq!(rows_for(0), 5);
        assert_eq!(rows_for(280), 5);
        assert_eq!(rows_for(279), 4);
        // The smallest GUI vanilla scales to.
        assert_eq!(rows_for(240), 2);
        assert_eq!(rows_for(100), 2);
        for h in 240..400 {
            assert!(DASH_H - lift(rows_for(h)) <= h as f32, "{h}");
        }
    }

    #[test]
    fn saved_rows_stay_in_the_list() {
        assert_eq!((clamp_row(3, 0), clamp_row(4, 45), clamp_row(9, 46), clamp_row(5, 200)), (0, 4, 1, 5));
        // Worlds saved with pages of five rows.
        let mut nbt = Compound::new();
        nbt.insert("page".into(), Tag::Int(2));
        assert_eq!(saved_row(&nbt), 10);
    }

    #[test]
    fn amounts_are_grouped_by_thousands() {
        assert_eq!([0, 999, 16_000, 1_024_000].map(grouped), ["0", "999", "16,000", "1,024,000"]);
    }
}
