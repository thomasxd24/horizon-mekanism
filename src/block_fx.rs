//! Active blocks' particles (`AttributeParticleFX`, drawn by `BlockTile.animateTick`): while a
//! block's `active` state is on, each random display tick adds its particles around it, turned
//! with the way it faces. Machines smoke and spark at the front, factories smoke on top, the
//! fuelwood heater and heat generator at the back, the chargepad sparks over its plate.

use mod_api::{BlockKey, ClientHost, ParticleKey, ParticleOptions, RandomSource, Registrar};
use std::collections::HashMap;
use std::sync::OnceLock;

/// One particle of an effect: its type and where it goes for a block facing south, from the
/// block's centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    /// `rand * 0.6 - 0.3`, `rand * 6 / 16`, `z` (`Machine`'s default, the heaters').
    Face { z: f64 },
    /// `rand * 0.7 - 0.3`, `rand * 0.1 + 0.7`, `rand * 0.7 - 0.3` (`Factory`).
    Top,
    /// A fixed point (the bio-generator's 0, 0.3, -0.25).
    At([f64; 3]),
    /// `rand - 0.5`, `-0.35`, `rand - 0.5`: over the chargepad's plate.
    Pad,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Smoke,
    Flame,
    /// `DustParticleOptions.REDSTONE`: red dust, scale 1.
    Redstone,
}

/// Each block's particles by id, as `MekanismBlockTypes` and `GeneratorsBlockTypes` give them.
pub fn effects(id: &str) -> Option<Vec<(Kind, Spot)>> {
    let name = id.split(':').nth(1)?;
    let front = Spot::Face { z: 0.52 };
    let back = Spot::Face { z: -0.52 };
    Some(match name {
        "heat_generator" => vec![(Kind::Smoke, back), (Kind::Flame, back)],
        "bio_generator" => vec![(Kind::Smoke, Spot::At([0.0, 0.3, -0.25]))],
        "fuelwood_heater" => vec![(Kind::Smoke, back), (Kind::Redstone, back)],
        "chargepad" => vec![(Kind::Redstone, Spot::Pad)],
        // `.without(AttributeParticleFX)`.
        "solar_neutron_activator" | "teleporter" | "seismic_vibrator" | "dimensional_stabilizer" => return None,
        _ if name.ends_with("_factory") => vec![(Kind::Smoke, Spot::Top); 5],
        _ if MACHINES.contains(&name) => vec![(Kind::Smoke, front), (Kind::Redstone, front)],
        _ => return None,
    })
}

/// The blocks built with `MachineBuilder` that keep the default effect.
const MACHINES: [&str; 29] = [
    "enrichment_chamber",
    "crusher",
    "energized_smelter",
    "precision_sawmill",
    "osmium_compressor",
    "combiner",
    "metallurgic_infuser",
    "purification_chamber",
    "chemical_injection_chamber",
    "pressurized_reaction_chamber",
    "chemical_crystallizer",
    "chemical_dissolution_chamber",
    "chemical_infuser",
    "chemical_oxidizer",
    "chemical_washer",
    "rotary_condensentrator",
    "electrolytic_separator",
    "digital_miner",
    "formulaic_assemblicator",
    "electric_pump",
    "fluidic_plenisher",
    "resistive_heater",
    "logistical_sorter",
    "isotopic_centrifuge",
    "nutritional_liquifier",
    "antiprotonic_nucleosynthesizer",
    "pigment_extractor",
    "pigment_mixer",
    "painting_machine",
];

/// Where `spot` puts a particle for a block facing `facing` (`Vec3.yRot` as `animateTick` turns
/// it: west a quarter turn, east the other way, north half a turn; south, up and down as is).
pub fn place(spot: Spot, facing: Option<&str>, r: &mut impl FnMut() -> f64) -> [f64; 3] {
    let [x, y, z] = match spot {
        Spot::Face { z } => [r() * 0.6 - 0.3, r() * 6.0 / 16.0, z],
        Spot::Top => [r() * 0.7 - 0.3, r() * 0.1 + 0.7, r() * 0.7 - 0.3],
        Spot::At(p) => p,
        Spot::Pad => [r() - 0.5, -0.35, r() - 0.5],
    };
    match facing {
        Some("west") => [z, y, -x],
        Some("east") => [-z, y, x],
        Some("north") => [-x, y, -z],
        _ => [x, y, z],
    }
}

struct Keys {
    blocks: HashMap<BlockKey, Vec<(Kind, Spot)>>,
    smoke: ParticleKey,
    flame: ParticleKey,
    dust: ParticleKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

/// Every block with an effect.
fn ids() -> Vec<String> {
    let mut out: Vec<String> = MACHINES.iter().map(|m| format!("mekanism:{m}")).collect();
    out.extend(crate::factories::all().into_iter().map(|f| format!("mekanism:{}", f.id)));
    out.extend(["mekanism:chargepad", "mekanism:fuelwood_heater", "mekanismgenerators:heat_generator", "mekanismgenerators:bio_generator"].map(String::from));
    out
}

pub fn register(r: &mut dyn Registrar) {
    let mut blocks = HashMap::new();
    for id in &ids() {
        if let Some(fx) = effects(id) {
            blocks.insert(r.block_key(id), fx);
        }
    }
    let _ = KEYS.set(Keys { blocks, smoke: r.particle_key("minecraft:smoke"), flame: r.particle_key("minecraft:flame"), dust: r.particle_key("minecraft:dust") });
}

/// The `block_animate_tick` hook.
pub fn animate_tick(host: &mut dyn ClientHost, event: &mut mod_api::BlockAnimateTickEvent<'_>) {
    if !crate::config::client::MACHINE_EFFECTS.get() {
        return;
    }
    let Some(keys) = KEYS.get() else { return };
    let Some(fx) = keys.blocks.get(&event.state.block()) else { return };
    let states = mod_api::HostBlockStates::block_states(&*host);
    if event.state.property(&states, "active").ok().flatten() != Some("true") {
        return;
    }
    let facing = event.state.property(&states, "facing").ok().flatten().map(str::to_owned);
    let p = event.pos;
    for (kind, spot) in fx {
        let random = &mut *event.random;
        let at = place(*spot, facing.as_deref(), &mut || random.next_double());
        let options = match kind {
            Kind::Smoke => ParticleOptions::simple(keys.smoke),
            Kind::Flame => ParticleOptions::simple(keys.flame),
            Kind::Redstone => ParticleOptions::dust(keys.dust, [1.0, 0.0, 0.0], 1.0),
        };
        let centre = [f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.5, f64::from(p[2]) + 0.5];
        let _ = host.add_particle(&options, [centre[0] + at[0], centre[1] + at[1], centre[2] + at[2]], [0.0; 3]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particles_follow_mekanisms_block_types() {
        assert_eq!(effects("mekanism:crusher").map(|v| v.len()), Some(2));
        assert_eq!(effects("mekanism:elite_crushing_factory"), Some(vec![(Kind::Smoke, Spot::Top); 5]));
        assert_eq!(effects("mekanism:teleporter"), None);
        assert_eq!(effects("mekanism:basic_energy_cube"), None);
        assert_eq!(effects("mekanismgenerators:heat_generator").unwrap()[1].0, Kind::Flame);
        // South as is, north half a turn, west and east `yRot(±π/2)` exactly as Mekanism turns them.
        let mut half = || 0.5;
        let south = place(Spot::Face { z: 0.52 }, Some("south"), &mut half);
        assert!((south[0] - 0.0).abs() < 1e-9 && (south[2] - 0.52).abs() < 1e-9);
        let north = place(Spot::Face { z: 0.52 }, Some("north"), &mut half);
        assert!((north[2] + 0.52).abs() < 1e-9);
        let west = place(Spot::Face { z: 0.52 }, Some("west"), &mut half);
        assert!((west[0] - 0.52).abs() < 1e-9 && west[2].abs() < 1e-9);
        let east = place(Spot::Face { z: 0.52 }, Some("east"), &mut half);
        assert!((east[0] + 0.52).abs() < 1e-9);
    }
}
