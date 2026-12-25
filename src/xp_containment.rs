//! Experience of recipe machines (`RecipeCacheLookupMonitor`'s used recipes and
//! `GuiXpContainmentTab`): every Mekanism and smelting recipe names an `experience`; a machine
//! with an experience containment upgrade counts the recipes it finishes, and gives their
//! experience to the player who presses the tab, or drops it when it's broken or the upgrade
//! comes out. Without the upgrade nothing is kept, except how much of the last recipe is still in
//! the output, which counts once an upgrade is installed.

use std::collections::{BTreeMap, HashMap};
use std::sync::RwLock;

use mod_api::{Compound, ServerHost, Tag};

pub const UPGRADE: &str = "mekanism:xp_containment";
/// The saved compound that holds it all.
pub const KEY: &str = "xp_containment";
/// The menu button that collects (`GuiInteraction.COLLECT_XP`).
pub const COLLECT: i32 = 9_985;

/// Each recipe's experience, by its id (`MekanismRecipe.experience`, `SmeltingRecipe.experience`).
static EXPERIENCE: RwLock<Option<HashMap<String, f32>>> = RwLock::new(None);

/// Notes a loaded recipe's experience.
pub fn learn(id: &str, json: &mod_api::serde_json::Value) {
    let xp = json["experience"].as_f64().unwrap_or(0.0) as f32;
    EXPERIENCE.write().unwrap().get_or_insert_default().insert(id.to_owned(), xp);
}

fn experience_of(id: &str) -> f32 {
    EXPERIENCE.read().unwrap().as_ref().and_then(|m| m.get(id).copied()).unwrap_or(0.0)
}

/// Whether block `id` (a path or full id) counts recipes: the recipe machines that take the
/// upgrade. The tractor beam and the digital miner keep the experience of blocks themselves.
pub fn counts(id: &str) -> bool {
    let path = id.rsplit(':').next().unwrap_or(id);
    !matches!(path, "laser_tractor_beam" | "digital_miner") && crate::machines::supports_upgrade(path, UPGRADE)
}

/// The recipe a process made last (`lastRecipeUsed`, `lastRecipeCraftedAmount`) and how many
/// items its outputs held then: fewer now means some were taken (`outputDecreased`).
#[derive(Clone, Debug, Default, PartialEq)]
struct Last {
    recipe: String,
    amount: i32,
    held: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Store {
    /// `recipesUsed`.
    used: BTreeMap<String, i32>,
    last: BTreeMap<usize, Last>,
    /// `hadContainment`.
    had: bool,
    /// Where the machine is: its removal names no dimension.
    dimension: String,
}

fn int(c: &Compound, key: &str) -> i32 {
    match c.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        Some(Tag::Byte(v)) => i32::from(*v),
        _ => 0,
    }
}

fn text(c: &Compound, key: &str) -> String {
    match c.get(&key.into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    }
}

impl Store {
    pub fn read(nbt: &Compound) -> Self {
        let Some(Tag::Compound(c)) = nbt.get(&KEY.into()) else { return Self::default() };
        let mut out = Self { had: int(c, "had") != 0, dimension: text(c, "dimension"), ..Self::default() };
        if let Some(Tag::Compound(used)) = c.get(&"used".into()) {
            for (id, n) in used.iter() {
                if let Tag::Int(n) = n {
                    out.used.insert(id.to_string_lossy(), *n);
                }
            }
        }
        if let Some(Tag::Compound(last)) = c.get(&"last".into()) {
            for (p, l) in last.iter() {
                if let (Ok(p), Tag::Compound(l)) = (p.to_string_lossy().parse(), l) {
                    out.last.insert(p, Last { recipe: text(l, "recipe"), amount: int(l, "amount"), held: int(l, "held") });
                }
            }
        }
        out
    }

    /// How often recipe `id` counts (for the game test).
    pub fn count(&self, id: &str) -> i32 {
        self.used.get(id).copied().unwrap_or(0)
    }

    fn write(&self, nbt: &mut Compound) {
        if *self == Self::default() {
            nbt.remove(&KEY.into());
            return;
        }
        let mut c = Compound::new();
        let mut used = Compound::new();
        for (id, n) in &self.used {
            used.insert(id.as_str().into(), Tag::Int(*n));
        }
        let mut last = Compound::new();
        for (p, l) in &self.last {
            let mut one = Compound::new();
            one.insert("recipe".into(), Tag::String(l.recipe.as_str().into()));
            one.insert("amount".into(), Tag::Int(l.amount));
            one.insert("held".into(), Tag::Int(l.held));
            last.insert(p.to_string().as_str().into(), Tag::Compound(one));
        }
        c.insert("used".into(), Tag::Compound(used));
        c.insert("last".into(), Tag::Compound(last));
        c.insert("had".into(), Tag::Byte(i8::from(self.had)));
        c.insert("dimension".into(), Tag::String(self.dimension.as_str().into()));
        nbt.insert(KEY.into(), Tag::Compound(c));
    }

    /// `onRecipeUsed`-side of `CachedRecipe.finishProcessing`: `n` operations of `recipe` by
    /// process `p`. `outputs` is what its item outputs hold (before, after), `None` for a machine
    /// that makes no items (`hasItemOutput`).
    fn made(&mut self, recipe: &str, n: i32, p: usize, outputs: Option<(i32, i32)>) {
        if self.had {
            let total = self.used.entry(recipe.to_owned()).or_default();
            *total = total.saturating_add(n);
        }
        let Some((before, after)) = outputs else { return };
        let last = self.last.entry(p).or_default();
        if last.recipe == recipe && before >= last.held {
            last.amount = last.amount.saturating_add(n);
        } else {
            *last = Last { recipe: recipe.to_owned(), amount: n, held: 0 };
        }
        last.held = after;
    }

    /// `xpContainmentChanged`: the recipes whose experience drops now (the upgrade came out).
    fn changed(&mut self, has: bool) -> BTreeMap<String, i32> {
        if has == self.had {
            return BTreeMap::new();
        }
        let lost = std::mem::take(&mut self.used);
        if has {
            for l in self.last.values().filter(|l| l.amount > 0) {
                *self.used.entry(l.recipe.clone()).or_default() += l.amount;
            }
        }
        self.last.clear();
        self.had = has;
        if has { BTreeMap::new() } else { lost }
    }
}

/// `AbstractFurnaceBlockEntity.createExperience`: the points of `n` crafts worth `each`, the
/// fraction left being the chance of one more (`roll` in 0..1).
fn points(n: i32, each: f32, roll: f64) -> i64 {
    let total = n as f32 * each;
    let whole = total.floor();
    let rest = total - whole;
    whole as i64 + i64::from(rest != 0.0 && roll < f64::from(rest))
}

fn worth(used: &BTreeMap<String, i32>) -> i64 {
    used.iter().map(|(id, n)| points(*n, experience_of(id), crate::machines::roll())).sum()
}

/// Every tick, after the upgrades': follows the containment upgrade going in or out.
pub fn tick(host: &mut dyn ServerHost, pos: [i32; 3], nbt: &mut Compound, has: bool) {
    let mut store = Store::read(nbt);
    if store.had == has {
        return;
    }
    let lost = store.changed(has);
    store.dimension = if has { host.dimension().to_owned() } else { String::new() };
    crate::laser::drop_experience_in(host.dimension(), pos, worth(&lost));
    store.write(nbt);
}

/// Counts `n` finished operations of recipe `id` by process `p` ([`Store::made`]).
pub fn made(nbt: &mut Compound, id: &str, n: i32, p: usize, outputs: Option<(i32, i32)>) {
    let mut store = Store::read(nbt);
    store.made(id, n, p, outputs);
    store.write(nbt);
}

/// How many items these slots hold together.
pub fn held(items: &[Option<mod_api::ItemStack>], slots: impl IntoIterator<Item = usize>) -> i32 {
    slots.into_iter().filter_map(|i| items.get(i)?.as_ref()).map(|s| s.count() as i32).sum()
}

/// `awardUsedRecipesAndPopExperience`: the tab's press. The experience goes straight to the
/// player (Mekanism's orbs appear at their feet) and the recipes into their book. True when the
/// block changed.
pub fn collect(host: &mut dyn ServerHost, nbt: &mut Compound, player: u128) -> bool {
    let mut store = Store::read(nbt);
    if !store.had || store.used.is_empty() {
        return false;
    }
    let Some(player) = host.player(player) else { return false };
    let xp = worth(&store.used);
    if xp > 0 && !player.give_experience_points(host, xp.min(i64::from(i32::MAX)) as u32) {
        return false;
    }
    let ids: Vec<&str> = store.used.keys().map(String::as_str).collect();
    let _ = player.award_recipes(host, &ids);
    store.used.clear();
    store.write(nbt);
    true
}

/// Keeps the experience of what is made from now on, as a Robit always does.
pub fn contain(nbt: &mut Compound) {
    let mut store = Store::read(nbt);
    if !store.had {
        let _ = store.changed(true);
        store.write(nbt);
    }
}

/// `popExperience`: drops what `nbt` contained at `pos`.
pub fn spill(nbt: &Compound, dimension: &str, pos: [i32; 3]) {
    crate::laser::drop_experience_in(dimension, pos, worth(&Store::read(nbt).used));
}

/// `preRemoveSideEffects`: a removed machine drops what it contained.
pub fn pre_remove(nbt: &Compound, pos: [i32; 3]) {
    let store = Store::read(nbt);
    if store.had {
        crate::laser::drop_experience_in(&store.dimension, pos, worth(&store.used));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_round_as_a_furnace_does() {
        assert_eq!(points(10, 0.7, 0.99), 7);
        assert_eq!(points(1, 0.7, 0.69), 1);
        assert_eq!(points(1, 0.7, 0.71), 0);
        assert_eq!(points(5, 0.0, 0.0), 0);
    }

    #[test]
    fn a_containment_counts_and_drops_when_it_goes() {
        let mut s = Store::default();
        s.made("a", 1, 0, Some((0, 1)));
        assert!(s.used.is_empty(), "nothing is contained without the upgrade");
        s.made("a", 1, 0, Some((1, 2)));
        // The upgrade goes in: what the output still holds counts.
        assert!(s.changed(true).is_empty());
        assert_eq!(s.used.get("a"), Some(&2));
        s.made("b", 3, 0, None);
        let mut nbt = Compound::new();
        s.write(&mut nbt);
        assert_eq!(Store::read(&nbt), s);
        let lost = s.changed(false);
        assert_eq!((lost.get("a"), lost.get("b")), (Some(&2), Some(&3)));
        assert!(s.used.is_empty());
    }

    #[test]
    fn taking_the_output_forgets_the_last_recipe() {
        let mut s = Store::default();
        s.made("a", 1, 0, Some((0, 1)));
        s.made("a", 1, 0, Some((0, 1)));
        s.changed(true);
        assert_eq!(s.used.get("a"), Some(&1));
    }

    #[test]
    fn only_recipe_machines_count() {
        for id in ["energized_smelter", "basic_smelting_factory", "mekanism:chemical_washer", "solar_neutron_activator"] {
            assert!(counts(id), "{id}");
        }
        for id in ["digital_miner", "laser_tractor_beam", "electric_pump"] {
            assert!(!counts(id), "{id}");
        }
    }
}
