//! Moving energy: universal cables, energy cubes and the simple generators (heat, solar,
//! advanced solar, wind).
//!
//! Every holder keeps its joules in its block entity's `energy` field, the buffer Horizon's
//! `ENERGY` capability reads and fills, so Mekanism's blocks and other mods' meet through it.
//! Mekanism joins cables into networks that share one buffer; here each cable keeps its own and
//! passes energy on each tick (to non-cables freely, to cables down the gradient), which carries
//! power along a line of cables without a network object.

use crate::energy::{self, ENERGY_CUBES};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, Compound, Direction, Host, HostTransaction, LevelRef, LevelSide,
    ModEnergyBuffer, Registrar, ServerHost, Tag, ENERGY,
};
use std::sync::OnceLock;

static CABLES: OnceLock<Vec<BlockKey>> = OnceLock::new();
static LAVA: OnceLock<BlockKey> = OnceLock::new();

pub(crate) fn energy_of(nbt: &Compound) -> i64 {
    match nbt.get(&"energy".into()) {
        Some(Tag::Int(v)) => i64::from(*v),
        Some(Tag::Long(v)) => *v,
        _ => 0,
    }
}

pub(crate) fn set_energy(nbt: &mut Compound, value: i64) {
    nbt.insert("energy".into(), Tag::Int(energy::clamp_i32(value)));
}

fn offset(pos: [i32; 3], side: Direction) -> [i32; 3] {
    let n = side.normal();
    [pos[0] + n[0], pos[1] + n[1], pos[2] + n[2]]
}

fn direction(name: &str) -> Option<Direction> {
    Some(match name {
        "down" => Direction::Down,
        "up" => Direction::Up,
        "north" => Direction::North,
        "south" => Direction::South,
        "west" => Direction::West,
        "east" => Direction::East,
        _ => return None,
    })
}

/// How much each receiver may take: a receiver that is a cable takes only half the difference
/// (so two cables settle instead of passing the same joules back and forth), others what fits.
pub fn plan_push(budget: i64, mine: i64, receivers: &[(bool, i64, i64)]) -> Vec<i64> {
    // (is_cable, amount, room)
    let limits: Vec<i64> = receivers
        .iter()
        .map(|&(cable, amount, room)| if cable { ((mine - amount) / 2).clamp(0, room) } else { room.max(0) })
        .collect();
    let mut out = vec![0; receivers.len()];
    let mut left = budget.max(0);
    // Hand out evenly, then give what a full receiver couldn't take to the others.
    loop {
        let open: Vec<usize> = (0..out.len()).filter(|&i| out[i] < limits[i]).collect();
        if open.is_empty() || left == 0 {
            break;
        }
        let shares = energy::split_evenly(left, open.len());
        let mut gave = 0;
        for (i, share) in open.into_iter().zip(shares) {
            let take = share.min(limits[i] - out[i]);
            out[i] += take;
            gave += take;
        }
        if gave == 0 {
            break;
        }
        left -= gave;
    }
    out
}

/// Pushes up to `max_out` of `stored` into the energy handlers on `sides`; returns what left.
pub(crate) fn push(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], stored: i64, max_out: i64) -> i64 {
    let budget = stored.min(max_out);
    if budget <= 0 {
        return 0;
    }
    let cables = CABLES.get().map(Vec::as_slice).unwrap_or(&[]);
    let mut targets = Vec::new();
    for &side in sides {
        let at = offset(pos, side);
        let Some(cap) = level.capability(host, &ENERGY, at, Some(side.opposite())) else { continue };
        let is_cable = level.block(host, at).is_some_and(|b| cables.contains(&b));
        let amount = i64::from(cap.amount(host));
        let room = i64::from(cap.capacity(host)) - amount;
        targets.push((cap, is_cable, amount, room));
    }
    if targets.is_empty() {
        return 0;
    }
    let plan = plan_push(budget, stored, &targets.iter().map(|t| (t.1, t.2, t.3)).collect::<Vec<_>>());
    let mut moved = 0;
    for ((cap, ..), amount) in targets.iter().zip(plan) {
        if amount <= 0 {
            continue;
        }
        let amount = amount.min(i64::from(u32::MAX)) as u32;
        let inserted: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert(h, tx, amount)));
        moved += i64::from(inserted.unwrap_or(0));
    }
    moved
}

fn level_of(host: &dyn Host) -> Option<LevelRef> {
    host.level(host.dimension())
}

/// A block entity part that holds energy and pushes it on.
struct Holder {
    kind: HolderKind,
    capacity: i64,
}

#[derive(Clone, Copy)]
enum HolderKind {
    Cable { rate: i64 },
    Cube { output: i64, creative: bool },
    Solar { max: i64 },
    Wind,
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for Holder {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Holder {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        set_energy(&mut nbt, if matches!(self.kind, HolderKind::Cube { creative: true, .. }) { self.capacity } else { 0 });
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = level_of(host) else { return };
        let pos = event.pos;
        let before = energy_of(&event.entity.nbt);
        let mut stored = before;
        let (sides, rate): (Vec<Direction>, i64) = match self.kind {
            HolderKind::Cable { rate } => (Direction::ALL.to_vec(), rate),
            HolderKind::Cube { output, creative } => {
                if creative {
                    stored = self.capacity;
                }
                let facing = level.block_property(host, pos, "facing").and_then(|f| direction(&f)).unwrap_or(Direction::North);
                (crate::sides::cube_out_sides(&event.entity.nbt, facing), output)
            }
            HolderKind::Solar { max } => {
                stored += solar_production(host, level, pos, max);
                (generator_sides(host, level, pos), self.capacity)
            }
            HolderKind::Wind => {
                stored += wind_production(host, level, pos);
                (generator_sides(host, level, pos), self.capacity)
            }
        };
        stored = stored.min(self.capacity);
        let moved = push(host, level, pos, &sides, stored, rate);
        if !matches!(self.kind, HolderKind::Cube { creative: true, .. }) {
            stored -= moved;
        }
        if matches!(self.kind, HolderKind::Cube { .. }) {
            // `TileEntityEnergyCube.getRedstoneLevel`.
            crate::comparator::report(host, level, pos, crate::comparator::from_contents(stored.max(0) as u128, self.capacity.max(0) as u128));
        }
        if stored == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            set_energy(&mut event.entity.nbt, stored);
        }
    }
}

/// Generators give energy out of their back (Mekanism's `RelativeSide.BACK` default), or any
/// side when the block has no facing.
fn generator_sides(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Vec<Direction> {
    match level.block_property(host, pos, "facing").and_then(|f| direction(&f)) {
        Some(front) => vec![front.opposite()],
        None => Direction::ALL.to_vec(),
    }
}

/// Whether a solar panel at `pos` sees the sun: open sky above it in the day
/// (`WorldUtils.canSeeSun`, here by the time of day rather than the sky's darkness).
pub(crate) fn sees_sun(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    level.can_see_sky(host, [pos[0], pos[1] + 1, pos[2]]) == Some(true) && level.day_time(host).is_some_and(|t| sun_brightness(t) > 0.0)
}

/// `LightLevelUtils.getSunBrightness`, from the time of day: 1 at noon, 0 at night.
pub fn sun_brightness(day_time: i64) -> f64 {
    // Vanilla's celestial angle with the day starting at 6:00 (time 0).
    let t = (day_time.rem_euclid(24_000) as f64) / 24_000.0 - 0.25;
    let angle = t.rem_euclid(1.0);
    let smooth = 1.0 - ((angle * std::f64::consts::PI).cos() + 1.0) / 2.0;
    let celestial = angle + (smooth - angle) / 3.0;
    let brightness = (celestial * std::f64::consts::TAU).cos() * 2.0 + 0.5;
    brightness.clamp(0.0, 1.0)
}

fn solar_production(host: &dyn Host, level: LevelRef, pos: [i32; 3], max: i64) -> i64 {
    let above = [pos[0], pos[1] + 1, pos[2]];
    if level.can_see_sky(host, above) != Some(true) {
        return 0;
    }
    let mut factor = level.day_time(host).map_or(0.0, sun_brightness);
    if level.is_raining(host) == Some(true) {
        // Mekanism's `SolarCheck` lowers output in rain (to 20% outside dry biomes).
        factor *= 0.2;
    }
    (max as f64 * factor) as i64
}

pub fn heat_production(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> i64 {
    const LAVA_PER_SIDE: i64 = 7;
    const NETHER: i64 = 10;
    let lava = LAVA.get().copied();
    let sides = Direction::ALL
        .iter()
        .filter(|&&side| lava.is_some() && level.block(host, offset(pos, side)) == lava)
        .count() as i64;
    let nether = if host.dimension() == "minecraft:the_nether" { NETHER } else { 0 };
    sides * LAVA_PER_SIDE + nether
}

/// `TileEntityWindGenerator`: more output higher up, between y 24 and the build limit.
pub fn wind_at(y: i32) -> i64 {
    const MIN: f64 = 1.0;
    const MAX: f64 = 5.0;
    const MIN_Y: f64 = 24.0;
    const MAX_Y: f64 = 320.0;
    let f = ((f64::from(y) - MIN_Y) / (MAX_Y - MIN_Y)).clamp(0.0, 1.0);
    (MIN + (MAX - MIN) * f).round() as i64
}

fn wind_production(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> i64 {
    // The wind generator is two blocks tall; it needs open sky above it.
    let top = [pos[0], pos[1] + 2, pos[2]];
    if level.can_see_sky(host, top) != Some(true) {
        return 0;
    }
    wind_at(pos[1])
}

pub fn register(r: &mut dyn Registrar) {
    let _ = LAVA.set(r.block_key("minecraft:lava"));
    let mut cable_keys = Vec::new();
    let mut holders: Vec<(String, &'static str, HolderKind, i64)> = Vec::new();
    for (tier, rate) in energy::CABLE_CAPACITY {
        let id = format!("mekanism:{tier}_universal_cable");
        cable_keys.push(r.block_key(&id));
        holders.push((id, "universal_cable", HolderKind::Cable { rate }, rate));
    }
    let _ = CABLES.set(cable_keys);
    for cube in ENERGY_CUBES {
        let id = format!("mekanism:{}_energy_cube", cube.name);
        let creative = cube.name == "creative";
        holders.push((id, "energy_cube", HolderKind::Cube { output: cube.output, creative }, cube.capacity));
    }
    holders.push(("mekanismgenerators:solar_generator".into(), "solar_generator", HolderKind::Solar { max: 2 }, 40));
    holders.push(("mekanismgenerators:advanced_solar_generator".into(), "advanced_solar_generator", HolderKind::Solar { max: 12 }, 240));
    holders.push(("mekanismgenerators:wind_generator".into(), "wind_generator", HolderKind::Wind, 200));

    for (id, family, kind, capacity) in holders {
        let block = r.block_key(&id);
        let capacity = capacity.min(i64::from(i32::MAX));
        let cap = energy::clamp_i32(capacity);
        // Cables and cubes take energy on every side (a cube's faces then follow its side
        // configuration, `sides::provide_cube_energy`); generators take none.
        let takes = !matches!(kind, HolderKind::Solar { .. } | HolderKind::Wind);
        r.block_energy(
            &block,
            ModEnergyBuffer {
                capacity: cap,
                max_insert: if takes { cap } else { 0 },
                max_extract: 0,
                insert_faces: [takes; 6],
                extract_faces: [false; 6],
                ..Default::default()
            },
        );
        let name = id.split(':').nth(1).unwrap_or(family);
        let ns = id.split(':').next().unwrap_or("mekanism");
        let type_id = format!("{ns}:{name}");
        let be = r.block_entity_type(&type_id).blocks(&[id.as_str()]).build();
        if matches!(kind, HolderKind::Cube { .. }) {
            crate::sides::provide_cube_energy(r, block, &be);
        }
        r.block_entity_part(&be, Holder { kind, capacity }).expect("mekanism energy type");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cables_settle_and_machines_fill() {
        // A cable with 100 next to an empty cable gives half the difference.
        assert_eq!(plan_push(100, 100, &[(true, 0, 1000)]), vec![50]);
        // Never uphill.
        assert_eq!(plan_push(100, 10, &[(true, 50, 1000)]), vec![0]);
        // A machine takes what fits; the rest goes to the other.
        assert_eq!(plan_push(100, 100, &[(false, 0, 10), (false, 0, 1000)]), vec![10, 90]);
        // Nothing more than the budget.
        assert_eq!(plan_push(30, 100, &[(false, 0, 1000), (false, 0, 1000)]).iter().sum::<i64>(), 30);
    }

    #[test]
    fn the_sun_rises_and_sets() {
        assert!((sun_brightness(6_000) - 1.0).abs() < 1e-9);
        assert_eq!(sun_brightness(18_000), 0.0);
        assert!(sun_brightness(1_000) > 0.5);
    }

    #[test]
    fn wind_grows_with_height() {
        assert_eq!(wind_at(0), 1);
        assert_eq!(wind_at(320), 5);
        assert!(wind_at(170) >= 2 && wind_at(170) <= 4);
    }
}
