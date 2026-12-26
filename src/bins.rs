//! Bins: one kind of item, many of it (Mekanism wiki, Bins: 4,096 to 262,144 items, and a
//! creative bin that never runs out).
//!
//! The block entity has three slots. Hoppers and pipes put items into slot 0 and take them from
//! slot 1; slot 2 is on no face and holds one of the stored item, so the bin remembers what it
//! holds with all its components. Each tick moves slot 0 into the count in `stored` and keeps
//! slot 1 topped up to a stack from it. Players right-click to put in what they hold and
//! left-click the front to take a stack (one item while sneaking).

use crate::entity_data::EntityData;
use crate::machine::{self, Stack};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, CanPlaceItemEvent, Compound, Direction, Flow, Hand, Host,
    HostTransaction, InteractionResult, LeftClickBlockEvent, LevelSide, ModContainer,
    Registrar, ServerHost, Tag, UseItemOnEvent, UseWithoutItemEvent, ITEMS,
};
use std::sync::OnceLock;

/// Block id and capacity in items; `None` is the creative bin.
pub fn bins() -> [(&'static str, Option<u64>); 5] {
    let ids = ["mekanism:basic_bin", "mekanism:advanced_bin", "mekanism:elite_bin", "mekanism:ultimate_bin", "mekanism:creative_bin"];
    std::array::from_fn(|tier| (ids[tier], capacity(tier)))
}

/// What a bin of `tier` holds as the settings have it now (`BinTier.getCapacity`).
pub fn capacity(tier: usize) -> Option<u64> {
    (tier != crate::config::CREATIVE).then(|| crate::config::tiers::BIN_CAPACITY[tier].get() as u64)
}

const INPUT: usize = 0;
const OUTPUT: usize = 1;
const TEMPLATE: usize = 2;
const SLOTS: usize = 3;
/// The vanilla inventory slot of the off hand.
const OFFHAND_SLOT: u32 = 40;

/// Bin items: a bin can't hold bins (`BinInventorySlot`).
static BIN_ITEMS: OnceLock<Vec<mod_api::ItemKey>> = OnceLock::new();
/// The bin blocks, by tier.
static KEYS: OnceLock<Vec<BlockKey>> = OnceLock::new();

fn capacity_of(host: &dyn Host, pos: [i32; 3]) -> Option<Option<u64>> {
    let level = host.level(host.dimension())?;
    let block = level.block(host, pos)?;
    KEYS.get()?.iter().position(|k| *k == block).map(capacity)
}

/// One tick of a bin's bookkeeping, on its three slots and its stored count. `max_stack` is the
/// held item's stack size; `capacity` None is the creative bin, which never runs out.
pub fn settle<S: Stack>(items: &mut [Option<S>], stored: &mut u64, locked: bool, capacity: Option<u64>, max_stack: u32) {
    let template = items[TEMPLATE].clone();
    // Slot 0 into the count.
    if let Some(input) = items[INPUT].clone() {
        let same = template.as_ref().is_none_or(|t| t.stacks_with(&input));
        if same {
            let held = total(items, *stored);
            let room = capacity.map_or(u64::MAX, |c| c.saturating_sub(held));
            let moved = u64::from(input.count()).min(room) as u32;
            if moved > 0 {
                // The first item in becomes slot 2's: the bin's one counted copy of what it holds.
                let counted = u64::from(moved) - u64::from(template.is_none());
                if capacity.is_some() {
                    *stored += counted;
                } else {
                    // The creative bin holds an endless amount of whatever it was given.
                    *stored = u64::from(i32::MAX as u32);
                }
                machine::take(&mut items[INPUT], moved);
                if template.is_none() {
                    items[TEMPLATE] = Some(input.with_count(1));
                }
            }
        }
    }
    // Slot 1 topped up from the count.
    if let Some(t) = items[TEMPLATE].clone() {
        let have = items[OUTPUT].as_ref().map_or(0, |s| s.count());
        let want = max_stack.saturating_sub(have);
        let moved = u64::from(want).min(*stored) as u32;
        if moved > 0 {
            machine::put(&mut items[OUTPUT], &t.with_count(moved));
            if capacity.is_some() {
                *stored -= u64::from(moved);
            }
        }
        // The last item leaves through the output too, unless the bin is locked to it.
        if *stored == 0 && items[OUTPUT].is_none() && items[INPUT].is_none() && !locked && capacity.is_some() {
            items[OUTPUT] = items[TEMPLATE].take();
        }
    }
}

/// Items a bin holds: its count, its output slot and its one remembered item.
fn total<S: Stack>(items: &[Option<S>], stored: u64) -> u64 {
    stored + [OUTPUT, TEMPLATE].iter().map(|&i| items[i].as_ref().map_or(0, |s| u64::from(s.count()))).sum::<u64>()
}

/// What the bin block at `pos` holds: the item's id, how many in all, and whether it is locked
/// (`game_tests.rs`).
pub(crate) fn held_at(host: &dyn Host, level: mod_api::LevelRef, pos: [i32; 3]) -> Option<(String, u64, bool)> {
    let entity = host.block_entity(level, pos)?;
    let nbt = entity.data(host)?;
    let items: Vec<Option<mod_api::ItemStack>> = (0..SLOTS as u32).map(|i| entity.item_slot(host, i).ok().flatten()).collect();
    Some((items[TEMPLATE].as_ref()?.item().id(host).to_string(), total(&items, stored_of(&nbt)), locked_of(&nbt)))
}

/// Whether a bin with `template`, `count` items and `capacity` takes `stack` in its input.
pub fn accepts<S: Stack>(template: Option<&S>, count: u64, capacity: Option<u64>, stack: &S) -> bool {
    template.is_none_or(|t| t.stacks_with(stack)) && capacity.is_none_or(|c| count < c)
}

fn stored_of(nbt: &Compound) -> u64 {
    match nbt.get(&"stored".into()) {
        Some(Tag::Long(v)) => (*v).max(0) as u64,
        Some(Tag::Int(v)) => (*v).max(0) as u64,
        _ => 0,
    }
}

fn locked_of(nbt: &Compound) -> bool {
    matches!(nbt.get(&"locked".into()), Some(Tag::Byte(1)))
}

/// A bin of this tier.
struct Bin(usize);

/// `EnumColor.AQUA`, a locked bin's count.
const AQUA: u32 = 0x30_FF_F9;

/// What a bin's front shows: the item (one, as `item`), the count (`count`, absent for the
/// creative bin's infinite) and whether it is locked; None for an empty unlocked bin.
fn shown(host: &dyn Host, template: Option<&mod_api::ItemStack>, count: u64, locked: bool) -> Option<Tag> {
    let template = template?;
    let mut c = Compound::new();
    c.insert("item".into(), Tag::Compound(template.with_count(1).to_nbt(host)?));
    if count < u64::from(i32::MAX as u32) {
        c.insert("count".into(), Tag::Long(count as i64));
    }
    if locked {
        c.insert("locked".into(), Tag::Byte(1));
    }
    Some(Tag::Compound(c))
}

/// The turn about the bin's centre that takes its south face to `facing`.
fn front_yaw(facing: Direction) -> f32 {
    match facing {
        Direction::East => 90.0,
        Direction::North => 180.0,
        Direction::West => 270.0,
        _ => 0.0,
    }
}

/// The count's font scale (`RenderBin`): 0.4 of a block wide at most, never above 0.02.
pub fn count_scale(width: f32) -> f32 {
    (0.4 / width.max(1.0)).min(0.02)
}

/// Whether `face` (a unit normal) is the front of the bin at `pos`.
pub(crate) fn is_front(host: &dyn Host, pos: [i32; 3], face: [i32; 3]) -> bool {
    let Some(level) = host.level(host.dimension()) else { return false };
    let front = level.block_property(host, pos, "facing").and_then(|f| crate::transfer::direction(&f));
    front.is_some_and(|d| crate::transfer::offset([0, 0, 0], d) == face)
}

/// Puts up to `stack.count()` of `stack` into the bin at `pos` straight into its count: how
/// many went in. A creative bin given an item while empty fills up with it.
fn insert(host: &mut dyn ServerHost, pos: [i32; 3], capacity: Option<u64>, stack: &mod_api::ItemStack) -> u32 {
    let Some(level) = host.level(host.dimension()) else { return 0 };
    let Some(entity) = host.block_entity(level, pos) else { return 0 };
    let Some(nbt) = entity.data(&*host) else { return 0 };
    let slot = |h: &dyn Host, i: usize| entity.item_slot(h, i as u32).ok().flatten();
    let items: Vec<Option<mod_api::ItemStack>> = (0..SLOTS).map(|i| slot(&*host, i)).collect();
    let stored = stored_of(&nbt);
    let count = total(&items, stored) + items[INPUT].as_ref().map_or(0, |s| u64::from(s.count()));
    let template = items[TEMPLATE].clone();
    if template.as_ref().is_some_and(|t| !t.stacks_with(stack)) || BIN_ITEMS.get().is_some_and(|k| k.contains(&stack.item())) {
        return 0;
    }
    let room = capacity.map_or(u64::MAX, |c| c.saturating_sub(count));
    let went = u64::from(stack.count()).min(room) as u32;
    if went == 0 {
        return 0;
    }
    let mut add = u64::from(went);
    if template.is_none() {
        let _: Result<(), ()> = host.transaction(|h, tx| {
            let _ = entity.set_item_slot(h, tx, TEMPLATE as u32, Some(stack.with_count(1)));
            Ok(())
        });
        add -= 1;
    }
    let new_stored = if capacity.is_some() { stored + add } else { u64::from(i32::MAX as u32) };
    let mut data = Compound::new();
    data.insert("stored".into(), Tag::Long(new_stored as i64));
    let _ = entity.merge(host, data);
    went
}

fn set_add_ticks(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let Some(level) = host.level(host.dimension()) else { return };
    let Some(entity) = host.block_entity(level, pos) else { return };
    let mut data = Compound::new();
    data.insert("add_ticks".into(), Tag::Int(ADD_TICKS));
    let _ = entity.merge(host, data);
}

fn add_ticks_of(host: &dyn Host, pos: [i32; 3]) -> i64 {
    let Some(level) = host.level(host.dimension()) else { return 0 };
    let Some(entity) = host.block_entity(level, pos) else { return 0 };
    entity.data(host).map_or(0, |n| match n.get(&"add_ticks".into()) {
        Some(Tag::Int(v)) => i64::from(*v),
        _ => 0,
    })
}

/// Ticks after a right-click in which another right-click puts in every matching item
/// (`BlockBin`: 5).
const ADD_TICKS: i32 = 5;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Bin {
    /// Right-clicking the front puts the held stack in; a second right-click soon after puts in
    /// every item of the bin's kind from the inventory.
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        if !is_front(&*host, click.pos, click.hit.face) {
            return None;
        }
        let stack = click.stack?.clone();
        if crate::installers::is_installer(stack.item()) {
            return None;
        }
        let player = host.player(click.player)?;
        if add_ticks_of(&*host, click.pos) > 0 {
            insert_all(host, click.pos, capacity(self.0), click.player);
            return Some(InteractionResult::Success);
        }
        let went = insert(host, click.pos, capacity(self.0), &stack);
        set_add_ticks(host, click.pos);
        if went == 0 {
            return Some(InteractionResult::Fail);
        }
        let left = stack.count() - went;
        let slot = match click.hand {
            Hand::Main => player.selected_slot(&*host)? as u32,
            _ => OFFHAND_SLOT,
        };
        let _ = player.set_inventory_slot(host, slot, (left > 0).then(|| stack.with_count(left)));
        Some(InteractionResult::Success)
    }

    /// With an empty hand on the front: sneaking locks the bin to what it holds, or unlocks it;
    /// otherwise it opens the double-click window.
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        if !is_front(&*host, click.pos, click.hit.face) {
            return None;
        }
        let player = host.player(click.player)?;
        let level = player.level(&*host)?;
        let entity = host.block_entity(level, click.pos)?;
        let nbt = entity.data(&*host)?;
        let holds = entity.item_slot(&*host, TEMPLATE as u32).ok().flatten().is_some();
        if player.entity().is_crouching(&*host) != Some(true) {
            if add_ticks_of(&*host, click.pos) > 0 {
                insert_all(host, click.pos, capacity(self.0), click.player);
            } else if holds {
                set_add_ticks(host, click.pos);
            }
            return Some(InteractionResult::Success);
        }
        let locked = locked_of(&nbt);
        // Only a bin holding something locks, and never the creative bin.
        if !locked && (!holds || self.0 == crate::config::CREATIVE) {
            return Some(InteractionResult::Fail);
        }
        let mut data = Compound::new();
        data.insert("locked".into(), Tag::Byte(i8::from(!locked)));
        let _ = entity.merge(host, data);
        Some(InteractionResult::Success)
    }
}

/// Puts every item of the bin's kind from `player`'s main inventory into the bin.
fn insert_all(host: &mut dyn ServerHost, pos: [i32; 3], capacity: Option<u64>, player: u128) {
    let Some(player) = host.player(player) else { return };
    let Some(slots) = player.inventory_slots(&*host) else { return };
    for (slot, stack) in slots.into_iter().filter(|(i, _)| *i < 36) {
        let went = insert(host, pos, capacity, &stack);
        if went == 0 {
            continue;
        }
        let left = stack.count() - went;
        let _ = player.set_inventory_slot(host, slot, (left > 0).then(|| stack.with_count(left)));
        if left > 0 {
            break;
        }
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Bin {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        nbt.insert("stored".into(), Tag::Long(0));
        nbt.insert("locked".into(), Tag::Byte(0));
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        if fields.items.len() < SLOTS {
            fields.items.resize(SLOTS, None);
        }
        let mut stored = stored_of(&fields.nbt);
        let locked = locked_of(&fields.nbt);
        let max_stack = fields.items[TEMPLATE]
            .as_ref()
            .or(fields.items[INPUT].as_ref())
            .map_or(64, |s| host.max_stack_size(s.item()).unwrap_or(64));
        settle(&mut fields.items, &mut stored, locked, capacity(self.0), max_stack);
        if let Some(Tag::Int(t)) = fields.nbt.get(&"add_ticks".into()).cloned()
            && t > 0
        {
            fields.nbt.insert("add_ticks".into(), Tag::Int(t - 1));
        }
        fields.nbt.insert("stored".into(), Tag::Long(stored as i64));
        // What its front shows clients (`RenderBin`): the item and how many.
        let shown = shown(&*host, fields.items[TEMPLATE].as_ref(), total(&fields.items, stored), locked);
        if fields.nbt.get(&"shown".into()) != shown.as_ref() {
            match shown {
                Some(s) => fields.nbt.insert("shown".into(), s),
                None => fields.nbt.remove(&"shown".into()),
            };
            host.block_entity_sync(event.pos);
        }
        // The bin's one slot against its tier's storage (`BinInventorySlot`; creative: `Integer.MAX_VALUE`).
        if let Some(level) = host.level(host.dimension()) {
            let capacity = capacity(self.0).unwrap_or(i32::MAX as u64);
            let signal = crate::comparator::from_contents(u128::from(total(&fields.items, stored)), u128::from(capacity));
            crate::comparator::report(host, level, event.pos, signal);
        }
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let mut tag = Compound::new();
        if let Some(s) = event.entity.nbt.get(&"shown".into()) {
            tag.insert("shown".into(), s.clone());
        }
        Some(tag)
    }

    /// `RenderBin`: the item on the bin's front, flat, with the count under it (aqua while
    /// locked, "Infinite" on the creative bin), lit by the block in front, unless that block
    /// covers the front.
    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        // The client's copy is empty: the server sends what to show, without it nothing.
        let Some(Tag::Compound(shown)) = event.entity.nbt.get(&"shown".into()) else {
            return;
        };
        let states = mod_api::HostBlockStates::block_states(host);
        let Some(facing) = event.state.property(&states, "facing").ok().flatten().and_then(crate::transfer::direction) else { return };
        let front = crate::transfer::offset(event.pos, facing);
        let level = host.client_session().client_level();
        // Adapted: an opaque full cube in front covers it (Mekanism: one that occludes with a
        // sturdy face towards the bin).
        let covered = level.and_then(|l| l.block_state(host, front)).is_some_and(|s| states.is_solid_render(s).unwrap_or(false));
        if covered {
            return;
        }
        let draw = &mut *event.draw;
        if let Some(l) = level {
            let sky = l.brightness(host, mod_api::LightLayer::Sky, front).unwrap_or(15).clamp(0, 15) as u32;
            let block = l.brightness(host, mod_api::LightLayer::Block, front).unwrap_or(0).clamp(0, 15) as u32;
            draw.set_light((sky * 16) | ((block * 16) << 8));
        }
        draw.push();
        draw.rotate_about([0.0, 1.0, 0.0], front_yaw(facing), [0.5; 3]);
        if let Some(Tag::Compound(item)) = shown.get(&"item".into())
            && let Some(stack) = mod_api::ItemStack::from_nbt(host, item)
        {
            draw.push();
            draw.translate([0.49, 0.6, 1.0009]);
            draw.scale([0.4, 0.4, 0.0016]);
            draw.item(&stack, mod_api::ItemDisplayContext::Gui, None, event.pos[0] ^ event.pos[1] ^ event.pos[2]);
            draw.pop();
        }
        let text = match shown.get(&"count".into()) {
            Some(Tag::Long(n)) if *n >= 0 => mod_api::Text::literal(n.to_string()),
            _ => mod_api::Text::translate("gui.mekanism.infinite", vec![]),
        };
        let colour = if matches!(shown.get(&"locked".into()), Some(Tag::Byte(1))) { AQUA } else { 0xFF_FFFF };
        if let Ok(width) = draw.text_width(&text) {
            let s = count_scale(width);
            draw.push();
            draw.translate([0.5, 0.25, 1.001]);
            draw.scale([s, -s, s]);
            let _ = draw.text(&text, [-(width.max(1.0) / 2.0).floor(), -4.0], colour, false, None);
            draw.pop();
        }
        draw.pop();
    }

    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        if event.slot as usize != INPUT {
            return Some(false);
        }
        let e = event.entity;
        let at = |i: usize| e.items.get(i).and_then(|s| s.as_ref());
        // Only an empty input slot takes more: the tick empties it into the count.
        if at(INPUT).is_some() {
            return Some(false);
        }
        let count = stored_of(&e.nbt) + [OUTPUT, TEMPLATE].iter().map(|&i| at(i).map_or(0, |s| u64::from(s.count()))).sum::<u64>();
        Some(accepts(at(TEMPLATE), count, capacity(self.0), event.stack))
    }
}

/// Left-clicking a bin's front takes one item, or a stack while sneaking (`BlockBin`).
pub fn left_click(host: &mut dyn ServerHost, event: &mut LeftClickBlockEvent) -> Flow {
    if capacity_of(&*host, event.pos).is_none() {
        return Flow::Continue;
    }
    let Some(level) = host.level(host.dimension()) else { return Flow::Continue };
    let front = level.block_property(&*host, event.pos, "facing").and_then(|f| crate::transfer::direction(&f));
    let face = Direction::ALL.into_iter().find(|d| crate::transfer::offset([0, 0, 0], *d) == event.face);
    if front.is_none() || face != front {
        return Flow::Continue;
    }
    let Some(player) = host.players().acting_player() else { return Flow::Continue };
    let Some(cap) = level.capability(host, &ITEMS, event.pos, face) else { return Flow::Continue };
    let Some(resource) = cap.resource(host, OUTPUT) else { return Flow::Continue };
    let have = cap.amount(host, OUTPUT);
    let want = if player.entity().is_crouching(&*host) == Some(true) { have } else { 1 };
    let took: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, OUTPUT, &resource, want)));
    let took = took.unwrap_or(0);
    if took > 0
        && let Some(stack) = resource.to_stack(took)
    {
        let _ = player.give_stack(host, stack);
    }
    // The click is the bin's: it isn't dug while it hands out items.
    Flow::Cancel
}

/// The component a dropped bin keeps its contents in (`mekanism:items`): the item, the count and
/// whether it was locked.
pub const CONTENTS: &str = "mekanism:items";

/// Contents of bins being broken, by position, from `break_block` to `loot_drops`.
static BREAKING: std::sync::Mutex<Vec<([i32; 3], Option<Compound>)>> = std::sync::Mutex::new(Vec::new());

/// Breaking a bin: its contents leave the block (nothing spills) and wait for its drop.
pub fn break_block(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let Some(capacity) = capacity_of(&*host, pos) else { return };
    let Some(level) = host.level(host.dimension()) else { return };
    let Some(entity) = host.block_entity(level, pos) else { return };
    let Some(nbt) = entity.data(&*host) else { return };
    let items: Vec<Option<mod_api::ItemStack>> = (0..SLOTS).map(|i| entity.item_slot(&*host, i as u32).ok().flatten()).collect();
    let Some(template) = items[TEMPLATE].clone().or_else(|| items[INPUT].clone()) else {
        // Empty: its drop must not carry contents copied from the block entity's components.
        let mut breaking = BREAKING.lock().unwrap();
        breaking.retain(|(p, _)| *p != pos);
        breaking.push((pos, None));
        return;
    };
    let mut count = total(&items, stored_of(&nbt)) + items[INPUT].as_ref().map_or(0, |s| u64::from(s.count()));
    if capacity.is_none() {
        count = u64::from(i32::MAX as u32);
    }
    let Some(item) = template.with_count(1).to_nbt(&*host) else { return };
    let mut contents = Compound::new();
    contents.insert("item".into(), Tag::Compound(item));
    contents.insert("count".into(), Tag::Long(count as i64));
    contents.insert("locked".into(), Tag::Byte(i8::from(locked_of(&nbt))));
    let _: Result<(), ()> = host.transaction(|h, tx| {
        for i in 0..SLOTS {
            let _ = entity.set_item_slot(h, tx, i as u32, None);
        }
        Ok(())
    });
    let mut data = Compound::new();
    data.insert("stored".into(), Tag::Long(0));
    let _ = entity.merge(host, data);
    let mut breaking = BREAKING.lock().unwrap();
    breaking.retain(|(p, _)| *p != pos);
    breaking.push((pos, Some(contents)));
}

/// A broken bin's drop: the bin item carries what the bin held.
pub fn loot_drops(event: &mut mod_api::LootDropsEvent<'_>) {
    let Some((pos, _)) = event.context.block else { return };
    let contents = {
        let mut breaking = BREAKING.lock().unwrap();
        let Some(i) = breaking.iter().position(|(p, _)| *p == pos) else { return };
        breaking.remove(i).1
    };
    let Some(bins) = BIN_ITEMS.get() else { return };
    if let Some(drop) = event.drops.iter_mut().find(|s| bins.contains(&s.item())) {
        patch_drop(drop, contents);
    }
}

/// Writes what a bin held onto its drop.
fn patch_drop(drop: &mut mod_api::ItemStack, contents: Option<Compound>) {
    let mut patch = drop.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    match contents {
        Some(contents) => patch.insert(CONTENTS.into(), Tag::Compound(contents)),
        None => patch.remove(&CONTENTS.into()),
    };
    let _ = drop.set_components(patch);
}

/// Whether the bin at `pos` was just broken and its contents wait for its drop.
pub fn is_breaking(pos: [i32; 3]) -> bool {
    BREAKING.lock().unwrap().iter().any(|(p, _)| *p == pos)
}

/// The contents a bin's saved data describes, as [`break_block`] reads them from the block;
/// `creative` bins hold `i32::MAX`. None for an empty bin.
pub fn saved_contents(data: &Compound, creative: bool) -> Option<Compound> {
    let items = crate::keep::saved_items(data);
    let at = |slot: usize| items.iter().find(|(s, _)| *s as usize == slot).map(|(_, c)| c);
    let count_of = |c: &Compound| match c.get(&"count".into()) {
        Some(Tag::Int(n)) => (*n).max(0) as u64,
        Some(Tag::Byte(n)) => (*n).max(0) as u64,
        _ => 1,
    };
    let mut item = at(TEMPLATE).or_else(|| at(INPUT))?.clone();
    let held: u64 = [INPUT, OUTPUT, TEMPLATE].iter().filter_map(|&s| at(s)).map(count_of).sum();
    let count = if creative { u64::from(i32::MAX as u32) } else { stored_of(data) + held };
    item.insert("count".into(), Tag::Int(1));
    let mut contents = Compound::new();
    contents.insert("item".into(), Tag::Compound(item));
    contents.insert("count".into(), Tag::Long(count as i64));
    contents.insert("locked".into(), Tag::Byte(i8::from(locked_of(data))));
    Some(contents)
}

/// The drop of a bin no player broke (`/setblock ... destroy`, a piston, a mob, another mod).
pub fn level_drops(level: &dyn mod_api::LevelHost, event: &mut mod_api::BlockDropsEvent<'_>) {
    if event.breaker.is_some() {
        return;
    }
    let Some(drop) = event.drops.iter_mut().find(|d| item_capacity(d.stack.item()).is_some()) else { return };
    if drop.stack.components().is_some_and(|c| c.as_nbt().contains_key(&CONTENTS.into())) {
        return;
    }
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    let waiting = {
        let mut breaking = BREAKING.lock().unwrap();
        breaking.iter().position(|(p, _)| *p == pos).map(|i| breaking.remove(i).1)
    };
    let contents = match waiting {
        Some(contents) => contents,
        None => {
            let Some(data) = event.block_entity.and_then(|e| level.block_entity_data(e)) else { return };
            saved_contents(&data, item_capacity(drop.stack.item()) == Some(None))
        }
    };
    patch_drop(&mut drop.stack, contents);
}

/// A bin item's capacity (`None` inside: the creative bin), or `None` for an item that is no bin.
pub fn item_capacity(item: mod_api::ItemKey) -> Option<Option<u64>> {
    let i = BIN_ITEMS.get()?.iter().position(|k| *k == item)?;
    Some(capacity(i))
}

/// Placing a bin item that carries contents puts them back in the new bin.
struct BinItem;

#[mod_api::horizon_part]
impl mod_api::ItemPart for BinItem {
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::OnBlockPlacedByEvent<'_>) {
        let Some(Tag::Compound(contents)) = event.stack.components().and_then(|c| c.as_nbt().get(&CONTENTS.into())).cloned() else { return };
        let Some(Tag::Compound(item)) = contents.get(&"item".into()).cloned() else { return };
        let Some(template) = mod_api::ItemStack::from_nbt(&*host, &item) else { return };
        let count = match contents.get(&"count".into()) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            _ => return,
        };
        let Some(level) = host.level(host.dimension()) else { return };
        let Some(entity) = host.block_entity(level, event.pos) else { return };
        let _: Result<(), ()> = host.transaction(|h, tx| {
            let _ = entity.set_item_slot(h, tx, TEMPLATE as u32, Some(template.with_count(1)));
            Ok(())
        });
        let mut data = Compound::new();
        data.insert("stored".into(), Tag::Long(count.saturating_sub(1) as i64));
        data.insert("locked".into(), contents.get(&"locked".into()).cloned().unwrap_or(Tag::Byte(0)));
        let _ = entity.merge(host, data);
    }
}

pub fn register(r: &mut dyn Registrar) {
    let mut keys = Vec::new();
    for (tier, (id, _)) in bins().into_iter().enumerate() {
        let block = r.block_key(id);
        keys.push(block);
        crate::use_prediction::bin(block);
        r.block_container(
            &block,
            ModContainer {
                slots: SLOTS,
                faces: std::array::from_fn(|_| vec![INPUT, OUTPUT]),
                inputs: vec![INPUT],
                outputs: vec![OUTPUT],
                menu: None,
                ..Default::default()
            },
        );
        // Its drop carries the items, so nothing scatters.
        r.block_container_keeps_contents(&block);
        let name = id.split(':').nth(1).unwrap_or(id);
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id]).build();
        r.block_entity_part(&kind, Bin(tier)).expect("mekanism bin type");
        crate::config::ber_range(r, &kind);
    }
    let _ = KEYS.set(keys);
    let items: Vec<mod_api::ItemKey> = bins().iter().map(|(id, _)| r.item_key(id)).collect();
    for item in &items {
        r.item_part(*item, BinItem);
    }
    let _ = BIN_ITEMS.set(items);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_contents_count_every_slot_and_the_store() {
        let stack = |slot: usize, n: i32| {
            let mut c = Compound::new();
            c.insert("Slot".into(), Tag::Byte(slot as i8));
            c.insert("id".into(), Tag::String("minecraft:dirt".into()));
            c.insert("count".into(), Tag::Int(n));
            Tag::Compound(c)
        };
        let mut data = Compound::new();
        data.insert("stored".into(), Tag::Long(100));
        data.insert("locked".into(), Tag::Byte(1));
        assert!(saved_contents(&data, false).is_none());
        data.insert("Items".into(), Tag::List(vec![stack(INPUT, 3), stack(OUTPUT, 64), stack(TEMPLATE, 1)]));
        let kept = saved_contents(&data, false).unwrap();
        assert_eq!(kept.get(&"count".into()), Some(&Tag::Long(168)));
        assert_eq!(kept.get(&"locked".into()), Some(&Tag::Byte(1)));
        let Some(Tag::Compound(item)) = kept.get(&"item".into()) else { panic!("no item") };
        assert_eq!(item.get(&"count".into()), Some(&Tag::Int(1)));
        assert!(!item.contains_key(&"Slot".into()));
        assert_eq!(saved_contents(&data, true).unwrap().get(&"count".into()), Some(&Tag::Long(i64::from(i32::MAX))));
    }

    #[test]
    fn the_front_faces_its_way_and_the_count_fits() {
        // Seen from above, a quarter turn takes south (+z) to east (+x).
        assert_eq!([Direction::South, Direction::East, Direction::North, Direction::West].map(front_yaw), [0.0, 90.0, 180.0, 270.0]);
        assert_eq!(count_scale(5.0), 0.02);
        assert!((count_scale(40.0) - 0.01).abs() < 1e-6);
    }

    #[derive(Clone, Debug, PartialEq)]
    struct S(&'static str, u32);
    impl Stack for S {
        fn count(&self) -> u32 {
            self.1
        }
        fn with_count(&self, count: u32) -> Self {
            S(self.0, count)
        }
        fn stacks_with(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    #[test]
    fn capacities_follow_the_wiki() {
        let caps: Vec<Option<u64>> = bins().iter().map(|b| b.1).collect();
        assert_eq!(caps, [Some(4_096), Some(8_192), Some(32_768), Some(262_144), None]);
        // A changed setting shows at once.
        let setting = &crate::config::tiers::BIN_CAPACITY[1].0;
        setting.read(Some("100"));
        let now = capacity(1);
        setting.read(None);
        assert_eq!((now, capacity(1)), (Some(100), Some(8_192)));
    }

    #[test]
    fn a_bin_over_a_lowered_capacity_keeps_its_items_and_takes_no_more() {
        let mut items = vec![Some(S("dirt", 10)), Some(S("dirt", 64)), Some(S("dirt", 1))];
        let mut stored = 500;
        settle(&mut items, &mut stored, false, Some(100), 64);
        assert_eq!((items[0].clone(), stored), (Some(S("dirt", 10)), 500));
    }

    #[test]
    fn a_bin_fills_to_its_capacity_and_hands_out_stacks() {
        let mut items = vec![Some(S("cobblestone", 64)), None, None];
        let mut stored = 0;
        settle(&mut items, &mut stored, false, Some(100), 64);
        // 64 went in: one is remembered in slot 2, 63 wait in slot 1 for hoppers.
        assert_eq!((items[1].clone(), items[2].clone(), stored), (Some(S("cobblestone", 63)), Some(S("cobblestone", 1)), 0));
        items[0] = Some(S("cobblestone", 64));
        settle(&mut items, &mut stored, false, Some(100), 64);
        // Only 36 more fit; the rest stays in the input. One tops slot 1 up to a stack.
        assert_eq!((items[0].clone(), stored), (Some(S("cobblestone", 28)), 35));
        assert_eq!(total(&items, stored), 100);
        assert!(!accepts(items[2].as_ref(), 100, Some(100), &S("cobblestone", 1)));
    }

    #[test]
    fn a_bin_takes_only_its_item_and_forgets_it_when_empty_unless_locked() {
        let mut items = vec![Some(S("dirt", 10)), None, None];
        let mut stored = 0;
        settle(&mut items, &mut stored, false, Some(4_096), 64);
        assert!(!accepts(items[2].as_ref(), 10, Some(4_096), &S("stone", 1)));
        items[1] = None;
        settle(&mut items, &mut stored, false, Some(4_096), 64);
        // The remembered item is handed out last, and the bin forgets its kind.
        assert_eq!((items[1].clone(), items[2].clone()), (Some(S("dirt", 1)), None));
        let mut items = vec![None, None, Some(S("dirt", 1))];
        settle(&mut items, &mut stored, true, Some(4_096), 64);
        assert_eq!(items[2], Some(S("dirt", 1)));
    }

    #[test]
    fn the_creative_bin_never_runs_out() {
        let mut items = vec![Some(S("diamond", 1)), None, None];
        let mut stored = 0;
        settle(&mut items, &mut stored, false, None, 64);
        for _ in 0..3 {
            items[1] = None;
            settle(&mut items, &mut stored, false, None, 64);
            assert_eq!(items[1], Some(S("diamond", 64)));
        }
    }
}
