//! Writing a block entity's saved data without its open screen noticing.
//!
//! Horizon's `merge_data` loads the block entity again from what it saves, and its menu data
//! slots (`ContainerData`, here the values a screen draws) are not saved: they are empty until
//! the block's next tick fills them. A menu synced in between shows zeros, so a machine a tube
//! fills every tick had a screen that blinked: no energy, no progress, no side tabs. In Java
//! both live in the block entity's own fields, and a write to one leaves the other alone.
//!
//! Every write of the mod goes through [`EntityData`], which puts the slots back.

use mod_api::{BlockEntityError, BlockEntityRef, Compound, ServerHost};

/// `merge_data` and its relatives, keeping the menu data slots.
pub trait EntityData {
    /// `merge_data`: `patch` into the saved data, and an update to clients.
    fn merge(self, host: &mut dyn ServerHost, patch: Compound) -> Result<bool, BlockEntityError>;
    /// `merge_data_quiet`: [`merge`](Self::merge) without the update.
    fn merge_quiet(self, host: &mut dyn ServerHost, patch: Compound) -> Result<bool, BlockEntityError>;
    /// `replace_data`: `data` instead of the saved data.
    fn replace(self, host: &mut dyn ServerHost, data: Compound) -> Result<bool, BlockEntityError>;
}

impl EntityData for BlockEntityRef {
    fn merge(self, host: &mut dyn ServerHost, patch: Compound) -> Result<bool, BlockEntityError> {
        keeping_slots(self, host, |host| self.merge_data(host, patch))
    }

    fn merge_quiet(self, host: &mut dyn ServerHost, patch: Compound) -> Result<bool, BlockEntityError> {
        keeping_slots(self, host, |host| self.merge_data_quiet(host, patch))
    }

    fn replace(self, host: &mut dyn ServerHost, data: Compound) -> Result<bool, BlockEntityError> {
        keeping_slots(self, host, |host| self.replace_data(host, data))
    }
}

/// `write`, then `entity`'s menu data slots as they were before it.
fn keeping_slots(
    entity: BlockEntityRef, host: &mut dyn ServerHost, write: impl FnOnce(&mut dyn ServerHost) -> Result<bool, BlockEntityError>,
) -> Result<bool, BlockEntityError> {
    // The SDK's fake host has no menu data and panics when asked; the game test
    // `machine/purification_chamber` checks this in the real game.
    if cfg!(host_tests) {
        return write(host);
    }
    let slots = entity.data_slots(&*host).filter(|s| !s.is_empty());
    let place = entity.level(&*host).zip(entity.position(&*host));
    let done = write(&mut *host);
    if let (Ok(true), Some(slots), Some((level, pos))) = (&done, slots, place)
        // The load made a new block entity, which the old handle may not reach.
        && let Some(entity) = host.block_entity(level, pos)
    {
        let _ = entity.set_data_slots(host, slots);
    }
    done
}

#[cfg(test)]
mod tests {
    /// A write past [`super::EntityData`] makes the block's open screen blink.
    #[test]
    fn every_write_keeps_the_menu_data() {
        let raw = ["merge_data(", "merge_data_quiet(", "replace_data(", "replace_data_quiet("].map(|c| format!(".{c}"));
        let mut bad = Vec::new();
        for entry in std::fs::read_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("entity_data.rs") {
                continue;
            }
            for (n, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
                if raw.iter().any(|c| line.contains(c.as_str())) {
                    bad.push(format!("{}:{}", path.display(), n + 1));
                }
            }
        }
        assert!(bad.is_empty(), "use crate::entity_data::EntityData at {bad:?}");
    }
}
