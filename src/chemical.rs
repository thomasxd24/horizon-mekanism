//! Chemicals (Mekanism's gases, infuse types, pigments and slurries, merged into one kind in
//! Mekanism 10.8) and the tanks that hold them.
//!
//! The game knows nothing of chemicals: they are this mod's own resource, named by id
//! (`mekanism:oxygen`), with their tags read from Mekanism's data at build time
//! (`src/generated/chemicals.json`).

use mod_api::serde_json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

/// Mekanism's chemical tags (`data/<ns>/tags/mekanism/chemical`), resolved at first use.
pub fn tags() -> &'static BTreeMap<String, BTreeSet<String>> {
    static TAGS: OnceLock<BTreeMap<String, BTreeSet<String>>> = OnceLock::new();
    TAGS.get_or_init(|| {
        let json: serde_json::Value =
            serde_json::from_str(include_str!("generated/chemicals.json")).expect("chemicals.json");
        let mut out = BTreeMap::new();
        if let Some(tags) = json["tags"].as_object() {
            for (tag, values) in tags {
                let set: BTreeSet<String> = values
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().or_else(|| v["id"].as_str()))
                    .map(str::to_owned)
                    .collect();
                out.insert(tag.clone(), set);
            }
        }
        // A tag naming another tag (`#ns:tag`) is expanded once, as tags nest one level in practice.
        let snapshot = out.clone();
        for set in out.values_mut() {
            let nested: Vec<String> = set.iter().filter(|v| v.starts_with('#')).cloned().collect();
            for inner in nested {
                set.remove(&inner);
                if let Some(members) = snapshot.get(&inner[1..]) {
                    set.extend(members.iter().filter(|m| !m.starts_with('#')).cloned());
                }
            }
        }
        out
    })
}

/// The tint of a chemical as Mekanism's data gives it (`0xAARRGGBB`), for GUI bars.
pub fn tint(chemical: &str) -> u32 {
    static TINTS: OnceLock<BTreeMap<String, u32>> = OnceLock::new();
    let tints = TINTS.get_or_init(|| {
        let json: serde_json::Value =
            serde_json::from_str(include_str!("generated/chemicals.json")).expect("chemicals.json");
        let mut out = BTreeMap::new();
        if let Some(chemicals) = json["chemicals"].as_object() {
            for (id, def) in chemicals {
                let text = def["tint"].as_str().or_else(|| def["color_representation"].as_str());
                if let Some(argb) = text.and_then(parse_hex_argb) {
                    out.insert(id.clone(), argb);
                }
            }
        }
        out
    });
    tints.get(chemical).copied().unwrap_or(0xFF_A0_A0_A0)
}

fn parse_hex_argb(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#')?;
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some(if hex.len() <= 6 { 0xFF00_0000 | value } else { value })
}

/// Which chemicals a recipe takes: one, a tag of them, or a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChemicalIngredient {
    Id(String),
    Tag(String),
    Any(Vec<ChemicalIngredient>),
}

impl ChemicalIngredient {
    /// Mekanism's `ChemicalIngredient` codec: `"ns:id"`, `"#ns:tag"`, a list of those, or
    /// `{"chemical": ...}` / `{"tag": ...}`.
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        match v {
            serde_json::Value::String(s) => Some(match s.strip_prefix('#') {
                Some(tag) => Self::Tag(tag.to_owned()),
                None => Self::Id(s.clone()),
            }),
            serde_json::Value::Array(list) => {
                Some(Self::Any(list.iter().map(Self::from_json).collect::<Option<_>>()?))
            }
            serde_json::Value::Object(o) => {
                if let Some(tag) = o.get("tag").and_then(|t| t.as_str()) {
                    Some(Self::Tag(tag.trim_start_matches('#').to_owned()))
                } else {
                    o.get("chemical").or_else(|| o.get("id")).and_then(Self::from_json)
                }
            }
            _ => None,
        }
    }

    pub fn test(&self, chemical: &str) -> bool {
        match self {
            Self::Id(id) => id == chemical,
            Self::Tag(tag) => tags().get(tag).is_some_and(|set| set.contains(chemical)),
            Self::Any(list) => list.iter().any(|i| i.test(chemical)),
        }
    }

    /// A chemical the ingredient takes, for showing it.
    pub fn representative(&self) -> Option<String> {
        match self {
            Self::Id(id) => Some(id.clone()),
            Self::Tag(tag) => tags().get(tag).and_then(|s| s.iter().next().cloned()),
            Self::Any(list) => list.iter().find_map(Self::representative),
        }
    }
}

/// A chemical ingredient with the amount a recipe needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SizedChemical {
    pub ingredient: ChemicalIngredient,
    pub amount: u64,
}

impl SizedChemical {
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        Some(Self {
            ingredient: ChemicalIngredient::from_json(&v["ingredient"])?,
            amount: v["amount"].as_u64().unwrap_or(1),
        })
    }
}

/// A chemical and an amount, as a recipe's output gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChemicalStack {
    pub id: String,
    pub amount: u64,
}

impl ChemicalStack {
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        Some(Self { id: v["id"].as_str()?.to_owned(), amount: v["amount"].as_u64().unwrap_or(1) })
    }
}

/// One tank of one chemical at a time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChemicalTank {
    pub chemical: Option<String>,
    pub amount: u64,
    pub capacity: u64,
}

impl ChemicalTank {
    pub fn new(capacity: u64) -> Self {
        Self { chemical: None, amount: 0, capacity }
    }

    pub fn is_empty(&self) -> bool {
        self.amount == 0 || self.chemical.is_none()
    }

    pub fn room(&self) -> u64 {
        self.capacity.saturating_sub(self.amount)
    }

    /// How much of `chemical` a fill would take (`simulate`), or takes.
    pub fn insert(&mut self, chemical: &str, amount: u64, simulate: bool) -> u64 {
        if let Some(held) = &self.chemical
            && self.amount > 0
            && held != chemical
        {
            return 0;
        }
        let moved = amount.min(self.room());
        if !simulate && moved > 0 {
            self.chemical = Some(chemical.to_owned());
            self.amount += moved;
        }
        moved
    }

    /// Takes up to `amount`, whatever the chemical.
    pub fn extract(&mut self, amount: u64, simulate: bool) -> Option<ChemicalStack> {
        let chemical = self.chemical.clone().filter(|_| self.amount > 0)?;
        let moved = amount.min(self.amount);
        if !simulate {
            self.amount -= moved;
            if self.amount == 0 {
                self.chemical = None;
            }
        }
        Some(ChemicalStack { id: chemical, amount: moved })
    }

    pub fn holds(&self, ingredient: &ChemicalIngredient) -> bool {
        self.chemical.as_deref().is_some_and(|c| self.amount > 0 && ingredient.test(c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::serde_json::json;

    #[test]
    fn ingredients_parse_ids_tags_and_lists() {
        assert_eq!(
            ChemicalIngredient::from_json(&json!("mekanism:oxygen")),
            Some(ChemicalIngredient::Id("mekanism:oxygen".into()))
        );
        let carbon = ChemicalIngredient::from_json(&json!("#mekanism:carbon")).unwrap();
        assert!(carbon.test("mekanism:carbon"));
        assert!(!carbon.test("mekanism:redstone"));
        let list = ChemicalIngredient::from_json(&json!(["mekanism:a", "#mekanism:carbon"])).unwrap();
        assert!(list.test("mekanism:carbon") && list.test("mekanism:a"));
    }

    #[test]
    fn generated_tags_are_loaded() {
        assert!(tags()["mekanism:dirty"].contains("mekanism:dirty_iron"));
    }

    #[test]
    fn tank_takes_one_chemical_at_a_time() {
        let mut tank = ChemicalTank::new(210);
        assert_eq!(tank.insert("mekanism:osmium", 200, false), 200);
        assert_eq!(tank.insert("mekanism:oxygen", 5, false), 0);
        assert_eq!(tank.insert("mekanism:osmium", 50, true), 10);
        assert_eq!(tank.extract(300, false).unwrap().amount, 200);
        assert!(tank.is_empty());
        assert_eq!(tank.insert("mekanism:oxygen", 5, false), 5);
    }

    #[test]
    fn tints_parse() {
        assert_eq!(parse_hex_argb("#ffa464b3"), Some(0xffa4_64b3));
        assert_eq!(parse_hex_argb("#a464b3"), Some(0xffa4_64b3));
    }
}
