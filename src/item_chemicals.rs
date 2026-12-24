//! Mekanism's chemical capability on items (`Capabilities.CHEMICAL.item()`).
//!
//! This mod's own chemical items ([`crate::chem_items`]) answer it, so other mods can fill and
//! empty them, and the chemical slots accept any other mod's item that answers it
//! (`ChemicalInventorySlot`). Slots read this mod's own items directly.

use crate::chem_items;
use crate::chemical::ChemicalStack;
use crate::transfer::ChemicalHandler;
use mod_api::{Capability, Host, ItemCapabilityKey, ItemPlace, ItemResource, ItemStack, Registrar, ServerHost, Transaction};

/// The item chemical capability; its handler is the blocks' [`ChemicalHandler`].
pub const ITEM_CHEMICAL: ItemCapabilityKey<dyn ChemicalHandler> = ItemCapabilityKey::new("mekanism:item_chemical");

/// One of this mod's chemical items at a place (`ComponentBackedChemicalTank`).
struct OwnItem(ItemPlace);

impl OwnItem {
    /// One item of what is here: changing it splits it off its stack.
    fn one(&self, host: &mut dyn ServerHost) -> Option<ItemStack> {
        use crate::machine::Stack;
        self.0.stack(host).map(|s| s.with_count(1))
    }

    fn put(&self, host: &mut dyn ServerHost, tx: &Transaction, after: &ItemStack) -> bool {
        self.0.exchange(host, tx, &ItemResource::of(after), 1) == 1
    }
}

impl ChemicalHandler for OwnItem {
    fn tanks(&self, _: &mut dyn ServerHost) -> usize {
        1
    }

    fn contents(&self, host: &mut dyn ServerHost, tank: usize) -> Option<ChemicalStack> {
        if tank != 0 {
            return None;
        }
        let (id, amount) = chem_items::contents(&self.one(host)?)?;
        Some(ChemicalStack { id, amount })
    }

    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, chemical: &str, amount: u64) -> u64 {
        let Some(stack) = self.one(host) else { return 0 };
        let (went, after) = chem_items::fill(&stack, chemical, amount.min(chem_items::rate(&stack)));
        if went > 0 && self.put(host, tx, &after) { went } else { 0 }
    }

    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let stack = self.one(host)?;
        let (id, amount, after) = chem_items::drain(&stack, chemical, amount.min(chem_items::rate(&stack)))?;
        // A creative tank gives without changing.
        (after == stack || self.put(host, tx, &after)).then_some(ChemicalStack { id, amount })
    }
}

/// Answers [`ITEM_CHEMICAL`] for the item `id` of [`chem_items`].
pub fn provide(r: &mut dyn Registrar, id: &str) {
    r.item_capability(&ITEM_CHEMICAL, id, |_, place: &ItemPlace| Some(Box::new(OwnItem(place.clone())) as Box<dyn ChemicalHandler>));
}

/// Whether an item is another mod's that holds chemicals.
pub fn is_other(host: &dyn Host, stack: &ItemStack) -> bool {
    chem_items::holds(stack).is_none() && ITEM_CHEMICAL.covers(host, stack.item())
}

/// Whether a chemical slot takes the item.
pub fn fits(host: &dyn Host, stack: &ItemStack) -> bool {
    chem_items::holds(stack).is_some() || is_other(host, stack)
}

type Handler = Capability<dyn ChemicalHandler>;

/// What the item's tanks hold, through its handler.
fn held(host: &mut dyn ServerHost, cap: &Handler) -> Vec<ChemicalStack> {
    (0..cap.tanks(host)).filter_map(|i| cap.contents(host, i)).filter(|c| c.amount > 0).collect()
}

/// Takes up to `room` of a chemical `takes` accepts out of one chemical item, as fast as the item
/// gives it: what came and the item after.
pub fn empty(host: &mut dyn ServerHost, stack: &ItemStack, room: u64, takes: impl Fn(&str) -> bool) -> Option<(String, u64, ItemStack)> {
    if room == 0 {
        return None;
    }
    if chem_items::holds(stack).is_some() {
        let (id, _) = chem_items::contents(stack).filter(|(id, _)| takes(id))?;
        return chem_items::drain(stack, Some(&id), room.min(chem_items::rate(stack)));
    }
    if stack.count() > 1 || !is_other(&*host, stack) {
        return None;
    }
    let (came, after) = crate::mb_screen::with_item_cap(host, stack, &ITEM_CHEMICAL, |h, tx, cap| {
        let id = held(h, cap).into_iter().map(|c| c.id).find(|id| takes(id))?;
        cap.extract(h, tx, Some(&id), room).filter(|c| c.amount > 0)
    })?;
    let came = came?;
    Some((came.id, came.amount, after?))
}

/// Puts up to `max` of `chemical` into one chemical item, as fast as it takes it: how much went
/// and the item after. None when nothing goes.
pub fn pour(host: &mut dyn ServerHost, stack: &ItemStack, chemical: &str, max: u64) -> Option<(u64, ItemStack)> {
    if chem_items::holds(stack).is_some() {
        return Some(chem_items::fill(stack, chemical, max.min(chem_items::rate(stack)))).filter(|(went, _)| *went > 0);
    }
    if max == 0 || stack.count() > 1 || !is_other(&*host, stack) {
        return None;
    }
    let (went, after) = crate::mb_screen::with_item_cap(host, stack, &ITEM_CHEMICAL, |h, tx, cap| cap.insert(h, tx, chemical, max))?;
    (went > 0).then_some((went, after?))
}

/// Whether an item is done in a slot that fills it (`filling`: nothing more goes in) or empties
/// it (nothing left), so that it may leave. An item that holds no chemicals always may.
pub fn done(host: &mut dyn ServerHost, stack: &ItemStack, filling: bool) -> bool {
    if let Some(h) = chem_items::holds(stack) {
        return chem_items::leaves(h, chem_items::contents(stack).map_or(0, |(_, a)| a), filling);
    }
    if !is_other(&*host, stack) {
        return true;
    }
    let Some((held, _)) = crate::mb_screen::with_item_cap(host, stack, &ITEM_CHEMICAL, |h, _, cap| held(h, cap)) else { return true };
    if filling { !held.is_empty() && held.iter().all(|c| pour(host, stack, &c.id, 1).is_none()) } else { held.is_empty() }
}

#[cfg(all(test, host_tests))]
mod host_tests {
    use super::*;
    use mod_api::testing::FakeHost;
    use mod_api::{Hand, HostTransaction};

    /// The handler of a tank item in a player's hand fills and empties the item itself, at the
    /// item's rate, and an abort leaves it as it was.
    #[test]
    fn host_tests_a_tank_item_answers_the_item_capability() {
        let _phase = mod_api::__private::PhaseOwner::scope(mod_api::__private::ModPhase::World);
        mod_api::__private::initialize().unwrap();
        let mut host = FakeHost::new();
        host.registries.resolve_items([mod_api::Identifier::parse("mekanism:basic_chemical_tank").unwrap()]).unwrap();
        let key = mod_api::__private::item_key("mekanism:basic_chemical_tank").unwrap();
        chem_items::add_test_tank(key, 64_000, 1_000);
        host.join(7, 70).slots.insert(0, ItemStack::new(key, 1).unwrap());
        let item = OwnItem(ItemPlace::PlayerHand { player: 7, hand: Hand::Main });
        let aborted: Result<(), u64> = host.transaction(|h, tx| Err(item.insert(h, tx, "mekanism:oxygen", 500)));
        assert_eq!(aborted, Err(500));
        assert_eq!(item.contents(&mut host, 0), None);
        for _ in 0..2 {
            assert_eq!(host.transaction(|h, tx| Ok::<_, ()>(item.insert(h, tx, "mekanism:hydrogen", 5_000))), Ok(1_000));
        }
        assert_eq!(item.contents(&mut host, 0).map(|c| (c.id, c.amount)), Some(("mekanism:hydrogen".to_owned(), 2_000)));
        assert_eq!(host.transaction(|h, tx| Ok::<_, ()>(item.extract(h, tx, Some("mekanism:oxygen"), 10))), Ok(None));
        assert_eq!(host.transaction(|h, tx| Ok::<_, ()>(item.extract(h, tx, None, 300))).unwrap().map(|c| c.amount), Some(300));
        assert_eq!(item.contents(&mut host, 0).map(|c| c.amount), Some(1_700));
    }
}
