//! Redstone control (`IRedstoneControl`), as `TileEntityMekanism` runs it for every block with
//! `Attributes.REDSTONE`: a saved mode, DISABLED (ignored, the default), HIGH (runs while
//! powered), LOW (runs while unpowered) or PULSE (runs the tick the signal rises), checked as
//! `canFunction` before the block works. The block's signal is read each tick
//! (`hasNeighborSignal`) and kept as `powered`, which is last tick's signal for PULSE
//! (`redstoneLastTick`).
//!
//! The screen's tab (`GuiRedstoneControlTab`, at the screen's width, 137) shows the mode's icon,
//! its tooltip is the mode's name, and a left click sends [`button::NEXT`], a right click
//! [`button::PREVIOUS`] (`GuiInteraction.NEXT_REDSTONE_CONTROL` / `PREVIOUS_REDSTONE_CONTROL`).
//! The mode is saved as `redstone_control` (the configuration card copies it, a broken block
//! keeps it on its drop) and reaches the screen in the menu data, packed by [`data`].

use mod_api::{ClientHost, Compound, DrawContext, Host, LevelRef, Tag};

/// Where the mode is saved.
pub const KEY: &str = "redstone_control";
/// Last tick's signal.
const POWERED: &str = "powered";
/// `RedstoneControl`'s modes in order, as saved and in their lang keys.
pub const MODES: [&str; 4] = ["disabled", "high", "low", "pulse"];

/// Menu buttons of the redstone tab.
pub mod button {
    pub const NEXT: i32 = 9_990;
    pub const PREVIOUS: i32 = 9_991;
}

/// The saved mode's index in [`MODES`] (DISABLED when unset).
pub fn mode(nbt: &Compound) -> usize {
    match nbt.get(&KEY.into()) {
        Some(Tag::String(s)) => {
            let s = s.to_string_lossy();
            MODES.iter().position(|m| *m == s).unwrap_or(0)
        }
        _ => 0,
    }
}

pub fn set_mode(nbt: &mut Compound, mode: usize) {
    nbt.insert(KEY.into(), Tag::String(MODES[mode % MODES.len()].into()));
}

/// `isRedstoneActivated` for mode index `mode`.
pub fn can_function(mode: usize, powered: bool, was_powered: bool) -> bool {
    match mode {
        1 => powered,
        2 => !powered,
        3 => powered && !was_powered,
        _ => true,
    }
}

/// Whether the saved last-tick signal is on.
pub fn powered(nbt: &Compound) -> bool {
    matches!(nbt.get(&POWERED.into()), Some(Tag::Byte(1)))
}

/// This tick's check for a block whose saved data is `nbt`, getting `powered` now: keeps the
/// signal for the next tick and answers `canFunction`.
pub fn update(nbt: &mut Compound, powered_now: bool) -> bool {
    let was = powered(nbt);
    if was != powered_now {
        nbt.insert(POWERED.into(), Tag::Byte(i8::from(powered_now)));
    }
    can_function(mode(nbt), powered_now, was)
}

/// [`update`] with the block's own signal at `pos` (`hasNeighborSignal`).
pub fn check(host: &dyn Host, level: LevelRef, pos: [i32; 3], nbt: &mut Compound) -> bool {
    let now = level.has_neighbor_signal(host, pos);
    update(nbt, now)
}

/// [`check`] for a block in the host's current dimension; true when the level is not loaded.
pub fn check_here(host: &dyn mod_api::ServerHost, pos: [i32; 3], nbt: &mut Compound) -> bool {
    match host.level(host.dimension()) {
        Some(level) => check(host, level, pos, nbt),
        None => true,
    }
}

/// Applies a redstone tab press to the saved data; false when `id` is not one.
pub fn press(nbt: &mut Compound, id: i32) -> bool {
    let now = mode(nbt);
    match id {
        button::NEXT => set_mode(nbt, (now + 1) % MODES.len()),
        button::PREVIOUS => set_mode(nbt, (now + MODES.len() - 1) % MODES.len()),
        _ => return false,
    }
    true
}

/// The mode and signal for a menu data slot: mode + 4 × powered (fits a 16-bit slot).
pub fn data(nbt: &Compound) -> i32 {
    mode(nbt) as i32 | (i32::from(powered(nbt)) << 2)
}

/// The mode a menu data value from [`data`] shows.
pub fn shown(value: i32) -> usize {
    (value & 3) as usize
}

/// The tab's holder on a screen `width` wide (`GuiRedstoneControlTab`: `imageWidth`, 137).
pub fn tab(width: f32) -> [f32; 4] {
    [width, 137.0, 26.0, 26.0]
}

fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

/// Draws the tab with mode `mode`'s icon (`getOverlay`), the screen's top left at `origin`.
pub fn draw_tab(draw: &mut dyn DrawContext, origin: [f32; 2], width: f32, mode: usize) {
    let [x, y, w, h] = tab(width);
    let icon = format!("mekanism:redstone_control/{}", MODES[mode.min(3)]);
    crate::gui::side_tab(draw, [origin[0] + x, origin[1] + y, w, h], false, crate::gui::tab_color::REDSTONE, &icon);
}

/// A press at `at` on the tab: the menu button to send.
pub fn click(width: f32, at: [f32; 2], right: bool) -> Option<i32> {
    inside(at, tab(width)).then_some(if right { button::PREVIOUS } else { button::NEXT })
}

/// The tab's tooltip at `at`: the mode's name (`RedstoneControl.getTextComponent`).
pub fn tooltip(host: &dyn ClientHost, width: f32, at: [f32; 2], mode: usize) -> Option<String> {
    inside(at, tab(width)).then(|| {
        let key = format!("redstone_control.mekanism.{}", MODES[mode.min(3)]);
        host.translate(&key).unwrap_or(key)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_gate_as_mekanism() {
        for (p, w) in [(false, false), (true, false), (true, true), (false, true)] {
            assert!(can_function(0, p, w), "ignored always runs");
            assert_eq!(can_function(1, p, w), p);
            assert_eq!(can_function(2, p, w), !p);
            assert_eq!(can_function(3, p, w), p && !w);
        }
    }

    #[test]
    fn a_pulse_runs_one_tick() {
        let mut nbt = Compound::new();
        set_mode(&mut nbt, 3);
        assert!(!update(&mut nbt, false));
        assert!(update(&mut nbt, true), "the rising edge");
        assert!(!update(&mut nbt, true), "held high does nothing more");
        assert!(!update(&mut nbt, false));
        assert!(update(&mut nbt, true));
    }

    #[test]
    fn the_tab_cycles_both_ways_and_is_saved() {
        let mut nbt = Compound::new();
        assert_eq!(mode(&nbt), 0);
        assert!(press(&mut nbt, button::NEXT));
        assert_eq!(nbt.get(&KEY.into()), Some(&Tag::String("high".into())));
        assert!(press(&mut nbt, button::PREVIOUS));
        assert!(press(&mut nbt, button::PREVIOUS));
        assert_eq!(mode(&nbt), 3, "back from ignored is pulse");
        assert!(!press(&mut nbt, 5));
        update(&mut nbt, true);
        assert_eq!(shown(data(&nbt)), 3);
        assert_eq!(data(&nbt), 7);
    }

    #[test]
    fn clicks_on_the_tab() {
        assert_eq!(click(176.0, [180.0, 140.0], false), Some(button::NEXT));
        assert_eq!(click(176.0, [180.0, 140.0], true), Some(button::PREVIOUS));
        assert_eq!(click(176.0, [170.0, 140.0], false), None);
        assert_eq!(click(176.0, [180.0, 120.0], false), None);
    }
}
