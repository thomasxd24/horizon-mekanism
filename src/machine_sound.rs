//! Machines' looping sounds (`AttributeSound`, `TileEntityMekanism.updateSound`): while a
//! machine is active each client plays its sound at the block, looping, and stops it when the
//! machine stops, is broken or unloads. Muffling upgrades turn it down by a quarter each
//! (`getVolumeFactor`: 1 − installed ÷ 4), all four silence it (`isFullyMuffled`); the laser
//! plays at 0.3 (`getInitialVolume`) and the resistive heater at √(used ÷ 100,000)
//! (`getVolume`). A client with Mekanism's machine sounds turned off (the `machine_sounds`
//! setting, `enableMachineSounds`) plays none.
//!
//! A block sounds while its `active` state is on (every machine, factory and generator, the
//! laser, chargepad and fusion controller), or while its block entity tells clients it handles
//! a multiblock's sound (`sound` in its update tag: the fission reactor's corners while it burns,
//! two SPS casings while it processes, `handlesSound`).

use mod_api::{ClientHost, ItemStack, SoundPlay, SoundRef, SoundState};
use std::collections::HashMap;
use std::sync::Mutex;

/// `ClientConfig.enableMachineSounds`.
pub const SETTING: &str = "machine_sounds";
/// The update-tag flag of a multiblock block that plays its structure's sound (`HANDLE_SOUND`).
pub const FLAG: &str = "sound";

/// Whether `nbt` says its block plays its multiblock's sound.
pub fn flagged(nbt: &mod_api::Compound) -> bool {
    matches!(nbt.get(&FLAG.into()), Some(mod_api::Tag::Byte(1)))
}

/// Copies the sound flag of `nbt` into the update tag `tag`.
pub fn copy_flag(nbt: &mod_api::Compound, tag: &mut mod_api::Compound) {
    if flagged(nbt) {
        tag.insert(FLAG.into(), mod_api::Tag::Byte(1));
    }
}

/// Sets the sound flag in `nbt` (a block entity's own data in its tick); whether it changed.
pub fn set_flag_in(nbt: &mut mod_api::Compound, on: bool) -> bool {
    if flagged(nbt) == on {
        return false;
    }
    if on {
        nbt.insert(FLAG.into(), mod_api::Tag::Byte(1));
    } else {
        nbt.remove(&FLAG.into());
    }
    true
}

/// Sets the sound flag of the block entity at `pos` (not the one ticking) and sends it to
/// clients when it changes.
pub fn set_flag(host: &mut dyn mod_api::ServerHost, level: mod_api::LevelRef, pos: [i32; 3], on: bool) {
    let Some(be) = host.block_entity(level, pos) else { return };
    let data = be.data(&*host).unwrap_or_default();
    if flagged(&data) == on {
        return;
    }
    let mut patch = mod_api::Compound::new();
    patch.insert(FLAG.into(), mod_api::Tag::Byte(i8::from(on)));
    if be.merge_data(host, patch).is_ok() {
        host.block_entity_sync(pos);
    }
}
/// `Upgrade.MUFFLING.max()` (`data/mekanism/mekanism/upgrade/muffling.json`: one silences it).
const MUFFLING_MAX: u32 = 1;

/// Each machine's sound playing on this client.
static PLAYING: Mutex<Option<HashMap<[i32; 3], SoundRef>>> = Mutex::new(None);

/// The machine a factory of `kind` is (`FactoryType.getBaseMachine`).
fn factory_machine(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "smelting" => "energized_smelter",
        "enriching" => "enrichment_chamber",
        "crushing" => "crusher",
        "compressing" => "compressor",
        "combining" => "combiner",
        "purifying" => "purification_chamber",
        "injecting" => "chemical_injection_chamber",
        "infusing" => "metallurgic_infuser",
        "sawing" => "precision_sawmill",
        _ => return None,
    })
}

/// The looping sound of block `id`, if it has one.
pub fn sound_of(id: &str) -> Option<String> {
    let (ns, path) = id.split_once(':')?;
    if ns == "mekanismgenerators" {
        let s = match path {
            "heat_generator" => "tile.generator.heat",
            "bio_generator" => "tile.generator.bio",
            "solar_generator" | "advanced_solar_generator" => "tile.generator.solar",
            "wind_generator" => "tile.generator.wind",
            "gas_burning_generator" => "tile.generator.gas",
            "fission_reactor_casing" | "fission_reactor_port" | "fission_reactor_logic_adapter" => "tile.machine.fission_reactor",
            "fusion_reactor_controller" => "tile.machine.fusion_reactor",
            _ => return None,
        };
        return Some(format!("mekanismgenerators:{s}"));
    }
    if ns != "mekanism" {
        return None;
    }
    let machine = match path {
        "osmium_compressor" => "compressor",
        p if p.ends_with("_factory") => {
            let kind = p.trim_end_matches("_factory").split_once('_')?.1;
            factory_machine(kind)?
        }
        "enrichment_chamber" | "crusher" | "energized_smelter" | "precision_sawmill" | "combiner" | "metallurgic_infuser" | "purification_chamber"
        | "chemical_injection_chamber" | "pressurized_reaction_chamber" | "chemical_crystallizer" | "chemical_dissolution_chamber" | "chemical_infuser"
        | "chemical_oxidizer" | "chemical_washer" | "rotary_condensentrator" | "electrolytic_separator" | "chargepad" | "laser" | "resistive_heater"
        | "logistical_sorter" | "isotopic_centrifuge" | "nutritional_liquifier" | "antiprotonic_nucleosynthesizer" | "pigment_extractor"
        | "pigment_mixer" | "painting_machine" => path,
        "sps_casing" => "sps",
        _ => return None,
    };
    Some(format!("mekanism:tile.machine.{machine}"))
}

/// The volume a machine plays at, `muffling` upgrades in it (None: fully muffled).
pub fn volume(id: &str, muffling: u32, heater_usage: Option<i64>) -> Option<f32> {
    let muffling = muffling.min(MUFFLING_MAX);
    if muffling == MUFFLING_MAX {
        return None;
    }
    let factor = 1.0 - muffling as f32 / MUFFLING_MAX as f32;
    let own = match id {
        "mekanism:laser" => 0.3,
        "mekanism:resistive_heater" => ((heater_usage.unwrap_or(100).max(0) as f64 / 100_000.0).sqrt()) as f32,
        _ => 1.0,
    };
    Some(own * factor)
}

fn muffling_in(host: &dyn ClientHost, items: &[Option<ItemStack>]) -> u32 {
    items
        .iter()
        .flatten()
        .filter(|s| crate::machines::upgrade_type(host, s).as_deref() == Some("mekanism:muffling"))
        .map(ItemStack::count)
        .sum()
}

struct Loop;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Loop {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Loop {
    fn block_entity_client_ticks(&self, _: &dyn ClientHost, event: &mut mod_api::BlockEntityClientTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_client_tick(&self, host: &mut dyn ClientHost, event: &mut mod_api::BlockEntityClientTickEvent<'_>) {
        let states = mod_api::HostBlockStates::block_states(&*host);
        let id = event.state.block().id(&*host);
        let active = (event.state.property(&states, "active").ok().flatten() == Some("true") || flagged(&event.entity.nbt))
            && crate::settings::client_bool(&*host, SETTING, true);
        let heater = match event.entity.nbt.get(&"usage".into()) {
            Some(mod_api::Tag::Int(u)) => Some(i64::from(*u)),
            _ => None,
        };
        let level = if active { volume(&id, muffling_in(&*host, &event.entity.items), heater) } else { None };
        let mut guard = PLAYING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let playing = guard.get_or_insert_with(HashMap::new);
        let Some(level) = level else {
            if let Some(s) = playing.remove(&event.pos) {
                s.stop(&*host);
            }
            return;
        };
        let running = playing.get(&event.pos).and_then(|s| s.state(&*host));
        if matches!(running, Some(SoundState::Playing | SoundState::Waiting)) {
            return;
        }
        let Some(sound) = sound_of(&id) else { return };
        let sound = crate::holiday::filter_sound(&*host, sound);
        let p = event.pos;
        let at = [f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.5, f64::from(p[2]) + 0.5];
        // `SoundHandler.TileTickableSound`: times `baseSoundVolume`.
        let play = SoundPlay::at(&sound, mod_api::SoundSource::Blocks, at).with_volume(level * crate::settings::base_volume(&*host)).looping(0);
        if let Some(s) = host.play_local_sound(&play, 0) {
            playing.insert(p, s);
        }
    }
}

/// Gives the block entity type `kind` of block `id` its looping sound, if the block has one.
pub fn attach(r: &mut dyn mod_api::Registrar, kind: &mod_api::BlockEntityTypeKey, id: &str) {
    if sound_of(id).is_some() {
        let _ = r.block_entity_part(kind, Loop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machines_and_factories_play_their_machine() {
        assert_eq!(sound_of("mekanism:enrichment_chamber").as_deref(), Some("mekanism:tile.machine.enrichment_chamber"));
        assert_eq!(sound_of("mekanism:osmium_compressor").as_deref(), Some("mekanism:tile.machine.compressor"));
        assert_eq!(sound_of("mekanism:ultimate_compressing_factory").as_deref(), Some("mekanism:tile.machine.compressor"));
        assert_eq!(sound_of("mekanism:basic_smelting_factory").as_deref(), Some("mekanism:tile.machine.energized_smelter"));
        assert_eq!(sound_of("mekanismgenerators:advanced_solar_generator").as_deref(), Some("mekanismgenerators:tile.generator.solar"));
        assert_eq!(sound_of("mekanism:basic_energy_cube"), None);
    }

    #[test]
    fn one_muffling_upgrade_silences_it() {
        assert_eq!(volume("mekanism:crusher", 0, None), Some(1.0));
        assert_eq!(volume("mekanism:crusher", 1, None), None);
        assert_eq!(volume("mekanism:laser", 0, None), Some(0.3));
        assert!((volume("mekanism:resistive_heater", 0, Some(100_000)).unwrap() - 1.0).abs() < 1e-6);
    }
}
