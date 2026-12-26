//! The induction matrix (`MatrixMultiblockData`, `MatrixValidator`, `MatrixEnergyContainer`): a
//! hollow cuboid of induction casing, ports and structural glass with induction cells and
//! providers inside, storing energy.
//!
//! The shape comes from `crate::cuboid`: casing is the frame, ports and glass the faces, and
//! the inside air, cells and providers, with at least one of each of those two. It stores what
//! its cells hold together (8 GJ to 4 TJ each) and moves at most what its providers give
//! together each tick, in and out counted apart (256 kJ to 131 MJ each).
//!
//! A port takes energy in on input (its default) and gives it out on output, where it also
//! pushes into the block outside its wall each tick; a sneaking configurator click in a
//! configurating mode switches it and says the new mode (`TileEntityInductionPort`). Its
//! mode is the block's `active` state, so the output texture shows.
//!
//! Mekanism keeps the energy in the cells, so it travels with them; here it is kept in the
//! block entity of the cuboid's lowest corner, like the dynamic tank's contents, and cut to
//! the matrix's capacity when the matrix shrinks. A click on a formed matrix opens its screen
//! (`GuiInductionMatrix`, two charge slots); its stats tab opens a page of its own
//! (`matrix_stats.rs`).

use crate::entity_data::EntityData;
use crate::cuboid::{Cell, Cuboid};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, Host, InteractionResult, LevelRef, LevelSide, LongEnergyHandler,
    Registrar, ServerHost, Tag, Transaction, UseItemOnEvent, ENERGY_LONG,
};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// What each induction cell tier stores (`InductionCellTier`), in joules.
pub fn cells() -> [(&'static str, u64); 4] {
    std::array::from_fn(|i| (crate::config::TIERS[i], crate::config::tiers::INDUCTION_CELL_CAPACITY[i].get() as u64))
}
/// What each induction provider tier moves a tick (`InductionProviderTier`), in joules.
pub fn providers() -> [(&'static str, u64); 4] {
    std::array::from_fn(|i| (crate::config::TIERS[i], crate::config::tiers::INDUCTION_PROVIDER_OUTPUT[i].get() as u64))
}
/// Where the corner keeps the matrix's energy (`MatrixEnergyContainer.cachedTotal`). The cells
/// hold it, each its own share as `energy`; the corner's tick settles what went in and out with
/// them ([`settle_cells`]).
const KEY: &str = "matrix_energy";
/// How much of [`KEY`] the cells held when last settled. The two go into a cache and merge as
/// one: what the cells hold is counted from the cells themselves.
const IN_CELLS: &str = "matrix_cells";

struct Keys {
    casing: BlockKey,
    port: BlockKey,
    glass: BlockKey,
    air: [BlockKey; 3],
    /// By tier; what they hold and move is read when used ([`cells`], [`providers`]).
    cells: Vec<BlockKey>,
    providers: Vec<BlockKey>,
}

/// What the cell `block` holds as the settings have it now, if it is one.
fn cell_capacity(keys: &Keys, block: BlockKey) -> Option<u64> {
    keys.cells.iter().position(|c| *c == block).map(|tier| cells()[tier].1)
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn cell_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Cell {
    let Some(keys) = KEYS.get() else { return Cell::Unknown };
    match level.block(host, pos) {
        None => Cell::Unknown,
        Some(k) if k == keys.casing => Cell::Frame,
        Some(k) if k == keys.port || k == keys.glass => Cell::Face,
        Some(k) if keys.air.contains(&k) => Cell::Air,
        Some(k) if keys.cells.iter().chain(&keys.providers).any(|c| *c == k) => Cell::Inner,
        Some(_) => Cell::Other,
    }
}

/// A formed matrix: its cuboid, what it stores at most and what it moves a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Matrix {
    pub cuboid: Cuboid,
    pub capacity: u64,
    pub transfer: u64,
}

/// The matrix's capacity and transfer from what is inside it; none without a cell or a
/// provider (`MatrixValidator.postcheck`).
pub fn rate<K: PartialEq + Copy>(inside: impl Iterator<Item = Option<K>>, cells: &[(K, u64)], providers: &[(K, u64)]) -> Option<(u64, u64)> {
    let (mut capacity, mut transfer, mut n_cells, mut n_providers) = (0u64, 0u64, 0, 0);
    for k in inside.flatten() {
        if let Some((_, c)) = cells.iter().find(|(b, _)| *b == k) {
            capacity = capacity.saturating_add(*c);
            n_cells += 1;
        } else if let Some((_, t)) = providers.iter().find(|(b, _)| *b == k) {
            transfer = transfer.saturating_add(*t);
            n_providers += 1;
        }
    }
    (n_cells > 0 && n_providers > 0).then_some((capacity, transfer))
}

/// Capacity and transfer by matrix, with the game time they were counted.
type Rates = HashMap<(LevelRef, Cuboid), (i64, Option<(u64, u64)>)>;
static RATES: Mutex<Option<Rates>> = Mutex::new(None);

/// The matrix the block at `pos` is part of, if formed.
pub fn matrix_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Matrix> {
    let cuboid = crate::cuboid::cached("induction_matrix", host, level, pos, |p| cell_at(host, level, p))?;
    let keys = KEYS.get()?;
    let now = level.game_time(host).unwrap_or(0);
    let known = RATES.lock().unwrap().get_or_insert_with(HashMap::new).get(&(level, cuboid)).copied();
    let rates = match known {
        Some((at, r)) if now >= at && now - at < 20 => r,
        _ => {
            let by = |keys: &[BlockKey], tiers: [(&str, u64); 4]| keys.iter().zip(tiers).map(|(k, (_, n))| (*k, n)).collect::<Vec<_>>();
            let r = rate(cuboid.inside().map(|p| level.block(host, p)), &by(&keys.cells, cells()), &by(&keys.providers, providers()));
            let mut cache = RATES.lock().unwrap();
            let map = cache.get_or_insert_with(HashMap::new);
            if map.len() > 1024 {
                map.clear();
            }
            map.insert((level, cuboid), (now, r));
            r
        }
    };
    let (capacity, transfer) = rates?;
    Some(Matrix { cuboid, capacity, transfer })
}

/// What has gone in and out of each matrix this tick (`queuedInput`, `queuedOutput`), and in
/// the tick before (`lastInput`, `lastOutput`, what the screen shows).
type Moved = HashMap<(LevelRef, [i32; 3]), Flow>;
static MOVED: Mutex<Option<Moved>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Flow {
    tick: i64,
    input: u64,
    output: u64,
    last_input: u64,
    last_output: u64,
}

impl Flow {
    /// The flow as of tick `now`: a new tick moves this one's totals to last.
    fn at(self, now: i64) -> Self {
        match now - self.tick {
            0 => self,
            1 => Flow { tick: now, input: 0, output: 0, last_input: self.input, last_output: self.output },
            _ => Flow { tick: now, ..Default::default() },
        }
    }
}

fn flow(level: LevelRef, m: &Matrix, now: i64) -> Flow {
    MOVED.lock().unwrap().get_or_insert_with(HashMap::new).get(&(level, m.cuboid.min)).copied().unwrap_or_default().at(now)
}

/// The energy in and out of `m` so far in tick `now`.
fn moved(level: LevelRef, m: &Matrix, now: i64) -> (u64, u64) {
    let f = flow(level, m, now);
    (f.input, f.output)
}

fn count(level: LevelRef, m: &Matrix, now: i64, input: u64, output: u64) {
    let mut cache = MOVED.lock().unwrap();
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() > 1024 {
        map.clear();
    }
    let entry = map.entry((level, m.cuboid.min)).or_default();
    *entry = entry.at(now);
    entry.input += input;
    entry.output += output;
}

fn read_energy(data: &Compound) -> u64 {
    read_long(data, KEY)
}

fn read_long(data: &Compound, key: &str) -> u64 {
    match data.get(&key.into()) {
        Some(Tag::Long(v)) => (*v).max(0) as u64,
        Some(Tag::Int(v)) => (*v).max(0) as u64,
        _ => 0,
    }
}

fn long(v: u64) -> Tag {
    Tag::Long(v.min(i64::MAX as u64) as i64)
}

/// `energy` as the cell at `pos` keeps it, over its capacity too (`BasicEnergyContainer`, whose
/// `deserialize` doesn't clamp); none when no cell is there.
pub fn cell_energy(host: &dyn Host, level: LevelRef, pos: [i32; 3], energy: i64) -> Option<i64> {
    let block = level.block(host, pos)?;
    KEYS.get()?.cells.contains(&block).then(|| energy.max(0))
}

/// One cell of a matrix: where, how much it can hold and how much it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    pos: [i32; 3],
    capacity: u64,
    energy: u64,
}

fn sum(cells: &[Held]) -> u64 {
    cells.iter().fold(0, |n, c| n.saturating_add(c.energy))
}

/// The cells of each formed matrix as its corner last read or wrote them, with the game time
/// they were counted. Only the corner's tick writes a cell, so between breaks this is what they
/// hold.
type Cells = HashMap<(LevelRef, [i32; 3]), (i64, Vec<Held>)>;
static CELLS: Mutex<Option<Cells>> = Mutex::new(None);

/// Forgets what the cells hold: a block broke.
pub fn forget() {
    *CELLS.lock().unwrap() = None;
}

/// The matrix's cells and when they were counted: again every second, and read again when one
/// came or went.
fn cells_of(host: &dyn Host, level: LevelRef, m: &Matrix, now: i64) -> Option<(i64, Vec<Held>)> {
    let keys = KEYS.get()?;
    let known = CELLS.lock().unwrap().get_or_insert_with(HashMap::new).get(&(level, m.cuboid.min)).cloned();
    if let Some((at, _)) = &known
        && now >= *at
        && now - at < 20
    {
        return known;
    }
    let there: Vec<([i32; 3], u64)> = m
        .cuboid
        .inside()
        .filter_map(|p| {
            let block = level.block(host, p)?;
            cell_capacity(keys, block).map(|n| (p, n))
        })
        .collect();
    let cells = match known {
        Some((_, cells)) if cells.iter().map(|c| (c.pos, c.capacity)).eq(there.iter().copied()) => cells,
        _ => there
            .into_iter()
            .map(|(pos, capacity)| {
                let data = host.block_entity(level, pos).and_then(|e| e.data(host)).unwrap_or_default();
                Held { pos, capacity, energy: read_long(&data, "energy") }
            })
            .collect(),
    };
    keep_cells(level, m, now, cells.clone());
    Some((now, cells))
}

fn keep_cells(level: LevelRef, m: &Matrix, at: i64, cells: Vec<Held>) {
    let mut cache = CELLS.lock().unwrap();
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() > 1024 {
        map.clear();
    }
    map.insert((level, m.cuboid.min), (at, cells));
}

/// Shares `total` out over the cells: what is more than they hold goes in, what is less comes
/// out, cell by cell (`MatrixEnergyContainer.addEnergy`, `removeEnergy`). Returns the cells
/// changed.
fn share(cells: &mut [Held], total: u64) -> Vec<usize> {
    let was = sum(cells);
    let (mut add, mut take) = (total.saturating_sub(was), was.saturating_sub(total));
    let mut changed = Vec::new();
    for (i, c) in cells.iter_mut().enumerate() {
        if add == 0 && take == 0 {
            break;
        }
        // A cell over a lowered capacity keeps what it has and takes no more.
        let (more, less) = (add.min(c.capacity.saturating_sub(c.energy)), take.min(c.energy));
        if more + less > 0 {
            c.energy = c.energy + more - less;
            (add, take) = (add - more, take - less);
            changed.push(i);
        }
    }
    changed
}

/// The matrix's energy, by what its corner counted (`total`, of which the cells held `known`)
/// and what the cells hold now: one that came or went brings its energy or takes it along.
fn recount(total: u64, known: u64, held: u64) -> u64 {
    total.saturating_add(held).saturating_sub(known)
}

/// The corner's tick: counts the cells again, and puts what moved in and out since the last
/// tick into them. Returns whether `nbt`, the corner's data, changed.
fn settle_cells(host: &mut dyn ServerHost, level: LevelRef, m: &Matrix, now: i64, nbt: &mut Compound) -> bool {
    let Some((at, mut cells)) = cells_of(&*host, level, m, now) else { return false };
    let (before, known, held) = (read_energy(nbt), read_long(nbt, IN_CELLS), sum(&cells));
    let total = recount(before, known, held);
    if total == held && before == total && known == held {
        return false;
    }
    let old = cells.clone();
    for i in share(&mut cells, total) {
        let mut patch = Compound::new();
        patch.insert("energy".into(), long(cells[i].energy));
        // A cell without a block entity yet (an older world's) leaves its share in the corner.
        if host.block_entity(level, cells[i].pos).is_none_or(|e| e.merge(host, patch).is_err()) {
            cells[i] = old[i];
        }
    }
    let placed = sum(&cells);
    keep_cells(level, m, at, cells);
    if before == total && known == placed {
        return false;
    }
    nbt.insert(KEY.into(), long(total));
    nbt.insert(IN_CELLS.into(), long(placed));
    true
}

/// The energy the matrix holds: at most its capacity, or what its cells held before a setting
/// lowered theirs.
fn stored(host: &dyn Host, level: LevelRef, m: &Matrix) -> u64 {
    let data = host.block_entity(level, m.cuboid.min).and_then(|e| e.data(host)).unwrap_or_default();
    read_energy(&data).min(m.capacity.max(read_long(&data, IN_CELLS)))
}

fn set_stored(host: &mut dyn ServerHost, level: LevelRef, m: &Matrix, energy: u64) -> bool {
    let Some(corner) = host.block_entity(level, m.cuboid.min) else { return false };
    let mut patch = Compound::new();
    patch.insert(KEY.into(), Tag::Long(energy.min(i64::MAX as u64) as i64));
    corner.merge(host, patch).is_ok()
}

/// Whether the port at `pos` gives energy out (its `active` state).
fn is_output(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    level.block_property(host, pos, "active").as_deref() == Some("true")
}

/// The matrix's energy as a port reaches it: in on input, out on output.
struct Port {
    at: BlockSide,
}

/// The matrix's energy in 64-bit amounts (`ENERGY_LONG`, NeoForge's `getAmountAsLong`); a
/// 32-bit `ENERGY` lookup sees it clamped to `u32::MAX`.
impl LongEnergyHandler for Port {
    fn amount(&self, host: &mut dyn ServerHost) -> u64 {
        matrix_at(&*host, self.at.level, self.at.pos).map_or(0, |m| stored(&*host, self.at.level, &m))
    }
    fn capacity(&self, host: &mut dyn ServerHost) -> u64 {
        matrix_at(&*host, self.at.level, self.at.pos).map_or(0, |m| m.capacity)
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, amount: u64) -> u64 {
        let level = self.at.level;
        if is_output(&*host, level, self.at.pos) {
            return 0;
        }
        let Some(m) = matrix_at(&*host, level, self.at.pos) else { return 0 };
        let now = level.game_time(&*host).unwrap_or(0);
        let (input, _) = moved(level, &m, now);
        let have = stored(&*host, level, &m);
        let went = amount.min(m.capacity.saturating_sub(have)).min(m.transfer.saturating_sub(input));
        if went == 0 || !set_stored(host, level, &m, have + went) {
            return 0;
        }
        count(level, &m, now, went, 0);
        went
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, amount: u64) -> u64 {
        let level = self.at.level;
        if !is_output(&*host, level, self.at.pos) {
            return 0;
        }
        let Some(m) = matrix_at(&*host, level, self.at.pos) else { return 0 };
        let now = level.game_time(&*host).unwrap_or(0);
        let (_, output) = moved(level, &m, now);
        let have = stored(&*host, level, &m);
        let came = amount.min(have).min(m.transfer.saturating_sub(output));
        if came == 0 || !set_stored(host, level, &m, have - came) {
            return 0;
        }
        count(level, &m, now, 0, came);
        came
    }
}

/// Casing and ports: their block entity, a port's push, and the click.
struct MatrixBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for MatrixBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        matrix_at(&*host, level, click.pos)?;
        // Any item opens the screen, as an empty hand does (`TRY_WITH_EMPTY_HAND`).
        Some(InteractionResult::TryWithEmptyHand)
    }

    /// A formed matrix's casing or port opens its screen (the block's menu); unformed, nothing.
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        if let Some(m) = matrix_at(&*host, level, event.click.pos) {
            return crate::mb_slots::open(host, player, event.click.player, level, m.cuboid.min, event.click.pos);
        }
        Some(InteractionResult::Pass)
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for MatrixBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// An output port pushes into the block outside its wall (`MatrixEnergyContainer.tick`,
    /// `EnergyUtils.emit` over the output ports). The lowest corner keeps the matrix's slots
    /// (`mb_slots.rs`), charges and discharges what is in them, and fills the menu data.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let pos = event.pos;
        let viewed = crate::mb_screen::viewed(host.dimension(), pos);
        let stats = crate::matrix_stats::viewed(host.dimension(), pos);
        let Some(level) = host.level(host.dimension()) else { return };
        if crate::mb_cache::due(host, level, "induction", pos, &event.entity.nbt)
            && let Some(m) = matrix_at(&*host, level, pos)
            && crate::mb_cache::restore(host, level, "induction", m.cuboid.min, m.cuboid.max, m.cuboid.min, pos, &mut event.entity.nbt)
        {
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        if is_output(&*host, level, pos) {
            push_out(host, level, pos);
        }
        // A port's comparator reads the matrix's energy (`MatrixMultiblockData.getMultiblockRedstoneLevel`).
        if crate::comparator::is_block(&*host, level, pos, "mekanism:induction_port") {
            let signal = matrix_at(&*host, level, pos).map_or(0, |m| crate::comparator::from_contents(u128::from(stored(&*host, level, &m)), u128::from(m.capacity)));
            crate::comparator::report(host, level, pos, signal);
        }
        let formed = matrix_at(&*host, level, pos);
        if viewed && formed.is_none_or(|m| m.cuboid.min != pos) {
            crate::mb_slots::close(host, level, pos);
        }
        if stats && formed.is_none_or(|m| m.cuboid.min != pos) {
            crate::matrix_stats::close(host, pos);
        }
        let Some(m) = formed else { return };
        crate::sparkle::seen(host, level, m.cuboid.min, m.cuboid.max, pos);
        {
            let entity = &mut *event.entity;
            if crate::mb_slots::settle(host, "induction", m.cuboid.min, m.cuboid.max, m.cuboid.min, pos, &mut entity.items, &mut entity.nbt) {
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
        let has_items = event.entity.items.iter().any(Option::is_some);
        let now = level.game_time(&*host).unwrap_or(0);
        if pos == m.cuboid.min && settle_cells(host, level, &m, now, &mut event.entity.nbt) {
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        if pos != m.cuboid.min || (!has_items && !viewed && !stats) {
            return;
        }
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        if fields.items.len() < 2 {
            fields.items.resize(2, None);
        }
        if fields.data.len() < DATA {
            fields.data.resize(DATA, 0);
        }
        let mut have = read_energy(&fields.nbt).min(m.capacity);
        let start = have;
        if has_items {
            // `MatrixMultiblockData.tick`: the input slot gives energy to the matrix, the
            // output slot takes it, both within the matrix's transfer, counted as input and
            // output (`EnergyInventorySlot.fillContainerOrConvert`, `drainContainer`).
            let (input, output) = moved(level, &m, now);
            let room = (m.capacity - have).min(m.transfer.saturating_sub(input)).min(i64::MAX as u64) as i64;
            let mut e = 0i64;
            crate::machines::charge_from_slot(&*host, &mut fields.items, INPUT, &mut e, room);
            let took = e.max(0) as u64;
            have += took;
            let budget = have.min(m.transfer.saturating_sub(output)).min(i64::MAX as u64) as i64;
            let mut gave = 0;
            if let Some(stack) = fields.items[OUTPUT].clone() {
                let (went, after) = crate::energy_items::charge(&*host, &stack, budget);
                if went > 0 {
                    fields.items[OUTPUT] = Some(after);
                    gave = went as u64;
                    have -= gave;
                }
            }
            if took > 0 || gave > 0 {
                count(level, &m, now, took, gave);
            }
        }
        if have != start {
            fields.nbt.insert(KEY.into(), Tag::Long(have.min(i64::MAX as u64) as i64));
        }
        let f = flow(level, &m, now);
        let mut values = Vec::with_capacity(DATA);
        for v in [have, m.capacity, f.last_input, f.last_output] {
            values.extend(crate::mb_screen::split64(v));
        }
        let (cells, providers) = parts(&*host, level, &m);
        values.extend(crate::mb_screen::split64(m.transfer));
        values.push(cells.min(0x7FFF) as i32);
        values.push(providers.min(0x7FFF) as i32);
        let size = m.cuboid.max.iter().zip(m.cuboid.min).map(|(a, b)| a - b + 1).collect::<Vec<_>>();
        values.extend([size[0], size[1], size[2]]);
        crate::matrix_stats::update(host, pos, &values);
        fields.data[..DATA].copy_from_slice(&values);
        if fields != before {
            *event.entity = fields;
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: 176.0,
            height: 166.0,
            slots: crate::machine::screen_slots(vec![Some([146.0, 21.0]), Some([146.0, 51.0])]),
            inventory_y: 84.0,
            inventory_x: 8.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    /// The stats tab (`GuiMatrixTab`, `MatrixTab.STAT`).
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        if event.context.id == STATS_BUTTON {
            crate::matrix_stats::open(host, event.context.player, event.context.pos);
        }
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::mb_screen::inside(event.at, STAT_TAB).then_some(STATS_BUTTON)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let j = crate::mb_screen::joules;
        if crate::mb_screen::inside(event.at, GAUGE) {
            event.lines.push(format!("{} / {}", j(v.energy), j(v.capacity)));
        } else if crate::mb_screen::inside(event.at, STAT_TAB) {
            event.lines.push(tr("matrix.mekanism.stats", &[]));
        } else if crate::mb_screen::inside(event.at, ENERGY_TAB) {
            event.lines.extend(energy_lines(host, &v));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        let [ox, oy] = event.origin;
        crate::gui::ARMOR_MATRIX.draw(&mut *event.draw, event.origin);
        let slots = [Some([146.0, 21.0]), Some([146.0, 51.0])];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &slots, |_| crate::gui::SlotKind::Power, [8.0, 84.0]);
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let j = crate::mb_screen::joules;
        let fill = if v.capacity == 0 { 0.0 } else { (v.energy as f64 / v.capacity as f64) as f32 };
        crate::gui::gauge_of(draw, at(GAUGE), fill, 0xFF_3C_FE_9A, crate::gui::Fill::Energy);
        // The page tab (`GuiTabElementType`, -26, 6) and `GuiEnergyTab` (-26, 137), both left.
        crate::gui::side_tab(draw, at(STAT_TAB), true, crate::gui::tab_color::PLAIN, "mekanism:button/stats");
        crate::gui::energy_tab(draw, at(ENERGY_TAB));
        let lines = vec![
            tr("gui.mekanism.energy", &[&j(v.energy)]),
            tr("capacity.mekanism.generic", &[&j(v.capacity)]),
            tr("matrix.mekanism.input_amount", &[&tr("generic.mekanism.per_tick", &[&j(v.input)])]),
            tr("matrix.mekanism.output_amount", &[&tr("generic.mekanism.per_tick", &[&j(v.output)])]),
        ];
        crate::mb_screen::inner_screen(draw, at([49.0, 21.0, 84.0, 46.0]), &lines, 0.65);
        // `GuiInductionMatrix`: the title at y 6 and the inventory label at (8, 74).
        crate::gui::title(draw, [ox, oy], &tr("matrix.mekanism.induction_matrix", &[]), [0.0, 176.0], 6.0);
        crate::gui::inventory_label(draw, [ox, oy], &tr("container.inventory", &[]), [8.0, 74.0]);
    }
}

/// The energy tab's tooltip (`GuiEnergyTab`), on both pages.
pub fn energy_lines(host: &dyn mod_api::ClientHost, v: &Shown) -> [String; 3] {
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let j = crate::mb_screen::joules;
    [
        tr("gui.mekanism.storing", &[&format!("{} / {}", j(v.energy), j(v.capacity))]),
        tr("matrix.mekanism.input_rate", &[&j(v.input)]),
        tr("matrix.mekanism.output_rate", &[&j(v.output)]),
    ]
}

/// The stats tab's menu button.
const STATS_BUTTON: i32 = 0;

/// Menu data: energy, capacity, last input and output (four slots each), transfer (four),
/// cells, providers, and the size.
pub const DATA: usize = 4 * 5 + 2 + 3;
const INPUT: usize = 0;
const OUTPUT: usize = 1;
/// The energy gauge (`GuiEnergyGauge`, medium).
const GAUGE: [f32; 4] = [7.0, 16.0, 34.0, 56.0];
/// The stats tab and the energy tab, right of and above the panel.
pub(crate) const STAT_TAB: [f32; 4] = [-26.0, 6.0, 26.0, 26.0];
pub(crate) const ENERGY_TAB: [f32; 4] = [-26.0, 137.0, 26.0, 26.0];

/// What the screen shows, read back from menu data.
#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    pub energy: u64,
    pub capacity: u64,
    pub input: u64,
    pub output: u64,
    pub transfer: u64,
    pub cells: i32,
    pub providers: i32,
    pub size: [i32; 3],
}

impl Shown {
    pub fn read(d: &[i32]) -> Option<Self> {
        if d.len() < DATA {
            return None;
        }
        let w = |k: usize| crate::mb_screen::join64(&d[4 * k..4 * k + 4]);
        Some(Shown { energy: w(0), capacity: w(1), input: w(2), output: w(3), transfer: w(4), cells: d[20], providers: d[21], size: [d[22], d[23], d[24]] })
    }
}

/// The cells and providers inside the matrix.
fn parts(host: &dyn Host, level: LevelRef, m: &Matrix) -> (usize, usize) {
    let Some(keys) = KEYS.get() else { return (0, 0) };
    let (mut c, mut p) = (0, 0);
    for b in m.cuboid.inside().filter_map(|at| level.block(host, at)) {
        if keys.cells.contains(&b) {
            c += 1;
        } else if keys.providers.contains(&b) {
            p += 1;
        }
    }
    (c, p)
}

/// An output port's push into the block outside its wall.
fn push_out(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    let Some(m) = matrix_at(&*host, level, pos) else { return };
    let Some(side) = m.cuboid.side(pos) else { return };
    let now = level.game_time(&*host).unwrap_or(0);
    let (_, output) = moved(level, &m, now);
    let have = stored(&*host, level, &m);
    let budget = m.transfer.saturating_sub(output).min(have);
    if budget == 0 {
        return;
    }
    let sent = crate::power::push(host, level, pos, &[side], budget as i64, budget as i64).max(0) as u64;
    if sent > 0 && set_stored(host, level, &m, have - sent.min(have)) {
        count(level, &m, now, 0, sent);
    }
}

/// A sneaking configurator click in a configurating mode on an induction port: switches it
/// between input and output and says the new mode (`TileEntityInductionPort.onSneakRightClick`).
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let keys = KEYS.get()?;
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    if level.block(&*host, pos)? != keys.port || player.entity().is_shift_key_down(&*host) != Some(true) {
        return None;
    }
    let output = !is_output(&*host, level, pos);
    host.set_block_property(pos, "active", if output { "true" } else { "false" });
    // `InputOutput.of(oldMode, true)`: input in bright green, output in red.
    let (key, color) = if output { ("boolean.mekanism.output", "#FF5555") } else { ("boolean.mekanism.input", "#75FF89") };
    crate::configurator::actionbar(
        host,
        player,
        &format!("{{\"translate\":\"matrix.mekanism.induction_port.configurator_mode\",\"color\":\"gray\",\"with\":[{{\"translate\":\"{key}\",\"color\":\"{color}\"}}]}}"),
    );
    Some(InteractionResult::Success)
}

pub fn register(r: &mut dyn Registrar) {
    let casing = r.block_key("mekanism:induction_casing");
    crate::cuboid::register_pattern("induction_matrix", casing);
    let port = r.block_key("mekanism:induction_port");
    let glass = r.block_key("mekanism:structural_glass");
    let air = [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")];
    let cells = cells().iter().map(|(t, _)| r.block_key(&format!("mekanism:{t}_induction_cell"))).collect();
    let providers = providers().iter().map(|(t, _)| r.block_key(&format!("mekanism:{t}_induction_provider"))).collect();
    crate::mb_cache::add_family("induction", vec![casing], &[KEY, IN_CELLS], |h, l, p| matrix_at(h, l, p).map(|m| m.cuboid.min));
    for (tier, _) in self::cells() {
        let name = format!("{tier}_induction_cell");
        let _ = r.block_entity_type(&crate::mek_id(&name)).blocks(&[format!("mekanism:{name}").as_str()]).build();
    }
    crate::mb_slots::register(r, "mekanism:induction_matrix");
    crate::matrix_stats::register(r);
    let _ = KEYS.set(Keys { casing, port, glass, air, cells, providers });
    crate::gui::ARMOR_MATRIX.declare(r, "mekanism:induction_matrix");
    for (name, block) in [("induction_casing", casing), ("induction_port", port)] {
        let id = format!("mekanism:{name}");
        r.block_container(
            &block,
            mod_api::ModContainer { slots: 2, inputs: vec![INPUT, OUTPUT], menu: Some("mekanism:induction_matrix".to_owned()), ..Default::default() },
        );
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, MatrixBlock).expect("mekanism induction matrix type");
        if name == "induction_port" {
            r.block_entity_capability_offer(&ENERGY_LONG, &kind, crate::transfer::always(|at| Box::new(Port { at }) as Box<dyn LongEnergyHandler>));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The advanced tiers only: other tests read the others' defaults.
    #[test]
    fn a_changed_setting_changes_cells_and_a_full_cell_keeps_its_energy() {
        use crate::config::tiers;
        for (setting, of) in [(&tiers::INDUCTION_CELL_CAPACITY[1].0, cells as fn() -> [(&'static str, u64); 4]), (&tiers::INDUCTION_PROVIDER_OUTPUT[1].0, providers)] {
            let before = of()[1];
            setting.read(Some("1234"));
            let now = of()[1].1;
            setting.read(None);
            assert_eq!((now, of()[1]), (1_234, before));
        }
        // 100 J in a cell lowered to 40: nothing more goes in, and it empties as any other.
        let mut cells = vec![Held { pos: [0; 3], capacity: 40, energy: 100 }, Held { pos: [1, 0, 0], capacity: 40, energy: 0 }];
        assert_eq!(share(&mut cells, 110), vec![1]);
        assert_eq!((cells[0].energy, cells[1].energy), (100, 10));
        assert_eq!(share(&mut cells, 30), vec![0]);
        assert_eq!(sum(&cells), 30);
    }

    /// Energy goes cell by cell, and no joule is made or lost when one is taken out or put in.
    #[test]
    fn the_cells_hold_the_energy() {
        let cell = |x, energy| Held { pos: [x, 0, 0], capacity: 100, energy };
        let mut cells = vec![cell(0, 40), cell(1, 0), cell(2, 0)];
        assert_eq!(share(&mut cells, 170), vec![0, 1]);
        assert_eq!(cells, vec![cell(0, 100), cell(1, 70), cell(2, 0)]);
        assert_eq!(share(&mut cells, 60), vec![0, 1]);
        assert_eq!(cells, vec![cell(0, 0), cell(1, 60), cell(2, 0)]);
        assert!(share(&mut cells, 60).is_empty());
        // An older world: 500 J in the corner, more than the cells' 300.
        assert_eq!(recount(500, 0, 0), 500);
        share(&mut cells, 500);
        assert_eq!(sum(&cells), 300);
        // A full cell mined, then put back.
        assert_eq!((recount(300, 300, 200), recount(200, 200, 300)), (200, 300));
        // 50 J came in as a cell of 100 J went.
        assert_eq!(recount(350, 300, 200), 250);
    }

    #[test]
    fn the_screen_shows_last_ticks_flow() {
        let f = Flow { tick: 10, input: 500, output: 200, last_input: 1, last_output: 2 };
        assert_eq!(f.at(10), f);
        assert_eq!(f.at(11), Flow { tick: 11, input: 0, output: 0, last_input: 500, last_output: 200 });
        // A matrix nothing touched for a while moved nothing last tick.
        assert_eq!(f.at(15), Flow { tick: 15, ..Default::default() });
        let mut d = Vec::new();
        for v in [7u64, 8_000_000_000, 3, 4, 256_000] {
            d.extend(crate::mb_screen::split64(v));
        }
        d.extend([1, 2, 3, 4, 5]);
        let s = Shown::read(&d).unwrap();
        assert_eq!((s.energy, s.capacity, s.transfer, s.cells, s.size), (7, 8_000_000_000, 256_000, 1, [3, 4, 5]));
    }

    #[test]
    fn a_matrix_needs_a_cell_and_a_provider_and_adds_them_up() {
        let (cell, provider, other) = (1u32, 2u32, 3u32);
        let cells = [(cell, cells()[0].1)];
        let providers = [(provider, providers()[0].1)];
        let inside = [Some(cell), Some(cell), Some(provider), None, Some(other)];
        assert_eq!(rate(inside.into_iter(), &cells, &providers), Some((16_000_000_000, 256_000)));
        assert_eq!(rate([Some(cell)].into_iter(), &cells, &providers), None);
        assert_eq!(rate([Some(provider)].into_iter(), &cells, &providers), None);
    }
}
