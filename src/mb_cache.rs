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
//! Adapted: Mekanism keys caches by the structure's id, which every member remembers, so a
//! rebuilt structure finds its contents wherever it forms from those members; here it must
//! cover the broken keeper's spot. Two caches meeting in one structure don't merge: the first
//! found is used, the others wait.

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

/// `keys` of `data`, and whether they hold anything.
fn contents(data: &Compound, keys: &[&str]) -> (Compound, bool) {
    let mut out = Compound::new();
    let mut any = false;
    for k in keys {
        if let Some(t) = data.get(&(*k).into()) {
            any |= has_content(t);
            out.insert((*k).into(), t.clone());
        }
    }
    (out, any)
}

/// `t` with nothing in it, of the same type.
fn emptied(t: &Tag) -> Tag {
    match t {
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

/// Takes the first cache of `family` inside `min..=max`.
pub fn take(host: &mut dyn ServerHost, family: &str, min: [i32; 3], max: [i32; 3]) -> Option<Compound> {
    with_caches(host, |c| {
        let inside = |p: [i32; 3]| (0..3).all(|i| min[i] <= p[i] && p[i] <= max[i]);
        match c.0.iter().position(|e| e.family == family && inside(e.pos)) {
            Some(i) => (Some(c.0.remove(i).data), true),
            None => (None, false),
        }
    })
}

/// A structure of `family` spanning `min..=max` is formed, its contents kept at `keeper`: if
/// the keeper holds nothing and a cache waits inside it, the cache goes back into the keeper.
/// `own` is the ticking block and `nbt` its data, written directly when it is the keeper (true
/// then: its tick changed it).
#[allow(clippy::too_many_arguments)]
pub fn restore(host: &mut dyn ServerHost, level: LevelRef, family: &str, min: [i32; 3], max: [i32; 3], keeper: [i32; 3], own: [i32; 3], nbt: &mut Compound) -> bool {
    let keys = {
        let families = FAMILIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(f) = families.iter().find(|f| f.name == family) else { return false };
        f.keys
    };
    if keeper == own {
        if contents(nbt, keys).1 {
            return false;
        }
        let Some(data) = take(host, family, min, max) else { return false };
        for (k, t) in data.iter() {
            nbt.insert(k.clone(), t.clone());
        }
        return true;
    }
    let Some(entity) = host.block_entity(level, keeper) else { return false };
    if contents(&entity.data(&*host).unwrap_or_default(), keys).1 {
        return false;
    }
    if let Some(data) = take(host, family, min, max) {
        let _ = entity.merge_data(host, data);
    }
    false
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
    fn caches_round_trip() {
        let mut data = Compound::new();
        data.insert("matrix_energy".into(), Tag::Long(42));
        let c = Caches(vec![Entry { family: "induction".into(), pos: [1, -2, 3], data }]);
        assert_eq!(decode(&encode(&c).unwrap()).unwrap(), c);
    }
}
