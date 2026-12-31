//! The electric pump's and fluidic plenisher's screens (`GuiElectricPump`, `GuiFluidicPlenisher`):
//! the standard fluid gauge at 6,13, the down arrow at 32,39 between the container slots, the
//! inner screen at 54,23 (energy, the plenisher's "finished", the fluid stored or the pump's
//! last fluid), the power bar at 164,15 with its not-enough-energy warning, the pump's
//! no-room warning on the gauge, and the machine frame (`machine_screen.rs`): title, inventory
//! label, energy tab (using, needed), the upgrade window, the redstone and security tabs.

use crate::machine;
use crate::machine_screen::Spec;
use mod_api::{ClientHost, ScreenDrawEvent};

/// The slots each screen shows: input 28,20, output 28,51, energy 143,35; the upgrades live in
/// the upgrade window, so their real slots sit off the screen.
pub const SLOTS: [Option<[f32; 2]>; 5] = [Some([28.0, 20.0]), Some([28.0, 51.0]), Some([143.0, 35.0]), OFF, OFF];
const OFF: Option<[f32; 2]> = Some([-10_000.0, -10_000.0]);

/// Menu data: energy (2), capacity (2), tank fill (thousandths), progress, ticks a block, the
/// redstone control, then whether it ran this tick, flags ([`flag`]), and the tank.
pub const DATA: usize = 10 + crate::mb_screen::TANK;
pub const REDSTONE: usize = 7;

pub mod flag {
    /// The plenisher filled everything it could reach (`finishedCalc`).
    pub const FINISHED: i32 = 1;
    /// Less energy than a tick takes (`NOT_ENOUGH_ENERGY`).
    pub const NO_ENERGY: i32 = 2;
    /// The pump's tank can't take its next block (`NO_SPACE_IN_OUTPUT`).
    pub const NO_SPACE: i32 = 4;
}

const GAUGE: [f32; 4] = [6.0, 13.0, 18.0, 60.0];
const POWER_BAR: [f32; 4] = [164.0, 15.0, 6.0, 54.0];
const INNER: [f32; 4] = [54.0, 23.0, 80.0, 42.0];

/// The tail of the menu data after the eight common slots.
pub fn tail(running: bool, flags: i32, tank: &crate::mb_screen::Tank) -> Vec<i32> {
    let mut out = vec![i32::from(running), flags];
    out.extend(tank.write());
    out
}

/// A fluid tank as the screen shows it; `fallback` names the pump's last fluid when empty.
pub fn shown(fluid: Option<&str>, amount: u32, capacity: u32, fallback: Option<&str>) -> crate::mb_screen::Tank {
    match fluid.filter(|_| amount > 0).or(fallback) {
        Some(id) => crate::mb_screen::Tank {
            kind: 1,
            amount: u64::from(amount),
            capacity: u64::from(capacity),
            tint: crate::chem_machines::fluid_tint(id),
            id: id.to_owned(),
        },
        None => crate::mb_screen::Tank { capacity: u64::from(capacity), ..Default::default() },
    }
}

pub fn spec(id: &'static str, base_usage: u32) -> Spec {
    Spec { id: id.rsplit(':').next().unwrap_or(id), base_usage, upgrades: [3, 4], width: 176.0, height: 166.0, title_y: 5.0, inventory_label: [8.0, 74.0], energy_tab: true, redstone: true, title_span: None }
}

struct Shown {
    energy: i64,
    max: i64,
    redstone: usize,
    running: bool,
    flags: i32,
    tank: crate::mb_screen::Tank,
}

fn read(d: &[i32]) -> Option<Shown> {
    if d.len() < DATA {
        return None;
    }
    Some(Shown {
        energy: machine::join_data(d[0], d[1]),
        max: machine::join_data(d[2], d[3]),
        redstone: crate::redstone::shown(d[REDSTONE]),
        running: d[8] != 0,
        flags: d[9],
        tank: crate::mb_screen::Tank::read(&d[10..DATA])?,
    })
}

pub fn click(spec: &Spec, event: &mod_api::ScreenClickEvent<'_>) -> Option<i32> {
    crate::machine_screen::click(spec, event.at, event.right)
}

pub fn tooltip(host: &dyn ClientHost, spec: &Spec, event: &mut mod_api::ScreenTooltipEvent<'_>) {
    let Some(v) = read(event.data) else { return };
    event.lines.extend(crate::machine_screen::tooltip(host, spec, u32::from(v.running), v.energy, v.max, event.at, v.redstone));
    if crate::machine_screen::window_covers(spec, event.at) || !event.lines.is_empty() {
        return;
    }
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    if crate::mb_screen::inside(event.at, GAUGE) {
        if v.tank.amount == 0 {
            event.lines.push(tr("gui.mekanism.empty", &[]));
        } else {
            event.lines.push(format!("{}: {} mB", v.tank.name(host), crate::mb_screen::format(v.tank.amount)));
        }
        return;
    }
    let warnings = warnings(v.flags);
    event.lines.extend(crate::gui::warning_tooltip(host, event.at, 176.0, &warnings));
    crate::gui::screen_tooltip(host, event);
}

pub fn draw(host: &dyn ClientHost, spec: Spec, plenisher: bool, event: &mut ScreenDrawEvent<'_>) {
    let Some(v) = read(event.data) else { return };
    let [ox, oy] = event.origin;
    let kinds = [crate::gui::SlotKind::Input, crate::gui::SlotKind::Output, crate::gui::SlotKind::Power, crate::gui::SlotKind::Normal, crate::gui::SlotKind::Normal];
    crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &SLOTS, |i| kinds[i], [8.0, 84.0]);
    let draw = &mut *event.draw;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    v.tank.gauge(draw, at(GAUGE), v.tank.tint | 0xFF_00_00_00);
    crate::gui::tank(crate::dropper::FLUID_TANK);
    if v.flags & flag::NO_SPACE != 0 {
        warn(draw, at(GAUGE));
    }
    crate::gui::power_bar(draw, at(POWER_BAR), (v.energy as f64 / v.max.max(1) as f64) as f32);
    crate::gui::retip(crate::gui::Tip::Energy(v.energy.max(0) as u64, v.max.max(0) as u64));
    if v.flags & flag::NO_ENERGY != 0 {
        warn(draw, at(POWER_BAR));
    }
    draw.sprite("mekanism:arrow/down", [0.0, 0.0, 8.0, 9.0], [ox + 32.0, oy + 39.0, 8.0, 9.0], None);
    let mut lines = vec![crate::mb_screen::joules(v.energy.max(0) as u64)];
    if plenisher {
        let yes = tr(if v.flags & flag::FINISHED != 0 { "boolean.mekanism.yes" } else { "boolean.mekanism.no" }, &[]);
        lines.push(tr("gui.mekanism.finished", &[&yes]));
    }
    lines.push(match (v.tank.kind, v.tank.amount) {
        (0, _) => tr("gui.mekanism.no_fluid", &[]),
        (_, 0) => v.tank.name(host),
        (_, n) => tr("generic.mekanism.stored.mb", &[&v.tank.name(host), &crate::mb_screen::format(n)]),
    });
    crate::mb_screen::inner_screen(draw, at(INNER), &lines, 0.8);
    crate::gui::warning_tab(draw, event.origin, 176.0, &warnings(v.flags));
    crate::machine_screen::draw(host, spec, draw, event.origin, v.redstone);
}

/// The warning tab's issues (`WarningType`'s lines).
fn warnings(flags: i32) -> Vec<&'static str> {
    let mut out = Vec::new();
    if flags & flag::NO_SPACE != 0 {
        out.push("no_space");
    }
    if flags & flag::NO_ENERGY != 0 {
        out.push("no_energy");
    }
    out
}

/// `GuiElement.warning`: the element framed in the warning colour.
fn warn(draw: &mut dyn mod_api::DrawContext, r: [f32; 4]) {
    let c = 0xFF_FF_38_3C;
    draw.fill([r[0], r[1], r[2], 1.0], c);
    draw.fill([r[0], r[1] + r[3] - 1.0, r[2], 1.0], c);
    draw.fill([r[0], r[1], 1.0, r[3]], c);
    draw.fill([r[0] + r[2] - 1.0, r[1], 1.0, r[3]], c);
}
