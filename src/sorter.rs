//! The logistical sorter (`TileEntityLogisticalSorter`): every half second it takes items from
//! the inventory behind it and sends them out of its front, into a logistical transporter
//! (painted with the filter's colour) or straight into an inventory.
//!
//! Its filters (`SorterFilter`) are tried in order: the first whose items the back inventory
//! holds and the front takes wins. With auto-eject on, items no filter names go out painted with
//! the default colour. Single item sends one at a time instead of a stack.
//!
//! Mekanism's filters are made in their own screens (item, tag, mod id, with a size range and an
//! allow-default switch). Here a filter is an item in one of twelve filter slots, matching that
//! item, with a colour picked under it.

use crate::transporters::{self, COLORS};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Direction, Host, HostTransaction, ItemResource, ItemStack, LevelRef, LevelSide, ModContainer, Registrar,
    ServerHost, Tag, ITEMS,
};

pub const ID: &str = "mekanism:logistical_sorter";
pub const FILTERS: usize = 12;
/// `TICKS_PER_HALF_SECOND`.
const DELAY: i32 = 10;
/// Menu data: each filter's colour (0 none, else index + 1), the default colour, auto-eject,
/// single item.
const D_DEFAULT: usize = FILTERS;
const D_AUTO: usize = FILTERS + 1;
const D_SINGLE: usize = FILTERS + 2;
const DATA: usize = FILTERS + 3;
const AUTO: [f32; 4] = [8.0, 84.0, 52.0, 14.0];
const SINGLE: [f32; 4] = [62.0, 84.0, 52.0, 14.0];
const DEFAULT: [f32; 4] = [138.0, 84.0, 30.0, 14.0];

/// Where filter slot `i` is: two rows of six.
fn slot_position(i: usize) -> [f32; 2] {
    [17.0 + 26.0 * (i % 6) as f32, 22.0 + 30.0 * (i / 6) as f32]
}

/// The colour square under filter `i`.
fn color_rect(i: usize) -> [f32; 4] {
    let [x, y] = slot_position(i);
    [x - 1.0, y + 18.0, 18.0, 6.0]
}

/// What the sorter keeps besides its filter items.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub colors: [Option<u8>; FILTERS],
    pub default: Option<u8>,
    pub auto_eject: bool,
    pub single: bool,
}

fn color_byte(c: Option<u8>) -> i8 {
    c.map_or(-1, |c| c as i8)
}

fn byte_color(b: i8) -> Option<u8> {
    (b >= 0 && (b as usize) < COLORS.len()).then_some(b as u8)
}

impl Settings {
    pub fn read(nbt: &Compound) -> Self {
        let mut s = Settings::default();
        if let Some(Tag::ByteArray(b)) = nbt.get(&"filter_colors".into()) {
            for (i, v) in b.iter().take(FILTERS).enumerate() {
                s.colors[i] = byte_color(*v as i8);
            }
        }
        if let Some(Tag::Byte(b)) = nbt.get(&"color".into()) {
            s.default = byte_color(*b);
        }
        s.auto_eject = matches!(nbt.get(&"auto_eject".into()), Some(Tag::Byte(1)));
        s.single = matches!(nbt.get(&"single_item".into()), Some(Tag::Byte(1)));
        s
    }

    pub fn write(&self, nbt: &mut Compound) {
        nbt.insert("filter_colors".into(), Tag::ByteArray(self.colors.iter().map(|c| color_byte(*c) as u8).collect()));
        nbt.insert("color".into(), Tag::Byte(color_byte(self.default)));
        nbt.insert("auto_eject".into(), Tag::Byte(i8::from(self.auto_eject)));
        nbt.insert("single_item".into(), Tag::Byte(i8::from(self.single)));
    }

    fn data(&self) -> Vec<i32> {
        let mut d: Vec<i32> = self.colors.iter().map(|c| c.map_or(0, |c| i32::from(c) + 1)).collect();
        d.push(self.default.map_or(0, |c| i32::from(c) + 1));
        d.push(i32::from(self.auto_eject));
        d.push(i32::from(self.single));
        d
    }
}

/// `TransporterUtils.increment` / `decrement`.
pub fn step_color(c: Option<u8>, back: bool) -> Option<u8> {
    if !back {
        return transporters::next_color(c);
    }
    match c {
        None => Some((COLORS.len() - 1) as u8),
        Some(0) => None,
        Some(c) => Some(c - 1),
    }
}

/// What to send: for each filter in order, the colour of the first filter naming `item`; `None`
/// when no filter names it (auto-eject may still send it with the default colour).
pub fn route_for(filters: &[Option<String>], colors: &[Option<u8>; FILTERS], item: &str) -> Option<Option<u8>> {
    filters.iter().enumerate().find(|(_, f)| f.as_deref() == Some(item)).map(|(i, _)| colors[i])
}

/// The front's taker: a transporter (painted) or an inventory.
fn send(host: &mut dyn ServerHost, level: LevelRef, front: [i32; 3], facing: Direction, resource: &ItemResource, amount: u32, color: Option<u8>) -> u32 {
    if transporters::is_transporter(&*host, level, front) {
        return transporters::insert(host, level, front, facing.opposite(), resource, amount, color);
    }
    let Some(cap) = level.capability(host, &ITEMS, front, Some(facing.opposite())) else { return 0 };
    let r = resource.clone();
    let went: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert_any(h, tx, &r, amount)));
    went.unwrap_or(0)
}

fn item_id(host: &dyn Host, stack: &ItemStack) -> Option<String> {
    Some(stack.item().id(host))
}

/// One half-second's work: the first filter (then the default) that moves something.
fn run(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], facing: Direction, filters: &[Option<String>], s: &Settings) -> bool {
    let back = transfer_offset(pos, facing.opposite());
    let front = transfer_offset(pos, facing);
    let Some(cap) = level.capability(host, &ITEMS, back, Some(facing)) else { return false };
    let size = cap.size(host);
    let max = if s.single { 1 } else { 64 };
    // Filters in order, then the rest with the default colour.
    for pass in 0..=FILTERS {
        if pass == FILTERS && !s.auto_eject {
            break;
        }
        if pass < FILTERS && filters.get(pass).is_none_or(|f| f.is_none()) {
            continue;
        }
        for slot in 0..size {
            let Some(resource) = cap.resource(host, slot) else { continue };
            if cap.amount(host, slot) == 0 {
                continue;
            }
            let Some(id) = resource.to_stack(1).and_then(|st| item_id(&*host, &st)) else { continue };
            let color = match route_for(filters, &s.colors, &id) {
                Some(c) if pass < FILTERS && filters[pass].as_deref() == Some(id.as_str()) => c,
                None if pass == FILTERS => s.default,
                _ => continue,
            };
            let r = resource.clone();
            let can: Result<(), u32> = host.transaction(|h, tx| Err(cap.extract(h, tx, slot, &r, max)));
            let can = can.err().unwrap_or(0).min(max);
            if can == 0 {
                continue;
            }
            let sent = send(host, level, front, facing, &resource, can, color);
            if sent > 0 {
                let r = resource.clone();
                let _: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, slot, &r, sent)));
                return true;
            }
        }
    }
    false
}

fn transfer_offset(pos: [i32; 3], d: Direction) -> [i32; 3] {
    crate::transfer::offset(pos, d)
}

struct Sorter;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Sorter {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Sorter {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        Settings::default().write(&mut nbt);
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(FILTERS), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        let s = Settings::read(&fields.nbt);
        let mut delay = match fields.nbt.get(&"delay".into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        delay = (delay - 1).max(0);
        let mut active = level.block_property(&*host, pos, "active").as_deref() == Some("true");
        if delay == 6 {
            active = false;
        }
        if delay == 0 {
            let facing = level.block_property(&*host, pos, "facing").and_then(|f| crate::transfer::direction(&f)).unwrap_or(Direction::North);
            let filters: Vec<Option<String>> = fields.items.iter().take(FILTERS).map(|i| i.as_ref().and_then(|st| item_id(&*host, st))).collect();
            if run(host, level, pos, facing, &filters, &s) {
                active = true;
            }
            delay = DELAY;
        }
        fields.nbt.insert("delay".into(), Tag::Int(delay));
        let text = if active { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").is_some_and(|v| v != text) {
            host.set_block_property(pos, "active", text);
        }
        fields.data[..DATA].copy_from_slice(&s.data());
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    /// 0..12 step filter i's colour (100.. back); 20 / 120 the default colour; 30 auto-eject;
    /// 31 single item.
    fn menu_button(&self, _: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        let mut s = Settings::read(&fields.nbt);
        let id = event.context.id;
        let (back, base) = if id >= 100 { (true, id - 100) } else { (false, id) };
        match base {
            i @ 0..12 => s.colors[i as usize] = step_color(s.colors[i as usize], back),
            20 => s.default = step_color(s.default, back),
            30 if !back => s.auto_eject = !s.auto_eject,
            31 if !back => s.single = !s.single,
            _ => return,
        }
        s.write(&mut fields.nbt);
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: 176.0,
            height: 196.0,
            slots: crate::machine::screen_slots((0..FILTERS).map(|i| Some(slot_position(i))).collect()),
            inventory_x: 8.0,
            inventory_y: 114.0,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        let back = if event.right { 100 } else { 0 };
        if let Some(i) = (0..FILTERS).find(|i| crate::mb_screen::inside(event.at, color_rect(*i))) {
            return Some(i as i32 + back);
        }
        if crate::mb_screen::inside(event.at, DEFAULT) {
            return Some(20 + back);
        }
        if crate::mb_screen::inside(event.at, AUTO) {
            return Some(30);
        }
        crate::mb_screen::inside(event.at, SINGLE).then_some(31)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let color_name = |v: i32| if v <= 0 { tr("gui.mekanism.none", &[]) } else { tr(&format!("color.mekanism.{}", COLORS[(v - 1) as usize % COLORS.len()].0), &[]) };
        if let Some(i) = (0..FILTERS).find(|i| crate::mb_screen::inside(event.at, color_rect(*i))) {
            event.lines.push(color_name(d[i]));
        } else if crate::mb_screen::inside(event.at, DEFAULT) {
            event.lines.push(format!("{} {}", tr("logistical_sorter.mekanism.default", &[]), color_name(d[D_DEFAULT])));
        } else if crate::mb_screen::inside(event.at, AUTO) {
            event.lines.push(tr("logistical_sorter.mekanism.auto_eject.description", &[]));
        } else if crate::mb_screen::inside(event.at, SINGLE) {
            event.lines.push(tr("logistical_sorter.mekanism.single_item.description", &[]));
        }
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let slots: Vec<Option<[f32; 2]>> = (0..FILTERS).map(|i| Some(slot_position(i))).collect();
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 196.0], &slots, |_| crate::gui::SlotKind::Normal, [8.0, 114.0]);
        let draw = &mut *event.draw;
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let swatch = |draw: &mut dyn mod_api::DrawContext, r: [f32; 4], v: i32| {
            draw.fill(r, 0xFF_00_00_00);
            let inner = [r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0];
            if v > 0 {
                draw.fill(inner, 0xFF_00_00_00 | COLORS[(v - 1) as usize % COLORS.len()].1);
            } else {
                draw.fill(inner, 0xFF_8B_8B_8B);
            }
        };
        for (i, v) in d.iter().take(FILTERS).enumerate() {
            swatch(draw, at(color_rect(i)), *v);
        }
        let on = |v: i32| if v != 0 { 0xFF_00_80_00 } else { 0xFF_80_00_00 };
        crate::mb_screen::button(draw, at(AUTO), "Eject", true, on(d[D_AUTO]));
        crate::mb_screen::button(draw, at(SINGLE), "Single", true, on(d[D_SINGLE]));
        swatch(draw, at(DEFAULT), d[D_DEFAULT]);
        draw.text_scaled(&tr("filter.mekanism.filters", &[]), [ox + 8.0, oy + 12.0], 0xFF_40_40_40, false, 0.7);
        let title = tr("container.mekanism.logistical_sorter", &[]);
        draw.text_scaled(&title, [ox + 8.0, oy + 3.0], 0xFF_40_40_40, false, 0.8);
    }
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    r.block_container(&block, ModContainer { slots: FILTERS, faces: std::array::from_fn(|_| vec![]), menu: Some(ID.to_owned()), ..Default::default() });
    let be = r.block_entity_type("logistical_sorter").blocks(&[ID]).build();
    r.block_entity_part(&be, Sorter).expect("mekanism logistical sorter type");
    r.block_part(block, Sorter);
    r.block_part(block, crate::machines::OpenMenu);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_filter_naming_an_item_picks_its_colour() {
        let mut filters = vec![None; FILTERS];
        filters[0] = Some("minecraft:cobblestone".to_owned());
        filters[3] = Some("minecraft:iron_ingot".to_owned());
        filters[5] = Some("minecraft:iron_ingot".to_owned());
        let mut colors = [None; FILTERS];
        colors[3] = Some(12);
        colors[5] = Some(1);
        assert_eq!(route_for(&filters, &colors, "minecraft:iron_ingot"), Some(Some(12)));
        assert_eq!(route_for(&filters, &colors, "minecraft:cobblestone"), Some(None));
        assert_eq!(route_for(&filters, &colors, "minecraft:dirt"), None);
    }

    #[test]
    fn colours_step_both_ways_through_none() {
        assert_eq!(step_color(None, false), Some(0));
        assert_eq!(step_color(None, true), Some(17));
        assert_eq!(step_color(Some(0), true), None);
        assert_eq!(step_color(Some(17), false), None);
        let mut s = Settings { default: Some(4), auto_eject: true, ..Default::default() };
        s.colors[2] = Some(9);
        let mut nbt = Compound::new();
        s.write(&mut nbt);
        assert_eq!(Settings::read(&nbt), s);
        assert_eq!(s.data()[2], 10);
        assert_eq!(s.data()[D_AUTO], 1);
        // Filter slots and colour squares don't overlap.
        assert!(color_rect(0)[1] >= slot_position(0)[1] + 16.0);
        assert!(slot_position(6)[1] >= color_rect(0)[1] + 6.0);
    }
}
