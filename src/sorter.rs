//! The logistical sorter (`TileEntityLogisticalSorter`): every half second it takes items from
//! the inventory behind it and sends them out of its front, into a logistical transporter
//! (painted with the filter's colour) or straight into an inventory.
//!
//! Its filters (`SorterFilter`) are tried in order: the first whose items the back inventory
//! holds and the front takes wins. With auto-eject on, items no filter names go out painted with
//! the default colour. Single item sends one at a time instead of a stack.
//!
//! The filters, their list and their windows are in `sorter_filters.rs`. Round robin sends to
//! the line's inventories in turn (`IAdvancedTransportEjector.getRoundRobin`).

use crate::sorter_filters::{self, SorterFilter};
use crate::transporters::{self, COLORS};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Direction, Host, HostTransaction, ItemResource, ItemStack, LevelRef, LevelSide, ModContainer, Registrar,
    ServerHost, Tag, ITEMS,
};

pub const ID: &str = "mekanism:logistical_sorter";
/// The item slots that held the filters' items before the list: kept for old worlds, empty
/// after the first tick (`sorter_filters::migrate`) and off the screen.
pub const FILTERS: usize = sorter_filters::LEGACY;
/// `TICKS_PER_HALF_SECOND`.
const DELAY: i32 = 10;
/// Menu data: the default colour (0 none, else index + 1), auto-eject, single item, round robin,
/// the block's position and the filter list's hash (2 a number), then the redstone control.
const D_DEFAULT: usize = 0;
const D_AUTO: usize = 1;
const D_SINGLE: usize = 2;
const D_RR: usize = 3;
const D_POS: usize = 4;
const D_HASH: usize = D_POS + 6;
const D_REDSTONE: usize = D_HASH + 2;
pub(crate) const DATA: usize = D_REDSTONE + 1;

/// Menu buttons (the default colour's: `CHANGE_COLOR` forward, back and to none).
pub mod button {
    pub const DEFAULT: i32 = 20;
    pub const DEFAULT_CLEAR: i32 = 21;
    pub const AUTO: i32 = 30;
    pub const SINGLE: i32 = 31;
    pub const ROUND_ROBIN: i32 = 32;
    pub const DEFAULT_BACK: i32 = 120;
    pub const NOTHING: i32 = 9_999;
}

/// What the sorter keeps besides its filters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub default: Option<u8>,
    pub auto_eject: bool,
    pub single: bool,
    pub round_robin: bool,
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
        if let Some(Tag::Byte(b)) = nbt.get(&"color".into()) {
            s.default = byte_color(*b);
        }
        s.auto_eject = matches!(nbt.get(&"auto_eject".into()), Some(Tag::Byte(1)));
        s.single = matches!(nbt.get(&"single_item".into()), Some(Tag::Byte(1)));
        s.round_robin = matches!(nbt.get(&"round_robin".into()), Some(Tag::Byte(1)));
        if let Some(Tag::IntArray(t)) = nbt.get(&"rr_target".into())
            && let [x, y, z, f] = t[..]
        {
            s.rr_target = Direction::ALL.get(f as usize).map(|d| ([x, y, z], *d));
        }
        s
    }

    pub fn write(&self, nbt: &mut Compound) {
        nbt.insert("color".into(), Tag::Byte(color_byte(self.default)));
        nbt.insert("auto_eject".into(), Tag::Byte(i8::from(self.auto_eject)));
        nbt.insert("single_item".into(), Tag::Byte(i8::from(self.single)));
        nbt.insert("round_robin".into(), Tag::Byte(i8::from(self.round_robin)));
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

    /// The menu data but for the redstone control.
    fn data(&self, pos: [i32; 3], hash: i32) -> Vec<i32> {
        let mut d = vec![self.default.map_or(0, |c| i32::from(c) + 1), i32::from(self.auto_eject), i32::from(self.single), i32::from(self.round_robin)];
        for v in pos.into_iter().chain([hash]) {
            d.push(v >> 16);
            d.push(v & 0xFFFF);
        }
        d
    }
}

/// The screen's view of the menu data (None before it came).
fn shown(d: &[i32]) -> Option<sorter_filters::Data> {
    if d.len() < DATA {
        return None;
    }
    let int = |i: usize| (d[i] << 16) | (d[i + 1] & 0xFFFF);
    Some(sorter_filters::Data {
        pos: std::array::from_fn(|i| int(D_POS + 2 * i)),
        hash: int(D_HASH),
        default: d[D_DEFAULT],
        auto: d[D_AUTO] != 0,
        single: d[D_SINGLE] != 0,
        round_robin: d[D_RR] != 0,
    })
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

/// The sorter's enabled filters (`getEnabledFilters`), an item filter with its item and id.
pub struct Enabled(pub Vec<(SorterFilter, Option<(ItemStack, String)>)>);

impl Enabled {
    pub fn read(host: &dyn Host, nbt: &Compound) -> Self {
        let filters = sorter_filters::read(nbt).into_iter().filter(|f| f.enabled && f.has_filter());
        let with_item = filters.map(|f| {
            let item = if f.mode == crate::filters::Mode::Item { host.item_from_snbt(&f.item) } else { None };
            let item = item.map(|st| {
                let id = st.item().id(host);
                (st, id)
            });
            (f, item)
        });
        Enabled(with_item.collect())
    }

    /// Which of them name `stack` (one item).
    pub fn naming(&self, host: &dyn Host, stack: &ItemStack) -> Vec<bool> {
        let id = stack.item().id(host);
        let needs_tags = self.0.iter().any(|(f, _)| f.mode == crate::filters::Mode::Tag);
        let tags = if needs_tags { crate::filters::item_tags(host, stack) } else { Vec::new() };
        let names = |(f, item): &(SorterFilter, Option<(ItemStack, String)>)| {
            let own = item.as_ref().map(|(_, id)| id.as_str());
            // `ItemResource.equals`: as stacks, or as written out (which leaves defaults away).
            let same = !f.fuzzy && own == Some(&id) && (item.as_ref().is_some_and(|(st, _)| st == stack) || sorter_filters::one(host, stack).is_some_and(|s| s == f.item));
            f.names(own, &id, &tags, same)
        };
        self.0.iter().map(names).collect()
    }
}

/// `strictFinder`: whether auto-eject may send an item, no filter without "allow default"
/// naming it (`filters` pairs each one's `allow_default` with whether it names the item).
pub fn default_may_send(filters: impl IntoIterator<Item = (bool, bool)>) -> bool {
    !filters.into_iter().any(|(allow_default, names)| names && !allow_default)
}

/// One half-second's work: the first filter (then the default) that moves something.
fn run(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], facing: Direction, filters: &Enabled, s: &mut Settings) -> bool {
    let back = transfer_offset(pos, facing.opposite());
    let front = transfer_offset(pos, facing);
    let Some(cap) = level.capability(host, &ITEMS, back, Some(facing)) else { return false };
    let size = cap.size(host);
    // What the back inventory holds: each slot's item and which filters name it.
    let mut held: Vec<(usize, ItemResource, Vec<bool>)> = Vec::new();
    for slot in 0..size {
        let Some(resource) = cap.resource(host, slot) else { continue };
        if cap.amount(host, slot) == 0 {
            continue;
        }
        let names = match held.iter().find(|(_, r, _)| *r == resource) {
            Some((_, _, names)) => names.clone(),
            None => {
                let Some(stack) = resource.to_stack(1) else { continue };
                filters.naming(&*host, &stack)
            }
        };
        held.push((slot, resource, names));
    }
    let total = |host: &mut dyn ServerHost, r: &ItemResource| -> u32 { held.iter().filter(|(_, x, _)| x == r).map(|(slot, _, _)| cap.amount(host, *slot)).sum() };
    // Filters in order, then the rest with the default colour.
    let mut passes: Vec<(Option<usize>, u32, u32, Option<u8>)> = Vec::new();
    for (i, (f, _)) in filters.0.iter().enumerate() {
        let (min, max) = f.range(s.single);
        // A size range up to 0 sends nothing.
        if max > 0 {
            passes.push((Some(i), min.max(1), max, f.color));
        }
    }
    if s.auto_eject {
        passes.push((None, 1, if s.single { 1 } else { sorter_filters::MAX_STACK }, s.default));
    }
    let mut tried: Vec<ItemResource> = Vec::new();
    for (filter, min, max, color) in passes {
        tried.clear();
        for (_, resource, names) in &held {
            if tried.contains(resource) {
                continue;
            }
            tried.push(resource.clone());
            let ok = match filter {
                Some(i) => names[i],
                None => default_may_send(filters.0.iter().map(|(f, _)| f.allow_default).zip(names.iter().copied())),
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
                for (slot, r, _) in &held {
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

/// Whether there is an inventory at `dir` from `pos`, asked on the face toward `pos`.
fn inventory_at(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], dir: Direction) -> bool {
    level.capability(host, &ITEMS, transfer_offset(pos, dir), Some(dir.opposite())).is_some()
}

/// The way a sorter facing `facing` turns when nothing is behind it (`hasConnectedInventory`,
/// `BlockLogisticalSorter`, `tryWrenchRotate`): away from the first of `sides` that has an
/// inventory. `None` when it stays as it is.
pub(crate) fn auto_facing(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], facing: Direction, sides: &[Direction]) -> Option<Direction> {
    turned(facing, sides, |d| inventory_at(host, level, pos, d))
}

fn turned(facing: Direction, sides: &[Direction], mut inventory: impl FnMut(Direction) -> bool) -> Option<Direction> {
    if inventory(facing.opposite()) {
        return None;
    }
    sides.iter().copied().find(|d| inventory(*d)).map(Direction::opposite)
}

/// Neighbour changes seen by `update_shape`, which can't ask for capabilities: the sorter's next
/// tick looks (the position and the changed side).
static CHANGED: std::sync::Mutex<Vec<([i32; 3], Direction)>> = std::sync::Mutex::new(Vec::new());

fn changed_sides(pos: [i32; 3]) -> Vec<Direction> {
    let mut all = CHANGED.lock().unwrap_or_else(|e| e.into_inner());
    let sides = all.iter().filter(|(p, _)| *p == pos).map(|(_, d)| *d).collect();
    all.retain(|(p, _)| *p != pos);
    sides
}

fn facing_of(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Direction {
    level.block_property(host, pos, "facing").and_then(|f| crate::transfer::direction(&f)).unwrap_or(Direction::North)
}

struct Sorter;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Sorter {
    /// Placed with nothing behind it, it takes its back to an inventory beside it
    /// (`getStateForPlacement`).
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let facing = facing_of(&*host, level, pos);
        if let Some(to) = auto_facing(host, level, pos, facing, &Direction::ALL) {
            host.set_block_property(pos, "facing", crate::facing::name(to));
        }
    }

    fn update_shape(&self, _: &mut dyn mod_api::LevelTicksHost, event: &mut mod_api::UpdateShapeEvent) -> Option<mod_api::BlockState> {
        let change = ([event.pos.x, event.pos.y, event.pos.z], event.direction);
        let mut all = CHANGED.lock().unwrap_or_else(|e| e.into_inner());
        // A client's changes are never read: keep the list short.
        if all.len() >= 256 {
            all.remove(0);
        }
        all.push(change);
        None
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Sorter {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        Settings::default().write(&mut nbt);
        sorter_filters::write(&mut nbt, &[]);
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let changed = changed_sides(pos);
        if !changed.is_empty() {
            let facing = facing_of(&*host, level, pos);
            if let Some(to) = auto_facing(host, level, pos, facing, &changed) {
                host.set_block_property(pos, "facing", crate::facing::name(to));
            }
        }
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(SLOT_COUNT), None);
        // An older sorter had more menu data.
        fields.data.resize(DATA, 0);
        sorter_filters::migrate(host, level, pos, &mut fields.nbt, &mut fields.items);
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
            let facing = facing_of(&*host, level, pos);
            let filters = Enabled::read(&*host, &fields.nbt);
            if run(host, level, pos, facing, &filters, &mut s) {
                active = true;
                s.write(&mut fields.nbt);
            }
            delay = DELAY;
        }
        fields.nbt.insert("delay".into(), Tag::Int(delay));
        crate::active::show_after(host, level, pos, active, crate::active::SHORT);
        // `TileEntityLogisticalSorter.getRedstoneLevel`: full while active.
        crate::comparator::report(host, level, pos, if active { 15 } else { 0 });
        let mut d = s.data(pos, sorter_filters::hash(&sorter_filters::read(&fields.nbt)));
        d.push(crate::redstone::data(&fields.nbt));
        fields.data.copy_from_slice(&d);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    /// The default colour and the switches ([`button`]); filters change by their own payload.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        fields.items.resize(fields.items.len().max(SLOT_COUNT), None);
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, UPGRADES, event.context) || crate::redstone::press(&mut fields.nbt, event.context.id) {
            *event.entity = fields;
            return;
        }
        let mut s = Settings::read(&fields.nbt);
        match event.context.id {
            button::DEFAULT => s.default = step_color(s.default, false),
            button::DEFAULT_BACK => s.default = step_color(s.default, true),
            button::DEFAULT_CLEAR => s.default = None,
            button::AUTO => s.auto_eject = !s.auto_eject,
            button::SINGLE => s.single = !s.single,
            button::ROUND_ROBIN => {
                s.round_robin = !s.round_robin;
                s.rr_target = None;
            }
            _ => return,
        }
        s.write(&mut fields.nbt);
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: sorter_filters::SIZE[0],
            height: sorter_filters::SIZE[1],
            slots: crate::machine::screen_slots(screen_slots()),
            inventory_x: sorter_filters::INV[0],
            inventory_y: sorter_filters::INV[1],
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if let Some(b) = crate::machine_screen::click(&spec(), event.at, event.right) {
            return Some(b);
        }
        // Below is the player's inventory; outside, a click drops the held item.
        let own = [0.0, 0.0, sorter_filters::SIZE[0], sorter_filters::INV[1] - 1.0];
        if crate::machine_screen::window_covers(&spec(), event.at) || !crate::mb_screen::inside(event.at, own) {
            return None;
        }
        Some(sorter_filters::click(host, event.at, event.right))
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let Some(data) = shown(event.data) else { return };
        event.lines.extend(crate::machine_screen::tooltip(host, &spec(), 0, 0, 0, event.at, crate::redstone::shown(event.data[D_REDSTONE])));
        if crate::machine_screen::window_covers(&spec(), event.at) || !event.lines.is_empty() {
            return;
        }
        sorter_filters::tooltip(host, event.at, Some(&data), event.lines);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let Some(data) = shown(event.data) else { return };
        let draw = &mut *event.draw;
        sorter_filters::draw(host, draw, event.origin, &data);
        // The title, inventory label, upgrade window (muffling), redstone and security tabs.
        crate::machine_screen::draw(host, spec(), draw, event.origin, crate::redstone::shown(event.data[D_REDSTONE]));
    }
}

/// The upgrade input and output after the old filter slots (`AttributeUpgradeSupport.MUFFLING_ONLY`),
/// shown in the upgrade window: their real slots sit off the screen, as do the old filters'.
const UPGRADES: [usize; 2] = [FILTERS, FILTERS + 1];
pub(crate) const SLOT_COUNT: usize = FILTERS + 2;

fn screen_slots() -> Vec<Option<[f32; 2]>> {
    vec![Some([-10_000.0, -10_000.0]); SLOT_COUNT]
}

fn spec() -> crate::machine_screen::Spec {
    let label = [sorter_filters::INV[0], sorter_filters::SIZE[1] - 94.0];
    crate::machine_screen::Spec { width: sorter_filters::SIZE[0], height: sorter_filters::SIZE[1], inventory_label: label, ..crate::machine_screen::Spec::with("logistical_sorter", 0, UPGRADES, false) }
}

/// Only a muffling upgrade goes in the upgrade slot, and nothing in the old filter slots.
struct UpgradeSlot;

#[mod_api::horizon_part]
impl mod_api::MenuPart for UpgradeSlot {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, ID, UPGRADES, event);
        if event.container == mod_api::MenuContainer::Main && event.slot < FILTERS {
            event.may_place = false;
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    sorter_filters::register(r);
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
    fn the_slots_lie_in_the_panel() {
        crate::gui::assert_slots_inside("logistical_sorter", sorter_filters::SIZE, sorter_filters::INV[1], &screen_slots());
    }

    #[test]
    fn with_nothing_behind_it_turns_its_back_to_an_inventory() {
        use Direction::{East, North, South, West};
        // Facing east, its back is west: a chest there keeps it, whatever is elsewhere.
        assert_eq!(turned(East, &Direction::ALL, |d| d == West || d == North), None);
        // Nothing behind: a chest on the north turns it to face south.
        assert_eq!(turned(East, &Direction::ALL, |d| d == North), Some(South));
        // Only the changed sides are looked at.
        assert_eq!(turned(East, &[East], |d| d == East), Some(West));
        assert_eq!(turned(East, &[South], |d| d == North), None);
    }

    #[test]
    fn strict_default_keeps_the_filters_items() {
        assert!(default_may_send([]));
        assert!(default_may_send([(false, false), (true, true)]), "allow default");
        assert!(!default_may_send([(true, true), (false, true)]), "a filter names it");
    }

    #[test]
    fn round_robin_cycles() {
        let d = ['a', 'b', 'c'];
        assert_eq!(crate::transporters::pick_round_robin(&d, None), Some((0, 'b')));
        assert_eq!(crate::transporters::pick_round_robin(&d, Some('b')), Some((1, 'c')));
        assert_eq!(crate::transporters::pick_round_robin(&d, Some('c')), Some((2, 'a')));
        assert_eq!(crate::transporters::pick_round_robin(&d, Some('z')), Some((0, 'b')), "a gone target restarts");
        assert_eq!(crate::transporters::pick_round_robin(&['a'], Some('a')), Some((0, 'a')));
        assert_eq!(crate::transporters::pick_round_robin::<char>(&[], None), None);
    }

    #[test]
    fn settings_and_menu_data_round_trip() {
        assert_eq!(step_color(None, false), Some(0));
        assert_eq!(step_color(None, true), Some(17));
        assert_eq!(step_color(Some(0), true), None);
        assert_eq!(step_color(Some(17), false), None);
        let s = Settings { default: Some(4), auto_eject: true, round_robin: true, rr_target: Some(([1, -2, 3], Direction::East)), ..Default::default() };
        let mut nbt = Compound::new();
        s.write(&mut nbt);
        assert_eq!(Settings::read(&nbt), s);
        let mut d = s.data([-70_000, 64, 3], -123_456_789);
        assert_eq!(d.len(), D_REDSTONE);
        assert!(shown(&d).is_none(), "not all there yet");
        d.push(0);
        let v = shown(&d).unwrap();
        assert_eq!((v.pos, v.hash, v.default, v.auto, v.single, v.round_robin), ([-70_000, 64, 3], -123_456_789, 5, true, false, true));
        assert_eq!((UPGRADES[0], screen_slots().len()), (12, SLOT_COUNT), "the upgrade slot stays at 12");
    }
}
