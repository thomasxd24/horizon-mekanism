//! The baby mobs' own models and textures (`BabySkeletonModel`, `BabyBoggedModel`,
//! `BabyCreeperModel`, `BabyEndermanModel` and the `Baby*Renderer`s).
//!
//! The game draws a baby type as its template: the adult model at half size. Its renderer stays,
//! since it also draws the held bow, the armour, a creeper's charge and swelling and an enderman's
//! block, none of which a renderer of ours could read. Only the body changes:
//!
//! - [`pre`] leaves the vanilla model's parts out of the frame;
//! - [`posed`] notes how vanilla posed them (so ours walks, aims and stares the same) and moves
//!   the arms, armour and charge to where the baby's parts are;
//! - [`Body`], a layer, draws Mekanism's model in that pose.
//!
//! Adapted: a swelling baby creeper grows but doesn't flash white (a layer has no overlay), the
//! hurt overlay is a red tint, the armour is the adult's fitted to the small body, and the
//! enderman's block keeps vanilla's half-size place.

use mod_api::{BlockEntityDrawContext, CubeDeformation, CubeListBuilder, EntityRenderState, LayerDefinition, MeshDefinition, ModelPart, PartPose, PosedParts};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// The model's root over the feet, in texels (`translate(0, -1.501, 0)`).
const ROOT: f32 = 24.016;
/// How much smaller the game draws a baby of a type without a baby model.
const HALF: f32 = 0.5;
/// `MeshTransformer.scaling(1.2F)` of the baby wither skeleton.
const WITHER: f32 = 1.2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Family {
    Skeleton,
    Creeper,
    Enderman,
}

impl Family {
    /// The vanilla model's top parts.
    fn parts(self) -> &'static [&'static str] {
        match self {
            Family::Creeper => &["head", "body", "right_hind_leg", "left_hind_leg", "right_front_leg", "left_front_leg"],
            _ => &["head", "body", "right_arm", "left_arm", "right_leg", "left_leg"],
        }
    }
}

/// Each baby's type, model family and texture (`getTextureLocation`).
const LOOKS: [(&str, Family, &str); 7] = [
    ("mekanismadditions:baby_bogged", Family::Skeleton, "mekanismadditions:entity/baby/skeleton/bogged"),
    ("mekanismadditions:baby_creeper", Family::Creeper, "mekanismadditions:entity/baby/creeper/creeper"),
    ("mekanismadditions:baby_enderman", Family::Enderman, "mekanismadditions:entity/baby/enderman/enderman"),
    ("mekanismadditions:baby_parched", Family::Skeleton, "mekanismadditions:entity/baby/skeleton/parched"),
    ("mekanismadditions:baby_skeleton", Family::Skeleton, "mekanismadditions:entity/baby/skeleton/skeleton"),
    ("mekanismadditions:baby_stray", Family::Skeleton, "mekanismadditions:entity/baby/skeleton/stray"),
    ("mekanismadditions:baby_wither_skeleton", Family::Skeleton, "mekanismadditions:entity/baby/skeleton/wither_skeleton"),
];
const BOGGED: usize = 0;
const ENDERMAN: usize = 2;
const PARCHED: usize = 3;
const STRAY: usize = 5;
const WITHER_SKELETON: usize = 6;
const EYES: &str = "mekanismadditions:entity/baby/enderman/enderman_eyes";

fn boxed(u: i32, v: i32, origin: [f32; 3], size: [f32; 3]) -> CubeListBuilder {
    CubeListBuilder::create().tex_offs(u, v).add_box(origin, size)
}

/// `createDefaultSkeletonMesh` and what each skeleton adds to it.
fn skeleton(look: usize) -> LayerDefinition {
    let mut mesh = MeshDefinition::new();
    let root = mesh.root();
    let head = mesh.add_or_replace_child(root, "head", boxed(0, 0, [-3.0, -8.0, -3.0], [6.0; 3]), PartPose::offset(0.0, 17.0, 0.0));
    let body = mesh.add_or_replace_child(root, "body", boxed(8, 12, [-2.0, 0.0, -1.0], [4.0, 5.0, 2.0]), PartPose::offset(0.0, 15.0, 0.0));
    mesh.add_or_replace_child(root, "right_arm", boxed(24, 12, [0.0, -2.0, -0.5], [1.0, 5.0, 1.0]), PartPose::offset(-3.0, 17.0, 0.0));
    mesh.add_or_replace_child(root, "left_arm", boxed(20, 12, [-1.0, -2.0, -0.5], [1.0, 5.0, 1.0]), PartPose::offset(3.0, 17.0, 0.0));
    mesh.add_or_replace_child(root, "right_leg", boxed(0, 12, [-0.5, 0.0, -0.5], [1.0, 4.0, 1.0]), PartPose::offset(-1.0, 20.0, 0.0));
    mesh.add_or_replace_child(root, "left_leg", boxed(4, 12, [-0.5, 0.0, -0.5], [1.0, 4.0, 1.0]), PartPose::offset(1.0, 20.0, 0.0));
    let over = |u, v, origin, size, grow| CubeListBuilder::create().tex_offs(u, v).add_box_with(origin, size, CubeDeformation::new(grow));
    match look {
        BOGGED => {
            let mushrooms = boxed(18, 0, [-1.5, -1.5, 0.0], [3.0, 3.0, 0.0]).tex_offs(18, -3).add_box([0.0, -1.5, -1.5], [0.0, 3.0, 3.0]);
            mesh.add_or_replace_child(head, "mushrooms", mushrooms, PartPose::offset_and_rotation(1.5, -9.25, 1.5, 0.0, -std::f32::consts::FRAC_PI_4, 0.0));
        }
        PARCHED => {
            mesh.add_or_replace_child(head, "wrap", over(24, 0, [-3.0, -15.0, -3.0], [6.0; 3], 0.25), PartPose::offset(0.0, 7.0, 0.0));
            mesh.add_or_replace_child(body, "wrap", over(28, 12, [-2.0, -4.0, -1.0], [4.0, 2.0, 2.0], 0.025), PartPose::offset(0.0, 9.0, 0.0));
        }
        STRAY => {
            mesh.add_or_replace_child(body, "skirt", over(18, 1, [-2.0, -4.0, -1.0], [4.0, 3.0, 2.0], 0.025), PartPose::offset(0.0, 9.0, 0.0));
        }
        _ => {}
    }
    LayerDefinition::create(mesh, if look == PARCHED { 64 } else { 32 }, 32)
}

/// `BabyCreeperModel.createBodyLayer`.
fn creeper() -> LayerDefinition {
    let mut mesh = MeshDefinition::new();
    let root = mesh.root();
    mesh.add_or_replace_child(root, "head", boxed(0, 0, [-3.0, -8.0, -3.0], [6.0; 3]), PartPose::offset(0.0, 16.0, 0.0));
    mesh.add_or_replace_child(root, "body", boxed(0, 12, [-4.0, 0.0, -2.0], [4.0, 6.0, 2.0]), PartPose::offset(2.0, 14.0, 1.0));
    for (name, u, v, x, z) in [("right_hind_leg", 16, 18, 0.0, 3.0), ("left_hind_leg", 16, 12, 2.0, 3.0), ("right_front_leg", 0, 20, 0.0, -1.0), ("left_front_leg", 8, 20, 2.0, -1.0)] {
        mesh.add_or_replace_child(root, name, boxed(u, v, [-2.0, 0.0, -2.0], [2.0, 4.0, 2.0]), PartPose::offset(x, 20.0, z));
    }
    LayerDefinition::create(mesh, 32, 32)
}

/// `BabyEndermanModel.createBodyLayer`, its boxes grown by `grow` (the eyes lie just over it).
fn enderman(grow: f32) -> LayerDefinition {
    let mut mesh = MeshDefinition::new();
    let root = mesh.root();
    let part = |u, v, origin, size, by| CubeListBuilder::create().tex_offs(u, v).add_box_with(origin, size, CubeDeformation::new(by + grow));
    let limb = [2.0, 15.0, 2.0];
    let at = [-1.0, 0.0, -1.0];
    let head = mesh.add_or_replace_child(root, "head", part(0, 0, [-4.0, -8.0, -4.0], [6.0; 3], 0.0), PartPose::offset(1.0, 4.0, 1.0));
    mesh.add_or_replace_child(head, "hat", part(24, 0, [-4.0, -8.0, -4.0], [6.0; 3], -0.5), PartPose::ZERO);
    mesh.add_or_replace_child(root, "body", part(0, 12, [-4.0, 0.0, -2.0], [6.0, 8.0, 4.0], 0.0), PartPose::offset(1.0, 1.0, 0.0));
    mesh.add_or_replace_child(root, "right_arm", part(20, 12, at, limb, 0.0), PartPose::offset(-4.0, 2.0, 0.0));
    mesh.add_or_replace_child(root, "left_arm", CubeListBuilder::create().tex_offs(28, 12).mirror().add_box_with(at, limb, CubeDeformation::new(grow)), PartPose::offset(4.0, 2.0, 0.0));
    mesh.add_or_replace_child(root, "right_leg", part(36, 12, at, limb, 0.0), PartPose::offset(-2.0, 9.0, 0.0));
    mesh.add_or_replace_child(root, "left_leg", CubeListBuilder::create().tex_offs(44, 12).mirror().add_box_with(at, limb, CubeDeformation::new(grow)), PartPose::offset(2.0, 9.0, 0.0));
    LayerDefinition::create(mesh, 64, 32)
}

/// The baked models by `LOOKS`' index, the enderman's eyes last.
fn models() -> &'static [Mutex<ModelPart>] {
    static MODELS: OnceLock<Vec<Mutex<ModelPart>>> = OnceLock::new();
    MODELS.get_or_init(|| {
        let bodies = LOOKS.iter().enumerate().map(|(i, (_, family, _))| match family {
            Family::Skeleton => skeleton(i),
            Family::Creeper => creeper(),
            Family::Enderman => enderman(0.0),
        });
        bodies.chain([enderman(0.01)]).map(|l| Mutex::new(l.bake_root())).collect()
    })
}

/// How vanilla posed one entity's model this frame.
#[derive(Default)]
struct Seen {
    look: usize,
    invisible: bool,
    /// The clothing layer drew: a bogged that isn't sheared.
    clothed: bool,
    /// Each part's pose with its position as the move from its bind pose.
    moves: Vec<(String, PartPose)>,
}

static SEEN: Mutex<Option<HashMap<u32, Seen>>> = Mutex::new(None);

fn look_of(kind: &str) -> Option<usize> {
    LOOKS.iter().position(|(k, _, _)| *k == kind)
}

/// Hides the vanilla body of a baby (`render_living_pre`).
pub fn pre(host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderLivingPreEvent<'_>) {
    let Some(look) = look_of(event.entity.kind) else { return };
    let id = event.entity.id;
    let invisible = host.entity(id).and_then(|e| e.is_invisible(host)).unwrap_or(false);
    let mut seen = SEEN.lock().unwrap();
    let seen = seen.get_or_insert_default();
    if seen.len() > 1024 {
        seen.clear();
    }
    seen.insert(id, Seen { look, invisible, ..Default::default() });
    for part in LOOKS[look].1.parts() {
        let _ = event.hidden.hide_named(part);
    }
}

/// `v` turned as `ModelPart.translateAndRotate` turns a part's children: about x, then y, then z.
fn turn(p: &PartPose, [x, y, z]: [f32; 3]) -> [f32; 3] {
    let (s, c) = p.x_rot.sin_cos();
    let (y, z) = (y * c - z * s, y * s + z * c);
    let (s, c) = p.y_rot.sin_cos();
    let (x, z) = (x * c + z * s, z * c - x * s);
    let (s, c) = p.z_rot.sin_cos();
    [x * c - y * s, x * s + y * c, z]
}

/// A pose in the baby's full-size model as one in the half-size frame vanilla draws in.
fn in_half_frame(mut p: PartPose) -> PartPose {
    let up = 1.0 / HALF;
    (p.x, p.y, p.z) = (p.x * up, p.y * up - ROOT * (up - 1.0), p.z * up);
    (p.x_scale, p.y_scale, p.z_scale) = (p.x_scale * up, p.y_scale * up, p.z_scale * up);
    p
}

type Box3 = ([f32; 3], [f32; 3]);

/// The adult's box of a part and the baby's it is fitted to, for armour and a creeper's charge.
/// The baby's limbs are a texel thick, their armour two.
fn fitted(family: Family, part: &str) -> Option<(Box3, Box3)> {
    const HEAD: Box3 = ([-4.0, -8.0, -4.0], [8.0, 8.0, 8.0]);
    const BODY: Box3 = ([-4.0, 0.0, -2.0], [8.0, 12.0, 4.0]);
    const SMALL_HEAD: Box3 = ([-3.0, -8.0, -3.0], [6.0, 6.0, 6.0]);
    Some(match (family, part) {
        (Family::Enderman, _) => return None,
        (_, "head") => (HEAD, SMALL_HEAD),
        (Family::Creeper, "body") => (BODY, ([-4.0, 0.0, -2.0], [4.0, 6.0, 2.0])),
        (Family::Creeper, leg) if leg.ends_with("_leg") => (([-2.0, 0.0, -2.0], [4.0, 6.0, 4.0]), ([-2.0, 0.0, -2.0], [2.0, 4.0, 2.0])),
        (Family::Skeleton, "body") => (BODY, ([-2.0, 0.0, -1.0], [4.0, 5.0, 2.0])),
        (Family::Skeleton, "right_arm") => (([-3.0, -2.0, -2.0], [4.0, 12.0, 4.0]), ([-0.5, -2.0, -1.0], [2.0, 5.0, 2.0])),
        (Family::Skeleton, "left_arm") => (([-1.0, -2.0, -2.0], [4.0, 12.0, 4.0]), ([-1.5, -2.0, -1.0], [2.0, 5.0, 2.0])),
        (Family::Skeleton, "right_leg" | "left_leg") => (([-2.0, 0.0, -2.0], [4.0, 12.0, 4.0]), ([-1.0, 0.0, -1.0], [2.0, 4.0, 2.0])),
        _ => return None,
    })
}

/// The pose that puts the adult's box over the baby's, for a baby part posed at `p`.
fn fit(mut p: PartPose, (adult, baby): (Box3, Box3)) -> PartPose {
    let ratio: [f32; 3] = std::array::from_fn(|i| baby.1[i] / adult.1[i]);
    let shift = turn(&p, std::array::from_fn(|i| baby.0[i] - ratio[i] * adult.0[i]));
    (p.x, p.y, p.z) = (p.x + shift[0], p.y + shift[1], p.z + shift[2]);
    [p.x_scale, p.y_scale, p.z_scale] = ratio;
    p
}

/// A baby part's pose: its own place, moved and turned as vanilla moved the adult's. An attack
/// swings the arms about the body by half as much (`ageScale`), and `BabyEndermanModel.setupAnim`
/// opens the head two texels less.
fn follow(family: Family, name: &str, bind: PartPose, moved: PartPose) -> PartPose {
    let by = if name.ends_with("_arm") { HALF } else { 1.0 };
    let less = match (family, name) {
        (Family::Enderman, "head") if moved.y <= -4.0 => 2.0,
        (Family::Enderman, "hat") if moved.y >= 4.0 => -2.0,
        _ => 0.0,
    };
    PartPose::offset_and_rotation(bind.x + moved.x * by, bind.y + moved.y * by + less, bind.z + moved.z * by, moved.x_rot, moved.y_rot, moved.z_rot)
}

/// `living_model_posed`: notes the body's pose, and puts what else is drawn on it in place.
pub fn posed(event: &mut mod_api::LivingModelPosedEvent<'_>) {
    let mut seen = SEEN.lock().unwrap();
    let Some(seen) = seen.as_mut().and_then(|s| s.get_mut(&event.entity.id)) else { return };
    let (_, family, _) = LOOKS[seen.look];
    if event.layer.ends_with("#outer") {
        // The stray's and bogged's clothing is part of the baby's texture.
        seen.clothed = true;
        for i in 0..event.model.len() {
            if let Some(mut p) = event.model.pose(i) {
                (p.x_scale, p.y_scale, p.z_scale) = (0.0, 0.0, 0.0);
                event.model.set_pose(i, p);
            }
        }
        return;
    }
    let body = event.layer.ends_with("#main");
    if body {
        seen.moves = (0..event.model.len())
            .filter_map(|i| {
                let (mut p, from) = (event.model.pose(i)?, event.model.initial_pose(i)?);
                (p.x, p.y, p.z) = (p.x - from.x, p.y - from.y, p.z - from.z);
                Some((event.model.name(i)?.to_owned(), p))
            })
            .collect();
    }
    let model = models()[seen.look].lock().unwrap();
    for name in family.parts() {
        let (Some(part), Some((_, moved))) = (model.get_child(name), seen.moves.iter().find(|(n, _)| n == name)) else { continue };
        let pose = follow(family, name, part.initial_pose(), *moved);
        if !body {
            if let Some(boxes) = fitted(family, name) {
                event.model.set_pose_by_name(name, in_half_frame(fit(pose, boxes)));
            }
        } else if family == Family::Skeleton && name.ends_with("_arm") {
            // `translateToHand`: a bow at its full size in the small hand, without the texel
            // vanilla moves a skeleton's arm by.
            let mut hand = in_half_frame(pose);
            hand.x += if *name == "right_arm" { -1.0 } else { 1.0 };
            event.model.set_pose_by_name(name, hand);
        }
    }
}

struct Body(usize);

impl mod_api::EntityRenderLayer for Body {
    fn submit(&self, entity: &EntityRenderState, _: Option<&PosedParts>, draw: &mut dyn BlockEntityDrawContext) -> Result<(), String> {
        let (_, family, sprite) = LOOKS[self.0];
        let seen = SEEN.lock().unwrap();
        let Some(seen) = seen.as_ref().and_then(|s| s.get(&entity.id)) else { return Ok(()) };
        if seen.invisible || seen.look != self.0 {
            return Ok(());
        }
        draw.model_frame();
        let up = 1.0 / HALF * if self.0 == WITHER_SKELETON { WITHER } else { 1.0 };
        draw.translate([0.0, ROOT / 16.0, 0.0]);
        draw.scale([up; 3]);
        draw.translate([0.0, -ROOT / 16.0, 0.0]);
        // `hasRedOverlay`: three tenths red.
        let tint = if entity.living.as_ref().is_some_and(|l| l.has_red_overlay) { 0xFF_B2_B2 } else { 0xFF_FF_FF };
        let mut model = models()[self.0].lock().unwrap();
        pose_model(&mut model, family, seen);
        draw.model_part(&model, sprite, tint);
        if self.0 == ENDERMAN {
            // `BabyEndermanEyesLayer`.
            let mut eyes = models()[LOOKS.len()].lock().unwrap();
            pose_model(&mut eyes, family, seen);
            draw.unlit(true);
            draw.model_part(&eyes, EYES, 0xFF_FF_FF);
            draw.unlit(false);
        }
        Ok(())
    }
}

/// `setupAnim`, from what vanilla did to its own model.
fn pose_model(model: &mut ModelPart, family: Family, seen: &Seen) {
    let moved = |name: &str| seen.moves.iter().find(|(n, _)| n == name).map(|(_, p)| *p);
    for name in family.parts() {
        let Some(part) = model.get_child_mut(name) else { continue };
        if let Some(m) = moved(name) {
            part.load_pose(follow(family, name, part.initial_pose(), m));
        }
        if let Some(hat) = part.get_child_mut("hat")
            && let Some(m) = moved("hat")
        {
            hat.load_pose(follow(family, "hat", hat.initial_pose(), m));
        }
        if let Some(mushrooms) = part.get_child_mut("mushrooms") {
            mushrooms.visible = seen.clothed;
        }
    }
}

pub fn register_layers(event: &mut mod_api::RegisterEntityLayersEvent<'_>) {
    for (i, (kind, _, _)) in LOOKS.iter().enumerate() {
        if let Err(why) = event.layers.add(mod_api::LayerTarget::Entity((*kind).to_owned()), Arc::new(Body(i))) {
            eprintln!("[mekanism] no baby model for {kind}: {why}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
    }

    /// A point of a part posed at `p`, in the model.
    fn place(p: &PartPose, v: [f32; 3]) -> [f32; 3] {
        let t = turn(p, [v[0] * p.x_scale, v[1] * p.y_scale, v[2] * p.z_scale]);
        [t[0] + p.x, t[1] + p.y, t[2] + p.z]
    }

    /// What the half-size frame makes of a point.
    fn halved([x, y, z]: [f32; 3]) -> [f32; 3] {
        [x * HALF, (y - ROOT) * HALF + ROOT, z * HALF]
    }

    #[test]
    fn every_baby_has_a_model_with_its_parts() {
        assert!(LOOKS.iter().map(|(k, _, _)| *k).eq(crate::baby_mobs::BABIES.iter().map(|(_, b)| *b)));
        assert_eq!(models().len(), 8);
        for (i, (kind, family, _)) in LOOKS.iter().enumerate() {
            let model = models()[i].lock().unwrap();
            for part in family.parts() {
                assert!(model.get_child(part).is_some(), "{kind} {part}");
            }
        }
        assert!(models()[BOGGED].lock().unwrap().get_child("head").unwrap().get_child("mushrooms").is_some());
    }

    #[test]
    fn armour_covers_the_turned_baby_head() {
        let head = PartPose::offset_and_rotation(0.0, 17.0, 0.0, 0.4, -0.7, 0.2);
        let boxes = fitted(Family::Skeleton, "head").unwrap();
        let worn = in_half_frame(fit(head, boxes));
        let (adult, baby) = boxes;
        assert!(close(halved(place(&worn, adult.0)), place(&head, baby.0)));
        let far = |b: Box3| std::array::from_fn(|i| b.0[i] + b.1[i]);
        assert!(close(halved(place(&worn, far(adult))), place(&head, far(baby))));
    }

    #[test]
    fn a_staring_enderman_opens_its_head_three_texels() {
        let up = follow(Family::Enderman, "head", PartPose::offset(1.0, 4.0, 1.0), PartPose::offset(0.0, -5.0, 0.0));
        assert_eq!(up.y, 1.0);
        let hat = follow(Family::Enderman, "hat", PartPose::ZERO, PartPose::offset(0.0, 5.0, 0.0));
        assert_eq!(hat.y, 3.0);
    }
}
