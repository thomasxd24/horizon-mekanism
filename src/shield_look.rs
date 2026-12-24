//! Banner patterns on Mekanism's shields (`RenderMekanismShieldItem`): the material's shield,
//! then the base colour and each pattern over its plate, tinted by their dyes.
//!
//! Adapted: a special renderer answers models, not geometry, so each pattern is a model of the
//! plate (tools/convert.py `shield_patterns`), a little thicker than the one under it. Plain
//! shields stay an ordinary item model, whose glint the game draws. Mekanism draws the glint of
//! an enchanted one once over all of it (`patternedShieldGlint`); a special renderer can't, so
//! there each layer is an item stack of its own that carries the enchantments, and the game
//! draws its glint: the undecorated shield, then each pattern's item model.

use mod_api::{ClientHost, Compound, ItemDisplayContext, ItemStack, SpecialModelPart, SpecialModelRenderer, Tag};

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

/// The components of a glinting layer: the shield's without its banner, and for a pattern its
/// item model and tint.
pub fn glinting(components: Option<&Compound>, pattern: Option<(&str, u32)>) -> Compound {
    let mut c = components.cloned().unwrap_or_default();
    for banner in ["minecraft:base_color", "minecraft:banner_patterns"] {
        c.remove(&banner.into());
    }
    if let Some((pattern, tint)) = pattern {
        c.insert("minecraft:item_model".into(), Tag::String(format!("mekanismtools:shield_pattern/{pattern}").as_str().into()));
        let mut data = Compound::new();
        data.insert("colors".into(), Tag::List(vec![Tag::Int(tint as i32)]));
        c.insert("minecraft:custom_model_data".into(), Tag::Compound(data));
    }
    c
}

/// A layer `scale` times as thick about the plate's middle; `centred` for a stack, which is
/// placed by its centre.
pub fn thicker(scale: f32, centred: bool) -> [f32; 12] {
    let c = if centred { 0.5 } else { 0.0 };
    [1.0, 0.0, 0.0, c, 0.0, 1.0, 0.0, c, 0.0, 0.0, scale, PLATE_MIDDLE * (1.0 - scale) + c * scale]
}

/// The parts of an enchanted shield.
fn glinting_parts(stack: &ItemStack, components: Option<&Compound>) -> Result<Vec<SpecialModelPart>, String> {
    let part = |pattern: Option<(&str, u32)>, scale: f32| -> Result<SpecialModelPart, String> {
        let mut layer = stack.clone();
        layer.set_components(glinting(components, pattern)).map_err(|e| format!("{e:?}"))?;
        Ok(SpecialModelPart::stack(layer, ItemDisplayContext::None).with_transform(thicker(scale, true)))
    };
    let mut parts = vec![part(None, 1.0)?];
    for (i, layer) in layers(components).into_iter().enumerate() {
        parts.push(part(Some(layer), 1.0 + LAYER * (i + 1) as f32)?);
    }
    Ok(parts)
}

impl SpecialModelRenderer for ShieldItem {
    fn extract(&self, host: &dyn ClientHost, stack: &ItemStack, config: &Tag) -> Result<Vec<SpecialModelPart>, String> {
        let components = stack.components().map(|c| c.as_nbt());
        if mod_api::ItemResource::of(stack).foil(host) {
            return glinting_parts(stack, components);
        }
        let shield = match config {
            Tag::Compound(c) => text(c.get(&"shield".into())),
            _ => None,
        };
        let mut parts = vec![SpecialModelPart::new(shield.ok_or("no `shield` model")?)];
        for (i, (pattern, tint)) in layers(components).into_iter().enumerate() {
            let scale = 1.0 + LAYER * (i + 1) as f32;
            let mut part = SpecialModelPart::new(format!("mekanismtools:item/shield/pattern/{pattern}"))
                .with_transform(thicker(scale, false));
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
    fn glinting_layers_keep_the_enchantments_and_drop_the_banner() {
        let mut c = Compound::new();
        c.insert("minecraft:base_color".into(), Tag::String("black".into()));
        c.insert("minecraft:banner_patterns".into(), Tag::List(vec![]));
        c.insert("minecraft:enchantments".into(), Tag::Compound(Compound::new()));
        let base = glinting(Some(&c), None);
        assert_eq!(base.len(), 1);
        assert!(base.contains_key(&"minecraft:enchantments".into()));
        let layer = glinting(Some(&c), Some(("creeper", 0xFF80_C71F)));
        assert_eq!(text(layer.get(&"minecraft:item_model".into())).as_deref(), Some("mekanismtools:shield_pattern/creeper"));
        assert_eq!(layer.len(), 3);
        // A centred stack's plate middle lands where a model's does.
        let (model, stack) = (thicker(1.5, false), thicker(1.5, true));
        let at = |t: [f32; 12], z: f32| t[10] * z + t[11];
        assert!((at(model, PLATE_MIDDLE) - PLATE_MIDDLE).abs() < 1e-6);
        assert!((at(stack, PLATE_MIDDLE - 0.5) - PLATE_MIDDLE).abs() < 1e-6);
    }

    #[test]
    fn every_pattern_has_its_model() {
        for p in PATTERNS {
            let path = format!("{}/assets/mekanismtools/models/item/shield/pattern/{p}.json", env!("CARGO_MANIFEST_DIR"));
            assert!(std::path::Path::new(&path).is_file(), "{path}");
            let path = format!("{}/assets/mekanismtools/items/shield_pattern/{p}.json", env!("CARGO_MANIFEST_DIR"));
            assert!(std::path::Path::new(&path).is_file(), "{path}");
        }
    }
}
