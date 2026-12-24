//! The basic machines: what each one is, its slots, and the processing step they share, kept
//! free of the game so the unit tests run it as the game would.

use crate::energy::{self, Upgrades};

/// How a machine's slots are laid out, which follows the recipe shape it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Input, output (enrichment chamber, crusher, energized smelter).
    ItemToItem,
    /// Input, a chemical item that fills the tank, output (compressor, purification,
    /// injection, metallurgic infuser).
    ItemChemical,
    /// Main input, extra input, output (combiner).
    Combining,
    /// Input, main output, secondary output (precision sawmill).
    Sawing,
}

impl Layout {
    /// Slot indices in the block entity's container.
    pub const fn slots(self) -> Slots {
        match self {
            Layout::ItemToItem => Slots { input: 0, extra: None, outputs: &[1], energy: 2, upgrades: [3, 4], count: 5 },
            Layout::ItemChemical | Layout::Combining => {
                Slots { input: 0, extra: Some(1), outputs: &[2], energy: 3, upgrades: [4, 5], count: 6 }
            }
            Layout::Sawing => Slots { input: 0, extra: None, outputs: &[1, 2], energy: 3, upgrades: [4, 5], count: 6 },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slots {
    pub input: usize,
    /// The combiner's extra input, or the chemical item slot.
    pub extra: Option<usize>,
    pub outputs: &'static [usize],
    /// Charges the machine from an item (stubbed: Horizon items carry no Mekanism energy yet).
    pub energy: usize,
    pub upgrades: [usize; 2],
    pub count: usize,
}

/// One of Mekanism's machines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MachineDef {
    /// Block id path in the `mekanism` namespace.
    pub id: &'static str,
    /// Energy (FE) per tick: Mekanism 10.8's `UsageConfig` defaults.
    pub base_usage: u32,
    /// `BASE_TICKS_REQUIRED`.
    pub base_ticks: u32,
    pub recipe_types: &'static [&'static str],
    /// Recipe types whose items fill the chemical tank.
    pub fill_types: &'static [&'static str],
    pub layout: Layout,
    pub chemical_capacity: u64,
    /// Advanced machines take chemical upgrades (`UpgradeUtils.getBaseUsage`).
    pub chemical_upgrades: bool,
}

const TICKS: u32 = 200;

pub const MACHINES: [MachineDef; 9] = [
    MachineDef { id: "enrichment_chamber", base_usage: 5, base_ticks: TICKS, recipe_types: &["mekanism:enriching"], fill_types: &[], layout: Layout::ItemToItem, chemical_capacity: 0, chemical_upgrades: false },
    MachineDef { id: "crusher", base_usage: 8, base_ticks: TICKS, recipe_types: &["mekanism:crushing"], fill_types: &[], layout: Layout::ItemToItem, chemical_capacity: 0, chemical_upgrades: false },
    MachineDef { id: "energized_smelter", base_usage: 5, base_ticks: TICKS, recipe_types: &["minecraft:smelting"], fill_types: &[], layout: Layout::ItemToItem, chemical_capacity: 0, chemical_upgrades: false },
    MachineDef { id: "metallurgic_infuser", base_usage: 5, base_ticks: TICKS, recipe_types: &["mekanism:metallurgic_infusing"], fill_types: &["mekanism:chemical_conversion"], layout: Layout::ItemChemical, chemical_capacity: 1_000, chemical_upgrades: false },
    MachineDef { id: "osmium_compressor", base_usage: 15, base_ticks: TICKS, recipe_types: &["mekanism:compressing"], fill_types: &["mekanism:chemical_conversion"], layout: Layout::ItemChemical, chemical_capacity: 210, chemical_upgrades: false },
    MachineDef { id: "combiner", base_usage: 5, base_ticks: TICKS, recipe_types: &["mekanism:combining"], fill_types: &[], layout: Layout::Combining, chemical_capacity: 0, chemical_upgrades: false },
    MachineDef { id: "purification_chamber", base_usage: 10, base_ticks: TICKS, recipe_types: &["mekanism:purifying"], fill_types: &["mekanism:chemical_conversion"], layout: Layout::ItemChemical, chemical_capacity: 210, chemical_upgrades: true },
    MachineDef { id: "chemical_injection_chamber", base_usage: 15, base_ticks: TICKS, recipe_types: &["mekanism:injecting"], fill_types: &["mekanism:chemical_conversion"], layout: Layout::ItemChemical, chemical_capacity: 210, chemical_upgrades: true },
    MachineDef { id: "precision_sawmill", base_usage: 5, base_ticks: TICKS, recipe_types: &["mekanism:sawing"], fill_types: &[], layout: Layout::Sawing, chemical_capacity: 0, chemical_upgrades: false },
];

impl MachineDef {
    pub fn ticks_required(&self, upgrades: &Upgrades) -> u32 {
        energy::ticks_required(self.base_ticks, upgrades)
    }
    pub fn energy_per_tick(&self, upgrades: &Upgrades) -> i64 {
        energy::energy_per_tick(self.usage(), upgrades)
    }
    pub fn max_energy(&self, upgrades: &Upgrades) -> i64 {
        energy::max_energy(self.usage(), self.base_ticks, 1, upgrades)
    }
    /// The machine's `UsageConfig` option (`base_usage` is its default).
    pub fn usage(&self) -> u32 {
        crate::config::machine_usage(self.id, self.base_usage)
    }
    /// The buffer Horizon is told about, which can't change per block entity: the most any
    /// upgrade combination needs (eight speed upgrades, no energy upgrades).
    pub fn buffer_capacity(&self) -> i32 {
        energy::clamp_i32(self.max_energy(&Upgrades { speed: energy::MAX_UPGRADES, ..Default::default() }))
    }
}

/// What a processing step did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing to do: progress reset.
    Idle,
    /// Waiting for energy: progress kept.
    NoEnergy,
    Running,
    /// An operation completed this tick: apply the recipe.
    Finished,
}

/// One tick of an electric machine (`TileEntityProgressMachine` with `CachedRecipe`): spend a
/// tick of energy and move progress on, when the recipe can run.
pub fn process(energy: &mut i64, progress: &mut u32, per_tick: i64, ticks_required: u32, can_run: bool) -> Step {
    if !can_run {
        *progress = 0;
        return Step::Idle;
    }
    if *energy < per_tick {
        return Step::NoEnergy;
    }
    *energy -= per_tick;
    *progress += 1;
    if *progress >= ticks_required.max(1) {
        *progress = 0;
        Step::Finished
    } else {
        Step::Running
    }
}

/// What a slot needs to know about a stack.
pub trait Stack: Clone {
    fn count(&self) -> u32;
    fn with_count(&self, count: u32) -> Self;
    /// Same item and components: they stack.
    fn stacks_with(&self, other: &Self) -> bool;
}

/// Whether `out` fits into `slot` whole, the item stacking to `max`.
pub fn fits<S: Stack>(slot: &Option<S>, out: &S, max: u32) -> bool {
    match slot {
        None => out.count() <= max,
        Some(held) => held.stacks_with(out) && held.count() + out.count() <= max,
    }
}

/// Puts `out` into `slot`; callers check [`fits`] first.
pub fn put<S: Stack>(slot: &mut Option<S>, out: &S) {
    *slot = Some(match slot.take() {
        None => out.clone(),
        Some(held) => held.with_count(held.count() + out.count()),
    });
}

/// Takes `count` from `slot`, emptying it when none are left.
pub fn take<S: Stack>(slot: &mut Option<S>, count: u32) {
    if let Some(held) = slot.take() {
        let left = held.count().saturating_sub(count);
        if left > 0 {
            *slot = Some(held.with_count(left));
        }
    }
}

/// Screen slots at these top-left positions, with no empty-slot icon (`None` hides a slot).
pub fn screen_slots(positions: Vec<Option<[f32; 2]>>) -> Vec<Option<[f32; 2]>> {
    positions
}

/// Splits a value over two menu data slots, its low and high 32 bits: a Horizon client gets each
/// slot's `i32` whole (`horizon:menu_data`), and a 64-bit amount takes two. Negative values read 0.
pub fn split_data(value: i64) -> [i32; 2] {
    let v = value.max(0) as u64;
    [v as u32 as i32, (v >> 32) as u32 as i32]
}

/// Joins two menu data slots back into a value.
pub fn join_data(lo: i32, hi: i32) -> i64 {
    (i64::from(lo as u32) | (i64::from(hi as u32) << 32)).max(0)
}

/// Menu data slots every machine syncs.
pub mod data {
    pub const PROGRESS: usize = 0;
    pub const TICKS: usize = 1;
    pub const ENERGY: usize = 2; // and 3
    pub const MAX_ENERGY: usize = 4; // and 5
    pub const CHEMICAL: usize = 6;
    pub const CHEMICAL_MAX: usize = 7;
    /// What the tank holds (`chemical::resource_index`); clients take its tint from it.
    pub const CHEMICAL_ID: usize = 8;
    /// Why it doesn't run (`machines::warn`).
    pub const ISSUES: usize = 9;
    pub const COUNT: usize = 10;
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_machine_finishes_after_its_ticks_and_uses_their_energy() {
        let def = &MACHINES[0];
        let up = Upgrades::default();
        let mut energy = def.max_energy(&up);
        let mut progress = 0;
        let mut finished = 0;
        for _ in 0..def.ticks_required(&up) {
            if process(&mut energy, &mut progress, def.energy_per_tick(&up), def.ticks_required(&up), true) == Step::Finished {
                finished += 1;
            }
        }
        assert_eq!(finished, 1);
        assert_eq!(energy, 0);
        assert_eq!(progress, 0);
    }

    #[test]
    fn without_energy_progress_waits_and_without_a_recipe_it_resets() {
        let mut energy = 0;
        let mut progress = 50;
        assert_eq!(process(&mut energy, &mut progress, 5, 200, true), Step::NoEnergy);
        assert_eq!(progress, 50);
        assert_eq!(process(&mut energy, &mut progress, 5, 200, false), Step::Idle);
        assert_eq!(progress, 0);
    }

    #[test]
    fn slots_fill_and_empty() {
        let mut slot = None;
        assert!(fits(&slot, &S("dust", 2), 64));
        put(&mut slot, &S("dust", 2));
        put(&mut slot, &S("dust", 2));
        assert_eq!(slot, Some(S("dust", 4)));
        assert!(!fits(&slot, &S("ingot", 1), 64));
        assert!(!fits(&slot, &S("dust", 61), 64));
        assert!(!fits(&slot, &S("dust", 1), 4));
        take(&mut slot, 3);
        assert_eq!(slot, Some(S("dust", 1)));
        take(&mut slot, 1);
        assert_eq!(slot, None);
    }

    #[test]
    fn layouts_do_not_overlap() {
        for layout in [Layout::ItemToItem, Layout::ItemChemical, Layout::Combining, Layout::Sawing] {
            let s = layout.slots();
            let mut all = vec![s.input, s.energy, s.upgrades[0], s.upgrades[1]];
            all.extend(s.extra);
            all.extend(s.outputs);
            let n = all.len();
            all.sort();
            all.dedup();
            assert_eq!(all.len(), n);
            assert_eq!(*all.last().unwrap() + 1, s.count);
        }
    }

    #[test]
    fn data_round_trips_through_two_slots() {
        // Whole `i32` slots (`horizon:menu_data`): no cap at 2³² − 1.
        for v in [0, 1, 65_535, 65_536, 1_000_000, i64::from(u32::MAX), 8_000_000_000_000, i64::MAX] {
            let [lo, hi] = split_data(v);
            assert_eq!(join_data(lo, hi), v);
        }
        assert_eq!(join_data(split_data(-5)[0], split_data(-5)[1]), 0);
    }

    #[test]
    fn buffers_fit_horizons_i32() {
        for def in &MACHINES {
            assert!(def.buffer_capacity() > 0);
            assert!(i64::from(def.buffer_capacity()) >= def.max_energy(&Upgrades::default()));
        }
    }
}
