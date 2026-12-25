//! Retrogen (`QueuedRegenLevelData`, `GenHandler.generate`): Mekanism's ores and salt in chunks
//! of an older world generation version.
//!
//! Every chunk remembers the `userWorldGenVersion` it was generated or regenerated with (0:
//! none). While `enableRegeneration` is on, a chunk that loads with an older version than the
//! option waits in its dimension's queue; each tick works through the queue for up to 16 ms, or
//! while the tick has time left (`retrogenRespectAvailableTime`). A chunk gets every ore and
//! salt feature's retrogen variant (the converter's `<feature>_retrogen`: the same placement
//! without the biome filter, which `place_placed_feature` can't run) when its middle is in
//! `#mekanism:spawn_ores` (the biome modifiers' biomes), and the new version.

use crate::config::world;
use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, Compound, Holder, PlaceFeatureRefusal, ServerHost, Tag};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// `maximumDeltaTimeNanoSecs`.
const MOST: Duration = Duration::from_millis(16);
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

/// `MekanismAttachmentTypes.CHUNK_VERSION`.
static VERSION: AttachmentType<i32> = AttachmentType {
    namespace: "mekanism",
    name: "retrogen",
    default: || 0,
    codec: Some(AttachmentCodec { encode, decode }),
    copy_on_death: false,
    sync: false,
};

fn encode(v: &i32) -> Result<Compound, AttachmentError> {
    let mut c = Compound::new();
    c.insert("version".into(), Tag::Int(*v));
    Ok(c)
}

/// Before 0.6 a chunk only had a mark for "has the ores": that is version 1, so the first
/// version set doesn't place them twice.
fn decode(c: &Compound) -> Result<i32, AttachmentError> {
    match (c.get(&"version".into()), c.get(&"done".into())) {
        (Some(Tag::Int(v)), _) => Ok(*v),
        (_, Some(Tag::Byte(b))) => Ok(i32::from(*b != 0)),
        _ => Err(AttachmentError::Decode),
    }
}

/// A queued chunk (`chunksToGen`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Queued {
    /// Just generated: it gets the version.
    New([i32; 2]),
    /// Loaded from the save: it is regenerated when its version is older.
    Loaded([i32; 2]),
    /// `/mek retrogen` asked for it.
    Forced([i32; 2]),
}

/// Each dimension's queue.
static QUEUES: Mutex<Option<HashMap<String, VecDeque<Queued>>>> = Mutex::new(None);

fn queue<T>(dimension: &str, f: impl FnOnce(&mut VecDeque<Queued>) -> T) -> T {
    let mut queues = QUEUES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let queues = queues.get_or_insert_with(HashMap::new);
    if let Some(q) = queues.get_mut(dimension) {
        return f(q);
    }
    f(queues.entry(dimension.to_owned()).or_default())
}

/// What a chunk of `version` becomes with `wanted` set: `None` leaves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Mark,
    Generate,
}

fn action(queued: Queued, version: i32, wanted: i32, enabled: bool) -> Option<Action> {
    match queued {
        Queued::New(_) => (wanted > 0).then_some(Action::Mark),
        Queued::Loaded(_) => (enabled && version < wanted).then_some(Action::Generate),
        Queued::Forced(_) => enabled.then_some(Action::Generate),
    }
}

/// `onChunkLoad`.
pub fn chunk_load(event: &mod_api::ChunkLoadEvent<'_>) {
    if world::USER_GEN_VERSION.get() > 0 && (event.new || world::ENABLE_REGENERATION.get()) {
        queue(event.dimension, |q| q.push_back(if event.new { Queued::New(event.chunk) } else { Queued::Loaded(event.chunk) }));
    }
}

/// `/mek retrogen`: queues the loaded chunks of `chunks` in the dimension at hand, whatever their
/// version; which. None when retrogen is off.
pub fn force(host: &mut dyn ServerHost, chunks: &[[i32; 2]]) -> Option<Vec<[i32; 2]>> {
    if !world::ENABLE_REGENERATION.get() {
        return None;
    }
    let dimension = host.dimension().to_owned();
    let Some(level) = host.level(&dimension) else { return Some(Vec::new()) };
    let queued: Vec<[i32; 2]> = chunks.iter().copied().filter(|c| host.chunk(level, *c).is_some()).collect();
    queue(&dimension, |q| {
        for chunk in &queued {
            if !q.contains(&Queued::Forced(*chunk)) {
                q.push_back(Queued::Forced(*chunk));
            }
        }
    });
    Some(queued)
}

/// `tickLevel`, on the server's `level_tick_post`.
pub fn tick(host: &mut dyn ServerHost, level: mod_api::LevelRef) {
    let dimension = host.dimension().to_owned();
    let mut left = queue(&dimension, |q| q.len());
    if left == 0 {
        return;
    }
    let (enabled, wanted) = (world::ENABLE_REGENERATION.get(), world::USER_GEN_VERSION.get().clamp(0, i64::from(i32::MAX)) as i32);
    let start = Instant::now();
    while left > 0 && start.elapsed() < MOST {
        if world::RETROGEN_RESPECT_AVAILABLE_TIME.get() && !host.server_has_time() {
            return;
        }
        left -= 1;
        let Some(queued) = queue(&dimension, VecDeque::pop_front) else { return };
        let (Queued::New(chunk) | Queued::Loaded(chunk) | Queued::Forced(chunk)) = queued;
        if host.chunk(level, chunk).is_none() {
            continue; // unloaded since: it queues again when it loads
        }
        let version = VERSION.get_existing(host.attachments(), Holder::Chunk(chunk)).ok().flatten().unwrap_or(0);
        match action(queued, version, wanted, enabled) {
            None => continue,
            Some(Action::Mark) => {}
            Some(Action::Generate) => {
                if !generate(host, level, chunk) {
                    // The 3×3 ring around it isn't loaded yet: try again later.
                    queue(&dimension, |q| q.push_back(queued));
                    continue;
                }
            }
        }
        let _ = VERSION.set(host.attachments(), Holder::Chunk(chunk), wanted);
    }
}

/// `GenHandler.generate`: the features in one chunk. False while its neighbours aren't loaded.
fn generate(host: &mut dyn ServerHost, level: mod_api::LevelRef, chunk: [i32; 2]) -> bool {
    let middle = [chunk[0] * 16 + 8, 0, chunk[1] * 16 + 8];
    let spawns = level.biome_at(&*host, middle).and_then(|b| level.biome_in_tag(&*host, &b, "mekanism:spawn_ores")).unwrap_or(false);
    let origin = [chunk[0] * 16, 0, chunk[1] * 16];
    !spawns
        || !FEATURES
            .iter()
            .any(|feature| matches!(level.place_placed_feature(host, &format!("mekanism:{feature}_retrogen"), origin), Err(PlaceFeatureRefusal::NotLoaded)))
}

/// The world closed.
pub fn clear() {
    *QUEUES.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_older_than_the_version_are_regenerated() {
        let (new, loaded, forced) = (Queued::New([0, 0]), Queued::Loaded([0, 0]), Queued::Forced([0, 0]));
        assert_eq!(action(new, 0, 0, true), None);
        assert_eq!(action(new, 0, 3, false), Some(Action::Mark));
        assert_eq!(action(loaded, 0, 0, true), None);
        assert_eq!(action(loaded, 0, 1, true), Some(Action::Generate));
        assert_eq!(action(loaded, 0, 1, false), None);
        assert_eq!(action(loaded, 2, 2, true), None);
        assert_eq!(action(forced, 2, 2, true), Some(Action::Generate));
        assert_eq!(action(forced, 0, 0, false), None);
    }

    #[test]
    fn an_older_mark_is_the_first_version() {
        assert_eq!(decode(&encode(&7).unwrap()), Ok(7));
        let mut old = Compound::new();
        old.insert("done".into(), Tag::Byte(1));
        assert_eq!(decode(&old), Ok(1));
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
