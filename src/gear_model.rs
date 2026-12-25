//! The jetpack, scuba tank and free runners as worn (`MekCustomArmorRenderProperties`,
//! `ChestArmor`, `FreeRunnerArmor`): their own item models drawn on the body as a layer on the
//! renderers of players and the humanoid mobs that wear armour, as `mekasuit_model.rs` draws the
//! MekaSuit (which also hides the cape under a chest piece).
//!
//! The jetpack (plain or armoured) and the scuba tank are their item model (`ItemDisplayContext.NONE`)
//! on the body: moved by the body's pose, then 0.3 down and 0.145 back, scaled 1.02 and flipped
//! (the scuba tank 0.41 down, 0.28 back, unscaled), from the item's centre. The free runners are
//! `item/left_free_runner` and `item/right_free_runner` (or their armoured models) on each leg:
//! moved by the leg's pose, then (-0.65 or -0.375, 1, 0.525), scaled 1.02 and flipped. Enchanted
//! gear shows the glint. On a baby the gear is scaled by its age scale and sits higher.
//!
//! Horizon refuses layers on armour stands: `stand_model.rs` draws these over them.

use mod_api::{EquipmentSlot, HumanoidPart, ModelRef, PartPose, Tag};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const CHEST: &str = "mekanism:gear_chest";
const FEET: &str = "mekanism:gear_feet";
const FOIL: &str = "mekanism:gear_foil";

/// The chest items and the model each draws (`ChestArmor.JETPACK`, `SCUBA_TANK`), with whether
/// it is a jetpack.
const CHEST_ITEMS: [(&str, &str, bool); 3] = [
    ("mekanism:jetpack", "mekanism:item/jetpack", true),
    ("mekanism:jetpack_armored", "mekanism:item/jetpack_armored", true),
    ("mekanism:scuba_tank", "mekanism:item/scuba_tank", false),
];
/// The feet items and their left and right models (`MekanismModelCache`).
const FEET_ITEMS: [(&str, &str, &str); 2] = [
    ("mekanism:free_runners", "mekanism:item/left_free_runner", "mekanism:item/right_free_runner"),
    ("mekanism:free_runners_armored", "mekanism:item/left_free_runner_armored", "mekanism:item/right_free_runner_armored"),
];

fn model_ids() -> Vec<&'static str> {
    let mut out: Vec<&str> = CHEST_ITEMS.iter().map(|c| c.1).collect();
    for (_, l, r) in FEET_ITEMS {
        out.extend([l, r]);
    }
    out
}

/// Whether `id` is a chest piece too thick for a cape to lie over.
pub(crate) fn is_chest_gear(id: &str) -> bool {
    CHEST_ITEMS.iter().any(|c| c.0 == id)
}

/// Where the chest piece goes from the body (`ChestArmor.render`), a baby's after its scaling.
fn chest_offset(jetpack: bool, baby: bool) -> [f32; 3] {
    match (jetpack, baby) {
        (true, false) => [0.0, 0.3, 0.145],
        (true, true) => [0.0, -0.05, 0.145],
        (false, false) => [0.0, 0.41, 0.28],
        (false, true) => [0.0, 0.0, 0.28],
    }
}

static MODELS: Mutex<Option<HashMap<&'static str, ModelRef>>> = Mutex::new(None);

pub fn standalone_models(event: &mut mod_api::StandaloneModelsEvent<'_>) {
    event.models.extend(model_ids().into_iter().map(str::to_owned));
}

pub fn resolve(host: &dyn mod_api::ClientHost) {
    let assets = host.render_assets();
    let map = model_ids()
        .into_iter()
        .filter_map(|id| Some((id, assets.model(&mod_api::Identifier::parse(id).ok()?).ok()?)))
        .collect();
    *MODELS.lock().unwrap_or_else(|e| e.into_inner()) = Some(map);
}

fn model(id: &str) -> Option<ModelRef> {
    MODELS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(id).copied()
}

/// `ModelPart.translateAndRotate`: the part's offset (texels), then its turn (`rotationZYX`),
/// then its scale.
pub fn apply_pose(draw: &mut dyn mod_api::BlockEntityDrawContext, p: &PartPose) {
    draw.translate([p.x / 16.0, p.y / 16.0, p.z / 16.0]);
    for (axis, angle) in [([0.0, 0.0, 1.0], p.z_rot), ([0.0, 1.0, 0.0], p.y_rot), ([1.0, 0.0, 0.0], p.x_rot)] {
        if angle != 0.0 {
            draw.rotate_about(axis, angle.to_degrees(), [0.0; 3]);
        }
    }
    if (p.x_scale, p.y_scale, p.z_scale) != (1.0, 1.0, 1.0) {
        draw.scale([p.x_scale, p.y_scale, p.z_scale]);
    }
}

/// What the wearer's frame needs: which chest and feet gear (index + 1, 0 for none) and their
/// foil (bit 0 chest, bit 1 feet).
fn look(host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef) -> (u8, u8, u8) {
    look_of(host, &|slot| crate::worn::equipment(host, entity, slot))
}

pub(crate) fn look_of(host: &dyn mod_api::ClientHost, equipment: &dyn Fn(EquipmentSlot) -> Option<mod_api::ItemStack>) -> (u8, u8, u8) {
    let mut out = (0, 0, 0);
    if let Some(s) = equipment(EquipmentSlot::Chest) {
        let id = s.item().id(host);
        if let Some(i) = CHEST_ITEMS.iter().position(|c| c.0 == id) {
            out.0 = i as u8 + 1;
            out.2 |= u8::from(crate::mekasuit_model::has_foil(&s));
        }
    }
    if let Some(s) = equipment(EquipmentSlot::Feet) {
        let id = s.item().id(host);
        if let Some(i) = FEET_ITEMS.iter().position(|c| c.0 == id) {
            out.1 = i as u8 + 1;
            out.2 |= u8::from(crate::mekasuit_model::has_foil(&s)) << 1;
        }
    }
    out
}

struct Worn;

/// The models of a stand's gear `(chest, feet, _)` and where each goes, as `Layer` draws them;
/// `posed` gives a part's posed frame.
pub(crate) fn stand_parts(
    (chest, feet, _): (u8, u8, u8),
    baby: Option<f32>,
    posed: impl Fn(HumanoidPart) -> Option<crate::stand_model::Affine>,
) -> Vec<(ModelRef, crate::stand_model::Affine)> {
    let mut out = Vec::new();
    let aged = |m: crate::stand_model::Affine| baby.map_or(m, |s| m.scale([s; 3]));
    if let Some((_, id, jetpack)) = CHEST_ITEMS.get(usize::from(chest).wrapping_sub(1))
        && let (Some(model), Some(body)) = (model(id), posed(HumanoidPart::Body))
    {
        let m = aged(body).translate(chest_offset(*jetpack, baby.is_some()));
        let m = if *jetpack { m.scale([1.02, -1.02, -1.02]) } else { m.scale([1.0, -1.0, -1.0]) };
        out.push((model, m.translate([-0.5; 3])));
    }
    if let Some((_, left, right)) = FEET_ITEMS.get(usize::from(feet).wrapping_sub(1)) {
        for (part, id, xo) in [(HumanoidPart::LeftLeg, left, -0.65), (HumanoidPart::RightLeg, right, -0.375)] {
            let (Some(model), Some(leg)) = (model(id), posed(part)) else { continue };
            let m = if baby.is_some() { aged(leg).translate([0.0, -0.2, 0.0]) } else { leg };
            out.push((model, m.translate([xo, 1.0, 0.525]).scale([1.02, -1.02, -1.02])));
        }
    }
    out
}

impl mod_api::EntityRenderStateModifier for Worn {
    fn modify(&self, host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef, values: &mut mod_api::EntityRenderStateValues) -> Result<(), String> {
        let (chest, feet, foil) = look(host, entity);
        for (key, v) in [(CHEST, chest), (FEET, feet), (FOIL, foil)] {
            if chest == 0 && feet == 0 {
                values.remove(key);
            } else {
                values.set(key, Tag::Byte(v as i8));
            }
        }
        Ok(())
    }
}

struct Layer;

impl mod_api::EntityRenderLayer for Layer {
    fn submit(&self, entity: &mod_api::EntityRenderState, parts: Option<&mod_api::PosedParts>, draw: &mut dyn mod_api::BlockEntityDrawContext) -> Result<(), String> {
        let byte = |key: &str| match entity.values.get(key) {
            Some(Tag::Byte(b)) => *b as u8,
            _ => 0,
        };
        let (chest, feet, foil) = (byte(CHEST), byte(FEET), byte(FOIL));
        if chest == 0 && feet == 0 {
            return Ok(());
        }
        let Some(parts) = parts else { return Ok(()) };
        if !draw.model_frame() {
            return Ok(());
        }
        let baby = entity.living.as_ref().filter(|s| s.is_baby).map(|s| s.age_scale);
        if let Some((_, id, jetpack)) = CHEST_ITEMS.get(usize::from(chest).wrapping_sub(1))
            && let Some(m) = model(id)
            && let Some(body) = parts.get(HumanoidPart::Body).filter(|b| b.visible)
        {
            draw.push();
            apply_pose(draw, &body.pose);
            if let Some(scale) = baby {
                draw.scale([scale; 3]);
            }
            draw.translate(chest_offset(*jetpack, baby.is_some()));
            if *jetpack {
                draw.scale([1.02, -1.02, -1.02]);
            } else {
                draw.scale([1.0, -1.0, -1.0]);
            }
            // `ItemStackRenderState`: an item model is drawn about its centre.
            draw.translate([-0.5, -0.5, -0.5]);
            draw.set_glint(foil & 1 != 0);
            let _ = draw.model(m, 0xFFFF_FFFF);
            draw.pop();
        }
        if let Some((_, left, right)) = FEET_ITEMS.get(usize::from(feet).wrapping_sub(1)) {
            for (part, id, xo) in [(HumanoidPart::LeftLeg, left, -0.65), (HumanoidPart::RightLeg, right, -0.375)] {
                let (Some(m), Some(leg)) = (model(id), parts.get(part).filter(|l| l.visible)) else { continue };
                draw.push();
                apply_pose(draw, &leg.pose);
                if let Some(scale) = baby {
                    draw.scale([scale; 3]);
                    draw.translate([0.0, -0.2, 0.0]);
                }
                draw.translate([xo, 1.0, 0.525]);
                draw.scale([1.02, -1.02, -1.02]);
                draw.set_glint(foil & 2 != 0);
                let _ = draw.model(m, 0xFFFF_FFFF);
                draw.pop();
            }
        }
        draw.set_glint(false);
        Ok(())
    }
}

pub fn register_layers(event: &mut mod_api::RegisterEntityLayersEvent<'_>) {
    for model in [mod_api::PlayerModel::Wide, mod_api::PlayerModel::Slim] {
        let _ = event.layers.add(mod_api::LayerTarget::Player(model), Arc::new(Layer));
    }
    for kind in crate::mekasuit_model::MOBS {
        if crate::mekasuit_model::wears_armour(&*event.layers, kind) {
            let _ = event.layers.add(mod_api::LayerTarget::Entity(kind.to_owned()), Arc::new(Layer));
        }
    }
}

pub fn register_modifiers(event: &mut mod_api::RegisterEntityRenderStateModifiersEvent<'_>) {
    event.modifiers.register("minecraft:player".to_owned(), Arc::new(Worn));
    for kind in crate::mekasuit_model::MOBS {
        event.modifiers.register(kind.to_owned(), Arc::new(Worn));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_gear_model_is_listed_once() {
        let ids = model_ids();
        assert_eq!(ids.len(), 7);
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len());
    }

    #[test]
    fn chest_gear_sits_on_the_back() {
        assert!(is_chest_gear("mekanism:jetpack_armored") && is_chest_gear("mekanism:scuba_tank"));
        assert!(!is_chest_gear("mekanism:free_runners"));
        assert_eq!(chest_offset(true, false), [0.0, 0.3, 0.145]);
        assert_eq!(chest_offset(false, true), [0.0, 0.0, 0.28]);
    }
}
