//! The digital miner (`TileEntityDigitalMiner`, `ThreadMinerSearch`, `MinerEnergyContainer`,
//! `GuiDigitalMiner`).
//!
//! It searches a square of radius 10 (up to 32) around it, from Y 0 to Y 60 (any range in the
//! world), for blocks its filters name, then mines them top down, one per 80 ticks (fewer with
//! speed upgrades) at 40 J/t, more for a bigger area and twelve times as much with silk touch.
//! Drops go into its 27 slots as an atomic disassembler's would; it waits when they don't fit.
//! Inverse mode mines everything the filters don't name.
//!
//! Its screen is Mekanism's: the inner screen (running, low power or idle; the search state; the
//! blocks left), the auto-eject, auto-pull and silk touch switches, Start, Stop, Config (only
//! while no search has run) and Reset, the missing block slot (a check while all is well, else
//! the replacement block it waits for), the power bar, the energy, upgrade, redstone and
//! experience tabs. Config opens the configuration screen (`miner_config.rs`): radius, Y range,
//! inverse mode and the filters.
//!
//! Auto-eject pushes a stack from its slots every half second into the inventory (or
//! transporter) behind its top, two blocks back; a mined block is replaced by the matching
//! filter's replacement block (or inverse mode's), taken from its slots, made by a stone generator
//! upgrade (stone, cobblestone) or, with auto-pull, from the inventory on top; when the filter
//! requires its replacement, mining waits for one (`missingStack`). An anchor upgrade keeps its
//! own chunk and the one it mines in loaded.
//!
//! With an experience containment upgrade the experience of mined blocks is kept
//! (`storedExperience`) until a player takes it from the experience tab; without one it is lost,
//! as in Mekanism. A removed miner drops what it kept.
//!
//! Adapted: the search runs in the tick, 2,048 blocks a tick, where Mekanism uses a thread; a
//! changed setting resets the search. Miners saved before the config screen kept seven filters
//! with real items in hidden slots: they become a filter list and the items go back to the
//! miner's storage (`migrate`). No visuals tab (the area outline).

use crate::energy::{self, Upgrades};
use crate::filters::Mode;
use crate::machine::{self, Stack};
use crate::miner_config::MinerFilter;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, HostBlockStates, HostTransaction, ItemStack, LevelRef, LevelSide, MenuButtonEvent, ModContainer, ModEnergyBuffer, Registrar,
    Screen, ScreenClickEvent, ScreenDrawEvent, ScreenEvent, ServerHost, Tag,
};

pub const ID: &str = "mekanism:digital_miner";
/// `UsageConfig.digitalMiner`, `GeneralConfig.minerTicksPerMine`, `minerMaxRadius`, `minerSilkMultiplier`.
pub fn base_usage() -> u32 {
    crate::config::usage::DIGITAL_MINER.get() as u32
}
pub fn base_ticks() -> u32 {
    crate::config::general::MINER_TICKS_PER_MINE.get() as u32
}
pub fn max_radius() -> i32 {
    crate::config::general::MINER_MAX_RADIUS.get() as i32
}
/// `TileEntityDigitalMiner` defaults.
pub const DEFAULT_RADIUS: i32 = 10;
pub const DEFAULT_HEIGHT: i32 = 60;
/// Blocks looked at per tick, searching or looking for the next block to mine.
pub const SEARCH_PER_TICK: i32 = 2_048;

pub mod slot {
    pub const MAIN: std::ops::Range<usize> = 0..27;
    pub const ENERGY: usize = 27;
    pub const UPGRADES: [usize; 2] = [28, 29];
    /// Slots of miners saved before the filter list (filter items, inverse replacement, filter
    /// replacements): kept so old saves load, emptied by `migrate`.
    pub const LEGACY: std::ops::Range<usize> = 30..45;
    pub const FILTERS: std::ops::Range<usize> = 30..37;
    pub const REPLACE: usize = 37;
    pub const FILTER_REPLACE: std::ops::Range<usize> = 38..45;
    pub const COUNT: usize = 45;
}

/// Menu data: energy (2), capacity (2), per tick (2), to mine (2), then one each.
pub(crate) mod data {
    pub const ENERGY: usize = 0;
    pub const CAPACITY: usize = 2;
    pub const PER_TICK: usize = 4;
    pub const TO_MINE: usize = 6;
    pub const STATE: usize = 8;
    pub const RUNNING: usize = 9;
    pub const RADIUS: usize = 10;
    pub const MIN_Y: usize = 11;
    pub const MAX_Y: usize = 12;
    pub const SILK: usize = 13;
    pub const INVERSE: usize = 14;
    pub const EJECT: usize = 15;
    pub const PULL: usize = 16;
    /// The miner's position (two slots a coordinate).
    pub const POS: usize = 17;
    /// Stored experience (2), whether the containment upgrade is in.
    pub const XP: usize = 23;
    pub const XP_UPGRADE: usize = 25;
    /// The redstone control (`crate::redstone::data`).
    pub const REDSTONE: usize = 26;
    /// Whether mining waits for a replacement block, then its item id (`missingStack`).
    pub const MISSING: usize = 27;
    pub const MISSING_ID: usize = 28;
    pub const COUNT: usize = MISSING_ID + crate::mb_screen::TEXT;
}

/// Menu buttons.
mod button {
    pub const START: i32 = 0;
    pub const STOP: i32 = 1;
    pub const RESET: i32 = 2;
    pub const SILK: i32 = 3;
    pub const EJECT: i32 = 11;
    pub const PULL: i32 = 12;
    /// Opens the config screen (`ClickedTileButton.DIGITAL_MINER_CONFIG`).
    pub const CONFIG: i32 = 13;
    /// Takes the stored experience (`popExperience`).
    pub const XP: i32 = 41;
}

/// `ThreadMinerSearch.State`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    Idle,
    Searching,
    Finished,
}

/// What the miner saves.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub energy: i64,
    pub radius: i32,
    pub min_y: i32,
    pub max_y: i32,
    pub silk: bool,
    pub inverse: bool,
    pub running: bool,
    pub search: Search,
    /// Next index the search looks at.
    pub cursor: i32,
    /// Next index looked at for mining, going down.
    pub mine_cursor: i32,
    pub to_mine: i32,
    pub delay: i32,
    /// `doEject`, `doPull` (both off by default), and the half second between ejections.
    pub eject: bool,
    pub pull: bool,
    pub eject_delay: i32,
    /// `inverseRequiresReplacement`, `inverseReplaceTarget` (an item id, empty for none).
    pub inverse_requires: bool,
    pub inverse_replace: String,
    /// `storedExperience`.
    pub experience: i64,
    /// `missingStack`: the replacement block mining waits for (empty: none).
    pub missing: String,
}

impl Default for State {
    fn default() -> Self {
        State {
            energy: 0,
            radius: DEFAULT_RADIUS,
            min_y: 0,
            max_y: DEFAULT_HEIGHT,
            silk: false,
            inverse: false,
            running: false,
            search: Search::Idle,
            cursor: 0,
            mine_cursor: -1,
            to_mine: 0,
            delay: 0,
            eject: false,
            pull: false,
            eject_delay: 0,
            inverse_requires: false,
            inverse_replace: String::new(),
            experience: 0,
            missing: String::new(),
        }
    }
}

fn int(nbt: &Compound, key: &str) -> Option<i32> {
    match nbt.get(&key.into()) {
        Some(Tag::Int(v)) => Some(*v),
        Some(Tag::Byte(v)) => Some(i32::from(*v)),
        _ => None,
    }
}

fn string(nbt: &Compound, key: &str) -> String {
    match nbt.get(&key.into()) {
        Some(Tag::String(v)) => v.to_string_lossy(),
        _ => String::new(),
    }
}

impl State {
    pub fn read(nbt: &Compound) -> Self {
        let d = State::default();
        let energy = match nbt.get(&"energy".into()) {
            Some(Tag::Long(v)) => *v,
            Some(Tag::Int(v)) => i64::from(*v),
            _ => 0,
        };
        State {
            energy,
            radius: int(nbt, "radius").unwrap_or(d.radius),
            min_y: int(nbt, "min_y").unwrap_or(d.min_y),
            max_y: int(nbt, "max_y").unwrap_or(d.max_y),
            silk: int(nbt, "silk_touch").unwrap_or(0) != 0,
            inverse: int(nbt, "inverse").unwrap_or(0) != 0,
            running: int(nbt, "running").unwrap_or(0) != 0,
            search: match int(nbt, "search").unwrap_or(0) {
                1 => Search::Searching,
                2 => Search::Finished,
                _ => Search::Idle,
            },
            cursor: int(nbt, "cursor").unwrap_or(0),
            mine_cursor: int(nbt, "mine_cursor").unwrap_or(-1),
            to_mine: int(nbt, "to_mine").unwrap_or(0),
            delay: int(nbt, "delay").unwrap_or(0),
            eject: int(nbt, "eject").unwrap_or(0) != 0,
            pull: int(nbt, "pull").unwrap_or(0) != 0,
            eject_delay: int(nbt, "eject_delay").unwrap_or(0),
            inverse_requires: int(nbt, "inverse_requires").unwrap_or(0) != 0,
            inverse_replace: string(nbt, "inverse_replace"),
            experience: i64::from(int(nbt, "experience").unwrap_or(0).max(0)),
            missing: string(nbt, "missing"),
        }
    }

    pub fn write(&self, nbt: &mut Compound) {
        nbt.insert("energy".into(), Tag::Long(self.energy));
        for (k, v) in [
            ("radius", self.radius),
            ("min_y", self.min_y),
            ("max_y", self.max_y),
            ("cursor", self.cursor),
            ("mine_cursor", self.mine_cursor),
            ("to_mine", self.to_mine),
            ("delay", self.delay),
            ("eject_delay", self.eject_delay),
            ("search", self.search as i32),
            ("experience", self.experience.clamp(0, i64::from(i32::MAX)) as i32),
        ] {
            nbt.insert(k.into(), Tag::Int(v));
        }
        for (k, v) in [("silk_touch", self.silk), ("inverse", self.inverse), ("running", self.running), ("eject", self.eject), ("pull", self.pull), ("inverse_requires", self.inverse_requires)] {
            nbt.insert(k.into(), Tag::Byte(v as i8));
        }
        nbt.insert("inverse_replace".into(), Tag::String(self.inverse_replace.as_str().into()));
        nbt.insert("missing".into(), Tag::String(self.missing.as_str().into()));
    }

    pub fn diameter(&self) -> i32 {
        self.radius * 2 + 1
    }

    /// `getTotalSize`.
    pub fn total_size(&self) -> i32 {
        let d = self.diameter();
        d * d * (self.max_y - self.min_y + 1).max(0)
    }

    /// `getOffsetForIndex` from `getStartingPos`: x fastest, then z, then y.
    pub fn position(&self, miner: [i32; 3], index: i32) -> [i32; 3] {
        let d = self.diameter();
        [miner[0] - self.radius + index % d, self.min_y + index / d / d, miner[2] - self.radius + (index / d) % d]
    }

    /// `reset`.
    pub fn reset(&mut self) {
        self.running = false;
        self.search = Search::Idle;
        self.cursor = 0;
        self.mine_cursor = -1;
        self.to_mine = 0;
        self.missing.clear();
    }

    /// `start`: begin a search if none ran, and run.
    pub fn start(&mut self) {
        if self.search == Search::Idle {
            self.search = Search::Searching;
            self.cursor = 0;
            self.to_mine = 0;
        }
        self.running = true;
    }

    /// `stop`: a search in progress is dropped; a finished one is kept, paused.
    pub fn stop(&mut self) {
        match self.search {
            Search::Searching => self.reset(),
            _ => self.running = false,
        }
    }

    /// `configurationDataSet`: a running miner restarts with the new settings.
    pub fn reconfigured(&mut self) {
        let was_running = self.running;
        self.reset();
        if was_running {
            self.start();
        }
    }

    /// A menu button of the main screen.
    pub fn press(&mut self, id: i32) {
        match id {
            button::START => self.start(),
            button::STOP => self.stop(),
            button::RESET => self.reset(),
            button::SILK => self.silk = !self.silk,
            button::EJECT => self.eject = !self.eject,
            button::PULL => self.pull = !self.pull,
            _ => {}
        }
    }

    /// Whether the Config button works (`searcher.state == IDLE`).
    pub fn configurable(&self) -> bool {
        self.search == Search::Idle
    }
}

/// `MinerEnergyContainer.calculateEnergyPerTick`: the machine's rate, times the silk touch
/// multiplier and the share of the radius and height above the defaults.
pub fn energy_per_tick(base: i64, s: &State, world_height: i32) -> i64 {
    let mut per_tick = base as f64;
    if s.silk {
        per_tick *= crate::config::general::MINER_SILK_MULTIPLIER.get() as f64;
    }
    let radius_range = f64::from(max_radius() - DEFAULT_RADIUS);
    let height_range = f64::from(world_height - 1 - DEFAULT_HEIGHT);
    let radius_cost = if radius_range == 0.0 { 0.0 } else { (f64::from(s.radius - DEFAULT_RADIUS) / radius_range).max(0.0) };
    let height_cost = if height_range <= 0.0 { 0.0 } else { (f64::from(s.max_y - s.min_y - DEFAULT_HEIGHT) / height_range).max(0.0) };
    (per_tick * (1.0 + radius_cost) * (1.0 + height_cost)).ceil() as i64
}

/// What the item holds (`LazyMinerStorage`), in a world 256 blocks high as Java has it there.
pub fn item_energy(saved: &Compound, upgrades: &Upgrades) -> i64 {
    let per_tick = energy_per_tick(energy::energy_per_tick(base_usage(), upgrades), &State::read(saved), 256);
    per_tick * energy::storage_multiplier(energy::ticks_required(base_ticks(), upgrades), 1)
}

/// Whether a block is mined: a filter matched it, flipped in inverse mode (`inverse ==
/// (matchingFilter == null)`).
pub fn wanted(matched: bool, inverse: bool) -> bool {
    inverse != matched
}

/// The enabled filters as the search uses them: each with its index and its item's block id
/// (item filters), and whether any needs block tags.
pub struct Active {
    pub filters: Vec<(usize, MinerFilter, Option<String>)>,
    pub tags: bool,
}

impl Active {
    /// The first filter that matches the block, by index (`getEnabledFilters` order).
    pub fn matching(&self, host: &dyn Host, block_key: Option<mod_api::BlockKey>, block: &str) -> Option<usize> {
        let tags = if self.tags { block_key.map(|k| block_tags(host, k, block)).unwrap_or_default() } else { Vec::new() };
        self.filters.iter().find(|(_, f, item)| crate::filters::matches(&f.as_filter(), item.as_deref(), block, &tags)).map(|(i, _, _)| *i)
    }

    fn filter(&self, index: usize) -> Option<&MinerFilter> {
        self.filters.iter().find(|(i, _, _)| *i == index).map(|(_, f, _)| f)
    }
}

thread_local! {
    /// Block tag names by block id: tags don't change while the server runs.
    static TAGS: std::cell::RefCell<std::collections::HashMap<String, Vec<String>>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

fn block_tags(host: &dyn Host, key: mod_api::BlockKey, id: &str) -> Vec<String> {
    if let Some(t) = TAGS.with(|m| m.borrow().get(id).cloned()) {
        return t;
    }
    let names: Vec<String> = host.tags().block_tags(key).unwrap_or_default().into_iter().filter_map(|t| host.tags().name(t).map(|n| n.to_string())).collect();
    TAGS.with(|m| m.borrow_mut().insert(id.to_owned(), names.clone()));
    names
}

/// `shouldSkipState` and `getDestroySpeed >= 0`, from what the level says of the block.
pub fn breakable(block: &str, upper_half: bool, foot_of_bed: bool, air: bool, hardness: Option<f32>, blacklisted: bool) -> bool {
    !air && !upper_half
        && !foot_of_bed
        && !blacklisted
        && !matches!(block, "minecraft:water" | "minecraft:lava" | "minecraft:bubble_column" | crate::bounding::BOUNDING)
        && hardness.is_some_and(|h| h >= 0.0)
}

/// Puts `drops` into `slots`, stacking first (`tryInsert`), and returns what didn't fit.
pub fn insert(slots: &mut [Option<ItemStack>], drops: &[ItemStack], max: impl Fn(&ItemStack) -> u32) -> Vec<ItemStack> {
    let mut leftover = Vec::new();
    for drop in drops {
        let mut left = drop.count();
        let cap = max(drop).max(1);
        for slot in slots.iter_mut() {
            if left == 0 {
                break;
            }
            if let Some(held) = slot
                && held.is_stackable_with(drop)
                && held.count() < cap
            {
                let n = left.min(cap - held.count());
                let mut s = held.clone();
                let _ = s.set_count(held.count() + n);
                *slot = Some(s);
                left -= n;
            }
        }
        for slot in slots.iter_mut() {
            if left == 0 {
                break;
            }
            if slot.is_none() {
                let n = left.min(cap);
                let mut s = drop.clone();
                let _ = s.set_count(n);
                *slot = Some(s);
                left -= n;
            }
        }
        if left > 0 {
            let mut s = drop.clone();
            let _ = s.set_count(left);
            leftover.push(s);
        }
    }
    leftover
}

/// A block of the level, as the miner sees it.
struct Seen {
    id: String,
    key: mod_api::BlockKey,
    breakable: bool,
}

fn look(host: &dyn Host, level: LevelRef, pos: [i32; 3], miner: [i32; 3]) -> Option<Seen> {
    if pos == miner {
        return None;
    }
    let state = level.block_state(host, pos)?;
    let id = state.block().id(host);
    let states = host.block_states();
    let prop = |k: &str| level.block_property(host, pos, k);
    let ok = breakable(
        &id,
        prop("half").as_deref() == Some("upper"),
        id.ends_with("_bed") && prop("part").as_deref() == Some("foot"),
        states.is_air(state).unwrap_or(true),
        states.destroy_speed(state),
        host.block_in_tag(state.block(), "mekanism:miner_blacklist").unwrap_or(false),
    );
    Some(Seen { id, key: state.block(), breakable: ok })
}

/// The enabled filters that name something (`getEnabledFilters`, `hasFilter`).
fn active(host: &dyn Host, filters: &[MinerFilter]) -> Active {
    let mut out = Vec::new();
    for (i, f) in filters.iter().enumerate() {
        if !f.enabled || !f.has_filter() {
            continue;
        }
        let block = match f.mode {
            Mode::Item => {
                let Some(stack) = crate::miner_config::item_stack(host, &f.item) else { continue };
                Some(host.item_block(stack.item()).map_or_else(|| f.item.clone(), |b| b.id(host)))
            }
            _ => None,
        };
        out.push((i, f.clone(), block));
    }
    let tags = out.iter().any(|(_, f, _)| f.mode == Mode::Tag);
    Active { filters: out, tags }
}

/// A miner saved before the filter list: its seven filter rows (`filter_config`) and the items
/// in their slots become filters, the inverse replacement slot's item its replacement id, and
/// every item in those slots goes back to the main slots (or out on top when they are full).
/// True when anything changed.
fn migrate(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], nbt: &mut Compound, items: &mut [Option<ItemStack>]) -> bool {
    let id_of = |host: &dyn Host, i: usize| items.get(i).cloned().flatten().map(|s| s.item().id(host)).unwrap_or_default();
    let mut changed = false;
    if !nbt.contains_key(&crate::miner_config::KEY.into()) {
        let rows = crate::filters::read(nbt, 7);
        let ids: Vec<String> = slot::FILTERS.map(|i| id_of(&*host, i)).collect();
        let replaces: Vec<String> = slot::FILTER_REPLACE.map(|i| id_of(&*host, i)).collect();
        let filters = crate::miner_config::from_legacy(&rows, &ids, &replaces);
        crate::miner_config::write(nbt, &filters);
        if nbt.get(&"inverse_replace".into()).is_none() {
            let inverse = id_of(&*host, slot::REPLACE);
            nbt.insert("inverse_replace".into(), Tag::String(inverse.as_str().into()));
        }
        nbt.remove(&"filter_config".into());
        changed = true;
    }
    for i in slot::LEGACY {
        let Some(stack) = items.get_mut(i).and_then(Option::take) else { continue };
        changed = true;
        let max = host.max_stack_size(stack.item()).unwrap_or(64);
        let mut main = items[slot::MAIN].to_vec();
        let left = insert(&mut main, std::slice::from_ref(&stack), |_| max);
        items[slot::MAIN].clone_from_slice(&main);
        for s in left {
            let _ = level.pop_resource(host, [pos[0], pos[1] + 2, pos[2]], s);
        }
    }
    changed
}

struct Enchantments;
impl mod_api::Component for Enchantments {
    type Value = Tag;
    fn id(&self) -> &str {
        "minecraft:enchantments"
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

/// The tool the miner digs with (`ItemAtomicDisassembler.fullyChargedStack`, with silk touch).
fn tool(silk: bool) -> Option<ItemStack> {
    let mut stack = ItemStack::of(*DISASSEMBLER.get()?);
    if let Some(full) = crate::energy_items::capacity_of(&stack) {
        stack = crate::energy_items::with_stored(&stack, full);
    }
    if silk {
        let mut levels = Compound::new();
        levels.insert("minecraft:silk_touch".into(), Tag::Int(1));
        stack.set(&Enchantments, Tag::Compound(levels)).ok()?;
    }
    Some(stack)
}

/// Items the miner dug that had no room (`overflow`): saved with it, and while there are any it
/// mines nothing.
const OVERFLOW: &str = "overflow";

/// Puts the overflow into the main slots as far as it fits (`tryAddOverflow`). True when none is
/// left.
fn add_overflow(host: &dyn Host, nbt: &mut Compound, items: &mut [Option<ItemStack>]) -> bool {
    let Some(Tag::List(saved)) = nbt.get(&OVERFLOW.into()) else { return true };
    let stacks: Vec<ItemStack> = saved
        .iter()
        .filter_map(|t| match t {
            Tag::Compound(c) => ItemStack::from_nbt(host, c),
            _ => None,
        })
        .collect();
    let left = insert(&mut items[slot::MAIN], &stacks, |st| host.max_stack_size(st.item()).unwrap_or(64));
    let done = left.is_empty();
    save_overflow(host, nbt, &left);
    done
}

fn save_overflow(host: &dyn Host, nbt: &mut Compound, stacks: &[ItemStack]) {
    if stacks.is_empty() {
        nbt.remove(&OVERFLOW.into());
    } else {
        nbt.insert(OVERFLOW.into(), Tag::List(stacks.iter().filter_map(|s| s.to_nbt(host)).map(Tag::Compound).collect()));
    }
}

/// The items lying about `pos`, by entity.
fn lying(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Vec<(mod_api::EntityRef, ItemStack)> {
    let at = pos.map(f64::from);
    let found = level.entities_in(host, at.map(|v| v - 0.5), at.map(|v| v + 1.5)).unwrap_or_default();
    found.into_iter().filter_map(|e| Some((e, host.item_entity(e)?.stack(host)?))).collect()
}

/// One search step: up to [`SEARCH_PER_TICK`] blocks counted.
fn search_step(host: &dyn Host, level: LevelRef, miner: [i32; 3], s: &mut State, filters: &Active) {
    let size = s.total_size();
    let end = (s.cursor + SEARCH_PER_TICK).min(size);
    for i in s.cursor..end {
        if let Some(seen) = look(host, level, s.position(miner, i), miner)
            && seen.breakable
            && wanted(filters.matching(host, Some(seen.key), &seen.id).is_some(), s.inverse)
        {
            s.to_mine += 1;
        }
    }
    s.cursor = end;
    if end >= size {
        s.search = Search::Finished;
        s.mine_cursor = size - 1;
    }
}

/// Mines the next wanted block from the top down (`tryMineBlock`). True when one was mined.
#[allow(clippy::too_many_arguments)]
fn mine_step(host: &mut dyn ServerHost, level: LevelRef, miner: [i32; 3], s: &mut State, nbt: &mut Compound, items: &mut [Option<ItemStack>], filters: &Active, how: Mining) -> bool {
    let stop = (s.mine_cursor - SEARCH_PER_TICK).max(-1);
    while s.mine_cursor > stop {
        let i = s.mine_cursor;
        let pos = s.position(miner, i);
        let Some(seen) = look(&*host, level, pos, miner) else {
            s.mine_cursor -= 1;
            continue;
        };
        let matched = if seen.breakable { filters.matching(&*host, Some(seen.key), &seen.id) } else { None };
        if !(seen.breakable && wanted(matched.is_some(), s.inverse)) {
            s.mine_cursor -= 1;
            continue;
        }
        // The matching filter's replacement, or inverse mode's (`setReplace`).
        let (target_id, requires) = match matched.and_then(|f| filters.filter(f)) {
            Some(f) => (f.replace.clone(), f.requires),
            None => (s.inverse_replace.clone(), s.inverse_requires),
        };
        let target = crate::miner_config::item_stack(&*host, &target_id);
        if requires && target.as_ref().is_some_and(|t| !replacement(host, level, miner, items, t, how, false)) {
            // `missingStack`: wait for the block to put back.
            s.missing = target_id;
            return false;
        }
        s.missing.clear();
        let Some(tool) = tool(s.silk) else { return false };
        let max = |host: &dyn Host, st: &ItemStack| host.max_stack_size(st.item()).unwrap_or(64);
        // A dry roll first: wait while the drops wouldn't fit.
        let trial = level.block_drops(host, pos, Some(&tool), None).ok().flatten().unwrap_or_default();
        let mut main = items[slot::MAIN].to_vec();
        if !insert(&mut main, &trial, |st| max(&*host, st)).is_empty() {
            return false;
        }
        // Experience comes out as orbs: kept with the containment upgrade, else lost
        // (`DropsWithXp`, `hasXpContainment`).
        let dim = host.dimension().to_owned();
        let lo = [f64::from(pos[0]) - 0.5, f64::from(pos[1]) - 0.5, f64::from(pos[2]) - 0.5];
        let hi = [f64::from(pos[0]) + 1.5, f64::from(pos[1]) + 1.5, f64::from(pos[2]) + 1.5];
        let orbs_before: Vec<u32> = host.experience_orbs(&dim, lo, hi).iter().map(|o| o.id).collect();
        let lying_before: Vec<_> = lying(&*host, level, pos).into_iter().map(|(e, _)| e).collect();
        let Ok(Some(mut drops)) = level.destroy_block(host, pos, true, Some(&tool), true) else {
            s.mine_cursor -= 1;
            continue;
        };
        for orb in host.experience_orbs(&dim, lo, hi) {
            if !orbs_before.contains(&orb.id) {
                if how.contain {
                    s.experience = crate::laser::contained(s.experience, i64::from(orb.value) * i64::from(orb.count));
                }
                host.set_experience_orb(&dim, orb.id, Some(0), None, Some(6000));
            }
        }
        // What fell out besides, a chest's contents say (`fallbackItemCollector`).
        for (entity, stack) in lying(&*host, level, pos) {
            if !lying_before.contains(&entity) && entity.discard(host) {
                drops.push(stack);
            }
        }
        // What has no room waits in the miner: its contents, or a roll bigger than the dry one.
        let leftover = insert(&mut items[slot::MAIN], &drops, |st| max(&*host, st));
        save_overflow(&*host, nbt, &leftover);
        if let Some(t) = target
            && replacement(host, level, miner, items, &t, how, true)
            && let Some(state) = host.item_block(t.item()).and_then(|b| host.block_state_default(b))
        {
            let _ = level.set_block(host, pos, state, mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS);
        }
        s.mine_cursor -= 1;
        s.to_mine = (s.to_mine - 1).max(0);
        return true;
    }
    if s.mine_cursor < 0 {
        s.to_mine = 0;
    }
    false
}

/// Whether a stone generator upgrade makes `target` for free (`getReplace`).
pub fn generated(target: &str, stone_generator: bool) -> bool {
    stone_generator && matches!(target, "minecraft:stone" | "minecraft:cobblestone")
}

/// How the miner mines: its upgrades and auto-pull.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mining {
    pub stone_generator: bool,
    pub pull: bool,
    pub contain: bool,
}

/// `getReplace`: one `target` block to put back where one was mined, from the main slots first,
/// then the stone generator upgrade, then (auto-pull) the inventory on top. With `take` false it
/// only says whether there is one.
fn replacement(host: &mut dyn ServerHost, level: LevelRef, miner: [i32; 3], items: &mut [Option<ItemStack>], target: &ItemStack, how: Mining, take: bool) -> bool {
    if host.item_block(target.item()).is_none() {
        return false;
    }
    for i in slot::MAIN {
        if let Some(st) = items[i].as_ref().filter(|st| st.item() == target.item()) {
            if take {
                let n = st.count();
                items[i] = (n > 1).then(|| st.with_count(n - 1));
            }
            return true;
        }
    }
    if generated(&target.item().id(&*host), how.stone_generator) {
        return true;
    }
    how.pull && pull_one(host, level, [miner[0], miner[1] + 2, miner[2]], target, take)
}

/// Takes one `target` from the inventory at `at`, from below (only looks when `take` is false).
fn pull_one(host: &mut dyn ServerHost, level: LevelRef, at: [i32; 3], target: &ItemStack, take: bool) -> bool {
    let Some(cap) = level.capability(host, &mod_api::ITEMS, at, Some(mod_api::Direction::Down)) else { return false };
    let want = mod_api::ItemResource::of(target);
    for i in 0..cap.size(host) {
        if cap.resource(host, i).as_ref() != Some(&want) || cap.amount(host, i) == 0 {
            continue;
        }
        if !take {
            return true;
        }
        let w = want.clone();
        let got: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, i, &w, 1)));
        if got == Ok(1) {
            return true;
        }
    }
    false
}

/// Where auto-eject sends to: behind the miner's top, two blocks back, entered from the side
/// facing the miner.
pub fn eject_target(miner: [i32; 3], facing: mod_api::Direction) -> [i32; 3] {
    let back = facing.opposite().normal();
    [miner[0] + 2 * back[0], miner[1] + 1, miner[2] + 2 * back[2]]
}

/// Auto-eject: the first main slot stack that something takes, as much as it takes.
fn eject(host: &mut dyn ServerHost, level: LevelRef, miner: [i32; 3], items: &mut [Option<ItemStack>]) {
    let Some(facing) = level.block_property(&*host, miner, "facing").as_deref().and_then(crate::transfer::direction) else { return };
    let target = eject_target(miner, facing);
    for i in slot::MAIN {
        let Some(stack) = items[i].clone() else { continue };
        let resource = mod_api::ItemResource::of(&stack);
        let amount = stack.count();
        let sent = if crate::transporters::is_transporter(&*host, level, target) {
            crate::transporters::insert(host, level, target, facing, &resource, amount, None)
        } else {
            let Some(cap) = level.capability(host, &mod_api::ITEMS, target, Some(facing)) else { return };
            let went: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert_any(h, tx, &resource, amount)));
            went.unwrap_or(0)
        };
        if sent > 0 {
            items[i] = (sent < amount).then(|| stack.with_count(amount - sent));
            return;
        }
    }
}

/// The chunks an anchored miner keeps loaded: its own, and the one it mines in.
pub fn anchored_chunks(miner: [i32; 3], mining: Option<[i32; 3]>) -> Vec<[i32; 2]> {
    let own = [miner[0] >> 4, miner[2] >> 4];
    let mut out = vec![own];
    if let Some(at) = mining.map(|p| [p[0] >> 4, p[2] >> 4]).filter(|c| *c != own) {
        out.push(at);
    }
    out
}

struct Miner;

/// What the miner rolls drops with.
static DISASSEMBLER: std::sync::OnceLock<mod_api::ItemKey> = std::sync::OnceLock::new();

#[mod_api::horizon_part]
impl mod_api::BlockPart for Miner {}

/// `GuiDigitalMiner`: the default size plus 76 down.
const SCREEN_W: f32 = 176.0;
const SCREEN_H: f32 = 242.0;
const INVENTORY_Y: f32 = 160.0;
/// `GuiInnerScreen` (7, 19, 77 × 69) and the missing block slot (64, 21).
const INNER: [f32; 4] = [7.0, 19.0, 77.0, 69.0];
const MISSING_SLOT: [f32; 2] = [64.0, 21.0];
/// `GuiVerticalPowerBar` (157, 39, 47 high, framed).
const POWER: [f32; 4] = [157.0, 39.0, 6.0, 49.0];
/// The experience tab (`GuiXpContainmentTab`, right edge, 90), shown with the upgrade in.
const XP_TAB: [f32; 4] = [176.0, 90.0, 26.0, 18.0];
const XP_TAB_COLOR: u32 = 0xFF_80_FF_20;
/// The digital switches (`LOWER_ICON`: the switch, then the icon 21 down).
const SWITCHES: [(i32, [f32; 4], &str); 3] = [
    (button::EJECT, [19.0, 56.0, 15.0, 31.0], "mekanism:switch/eject"),
    (button::PULL, [38.0, 56.0, 15.0, 31.0], "mekanism:switch/input"),
    (button::SILK, [57.0, 56.0, 15.0, 31.0], "mekanism:switch/silk"),
];
/// Start, Stop, Config, Reset (`TranslationButton`s 61 × 18 from 87, 19, 17 apart).
const BUTTONS: [(i32, [f32; 4], &str); 4] = [
    (button::START, [87.0, 19.0, 61.0, 18.0], "button.mekanism.start"),
    (button::STOP, [87.0, 36.0, 61.0, 18.0], "button.mekanism.stop"),
    (button::CONFIG, [87.0, 53.0, 61.0, 18.0], "button.mekanism.config"),
    (button::RESET, [87.0, 70.0, 61.0, 18.0], "miner.mekanism.reset"),
];

fn spec() -> crate::machine_screen::Spec {
    crate::machine_screen::Spec {
        id: "digital_miner",
        base_usage: base_usage(),
        upgrades: slot::UPGRADES,
        width: SCREEN_W,
        title_y: 6.0,
        inventory_label: [8.0, SCREEN_H - 94.0],
        energy_tab: true,
        redstone: true,
        title_span: None,
    }
}

fn screen_slots() -> Vec<Option<[f32; 2]>> {
    let off = Some([-10_000.0, -10_000.0]);
    let mut out = Vec::with_capacity(slot::COUNT);
    for y in 0..3 {
        for x in 0..9 {
            out.push(Some([8.0 + 18.0 * x as f32, 92.0 + 18.0 * y as f32]));
        }
    }
    out.push(Some([152.0, 20.0]));
    // The upgrade slots live in the upgrade window; the old filter slots are empty and hidden.
    out.extend(std::iter::repeat_n(off, slot::COUNT - out.len()));
    out
}

fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    crate::mb_screen::inside(at, r)
}

/// The button at `at` on the main screen.
pub fn button_at(at: [f32; 2]) -> Option<i32> {
    BUTTONS.iter().chain(SWITCHES.iter()).find(|(_, r, _)| inside(at, *r)).map(|(id, _, _)| *id)
}

/// Whether a main screen button can be pressed (`setCheckActive`).
fn button_active(id: i32, search: i32, running: bool) -> bool {
    match id {
        button::START => search == Search::Idle as i32 || !running,
        button::STOP => search != Search::Idle as i32 && running,
        button::CONFIG => search == Search::Idle as i32,
        _ => true,
    }
}

fn world_range(host: &dyn Host, level: LevelRef) -> (i32, i32) {
    level.height(host).map_or((-64, 319), |(min, height)| (min, min + height - 1))
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Miner {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        State::default().write(&mut nbt);
        crate::miner_config::write(&mut nbt, &[]);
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
        fields.items.resize(fields.items.len().max(slot::COUNT), None);
        fields.data.resize(fields.data.len().max(data::COUNT), 0);
        migrate(host, level, pos, &mut fields.nbt, &mut fields.items);
        let mut s = State::read(&fields.nbt);
        let installed = crate::upgrade_install::tick(&*host, "digital_miner", &mut fields.items, slot::UPGRADES, &mut fields.nbt);
        crate::upgrade_install::send(host, pos, &mut fields.nbt);
        let upgrades = installed.upgrades();
        let (bottom, top) = world_range(&*host, level);
        let per_tick = energy_per_tick(energy::energy_per_tick(base_usage(), &upgrades), &s, top - bottom + 1);
        let ticks = energy::ticks_required(base_ticks(), &upgrades);
        let cap = per_tick * energy::storage_multiplier(ticks, 1);
        crate::sides::note_energy_capacity(&mut fields.nbt, cap);
        s.energy = s.energy.clamp(0, cap);
        crate::machines::charge_from_slot(&*host, &mut fields.items, slot::ENERGY, &mut s.energy, cap);
        let enabled = active(&*host, &crate::miner_config::read(&fields.nbt));
        let contain = installed.has("mekanism:xp_containment");
        let how = Mining { stone_generator: installed.has("mekanism:stone_generator"), pull: s.pull, contain };
        // `isPowered`: its own signal or any bounding block's (`numPowering`).
        let powered = std::iter::once([0, 0, 0])
            .chain(crate::bounding::offsets(crate::bounding::Footprint::Miner, "north"))
            .any(|o| level.has_neighbor_signal(&*host, [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]));
        let can_function = crate::redstone::update(&mut fields.nbt, powered);
        let mut active = false;
        if s.search == Search::Searching {
            search_step(&*host, level, pos, &mut s, &enabled);
        } else if add_overflow(&*host, &mut fields.nbt, &mut fields.items) && can_function && s.running && s.search == Search::Finished && s.to_mine > 0 && s.energy >= per_tick {
            s.energy -= per_tick;
            active = true;
            if s.delay > 0 {
                s.delay -= 1;
            }
            if s.delay == 0 && mine_step(host, level, pos, &mut s, &mut fields.nbt, &mut fields.items, &enabled, how) {
                s.delay = ticks as i32;
            }
        }
        if s.eject && s.eject_delay == 0 {
            eject(host, level, pos, &mut fields.items);
            s.eject_delay = 10;
        } else if s.eject_delay > 0 {
            s.eject_delay -= 1;
        }
        let mining = (s.running && s.search == Search::Finished && s.mine_cursor >= 0).then(|| s.position(pos, s.mine_cursor));
        let want = if installed.has("mekanism:anchor") { anchored_chunks(pos, mining) } else { Vec::new() };
        crate::stabilizer::keep_forced(host, level, pos, &mut fields.nbt, &want);
        crate::active::show(host, level, pos, active);
        s.write(&mut fields.nbt);
        // `getRedstoneLevel` over `getInventorySlots`: the main slots and the energy slot.
        let signal = crate::comparator::from_items(&*host, &fields.items[..=slot::ENERGY]);
        if crate::comparator::report(host, level, pos, signal) {
            crate::bounding_ports::notify_comparators(host, level, pos);
        }
        let mut d = [0i32; data::COUNT];
        d[data::ENERGY..data::ENERGY + 2].copy_from_slice(&machine::split_data(s.energy));
        d[data::CAPACITY..data::CAPACITY + 2].copy_from_slice(&machine::split_data(cap));
        d[data::PER_TICK..data::PER_TICK + 2].copy_from_slice(&machine::split_data(per_tick));
        d[data::TO_MINE..data::TO_MINE + 2].copy_from_slice(&machine::split_data(i64::from(s.to_mine)));
        d[data::STATE] = s.search as i32;
        d[data::RUNNING] = s.running as i32;
        d[data::RADIUS] = s.radius;
        d[data::MIN_Y] = s.min_y;
        d[data::MAX_Y] = s.max_y;
        d[data::SILK] = s.silk as i32;
        d[data::INVERSE] = s.inverse as i32;
        d[data::EJECT] = s.eject as i32;
        d[data::PULL] = s.pull as i32;
        for (i, v) in pos.iter().enumerate() {
            d[data::POS + 2 * i..data::POS + 2 * i + 2].copy_from_slice(&machine::split_data(i64::from(*v)));
        }
        d[data::XP..data::XP + 2].copy_from_slice(&machine::split_data(s.experience));
        d[data::XP_UPGRADE] = i32::from(contain);
        d[data::REDSTONE] = crate::redstone::data(&fields.nbt);
        d[data::MISSING] = i32::from(!s.missing.is_empty());
        d[data::MISSING_ID..data::COUNT].copy_from_slice(&crate::mb_screen::pack_text(&s.missing));
        fields.data[..data::COUNT].copy_from_slice(&d);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn pre_remove_side_effects(&self, _: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::PreRemoveSideEffectsEvent<'_>) {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        crate::stabilizer::pre_remove(&event.entity.nbt, pos);
        // `preRemoveSideEffects`: the kept experience drops as orbs.
        crate::laser::drop_experience_later(pos, State::read(&event.entity.nbt).experience);
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        if crate::redstone::press(&mut fields.nbt, event.context.id) {
            *event.entity = fields;
            return;
        }
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, slot::UPGRADES, event.context) {
            *event.entity = fields;
            return;
        }
        let mut s = State::read(&fields.nbt);
        match event.context.id {
            crate::sides::button::NOTHING => return,
            button::CONFIG => {
                if s.configurable() {
                    crate::miner_config::open(host, event.context.player, event.context.pos);
                }
                return;
            }
            button::XP => {
                let Some(player) = host.player(event.context.player) else { return };
                if s.experience <= 0 || !player.give_experience_points(host, s.experience as u32) {
                    return;
                }
                s.experience = 0;
            }
            id => s.press(id),
        }
        s.write(&mut fields.nbt);
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen {
            width: SCREEN_W,
            height: SCREEN_H,
            slots: machine::screen_slots(screen_slots()),
            inventory_y: INVENTORY_Y,
            inventory_x: 8.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        if let Some(b) = crate::machine_screen::click(&spec(), event.at, event.right) {
            return Some(b);
        }
        if event.right {
            return None;
        }
        let d = event.data;
        if d.get(data::XP_UPGRADE) == Some(&1) && inside(event.at, XP_TAB) {
            return Some(button::XP);
        }
        let id = button_at(event.at)?;
        let (search, running) = (d.get(data::STATE).copied().unwrap_or(0), d.get(data::RUNNING) == Some(&1));
        if !button_active(id, search, running) {
            return Some(crate::sides::button::NOTHING);
        }
        // `GuiDigitalSwitch`: beeps off when it was on.
        let state = match id {
            button::EJECT => Some(data::EJECT),
            button::PULL => Some(data::PULL),
            button::SILK => Some(data::SILK),
            _ => None,
        };
        if let Some(slot) = state {
            crate::gui::beep(host, d.get(slot).is_none_or(|v| *v == 0));
        }
        Some(id)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() < data::COUNT {
            return;
        }
        let tr = |key: &str, arg: &str| crate::mb_screen::tr(host, key, &[arg]);
        let energy = machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]);
        let cap = machine::join_data(d[data::CAPACITY], d[data::CAPACITY + 1]);
        let per_tick = machine::join_data(d[data::PER_TICK], d[data::PER_TICK + 1]);
        let j = |v: i64| crate::mb_screen::joules(v.max(0) as u64);
        if !crate::machine_screen::window_covers(&spec(), event.at) {
            if inside(event.at, crate::machine_screen::ENERGY_TAB) {
                // `GuiDigitalMiner`'s energy tab.
                event.lines.push(tr("miner.mekanism.energy_capacity", &j(cap)));
                event.lines.push(tr("gui.mekanism.needed_per_tick", &j(per_tick)));
                event.lines.push(tr("miner.mekanism.buffer_free", &j(cap - energy)));
                return;
            }
            if d[data::XP_UPGRADE] == 1 && inside(event.at, XP_TAB) {
                event.lines.push(format!("{} XP", machine::join_data(d[data::XP], d[data::XP + 1])));
                event.lines.push(tr("tab.mekanism.xp_containment", ""));
            }
            if inside(event.at, [MISSING_SLOT[0], MISSING_SLOT[1], 18.0, 18.0]) {
                event.lines.push(tr(if d[data::MISSING] != 0 { "miner.mekanism.missing_block" } else { "miner.mekanism.well" }, ""));
            }
            // `GuiDigitalSwitch` tooltips (`AUTO_EJECT`, `AUTO_PULL`, `MINER_SILK`).
            match button_at(event.at) {
                Some(button::EJECT) => event.lines.push(tr("auto.mekanism.eject", "")),
                Some(button::PULL) => event.lines.push(tr("auto.mekanism.pull", "")),
                Some(button::SILK) => event.lines.push(tr("miner.mekanism.silk_touch", "")),
                _ => {}
            }
        }
        event.lines.extend(crate::machine_screen::tooltip(host, &spec(), 1, energy, cap, event.at, crate::redstone::shown(d[data::REDSTONE])));
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < data::COUNT {
            return;
        }
        let [ox, oy] = event.origin;
        let slots = screen_slots();
        crate::gui::background(&mut *event.draw, event.origin, [SCREEN_W, SCREEN_H], &slots, |i| if i == slot::ENERGY { crate::gui::SlotKind::Power } else { crate::gui::SlotKind::Normal }, [8.0, INVENTORY_Y]);
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |key: &str, arg: &str| crate::mb_screen::tr(host, key, &[arg]);
        crate::machine_screen::draw(host, spec(), draw, event.origin, crate::redstone::shown(d[data::REDSTONE]));
        if d[data::XP_UPGRADE] == 1 {
            crate::gui::side_tab(draw, at(XP_TAB), false, XP_TAB_COLOR, "mekanism:tab/xp_containment");
        }
        let energy = machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]);
        let cap = machine::join_data(d[data::CAPACITY], d[data::CAPACITY + 1]);
        let per_tick = machine::join_data(d[data::PER_TICK], d[data::PER_TICK + 1]);
        crate::gui::power_bar(draw, at(POWER), energy as f32 / cap.max(1) as f32);
        crate::gui::retip(crate::gui::Tip::Energy(energy.max(0) as u64, cap.max(0) as u64));
        // The inner screen: how it runs, the search, what is left.
        let running = d[data::RUNNING] != 0;
        let status = if per_tick > cap {
            tr("miner.mekanism.low_power", "")
        } else if running {
            tr("miner.mekanism.running", "")
        } else {
            tr("chemical_mode.mekanism.idle", "")
        };
        let search = match d[data::STATE] {
            1 => tr("miner.mekanism.searching", ""),
            2 => tr("miner.mekanism.ready", ""),
            _ => tr("miner.mekanism.idle", ""),
        };
        let to_mine = machine::join_data(d[data::TO_MINE], d[data::TO_MINE + 1]);
        crate::mb_screen::inner_screen(draw, at(INNER), &[status, search, tr("miner.mekanism.to_mine", &to_mine.to_string())], 0.8);
        // The missing block slot: a check while all is well, else the block it waits for.
        crate::gui::slot_frame(draw, [ox + MISSING_SLOT[0] + 1.0, oy + MISSING_SLOT[1] + 1.0], crate::gui::SlotKind::Normal);
        let missing_at = [ox + MISSING_SLOT[0] + 1.0, oy + MISSING_SLOT[1] + 1.0];
        if d[data::MISSING] == 0 {
            draw.sprite("mekanism:slot/overlay/check", [0.0, 0.0, 18.0, 18.0], [missing_at[0] - 1.0, missing_at[1] - 1.0, 18.0, 18.0], None);
        } else {
            draw.fill([missing_at[0], missing_at[1], 16.0, 16.0], 0x80_FF_00_00);
            let id = crate::mb_screen::unpack_text(&d[data::MISSING_ID..data::COUNT]);
            if let Some(stack) = crate::miner_config::item_stack(host, &id) {
                draw.gui_draw_item_with(&stack, missing_at, None);
            }
        }
        // `GuiDigitalSwitch` (`LOWER_ICON`): on over off, the icon below.
        let on_text = tr("boolean.mekanism.on_caps", "");
        let off_text = tr("boolean.mekanism.off_caps", "");
        for (id, r, icon) in SWITCHES {
            let on = match id {
                button::EJECT => d[data::EJECT] != 0,
                button::PULL => d[data::PULL] != 0,
                _ => d[data::SILK] != 0,
            };
            for (i, (label, lit)) in [(&on_text, on), (&off_text, !on)].into_iter().enumerate() {
                let sw = [ox + r[0], oy + r[1] + 9.0 * i as f32, 15.0, 8.0];
                let sprite = if lit { "mekanism:switch/selected" } else { "mekanism:switch/unselected" };
                if !draw.sprite(sprite, [0.0, 0.0, 15.0, 8.0], sw, None) {
                    draw.fill(sw, if lit { 0xFF_3C_FE_9A } else { 0xFF_1F_3B_2A });
                }
                let w = draw.text_width(label) * 0.6;
                draw.text_scaled(label, [sw[0] + (15.0 - w) / 2.0, sw[1] + 2.0], 0xFF_10_10_10, false, 0.6);
            }
            draw.sprite(icon, [0.0, 0.0, 5.0, 5.0], [ox + r[0] + 5.0, oy + r[1] + 21.0, 5.0, 5.0], None);
        }
        let (search_state, running) = (d[data::STATE], d[data::RUNNING] != 0);
        for (id, r, key) in BUTTONS {
            let r = at(r);
            let active = button_active(id, search_state, running);
            crate::gui::button_frame(draw, r, active);
            let label = tr(key, "");
            let w = draw.text_width(&label);
            draw.text(&label, [r[0] + (r[2] - w) / 2.0, r[1] + (r[3] - 8.0) / 2.0], if active { 0xFF_FF_FF_FF } else { 0xFF_A0_A0_A0 }, true);
        }
    }
}

/// The slots mined blocks go to (`mainSlots`), the first of the inventory.
pub const MAIN_SLOTS: usize = 27;

/// `isReplaceTarget`: whether the miner with saved data `nbt` places `item` where it mined. In
/// inverse mode only its own replacement counts, else any enabled filter's.
pub fn is_replace_target(nbt: &Compound, item: &str) -> bool {
    let s = State::read(nbt);
    if s.inverse {
        return !s.inverse_replace.is_empty() && s.inverse_replace == item;
    }
    crate::miner_config::read(nbt).iter().any(|f| f.enabled && !f.replace.is_empty() && f.replace == item)
}

pub fn register(r: &mut dyn Registrar) {
    let _ = DISASSEMBLER.set(r.item_key("mekanism:atomic_disassembler"));
    let block = r.block_key(ID);
    r.menu_part(ID, MinerSlots);
    let main: Vec<usize> = slot::MAIN.collect();
    let mut inputs = main.clone();
    inputs.push(slot::ENERGY);
    r.block_container(
        &block,
        ModContainer {
            slots: slot::COUNT,
            // No face of its own: items go through the bounding blocks' ports, which decide what
            // goes in and out (`bounding_ports.rs`).
            faces: std::array::from_fn(|_| Vec::new()),
            inputs,
            outputs: main,
            menu: Some(ID.to_owned()),
            ..Default::default()
        },
    );
    let most = energy::clamp_i32(energy_per_tick(energy::energy_per_tick(base_usage(), &Upgrades { speed: energy::MAX_UPGRADES, ..Default::default() }), &State { silk: true, radius: max_radius(), min_y: -64, max_y: 319, ..State::default() }, 384) * energy::STORAGE_MULTIPLIER);
    // Its own energy port is its bottom (`notEnergyPort`); the others are bounding blocks'.
    let insert_faces = mod_api::Direction::ALL.map(|d| d == mod_api::Direction::Down);
    r.block_energy(&block, ModEnergyBuffer { capacity: most, max_insert: most, max_extract: 0, insert_faces, extract_faces: [false; 6], ..Default::default() });
    let be = r.block_entity_type(&crate::mek_id(ID)).blocks(&[ID]).build();
    r.block_entity_part(&be, Miner).expect("mekanism digital miner type");
    crate::sides::provide_capped_energy(r, &be);
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
    crate::miner_config::register(r);
}

/// Only upgrades go in the upgrade slots; the old filter slots take nothing.
struct MinerSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for MinerSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container != mod_api::MenuContainer::Main {
            return;
        }
        crate::upgrade_install::slot_rule(host, "digital_miner", slot::UPGRADES, event);
        if slot::LEGACY.contains(&event.slot) {
            event.may_place = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slots_lie_in_the_panel() {
        crate::gui::assert_slots_inside("digital_miner", [SCREEN_W, SCREEN_H], INVENTORY_Y, &screen_slots());
    }

    #[test]
    fn replacement_blocks_are_those_of_the_mode() {
        let mut s = State { inverse: true, inverse_replace: "minecraft:dirt".into(), ..State::default() };
        let mut nbt = Compound::new();
        s.write(&mut nbt);
        assert!(is_replace_target(&nbt, "minecraft:dirt") && !is_replace_target(&nbt, "minecraft:stone"));
        s.inverse = false;
        s.write(&mut nbt);
        assert!(!is_replace_target(&nbt, "minecraft:dirt"));
        assert_eq!((slot::MAIN.start, slot::MAIN.end, slot::ENERGY), (0, MAIN_SLOTS, MAIN_SLOTS));
    }

    #[test]
    fn the_area_runs_x_then_z_then_y_from_the_bottom_corner() {
        let s = State::default();
        assert_eq!(s.diameter(), 21);
        assert_eq!(s.total_size(), 21 * 21 * 61);
        assert_eq!(s.position([100, 70, 200], 0), [90, 0, 190]);
        assert_eq!(s.position([100, 70, 200], 1), [91, 0, 190]);
        assert_eq!(s.position([100, 70, 200], 21), [90, 0, 191]);
        assert_eq!(s.position([100, 70, 200], 21 * 21), [90, 1, 190]);
        assert_eq!(s.position([100, 70, 200], s.total_size() - 1), [110, 60, 210]);
    }

    #[test]
    fn energy_grows_with_silk_radius_and_height() {
        let s = State::default();
        // A 384-high world: height range 383 - 60.
        assert_eq!(energy_per_tick(40, &s, 384), 40);
        assert_eq!(energy_per_tick(40, &State { silk: true, ..State::default() }, 384), 480);
        // Radius 32 is the whole radius range: twice the cost.
        assert_eq!(energy_per_tick(40, &State { radius: 32, ..State::default() }, 384), 80);
        // Radius 21 is half of it.
        assert_eq!(energy_per_tick(40, &State { radius: 21, ..State::default() }, 384), 60);
        // The whole height doubles it too.
        assert_eq!(energy_per_tick(40, &State { min_y: -64, max_y: 319, ..State::default() }, 384), 80);
    }

    #[test]
    fn filters_pick_blocks_and_inverse_flips_them() {
        assert!(wanted(true, false));
        assert!(!wanted(false, false));
        assert!(wanted(false, true));
        assert!(!wanted(true, true));
    }

    #[test]
    fn unbreakable_liquid_and_half_blocks_are_skipped() {
        assert!(breakable("minecraft:stone", false, false, false, Some(1.5), false));
        assert!(!breakable("minecraft:bedrock", false, false, false, Some(-1.0), false));
        assert!(!breakable("minecraft:air", false, false, true, Some(0.0), false));
        assert!(!breakable("minecraft:water", false, false, false, Some(100.0), false));
        assert!(!breakable("minecraft:oak_door", true, false, false, Some(3.0), false));
        assert!(!breakable("minecraft:red_bed", false, true, false, Some(0.2), false));
        assert!(!breakable(crate::bounding::BOUNDING, false, false, false, Some(3.5), false));
        assert!(!breakable("minecraft:spawner", false, false, false, Some(5.0), true));
    }

    #[test]
    fn buttons_start_stop_and_reset_the_search() {
        let mut s = State::default();
        assert!(s.configurable());
        s.press(button::START);
        assert_eq!((s.search, s.running), (Search::Searching, true));
        assert!(!s.configurable(), "Config waits for a reset");
        // Stopping mid-search drops it.
        s.press(button::STOP);
        assert_eq!((s.search, s.running), (Search::Idle, false));
        s.press(button::START);
        s.search = Search::Finished;
        s.to_mine = 5;
        s.press(button::STOP);
        assert_eq!((s.search, s.running, s.to_mine), (Search::Finished, false, 5), "a finished search is kept");
        s.press(button::START);
        assert_eq!((s.search, s.running), (Search::Finished, true));
        // A new setting restarts the search of a running miner.
        s.reconfigured();
        assert_eq!((s.search, s.running), (Search::Searching, true));
        s.missing = "minecraft:stone".into();
        s.press(button::RESET);
        assert_eq!((s.search, s.running, s.missing.as_str()), (Search::Idle, false, ""));
        // `setCheckActive`.
        assert!(button_active(button::START, Search::Idle as i32, false));
        assert!(!button_active(button::STOP, Search::Idle as i32, false));
        assert!(!button_active(button::CONFIG, Search::Finished as i32, false));
        assert!(button_active(button::STOP, Search::Finished as i32, true));
    }

    #[test]
    fn saved_state_round_trips() {
        let s = State {
            energy: 5_000_000_000,
            radius: 3,
            min_y: -10,
            max_y: 20,
            silk: true,
            inverse: true,
            running: true,
            search: Search::Finished,
            cursor: 7,
            mine_cursor: 6,
            to_mine: 9,
            delay: 4,
            eject: true,
            pull: true,
            eject_delay: 3,
            inverse_requires: true,
            inverse_replace: "minecraft:cobblestone".into(),
            experience: 1234,
            missing: "minecraft:stone".into(),
        };
        let mut nbt = Compound::new();
        s.write(&mut nbt);
        assert_eq!(State::read(&nbt), s);
        assert_eq!(State::read(&Compound::new()), State::default());
    }

    #[test]
    fn screen_matches_gui_digital_miner() {
        assert_eq!(button_at([90.0, 20.0]), Some(button::START));
        assert_eq!(button_at([90.0, 37.0]), Some(button::STOP));
        assert_eq!(button_at([90.0, 54.0]), Some(button::CONFIG));
        assert_eq!(button_at([90.0, 87.0]), Some(button::RESET));
        assert_eq!(button_at([20.0, 57.0]), Some(button::EJECT));
        assert_eq!(button_at([58.0, 80.0]), Some(button::SILK));
        assert_eq!(button_at([10.0, 10.0]), None);
        let at = screen_slots();
        assert_eq!(at.len(), slot::COUNT);
        // The main slots run from (8, 92) under the buttons; nothing covers a slot.
        assert_eq!(at[0], Some([8.0, 92.0]));
        assert_eq!(at[slot::ENERGY], Some([152.0, 20.0]));
        for a in at.iter().flatten().filter(|a| a[0] >= 0.0) {
            assert_eq!(button_at([a[0] + 8.0, a[1] + 8.0]), None, "{a:?}");
            assert!(a[1] + 18.0 <= SCREEN_H - 94.0 + 2.0, "slots stay above the inventory label: {a:?}");
        }
        for i in slot::UPGRADES.into_iter().chain(slot::LEGACY) {
            assert!(at[i].unwrap()[0] < -1000.0, "slot {i} is off the screen");
        }
        const { assert!(data::COUNT <= 256, "the game's data slot limit") };
    }

    #[test]
    fn eject_replace_and_anchor_rules() {
        use mod_api::Direction;
        // Facing north, the back is south: two blocks south, one up.
        assert_eq!(eject_target([0, 64, 0], Direction::North), [0, 65, 2]);
        assert_eq!(eject_target([10, 64, 10], Direction::East), [8, 65, 10]);
        assert!(generated("minecraft:cobblestone", true) && generated("minecraft:stone", true));
        assert!(!generated("minecraft:dirt", true) && !generated("minecraft:stone", false));
        assert_eq!(anchored_chunks([5, 64, 5], None), vec![[0, 0]]);
        assert_eq!(anchored_chunks([5, 64, 5], Some([3, 10, 7])), vec![[0, 0]]);
        assert_eq!(anchored_chunks([5, 64, 5], Some([-3, 10, 20])), vec![[0, 0], [-1, 1]]);
        let mut s = State::default();
        s.press(button::EJECT);
        s.press(button::PULL);
        assert!(s.eject && s.pull && s.search == Search::Idle);
    }
}
