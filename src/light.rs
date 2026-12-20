//! Light from active blocks (`AttributeStateActive`): Mekanism's machines and generators glow
//! at 8 while running (`ACTIVE_LIGHT`), heaters and burning generators at 13
//! (`ACTIVE_MELT_LIGHT`), the industrial alarm at 15 (`ACTIVE_FULL_LIGHT`). Blocks that only
//! show an `active` state (`ACTIVE`: the digital miner, pumps, solar neutron activator,
//! teleporter, sorter, solar generators, QIO, bins, tanks) stay dark.
//!
//! The converter marks every block with an `active` state `dynamic_light`; this answers
//! `light_emission` for the lit ones from that state.

use mod_api::{Host, LightEmissionEvent, Registrar};

/// How bright block `id` is while active, if it lights up (`MekanismBlockTypes`,
/// `GeneratorsBlockTypes`, `Machine`, `Generator`).
pub fn active_light(id: &str) -> Option<u8> {
    let name = id.split(':').nth(1).unwrap_or(id);
    match name {
        "industrial_alarm" => Some(15),
        "resistive_heater" | "fuelwood_heater" | "heat_generator" | "bio_generator" | "gas_burning_generator" => Some(13),
        // `replace(Attributes.ACTIVE)`: an active state without light.
        "digital_miner" | "electric_pump" | "fluidic_plenisher" | "solar_neutron_activator" | "teleporter" | "logistical_sorter" | "solar_generator"
        | "advanced_solar_generator" => None,
        n if n.ends_with("_factory") => Some(8),
        "enrichment_chamber" | "crusher" | "energized_smelter" | "precision_sawmill" | "osmium_compressor" | "combiner" | "metallurgic_infuser"
        | "purification_chamber" | "chemical_injection_chamber" | "pressurized_reaction_chamber" | "chemical_crystallizer" | "chemical_dissolution_chamber"
        | "chemical_infuser" | "chemical_oxidizer" | "chemical_washer" | "rotary_condensentrator" | "electrolytic_separator" | "formulaic_assemblicator"
        | "seismic_vibrator" | "isotopic_centrifuge" | "nutritional_liquifier" | "antiprotonic_nucleosynthesizer" | "pigment_extractor" | "pigment_mixer"
        | "painting_machine" | "dimensional_stabilizer" | "wind_generator" | "chargepad" | "superheating_element" | "radioactive_waste_barrel" => Some(8),
        _ => None,
    }
}

struct ActiveLight(u8);

#[mod_api::horizon_part]
impl mod_api::BlockPart for ActiveLight {
    fn light_emission(&self, host: &dyn Host, event: &mut LightEmissionEvent) -> Option<u8> {
        let states = mod_api::HostBlockStates::block_states(host);
        let active = event.state.property(&states, "active").ok().flatten() == Some("true");
        Some(if active { self.0 } else { 0 })
    }
}

pub fn register(r: &mut dyn Registrar) {
    for id in crate::generated::ACTIVE_BLOCKS {
        if let Some(level) = active_light(id) {
            let key = r.block_key(id);
            r.block_part(key, ActiveLight(level));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machines_glow_at_mekanisms_levels() {
        assert_eq!(active_light("mekanism:enrichment_chamber"), Some(8));
        assert_eq!(active_light("mekanism:elite_smelting_factory"), Some(8));
        assert_eq!(active_light("mekanism:resistive_heater"), Some(13));
        assert_eq!(active_light("mekanismgenerators:heat_generator"), Some(13));
        assert_eq!(active_light("mekanism:industrial_alarm"), Some(15));
        assert_eq!(active_light("mekanism:digital_miner"), None);
        assert_eq!(active_light("mekanism:basic_bin"), None);
    }
}
