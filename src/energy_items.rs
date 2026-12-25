//! Items that hold Mekanism energy: the energy tablet and the energy cubes as items.
//!
//! The joules sit in the item's `mekanism:energy` component, the id Mekanism's loot tables copy
//! from its block entities (`data/mekanism/loot_table/blocks/*_energy_cube.json`). Its value
//! here is one long; Mekanism's own encoding isn't in its data, so a stack carried over from a
//! Java world reads as empty (PORT.md, `assumed`).

use crate::config::{self, gear};
use mod_api::{Host, ITEM_ENERGY_LONG, ItemKey, ItemPlace, ItemResource, ItemStack, LongEnergyHandler, Registrar, ServerHost, Tag, Transaction};
use std::sync::OnceLock;

static KEYS: OnceLock<Vec<(ItemKey, Holds)>> = OnceLock::new();
/// The energy tablet, the one gear item energy can be drawn from.
static TABLET: OnceLock<ItemKey> = OnceLock::new();

/// Resolves the energy items' keys once, at registration.
pub fn register(r: &mut dyn Registrar) {
    let keys: Vec<(ItemKey, Holds)> = ENERGY_ITEMS.iter().map(|(id, holds)| (r.item_key(id), *holds)).collect();
    let tablet = r.item_key("mekanism:energy_tablet");
    for (key, holds) in &keys {
        // The cubes are block items: only their decorator shows their charge.
        let cube = matches!(holds, Holds::Cube(_));
        if cube || *key == tablet {
            r.item_part(*key, UprightBar);
        }
        if !cube {
            r.item_part(*key, Bar);
        }
    }
    let _ = KEYS.set(keys);
    let _ = TABLET.set(tablet);
    for id in ENERGY_ITEMS.iter().map(|(id, _)| *id).chain(crate::modules::Kind::ALL.map(crate::modules::Kind::item_id)) {
        provide(r, id);
    }
    crate::energy_blocks::register(r);
}

pub const COMPONENT: &str = "mekanism:energy";
/// The creative cube's tier in `ENERGY_CUBE_CAPACITY`.
const CREATIVE_CUBE: usize = 4;

/// What an energy item holds when full, and how fast it charges.
#[derive(Clone, Copy)]
pub enum Holds {
    /// `GearConfig`'s `maxEnergy` and `chargeRate` (percent of the maximum a tick).
    Gear(&'static config::Int, &'static config::Float),
    /// `EnergyCubeTier`: its capacity and output.
    Cube(usize),
}

impl Holds {
    pub fn capacity(self) -> i64 {
        match self {
            Self::Gear(max, _) => max.get(),
            Self::Cube(tier) => config::tiers::ENERGY_CUBE_CAPACITY[tier].get(),
        }
    }
    fn rate(self) -> i64 {
        match self {
            Self::Gear(max, percent) => rate_of(max.get(), percent.get()),
            Self::Cube(tier) => config::tiers::ENERGY_CUBE_OUTPUT[tier].get(),
        }
    }
}

/// `EnergyUtils.calculateRate`: `percent` of the capacity a tick, at least 1.
pub fn rate_of(capacity: i64, percent: f64) -> i64 {
    ((capacity as f64 * percent / 100.0) as i64).clamp(1, i64::from(i32::MAX))
}

/// Item id and what it holds.
pub const ENERGY_ITEMS: [(&str, Holds); 12] = [
    ("mekanism:electric_bow", Holds::Gear(&gear::ELECTRIC_BOW_MAX_ENERGY, &gear::ELECTRIC_BOW_CHARGE_RATE)),
    ("mekanism:portable_teleporter", Holds::Gear(&gear::PORTABLE_TELEPORTER_MAX_ENERGY, &gear::PORTABLE_TELEPORTER_CHARGE_RATE)),
    ("mekanism:atomic_disassembler", Holds::Gear(&gear::DISASSEMBLER_MAX_ENERGY, &gear::DISASSEMBLER_CHARGE_RATE)),
    ("mekanism:energy_tablet", Holds::Gear(&gear::TABLET_MAX_ENERGY, &gear::TABLET_CHARGE_RATE)),
    ("mekanism:free_runners", Holds::Gear(&gear::FREE_RUNNER_MAX_ENERGY, &gear::FREE_RUNNER_CHARGE_RATE)),
    ("mekanism:free_runners_armored", Holds::Gear(&gear::FREE_RUNNER_MAX_ENERGY, &gear::FREE_RUNNER_CHARGE_RATE)),
    ("mekanism:robit", Holds::Gear(&gear::ROBIT_MAX_ENERGY, &gear::ROBIT_CHARGE_RATE)),
    ("mekanism:basic_energy_cube", Holds::Cube(0)),
    ("mekanism:advanced_energy_cube", Holds::Cube(1)),
    ("mekanism:elite_energy_cube", Holds::Cube(2)),
    ("mekanism:ultimate_energy_cube", Holds::Cube(3)),
    ("mekanism:creative_energy_cube", Holds::Cube(4)),
];

struct Energy;
impl mod_api::Component for Energy {
    type Value = i64;
    fn id(&self) -> &str {
        COMPONENT
    }
    fn decode(&self, value: &Tag) -> Option<i64> {
        match value {
            Tag::Long(v) => Some(*v),
            Tag::Int(v) => Some(i64::from(*v)),
            _ => None,
        }
    }
    fn encode(&self, value: i64) -> Tag {
        Tag::Long(value)
    }
}

/// The joules a stack holds, if it carries Mekanism energy.
pub fn stored(stack: &ItemStack) -> Option<i64> {
    stack.get(&Energy).map(|v| v.max(0))
}

/// How much an item of this kind holds when full, if it holds Mekanism energy at all.
pub fn capacity(_: &dyn Host, stack: &ItemStack) -> Option<i64> {
    capacity_of(stack)
}

/// [`capacity`] without a host (crafting assembles without one).
pub fn capacity_of(stack: &ItemStack) -> Option<i64> {
    if let Some(cap) = crate::modules::capacity_of(stack) {
        return Some(cap);
    }
    holds(stack).map(Holds::capacity)
}

fn holds(stack: &ItemStack) -> Option<Holds> {
    KEYS.get()?.iter().find(|(key, _)| *key == stack.item()).map(|(_, h)| *h)
}

/// The capacity of the items `Capabilities.ENERGY` answers nothing for but whose container a
/// tooltip and a recipe see (`ContainerType.getCapOrUnexposed`).
fn unexposed_capacity(id: &str) -> Option<i64> {
    if let Some(tier) = id.strip_prefix("mekanism:").and_then(|n| n.strip_suffix("_induction_cell")) {
        let tier = ["basic", "advanced", "elite", "ultimate"].iter().position(|t| *t == tier)?;
        return Some(config::tiers::INDUCTION_CELL_CAPACITY[tier].get());
    }
    match id {
        crate::laser::AMPLIFIER => Some(crate::laser::amplifier_storage()),
        "mekanism:laser_tractor_beam" => Some(crate::laser::tractor_storage()),
        _ => None,
    }
}

/// How much the item with this id holds, gear or block (`ContainerType.ENERGY.getCapOrUnexposed`).
pub fn full_capacity(stack: &ItemStack, id: &str) -> Option<i64> {
    outside(stack).map(|o| o.capacity).or_else(|| unexposed_capacity(id))
}

/// The most joules an item takes a tick.
fn charge_rate(stack: &ItemStack, capacity: i64) -> i64 {
    match crate::modules::kind_of(stack) {
        Some(kind) => rate_of(capacity, kind.charge_rate()),
        None => holds(stack).map_or(i64::MAX, Holds::rate),
    }
}

/// Takes up to `max` joules out of a stack holding `stored`: what came, and the stack after.
/// A creative cube gives without emptying.
pub fn discharge(stack: &ItemStack, stored: i64, max: i64) -> (i64, ItemStack) {
    let taken = stored.min(max).max(0);
    if stored == i64::MAX {
        return (taken, stack.clone());
    }
    let mut out = stack.clone();
    let _ = out.set(&Energy, stored - taken);
    (taken, out)
}

/// The stack holding `energy` joules.
pub fn with_stored(stack: &ItemStack, energy: i64) -> ItemStack {
    let mut out = stack.clone();
    let _ = out.set(&Energy, energy.max(0));
    out
}

/// `ItemEnergized`'s bar: the share charged, in Mekanism's energy colour (`energyColor`).
/// `StorageUtils.getBarWidth` rounds it to 13 pixels.
pub fn bar(stored: i64, capacity: i64) -> (i32, u32) {
    let share = if capacity <= 0 { 0.0 } else { stored.clamp(0, capacity) as f64 / capacity as f64 };
    ((13.0 * share).round() as i32, 0x3C_FE_9A)
}

/// `GenericBarDecorator`'s vertical bar on an icon at `at`: its black strip, two pixels wide, and
/// the bar `filled` pixels up its left one.
pub fn upright_bar(at: [f32; 2], filled: i32) -> [[f32; 4]; 2] {
    let filled = filled.clamp(0, 13) as f32;
    let (x, y) = (at[0] + 1.0, at[1] + 2.0);
    [[x, y, 2.0, 13.0], [x, y + 13.0 - filled, 1.0, filled]]
}

pub(crate) fn draw_upright_bar(event: &mut mod_api::ItemDecorationsEvent<'_>, filled: i32, rgb: u32) {
    let [strip, bar] = upright_bar([event.x, event.y], filled);
    event.draw.fill(strip, 0xFF00_0000);
    if filled > 0 {
        event.draw.fill(bar, 0xFF00_0000 | rgb);
    }
}

/// The vertical energy bar of the energy cubes and the energy tablet
/// (`ClientRegistration.registerItemDecorations`), hidden while empty.
struct UprightBar;

#[mod_api::horizon_part]
impl mod_api::ItemPart for UprightBar {
    fn item_decorations(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ItemDecorationsEvent<'_>) {
        let Some(holds) = holds(event.stack) else { return };
        let cap = holds.capacity();
        let stored = if matches!(holds, Holds::Cube(CREATIVE_CUBE)) { cap } else { stored(event.stack).unwrap_or(0) };
        if stored > 0 {
            let (filled, color) = bar(stored, cap);
            draw_upright_bar(event, filled, crate::settings::client_color(host, &gear_color_key(), color));
        }
    }
}

pub(crate) struct Bar;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Bar {
    fn item_bar(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ItemBarEvent<'_>) {
        let Some(cap) = capacity(host, event.stack) else { return };
        let stored = stored(event.stack).unwrap_or(0);
        // `EnergyContainerType.isBarVisible` hides an empty one's, `ItemEnergized` a stack's.
        if cap == i64::MAX || stored == 0 || event.stack.count() > 1 {
            return;
        }
        let (width, color) = bar(stored, cap);
        // `ClientConfig.energyColor`.
        *event.bar = Some((width, crate::settings::client_color(host, &gear_color_key(), color)));
    }
}

fn gear_color_key() -> String {
    config::client::ENERGY_COLOR.0.key()
}

/// How an item takes and gives energy from outside (`Capabilities.ENERGY.item()`): slots, pads and
/// other mods. Gear spends its own itself, but nothing draws it (`BasicEnergyContainer.manualOnly`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outside {
    pub capacity: i64,
    /// The most joules a tick, each way.
    pub rate: i64,
    pub takes: bool,
    pub gives: bool,
}

pub fn outside(stack: &ItemStack) -> Option<Outside> {
    if let Some(capacity) = capacity_of(stack) {
        let gives = TABLET.get() == Some(&stack.item()) || matches!(holds(stack), Some(Holds::Cube(_)));
        return Some(Outside { capacity, rate: charge_rate(stack, capacity), takes: true, gives });
    }
    crate::energy_blocks::outside(stack)
}

/// Whether the item can be charged and isn't full (`EnergyInventorySlot.canDrain`).
pub fn takes(stack: &ItemStack) -> bool {
    outside(stack).is_some_and(|o| o.takes && stored(stack).unwrap_or(0) < o.capacity)
}

/// What each of `count` stacked items moves of `max`, with `room` in each.
fn each(max: i64, count: u32, room: i64, rate: i64) -> i64 {
    (max.max(0) / i64::from(count.max(1))).min(room.max(0)).min(rate)
}

/// Puts up to `max` joules into a stack, evenly in each of its items, at their rate: what went,
/// and the stack after.
pub fn charge(_: &dyn Host, stack: &ItemStack, max: i64) -> (i64, ItemStack) {
    let mut out = stack.clone();
    let Some(o) = outside(stack).filter(|o| o.takes) else { return (0, out) };
    let now = stored(stack).unwrap_or(0);
    let each = each(max, stack.count(), o.capacity - now, o.rate);
    if each > 0 {
        let _ = out.set(&Energy, now + each);
    }
    (each * i64::from(stack.count()), out)
}

/// Takes up to `max` joules out of a stack, evenly from each of its items, at their rate: what
/// came, and the stack after.
pub fn drain(stack: &ItemStack, max: i64) -> (i64, ItemStack) {
    let mut out = stack.clone();
    let Some(o) = outside(stack).filter(|o| o.gives) else { return (0, out) };
    let now = stored(stack).unwrap_or(0);
    let each = each(max, stack.count(), now, o.rate);
    // A creative cube gives without emptying.
    if each > 0 && now != i64::MAX {
        let _ = out.set(&Energy, now - each);
    }
    (each.saturating_mul(i64::from(stack.count())), out)
}

/// The item's energy at a place, for other mods.
struct OwnItem(ItemPlace);

impl OwnItem {
    fn one(&self, host: &mut dyn ServerHost) -> Option<ItemStack> {
        use crate::machine::Stack;
        self.0.stack(host).map(|s| s.with_count(1))
    }

    fn put(&self, host: &mut dyn ServerHost, tx: &Transaction, stack: &ItemStack, moved: (i64, ItemStack)) -> u64 {
        let (went, after) = moved;
        let done = went > 0 && (after == *stack || self.0.exchange(host, tx, &ItemResource::of(&after), 1) == 1);
        if done { went as u64 } else { 0 }
    }
}

impl LongEnergyHandler for OwnItem {
    fn amount(&self, host: &mut dyn ServerHost) -> u64 {
        self.one(host).and_then(|s| stored(&s)).unwrap_or(0).max(0) as u64
    }
    fn capacity(&self, host: &mut dyn ServerHost) -> u64 {
        self.one(host).and_then(|s| outside(&s)).map_or(0, |o| o.capacity.max(0) as u64)
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u64) -> u64 {
        let Some(stack) = self.one(host) else { return 0 };
        let moved = charge(&*host, &stack, amount.min(i64::MAX as u64) as i64);
        self.put(host, tx, &stack, moved)
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u64) -> u64 {
        let Some(stack) = self.one(host) else { return 0 };
        self.put(host, tx, &stack, drain(&stack, amount.min(i64::MAX as u64) as i64))
    }
}

/// Answers the item energy capability for `id`.
pub fn provide(r: &mut dyn Registrar, id: &str) {
    r.item_capability(&ITEM_ENERGY_LONG, id, |_, place: &ItemPlace| Some(Box::new(OwnItem(place.clone())) as Box<dyn LongEnergyHandler>));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unexposed_items_have_a_capacity() {
        assert_eq!(unexposed_capacity("mekanism:laser_amplifier"), Some(crate::laser::amplifier_storage()));
        assert_eq!(unexposed_capacity("mekanism:elite_induction_cell"), Some(config::tiers::INDUCTION_CELL_CAPACITY[2].get()));
        assert_eq!(unexposed_capacity("mekanism:crusher"), None);
        assert!(ENERGY_ITEMS.iter().any(|(id, h)| *id == "mekanism:robit" && h.capacity() == 1_000));
    }

    #[test]
    fn the_upright_bar_rises_from_the_icons_bottom_left() {
        assert_eq!(bar(500_000, 1_000_000).0, 7);
        assert_eq!(upright_bar([10.0, 20.0], 7), [[11.0, 22.0, 2.0, 13.0], [11.0, 28.0, 1.0, 7.0]]);
        assert_eq!(upright_bar([0.0, 0.0], 13)[1], [1.0, 2.0, 1.0, 13.0]);
    }

    #[test]
    fn stacked_items_move_the_same_each() {
        assert_eq!(each(300, 1, 1_000, 1_000), 300);
        assert_eq!(each(300, 1, 100, 1_000), 100);
        assert_eq!(each(300, 1, 1_000, 10), 10);
        // Seven joules for three items: two each.
        assert_eq!(each(7, 3, 1_000, 10), 2);
        assert_eq!(each(2, 3, 1_000, 10), 0);
        assert_eq!(each(-5, 1, 1_000, 10), 0);
    }

    #[test]
    fn energy_items_name_mekanism_items() {
        let items = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon");
        for (id, holds) in ENERGY_ITEMS {
            let name = id.split(':').nth(1).unwrap();
            assert!(items.join(format!("item/{name}.json")).exists() || items.join(format!("block/{name}.json")).exists(), "{id}");
            assert!(holds.capacity() > 0);
        }
    }

    #[test]
    fn gear_charges_a_percent_a_tick() {
        assert_eq!(ENERGY_ITEMS.map(|(_, h)| h.capacity())[..6], [128, 1_000, 1_500, 1_250, 430, 430]);
        assert_eq!(ENERGY_ITEMS.map(|(_, h)| h.rate())[..6], [1, 10, 15, 12, 4, 4]);
        assert_eq!(rate_of(10, 1.0), 1, "never nothing");
        assert_eq!(rate_of(i64::MAX, 100.0), i64::from(i32::MAX));
    }
}
