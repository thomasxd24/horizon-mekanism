//! Obsidian TNT (`BlockObsidianTNT`, `EntityObsidianTNT`): TNT with a 5-second fuse and a blast
//! of radius 12 (`obsidianTNTDelay`, `obsidianTNTBlastRadius`).
//!
//! Adapted: the block is vanilla TNT underneath, so it primes as vanilla's does into a vanilla
//! primed TNT; the port then gives that entity Mekanism's fuse, and swaps its radius-4 blast for a
//! radius-12 one. A primed obsidian TNT looks like vanilla's (Mekanism draws its own model).

use mod_api::{ExplosionInteraction, ExplosionSettings, ServerHost};
use std::collections::BTreeMap;
use std::sync::Mutex;

pub const ID: &str = "mekanismadditions:obsidian_tnt";
pub const FUSE: i32 = 100;
pub const RADIUS: f32 = 12.0;

/// `PrimedTnt.getRandomShortFuse`: a quarter to three eighths of the fuse.
pub fn short_fuse(fuse: i32, roll: u64) -> i32 {
    (roll % (fuse / 4) as u64) as i32 + fuse / 8
}

/// Primed this tick, waiting for their entity: dimension, block, whether a blast set it off, and
/// the ticks looked for it so far.
type Pending = (String, [i32; 3], bool, u8);
static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());
/// The primed TNT entities that are obsidian TNT, by entity id, with their dimension.
static PRIMED: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());
/// Blasts to set off at the next tick: dimension, centre.
static BLASTS: Mutex<Vec<(String, [f64; 3])>> = Mutex::new(Vec::new());
static RANDOM: Mutex<u64> = Mutex::new(0x9E37_79B9_7F4A_7C15);

fn roll() -> u64 {
    let mut r = RANDOM.lock().unwrap();
    *r ^= *r << 13;
    *r ^= *r >> 7;
    *r ^= *r << 17;
    *r
}

fn is_obsidian_tnt(host: &dyn mod_api::Host, dimension: &str, pos: [i32; 3]) -> bool {
    host.level(dimension).and_then(|l| l.block_state(host, pos)).is_some_and(|s| s.block().id(host) == ID)
}

/// `tnt_primed`: lit by a player, fire, redstone or an arrow.
pub fn primed(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let dim = host.dimension().to_owned();
    if is_obsidian_tnt(&*host, &dim, pos) {
        PENDING.lock().unwrap().push((dim, pos, false, 0));
    }
}

/// `explosion_detonate`: blown up by another blast (`wasExploded`).
pub fn exploded(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let dim = host.dimension().to_owned();
    if is_obsidian_tnt(&*host, &dim, pos) {
        PENDING.lock().unwrap().push((dim, pos, true, 0));
    }
}

/// `explosion_start`: a primed obsidian TNT's own radius-4 blast is replaced. True to cancel.
pub fn explosion(source: Option<u32>, center: [f64; 3]) -> bool {
    let Some(source) = source else { return false };
    let Some(dim) = PRIMED.lock().unwrap().remove(&source) else { return false };
    BLASTS.lock().unwrap().push((dim, center));
    true
}

/// Server tick: finds the entities of TNT primed since the last tick, and sets off replaced blasts.
pub fn tick(host: &mut dyn ServerHost) {
    let pending = std::mem::take(&mut *PENDING.lock().unwrap());
    let mut keep = Vec::new();
    for (dim, pos, short, tries) in pending {
        let Some(level) = host.level(&dim) else { continue };
        let min = [f64::from(pos[0]), f64::from(pos[1]), f64::from(pos[2])];
        let max = [min[0] + 1.0, min[1] + 1.0, min[2] + 1.0];
        let found = level.entities_in(&*host, min, max).unwrap_or_default().into_iter().find(|e| {
            e.kind(&*host).is_some_and(|k| k.id(&*host) == "minecraft:tnt") && !PRIMED.lock().unwrap().contains_key(&e.id())
        });
        match found {
            Some(entity) => {
                let fuse = if short { short_fuse(FUSE, roll()) } else { FUSE };
                let _ = entity.set_fuse(host, fuse);
                PRIMED.lock().unwrap().insert(entity.id(), dim);
            }
            // The entity may come a tick later (blown-up TNT): look a few ticks, then give up.
            None if tries < 3 => keep.push((dim, pos, short, tries + 1)),
            None => {}
        }
    }
    PENDING.lock().unwrap().extend(keep);
    let blasts = std::mem::take(&mut *BLASTS.lock().unwrap());
    for (dim, center) in blasts {
        if let Some(level) = host.level(&dim) {
            let _ = level.explode(host, None, center, RADIUS, false, ExplosionInteraction::Tnt, ExplosionSettings::default());
        }
    }
    let mut primed = PRIMED.lock().unwrap();
    if primed.len() > 256 {
        // Entities that left without exploding (unloaded, killed): forget the oldest ids.
        let excess = primed.len() - 256;
        let old: Vec<u32> = primed.keys().take(excess).copied().collect();
        for id in old {
            primed.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blast_lit_fuse_is_a_quarter_to_three_eighths() {
        for r in 0..200 {
            let f = short_fuse(FUSE, r);
            assert!((12..37).contains(&f), "{f}");
        }
        assert_eq!(short_fuse(FUSE, 0), 12);
        assert_eq!(short_fuse(FUSE, 24), 36);
    }

    #[test]
    fn only_tracked_tnt_has_its_blast_replaced() {
        PRIMED.lock().unwrap().insert(7, "minecraft:overworld".into());
        assert!(!explosion(None, [0.0; 3]));
        assert!(!explosion(Some(8), [0.0; 3]));
        assert!(explosion(Some(7), [1.0, 2.0, 3.0]));
        assert!(!explosion(Some(7), [1.0, 2.0, 3.0]), "once");
        assert_eq!(BLASTS.lock().unwrap().pop(), Some(("minecraft:overworld".into(), [1.0, 2.0, 3.0])));
    }
}
