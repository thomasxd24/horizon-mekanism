//! Additions' baby mobs (`EntityBabyCreeper` and its six siblings, `AdditionsEntityTypes`,
//! `BabyEntitySpawnBiomeModifier`, `BabyEntitySpawnStructureModifier`).
//!
//! The entity types themselves are data (tools/gen_baby_mobs.py): each vanilla mob as a template,
//! always a baby, in Mekanism's smaller box and giving 2.5 times the experience. Here is what the
//! classes add:
//!
//! - `setupBabyModifiers`: half the speed and health, a quarter of the attack damage.
//! - The four archers' arrows do a quarter of the damage (`getArrow`, `arrowDamageMultiplier`).
//! - A baby creeper's blast has half the radius (`explodeCreeper`).
//! - Wherever a parent may spawn, its baby may too, at 0.05 of the weight in groups of half the
//!   size (`SpawnConfig.getSpawnersToAdd`), in a biome's list or a structure's.
//!
//! Adapted: `AdditionsConfig`'s `baby_mobs` values are its defaults.

use mod_api::{AttributeModifier, AttributeOperation, ExplosionInteraction, ExplosionSettings, Identifier, ModifierLifetime, ServerHost, SpawnEntry};
use std::sync::atomic::{AtomicBool, Ordering};

/// `BabyType`: the parent's type and the baby's.
pub(crate) const BABIES: [(&str, &str); 7] = [
    ("minecraft:bogged", "mekanismadditions:baby_bogged"),
    ("minecraft:creeper", CREEPER),
    ("minecraft:enderman", "mekanismadditions:baby_enderman"),
    ("minecraft:parched", "mekanismadditions:baby_parched"),
    ("minecraft:skeleton", "mekanismadditions:baby_skeleton"),
    ("minecraft:stray", "mekanismadditions:baby_stray"),
    ("minecraft:wither_skeleton", "mekanismadditions:baby_wither_skeleton"),
];
const CREEPER: &str = "mekanismadditions:baby_creeper";

/// `AdditionsConfig`'s `weightPercentage`, `sizePercentage` and `arrowDamageMultiplier`.
const WEIGHT: f64 = 0.05;
const SIZE: f64 = 0.5;
const ARROW_DAMAGE: f64 = 0.25;

/// `BABY_SPEED_NERF_MODIFIER`, `BABY_HEALTH_NERF_MODIFIER` and `BABY_ATTACK_NERF_MODIFIER`.
const MODIFIERS: [(&str, &str, f64, AttributeOperation); 3] = [
    ("minecraft:movement_speed", "minecraft:baby", -0.5, AttributeOperation::AddMultipliedBase),
    ("minecraft:max_health", "minecraft:baby_health", -0.5, AttributeOperation::AddMultipliedTotal),
    ("minecraft:attack_damage", "minecraft:baby_attack", -0.75, AttributeOperation::AddMultipliedTotal),
];

fn is_baby(kind: &str) -> bool {
    BABIES.iter().any(|(_, baby)| *baby == kind)
}

/// The babies whose class overrides `getArrow`.
pub fn is_archer(kind: &str) -> bool {
    matches!(kind.strip_prefix("mekanismadditions:baby_"), Some("bogged" | "parched" | "skeleton" | "stray"))
}

/// `setupBabyModifiers`. A baby loaded with its chunk has them saved; adding them again does
/// nothing. A creeper has no attack damage to lower.
pub fn joined(host: &mut dyn ServerHost, event: &mod_api::EntityJoinLevelEvent<'_>) {
    if !is_baby(event.kind) {
        return;
    }
    let Some(living) = host.entity(event.entity).and_then(|e| host.living(e)) else { return };
    for (attribute, id, amount, operation) in MODIFIERS {
        if let Ok(id) = Identifier::parse(id) {
            living.add_attribute_modifier(host, attribute, AttributeModifier::new(id, amount, operation), ModifierLifetime::Permanent);
        }
    }
}

/// `getArrow` of the archers.
pub fn launched(host: &mut dyn ServerHost, event: &mod_api::ProjectileLaunchEvent<'_>) {
    if event.player.is_some() {
        return;
    }
    let Some(arrow) = host.entity(event.entity).and_then(|e| host.projectile(e)) else { return };
    let archer = arrow.owner(&*host).and_then(|o| o.kind(&*host)).is_some_and(|k| is_archer(&k.id(&*host)));
    if let (true, Some(damage)) = (archer, arrow.base_damage(&*host)) {
        arrow.set_base_damage(host, damage * ARROW_DAMAGE);
    }
}

/// Set while a baby creeper's smaller blast goes off, so that one isn't halved again.
static HALVED: AtomicBool = AtomicBool::new(false);

/// `EntityBabyCreeper.explodeCreeper`: true when the blast was a baby creeper's and went off at
/// half the radius instead (3 becomes 1.5, a charged one's 6 becomes 3).
pub fn exploded(host: &mut dyn ServerHost, explosion: &mod_api::ExplosionStart<'_>) -> bool {
    if HALVED.load(Ordering::Relaxed) {
        return false;
    }
    let Some(creeper) = explosion.source.and_then(|id| host.entity(id)) else { return false };
    if !creeper.kind(&*host).is_some_and(|k| k.id(&*host) == CREEPER) {
        return false;
    }
    let Some(level) = host.level(explosion.dimension) else { return false };
    HALVED.store(true, Ordering::Relaxed);
    let done = level.explode(host, Some(creeper), explosion.center, explosion.radius * 0.5, explosion.fire, ExplosionInteraction::Mob, ExplosionSettings::default());
    HALVED.store(false, Ordering::Relaxed);
    done.is_ok()
}

/// `ScaledIntProvider.scaleValue` and the weight's `Mth.ceil`.
fn scale(value: u32, by: f64) -> u32 {
    (f64::from(value) * by).ceil() as u32
}

/// `SpawnConfig.getSpawnersToAdd`: a baby's entry for each of its parent's.
pub fn add_spawns(category: &str, entries: &mut Vec<SpawnEntry>) {
    if category != "monster" {
        return;
    }
    for i in 0..entries.len() {
        let parent = &entries[i];
        let Some((_, baby)) = BABIES.iter().find(|(kind, _)| *kind == parent.entity) else { continue };
        let entry = SpawnEntry {
            entity: (*baby).to_owned(),
            weight: scale(parent.weight, WEIGHT),
            min: scale(parent.min, SIZE),
            max: scale(parent.max, SIZE),
            constant: parent.constant,
        };
        entries.push(entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(entity: &str, weight: u32, min: u32, max: u32) -> SpawnEntry {
        SpawnEntry { entity: entity.to_owned(), weight, min, max, constant: min == max }
    }

    #[test]
    fn babies_spawn_beside_their_parents_only() {
        // A plains-like list, and the fortress' five wither skeletons.
        let mut entries = vec![entry("minecraft:zombie", 95, 4, 4), entry("minecraft:creeper", 100, 4, 4), entry("minecraft:enderman", 10, 1, 4), entry("minecraft:wither_skeleton", 8, 5, 5)];
        add_spawns("monster", &mut entries);
        let added: Vec<_> = entries[4..].iter().map(|e| (e.entity.as_str(), e.weight, e.min, e.max, e.constant)).collect();
        assert_eq!(
            added,
            [
                (CREEPER, 5, 2, 2, true),
                ("mekanismadditions:baby_enderman", 1, 1, 2, false),
                ("mekanismadditions:baby_wither_skeleton", 1, 3, 3, true),
            ]
        );
    }

    #[test]
    fn other_categories_keep_their_lists() {
        let mut entries = vec![entry("minecraft:creeper", 100, 4, 4)];
        add_spawns("creature", &mut entries);
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn only_the_archers_have_weaker_arrows() {
        let archers = BABIES.iter().filter(|(_, baby)| is_archer(baby)).count();
        assert_eq!(archers, 4);
        assert!(!is_archer("minecraft:skeleton") && !is_archer("mekanismadditions:baby_wither_skeleton"));
    }
}
