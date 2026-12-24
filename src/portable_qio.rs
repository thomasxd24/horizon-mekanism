//! The portable QIO dashboard (`ItemPortableQIODashboard`, `GuiPortableQIODashboard`): a QIO
//! dashboard in the hand.
//!
//! Its frequency is taken from a QIO block by sneak-using it on the block (its named frequency
//! or frequency item), or from the frequency item in the other hand by sneak-using it in the
//! air. Using it opens Mekanism's dashboard screen (its own menu type, no block): the
//! frequency's items 45 a page, a search field (`GuiQIOItemViewer`: words of the id, `@mod`,
//! `#tag`), sorting by name, count, mod or item id, ascending or descending (`ListSortType`,
//! `SortDirection`), the items and types stored, and three crafting windows (`QIOCraftingWindow`,
//! a tab each) kept in the item (`PortableQIODashboardInventory`).
//!
//! Clicks work as in Mekanism's item viewer: a click on an item puts a stack (right: half) on the
//! cursor, shift-click into the inventory; a click with something on the cursor stores it; a
//! shift-click on an inventory stack stores it. The grid and the inventory take and give the
//! cursor as vanilla slots do; taking the result crafts one (shift: as many as fit), refilling
//! the grid from the frequency.
//!
//! The frequency tab on the right opens the frequency list (`GuiQIOFrequencySelect` from
//! `GuiQIOFrequencyTab`): pick a public or own frequency, type a new name, or leave; the item
//! keeps the pick.
//!
//! Adapted: the crafting windows are tabs beside one grid (Mekanism: floating windows); when the
//! dashboard left the hand before the screen closed, the grids empty into the frequency; drags,
//! number keys and double clicks do nothing; search matches ids, not translated names.

use crate::machine::Stack;
use crate::qio;
use mod_api::{
    Compound, Hand, Host, HostSide, HostTransaction, InteractionResult, ItemPlace, ItemResource, ItemStack, MenuReplace, PayloadCodec, PayloadId, PlayerRef, Registrar, ServerHost, Tag, Text,
    ToClient,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

pub const ID: &str = "mekanism:portable_qio_dashboard";
/// The frequency the dashboard is linked to (`teleporter::frequency` of the item).
pub const LINK: &str = "mekanism:qio_link";
/// The crafting windows' items kept in the item.
pub const GRIDS: &str = "mekanism:qio_crafting_windows";
const VIEW: usize = qio::VIEW;
/// The crafting grid's slots, then its result.
const GRID: std::ops::Range<usize> = VIEW..VIEW + 9;
const RESULT: usize = VIEW + 9;
/// The menu's own slots; the player's inventory follows (27 main, then 9 hotbar).
pub(crate) const SLOTS: usize = RESULT + 1;
const MENU_SLOTS: i32 = SLOTS as i32;
const H: f32 = 280.0;
const INV_Y: f32 = 198.0;
const SEARCH_FIELD: [f32; 4] = [8.0, 4.0, 70.0, 12.0];
/// Buttons: page back and on; sort and crafting windows are `qio`'s ([`qio::SORT_BUTTON`]).
const SEARCH_PREFIX: &str = "search:";

struct Link;
impl mod_api::Component for Link {
    type Value = String;
    fn id(&self) -> &str {
        LINK
    }
    fn decode(&self, value: &Tag) -> Option<String> {
        match value {
            Tag::String(s) => Some(s.to_string_lossy()),
            _ => None,
        }
    }
    fn encode(&self, value: String) -> Tag {
        Tag::String(value.as_str().into())
    }
}

/// An open portable dashboard.
struct Open {
    window: i32,
    freq: String,
    /// The first row of the list shown, of `rows` rows.
    page: usize,
    rows: usize,
    search: String,
    sort: usize,
    descending: bool,
    /// What each view slot shows (the item's key).
    shown: Vec<Option<Compound>>,
    /// The shown crafting window's grid; `windows` holds all three, `active` the shown one.
    grid: Vec<Option<ItemStack>>,
    windows: Vec<Vec<Option<ItemStack>>>,
    active: usize,
    /// The hand holding the dashboard, where the grids go back on closing.
    hand: Hand,
    /// A shift-click fills the crafting window before the frequency
    /// (`PortableQIODashboardInventory.toggleTargetDirection`).
    into_window: bool,
    /// The drag under way: its kind (0 split evenly, 1 one each) and the slots passed over.
    drag: Option<(i32, Vec<i32>)>,
    /// What was last sent (slots, then the info), so an unchanged refresh sends nothing.
    sent: Option<(Vec<Option<ItemStack>>, String)>,
    /// The frequency list's scroll (`frequency_scroll`) in a compound [`crate::frequencies`]
    /// reads, with the named frequency picked.
    freq_nbt: Compound,
}

/// The named frequency a link names (`named|<key>`), else none (an item-slot frequency).
fn named(freq: &str) -> Option<crate::entangloporter::Key> {
    crate::entangloporter::Key::decode(freq.strip_prefix("named|")?).filter(|k| !crate::frequencies::deleted("qio", k))
}

/// The frequency list's data for `viewer`: the picked one from `freq`, the scroll from `nbt`.
fn freq_data(host: &dyn ServerHost, freq: &str, nbt: &Compound, viewer: u128) -> Vec<i32> {
    let mut c = nbt.clone();
    match named(freq) {
        Some(k) => {
            c.insert("frequency".into(), Tag::String(k.encode().as_str().into()));
        }
        None => {
            c.remove(&"frequency".into());
        }
    }
    crate::qio_select::window_data(&c, viewer, [0, 0, 0], &|p| crate::frequencies::player_name(host, p))
}

thread_local! {
    /// Whether the search field (not the frequency name) has the typing.
    static SEARCHING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn freq_window() -> crate::qio_select::Window {
    crate::qio_select::Window { menu: ID, width: qio::WIDTH }
}

struct Grids;
impl mod_api::Component for Grids {
    type Value = Tag;
    fn id(&self) -> &str {
        GRIDS
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

/// The crafting windows saved in a dashboard item: entries of window, slot, item and count.
pub fn read_grids(host: &dyn Host, tag: Option<&Tag>) -> Vec<Vec<Option<ItemStack>>> {
    let mut out = vec![vec![None; 9]; qio::CRAFTING_WINDOWS];
    let Some(Tag::List(list)) = tag else { return out };
    for t in list {
        let Tag::Compound(c) = t else { continue };
        let int = |k: &str| match c.get(&k.into()) {
            Some(Tag::Int(v)) => Some(*v),
            _ => None,
        };
        let (Some(w), Some(slot), Some(n), Some(Tag::Compound(item))) = (int("window"), int("slot"), int("count"), c.get(&"item".into())) else { continue };
        if let Some(cell) = out.get_mut(w as usize).and_then(|g| g.get_mut(slot as usize)) {
            *cell = qio::stack_of(host, item, n.max(1) as u32);
        }
    }
    out
}

pub fn grids_tag(host: &dyn Host, windows: &[Vec<Option<ItemStack>>]) -> Tag {
    let mut list = Vec::new();
    for (w, grid) in windows.iter().enumerate() {
        for (i, st) in grid.iter().enumerate() {
            let Some(st) = st else { continue };
            let Some(item) = qio::key_of(host, st) else { continue };
            let mut c = Compound::new();
            c.insert("window".into(), Tag::Int(w as i32));
            c.insert("slot".into(), Tag::Int(i as i32));
            c.insert("count".into(), Tag::Int(st.count() as i32));
            c.insert("item".into(), Tag::Compound(item));
            list.push(Tag::Compound(c));
        }
    }
    Tag::List(list)
}

/// The saved crafting windows' list also keeps the target direction, as an entry
/// [`read_grids`] passes over.
const INTO_WINDOW: &str = "into_window";

pub fn with_target(mut grids: Tag, into_window: bool) -> Tag {
    if into_window && let Tag::List(list) = &mut grids {
        let mut c = Compound::new();
        c.insert(INTO_WINDOW.into(), Tag::Byte(1));
        list.push(Tag::Compound(c));
    }
    grids
}

pub fn read_target(tag: Option<&Tag>) -> bool {
    matches!(tag, Some(Tag::List(list)) if list.iter().any(|t| matches!(t, Tag::Compound(c) if c.get(&INTO_WINDOW.into()).is_some())))
}

/// Puts `n` of an item into the grid's `slots` (count and room of a slot with the same item or
/// empty; None: another item), onto the same item first, else into empty slots
/// (`MekanismContainer.insertItem`): what each slot gets, and what is left.
pub fn grid_insert(slots: &[Option<(u32, u32)>], mut n: u32) -> (Vec<u32>, u32) {
    let mut gets = vec![0; slots.len()];
    for empty in [false, true] {
        for (i, slot) in slots.iter().enumerate() {
            let Some((has, room)) = *slot else { continue };
            if (has == 0) == empty {
                gets[i] = n.min(room);
                n -= gets[i];
            }
        }
    }
    (gets, n)
}

/// `tryTransferToWindow`: a stack from the inventory into the shown crafting window, unless it is
/// what the window makes; what is left of it.
fn into_grid(host: &dyn Host, uuid: u128, player: PlayerRef, stack: ItemStack) -> Option<ItemStack> {
    let grid = grid_now(uuid);
    let output = player.level(host).and_then(|l| qio::craft_output(host, l, &grid));
    if output.is_some_and(|(out, _)| out.stacks_with(&stack)) {
        return Some(stack);
    }
    let max = max_of(host, &stack);
    let slots: Vec<_> = grid
        .iter()
        .map(|s| match s {
            None => Some((0, max)),
            Some(s) => s.stacks_with(&stack).then(|| (s.count(), max.saturating_sub(s.count()))),
        })
        .collect();
    let (gets, left) = grid_insert(&slots, stack.count());
    with_open(uuid, |o| {
        for (i, n) in gets.iter().enumerate().filter(|(_, n)| **n > 0) {
            let has = o.grid[i].as_ref().map_or(0, |s| s.count());
            o.grid[i] = Some(stack.with_count(has + n));
        }
    });
    some(&stack, left)
}

static OPEN: Mutex<Option<HashMap<u128, Open>>> = Mutex::new(None);

fn with_open<T>(uuid: u128, f: impl FnOnce(&mut Open) -> T) -> Option<T> {
    let mut o = OPEN.lock().ok()?;
    o.as_mut()?.get_mut(&uuid).map(f)
}

/// The inventory slot (0–8 hotbar, 9–35 main) a click on menu slot `slot` names.
pub fn inventory_slot(slot: i32) -> Option<u32> {
    match slot - MENU_SLOTS {
        s @ 0..27 => Some(s as u32 + 9),
        s @ 27..36 => Some(s as u32 - 27),
        _ => None,
    }
}

/// A vanilla pickup click (`AbstractContainerMenu.doClick`, `PICKUP`) in counts: a slot of
/// `slot` items and a cursor of `cursor` (`same`: the same item and components), stack size
/// `max`. What the slot and the cursor hold after, and whether they swapped.
pub fn pickup_counts(slot: u32, cursor: u32, same: bool, right: bool, max: u32) -> (u32, u32, bool) {
    match (slot, cursor) {
        (0, 0) => (0, 0, false),
        (s, 0) => {
            let take = if right { s.div_ceil(2) } else { s };
            (s - take, take, false)
        }
        (0, c) => {
            let put = if right { 1 } else { c.min(max) };
            (put, c - put, false)
        }
        (s, c) if same => {
            let put = (if right { 1 } else { c }).min(max.saturating_sub(s));
            (s + put, c - put, false)
        }
        (s, c) => (c, s, true),
    }
}

/// [`pickup_counts`] on stacks.
pub fn pickup(slot: Option<ItemStack>, cursor: Option<ItemStack>, right: bool, max: impl Fn(&ItemStack) -> u32) -> (Option<ItemStack>, Option<ItemStack>) {
    let n = |s: &Option<ItemStack>| s.as_ref().map_or(0, ItemStack::count);
    let same = matches!((&slot, &cursor), (Some(a), Some(b)) if a.stacks_with(b));
    let Some(kind) = slot.clone().or_else(|| cursor.clone()) else { return (None, None) };
    let (a, b, swapped) = pickup_counts(n(&slot), n(&cursor), same, right, max(&kind));
    if swapped {
        return (cursor, slot);
    }
    let of = |k: u32| (k > 0).then(|| kind.with_count(k));
    (of(a), of(b))
}

fn max_of(host: &dyn Host, stack: &ItemStack) -> u32 {
    host.max_stack_size(stack.item()).unwrap_or(64)
}

/// The rows a frequency shows (id, count, item), then its items, item capacity, types and type
/// capacity.
type Rows = (Vec<(String, u64, Compound)>, u64, u64, usize, usize);

/// The rows the frequency shows: filtered by the search, sorted.
fn rows(host: &dyn ServerHost, freq: &str, search: &str, sort: usize, descending: bool) -> Rows {
    let (all, cap, cap_types) = qio::stored(host, freq);
    let total: u64 = all.iter().map(|(_, n)| n).sum();
    let types = all.len();
    let query = qio::parse_search(search);
    let mut named: Vec<(String, String, u64, Compound)> = all
        .into_iter()
        .filter_map(|(item, n)| {
            let stack = ItemStack::from_nbt(host, &item)?;
            let id = stack.item().id(host);
            let name = qio::sort_name(host, &item);
            (query.is_empty() || qio::search_matches(&query, &name, &id, &crate::filters::item_tags(host, &stack))).then_some((name, id, n, item))
        })
        .collect();
    qio::sort_rows(&mut named, sort, descending);
    let rows: Vec<(String, u64, Compound)> = named.into_iter().map(|(_, id, n, item)| (id, n, item)).collect();
    (rows, total, cap, types, cap_types)
}

/// What the screen shows besides the slots (Mekanism keeps it in the menu's own syncs).
#[derive(PayloadCodec)]
pub struct Info {
    page: i32,
    pages: i32,
    items: String,
    types: String,
    search: String,
    sort: i32,
    descending: bool,
    into_window: bool,
    window: i32,
    /// The frequency list ([`crate::frequencies::window_data`]).
    freq: Vec<i32>,
}

static INFO_TOKEN: OnceLock<ToClient<Info>> = OnceLock::new();
static SHOWN: Mutex<Option<Info>> = Mutex::new(None);

/// Sends the open dashboard's slots and info (after a click, even unchanged: the client may have
/// predicted something else).
fn refresh(host: &mut dyn ServerHost, uuid: u128) {
    send(host, uuid, true);
}

fn send(host: &mut dyn ServerHost, uuid: u128, force: bool) {
    let Some((window, freq, page, search, (sort, descending, into_window), grid, active, freq_nbt)) =
        with_open(uuid, |s| (s.window, s.freq.clone(), s.page, s.search.clone(), (s.sort, s.descending, s.into_window), s.grid.clone(), s.active, s.freq_nbt.clone()))
    else {
        return;
    };
    let Some(player) = host.player(uuid) else { return };
    let (list, total, cap, types, cap_types) = rows(&*host, &freq, &search, sort, descending);
    let page = qio::clamp_row(page, list.len());
    let pages = list.len().div_ceil(qio::COLUMNS).max(1);
    let mut items = vec![None; SLOTS];
    let mut shown = vec![None; VIEW];
    for (i, (_, n, item)) in list.iter().skip(page * qio::COLUMNS).take(VIEW).enumerate() {
        let max = ItemStack::from_nbt(&*host, item).map_or(64, |s| max_of(&*host, &s));
        items[i] = qio::stack_of(&*host, item, (*n).min(u64::from(max)).max(1) as u32);
        shown[i] = Some(item.clone());
    }
    items[GRID].clone_from_slice(&grid);
    if let Some(level) = player.level(&*host) {
        items[RESULT] = qio::craft_output(&*host, level, &grid).map(|(out, _)| out);
    }
    let info = Info {
        page: page as i32,
        pages: pages as i32,
        items: format!("{total} / {cap}"),
        types: format!("{types} / {cap_types}"),
        search,
        sort: sort as i32,
        descending,
        into_window,
        window: active as i32,
        freq: freq_data(&*host, &freq, &freq_nbt, uuid),
    };
    let key = format!("{} {} {} {} {} {} {} {into_window} {} {:?}", info.page, info.pages, info.items, info.types, info.search, info.sort, info.descending, info.window, info.freq);
    let sent = (items.clone(), key);
    let changed = with_open(uuid, |s| {
        s.shown = shown;
        s.page = page;
        s.rows = pages;
        let changed = s.sent.as_ref() != Some(&sent);
        s.sent = Some(sent);
        changed
    });
    if !force && changed != Some(true) {
        return;
    }
    let _ = host.menu_set_items(uuid, window, items);
    if let Some(token) = INFO_TOKEN.get() {
        let _ = token.send(host, player, &info);
    }
}

static MENU_KEY: OnceLock<mod_api::MenuKey> = OnceLock::new();

fn open(host: &mut dyn ServerHost, player: PlayerRef, freq: String, hand: Hand, saved: Option<Tag>) {
    let uuid = player.uuid();
    let key = match MENU_KEY.get() {
        Some(k) => *k,
        None => {
            let Some(k) = host.menu_keys().into_iter().find(|k| k.id(&*host) == ID) else { return };
            *MENU_KEY.get_or_init(|| k)
        }
    };
    let title = Text::translate("item.mekanism.portable_qio_dashboard", vec![]);
    let Ok(Some(window)) = player.open_mod_menu(host, key, title, Vec::new(), None, MenuReplace::CloseFirst) else { return };
    if let Ok(mut o) = OPEN.lock() {
        let windows = read_grids(&*host, saved.as_ref());
        let grid = windows[0].clone();
        let into_window = read_target(saved.as_ref());
        o.get_or_insert_with(HashMap::new).insert(uuid, Open { window, freq, page: 0, rows: 1, search: String::new(), sort: 0, descending: false, shown: vec![None; VIEW], grid, windows, active: 0, hand, into_window, drag: None, sent: None, freq_nbt: Compound::new() });
    }
    refresh(host, uuid);
}

/// Opens the dashboard again at another height, as it was: the item keeps its crafting windows
/// (what [`closed`] does), and the new menu reads them from there.
fn reopen(host: &mut dyn ServerHost, uuid: u128) {
    let Some(Some((freq, hand, page, active, search, sort, descending))) =
        with_open(uuid, |s| Some((s.freq.clone(), s.hand, s.page, s.active, s.search.clone(), s.sort, s.descending)))
    else {
        return;
    };
    let Some(window) = with_open(uuid, |s| s.window) else { return };
    closed_window(host, uuid, window);
    let Some(player) = host.player(uuid) else { return };
    let saved = host
        .living(player.entity())
        .and_then(|l| l.hand_item(&*host, hand))
        .filter(|s| s.item().id(&*host) == ID)
        .and_then(|s| s.get(&Grids));
    open(host, player, freq, hand, saved);
    with_open(uuid, |s| {
        (s.page, s.search, s.sort, s.descending) = (page, search, sort, descending);
        s.windows[s.active] = std::mem::take(&mut s.grid);
        s.grid = s.windows[active].clone();
        s.active = active;
    });
    refresh(host, uuid);
}

/// The cursor of the player's open menu: its place and what it holds.
pub(crate) fn cursor(host: &mut dyn ServerHost, uuid: u128) -> Option<(ItemPlace, Option<ItemStack>)> {
    let menu = host.player(uuid)?.container_menu(&*host)?;
    let place = menu.cursor();
    let held = place.stack(host);
    Some((place, held))
}

/// Puts `stack` on the cursor in place of what it holds.
pub(crate) fn set_cursor(host: &mut dyn ServerHost, place: &ItemPlace, stack: Option<ItemStack>) -> bool {
    let done: Result<(), ()> = host.transaction(|h, tx| {
        if let Some(old) = place.resource(h) {
            let n = place.amount(h);
            if place.extract(h, tx, &old, n) != n {
                return Err(());
            }
        }
        if let Some(s) = &stack
            && place.insert(h, tx, &ItemResource::of(s), s.count()) != s.count()
        {
            return Err(());
        }
        Ok(())
    });
    done.is_ok()
}

/// Stores `stack` in the frequency: what didn't fit.
fn store(host: &mut dyn ServerHost, freq: &str, stack: &ItemStack) -> Option<ItemStack> {
    if freq.is_empty() {
        return Some(stack.clone());
    }
    let Some(key) = qio::key_of(&*host, stack) else { return Some(stack.clone()) };
    let went = (qio::add(host, freq, &key, u64::from(stack.count())) as u32).min(stack.count());
    let left = stack.count() - went;
    (left > 0).then(|| stack.with_count(left))
}

/// One craft from the grid (`QIOCraftingWindow.performCraft`): the output, the grid used and
/// refilled from the frequency, leftovers into it.
fn craft(host: &mut dyn ServerHost, uuid: u128, freq: &str) -> Option<ItemStack> {
    let level = host.player(uuid)?.level(&*host)?;
    let mut grid = with_open(uuid, |s| s.grid.clone())?;
    let (out, remainders) = qio::craft_output(&*host, level, &grid)?;
    let spill = qio::after_craft(&mut grid, &remainders, |held| qio::key_of(&*host, held).is_some_and(|k| qio::remove(host, freq, &k, 1) == 1));
    for r in spill {
        if let Some(left) = store(host, freq, &r)
            && let Some(p) = host.player(uuid)
        {
            let _ = p.give_stack(host, left);
        }
    }
    with_open(uuid, |s| s.grid = grid);
    Some(out)
}

/// `menu_clicked`: a click in an open portable dashboard.
pub fn clicked(host: &mut dyn ServerHost, event: &mut mod_api::MenuClickedEvent) {
    let Some((freq, shown, grid)) = OPEN.lock().ok().and_then(|o| {
        let s = o.as_ref()?.get(&event.uuid)?;
        (s.window == event.window).then(|| (s.freq.clone(), s.shown.clone(), s.grid.clone()))
    }) else {
        return;
    };
    let Some(player) = host.player(event.uuid) else { return };
    let (slot, right, shift) = (event.slot, event.button == 1, event.mode == 1);
    if !matches!(event.mode, 0 | 1) {
        other_click(host, event.uuid, player, &freq, event);
        refresh(host, event.uuid);
        return;
    }
    with_open(event.uuid, |o| o.drag = None);
    let Some((place, held)) = cursor(host, event.uuid) else { return };
    let max = |h: &dyn Host, s: &ItemStack| max_of(h, s);
    if (0..VIEW as i32).contains(&slot) {
        if let Some(c) = held.filter(|_| !shift) {
            // Something carried goes into the frequency (`GuiQIOItemViewer`'s insert).
            let left = store(host, &freq, &c);
            set_cursor(host, &place, left);
        } else if let Some(Some(item)) = shown.get(slot as usize) {
            let stack_max = ItemStack::from_nbt(&*host, item).map_or(64, |s| max(&*host, &s));
            let want = if right && !shift { stack_max.div_ceil(2) } else { stack_max };
            let got = qio::remove(host, &freq, item, u64::from(want)) as u32;
            if got > 0
                && let Some(stack) = qio::stack_of(&*host, item, got)
                && (shift || !set_cursor(host, &place, Some(stack.clone())))
            {
                let _ = player.give_stack(host, stack);
            }
        }
    } else if GRID.contains(&(slot as usize)) {
        let g = slot as usize - GRID.start;
        if shift {
            if let Some(s) = grid[g].clone() {
                let _ = player.give_stack(host, s);
                with_open(event.uuid, |o| o.grid[g] = None);
            }
        } else {
            let (now, carried) = pickup(grid[g].clone(), held, right, |s| max(&*host, s));
            if set_cursor(host, &place, carried) {
                with_open(event.uuid, |o| o.grid[g] = now);
            }
        }
    } else if slot == RESULT as i32 {
        let first = player.level(&*host).and_then(|l| qio::craft_output(&*host, l, &grid)).map(|(out, _)| out);
        let counts: Vec<u32> = grid.iter().map(|s| s.as_ref().map_or(0, |s| s.count())).collect();
        let times = first.as_ref().filter(|_| shift).map_or(1, |out| qio::shift_crafts(&counts, out.count(), max(&*host, out), true));
        for _ in 0..times {
            let Some(level) = player.level(&*host) else { break };
            let Some((out, _)) = qio::craft_output(&*host, level, &grid_now(event.uuid)) else { break };
            if !shift {
                let fits = match &held {
                    None => true,
                    Some(c) => c.stacks_with(&out) && c.count() + out.count() <= max(&*host, c),
                };
                if !fits {
                    break;
                }
            } else if first.as_ref().is_none_or(|f| !f.stacks_with(&out) || f.count() != out.count()) || qio::room_for(&*host, player, &out, max(&*host, &out)) < out.count() {
                break;
            }
            let Some(out) = craft(host, event.uuid, &freq) else { break };
            if shift {
                let _ = player.give_stack(host, out);
            } else {
                let n = held.as_ref().map_or(0, |c| c.count());
                set_cursor(host, &place, Some(out.with_count(out.count() + n)));
            }
        }
    } else if let Some(inv) = inventory_slot(slot) {
        let stack = player.inventory_slots(&*host).and_then(|all| all.into_iter().find(|(i, _)| *i == inv)).map(|(_, s)| s);
        if shift {
            let Some(stack) = stack else { return };
            let left = if with_open(event.uuid, |o| o.into_window) == Some(true) {
                into_grid(&*host, event.uuid, player, stack).and_then(|s| store(host, &freq, &s))
            } else {
                store(host, &freq, &stack).and_then(|s| into_grid(&*host, event.uuid, player, s))
            };
            let _ = player.set_inventory_slot(host, inv, left);
        } else {
            let (now, carried) = pickup(stack, held, right, |s| max(&*host, s));
            if set_cursor(host, &place, carried) {
                let _ = player.set_inventory_slot(host, inv, now);
            }
        }
    }
    refresh(host, event.uuid);
}

fn grid_now(uuid: u128) -> Vec<Option<ItemStack>> {
    with_open(uuid, |s| s.grid.clone()).unwrap_or_default()
}

/// A slot of the open dashboard that holds its own stack: the crafting grid's, the player's.
#[derive(Clone, Copy, PartialEq)]
enum Spot {
    Grid(usize),
    Inventory(u32),
}

fn spot(slot: i32) -> Option<Spot> {
    if usize::try_from(slot).is_ok_and(|s| GRID.contains(&s)) {
        return Some(Spot::Grid(slot as usize - GRID.start));
    }
    inventory_slot(slot).map(Spot::Inventory)
}

fn held_at(host: &dyn Host, uuid: u128, player: PlayerRef, spot: Spot) -> Option<ItemStack> {
    match spot {
        Spot::Grid(g) => grid_now(uuid).get(g).cloned().flatten(),
        Spot::Inventory(i) => player.inventory_slots(host)?.into_iter().find(|(s, _)| *s == i).map(|(_, s)| s),
    }
}

fn put_at(host: &mut dyn ServerHost, uuid: u128, player: PlayerRef, spot: Spot, stack: Option<ItemStack>) -> bool {
    match spot {
        Spot::Grid(g) => with_open(uuid, |o| o.grid[g] = stack).is_some(),
        Spot::Inventory(i) => player.set_inventory_slot(host, i, stack).is_ok(),
    }
}

/// The end of a drag (`AbstractContainerMenu.doClick`, `QUICK_CRAFT`): a cursor of `cursor` over
/// slots of (count, stack size), one each or split evenly. What each holds after, and the cursor.
pub fn drag_counts(cursor: u32, one_each: bool, slots: &[(u32, u32)]) -> (Vec<u32>, u32) {
    let each = if one_each { 1 } else { cursor / (slots.len() as u32).max(1) };
    let mut left = cursor;
    let after = slots
        .iter()
        .map(|&(n, max)| {
            let gets = each.min(max.saturating_sub(n)).min(left);
            left -= gets;
            n + gets
        })
        .collect();
    (after, left)
}

/// A double click (`PICKUP_ALL`): the cursor fills up to `max` from slots of the same item,
/// those with less than a stack first. What each holds after, and the cursor.
pub fn collect_counts(cursor: u32, max: u32, slots: &[u32]) -> (Vec<u32>, u32) {
    let (mut after, mut cursor) = (slots.to_vec(), cursor);
    for full in [false, true] {
        for (n, _) in after.iter_mut().zip(slots).filter(|(_, was)| (**was >= max) == full) {
            let took = (*n).min(max.saturating_sub(cursor));
            *n -= took;
            cursor += took;
        }
    }
    (after, cursor)
}

fn some(stack: &ItemStack, count: u32) -> Option<ItemStack> {
    (count > 0).then(|| stack.with_count(count))
}

/// Number keys (and the off-hand key), drags and double clicks, as vanilla's menu does them for
/// Mekanism's crafting window and inventory slots. The item list takes none of them
/// (`GuiSlotScroll` hears only mouse clicks).
fn other_click(host: &mut dyn ServerHost, uuid: u128, player: PlayerRef, freq: &str, event: &mod_api::MenuClickedEvent) {
    let Some((place, held)) = cursor(host, uuid) else { return };
    match event.mode {
        2 if matches!(event.button, 0..=8 | 40) => {
            let key = Spot::Inventory(event.button as u32);
            let own = held_at(&*host, uuid, player, key);
            if event.slot == RESULT as i32 {
                if own.is_none()
                    && let Some(out) = craft(host, uuid, freq)
                    && !put_at(host, uuid, player, key, Some(out.clone()))
                {
                    let _ = player.give_stack(host, out);
                }
            } else if let Some(at) = spot(event.slot).filter(|s| *s != key) {
                let other = held_at(&*host, uuid, player, at);
                if put_at(host, uuid, player, key, other) && !put_at(host, uuid, player, at, own.clone()) {
                    put_at(host, uuid, player, key, own);
                }
            }
        }
        5 => drag(host, uuid, player, event, (place, held)),
        6 => {
            let Some(held) = held else { return };
            let max = max_of(&*host, &held);
            let mut at: Vec<(Spot, u32)> = Vec::new();
            for s in (GRID.start as i32..MENU_SLOTS + 36).filter_map(spot) {
                if let Some(own) = held_at(&*host, uuid, player, s).filter(|o| o.stacks_with(&held)) {
                    at.push((s, own.count()));
                }
            }
            // The right button collects from the last slot on.
            if event.button == 1 {
                at.reverse();
            }
            let (after, _) = collect_counts(held.count(), max, &at.iter().map(|(_, n)| *n).collect::<Vec<_>>());
            let mut total = held.count();
            for ((s, before), n) in at.into_iter().zip(after) {
                if n != before && put_at(host, uuid, player, s, some(&held, n)) {
                    total += before - n;
                }
            }
            if total != held.count() && !set_cursor(host, &place, some(&held, total)) {
                let _ = player.give_stack(host, held.with_count(total - held.count()));
            }
        }
        _ => {}
    }
}

/// A drag's three steps: the button's low two bits say start, slot or end, the next two how.
fn drag(host: &mut dyn ServerHost, uuid: u128, player: PlayerRef, event: &mod_api::MenuClickedEvent, (place, held): (ItemPlace, Option<ItemStack>)) {
    let (step, kind) = (event.button & 3, (event.button >> 2) & 3);
    if step == 0 {
        with_open(uuid, |o| o.drag = (kind < 2).then(|| (kind, Vec::new())));
        return;
    }
    if step == 1 {
        with_open(uuid, |o| {
            if let Some((k, slots)) = &mut o.drag
                && *k == kind
                && !slots.contains(&event.slot)
            {
                slots.push(event.slot);
            }
        });
        return;
    }
    let (Some(Some((kind, slots))), Some(held)) = (with_open(uuid, |o| o.drag.take()), held) else { return };
    let max = max_of(&*host, &held);
    let mut at: Vec<(Spot, u32)> = Vec::new();
    for s in slots.into_iter().filter_map(spot) {
        let own = held_at(&*host, uuid, player, s);
        // No more slots than items, only empty ones or the same item's.
        if at.len() < held.count() as usize && own.as_ref().is_none_or(|o| o.stacks_with(&held)) {
            at.push((s, own.map_or(0, |o| o.count())));
        }
    }
    let (after, left) = drag_counts(held.count(), kind == 1, &at.iter().map(|(_, n)| (*n, max)).collect::<Vec<_>>());
    if left == held.count() || !set_cursor(host, &place, some(&held, left)) {
        return;
    }
    let mut back = 0;
    for ((s, before), n) in at.into_iter().zip(after) {
        if n != before && !put_at(host, uuid, player, s, some(&held, n)) {
            back += n - before;
        }
    }
    if back > 0 {
        set_cursor(host, &place, some(&held, left + back));
    }
}

/// A typed search (`mekanism:text_entry`, prefixed `search:`), or a new frequency name
/// (`public:`, `trusted:` or `private:`).
pub fn set_search(host: &mut dyn ServerHost, player: u128, _: [i32; 3], text: &str) {
    if !text.starts_with(SEARCH_PREFIX)
        && let Some(key) = crate::frequencies::parse(text, player)
    {
        crate::frequencies::add("qio", &key, player);
        set_link(host, player, Some(crate::frequencies::link(&key)));
        return;
    }
    if let Some((sort, descending)) = qio::parse_sort(text) {
        with_open(player, |s| (s.sort, s.descending) = (sort, descending));
        refresh(host, player);
        return;
    }
    let query = text.strip_prefix(SEARCH_PREFIX).unwrap_or(text).trim().to_lowercase();
    if with_open(player, |s| {
        s.search = query;
        s.page = 0;
    })
    .is_some()
    {
        refresh(host, player);
    }
}

/// Puts the open dashboard on `freq` (none: off any), in the menu and the item in the hand.
fn set_link(host: &mut dyn ServerHost, uuid: u128, freq: Option<String>) {
    let Some((hand, old)) = with_open(uuid, |s| (s.hand, s.freq.clone())) else { return };
    // The grids stay with the dashboard; the list shows the new frequency.
    with_open(uuid, |s| {
        s.freq = freq.clone().unwrap_or_default();
        s.page = 0;
    });
    if let Some(player) = host.player(uuid)
        && let Some(living) = host.living(player.entity())
        && let Some(mut stack) = living.hand_item(&*host, hand)
        && stack.item().id(&*host) == ID
        && stack.get(&Link).unwrap_or_default() == old
    {
        match &freq {
            Some(f) => {
                let _ = stack.set(&Link, f.clone());
            }
            None => stack.remove(&Link),
        }
        let _ = living.set_hand_item(host, hand, Some(stack));
    }
    refresh(host, uuid);
}

/// Every half second the open dashboards show the frequency as it is now (Mekanism syncs the
/// item list live).
pub fn tick(host: &mut dyn ServerHost) {
    static TICKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if !TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed).is_multiple_of(10) {
        return;
    }
    let open: Vec<u128> = OPEN.lock().ok().and_then(|o| o.as_ref().map(|m| m.keys().copied().collect())).unwrap_or_default();
    for uuid in open {
        send(host, uuid, false);
    }
}

/// `menu_closed`: the crafting windows go back into the dashboard in the hand; when it left the
/// hand, into the frequency (else the inventory).
pub fn closed(host: &mut dyn ServerHost, event: &mod_api::MenuClosedEvent) {
    closed_window(host, event.uuid, event.window);
}

fn closed_window(host: &mut dyn ServerHost, uuid: u128, window: i32) {
    let Some(mut open) = OPEN.lock().ok().and_then(|mut o| {
        let m = o.as_mut()?;
        m.get(&uuid).is_some_and(|s| s.window == window).then(|| m.remove(&uuid)).flatten()
    }) else {
        return;
    };
    open.windows[open.active] = std::mem::take(&mut open.grid);
    if let Some(player) = host.player(uuid)
        && let Some(living) = host.living(player.entity())
        && let Some(mut stack) = living.hand_item(&*host, open.hand)
        && stack.item().id(&*host) == ID
        && stack.get(&Link).unwrap_or_default() == open.freq
    {
        let tag = with_target(grids_tag(&*host, &open.windows), open.into_window);
        if stack.set(&Grids, tag).is_ok() && living.set_hand_item(host, open.hand, Some(stack)).is_ok() {
            return;
        }
    }
    for stack in open.windows.into_iter().flatten().flatten() {
        if let Some(left) = store(host, &open.freq, &stack)
            && let Some(p) = host.player(uuid)
        {
            let _ = p.give_stack(host, left);
        }
    }
}

/// The rows the open dashboard was laid out with (`qio::rows_for`).
static ROWS: AtomicUsize = AtomicUsize::new(qio::MAX_ROWS);

fn slot_positions(rows: usize) -> Vec<Option<[f32; 2]>> {
    let up = qio::lift(rows);
    let mut s = qio::view_slots(rows);
    s.extend(qio::grid(8.0, 136.0 - up, 3, 9));
    s.push(Some([100.0, 154.0 - up]));
    s
}

/// The screen (`GuiPortableQIODashboard`).
struct Screen;

#[mod_api::horizon_part]
impl mod_api::MenuPart for Screen {
    fn menu_screen(&self, _: &dyn mod_api::ClientHost, _: &mut mod_api::MenuScreenEvent<'_>) -> Option<mod_api::Screen> {
        qio::screen_opened();
        let rows = qio::rows_now();
        ROWS.store(rows, Ordering::Relaxed);
        let up = qio::lift(rows);
        Some(mod_api::Screen { width: qio::WIDTH, height: H - up, slots: crate::machine::screen_slots(slot_positions(rows)), inventory_x: 8.0, inventory_y: INV_Y - up, own_background: true, own_labels: true, ..Default::default() })
    }

    fn menu_screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::MenuScreenClickEvent<'_>) -> Option<i32> {
        SEARCHING.with(|s| s.set(false));
        let freq = SHOWN.lock().unwrap().as_ref().map(|i| i.freq.clone()).unwrap_or_default();
        if let Some(b) = freq_window().click(event.at, event.right, &freq) {
            return Some(b);
        }
        if crate::mb_screen::inside(event.at, SEARCH_FIELD) {
            SEARCHING.with(|s| s.set(true));
            qio::focus_search(ID);
            return Some(crate::sides::button::NOTHING);
        }
        crate::text_input::set_focus(ID, false);
        let rows = ROWS.load(Ordering::Relaxed);
        qio::controls_click(host, event.at, rows).or_else(|| crate::qio_scroll::click(host, event.at, rows))
    }

    fn menu_screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::MenuScreenTooltipEvent<'_>) {
        let guard = SHOWN.lock().unwrap();
        let (sort, descending, into_window) = guard.as_ref().map_or((0, false, false), |i| (i.sort, i.descending, i.into_window));
        let freq = guard.as_ref().map(|i| i.freq.clone()).unwrap_or_default();
        drop(guard);
        freq_window().tooltip(host, event.at, &freq, event.lines);
        qio::auto_focus_tooltip(host, event.at, event.lines);
        qio::target_tooltip(host, event.at, into_window, event.lines);
        crate::qio_scroll::tooltip(host, event.at, ROWS.load(Ordering::Relaxed), event.lines);
        let at = [event.at[0], event.at[1] + qio::lift(ROWS.load(Ordering::Relaxed))];
        qio::sort_and_window_tooltip(host, at, sort, descending, event.lines);
    }

    fn menu_screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let rows = ROWS.load(Ordering::Relaxed);
        let slots = slot_positions(rows);
        let up = qio::lift(rows);
        let low = [ox, oy - up];
        crate::gui::background(&mut *event.draw, event.origin, [qio::WIDTH, H - up], &slots, |i| if i == RESULT { crate::gui::SlotKind::Output } else { crate::gui::SlotKind::Extra }, [8.0, INV_Y - up]);
        let draw = &mut *event.draw;
        crate::text_input::attach(ID, [0, 0, 0], 2 * crate::filters::TEXT_SLOTS, crate::frequencies::valid_char);
        if let Some(focus) = qio::opening(host) {
            SEARCHING.with(|s| s.set(focus));
            if focus {
                qio::focus_search(ID);
            }
        }
        qio::auto_focus_tab(host, draw, event.origin);
        qio::send_sort(host, ID, [0, 0, 0]);
        let guard = SHOWN.lock().unwrap();
        let info = guard.as_ref();
        qio::target_tab(draw, event.origin, info.is_some_and(|i| i.into_window));
        let (typed, focused) = crate::text_input::shown(ID);
        let focused = focused && SEARCHING.with(std::cell::Cell::get);
        let f = [ox + SEARCH_FIELD[0], oy + SEARCH_FIELD[1], SEARCH_FIELD[2], SEARCH_FIELD[3]];
        draw.fill(f, if focused { 0xFF_FF_FF_FF } else { 0xFF_A0_A0_A0 });
        draw.fill([f[0] + 1.0, f[1] + 1.0, f[2] - 2.0, f[3] - 2.0], 0xFF_00_00_00);
        let saved = info.map(|i| i.search.clone()).unwrap_or_default();
        let text = if focused {
            typed
        } else if saved.is_empty() {
            host.translate("qio.mekanism.list_search").unwrap_or_else(|| "Search:".into())
        } else {
            saved
        };
        crate::text_input::draw_text(draw, &text, focused, f, [3.0, 3.0], 0.65, 0xFF_E0_E0_E0);
        if let Some(i) = info {
            crate::qio_scroll::draw(host, draw, event.origin, ID, i.page, i.pages, rows);
            let items = host.translate("qio.mekanism.items").unwrap_or_else(|| "Items".into());
            let types = host.translate("qio.mekanism.types").unwrap_or_else(|| "Types".into());
            draw.text_scaled(&format!("{items}: {}", i.items), [ox + 8.0, low[1] + 116.0], 0xFF_40_40_40, false, 0.7);
            draw.text_scaled(&format!("{types}: {}", i.types), [ox + 8.0, low[1] + 124.0], 0xFF_40_40_40, false, 0.7);
        }
        crate::gui::progress(draw, [ox + 66.0, low[1] + 154.0], 0.0);
        qio::dashboard_labels(host, draw, low);
        if let Some(i) = info {
            qio::draw_sort_and_windows(host, draw, low, i.sort, i.descending, i.window);
            freq_window().draw(host, draw, event.origin, &i.freq);
        }
    }

    fn menu_button_click(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonClickEvent<'_>) {
        let uuid = event.context.player;
        let id = event.context.id;
        if crate::qio_select::is_button(id) {
            // The frequency select window (`GuiQIOItemFrequencySelect`): mode, scroll, leave,
            // pick, delete or colour.
            let Some((mut nbt, freq)) = with_open(uuid, |s| (s.freq_nbt.clone(), s.freq.clone())) else { return };
            let before = named(&freq);
            if let Some(k) = &before {
                nbt.insert("frequency".into(), Tag::String(k.encode().as_str().into()));
            }
            if crate::qio_select::press(&mut nbt, id, uuid, uuid) {
                let picked = crate::frequencies::of(&nbt);
                nbt.remove(&"frequency".into());
                with_open(uuid, |s| s.freq_nbt = nbt);
                // Deleting another than the picked one keeps the link (or the item-slot one).
                if id == 199 || picked != before {
                    set_link(host, uuid, picked.map(|k| crate::frequencies::link(&k)));
                } else {
                    refresh(host, uuid);
                }
            }
            return;
        }
        if id == crate::qio_scroll::REOPEN {
            reopen(host, uuid);
            return;
        }
        let done = with_open(uuid, |s| match event.context.id {
            qio::TARGET_BUTTON => s.into_window = !s.into_window,
            id if (qio::WINDOW_BUTTON..qio::WINDOW_BUTTON + qio::CRAFTING_WINDOWS as i32).contains(&id) => {
                let to = (id - qio::WINDOW_BUTTON) as usize;
                s.windows[s.active] = std::mem::take(&mut s.grid);
                s.grid = s.windows[to].clone();
                s.active = to;
            }
            id => s.page = crate::qio_scroll::asked(id, s.rows).unwrap_or(s.page),
        });
        if done.is_some() {
            refresh(host, uuid);
        }
    }
}

struct Portable;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Portable {
    /// Sneak-used on a QIO block: takes that block's frequency.
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.entity().is_crouching(&*host) != Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        let freq = qio::block_frequency(&*host, level, event.pos)?;
        let mut stack = event.stack.clone();
        stack.set(&Link, freq).ok()?;
        let living = host.living(player.entity())?;
        let _ = living.set_hand_item(host, event.hand, Some(stack));
        crate::configurator::actionbar(host, player, "{\"translate\":\"qio.mekanism.set_frequency\",\"color\":\"green\"}");
        Some(InteractionResult::Success)
    }

    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return Some(InteractionResult::Consume) };
        let player = host.player(event.player)?;
        let living = host.living(player.entity())?;
        if player.entity().is_crouching(&*host) == Some(true) {
            // Link to the frequency of the item in the other hand.
            let other = if event.hand == Hand::Main { Hand::Off } else { Hand::Main };
            let freq_item = living.hand_item(&*host, other)?;
            let freq = crate::teleporter::frequency(&*host, &freq_item);
            let mut stack = event.stack.clone();
            stack.set(&Link, freq).ok()?;
            let _ = living.set_hand_item(host, event.hand, Some(stack));
            crate::configurator::actionbar(host, player, "{\"translate\":\"qio.mekanism.set_frequency\",\"color\":\"green\"}");
            return Some(InteractionResult::SuccessServer);
        }
        // Without one, or with one deleted or no longer theirs, it opens to pick one.
        let usable = |f: &String| named(f).is_none_or(|k| k.usable_by(event.player) && crate::frequencies::all("qio").contains(&k));
        let freq = event.stack.get(&Link).filter(usable).unwrap_or_default();
        let saved = event.stack.get(&Grids);
        open(host, player, freq, event.hand, saved);
        Some(InteractionResult::SuccessServer)
    }
}

pub fn register(r: &mut dyn Registrar) {
    let key = r.item_key(ID);
    r.item_part(key, Portable);
    r.menu_part(ID, Screen);
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Info>(PayloadId("mekanism:portable_qio_info".into()), |info, _| {
        *SHOWN.lock().unwrap() = Some(info);
        Ok(())
    });
    let _ = INFO_TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_clicks_map_to_slots() {
        assert_eq!(SLOTS, 55);
        assert_eq!(slot_positions(qio::MAX_ROWS).len(), SLOTS);
        assert_eq!(inventory_slot(54), None);
        assert_eq!(inventory_slot(55), Some(9));
        assert_eq!(inventory_slot(81), Some(35));
        assert_eq!(inventory_slot(82), Some(0));
        assert_eq!(inventory_slot(90), Some(8));
        assert_eq!(inventory_slot(91), None);
    }

    #[test]
    fn clicks_pick_up_put_down_merge_and_swap() {
        assert_eq!(pickup_counts(10, 0, false, false, 64), (0, 10, false));
        assert_eq!(pickup_counts(9, 0, false, true, 64), (4, 5, false), "right takes the bigger half");
        assert_eq!(pickup_counts(0, 70, false, false, 64), (64, 6, false));
        assert_eq!(pickup_counts(0, 5, false, true, 64), (1, 4, false));
        assert_eq!(pickup_counts(60, 10, true, false, 64), (64, 6, false));
        assert_eq!(pickup_counts(60, 10, true, true, 64), (61, 9, false));
        assert_eq!(pickup_counts(3, 7, false, false, 64), (7, 3, true));
    }

    #[test]
    fn every_row_count_lays_out_every_slot() {
        for rows in qio::MIN_ROWS..=qio::MAX_ROWS {
            assert_eq!(slot_positions(rows).len(), SLOTS);
        }
    }

    #[test]
    fn drags_split_the_cursor() {
        assert_eq!(grid_insert(&[Some((0, 64)), None, Some((60, 4))], 10), (vec![6, 0, 4], 0));
        assert_eq!(grid_insert(&[None, Some((64, 0))], 10), (vec![0, 0], 10));
        assert!(read_target(Some(&with_target(Tag::List(Vec::new()), true))) && !read_target(Some(&with_target(Tag::List(Vec::new()), false))));
        assert_eq!(drag_counts(10, false, &[(0, 64), (0, 64), (0, 64)]), (vec![3, 3, 3], 1));
        assert_eq!(drag_counts(10, true, &[(5, 64), (0, 64)]), (vec![6, 1], 8));
        assert_eq!(drag_counts(64, false, &[(60, 64), (0, 64)]), (vec![64, 32], 28));
        assert_eq!(drag_counts(5, false, &[(0, 64)]), (vec![5], 0));
    }

    #[test]
    fn double_clicks_collect_small_stacks_first() {
        assert_eq!(collect_counts(1, 64, &[64, 10, 20]), (vec![31, 0, 0], 64));
        assert_eq!(collect_counts(60, 64, &[3, 10]), (vec![0, 9], 64));
        assert_eq!(collect_counts(64, 64, &[3]), (vec![3], 64));
    }
}
