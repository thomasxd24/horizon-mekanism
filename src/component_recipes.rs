//! `mekanism:shaped_with_components`: shaped crafting whose result carries Mekanism's own
//! item components (the module units' `mekanism:module_type`, the upgrades'
//! `mekanism:upgrade_type`).
//!
//! Mekanism writes these as plain `minecraft:crafting_shaped` recipes. The game checks a vanilla
//! shaped recipe's result components against the component types it knows when it loads the
//! world's recipes, and at that point it doesn't yet know the types native mods register
//! (`component_types`), so every such recipe failed and the world refused to load.
//! `tools/convert.py` gives these recipes this type instead; the mod reads, matches and
//! assembles them itself, as the vanilla shaped recipe does (mirrored patterns included).
//!
//! Matching has no host, so the items and tags the recipes name are resolved into item keys
//! when tags are (re)bound (`tags_updated`, both sides).

use mod_api::serde_json::{self, Value};
use mod_api::{Compound, CraftingGrid, CraftingRecipeCodec, CraftingRecipeKind, Host, Identifier, ItemKey, ItemStack, Registrar, Tag};
use std::collections::HashMap;
use std::sync::RwLock;

/// The serializer `tools/convert.py` names in the rewritten recipes.
pub const KIND: &str = "mekanism:shaped_with_components";

/// One decoded recipe.
#[derive(Clone, Debug, PartialEq)]
struct Shaped {
    /// The trimmed pattern: each cell's ingredient (item ids and `#tag`s), `None` for a space.
    cells: Vec<Option<Vec<String>>>,
    width: usize,
    height: usize,
    result: String,
    count: u32,
    /// The result's component patch: every value is a string in these recipes.
    components: Vec<(String, String)>,
    /// The file as read, for client synchronisation.
    json: String,
}

/// Decoded recipes; a recipe's value is its index here. Reloads append (a few dozen recipes).
static RECIPES: RwLock<Vec<Shaped>> = RwLock::new(Vec::new());
/// Item ids and `#tag`s resolved to item keys at the last tag binding.
static RESOLVED: RwLock<Option<HashMap<String, Vec<ItemKey>>>> = RwLock::new(None);

fn ingredient(v: &Value) -> Result<Vec<String>, String> {
    match v {
        Value::String(s) => Ok(vec![s.clone()]),
        Value::Array(a) if !a.is_empty() => a
            .iter()
            .map(|e| e.as_str().map(str::to_owned).ok_or_else(|| format!("unsupported ingredient {e}")))
            .collect(),
        Value::Object(o) => match (o.get("item"), o.get("tag")) {
            (Some(Value::String(i)), None) => Ok(vec![i.clone()]),
            (None, Some(Value::String(t))) => Ok(vec![format!("#{t}")]),
            _ => Err(format!("unsupported ingredient {v}")),
        },
        _ => Err(format!("unsupported ingredient {v}")),
    }
}

/// `ShapedRecipePattern.shrink`: drop empty border rows and columns.
fn trim(rows: &[Vec<char>]) -> Vec<Vec<char>> {
    let filled = |r: &Vec<char>| r.iter().any(|c| *c != ' ');
    let Some(top) = rows.iter().position(filled) else { return Vec::new() };
    let bottom = rows.iter().rposition(filled).unwrap_or(top);
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let col_filled = |x: usize| rows.iter().any(|r| r.get(x).is_some_and(|c| *c != ' '));
    let Some(left) = (0..width).position(col_filled) else { return Vec::new() };
    let right = (0..width).rposition(col_filled).unwrap_or(left);
    rows[top..=bottom]
        .iter()
        .map(|r| (left..=right).map(|x| r.get(x).copied().unwrap_or(' ')).collect())
        .collect()
}

fn parse(json: &str) -> Result<Shaped, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let rows: Vec<Vec<char>> = v["pattern"]
        .as_array()
        .ok_or("missing pattern")?
        .iter()
        .map(|r| r.as_str().map(|s| s.chars().collect()).ok_or("pattern rows must be strings"))
        .collect::<Result<_, _>>()?;
    if rows.is_empty() || rows.len() > 3 || rows.iter().any(|r| r.len() > 3 || r.len() != rows[0].len()) {
        return Err("pattern must be one to three rows of one width, at most three".into());
    }
    let keys = v["key"].as_object().ok_or("missing key")?;
    let mut ingredients: HashMap<char, Vec<String>> = HashMap::new();
    for (k, i) in keys {
        let mut chars = k.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else { return Err(format!("invalid key symbol '{k}'")) };
        ingredients.insert(c, ingredient(i)?);
    }
    let rows = trim(&rows);
    let (height, width) = (rows.len(), rows.first().map_or(0, Vec::len));
    if height == 0 {
        return Err("empty pattern".into());
    }
    let cells = rows
        .iter()
        .flatten()
        .map(|c| match c {
            ' ' => Ok(None),
            c => ingredients.get(c).cloned().map(Some).ok_or_else(|| format!("pattern references undefined symbol '{c}'")),
        })
        .collect::<Result<Vec<_>, String>>()?;
    let result = &v["result"];
    let id = result["id"].as_str().ok_or("missing result id")?.to_owned();
    let count = result.get("count").map_or(Some(1), Value::as_u64).filter(|n| (1..=99).contains(n)).ok_or("result count must be between 1 and 99")? as u32;
    let components = result["components"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())).ok_or_else(|| format!("component {k}: only string values are supported")))
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Shaped { cells, width, height, result: id, count, components, json: json.to_owned() })
}

/// Whether `grid` holds the recipe, as is or mirrored (`ShapedRecipe.matches`).
/// `cells` is the row-major grid of `gw` columns, each cell's item key.
fn matches<K: PartialEq>(recipe: &Shaped, cells: &[Option<K>], gw: usize, resolved: &HashMap<String, Vec<K>>) -> bool {
    if gw == 0 {
        return false;
    }
    let gh = cells.len() / gw;
    let at = |x: usize, y: usize| cells.get(y * gw + x).and_then(Option::as_ref);
    let filled_row = |y: usize| (0..gw).any(|x| at(x, y).is_some());
    let filled_col = |x: usize| (0..gh).any(|y| at(x, y).is_some());
    let (Some(top), Some(left)) = ((0..gh).position(filled_row), (0..gw).position(filled_col)) else { return false };
    let bottom = (0..gh).rposition(filled_row).unwrap_or(top);
    let right = (0..gw).rposition(filled_col).unwrap_or(left);
    if bottom - top + 1 != recipe.height || right - left + 1 != recipe.width {
        return false;
    }
    let fits = |mirror: bool| {
        (0..recipe.height).all(|y| {
            (0..recipe.width).all(|x| {
                let px = if mirror { recipe.width - 1 - x } else { x };
                let stack = at(left + x, top + y);
                match (&recipe.cells[y * recipe.width + px], stack) {
                    (None, None) => true,
                    (Some(want), Some(item)) => want
                        .iter()
                        .any(|i| resolved.get(i).is_some_and(|keys| keys.contains(item))),
                    _ => false,
                }
            })
        })
    };
    fits(false) || fits(true)
}

fn assemble(recipe: &Shaped, resolved: &HashMap<String, Vec<ItemKey>>) -> Option<ItemStack> {
    let key = *resolved.get(&recipe.result)?.first()?;
    let mut stack = ItemStack::new(key, recipe.count)?;
    let mut patch = Compound::new();
    for (k, v) in &recipe.components {
        patch.insert(k.as_str().into(), Tag::String(v.as_str().into()));
    }
    stack.apply_components(&patch).ok()?;
    Some(stack)
}

struct Kind;

impl CraftingRecipeKind for Kind {
    type Value = u32;
    fn codec(&self) -> Option<CraftingRecipeCodec<u32>> {
        Some(CraftingRecipeCodec::wire())
    }
    fn decode(&self, json: &str) -> Result<u32, String> {
        let recipe = parse(json)?;
        let mut all = RECIPES.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(i) = all.iter().position(|r| *r == recipe) {
            return Ok(i as u32);
        }
        all.push(recipe);
        Ok(all.len() as u32 - 1)
    }
    fn write(&self, value: &u32) -> Result<String, String> {
        let all = RECIPES.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        all.get(*value as usize).map(|r| r.json.clone()).ok_or_else(|| "unknown recipe".into())
    }
    fn matches(&self, value: &u32, grid: CraftingGrid) -> bool {
        let all = RECIPES.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let resolved = RESOLVED.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        match (all.get(*value as usize), resolved.as_ref()) {
            (Some(r), Some(resolved)) => {
                let cells: Vec<Option<ItemKey>> = grid.cells.iter().map(|c| c.as_ref().map(ItemStack::item)).collect();
                matches(r, &cells, grid.width as usize, resolved)
            }
            _ => false,
        }
    }
    fn assemble(&self, value: &u32, _: CraftingGrid) -> Option<ItemStack> {
        let all = RECIPES.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let resolved = RESOLVED.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        assemble(all.get(*value as usize)?, resolved.as_ref()?)
    }
}

pub fn register(r: &mut dyn Registrar) {
    r.register_crafting_recipe_serializer(KIND, Kind);
}

/// `tags_updated`: resolve every item and tag the recipes name (the converter's list, and any
/// recipe a data pack added since) into item keys.
pub fn bind(host: &dyn Host) {
    let mut names: Vec<String> = crate::generated::COMPONENT_RECIPE_REFS.iter().map(|s| (*s).to_owned()).collect();
    for r in RECIPES.read().unwrap_or_else(std::sync::PoisonError::into_inner).iter() {
        names.extend(r.cells.iter().flatten().flatten().cloned());
        names.push(r.result.clone());
    }
    names.sort();
    names.dedup();
    let tags = host.tags();
    let resolved = names
        .into_iter()
        .map(|name| {
            let keys = match name.strip_prefix('#') {
                Some(tag) => Identifier::parse(tag).ok().and_then(|id| tags.key(&id)).and_then(|k| tags.items(k)).unwrap_or_default(),
                None => Identifier::parse(&name).ok().and_then(|id| host.item_key(&id)).into_iter().collect(),
            };
            (name, keys)
        })
        .collect();
    *RESOLVED.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(resolved);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_trims_and_reads_the_result_components() {
        let r = parse(r##"{"category":"equipment","key":{"#":"#c:dusts/osmium","A":["a:x","a:y"],"G":{"item":"a:g"}},"pattern":["   "," G ","A#A"],"result":{"id":"mekanism:upgrade","components":{"mekanism:upgrade_type":"mekanism:speed"}}}"##).unwrap();
        assert_eq!((r.width, r.height, r.count), (3, 2, 1));
        assert_eq!(r.cells[0], None);
        assert_eq!(r.cells[1], Some(vec!["a:g".to_owned()]));
        assert_eq!(r.cells[3], Some(vec!["a:x".to_owned(), "a:y".to_owned()]));
        assert_eq!(r.cells[4], Some(vec!["#c:dusts/osmium".to_owned()]));
        assert_eq!(r.components, vec![("mekanism:upgrade_type".to_owned(), "mekanism:speed".to_owned())]);
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        assert!(parse(r#"{"key":{"A":"a:x"},"pattern":["AB"],"result":{"id":"a:r"}}"#).is_err());
        assert!(parse(r#"{"key":{"A":"a:x"},"pattern":["A"],"result":{"id":"a:r","count":100}}"#).is_err());
        assert!(parse(r#"{"key":{"A":"a:x"},"pattern":["A"],"result":{"id":"a:r","components":{"a:n":1}}}"#).is_err());
        assert!(parse(r#"{"key":{"A":"a:x"},"pattern":["A","AA"],"result":{"id":"a:r"}}"#).is_err());
    }

    #[test]
    fn matches_as_vanilla_shaped_recipes_do() {
        let r = parse(r##"{"key":{"#":"#t:dust","A":["a:x","a:y"],"G":"a:g"},"pattern":[" G ","A# "],"result":{"id":"a:r"}}"##).unwrap();
        let resolved: HashMap<String, Vec<u32>> =
            [("#t:dust".to_owned(), vec![10, 11]), ("a:x".to_owned(), vec![1]), ("a:y".to_owned(), vec![2]), ("a:g".to_owned(), vec![3])].into();
        // The pattern trims to two columns: " G" over "A#".
        let grid = |cells: [Option<u32>; 9]| matches(&r, &cells, 3, &resolved);
        assert!(grid([None, Some(3), None, Some(1), Some(11), None, None, None, None]));
        // Shifted within the grid, the other list entry, and mirrored.
        assert!(grid([None, None, Some(3), None, Some(2), Some(10), None, None, None]));
        assert!(grid([Some(3), None, None, Some(10), Some(1), None, None, None, None]));
        // A wrong item, an extra item, a missing one.
        assert!(!grid([None, Some(3), None, Some(3), Some(11), None, None, None, None]));
        assert!(!grid([None, Some(3), None, Some(1), Some(11), None, Some(1), None, None]));
        assert!(!grid([None, None, None, Some(1), Some(11), None, None, None, None]));
        // Nothing resolved yet: no match.
        assert!(!matches(&r, &[None, Some(3), None, Some(1), Some(11), None, None, None, None], 3, &HashMap::new()));
    }

    #[test]
    fn trim_drops_empty_borders() {
        let rows: Vec<Vec<char>> = ["   ", " A ", "   "].iter().map(|r| r.chars().collect()).collect();
        assert_eq!(trim(&rows), vec![vec!['A']]);
    }
}
