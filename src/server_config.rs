//! Mekanism's numeric server config values that are settings here (Options > Mods > Mekanism,
//! or a dedicated server's data folder), with `GeneralConfig`'s defaults and ranges: the
//! radiation numbers, the thermal evaporation tower's heat, the boiler's water conductivity and
//! the waste barrel's decay. The world's side reads them once a second ([`refresh`]); the
//! code reads the cached values ([`get`]), so tests and the client see the defaults until then.
//!
//! Capacities (tanks per block, buffers) are in `config.rs`.

use mod_api::{Host, Registrar, SettingSpec};
use std::sync::RwLock;

/// The values, as `MekanismConfig.general` holds them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Values {
    /// `radiationChunkCheckRadius`, in chunks.
    pub radiation_chunk_radius: i32,
    /// `radiationSourceDecayRate`, `radiationTargetDecayRate`.
    pub radiation_source_decay: f64,
    pub radiation_target_decay: f64,
    /// `radiationNegativeEffectsMinSeverity`.
    pub radiation_min_severity: f64,
    /// `evaporationHeatDissipation`, `evaporationSolarMultiplier`, `evaporationTempMultiplier`,
    /// `evaporationHeatCapacity`.
    pub evaporation_heat_dissipation: f64,
    pub evaporation_solar_multiplier: f64,
    pub evaporation_temp_multiplier: f64,
    pub evaporation_heat_capacity: f64,
    /// `boilerWaterConductivity`.
    pub boiler_water_conductivity: f64,
    /// `wasteBarrelProcessTicks`, `wasteBarrelDecayAmount`.
    pub waste_barrel_process_ticks: i32,
    pub waste_barrel_decay_amount: u64,
    /// `gear.portableTeleporterDelay`, in ticks.
    pub portable_teleporter_delay: i32,
}

pub const DEFAULTS: Values = Values {
    radiation_chunk_radius: 5,
    radiation_source_decay: 0.9995,
    radiation_target_decay: 0.9995,
    radiation_min_severity: 0.1,
    evaporation_heat_dissipation: 0.02,
    evaporation_solar_multiplier: 0.2,
    evaporation_temp_multiplier: 0.4,
    evaporation_heat_capacity: 100.0,
    boiler_water_conductivity: 0.7,
    waste_barrel_process_ticks: 20,
    waste_barrel_decay_amount: 1,
    portable_teleporter_delay: 0,
};

static VALUES: RwLock<Values> = RwLock::new(DEFAULTS);

/// The current values.
pub fn get() -> Values {
    *VALUES.read().unwrap()
}

/// (key, label, min, max, step, default) of each setting, in `Values`' order. The sliders keep
/// Mekanism's bounds, or stop at 100 times the default as `config.rs`'s do (the barrel's ticks and
/// amount at 1,200 and 1,000).
const SPECS: [(&str, &str, f64, f64, f64, f64); 12] = [
    ("radiation_chunk_check_radius", "Radiation reach, in chunks (server)", 1.0, 100.0, 1.0, 5.0),
    ("radiation_source_decay_rate", "Radiation source decay rate (server)", 0.0, 1.0, 0.0001, 0.9995),
    ("radiation_target_decay_rate", "Radiation dose decay rate (server)", 0.0, 1.0, 0.0001, 0.9995),
    ("radiation_negative_effects_min_severity", "Radiation sickness minimum severity (server)", 0.0, 1.0, 0.01, 0.1),
    ("evaporation_heat_dissipation", "Evaporation heat dissipation (server)", 0.001, 2.0, 0.001, 0.02),
    ("evaporation_solar_multiplier", "Evaporation solar multiplier (server)", 0.001, 20.0, 0.001, 0.2),
    ("evaporation_temp_multiplier", "Evaporation temperature multiplier (server)", 0.001, 40.0, 0.001, 0.4),
    ("evaporation_heat_capacity", "Evaporation heat capacity per layer (server)", 1.0, 10_000.0, 1.0, 100.0),
    ("boiler_water_conductivity", "Boiler water conductivity (server)", 0.01, 1.0, 0.01, 0.7),
    ("waste_barrel_process_ticks", "Waste barrel ticks per decay (server)", 1.0, 1_200.0, 1.0, 20.0),
    ("waste_barrel_decay_amount", "Waste barrel decay per step, mB (server)", 0.0, 1_000.0, 1.0, 1.0),
    ("portable_teleporter_delay", "Portable teleporter delay, in ticks (server)", 0.0, 6_000.0, 1.0, 0.0),
];

/// The values from settings' stored texts (`read(key)`), each clamped to its range; a missing
/// or unreadable one keeps its default.
pub fn parse(read: impl Fn(&str) -> Option<String>) -> Values {
    let n: Vec<f64> = SPECS
        .iter()
        .map(|(key, _, min, max, _, default)| read(key).and_then(|t| t.trim().parse::<f64>().ok()).filter(|v| v.is_finite()).map_or(*default, |v| v.clamp(*min, *max)))
        .collect();
    Values {
        radiation_chunk_radius: n[0].round() as i32,
        radiation_source_decay: n[1],
        radiation_target_decay: n[2],
        radiation_min_severity: n[3],
        evaporation_heat_dissipation: n[4],
        evaporation_solar_multiplier: n[5],
        evaporation_temp_multiplier: n[6],
        evaporation_heat_capacity: n[7],
        boiler_water_conductivity: n[8],
        waste_barrel_process_ticks: n[9].round() as i32,
        waste_barrel_decay_amount: n[10].round() as u64,
        portable_teleporter_delay: n[11].round() as i32,
    }
}

static TICKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Reads the settings where the world runs, once a second (called every server tick).
pub fn refresh(host: &dyn Host) {
    if !TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed).is_multiple_of(20) {
        return;
    }
    let values = parse(|key| host.setting(crate::MOD_ID, key));
    crate::baby_mobs::refresh(host);
    crate::mob_gear::refresh(host);
    if let Ok(mut v) = VALUES.write() {
        *v = values;
    }
}

pub fn register(r: &mut dyn Registrar) {
    for (key, label, min, max, step, default) in SPECS {
        let _ = r.register_setting(SettingSpec::range(key, label, min, max, step, default));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_ranges_are_mekanisms() {
        assert_eq!(parse(|_| None), DEFAULTS);
        for (key, label, min, max, step, default) in SPECS {
            assert!(SettingSpec::range(key, label, min, max, step, default).check().is_ok(), "{key}");
        }
        let v = parse(|k| match k {
            "radiation_chunk_check_radius" => Some("12".into()),
            "boiler_water_conductivity" => Some("5".into()),
            "waste_barrel_process_ticks" => Some("nonsense".into()),
            _ => None,
        });
        assert_eq!(v.radiation_chunk_radius, 12);
        assert_eq!(v.boiler_water_conductivity, 1.0);
        assert_eq!(v.waste_barrel_process_ticks, 20);
    }
}
