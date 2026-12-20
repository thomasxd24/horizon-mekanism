//! Items that hold a chemical (`mekanism:chemicals`): the jetpacks, scuba tank, flamethrower,
//! MekaSuit bodyarmor and gauge dropper. Mekanism reaches them through an item chemical
//! handler; Horizon has no item capability of a mod's own, so the port keeps a table of them
//! and reads and writes the component directly. Chemical slots (the chemical tank's) use it.

use crate::gear::{chemical_list, CHEMICALS};
use mod_api::{ItemKey, ItemStack, Tag};
use std::sync::Mutex;

/// An item that holds a chemical: which one (none: any) and how much.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holds {
    pub chemical: Option<&'static str>,
    pub capacity: u64,
}

static ITEMS: Mutex<Vec<(ItemKey, Holds)>> = Mutex::new(Vec::new());

/// Registers `item` as holding `chemical` (none: any) up to `capacity`.
pub fn add(item: ItemKey, chemical: Option<&'static str>, capacity: u64) {
    ITEMS.lock().unwrap().push((item, Holds { chemical, capacity }));
}

pub fn holds(stack: &ItemStack) -> Option<Holds> {
    ITEMS.lock().unwrap().iter().find(|(k, _)| *k == stack.item()).map(|(_, h)| *h)
}

struct Raw;

impl mod_api::Component for Raw {
    type Value = Tag;
    fn id(&self) -> &str {
        CHEMICALS
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

/// What the stack holds: its chemical and amount (none when empty).
pub fn contents(stack: &ItemStack) -> Option<(String, u64)> {
    crate::dropper::parse(&stack.get(&Raw)?)
}

fn with(stack: &ItemStack, chemical: &str, amount: u64) -> ItemStack {
    let mut out = stack.clone();
    if amount == 0 {
        out.remove(&Raw);
    } else {
        let _ = out.set(&Raw, chemical_list(chemical, amount));
    }
    out
}

/// How much of `chemical` an item that `holds` and holds `held` takes, up to `max`.
pub fn room(holds: Holds, held: Option<&(String, u64)>, chemical: &str, max: u64) -> u64 {
    if holds.chemical.is_some_and(|c| c != chemical) {
        return 0;
    }
    match held {
        Some((id, _)) if id != chemical => 0,
        Some((_, amount)) => holds.capacity.saturating_sub(*amount).min(max),
        None => holds.capacity.min(max),
    }
}

/// Puts up to `max` of `chemical` into one item (the slot's stack is one item: chemical items
/// don't stack): what went, and the stack after.
pub fn fill(stack: &ItemStack, chemical: &str, max: u64) -> (u64, ItemStack) {
    let Some(h) = holds(stack) else { return (0, stack.clone()) };
    let held = contents(stack);
    let went = room(h, held.as_ref(), chemical, max);
    if went == 0 {
        return (0, stack.clone());
    }
    let now = held.map_or(0, |(_, a)| a);
    (went, with(stack, chemical, now + went))
}

/// Takes up to `max` out of an item, of `want` or of whatever it holds: what came and the stack
/// after.
pub fn drain(stack: &ItemStack, want: Option<&str>, max: u64) -> Option<(String, u64, ItemStack)> {
    holds(stack)?;
    let (id, amount) = contents(stack)?;
    if want.is_some_and(|w| w != id) {
        return None;
    }
    let took = amount.min(max);
    (took > 0).then(|| (id.clone(), took, with(stack, &id, amount - took)))
}

/// Whether a chemical item may leave a slot that fills it (`filling`: only once full) or one
/// that empties it (only once empty), as `ChemicalInventorySlot`'s extract rules.
pub fn leaves(holds: Holds, amount: u64, filling: bool) -> bool {
    if filling { amount >= holds.capacity } else { amount == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_take_their_own_chemical_up_to_capacity() {
        let hydrogen = Holds { chemical: Some("mekanism:hydrogen"), capacity: 24_000 };
        let any = Holds { chemical: None, capacity: 16_000 };
        assert_eq!(room(hydrogen, None, "mekanism:hydrogen", 1_000), 1_000);
        assert_eq!(room(hydrogen, None, "mekanism:oxygen", 1_000), 0);
        assert_eq!(room(hydrogen, Some(&("mekanism:hydrogen".into(), 23_500)), "mekanism:hydrogen", 1_000), 500);
        assert_eq!(room(any, Some(&("mekanism:oxygen".into(), 10)), "mekanism:hydrogen", 1_000), 0);
        assert_eq!(room(any, None, "mekanism:sulfuric_acid", 99_999), 16_000);
        assert!(leaves(any, 16_000, true) && !leaves(any, 15_999, true));
        assert!(leaves(any, 0, false) && !leaves(any, 1, false));
    }
}
