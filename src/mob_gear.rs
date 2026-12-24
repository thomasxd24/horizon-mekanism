//! Mobs spawning with Mekanism Tools gear (`MobEquipmentHelper.onLivingSpecialSpawn`, on
//! NeoForge's `FinalizeSpawnEvent`): zombies (not drowned or zombified piglins), skeletons (not
//! wither skeletons) and piglins may get armour of one of the six materials (piglins: refined
//! glowstone only), and zombies a sword, spear or shovel. The chances are `ToolsConfig`'s
//! defaults. Like Mekanism's listener this runs before the mob's own finalization, which then
//! fills only the slots left empty for armour (and may replace a zombie's weapon, as vanilla's
//! does in Mekanism too).
//!
//! Adapted: the `finalize_spawn` hook is replayed and must be a pure function of its inputs, so
//! the rolls come from a seed made of the spawn's dimension, kind, position and difficulty
//! rather than the level's random; and Mekanism's chance to enchant a piece
//! (`EnchantmentHelper.enchantItemFromProvider`) is left out, since the hook's read-only host
//! can't enchant an item.

use mod_api::{Difficulty, EquipmentSlot, FinalizeSpawnEvent, Host, Identifier, ItemStack};
use std::hash::{Hash, Hasher};

/// `ToolsConfig.mobArmorSpawnRate.general`: the chance of armour, times the special multiplier.
pub const ARMOR_CHANCE: f32 = 0.1;
/// `mobArmorSpawnRate.weapon` and `weaponHard`.
pub const WEAPON_CHANCE: f32 = 0.01;
pub const WEAPON_CHANCE_HARD: f32 = 0.05;
/// `ArmorSpawnChanceConfig`'s defaults, the same for every material.
pub const SHARP_WEAPON_WEIGHT: f32 = 0.33;
pub const SWORD_CHANCE: f32 = 0.5;
pub const PIECE_CHANCE: f32 = 1.0;
pub const MULTIPLE_PIECE_CHANCE: f32 = 0.25;
pub const MULTIPLE_PIECE_CHANCE_HARD: f32 = 0.1;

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

/// What a mob gets: `(slot, item path)` in the order Mekanism sets them.
pub fn roll(kind: Kind, hard: bool, special_multiplier: f32, rolls: &mut Rolls) -> Vec<(EquipmentSlot, String)> {
    let mut out = Vec::new();
    let pick = |rolls: &mut Rolls| if kind == Kind::Piglin { 0 } else { rolls.int(6) as usize };
    let mut material = None;
    if rolls.float() < ARMOR_CHANCE * special_multiplier {
        let m = MATERIALS[pick(rolls)];
        material = Some(m);
        let stop = if hard { MULTIPLE_PIECE_CHANCE_HARD } else { MULTIPLE_PIECE_CHANCE };
        for (slot, piece) in [(EquipmentSlot::Feet, "boots"), (EquipmentSlot::Legs, "leggings"), (EquipmentSlot::Chest, "chestplate"), (EquipmentSlot::Head, "helmet")] {
            if rolls.float() < PIECE_CHANCE {
                out.push((slot, format!("{m}_{piece}")));
                if slot != EquipmentSlot::Head && rolls.float() < stop {
                    break;
                }
            }
        }
    }
    if kind == Kind::Zombie && rolls.float() < if hard { WEAPON_CHANCE_HARD } else { WEAPON_CHANCE } {
        let m = material.unwrap_or_else(|| MATERIALS[pick(rolls)]);
        let weapon = if rolls.float() < SHARP_WEAPON_WEIGHT {
            if rolls.float() < SWORD_CHANCE { "sword" } else { "spear" }
        } else {
            "shovel"
        };
        out.push((EquipmentSlot::MainHand, format!("{m}_{weapon}")));
    }
    out
}

fn seed(event: &FinalizeSpawnEvent<'_>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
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
    let mut rolls = Rolls::new(seed(event));
    for (slot, path) in roll(kind, hard, difficulty.special_multiplier(), &mut rolls) {
        // `setStackIfEmpty`.
        if !matches!(event.mob.equipment(host, slot), Ok(None)) {
            continue;
        }
        let Some(key) = Identifier::parse(&format!("mekanismtools:{path}")).ok().and_then(|id| host.item_key(&id)) else { continue };
        let _ = event.edits.set_equipment(event.mob, slot, Some(ItemStack::of(key)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let got = roll(Kind::Zombie, true, 1.0, &mut Rolls::new(i));
            let pieces = got.iter().filter(|(s, _)| *s != EquipmentSlot::MainHand).count();
            armoured += usize::from(pieces > 0);
            full += usize::from(pieces == 4);
            armed += usize::from(got.iter().any(|(s, _)| *s == EquipmentSlot::MainHand));
        }
        let rate = |c: usize| c as f64 / n as f64;
        assert!((rate(armoured) - 0.1).abs() < 0.01, "{}", rate(armoured));
        assert!((rate(armed) - 0.05).abs() < 0.006, "{}", rate(armed));
        // Hard: a 10% stop after each of boots, leggings, chestplate: 0.9³ of the armoured.
        assert!((full as f64 / armoured as f64 - 0.729).abs() < 0.03);
        // No special multiplier (easy, early): never armour.
        assert!((0..1000).all(|i| roll(Kind::Skeleton, false, 0.0, &mut Rolls::new(i)).is_empty()));
    }

    #[test]
    fn piglins_get_refined_glowstone_and_no_weapon() {
        for i in 0..20_000 {
            for (slot, item) in roll(Kind::Piglin, false, 1.0, &mut Rolls::new(i)) {
                assert_ne!(slot, EquipmentSlot::MainHand);
                assert!(item.starts_with("refined_glowstone_"), "{item}");
            }
        }
    }
}
