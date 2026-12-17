//! Mekanism for Horizon: the native half of the port.
//!
//! The data half (blocks, items, recipes, models, textures...) lives in `assets/` and `data/`,
//! generated from Mekanism's own files by `tools/convert.py`.
use mod_api::{self, Hooks};

#[derive(Default)]
struct Mekanism;

#[mod_api::horizon_mod]
impl Hooks for Mekanism {}
