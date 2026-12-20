//! Paxels (Mekanism: Tools' `PaxelItem`): used on a block they act as an axe first (the item's
//! `minecraft:block_transformer` is the axe's, so the game strips, scrapes and unwaxes), and when
//! the axe does nothing, as a shovel: grass and dirt become paths and campfires are put out.
//!
//! Mekanism passes the shovel's block transformer to `transformBlock`; this port asks the game
//! what a netherite shovel would do there and applies it, costing the paxel its durability.

use mod_api::{EquipmentSlot, Hand, HostSide, InteractionResult, ItemStack};

/// Every paxel, vanilla materials and Mekanism's.
pub const PAXELS: [&str; 13] = [
    "mekanismtools:wood_paxel",
    "mekanismtools:stone_paxel",
    "mekanismtools:copper_paxel",
    "mekanismtools:iron_paxel",
    "mekanismtools:gold_paxel",
    "mekanismtools:diamond_paxel",
    "mekanismtools:netherite_paxel",
    "mekanismtools:bronze_paxel",
    "mekanismtools:lapis_lazuli_paxel",
    "mekanismtools:osmium_paxel",
    "mekanismtools:refined_glowstone_paxel",
    "mekanismtools:refined_obsidian_paxel",
    "mekanismtools:steel_paxel",
];

/// The vanilla tools whose block transformations the paxel tries, in Mekanism's order.
const AXE: &str = "minecraft:netherite_axe";
const SHOVEL: &str = "minecraft:netherite_shovel";

static KEYS: std::sync::OnceLock<[mod_api::ItemKey; 2]> = std::sync::OnceLock::new();

/// Which tool's transformation a paxel use applies: the axe's when it does something (left to
/// the game through the item's own component), else the shovel's.
#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    Game,
    Shovel,
    Nothing,
}

pub fn pick(axe_acts: bool, shovel_acts: bool) -> Pick {
    match (axe_acts, shovel_acts) {
        (true, _) => Pick::Game,
        (false, true) => Pick::Shovel,
        _ => Pick::Nothing,
    }
}

struct Paxel;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Paxel {
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let [axe, shovel] = KEYS.get()?;
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let axe_acts = level.block_transform(&*host, player, event.hand, &ItemStack::of(*axe), event.pos, event.hit).is_some();
        let dig = level.block_transform(&*host, player, event.hand, &ItemStack::of(*shovel), event.pos, event.hit);
        if pick(axe_acts, dig.is_some()) != Pick::Shovel {
            return None;
        }
        let dig = dig?;
        let flags = mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS;
        if level.set_block(host, event.pos, dig.state, flags) != Ok(true) {
            return None;
        }
        let at = event.pos.map(|v| f64::from(v) + 0.5);
        if !dig.sound.is_empty() {
            let _ = level.play_sound(host, &dig.sound, at, mod_api::SoundSource::Blocks, 1.0, 1.0);
        }
        let creative = player.is_creative(&*host).unwrap_or(false);
        if let Some(living) = host.living(player.entity()).filter(|_| !creative) {
            let slot = if event.hand == Hand::Main { EquipmentSlot::MainHand } else { EquipmentSlot::OffHand };
            let _ = living.hurt_and_break(host, slot, dig.durability.max(1) as i32);
        }
        Some(InteractionResult::Success)
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    for id in PAXELS {
        let key = r.item_key(id);
        r.item_part(key, Paxel);
    }
    let _ = KEYS.set([r.item_key(AXE), r.item_key(SHOVEL)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_axe_goes_first_then_the_shovel() {
        assert_eq!(pick(true, true), Pick::Game);
        assert_eq!(pick(true, false), Pick::Game);
        assert_eq!(pick(false, true), Pick::Shovel);
        assert_eq!(pick(false, false), Pick::Nothing);
    }

    #[test]
    fn every_paxel_is_a_converted_item() {
        for id in PAXELS {
            let name = id.strip_prefix("mekanismtools:").unwrap();
            let path = format!("{}/data/mekanismtools/horizon/item/{name}.json", env!("CARGO_MANIFEST_DIR"));
            assert!(std::path::Path::new(&path).exists(), "{id}");
        }
    }
}
