//! Alloy upgrades: right-clicking a transmitter with an infused, reinforced or atomic alloy
//! upgrades up to eight transmitters of its network one tier below the alloy's to the alloy's
//! tier, nearest first, keeping their contents and connections, and uses up one alloy
//! (`ItemAlloy.useOn`, `TileEntityTransmitter.onAlloyInteraction`, `canUpgrade`). It fires
//! `mekanism:alloy_upgrade`.

use crate::entity_data::EntityData;
use mod_api::{BlockUpdateFlags, Compound, HostSide, InteractionResult, ItemStack, LevelRef, Registrar, ServerHost, UseOnEvent};
use std::collections::{HashSet, VecDeque};

/// Transmitter families that come in tiers, by the block name after the tier.
pub const FAMILIES: [&str; 5] = ["universal_cable", "mechanical_pipe", "pressurized_tube", "logistical_transporter", "thermodynamic_conductor"];
const TIERS: [&str; 4] = ["basic", "advanced", "elite", "ultimate"];
/// Alloys and the tier they upgrade to (`AlloyTier`).
pub const ALLOYS: [(&str, usize); 3] = [("mekanism:alloy_infused", 1), ("mekanism:alloy_reinforced", 2), ("mekanism:alloy_atomic", 3)];
/// At most this many transmitters change per alloy (`upgraded == 8`).
const PER_ALLOY: usize = 8;
/// How far the network walk goes, in transmitters.
const MAX_NETWORK: usize = 4096;

/// A transmitter block's family and tier: `mekanism:elite_mechanical_pipe` is
/// `("mechanical_pipe", Some(2))`; restrictive and diversion transporters are transporters
/// without a tier (they join the network but never upgrade).
pub fn family_of(id: &str) -> Option<(&'static str, Option<usize>)> {
    let name = id.strip_prefix("mekanism:")?;
    if name == "restrictive_transporter" || name == "diversion_transporter" {
        return Some(("logistical_transporter", None));
    }
    let (tier, rest) = name.split_once('_')?;
    let tier = TIERS.iter().position(|t| *t == tier)?;
    let family = FAMILIES.iter().find(|f| **f == rest)?;
    Some((family, Some(tier)))
}

/// Which transmitters of a network an alloy of tier `to` upgrades: those one tier below,
/// nearest to `origin` first, at most eight. `network` is each transmitter's position and tier.
pub fn to_upgrade(origin: [i32; 3], network: &[([i32; 3], Option<usize>)], to: usize) -> Vec<[i32; 3]> {
    let dist = |p: &[i32; 3]| (0..3).map(|i| i64::from(p[i] - origin[i]).pow(2)).sum::<i64>();
    let mut picked: Vec<[i32; 3]> = network.iter().filter(|(_, t)| *t == Some(to.wrapping_sub(1))).map(|(p, _)| *p).collect();
    picked.sort_by_key(|p| (dist(p), *p));
    picked.truncate(PER_ALLOY);
    picked
}

/// The transmitters of `family` connected to `start`, with their tiers.
fn network(host: &dyn mod_api::Host, level: LevelRef, start: [i32; 3], family: &str) -> Vec<([i32; 3], Option<usize>)> {
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([start]);
    let mut out = Vec::new();
    while let Some(pos) = queue.pop_front() {
        let Some(id) = level.block(host, pos).map(|b| b.id(host)) else { continue };
        let Some((f, tier)) = family_of(&id) else { continue };
        if f != family {
            continue;
        }
        out.push((pos, tier));
        if out.len() >= MAX_NETWORK {
            break;
        }
        for d in mod_api::Direction::ALL {
            let n = crate::transfer::offset(pos, d);
            if seen.insert(n) {
                queue.push_back(n);
            }
        }
    }
    out
}

/// Replaces the transmitter at `pos` with `to` (same connections), carrying its saved data.
fn upgrade(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], to: &str) -> bool {
    let Some(state) = level.block_state(&*host, pos) else { return false };
    let Some(text) = host.block_state_string(state) else { return false };
    let props = text.find('[').map_or("", |i| &text[i..]);
    let Some(new_state) = host.block_state_id(&format!("{to}{props}")).or_else(|| host.block_state_id(to)) else { return false };
    let data = host.block_entity(level, pos).and_then(|e| e.data(&*host));
    if level.set_block(host, pos, new_state, BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS) != Ok(true) {
        return false;
    }
    if let (Some(data), Some(entity)) = (data, host.block_entity(level, pos)) {
        let mut kept = Compound::new();
        for (key, tag) in data.iter() {
            if !["id", "x", "y", "z"].contains(&key.to_string_lossy().as_ref()) {
                kept.insert(key.clone(), tag.clone());
            }
        }
        let _ = entity.merge(host, kept);
    }
    true
}

struct Alloy(usize);

#[mod_api::horizon_part]
impl mod_api::ItemPart for Alloy {
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        // `transmitterAlloyUpgrade`.
        if !crate::settings::server_bool(&*host, crate::settings::ALLOY_UPGRADE, true) {
            return None;
        }
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let id = level.block(&*host, event.pos)?.id(&*host);
        let (family, _) = family_of(&id)?;
        let net = network(&*host, level, event.pos, family);
        let mut upgraded = 0;
        for pos in to_upgrade(event.pos, &net, self.0) {
            if upgrade(host, level, pos, &format!("mekanism:{}_{family}", TIERS[self.0])) {
                upgraded += 1;
            }
        }
        if upgraded > 0 {
            if player.is_creative(&*host) != Some(true) {
                let stack: &ItemStack = event.stack;
                let left = stack.count() - 1;
                let slot = match event.hand {
                    mod_api::Hand::Main => player.selected_slot(&*host)? as u32,
                    _ => 40,
                };
                let _ = player.set_inventory_slot(host, slot, (left > 0).then(|| crate::machine::Stack::with_count(stack, left)));
            }
            crate::advancements::fire(host, event.player, "mekanism:alloy_upgrade");
        }
        // Mekanism answers a transmitter click whether or not anything changed.
        Some(InteractionResult::Success)
    }
}

pub fn register(r: &mut dyn Registrar) {
    for (id, tier) in ALLOYS {
        let key = r.item_key(id);
        r.item_part(key, Alloy(tier));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transmitters_name_their_family_and_tier() {
        assert_eq!(family_of("mekanism:elite_mechanical_pipe"), Some(("mechanical_pipe", Some(2))));
        assert_eq!(family_of("mekanism:basic_universal_cable"), Some(("universal_cable", Some(0))));
        assert_eq!(family_of("mekanism:restrictive_transporter"), Some(("logistical_transporter", None)));
        assert_eq!(family_of("mekanism:basic_energy_cube"), None);
        assert_eq!(family_of("mekanism:creative_universal_cable"), None);
    }

    #[test]
    fn an_alloy_upgrades_the_eight_nearest_one_tier_below() {
        let mut net: Vec<([i32; 3], Option<usize>)> = (0..12).map(|x| ([x, 0, 0], Some(0))).collect();
        net.push(([1, 1, 0], Some(1)));
        net.push(([0, 1, 0], None));
        // Infused (advanced) alloy clicked at x = 5: basic ones only, nearest first.
        let picked = to_upgrade([5, 0, 0], &net, 1);
        assert_eq!(picked.len(), 8);
        assert_eq!(picked[0], [5, 0, 0]);
        assert!(picked.iter().all(|p| p[1] == 0 && (1..=9).contains(&p[0])));
        // A reinforced (elite) alloy skips basic ones: only the advanced one changes.
        assert_eq!(to_upgrade([5, 0, 0], &net, 2), vec![[1, 1, 0]]);
        // An atomic alloy finds no elite ones.
        assert!(to_upgrade([5, 0, 0], &net, 3).is_empty());
    }

    #[test]
    fn every_upgrade_target_is_a_block_of_the_port() {
        let blocks = std::fs::read_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon/block")).unwrap();
        let names: Vec<String> = blocks.map(|e| e.unwrap().file_name().to_string_lossy().trim_end_matches(".json").to_owned()).collect();
        for family in FAMILIES {
            for tier in TIERS {
                assert!(names.contains(&format!("{tier}_{family}")), "{tier}_{family}");
            }
        }
        let items = std::fs::read_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon/item")).unwrap();
        let items: Vec<String> = items.map(|e| e.unwrap().file_name().to_string_lossy().trim_end_matches(".json").to_owned()).collect();
        for (alloy, _) in ALLOYS {
            assert!(items.contains(&alloy.trim_start_matches("mekanism:").to_owned()), "{alloy}");
        }
    }
}
