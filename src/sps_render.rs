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
//! ([`Fx`], in its update tag) and draws it all from its block entity: the core and the orbs
//! as quads turned to the camera, the bolts as camera-facing ribbons through jittered points
//! (`BoltRenderInfo.ELECTRICITY`: 15 segments, parallel noise 0.2, spread 0.2 on a sine,
//! memory 0.9, colour (0.54, 0.91, 1)).
//!
//! Adapted: bolts don't branch and don't fade in segment by segment; the orbs and bolts follow
//! a seeded random of their own (the same picture on every client), not Java's `RandomSource`;
//! the effects draw with the block atlas's blending (Mekanism: its additive `SPS` render type).

use mod_api::{Compound, Direction, Tag};

pub const KEY: &str = "sps_fx";
pub const CORE: &str = "mekanism:block/sps/energy_effect";
pub const ORB: &str = "mekanism:block/sps/orbit_effect";
const BOLT: &str = "minecraft:block/white_concrete";
const BOLT_RGB: u32 = 0x8A_E8_FF;
const ORB_RGB: u32 = 0x66_D7_ED;
const SEGMENTS: usize = 15;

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
    fn unit(&mut self) -> [f32; 3] {
        let v = [self.float() - 0.5, self.float() - 0.5, self.float() - 0.5];
        normalize(v).unwrap_or([0.0, 1.0, 0.0])
    }
}

fn seed(parts: &[i64]) -> u64 {
    parts.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, p| (h ^ *p as u64).wrapping_mul(0x0100_0000_01B3))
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

/// The points of one bolt from `start` to `end` (`BoltEffect.generate` without branches).
pub fn bolt_points(start: [f32; 3], end: [f32; 3], seed: u64) -> Vec<[f32; 3]> {
    let mut rng = Rng::new(seed);
    let diff = sub(end, start);
    let total = dot(diff, diff).sqrt();
    let Some(dir) = normalize(diff) else { return vec![start, end] };
    let mut points = vec![start];
    let mut progress = 0.0f32;
    let mut offset = [0.0f32; 3];
    loop {
        progress += (1.0 / SEGMENTS as f32) * (1.0 - 0.2 + rng.float() * 0.2 * 2.0);
        if progress >= 1.0 {
            points.push(end);
            return points;
        }
        // A random direction across the bolt (`findRandomOrthogonalVector`).
        let across = normalize(cross(dir, rng.unit())).unwrap_or([0.0, 1.0, 0.0]);
        let max = 0.2 * (std::f32::consts::PI * progress).sin() * total / SEGMENTS as f32 * 3.0;
        // `SegmentSpreader.memory(0.9)`: most of the last step's offset stays.
        offset = add(mul(offset, 0.9), mul(across, rng.gaussian() * max * 0.5));
        points.push(add(add(start, mul(diff, progress)), offset));
    }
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
fn billboard_axes(yaw: f32, pitch: f32) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sp, cp) = pitch.to_radians().sin_cos();
    let forward = [-sy * cp, -sp, cy * cp];
    let right = [-cy, 0.0, -sy];
    let up = normalize(cross(right, forward)).unwrap_or([0.0, 1.0, 0.0]);
    (forward, right, up)
}

/// A quad facing the camera at `at`, `half` blocks each way, both windings.
fn billboard(draw: &mut dyn mod_api::BlockEntityDrawContext, sprite: &str, at: [f32; 3], half: f32, axes: ([f32; 3], [f32; 3]), uv: [f32; 4], tint: u32) {
    let (r, u) = (mul(axes.0, half), mul(axes.1, half));
    let tl = add(sub(at, r), u);
    let bl = sub(sub(at, r), u);
    let br = sub(add(at, r), u);
    let tr = add(add(at, r), u);
    draw.quad(sprite, [tl, bl, br, tr], uv, tint);
    draw.quad(sprite, [tr, br, bl, tl], [uv[2], uv[1], uv[0], uv[3]], tint);
}

/// A bolt as camera-facing ribbons `width` wide through `points`, seen from `eye`.
fn ribbon(draw: &mut dyn mod_api::BlockEntityDrawContext, points: &[[f32; 3]], width: f32, eye: [f32; 3]) {
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let Some(across) = normalize(cross(sub(b, a), sub(eye, a))) else { continue };
        let h = mul(across, width.max(0.01));
        let q = [add(a, h), sub(a, h), sub(b, h), add(b, h)];
        draw.quad(BOLT, q, [0.0, 0.0, 16.0, 16.0], BOLT_RGB);
        draw.quad(BOLT, [q[3], q[2], q[1], q[0]], [0.0, 0.0, 16.0, 16.0], BOLT_RGB);
    }
}

/// Draws the SPS's effects from its keeper at `pos` (`RenderSPS.submit`).
pub fn submit(host: &dyn mod_api::ClientHost, pos: [i32; 3], fx: &Fx, draw: &mut dyn mod_api::BlockEntityDrawContext) {
    if fx.processed <= 0.0 && fx.received == 0 && fx.coils.is_empty() {
        return;
    }
    let Some(camera) = host.camera() else { return };
    let eye = [
        (camera.position[0] - f64::from(pos[0])) as f32,
        (camera.position[1] + f64::from(camera.eye_height) - f64::from(pos[1])) as f32,
        (camera.position[2] - f64::from(pos[2])) as f32,
    ];
    let (_, right, up) = billboard_axes(camera.yaw, camera.pitch);
    let partial = draw.partial();
    let time = draw.game_time();
    let base = seed(&[i64::from(pos[0]), i64::from(pos[1]), i64::from(pos[2])]);
    draw.unlit(true);
    if fx.processed > 0.0 {
        // `BillboardingEffectFeatureRenderer`: frame `tick % 16` of the 4 × 4 grid.
        let frame = time.rem_euclid(16) as f32;
        let (col, row) = (frame % 4.0, (frame / 4.0).floor());
        billboard(draw, CORE, CENTRE, fx.lerp(0.1, 4.0), (right, up), [col * 4.0, row * 4.0, col * 4.0 + 4.0, row * 4.0 + 4.0], 0xFF_FF_FF);
    }
    if fx.received > 0 {
        let speed = (fx.received as f32).log10();
        let count = fx.lerp(10.0, 120.0) as usize;
        for i in 0..count {
            let mut rng = Rng::new(base ^ seed(&[i as i64, 7]));
            let start = mul(rng.unit(), 1.0 + rng.float());
            let axis = rng.unit();
            let scale = 0.01 + rng.float() * 0.04;
            let born = (rng.next() % 360) as f32;
            let at = add(CENTRE, rotate(start, axis, (time as f32 + partial + born) * speed));
            billboard(draw, ORB, at, scale, (right, up), [0.0, 0.0, 16.0, 16.0], ORB_RGB);
        }
        // Bolts from the centre to the walls: one may start each tick, each living 8.
        let chance = fx.lerp(0.01, 0.4);
        for t in time - 7..=time {
            let mut rng = Rng::new(base ^ seed(&[t, 11]));
            if rng.float() >= chance {
                continue;
            }
            let end = wall_point(&mut rng);
            let points = bolt_points(CENTRE, end, rng.next());
            ribbon(draw, &points, 0.01 * fx.lerp(0.5, 5.0), eye);
        }
    }
    // Each fed coil: a new set of bolts every 4 ticks, each living 8.
    for (i, coil) in fx.coils.iter().enumerate() {
        let level = coil[4].max(1);
        let count = 1 + (level - 1) / 2;
        let start = coil_start(coil);
        for epoch in [time.div_euclid(4), time.div_euclid(4) - 1] {
            for b in 0..count {
                let points = bolt_points(start, CENTRE, base ^ seed(&[epoch, i as i64, i64::from(b), 13]));
                ribbon(draw, &points, 0.01 * level as f32, eye);
            }
        }
    }
    draw.unlit(false);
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

    #[test]
    fn bolts_run_from_start_to_end_and_fx_round_trips() {
        let p = bolt_points([0.0; 3], [5.0, 0.0, 0.0], 42);
        assert_eq!(p.first(), Some(&[0.0; 3]));
        assert_eq!(p.last(), Some(&[5.0, 0.0, 0.0]));
        assert!((10..=22).contains(&p.len()), "{} points", p.len());
        assert!(p.iter().all(|q| q[1].abs() < 2.0 && q[2].abs() < 2.0));
        assert_eq!(p, bolt_points([0.0; 3], [5.0, 0.0, 0.0], 42), "seeded");
        let fx = Fx { processed: 2.5, received: 123_456, coils: vec![[3, 0, -3, 2, 6], [0, 3, 0, 4, 1]] };
        let mut nbt = Compound::new();
        nbt.insert(KEY.into(), Tag::Compound(fx.write()));
        assert_eq!(Fx::read(&nbt), Some(fx));
        // A coil behind a west wall port (side west) starts 1.5 blocks east of the port's centre.
        let west = Direction::ALL.iter().position(|d| *d == Direction::West).unwrap() as i32;
        assert_eq!(coil_start(&[0, 3, 0, west, 1]), [2.0, 3.5, 0.5]);
    }
}
