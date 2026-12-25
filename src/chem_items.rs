//! Items that hold a chemical (`mekanism:chemicals`): the jetpacks, scuba tank, flamethrower,
//! MekaSuit bodyarmor and gauge dropper, and chemical tanks as items (their tank in the
//! `mekanism:saved_data` a broken tank keeps, `keep.rs`). The port keeps a table of them and
//! reads and writes the component directly; other mods reach them through the item capability
//! of `item_chemicals.rs`, which the chemical slots also use for other mods' items.

use crate::gear::{chemical_list, CHEMICALS};
use mod_api::{Compound, ItemKey, ItemStack, Tag};
use std::sync::Mutex;

/// Where an item keeps its chemical.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    /// `mekanism:chemicals`.
    Component,
    /// The first tank of `mekanism:saved_data`'s `chemicals` (a chemical tank item).
    SavedTank,
    /// A creative chemical tank item: what it holds never runs out and nothing goes in.
    Creative,
}

/// An item that holds a chemical: which one (none: any) and how much.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holds {
    pub chemical: Option<&'static str>,
    pub capacity: u64,
    pub store: Store,
}

impl Holds {
    /// `addInternalStorage`, `GenericTankSpec.createFillOnly`: gear for one chemical is filled by
    /// machines, not emptied.
    pub fn fill_only(self) -> bool {
        self.chemical.is_some()
    }
}

/// An item's transfer rate (an option, read when used).
type Rate = Box<dyn Fn() -> u64 + Send>;

/// An item, what it holds, a chemical tank's capacity as the settings have it now, its rate.
type Entry = (ItemKey, Holds, Option<crate::transfer::Live>, Rate);

static ITEMS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// Registers item `id` as holding `chemical` (none: any) up to `capacity`, with the option that says
/// how fast slots fill and empty it.
pub fn add(r: &mut dyn mod_api::Registrar, id: &str, chemical: Option<&'static str>, capacity: u64, rate: &'static crate::config::Int) {
    let item = r.item_key(id);
    crate::item_chemicals::provide(r, id);
    ITEMS.lock().unwrap().push((item, Holds { chemical, capacity, store: Store::Component }, None, Box::new(|| rate.get() as u64)));
}

/// Registers a chemical tank's item `id`, holding any chemical up to its tier's capacity in its
/// saved tank and moving up to its output a tick (`ComponentBackedChemicalTankTank`).
pub fn add_tank(r: &mut dyn mod_api::Registrar, id: &str, tier: usize) {
    let item = r.item_key(id);
    crate::item_chemicals::provide(r, id);
    let store = if tier == crate::config::CREATIVE { Store::Creative } else { Store::SavedTank };
    r.item_part(item, TankBar);
    let live: crate::transfer::Live = (crate::logistics::chemical_tank_capacity, tier);
    ITEMS.lock().unwrap().push((item, Holds { chemical: None, capacity: 0, store }, Some(live), Box::new(move || crate::logistics::chemical_tank(tier).1)));
}

/// The vertical bar of a chemical tank's item in its chemical's colour, hidden while empty
/// (`GenericBarDecorator.showChemical`, `ClientRegistration.registerItemDecorations`).
struct TankBar;

#[mod_api::horizon_part]
impl mod_api::ItemPart for TankBar {
    fn item_decorations(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ItemDecorationsEvent<'_>) {
        let (Some(holds), Some((id, amount))) = (holds(event.stack), contents(event.stack)) else { return };
        if amount > 0 {
            let filled = if matches!(holds.store, Store::Creative) { 13 } else { (13.0 * amount as f64 / holds.capacity.max(1) as f64).round() as i32 };
            crate::energy_items::draw_upright_bar(event, filled, crate::chemical::tint(&id) & 0x00FF_FFFF);
        }
    }
}

/// Stands in for [`add_tank`] where no registrar runs.
#[cfg(all(test, host_tests))]
pub fn add_test_tank(item: ItemKey, capacity: u64, rate: u64) {
    ITEMS.lock().unwrap().push((item, Holds { chemical: None, capacity, store: Store::SavedTank }, None, Box::new(move || rate)));
}

pub fn holds(stack: &ItemStack) -> Option<Holds> {
    let holds = ITEMS.lock().unwrap().iter().find(|(k, ..)| *k == stack.item()).map(|(_, h, live, _)| Holds { capacity: live.map_or(h.capacity, |(of, tier)| of(tier)), ..*h })?;
    // A MekaSuit bodyarmor's tank grows with its jetpack units (`ItemMekaSuitArmor.java:122`).
    match crate::modules::kind_of(stack) {
        Some(_) => match crate::gear::suit_hydrogen_capacity(stack) {
            0 => None,
            capacity => Some(Holds { capacity, ..holds }),
        },
        None => Some(holds),
    }
}

/// How much a slot moves into or out of the item in a tick (`ComponentBackedResourceContainer`'s
/// rate limit, which a player's own click passes by).
pub fn rate(stack: &ItemStack) -> u64 {
    ITEMS.lock().unwrap().iter().find(|(k, ..)| *k == stack.item()).map_or(0, |(.., r)| r())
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

/// `mekanism:saved_data` as a compound.
struct Saved;

impl mod_api::Component for Saved {
    type Value = Compound;
    fn id(&self) -> &str {
        crate::keep::COMPONENT
    }
    fn decode(&self, value: &Tag) -> Option<Compound> {
        match value {
            Tag::Compound(c) => Some(c.clone()),
            _ => None,
        }
    }
    fn encode(&self, value: Compound) -> Tag {
        Tag::Compound(value)
    }
}

fn store_of(stack: &ItemStack) -> Store {
    holds(stack).map_or(Store::Component, |h| h.store)
}

/// What the stack holds: its chemical and amount (none when empty).
pub fn contents(stack: &ItemStack) -> Option<(String, u64)> {
    match store_of(stack) {
        Store::Component => crate::dropper::parse(&stack.get(&Raw)?),
        Store::SavedTank | Store::Creative => saved_tank(&stack.get(&Saved)?),
    }
}

/// A saved block's first chemical tank (`chemicals`, as `tanks::chemicals_tag` writes it).
pub fn saved_tank(saved: &Compound) -> Option<(String, u64)> {
    let Tag::List(list) = saved.get(&"chemicals".into())? else { return None };
    crate::dropper::parse(&Tag::List(list.iter().take(1).cloned().collect())).filter(|(id, _)| id != crate::tanks::EMPTY_CHEMICAL)
}

/// `saved` with its first chemical tank holding `amount` of `chemical`, or no tank list when
/// empty (so an empty tank item stacks with new ones).
pub fn with_saved_tank(mut saved: Compound, chemical: &str, amount: u64) -> Compound {
    if amount == 0 {
        saved.remove(&"chemicals".into());
    } else {
        saved.insert("chemicals".into(), chemical_list(chemical, amount));
    }
    saved
}

fn with(stack: &ItemStack, chemical: &str, amount: u64) -> ItemStack {
    let mut out = stack.clone();
    match store_of(stack) {
        Store::Component if amount == 0 => {
            out.remove(&Raw);
        }
        Store::Component => {
            let _ = out.set(&Raw, chemical_list(chemical, amount));
        }
        Store::SavedTank | Store::Creative => {
            let saved = with_saved_tank(stack.get(&Saved).unwrap_or_default(), chemical, amount);
            if saved.is_empty() {
                out.remove(&Saved);
            } else {
                let _ = out.set(&Saved, saved);
            }
        }
    }
    out
}

/// How much of `chemical` an item that `holds` and holds `held` takes, up to `max`.
pub fn room(holds: Holds, held: Option<&(String, u64)>, chemical: &str, max: u64) -> u64 {
    if holds.chemical.is_some_and(|c| c != chemical) {
        return 0;
    }
    match held {
        Some(_) if holds.store == Store::Creative => 0,
        Some((id, _)) if id != chemical => 0,
        Some((_, amount)) => holds.capacity.saturating_sub(*amount).min(max),
        None => holds.capacity.min(max),
    }
}

/// Puts up to `max` of `chemical` into one item (the slot's stack is one item: chemical items
/// don't stack): what went, and the stack after.
pub fn fill(stack: &ItemStack, chemical: &str, max: u64) -> (u64, ItemStack) {
    let Some(h) = holds(stack) else { return (0, stack.clone()) };
    // A stack of empty tank items would all take what one was given.
    if stack.count() > 1 {
        return (0, stack.clone());
    }
    let held = contents(stack);
    let went = room(h, held.as_ref(), chemical, max);
    if went == 0 {
        return (0, stack.clone());
    }
    // An empty creative tank swallows what it is given (`ChemicalTankChemicalTank.insert`).
    if h.store == Store::Creative {
        return (went, stack.clone());
    }
    let now = held.map_or(0, |(_, a)| a);
    (went, with(stack, chemical, now + went))
}

/// Takes up to `max` out of an item, of `want` or of whatever it holds: what came and the stack
/// after.
pub fn drain(stack: &ItemStack, want: Option<&str>, max: u64) -> Option<(String, u64, ItemStack)> {
    let h = holds(stack)?;
    if stack.count() > 1 || h.fill_only() {
        return None;
    }
    let (id, amount) = contents(stack)?;
    if want.is_some_and(|w| w != id) {
        return None;
    }
    let (took, left) = drained(h, amount, max);
    (took > 0).then(|| (id.clone(), took, with(stack, &id, left)))
}

/// What a drain of up to `max` from `amount` gives and leaves: a creative tank gives without
/// running out.
pub fn drained(holds: Holds, amount: u64, max: u64) -> (u64, u64) {
    let took = amount.min(max);
    if holds.store == Store::Creative { (took, amount) } else { (took, amount - took) }
}

/// Whether a chemical item may leave a slot that fills it (`filling`: only once full) or one
/// that empties it (only once empty), as `ChemicalInventorySlot`'s extract rules.
pub fn leaves(holds: Holds, amount: u64, filling: bool) -> bool {
    if holds.store == Store::Creative || (!filling && holds.fill_only()) {
        return true;
    }
    if filling { amount >= holds.capacity } else { amount == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_take_their_own_chemical_up_to_capacity() {
        let hydrogen = Holds { chemical: Some("mekanism:hydrogen"), capacity: 24_000, store: Store::Component };
        let any = Holds { chemical: None, capacity: 16_000, store: Store::Component };
        assert_eq!(room(hydrogen, None, "mekanism:hydrogen", 1_000), 1_000);
        assert_eq!(room(hydrogen, None, "mekanism:oxygen", 1_000), 0);
        assert_eq!(room(hydrogen, Some(&("mekanism:hydrogen".into(), 23_500)), "mekanism:hydrogen", 1_000), 500);
        assert_eq!(room(any, Some(&("mekanism:oxygen".into(), 10)), "mekanism:hydrogen", 1_000), 0);
        assert_eq!(room(any, None, "mekanism:sulfuric_acid", 99_999), 16_000);
        assert!(leaves(any, 16_000, true) && !leaves(any, 15_999, true));
        assert!(leaves(any, 0, false) && !leaves(any, 1, false));
    }

    #[test]
    fn tank_items_keep_their_chemical_in_the_saved_tank() {
        let mut saved = Compound::new();
        saved.insert("dump".into(), Tag::Byte(1));
        assert_eq!(saved_tank(&saved), None);
        let full = with_saved_tank(saved.clone(), "mekanism:oxygen", 4_000);
        assert_eq!(saved_tank(&full), Some(("mekanism:oxygen".into(), 4_000)));
        // Other saved keys stay.
        assert!(full.contains_key(&"dump".into()));
        // Emptied: no tank list, so the item is plain again.
        assert!(!with_saved_tank(full, "mekanism:oxygen", 0).contains_key(&"chemicals".into()));
        // A broken empty tank saved `mekanism:empty`: nothing held.
        let mut empty = Compound::new();
        empty.insert("chemicals".into(), crate::tanks::chemicals_tag(&[crate::chemical::ChemicalTank::new(64_000)]));
        assert_eq!(saved_tank(&empty), None);
        let tank = Holds { chemical: None, capacity: 64_000, store: Store::SavedTank };
        let creative = Holds { store: Store::Creative, ..tank };
        assert_eq!(drained(tank, 500, 200), (200, 300));
        assert_eq!(drained(creative, 500, 200), (200, 500));
        assert_eq!(room(creative, None, "mekanism:oxygen", 100), 100);
        assert_eq!(room(creative, Some(&("mekanism:oxygen".into(), 64_000)), "mekanism:oxygen", 100), 0);
        assert!(leaves(creative, 1, false));
    }
}
