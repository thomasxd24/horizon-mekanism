//! The gauge dropper (`ItemGaugeDropper`): holds up to 16,000 mB of one chemical
//! (`mekanism:chemicals`) or one fluid (`mekanism:dropper_fluid`), never both (`MergedTank`).
//! Used on a block with chemical or fluid tanks, an empty dropper draws from it (chemicals
//! first) and a filled one empties into it; a sneaking use in the air dumps what it holds. Each
//! fires `mekanism:use_gauge_dropper`. Its fluid is an item fluid tank too, so machines' fluid
//! container slots fill and empty it.
//!
//! Adapted: Mekanism's dropper fills and empties a screen's gauges (this port's screens have no
//! clickable gauges, so it works on the block instead).

use crate::chemical::ChemicalStack;
use crate::gear::{chemical_list, CHEMICALS};
use crate::transfer::CHEMICAL;
use mod_api::{Compound, Direction, FluidResource, FluidStack, Hand, HostSide, HostTransaction, InteractionResult, ItemPlace, ItemStack, PlayerRef, ResourceHandler, ServerHost, Tag, Transaction, FLUIDS};

/// `gaugeDropperCapacity`.
pub const CAPACITY: u64 = 16_000;
/// Where the dropper keeps a fluid.
pub const FLUID: &str = "mekanism:dropper_fluid";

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

/// The fluid a dropper holds and how much.
pub fn fluid_held(stack: &ItemStack) -> Option<(String, u32)> {
    match stack.components()?.as_nbt().get(&FLUID.into()) {
        Some(Tag::Compound(c)) => match (c.get(&"id".into()), c.get(&"amount".into())) {
            (Some(Tag::String(id)), Some(Tag::Int(n))) if *n > 0 => Some((id.to_string_lossy(), *n as u32)),
            _ => None,
        },
        _ => None,
    }
}

fn with_fluid(stack: &ItemStack, fluid: &str, amount: u32) -> ItemStack {
    let mut out = stack.clone();
    let mut patch = Compound::new();
    if amount == 0 {
        patch.insert(format!("!{FLUID}").as_str().into(), Tag::Compound(Compound::new()));
    } else {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(fluid.into()));
        c.insert("amount".into(), Tag::Int(amount as i32));
        patch.insert(FLUID.into(), Tag::Compound(c));
    }
    let _ = out.apply_components(&patch);
    out
}

/// Which way a use moves: what the dropper holds goes into the block, an empty one draws.
#[derive(Debug, PartialEq, Eq)]
pub enum Move {
    EmptyChemical,
    EmptyFluid,
    Draw,
}

pub fn way(chemical: bool, fluid: bool) -> Move {
    if chemical {
        Move::EmptyChemical
    } else if fluid {
        Move::EmptyFluid
    } else {
        Move::Draw
    }
}

/// Puts up to `amount` of `fluid` in `handler`'s tanks: how much went.
fn fill(host: &mut dyn ServerHost, handler: &dyn ResourceHandler<FluidResource>, fluid: &FluidResource, amount: u32) -> u32 {
    let went: Result<u32, ()> = host.transaction(|h, tx| {
        let mut left = amount;
        for i in 0..handler.size(h) {
            if left == 0 {
                break;
            }
            left -= handler.insert(h, tx, i, fluid, left).min(left);
        }
        Ok(amount - left)
    });
    went.unwrap_or(0)
}

/// Takes up to `amount` of the first fluid `handler` holds.
fn draw(host: &mut dyn ServerHost, handler: &dyn ResourceHandler<FluidResource>, amount: u32) -> Option<(FluidResource, u32)> {
    let got: Result<Option<(FluidResource, u32)>, ()> = host.transaction(|h, tx: &Transaction| {
        for i in 0..handler.size(h) {
            let Some(r) = handler.resource(h, i) else { continue };
            if handler.amount(h, i) == 0 {
                continue;
            }
            let came = handler.extract(h, tx, i, &r, amount);
            if came > 0 {
                return Ok(Some((r, came)));
            }
        }
        Ok(None)
    });
    got.ok().flatten()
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
        let chem = held(event.stack);
        let fluid = fluid_held(event.stack);
        let centre = event.pos.map(|v| f64::from(v) + 0.5);
        let next = match way(chem.is_some(), fluid.is_some()) {
            Move::Draw => {
                let from_chemicals = level.capability(host, &CHEMICAL, event.pos, Some(side)).and_then(|cap| {
                    let got: Result<Option<ChemicalStack>, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, None, CAPACITY)));
                    got.ok().flatten().filter(|c| c.amount > 0)
                });
                match from_chemicals {
                    Some(came) => with(event.stack, &came.id, came.amount),
                    None => {
                        let cap = level.capability(host, &FLUIDS, event.pos, Some(side))?;
                        let (r, came) = draw(host, &*cap, CAPACITY as u32)?;
                        let id = r.fluid().key()?.id(&*host);
                        mod_api::fluid_util::trigger_sound_and_game_event(host, &r, level, centre, Some(player), true);
                        with_fluid(event.stack, &id, came)
                    }
                }
            }
            Move::EmptyFluid => {
                let (id, amount) = fluid?;
                let cap = level.capability(host, &FLUIDS, event.pos, Some(side))?;
                let r = FluidResource::of(&FluidStack::new(host.fluid_key(&id)?, 1));
                let went = fill(host, &*cap, &r, amount);
                if went == 0 {
                    return None;
                }
                mod_api::fluid_util::trigger_sound_and_game_event(host, &r, level, centre, Some(player), false);
                with_fluid(event.stack, &id, amount - went.min(amount))
            }
            Move::EmptyChemical => {
                let (chemical, amount) = chem?;
                let cap = level.capability(host, &CHEMICAL, event.pos, Some(side))?;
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
        if player.entity().is_shift_key_down(&*host) != Some(true) || (held(event.stack).is_none() && fluid_held(event.stack).is_none()) {
            return None;
        }
        put_back(host, player, event.hand, with_fluid(&with(event.stack, "", 0), "", 0));
        crate::advancements::fire(host, event.player, "mekanism:use_gauge_dropper");
        Some(InteractionResult::Success)
    }
}

/// The dropper's fluid as an item tank: refused while it holds a chemical.
struct DropperTank(mod_api::ItemComponentFluidTank, ItemPlace);

impl DropperTank {
    fn holds_chemical(&self, host: &mut dyn ServerHost) -> bool {
        self.1.stack(host).is_some_and(|s| held(&s).is_some())
    }
}

impl ResourceHandler<FluidResource> for DropperTank {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        self.0.size(host)
    }
    fn resource(&self, host: &mut dyn ServerHost, i: usize) -> Option<FluidResource> {
        self.0.resource(host, i)
    }
    fn amount(&self, host: &mut dyn ServerHost, i: usize) -> u32 {
        self.0.amount(host, i)
    }
    fn capacity(&self, host: &mut dyn ServerHost, i: usize, resource: &FluidResource) -> u32 {
        if self.holds_chemical(host) { 0 } else { self.0.capacity(host, i, resource) }
    }
    fn is_valid(&self, host: &mut dyn ServerHost, i: usize, resource: &FluidResource) -> bool {
        !self.holds_chemical(host) && self.0.is_valid(host, i, resource)
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, i: usize, resource: &FluidResource, amount: u32) -> u32 {
        if self.holds_chemical(host) {
            return 0;
        }
        self.0.insert(host, tx, i, resource, amount)
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, i: usize, resource: &FluidResource, amount: u32) -> u32 {
        self.0.extract(host, tx, i, resource, amount)
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let key = r.item_key("mekanism:gauge_dropper");
    r.item_part(key, GaugeDropper);
    crate::chem_items::add(key, None, CAPACITY);
    r.item_capability(&mod_api::ITEM_FLUIDS, "mekanism:gauge_dropper", |_, place: &ItemPlace| {
        let id = mod_api::ComponentId::new(FLUID)?;
        Some(Box::new(DropperTank(mod_api::ItemComponentFluidTank::new(place.clone(), id, CAPACITY as u32), place.clone())) as Box<dyn ResourceHandler<FluidResource>>)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dropper_reads_what_it_holds() {
        assert_eq!(parse(&chemical_list("mekanism:oxygen", 1_000)), Some(("mekanism:oxygen".into(), 1_000)));
        assert_eq!(parse(&chemical_list("mekanism:oxygen", 0)), None, "empty");
        assert_eq!(CAPACITY, 16 * 1_000);
        // A chemical empties first, then a fluid; an empty one draws.
        assert_eq!(way(true, false), Move::EmptyChemical);
        assert_eq!(way(false, true), Move::EmptyFluid);
        assert_eq!(way(false, false), Move::Draw);
    }
}
