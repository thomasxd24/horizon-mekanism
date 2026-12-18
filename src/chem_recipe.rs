//! The recipes of Mekanism's chemical and fluid machines, read from the data packs' JSON (the
//! formats Mekanism's "Recipe Type JSON Syntax" wiki page describes, checked against every
//! converted file by a test).
//!
//! Like `recipe.rs`, generic over the item ingredient and result types, so the unit tests run
//! them on plain strings.

use crate::chemical::{ChemicalIngredient, ChemicalStack, SizedChemical};
use crate::recipe::{ItemCodec, Sized};
use mod_api::serde_json::Value;

/// Which fluids an ingredient takes: one, a tag, or a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FluidIngredient {
    Id(String),
    Tag(String),
    Any(Vec<FluidIngredient>),
}

impl FluidIngredient {
    pub fn from_json(v: &Value) -> Option<Self> {
        match v {
            Value::String(s) => Some(match s.strip_prefix('#') {
                Some(tag) => Self::Tag(tag.to_owned()),
                None => Self::Id(s.clone()),
            }),
            Value::Array(list) => Some(Self::Any(list.iter().map(Self::from_json).collect::<Option<_>>()?)),
            Value::Object(o) => {
                if let Some(tag) = o.get("tag").and_then(Value::as_str) {
                    Some(Self::Tag(tag.trim_start_matches('#').to_owned()))
                } else {
                    o.get("fluid").or_else(|| o.get("id")).and_then(Self::from_json)
                }
            }
            _ => None,
        }
    }

    /// Whether `fluid` matches, asking `in_tag(fluid, tag)` for tags.
    pub fn test(&self, fluid: &str, in_tag: &dyn Fn(&str, &str) -> bool) -> bool {
        match self {
            Self::Id(id) => id == fluid,
            Self::Tag(tag) => in_tag(fluid, tag),
            Self::Any(list) => list.iter().any(|i| i.test(fluid, in_tag)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SizedFluid {
    pub ingredient: FluidIngredient,
    pub amount: u32,
}

impl SizedFluid {
    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            ingredient: FluidIngredient::from_json(&v["ingredient"])?,
            amount: v["amount"].as_u64().unwrap_or(1).clamp(1, u64::from(u32::MAX)) as u32,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidOut {
    pub id: String,
    pub amount: u32,
}

impl FluidOut {
    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Self { id: v["id"].as_str()?.to_owned(), amount: v["amount"].as_u64().unwrap_or(1).min(u64::from(u32::MAX)) as u32 })
    }
}

fn sized_chemical(v: &Value) -> Option<SizedChemical> {
    SizedChemical::from_json(v)
}

fn chemical_out(v: &Value) -> Option<ChemicalStack> {
    ChemicalStack::from_json(v)
}

/// One recipe of a chemical or fluid machine.
#[derive(Clone, Debug, PartialEq)]
pub enum ChemRecipe<I, O> {
    /// Item to chemical: oxidizing, pigment extracting (`ItemStackToChemicalRecipe`).
    ItemToChemical { input: Sized<I>, output: ChemicalStack },
    /// Item and chemical to chemical: dissolution.
    ItemChemicalToChemical { item: Sized<I>, chemical: SizedChemical, per_tick: bool, output: ChemicalStack },
    /// Fluid and chemical to chemical: washing.
    FluidChemicalToChemical { fluid: SizedFluid, chemical: SizedChemical, output: ChemicalStack },
    /// Chemical to item: crystallizing.
    ChemicalToItem { input: SizedChemical, output: O },
    /// Two chemicals to one: chemical infusing, pigment mixing.
    ChemicalsToChemical { left: SizedChemical, right: SizedChemical, output: ChemicalStack },
    /// Fluid to two chemicals: separating.
    FluidToChemicals { input: SizedFluid, left: ChemicalStack, right: ChemicalStack, energy_multiplier: f64 },
    /// Fluid to chemical and back: the rotary condensentrator's two directions.
    Rotary { fluid_in: Option<SizedFluid>, chemical_in: Option<SizedChemical>, fluid_out: Option<FluidOut>, chemical_out: Option<ChemicalStack> },
    /// Chemical to chemical: centrifuging, activating.
    ChemicalToChemical { input: SizedChemical, output: ChemicalStack },
    /// Item, fluid and chemical to an item and/or a chemical: the pressurized reaction chamber.
    Reaction { item: Sized<I>, fluid: SizedFluid, chemical: SizedChemical, duration: u32, energy_required: u64, item_out: Option<O>, chemical_out: Option<ChemicalStack> },
    /// Item and chemical to item with a duration: painting, nucleosynthesizing.
    ItemChemicalToItem { item: Sized<I>, chemical: SizedChemical, per_tick: bool, output: O, duration: Option<u32> },
}

/// Parses one recipe of type `kind`; `None` for a type this file doesn't read or a file it can't
/// make sense of.
pub fn parse<C: ItemCodec>(codec: &C, kind: &str, j: &Value) -> Option<ChemRecipe<C::In, C::Out>> {
    let sized_item = |v: &Value| -> Option<Sized<C::In>> {
        Some(Sized { ingredient: codec.ingredient(&v["ingredient"])?, count: v["count"].as_u64().unwrap_or(1).max(1) as u32 })
    };
    Some(match kind {
        "mekanism:oxidizing" | "mekanism:pigment_extracting" => {
            ChemRecipe::ItemToChemical { input: sized_item(&j["input"])?, output: chemical_out(&j["output"])? }
        }
        "mekanism:dissolution" => ChemRecipe::ItemChemicalToChemical {
            item: sized_item(&j["item_input"])?,
            chemical: sized_chemical(&j["chemical_input"])?,
            per_tick: j["per_tick_usage"].as_bool().unwrap_or(false),
            output: chemical_out(&j["output"])?,
        },
        "mekanism:washing" => ChemRecipe::FluidChemicalToChemical {
            fluid: SizedFluid::from_json(&j["fluid_input"])?,
            chemical: sized_chemical(&j["chemical_input"])?,
            output: chemical_out(&j["output"])?,
        },
        "mekanism:crystallizing" => ChemRecipe::ChemicalToItem { input: sized_chemical(&j["input"])?, output: codec.result(&j["output"])? },
        "mekanism:chemical_infusing" | "mekanism:pigment_mixing" => ChemRecipe::ChemicalsToChemical {
            left: sized_chemical(&j["left_input"])?,
            right: sized_chemical(&j["right_input"])?,
            output: chemical_out(&j["output"])?,
        },
        "mekanism:separating" => ChemRecipe::FluidToChemicals {
            input: SizedFluid::from_json(&j["input"])?,
            left: chemical_out(&j["output"]["left"])?,
            right: chemical_out(&j["output"]["right"])?,
            energy_multiplier: j["energy_multiplier"].as_f64().unwrap_or(1.0).max(0.0),
        },
        "mekanism:rotary" => {
            let r = ChemRecipe::Rotary {
                fluid_in: SizedFluid::from_json(&j["fluid_input"]),
                chemical_in: sized_chemical(&j["chemical_input"]),
                fluid_out: FluidOut::from_json(&j["fluid_output"]),
                chemical_out: chemical_out(&j["chemical_output"]),
            };
            match &r {
                ChemRecipe::Rotary { fluid_in, chemical_in, fluid_out, chemical_out }
                    if (fluid_in.is_some() && chemical_out.is_some()) || (chemical_in.is_some() && fluid_out.is_some()) => {}
                _ => return None,
            }
            r
        }
        "mekanism:centrifuging" | "mekanism:activating" => {
            ChemRecipe::ChemicalToChemical { input: sized_chemical(&j["input"])?, output: chemical_out(&j["output"])? }
        }
        "mekanism:reaction" => {
            let item_out = codec.result(&j["output"]["item"]);
            let chemical_out = chemical_out(&j["output"]["chemical"]);
            if item_out.is_none() && chemical_out.is_none() {
                return None;
            }
            ChemRecipe::Reaction {
                item: sized_item(&j["item_input"])?,
                fluid: SizedFluid::from_json(&j["fluid_input"])?,
                chemical: sized_chemical(&j["chemical_input"])?,
                duration: j["duration"].as_u64().unwrap_or(100).clamp(1, 72_000) as u32,
                energy_required: j["energy_required"].as_u64().unwrap_or(0),
                item_out,
                chemical_out,
            }
        }
        "mekanism:painting" | "mekanism:nucleosynthesizing" => ChemRecipe::ItemChemicalToItem {
            item: sized_item(&j["item_input"])?,
            chemical: sized_chemical(&j["chemical_input"])?,
            per_tick: j["per_tick_usage"].as_bool().unwrap_or(false),
            output: codec.result(&j["output"])?,
            duration: j["duration"].as_u64().map(|d| d.clamp(1, 72_000) as u32),
        },
        _ => return None,
    })
}

/// The chemical ingredients a recipe takes, for deciding what an input tank accepts.
pub fn chemical_inputs<I, O>(r: &ChemRecipe<I, O>) -> Vec<&ChemicalIngredient> {
    match r {
        ChemRecipe::ItemChemicalToChemical { chemical, .. }
        | ChemRecipe::FluidChemicalToChemical { chemical, .. }
        | ChemRecipe::Reaction { chemical, .. }
        | ChemRecipe::ItemChemicalToItem { chemical, .. } => vec![&chemical.ingredient],
        ChemRecipe::ChemicalToItem { input, .. } | ChemRecipe::ChemicalToChemical { input, .. } => vec![&input.ingredient],
        ChemRecipe::ChemicalsToChemical { left, right, .. } => vec![&left.ingredient, &right.ingredient],
        ChemRecipe::Rotary { chemical_in, .. } => chemical_in.iter().map(|c| &c.ingredient).collect(),
        ChemRecipe::ItemToChemical { .. } | ChemRecipe::FluidToChemicals { .. } => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::serde_json;

    struct Strings;
    impl ItemCodec for Strings {
        type In = String;
        type Out = String;
        fn ingredient(&self, json: &Value) -> Option<String> {
            (!json.is_null()).then(|| json.to_string())
        }
        fn result(&self, json: &Value) -> Option<String> {
            json["id"].as_str().map(str::to_owned)
        }
    }

    const TYPES: [&str; 13] = [
        "mekanism:oxidizing",
        "mekanism:pigment_extracting",
        "mekanism:dissolution",
        "mekanism:washing",
        "mekanism:crystallizing",
        "mekanism:chemical_infusing",
        "mekanism:pigment_mixing",
        "mekanism:separating",
        "mekanism:rotary",
        "mekanism:centrifuging",
        "mekanism:activating",
        "mekanism:reaction",
        "mekanism:painting",
    ];

    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "json") {
                out.push(p);
            }
        }
    }

    /// Every converted recipe of these types parses (a format change in the data would make
    /// machines silently idle).
    #[test]
    fn every_chemical_machine_recipe_parses() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let mut files = Vec::new();
        walk(&root, &mut files);
        let mut counts = std::collections::BTreeMap::new();
        for f in files {
            let Ok(text) = std::fs::read_to_string(&f) else { continue };
            let Ok(json) = serde_json::from_str::<Value>(&text) else { continue };
            let Some(kind) = json["type"].as_str() else { continue };
            if !TYPES.contains(&kind) && kind != "mekanism:nucleosynthesizing" {
                continue;
            }
            assert!(parse(&Strings, kind, &json).is_some(), "{} did not parse", f.display());
            *counts.entry(kind.to_owned()).or_insert(0) += 1;
        }
        for kind in TYPES {
            assert!(counts.get(kind).copied().unwrap_or(0) > 0, "no {kind} recipes found");
        }
    }

    #[test]
    fn washing_and_separating_read_their_fields() {
        let washing = serde_json::json!({"chemical_input":{"amount":1,"ingredient":"mekanism:dirty_iron"},"fluid_input":{"amount":5,"ingredient":"#minecraft:water"},"output":{"amount":1,"id":"mekanism:clean_iron"}});
        let Some(ChemRecipe::FluidChemicalToChemical { fluid, chemical, output }) = parse(&Strings, "mekanism:washing", &washing) else { panic!() };
        assert_eq!(fluid.amount, 5);
        assert!(fluid.ingredient.test("minecraft:water", &|f, t| f == "minecraft:water" && t == "minecraft:water"));
        assert!(!fluid.ingredient.test("minecraft:lava", &|_, _| false));
        assert_eq!(chemical.amount, 1);
        assert_eq!(output, ChemicalStack { id: "mekanism:clean_iron".into(), amount: 1 });
        let brine = serde_json::json!({"input":{"amount":10,"ingredient":"#c:brine"},"output":{"left":{"amount":1,"id":"mekanism:sodium"},"right":{"amount":1,"id":"mekanism:chlorine"}}});
        let Some(ChemRecipe::FluidToChemicals { input, left, right, energy_multiplier }) = parse(&Strings, "mekanism:separating", &brine) else { panic!() };
        assert_eq!((input.amount, left.amount, right.id.as_str(), energy_multiplier), (10, 1, "mekanism:chlorine", 1.0));
    }

    #[test]
    fn a_rotary_recipe_needs_one_complete_direction() {
        let both = serde_json::json!({"chemical_input":{"amount":1,"ingredient":"mekanism:oxygen"},"chemical_output":{"amount":1,"id":"mekanism:oxygen"},"fluid_input":{"amount":1,"ingredient":"#c:oxygen"},"fluid_output":{"amount":1,"id":"mekanism:oxygen"}});
        assert!(parse(&Strings, "mekanism:rotary", &both).is_some());
        let half = serde_json::json!({"fluid_input":{"amount":1,"ingredient":"#c:oxygen"}});
        assert!(parse(&Strings, "mekanism:rotary", &half).is_none());
    }
}
