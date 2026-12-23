//! Retrogen (`GenHandler.generate`, `CommonWorldTickHandler`): Mekanism's ores and salt in
//! overworld chunks generated before the mod was there, behind the `retrogen` setting, off by
//! default as in Mekanism.
//!
//! A chunk generated with the mod is marked when it is made. One loaded from the save without
//! the mark waits in a queue; while the setting is on, a few a tick get every ore and salt
//! feature's retrogen variant (the converter's `<feature>_retrogen`: the same placement without
//! the biome filter, which `place_placed_feature` can't run) when the chunk's middle is in
//! `#mekanism:spawn_ores` (the biome modifiers' biomes), and are marked. With the setting off,
//! nothing is placed and nothing marked, so turning it on later still reaches them.

use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, Compound, Holder, PlaceFeatureRefusal, ServerHost, Tag};
use std::collections::VecDeque;
use std::sync::Mutex;

/// The setting's key on the mod's page (Mekanism's `world.retroGen` config).
pub const SETTING: &str = "retrogen";
const OVERWORLD: &str = "minecraft:overworld";
/// Chunks handled a tick (Mekanism spreads its queue over ticks too).
const PER_TICK: usize = 2;
/// The features Mekanism regenerates (`getMekanismFeatures`): each ore vein type, then salt.
pub const FEATURES: [&str; 11] = [
    "ore_tin_small",
    "ore_tin_large",
    "ore_osmium_upper",
    "ore_osmium_middle",
    "ore_osmium_small",
    "ore_uranium_small",
    "ore_uranium_buried",
    "ore_fluorite_normal",
    "ore_fluorite_buried",
    "ore_lead_normal",
    "salt",
];

/// The chunk's mark: retrogen done, or generated with the mod.
static DONE: AttachmentType<bool> = AttachmentType {
    namespace: "mekanism",
    name: "retrogen",
    default: || false,
    codec: Some(AttachmentCodec { encode, decode }),
    copy_on_death: false,
    sync: false,
};

fn encode(v: &bool) -> Result<Compound, AttachmentError> {
    let mut c = Compound::new();
    c.insert("done".into(), Tag::Byte(i8::from(*v)));
    Ok(c)
}

fn decode(c: &Compound) -> Result<bool, AttachmentError> {
    match c.get(&"done".into()) {
        Some(Tag::Byte(b)) => Ok(*b != 0),
        _ => Err(AttachmentError::Decode),
    }
}

/// Overworld chunks loaded and not yet looked at: position and whether just generated.
static QUEUE: Mutex<VecDeque<([i32; 2], bool)>> = Mutex::new(VecDeque::new());

/// What to do with a queued chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Marked already: nothing.
    Skip,
    /// Generated with the mod: mark it.
    Mark,
    /// Old and the setting on: place the features, then mark it.
    Generate,
    /// Old and the setting off: leave it unmarked for later.
    Leave,
}

pub fn action(marked: bool, new: bool, enabled: bool) -> Action {
    match (marked, new, enabled) {
        (true, _, _) => Action::Skip,
        (false, true, _) => Action::Mark,
        (false, false, true) => Action::Generate,
        (false, false, false) => Action::Leave,
    }
}

/// Whether the setting reads on.
pub fn enabled(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("true" | "1" | "on"))
}

/// `chunk_load`: queue overworld chunks.
pub fn chunk_load(event: &mod_api::ChunkLoadEvent<'_>) {
    if event.dimension == OVERWORLD {
        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back((event.chunk, event.new));
    }
}

/// Chunks `/mek retrogen` asked for, done again whether marked or not (`QueuedRegenLevelData`).
static FORCED: Mutex<VecDeque<[i32; 2]>> = Mutex::new(VecDeque::new());

/// `/mek retrogen`: queues the loaded overworld chunks of `chunks`; how many. None when
/// retrogen is off.
pub fn force(host: &mut dyn ServerHost, chunks: &[[i32; 2]]) -> Option<Vec<[i32; 2]>> {
    if !enabled(host.setting(crate::MOD_ID, SETTING).as_deref()) {
        return None;
    }
    let Some(level) = host.level(OVERWORLD).filter(|_| host.dimension() == OVERWORLD) else { return Some(Vec::new()) };
    let queued: Vec<[i32; 2]> = chunks.iter().copied().filter(|c| host.chunk(level, *c).is_some()).collect();
    FORCED.lock().unwrap_or_else(|e| e.into_inner()).extend(queued.iter().copied());
    Some(queued)
}

/// `level_tick_post` on the server: a few queued chunks of the overworld.
pub fn tick(host: &mut dyn ServerHost, level: mod_api::LevelRef) {
    if host.dimension() != OVERWORLD || host.level(OVERWORLD) != Some(level) {
        return;
    }
    let on = enabled(host.setting(crate::MOD_ID, SETTING).as_deref());
    for _ in 0..PER_TICK {
        let forced = FORCED.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
        let Some((chunk, new)) = forced.map(|c| (c, false)).or_else(|| QUEUE.lock().unwrap_or_else(|e| e.into_inner()).pop_front()) else { return };
        if host.chunk(level, chunk).is_none() {
            continue; // unloaded since: it queues again when it loads
        }
        let marked = forced.is_none() && DONE.get_existing(host.attachments(), Holder::Chunk(chunk)).ok().flatten().unwrap_or(false);
        match action(marked, new, on) {
            Action::Skip | Action::Leave => {}
            Action::Mark => {
                let _ = DONE.set(host.attachments(), Holder::Chunk(chunk), true);
            }
            Action::Generate => {
                let middle = [chunk[0] * 16 + 8, 0, chunk[1] * 16 + 8];
                let spawns = level.biome_at(&*host, middle).and_then(|b| level.biome_in_tag(&*host, &b, "mekanism:spawn_ores")).unwrap_or(false);
                if spawns {
                    let origin = [chunk[0] * 16, 0, chunk[1] * 16];
                    let mut waiting = false;
                    for feature in FEATURES {
                        if let Err(PlaceFeatureRefusal::NotLoaded) = level.place_placed_feature(host, &format!("mekanism:{feature}_retrogen"), origin) {
                            waiting = true;
                            break;
                        }
                    }
                    if waiting {
                        // The 3×3 ring around it isn't loaded yet: try again later.
                        match forced {
                            Some(c) => FORCED.lock().unwrap_or_else(|e| e.into_inner()).push_back(c),
                            None => QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back((chunk, new)),
                        }
                        continue;
                    }
                }
                let _ = DONE.set(host.attachments(), Holder::Chunk(chunk), true);
            }
        }
    }
}

/// `register`: the setting, off by default.
pub fn register(r: &mut dyn mod_api::Registrar) {
    let _ = r.register_setting(mod_api::SettingSpec::toggle(SETTING, "Retrogen: add ores to chunks made before Mekanism", false));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_chunks_wait_for_the_setting() {
        assert_eq!(action(true, false, true), Action::Skip);
        assert_eq!(action(false, true, false), Action::Mark);
        assert_eq!(action(false, false, true), Action::Generate);
        assert_eq!(action(false, false, false), Action::Leave);
        assert!(enabled(Some("true")) && !enabled(Some("false")) && !enabled(None));
        assert_eq!(decode(&encode(&true).unwrap()), Ok(true));
    }

    #[test]
    fn every_retrogen_feature_was_converted() {
        let root = env!("CARGO_MANIFEST_DIR");
        for f in FEATURES {
            let path = format!("{root}/data/mekanism/worldgen/placed_feature/{f}_retrogen.json");
            let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{path}"));
            assert!(!text.contains("minecraft:biome"), "{path}");
        }
    }
}
