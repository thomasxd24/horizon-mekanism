//! The modification station (`TileEntityModificationStation`, `GuiModificationStation`).
//!
//! With a module in its module slot and a MekaSuit piece or the Meka-Tool in its container slot,
//! it installs the whole module stack (as many as fit) after 10 ticks at 10 J a tick, if the item
//! supports the module and has room. Its screen lists what the item has installed, with icons
//! and a scroll bar ([`crate::widgets::module_list`]); Remove takes one of the selected module
//! out into the player's inventory, all of them with Shift held (`PacketRemoveModule`). As in
//! Mekanism, a module's settings are changed in the Module Tweaker (`tweaker.rs`), not here.
//! It takes energy through any face but the front, or from an energy
//! item in its energy slot. Redstone control (`canFunction`, the tab on the right) holds the
//! installing where it is.

use crate::modules::{self, Container, MODULES};
use crate::widgets::{self, ListItem, ListPress, inside, tr};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, ItemStack, LevelSide, MenuButtonEvent, ModContainer, ModEnergyBuffer, Registrar, Screen, ScreenClickEvent, ScreenDrawEvent,
    ScreenEvent, ServerHost, Tag,
};
use std::cell::{Cell, RefCell};

pub const ID: &str = "mekanism:modification_station";
/// `BASE_TICKS_REQUIRED` and `UsageConfig.modificationStation`; the buffer holds one operation
/// (`MachineEnergyContainer`).
pub const TICKS: i32 = 10;
pub fn usage() -> i64 {
    crate::config::usage::MODIFICATION_STATION.get()
}
pub fn capacity() -> i64 {
    usage() * i64::from(TICKS)
}
/// The most modules one item takes (a chestplate: ten kinds).
pub const ROWS: usize = 10;

pub(crate) mod slot {
    pub const MODULE: usize = 0;
    pub const CONTAINER: usize = 1;
    pub const ENERGY: usize = 2;
    pub const COUNT: usize = 3;
}

pub(crate) mod data {
    pub const ENERGY: usize = 0;
    pub const PROGRESS: usize = 2;
    /// Whether the last tick used energy (`usedEnergy`).
    pub const USED: usize = 3;
    pub const ROWS: usize = 4;
    /// The redstone control ([`crate::redstone::data`]).
    pub const REDSTONE: usize = ROWS + 4 * super::ROWS;
    pub const COUNT: usize = REDSTONE + 1;
}

/// Server buttons, each plus the module's index in [`MODULES`].
mod button {
    pub const REMOVE: i32 = 5_000;
    pub const REMOVE_ALL: i32 = 6_000;
}

const SCREEN_W: f32 = 176.0;
const SCREEN_H: f32 = 230.0;
const INVENTORY_Y: f32 = 148.0;
const SCREEN_SLOTS: [Option<[f32; 2]>; 3] = [Some([35.0, 118.0]), Some([125.0, 118.0]), Some([151.0, 21.0])];
const LIST: [f32; 4] = [28.0, 20.0, 120.0, 74.0];
const REMOVE: [f32; 4] = [28.0, 96.0, 120.0, 17.0];

thread_local! {
    /// `GuiModuleScrollList.selectedType`.
    static SELECTED: Cell<Option<&'static str>> = const { Cell::new(None) };
    static SCROLL: Cell<f32> = const { Cell::new(0.0) };
    /// How far down the scroll bar it is held.
    static HOLD: Cell<Option<i32>> = const { Cell::new(None) };
    static MOUSE: Cell<[f32; 2]> = const { Cell::new([-1.0, -1.0]) };
    static SHIFT: Cell<bool> = const { Cell::new(false) };
    /// The modules the last drawn list had.
    static LISTED: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    /// Which of the last drawn [`stops`] has the keyboard's focus.
    static FOCUSED: Cell<Option<usize>> = const { Cell::new(None) };
    /// What Tab went through on the last frame.
    static STOPS: RefCell<Vec<Stop>> = const { RefCell::new(Vec::new()) };
    /// The button to press at the next client tick, which may send.
    static PENDING: Cell<Option<i32>> = const { Cell::new(None) };
}

/// What the Tab key can reach (`isValidLeaf`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stop {
    Redstone,
    Security,
    Remove,
}

/// The controls Tab goes through, in the order `GuiMekanismTile.addGenericTabs` and
/// `GuiModificationStation.addGuiElements` add them: the tabs, then Remove while it is active.
fn stops(security: bool, remove: bool) -> Vec<Stop> {
    [(Stop::Redstone, true), (Stop::Security, security), (Stop::Remove, remove)].into_iter().filter(|(_, on)| *on).map(|(s, _)| s).collect()
}

/// The control with the keyboard's focus.
fn focused() -> Option<Stop> {
    STOPS.with_borrow(|s| s.get(FOCUSED.get()?).copied())
}

/// Notes what Tab goes through now; the focus stays on its control, or goes with it.
fn set_stops(now: Vec<Stop>) {
    let on = focused();
    FOCUSED.set(on.and_then(|on| now.iter().position(|s| *s == on)));
    STOPS.set(now);
}

/// One installed module as four menu data values: its table index plus one, the count, whether
/// it is enabled, and a spare.
pub fn pack(m: &modules::Installed) -> [i32; 4] {
    let Some(at) = modules::index_of(&m.id) else { return [0; 4] };
    [at as i32 + 1, i32::from(m.amount), i32::from(m.enabled), 0]
}

/// A row read back.
pub fn unpack(v: &[i32]) -> Option<ListItem> {
    let def = MODULES.get(usize::try_from(v[0] - 1).ok()?)?;
    Some(ListItem { def, amount: v[1].clamp(1, 255) as u8, enabled: v[2] & 1 != 0 })
}

fn listed(d: &[i32]) -> Vec<ListItem> {
    (0..ROWS).map_while(|i| unpack(d.get(data::ROWS + 4 * i..data::ROWS + 4 * i + 4)?)).collect()
}

/// The selected row, while the item still has that module.
fn selected(items: &[ListItem]) -> Option<usize> {
    let id = SELECTED.with(Cell::get)?;
    items.iter().position(|m| m.def.id == id)
}

/// `TileEntityModificationStation.removeModule`: what a button takes out of the item in the
/// container slot, and how many: at most what `room` says the player can hold.
pub fn press(c: &mut Container, id: i32, room: impl FnOnce(&'static str) -> u32) -> Option<(&'static str, u8)> {
    let (index, all) = if id >= button::REMOVE_ALL { (id - button::REMOVE_ALL, true) } else { (id - button::REMOVE, false) };
    let def = MODULES.get(usize::try_from(index).ok()?)?;
    let wanted = if all { c.count(def.id) } else { 1 };
    let taken = c.remove(def.id, wanted.min(room(def.id).min(255) as u8));
    (taken > 0).then_some((def.id, taken))
}

/// How many more of an item the main inventory (slots 0 to 35) holds, `max` to a slot: `held`
/// has each filled slot and, where it is the same item, its count (`PlayerInventoryWrapper.insert`).
pub fn room(held: impl IntoIterator<Item = (u32, Option<u32>)>, max: u32) -> u32 {
    let mut free = 36 * max;
    for (_, same) in held.into_iter().filter(|(slot, _)| *slot < 36) {
        free -= same.map_or(max, |n| n.min(max));
    }
    free
}

/// Notes whether Shift is held (Remove takes all), and takes a left press on the list, which
/// makes no sound (`MekanismWidget.playDownSound`).
pub fn pressed(event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) {
    if event.screen.menu != Some(ID) {
        return;
    }
    SHIFT.with(|s| s.set(event.modifiers & 1 != 0));
    FOCUSED.set(None);
    let at = [event.screen.mouse[0] - event.screen.rect[0], event.screen.mouse[1] - event.screen.rect[1]];
    if event.button == 0 && LISTED.with_borrow(|ids| list_click(ids, at)) {
        event.cancelled = true;
    }
}

/// A press on the list of `ids`; whether it was on it.
fn list_click(ids: &[&'static str], at: [f32; 2]) -> bool {
    match widgets::list_press(LIST, ids.len(), SCROLL.with(Cell::get), at) {
        Some(ListPress::Select(row)) => SELECTED.with(|s| s.set(row.map(|i| ids[i]))),
        Some(ListPress::Scroll(offset)) => HOLD.with(|h| h.set(Some(offset))),
        None => return false,
    }
    true
}

/// The server button Remove presses for module `id`.
fn remove_button(id: &str, all: bool) -> Option<i32> {
    Some(modules::index_of(id)? as i32 + if all { button::REMOVE_ALL } else { button::REMOVE })
}

/// Tab moves the keyboard's focus, back with Shift. Enter presses Remove, for all of the module
/// with Shift held (`event.hasShiftDown`); the tabs don't take it (`GuiInsetElement` is no
/// `AbstractButton`).
pub fn key_pressed(event: &mod_api::ScreenKeyPressedPreEvent<'_>) -> mod_api::Flow {
    if event.screen.menu != Some(ID) {
        return mod_api::Flow::Continue;
    }
    let shift = event.modifiers & 1 != 0;
    if event.key == "key.keyboard.tab" {
        FOCUSED.set(crate::gui::next_focus(STOPS.with_borrow(Vec::len), FOCUSED.get(), shift));
        return mod_api::Flow::Cancel;
    }
    if crate::gui::is_selection(event.key)
        && focused() == Some(Stop::Remove)
        && let Some(id) = SELECTED.get().filter(|id| LISTED.with_borrow(|ids| ids.contains(id)))
    {
        PENDING.set(remove_button(id, shift));
        return mod_api::Flow::Cancel;
    }
    mod_api::Flow::Continue
}

/// The station's owner and security mode as its block tells this client, which is what the
/// security tab shows; `None` without an owner, when there is no tab.
fn security(host: &dyn mod_api::ClientHost) -> Option<(u128, usize)> {
    let level = host.local_player()?.entity().level(host)?;
    let nbt = host.block_entity(level, crate::security_tab::shown_pos()?)?.data(host)?;
    let s = crate::personal::Security::read(&nbt);
    Some((s.owner?, s.mode.min(2)))
}

/// `OwnerDisplay.getOwnerName`: the player's name, or `<uuid>` when this client doesn't know it.
fn owner_name(host: &dyn mod_api::ClientHost, owner: u128) -> String {
    let known = host.client_session().client_tab_list().and_then(|l| l.entries.into_iter().find(|e| e.uuid == owner));
    known.map_or_else(
        || {
            let h = format!("{owner:032x}");
            format!("<{}-{}-{}-{}-{}>", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
        },
        |e| e.name,
    )
}

/// The tooltip of the focused tab and the tab it hangs under (`MekanismWidget.canDisplayTooltip`:
/// hovered or focused), the lines those the tab shows under the mouse.
fn focus_tooltip(host: &dyn mod_api::ClientHost, mode: usize, security: Option<(u128, usize)>) -> Option<([f32; 4], Vec<String>)> {
    match focused()? {
        Stop::Redstone => {
            let tab = crate::redstone::tab(SCREEN_W);
            Some((tab, vec![crate::redstone::tooltip(host, SCREEN_W, [tab[0], tab[1]], mode)?]))
        }
        Stop::Security => {
            let (owner, mode) = security?;
            let [x, _, w, h] = crate::security_tab::TAB;
            let lines = vec![
                tr(host, &format!("security.mekanism.{}.mode", crate::personal::MODES[mode])),
                crate::mb_screen::tr(host, "robit.mekanism.owner", &[&owner_name(host, owner)]),
            ];
            Some(([SCREEN_W + x, crate::security_tab::TAB[1], w, h], lines))
        }
        Stop::Remove => Some((REMOVE, vec![tr(host, "gui.mekanism.modification.remove.tooltip")])),
    }
}

/// Client tick: the button pressed with the keyboard.
pub fn client_tick(host: &mut dyn mod_api::ClientHost) {
    let Some(button) = PENDING.take() else { return };
    if let Some(menu) = host.screen_menu() {
        crate::gui::click_sound(host);
        menu.click_button(host, button);
    }
}

/// Dragging the list's scroll bar.
pub fn dragged(event: &mod_api::ScreenMouseDraggedPreEvent<'_>) -> mod_api::Flow {
    let Some(offset) = HOLD.with(Cell::get).filter(|_| event.screen.menu == Some(ID)) else { return mod_api::Flow::Continue };
    SCROLL.with(|s| s.set(widgets::scroll_drag(LIST, event.screen.mouse[1] - event.screen.rect[1], offset)));
    mod_api::Flow::Cancel
}

pub fn released() {
    HOLD.with(|h| h.set(None));
}

/// The wheel over the list.
pub fn scrolled(event: &mod_api::ScreenMouseScrolledPreEvent<'_>) -> mod_api::Flow {
    let at = [event.screen.mouse[0] - event.screen.rect[0], event.screen.mouse[1] - event.screen.rect[1]];
    if event.screen.menu != Some(ID) || !inside(at, LIST) {
        return mod_api::Flow::Continue;
    }
    SCROLL.with(|s| s.set(widgets::list_step(LIST[3], LISTED.with_borrow(Vec::len), s.get(), event.scroll[1])));
    mod_api::Flow::Cancel
}

/// Where the mouse is, for the list's hover.
pub fn frame(screen: &mod_api::ScreenView<'_>) {
    if screen.menu == Some(ID) {
        MOUSE.with(|m| m.set(screen.mouse));
    }
}

pub fn closed() {
    SELECTED.with(|s| s.set(None));
    SCROLL.with(|s| s.set(0.0));
    FOCUSED.set(None);
    STOPS.with_borrow_mut(Vec::clear);
    PENDING.set(None);
    LISTED.with_borrow_mut(Vec::clear);
    released();
}

fn energy_of(nbt: &Compound) -> i64 {
    match nbt.get(&"energy".into()) {
        Some(Tag::Long(v)) => *v,
        Some(Tag::Int(v)) => i64::from(*v),
        _ => 0,
    }
    .clamp(0, capacity())
}

fn int_of(nbt: &Compound, key: &str) -> i32 {
    match nbt.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

/// One tick of installing: the progress after, and the slots changed when a module went in.
pub fn install_step(module: &mut Option<ItemStack>, container: &mut Option<ItemStack>, energy: &mut i64, progress: &mut i32) -> bool {
    let (Some(m), Some(holder)) = (module.as_ref(), container.as_ref()) else {
        *progress = 0;
        return false;
    };
    let (Some(kind), Some(id)) = (modules::kind_of(holder), modules::module_type(m)) else {
        *progress = 0;
        return false;
    };
    let mut c = Container::of(holder);
    if *energy < usage() || !c.can_install(kind, &id) {
        *progress = 0;
        return false;
    }
    *energy -= usage();
    *progress += 1;
    if *progress < TICKS {
        return false;
    }
    *progress = 0;
    let have = m.count().min(255) as u8;
    let added = c.install(kind, &id, have);
    if added == 0 {
        return false;
    }
    *container = Some(modules::rewrite(holder, &c));
    let left = m.count() - u32::from(added);
    *module = if left == 0 { None } else { m.clone().shrink(u32::from(added)) };
    true
}

struct Station;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Station {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Station {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        nbt.insert("energy".into(), Tag::Long(0));
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(slot::COUNT), None);
        fields.data.resize(fields.data.len().max(data::COUNT), 0);
        let mut energy = energy_of(&fields.nbt);
        let mut progress = int_of(&fields.nbt, "progress");
        crate::machines::charge_from_slot(&*host, &mut fields.items, slot::ENERGY, &mut energy, capacity());
        // `if (canFunction())`: held by redstone, the progress stays where it is.
        let charged = energy;
        if crate::redstone::check_here(&*host, event.pos, &mut fields.nbt) {
            let (head, tail) = fields.items.split_at_mut(slot::CONTAINER);
            install_step(&mut head[slot::MODULE], &mut tail[0], &mut energy, &mut progress);
        }
        fields.nbt.insert("energy".into(), Tag::Long(energy));
        fields.nbt.insert("progress".into(), Tag::Int(progress));
        let c = fields.items[slot::CONTAINER].as_ref().map(Container::of).unwrap_or_default();
        let mut d = [0i32; data::COUNT];
        d[data::ENERGY..data::ENERGY + 2].copy_from_slice(&crate::machine::split_data(energy));
        d[data::PROGRESS] = progress;
        d[data::USED] = i32::from(energy < charged);
        for (i, m) in c.modules.iter().take(ROWS).enumerate() {
            d[data::ROWS + 4 * i..data::ROWS + 4 * i + 4].copy_from_slice(&pack(m));
        }
        d[data::REDSTONE] = crate::redstone::data(&fields.nbt);
        fields.data[..data::COUNT].copy_from_slice(&d);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        if crate::redstone::press(&mut fields.nbt, event.context.id) {
            *event.entity = fields;
            return;
        }
        fields.items.resize(fields.items.len().max(slot::COUNT), None);
        let Some(holder) = fields.items[slot::CONTAINER].clone() else { return };
        let mut c = Container::of(&holder);
        let Some(player) = host.player(event.context.player) else { return };
        let Some(held) = player.inventory_slots(&*host) else { return };
        let mut max = 1;
        let fits = |id: &'static str| {
            let Some(one) = modules::module_stack(id, 1) else { return 0 };
            max = host.max_stack_size(one.item()).unwrap_or(1).max(1);
            room(held.iter().map(|(slot, s)| (*slot, s.is_stackable_with(&one).then(|| s.count()))), max)
        };
        let Some((id, n)) = press(&mut c, event.context.id, fits) else { return };
        // A slot's worth at a time.
        let mut giving = u32::from(n);
        while giving > 0 {
            let some = giving.min(max);
            let Some(stack) = modules::module_stack(id, some) else { return };
            if player.give_stack(host, stack).is_err() {
                return;
            }
            giving -= some;
        }
        let mut left = modules::rewrite(&holder, &c);
        // `ModuleJetpackUnit.onRemoved`: hydrogen the units left can't hold is vented.
        if id == "mekanism:jetpack_unit" {
            let most = crate::gear::suit_hydrogen_capacity(&left);
            if crate::gear::hydrogen(&left) > most {
                left = crate::gear::with_hydrogen(&left, most);
            }
        }
        fields.items[slot::CONTAINER] = Some(left);
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen {
            width: SCREEN_W,
            height: SCREEN_H,
            slots: crate::machine::screen_slots(SCREEN_SLOTS.to_vec()),
            inventory_y: INVENTORY_Y,
            inventory_x: 8.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        if let Some(b) = crate::redstone::click(SCREEN_W, event.at, event.right) {
            return Some(b);
        }
        if event.right {
            return None;
        }
        let items = listed(event.data);
        if inside(event.at, REMOVE) {
            return remove_button(items[selected(&items)?].def.id, SHIFT.with(Cell::get));
        }
        // A controller's press; the mouse's was taken in `pressed`.
        list_click(&items.iter().map(|m| m.def.id).collect::<Vec<_>>(), event.at);
        None
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if event.data.len() >= data::COUNT {
            event.lines.extend(crate::redstone::tooltip(host, SCREEN_W, event.at, crate::redstone::shown(event.data[data::REDSTONE])));
            event.lines.extend(widgets::list_tooltip(host, LIST, &listed(event.data), SCROLL.with(Cell::get), event.at));
            if inside(event.at, REMOVE) {
                event.lines.push(tr(host, "gui.mekanism.modification.remove.tooltip"));
            }
            if inside(event.at, crate::machine_screen::ENERGY_TAB) {
                // `GuiEnergyTab(energyContainer, usedEnergy)`.
                let used = if event.data[data::USED] != 0 { usage() } else { 0 };
                let stored = crate::machine::join_data(event.data[data::ENERGY], event.data[data::ENERGY + 1]);
                for (key, amount) in [("gui.mekanism.using", used), ("gui.mekanism.needed", capacity() - stored)] {
                    event.lines.push(crate::mb_screen::tr(host, key, &[&crate::mb_screen::joules(amount.max(0) as u64)]));
                }
            }
            event.lines.extend(crate::gui::warning_tooltip(host, event.at, SCREEN_W, &warnings(event.data)));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < data::COUNT {
            return;
        }
        let [ox, oy] = event.origin;
        let kinds = [crate::gui::SlotKind::Input, crate::gui::SlotKind::Extra, crate::gui::SlotKind::Power];
        crate::gui::background(&mut *event.draw, event.origin, [SCREEN_W, SCREEN_H], &SCREEN_SLOTS, |i| kinds[i], [8.0, INVENTORY_Y]);
        let draw = &mut *event.draw;
        crate::redstone::draw_tab(draw, event.origin, SCREEN_W, crate::redstone::shown(d[data::REDSTONE]));
        // `GuiModificationStation`: the title right of the progress bar (`renderTitleTextWithOffset(24)`),
        // the inventory label 2 lower than vanilla's.
        crate::gui::title(draw, event.origin, &tr(host, "container.mekanism.modification_station"), [24.0, SCREEN_W], 6.0);
        crate::gui::inventory_label(draw, event.origin, &tr(host, "container.inventory"), [8.0, SCREEN_H - 94.0 + 2.0]);
        let p = (d[data::PROGRESS] as f32 / TICKS as f32).clamp(0.0, 1.0);
        crate::gui::progress_of(draw, "large_right", [ox + 65.0, oy + 123.0], p);
        let energy = crate::machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]) as f32;
        let bar = [ox + 156.0, oy + 40.0, 6.0, 54.0];
        crate::gui::power_bar(draw, bar, energy / capacity() as f32);
        let warnings = warnings(d);
        if !warnings.is_empty() {
            crate::gui::bar_warning(draw, bar, energy / capacity() as f32);
        }
        crate::gui::warning_tab(draw, event.origin, SCREEN_W, &warnings);
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        crate::gui::energy_tab(draw, at(crate::machine_screen::ENERGY_TAB));
        let items = listed(d);
        LISTED.with_borrow_mut(|ids| {
            ids.clear();
            ids.extend(items.iter().map(|m| m.def.id));
        });
        let row = selected(&items);
        let mouse = MOUSE.with(Cell::get);
        widgets::module_list(host, draw, at(LIST), &items, row, SCROLL.with(Cell::get), mouse);
        let security = security(host);
        set_stops(stops(security.is_some(), row.is_some()));
        let lit = focused() == Some(Stop::Remove) || inside(mouse, at(REMOVE));
        crate::gui::text_button(draw, at(REMOVE), &tr(host, "button.mekanism.remove"), row.is_some(), lit);
        if let Some((tab, lines)) = focus_tooltip(host, crate::redstone::shown(d[data::REDSTONE]), security)
            && !inside(mouse, at(tab))
        {
            let lines: Vec<_> = lines.into_iter().map(mod_api::Text::literal).collect();
            let _ = draw.gui_tooltip(&lines, [ox + tab[0], oy + tab[1] + tab[3]]);
        }
    }
}

/// `NOT_ENOUGH_ENERGY` on the power bar: less stored than a tick takes.
fn warnings(d: &[i32]) -> Vec<&'static str> {
    if crate::machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]) < usage() { vec!["no_energy"] } else { Vec::new() }
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    r.block_container(
        &block,
        ModContainer {
            slots: slot::COUNT,
            faces: std::array::from_fn(|_| vec![slot::ENERGY]),
            inputs: vec![slot::ENERGY],
            outputs: vec![],
            menu: Some(ID.to_owned()),
            ..Default::default()
        },
    );
    let cap = crate::energy::clamp_i32(capacity());
    // Energy in through every face but the front (`MachineEnergyContainer.input`, back only in
    // Mekanism's bounding layout; the station's other faces are its bounding blocks).
    let mut faces = [true; 6];
    // `Direction` numbers: down, up, north (the front, for a block facing north), south, west, east.
    faces[2] = false;
    r.block_energy(&block, ModEnergyBuffer { capacity: cap, max_insert: cap, max_extract: 0, insert_faces: faces, extract_faces: [false; 6], ..Default::default() });
    r.block_energy_facing(&block, "facing");
    let be = r.block_entity_type(&crate::mek_id(ID)).blocks(&[ID]).build();
    r.block_entity_part(&be, Station).expect("mekanism modification station type");
    crate::own_block_part(r, block, Station);
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slots_lie_in_the_panel() {
        crate::gui::assert_slots_inside("modification_station", [SCREEN_W, SCREEN_H], INVENTORY_Y, &SCREEN_SLOTS);
    }
    use modules::Kind;

    #[test]
    fn tab_goes_through_the_tabs_then_remove() {
        let step = |back| FOCUSED.set(crate::gui::next_focus(STOPS.with_borrow(Vec::len), FOCUSED.get(), back));
        set_stops(stops(true, true));
        assert_eq!(focused(), None);
        let round: Vec<_> = (0..4).map(|_| (step(false), focused()).1.unwrap()).collect();
        assert_eq!(round, [Stop::Redstone, Stop::Security, Stop::Remove, Stop::Redstone]);
        step(true);
        assert_eq!(focused(), Some(Stop::Remove));
        // It loses the focus with its module, and keeps it when the tab before it goes.
        set_stops(stops(false, true));
        assert_eq!((focused(), FOCUSED.get()), (Some(Stop::Remove), Some(1)));
        set_stops(stops(true, false));
        assert_eq!(focused(), None);
    }

    #[test]
    fn rows_pack_and_unpack() {
        let mut c = Container::default();
        c.install(Kind::Chest, "mekanism:jetpack_unit", 3);
        let packed = pack(&c.modules[0]);
        let row = unpack(&packed).unwrap();
        assert_eq!((row.def.id, row.amount, row.enabled), ("mekanism:jetpack_unit", 3, true));
        assert!(packed.iter().all(|v| (0..0x1_0000).contains(v)), "fits the menu's 16 bits");
        assert!(unpack(&[0, 0, 0, 0]).is_none());
    }

    #[test]
    fn remove_takes_one_or_all() {
        let mut c = Container::default();
        c.install(Kind::Tool, "mekanism:energy_unit", 2);
        c.install(Kind::Tool, "mekanism:excavation_escalation_unit", 1);
        let at = |id: &str| modules::index_of(id).unwrap() as i32;
        let (energy, dig) = (at("mekanism:energy_unit"), at("mekanism:excavation_escalation_unit"));
        assert_eq!(press(&mut c, 1, |_| 64), None);
        assert_eq!(press(&mut c, button::REMOVE + dig, |_| 0), None);
        assert_eq!(press(&mut c, button::REMOVE + dig, |_| 64), Some(("mekanism:excavation_escalation_unit", 1)));
        assert_eq!(press(&mut c, button::REMOVE + dig, |_| 64), None);
        // Only what fits comes out, the rest stays installed.
        assert_eq!(press(&mut c, button::REMOVE_ALL + energy, |_| 1), Some(("mekanism:energy_unit", 1)));
        assert_eq!(c.count("mekanism:energy_unit"), 1);
        assert_eq!(press(&mut c, button::REMOVE_ALL + energy, |_| 64), Some(("mekanism:energy_unit", 1)));
        assert!(c.modules.is_empty());
    }

    #[test]
    fn the_inventorys_room_counts_free_and_part_filled_slots() {
        assert_eq!(room([], 1), 36);
        assert_eq!(room((0..36).map(|i| (i, None)), 64), 0);
        // The armour and the off hand don't count.
        assert_eq!(room((1..41).map(|i| (i, None)), 1), 1);
        assert_eq!(room((0..36).map(|i| (i, (i == 3).then_some(60))), 64), 4);
        assert_eq!(room((0..36).map(|i| (i, Some(2))), 1), 0);
    }

    #[test]
    fn the_warning_is_for_less_than_a_ticks_energy() {
        let mut d = [0; data::COUNT];
        assert_eq!(warnings(&d), ["no_energy"]);
        d[..2].copy_from_slice(&crate::machine::split_data(usage()));
        assert!(warnings(&d).is_empty());
    }
}
