//! The chemical and fluid machines' rules, free of the game: what each machine is, how many
//! operations its inputs and outputs allow, and what an operation takes and gives.

use crate::chem_recipe::ChemRecipe;
use crate::chemical::ChemicalTank;
use crate::energy::{self, Upgrades};
use crate::machine::{self, Stack};
use crate::tanks::FluidTank;

/// What runs the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    /// Joules from its buffer.
    Electric,
    /// Sunlight (the solar neutron activator): no energy, needs open sky and day.
    Sun,
}

/// How a machine's operations are timed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timing {
    /// One operation takes this many ticks (shortened by speed upgrades), or the recipe's own
    /// `duration` when it has one.
    Ticks(u32),
    /// Operations happen every tick: one, doubled by each speed upgrade.
    PerTick,
}

/// Where things go in a machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub item_in: Option<usize>,
    pub item_out: Option<usize>,
    pub energy: Option<usize>,
    pub upgrades: [usize; 2],
    pub slots: usize,
    /// Chemical tank capacities, in mB.
    pub chems: &'static [u64],
    /// Input chemical tanks (left, right).
    pub chem_in: &'static [usize],
    /// Output chemical tanks (left, right).
    pub chem_out: &'static [usize],
    /// Fluid tank capacities, in mB.
    pub fluids: &'static [u32],
    pub fluid_in: Option<usize>,
    pub fluid_out: Option<usize>,
}

/// One of Mekanism's chemical or fluid machines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChemDef {
    /// Block id, with its namespace.
    pub id: &'static str,
    pub recipe_types: &'static [&'static str],
    /// Joules per tick at base.
    pub base_usage: u32,
    pub timing: Timing,
    pub power: Power,
    pub layout: Layout,
}

/// The tanks and slots of one machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Inv<S> {
    pub items: Vec<Option<S>>,
    pub chems: Vec<ChemicalTank>,
    pub fluids: Vec<FluidTank>,
}

/// What the rules ask of the game about items and fluids.
pub trait World<I, S> {
    fn item_matches(&self, ingredient: &I, stack: &S) -> bool;
    fn max_stack(&self, stack: &S) -> u32;
    fn fluid_in_tag(&self, fluid: &str, tag: &str) -> bool;
}

/// The most operations of one per-tick machine in a tick: one, doubled by each speed upgrade
/// (the wiki's chemical infuser and electrolytic separator: 256 a tick with eight).
pub fn per_tick_limit(upgrades: &Upgrades) -> u32 {
    1u32 << upgrades.speed.min(energy::MAX_UPGRADES)
}

fn tank_room_for(tank: &ChemicalTank, id: &str) -> u64 {
    if tank.amount > 0 && tank.chemical.as_deref() != Some(id) {
        0
    } else {
        tank.room()
    }
}

fn fluid_room_for(tank: &FluidTank, id: &str) -> u64 {
    if tank.amount > 0 && tank.fluid.as_deref() != Some(id) {
        0
    } else {
        u64::from(tank.room())
    }
}

/// How many times `amount` fits in `have`.
fn times(have: u64, amount: u64) -> u64 {
    have.checked_div(amount).unwrap_or(u64::MAX)
}

fn held(tank: Option<&ChemicalTank>, ing: &crate::chemical::SizedChemical) -> u64 {
    match tank {
        Some(t) if t.holds(&ing.ingredient) => t.amount,
        _ => 0,
    }
}

fn fluid_held<I, S>(tank: Option<&FluidTank>, ing: &crate::chem_recipe::SizedFluid, world: &dyn World<I, S>) -> u64 {
    match tank {
        Some(t) if t.amount > 0 => match &t.fluid {
            Some(f) if ing.ingredient.test(f, &|f, tag| world.fluid_in_tag(f, tag)) => u64::from(t.amount),
            _ => 0,
        },
        _ => 0,
    }
}

/// The rotary condensentrator's direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotary {
    /// Chemical in, fluid out.
    Condensentrate,
    /// Fluid in, chemical out.
    Decondensentrate,
}

/// How many operations of `recipe` the machine's inputs and output room allow, up to `limit`.
/// For a timed recipe with per-tick chemical use, the chemical is checked by the tick.
pub fn possible<I, S: Stack, O: Clone + Into<S>>(
    def: &ChemDef,
    recipe: &ChemRecipe<I, O>,
    inv: &Inv<S>,
    world: &dyn World<I, S>,
    rotary: Rotary,
    limit: u64,
) -> u64 {
    let l = &def.layout;
    let item_in = l.item_in.and_then(|i| inv.items.get(i)).and_then(Option::as_ref);
    let chem = |k: usize| l.chem_in.get(k).and_then(|&i| inv.chems.get(i));
    let out = |k: usize| l.chem_out.get(k).and_then(|&i| inv.chems.get(i));
    let fluid_in = l.fluid_in.and_then(|i| inv.fluids.get(i));
    let items_for = |ing: &I, count: u32| -> u64 {
        match item_in {
            Some(s) if world.item_matches(ing, s) => u64::from(s.count() / count.max(1)),
            _ => 0,
        }
    };
    let item_room = |o: &O| -> u64 {
        let stack: S = o.clone().into();
        let slot = l.item_out.and_then(|i| inv.items.get(i)).cloned().flatten();
        let max = world.max_stack(&stack);
        let per = u64::from(stack.count().max(1));
        match slot {
            None => u64::from(max) / per,
            Some(h) if h.stacks_with(&stack) => u64::from(max.saturating_sub(h.count())) / per,
            Some(_) => 0,
        }
    };
    let chem_room = |k: usize, id: &str, amount: u64| out(k).map_or(0, |t| times(tank_room_for(t, id), amount));
    let n = match recipe {
        ChemRecipe::ItemToChemical { input, output } => {
            items_for(&input.ingredient, input.count).min(chem_room(0, &output.id, output.amount))
        }
        ChemRecipe::ItemChemicalToChemical { item, chemical, per_tick, output } => {
            let c = if *per_tick { u64::from(chem(0).is_some_and(|t| t.holds(&chemical.ingredient))) } else { times(held(chem(0), chemical), chemical.amount) };
            items_for(&item.ingredient, item.count).min(c).min(chem_room(0, &output.id, output.amount))
        }
        ChemRecipe::FluidChemicalToChemical { fluid, chemical, output } => times(fluid_held(fluid_in, fluid, world), u64::from(fluid.amount))
            .min(times(held(chem(0), chemical), chemical.amount))
            .min(chem_room(0, &output.id, output.amount)),
        ChemRecipe::ChemicalToItem { input, output } => times(held(chem(0), input), input.amount).min(item_room(output)),
        ChemRecipe::ChemicalsToChemical { left, right, output } => times(held(chem(0), left), left.amount)
            .min(times(held(chem(1), right), right.amount))
            .min(chem_room(0, &output.id, output.amount)),
        ChemRecipe::FluidToChemicals { input, left, right, .. } => times(fluid_held(fluid_in, input, world), u64::from(input.amount))
            .min(chem_room(0, &left.id, left.amount))
            .min(chem_room(1, &right.id, right.amount)),
        ChemRecipe::Rotary { fluid_in: f_in, chemical_in, fluid_out, chemical_out } => match rotary {
            Rotary::Condensentrate => match (chemical_in, fluid_out) {
                (Some(c), Some(f)) => {
                    let room = l.fluid_out.and_then(|i| inv.fluids.get(i)).map_or(0, |t| times(fluid_room_for(t, &f.id), u64::from(f.amount)));
                    times(held(chem(0), c), c.amount).min(room)
                }
                _ => 0,
            },
            Rotary::Decondensentrate => match (f_in, chemical_out) {
                (Some(f), Some(c)) => times(fluid_held(fluid_in, f, world), u64::from(f.amount)).min(chem_room(0, &c.id, c.amount)),
                _ => 0,
            },
        },
        ChemRecipe::ChemicalToChemical { input, output } => times(held(chem(0), input), input.amount).min(chem_room(0, &output.id, output.amount)),
        ChemRecipe::Reaction { item, fluid, chemical, item_out, chemical_out, .. } => {
            let mut n = items_for(&item.ingredient, item.count)
                .min(times(fluid_held(fluid_in, fluid, world), u64::from(fluid.amount)))
                .min(times(held(chem(0), chemical), chemical.amount));
            if let Some(o) = item_out {
                n = n.min(item_room(o));
            }
            if let Some(c) = chemical_out {
                n = n.min(chem_room(0, &c.id, c.amount));
            }
            n
        }
        ChemRecipe::ItemChemicalToItem { item, chemical, per_tick, output, .. } => {
            let c = if *per_tick { u64::from(chem(0).is_some_and(|t| t.holds(&chemical.ingredient))) } else { times(held(chem(0), chemical), chemical.amount) };
            items_for(&item.ingredient, item.count).min(c).min(item_room(output))
        }
    };
    n.min(limit)
}

/// Bits of [`issues`]: `NOT_ENOUGH_INPUT` for tank `k` (chemical tanks, then fluid tanks) is bit
/// `k`, for the item input bit 3; `NOT_ENOUGH_OUTPUT_SPACE` the same from bit 4.
pub const ISSUE_ITEM: usize = 3;
pub const ISSUE_FULL: usize = 4;
/// `NOT_ENOUGH_ENERGY`.
pub const ISSUE_ENERGY: i32 = 1 << 8;
/// `INPUT_DOESNT_PRODUCE_OUTPUT`: an output holds something else and isn't full.
pub const ISSUE_MISMATCH: i32 = 1 << 9;
/// `NOT_ENOUGH_ENERGY_REDUCED_RATE`.
pub const ISSUE_REDUCED: i32 = 1 << 10;

/// Why no recipe runs (`CachedRecipe`'s errors): the recipe whose inputs are all there in kind
/// says which of them are too few, or else which outputs have no room. No such recipe, no errors.
pub fn issues<'a, I: 'a, S: Stack, O: Clone + Into<S> + 'a>(
    def: &ChemDef,
    recipes: impl Iterator<Item = &'a ChemRecipe<I, O>>,
    inv: &Inv<S>,
    world: &dyn World<I, S>,
    rotary: Rotary,
) -> i32 {
    let l = &def.layout;
    let n = l.chems.len();
    let is_rotary = l.fluid_in.is_some() && l.fluid_in == l.fluid_out;
    let (gas_in, gas_out) = if is_rotary { (rotary == Rotary::Condensentrate, rotary == Rotary::Decondensentrate) } else { (true, true) };
    let inputs: Vec<usize> = l.chem_in.iter().copied().filter(|_| gas_in).chain(l.fluid_in.filter(|_| !is_rotary || gas_out).map(|i| n + i)).collect();
    let outputs: Vec<usize> = l.chem_out.iter().copied().filter(|_| gas_out).chain(l.fluid_out.filter(|_| !is_rotary || gas_in).map(|i| n + i)).collect();
    // The machine with plenty of what each input holds and its outputs empty.
    let mut ideal = Inv { items: inv.items.clone(), chems: inv.chems.clone(), fluids: inv.fluids.clone() };
    for (tanks, plenty) in [(&inputs, true), (&outputs, false)] {
        for &k in tanks {
            if k < n {
                let t = &mut ideal.chems[k];
                t.amount = if plenty && t.amount > 0 { 1 << 40 } else { 0 };
            } else {
                let t = &mut ideal.fluids[k - n];
                t.amount = if plenty && t.amount > 0 { 1 << 30 } else { 0 };
            }
        }
    }
    if let Some(i) = l.item_in {
        ideal.items[i] = inv.items[i].as_ref().map(|s| s.with_count(1 << 20));
    }
    if let Some(i) = l.item_out {
        ideal.items[i] = None;
    }
    let works = |r: &ChemRecipe<I, O>, inv: &Inv<S>| possible(def, r, inv, world, rotary, 1) > 0;
    let Some(recipe) = recipes.into_iter().find(|r| works(r, &ideal)) else { return 0 };
    // Whether the recipe fails with only this part as it really is.
    let fails = |tank: Option<usize>, item: Option<usize>| {
        let mut one = ideal.clone();
        match tank {
            Some(k) if k < n => one.chems[k] = inv.chems[k].clone(),
            Some(k) => one.fluids[k - n] = inv.fluids[k - n].clone(),
            None => {}
        }
        if let Some(i) = item {
            one.items[i] = inv.items[i].clone();
        }
        !works(recipe, &one)
    };
    let side = |tanks: &[usize], item: Option<usize>, shift: usize| {
        let bits: i32 = tanks.iter().filter(|&&k| fails(Some(k), None)).map(|&k| 1 << (shift + k)).sum();
        bits | if item.is_some() && fails(None, item) { 1 << (shift + ISSUE_ITEM) } else { 0 }
    };
    let short = side(&inputs, l.item_in, 0);
    if short != 0 {
        return short;
    }
    // `OutputHelper.calculateOperationsCanSupport`: nothing at all goes into an output that isn't
    // full when it holds something else, which one unit of its contents already shows.
    let mut other = 0;
    for &k in &outputs {
        let mut one = ideal.clone();
        let full = if k < n {
            one.chems[k] = inv.chems[k].clone();
            one.chems[k].amount = one.chems[k].amount.min(1);
            inv.chems[k].room() == 0
        } else {
            one.fluids[k - n] = inv.fluids[k - n].clone();
            one.fluids[k - n].amount = one.fluids[k - n].amount.min(1);
            inv.fluids[k - n].room() == 0
        };
        if !full && !works(recipe, &one) {
            other |= 1 << (ISSUE_FULL + k);
        }
    }
    if let Some((i, held)) = l.item_out.and_then(|i| Some((i, inv.items[i].as_ref()?))) {
        let mut one = ideal.clone();
        one.items[i] = Some(held.with_count(1));
        if held.count() < world.max_stack(held) && !works(recipe, &one) {
            other |= 1 << (ISSUE_FULL + ISSUE_ITEM);
        }
    }
    let full = side(&outputs, l.item_out, ISSUE_FULL) & !other;
    full | if other != 0 { ISSUE_MISMATCH } else { 0 }
}

/// The first of `recipes` whose inputs are all there (`CachedRecipe.isInputValid`), room for its
/// outputs or not: the one a machine keeps cached.
pub fn cached<'a, I: 'a, S: Stack, O: Clone + Into<S> + 'a>(
    def: &ChemDef,
    mut recipes: impl Iterator<Item = &'a ChemRecipe<I, O>>,
    inv: &Inv<S>,
    world: &dyn World<I, S>,
    rotary: Rotary,
) -> Option<&'a ChemRecipe<I, O>> {
    let l = &def.layout;
    let mut empty = Inv { items: inv.items.clone(), chems: inv.chems.clone(), fluids: inv.fluids.clone() };
    l.chem_out.iter().for_each(|&i| empty.chems[i].amount = 0);
    if let Some(i) = l.item_out {
        empty.items[i] = None;
    }
    recipes.find(|r| possible(def, r, &empty, world, rotary, 1) > 0)
}

/// `ElectrolysisRecipe.isHydrogenElectrolysis`: upgrades leave such a separation's price an
/// operation alone (`ElectroSeparatorEnergyContainer`).
pub fn makes_hydrogen<I, O>(recipe: &ChemRecipe<I, O>) -> bool {
    matches!(recipe, ChemRecipe::FluidToChemicals { left, right, .. } if [left, right].iter().any(|c| c.id == "mekanism:hydrogen"))
}

/// What a per-tick machine's tick runs of the `ops` operations its tanks allow, at `per_tick`
/// joules for each: the operations, their joules and the energy issue. In Mekanism 26.4 every
/// exponential machine pays for each (`consumeEnergyPerOperation`: `!hasVariableEnergyUsage`,
/// and the separator's hydrogen recipes); only the separator's other recipes pay for the whole
/// tick (`per_operation` false). With a buffer of four ticks that is four operations a tick at
/// most from three speed upgrades on.
pub fn energy_limited(ops: u64, energy: i64, per_tick: i64, per_operation: bool) -> (u64, i64, i32) {
    if ops == 0 || per_tick <= 0 {
        return (ops, 0, 0);
    }
    if energy < per_tick {
        return (0, 0, ISSUE_ENERGY);
    }
    if !per_operation {
        return (ops, per_tick, 0);
    }
    let paid = (energy / per_tick) as u64;
    let run = ops.min(paid);
    (run, per_tick * run as i64, if paid < ops { ISSUE_REDUCED } else { 0 })
}

fn take_chem(tank: Option<&mut ChemicalTank>, amount: u64) {
    if let Some(t) = tank {
        t.extract(amount, false);
    }
}

fn put_chem(tank: Option<&mut ChemicalTank>, id: &str, amount: u64) {
    if let Some(t) = tank {
        t.insert(id, amount, false);
    }
}

/// Applies `ops` operations: takes the inputs, gives the outputs. Per-tick chemical use is the
/// tick's job, so a per-tick recipe's chemical isn't taken here.
pub fn apply<I, S: Stack, O: Clone + Into<S>>(def: &ChemDef, recipe: &ChemRecipe<I, O>, inv: &mut Inv<S>, rotary: Rotary, ops: u64) {
    if ops == 0 {
        return;
    }
    let l = def.layout;
    let n32 = ops.min(u64::from(u32::MAX)) as u32;
    let take_item = |inv: &mut Inv<S>, count: u32| {
        if let Some(i) = l.item_in {
            machine::take(&mut inv.items[i], count * n32);
        }
    };
    let give_item = |inv: &mut Inv<S>, o: &O| {
        if let Some(i) = l.item_out {
            let stack: S = o.clone().into();
            let stack = stack.with_count(stack.count() * n32);
            machine::put(&mut inv.items[i], &stack);
        }
    };
    let cin = |k: usize| l.chem_in.get(k).copied();
    let cout = |k: usize| l.chem_out.get(k).copied();
    match recipe {
        ChemRecipe::ItemToChemical { input, output } => {
            take_item(inv, input.count);
            put_chem(cout(0).map(|i| &mut inv.chems[i]), &output.id, output.amount * ops);
        }
        ChemRecipe::ItemChemicalToChemical { item, chemical, per_tick, output } => {
            take_item(inv, item.count);
            if !per_tick {
                take_chem(cin(0).map(|i| &mut inv.chems[i]), chemical.amount * ops);
            }
            put_chem(cout(0).map(|i| &mut inv.chems[i]), &output.id, output.amount * ops);
        }
        ChemRecipe::FluidChemicalToChemical { fluid, chemical, output } => {
            if let Some(i) = l.fluid_in {
                inv.fluids[i].extract((u64::from(fluid.amount) * ops) as u32);
            }
            take_chem(cin(0).map(|i| &mut inv.chems[i]), chemical.amount * ops);
            put_chem(cout(0).map(|i| &mut inv.chems[i]), &output.id, output.amount * ops);
        }
        ChemRecipe::ChemicalToItem { input, output } => {
            take_chem(cin(0).map(|i| &mut inv.chems[i]), input.amount * ops);
            give_item(inv, output);
        }
        ChemRecipe::ChemicalsToChemical { left, right, output } => {
            take_chem(cin(0).map(|i| &mut inv.chems[i]), left.amount * ops);
            take_chem(cin(1).map(|i| &mut inv.chems[i]), right.amount * ops);
            put_chem(cout(0).map(|i| &mut inv.chems[i]), &output.id, output.amount * ops);
        }
        ChemRecipe::FluidToChemicals { input, left, right, .. } => {
            if let Some(i) = l.fluid_in {
                inv.fluids[i].extract((u64::from(input.amount) * ops) as u32);
            }
            put_chem(cout(0).map(|i| &mut inv.chems[i]), &left.id, left.amount * ops);
            put_chem(cout(1).map(|i| &mut inv.chems[i]), &right.id, right.amount * ops);
        }
        ChemRecipe::Rotary { fluid_in, chemical_in, fluid_out, chemical_out } => match rotary {
            Rotary::Condensentrate => {
                if let (Some(c), Some(f)) = (chemical_in, fluid_out) {
                    take_chem(cin(0).map(|i| &mut inv.chems[i]), c.amount * ops);
                    if let Some(i) = l.fluid_out {
                        inv.fluids[i].insert(&f.id, (u64::from(f.amount) * ops) as u32, false);
                    }
                }
            }
            Rotary::Decondensentrate => {
                if let (Some(f), Some(c)) = (fluid_in, chemical_out) {
                    if let Some(i) = l.fluid_in {
                        inv.fluids[i].extract((u64::from(f.amount) * ops) as u32);
                    }
                    put_chem(cout(0).map(|i| &mut inv.chems[i]), &c.id, c.amount * ops);
                }
            }
        },
        ChemRecipe::ChemicalToChemical { input, output } => {
            take_chem(cin(0).map(|i| &mut inv.chems[i]), input.amount * ops);
            put_chem(cout(0).map(|i| &mut inv.chems[i]), &output.id, output.amount * ops);
        }
        ChemRecipe::Reaction { item, fluid, chemical, item_out, chemical_out, .. } => {
            take_item(inv, item.count);
            if let Some(i) = l.fluid_in {
                inv.fluids[i].extract((u64::from(fluid.amount) * ops) as u32);
            }
            take_chem(cin(0).map(|i| &mut inv.chems[i]), chemical.amount * ops);
            if let Some(o) = item_out {
                give_item(inv, o);
            }
            if let Some(c) = chemical_out {
                put_chem(cout(0).map(|i| &mut inv.chems[i]), &c.id, c.amount * ops);
            }
        }
        ChemRecipe::ItemChemicalToItem { item, chemical, per_tick, output, .. } => {
            take_item(inv, item.count);
            if !per_tick {
                take_chem(cin(0).map(|i| &mut inv.chems[i]), chemical.amount * ops);
            }
            give_item(inv, output);
        }
    }
}

/// The ticks one operation of `recipe` takes on `def`, before speed upgrades: the recipe's
/// `duration` when it has one, else the machine's.
pub fn base_ticks<I, O>(def: &ChemDef, recipe: &ChemRecipe<I, O>) -> Option<u32> {
    let own = match def.timing {
        Timing::Ticks(t) => Some(t),
        Timing::PerTick => None,
    };
    match recipe {
        ChemRecipe::Reaction { duration, .. } => Some(*duration),
        ChemRecipe::ItemChemicalToItem { duration: Some(d), .. } => Some(*d),
        _ => own,
    }
}

impl ChemDef {
    /// The machine's `UsageConfig` option (`base_usage` is its default).
    pub fn usage(&self) -> u32 {
        crate::config::machine_usage(self.id, self.base_usage)
    }
}

/// Joules a running tick costs for `recipe`: the machine's upgraded usage, plus a reaction's
/// own `energy_required` each tick, times a separation's `energy_multiplier`.
pub fn energy_per_tick<I, O>(def: &ChemDef, recipe: &ChemRecipe<I, O>, upgrades: &Upgrades) -> i64 {
    if def.power == Power::Sun {
        return 0;
    }
    let base = recipe_usage(def, recipe);
    if makes_hydrogen(recipe) { i64::from(base) } else { energy::block_energy_per_tick(def.id, base, upgrades) }
}

/// The joules a tick of `recipe` costs before upgrades (`BASE_ENERGY_CALCULATOR`): the machine's,
/// plus a reaction's own `energy_required`, times a separation's `energy_multiplier`.
pub fn recipe_usage<I, O>(def: &ChemDef, recipe: &ChemRecipe<I, O>) -> u32 {
    let base = def.usage();
    match recipe {
        ChemRecipe::Reaction { energy_required, .. } => base.saturating_add(u32::try_from(*energy_required).unwrap_or(u32::MAX)),
        ChemRecipe::FluidToChemicals { energy_multiplier, .. } => (f64::from(base) * energy_multiplier).ceil() as u32,
        _ => base,
    }
}

/// A timed recipe that uses its chemical every tick (dissolution, some painting): the
/// chemical this tick takes.
pub fn per_tick_chemical<I, O>(recipe: &ChemRecipe<I, O>) -> Option<&crate::chemical::SizedChemical> {
    match recipe {
        ChemRecipe::ItemChemicalToChemical { chemical, per_tick: true, .. } | ChemRecipe::ItemChemicalToItem { chemical, per_tick: true, .. } => Some(chemical),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chem_recipe::{FluidIngredient, SizedFluid};
    use crate::chemical::{ChemicalIngredient, ChemicalStack, SizedChemical};
    use crate::recipe::Sized;

    #[derive(Clone, Debug, PartialEq)]
    struct S(&'static str, u32);
    impl Stack for S {
        fn count(&self) -> u32 {
            self.1
        }
        fn with_count(&self, count: u32) -> Self {
            S(self.0, count)
        }
        fn stacks_with(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    struct W;
    impl World<&'static str, S> for W {
        fn item_matches(&self, ingredient: &&'static str, stack: &S) -> bool {
            *ingredient == stack.0
        }
        fn max_stack(&self, _: &S) -> u32 {
            64
        }
        fn fluid_in_tag(&self, fluid: &str, tag: &str) -> bool {
            tag == "minecraft:water" && fluid == "minecraft:water"
        }
    }

    fn sized(id: &str, amount: u64) -> SizedChemical {
        SizedChemical { ingredient: ChemicalIngredient::Id(id.into()), amount }
    }
    fn stack(id: &str, amount: u64) -> ChemicalStack {
        ChemicalStack { id: id.into(), amount }
    }

    const WASHER: ChemDef = ChemDef {
        id: "mekanism:chemical_washer",
        recipe_types: &["mekanism:washing"],
        base_usage: 200,
        timing: Timing::PerTick,
        power: Power::Electric,
        layout: Layout { item_in: None, item_out: None, energy: Some(0), upgrades: [1, 2], slots: 3, chems: &[100, 100], chem_in: &[0], chem_out: &[1], fluids: &[1000], fluid_in: Some(0), fluid_out: None },
    };

    fn inv(slots: usize, chems: &[u64], fluids: &[u32]) -> Inv<S> {
        Inv { items: vec![None; slots], chems: chems.iter().map(|&c| ChemicalTank::new(c)).collect(), fluids: fluids.iter().map(|&c| FluidTank::new(c)).collect() }
    }

    #[test]
    fn washing_is_limited_by_each_input_and_the_output_room() {
        let wash: ChemRecipe<&str, S> = ChemRecipe::FluidChemicalToChemical {
            fluid: SizedFluid { ingredient: FluidIngredient::Tag("minecraft:water".into()), amount: 5 },
            chemical: sized("mekanism:dirty_iron", 1),
            output: stack("mekanism:clean_iron", 1),
        };
        let mut i = inv(3, &[100, 100], &[1000]);
        i.fluids[0].insert("minecraft:water", 20, false);
        i.chems[0].insert("mekanism:dirty_iron", 10, false);
        // 20 water / 5 = 4 operations.
        assert_eq!(possible(&WASHER, &wash, &i, &W, Rotary::Condensentrate, 256), 4);
        assert_eq!(possible(&WASHER, &wash, &i, &W, Rotary::Condensentrate, 2), 2);
        apply(&WASHER, &wash, &mut i, Rotary::Condensentrate, 4);
        assert_eq!((i.fluids[0].amount, i.chems[0].amount, i.chems[1].amount), (0, 6, 4));
        // Lava doesn't wash.
        i.fluids[0].insert("minecraft:lava", 100, false);
        assert_eq!(possible(&WASHER, &wash, &i, &W, Rotary::Condensentrate, 256), 0);
        // A full output stops it.
        let mut i = inv(3, &[100, 3], &[1000]);
        i.fluids[0].insert("minecraft:water", 100, false);
        i.chems[0].insert("mekanism:dirty_iron", 10, false);
        i.chems[1].insert("mekanism:oxygen", 1, false);
        assert_eq!(possible(&WASHER, &wash, &i, &W, Rotary::Condensentrate, 256), 0);
        let issues = |i: &Inv<S>| issues(&WASHER, [&wash].into_iter(), i, &W, Rotary::Condensentrate);
        // The issues it shows: the output (tank 1) holds something else, or has no room when
        // full, of whatever it is.
        assert_eq!(issues(&i), ISSUE_MISMATCH);
        i.chems[1].amount = 3;
        assert_eq!(issues(&i), 1 << (ISSUE_FULL + 1));
        i.chems[1].chemical = Some("mekanism:clean_iron".into());
        assert_eq!(issues(&i), 1 << (ISSUE_FULL + 1));
        // Too little water (the fluid gauge, after the two chemical tanks) comes first.
        i.fluids[0].amount = 3;
        assert_eq!(issues(&i), 1 << 2);
        // Without any water, or with the wrong fluid, there is no recipe to complain about.
        i.fluids[0].amount = 0;
        assert_eq!(issues(&i), 0);
        i.fluids[0].insert("minecraft:lava", 100, false);
        assert_eq!(issues(&i), 0);
    }

    const CRYSTALLIZER: ChemDef = ChemDef {
        id: "mekanism:chemical_crystallizer",
        recipe_types: &["mekanism:crystallizing"],
        base_usage: 400,
        timing: Timing::Ticks(200),
        power: Power::Electric,
        layout: Layout { item_in: None, item_out: Some(0), energy: Some(1), upgrades: [2, 3], slots: 4, chems: &[10_000], chem_in: &[0], chem_out: &[], fluids: &[], fluid_in: None, fluid_out: None },
    };

    #[test]
    fn crystallizing_fills_the_item_output_to_its_stack_size() {
        let r: ChemRecipe<&str, S> = ChemRecipe::ChemicalToItem { input: sized("mekanism:clean_iron", 200), output: S("crystal_iron", 1) };
        let mut i = inv(4, &[10_000], &[]);
        i.chems[0].insert("mekanism:clean_iron", 1000, false);
        assert_eq!(possible(&CRYSTALLIZER, &r, &i, &W, Rotary::Condensentrate, 1), 1);
        apply(&CRYSTALLIZER, &r, &mut i, Rotary::Condensentrate, 1);
        assert_eq!(i.items[0], Some(S("crystal_iron", 1)));
        assert_eq!(i.chems[0].amount, 800);
        i.items[0] = Some(S("crystal_iron", 64));
        assert_eq!(possible(&CRYSTALLIZER, &r, &i, &W, Rotary::Condensentrate, 1), 0);
        i.items[0] = Some(S("dirt", 1));
        assert_eq!(possible(&CRYSTALLIZER, &r, &i, &W, Rotary::Condensentrate, 1), 0);
    }

    const SEPARATOR: ChemDef = ChemDef {
        id: "mekanism:electrolytic_separator",
        recipe_types: &["mekanism:separating"],
        base_usage: 400,
        timing: Timing::PerTick,
        power: Power::Electric,
        layout: Layout { item_in: None, item_out: None, energy: Some(0), upgrades: [1, 2], slots: 3, chems: &[100, 100], chem_in: &[], chem_out: &[0, 1], fluids: &[1000], fluid_in: Some(0), fluid_out: None },
    };

    #[test]
    fn separating_fills_both_outputs_and_costs_its_multiplier() {
        let r: ChemRecipe<&str, S> = ChemRecipe::FluidToChemicals {
            input: SizedFluid { ingredient: FluidIngredient::Id("minecraft:water".into()), amount: 2 },
            left: stack("mekanism:hydrogen", 2),
            right: stack("mekanism:oxygen", 1),
            energy_multiplier: 2.0,
        };
        let mut i = inv(3, &[100, 100], &[1000]);
        i.fluids[0].insert("minecraft:water", 1000, false);
        // The hydrogen tank allows 50 operations, the water 500.
        assert_eq!(possible(&SEPARATOR, &r, &i, &W, Rotary::Condensentrate, 256), 50);
        apply(&SEPARATOR, &r, &mut i, Rotary::Condensentrate, 50);
        assert_eq!((i.chems[0].amount, i.chems[1].amount, i.fluids[0].amount), (100, 50, 900));
        assert_eq!(energy_per_tick(&SEPARATOR, &r, &Upgrades::default()), 800);
        // Making hydrogen, speed upgrades add operations, not joules for each.
        assert!(makes_hydrogen(&r));
        assert_eq!(energy_per_tick(&SEPARATOR, &r, &Upgrades { speed: 8, ..Default::default() }), 800);
    }

    #[test]
    fn exponential_machines_pay_again_for_each_speed_upgrade() {
        let wash: ChemRecipe<&str, S> = ChemRecipe::FluidChemicalToChemical {
            fluid: SizedFluid { ingredient: FluidIngredient::Tag("minecraft:water".into()), amount: 5 },
            chemical: sized("mekanism:dirty_iron", 1),
            output: stack("mekanism:clean_iron", 1),
        };
        let cost = |speed, energy| energy_per_tick(&WASHER, &wash, &Upgrades { speed, energy, ..Default::default() });
        // The setting's joules (`chemicalWasher`, 5), whatever the test's def says.
        assert_eq!(cost(0, 0), 5);
        // 5 × 10^(2/8), rounded up, twice; and 5 × 100 × 9.
        assert_eq!(cost(1, 0), 9 * 2);
        assert_eq!(cost(8, 0), 4_500);
        assert_eq!(cost(8, 8), 450);
        assert_eq!(cost(0, 8), 1);
    }

    #[test]
    fn too_little_energy_slows_only_operations_paid_one_by_one() {
        assert_eq!(energy_limited(50, 40_000, 800, true), (50, 40_000, 0));
        assert_eq!(energy_limited(50, 2_000, 800, true), (2, 1_600, ISSUE_REDUCED));
        assert_eq!(energy_limited(50, 799, 800, true), (0, 0, ISSUE_ENERGY));
        // A separation without hydrogen pays its tick whatever it does.
        assert_eq!(energy_limited(50, 2_000, 800, false), (50, 800, 0));
        assert_eq!(energy_limited(50, 799, 800, false), (0, 0, ISSUE_ENERGY));
        // The sun is free.
        assert_eq!(energy_limited(50, 0, 0, false), (50, 0, 0));
    }

    #[test]
    fn speed_upgrades_double_per_tick_operations() {
        assert_eq!(per_tick_limit(&Upgrades::default()), 1);
        assert_eq!(per_tick_limit(&Upgrades { speed: 1, ..Default::default() }), 2);
        assert_eq!(per_tick_limit(&Upgrades { speed: 8, ..Default::default() }), 256);
        assert_eq!(per_tick_limit(&Upgrades { speed: 99, ..Default::default() }), 256);
    }

    #[test]
    fn a_reaction_takes_all_three_inputs_and_its_duration() {
        const PRC: ChemDef = ChemDef {
            id: "mekanism:pressurized_reaction_chamber",
            recipe_types: &["mekanism:reaction"],
            base_usage: 2,
            timing: Timing::Ticks(100),
            power: Power::Electric,
            layout: Layout { item_in: Some(0), item_out: Some(1), energy: Some(2), upgrades: [3, 4], slots: 5, chems: &[1000, 1000], chem_in: &[0], chem_out: &[1], fluids: &[1000], fluid_in: Some(0), fluid_out: None },
        };
        let r: ChemRecipe<&str, S> = ChemRecipe::Reaction {
            item: Sized { ingredient: "bio_fuel", count: 2 },
            fluid: SizedFluid { ingredient: FluidIngredient::Tag("minecraft:water".into()), amount: 10 },
            chemical: sized("mekanism:hydrogen", 100),
            duration: 100,
            energy_required: 2,
            item_out: Some(S("substrate", 1)),
            chemical_out: Some(stack("mekanism:ethene", 300)),
        };
        let mut i = inv(5, &[1000, 1000], &[1000]);
        i.items[0] = Some(S("bio_fuel", 3));
        i.fluids[0].insert("minecraft:water", 1000, false);
        i.chems[0].insert("mekanism:hydrogen", 1000, false);
        assert_eq!(possible(&PRC, &r, &i, &W, Rotary::Condensentrate, 1), 1);
        apply(&PRC, &r, &mut i, Rotary::Condensentrate, 1);
        assert_eq!(i.items[0], Some(S("bio_fuel", 1)));
        assert_eq!(i.items[1], Some(S("substrate", 1)));
        assert_eq!((i.chems[0].amount, i.chems[1].amount, i.fluids[0].amount), (900, 300, 990));
        assert_eq!(base_ticks(&PRC, &r), Some(100));
        assert_eq!(energy_per_tick(&PRC, &r, &Upgrades::default()), 4);
        // One bio fuel left is not enough.
        assert_eq!(possible(&PRC, &r, &i, &W, Rotary::Condensentrate, 1), 0);
    }

    #[test]
    fn the_rotary_condensentrator_runs_the_way_it_is_set() {
        const ROTARY: ChemDef = ChemDef {
            id: "mekanism:rotary_condensentrator",
            recipe_types: &["mekanism:rotary"],
            base_usage: 50,
            timing: Timing::PerTick,
            power: Power::Electric,
            layout: Layout { item_in: None, item_out: None, energy: Some(0), upgrades: [1, 2], slots: 3, chems: &[1000], chem_in: &[0], chem_out: &[0], fluids: &[1000], fluid_in: Some(0), fluid_out: Some(0) },
        };
        let r: ChemRecipe<&str, S> = ChemRecipe::Rotary {
            fluid_in: Some(SizedFluid { ingredient: FluidIngredient::Id("mekanism:oxygen".into()), amount: 1 }),
            chemical_in: Some(sized("mekanism:oxygen", 1)),
            fluid_out: Some(crate::chem_recipe::FluidOut { id: "mekanism:oxygen".into(), amount: 1 }),
            chemical_out: Some(stack("mekanism:oxygen", 1)),
        };
        let mut i = inv(3, &[1000], &[1000]);
        i.chems[0].insert("mekanism:oxygen", 10, false);
        assert_eq!(possible(&ROTARY, &r, &i, &W, Rotary::Condensentrate, 256), 10);
        assert_eq!(possible(&ROTARY, &r, &i, &W, Rotary::Decondensentrate, 256), 0);
        apply(&ROTARY, &r, &mut i, Rotary::Condensentrate, 10);
        assert_eq!((i.chems[0].amount, i.fluids[0].amount), (0, 10));
        apply(&ROTARY, &r, &mut i, Rotary::Decondensentrate, 4);
        assert_eq!((i.chems[0].amount, i.fluids[0].amount), (4, 6));
    }
}
