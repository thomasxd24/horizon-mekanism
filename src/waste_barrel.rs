//! The radioactive waste barrel (`TileEntityRadioactiveWasteBarrel`, `StackedWasteBarrel`).
//!
//! It holds up to 512,000 mB of one radioactive chemical (any with a radioactivity), taken
//! and given on its top and bottom. What doesn't fit goes on to the barrel above, if there is
//! one, so a stack fills from the bottom. One mB decays every second
//! (`wasteBarrelDecayAmount`, `wasteBarrelProcessTicks`; the
//! `mekanism:waste_barrel_decay_blacklist` tag is empty in Mekanism, so it isn't read). A
//! sneaking configurator click turns it on or off (with a button click): on, it pushes its
//! contents into what is below each tick, into a barrel below only as much as that has room
//! for, so a stack doesn't push back up.

use crate::entity_data::EntityData;
use crate::chemical::{ChemicalStack, ChemicalTank};
use crate::transfer::ChemicalHandler;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, Direction, Host, InteractionResult, LevelRef, LevelSide, Registrar,
    ServerHost, Tag, Transaction,
};
use std::sync::OnceLock;

/// `wasteBarrelCapacity`: 512 buckets.
pub fn capacity() -> u64 {
    crate::config::general::RADIOACTIVE_WASTE_BARREL_MAX_CHEMICAL.get() as u64
}

static BARREL: OnceLock<BlockKey> = OnceLock::new();

fn is_barrel(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    BARREL.get().is_some_and(|b| level.block(host, pos) == Some(*b))
}

fn tank_of(data: &Compound) -> ChemicalTank {
    crate::tanks::read_chemicals(data, &[capacity()]).remove(0)
}

fn tank_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<ChemicalTank> {
    if !is_barrel(host, level, pos) {
        return None;
    }
    Some(tank_of(&host.block_entity(level, pos)?.data(host)?))
}

fn save_tank(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], tank: &ChemicalTank) -> bool {
    let Some(be) = host.block_entity(level, pos) else { return false };
    let mut patch = Compound::new();
    crate::tanks::write_chemicals(&mut patch, std::slice::from_ref(tank));
    be.merge(host, patch).is_ok()
}

/// Whether the barrel takes `chemical` (`StackedWasteBarrel`'s radioactivity validator).
pub fn takes(chemical: &str) -> bool {
    crate::radiation::radioactivity(chemical) > 0.0
}

/// Puts up to `amount` of `chemical` into the barrel at `pos`, the rest on into the barrels
/// above while it is the same chemical (`StackedWasteBarrel.insert`). Returns what went.
fn insert(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], chemical: &str, amount: u64) -> u64 {
    if !takes(chemical) {
        return 0;
    }
    let mut went = 0;
    let mut at = pos;
    // A chain of barrels, bounded by the world's height.
    for _ in 0..512 {
        let Some(mut tank) = tank_at(&*host, level, at) else { break };
        let here = tank.insert(chemical, amount - went, false);
        if here > 0 && !save_tank(host, level, at, &tank) {
            break;
        }
        went += here;
        if went >= amount || tank.chemical.as_deref() != Some(chemical) {
            break;
        }
        at = [at[0], at[1] + 1, at[2]];
    }
    went
}

/// One decay step: what is left after `ticks` more ticks of `progress` (the ticks since the
/// last decay) on `tank`, and the new progress.
pub fn decay(tank: &mut ChemicalTank, progress: i32) -> i32 {
    if tank.amount == 0 || tank.chemical.is_none() {
        return progress;
    }
    let progress = progress + 1;
    // `wasteBarrelProcessTicks`, `wasteBarrelDecayAmount` (settings, `server_config.rs`).
    let config = crate::server_config::get();
    if progress >= config.waste_barrel_process_ticks {
        tank.extract(config.waste_barrel_decay_amount, false);
        0
    } else {
        progress
    }
}

/// How much an active barrel pushes down: all it holds, but into a barrel below only what that
/// has room for.
pub fn to_emit(amount: u64, below_room: Option<u64>) -> u64 {
    below_room.map_or(amount, |room| amount.min(room))
}

struct Barrel;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Barrel {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Barrel {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        crate::tanks::write_chemicals(&mut nbt, &[ChemicalTank::new(capacity())]);
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let nbt = &mut event.entity.nbt;
        let mut tank = tank_of(nbt);
        let progress = match nbt.get(&"progress".into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        let before = (tank.clone(), progress);
        let progress = decay(&mut tank, progress);
        if matches!(nbt.get(&"active".into()), Some(Tag::Byte(1))) && tank.amount > 0 {
            let below = [pos[0], pos[1] - 1, pos[2]];
            let room = tank_at(&*host, level, below).map(|t| t.capacity - t.amount.min(t.capacity));
            let max = to_emit(tank.amount, room);
            crate::transfer::emit_chemical(host, level, pos, &[Direction::Down], &mut tank, max);
        }
        crate::comparator::report(host, level, pos, crate::comparator::from_contents(u128::from(tank.amount), u128::from(capacity())));
        if (tank.clone(), progress) != before {
            crate::tanks::write_chemicals(nbt, std::slice::from_ref(&tank));
            nbt.insert("progress".into(), Tag::Int(progress));
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
    }
}

/// The barrel's tank as its top and bottom reach it.
struct Tank {
    at: BlockSide,
}

impl ChemicalHandler for Tank {
    fn tanks(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn contents(&self, host: &mut dyn ServerHost, _: usize) -> Option<ChemicalStack> {
        let t = tank_at(&*host, self.at.level, self.at.pos)?;
        let id = t.chemical.filter(|_| t.amount > 0)?;
        Some(ChemicalStack { id, amount: t.amount })
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: &str, amount: u64) -> u64 {
        insert(host, self.at.level, self.at.pos, chemical, amount)
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let mut t = tank_at(&*host, self.at.level, self.at.pos)?;
        if chemical.is_some_and(|c| t.chemical.as_deref() != Some(c)) {
            return None;
        }
        let out = t.extract(amount, false)?;
        save_tank(host, self.at.level, self.at.pos, &t).then_some(out)
    }
}

impl crate::transfer::ChemicalPermissions for Tank {
    fn can_extract(&self, host: &mut dyn ServerHost, tank: usize) -> bool {
        tank == 0 && tank_at(&*host, self.at.level, self.at.pos).is_some()
    }
}

/// A sneaking configurator click in a configurating mode turns the barrel on or off
/// (`onSneakRightClick`).
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    if player.entity().is_shift_key_down(&*host) != Some(true) || !is_barrel(&*host, level, pos) {
        return None;
    }
    let be = host.block_entity(level, pos)?;
    let data = be.data(&*host).unwrap_or_default();
    let on = !matches!(data.get(&"active".into()), Some(Tag::Byte(1)));
    let mut patch = Compound::new();
    patch.insert("active".into(), Tag::Byte(i8::from(on)));
    be.merge(host, patch).ok()?;
    // Mekanism keeps the mode in the `active` state, which lights the barrel (`ACTIVE_LIGHT`).
    host.set_block_property(pos, "active", if on { "true" } else { "false" });
    let at = [f64::from(pos[0]), f64::from(pos[1]), f64::from(pos[2])];
    let _ = level.play_sound(host, "minecraft:ui.button.click", at, mod_api::SoundSource::Blocks, 0.3, 1.0);
    Some(InteractionResult::Success)
}

pub fn register(r: &mut dyn Registrar) {
    let _ = BARREL.set(r.block_key("mekanism:radioactive_waste_barrel"));
    let kind = r.block_entity_type(&crate::mek_id("radioactive_waste_barrel")).blocks(&["mekanism:radioactive_waste_barrel"]).build();
    r.block_entity_part(&kind, Barrel).expect("mekanism waste barrel type");
    crate::transfer::provide_chemical(
        r,
        &kind,
        |side| matches!(side, None | Some(Direction::Up | Direction::Down)),
        |at| Tank { at },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waste_decays_a_millibucket_a_second() {
        let mut tank = ChemicalTank::new(capacity());
        tank.insert("mekanism:nuclear_waste", 100, false);
        let mut progress = 0;
        for _ in 0..19 {
            progress = decay(&mut tank, progress);
        }
        assert_eq!(tank.amount, 100);
        progress = decay(&mut tank, progress);
        assert_eq!((tank.amount, progress), (99, 0));
        // An empty barrel keeps its count.
        let mut empty = ChemicalTank::new(capacity());
        assert_eq!(decay(&mut empty, 7), 7);
    }

    #[test]
    fn only_radioactive_chemicals_go_in_and_stacks_push_down_what_fits() {
        assert!(takes("mekanism:nuclear_waste") && takes("mekanism:polonium"));
        assert!(!takes("mekanism:hydrogen"));
        assert_eq!(to_emit(1_000, None), 1_000);
        assert_eq!(to_emit(1_000, Some(250)), 250);
        assert_eq!(capacity(), 512_000);
    }
}
