//! Mekanism's worn models on armour stands (`MekanismArmorLayer`): the MekaSuit with its modules,
//! the jetpack, the scuba tank and the free runners.
//!
//! Horizon runs no mod layers and no render hooks for an armour stand, so `submit_custom_geometry`
//! draws the models over it, in the frame `ArmorStandRenderer` draws in and with the stand's pose on
//! vanilla's own armour models. The suit's parts are the models `mekasuit_stand/*`, each the OBJ
//! objects that are always drawn together.
//!
//! Adapted: the wood under the suit still shows where the suit leaves it bare, and enchanted pieces
//! show no glint (world models have none).

use crate::mekasuit_model::{Look, StandPart};
use mod_api::{ClientHost, EntityRef, EquipmentSlot, HumanoidPart, Identifier, ItemStack, ModelInstance, ModelRef, PartPose};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};

#[path = "generated/mekasuit_stand.rs"]
mod models;
pub(crate) use models::MODELS;

const STAND: &str = "minecraft:armor_stand";
/// How far from the player stands are drawn (`shouldRenderAtSqrDistance`: 64 times the box's mean
/// edge times 4, less at the edges of what a server tracks).
const RANGE: f64 = 160.0;
/// The armour models' layers, from the head down (`ArmorModelSet`).
const LAYERS: [&str; 4] = ["helmet", "chestplate", "leggings", "boots"];

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A turn, a scale and a move: three rows of four, applied to a column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Affine(pub(crate) [f32; 12]);

impl Affine {
    pub(crate) const ONE: Self = Self(mod_api::IDENTITY_TRANSFORM);

    /// `self`, then `o` inside it, as poses stack.
    pub(crate) fn then(self, o: Self) -> Self {
        let (a, b) = (self.0, o.0);
        Self(std::array::from_fn(|i| {
            let (row, col) = (i / 4 * 4, i % 4);
            let turned = a[row] * b[col] + a[row + 1] * b[4 + col] + a[row + 2] * b[8 + col];
            if col == 3 { turned + a[row + 3] } else { turned }
        }))
    }

    pub(crate) fn translate(self, [x, y, z]: [f32; 3]) -> Self {
        self.then(Self([1.0, 0.0, 0.0, x, 0.0, 1.0, 0.0, y, 0.0, 0.0, 1.0, z]))
    }

    pub(crate) fn scale(self, [x, y, z]: [f32; 3]) -> Self {
        self.then(Self([x, 0.0, 0.0, 0.0, 0.0, y, 0.0, 0.0, 0.0, 0.0, z, 0.0]))
    }

    /// A turn of `angle` radians about the unit vector `axis`.
    pub(crate) fn rotate(self, [x, y, z]: [f32; 3], angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        let t = 1.0 - c;
        self.then(Self([
            t * x * x + c,
            t * x * y - s * z,
            t * x * z + s * y,
            0.0,
            t * x * y + s * z,
            t * y * y + c,
            t * y * z - s * x,
            0.0,
            t * x * z - s * y,
            t * y * z + s * x,
            t * z * z + c,
            0.0,
        ]))
    }

    /// `ModelPart.translateAndRotate`.
    pub(crate) fn part(self, p: &PartPose) -> Self {
        self.translate([p.x / 16.0, p.y / 16.0, p.z / 16.0])
            .rotate([0.0, 0.0, 1.0], p.z_rot)
            .rotate([0.0, 1.0, 0.0], p.y_rot)
            .rotate([1.0, 0.0, 0.0], p.x_rot)
            .scale([p.x_scale, p.y_scale, p.z_scale])
    }

    pub(crate) fn apply(self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| self.0[i * 4] * x + self.0[i * 4 + 1] * y + self.0[i * 4 + 2] * z + self.0[i * 4 + 3])
    }
}

/// The model frame of a stand from its feet (`LivingEntityRenderer.submit`): its scale, its turn,
/// the flip and the drop of 1.501.
fn frame(yaw: f32, scale: f32) -> Affine {
    Affine::ONE.scale([scale; 3]).rotate([0.0, 1.0, 0.0], (180.0 - yaw).to_radians()).scale([-1.0, -1.0, 1.0]).translate([0.0, -1.501, 0.0])
}

type Poses = HashMap<(usize, u8), PartPose>;

/// Each armour model's parts at rest, by layer and part: the stand's and the small stand's.
static RESTING: Mutex<Option<[Poses; 2]>> = Mutex::new(None);

const PARTS: [(HumanoidPart, &str); 6] = [
    (HumanoidPart::Head, "head"),
    (HumanoidPart::Body, "body"),
    (HumanoidPart::LeftArm, "left_arm"),
    (HumanoidPart::RightArm, "right_arm"),
    (HumanoidPart::LeftLeg, "left_leg"),
    (HumanoidPart::RightLeg, "right_leg"),
];

fn resting(host: &dyn ClientHost) -> [Poses; 2] {
    ["armor_stand", "armor_stand_small"].map(|model| {
        let mut out = Poses::new();
        for (l, layer) in LAYERS.iter().enumerate() {
            let Some(root) = host.bake_layer(&format!("minecraft:{model}#{layer}")) else { continue };
            for (i, (_, name)) in PARTS.iter().enumerate() {
                if let Some(p) = root.get_child(name) {
                    let mut pose = PartPose::ZERO;
                    (pose.x, pose.y, pose.z) = (p.x, p.y, p.z);
                    (pose.x_scale, pose.y_scale, pose.z_scale) = (p.x_scale, p.y_scale, p.z_scale);
                    out.insert((l, i as u8), pose);
                }
            }
        }
        out
    })
}

/// A part's pose on a stand (`ArmorStandArmorModel.setupAnim`): its place on the armour model of
/// `layer`, turned as the stand is posed.
fn posed(rest: &Poses, layer: usize, on: HumanoidPart, pose: &mod_api::ArmorStandPose) -> Option<PartPose> {
    let i = PARTS.iter().position(|(p, _)| *p == on)?;
    let mut out = *rest.get(&(layer, i as u8))?;
    let turned = [pose.head, pose.body, pose.left_arm, pose.right_arm, pose.left_leg, pose.right_leg][i];
    [out.x_rot, out.y_rot, out.z_rot] = turned.map(f32::to_radians);
    Some(out)
}

/// What a stand near the player wears of Mekanism's.
struct Dressed {
    entity: EntityRef,
    suit: Option<Look>,
    gear: (u8, u8, u8),
}

static DRESSED: Mutex<Vec<Dressed>> = Mutex::new(Vec::new());
/// Where [`draw`] saw each stand, by id.
static SEEN: LazyLock<Mutex<HashMap<u32, crate::balloons::Seen>>> = LazyLock::new(Mutex::default);
static REFS: LazyLock<Mutex<HashMap<&'static str, ModelRef>>> = LazyLock::new(Mutex::default);

/// `standalone_models`.
pub fn standalone_models(event: &mut mod_api::StandaloneModelsEvent<'_>) {
    event.models.extend(MODELS.iter().map(|(m, _)| (*m).to_owned()));
}

/// `model_baking_completed`: the new handles.
pub fn resolve(host: &dyn ClientHost) {
    let assets = host.render_assets();
    let model = |id: &str| assets.model(&Identifier::parse(id).ok()?).ok();
    *lock(&REFS) = MODELS.iter().filter_map(|(id, _)| Some((*id, model(id)?))).collect();
    *lock(&RESTING) = None;
}

/// A snapshot's slots (`EquipmentSlot`'s order).
fn slot_index(slot: EquipmentSlot) -> Option<usize> {
    Some(match slot {
        EquipmentSlot::MainHand => 0,
        EquipmentSlot::OffHand => 1,
        EquipmentSlot::Feet => 2,
        EquipmentSlot::Legs => 3,
        EquipmentSlot::Chest => 4,
        EquipmentSlot::Head => 5,
        _ => return None,
    })
}

/// Looks for dressed stands around the player, five times a second.
pub fn client_tick(host: &dyn ClientHost) {
    let level = host.level(host.dimension());
    let here = host.local_player().and_then(|p| p.entity().position(host));
    let (Some(level), Some(at)) = (level, here) else {
        lock(&DRESSED).clear();
        return;
    };
    static TICKS: AtomicU32 = AtomicU32::new(0);
    if !TICKS.fetch_add(1, Ordering::Relaxed).is_multiple_of(4) {
        return;
    }
    let near = level.entities_in(host, at.map(|v| v - RANGE), at.map(|v| v + RANGE)).unwrap_or_default();
    let stands = near.into_iter().filter(|e| e.kind(host).is_some_and(|k| k.id(host) == STAND));
    *lock(&DRESSED) = stands
        .filter_map(|entity| {
            let worn = host.client_living_snapshot(entity)?.equipment?;
            let equipment = |slot| -> Option<ItemStack> { worn.get(slot_index(slot)?)?.clone() };
            let suit = crate::mekasuit_model::stand_look(host, &equipment);
            let gear = crate::gear_model::look_of(host, &equipment);
            (suit.is_some() || gear.0 != 0 || gear.1 != 0).then_some(Dressed { entity, suit, gear })
        })
        .collect();
}

/// `submit_custom_geometry`.
pub fn draw(host: &dyn ClientHost, event: &mut mod_api::SubmitCustomGeometryEvent<'_>) {
    let dressed = lock(&DRESSED);
    if dressed.is_empty() {
        return;
    }
    let Some(level) = host.level(host.dimension()) else { return };
    let mut resting_poses = lock(&RESTING);
    let resting_poses = resting_poses.get_or_insert_with(|| resting(host));
    let refs = lock(&REFS);
    let (now, partial) = (event.view.game_time, f64::from(event.view.partial_tick));
    let mut seen = lock(&SEEN);
    let mut copies: HashMap<ModelRef, Vec<ModelInstance>> = HashMap::new();
    for d in dressed.iter() {
        let (Some(pose), Some(flags), Some(at)) = (d.entity.armor_stand_pose(host), d.entity.armor_stand_flags(host), d.entity.position(host)) else { continue };
        let step = crate::balloons::Seen::step(seen.get(&d.entity.id()).copied(), now, at);
        seen.insert(d.entity.id(), step);
        let at = step.place(partial);
        // `ArmorStand.getDefaultDimensions`, times the scale attribute; a marker has no size.
        let tall = if flags.small { 0.9875 } else { 1.975 };
        let scale = d.entity.dimensions(host).filter(|s| s[1] > 0.0).map_or(1.0, |s| s[1] / tall) as f32;
        let eye = [at[0], at[1] + tall * 0.9 * f64::from(scale), at[2]].map(|v| v.floor() as i32);
        let bright = |layer, none: i32| level.brightness(host, layer, eye).unwrap_or(none).clamp(0, 15) as u8;
        let light = mod_api::LightCoords::new(bright(mod_api::LightLayer::Block, 0), bright(mod_api::LightLayer::Sky, 15)).unwrap_or(mod_api::LightCoords::FULL_BRIGHT);
        // `ArmorStand.tickHeadTurn`: the body turns with the stand. A client's copy keeps the body's
        // own yaw at 0.
        let base = frame(d.entity.rotation(host).map_or(0.0, |r| r[0]), scale);
        let rest = &resting_poses[usize::from(flags.small)];
        // A small stand is no baby to Mekanism (`ICustomArmor.render`): its model's parts bring
        // their own scale.
        let mut put = |model: Option<ModelRef>, m: Affine, colour: u32, glows: bool| {
            let Some(model) = model else { return };
            let light = if glows { mod_api::LightCoords::FULL_BRIGHT } else { light };
            copies.entry(model).or_default().push(ModelInstance::new(at, m.0, 0xFFFF_FFFF, light, mod_api::Overlay::NONE).with_color(colour));
        };
        if let Some(l) = &d.suit {
            for StandPart { model, at: pos, piece, glows } in crate::mekasuit_model::stand_parts(l.worn, l.modules) {
                let Some(part) = posed(rest, piece, crate::mekasuit_model::part_at(pos), &pose) else { continue };
                let m = crate::mekasuit_model::enter_stand(base.part(&part), pos);
                put(refs.get(MODELS[model].0).copied(), m, if glows { 0xFFFF_FFFF } else { 0xFF00_0000 | l.colours[piece] }, glows);
            }
            if let Some(body) = posed(rest, 1, HumanoidPart::Body, &pose).filter(|_| l.has_modulator()) {
                let body = base.part(&body);
                for (m, colour) in crate::mekasuit_model::stand_bolts(d.entity.id(), now as f64 + partial, body) {
                    put(crate::mekasuit_model::white(), m, colour, true);
                }
                put(crate::mekasuit_model::glass(), crate::mekasuit_model::enter_stand(body, 1), 0xFE_FF_FF_FF, false);
            }
        }
        let gear = |on| posed(rest, if on == HumanoidPart::Body { 1 } else { 3 }, on, &pose).map(|p| base.part(&p));
        for (model, m) in crate::gear_model::stand_parts(d.gear, gear) {
            put(Some(model), m, 0xFFFF_FFFF, false);
        }
    }
    seen.retain(|_, s| s.tick == now);
    for (model, copies) in copies {
        let _ = event.draw.draw_model_instances(model, &copies);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    #[test]
    fn a_stand_facing_south_has_its_models_upright_and_facing_south() {
        let m = frame(0.0, 1.0);
        // The model frame: +y down from 1.501 up, the front to -z, the entity's left to +x.
        assert!(close(m.apply([0.0, 1.501, 0.0]), [0.0; 3]), "{:?}", m.apply([0.0, 1.501, 0.0]));
        assert!(close(m.apply([0.0, 0.0, -1.0]), [0.0, 1.501, 1.0]), "{:?}", m.apply([0.0, 0.0, -1.0]));
        assert!(close(m.apply([1.0, 0.0, 0.0]), [1.0, 1.501, 0.0]), "{:?}", m.apply([1.0, 0.0, 0.0]));
    }

    #[test]
    fn poses_stack_as_a_pose_stack_does() {
        let mut p = PartPose::ZERO;
        (p.x, p.z_rot, p.x_scale, p.y_scale, p.z_scale) = (16.0, std::f32::consts::FRAC_PI_2, 2.0, 2.0, 2.0);
        assert!(close(Affine::ONE.part(&p).apply([1.0, 0.0, 0.0]), [1.0, 2.0, 0.0]));
    }

    #[test]
    fn every_generated_model_is_in_the_assets() {
        for (id, _) in MODELS {
            let (ns, path) = id.split_once(':').unwrap();
            assert!(std::path::Path::new(&format!("assets/{ns}/models/{path}.json")).exists(), "{id}");
        }
    }
}
