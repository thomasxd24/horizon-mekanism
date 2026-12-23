//! Every player's gear sounds (`PlayerSound` and its kinds): the jetpack while it thrusts,
//! the scuba mask while it gives air, the flamethrower idling in a hand and roaring while used.
//! Each loops, fading in and out by a tenth a tick as `PlayerSound.tick`, and the game's sound
//! settings apply (players source): the local player's at the listener, another player's at
//! their position, moved with them each tick (`PlayerSound` follows its player). Whether another
//! player's jetpack thrusts comes from the server (`PacketPlayerData`, `gear.rs`).

use mod_api::{ClientHost, Hand, PlayerRef, SoundPlay, SoundRef, SoundState};
use std::collections::HashMap;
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

/// A playing sound: its handle, volume, and the client tick it was last kept.
struct Playing {
    sound: SoundRef,
    volume: f32,
    seen: u64,
}

/// The playing sounds, by player entity id and kind.
static PLAYING: Mutex<Option<HashMap<(u32, usize), Playing>>> = Mutex::new(None);
/// Client ticks counted by [`end_tick`].
static TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Client tick end: stops the sounds of players no longer ticking (gone or out of range).
pub fn end_tick(host: &dyn ClientHost) {
    let now = TICK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut guard = PLAYING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(map) = guard.as_mut() else { return };
    map.retain(|_, p| {
        let keep = p.seen + 1 >= now;
        if !keep {
            p.sound.stop(host);
        }
        keep
    });
}

/// The next volume of a sound at `volume` that should (not) play.
pub fn step(volume: f32, on: bool) -> f32 {
    if on { (volume + FADE).min(1.0) } else { (volume - FADE).max(0.0) }
}

/// Plays, fades or stops `player`'s `kind` sound as `on` says.
pub fn set(host: &dyn ClientHost, player: PlayerRef, kind: Kind, on: bool) {
    let local = host.local_player() == Some(player);
    let entity = player.entity();
    let at = if local { None } else { entity.position(host) };
    if !local && at.is_none() {
        return;
    }
    let now = TICK.load(std::sync::atomic::Ordering::Relaxed);
    let mut guard = PLAYING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let map = guard.get_or_insert_with(HashMap::new);
    let key = (entity.id(), kind.index());
    let alive = map.get(&key).is_some_and(|p| matches!(p.sound.state(host), Some(SoundState::Playing | SoundState::Waiting)));
    // `enablePlayerSounds` off: nothing plays (`PlayerState`).
    let on = on && crate::settings::client_bool(host, crate::settings::PLAYER_SOUNDS, true);
    let volume = step(map.get(&key).filter(|_| alive).map_or(0.0, |p| p.volume), on);
    if volume <= 0.0 {
        if let Some(p) = map.remove(&key) {
            p.sound.stop(host);
        }
        return;
    }
    match map.get_mut(&key) {
        Some(p) if alive => {
            p.seen = now;
            if (p.volume - volume).abs() > f32::EPSILON {
                // `PlayerSound.getVolume`: times `baseSoundVolume`.
                p.sound.fade(host, volume * crate::settings::base_volume(host), 1);
                p.volume = volume;
            }
            if let Some(at) = at {
                p.sound.set_position(host, at);
            }
        }
        _ => {
            let play = match at {
                Some(at) => SoundPlay::at(kind.sound(), mod_api::SoundSource::Players, at),
                None => {
                    let mut play = SoundPlay::ui(kind.sound());
                    play.source = mod_api::SoundSource::Players;
                    play
                }
            };
            let play = play.with_volume(volume * crate::settings::base_volume(host)).looping(0);
            match host.play_local_sound(&play, 0) {
                Some(sound) => {
                    map.insert(key, Playing { sound, volume, seen: now });
                }
                None => {
                    map.remove(&key);
                }
            }
        }
    }
}

/// A player's flamethrower sounds (`FlamethrowerSoundIdle`, `FlamethrowerSoundActive`).
pub fn flamethrower(host: &dyn ClientHost, player: PlayerRef) {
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
    set(host, player, Kind::FlamethrowerActive, active);
    set(host, player, Kind::FlamethrowerIdle, idling);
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
