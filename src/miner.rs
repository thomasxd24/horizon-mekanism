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
//! Adapted: Mekanism's filters are set in a separate screen (item, tag, mod id, each with its own
//! replacement block); here seven filter slots take an item each and match the block of the same
//! id, and one replacement slot serves them all (never required: with nothing to place the block
//! is just mined). The search runs in the tick, 2,048 blocks a tick, where Mekanism uses a
//! thread. No XP containment; a changed setting resets the search.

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
    /// The block put back where one was mined (`MinerFilter.replaceTarget`).
    pub const REPLACE: usize = 37;
    pub const COUNT: usize = 38;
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
    pub const COUNT: usize = 17;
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
        ] {
            nbt.insert(k.into(), Tag::Int(v));
        }
        for (k, v) in [("silk_touch", self.silk), ("inverse", self.inverse), ("running", self.running), ("eject", self.eject), ("pull", self.pull)] {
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
    fn reconfigured(&mut self) {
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

/// Whether the block's id is a filter's item id, flipped in inverse mode (`canFilter`, `inverse`).
pub fn wanted(block: &str, filters: &[String], inverse: bool) -> bool {
    inverse != filters.iter().any(|f| f == block)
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
    Some(Seen { id, breakable: ok })
}

fn filters(host: &dyn Host, items: &[Option<ItemStack>]) -> Vec<String> {
    items[slot::FILTERS].iter().flatten().map(|s| s.item().id(host)).collect()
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
fn search_step(host: &dyn Host, level: LevelRef, miner: [i32; 3], s: &mut State, wanted_ids: &[String]) {
    let size = s.total_size();
    let end = (s.cursor + SEARCH_PER_TICK).min(size);
    for i in s.cursor..end {
        if let Some(seen) = look(host, level, s.position(miner, i), miner)
            && seen.breakable
            && wanted(&seen.id, wanted_ids, s.inverse)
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
fn mine_step(host: &mut dyn ServerHost, level: LevelRef, miner: [i32; 3], s: &mut State, items: &mut [Option<ItemStack>], wanted_ids: &[String], stone_generator: bool) -> bool {
    let stop = (s.mine_cursor - SEARCH_PER_TICK).max(-1);
    while s.mine_cursor > stop {
        let i = s.mine_cursor;
        let pos = s.position(miner, i);
        let Some(seen) = look(&*host, level, pos, miner) else {
            s.mine_cursor -= 1;
            continue;
        };
        if !(seen.breakable && wanted(&seen.id, wanted_ids, s.inverse)) {
            s.mine_cursor -= 1;
            continue;
        }
        let Some(tool) = tool(s.silk) else { return false };
        let max = |host: &dyn Host, st: &ItemStack| host.max_stack_size(st.item()).unwrap_or(64);
        // A dry roll first: wait while the drops wouldn't fit.
        let trial = level.block_drops(host, pos, Some(&tool), None).ok().flatten().unwrap_or_default();
        let mut main = items[slot::MAIN].to_vec();
        if !insert(&mut main, &trial, |st| max(&*host, st)).is_empty() {
            return false;
        }
        let Ok(Some(drops)) = level.destroy_block(host, pos, true, Some(&tool), true) else {
            s.mine_cursor -= 1;
            continue;
        };
        let mut main = items[slot::MAIN].to_vec();
        let leftover = insert(&mut main, &drops, |st| max(&*host, st));
        items[slot::MAIN].clone_from_slice(&main);
        // A roll that came out bigger than the dry one: the rest drops on top of the miner.
        for stack in leftover {
            let _ = level.pop_resource(host, [miner[0], miner[1] + 2, miner[2]], stack);
        }
        replace(host, level, miner, pos, items, stone_generator, s.pull);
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

/// `setReplace`: puts the replacement slot's block where one was mined, taking it from the main
/// slots first, then the stone generator upgrade, then (auto-pull) the inventory on top.
fn replace(host: &mut dyn ServerHost, level: LevelRef, miner: [i32; 3], pos: [i32; 3], items: &mut [Option<ItemStack>], stone_generator: bool, pull: bool) {
    let Some(target) = items.get(slot::REPLACE).cloned().flatten() else { return };
    let Some(state) = host.item_block(target.item()).and_then(|b| host.block_state_default(b)) else { return };
    let id = target.item().id(&*host);
    let mut found = false;
    for i in slot::MAIN {
        if let Some(st) = items[i].as_ref().filter(|st| st.item() == target.item()) {
            let n = st.count();
            items[i] = (n > 1).then(|| st.with_count(n - 1));
            found = true;
            break;
        }
    }
    if !found {
        found = generated(&id, stone_generator);
    }
    if !found && pull {
        found = pull_one(host, level, [miner[0], miner[1] + 2, miner[2]], &target);
    }
    if found {
        let _ = level.set_block(host, pos, state, mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS);
    }
}

/// Takes one `target` from the inventory at `at`, from below.
fn pull_one(host: &mut dyn ServerHost, level: LevelRef, at: [i32; 3], target: &ItemStack) -> bool {
    let Some(cap) = level.capability(host, &mod_api::ITEMS, at, Some(mod_api::Direction::Down)) else { return false };
    let want = mod_api::ItemResource::of(target);
    for i in 0..cap.size(host) {
        if cap.resource(host, i).as_ref() != Some(&want) || cap.amount(host, i) == 0 {
            continue;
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
const SCREEN_H: f32 = 276.0;
const INVENTORY_Y: f32 = 194.0;

fn screen_slots() -> Vec<Option<[f32; 2]>> {
    let mut out = Vec::with_capacity(slot::COUNT);
    for y in 0..3 {
        for x in 0..9 {
            out.push(Some([8.0 + 18.0 * x as f32, 112.0 + 18.0 * y as f32]));
        }
    }
    out.push(Some([152.0, 20.0]));
    out.push(Some([134.0, 92.0]));
    out.push(Some([152.0, 92.0]));
    for x in 0..7 {
        out.push(Some([8.0 + 18.0 * x as f32, 92.0]));
    }
    out.push(Some([152.0, 38.0]));
    out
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
    out.push((button::EJECT, [8.0, 168.0, 79.0, 12.0]));
    out.push((button::PULL, [89.0, 168.0, 79.0, 12.0]));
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
        let wanted_ids = filters(&*host, &fields.items);
        let kinds: Vec<String> = slot::UPGRADES.iter().filter_map(|&i| fields.items[i].as_ref().and_then(|st| crate::machines::upgrade_type(&*host, st))).collect();
        let stone_generator = kinds.iter().any(|k| k == "mekanism:stone_generator");
        let mut active = false;
        if s.search == Search::Searching {
            search_step(&*host, level, pos, &mut s, &wanted_ids);
        } else if s.running && s.search == Search::Finished && s.to_mine > 0 && s.energy >= per_tick {
            s.energy -= per_tick;
            active = true;
            if s.delay > 0 {
                s.delay -= 1;
            }
            if s.delay == 0 && mine_step(host, level, pos, &mut s, &mut fields.items, &wanted_ids, stone_generator) {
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
        fields.data[..data::COUNT].copy_from_slice(&d);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn pre_remove_side_effects(&self, _: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::PreRemoveSideEffectsEvent<'_>) {
        crate::stabilizer::pre_remove(&event.entity.nbt, [event.pos.x, event.pos.y, event.pos.z]);
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let range = world_range(&*host, level);
        let mut fields = (*event.entity).clone();
        let mut s = State::read(&fields.nbt);
        s.press(event.context.id, range);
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
        button_at(event.at)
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
        let f = vec!["minecraft:iron_ore".to_owned()];
        assert!(wanted("minecraft:iron_ore", &f, false));
        assert!(!wanted("minecraft:stone", &f, false));
        assert!(wanted("minecraft:stone", &f, true));
        assert!(!wanted("minecraft:iron_ore", &f, true));
        // No filters: nothing, or everything inverted.
        assert!(!wanted("minecraft:stone", &[], false));
        assert!(wanted("minecraft:stone", &[], true));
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
        let s = State { energy: 5_000_000_000, radius: 3, min_y: -10, max_y: 20, silk: true, inverse: true, running: true, search: Search::Finished, cursor: 7, mine_cursor: 6, to_mine: 9, delay: 4, eject: true, pull: true, eject_delay: 3 };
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
}
