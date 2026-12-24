//! The industrial alarm (`TileEntityIndustrialAlarm`): while powered by redstone it is active,
//! lit at full brightness (`src/light.rs`), and sounds Mekanism's alarm.
//!
//! The server checks its power every three ticks (`delaySupplier`) and sets the `active` state.
//! Each client loops the alarm at the block while it is active (Mekanism's looping machine
//! sound, `withSound`), and stops it once the alarm is turned off, broken or unloaded.

use mod_api::{BlockEntityEvent, BlockEntityTickEvent, ClientHost, Compound, Host, LevelSide, Registrar, ServerHost, SoundPlay, SoundRef, SoundState};
use std::collections::HashMap;
use std::sync::Mutex;

pub const SOUND: &str = "mekanism:tile.machine.industrial_alarm";
/// `delaySupplier`: ticks between power checks.
pub const CHECK_TICKS: i64 = 3;

/// An alarm's loop on this client, and the client ticks since its block last ticked.
struct Loop {
    sound: SoundRef,
    unseen: u8,
}

/// Each alarm's loop, by position.
static PLAYING: Mutex<Option<HashMap<[i32; 3], Loop>>> = Mutex::new(None);
/// Client ticks without a tick of its block after which a loop stops: the block is gone.
const UNSEEN_TICKS: u8 = 3;

/// Stops the loops of alarms that were broken or unloaded, once a client tick.
pub fn client_tick(host: &dyn ClientHost) {
    if let Some(playing) = PLAYING.lock().unwrap().as_mut() {
        playing.retain(|_, l| {
            l.unseen += 1;
            if l.unseen > UNSEEN_TICKS {
                l.sound.stop(host);
            }
            l.unseen <= UNSEEN_TICKS
        });
    }
}

/// Whether an active alarm starts its loop: when none plays (`state` of the last).
pub fn replay(active: bool, state: Option<SoundState>) -> bool {
    active && !matches!(state, Some(SoundState::Playing | SoundState::Waiting))
}

struct Alarm;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Alarm {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Alarm {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        if level.game_time(&*host).unwrap_or(0) % CHECK_TICKS != 0 {
            return;
        }
        let was = level.block_property(&*host, pos, "active").as_deref() == Some("true");
        let active = level.has_neighbor_signal(&*host, pos);
        if active != was {
            host.set_block_property(pos, "active", if active { "true" } else { "false" });
        }
    }

    fn block_entity_client_ticks(&self, _: &dyn ClientHost, event: &mut mod_api::BlockEntityClientTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_client_tick(&self, host: &mut dyn ClientHost, event: &mut mod_api::BlockEntityClientTickEvent<'_>) {
        let states = mod_api::HostBlockStates::block_states(&*host);
        let active = event.state.property(&states, "active").ok().flatten() == Some("true");
        let mut guard = PLAYING.lock().unwrap();
        let playing = guard.get_or_insert_with(HashMap::new);
        let last = playing.get_mut(&event.pos).and_then(|l| {
            l.unseen = 0;
            l.sound.state(&*host)
        });
        if !active {
            if let Some(l) = playing.remove(&event.pos) {
                l.sound.stop(&*host);
            }
            return;
        }
        if replay(active, last) {
            let p = event.pos;
            let at = [f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.5, f64::from(p[2]) + 0.5];
            let play = SoundPlay::at(SOUND, mod_api::SoundSource::Blocks, at).with_volume(crate::settings::base_volume(&*host)).looping(0);
            if let Some(sound) = host.play_local_sound(&play, 0) {
                playing.insert(p, Loop { sound, unseen: 0 });
            }
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let kind = r.block_entity_type(&crate::mek_id("industrial_alarm")).blocks(&["mekanism:industrial_alarm"]).build();
    r.block_entity_part(&kind, Alarm).expect("mekanism industrial alarm type");
    r.block_entity_part(&kind, crate::looks::AlarmLook).expect("mekanism industrial alarm look");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_alarm_starts_its_loop_when_none_plays() {
        assert!(replay(true, None));
        assert!(replay(true, Some(SoundState::Stopped)));
        assert!(!replay(true, Some(SoundState::Playing)));
        assert!(!replay(true, Some(SoundState::Waiting)));
        assert!(!replay(false, None));
    }
}
