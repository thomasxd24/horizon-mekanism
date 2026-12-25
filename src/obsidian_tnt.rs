//! Obsidian TNT (`BlockObsidianTNT`, `EntityObsidianTNT`): TNT with a 5-second fuse and a blast
//! of radius 12 (`obsidianTNTDelay`, `obsidianTNTBlastRadius`).
//!
//! Adapted: the block is vanilla TNT underneath, so it primes as vanilla's does into a vanilla
//! primed TNT; the port then gives that entity what `EntityObsidianTNT.setData` does (the fuse,
//! the block vanilla's `TntRenderer` draws, the blast radius: all saved with the entity), and
//! swaps the blast of one it still tracks for its own radius-12 one.

use mod_api::{Compound, ExplosionInteraction, ExplosionSettings, Registrar, ServerHost, Tag};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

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
static LAVA: OnceLock<mod_api::ParticleKey> = OnceLock::new();

pub fn register(r: &mut dyn Registrar) {
    let _ = LAVA.set(r.particle_key("minecraft:lava"));
}

/// The entity data that makes a primed TNT an obsidian one (`EntityObsidianTNT.setData`): the
/// block it is drawn as and its blast radius.
pub fn entity_data() -> Compound {
    let mut state = Compound::new();
    state.insert("Name".into(), Tag::String(ID.into()));
    let mut data = Compound::new();
    data.insert("block_state".into(), Tag::Compound(state));
    data.insert("explosion_power".into(), Tag::Float(RADIUS.to_bits()));
    data
}

/// `EntityObsidianTNT.tick`: a lava spark half a block up, every tick it burns.
fn sparks(host: &mut dyn ServerHost) {
    let Some(lava) = LAVA.get() else { return };
    let primed: Vec<(u32, String)> = PRIMED.lock().unwrap().iter().map(|(id, dim)| (*id, dim.clone())).collect();
    for (id, dim) in primed {
        let Some(at) = host.entity(id).and_then(|e| e.position(&*host)) else { continue };
        if let Some(level) = host.level(&dim) {
            let _ = level.send_particles(host, &mod_api::ParticleOptions::simple(*lava), None, [at[0], at[1] + 0.5, at[2]], [0.0; 3], 0.0, 1);
        }
    }
}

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

const TNT: &str = "minecraft:tnt";

/// A laser on the TNT at `pos` (`TileEntityBasicLaser.withFakePlayer`): lit (`onCaughtFire`) and
/// gone, though with the `tnt_explodes` rule off nothing is lit. False for any other block.
pub fn light(host: &mut dyn ServerHost, level: mod_api::LevelRef, pos: [i32; 3]) -> bool {
    let Some(state) = level.block_state(&*host, pos) else { return false };
    let obsidian = match state.block().id(&*host).to_string().as_str() {
        ID => true,
        TNT => false,
        _ => return false,
    };
    if !matches!(level.game_rule(&*host, "minecraft:tnt_explodes"), Ok(Some(mod_api::GameRuleValue::Bool(false)))) {
        let dim = host.dimension().to_owned();
        let at = [f64::from(pos[0]) + 0.5, f64::from(pos[1]), f64::from(pos[2]) + 0.5];
        // `PrimedTnt`: a small hop in a random direction.
        let turn = (roll() % 4096) as f64 / 4096.0 * std::f64::consts::TAU;
        let mut data = if obsidian { entity_data() } else { Compound::new() };
        data.insert("fuse".into(), Tag::Short(if obsidian { FUSE } else { 80 } as i16));
        data.insert("Motion".into(), Tag::List([-turn.sin() * 0.02, 0.2, -turn.cos() * 0.02].map(|v| Tag::Double(v.to_bits())).to_vec()));
        if let Some(id) = host.summon(&dim, TNT, at, data)
            && obsidian
        {
            PRIMED.lock().unwrap().insert(id, dim);
        }
        let _ = level.play_sound(host, "minecraft:entity.tnt.primed", at, mod_api::SoundSource::Blocks, 1.0, 1.0);
        let _ = level.game_event(host, "minecraft:prime_fuse", at, mod_api::GameEventContext::default());
    }
    let _ = level.remove_block(host, pos, false);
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
                let _ = entity.merge_nbt(host, entity_data());
                PRIMED.lock().unwrap().insert(entity.id(), dim);
            }
            // The entity may come a tick later (blown-up TNT): look a few ticks, then give up.
            None if tries < 3 => keep.push((dim, pos, short, tries + 1)),
            None => {}
        }
    }
    PENDING.lock().unwrap().extend(keep);
    sparks(host);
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
    fn a_primed_one_is_drawn_as_its_block() {
        let data = entity_data();
        let Some(Tag::Compound(state)) = data.get(&"block_state".into()) else { panic!("no block") };
        assert_eq!(state.get(&"Name".into()), Some(&Tag::String(ID.into())));
        assert_eq!(data.get(&"explosion_power".into()), Some(&Tag::Float(12f32.to_bits())));
    }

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
