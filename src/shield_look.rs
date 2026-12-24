//! Banner patterns on Mekanism's shields (`RenderMekanismShieldItem`): the material's shield,
//! then the base colour and each pattern over its plate, tinted by their dyes.
//!
//! Adapted: a special renderer answers models, not geometry, so each pattern is a model of the
//! plate (tools/convert.py `shield_patterns`), a little thicker than the one under it. Plain
//! shields stay an ordinary item model, whose glint the game draws.

use mod_api::{ClientHost, Compound, ItemStack, SpecialModelPart, SpecialModelRenderer, Tag};

/// The special model type tools/convert.py writes for a decorated shield.
const KIND: &str = "mekanismtools:shield";
/// Vanilla draws at most this many patterns (`BannerRenderer.MAX_PATTERNS`).
const MAX_PATTERNS: usize = 16;
/// The middle of the plate's thickness in blocks (its model goes from 1 to 2 texels).
const PLATE_MIDDLE: f32 = 1.5 / 16.0;
/// How much thicker each layer is than the last.
const LAYER: f32 = 0.02;

/// Vanilla's patterns, those tools/convert.py makes a model for (`SHIELD_PATTERNS`).
pub const PATTERNS: [&str; 43] = [
    "base", "border", "bricks", "circle", "creeper", "cross", "curly_border", "diagonal_left", "diagonal_right", "diagonal_up_left",
    "diagonal_up_right", "flow", "flower", "globe", "gradient", "gradient_up", "guster", "half_horizontal", "half_horizontal_bottom",
    "half_vertical", "half_vertical_right", "mojang", "piglin", "rhombus", "skull", "small_stripes", "square_bottom_left",
    "square_bottom_right", "square_top_left", "square_top_right", "straight_cross", "stripe_bottom", "stripe_center", "stripe_downleft",
    "stripe_downright", "stripe_left", "stripe_middle", "stripe_right", "stripe_top", "triangle_bottom", "triangle_top", "triangles_bottom",
    "triangles_top",
];

/// `DyeColor.getTextureDiffuseColor`, opaque.
pub fn dye(name: &str) -> u32 {
    0xFF00_0000
        | match name {
            "orange" => 0xF9_80_1D,
            "magenta" => 0xC7_4E_BD,
            "light_blue" => 0x3A_B3_DA,
            "yellow" => 0xFE_D8_3D,
            "lime" => 0x80_C7_1F,
            "pink" => 0xF3_8B_AA,
            "gray" => 0x47_4F_52,
            "light_gray" => 0x9D_9D_97,
            "cyan" => 0x16_9C_9C,
            "purple" => 0x89_32_B8,
            "blue" => 0x3C_44_AA,
            "brown" => 0x835432,
            "green" => 0x5E7C16,
            "red" => 0xB0_2E_26,
            "black" => 0x1D_1D_21,
            _ => 0xF9_FF_FE,
        }
}

fn text(tag: Option<&Tag>) -> Option<String> {
    match tag {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// The layers over a shield with `components`: pattern and tint, the base colour first (white
/// without one).
pub fn layers(components: Option<&Compound>) -> Vec<(&'static str, u32)> {
    let get = |key: &str| components.and_then(|c| c.get(&key.into()));
    let base = text(get("minecraft:base_color")).unwrap_or_default();
    let mut out = vec![("base", dye(&base))];
    if let Some(Tag::List(list)) = get("minecraft:banner_patterns") {
        for layer in list.iter().take(MAX_PATTERNS) {
            let Tag::Compound(layer) = layer else { continue };
            let id = text(layer.get(&"pattern".into())).unwrap_or_default();
            let id = id.strip_prefix("minecraft:").unwrap_or(&id);
            if let Some(pattern) = PATTERNS.iter().find(|p| **p == id) {
                out.push((pattern, dye(&text(layer.get(&"color".into())).unwrap_or_default())));
            }
        }
    }
    out
}

struct ShieldItem;

impl SpecialModelRenderer for ShieldItem {
    fn extract(&self, _: &dyn ClientHost, stack: &ItemStack, config: &Tag) -> Result<Vec<SpecialModelPart>, String> {
        let shield = match config {
            Tag::Compound(c) => text(c.get(&"shield".into())),
            _ => None,
        };
        let mut parts = vec![SpecialModelPart::new(shield.ok_or("no `shield` model")?)];
        for (i, (pattern, tint)) in layers(stack.components().map(|c| c.as_nbt())).into_iter().enumerate() {
            let scale = 1.0 + LAYER * (i + 1) as f32;
            let mut part = SpecialModelPart::new(format!("mekanismtools:item/shield/pattern/{pattern}"))
                .with_transform([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, scale, PLATE_MIDDLE * (1.0 - scale)]);
            part.tints = vec![tint];
            parts.push(part);
        }
        Ok(parts)
    }
}

/// `register_special_model_renderer`.
pub fn register_special(event: &mut mod_api::RegisterSpecialModelRendererEvent<'_>) {
    event.renderers.register(KIND.into(), std::sync::Arc::new(ShieldItem));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_banner_gives_its_colour_then_its_patterns() {
        assert_eq!(layers(None), [("base", 0xFFF9_FFFE)]);
        let mut creeper = Compound::new();
        creeper.insert("pattern".into(), Tag::String("minecraft:creeper".into()));
        creeper.insert("color".into(), Tag::String("lime".into()));
        let mut unknown = Compound::new();
        unknown.insert("pattern".into(), Tag::String("other:sun".into()));
        let mut c = Compound::new();
        c.insert("minecraft:base_color".into(), Tag::String("black".into()));
        c.insert("minecraft:banner_patterns".into(), Tag::List(vec![Tag::Compound(creeper), Tag::Compound(unknown)]));
        assert_eq!(layers(Some(&c)), [("base", 0xFF1D_1D21), ("creeper", 0xFF80_C71F)]);
    }

    #[test]
    fn every_pattern_has_its_model() {
        for p in PATTERNS {
            let path = format!("{}/assets/mekanismtools/models/item/shield/pattern/{p}.json", env!("CARGO_MANIFEST_DIR"));
            assert!(std::path::Path::new(&path).is_file(), "{path}");
        }
    }
}
