//! The digital miner (`TileEntityDigitalMiner`, `ThreadMinerSearch`, `MinerEnergyContainer`,
//! `GuiDigitalMiner`).
//!
//! It searches a square of radius 10 (up to 32) around it, from Y 0 to Y 60 (any range in the
//! world), for blocks its filters name, then mines them top down, one per 80 ticks (fewer with
//! speed upgrades) at 40 J/t, more for a bigger area and twelve times as much with silk touch.
//! Drops go into its 27 slots as a fully charged atomic disassembler's would (a netherite pickaxe
//! here); it waits when they don't fit. Inverse mode mines everything the filters don't name.
//! Start, stop, reset, silk touch, inverse, radius and Y range are set on its screen.
//!
//! Auto-eject pushes a stack from its slots every half second into the inventory (or
//! transporter) behind its top, two blocks back; a mined block is replaced by the replacement
//! slot's block, taken from its slots, made by a stone generator upgrade (stone, cobblestone) or,
//! with auto-pull, from the inventory on top; an anchor upgrade keeps its own chunk and the one
//! it mines in loaded.
//!
//! Filters (`MinerFilter`): seven, each an item filter (the block of the item in its filter slot,
//! `MinerItemStackFilter`), a tag filter (a block tag, `*` and `?` wildcards, `MinerTagFilter`)
//! or a mod id filter (the block's namespace, wildcards, `MinerModIDFilter`), with its own
//! replacement block (the slot under it) and whether mining waits for that block
//! (`requiresReplacement`). Inverse mode uses the replacement slot by the buttons and its own
//! "requires replacement". The first matching filter's settings apply. Mode, text and
//! "requires" are set in a filter window from the tab on the screen's right edge.
//!
//! With an experience containment upgrade the experience of mined blocks is kept
//! (`storedExperience`) until a player takes it with the XP button; without one it is lost, as in
//! Mekanism. A removed miner drops what it kept.
//!
//! Adapted: Mekanism's filter screens list any number of filters with an item, tag or mod id
//! picked in their own window; here there are seven rows in one window, the item filter's item
//! sits in a slot, and the tag or mod id is typed. The search runs in the tick, 2,048 blocks a
//! tick, where Mekanism uses a thread; a changed setting resets the search.

use crate::energy::{self, Upgrades};
use crate::machine::{self, Stack};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, HostBlockStates, ItemStack, LevelRef, LevelSide, MenuButtonEvent, ModContainer,
    HostTransaction, ModEnergyBuffer, Registrar, Screen, ScreenClickEvent, ScreenDrawEvent, ScreenEvent, ServerHost, Tag,
};

pub const ID: &str = "mekanism:digital_miner";
/// `UsageConfig.digitalMiner`, `GeneralConfig.minerTicksPerMine`, `minerMaxRadius`, `minerSilkMultiplier`.
pub const BASE_USAGE: u32 = 40;
pub const BASE_TICKS: u32 = 80;
pub const MAX_RADIUS: i32 = 32;
pub const SILK_MULTIPLIER: i64 = 12;
/// `TileEntityDigitalMiner` defaults.
pub const DEFAULT_RADIUS: i32 = 10;
pub const DEFAULT_HEIGHT: i32 = 60;
/// Blocks looked at per tick, searching or looking for the next block to mine.
pub const SEARCH_PER_TICK: i32 = 2_048;

pub mod slot {
    pub const MAIN: std::ops::Range<usize> = 0..27;
    pub const ENERGY: usize = 27;
    pub const UPGRADES: [usize; 2] = [28, 29];
    pub const FILTERS: std::ops::Range<usize> = 30..37;
    /// The block put back where one was mined in inverse mode (`inverseReplaceTarget`).
    pub const REPLACE: usize = 37;
    /// Each filter's replacement block (`MinerFilter.replaceTarget`), under its filter slot.
    pub const FILTER_REPLACE: std::ops::Range<usize> = 38..45;
    pub const COUNT: usize = 45;
}

/// Menu data: energy (2), capacity (2), per tick (2), to mine (2), then one each.
mod data {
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
    /// The miner's position (two slots a coordinate), for the text field.
    pub const POS: usize = 17;
    /// Stored experience (2), whether the containment upgrade is in.
    pub const XP: usize = 23;
    pub const XP_UPGRADE: usize = 25;
    pub const INVERSE_REQUIRES: usize = 26;
    /// Per filter: mode, plus 4 when it requires its replacement.
    pub const FILTER_FLAGS: usize = 27;
    /// Per filter: its text (the item id of an item filter), [`super::TEXT_SLOTS`] slots each.
    pub const FILTER_TEXT: usize = 34;
    pub const COUNT: usize = FILTER_TEXT + super::FILTER_COUNT * super::TEXT_SLOTS;
}

/// Filters, as Mekanism's screen shows them (it keeps any number).
pub const FILTER_COUNT: usize = 7;
/// Menu data slots a filter's text takes: up to 32 characters.
pub const TEXT_SLOTS: usize = 16;

/// What a filter matches (`MinerItemStackFilter`, `MinerTagFilter`, `MinerModIDFilter`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Item,
    Tag,
    Mod,
}

impl Mode {
    fn of(b: i32) -> Self {
        match b {
            1 => Mode::Tag,
            2 => Mode::Mod,
            _ => Mode::Item,
        }
    }
    pub fn next(self) -> Self {
        match self {
            Mode::Item => Mode::Tag,
            Mode::Tag => Mode::Mod,
            Mode::Mod => Mode::Item,
        }
    }
}

/// A filter's settings; an item filter's item is its filter slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub mode: Mode,
    pub text: String,
    pub requires: bool,
}

pub fn read_filters(nbt: &Compound) -> [Filter; FILTER_COUNT] {
    let mut out: [Filter; FILTER_COUNT] = Default::default();
    if let Some(Tag::List(list)) = nbt.get(&"filter_config".into()) {
        for (f, t) in out.iter_mut().zip(list) {
            let Tag::Compound(c) = t else { continue };
            f.mode = Mode::of(int(c, "mode").unwrap_or(0));
            f.requires = int(c, "requires").unwrap_or(0) != 0;
            if let Some(Tag::String(text)) = c.get(&"text".into()) {
                f.text = text.to_string_lossy();
            }
        }
    }
    out
}

pub fn write_filters(nbt: &mut Compound, filters: &[Filter; FILTER_COUNT]) {
    let list = filters
        .iter()
        .map(|f| {
            let mut c = Compound::new();
            c.insert("mode".into(), Tag::Byte(f.mode as i8));
            c.insert("requires".into(), Tag::Byte(i8::from(f.requires)));
            c.insert("text".into(), Tag::String(f.text.as_str().into()));
            Tag::Compound(c)
        })
        .collect();
    nbt.insert("filter_config".into(), Tag::List(list));
}

/// `WildcardMatcher.matches`: `*` any run of characters, `?` any one.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Whether filter `f` matches a block (`canFilter`): an item filter by its item's block
/// (`item_block`), a tag filter by one of the block's tags, a mod id filter by its namespace.
pub fn filter_matches(f: &Filter, item_block: Option<&str>, block: &str, block_tags: &[String]) -> bool {
    match f.mode {
        Mode::Item => item_block == Some(block),
        Mode::Tag => !f.text.is_empty() && block_tags.iter().any(|t| glob(&f.text, t)),
        Mode::Mod => !f.text.is_empty() && glob(&f.text, block.split_once(':').map_or("minecraft", |(ns, _)| ns)),
    }
}

/// Menu buttons.
mod button {
    pub const START: i32 = 0;
    pub const STOP: i32 = 1;
    pub const RESET: i32 = 2;
    pub const SILK: i32 = 3;
    pub const INVERSE: i32 = 4;
    pub const RADIUS_DOWN: i32 = 5;
    pub const RADIUS_UP: i32 = 6;
    pub const MIN_DOWN: i32 = 7;
    pub const MIN_UP: i32 = 8;
    pub const MAX_DOWN: i32 = 9;
    pub const MAX_UP: i32 = 10;
    pub const EJECT: i32 = 11;
    pub const PULL: i32 = 12;
    /// `20 + filter` steps its mode, `30 + filter` toggles its "requires replacement".
    pub const MODE: i32 = 20;
    pub const REQUIRES: i32 = 30;
    pub const INVERSE_REQUIRES: i32 = 40;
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
    /// `inverseRequiresReplacement`.
    pub inverse_requires: bool,
    /// `storedExperience`.
    pub experience: i64,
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
            experience: 0,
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
            experience: i64::from(int(nbt, "experience").unwrap_or(0).max(0)),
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

    /// A menu button, with the world's Y range.
    pub fn press(&mut self, id: i32, world: (i32, i32)) {
        let (bottom, top) = world;
        match id {
            button::START => self.start(),
            button::STOP => self.stop(),
            button::RESET => self.reset(),
            button::SILK => {
                self.silk = !self.silk;
            }
            button::EJECT => self.eject = !self.eject,
            button::PULL => self.pull = !self.pull,
            button::INVERSE_REQUIRES => self.inverse_requires = !self.inverse_requires,
            button::INVERSE => {
                self.inverse = !self.inverse;
                self.reconfigured();
            }
            button::RADIUS_DOWN | button::RADIUS_UP => {
                let step = if id == button::RADIUS_UP { 1 } else { -1 };
                self.radius = (self.radius + step).clamp(0, MAX_RADIUS);
                self.reconfigured();
            }
            button::MIN_DOWN | button::MIN_UP => {
                let step = if id == button::MIN_UP { 5 } else { -5 };
                self.min_y = (self.min_y + step).clamp(bottom, self.max_y);
                self.reconfigured();
            }
            button::MAX_DOWN | button::MAX_UP => {
                let step = if id == button::MAX_UP { 5 } else { -5 };
                self.max_y = (self.max_y + step).clamp(self.min_y, top);
                self.reconfigured();
            }
            _ => {}
        }
    }
}

/// `MinerEnergyContainer.calculateEnergyPerTick`: the machine's rate, times the silk touch
/// multiplier and the share of the radius and height above the defaults.
pub fn energy_per_tick(base: i64, s: &State, world_height: i32) -> i64 {
    let mut per_tick = base as f64;
    if s.silk {
        per_tick *= SILK_MULTIPLIER as f64;
    }
    let radius_range = f64::from(MAX_RADIUS - DEFAULT_RADIUS);
    let height_range = f64::from(world_height - 1 - DEFAULT_HEIGHT);
    let radius_cost = if radius_range == 0.0 { 0.0 } else { (f64::from(s.radius - DEFAULT_RADIUS) / radius_range).max(0.0) };
    let height_cost = if height_range <= 0.0 { 0.0 } else { (f64::from(s.max_y - s.min_y - DEFAULT_HEIGHT) / height_range).max(0.0) };
    (per_tick * (1.0 + radius_cost) * (1.0 + height_cost)).ceil() as i64
}

/// Whether a block is mined: a filter matched it, flipped in inverse mode (`inverse ==
/// (matchingFilter == null)`).
pub fn wanted(matched: bool, inverse: bool) -> bool {
    inverse != matched
}

/// The filters as the search uses them: each with its item's block id (item filters), and
/// whether any needs block tags.
pub struct Active {
    pub filters: Vec<(usize, Filter, Option<String>)>,
    pub tags: bool,
}

impl Active {
    /// The first filter that matches the block, by index (`getEnabledFilters` order).
    pub fn matching(&self, host: &dyn Host, block_key: Option<mod_api::BlockKey>, block: &str) -> Option<usize> {
        let tags = if self.tags { block_key.map(|k| block_tags(host, k, block)).unwrap_or_default() } else { Vec::new() };
        self.filters.iter().find(|(_, f, item)| filter_matches(f, item.as_deref(), block, &tags)).map(|(i, _, _)| *i)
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

/// The enabled filters: an item filter with an item in its slot, a tag or mod id filter with text.
fn active(host: &dyn Host, items: &[Option<ItemStack>], config: &[Filter; FILTER_COUNT]) -> Active {
    let mut filters = Vec::new();
    for (i, f) in config.iter().enumerate() {
        let item = items.get(slot::FILTERS.start + i).cloned().flatten();
        match f.mode {
            Mode::Item => {
                let Some(stack) = item else { continue };
                let block = host.item_block(stack.item()).map_or_else(|| stack.item().id(host), |b| b.id(host));
                filters.push((i, f.clone(), Some(block)));
            }
            _ if f.text.is_empty() => {}
            _ => filters.push((i, f.clone(), None)),
        }
    }
    let tags = filters.iter().any(|(_, f, _)| f.mode == Mode::Tag);
    Active { filters, tags }
}

/// What a filter's text starts as when its mode changes: the item's first block tag, or its
/// namespace.
fn default_text(host: &dyn Host, item: Option<&ItemStack>, mode: Mode) -> String {
    let Some(stack) = item else { return String::new() };
    match mode {
        Mode::Item => String::new(),
        Mode::Tag => host.item_block(stack.item()).map(|b| block_tags(host, b, &b.id(host))).and_then(|t| t.into_iter().min()).unwrap_or_default(),
        Mode::Mod => stack.item().id(host).split_once(':').map(|(ns, _)| ns.to_owned()).unwrap_or_default(),
    }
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
    let mut stack = ItemStack::of(*PICKAXE.get()?);
    if silk {
        let mut levels = Compound::new();
        levels.insert("minecraft:silk_touch".into(), Tag::Int(1));
        stack.set(&Enchantments, Tag::Compound(levels)).ok()?;
    }
    Some(stack)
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
fn mine_step(host: &mut dyn ServerHost, level: LevelRef, miner: [i32; 3], s: &mut State, items: &mut [Option<ItemStack>], filters: &Active, how: Mining) -> bool {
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
        let (target_slot, requires) = match matched {
            Some(f) => (slot::FILTER_REPLACE.start + f, filters.filters.iter().find(|(i, _, _)| *i == f).is_some_and(|(_, f, _)| f.requires)),
            None => (slot::REPLACE, s.inverse_requires),
        };
        let target = items.get(target_slot).cloned().flatten();
        if requires && target.as_ref().is_some_and(|t| !replacement(host, level, miner, items, t, how, false)) {
            // `missingStack`: wait for the block to put back.
            return false;
        }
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
        let Ok(Some(drops)) = level.destroy_block(host, pos, true, Some(&tool), true) else {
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
        let mut main = items[slot::MAIN].to_vec();
        let leftover = insert(&mut main, &drops, |st| max(&*host, st));
        items[slot::MAIN].clone_from_slice(&main);
        // A roll that came out bigger than the dry one: the rest drops on top of the miner.
        for stack in leftover {
            let _ = level.pop_resource(host, [miner[0], miner[1] + 2, miner[2]], stack);
        }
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

/// The atomic disassembler's stand-in (the port's disassembler is a plain item).
static PICKAXE: std::sync::OnceLock<mod_api::ItemKey> = std::sync::OnceLock::new();

#[mod_api::horizon_part]
impl mod_api::BlockPart for Miner {}

const SCREEN_W: f32 = 176.0;
const SCREEN_H: f32 = 294.0;
const INVENTORY_Y: f32 = 212.0;
/// The filter window, left of the screen, and the tab on the screen's right edge that opens it.
const WINDOW: [f32; 4] = [-164.0, 0.0, 160.0, 194.0];
const TAB: [f32; 4] = [SCREEN_W, 6.0, 24.0, 24.0];
/// The experience button (`GuiXpContainmentTab`), shown with the upgrade in.
const XP_BUTTON: [f32; 4] = [146.0, 3.0, 22.0, 11.0];
/// The button that does nothing on the server (the window's own clicks).
const NOTHING: i32 = 9_999;

/// Filter `i`'s row in the window: mode button, text, "requires replacement" toggle.
fn filter_row(i: usize) -> [[f32; 4]; 3] {
    let y = WINDOW[1] + 18.0 + 22.0 * i as f32;
    let x = WINDOW[0];
    [[x + 6.0, y, 28.0, 14.0], [x + 36.0, y, 98.0, 14.0], [x + 138.0, y, 16.0, 14.0]]
}

fn inverse_requires_button() -> [f32; 4] {
    [WINDOW[0] + 6.0, WINDOW[1] + 18.0 + 22.0 * FILTER_COUNT as f32, 148.0, 14.0]
}

fn screen_slots() -> Vec<Option<[f32; 2]>> {
    let mut out = Vec::with_capacity(slot::COUNT);
    for y in 0..3 {
        for x in 0..9 {
            out.push(Some([8.0 + 18.0 * x as f32, 130.0 + 18.0 * y as f32]));
        }
    }
    out.push(Some([152.0, 20.0]));
    out.push(Some([134.0, 92.0]));
    out.push(Some([152.0, 92.0]));
    for x in 0..7 {
        out.push(Some([8.0 + 18.0 * x as f32, 92.0]));
    }
    out.push(Some([152.0, 38.0]));
    for x in 0..7 {
        out.push(Some([8.0 + 18.0 * x as f32, 110.0]));
    }
    out
}

thread_local! {
    static OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The filter whose text the field edits.
    static FOCUS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    crate::mb_screen::inside(at, r)
}

/// Characters of a tag or mod id filter, with Mekanism's wildcards.
pub fn valid_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '/' | '.' | '-' | '*' | '?')
}

/// A click in the filter window (open) or on its tab: a menu button, or `None` when the click
/// isn't there.
fn window_click(d: &[i32], at: [f32; 2]) -> Option<i32> {
    if inside(at, TAB) {
        OPEN.with(|o| o.set(!o.get()));
        FOCUS.with(|f| f.set(None));
        crate::text_input::set_focus(ID, false);
        return Some(NOTHING);
    }
    if !OPEN.with(std::cell::Cell::get) || !inside(at, WINDOW) {
        return None;
    }
    FOCUS.with(|f| f.set(None));
    crate::text_input::set_focus(ID, false);
    for i in 0..FILTER_COUNT {
        let [mode, text, requires] = filter_row(i);
        if inside(at, mode) {
            return Some(button::MODE + i as i32);
        }
        if inside(at, requires) {
            return Some(button::REQUIRES + i as i32);
        }
        if inside(at, text) && Mode::of(d.get(data::FILTER_FLAGS + i).copied().unwrap_or(0) & 3) != Mode::Item {
            FOCUS.with(|f| f.set(Some(i)));
            crate::text_input::set_prefix(ID, &format!("{i}:"));
            crate::text_input::set_focus(ID, true);
            return Some(NOTHING);
        }
    }
    if inside(at, inverse_requires_button()) {
        return Some(button::INVERSE_REQUIRES);
    }
    Some(NOTHING)
}

/// Button rectangles (x, y, w, h) on the screen, by id.
fn buttons() -> Vec<(i32, [f32; 4])> {
    let mut out = vec![];
    for (i, id) in [button::START, button::STOP, button::RESET, button::SILK, button::INVERSE].into_iter().enumerate() {
        out.push((id, [87.0, 19.0 + 14.0 * i as f32, 61.0, 13.0]));
    }
    for (row, (down, up)) in [(button::RADIUS_DOWN, button::RADIUS_UP), (button::MIN_DOWN, button::MIN_UP), (button::MAX_DOWN, button::MAX_UP)].into_iter().enumerate() {
        let y = 50.0 + 11.0 * row as f32;
        out.push((down, [64.0, y, 9.0, 9.0]));
        out.push((up, [74.0, y, 9.0, 9.0]));
    }
    out.push((button::EJECT, [8.0, 186.0, 79.0, 12.0]));
    out.push((button::PULL, [89.0, 186.0, 79.0, 12.0]));
    out
}

pub fn button_at(at: [f32; 2]) -> Option<i32> {
    buttons().into_iter().find(|(_, [x, y, w, h])| at[0] >= *x && at[0] < x + w && at[1] >= *y && at[1] < y + h).map(|(id, _)| id)
}

fn world_range(host: &dyn Host, level: LevelRef) -> (i32, i32) {
    level.height(host).map_or((-64, 319), |(min, height)| (min, min + height - 1))
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Miner {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        State::default().write(&mut nbt);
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
        let mut s = State::read(&fields.nbt);
        let upgrades: Upgrades = crate::machines::upgrades_in(&fields.items, slot::UPGRADES, &*host);
        let (bottom, top) = world_range(&*host, level);
        let per_tick = energy_per_tick(energy::energy_per_tick(BASE_USAGE, &upgrades), &s, top - bottom + 1);
        let ticks = energy::ticks_required(BASE_TICKS, &upgrades);
        let cap = per_tick * energy::storage_multiplier(ticks, 1);
        s.energy = s.energy.clamp(0, cap);
        crate::machines::charge_from_slot(&*host, &mut fields.items, slot::ENERGY, &mut s.energy, cap);
        let config = read_filters(&fields.nbt);
        let enabled = active(&*host, &fields.items, &config);
        let kinds: Vec<String> = slot::UPGRADES.iter().filter_map(|&i| fields.items[i].as_ref().and_then(|st| crate::machines::upgrade_type(&*host, st))).collect();
        let contain = kinds.iter().any(|k| k == "mekanism:xp_containment");
        let how = Mining { stone_generator: kinds.iter().any(|k| k == "mekanism:stone_generator"), pull: s.pull, contain };
        let mut active = false;
        if s.search == Search::Searching {
            search_step(&*host, level, pos, &mut s, &enabled);
        } else if s.running && s.search == Search::Finished && s.to_mine > 0 && s.energy >= per_tick {
            s.energy -= per_tick;
            active = true;
            if s.delay > 0 {
                s.delay -= 1;
            }
            if s.delay == 0 && mine_step(host, level, pos, &mut s, &mut fields.items, &enabled, how) {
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
        let want = if kinds.iter().any(|k| k == "mekanism:anchor") { anchored_chunks(pos, mining) } else { Vec::new() };
        crate::stabilizer::keep_forced(host, level, pos, &mut fields.nbt, &want);
        let active_text = if active { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").is_some_and(|v| v != active_text) {
            host.set_block_property(pos, "active", active_text);
        }
        s.write(&mut fields.nbt);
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
        d[data::INVERSE_REQUIRES] = i32::from(s.inverse_requires);
        for (i, f) in config.iter().enumerate() {
            d[data::FILTER_FLAGS + i] = f.mode as i32 | (i32::from(f.requires) << 2);
            let text = match f.mode {
                Mode::Item => fields.items[slot::FILTERS.start + i].as_ref().map(|st| st.item().id(&*host)).unwrap_or_default(),
                _ => f.text.clone(),
            };
            let at = data::FILTER_TEXT + i * TEXT_SLOTS;
            d[at..at + TEXT_SLOTS].copy_from_slice(&crate::mb_screen::pack_text(&text)[..TEXT_SLOTS]);
        }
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
        let Some(level) = host.level(host.dimension()) else { return };
        let range = world_range(&*host, level);
        let mut fields = (*event.entity).clone();
        let mut s = State::read(&fields.nbt);
        let id = event.context.id;
        match id {
            NOTHING => return,
            button::XP => {
                let Some(player) = host.player(event.context.player) else { return };
                if s.experience <= 0 || !player.give_experience_points(host, s.experience as u32) {
                    return;
                }
                s.experience = 0;
            }
            i if (button::MODE..button::MODE + FILTER_COUNT as i32).contains(&i) || (button::REQUIRES..button::REQUIRES + FILTER_COUNT as i32).contains(&i) => {
                let mut config = read_filters(&fields.nbt);
                let f = (i % 10) as usize;
                if i < button::REQUIRES {
                    config[f].mode = config[f].mode.next();
                    config[f].text = default_text(&*host, fields.items.get(slot::FILTERS.start + f).and_then(Option::as_ref), config[f].mode);
                    s.reconfigured();
                } else {
                    config[f].requires = !config[f].requires;
                }
                write_filters(&mut fields.nbt, &config);
            }
            _ => s.press(id, range),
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
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        if event.right {
            return None;
        }
        if let Some(b) = window_click(event.data, event.at) {
            return Some(b);
        }
        FOCUS.with(|f| f.set(None));
        crate::text_input::set_focus(ID, false);
        if event.data.get(data::XP_UPGRADE) == Some(&1) && inside(event.at, XP_BUTTON) {
            return Some(button::XP);
        }
        button_at(event.at)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() < data::COUNT {
            return;
        }
        let tr = |key: &str, arg: &str| host.translate(key).map_or_else(|| arg.to_owned(), |t| t.replace("%1$s", arg).replace("%s", arg));
        let on = |b: bool| if b { tr("boolean.mekanism.on", "on") } else { tr("boolean.mekanism.off", "off") };
        if inside(event.at, TAB) {
            event.lines.push(tr("miner.mekanism.config", "Digital Miner Config"));
        }
        if d[data::XP_UPGRADE] == 1 && inside(event.at, XP_BUTTON) {
            event.lines.push(format!("{} XP", machine::join_data(d[data::XP], d[data::XP + 1])));
            event.lines.push(tr("tab.mekanism.xp_containment", ""));
        }
        if !OPEN.with(std::cell::Cell::get) {
            return;
        }
        for i in 0..FILTER_COUNT {
            let [mode, _, requires] = filter_row(i);
            let flags = d[data::FILTER_FLAGS + i];
            if inside(event.at, mode) {
                event.lines.push(tr(["filter.mekanism.item", "filter.mekanism.tag", "filter.mekanism.modid"][(flags & 3).clamp(0, 2) as usize], ""));
            }
            if inside(event.at, requires) {
                event.lines.push(tr("miner.mekanism.require_replace", &on(flags & 4 != 0)));
            }
        }
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < data::COUNT {
            return;
        }
        let [ox, oy] = event.origin;
        let slots = screen_slots();
        crate::gui::background(
            &mut *event.draw,
            event.origin,
            [SCREEN_W, SCREEN_H],
            &slots,
            |i| match i {
                slot::ENERGY => crate::gui::SlotKind::Power,
                i if slot::FILTERS.contains(&i) || i == slot::REPLACE => crate::gui::SlotKind::Extra,
                _ => crate::gui::SlotKind::Normal,
            },
            [8.0, INVENTORY_Y],
        );
        let draw = &mut *event.draw;
        let tr = |key: &str, arg: &str| host.translate(key).map_or_else(|| arg.to_owned(), |t| t.replace("%1$s", arg).replace("%s", arg));
        let pos: [i32; 3] = std::array::from_fn(|i| machine::join_data(d[data::POS + 2 * i], d[data::POS + 2 * i + 1]) as i32);
        crate::text_input::attach(ID, pos, 32, valid_char);
        draw_window(host, draw, [ox, oy], d);
        if d[data::XP_UPGRADE] == 1 {
            let [x, y, w, h] = XP_BUTTON;
            draw.fill([ox + x, oy + y, w, h], 0xFF_3A_8F_2E);
            draw.text_scaled("XP", [ox + x + 6.0, oy + y + 2.0], 0xFF_FF_FF_FF, false, 0.8);
        }
        let energy = machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]) as f32;
        let cap = machine::join_data(d[data::CAPACITY], d[data::CAPACITY + 1]).max(1) as f32;
        crate::gui::power_bar(draw, [ox + 157.0, oy + 58.0, 6.0, 28.0], energy / cap);
        // The inner screen (`GuiInnerScreen`).
        draw.fill([ox + 7.0, oy + 19.0, 77.0, 69.0], 0xFF_1A_2A_1A);
        let green = 0xFF_3C_FE_9A;
        let running = d[data::RUNNING] != 0;
        let status = if running { tr("miner.mekanism.running", "") } else { tr("miner.mekanism.idle", "") };
        let search = match d[data::STATE] {
            1 => tr("miner.mekanism.searching", ""),
            2 => tr("miner.mekanism.ready", ""),
            _ => tr("miner.mekanism.idle", ""),
        };
        let to_mine = machine::join_data(d[data::TO_MINE], d[data::TO_MINE + 1]);
        let lines = [
            status,
            search,
            tr("miner.mekanism.to_mine", &to_mine.to_string()),
            format!("R: {}", d[data::RADIUS]),
            format!("Y\u{2265} {}", d[data::MIN_Y]),
            format!("Y\u{2264} {}", d[data::MAX_Y]),
        ];
        for (i, line) in lines.iter().enumerate() {
            let y = if i < 3 { 21.0 + 10.0 * i as f32 } else { 51.0 + 11.0 * (i - 3) as f32 };
            draw.text_scaled(line, [ox + 9.0, oy + y], green, false, 0.75);
        }
        let on = |b: bool| if b { tr("boolean.mekanism.on", "on") } else { tr("boolean.mekanism.off", "off") };
        for (id, [x, y, w, h]) in buttons() {
            let label = match id {
                button::START => tr("button.mekanism.start", "Start"),
                button::STOP => tr("button.mekanism.stop", "Stop"),
                button::RESET => tr("miner.mekanism.reset", "Reset"),
                button::SILK => tr("miner.mekanism.silk_enabled", &on(d[data::SILK] != 0)),
                button::INVERSE => format!("{}: {}", tr("miner.mekanism.inverse", "Inverse"), on(d[data::INVERSE] != 0)),
                button::EJECT => format!("{}: {}", tr("auto.mekanism.eject", "Auto-eject"), on(d[data::EJECT] != 0)),
                button::PULL => format!("{}: {}", tr("auto.mekanism.pull", "Auto-pull"), on(d[data::PULL] != 0)),
                button::RADIUS_DOWN | button::MIN_DOWN | button::MAX_DOWN => "-".to_owned(),
                _ => "+".to_owned(),
            };
            draw.fill([ox + x, oy + y, w, h], 0xFF_55_55_55);
            draw.fill([ox + x + 1.0, oy + y + 1.0, w - 2.0, h - 2.0], 0xFF_8B_8B_8B);
            draw.text_scaled(&label, [ox + x + 2.0, oy + y + (h - 6.0) / 2.0], 0xFF_FF_FF_FF, true, if w > 20.0 { 0.65 } else { 0.75 });
        }
    }
}

/// The tab, and the filter window when open.
fn draw_window(host: &dyn mod_api::ClientHost, draw: &mut dyn mod_api::DrawContext, [ox, oy]: [f32; 2], d: &[i32]) {
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |key: &str, arg: &str| host.translate(key).map_or_else(|| arg.to_owned(), |t| t.replace("%1$s", arg).replace("%s", arg));
    let panel = |draw: &mut dyn mod_api::DrawContext, r: [f32; 4]| {
        draw.fill(r, 0xFF_55_55_55);
        draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], 0xFF_C6_C6_C6);
    };
    panel(draw, at(TAB));
    if !draw.sprite("mekanism:button/filter", [0.0, 0.0, 18.0, 18.0], at([TAB[0] + 3.0, TAB[1] + 3.0, 18.0, 18.0]), None) {
        draw.text_scaled("F", [ox + TAB[0] + 9.0, oy + TAB[1] + 8.0], 0xFF_40_40_40, false, 0.9);
    }
    if !OPEN.with(std::cell::Cell::get) {
        return;
    }
    panel(draw, at(WINDOW));
    draw.text_scaled(&tr("miner.mekanism.config", "Digital Miner Config"), [ox + WINDOW[0] + 6.0, oy + WINDOW[1] + 5.0], 0xFF_40_40_40, false, 0.8);
    let focus = FOCUS.with(std::cell::Cell::get);
    let on = |b: bool| if b { tr("boolean.mekanism.on", "on") } else { tr("boolean.mekanism.off", "off") };
    for i in 0..FILTER_COUNT {
        let [mode_r, text_r, req_r] = filter_row(i);
        let flags = d[data::FILTER_FLAGS + i];
        let mode = Mode::of(flags & 3);
        let label = match mode {
            Mode::Item => "Item",
            Mode::Tag => "Tag",
            Mode::Mod => "Mod",
        };
        crate::mb_screen::button(draw, at(mode_r), label, true, 0xFF_40_40_40);
        let t = at(text_r);
        draw.fill(t, if focus == Some(i) { 0xFF_FF_FF_FF } else { 0xFF_A0_A0_A0 });
        draw.fill([t[0] + 1.0, t[1] + 1.0, t[2] - 2.0, t[3] - 2.0], 0xFF_00_00_00);
        let at_text = data::FILTER_TEXT + i * TEXT_SLOTS;
        let saved = crate::mb_screen::unpack_text(&d[at_text..at_text + TEXT_SLOTS]);
        let shown = if focus == Some(i) {
            crate::text_input::shown(ID).0
        } else if saved.is_empty() {
            match mode {
                Mode::Item => tr("filter.mekanism.item.no_item", "No item"),
                Mode::Tag => tr("filter.mekanism.tag.no_key", "No tag"),
                Mode::Mod => tr("filter.mekanism.modid.no_id", "No ID"),
            }
        } else {
            saved
        };
        draw.text_scaled(&shown, [t[0] + 3.0, t[1] + 4.0], 0xFF_E0_E0_E0, false, 0.6);
        let requires = flags & 4 != 0;
        crate::mb_screen::button(draw, at(req_r), "R", true, if requires { 0xFF_00_80_00 } else { 0xFF_60_60_60 });
    }
    let inv = d[data::INVERSE_REQUIRES] != 0;
    crate::mb_screen::button(draw, at(inverse_requires_button()), &tr("miner.mekanism.require_replace.inverse", &on(inv)), true, if inv { 0xFF_00_80_00 } else { 0xFF_40_40_40 });
}

/// A tag or mod id typed for filter `n` (`n:text`) in the screen of the miner at `pos`: the
/// filter takes it and a running search starts again.
pub fn set_filter_text(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    let Some((n, rest)) = text.split_once(':') else { return };
    let Some(n) = n.parse::<usize>().ok().filter(|n| *n < FILTER_COUNT) else { return };
    if rest.chars().count() > 2 * TEXT_SLOTS || !rest.chars().all(valid_char) {
        return;
    }
    let Some(level) = crate::text_input::near(host, player, pos, ID) else { return };
    let Some(be) = host.block_entity(level, pos) else { return };
    let data = be.data(&*host).unwrap_or_default();
    let mut config = read_filters(&data);
    if config[n].mode == Mode::Item {
        return;
    }
    config[n].text = rest.to_lowercase();
    let mut patch = Compound::new();
    write_filters(&mut patch, &config);
    let mut s = State::read(&data);
    s.reconfigured();
    s.write(&mut patch);
    let _ = be.merge_data(host, patch);
}

pub fn register(r: &mut dyn Registrar) {
    let _ = PICKAXE.set(r.item_key("minecraft:netherite_pickaxe"));
    let block = r.block_key(ID);
    let main: Vec<usize> = slot::MAIN.collect();
    let mut faces = main.clone();
    faces.push(slot::ENERGY);
    r.block_container(
        &block,
        ModContainer {
            slots: slot::COUNT,
            faces: std::array::from_fn(|_| faces.clone()),
            inputs: vec![slot::ENERGY],
            outputs: main,
            menu: Some(ID.to_owned()),
            ..Default::default()
        },
    );
    let most = energy::clamp_i32(energy_per_tick(energy::energy_per_tick(BASE_USAGE, &Upgrades { speed: energy::MAX_UPGRADES, ..Default::default() }), &State { silk: true, radius: MAX_RADIUS, min_y: -64, max_y: 319, ..State::default() }, 384) * energy::STORAGE_MULTIPLIER);
    r.block_energy(&block, ModEnergyBuffer { capacity: most, max_insert: most, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() });
    let be = r.block_entity_type(ID).blocks(&[ID]).build();
    r.block_entity_part(&be, Miner).expect("mekanism digital miner type");
    r.block_part(block, crate::machines::OpenMenu);
}

#[cfg(test)]
mod tests {
    use super::*;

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
        s.press(button::START, (-64, 319));
        assert_eq!((s.search, s.running), (Search::Searching, true));
        // Stopping mid-search drops it.
        s.press(button::STOP, (-64, 319));
        assert_eq!((s.search, s.running), (Search::Idle, false));
        s.press(button::START, (-64, 319));
        s.search = Search::Finished;
        s.to_mine = 5;
        s.press(button::STOP, (-64, 319));
        assert_eq!((s.search, s.running, s.to_mine), (Search::Finished, false, 5), "a finished search is kept");
        s.press(button::START, (-64, 319));
        assert_eq!((s.search, s.running), (Search::Finished, true));
        // A new radius restarts the search of a running miner.
        s.press(button::RADIUS_UP, (-64, 319));
        assert_eq!((s.radius, s.search, s.running), (11, Search::Searching, true));
        s.press(button::RESET, (-64, 319));
        assert_eq!((s.search, s.running), (Search::Idle, false));
        // Ranges stay inside the world and in order.
        for _ in 0..100 {
            s.press(button::MIN_DOWN, (-64, 319));
            s.press(button::MAX_DOWN, (-64, 319));
            s.press(button::RADIUS_UP, (-64, 319));
        }
        assert_eq!((s.min_y, s.max_y, s.radius), (-64, -64, MAX_RADIUS));
    }

    #[test]
    fn saved_state_round_trips() {
        let s = State { energy: 5_000_000_000, radius: 3, min_y: -10, max_y: 20, silk: true, inverse: true, running: true, search: Search::Finished, cursor: 7, mine_cursor: 6, to_mine: 9, delay: 4, eject: true, pull: true, eject_delay: 3, inverse_requires: true, experience: 1234 };
        let mut nbt = Compound::new();
        s.write(&mut nbt);
        assert_eq!(State::read(&nbt), s);
        assert_eq!(State::read(&Compound::new()), State::default());
    }

    #[test]
    fn screen_buttons_are_found_by_position() {
        assert_eq!(button_at([90.0, 20.0]), Some(button::START));
        assert_eq!(button_at([90.0, 34.0]), Some(button::STOP));
        assert_eq!(button_at([66.0, 51.0]), Some(button::RADIUS_DOWN));
        assert_eq!(button_at([76.0, 73.0]), Some(button::MAX_UP));
        assert_eq!(button_at([10.0, 10.0]), None);
        // No button covers a slot.
        for at in screen_slots().into_iter().flatten() {
            assert_eq!(button_at([at[0] + 8.0, at[1] + 8.0]), None, "{at:?}");
        }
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
        s.press(button::EJECT, (-64, 319));
        s.press(button::PULL, (-64, 319));
        assert!(s.eject && s.pull && s.search == Search::Idle);
    }

    #[test]
    fn tag_and_mod_filters_match_with_wildcards() {
        assert!(glob("c:ores/*", "c:ores/iron"));
        assert!(glob("*:ores/?ron", "c:ores/iron"));
        assert!(!glob("c:ores/*", "c:ingots/iron"));
        assert!(glob("*", ""));
        assert!(!glob("mekanism", "mekanismgenerators"));
        let tags = vec!["c:ores".to_owned(), "c:ores/iron".to_owned(), "minecraft:mineable/pickaxe".to_owned()];
        let tag = Filter { mode: Mode::Tag, text: "c:ores/*".into(), requires: false };
        assert!(filter_matches(&tag, None, "minecraft:iron_ore", &tags));
        assert!(!filter_matches(&tag, None, "minecraft:stone", &[]));
        let empty = Filter { mode: Mode::Tag, ..Default::default() };
        assert!(!filter_matches(&empty, None, "minecraft:iron_ore", &tags), "no text: off");
        let m = Filter { mode: Mode::Mod, text: "mek*".into(), requires: false };
        assert!(filter_matches(&m, None, "mekanism:osmium_ore", &[]));
        assert!(!filter_matches(&m, None, "minecraft:iron_ore", &[]));
        let item = Filter::default();
        assert!(filter_matches(&item, Some("minecraft:iron_ore"), "minecraft:iron_ore", &[]));
        assert!(!filter_matches(&item, None, "minecraft:iron_ore", &[]));
    }

    #[test]
    fn filter_settings_round_trip_and_fit_the_menu_data() {
        let mut config: [Filter; FILTER_COUNT] = Default::default();
        config[2] = Filter { mode: Mode::Tag, text: "c:ores/*".into(), requires: true };
        config[6] = Filter { mode: Mode::Mod, text: "create".into(), requires: false };
        let mut nbt = Compound::new();
        write_filters(&mut nbt, &config);
        assert_eq!(read_filters(&nbt), config);
        assert_eq!(read_filters(&Compound::new()), <[Filter; FILTER_COUNT]>::default());
        assert_eq!(Mode::Item.next().next().next(), Mode::Item);
        const { assert!(data::COUNT <= 256, "the game's data slot limit") };
        let packed = crate::mb_screen::pack_text("minecraft:mineable/pickaxe");
        assert_eq!(crate::mb_screen::unpack_text(&packed[..TEXT_SLOTS]), "minecraft:mineable/pickaxe");
        assert!(valid_char('*') && valid_char('?') && !valid_char(' '));
        // Replacement slots sit under their filters, and no slot overlaps another.
        let at = screen_slots();
        assert_eq!(at.len(), slot::COUNT);
        for (f, r) in slot::FILTERS.zip(slot::FILTER_REPLACE) {
            let (a, b) = (at[f].unwrap(), at[r].unwrap());
            assert_eq!((a[0], a[1] + 18.0), (b[0], b[1]));
        }
        let all: Vec<[f32; 2]> = at.into_iter().flatten().collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert!((a[0] - b[0]).abs() >= 18.0 || (a[1] - b[1]).abs() >= 18.0, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn the_filter_window_rows_send_their_buttons() {
        let mut d = vec![0; data::COUNT];
        d[data::FILTER_FLAGS + 3] = Mode::Tag as i32;
        OPEN.with(|o| o.set(false));
        assert_eq!(window_click(&d, [TAB[0] + 2.0, TAB[1] + 2.0]), Some(NOTHING));
        assert!(OPEN.with(std::cell::Cell::get));
        let [mode, text, requires] = filter_row(3);
        assert_eq!(window_click(&d, [mode[0] + 1.0, mode[1] + 1.0]), Some(button::MODE + 3));
        assert_eq!(window_click(&d, [requires[0] + 1.0, requires[1] + 1.0]), Some(button::REQUIRES + 3));
        assert_eq!(window_click(&d, [text[0] + 1.0, text[1] + 1.0]), Some(NOTHING));
        assert_eq!(FOCUS.with(std::cell::Cell::get), Some(3));
        // An item filter's text isn't typed.
        let [_, text0, _] = filter_row(0);
        window_click(&d, [text0[0] + 1.0, text0[1] + 1.0]);
        assert_eq!(FOCUS.with(std::cell::Cell::get), None);
        let inv = inverse_requires_button();
        assert_eq!(window_click(&d, [inv[0] + 1.0, inv[1] + 1.0]), Some(button::INVERSE_REQUIRES));
        assert_eq!(window_click(&d, [50.0, 50.0]), None, "the screen's own clicks pass");
        OPEN.with(|o| o.set(false));
        let mut s = State::default();
        s.press(button::INVERSE_REQUIRES, (-64, 319));
        assert!(s.inverse_requires);
    }
}
