//! What a multiblock holds belongs to the structure, as Mekanism's `MultiblockManager` keeps it:
//! a world cache (`MultiblockCache`) by the structure's id, which every member remembers.
//!
//! A formed multiblock here keeps its contents in one block entity (the lowest corner, or the
//! SPS's keeper), and every member with a block entity saves a [`Link`]: the structure's id and
//! where it is kept. Breaking the keeper moves its contents into a cache saved on the level (the
//! `mekanism:multiblock_caches` attachment) under that id; the block's own copy is emptied, so
//! its drop doesn't carry them. Breaking any other block leaves the contents in the keeper.
//!
//! A member of a formed structure that remembers another one brings what that one held
//! (`FormationProtocol`: the caches of every id found are merged into one,
//! `MultiblockCache.merge`): the cache under its id, or, when a smaller structure forms without
//! the old keeper, what is still in it. Each tank adds up when it holds the same thing or one
//! side is empty, and keeps the first one's otherwise; a radioactive rest leaks where the
//! structure stands (`rejectedChemicals`). Temperatures meet by heat capacity
//! (`mergeCapacitors`).
//!
//! Caches of a world saved before structures had ids have none: they go back to the structure that covers their spot.

use crate::entity_data::EntityData;
use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, BlockKey, Compound, Holder, LevelRef, ServerHost, Tag};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

/// One multiblock kind: the blocks that make it up and the saved-data keys of its contents.
struct Family {
    name: &'static str,
    blocks: Vec<BlockKey>,
    keys: &'static [&'static str],
    /// Where the formed structure a block is part of keeps its contents.
    keeper: KeeperAt,
}

/// [`Family::keeper`].
pub type KeeperAt = fn(&dyn mod_api::Host, LevelRef, [i32; 3]) -> Option<[i32; 3]>;

static FAMILIES: Mutex<Vec<Family>> = Mutex::new(Vec::new());

/// Makes `blocks` one multiblock kind `name`, whose keeper holds its contents under `keys`.
pub fn add_family(name: &'static str, blocks: Vec<BlockKey>, keys: &'static [&'static str], keeper: KeeperAt) {
    FAMILIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Family { name, blocks, keys, keeper });
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub family: String,
    pub pos: [i32; 3],
    pub data: Compound,
    /// The structure it is of; 0 for whichever covers `pos`.
    pub id: i64,
    /// That structure's size ([`Link::size`]).
    pub size: i32,
}

/// What a member remembers of its structure (`TileEntityMultiblock.cachedID`), saved in its
/// block entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub id: i64,
    /// The keeper it was formed with.
    pub home: [i32; 3],
    /// Its walls (a tower: its height), what its heat capacity goes by.
    pub size: i32,
}

/// The [`Link`]'s key in a member's data; not contents, so a drop doesn't carry it.
pub const LINK: &str = "multiblock";

impl Link {
    pub fn read(nbt: &Compound) -> Option<Self> {
        let Some(Tag::Compound(c)) = nbt.get(&LINK.into()) else { return None };
        let int = |k: &str| match c.get(&k.into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        match c.get(&"id".into()) {
            Some(Tag::Long(id)) if *id != 0 => Some(Link { id: *id, home: [int("x"), int("y"), int("z")], size: int("size") }),
            _ => None,
        }
    }

    fn write(&self, nbt: &mut Compound) {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::Long(self.id));
        for (k, v) in [("x", self.home[0]), ("y", self.home[1]), ("z", self.home[2]), ("size", self.size)] {
            c.insert(k.into(), Tag::Int(v));
        }
        nbt.insert(LINK.into(), Tag::Compound(c));
    }
}

/// `MultiblockManager.getUniqueInventoryID`.
fn new_id() -> i64 {
    static LAST: AtomicI64 = AtomicI64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as i64);
    LAST.fetch_max(now - 1, Ordering::Relaxed);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Caches(pub Vec<Entry>);

fn encode(c: &Caches) -> Result<Compound, AttachmentError> {
    let list = c
        .0
        .iter()
        .map(|e| {
            let mut t = Compound::new();
            t.insert("family".into(), Tag::String(e.family.as_str().into()));
            t.insert("x".into(), Tag::Int(e.pos[0]));
            t.insert("y".into(), Tag::Int(e.pos[1]));
            t.insert("z".into(), Tag::Int(e.pos[2]));
            t.insert("data".into(), Tag::Compound(e.data.clone()));
            if e.id != 0 {
                t.insert("id".into(), Tag::Long(e.id));
            }
            t.insert("size".into(), Tag::Int(e.size));
            Tag::Compound(t)
        })
        .collect();
    let mut out = Compound::new();
    out.insert("caches".into(), Tag::List(list));
    Ok(out)
}

fn decode(c: &Compound) -> Result<Caches, AttachmentError> {
    let Some(Tag::List(list)) = c.get(&"caches".into()) else { return Ok(Caches::default()) };
    let int = |c: &Compound, k: &str| match c.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    Ok(Caches(
        list.iter()
            .filter_map(|t| match t {
                Tag::Compound(e) => match (e.get(&"family".into()), e.get(&"data".into())) {
                    (Some(Tag::String(f)), Some(Tag::Compound(d))) => {
                        let id = match e.get(&"id".into()) {
                            Some(Tag::Long(id)) => *id,
                            _ => 0,
                        };
                        Some(Entry { family: f.to_string_lossy(), pos: [int(e, "x"), int(e, "y"), int(e, "z")], data: d.clone(), id, size: int(e, "size") })
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect(),
    ))
}

/// `MultiblockManager`'s saved data, on the level.
static CACHES: AttachmentType<Caches> = AttachmentType {
    namespace: "mekanism",
    name: "multiblock_caches",
    default: Caches::default,
    codec: Some(AttachmentCodec { encode, decode }),
    copy_on_death: false,
    sync: false,
};

/// The caches of each dimension, read from the level once.
static LOADED: Mutex<Option<HashMap<String, Caches>>> = Mutex::new(None);

fn with_caches<R>(host: &mut dyn ServerHost, f: impl FnOnce(&mut Caches) -> (R, bool)) -> R {
    let dim = host.dimension().to_owned();
    let mut loaded = LOADED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let map = loaded.get_or_insert_with(HashMap::new);
    let caches = map.entry(dim).or_insert_with(|| CACHES.get_existing(host.attachments(), Holder::Level).ok().flatten().unwrap_or_default());
    let (r, changed) = f(caches);
    if changed {
        let _ = if caches.0.is_empty() {
            CACHES.remove(host.attachments(), Holder::Level).map(|_| ())
        } else {
            CACHES.set(host.attachments(), Holder::Level, caches.clone())
        };
    }
    r
}

/// Whether a value holds anything: a positive number or a non-empty name anywhere in it.
pub fn has_content(tag: &Tag) -> bool {
    match tag {
        Tag::Long(v) => *v > 0,
        Tag::Int(v) => *v > 0,
        Tag::Compound(c) => c.iter().any(|(_, t)| has_content(t)),
        Tag::List(l) => l.iter().any(has_content),
        _ => false,
    }
}

/// `keys` of `data`, and whether they hold anything (a setting of its own, a byte, too).
pub(crate) fn contents(data: &Compound, keys: &[&str]) -> (Compound, bool) {
    let mut out = Compound::new();
    let mut any = false;
    for k in keys {
        if let Some(t) = data.get(&(*k).into()) {
            any |= has_content(t) || matches!(t, Tag::Byte(v) if *v > 0);
            out.insert((*k).into(), t.clone());
        }
    }
    (out, any)
}

/// `t` with nothing in it, of the same type.
fn emptied(t: &Tag) -> Tag {
    match t {
        Tag::Byte(_) => Tag::Byte(0),
        Tag::Long(_) => Tag::Long(0),
        Tag::Int(_) => Tag::Int(0),
        Tag::String(_) => Tag::String("".into()),
        Tag::List(_) => Tag::List(Vec::new()),
        _ => Tag::Compound(Compound::new()),
    }
}

/// A block is being broken: if it keeps a multiblock's contents, they move into the cache and
/// out of the block. Runs before its drop is made.
pub fn break_block(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let Some(level) = host.level(host.dimension()) else { return };
    let Some(block) = level.block(&*host, pos) else { return };
    let found = {
        let families = FAMILIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        families.iter().find(|f| f.blocks.contains(&block)).map(|f| (f.name, f.keys))
    };
    let Some((family, keys)) = found else { return };
    let Some(entity) = host.block_entity(level, pos) else { return };
    let nbt = entity.data(&*host).unwrap_or_default();
    let (data, any) = contents(&nbt, keys);
    if !any {
        return;
    }
    let link = own_link(&nbt, pos);
    with_caches(host, |c| {
        let data = data.clone();
        c.0.push(Entry { family: family.into(), pos, data, id: link.map_or(0, |l| l.id), size: link.map_or(0, |l| l.size) });
        ((), true)
    });
    let mut clear = Compound::new();
    for (k, t) in data.iter() {
        clear.insert(k.clone(), emptied(t));
    }
    let _ = entity.merge(host, clear);
}

/// The structure the block at `pos` keeps, by its data.
pub fn own_link(nbt: &Compound, pos: [i32; 3]) -> Option<Link> {
    Link::read(nbt).filter(|l| l.home == pos)
}

/// Whether a cache of `family` waits in this dimension for whichever structure covers it
/// (cheap: checked in memory).
pub fn pending(host: &mut dyn ServerHost, family: &str) -> bool {
    with_caches(host, |c| (c.0.iter().any(|e| e.id == 0 && e.family == family), false))
}

/// Whether a member of a structure of `family` has anything to [`restore`]: a cache waits for
/// it, it holds contents, it remembers no structure yet, or its second is up.
pub fn due(host: &mut dyn ServerHost, level: LevelRef, family: &str, pos: [i32; 3], nbt: &Compound) -> bool {
    let Some(link) = Link::read(nbt) else { return true };
    let slots = slots_of(family);
    if with_caches(host, |c| (c.0.iter().any(|e| (e.id == 0 || e.id == link.id) && (e.family == family || Some(e.family.as_str()) == slots)), false)) || holds(family, nbt) {
        return true;
    }
    let turn = pos.iter().fold(0i64, |n, p| n.wrapping_mul(31).wrapping_add(i64::from(*p)));
    (level.game_time(&*host).unwrap_or(0) + turn).rem_euclid(20) == 0
}

/// The cache family of a structure kind's slots, apart from its contents' own (`mb_slots.rs`).
pub fn slots_of(family: &str) -> Option<&'static str> {
    match family {
        "induction" => Some("induction_slots"),
        "dynamic_tank" => Some("dynamic_tank_slots"),
        "evaporation" => Some("evaporation_slots"),
        _ => None,
    }
}

/// Adds one cache beside any already at its spot.
pub fn push(host: &mut dyn ServerHost, entry: Entry) {
    with_caches(host, |c| {
        c.0.push(entry);
        ((), true)
    });
}

/// Takes every cache of `family` for whichever structure spans `min..=max`, oldest first,
/// unmerged.
pub fn take_all(host: &mut dyn ServerHost, family: &str, min: [i32; 3], max: [i32; 3]) -> Vec<Entry> {
    with_caches(host, |c| {
        let inside = |p: [i32; 3]| (0..3).all(|i| min[i] <= p[i] && p[i] <= max[i]);
        let (found, left): (Vec<_>, Vec<_>) = std::mem::take(&mut c.0).into_iter().partition(|e| e.id == 0 && e.family == family && inside(e.pos));
        c.0 = left;
        let changed = !found.is_empty();
        (found, changed)
    })
}

/// The kind of structure whose keeper the block at `pos` could be.
pub fn kind_at(host: &dyn mod_api::Host, level: LevelRef, pos: [i32; 3]) -> Option<&'static str> {
    let block = level.block(host, pos)?;
    let families = FAMILIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    families.iter().find(|f| f.blocks.contains(&block)).map(|f| f.name)
}

fn keys_of(family: &str) -> Option<&'static [&'static str]> {
    let families = FAMILIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    families.iter().find(|f| f.name == family).map(|f| f.keys)
}

/// Whether `nbt` holds contents of a `family` structure (a block that may have to hand them on).
pub fn holds(family: &str, nbt: &Compound) -> bool {
    keys_of(family).is_some_and(|keys| contents(nbt, keys).1)
}

/// The amount a tank's name pairs with: `<name>_amount`, or the compound's shared `amount`.
fn amount_key(c: &Compound, name: &str) -> String {
    let own = format!("{name}_amount");
    if c.contains_key(&own.as_str().into()) { own } else { "amount".to_owned() }
}

fn number(t: Option<&Tag>) -> i64 {
    match t {
        Some(Tag::Long(v)) => *v,
        Some(Tag::Int(v)) => i64::from(*v),
        _ => 0,
    }
}

/// What a merge couldn't keep of a tank: its name and how much.
type Rejected = Vec<(String, i64)>;

/// `MultiblockCache.merge` on saved contents, `b` into `a`: each tank (a name and the amount it
/// pairs with) adds up when both hold the same or one is empty, else keeps `a`'s and `b`'s is
/// `rejected`; other counts add up; temperatures average by the structures' `sizes`, as their
/// heat does by capacity; the rest keeps `a`'s.
pub fn merge(a: &Compound, b: &Compound, sizes: [i32; 2], rejected: &mut Rejected) -> Compound {
    let mut out = a.clone();
    let names = |c: &Compound| c.iter().filter(|(_, t)| matches!(t, Tag::String(_))).map(|(k, _)| k.to_string_lossy()).collect::<Vec<_>>();
    let mut tanks: Vec<(String, Vec<String>)> = Vec::new();
    for name in names(a).into_iter().chain(names(b)) {
        let amount = amount_key(if a.contains_key(&name.as_str().into()) { a } else { b }, &name);
        match tanks.iter_mut().find(|(k, _)| *k == amount) {
            Some((_, n)) if !n.contains(&name) => n.push(name),
            Some(_) => {}
            None => tanks.push((amount, vec![name])),
        }
    }
    let mut done: Vec<String> = Vec::new();
    for (amount, names) in &tanks {
        let key = amount.as_str().into();
        let (x, y) = (number(a.get(&key)), number(b.get(&key)));
        let id = |c: &Compound| names.iter().map(|n| c.get(&n.as_str().into()).cloned()).collect::<Vec<_>>();
        if y > 0 && (x <= 0 || id(a) == id(b)) {
            for n in names {
                if let Some(t) = b.get(&n.as_str().into()) {
                    out.insert(n.as_str().into(), t.clone());
                }
            }
            let sum = x.max(0).saturating_add(y);
            let int = matches!(a.get(&amount.as_str().into()).or(b.get(&amount.as_str().into())), Some(Tag::Int(_)));
            out.insert(key, if int { Tag::Int(sum.min(i64::from(i32::MAX)) as i32) } else { Tag::Long(sum) });
        } else if y > 0 {
            rejected.extend(id(b).into_iter().flatten().filter_map(|t| match t {
                Tag::String(s) if !s.to_string_lossy().is_empty() => Some((s.to_string_lossy(), y)),
                _ => None,
            }));
        }
        done.push(amount.clone());
        done.extend(names.iter().cloned());
    }
    for (k, t) in b.iter() {
        if done.contains(&k.to_string_lossy()) {
            continue;
        }
        let merged = match (a.get(k), t) {
            (None, t) => t.clone(),
            (Some(Tag::Long(x)), Tag::Long(y)) => Tag::Long(x.saturating_add(*y)),
            (Some(Tag::Int(x)), Tag::Int(y)) => Tag::Int(x.saturating_add(*y)),
            (Some(Tag::Double(x)), Tag::Double(y)) if k.to_string_lossy() == "temperature" => {
                Tag::Double(meet(f64::from_bits(*x), f64::from_bits(*y), sizes).to_bits())
            }
            (Some(Tag::Compound(x)), Tag::Compound(y)) => Tag::Compound(merge(x, y, sizes, rejected)),
            (Some(x), _) => x.clone(),
        };
        out.insert(k.clone(), merged);
    }
    out
}

/// `mergeCapacitors`: heats and heat capacities add up. A temperature of 0 is none yet.
fn meet(a: f64, b: f64, sizes: [i32; 2]) -> f64 {
    let [m, n] = sizes.map(|s| f64::from(s.max(1)));
    match (a > 0.0, b > 0.0) {
        (true, true) => (a * m + b * n) / (m + n),
        (false, true) => b,
        _ => a,
    }
}

/// The formed structures' ids by dimension, kind and keeper, with the game time they were read.
type Formed = HashMap<(String, &'static str, [i32; 3]), (i64, Link)>;
static FORMED: Mutex<Option<Formed>> = Mutex::new(None);

/// The structure kept at `keeper`, by what its keeper saved (read at most once a second).
fn formed_link(host: &dyn mod_api::Host, level: LevelRef, family: &'static str, keeper: [i32; 3]) -> Option<Link> {
    let now = level.game_time(host).unwrap_or(0);
    let key = (host.dimension().to_owned(), family, keeper);
    let known = FORMED.lock().unwrap().get_or_insert_with(HashMap::new).get(&key).copied();
    if let Some((at, link)) = known
        && now >= at
        && now - at < 20
    {
        return Some(link);
    }
    let link = own_link(&host.block_entity(level, keeper)?.data(host)?, keeper)?;
    remember(host, level, family, link);
    Some(link)
}

fn remember(host: &dyn mod_api::Host, level: LevelRef, family: &'static str, link: Link) {
    let mut formed = FORMED.lock().unwrap();
    let map = formed.get_or_insert_with(HashMap::new);
    if map.len() > 4096 {
        map.clear();
    }
    map.insert((host.dimension().to_owned(), family, link.home), (level.game_time(host).unwrap_or(0), link));
}

/// Sends everything the structure `old` held to the one now kept at `keeper`: its caches, and
/// what its keeper still has, if that stands in no formed structure. False while the old
/// keeper's chunk isn't loaded.
fn redirect(host: &mut dyn ServerHost, level: LevelRef, family: &str, old: Link, keeper: [i32; 3]) -> bool {
    let slots = slots_of(family);
    with_caches(host, |c| {
        let mut changed = false;
        for e in c.0.iter_mut().filter(|e| e.id == old.id && (e.family == family || Some(e.family.as_str()) == slots)) {
            (e.id, e.pos, changed) = (0, keeper, true);
        }
        ((), changed)
    });
    if old.home == keeper {
        return true;
    }
    let Some(block) = level.block(&*host, old.home) else { return false };
    let found = {
        let families = FAMILIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        families.iter().find(|f| f.name == family && f.blocks.contains(&block)).map(|f| (f.keys, f.keeper))
    };
    let Some((keys, keeper_at)) = found else { return true };
    let Some(entity) = host.block_entity(level, old.home) else { return true };
    let nbt = entity.data(&*host).unwrap_or_default();
    if own_link(&nbt, old.home).is_none_or(|l| l.id != old.id) || keeper_at(&*host, level, old.home) == Some(old.home) {
        return true;
    }
    if slots.is_some() {
        crate::mb_slots::release(host, entity, family, keeper);
    }
    let (data, any) = contents(&nbt, keys);
    if any {
        let mut clear = Compound::new();
        for (k, t) in data.iter() {
            clear.insert(k.clone(), emptied(t));
        }
        if entity.merge(host, clear).is_ok() {
            push(host, Entry { family: family.into(), pos: keeper, data, id: 0, size: old.size });
        }
    }
    true
}

/// A structure of `family` spanning `min..=max` is formed, its contents kept at `keeper`;
/// `own` is the ticking block and `nbt` its data. The keeper gives the structure its id, every
/// member remembers it, and brings along what the structure it remembered held. A block that
/// still holds an old structure's contents but isn't the keeper hands them over, and every
/// cache waiting merges into the keeper. Returns whether `nbt` changed.
#[allow(clippy::too_many_arguments)]
pub fn restore(host: &mut dyn ServerHost, level: LevelRef, family: &'static str, min: [i32; 3], max: [i32; 3], keeper: [i32; 3], own: [i32; 3], nbt: &mut Compound) -> bool {
    let Some(keys) = keys_of(family) else { return false };
    let mut changed = false;
    let had = Link::read(nbt);
    if keeper != own {
        let (data, any) = contents(nbt, keys);
        if any {
            push(host, Entry { family: family.into(), pos: own, data: data.clone(), id: 0, size: had.map_or(0, |l| l.size) });
            for (k, t) in data.iter() {
                nbt.insert(k.clone(), emptied(t));
            }
            changed = true;
        }
    }
    let size = size_of(family, min, max);
    let now = if keeper == own {
        Some(match own_link(nbt, own) {
            Some(l) => Link { size, ..l },
            None => Link { id: new_id(), home: own, size },
        })
    } else {
        formed_link(&*host, level, family, keeper)
    };
    if let Some(now) = now
        && had != Some(now)
        && had.is_none_or(|old| old.id == now.id || redirect(host, level, family, old, keeper))
    {
        now.write(nbt);
        if keeper == own {
            remember(&*host, level, family, now);
        }
        changed = true;
    }
    let found = take_all(host, family, min, max);
    if found.is_empty() {
        return changed;
    }
    let mut rejected = Vec::new();
    let have = if keeper == own { nbt.clone() } else { host.block_entity(level, keeper).and_then(|e| e.data(&*host)).unwrap_or_default() };
    let mut weight = own_link(&have, keeper).map_or(0, |l| l.size);
    let (mut merged, _) = contents(&have, keys);
    for e in &found {
        merged = merge(&merged, &e.data, [weight, e.size], &mut rejected);
        weight += e.size;
    }
    let leak: f64 = rejected.iter().map(|(name, n)| crate::radiation::radioactivity(name) * *n as f64).sum();
    if keeper == own {
        for (k, t) in merged.iter() {
            nbt.insert(k.clone(), t.clone());
        }
        changed = true;
    } else if host.block_entity(level, keeper).is_none_or(|e| e.merge(host, merged).is_err()) {
        for e in found {
            push(host, e);
        }
        return changed;
    }
    crate::radiation::radiate(host, [0, 1, 2].map(|i| (min[i] + max[i]) / 2), leak);
    changed
}

/// A structure's [`Link::size`].
fn size_of(family: &str, min: [i32; 3], max: [i32; 3]) -> i32 {
    let [x, y, z] = [0, 1, 2].map(|i| max[i] - min[i] + 1);
    if family == "evaporation" { y } else { x * y * z - (x - 2).max(0) * (y - 2).max(0) * (z - 2).max(0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contents_count_only_what_holds_something() {
        let mut c = Compound::new();
        c.insert("amount".into(), Tag::Long(0));
        c.insert("fluid".into(), Tag::String("minecraft:water".into()));
        assert!(!contents(&c, &["amount", "fluid"]).1);
        c.insert("amount".into(), Tag::Long(5));
        assert!(contents(&c, &["amount", "fluid"]).1);
        let mut boiler = Compound::new();
        boiler.insert("water".into(), Tag::Long(0));
        boiler.insert("temperature".into(), Tag::Double(300f64.to_bits()));
        let mut d = Compound::new();
        d.insert("boiler".into(), Tag::Compound(boiler));
        assert!(!contents(&d, &["boiler"]).1, "a temperature alone is nothing to keep");
    }

    /// Merges a structure of three times `a`'s size into it.
    fn join(a: &Compound, b: &Compound) -> Compound {
        merge(a, b, [4, 12], &mut Vec::new())
    }

    #[test]
    fn a_member_remembers_its_structure() {
        let link = Link { id: new_id(), home: [1, -2, 3], size: 26 };
        assert_ne!(new_id(), link.id);
        let mut nbt = Compound::new();
        assert_eq!(Link::read(&nbt), None);
        link.write(&mut nbt);
        assert_eq!(Link::read(&nbt), Some(link));
        assert_eq!((own_link(&nbt, [1, -2, 3]), own_link(&nbt, [0, 0, 0])), (Some(link), None));
        assert_eq!((size_of("boiler", [0; 3], [2; 3]), size_of("boiler", [0; 3], [3, 4, 5]), size_of("evaporation", [0; 3], [3, 17, 3])), (26, 120 - 24, 18));
    }

    #[test]
    fn what_a_merge_rejects_is_told() {
        let tank = |chemical: &str, amount: i64| {
            let mut c = Compound::new();
            c.insert("fluid".into(), Tag::String("".into()));
            c.insert("chemical".into(), Tag::String(chemical.into()));
            c.insert("amount".into(), Tag::Long(amount));
            c
        };
        let mut rejected = Vec::new();
        assert_eq!(merge(&tank("mekanism:oxygen", 5), &tank("mekanism:nuclear_waste", 7), [1, 1], &mut rejected), tank("mekanism:oxygen", 5));
        assert_eq!(rejected, vec![("mekanism:nuclear_waste".to_owned(), 7)]);
    }

    #[test]
    fn caches_merge_tank_by_tank() {
        let tank = |fluid: &str, chemical: &str, amount: i64| {
            let mut c = Compound::new();
            c.insert("fluid".into(), Tag::String(fluid.into()));
            c.insert("chemical".into(), Tag::String(chemical.into()));
            c.insert("amount".into(), Tag::Long(amount));
            c
        };
        assert_eq!(join(&tank("minecraft:water", "", 3), &tank("minecraft:water", "", 4)), tank("minecraft:water", "", 7));
        assert_eq!(join(&tank("", "", 0), &tank("", "mekanism:hydrogen", 4)), tank("", "mekanism:hydrogen", 4));
        assert_eq!(join(&tank("minecraft:water", "", 3), &tank("", "mekanism:hydrogen", 4)), tank("minecraft:water", "", 3));
        assert_eq!(join(&tank("minecraft:water", "", 3), &tank("", "", 0)), tank("minecraft:water", "", 3));
        // Two tanks in one compound, a count and a temperature.
        let plant = |input: &str, i: i64, output: &str, o: i64, t: f64| {
            let mut c = Compound::new();
            c.insert("input".into(), Tag::String(input.into()));
            c.insert("input_amount".into(), Tag::Long(i));
            c.insert("output".into(), Tag::String(output.into()));
            c.insert("output_amount".into(), Tag::Long(o));
            c.insert("temperature".into(), Tag::Double(t.to_bits()));
            let mut d = Compound::new();
            d.insert("evaporation".into(), Tag::Compound(c));
            d
        };
        assert_eq!(
            join(&plant("minecraft:water", 10, "", 0, 300.0), &plant("minecraft:water", 5, "mekanism:brine", 2, 350.0)),
            plant("minecraft:water", 15, "mekanism:brine", 2, 337.5)
        );
        let energy = |v: i64| {
            let mut c = Compound::new();
            c.insert("matrix_energy".into(), Tag::Long(v));
            c
        };
        assert_eq!(join(&energy(5), &energy(7)), energy(12));
    }

    #[test]
    fn caches_round_trip() {
        let mut data = Compound::new();
        data.insert("matrix_energy".into(), Tag::Long(42));
        let c = Caches(vec![Entry { family: "induction".into(), pos: [1, -2, 3], data, id: 77, size: 26 }]);
        assert_eq!(decode(&encode(&c).unwrap()).unwrap(), c);
    }
}
