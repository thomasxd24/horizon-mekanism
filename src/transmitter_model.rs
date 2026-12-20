//! Transmitter models: Mekanism's own OBJ arms, chosen per side from the block entity
//! (`TransmitterBlockStateModel`, `Transmitter.getVisualConnectionStatus`).
//!
//! The converter writes one model per OBJ group (`<side><STATUS>`, the others hidden) under
//! `block/transmitter_gen/<name>/`, plus the transporters' glass. The blockstate draws the core's
//! cap on each side that isn't joined. The joined sides depend on the configurator's mode, which
//! lives in the block entity, so this renderer draws them: the plain arm (`NORMAL`), the push or
//! pull arm toward a block that isn't a transmitter, or the cap for a side set to none. Painted
//! transporters get Mekanism's glass over every side, tinted with the paint.

use crate::transporters::{connections, Connection, COLORS, SIDE_NAMES};
use mod_api::{BlockEntitySubmitEvent, ClientHost, Compound, Direction, Identifier, ModelRef, TerrainModelOptions};
use std::collections::HashMap;
use std::sync::Mutex;

/// Mekanism's `VisualConnectionStatus` without the contiguous variants, as its OBJ names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    None,
    Normal,
    Push,
    Pull,
}

impl Status {
    pub const ALL: [Status; 4] = [Status::None, Status::Normal, Status::Push, Status::Pull];

    fn name(self) -> &'static str {
        match self {
            Status::None => "none",
            Status::Normal => "normal",
            Status::Push => "push",
            Status::Pull => "pull",
        }
    }
}

/// What a side shows (`getVisualConnectionStatus`): the cap when it isn't joined or is set to
/// none, the plain arm toward another transmitter, else its mode's arm.
pub fn status(joined: bool, mode: Connection, toward_transmitter: bool) -> Status {
    match (joined, mode) {
        (false, _) | (true, Connection::None) => Status::None,
        _ if toward_transmitter => Status::Normal,
        (true, Connection::Push) => Status::Push,
        (true, Connection::Pull) => Status::Pull,
        (true, Connection::Normal) => Status::Normal,
    }
}

/// Every transmitter block (`mekanism:` ids) and whether it has Mekanism's glass.
pub fn transmitters() -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for tier in ["basic", "advanced", "elite", "ultimate"] {
        for kind in ["universal_cable", "mechanical_pipe", "pressurized_tube", "thermodynamic_conductor"] {
            out.push((format!("mekanism:{tier}_{kind}"), false));
        }
        out.push((format!("mekanism:{tier}_logistical_transporter"), true));
    }
    out.push(("mekanism:restrictive_transporter".into(), false));
    out.push(("mekanism:diversion_transporter".into(), false));
    out
}

/// The model id of `block`'s `side` in `status` (`glass` for the glass part).
pub fn model_id(block: &str, side: usize, status: Status, glass: bool) -> String {
    let (ns, name) = block.split_once(':').unwrap_or(("mekanism", block));
    let prefix = if glass { "glass_" } else { "" };
    format!("{ns}:block/transmitter_gen/{name}/{prefix}{}_{}", SIDE_NAMES[side], status.name())
}

fn all_model_ids() -> Vec<String> {
    let mut out = Vec::new();
    for (block, glass) in transmitters() {
        for side in 0..6 {
            for status in Status::ALL {
                out.push(model_id(&block, side, status, false));
                if glass {
                    out.push(model_id(&block, side, status, true));
                }
            }
        }
    }
    out
}

static MODELS: Mutex<Option<HashMap<String, ModelRef>>> = Mutex::new(None);

/// `standalone_models`: every part model, baked once per resource load.
pub fn standalone_models(event: &mut mod_api::StandaloneModelsEvent<'_>) {
    event.models.extend(all_model_ids());
}

/// `model_baking_completed`: the new handles (a reload invalidates the old ones).
pub fn resolve(host: &dyn ClientHost) {
    let assets = host.render_assets();
    let mut map = HashMap::new();
    for id in all_model_ids() {
        if let Ok(parsed) = Identifier::parse(&id)
            && let Ok(model) = assets.model(&parsed)
        {
            map.insert(id, model);
        }
    }
    *MODELS.lock().unwrap_or_else(|e| e.into_inner()) = Some(map);
}

/// What clients need of a transmitter's block entity: its side modes.
pub fn update_tag(nbt: &Compound) -> Compound {
    let mut tag = Compound::new();
    if let Some(c) = nbt.get(&"connections".into()) {
        tag.insert("connections".into(), c.clone());
    }
    tag
}

fn is_transmitter(id: &str) -> bool {
    transmitters().iter().any(|(b, _)| b == id)
}

/// Draws the joined sides' arms (and, painted `color`, the glass) of the transmitter in `event`.
/// Returns whether all of it was drawn, so the caller may `keep` it.
pub fn submit(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>, color: Option<u8>) -> bool {
    let guard = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(models) = guard.as_ref() else { return false };
    let states = mod_api::HostBlockStates::block_states(host);
    let modes = connections(&event.entity.nbt);
    let level = host.client_session().client_level();
    let glass = color.filter(|_| transmitters().iter().any(|(b, g)| *g && b == event.block));
    let mut complete = true;
    for (i, side) in Direction::ALL.into_iter().enumerate() {
        let joined = event.state.property(&states, SIDE_NAMES[i]).ok().flatten() == Some("true");
        let near = side.normal();
        let at = [event.pos[0] + near[0], event.pos[1] + near[1], event.pos[2] + near[2]];
        let toward = joined && level.and_then(|l| l.block(host, at)).is_some_and(|b| is_transmitter(&b.id(host)));
        let shown = status(joined, modes[i], toward);
        if joined {
            match models.get(&model_id(event.block, i, shown, false)) {
                Some(model) => complete &= event.draw.terrain_model(*model, TerrainModelOptions::default()).is_ok(),
                None => complete = false,
            }
        }
        if let Some(c) = glass {
            let argb = 0xFE00_0000 | COLORS[usize::from(c)].1;
            match models.get(&model_id(event.block, i, shown, true)) {
                Some(model) => complete &= event.draw.terrain_model_colored(*model, TerrainModelOptions::default(), argb).is_ok(),
                None => complete = false,
            }
        }
    }
    complete
}

/// The `block_entity_update_tag` and `block_entity_submit` of a transmitter that draws nothing
/// else (cables, pipes, tubes, conductors).
pub fn submit_kept(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
    if submit(host, event, None) {
        event.draw.keep();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::Tag;

    fn connections_tag(modes: &[Connection; 6]) -> Tag {
        Tag::ByteArray(modes.iter().map(|c| *c as u8).collect())
    }

    #[test]
    fn sides_show_mekanisms_visual_status() {
        // Not joined: the cap, whatever the mode.
        assert_eq!(status(false, Connection::Push, false), Status::None);
        // Joined but set to none: the cap too.
        assert_eq!(status(true, Connection::None, false), Status::None);
        // Toward a machine: the mode's arm.
        assert_eq!(status(true, Connection::Push, false), Status::Push);
        assert_eq!(status(true, Connection::Pull, false), Status::Pull);
        assert_eq!(status(true, Connection::Normal, false), Status::Normal);
        // Toward another transmitter: always the plain arm.
        assert_eq!(status(true, Connection::Pull, true), Status::Normal);
    }

    #[test]
    fn model_ids_follow_the_converter() {
        assert_eq!(model_id("mekanism:basic_universal_cable", 5, Status::Push, false), "mekanism:block/transmitter_gen/basic_universal_cable/east_push");
        assert_eq!(model_id("mekanism:elite_logistical_transporter", 1, Status::None, true), "mekanism:block/transmitter_gen/elite_logistical_transporter/glass_up_none");
        let all = transmitters();
        assert_eq!(all.len(), 22);
        assert_eq!(all.iter().filter(|(_, g)| *g).count(), 4);
        // 22 × 6 × 4 parts plus the glass of 4 × 6 × 4.
        assert_eq!(all_model_ids().len(), 22 * 24 + 4 * 24);
    }

    #[test]
    fn every_part_model_was_converted() {
        for id in all_model_ids() {
            let (ns, path) = id.split_once(':').unwrap();
            let file = format!("{}/assets/{ns}/models/{path}.json", env!("CARGO_MANIFEST_DIR"));
            assert!(std::path::Path::new(&file).exists(), "{file}");
        }
    }

    #[test]
    fn update_tags_carry_the_modes() {
        let mut nbt = Compound::new();
        nbt.insert("connections".into(), connections_tag(&[Connection::Push, Connection::Pull, Connection::None, Connection::Normal, Connection::Normal, Connection::Normal]));
        nbt.insert("energy".into(), Tag::Int(5));
        let tag = update_tag(&nbt);
        assert_eq!(connections(&tag)[..3], [Connection::Push, Connection::Pull, Connection::None]);
        assert!(!tag.contains_key(&"energy".into()));
    }
}
