//! The laser and the laser amplifier (`TileEntityBasicLaser`, `TileEntityLaser`,
//! `TileEntityLaserAmplifier`, `TileEntityLaserReceptor`).
//!
//! A laser takes energy (80, four ticks of its use) and fires 20 a tick out of its front, up to
//! 64 blocks, at the first block in the way. A laser amplifier takes what lasers fire into it
//! (up to 5,000,000) and fires all it holds the same way each tick its redstone control lets it;
//! a sneaking configurator click steps that control through ignored, normal, inverted and pulse
//! (Mekanism sets it in the amplifier's screen). An amplifier hit takes what fits; a fusion
//! reactor's laser focus matrix takes it all as heat. Other blocks stop the beam without being
//! broken, entities in the way aren't hurt, and no beam is drawn.

use mod_api::{BlockEntityEvent, BlockEntityTickEvent, BlockKey, Compound, Direction, Host, InteractionResult, LevelRef, LevelSide, ModEnergyBuffer, Registrar, ServerHost, Tag};
use std::sync::OnceLock;

/// `usage.laser`, and the storage machines get: four ticks of it (`AttributeEnergy`).
pub const LASER_USAGE: i64 = 20;
pub const LASER_STORAGE: i64 = LASER_USAGE * 4;
/// `storage.laserAmplifier`.
pub const AMPLIFIER_STORAGE: i64 = 5_000_000;
/// `general.laserRange`.
pub const RANGE: i32 = 64;
/// `RedstoneControl`, in Mekanism's order.
const CONTROLS: [&str; 4] = ["disabled", "high", "low", "pulse"];

struct Keys {
    laser: BlockKey,
    amplifier: BlockKey,
    air: [BlockKey; 3],
}

static KEYS: OnceLock<Keys> = OnceLock::new();

/// Whether an amplifier with redstone control `control` may fire (`canFunction`).
pub fn can_fire(control: &str, powered: bool, was_powered: bool) -> bool {
    match control {
        "high" => powered,
        "low" => !powered,
        "pulse" => powered && !was_powered,
        _ => true,
    }
}

fn text(data: &Compound, key: &str) -> Option<String> {
    match data.get(&key.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// Fires `energy` out of the front of the laser at `pos`; returns what was taken by what it hit.
fn fire(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], facing: Direction, energy: i64) -> i64 {
    let Some(keys) = KEYS.get() else { return 0 };
    let n = facing.normal();
    for i in 1..=RANGE {
        let at = [pos[0] + n[0] * i, pos[1] + n[1] * i, pos[2] + n[2] * i];
        let Some(block) = level.block(&*host, at) else { return 0 };
        if keys.air.contains(&block) {
            continue;
        }
        if block == keys.amplifier {
            let Some(be) = host.block_entity(level, at) else { return 0 };
            let data = be.data(&*host).unwrap_or_default();
            let now = crate::power::energy_of(&data);
            let went = energy.min(AMPLIFIER_STORAGE - now).max(0);
            if went > 0 {
                let mut patch = Compound::new();
                crate::power::set_energy(&mut patch, now + went);
                let _ = be.merge_data(host, patch);
            }
            return went;
        }
        return crate::fusion::receive_laser(host, level, at, energy.max(0) as u64).map_or(0, |v| v as i64);
    }
    0
}

struct Laser;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Laser {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Laser {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = matches!(event.block, "mekanism:laser" | "mekanism:laser_amplifier");
    }

    /// A laser fires 20 a tick when it has it; an amplifier fires all it holds when its
    /// redstone control lets it (`TileEntityBasicLaser.onUpdateServer`).
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let Some(keys) = KEYS.get() else { return };
        let pos = event.pos;
        let Some(facing) = level.block_property(&*host, pos, "facing").and_then(|f| crate::transfer::direction(&f)) else { return };
        let stored = crate::power::energy_of(&event.entity.nbt);
        let amplifier = level.block(&*host, pos) == Some(keys.amplifier);
        let firing = if amplifier {
            let control = text(&event.entity.nbt, "redstone_control").unwrap_or_else(|| CONTROLS[0].into());
            let powered = level.has_neighbor_signal(&*host, pos);
            let was = matches!(event.entity.nbt.get(&"powered".into()), Some(Tag::Byte(1)));
            if was != powered {
                event.entity.nbt.insert("powered".into(), Tag::Byte(i8::from(powered)));
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
            if can_fire(&control, powered, was) { stored.clamp(0, AMPLIFIER_STORAGE) } else { 0 }
        } else if stored >= LASER_USAGE {
            LASER_USAGE
        } else {
            0
        };
        if firing > 0 {
            crate::power::set_energy(&mut event.entity.nbt, stored - firing);
            *event.reply = mod_api::BlockEntityTickReply::Changed;
            fire(host, level, pos, facing, firing);
        }
    }
}

/// A sneaking configurator click in a configurating mode on an amplifier steps its redstone
/// control and says it.
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let keys = KEYS.get()?;
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    if player.entity().is_shift_key_down(&*host) != Some(true) || level.block(&*host, pos) != Some(keys.amplifier) {
        return None;
    }
    let be = host.block_entity(level, pos)?;
    let data = be.data(&*host).unwrap_or_default();
    let now = text(&data, "redstone_control").unwrap_or_else(|| CONTROLS[0].into());
    let next = CONTROLS[(CONTROLS.iter().position(|c| *c == now).unwrap_or(0) + 1) % CONTROLS.len()];
    let mut patch = Compound::new();
    patch.insert("redstone_control".into(), Tag::String(next.into()));
    be.merge_data(host, patch).ok()?;
    crate::configurator::actionbar(host, player, &format!("{{\"translate\":\"redstone_control.mekanism.{next}\",\"color\":\"gray\"}}"));
    Some(InteractionResult::Success)
}

pub fn register(r: &mut dyn Registrar) {
    let keys = Keys {
        laser: r.block_key("mekanism:laser"),
        amplifier: r.block_key("mekanism:laser_amplifier"),
        air: [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")],
    };
    // Lasers take energy from any side (Mekanism: the back only); amplifiers take only beams
    // and give to cables on every side.
    r.block_energy(
        &keys.laser,
        ModEnergyBuffer { capacity: LASER_STORAGE as i32, max_insert: LASER_STORAGE as i32, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() },
    );
    r.block_energy(
        &keys.amplifier,
        ModEnergyBuffer {
            capacity: AMPLIFIER_STORAGE as i32,
            max_insert: 0,
            max_extract: AMPLIFIER_STORAGE as i32,
            insert_faces: [false; 6],
            extract_faces: [true; 6],
            ..Default::default()
        },
    );
    let _ = KEYS.set(keys);
    for name in ["laser", "laser_amplifier"] {
        let id = format!("mekanism:{name}");
        let kind = r.block_entity_type(name).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, Laser).expect("mekanism laser type");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amplifiers_fire_as_their_redstone_control_says() {
        assert!(can_fire("disabled", false, false));
        assert!(can_fire("high", true, true) && !can_fire("high", false, false));
        assert!(can_fire("low", false, true) && !can_fire("low", true, false));
        assert!(can_fire("pulse", true, false) && !can_fire("pulse", true, true));
        assert_eq!(LASER_STORAGE, 80);
    }
}
