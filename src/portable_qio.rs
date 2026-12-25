//! The portable QIO dashboard (`ItemPortableQIODashboard`): a QIO dashboard in the hand. Using it
//! claims it, then opens Mekanism's dashboard screen (`qio_dashboard.rs`, `qio_viewer.rs`), which
//! has no block here; the item keeps the frequency, the three crafting windows' items
//! (`PortableQIODashboardInventory`) and what a shift-click fills first.
//!
//! Also here: the game's own slot clicks in counts, which the mod's block-less menus share.

use crate::entangloporter::Key;
use crate::machine::Stack;
use crate::qio;
use mod_api::{Compound, Hand, Host, HostSide, HostTransaction, InteractionResult, ItemPlace, ItemResource, ItemStack, Registrar, ServerHost, Tag};

pub const ID: &str = "mekanism:portable_qio_dashboard";
/// The frequency the dashboard is linked to (`teleporter::frequency` of the item).
pub const LINK: &str = "mekanism:qio_link";
/// The crafting windows' items kept in the item.
pub const GRIDS: &str = "mekanism:qio_crafting_windows";

struct Link;
impl mod_api::Component for Link {
    type Value = String;
    fn id(&self) -> &str {
        LINK
    }
    fn decode(&self, value: &Tag) -> Option<String> {
        match value {
            Tag::String(s) => Some(s.to_string_lossy()),
            _ => None,
        }
    }
    fn encode(&self, value: String) -> Tag {
        Tag::String(value.as_str().into())
    }
}

/// The frequency of the dashboard `player` has in `hand`: one that exists and is theirs to use.
fn key_of(stack: &ItemStack, player: u128) -> Option<Key> {
    crate::frequencies::of_link(&stack.get(&Link)?).filter(|k| k.usable_by(player) && crate::frequencies::all(qio::KIND).contains(k))
}

fn held(host: &dyn ServerHost, uuid: u128, hand: Hand) -> Option<ItemStack> {
    let living = host.living(host.player(uuid)?.entity())?;
    living.hand_item(host, hand).filter(|s| s.item().id(host) == ID)
}

pub fn holds(host: &dyn ServerHost, uuid: u128, hand: Hand) -> bool {
    held(host, uuid, hand).is_some()
}

pub fn key_in(host: &dyn ServerHost, uuid: u128, hand: Hand) -> Option<Key> {
    key_of(&held(host, uuid, hand)?, uuid)
}

/// Puts the dashboard in `hand` on `key`.
pub fn link(host: &mut dyn ServerHost, uuid: u128, hand: Hand, key: &Key) -> Option<()> {
    let mut stack = held(host, uuid, hand)?;
    stack.set(&Link, crate::frequencies::link(key)).ok()?;
    let living = host.living(host.player(uuid)?.entity())?;
    living.set_hand_item(host, hand, Some(stack)).ok()?;
    Some(())
}

/// Uses the dashboard in `hand` (`ItemSecurityUtils.claimOrOpenGui`).
fn use_held(host: &mut dyn ServerHost, uuid: u128, hand: Hand) -> Option<InteractionResult> {
    let player = host.player(uuid)?;
    crate::portable_teleporter::claim_or(host, player, hand, |host, _| open_held(host, uuid, hand))
}

/// Opens the dashboard in `hand`, on its frequency if it still has one.
pub fn open_held(host: &mut dyn ServerHost, uuid: u128, hand: Hand) -> Option<()> {
    let key = key_in(host, uuid, hand);
    let mut stack = held(host, uuid, hand)?;
    match &key {
        // One from before named frequencies names an item.
        Some(k) => link(host, uuid, hand, k)?,
        None if stack.get(&Link).is_some() => {
            stack.remove(&Link);
            set_held(host, uuid, hand, stack)?;
        }
        None => {}
    }
    crate::qio_dashboard::open_item(host, uuid, hand)
}

fn set_held(host: &mut dyn ServerHost, uuid: u128, hand: Hand, stack: ItemStack) -> Option<()> {
    let living = host.living(host.player(uuid)?.entity())?;
    living.set_hand_item(host, hand, Some(stack)).ok()?;
    Some(())
}

/// The three crafting windows' inputs of the dashboard in `hand` (`PortableQIODashboardInventory`).
pub fn windows(host: &dyn ServerHost, uuid: u128, hand: Hand) -> Vec<Vec<Option<ItemStack>>> {
    read_grids(host, held(host, uuid, hand).and_then(|s| s.get(&Grids)).as_ref())
}

pub fn set_windows(host: &mut dyn ServerHost, uuid: u128, hand: Hand, windows: &[Vec<Option<ItemStack>>]) -> Option<()> {
    let mut stack = held(host, uuid, hand)?;
    let target = read_target(stack.get(&Grids).as_ref());
    stack.set(&Grids, with_target(grids_tag(&*host, windows), target)).ok()?;
    set_held(host, uuid, hand, stack)
}

/// Whether a shift-click fills the crafting window before the frequency.
pub fn into_window(host: &dyn ServerHost, uuid: u128, hand: Hand) -> bool {
    read_target(held(host, uuid, hand).and_then(|s| s.get(&Grids)).as_ref())
}

/// `PortableQIODashboardInventory.toggleTargetDirection`.
pub fn set_into_window(host: &mut dyn ServerHost, uuid: u128, hand: Hand, on: bool) -> Option<()> {
    let mut stack = held(host, uuid, hand)?;
    let windows = read_grids(&*host, stack.get(&Grids).as_ref());
    stack.set(&Grids, with_target(grids_tag(&*host, &windows), on)).ok()?;
    set_held(host, uuid, hand, stack)
}

struct Grids;
impl mod_api::Component for Grids {
    type Value = Tag;
    fn id(&self) -> &str {
        GRIDS
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

/// The crafting windows saved in a dashboard item: entries of window, slot, item and count.
pub fn read_grids(host: &dyn Host, tag: Option<&Tag>) -> Vec<Vec<Option<ItemStack>>> {
    let mut out = vec![vec![None; 9]; crate::qio_dashboard::WINDOWS];
    let Some(Tag::List(list)) = tag else { return out };
    for t in list {
        let Tag::Compound(c) = t else { continue };
        let int = |k: &str| match c.get(&k.into()) {
            Some(Tag::Int(v)) => Some(*v),
            _ => None,
        };
        let (Some(w), Some(slot), Some(n), Some(Tag::Compound(item))) = (int("window"), int("slot"), int("count"), c.get(&"item".into())) else { continue };
        if let Some(cell) = out.get_mut(w as usize).and_then(|g| g.get_mut(slot as usize)) {
            *cell = qio::stack_of(host, item, n.max(1) as u32);
        }
    }
    out
}

pub fn grids_tag(host: &dyn Host, windows: &[Vec<Option<ItemStack>>]) -> Tag {
    let mut list = Vec::new();
    for (w, grid) in windows.iter().enumerate() {
        for (i, st) in grid.iter().enumerate() {
            let Some(st) = st else { continue };
            let Some(item) = qio::key_of(host, st) else { continue };
            let mut c = Compound::new();
            c.insert("window".into(), Tag::Int(w as i32));
            c.insert("slot".into(), Tag::Int(i as i32));
            c.insert("count".into(), Tag::Int(st.count() as i32));
            c.insert("item".into(), Tag::Compound(item));
            list.push(Tag::Compound(c));
        }
    }
    Tag::List(list)
}

/// The saved crafting windows' list also keeps the target direction, as an entry
/// [`read_grids`] passes over.
const INTO_WINDOW: &str = "into_window";

pub fn with_target(mut grids: Tag, into_window: bool) -> Tag {
    if into_window && let Tag::List(list) = &mut grids {
        let mut c = Compound::new();
        c.insert(INTO_WINDOW.into(), Tag::Byte(1));
        list.push(Tag::Compound(c));
    }
    grids
}

pub fn read_target(tag: Option<&Tag>) -> bool {
    matches!(tag, Some(Tag::List(list)) if list.iter().any(|t| matches!(t, Tag::Compound(c) if c.get(&INTO_WINDOW.into()).is_some())))
}

/// Puts `n` of an item into the grid's `slots` (count and room of a slot with the same item or
/// empty; None: another item), onto the same item first, else into empty slots
/// (`MekanismContainer.insertItem`): what each slot gets, and what is left.
pub fn grid_insert(slots: &[Option<(u32, u32)>], mut n: u32) -> (Vec<u32>, u32) {
    let mut gets = vec![0; slots.len()];
    for empty in [false, true] {
        for (i, slot) in slots.iter().enumerate() {
            let Some((has, room)) = *slot else { continue };
            if (has == 0) == empty {
                gets[i] = n.min(room);
                n -= gets[i];
            }
        }
    }
    (gets, n)
}

/// The inventory slot (0–8 hotbar, 9–35 main) a click on slot `slot` of a menu with `own` slots
/// before the player's names.
pub fn inventory_slot(slot: i32, own: usize) -> Option<u32> {
    match slot - own as i32 {
        s @ 0..27 => Some(s as u32 + 9),
        s @ 27..36 => Some(s as u32 - 27),
        _ => None,
    }
}

/// A vanilla pickup click (`AbstractContainerMenu.doClick`, `PICKUP`) in counts: a slot of
/// `slot` items and a cursor of `cursor` (`same`: the same item and components), stack size
/// `max`. What the slot and the cursor hold after, and whether they swapped.
pub fn pickup_counts(slot: u32, cursor: u32, same: bool, right: bool, max: u32) -> (u32, u32, bool) {
    match (slot, cursor) {
        (0, 0) => (0, 0, false),
        (s, 0) => {
            let take = if right { s.div_ceil(2) } else { s };
            (s - take, take, false)
        }
        (0, c) => {
            let put = if right { 1 } else { c.min(max) };
            (put, c - put, false)
        }
        (s, c) if same => {
            let put = (if right { 1 } else { c }).min(max.saturating_sub(s));
            (s + put, c - put, false)
        }
        (s, c) => (c, s, true),
    }
}

/// [`pickup_counts`] on stacks.
pub fn pickup(slot: Option<ItemStack>, cursor: Option<ItemStack>, right: bool, max: impl Fn(&ItemStack) -> u32) -> (Option<ItemStack>, Option<ItemStack>) {
    let n = |s: &Option<ItemStack>| s.as_ref().map_or(0, ItemStack::count);
    let same = matches!((&slot, &cursor), (Some(a), Some(b)) if a.stacks_with(b));
    let Some(kind) = slot.clone().or_else(|| cursor.clone()) else { return (None, None) };
    let (a, b, swapped) = pickup_counts(n(&slot), n(&cursor), same, right, max(&kind));
    if swapped {
        return (cursor, slot);
    }
    let of = |k: u32| (k > 0).then(|| kind.with_count(k));
    (of(a), of(b))
}

/// The cursor of the player's open menu: its place and what it holds.
pub(crate) fn cursor(host: &mut dyn ServerHost, uuid: u128) -> Option<(ItemPlace, Option<ItemStack>)> {
    let menu = host.player(uuid)?.container_menu(&*host)?;
    let place = menu.cursor();
    let held = place.stack(host);
    Some((place, held))
}

/// Puts `stack` on the cursor in place of what it holds.
pub(crate) fn set_cursor(host: &mut dyn ServerHost, place: &ItemPlace, stack: Option<ItemStack>) -> bool {
    let done: Result<(), ()> = host.transaction(|h, tx| {
        if let Some(old) = place.resource(h) {
            let n = place.amount(h);
            if place.extract(h, tx, &old, n) != n {
                return Err(());
            }
        }
        if let Some(s) = &stack
            && place.insert(h, tx, &ItemResource::of(s), s.count()) != s.count()
        {
            return Err(());
        }
        Ok(())
    });
    done.is_ok()
}

/// The end of a drag (`AbstractContainerMenu.doClick`, `QUICK_CRAFT`): a cursor of `cursor` over
/// slots of (count, stack size), one each or split evenly. What each holds after, and the cursor.
pub fn drag_counts(cursor: u32, one_each: bool, slots: &[(u32, u32)]) -> (Vec<u32>, u32) {
    let each = if one_each { 1 } else { cursor / (slots.len() as u32).max(1) };
    let mut left = cursor;
    let after = slots
        .iter()
        .map(|&(n, max)| {
            let gets = each.min(max.saturating_sub(n)).min(left);
            left -= gets;
            n + gets
        })
        .collect();
    (after, left)
}

/// A double click (`PICKUP_ALL`): the cursor fills up to `max` from slots of the same item,
/// those with less than a stack first. What each holds after, and the cursor.
pub fn collect_counts(cursor: u32, max: u32, slots: &[u32]) -> (Vec<u32>, u32) {
    let (mut after, mut cursor) = (slots.to_vec(), cursor);
    for full in [false, true] {
        for (n, _) in after.iter_mut().zip(slots).filter(|(_, was)| (**was >= max) == full) {
            let took = (*n).min(max.saturating_sub(cursor));
            *n -= took;
            cursor += took;
        }
    }
    (after, cursor)
}

struct Portable;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Portable {
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return Some(InteractionResult::Consume) };
        use_held(host, event.player, event.hand)
    }
}

pub fn register(r: &mut dyn Registrar) {
    let key = r.item_key(ID);
    r.item_part(key, Portable);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_clicks_map_to_slots() {
        let at = |slot| inventory_slot(slot, 54);
        assert_eq!([53, 54, 80, 81, 89, 90].map(at), [None, Some(9), Some(35), Some(0), Some(8), None]);
    }

    #[test]
    fn clicks_pick_up_put_down_merge_and_swap() {
        assert_eq!(pickup_counts(10, 0, false, false, 64), (0, 10, false));
        assert_eq!(pickup_counts(9, 0, false, true, 64), (4, 5, false), "right takes the bigger half");
        assert_eq!(pickup_counts(0, 70, false, false, 64), (64, 6, false));
        assert_eq!(pickup_counts(0, 5, false, true, 64), (1, 4, false));
        assert_eq!(pickup_counts(60, 10, true, false, 64), (64, 6, false));
        assert_eq!(pickup_counts(60, 10, true, true, 64), (61, 9, false));
        assert_eq!(pickup_counts(3, 7, false, false, 64), (7, 3, true));
    }

    #[test]
    fn drags_split_the_cursor() {
        assert_eq!(grid_insert(&[Some((0, 64)), None, Some((60, 4))], 10), (vec![6, 0, 4], 0));
        assert_eq!(grid_insert(&[None, Some((64, 0))], 10), (vec![0, 0], 10));
        assert!(read_target(Some(&with_target(Tag::List(Vec::new()), true))) && !read_target(Some(&with_target(Tag::List(Vec::new()), false))));
        assert_eq!(drag_counts(10, false, &[(0, 64), (0, 64), (0, 64)]), (vec![3, 3, 3], 1));
        assert_eq!(drag_counts(10, true, &[(5, 64), (0, 64)]), (vec![6, 1], 8));
        assert_eq!(drag_counts(64, false, &[(60, 64), (0, 64)]), (vec![64, 32], 28));
        assert_eq!(drag_counts(5, false, &[(0, 64)]), (vec![5], 0));
    }

    #[test]
    fn double_clicks_collect_small_stacks_first() {
        assert_eq!(collect_counts(1, 64, &[64, 10, 20]), (vec![31, 0, 0], 64));
        assert_eq!(collect_counts(60, 64, &[3, 10]), (vec![0, 9], 64));
        assert_eq!(collect_counts(64, 64, &[3]), (vec![3], 64));
    }
}
