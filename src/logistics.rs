//! Moving chemicals and fluids: pressurized tubes, mechanical pipes, chemical tanks and fluid
//! tanks.
//!
//! As with universal cables (`power.rs`), there is no network object: each tube or pipe keeps
//! its own buffer and passes it on every tick, freely into anything that is not a tube or pipe
//! and down the gradient into tubes and pipes, which carries a chemical or fluid along a line.
//! Machines and tanks push their outputs into them. Each arm has a mode, set with a sneaking
//! configurator click on it (`ConnectionType`): normal and push arms pass the line's contents
//! on, a pull arm takes from the block beside it instead (`BufferedResourceTransmitter
//! .pullFromAcceptors`), and a none arm does neither.

use crate::chemical::ChemicalTank;
use crate::tanks::{self, FluidTank};
use crate::transfer::{self, ChemicalPorts, CHEMICAL};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, Compound, Direction, FluidResource, FluidStack, Host, HostTransaction,
    LevelRef, LevelSide, ModFluidTanks, Registrar, ServerHost, FLUIDS,
};
use std::sync::OnceLock;

/// Tube tiers: mB a tube holds and passes on each tick (`assumed`, PORT.md).
pub const TUBES: [(&str, u64); 4] = [("basic", 4_000), ("advanced", 16_000), ("elite", 256_000), ("ultimate", 1_024_000)];
/// Tube tiers' transfer rate, which is what a pull arm takes a tick (`TubeTier`).
pub const TUBE_PULL: [u64; 4] = [750, 2_000, 64_000, 256_000];
/// Pipe tiers: mB a pipe holds, and mB it passes on each tick (Mekanism wiki, Mechanical Pipe).
pub const PIPES: [(&str, u32, u32); 4] = [("basic", 2_000, 250), ("advanced", 8_000, 1_000), ("elite", 32_000, 8_000), ("ultimate", 128_000, 32_000)];
/// Chemical tank tiers: capacity and output per tick, mB (Mekanism wiki, Chemical Tanks).
pub const CHEMICAL_TANKS: [(&str, u64, u64); 5] = [
    ("basic", 64_000, 1_000),
    ("advanced", 256_000, 16_000),
    ("elite", 1_024_000, 128_000),
    ("ultimate", 8_192_000, 512_000),
    ("creative", u64::MAX / 2, u64::MAX / 2),
];
/// Fluid tank tiers: capacity and output per tick, mB (`assumed`, PORT.md).
pub const FLUID_TANKS: [(&str, u32, u32); 5] = [
    ("basic", 32_000, 1_000),
    ("advanced", 64_000, 4_000),
    ("elite", 128_000, 16_000),
    ("ultimate", 256_000, 64_000),
    ("creative", i32::MAX as u32, i32::MAX as u32),
];

/// `readers::family` of pipes and tubes.
const PIPE_FAMILY: usize = 1;
const TUBE_FAMILY: usize = 2;

static TUBE_BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();
static PIPE_BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();

/// What clients draw of a holder, to tell when it changed: a pipe's or tube's arms and
/// contents, a fluid tank's fluid in hundredths of its capacity.
fn client_tag(kind: Kind, nbt: &Compound) -> Option<Compound> {
    match kind {
        // The line's shared scale (`net_fill.rs`), as a network's `currentScale`.
        Kind::Tube { .. } | Kind::Pipe { .. } => {
            let mut tag = crate::transmitter_model::update_tag(nbt);
            if let Some((fill, id)) = crate::net_fill::read(nbt) {
                crate::transmitter_model::contents_tag(&mut tag, Some(&id), fill, crate::net_fill::UNIT, matches!(kind, Kind::Tube { .. }));
            }
            Some(tag)
        }
        Kind::FluidTank { capacity, .. } => {
            let t = tanks::read_fluids(nbt, &[capacity]).remove(0);
            let mut tag = Compound::new();
            if let Some(f) = t.fluid.filter(|_| t.amount > 0) {
                tag.insert("fluid".into(), mod_api::Tag::String(f.as_str().into()));
                let step = (u64::from(t.amount) * 100).div_ceil(u64::from(capacity.max(1)));
                tag.insert("step".into(), mod_api::Tag::Long(step as i64));
            }
            Some(tag)
        }
        Kind::ChemicalTank { .. } => None,
    }
}

/// How much each receiver may take from a holder with `mine`: one of the same kind takes half
/// the difference so two settle, others what fits (as `power::plan_push`).
pub fn plan(budget: u64, mine: u64, receivers: &[(bool, u64, u64)]) -> Vec<u64> {
    let as_i64 = |v: u64| v.min(i64::MAX as u64) as i64;
    let rx: Vec<(bool, i64, i64)> = receivers.iter().map(|&(same, amount, room)| (same, as_i64(amount), as_i64(room))).collect();
    crate::power::plan_push(as_i64(budget), as_i64(mine), &rx).into_iter().map(|v| v.max(0) as u64).collect()
}

fn is(level: LevelRef, host: &dyn Host, at: [i32; 3], list: &OnceLock<Vec<BlockKey>>) -> bool {
    let Some(block) = level.block(host, at) else { return false };
    list.get().is_some_and(|l| l.contains(&block))
}

#[derive(Clone, Copy)]
enum Kind {
    Tube { capacity: u64, pull: u64 },
    Pipe { capacity: u32, rate: u32 },
    ChemicalTank { capacity: u64, rate: u64, creative: bool },
    FluidTank { capacity: u32, rate: u32, creative: bool },
}

struct Holder(Kind);

#[mod_api::horizon_part]
impl mod_api::BlockPart for Holder {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Holder {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        match self.0 {
            Kind::Tube { capacity, .. } | Kind::ChemicalTank { capacity, .. } => tanks::write_chemicals(&mut nbt, &[ChemicalTank::new(capacity)]),
            Kind::Pipe { capacity, .. } | Kind::FluidTank { capacity, .. } => tanks::write_fluids(&mut nbt, &[FluidTank::new(capacity)]),
        }
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        match self.0 {
            Kind::FluidTank { .. } => Some(crate::visuals::tank_update_tag(&event.entity.nbt)),
            kind => client_tag(kind, &event.entity.nbt),
        }
    }

    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        match self.0 {
            Kind::Tube { .. } | Kind::Pipe { .. } => crate::transmitter_model::submit_with_contents(host, event),
            Kind::FluidTank { capacity, .. } => crate::visuals::tank_submit(host, event, capacity),
            Kind::ChemicalTank { .. } => {}
        }
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = event.entity.nbt.clone();
        let mut nbt = before.clone();
        match self.0 {
            Kind::Tube { capacity, pull } => {
                let mut tank = tanks::read_chemicals(&nbt, &[capacity]).remove(0);
                let (push, pulls) = arms(&nbt);
                pull_chemical(host, level, pos, &pulls, &mut tank, pull);
                push_chemical(host, level, pos, &push, &mut tank, capacity);
                tanks::write_chemicals(&mut nbt, &[tank]);
                let (fill, id) = crate::net_fill::of(&*host, level, pos, TUBE_FAMILY, |data, block| {
                    let t = tanks::read_chemicals(data, &[u64::MAX]).into_iter().next();
                    let (id, amount) = t.map_or((None, 0), |t| (t.chemical.filter(|_| t.amount > 0), t.amount));
                    (id, amount, crate::readers::capacity_of(block, TUBE_FAMILY))
                });
                crate::net_fill::save(&mut nbt, fill, id.as_deref());
            }
            Kind::ChemicalTank { capacity, rate, creative } => {
                chemical_tank_tick(host, level, event, capacity, rate, creative);
                return;
            }
            Kind::Pipe { capacity, rate } => {
                let mut tank = tanks::read_fluids(&nbt, &[capacity]).remove(0);
                let (push, pulls) = arms(&nbt);
                pull_fluid(host, level, pos, &pulls, &mut tank, rate);
                push_fluid(host, level, pos, &push, &mut tank, rate);
                tanks::write_fluids(&mut nbt, &[tank]);
                let (fill, id) = crate::net_fill::of(&*host, level, pos, PIPE_FAMILY, |data, block| {
                    let t = tanks::read_fluids(data, &[u32::MAX]).into_iter().next();
                    let (id, amount) = t.map_or((None, 0), |t| (t.fluid.filter(|_| t.amount > 0), u64::from(t.amount)));
                    (id, amount, crate::readers::capacity_of(block, PIPE_FAMILY))
                });
                crate::net_fill::save(&mut nbt, fill, id.as_deref());
            }
            Kind::FluidTank { capacity, rate, creative } => {
                let mut tank = tanks::read_fluids(&nbt, &[capacity]).remove(0);
                let held = tank.clone();
                // `inputSlot.handleTank(outputSlot, editMode)`: the input slot's container fills
                // from or empties into the tank, as the edit mode says.
                let mode = crate::dynamic_tank::mode_of(&nbt);
                if event.entity.items.iter().any(Option::is_some) {
                    let mut items = event.entity.items.clone();
                    items.resize(items.len().max(2), None);
                    let mut c = crate::dynamic_tank::Contents { fluid: tank.fluid.clone().filter(|_| tank.amount > 0), chemical: None, amount: u64::from(tank.amount) };
                    if crate::dynamic_tank::handle_container(host, &mut items, &mut c, u64::from(capacity), mode) {
                        tank = FluidTank::new(capacity);
                        if let Some(f) = c.fluid.filter(|_| c.amount > 0) {
                            tank.insert(&f, c.amount.min(u64::from(capacity)) as u32, false);
                        }
                        event.entity.items = items;
                        *event.reply = mod_api::BlockEntityTickReply::Changed;
                    }
                }
                // Only while active (sneak right-click), and into a fluid tank below only what
                // it still needs, so tanks stacked up don't pass it back and forth.
                if level.block_property(&*host, pos, "active").as_deref() == Some("true") {
                    let below = [pos[0], pos[1] - 1, pos[2]];
                    let to_emit = match room_in_fluid_tank(host, level, below) {
                        Some(room) => rate.min(room),
                        None => rate,
                    };
                    if to_emit > 0 {
                        transfer::emit_fluid(host, level, pos, &[Direction::Down], &mut tank, to_emit);
                    }
                }
                if creative {
                    tank = held;
                }
                crate::comparator::report(host, level, pos, crate::comparator::from_contents(u128::from(tank.amount), u128::from(tank.capacity)));
                if crate::mb_screen::viewed(host.dimension(), pos) {
                    let id = tank.fluid.clone().filter(|_| tank.amount > 0).unwrap_or_default();
                    let shown = crate::mb_screen::Tank {
                        kind: if id.is_empty() { 0 } else { 1 },
                        amount: u64::from(tank.amount),
                        capacity: u64::from(tank.capacity),
                        tint: if id.is_empty() { 0 } else { crate::chem_machines::fluid_tint(&id) },
                        id,
                    };
                    let mut d = shown.write();
                    d.push(mode as i32);
                    d.resize(FLUID_TANK_DATA, 0);
                    if event.entity.data.len() < FLUID_TANK_DATA || event.entity.data[..FLUID_TANK_DATA] != d[..] {
                        let n = event.entity.data.len().max(FLUID_TANK_DATA);
                        event.entity.data.resize(n, 0);
                        event.entity.data[..FLUID_TANK_DATA].copy_from_slice(&d);
                        *event.reply = mod_api::BlockEntityTickReply::Changed;
                    }
                }
                tanks::write_fluids(&mut nbt, &[tank]);
            }
        }
        if nbt == before {
            if !matches!(*event.reply, mod_api::BlockEntityTickReply::Changed) {
                *event.reply = mod_api::BlockEntityTickReply::Unchanged;
            }
        } else {
            // Clients draw a pipe's or tube's contents and a tank's fluid: tell them when that
            // visibly changed (`FluidNetwork`/`ChemicalNetwork` send a scale that moved a step).
            let (seen, now) = (client_tag(self.0, &before), client_tag(self.0, &nbt));
            if let (Some(seen), Some(now)) = (seen, now) {
                crate::transmitter_model::sync_if_changed(host, pos, &seen, &now);
            }
            event.entity.nbt = nbt;
        }
    }

    /// The chemical tank's dump button (`GuiGasMode`, 50) and side configuration.
    fn menu_button(&self, _: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        if matches!(self.0, Kind::FluidTank { .. }) {
            // 0: next edit mode, 1: previous (`GuiContainerEditModeTab`).
            let step = match event.context.id {
                0 => 1,
                1 => 2,
                _ => return,
            };
            let next = (crate::dynamic_tank::mode_of(&fields.nbt) + step) % crate::dynamic_tank::MODES.len();
            fields.nbt.insert(crate::dynamic_tank::MODE_KEY.into(), mod_api::Tag::Byte(next as i8));
            *event.entity = fields;
            return;
        }
        if event.context.id == 50 {
            let next = dump_mode(&fields.nbt).next();
            fields.nbt.insert("dumping".into(), mod_api::Tag::String(next.name().into()));
        } else {
            let Some(sides) = TANK_SIDES.get() else { return };
            if !crate::sides::press(&mut fields.nbt, sides, event.context.id) {
                return;
            }
        }
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        if matches!(self.0, Kind::FluidTank { .. }) {
            return Some(mod_api::Screen {
                width: 176.0,
                height: 166.0,
                slots: crate::machine::screen_slots(FLUID_TANK_SLOTS.to_vec()),
                inventory_x: 8.0,
                inventory_y: 84.0,
                own_background: true,
                ..Default::default()
            });
        }
        matches!(self.0, Kind::ChemicalTank { .. }).then(|| mod_api::Screen {
            width: 176.0,
            height: 166.0,
            slots: crate::machine::screen_slots(TANK_SLOTS.to_vec()),
            inventory_x: 8.0,
            inventory_y: 84.0,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if matches!(self.0, Kind::FluidTank { .. }) {
            return crate::mb_screen::inside(event.at, crate::dynamic_tank::MODE_TAB).then_some(if event.right { 1 } else { 0 });
        }
        if let Some(b) = crate::side_screen::screen_click(host, event, TANK_SIDE_DATA, 176.0) {
            return Some(b);
        }
        if let Some(b) = crate::redstone::click(176.0, event.at, event.right) {
            return Some(b);
        }
        crate::mb_screen::inside(event.at, DUMP_BUTTON).then_some(50)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if matches!(self.0, Kind::FluidTank { .. }) {
            fluid_tank_tooltip(host, event);
            return;
        }
        crate::side_screen::screen_tooltip(host, event, TANK_SIDE_DATA, 176.0);
        if event.data.len() >= TANK_DATA {
            event.lines.extend(crate::redstone::tooltip(host, 176.0, event.at, crate::sides::shown_redstone(&event.data[TANK_SIDE_DATA..])));
        }
        if event.data.len() >= TANK_DATA && crate::mb_screen::inside(event.at, DUMP_BUTTON) {
            let mode = DumpMode::ALL[event.data[TANK_MODE].clamp(0, 2) as usize];
            event.lines.push(crate::mb_screen::tr(host, &format!("chemical_mode.mekanism.{}", mode.name()), &[]));
        }
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        if matches!(self.0, Kind::FluidTank { .. }) {
            fluid_tank_draw(host, event);
            return;
        }
        let d = event.data;
        if d.len() < TANK_DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let kinds = [crate::gui::SlotKind::Output, crate::gui::SlotKind::Input];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &TANK_SLOTS, |i| kinds[i], [8.0, 84.0]);
        let Some(tank) = crate::mb_screen::Tank::read(&d[..crate::mb_screen::TANK]) else { return };
        let creative = d[TANK_CREATIVE] != 0;
        let draw = &mut *event.draw;
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let title = tr(&format!("block.{}", event.block.replacen(':', ".", 1)), &[]);
        draw.text_scaled(&title, [ox + 8.0, oy + 5.0], 0xFF_40_40_40, false, 0.8);
        // `GuiChemicalBar` at 42, 16, 116 × 10, filling to the right.
        let bar = [ox + 42.0, oy + 16.0, 116.0, 10.0];
        draw.fill(bar, 0xFF_37_37_37);
        let w = ((bar[2] - 2.0) * tank.fill()).round();
        if w > 0.0 {
            draw.fill([bar[0] + 1.0, bar[1] + 1.0, w, bar[3] - 2.0], 0xFF00_0000 | (tank.tint & 0x00FF_FFFF));
        }
        let none = tr("gui.mekanism.none", &[]);
        let name = if tank.kind == 0 { none } else { tank.name(host) };
        let infinite = tr("gui.mekanism.infinite", &[]);
        let amount = if creative && tank.kind != 0 {
            infinite.clone()
        } else {
            let cap = if creative { infinite } else { crate::mb_screen::format(tank.capacity) };
            tr("generic.mekanism.fraction", &[&crate::mb_screen::format(tank.amount), &cap])
        };
        let lines = [tr("gui.mekanism.chemical", &[&name]), amount];
        crate::mb_screen::inner_screen(draw, [ox + 42.0, oy + 37.0, 118.0, 28.0], &lines, 0.8);
        // `GuiGasMode`: the dump button's colour says the mode (grey idle, orange excess, red all).
        let mode = DumpMode::ALL[d[TANK_MODE].clamp(0, 2) as usize];
        let b = DUMP_BUTTON;
        let color = [0xFF_60_60_60, 0xFF_E0_80_20, 0xFF_C0_20_20][mode as usize];
        crate::mb_screen::button(draw, [ox + b[0], oy + b[1], b[2], b[3]], "", true, 0xFF_40_40_40);
        draw.fill([ox + b[0] + 3.0, oy + b[1] + 3.0, b[2] - 6.0, b[3] - 6.0], color);
        draw.text("+", [ox + 30.0, oy + 20.0], 0xFF_00_80_00, false);
        draw.text("-", [ox + 30.0, oy + 52.0], 0xFF_A0_00_00, false);
        crate::redstone::draw_tab(draw, event.origin, 176.0, crate::sides::shown_redstone(&d[TANK_SIDE_DATA..]));
        crate::side_screen::screen_draw(host, event, TANK_SIDE_DATA, 176.0);
    }
}

/// `GuiFluidTank`: input 146,19, output 146,51, the wide gauge at 48,18, the edit mode tab.
const FLUID_TANK_SLOTS: [Option<[f32; 2]>; 2] = [Some([146.0, 19.0]), Some([146.0, 51.0])];
const FLUID_TANK_GAUGE: [f32; 4] = [48.0, 18.0, 66.0, 50.0];
/// Menu data: the tank, then the edit mode.
const FLUID_TANK_DATA: usize = crate::mb_screen::TANK + 1;

fn fluid_tank_tooltip(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
    let d = event.data;
    if d.len() < FLUID_TANK_DATA {
        return;
    }
    let modes = crate::dynamic_tank::MODES;
    if crate::mb_screen::inside(event.at, crate::dynamic_tank::MODE_TAB) {
        event.lines.push(crate::mb_screen::tr(host, &format!("fluid_container.mekanism.{}", modes[(d[FLUID_TANK_DATA - 1].max(0) as usize).min(2)]), &[]));
    } else if crate::mb_screen::inside(event.at, FLUID_TANK_GAUGE)
        && let Some(t) = crate::mb_screen::Tank::read(d)
    {
        event.lines.push(if t.kind == 0 {
            crate::mb_screen::tr(host, "gui.mekanism.empty", &[])
        } else {
            format!("{}: {} mB", t.name(host), crate::mb_screen::format(t.amount))
        });
    }
    crate::gui::screen_tooltip(host, event);
}

fn fluid_tank_draw(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
    let d = event.data;
    let [ox, oy] = event.origin;
    let kinds = [crate::gui::SlotKind::Input, crate::gui::SlotKind::Output];
    crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &FLUID_TANK_SLOTS, |i| kinds[i], [8.0, 84.0]);
    let Some(t) = crate::mb_screen::Tank::read(d).filter(|_| d.len() >= FLUID_TANK_DATA) else { return };
    let draw = &mut *event.draw;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    crate::gui::gauge(draw, at(FLUID_TANK_GAUGE), t.fill(), t.tint);
    draw.sprite("mekanism:arrow/down", [0.0, 0.0, 8.0, 10.0], at([150.0, 38.0, 8.0, 10.0]), None);
    let tab = at(crate::dynamic_tank::MODE_TAB);
    crate::mb_screen::panel(draw, tab);
    let mode = crate::dynamic_tank::MODES[(d[FLUID_TANK_DATA - 1].max(0) as usize).min(2)];
    if !draw.sprite(&format!("mekanism:container_edit_mode/{mode}"), [0.0, 0.0, 18.0, 18.0], [tab[0] + 4.0, tab[1], 18.0, 18.0], None) {
        draw.text_scaled(&mode[..1].to_uppercase(), [tab[0] + 10.0, tab[1] + 5.0], 0xFF_40_40_40, false, 0.9);
    }
    let title = crate::mb_screen::tr(host, &format!("block.{}", event.block.replacen(':', ".", 1)), &[]);
    draw.text_scaled(&title, [ox + 8.0, oy + 5.0], 0xFF_40_40_40, false, 0.9);
}

/// `TileEntityChemicalTank.GasMode`, saved as `dumping`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DumpMode {
    Idle,
    DumpingExcess,
    Dumping,
}

impl DumpMode {
    pub const ALL: [DumpMode; 3] = [DumpMode::Idle, DumpMode::DumpingExcess, DumpMode::Dumping];
    pub fn name(self) -> &'static str {
        ["idle", "dumping_excess", "dumping"][self as usize]
    }
    pub fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % 3]
    }
}

fn dump_mode(nbt: &Compound) -> DumpMode {
    match nbt.get(&"dumping".into()) {
        Some(mod_api::Tag::String(s)) => DumpMode::ALL.into_iter().find(|m| m.name() == s.to_string_lossy()).unwrap_or(DumpMode::Idle),
        _ => DumpMode::Idle,
    }
}

/// `dumpExcessKeepRatio`'s default.
pub const KEEP_RATIO: f64 = 0.85;

/// How much a tank holding `amount` of `capacity` voids this tick (`ChemicalUtils.dump` with
/// `capacity / 400` and the tier's rate).
pub fn dumped(mode: DumpMode, amount: u64, capacity: u64, rate: u64) -> u64 {
    match mode {
        DumpMode::Idle => 0,
        DumpMode::Dumping => (capacity / 400).min(amount),
        DumpMode::DumpingExcess => {
            let keep = (capacity as f64 * KEEP_RATIO) as u64;
            amount.saturating_sub(keep).min(rate)
        }
    }
}

/// The chemical tank's slots (`TileEntityChemicalTank.getInitialInventory`): the drain slot
/// fills an item from the tank, the fill slot empties one into it.
pub mod tank_slot {
    pub const DRAIN: usize = 0;
    pub const FILL: usize = 1;
    pub const COUNT: usize = 2;
}
const TANK_SLOTS: [Option<[f32; 2]>; 2] = [Some([16.0, 16.0]), Some([16.0, 48.0])];
const DUMP_BUTTON: [f32; 4] = [159.0, 72.0, 10.0, 10.0];
/// Menu data: the tank gauge, creative, dump mode, then the side configuration.
const TANK_CREATIVE: usize = crate::mb_screen::TANK;
const TANK_MODE: usize = TANK_CREATIVE + 1;
const TANK_SIDE_DATA: usize = TANK_MODE + 1;
pub(crate) const TANK_DATA: usize = TANK_SIDE_DATA + crate::sides::MENU_SLOTS;
static TANK_SIDES: OnceLock<std::sync::Arc<crate::sides::BlockSides>> = OnceLock::new();

/// One tick of a chemical tank (`TileEntityChemicalTank.onUpdateServer`): fill the drain slot's
/// item, empty the fill slot's, void what the dump mode says, push out of output faces (not
/// while dumping everything).
fn chemical_tank_tick(host: &mut dyn ServerHost, level: LevelRef, event: &mut BlockEntityTickEvent<'_>, capacity: u64, rate: u64, creative: bool) {
    let pos = event.pos;
    let before = (*event.entity).clone();
    let mut fields = before.clone();
    fields.items.resize(fields.items.len().max(tank_slot::COUNT), None);
    fields.data.resize(fields.data.len().max(TANK_DATA), 0);
    let mut tank = tanks::read_chemicals(&fields.nbt, &[capacity]).remove(0);
    let held = tank.clone();
    if let Some(stack) = fields.items[tank_slot::DRAIN].clone()
        && let Some(chemical) = tank.chemical.clone().filter(|_| tank.amount > 0)
    {
        let (went, filled) = crate::chem_items::fill(&stack, &chemical, tank.amount.min(rate));
        if went > 0 {
            fields.items[tank_slot::DRAIN] = Some(filled);
            tank.extract(went, false);
        }
    }
    if let Some(stack) = fields.items[tank_slot::FILL].clone() {
        let want = tank.chemical.clone().filter(|_| tank.amount > 0);
        let room = (tank.capacity - tank.amount).min(rate);
        if room > 0
            && let Some((id, took, emptied)) = crate::chem_items::drain(&stack, want.as_deref(), room)
        {
            fields.items[tank_slot::FILL] = Some(emptied);
            tank.insert(&id, took, false);
        }
    }
    let mode = dump_mode(&fields.nbt);
    if !creative {
        let gone = dumped(mode, tank.amount, tank.capacity, rate);
        if gone > 0 {
            tank.extract(gone, false);
        }
    }
    // `setCanEject(_ -> canFunction() && (creative || dumping != DUMPING))`.
    let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
    if can_function && (creative || mode != DumpMode::Dumping) {
        let facing = crate::sides::facing(&*host, level, pos);
        let config = crate::sides::chem_config_of("basic_chemical_tank"); // every tier has the same preset
        let out_sides = config.map(|c| crate::sides::eject_sides(&fields.nbt, facing, &c, 0)).unwrap_or_default();
        transfer::emit_chemical(host, level, pos, &out_sides, &mut tank, rate);
    }
    if creative {
        tank = held;
    }
    crate::comparator::report(host, level, pos, crate::comparator::from_contents(u128::from(tank.amount), u128::from(tank.capacity)));
    if crate::mb_screen::viewed(host.dimension(), pos) {
        let id = tank.chemical.clone().filter(|_| tank.amount > 0).unwrap_or_default();
        let gauge = crate::mb_screen::Tank {
            kind: if id.is_empty() { 0 } else { 2 },
            amount: tank.amount,
            capacity: tank.capacity,
            tint: if id.is_empty() { 0 } else { crate::chemical::tint(&id) },
            id,
        };
        let mut d = gauge.write();
        d.push(i32::from(creative));
        d.push(mode as i32);
        if let Some(s) = TANK_SIDES.get() {
            d.extend(crate::sides::menu_data(&fields.nbt, s));
        }
        d.resize(TANK_DATA, 0);
        fields.data[..TANK_DATA].copy_from_slice(&d);
    }
    tanks::write_chemicals(&mut fields.nbt, &[tank]);
    if fields == before {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
    } else {
        *event.entity = fields;
    }
}

/// The room left in the Mekanism fluid tank at `at`, if one is there (`getNeededAsInt`).
fn room_in_fluid_tank(host: &mut dyn ServerHost, level: LevelRef, at: [i32; 3]) -> Option<u32> {
    let block = level.block(&*host, at)?;
    let &(_, capacity) = FLUID_TANK_BLOCKS.get()?.iter().find(|(b, _)| *b == block)?;
    let data = host.block_entity(level, at).and_then(|e| e.data(&*host))?;
    let tank = tanks::read_fluids(&data, &[capacity]).remove(0);
    Some(tank.capacity.saturating_sub(tank.amount))
}

static FLUID_TANK_BLOCKS: OnceLock<Vec<(BlockKey, u32)>> = OnceLock::new();

/// A fluid tank's clicks (`BlockFluidTank.useItemOn`, `TileEntityFluidTank.onSneakRightClick`):
/// a fluid container fills from or empties into it; sneaking with an empty hand turns its
/// output down on or off.
struct FluidTankBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for FluidTankBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseItemOnEvent<'_>) -> Option<mod_api::InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        let level = player.level(&*host)?;
        if mod_api::fluid_util::interact_with_fluid_handler(host, player, click.hand, level, click.pos, None) {
            return Some(mod_api::InteractionResult::Success);
        }
        Some(mod_api::InteractionResult::TryWithEmptyHand)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<mod_api::InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        if player.entity().is_shift_key_down(&*host) != Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        let on = level.block_property(&*host, click.pos, "active").as_deref() == Some("true");
        host.set_block_property(click.pos, "active", if on { "false" } else { "true" });
        let at = [f64::from(click.pos[0]), f64::from(click.pos[1]), f64::from(click.pos[2])];
        let _ = level.play_sound(host, "minecraft:ui.button.click", at, mod_api::SoundSource::Blocks, 0.3, 1.0);
        Some(mod_api::InteractionResult::Success)
    }
}

/// Only chemical items go in a chemical tank's slots by hand.
struct TankSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for TankSlots {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main && event.slot < tank_slot::COUNT {
            event.may_place &= crate::chem_items::holds(event.stack).is_some();
        }
    }
}

/// The arms that pass the contents on (normal and push) and those that pull.
fn arms(nbt: &Compound) -> (Vec<Direction>, Vec<Direction>) {
    use crate::transporters::{connections, side_index, Connection};
    let types = connections(nbt);
    let of = |want: &[Connection]| Direction::ALL.into_iter().filter(|d| want.contains(&types[side_index(*d)])).collect();
    (of(&[Connection::Normal, Connection::Push]), of(&[Connection::Pull]))
}

/// A tube's pull: up to `rate` (and the room left) from each pull arm's block, of the chemical
/// it holds or any when empty.
fn pull_chemical(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut ChemicalTank, rate: u64) {
    for &side in sides {
        let room = (tank.capacity - tank.amount).min(rate);
        if room == 0 {
            return;
        }
        let at = transfer::offset(pos, side);
        if is(level, &*host, at, &TUBE_BLOCKS) {
            continue;
        }
        let Some(cap) = level.capability(host, &CHEMICAL, at, Some(side.opposite())) else { continue };
        let want = tank.chemical.clone().filter(|_| tank.amount > 0);
        let took: Result<Option<crate::chemical::ChemicalStack>, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, want.as_deref(), room)));
        if let Ok(Some(stack)) = took {
            tank.insert(&stack.id, stack.amount, false);
        }
    }
}

/// A pipe's pull, as a tube's.
fn pull_fluid(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut FluidTank, rate: u32) {
    for &side in sides {
        let room = (tank.capacity - tank.amount).min(rate);
        if room == 0 {
            return;
        }
        let at = transfer::offset(pos, side);
        if is(level, &*host, at, &PIPE_BLOCKS) {
            continue;
        }
        let Some(cap) = level.capability(host, &FLUIDS, at, Some(side.opposite())) else { continue };
        // The first fluid it holds that it gives and this pipe can take (`getTypeToExtract`).
        let held = tank.fluid.clone().filter(|_| tank.amount > 0);
        for i in 0..cap.size(host) {
            if cap.amount(host, i) == 0 {
                continue;
            }
            let Some(resource) = cap.resource(host, i) else { continue };
            let Some(key) = resource.fluid().key() else { continue };
            let id = key.id(&*host);
            if held.as_deref().is_some_and(|h| h != id) {
                continue;
            }
            let took: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, i, &resource, room)));
            let took = took.unwrap_or(0).min(room);
            if took > 0 {
                tank.insert(&id, took, false);
                break;
            }
        }
    }
}

/// The block's arm core half-size for the configurator, if it is a tube (small, 5 to 11 of 16)
/// or a pipe (large, 4 to 12) (`BlockSmallTransmitter`, `BlockLargeTransmitter`).
pub(crate) fn arm_core(block: BlockKey) -> Option<f64> {
    if TUBE_BLOCKS.get().is_some_and(|l| l.contains(&block)) {
        Some(0.1875)
    } else if PIPE_BLOCKS.get().is_some_and(|l| l.contains(&block)) {
        Some(0.25)
    } else {
        None
    }
}

/// A tube's push: other tubes down the gradient, anything else what it takes.
fn push_chemical(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut ChemicalTank, rate: u64) {
    let Some(chemical) = tank.chemical.clone().filter(|_| tank.amount > 0) else { return };
    let mut targets = Vec::new();
    for &side in sides {
        let at = transfer::offset(pos, side);
        let Some(cap) = level.capability(host, &CHEMICAL, at, Some(side.opposite())) else { continue };
        let tube = is(level, &*host, at, &TUBE_BLOCKS);
        let (amount, room) = if tube {
            match cap.contents(host, 0) {
                Some(s) if s.id != chemical && s.amount > 0 => continue,
                Some(s) => (s.amount, u64::MAX),
                None => (0, u64::MAX),
            }
        } else {
            (0, u64::MAX)
        };
        targets.push((cap, tube, amount, room));
    }
    if targets.is_empty() {
        return;
    }
    let shares = plan(tank.amount.min(rate), tank.amount, &targets.iter().map(|t| (t.1, t.2, t.3)).collect::<Vec<_>>());
    let mut moved = 0;
    let mut delivered = 0;
    for ((cap, tube, ..), share) in targets.iter().zip(shares) {
        if share == 0 {
            continue;
        }
        let went: Result<u64, ()> = host.transaction(|h, tx| Ok(cap.insert(h, tx, &chemical, share)));
        let went = went.unwrap_or(0).min(share);
        moved += went;
        if !tube {
            delivered += went;
        }
    }
    crate::readers::flowed(&*host, level, pos, delivered);
    tank.extract(moved, false);
}

/// A pipe's push, as a tube's.
fn push_fluid(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], tank: &mut FluidTank, rate: u32) {
    let Some(fluid) = tank.fluid.clone().filter(|_| tank.amount > 0) else { return };
    let Some(key) = host.fluid_key(&fluid) else { return };
    let resource = FluidResource::of(&FluidStack::new(key, 1));
    let mut targets = Vec::new();
    for &side in sides {
        let at = transfer::offset(pos, side);
        let Some(cap) = level.capability(host, &FLUIDS, at, Some(side.opposite())) else { continue };
        let pipe = is(level, &*host, at, &PIPE_BLOCKS);
        let amount = if pipe {
            let held = cap.resource(host, 0);
            if held.as_ref().is_some_and(|r| r != &resource) && cap.amount(host, 0) > 0 {
                continue;
            }
            u64::from(cap.amount(host, 0))
        } else {
            0
        };
        targets.push((cap, pipe, amount));
    }
    if targets.is_empty() {
        return;
    }
    let shares = plan(u64::from(tank.amount.min(rate)), u64::from(tank.amount), &targets.iter().map(|t| (t.1, t.2, u64::MAX)).collect::<Vec<_>>());
    let mut moved = 0u32;
    let mut delivered = 0u64;
    for ((cap, pipe, ..), share) in targets.iter().zip(shares) {
        let share = share.min(u64::from(u32::MAX)) as u32;
        if share == 0 {
            continue;
        }
        let went: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert_any(h, tx, &resource, share)));
        let went = went.unwrap_or(0).min(share);
        moved += went;
        if !pipe {
            delivered += u64::from(went);
        }
    }
    crate::readers::flowed(&*host, level, pos, delivered);
    tank.extract(moved);
}

fn any_chemical(_: usize, _: &str) -> bool {
    true
}

pub fn register(r: &mut dyn Registrar) {
    let mut tubes = Vec::new();
    let mut pipes = Vec::new();
    let mut holders: Vec<(String, Kind)> = Vec::new();
    for ((tier, capacity), pull) in TUBES.into_iter().zip(TUBE_PULL) {
        let id = format!("mekanism:{tier}_pressurized_tube");
        tubes.push(r.block_key(&id));
        holders.push((id, Kind::Tube { capacity, pull }));
    }
    for (tier, capacity, rate) in PIPES {
        let id = format!("mekanism:{tier}_mechanical_pipe");
        pipes.push(r.block_key(&id));
        holders.push((id, Kind::Pipe { capacity, rate }));
    }
    for (tier, capacity, rate) in CHEMICAL_TANKS {
        let id = format!("mekanism:{tier}_chemical_tank");
        // The tank as an item fills and empties in chemical slots (`ItemBlockChemicalTank`).
        crate::chem_items::add_tank(r.item_key(&id), capacity, tier == "creative");
        holders.push((id, Kind::ChemicalTank { capacity, rate, creative: tier == "creative" }));
    }
    let mut fluid_tanks = Vec::new();
    for (tier, capacity, rate) in FLUID_TANKS {
        let id = format!("mekanism:{tier}_fluid_tank");
        let block = r.block_key(&id);
        fluid_tanks.push((block, capacity));
        r.block_part(block, FluidTankBlock);
        holders.push((id, Kind::FluidTank { capacity, rate, creative: tier == "creative" }));
    }
    let _ = FLUID_TANK_BLOCKS.set(fluid_tanks);
    let _ = TUBE_BLOCKS.set(tubes);
    let _ = PIPE_BLOCKS.set(pipes);
    for (id, kind) in holders {
        let block = r.block_key(&id);
        let name = id.split(':').nth(1).unwrap_or(&id).to_owned();
        let be = r.block_entity_type(&name).blocks(&[id.as_str()]).build();
        match kind {
            Kind::Tube { capacity, .. } => {
                transfer::provide(r, &be, ChemicalPorts { capacities: vec![capacity], inputs: vec![0], outputs: vec![0], accepts: Box::new(any_chemical) });
            }
            Kind::ChemicalTank { capacity, .. } => {
                let sides = crate::sides::chem_config(&id).expect("chemical tank side configuration");
                transfer::provide_sided(r, block, &be, ChemicalPorts { capacities: vec![capacity], inputs: vec![0], outputs: vec![0], accepts: Box::new(any_chemical) }, sides);
                r.block_container(
                    &block,
                    mod_api::ModContainer {
                        slots: tank_slot::COUNT,
                        faces: std::array::from_fn(|_| vec![tank_slot::DRAIN, tank_slot::FILL]),
                        inputs: vec![tank_slot::DRAIN, tank_slot::FILL],
                        outputs: vec![tank_slot::DRAIN, tank_slot::FILL],
                        menu: Some(id.clone()),
                        ..Default::default()
                    },
                );
                // `setupIOConfig(ITEM, drainSlot, fillSlot, true)`, `FRONT_OUT_NO_EJECT`.
                let layout = crate::sides::ItemSlots { inputs: vec![tank_slot::DRAIN], outputs: vec![tank_slot::FILL], energy: crate::sides::NO_ENERGY, extra: None, pair: true, ..Default::default() };
                let items = crate::sides::provide(r, block, &be, layout, |_, _| false);
                let _ = TANK_SIDES.set(std::sync::Arc::new(crate::sides::BlockSides { items: Some(items), chem: crate::sides::chem_config_of(&id), ..Default::default() }));
                crate::use_prediction::open_menu(r, block);
                r.menu_part(&id, TankSlots);
            }
            Kind::Pipe { capacity, .. } | Kind::FluidTank { capacity, .. } => {
                if matches!(kind, Kind::FluidTank { .. }) {
                    // The container slots and screen (`FluidInventorySlot.input`, `OutputInventorySlot`).
                    r.block_container(
                        &block,
                        mod_api::ModContainer {
                            slots: 2,
                            faces: std::array::from_fn(|_| vec![0, 1]),
                            inputs: vec![0],
                            outputs: vec![1],
                            menu: Some(id.clone()),
                            ..Default::default()
                        },
                    );
                    crate::use_prediction::open_menu(r, block);
                }
                let mut fluids = ModFluidTanks::default();
                fluids.tanks = vec![capacity.min(i32::MAX as u32) as i32];
                fluids.faces = std::array::from_fn(|_| vec![0]);
                fluids.inputs = vec![0];
                fluids.outputs = vec![0];
                r.block_fluids(&block, fluids);
            }
        }
        r.block_entity_part(&be, Holder(kind)).expect("mekanism logistics type");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tubes_settle_and_feed_machines() {
        // A tube with 1000 next to an empty tube gives half the difference.
        assert_eq!(plan(1_000, 1_000, &[(true, 0, u64::MAX)]), vec![500]);
        // Never uphill.
        assert_eq!(plan(1_000, 100, &[(true, 600, u64::MAX)]), vec![0]);
        // A machine and a tube share the budget.
        assert_eq!(plan(100, 1_000, &[(false, 0, u64::MAX), (true, 0, u64::MAX)]).iter().sum::<u64>(), 100);
    }

    #[test]
    fn tiers_name_mekanism_blocks() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon/block");
        for (t, ..) in TUBES {
            assert!(root.join(format!("{t}_pressurized_tube.json")).exists());
        }
        for (t, ..) in PIPES {
            assert!(root.join(format!("{t}_mechanical_pipe.json")).exists());
        }
        for (t, ..) in CHEMICAL_TANKS {
            assert!(root.join(format!("{t}_chemical_tank.json")).exists());
        }
        for (t, ..) in FLUID_TANKS {
            assert!(root.join(format!("{t}_fluid_tank.json")).exists());
        }
    }

    #[test]
    fn dump_modes_void_as_mekanism() {
        // Dumping voids capacity / 400 a tick.
        assert_eq!(dumped(DumpMode::Dumping, 64_000, 64_000, 1_000), 160);
        assert_eq!(dumped(DumpMode::Dumping, 100, 64_000, 1_000), 100);
        // Dumping excess keeps 85%, voiding at most the tier's rate.
        assert_eq!(dumped(DumpMode::DumpingExcess, 64_000, 64_000, 1_000), 1_000);
        assert_eq!(dumped(DumpMode::DumpingExcess, 54_500, 64_000, 1_000), 100);
        assert_eq!(dumped(DumpMode::DumpingExcess, 50_000, 64_000, 1_000), 0);
        assert_eq!(dumped(DumpMode::Idle, 64_000, 64_000, 1_000), 0);
        assert_eq!(DumpMode::Dumping.next(), DumpMode::Idle);
        let mut nbt = Compound::new();
        assert_eq!(dump_mode(&nbt), DumpMode::Idle);
        nbt.insert("dumping".into(), mod_api::Tag::String("dumping_excess".into()));
        assert_eq!(dump_mode(&nbt), DumpMode::DumpingExcess);
        const { assert!(TANK_DATA < 120) };
    }
}
