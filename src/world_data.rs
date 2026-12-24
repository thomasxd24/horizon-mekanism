//! World-wide saved data (Mekanism's `SavedData`: security, entangloporter and other
//! frequencies), kept in memory while the server runs and saved as an attachment on the
//! overworld, read when the overworld opens and written each time it saves.
//!
//! Horizon's level attachments address the host's current level, and the overworld is open
//! from before the first tick to after the last save, so it holds the data for every dimension.

use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, Compound, Holder, ServerHost};
use std::sync::Mutex;

const OVERWORLD: &str = "minecraft:overworld";

struct Store {
    data: Option<Compound>,
    /// Bumped each time the data is replaced by a load or cleared, so caches know to reread.
    generation: u64,
}

static STORE: Mutex<Store> = Mutex::new(Store { data: None, generation: 0 });

fn encode(c: &Compound) -> Result<Compound, AttachmentError> {
    Ok(c.clone())
}

fn decode(c: &Compound) -> Result<Compound, AttachmentError> {
    Ok(c.clone())
}

static SAVED: AttachmentType<Compound> = AttachmentType {
    namespace: "mekanism",
    name: "world_data",
    default: Compound::new,
    codec: Some(AttachmentCodec { encode, decode }),
    copy_on_death: false,
    sync: false,
};

/// The data's generation (see `Store::generation`).
pub fn generation() -> u64 {
    STORE.lock().unwrap().generation
}

/// A section of the data, e.g. `security`.
pub fn section(name: &str) -> Option<Compound> {
    match STORE.lock().unwrap().data.as_ref().and_then(|d| d.get(&name.into())) {
        Some(mod_api::Tag::Compound(c)) => Some(c.clone()),
        _ => None,
    }
}

pub fn set_section(name: &str, value: Compound) {
    STORE.lock().unwrap().data.get_or_insert_with(Compound::new).insert(name.into(), mod_api::Tag::Compound(value));
}

/// `level_load`: the overworld opening brings back what was saved (and drops what an earlier
/// world of this process left).
pub fn level_load(host: &mut dyn ServerHost, dimension: &str) {
    if dimension != OVERWORLD || host.dimension() != OVERWORLD {
        return;
    }
    let saved = SAVED.get_existing(host.attachments(), Holder::Level).ok().flatten().unwrap_or_default();
    let mut store = STORE.lock().unwrap();
    store.data = Some(saved);
    store.generation += 1;
}

/// `level_save`: the overworld saving writes the data with it.
pub fn level_save(host: &mut dyn ServerHost, dimension: &str) {
    if dimension != OVERWORLD || host.dimension() != OVERWORLD {
        return;
    }
    crate::entangloporter::flush();
    let data = STORE.lock().unwrap().data.clone().unwrap_or_default();
    let _ = SAVED.set(host.attachments(), Holder::Level, data);
}

/// `server_stopped`: nothing carries over into the next world.
pub fn clear() {
    let mut store = STORE.lock().unwrap();
    store.data = None;
    store.generation += 1;
}

#[cfg(test)]
static TESTING: Mutex<()> = Mutex::new(());

/// Held by a test that reads back what it kept here: [`clear`]'s own test empties the store.
#[cfg(test)]
pub(crate) fn test_guard() -> std::sync::MutexGuard<'static, ()> {
    TESTING.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_are_kept_and_a_clear_starts_a_new_generation() {
        let _world = test_guard();
        let before = generation();
        let mut c = Compound::new();
        c.insert("x".into(), mod_api::Tag::Int(3));
        set_section("test_section", c.clone());
        assert_eq!(section("test_section"), Some(c));
        clear();
        assert!(generation() > before);
        assert_eq!(section("test_section"), None);
    }
}
