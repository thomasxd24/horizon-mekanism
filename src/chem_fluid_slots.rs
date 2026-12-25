//! The fluid item slots of the chemical machines (`FluidInventorySlot` in
//! `TileEntityChemicalWasher`, `TileEntityElectrolyticSeparator` and
//! `TileEntityRotaryCondensentrator`; the pressurized reaction chamber's tile has none), and the
//! rotary condensentrator's chemical output slot. They come after every older slot, so a
//! machine saved before them keeps its items.

use crate::chem_engine::{ChemDef, Rotary};
use crate::machine::Stack;
use crate::tanks::FluidTank;
use mod_api::{Host, ItemStack, PlayerRef, ServerHost};
use std::sync::Mutex;

/// Where a machine's fluid item slots are in its menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FluidSlots {
    /// The slot whose container fills the fluid tank (or, in the rotary condensentrator's
    /// condensentrating mode, takes from it).
    pub input: usize,
    /// Where a finished container goes; none on the separator, whose slot keeps it.
    pub output: Option<usize>,
    /// `gasOutputSlot` of the rotary condensentrator.
    pub chem_output: Option<usize>,
}

impl FluidSlots {
    pub fn count(&self) -> usize {
        1 + usize::from(self.output.is_some()) + usize::from(self.chem_output.is_some())
    }
}

/// The fluid slots of `def`, the first at `first` (after the chemical item slots).
pub fn fluid_slots(def: &ChemDef, first: usize) -> Option<FluidSlots> {
    match def.id {
        "mekanism:chemical_washer" => Some(FluidSlots { input: first, output: Some(first + 1), chem_output: None }),
        "mekanism:electrolytic_separator" => Some(FluidSlots { input: first, output: None, chem_output: None }),
        "mekanism:rotary_condensentrator" => Some(FluidSlots { input: first, output: Some(first + 1), chem_output: Some(first + 2) }),
        _ => None,
    }
}

/// Their places on the screen: input, output, chemical output (`getInitialInventory`).
pub fn positions(def: &ChemDef) -> [[f32; 2]; 3] {
    match def.id {
        "mekanism:chemical_washer" => [[-21.0, 71.0], [-21.0, 102.0], [0.0, 0.0]],
        "mekanism:electrolytic_separator" => [[26.0, 35.0], [0.0, 0.0], [0.0, 0.0]],
        _ => [[155.0, 25.0], [155.0, 56.0], [5.0, 56.0]],
    }
}

/// Whether the fluid slot fills its item from the tank: only the rotary condensentrator's while
/// it condensentrates. Else the item empties into the tank.
pub fn drains(def: &ChemDef, rotary: Rotary) -> bool {
    def.id == "mekanism:rotary_condensentrator" && rotary == Rotary::Condensentrate
}

/// Puts what a container became back (`InOutSlotResourceItemAccess.insert`): a lone container
/// that can go on stays in its slot, any other moves to the output if it fits there. Without an
/// output slot it stays, and a stack can't be used one by one. False when nothing may change.
fn settle(host: &dyn Host, items: &mut [Option<ItemStack>], input: usize, output: Option<usize>, after: ItemStack, goes_on: bool) -> bool {
    let alone = items[input].as_ref().is_some_and(|s| s.count() == 1);
    match output {
        Some(output) if !(alone && goes_on) => crate::mb_screen::advance(host, items, input, output, after),
        _ if alone => {
            items[input] = Some(after);
            true
        }
        _ => false,
    }
}

/// `fillTankFromSlot`: empties the container in `input` into a tank with `room(fluid)` left.
/// Answers the fluid and amount the tank gets.
pub fn empty_into_tank(
    host: &mut dyn ServerHost,
    items: &mut [Option<ItemStack>],
    input: usize,
    output: Option<usize>,
    room: impl Fn(&dyn Host, &str) -> u32,
) -> Option<(String, u32)> {
    let stack = items[input].clone()?;
    let (taken, after) = crate::mb_screen::with_item(host, &stack, |h, tx, cap| {
        for i in 0..cap.size(h) {
            if cap.amount(h, i) == 0 {
                continue;
            }
            let Some(resource) = cap.resource(h, i) else { continue };
            let Some(key) = resource.fluid().key() else { continue };
            let id = key.id(&*h);
            let want = room(&*h, &id);
            let took = if want == 0 { 0 } else { cap.extract(h, tx, i, &resource, want) };
            if took > 0 {
                return Some((id, took));
            }
        }
        None
    })?;
    let (taken, after) = (taken?, after?);
    let goes_on = crate::mb_screen::with_item(host, &after, |h, _, cap| (0..cap.size(h)).any(|i| cap.amount(h, i) > 0)).is_some_and(|(held, _)| held);
    settle(&*host, items, input, output, after, goes_on).then_some(taken)
}

/// Pours up to `amount` of `fluid` into one of `stack`: how much went and the item after.
fn pour(host: &mut dyn ServerHost, stack: &ItemStack, fluid: &str, amount: u32) -> Option<(u32, ItemStack)> {
    let key = host.fluid_key(fluid)?;
    let resource = mod_api::FluidResource::of(&mod_api::FluidStack::new(key, 1));
    let (went, after) = crate::mb_screen::with_item(host, stack, |h, tx, cap| cap.insert_any(h, tx, &resource, amount))?;
    (went > 0).then_some((went, after?))
}

/// `drainTankIntoSlot`: fills the container in `input` with up to `amount` of `fluid`. Answers
/// how much left the tank.
pub fn fill_from_tank(host: &mut dyn ServerHost, items: &mut [Option<ItemStack>], input: usize, output: Option<usize>, fluid: &str, amount: u32) -> u32 {
    let Some(stack) = items[input].clone().filter(|_| amount > 0) else { return 0 };
    let Some((moved, after)) = pour(host, &stack, fluid, amount) else { return 0 };
    let goes_on = pour(host, &after, fluid, i32::MAX as u32).is_some();
    if settle(&*host, items, input, output, after, goes_on) { moved } else { 0 }
}

/// The fluid a bucket or one of Mekanism's own containers holds, from the item alone.
///
/// Adapted: a menu slot's rule has no transaction to open an item's fluid handler in, so what
/// another mod's container holds is read by [`held_fluids`] where the server can.
pub fn holds(host: &dyn Host, stack: &ItemStack) -> Option<String> {
    if let Some(key) = host.bucket_fluid(stack.item()) {
        return Some(key.id(host));
    }
    let saved = match stack.components().and_then(|c| c.as_nbt().get(&crate::keep::COMPONENT.into()).cloned()) {
        Some(mod_api::Tag::Compound(c)) if crate::fluid_tank_item::tank_info(stack.item()).is_some() => crate::fluid_tank_item::saved_fluid(&c),
        _ => None,
    };
    saved.or_else(|| crate::dropper::fluid_held(stack)).map(|(id, _)| id)
}

/// Whether an item is a fluid container a slot rule knows ([`holds`]), full or empty.
pub fn is_container(host: &dyn Host, stack: &ItemStack) -> bool {
    holds(host, stack).is_some() || known_container(&stack.item().id(host))
}

fn known_container(id: &str) -> bool {
    matches!(id, "minecraft:bucket" | "mekanism:gauge_dropper") || id.strip_prefix("mekanism:").is_some_and(|n| n.ends_with("_fluid_tank"))
}

/// Whether an item is another mod's fluid container: it answers the item fluid capability
/// (`Capabilities.FLUID.item()`), and [`holds`] can't read it.
pub fn is_other_container(host: &dyn Host, stack: &ItemStack) -> bool {
    other_mods(&stack.item().id(host)) && holds(host, stack).is_none() && mod_api::ITEM_FLUIDS.covers(host, stack.item())
}

/// Whether an item id is another mod's (this mod's canteen and helmet answer the capability
/// too, but only for nutritional paste).
fn other_mods(id: &str) -> bool {
    !id.starts_with("minecraft:") && !id.starts_with("mekanism")
}

/// The fluids in a container, one entry a tank (none: empty), and whether each has room left.
#[derive(Clone, Debug, PartialEq)]
pub struct Held(pub Vec<(Option<String>, bool)>);

/// What a container holds through its fluid handler; none when it has no handler.
fn held_fluids(host: &mut dyn ServerHost, stack: &ItemStack) -> Option<Held> {
    let (held, _) = crate::mb_screen::with_item(host, stack, |h, _, cap| {
        let tank = |h: &mut dyn ServerHost, i: usize| {
            let amount = cap.amount(h, i);
            let resource = cap.resource(h, i).filter(|_| amount > 0)?;
            let room = amount < cap.capacity(h, i, &resource);
            Some((resource.fluid().key()?.id(&*h), room))
        };
        (0..cap.size(h)).map(|i| tank(h, i).map_or((None, true), |(id, room)| (Some(id), room))).collect()
    })?;
    Some(Held(held))
}

/// Whether a fluid slot may ask an item's handler: a container [`holds`] knows, or another
/// mod's. (This mod's canteen and helmet answer the capability only for nutritional paste.)
fn asks_handler(host: &dyn Host, stack: &ItemStack) -> bool {
    is_container(host, stack) || is_other_container(host, stack)
}

/// What the containers in the open menus of machines with a fluid slot hold, read through their
/// handlers each tick: a menu slot's rule gets no server to open one with. A dedicated server's
/// client has none of these and goes by the item; the server's answer corrects it.
static SEEN: Mutex<Vec<(ItemStack, Held)>> = Mutex::new(Vec::new());
const SEEN_MOST: usize = 256;

fn seen(stack: &ItemStack) -> Option<Held> {
    let one = stack.with_count(1);
    SEEN.lock().unwrap().iter().find(|(s, _)| *s == one).map(|(_, h)| h.clone())
}

/// Reads the containers `player` could click into the fluid slot of the machine whose menu is
/// open.
pub fn note_menu(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(menu) = player.container_menu(&*host) else { return };
    let Some(Some(kind)) = menu.kind(&*host) else { return };
    if !crate::chem_machines::CHEM_MACHINES.iter().any(|d| d.id == kind && fluid_slots(d, 0).is_some()) {
        return;
    }
    let mut stacks: Vec<ItemStack> = (0..menu.slot_count(&*host).unwrap_or(0)).filter_map(|i| menu.slot(&*host, i).flatten()).collect();
    stacks.extend(menu.carried(&*host).flatten());
    for stack in stacks {
        if !asks_handler(&*host, &stack) || seen(&stack).is_some() {
            continue;
        }
        let Some(held) = held_fluids(host, &stack) else { continue };
        let mut seen = SEEN.lock().unwrap();
        if seen.len() >= SEEN_MOST {
            seen.remove(0);
        }
        seen.push((stack.with_count(1), held));
    }
}

/// What a menu slot's rule knows of a container: its handler's answer where the server read it,
/// else what the item itself tells; none for another mod's container never read.
pub fn known(host: &dyn Host, stack: &ItemStack) -> Option<Held> {
    seen(stack).or_else(|| match holds(host, stack) {
        Some(id) => Some(Held(vec![(Some(id), host.bucket_fluid(stack.item()).is_none())])),
        None => is_container(host, stack).then(|| Held(vec![(None, true)])),
    })
}

/// Whether any container still holds a fluid, by its handler for another mod's.
pub fn holds_any(host: &mut dyn ServerHost, stack: &ItemStack) -> bool {
    holds(&*host, stack).is_some() || is_other_container(&*host, stack) && held_fluids(host, stack).is_some_and(|f| f.0.iter().any(|(id, _)| id.is_some()))
}

/// What a container holds, for automation (which has a server).
pub fn read(host: &mut dyn ServerHost, stack: &ItemStack) -> Option<Held> {
    if asks_handler(&*host, stack) { held_fluids(host, stack).or_else(|| known(&*host, stack)) } else { None }
}

/// Whether a container belongs in the fluid slot of a machine whose tank is `tank` now
/// (`ResourceHandlerSlot.canFill`, `canDrain`). It empties into the tank: one of its fluids is
/// one the machine `uses` and the tank holds that or nothing. It is filled (`drains`): it has
/// room for what the tank holds, or any room while the tank is empty.
pub fn fits(held: &Held, tank: &FluidTank, drains: bool, uses: impl Fn(&str) -> bool) -> bool {
    let in_tank = tank.fluid.as_deref().filter(|_| tank.amount > 0);
    if drains {
        return held.0.iter().any(|(id, room)| *room && (id.is_none() || in_tank.is_none() || id.as_deref() == in_tank));
    }
    held.0.iter().filter_map(|(id, _)| id.as_deref()).any(|id| uses(id) && in_tank.is_none_or(|t| t == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chem_machines::CHEM_MACHINES;

    fn def(name: &str) -> &'static ChemDef {
        CHEM_MACHINES.iter().find(|d| d.id.ends_with(name)).unwrap()
    }

    #[test]
    fn fluid_slots_follow_mekanisms_tiles() {
        let slots = |name: &str| fluid_slots(def(name), 4).map(|f| (f.input, f.output, f.chem_output, f.count()));
        assert_eq!(slots("chemical_washer"), Some((4, Some(5), None, 2)));
        assert_eq!(slots("electrolytic_separator"), Some((4, None, None, 1)));
        assert_eq!(slots("rotary_condensentrator"), Some((4, Some(5), Some(6), 3)));
        assert_eq!(slots("pressurized_reaction_chamber"), None);
    }

    #[test]
    fn only_the_condensentrating_mode_fills_items() {
        assert!(drains(def("rotary_condensentrator"), Rotary::Condensentrate));
        assert!(!drains(def("rotary_condensentrator"), Rotary::Decondensentrate));
        assert!(!drains(def("chemical_washer"), Rotary::Condensentrate));
    }

    #[test]
    fn containers_by_id() {
        assert!(known_container("minecraft:bucket") && known_container("mekanism:basic_fluid_tank"));
        assert!(!known_container("minecraft:stone") && !known_container("mekanism:basic_chemical_tank"));
        assert!(other_mods("othermod:canister") && !other_mods("mekanism:canteen") && !other_mods("minecraft:milk_bucket"));
    }

    #[test]
    fn another_mods_container_goes_by_its_contents() {
        let water = |f: &str| f == "minecraft:water";
        let held = |f: &[&str], room| Held(f.iter().map(|f| (Some(f.to_string()), room)).collect());
        let empty = Held(vec![(None, true)]);
        let tank = |fluid: Option<&str>| FluidTank { fluid: fluid.map(Into::into), amount: 1_000, capacity: 24_000 };
        let none = FluidTank::new(24_000);
        assert!(fits(&held(&["minecraft:water"], false), &none, false, water));
        assert!(!fits(&held(&["minecraft:lava"], false), &none, false, water));
        // Any of several tanks will do (`ResourceHandlerSlot.canFill`).
        assert!(fits(&held(&["minecraft:lava", "minecraft:water"], false), &none, false, water));
        // Not into a tank of something else.
        assert!(fits(&held(&["minecraft:water"], false), &tank(Some("minecraft:water")), false, water));
        assert!(!fits(&held(&["minecraft:water"], false), &tank(Some("mekanism:steam")), false, water));
        assert!(!fits(&empty, &none, false, water));
        // Filled from the tank (`canDrain`): any with room, of the tank's fluid if it has one.
        assert!(fits(&empty, &none, true, water) && fits(&empty, &tank(Some("mekanism:steam")), true, water));
        assert!(!fits(&held(&["minecraft:water"], false), &none, true, water));
        assert!(fits(&held(&["minecraft:water"], true), &tank(Some("minecraft:water")), true, water));
        assert!(!fits(&held(&["minecraft:lava"], true), &tank(Some("minecraft:water")), true, water));
    }
}
