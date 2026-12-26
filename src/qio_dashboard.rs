//! The server's side of both QIO dashboards (`QIOItemViewerContainer`): the block's
//! (`QIODashboardContainer`) and the portable one's (`PortableQIODashboardContainer`). The screen
//! is `qio_viewer.rs`.
//!
//! Each viewer has a menu of its own whose slots are the three crafting windows (`QIOCraftingWindow`:
//! nine inputs and the output each) before the player's inventory. The windows' items stay in the
//! holder (`IQIOCraftingWindowHolder`): the block's slots, or the item in the hand, so two players
//! at one block share its windows and nothing else. The frequency's items go by payload
//! (`PacketBatchItemViewerSync`, `PacketUpdateItemViewer`): whole when the screen opens, then what
//! changed; sorting and searching are the client's.

use crate::entity_data::EntityData;
use crate::machine::Stack;
use crate::{portable_qio, qio};
use mod_api::{
    Compound, GameRuleValue, Hand, Host, HostTransaction, ItemPlace, ItemStack, LevelRef, MenuReplace, PayloadCodec, PayloadId, PlayerRef, RecipeMatch, RecipeTransferResult, Registrar, ServerHost,
    Tag, Text, ToClient, ToServer,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

/// `IQIOCraftingWindowHolder.MAX_CRAFTING_WINDOWS`.
pub const WINDOWS: usize = 3;
/// `QIOCraftingWindow.SLOTS_PER_WINDOW`.
pub const INPUTS: usize = 9;
/// A window's slots in the menu: its inputs, then its output.
pub const PER_WINDOW: usize = INPUTS + 1;
/// The menu's own slots; the player's inventory follows (27 main, then 9 hotbar).
pub const SLOTS: usize = WINDOWS * PER_WINDOW;
/// `DOUBLE_CLICK_TRANSFER_DURATION`: 20 ticks.
const DOUBLE_CLICK: u32 = 20;

/// A crafting window's inputs.
pub type Grid = Vec<Option<ItemStack>>;

// ------------------------------------------------------------------ payloads

/// One item type of the frequency: the viewer's number for it, the item when it is new, and how
/// many there are now (0: gone).
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Row {
    pub id: i32,
    pub item: String,
    pub count: i64,
}

/// What changed in the list; `reset` empties it first.
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Rows {
    pub window: i32,
    pub reset: bool,
    pub rows: Vec<Row>,
}

/// What the screen shows besides items.
#[derive(PayloadCodec, Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub window: i32,
    /// The frequency's name; without one `linked` is false.
    pub name: String,
    pub linked: bool,
    pub capacity: i64,
    pub types: i32,
    /// A shift-click fills the selected crafting window before the frequency.
    pub into_window: bool,
}

/// What the player did on the screen.
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Act {
    pub window: i32,
    pub op: i32,
    pub a: i32,
    pub b: i32,
}

/// [`Act::op`]s.
pub mod op {
    /// A click in the list, on the row `a` (-1: on none), with the mouse button `b`
    /// (`PacketQIOItemViewerSlotTake`, `PacketQIOItemViewerSlotPlace`).
    pub const LIST: i32 = 0;
    /// `PacketQIOItemViewerSlotShiftTake`: a stack of the row `a` into the inventory.
    pub const SHIFT_TAKE: i32 = 1;
    /// `PacketWindowSelect`: the crafting window `a` has the focus (-1: none).
    pub const SELECT: i32 = 3;
    /// `PacketGuiInteract` (`TARGET_DIRECTION_BUTTON`).
    pub const TARGET: i32 = 4;
    /// `PacketQIOClearCraftingWindow`: window `a`, into the inventory when `b` is 1.
    pub const CLEAR: i32 = 5;
    /// The frequency tab.
    pub const FREQUENCY: i32 = 7;
    /// The screen is to be laid out anew (`recreateViewer`).
    pub const REOPEN: i32 = 8;
    /// What a recipe viewer's transfer leaves in the grid goes to the inventory first when `a` is
    /// 1 (`qioRejectsToInventory`).
    pub const REJECTS: i32 = 9;
}

static ROWS_TOKEN: OnceLock<ToClient<Rows>> = OnceLock::new();
static INFO_TOKEN: OnceLock<ToClient<Info>> = OnceLock::new();
static ACT_TOKEN: OnceLock<ToServer<Act>> = OnceLock::new();

pub fn act(host: &mut dyn mod_api::ClientHost, act: &Act) {
    if let Some(token) = ACT_TOKEN.get() {
        let _ = token.send(host, act);
    }
}

// ------------------------------------------------------------------ holders

/// What the crafting windows belong to (`IQIOCraftingWindowHolder`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Block(String, [i32; 3]),
    /// The dashboard in the viewer's hand.
    Item(Hand),
}

impl Holder {
    fn entity(&self, host: &dyn ServerHost) -> Option<mod_api::BlockEntityRef> {
        let Self::Block(dimension, pos) = self else { return None };
        host.block_entity(host.level(dimension)?, *pos)
    }

    /// The link of the frequency it is on.
    fn frequency(&self, host: &dyn ServerHost, uuid: u128) -> Option<String> {
        match self {
            Self::Block(..) => qio::freq_in(&self.entity(host)?.data(host)?),
            Self::Item(hand) => portable_qio::key_in(host, uuid, *hand).map(|k| crate::frequencies::link(&k)),
        }
    }

    /// The three windows' inputs.
    fn grids(&self, host: &dyn ServerHost, uuid: u128) -> Vec<Grid> {
        match self {
            Self::Block(..) => {
                let entity = self.entity(host);
                let slot = |w, i| entity.and_then(|e| e.item_slot(host, qio::window_slot(w, i) as u32).ok().flatten());
                (0..WINDOWS).map(|w| (0..INPUTS).map(|i| slot(w, i)).collect()).collect()
            }
            Self::Item(hand) => portable_qio::windows(host, uuid, *hand),
        }
    }

    fn set_grid(&self, host: &mut dyn ServerHost, uuid: u128, w: usize, grid: &[Option<ItemStack>]) -> bool {
        match self {
            Self::Block(..) => {
                let Some(entity) = self.entity(host) else { return false };
                let done: Result<(), ()> = host.transaction(|h, tx| {
                    for (i, stack) in grid.iter().enumerate() {
                        let slot = qio::window_slot(w, i) as u32;
                        if entity.item_slot(&*h, slot).ok().flatten() != *stack && !entity.set_item_slot(h, tx, slot, stack.clone()).unwrap_or(false) {
                            return Err(());
                        }
                    }
                    Ok(())
                });
                done.is_ok()
            }
            Self::Item(hand) => {
                let mut all = self.grids(host, uuid);
                all[w] = grid.to_vec();
                portable_qio::set_windows(host, uuid, *hand, &all).is_some()
            }
        }
    }

    /// `!shiftClickIntoFrequency()`.
    fn window_first(&self, host: &dyn ServerHost, uuid: u128) -> bool {
        match self {
            Self::Block(..) => self.entity(host).and_then(|e| e.data(host)).is_some_and(|n| qio::into_window(&n)),
            Self::Item(hand) => portable_qio::into_window(host, uuid, *hand),
        }
    }

    /// `toggleTargetDirection`.
    fn toggle_target(&self, host: &mut dyn ServerHost, uuid: u128) {
        let now = !self.window_first(host, uuid);
        match self {
            Self::Block(..) => {
                if let Some(entity) = self.entity(host) {
                    let _ = entity.merge(host, qio::into_window_tag(now));
                }
            }
            Self::Item(hand) => {
                let _ = portable_qio::set_into_window(host, uuid, *hand, now);
            }
        }
    }

    /// Whether the player may still use it (`stillValid`, and the dashboard still in the hand).
    fn valid(&self, host: &mut dyn ServerHost, uuid: u128) -> bool {
        match self {
            Self::Block(dimension, pos) => {
                let Some(level) = host.level(dimension) else { return false };
                if host.player(uuid).and_then(|p| p.level(&*host)) != Some(level) || !is_dashboard(&*host, level, *pos) {
                    return false;
                }
                let Some(nbt) = self.entity(host).and_then(|e| e.data(&*host)) else { return false };
                crate::security::can_access(host, &crate::personal::Security::read(&nbt), uuid)
            }
            Self::Item(hand) => portable_qio::holds(host, uuid, *hand),
        }
    }
}

// ------------------------------------------------------------------ open screens

struct Open {
    window: i32,
    holder: Holder,
    /// The crafting window with the focus (`getSelectedCraftingGrid`).
    selected: Option<usize>,
    /// The drag under way: its kind (0 split evenly, 1 one each) and the slots passed over.
    drag: Option<(i32, Vec<i32>)>,
    /// The slots and the info last sent.
    slots: Option<Vec<Option<ItemStack>>>,
    info: Option<Info>,
    /// The numbers of the item types sent, by their text, and by number the item and its count.
    ids: HashMap<String, i32>,
    items: Vec<(Compound, u64)>,
    /// Nothing of the list was sent yet.
    fresh: bool,
    rejects: bool,
    /// `setTransferTracker`: the slot last emptied by a shift-click, what was in it, and when.
    last: Option<(i32, ItemStack, u32)>,
}

impl Open {
    fn new(window: i32, holder: Holder) -> Self {
        Self { window, holder, selected: None, drag: None, slots: None, info: None, ids: HashMap::new(), items: Vec::new(), fresh: true, rejects: false, last: None }
    }
}

/// What came in since the last tick: a payload handler can't reach the player's cursor.
static ACTS: Mutex<Vec<(u128, Act)>> = Mutex::new(Vec::new());
static OPEN: Mutex<Option<HashMap<u128, Open>>> = Mutex::new(None);
static TICKS: AtomicU32 = AtomicU32::new(0);

fn with_open<T>(uuid: u128, f: impl FnOnce(&mut Open) -> T) -> Option<T> {
    OPEN.lock().ok()?.as_mut()?.get_mut(&uuid).map(f)
}

fn holder_of(uuid: u128) -> Option<Holder> {
    with_open(uuid, |o| o.holder.clone())
}

static MENU_KEYS: [OnceLock<mod_api::MenuKey>; 2] = [const { OnceLock::new() }; 2];

/// Opens the screen on `holder`; `replace` in place of one the player already has.
fn open(host: &mut dyn ServerHost, uuid: u128, holder: Holder, replace: MenuReplace) -> Option<i32> {
    let (id, cell, title, pos) = match &holder {
        Holder::Block(_, pos) => (qio::DASHBOARD, &MENU_KEYS[0], "block.mekanism.qio_dashboard", Some(*pos)),
        Holder::Item(_) => (portable_qio::ID, &MENU_KEYS[1], "item.mekanism.portable_qio_dashboard", None),
    };
    let key = match cell.get() {
        Some(k) => *k,
        None => {
            let k = host.menu_keys().into_iter().find(|k| k.id(&*host) == id)?;
            *cell.get_or_init(|| k)
        }
    };
    let player = host.player(uuid)?;
    let window = player.open_mod_menu(host, key, Text::translate(title, vec![]), Vec::new(), pos, replace).ok()??;
    OPEN.lock().ok()?.get_or_insert_with(HashMap::new).insert(uuid, Open::new(window, holder));
    send(host, uuid, true);
    Some(window)
}

/// The dashboard in `hand`.
pub fn open_item(host: &mut dyn ServerHost, uuid: u128, hand: Hand) -> Option<()> {
    open(host, uuid, Holder::Item(hand), MenuReplace::CloseFirst).map(|_| ())
}

static BLOCK: OnceLock<mod_api::BlockKey> = OnceLock::new();

fn is_dashboard(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    BLOCK.get().is_some_and(|b| level.block(host, pos) == Some(*b))
}

/// The dashboard at `pos` in `level`, when there is one.
pub fn open_block(host: &mut dyn ServerHost, uuid: u128, level: LevelRef, pos: [i32; 3]) -> Option<()> {
    if !is_dashboard(&*host, level, pos) {
        return None;
    }
    let dimension = level.dimension_id().to_owned();
    let _ = open(host, uuid, Holder::Block(dimension, pos), MenuReplace::CloseFirst);
    Some(())
}

/// `recreateViewer`: the same screen laid out anew, with what was on the cursor.
fn reopen(host: &mut dyn ServerHost, uuid: u128) {
    let Some(old) = OPEN.lock().ok().and_then(|mut o| o.as_mut()?.remove(&uuid)) else { return };
    let held = portable_qio::cursor(host, uuid).and_then(|(place, held)| held.filter(|_| portable_qio::set_cursor(host, &place, None)));
    let opened = open(host, uuid, old.holder, MenuReplace::InPlace);
    with_open(uuid, |o| (o.selected, o.rejects, o.last) = (old.selected, old.rejects, old.last));
    let Some(held) = held else { return };
    let placed = opened.is_some() && portable_qio::cursor(host, uuid).is_some_and(|(place, _)| portable_qio::set_cursor(host, &place, Some(held.clone())));
    if !placed && let Some(p) = host.player(uuid) {
        let _ = p.give_stack(host, held);
    }
}

/// `menu_closed`: the windows' items stay where they are.
pub fn closed(event: &mod_api::MenuClosedEvent) {
    if let Ok(mut open) = OPEN.lock()
        && let Some(all) = open.as_mut()
        && all.get(&event.uuid).is_some_and(|o| o.window == event.window)
    {
        all.remove(&event.uuid);
    }
}

/// Every server tick: a screen whose dashboard is gone closes; every fifth one the lists follow
/// their frequencies.
pub fn tick(host: &mut dyn ServerHost) {
    let acts = ACTS.lock().map(|mut a| std::mem::take(&mut *a)).unwrap_or_default();
    for (uuid, act) in acts {
        let _ = acted(host, uuid, &act);
    }
    let now = TICKS.fetch_add(1, Ordering::Relaxed);
    let all: Vec<(u128, Holder)> = OPEN.lock().ok().and_then(|o| o.as_ref().map(|m| m.iter().map(|(u, o)| (*u, o.holder.clone())).collect())).unwrap_or_default();
    for (uuid, holder) in all {
        if !holder.valid(host, uuid) {
            host.close_menu(uuid);
        } else if now.is_multiple_of(5) {
            send(host, uuid, false);
        }
    }
}

/// An item type's saved form as text; a plain item's without asking the game.
fn text_of(host: &dyn Host, item: &Compound) -> Option<String> {
    match item.get(&"id".into()) {
        Some(Tag::String(id)) if !item.contains_key(&"components".into()) => Some(format!("{{count:1,id:\"{}\"}}", id.to_string_lossy())),
        _ => crate::sorter_filters::one(host, &ItemStack::from_nbt(host, item)?),
    }
}

/// How many rows and how much text one payload carries.
const CHUNK: (usize, usize) = (400, 60_000);

/// Splits `rows` into payloads.
fn chunks(rows: Vec<Row>) -> Vec<Vec<Row>> {
    let mut out = vec![Vec::new()];
    let mut size = 0;
    for row in rows {
        size += row.item.len();
        if out.last().is_some_and(|l| l.len() >= CHUNK.0 || !l.is_empty() && size > CHUNK.1) {
            out.push(Vec::new());
            size = row.item.len();
        }
        out.last_mut().expect("one at least").push(row);
    }
    out
}

/// Sends the open screen what changed; with `force` its slots in any case, as the client may
/// have guessed something else after a click.
fn send(host: &mut dyn ServerHost, uuid: u128, force: bool) {
    let Some((window, holder)) = with_open(uuid, |o| (o.window, o.holder.clone())) else { return };
    let Some(player) = host.player(uuid) else { return };
    let freq = holder.frequency(host, uuid);
    let (list, capacity, types) = freq.as_deref().map(|f| qio::stored(&*host, f)).unwrap_or_default();
    // The list.
    let texts: Vec<(String, Compound, u64)> = list.into_iter().filter_map(|(item, n)| Some((text_of(&*host, &item)?, item, n))).collect();
    let (rows, reset) = with_open(uuid, |o| {
        let reset = std::mem::take(&mut o.fresh);
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for (text, item, n) in texts {
            let known = o.ids.get(&text).copied();
            let id = known.unwrap_or_else(|| {
                o.items.push((item, 0));
                let id = o.items.len() as i32 - 1;
                o.ids.insert(text.clone(), id);
                id
            });
            seen.insert(id);
            let had = std::mem::replace(&mut o.items[id as usize].1, n);
            if known.is_none() || had != n {
                rows.push(Row { id, item: if known.is_none() { text } else { String::new() }, count: n.min(i64::MAX as u64) as i64 });
            }
        }
        for (id, (_, n)) in o.items.iter_mut().enumerate() {
            if *n > 0 && !seen.contains(&(id as i32)) {
                *n = 0;
                rows.push(Row { id: id as i32, item: String::new(), count: 0 });
            }
        }
        (rows, reset)
    })
    .unwrap_or_default();
    if let Some(token) = ROWS_TOKEN.get().filter(|_| reset || !rows.is_empty()) {
        for (i, rows) in chunks(rows).into_iter().enumerate() {
            let _ = token.send(host, player, &Rows { window, reset: reset && i == 0, rows });
        }
    }
    // The rest.
    let info = Info {
        window,
        name: freq.as_deref().and_then(crate::frequencies::of_link).map(|k| k.name).unwrap_or_default(),
        linked: freq.is_some(),
        capacity: capacity.min(i64::MAX as u64) as i64,
        types: types.min(i32::MAX as usize) as i32,
        into_window: holder.window_first(host, uuid),
    };
    if with_open(uuid, |o| o.info.replace(info.clone()) != Some(info.clone())) == Some(true)
        && let Some(token) = INFO_TOKEN.get()
    {
        let _ = token.send(host, player, &info);
    }
    // The slots.
    let mut slots = Vec::with_capacity(SLOTS);
    let level = player.level(&*host);
    for grid in holder.grids(host, uuid) {
        let output = level.and_then(|l| shown_output(host, l, player, &grid));
        slots.extend(grid);
        slots.push(output);
    }
    let changed = with_open(uuid, |o| o.slots.replace(slots.clone()).as_ref() != Some(&slots));
    if force || changed == Some(true) {
        let _ = host.menu_set_items(uuid, window, slots);
    }
}

// ------------------------------------------------------------------ crafting

/// What a grid makes (`QIOCraftingWindow.updateOutputSlot`).
pub fn matched(host: &dyn Host, level: LevelRef, grid: &[Option<ItemStack>]) -> Option<RecipeMatch> {
    if grid.iter().all(Option::is_none) {
        return None;
    }
    let slots = grid.iter().map(|s| s.as_ref().map(|s| s.with_count(1))).collect();
    let id = mod_api::Identifier::parse("minecraft:crafting").ok()?;
    level.recipe_for(host, &id, &mod_api::RecipeInput::Crafting { width: 3, height: 3, slots }).ok()?
}

/// `Recipe.isSpecial`: only shaped and shapeless recipes are in the recipe book.
fn special(host: &dyn Host, id: &str) -> bool {
    !["minecraft:crafting_shaped", "minecraft:crafting_shapeless"].iter().any(|kind| host.recipes_of_type(kind).iter().any(|r| r.id == id))
}

/// `QIOCraftingWindow.canViewRecipe`: with the game rule `limitedCrafting`, only recipes the
/// player has unlocked.
fn may_view(host: &dyn Host, level: LevelRef, player: PlayerRef, recipe: &str) -> bool {
    level.game_rule(host, "minecraft:limited_crafting").ok().flatten() != Some(GameRuleValue::Bool(true)) || player.has_discovered_recipe(host, recipe) == Some(true) || special(host, recipe)
}

fn recipe_id(found: &RecipeMatch) -> String {
    found.recipe.to_string()
}

fn craftable(host: &dyn Host, level: LevelRef, player: PlayerRef, grid: &[Option<ItemStack>]) -> Option<RecipeMatch> {
    matched(host, level, grid).filter(|m| may_view(host, level, player, &recipe_id(m)))
}

fn shown_output(host: &dyn Host, level: LevelRef, player: PlayerRef, grid: &[Option<ItemStack>]) -> Option<ItemStack> {
    craftable(host, level, player, grid).map(|m| m.output)
}

fn max_of(host: &dyn Host, stack: &ItemStack) -> u32 {
    host.max_stack_size(stack.item()).unwrap_or(64)
}

/// `ReplacementHelper.findEquivalentItem`: another item of the frequency that makes the same
/// recipe in slot `i` of `grid`, taken from it.
fn equivalent(host: &mut dyn ServerHost, level: LevelRef, freq: &str, grid: &[Option<ItemStack>], i: usize, recipe: &str) -> Option<ItemStack> {
    let accepted: Vec<mod_api::ItemKey> = ["minecraft:crafting_shaped", "minecraft:crafting_shapeless"]
        .iter()
        .find_map(|kind| host.recipes_of_type(kind).iter().find(|r| r.id == recipe).cloned())?
        .ingredients
        .iter()
        .flat_map(|g| g.item_keys(&*host).map(|k| k.to_vec()).unwrap_or_default())
        .collect();
    let mut found: Vec<(usize, Compound, ItemStack)> = qio::stored(&*host, freq)
        .0
        .into_iter()
        .filter_map(|(item, _)| {
            let stack = qio::stack_of(&*host, &item, 1)?;
            Some((accepted.iter().position(|k| *k == stack.item())?, item, stack))
        })
        .collect();
    found.sort_by_key(|(at, _, _)| *at);
    for (_, item, stack) in found {
        let mut with = grid.to_vec();
        with[i] = Some(stack.clone());
        if matched(&*host, level, &with).is_some_and(|m| recipe_id(&m) == recipe) && qio::remove(host, freq, &item, 1) == 1 {
            return Some(stack);
        }
    }
    None
}

/// Puts `stack` into the player's hotbar, then main inventory: onto its own kind first, then
/// into empty slots (`MekanismContainer.insertItem`, `LastInsertTarget`). What is left.
fn into_inventory(host: &mut dyn ServerHost, player: PlayerRef, stack: ItemStack) -> Option<ItemStack> {
    let max = max_of(&*host, &stack);
    let held = player.inventory_slots(&*host)?;
    let slots: Vec<Option<(u32, u32)>> = (0..36u32)
        .map(|i| match held.iter().find(|(s, _)| *s == i) {
            None => Some((0, max)),
            Some((_, s)) => s.stacks_with(&stack).then(|| (s.count(), max.saturating_sub(s.count()))),
        })
        .collect();
    let (gets, mut left) = portable_qio::grid_insert(&slots, stack.count());
    for (i, n) in gets.into_iter().enumerate().filter(|(_, n)| *n > 0) {
        let has = slots[i].map_or(0, |(has, _)| has);
        if player.set_inventory_slot(host, i as u32, Some(stack.with_count(has + n))).is_err() {
            left += n;
        }
    }
    (left > 0).then(|| stack.with_count(left))
}

/// How many of `stack` the hotbar and main inventory take.
fn inventory_room(host: &dyn Host, player: PlayerRef, stack: &ItemStack) -> u32 {
    qio::room_for(host, player, stack, max_of(host, stack))
}

/// Stores `stack` in the frequency: what didn't fit.
fn store(host: &mut dyn ServerHost, freq: Option<&str>, stack: ItemStack) -> Option<ItemStack> {
    let Some((freq, key)) = freq.zip(qio::key_of(&*host, &stack)) else { return Some(stack) };
    let went = qio::add(host, freq, &key, u64::from(stack.count())).min(u64::from(stack.count())) as u32;
    let left = stack.count() - went;
    (left > 0).then(|| stack.with_count(left))
}

fn drop_as(host: &mut dyn ServerHost, player: PlayerRef, stack: ItemStack) {
    let _ = player.drop_stack(host, stack, true);
}

/// What one craft leaves: whether crafting must stop, as an input was replaced by another item,
/// and whether the output must be looked at again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Crafted {
    stop: bool,
    recheck: bool,
}

/// One craft's inputs and remainders (`QIOCraftingWindow.performCraft`): a stacked input gives
/// one; the last of an input is taken from the frequency instead, unless the remainder goes on
/// making the recipe in its place; when the frequency has none, the slot empties and takes an
/// equivalent item. A remainder goes to its slot, the inventory, the frequency, or is dropped.
fn use_inputs(host: &mut dyn ServerHost, uuid: u128, holder: &Holder, w: usize, found: &RecipeMatch, freq: Option<&str>) -> Option<Crafted> {
    let player = host.player(uuid)?;
    let level = player.level(&*host)?;
    let mut grid = holder.grids(host, uuid).into_iter().nth(w)?;
    let recipe = recipe_id(found);
    let mut inputs = grid.clone();
    let mut out = Crafted { stop: false, recheck: false };
    let mut spill = Vec::new();
    for i in 0..INPUTS {
        let rest = found.remainders.get(i).cloned().flatten().filter(|r| r.count() > 0);
        match grid[i].clone() {
            Some(held) if held.count() > 1 => grid[i] = Some(held.with_count(held.count() - 1)),
            Some(held) => {
                let valid = rest.as_ref().is_some_and(|r| {
                    let mut with = inputs.clone();
                    with[i] = Some(r.with_count(1));
                    let ok = matched(&*host, level, &with).is_some_and(|m| recipe_id(&m) == recipe);
                    if ok {
                        inputs = with;
                    }
                    ok
                });
                match freq.filter(|_| !valid) {
                    None => {
                        grid[i] = None;
                        out.recheck = true;
                    }
                    Some(freq) => {
                        let key = qio::key_of(&*host, &held);
                        if key.is_none_or(|k| qio::remove(host, freq, &k, 1) == 0) {
                            grid[i] = equivalent(host, level, freq, &inputs, i, &recipe);
                            out.stop = true;
                        }
                    }
                }
            }
            None => out.recheck |= rest.is_some(),
        }
        let Some(rest) = rest else { continue };
        match &grid[i] {
            None => grid[i] = Some(rest),
            Some(s) if s.stacks_with(&rest) => {
                let fits = rest.count().min(max_of(&*host, s).saturating_sub(s.count()));
                let (now, left) = (s.with_count(s.count() + fits), rest.count() - fits);
                grid[i] = Some(now);
                if left > 0 {
                    spill.push(rest.with_count(left));
                }
            }
            Some(_) => spill.push(rest),
        }
    }
    if !holder.set_grid(host, uuid, w, &grid) {
        return None;
    }
    for rest in spill {
        if let Some(left) = into_inventory(host, player, rest).and_then(|left| store(host, freq, left)) {
            drop_as(host, player, left);
        }
    }
    Some(out)
}

/// The item was made: the recipe is unlocked and the statistic counts it.
fn made(host: &mut dyn ServerHost, player: PlayerRef, found: &RecipeMatch, count: u32) {
    let recipe = recipe_id(found);
    if !special(&*host, &recipe) {
        let _ = player.award_recipes(host, &[&recipe]);
    }
    let id = found.output.item().id(&*host);
    let _ = player.award_stat(host, mod_api::StatType::Crafted, &id, count as i32);
}

/// Takes one craft's output from window `w`.
fn craft(host: &mut dyn ServerHost, uuid: u128, w: usize) -> Option<ItemStack> {
    let holder = holder_of(uuid)?;
    let player = host.player(uuid)?;
    let grid = holder.grids(host, uuid).into_iter().nth(w)?;
    let found = craftable(&*host, player.level(&*host)?, player, &grid)?;
    let freq = holder.frequency(host, uuid);
    use_inputs(host, uuid, &holder, w, &found, freq.as_deref())?;
    made(host, player, &found, found.output.count());
    Some(found.output)
}

/// `QIOCraftingWindow.calculateMaxCraftAmount`: how many items a shift-click makes at most, of a
/// recipe making `output` that stack to `max`: what the smallest input stack allows; when that is
/// one, up to a stack, refilled from the frequency.
pub fn most_crafted(inputs: &[u32], output: u32, max: u32, linked: bool) -> u32 {
    let least = inputs.iter().copied().filter(|n| *n > 0).min().unwrap_or(1);
    if least > 1 {
        return least * output;
    }
    if !linked {
        return output;
    }
    if output < max { max - max % output } else { max }
}

/// A shift-click on an output (`performCraft` over the hotbar and main inventory).
fn craft_many(host: &mut dyn ServerHost, uuid: u128, w: usize) -> Option<()> {
    let holder = holder_of(uuid)?;
    let player = host.player(uuid)?;
    let level = player.level(&*host)?;
    let freq = holder.frequency(host, uuid);
    let grid = holder.grids(host, uuid).into_iter().nth(w)?;
    let first = craftable(&*host, level, player, &grid)?;
    let (output, per) = (first.output.clone(), first.output.count().max(1));
    let counts: Vec<u32> = grid.iter().map(|s| s.as_ref().map_or(0, ItemStack::count)).collect();
    let most = most_crafted(&counts, per, max_of(&*host, &output), freq.is_some());
    let mut found = first.clone();
    let mut crafted = 0;
    while crafted < most {
        if inventory_room(&*host, player, &output) < per {
            break;
        }
        let Some(done) = use_inputs(host, uuid, &holder, w, &found, freq.as_deref()) else { break };
        if let Some(left) = into_inventory(host, player, output.clone()) {
            // A remainder took the room meant for it.
            drop_as(host, player, left);
        }
        crafted += per;
        if done.stop {
            break;
        }
        if done.recheck {
            let now = holder.grids(host, uuid).into_iter().nth(w).and_then(|g| craftable(&*host, level, player, &g));
            match now {
                Some(m) if m.recipe == first.recipe && m.output.stacks_with(&output) && m.output.count() == per => found = m,
                _ => break,
            }
        }
    }
    if crafted > 0 {
        made(host, player, &first, crafted);
    }
    Some(())
}

/// `QIOCraftingWindow.emptyTo`: the inputs into the inventory, or into the frequency; what
/// doesn't fit stays.
fn empty(host: &mut dyn ServerHost, uuid: u128, w: usize, to_inventory: bool) -> Option<()> {
    let holder = holder_of(uuid)?;
    let player = host.player(uuid)?;
    let freq = holder.frequency(host, uuid);
    let mut grid = holder.grids(host, uuid).into_iter().nth(w)?;
    // Out of the holder first: the inventory may hold the holder.
    if !holder.set_grid(host, uuid, w, &vec![None; INPUTS]) {
        return None;
    }
    for slot in &mut grid {
        let Some(stack) = slot.take() else { continue };
        *slot = if to_inventory || freq.is_none() { into_inventory(host, player, stack) } else { store(host, freq.as_deref(), stack) };
    }
    holder.set_grid(host, uuid, w, &grid).then_some(())
}

// ------------------------------------------------------------------ clicks on slots

/// A slot of the menu that holds its own stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    /// A crafting window and its input.
    Input(usize, usize),
    /// 0–8 hotbar, 9–35 main.
    Inventory(u32),
}

/// The window whose output menu slot `slot` is.
fn output_at(slot: i32) -> Option<usize> {
    let slot = usize::try_from(slot).ok().filter(|s| *s < SLOTS)?;
    (slot % PER_WINDOW == INPUTS).then_some(slot / PER_WINDOW)
}

fn spot(slot: i32) -> Option<Spot> {
    let slot = usize::try_from(slot).ok()?;
    if slot < SLOTS {
        return (slot % PER_WINDOW < INPUTS).then_some(Spot::Input(slot / PER_WINDOW, slot % PER_WINDOW));
    }
    match slot.checked_sub(SLOTS)? {
        s @ 0..27 => Some(Spot::Inventory(s as u32 + 9)),
        s @ 27..36 => Some(Spot::Inventory(s as u32 - 27)),
        _ => None,
    }
}

/// The hotbar slot with the open dashboard in it, which stays where it is
/// (`PortableQIODashboardContainer`'s `HotBarSlot.mayPickup`).
fn locked(host: &dyn Host, player: PlayerRef, holder: &Holder, spot: Spot) -> bool {
    matches!((holder, spot), (Holder::Item(Hand::Main), Spot::Inventory(i)) if player.selected_slot(host) == Some(i as usize))
}

fn held_at(host: &dyn ServerHost, uuid: u128, player: PlayerRef, holder: &Holder, spot: Spot) -> Option<ItemStack> {
    match spot {
        Spot::Input(w, i) => holder.grids(host, uuid).get(w)?.get(i)?.clone(),
        Spot::Inventory(i) => player.inventory_slots(host)?.into_iter().find(|(s, _)| *s == i).map(|(_, s)| s),
    }
}

fn put_at(host: &mut dyn ServerHost, uuid: u128, player: PlayerRef, holder: &Holder, spot: Spot, stack: Option<ItemStack>) -> bool {
    match spot {
        Spot::Input(w, i) => {
            let Some(mut grid) = holder.grids(host, uuid).into_iter().nth(w) else { return false };
            grid[i] = stack;
            holder.set_grid(host, uuid, w, &grid)
        }
        Spot::Inventory(i) => player.set_inventory_slot(host, i, stack).is_ok(),
    }
}

/// `menu_clicked`: a click on a slot of an open dashboard, as the game's own menu does it
/// (`AbstractContainerMenu.doClick`).
pub fn clicked(host: &mut dyn ServerHost, event: &mod_api::MenuClickedEvent) {
    let uuid = event.uuid;
    if with_open(uuid, |o| o.window == event.window) != Some(true) {
        return;
    }
    if event.mode != 5 {
        with_open(uuid, |o| o.drag = None);
    }
    let _ = click(host, event);
    send(host, uuid, true);
}

fn click(host: &mut dyn ServerHost, event: &mod_api::MenuClickedEvent) -> Option<()> {
    let (uuid, slot, button) = (event.uuid, event.slot, event.button);
    let player = host.player(uuid)?;
    let holder = holder_of(uuid)?;
    let (place, held) = portable_qio::cursor(host, uuid)?;
    let at = spot(slot).filter(|s| !locked(&*host, player, &holder, *s));
    match event.mode {
        0 if slot < 0 => {
            // Outside: the cursor is dropped, one with the right button.
            let held = held?;
            let n = if button == 1 { 1 } else { held.count() };
            if portable_qio::set_cursor(host, &place, some(&held, held.count() - n)) {
                drop_as(host, player, held.with_count(n));
            }
        }
        0 => {
            if let Some(w) = output_at(slot) {
                return take_output(host, uuid, w, &place, held);
            }
            let at = at?;
            let max = |s: &ItemStack| max_of(&*host, s);
            let (now, carried) = portable_qio::pickup(held_at(host, uuid, player, &holder, at), held.clone(), button == 1, max);
            if portable_qio::set_cursor(host, &place, carried) && !put_at(host, uuid, player, &holder, at, now) {
                portable_qio::set_cursor(host, &place, held);
            }
        }
        1 => {
            if let Some(w) = output_at(slot) {
                return craft_many(host, uuid, w);
            }
            match at? {
                Spot::Input(w, i) => {
                    let left = held_at(host, uuid, player, &holder, Spot::Input(w, i)).and_then(|s| into_inventory(host, player, s));
                    put_at(host, uuid, player, &holder, Spot::Input(w, i), left);
                }
                Spot::Inventory(i) => shift_from_inventory(host, uuid, player, &holder, slot, i),
            }
        }
        2 if matches!(button, 0..=8 | 40) => {
            let key = Spot::Inventory(button as u32);
            if locked(&*host, player, &holder, key) {
                return None;
            }
            let own = held_at(host, uuid, player, &holder, key);
            if let Some(w) = output_at(slot) {
                if own.is_none()
                    && let Some(out) = craft(host, uuid, w)
                    && !put_at(host, uuid, player, &holder, key, Some(out.clone()))
                {
                    drop_as(host, player, out);
                }
                return Some(());
            }
            let at = at.filter(|a| *a != key)?;
            let other = held_at(host, uuid, player, &holder, at);
            if put_at(host, uuid, player, &holder, key, other) && !put_at(host, uuid, player, &holder, at, own.clone()) {
                put_at(host, uuid, player, &holder, key, own);
            }
        }
        // `CLONE`: a creative player's middle click.
        3 if held.is_none() && player.is_creative(&*host) == Some(true) => {
            let stack = match output_at(slot) {
                Some(w) => shown_output(&*host, player.level(&*host)?, player, holder.grids(host, uuid).get(w)?)?,
                None => held_at(host, uuid, player, &holder, spot(slot)?)?,
            };
            let max = max_of(&*host, &stack);
            portable_qio::set_cursor(host, &place, Some(stack.with_count(max)));
        }
        4 if held.is_none() => throw(host, uuid, player, &holder, slot, at, button == 1)?,
        5 => drag(host, uuid, player, &holder, event, (place, held)),
        6 => collect(host, uuid, player, &holder, button == 1, (place, held?)),
        _ => {}
    }
    Some(())
}

/// The output onto the cursor, when it fits there.
fn take_output(host: &mut dyn ServerHost, uuid: u128, w: usize, place: &ItemPlace, held: Option<ItemStack>) -> Option<()> {
    let player = host.player(uuid)?;
    let level = player.level(&*host)?;
    let out = shown_output(&*host, level, player, holder_of(uuid)?.grids(host, uuid).get(w)?)?;
    let n = held.as_ref().map_or(0, ItemStack::count);
    if held.as_ref().is_some_and(|c| !c.stacks_with(&out) || n + out.count() > max_of(&*host, c)) {
        return None;
    }
    let out = craft(host, uuid, w)?;
    if !portable_qio::set_cursor(host, place, Some(out.with_count(out.count() + n))) {
        drop_as(host, player, out);
    }
    Some(())
}

/// Q over a slot (`THROW`): one, or with Control all of it; an output is crafted again as long as
/// it makes the same.
fn throw(host: &mut dyn ServerHost, uuid: u128, player: PlayerRef, holder: &Holder, slot: i32, at: Option<Spot>, all: bool) -> Option<()> {
    if let Some(w) = output_at(slot) {
        let first = craft(host, uuid, w)?;
        drop_as(host, player, first.clone());
        let level = player.level(&*host)?;
        while all && shown_output(&*host, level, player, holder.grids(host, uuid).get(w)?).is_some_and(|o| o.item() == first.item()) {
            let next = craft(host, uuid, w)?;
            drop_as(host, player, next);
        }
        return Some(());
    }
    let at = at?;
    let stack = held_at(host, uuid, player, holder, at)?;
    let n = if all { stack.count() } else { 1 };
    if put_at(host, uuid, player, holder, at, some(&stack, stack.count() - n)) {
        drop_as(host, player, stack.with_count(n));
    }
    Some(())
}

/// `QIOItemViewerContainer.quickMoveStack` on an inventory slot.
fn shift_from_inventory(host: &mut dyn ServerHost, uuid: u128, player: PlayerRef, holder: &Holder, slot: i32, i: u32) {
    let freq = holder.frequency(host, uuid);
    let Some(stack) = held_at(host, uuid, player, holder, Spot::Inventory(i)) else {
        // Shift-clicked twice: everything stackable with what was there follows it.
        let last = with_open(uuid, |o| o.last.take()).flatten();
        if let Some((_, what, _)) = last.filter(|(s, _, at)| *s == slot && TICKS.load(Ordering::Relaxed).wrapping_sub(*at) <= DOUBLE_CLICK) {
            for i in (9..36).chain(0..9) {
                if locked(&*host, player, holder, Spot::Inventory(i)) {
                    continue;
                }
                if let Some(stack) = held_at(host, uuid, player, holder, Spot::Inventory(i)).filter(|s| s.stacks_with(&what)) {
                    let left = store(host, freq.as_deref(), stack);
                    let _ = player.set_inventory_slot(host, i, left);
                }
            }
        }
        return;
    };
    let selected = with_open(uuid, |o| o.selected).flatten();
    let into_window = holder.window_first(host, uuid);
    if into_window && fill_window(host, uuid, player, holder, selected, i, &stack) {
        return;
    }
    if freq.is_some() {
        let before = stack.count();
        let left = store(host, freq.as_deref(), stack.clone());
        if left.as_ref().map_or(0, ItemStack::count) != before {
            let _ = player.set_inventory_slot(host, i, left);
            with_open(uuid, |o| o.last = Some((slot, stack, TICKS.load(Ordering::Relaxed))));
            return;
        }
    }
    if !into_window {
        fill_window(host, uuid, player, holder, selected, i, &stack);
    }
}

/// `tryTransferToWindow`: the stack of inventory slot `from` into the selected crafting window,
/// unless it is what that makes. Whether any went.
fn fill_window(host: &mut dyn ServerHost, uuid: u128, player: PlayerRef, holder: &Holder, w: Option<usize>, from: u32, stack: &ItemStack) -> bool {
    let Some((w, mut grid)) = w.and_then(|w| Some((w, holder.grids(host, uuid).into_iter().nth(w)?))) else { return false };
    let output = player.level(&*host).and_then(|l| matched(&*host, l, &grid));
    if output.is_some_and(|m| m.output.stacks_with(stack)) {
        return false;
    }
    let max = max_of(&*host, stack);
    let slots: Vec<_> = grid
        .iter()
        .map(|s| match s {
            None => Some((0, max)),
            Some(s) => s.stacks_with(stack).then(|| (s.count(), max.saturating_sub(s.count()))),
        })
        .collect();
    let (gets, left) = portable_qio::grid_insert(&slots, stack.count());
    if left == stack.count() || player.set_inventory_slot(host, from, some(stack, left)).is_err() {
        return false;
    }
    for (i, n) in gets.into_iter().enumerate().filter(|(_, n)| *n > 0) {
        let has = grid[i].as_ref().map_or(0, ItemStack::count);
        grid[i] = Some(stack.with_count(has + n));
    }
    if !holder.set_grid(host, uuid, w, &grid) {
        let _ = player.set_inventory_slot(host, from, Some(stack.clone()));
        return false;
    }
    true
}

fn some(stack: &ItemStack, count: u32) -> Option<ItemStack> {
    (count > 0).then(|| stack.with_count(count))
}

/// The slots a drag or a double click reaches: the crafting windows' (outputs never), the
/// player's.
fn spots() -> Vec<Spot> {
    (0..(SLOTS + 36) as i32).filter_map(spot).collect()
}

/// A double click: the cursor fills up from slots with the same item.
fn collect(host: &mut dyn ServerHost, uuid: u128, player: PlayerRef, holder: &Holder, backwards: bool, (place, held): (ItemPlace, ItemStack)) {
    let max = max_of(&*host, &held);
    let mut at: Vec<(Spot, u32)> = Vec::new();
    for s in spots() {
        if let Some(own) = held_at(host, uuid, player, holder, s).filter(|o| o.stacks_with(&held) && !locked(&*host, player, holder, s)) {
            at.push((s, own.count()));
        }
    }
    if backwards {
        at.reverse();
    }
    let (after, _) = portable_qio::collect_counts(held.count(), max, &at.iter().map(|(_, n)| *n).collect::<Vec<_>>());
    let mut total = held.count();
    for ((s, before), n) in at.into_iter().zip(after) {
        if n != before && put_at(host, uuid, player, holder, s, some(&held, n)) {
            total += before - n;
        }
    }
    if total != held.count() && !portable_qio::set_cursor(host, &place, some(&held, total)) {
        let _ = player.give_stack(host, held.with_count(total - held.count()));
    }
}

/// A drag's three steps: the button's low two bits say start, slot or end, the next two how.
fn drag(host: &mut dyn ServerHost, uuid: u128, player: PlayerRef, holder: &Holder, event: &mod_api::MenuClickedEvent, (place, held): (ItemPlace, Option<ItemStack>)) {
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
    for s in slots.into_iter().filter_map(spot).filter(|s| !locked(&*host, player, holder, *s)) {
        let own = held_at(host, uuid, player, holder, s);
        // No more slots than items, only empty ones or the same item's.
        if at.len() < held.count() as usize && own.as_ref().is_none_or(|o| o.stacks_with(&held)) {
            at.push((s, own.map_or(0, |o| o.count())));
        }
    }
    let (after, left) = portable_qio::drag_counts(held.count(), kind == 1, &at.iter().map(|(_, n)| (*n, max)).collect::<Vec<_>>());
    if left == held.count() || !portable_qio::set_cursor(host, &place, some(&held, left)) {
        return;
    }
    let mut back = 0;
    for ((s, before), n) in at.into_iter().zip(after) {
        if n != before && !put_at(host, uuid, player, holder, s, some(&held, n)) {
            back += n - before;
        }
    }
    if back > 0 {
        portable_qio::set_cursor(host, &place, some(&held, left + back));
    }
}

// ------------------------------------------------------------------ the item list and buttons

fn acted(host: &mut dyn ServerHost, uuid: u128, act: &Act) -> Option<()> {
    let holder = with_open(uuid, |o| (o.window == act.window).then(|| o.holder.clone())).flatten()?;
    if !holder.valid(host, uuid) {
        return None;
    }
    let window = usize::try_from(act.a).ok().filter(|w| *w < WINDOWS);
    match act.op {
        op::LIST | op::SHIFT_TAKE => list_click(host, uuid, &holder, act)?,
        op::SELECT => {
            with_open(uuid, |o| o.selected = window);
            return Some(());
        }
        op::TARGET => holder.toggle_target(host, uuid),
        op::CLEAR => empty(host, uuid, window?, act.b == 1)?,
        op::FREQUENCY => {
            match holder {
                Holder::Block(_, pos) => crate::qio_select::open_tile(host, uuid, pos),
                Holder::Item(hand) => crate::qio_select::open_item(host, uuid, hand),
            };
            return Some(());
        }
        op::REOPEN => {
            reopen(host, uuid);
            return Some(());
        }
        op::REJECTS => {
            with_open(uuid, |o| o.rejects = act.a == 1);
            return Some(());
        }
        _ => return None,
    }
    send(host, uuid, true);
    Some(())
}

/// How many an empty cursor takes of `there` items that stack to `max`: the left button (0) a
/// stack, the right one (1) half of it, the middle one a single item.
pub fn taken(button: i32, there: u64, max: u32) -> u32 {
    let stack = there.min(u64::from(max)) as u32;
    match button {
        0 => stack,
        1 => (stack / 2).max(1),
        _ => 1,
    }
}

/// `QIOItemViewerContainer.onClick`.
fn list_click(host: &mut dyn ServerHost, uuid: u128, holder: &Holder, act: &Act) -> Option<()> {
    let freq = holder.frequency(host, uuid)?;
    let player = host.player(uuid)?;
    let (place, held) = portable_qio::cursor(host, uuid)?;
    let row = usize::try_from(act.a).ok().and_then(|id| with_open(uuid, |o| o.items.get(id).cloned()).flatten());
    let row = row.and_then(|(item, n)| Some((qio::stack_of(&*host, &item, 1)?, item, n)));
    // The middle button over the same item takes one more; anything else stores.
    if act.op == op::LIST
        && let Some(held) = &held
        && !(act.b == 2 && row.as_ref().is_some_and(|(one, _, _)| one.stacks_with(held)))
    {
        let n = if act.b == 0 { held.count() } else { 1 };
        let left = store(host, Some(&freq), held.with_count(n)).map_or(0, |s| s.count());
        portable_qio::set_cursor(host, &place, some(held, held.count() - n + left));
        return Some(());
    }
    let (one, item, there) = row?;
    let max = max_of(&*host, &one);
    if act.op == op::SHIFT_TAKE {
        let room = inventory_room(&*host, player, &one).min(max);
        let got = qio::remove(host, &freq, &item, u64::from(room)) as u32;
        if let Some(left) = some(&one, got).and_then(|s| into_inventory(host, player, s)) {
            store(host, Some(&freq), left);
        }
        return Some(());
    }
    let has = held.as_ref().map_or(0, ItemStack::count);
    let want = taken(act.b, there, max).min(max.saturating_sub(has));
    let got = qio::remove(host, &freq, &item, u64::from(want)) as u32;
    if got > 0 && !portable_qio::set_cursor(host, &place, Some(one.with_count(has + got))) {
        store(host, Some(&freq), one.with_count(got));
    }
    Some(())
}

// ------------------------------------------------------------------ recipe viewers

/// Where a recipe viewer's transfer takes an item from, in Mekanism's order
/// (`QIOCraftingTransferHelper`): the window's grid, the hotbar, the main inventory, the
/// frequency.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    Grid(usize),
    Inventory(u32),
    Frequency(Compound),
}

/// For each cell, the sources that may fill it (as places in `have`), out of sources holding
/// `have`: which source gives how many. `sets` sets are asked for, at most `limit` a cell; None
/// when not even one set is there. Each cell takes one kind of item (`kinds`), the most plentiful.
fn plan(cells: &[Option<Vec<usize>>], kinds: &[usize], have: &[u64], limits: &[u32], sets: u32) -> Result<Vec<Vec<(usize, u32)>>, ()> {
    // The kinds are picked first: each cell the kind with the most left for each cell using it.
    let mut stock: HashMap<usize, u64> = HashMap::new();
    for (k, n) in kinds.iter().zip(have) {
        *stock.entry(*k).or_default() += n;
    }
    let mut used: HashMap<usize, u64> = HashMap::new();
    let mut picked = vec![None; cells.len()];
    // The cells with the least choice pick first.
    let mut order: Vec<usize> = (0..cells.len()).filter(|c| cells[*c].is_some()).collect();
    let choice = |c: usize| cells[c].as_ref().map_or(0, |s| s.iter().map(|i| kinds[*i]).collect::<HashSet<_>>().len());
    order.sort_by_key(|c| choice(*c));
    for c in order {
        let mut best: Option<(u64, usize)> = None;
        for i in cells[c].iter().flatten() {
            let k = kinds[*i];
            let share = stock[&k] / (used.get(&k).copied().unwrap_or(0) + 1);
            if share > 0 && best.is_none_or(|(b, _)| share > b) {
                best = Some((share, k));
            }
        }
        let (_, k) = best.ok_or(())?;
        *used.entry(k).or_default() += 1;
        picked[c] = Some(k);
    }
    let most = picked.iter().flatten().map(|k| (stock[k] / used[k]).min(u64::from(limits[*k]))).min().unwrap_or(0).min(u64::from(sets)) as u32;
    if most == 0 {
        return Err(());
    }
    let mut left = have.to_vec();
    Ok(picked
        .iter()
        .map(|k| {
            let Some(k) = k else { return Vec::new() };
            let mut need = u64::from(most);
            let mut from = Vec::new();
            for (i, n) in left.iter_mut().enumerate().filter(|(i, _)| kinds[*i] == *k) {
                let take = need.min(*n);
                if take > 0 {
                    *n -= take;
                    need -= take;
                    from.push((i, take as u32));
                }
            }
            from
        })
        .collect())
}

/// A shaped or shapeless recipe's ingredients in the grid's nine cells.
fn cells(host: &dyn Host, recipe: &str) -> Option<Vec<Option<mod_api::Ingredient>>> {
    let find = |kind: &str| host.recipes_of_type(kind).iter().find(|r| r.id == recipe).cloned();
    let mut out: Vec<Option<mod_api::Ingredient>> = (0..INPUTS).map(|_| None).collect();
    if let Some(r) = find("minecraft:crafting_shaped") {
        let mut left = r.ingredients.into_iter();
        for (y, line) in r.json.get("pattern")?.as_array()?.iter().enumerate() {
            for (x, c) in line.as_str()?.chars().enumerate() {
                if c != ' ' {
                    *out.get_mut(3 * y + x)? = Some(left.next()?);
                }
            }
        }
        return Some(out);
    }
    let r = find("minecraft:crafting_shapeless")?;
    for (cell, ingredient) in r.ingredients.into_iter().enumerate() {
        *out.get_mut(cell)? = Some(ingredient);
    }
    Some(out)
}

/// `menu_transfer`: a recipe viewer's "+" into the selected crafting window
/// (`QIOCraftingTransferHandler`, `QIOServerCraftingTransferHandler`). What was in the grid and is
/// not used goes to the frequency, or first to the inventory when the player chose so.
pub fn transfer(host: &mut dyn ServerHost, uuid: u128, recipe: &str, max: bool, dry_run: bool) -> RecipeTransferResult {
    let Some((holder, Some(w), rejects)) = with_open(uuid, |o| (o.holder.clone(), o.selected, o.rejects)) else { return RecipeTransferResult::NotIntoMenu };
    let (Some(player), Some(cells)) = (host.player(uuid), cells(&*host, recipe)) else { return RecipeTransferResult::NotIntoMenu };
    let Some(level) = player.level(&*host) else { return RecipeTransferResult::NotIntoMenu };
    if !may_view(&*host, level, player, recipe) {
        return RecipeTransferResult::NotIntoMenu;
    }
    let freq = holder.frequency(host, uuid);
    let mut grid = holder.grids(host, uuid).into_iter().nth(w).unwrap_or_default();
    let inventory: HashMap<u32, ItemStack> = player.inventory_slots(&*host).unwrap_or_default().into_iter().filter(|(i, _)| *i < 36).collect();
    let mut sources: Vec<(Source, ItemStack, u64)> = Vec::new();
    for (i, s) in grid.iter().enumerate() {
        sources.extend(s.clone().map(|s| (Source::Grid(i), s.clone(), u64::from(s.count()))));
    }
    for i in 0..36 {
        if let Some(s) = inventory.get(&i).filter(|_| !locked(&*host, player, &holder, Spot::Inventory(i))) {
            sources.push((Source::Inventory(i), s.clone(), u64::from(s.count())));
        }
    }
    let (stored, capacity, types) = freq.as_deref().map(|f| qio::stored(&*host, f)).unwrap_or_default();
    for (item, n) in &stored {
        sources.extend(qio::stack_of(&*host, item, 1).map(|s| (Source::Frequency(item.clone()), s, *n)));
    }
    // The kind of each source: the first one it stacks with. The frequency's are all different.
    let own = sources.iter().take_while(|(from, _, _)| !matches!(from, Source::Frequency(_))).count();
    let kinds: Vec<usize> = sources.iter().enumerate().map(|(i, (_, s, _))| sources[..i.min(own)].iter().position(|(_, o, _)| o.stacks_with(s)).unwrap_or(i)).collect();
    let limits: Vec<u32> = sources.iter().map(|(_, s, _)| max_of(&*host, s)).collect();
    let have: Vec<u64> = sources.iter().map(|(_, _, n)| *n).collect();
    let fits: Vec<Option<Vec<usize>>> = cells.iter().map(|c| c.as_ref().map(|c| (0..sources.len()).filter(|i| c.test(&*host, &sources[*i].1)).collect())).collect();
    let Ok(plan) = plan(&fits, &kinds, &have, &limits, if max { 99 } else { 1 }) else { return RecipeTransferResult::Missing };
    // What each source gives, and the grid as it will be.
    let mut takes: HashMap<usize, u32> = HashMap::new();
    let mut after: Grid = vec![None; INPUTS];
    for (cell, from) in plan.iter().enumerate() {
        for (i, n) in from {
            *takes.entry(*i).or_default() += n;
            let has = after[cell].as_ref().map_or(0, ItemStack::count);
            after[cell] = Some(sources[*i].1.with_count(has + n));
        }
    }
    let mut rest: Vec<ItemStack> = Vec::new();
    let mut slots: Vec<Option<ItemStack>> = (0..36).map(|i| inventory.get(&i).cloned()).collect();
    let mut out: Vec<(Compound, u32)> = Vec::new();
    for (i, (source, stack, n)) in sources.iter().enumerate() {
        let took = takes.get(&i).copied().unwrap_or(0);
        match source {
            Source::Grid(_) => rest.extend(some(stack, *n as u32 - took)),
            Source::Inventory(s) => slots[*s as usize] = some(stack, *n as u32 - took),
            Source::Frequency(item) if took > 0 => out.push((item.clone(), took)),
            Source::Frequency(_) => {}
        }
    }
    // Room for what is left, on paper: one transaction in Mekanism.
    let mut room = capacity.saturating_sub(stored.iter().map(|(_, n)| n).sum::<u64>()) + out.iter().map(|(_, n)| u64::from(*n)).sum::<u64>();
    let mut kinds_free = types.saturating_sub(stored.len());
    let mut into_freq: Vec<ItemStack> = Vec::new();
    for stack in rest {
        let mut left = Some(stack);
        for inventory_now in if rejects || freq.is_none() { [true, false] } else { [false, true] } {
            let Some(stack) = left.take() else { break };
            if inventory_now {
                left = into_slots(&mut slots, &stack, max_of(&*host, &stack));
                continue;
            }
            let known = qio::key_of(&*host, &stack).is_some_and(|k| stored.iter().any(|(i, _)| *i == k)) || into_freq.iter().any(|s| s.stacks_with(&stack));
            let n = if freq.is_some() && (known || kinds_free > 0) { u64::from(stack.count()).min(room) as u32 } else { 0 };
            if n > 0 {
                room -= u64::from(n);
                kinds_free -= usize::from(!known);
                into_freq.push(stack.with_count(n));
            }
            left = some(&stack, stack.count() - n);
        }
        if left.is_some() {
            return RecipeTransferResult::NoRoom;
        }
    }
    if dry_run {
        return RecipeTransferResult::Moves;
    }
    // Out of the frequency first: only what it really gives reaches the grid.
    let freq = freq.unwrap_or_default();
    let mut got: Vec<ItemStack> = Vec::new();
    for (item, n) in &out {
        let took = qio::remove(host, &freq, item, u64::from(*n)) as u32;
        got.extend(qio::stack_of(&*host, item, took).filter(|_| took > 0));
        if took < *n {
            for s in got {
                store(host, Some(&freq), s);
            }
            return RecipeTransferResult::Missing;
        }
    }
    std::mem::swap(&mut grid, &mut after);
    if !holder.set_grid(host, uuid, w, &grid) {
        for s in got {
            store(host, Some(&freq), s);
        }
        return RecipeTransferResult::NotIntoMenu;
    }
    for (i, stack) in slots.into_iter().enumerate() {
        if inventory.get(&(i as u32)) != stack.as_ref() {
            let _ = player.set_inventory_slot(host, i as u32, stack);
        }
    }
    for stack in into_freq {
        if let Some(left) = store(host, Some(&freq), stack).and_then(|left| into_inventory(host, player, left)) {
            drop_as(host, player, left);
        }
    }
    send(host, uuid, true);
    RecipeTransferResult::Moves
}

/// `stack` into slots of at most `max`, onto its own kind first: what is left.
fn into_slots(slots: &mut [Option<ItemStack>], stack: &ItemStack, max: u32) -> Option<ItemStack> {
    let room: Vec<Option<(u32, u32)>> = slots
        .iter()
        .map(|s| match s {
            None => Some((0, max)),
            Some(s) => s.stacks_with(stack).then(|| (s.count(), max.saturating_sub(s.count()))),
        })
        .collect();
    let (gets, left) = portable_qio::grid_insert(&room, stack.count());
    for (i, n) in gets.into_iter().enumerate().filter(|(_, n)| *n > 0) {
        let has = slots[i].as_ref().map_or(0, ItemStack::count);
        slots[i] = Some(stack.with_count(has + n));
    }
    some(stack, left)
}

/// Both dashboards' menus.
struct Viewer;

#[mod_api::horizon_part]
impl mod_api::MenuPart for Viewer {
    fn menu_transfer(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuTransferEvent<'_>) -> Option<RecipeTransferResult> {
        Some(transfer(host, event.player, event.recipe, event.max, event.dry_run))
    }

    /// Near the block while it stands there, or with the dashboard in the hand (checked by
    /// [`tick`]).
    fn blockless_menu_still_valid(&self, _: &dyn mod_api::LoopContext, event: &mut mod_api::BlocklessMenuStillValidEvent<'_>) {
        if let Some(p) = event.pos {
            event.valid = crate::mb_slots::near(event.eye, p);
        }
    }

    fn menu_screen(&self, host: &dyn mod_api::ClientHost, _: &mut mod_api::MenuScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(crate::qio_viewer::screen(host))
    }

    fn menu_screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        crate::qio_viewer::menu_draw(host, event);
    }

    fn menu_screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::MenuScreenTooltipEvent<'_>) {
        crate::qio_viewer::tooltip(host, event.at, event.lines);
    }
}

pub fn register(r: &mut dyn Registrar) {
    let _ = BLOCK.set(r.block_key(qio::DASHBOARD));
    r.menu_part(qio::DASHBOARD, Viewer);
    r.menu_part(portable_qio::ID, Viewer);
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Rows>(PayloadId("mekanism:qio_items".into()), |rows, cx| {
        let host = cx.client_host().map_err(|e| format!("{e:?}"))?;
        crate::qio_viewer::rows(host, rows);
        Ok(())
    });
    let _ = ROWS_TOKEN.set(token);
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Info>(PayloadId("mekanism:qio_info".into()), |info, _| {
        crate::qio_viewer::info(info);
        Ok(())
    });
    let _ = INFO_TOKEN.set(token);
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<Act>(PayloadId("mekanism:qio_act".into()), |act, cx| {
        let uuid = cx.player().map_err(|e| format!("{e:?}"))?.uuid();
        ACTS.lock().map_err(|e| e.to_string())?.push((uuid, act));
        Ok(())
    });
    let _ = ACT_TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_slots_are_the_windows_then_the_inventory() {
        assert_eq!((spot(0), spot(8), output_at(9)), (Some(Spot::Input(0, 0)), Some(Spot::Input(0, 8)), Some(0)));
        assert_eq!((spot(9), spot(10), output_at(29)), (None, Some(Spot::Input(1, 0)), Some(2)));
        assert_eq!((output_at(SLOTS as i32), spot(-999)), (None, None));
        assert_eq!(spot(SLOTS as i32), Some(Spot::Inventory(9)));
        assert_eq!(spot(SLOTS as i32 + 27), Some(Spot::Inventory(0)));
        assert_eq!((spot(SLOTS as i32 + 35), spot(SLOTS as i32 + 36)), (Some(Spot::Inventory(8)), None));
        assert_eq!(spots().len(), WINDOWS * INPUTS + 36);
    }

    #[test]
    fn a_shift_click_makes_what_a_crafting_table_would_or_a_stack() {
        // Four stacks of stone make four stacks of bricks; one stone each, a stack from the frequency.
        assert_eq!(most_crafted(&[64, 64, 0, 64, 64], 4, 64, true), 256);
        assert_eq!(most_crafted(&[1, 64], 4, 64, true), 64);
        assert_eq!(most_crafted(&[1, 64], 3, 64, true), 63);
        assert_eq!(most_crafted(&[1, 64], 4, 64, false), 4);
        assert_eq!(most_crafted(&[1], 1, 1, true), 1);
    }

    #[test]
    fn a_transfer_takes_from_the_grid_and_inventory_before_the_frequency() {
        // Sources: a plank in the grid, 3 in the inventory, 100 on the frequency, 2 of another kind.
        let kinds = [0, 0, 0, 3];
        let have = [1, 3, 100, 2];
        let any = Some(vec![0, 1, 2, 3]);
        let cells = vec![any.clone(), any.clone(), None, any.clone(), any];
        let limits = [64; 4];
        let one = plan(&cells, &kinds, &have, &limits, 1).unwrap();
        assert_eq!(one, vec![vec![(0, 1)], vec![(1, 1)], vec![], vec![(1, 1)], vec![(1, 1)]]);
        let all = plan(&cells, &kinds, &have, &limits, 99).unwrap();
        assert_eq!(all.iter().map(|c| c.iter().map(|(_, n)| n).sum::<u32>()).collect::<Vec<_>>(), [26, 26, 0, 26, 26]);
        // A cell that only takes the scarce kind limits the sets.
        let cells = vec![Some(vec![0, 1, 2]), Some(vec![3])];
        assert_eq!(plan(&cells, &kinds, &have, &limits, 99).unwrap()[1], vec![(3, 2)]);
        assert!(plan(&[Some(vec![])], &kinds, &have, &limits, 1).is_err());
    }

    #[test]
    fn the_buttons_take_a_stack_half_or_one() {
        assert_eq!((taken(0, 1000, 64), taken(1, 1000, 64), taken(2, 1000, 64)), (64, 32, 1));
        assert_eq!((taken(0, 5, 64), taken(1, 5, 64), taken(1, 1, 64)), (5, 2, 1));
    }

    #[test]
    fn long_lists_go_in_several_payloads() {
        let row = |id| Row { id, item: "x".repeat(300), count: 1 };
        let parts = chunks((0..1000).map(row).collect());
        assert!(parts.len() > 3 && parts.iter().all(|p| !p.is_empty() && p.len() <= CHUNK.0));
        assert_eq!(parts.iter().map(Vec::len).sum::<usize>(), 1000);
        assert_eq!(chunks(Vec::new()), vec![Vec::new()], "an empty frequency still resets the list");
    }
}
