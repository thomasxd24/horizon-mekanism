//! Mekanism's energy and upgrade math.
//!
//! Mekanism 10.8 (Minecraft 26.4.1) counts energy in joules with no conversion rate to NeoForge's
//! energy: one joule is one unit of `ENERGY`. The game's block energy buffer (`ModEnergyBuffer`)
//! holds an `i32`, enough for every machine and cube but the creative one, so a buffer is clamped
//! to `i32::MAX`. What holds more answers the 64-bit `ENERGY_LONG` itself: the induction matrix's
//! ports and the creative energy cube; pushes into neighbours go through `ENERGY_LONG` too, which
//! reaches 32-bit blocks at most `u32::MAX` a call.

/// Mekanism's `general.maxUpgradeMultiplier` default.
pub fn max_upgrade_multiplier() -> f64 {
    crate::config::general::MAX_UPGRADE_MULTIPLIER.get() as f64
}
/// `AttributeEnergy.STORAGE_MULTIPLIER`: a machine stores at least this many ticks of usage.
pub const STORAGE_MULTIPLIER: i64 = 4;
/// How many of one upgrade a machine takes (every upgrade's `max` in Mekanism's data).
pub const MAX_UPGRADES: u32 = 8;

/// The upgrades a machine has installed, counted per kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Upgrades {
    pub speed: u32,
    pub energy: u32,
    pub chemical: u32,
    pub muffling: u32,
}

impl Upgrades {
    fn fraction(installed: u32) -> f64 {
        f64::from(installed.min(MAX_UPGRADES)) / f64::from(MAX_UPGRADES)
    }
    pub fn speed_fraction(&self) -> f64 {
        Self::fraction(self.speed)
    }
    pub fn energy_fraction(&self) -> f64 {
        Self::fraction(self.energy)
    }
    pub fn chemical_fraction(&self) -> f64 {
        Self::fraction(self.chemical)
    }
}

/// `UpgradeUtils.getTicks`: the ticks one operation takes with speed upgrades.
pub fn ticks_required(base_ticks: u32, upgrades: &Upgrades) -> u32 {
    let ticks = f64::from(base_ticks) * max_upgrade_multiplier().powf(-upgrades.speed_fraction());
    // Java's `MathUtils.clampToInt` truncates.
    (ticks as i64).clamp(1, i64::from(i32::MAX)) as u32
}

/// `EnergyContainerBuilder.getEnergyPerTick`: the joules a running machine uses each tick.
/// Speed upgrades cost energy twice as fast as they speed it up; energy upgrades cut usage.
pub fn energy_per_tick(base_usage: u32, upgrades: &Upgrades) -> i64 {
    let exponent = 2.0 * upgrades.speed_fraction() - upgrades.energy_fraction();
    (f64::from(base_usage) * max_upgrade_multiplier().powf(exponent)).ceil() as i64
}

/// The machines that do more operations a tick with speed upgrades
/// (`TileEntityExponentialMachine.upgradeInfoIsExponential`).
pub fn is_exponential(block: &str) -> bool {
    const EXPONENTIAL: [&str; 6] =
        ["electrolytic_separator", "pigment_mixer", "isotopic_centrifuge", "chemical_infuser", "chemical_washer", "rotary_condensentrator"];
    EXPONENTIAL.contains(&block.rsplit(':').next().unwrap_or(block))
}

/// `MachineEnergyContainer.calculateEnergyPerTick` of `block`: [`energy_per_tick`], and for an
/// exponential machine that much again for each speed upgrade.
pub fn block_energy_per_tick(block: &str, base_usage: u32, upgrades: &Upgrades) -> i64 {
    let per_tick = energy_per_tick(base_usage, upgrades);
    if is_exponential(block) { per_tick * (1 + i64::from(upgrades.speed)) } else { per_tick }
}

/// `AttributeEnergy.getMultiplier`: how many ticks of usage the buffer holds.
pub fn storage_multiplier(ticks_required: u32, processes: u32) -> i64 {
    i64::from(ticks_required).max(STORAGE_MULTIPLIER) * i64::from(processes.max(1))
}

/// A machine's buffer: one operation's worth of energy at the upgraded rate (at least four ticks).
pub fn max_energy(base_usage: u32, base_ticks: u32, processes: u32, upgrades: &Upgrades) -> i64 {
    energy_per_tick(base_usage, upgrades) * storage_multiplier(ticks_required(base_ticks, upgrades), processes)
}

/// The buffer as Horizon's `ModEnergyBuffer` holds it.
pub fn clamp_i32(value: i64) -> i32 {
    value.clamp(0, i64::from(i32::MAX)) as i32
}

/// `ChemicalUsageMultiplier.constantUse`: the chemical a per-tick recipe uses this tick, so an
/// operation uses `base_total` units whatever its speed (Mekanism's chemical upgrades lower the
/// base, speed upgrades spread it over fewer ticks).
pub fn constant_use(base_total: u32, used_so_far: u32, ticks_required: u32, operating_ticks: u32) -> u32 {
    let base_remaining = i64::from(base_total) - i64::from(used_so_far);
    let remaining_ticks = i64::from(ticks_required) - i64::from(operating_ticks);
    if remaining_ticks <= 0 || base_remaining < remaining_ticks {
        return 0;
    }
    if base_remaining == remaining_ticks {
        return 1;
    }
    ((base_remaining as f64 / remaining_ticks as f64) as i64).max(0) as u32
}

/// `UpgradeUtils.getBaseUsage` for machines that take chemical upgrades: the chemical one
/// operation uses before it is spread over its ticks.
pub fn base_chemical_usage(base: u32, upgrades: &Upgrades, takes_chemical_upgrades: bool) -> u32 {
    if !takes_chemical_upgrades {
        return base;
    }
    let exponent = upgrades.speed_fraction() - upgrades.chemical_fraction();
    (f64::from(base) * max_upgrade_multiplier().powf(exponent)).round() as u32
}

/// `useStatisticalMechanics`: the machines whose chemical use a tick is drawn at random with
/// `randomizedConsumption`, factories by their base machine.
fn is_statistical(machine: &str) -> bool {
    matches!(machine.trim_start_matches("mekanism:"), "purification_chamber" | "chemical_injection_chamber" | "chemical_dissolution_chamber")
}

/// `UpgradeUtils.getGasPerTickMeanMultiplier`: the mean of a random use.
pub fn mean_chemical_use(upgrades: &Upgrades, takes_chemical_upgrades: bool) -> f64 {
    let speed = upgrades.speed_fraction();
    max_upgrade_multiplier().powf(if takes_chemical_upgrades { 2.0 * speed - upgrades.chemical_fraction() } else { speed })
}

/// `StatUtils.inversePoisson`: a Poisson draw of `mean` from `random` in 0..1.
pub fn inverse_poisson(mean: f64, random: f64) -> u32 {
    let target = random * mean.exp();
    let (mut m, mut p) = (0u32, 1.0);
    let bound = 3.0 * mean.ceil();
    while p < target && f64::from(m) < bound {
        m += 1;
        let n = f64::from(m);
        p += (1.0 / std::f64::consts::TAU.sqrt()) / n.sqrt() * (mean * std::f64::consts::E / n).powf(n);
    }
    m
}

/// The chemical a per-tick recipe of `machine` uses this tick (its `ChemicalUsageMultiplier`):
/// spread evenly over the operation, or drawn at random.
pub fn chemical_use(machine: &str, base: u32, upgrades: &Upgrades, takes_chemical_upgrades: bool, used_so_far: u32, operating_ticks: u32) -> u32 {
    if is_statistical(machine) && crate::config::usage::RANDOMIZED_CONSUMPTION.get() {
        return inverse_poisson(mean_chemical_use(upgrades, takes_chemical_upgrades), crate::gear::fx_random());
    }
    let total = base_chemical_usage(base, upgrades, takes_chemical_upgrades);
    constant_use(total, used_so_far, ticks_required(base, upgrades), operating_ticks)
}

/// Energy cube tiers (`EnergyCubeTier`): capacity and transfer per tick, in joules
/// (Mekanism 10.8's defaults: the transfer rate is a tenth of the capacity).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CubeTier {
    pub name: &'static str,
    pub capacity: i64,
    pub output: i64,
}

pub fn energy_cubes() -> [CubeTier; 5] {
    std::array::from_fn(energy_cube)
}

/// One energy cube tier as the settings have it now (`EnergyCubeTier.getCapacity`, `getOutput`).
pub fn energy_cube(tier: usize) -> CubeTier {
    use crate::config::{TIERS, tiers};
    CubeTier { name: TIERS[tier], capacity: tiers::ENERGY_CUBE_CAPACITY[tier].get(), output: tiers::ENERGY_CUBE_OUTPUT[tier].get() }
}

/// What a cube block of `tier` holds now. Adapted: at most `i32::MAX`, as the game's buffer.
pub fn cube_buffer(tier: usize) -> i64 {
    i64::from(clamp_i32(energy_cube(tier).capacity))
}

/// What a cable block of `tier` holds now (`CableTier.getCableCapacity`), at most `i32::MAX`.
pub fn cable_buffer(tier: usize) -> i64 {
    i64::from(clamp_i32(crate::config::tiers::CABLE_CAPACITY[tier].get()))
}

/// Universal cable tiers (`CableTier`): joules a cable carries each tick.
pub fn cable_capacity() -> [(&'static str, i64); 4] {
    std::array::from_fn(|i| (crate::config::TIERS[i], crate::config::tiers::CABLE_CAPACITY[i].get()))
}

/// Splits `amount` over `targets` receivers as evenly as possible (Mekanism's
/// `EnergyAcceptorTarget` splitting): the first `amount % targets` get one more.
pub fn split_evenly(amount: i64, targets: usize) -> Vec<i64> {
    if targets == 0 {
        return Vec::new();
    }
    let n = targets as i64;
    let base = amount / n;
    let extra = amount % n;
    (0..n).map(|i| base + i64::from(i < extra)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_upgrades_keeps_base_values() {
        let none = Upgrades::default();
        assert_eq!(ticks_required(200, &none), 200);
        assert_eq!(energy_per_tick(5, &none), 5);
        // Enrichment chamber: 5 J/t for 200 ticks.
        assert_eq!(max_energy(5, 200, 1, &none), 1_000);
    }

    #[test]
    fn eight_speed_upgrades_are_ten_times_faster_and_hundred_times_hungrier() {
        let up = Upgrades { speed: 8, ..Default::default() };
        assert_eq!(ticks_required(200, &up), 20);
        assert_eq!(energy_per_tick(5, &up), 500);
        assert_eq!(max_energy(5, 200, 1, &up), 500 * 20);
    }

    #[test]
    fn energy_upgrades_cut_usage() {
        let up = Upgrades { energy: 8, ..Default::default() };
        // 5 * 10^-1 = 0.5, rounded up.
        assert_eq!(energy_per_tick(5, &up), 1);
        assert_eq!(energy_per_tick(150, &up), 15);
    }

    #[test]
    fn ticks_never_drop_below_one() {
        let up = Upgrades { speed: 8, ..Default::default() };
        assert_eq!(ticks_required(5, &up), 1);
    }

    #[test]
    fn storage_has_at_least_four_ticks() {
        assert_eq!(storage_multiplier(1, 1), 4);
        assert_eq!(storage_multiplier(200, 3), 600);
    }

    #[test]
    fn constant_use_spreads_the_total_over_the_operation() {
        let mut used = 0;
        for tick in 0..200 {
            used += constant_use(200, used, 200, tick);
        }
        assert_eq!(used, 200);
        // Ten times faster: still 200 in total.
        let mut used = 0;
        for tick in 0..20 {
            used += constant_use(200, used, 20, tick);
        }
        assert_eq!(used, 200);
    }

    #[test]
    fn chemical_usage_follows_speed_and_chemical_upgrades() {
        // `StatUtils.inversePoisson`: over many draws the mean is the one asked for.
        for mean in [1.0, 3.2, 10.0] {
            let total: u32 = (0..10_000).map(|i| inverse_poisson(mean, (f64::from(i) + 0.5) / 10_000.0)).sum();
            assert!((f64::from(total) / 10_000.0 - mean).abs() < 0.1 * mean + 0.05, "{mean}: {total}");
        }
        assert_eq!(inverse_poisson(1.0, 0.0), 0);
        assert!((mean_chemical_use(&Upgrades { speed: 8, chemical: 8, ..Default::default() }, true) - 10.0).abs() < 1e-9);
        // The nucleosynthesizer and the like stay even.
        assert!(!is_statistical("antiprotonic_nucleosynthesizer") && is_statistical("mekanism:chemical_dissolution_chamber"));
        let up = Upgrades { speed: 8, chemical: 8, ..Default::default() };
        assert_eq!(base_chemical_usage(200, &up, true), 200);
        let up = Upgrades { chemical: 8, ..Default::default() };
        assert_eq!(base_chemical_usage(200, &up, true), 20);
        assert_eq!(base_chemical_usage(200, &up, false), 200);
    }

    #[test]
    fn split_is_even_and_complete() {
        assert_eq!(split_evenly(10, 3), vec![4, 3, 3]);
        assert_eq!(split_evenly(10, 0), Vec::<i64>::new());
        assert_eq!(split_evenly(10, 3).iter().sum::<i64>(), 10);
    }

    #[test]
    fn clamp_fits_horizons_buffer() {
        assert_eq!(clamp_i32(i64::MAX), i32::MAX);
        assert_eq!(clamp_i32(-5), 0);
    }
}
