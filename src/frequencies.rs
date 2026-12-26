//! Named frequencies for the teleporter, QIO and quantum entangloporter (`FrequencyManager`): a
//! name, public, trusted (its owner's and whoever they trust at their security desk) or private.
//! Its maker can delete it. The world keeps the names per kind, and who made the public ones; a
//! block keeps its own as `frequency` (`public:<name>`, `trusted-<owner>:<name>` or
//! `<owner>:<name>`). They are picked on [`crate::freq_select`]'s part of a screen.

use crate::entity_data::EntityData;
use crate::entangloporter::Key;
use mod_api::{Compound, Tag};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

/// Characters of a name at most (`FrequencyLookup.MAX_FREQ_LENGTH`), a data slot each.
const NAME: usize = 16;
/// Menu data: has one (the QIO adds its colour, `qio_select`), its mode, its name.
pub const DATA: usize = D_NAME + NAME;
const D_NAME: usize = 2;

/// Modes, as the menu data has them ([`Key::mode`]).
pub const PRIVATE: i32 = 0;
pub const PUBLIC: i32 = 1;
pub const TRUSTED: i32 = 2;

/// The typed text's prefix of `mode`.
pub fn prefix(mode: i32) -> &'static str {
    match mode {
        PRIVATE => "private:",
        TRUSTED => "trusted:",
        _ => "public:",
    }
}

pub fn mode_key(mode: i32) -> &'static str {
    match mode {
        PRIVATE => "security.mekanism.private",
        TRUSTED => "security.mekanism.trusted",
        _ => "security.mekanism.public",
    }
}

/// The list of `kind` (`teleporter`, `qio`) as saved in the world data.
fn section(kind: &str) -> String {
    format!("frequencies_{kind}")
}

/// The names of `kind`; the entangloporter's are kept with what they hold.
pub fn all(kind: &str) -> BTreeSet<Key> {
    if kind == crate::entangloporter::KIND {
        return crate::entangloporter::keys();
    }
    crate::world_data::section(&section(kind)).map(|c| read_keys(&c)).unwrap_or_default()
}

fn read_keys(c: &Compound) -> BTreeSet<Key> {
    match c.get(&"keys".into()) {
        Some(Tag::List(list)) => list
            .iter()
            .filter_map(|t| match t {
                Tag::String(s) => Key::decode(&s.to_string_lossy()),
                _ => None,
            })
            .collect(),
        _ => BTreeSet::new(),
    }
}

static LOCK: Mutex<()> = Mutex::new(());

/// Who made the public ones, by encoded key (worlds from before 0.5.0 have none).
fn read_owners(c: &Compound) -> BTreeMap<String, u128> {
    let Some(Tag::Compound(owners)) = c.get(&"owners".into()) else { return BTreeMap::new() };
    owners
        .iter()
        .filter_map(|(k, v)| match v {
            Tag::String(s) => Some((k.to_string_lossy().to_string(), u128::from_str_radix(&s.to_string_lossy(), 16).ok()?)),
            _ => None,
        })
        .collect()
}

fn write_section(keys: &BTreeSet<Key>, owners: &BTreeMap<String, u128>) -> Compound {
    let mut c = Compound::new();
    c.insert("keys".into(), Tag::List(keys.iter().map(|k| Tag::String(k.encode().as_str().into())).collect()));
    let mut o = Compound::new();
    for (k, v) in owners {
        o.insert(k.as_str().into(), Tag::String(format!("{v:032x}").as_str().into()));
    }
    c.insert("owners".into(), Tag::Compound(o));
    c
}

/// Whether `player` made `key` (`Frequency.ownerMatches`).
fn made_by(key: &Key, owners: &BTreeMap<String, u128>, player: u128) -> bool {
    player != 0 && key.owner.or_else(|| owners.get(&key.encode()).copied()) == Some(player)
}

/// The deleted ones, saved with the world so that a block which was unloaded then still leaves its
/// frequency when it loads, and the ones known to be listed.
#[derive(Default)]
struct Session {
    generation: u64,
    /// The ticks each deleted one is still kept from its blocks: those loaded now leave it on
    /// their next tick, one loaded later puts it back (`validateAndUpdate`), as in Mekanism.
    deleted: BTreeMap<(String, Key), u32>,
    known: BTreeSet<(String, Key)>,
}
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn session<T>(f: impl FnOnce(&mut Session) -> T) -> T {
    let generation = crate::world_data::generation();
    let mut guard = SESSION.lock().unwrap();
    let s = guard.get_or_insert_with(Session::default);
    if s.generation != generation {
        *s = Session { generation, ..Session::default() };
    }
    f(s)
}

/// Ticks a deletion takes to reach every loaded block on it.
const DELETING: u32 = 20;

/// Every server tick.
pub fn tick() {
    session(|s| {
        s.deleted.retain(|_, left| {
            *left -= 1;
            *left > 0
        });
    });
}

/// Who made `key`; None for a public one from before 0.5.0.
pub fn maker(kind: &str, key: &Key) -> Option<u128> {
    key.owner.or_else(|| read_owners(&crate::world_data::section(&section(kind))?).get(&key.encode()).copied())
}

/// Saves `key` in the list of `kind` (named by `player`, who becomes a public one's maker when
/// it has none).
pub fn add(kind: &str, key: &Key, player: u128) {
    let _guard = LOCK.lock().unwrap();
    session(|s| {
        s.deleted.remove(&(kind.to_owned(), key.clone()));
        s.known.insert((kind.to_owned(), key.clone()));
    });
    let c = crate::world_data::section(&section(kind)).unwrap_or_default();
    let (mut keys, mut owners) = (read_keys(&c), read_owners(&c));
    let mut changed = false;
    if kind == crate::entangloporter::KIND {
        crate::entangloporter::ensure(key);
    } else {
        changed = keys.insert(key.clone());
    }
    if key.owner.is_none() && player != 0 && !owners.contains_key(&key.encode()) {
        owners.insert(key.encode(), player);
        changed = true;
    }
    if changed {
        crate::world_data::set_section(&section(kind), write_section(&keys, &owners));
    }
}

/// `FrequencyLookup.remove`: deletes `key` if `player` made it; its blocks leave it.
pub fn delete(kind: &str, key: &Key, player: u128) -> bool {
    let _guard = LOCK.lock().unwrap();
    let c = crate::world_data::section(&section(kind)).unwrap_or_default();
    let (mut keys, mut owners) = (read_keys(&c), read_owners(&c));
    if !made_by(key, &owners, player) {
        return false;
    }
    keys.remove(key);
    owners.remove(&key.encode());
    crate::world_data::set_section(&section(kind), write_section(&keys, &owners));
    session(|s| {
        s.known.remove(&(kind.to_owned(), key.clone()));
        s.deleted.insert((kind.to_owned(), key.clone()), DELETING);
    });
    if kind == crate::entangloporter::KIND {
        crate::entangloporter::forget(key);
    } else if kind == crate::teleporter::KIND {
        crate::teleporter::set_color(key, crate::teleporter::DEFAULT_COLOR);
    } else if kind == crate::qio_select::KIND {
        crate::qio_select::forget_color(key);
    }
    true
}

/// Whether `key` was just deleted and not named again.
pub fn deleted(kind: &str, key: &Key) -> bool {
    session(|s| s.deleted.contains_key(&(kind.to_owned(), key.clone())))
}

/// `TileComponentFrequency.updateFrequency`, each tick of a block: it leaves a deleted
/// frequency and a trusted one whose owner stopped trusting the block's owner; one missing from
/// the list goes back in (`FrequencyLookup.validateAndUpdate`).
pub fn prune(kind: &str, nbt: &mut Compound) {
    // What the port's first lists kept in the block.
    nbt.remove(&"frequency_view".into());
    nbt.remove(&"frequency_scroll".into());
    let Some(key) = of(nbt) else { return };
    let owner = owner(nbt);
    if deleted(kind, &key) || (key.trusted && owner != 0 && !key.usable_by(owner)) {
        nbt.remove(&"frequency".into());
    } else if !session(|s| s.known.contains(&(kind.to_owned(), key.clone()))) {
        add(kind, &key, owner);
    }
}

/// The ones `player` may pick: public ones, their own, and trusted ones of who trusts them.
pub fn listed(kind: &str, player: u128) -> Vec<Key> {
    all(kind).into_iter().filter(|k| k.usable_by(player)).collect()
}

/// The block's named frequency.
pub fn of(nbt: &Compound) -> Option<Key> {
    match nbt.get(&"frequency".into()) {
        Some(Tag::String(s)) => Key::decode(&s.to_string_lossy()),
        _ => None,
    }
}

/// The text a named frequency links by (kept apart from the item-slot ones).
pub fn link(key: &Key) -> String {
    format!("named|{}", key.encode())
}

/// The frequency a link names. One from before named frequencies named an item, whose blocks are
/// on a public one of its name since ([`adopt_item`]).
pub fn of_link(link: &str) -> Option<Key> {
    match link.strip_prefix("named|") {
        Some(key) => Key::decode(key),
        None => (!link.is_empty()).then(|| Key { owner: None, trusted: false, name: item_name(link) }),
    }
}

/// The name of the frequency an item in the port's old frequency slot stood for, from its link
/// (`<item id>|<its custom name's tag>`): the item's name, else its id's path.
fn item_name(link: &str) -> String {
    let (id, tag) = link.split_once('|').unwrap_or((link, ""));
    let quoted = |s: &str| s.split('"').nth(1).map(str::to_owned);
    let named = tag.split_once("\"text\"").and_then(|(_, rest)| quoted(rest)).or_else(|| quoted(tag));
    let name = named.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| id.rsplit(':').next().unwrap_or(id).to_owned());
    let name: String = name.chars().filter(|c| valid_char(*c)).take(NAME).collect();
    let name = name.trim();
    if name.is_empty() { "item".to_owned() } else { name.to_owned() }
}

/// The frequency slot is gone, as in Mekanism: a block that was linked by the item in it (`item`)
/// goes on by the public frequency of that name, and gives the item back on top of it.
pub fn adopt_item(host: &mut dyn mod_api::ServerHost, level: mod_api::LevelRef, pos: [i32; 3], kind: &str, nbt: &mut Compound, item: &mut Option<mod_api::ItemStack>) {
    let Some(stack) = item.take() else { return };
    if of(nbt).is_none() {
        let key = Key { owner: None, trusted: false, name: item_name(&crate::teleporter::frequency(&*host, &stack)) };
        add(kind, &key, owner(nbt));
        nbt.insert("frequency".into(), Tag::String(key.encode().as_str().into()));
    }
    let _ = level.pop_resource(host, [pos[0], pos[1] + 1, pos[2]], stack);
}

/// Parses the screen's entry (`public:<name>` or `private:<name>`) by `player`.
pub fn parse(text: &str, player: u128) -> Option<Key> {
    let (mode, name) = text.split_once(':')?;
    let name = name.trim();
    if name.is_empty() || name.chars().count() > NAME {
        return None;
    }
    let trusted = mode == "trusted";
    Some(Key { owner: (trusted || mode == "private").then_some(player), trusted, name: name.to_owned() })
}

/// A player's name as the server knows it, `<uuid>` when it doesn't
/// (`MekanismUtils.getLastKnownUsername`).
pub fn player_name(host: &dyn mod_api::ServerHost, player: u128) -> String {
    host.profile_by_uuid(player).map(|p| p.name).filter(|n| !n.is_empty()).unwrap_or_else(|| player_uuid_name(player))
}

fn player_uuid_name(player: u128) -> String {
    let hex = format!("{player:032x}");
    format!("<{}-{}-{}-{}-{}>", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// The block's frequency part of its menu data.
pub fn menu_data(nbt: &Compound) -> Vec<i32> {
    let mut d = vec![0; DATA];
    if let Some(k) = of(nbt) {
        d[0] = 1;
        d[1] = k.mode();
        for (slot, c) in d[D_NAME..].iter_mut().zip(k.name.chars()) {
            *slot = c as i32;
        }
    }
    d
}

/// The block's own frequency in the menu data: name and mode.
pub fn current(d: &[i32]) -> Option<(String, i32)> {
    let name = |d: &[i32]| d.iter().map_while(|c| char::from_u32(*c as u32).filter(|c| *c != '\0')).collect();
    (d.len() >= DATA && d[0] != 0).then(|| (name(&d[D_NAME..DATA]), d[1]))
}

/// The menu data of a block whose screen names its frequency: its position (6), then [`menu_data`].
pub const WINDOW_DATA: usize = 6 + DATA;

pub fn window_data(nbt: &Compound, pos: [i32; 3]) -> Vec<i32> {
    let mut d = Vec::with_capacity(WINDOW_DATA);
    for v in pos {
        d.push(v >> 16);
        d.push(v & 0xFFFF);
    }
    d.extend(menu_data(nbt));
    d
}

/// `TileComponentFrequency.setFrequencyFromData`: the frequency `player` gets for the one they
/// named or picked: another's they are trusted with, if it exists, else one of their own.
pub fn resolve(kind: &str, key: Key, player: u128) -> Key {
    match key.owner {
        Some(o) if o != player && !(key.trusted && key.usable_by(player) && all(kind).contains(&key)) => Key { owner: Some(player), ..key },
        _ => key,
    }
}

/// Puts the block at `pos` on `key`, saved in `kind`'s list, or on none.
pub fn set_block(host: &mut dyn mod_api::ServerHost, level: mod_api::LevelRef, pos: [i32; 3], key: &Key) {
    let Some(be) = host.block_entity(level, pos) else { return };
    let mut patch = Compound::new();
    patch.insert("frequency".into(), Tag::String(key.encode().as_str().into()));
    let _ = be.merge(host, patch);
}

/// `set_placed_by` for a block with a frequency: its placer owns it, so its screen lists their
/// private frequencies.
pub fn own(host: &mut dyn mod_api::ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
    let Some(uuid) = event.placer.and_then(|p| p.uuid(host)) else { return };
    let Some(be) = host.block_entity(event.level, event.pos) else { return };
    let mut patch = Compound::new();
    crate::personal::Security { owner: Some(uuid), mode: 0 }.write(&mut patch);
    let _ = be.merge(host, patch);
    host.block_entity_sync(event.pos);
}

/// The block's owner (0: none).
pub fn owner(nbt: &Compound) -> u128 {
    crate::personal::Security::read(nbt).owner.unwrap_or(0)
}

/// Characters of a frequency name (`InputValidator.LETTER_OR_DIGIT`, `FREQUENCY_CHARS`).
pub fn valid_char(c: char) -> bool {
    c.is_alphanumeric() || "- |'_+:()?!/@$`~,.#".contains(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_frequency_item_names_a_frequency() {
        assert_eq!(item_name("minecraft:paper|"), "paper");
        assert_eq!(item_name(r#"minecraft:paper|String("Base 1")"#), "Base 1");
        assert_eq!(item_name(r#"minecraft:paper|Compound({"color": String("red"), "text": String("Home")})"#), "Home");
        assert_eq!(item_name(r#"minecraft:paper|String("a very long name of an item")"#).chars().count(), 16);
    }

    #[test]
    fn named_frequencies_are_picked_by_whoever_may_use_them() {
        let me = 7u128;
        let other = 9u128;
        let public = parse("public:base", me).unwrap();
        let mine = parse("private:home", me).unwrap();
        assert_eq!(public.owner, None);
        assert_eq!(mine.owner, Some(me));
        assert!(mine.usable_by(me) && !mine.usable_by(other) && public.usable_by(other));
        assert!(parse("public:", me).is_none() && parse("public:12345678901234567", me).is_none() && parse("nocolon", me).is_none());
        assert_ne!(link(&public), link(&mine));
        assert_eq!(of_link(&link(&mine)), Some(mine));
        // The link of an item in the old frequency slot.
        assert_eq!(of_link(r#"minecraft:paper|String("base")"#), Some(public));
        assert_eq!(of_link(""), None);
    }

    #[test]
    fn a_screen_reads_its_blocks_frequency() {
        let mut nbt = Compound::new();
        assert_eq!(current(&window_data(&nbt, [1, 2, 3])[6..]), None);
        nbt.insert("frequency".into(), Tag::String(parse("trusted:Größe", 7).unwrap().encode().as_str().into()));
        let d = window_data(&nbt, [1, 2, 3]);
        assert_eq!((d.len(), current(&d[6..])), (WINDOW_DATA, Some(("Größe".to_owned(), TRUSTED))));
        assert!(valid_char('é') && valid_char('#') && !valid_char('*') && !valid_char('\u{1}'));
    }

    #[test]
    fn anothers_name_makes_ones_own() {
        let _world = crate::world_data::test_guard();
        let theirs = parse("private:resolve", 9).unwrap();
        add("test_resolve", &theirs, 9);
        assert_eq!(resolve("test_resolve", theirs.clone(), 7).owner, Some(7));
        assert_eq!(resolve("test_resolve", theirs.clone(), 9), theirs);
        let public = parse("public:resolve", 9).unwrap();
        assert_eq!(resolve("test_resolve", public.clone(), 7), public);
        assert_eq!(player_uuid_name(0xAB), "<00000000-0000-0000-0000-0000000000ab>");
    }

    #[test]
    fn old_lists_load_and_only_the_maker_deletes() {
        // A world from before 0.5.0: names only.
        let mut old = Compound::new();
        let hex = format!("{:032x}:home", 7);
        old.insert("keys".into(), Tag::List(["public:base", &hex].iter().map(|s| Tag::String((*s).into())).collect()));
        let keys = read_keys(&old);
        let public = parse("public:base", 7).unwrap();
        let mine = parse("private:home", 7).unwrap();
        assert_eq!(keys, [public.clone(), mine.clone()].into_iter().collect());
        let mut owners = read_owners(&old);
        assert!(!made_by(&public, &owners, 7) && made_by(&mine, &owners, 7) && !made_by(&mine, &owners, 9));
        owners.insert(public.encode(), 9);
        let new = write_section(&keys, &owners);
        assert_eq!((read_keys(&new), read_owners(&new)), (keys, owners.clone()));
        assert!(made_by(&public, &owners, 9) && !made_by(&public, &owners, 7) && !made_by(&public, &BTreeMap::new(), 0));
    }

    #[test]
    fn a_deleted_frequency_leaves_its_blocks_and_a_missing_one_returns() {
        let kind = "unit_test";
        let key = parse("public:gone", 7).unwrap();
        let mut block = Compound::new();
        crate::personal::Security { owner: Some(7), mode: 0 }.write(&mut block);
        block.insert("frequency".into(), Tag::String(key.encode().as_str().into()));
        // An old world's block whose name has no known maker: its owner becomes it.
        prune(kind, &mut block);
        assert_eq!(listed(kind, 9), vec![key.clone()]);
        assert!(!delete(kind, &key, 9), "not its maker");
        let mut other = block.clone();
        assert!(delete(kind, &key, 7));
        prune(kind, &mut block);
        assert!(of(&block).is_none() && all(kind).is_empty());
        prune(kind, &mut other);
        assert!(of(&other).is_none() && all(kind).is_empty());
        // One that wasn't loaded then puts it back.
        let mut late = Compound::new();
        late.insert("frequency".into(), Tag::String(key.encode().as_str().into()));
        (0..DELETING).for_each(|_| tick());
        prune(kind, &mut late);
        assert!(of(&late).is_some() && all(kind).contains(&key));
        // Named again, it works again; a trusted one is lost with the trust.
        add(kind, &key, 9);
        assert!(!deleted(kind, &key) && !delete(kind, &key, 7));
        let trusted = parse("trusted:t", 9).unwrap();
        block.insert("frequency".into(), Tag::String(trusted.encode().as_str().into()));
        prune(kind, &mut block);
        assert!(of(&block).is_none());
    }
}
