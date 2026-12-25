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
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, ItemResource, ItemStack, LevelRef, LevelSide, ModContainer, Registrar, Screen,
    HostTransaction, ScreenDrawEvent, ScreenEvent, ServerHost, Tag,
};
use crate::machine::Stack;
use std::collections::BTreeMap;
use std::sync::Mutex;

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

/// Items stored, items that fit, types stored, types that fit (`getTotalItemCount` ...).
fn frequency_totals(host: &dyn Host, freq: &str) -> [u64; 4] {
    let (all, room, types) = stored(host, freq);
    [all.iter().map(|(_, n)| n).sum(), room, all.len() as u64, types as u64]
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

/// The frequency a QIO block is on.
pub fn freq_in(nbt: &Compound) -> Option<String> {
    crate::frequencies::of(nbt).filter(|k| !crate::frequencies::deleted(KIND, k)).map(|k| crate::frequencies::link(&k))
}

pub const KIND: &str = "qio";
const IDS: [&str; 5] = [DRIVE_ARRAY, DASHBOARD, IMPORTER, EXPORTER, REDSTONE_ADAPTER];

/// The frequency of the QIO block at `pos`, if one is there and on a frequency.
pub fn block_frequency(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<String> {
    let id = level.block_state(host, pos)?.block().id(host);
    if !IDS.contains(&id.as_str()) {
        return None;
    }
    freq_in(&host.block_entity(level, pos)?.data(host)?)
}

/// A frequency typed in a QIO block's frequency window.
pub fn typed(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    if let Some(digits) = text.strip_prefix(COUNT_PREFIX) {
        let _ = set_adapter_count(host, player, pos, digits);
    }
}

/// Whether an item called `name` matches a dashboard search (`SearchQueryParser.matches`): plain
/// words in its name, `@word` in its mod's id, `#word` in one of its tags, `$word` in a line of
/// its tooltip (`lines`, in lower case).
pub fn search_matches(query: &Search, name: &str, id: &str, tags: &[String], lines: &[String]) -> bool {
    let ns = id.split_once(':').map_or("minecraft", |(ns, _)| ns);
    let name = name.to_lowercase();
    query.is_empty()
        || query.iter().any(|parts| {
            parts.iter().all(|(kind, keys)| {
                keys.iter().any(|k| match kind {
                    '@' => ns.contains(k.as_str()),
                    '#' => tags.iter().any(|t| t.contains(k.as_str())),
                    '$' => lines.iter().any(|l| l.contains(k.as_str())),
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


/// Every tick: the block's colour, and its frequency for its screen at `at` while someone has
/// that open.
fn window(host: &dyn ServerHost, fields: &mut mod_api::item::containers::ModBlockEntityFields, pos: [i32; 3], at: usize) {
    crate::frequencies::prune(KIND, &mut fields.nbt);
    crate::qio_select::update_block(&mut fields.nbt);
    if crate::mb_screen::viewed(host.dimension(), pos) {
        fields.data[at..at + crate::frequencies::WINDOW_DATA].copy_from_slice(&crate::frequencies::window_data(&fields.nbt, pos));
    }
}

/// The frequency tab pressed: its screen.
fn press(host: &mut dyn ServerHost, event: &mod_api::MenuButtonEvent<'_>) {
    if event.context.id == crate::qio_select::OPEN {
        let _ = crate::qio_select::open_tile(host, event.context.player, event.context.pos);
    }
}

fn resize(fields: &mut mod_api::item::containers::ModBlockEntityFields, slots: usize, data: usize) {
    let n = fields.items.len().max(slots);
    fields.items.resize(n, None);
    fields.data.resize(data, 0);
}

/// What clients draw of a QIO block: its frequency's colour and its drives.
const SHOWN: [&str; 2] = [crate::qio_select::BLOCK_COLOR, "drives"];

fn finish(host: &mut dyn ServerHost, before: &mod_api::item::containers::ModBlockEntityFields, fields: mod_api::item::containers::ModBlockEntityFields, event: &mut BlockEntityTickEvent<'_>) {
    if &fields == before {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
    } else {
        if SHOWN.iter().any(|k| fields.nbt.get(&(*k).into()) != before.nbt.get(&(*k).into())) {
            host.block_entity_sync(event.pos);
        }
        *event.entity = fields;
    }
}

fn set_active(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], on: bool) {
    crate::active::show(host, level, pos, on);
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
/// inner screen at (15, 19). The last slot held the port's frequency item
/// once (`adopt_item`): off the screen.
const ARRAY_SIZE: [f32; 2] = [176.0, 206.0];
const ARRAY_SCREEN: [f32; 4] = [15.0, 19.0, ARRAY_SIZE[0] - 32.0, 46.0];
/// The items and types bars (`GuiDigitalBar`, 50 wide), in `GuiQIOFrequencyDataScreen`.
const ARRAY_BARS: [[f32; 4]; 2] = [
    [ARRAY_SCREEN[0] + 11.0, ARRAY_SCREEN[1] + 20.0, 50.0, 8.0],
    [ARRAY_SCREEN[0] + 83.0, ARRAY_SCREEN[1] + 20.0, 50.0, 8.0],
];

fn array_slots() -> Vec<Option<[f32; 2]>> {
    let mut slots = grid(34.0, 70.0, 6, DRIVE_SLOTS);
    slots.push(Some([-10_000.0, -10_000.0]));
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
        Some(false)
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        resize(&mut fields, DRIVE_SLOTS + 1, ARRAY_DATA);
        let here: Place = (host.dimension().to_owned(), event.pos);
        let now = level.game_time(&*host).unwrap_or(0);
        crate::frequencies::adopt_item(host, level, event.pos, KIND, &mut fields.nbt, &mut fields.items[ARRAY_FREQ]);
        let freq = freq_in(&fields.nbt);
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
        finish(host, &before, fields, event);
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
        crate::gui::background(&mut *event.draw, event.origin, ARRAY_SIZE, &array_slots(), |_| crate::gui::SlotKind::Normal, [8.0, 124.0]);
        let tr = |k: &str| host.translate(k).unwrap_or_else(|| k.to_owned());
        // `GuiQIOFrequencyDataScreen`: the frequency's name (nothing without one), then a bar
        // and its label for the items and for the types.
        let own = &d[ARRAY_OWN..];
        let line = if own[6] != 0 {
            crate::mb_screen::tr(host, "frequency.mekanism.format", &[&crate::frequencies::current(&own[6..]).map(|(name, _)| name).unwrap_or_default()])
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
        crate::qio_select::draw_tab(&mut *event.draw, event.origin);
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        crate::qio_select::tab_tooltip(host, event.at, event.lines);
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
        crate::qio_select::tab_click(event.at, event.right)
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        press(host, event);
    }
}

static DRIVE_KEYS: std::sync::OnceLock<Vec<mod_api::ItemKey>> = std::sync::OnceLock::new();

// ------------------------------------------------------------------ dashboard

/// `TileEntityQIODashboard`: it holds the three crafting windows' items and whether a shift-click
/// fills a window before the frequency; the rest is each viewer's (`qio_dashboard.rs`).
struct Dashboard;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Dashboard {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        crate::frequencies::own(host, event);
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<mod_api::InteractionResult> {
        crate::machines::open_machine_menu(host, event.click.pos, event.click.player)
    }
}

/// The block's slots. Until its crafting windows floated it had more of them, whose places in a
/// saved block stay: the frequency's item, the deposit slot, the listed items (copies of the
/// frequency's), the grid shown, its result, and the other two grids.
const DASH_FREQ: usize = 0;
const DEPOSIT: usize = 1;
const CRAFT_GRID: usize = 2 + VIEW;
const CRAFT_RESULT: usize = CRAFT_GRID + 9;
const STORED_GRIDS: usize = CRAFT_RESULT + 1;
const DASH_SLOTS: usize = STORED_GRIDS + 18;

/// The block's slot of input `i` of crafting window `w`.
pub fn window_slot(w: usize, i: usize) -> usize {
    if w == 0 { CRAFT_GRID + i } else { STORED_GRIDS + 9 * (w - 1) + i }
}

/// An older block's slots: the window shown (`shown`) was in the first grid's place and the
/// others in order after it. Each goes to its own place; the copies go.
fn settle_windows<T: Clone>(items: &mut [Option<T>], shown: usize) {
    let mut stored = items[STORED_GRIDS..DASH_SLOTS].chunks(9).map(<[_]>::to_vec).collect::<Vec<_>>().into_iter();
    let first = items[CRAFT_GRID..CRAFT_RESULT].to_vec();
    let grids: Vec<Vec<Option<T>>> = (0..3).map(|w| if w == shown { first.clone() } else { stored.next().unwrap_or_else(|| vec![None; 9]) }).collect();
    items[DEPOSIT + 1..CRAFT_GRID].fill(None);
    items[CRAFT_RESULT] = None;
    for (w, grid) in grids.into_iter().enumerate() {
        for (i, stack) in grid.into_iter().enumerate() {
            items[window_slot(w, i)] = stack;
        }
    }
}

/// Saved with a block from before its crafting windows floated.
const OLD_KEYS: [&str; 10] = ["view", "craft_window", "craft_shown", "craft_count", "search", "sort", "descending", "row", "page", "frequency_item"];

fn nbt_int(nbt: &Compound, key: &str) -> i32 {
    match nbt.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        Some(Tag::Byte(v)) => i32::from(*v),
        _ => 0,
    }
}

/// `insertIntoFrequency`, turned round: a shift-click fills the crafting window first.
pub const INTO_WINDOW: &str = "insert_into_window";

pub fn into_window(nbt: &Compound) -> bool {
    nbt_int(nbt, INTO_WINDOW) != 0
}

pub fn into_window_tag(on: bool) -> Compound {
    let mut patch = Compound::new();
    patch.insert(INTO_WINDOW.into(), Tag::Byte(i8::from(on)));
    patch
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Dashboard {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// The crafting windows' slots are the screen's alone (`getInitialInventory`: read-only).
    fn can_place_item(&self, _: &mut mod_api::CanPlaceItemEvent<'_>) -> Option<bool> {
        Some(false)
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(DASH_SLOTS, None);
        crate::frequencies::adopt_item(host, level, event.pos, KIND, &mut fields.nbt, &mut fields.items[DASH_FREQ]);
        crate::frequencies::prune(KIND, &mut fields.nbt);
        crate::qio_select::update_block(&mut fields.nbt);
        if fields.nbt.contains_key(&"view".into()) {
            let shown = nbt_int(&fields.nbt, "craft_window").clamp(0, 2) as usize;
            settle_windows(&mut fields.items, shown);
            for key in OLD_KEYS {
                fields.nbt.remove(&key.into());
            }
        }
        let freq = freq_in(&fields.nbt);
        if let Some(stack) = fields.items[DEPOSIT].take() {
            let went = freq.as_deref().zip(key_of(&*host, &stack)).map_or(0, |(f, k)| add(host, f, &k, u64::from(stack.count())));
            let left = stack.count() - went.min(u64::from(stack.count())) as u32;
            if left > 0 {
                let _ = level.pop_resource(host, [event.pos[0], event.pos[1] + 1, event.pos[2]], stack.with_count(left));
            }
        }
        set_active(host, level, event.pos, freq.is_some());
        finish(host, &before, fields, event);
    }
}

/// How many of `stack` still fit the player's main inventory and hotbar.
pub fn room_for(host: &dyn Host, player: mod_api::PlayerRef, stack: &ItemStack, max: u32) -> u32 {
    let held: Vec<ItemStack> = player.inventory_slots(host).unwrap_or_default().into_iter().filter(|(i, _)| *i < 36).map(|(_, s)| s).collect();
    let empty = 36 - held.len().min(36) as u32;
    empty * max + held.iter().filter(|s| s.stacks_with(stack)).map(|s| max.saturating_sub(s.count())).sum::<u32>()
}

// ------------------------------------------------------------------ importer and exporter

/// The slots of the port's old frequency item and nine filter items: emptied on the first tick
/// (`adopt_item`, `migrate_filters`) and off the screen.
const IO_FREQ: usize = 0;
const IO_FILTERS: std::ops::Range<usize> = 1..1 + FILTERS;
/// Speed upgrades (`AttributeUpgradeSupport.QIO_FILTER_HANDLER`).
const IO_UPGRADE: usize = 1 + FILTERS;
/// The upgrade output; the input is [`IO_UPGRADE`].
const IO_UPGRADES: [usize; 2] = [IO_UPGRADE, IO_UPGRADE + 1];
pub(crate) const IO_SLOTS: usize = IO_UPGRADE + 2;
/// Menu data: the frequency window's, then "without filter", then the filter list's hash
/// (`sorter_filters::hash`), the redstone control, the exporter's round robin, and the
/// frequency's items, capacity, types and type capacity ([`split`]).
const IO_WITHOUT: usize = crate::frequencies::WINDOW_DATA;
const IO_FILTER_DATA: usize = IO_WITHOUT + 1;
const IO_REDSTONE: usize = IO_FILTER_DATA + 1;
const IO_RR: usize = IO_REDSTONE + 1;
const IO_STORED: usize = IO_RR + 1;
pub(crate) const IO_DATA: usize = IO_STORED + 8;
/// Menu buttons: "without filter" and round robin.
const IO_WITHOUT_BUTTON: i32 = 520;
const IO_RR_BUTTON: i32 = 521;
/// `GuiQIOFilterHandler`: 60 wider and 74 higher than a plain screen, the inventory 30 further
/// right, the frequency on the inner screen under the title.
const IO_SIZE: [f32; 2] = [236.0, 240.0];
const IO_INVENTORY: [f32; 2] = [38.0, 158.0];
const IO_SCREEN: [f32; 4] = [9.0, 16.0, 218.0, 12.0];

/// `GuiScreenSwitch`: "without filter", the whole width on an importer; the exporter's round
/// robin beside it (`GuiQIOExporter`).
fn io_switches(export: bool) -> Vec<[f32; 4]> {
    let h = crate::gui::SWITCH_HEIGHT;
    let w = if export { 108.0 } else { 218.0 };
    let mut r = vec![[9.0, 122.0, w, h]];
    r.extend(export.then_some([9.0 + w + 2.0, 122.0, w, h]));
    r
}

fn io_owner(export: bool) -> crate::sorter_filters::Owner {
    if export { crate::sorter_filters::Owner::Exporter } else { crate::sorter_filters::Owner::Importer }
}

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

/// `getUpgradeEffect`: 64 items and 1 type, plus half that per speed upgrade.
pub fn transit(speed: u32) -> (u32, u32) {
    let effect = |base: f32| (base + base * speed as f32 / 2.0).round() as u32;
    (effect(TRANSIT as f32), effect(1.0))
}

/// The importer's or exporter's enabled filters.
struct IoFilters {
    filters: crate::sorter::Enabled,
    without: bool,
}

impl IoFilters {
    fn read(host: &dyn Host, nbt: &Compound, without_default: bool) -> Self {
        let without = match nbt.get(&"without_filter".into()) {
            Some(Tag::Byte(b)) => *b != 0,
            _ => without_default,
        };
        IoFilters { filters: crate::sorter::Enabled::read(host, nbt), without }
    }

    fn none(&self) -> bool {
        self.filters.0.is_empty()
    }

    /// Whether a stack passes (`QIOFilter.canFilter`, or "without filter" when there are none).
    fn passes(&self, host: &dyn Host, stack: &ItemStack) -> bool {
        if self.none() {
            return self.without;
        }
        self.filters.naming(host, stack).into_iter().any(|named| named)
    }
}

/// Moves an old importer's or exporter's nine filter rows into the list, and gives the items in
/// their slots back.
fn migrate_filters(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], fields: &mut mod_api::item::containers::ModBlockEntityFields) {
    use crate::sorter_filters as list;
    if !fields.nbt.contains_key(&list::KEY.into()) {
        let rows = crate::filters::read(&fields.nbt, FILTERS);
        let items: Vec<String> = rows
            .iter()
            .zip(IO_FILTERS)
            .map(|(f, slot)| {
                let id = crate::filters::item_of(f, fields.items[slot].as_ref().map(|s| s.item().id(&*host)));
                id.and_then(|id| host.item_key(&mod_api::Identifier::parse(&id).ok()?)).and_then(|k| list::one(&*host, &ItemStack::of(k))).unwrap_or_default()
            })
            .collect();
        let filters = list::from_legacy(&fields.nbt, &items);
        list::write(&mut fields.nbt, &filters);
        fields.nbt.remove(&"filter_config".into());
    }
    for slot in IO_FILTERS {
        if let Some(stack) = fields.items[slot].take() {
            let _ = level.pop_resource(host, [pos[0], pos[1] + 1, pos[2]], stack);
        }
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
    if filters.none() && !filters.without {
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
        crate::frequencies::adopt_item(host, level, event.pos, KIND, &mut fields.nbt, &mut fields.items[IO_FREQ]);
        migrate_filters(host, level, event.pos, &mut fields);
        let freq = freq_in(&fields.nbt);
        window(&*host, &mut fields, event.pos, 0);
        set_active(host, level, event.pos, freq.is_some());
        // Importers take everything without a filter by default, exporters nothing.
        let filters = IoFilters::read(&*host, &fields.nbt, !self.export);
        let speed = crate::upgrade_install::tick(&*host, "qio_importer", &mut fields.items, IO_UPGRADES, &mut fields.nbt).upgrades().speed;
        crate::upgrade_install::send(host, event.pos, &mut fields.nbt);
        fields.data[IO_WITHOUT] = i32::from(filters.without);
        fields.data[IO_FILTER_DATA] = crate::sorter_filters::hash(&crate::sorter_filters::read(&fields.nbt));
        if crate::mb_screen::viewed(host.dimension(), event.pos) {
            let stored = freq.as_ref().map_or([0; 4], |f| frequency_totals(&*host, f));
            for (i, v) in stored.into_iter().enumerate() {
                fields.data[IO_STORED + 2 * i..IO_STORED + 2 * i + 2].copy_from_slice(&split(v));
            }
        }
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
        finish(host, &before, fields, event);
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen {
            width: IO_SIZE[0],
            height: IO_SIZE[1],
            slots: crate::machine::screen_slots(io_slots()),
            inventory_x: IO_INVENTORY[0],
            inventory_y: IO_INVENTORY[1],
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let d = event.data;
        crate::gui::background(&mut *event.draw, event.origin, IO_SIZE, &io_slots(), |_| crate::gui::SlotKind::Extra, IO_INVENTORY);
        // `GuiQIOFilterHandler`: the title at y 6, the inventory label at (38, 146).
        let tr = |k: &str| host.translate(k).unwrap_or_else(|| k.to_owned());
        let title = tr(if self.export { "block.mekanism.qio_exporter" } else { "block.mekanism.qio_importer" });
        crate::gui::title(&mut *event.draw, event.origin, &title, [0.0, IO_SIZE[0]], 6.0);
        crate::gui::inventory_label(&mut *event.draw, event.origin, &tr("container.inventory"), [IO_INVENTORY[0], IO_INVENTORY[1] - 12.0]);
        if d.len() >= IO_DATA {
            let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
            let screen = at(IO_SCREEN);
            crate::mb_screen::inner_screen(&mut *event.draw, screen, &[], 1.0);
            let line = match crate::frequencies::current(&d[6..]) {
                Some((name, _)) => crate::mb_screen::tr(host, "frequency.mekanism.format", &[&name]),
                None => tr("frequency.mekanism.none"),
            };
            crate::gui::scroll_text(&mut *event.draw, &line, [screen[0] + 3.0, screen[1] + 2.0], screen[2] - 6.0, 0xFF_3C_FE_9A, 1.0);
            let pos: [i32; 3] = std::array::from_fn(|i| (d[2 * i] << 16) | (d[2 * i + 1] & 0xFFFF));
            crate::sorter_filters::draw_list(host, &mut *event.draw, event.origin, io_owner(self.export), pos, d[IO_FILTER_DATA]);
            let keys = [if self.export { "qio.mekanism.export_without_filter" } else { "qio.mekanism.import_without_filter" }, "qio.mekanism.exporter.round_robin"];
            for ((r, key), slot) in io_switches(self.export).into_iter().zip(keys).zip([IO_WITHOUT, IO_RR]) {
                crate::gui::screen_switch(host, &mut *event.draw, at(r), &tr(key), d[slot] != 0);
            }
        }
        crate::qio_select::draw_tab(&mut *event.draw, event.origin);
        if let Some(&v) = d.get(IO_REDSTONE) {
            crate::redstone::draw_tab(&mut *event.draw, event.origin, IO_SIZE[0], crate::redstone::shown(v));
        }
        crate::machine_screen::draw_tab(io_spec(self.export), &mut *event.draw, event.origin);
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        // `GuiScreenSwitch`: beeps off when it was on.
        let beep = |slot: usize| crate::gui::beep(host, event.data.get(slot).is_none_or(|v| *v == 0));
        if let Some(b) = crate::machine_screen::click(&io_spec(self.export), event.at, event.right) {
            return Some(b);
        }
        let buttons = [(IO_WITHOUT, IO_WITHOUT_BUTTON), (IO_RR, IO_RR_BUTTON)];
        for (r, (slot, button)) in io_switches(self.export).into_iter().zip(buttons) {
            if crate::mb_screen::inside(event.at, crate::gui::switch_part(r)) {
                beep(slot);
                return Some(button);
            }
        }
        if let Some(b) = crate::qio_select::tab_click(event.at, event.right) {
            return Some(b);
        }
        let own = [0.0, 0.0, IO_SIZE[0], IO_INVENTORY[1] - 1.0];
        crate::mb_screen::inside(event.at, own).then(|| crate::sorter_filters::click(host, event.at, event.right))
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if io_switches(self.export).get(1).is_some_and(|r| crate::mb_screen::inside(event.at, *r)) {
            event.lines.push(host.translate("qio.mekanism.exporter.round_robin.description").unwrap_or_default());
        }
        crate::qio_select::tab_tooltip(host, event.at, event.lines);
        crate::sorter_filters::tooltip(host, event.at, None, event.lines);
        // `getFrequencyTooltip`.
        if crate::mb_screen::inside(event.at, IO_SCREEN) && event.data.len() >= IO_DATA && event.data[6] != 0 {
            let [items, room, types, most] = std::array::from_fn(|i| grouped(join(event.data, IO_STORED + 2 * i)));
            event.lines.push(crate::mb_screen::tr(host, "qio.mekanism.items_detail", &[&items, &room]));
            event.lines.push(crate::mb_screen::tr(host, "qio.mekanism.types_detail", &[&types, &most]));
        }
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
        press(host, event);
    }
}

fn io_slots() -> Vec<Option<[f32; 2]>> {
    // The upgrades live in the upgrade window and the first ten are the old layout's: off the screen.
    vec![Some([-10_000.0, -10_000.0]); IO_SLOTS]
}

fn io_spec(export: bool) -> crate::machine_screen::Spec {
    let label = [IO_INVENTORY[0], IO_INVENTORY[1] - 12.0];
    crate::machine_screen::Spec { width: IO_SIZE[0], inventory_label: label, ..crate::machine_screen::Spec::with(if export { "qio_exporter" } else { "qio_importer" }, 0, IO_UPGRADES, false) }
}

/// Only speed upgrades go in an importer's or exporter's upgrade input.
struct IoSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for IoSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, "qio_importer", IO_UPGRADES, event);
        if event.container == mod_api::MenuContainer::Main && event.slot < IO_UPGRADE {
            event.may_place = false;
        }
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
        if event.container == mod_api::MenuContainer::Main && event.slot <= TARGET {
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
/// The old frequency item's and target's slots.
const RA_SLOTS: [[f32; 2]; 2] = [[-10_000.0, -10_000.0]; 2];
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
        crate::frequencies::adopt_item(host, level, event.pos, KIND, &mut fields.nbt, &mut fields.items[RA_FREQ]);
        let freq = freq_in(&fields.nbt);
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
        finish(host, &before, fields, event);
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
        crate::gui::background(&mut *event.draw, event.origin, RA_SIZE, &RA_SLOTS.map(Some), |_| crate::gui::SlotKind::Normal, [8.0, RA_SIZE[1] - 82.0]);
        crate::qio_select::draw_tab(&mut *event.draw, event.origin);
        let d = event.data;
        if d.len() < ra::DATA {
            return;
        }
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let draw = &mut *event.draw;
        // `GuiQIOFilterHandler.getFrequencyText`.
        let named = d.get(6).is_some_and(|v| *v != 0);
        let freq = if named {
            let name = crate::frequencies::current(&d[6..]).map(|(name, _)| name).unwrap_or_default();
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
        if let Some(b) = crate::qio_select::tab_click(event.at, event.right) {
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
        crate::qio_select::tab_tooltip(host, event.at, event.lines);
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
                press(host, event);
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

    let block = r.block_key(DASHBOARD);
    r.block_container(&block, ModContainer { slots: DASH_SLOTS, faces: std::array::from_fn(|_| Vec::new()), inputs: vec![], outputs: vec![], menu: None, ..Default::default() });
    let be = r.block_entity_type(&crate::mek_id(DASHBOARD)).blocks(&[DASHBOARD]).build();
    r.block_entity_part(&be, Dashboard).expect("mekanism qio dashboard type");
    crate::own_block_part(r, block, Dashboard);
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
    fn an_older_dashboards_grids_find_their_places() {
        let mut items: Vec<Option<char>> = vec![None; DASH_SLOTS];
        // Window 2 was shown; 1 and 3 were stored after it, and the list held copies.
        (items[2], items[CRAFT_GRID + 4], items[CRAFT_RESULT], items[STORED_GRIDS], items[STORED_GRIDS + 17]) = (Some('x'), Some('b'), Some('r'), Some('a'), Some('c'));
        settle_windows(&mut items, 1);
        assert_eq!([items[window_slot(0, 0)], items[window_slot(1, 4)], items[window_slot(2, 8)]], [Some('a'), Some('b'), Some('c')]);
        assert_eq!(items.iter().flatten().count(), 3, "the copies and the result are gone");
        let mut slots: Vec<usize> = (0..3).flat_map(|w| (0..9).map(move |i| window_slot(w, i))).collect();
        slots.dedup();
        assert!(slots.len() == 27 && slots.iter().all(|s| (CRAFT_GRID..DASH_SLOTS).contains(s) && *s != CRAFT_RESULT));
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
        let iron = |q: &str| search_matches(&parse_search(q), "Lingot de fer", "minecraft:iron_ingot", &tags, &["forged by hand".to_owned()]);
        assert!(iron("lingot de") && iron("FER") && iron(""));
        assert!(!iron("iron") && !iron("fer lingot"));
        assert!(iron("@mine") && !iron("@mek"));
        assert!(iron("#ingots") && !iron("#ores"));
        assert!(iron("$forged") && !iron("$cast") && iron("$\"by hand\""));
        assert!(iron("@mine fer") && iron("fer @mine") && !iron("@mek fer"));
        assert!(iron("or|fer") && iron("@mek | #ingots") && !iron("or|cuivre"));
        assert!(iron("(or|fer)") && iron("@(mek|minecraft) 'de fer'") && !iron("'or'"));
        // Unfinished queries: everything, as `ISearchQuery.INVALID`.
        assert!(iron("(or") && iron("\"or") && iron("@"));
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
        crate::gui::assert_slots_inside("qio_importer", IO_SIZE, IO_INVENTORY[1], &io_slots());
        crate::gui::assert_slots_inside("qio_drive_array", ARRAY_SIZE, 124.0, &array_slots());
        crate::gui::assert_slots_inside("qio_redstone_adapter", RA_SIZE, RA_SIZE[1] - 82.0, &RA_SLOTS.map(Some));
        const { assert!(IO_DATA <= 256) };
    }

    #[test]
    fn amounts_are_grouped_by_thousands() {
        assert_eq!([0, 999, 16_000, 1_024_000].map(grouped), ["0", "999", "16,000", "1,024,000"]);
    }
}
