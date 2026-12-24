//! The ore veins' and salt's placement, by `WorldConfig` (`mekanism.common.world`): whether a vein
//! generates (`DisableableFeaturePlacement`), how many a chunk gets (`ConfigurableConstantInt`)
//! and at what heights (`ConfigurableHeightRange`, `ConfigurableHeightProvider`).
//!
//! They are placement modifiers of the placed features (`tools/convert.py`, `fix_worldgen`) in
//! the place of vanilla's `count` and `height_range`, and draw the same random numbers, so with
//! Mekanism's defaults a seed gives the same ores as before. Each names its vein; a change
//! counts for chunks generated afterwards.
//!
//! Adapted: the size and air exposure of a vein and the size of the salt disks are written in
//! the features (`minecraft:ore`, `minecraft:disk`), so those options aren't settings.

use crate::config::{OreVein, world};
use mod_api::feature::RandomSource;
use mod_api::{DatapackField, DatapackFieldKind, DatapackValue, FeatureError, PlacementModifierContext, PlacementModifierType, Registrar};

const SALT: &str = "salt";

fn vein(name: &str) -> Option<&'static OreVein> {
    world::VEINS.iter().find(|v| v.feature == name)
}

/// `shouldGenerate`: the ore's switch and the vein's, or the salt's.
fn generates(name: &str) -> bool {
    match vein(name) {
        Some(v) => v.ore_generates.get() && v.generates.get(),
        None => name != SALT || world::SALT_GENERATES.get(),
    }
}

fn per_chunk(name: &str) -> usize {
    vein(name).map_or(&world::SALT_PER_CHUNK, |v| &v.per_chunk).get() as usize
}

/// `ConfigurableVerticalAnchor.resolveY`: `kind` is an index into `ANCHORS`.
fn resolve(kind: usize, value: i32, min_y: i32, max_y: i32) -> i32 {
    match kind {
        0 => value,
        1 => min_y.saturating_add(value),
        // `genDepth - 1 + minY` is the highest block.
        _ => max_y.saturating_sub(value),
    }
}

/// `ConfigurableHeightProvider.sample`; the trapezoid is vanilla's `TrapezoidHeight`.
fn sample(random: &mut dyn RandomSource, uniform: bool, plateau: i32, min: i32, max: i32) -> i32 {
    if min > max {
        return min;
    }
    let range = max - min;
    if uniform || plateau >= range {
        return random.next_int_between_inclusive(min, max);
    }
    let plateau_start = (range - plateau) / 2;
    let plateau_end = range - plateau_start;
    min + random.next_int_between_inclusive(0, plateau_end) + random.next_int_between_inclusive(0, plateau_start)
}

fn name(context: &dyn PlacementModifierContext) -> String {
    match context.config().get("vein") {
        Some(DatapackValue::Text(name)) => name.clone(),
        _ => String::new(),
    }
}

struct Disableable;

impl PlacementModifierType for Disableable {
    fn positions(&self, context: &mut dyn PlacementModifierContext, origin: [i32; 3]) -> Result<Vec<[i32; 3]>, FeatureError> {
        Ok(if generates(&name(context)) { vec![origin] } else { Vec::new() })
    }
}

struct Count;

impl PlacementModifierType for Count {
    fn positions(&self, context: &mut dyn PlacementModifierContext, origin: [i32; 3]) -> Result<Vec<[i32; 3]>, FeatureError> {
        Ok(vec![origin; per_chunk(&name(context))])
    }
}

struct Height;

impl PlacementModifierType for Height {
    fn positions(&self, context: &mut dyn PlacementModifierContext, origin: [i32; 3]) -> Result<Vec<[i32; 3]>, FeatureError> {
        let (Some(v), Some(low), Some(high)) = (vein(&name(context)), context.min_y(), context.max_y()) else { return Ok(Vec::new()) };
        let min = resolve(v.min.0.get(), v.min.1.get() as i32, low, high);
        let max = resolve(v.max.0.get(), v.max.1.get() as i32, low, high);
        let y = sample(context.random(), v.shape.get() == 1, v.plateau.get() as i32, min, max);
        Ok(vec![[origin[0], y, origin[2]]])
    }
}

pub fn register(r: &mut dyn Registrar) {
    let fields = || vec![DatapackField::required("vein", DatapackFieldKind::Text { max_len: 64 })];
    r.register_placement_modifier_type("mekanism:disableable", fields(), Disableable);
    r.register_placement_modifier_type("mekanism:configurable_count", fields(), Count);
    r.register_placement_modifier_type("mekanism:configurable_height", fields(), Height);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every placed feature of the data names a vein the config has, once per modifier.
    #[test]
    fn placed_features_name_the_configs_veins() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/worldgen/placed_feature");
        let mut seen = std::collections::BTreeSet::new();
        for file in std::fs::read_dir(dir).unwrap() {
            let file = file.unwrap();
            let text: String = std::fs::read_to_string(file.path()).unwrap().split_whitespace().collect();
            let stem = file.file_name().to_string_lossy().replace(".json", "").replace("_retrogen", "");
            let vein_name = stem.trim_start_matches("ice_cave_");
            let salt = vein_name == SALT;
            assert!(salt || vein(vein_name).is_some(), "{stem}");
            assert_eq!(text.matches(&format!("\"vein\":\"{vein_name}\"")).count(), if salt { 2 } else { 3 }, "{stem}");
            seen.insert(vein_name.to_owned());
        }
        assert_eq!(seen.len(), world::VEINS.len() + 1);
    }

    #[test]
    fn anchors_and_defaults() {
        assert_eq!([0, 1, 2].map(|k| resolve(k, 8, -64, 319)), [8, -56, 311]);
        assert!(generates("ore_tin_large") && generates(SALT));
        assert_eq!((per_chunk("ore_tin_large"), per_chunk(SALT)), (12, 2));
        let v = vein("ore_tin_large").unwrap();
        assert_eq!((v.min.1.get(), v.max.1.get(), v.shape.get()), (-32, 72, 0));
    }

    struct Top(Vec<i32>);
    impl RandomSource for Top {
        fn next_int(&mut self) -> i32 {
            0
        }
        fn next_int_bound(&mut self, bound: i32) -> i32 {
            self.0.push(bound);
            bound - 1
        }
        fn next_long(&mut self) -> i64 {
            0
        }
        fn next_boolean(&mut self) -> bool {
            false
        }
        fn next_float(&mut self) -> f32 {
            0.0
        }
        fn next_double(&mut self) -> f64 {
            0.0
        }
        fn next_gaussian(&mut self) -> f64 {
            0.0
        }
    }

    /// The bounds vanilla's `TrapezoidHeight` and `UniformHeight` draw with, in their order.
    #[test]
    fn heights_draw_as_vanilla_does() {
        let mut r = Top(Vec::new());
        assert_eq!(sample(&mut r, false, 0, -32, 72), 72);
        assert_eq!(r.0, [53, 53]);
        let mut r = Top(Vec::new());
        assert_eq!(sample(&mut r, false, 5, 0, 10), 10);
        assert_eq!(r.0, [9, 3]);
        let mut r = Top(Vec::new());
        assert_eq!(sample(&mut r, true, 0, 0, 10), 10);
        assert_eq!(r.0, [11]);
        assert_eq!(sample(&mut r, false, 0, 5, 4), 5, "an empty range is its lowest");
    }
}
