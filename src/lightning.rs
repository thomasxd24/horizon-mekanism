//! The bolts of tools and modules (`PacketLightningRender`): the server tells the clients near by
//! where they are, and each draws them (`bolts.rs`) unless its `rendering.particle.toolAOE` or
//! `rendering.particle.magneticAttraction` option is off.

use crate::bolts::{Bolt as Effect, ELECTRICITY, Glow, Strike};
use crate::sps_render::Rng;
use mod_api::{LevelRef, PayloadCodec, PayloadId, Registrar, ServerHost, ToClient};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// `LightningPreset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// The bolt of a pulled item, the item's entity id.
    MagneticAttraction(u32),
    ToolAoe,
}

impl Preset {
    /// `shouldAdd`: the client's option.
    fn shown(self) -> bool {
        match self {
            Preset::MagneticAttraction(_) => crate::config::client::RENDER_MAGNETIC_ATTRACTION_PARTICLES.get(),
            Preset::ToolAoe => crate::config::client::RENDER_TOOL_AOEPARTICLES.get(),
        }
    }

    /// `boltCreator`, with the packet's `segments`: 10 for tools, 4 a block of the way from the
    /// player's feet (the bolt starts 0.2 above them) for the magnet.
    fn bolt(self, from: [f64; 3], to: [f64; 3], rng: &mut Rng) -> Effect {
        let end = std::array::from_fn(|i| (to[i] - from[i]) as f32);
        let effect = Effect { start: [0.0; 3], end, segments: 10, count: 1, size: 0.015, lifespan: 12.0, delay: 0.0 };
        match self {
            Preset::MagneticAttraction(_) => {
                let way = (0..3).map(|i| (from[i] - if i == 1 { 0.2 } else { 0.0 } - to[i]).powi(2)).sum::<f64>().sqrt();
                // `SpawnFunction.noise(8, 4)`.
                Effect { segments: ((way * 4.0) as u32).max(1), size: 0.04, lifespan: 8.0, delay: 4.0 + 8.0 * rng.float(), ..effect }
            }
            Preset::ToolAoe => effect,
        }
    }
}

/// One bolt from `(x, y, z)` to `(tx, ty, tz)`, of the pulled item `item` or a tool (-1).
#[derive(PayloadCodec)]
pub struct Bolt {
    item: i64,
    x: f64,
    y: f64,
    z: f64,
    tx: f64,
    ty: f64,
    tz: f64,
}

static TOKEN: OnceLock<ToClient<Bolt>> = OnceLock::new();
/// Client: bolts received since the last frame.
static WAITING: Mutex<Vec<Bolt>> = Mutex::new(Vec::new());
/// No more bolts than this wait for a frame, or are sent for one use.
pub(crate) const MOST: usize = 1_024;
/// How far off a bolt is sent.
const RANGE: f64 = 64.0;
/// The quads left to these bolts in a view (4,096 for all effects drawn so).
const MOST_QUADS: usize = 3_000;

/// Server: shows a bolt to the players near it.
pub fn send(host: &mut dyn ServerHost, level: LevelRef, preset: Preset, from: [f64; 3], to: [f64; 3]) {
    let Some(token) = TOKEN.get() else { return };
    let item = if let Preset::MagneticAttraction(id) = preset { i64::from(id) } else { -1 };
    let bolt = Bolt { item, x: from[0], y: from[1], z: from[2], tx: to[0], ty: to[1], tz: to[2] };
    let _ = token.send_near(host, level, from, RANGE, None, &bolt);
}

#[derive(Default)]
struct Shown {
    strikes: Vec<Strike>,
    /// When each pulled item may have its next bolt (`BoltOwnerData`).
    ready: HashMap<u32, f64>,
    /// How many bolts were made, their seeds.
    made: u64,
}

impl Shown {
    /// `BoltRenderer.update` for one packet.
    fn take(&mut self, preset: Preset, from: [f64; 3], to: [f64; 3], now: f64) {
        // One far ahead is from another world's clock.
        self.ready.retain(|_, at| *at > now && *at <= now + 12.0);
        if matches!(preset, Preset::MagneticAttraction(id) if self.ready.contains_key(&id)) {
            return;
        }
        self.made = self.made.wrapping_add(1);
        let mut rng = Rng::new(self.made);
        let bolt = preset.bolt(from, to, &mut rng);
        if let Preset::MagneticAttraction(id) = preset {
            self.ready.insert(id, now + f64::from(bolt.delay));
        }
        self.strikes.push(Strike::new(from, &bolt, now, &mut rng));
    }
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

/// `submit_custom_geometry`: takes in the bolts received and draws those alive.
pub fn draw(host: &dyn mod_api::ClientHost, event: &mut mod_api::SubmitCustomGeometryEvent<'_>) {
    let now = event.view.game_time as f64 + f64::from(event.view.partial_tick);
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    let shown = shown.get_or_insert_default();
    for b in std::mem::take(&mut *WAITING.lock().unwrap_or_else(|e| e.into_inner())) {
        let preset = u32::try_from(b.item).map_or(Preset::ToolAoe, Preset::MagneticAttraction);
        if preset.shown() {
            shown.take(preset, [b.x, b.y, b.z], [b.tx, b.ty, b.tz], now);
        }
    }
    shown.strikes.retain(|s| s.alive(now));
    let mut quads = Vec::new();
    for s in &shown.strikes {
        s.quads(now, ELECTRICITY, &mut quads);
    }
    quads.truncate(MOST_QUADS);
    crate::bolts::draw(host, event.draw, Glow::Bolt, &quads);
}

pub fn register(r: &mut dyn Registrar) {
    let token = r.payload_handlers().registrar("2").play_to_client_typed::<Bolt>(PayloadId("mekanism:lightning_render".into()), |value, _| {
        let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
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
    fn a_pulled_item_waits_for_its_next_bolt() {
        let mut shown = Shown::default();
        let pull = |shown: &mut Shown, id, now| {
            let before = shown.strikes.len();
            shown.take(Preset::MagneticAttraction(id), [0.0; 3], [3.0, 0.0, 0.0], now);
            shown.strikes.len() > before
        };
        assert!(pull(&mut shown, 1, 100.0));
        assert!(pull(&mut shown, 2, 100.0), "another item in the same tick");
        assert!(!pull(&mut shown, 1, 103.0));
        assert!(pull(&mut shown, 1, 112.5), "the wait is over");
        shown.take(Preset::ToolAoe, [0.0; 3], [1.0; 3], 112.5);
        shown.take(Preset::ToolAoe, [0.0; 3], [1.0; 3], 112.5);
        assert_eq!(shown.strikes.len(), 5, "a tool's bolts never wait");
        assert!(shown.strikes[0].alive(107.0) && !shown.strikes[0].alive(108.0));
    }

    #[test]
    fn presets_follow_mekanism() {
        assert!(Preset::ToolAoe.shown() && Preset::MagneticAttraction(1).shown());
        let mut rng = Rng::new(1);
        let tool = Preset::ToolAoe.bolt([0.0; 3], [9.0; 3], &mut rng);
        assert_eq!((tool.segments, tool.size, tool.lifespan, tool.delay), (10, 0.015, 12.0, 0.0));
        let magnet = Preset::MagneticAttraction(1).bolt([0.0, 0.2, 0.0], [2.6, 0.0, 0.0], &mut rng);
        assert_eq!((magnet.segments, magnet.size, magnet.lifespan), (10, 0.04, 8.0));
        assert!((4.0..=12.0).contains(&magnet.delay));
        assert_eq!(Preset::MagneticAttraction(1).bolt([0.0, 0.2, 0.0], [0.1, 0.0, 0.0], &mut rng).segments, 1);
    }
}
