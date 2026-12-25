//! Mekanism's electric bolts (`client/render/lib/effect/BoltEffect.java`, `BoltRenderer.java`):
//! a jittered line with branches, drawn as a thin three-cornered ribbon that grows out of its
//! start and dies away from it, and the additive pipelines they and the SPS's glows draw with
//! (`MekanismRenderPipelines.sps`, vanilla's `RenderTypes.lightning`).
//!
//! World effects are drawn from `submit_custom_geometry`, in blocks of the world. The game
//! shares 4,096 quads a view between everything drawn so, so a view with more than that shows
//! the first that fit.

use crate::sps_render::Rng;
use mod_api::{Identifier, PipelineBlend, PipelineDrawError, PipelineQuad, PipelineTexture, RenderPipeline, RenderPipelineRef, WorldDepth, WorldDrawContext};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

type V = [f32; 3];

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V, s: f32) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn length(a: V) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
fn normalize(a: V) -> V {
    let l = length(a);
    if l > 1e-6 { mul(a, 1.0 / l) } else { [0.0, 1.0, 0.0] }
}

/// `BoltRenderInfo.ELECTRICITY`.
const PARALLEL_NOISE: f32 = 0.2;
const SPREAD: f32 = 0.2;
const BRANCH_START: f32 = 0.1;
const BRANCH_GOES_ON: f32 = 0.6;
const MEMORY: f32 = 0.9;
/// `Color.rgbad(0.54F, 0.91F, 1F, 0.8F)`.
pub const ELECTRICITY: u32 = 0xCC_8A_E8_FF;
/// `FadeFunction.fade(0.5F)`, the default.
const FADE: f32 = 0.5;

/// `BoltEffect` with `BoltRenderInfo.ELECTRICITY`.
#[derive(Clone, Copy, Debug)]
pub struct Bolt {
    pub start: V,
    pub end: V,
    pub segments: u32,
    pub count: u32,
    pub size: f32,
    pub lifespan: f32,
    /// `SpawnFunction.delay`: ticks until the same owner starts another.
    pub delay: f32,
}

/// One segment (`BoltQuads`): two quads along it, seen from both sides (Mekanism writes each
/// twice, once the other way round).
type Segment = [[V; 4]; 2];

/// Where a segment's end corners lie (`QuadCache`).
type Edge = [V; 3];

struct Step {
    start: V,
    progress: f32,
    off: V,
    edge: Option<Edge>,
    branch: bool,
}

impl Bolt {
    /// `BoltEffect.generate`.
    fn generate(&self, rng: &mut Rng) -> Vec<Segment> {
        let mut out = Vec::new();
        let diff = sub(self.end, self.start);
        let total = length(diff);
        for _ in 0..self.count {
            let mut queue = VecDeque::from([Step { start: self.start, progress: 0.0, off: [0.0; 3], edge: None, branch: false }]);
            while let Some(s) = queue.pop_front() {
                let progress = s.progress + (1.0 / self.segments as f32) * (1.0 - PARALLEL_NOISE + rng.float() * PARALLEL_NOISE * 2.0);
                // `SpreadFunction.SINE`.
                let scale = (std::f32::consts::PI * progress).sin();
                let mut off = s.off;
                let end = if progress >= 1.0 && scale <= 0.0 {
                    self.end
                } else {
                    let most = SPREAD * scale * total;
                    let across = normalize(cross(diff, [rng.float() - 0.5, rng.float() - 0.5, rng.float() - 0.5]));
                    off = remember(off, across, most, rng.gaussian());
                    add(add(self.start, mul(diff, progress)), off)
                };
                let (quads, edge) = segment(s.edge, s.start, end, self.size * (0.5 + (1.0 - progress) * 0.5));
                out.push(quads);
                if progress >= 1.0 {
                    // The queue goes with it, branches and all.
                    break;
                }
                let next = |branch| Step { start: end, progress, off, edge: Some(edge), branch };
                if !s.branch {
                    queue.push_back(next(false));
                } else if rng.float() < BRANCH_GOES_ON {
                    queue.push_back(next(true));
                }
                while rng.float() < BRANCH_START * (1.0 - progress) {
                    queue.push_back(next(true));
                }
            }
        }
        out
    }
}

/// `SegmentSpreader.memory(0.9F)`.
fn remember(off: V, across: V, most: f32, rand: f32) -> V {
    let cur = mul(across, most * (1.0 - MEMORY) * rand);
    let mut to = add(off, cur);
    let l = length(to);
    if l > most {
        to = mul(to, most / l);
    }
    add(to, cur)
}

/// `BoltEffect.createQuads`.
fn segment(from: Option<Edge>, start: V, end: V, size: f32) -> (Segment, Edge) {
    let diff = sub(end, start);
    let right = mul(normalize(cross(diff, [0.5; 3])), size);
    let back = mul(normalize(cross(diff, right)), size);
    let corners = |at: V| [at, add(at, right), add(add(at, mul(right, 0.5)), back)];
    let [s, s_right, s_back] = from.unwrap_or_else(|| corners(start));
    let edge = corners(end);
    let [e, e_right, e_back] = edge;
    ([[s, e, e_right, s_right], [s_right, e_right, e_back, s_back]], edge)
}

/// `FadeFunction.fade`: which of `total` segments show at `life` (0 to 1) of a bolt.
fn shown(total: usize, life: f32) -> std::ops::Range<usize> {
    let n = total as f32;
    let start = if life > 1.0 - FADE { (n * (life - (1.0 - FADE)) / FADE) as usize } else { 0 };
    let end = if life < FADE { (n * (life / FADE)) as usize } else { total };
    start.min(total)..end.min(total)
}

struct Living {
    born: f64,
    lifespan: f32,
    segments: Vec<Segment>,
}

impl Living {
    fn new(bolt: &Bolt, now: f64, rng: &mut Rng) -> Self {
        Self { born: now, lifespan: bolt.lifespan, segments: bolt.generate(rng) }
    }

    fn quads(&self, at: [f64; 3], now: f64, color: u32, out: &mut Vec<PipelineQuad>) {
        let life = ((now - self.born) / f64::from(self.lifespan)) as f32;
        for quad in self.segments[shown(self.segments.len(), life)].iter().flatten() {
            out.push(PipelineQuad::spanning(quad.map(|c| std::array::from_fn(|i| at[i] + f64::from(c[i]))), color));
        }
    }
}

/// One bolt with its own place in the world.
pub struct Strike {
    at: [f64; 3],
    bolt: Living,
}

impl Strike {
    pub fn new(at: [f64; 3], bolt: &Bolt, now: f64, rng: &mut Rng) -> Self {
        Self { at, bolt: Living::new(bolt, now, rng) }
    }

    pub fn alive(&self, now: f64) -> bool {
        (0.0..f64::from(self.bolt.lifespan)).contains(&(now - self.bolt.born))
    }

    pub fn quads(&self, now: f64, color: u32, out: &mut Vec<PipelineQuad>) {
        self.bolt.quads(self.at, now, color, out);
    }
}

#[derive(Default)]
struct Owner {
    bolts: Vec<Living>,
    last: Option<(f64, f32)>,
}

/// `BoltRenderer`: the bolts alive of each owner. Times are the level's game time in ticks, with
/// the frame's part of one.
#[derive(Default)]
pub struct Bolts(HashMap<u64, Owner>);

impl Bolts {
    /// `BoltRenderer.update`: `owner` keeps making `bolt`s, one when its delay has passed.
    pub fn update(&mut self, owner: u64, bolt: &Bolt, now: f64, rng: &mut Rng) {
        let o = self.0.entry(owner).or_default();
        if o.last.is_none_or(|(at, delay)| now - at >= f64::from(delay) || now < at) {
            o.last = Some((now, bolt.delay));
            o.bolts.push(Living::new(bolt, now, rng));
        }
    }

    /// `BoltRenderer.collectBoltStates`: the quads of the bolts alive now, `at` in the world.
    pub fn quads(&mut self, at: [f64; 3], now: f64, color: u32, out: &mut Vec<PipelineQuad>) {
        self.0.retain(|_, o| {
            o.bolts.retain(|b| now >= b.born && now - b.born < f64::from(b.lifespan));
            for b in &o.bolts {
                b.quads(at, now, color, out);
            }
            // `MAX_OWNER_TRACK_TIME`, five seconds.
            !o.bolts.is_empty() || o.last.is_some_and(|(t, _)| now >= t && now - t < 100.0)
        });
    }
}

/// The additive pipelines: plain colour, the SPS's two textures and the baby creeper's charge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glow {
    Bolt,
    Core,
    Orb,
    /// The baby creeper's charge (`RenderTypes.energySwirl`).
    Charge,
}

impl Glow {
    const ALL: [Glow; 4] = [Glow::Bolt, Glow::Core, Glow::Orb, Glow::Charge];

    fn id(self) -> Identifier {
        let name = match self {
            Glow::Bolt => "mekanism:lightning",
            Glow::Core => "mekanism:sps_core",
            Glow::Orb => "mekanism:sps_orbit",
            Glow::Charge => "mekanism:baby_creeper_charge",
        };
        Identifier::parse(name).expect("a valid pipeline id")
    }

    fn texture(self) -> Option<&'static str> {
        match self {
            Glow::Bolt => None,
            Glow::Core => Some(crate::sps_render::CORE),
            Glow::Orb => Some(crate::sps_render::ORB),
            Glow::Charge => Some(crate::baby_models::SWIRL),
        }
    }
}

/// `MekanismRenderPipelines.registerPipelines`: colour (times texture) added to the frame,
/// hidden behind the world. Optional: without them only these effects are missing.
pub fn register_pipelines(event: &mut mod_api::RegisterRenderPipelinesEvent<'_>) {
    for glow in Glow::ALL {
        let shader = Identifier::parse(if glow.texture().is_some() { "mekanism:sps" } else { "mekanism:lightning" }).expect("a valid shader id");
        let mut pipeline = RenderPipeline::new(glow.id(), shader, PipelineBlend::Additive, WorldDepth::Tested).optional();
        if let Some(sprite) = glow.texture() {
            pipeline = pipeline.textured(PipelineTexture::Sprite(Identifier::parse(sprite).expect("a valid sprite id")));
        }
        event.pipelines.push(pipeline);
    }
}

static BUILT: Mutex<Option<HashMap<Glow, RenderPipelineRef>>> = Mutex::new(None);

/// Draws `quads` with `glow`'s pipeline; found again after a resource reload.
pub fn draw(host: &dyn mod_api::ClientHost, context: &mut dyn WorldDrawContext, glow: Glow, quads: &[PipelineQuad]) {
    if quads.is_empty() {
        return;
    }
    for _ in 0..2 {
        let known = BUILT.lock().unwrap().get_or_insert_with(HashMap::new).get(&glow).copied();
        let Some(pipeline) = known.or_else(|| host.render_assets().render_pipeline(&glow.id()).ok()) else { return };
        BUILT.lock().unwrap().get_or_insert_with(HashMap::new).insert(glow, pipeline);
        match context.pipeline_quads(pipeline, quads) {
            Err(PipelineDrawError::Pipeline(_)) => {
                BUILT.lock().unwrap().get_or_insert_with(HashMap::new).remove(&glow);
            }
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOLT: Bolt = Bolt { start: [0.0; 3], end: [5.0, 0.0, 0.0], segments: 15, count: 1, size: 0.05, lifespan: 8.0, delay: 4.0 };

    #[test]
    fn a_bolt_runs_from_start_to_end() {
        let bolt = BOLT;
        let mut branched = 0;
        for seed in 0..50 {
            let segments = bolt.generate(&mut Rng::new(seed));
            assert_eq!(segments[0][0][0], [0.0; 3]);
            let last = segments.last().unwrap()[0][1];
            assert!(length(sub(last, bolt.end)) < 1e-3, "ends at {last:?}");
            // 11 to 19 steps of 0.8 to 1.2 fifteenths, more with branches.
            assert!(segments.len() >= 12, "{} segments", segments.len());
            branched += usize::from(segments.len() > 19);
            assert!(segments.iter().flatten().flatten().all(|c| c[1].abs() < 2.5 && c[2].abs() < 2.5));
        }
        assert!(branched > 5, "{branched} of 50 branched");
        assert!(Bolt { count: 3, ..bolt }.generate(&mut Rng::new(1)).len() > 30);
    }

    #[test]
    fn a_bolt_grows_and_dies_from_its_start() {
        assert_eq!(shown(20, 0.0), 0..0);
        assert_eq!(shown(20, 0.25), 0..10);
        assert_eq!(shown(20, 0.5), 0..20);
        assert_eq!(shown(20, 0.75), 10..20);
        assert_eq!(shown(20, 1.0), 20..20);
    }

    #[test]
    fn an_owner_waits_between_bolts() {
        let mut bolts = Bolts::default();
        let mut rng = Rng::new(3);
        for t in 0..9 {
            bolts.update(1, &BOLT, f64::from(t), &mut rng);
        }
        assert_eq!(bolts.0[&1].bolts.len(), 3, "at 0, 4 and 8");
        let mut out = Vec::new();
        bolts.quads([10.0, 20.0, 30.0], 8.0, ELECTRICITY, &mut out);
        assert_eq!(bolts.0[&1].bolts.len(), 2, "the first lived its 8 ticks");
        assert!(!out.is_empty() && out[0].corners[0][1] > 15.0);
        bolts.quads([0.0; 3], 300.0, ELECTRICITY, &mut Vec::new());
        assert!(bolts.0.is_empty());
    }
}
