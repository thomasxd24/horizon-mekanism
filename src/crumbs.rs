//! The crumbs of the food in a running nutritional liquifier (`RenderNutritionalLiquifier`'s
//! `PseudoParticleData` and `EatingParticle`): the game's eating particles, held between the
//! block's walls and its grate, ticked and drawn by the block entity.

use crate::sps_render::{Rng, billboard_axes};
use mod_api::{BlockEntityDrawContext, ClientHost, ItemStack};
use std::collections::HashMap;
use std::sync::Mutex;

/// Half a particle's box (`Particle.setSize(0.2, 0.2)`).
const HALF: f64 = 0.1;
/// The grate the crumbs land on.
const FLOOR: f64 = 0.325;
/// Ticks without a frame of its block after which a liquifier's crumbs are forgotten.
const UNSEEN: i64 = 100;

/// One crumb (`BreakingItemParticle`), from the block's corner.
#[derive(Clone, Debug)]
struct Crumb {
    at: [f64; 3],
    was: [f64; 3],
    speed: [f64; 3],
    on_ground: bool,
    stopped: bool,
    age: i32,
    life: i32,
    /// `quadSize`.
    size: f32,
    /// The quarter of the sprite it shows, in texels of 16.
    uv: [f32; 4],
    sprite: String,
}

impl Crumb {
    fn new(rng: &mut Rng, sprite: String) -> Self {
        let mut near = |mid: f64| mid + (f64::from(rng.float()) - 0.5) * 0.3;
        let at = [near(0.5), near(0.55), near(0.5)];
        // `Particle`'s own scatter, a tenth of it kept, then the crumb's.
        let mut d: [f64; 3] = std::array::from_fn(|_| (f64::from(rng.float()) * 2.0 - 1.0) * 0.4);
        let speed = (f64::from(rng.float()) + f64::from(rng.float()) + 1.0) * 0.15;
        let length = d.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-6);
        d = d.map(|v| v / length * speed * 0.4 * 0.1);
        let speed = [
            d[0] + (f64::from(rng.float()) - 0.5) * 0.075,
            d[1] + 0.01 + f64::from(rng.float()) * 0.1 + 0.05,
            d[2] + (f64::from(rng.float()) - 0.5) * 0.075,
        ];
        let size = 0.1 * (rng.float() * 0.5 + 0.5);
        let life = (4.0 / (rng.float() * 0.9 + 0.1)) as i32;
        let [u, v] = [rng.float() * 3.0, rng.float() * 3.0].map(|q| q * 4.0);
        Crumb { at, was: at, speed, on_ground: false, stopped: false, age: 0, life, size, uv: [u + 4.0, v, u, v + 4.0], sprite }
    }

    /// `Particle.tick` with `EatingParticle.move`. False once it is gone.
    fn tick(&mut self) -> bool {
        self.was = self.at;
        self.age += 1;
        if self.age > self.life {
            return false;
        }
        self.speed[1] -= 0.04;
        self.go();
        self.speed = self.speed.map(|v| v * 0.98);
        if self.on_ground {
            self.speed[0] *= 0.7;
            self.speed[2] *= 0.7;
        }
        true
    }

    fn go(&mut self) {
        if self.stopped {
            return;
        }
        let asked = self.speed;
        let mut by = asked;
        for i in [0, 2] {
            if self.at[i] - HALF + by[i] <= 0.0 {
                by[i] = HALF - self.at[i];
            } else if self.at[i] + HALF + by[i] >= 1.0 {
                by[i] = 1.0 - HALF - self.at[i];
            }
        }
        if self.at[1] + by[1] <= FLOOR {
            by[1] = FLOOR - self.at[1];
        }
        self.at = std::array::from_fn(|i| self.at[i] + by[i]);
        self.stopped = asked[1].abs() >= 1e-5 && by[1].abs() < 1e-5;
        self.on_ground = asked[1] != by[1] && asked[1] < 0.0;
        for i in [0, 2] {
            if asked[i] != by[i] {
                self.speed[i] = 0.0;
            }
        }
    }
}

#[derive(Default)]
struct Crumbs {
    all: Vec<Crumb>,
    last: i64,
}

static CRUMBS: Mutex<Option<HashMap<[i32; 3], Crumbs>>> = Mutex::new(None);

/// The liquifier at `pos` stands still or holds no food: its crumbs are gone.
pub fn clear(pos: [i32; 3]) {
    if let Ok(mut all) = CRUMBS.lock()
        && let Some(all) = all.as_mut()
    {
        all.remove(&pos);
    }
}

/// Moves the crumbs of `food` in the running liquifier at `pos` on to this frame and draws them.
pub fn draw(host: &dyn ClientHost, pos: [i32; 3], food: &ItemStack, draw: &mut dyn BlockEntityDrawContext) {
    // 0 all, 1 fewer, 2 minimal.
    let status = host.graphics_options().particles;
    if status >= 2 {
        return clear(pos);
    }
    let Some(camera) = host.camera() else { return };
    let now = draw.animation_time().floor() as i64;
    let mut all = CRUMBS.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_default();
    all.retain(|_, c| (now - c.last).abs() < UNSEEN);
    let crumbs = all.entry(pos).or_insert_with(|| Crumbs { all: Vec::new(), last: now });
    if crumbs.last != now {
        crumbs.last = now;
        crumbs.all.retain_mut(Crumb::tick);
        if now % if status == 1 { 10 } else { 3 } == 0
            && let Some(sprites) = host.item_particle_options(food).and_then(|o| o.item).filter(|s| !s.is_empty())
        {
            let mut rng = Rng::new((now as u64).wrapping_mul(31).wrapping_add(pos.iter().fold(0, |h, v| h * 961 + i64::from(*v)) as u64));
            let sprite = sprites[(rng.float() * sprites.len() as f32) as usize % sprites.len()].clone();
            crumbs.all.push(Crumb::new(&mut rng, sprite));
        }
    }
    let (_, right, up) = billboard_axes(camera.yaw, camera.pitch);
    let partial = f64::from(draw.partial());
    draw.set_shade(false);
    for c in &crumbs.all {
        let mid: [f32; 3] = std::array::from_fn(|i| (c.was[i] + (c.at[i] - c.was[i]) * partial) as f32);
        let corner = |x: f32, y: f32| std::array::from_fn(|i| mid[i] + (right[i] * x + up[i] * y) * c.size);
        draw.quad(&c.sprite, [corner(-1.0, 1.0), corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0)], c.uv, 0xFF_FF_FF);
    }
    draw.set_shade(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crumbs_stay_in_the_block_and_land_on_the_grate() {
        let mut rng = Rng::new(5);
        for _ in 0..200 {
            let mut c = Crumb::new(&mut rng, "minecraft:item/apple".into());
            assert!((4..=40).contains(&c.life) && (0.05..=0.1).contains(&c.size));
            assert!(c.uv.iter().all(|v| (0.0..=16.0).contains(v)));
            c.life = 60;
            let mut ticks = 0;
            while c.tick() {
                ticks += 1;
                assert!([c.at[0], c.at[2]].iter().all(|v| (HALF - 1e-9..=1.0 - HALF + 1e-9).contains(v)), "{c:?}");
                assert!((FLOOR - 1e-9..1.2).contains(&c.at[1]), "{c:?}");
            }
            assert_eq!(ticks, 60);
            assert!(c.stopped && (c.at[1] - FLOOR).abs() < 1e-9);
        }
    }
}
