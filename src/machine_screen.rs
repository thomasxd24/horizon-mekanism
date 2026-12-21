//! The frame around a basic machine's screen, as `GuiMekanismTile` and `GuiElectricMachine` build
//! it: the title centred, the inventory label at (8, 72), the energy info tab on the left edge
//! (`GuiEnergyTab`, -26, 137), and on the right edge the upgrade tab (`GuiUpgradeWindowTab`,
//! 176, 6), the security tab (34, `security_tab.rs`) and the redstone control tab
//! (`GuiRedstoneControlTab`, 176, 137). The side and transporter configuration tabs are
//! `side_screen.rs`'s, on the left edge.
//!
//! The upgrade slots are not on the screen, as in Mekanism: the upgrade tab opens the upgrade
//! window (`GuiUpgradeWindow`) over the screen, with the installed upgrades, the selected one's
//! amount, the supported ones, and the two upgrade slots as virtual slots (`GuiVirtualSlot`): a
//! click there is a click on the real menu slot, sent from the next client tick. Horizon lays a
//! block's screen out once when it opens, so the real slots sit far off the screen (not hidden:
//! Horizon refuses clicks on hidden slots) and the window draws over everything from
//! `screen_render_post`, swallowing the clicks that land on it.
//!
//! Adapted: Mekanism installs an upgrade over time from its one input slot and uninstalls into an
//! output slot; here both slots hold installed upgrades, and Uninstall moves the selected kind's
//! stack back to the inventory (a shift-click). The redstone tab shows Mekanism's default,
//! ignored, which is what the port's machines do. "Using" is the machine's energy per tick while
//! it runs (`lastEnergyUsed`), worked out from its upgrades.

use crate::machine::{data, MachineDef};
use mod_api::{ClientHost, DrawContext, Flow, ItemStack, MenuClick, MouseButton};
use std::cell::{Cell, RefCell};

pub const ENERGY_TAB: [f32; 4] = [-26.0, 137.0, 26.0, 26.0];
pub const UPGRADE_TAB: [f32; 4] = [176.0, 6.0, 26.0, 26.0];
pub const REDSTONE_TAB: [f32; 4] = [176.0, 137.0, 26.0, 26.0];
/// `GuiUpgradeWindow`: centred, 15 down, 198 × (76 + one row of supported upgrades).
pub const WINDOW: [f32; 4] = [-11.0, 15.0, 198.0, 94.0];
/// Inside the window: the installed list (`GuiUpgradeScrollList`), the readout
/// (`GuiInnerScreen`), the uninstall button and the two slots' item positions.
const LIST: [f32; 4] = [6.0, 18.0, 108.0, 50.0];
const READOUT: [f32; 4] = [114.0, 18.0, 59.0, 50.0];
const UNINSTALL: [f32; 4] = [115.0, 54.0, 56.0, 12.0];
const SLOTS: [[f32; 2]; 2] = [[176.0, 19.0], [176.0, 73.0]];
const ROW: f32 = 12.0;

/// Upgrade kinds, their lang key and most installable (`Upgrade.getMax`).
const KINDS: [(&str, &str, u32); 4] = [
    ("mekanism:speed", "upgrade.mekanism.speed", 8),
    ("mekanism:energy", "upgrade.mekanism.energy", 8),
    ("mekanism:chemical", "upgrade.mekanism.chemical", 8),
    ("mekanism:muffling", "upgrade.mekanism.muffling", 4),
];

/// What this frame's machine screen told the overlay.
#[derive(Clone, Copy)]
struct Frame {
    def: &'static MachineDef,
}

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
    static SELECTED: Cell<usize> = const { Cell::new(0) };
    /// Set by the machine's draw, taken by the overlay in the same frame.
    static THIS_FRAME: Cell<Option<Frame>> = const { Cell::new(None) };
    /// The machine screen the last frame showed (what clicks find).
    static SHOWN: Cell<Option<Frame>> = const { Cell::new(None) };
    static PENDING: RefCell<Vec<MenuClick>> = const { RefCell::new(Vec::new()) };
}

fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

fn in_window(r: [f32; 4]) -> [f32; 4] {
    [WINDOW[0] + r[0], WINDOW[1] + r[1], r[2], r[3]]
}

fn tr(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
}

/// The upgrade kinds `def` takes (`TileEntityElectricMachine`: speed, energy, muffling; and
/// chemical for the machines that use a chemical per tick).
fn supported(def: &MachineDef) -> Vec<(&'static str, &'static str, u32)> {
    KINDS.into_iter().filter(|(k, _, _)| *k != "mekanism:chemical" || def.chemical_upgrades).collect()
}

/// The upgrade stacks in the machine's two upgrade slots, read from the open menu.
fn upgrade_stacks(host: &dyn ClientHost, def: &MachineDef) -> [Option<ItemStack>; 2] {
    let slots = def.layout.slots().upgrades;
    let menu = host.local_player().and_then(|p| p.container_menu(host));
    slots.map(|i| menu.and_then(|m| m.slot(host, i)).flatten())
}

/// Installed upgrades as (kind, count, menu slot), in Mekanism's order.
fn installed(host: &dyn ClientHost, def: &MachineDef) -> Vec<(usize, u32, usize)> {
    let stacks = upgrade_stacks(host, def);
    let slots = def.layout.slots().upgrades;
    let mut out: Vec<(usize, u32, usize)> = Vec::new();
    for (stack, slot) in stacks.iter().zip(slots) {
        let Some(stack) = stack else { continue };
        let Some(kind) = crate::machines::upgrade_type(host, stack) else { continue };
        let Some(k) = KINDS.iter().position(|(id, _, _)| *id == kind) else { continue };
        match out.iter_mut().find(|e| e.0 == k) {
            Some(e) => e.1 += stack.count(),
            None => out.push((k, stack.count(), slot)),
        }
    }
    out.sort_by_key(|e| e.0);
    out
}

/// The energy the machine uses a tick while it runs, with its upgrades.
fn usage(host: &dyn ClientHost, def: &MachineDef) -> i64 {
    let slots = def.layout.slots();
    let mut items = vec![None; slots.count];
    let [a, b] = upgrade_stacks(host, def);
    items[slots.upgrades[0]] = a;
    items[slots.upgrades[1]] = b;
    def.energy_per_tick(&crate::machines::upgrades_in(&items, slots.upgrades, host))
}

/// Draws the labels and the tabs (`screen_draw`, under the slots' items).
pub fn draw(host: &dyn ClientHost, def: &'static MachineDef, draw: &mut dyn DrawContext, origin: [f32; 2]) {
    let [ox, oy] = origin;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    // `GuiMekanism.drawTitleText`: centred at y 6; the inventory label at (8, imageHeight - 94).
    let title = tr(host, &format!("block.mekanism.{}", def.id));
    let w = draw.text_width(&title);
    draw.text(&title, [ox + (176.0 - w) / 2.0, oy + 6.0], crate::gui::TEXT, false);
    draw.text(&tr(host, "container.inventory"), [ox + 8.0, oy + 72.0], crate::gui::TEXT, false);
    crate::gui::energy_tab(draw, at(ENERGY_TAB));
    crate::gui::side_tab(draw, at(UPGRADE_TAB), false, crate::gui::tab_color::PLAIN, "mekanism:button/upgrade");
    crate::gui::side_tab(draw, at(REDSTONE_TAB), false, crate::gui::tab_color::REDSTONE, "mekanism:redstone_control/disabled");
    crate::security_tab::machine_screen();
    THIS_FRAME.with(|f| f.set(Some(Frame { def })));
}

/// A press on the machine's own tabs (`screen_click`, `at` from the screen's top left).
pub fn click(at: [f32; 2]) -> Option<i32> {
    if inside(at, UPGRADE_TAB) {
        OPEN.with(|o| o.set(!o.get()));
        return Some(crate::sides::button::NOTHING);
    }
    None
}

/// Tooltip lines for the tabs (`screen_tooltip`).
pub fn tooltip(host: &dyn ClientHost, def: &MachineDef, d: &[i32], at: [f32; 2]) -> Vec<String> {
    if OPEN.with(Cell::get) && inside(at, WINDOW) {
        return Vec::new();
    }
    let arg = |key: &str, v: &str| tr(host, key).replace("%1$s", v).replace("%s", v);
    if inside(at, ENERGY_TAB) && d.len() >= data::COUNT {
        let energy = crate::machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]);
        let max = crate::machine::join_data(d[data::MAX_ENERGY], d[data::MAX_ENERGY + 1]);
        let using = if d[data::PROGRESS] > 0 { usage(host, def) } else { 0 };
        return vec![
            arg("gui.mekanism.using", &crate::mb_screen::joules(using.max(0) as u64)),
            arg("gui.mekanism.needed", &crate::mb_screen::joules((max - energy).max(0) as u64)),
        ];
    }
    if inside(at, UPGRADE_TAB) {
        return vec![tr(host, "gui.mekanism.upgrades")];
    }
    if inside(at, REDSTONE_TAB) {
        return vec![tr(host, "redstone_control.mekanism.disabled")];
    }
    Vec::new()
}

/// Draws the upgrade window over the screen when it is open (`screen_render_post`).
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderPostEvent<'_>) {
    let frame = THIS_FRAME.with(|f| f.take());
    SHOWN.with(|s| s.set(frame));
    let Some(frame) = frame else { return };
    if !OPEN.with(Cell::get) {
        return;
    }
    let [ox, oy, _, _] = event.screen.rect;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let draw = &mut *event.draw;
    let win = at(WINDOW);
    crate::gui::window(draw, win);
    let title = tr(host, "gui.mekanism.upgrades");
    let w = draw.text_width(&title);
    draw.text(&title, [win[0] + (win[2] - w) / 2.0, win[1] + 5.0], crate::gui::TEXT, false);
    // The installed list: an icon and the name a row.
    let list = at(in_window(LIST));
    crate::gui::holder(draw, list);
    let installed = installed(host, frame.def);
    let selected = SELECTED.with(Cell::get).min(installed.len().saturating_sub(1));
    let stacks = upgrade_stacks(host, frame.def);
    for (row, (k, _, slot)) in installed.iter().enumerate().take(4) {
        let r = [list[0] + 1.0, list[1] + 1.0 + ROW * row as f32, list[2] - 2.0, ROW];
        if row == selected {
            draw.fill(r, 0xFF_89_89_89);
        }
        let index = frame.def.layout.slots().upgrades.iter().position(|s| s == slot).unwrap_or(0);
        if let Some(stack) = &stacks[index] {
            draw.item_stack(stack, [r[0] + 1.0, r[1] + 1.0], 10.0);
        }
        draw.text_scaled(&tr(host, KINDS[*k].1), [r[0] + 13.0, r[1] + 2.5], crate::gui::TEXT, false, 0.8);
    }
    // The readout: the selected upgrade's name and amount, and the uninstall button.
    let lines = match installed.get(selected) {
        Some((k, n, _)) => {
            let amount = tr(host, "gui.mekanism.upgrades.amount").replace("%1$s", &n.to_string()).replace("%2$s", &KINDS[*k].2.to_string());
            vec![tr(host, KINDS[*k].1), amount]
        }
        None => vec![tr(host, "gui.mekanism.upgrades.no_selection")],
    };
    crate::mb_screen::inner_screen(draw, at(in_window(READOUT)), &lines, 0.6);
    crate::mb_screen::button(draw, at(in_window(UNINSTALL)), &tr(host, "gui.mekanism.upgrade.uninstall"), !installed.is_empty(), 0xFF_40_40_40);
    // The supported kinds, then the two slots with their items.
    let names: Vec<String> = supported(frame.def).iter().map(|(_, key, _)| tr(host, key)).collect();
    let supported_at = at(in_window([6.0, 70.0, 0.0, 0.0]));
    draw.text_scaled(&tr(host, "gui.mekanism.upgrades.supported"), [supported_at[0], supported_at[1]], crate::gui::TEXT, false, 0.7);
    draw.text_scaled(&names.join(", "), [supported_at[0], supported_at[1] + 9.0], crate::gui::TEXT, false, 0.6);
    for (i, pos) in SLOTS.iter().enumerate() {
        let p = at(in_window([pos[0], pos[1], 16.0, 16.0]));
        crate::gui::slot_frame(draw, [p[0], p[1]], crate::gui::SlotKind::Normal);
        if let Some(stack) = &stacks[i] {
            draw.gui_draw_item_with(stack, [p[0], p[1]], None);
        }
        if inside(event.screen.mouse, p) {
            draw.fill(p, 0x80_FF_FF_FF);
        }
    }
}

/// A press while the window is open: on a virtual slot it is that slot's click, on the list it
/// selects, on Uninstall it moves the stack out; the window takes every press on it.
pub fn clicked(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    let Some(frame) = SHOWN.with(Cell::get) else { return Flow::Continue };
    if !OPEN.with(Cell::get) {
        return Flow::Continue;
    }
    let [ox, oy, _, _] = event.screen.rect;
    let [mx, my] = event.screen.mouse;
    let at = [mx - ox, my - oy];
    if !inside(at, WINDOW) {
        return Flow::Continue;
    }
    let slots = frame.def.layout.slots().upgrades;
    let sneak = crate::side_screen::sneaking(host);
    for (i, pos) in SLOTS.iter().enumerate() {
        if inside(at, in_window([pos[0], pos[1], 16.0, 16.0])) {
            let click = if sneak {
                MenuClick::QuickMove { slot: slots[i] }
            } else {
                MenuClick::Pickup { slot: Some(slots[i]), button: if event.button == 1 { MouseButton::Right } else { MouseButton::Left } }
            };
            PENDING.with(|p| p.borrow_mut().push(click));
            return Flow::Cancel;
        }
    }
    let installed = installed(host, frame.def);
    let list = in_window(LIST);
    if inside(at, list) {
        let row = ((at[1] - list[1] - 1.0) / ROW).floor().max(0.0) as usize;
        if row < installed.len() {
            SELECTED.with(|s| s.set(row));
        }
    } else if inside(at, in_window(UNINSTALL)) {
        let selected = SELECTED.with(Cell::get).min(installed.len().saturating_sub(1));
        if let Some((_, _, slot)) = installed.get(selected) {
            PENDING.with(|p| p.borrow_mut().push(MenuClick::QuickMove { slot: *slot }));
        }
    }
    Flow::Cancel
}

/// The screen closed: the next one opens without the window, as in Mekanism.
pub fn closed() {
    OPEN.with(|o| o.set(false));
    SELECTED.with(|s| s.set(0));
    SHOWN.with(|s| s.set(None));
}

/// Sends the clicks the window took.
pub fn client_tick(host: &mut dyn ClientHost) {
    let clicks = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    if clicks.is_empty() {
        return;
    }
    if let Some(menu) = host.local_player().and_then(|p| p.container_menu(&*host)) {
        menu.click(host, &clicks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_holds_its_parts() {
        let contains = |outer: [f32; 4], r: [f32; 4]| r[0] >= 0.0 && r[1] >= 0.0 && r[0] + r[2] <= outer[2] && r[1] + r[3] <= outer[3];
        for r in [LIST, READOUT, UNINSTALL] {
            assert!(contains(WINDOW, r), "{r:?}");
        }
        for [x, y] in SLOTS {
            assert!(contains(WINDOW, [x - 1.0, y - 1.0, 18.0, 18.0]));
        }
        // Mekanism centres it on the 176-wide screen.
        assert_eq!(WINDOW[0] * 2.0 + WINDOW[2], 176.0);
    }

    #[test]
    fn the_upgrade_tab_toggles_the_window() {
        OPEN.with(|o| o.set(false));
        assert_eq!(click([180.0, 10.0]), Some(crate::sides::button::NOTHING));
        assert!(OPEN.with(Cell::get));
        assert_eq!(click([90.0, 40.0]), None);
        assert_eq!(click([180.0, 10.0]), Some(crate::sides::button::NOTHING));
        assert!(!OPEN.with(Cell::get));
    }

    #[test]
    fn chemical_upgrades_only_where_the_machine_takes_them() {
        let names = |id: &str| supported(crate::machine::MACHINES.iter().find(|d| d.id == id).unwrap()).iter().map(|k| k.0).collect::<Vec<_>>();
        assert_eq!(names("enrichment_chamber"), ["mekanism:speed", "mekanism:energy", "mekanism:muffling"]);
        assert!(names("purification_chamber").contains(&"mekanism:chemical"));
    }
}
