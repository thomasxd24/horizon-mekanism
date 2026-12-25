//! Moving chemicals and fluids: pressurized tubes, mechanical pipes, chemical tanks and fluid
//! tanks.
//!
//! Tubes and pipes join networks sharing one buffer (`networks.rs`), as universal cables do.
//! Machines and tanks push their outputs into them. Each arm has a mode, set with a sneaking
//! configurator click on it (`ConnectionType`): normal and push arms pass the network's
//! contents on, a pull arm takes from the block beside it instead (`BufferedResourceTransmitter
//! .pullFromAcceptors`), and a none arm does neither.

use crate::chemical::ChemicalTank;
use crate::networks::{self, Medium};
use crate::tanks::{self, FluidTank};
use crate::transfer;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, Compound, Direction, Host, LevelRef, LevelSide, ModFluidTanks, Registrar,
    ServerHost,
};
use crate::config::{CREATIVE, TIERS, tiers};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// The settings are read when used, as Mekanism's tiers read their `CachedLongValue`.

/// What a tube of `tier` holds and pulls a tick, mB (`TubeTier`).
pub fn tube(tier: usize) -> (u64, u64) {
    (tiers::TUBE_CAPACITY[tier].get() as u64, tiers::TUBE_PULL[tier].get() as u64)
}
fn tube_capacity(tier: usize) -> u64 {
    tube(tier).0
}
/// What a pipe of `tier` holds and pulls a tick, mB (`PipeTier`).
pub fn pipe(tier: usize) -> (u32, u32) {
    (tiers::PIPE_CAPACITY[tier].fluid_amount(), tiers::PIPE_PULL[tier].fluid_amount())
}
/// A chemical tank's capacity and output a tick, mB (`ChemicalTankTier`).
pub fn chemical_tank(tier: usize) -> (u64, u64) {
    (chemical_tank_capacity(tier), tiers::CHEMICAL_TANK_OUTPUT[tier].get() as u64)
}
/// `ChemicalTankTier.getCapacity`.
pub fn chemical_tank_capacity(tier: usize) -> u64 {
    tiers::CHEMICAL_TANK_CAPACITY[tier].get() as u64
}
/// A fluid tank's capacity and output a tick, mB (`FluidTankTier`).
pub fn fluid_tank(tier: usize) -> (u32, u32) {
    (tiers::FLUID_TANK_CAPACITY[tier].fluid_amount(), tiers::FLUID_TANK_OUTPUT[tier].fluid_amount())
}

/// Tube tiers: mB a tube holds and passes on each tick (`assumed`, PORT.md).
pub fn tubes() -> [(&'static str, u64); 4] {
    std::array::from_fn(|i| (TIERS[i], tube_capacity(i)))
}
/// Pipe tiers: mB a pipe holds, and mB it passes on each tick (Mekanism wiki, Mechanical Pipe).
pub fn pipes() -> [(&'static str, u32, u32); 4] {
    std::array::from_fn(|i| (TIERS[i], pipe(i).0, pipe(i).1))
}
/// Chemical tank tiers: capacity and output per tick, mB (Mekanism wiki, Chemical Tanks).
#[cfg(test)]
pub fn chemical_tanks() -> [(&'static str, u64, u64); 5] {
    std::array::from_fn(|i| (TIERS[i], chemical_tank(i).0, chemical_tank(i).1))
}
/// Fluid tank tiers: capacity and output per tick, mB (`assumed`, PORT.md).
pub fn fluid_tanks() -> [(&'static str, u32, u32); 5] {
    std::array::from_fn(|i| (TIERS[i], fluid_tank(i).0, fluid_tank(i).1))
}

static TUBE_BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();
static PIPE_BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();

/// What clients draw of a holder, to tell when it changed: a pipe's or tube's arms and
/// contents, a fluid tank's fluid in hundredths of its capacity.
fn client_tag(kind: Kind, nbt: &Compound) -> Option<Compound> {
    match kind {
        // The line's shared scale (`net_fill.rs`), as a network's `currentScale`.
        Kind::Tube(_) | Kind::Pipe(_) => {
            let mut tag = crate::transmitter_model::update_tag(nbt);
            if let Some((fill, id)) = crate::net_fill::read(nbt) {
                crate::transmitter_model::contents_tag(&mut tag, Some(&id), fill, crate::net_fill::UNIT, matches!(kind, Kind::Tube(_)));
            }
            Some(tag)
        }
        Kind::FluidTank(tier) => {
            let capacity = fluid_tank(tier).0;
            let t = tanks::read_fluids(nbt, &[capacity]).remove(0);
            let mut tag = Compound::new();
            if let Some(f) = t.fluid.filter(|_| t.amount > 0) {
                tag.insert("fluid".into(), mod_api::Tag::String(f.as_str().into()));
                let step = (u64::from(t.amount) * 100).div_ceil(u64::from(capacity.max(1)));
                tag.insert("step".into(), mod_api::Tag::Long(step as i64));
            }
            if let Some(valve) = crate::tank_valve::fluid(nbt) {
                tag.insert(crate::tank_valve::FLUID.into(), mod_api::Tag::String(valve.as_str().into()));
            }
            Some(tag)
        }
        Kind::ChemicalTank(_) => None,
    }
}

/// A holder and its tier.
#[derive(Clone, Copy)]
enum Kind {
    Tube(usize),
    Pipe(usize),
    ChemicalTank(usize),
    FluidTank(usize),
}

struct Holder(Kind);

#[mod_api::horizon_part]
impl mod_api::BlockPart for Holder {
    /// `BlockFluidTank.getLightEmission`: a tank holding a glowing fluid glows as it does.
    fn light_emission(&self, host: &dyn Host, event: &mut mod_api::LightEmissionEvent) -> Option<u8> {
        let Kind::FluidTank(tier) = self.0 else { return None };
        let capacity = fluid_tank(tier).0;
        let dim = event.dimension.key().to_string();
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let read = host
            .level(&dim)
            .and_then(|level| host.block_entity(level, pos))
            .and_then(|be| be.data(host))
            .map(|nbt| tank_light(host, &nbt, capacity));
        Some(read.unwrap_or_else(|| TANK_LIGHT.lock().unwrap().as_ref().and_then(|m| m.get(&(dim, pos)).copied()).unwrap_or(0)))
    }
}

/// Each fluid tank's light, by dimension and position, as its last tick (server) or draw
/// (client) saw it, for when its data can't be read.
type LightMap = HashMap<(String, [i32; 3]), u8>;
static TANK_LIGHT: Mutex<Option<LightMap>> = Mutex::new(None);

/// The light level of the fluid in a tank's data (`FluidType.getLightLevel`), 0 when empty.
fn tank_light(host: &dyn Host, nbt: &Compound, capacity: u32) -> u8 {
    let tank = tanks::read_fluids(nbt, &[capacity]).remove(0);
    tank.fluid
        .filter(|_| tank.amount > 0)
        .and_then(|f| host.fluid_key(&f))
        .and_then(|k| mod_api::HostFluidStates::fluid_states(host).type_properties(k))
        .map_or(0, |p| p.light_level.min(15))
}

/// When a tank emptied of a glowing fluid is relit, as a game time (`lightUpdateDelay`).
const RELIGHT_AT: &str = "relight_at";

#[derive(Debug, PartialEq, Eq)]
enum Relight {
    Now,
    At(i64),
    No,
}

/// `TileEntityFluidTank.checkLight`: a glowing fluid lights its tank at once, one that is gone
/// stops after `blockDeactivationDelay`, unless light is back by then.
fn relight(changed: bool, light: u8, due: Option<i64>, now: i64) -> Relight {
    match due {
        Some(at) if now >= at => Relight::Now,
        Some(_) => Relight::No,
        None if changed && light > 0 => Relight::Now,
        None if changed => Relight::At(now + crate::config::general::BLOCK_DEACTIVATION_DELAY.get()),
        None => Relight::No,
    }
}

/// Notes a tank's light; whether it changed.
fn note_light(dim: &str, pos: [i32; 3], light: u8) -> bool {
    let mut map = TANK_LIGHT.lock().unwrap();
    let map = map.get_or_insert_with(HashMap::new);
    let before = if light == 0 { map.remove(&(dim.to_owned(), pos)) } else { map.insert((dim.to_owned(), pos), light) };
    before.unwrap_or(0) != light
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Holder {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        match self.0 {
            Kind::Tube(_) | Kind::ChemicalTank(_) => tanks::write_chemicals(&mut nbt, &[ChemicalTank::default()]),
            Kind::Pipe(_) | Kind::FluidTank(_) => tanks::write_fluids(&mut nbt, &[FluidTank::default()]),
        }
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let tag = match self.0 {
            Kind::FluidTank(_) => Some(crate::visuals::tank_update_tag(&event.entity.nbt)),
            kind => client_tag(kind, &event.entity.nbt),
        };
        crate::security_tab::with_security(&event.entity.nbt, tag)
    }

    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        match self.0 {
            Kind::Tube(_) | Kind::Pipe(_) => crate::transmitter_model::submit_with_contents(host, event),
            Kind::FluidTank(tier) => {
                let capacity = fluid_tank(tier).0;
                note_light(host.dimension(), event.pos, tank_light(host, &event.entity.nbt, capacity));
                crate::visuals::tank_submit(host, event, capacity);
            }
            Kind::ChemicalTank(_) => {}
        }
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = event.entity.nbt.clone();
        let mut nbt = before.clone();
        match self.0 {
            Kind::Tube(tier) => {
                let capacity = tube_capacity(tier);
                let o = networks::tick(host, level, pos, Medium::Chemical, &nbt, capacity);
                Medium::Chemical.write(&mut nbt, o.resource.as_deref(), o.amount, capacity);
                crate::net_fill::save_smoothed(&mut nbt, o.fill, o.moved, o.id.as_deref());
            }
            Kind::ChemicalTank(tier) => {
                let (capacity, rate) = chemical_tank(tier);
                chemical_tank_tick(host, level, event, capacity, rate, tier == CREATIVE);
                return;
            }
            Kind::Pipe(tier) => {
                let capacity = u64::from(pipe(tier).0);
                let o = networks::tick(host, level, pos, Medium::Fluid, &nbt, capacity);
                Medium::Fluid.write(&mut nbt, o.resource.as_deref(), o.amount, capacity);
                crate::net_fill::save_smoothed(&mut nbt, o.fill, o.moved, o.id.as_deref());
            }
            Kind::FluidTank(tier) => {
                let ((capacity, rate), creative) = (fluid_tank(tier), tier == CREATIVE);
                let mut tank = tanks::held_fluids(&nbt, &[capacity]).remove(0);
                let held = tank.clone();
                crate::tank_valve::tick(level, pos, &mut nbt, held.amount);
                // `inputSlot.handleTank(outputSlot, editMode)`: the input slot's container fills
                // from or empties into the tank, as the edit mode says.
                let mode = crate::dynamic_tank::mode_of(&nbt);
                if event.entity.items.iter().any(Option::is_some) {
                    let mut items = event.entity.items.clone();
                    items.resize(items.len().max(2), None);
                    let mut c = crate::dynamic_tank::Contents { fluid: tank.fluid.clone().filter(|_| tank.amount > 0), chemical: None, amount: u64::from(tank.amount) };
                    if crate::dynamic_tank::handle_container(host, &mut items, &mut c, u64::from(capacity), mode) {
                        tank = FluidTank::new(capacity);
                        if c.amount > 0 && c.fluid.is_some() {
                            (tank.fluid, tank.amount) = (c.fluid, c.amount.min(u64::from(u32::MAX)) as u32);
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
                // `TileEntityFluidTank.checkLight`: a glowing fluid coming or going relights it.
                tanks::write_fluids(&mut nbt, &[tank]);
                let light = tank_light(&*host, &nbt, capacity);
                let now = level.game_time(&*host).unwrap_or(0);
                let due = match nbt.get(&RELIGHT_AT.into()) {
                    Some(mod_api::Tag::Long(at)) => Some(*at),
                    _ => None,
                };
                match relight(note_light(host.dimension(), pos, light), light, due, now) {
                    Relight::Now => {
                        nbt.remove(&RELIGHT_AT.into());
                        let _ = level.check_light(host, pos);
                    }
                    Relight::At(at) => {
                        nbt.insert(RELIGHT_AT.into(), mod_api::Tag::Long(at));
                    }
                    Relight::No => {}
                }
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
        if matches!(self.0, Kind::FluidTank(_)) {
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
        if matches!(self.0, Kind::FluidTank(_)) {
            return Some(mod_api::Screen {
                width: 176.0,
                height: 166.0,
                slots: crate::machine::screen_slots(FLUID_TANK_SLOTS.to_vec()),
                inventory_x: 8.0,
                inventory_y: 84.0,
                own_background: true,
                own_labels: true,
                ..Default::default()
            });
        }
        matches!(self.0, Kind::ChemicalTank(_)).then(|| {
            mod_api::Screen {
                width: 176.0,
                height: 166.0,
                slots: crate::machine::screen_slots(TANK_SLOTS.to_vec()),
                inventory_x: 8.0,
                inventory_y: 84.0,
                own_background: true,
                own_labels: true,
                ..Default::default()
            }
        })
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if matches!(self.0, Kind::FluidTank(_)) {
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
        if matches!(self.0, Kind::FluidTank(_)) {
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
        if matches!(self.0, Kind::FluidTank(_) | Kind::ChemicalTank(_)) {
            crate::gui::ARMOR_TANK.draw(&mut *event.draw, event.origin);
        }
        if matches!(self.0, Kind::FluidTank(_)) {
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
        // `GuiChemicalTank`: the title at y 6, the inventory label at (8, 72).
        crate::gui::title(draw, event.origin, &tr(&format!("block.{}", event.block.replacen(':', ".", 1)), &[]), [0.0, 176.0], 6.0);
        crate::gui::inventory_label(draw, event.origin, &tr("container.inventory", &[]), [8.0, 72.0]);
        // `GuiChemicalBar` at 42, 16, 116 × 10, filling to the right.
        let bar = [ox + 42.0, oy + 16.0, 116.0, 10.0];
        draw.fill(bar, 0xFF_37_37_37);
        crate::gui::tank_bar(bar, 0);
        let w = ((bar[2] - 2.0) * tank.fill()).round();
        if w > 0.0 {
            crate::gui::fill_with(draw, [bar[0] + 1.0, bar[1] + 1.0, w, bar[3] - 2.0], tank.look(), tank.tint);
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
        // `GuiMekanismTile.addSecurityTab`: the security tab at y 34 on the right edge.
        crate::security_tab::machine_screen();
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
    t.gauge(draw, at(FLUID_TANK_GAUGE), t.tint);
    crate::gui::tank(crate::dropper::FLUID_TANK);
    draw.sprite("mekanism:arrow/down", [0.0, 0.0, 8.0, 9.0], at([150.0, 38.0, 8.0, 9.0]), None);
    let tab = at(crate::dynamic_tank::MODE_TAB);
    crate::mb_screen::panel(draw, tab);
    let mode = crate::dynamic_tank::MODES[(d[FLUID_TANK_DATA - 1].max(0) as usize).min(2)];
    if !draw.sprite(&format!("mekanism:container_edit_mode/{mode}"), [0.0, 0.0, 18.0, 18.0], [tab[0] + 4.0, tab[1], 18.0, 18.0], None) {
        draw.text_scaled(&mode[..1].to_uppercase(), [tab[0] + 10.0, tab[1] + 5.0], 0xFF_40_40_40, false, 0.9);
    }
    // `GuiFluidTank`: the title at y 6, the inventory label at (8, 72).
    let title = crate::mb_screen::tr(host, &format!("block.{}", event.block.replacen(':', ".", 1)), &[]);
    crate::gui::title(draw, [ox, oy], &title, [0.0, 176.0], 6.0);
    crate::gui::inventory_label(draw, [ox, oy], &crate::mb_screen::tr(host, "container.inventory", &[]), [8.0, 72.0]);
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

/// `dumpExcessKeepRatio`.
pub fn keep_ratio() -> f64 {
    crate::config::general::DUMP_EXCESS_KEEP_RATIO.get()
}

/// How much a tank holding `amount` of `capacity` voids this tick (`ChemicalUtils.dump` with
/// `capacity / 400` and the tier's rate).
pub fn dumped(mode: DumpMode, amount: u64, capacity: u64, rate: u64) -> u64 {
    match mode {
        DumpMode::Idle => 0,
        DumpMode::Dumping => (capacity / 400).min(amount),
        DumpMode::DumpingExcess => {
            let keep = (capacity as f64 * keep_ratio()) as u64;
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
    let mut tank = tanks::held_chemicals(&fields.nbt, &[capacity]).remove(0);
    let held = tank.clone();
    if let Some(stack) = fields.items[tank_slot::DRAIN].clone()
        && let Some(chemical) = tank.chemical.clone().filter(|_| tank.amount > 0)
        && let Some((went, filled)) = crate::item_chemicals::pour(host, &stack, &chemical, tank.amount.min(rate))
    {
        fields.items[tank_slot::DRAIN] = Some(filled);
        tank.extract(went, false);
    }
    if let Some(stack) = fields.items[tank_slot::FILL].clone() {
        let want = tank.chemical.clone().filter(|_| tank.amount > 0);
        let room = tank.room().min(rate);
        if let Some((id, took, emptied)) = crate::item_chemicals::empty(host, &stack, room, |id| want.as_deref().is_none_or(|w| w == id)) {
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
    tanks::write_chemicals(&mut fields.nbt, std::slice::from_ref(&tank));
    crate::radiation::track(host, pos, &mut fields.nbt, std::slice::from_ref(&tank));
    if fields == before {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
    } else {
        *event.entity = fields;
    }
}

/// The room left in the Mekanism fluid tank at `at`, if one is there (`getNeededAsInt`).
fn room_in_fluid_tank(host: &mut dyn ServerHost, level: LevelRef, at: [i32; 3]) -> Option<u32> {
    let block = level.block(&*host, at)?;
    let capacity = fluid_tank(FLUID_TANK_BLOCKS.get()?.iter().position(|b| *b == block)?).0;
    let data = host.block_entity(level, at).and_then(|e| e.data(&*host))?;
    let tank = tanks::read_fluids(&data, &[capacity]).remove(0);
    Some(tank.capacity.saturating_sub(tank.amount))
}

/// The fluid tanks, by tier.
static FLUID_TANK_BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();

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
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main && event.slot < tank_slot::COUNT {
            event.may_place &= if event.slot == tank_slot::FILL { crate::item_chemicals::empties(host, event.stack) } else { crate::item_chemicals::fits(host, event.stack) };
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

pub fn register(r: &mut dyn Registrar) {
    let mut tubes = Vec::new();
    let mut pipes = Vec::new();
    let mut holders: Vec<(String, Kind)> = Vec::new();
    for (tier, name) in TIERS.into_iter().enumerate().take(CREATIVE) {
        let id = format!("mekanism:{name}_pressurized_tube");
        let block = r.block_key(&id);
        tubes.push(block);
        networks::add_member(Medium::Chemical, block, tier);
        holders.push((id, Kind::Tube(tier)));
    }
    for (tier, name) in TIERS.into_iter().enumerate().take(CREATIVE) {
        let id = format!("mekanism:{name}_mechanical_pipe");
        let block = r.block_key(&id);
        pipes.push(block);
        networks::add_member(Medium::Fluid, block, tier);
        holders.push((id, Kind::Pipe(tier)));
    }
    for (tier, name) in TIERS.into_iter().enumerate() {
        let id = format!("mekanism:{name}_chemical_tank");
        // The tank as an item fills and empties in chemical slots (`ItemBlockChemicalTank`).
        crate::chem_items::add_tank(r, &id, tier);
        holders.push((id, Kind::ChemicalTank(tier)));
    }
    let mut fluid_tanks = Vec::new();
    for (tier, name) in TIERS.into_iter().enumerate() {
        let id = format!("mekanism:{name}_fluid_tank");
        let block = r.block_key(&id);
        fluid_tanks.push(block);
        r.block_part(block, FluidTankBlock);
        holders.push((id, Kind::FluidTank(tier)));
    }
    let _ = FLUID_TANK_BLOCKS.set(fluid_tanks);
    let _ = TUBE_BLOCKS.set(tubes);
    let _ = PIPE_BLOCKS.set(pipes);
    for (id, kind) in holders {
        let block = r.block_key(&id);
        let name = id.split(':').nth(1).unwrap_or(&id).to_owned();
        let be = r.block_entity_type(&crate::mek_id(&name)).blocks(&[id.as_str()]).build();
        match kind {
            Kind::Tube(tier) => {
                transfer::provide_tube(r, &be, (tube_capacity, tier));
            }
            Kind::ChemicalTank(tier) => {
                let sides = crate::sides::chem_config(&id).expect("chemical tank side configuration");
                transfer::provide_tank(r, block, &be, (chemical_tank_capacity, tier), sides);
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
                crate::security_tab::secured(&be);
                r.menu_part(&id, TankSlots);
                crate::gui::ARMOR_TANK.declare(r, &id);
            }
            Kind::Pipe(tier) | Kind::FluidTank(tier) => {
                if matches!(kind, Kind::FluidTank(_)) {
                    crate::gui::ARMOR_TANK.declare(r, &id);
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
                    crate::security_tab::secured(&be);
                }
                if matches!(kind, Kind::Pipe(_)) {
                    networks::provide_sided(r, Medium::Fluid, &be, tier);
                }
                if matches!(kind, Kind::FluidTank(_)) {
                    crate::tank_valve::provide(r, &be, tier);
                }
                // The game's tank is declared once, so as large as it takes (it stops at
                // 1,000,000 mB); the two views above hold it to the tier's capacity.
                let mut fluids = ModFluidTanks::default();
                fluids.tanks = vec![i32::MAX];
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

    /// The advanced tier only: other tests read the others' defaults.
    #[test]
    fn a_changed_setting_changes_what_a_tank_holds() {
        for (setting, of) in [
            (&tiers::FLUID_TANK_CAPACITY[1], (|| u64::from(fluid_tank(1).0)) as fn() -> u64),
            (&tiers::FLUID_TANK_OUTPUT[1], || u64::from(fluid_tank(1).1)),
            (&tiers::CHEMICAL_TANK_CAPACITY[1], || chemical_tank(1).0),
            (&tiers::CHEMICAL_TANK_OUTPUT[1], || chemical_tank(1).1),
        ] {
            let before = of();
            setting.0.read(Some("4321"));
            let now = of();
            setting.0.read(None);
            assert_eq!((now, of()), (4_321, before), "{}", setting.0.path);
        }
    }

    #[test]
    fn tiers_name_mekanism_blocks() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon/block");
        for (t, ..) in tubes() {
            assert!(root.join(format!("{t}_pressurized_tube.json")).exists());
        }
        for (t, ..) in pipes() {
            assert!(root.join(format!("{t}_mechanical_pipe.json")).exists());
        }
        for (t, ..) in chemical_tanks() {
            assert!(root.join(format!("{t}_chemical_tank.json")).exists());
        }
        for (t, ..) in fluid_tanks() {
            assert!(root.join(format!("{t}_fluid_tank.json")).exists());
        }
    }

    #[test]
    fn a_tanks_light_goes_out_after_the_delay() {
        assert_eq!(relight(true, 15, None, 100), Relight::Now);
        assert_eq!(relight(true, 0, None, 100), Relight::At(160));
        assert_eq!(relight(false, 0, Some(160), 159), Relight::No);
        assert_eq!(relight(false, 0, Some(160), 160), Relight::Now);
        assert_eq!(relight(false, 0, None, 200), Relight::No);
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
