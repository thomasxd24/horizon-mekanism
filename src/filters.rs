//! What an item, tag or mod id filter matches (`TagFilter`, `ModIDFilter`: `*` and `?` are
//! wildcards), and the saved filter rows of old miners, sorters, importers and exporters: they
//! had an item slot each, and become `sorter_filters` and `miner_config` lists on the first tick.

use mod_api::{Compound, Host, ItemStack, Tag};
use std::cell::RefCell;
use std::collections::BTreeMap;

thread_local! {
    /// Item tag names by item id: tags don't change while a world runs.
    static ITEM_TAGS: RefCell<BTreeMap<String, Vec<String>>> = const { RefCell::new(BTreeMap::new()) };
}

/// The item's tag names.
pub fn item_tags(host: &dyn Host, stack: &ItemStack) -> Vec<String> {
    let id = stack.item().id(host);
    if let Some(t) = ITEM_TAGS.with(|m| m.borrow().get(&id).cloned()) {
        return t;
    }
    let names: Vec<String> = host.tags().item_tags(stack.item()).unwrap_or_default().into_iter().filter_map(|t| host.tags().name(t).map(|n| n.to_string())).collect();
    ITEM_TAGS.with(|m| m.borrow_mut().insert(id, names.clone()));
    names
}

/// Menu data slots a filter's text takes: up to 32 characters.
pub const TEXT_SLOTS: usize = 16;
/// What typed filter text starts with on its way to the server.
pub const PREFIX: &str = "filter:";

/// What a filter matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Item,
    Tag,
    Mod,
}

impl Mode {
    pub fn of(b: i32) -> Self {
        match b {
            1 => Mode::Tag,
            2 => Mode::Mod,
            _ => Mode::Item,
        }
    }
}

/// A filter's settings; an item filter's item is its filter slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub mode: Mode,
    pub text: String,
    pub requires: bool,
}

fn byte(c: &Compound, k: &str) -> i32 {
    match c.get(&k.into()) {
        Some(Tag::Byte(b)) => i32::from(*b),
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

/// The item id an item filter matches, with `slot` the item in its filter slot: the slot's,
/// else the one a configuration card pasted (the filter's text). A pasted one marked `=` goes
/// before what the slot held when it was pasted (`=` alone: no item).
pub fn item_of(f: &Filter, slot: Option<String>) -> Option<String> {
    let id = match (f.text.strip_prefix('='), slot) {
        (Some(id), _) => id.to_owned(),
        (None, Some(id)) => id,
        (None, None) => f.text.clone(),
    };
    Some(id).filter(|id| !id.is_empty())
}

/// The `n` filters saved under `filter_config`, missing ones as item filters.
pub fn read(nbt: &Compound, n: usize) -> Vec<Filter> {
    let mut out = vec![Filter::default(); n];
    if let Some(Tag::List(list)) = nbt.get(&"filter_config".into()) {
        for (f, t) in out.iter_mut().zip(list) {
            let Tag::Compound(c) = t else { continue };
            f.mode = Mode::of(byte(c, "mode"));
            f.requires = byte(c, "requires") != 0;
            if let Some(Tag::String(text)) = c.get(&"text".into()) {
                f.text = text.to_string_lossy();
            }
        }
    }
    out
}

#[cfg(test)]
pub fn write(nbt: &mut Compound, filters: &[Filter]) {
    let list = filters
        .iter()
        .map(|f| {
            let mut c = Compound::new();
            c.insert("mode".into(), Tag::Byte(f.mode as i8));
            c.insert("requires".into(), Tag::Byte(i8::from(f.requires)));
            c.insert("text".into(), Tag::String(f.text.as_str().into()));
            Tag::Compound(c)
        })
        .collect();
    nbt.insert("filter_config".into(), Tag::List(list));
}

/// `WildcardMatcher.matches`: `*` any run of characters, `?` any one.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Whether filter `f` matches a thing with id `id` and tags `tags` (`canFilter`): an item filter
/// by the id `item` names, a tag filter by one of the tags, a mod id filter by the namespace.
pub fn matches(f: &Filter, item: Option<&str>, id: &str, tags: &[String]) -> bool {
    match f.mode {
        Mode::Item => item == Some(id),
        Mode::Tag => !f.text.is_empty() && tags.iter().any(|t| glob(&f.text, t)),
        Mode::Mod => !f.text.is_empty() && glob(&f.text, id.split_once(':').map_or("minecraft", |(ns, _)| ns)),
    }
}

/// Characters of a tag or mod id filter, with the wildcards.
pub fn valid_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '/' | '.' | '-' | '*' | '?')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_item_filter_goes_before_the_slots_item() {
        let slot = || Some("minecraft:dirt".to_owned());
        assert_eq!(item_of(&Filter::default(), slot()), slot());
        assert_eq!(item_of(&Filter::default(), None), None);
        let pasted = Filter { text: "=minecraft:stone".into(), ..Default::default() };
        assert_eq!(item_of(&pasted, slot()).as_deref(), Some("minecraft:stone"));
        assert_eq!(item_of(&Filter { text: "=".into(), ..Default::default() }, slot()), None);
    }

    #[test]
    fn wildcards_and_kinds_match() {
        assert!(glob("c:ores/*", "c:ores/iron"));
        assert!(glob("*:ores/?ron", "c:ores/iron"));
        assert!(!glob("c:ores/*", "c:ingots/iron"));
        assert!(glob("*", ""));
        assert!(!glob("mekanism", "mekanismgenerators"));
        let tags = vec!["c:ores".to_owned(), "c:ores/iron".to_owned()];
        let tag = Filter { mode: Mode::Tag, text: "c:ores/*".into(), requires: false };
        assert!(matches(&tag, None, "minecraft:iron_ore", &tags));
        assert!(!matches(&tag, None, "minecraft:stone", &[]));
        assert!(!matches(&Filter { mode: Mode::Tag, ..Default::default() }, None, "minecraft:iron_ore", &tags), "no text: off");
        let m = Filter { mode: Mode::Mod, text: "mek*".into(), requires: false };
        assert!(matches(&m, None, "mekanism:osmium_ore", &[]));
        assert!(!matches(&m, None, "minecraft:iron_ore", &[]));
        assert!(matches(&Filter::default(), Some("minecraft:iron_ore"), "minecraft:iron_ore", &[]));
        assert!(!matches(&Filter::default(), None, "minecraft:iron_ore", &[]));
    }

    #[test]
    fn filters_round_trip() {
        let mut f = vec![Filter::default(); 9];
        f[2] = Filter { mode: Mode::Tag, text: "c:ores/*".into(), requires: true };
        let mut nbt = Compound::new();
        write(&mut nbt, &f);
        assert_eq!(read(&nbt, 9), f);
        assert_eq!(read(&Compound::new(), 3), vec![Filter::default(); 3]);
    }
}
