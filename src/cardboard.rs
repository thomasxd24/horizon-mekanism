//! The cardboard box (`ItemBlockCardboardBox`, `BlockCardboardBox`): used on a block (not
//! sneaking), an empty box packs it, block entity and contents included, and takes its place as
//! a box marked `storage=true`; a sneaking use with an empty hand on a packed box puts the block
//! back and drops an empty box, firing `mekanism:unbox_cardboard_box`. A packed box keeps what
//! it holds when broken (`mekanism:block_data` on its drop) and when placed again.
//!
//! Blocks in `#mekanism:cardboard_blacklist`, unbreakable blocks, air and blocks whose security
//! keeps the player out can't be packed. Where water evaporates a waterlogged block comes out
//! dry, or with `strictUnboxing` not at all.
//!
//! Adapted: the packed data is `{state, data, items}` (the block state's NBT, its block entity's
//! saved data without its position, and its item slots), not Mekanism's `BlockData` codec, so a
//! box packed in a Java world opens empty.

use crate::entity_data::EntityData;
use crate::machine::Stack;
use mod_api::{BlockUpdateFlags, Compound, Hand, HostTransaction, InteractionResult, ItemStack, LevelRef, ServerHost, Tag};
use std::sync::{Mutex, OnceLock};

pub const ID: &str = "mekanism:cardboard_box";
/// The packed block on the box item and in the box's block entity.
pub const COMPONENT: &str = "mekanism:block_data";
const KEY: &str = "block_data";
/// The packed block entity's type in the packed data.
const ENTITY: &str = "block_entity";
const BLACKLIST: &str = "mekanism:cardboard_blacklist";

struct Keys {
    item: mod_api::ItemKey,
    block: mod_api::BlockKey,
}
static KEYS: OnceLock<Keys> = OnceLock::new();
/// What a packed box being broken held, by position, from `break_block` to `loot_drops`.
static BREAKING: Mutex<Vec<([i32; 3], Compound)>> = Mutex::new(Vec::new());

struct Raw;
impl mod_api::Component for Raw {
    type Value = Tag;
    fn id(&self) -> &str {
        COMPONENT
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

/// A block entity's saved data without what stays with the spot.
pub fn portable(data: &Compound) -> Compound {
    let mut out = Compound::new();
    for (k, v) in data.iter() {
        if !["id", "x", "y", "z"].contains(&k.to_string_lossy().as_str()) {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

/// The packed form: `{state, data?, items?}`.
pub fn pack(state: Compound, data: Option<Compound>, items: Vec<(u32, Compound)>) -> Compound {
    let mut c = Compound::new();
    c.insert("state".into(), Tag::Compound(state));
    if let Some(d) = data.filter(|d| !d.is_empty()) {
        c.insert("data".into(), Tag::Compound(d));
    }
    if !items.is_empty() {
        let list = items
            .into_iter()
            .map(|(slot, item)| {
                let mut e = Compound::new();
                e.insert("slot".into(), Tag::Int(slot as i32));
                e.insert("item".into(), Tag::Compound(item));
                Tag::Compound(e)
            })
            .collect();
        c.insert("items".into(), Tag::List(list));
    }
    c
}

/// A packed block: its state's NBT, its block entity's data, and its items by slot.
pub type Packed = (Compound, Option<Compound>, Vec<(u32, Compound)>);

/// The packed form's parts: state, data and items.
pub fn unpack(c: &Compound) -> Option<Packed> {
    let Some(Tag::Compound(state)) = c.get(&"state".into()) else { return None };
    let data = match c.get(&"data".into()) {
        Some(Tag::Compound(d)) => Some(d.clone()),
        _ => None,
    };
    let mut items = Vec::new();
    if let Some(Tag::List(list)) = c.get(&"items".into()) {
        for e in list {
            let Tag::Compound(e) = e else { continue };
            if let (Some(Tag::Int(slot)), Some(Tag::Compound(item))) = (e.get(&"slot".into()), e.get(&"item".into())) {
                items.push((*slot as u32, item.clone()));
            }
        }
    }
    Some((state.clone(), data, items))
}

/// What a box item holds, if anything (its tooltip, `BlockData.addToTooltip`).
pub fn held(stack: &ItemStack) -> Option<Compound> {
    match stack.get(&Raw) {
        Some(Tag::Compound(c)) if !c.is_empty() => Some(c),
        _ => None,
    }
}

/// The id a packed block's state NBT names.
pub fn state_id(state: &Compound) -> Option<String> {
    string(state, "Name")
}

/// The type of a packed block's block entity, for the tooltip (boxes packed before it was kept
/// have none).
pub fn entity_id(packed: &Compound) -> Option<String> {
    string(packed, ENTITY)
}

fn string(c: &Compound, key: &str) -> Option<String> {
    match c.get(&key.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// `BlockData.tryPlaceIntoWorld` where water evaporates: the state NBT to place, water picked up
/// again, or None when it can't be unpacked there (`strict`, or a plant that is always in water).
pub fn dried(state: &Compound, strict: bool) -> Option<Compound> {
    let id = state_id(state).unwrap_or_default();
    if ["minecraft:seagrass", "minecraft:tall_seagrass", "minecraft:kelp", "minecraft:kelp_plant"].contains(&id.as_str()) {
        return None;
    }
    let mut out = state.clone();
    if id == "minecraft:water" || id == "minecraft:bubble_column" {
        out = Compound::new();
        out.insert("Name".into(), Tag::String("minecraft:air".into()));
    } else {
        let Some(Tag::Compound(p)) = state.get(&"Properties".into()) else { return Some(out) };
        if !matches!(p.get(&"waterlogged".into()), Some(Tag::String(s)) if s.to_string_lossy() == "true") {
            return Some(out);
        }
        let mut p = p.clone();
        p.insert("waterlogged".into(), Tag::String("false".into()));
        out.insert("Properties".into(), Tag::Compound(p));
    }
    (!strict).then_some(out)
}

fn packed_in(host: &dyn mod_api::Host, level: LevelRef, pos: [i32; 3]) -> Option<Compound> {
    let entity = host.block_entity(level, pos)?;
    match entity.data(host)?.get(&KEY.into()) {
        Some(Tag::Compound(c)) if !c.is_empty() => Some(c.clone()),
        _ => None,
    }
}

fn box_state(host: &dyn mod_api::Host, storage: bool) -> Option<mod_api::BlockState> {
    host.block_state_id(&format!("{ID}[storage={storage}]"))
}

/// Packs the block at `pos` into a box there. True when it did.
fn pack_at(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<()> {
    let state = level.block_state(&*host, pos)?;
    let states = mod_api::HostBlockStates::block_states(&*host);
    if states.is_air(state).unwrap_or(true) || states.destroy_speed(state).unwrap_or(-1.0) < 0.0 {
        return None;
    }
    if host.block_in_tag(state.block(), BLACKLIST).unwrap_or(false) || Some(state.block()) == KEYS.get().map(|k| k.block) {
        return None;
    }
    // `cardboardModBlacklist`: whole mods the box leaves alone.
    if state.block().id(&*host).split_once(':').is_some_and(|(ns, _)| crate::config::general::CARDBOARD_MOD_BLACKLIST.has(ns)) {
        return None;
    }
    let state_nbt = host.block_state_nbt(state)?;
    let entity = host.block_entity(level, pos);
    let full = entity.and_then(|e| e.data(&*host));
    let entity_type = full.as_ref().and_then(|d| string(d, "id"));
    let data = full.map(|d| portable(&d));
    let mut items = Vec::new();
    let mut stacks = Vec::new();
    if let Some(entity) = entity {
        let mut slot = 0u32;
        while let Ok(stack) = entity.item_slot(&*host, slot) {
            if let Some(stack) = stack {
                if let Some(nbt) = stack.to_nbt(&*host) {
                    items.push((slot, nbt));
                }
                stacks.push((slot, stack));
            }
            slot += 1;
            if slot > 256 {
                break;
            }
        }
        // Empty it first, so replacing it spills nothing.
        let _: Result<(), ()> = host.transaction(|h, tx| {
            for (slot, _) in &stacks {
                let _ = entity.set_item_slot(h, tx, *slot, None);
            }
            Ok(())
        });
    }
    let mut packed = pack(state_nbt, data, items);
    if let Some(id) = entity_type {
        packed.insert(ENTITY.into(), Tag::String(id.as_str().into()));
    }
    let boxed = box_state(&*host, true)?;
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS | BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
    if level.set_block(host, pos, boxed, flags) != Ok(true) {
        if let Some(entity) = entity {
            let _: Result<(), ()> = host.transaction(|h, tx| {
                for (slot, stack) in &stacks {
                    let _ = entity.set_item_slot(h, tx, *slot, Some(stack.clone()));
                }
                Ok(())
            });
        }
        return None;
    }
    let entity = host.block_entity(level, pos)?;
    let mut patch = Compound::new();
    patch.insert(KEY.into(), Tag::Compound(packed));
    let _ = entity.merge(host, patch);
    Some(())
}

/// Puts the packed block back at `pos`. True when it did.
fn unpack_at(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], packed: &Compound) -> Option<()> {
    let (state_nbt, data, items) = unpack(packed)?;
    let state = host.block_state_from_nbt(&state_nbt)?;
    // `Block.updateFromNeighbourShapes`: half a double chest becomes a single one, and what can't
    // stand here stays packed.
    let mut state = level.update_from_neighbour_shapes_typed(host, pos, state).ok()?;
    if mod_api::HostBlockStates::block_states(&*host).is_air(state).unwrap_or(true) {
        return None;
    }
    if level.dimension_type(&*host).is_some_and(|d| d.water_evaporates) {
        let dry = dried(&state_nbt, crate::config::general::STRICT_UNBOXING.get())?;
        if dry != state_nbt {
            let dry = host.block_state_from_nbt(&dry)?;
            state = level.update_from_neighbour_shapes_typed(host, pos, dry).ok()?;
        }
    }
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS | BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
    if level.set_block(host, pos, state, flags) != Ok(true) {
        return None;
    }
    if let Some(entity) = host.block_entity(level, pos) {
        if let Some(data) = data {
            let _ = entity.merge(host, data);
        }
        let stacks: Vec<(u32, ItemStack)> = items.iter().filter_map(|(slot, nbt)| Some((*slot, ItemStack::from_nbt(&*host, nbt)?))).collect();
        if !stacks.is_empty() {
            let _: Result<(), ()> = host.transaction(|h, tx| {
                for (slot, stack) in stacks {
                    let _ = entity.set_item_slot(h, tx, slot, Some(stack));
                }
                Ok(())
            });
        }
    }
    Some(())
}

/// Set while [`may_replace`] asks whether a break would go through: nothing breaks then.
static ASKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the `break_block` told now is only [`may_replace`]'s question.
pub fn asking() -> bool {
    ASKING.load(std::sync::atomic::Ordering::Relaxed)
}

/// `ItemBlockCardboardBox.canReplace`: the player may interact there and break the block.
fn may_replace(host: &mut dyn ServerHost, player: mod_api::PlayerRef, pos: [i32; 3]) -> bool {
    if player.may_interact(&*host, pos) != Some(true) {
        return false;
    }
    ASKING.store(true, std::sync::atomic::Ordering::Relaxed);
    let canceled = player.break_canceled(host, pos);
    ASKING.store(false, std::sync::atomic::Ordering::Relaxed);
    canceled == Some(false)
}

struct BoxItem;

#[mod_api::horizon_part]
impl mod_api::ItemPart for BoxItem {
    fn on_item_use_first(&self, host: &mut dyn ServerHost, event: &mut mod_api::OnItemUseFirstEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        if event.stack.get(&Raw).is_some() {
            return None;
        }
        let player = host.player(click.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) || player.may_build(&*host) == Some(false) {
            return None;
        }
        let level = player.level(&*host)?;
        // `IBlockSecurityUtils.canAccessOrDisplayError`.
        if !crate::security_tab::may_use(host, level, click.pos, click.player) {
            return Some(InteractionResult::Fail);
        }
        if !may_replace(host, player, click.pos) {
            return Some(InteractionResult::Fail);
        }
        if pack_at(host, level, click.pos).is_none() {
            return Some(InteractionResult::Fail);
        }
        if player.is_creative(&*host) != Some(true) {
            let left = event.stack.count() - 1;
            let slot = match click.hand {
                Hand::Main => player.selected_slot(&*host)? as u32,
                _ => 40,
            };
            let _ = player.set_inventory_slot(host, slot, (left > 0).then(|| Stack::with_count(event.stack, left)));
        }
        Some(InteractionResult::Success)
    }

    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::OnBlockPlacedByEvent<'_>) {
        let Some(Tag::Compound(packed)) = event.stack.get(&Raw) else { return };
        let Some(level) = host.level(host.dimension()) else { return };
        if let Some(boxed) = box_state(&*host, true) {
            let _ = level.set_block(host, event.pos, boxed, BlockUpdateFlags::CLIENTS);
        }
        let Some(entity) = host.block_entity(level, event.pos) else { return };
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(packed));
        let _ = entity.merge(host, patch);
    }
}

struct BoxBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for BoxBlock {
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        if player.entity().is_shift_key_down(&*host) != Some(true) || player.may_build(&*host) == Some(false) {
            return None;
        }
        let level = player.level(&*host)?;
        let packed = packed_in(&*host, level, click.pos)?;
        unpack_at(host, level, click.pos, &packed)?;
        if let Some(k) = KEYS.get() {
            let _ = level.pop_resource(host, click.pos, ItemStack::of(k.item));
        }
        crate::advancements::fire(host, click.player, "mekanism:unbox_cardboard_box");
        Some(InteractionResult::Success)
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for BoxBlock {
    fn block_entity(&self, _: mod_api::LevelSide<'_>, _: &mut mod_api::BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }
}

/// Breaking a packed box: what it holds waits for its drop.
pub fn break_block(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let Some(level) = host.level(host.dimension()) else { return };
    if level.block(&*host, pos) != KEYS.get().map(|k| k.block) {
        return;
    }
    let Some(packed) = packed_in(&*host, level, pos) else { return };
    let mut breaking = BREAKING.lock().unwrap();
    breaking.retain(|(p, _)| *p != pos);
    if breaking.len() >= 64 {
        breaking.remove(0);
    }
    breaking.push((pos, packed));
}

/// A broken packed box's drop carries the block (`copy_components` of `mekanism:block_data`).
pub fn loot_drops(event: &mut mod_api::LootDropsEvent<'_>) {
    let Some((pos, _)) = event.context.block else { return };
    let packed = {
        let mut breaking = BREAKING.lock().unwrap();
        let Some(i) = breaking.iter().position(|(p, _)| *p == pos) else { return };
        breaking.remove(i).1
    };
    let Some(k) = KEYS.get() else { return };
    let Some(drop) = event.drops.iter_mut().find(|s| s.item() == k.item) else { return };
    let _ = drop.set(&Raw, Tag::Compound(packed));
}

/// The drop of a packed box no player broke (`/setblock ... destroy`, a piston, another mod).
pub fn level_drops(level: &dyn mod_api::LevelHost, event: &mut mod_api::BlockDropsEvent<'_>) {
    if event.breaker.is_some() {
        return;
    }
    let Some(k) = KEYS.get() else { return };
    let Some(drop) = event.drops.iter_mut().find(|d| d.stack.item() == k.item) else { return };
    let Some(data) = event.block_entity.and_then(|e| level.block_entity_data(e)) else { return };
    if let Some(packed) = packed(k.item, &data) {
        let _ = drop.stack.set(&Raw, Tag::Compound(packed));
    }
}

/// What a box's item `item` gets from the box's saved `data`.
pub fn packed(item: mod_api::ItemKey, data: &Compound) -> Option<Compound> {
    match data.get(&KEY.into()) {
        Some(Tag::Compound(packed)) if KEYS.get().is_some_and(|k| k.item == item) && !packed.is_empty() => Some(packed.clone()),
        _ => None,
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let keys = Keys { item: r.item_key(ID), block: r.block_key(ID) };
    r.item_part(keys.item, BoxItem);
    crate::own_block_part(r, keys.block, BoxBlock);
    let be = r.block_entity_type(&crate::mek_id(ID)).blocks(&[ID]).build();
    r.block_entity_part(&be, BoxBlock).expect("mekanism cardboard box type");
    let _ = KEYS.set(keys);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packed_block_round_trips() {
        let state = |id: &str, wet: &str| {
            let (mut s, mut p) = (Compound::new(), Compound::new());
            s.insert("Name".into(), Tag::String(id.into()));
            p.insert("waterlogged".into(), Tag::String(wet.into()));
            s.insert("Properties".into(), Tag::Compound(p));
            s
        };
        let (wet, dry) = (state("minecraft:oak_slab", "true"), state("minecraft:oak_slab", "false"));
        assert_eq!(dried(&wet, false), Some(dry.clone()));
        assert_eq!(dried(&wet, true), None);
        assert_eq!(dried(&dry, true), Some(dry));
        assert_eq!(dried(&state("minecraft:kelp", "false"), false), None);
        let mut state = Compound::new();
        state.insert("Name".into(), Tag::String("minecraft:chest".into()));
        let mut data = Compound::new();
        data.insert("id".into(), Tag::String("minecraft:chest".into()));
        data.insert("x".into(), Tag::Int(4));
        data.insert("CustomName".into(), Tag::String("loot".into()));
        let mut item = Compound::new();
        item.insert("id".into(), Tag::String("minecraft:diamond".into()));
        let packed = pack(state.clone(), Some(portable(&data)), vec![(3, item.clone())]);
        let (s, d, items) = unpack(&packed).unwrap();
        assert_eq!(s, state);
        let d = d.unwrap();
        assert!(!d.contains_key(&"x".into()) && !d.contains_key(&"id".into()) && d.contains_key(&"CustomName".into()));
        assert_eq!(items, vec![(3, item)]);
        // A block with no block entity packs its state only.
        let bare = pack(state, None, vec![]);
        assert_eq!(bare.len(), 1);
    }
}
