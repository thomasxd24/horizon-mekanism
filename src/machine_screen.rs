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
//! An upgrade put into a slot counts after 20 ticks, the install arrow filling meanwhile
//! (`TileComponentUpgrade`, `upgrade_install.rs`; the machines, factories, chemical machines,
//! liquifier and assemblicator).
//!
//! Adapted: Mekanism installs from its one input slot and uninstalls into an output slot; here
//! both slots hold installed upgrades, and Uninstall gives one of the selected kind back to the
//! inventory, with shift its whole stack (a shift-click). The redstone tab is `redstone.rs`'s: it shows
//! the saved mode (from the side data) and steps it. "Using" is the machine's energy per tick while
//! it runs (`lastEnergyUsed`), worked out from its upgrades.

use crate::machine::MachineDef;
use mod_api::{ClientHost, DrawContext, Flow, ItemStack, MenuClick, MouseButton};
use std::cell::{Cell, RefCell};

pub const ENERGY_TAB: [f32; 4] = [-26.0, 137.0, 26.0, 26.0];
/// `GuiUpgradeWindow`: 198 × (76 + one row of supported upgrades), 15 down, centred on the
/// screen ([`Spec::window`]).
const WINDOW_SIZE: [f32; 2] = [198.0, 94.0];
/// `GuiCloseButton`: 8 × 8 at (6, 6) of every window.
const CLOSE: [f32; 4] = [6.0, 6.0, 8.0, 8.0];
/// Inside the window: the installed list (`GuiUpgradeScrollList`), the readout
/// (`GuiInnerScreen`), the uninstall button and the two slots' item positions.
const LIST: [f32; 4] = [6.0, 18.0, 108.0, 50.0];
const READOUT: [f32; 4] = [114.0, 18.0, 59.0, 50.0];
const UNINSTALL: [f32; 4] = [115.0, 54.0, 56.0, 12.0];
const SLOTS: [[f32; 2]; 2] = [[176.0, 19.0], [176.0, 73.0]];
/// The install and uninstall arrows (`ProgressType.INSTALLING` 10 × 14, `UNINSTALLING` 12 × 12)
/// right of the readout, between the slots.
const INSTALLING: [f32; 4] = [176.0, 37.0, 10.0, 14.0];
const UNINSTALLING: [f32; 4] = [176.0, 58.0, 12.0, 12.0];
const ROW: f32 = 12.0;

/// Upgrade kinds, their lang key and most installable (`Upgrade.getMax`).
const KINDS: [(&str, &str, u32); 8] = [
    ("mekanism:speed", "upgrade.mekanism.speed", 8),
    ("mekanism:energy", "upgrade.mekanism.energy", 8),
    ("mekanism:filter", "upgrade.mekanism.filter", 1),
    ("mekanism:chemical", "upgrade.mekanism.chemical", 8),
    ("mekanism:muffling", "upgrade.mekanism.muffling", 1),
    ("mekanism:anchor", "upgrade.mekanism.anchor", 1),
    ("mekanism:stone_generator", "upgrade.mekanism.stone_generator", 1),
    ("mekanism:xp_containment", "upgrade.mekanism.xp_containment", 1),
];

/// A screen with this frame: a basic machine, a factory or a chemical machine.
#[derive(Clone, Copy)]
pub struct Spec {
    /// The block's path, for its title and the upgrades it takes.
    pub id: &'static str,
    /// Joules a tick of one process at base (the factory's machine's), for the energy tab.
    pub base_usage: u32,
    /// Its two upgrade menu slots; the same one twice for a block with one ([`Spec::single`]).
    pub upgrades: [usize; 2],
    pub width: f32,
    /// `titleLabelY` (6; a factory's 4).
    pub title_y: f32,
    /// `inventoryLabelX`/`inventoryLabelY` (8, imageHeight - 94).
    pub inventory_label: [f32; 2],
    /// Whether it has the energy tab (not the solar neutron activator).
    pub energy_tab: bool,
    /// Whether it has the redstone control tab (`supportsRedstone`; not the tractor beam).
    pub redstone: bool,
    /// `renderTitleTextWithOffset`: the title between these x (centred, or from the start with
    /// `true`) instead of centred on the whole width.
    pub title_span: Option<(f32, f32, bool)>,
}

impl Spec {
    /// A basic machine (`GuiElectricMachine`, 176 × 166).
    pub fn machine(def: &'static MachineDef) -> Self {
        Spec { id: def.id, base_usage: def.base_usage, upgrades: def.layout.slots().upgrades, width: 176.0, title_y: 6.0, inventory_label: [8.0, 72.0], energy_tab: true, redstone: true, title_span: None }
    }
    /// A chemical machine (`GuiMekanismTile` of its own size).
    pub fn chemical(def: &'static crate::chem_engine::ChemDef, width: f32, height: f32) -> Self {
        let id = def.id.rsplit(':').next().unwrap_or(def.id);
        Spec { id, base_usage: def.base_usage, upgrades: def.layout.upgrades, width, title_y: 6.0, inventory_label: [8.0, height - 94.0], energy_tab: def.power == crate::chem_engine::Power::Electric, redstone: true, title_span: None }
    }
    /// A block with one upgrade slot, shown as the window's first.
    pub fn single(id: &'static str, base_usage: u32, slot: usize, energy_tab: bool) -> Self {
        Spec { id, base_usage, upgrades: [slot, slot], width: 176.0, title_y: 6.0, inventory_label: [8.0, 72.0], energy_tab, redstone: true, title_span: None }
    }
    /// How many of the window's slots it uses.
    fn slot_count(&self) -> usize {
        if self.upgrades[0] == self.upgrades[1] { 1 } else { 2 }
    }
    fn upgrade_tab(&self) -> [f32; 4] {
        [self.width, 6.0, 26.0, 26.0]
    }
    fn window(&self) -> [f32; 4] {
        [((self.width - WINDOW_SIZE[0]) / 2.0).floor(), 15.0, WINDOW_SIZE[0], WINDOW_SIZE[1]]
    }
    fn in_window(&self, r: [f32; 4]) -> [f32; 4] {
        let w = self.window();
        [w[0] + r[0], w[1] + r[1], r[2], r[3]]
    }
}

type Frame = Spec;

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
    static SELECTED: Cell<usize> = const { Cell::new(0) };
    /// The install arrow's fill this frame, set by the screen's draw ([`installing`]).
    static INSTALLING_FILL: Cell<f32> = const { Cell::new(0.0) };
    /// Set by the machine's draw, taken by the overlay in the same frame.
    static THIS_FRAME: Cell<Option<Frame>> = const { Cell::new(None) };
    /// The machine screen the last frame showed (what clicks find).
    static SHOWN: Cell<Option<Frame>> = const { Cell::new(None) };
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
}

/// What the window sends from the next client tick: a slot click, or a menu button.
enum Pending {
    Click(MenuClick),
    Button(i32),
}

/// Menu buttons that uninstall one upgrade from the first or second upgrade slot
/// (`PacketRemoveUpgrade` without shift).
pub const UNINSTALL_ONE: [i32; 2] = [9980, 9981];

/// A press of [`UNINSTALL_ONE`] on the server: one upgrade leaves `items[upgrades[i]]` for the
/// player's inventory (back if it is full). True when the block changed.
pub fn press(host: &mut dyn mod_api::ServerHost, items: &mut [Option<ItemStack>], upgrades: [usize; 2], context: &mod_api::item::menu::MenuButtonContext) -> bool {
    let Some(i) = UNINSTALL_ONE.iter().position(|&b| b == context.id) else { return false };
    if i == 1 && upgrades[0] == upgrades[1] {
        return false;
    }
    let Some(Some(stack)) = items.get(upgrades[i]) else { return false };
    let Some(player) = host.player(context.player) else { return false };
    let mut one = stack.clone();
    if one.set_count(1).is_err() {
        return false;
    }
    if player.give_stack(host, one).is_err() {
        return false;
    }
    let slot = &mut items[upgrades[i]];
    let left = slot.as_ref().map_or(0, ItemStack::count).saturating_sub(1);
    if left == 0 {
        *slot = None;
    } else if let Some(s) = slot.as_mut() {
        let _ = s.set_count(left);
    }
    true
}

fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

fn tr(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
}

/// The upgrade kinds the block takes (`AttributeUpgradeSupport`: speed, energy, muffling; and
/// chemical for the machines that use a chemical per tick).
fn supported(id: &str) -> Vec<(&'static str, &'static str, u32)> {
    KINDS.into_iter().filter(|(k, _, _)| crate::machines::supports_upgrade(id, k)).collect()
}

/// The upgrade stacks in the machine's two upgrade slots, read from the open menu.
fn upgrade_stacks(host: &dyn ClientHost, spec: &Spec) -> [Option<ItemStack>; 2] {
    let slots = spec.upgrades;
    let menu = host.local_player().and_then(|p| p.container_menu(host));
    let n = spec.slot_count();
    let mut k = 0;
    slots.map(|i| {
        k += 1;
        if k > n { None } else { menu.and_then(|m| m.slot(host, i)).flatten() }
    })
}

/// Installed upgrades as (kind, count, menu slot), in Mekanism's order.
fn installed(host: &dyn ClientHost, spec: &Spec) -> Vec<(usize, u32, usize)> {
    let stacks = upgrade_stacks(host, spec);
    let slots = spec.upgrades;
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

/// The energy one process uses a tick while it runs, with the installed upgrades.
fn usage(host: &dyn ClientHost, spec: &Spec) -> i64 {
    let [a, b] = upgrade_stacks(host, spec);
    crate::energy::energy_per_tick(spec.base_usage, &crate::machines::upgrades_in(&[a, b], [0, 1], host))
}

/// The upgrade install arrow's fill (0 to 1) for this frame's window, from the screen's data
/// (`sides::shown_install`); call before [`draw`].
pub fn installing(fill: f32) {
    INSTALLING_FILL.with(|f| f.set(fill));
}

/// Draws the labels and the tabs (`screen_draw`, under the slots' items); `redstone` is the
/// redstone control mode.
pub fn draw(host: &dyn ClientHost, spec: Spec, draw: &mut dyn DrawContext, origin: [f32; 2], redstone: usize) {
    let [ox, oy] = origin;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    // `GuiMekanism.drawTitleText`: centred at y 6; the inventory label at (8, imageHeight - 94).
    // `id` is a path in `mekanism`, or a full id (a generator's).
    let title = tr(host, &match spec.id.split_once(':') {
        Some((ns, path)) => format!("block.{ns}.{path}"),
        None => format!("block.mekanism.{}", spec.id),
    });
    let w = draw.text_width(&title);
    let x = match spec.title_span {
        Some((start, _, true)) => start + 2.0,
        Some((start, end, false)) => start + (end - start - w) / 2.0,
        None => (spec.width - w) / 2.0,
    };
    draw.text(&title, [ox + x, oy + spec.title_y], crate::gui::TEXT, false);
    let [lx, ly] = spec.inventory_label;
    draw.text(&tr(host, "container.inventory"), [ox + lx, oy + ly], crate::gui::TEXT, false);
    if spec.energy_tab {
        crate::gui::energy_tab(draw, at(ENERGY_TAB));
    }
    crate::gui::side_tab(draw, at(spec.upgrade_tab()), false, crate::gui::tab_color::PLAIN, "mekanism:button/upgrade");
    if spec.redstone {
        crate::redstone::draw_tab(draw, origin, spec.width, redstone);
    }
    crate::security_tab::machine_screen();
    THIS_FRAME.with(|f| f.set(Some(spec)));
}

/// A press on the machine's own tabs (`screen_click`, `at` from the screen's top left).
pub fn click(spec: &Spec, at: [f32; 2], right: bool) -> Option<i32> {
    if inside(at, spec.upgrade_tab()) {
        OPEN.with(|o| o.set(!o.get()));
        return Some(crate::sides::button::NOTHING);
    }
    if !spec.redstone {
        return None;
    }
    crate::redstone::click(spec.width, at, right)
}

/// Tooltip lines for the tabs (`screen_tooltip`): `running` processes, `energy` of `max`.
pub fn tooltip(host: &dyn ClientHost, spec: &Spec, running: u32, energy: i64, max: i64, at: [f32; 2], redstone: usize) -> Vec<String> {
    if window_covers(spec, at) {
        // `GuiCloseButton`'s and the uninstall button's tooltips (`GuiUpgradeWindow`).
        if inside(at, spec.in_window(CLOSE)) {
            return vec![tr(host, "gui.mekanism.close")];
        }
        if inside(at, spec.in_window(UNINSTALL)) {
            return vec![tr(host, "gui.mekanism.upgrade.uninstall.tooltip")];
        }
        return Vec::new();
    }
    let arg = |key: &str, v: &str| tr(host, key).replace("%1$s", v).replace("%s", v);
    if spec.energy_tab && inside(at, ENERGY_TAB) {
        let using = usage(host, spec) * i64::from(running);
        return vec![
            arg("gui.mekanism.using", &crate::mb_screen::joules(using.max(0) as u64)),
            arg("gui.mekanism.needed", &crate::mb_screen::joules((max - energy).max(0) as u64)),
        ];
    }
    if inside(at, spec.upgrade_tab()) {
        return vec![tr(host, "gui.mekanism.upgrades")];
    }
    if !spec.redstone {
        return Vec::new();
    }
    crate::redstone::tooltip(host, spec.width, at, redstone).into_iter().collect()
}

/// Whether the open upgrade window is over `at` (then the tabs under it show no tooltip).
pub fn window_covers(spec: &Spec, at: [f32; 2]) -> bool {
    OPEN.with(Cell::get) && inside(at, spec.window())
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
    let win = at(frame.window());
    crate::gui::window(draw, win);
    let title = tr(host, "gui.mekanism.upgrades");
    let w = draw.text_width(&title);
    draw.text(&title, [win[0] + (win[2] - w) / 2.0, win[1] + 5.0], crate::gui::TEXT, false);
    let close = at(frame.in_window(CLOSE));
    if !draw.sprite("mekanism:button/close", [0.0, 0.0, 12.0, 12.0], close, None) {
        draw.text("x", [close[0] + 1.0, close[1]], crate::gui::TEXT, false);
    }
    // The installed list: an icon and the name a row.
    let list = at(frame.in_window(LIST));
    crate::gui::holder(draw, list);
    let installed = installed(host, &frame);
    let selected = SELECTED.with(Cell::get).min(installed.len().saturating_sub(1));
    let stacks = upgrade_stacks(host, &frame);
    for (row, (k, _, slot)) in installed.iter().enumerate().take(4) {
        let r = [list[0] + 1.0, list[1] + 1.0 + ROW * row as f32, list[2] - 2.0, ROW];
        if row == selected {
            draw.fill(r, 0xFF_89_89_89);
        }
        let index = frame.upgrades.iter().position(|s| s == slot).unwrap_or(0);
        if let Some(stack) = &stacks[index] {
            draw.item_stack(stack, [r[0] + 1.0, r[1] + 1.0], 10.0);
        }
        draw.text_scaled(&tr(host, KINDS[*k].1), [r[0] + 13.0, r[1] + 2.5], crate::gui::TEXT, false, 0.8);
    }
    // `GuiScrollList`'s bar, at its right edge (every kind fits, so it stays at the top).
    crate::gui::scroll_bar(draw, [list[0] + list[2] - 6.0, list[1] + 2.0, 4.0, list[3] - 4.0], 0.0);
    // The arrows: the install one fills over an install (`getScaledUpgradeProgress`, top to
    // bottom); the uninstall one stays empty, as Mekanism's does.
    let fill = INSTALLING_FILL.with(|f| f.replace(0.0));
    for (r, name) in [(INSTALLING, "installing"), (UNINSTALLING, "uninstalling")] {
        let p = at(frame.in_window(r));
        let _ = draw.sprite(&format!("mekanism:progress/{name}/empty"), [0.0, 0.0, r[2], r[3]], p, None);
        if name == "installing" && fill > 0.0 {
            let h = (r[3] * fill).round();
            let _ = draw.sprite("mekanism:progress/installing/full", [0.0, 0.0, r[2], h], [p[0], p[1], r[2], h], None);
        }
    }
    // The readout: the selected upgrade's name and amount, and the uninstall button.
    let lines = match installed.get(selected) {
        Some((k, n, _)) => {
            let amount = tr(host, "gui.mekanism.upgrades.amount").replace("%1$s", &n.to_string()).replace("%2$s", &KINDS[*k].2.to_string());
            vec![tr(host, KINDS[*k].1), amount]
        }
        None => vec![tr(host, "gui.mekanism.upgrades.no_selection")],
    };
    crate::mb_screen::inner_screen(draw, at(frame.in_window(READOUT)), &lines, 0.6);
    crate::mb_screen::button(draw, at(frame.in_window(UNINSTALL)), &tr(host, "gui.mekanism.upgrade.uninstall"), !installed.is_empty(), 0xFF_40_40_40);
    // The supported kinds, then the two slots with their items.
    let names: Vec<String> = supported(frame.id).iter().map(|(_, key, _)| tr(host, key)).collect();
    let supported_at = at(frame.in_window([6.0, 70.0, 0.0, 0.0]));
    draw.text_scaled(&tr(host, "gui.mekanism.upgrades.supported"), [supported_at[0], supported_at[1]], crate::gui::TEXT, false, 0.7);
    draw.text_scaled(&names.join(", "), [supported_at[0], supported_at[1] + 9.0], crate::gui::TEXT, false, 0.6);
    for (i, pos) in SLOTS.iter().enumerate().take(frame.slot_count()) {
        let p = at(frame.in_window([pos[0], pos[1], 16.0, 16.0]));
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
    if !inside(at, frame.window()) {
        return Flow::Continue;
    }
    if inside(at, frame.in_window(CLOSE)) {
        OPEN.with(|o| o.set(false));
        return Flow::Cancel;
    }
    let slots = frame.upgrades;
    let sneak = crate::side_screen::sneaking(host);
    for (i, pos) in SLOTS.iter().enumerate().take(frame.slot_count()) {
        if inside(at, frame.in_window([pos[0], pos[1], 16.0, 16.0])) {
            let click = if sneak {
                MenuClick::QuickMove { slot: slots[i] }
            } else {
                MenuClick::Pickup { slot: Some(slots[i]), button: if event.button == 1 { MouseButton::Right } else { MouseButton::Left } }
            };
            PENDING.with(|p| p.borrow_mut().push(Pending::Click(click)));
            return Flow::Cancel;
        }
    }
    let installed = installed(host, &frame);
    let list = frame.in_window(LIST);
    if inside(at, list) {
        let row = ((at[1] - list[1] - 1.0) / ROW).floor().max(0.0) as usize;
        if row < installed.len() {
            SELECTED.with(|s| s.set(row));
        }
    } else if inside(at, frame.in_window(UNINSTALL)) {
        let selected = SELECTED.with(Cell::get).min(installed.len().saturating_sub(1));
        // `PacketRemoveUpgrade`: one, or with shift every one of the kind.
        if let Some((_, _, slot)) = installed.get(selected) {
            let index = frame.upgrades.iter().position(|s| s == slot).unwrap_or(0);
            let pending = if sneak { Pending::Click(MenuClick::QuickMove { slot: *slot }) } else { Pending::Button(UNINSTALL_ONE[index]) };
            PENDING.with(|p| p.borrow_mut().push(pending));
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
        let mut slot_clicks = Vec::new();
        for c in clicks {
            match c {
                Pending::Click(c) => slot_clicks.push(c),
                Pending::Button(b) => {
                    let _ = menu.click_button(host, b);
                }
            }
        }
        if !slot_clicks.is_empty() {
            menu.click(host, &slot_clicks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chamber() -> Spec {
        Spec::machine(crate::machine::MACHINES.iter().find(|d| d.id == "enrichment_chamber").unwrap())
    }

    #[test]
    fn the_window_holds_its_parts() {
        let window = chamber().window();
        let contains = |r: [f32; 4]| r[0] >= 0.0 && r[1] >= 0.0 && r[0] + r[2] <= window[2] && r[1] + r[3] <= window[3];
        for r in [LIST, READOUT, UNINSTALL, CLOSE, INSTALLING, UNINSTALLING] {
            assert!(contains(r), "{r:?}");
        }
        for [x, y] in SLOTS {
            assert!(contains([x - 1.0, y - 1.0, 18.0, 18.0]));
        }
        // Mekanism centres it: (176 - 198) / 2 on a machine's screen.
        assert_eq!(window[0], -11.0);
    }

    #[test]
    fn the_upgrade_tab_toggles_the_window() {
        let spec = chamber();
        OPEN.with(|o| o.set(false));
        assert_eq!(click(&spec, [180.0, 10.0], false), Some(crate::sides::button::NOTHING));
        assert!(OPEN.with(Cell::get));
        assert_eq!(click(&spec, [90.0, 40.0], false), None);
        assert_eq!(click(&spec, [180.0, 10.0], false), Some(crate::sides::button::NOTHING));
        assert!(!OPEN.with(Cell::get));
        let wide = Spec { width: 210.0, ..spec };
        assert_eq!(click(&wide, [180.0, 10.0], false), None, "a wider screen has the tab further right");
        assert_eq!(click(&wide, [212.0, 10.0], false), Some(crate::sides::button::NOTHING));
        assert_eq!(click(&spec, [180.0, 140.0], true), Some(crate::redstone::button::PREVIOUS));
        closed();
    }

    #[test]
    fn chemical_upgrades_only_where_the_machine_takes_them() {
        let names = |id: &str| supported(id).iter().map(|k| k.0).collect::<Vec<_>>();
        assert_eq!(names("enrichment_chamber"), ["mekanism:speed", "mekanism:energy", "mekanism:muffling", "mekanism:xp_containment"]);
        assert!(names("purification_chamber").contains(&"mekanism:chemical"));
        assert_eq!(names("teleporter"), ["mekanism:anchor"]);
        assert_eq!(names("laser_tractor_beam"), ["mekanism:xp_containment"]);
        assert_eq!(Spec::single("dimensional_stabilizer", 0, 1, true).slot_count(), 1);
        assert_eq!(chamber().slot_count(), 2);
    }
}
