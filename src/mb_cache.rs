//! What a multiblock holds survives breaking the block that keeps it, as Mekanism's
//! `MultiblockManager` keeps a structure's contents in a world cache (`MultiblockCache`) when
//! it breaks, and gives them back when the structure forms again.
//!
//! A formed multiblock here keeps its contents in one block entity (the lowest corner, or the
//! SPS's keeper). Breaking that block moves its contents into a cache saved on the level (the
//! `mekanism:multiblock_caches` attachment), keyed by the multiblock kind and where the block
//! stood; the block's own copy is emptied, so its drop doesn't carry them. When a structure of
//! that kind forms again around that spot (its bounds contain it) and its keeper holds nothing,
//! the first of its ticking blocks puts the cache back into the keeper. Breaking any other block
//! leaves the contents in the keeper, as before.
//!
//! When structures join (`FormationProtocol`: every cache found is merged into one,
//! `MultiblockCache.merge`), every cache inside the new structure merges into its keeper, and a
//! block that kept an old structure's contents but isn't the new one's keeper hands them over
//! the same way: each tank adds up when it holds the same thing or one side is empty, and keeps
//! the first one's otherwise (Mekanism rejects the rest).
//!
//! Adapted: Mekanism keys caches by the structure's id, which every member remembers, so a
//! rebuilt structure finds its contents wherever it forms from those members; here it must
//! cover the broken keeper's spot.

use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, BlockKey, Compound, Holder, LevelRef, ServerHost, Tag};
use std::collections::HashMap;
use std::sync::Mutex;

/// One multiblock kind: the blocks that make it up and the saved-data keys of its contents.
struct Family {
    name: &'static str,
    blocks: Vec<BlockKey>,
    keys: &'static [&'static str],
}

static FAMILIES: Mutex<Vec<Family>> = Mutex::new(Vec::new());

/// Makes `blocks` one multiblock kind `name`, whose keeper holds its contents under `keys`.
pub fn add_family(name: &'static str, blocks: Vec<BlockKey>, keys: &'static [&'static str]) {
    FAMILIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Family { name, blocks, keys });
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub family: String,
    pub pos: [i32; 3],
    pub data: Compound,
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
                        Some(Entry { family: f.to_string_lossy(), pos: [int(e, "x"), int(e, "y"), int(e, "z")], data: d.clone() })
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
    let (data, any) = contents(&entity.data(&*host).unwrap_or_default(), keys);
    if !any {
        return;
    }
    with_caches(host, |c| {
        c.0.retain(|e| !(e.family == family && e.pos == pos));
        c.0.push(Entry { family: family.into(), pos, data: data.clone() });
        ((), true)
    });
    let mut clear = Compound::new();
    for (k, t) in data.iter() {
        clear.insert(k.clone(), emptied(t));
    }
    let _ = entity.merge_data(host, clear);
}

/// Whether any cache of `family` waits in this dimension (cheap: checked in memory).
pub fn pending(host: &mut dyn ServerHost, family: &str) -> bool {
    with_caches(host, |c| (c.0.iter().any(|e| e.family == family), false))
}

/// Adds one cache beside any already at its spot.
pub fn push(host: &mut dyn ServerHost, entry: Entry) {
    with_caches(host, |c| {
        c.0.push(entry);
        ((), true)
    });
}

/// Takes every cache of `family` inside `min..=max`, oldest first, unmerged.
pub fn take_all(host: &mut dyn ServerHost, family: &str, min: [i32; 3], max: [i32; 3]) -> Vec<Entry> {
    with_caches(host, |c| {
        let inside = |p: [i32; 3]| (0..3).all(|i| min[i] <= p[i] && p[i] <= max[i]);
        let (found, left): (Vec<_>, Vec<_>) = std::mem::take(&mut c.0).into_iter().partition(|e| e.family == family && inside(e.pos));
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

/// Takes every cache of `family` inside `min..=max`, merged into one.
pub fn take(host: &mut dyn ServerHost, family: &str, min: [i32; 3], max: [i32; 3]) -> Option<Compound> {
    with_caches(host, |c| {
        let inside = |p: [i32; 3]| (0..3).all(|i| min[i] <= p[i] && p[i] <= max[i]);
        let mut found: Option<Compound> = None;
        c.0.retain(|e| {
            if e.family != family || !inside(e.pos) {
                return true;
            }
            found = Some(match found.take() {
                Some(a) => merge(&a, &e.data),
                None => e.data.clone(),
            });
            false
        });
        let changed = found.is_some();
        (found, changed)
    })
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

/// `MultiblockCache.merge` on saved contents: each tank (a name and the amount it pairs with)
/// adds up when both hold the same or one is empty, else keeps `a`'s; other counts add up;
/// temperatures and the like keep `a`'s.
pub fn merge(a: &Compound, b: &Compound) -> Compound {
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
            out.insert(key, if matches!(a.get(&amount.as_str().into()).or(b.get(&amount.as_str().into())), Some(Tag::Int(_))) { Tag::Int(sum.min(i64::from(i32::MAX)) as i32) } else { Tag::Long(sum) });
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
            (Some(Tag::Compound(x)), Tag::Compound(y)) => Tag::Compound(merge(x, y)),
            (Some(x), _) => x.clone(),
        };
        out.insert(k.clone(), merged);
    }
    out
}

/// A structure of `family` spanning `min..=max` is formed, its contents kept at `keeper`;
/// `own` is the ticking block and `nbt` its data. A block that still holds an old structure's
/// contents but isn't the keeper hands them to the cache at its spot, and every cache inside
/// the structure merges into the keeper. Returns whether `nbt` changed.
#[allow(clippy::too_many_arguments)]
pub fn restore(host: &mut dyn ServerHost, level: LevelRef, family: &str, min: [i32; 3], max: [i32; 3], keeper: [i32; 3], own: [i32; 3], nbt: &mut Compound) -> bool {
    let Some(keys) = keys_of(family) else { return false };
    let mut changed = false;
    if keeper != own {
        let (data, any) = contents(nbt, keys);
        if any {
            with_caches(host, |c| {
                let data = match c.0.iter().position(|e| e.family == family && e.pos == own) {
                    Some(i) => merge(&c.0.remove(i).data, &data),
                    None => data.clone(),
                };
                c.0.push(Entry { family: family.into(), pos: own, data });
                ((), true)
            });
            for (k, t) in data.iter() {
                nbt.insert(k.clone(), emptied(t));
            }
            changed = true;
        }
    }
    let Some(found) = take(host, family, min, max) else { return changed };
    if keeper == own {
        let (have, _) = contents(nbt, keys);
        for (k, t) in merge(&have, &found).iter() {
            nbt.insert(k.clone(), t.clone());
        }
        return true;
    }
    if let Some(entity) = host.block_entity(level, keeper) {
        let (have, _) = contents(&entity.data(&*host).unwrap_or_default(), keys);
        let _ = entity.merge_data(host, merge(&have, &found));
    }
    changed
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

    #[test]
    fn caches_merge_tank_by_tank() {
        let tank = |fluid: &str, chemical: &str, amount: i64| {
            let mut c = Compound::new();
            c.insert("fluid".into(), Tag::String(fluid.into()));
            c.insert("chemical".into(), Tag::String(chemical.into()));
            c.insert("amount".into(), Tag::Long(amount));
            c
        };
        assert_eq!(merge(&tank("minecraft:water", "", 3), &tank("minecraft:water", "", 4)), tank("minecraft:water", "", 7));
        assert_eq!(merge(&tank("", "", 0), &tank("", "mekanism:hydrogen", 4)), tank("", "mekanism:hydrogen", 4));
        assert_eq!(merge(&tank("minecraft:water", "", 3), &tank("", "mekanism:hydrogen", 4)), tank("minecraft:water", "", 3));
        assert_eq!(merge(&tank("minecraft:water", "", 3), &tank("", "", 0)), tank("minecraft:water", "", 3));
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
            merge(&plant("minecraft:water", 10, "", 0, 300.0), &plant("minecraft:water", 5, "mekanism:brine", 2, 350.0)),
            plant("minecraft:water", 15, "mekanism:brine", 2, 300.0)
        );
        let energy = |v: i64| {
            let mut c = Compound::new();
            c.insert("matrix_energy".into(), Tag::Long(v));
            c
        };
        assert_eq!(merge(&energy(5), &energy(7)), energy(12));
    }

    #[test]
    fn caches_round_trip() {
        let mut data = Compound::new();
        data.insert("matrix_energy".into(), Tag::Long(42));
        let c = Caches(vec![Entry { family: "induction".into(), pos: [1, -2, 3], data }]);
        assert_eq!(decode(&encode(&c).unwrap()).unwrap(), c);
    }
}
