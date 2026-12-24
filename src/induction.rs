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
//! (`GuiInductionMatrix`, the stats tab, two charge slots).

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
/// Where the corner keeps the energy.
const KEY: &str = "matrix_energy";

struct Keys {
    casing: BlockKey,
    port: BlockKey,
    glass: BlockKey,
    air: [BlockKey; 3],
    cells: Vec<(BlockKey, u64)>,
    providers: Vec<(BlockKey, u64)>,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn cell_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Cell {
    let Some(keys) = KEYS.get() else { return Cell::Unknown };
    match level.block(host, pos) {
        None => Cell::Unknown,
        Some(k) if k == keys.casing => Cell::Frame,
        Some(k) if k == keys.port || k == keys.glass => Cell::Face,
        Some(k) if keys.air.contains(&k) => Cell::Air,
        Some(k) if keys.cells.iter().chain(&keys.providers).any(|(c, _)| *c == k) => Cell::Inner,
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
            let r = rate(cuboid.inside().map(|p| level.block(host, p)), &keys.cells, &keys.providers);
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
    match data.get(&KEY.into()) {
        Some(Tag::Long(v)) => (*v).max(0) as u64,
        _ => 0,
    }
}

/// The energy the matrix holds, cut to its capacity.
fn stored(host: &dyn Host, level: LevelRef, m: &Matrix) -> u64 {
    let data = host.block_entity(level, m.cuboid.min).and_then(|e| e.data(host)).unwrap_or_default();
    read_energy(&data).min(m.capacity)
}

fn set_stored(host: &mut dyn ServerHost, level: LevelRef, m: &Matrix, energy: u64) -> bool {
    let Some(corner) = host.block_entity(level, m.cuboid.min) else { return false };
    let mut patch = Compound::new();
    patch.insert(KEY.into(), Tag::Long(energy.min(i64::MAX as u64) as i64));
    corner.merge_data(host, patch).is_ok()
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
        if matrix_at(&*host, level, event.click.pos).is_some() {
            return None;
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
    /// `EnergyUtils.emit` over the output ports). A block with items in its slots or its
    /// screen open charges and discharges them and fills its menu data.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let pos = event.pos;
        let has_items = event.entity.items.iter().any(Option::is_some);
        let viewed = crate::mb_screen::viewed(host.dimension(), pos);
        let Some(level) = host.level(host.dimension()) else { return };
        if (crate::mb_cache::pending(host, "induction") || crate::mb_cache::holds("induction", &event.entity.nbt))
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
        if !has_items && !viewed {
            return;
        }
        let Some(m) = matrix_at(&*host, level, pos) else { return };
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        if fields.items.len() < 2 {
            fields.items.resize(2, None);
        }
        if fields.data.len() < DATA {
            fields.data.resize(DATA, 0);
        }
        let now = level.game_time(&*host).unwrap_or(0);
        let corner = pos == m.cuboid.min;
        let mut have = if corner { read_energy(&fields.nbt).min(m.capacity) } else { stored(&*host, level, &m) };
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
            if corner {
                fields.nbt.insert(KEY.into(), Tag::Long(have.min(i64::MAX as u64) as i64));
            } else {
                set_stored(host, level, &m, have);
            }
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

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if crate::mb_screen::inside(event.at, STAT_TAB) {
            STATS.with(|s| s.set(!s.get()));
        }
        None
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let j = crate::mb_screen::joules;
        let stats = STATS.with(|s| s.get());
        if crate::mb_screen::inside(event.at, if stats { STATS_GAUGE } else { GAUGE }) {
            event.lines.push(format!("{} / {}", j(v.energy), j(v.capacity)));
        } else if stats && crate::mb_screen::inside(event.at, IN_BAR) {
            event.lines.push(tr("matrix.mekanism.receiving_rate", &[&j(v.input)]));
        } else if stats && crate::mb_screen::inside(event.at, OUT_BAR) {
            event.lines.push(tr("matrix.mekanism.outputting_rate", &[&j(v.output)]));
        } else if crate::mb_screen::inside(event.at, STAT_TAB) {
            event.lines.push(tr(if STATS.with(|s| s.get()) { "tab.mekanism.main" } else { "matrix.mekanism.stats" }, &[]));
        } else if crate::mb_screen::inside(event.at, ENERGY_TAB) {
            event.lines.push(tr("gui.mekanism.storing", &[&format!("{} / {}", j(v.energy), j(v.capacity))]));
            event.lines.push(tr("matrix.mekanism.input_rate", &[&j(v.input)]));
            event.lines.push(tr("matrix.mekanism.output_rate", &[&j(v.output)]));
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
        let stats = STATS.with(|s| s.get());
        crate::gui::gauge_of(draw, at(if stats { STATS_GAUGE } else { GAUGE }), fill, 0xFF_3C_FE_9A, crate::gui::Fill::Energy);
        // The page tab (`GuiTabElementType`, -26, 6) and `GuiEnergyTab` (-26, 137), both left.
        let icon = if STATS.with(|s| s.get()) { "mekanism:transmission/energy" } else { "mekanism:button/stats" };
        crate::gui::side_tab(draw, at(STAT_TAB), true, crate::gui::tab_color::PLAIN, icon);
        crate::gui::energy_tab(draw, at(ENERGY_TAB));
        let title = tr(if STATS.with(|s| s.get()) { "matrix.mekanism.stats" } else { "matrix.mekanism.induction_matrix" }, &[]);
        if stats {
            // `GuiMatrixStats`: the gauge at 6,13, input and output rate bars at 30,13 and 38,13
            // (against the transfer cap), then the rates, the size and the make-up as text.
            for (r, rate) in [(IN_BAR, v.input), (OUT_BAR, v.output)] {
                let r = at(r);
                draw.fill(r, 0xFF_37_37_37);
                let level = if v.transfer == 0 { 0.0 } else { (rate as f64 / v.transfer as f64).min(1.0) };
                let h = (level * f64::from(r[3] - 2.0)) as f32;
                draw.fill([r[0] + 1.0, r[1] + r[3] - 1.0 - h, r[2] - 2.0, h], 0xFF_FF_6A_00);
            }
            let heading = 0xFF_20_20_80;
            let size = tr("matrix.mekanism.dimensions.representation", &[&v.size[0].to_string(), &v.size[1].to_string(), &v.size[2].to_string()]);
            // Adapted: this screen keeps the inventory at 84, so what Mekanism writes from 82 down
            // is packed beside the bars, a little smaller.
            let rows: [(f32, f32, String, u32); 7] = [
                (51.0, 16.0, tr("boolean.mekanism.input", &[]), heading),
                (55.0, 25.0, format!("{} / {}", j(v.input), j(v.transfer)), crate::gui::TEXT),
                (51.0, 34.0, tr("boolean.mekanism.output", &[]), heading),
                (55.0, 43.0, format!("{} / {}", j(v.output), j(v.transfer)), crate::gui::TEXT),
                (51.0, 53.0, format!("{} {size}", tr("matrix.mekanism.dimensions", &[])), heading),
                (51.0, 62.0, tr("matrix.mekanism.cells", &[&v.cells.to_string()]), crate::gui::TEXT),
                (51.0, 71.0, tr("matrix.mekanism.providers", &[&v.providers.to_string()]), crate::gui::TEXT),
            ];
            for (x, y, text, colour) in rows {
                draw.text_scaled(&text, [ox + x, oy + y], colour, false, 0.8);
            }
        } else {
            let lines = vec![
                tr("gui.mekanism.energy", &[&j(v.energy)]),
                tr("capacity.mekanism.generic", &[&j(v.capacity)]),
                tr("matrix.mekanism.input_amount", &[&tr("generic.mekanism.per_tick", &[&j(v.input)])]),
                tr("matrix.mekanism.output_amount", &[&tr("generic.mekanism.per_tick", &[&j(v.output)])]),
            ];
            crate::mb_screen::inner_screen(draw, at([49.0, 21.0, 84.0, 46.0]), &lines, 0.65);
        }
        // `GuiInductionMatrix`: the title at y 6 and the inventory label at (8, 74); `GuiMatrixStats`:
        // the title at y 5 only (its rows run where the label would be).
        crate::gui::title(draw, [ox, oy], &title, [0.0, 176.0], if stats { 5.0 } else { 6.0 });
        if !stats {
            crate::gui::inventory_label(draw, [ox, oy], &tr("container.inventory", &[]), [8.0, 74.0]);
        }
    }
}

thread_local! {
    /// Whether this client shows the stats page (`GuiMatrixTab.STAT`).
    static STATS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Menu data: energy, capacity, last input and output (four slots each), transfer (four),
/// cells, providers, and the size.
pub const DATA: usize = 4 * 5 + 2 + 3;
const INPUT: usize = 0;
const OUTPUT: usize = 1;
/// The energy gauge (`GuiEnergyGauge`, medium).
const GAUGE: [f32; 4] = [7.0, 16.0, 34.0, 56.0];
/// The stats page's standard gauge and its two rate bars (`GuiVerticalRateBar`).
const STATS_GAUGE: [f32; 4] = [6.0, 13.0, 18.0, 60.0];
const IN_BAR: [f32; 4] = [30.0, 13.0, 8.0, 60.0];
const OUT_BAR: [f32; 4] = [38.0, 13.0, 8.0, 60.0];
/// The stats tab and the energy tab, right of and above the panel.
const STAT_TAB: [f32; 4] = [-26.0, 6.0, 26.0, 26.0];
const ENERGY_TAB: [f32; 4] = [-26.0, 137.0, 26.0, 26.0];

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
        if keys.cells.iter().any(|(k, _)| *k == b) {
            c += 1;
        } else if keys.providers.iter().any(|(k, _)| *k == b) {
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
    let cells = cells().iter().map(|(t, c)| (r.block_key(&format!("mekanism:{t}_induction_cell")), *c)).collect();
    let providers = providers().iter().map(|(t, c)| (r.block_key(&format!("mekanism:{t}_induction_provider")), *c)).collect();
    crate::mb_cache::add_family("induction", vec![casing], &[KEY]);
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
