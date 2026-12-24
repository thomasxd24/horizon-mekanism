//! Plastic roads (`BlockPlasticRoad`), as a block speed factor.
//!
//! Mekanism's `stepOn` pushes an entity on a road along its motion by `1.6 × friction` (0.96
//! blocks a tick) every tick. Horizon's `block_step_on` runs on the server only and can't move
//! the entity, so the roads instead give a speed factor (`block_speed_factor`, read on both
//! sides and on replayed ticks, as honey's 0.4 is). Vanilla multiplies the horizontal velocity by
//! the factor after each move, then by the ground drag (0.6 × 0.91), so the steady speed on the
//! ground is `acceleration / (1 − K × 0.546)`: it grows without bound at K = 1/0.546 ≈ 1.83.
//! [`SPEED_FACTOR`] is picked so a sprinting player's steady speed is close to Mekanism's:
//! measured in game (Nightly 4d72ee1), 27.2 m/s on a road against 5.6 on stone, where Mekanism's
//! push gives about 28.7. Walking comes out slower than Mekanism's (20.9 m/s measured against
//! about 27), and there is no push while standing still.

/// The roads' speed factor (vanilla blocks 1.0, honey 0.4).
pub const SPEED_FACTOR: f32 = 1.66;

struct Road;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Road {
    fn block_speed_factor(&self, _: &dyn mod_api::LoopContext, event: &mut mod_api::BlockSpeedFactorEvent) {
        event.factor = SPEED_FACTOR;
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

    /// Vanilla's ground drag a tick: the block's friction (0.6) times 0.91.
    const GROUND_DRAG: f64 = 0.6 * 0.91;

    /// Blocks a tick an entity accelerating by `acceleration` a tick on flat ground settles at, with
    /// the speed factor `factor` (vanilla `LivingEntity.travel` then `Entity.move`).
    fn steady_speed(acceleration: f64, factor: f64) -> f64 {
        let mut v = 0.0;
        let mut moved = 0.0;
        for _ in 0..2_000 {
            v += acceleration;
            moved = v;
            v *= factor * GROUND_DRAG;
        }
        moved
    }

    /// The same under Mekanism's `stepOn` push (`1.6 × 0.6` along the motion, after the move).
    fn mekanism_steady_speed(acceleration: f64) -> f64 {
        let mut v = 0.0;
        let mut moved = 0.0;
        for _ in 0..2_000 {
            v += acceleration;
            moved = v;
            v = (v + 1.6 * 0.6) * GROUND_DRAG;
        }
        moved
    }

    /// A sprinting player's ground acceleration (`0.1 × 1.3`), a walking one's (0.1).
    const SPRINT: f64 = 0.13;
    const WALK: f64 = 0.1;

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
    fn a_sprint_on_a_road_settles_near_mekanisms_speed() {
        let vanilla = steady_speed(SPRINT, 1.0) * 20.0;
        let road = steady_speed(SPRINT, f64::from(SPEED_FACTOR)) * 20.0;
        let mekanism = mekanism_steady_speed(SPRINT) * 20.0;
        assert!((vanilla - 5.73).abs() < 0.01, "{vanilla}");
        assert!((mekanism - 28.8).abs() < 0.1, "{mekanism}");
        assert!((road - mekanism).abs() / mekanism < 0.05, "road {road} m/s, Mekanism {mekanism} m/s");
        let walk = steady_speed(WALK, f64::from(SPEED_FACTOR)) * 20.0;
        assert!(walk > 4.0 * steady_speed(WALK, 1.0) * 20.0 && walk < mekanism_steady_speed(WALK) * 20.0, "{walk}");
    }

    #[test]
    fn the_factor_stays_below_where_speed_runs_away() {
        assert!(f64::from(SPEED_FACTOR) * GROUND_DRAG < 0.92, "{}", f64::from(SPEED_FACTOR) * GROUND_DRAG);
    }
}
