//! The fluid item slots of the chemical machines (`FluidInventorySlot` in
//! `TileEntityChemicalWasher`, `TileEntityElectrolyticSeparator` and
//! `TileEntityRotaryCondensentrator`; the pressurized reaction chamber's tile has none), and the
//! rotary condensentrator's chemical output slot. They come after every older slot, so a
//! machine saved before them keeps its items.

use crate::chem_engine::{ChemDef, Rotary};
use mod_api::{Host, ItemStack, ServerHost};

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

/// The fluids in a container through its fluid handler; none when it has no handler.
fn held_fluids(host: &mut dyn ServerHost, stack: &ItemStack) -> Option<Vec<String>> {
    let (held, _) = crate::mb_screen::with_item(host, stack, |h, _, cap| {
        let mut held = Vec::new();
        for i in 0..cap.size(h) {
            if cap.amount(h, i) > 0
                && let Some(key) = cap.resource(h, i).and_then(|r| r.fluid().key())
            {
                held.push(key.id(&*h));
            }
        }
        held
    })?;
    Some(held)
}

/// Whether any container still holds a fluid, by its handler for another mod's.
pub fn holds_any(host: &mut dyn ServerHost, stack: &ItemStack) -> bool {
    holds(&*host, stack).is_some() || is_other_container(&*host, stack) && held_fluids(host, stack).is_some_and(|f| !f.is_empty())
}

/// Whether another mod's container belongs in a fluid slot for automation: it holds a fluid
/// the machine `uses`, or nothing where an `empty` one may be filled (`canFill`,
/// `canRotaryInsert`).
pub fn other_fits(host: &mut dyn ServerHost, stack: &ItemStack, empty: bool, uses: impl Fn(&dyn Host, &str) -> bool) -> bool {
    if !is_other_container(&*host, stack) {
        return false;
    }
    let Some(held) = held_fluids(host, stack) else { return false };
    contents_fit(&held, empty, |f| uses(&*host, f))
}

fn contents_fit(held: &[String], empty: bool, uses: impl Fn(&str) -> bool) -> bool {
    if held.is_empty() { empty } else { held.iter().any(|f| uses(f)) }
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
        let held = |f: &str| vec![f.to_owned()];
        assert!(contents_fit(&held("minecraft:water"), false, water));
        assert!(!contents_fit(&held("minecraft:lava"), true, water));
        // Any of several tanks will do (`ResourceHandlerSlot.canFill`).
        assert!(contents_fit(&["minecraft:lava".into(), "minecraft:water".into()], false, water));
        // An empty one only where the slot fills items.
        assert!(contents_fit(&[], true, water) && !contents_fit(&[], false, water));
    }
}
