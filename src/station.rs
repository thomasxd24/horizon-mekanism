//! The modification station (`TileEntityModificationStation`, `GuiModificationStation`,
//! `GuiModuleScreen`).
//!
//! With a module in its module slot and a MekaSuit piece or the Meka-Tool in its container slot,
//! it installs the whole module stack (as many as fit) after 10 ticks at 10 J a tick, if the item
//! supports the module and has room. Its screen lists what the item has installed; a selected
//! module can be switched on or off, set to follow the mode key, have its settings stepped
//! (left click forward, right click back) and be taken out (one, or all with a right click) into
//! the player's inventory. It takes energy through any face but the front, or from an energy
//! item in its energy slot. Redstone control (`canFunction`, the tab on the right) holds the
//! installing where it is.
//!
//! Adapted: Mekanism's screen scrolls a module list with item icons and sliders; here the list is
//! text and every setting a button. The colour of the colour modulation unit isn't editable.

use crate::modules::{self, Cfg, Container, MODULES};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, ItemStack, LevelSide, MenuButtonEvent, ModContainer, ModEnergyBuffer, Registrar, Screen, ScreenClickEvent, ScreenDrawEvent,
    ScreenEvent, ServerHost, Tag,
};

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
    pub const SELECTED: usize = 3;
    pub const ROWS: usize = 4;
    /// The redstone control ([`crate::redstone::data`]).
    pub const REDSTONE: usize = ROWS + 4 * super::ROWS;
    pub const COUNT: usize = REDSTONE + 1;
}

mod button {
    pub const ENABLED: i32 = 100;
    pub const MODE_KEY: i32 = 101;
    pub const SETTING: i32 = 102;
    pub const REMOVE: i32 = 105;
    /// Added to a detail button's id for a right click.
    pub const BACK: i32 = 10;
}

const SCREEN_W: f32 = 176.0;
const SCREEN_H: f32 = 230.0;
const INVENTORY_Y: f32 = 148.0;
const SCREEN_SLOTS: [Option<[f32; 2]>; 3] = [Some([7.0, 18.0]), Some([7.0, 62.0]), Some([7.0, 124.0])];

/// The settings the screen shows for a module with `amount` installed, in its config order.
pub fn shown(def: &modules::Def, amount: u8) -> Vec<&'static Cfg> {
    def.configs.iter().filter(|c| c.present(amount) && !matches!(c, Cfg::Color { .. })).collect()
}

/// One installed module as four menu data values: its table index plus one, the count, the
/// enabled and mode-key flags, and up to three settings in three bits each.
pub fn pack(m: &modules::Installed, c: &Container) -> [i32; 4] {
    let Some(at) = modules::index_of(&m.id) else { return [0; 4] };
    let def = &MODULES[at];
    let flags = i32::from(m.enabled) | (i32::from(m.mode_key) << 1);
    let mut settings = 0i32;
    for (i, cfg) in shown(def, m.amount).iter().take(3).enumerate() {
        let v = c.setting(&m.id, cfg.name()).unwrap_or(0).min(7) as i32;
        settings |= v << (3 * i);
    }
    [at as i32 + 1, i32::from(m.amount), flags, settings]
}

/// A row read back: the module, the count, enabled, mode key, and its settings' choices.
pub fn unpack(v: &[i32]) -> Option<(&'static modules::Def, u8, bool, bool, Vec<usize>)> {
    let def = MODULES.get(usize::try_from(v[0] - 1).ok()?)?;
    let amount = v[1].clamp(1, 255) as u8;
    let settings = (0..3).map(|i| ((v[3] >> (3 * i)) & 7) as usize).collect();
    Some((def, amount, v[2] & 1 != 0, v[2] & 2 != 0, settings))
}

/// Button rectangles (x, y, w, h) by id: the rows, then the selected module's controls.
fn buttons(rows: usize) -> Vec<(i32, [f32; 4])> {
    let mut out: Vec<(i32, [f32; 4])> = (0..rows.min(ROWS)).map(|i| (i as i32, [30.0, 18.0 + 8.0 * i as f32, 139.0, 8.0])).collect();
    for (i, id) in [button::ENABLED, button::MODE_KEY, button::SETTING, button::SETTING + 1, button::SETTING + 2, button::REMOVE].into_iter().enumerate() {
        let (col, row) = (i % 2, i / 2);
        out.push((id, [30.0 + 70.0 * col as f32, 101.0 + 14.0 * row as f32, 69.0, 13.0]));
    }
    out
}

pub fn button_at(rows: usize, at: [f32; 2], right: bool) -> Option<i32> {
    let id = buttons(rows).into_iter().find(|(_, [x, y, w, h])| at[0] >= *x && at[0] < x + w && at[1] >= *y && at[1] < y + h).map(|(id, _)| id)?;
    Some(if right && id >= button::ENABLED { id + button::BACK } else { id })
}

/// What a button does to the item in the container slot: the container after, and how many of
/// which module come out.
pub fn press(c: &mut Container, selected: &mut usize, id: i32) -> Option<(String, u8)> {
    if (0..ROWS as i32).contains(&id) {
        if (id as usize) < c.modules.len() {
            *selected = id as usize;
        }
        return None;
    }
    let m = c.modules.get(*selected)?.clone();
    let (base, back) = if id >= button::ENABLED + button::BACK { (id - button::BACK, true) } else { (id, false) };
    match base {
        button::ENABLED => {
            c.set_enabled(&m.id, !m.enabled);
        }
        button::MODE_KEY => {
            c.set_mode_key(&m.id, !m.mode_key);
        }
        b if (button::SETTING..button::SETTING + 3).contains(&b) => {
            let def = m.def()?;
            let cfg = *shown(def, m.amount).get((b - button::SETTING) as usize)?;
            c.cycle(&m.id, cfg.name(), if back { -1 } else { 1 });
        }
        button::REMOVE => {
            let n = if back { m.amount } else { 1 };
            let taken = c.remove(&m.id, n);
            if *selected >= c.modules.len() {
                *selected = c.modules.len().saturating_sub(1);
            }
            return Some((m.id, taken));
        }
        _ => {}
    }
    None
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
        if crate::redstone::check_here(&*host, event.pos, &mut fields.nbt) {
            let (head, tail) = fields.items.split_at_mut(slot::CONTAINER);
            install_step(&mut head[slot::MODULE], &mut tail[0], &mut energy, &mut progress);
        }
        fields.nbt.insert("energy".into(), Tag::Long(energy));
        fields.nbt.insert("progress".into(), Tag::Int(progress));
        let c = fields.items[slot::CONTAINER].as_ref().map(Container::of).unwrap_or_default();
        let selected = (int_of(&fields.nbt, "selected").max(0) as usize).min(c.modules.len().saturating_sub(1));
        let mut d = [0i32; data::COUNT];
        d[data::ENERGY..data::ENERGY + 2].copy_from_slice(&crate::machine::split_data(energy));
        d[data::PROGRESS] = progress;
        d[data::SELECTED] = selected as i32;
        for (i, m) in c.modules.iter().take(ROWS).enumerate() {
            d[data::ROWS + 4 * i..data::ROWS + 4 * i + 4].copy_from_slice(&pack(m, &c));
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
        let mut selected = int_of(&fields.nbt, "selected").max(0) as usize;
        let out = press(&mut c, &mut selected, event.context.id);
        if let Some((id, n)) = out {
            if n == 0 {
                return;
            }
            let Some(player) = host.player(event.context.player) else { return };
            let Some(stack) = modules::module_stack(&id, u32::from(n)) else { return };
            if player.give_stack(host, stack).is_err() {
                return;
            }
        }
        fields.items[slot::CONTAINER] = Some(modules::rewrite(&holder, &c));
        fields.nbt.insert("selected".into(), Tag::Int(selected as i32));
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
        let rows = (0..ROWS).take_while(|i| event.data.get(data::ROWS + 4 * i).is_some_and(|v| *v > 0)).count();
        button_at(rows, event.at, event.right)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if event.data.len() >= data::COUNT {
            event.lines.extend(crate::redstone::tooltip(host, SCREEN_W, event.at, crate::redstone::shown(event.data[data::REDSTONE])));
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
        let tr = |key: &str| host.translate(key).unwrap_or_else(|| key.to_owned());
        // `GuiModificationStation`: the title right of the progress bar (`renderTitleTextWithOffset(24)`),
        // the inventory label 2 lower than vanilla's.
        crate::gui::title(draw, event.origin, &tr("container.mekanism.modification_station"), [24.0, SCREEN_W], 6.0);
        crate::gui::inventory_label(draw, event.origin, &tr("container.inventory"), [8.0, SCREEN_H - 94.0 + 2.0]);
        // Progress from the module slot down to the container slot.
        let p = (d[data::PROGRESS] as f32 / TICKS as f32).clamp(0.0, 1.0);
        draw.fill([ox + 13.0, oy + 38.0, 6.0, 22.0], 0xFF_37_37_37);
        draw.fill([ox + 13.0, oy + 38.0, 6.0, 22.0 * p], 0xFF_3C_FE_9A);
        let energy = crate::machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]) as f32;
        crate::gui::power_bar(draw, [ox + 13.0, oy + 82.0, 6.0, 40.0], energy / capacity() as f32);
        // The module list.
        draw.fill([ox + 29.0, oy + 17.0, 141.0, 82.0], 0xFF_1A_2A_1A);
        let rows: Vec<_> = (0..ROWS).map_while(|i| unpack(&d[data::ROWS + 4 * i..data::ROWS + 4 * i + 4])).collect();
        let selected = d[data::SELECTED].max(0) as usize;
        if rows.is_empty() {
            draw.text_scaled(&tr("module.mekanism.installed.none"), [ox + 32.0, oy + 20.0], 0xFF_3C_FE_9A, false, 0.6);
        }
        for (i, (def, amount, enabled, _, _)) in rows.iter().enumerate() {
            let y = oy + 18.0 + 8.0 * i as f32;
            if i == selected {
                draw.fill([ox + 30.0, y, 139.0, 8.0], 0xFF_2E_4E_2E);
            }
            let name = tr(&format!("module.{}.{}", def.namespace(), def.path()));
            let color = if *enabled { 0xFF_3C_FE_9A } else { 0xFF_8A_8A_8A };
            draw.text_scaled(&name, [ox + 32.0, y + 1.5], color, false, 0.55);
            draw.text_scaled(&format!("x{amount}"), [ox + 156.0, y + 1.5], color, false, 0.55);
        }
        // The selected module's controls.
        let Some((def, amount, enabled, mode_key, settings)) = rows.get(selected) else { return };
        let on = |b: bool| tr(if b { "boolean.mekanism.on" } else { "boolean.mekanism.off" });
        let cfgs = shown(def, *amount);
        for (id, [x, y, w, h]) in buttons(rows.len()) {
            let label = match id {
                button::ENABLED if def.can_disable => format!("{}: {}", tr("module.mekanism.enabled"), on(*enabled)),
                button::MODE_KEY if def.mode_key => format!("{}: {}", tr("module.mekanism.handle_mode_change"), on(*mode_key)),
                b if (button::SETTING..button::SETTING + 3).contains(&b) => {
                    let i = (b - button::SETTING) as usize;
                    let Some(cfg) = cfgs.get(i) else { continue };
                    let value = modules::value_label(cfg.name(), settings[i]);
                    let value = match value.strip_prefix('#') {
                        Some(key) => tr(key),
                        None => value,
                    };
                    format!("{}: {}", tr(&format!("module.mekanism.{}", cfg.name())), value)
                }
                button::REMOVE => format!("- {}", tr(&format!("module.{}.{}", def.namespace(), def.path()))),
                _ => continue,
            };
            if id < button::ENABLED {
                continue;
            }
            draw.fill([ox + x, oy + y, w, h], 0xFF_55_55_55);
            draw.fill([ox + x + 1.0, oy + y + 1.0, w - 2.0, h - 2.0], 0xFF_8B_8B_8B);
            draw.text_scaled(&label, [ox + x + 2.0, oy + y + 4.0], 0xFF_FF_FF_FF, true, 0.5);
        }
    }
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
    use modules::Kind;

    #[test]
    fn rows_pack_and_unpack() {
        let mut c = Container::default();
        c.install(Kind::Chest, "mekanism:jetpack_unit", 3);
        c.cycle("mekanism:jetpack_unit", "jetpack_mode", 1);
        c.cycle("mekanism:jetpack_unit", "jetpack_mult", 2);
        let packed = pack(&c.modules[0], &c);
        let (def, amount, enabled, mode_key, settings) = unpack(&packed).unwrap();
        assert_eq!(def.id, "mekanism:jetpack_unit");
        assert_eq!((amount, enabled, mode_key), (3, true, true));
        assert_eq!(settings, vec![1, 3, 1]);
        assert!(packed.iter().all(|v| (0..0x1_0000).contains(v)), "fits the menu's 16 bits");
        assert!(unpack(&[0, 0, 0, 0]).is_none());
    }

    #[test]
    fn buttons_select_toggle_step_and_remove() {
        let mut c = Container::default();
        c.install(Kind::Tool, "mekanism:energy_unit", 2);
        c.install(Kind::Tool, "mekanism:excavation_escalation_unit", 1);
        let mut sel = 0;
        assert_eq!(press(&mut c, &mut sel, 1), None);
        assert_eq!(sel, 1);
        press(&mut c, &mut sel, button::ENABLED);
        assert!(c.enabled("mekanism:excavation_escalation_unit").is_none());
        press(&mut c, &mut sel, button::SETTING + button::BACK);
        assert_eq!(c.setting("mekanism:excavation_escalation_unit", "efficiency"), Some(1));
        assert_eq!(press(&mut c, &mut sel, button::REMOVE), Some(("mekanism:excavation_escalation_unit".to_owned(), 1)));
        assert_eq!(sel, 0);
        assert_eq!(press(&mut c, &mut sel, button::REMOVE + button::BACK), Some(("mekanism:energy_unit".to_owned(), 2)));
        assert!(c.modules.is_empty());
        assert_eq!(press(&mut c, &mut sel, button::REMOVE), None);
    }

    #[test]
    fn clicks_find_buttons() {
        assert_eq!(button_at(3, [40.0, 27.0], false), Some(1));
        assert_eq!(button_at(1, [40.0, 27.0], false), None, "no second row");
        assert_eq!(button_at(1, [40.0, 105.0], false), Some(button::ENABLED));
        assert_eq!(button_at(1, [110.0, 135.0], true), Some(button::REMOVE + button::BACK));
    }
}
