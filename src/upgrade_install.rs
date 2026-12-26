//! A block's upgrades (`TileComponentUpgrade`): how many of each kind are installed, saved under
//! [`KEY`], with one input slot and one output slot. An upgrade the block supports, put in the
//! input slot, installs after `UPGRADE_TICKS_REQUIRED` (20) ticks, as many at once as the kind's
//! max allows; the rest stays in the slot. Uninstall ([`uninstall`]) moves one, or with shift all,
//! of a kind to the output slot, as far as they fit. A sneaking click with an upgrade in hand
//! installs it at once ([`UpgradeItem`], `ItemUpgrade.useOn`).
//!
//! Clients get the counts and the install's ticks in the block entity's update tag
//! ([`tag_into`]), for the upgrade window (`machine_screen.rs`) and the muffled machine sounds.
//!
//! Before 0.5.0 the block's two upgrade slots held the installed upgrades themselves. A block
//! without [`KEY`] is such a block (or a new, empty one): its first tick installs what the slots
//! hold ([`Component::migrate`]).

use crate::entity_data::EntityData;
use crate::energy::Upgrades;
use crate::machine::Stack;
use mod_api::{Compound, Host, HostSide, InteractionResult, ItemStack, Registrar, ServerHost, Tag};
use std::collections::BTreeMap;

/// `UPGRADE_TICKS_REQUIRED` (`SharedConstants.TICKS_PER_SECOND`).
pub const TICKS: i32 = 20;
/// The saved upgrades.
pub const KEY: &str = "upgrades";
/// What versions before 0.5.0 saved the install in.
pub const OLD_KEY: &str = "upgrade_install";
/// How many ticks in a row a change is sent to clients: the block entity's own tick sends what
/// was saved before it, so the second one has the change.
const SENDS: i32 = 2;

/// The installed upgrades by kind (`mekanism:speed`), and the install in progress.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Component {
    pub counts: BTreeMap<String, u32>,
    pub ticks: i32,
    /// Ticks left that send this to clients.
    sends: i32,
}

impl Component {
    pub fn read(nbt: &Compound) -> Option<Self> {
        let Some(Tag::Compound(c)) = nbt.get(&KEY.into()) else { return None };
        let int = |c: &Compound, k: &str| match c.get(&k.into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        let mut counts = BTreeMap::new();
        if let Some(Tag::Compound(installed)) = c.get(&"installed".into()) {
            for (kind, n) in installed.iter() {
                let kind = kind.to_string_lossy().to_string();
                if let Tag::Int(n) = n
                    && *n > 0
                {
                    let n = (*n as u32).min(crate::machines::upgrade_max(&kind));
                    counts.insert(kind, n);
                }
            }
        }
        Some(Component { counts, ticks: int(c, "ticks").clamp(0, TICKS), sends: int(c, "sends").max(0) })
    }

    pub fn write(&self, nbt: &mut Compound) {
        nbt.insert(KEY.into(), Tag::Compound(self.tag()));
    }

    fn tag(&self) -> Compound {
        let mut installed = Compound::new();
        for (kind, n) in self.counts.iter().filter(|(_, n)| **n > 0) {
            installed.insert(kind.as_str().into(), Tag::Int(*n as i32));
        }
        let mut c = Compound::new();
        c.insert("installed".into(), Tag::Compound(installed));
        c.insert("ticks".into(), Tag::Int(self.ticks));
        c.insert("sends".into(), Tag::Int(self.sends));
        c
    }

    pub fn count(&self, kind: &str) -> u32 {
        self.counts.get(kind).copied().unwrap_or(0)
    }

    pub fn has(&self, kind: &str) -> bool {
        self.count(kind) > 0
    }

    /// The upgrades the machine formulas use.
    pub fn upgrades(&self) -> Upgrades {
        Upgrades {
            speed: self.count("mekanism:speed"),
            energy: self.count("mekanism:energy"),
            chemical: self.count("mekanism:chemical"),
            muffling: self.count("mekanism:muffling"),
        }
    }

    /// `addUpgrades`: how many of `available` go in, up to the kind's max.
    pub fn add(&mut self, kind: &str, available: u32) -> u32 {
        let have = self.count(kind);
        let n = crate::machines::upgrade_max(kind).saturating_sub(have).min(available);
        if n > 0 {
            self.counts.insert(kind.to_owned(), have + n);
        }
        n
    }

    /// Takes `n` of `kind` out (they are known to be installed).
    fn remove(&mut self, kind: &str, n: u32) {
        let left = self.count(kind).saturating_sub(n);
        if left == 0 {
            self.counts.remove(kind);
        } else {
            self.counts.insert(kind.to_owned(), left);
        }
    }

    /// One `tickServer`: `input` is the supported upgrade in the input slot. Returns how many
    /// leave the slot.
    fn step(&mut self, input: Option<(&str, u32)>) -> u32 {
        let waiting = input.filter(|(kind, n)| *n > 0 && self.count(kind) < crate::machines::upgrade_max(kind));
        let Some((kind, n)) = waiting else {
            self.ticks = 0;
            return 0;
        };
        if self.ticks < TICKS {
            self.ticks += 1;
            return 0;
        }
        self.ticks = 0;
        self.add(kind, n)
    }

    /// A block from before the counts: what its slots hold is installed. Returns how many leave
    /// each slot.
    fn migrate(held: &[Option<(String, u32)>; 2]) -> (Self, [u32; 2]) {
        let mut c = Component::default();
        let took = [0, 1].map(|i| held[i].as_ref().map_or(0, |(kind, n)| c.add(kind, *n)));
        (c, took)
    }
}

/// `block`'s upgrades after this tick's install step on its `slots` (input, output) in `items`,
/// saved in `nbt`. Follow with [`send`].
pub fn tick(host: &dyn Host, block: &str, items: &mut [Option<ItemStack>], slots: [usize; 2], nbt: &mut Compound) -> Component {
    let held = |items: &[Option<ItemStack>], i: usize| {
        let stack = items.get(i)?.as_ref()?;
        let kind = crate::machines::upgrade_type(host, stack)?;
        crate::machines::supports_upgrade(block, &kind).then(|| (kind, stack.count()))
    };
    let Some(before) = Component::read(nbt) else {
        let (mut c, took) = Component::migrate(&slots.map(|i| held(items, i)));
        for (i, n) in slots.into_iter().zip(took) {
            if n > 0 {
                crate::machine::take(&mut items[i], n);
            }
        }
        c.sends = if c.counts.is_empty() { 0 } else { SENDS };
        nbt.remove(&OLD_KEY.into());
        c.write(nbt);
        return c;
    };
    let mut c = before.clone();
    let input = held(items, slots[0]);
    let n = c.step(input.as_ref().map(|(k, n)| (k.as_str(), *n)));
    if n > 0 {
        crate::machine::take(&mut items[slots[0]], n);
    }
    if c != before {
        c.sends = SENDS;
        c.write(nbt);
    }
    c
}

/// Sends a change of the block's upgrades at `pos` to clients.
pub fn send(host: &mut dyn ServerHost, pos: [i32; 3], nbt: &mut Compound) {
    let Some(mut c) = Component::read(nbt).filter(|c| c.sends > 0) else { return };
    c.sends -= 1;
    c.write(nbt);
    host.block_entity_sync(pos);
}

/// `removeUpgrade`: one (or `all`) of `kind` leaves the block for the output slot, as many as fit
/// there. True when the block changed.
pub fn uninstall(host: &dyn Host, items: &mut [Option<ItemStack>], output: usize, nbt: &mut Compound, kind: &str, all: bool) -> bool {
    let Some(mut c) = Component::read(nbt) else { return false };
    let installed = c.count(kind);
    let Some(stack) = crate::creative::upgrade_stack(kind, installed.max(1)).filter(|_| installed > 0) else { return false };
    let Some(slot) = items.get_mut(output) else { return false };
    let max = host.max_stack_size(stack.item()).unwrap_or(64);
    let have = match slot {
        None => 0,
        Some(s) if s.stacks_with(&stack) => s.count(),
        Some(_) => return false,
    };
    let n = (if all { installed } else { 1 }).min(max.saturating_sub(have));
    if n == 0 {
        return false;
    }
    *slot = Some(stack.with_count(have + n));
    c.remove(kind, n);
    c.sends = SENDS;
    c.write(nbt);
    true
}

/// A slot rule for a block's upgrade slots: supported upgrades in the input, nothing by hand in
/// the output (`UpgradeInventorySlot.output`).
pub fn slot_rule(host: &dyn Host, block: &str, slots: [usize; 2], event: &mut mod_api::MenuSlotRulesEvent<'_>) {
    if event.container != mod_api::MenuContainer::Main {
        return;
    }
    if event.slot == slots[0] {
        event.may_place &= crate::machines::upgrade_fits(host, block, event.stack);
    } else if event.slot == slots[1] {
        event.may_place = false;
    }
}

/// Copies the upgrades into a block entity's update tag.
pub fn tag_into(nbt: &Compound, tag: &mut Compound) {
    if let Some(c) = Component::read(nbt).filter(|c| !c.counts.is_empty() || c.ticks > 0 || c.sends > 0) {
        c.write(tag);
    }
}

/// The upgrades a broken block's drop keeps: none when nothing is installed (so an empty block's
/// drop stays plain), and to be sent again where it is placed.
pub fn kept(nbt: &Compound) -> Option<Tag> {
    let c = Component::read(nbt).filter(|c| !c.counts.is_empty())?;
    Some(Tag::Compound(Component { ticks: 0, sends: SENDS, ..c }.tag()))
}

/// `UpgradesRecipeData.merge` over every ingredient's saved data, for `block`: `None` when a kind
/// passes its max or the block doesn't support it; `Some(None)` when nothing is installed.
pub fn merged<'a>(saved: impl Iterator<Item = &'a Compound>, block: &str) -> Option<Option<Tag>> {
    let mut out = Component { sends: SENDS, ..Default::default() };
    for c in saved.filter_map(Component::read) {
        for (kind, n) in c.counts {
            if !crate::machines::supports_upgrade(block, &kind) || out.add(&kind, n) < n {
                return None;
            }
        }
    }
    Some((!out.counts.is_empty()).then(|| Tag::Compound(out.tag())))
}

/// `ItemUpgrade.useOn`: sneaking with an upgrade on a block that takes it installs as many as fit.
struct UpgradeItem;

#[mod_api::horizon_part]
impl mod_api::ItemPart for UpgradeItem {
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.entity().is_shift_key_down(&*host) != Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        // A block entity that has never ticked has no upgrades yet, nor has one that takes none.
        let entity = host.block_entity(level, event.pos)?;
        let mut c = Component::read(&entity.data(&*host)?)?;
        let kind = crate::machines::upgrade_type(&*host, event.stack)?;
        let block = level.block(&*host, event.pos)?.id(&*host);
        if !crate::machines::supports_upgrade(&block, &kind) {
            return None;
        }
        let n = c.add(&kind, event.stack.count());
        if n > 0 {
            c.sends = SENDS;
            let mut patch = Compound::new();
            c.write(&mut patch);
            let _ = entity.merge(host, patch);
            if player.is_creative(&*host) != Some(true) {
                let stack: &ItemStack = event.stack;
                let left = stack.count().saturating_sub(n);
                let slot = match event.hand {
                    mod_api::Hand::Main => player.selected_slot(&*host)? as u32,
                    _ => 40,
                };
                let _ = player.set_inventory_slot(host, slot, (left > 0).then(|| stack.with_count(left)));
            }
        }
        Some(InteractionResult::Success)
    }
}

pub fn register(r: &mut dyn Registrar) {
    let key = r.item_key("mekanism:upgrade");
    r.item_part(key, UpgradeItem);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEED: &str = "mekanism:speed";
    const MUFFLING: &str = "mekanism:muffling";

    #[test]
    fn an_upgrade_installs_after_twenty_ticks_and_extras_stay() {
        let mut c = Component::default();
        for t in 1..=TICKS {
            assert_eq!(c.step(Some((SPEED, 5))), 0, "tick {t}");
            assert_eq!(c.ticks, t);
        }
        assert_eq!(c.step(Some((SPEED, 5))), 5);
        assert_eq!((c.count(SPEED), c.ticks), (5, 0));
        // Three more fit of the next five; then the slot waits for nothing.
        for _ in 0..TICKS {
            assert_eq!(c.step(Some((SPEED, 5))), 0);
        }
        assert_eq!(c.step(Some((SPEED, 5))), 3);
        assert_eq!(c.step(Some((SPEED, 2))), 0);
        assert_eq!((c.count(SPEED), c.ticks), (8, 0));
        // Taking the stack out midway starts the wait over; another kind installs beside it.
        c.step(Some((MUFFLING, 1)));
        assert_eq!(c.step(None), 0);
        assert_eq!(c.ticks, 0);
        for _ in 0..=TICKS {
            c.step(Some((MUFFLING, 4)));
        }
        assert_eq!(c.upgrades(), Upgrades { speed: 8, muffling: 1, ..Default::default() });
    }

    #[test]
    fn an_old_block_keeps_what_its_slots_held() {
        let (c, took) = Component::migrate(&[Some((SPEED.into(), 5)), Some((SPEED.into(), 5))]);
        assert_eq!((c.count(SPEED), took), (8, [5, 3]));
        let (c, took) = Component::migrate(&[Some((MUFFLING.into(), 3)), None]);
        assert_eq!((c.count(MUFFLING), took), (1, [1, 0]));
        let mut nbt = Compound::new();
        c.write(&mut nbt);
        assert_eq!(Component::read(&nbt), Some(c));
        assert_eq!(Component::read(&Compound::new()), None);
    }

    #[test]
    fn drops_keep_upgrades_only_when_there_are_some() {
        let mut nbt = Compound::new();
        Component { ticks: 7, ..Default::default() }.write(&mut nbt);
        assert_eq!(kept(&nbt), None);
        let mut c = Component::default();
        c.add(SPEED, 4);
        c.write(&mut nbt);
        let mut placed = Compound::new();
        placed.insert(KEY.into(), kept(&nbt).unwrap());
        let read = Component::read(&placed).unwrap();
        assert_eq!((read.count(SPEED), read.ticks, read.sends), (4, 0, SENDS));
    }

    #[test]
    fn crafting_merges_counts_up_to_the_max() {
        let with = |kind: &str, n: u32| {
            let mut c = Component::default();
            c.add(kind, n);
            let mut nbt = Compound::new();
            c.write(&mut nbt);
            nbt
        };
        let block = "mekanism:enrichment_chamber";
        let (a, b, m) = (with(SPEED, 5), with(SPEED, 3), with(MUFFLING, 1));
        let Some(Some(tag)) = merged([&a, &b, &m].into_iter(), block) else { panic!("fits") };
        let mut nbt = Compound::new();
        nbt.insert(KEY.into(), tag);
        let c = Component::read(&nbt).unwrap();
        assert_eq!((c.count(SPEED), c.count(MUFFLING)), (8, 1));
        assert_eq!(merged([&a, &a].into_iter(), block), None, "ten speed upgrades");
        assert_eq!(merged([&with("mekanism:anchor", 1)].into_iter(), block), None, "not supported");
        assert_eq!(merged([&Compound::new()].into_iter(), block), Some(None));
    }
}
