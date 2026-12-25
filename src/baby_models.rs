//! The baby mobs' own models and textures (`BabySkeletonModel`, `BabyBoggedModel`,
//! `BabyCreeperModel`, `BabyEndermanModel` and the `Baby*Renderer`s).
//!
//! The game draws a baby type as its template: the adult model at half size. Its renderer stays,
//! since it also draws the held bow, a creeper's swelling and an enderman's block, none of which a
//! renderer of ours could read. The body and the armour change:
//!
//! - [`pre`] leaves the vanilla model's parts out of the frame;
//! - [`posed`] notes how vanilla posed them (so ours walks, aims and stares the same) and moves
//!   the arms and charge to where the baby's parts are;
//! - [`Body`], a layer, draws Mekanism's model in that pose, and [`armour`] over it in place of
//!   the game's, which puts the baby's textures on the adult's model.
//!
//! A layer has no overlay texture, so the hurt red and a swelling creeper's white are see-through
//! copies of the body just over it ([`overlay_image`]), and it has no additive blending, so a
//! creeper's charge is blended ([`swirl_image`]). Both are dynamic textures made from Mekanism's.
//!
//! Adapted: a carried block isn't a layer the game lets a mod hide or move, so the enderman's is
//! half as big as Java's (a quarter of a block) and an eighth of a block lower and further back
//! than `BabyEndermanCarriedBlockLayer` puts it.

use mod_api::{ArmorLayerPass, ArmorLayerSlot, EquipmentSlot, StockLayer, Tag};
use mod_api::{BlockEntityDrawContext, CubeDeformation, CubeListBuilder, EntityRenderState, LayerDefinition, MeshDefinition, ModelPart, PartPose, PosedParts};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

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

fn grown(u: i32, v: i32, origin: [f32; 3], size: [f32; 3], by: f32) -> CubeListBuilder {
    CubeListBuilder::create().tex_offs(u, v).add_box_with(origin, size, CubeDeformation::new(by))
}

/// `createDefaultSkeletonMesh` and what each skeleton adds to it.
fn skeleton(look: usize, grow: f32) -> LayerDefinition {
    let mut mesh = MeshDefinition::new();
    let root = mesh.root();
    let boxed = |u, v, origin, size| grown(u, v, origin, size, grow);
    let head = mesh.add_or_replace_child(root, "head", boxed(0, 0, [-3.0, -8.0, -3.0], [6.0; 3]), PartPose::offset(0.0, 17.0, 0.0));
    let body = mesh.add_or_replace_child(root, "body", boxed(8, 12, [-2.0, 0.0, -1.0], [4.0, 5.0, 2.0]), PartPose::offset(0.0, 15.0, 0.0));
    mesh.add_or_replace_child(root, "right_arm", boxed(24, 12, [0.0, -2.0, -0.5], [1.0, 5.0, 1.0]), PartPose::offset(-3.0, 17.0, 0.0));
    mesh.add_or_replace_child(root, "left_arm", boxed(20, 12, [-1.0, -2.0, -0.5], [1.0, 5.0, 1.0]), PartPose::offset(3.0, 17.0, 0.0));
    mesh.add_or_replace_child(root, "right_leg", boxed(0, 12, [-0.5, 0.0, -0.5], [1.0, 4.0, 1.0]), PartPose::offset(-1.0, 20.0, 0.0));
    mesh.add_or_replace_child(root, "left_leg", boxed(4, 12, [-0.5, 0.0, -0.5], [1.0, 4.0, 1.0]), PartPose::offset(1.0, 20.0, 0.0));
    let over = |u, v, origin, size, by: f32| grown(u, v, origin, size, by + grow);
    match look {
        BOGGED => {
            let mushrooms = self::boxed(18, 0, [-1.5, -1.5, 0.0], [3.0, 3.0, 0.0]).tex_offs(18, -3).add_box([0.0, -1.5, -1.5], [0.0, 3.0, 3.0]);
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

/// `BabyCreeperModel.createBodyLayer`, its charge's boxes grown by 1 (`BABY_CREEPER_ARMOR`).
fn creeper(grow: f32) -> LayerDefinition {
    let mut mesh = MeshDefinition::new();
    let root = mesh.root();
    let boxed = |u, v, origin, size| grown(u, v, origin, size, grow);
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

/// How far the overlay's copy of a body and the enderman's eyes lie over it, in texels.
const OVER: f32 = 0.015;
const EYES_OVER: f32 = 0.03;
/// Where [`models`] has the enderman's eyes, the bodies' overlays and the creeper's charge.
const EYES_MODEL: usize = LOOKS.len();
const OVERLAYS: usize = EYES_MODEL + 1;
const CHARGE: usize = OVERLAYS + LOOKS.len();
const ARMOUR: usize = CHARGE + 1;

/// The armour slots in `ARMOUR`'s order.
const SLOTS: [(EquipmentSlot, ArmorLayerSlot, &str); 4] =
    [(EquipmentSlot::Head, ArmorLayerSlot::Head, "head"), (EquipmentSlot::Chest, ArmorLayerSlot::Chest, "chest"), (EquipmentSlot::Legs, ArmorLayerSlot::Legs, "legs"), (EquipmentSlot::Feet, ArmorLayerSlot::Feet, "feet")];

/// `HumanoidModel.createBabyArmorMesh` with the parts of a slot (`BABY_ARMOR_PARTS_PER_SLOT`),
/// grown by `BABY_INNER_ARMOR_DEFORMATION` for the leggings, else the outer one. As in vanilla the
/// right foot is the left leg's and the left one the right leg's.
fn armour(slot: usize) -> LayerDefinition {
    let mut mesh = MeshDefinition::new();
    let root = mesh.root();
    let piece = |u, v, origin, size, by: f32| CubeListBuilder::create().tex_offs(u, v).add_box_with(origin, size, CubeDeformation::xyz(by - 0.1, by + if slot == 2 { 0.3 } else { 0.5 }, by + 0.3));
    let (left, right) = (PartPose::offset(1.5, 20.0, 0.5), PartPose::offset(-1.5, 20.0, 0.5));
    match slot {
        0 => {
            mesh.add_or_replace_child(root, "head", piece(0, 0, [-4.5, -7.0, -4.5], [9.0, 8.0, 8.0], 0.0), PartPose::offset(0.0, 15.0, 0.0));
        }
        1 => {
            mesh.add_or_replace_child(root, "body", piece(0, 17, [-3.0, -3.0, -1.5], [6.0, 5.0, 3.0], 0.0), PartPose::offset(0.0, 18.0, 0.0));
            mesh.add_or_replace_child(root, "right_arm", piece(30, 25, [-1.0, 0.0, -1.53], [2.0, 5.0, 3.0], 0.0), PartPose::offset(-3.5, 15.5, 0.0));
            mesh.add_or_replace_child(root, "left_arm", piece(30, 17, [-1.0, 0.0, -1.53], [2.0, 5.0, 3.0], 0.0), PartPose::offset(3.5, 15.5, 0.0));
        }
        2 => {
            mesh.add_or_replace_child(root, "waist", piece(0, 36, [-3.0, -1.2, -1.49], [5.9, 2.0, 2.9], -0.1), PartPose::offset(0.0, 19.0, 0.0));
            mesh.add_or_replace_child(root, "left_leg", piece(18, 24, [-2.0, -0.2, -2.0], [3.0, 4.0, 3.0], -0.1), left);
            mesh.add_or_replace_child(root, "right_leg", piece(18, 17, [-1.0, -0.2, -2.0], [3.0, 4.0, 3.0], -0.1), right);
        }
        _ => {
            let leg = mesh.add_or_replace_child(root, "left_leg", CubeListBuilder::create(), left);
            mesh.add_or_replace_child(leg, "right_foot", piece(0, 25, [-2.0, 2.9, -2.0], [3.0, 1.0, 3.0], 0.0), PartPose::ZERO);
            let leg = mesh.add_or_replace_child(root, "right_leg", CubeListBuilder::create(), right);
            let foot = CubeListBuilder::create().tex_offs(0, 29).mirror().add_box_with([-1.0, 2.9, -2.0], [3.0, 1.0, 3.0], CubeDeformation::xyz(-0.1, 0.5, 0.3));
            mesh.add_or_replace_child(leg, "left_foot", foot, PartPose::ZERO);
        }
    }
    LayerDefinition::create(mesh, 64, 64)
}

/// One layer of a worn piece (`EquipmentLayerRenderer`).
#[derive(Clone, Debug, PartialEq)]
struct Worn {
    slot: usize,
    sprite: String,
    tint: u32,
    foil: bool,
}

/// A layer of an equipment asset: its sprite, and for one that can be dyed the colour it has
/// undyed (0 draws nothing).
type AssetLayer = (String, Option<u32>);

/// The assets' `humanoid_baby` layers read since the last resource load.
static ASSETS: Mutex<Option<HashMap<String, Vec<AssetLayer>>>> = Mutex::new(None);

/// `EquipmentClientInfo`'s layers for a baby (`LayerType.HUMANOID_BABY`).
fn asset_layers(json: &[u8]) -> Vec<AssetLayer> {
    let Ok(asset) = mod_api::serde_json::from_slice::<mod_api::serde_json::Value>(json) else { return vec![] };
    let one = |layer: &mod_api::serde_json::Value| {
        let texture = layer["texture"].as_str()?;
        let (space, path) = texture.split_once(':').unwrap_or(("minecraft", texture));
        let place = format!("entity/equipment/humanoid_baby/{path}");
        let sprite = if space == "minecraft" { place } else { format!("{space}:{place}") };
        let undyed = layer.get("dyeable").map(|d| d["color_when_undyed"].as_i64().unwrap_or(0) as u32);
        Some((sprite, undyed))
    };
    asset["layers"]["humanoid_baby"].as_array().into_iter().flatten().filter_map(one).collect()
}

/// `getColorForLayer`: a layer's colour, `None` for one that isn't drawn.
fn layer_tint(undyed: Option<u32>, dye: Option<u32>) -> Option<u32> {
    match (undyed, dye) {
        (None, _) => Some(0xFF_FF_FF),
        (Some(_), Some(dye)) => Some(dye & 0xFF_FF_FF),
        (Some(0), None) => None,
        (Some(colour), None) => Some(colour & 0xFF_FF_FF),
    }
}

/// What a baby wears (`HumanoidArmorLayer.shouldRender`: only in the slot it is for).
fn worn(host: &dyn mod_api::ClientHost, entity: mod_api::EntityRef) -> Vec<Worn> {
    let mut out = Vec::new();
    for (i, (slot, _, name)) in SLOTS.iter().enumerate() {
        let Some(stack) = crate::worn::equipment(host, entity, *slot) else { continue };
        let own = |id: &str| stack.components().and_then(|c| c.as_nbt().get(&id.into()).cloned());
        let Some(Tag::Compound(equippable)) = own("minecraft:equippable").or_else(|| host.item_default_component(stack.item(), "minecraft:equippable")) else { continue };
        let text = |key: &str| if let Some(Tag::String(s)) = equippable.get(&key.into()) { Some(s.to_string_lossy()) } else { None };
        let (Some(asset), true) = (text("asset_id"), text("slot").as_deref() == Some(*name)) else { continue };
        let dye = match own("minecraft:dyed_color") {
            Some(Tag::Int(rgb)) => Some(rgb as u32),
            Some(Tag::Compound(c)) => c.get(&"rgb".into()).and_then(|t| if let Tag::Int(rgb) = t { Some(*rgb as u32) } else { None }),
            _ => None,
        };
        let mut assets = ASSETS.lock().unwrap();
        let layers = assets.get_or_insert_default().entry(asset).or_insert_with_key(|asset| {
            let (space, path) = asset.split_once(':').unwrap_or(("minecraft", asset));
            let id = mod_api::Identifier::parse(&format!("{space}:equipment/{path}.json")).ok();
            id.and_then(|id| host.resource(mod_api::PackType::ClientResources, &id)).map_or_else(Vec::new, |json| asset_layers(&json))
        });
        out.extend(drawn(i, layers, dye, crate::mekasuit_model::has_foil(&stack)));
    }
    out
}

/// `EquipmentLayerRenderer.renderLayers`: the layers of a piece that draw, the first with its glint.
fn drawn(slot: usize, layers: &[AssetLayer], dye: Option<u32>, foil: bool) -> Vec<Worn> {
    let shown = layers.iter().filter_map(|(sprite, undyed)| Some((sprite.clone(), layer_tint(*undyed, dye)?)));
    shown.enumerate().map(|(n, (sprite, tint))| Worn { slot, sprite, tint, foil: foil && n == 0 }).collect()
}

fn body(look: usize, grow: f32) -> LayerDefinition {
    match LOOKS[look].1 {
        Family::Skeleton => skeleton(look, grow),
        Family::Creeper => creeper(grow),
        Family::Enderman => enderman(grow),
    }
}

/// The baked models: the bodies by `LOOKS`' index, then the rest.
fn models() -> &'static [Mutex<ModelPart>] {
    static MODELS: OnceLock<Vec<Mutex<ModelPart>>> = OnceLock::new();
    MODELS.get_or_init(|| {
        let bodies = (0..LOOKS.len()).map(|i| body(i, 0.0));
        let overlays = (0..LOOKS.len()).map(|i| body(i, OVER));
        let armour = (0..SLOTS.len()).map(armour);
        bodies.chain([enderman(EYES_OVER)]).chain(overlays).chain([creeper(1.0)]).chain(armour).map(|l| Mutex::new(l.bake_root())).collect()
    })
}

/// `OverlayTexture`: how much of a hurt body is red.
const HURT_ALPHA: u8 = 255 - 0xB2;
/// `OverlayTexture.u` of the flash: at least half of 15 (`getWhiteOverlayProgress`).
const COLUMNS: std::ops::RangeInclusive<u32> = 7..=15;

/// `BabyCreeperRenderer.getWhiteOverlayProgress`.
fn white_progress(swelling: f32) -> f32 {
    if (swelling * 10.0) as i32 % 2 == 0 { 0.0 } else { swelling.clamp(0.5, 1.0) }
}

/// How much of a body is white in `OverlayTexture`'s column `u`.
fn white_alpha(u: u32) -> u8 {
    255 - ((1.0 - u as f32 / 15.0 * 0.75) * 255.0) as u8
}

/// `LivingEntityRenderer.getOverlayCoords`: which of [`overlay_image`]'s pictures lies over the
/// body. The hurt red hides the flash.
fn overlay_frame(hurt: bool, swelling: f32) -> Option<u32> {
    if hurt {
        return Some(0);
    }
    let column = (white_progress(swelling) * 15.0) as u32;
    COLUMNS.contains(&column).then(|| column - COLUMNS.start() + 1)
}

#[derive(Debug, PartialEq)]
struct Image {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// The hurt red, and for a creeper then the flash's whites, one under the other: each only where
/// `body` has a texel, since the skeletons have holes.
fn overlay_image(body: &Image, flashes: bool) -> Image {
    let whites = COLUMNS.filter(|_| flashes).map(|u| ([255; 3], white_alpha(u)));
    let frames: Vec<_> = std::iter::once(([255, 0, 0], HURT_ALPHA)).chain(whites).collect();
    let texel = |(rgb, alpha): ([u8; 3], u8), a: u8| if a > 25 { [rgb[0], rgb[1], rgb[2], alpha] } else { [0; 4] };
    let rgba = frames.iter().flat_map(|f| body.rgba.as_chunks::<4>().0.iter().flat_map(|p| texel(*f, p[3]))).collect();
    Image { width: body.width, height: body.height * frames.len() as u32, rgba }
}

/// `EnergySwirlLayer`'s half bright texture for blending: its brightness as alpha, so that black
/// adds nothing.
fn swirl_image(charge: &Image) -> Image {
    let texel = |p: &[u8; 4]| {
        let top = p[0].max(p[1]).max(p[2]);
        if p[3] <= 25 || top == 0 {
            return [0; 4];
        }
        let full = |c: u8| (u32::from(c) * 255 / u32::from(top)) as u8;
        [full(p[0]), full(p[1]), full(p[2]), (u32::from(top) * 0x80 / 255) as u8]
    };
    Image { width: charge.width, height: charge.height, rgba: charge.rgba.as_chunks::<4>().0.iter().flat_map(texel).collect() }
}

/// Inflates a zlib stream (RFC 1950 and 1951) of at most `limit` bytes.
fn inflate(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    struct Bits<'a>(&'a [u8], usize);
    impl Bits<'_> {
        fn take(&mut self, n: usize) -> Option<usize> {
            let mut out = 0;
            for i in 0..n {
                out |= usize::from(self.0.get(self.1 / 8)? >> (self.1 % 8) & 1) << i;
                self.1 += 1;
            }
            Some(out)
        }
    }
    /// Canonical Huffman codes: how many there are of each length, and their symbols in order.
    struct Codes([usize; 16], Vec<usize>);
    impl Codes {
        fn new(lengths: &[usize]) -> Self {
            let mut counts = [0; 16];
            lengths.iter().for_each(|l| counts[*l] += 1);
            counts[0] = 0;
            let symbols = (1..16).flat_map(|n| lengths.iter().enumerate().filter(move |(_, l)| **l == n).map(|(s, _)| s)).collect();
            Self(counts, symbols)
        }
        fn read(&self, bits: &mut Bits<'_>) -> Option<usize> {
            let (mut code, mut first, mut index) = (0, 0, 0);
            for count in &self.0[1..] {
                code |= bits.take(1)?;
                if code < first + count {
                    return self.1.get(index + code - first).copied();
                }
                index += count;
                first = (first + count) << 1;
                code <<= 1;
            }
            None
        }
    }
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let mut bits = Bits(data, 16);
    let mut out = Vec::new();
    loop {
        let last = bits.take(1)? == 1;
        let (literals, distances) = match bits.take(2)? {
            0 => {
                bits.1 = bits.1.next_multiple_of(8);
                let n = bits.take(16)?;
                bits.take(16)?;
                let at = bits.1 / 8;
                out.extend_from_slice(data.get(at..at + n)?);
                bits.1 += n * 8;
                (Codes::new(&[]), None)
            }
            1 => {
                let lengths: Vec<usize> = (0..288).map(|s| if s < 144 { 8 } else if s < 256 { 9 } else if s < 280 { 7 } else { 8 }).collect();
                (Codes::new(&lengths), Some(Codes::new(&[5; 30])))
            }
            2 => {
                let (literals, distances, n) = (bits.take(5)? + 257, bits.take(5)? + 1, bits.take(4)? + 4);
                let mut lengths = [0; 19];
                for at in &ORDER[..n] {
                    lengths[*at] = bits.take(3)?;
                }
                let codes = Codes::new(&lengths);
                let mut lengths = Vec::new();
                while lengths.len() < literals + distances {
                    let (value, times) = match codes.read(&mut bits)? {
                        16 => (*lengths.last()?, 3 + bits.take(2)?),
                        17 => (0, 3 + bits.take(3)?),
                        18 => (0, 11 + bits.take(7)?),
                        n => (n, 1),
                    };
                    lengths.extend(std::iter::repeat_n(value, times));
                }
                (Codes::new(&lengths[..literals]), Some(Codes::new(&lengths[literals..])))
            }
            _ => return None,
        };
        while let Some(distances) = &distances {
            match literals.read(&mut bits)? {
                256 => break,
                s @ 0..256 => out.push(s as u8),
                s => {
                    let s = s - 257;
                    let length = match s {
                        0..8 => s + 3,
                        8..28 => ((4 + s % 4) << (s / 4 - 1)) + 3 + bits.take(s / 4 - 1)?,
                        28 => 258,
                        _ => return None,
                    };
                    let d = distances.read(&mut bits)?;
                    let back = if d < 4 { d + 1 } else { ((2 + d % 2) << (d / 2 - 1)) + 1 + bits.take(d / 2 - 1)? };
                    let from = out.len().checked_sub(back)?;
                    (from..from + length).for_each(|i| out.push(out[i]));
                }
            }
            if out.len() > limit {
                return None;
            }
        }
        if last {
            return (out.len() <= limit).then_some(out);
        }
    }
}

/// Reads a PNG as the game's textures are: not interlaced, at most eight bits a channel.
fn png(file: &[u8]) -> Option<Image> {
    let mut rest = file.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let (mut head, mut palette, mut alphas, mut packed): (&[u8], &[u8], &[u8], _) = (&[], &[], &[], Vec::new());
    while let Some((n, after)) = rest.split_first_chunk::<4>() {
        let n = u32::from_be_bytes(*n) as usize;
        let data = after.get(4..n.checked_add(4)?)?;
        match &after[..4] {
            b"IHDR" => head = data,
            b"PLTE" => palette = data,
            b"tRNS" => alphas = data,
            b"IDAT" => packed.extend_from_slice(data),
            _ => {}
        }
        rest = after.get(n + 8..)?;
    }
    let side = |at: usize| Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?)).filter(|v| (1..=4096).contains(v));
    let (width, height) = (side(0)? as usize, side(4)? as usize);
    let (depth, kind) = (usize::from(*head.get(8)?), *head.get(9)?);
    let channels = match kind {
        0 | 3 => 1,
        4 => 2,
        2 => 3,
        6 => 4,
        _ => return None,
    };
    if !matches!(depth, 1 | 2 | 4 | 8) || head.get(12) != Some(&0) {
        return None;
    }
    let (row, step) = ((width * channels * depth).div_ceil(8), (channels * depth).div_ceil(8));
    let data = inflate(&packed, (row + 1) * height)?;
    let mut above = vec![0u8; row];
    let mut rgba = Vec::with_capacity(width * height * 4);
    for line in data.chunks(row + 1) {
        let mut now = line.get(1..=row)?.to_vec();
        for x in 0..row {
            let (a, b, c) = if x < step { (0, above[x], 0) } else { (now[x - step], above[x], above[x - step]) };
            let by = match line[0] {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => {
                    let p = i32::from(a) + i32::from(b) - i32::from(c);
                    let [pa, pb, pc] = [a, b, c].map(|v| (p - i32::from(v)).abs());
                    if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }
                }
                _ => return None,
            };
            now[x] = now[x].wrapping_add(by);
        }
        for x in 0..width {
            let sample = |i: usize| {
                let bit = (x * channels + i) * depth;
                now[bit / 8] >> (8 - depth - bit % 8) & (0xFF >> (8 - depth))
            };
            let grey = |v: u8| (u32::from(v) * 255 / ((1 << depth) - 1)) as u8;
            rgba.extend_from_slice(&match kind {
                0 => [grey(sample(0)), grey(sample(0)), grey(sample(0)), 255],
                2 => [sample(0), sample(1), sample(2), 255],
                3 => {
                    let i = usize::from(sample(0));
                    let c = palette.get(i * 3..i * 3 + 3)?;
                    [c[0], c[1], c[2], alphas.get(i).copied().unwrap_or(255)]
                }
                4 => [sample(0), sample(0), sample(0), sample(1)],
                _ => [sample(0), sample(1), sample(2), sample(3)],
            });
        }
        above = now;
    }
    (rgba.len() == width * height * 4).then_some(Image { width: width as u32, height: height as u32, rgba })
}

/// The dynamic textures: each body's overlay by `LOOKS`' index, and the charge.
#[derive(Clone, Copy, Default)]
struct Made {
    overlays: [Option<mod_api::RenderTypeRef>; LOOKS.len()],
    swirl: Option<mod_api::RenderTypeRef>,
}

static MADE: RwLock<Option<Made>> = RwLock::new(None);
/// How the baby creepers swell, read each tick, since a frame can't ask for it.
static SWELLS: RwLock<Vec<(u32, crate::baby_mobs::Swell)>> = RwLock::new(Vec::new());

const SWIRL: &str = "mekanismadditions:entity/baby/creeper/creeper_armor";

/// Makes the dynamic texture `name` from the texture `sprite`.
fn make(host: &mut dyn mod_api::ClientHost, name: &str, sprite: &str, change: impl Fn(&Image) -> Image) -> Option<mod_api::RenderTypeRef> {
    let id = |s: &str| mod_api::Identifier::parse(s).ok();
    let file = host.resource(mod_api::PackType::ClientResources, &id(&format!("{}.png", sprite.replacen(':', ":textures/", 1)))?)?;
    let Some(image) = png(&file) else {
        eprintln!("[mekanism] can't read the texture {sprite}");
        return None;
    };
    let (image, id) = (change(&image), id(&format!("mekanism:baby/{name}"))?);
    // The last load's stays until it is changed.
    if host.create_dynamic_texture(&id, image.width, image.height, &image.rgba).is_err() {
        host.update_dynamic_texture(&id, image.width, image.height, &image.rgba).ok()?;
    }
    Some(host.render_assets().entity_translucent(&id))
}

/// `client_tick_post`: makes the textures after a resource load and reads the swellings.
pub fn client_tick(host: &mut dyn mod_api::ClientHost) {
    if MADE.read().unwrap().is_none() {
        let overlays = std::array::from_fn(|i| make(host, &format!("overlay_{i}"), LOOKS[i].2, |body| overlay_image(body, LOOKS[i].1 == Family::Creeper)));
        let swirl = make(host, "charge", SWIRL, swirl_image);
        *MADE.write().unwrap() = Some(Made { overlays, swirl });
    }
    *SWELLS.write().unwrap() = crate::baby_mobs::swells(&*host);
}

/// Draws `part` and what is under it with a dynamic texture, its coordinates changed by `uv`
/// (`ModelPart.render`).
fn draw_part(draw: &mut dyn BlockEntityDrawContext, part: &ModelPart, texture: mod_api::RenderTypeRef, uv: &dyn Fn([f32; 2]) -> [f32; 2]) {
    if !part.visible {
        return;
    }
    draw.push();
    crate::gear_model::apply_pose(draw, &part.store_pose());
    for face in &part.polygons {
        draw.textured_quad(texture, face.vertices.map(|v| v.pos.map(|c| c / 16.0)), face.vertices.map(|v| uv([v.u, v.v])), 0xFF_FF_FF);
    }
    for (_, child) in part.children() {
        draw_part(draw, child, texture, uv);
    }
    draw.pop();
}

/// How vanilla posed one entity's model this frame.
#[derive(Default)]
struct Seen {
    look: usize,
    invisible: bool,
    /// The clothing layer drew: a bogged that isn't sheared.
    clothed: bool,
    /// The creeper's charge drew (`isPowered`).
    charged: bool,
    /// Its armour, which an invisible one shows too.
    worn: Vec<Worn>,
    /// Each part's pose with its position as the move from its bind pose.
    moves: Vec<(String, PartPose)>,
}

static SEEN: Mutex<Option<HashMap<u32, Seen>>> = Mutex::new(None);

fn look_of(kind: &str) -> Option<usize> {
    LOOKS.iter().position(|(k, _, _)| *k == kind)
}

/// Whether a kind's armour is drawn here instead of by the game.
pub(crate) fn draws_armour(kind: &str) -> bool {
    look_of(kind).is_some_and(|i| LOOKS[i].1 == Family::Skeleton)
}

/// Hides the vanilla body of a baby (`render_living_pre`).
pub fn pre(host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderLivingPreEvent<'_>) {
    let Some(look) = look_of(event.entity.kind) else { return };
    let id = event.entity.id;
    let entity = host.entity(id);
    let invisible = entity.and_then(|e| e.is_invisible(host)).unwrap_or(false);
    let worn = if LOOKS[look].1 == Family::Skeleton { entity.map_or_else(Vec::new, |e| worn(host, e)) } else { vec![] };
    let mut seen = SEEN.lock().unwrap();
    let seen = seen.get_or_insert_default();
    if seen.len() > 1024 {
        seen.clear();
    }
    seen.insert(id, Seen { look, invisible, worn, ..Default::default() });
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

/// The adult's box of a part and the baby's it is fitted to, for the game's own charge of a
/// creeper while Mekanism's can't be read.
fn fitted(family: Family, part: &str) -> Option<(Box3, Box3)> {
    const HEAD: Box3 = ([-4.0, -8.0, -4.0], [8.0, 8.0, 8.0]);
    const BODY: Box3 = ([-4.0, 0.0, -2.0], [8.0, 12.0, 4.0]);
    const SMALL_HEAD: Box3 = ([-3.0, -8.0, -3.0], [6.0, 6.0, 6.0]);
    Some(match (family, part) {
        (Family::Creeper, "head") => (HEAD, SMALL_HEAD),
        (Family::Creeper, "body") => (BODY, ([-4.0, 0.0, -2.0], [4.0, 6.0, 2.0])),
        (Family::Creeper, leg) if leg.ends_with("_leg") => (([-2.0, 0.0, -2.0], [4.0, 6.0, 4.0]), ([-2.0, 0.0, -2.0], [2.0, 4.0, 2.0])),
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
    let clothes = event.layer.ends_with("#outer");
    let charge = event.layer.ends_with("#armor") && MADE.read().unwrap().is_some_and(|m| m.swirl.is_some());
    if clothes || charge {
        // The stray's and bogged's clothing is part of the baby's texture, and the charge has
        // Mekanism's own.
        seen.clothed |= clothes;
        seen.charged |= charge;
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
        if seen.look != self.0 {
            return Ok(());
        }
        draw.model_frame();
        let up = 1.0 / HALF * if self.0 == WITHER_SKELETON { WITHER } else { 1.0 };
        draw.translate([0.0, ROOT / 16.0, 0.0]);
        draw.scale([up; 3]);
        draw.translate([0.0, -ROOT / 16.0, 0.0]);
        for piece in &seen.worn {
            let mut model = models()[ARMOUR + piece.slot].lock().unwrap();
            pose_model(&mut model, family, seen);
            draw.set_glint(piece.foil);
            draw.model_part(&model, &piece.sprite, piece.tint);
            draw.set_glint(false);
        }
        if seen.invisible {
            return Ok(());
        }
        let made = MADE.read().unwrap().unwrap_or_default();
        let hurt = entity.living.as_ref().is_some_and(|l| l.has_red_overlay);
        let swelling = SWELLS.read().unwrap().iter().find(|(id, _)| *id == entity.id).map_or(0.0, |(_, s)| s.swelling(draw.game_time(), draw.partial()));
        let mut model = models()[self.0].lock().unwrap();
        pose_model(&mut model, family, seen);
        draw.model_part(&model, sprite, 0xFF_FF_FF);
        if let (Some(texture), Some(frame)) = (made.overlays[self.0], overlay_frame(hurt, swelling)) {
            let mut over = models()[OVERLAYS + self.0].lock().unwrap();
            pose_model(&mut over, family, seen);
            let frames = if family == Family::Creeper { COLUMNS.count() as f32 + 1.0 } else { 1.0 };
            // The overlay is mixed in after the shading and before the light.
            draw.set_shade(false);
            draw_part(draw, &over, texture, &|[u, v]| [u, (v + frame as f32) / frames]);
            draw.set_shade(true);
        }
        if let (Some(texture), true) = (made.swirl, seen.charged) {
            // `BabyCreeperPowerLayer`: both offsets are a hundredth of the age.
            let mut charge = models()[CHARGE].lock().unwrap();
            pose_model(&mut charge, family, seen);
            let by = entity.age * 0.01 % 1.0;
            draw.unlit(true);
            draw_part(draw, &charge, texture, &|[u, v]| [u + by, v + by]);
            draw.unlit(false);
        }
        if self.0 == ENDERMAN {
            // `BabyEndermanEyesLayer`.
            let mut eyes = models()[EYES_MODEL].lock().unwrap();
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
    // Another resource pack may have other textures.
    *MADE.write().unwrap() = None;
    *ASSETS.lock().unwrap() = None;
    for (i, (kind, family, _)) in LOOKS.iter().enumerate() {
        let target = mod_api::LayerTarget::Entity((*kind).to_owned());
        if let Err(why) = event.layers.add(target.clone(), Arc::new(Body(i))) {
            eprintln!("[mekanism] no baby model for {kind}: {why}");
        } else if *family == Family::Skeleton {
            for (_, slot, _) in SLOTS {
                for pass in [ArmorLayerPass::Base, ArmorLayerPass::Trim, ArmorLayerPass::Glint] {
                    if let Err(why) = event.layers.hide(target.clone(), StockLayer::Armor(slot, pass)) {
                        eprintln!("[mekanism] {kind} keeps the game's armour: {why}");
                    }
                }
            }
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
        assert_eq!(models().len(), ARMOUR + SLOTS.len());
        for (i, (kind, family, _)) in LOOKS.iter().enumerate() {
            let model = models()[i].lock().unwrap();
            for part in family.parts() {
                assert!(model.get_child(part).is_some(), "{kind} {part}");
            }
        }
        assert!(models()[BOGGED].lock().unwrap().get_child("head").unwrap().get_child("mushrooms").is_some());
    }

    #[test]
    fn the_games_charge_covers_the_turned_baby_head() {
        let head = PartPose::offset_and_rotation(0.0, 17.0, 0.0, 0.4, -0.7, 0.2);
        let boxes = fitted(Family::Creeper, "head").unwrap();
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

    #[test]
    fn a_swelling_creeper_flashes_every_other_tenth() {
        assert_eq!([0.0, 0.05, 0.15, 0.25, 0.75, 0.95, 1.1].map(white_progress), [0.0, 0.0, 0.5, 0.0, 0.75, 0.95, 1.0]);
        // `OverlayTexture`'s own white row, as the game has it.
        assert_eq!([7, 11, 15].map(white_alpha), [255 - 165, 255 - 114, 255 - 63]);
        assert_eq!([overlay_frame(false, 0.0), overlay_frame(false, 0.15), overlay_frame(false, 1.1)], [None, Some(1), Some(9)]);
        assert_eq!(overlay_frame(true, 0.15), Some(0), "the hurt red hides it");
    }

    #[test]
    fn armour_has_the_babys_parts_and_layers() {
        let parts = |slot: usize| models()[ARMOUR + slot].lock().unwrap().children().map(|(n, _)| n.to_owned()).collect::<Vec<_>>();
        assert_eq!([parts(0), parts(1)], [vec!["head"], vec!["body", "right_arm", "left_arm"]]);
        assert_eq!([parts(2), parts(3)], [vec!["waist", "left_leg", "right_leg"], vec!["left_leg", "right_leg"]]);
        let json = br#"{"layers":{"humanoid":[{"texture":"a:b"}],"humanoid_baby":[{"dyeable":{"color_when_undyed":-6265536},"texture":"minecraft:leather"},{"texture":"mekanism:hazmat"}]}}"#;
        let layers = asset_layers(json);
        assert_eq!(layers, [("entity/equipment/humanoid_baby/leather".to_owned(), Some(0xFFA0_6540)), ("mekanism:entity/equipment/humanoid_baby/hazmat".to_owned(), None)]);
        assert_eq!((layer_tint(layers[0].1, None), layer_tint(layers[0].1, Some(0x12_34_56)), layer_tint(None, Some(1))), (Some(0xA0_65_40), Some(0x12_34_56), Some(0xFF_FF_FF)));
        assert_eq!((layer_tint(Some(0), None), asset_layers(b"{}")), (None, vec![]));
        let shown = |layers: &[AssetLayer]| drawn(1, layers, None, true).iter().map(|w| (w.tint, w.foil)).collect::<Vec<_>>();
        assert_eq!(shown(&layers), [(0xA0_65_40, true), (0xFF_FF_FF, false)]);
        assert_eq!(shown(&[(String::new(), Some(0)), layers[1].clone()]), [(0xFF_FF_FF, true)], "a hidden layer leaves its glint to the next");
    }

    #[test]
    fn overlays_and_charge_keep_the_textures_holes() {
        let body = Image { width: 2, height: 1, rgba: vec![9, 9, 9, 255, 9, 9, 9, 0] };
        assert_eq!(overlay_image(&body, false), Image { width: 2, height: 1, rgba: vec![255, 0, 0, 77, 0, 0, 0, 0] });
        let flash = overlay_image(&body, true);
        assert_eq!((flash.height, &flash.rgba[8..12]), (10, &[255, 255, 255, 90][..]));
        let charge = Image { width: 2, height: 1, rgba: vec![0, 100, 200, 255, 0, 0, 0, 255] };
        assert_eq!(swirl_image(&charge).rgba, [0, 127, 255, 100, 0, 0, 0, 0]);
    }

    #[test]
    fn mekanisms_textures_are_read() {
        for sprite in LOOKS.iter().map(|l| l.2).chain([SWIRL]) {
            let path = format!("{}/assets/{}.png", env!("CARGO_MANIFEST_DIR"), sprite.replacen(':', "/textures/", 1));
            let image = png(&std::fs::read(&path).unwrap()).unwrap_or_else(|| panic!("{path}"));
            assert!(image.width >= 32 && image.height == 32, "{path}");
            let seen = image.rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 25).count();
            assert!(seen > 100 && seen < (image.width * image.height) as usize, "{path}");
        }
        assert_eq!(png(b"no picture"), None);
    }
}
