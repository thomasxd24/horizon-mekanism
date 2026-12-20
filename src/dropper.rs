//! The gauge dropper (`ItemGaugeDropper`): holds up to 16,000 mB of one chemical
//! (`mekanism:chemicals`). Used on a block with chemical tanks, an empty dropper draws from it and
//! a filled one empties into it; a sneaking use in the air dumps what it holds. Each fires
//! `mekanism:use_gauge_dropper`.
//!
//! Adapted: Mekanism's dropper fills and empties a screen's gauges (this port's screens have no
//! clickable gauges, so it works on the block instead) and holds fluids too; this one holds
//! chemicals only.

use crate::chemical::ChemicalStack;
use crate::gear::{chemical_list, CHEMICALS};
use crate::transfer::CHEMICAL;
use mod_api::{Direction, Hand, HostSide, HostTransaction, InteractionResult, ItemStack, PlayerRef, ServerHost, Tag};

/// `gaugeDropperCapacity`.
pub const CAPACITY: u64 = 16_000;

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

/// What a dropper holds: its chemical and amount.
pub fn held(stack: &ItemStack) -> Option<(String, u64)> {
    parse(&stack.get(&Raw)?)
}

/// The first non-empty entry of a `mekanism:chemicals` list.
pub fn parse(list: &Tag) -> Option<(String, u64)> {
    let Tag::List(list) = list else { return None };
    list.iter().find_map(|t| {
        let Tag::Compound(c) = t else { return None };
        let id = match c.get(&"id".into()) {
            Some(Tag::String(s)) => s.to_string_lossy(),
            _ => return None,
        };
        let amount = match c.get(&"amount".into()) {
            Some(Tag::Long(a)) => (*a).max(0) as u64,
            Some(Tag::Int(a)) => (*a).max(0) as u64,
            _ => 0,
        };
        (amount > 0).then_some((id, amount))
    })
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

fn put_back(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand, stack: ItemStack) {
    if let Some(living) = host.living(player.entity()) {
        let _ = living.set_hand_item(host, hand, Some(stack));
    }
}

struct GaugeDropper;

#[mod_api::horizon_part]
impl mod_api::ItemPart for GaugeDropper {
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let side = Direction::ALL.into_iter().find(|d| d.normal() == event.face)?;
        let cap = level.capability(host, &CHEMICAL, event.pos, Some(side))?;
        let next = match held(event.stack) {
            None => {
                let got: Result<Option<ChemicalStack>, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, None, CAPACITY)));
                let came = got.ok().flatten().filter(|c| c.amount > 0)?;
                with(event.stack, &came.id, came.amount)
            }
            Some((chemical, amount)) => {
                let went: Result<u64, ()> = host.transaction(|h, tx| Ok(cap.insert(h, tx, &chemical, amount)));
                let went = went.ok().filter(|w| *w > 0)?;
                with(event.stack, &chemical, amount - went.min(amount))
            }
        };
        put_back(host, player, event.hand, next);
        crate::advancements::fire(host, event.player, "mekanism:use_gauge_dropper");
        Some(InteractionResult::Success)
    }

    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.entity().is_shift_key_down(&*host) != Some(true) || held(event.stack).is_none() {
            return None;
        }
        put_back(host, player, event.hand, with(event.stack, "", 0));
        crate::advancements::fire(host, event.player, "mekanism:use_gauge_dropper");
        Some(InteractionResult::Success)
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let key = r.item_key("mekanism:gauge_dropper");
    r.item_part(key, GaugeDropper);
    crate::chem_items::add(key, None, CAPACITY);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dropper_reads_what_it_holds() {
        assert_eq!(parse(&chemical_list("mekanism:oxygen", 1_000)), Some(("mekanism:oxygen".into(), 1_000)));
        assert_eq!(parse(&chemical_list("mekanism:oxygen", 0)), None, "empty");
        assert_eq!(CAPACITY, 16 * 1_000);
    }
}
