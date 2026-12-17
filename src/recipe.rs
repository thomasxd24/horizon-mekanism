//! Mekanism's machine recipes, read from the data packs' JSON.
//!
//! The recipes are generic over how an item ingredient (`I`) and an item result (`O`) are held, so
//! the same parsing and matching runs against the game's `Ingredient` and `ItemStack` in the mod
//! and against plain strings in the unit tests.

use crate::chemical::{ChemicalStack, SizedChemical};
use mod_api::serde_json::Value;

/// Turns the JSON of an item ingredient or result into the caller's types.
pub trait ItemCodec {
    type In;
    type Out;
    /// An ingredient (`"minecraft:iron_ore"`, `"#c:ores/iron"`, a list, a NeoForge custom one).
    fn ingredient(&self, json: &Value) -> Option<Self::In>;
    /// A result (`{"id": "...", "count": 2}`).
    fn result(&self, json: &Value) -> Option<Self::Out>;
}

/// An item ingredient with the count a recipe takes (`{"count": 2, "ingredient": ...}`).
#[derive(Clone, Debug, PartialEq)]
pub struct Sized<I> {
    pub ingredient: I,
    pub count: u32,
}

impl<I> Sized<I> {
    fn from_json<C: ItemCodec<In = I>>(codec: &C, v: &Value) -> Option<Self> {
        Some(Self {
            ingredient: codec.ingredient(&v["ingredient"])?,
            count: v["count"].as_u64().unwrap_or(1).max(1) as u32,
        })
    }
}

/// What a machine makes from what it takes. Each variant is one of Mekanism's recipe shapes.
#[derive(Clone, Debug, PartialEq)]
pub enum MachineRecipe<I, O> {
    /// `ItemStackToItemStackRecipe`: enriching, crushing, smelting.
    ItemToItem { input: Sized<I>, output: O },
    /// `ItemStackChemicalToItemStackRecipe`: compressing, purifying, injecting, infusing.
    ItemChemicalToItem { input: Sized<I>, chemical: SizedChemical, output: O, per_tick: bool },
    /// `CombinerRecipe`.
    Combining { main: Sized<I>, extra: Sized<I>, output: O },
    /// `SawmillRecipe`: a main output, a secondary with a chance, or both.
    Sawing { input: Sized<I>, main: Option<O>, secondary: Option<O>, chance: f64 },
    /// `ItemStackToChemicalRecipe`: chemical conversion (filling a machine's tank) and oxidizing.
    ItemToChemical { input: Sized<I>, output: ChemicalStack },
}

impl<I, O> MachineRecipe<I, O> {
    /// The item input every recipe has.
    pub fn input(&self) -> &Sized<I> {
        match self {
            Self::ItemToItem { input, .. }
            | Self::ItemChemicalToItem { input, .. }
            | Self::Sawing { input, .. }
            | Self::ItemToChemical { input, .. } => input,
            Self::Combining { main, .. } => main,
        }
    }

    pub fn chemical(&self) -> Option<&SizedChemical> {
        match self {
            Self::ItemChemicalToItem { chemical, .. } => Some(chemical),
            _ => None,
        }
    }
}

/// The shapes of the recipe types this port reads, by Mekanism's type id.
pub fn shape_of(kind: &str) -> Option<Shape> {
    Some(match kind {
        "mekanism:enriching" | "mekanism:crushing" | "minecraft:smelting" => Shape::ItemToItem,
        "mekanism:compressing" | "mekanism:purifying" | "mekanism:injecting" | "mekanism:metallurgic_infusing" => {
            Shape::ItemChemicalToItem
        }
        "mekanism:combining" => Shape::Combining,
        "mekanism:sawing" => Shape::Sawing,
        "mekanism:chemical_conversion" | "mekanism:oxidizing" => Shape::ItemToChemical,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    ItemToItem,
    ItemChemicalToItem,
    Combining,
    Sawing,
    ItemToChemical,
}

/// Parses one recipe file of type `kind`. `None` for a type this port doesn't read or a file it
/// can't make sense of (an ingredient naming an item that isn't there, say).
pub fn parse<C: ItemCodec>(codec: &C, kind: &str, json: &Value) -> Option<MachineRecipe<C::In, C::Out>> {
    Some(match shape_of(kind)? {
        Shape::ItemToItem => {
            if kind == "minecraft:smelting" {
                // Vanilla's cooking recipe: a bare ingredient and `result`.
                MachineRecipe::ItemToItem {
                    input: Sized { ingredient: codec.ingredient(&json["ingredient"])?, count: 1 },
                    output: codec.result(&json["result"])?,
                }
            } else {
                MachineRecipe::ItemToItem {
                    input: Sized::from_json(codec, &json["input"])?,
                    output: codec.result(&json["output"])?,
                }
            }
        }
        Shape::ItemChemicalToItem => MachineRecipe::ItemChemicalToItem {
            input: Sized::from_json(codec, &json["item_input"])?,
            chemical: SizedChemical::from_json(&json["chemical_input"])?,
            output: codec.result(&json["output"])?,
            per_tick: json["per_tick_usage"].as_bool().unwrap_or(false),
        },
        Shape::Combining => MachineRecipe::Combining {
            main: Sized::from_json(codec, &json["main_input"])?,
            extra: Sized::from_json(codec, &json["extra_input"])?,
            output: codec.result(&json["output"])?,
        },
        Shape::Sawing => {
            let main = json.get("main_output").and_then(|v| codec.result(v));
            let secondary = json.get("secondary_output").and_then(|v| codec.result(v));
            if main.is_none() && secondary.is_none() {
                return None;
            }
            MachineRecipe::Sawing {
                input: Sized::from_json(codec, &json["input"])?,
                main,
                secondary,
                chance: json["secondary_chance"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0),
            }
        }
        Shape::ItemToChemical => MachineRecipe::ItemToChemical {
            input: Sized::from_json(codec, &json["input"])?,
            output: ChemicalStack::from_json(&json["output"])?,
        },
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use mod_api::serde_json::json;

    /// Ingredients as strings (`id` or `#tag`), results as (id, count).
    pub struct Plain;
    impl ItemCodec for Plain {
        type In = String;
        type Out = (String, u32);
        fn ingredient(&self, json: &Value) -> Option<String> {
            match json {
                Value::Null => None,
                Value::String(s) => Some(s.clone()),
                other => Some(other.to_string()),
            }
        }
        fn result(&self, json: &Value) -> Option<(String, u32)> {
            Some((json["id"].as_str()?.to_owned(), json["count"].as_u64().unwrap_or(1) as u32))
        }
    }

    #[test]
    fn enriching_parses() {
        let r = parse(
            &Plain,
            "mekanism:enriching",
            &json!({"type": "mekanism:enriching", "input": {"count": 1, "ingredient": "#c:dusts/charcoal"}, "output": {"id": "minecraft:charcoal"}}),
        )
        .unwrap();
        assert_eq!(
            r,
            MachineRecipe::ItemToItem {
                input: Sized { ingredient: "#c:dusts/charcoal".into(), count: 1 },
                output: ("minecraft:charcoal".into(), 1)
            }
        );
    }

    #[test]
    fn infusing_and_purifying_parse_with_chemicals() {
        let r = parse(
            &Plain,
            "mekanism:purifying",
            &json!({"chemical_input": {"amount": 1, "ingredient": "mekanism:oxygen"}, "item_input": {"count": 1, "ingredient": "#c:raw_materials/gold"}, "output": {"count": 2, "id": "mekanism:clump_gold"}, "per_tick_usage": true}),
        )
        .unwrap();
        let MachineRecipe::ItemChemicalToItem { chemical, output, per_tick, .. } = r else { panic!() };
        assert!(per_tick);
        assert_eq!(chemical.amount, 1);
        assert!(chemical.ingredient.test("mekanism:oxygen"));
        assert_eq!(output, ("mekanism:clump_gold".into(), 2));
    }

    #[test]
    fn sawing_keeps_its_chance() {
        let r = parse(
            &Plain,
            "mekanism:sawing",
            &json!({"input": {"count": 4, "ingredient": "minecraft:torch"}, "main_output": {"id": "minecraft:stick"}, "secondary_chance": 0.9, "secondary_output": {"id": "minecraft:coal"}}),
        )
        .unwrap();
        let MachineRecipe::Sawing { input, main, secondary, chance } = r else { panic!() };
        assert_eq!(input.count, 4);
        assert_eq!(main.unwrap().0, "minecraft:stick");
        assert_eq!(secondary.unwrap().0, "minecraft:coal");
        assert!((chance - 0.9).abs() < 1e-9);
    }

    #[test]
    fn smelting_reads_vanillas_shape() {
        let r = parse(
            &Plain,
            "minecraft:smelting",
            &json!({"ingredient": "mekanism:dust_iron", "result": {"id": "minecraft:iron_ingot"}, "cookingtime": 200}),
        )
        .unwrap();
        assert_eq!(r.input().ingredient, "mekanism:dust_iron");
    }

    #[test]
    fn unknown_types_and_broken_files_are_skipped() {
        assert!(parse(&Plain, "mekanism:painting", &json!({})).is_none());
        assert!(parse(&Plain, "mekanism:enriching", &json!({"input": {}})).is_none());
    }

    #[test]
    fn every_recipe_of_the_basic_machines_parses() {
        // The converted data must parse: walk data/*/recipe and parse each file whose type we read.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let mut seen = 0;
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.to_string_lossy().contains("/recipe/") && path.extension().is_some_and(|e| e == "json") {
                    let json: Value = mod_api::serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                    let kind = json["type"].as_str().unwrap_or_default().to_owned();
                    if shape_of(&kind).is_some() && kind != "minecraft:smelting" {
                        assert!(parse(&Plain, &kind, &json).is_some(), "{} does not parse", path.display());
                        seen += 1;
                    }
                }
            }
        }
        assert!(seen > 700, "only {seen} machine recipes found");
    }
}
