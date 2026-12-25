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
//!
//! The same reader serves Mekanism's other crafting types, which this port registers as its own
//! kinds instead of flattening them into vanilla shaped recipes:
//! - `mekanism:mek_data` (`MekanismShapedRecipe`): the result keeps what the ingredients held
//!   (energy, the kept block contents in `mekanism:saved_data`, a bin's items), as tier
//!   upgrades and factory recipes do in Mekanism.
//! - `mekanismtools:paxel` (`PaxelRecipe`): the paxel keeps the tools' share of durability.
//! - `mekanism:bin_insert`, `mekanism:bin_extract`, `mekanism:clear_configuration`: Mekanism's
//!   special recipes (put items in a bin, take a stack out, reset an item's settings).

use mod_api::serde_json::{self, Value};
use mod_api::{Compound, CraftingGrid, CraftingRecipeCodec, CraftingRecipeKind, Host, Identifier, ItemKey, ItemStack, Registrar, Tag};
use std::collections::HashMap;
use std::sync::RwLock;

/// The serializer `tools/convert.py` names in the rewritten recipes.
pub const KIND: &str = "mekanism:shaped_with_components";
/// Shaped recipes whose result keeps the ingredients' data.
pub const MEK_DATA: &str = "mekanism:mek_data";
/// Shaped paxel recipes keeping the tools' durability.
pub const PAXEL: &str = "mekanismtools:paxel";
pub const BIN_INSERT: &str = "mekanism:bin_insert";
pub const BIN_EXTRACT: &str = "mekanism:bin_extract";
pub const CLEAR_CONFIGURATION: &str = "mekanism:clear_configuration";

/// What a shaped recipe does to its result beyond the vanilla shaped recipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Plain,
    MekData,
    Paxel,
}

/// One decoded recipe.
#[derive(Clone, Debug, PartialEq)]
struct Shaped {
    mode: Mode,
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

/// Item metadata crafting needs without a host, read at the last tag binding.
#[derive(Default)]
struct ItemInfo {
    ids: HashMap<ItemKey, String>,
    keys: HashMap<String, ItemKey>,
    max_stack: HashMap<ItemKey, u32>,
    max_damage: HashMap<ItemKey, u32>,
}

static ITEMS: RwLock<Option<ItemInfo>> = RwLock::new(None);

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

#[cfg(test)]
fn parse(json: &str) -> Result<Shaped, String> {
    parse_mode(json, Mode::Plain)
}

fn parse_mode(json: &str, mode: Mode) -> Result<Shaped, String> {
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
    Ok(Shaped { mode, cells, width, height, result: id, count, components, json: json.to_owned() })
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

/// `PaxelRecipe.assemble`: the paxel's damage from the damageable ingredients' `(max, damage)`.
/// `Some(None)`: no change (undamaged tools); `None`: too worn to make a paxel at all.
fn paxel_damage(result_max: u32, inputs: &[(u32, u32)]) -> Option<Option<u32>> {
    let (mut left, mut total) = (0u64, 0u64);
    for (max, damage) in inputs.iter().filter(|(max, _)| *max > 0) {
        left += u64::from(max.saturating_sub(*damage));
        total += u64::from(*max);
    }
    if result_max == 0 || left == total {
        return Some(None);
    }
    let target = (f64::from(result_max) * (left as f64 / total as f64)) as u32;
    match target {
        0 => None,
        t if t < result_max => Some(Some(result_max - t)),
        _ => Some(None),
    }
}

/// Data a `mek_data` result takes from its ingredients (`MekanismShapedRecipe.assemble` with
/// `RecipeUpgradeData`): summed joules (capped at what the result holds), every ingredient's
/// slot items moved into the result's slots (`ItemRecipeData`), their tanks' contents, installed
/// upgrades and auto-sort, the owner and the most restrictive mode of the ingredients
/// (`SECURITY`), the chemicals of
/// chemical items (`CHEMICAL`), the bins' contents and lock (`LOCK`) and the QIO drives' items
/// (`QIO_DRIVE`). Only what the result itself can have (`getSupportedTypes`); other settings
/// (sides, redstone, modes) start afresh. False when the data doesn't fit the result, which
/// Mekanism answers with no result at all.
fn merge_data(result: &mut ItemStack, inputs: &[&ItemStack], info: Option<&ItemInfo>) -> bool {
    let comp = |s: &ItemStack, id: &str| s.components().and_then(|c| c.as_nbt().get(&id.into()).cloned());
    let id_of = |s: &ItemStack| info.and_then(|i| i.ids.get(&s.item()).cloned()).unwrap_or_default();
    let mut patch = result.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    let keeps = crate::keep::item_keeps(result.item());
    let parts = crate::tooltips::kept_parts(&id_of(result));
    let has = |part: u8| parts & part != 0;
    let capacity = crate::energy_items::capacity_of(result);
    if (keeps && has(crate::tooltips::ENERGY)) || capacity.is_some() {
        let joules: i64 = inputs.iter().filter_map(|s| crate::energy_items::stored(s)).fold(0i64, i64::saturating_add);
        let joules = capacity.map_or(joules, |c| joules.min(c));
        if joules > 0 {
            patch.insert(crate::energy_items::COMPONENT.into(), Tag::Long(joules));
        }
    }
    if keeps {
        let saved: Vec<(String, Compound)> = inputs
            .iter()
            .filter_map(|s| match comp(s, crate::keep::COMPONENT) {
                Some(Tag::Compound(c)) => Some((id_of(s), c)),
                _ => None,
            })
            .collect();
        if !saved.is_empty() {
            let mut out = Compound::new();
            // `SortingRecipeData`: a factory sorts when one of the ingredients did.
            if id_of(result).ends_with("_factory")
                && let Some(sorting) = saved.iter().find(|(_, c)| crate::factory_sort::is_on(c)).and_then(|(_, c)| c.get(&crate::factory_sort::KEY.into()))
            {
                out.insert(crate::factory_sort::KEY.into(), sorting.clone());
            }
            if has(crate::tooltips::SECURITY) {
                let securities: Vec<crate::personal::Security> = saved.iter().map(|(_, c)| crate::personal::Security::read(c)).collect();
                match merge_security(&securities) {
                    None => return false,
                    Some(Some(security)) => security.write(&mut out),
                    Some(None) => {}
                }
            }
            // `UpgradesRecipeData`: installed upgrades add up; too many of a kind and the craft fails.
            if has(crate::tooltips::UPGRADE_BITS) {
                match crate::upgrade_install::merged(saved.iter().map(|(_, c)| c), &id_of(result)) {
                    None => return false,
                    Some(Some(upgrades)) => {
                        out.insert(crate::upgrade_install::KEY.into(), upgrades);
                    }
                    Some(None) => {}
                }
            }
            let held: Vec<(String, Vec<(u32, Compound)>)> = saved.iter().map(|(id, c)| (id.clone(), saved_items(c))).collect();
            // Personal storage takes items too, though its loot table doesn't list them.
            let takes_items = has(crate::tooltips::ITEMS) || id_of(result).starts_with("mekanism:personal_");
            if takes_items && held.iter().any(|(_, items)| !items.is_empty()) {
                let max_stack = |item: &Compound| {
                    let id = match item.get(&"id".into()) {
                        Some(Tag::String(s)) => s.to_string_lossy(),
                        _ => String::new(),
                    };
                    info.and_then(|i| i.keys.get(&id).and_then(|k| i.max_stack.get(k)).copied()).unwrap_or(64)
                };
                let Some(placed) = place_items(&id_of(result), &held, max_stack) else { return false };
                out.insert("items".into(), items_tag(&placed));
            }
            let tanks: Vec<&Compound> = saved.iter().map(|(_, c)| c).collect();
            let Some(merged) = merge_tanks(out, &tanks, result, &id_of(result)) else { return false };
            out = merged;
            if !out.is_empty() {
                patch.insert(crate::keep::COMPONENT.into(), Tag::Compound(out));
            }
        }
    }
    if let Some(capacity) = crate::bins::item_capacity(result.item()) {
        let held: Vec<BinContents> = inputs.iter().filter(|s| comp(s, crate::bins::CONTENTS).is_some()).map(|s| bin_contents(s)).collect();
        let Some(merged) = merge_bins(&held, capacity.unwrap_or(u64::MAX)) else { return false };
        if let Some(Tag::Compound(contents)) = merged.and_then(|m| comp(&with_bin_contents(result, &m), crate::bins::CONTENTS)) {
            patch.insert(crate::bins::CONTENTS.into(), Tag::Compound(contents));
        }
    }
    if let Some((size, types)) = crate::qio::DRIVES.iter().find(|(d, _, _)| *d == id_of(result)).map(|(_, c, t)| (*c, *t)) {
        let mut all: Vec<(Compound, u64)> = Vec::new();
        for s in inputs {
            crate::qio::merge(&mut all, &crate::qio::Contents::read(comp(s, crate::qio::CONTENTS).as_ref()).0);
        }
        if !all.is_empty() {
            let contents = crate::qio::Contents(all);
            // `QIORecipeData.applyToStack`: the drive must hold it all.
            if contents.total() > size || contents.0.len() > types {
                return false;
            }
            patch.insert(crate::qio::CONTENTS.into(), contents.tag());
        }
    }
    let _ = result.set_components(patch);
    // Chemical items (a jetpack into an armored one, a chemical tank into a scuba tank): every
    // ingredient's chemical goes in, or the craft fails.
    if crate::chem_items::holds(result).is_some_and(|h| h.store == crate::chem_items::Store::Component) {
        for (chemical, amount) in inputs.iter().filter(|s| crate::chem_items::holds(s).is_some()).filter_map(|s| crate::chem_items::contents(s)) {
            let (went, filled) = crate::chem_items::fill(result, &chemical, amount);
            if went < amount {
                return false;
            }
            *result = filled;
        }
    }
    true
}

/// The contents of every ingredient's tank in one tank of `capacity` (`ResourceRecipeData`):
/// `None` when they differ or are too much, which fails the craft.
fn one_tank(held: &[(String, u64)], capacity: u64) -> Option<Option<(String, u64)>> {
    let Some((id, _)) = held.first() else { return Some(None) };
    let total = held.iter().fold(0u64, |sum, (_, n)| sum.saturating_add(*n));
    (held.iter().all(|(other, _)| other == id) && total <= capacity).then(|| Some((id.clone(), total)))
}

/// `out` with the ingredients' tanks (`saved`) in the tank of `result`: a chemical or fluid
/// tank's, or a machine's, factory's or generator's own (`merge_machine_tanks`). A block without
/// tanks ignores what the ingredients held, as Mekanism does. `None` when the craft fails.
fn merge_tanks(out: Compound, saved: &[&Compound], result: &ItemStack, id: &str) -> Option<Compound> {
    if let Some(h) = crate::chem_items::holds(result)
        && h.store == crate::chem_items::Store::SavedTank
    {
        let held: Vec<(String, u64)> = saved.iter().filter_map(|c| crate::chem_items::saved_tank(c)).collect();
        // A chemical tank takes anything but radioactive chemicals.
        if held.iter().any(|(chemical, n)| *n > 0 && crate::radiation::radioactivity(chemical) > 0.0) {
            return None;
        }
        return Some(match one_tank(&held, h.capacity)? {
            Some((id, amount)) => crate::chem_items::with_saved_tank(out, &id, amount),
            None => out,
        });
    }
    if let Some((capacity, false)) = crate::fluid_tank_item::tank_info(result.item()) {
        let held: Vec<(String, u64)> = saved.iter().filter_map(|c| crate::fluid_tank_item::saved_fluid(c)).map(|(f, n)| (f, u64::from(n))).collect();
        return Some(match one_tank(&held, u64::from(capacity))? {
            Some((id, amount)) => crate::fluid_tank_item::with_fluid(out, &id, amount as u32, capacity),
            None => out,
        });
    }
    match crate::chem_machines::item_tanks(id) {
        Some(tanks) => merge_machine_tanks(out, saved, &tanks),
        None => Some(out),
    }
}

/// `ResourceRecipeData.insertInto`: puts everything `held` into tanks of these capacities, tanks
/// already holding something first, then empty ones, each taking what `valid(tank, id)` lets it.
/// `None` when something doesn't fit, which fails the craft.
fn fill_tanks(held: &[(String, u64)], capacities: &[u64], valid: impl Fn(usize, &str) -> bool) -> Option<Vec<Option<(String, u64)>>> {
    let mut tanks: Vec<Option<(String, u64)>> = vec![None; capacities.len()];
    for (id, amount) in held {
        let mut left = *amount;
        let (full, empty): (Vec<usize>, Vec<usize>) = (0..tanks.len()).partition(|i| tanks[*i].is_some());
        for i in full.into_iter().chain(empty) {
            let stored = match &tanks[i] {
                Some((other, _)) if other != id => continue,
                Some((_, n)) => *n,
                None => 0,
            };
            let add = capacities[i].saturating_sub(stored).min(left);
            if add > 0 && valid(i, id) {
                tanks[i] = Some((id.clone(), stored + add));
                left -= add;
            }
        }
        if left > 0 {
            return None;
        }
    }
    Some(tanks)
}

/// `out` with the ingredients' chemicals and fluids in a machine's own tanks.
fn merge_machine_tanks(mut out: Compound, saved: &[&Compound], to: &crate::chem_machines::ItemTanks) -> Option<Compound> {
    use crate::{chemical::ChemicalTank, tanks::FluidTank};
    // Far more tanks than any block has: a kept block's are all read.
    let chemicals: Vec<(String, u64)> =
        saved.iter().flat_map(|c| crate::tanks::read_chemicals(c, &[u64::MAX; 8])).filter(|t| t.amount > 0).filter_map(|t| Some((t.chemical?, t.amount))).collect();
    let fluids: Vec<(String, u64)> =
        saved.iter().flat_map(|c| crate::tanks::read_fluids(c, &[u32::MAX; 8])).filter(|t| t.amount > 0).filter_map(|t| Some((t.fluid?, u64::from(t.amount)))).collect();
    out.remove(&"chemicals".into());
    out.remove(&"fluids".into());
    // A block without such tanks ignores what the ingredients held.
    if !chemicals.is_empty() && !to.chemicals.is_empty() {
        let filled = fill_tanks(&chemicals, &to.chemicals, |i, id| to.takes_chemical(i, id))?;
        let tanks: Vec<ChemicalTank> = filled
            .into_iter()
            .zip(&to.chemicals)
            .map(|(held, &capacity)| {
                let mut t = ChemicalTank::new(capacity);
                if let Some((id, n)) = held {
                    t.insert(&id, n, false);
                }
                t
            })
            .collect();
        crate::tanks::write_chemicals(&mut out, &tanks);
    }
    if !fluids.is_empty() && !to.fluids.is_empty() {
        let filled = fill_tanks(&fluids, &to.fluids, |_, id| to.takes_fluid(id))?;
        let tanks: Vec<FluidTank> = filled
            .into_iter()
            .zip(&to.fluids)
            .map(|(held, &capacity)| {
                let mut t = FluidTank::new(capacity as u32);
                if let Some((id, n)) = held {
                    t.insert(&id, n as u32, false);
                }
                t
            })
            .collect();
        crate::tanks::write_fluids(&mut out, &tanks);
    }
    Some(out)
}

/// A kept block's slot items (`items`: `{slot, item}`), by slot.
fn saved_items(saved: &Compound) -> Vec<(u32, Compound)> {
    let Some(Tag::List(list)) = saved.get(&"items".into()) else { return Vec::new() };
    list.iter()
        .filter_map(|e| match e {
            Tag::Compound(c) => match (c.get(&"slot".into()), c.get(&"item".into())) {
                (Some(Tag::Int(slot)), Some(Tag::Compound(item))) => Some((*slot as u32, item.clone())),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn items_tag(items: &[(u32, Compound)]) -> Tag {
    Tag::List(
        items
            .iter()
            .map(|(slot, item)| {
                let mut c = Compound::new();
                c.insert("slot".into(), Tag::Int(*slot as i32));
                c.insert("item".into(), Tag::Compound(item.clone()));
                Tag::Compound(c)
            })
            .collect(),
    )
}

/// A block id without its tier (`basic_energy_cube` and `elite_energy_cube` are one family).
fn family(id: &str) -> &str {
    let path = id.split_once(':').map_or(id, |(_, p)| p);
    ["basic_", "advanced_", "elite_", "ultimate_", "creative_"].iter().find_map(|t| path.strip_prefix(t)).unwrap_or(path)
}

/// `ItemRecipeData.applyToStack` for kept blocks: each ingredient's slot items (by the block
/// they came from) go into the result's slots that take them, a slot already holding the item
/// first, then empty ones, a stack at most (`ResourceRecipeData.insertInto`). A machine's or
/// factory's slots take what the same kind of slot held, but an output slot takes nothing
/// (`OUTPUT_SLOT_CREATOR` is internal only); a tier of the same block keeps each slot as it
/// was. `None` when something doesn't fit.
fn place_items(result: &str, held: &[(String, Vec<(u32, Compound)>)], max_stack: impl Fn(&Compound) -> u32) -> Option<Vec<(u32, Compound)>> {
    use crate::installers::Role;
    let to_roles = crate::installers::roles(result);
    let count_of = |c: &Compound| match c.get(&"count".into()) {
        Some(Tag::Int(n)) => (*n).max(0) as u32,
        Some(Tag::Byte(n)) => (*n).max(0) as u32,
        _ => 1,
    };
    let same = |a: &Compound, b: &Compound| {
        let strip = |c: &Compound| {
            let mut c = c.clone();
            c.remove(&"count".into());
            c
        };
        strip(a) == strip(b)
    };
    let mut out: Vec<(u32, Compound)> = Vec::new();
    for (from, items) in held {
        let from_roles = crate::installers::roles(from);
        for (slot, item) in items {
            let takes = |to: u32| match (&from_roles, &to_roles) {
                (Some(f), Some(t)) => {
                    let role = f.get(*slot as usize).copied();
                    role != Some(Role::Output) && role == t.get(to as usize).copied()
                }
                _ => family(from) == family(result) && to == *slot,
            };
            let max = max_stack(item).max(1);
            let mut left = count_of(item);
            // A slot that holds this item already, then an empty one.
            for entry in out.iter_mut().filter(|e| takes(e.0) && same(&e.1, item)) {
                let room = max.saturating_sub(count_of(&entry.1)).min(left);
                if room > 0 {
                    let n = count_of(&entry.1) + room;
                    entry.1.insert("count".into(), Tag::Int(n as i32));
                    left -= room;
                }
            }
            let candidates: Vec<u32> = match &to_roles {
                Some(t) => (0..t.len() as u32).collect(),
                None => vec![*slot],
            };
            for to in candidates {
                if left == 0 {
                    break;
                }
                if !takes(to) || out.iter().any(|(s, _)| *s == to) {
                    continue;
                }
                let n = left.min(max);
                let mut placed = item.clone();
                placed.insert("count".into(), Tag::Int(n as i32));
                out.push((to, placed));
                left -= n;
            }
            if left > 0 {
                return None;
            }
        }
    }
    out.sort_by_key(|(s, _)| *s);
    Some(out)
}

fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Kind(Mode);

impl CraftingRecipeKind for Kind {
    type Value = u32;
    fn codec(&self) -> Option<CraftingRecipeCodec<u32>> {
        Some(CraftingRecipeCodec::wire())
    }
    fn decode(&self, json: &str) -> Result<u32, String> {
        let recipe = parse_mode(json, self.0)?;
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
    fn assemble(&self, value: &u32, grid: CraftingGrid) -> Option<ItemStack> {
        let all = RECIPES.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let resolved = RESOLVED.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let recipe = all.get(*value as usize)?;
        let mut out = assemble(recipe, resolved.as_ref()?)?;
        let inputs: Vec<&ItemStack> = grid.cells.iter().flatten().collect();
        match recipe.mode {
            Mode::Plain => {}
            Mode::MekData => {
                if !merge_data(&mut out, &inputs, read(&ITEMS).as_ref()) {
                    return None;
                }
            }
            Mode::Paxel => {
                let info = read(&ITEMS);
                let max = |k: ItemKey| info.as_ref().and_then(|i| i.max_damage.get(&k).copied()).unwrap_or(0);
                let tools: Vec<(u32, u32)> = inputs.iter().map(|s| (max(s.item()), s.damage())).collect();
                if !out.is_damaged() && let Some(damage) = paxel_damage(max(out.item()), &tools)? {
                    out.set_damage(damage);
                }
            }
        }
        Some(out)
    }
}

/// A bin's contents as its item carries them (`bins.rs`): the item, how many, whether locked.
#[derive(Clone, Debug, PartialEq)]
struct BinContents {
    item: Option<Compound>,
    count: u64,
    locked: bool,
}

fn bin_contents(bin: &ItemStack) -> BinContents {
    let c = bin.components().and_then(|c| match c.as_nbt().get(&crate::bins::CONTENTS.into()) {
        Some(Tag::Compound(c)) => Some(c.clone()),
        _ => None,
    });
    let Some(c) = c else { return BinContents { item: None, count: 0, locked: false } };
    BinContents {
        item: match c.get(&"item".into()) {
            Some(Tag::Compound(i)) => Some(i.clone()),
            _ => None,
        },
        count: match c.get(&"count".into()) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            Some(Tag::Int(v)) => (*v).max(0) as u64,
            _ => 0,
        },
        locked: matches!(c.get(&"locked".into()), Some(Tag::Byte(1))),
    }
}

fn with_bin_contents(bin: &ItemStack, contents: &BinContents) -> ItemStack {
    let mut out = bin.clone();
    let mut patch = out.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    match &contents.item {
        Some(item) if contents.count > 0 || contents.locked => {
            let mut c = Compound::new();
            c.insert("item".into(), Tag::Compound(item.clone()));
            c.insert("count".into(), Tag::Long(contents.count as i64));
            c.insert("locked".into(), Tag::Byte(i8::from(contents.locked)));
            patch.insert(crate::bins::CONTENTS.into(), Tag::Compound(c));
        }
        _ => {
            patch.remove(&crate::bins::CONTENTS.into());
        }
    }
    let _ = out.set_components(patch);
    out
}

/// The bins' contents in one bin of `capacity`: their sum, locked when one is. None when they
/// hold different items or don't fit; `Some(None)` without any.
fn merge_bins(held: &[BinContents], capacity: u64) -> Option<Option<BinContents>> {
    let mut held = held.iter().filter(|b| b.item.is_some());
    let Some(mut out) = held.next().cloned() else { return Some(None) };
    for b in held {
        if b.item != out.item {
            return None;
        }
        out.count = out.count.saturating_add(b.count);
        out.locked |= b.locked;
    }
    (out.count <= capacity).then_some(Some(out))
}

/// `SecurityRecipeData.merge`: the owner, and the most restrictive mode (private, then trusted,
/// then public). None when two owners differ; `Some(None)` when no ingredient has one.
fn merge_security(all: &[crate::personal::Security]) -> Option<Option<crate::personal::Security>> {
    let mut out: Option<(u128, usize)> = None;
    for s in all {
        let Some(owner) = s.owner else { continue };
        out = match out {
            None => Some((owner, s.mode)),
            Some((o, _)) if o != owner => return None,
            Some((_, mode)) => Some((owner, if mode == 1 || s.mode == 1 { 1 } else { mode.max(s.mode) })),
        };
    }
    Some(out.map(|(owner, mode)| crate::personal::Security { owner: Some(owner), mode }))
}

#[cfg(test)]
mod merge_tests {
    use super::*;
    use crate::personal::Security;

    #[test]
    fn one_owner_keeps_the_most_restrictive_mode() {
        let s = |owner, mode| Security { owner, mode };
        let merged = |all: &[Security]| merge_security(all).map(|m| m.map(|m| (m.owner, m.mode)));
        assert_eq!(merged(&[s(None, 0)]), Some(None));
        assert_eq!(merged(&[s(Some(1), 0), s(None, 0), s(Some(1), 2)]), Some(Some((Some(1), 2))));
        assert_eq!(merged(&[s(Some(1), 1), s(Some(1), 2)]), Some(Some((Some(1), 1))));
        assert_eq!(merged(&[s(Some(1), 0), s(Some(2), 0)]), None);
    }

    #[test]
    fn bins_add_up_and_stay_locked() {
        let item = |id: &str| {
            let mut c = Compound::new();
            c.insert("id".into(), Tag::String(id.into()));
            Some(c)
        };
        let bin = |id: &str, count, locked| BinContents { item: item(id), count, locked };
        assert_eq!(merge_bins(&[], 100), Some(None));
        assert_eq!(merge_bins(&[bin("a", 0, true)], 100), Some(Some(bin("a", 0, true))));
        assert_eq!(merge_bins(&[bin("a", 40, false), bin("a", 60, true)], 100), Some(Some(bin("a", 100, true))));
        assert_eq!(merge_bins(&[bin("a", 41, false), bin("a", 60, true)], 100), None);
        assert_eq!(merge_bins(&[bin("a", 1, false), bin("b", 1, false)], 100), None);
    }
}

/// One item of `stack` as item NBT (`ItemStack::to_nbt`'s form), from the bound item ids.
fn item_nbt(info: &ItemInfo, stack: &ItemStack) -> Option<Compound> {
    let mut value = Compound::new();
    value.insert("id".into(), Tag::String(info.ids.get(&stack.item())?.as_str().into()));
    let mut patch = stack.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    if let Some(damage) = stack.damage_component() {
        patch.insert("minecraft:damage".into(), Tag::Int(damage as i32));
    }
    if !patch.is_empty() {
        value.insert("components".into(), Tag::Compound(patch));
    }
    Some(value)
}

/// Item NBT back to a stack of `count` (`ItemStack::from_nbt`), from the bound item ids.
fn stack_of(info: &ItemInfo, nbt: &Compound, count: u32) -> Option<ItemStack> {
    let Some(Tag::String(id)) = nbt.get(&"id".into()) else { return None };
    let key = *info.keys.get(&id.to_string_lossy().to_string())?;
    let mut stack = ItemStack::new(key, count)?;
    if let Some(Tag::Compound(patch)) = nbt.get(&"components".into()) {
        stack.set_components(patch.clone()).ok()?;
    }
    Some(stack)
}

/// How many items a bin of `capacity` holding `held` takes in (`None` capacity: creative, which
/// takes nothing in, as Mekanism's creative bin).
fn bin_room(capacity: Option<u64>, held: u64, adding: u64) -> u64 {
    capacity.map_or(0, |c| c.saturating_sub(held).min(adding))
}

/// `BinInsertRecipe`: one bin (alone in its cell) and items of one kind, one taken from each cell.
fn bin_insert(grid: &CraftingGrid) -> Option<ItemStack> {
    let info = read(&ITEMS);
    let info = info.as_ref()?;
    let mut bin: Option<&ItemStack> = None;
    let mut found: Option<&ItemStack> = None;
    let mut adding = 0u64;
    for stack in grid.cells.iter().flatten() {
        if crate::bins::item_capacity(stack.item()).is_some() {
            if bin.is_some() || stack.count() > 1 {
                return None;
            }
            bin = Some(stack);
        } else {
            if found.is_some_and(|f| !crate::machine::Stack::stacks_with(f, stack)) {
                return None;
            }
            found = found.or(Some(stack));
            adding += 1;
        }
    }
    let (bin, found) = (bin?, found?);
    let mut contents = bin_contents(bin);
    let one = item_nbt(info, &crate::machine::Stack::with_count(found, 1))?;
    if let Some(held) = &contents.item
        && (contents.count > 0 || contents.locked)
        && stack_of(info, held, 1).is_none_or(|h| !crate::machine::Stack::stacks_with(&h, found))
    {
        return None;
    }
    let room = bin_room(crate::bins::item_capacity(bin.item())?, contents.count, adding);
    if room == 0 {
        return None;
    }
    contents.item = Some(one);
    contents.count += room;
    Some(with_bin_contents(bin, &contents))
}

/// `BinExtractRecipe`: a bin alone in the grid gives up to a stack of what it holds; the bin,
/// with that much less, stays in the grid.
fn bin_extract(grid: &CraftingGrid) -> Option<(usize, ItemStack, ItemStack)> {
    let info = read(&ITEMS);
    let info = info.as_ref()?;
    let mut filled = grid.cells.iter().enumerate().filter_map(|(i, c)| c.as_ref().map(|s| (i, s)));
    let (slot, bin) = filled.next()?;
    if filled.next().is_some() || bin.count() != 1 {
        return None;
    }
    let capacity = crate::bins::item_capacity(bin.item())?;
    let mut contents = bin_contents(bin);
    let held = contents.item.as_ref()?;
    if contents.count == 0 {
        return None;
    }
    let one = stack_of(info, held, 1)?;
    let max = info.max_stack.get(&one.item()).copied().unwrap_or(64).clamp(1, 99);
    let taken = contents.count.min(u64::from(max)) as u32;
    if capacity.is_some() {
        contents.count -= u64::from(taken);
    }
    Some((slot, crate::machine::Stack::with_count(&one, taken), with_bin_contents(bin, &contents)))
}

/// `MekanismTags.DataComponents.CLEARABLE_CONFIG`, as this port names those components.
const CLEARABLE: [&str; 22] = [
    "mekanism:disassembler_mode",
    "mekanism:configurator_mode",
    "mekanism:flamethrower_mode",
    "mekanism:free_runner_mode",
    "mekanism:jetpack_mode",
    "mekanism:scuba_tank_mode",
    "mekanism:electric_bow_mode",
    "mekanism:bucket_mode",
    "mekanism:rotary_mode",
    "mekanism:dump_mode",
    "mekanism:secondary_dump_mode",
    "mekanism:edit_mode",
    "mekanism:redstone_control",
    "mekanism:redstone_output",
    "mekanism:color",
    "mekanism:configuration_data",
    "mekanism:ejector",
    "mekanism:side_config",
    "mekanismadditions:walkie_data",
    "mekanismgenerators:fission_logic",
    "mekanismgenerators:fusion_logic",
    "mekanismgenerators:active_cooled",
];

/// The settings a kept block carries in `mekanism:saved_data` (sides, ejecting, redstone mode).
const CLEARABLE_SAVED: [&str; 5] = ["side_config", "ejector", "eject", "eject_delay", "redstone_control"];

/// `ClearConfigurationRecipe`: one item alone, with settings to clear, comes out without them.
fn clear_configuration(grid: &CraftingGrid) -> Option<ItemStack> {
    let mut filled = grid.cells.iter().flatten();
    let target = filled.next()?;
    if filled.next().is_some() {
        return None;
    }
    let mut patch = target.components()?.as_nbt().clone();
    let mut cleared = false;
    for id in CLEARABLE {
        cleared |= patch.remove(&id.into()).is_some();
    }
    if let Some(Tag::Compound(saved)) = patch.get_mut(&crate::keep::COMPONENT.into()) {
        for key in CLEARABLE_SAVED {
            cleared |= saved.remove(&key.into()).is_some();
        }
    }
    if !cleared {
        return None;
    }
    let mut out = crate::machine::Stack::with_count(target, 1);
    out.set_components(patch).ok()?;
    Some(out)
}

/// Mekanism's special recipes: a fixed rule, nothing to read from the file.
#[derive(Clone, Copy)]
enum Special {
    BinInsert,
    BinExtract,
    ClearConfiguration,
}

impl Special {
    fn result(self, grid: &CraftingGrid) -> Option<ItemStack> {
        match self {
            Special::BinInsert => bin_insert(grid),
            Special::BinExtract => bin_extract(grid).map(|(_, out, _)| out),
            Special::ClearConfiguration => clear_configuration(grid),
        }
    }
}

impl CraftingRecipeKind for Special {
    type Value = u32;
    fn codec(&self) -> Option<CraftingRecipeCodec<u32>> {
        Some(CraftingRecipeCodec::wire())
    }
    fn decode(&self, _: &str) -> Result<u32, String> {
        Ok(0)
    }
    fn write(&self, _: &u32) -> Result<String, String> {
        Ok(r#"{"category":"misc"}"#.into())
    }
    fn matches(&self, _: &u32, grid: CraftingGrid) -> bool {
        self.result(&grid).is_some()
    }
    fn assemble(&self, _: &u32, grid: CraftingGrid) -> Option<ItemStack> {
        self.result(&grid)
    }
    fn remaining_items(&self, _: &u32, grid: CraftingGrid) -> Option<Vec<Option<ItemStack>>> {
        // Taking a stack out leaves the bin, holding less, where it was.
        let Special::BinExtract = self else { return None };
        let (slot, _, bin) = bin_extract(&grid)?;
        Some((0..grid.cells.len()).map(|i| (i == slot).then(|| bin.clone())).collect())
    }
}

pub fn register(r: &mut dyn Registrar) {
    r.register_crafting_recipe_serializer(KIND, Kind(Mode::Plain));
    r.register_crafting_recipe_serializer(MEK_DATA, Kind(Mode::MekData));
    r.register_crafting_recipe_serializer(PAXEL, Kind(Mode::Paxel));
    r.register_crafting_recipe_serializer(BIN_INSERT, Special::BinInsert);
    r.register_crafting_recipe_serializer(BIN_EXTRACT, Special::BinExtract);
    r.register_crafting_recipe_serializer(CLEAR_CONFIGURATION, Special::ClearConfiguration);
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
    let mut info = ItemInfo::default();
    for id in host.item_ids() {
        let Some(key) = host.item_key(&id) else { continue };
        if let Some(n) = host.max_stack_size(key) {
            info.max_stack.insert(key, n);
        }
        if let Some(n) = host.max_damage(key).filter(|n| *n > 0) {
            info.max_damage.insert(key, n);
        }
        info.ids.insert(key, id.to_string());
        info.keys.insert(id.to_string(), key);
    }
    *ITEMS.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(info);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, count: i32) -> Compound {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(id.into()));
        c.insert("count".into(), Tag::Int(count));
        c
    }

    #[test]
    fn a_machines_tanks_take_what_fits() {
        let s = |id: &str, n: u64| (id.to_owned(), n);
        let any = |_: usize, _: &str| true;
        // Two basic tanks of hydrogen in a dissolution chamber: over the first tank, into the second.
        assert_eq!(fill_tanks(&[s("h", 6_000), s("h", 6_000)], &[10_000, 10_000], any), Some(vec![Some(s("h", 10_000)), Some(s("h", 2_000))]));
        assert_eq!(fill_tanks(&[s("h", 6_000), s("o", 6_000)], &[10_000, 10_000], any), Some(vec![Some(s("h", 6_000)), Some(s("o", 6_000))]));
        assert_eq!(fill_tanks(&[s("h", 20_001)], &[10_000, 10_000], any), None);
        // An input tank refuses what no recipe uses; the output tank takes it.
        assert_eq!(fill_tanks(&[s("x", 5)], &[10_000, 10_000], |i, _| i == 1), Some(vec![None, Some(s("x", 5))]));
        // The oxidizer's one output tank holds 10,000 of the basic tank's 64,000.
        let oxidizer = crate::chem_machines::item_tanks("mekanism:chemical_oxidizer").unwrap();
        let gas = |n| crate::chem_items::with_saved_tank(Compound::new(), "mekanism:hydrogen", n);
        let out = merge_machine_tanks(gas(64_000), &[&gas(9_000)], &oxidizer).unwrap();
        assert_eq!(crate::chem_items::saved_tank(&out), Some(s("mekanism:hydrogen", 9_000)));
        assert!(merge_machine_tanks(Compound::new(), &[&gas(10_001)], &oxidizer).is_none());
        let pump = crate::chem_machines::item_tanks("mekanism:fluidic_plenisher").unwrap();
        assert_eq!((pump.chemicals.len(), pump.fluids), (0, vec![10_000]));
        assert_eq!(crate::chem_machines::item_tanks("mekanism:chemical_injection_chamber").unwrap().chemicals, vec![210]);
    }

    #[test]
    fn every_result_with_tanks_is_known() {
        let tanks = |id: &str| crate::chem_machines::item_tanks(id).map(|t| (t.chemicals, t.fluids));
        // A factory's tank: its machine's times its processes.
        assert_eq!(tanks("mekanism:basic_injecting_factory"), Some((vec![630], vec![])));
        assert_eq!(tanks("mekanism:ultimate_enriching_factory"), Some((vec![], vec![])));
        assert_eq!(tanks("mekanism:laser"), None);
        assert_eq!(tanks("mekanism:nutritional_liquifier"), Some((vec![], vec![10_000])));
        let gas = crate::chem_machines::item_tanks("mekanismgenerators:gas_burning_generator").unwrap();
        assert!(gas.takes_chemical(0, "mekanism:hydrogen") && !gas.takes_chemical(0, "mekanism:oxygen"));
        let heat = crate::chem_machines::item_tanks("mekanismgenerators:heat_generator").unwrap();
        assert!(heat.takes_fluid("minecraft:lava") && !heat.takes_fluid("minecraft:water"));
        // Every block that keeps chemicals or fluids has its tanks here, or is a tank itself.
        for (id, bits) in crate::generated::KEPT_PARTS {
            if bits & (crate::tooltips::CHEMICALS | crate::tooltips::FLUIDS) != 0 && !id.ends_with("_tank") {
                assert!(tanks(id).is_some(), "{id}");
            }
        }
    }

    #[test]
    fn ingredients_tanks_add_up_in_the_result() {
        // A machine takes what it has tanks for and ignores the rest.
        let gas = crate::chem_items::with_saved_tank(Compound::new(), "mekanism:hydrogen", 5_000);
        let water = crate::fluid_tank_item::with_fluid(Compound::new(), "minecraft:water", 4_000, 32_000);
        let pump = crate::chem_machines::item_tanks("mekanism:electric_pump").unwrap();
        let pumped = merge_machine_tanks(Compound::new(), &[&gas, &water], &pump).unwrap();
        assert_eq!(crate::chem_items::saved_tank(&pumped), None, "no chemical tank: ignored");
        assert_eq!(crate::fluid_tank_item::saved_fluid(&pumped), Some(("minecraft:water".into(), 4_000)));
        let o = |n| ("mekanism:oxygen".to_owned(), n);
        assert_eq!(one_tank(&[], 100), Some(None));
        assert_eq!(one_tank(&[o(40), o(60)], 100), Some(Some(o(100))));
        assert_eq!(one_tank(&[o(40), o(61)], 100), None, "too much for the result");
        assert_eq!(one_tank(&[o(4), ("mekanism:hydrogen".into(), 6)], 100), None, "one tank holds one kind");
    }

    #[test]
    fn tier_up_crafting_moves_slot_items_into_the_result() {
        use crate::installers::{roles, Role};
        let machine = "mekanism:enrichment_chamber";
        let factory = "mekanism:basic_enriching_factory";
        let m = roles(machine).unwrap();
        let f = roles(factory).unwrap();
        let at = |r: &[Role], role: Role| r.iter().position(|x| *x == role).unwrap() as u32;
        let held = vec![(machine.to_owned(), vec![(at(&m, Role::Input), item("minecraft:iron_ore", 40)), (at(&m, Role::Energy), item("mekanism:energy_tablet", 1)), (at(&m, Role::Upgrade), item("mekanism:upgrade_speed", 3))])];
        let placed = place_items(factory, &held, |_| 64).unwrap();
        let roles_of: Vec<Role> = placed.iter().map(|(s, _)| f[*s as usize]).collect();
        assert_eq!(placed.len(), 3);
        assert!(roles_of.contains(&Role::Input) && roles_of.contains(&Role::Energy) && roles_of.contains(&Role::Upgrade));
        let input = placed.iter().find(|(s, _)| f[*s as usize] == Role::Input).unwrap();
        assert_eq!(input.0, at(&f, Role::Input), "the first input slot");
        assert_eq!(input.1.get(&"count".into()), Some(&Tag::Int(40)));
        // Two machines' inputs stack in one slot, then spill into the next input.
        let two = vec![(machine.to_owned(), vec![(at(&m, Role::Input), item("minecraft:iron_ore", 40))]), (machine.to_owned(), vec![(at(&m, Role::Input), item("minecraft:iron_ore", 40))])];
        let placed = place_items(factory, &two, |_| 64).unwrap();
        let counts: Vec<_> = placed.iter().map(|(_, c)| c.get(&"count".into()).cloned()).collect();
        assert_eq!(counts, [Some(Tag::Int(64)), Some(Tag::Int(16))]);
        // An output slot takes nothing back (`OUTPUT_SLOT_CREATOR` is internal only).
        let out = vec![(machine.to_owned(), vec![(at(&m, Role::Output), item("mekanism:iron_dust", 2))])];
        assert_eq!(place_items(factory, &out, |_| 64), None);
    }

    #[test]
    fn tiers_of_one_block_keep_their_slots() {
        let held = vec![("mekanism:basic_energy_cube".to_owned(), vec![(1, item("mekanism:energy_tablet", 1))])];
        assert_eq!(place_items("mekanism:advanced_energy_cube", &held, |_| 1), Some(vec![(1, item("mekanism:energy_tablet", 1))]));
        assert_eq!(place_items("mekanism:basic_fluid_tank", &held, |_| 1), None, "another kind of block takes nothing");
        assert_eq!(family("mekanism:ultimate_chemical_tank"), "chemical_tank");
    }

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
    fn paxels_keep_the_tools_share_of_durability() {
        // Undamaged tools (the stick has no durability): the paxel is new.
        assert_eq!(paxel_damage(1000, &[(250, 0), (250, 0), (250, 0), (0, 0)]), Some(None));
        // Half the tools' durability left: half the paxel's.
        assert_eq!(paxel_damage(1000, &[(250, 125), (250, 125), (250, 125)]), Some(Some(500)));
        assert_eq!(paxel_damage(1000, &[(250, 250), (250, 0), (500, 0)]), Some(Some(250)));
        // So worn that not one point is left: no paxel.
        assert_eq!(paxel_damage(10, &[(1000, 999), (1000, 1000)]), None);
        // A result without durability is left alone.
        assert_eq!(paxel_damage(0, &[(250, 125)]), Some(None));
    }

    #[test]
    fn bins_take_what_fits_and_the_creative_bin_nothing() {
        assert_eq!(bin_room(Some(4096), 0, 3), 3);
        assert_eq!(bin_room(Some(4096), 4095, 3), 1);
        assert_eq!(bin_room(Some(4096), 4096, 3), 0);
        assert_eq!(bin_room(None, 5, 3), 0);
    }

    #[test]
    fn the_data_kinds_read_shaped_files_and_stay_apart() {
        let json = r#"{"key":{"A":"a:x"},"pattern":["A"],"result":{"id":"a:r"}}"#;
        let data = parse_mode(json, Mode::MekData).unwrap();
        let paxel = parse_mode(json, Mode::Paxel).unwrap();
        assert_eq!((data.mode, paxel.mode), (Mode::MekData, Mode::Paxel));
        assert_ne!(data, paxel);
        assert_eq!(parse(json).unwrap().mode, Mode::Plain);
    }

    /// Every converted recipe of the mod's crafting kinds reads: one that doesn't would stop
    /// the world's load. The converter keeps Mekanism's types for them (tools/convert.py).
    #[test]
    fn every_converted_recipe_of_the_own_kinds_reads() {
        let mut seen: HashMap<String, usize> = HashMap::new();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let mut dirs = vec![root];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "json") || !path.to_string_lossy().contains("/recipe/") {
                    continue;
                }
                let json = std::fs::read_to_string(&path).unwrap();
                let v: Value = serde_json::from_str(&json).unwrap();
                let kind = v["type"].as_str().unwrap_or_default().to_owned();
                let mode = match kind.as_str() {
                    KIND => Mode::Plain,
                    MEK_DATA => Mode::MekData,
                    PAXEL => Mode::Paxel,
                    BIN_INSERT | BIN_EXTRACT | CLEAR_CONFIGURATION => {
                        *seen.entry(kind).or_default() += 1;
                        continue;
                    }
                    _ => continue,
                };
                if let Err(e) = parse_mode(&json, mode) {
                    panic!("{}: {e}", path.display());
                }
                *seen.entry(kind).or_default() += 1;
            }
        }
        for kind in [KIND, MEK_DATA, PAXEL, BIN_INSERT, BIN_EXTRACT, CLEAR_CONFIGURATION] {
            assert!(seen.get(kind).is_some_and(|n| *n > 0), "no {kind} recipe converted: {seen:?}");
        }
        // Mekanism's tier upgrades and factories, and a paxel per material.
        assert!(seen[MEK_DATA] > 50 && seen[PAXEL] >= 10, "{seen:?}");
    }

    #[test]
    fn trim_drops_empty_borders() {
        let rows: Vec<Vec<char>> = ["   ", " A ", "   "].iter().map(|r| r.chars().collect()).collect();
        assert_eq!(trim(&rows), vec![vec!['A']]);
    }
}
