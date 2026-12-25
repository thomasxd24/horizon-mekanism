//! The SPS's effects (`RenderSPS`, `SPSOrbitEffect`, `BoltEffect`): while it processes, an
//! energy core at the centre (`render/energy_effect.png`, 4 × 4 frames, one a tick, as big as
//! `lerpEnergy(0.1, 4)`), while it takes energy small orbs circling the centre
//! (`render/sps_orbit_effect.png`, `lerpEnergy(10, 120)` of them, each turning at
//! `log10(received)` degrees a tick about its own axis) and bolts from the centre to random
//! points on the inner walls (a chance of `lerpEnergy(0.01, 0.4)` a tick, 8 ticks each), and
//! from every coil that got energy this tick an electric bolt to the centre (`1 + (level - 1)
//! / 2` of them, `0.01 × level` wide, a new one every 4 ticks living 8). `energyScale` is
//! `clamp((log10(processed) + 2) / 4, 0, 1)`.
//!
//! The SPS keeper (the casing that keeps its state, `sps.rs`) sends its clients what to show
//! ([`Fx`], in its update tag). While it is in view its block entity notes that ([`submit`]),
//! and `submit_custom_geometry` draws it all with the additive pipelines of `bolts.rs`
//! ([`draw`]). As in Mekanism each client rolls its own orbs and bolts.

use crate::bolts::{Bolt, Bolts, Glow};
use mod_api::{Compound, Direction, PipelineQuad, Tag};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

pub const KEY: &str = "sps_fx";
pub const CORE: &str = "mekanism:block/sps/energy_effect";
pub const ORB: &str = "mekanism:block/sps/orbit_effect";
/// `SPSOrbitEffect.COLOR`, and the core's.
const ORB_COLOR: u32 = 0xF0_66_D7_ED;
const CORE_COLOR: u32 = 0xF0_FF_FF_FF;
/// Every bolt of the SPS: 15 segments, 8 ticks.
const SEGMENTS: u32 = 15;
const LIFESPAN: f32 = 8.0;

/// What the SPS shows: `lastProcessed`, `lastReceivedEnergy` and each coil that got energy this
/// tick: its port from the keeper, the side it faces out of and its `prevLevel`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fx {
    pub processed: f64,
    pub received: u64,
    pub coils: Vec<[i32; 5]>,
}

impl Fx {
    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        crate::heat::put_double(&mut c, "p", self.processed);
        c.insert("e".into(), Tag::Long(self.received.min(i64::MAX as u64) as i64));
        c.insert("c".into(), Tag::IntArray(self.coils.iter().flatten().copied().collect()));
        c
    }

    pub fn read(nbt: &Compound) -> Option<Self> {
        let Some(Tag::Compound(c)) = nbt.get(&KEY.into()) else { return None };
        let received = match c.get(&"e".into()) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            _ => 0,
        };
        let coils = match c.get(&"c".into()) {
            Some(Tag::IntArray(v)) => v.as_chunks::<5>().0.to_vec(),
            _ => Vec::new(),
        };
        Some(Fx { processed: crate::heat::double(c, "p").unwrap_or(0.0), received, coils })
    }

    /// `SPSRenderState.energyScale`.
    pub fn energy_scale(&self) -> f32 {
        if self.processed <= 0.0 {
            return 0.0;
        }
        (((self.processed.log10() + 2.0) / 4.0) as f32).clamp(0.0, 1.0)
    }

    fn lerp(&self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.energy_scale()
    }
}

/// `CoilData.receiveEnergy`: the level a coil reaches for `energy` joules in a tick.
pub fn coil_level(energy: i64) -> i32 {
    if energy <= 0 {
        return 0;
    }
    1 + (((energy as f64).log10() - 3.0) * 1.8).max(0.0) as i32
}

/// A small seeded random (splitmix64).
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub(crate) fn float(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub(crate) fn gaussian(&mut self) -> f32 {
        let u = self.float().max(1e-6);
        let v = self.float();
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
    }
    pub(crate) fn unit(&mut self) -> [f32; 3] {
        let v = [self.float() - 0.5, self.float() - 0.5, self.float() - 0.5];
        normalize(v).unwrap_or([0.0, 1.0, 0.0])
    }
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn normalize(a: [f32; 3]) -> Option<[f32; 3]> {
    let l = dot(a, a).sqrt();
    (l > 1e-6).then(|| mul(a, 1.0 / l))
}

/// `Quaternionf.fromAxisAngleDeg(axis, deg).transform(v)` (Rodrigues).
fn rotate(v: [f32; 3], axis: [f32; 3], degrees: f32) -> [f32; 3] {
    let (s, c) = degrees.to_radians().sin_cos();
    add(add(mul(v, c), mul(cross(axis, v), s)), mul(axis, dot(axis, v) * (1.0 - c)))
}

/// The SPS's centre from the keeper (the middle of the lowest west edge): 3.5 east, 3.5 up.
pub const CENTRE: [f32; 3] = [3.5, 3.5, 0.5];

/// Where a coil's bolt starts: the inner face of the coil behind the port.
pub fn coil_start(coil: &[i32; 5]) -> [f32; 3] {
    let side = Direction::ALL.get(coil[3].clamp(0, 5) as usize).copied().unwrap_or(Direction::Up);
    let n = side.normal().map(|v| v as f32);
    let port = [coil[0] as f32 + 0.5, coil[1] as f32 + 0.5, coil[2] as f32 + 0.5];
    sub(port, mul(n, 1.5))
}

/// A random point on an inner wall of the shell (`Plane.getInnerCuboidPlane`), from the keeper.
fn wall_point(rng: &mut Rng) -> [f32; 3] {
    // The air inside runs from 1 to 6 on each axis of the SPS (from its corner).
    let axis = (rng.next() % 3) as usize;
    let high = rng.next() % 2 == 1;
    let mut p = [1.0 + 5.0 * rng.float(), 1.0 + 5.0 * rng.float(), 1.0 + 5.0 * rng.float()];
    p[axis] = if high { 6.0 } else { 1.0 };
    // Corner to keeper: the keeper is 3 blocks along z.
    [p[0], p[1], p[2] - 3.0]
}

/// The camera's right and up vectors from its yaw and pitch.
pub(crate) fn billboard_axes(yaw: f32, pitch: f32) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sp, cp) = pitch.to_radians().sin_cos();
    let forward = [-sy * cp, -sp, cy * cp];
    let right = [-cy, 0.0, -sy];
    let up = normalize(cross(right, forward)).unwrap_or([0.0, 1.0, 0.0]);
    (forward, right, up)
}

/// A quad facing the camera at `at` in the world, `half` blocks each way
/// (`BillboardingEffectFeatureRenderer.render`).
fn billboard(at: [f64; 3], half: f32, axes: ([f32; 3], [f32; 3]), uv: [f32; 4], color: u32) -> PipelineQuad {
    let (r, u) = (mul(axes.0, half), mul(axes.1, half));
    let corner = |x: f32, y: f32| std::array::from_fn(|i| at[i] + f64::from(r[i] * x + u[i] * y));
    PipelineQuad::new(
        [corner(-1.0, 1.0), corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0)],
        [[uv[2], uv[1]], [uv[0], uv[1]], [uv[0], uv[3]], [uv[2], uv[3]]],
        color,
    )
}

/// `SPSOrbitEffect`: where it started, the axis it turns about, its size and the tick it came.
struct Orbit {
    start: [f32; 3],
    axis: [f32; 3],
    scale: f32,
    born: i64,
}

/// One SPS in view, on this client.
struct Shown {
    fx: Fx,
    /// When its block entity was last drawn.
    seen: i64,
    orbits: VecDeque<Orbit>,
    bolts: Bolts,
}

static SHOWN: Mutex<Option<HashMap<[i32; 3], Shown>>> = Mutex::new(None);

/// The keeper at `pos` is in view: notes what it shows.
pub fn submit(pos: [i32; 3], fx: Fx, now: i64) {
    let mut shown = SHOWN.lock().unwrap();
    let map = shown.get_or_insert_with(HashMap::new);
    let s = map.entry(pos).or_insert_with(|| Shown { fx: Fx::default(), seen: now, orbits: VecDeque::new(), bolts: Bolts::default() });
    (s.fx, s.seen) = (fx, now);
}

fn rng() -> Rng {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    Rng::new(nanos)
}

/// Draws the SPSs in view (`RenderSPS.extractRenderState`, `submit`).
pub fn draw(host: &dyn mod_api::ClientHost, event: &mut mod_api::SubmitCustomGeometryEvent<'_>) {
    let mut shown = SHOWN.lock().unwrap();
    let Some(map) = shown.as_mut().filter(|m| !m.is_empty()) else { return };
    let time = event.view.game_time;
    map.retain(|_, s| (0..=2).contains(&(time - s.seen)));
    let Some(camera) = host.camera().filter(|_| !map.is_empty()) else { return };
    let (_, right, up) = billboard_axes(camera.yaw, camera.pitch);
    let mut rng = rng();
    let (mut cores, mut orbs, mut bolts) = (Vec::new(), Vec::new(), Vec::new());
    for (pos, s) in map.iter_mut() {
        let base = pos.map(f64::from);
        let centre: [f64; 3] = std::array::from_fn(|i| base[i] + f64::from(CENTRE[i]));
        let now = time as f64 + f64::from(event.view.partial_tick);
        s.roll(now, time, &mut rng);
        if s.fx.processed > 0.0 {
            // Frame `tick % 16` of the 4 × 4 grid.
            let frame = time.rem_euclid(16);
            let (col, row) = ((frame % 4) as f32 / 4.0, (frame / 4) as f32 / 4.0);
            cores.push(billboard(centre, s.fx.lerp(0.1, 4.0), (right, up), [col, row, col + 0.25, row + 0.25], CORE_COLOR));
        }
        let speed = (s.fx.received.max(1) as f32).log10();
        for o in &s.orbits {
            let turned = rotate(o.start, o.axis, (now - o.born as f64) as f32 * speed);
            orbs.push(billboard(std::array::from_fn(|i| centre[i] + f64::from(turned[i])), o.scale, (right, up), [0.0, 0.0, 1.0, 1.0], ORB_COLOR));
        }
        s.bolts.quads(base, now, crate::bolts::ELECTRICITY, &mut bolts);
    }
    crate::bolts::draw(host, event.draw, Glow::Core, &cores);
    crate::bolts::draw(host, event.draw, Glow::Orb, &orbs);
    // What the view still has room for (`MOST_QUADS`).
    bolts.truncate(MOST_QUADS - cores.len().min(100) - orbs.len().min(1_000));
    crate::bolts::draw(host, event.draw, Glow::Bolt, &bolts);
}

/// A view's quads, less some for the other effects drawn so (`WorldDrawUsage`: 4,096).
const MOST_QUADS: usize = 3_800;

impl Shown {
    /// One frame's rolls: the coils' bolts, a bolt to a wall, and an orb more or less.
    fn roll(&mut self, now: f64, time: i64, rng: &mut Rng) {
        for (i, coil) in self.fx.coils.iter().enumerate() {
            // `getBoltFromData`.
            let level = coil[4].max(1);
            let bolt = Bolt { start: coil_start(coil), end: CENTRE, segments: SEGMENTS, count: 1 + (level as u32 - 1) / 2, size: 0.01 * level as f32, lifespan: LIFESPAN, delay: 4.0 };
            self.bolts.update(i as u64, &bolt, now, rng);
        }
        let mut target = 0;
        if self.fx.received > 0 {
            if rng.float() < self.fx.lerp(0.01, 0.4) {
                let bolt = Bolt { start: CENTRE, end: wall_point(rng), segments: SEGMENTS, count: 1, size: 0.01 * self.fx.lerp(0.5, 5.0), lifespan: LIFESPAN, delay: 0.0 };
                self.bolts.update(rng.next() | 1 << 63, &bolt, now, rng);
            }
            target = self.fx.lerp(10.0, 120.0) as usize;
        }
        if self.orbits.len() > target {
            self.orbits.pop_front();
        } else if self.orbits.len() < target && rng.float() < 0.5 {
            self.orbits.push_back(Orbit { start: mul(rng.unit(), 1.0 + rng.float()), axis: rng.unit(), scale: 0.01 + rng.float() * 0.04, born: time });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coil_levels_and_energy_scale_follow_mekanism() {
        assert_eq!(coil_level(0), 0);
        assert_eq!(coil_level(500), 1);
        assert_eq!(coil_level(1_000_000), 6);
        assert_eq!(coil_level(1_000_000_000), 11);
        let fx = |p: f64| Fx { processed: p, ..Default::default() };
        assert_eq!(fx(0.0).energy_scale(), 0.0);
        assert_eq!(fx(0.01).energy_scale(), 0.0);
        assert!((fx(1.0).energy_scale() - 0.5).abs() < 1e-6);
        assert_eq!(fx(1000.0).energy_scale(), 1.0);
    }

    /// As much as an SPS at full power shows stays within a view's quads.
    #[test]
    fn a_running_sps_fits_a_view() {
        let fx = Fx { processed: 1_000.0, received: 400_000_000, coils: vec![[3, 0, -3, 2, 8]; 4] };
        let mut s = Shown { fx, seen: 0, orbits: VecDeque::new(), bolts: Bolts::default() };
        let mut rng = Rng::new(9);
        let mut most = 0;
        // Ten seconds at 60 frames a second.
        for frame in 0..600 {
            let now = f64::from(frame) / 3.0;
            s.roll(now, now as i64, &mut rng);
            let mut out = Vec::new();
            s.bolts.quads([0.0; 3], now, 0, &mut out);
            most = most.max(out.len());
        }
        assert_eq!(s.orbits.len(), 120);
        assert!((200..MOST_QUADS).contains(&most), "{most} quads");
    }

    #[test]
    fn fx_round_trips_and_a_coil_faces_the_centre() {
        let fx = Fx { processed: 2.5, received: 123_456, coils: vec![[3, 0, -3, 2, 6], [0, 3, 0, 4, 1]] };
        let mut nbt = Compound::new();
        nbt.insert(KEY.into(), Tag::Compound(fx.write()));
        assert_eq!(Fx::read(&nbt), Some(fx));
        // A coil behind a west wall port (side west) starts 1.5 blocks east of the port's centre.
        let west = Direction::ALL.iter().position(|d| *d == Direction::West).unwrap() as i32;
        assert_eq!(coil_start(&[0, 3, 0, west, 1]), [2.0, 3.5, 0.5]);
    }
}
