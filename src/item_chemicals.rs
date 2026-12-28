//! Mekanism's chemical capability on items (`Capabilities.CHEMICAL.item()`).
//!
//! This mod's own chemical items ([`crate::chem_items`]) answer it, so other mods can fill and
//! empty them, and the chemical slots accept any other mod's item that answers it
//! (`ChemicalInventorySlot`). Slots read this mod's own items directly.

use crate::chem_items;
use crate::chemical::ChemicalStack;
use crate::chemical_api::{ITEM_CHEMICAL_V1, MekanismChemicalV1};
use crate::transfer::{ChemicalExtension, ChemicalHandler};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use mod_api::{Capability, Host, ItemCapabilityKey, ItemPlace, ItemResource, ItemStack, Registrar, ServerHost, Transaction};

/// The item chemical capability; its handler is the blocks' [`ChemicalHandler`].
pub const ITEM_CHEMICAL: ItemCapabilityKey<dyn ChemicalHandler> = ItemCapabilityKey::new("mekanism:item_chemical");

/// One of this mod's chemical items at a place (`ComponentBackedChemicalTank`), with what went
/// through it this tick.
struct OwnItem(ItemPlace, Mutex<Limit>);

/// Server ticks, for the limits below.
static TICK: AtomicI64 = AtomicI64::new(0);

pub fn tick() {
    TICK.fetch_add(1, Ordering::Relaxed);
}

/// The item's transfer limits (`createManualBypassRateLimit`): each way its rate a tick, given
/// back when a transfer is undone.
#[derive(Default)]
struct Limit {
    tick: i64,
    /// What the item held after each transfer of this tick, and what had gone in and out by
    /// then. An undone transfer puts back what it held before.
    log: Vec<(u64, [u64; 2])>,
}

impl Limit {
    /// What went in and out this tick, with the item holding `held` now.
    fn used(&mut self, tick: i64, held: u64) -> [u64; 2] {
        if self.tick != tick {
            (self.tick, self.log) = (tick, Vec::new());
        }
        let known = self.log.iter().rposition(|(h, _)| *h == held);
        self.log.truncate(known.map_or(0, |i| i + 1));
        self.log.last().map_or([0; 2], |(_, used)| *used)
    }

    fn moved(&mut self, held: u64, mut used: [u64; 2], way: usize, amount: u64) {
        used[way] += amount;
        self.log.push((held, used));
    }
}

impl OwnItem {
    /// One item of what is here: changing it splits it off its stack.
    fn one(&self, host: &mut dyn ServerHost) -> Option<ItemStack> {
        use crate::machine::Stack;
        self.0.stack(host).map(|s| s.with_count(1))
    }

    fn put(&self, host: &mut dyn ServerHost, tx: &Transaction, after: &ItemStack) -> bool {
        self.0.exchange(host, tx, &ItemResource::of(after), 1) == 1
    }

    /// What of `amount` may still go `way` (0 in, 1 out) this tick, and what went so far.
    fn allowed(&self, stack: &ItemStack, way: usize, amount: u64) -> (u64, [u64; 2]) {
        let tick = TICK.load(Ordering::Relaxed);
        let held = chem_items::contents(stack).map_or(0, |(_, n)| n);
        let used = self.1.lock().unwrap().used(tick, held);
        (amount.min(chem_items::rate(stack).saturating_sub(used[way])), used)
    }

    fn moved(&self, after: &ItemStack, used: [u64; 2], way: usize, amount: u64) {
        let held = chem_items::contents(after).map_or(0, |(_, n)| n);
        self.1.lock().unwrap().moved(held, used, way, amount);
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
        let (amount, used) = self.allowed(&stack, 0, amount);
        let (went, after) = chem_items::fill(&stack, chemical, amount);
        // An empty creative tank takes without changing.
        if went == 0 || (after != stack && !self.put(host, tx, &after)) {
            return 0;
        }
        self.moved(&after, used, 0, went);
        went
    }

    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let stack = self.one(host)?;
        let (amount, used) = self.allowed(&stack, 1, amount);
        let (id, amount, after) = chem_items::drain(&stack, chemical, amount)?;
        // A creative tank gives without changing.
        if after != stack && !self.put(host, tx, &after) {
            return None;
        }
        self.moved(&after, used, 1, amount);
        Some(ChemicalStack { id, amount })
    }
}

impl crate::transfer::ChemicalPermissions for OwnItem {
    fn can_extract(&self, host: &mut dyn ServerHost, tank: usize) -> bool {
        tank == 0 && self.one(host).and_then(|stack| chem_items::holds(&stack)).is_some_and(|kind| !kind.fill_only())
    }
}

/// Answers [`ITEM_CHEMICAL`] for the item `id` of [`chem_items`].
pub fn provide(r: &mut dyn Registrar, id: &str) {
    r.item_capability(&ITEM_CHEMICAL, id, |_, place: &ItemPlace| Some(Box::new(OwnItem(place.clone(), Mutex::default())) as Box<dyn ChemicalHandler>));
    r.item_capability(&ITEM_CHEMICAL_V1, id, |_, place: &ItemPlace| Some(Box::new(ChemicalExtension(OwnItem(place.clone(), Mutex::default()))) as Box<dyn MekanismChemicalV1>));
}

/// Whether an item is another mod's that holds chemicals.
pub fn is_other(host: &dyn Host, stack: &ItemStack) -> bool {
    chem_items::holds(stack).is_none() && ITEM_CHEMICAL.covers(host, stack.item())
}

/// Whether a chemical slot takes the item.
pub fn fits(host: &dyn Host, stack: &ItemStack) -> bool {
    chem_items::holds(stack).is_some() || is_other(host, stack)
}

/// Whether a slot that empties items takes the item: a jetpack or flamethrower only fills.
pub fn empties(host: &dyn Host, stack: &ItemStack) -> bool {
    chem_items::holds(stack).map_or_else(|| is_other(host, stack), |h| !h.fill_only())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_lasts_a_tick_and_forgets_what_was_undone() {
        let mut l = Limit::default();
        let used = l.used(5, 100);
        l.moved(150, used, 0, 50);
        let used = l.used(5, 150);
        assert_eq!(used, [50, 0]);
        l.moved(120, used, 1, 30);
        assert_eq!(l.used(5, 120), [50, 30]);
        // The last one undone, then all of them.
        assert_eq!(l.used(5, 150), [50, 0]);
        assert_eq!(l.used(5, 100), [0, 0]);
        l.moved(200, [0, 0], 0, 100);
        assert_eq!(l.used(6, 200), [0, 0]);
    }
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
        let make = || OwnItem(ItemPlace::PlayerHand { player: 7, hand: Hand::Main }, Mutex::default());
        let item = make();
        let aborted: Result<(), u64> = host.transaction(|h, tx| Err(item.insert(h, tx, "mekanism:oxygen", 500)));
        assert_eq!(aborted, Err(500));
        assert_eq!(item.contents(&mut host, 0), None);
        // The undone 500 don't count; no more goes in this tick, but another handler has its own.
        for went in [1_000, 0] {
            assert_eq!(host.transaction(|h, tx| Ok::<_, ()>(item.insert(h, tx, "mekanism:hydrogen", 5_000))), Ok(went));
        }
        assert_eq!(host.transaction(|h, tx| Ok::<_, ()>(make().insert(h, tx, "mekanism:hydrogen", 5_000))), Ok(1_000));
        assert_eq!(item.contents(&mut host, 0).map(|c| (c.id, c.amount)), Some(("mekanism:hydrogen".to_owned(), 2_000)));
        assert_eq!(host.transaction(|h, tx| Ok::<_, ()>(item.extract(h, tx, Some("mekanism:oxygen"), 10))), Ok(None));
        assert_eq!(host.transaction(|h, tx| Ok::<_, ()>(item.extract(h, tx, None, 300))).unwrap().map(|c| c.amount), Some(300));
        assert_eq!(item.contents(&mut host, 0).map(|c| c.amount), Some(1_700));

        // The extension sees the same contents and limits, without access to the dropper API.
        let extension = ChemicalExtension(item);
        assert!(extension.can_extract(&mut host, 0));
        assert!(!extension.can_extract(&mut host, 1));
        assert_eq!(extension.contents(&mut host, 1), None);
        assert_eq!(extension.radioactivity(&mut host, "mekanism:hydrogen"), Some(0.0));
        assert_eq!(extension.radioactivity(&mut host, "mekanism:polonium"), Some(0.05));
        assert_eq!(extension.radioactivity(&mut host, "example:missing"), None);
        let aborted: Result<(), u64> = host.transaction(|h, tx| {
            let taken = extension.extract(h, tx, None, 5_000).unwrap();
            Err(taken.amount)
        });
        assert_eq!(aborted, Err(700));
        assert_eq!(extension.contents(&mut host, 0).map(|c| c.amount), Some(1_700));
        let committed = host.transaction(|h, tx| Ok::<_, ()>(extension.extract(h, tx, None, 5_000)));
        assert_eq!(committed.unwrap().map(|c| c.amount), Some(700));
        assert_eq!(extension.contents(&mut host, 0).map(|c| c.amount), Some(1_000));
    }
}
