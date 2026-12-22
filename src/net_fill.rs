//! The fill clients see of a line of pipes or tubes: one scale for the whole line, as
//! Mekanism's `DynamicBufferedResourceNetwork.currentScale` is shared by every transmitter of a
//! network and sent to clients only when it moved a visible step.
//!
//! The port has no network object (each pipe keeps its own buffer, `logistics.rs`), so a pipe
//! walks its line now and then, sums what every member holds and remembers the scale for all
//! of them; the others take it from there until it is due again. The scale is saved on each
//! pipe (`net_fill`, thousandths, and `net_id`, what the line holds), so its update tag, and
//! so clients, change only when the scale moves a step.

use mod_api::{Compound, Direction, Host, LevelRef, Tag};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

/// Ticks a walked line's scale is used before the line is walked again.
pub const REFRESH: i64 = 10;
/// Most transmitters a walk follows (as the network reader's walk).
const MAX_WALK: usize = 4096;
/// Remembered entries before the cache starts over.
const MAX_CACHE: usize = 65_536;
/// The scale's unit: thousandths.
pub const UNIT: u64 = 1000;

pub const FILL: &str = "net_fill";
pub const ID: &str = "net_id";

/// A line's scale as last worked out: when, in thousandths, and what it holds.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    at: i64,
    fill: u64,
    id: Option<String>,
}

/// Each member's line scale, by dimension and position.
type Cache = HashMap<(String, [i32; 3]), Seen>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// One member's contents: what it holds, how much, and its capacity.
pub type Held = (Option<String>, u64, u64);

/// The scale of a line made of `members`' contents: the resource held most, and how full the
/// line is of it in thousandths (members holding something else don't count, as a network
/// holds one resource). `None` when the line holds nothing.
pub fn scale(members: &[Held]) -> (u64, Option<String>) {
    let mut by_id: HashMap<&str, u64> = HashMap::new();
    for (id, amount, _) in members {
        if let Some(id) = id.as_deref().filter(|_| *amount > 0) {
            *by_id.entry(id).or_default() += amount;
        }
    }
    let Some((id, _)) = by_id.iter().max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0))) else { return (0, None) };
    let id = (*id).to_owned();
    let (mut amount, mut capacity) = (0u64, 0u64);
    for (held, a, c) in members {
        match held.as_deref() {
            Some(h) if h != id && *a > 0 => {}
            _ => {
                amount = amount.saturating_add(if held.as_deref() == Some(id.as_str()) { *a } else { 0 });
                capacity = capacity.saturating_add(*c);
            }
        }
    }
    if amount == 0 || capacity == 0 {
        return (0, None);
    }
    // At least one step while it holds anything (a pipe never shows empty with fluid in it).
    let fill = ((u128::from(amount.min(capacity)) * u128::from(UNIT)) / u128::from(capacity)).max(1) as u64;
    (fill, Some(id))
}

fn step(pos: [i32; 3], d: Direction) -> [i32; 3] {
    let n = d.normal();
    [pos[0] + n[0], pos[1] + n[1], pos[2] + n[2]]
}

/// The members of the line through `start`: connected positions `same` says belong to it.
pub fn line(start: [i32; 3], same: impl Fn([i32; 3]) -> bool) -> Vec<[i32; 3]> {
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([start]);
    let mut out = Vec::new();
    while let Some(pos) = queue.pop_front() {
        out.push(pos);
        for d in Direction::ALL {
            let next = step(pos, d);
            if seen.len() < MAX_WALK && !seen.contains(&next) && same(next) {
                seen.insert(next);
                queue.push_back(next);
            }
        }
    }
    out
}

/// The scale of the line of the pipe or tube at `pos` (`family` as `readers::family`), worked
/// out at most every [`REFRESH`] ticks for the whole line. `held` reads a member's contents.
pub fn of(host: &dyn Host, level: LevelRef, pos: [i32; 3], family: usize, held: impl Fn(&Compound, &str) -> Held) -> (u64, Option<String>) {
    let dim = host.dimension().to_owned();
    let now = level.game_time(host).unwrap_or(0);
    {
        let cache = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(s) = cache.as_ref().and_then(|c| c.get(&(dim.clone(), pos))).filter(|s| (0..REFRESH).contains(&(now - s.at))) {
            return (s.fill, s.id.clone());
        }
    }
    let same = |p: [i32; 3]| level.block(host, p).is_some_and(|b| crate::readers::family(&b.id(host)) == Some(family));
    let members = line(pos, same);
    let contents: Vec<Held> = members
        .iter()
        .map(|p| {
            let id = level.block(host, *p).map(|b| b.id(host)).unwrap_or_default();
            match host.block_entity(level, *p).and_then(|e| e.data(host)) {
                Some(nbt) => held(&nbt, &id),
                None => (None, 0, crate::readers::capacity_of(&id, family)),
            }
        })
        .collect();
    let (fill, id) = scale(&contents);
    let mut cache = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() + members.len() > MAX_CACHE {
        map.clear();
    }
    for p in members {
        map.insert((dim.clone(), p), Seen { at: now, fill, id: id.clone() });
    }
    (fill, id)
}

/// Saves the line's scale on a member; true when it changed.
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

/// The saved scale: thousandths and what the line holds.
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
    fn a_line_shows_one_scale_of_what_it_holds_most() {
        let water = |a| (Some("minecraft:water".to_owned()), a, 2_000);
        // Full near the source, empty far away: half full as a whole.
        assert_eq!(scale(&[water(2_000), water(1_000), (None, 0, 2_000), (None, 0, 2_000)]), (375, Some("minecraft:water".into())));
        assert_eq!(scale(&[(None, 0, 2_000)]), (0, None));
        // A pipe of lava in a water line isn't part of the water network.
        let lava = (Some("minecraft:lava".to_owned()), 100, 2_000);
        assert_eq!(scale(&[water(2_000), lava]), (1_000, Some("minecraft:water".into())));
        // A drop in a long line still shows.
        assert_eq!(scale(&[water(1), (None, 0, 128_000)]).0, 1);
    }

    #[test]
    fn a_walk_follows_connected_members_only() {
        let pipes: HashSet<[i32; 3]> = [[0, 0, 0], [1, 0, 0], [2, 0, 0], [2, 1, 0], [5, 0, 0]].into();
        let mut found = line([0, 0, 0], |p| pipes.contains(&p));
        found.sort();
        assert_eq!(found, [[0, 0, 0], [1, 0, 0], [2, 0, 0], [2, 1, 0]]);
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
