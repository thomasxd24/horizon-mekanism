//! The armour of the armored free runners, the armored jetpack and the MekaSuit
//! (`MekanismArmorMaterials`), from `MekanismStartupConfig`.
//!
//! The item data has the default values; stacks with a mode or modules keep a list of their own.
//! Both get the config's values here, where the game asks what a stack grants.

use crate::config::{Float, Int, startup};
use mod_api::{AttributeModifier, AttributeOperation, EquipmentSlotGroup, Identifier, ItemAttributeModifierEvent, ItemKey, Registrar};
use std::sync::OnceLock;

/// One armour piece: its armour, toughness and knockback resistance (`ArmorMaterial`).
struct Piece {
    item: &'static str,
    /// `ArmorType`'s modifier id.
    id: &'static str,
    slot: EquipmentSlotGroup,
    armor: &'static Int,
    toughness: &'static Float,
    knockback: &'static Float,
}

const fn suit(item: &'static str, id: &'static str, slot: EquipmentSlotGroup, armor: &'static Int) -> Piece {
    Piece { item, id, slot, armor, toughness: &startup::MEKASUIT_TOUGHNESS, knockback: &startup::MEKASUIT_KNOCKBACK_RESISTANCE }
}

static PIECES: [Piece; 6] = [
    Piece {
        item: "mekanism:free_runners_armored",
        id: "minecraft:armor.boots",
        slot: EquipmentSlotGroup::Feet,
        armor: &startup::ARMORED_FREE_RUNNER_ARMOR,
        toughness: &startup::ARMORED_FREE_RUNNER_TOUGHNESS,
        knockback: &startup::ARMORED_FREE_RUNNER_KNOCKBACK_RESISTANCE,
    },
    Piece {
        item: "mekanism:jetpack_armored",
        id: "minecraft:armor.chestplate",
        slot: EquipmentSlotGroup::Chest,
        armor: &startup::ARMORED_JETPACK_ARMOR,
        toughness: &startup::ARMORED_JETPACK_TOUGHNESS,
        knockback: &startup::ARMORED_JETPACK_KNOCKBACK_RESISTANCE,
    },
    suit("mekanism:mekasuit_helmet", "minecraft:armor.helmet", EquipmentSlotGroup::Head, &startup::MEKASUIT_HELMET_ARMOR),
    suit("mekanism:mekasuit_bodyarmor", "minecraft:armor.chestplate", EquipmentSlotGroup::Chest, &startup::MEKASUIT_BODY_ARMOR_ARMOR),
    suit("mekanism:mekasuit_pants", "minecraft:armor.leggings", EquipmentSlotGroup::Legs, &startup::MEKASUIT_PANTS_ARMOR),
    suit("mekanism:mekasuit_boots", "minecraft:armor.boots", EquipmentSlotGroup::Feet, &startup::MEKASUIT_BOOTS_ARMOR),
];

static KEYS: OnceLock<[ItemKey; 6]> = OnceLock::new();

/// `ArmorMaterial.createAttributes`: armour and toughness always, knockback resistance (an amount
/// of `None` here: no such modifier) only above 0.
fn amounts(piece: &Piece) -> [(&'static str, Option<f64>); 3] {
    let knockback = piece.knockback.get();
    [
        ("minecraft:armor", Some(piece.armor.get() as f64)),
        ("minecraft:armor_toughness", Some(piece.toughness.get())),
        ("minecraft:knockback_resistance", (knockback > 0.0).then_some(knockback)),
    ]
}

pub fn attributes(event: &mut ItemAttributeModifierEvent<'_>) {
    let Some(at) = KEYS.get().and_then(|keys| keys.iter().position(|k| *k == event.stack.item())) else { return };
    let piece = &PIECES[at];
    let Ok(id) = Identifier::parse(piece.id) else { return };
    for (attribute, amount) in amounts(piece) {
        let Ok(attribute) = Identifier::parse(attribute) else { continue };
        let has = event.modifiers.iter().find(|m| m.attribute == attribute && m.modifier.id == id).map(|m| m.modifier.amount);
        match amount {
            _ if has == amount => {}
            Some(amount) => event.modifiers.replace(attribute, AttributeModifier::new(id.clone(), amount, AttributeOperation::AddValue), piece.slot),
            None => {
                event.modifiers.remove(&attribute, &id);
            }
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let _ = KEYS.set(std::array::from_fn(|i| r.item_key(PIECES[i].item)));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The item data (which other code reads a stack's defaults from) has the config's defaults.
    #[test]
    fn the_items_have_the_configs_defaults() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon/item");
        for piece in &PIECES {
            let name = piece.item.trim_start_matches("mekanism:");
            let text = std::fs::read_to_string(root.join(format!("{name}.json"))).unwrap();
            let json: mod_api::serde_json::Value = mod_api::serde_json::from_str(&text).unwrap();
            let list = json["components"]["minecraft:attribute_modifiers"].as_array().unwrap();
            for (attribute, amount) in amounts(piece) {
                let found = list.iter().find(|m| m["type"] == attribute && m["id"] == piece.id).and_then(|m| m["amount"].as_f64());
                assert_eq!(found, amount, "{name} {attribute}");
            }
        }
    }
}
