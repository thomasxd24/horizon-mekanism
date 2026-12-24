//! The logistical sorter (`TileEntityLogisticalSorter`): every half second it takes items from
//! the inventory behind it and sends them out of its front, into a logistical transporter
//! (painted with the filter's colour) or straight into an inventory.
//!
//! Its filters (`SorterFilter`) are tried in order: the first whose items the back inventory
//! holds and the front takes wins. With auto-eject on, items no filter names go out painted with
//! the default colour. Single item sends one at a time instead of a stack.
//!
//! Each of twelve filters (`SorterItemStackFilter`, `SorterTagFilter`, `SorterModIDFilter`) is
//! the item in its filter slot, a typed item tag or a typed mod id (wildcards), with a colour
//! picked under its slot, an "allow default" switch (items it names may still go out by
//! auto-eject) and a size range (`sizeMode`, `min` / `max`: at least `min` must be there and fit,
//! at most `max` go). Round robin sends to the line's inventories in turn
//! (`IAdvancedTransportEjector.getRoundRobin`).
//!
//! Adapted: Mekanism's filter list with a window per filter is one window of twelve rows left of
//! the screen (`filters.rs`), with the size range as two cells clicked up (left) and down
//! (right).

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
/// single item, round robin, each filter's size range (min | max << 8), the block's position
/// (2 a coordinate), then the filter window's, then the redstone control.
const D_DEFAULT: usize = FILTERS;
const D_AUTO: usize = FILTERS + 1;
const D_SINGLE: usize = FILTERS + 2;
const D_RR: usize = FILTERS + 3;
const D_SIZE: usize = FILTERS + 4;
const D_POS: usize = D_SIZE + FILTERS;
const D_FILTERS: usize = D_POS + 6;
const D_REDSTONE: usize = D_FILTERS + crate::filters::data_len(FILTERS);
pub(crate) const DATA: usize = D_REDSTONE + 1;
const AUTO: [f32; 4] = [8.0, 84.0, 52.0, 14.0];
const SINGLE: [f32; 4] = [62.0, 84.0, 40.0, 14.0];
const ROUND_ROBIN: [f32; 4] = [104.0, 84.0, 32.0, 14.0];
const DEFAULT: [f32; 4] = [138.0, 84.0, 30.0, 14.0];
/// Menu buttons: colours 0.., default 20, auto-eject 30, single 31, round robin 32 (100 + back);
/// filter modes 40.., allow default 60.., min 200.. / max 220.. (100 + down), nothing.
const MODE: i32 = 40;
const ALLOW: i32 = 60;
const MIN: i32 = 200;
const MAX: i32 = 220;
const NOTHING: i32 = 9_999;

const WINDOW: crate::filters::Window = crate::filters::Window {
    menu: ID,
    rows: FILTERS,
    requires: true,
    flag: ("D", "filter.mekanism.allow_default"),
    extra: 40.0,
    width: 176.0,
    mode_button: MODE,
    requires_button: ALLOW,
    nothing: NOTHING,
};

/// The min and max cells at row `i`'s end.
fn size_cells(i: usize) -> [[f32; 4]; 2] {
    let [x, y, w, h] = WINDOW.extra_at(i);
    let half = w / 2.0;
    [[x, y, half - 1.0, h], [x + half, y, half - 1.0, h]]
}

/// A size bound clicked up (or down): by one to 8, then by 8, within 0..=64.
pub fn step_size(v: u8, down: bool) -> u8 {
    match (down, v) {
        (false, 0..8) => v + 1,
        (false, _) => (v + 8).min(64),
        (true, 0) => 0,
        (true, 1..=8) => v - 1,
        (true, _) => v - 8,
    }
}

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
    pub round_robin: bool,
    /// `allowDefault` per filter.
    pub allow_default: [bool; FILTERS],
    /// `min` / `max` per filter; size mode is on while `max` > 0.
    pub min: [u8; FILTERS],
    pub max: [u8; FILTERS],
    /// The next round-robin destination and its face.
    pub rr_target: Option<([i32; 3], Direction)>,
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
        s.round_robin = matches!(nbt.get(&"round_robin".into()), Some(Tag::Byte(1)));
        let bytes = |k: &str| match nbt.get(&k.into()) {
            Some(Tag::ByteArray(b)) => b.clone(),
            _ => Vec::new(),
        };
        for (i, v) in bytes("allow_default").iter().take(FILTERS).enumerate() {
            s.allow_default[i] = *v != 0;
        }
        for (i, v) in bytes("size_min").iter().take(FILTERS).enumerate() {
            s.min[i] = (*v).min(64);
        }
        for (i, v) in bytes("size_max").iter().take(FILTERS).enumerate() {
            s.max[i] = (*v).min(64);
        }
        if let Some(Tag::IntArray(t)) = nbt.get(&"rr_target".into())
            && let [x, y, z, f] = t[..]
        {
            s.rr_target = Direction::ALL.get(f as usize).map(|d| ([x, y, z], *d));
        }
        s
    }

    pub fn write(&self, nbt: &mut Compound) {
        nbt.insert("filter_colors".into(), Tag::ByteArray(self.colors.iter().map(|c| color_byte(*c) as u8).collect()));
        nbt.insert("color".into(), Tag::Byte(color_byte(self.default)));
        nbt.insert("auto_eject".into(), Tag::Byte(i8::from(self.auto_eject)));
        nbt.insert("single_item".into(), Tag::Byte(i8::from(self.single)));
        nbt.insert("round_robin".into(), Tag::Byte(i8::from(self.round_robin)));
        nbt.insert("allow_default".into(), Tag::ByteArray(self.allow_default.iter().map(|b| u8::from(*b)).collect()));
        nbt.insert("size_min".into(), Tag::ByteArray(self.min.to_vec()));
        nbt.insert("size_max".into(), Tag::ByteArray(self.max.to_vec()));
        match self.rr_target {
            Some((p, d)) => {
                let f = Direction::ALL.iter().position(|x| *x == d).unwrap_or(0) as i32;
                nbt.insert("rr_target".into(), Tag::IntArray(vec![p[0], p[1], p[2], f]));
            }
            None => {
                nbt.remove(&"rr_target".into());
            }
        }
    }

    /// The size range filter `i` asks (`sizeMode`), unless single item is on.
    pub fn size(&self, i: usize) -> Option<(u32, u32)> {
        (!self.single && self.max[i] > 0).then(|| (u32::from(self.min[i].min(self.max[i])), u32::from(self.max[i])))
    }

    fn data(&self) -> Vec<i32> {
        let mut d: Vec<i32> = self.colors.iter().map(|c| c.map_or(0, |c| i32::from(c) + 1)).collect();
        d.push(self.default.map_or(0, |c| i32::from(c) + 1));
        d.push(i32::from(self.auto_eject));
        d.push(i32::from(self.single));
        d.push(i32::from(self.round_robin));
        d.extend((0..FILTERS).map(|i| i32::from(self.min[i]) | (i32::from(self.max[i]) << 8)));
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

/// The front's taker: a transporter (painted, round robin when on) or an inventory; nothing
/// unless at least `min` goes.
#[allow(clippy::too_many_arguments)]
fn send(host: &mut dyn ServerHost, level: LevelRef, front: [i32; 3], facing: Direction, resource: &ItemResource, amount: u32, color: Option<u8>, min: u32, rr: Option<&mut Option<([i32; 3], Direction)>>) -> u32 {
    if transporters::is_transporter(&*host, level, front) {
        return transporters::insert_with(host, level, front, facing.opposite(), resource, amount, color, min, rr);
    }
    let Some(cap) = level.capability(host, &ITEMS, front, Some(facing.opposite())) else { return 0 };
    let r = resource.clone();
    let fits: Result<(), u32> = host.transaction(|h, tx| Err(cap.insert_any(h, tx, &r, amount)));
    if fits.err().unwrap_or(0) < min.max(1) {
        return 0;
    }
    let went: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert_any(h, tx, &r, amount)));
    went.unwrap_or(0)
}

fn item_id(host: &dyn Host, stack: &ItemStack) -> Option<String> {
    Some(stack.item().id(host))
}

/// The sorter's enabled filters (`getEnabledFilters`): index, settings, an item filter's item id.
pub struct Enabled(pub Vec<(usize, crate::filters::Filter, Option<String>)>);

impl Enabled {
    fn read(host: &dyn Host, nbt: &Compound, items: &[Option<ItemStack>]) -> Self {
        let config = crate::filters::read(nbt, FILTERS);
        let mut out = Vec::new();
        for (i, f) in config.into_iter().enumerate() {
            match f.mode {
                crate::filters::Mode::Item => {
                    if let Some(id) = items.get(i).and_then(Option::as_ref).and_then(|st| item_id(host, st)) {
                        out.push((i, f, Some(id)));
                    }
                }
                _ if f.text.is_empty() => {}
                _ => out.push((i, f, None)),
            }
        }
        Enabled(out)
    }

    fn test(&self, i: usize, id: &str, tags: &[String]) -> bool {
        self.0.iter().any(|(j, f, item)| *j == i && crate::filters::matches(f, item.as_deref(), id, tags))
    }

    fn needs_tags(&self) -> bool {
        self.0.iter().any(|(_, f, _)| f.mode == crate::filters::Mode::Tag)
    }
}

/// `strictFinder`: whether auto-eject may send an item, no filter without "allow default"
/// naming it.
pub fn default_may_send(filters: &Enabled, allow_default: &[bool; FILTERS], id: &str, tags: &[String]) -> bool {
    !filters.0.iter().any(|(i, f, item)| !allow_default[*i] && crate::filters::matches(f, item.as_deref(), id, tags))
}

/// One half-second's work: the first filter (then the default) that moves something.
fn run(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], facing: Direction, filters: &Enabled, s: &mut Settings) -> bool {
    let back = transfer_offset(pos, facing.opposite());
    let front = transfer_offset(pos, facing);
    let Some(cap) = level.capability(host, &ITEMS, back, Some(facing)) else { return false };
    let size = cap.size(host);
    // What the back inventory holds: each slot's item, its id and tags, and the item's total.
    let mut held: Vec<(usize, ItemResource, String, Vec<String>)> = Vec::new();
    for slot in 0..size {
        let Some(resource) = cap.resource(host, slot) else { continue };
        if cap.amount(host, slot) == 0 {
            continue;
        }
        let Some(stack) = resource.to_stack(1) else { continue };
        let Some(id) = item_id(&*host, &stack) else { continue };
        let tags = if filters.needs_tags() { crate::filters::item_tags(&*host, &stack) } else { Vec::new() };
        held.push((slot, resource, id, tags));
    }
    let total = |host: &mut dyn ServerHost, r: &ItemResource| -> u32 { held.iter().filter(|(_, x, _, _)| x == r).map(|(slot, _, _, _)| cap.amount(host, *slot)).sum() };
    // Filters in order, then the rest with the default colour.
    let mut passes: Vec<(Option<usize>, u32, u32, Option<u8>)> =
        filters.0.iter().map(|(i, _, _)| (Some(*i), s.size(*i).map_or(1, |(min, _)| min.max(1)), s.size(*i).map_or(if s.single { 1 } else { 64 }, |(_, max)| max), s.colors[*i])).collect();
    if s.auto_eject {
        passes.push((None, 1, if s.single { 1 } else { 64 }, s.default));
    }
    let mut tried: Vec<ItemResource> = Vec::new();
    for (filter, min, max, color) in passes {
        tried.clear();
        for (_, resource, id, tags) in &held {
            if tried.contains(resource) {
                continue;
            }
            tried.push(resource.clone());
            let ok = match filter {
                Some(i) => filters.test(i, id, tags),
                None => default_may_send(filters, &s.allow_default, id, tags),
            };
            if !ok {
                continue;
            }
            let have = total(host, resource);
            if have < min {
                continue;
            }
            let amount = have.min(max);
            let mut rr = s.rr_target;
            let sent = send(host, level, front, facing, resource, amount, color, min, s.round_robin.then_some(&mut rr));
            if sent > 0 {
                s.rr_target = rr;
                // Take what went from the slots holding it.
                let mut left = sent;
                for (slot, r, _, _) in &held {
                    if left == 0 {
                        break;
                    }
                    if r != resource {
                        continue;
                    }
                    let r = r.clone();
                    let slot = *slot;
                    let took: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, slot, &r, left)));
                    left -= took.unwrap_or(0).min(left);
                }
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
        fields.items.resize(fields.items.len().max(SLOT_COUNT), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        crate::upgrade_install::tick(&*host, ID, &mut fields.items, UPGRADES, &mut fields.nbt);
        crate::upgrade_install::send(host, pos, &mut fields.nbt);
        let mut s = Settings::read(&fields.nbt);
        let mut delay = match fields.nbt.get(&"delay".into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        delay = (delay - 1).max(0);
        let mut active = level.block_property(&*host, pos, "active").as_deref() == Some("true");
        if delay == 6 {
            active = false;
        }
        // `canFunction() && delayTicks == 0`.
        let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
        if can_function && delay == 0 {
            let facing = level.block_property(&*host, pos, "facing").and_then(|f| crate::transfer::direction(&f)).unwrap_or(Direction::North);
            let filters = Enabled::read(&*host, &fields.nbt, &fields.items);
            if run(host, level, pos, facing, &filters, &mut s) {
                active = true;
                s.write(&mut fields.nbt);
            }
            delay = DELAY;
        }
        fields.nbt.insert("delay".into(), Tag::Int(delay));
        let text = if active { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").is_some_and(|v| v != text) {
            host.set_block_property(pos, "active", text);
        }
        // `TileEntityLogisticalSorter.getRedstoneLevel`: full while active.
        crate::comparator::report(host, level, pos, if active { 15 } else { 0 });
        let mut d = s.data();
        for v in pos {
            d.push(v >> 16);
            d.push(v & 0xFFFF);
        }
        let config = crate::filters::read(&fields.nbt, FILTERS);
        let ids: Vec<String> = (0..FILTERS).map(|i| fields.items[i].as_ref().and_then(|st| item_id(&*host, st)).unwrap_or_default()).collect();
        d.extend(crate::filters::menu_data(&config, &ids));
        d.push(crate::redstone::data(&fields.nbt));
        fields.data[..DATA].copy_from_slice(&d);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    /// 0..12 step filter i's colour (100.. back); 20 / 120 the default colour; 30 auto-eject;
    /// 31 single item; 32 round robin; 40.. a filter's mode; 60.. its allow default; 200.. its
    /// min, 220.. its max (300.., 320.. down).
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        fields.items.resize(fields.items.len().max(SLOT_COUNT), None);
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, UPGRADES, event.context) || crate::redstone::press(&mut fields.nbt, event.context.id) {
            *event.entity = fields;
            return;
        }
        let mut s = Settings::read(&fields.nbt);
        let id = event.context.id;
        if (MIN..MAX + 120).contains(&id) {
            let down = id >= MIN + 100;
            let base = if down { id - 100 } else { id };
            let (i, is_max) = if base >= MAX { ((base - MAX) as usize, true) } else { ((base - MIN) as usize, false) };
            if i >= FILTERS {
                return;
            }
            if is_max {
                s.max[i] = step_size(s.max[i], down);
                s.min[i] = s.min[i].min(s.max[i]);
            } else {
                s.min[i] = step_size(s.min[i], down);
                s.max[i] = s.max[i].max(s.min[i]);
            }
            s.write(&mut fields.nbt);
            *event.entity = fields;
            return;
        }
        let (back, base) = if id >= 100 { (true, id - 100) } else { (false, id) };
        match base {
            i @ 0..12 => s.colors[i as usize] = step_color(s.colors[i as usize], back),
            20 => s.default = step_color(s.default, back),
            30 if !back => s.auto_eject = !s.auto_eject,
            31 if !back => s.single = !s.single,
            32 if !back => {
                s.round_robin = !s.round_robin;
                s.rr_target = None;
            }
            i @ 40..52 if !back => {
                let n = (i - MODE) as usize;
                let mut config = crate::filters::read(&fields.nbt, FILTERS);
                config[n].mode = config[n].mode.next();
                config[n].text = crate::filters::default_text(&*host, fields.items.get(n).and_then(Option::as_ref), config[n].mode);
                crate::filters::write(&mut fields.nbt, &config);
            }
            i @ 60..72 if !back => {
                let n = (i - ALLOW) as usize;
                s.allow_default[n] = !s.allow_default[n];
            }
            _ => return,
        }
        s.write(&mut fields.nbt);
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: 176.0,
            height: 196.0,
            slots: crate::machine::screen_slots(screen_slots()),
            inventory_x: 8.0,
            inventory_y: 114.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if let Some(b) = crate::machine_screen::click(&spec(), event.at, event.right) {
            return Some(b);
        }
        let back = if event.right { 100 } else { 0 };
        let flags = event.data.get(D_FILTERS..D_FILTERS + FILTERS).unwrap_or_default();
        if WINDOW.is_open() {
            for i in 0..FILTERS {
                let [min, max] = size_cells(i);
                if crate::mb_screen::inside(event.at, min) {
                    return Some(MIN + i as i32 + back);
                }
                if crate::mb_screen::inside(event.at, max) {
                    return Some(MAX + i as i32 + back);
                }
            }
        }
        if !event.right
            && let Some(b) = WINDOW.click(flags, event.at, None)
        {
            return Some(b);
        }
        if crate::mb_screen::inside(event.at, ROUND_ROBIN) {
            return Some(32);
        }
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
        event.lines.extend(crate::machine_screen::tooltip(host, &spec(), 0, 0, 0, event.at, crate::redstone::shown(d[D_REDSTONE])));
        if crate::machine_screen::window_covers(&spec(), event.at) || !event.lines.is_empty() {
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
        } else if crate::mb_screen::inside(event.at, ROUND_ROBIN) {
            event.lines.push(tr("logistical_sorter.mekanism.round_robin.description", &[]));
        }
        if WINDOW.is_open() {
            for i in 0..FILTERS {
                let [min, max] = size_cells(i);
                if crate::mb_screen::inside(event.at, min) || crate::mb_screen::inside(event.at, max) {
                    event.lines.push(format!("{} ({})", tr("filter.mekanism.sorter.size_mode", &[]), tr("filter.mekanism.sorter.size_missing", &[])));
                    if d[D_SINGLE] != 0 {
                        event.lines.push(tr("filter.mekanism.sorter.size_mode.conflict", &[]));
                    }
                }
            }
        }
        WINDOW.tooltip(host, &d[D_FILTERS..], event.at, event.lines);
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
        crate::mb_screen::button(draw, at(ROUND_ROBIN), "RR", true, on(d[D_RR]));
        let pos: [i32; 3] = std::array::from_fn(|i| (d[D_POS + 2 * i] << 16) | (d[D_POS + 2 * i + 1] & 0xFFFF));
        WINDOW.draw(host, draw, [ox, oy], &d[D_FILTERS..], pos);
        if WINDOW.is_open() {
            for i in 0..FILTERS {
                let v = d[D_SIZE + i];
                let (min, max) = (v & 0xFF, (v >> 8) & 0xFF);
                let [a, b] = size_cells(i);
                let shade = if max > 0 { 0xFF_40_40_40 } else { 0xFF_80_80_80 };
                crate::mb_screen::button(draw, at(a), &min.to_string(), true, shade);
                crate::mb_screen::button(draw, at(b), &max.to_string(), true, shade);
            }
        }
        swatch(draw, at(DEFAULT), d[D_DEFAULT]);
        draw.text_scaled(&tr("filter.mekanism.filters", &[]), [ox + 8.0, oy + 12.0], 0xFF_40_40_40, false, 0.7);
        // The title, inventory label, upgrade window (muffling), redstone and security tabs.
        crate::machine_screen::draw(host, spec(), draw, event.origin, crate::redstone::shown(d[D_REDSTONE]));
    }
}

/// The upgrade input and output after the filters (`AttributeUpgradeSupport.MUFFLING_ONLY`),
/// shown in the upgrade window: their real slots sit off the screen.
const UPGRADES: [usize; 2] = [FILTERS, FILTERS + 1];
pub(crate) const SLOT_COUNT: usize = FILTERS + 2;

fn screen_slots() -> Vec<Option<[f32; 2]>> {
    let mut slots: Vec<Option<[f32; 2]>> = (0..FILTERS).map(|i| Some(slot_position(i))).collect();
    slots.extend([Some([-10_000.0, -10_000.0]); 2]);
    slots
}

fn spec() -> crate::machine_screen::Spec {
    crate::machine_screen::Spec { inventory_label: [8.0, 102.0], ..crate::machine_screen::Spec::with("logistical_sorter", 0, UPGRADES, false) }
}

/// Only a muffling upgrade goes in the upgrade slot.
struct UpgradeSlot;

#[mod_api::horizon_part]
impl mod_api::MenuPart for UpgradeSlot {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, ID, UPGRADES, event);
    }
}

/// A tag or mod id typed for filter `n` (`filter:n:text`) in the screen of the sorter at `pos`.
pub fn set_filter_text(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    let Some((n, typed)) = crate::filters::parse_typed(text, FILTERS) else { return };
    let Some(level) = crate::text_input::near(host, player, pos, ID) else { return };
    let Some(be) = host.block_entity(level, pos) else { return };
    let data = be.data(&*host).unwrap_or_default();
    let mut config = crate::filters::read(&data, FILTERS);
    if config[n].mode == crate::filters::Mode::Item {
        return;
    }
    config[n].text = typed;
    let mut patch = Compound::new();
    crate::filters::write(&mut patch, &config);
    let _ = be.merge_data(host, patch);
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    r.block_container(&block, ModContainer { slots: SLOT_COUNT, faces: std::array::from_fn(|_| vec![]), menu: Some(ID.to_owned()), ..Default::default() });
    r.menu_part(ID, UpgradeSlot);
    let be = r.block_entity_type(&crate::mek_id("logistical_sorter")).blocks(&[ID]).build();
    crate::machine_sound::attach(r, &be, ID);
    r.block_entity_part(&be, Sorter).expect("mekanism logistical sorter type");
    crate::own_block_part(r, block, Sorter);
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_match_by_kind_and_strict_default_keeps_their_items() {
        use crate::filters::{Filter, Mode};
        let f = Enabled(vec![
            (0, Filter::default(), Some("minecraft:cobblestone".to_owned())),
            (3, Filter { mode: Mode::Tag, text: "c:ingots/*".into(), requires: false }, None),
            (5, Filter { mode: Mode::Mod, text: "mekanism".into(), requires: false }, None),
        ]);
        let iron = vec!["c:ingots/iron".to_owned()];
        assert!(f.test(0, "minecraft:cobblestone", &[]));
        assert!(!f.test(0, "minecraft:dirt", &[]));
        assert!(f.test(3, "minecraft:iron_ingot", &iron));
        assert!(!f.test(3, "minecraft:iron_ingot", &[]), "the tag decides, not the id");
        assert!(f.test(5, "mekanism:ingot_osmium", &[]));
        assert!(f.needs_tags());
        let mut allow = [false; FILTERS];
        assert!(!default_may_send(&f, &allow, "minecraft:iron_ingot", &iron), "a filter names it");
        assert!(default_may_send(&f, &allow, "minecraft:dirt", &[]));
        allow[3] = true;
        assert!(default_may_send(&f, &allow, "minecraft:iron_ingot", &iron), "allow default");
    }

    #[test]
    fn size_ranges_step_and_round_robin_cycles() {
        assert_eq!(step_size(0, false), 1);
        assert_eq!(step_size(8, false), 16);
        assert_eq!(step_size(60, false), 64);
        assert_eq!(step_size(16, true), 8);
        assert_eq!(step_size(3, true), 2);
        assert_eq!(step_size(0, true), 0);
        let mut s = Settings::default();
        s.max[2] = 16;
        s.min[2] = 4;
        assert_eq!(s.size(2), Some((4, 16)));
        assert_eq!(s.size(1), None);
        s.single = true;
        assert_eq!(s.size(2), None, "single item overrides size mode");
        let d = ['a', 'b', 'c'];
        assert_eq!(crate::transporters::pick_round_robin(&d, None), Some((0, 'b')));
        assert_eq!(crate::transporters::pick_round_robin(&d, Some('b')), Some((1, 'c')));
        assert_eq!(crate::transporters::pick_round_robin(&d, Some('c')), Some((2, 'a')));
        assert_eq!(crate::transporters::pick_round_robin(&d, Some('z')), Some((0, 'b')), "a gone target restarts");
        assert_eq!(crate::transporters::pick_round_robin(&['a'], Some('a')), Some((0, 'a')));
        assert_eq!(crate::transporters::pick_round_robin::<char>(&[], None), None);
    }

    #[test]
    fn colours_step_both_ways_through_none() {
        assert_eq!(step_color(None, false), Some(0));
        assert_eq!(step_color(None, true), Some(17));
        assert_eq!(step_color(Some(0), true), None);
        assert_eq!(step_color(Some(17), false), None);
        let mut s = Settings { default: Some(4), auto_eject: true, round_robin: true, rr_target: Some(([1, -2, 3], Direction::East)), ..Default::default() };
        s.colors[2] = Some(9);
        s.allow_default[4] = true;
        s.min[1] = 2;
        s.max[1] = 32;
        let mut nbt = Compound::new();
        s.write(&mut nbt);
        assert_eq!(Settings::read(&nbt), s);
        assert_eq!(s.data()[2], 10);
        assert_eq!(s.data()[D_AUTO], 1);
        // Filter slots and colour squares don't overlap.
        assert!(color_rect(0)[1] >= slot_position(0)[1] + 16.0);
        assert!(slot_position(6)[1] >= color_rect(0)[1] + 6.0);
        assert_eq!(s.data()[D_SIZE + 1], 2 | (32 << 8));
        assert_eq!(s.data().len(), D_POS);
        const { assert!(DATA <= 256) };
        // The window's rows and size cells don't overlap the screen.
        for i in 0..FILTERS {
            let [_, b] = size_cells(i);
            assert!(b[0] + b[2] <= 0.0);
            let [mode, text, flag] = WINDOW.row(i);
            assert!(mode[0] + mode[2] <= text[0] && text[0] + text[2] <= flag[0] && flag[0] + flag[2] <= size_cells(i)[0][0]);
        }
    }
}
