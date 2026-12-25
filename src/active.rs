//! A machine's `active` block state (`TileEntityMekanism.setActive`): it turns on at once, and
//! off only once `blockDeactivationDelay` ticks passed since it last stopped, so a machine that
//! stops and starts every few ticks doesn't flicker (or send a block update each time).
//!
//! What a machine does never reads this state: it is what clients light, sound and animate from.

use mod_api::{LevelRef, ServerHost};
use std::collections::HashMap;
use std::sync::Mutex;

/// The logistical sorter's and industrial alarm's own `delaySupplier`.
pub const SHORT: u64 = 3;

/// What the delay knows of one block (`currentActive`, `updateDelay`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shown {
    /// What the machine last asked for, which the state may not show yet.
    current: bool,
    /// The game time from which it may show as off again.
    until: i64,
}

type Place = (String, [i32; 3]);

/// The blocks that stopped less than their delay ago.
static WAITING: Mutex<Option<HashMap<Place, Shown>>> = Mutex::new(None);

/// `setActive`: what the state becomes now (`None`: it stays), and what to remember.
fn step(lit: bool, before: Option<Shown>, on: bool, now: i64, delay: u64) -> (Option<bool>, Option<Shown>) {
    let current = before.map_or(lit, |s| s.current);
    if on {
        return ((!lit).then_some(true), before.map(|s| Shown { current: true, ..s }));
    }
    let waiting = before.is_some_and(|s| now < s.until);
    if current && lit {
        // It stopped just now: at once unless it did so shortly before, and the wait starts anew.
        let after = Shown { current: false, until: now + delay as i64 };
        return ((!waiting).then_some(false), Some(after));
    }
    ((lit && !waiting).then_some(false), before)
}

/// `setActive` with the config's `blockDeactivationDelay`.
pub fn show(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], on: bool) {
    show_after(host, level, pos, on, crate::config::general::BLOCK_DEACTIVATION_DELAY.get() as u64);
}

/// `setActive` of a block with its own `delaySupplier`.
pub fn show_after(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], on: bool, delay: u64) {
    let Some(state) = level.block_property(&*host, pos, "active") else { return };
    let (lit, now) = (state == "true", level.game_time(&*host).unwrap_or(0));
    let change = {
        let mut waiting = WAITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let waiting = waiting.get_or_insert_with(HashMap::new);
        if on && lit && waiting.is_empty() {
            return;
        }
        let place = (host.dimension().to_owned(), pos);
        let (change, after) = step(lit, waiting.get(&place).copied(), on, now, delay);
        if let Some(after) = after {
            waiting.insert(place, after);
        }
        change
    };
    if let Some(on) = change {
        host.set_block_property(pos, "active", if on { "true" } else { "false" });
    }
}

/// `tickServer`'s `updateDelay`: blocks whose wait is over show what they last asked for, also
/// when nothing asks again (a machine that stopped ticking).
pub fn tick(host: &mut dyn ServerHost, level: LevelRef) {
    let now = level.game_time(&*host).unwrap_or(0);
    let mut over = Vec::new();
    {
        let mut waiting = WAITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(waiting) = waiting.as_mut().filter(|w| !w.is_empty()) else { return };
        let dimension = host.dimension();
        waiting.retain(|(place, pos), shown| {
            let done = place == dimension && now >= shown.until;
            if done && !shown.current {
                over.push(*pos);
            }
            !done
        });
    }
    for pos in over {
        if level.block_property(&*host, pos, "active").as_deref() == Some("true") {
            host.set_block_property(pos, "active", "false");
        }
    }
}

/// The world closed.
pub fn clear() {
    *WAITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine's block over some ticks: what it asks for each tick, and what the state shows.
    fn run(asks: &[bool], delay: u64) -> Vec<bool> {
        let (mut lit, mut shown) = (false, None);
        let mut out = Vec::new();
        for (now, on) in asks.iter().enumerate() {
            let (change, after) = step(lit, shown, *on, now as i64, delay);
            lit = change.unwrap_or(lit);
            shown = after;
            out.push(lit);
        }
        out
    }

    #[test]
    fn the_first_stop_shows_at_once() {
        assert_eq!(run(&[false, true, true, false, false], 60), [false, true, true, false, false]);
    }

    #[test]
    fn a_second_stop_waits_for_the_delay() {
        // Off at 1 (wait until 5), on again at 2, off at 3: that waits until 3 + 4.
        assert_eq!(
            run(&[true, false, true, false, false, false, false, false], 4),
            [true, false, true, true, true, true, true, false]
        );
        // Started again meanwhile: it never went dark.
        assert_eq!(run(&[true, false, true, false, true, true], 4), [true, false, true, true, true, true]);
    }

    #[test]
    fn no_delay_follows_the_machine() {
        assert_eq!(run(&[true, false, true, false], 0), [true, false, true, false]);
    }
}
