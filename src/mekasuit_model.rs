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
//! The modules' own models (`mekasuit_modules.obj`, `ModuleModelSpec`): the chest's jetpack unit,
//! gravitational modulating unit and elytra unit (open wings while gliding, folded on the arms
//! otherwise) and the helmet's solar recharging unit (Generators' `mekasuit_modules.obj`) add
//! their parts, and an `override_<module>_` part takes the place of the suit part
//! it names. Each piece is tinted with its colour modulation unit's colour (lit parts aren't),
//! shows the armour glint when enchanted, and the chest's arm is drawn in first person.
//!
//! Adapted: the Meka-Tool arm overrides and the gravitational modulator's bolts aren't drawn; a
//! baby isn't scaled down; only players show it
//! (Mekanism: any humanoid wearing it); translucent parts draw as opaque.

use mod_api::{EquipmentSlot, HumanoidPart, ModelPart, ModelPolygon, ModelVertex, PartPose, Tag};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

// The native build stages only the .rs files of src/, so the OBJ text lives in Rust files.
#[path = "generated/mekasuit_obj.rs"]
mod suit_obj;
#[path = "generated/mekasuit_modules_obj.rs"]
mod modules_obj;
#[path = "generated/mekasuit_solar_obj.rs"]
mod solar_obj;
use modules_obj::MODULES_OBJ;
use solar_obj::SOLAR_OBJ;
use suit_obj::OBJ;
/// The render-state values: which pieces are worn, a bit each (head, chest, legs, feet), then
/// the module bits, each piece's colour and the enchanted pieces.
const WORN: &str = "mekanism:mekasuit_worn";
const MODULES: &str = "mekanism:mekasuit_modules";
const COLOURS: &str = "mekanism:mekasuit_colours";
const FOIL: &str = "mekanism:mekasuit_foil";

/// The module models (`ClientRegistration.addMekaSuitModuleModelSpec`, and
/// `GeneratorsClientRegistration`'s on the helmet): the name in part names, the module and its
/// piece (index in `PIECES`). Bit `i` of the module bits is module `i` installed; bit 4 is the
/// wearer gliding (the elytra's `isFallFlying`).
const SPECS: [(&str, &str, usize); 4] = [
    ("jetpack", "mekanism:jetpack_unit", 1),
    ("modulator", "mekanism:gravitational_modulating_unit", 1),
    ("elytra", "mekanism:elytra_unit", 1),
    ("solar_helmet", "mekanismgenerators:solar_recharging_unit", 0),
];
const GLIDING: u8 = 1 << 4;

/// `ICustomArmor` slots, with the piece name in part names, the adjacent slot, and the
/// `EquipmentSlot` ordinal (feet 2, legs 3, chest 4, head 5).
const PIECES: [(&str, usize, u8); 4] = [("helmet", 1, 5), ("chest", 0, 4), ("leggings", 3, 3), ("boots", 2, 2)];
const SLOTS: [EquipmentSlot; 4] = [EquipmentSlot::Head, EquipmentSlot::Chest, EquipmentSlot::Legs, EquipmentSlot::Feet];
const ITEMS: [&str; 4] = ["mekanism:mekasuit_helmet", "mekanism:mekasuit_bodyarmor", "mekanism:mekasuit_pants", "mekanism:mekasuit_boots"];

/// `ModelPos`: the humanoid part and where its pivot sits in the OBJ, in texels of the model
/// frame (`BASE_TRANSLATION` and the arm and leg offsets).
const POS: [(&str, HumanoidPart, [f32; 3]); 8] = [
    ("head", HumanoidPart::Head, [0.0, 0.0, 0.0]),
    ("body", HumanoidPart::Body, [0.0, 0.0, 0.0]),
    ("left_arm", HumanoidPart::LeftArm, [5.0, 2.0, 0.0]),
    ("right_arm", HumanoidPart::RightArm, [-5.0, 2.0, 0.0]),
    ("left_leg", HumanoidPart::LeftLeg, [2.0, 12.0, 0.0]),
    ("right_leg", HumanoidPart::RightLeg, [-2.0, 12.0, 0.0]),
    // The elytra's open wings, on the body (`LEFT_WING`, `RIGHT_WING`).
    ("left_wing", HumanoidPart::Body, [0.0, 0.0, 0.0]),
    ("right_wing", HumanoidPart::Body, [0.0, 0.0, 0.0]),
];

/// The OBJ's materials and their sprites (`mekasuit.json`).
fn sprite(material: &str) -> &'static str {
    match material.trim_end_matches("_led") {
        "modules" => "mekanism:entity/armor/mekasuit_armor_modules",
        "elytra" => "mekanism:entity/armor/mekasuit_elytra",
        "gravitational_modulator" => "mekanism:entity/armor/mekasuit_gravitational_modulator",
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

/// The module spec a module part belongs to (`ModuleModelSpec.score`: the one named first),
/// and whether it is one of its inactive parts.
pub fn spec_of(name: &str) -> Option<(usize, bool)> {
    let (i, _) = SPECS.iter().enumerate().filter_map(|(i, (n, ..))| name.find(&format!("{n}_")).map(|at| (i, at))).min_by_key(|(_, at)| *at)?;
    Some((i, name.contains(&format!("inactive_{}_", SPECS[i].0))))
}

/// The module parts `piece` draws with `modules` bits (`createQuads`): each installed
/// module's active parts, or its inactive ones while it isn't active (the elytra while not
/// gliding); and the suit parts their `override_` parts replace.
pub fn module_parts(objects: &[Object], piece: usize, modules: u8) -> (Vec<&Object>, Vec<String>) {
    let mut parts = Vec::new();
    let mut replaced = Vec::new();
    for o in objects {
        let Some((spec, inactive)) = spec_of(&o.name) else { continue };
        if SPECS[spec].2 != piece || modules & (1 << spec) == 0 {
            continue;
        }
        let active = spec != 2 || modules & GLIDING != 0;
        if inactive == active {
            continue;
        }
        if o.name.starts_with("override_") {
            replaced.push(o.name.replacen("override_", "", 1).replacen(&format!("{}_", SPECS[spec].0), "", 1));
        }
        parts.push(o);
    }
    (parts, replaced)
}

/// A drawable part: the humanoid part it follows, the piece it belongs to (index in `PIECES`),
/// its sprite, whether it glows, and its quads.
struct Piece {
    on: HumanoidPart,
    piece: usize,
    sprite: &'static str,
    glows: bool,
    part: ModelPart,
}

type Group = (usize, usize, &'static str, bool);

fn build(objects: &[Object], modules_obj: &[Object], worn: u8, modules: u8) -> Vec<Piece> {
    let mut groups: HashMap<Group, Vec<ModelPolygon>> = HashMap::new();
    for piece in 0..4 {
        if worn & (1 << piece) == 0 {
            continue;
        }
        let (extra, replaced) = module_parts(modules_obj, piece, modules);
        let suit = objects.iter().filter(|o| draws(piece, &o.name, worn) && !replaced.contains(&o.name));
        for o in suit.chain(extra) {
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
                let key = (at, piece, sprite(material), material.ends_with("_led") || o.name.contains("_led"));
                groups.entry(key).or_default().push(ModelPolygon::new(verts, n.map(|c| c / len)));
            }
        }
    }
    let mut out: Vec<Piece> = groups
        .into_iter()
        .map(|((at, piece, sprite, glows), polygons)| Piece { on: POS[at].1, piece, sprite, glows, part: ModelPart::new(polygons, Vec::new(), PartPose::ZERO) })
        .collect();
    out.sort_by_key(|p| (p.on as usize, p.piece, p.sprite, p.glows));
    out
}

static OBJECTS: OnceLock<Vec<Object>> = OnceLock::new();
static MODULE_OBJECTS: OnceLock<Vec<Object>> = OnceLock::new();
/// Built parts by worn pieces and module bits.
type Built = Arc<Mutex<Vec<Piece>>>;
static BUILT: Mutex<Option<HashMap<(u8, u8), Built>>> = Mutex::new(None);

/// Mekanism's and Generators' module models.
fn module_objects() -> Vec<Object> {
    let mut out = parse(MODULES_OBJ);
    out.extend(parse(SOLAR_OBJ));
    out
}

fn built(worn: u8, modules: u8) -> Built {
    let mut b = BUILT.lock().unwrap();
    b.get_or_insert_with(HashMap::new)
        .entry((worn, modules))
        .or_insert_with(|| Arc::new(Mutex::new(build(OBJECTS.get_or_init(|| parse(OBJ)), MODULE_OBJECTS.get_or_init(module_objects), worn, modules))))
        .clone()
}

/// What a wearer shows: worn pieces, module bits, each piece's colour (0xRRGGBB) and the
/// enchanted pieces (a bit each).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    worn: u8,
    modules: u8,
    colours: [u32; 4],
    foil: u8,
}

/// `getColor`: the colour modulation unit's colour, white without one.
pub(crate) fn colour_of(stack: &mod_api::ItemStack) -> u32 {
    let c = crate::modules::Container::of(stack);
    match c.get("mekanism:color_modulation_unit").and_then(|m| m.config.get("color")) {
        // A fully transparent colour draws the suit untinted.
        Some(crate::modules::Value::Int(v)) if *v as u32 >> 24 != 0 => *v as u32 & 0xFF_FF_FF,
        _ => 0xFF_FF_FF,
    }
}

/// The colour being picked in the module tweaker, for one worn piece of the local player:
/// bit 63 set, the piece in bits 32.., the colour below. 0 without one.
static PREVIEW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `ArmorPreview.updatePreviewNoCopy`: shows piece `i` (0 the helmet) in `argb` until `None`.
/// Adapted: Mekanism colours an armour stand's copy; here the local player's own suit, on their
/// screen only, as the suit's model hangs on players.
pub(crate) fn preview_colour(piece: Option<(usize, u32)>) {
    let v = piece.map_or(0, |(i, argb)| 1 << 63 | (i as u64) << 32 | u64::from(if argb >> 24 == 0 { 0xFF_FF_FF } else { argb & 0xFF_FF_FF }));
    PREVIEW.store(v, std::sync::atomic::Ordering::Relaxed);
}

/// `ItemStack.hasFoil`: enchanted, or a glint override on.
pub(crate) fn has_foil(stack: &mod_api::ItemStack) -> bool {
    let Some(patch) = stack.components().map(|c| c.as_nbt()) else { return false };
    match patch.get(&"minecraft:enchantment_glint_override".into()) {
        Some(Tag::Byte(b)) => *b != 0,
        _ => match patch.get(&"minecraft:enchantments".into()) {
            Some(Tag::Compound(c)) => match c.get(&"levels".into()) {
                Some(Tag::Compound(levels)) => !levels.is_empty(),
                _ => !c.is_empty(),
            },
            _ => false,
        },
    }
}

fn look(host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef) -> Option<Look> {
    let living = host.living(entity)?;
    let mut l = Look::default();
    for (i, slot) in SLOTS.iter().enumerate() {
        let Some(stack) = living.equipment(host, *slot).filter(|s| s.item().id(host) == ITEMS[i]) else { continue };
        l.worn |= 1 << i;
        l.colours[i] = colour_of(&stack);
        let preview = PREVIEW.load(std::sync::atomic::Ordering::Relaxed);
        if preview >> 63 == 1 && (preview >> 32 & 0xFF) as usize == i && host.local_player().is_some_and(|p| p.entity() == entity) {
            l.colours[i] = preview as u32;
        }
        if has_foil(&stack) {
            l.foil |= 1 << i;
        }
        if i < 2 {
            let c = crate::modules::Container::of(&stack);
            for (bit, (_, module, piece)) in SPECS.iter().enumerate() {
                if *piece == i && c.get(module).is_some() {
                    l.modules |= 1 << bit;
                }
            }
            if i == 1 && entity.pose(host) == Some("fall_flying") {
                l.modules |= GLIDING;
            }
        }
    }
    (l.worn != 0).then_some(l)
}

fn draw_piece(draw: &mut dyn mod_api::BlockEntityDrawContext, p: &mut Piece, pose: PartPose, l: &Look) {
    p.part.load_pose(pose);
    draw.unlit(p.glows);
    draw.set_glint(l.foil & (1 << p.piece) != 0);
    draw.model_part(&p.part, p.sprite, if p.glows { 0xFF_FF_FF } else { l.colours[p.piece] });
}

/// `renderArm`: the chest's arm (with its modules' arm parts) on the first-person arm.
pub fn render_arm(host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderArmEvent<'_>) {
    let Some(entity) = host.entity(event.player_entity_id as u32) else { return };
    let Some(l) = look(host, entity) else { return };
    if l.worn & 2 == 0 {
        return;
    }
    let arm = if event.left { HumanoidPart::LeftArm } else { HumanoidPart::RightArm };
    let built = built(l.worn & 2, l.modules);
    let mut pieces = built.lock().unwrap();
    for p in pieces.iter_mut().filter(|p| p.on == arm) {
        draw_piece(&mut *event.draw, p, PartPose::ZERO, &l);
    }
    event.draw.unlit(false);
    event.draw.set_glint(false);
}

/// Notes on each player's frame which MekaSuit pieces it wears.
struct Worn;

impl mod_api::EntityRenderStateModifier for Worn {
    fn modify(&self, host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef, values: &mut mod_api::EntityRenderStateValues) -> Result<(), String> {
        match look(host, entity) {
            None => {
                values.remove(WORN);
            }
            Some(l) => {
                values.set(WORN, Tag::Byte(l.worn as i8));
                values.set(MODULES, Tag::Byte(l.modules as i8));
                values.set(FOIL, Tag::Byte(l.foil as i8));
                values.set(COLOURS, Tag::IntArray(l.colours.iter().map(|c| *c as i32).collect()));
            }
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
        let byte = |key: &str| match entity.values.get(key) {
            Some(Tag::Byte(b)) => *b as u8,
            _ => 0,
        };
        let colours = match entity.values.get(COLOURS) {
            Some(Tag::IntArray(c)) if c.len() == 4 => [c[0] as u32, c[1] as u32, c[2] as u32, c[3] as u32],
            _ => [0xFF_FF_FF; 4],
        };
        let l = Look { worn, modules: byte(MODULES), colours, foil: byte(FOIL) };
        let built = built(worn, l.modules);
        let mut pieces = built.lock().unwrap();
        for p in pieces.iter_mut() {
            let Some(posed) = parts.get(p.on) else { continue };
            if !posed.visible {
                continue;
            }
            draw_piece(draw, p, posed.pose, &l);
        }
        draw.set_glint(false);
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
    fn module_parts_follow_their_module_and_override_the_suit() {
        let modules = module_objects();
        assert_eq!(spec_of("jetpack_body_rod1"), Some((0, false)));
        assert_eq!(spec_of("inactive_elytra_left_arm_left_wing_base"), Some((2, true)));
        assert_eq!(spec_of("override_jetpack_chest_body_back_exo_brace_pack"), Some((0, false)));
        assert_eq!(spec_of("chest_body_back"), None);
        let (parts, replaced) = module_parts(&modules, 1, 1);
        assert!(parts.iter().all(|o| o.name.contains("jetpack_")) && !parts.is_empty());
        assert_eq!(replaced, ["chest_body_back_exo_brace_pack"]);
        assert!(parse(OBJ).iter().any(|o| o.name == "chest_body_back_exo_brace_pack"), "the override names a suit part");
        // The elytra: folded on the arms while walking, open on the body while gliding.
        let (folded, _) = module_parts(&modules, 1, 1 << 2);
        assert!(!folded.is_empty() && folded.iter().all(|o| o.name.starts_with("inactive_elytra")));
        let (open, _) = module_parts(&modules, 1, (1 << 2) | GLIDING);
        assert!(!open.is_empty() && open.iter().all(|o| o.name.starts_with("elytra_")));
        assert!(open.iter().all(|o| pos_of(&o.name).is_some_and(|p| POS[p].1 == HumanoidPart::Body)));
        let built = build(&parse(OBJ), &modules, 2, 0b111);
        assert!(built.iter().any(|p| p.sprite.ends_with("mekasuit_gravitational_modulator")));
        assert!(built.iter().all(|p| p.piece == 1));
        // The solar helmet: on the helmet only, each override naming a part of it, on the head.
        assert!(module_parts(&modules, 1, 1 << 3).0.is_empty());
        let (solar, replaced) = module_parts(&modules, 0, 1 << 3);
        assert_eq!((solar.len(), replaced.len()), (16, 11));
        let suit = parse(OBJ);
        assert!(replaced.iter().all(|r| suit.iter().any(|o| o.name == *r)), "{replaced:?}");
        assert!(solar.iter().all(|o| pos_of(&o.name) == Some(0)));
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
        let built = build(&parse(OBJ), &[], both, 0);
        assert!(built.iter().all(|p| matches!(p.on, HumanoidPart::LeftLeg | HumanoidPart::RightLeg | HumanoidPart::Body)));
        assert!(!built.is_empty());
    }
}
