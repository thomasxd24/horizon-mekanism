//! Mekanism for Horizon: the native half of the port.
//!
//! The data half (blocks, items, recipes, models, textures...) lives in `assets/` and `data/`,
//! generated from Mekanism's own files by `tools/convert.py`. This crate adds what the data can't
//! say: the recipe types and components Mekanism's data uses, which way blocks face when placed,
//! and the machines themselves (energy, processing, chemicals, upgrades, menus and screens).

// Struct literals of game types end with `..Default::default()` so a field a later game build
// adds doesn't break the mod (`cargo horizon-mod check` asks for it).
#![allow(clippy::needless_update)]

pub mod chemical;
pub mod energy;
pub mod machine;
pub mod recipe;
mod generated {
    include!("generated/tables.rs");
}
mod facing;
mod machines;
pub mod power;

use mod_api::{ComponentTypesEvent, Hooks, HostSide, Registrar, RegistrationContext, TagsUpdatedEvent};

#[derive(Default)]
struct Mekanism;

#[mod_api::horizon_mod]
impl Hooks for Mekanism {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        // Mekanism's recipe types: registered so their recipes load; the machines read the
        // JSON themselves (`recipe.rs`). Each type is its own serializer, as in Mekanism.
        for kind in generated::RECIPE_TYPES {
            r.register_recipe_type(kind);
            r.register_raw_recipe_serializer(kind, kind);
        }
        facing::register(r);
        machines::register(r);
        power::register(r);
    }

    fn component_types(&self, _: &RegistrationContext, event: &mut ComponentTypesEvent<'_>) {
        for id in generated::COMPONENT_TYPES {
            if !event.types.iter().any(|t| t == id) {
                event.types.push(id.to_string());
            }
        }
    }

    fn tags_updated(&self, host: HostSide<'_>, _: &mut TagsUpdatedEvent) {
        if let HostSide::Server(host) = host {
            machines::load_recipes(host);
        }
    }
}
