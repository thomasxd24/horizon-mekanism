//! The industrial alarm (`TileEntityIndustrialAlarm`): while powered by redstone it is active,
//! lit at full brightness (`src/light.rs`), and sounds Mekanism's alarm.
//!
//! The server checks its power every three ticks (`delaySupplier`) and sets the `active` state.
//! Each client plays the alarm at the block while it is active (Mekanism's looping machine
//! sound, `withSound`): the clip again as soon as the last one ends, so an alarm that is turned
//! off, broken or unloaded falls silent within one clip (1.4 seconds).

use mod_api::{BlockEntityEvent, BlockEntityTickEvent, ClientHost, Compound, Host, LevelSide, Registrar, ServerHost, SoundPlay, SoundRef, SoundState};
use std::collections::HashMap;
use std::sync::Mutex;

pub const SOUND: &str = "mekanism:tile.machine.industrial_alarm";
/// `delaySupplier`: ticks between power checks.
pub const CHECK_TICKS: i64 = 3;

/// Each alarm's clip playing on this client, by position.
static PLAYING: Mutex<Option<HashMap<[i32; 3], SoundRef>>> = Mutex::new(None);

/// Whether an active alarm starts its clip again: when none plays (`state` of the last).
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
        let last = playing.get(&event.pos).and_then(|s| s.state(&*host));
        if !active {
            if let Some(s) = playing.remove(&event.pos) {
                s.stop(&*host);
            }
            return;
        }
        if replay(active, last) {
            let p = event.pos;
            let at = [f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.5, f64::from(p[2]) + 0.5];
            if let Some(s) = host.play_local_sound(&SoundPlay::at(SOUND, mod_api::SoundSource::Blocks, at), 0) {
                playing.insert(p, s);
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
    fn the_alarm_plays_again_once_its_clip_ends() {
        assert!(replay(true, None));
        assert!(replay(true, Some(SoundState::Stopped)));
        assert!(!replay(true, Some(SoundState::Playing)));
        assert!(!replay(true, Some(SoundState::Waiting)));
        assert!(!replay(false, None));
    }
}
