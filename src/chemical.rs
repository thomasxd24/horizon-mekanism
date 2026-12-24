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
            serde_json::from_str(crate::generated::CHEMICALS_JSON).expect("chemicals.json");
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

/// Fluids a gauge can name besides the chemicals (vanilla's and Mekanism's own fluids that
/// aren't chemical ids too).
pub const FLUIDS: [&str; 26] = [
    "minecraft:water",
    "minecraft:lava",
    "minecraft:milk",
    "mekanism:brine",
    "mekanism:chlorine",
    "mekanism:ethene",
    "mekanism:heavy_water",
    "mekanism:hydrofluoric_acid",
    "mekanism:hydrogen",
    "mekanism:hydrogen_chloride",
    "mekanism:lithium",
    "mekanism:nutritional_paste",
    "mekanism:oxygen",
    "mekanism:sodium",
    "mekanism:steam",
    "mekanism:sulfur_dioxide",
    "mekanism:sulfur_trioxide",
    "mekanism:sulfuric_acid",
    "mekanism:superheated_sodium",
    "mekanism:uranium_hexafluoride",
    "mekanism:uranium_oxide",
    "mekanismgenerators:bioethanol",
    "mekanismgenerators:deuterium",
    "mekanismgenerators:fusion_fuel",
    "mekanismgenerators:tritium",
    "mekanism:spent_nuclear_waste",
];

/// Every chemical and known fluid id, in one order both sides share, so a screen's data can
/// name what a gauge holds (`GuiChemicalGauge`, `GuiFluidGauge` tooltips) with one slot.
fn resources() -> &'static [String] {
    static ALL: OnceLock<Vec<String>> = OnceLock::new();
    ALL.get_or_init(|| {
        let json: serde_json::Value = serde_json::from_str(crate::generated::CHEMICALS_JSON).expect("chemicals.json");
        let mut out: BTreeSet<String> = json["chemicals"].as_object().map(|c| c.keys().cloned().collect()).unwrap_or_default();
        out.extend(FLUIDS.iter().map(|f| (*f).to_owned()));
        out.into_iter().collect()
    })
}

/// `id`'s menu data value: its place in [`resources`] plus one, 0 for none or unknown.
pub fn resource_index(id: Option<&str>) -> i32 {
    id.and_then(|id| resources().binary_search_by(|r| r.as_str().cmp(id)).ok()).map_or(0, |i| i as i32 + 1)
}

/// The id a [`resource_index`] value stands for.
pub fn resource_at(index: i32) -> Option<&'static str> {
    usize::try_from(index).ok()?.checked_sub(1).and_then(|i| resources().get(i)).map(String::as_str)
}

/// The name of the resource a [`resource_index`] value stands for, a chemical or a fluid.
pub fn resource_name(host: &dyn mod_api::ClientHost, index: i32, chemical: bool) -> Option<String> {
    let id = resource_at(index)?;
    let tank = crate::mb_screen::Tank { kind: if chemical { 2 } else { 1 }, amount: 0, capacity: 0, tint: 0, id: id.to_owned() };
    Some(tank.name(host))
}

/// Every chemical id Mekanism's data defines, sorted.
pub fn ids() -> Vec<String> {
    let json: serde_json::Value = serde_json::from_str(crate::generated::CHEMICALS_JSON).expect("chemicals.json");
    json["chemicals"].as_object().map(|c| c.keys().cloned().collect()).unwrap_or_default()
}

/// `EnumColor`'s colours by the name a pigment's `color` gives (`EnumColorPigment.tint`).
const PIGMENT_COLORS: [(&str, u32); 18] = [
    ("black", 0x404040),
    ("blue", 0x366BD0),
    ("green", 0x59C15F),
    ("cyan", 0x00F3D0),
    ("dark_red", 0xC9071F),
    ("purple", 0xA460D9),
    ("orange", 0xFFA160),
    ("light_gray", 0xCFCFCF),
    ("gray", 0x7A7A7A),
    ("light_blue", 0x559EFF),
    ("lime", 0x75FF89),
    ("aqua", 0x30FFF9),
    ("red", 0xFF383C),
    ("magenta", 0xD55ECB),
    ("yellow", 0xFFDD4F),
    ("white", 0xFFFFFF),
    ("brown", 0xA17649),
    ("pink", 0xFFBCC4),
];

/// A chemical's look: its tint and its texture (`Chemical.icon`, under `textures/`).
struct Look {
    tint: u32,
    icon: String,
}

fn looks() -> &'static BTreeMap<String, Look> {
    static LOOKS: OnceLock<BTreeMap<String, Look>> = OnceLock::new();
    LOOKS.get_or_init(|| {
        let json: serde_json::Value =
            serde_json::from_str(crate::generated::CHEMICALS_JSON).expect("chemicals.json");
        let mut out = BTreeMap::new();
        if let Some(chemicals) = json["chemicals"].as_object() {
            for (id, def) in chemicals {
                let pigment = def["color"].as_str().and_then(|c| PIGMENT_COLORS.iter().find(|(n, _)| *n == c)).map(|(_, rgb)| 0xFF00_0000 | rgb);
                let text = def["tint"].as_str().or_else(|| def["color_representation"].as_str());
                let tint = text.and_then(parse_hex_argb).or(pigment).unwrap_or(0xFF_A0_A0_A0);
                // `BasicChemical`'s default icon, `EnumColorPigment`'s for pigments.
                let default = if pigment.is_some() { "mekanism:mek_chemical/pigment/base" } else { "mekanism:mek_liquid/liquid" };
                let icon = def["icon"].as_str().unwrap_or(default).to_owned();
                out.insert(id.clone(), Look { tint, icon });
            }
        }
        out
    })
}

/// The tint of a chemical as Mekanism's data gives it (`0xAARRGGBB`), for GUI bars.
pub fn tint(chemical: &str) -> u32 {
    looks().get(chemical).map_or(0xFF_A0_A0_A0, |l| l.tint)
}

/// A chemical's texture (`Chemical.icon`: `mekanism:mek_liquid/liquid`), what its gauges, tanks
/// and recipe views draw tinted with [`tint`].
pub fn icon(chemical: &str) -> &'static str {
    looks().get(chemical).map_or("mekanism:mek_liquid/liquid", |l| l.icon.as_str())
}

/// Every chemical texture Mekanism's chemicals name, for the GUI copies `tools/convert.py` makes
/// (`textures/gui/sprites/chemical/`).
pub const ICONS: [&str; 8] = [
    "mekanism:mek_liquid/liquid",
    "mekanism:mek_liquid/steam",
    "mekanism:mek_chemical/infuse_type/base",
    "mekanism:mek_chemical/infuse_type/bio",
    "mekanism:mek_chemical/infuse_type/fungi",
    "mekanism:mek_chemical/pigment/base",
    "mekanism:mek_chemical/slurry/clean",
    "mekanism:mek_chemical/slurry/dirty",
];

/// The GUI sprite of a texture `icon` (`mekanism:mek_liquid/liquid` →
/// `mekanism:chemical/mek_liquid/liquid`): the first frame of its animation, which
/// `tools/convert.py` copies under `textures/gui/sprites/chemical/` so screens can draw it.
pub fn gui_sprite(icon: &str) -> String {
    let (ns, path) = icon.split_once(':').unwrap_or(("mekanism", icon));
    format!("{ns}:chemical/{path}")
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

    /// Every chemical's texture has the GUI copy its gauges draw (`tools/convert.py`), and
    /// pigments take their `EnumColor` instead of the grey fallback.
    #[test]
    fn every_chemical_has_a_gauge_texture_and_a_colour() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/mekanism/textures/gui/sprites");
        for id in ids() {
            let sprite = gui_sprite(icon(&id));
            let path = sprite.strip_prefix("mekanism:").unwrap();
            assert!(root.join(format!("{path}.png")).exists(), "{id}: no {sprite}");
            assert!(ICONS.contains(&icon(&id)), "{id}: {}", icon(&id));
            assert_ne!(tint(&id), 0xFF_A0_A0_A0, "{id} has no colour");
        }
        assert!(root.join("chemical/mek_liquid/energy.png").exists());
        assert_eq!(icon("mekanism:red"), "mekanism:mek_chemical/pigment/base");
        assert_eq!(tint("mekanism:red"), 0xFFFF_383C);
        assert_eq!(icon("mekanism:clean_iron"), "mekanism:mek_chemical/slurry/clean");
        assert_eq!(icon("mekanism:hydrogen"), "mekanism:mek_liquid/liquid");
    }

    #[test]
    fn gauges_name_what_they_hold_by_one_index() {
        for id in ["mekanism:hydrogen", "minecraft:water", "mekanism:nutritional_paste", "mekanism:antimatter"] {
            let i = resource_index(Some(id));
            assert!(i > 0 && i < 0x7FFF, "{id}: a short");
            assert_eq!(resource_at(i), Some(id));
        }
        assert_eq!(resource_index(None), 0);
        assert_eq!(resource_index(Some("othermod:goo")), 0);
        assert_eq!(resource_at(0), None);
    }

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
