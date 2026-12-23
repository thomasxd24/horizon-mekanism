//! `PacketPortalFX`: 50 portal particles in each of two blocks (a spot and the one beside it,
//! above by default), shown where an entity arrives through a teleporter, a Meka-Tool teleport
//! lands and a portable teleporter leaves.
//!
//! Adapted: Mekanism's client spreads them evenly over each block (`random.nextFloat()`); the
//! server's particle request spreads them as a Gaussian round the block's middle, with the
//! even spread's deviation (1/√12 of a block), to the players within 32 blocks rather than
//! those tracking the block.

use mod_api::{LevelRef, ParticleKey, ParticleOptions, Registrar, ServerHost};
use std::sync::OnceLock;

static PORTAL: OnceLock<ParticleKey> = OnceLock::new();

/// Particles a block (`for (int i = 0; i < 50; i++)`).
pub const COUNT: i32 = 50;
/// The deviation of an even spread over one block.
pub const SPREAD: f64 = 0.288_675_134_594_812_9;

pub fn register(r: &mut dyn Registrar) {
    let _ = PORTAL.set(r.particle_key("minecraft:portal"));
}

/// The two blocks' middles: `pos` and the one `side` of it.
pub fn centres(pos: [i32; 3], side: [i32; 3]) -> [[f64; 3]; 2] {
    let mid = |p: [i32; 3]| p.map(|v| f64::from(v) + 0.5);
    [mid(pos), mid([pos[0] + side[0], pos[1] + side[1], pos[2] + side[2]])]
}

/// Sends the particles at `pos` and the block `side` of it (`[0, 1, 0]`: above).
pub fn send(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], side: [i32; 3]) {
    let Some(key) = PORTAL.get() else { return };
    let options = ParticleOptions::simple(*key);
    let _ = level.send_particles_at(host, &options, None, &centres(pos, side), [SPREAD; 3], 0.0, COUNT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_blocks_side_by_side() {
        assert_eq!(centres([1, 2, 3], [0, 1, 0]), [[1.5, 2.5, 3.5], [1.5, 3.5, 3.5]]);
        assert!((SPREAD - (1.0f64 / 12.0).sqrt()).abs() < 1e-12);
    }
}
