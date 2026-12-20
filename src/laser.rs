//! The laser and the laser amplifier (`TileEntityBasicLaser`, `TileEntityLaser`,
//! `TileEntityLaserAmplifier`, `TileEntityLaserReceptor`).
//!
//! A laser takes energy (80, four ticks of its use) and fires 20 a tick out of its front, up to
//! 64 blocks, at the first block in the way. A laser amplifier takes what lasers fire into it
//! (up to 5,000,000) and fires all it holds the same way each tick its redstone control lets it;
//! a sneaking configurator click steps that control through ignored, normal, inverted and pulse
//! (Mekanism sets it in the amplifier's screen). Entities in the beam are set on fire and hurt,
//! half a heart for every 2,500 it carries, each taking from the beam what it took in damage.
//! What is left hits the block: an amplifier takes what fits, a fusion reactor's laser focus
//! matrix takes it all as heat, and any other block is dug once 100,000 per point of hardness
//! has hit it, dropping as to an atomic disassembler. No beam is drawn.

use mod_api::{BlockEntityEvent, BlockEntityTickEvent, BlockKey, Compound, Direction, Host, InteractionResult, LevelRef, LevelSide, ModEnergyBuffer, Registrar, ServerHost, Tag};
use std::sync::OnceLock;

/// `usage.laser`, and the storage machines get: four ticks of it (`AttributeEnergy`).
pub const LASER_USAGE: i64 = 20;
pub const LASER_STORAGE: i64 = LASER_USAGE * 4;
/// `storage.laserAmplifier`.
pub const AMPLIFIER_STORAGE: i64 = 5_000_000;
/// `general.laserRange`.
pub const RANGE: i32 = 64;
/// `general.laserEnergyPerHardness`, `general.laserEnergyPerDamage`.
pub const ENERGY_PER_HARDNESS: f64 = 100_000.0;
pub const ENERGY_PER_DAMAGE: f64 = 2_500.0;
/// `RedstoneControl`, in Mekanism's order.
const CONTROLS: [&str; 4] = ["disabled", "high", "low", "pulse"];

struct Keys {
    laser: BlockKey,
    amplifier: BlockKey,
    air: [BlockKey; 3],
    disassembler: mod_api::ItemKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

/// Whether `block` is the laser amplifier (its redstone control rides on configuration cards).
pub fn is_amplifier(block: mod_api::BlockKey) -> bool {
    KEYS.get().is_some_and(|k| k.amplifier == block)
}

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

/// `getEnergyScale`: the beam's width, 0.1 to 0.6.
pub fn beam_width(energy: i64) -> f64 {
    (energy as f64 / LASER_USAGE as f64 / 10.0).min(0.6)
}

/// The box the beam fills from `from` to `to` (`getLaserBox`).
fn beam_box(facing: Direction, from: [f64; 3], to: [f64; 3], width: f64) -> ([f64; 3], [f64; 3]) {
    let axis = facing.normal().iter().position(|v| *v != 0).unwrap_or(0);
    let mut min = [0.0; 3];
    let mut max = [0.0; 3];
    for i in 0..3 {
        let grow = if i == axis { 0.0 } else { width / 2.0 };
        min[i] = from[i].min(to[i]) - grow;
        max[i] = from[i].max(to[i]) + grow;
    }
    (min, max)
}

/// Fires `energy` out of the front of the laser at `pos` (`TileEntityBasicLaser.fireLaser`),
/// keeping its digging in `nbt`.
fn fire(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], facing: Direction, energy: i64, nbt: &mut Compound) {
    let Some(keys) = KEYS.get() else { return };
    let n = facing.normal();
    let centre = |p: [i32; 3]| [f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.5, f64::from(p[2]) + 0.5];
    let along = |d: f64| {
        let c = centre(pos);
        [c[0] + f64::from(n[0]) * d, c[1] + f64::from(n[1]) * d, c[2] + f64::from(n[2]) * d]
    };
    let from = along(0.501);
    let mut hit = None;
    for i in 1..=RANGE {
        let at = [pos[0] + n[0] * i, pos[1] + n[1] * i, pos[2] + n[2] * i];
        let Some(block) = level.block(&*host, at) else { break };
        if !keys.air.contains(&block) {
            hit = Some((at, block, i));
            break;
        }
    }
    let to = hit.map_or_else(|| along(0.501 + f64::from(RANGE) - 0.002), |(_, _, i)| along(f64::from(i) - 0.5));
    // Entities in the beam, nearest first.
    let mut remaining = energy;
    let (min, max) = beam_box(facing, from, to, beam_width(energy));
    let mut entities: Vec<(f64, mod_api::EntityRef)> = level
        .entities_in(&*host, min, max)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| {
            let p = e.position(&*host)?;
            Some(((0..3).map(|i| (p[i] - from[i]).powi(2)).sum::<f64>(), e))
        })
        .collect();
    entities.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, e) in entities {
        // Worn MekaSuit pieces with a laser dissipation unit soak up part of the beam and let part
        // through (`ILaserDissipation`).
        let living = host.living(e);
        let (dissipation, refraction) = living.map_or((0.0, 0.0), |l| crate::mekasuit::laser_shares(&*host, l));
        if dissipation > 0.0 {
            remaining = (remaining as f64 * (1.0 - dissipation.min(1.0))) as i64;
            if remaining == 0 {
                break;
            }
        }
        let value = remaining as f64 / ENERGY_PER_DAMAGE;
        let mut damage = (remaining as f64 * (1.0 - refraction.min(1.0)) / ENERGY_PER_DAMAGE) as f32;
        if damage <= 0.0 {
            if refraction > 0.0 {
                continue;
            }
            break;
        }
        if e.fire_immune(&*host) == Some(false) {
            let _ = e.set_remaining_fire_ticks(host, value as i32);
        }
        let health = living.and_then(|l| l.health(&*host));
        if e.hurt(host, "mekanism:laser", damage, None, None) == Some(true) {
            if let (Some(l), Some(before)) = (living, health) {
                let after = l.health(&*host).unwrap_or(0.0);
                damage = (before - after).clamp(0.0, damage);
                // A player hurt (or killed) by the laser: `mekanism:damage` (laser_death).
                if let Some(uuid) = e.uuid(host).filter(|u| host.player(*u).is_some()) {
                    let killed = after <= 0.0 || e.is_alive(&*host) == Some(false);
                    crate::advancements::fire_damage(host, uuid, "mekanism:laser", killed);
                }
            }
            remaining = (remaining - (ENERGY_PER_DAMAGE * f64::from(damage)) as i64).max(0);
            if remaining == 0 {
                break;
            }
        }
    }
    let Some((at, block, _)) = hit.filter(|_| remaining > 0) else {
        nbt.remove(&"digging".into());
        return;
    };
    let digging = match nbt.get(&"digging".into()) {
        Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
        _ => None,
    };
    let mut progress = match nbt.get(&"dig_progress".into()) {
        Some(Tag::Long(v)) if digging == Some(at) => *v,
        _ => 0,
    };
    if block == keys.amplifier {
        let Some(be) = host.block_entity(level, at) else { return };
        let data = be.data(&*host).unwrap_or_default();
        let now = crate::power::energy_of(&data);
        let went = remaining.min(AMPLIFIER_STORAGE - now).max(0);
        if went > 0 {
            let mut patch = Compound::new();
            crate::power::set_energy(&mut patch, now + went);
            let _ = be.merge_data(host, patch);
        }
    } else if crate::fusion::receive_laser(host, level, at, remaining as u64).is_none() {
        // Any other block is dug (`aestheticWorldDamage`, on by default).
        let hardness = level.block_state(&*host, at).and_then(|state| mod_api::HostBlockStates::block_states(&*host).destroy_speed(state)).unwrap_or(-1.0);
        if hardness >= 0.0 {
            progress += remaining;
            if progress as f64 >= f64::from(hardness) * ENERGY_PER_HARDNESS {
                let tool = mod_api::ItemStack::of(keys.disassembler);
                let _ = level.destroy_block(host, at, true, Some(&tool), false);
                progress = 0;
            }
        }
    }
    nbt.insert("digging".into(), Tag::IntArray(vec![at[0], at[1], at[2]]));
    nbt.insert("dig_progress".into(), Tag::Long(progress));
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
            fire(host, level, pos, facing, firing, &mut event.entity.nbt);
        } else if event.entity.nbt.remove(&"digging".into()).is_some() {
            // Digging starts over once the laser stops.
            *event.reply = mod_api::BlockEntityTickReply::Changed;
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
        // Mekanism digs with a charged atomic disassembler, which is right for every block; the
        // port's disassembler is a plain item, so a netherite pickaxe stands in.
        disassembler: r.item_key("minecraft:netherite_pickaxe"),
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

    #[test]
    fn the_beam_widens_with_its_energy_and_spans_its_length() {
        assert!((beam_width(20) - 0.1).abs() < 1e-9);
        assert!((beam_width(5_000_000) - 0.6).abs() < 1e-9);
        let (min, max) = beam_box(Direction::South, [0.5, 0.5, 1.001], [0.5, 0.5, 5.0], 0.2);
        assert_eq!((min, max), ([0.4, 0.4, 1.001], [0.6, 0.6, 5.0]));
    }
}
