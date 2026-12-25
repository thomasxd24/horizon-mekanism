//! Plastic roads (`BlockPlasticRoad`): whatever stands on one is pushed along its motion.
//!
//! Mekanism does it in `stepOn`, on both sides. Horizon's `block_step_on` runs on the server only
//! and can't move the entity, but `entity_inside` can on both, and vanilla runs the two one after
//! the other (`Entity.applyEffectsFromBlocks`). So the roads are 1/1024 block low for entities
//! (`collision_context_shapes`, tools/convert.py), which puts whoever stands on one just inside
//! it; for all else (what stands on the road, what it holds up) they are full cubes.

use mod_api::{BlockState, EntityInsideEvent, EntityWrite, Host, HostBlockStates, InsideEffect, LevelHost, LevelRandomHost, ServerHost, StateCollision};
use std::collections::HashMap;
use std::sync::Mutex;

/// `BlockPlasticRoad.stepOn`'s boost times the road's friction (vanilla's 0.6).
const PUSH: f64 = 1.6 * 0.6_f32 as f64;
/// How far under the road's top the feet of what stands on it are, at most.
const SINK: f64 = 0.01;

struct Road;

/// Whether each state met next to a road holds nothing up; `None` until [`tick`] looked it up, as
/// the level of `entity_inside` can't tell collision shapes.
static OPEN: Mutex<Option<HashMap<BlockState, Option<bool>>>> = Mutex::new(None);

/// Whether the block at `pos` holds nothing up. Air until its state was looked up.
fn open(host: &dyn LevelHost, pos: [i32; 3]) -> bool {
    let Some(state) = host.block_state(pos) else { return true };
    let mut known = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    known.get_or_insert_default().entry(state).or_insert(None).unwrap_or_else(|| matches!(host.state_block(state), None | Some("minecraft:air" | "minecraft:cave_air" | "minecraft:void_air")))
}

/// Looks up the states [`open`] met first since the last tick.
pub fn tick(host: &dyn Host) {
    let mut known = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    for (state, open) in known.iter_mut().flatten().filter(|(_, open)| open.is_none()) {
        *open = Some(match host.block_states().collision(*state) {
            Some(StateCollision::Fixed(boxes) | StateCollision::Contextual(boxes)) => boxes.is_empty(),
            _ => false,
        });
    }
}

/// Who was inside a road since the last server tick, by dimension.
static BURIED: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());

/// `LivingEntity.baseTick`'s wall damage for the roads. They are no wall to the game
/// (`#minecraft:causes_suffocation` leaves them out): standing just inside one, a player would be
/// pushed to its free side (`LocalPlayer.moveTowardsClosestSpace`).
pub fn suffocate(host: &mut dyn ServerHost) {
    let mut buried = std::mem::take(&mut *BURIED.lock().unwrap_or_else(|e| e.into_inner()));
    buried.sort_unstable();
    buried.dedup();
    for (dimension, id) in buried {
        let Some(entity) = host.entity(id) else { continue };
        let Some(eye) = entity.eye_position(&*host) else { continue };
        let at = eye.map(|v| v.floor() as i32);
        let road = host.level(&dimension).and_then(|l| l.block_state(&*host, at)).is_some_and(|s| s.block().id(&*host).ends_with("_plastic_road"));
        if road {
            let _ = entity.hurt(host, "minecraft:in_wall", 1.0, None, None);
        }
    }
}

/// The push `stepOn` gives along the motion; to the south when there is none (`atan2(0, 0)`).
fn push(velocity: [f64; 3]) -> [f64; 3] {
    let a = velocity[0].atan2(velocity[2]);
    [a.sin() * PUSH, 0.0, a.cos() * PUSH]
}

/// Whether an entity with its feet at `at` stands on the road at `pos` rather than on another
/// block (`Entity.getOnPosLegacy`): over it, or past the edge of it with no nearer block to stand
/// on. `open` tells whether a block holds nothing up.
fn stands_on(at: [f64; 3], pos: [i32; 3], open: impl Fn([i32; 3]) -> bool) -> bool {
    let depth = f64::from(pos[1] + 1) - at[1];
    if !(0.0..SINK).contains(&depth) {
        return false;
    }
    let (x, z) = (at[0].floor() as i32, at[2].floor() as i32);
    if (x, z) == (pos[0], pos[2]) {
        return true;
    }
    // The sweep also meets the roads crossed on the way here.
    if (pos[0] - x).abs() > 1 || (pos[2] - z).abs() > 1 {
        return false;
    }
    let far = |x: i32, z: i32| (f64::from(x) + 0.5 - at[0]).powi(2) + (f64::from(z) + 0.5 - at[2]).powi(2);
    let own = far(pos[0], pos[2]);
    (-1..=1).flat_map(|dx| (-1..=1).map(move |dz| (x + dx, z + dz))).all(|(x, z)| (x, z) == (pos[0], pos[2]) || far(x, z) > own || open([x, pos[1], z]))
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for Road {
    fn entity_inside(&self, host: &mut dyn LevelRandomHost, event: &mut EntityInsideEvent<'_>) {
        let Some(entity) = host.swept_entity() else { return };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        if entity.living && !host.is_client_side() && entity.position[1] < f64::from(pos[1] + 1) - SINK {
            // One it doesn't stand on: it is in the road.
            BURIED.lock().unwrap_or_else(|e| e.into_inner()).push((event.dimension.to_owned(), event.entity as u32));
        }
        if stands_on(entity.position, pos, |p| open(host, p)) {
            event.effects.run_before(InsideEffect::Freeze, EntityWrite::Push(push(entity.velocity)));
        }
    }
}

/// The 18 coloured roads, `mekanismadditions:<colour>_plastic_road`.
pub fn ids() -> impl Iterator<Item = String> {
    crate::transporters::COLORS.iter().map(|(colour, _)| format!("mekanismadditions:{colour}_plastic_road"))
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    for id in ids() {
        let key = r.block_key(&id);
        crate::own_block_part(r, key, Road);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_road_colour_is_a_block_the_mod_makes() {
        let blocks = include_str!("generated/blocks.json");
        let roads: Vec<String> = ids().collect();
        assert_eq!(roads.len(), 18);
        for id in &roads {
            assert!(blocks.contains(&format!("\"{id}\": \"plastic_road\"")), "{id}");
        }
        assert_eq!(blocks.matches("\"plastic_road\"").count(), roads.len());
    }

    #[test]
    fn a_road_pushes_along_the_motion() {
        let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6);
        assert!(near(push([0.1, -0.08, 0.0]), [0.96, 0.0, 0.0]));
        assert!(near(push([0.0, 0.0, -0.3]), [0.0, 0.0, -0.96]));
        assert!(near(push([0.0; 3]), [0.0, 0.0, 0.96]), "standing still: to the south, as in Mekanism");
        let diagonal = push([0.2, 0.0, 0.2]);
        assert!((diagonal[0].hypot(diagonal[2]) - 0.96).abs() < 1e-6 && (diagonal[0] - diagonal[2]).abs() < 1e-9);
    }

    #[test]
    fn one_road_pushes_at_a_time() {
        let feet = 64.0 - 1.0 / 1024.0;
        let solid = |_: [i32; 3]| false;
        // Over the line between two roads: only the one under the middle.
        assert!(stands_on([0.9, feet, 0.5], [0, 63, 0], solid) && !stands_on([0.9, feet, 0.5], [1, 63, 0], solid));
        // Crossed on the way: neither the road just left nor one far back, even over air.
        assert!(!stands_on([0.5, feet, 1.5], [0, 63, 0], solid) && !stands_on([0.5, feet, 4.5], [0, 63, 0], |_| true));
        // Off the edge of a lone road, over air.
        assert!(stands_on([1.2, feet, 0.5], [0, 63, 0], |p| p != [0, 63, 0]));
        // Next to it, over a whole block, or in the air above.
        assert!(!stands_on([1.2, feet, 0.5], [0, 63, 0], solid) && !stands_on([0.5, 64.3, 0.5], [0, 63, 0], solid));
    }
}
