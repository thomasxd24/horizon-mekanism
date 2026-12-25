//! The MekaSuit's body model (`MekaSuitArmor`): Mekanism's own OBJ model of the suit
//! (`models/entity/mekasuit.obj`), drawn in place of the body parts each worn piece covers, as a
//! layer on the player renderers and those of the humanoid mobs that wear armour (`MOBS`), each
//! of its parts following the humanoid part it belongs to.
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
//! their parts while enabled, and an `override_<module>_` part takes the place of the suit part
//! it names. The parts a held Meka-Tool's own arm model replaces aren't drawn, the gravitational
//! modulator's tank is see-through with two small bolts in it, and open wings spread with the
//! glide (`ModelPos.translateWings`).
//! Each piece is tinted with its colour modulation unit's colour (lit parts aren't),
//! shows the armour glint when enchanted, and the chest's arm is drawn in first person.
//!
//! Adapted: the bolts' sections are straight strips, and an enchanted suit's tank is an item,
//! the only see-through thing Horizon gives a glint. Horizon refuses
//! layers on armour stands: `stand_model.rs` draws the suit over them.

use mod_api::{EquipmentSlot, HumanoidPart, ModelPart, ModelPolygon, ModelRef, ModelVertex, PartPose, Tag};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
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
const WINGS: &str = "mekanism:mekasuit_wings";
/// The hands a preview leaves empty: bit 0 the main hand, bit 1 the off hand.
const EMPTY_HANDS: &str = "mekanism:mekasuit_empty_hands";

/// The humanoid mobs whose renderers have vanilla's armour layer.
pub(crate) const MOBS: [&str; 14] = [
    "minecraft:zombie",
    "minecraft:husk",
    "minecraft:drowned",
    "minecraft:zombie_villager",
    "minecraft:skeleton",
    "minecraft:stray",
    "minecraft:wither_skeleton",
    "minecraft:bogged",
    "minecraft:parched",
    "minecraft:piglin",
    "minecraft:piglin_brute",
    "minecraft:zombified_piglin",
    "minecraft:giant",
    "minecraft:mannequin",
];
/// Which of `MOBS` took the suit's layer this load: only their own bodies are hidden under it.
static DRESSED: AtomicU32 = AtomicU32::new(0);

/// The module models (`ClientRegistration.addMekaSuitModuleModelSpec`, and
/// `GeneratorsClientRegistration`'s on the helmet): the name in part names, the module and its
/// piece (index in `PIECES`). Bit `i` of the module bits is module `i` enabled; bit 4 is the
/// wearer gliding (the elytra's `isFallFlying`), bits 5 and 6 a Meka-Tool in its left and right
/// hand.
const SPECS: [(&str, &str, usize); 4] = [
    ("jetpack", "mekanism:jetpack_unit", 1),
    ("modulator", "mekanism:gravitational_modulating_unit", 1),
    ("elytra", "mekanism:elytra_unit", 1),
    ("solar_helmet", "mekanismgenerators:solar_recharging_unit", 0),
];
const GLIDING: u8 = 1 << 4;
const TOOL_LEFT: u8 = 1 << 5;
const TOOL_RIGHT: u8 = 1 << 6;
const MODULATOR: u8 = 1 << 1;

/// The arm parts the Meka-Tool's model has its own of (`getOverrideMekaToolParts`).
const TOOL_PARTS: [&str; 6] = ["finger1", "finger2", "finger3", "finger4", "lower_plate", "exo_brace3"];

/// Whether the Meka-Tool in a hand of `modules` replaces the suit part `name`.
fn tool_replaces(name: &str, modules: u8) -> bool {
    [("chest_left_arm_", TOOL_LEFT), ("chest_right_arm_", TOOL_RIGHT)]
        .iter()
        .any(|(arm, bit)| modules & bit != 0 && name.strip_prefix(arm).is_some_and(|p| TOOL_PARTS.contains(&p)))
}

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
/// its `ModelPos` (index in `POS`), its sprite, whether it glows, and its quads.
struct Piece {
    on: HumanoidPart,
    at: usize,
    piece: usize,
    sprite: &'static str,
    glows: bool,
    part: ModelPart,
}

type Group = (usize, usize, &'static str, bool);

/// The objects `piece` is drawn with, without the see-through tank, a model of its own (`GLASS`).
fn shown<'a>(objects: &'a [Object], modules_obj: &'a [Object], piece: usize, worn: u8, modules: u8) -> Vec<&'a Object> {
    let (extra, replaced) = module_parts(modules_obj, piece, modules);
    let suit = objects.iter().filter(|o| draws(piece, &o.name, worn) && !replaced.contains(&o.name) && !tool_replaces(&o.name, modules));
    suit.chain(extra).filter(|o| !o.name.contains("glass")).collect()
}

fn build(objects: &[Object], modules_obj: &[Object], worn: u8, modules: u8) -> Vec<Piece> {
    let mut groups: HashMap<Group, Vec<ModelPolygon>> = HashMap::new();
    for piece in 0..4 {
        if worn & (1 << piece) == 0 {
            continue;
        }
        for o in shown(objects, modules_obj, piece, worn, modules) {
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
        .map(|((at, piece, sprite, glows), polygons)| Piece { on: POS[at].1, at, piece, sprite, glows, part: ModelPart::new(polygons, Vec::new(), PartPose::ZERO) })
        .collect();
    out.sort_by_key(|p| (p.at, p.piece, p.sprite, p.glows));
    out
}

static OBJECTS: OnceLock<Vec<Object>> = OnceLock::new();
static MODULE_OBJECTS: OnceLock<Vec<Object>> = OnceLock::new();
/// Built parts by worn pieces and module bits.
type Built = Arc<Vec<Piece>>;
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
        .or_insert_with(|| Arc::new(build(OBJECTS.get_or_init(|| parse(OBJ)), MODULE_OBJECTS.get_or_init(module_objects), worn, modules)))
        .clone()
}

/// The modulator's tank (`modulator_body_glass_tank`) as a model of its own, in the OBJ's
/// frame, so that it draws translucent.
const GLASS: &str = "mekanism:entity/mekasuit_glass_tank";
static GLASS_MODEL: Mutex<Option<ModelRef>> = Mutex::new(None);
/// A white cube a block wide: what a bolt's sections are drawn with.
const WHITE: &str = "minecraft:block/snow_block";
static WHITE_MODEL: Mutex<Option<ModelRef>> = Mutex::new(None);

pub fn standalone_models(event: &mut mod_api::StandaloneModelsEvent<'_>) {
    event.models.push(GLASS.to_owned());
    event.models.push(WHITE.to_owned());
}

pub fn resolve(host: &dyn mod_api::ClientHost) {
    for (name, slot) in [(GLASS, &GLASS_MODEL), (WHITE, &WHITE_MODEL)] {
        let model = mod_api::Identifier::parse(name).ok().and_then(|id| host.render_assets().model(&id).ok());
        *slot.lock().unwrap() = model;
    }
}

/// What a wearer shows: worn pieces, module bits, each piece's colour (0xRRGGBB) and the
/// enchanted pieces (a bit each), and how far its wings are spread (0 to 1).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Look {
    pub(crate) worn: u8,
    pub(crate) modules: u8,
    pub(crate) colours: [u32; 4],
    foil: u8,
    wings: f32,
}

/// How far the wings should spread: folded in a dive, whole in a level glide or a fast climb,
/// by the climb when pointing steeply up (`registerRenderStateModifiers`).
pub fn wing_target(gliding: bool, pitch: f32, climb: f64) -> f32 {
    if !gliding || pitch >= 45.0 {
        0.0
    } else if pitch > -45.0 || climb > 1.0 {
        1.0
    } else {
        climb.max(0.0) as f32
    }
}

/// Each player's spread, easing by a hundredth of the way a frame (`MEKASUIT_WING_YROT`).
static SPREAD: Mutex<Option<HashMap<u32, f32>>> = Mutex::new(None);

fn eased(player: u32, target: f32) -> f32 {
    let mut spread = SPREAD.lock().unwrap();
    let spread = spread.get_or_insert_default();
    if spread.len() > 1024 {
        spread.clear();
    }
    let at = spread.entry(player).or_insert(0.0);
    *at += (target - *at) * 0.01;
    *at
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

/// A suit piece the module tweaker's preview shows, worn or not.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Preview {
    /// Index in `PIECES`.
    piece: usize,
    colour: u32,
    modules: u8,
    foil: bool,
}

impl Preview {
    /// `stack` in `argb`; `None` when it isn't a suit piece.
    pub(crate) fn of(host: &dyn mod_api::ClientHost, stack: &mod_api::ItemStack, argb: u32) -> Option<Self> {
        let id = stack.item().id(host);
        let piece = ITEMS.iter().position(|i| id == *i)?;
        let colour = if argb >> 24 == 0 { 0xFF_FF_FF } else { argb & 0xFF_FF_FF };
        Some(Self { piece, colour, modules: module_bits(stack, piece), foil: has_foil(stack) })
    }

    /// `MekanismItems.MEKASUIT_*.asStack()`: piece `piece` as crafted, white and without modules.
    const fn plain(piece: usize) -> Self {
        Self { piece, colour: 0xFF_FF_FF, modules: 0, foil: false }
    }
}

/// What the preview puts on the player, a piece per armour slot from the head down; `None`
/// leaves the slot as worn.
type Outfit = [Option<Preview>; 4];

/// The outfit of the preview being drawn right now, `None` outside of it.
static PREVIEW: Mutex<Option<Outfit>> = Mutex::new(None);

/// `ArmorPreview`: the `edited` piece on its slot, and a plain MekaSuit piece on each other slot
/// that is `empty` (from the head down).
fn outfit(edited: Option<Preview>, empty: [bool; 4]) -> Outfit {
    std::array::from_fn(|i| edited.filter(|p| p.piece == i).or_else(|| empty[i].then(|| Preview::plain(i))))
}

/// Runs `draw`, which draws the local player for the module tweaker, with them in the
/// `ArmorPreview`'s outfit: only what `draw` draws shows it, never the player in the world.
/// Adapted: Mekanism dresses an armour stand; here the local player, on their screen only, as
/// the suit's model hangs on players.
pub(crate) fn previewing(edited: Option<Preview>, empty: [bool; 4], draw: impl FnOnce()) {
    *PREVIEW.lock().unwrap() = Some(outfit(edited, empty));
    draw();
    *PREVIEW.lock().unwrap() = None;
}

/// The bits of the enabled modules (`hasEnabled`) in `stack`, piece `i`, that have parts of their own.
fn module_bits(stack: &mod_api::ItemStack, i: usize) -> u8 {
    if i >= 2 {
        return 0;
    }
    let c = crate::modules::Container::of(stack);
    let bits = SPECS.iter().enumerate().filter(|(_, (_, module, piece))| *piece == i && c.enabled(module).is_some());
    bits.fold(0, |all, (bit, _)| all | 1 << bit)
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

/// The outfit `entity` is drawn in right now: the local player's, inside [`previewing`].
fn previewed(host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef) -> Option<Outfit> {
    let shown = *PREVIEW.lock().unwrap();
    shown.filter(|_| host.local_player().is_some_and(|p| p.entity() == entity))
}

/// Whether `stack` is a held module container (`MODULE_CONTAINERS_HELD`).
fn held_container(stack: &mod_api::ItemStack) -> bool {
    crate::modules::kind_of(stack) == Some(crate::modules::Kind::Tool)
}

/// `ArmorPreview`: the hands ([`EMPTY_HANDS`]) a previewed player holds nothing in, those without
/// a module container.
fn empty_hands(host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef) -> i8 {
    if previewed(host, entity).is_none() {
        return 0;
    }
    let held = |slot| crate::worn::equipment(host, entity, slot).is_some_and(|s| held_container(&s));
    i8::from(!held(EquipmentSlot::MainHand)) | i8::from(!held(EquipmentSlot::OffHand)) << 1
}

/// What `entity` shows; the local player shows the outfit of [`previewing`].
fn look(host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef) -> Option<Look> {
    let shown = previewed(host, entity).unwrap_or_default();
    let gliding = || entity.pose(host) == Some("fall_flying");
    let left_handed = || entity.main_arm(host) == Some(mod_api::MainHand::Left);
    look_of(host, shown, &|slot| crate::worn::equipment(host, entity, slot), gliding, left_handed)
}

/// What an armour stand with `equipment` shows: right-handed, and never gliding.
pub(crate) fn stand_look(host: &dyn mod_api::ClientHost, equipment: &dyn Fn(EquipmentSlot) -> Option<mod_api::ItemStack>) -> Option<Look> {
    look_of(host, Outfit::default(), equipment, || false, || false)
}

fn look_of(
    host: &dyn mod_api::ClientHost,
    shown: Outfit,
    equipment: &dyn Fn(EquipmentSlot) -> Option<mod_api::ItemStack>,
    gliding: impl Fn() -> bool,
    left_handed: impl Fn() -> bool,
) -> Option<Look> {
    let mut l = Look::default();
    for (i, slot) in SLOTS.iter().enumerate() {
        let foil = if let Some(p) = shown[i] {
            l.colours[i] = p.colour;
            l.modules |= p.modules;
            p.foil
        } else {
            let Some(stack) = equipment(*slot).filter(|s| s.item().id(host) == ITEMS[i]) else { continue };
            l.colours[i] = colour_of(&stack);
            l.modules |= module_bits(&stack, i);
            has_foil(&stack)
        };
        l.worn |= 1 << i;
        if foil {
            l.foil |= 1 << i;
        }
        if i == 1 {
            if gliding() {
                l.modules |= GLIDING;
            }
            let left_handed = left_handed();
            for (slot, left) in [(EquipmentSlot::MainHand, left_handed), (EquipmentSlot::OffHand, !left_handed)] {
                if equipment(slot).is_some_and(|s| held_container(&s)) {
                    l.modules |= if left { TOOL_LEFT } else { TOOL_RIGHT };
                }
            }
        }
    }
    (l.worn != 0).then_some(l)
}

/// The spread of a wearer's wings this frame, advancing a player's.
fn wings(host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef, l: &Look, player: bool) -> f32 {
    // The elytra unit's bit.
    if l.modules & (1 << 2) == 0 {
        return 0.0;
    }
    let pitch = entity.rotation(host).map_or(0.0, |r| r[1]);
    let climb = entity.velocity(host).map_or(0.0, |v| v[1]);
    let target = wing_target(l.modules & GLIDING != 0, pitch, climb);
    if player { eased(entity.id(), target) } else { target }
}

/// Hides the body parts the worn suit covers, and a player's cape under a chest piece
/// (`registerRenderStateModifiers`). The hat, jacket, sleeves and trousers go with their parts.
fn hide(host: &dyn mod_api::ClientHost, id: u32, hidden: &mut mod_api::HiddenParts, player: bool) {
    let Some(entity) = host.entity(id) else { return };
    let worn = |i: usize| crate::worn::equipment(host, entity, SLOTS[i]).map(|s| s.item().id(host).to_string());
    if worn(0).as_deref() == Some(ITEMS[0]) {
        hidden.hide(HumanoidPart::Head);
    }
    let chest = worn(1);
    let suit = chest.as_deref() == Some(ITEMS[1]);
    if suit {
        for part in [HumanoidPart::Body, HumanoidPart::LeftArm, HumanoidPart::RightArm] {
            hidden.hide(part);
        }
    }
    if player && (suit || chest.as_deref().is_some_and(crate::gear_model::is_chest_gear)) {
        let _ = hidden.hide_named("cape");
    }
    if worn(2).as_deref() == Some(ITEMS[2]) {
        hidden.hide(HumanoidPart::LeftLeg);
        hidden.hide(HumanoidPart::RightLeg);
    }
}

pub fn player_pre(host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderPlayerPreEvent<'_>) {
    hide(host, event.player.id, event.hidden, true);
}

pub fn living_pre(host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderLivingPreEvent<'_>) {
    let dressed = MOBS.iter().position(|k| *k == event.entity.kind).is_some_and(|i| DRESSED.load(Ordering::Relaxed) & (1 << i) != 0);
    if dressed {
        hide(host, event.entity.id, event.hidden, false);
    }
}

/// `ModelPos.scaleBaby`: where a baby's part `at` (index in `POS`) moves after it is scaled.
pub fn baby_offset(at: usize) -> [f32; 3] {
    match POS[at].0 {
        "body" => [0.0, -0.55, 0.0],
        "left_arm" | "left_wing" => [-0.15625, 0.0, 0.0],
        "right_arm" | "right_wing" => [0.15625, 0.0, 0.0],
        "left_leg" => [-0.0625, -0.25, 0.0],
        "right_leg" => [0.0625, -0.25, 0.0],
        _ => [0.0; 3],
    }
}

/// `ModelPos.translateWings`: the left wing's move in texels and its turns about y, then z, in
/// degrees, `scale` spread. The right wing's x, y turn and z turn are the other way.
pub fn wing_pose(scale: f32, right: bool) -> ([f32; 3], f32, f32) {
    let side = if right { -scale } else { scale };
    ([side, -2.5 * scale, 5.0 * scale], 45.0 * side, 25.0 * side)
}

/// `ModelPos.translate` and `scaleBaby`, from the model frame to part `at`'s; `baby` is a baby's
/// age scale.
fn enter(draw: &mut dyn mod_api::BlockEntityDrawContext, at: usize, pose: &PartPose, baby: Option<f32>, wings: f32) {
    crate::gear_model::apply_pose(draw, pose);
    if at >= 6 {
        let (by, y, z) = wing_pose(wings, at == 7);
        draw.translate(by.map(|v| v / 16.0));
        draw.rotate_about([0.0, 1.0, 0.0], y, [0.0; 3]);
        draw.rotate_about([0.0, 0.0, 1.0], z, [0.0; 3]);
    }
    if let Some(scale) = baby {
        if at != 0 {
            draw.scale([scale; 3]);
        }
        draw.translate(baby_offset(at));
    }
}

fn draw_piece(draw: &mut dyn mod_api::BlockEntityDrawContext, p: &Piece, l: &Look) {
    draw.unlit(p.glows);
    draw.set_glint(l.foil & (1 << p.piece) != 0);
    draw.model_part(&p.part, p.sprite, if p.glows { 0xFF_FF_FF } else { l.colours[p.piece] });
}

/// `renderArm`: the chest's arm (with its modules' arm parts) as the first-person arm. True
/// when it took the place of vanilla's.
pub fn render_arm(host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderArmEvent<'_>) -> bool {
    let Some(entity) = host.entity(event.player_entity_id as u32) else { return false };
    let Some(l) = look(host, entity) else { return false };
    if l.worn & 2 == 0 {
        return false;
    }
    let arm = if event.left { HumanoidPart::LeftArm } else { HumanoidPart::RightArm };
    for p in built(l.worn, l.modules).iter().filter(|p| p.on == arm && p.piece == 1) {
        draw_piece(&mut *event.draw, p, &l);
    }
    event.draw.unlit(false);
    event.draw.set_glint(false);
    true
}

type Point = [f32; 3];

fn add(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn mul(a: Point, s: f32) -> Point {
    a.map(|v| v * s)
}

fn cross(a: Point, b: Point) -> Point {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn length(a: Point) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn normal(a: Point) -> Point {
    mul(a, 1.0 / length(a).max(1e-9))
}

/// The gravitational modulator's bolts in the body's frame (`LEFT_GRAV_BOLT`,
/// `RIGHT_GRAV_BOLT`): their starts and ends.
const BOLTS: [(Point, Point); 2] = [([-0.01, 0.35, 0.37], [-0.01, 0.15, 0.37]), ([0.025, 0.35, 0.37], [0.025, 0.15, 0.37])];
const BOLT_SEGMENTS: f32 = 10.0;
const BOLT_SIZE: f32 = 0.012;
const BOLT_LIFE: f64 = 6.0;
/// `BoltRenderInfo.ELECTRICITY`'s colour, 80% opaque.
const BOLT_ARGB: u32 = 0xCC_8A_E8_FF;
/// How thick a bolt's strips are, in blocks: next to nothing, but not flat, so that each side is
/// a face of its own.
const BOLT_THICKNESS: f32 = 1e-4;

/// The three edges of a bolt's segment at one of its ends (`QuadCache`).
type Edge = [Point; 3];
/// A bolt's segment: the edges at its start and end.
type Segment = (Edge, Edge);

/// `BoltEffect.generate` with `BoltRenderInfo.ELECTRICITY`: noise 0.2 along the bolt and across
/// it, branching 0.1 and continuing 0.6, spread by a sine with a memory of 0.9.
fn generate(start: Point, end: Point, rng: &mut crate::sps_render::Rng) -> Vec<Segment> {
    let diff = sub(end, start);
    let total = length(diff);
    let mut out = Vec::new();
    // Where a segment starts, its progress and move across, the last one's edge, and whether it
    // is a branch.
    let mut queue: VecDeque<(Point, f32, Point, Option<Edge>, bool)> = VecDeque::from([(start, 0.0, [0.0; 3], None, false)]);
    while let Some((from, progress, mut across, edge, branch)) = queue.pop_front() {
        let progress = progress + (1.0 / BOLT_SEGMENTS) * (0.8 + rng.float() * 0.4);
        let to = if progress >= 1.0 {
            end
        } else {
            let most = 0.2 * (std::f32::consts::PI * progress).sin() * total;
            let side = normal(cross(diff, [rng.float() - 0.5, rng.float() - 0.5, rng.float() - 0.5]));
            let step = mul(side, most * 0.1 * rng.gaussian());
            let mut moved = add(across, step);
            let far = length(moved);
            if far > most {
                moved = mul(moved, most / far);
            }
            across = add(moved, step);
            add(add(start, mul(diff, progress)), across)
        };
        let size = BOLT_SIZE * (0.5 + (1.0 - progress) * 0.5);
        let along = sub(to, from);
        let right = mul(normal(cross(along, [0.5; 3])), size);
        let back = add(mul(normal(cross(along, right)), size), mul(right, 0.5));
        let edges = |p: Point| [p, add(p, right), add(p, back)];
        let last = edges(to);
        out.push((edge.unwrap_or_else(|| edges(from)), last));
        if progress >= 1.0 {
            break;
        }
        if !branch || rng.float() < 0.6 {
            queue.push_back((to, progress, across, Some(last), branch));
        }
        while rng.float() < 0.1 * (1.0 - progress) {
            queue.push_back((to, progress, across, Some(last), true));
        }
    }
    out
}

/// `FadeFunction.fade(0.5)`: which of `total` segments show at `life` (0 to 1) of a bolt.
pub fn faded(total: usize, life: f32) -> (usize, usize) {
    let n = total as f32;
    let start = if life > 0.5 { (n * (life - 0.5) / 0.5) as usize } else { 0 };
    let end = if life < 0.5 { (n * (life / 0.5)) as usize } else { total };
    (start.min(end), end.min(total))
}

/// One of a wearer's two bolts (`BoltOwnerData`): when the last one came, how long until the
/// next, and those alive with when they came.
#[derive(Default)]
struct Sparks {
    last: f64,
    delay: f64,
    alive: Vec<(f64, Vec<Segment>)>,
}

/// A wearer's `BoltRenderer`.
struct Arcs {
    rng: crate::sps_render::Rng,
    refreshed: f64,
    seen: f64,
    sparks: [Sparks; 2],
}

impl Arcs {
    fn new(seed: u64) -> Self {
        Arcs { rng: crate::sps_render::Rng::new(seed), refreshed: 0.0, seen: 0.0, sparks: Default::default() }
    }

    /// `update` for both bolts while the unit is `on` (`SpawnFunction.noise(3, 1)`), then
    /// `collectBoltStates`: the segments showing at `now`, in ticks.
    fn frame(&mut self, now: f64, on: bool) -> Vec<Segment> {
        if now < self.seen {
            // Another world, whose time is behind.
            self.refreshed = 0.0;
            self.sparks = Default::default();
        }
        self.seen = now;
        // Bolts end on a refresh, three times a tick.
        let refresh = now - self.refreshed >= 1.0 / 3.0;
        if refresh {
            self.refreshed = now;
        }
        let mut out = Vec::new();
        for (s, (start, end)) in self.sparks.iter_mut().zip(BOLTS) {
            if on && now - s.last >= s.delay {
                s.alive.push((now, generate(start, end, &mut self.rng)));
                s.delay = f64::from(2.0 + 2.0 * self.rng.float());
                s.last = now;
            }
            if refresh {
                s.alive.retain(|(born, _)| now - born < BOLT_LIFE);
            }
            for (born, segments) in &s.alive {
                let (a, b) = faded(segments.len(), ((now - born) / BOLT_LIFE) as f32);
                out.extend_from_slice(&segments[a..b]);
            }
        }
        out
    }
}

static ARCS: Mutex<Option<HashMap<u32, Arcs>>> = Mutex::new(None);

/// Where the white cube goes to be one strip of a bolt.
struct Strip {
    origin: Point,
    axis: Point,
    degrees: f32,
    scale: Point,
}

/// The strip between the edges `a` and `b` (`BoltEffect.createQuads`): a box from one's middle
/// to the other's, as wide as they are on average. None for one of no length or width.
fn strip(a: [Point; 2], b: [Point; 2]) -> Option<Strip> {
    let middle = |e: [Point; 2]| mul(add(e[0], e[1]), 0.5);
    let (from, to) = (middle(a), middle(b));
    let long = length(sub(to, from));
    let x = normal(sub(to, from));
    let across = mul(add(sub(a[1], a[0]), sub(b[1], b[0])), 0.5);
    let along = x[0] * across[0] + x[1] * across[1] + x[2] * across[2];
    let across = sub(across, mul(x, along));
    let wide = length(across);
    if long < 1e-6 || wide < 1e-6 {
        return None;
    }
    let y = normal(across);
    let z = cross(x, y);
    let (axis, degrees) = turn(x, y, z);
    let origin = sub(sub(from, mul(y, wide / 2.0)), mul(z, BOLT_THICKNESS / 2.0));
    Some(Strip { origin, axis, degrees, scale: [long, wide, BOLT_THICKNESS] })
}

/// The turn, as an axis and degrees, that takes the x, y and z axes to `x`, `y` and `z`.
fn turn(x: Point, y: Point, z: Point) -> (Point, f32) {
    // The quaternion's parts squared, times four; the largest divides the rest.
    let four = [1.0 + x[0] - y[1] - z[2], 1.0 - x[0] + y[1] - z[2], 1.0 - x[0] - y[1] + z[2], 1.0 + x[0] + y[1] + z[2]];
    let most = (0..4).max_by(|a, b| four[*a].total_cmp(&four[*b])).unwrap_or(3);
    let (xy, yz, zx) = (x[1] + y[0], y[2] + z[1], z[0] + x[2]);
    let w = [y[2] - z[1], z[0] - x[2], x[1] - y[0]];
    let q = match most {
        0 => [four[0], xy, zx, w[0]],
        1 => [xy, four[1], yz, w[1]],
        2 => [zx, yz, four[2], w[2]],
        _ => [w[0], w[1], w[2], four[3]],
    };
    let axis = [q[0], q[1], q[2]];
    let sine = length(axis);
    if sine < 1e-9 { ([1.0, 0.0, 0.0], 0.0) } else { (mul(axis, 1.0 / sine), (2.0 * sine.atan2(q[3])).to_degrees()) }
}

/// The strips of a wearer's bolts at `now`, in ticks, in the body's frame.
fn bolt_strips(id: u32, now: f64, on: bool) -> Vec<Strip> {
    let mut arcs = ARCS.lock().unwrap();
    let arcs = arcs.get_or_insert_default();
    if !on && !arcs.contains_key(&id) {
        return Vec::new();
    }
    if arcs.len() > 256 {
        // Forgets the wearers unseen for five seconds (`MAX_OWNER_TRACK_TIME`).
        arcs.retain(|_, a| (now - a.seen).abs() < 100.0);
    }
    let segments = arcs.entry(id).or_insert_with(|| Arcs::new(u64::from(id) ^ now.to_bits())).frame(now, on);
    segments.into_iter().flat_map(|(a, b)| [strip([a[0], a[1]], [b[0], b[1]]), strip([a[1], a[2]], [b[1], b[2]])]).flatten().collect()
}

/// Draws a wearer's bolts, under the body's pose.
fn draw_bolts(draw: &mut dyn mod_api::BlockEntityDrawContext, id: u32, on: bool) {
    let now = draw.game_time() as f64 + f64::from(draw.partial());
    let strips = bolt_strips(id, now, on);
    let white = *WHITE_MODEL.lock().unwrap();
    let Some(white) = white.filter(|_| !strips.is_empty()) else { return };
    // `unlit` leaves terrain models as they are.
    let light = draw.light();
    draw.set_light(0xF0F0);
    let options = mod_api::TerrainModelOptions::default().with_shade(mod_api::TerrainShade::Off);
    for s in strips {
        draw.push();
        draw.translate(s.origin);
        draw.rotate_about(s.axis, s.degrees, [0.0; 3]);
        draw.scale(s.scale);
        // An alpha under 255 sends the model to the translucent pass.
        let _ = draw.terrain_model_colored(white, options, BOLT_ARGB);
        draw.pop();
    }
    draw.set_light(light);
}

impl Look {
    pub(crate) fn has_modulator(&self) -> bool {
        self.worn & 2 != 0 && self.modules & MODULATOR != 0
    }
}

/// A model an armour stand's suit is made of (`stand_model.rs`): its index in the generated
/// `MODELS`, its `ModelPos` (index in `POS`), its piece (index in `PIECES`) and whether it glows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StandPart {
    pub(crate) model: usize,
    pub(crate) at: usize,
    pub(crate) piece: usize,
    pub(crate) glows: bool,
}

/// The models [`build`]'s parts are in, by the object each stands for.
pub(crate) fn stand_parts(worn: u8, modules: u8) -> Vec<StandPart> {
    let objects = MODULE_OBJECTS.get_or_init(module_objects);
    let mut out = Vec::new();
    for piece in (0..4).filter(|p| worn & (1 << p) != 0) {
        let (extra, replaced) = module_parts(objects, piece, modules);
        for (model, (_, name)) in crate::stand_model::MODELS.iter().enumerate() {
            let shown = if spec_of(name).is_some() {
                extra.iter().any(|o| o.name == *name)
            } else {
                draws(piece, name, worn) && !replaced.iter().any(|r| r == name) && !tool_replaces(name, modules)
            };
            if let Some(at) = pos_of(name).filter(|_| shown) {
                out.push(StandPart { model, at, piece, glows: name.contains("_led") });
            }
        }
    }
    out
}

/// The humanoid part a `ModelPos` is on.
pub(crate) fn part_at(at: usize) -> HumanoidPart {
    POS[at].1
}

/// From a posed part's frame to its OBJ's (`ModelPos.scaleBaby`, then `to_model` undone).
pub(crate) fn enter_stand(mut m: crate::stand_model::Affine, at: usize, baby: Option<f32>) -> crate::stand_model::Affine {
    if let Some(scale) = baby {
        if at != 0 {
            m = m.scale([scale; 3]);
        }
        m = m.translate(baby_offset(at));
    }
    let pivot = POS[at].2;
    m.translate([-pivot[0] / 16.0, 1.5 - pivot[1] / 16.0, -pivot[2] / 16.0]).scale([-1.0, -1.0, 1.0])
}

/// A stand's bolts under its body's pose: where the white cube goes for each strip, and its colour.
pub(crate) fn stand_bolts(id: u32, now: f64, body: crate::stand_model::Affine) -> impl Iterator<Item = (crate::stand_model::Affine, u32)> {
    bolt_strips(id, now, true).into_iter().map(move |s| (body.translate(s.origin).rotate(s.axis, s.degrees.to_radians()).scale(s.scale), BOLT_ARGB))
}

pub(crate) fn glass() -> Option<ModelRef> {
    *GLASS_MODEL.lock().unwrap()
}

pub(crate) fn white() -> Option<ModelRef> {
    *WHITE_MODEL.lock().unwrap()
}

/// Notes on each wearer's frame which MekaSuit pieces it wears; whether it is a player's.
struct Worn(bool);

impl mod_api::EntityRenderStateModifier for Worn {
    fn modify(&self, host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef, values: &mut mod_api::EntityRenderStateValues) -> Result<(), String> {
        if self.0 {
            match empty_hands(host, entity) {
                0 => {
                    values.remove(EMPTY_HANDS);
                }
                empty => {
                    values.set(EMPTY_HANDS, Tag::Byte(empty));
                }
            }
        }
        match look(host, entity) {
            None => {
                values.remove(WORN);
            }
            Some(l) => {
                values.set(WINGS, Tag::Float(wings(host, entity, &l, self.0).to_bits()));
                values.set(WORN, Tag::Byte(l.worn as i8));
                values.set(MODULES, Tag::Byte(l.modules as i8));
                values.set(FOIL, Tag::Byte(l.foil as i8));
                values.set(COLOURS, Tag::IntArray(l.colours.iter().map(|c| *c as i32).collect()));
            }
        }
        Ok(())
    }
}

static TANK_ITEM: OnceLock<mod_api::ItemKey> = OnceLock::new();

pub fn register(r: &mut dyn mod_api::Registrar) {
    let _ = TANK_ITEM.set(r.item_key("mekanism:mekasuit_bodyarmor"));
}

/// The modulator's tank as an enchanted item (`items/mekasuit_glass_tank.json`).
fn glinting_tank() -> Option<mod_api::ItemStack> {
    let mut c = mod_api::Compound::new();
    c.insert("minecraft:item_model".into(), Tag::String("mekanism:mekasuit_glass_tank".into()));
    c.insert("minecraft:enchantment_glint_override".into(), Tag::Byte(1));
    let mut stack = mod_api::ItemStack::of(*TANK_ITEM.get()?);
    stack.set_components(c).ok()?;
    Some(stack)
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
        let wings = match entity.values.get(WINGS) {
            Some(Tag::Float(bits)) => f32::from_bits(*bits),
            _ => 0.0,
        };
        let l = Look { worn, modules: byte(MODULES), colours, foil: byte(FOIL), wings };
        let baby = entity.living.as_ref().filter(|s| s.is_baby).map(|s| s.age_scale);
        // Vanilla's part is hidden under the suit, so whether it shows says nothing here
        // (`isVisible`); its pose is kept.
        for p in built(worn, l.modules).iter() {
            let Some(posed) = parts.get(p.on) else { continue };
            draw.push();
            enter(draw, p.at, &posed.pose, baby, l.wings);
            draw_piece(draw, p, &l);
            draw.pop();
        }
        draw.set_glint(false);
        draw.unlit(false);
        if worn & 2 != 0
            && let Some(body) = parts.get(HumanoidPart::Body)
        {
            let on = l.modules & MODULATOR != 0;
            draw.push();
            crate::gear_model::apply_pose(draw, &body.pose);
            draw_bolts(draw, entity.id, on);
            draw.pop();
            let glass = *GLASS_MODEL.lock().unwrap();
            if on && let Some(glass) = glass {
                draw.push();
                enter(draw, 1, &body.pose, baby, 0.0);
                // From the OBJ's frame, as `to_model`.
                draw.translate([0.0, 1.5, 0.0]);
                draw.scale([-1.0, -1.0, 1.0]);
                // An alpha under 255 sends the model to the translucent pass. Horizon gives models
                // no glint there (`ARMOR_TRANSLUCENT_GLINT`), but items: an item is centred.
                if let Some(tank) = glinting_tank().filter(|_| l.foil & 2 != 0) {
                    draw.translate([0.5; 3]);
                    draw.item_tinted(&tank, mod_api::ItemDisplayContext::None, None, 0, 0xFE_FF_FF_FF);
                } else {
                    let _ = draw.terrain_model_colored(glass, mod_api::TerrainModelOptions::default(), 0xFE_FF_FF_FF);
                }
                draw.pop();
            }
        }
        Ok(())
    }
}

/// `ItemInHandLayer` for players, in place of the game's own: a preview's hands hold module
/// containers only.
struct Hands;

impl mod_api::StockEntityRenderLayer for Hands {
    fn submit(
        &self,
        entity: &mod_api::EntityRenderState,
        _: Option<&mod_api::PosedParts>,
        _: &mut dyn mod_api::BlockEntityDrawContext,
        stock: &mut dyn mod_api::StockLayerDraw,
    ) -> Result<(), String> {
        for hand in held_hands(entity.values.get(EMPTY_HANDS)) {
            // Refused only where the game still draws the hand itself.
            let _ = stock.draw_stock_layer(mod_api::StockLayer::HeldItem(hand));
        }
        Ok(())
    }
}

/// The hands to draw, by the [`EMPTY_HANDS`] value.
fn held_hands(empty: Option<&Tag>) -> impl Iterator<Item = mod_api::Hand> {
    let empty = match empty {
        Some(Tag::Byte(b)) => *b,
        _ => 0,
    };
    [(mod_api::Hand::Main, 1), (mod_api::Hand::Off, 2)].into_iter().filter(move |(_, bit)| empty & bit == 0).map(|(hand, _)| hand)
}

pub fn register_layers(event: &mut mod_api::RegisterEntityLayersEvent<'_>) {
    for model in [mod_api::PlayerModel::Wide, mod_api::PlayerModel::Slim] {
        // Only once the layer that draws the hands is in may the game's own go.
        if event.layers.add_with_stock(mod_api::LayerTarget::Player(model), Arc::new(Hands)).is_ok() {
            for hand in [mod_api::Hand::Main, mod_api::Hand::Off] {
                let _ = event.layers.hide(mod_api::LayerTarget::Player(model), mod_api::StockLayer::HeldItem(hand));
            }
        }
        let _ = event.layers.add(mod_api::LayerTarget::Player(model), Arc::new(Layer));
    }
    let mut dressed = 0;
    for (i, kind) in MOBS.iter().enumerate() {
        if wears_armour(&*event.layers, kind) && event.layers.add(mod_api::LayerTarget::Entity((*kind).to_owned()), Arc::new(Layer)).is_ok() {
            dressed |= 1 << i;
        }
    }
    DRESSED.store(dressed, Ordering::Relaxed);
}

/// Whether `kind`'s renderer has vanilla's armour layer this load.
pub(crate) fn wears_armour(layers: &dyn mod_api::EntityLayers, kind: &str) -> bool {
    let armour = mod_api::StockLayer::Armor(mod_api::ArmorLayerSlot::Chest, mod_api::ArmorLayerPass::Base);
    layers.stock_layers(&mod_api::LayerTarget::Entity(kind.to_owned())).contains(&armour)
}

pub fn register_modifiers(event: &mut mod_api::RegisterEntityRenderStateModifiersEvent<'_>) {
    event.modifiers.register("minecraft:player".to_owned(), Arc::new(Worn(true)));
    for kind in MOBS {
        event.modifiers.register(kind.to_owned(), Arc::new(Worn(false)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_fills_the_empty_slots_and_wears_the_edited_piece() {
        let edited = Preview { piece: 1, colour: 0x12_34_56, modules: 1, foil: true };
        let shown = |o: Outfit| o.map(|p| p.map(|p| (p.piece, p.colour, p.modules, p.foil)));
        // Boots of another kind worn, the edited chest piece in the hotbar.
        let all = shown(outfit(Some(edited), [true, true, true, false]));
        assert_eq!(all, [Some((0, 0xFF_FF_FF, 0, false)), Some((1, 0x12_34_56, 1, true)), Some((2, 0xFF_FF_FF, 0, false)), None]);
        // Worn itself, it still shows the picked colour.
        assert_eq!(shown(outfit(Some(edited), [false; 4])), [None, Some((1, 0x12_34_56, 1, true)), None, None]);
        previewing(Some(edited), [true; 4], || assert!(PREVIEW.lock().unwrap().is_some_and(|o| o.iter().all(Option::is_some))));
        assert!(PREVIEW.lock().unwrap().is_none());
    }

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

    #[test]
    fn a_stands_models_are_the_parts_the_suit_is_built_of() {
        let (suit, modules_obj) = (parse(OBJ), module_objects());
        // What each generated model shows: the objects of its OBJ it doesn't hide.
        let shows: Vec<Vec<&str>> = crate::stand_model::MODELS
            .iter()
            .map(|(id, one)| {
                let (ns, path) = id.split_once(':').unwrap();
                let text = std::fs::read_to_string(format!("assets/{ns}/models/{path}.json")).unwrap();
                let of: Vec<Object> = if spec_of(one).is_none() { parse(OBJ) } else { parse(if ns == "mekanism" { MODULES_OBJ } else { SOLAR_OBJ }) };
                let names = suit.iter().chain(&modules_obj).map(|o| o.name.as_str());
                names.filter(|n| of.iter().any(|o| o.name == *n) && !text.contains(&format!("\"{n}\": false"))).collect()
            })
            .collect();
        for worn in 0..16 {
            for modules in (0..128).filter(|m| m & GLIDING == 0) {
                let mut want: Vec<(usize, &str)> =
                    (0..4).filter(|p| worn & (1 << p) != 0).flat_map(|p| shown(&suit, &modules_obj, p, worn, modules).into_iter().map(move |o| (p, o.name.as_str()))).collect();
                let mut got: Vec<(usize, &str)> = stand_parts(worn, modules).into_iter().flat_map(|s| shows[s.model].iter().map(move |n| (s.piece, *n))).collect();
                want.sort_unstable();
                got.sort_unstable();
                assert_eq!(got, want, "worn {worn:#b}, modules {modules:#b}");
            }
        }
        // Lit parts are whole objects, and a model's parts are all on one part of the body.
        for o in suit.iter().chain(&modules_obj) {
            assert!(o.quads.iter().all(|(m, _)| m.ends_with("_led") == o.name.contains("_led")), "{}", o.name);
        }
        for names in shows {
            assert!(names.iter().all(|n| pos_of(n) == pos_of(names[0])), "{names:?}");
        }
    }

    #[test]
    fn a_held_meka_tool_replaces_its_arms_parts() {
        let suit = parse(OBJ);
        let gone = |modules: u8| suit.iter().filter(|o| tool_replaces(&o.name, modules)).map(|o| o.name.as_str()).collect::<Vec<_>>();
        assert!(gone(0).is_empty());
        assert_eq!(gone(TOOL_LEFT).len(), 6);
        assert!(gone(TOOL_LEFT).iter().all(|n| n.starts_with("chest_left_arm_")));
        assert_eq!(gone(TOOL_LEFT | TOOL_RIGHT).len(), 12);
        assert!(!tool_replaces("chest_left_arm_finger5", TOOL_LEFT));
    }

    #[test]
    fn wings_spread_with_the_glide_and_mirror() {
        assert_eq!(wing_target(false, 0.0, 2.0), 0.0);
        assert_eq!(wing_target(true, 45.0, 0.0), 0.0);
        assert_eq!(wing_target(true, 0.0, -1.0), 1.0);
        assert_eq!(wing_target(true, -60.0, 0.5), 0.5);
        assert_eq!(wing_target(true, -60.0, -0.5), 0.0);
        assert_eq!(wing_target(true, -60.0, 1.5), 1.0);
        assert_eq!(wing_pose(1.0, false), ([1.0, -2.5, 5.0], 45.0, 25.0));
        assert_eq!(wing_pose(1.0, true), ([-1.0, -2.5, 5.0], -45.0, -25.0));
        assert!((eased(u32::MAX, 1.0) - 0.01).abs() < 1e-6);
        assert!((eased(u32::MAX, 1.0) - 0.0199).abs() < 1e-6);
        assert_eq!(baby_offset(0), [0.0; 3]);
        assert_eq!(baby_offset(6), baby_offset(2));
    }

    #[test]
    fn a_previewed_hand_without_a_container_is_empty() {
        use mod_api::Hand;
        let hands = |t: Option<Tag>| held_hands(t.as_ref()).collect::<Vec<_>>();
        assert_eq!(hands(None), [Hand::Main, Hand::Off], "outside a preview");
        assert_eq!(hands(Some(Tag::Byte(1))), [Hand::Off]);
        assert_eq!(hands(Some(Tag::Byte(2))), [Hand::Main]);
        assert!(hands(Some(Tag::Byte(3))).is_empty());
    }

    /// `p` of the unit cube, where `s` puts it.
    fn placed(s: &Strip, p: Point) -> Point {
        let p: Point = std::array::from_fn(|i| p[i] * s.scale[i]);
        let (sin, cos) = s.degrees.to_radians().sin_cos();
        let dot = (0..3).map(|i| s.axis[i] * p[i]).sum::<f32>();
        let turned = add(add(mul(p, cos), mul(cross(s.axis, p), sin)), mul(s.axis, dot * (1.0 - cos)));
        add(s.origin, turned)
    }

    #[test]
    fn a_bolts_strip_spans_its_edges() {
        let near = |a: Point, b: Point| length(sub(a, b)) < 2e-4;
        // Along each axis both ways (half turns among them) and askew, with even edges.
        for along in [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.2, 0.0], [0.0, -0.2, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [0.3, -0.2, 0.1]] {
            let wide = mul(normal(cross(along, [0.5, 0.4, 0.3])), 0.012);
            for wide in [wide, mul(wide, -1.0)] {
                let a = [0.1, 0.35, 0.37];
                let b = add(a, along);
                let s = strip([a, add(a, wide)], [b, add(b, wide)]).unwrap();
                for (corner, at) in [([0.0, 0.0, 0.5], a), ([0.0, 1.0, 0.5], add(a, wide)), ([1.0, 0.0, 0.5], b), ([1.0, 1.0, 0.5], add(b, wide))] {
                    assert!(near(placed(&s, corner), at), "{along:?}: {:?} {at:?}", placed(&s, corner));
                }
            }
        }
        assert!(strip([[0.0; 3], [0.0, 1.0, 0.0]], [[0.0; 3], [0.0, 1.0, 0.0]]).is_none(), "no length");
        // A real bolt's strips are finite and join the sections' middles.
        for (a, b) in generate(BOLTS[0].0, BOLTS[0].1, &mut crate::sps_render::Rng::new(7)) {
            let Some(s) = strip([a[0], a[1]], [b[0], b[1]]) else { continue };
            assert!(near(placed(&s, [0.0, 0.5, 0.5]), mul(add(a[0], a[1]), 0.5)));
            assert!(near(placed(&s, [1.0, 0.5, 0.5]), mul(add(b[0], b[1]), 0.5)));
        }
    }

    #[test]
    fn bolts_join_their_ends_fade_and_expire() {
        let (start, end) = BOLTS[0];
        for seed in 0..50 {
            let bolt = generate(start, end, &mut crate::sps_render::Rng::new(seed));
            assert!(bolt.len() >= 8);
            assert_eq!(bolt[0].0[0], start);
            assert_eq!(bolt.last().map(|s| s.1[0]), Some(end));
            assert!(bolt.iter().all(|(a, b)| a.iter().chain(b).all(|p| p.iter().all(|v| v.is_finite()) && length(sub(*p, start)) < 0.4)));
        }
        assert_eq!(faded(10, 0.0), (0, 0));
        assert_eq!(faded(10, 0.25), (0, 5));
        assert_eq!(faded(10, 0.5), (0, 10));
        assert_eq!(faded(10, 0.75), (5, 10));
        let mut arcs = Arcs::new(1);
        assert!(arcs.frame(100.0, true).is_empty());
        assert!(!arcs.frame(103.0, true).is_empty());
        assert!(arcs.frame(120.0, false).is_empty());
    }

    #[test]
    fn the_tanks_model_is_the_objs() {
        let objects = module_objects();
        let tank = objects.iter().find(|o| o.name == "modulator_body_glass_tank").unwrap();
        assert_eq!(tank.quads.len(), 3);
        // `mekasuit_glass_tank.json` spans these texels of the OBJ's frame.
        for (axis, lo, hi) in [(0, -3.0, 3.0), (1, 17.5, 22.5), (2, 5.5, 7.5)] {
            let on = tank.quads.iter().flat_map(|(_, q)| q.iter().map(|(p, _)| p[axis] * 16.0));
            let (a, b) = on.fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
            assert_eq!((a, b), (lo, hi));
        }
    }
}
