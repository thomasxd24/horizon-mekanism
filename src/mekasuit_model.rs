//! The MekaSuit's body model (`MekaSuitArmor`): Mekanism's own OBJ model of the suit
//! (`models/entity/mekasuit.obj`), drawn on a player over each worn piece as a layer on the
//! player renderers, each of its parts following the humanoid part it belongs to.
//!
//! Each OBJ object names its piece (`helmet`, `chest`, `leggings`, `boots`) and the body part it
//! sits on (`head`, `body`, `left_arm`, `right_arm`, `left_leg`, `right_leg`, `ModelPos`). Parts
//! starting `excl_` show only while the piece next to it (`adjacentType`: helmet and chest,
//! leggings and boots) isn't worn; parts starting `shared_` are drawn by one of the two when both
//! are worn (the one of lower `EquipmentSlot` ordinal skips them). `_led` parts glow.
//!
//! Adapted: the modules' own models (`mekasuit_modules.obj`: jetpack, elytra, solar helmet...),
//! the Meka-Tool arm overrides, the colour modulation unit's tint, the gravitational modulator's
//! bolts, the glint and the first-person arm aren't drawn; a baby isn't scaled down; only players
//! show it (Mekanism: any humanoid wearing it).

use mod_api::{EquipmentSlot, HumanoidPart, ModelPart, ModelPolygon, ModelVertex, PartPose, Tag};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

const OBJ: &str = include_str!("../assets/mekanism/models/entity/mekasuit.obj");
/// The render-state value: which pieces are worn, a bit each (head, chest, legs, feet).
const WORN: &str = "mekanism:mekasuit_worn";

/// `ICustomArmor` slots, with the piece name in part names, the adjacent slot, and the
/// `EquipmentSlot` ordinal (feet 2, legs 3, chest 4, head 5).
const PIECES: [(&str, usize, u8); 4] = [("helmet", 1, 5), ("chest", 0, 4), ("leggings", 3, 3), ("boots", 2, 2)];
const SLOTS: [EquipmentSlot; 4] = [EquipmentSlot::Head, EquipmentSlot::Chest, EquipmentSlot::Legs, EquipmentSlot::Feet];
const ITEMS: [&str; 4] = ["mekanism:mekasuit_helmet", "mekanism:mekasuit_bodyarmor", "mekanism:mekasuit_pants", "mekanism:mekasuit_boots"];

/// `ModelPos`: the humanoid part and where its pivot sits in the OBJ, in texels of the model
/// frame (`BASE_TRANSLATION` and the arm and leg offsets).
const POS: [(&str, HumanoidPart, [f32; 3]); 6] = [
    ("head", HumanoidPart::Head, [0.0, 0.0, 0.0]),
    ("body", HumanoidPart::Body, [0.0, 0.0, 0.0]),
    ("left_arm", HumanoidPart::LeftArm, [5.0, 2.0, 0.0]),
    ("right_arm", HumanoidPart::RightArm, [-5.0, 2.0, 0.0]),
    ("left_leg", HumanoidPart::LeftLeg, [2.0, 12.0, 0.0]),
    ("right_leg", HumanoidPart::RightLeg, [-2.0, 12.0, 0.0]),
];

/// The OBJ's materials and their sprites (`mekasuit.json`).
fn sprite(material: &str) -> &'static str {
    match material.trim_end_matches("_led") {
        "player" => "mekanism:entity/armor/mekasuit_player",
        "helmet" => "mekanism:entity/armor/mekasuit_armor_helmet",
        "exoskeleton" => "mekanism:entity/armor/mekasuit_armor_exoskeleton",
        _ => "mekanism:entity/armor/mekasuit_armor_body",
    }
}

/// A quad's corners: position and texture coordinates.
pub type Quad = [([f32; 3], [f32; 2]); 4];

/// One OBJ object: its name and its quads by material.
pub struct Object {
    pub name: String,
    pub quads: Vec<(String, Quad)>,
}

/// Reads the OBJ's objects (quads only, `flip_v`).
pub fn parse(obj: &str) -> Vec<Object> {
    let mut v: Vec<[f32; 3]> = Vec::new();
    let mut vt: Vec<[f32; 2]> = Vec::new();
    let mut out: Vec<Object> = Vec::new();
    let mut material = String::new();
    for line in obj.lines() {
        let mut it = line.split_whitespace();
        let nums = |it: std::str::SplitWhitespace<'_>| it.filter_map(|s| s.parse::<f32>().ok()).collect::<Vec<_>>();
        match it.next() {
            Some("v") => {
                let n = nums(it);
                if n.len() >= 3 {
                    v.push([n[0], n[1], n[2]]);
                }
            }
            Some("vt") => {
                let n = nums(it);
                if n.len() >= 2 {
                    vt.push([n[0], 1.0 - n[1]]);
                }
            }
            Some("o") => out.push(Object { name: it.next().unwrap_or_default().to_owned(), quads: Vec::new() }),
            Some("usemtl") => material = it.next().unwrap_or_default().to_owned(),
            Some("f") => {
                let corners: Vec<([f32; 3], [f32; 2])> = it
                    .filter_map(|c| {
                        let mut i = c.split('/');
                        let p = v.get(i.next()?.parse::<usize>().ok()?.checked_sub(1)?)?;
                        let t = i.next().and_then(|s| s.parse::<usize>().ok()).and_then(|n| vt.get(n.checked_sub(1)?)).copied().unwrap_or([0.0, 0.0]);
                        Some((*p, t))
                    })
                    .collect();
                if let (Ok(q), Some(o)) = (<[_; 4]>::try_from(corners), out.last_mut()) {
                    o.quads.push((material.clone(), q));
                }
            }
            _ => {}
        }
    }
    out
}

/// An OBJ point (blocks, y up, feet at 0) in the model frame, in texels (+y down, the root
/// 24 texels above the feet, the entity's left at +x).
pub fn to_model([x, y, z]: [f32; 3]) -> [f32; 3] {
    [-16.0 * x, 24.0 - 16.0 * y, 16.0 * z]
}

/// Which `ModelPos` a part name is on.
fn pos_of(name: &str) -> Option<usize> {
    POS.iter().position(|(k, _, _)| name.contains(k))
}

/// Whether `piece` (index in `PIECES`) draws part `name`, with `worn` pieces on
/// (`createQuads`).
pub fn draws(piece: usize, name: &str, worn: u8) -> bool {
    let (word, adjacent, ordinal) = PIECES[piece];
    if !name.contains(word) {
        return false;
    }
    let adjacent_worn = worn & (1 << adjacent) != 0;
    if name.starts_with("excl_") {
        return !adjacent_worn;
    }
    !(name.starts_with("shared_") && adjacent_worn && PIECES[adjacent].2 > ordinal)
}

/// A drawable part: the humanoid part it follows, its sprite, whether it glows, and its quads.
struct Piece {
    on: HumanoidPart,
    sprite: &'static str,
    glows: bool,
    part: ModelPart,
}

fn build(objects: &[Object], worn: u8) -> Vec<Piece> {
    let mut groups: HashMap<(usize, &'static str, bool), Vec<ModelPolygon>> = HashMap::new();
    for piece in 0..4 {
        if worn & (1 << piece) == 0 {
            continue;
        }
        for o in objects.iter().filter(|o| draws(piece, &o.name, worn)) {
            let Some(at) = pos_of(&o.name) else { continue };
            let pivot = POS[at].2;
            for (material, quad) in &o.quads {
                let verts = quad.map(|(p, t)| {
                    let m = to_model(p);
                    ModelVertex::new([m[0] - pivot[0], m[1] - pivot[1], m[2] - pivot[2]], t[0], t[1])
                });
                let [a, b, c] = [verts[0].pos, verts[1].pos, verts[2].pos];
                let (u, w) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
                let n = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
                let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
                let key = (at, sprite(material), material.ends_with("_led") || o.name.contains("_led"));
                groups.entry(key).or_default().push(ModelPolygon::new(verts, n.map(|c| c / len)));
            }
        }
    }
    let mut out: Vec<Piece> = groups
        .into_iter()
        .map(|((at, sprite, glows), polygons)| Piece { on: POS[at].1, sprite, glows, part: ModelPart::new(polygons, Vec::new(), PartPose::ZERO) })
        .collect();
    out.sort_by_key(|p| (p.on as usize, p.sprite, p.glows));
    out
}

static OBJECTS: OnceLock<Vec<Object>> = OnceLock::new();
/// Built parts by worn pieces.
type Built = Arc<Mutex<Vec<Piece>>>;
static BUILT: Mutex<Option<HashMap<u8, Built>>> = Mutex::new(None);

fn built(worn: u8) -> Built {
    let mut b = BUILT.lock().unwrap();
    b.get_or_insert_with(HashMap::new)
        .entry(worn)
        .or_insert_with(|| Arc::new(Mutex::new(build(OBJECTS.get_or_init(|| parse(OBJ)), worn))))
        .clone()
}

/// Notes on each player's frame which MekaSuit pieces it wears.
struct Worn;

impl mod_api::EntityRenderStateModifier for Worn {
    fn modify(&self, host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef, values: &mut mod_api::EntityRenderStateValues) -> Result<(), String> {
        let Some(living) = host.living(entity) else { return Ok(()) };
        let mut worn = 0u8;
        for (i, slot) in SLOTS.iter().enumerate() {
            if living.equipment(host, *slot).is_some_and(|s| s.item().id(host) == ITEMS[i]) {
                worn |= 1 << i;
            }
        }
        if worn == 0 {
            values.remove(WORN);
        } else {
            values.set(WORN, Tag::Byte(worn as i8));
        }
        Ok(())
    }
}

/// Draws the worn pieces' parts on the posed body.
struct Layer;

impl mod_api::EntityRenderLayer for Layer {
    fn submit(&self, entity: &mod_api::EntityRenderState, parts: Option<&mod_api::PosedParts>, draw: &mut dyn mod_api::BlockEntityDrawContext) -> Result<(), String> {
        let Some(Tag::Byte(worn)) = entity.values.get(WORN) else { return Ok(()) };
        let Some(parts) = parts else { return Ok(()) };
        let worn = (*worn as u8) & 0x0F;
        if worn == 0 || !draw.model_frame() {
            return Ok(());
        }
        let built = built(worn);
        let mut pieces = built.lock().unwrap();
        for p in pieces.iter_mut() {
            let Some(posed) = parts.get(p.on) else { continue };
            if !posed.visible {
                continue;
            }
            p.part.load_pose(posed.pose);
            draw.unlit(p.glows);
            draw.model_part(&p.part, p.sprite, 0xFF_FF_FF);
        }
        draw.unlit(false);
        Ok(())
    }
}

pub fn register_layers(event: &mut mod_api::RegisterEntityLayersEvent<'_>) {
    for model in [mod_api::PlayerModel::Wide, mod_api::PlayerModel::Slim] {
        let _ = event.layers.add(mod_api::LayerTarget::Player(model), Arc::new(Layer));
    }
}

pub fn register_modifiers(event: &mut mod_api::RegisterEntityRenderStateModifiersEvent<'_>) {
    event.modifiers.register("minecraft:player".to_owned(), Arc::new(Worn));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(o: &Object, pivot: [f32; 3]) -> ([f32; 3], [f32; 3]) {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for (_, q) in &o.quads {
            for (p, _) in q {
                let m = to_model(*p);
                for i in 0..3 {
                    lo[i] = lo[i].min(m[i] - pivot[i]);
                    hi[i] = hi[i].max(m[i] - pivot[i]);
                }
            }
        }
        (lo, hi)
    }

    #[test]
    fn the_suits_parts_sit_on_their_body_parts() {
        let objects = parse(OBJ);
        assert!(objects.len() > 100);
        let find = |n: &str| objects.iter().find(|o| o.name == n).unwrap();
        // The helmet sits on the head: above its pivot (−y), the visor at the front (−z).
        let (lo, hi) = bounds(find("helmet_head_main"), POS[0].2);
        assert!(lo[1] >= -9.0 && hi[1] <= 1.0, "{lo:?} {hi:?}");
        let (lo, _) = bounds(find("helmet_head_visor_lower"), POS[0].2);
        assert!(lo[2] < -4.0);
        // The left arm hangs from its shoulder pivot, on the +x side.
        let (lo, hi) = bounds(find("chest_left_arm"), POS[2].2);
        assert!(lo[0] >= -2.0 && hi[0] <= 4.0 && lo[1] >= -3.0 && hi[1] <= 11.0, "{lo:?} {hi:?}");
        assert_eq!(pos_of("chest_left_arm_finger1"), Some(2));
        assert_eq!(pos_of("shared_chest_leggings_body_brace1"), Some(1));
        // The UVs are flipped into 0..1.
        assert!(objects.iter().flat_map(|o| &o.quads).all(|(_, q)| q.iter().all(|(_, t)| (0.0..=1.0).contains(&t[0]) && (0.0..=1.0).contains(&t[1]))));
    }

    #[test]
    fn shared_and_exclusive_parts_follow_the_neighbouring_piece() {
        let boots = 3;
        let legs = 2;
        // Boots alone draw their exclusive shin plate and the shared frame.
        assert!(draws(boots, "excl_boots_left_leg_shin_plate", 1 << boots));
        assert!(draws(boots, "shared_boots_leggings_left_leg_exo_frame", 1 << boots));
        // With leggings on: no exclusive plate, and the leggings (higher ordinal) draw the
        // shared frame, the boots don't.
        let both = (1 << boots) | (1 << legs);
        assert!(!draws(boots, "excl_boots_left_leg_shin_plate", both));
        assert!(!draws(boots, "shared_boots_leggings_left_leg_exo_frame", both));
        assert!(draws(legs, "shared_boots_leggings_left_leg_exo_frame", both));
        assert!(!draws(legs, "boots_left_leg_plate1", both));
        let built = build(&parse(OBJ), both);
        assert!(built.iter().all(|p| matches!(p.on, HumanoidPart::LeftLeg | HumanoidPart::RightLeg | HumanoidPart::Body)));
        assert!(!built.is_empty());
    }
}
