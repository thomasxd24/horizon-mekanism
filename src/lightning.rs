//! The bolts of tools and modules (`PacketLightningRender`): the server tells the clients near by
//! where they are, and each draws them unless its `rendering.particle.toolAOE` or
//! `rendering.particle.magneticAttraction` option is off.
//!
//! Adapted: a bolt is electric sparks along its line, not `BoltRenderer`'s.

use mod_api::{LevelRef, ParticleKey, ParticleOptions, PayloadCodec, PayloadId, Registrar, ServerHost, ToClient};
use std::sync::{Mutex, OnceLock};

/// `LightningPreset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    MagneticAttraction,
    ToolAoe,
}

impl Preset {
    /// `shouldAdd`: the client's option.
    fn shown(self) -> bool {
        match self {
            Preset::MagneticAttraction => crate::config::client::RENDER_MAGNETIC_ATTRACTION_PARTICLES.get(),
            Preset::ToolAoe => crate::config::client::RENDER_TOOL_AOEPARTICLES.get(),
        }
    }

    fn sparks(self) -> usize {
        match self {
            Preset::MagneticAttraction => 2,
            Preset::ToolAoe => 4,
        }
    }
}

/// One bolt from `(x, y, z)` to `(tx, ty, tz)`.
#[derive(PayloadCodec)]
pub struct Bolt {
    magnet: bool,
    x: f64,
    y: f64,
    z: f64,
    tx: f64,
    ty: f64,
    tz: f64,
}

static TOKEN: OnceLock<ToClient<Bolt>> = OnceLock::new();
static SPARK: OnceLock<ParticleKey> = OnceLock::new();
/// Client: bolts received since the last tick.
static WAITING: Mutex<Vec<Bolt>> = Mutex::new(Vec::new());
/// No more bolts than this wait for a tick.
const MOST: usize = 1_024;
/// How far off a bolt is sent.
const RANGE: f64 = 64.0;

/// Server: shows a bolt to the players near it.
pub fn send(host: &mut dyn ServerHost, level: LevelRef, preset: Preset, from: [f64; 3], to: [f64; 3]) {
    let Some(token) = TOKEN.get() else { return };
    let bolt = Bolt { magnet: preset == Preset::MagneticAttraction, x: from[0], y: from[1], z: from[2], tx: to[0], ty: to[1], tz: to[2] };
    let _ = token.send_near(host, level, from, RANGE, None, &bolt);
}

/// `n` points spread evenly along a bolt.
fn points(from: [f64; 3], to: [f64; 3], n: usize) -> Vec<[f64; 3]> {
    (0..n).map(|i| (i as f64 + 0.5) / n as f64).map(|t| std::array::from_fn(|a| from[a] + (to[a] - from[a]) * t)).collect()
}

/// Client: draws the bolts received.
pub fn client_tick(host: &mut dyn mod_api::ClientHost) {
    let bolts = std::mem::take(&mut *WAITING.lock().unwrap());
    let Some(spark) = SPARK.get() else { return };
    for b in bolts {
        let preset = if b.magnet { Preset::MagneticAttraction } else { Preset::ToolAoe };
        if !preset.shown() {
            continue;
        }
        for p in points([b.x, b.y, b.z], [b.tx, b.ty, b.tz], preset.sparks()) {
            let _ = host.add_particle(&ParticleOptions::simple(*spark), p, [0.0; 3]);
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let _ = SPARK.set(r.particle_key("minecraft:electric_spark"));
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Bolt>(PayloadId("mekanism:lightning_render".into()), |value, _| {
        let mut waiting = WAITING.lock().unwrap();
        if waiting.len() < MOST {
            waiting.push(value);
        }
        Ok(())
    });
    let _ = TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparks_lie_along_the_bolt() {
        assert_eq!(points([0.0; 3], [4.0, 0.0, 8.0], 2), vec![[1.0, 0.0, 2.0], [3.0, 0.0, 6.0]]);
        assert!(Preset::ToolAoe.shown() && Preset::MagneticAttraction.shown());
    }
}
