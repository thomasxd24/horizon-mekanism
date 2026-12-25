//! More looks Mekanism draws with Java code (`client/render`): the wind generator's spinning
//! blades on the block (`RenderWindGenerator`) and its item (`RenderWindGeneratorItem`), and the
//! block colours (`ClientRegistration.registerBlockColorHandlers`: fluid tanks by tier, and
//! `AdditionsClientRegistration`'s plastic blocks and glow panels by their colour).

use mod_api::{BlockEntitySubmitEvent, ClientHost, Compound, Identifier, ItemStack, ModelRef, SpecialModelPart, SpecialModelRenderer, Tag, TerrainModelOptions};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

/// `MekanismModelCache`'s parts drawn by block entity renderers.
const ALARM_BULB: &str = "mekanism:block/industrial_alarm_active_bulb";
const PIGMENT_MIXER_SHAFT: &str = "mekanism:block/pigment_mixer_shaft";
const VIBRATOR_SHAFT: &str = "mekanism:block/vibrator_shaft";
const LIQUIFIER_BLADE: &str = "mekanism:block/liquifier_blade";

/// `GeneratorsModelCache.WIND_GENERATOR_BLADES`.
pub const WIND_BLADES: &str = "mekanismgenerators:block/wind_generator_blades";
/// `GeneratorsBlocks.WIND_GENERATOR`'s block model.
const WIND_GENERATOR: &str = "mekanismgenerators:block/wind_generator";
/// `RenderWindGenerator.BLADE_OFFSET`: where the blades turn, from the block's corner.
const BLADE_OFFSET: [f32; 3] = [0.5, 4.5, 0.5];
/// `RenderWindGeneratorItem.SPEED`: the item's blades turn 16 degrees a tick.
const ITEM_BLADE_SPEED: u32 = 16;

fn model_ids() -> Vec<String> {
    [WIND_BLADES, ALARM_BULB, PIGMENT_MIXER_SHAFT, VIBRATOR_SHAFT, LIQUIFIER_BLADE].map(str::to_owned).to_vec()
}

fn active(host: &dyn ClientHost, event: &BlockEntitySubmitEvent<'_>) -> bool {
    let states = mod_api::HostBlockStates::block_states(host);
    event.state.property(&states, "active").ok().flatten() == Some("true")
}

fn facing(host: &dyn ClientHost, event: &BlockEntitySubmitEvent<'_>) -> Option<&'static str> {
    let states = mod_api::HostBlockStates::block_states(host);
    match event.state.property(&states, "facing").ok().flatten()? {
        "down" => Some("down"),
        "up" => Some("up"),
        "north" => Some("north"),
        "south" => Some("south"),
        "west" => Some("west"),
        "east" => Some("east"),
        _ => None,
    }
}

/// `RenderIndustrialAlarm`: while active, the bulb turns 10 degrees a tick about the alarm's
/// axis, pulsing between 70% and full opacity with its turn.
pub struct AlarmLook;

/// `AlarmRenderState.setRotation`: the bulb's opacity at `rotation` degrees.
pub fn alarm_alpha(rotation: f32) -> f32 {
    0.7 + 0.3 * (((rotation * 2.0) % 360.0) - 180.0).abs() / 180.0
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for AlarmLook {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for AlarmLook {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        if !active(host, event) {
            return;
        }
        let Some(bulb) = model(ALARM_BULB) else { return };
        let face = facing(host, event);
        let draw = &mut *event.draw;
        let rotation = (draw.animation_time() * 10.0 % 360.0) as f32;
        let alpha = (alarm_alpha(rotation) * 255.0) as u32;
        draw.push();
        // The bulb points out of the face the alarm hangs on: turn the block's +y to it.
        let (axis, degrees) = match face {
            Some("down") => ([1.0, 0.0, 0.0], 180.0),
            Some("north") => ([1.0, 0.0, 0.0], -90.0),
            Some("south") => ([1.0, 0.0, 0.0], 90.0),
            Some("east") => ([0.0, 0.0, 1.0], -90.0),
            Some("west") => ([0.0, 0.0, 1.0], 90.0),
            _ => ([0.0, 1.0, 0.0], 0.0),
        };
        draw.rotate_about(axis, degrees, [0.5; 3]);
        draw.translate([0.5, 0.0, 0.5]);
        draw.rotate_about([0.0, 1.0, 0.0], rotation, [0.0; 3]);
        let _ = draw.terrain_model_colored(bulb, TerrainModelOptions::default(), alpha << 24 | 0xFF_FFFF);
        draw.pop();
    }
}

/// `RenderPigmentMixer`: while active, the shaft turns 5 degrees a tick (clockwise from above)
/// about its own axis, set off towards the back by the facing.
pub struct PigmentMixerLook;

#[mod_api::horizon_part]
impl mod_api::BlockPart for PigmentMixerLook {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for PigmentMixerLook {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(shaft) = model(PIGMENT_MIXER_SHAFT) else { return };
        let on = active(host, event);
        let at = match facing(host, event) {
            Some("north") => [7.0 / 16.0, 0.0, 6.0 / 16.0],
            Some("south") => [7.0 / 16.0, 0.0, 0.5],
            Some("west") => [6.0 / 16.0, 0.0, 7.0 / 16.0],
            Some("east") => [0.5, 0.0, 7.0 / 16.0],
            _ => [0.0; 3],
        };
        let draw = &mut *event.draw;
        draw.push();
        // Mekanism draws it only while active (`shouldRender`); the block model has no shaft.
        if on {
            draw.spin([0.0, 1.0, 0.0], [at[0] + 1.0 / 16.0, 0.0, at[2] + 1.0 / 16.0], -5.0, 0.0);
            draw.translate(at);
            let _ = draw.terrain_model(shaft, TerrainModelOptions::default());
            draw.still();
        }
        draw.pop();
        draw.keep();
    }
}

/// `RenderSeismicVibrator`: the shaft rises and falls (`max(0, sin(t / 5))` of 0.625 blocks)
/// while active, and stays where it stopped when not (`clientPiston`).
pub struct VibratorLook;

/// `TileEntitySeismicVibrator.clientPiston` by position: the time it was last drawn and the
/// ticks it has run.
static PISTONS: Mutex<std::collections::BTreeMap<[i32; 3], (f64, f64)>> = Mutex::new(std::collections::BTreeMap::new());

/// The ticks a vibrator has run at `now`: they pass while it is `on`. After a while out of
/// view (or on another clock) it goes on from where it was last seen.
pub fn piston((last, ran): (f64, f64), now: f64, on: bool) -> (f64, f64) {
    let passed = now - last;
    (now, if on && (0.0..20.0).contains(&passed) { ran + passed } else { ran })
}
/// The shaft's lift at animation time `t` ticks.
pub fn vibrator_lift(t: f64) -> f32 {
    0.625 * (t / 5.0).sin().max(0.0) as f32
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for VibratorLook {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for VibratorLook {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(shaft) = model(VIBRATOR_SHAFT) else { return };
        let on = active(host, event);
        let pos = event.pos;
        let draw = &mut *event.draw;
        let now = draw.animation_time();
        let lift = {
            let mut pistons = PISTONS.lock().unwrap_or_else(|e| e.into_inner());
            let kept = pistons.entry(pos).or_insert((now, 0.0));
            *kept = piston(*kept, now, on);
            vibrator_lift(kept.1)
        };
        draw.push();
        draw.translate([0.0, lift, 0.0]);
        let _ = draw.terrain_model(shaft, TerrainModelOptions::default());
        draw.pop();
        if !on {
            draw.keep();
        }
    }
}

/// `RenderNutritionalLiquifier`'s blade: while active, turning 25 degrees a tick about the
/// block's vertical centre line. Over it the paste, and in it the food in the input slot, turning
/// 10 degrees a tick while active, its crumbs flying (`crumbs.rs`).
pub struct LiquifierLook;

/// `RenderNutritionalLiquifier.stages`.
pub const PASTE_STAGES: i32 = 40;

/// The paste's box in blocks at `stage`.
pub fn paste_box(stage: i32) -> [f32; 6] {
    let top = 0.313 + 0.624 * (stage.clamp(0, PASTE_STAGES) as f32 / PASTE_STAGES as f32);
    [0.001, 0.313, 0.001, 0.999, top, 0.999]
}
#[mod_api::horizon_part]
impl mod_api::BlockPart for LiquifierLook {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for LiquifierLook {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(blade) = model(LIQUIFIER_BLADE) else { return };
        let on = active(host, event);
        let look = match event.entity.nbt.get(&crate::liquifier::LOOK.into()) {
            Some(Tag::Compound(c)) => Some(c),
            _ => None,
        };
        let seed = event.pos[0] ^ event.pos[1] ^ event.pos[2];
        let draw = &mut *event.draw;
        let mut food = None;
        if let Some(Tag::Int(stage)) = look.and_then(|c| c.get(&"paste".into()))
            && let Some(paste) = host.fluid_key(crate::liquifier::PASTE)
        {
            let _ = draw.fluid_box(&mod_api::FluidStack::new(paste, 1), paste_box(*stage), mod_api::FluidBoxOptions::new(true, 0.0));
        }
        if let Some(Tag::Compound(item)) = look.and_then(|c| c.get(&"item".into()))
            && let Some(stack) = ItemStack::from_nbt(host, item)
        {
            draw.push();
            draw.translate([0.5, 0.6, 0.5]);
            if on {
                draw.rotate_about([0.0, 1.0, 0.0], (draw.animation_time() * 10.0 % 360.0) as f32, [0.0; 3]);
            }
            draw.item(&stack, mod_api::ItemDisplayContext::Ground, None, seed);
            draw.pop();
            food = Some(stack);
        }
        if on {
            draw.push();
            draw.spin([0.0, 1.0, 0.0], [0.5; 3], 25.0, 0.0);
            let _ = draw.terrain_model(blade, TerrainModelOptions::default());
            draw.still();
            draw.pop();
        }
        match food.filter(|_| on) {
            // The food turns and its crumbs fly: every frame is another one.
            Some(food) => crate::crumbs::draw(host, event.pos, &food, draw),
            None => {
                crate::crumbs::clear(event.pos);
                draw.keep();
            }
        }
    }
}

static MODELS: Mutex<Option<HashMap<String, ModelRef>>> = Mutex::new(None);

/// `standalone_models`.
pub fn standalone_models(event: &mut mod_api::StandaloneModelsEvent<'_>) {
    event.models.extend(model_ids());
}

/// `model_baking_completed`: the new handles.
pub fn resolve(host: &dyn ClientHost) {
    let assets = host.render_assets();
    let mut map = HashMap::new();
    for id in model_ids() {
        if let Ok(parsed) = Identifier::parse(&id)
            && let Ok(model) = assets.model(&parsed)
        {
            map.insert(id, model);
        }
    }
    *MODELS.lock().unwrap_or_else(|e| e.into_inner()) = Some(map);
}

fn model(id: &str) -> Option<ModelRef> {
    MODELS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(id).copied()
}

/// Client ticks counted while a world runs (`RenderWindGeneratorItem`'s `lastTicksUpdated`).
static CLIENT_TICKS: AtomicU32 = AtomicU32::new(0);

/// `client_tick_post`: moves the items' blades on.
pub fn client_tick(host: &dyn ClientHost) {
    if host.local_player().is_some() {
        CLIENT_TICKS.fetch_add(1, Ordering::Relaxed);
    }
}

/// What clients need of a wind generator: how fast its blades turn (degrees a tick, absent
/// while it stands still).
pub fn wind_update_tag(nbt: &Compound) -> Compound {
    let mut tag = Compound::new();
    if let Some(Tag::Float(bits)) = nbt.get(&"spin".into())
        && f32::from_bits(*bits) > 0.0
    {
        tag.insert("spin".into(), Tag::Float(*bits));
    }
    tag
}

/// The yaw `MekanismRenderer.rotate(pose, direction, 0, 180, 90, 270)` gives a facing.
fn facing_yaw(facing: Option<&str>) -> f32 {
    match facing {
        Some("south") => 180.0,
        Some("west") => 90.0,
        Some("east") => 270.0,
        _ => 0.0,
    }
}

/// The blades' axis (+z turned by `yaw` about +y), in the block's frame.
pub fn blade_axis(yaw: f32) -> [f32; 3] {
    let (sin, cos) = yaw.to_radians().sin_cos();
    [sin, 0.0, cos]
}

/// `RenderWindGenerator.submit`: the blades at the top of the tower, facing the block's way,
/// turning about their hub while the generator runs.
pub fn wind_submit(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
    let Some(blades) = model(WIND_BLADES) else { return };
    let states = mod_api::HostBlockStates::block_states(host);
    let yaw = facing_yaw(event.state.property(&states, "facing").ok().flatten());
    let spin = match event.entity.nbt.get(&"spin".into()) {
        Some(Tag::Float(bits)) => f32::from_bits(*bits),
        _ => 0.0,
    };
    let draw = &mut *event.draw;
    draw.push();
    if spin > 0.0 {
        draw.spin(blade_axis(yaw), BLADE_OFFSET, spin, 0.0);
    }
    draw.translate(BLADE_OFFSET);
    draw.rotate_about([0.0, 1.0, 0.0], yaw, [0.0; 3]);
    let _ = draw.terrain_model(blades, TerrainModelOptions::default());
    draw.still();
    draw.pop();
    draw.keep();
}

/// `RenderWindGeneratorItem`: the tower and its blades, turning 16 degrees a tick.
struct WindItem;

impl SpecialModelRenderer for WindItem {
    fn extract(&self, _: &dyn ClientHost, _: &ItemStack, _: &Tag) -> Result<Vec<SpecialModelPart>, String> {
        let angle = (CLIENT_TICKS.load(Ordering::Relaxed).wrapping_mul(ITEM_BLADE_SPEED) % 360) as f32;
        Ok(vec![
            SpecialModelPart::new(WIND_GENERATOR),
            SpecialModelPart::new(WIND_BLADES).with_transform(crate::visuals::transform(BLADE_OFFSET, 1.0, [0.0, 0.0, 1.0], angle)),
        ])
    }
}

/// `AdditionsBlocks`' coloured families (`registerBlockColorHandles`): each comes in the 18
/// colours, named `<colour>_<family>`.
const COLOURED_FAMILIES: [&str; 15] = [
    "plastic",
    "slick_plastic",
    "plastic_glow",
    "reinforced_plastic",
    "plastic_road",
    "plastic_transparent",
    "plastic_stairs",
    "plastic_slab",
    "plastic_fence",
    "plastic_fence_gate",
    "plastic_glow_stairs",
    "plastic_glow_slab",
    "plastic_transparent_stairs",
    "plastic_transparent_slab",
    "glow_panel",
];

/// The coloured blocks and their colours (`IColoredBlock.getColor().getPackedColor()`).
fn coloured_blocks() -> Vec<(String, u32)> {
    let mut out = Vec::new();
    for (colour, rgb) in crate::transporters::COLORS {
        for family in COLOURED_FAMILIES {
            out.push((format!("mekanismadditions:{colour}_{family}"), 0xFF00_0000 | rgb));
        }
    }
    out
}

/// `register_block_tint_sources`: tint index 0 of each coloured block takes its colour, and of
/// a fluid tank its tier's (`BaseTier.getPackedColor`).
pub fn register_block_tints(event: &mut mod_api::RegisterBlockTintSourcesEvent<'_>) {
    for (block, argb) in coloured_blocks() {
        event.sources.register(vec![mod_api::VanillaTint::Constant(argb).into()], vec![block]);
    }
    for tier in ["basic", "advanced", "elite", "ultimate", "creative"] {
        let argb = 0xFF00_0000 | crate::visuals::tier_color(tier);
        event.sources.register(vec![mod_api::VanillaTint::Constant(argb).into()], vec![format!("mekanism:{tier}_fluid_tank")]);
    }
    let qio = [crate::qio::DRIVE_ARRAY, crate::qio::DASHBOARD, crate::qio::IMPORTER, crate::qio::EXPORTER, crate::qio::REDSTONE_ADAPTER];
    event.sources.register(vec![mod_api::TintLayer::Source(std::sync::Arc::new(crate::qio_select::BlockTint))], qio.map(str::to_owned).to_vec());
}

/// Item model select properties answered here: the geiger counter's `ClientRadiationScale` and
/// the walkie-talkie's channel (a select on its `walkie_data`), and the Robit's skin
/// (`RenderRobitItem`).
pub const SELECTS: [&str; 3] = ["mekanism:client_radiation", "mekanismadditions:walkie_data", "mekanism:robit_skin"];

/// `RadiationScale`'s names, by `radiation::scale`.
const RADIATION_SCALES: [&str; 6] = ["NONE", "LOW", "MEDIUM", "ELEVATED", "HIGH", "EXTREME"];

/// The walkie-talkie's case (`{channel, running}`, as the converter writes it).
pub fn walkie_case(channel: i32, running: bool) -> String {
    format!("channel={channel},running={running}")
}

/// `item_model_select_property`.
pub fn select(event: &mut mod_api::ItemModelSelectPropertyEvent<'_>) {
    match event.property {
        // `ClientRadiation.getClientScale`: the radiation where this client's player stands.
        "mekanism:client_radiation" => {
            let scale = crate::radiation::scale(crate::helmet_hud::exposure().rate);
            *event.value = RADIATION_SCALES.get(scale).map(|s| (*s).to_owned());
        }
        "mekanismadditions:walkie_data" => {
            let (channel, running) = crate::walkie::data(event.stack);
            *event.value = Some(walkie_case(channel, running));
        }
        "mekanism:robit_skin" => *event.value = event.stack.components().and_then(|c| crate::robit::text(c.as_nbt(), crate::robit::SKIN)),
        _ => {}
    }
}

/// `item_model_property`: a configuration card holding data (`ConfigCardEncoded`), a cardboard
/// box holding a block (`has_component` `mekanism:block_data`).
pub fn condition(event: &mut mod_api::ItemModelPropertyEvent<'_>) {
    match event.property {
        "mekanism:config_card" => event.value = crate::config_card::Card::of(event.stack).is_some(),
        "mekanism:block_data" => {
            event.value = event.stack.components().is_some_and(|c| c.as_nbt().get(&crate::cardboard::COMPONENT.into()).is_some());
        }
        _ => {}
    }
}

/// Item tint sources computed here.
pub const TINTS: [&str; 2] = ["mekanism:color_component", "mekanism:color_modulation_unit"];

/// `ColorComponent`: a QIO item's `mekanism:color` (an `EnumColor`), dark grey without one.
pub fn qio_colour(components: Option<&Compound>) -> u32 {
    let colour = components.and_then(|c| c.get(&"mekanism:color".into())).and_then(|t| match t {
        Tag::String(s) => {
            let s = s.to_string_lossy();
            crate::transporters::COLORS.iter().find(|(name, _)| *name == s).map(|c| c.1)
        }
        Tag::Int(i) => crate::transporters::COLORS.get(usize::try_from(*i).ok()?).map(|c| c.1),
        _ => None,
    });
    colour.map_or(0xFF55_5555, |rgb| 0xFF00_0000 | rgb)
}

/// `register_item_tint_sources`.
pub fn register_tints(event: &mut mod_api::RegisterItemTintSourcesEvent<'_>) {
    event.sources.extend(TINTS.iter().map(|t| (*t).to_owned()));
}

/// `item_tint_source`.
pub fn tint(event: &mut mod_api::ItemTintSourceEvent<'_>) {
    match event.source {
        "mekanism:color_component" => event.color = qio_colour(event.stack.components().map(|c| c.as_nbt())),
        // `ColorModulationTint`: the unit's colour, white without one.
        "mekanism:color_modulation_unit" => event.color = 0xFF00_0000 | crate::mekasuit_model::colour_of(event.stack),
        _ => {}
    }
}

/// `register_special_model_renderer`.
pub fn register_special(event: &mut mod_api::RegisterSpecialModelRendererEvent<'_>) {
    event.renderers.register_with_context("mekanismgenerators:wind_generator_model".into(), mod_api::SpecialModelContext::FRAME, std::sync::Arc::new(WindItem));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vibrators_shaft_stays_where_it_stopped() {
        let ran = piston(piston((100.0, 0.0), 104.0, true), 107.0, true);
        assert_eq!(ran, (107.0, 7.0));
        assert_eq!(piston(ran, 110.0, false), (110.0, 7.0));
        // Out of view for a minute: no jump.
        assert_eq!(piston(ran, 1300.0, true), (1300.0, 7.0));
    }

    #[test]
    fn paste_stands_by_the_tanks_fill() {
        assert_eq!([0, 1, 500, 1000].map(crate::liquifier::paste_stage), [0, 1, 20, 40]);
        assert!((paste_box(40)[4] - 0.937).abs() < 1e-6);
    }

    #[test]
    fn the_alarm_pulses_and_the_vibrator_lifts() {
        assert!((alarm_alpha(0.0) - 1.0).abs() < 1e-6);
        assert!((alarm_alpha(90.0) - 0.7).abs() < 1e-6);
        assert_eq!(vibrator_lift(0.0), 0.0);
        assert!((vibrator_lift(5.0 * std::f64::consts::FRAC_PI_2) - 0.625).abs() < 1e-6);
        // Below zero the shaft rests.
        assert_eq!(vibrator_lift(5.0 * 4.0), 0.0);
    }

    #[test]
    fn blades_face_the_generators_front() {
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5);
        assert!(near(blade_axis(facing_yaw(Some("north"))), [0.0, 0.0, 1.0]));
        assert!(near(blade_axis(facing_yaw(Some("south"))), [0.0, 0.0, -1.0]));
        assert!(near(blade_axis(facing_yaw(Some("west"))), [1.0, 0.0, 0.0]));
        assert!(near(blade_axis(facing_yaw(Some("east"))), [-1.0, 0.0, 0.0]));
    }

    #[test]
    fn only_turning_blades_reach_clients() {
        let mut nbt = Compound::new();
        assert!(wind_update_tag(&nbt).is_empty());
        nbt.insert("spin".into(), Tag::Float(0.0f32.to_bits()));
        assert!(wind_update_tag(&nbt).is_empty());
        nbt.insert("spin".into(), Tag::Float(12.5f32.to_bits()));
        assert_eq!(wind_update_tag(&nbt).get(&"spin".into()), Some(&Tag::Float(12.5f32.to_bits())));
    }

    #[test]
    fn the_converted_cases_are_what_the_properties_answer() {
        let root = env!("CARGO_MANIFEST_DIR");
        let walkie = std::fs::read_to_string(format!("{root}/assets/mekanismadditions/items/walkie_talkie.json")).unwrap();
        assert!(walkie.contains(&format!("\"{}\"", walkie_case(3, true))), "{walkie}");
        let geiger = std::fs::read_to_string(format!("{root}/assets/mekanism/items/geiger_counter.json")).unwrap();
        for s in RADIATION_SCALES {
            assert!(geiger.contains(&format!("\"{s}\"")), "{s}");
        }
    }

    #[test]
    fn qio_items_take_their_colour() {
        assert_eq!(qio_colour(None), 0xFF55_5555);
        let mut c = Compound::new();
        c.insert("mekanism:color".into(), Tag::String("red".into()));
        assert_eq!(qio_colour(Some(&c)), 0xFFFF_383C);
    }

    #[test]
    fn every_coloured_block_exists_in_its_colour() {
        let root = env!("CARGO_MANIFEST_DIR");
        let blocks = coloured_blocks();
        assert_eq!(blocks.len(), 270);
        for (id, _) in &blocks {
            let name = id.strip_prefix("mekanismadditions:").unwrap();
            let file = format!("{root}/assets/mekanismadditions/blockstates/{name}.json");
            assert!(std::path::Path::new(&file).exists(), "{file}");
        }
        // The item models carry the same colour as a constant tint.
        let red = blocks.iter().find(|(id, _)| id == "mekanismadditions:red_plastic").unwrap().1;
        assert_eq!(red as i32, -51140);
    }

    #[test]
    fn every_model_was_converted() {
        let root = env!("CARGO_MANIFEST_DIR");
        for id in model_ids().into_iter().chain([WIND_GENERATOR.to_owned()]) {
            let (ns, path) = id.split_once(':').unwrap();
            let file = format!("{root}/assets/{ns}/models/{path}.json");
            assert!(std::path::Path::new(&file).exists(), "{file}");
        }
    }
}
