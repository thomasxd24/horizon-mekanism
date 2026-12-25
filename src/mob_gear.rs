//! Mobs spawning with Mekanism Tools gear (`MobEquipmentHelper.onLivingSpecialSpawn`, on
//! NeoForge's `FinalizeSpawnEvent`): zombies (not drowned or zombified piglins), skeletons (not
//! wither skeletons) and piglins may get armour of one of the six materials (piglins: refined
//! glowstone only), and zombies a sword, spear or shovel. The chances are `ToolsConfig`'s,
//! as settings. Like Mekanism's listener this runs before the mob's own finalization, which then
//! fills only the slots left empty for armour (and may replace a zombie's weapon, as vanilla's
//! does in Mekanism too).
//!
//! The `finalize_spawn` hook is replayed and must be a pure function of its inputs, so the rolls
//! come from a seed made of the spawn's dimension, game time, kind, position and difficulty rather
//! than the level's random: as random to whoever plays. The hook's read-only host can't enchant an
//! item either, so a piece that is to be enchanted carries the cost in its custom data until the
//! mob joins the level in the same tick, where [`joined`] enchants it, over what vanilla's own
//! finalization may have put on it (`ItemEnchantments.Mutable.upgrade`: the higher level stays,
//! whichever comes first).

use mod_api::{Compound, Difficulty, EntityJoinLevelEvent, EquipmentSlot, FinalizeSpawnEvent, Host, Identifier, ItemResource, ItemStack, Registrar, ServerHost, SettingSpec, Tag};
use std::hash::{Hash, Hasher};
use std::sync::RwLock;

/// One material's `ArmorSpawnChanceConfig`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chances {
    can_spawn_weapon: bool,
    sharp_weapon_weight: f32,
    sword_chance: f32,
    /// Boots, leggings, chestplate, helmet.
    pieces: [f32; 4],
    multiple_piece_chance: f32,
    multiple_piece_chance_hard: f32,
    /// Both times the special multiplier.
    weapon_enchantment_chance: f32,
    armor_enchantment_chance: f32,
}

/// `ToolsConfig`: the chance of armour, times the special multiplier, a zombie's of a weapon, and
/// each material's chances, in [`MATERIALS`]' order.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Config {
    armor: f32,
    weapon: f32,
    weapon_hard: f32,
    materials: [Chances; 6],
}

const DEFAULTS: Config = Config {
    armor: 0.1,
    weapon: 0.01,
    weapon_hard: 0.05,
    materials: [Chances {
        can_spawn_weapon: true,
        sharp_weapon_weight: 0.33,
        sword_chance: 0.5,
        pieces: [1.0; 4],
        multiple_piece_chance: 0.25,
        multiple_piece_chance_hard: 0.1,
        weapon_enchantment_chance: 0.25,
        armor_enchantment_chance: 0.5,
    }; 6],
};
static CONFIG: RwLock<Config> = RwLock::new(DEFAULTS);

/// A material's chances besides `canSpawnWeapon`: key, label, where it is kept.
type Chance = (&'static str, &'static str, fn(&mut Chances) -> &mut f32);
const CHANCES: [Chance; 10] = [
    ("sharp_weapon_weight", "sword or spear instead of a shovel", |c| &mut c.sharp_weapon_weight),
    ("sword_chance", "sword instead of a spear", |c| &mut c.sword_chance),
    ("helmet_chance", "helmet", |c| &mut c.pieces[3]),
    ("chestplate_chance", "chestplate", |c| &mut c.pieces[2]),
    ("leggings_chance", "leggings", |c| &mut c.pieces[1]),
    ("boots_chance", "boots", |c| &mut c.pieces[0]),
    ("multiple_piece_chance", "stop after a piece", |c| &mut c.multiple_piece_chance),
    ("multiple_piece_chance_hard", "stop after a piece on hard", |c| &mut c.multiple_piece_chance_hard),
    ("weapon_enchantment_chance", "enchanted weapon", |c| &mut c.weapon_enchantment_chance),
    ("armor_enchantment_chance", "enchanted armor", |c| &mut c.armor_enchantment_chance),
];
const GENERAL: [(&str, &str); 3] =
    [("mob_gear_armor", "Mobs with Mekanism armor: chance (server)"), ("mob_gear_weapon", "Zombies with Mekanism weapons: chance (server)"), ("mob_gear_weapon_hard", "Zombies with Mekanism weapons on hard: chance (server)")];

/// The values from settings' stored texts, a missing or unreadable one its default.
fn parse(read: impl Fn(&str) -> Option<String>) -> Config {
    let number = |key: &str, into: &mut f32| {
        if let Some(v) = read(key).and_then(|t| t.trim().parse::<f32>().ok()).filter(|v| v.is_finite()) {
            *into = v.clamp(0.0, 1.0);
        }
    };
    let mut config = DEFAULTS;
    number(GENERAL[0].0, &mut config.armor);
    number(GENERAL[1].0, &mut config.weapon);
    number(GENERAL[2].0, &mut config.weapon_hard);
    for (material, chances) in MATERIALS.iter().zip(&mut config.materials) {
        chances.can_spawn_weapon = crate::settings::parse(read(&format!("mob_gear_{material}_can_spawn_weapon")).as_deref(), true);
        for (key, _, place) in CHANCES {
            number(&format!("mob_gear_{material}_{key}"), place(chances));
        }
    }
    config
}

fn specs() -> Vec<SettingSpec> {
    let chance = |key: String, label: String, default: f32| SettingSpec::range(key, label, 0.0, 1.0, 0.01, (f64::from(default) * 100.0).round() / 100.0);
    let mut out = Vec::new();
    for ((key, label), default) in GENERAL.into_iter().zip([DEFAULTS.armor, DEFAULTS.weapon, DEFAULTS.weapon_hard]) {
        out.push(chance(key.to_owned(), label.to_owned(), default));
    }
    for (material, mut chances) in MATERIALS.into_iter().zip(DEFAULTS.materials) {
        let name = material.replace('_', " ");
        out.push(SettingSpec::toggle(format!("mob_gear_{material}_can_spawn_weapon"), format!("Mobs with {name}: weapons (server)"), true));
        for (key, label, place) in CHANCES {
            out.push(chance(format!("mob_gear_{material}_{key}"), format!("Mobs with {name}: chance of {label} (server)").replace("chance of stop", "chance to stop"), *place(&mut chances)));
        }
    }
    out
}

pub fn register(r: &mut dyn Registrar) {
    for spec in specs() {
        let _ = r.register_setting(spec);
    }
}

/// Reads the settings where the world runs (called by [`crate::server_config::refresh`]).
pub fn refresh(host: &dyn Host) {
    *CONFIG.write().unwrap() = parse(|key| host.setting(crate::MOD_ID, key));
}

/// The custom data a piece carries from [`finalize_spawn`] to [`joined`]: its enchanting cost.
const ENCHANT_COST: &str = "mekanismtools_enchant_cost";
/// The tag vanilla's `mob_spawn_equipment` provider draws from.
const ENCHANTMENTS: &str = "minecraft:on_mob_spawn_equipment";
const SLOTS: [EquipmentSlot; 5] = [EquipmentSlot::MainHand, EquipmentSlot::Feet, EquipmentSlot::Legs, EquipmentSlot::Chest, EquipmentSlot::Head];

/// `getGearType`: 0 refined glowstone, 1 lapis lazuli, 2 refined obsidian, 3 steel, 4 bronze,
/// 5 osmium.
pub const MATERIALS: [&str; 6] = ["refined_glowstone", "lapis_lazuli", "refined_obsidian", "steel", "bronze", "osmium"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zombie,
    Skeleton,
    Piglin,
}

/// `isZombie`, `isSkeleton`, `instanceof Piglin`.
pub fn kind_of(id: &str) -> Option<Kind> {
    match id {
        "minecraft:zombie" | "minecraft:husk" | "minecraft:zombie_villager" => Some(Kind::Zombie),
        "minecraft:skeleton" | "minecraft:stray" | "minecraft:bogged" | "minecraft:parched" => Some(Kind::Skeleton),
        // The baby archers are `ArmorSpawnable`.
        baby if crate::baby_mobs::is_archer(baby) => Some(Kind::Skeleton),
        "minecraft:piglin" => Some(Kind::Piglin),
        _ => None,
    }
}

/// A small generator with `RandomSource.nextFloat`'s and `nextInt`'s shapes.
pub struct Rolls(u64);

impl Rolls {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn float(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn int(&mut self, bound: u32) -> u32 {
        (self.next() % u64::from(bound)) as u32
    }
}

/// What a mob gets: `(slot, material, item path)` in the order Mekanism sets them.
fn roll(config: &Config, kind: Kind, hard: bool, special_multiplier: f32, rolls: &mut Rolls) -> Vec<(EquipmentSlot, usize, String)> {
    let mut out = Vec::new();
    let pick = |rolls: &mut Rolls| if kind == Kind::Piglin { 0 } else { rolls.int(6) as usize };
    let mut material = None;
    if rolls.float() < config.armor * special_multiplier {
        let m = pick(rolls);
        material = Some(m);
        let chances = &config.materials[m];
        let stop = if hard { chances.multiple_piece_chance_hard } else { chances.multiple_piece_chance };
        for (i, (slot, piece)) in [(EquipmentSlot::Feet, "boots"), (EquipmentSlot::Legs, "leggings"), (EquipmentSlot::Chest, "chestplate"), (EquipmentSlot::Head, "helmet")].into_iter().enumerate() {
            if rolls.float() < chances.pieces[i] {
                out.push((slot, m, format!("{}_{piece}", MATERIALS[m])));
                if slot != EquipmentSlot::Head && rolls.float() < stop {
                    break;
                }
            }
        }
    }
    if kind == Kind::Zombie && rolls.float() < if hard { config.weapon_hard } else { config.weapon } {
        let m = material.unwrap_or_else(|| pick(rolls));
        let chances = &config.materials[m];
        if chances.can_spawn_weapon {
            let weapon = if rolls.float() < chances.sharp_weapon_weight {
                if rolls.float() < chances.sword_chance { "sword" } else { "spear" }
            } else {
                "shovel"
            };
            out.push((EquipmentSlot::MainHand, m, format!("{}_{weapon}", MATERIALS[m])));
        }
    }
    out
}

/// `setStackIfEmpty`'s roll: the cost to enchant the piece with, by vanilla's
/// `mob_spawn_equipment` provider (5, and up to 17 more by the special multiplier).
fn enchant_cost(chances: &Chances, slot: EquipmentSlot, special_multiplier: f32, rolls: &mut Rolls) -> Option<i32> {
    let chance = if slot == EquipmentSlot::MainHand { chances.weapon_enchantment_chance } else { chances.armor_enchantment_chance };
    (rolls.float() < chance * special_multiplier).then(|| 5 + rolls.int((special_multiplier * 17.0) as u32 + 1) as i32)
}

fn marked(cost: i32) -> Compound {
    let mut data = Compound::new();
    data.insert(ENCHANT_COST.into(), Tag::Int(cost));
    let mut components = Compound::new();
    components.insert("minecraft:custom_data".into(), Tag::Compound(data));
    components
}

/// The cost [`marked`] left in a stack's components.
fn cost_of(components: &Compound) -> Option<i32> {
    match components.get(&"minecraft:custom_data".into()) {
        Some(Tag::Compound(data)) => match data.get(&ENCHANT_COST.into()) {
            Some(Tag::Int(cost)) => Some(*cost),
            _ => None,
        },
        _ => None,
    }
}

/// The `entity_join_level` listener: enchants the pieces [`finalize_spawn`] marked
/// (`EnchantmentHelper.enchantItemFromProvider`) and takes the mark off.
pub fn joined(host: &mut dyn ServerHost, event: &EntityJoinLevelEvent<'_>) {
    if kind_of(event.kind).is_none() {
        return;
    }
    let (Some(level), Some(living)) = (host.level(event.dimension), host.entity(event.entity).and_then(|e| host.living(e))) else { return };
    let Ok(tag) = Identifier::parse(ENCHANTMENTS) else { return };
    for slot in SLOTS {
        let Some(stack) = living.equipment(&*host, slot) else { continue };
        let Some(cost) = stack.components().and_then(|c| cost_of(c.as_nbt())) else { continue };
        let plain = ItemStack::of(stack.item());
        let drawn = ItemResource::of(&plain).enchant_randomly(host, level, cost, &tag).ok().flatten().and_then(|r| r.to_stack(1));
        let components = |s: &ItemStack| s.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
        let done = finished(components(&stack), drawn.map(|s| components(&s)).unwrap_or_default());
        let mut out = plain;
        let _ = out.set_components(done);
        let _ = living.set_equipment(host, slot, Some(out));
    }
}

/// A piece's components without its mark and with the enchantments of `drawn` put over its own.
fn finished(mut components: Compound, drawn: Compound) -> Compound {
    let mark = "minecraft:custom_data".into();
    if let Some(Tag::Compound(data)) = components.get_mut(&mark) {
        data.remove(&ENCHANT_COST.into());
        if data.is_empty() {
            components.remove(&mark);
        }
    }
    if let Some(Tag::Compound(new)) = drawn.get(&"minecraft:enchantments".into()) {
        let mut all = match components.remove(&"minecraft:enchantments".into()) {
            Some(Tag::Compound(own)) => own,
            _ => Compound::new(),
        };
        for (id, level) in new.iter() {
            if let Tag::Int(level) = level {
                let own = if let Some(Tag::Int(own)) = all.get(id) { *own } else { 0 };
                all.insert(id.clone(), Tag::Int(own.max(*level)));
            }
        }
        components.insert("minecraft:enchantments".into(), Tag::Compound(all));
    }
    components
}

fn seed(host: &dyn Host, event: &FinalizeSpawnEvent<'_>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    host.level(event.dimension).and_then(|l| l.game_time(host)).hash(&mut h);
    event.dimension.hash(&mut h);
    event.kind.hash(&mut h);
    for c in event.pos {
        c.to_bits().hash(&mut h);
    }
    event.difficulty.base.hash(&mut h);
    event.difficulty.effective.to_bits().hash(&mut h);
    h.finish()
}

/// The `finalize_spawn` listener.
pub fn finalize_spawn(host: &dyn Host, event: &mut FinalizeSpawnEvent<'_>) {
    let Some(kind) = kind_of(event.kind) else { return };
    let difficulty: Difficulty = *event.difficulty;
    let hard = difficulty.base >= 3;
    let mut rolls = Rolls::new(seed(host, event));
    let config = *CONFIG.read().unwrap();
    for (slot, material, path) in roll(&config, kind, hard, difficulty.special_multiplier(), &mut rolls) {
        // `setStackIfEmpty`.
        if !matches!(event.mob.equipment(host, slot), Ok(None)) {
            continue;
        }
        let Some(key) = Identifier::parse(&format!("mekanismtools:{path}")).ok().and_then(|id| host.item_key(&id)) else { continue };
        let mut stack = ItemStack::of(key);
        if let Some(cost) = enchant_cost(&config.materials[material], slot, difficulty.special_multiplier(), &mut rolls) {
            let _ = stack.set_components(marked(cost));
        }
        let _ = event.edits.set_equipment(event.mob, slot, Some(stack));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enchanting_follows_the_special_multiplier() {
        let mut rolls = Rolls::new(7);
        assert!((0..500).all(|_| enchant_cost(&DEFAULTS.materials[0], EquipmentSlot::Head, 0.0, &mut rolls).is_none()));
        let costs: Vec<i32> = (0..4_000).filter_map(|_| enchant_cost(&DEFAULTS.materials[0], EquipmentSlot::Head, 1.0, &mut rolls)).collect();
        assert!((1_800..2_200).contains(&costs.len()), "{}", costs.len());
        assert_eq!((costs.iter().min(), costs.iter().max()), (Some(&5), Some(&22)));
        let weapons = (0..4_000).filter(|_| enchant_cost(&DEFAULTS.materials[0], EquipmentSlot::MainHand, 1.0, &mut rolls).is_some()).count();
        assert!((850..1_150).contains(&weapons), "{weapons}");
        assert_eq!(cost_of(&marked(12)), Some(12));
        assert_eq!(cost_of(&Compound::new()), None);
    }

    #[test]
    fn a_marked_piece_keeps_vanillas_enchantments() {
        let enchanted = |list: &[(&str, i32)]| {
            let mut c = Compound::new();
            c.insert("minecraft:enchantments".into(), Tag::Compound(list.iter().map(|(id, n)| ((*id).into(), Tag::Int(*n))).collect()));
            c
        };
        let mut worn = enchanted(&[("minecraft:protection", 2), ("minecraft:thorns", 1)]);
        worn.extend(marked(12));
        let drawn = enchanted(&[("minecraft:protection", 1), ("minecraft:thorns", 2), ("minecraft:unbreaking", 1)]);
        assert_eq!(finished(worn, drawn), enchanted(&[("minecraft:protection", 2), ("minecraft:thorns", 2), ("minecraft:unbreaking", 1)]));
        assert_eq!(finished(marked(12), Compound::new()), Compound::new());
    }

    #[test]
    fn settings_change_the_rolls() {
        assert_eq!(parse(|_| None), DEFAULTS);
        let specs = specs();
        assert_eq!(specs.len(), 3 + 6 * 11);
        assert!(specs.iter().all(|s| s.check().is_ok()));
        let config = parse(|key| match key {
            "mob_gear_armor" | "mob_gear_weapon" => Some("1".into()),
            "mob_gear_refined_glowstone_boots_chance" | "mob_gear_refined_glowstone_multiple_piece_chance" => Some("0".into()),
            key if key.ends_with("_can_spawn_weapon") => Some("false".into()),
            _ => None,
        });
        let got = roll(&config, Kind::Piglin, false, 1.0, &mut Rolls::new(3));
        assert_eq!(got.iter().map(|(_, _, item)| item.as_str()).collect::<Vec<_>>(), ["refined_glowstone_leggings", "refined_glowstone_chestplate", "refined_glowstone_helmet"]);
        assert!((0..200).all(|i| roll(&config, Kind::Zombie, false, 0.0, &mut Rolls::new(i)).is_empty()), "no weapons");
    }

    #[test]
    fn only_zombies_skeletons_and_piglins() {
        assert_eq!(kind_of("minecraft:husk"), Some(Kind::Zombie));
        assert_eq!(kind_of("minecraft:drowned"), None);
        assert_eq!(kind_of("minecraft:zombified_piglin"), None);
        assert_eq!(kind_of("minecraft:wither_skeleton"), None);
        assert_eq!(kind_of("minecraft:piglin_brute"), None);
        assert_eq!(kind_of("minecraft:bogged"), Some(Kind::Skeleton));
    }

    #[test]
    fn rates_follow_tools_config() {
        // Special multiplier 1 (hard, late): about 10% of mobs get armour, 5% of zombies a weapon.
        let (mut armoured, mut armed, mut full) = (0, 0, 0);
        let n = 100_000;
        for i in 0..n {
            let got = roll(&DEFAULTS, Kind::Zombie, true, 1.0, &mut Rolls::new(i));
            let pieces = got.iter().filter(|(s, ..)| *s != EquipmentSlot::MainHand).count();
            armoured += usize::from(pieces > 0);
            full += usize::from(pieces == 4);
            armed += usize::from(got.iter().any(|(s, ..)| *s == EquipmentSlot::MainHand));
        }
        let rate = |c: usize| c as f64 / n as f64;
        assert!((rate(armoured) - 0.1).abs() < 0.01, "{}", rate(armoured));
        assert!((rate(armed) - 0.05).abs() < 0.006, "{}", rate(armed));
        // Hard: a 10% stop after each of boots, leggings, chestplate: 0.9³ of the armoured.
        assert!((full as f64 / armoured as f64 - 0.729).abs() < 0.03);
        // No special multiplier (easy, early): never armour.
        assert!((0..1000).all(|i| roll(&DEFAULTS, Kind::Skeleton, false, 0.0, &mut Rolls::new(i)).is_empty()));
    }

    #[test]
    fn piglins_get_refined_glowstone_and_no_weapon() {
        for i in 0..20_000 {
            for (slot, _, item) in roll(&DEFAULTS, Kind::Piglin, false, 1.0, &mut Rolls::new(i)) {
                assert_ne!(slot, EquipmentSlot::MainHand);
                assert!(item.starts_with("refined_glowstone_"), "{item}");
            }
        }
    }
}
