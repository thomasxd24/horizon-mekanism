//! Mekanism's game events (`MekanismGameEvents`), which sculk sensors and wardens hear: the
//! seismic vibrator, a burning jetpack and gravitational modulation.
//!
//! Horizon's game events are vanilla's, so each of Mekanism's is sent as the vanilla one of the
//! same vibration frequency (`vibration_frequencies` data map). Adapted: all of vanilla's carry
//! 16 blocks; Mekanism's seismic vibration carries 64 and the boosted modulation 32.

use mod_api::{GameEventContext, LevelRef, PlayerRef, ServerHost};

/// `SEISMIC_VIBRATION`, frequency 10.
const SEISMIC: &str = "minecraft:block_activate";
/// `JETPACK_BURN` and `GRAVITY_MODULATE`, frequency 4.
const FLIGHT: &str = "minecraft:elytra_glide";
/// `GRAVITY_MODULATE_BOOSTED`, frequency 5.
const BOOSTED: &str = "minecraft:equip";
/// `TICKS_PER_HALF_SECOND`: how often a flight sends one.
const FLIGHT_TICKS: i64 = 10;
/// How often a seismic vibrator sends one.
const SEISMIC_TICKS: i64 = 40;

/// `TileEntitySeismicVibrator.onUpdateServer`: a running vibrator, every two seconds.
pub fn seismic(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], now: i64) {
    if now % SEISMIC_TICKS == 0 {
        level.game_event(host, SEISMIC, pos.map(|v| f64::from(v) + 0.5), GameEventContext::default());
    }
}

fn flight(host: &mut dyn ServerHost, player: PlayerRef, event: &str) {
    let now = player.level(&*host).and_then(|l| l.game_time(&*host)).unwrap_or(1);
    if now % FLIGHT_TICKS == 0 {
        player.entity().game_event(host, event);
    }
}

/// `CommonPlayerTickHandler`: a jetpack that burns fuel.
pub fn jetpack(host: &mut dyn ServerHost, player: PlayerRef) {
    flight(host, player, FLIGHT);
}

/// `ModuleGravitationalModulatingUnit.gravUnitGameEvent`, with `mekaSuitGravitationalVibrations`.
pub fn gravity(host: &mut dyn ServerHost, player: PlayerRef, boosted: bool) {
    if crate::config::gear::MEKASUIT_GRAVITATIONAL_VIBRATIONS.get() {
        flight(host, player, if boosted { BOOSTED } else { FLIGHT });
    }
}
