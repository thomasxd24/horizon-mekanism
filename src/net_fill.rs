//! The fill clients see of a pipe or tube: its network's scale (`networks.rs`), as Mekanism's
//! `DynamicBufferedResourceNetwork.currentScale` is shared by every transmitter of a network
//! and sent to clients only when it moved a visible step.
//!
//! The scale is saved on each member (`net_fill`, thousandths, and `net_id`, what the network
//! holds), so its update tag, and so clients, change only when the scale moves a step.

use mod_api::{Compound, Tag};

/// The scale's unit: thousandths.
pub const UNIT: u64 = crate::networks::UNIT;

pub const FILL: &str = "net_fill";
pub const ID: &str = "net_id";

/// `DynamicBufferedResourceNetwork.computeContentScale`'s step: 0.02 a tick.
const STEP: u64 = UNIT / 50;

/// One tick of the shown scale (`computeContentScale`): at least the network's fill, rising a
/// step while it gives something out, else falling a step toward its fill.
pub fn smooth(prev: u64, fill: u64, moved: bool) -> u64 {
    let ret = prev.min(UNIT).max(fill);
    if moved && ret < UNIT {
        (ret + STEP).min(UNIT)
    } else if !moved && ret > 0 {
        ret.saturating_sub(STEP).max(fill)
    } else {
        ret
    }
}

/// [`save`] after a network tick: the shown scale smoothed from the saved one, still showing
/// what the network last held while it fades.
pub fn save_smoothed(nbt: &mut Compound, fill: u64, moved: bool, id: Option<&str>) -> bool {
    let before = read(nbt);
    let shown = smooth(before.as_ref().map_or(0, |b| b.0), fill, moved);
    let last = before.map(|b| b.1);
    save(nbt, shown, id.or(last.as_deref()))
}

/// Saves the network's scale on a member; true when it changed.
pub fn save(nbt: &mut Compound, fill: u64, id: Option<&str>) -> bool {
    let before = read(nbt);
    match id.filter(|_| fill > 0) {
        Some(id) => {
            nbt.insert(FILL.into(), Tag::Int(fill.min(UNIT) as i32));
            nbt.insert(ID.into(), Tag::String(id.into()));
        }
        None => {
            nbt.remove(&FILL.into());
            nbt.remove(&ID.into());
        }
    }
    read(nbt) != before
}

/// The saved scale: thousandths and what the network holds.
pub fn read(nbt: &Compound) -> Option<(u64, String)> {
    match (nbt.get(&FILL.into()), nbt.get(&ID.into())) {
        (Some(Tag::Int(f)), Some(Tag::String(id))) if *f > 0 => Some((*f as u64, id.to_string_lossy())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_eases_toward_the_fill() {
        // Flowing: a step above what it holds, up to full.
        assert_eq!(smooth(0, 100, true), 120);
        assert_eq!(smooth(990, 100, true), 1000);
        // Idle: a step down, never below what it holds.
        assert_eq!(smooth(500, 100, false), 480);
        assert_eq!(smooth(110, 100, false), 100);
        // Emptied: the last fluid fades out.
        let mut nbt = Compound::new();
        save(&mut nbt, 30, Some("minecraft:water"));
        assert!(save_smoothed(&mut nbt, 0, false, None));
        assert_eq!(read(&nbt), Some((10, "minecraft:water".into())));
        save_smoothed(&mut nbt, 0, false, None);
        assert_eq!(read(&nbt), None);
    }

    #[test]
    fn the_saved_scale_changes_only_when_it_moves() {
        let mut nbt = Compound::new();
        assert!(save(&mut nbt, 500, Some("minecraft:water")));
        assert!(!save(&mut nbt, 500, Some("minecraft:water")));
        assert_eq!(read(&nbt), Some((500, "minecraft:water".into())));
        assert!(save(&mut nbt, 0, None));
        assert_eq!(read(&nbt), None);
    }
}
