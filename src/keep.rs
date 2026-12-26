//! Machines, generators, factories, energy cubes and fluid and chemical tanks keep what they hold
//! when broken, as Mekanism's loot tables copy it from the block entity onto the drop
//! (`minecraft:copy_components` of `mekanism:energy`, `items`, `chemicals`, `fluids`, `heat`,
//! `upgrades`). Horizon's block entities carry no such components, so the port does it itself:
//! on a break or an explosion the block's items leave it (nothing spills) and its saved data
//! waits for the drop, which `loot_drops` patches; placing the item puts both back.
//!
//! The joules go in `mekanism:energy` (one long, as energy items keep them, so a broken energy
//! cube charges machines from a slot); everything else in `mekanism:saved_data`, a component of
//! this port: Mekanism's own components have Java codecs this port doesn't reproduce.
//! Bins keep their contents their own way (`bins.rs`). Destroyed by a command
//! (`/setblock ... destroy`), a piston, a mob or another mod, no `break_block` comes first:
//! `block_drops` ([`level_drops`]) then reads the block entity while it still stands and patches
//! the drop. `/loot ... mine` only rolls the table: there the table's own `mekanism:kept`
//! ([`loot_function`]) reads the block entity still standing.
//!
//! The block entities also answer `block_entity_collect_components`
//! (`BlockEntity.collectImplicitComponents`, [`Collect`]) with their joules and saved data, so a
//! creative player's Ctrl pick-block gives an item holding the block's state, as Mekanism's.
//! Item slots aren't in it: the hook gets no host to write stacks with.

use crate::entity_data::EntityData;
use crate::energy_items;
use crate::generated::KEEPS_CONTENTS;
use mod_api::{BlockKey, Compound, HostTransaction, ItemKey, ItemStack, Registrar, ServerHost, Tag};
use std::sync::{Mutex, OnceLock};

/// The component holding a broken block's saved data and items.
pub const COMPONENT: &str = "mekanism:saved_data";

/// Saved-data keys that stay with the block: identity, position, and items (moved one by one).
const LEFT_OUT: [&str; 5] = ["id", "x", "y", "z", "Items"];

static BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();
static ITEMS: OnceLock<Vec<ItemKey>> = OnceLock::new();

/// What a block being broken held, by position, from `break_block` to `loot_drops`.
static BREAKING: Mutex<Vec<([i32; 3], Kept)>> = Mutex::new(Vec::new());

/// What a broken block hands its drop.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    /// Joules, if the block had an energy buffer.
    pub energy: Option<i64>,
    /// Its saved data without `LEFT_OUT`, and its items under `items` as `{slot, item}`.
    pub saved: Compound,
}

impl Kept {
    /// Splits a block entity's saved data: the joules apart, identity and items left out.
    pub fn of(data: &Compound, items: Vec<(u32, Compound)>) -> Self {
        let mut saved = Compound::new();
        let mut energy = None;
        for (key, tag) in data.iter() {
            let name = key.to_string_lossy();
            if LEFT_OUT.contains(&name.as_ref()) {
                continue;
            }
            if name == crate::upgrade_install::KEY {
                if let Some(upgrades) = crate::upgrade_install::kept(data) {
                    saved.insert(key.clone(), upgrades);
                }
                continue;
            }
            if name == "energy" {
                energy = match tag {
                    Tag::Int(v) => Some(i64::from(*v)),
                    Tag::Long(v) => Some(*v),
                    _ => None,
                };
                continue;
            }
            saved.insert(key.clone(), tag.clone());
        }
        if !items.is_empty() {
            let list = items
                .into_iter()
                .map(|(slot, item)| {
                    let mut c = Compound::new();
                    c.insert("slot".into(), Tag::Int(slot as i32));
                    c.insert("item".into(), Tag::Compound(item));
                    Tag::Compound(c)
                })
                .collect();
            saved.insert("items".into(), Tag::List(list));
        }
        Kept { energy, saved }
    }

    /// The components a drop gets; none for a block that held nothing.
    fn components(self) -> Vec<(&'static str, Tag)> {
        let mut out = Vec::new();
        if !self.is_empty() {
            if let Some(energy) = self.energy.filter(|e| *e > 0) {
                out.push((energy_items::COMPONENT, Tag::Long(energy)));
            }
            out.push((COMPONENT, Tag::Compound(self.saved)));
        }
        out
    }

    /// Whether there is anything worth carrying (an empty machine drops a plain item, so it
    /// stacks with others). A factory with auto-sort on carries it (`MekanismDataComponents.SORTING`).
    pub fn is_empty(&self) -> bool {
        self.energy.unwrap_or(0) <= 0
            && !self.saved.contains_key(&"items".into())
            && !self.saved.contains_key(&crate::upgrade_install::KEY.into())
            && !holds_something(&self.saved)
            && !crate::factory_sort::is_on(&self.saved)
            && !settings_changed(&self.saved)
    }

    /// The data to merge into a placed block, and its items by slot.
    pub fn restore(&self) -> (Compound, Vec<(u32, Compound)>) {
        let mut data = Compound::new();
        let mut items = Vec::new();
        for (key, tag) in self.saved.iter() {
            if key.to_string_lossy() == "items" {
                if let Tag::List(list) = tag {
                    for entry in list {
                        let Tag::Compound(c) = entry else { continue };
                        if let (Some(Tag::Int(slot)), Some(Tag::Compound(item))) = (c.get(&"slot".into()), c.get(&"item".into())) {
                            items.push((*slot as u32, item.clone()));
                        }
                    }
                }
                continue;
            }
            data.insert(key.clone(), tag.clone());
        }
        if let Some(energy) = self.energy {
            data.insert("energy".into(), Tag::Int(crate::energy::clamp_i32(energy)));
        }
        (data, items)
    }
}

/// Whether saved tanks hold anything: a `chemicals` or `fluids` list with a non-empty entry.
pub fn holds_something(saved: &Compound) -> bool {
    ["chemicals", "fluids"].iter().any(|key| match saved.get(&(*key).into()) {
        Some(Tag::List(list)) => list.iter().any(|t| match t {
            Tag::Compound(c) => c.iter().any(|(k, v)| {
                let k = k.to_string_lossy();
                // A chemical's `amount`, a fluid's `Amount` (`tanks::write_fluids`).
                (k.eq_ignore_ascii_case("amount") || k == "count") && !matches!(v, Tag::Long(0) | Tag::Int(0))
            }),
            _ => false,
        }),
        _ => false,
    })
}

/// Whether the block's settings differ from a new one's, so its drop carries them as
/// Mekanism's loot tables copy `redstone_control`, the laser amplifier's `min_threshold`,
/// `max_threshold`, `delay` and `redstone_output`, the separator's and chemical tanks'
/// `dump_mode`s, the stabilizer's chunks and the resistive heater's `energy_usage` (an item
/// holds a component only while it isn't the default, so a plain drop still stacks).
fn settings_changed(saved: &Compound) -> bool {
    let text = |key: &str| match saved.get(&key.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    };
    let fresh = crate::laser::Amp::read(&Compound::new());
    let amp = crate::laser::Amp::read(saved);
    crate::redstone::mode(saved) != 0
        || (amp.min, amp.max, amp.delay, amp.output) != (fresh.min, fresh.max, fresh.delay, fresh.output)
        || ["dump_left", "dump_right", "dumping"].iter().any(|k| text(k).is_some_and(|m| m != "idle"))
        || (saved.contains_key(&"chunks".into()) && crate::stabilizer::Chunks::read(saved) != crate::stabilizer::Chunks::default())
        || saved.contains_key(&"usage".into()) && crate::heat::usage(saved) != crate::heat::RESISTIVE_USAGE
}

fn keeps(host: &dyn mod_api::Host, pos: [i32; 3]) -> bool {
    let Some(level) = host.level(host.dimension()) else { return false };
    let Some(block) = level.block(host, pos) else { return false };
    BLOCKS.get().is_some_and(|b| b.contains(&block))
}

/// Breaking (or blowing up) a block that keeps its contents: its items leave it and wait for
/// its drop with its saved data.
pub fn break_block(host: &mut dyn ServerHost, pos: [i32; 3]) {
    if !keeps(&*host, pos) {
        return;
    }
    let Some(level) = host.level(host.dimension()) else { return };
    let Some(entity) = host.block_entity(level, pos) else { return };
    let Some(data) = entity.data(&*host) else { return };
    let mut items = Vec::new();
    let mut slot = 0u32;
    while let Ok(stack) = entity.item_slot(&*host, slot) {
        if let Some(nbt) = stack.and_then(|s| s.to_nbt(&*host)) {
            items.push((slot, nbt));
        }
        slot += 1;
        if slot > 256 {
            break;
        }
    }
    let mut kept = Kept::of(&data, items.clone());
    // Radioactive chemicals escape into the world, and leave the drop (`dumpRadiation`).
    crate::radiation::dump_chemicals(host, pos, &mut kept.saved);
    if !items.is_empty() {
        let _: Result<(), ()> = host.transaction(|h, tx| {
            for (slot, _) in &items {
                let _ = entity.set_item_slot(h, tx, *slot, None);
            }
            Ok(())
        });
    }
    let mut breaking = BREAKING.lock().unwrap();
    breaking.retain(|(p, _)| *p != pos);
    // A creative break makes no drop: forget the oldest so the list stays small.
    if breaking.len() >= 64 {
        breaking.remove(0);
    }
    breaking.push((pos, kept));
}

/// A broken block's drop carries what the block held.
pub fn loot_drops(event: &mut mod_api::LootDropsEvent<'_>) {
    let Some((pos, _)) = event.context.block else { return };
    let kept = {
        let mut breaking = BREAKING.lock().unwrap();
        let Some(i) = breaking.iter().position(|(p, _)| *p == pos) else { return };
        breaking.remove(i).1
    };
    let Some(items) = ITEMS.get() else { return };
    let Some(drop) = event.drops.iter_mut().find(|s| items.contains(&s.item())) else { return };
    patch_drop(drop, kept);
}

/// The block whose table is being rolled: its position and data.
type Rolled = ([i32; 3], Compound);

thread_local! {
    /// Between a table's enchantment read and its `mekanism:kept`.
    static ROLLED: std::cell::RefCell<Option<Rolled>> = const { std::cell::RefCell::new(None) };
    /// The last block [`loot_function`] read, whose drop [`level_drops`] may write again.
    static READ: std::cell::Cell<Option<[i32; 3]>> = const { std::cell::Cell::new(None) };
}

/// A table reads an enchantment: our tables ask silk touch's for a bonus of nothing (`KEPT_LOOT`
/// in tools/convert.py), only because this names the block.
pub fn enchanted_block_loot(level: &dyn mod_api::LevelHost, event: &mod_api::EnchantedBlockLootEvent<'_>) {
    if event.enchantment.to_string() == "minecraft:silk_touch" {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        ROLLED.with_borrow_mut(|r| *r = level.block_entity_data_at(pos).map(|data| (pos, data)));
    }
}

/// `mekanism:kept`: the drop takes what its block holds. A break [`break_block`] saw has emptied
/// the block already, and its drop gets the contents after the roll.
pub fn loot_function(event: &mut mod_api::LootFunctionEvent<'_>) {
    if event.kind != "mekanism:kept" {
        return;
    }
    READ.set(None);
    let Some((pos, data)) = ROLLED.take() else { return };
    let item = event.stack.item;
    let mut put = |id: &str, tag: Tag| event.stack.components.push((id.to_owned(), Some(tag)));
    if let Some(capacity) = crate::bins::item_capacity(item) {
        if !crate::bins::is_breaking(pos)
            && let Some(contents) = crate::bins::saved_contents(&data, capacity.is_none())
        {
            put(crate::bins::CONTENTS, Tag::Compound(contents));
        }
    } else if let Some(packed) = crate::cardboard::packed(item, &data) {
        put(crate::cardboard::COMPONENT, Tag::Compound(packed));
    } else if ITEMS.get().is_some_and(|items| items.contains(&item)) && !BREAKING.lock().unwrap().iter().any(|(p, _)| *p == pos) {
        READ.set(Some(pos));
        for (id, tag) in Kept::of(&data, saved_items(&data)).components() {
            put(id, tag);
        }
    }
}

/// Writes what a block held onto its drop.
fn patch_drop(drop: &mut ItemStack, kept: Kept) {
    let mut patch = drop.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    patch.remove(&COMPONENT.into());
    patch.remove(&energy_items::COMPONENT.into());
    for (id, tag) in kept.components() {
        patch.insert(id.into(), tag);
    }
    let _ = drop.set_components(patch);
}

/// A saved `Items` list as `(slot, stack)`, the shape [`Kept::of`] takes.
pub fn saved_items(data: &Compound) -> Vec<(u32, Compound)> {
    let Some(Tag::List(list)) = data.get(&"Items".into()) else { return Vec::new() };
    list.iter()
        .filter_map(|tag| {
            let Tag::Compound(c) = tag else { return None };
            let slot = match c.get(&"Slot".into())? {
                Tag::Byte(v) => u32::from(*v as u8),
                Tag::Short(v) => u32::try_from(*v).ok()?,
                Tag::Int(v) => u32::try_from(*v).ok()?,
                _ => return None,
            };
            let mut item = c.clone();
            item.remove(&"Slot".into());
            Some((slot, item))
        })
        .collect()
}

/// Radioactive chemicals of blocks [`level_drops`] handled, to release on the next server tick
/// (`block_drops` can't write to the level), with the dimension they are in.
static LEAKS: Mutex<Vec<(String, [i32; 3], f64)>> = Mutex::new(Vec::new());

/// The drop of a block no player broke (`/setblock ... destroy`, a piston, a mob, another mod):
/// its block entity still stands, so its drop takes what it holds, as `copy_components` does.
/// A break [`break_block`] saw already has its contents on the drop.
pub fn level_drops(level: &dyn mod_api::LevelHost, event: &mut mod_api::BlockDropsEvent<'_>) {
    if event.breaker.is_some() {
        return;
    }
    let Some(items) = ITEMS.get() else { return };
    let Some(drop) = event.drops.iter_mut().find(|d| items.contains(&d.stack.item())) else { return };
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    let waiting = {
        let mut breaking = BREAKING.lock().unwrap();
        breaking.iter().position(|(p, _)| *p == pos).map(|i| breaking.remove(i).1)
    };
    let kept = match waiting {
        Some(kept) => kept,
        None => {
            if carried(&drop.stack).is_some() && READ.take() != Some(pos) {
                return;
            }
            let Some(data) = event.block_entity.and_then(|e| level.block_entity_data(e)) else { return };
            let mut kept = Kept::of(&data, saved_items(&data));
            let leak = crate::radiation::take_radioactive(&mut kept.saved);
            if leak > 0.0 {
                LEAKS.lock().unwrap().push((event.dimension.key().to_string(), pos, leak));
            }
            kept
        }
    };
    patch_drop(&mut drop.stack, kept);
}

/// Releases the radiation [`level_drops`] left waiting in the host's level (`dumpRadiation`).
pub fn tick(host: &mut dyn ServerHost) {
    let here = host.dimension().to_owned();
    let leaks: Vec<_> = LEAKS.lock().unwrap().extract_if(.., |(d, _, _)| *d == here).collect();
    for (_, pos, magnitude) in leaks {
        crate::radiation::radiate(host, pos, magnitude);
    }
}

/// What an item carries for the block it places.
fn carried(stack: &ItemStack) -> Option<Kept> {
    let nbt = stack.components()?.as_nbt();
    let saved = match nbt.get(&COMPONENT.into()) {
        Some(Tag::Compound(c)) => Some(c.clone()),
        _ => None,
    };
    let energy = match nbt.get(&energy_items::COMPONENT.into()) {
        Some(Tag::Long(v)) => Some(*v),
        Some(Tag::Int(v)) => Some(i64::from(*v)),
        _ => None,
    };
    if saved.is_none() && energy.is_none() {
        return None;
    }
    Some(Kept { energy, saved: saved.unwrap_or_default() })
}

/// Placing an item that carries a block's contents puts them back.
struct KeptItem;

#[mod_api::horizon_part]
impl mod_api::ItemPart for KeptItem {
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::OnBlockPlacedByEvent<'_>) {
        let Some(kept) = carried(event.stack) else { return };
        let Some(level) = host.level(host.dimension()) else { return };
        let Some(entity) = host.block_entity(level, event.pos) else { return };
        let (mut data, items) = kept.restore();
        // An induction cell holds more than a machine's buffer can.
        if let Some(energy) = kept.energy
            && let Some(cell) = crate::induction::cell_energy(&*host, level, event.pos, energy)
        {
            data.insert("energy".into(), Tag::Long(cell));
        }
        if !data.is_empty() {
            let _ = entity.merge(host, data);
        }
        if !items.is_empty() {
            let stacks: Vec<(u32, ItemStack)> = items.iter().filter_map(|(slot, nbt)| Some((*slot, ItemStack::from_nbt(&*host, nbt)?))).collect();
            let _: Result<(), ()> = host.transaction(|h, tx| {
                for (slot, stack) in stacks {
                    let _ = entity.set_item_slot(h, tx, slot, Some(stack));
                }
                Ok(())
            });
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let _ = BLOCKS.set(KEEPS_CONTENTS.iter().map(|id| r.block_key(id)).collect());
    let items: Vec<ItemKey> = KEEPS_CONTENTS.iter().map(|id| r.item_key(id)).collect();
    // Their drop carries the slots, so nothing scatters (a Java `TileEntityMekanism` is no
    // `Container`).
    for block in BLOCKS.get().into_iter().flatten() {
        r.block_container_keeps_contents(block);
    }
    for item in &items {
        r.item_part(*item, KeptItem);
    }
    let _ = ITEMS.set(items);
    for id in KEEPS_CONTENTS {
        let kind = r.block_entity_type_key(&crate::comparator::block_entity_type(id));
        let _ = r.block_entity_part(&kind, Collect);
    }
}

/// What a block's item takes from its block entity (`collectImplicitComponents`): the joules in
/// `mekanism:energy`, the rest of its saved data in `mekanism:saved_data`, nothing for a block
/// that holds nothing (so a picked block stacks).
pub fn collected(data: &Compound) -> Option<Compound> {
    let kept = Kept::of(data, Vec::new());
    if kept.is_empty() {
        return None;
    }
    let mut out = Compound::new();
    if let Some(energy) = kept.energy.filter(|e| *e > 0) {
        out.insert(energy_items::COMPONENT.into(), Tag::Long(energy));
    }
    out.insert(COMPONENT.into(), Tag::Compound(kept.saved));
    Some(out)
}

struct Collect;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Collect {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Collect {
    fn block_entity_collect_components(&self, event: &mut mod_api::BlockEntityCollectComponentsEvent<'_>) -> Option<Compound> {
        collected(&event.entity.nbt)
    }
}

/// Whether items of this kind carry their block's contents (`mekanism:saved_data`, energy).
pub fn item_keeps(item: ItemKey) -> bool {
    ITEMS.get().is_some_and(|items| items.contains(&item))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_slots_read_back_without_their_slot_key() {
        let mut entry = item("minecraft:raw_iron");
        entry.insert("Slot".into(), Tag::Byte(4));
        let mut data = machine_data();
        data.insert("Items".into(), Tag::List(vec![Tag::Compound(entry)]));
        assert_eq!(saved_items(&data), vec![(4, item("minecraft:raw_iron"))]);
        assert!(saved_items(&Compound::new()).is_empty());
    }

    fn machine_data() -> Compound {
        let mut d = Compound::new();
        for (k, v) in [("id", Tag::String("mekanism:crusher".into())), ("x", Tag::Int(1)), ("y", Tag::Int(2)), ("z", Tag::Int(3))] {
            d.insert(k.into(), v);
        }
        d.insert("energy".into(), Tag::Int(4_000));
        d.insert("progress".into(), Tag::Int(17));
        d.insert("Items".into(), Tag::List(vec![]));
        d
    }

    fn item(id: &str) -> Compound {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(id.into()));
        c.insert("count".into(), Tag::Int(5));
        c
    }

    #[test]
    fn a_broken_machine_keeps_its_energy_items_and_state_but_not_where_it_stood() {
        let kept = Kept::of(&machine_data(), vec![(0, item("minecraft:raw_iron")), (4, item("mekanism:speed_upgrade"))]);
        assert_eq!(kept.energy, Some(4_000));
        for gone in ["id", "x", "y", "z", "Items", "energy"] {
            assert!(!kept.saved.contains_key(&gone.into()), "{gone} left out");
        }
        assert!(!kept.is_empty());
        let (data, items) = kept.restore();
        assert_eq!(data.get(&"energy".into()), Some(&Tag::Int(4_000)));
        assert_eq!(data.get(&"progress".into()), Some(&Tag::Int(17)));
        assert!(!data.contains_key(&"items".into()));
        assert_eq!(items.iter().map(|(s, _)| *s).collect::<Vec<_>>(), vec![0, 4]);
        assert_eq!(items[1].1, item("mekanism:speed_upgrade"));
    }

    #[test]
    fn a_picked_block_carries_its_energy_and_state() {
        let out = collected(&machine_data()).expect("a charged machine has components");
        assert_eq!(out.get(&energy_items::COMPONENT.into()), Some(&Tag::Long(4_000)));
        let Some(Tag::Compound(saved)) = out.get(&COMPONENT.into()) else { panic!("no saved data") };
        assert_eq!(saved.get(&"progress".into()), Some(&Tag::Int(17)));
        assert!(!saved.contains_key(&"x".into()));
        assert_eq!(collected(&Compound::new()), None);
    }

    #[test]
    fn changed_settings_ride_on_an_empty_drop() {
        let with = |key: &str, tag: Tag| {
            let mut c = Compound::new();
            c.insert(key.into(), tag);
            Kept::of(&c, vec![])
        };
        assert!(!with("redstone_control", Tag::String("high".into())).is_empty());
        assert!(with("redstone_control", Tag::String("disabled".into())).is_empty());
        assert!(!with("delay", Tag::Int(20)).is_empty());
        assert!(!with("dump_left", Tag::String("dumping".into())).is_empty());
        assert!(with("dump_left", Tag::String("idle".into())).is_empty());
        assert!(!with("usage", Tag::Int(500)).is_empty());
        assert!(with("usage", Tag::Int(crate::heat::RESISTIVE_USAGE as i32)).is_empty());
    }

    #[test]
    fn an_empty_block_drops_a_plain_item() {
        let mut d = machine_data();
        d.insert("energy".into(), Tag::Int(0));
        let mut tank = Compound::new();
        tank.insert("amount".into(), Tag::Long(0));
        d.insert("chemicals".into(), Tag::List(vec![Tag::Compound(tank.clone())]));
        assert!(Kept::of(&d, vec![]).is_empty());
        tank.insert("amount".into(), Tag::Long(250));
        d.insert("chemicals".into(), Tag::List(vec![Tag::Compound(tank)]));
        assert!(!Kept::of(&d, vec![]).is_empty());
    }

    #[test]
    fn a_block_holding_only_a_fluid_is_not_empty() {
        let mut d = Compound::new();
        crate::tanks::write_fluids(&mut d, &[crate::tanks::FluidTank::new(1_000)]);
        assert!(!holds_something(&d));
        let mut tank = crate::tanks::FluidTank::new(1_000);
        tank.insert("minecraft:water", 500, false);
        crate::tanks::write_fluids(&mut d, &[tank]);
        assert!(holds_something(&d));
    }

    #[test]
    fn an_empty_factory_keeps_auto_sort_on_its_drop() {
        let mut d = machine_data();
        d.insert("energy".into(), Tag::Int(0));
        crate::factory_sort::set(&mut d, false);
        assert!(Kept::of(&d, vec![]).is_empty(), "off is the default: a plain item");
        crate::factory_sort::set(&mut d, true);
        let kept = Kept::of(&d, vec![]);
        assert!(!kept.is_empty());
        assert!(crate::factory_sort::is_on(&kept.restore().0), "placing it puts sorting back");
    }

    #[test]
    fn a_cube_charged_past_a_buffer_places_at_its_limit() {
        let kept = Kept { energy: Some(i64::MAX), saved: Compound::new() };
        assert_eq!(kept.restore().0.get(&"energy".into()), Some(&Tag::Int(i32::MAX)));
    }

    #[test]
    fn every_kept_block_is_a_mekanism_block() {
        assert!(KEEPS_CONTENTS.len() > 100);
        assert!(KEEPS_CONTENTS.iter().all(|id| id.starts_with("mekanism")));
        for id in ["mekanism:enrichment_chamber", "mekanism:basic_energy_cube", "mekanism:basic_fluid_tank", "mekanism:basic_chemical_tank", "mekanismgenerators:heat_generator"] {
            assert!(KEEPS_CONTENTS.contains(&id), "{id}");
        }
        assert!(!KEEPS_CONTENTS.contains(&"mekanism:basic_bin"));
    }
}
