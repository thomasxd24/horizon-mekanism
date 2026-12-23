//! The local player's gear sounds (`PlayerSound` and its kinds): the jetpack while it thrusts,
//! the scuba mask while it gives air, the flamethrower idling in a hand and roaring while used.
//! Each loops at the listener, fading in and out by a tenth a tick as `PlayerSound.tick`, and
//! the game's sound settings apply (players source).
//!
//! Adapted: only the local player's gear is heard (Mekanism also plays other players', from
//! the state the server syncs).

use mod_api::{ClientHost, Hand, SoundPlay, SoundRef, SoundState};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Jetpack,
    ScubaMask,
    FlamethrowerIdle,
    FlamethrowerActive,
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::Jetpack, Kind::ScubaMask, Kind::FlamethrowerIdle, Kind::FlamethrowerActive];

    fn sound(self) -> &'static str {
        match self {
            Kind::Jetpack => "mekanism:item.jetpack",
            Kind::ScubaMask => "mekanism:item.scuba_mask",
            Kind::FlamethrowerIdle => "mekanism:item.flamethrower.idle",
            Kind::FlamethrowerActive => "mekanism:item.flamethrower.active",
        }
    }

    fn index(self) -> usize {
        Kind::ALL.iter().position(|k| *k == self).unwrap_or(0)
    }
}

/// `fadeUpStep`, `fadeDownStep`.
const FADE: f32 = 0.1;

/// Each kind's sound and its volume.
static PLAYING: Mutex<[Option<(SoundRef, f32)>; 4]> = Mutex::new([None, None, None, None]);

/// The next volume of a sound at `volume` that should (not) play.
pub fn step(volume: f32, on: bool) -> f32 {
    if on { (volume + FADE).min(1.0) } else { (volume - FADE).max(0.0) }
}

/// Plays, fades or stops `kind`'s sound as `on` says.
pub fn set(host: &dyn ClientHost, kind: Kind, on: bool) {
    let mut playing = PLAYING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let slot = &mut playing[kind.index()];
    let alive = slot.as_ref().is_some_and(|(s, _)| matches!(s.state(host), Some(SoundState::Playing | SoundState::Waiting)));
    // `enablePlayerSounds` off: nothing plays (`PlayerState`).
    let on = on && crate::settings::client_bool(host, crate::settings::PLAYER_SOUNDS, true);
    let volume = step(slot.as_ref().filter(|_| alive).map_or(0.0, |(_, v)| *v), on);
    if volume <= 0.0 {
        if let Some((s, _)) = slot.take() {
            s.stop(host);
        }
        return;
    }
    match slot {
        Some((s, v)) if alive => {
            if (*v - volume).abs() > f32::EPSILON {
                // `PlayerSound.getVolume`: times `baseSoundVolume`.
                s.fade(host, volume * crate::settings::base_volume(host), 1);
                *v = volume;
            }
        }
        _ => {
            let mut play = SoundPlay::ui(kind.sound()).with_volume(volume * crate::settings::base_volume(host)).looping(0);
            play.source = mod_api::SoundSource::Players;
            *slot = host.play_local_sound(&play, 0).map(|s| (s, volume));
        }
    }
}

/// The flamethrower sounds of the local player (`FlamethrowerSoundIdle`, `FlamethrowerSoundActive`).
pub fn flamethrower(host: &dyn ClientHost) {
    let Some(player) = host.local_player() else { return };
    let Some(living) = host.living(player.entity()) else { return };
    let is_flamethrower = |hand: Hand| living.hand_item(host, hand).is_some_and(|s| s.item().id(host) == crate::weapons::FLAMETHROWER);
    let idle = |hand: Hand| {
        living.hand_item(host, hand).is_some_and(|s| s.item().id(host) == crate::weapons::FLAMETHROWER && crate::gear::hydrogen(&s) > 0)
    };
    let used = living.used_item_hand(host);
    let active = used.is_some_and(is_flamethrower);
    let idling = match used {
        Some(h) if is_flamethrower(h) => false,
        Some(Hand::Main) => idle(Hand::Off),
        Some(_) => idle(Hand::Main),
        None => idle(Hand::Main) || idle(Hand::Off),
    };
    set(host, Kind::FlamethrowerActive, active);
    set(host, Kind::FlamethrowerIdle, idling);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_fade_a_tenth_a_tick() {
        assert!((step(0.0, true) - 0.1).abs() < 1e-6);
        assert_eq!(step(1.0, true), 1.0);
        assert!((step(0.5, false) - 0.4).abs() < 1e-6);
        assert_eq!(step(0.05, false), 0.0);
    }
}
