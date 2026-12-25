//! The menu types of the blocks whose screens aren't the shared machine, chemical machine or
//! factory screens. Horizon opens a mod block's menu only when the mod declares its menu type
//! (`data/<ns>/horizon/menu/<name>.json`) with as many slots as the block's container; a block
//! naming an undeclared menu opens nothing. The declarations live in `tools/overrides`, which
//! the converter copies into `data/`; this test keeps them in step with the code.

#[cfg(test)]
mod tests {
    /// Menus declared before with room to spare: id, slots, the least menu data.
    fn roomy() -> Vec<(String, usize, usize)> {
        vec![
            (crate::stabilizer::ID.into(), 3, crate::stabilizer::DATA),
            (crate::pump::ID.into(), crate::pump::slot::COUNT, crate::pump::DATA),
            (crate::plenisher::ID.into(), crate::plenisher::slot::COUNT, crate::plenisher::DATA),
            (crate::liquifier::ID.into(), crate::liquifier::slot::COUNT, crate::liquifier::DATA),
            ("mekanism:laser_tractor_beam".into(), crate::laser::TRACTOR_SLOTS + 2, crate::laser::TRACTOR_DATA),
            ("mekanism:induction_matrix".into(), 2, crate::induction::DATA),
            ("mekanism:thermoelectric_boiler".into(), 1, crate::boiler::DATA),
            ("mekanism:dynamic_tank".into(), 2, crate::dynamic_tank::DATA),
            ("mekanism:thermal_evaporation_controller".into(), 4, crate::evaporation::DATA),
            ("mekanism:sps".into(), 1, crate::sps::DATA),
            ("mekanismgenerators:fission_reactor".into(), 1, crate::fission::DATA),
            ("mekanismgenerators:industrial_turbine".into(), 1, crate::turbine::SCREEN_DATA),
            (crate::fission::ADAPTER.into(), 1, crate::fission::A_DATA),
            ("mekanismgenerators:fusion_reactor".into(), 1, crate::fusion::DATA),
        ]
    }

    /// Each block menu: its id, its container's slots and the menu data its screen reads.
    fn menus() -> Vec<(String, usize, usize)> {
        let mut out: Vec<(String, usize, usize)> = vec![
            (crate::assemblicator::ID.into(), crate::assemblicator::SLOTS, crate::assemblicator::DATA),
            (crate::entangloporter::ID.into(), crate::entangloporter::SLOTS, crate::entangloporter::DATA),
            ("mekanism:fuelwood_heater".into(), 1, crate::heat::DATA),
            ("mekanismgenerators:heat_generator".into(), crate::fuel_generators::SLOT_COUNT, crate::fuel_generators::DATA),
            ("mekanismgenerators:gas_burning_generator".into(), crate::fuel_generators::SLOT_COUNT, crate::fuel_generators::DATA),
            ("mekanismgenerators:bio_generator".into(), crate::fuel_generators::SLOT_COUNT, crate::fuel_generators::DATA),
            (crate::miner::ID.into(), crate::miner::slot::COUNT, crate::miner::data::COUNT),
            (crate::oredictionificator::ID.into(), crate::oredictionificator::SLOTS, crate::oredictionificator::DATA),
            (crate::qio::DRIVE_ARRAY.into(), crate::qio::DRIVE_SLOTS + 1, crate::qio::ARRAY_DATA),
            (crate::qio::DASHBOARD.into(), crate::qio::DASH_SLOTS, crate::qio::DASH_DATA),
            (crate::qio::IMPORTER.into(), crate::qio::IO_SLOTS, crate::qio::IO_DATA),
            (crate::qio::EXPORTER.into(), crate::qio::IO_SLOTS, crate::qio::IO_DATA),
            (crate::qio::REDSTONE_ADAPTER.into(), 2, crate::qio::ra::DATA),
            (crate::security::ID.into(), 2, crate::security::DATA),
            (crate::seismic::VIBRATOR.into(), 1, crate::seismic::DATA),
            (crate::sorter::ID.into(), crate::sorter::SLOT_COUNT, crate::sorter::DATA),
            (crate::station::ID.into(), crate::station::slot::COUNT, crate::station::data::COUNT),
            (crate::teleporter::ID.into(), crate::teleporter::slot::COUNT, crate::teleporter::DATA),
            (crate::portable_qio::ID.into(), crate::portable_qio::SLOTS, 0),
            (crate::portable_teleporter::ID.into(), crate::portable_teleporter::SLOTS, 0),
            (crate::dictionary::ID.into(), crate::dictionary::SLOTS, 0),
            (crate::miner_config::ID.into(), crate::miner_config::SLOTS, 0),
            (crate::qio_select::TILE_MENU.into(), 1, 0),
            (crate::qio_select::ITEM_MENU.into(), 1, 0),
        ];
        for cube in crate::energy::energy_cubes() {
            out.push((format!("mekanism:{}_energy_cube", cube.name), crate::power::cube_slot::COUNT, crate::power::CUBE_DATA));
        }
        for g in ["solar_generator", "advanced_solar_generator", "wind_generator"] {
            out.push((format!("mekanismgenerators:{g}"), crate::power::GEN_SLOTS.len(), crate::power::GEN_DATA));
        }
        for (tier, _, _) in crate::logistics::chemical_tanks() {
            out.push((format!("mekanism:{tier}_chemical_tank"), crate::logistics::tank_slot::COUNT, crate::logistics::TANK_DATA));
        }
        out
    }

    #[test]
    fn every_block_menu_is_declared_with_its_slots_and_data() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut missing = Vec::new();
        for (id, slots, data) in menus() {
            assert!((1..=256).contains(&slots) && data <= 256, "{id}: {slots} slots, {data} data");
            let (ns, name) = id.split_once(':').unwrap();
            for dir in ["tools/overrides/data", "data"] {
                let path = root.join(format!("{dir}/{ns}/horizon/menu/{name}.json"));
                let json: Option<mod_api::serde_json::Value> = std::fs::read_to_string(&path).ok().and_then(|t| mod_api::serde_json::from_str(&t).ok());
                let ok = json.as_ref().is_some_and(|j| j["slots"].as_u64() == Some(slots as u64) && j["data_slots"].as_u64() == Some(data as u64));
                if !ok {
                    missing.push(format!("{dir}/{ns}/horizon/menu/{name}.json {{\"data_slots\": {data}, \"slots\": {slots}}}"));
                }
            }
        }
        for (id, slots, data) in roomy() {
            let (ns, name) = id.split_once(':').unwrap();
            let path = root.join(format!("data/{ns}/horizon/menu/{name}.json"));
            let json: Option<mod_api::serde_json::Value> = std::fs::read_to_string(&path).ok().and_then(|t| mod_api::serde_json::from_str(&t).ok());
            let ok = json.as_ref().is_some_and(|j| j["slots"].as_u64() == Some(slots as u64) && j["data_slots"].as_u64().unwrap_or(0) >= data as u64);
            if !ok {
                missing.push(format!("data/{ns}/horizon/menu/{name}.json needs {slots} slots, {data}+ data"));
            }
        }
        assert!(missing.is_empty(), "menu types to declare:\n{}", missing.join("\n"));
    }
}
