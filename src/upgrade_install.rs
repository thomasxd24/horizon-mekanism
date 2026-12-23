//! The time an upgrade takes to install (`TileComponentUpgrade.tickServer`): an upgrade put into
//! a block counts only after `UPGRADE_TICKS_REQUIRED` (20) ticks, when as many as the kind's max
//! allows go in at once; the upgrade window's install arrow (`ProgressType.INSTALLING`) fills over
//! those ticks.
//!
//! Adapted: the port keeps the installed upgrades in the block's two upgrade slots, so what is
//! installed is a count per slot, saved under [`KEY`]: a stack added to (or swapped into) a slot
//! waits the 20 ticks, a stack taken out stops counting at once (Mekanism's uninstall is
//! immediate too). A block seen for the first time counts what it already holds as installed, so
//! worlds from before and blocks placed from an item that kept its upgrades lose nothing. The
//! screen reads the ticks from the side menu data (`sides::shown_install`).

use mod_api::{Compound, Tag};

/// `UPGRADE_TICKS_REQUIRED` (`SharedConstants.TICKS_PER_SECOND`).
pub const TICKS: i32 = 20;
/// The saved state.
pub const KEY: &str = "upgrade_install";

/// Each upgrade slot's kind and how many of its stack are installed, and how far the install
/// in progress has run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Install {
    pub slots: [(String, u32); 2],
    pub ticks: i32,
}

impl Install {
    pub fn read(nbt: &Compound) -> Option<Self> {
        let Some(Tag::Compound(c)) = nbt.get(&KEY.into()) else { return None };
        let slot = |k: &str, n: &str| {
            let kind = match c.get(&k.into()) {
                Some(Tag::String(s)) => s.to_string_lossy(),
                _ => String::new(),
            };
            let count = match c.get(&n.into()) {
                Some(Tag::Int(v)) => (*v).max(0) as u32,
                _ => 0,
            };
            (kind, count)
        };
        let ticks = match c.get(&"ticks".into()) {
            Some(Tag::Int(v)) => (*v).clamp(0, TICKS),
            _ => 0,
        };
        Some(Install { slots: [slot("kind0", "count0"), slot("kind1", "count1")], ticks })
    }

    pub fn write(&self, nbt: &mut Compound) {
        let mut c = Compound::new();
        for (i, (kind, count)) in self.slots.iter().enumerate() {
            c.insert(format!("kind{i}").as_str().into(), Tag::String(kind.as_str().into()));
            c.insert(format!("count{i}").as_str().into(), Tag::Int(*count as i32));
        }
        c.insert("ticks".into(), Tag::Int(self.ticks));
        nbt.insert(KEY.into(), Tag::Compound(c));
    }

    /// How many of `count` upgrades of `kind` in slot `i` are installed.
    pub fn installed(&self, i: usize, kind: &str, count: u32) -> u32 {
        let (k, n) = &self.slots[i.min(1)];
        if k == kind { (*n).min(count) } else { 0 }
    }

}

/// One tick of `TileComponentUpgrade`: `now` is what each slot holds (kind and count; `None`
/// when empty or not an upgrade), `max` a kind's most (`Upgrade.max`). `prev` is the saved state,
/// `None` for a block seen the first time.
pub fn step(prev: Option<Install>, now: &[Option<(String, u32)>; 2], max: impl Fn(&str) -> u32) -> Install {
    let Some(mut st) = prev else {
        let slots = [0, 1].map(|i| now[i].as_ref().map(|(k, n)| (k.clone(), (*n).min(max(k)))).unwrap_or_default());
        return Install { slots, ticks: 0 };
    };
    let mut waiting = false;
    for (i, slot) in now.iter().enumerate() {
        match slot {
            None => st.slots[i] = Default::default(),
            Some((k, n)) => {
                if st.slots[i].0 != *k {
                    st.slots[i] = (k.clone(), 0);
                }
                let target = (*n).min(max(k));
                st.slots[i].1 = st.slots[i].1.min(target);
                waiting |= st.slots[i].1 < target;
            }
        }
    }
    if !waiting {
        st.ticks = 0;
    } else if st.ticks < TICKS {
        st.ticks += 1;
    } else {
        for (i, slot) in now.iter().enumerate() {
            if let Some((k, n)) = slot {
                st.slots[i].1 = (*n).min(max(k));
            }
        }
        st.ticks = 0;
    }
    st
}

#[cfg(test)]
mod tests {
    use super::*;

    fn max(k: &str) -> u32 {
        if k == "mekanism:muffling" { 1 } else { 8 }
    }

    fn speed(n: u32) -> Option<(String, u32)> {
        Some(("mekanism:speed".into(), n))
    }

    #[test]
    fn an_upgrade_put_in_counts_after_twenty_ticks() {
        let mut st = step(None, &[None, None], max);
        assert_eq!(st.installed(0, "mekanism:speed", 4), 0);
        for t in 1..=TICKS {
            st = step(Some(st), &[speed(4), None], max);
            assert_eq!(st.installed(0, "mekanism:speed", 4), 0, "tick {t}");
            assert_eq!(st.ticks, t);
        }
        st = step(Some(st), &[speed(4), None], max);
        assert_eq!(st.installed(0, "mekanism:speed", 4), 4);
        assert_eq!(st.ticks, 0);
        // Taking two out counts at once; putting them back waits again.
        st = step(Some(st), &[speed(2), None], max);
        assert_eq!(st.installed(0, "mekanism:speed", 2), 2);
        st = step(Some(st), &[speed(4), None], max);
        assert_eq!((st.installed(0, "mekanism:speed", 4), st.ticks), (2, 1));
    }

    #[test]
    fn a_block_seen_first_keeps_what_it_holds_and_extras_never_wait() {
        let st = step(None, &[speed(5), Some(("mekanism:muffling".into(), 3))], max);
        assert_eq!(st.installed(0, "mekanism:speed", 5), 5);
        assert_eq!(st.installed(1, "mekanism:muffling", 3), 1);
        // A stack over the max installs only the max, and nothing waits after.
        let st = step(Some(st), &[speed(5), Some(("mekanism:muffling".into(), 3))], max);
        assert_eq!(st.ticks, 0);
        // A swapped kind starts from none.
        let st = step(Some(st), &[Some(("mekanism:energy".into(), 5)), None], max);
        assert_eq!((st.installed(0, "mekanism:energy", 5), st.ticks), (0, 1));
        let mut nbt = Compound::new();
        st.write(&mut nbt);
        assert_eq!(Install::read(&nbt), Some(st));
    }
}
