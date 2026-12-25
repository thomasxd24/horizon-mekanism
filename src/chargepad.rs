//! The chargepad (`TileEntityChargepad`): charges one item a tick in the inventory of each
//! player standing on it, from what it holds.
//!
//! It holds four ticks of its use (`usage.chargepad`, 1,024: 4,096) and takes energy from any
//! side (Mekanism: its back and bottom). Each tick, while it holds any, every player (not
//! spectators) within the bottom 0.4 of its block gets up to 1,024 into the first item of
//! their inventory that takes energy. When it starts or stops charging it clicks like a stone
//! pressure plate (pitch 0.8 on, 0.7 off). A Robit on it is charged itself, at its own rate.

use mod_api::{BlockEntityEvent, BlockEntityTickEvent, Compound, Host, LevelSide, ModEnergyBuffer, Registrar, ServerHost, Tag};

/// `usage.chargepad`: the most one target gets a tick.
pub fn usage() -> i64 {
    crate::config::usage::CHARGE_PAD.get()
}
/// `AttributeEnergy.getStorage`: four ticks of use.
pub fn storage() -> i64 {
    usage() * 4
}

/// What a charge plan gives each item in turn: up to `per_target` into the first that takes
/// any, limited by what the pad holds. Returns the slot charged and the amount.
pub fn plan(stored: i64, per_target: i64, wants: &[(u32, i64)]) -> Option<(u32, i64)> {
    if stored <= 0 {
        return None;
    }
    wants.iter().find(|(_, room)| *room > 0).map(|&(slot, room)| (slot, room.min(per_target).min(stored)))
}

struct Chargepad;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Chargepad {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Chargepad {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        crate::power::set_energy(&mut nbt, 0);
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let mut stored = crate::power::energy_of(&event.entity.nbt).clamp(0, storage());
        let mut active = false;
        if stored > 0 {
            let min = [f64::from(pos[0]), f64::from(pos[1]), f64::from(pos[2])];
            let max = [min[0] + 1.0, min[1] + 0.4, min[2] + 1.0];
            for e in level.entities_in(&*host, min, max).unwrap_or_default() {
                if stored <= 0 {
                    break;
                }
                if e.spectator(&*host) == Some(true) {
                    continue;
                }
                if crate::robit::is_robit(&*host, e) {
                    let went = crate::robit::charge(host, e, usage().min(stored));
                    stored -= went;
                    active |= went > 0;
                    continue;
                }
                let Some(player) = host.living(e).and_then(|l| l.player(&*host)) else { continue };
                let Some(slots) = player.inventory_slots(&*host) else { continue };
                let wants: Vec<(u32, i64)> = slots
                    .iter()
                    .map(|(slot, stack)| (*slot, crate::energy_items::charge(&*host, stack, usage()).0))
                    .collect();
                let Some((slot, amount)) = plan(stored, usage(), &wants) else { continue };
                let Some((_, stack)) = slots.iter().find(|(s, _)| *s == slot) else { continue };
                let (went, charged) = crate::energy_items::charge(&*host, stack, amount);
                if went > 0 && player.set_inventory_slot(host, slot, Some(charged)).is_ok() {
                    stored -= went;
                    active = true;
                }
            }
        }
        let was = matches!(event.entity.nbt.get(&"active".into()), Some(Tag::Byte(1)));
        if active != was {
            event.entity.nbt.insert("active".into(), Tag::Byte(i8::from(active)));
            let (sound, pitch) = if active {
                ("minecraft:block.stone_pressure_plate.click_on", 0.8)
            } else {
                ("minecraft:block.stone_pressure_plate.click_off", 0.7)
            };
            let at = [f64::from(pos[0]) + 0.5, f64::from(pos[1]) + 0.1, f64::from(pos[2]) + 0.5];
            let _ = level.play_sound(host, sound, at, mod_api::SoundSource::Blocks, 0.3, pitch);
            // The `active` state: clients light the pad and play its sound from it.
            host.set_block_property(pos, "active", if active { "true" } else { "false" });
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        if stored != crate::power::energy_of(&event.entity.nbt) {
            crate::power::set_energy(&mut event.entity.nbt, stored);
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key("mekanism:chargepad");
    r.block_energy(
        &block,
        ModEnergyBuffer { capacity: crate::energy::clamp_i32(storage()), max_insert: crate::energy::clamp_i32(storage()), max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() },
    );
    let kind = r.block_entity_type(&crate::mek_id("chargepad")).blocks(&["mekanism:chargepad"]).build();
    r.block_entity_part(&kind, Chargepad).expect("mekanism chargepad type");
    crate::machine_sound::attach(r, &kind, "mekanism:chargepad");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_item_a_tick_gets_up_to_the_usage() {
        assert_eq!(storage(), 4_096);
        // The first item with room gets the most one target may take a tick.
        assert_eq!(plan(4_096, usage(), &[(0, 0), (3, 5_000), (7, 10)]), Some((3, 1_024)));
        // Limited by what the pad holds and by the item's room.
        assert_eq!(plan(100, usage(), &[(3, 5_000)]), Some((3, 100)));
        assert_eq!(plan(4_096, usage(), &[(3, 12)]), Some((3, 12)));
        assert_eq!(plan(0, usage(), &[(3, 12)]), None);
        assert_eq!(plan(4_096, usage(), &[(0, 0)]), None);
    }
}
