//! The item slots and the edit mode of a multiblock belong to the structure
//! (`MultiblockData.inventorySlots`, `TankMultiblockData.editMode`), not to the block clicked.
//!
//! They live where the structure's contents do: in its keeper, the block entity of the lowest
//! corner. A click on any block of the shell opens the keeper's menu (`open`), which stays open
//! while the player is near the block they clicked, and closes when the structure breaks
//! (`TileEntityMultiblock`: `playersUsing.forEach(Player::closeContainer)`).
//!
//! Breaking the keeper moves its items and mode into the level's cache (`mb_cache`) under the
//! structure's id, as `MultiblockCache` keeps them, and they come back when a structure forms
//! with a block that remembers it. A block that holds items but isn't the keeper (a world from before 0.5.0,
//! or the corner of a structure that has grown) hands them over the same way. Slots merge one by
//! one; what doesn't fit drops at the nearest player (`RejectContents.rejectedItems`).

use crate::machine::Stack;
use crate::mb_cache::{self, Entry};
use mod_api::{BlockEntityRef, Compound, InteractionResult, ItemStack, LevelRef, PlayerRef, ServerHost, Tag};
use std::collections::HashMap;
use std::sync::Mutex;

/// The slots a structure has: its input and its output.
pub const SLOTS: usize = 2;
/// The most any has: the evaporation tower's.
const MOST: usize = 4;
/// The edit mode's key, in the keeper's data and in the cache.
const MODE: &str = crate::dynamic_tank::MODE_KEY;

/// A keeper whose menu is open, and the block clicked for it.
type Click = ([i32; 3], [i32; 3]);

/// The last menu each player opened here.
static CLICKED: Mutex<Option<HashMap<u128, Click>>> = Mutex::new(None);

/// Opens the structure's menu, its keeper's, for a click on `clicked`.
pub fn open(host: &mut dyn ServerHost, player: PlayerRef, uuid: u128, level: LevelRef, keeper: [i32; 3], clicked: [i32; 3]) -> Option<InteractionResult> {
    let entity = host.block_entity(level, keeper)?;
    CLICKED.lock().unwrap().get_or_insert_with(HashMap::new).insert(uuid, (keeper, clicked));
    let _ = player.open_menu(host, entity);
    Some(InteractionResult::Success)
}

/// The block `player` clicked to open the menu of the structure kept at `pos`.
pub fn clicked(player: u128, pos: Option<[i32; 3]>) -> Option<[i32; 3]> {
    let (keeper, clicked) = CLICKED.lock().unwrap().as_ref()?.get(&player).copied()?;
    (Some(keeper) == pos).then_some(clicked)
}

/// Whether `eye` is as near the block at `at` as a menu needs: within the interaction range
/// (4.5 blocks) and 4 more of its box.
pub fn near(eye: [f64; 3], at: [i32; 3]) -> bool {
    let d2: f64 = (0..3)
        .map(|i| {
            let low = f64::from(at[i]);
            (eye[i] - eye[i].clamp(low, low + 1.0)).powi(2)
        })
        .sum();
    d2 < 8.5 * 8.5
}

/// The menus of the structures here: near means near the block clicked, not the keeper.
struct ShellMenu;

#[mod_api::horizon_part]
impl mod_api::MenuPart for ShellMenu {
    fn menu_still_valid(&self, _: &dyn mod_api::LoopContext, event: &mut mod_api::MenuStillValidEvent<'_>) {
        if let Some(clicked) = clicked(event.player, Some(event.pos)) {
            event.valid = near(event.eye, clicked);
        }
    }
}

pub fn register(r: &mut dyn mod_api::Registrar, menu: &str) {
    r.menu_part(menu, ShellMenu);
}

/// Closes the menu of a block that keeps no formed structure any more.
pub fn close(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    let viewers = host.block_entity(level, pos).and_then(|e| e.viewers(&*host)).unwrap_or_default();
    for player in viewers {
        host.close_menu(player.uuid());
    }
}

fn mode_of(nbt: &Compound) -> i8 {
    match nbt.get(&MODE.into()) {
        Some(Tag::Byte(v)) => *v,
        _ => 0,
    }
}

/// Merges `from` into `into`, slot by slot, up to `max` of each stack; what doesn't fit is
/// returned (`ContainerType.ITEM.merge`).
pub fn merge<S: Stack>(into: &mut [Option<S>], from: Vec<(usize, S)>, max: impl Fn(&S) -> u32) -> Vec<S> {
    let mut rejected = Vec::new();
    for (slot, stack) in from {
        match into.get_mut(slot) {
            Some(place @ None) => *place = Some(stack),
            Some(Some(have)) if have.stacks_with(&stack) => {
                let moved = stack.count().min(max(have).saturating_sub(have.count()));
                *have = have.with_count(have.count() + moved);
                if moved < stack.count() {
                    rejected.push(stack.with_count(stack.count() - moved));
                }
            }
            _ => rejected.push(stack),
        }
    }
    rejected
}

/// Brings the slots and mode of `entity`, a block of a formed structure of `kind`, to `keeper`,
/// where they belong: another block hands its own to the cache, the keeper takes what the cache has for it.
/// Returns whether `entity` changed.
#[allow(clippy::too_many_arguments)]
pub fn settle(host: &mut dyn ServerHost, kind: &str, min: [i32; 3], max: [i32; 3], keeper: [i32; 3], pos: [i32; 3], items: &mut Vec<Option<ItemStack>>, nbt: &mut Compound) -> bool {
    let Some(family) = mb_cache::slots_of(kind) else { return false };
    if pos != keeper {
        let mode = mode_of(nbt);
        if mode == 0 && items.iter().all(Option::is_none) {
            return false;
        }
        let mut data = Compound::new();
        for (slot, place) in items.iter_mut().enumerate() {
            // A stack that can't be written stays where it is.
            if let Some(saved) = place.as_ref().and_then(|s| s.to_nbt(&*host)) {
                data.insert(slot.to_string().as_str().into(), Tag::Compound(saved));
                *place = None;
            }
        }
        if mode != 0 {
            data.insert(MODE.into(), Tag::Byte(mode));
            nbt.remove(&MODE.into());
        }
        if data.is_empty() {
            return false;
        }
        mb_cache::push(host, Entry { family: family.into(), pos, data, id: 0, size: 0 });
        return true;
    }
    if !mb_cache::pending(host, family) {
        return false;
    }
    let mut changed = false;
    if items.len() < SLOTS {
        items.resize(SLOTS, None);
    }
    for entry in mb_cache::take_all(host, family, min, max) {
        let mut stacks = Vec::new();
        let mut left = Compound::new();
        for (key, tag) in entry.data.iter() {
            match (key.to_string_lossy().parse::<usize>(), tag) {
                (Ok(slot), Tag::Compound(saved)) => match ItemStack::from_nbt(&*host, saved) {
                    Some(stack) => stacks.push((slot, stack)),
                    // An item this game doesn't know (its mod is gone) waits in the cache.
                    None => {
                        left.insert(key.clone(), tag.clone());
                    }
                },
                // `TankCache.merge`: the cache merged last says the mode.
                (_, Tag::Byte(mode)) => {
                    nbt.insert(MODE.into(), Tag::Byte(*mode));
                    changed = true;
                }
                _ => {}
            }
        }
        changed |= !stacks.is_empty();
        let rejected = merge(items, stacks, |s| host.max_stack_size(s.item()).unwrap_or(64));
        for stack in rejected {
            // Refused by the world, it waits in the cache.
            if !drop_rejected(host, keeper, stack.clone())
                && let Some(saved) = stack.to_nbt(&*host)
            {
                let mut data = Compound::new();
                data.insert("0".into(), Tag::Compound(saved));
                mb_cache::push(host, Entry { family: family.into(), pos: entry.pos, data, id: 0, size: 0 });
            }
        }
        if !left.is_empty() {
            mb_cache::push(host, Entry { family: family.into(), pos: entry.pos, data: left, id: 0, size: 0 });
        }
    }
    changed
}

/// The keeper of a structure is being broken, formed or not: its items and mode go to the cache
/// before its drops are made.
pub fn break_block(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let Some(level) = host.level(host.dimension()) else { return };
    crate::matrix_stats::break_block(host, level, pos);
    // A tower's slots are its controller's, wherever it stands in the wall.
    if level.block(&*host, pos).is_some_and(|b| b.id(&*host) == "mekanism:thermal_evaporation_controller") {
        let Some(entity) = host.block_entity(level, pos) else { return };
        let Some(link) = mb_cache::Link::read(&entity.data(&*host).unwrap_or_default()) else { return };
        let data = take_out(host, entity);
        if !data.is_empty() {
            mb_cache::push(host, Entry { family: "evaporation_slots".into(), pos, data, id: link.id, size: 0 });
        }
        return;
    }
    let Some(kind) = mb_cache::kind_at(&*host, level, pos) else { return };
    let Some(family) = mb_cache::slots_of(kind) else { return };
    let Some(entity) = host.block_entity(level, pos) else { return };
    let link = mb_cache::own_link(&entity.data(&*host).unwrap_or_default(), pos);
    let keeper = match kind {
        "induction" => crate::induction::matrix_at(&*host, level, pos).map(|m| m.cuboid.min),
        _ => crate::dynamic_tank::tank_at(&*host, level, pos).map(|t| t.min),
    };
    if keeper != Some(pos) && link.is_none() {
        return;
    }
    let data = take_out(host, entity);
    if !data.is_empty() {
        mb_cache::push(host, Entry { family: family.into(), pos, data, id: link.map_or(0, |l| l.id), size: 0 });
    }
}

/// Sends what the slots of `entity`, the keeper of a structure of `kind` that is no more, hold
/// to the structure kept at `keeper`.
pub fn release(host: &mut dyn ServerHost, entity: BlockEntityRef, kind: &str, keeper: [i32; 3]) {
    let Some(family) = mb_cache::slots_of(kind) else { return };
    let data = take_out(host, entity);
    if !data.is_empty() {
        mb_cache::push(host, Entry { family: family.into(), pos: keeper, data, id: 0, size: 0 });
    }
}

/// The items and mode of `entity`, its items out of it.
fn take_out(host: &mut dyn ServerHost, entity: BlockEntityRef) -> Compound {
    let mut data = Compound::new();
    let mode = mode_of(&entity.data(&*host).unwrap_or_default());
    if mode != 0 {
        data.insert(MODE.into(), Tag::Byte(mode));
    }
    for slot in 0..MOST as u32 {
        let Some(saved) = entity.item_slot(&*host, slot).ok().flatten().and_then(|s| s.to_nbt(&*host)) else { continue };
        // Cached only once it is out of the block, so it can't be in both.
        if clear(host, entity, slot) {
            data.insert(slot.to_string().as_str().into(), Tag::Compound(saved));
        }
    }
    data
}

/// Drops a stack no slot had room for at the nearest player within 25 blocks of the structure,
/// or at its corner (`FormationProtocol.doUpdate`). Whether the world took it.
fn drop_rejected(host: &mut dyn ServerHost, at: [i32; 3], stack: ItemStack) -> bool {
    let Some(level) = host.level(host.dimension()) else { return false };
    let centre = at.map(|n| f64::from(n) + 0.5);
    let away = |p: &[f64; 3]| (0..3).map(|i| (p[i] - centre[i]).powi(2)).sum::<f64>();
    let players = host.players().server_players();
    let near = players
        .into_iter()
        .filter(|p| p.level(&*host) == Some(level) && !p.is_spectator(&*host).unwrap_or(false))
        .filter_map(|p| p.entity().position(&*host))
        .filter(|p| away(p) < 25.0 * 25.0)
        .min_by(|a, b| away(a).total_cmp(&away(b)));
    let [x, y, z] = near.unwrap_or(centre);
    matches!(level.spawn_item(host, x, y, z, stack, 0), Ok(Some(_)))
}

fn clear(host: &mut dyn ServerHost, entity: BlockEntityRef, slot: u32) -> bool {
    use mod_api::HostTransaction;
    let done: Result<(), ()> = host.transaction(|h, tx| match entity.set_item_slot(h, tx, slot, None) {
        Ok(true) => Ok(()),
        _ => Err(()),
    });
    done.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Item(&'static str, u32);

    impl Stack for Item {
        fn count(&self) -> u32 {
            self.1
        }
        fn with_count(&self, count: u32) -> Self {
            Item(self.0, count)
        }
        fn stacks_with(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    /// Slot by slot: into an empty one, onto the same item up to its limit; the rest comes back,
    /// and nothing is made or lost.
    #[test]
    fn merged_slots_keep_every_item() {
        let mut slots = vec![Some(Item("bucket", 14)), None];
        let from = vec![(0, Item("bucket", 5)), (1, Item("tablet", 1)), (0, Item("tablet", 1)), (7, Item("bucket", 2))];
        let rejected = merge(&mut slots, from, |_| 16);
        assert_eq!(slots, vec![Some(Item("bucket", 16)), Some(Item("tablet", 1))]);
        assert_eq!(rejected, vec![Item("bucket", 3), Item("tablet", 1), Item("bucket", 2)]);
    }

    #[test]
    fn a_menu_stays_open_near_the_block_clicked() {
        assert!(near([0.5, 1.6, 0.5], [0, 0, 0]));
        assert!(near([9.4, 0.5, 0.5], [0, 0, 0]));
        assert!(!near([9.6, 0.5, 0.5], [0, 0, 0]));
        assert!(!near([-8.6, 0.5, 0.5], [0, 0, 0]));
    }
}
