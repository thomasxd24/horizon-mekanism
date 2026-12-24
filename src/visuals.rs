//! Looks Mekanism draws with Java code: energy cube sides and core, fluid tank contents, and the
//! items of both (`EnergyCubeModel`, `RenderEnergyCube`, `RenderEnergyCubeItem`,
//! `RenderFluidTank`, `RenderFluidTankItem`).
//!
//! The converter turns the energy cube's base model into its frame (the block's own model) plus
//! one model per side for its LEDs, lit LEDs and port (`block/energy_cube/side/`). Which a side
//! shows depends on the energy configuration in the block entity (`CubeSideState`), so the
//! block entity renderer draws them, turned with the cube's facing, and the energy core spinning
//! inside in the tier's colour, as opaque as the cube is full. Fluid tanks draw their fluid as
//! a box rising with the fill. Their items draw the same through special model renderers.

use crate::energy::energy_cubes;
use crate::sides::{self, DataType, Transmission};
use crate::tanks;
use mod_api::{
    BlockEntitySubmitEvent, ClientHost, Compound, FluidStack, Identifier, ItemStack, ModelRef, SpecialModelPart, SpecialModelRenderer, Tag,
    TerrainModelOptions,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Mekanism's `CubeSideState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CubeSide {
    Inactive,
    /// An output face: lit LEDs and the port.
    Lit,
    /// An input face: unlit LEDs and the port.
    Unlit,
}

/// Side names of the converted models, in `RelativeSide` order (`sides::Relative`).
const CUBE_SIDE_NAMES: [&str; 6] = ["front", "left", "right", "back", "top", "bottom"];
const CORE: &str = "mekanism:block/energy_core";
/// Fill levels of the fluid tank item's contents (`TANK_FILL_LEVELS` in the converter).
const FILL_LEVELS: u32 = 16;

/// What each face shows by its energy configuration (`TileEntityEnergyCube.getModelData`): an
/// output face lit, an input face unlit, a face set to none inactive.
pub fn cube_sides(types: [DataType; 6]) -> [CubeSide; 6] {
    types.map(|t| {
        if sides::outputs(t) {
            CubeSide::Lit
        } else if t == DataType::None {
            CubeSide::Inactive
        } else {
            CubeSide::Unlit
        }
    })
}

/// The models drawn for one relative side (`EnergyCubeBaseGeometry.bake`): its LEDs, lit or not,
/// and its port unless inactive.
pub fn side_models(side: usize, state: CubeSide) -> Vec<String> {
    let name = CUBE_SIDE_NAMES[side];
    let led = if state == CubeSide::Lit { "led_lit" } else { "led" };
    let mut out = vec![format!("mekanism:block/energy_cube/side/{led}_{name}")];
    if state != CubeSide::Inactive {
        out.push(format!("mekanism:block/energy_cube/side/port_{name}"));
    }
    out
}

/// The default configuration of a cube item (`ItemBlockEnergyCube.SIDE_CONFIG`; the creative
/// cube's `ALL_OUTPUT`).
fn cube_item_types(creative: bool) -> [DataType; 6] {
    if creative { [DataType::Output; 6] } else { sides::cube_defaults() }
}

/// `EnergyCubeTier`'s `BaseTier` colour (0xRRGGBB).
pub fn tier_color(tier: &str) -> u32 {
    match tier {
        "basic" => 0x5F_FF_B8,
        "advanced" => 0xFF_80_6A,
        "elite" => 0x4B_F8_FF,
        "ultimate" => 0xF7_87_FF,
        _ => 0x58_58_58,
    }
}

/// The core's tint (`BaseTier.getPackedColor(ARGB.as8BitChannel(scale))`): the tier's colour,
/// as opaque as the cube is full; none when empty.
pub fn core_tint(tier: &str, stored: i64, capacity: i64) -> Option<u32> {
    if stored <= 0 || capacity <= 0 {
        return None;
    }
    let scale = (stored as f64 / capacity as f64).clamp(0.0, 1.0);
    let alpha = ((scale * 255.0) as u32).max(1);
    Some(alpha << 24 | tier_color(tier))
}

/// The tier part of `mekanism:<tier>_<kind>`.
fn tier_of<'a>(id: &'a str, kind: &str) -> Option<&'a str> {
    id.strip_prefix("mekanism:")?.strip_suffix(kind)?.strip_suffix('_')
}

/// Levels of a fluid tank's fill (`RenderFluidTank.stages`).
const TANK_STAGES: f32 = 1400.0;

/// The top of the fluid tank's contents (`RenderFluidTank.contentsMaxY`), in its 1,400 stages.
pub fn tank_top(scale: f32) -> f32 {
    0.12375 + 0.75225 * (scale.clamp(0.0, 1.0) * (TANK_STAGES - 1.0)).floor() / TANK_STAGES
}

/// Lengths of the valve's falling fluid (`VALVE_LEVELS` in the converter).
const VALVE_LEVELS: u32 = 16;
/// The still sprites whose flowing one the converter made valve models of.
const VALVE_SPRITES: [&str; 4] = ["block/water_still", "block/lava_still", "mekanism:mek_liquid/liquid", "mekanism:mek_liquid/steam"];

/// The falling fluid of `sprite` over a tank filled to `scale` (`RenderFluidTank.valveMinY`, in
/// sixteenths of the tank). Another mod's own sprite falls back to the plain liquid's.
pub fn valve_model(sprite: &str, scale: f32) -> String {
    let sprite = VALVE_SPRITES.iter().find(|s| **s == sprite).unwrap_or(&VALVE_SPRITES[2]);
    let level = ((scale.clamp(0.0, 1.0) * VALVE_LEVELS as f32) as u32).min(VALVE_LEVELS - 1);
    format!("mekanism:block/fluid_tank_valve/{}_{level}", sprite.rsplit('/').next().unwrap_or(sprite))
}

/// Mekanism's only fluid tagged gaseous and lighter than air (`MekanismUtils.lighterThanAirGas`).
const STEAM: &str = "mekanism:steam";

/// The item's fill model for `amount` of `capacity`: none when empty, at least the first level.
pub fn fill_level(amount: u32, capacity: u32) -> Option<u32> {
    if amount == 0 || capacity == 0 {
        return None;
    }
    let level = (u64::from(amount) * u64::from(FILL_LEVELS)).div_ceil(u64::from(capacity));
    Some((level as u32).clamp(1, FILL_LEVELS))
}

/// Mekanism's `DriveStatus` of one drive slot (`TileEntityQIODriveArray.onUpdateServer`): 0 no
/// drive, 1 offline (no frequency), 2 ready, 3 near full (every type used, or 75% of its
/// count), 4 full.
pub fn drive_status(drive: Option<(u64, u64, u64, u64)>, online: bool) -> u8 {
    let Some((count, count_cap, types, type_cap)) = drive else { return 0 };
    if !online {
        1
    } else if count >= count_cap {
        4
    } else if types >= type_cap || count as f64 >= count_cap as f64 * 0.75 {
        3
    } else {
        2
    }
}

/// The model of a drive status (`DriveStatus.getModel`).
fn drive_model(status: u8) -> Option<&'static str> {
    Some(match status {
        1 => "mekanism:block/qio_drive/qio_drive_offline",
        2 => "mekanism:block/qio_drive/qio_drive_empty",
        3 => "mekanism:block/qio_drive/qio_drive_partial",
        4 => "mekanism:block/qio_drive/qio_drive_full",
        _ => return None,
    })
}

/// Where each of the 12 drives sits on the array's face, in texels (`DRIVE_PLACEMENTS`).
const DRIVE_PLACEMENTS: [[f32; 2]; 12] =
    [[0.0, 6.0], [-2.0, 6.0], [-4.0, 6.0], [-7.0, 6.0], [-9.0, 6.0], [-11.0, 6.0], [0.0, 0.0], [-2.0, 0.0], [-4.0, 0.0], [-7.0, 0.0], [-9.0, 0.0], [-11.0, 0.0]];

/// What clients need of a drive array: its drives' statuses.
pub fn drives_update_tag(nbt: &Compound) -> Compound {
    let mut tag = Compound::new();
    if let Some(d) = nbt.get(&"drives".into()) {
        tag.insert("drives".into(), d.clone());
    }
    tag
}

/// The drive array's drives (`QIODriveArrayBlockStateModel`): each slot's status model, placed
/// on the face and turned with the array.
pub fn drives_submit(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
    let Some(Tag::ByteArray(drives)) = event.entity.nbt.get(&"drives".into()) else { return };
    let guard = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(models) = guard.as_ref() else { return };
    let states = mod_api::HostBlockStates::block_states(host);
    let (_, y) = facing_turn(event.state.property(&states, "facing").ok().flatten());
    let draw = &mut *event.draw;
    draw.push();
    draw.rotate_about([0.0, 1.0, 0.0], -y, [0.5; 3]);
    for (slot, status) in drives.iter().take(12).enumerate() {
        let Some(model) = drive_model(*status).and_then(|id| models.get(id)) else { continue };
        let [x, y] = DRIVE_PLACEMENTS[slot];
        draw.push();
        draw.translate([x / 16.0, y / 16.0, 0.0]);
        let _ = draw.terrain_model(*model, TerrainModelOptions::default());
        draw.pop();
    }
    draw.pop();
    draw.keep();
}

/// The teleporter's portal cuboid (`tools/convert.py teleporter_portal_model`).
pub const PORTAL: &str = "mekanism:block/teleporter_portal";

fn all_model_ids() -> Vec<String> {
    let mut out = vec![CORE.to_owned(), PORTAL.to_owned()];
    for sprite in VALVE_SPRITES {
        out.extend((0..VALVE_LEVELS).map(|l| valve_model(sprite, l as f32 / VALVE_LEVELS as f32)));
    }
    out.extend((1..=4).filter_map(drive_model).map(str::to_owned));
    for side in CUBE_SIDE_NAMES {
        for part in ["led", "led_lit", "port"] {
            out.push(format!("mekanism:block/energy_cube/side/{part}_{side}"));
        }
    }
    out
}

static MODELS: Mutex<Option<HashMap<String, ModelRef>>> = Mutex::new(None);

/// `standalone_models`: the cube's side parts and core.
pub fn standalone_models(event: &mut mod_api::StandaloneModelsEvent<'_>) {
    event.models.extend(all_model_ids());
}

/// `model_baking_completed`: the new handles.
pub fn resolve(host: &dyn ClientHost) {
    let assets = host.render_assets();
    let mut map = HashMap::new();
    for id in all_model_ids() {
        if let Ok(parsed) = Identifier::parse(&id)
            && let Ok(model) = assets.model(&parsed)
        {
            map.insert(id, model);
        }
    }
    *MODELS.lock().unwrap_or_else(|e| e.into_inner()) = Some(map);
}

/// What clients need of an energy cube: its energy configuration and how full it is (0 to 255).
pub fn cube_update_tag(nbt: &Compound, capacity: i64, creative: bool) -> Compound {
    let mut tag = Compound::new();
    if let Some(c) = nbt.get(&"side_config".into()) {
        tag.insert("side_config".into(), c.clone());
    }
    let stored = if creative { capacity } else { crate::power::energy_of(nbt) };
    let scale = if capacity <= 0 { 0 } else { (stored.clamp(0, capacity) as f64 / capacity as f64 * 255.0) as i64 };
    tag.insert("scale".into(), Tag::Int(scale as i32));
    tag
}

/// The blockstate's turn of a facing (`x`, `y` of the converted variants).
fn facing_turn(facing: Option<&str>) -> (f32, f32) {
    match facing {
        Some("down") => (90.0, 0.0),
        Some("up") => (270.0, 0.0),
        Some("east") => (0.0, 90.0),
        Some("south") => (0.0, 180.0),
        Some("west") => (0.0, 270.0),
        _ => (0.0, 0.0),
    }
}

/// The energy core model (`MekanismModelCache.ENERGY_CORE`), once models have baked.
pub fn core_model() -> Option<ModelRef> {
    MODELS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(CORE).copied()
}

/// The teleporter portal model, once models have baked.
pub fn portal_model() -> Option<ModelRef> {
    MODELS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(PORTAL).copied()
}

/// The energy cube's sides and core (`EnergyCubeModel`, `RenderEnergyCube`).
pub fn cube_submit(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>, creative: bool) {
    let guard = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(models) = guard.as_ref() else { return };
    let states = mod_api::HostBlockStates::block_states(host);
    let facing = event.state.property(&states, "facing").ok().flatten();
    let (x, y) = facing_turn(facing);
    let defaults = if creative { [DataType::Output; 6] } else { sides::cube_defaults() };
    let types = sides::read(&event.entity.nbt, Transmission::Energy, defaults);
    let draw = &mut *event.draw;
    draw.push();
    // Vanilla turns a variant's model by x, then y (`BlockModelRotation`), each clockwise.
    draw.rotate_about([0.0, 1.0, 0.0], -y, [0.5; 3]);
    draw.rotate_about([1.0, 0.0, 0.0], -x, [0.5; 3]);
    for (i, state) in cube_sides(types).into_iter().enumerate() {
        for id in side_models(i, state) {
            if let Some(model) = models.get(&id) {
                let _ = draw.terrain_model(*model, TerrainModelOptions::default());
            }
        }
    }
    draw.pop();
    let scale = match event.entity.nbt.get(&"scale".into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    let tier = tier_of(event.block, "energy_cube").unwrap_or("basic");
    let (Some(tint), Some(core)) = (core_tint(tier, i64::from(scale), 255), models.get(CORE)) else { return };
    // `RenderEnergyCube.submit`: bobbing and turning about y and Mekanism's tilted axis.
    let t = draw.animation_time() as f32;
    let bob = (3.0 * t).to_radians().sin() / 7.0;
    draw.push();
    draw.translate([0.5, 0.5, 0.5]);
    draw.scale([0.4, 0.4, 0.4]);
    draw.translate([0.0, bob, 0.0]);
    draw.rotate_about([0.0, 1.0, 0.0], 4.0 * t, [0.0; 3]);
    let r = std::f32::consts::FRAC_1_SQRT_2;
    draw.rotate_about([0.0, r, r], 36.0 + 4.0 * t, [0.0; 3]);
    let _ = draw.terrain_model_colored(*core, TerrainModelOptions::default(), tint);
    draw.pop();
}

/// What clients need of a fluid tank: its fluid.
pub fn tank_update_tag(nbt: &Compound) -> Compound {
    let mut tag = Compound::new();
    if let Some(f) = nbt.get(&"fluids".into()) {
        tag.insert("fluids".into(), f.clone());
    }
    if let Some(valve) = nbt.get(&crate::tank_valve::FLUID.into()) {
        tag.insert(crate::tank_valve::FLUID.into(), valve.clone());
    }
    tag
}

/// The fluid inside a fluid tank (`RenderFluidTank`): a box from 0.135 to 0.865 across, rising
/// with the fill (steam fills it all, fading in), and the fluid falling from its valve.
pub fn tank_submit(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>, capacity: u32) {
    let tank = tanks::read_fluids(&event.entity.nbt, &[capacity]).remove(0);
    let scale = tank.amount as f32 / capacity.max(1) as f32;
    let fluid = tank.fluid.as_deref().filter(|_| tank.amount > 0);
    let steam = fluid == Some(STEAM);
    if let Some(key) = fluid.and_then(|f| host.fluid_key(f)) {
        let stack = FluidStack::new(key, 1);
        // `SideRender.NOT_DOWN`.
        let mut options = mod_api::FluidBoxOptions::new(false, 0.0);
        if steam {
            let tint = host.fluid_look(&stack).map_or(0xFFFF_FFFF, |l| l.tint);
            let alpha = ((scale + 0.2).min(1.0) * 255.0) as u32;
            options = options.with_argb((alpha << 24) | (tint & 0x00FF_FFFF));
        }
        let top = tank_top(if steam { 1.0 } else { scale });
        let _ = event.draw.fluid_box(&stack, [0.135, 0.12375, 0.135, 0.865, top, 0.865], options);
    }
    // The valve: its fluid falling from the lid to the surface, but not into steam.
    let Some(look) = crate::tank_valve::fluid(&event.entity.nbt)
        .filter(|_| !steam)
        .and_then(|f| host.fluid_key(&f))
        .and_then(|k| host.fluid_look(&FluidStack::new(k, 1)))
    else {
        return;
    };
    let guard = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(model) = guard.as_ref().and_then(|m| m.get(&valve_model(&look.sprite, scale))) {
        let options = TerrainModelOptions::default().with_shade(mod_api::TerrainShade::Off);
        let _ = event.draw.terrain_model_colored(*model, options, look.tint);
    }
}

/// The saved data a broken block's item carries (`keep.rs`).
fn saved(stack: &ItemStack) -> Compound {
    match stack.components().and_then(|c| c.as_nbt().get(&crate::keep::COMPONENT.into()).cloned()) {
        Some(Tag::Compound(c)) => c,
        _ => Compound::new(),
    }
}

/// A row-major 3×4 transform: `translate(t) · scale(s) · rotate(axis, degrees)`.
pub fn transform(t: [f32; 3], s: f32, axis: [f32; 3], degrees: f32) -> [f32; 12] {
    let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt().max(f32::EPSILON);
    let [x, y, z] = axis.map(|a| a / len);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let c1 = 1.0 - cos;
    let r = [
        [cos + x * x * c1, x * y * c1 - z * sin, x * z * c1 + y * sin],
        [y * x * c1 + z * sin, cos + y * y * c1, y * z * c1 - x * sin],
        [z * x * c1 - y * sin, z * y * c1 + x * sin, cos + z * z * c1],
    ];
    [
        s * r[0][0], s * r[0][1], s * r[0][2], t[0],
        s * r[1][0], s * r[1][1], s * r[1][2], t[1],
        s * r[2][0], s * r[2][1], s * r[2][2], t[2],
    ]
}

/// `RenderEnergyCubeItem`: the tier's frame, the sides by the item's configuration (or the
/// defaults) and the core, bobbing and spinning, as full as the item is charged.
struct CubeItem;

/// The item's core at `t` ticks (`RenderEnergyCubeItem.submit`): bobbing, turned `4t` about y,
/// then `36 + 4t` about Mekanism's tilted axis.
pub fn core_at(t: f64) -> [f32; 12] {
    let r = std::f32::consts::FRAC_1_SQRT_2;
    let turn = (4.0 * t).rem_euclid(360.0) as f32;
    let bob = (3.0 * t).to_radians().sin() as f32 / 7.0;
    let a = transform([0.5, 0.5 + 0.4 * bob, 0.5], 0.4, [0.0, 1.0, 0.0], turn);
    let b = transform([0.0; 3], 1.0, [0.0, r, r], 36.0 + turn);
    std::array::from_fn(|i| {
        let (row, col) = (i / 4, i % 4);
        (0..3).map(|k| a[row * 4 + k] * b[k * 4 + col]).sum::<f32>() + if col == 3 { a[i] } else { 0.0 }
    })
}

/// The world's time in ticks with the frame's share of the next. A special renderer isn't given
/// the partial tick, so it is measured from when this tick was first seen, stopping with the game.
fn frame_time(host: &dyn ClientHost) -> f64 {
    static SEEN: Mutex<Option<(i64, std::time::Instant)>> = Mutex::new(None);
    let Some(tick) = host.clock().map(|c| c.game_time) else { return 0.0 };
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let since = match *seen {
        Some((t, at)) if t == tick => at.elapsed().as_secs_f64(),
        _ => {
            *seen = Some((tick, std::time::Instant::now()));
            0.0
        }
    };
    tick as f64 + (since * 20.0).min(1.0)
}

impl SpecialModelRenderer for CubeItem {
    fn extract(&self, host: &dyn ClientHost, stack: &ItemStack, _: &Tag) -> Result<Vec<SpecialModelPart>, String> {
        let id = stack.item().id(host).to_string();
        let tier = tier_of(&id, "energy_cube").unwrap_or("basic");
        let creative = tier == "creative";
        let types = sides::read(&saved(stack), Transmission::Energy, cube_item_types(creative));
        let mut parts = vec![SpecialModelPart::new(format!("mekanism:block/energy_cube/{tier}"))];
        for (i, state) in cube_sides(types).into_iter().enumerate() {
            parts.extend(side_models(i, state).into_iter().map(SpecialModelPart::new));
        }
        let capacity = energy_cubes().iter().find(|c| c.name == tier).map_or(0, |c| c.capacity);
        let stored = if creative { capacity } else { crate::energy_items::stored(stack).unwrap_or(0) };
        if let Some(tint) = core_tint(tier, stored, capacity) {
            parts.push(SpecialModelPart::new(CORE).with_transform(core_at(frame_time(host))).with_tints(vec![tint]));
        }
        Ok(parts)
    }
}

/// `RenderFluidTankItem`: the tank and, inside, its fluid up to its fill.
struct TankItem;

impl SpecialModelRenderer for TankItem {
    fn extract(&self, host: &dyn ClientHost, stack: &ItemStack, _: &Tag) -> Result<Vec<SpecialModelPart>, String> {
        let id = stack.item().id(host).to_string();
        let tier = tier_of(&id, "fluid_tank").unwrap_or("basic");
        let capacity = crate::logistics::fluid_tanks().iter().find(|t| t.0 == tier).map_or(1, |t| t.1);
        let mut parts = vec![SpecialModelPart::new("mekanism:block/fluid_tank").with_tints(vec![0xFF00_0000 | tier_color(tier)])];
        let tank = tanks::read_fluids(&saved(stack), &[capacity]).remove(0);
        if let (Some(fluid), Some(level)) = (tank.fluid.as_deref(), fill_level(tank.amount, capacity)) {
            let lava = fluid == "minecraft:lava";
            let tint = if lava {
                0xFFFF_FFFF
            } else {
                host.fluid_key(fluid).and_then(|k| host.fluid_look(&FluidStack::new(k, 1))).map_or(0xFF3F_76E4, |l| l.tint | 0xFF00_0000)
            };
            let model = format!("mekanism:block/fluid_tank_fill/{}{level}", if lava { "lava_" } else { "" });
            parts.push(SpecialModelPart::new(model).with_tints(vec![tint]));
        }
        Ok(parts)
    }
}

/// Item model select properties (`ComponentItemModel` and the selects on Mekanism components):
/// each answers the component of the same name, except the formula's.
pub const SELECT_PROPERTIES: [&str; 4] = ["mekanism:upgrade_type", "mekanism:module_type", "mekanism:configurator_mode", "mekanism:crafting_formula"];

/// What a select property answers for a stack's components: the component's string, and
/// `encoded` or `invalid` for a formula holding a recipe (`CraftingFormulaStatus`).
pub fn select_value(property: &str, components: Option<&Compound>) -> Option<String> {
    let components = components?;
    if property == "mekanism:crafting_formula" {
        return match components.get(&crate::assemblicator::COMPONENT.into()) {
            Some(Tag::List(l)) if l.is_empty() => None,
            Some(Tag::Compound(c)) if c.is_empty() => None,
            Some(Tag::Compound(c)) if matches!(c.get(&"invalid".into()), Some(Tag::Byte(b)) if *b != 0) => Some("invalid".into()),
            Some(_) => Some("encoded".into()),
            None => None,
        };
    }
    match components.get(&property.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// `register_select_item_model_property`.
pub fn register_select(event: &mut mod_api::RegisterSelectItemModelPropertyEvent<'_>) {
    event.properties.extend(SELECT_PROPERTIES.iter().map(|p| (*p).to_owned()));
}

/// `item_model_select_property`.
pub fn select(event: &mut mod_api::ItemModelSelectPropertyEvent<'_>) {
    if SELECT_PROPERTIES.contains(&event.property) {
        *event.value = select_value(event.property, event.stack.components().map(|c| c.as_nbt()));
    }
}

/// `QIODriveArrayItemModel`: the array with the drives it held when broken, each in its
/// status's model on the face (the statuses `qio.rs` kept in the saved `drives`).
struct DriveArrayItem;

/// The QIO block tint (`QIOBlockTintSource`) is the frequency colour; the item shows white.
pub fn drive_item_parts(drives: &[u8]) -> Vec<SpecialModelPart> {
    let mut parts = vec![SpecialModelPart::new("mekanism:block/qio_drive_array").with_tints(vec![0xFFFF_FFFF, 0xFFFF_FFFF])];
    for (slot, status) in drives.iter().take(12).enumerate() {
        let Some(model) = drive_model(*status) else { continue };
        let [x, y] = DRIVE_PLACEMENTS[slot];
        parts.push(SpecialModelPart::new(model).with_transform(transform([x / 16.0, y / 16.0, 0.0], 1.0, [0.0, 1.0, 0.0], 0.0)));
    }
    parts
}

impl SpecialModelRenderer for DriveArrayItem {
    fn extract(&self, _: &dyn ClientHost, stack: &ItemStack, _: &Tag) -> Result<Vec<SpecialModelPart>, String> {
        let drives = match saved(stack).get(&"drives".into()) {
            Some(Tag::ByteArray(d)) => d.clone(),
            _ => Vec::new(),
        };
        Ok(drive_item_parts(&drives))
    }
}

/// `register_special_model_renderer`: the energy cube's and fluid tank's items.
pub fn register_special(event: &mut mod_api::RegisterSpecialModelRendererEvent<'_>) {
    event.renderers.register_with_context("mekanism:energy_cube".into(), mod_api::SpecialModelContext::Frame, Arc::new(CubeItem));
    event.renderers.register("mekanism:fluid_tank".into(), Arc::new(TankItem));
    event.renderers.register("mekanism:qio_drive_item".into(), Arc::new(DriveArrayItem));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_items_core_spins_and_bobs() {
        let r = std::f32::consts::FRAC_1_SQRT_2;
        let still = transform([0.5; 3], 0.4, [0.0, r, r], 36.0);
        assert!(core_at(0.0).iter().zip(still).all(|(a, b)| (a - b).abs() < 1e-6));
        assert!((core_at(30.0)[7] - (0.5 + 0.4 / 7.0)).abs() < 1e-5);
    }

    #[test]
    fn every_valve_length_was_converted() {
        assert_eq!(valve_model("block/lava_still", 0.5), "mekanism:block/fluid_tank_valve/lava_still_8");
        assert_eq!(valve_model("other:goo", 1.0), "mekanism:block/fluid_tank_valve/liquid_15");
        for id in all_model_ids().iter().filter(|id| id.contains("valve")) {
            let path = format!("{}/assets/mekanism/models/{}.json", env!("CARGO_MANIFEST_DIR"), id.trim_start_matches("mekanism:"));
            assert!(std::path::Path::new(&path).is_file(), "{path}");
        }
    }

    #[test]
    fn the_drive_array_item_shows_its_drives() {
        let parts = drive_item_parts(&[2, 0, 4, 1]);
        assert_eq!(parts.len(), 4, "the array and three drives");
        assert!(drive_item_parts(&[]).len() == 1);
        let at = |p: &SpecialModelPart| [p.transform[3], p.transform[7], p.transform[11]];
        assert_eq!(at(&parts[1]), [DRIVE_PLACEMENTS[0][0] / 16.0, DRIVE_PLACEMENTS[0][1] / 16.0, 0.0]);
        assert_eq!(at(&parts[2]), [DRIVE_PLACEMENTS[2][0] / 16.0, DRIVE_PLACEMENTS[2][1] / 16.0, 0.0]);
    }

    #[test]
    fn cube_faces_follow_the_energy_configuration() {
        // Default: the front gives out (lit), the rest take in (unlit, with ports).
        let s = cube_sides(sides::cube_defaults());
        assert_eq!(s[0], CubeSide::Lit);
        assert!(s[1..].iter().all(|&x| x == CubeSide::Unlit));
        let mut types = sides::cube_defaults();
        types[3] = DataType::None;
        types[4] = DataType::InputOutput;
        let s = cube_sides(types);
        assert_eq!((s[3], s[4]), (CubeSide::Inactive, CubeSide::Lit));
        assert_eq!(side_models(3, CubeSide::Inactive), vec!["mekanism:block/energy_cube/side/led_back".to_owned()]);
        assert_eq!(side_models(0, CubeSide::Lit), vec!["mekanism:block/energy_cube/side/led_lit_front".to_owned(), "mekanism:block/energy_cube/side/port_front".to_owned()]);
        assert!(cube_sides(cube_item_types(true)).iter().all(|&x| x == CubeSide::Lit));
    }

    #[test]
    fn every_model_was_converted() {
        let root = env!("CARGO_MANIFEST_DIR");
        let mut ids = all_model_ids();
        for tier in ["basic", "advanced", "elite", "ultimate", "creative"] {
            ids.push(format!("mekanism:block/energy_cube/{tier}"));
        }
        for level in 1..=FILL_LEVELS {
            ids.push(format!("mekanism:block/fluid_tank_fill/{level}"));
            ids.push(format!("mekanism:block/fluid_tank_fill/lava_{level}"));
        }
        ids.push("mekanism:block/fluid_tank".into());
        for id in ids {
            let path = id.strip_prefix("mekanism:").unwrap();
            let file = format!("{root}/assets/mekanism/models/{path}.json");
            assert!(std::path::Path::new(&file).exists(), "{file}");
        }
    }

    #[test]
    fn the_core_fades_with_the_charge() {
        assert_eq!(core_tint("basic", 0, 5_000), None);
        assert_eq!(core_tint("basic", 5_000, 5_000), Some(0xFF5F_FFB8));
        assert_eq!(core_tint("elite", 1, 1_000_000), Some(0x014B_F8FF));
        assert_eq!(core_tint("ultimate", 1_250, 2_500).map(|t| t >> 24), Some(127));
    }

    #[test]
    fn tank_contents_rise_with_the_fill() {
        assert!((tank_top(0.0) - 0.12375).abs() < 1e-6);
        assert!((tank_top(1.0) - (0.12375 + 0.75225 * 1399.0 / 1400.0)).abs() < 1e-6);
        assert_eq!(fill_level(0, 32_000), None);
        assert_eq!(fill_level(1, 32_000), Some(1));
        assert_eq!(fill_level(16_000, 32_000), Some(8));
        assert_eq!(fill_level(32_000, 32_000), Some(16));
        assert_eq!(tier_of("mekanism:ultimate_fluid_tank", "fluid_tank"), Some("ultimate"));
        assert_eq!(tier_of("mekanism:creative_energy_cube", "energy_cube"), Some("creative"));
    }

    #[test]
    fn selects_answer_their_component() {
        let mut c = Compound::new();
        c.insert("mekanism:upgrade_type".into(), Tag::String("mekanism:speed".into()));
        assert_eq!(select_value("mekanism:upgrade_type", Some(&c)).as_deref(), Some("mekanism:speed"));
        assert_eq!(select_value("mekanism:module_type", Some(&c)), None);
        assert_eq!(select_value("mekanism:crafting_formula", Some(&c)), None);
        let mut f = Compound::new();
        f.insert(crate::assemblicator::COMPONENT.into(), Tag::List(vec![Tag::Int(1)]));
        assert_eq!(select_value("mekanism:crafting_formula", Some(&f)).as_deref(), Some("encoded"));
        let gone = crate::assemblicator::formula_tag(&std::array::from_fn(|_| "a:b".into()), crate::assemblicator::FormulaState::Invalid);
        f.insert(crate::assemblicator::COMPONENT.into(), gone);
        assert_eq!(select_value("mekanism:crafting_formula", Some(&f)).as_deref(), Some("invalid"));
        assert_eq!(select_value("mekanism:upgrade_type", None), None);
    }

    #[test]
    fn drives_show_mekanisms_status() {
        assert_eq!(drive_status(None, true), 0);
        assert_eq!(drive_status(Some((0, 16_000, 0, 128)), false), 1);
        assert_eq!(drive_status(Some((10, 16_000, 1, 128)), true), 2);
        assert_eq!(drive_status(Some((12_000, 16_000, 1, 128)), true), 3);
        assert_eq!(drive_status(Some((10, 16_000, 128, 128)), true), 3);
        assert_eq!(drive_status(Some((16_000, 16_000, 1, 128)), true), 4);
    }

    #[test]
    fn transforms_scale_turn_and_move() {
        let m = transform([0.5; 3], 0.4, [0.0, 1.0, 0.0], 90.0);
        // +x turns to -z about y, then scales and moves.
        let p = [1.0f32, 0.0, 0.0];
        let out = [0, 1, 2].map(|row| m[row * 4] * p[0] + m[row * 4 + 1] * p[1] + m[row * 4 + 2] * p[2] + m[row * 4 + 3]);
        assert!((out[0] - 0.5).abs() < 1e-5 && (out[1] - 0.5).abs() < 1e-5 && (out[2] - 0.1).abs() < 1e-5, "{out:?}");
    }
}
