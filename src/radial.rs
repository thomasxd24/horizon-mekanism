//! The radial mode menu (`GuiRadialSelector`, `IRadialModeItem`, `IRadialModuleContainerItem`,
//! `PacketRadialModeChange`).
//!
//! With a configurator, an atomic disassembler or a Meka-Tool with a radial module in the main
//! hand (else the off hand), the mode key (N) opens a ring of its modes on the first tick it is
//! down, and the ring stays while the key is held (`ClientTickHandler.onTick`). Any mouse button
//! picks the wedge the mouse points to and leaves the ring open, the wheel steps the mode, and
//! letting go of the key picks and closes. Other keys, Escape too, do nothing. These items' mode
//! isn't stepped by a tap of the key (`MekanismKeyHandler.handModeSwitchKey`).
//!
//! The Meka-Tool's ring lists its radial modules (excavation speed, blasting power, vein mining);
//! picking one opens the ring of its values, with a back button in the middle. With a single
//! radial module its values are the ring.
//!
//! Adapted: when the held item turns into another radial item while the ring is open, Mekanism
//! sends the wedge under the mouse to the new item by its number; here the server refuses it.

use crate::modules::{self, Container};
use mod_api::{ClientHost, Compound, DrawContext, Flow, GuiVertex, Hand, ItemStack, PayloadCodec, PayloadId, PlayerRef, Registrar, ServerHost, Tag, ToServer};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::MOD_ID;

const KEY: &str = "mode";
const CONFIGURATOR: &str = "mekanism:configurator";
const TOOL: &str = "mekanism:meka_tool";

/// `DRAWS`: the steps of a whole turn.
const DRAWS: f32 = 720.0;
const INNER: f32 = 40.0;
const OUTER: f32 = 100.0;
const MIDDLE_DISTANCE: f32 = (INNER + OUTER) / 2.0;
const SELECT_RADIUS: f32 = 10.0;
const SELECT_RADIUS_WITH_PARENT: f32 = 20.0;
const TEXT_SCALE: f32 = 0.8;
/// `Font.lineHeight`.
const LINE_HEIGHT: f32 = 9.0;

/// `EnumColor`'s colours used here.
const DARK_BLUE: u32 = 0x36_6B_D0;
const DARK_RED: u32 = 0xC9_07_1F;
const ORANGE: u32 = 0xFF_A1_60;
const BRIGHT_GREEN: u32 = 0x75_FF_89;
const AQUA: u32 = 0x30_FF_F9;
const RED: u32 = 0xFF_38_3C;
const PINK: u32 = 0xD5_5E_CB;
const YELLOW: u32 = 0xFF_DD_4F;
const WHITE: u32 = 0xFF_FF_FF;

/// A Meka-Tool radial module (`NestedRadialMode`): its id, its mode setting, and the label key
/// and colour of its wedge.
struct ToolModule {
    id: &'static str,
    setting: &'static str,
    label: &'static str,
    color: u32,
}

const TOOL_MODULES: [ToolModule; 3] = [
    ToolModule { id: "mekanism:excavation_escalation_unit", setting: "efficiency", label: "radial.mekanism.excavation_speed", color: YELLOW },
    ToolModule { id: "mekanism:blasting_unit", setting: "blast_radius", label: "radial.mekanism.blasting_power", color: DARK_BLUE },
    ToolModule { id: "mekanism:vein_mining_unit", setting: "extended_mode", label: "radial.mekanism.vein", color: AQUA },
];

/// `PacketRadialModeChange`: set the mode of the item in the main hand, or the off hand (`off`).
/// `module` names the Meka-Tool module it is for; empty for the item's own mode.
#[derive(PayloadCodec)]
pub struct RadialPick {
    off: bool,
    item: String,
    module: String,
    value: i32,
}

/// Picks made in a screen hook, sent on the next client tick (sending needs the mutable host).
static SEND: Mutex<Vec<RadialPick>> = Mutex::new(Vec::new());

static PICK: OnceLock<ToServer<RadialPick>> = OnceLock::new();

/// One wedge (`IRadialMode`): its label and what picking it does.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    label: String,
    /// The label's colour (`sliceName`).
    text: u32,
    /// The colour of its segment while it is the current mode (`color`).
    color: u32,
    /// The GUI sprite of its icon (`icon`).
    icon: Option<String>,
    pick: Pick,
    current: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pick {
    /// Sets the item's own mode, or the open module's setting, to this value.
    Set(usize),
    /// Opens the values of a Meka-Tool module (its place in [`TOOL_MODULES`]).
    Open(usize),
}

/// The configurator modes' icons (`ConfiguratorMode`: the transmission type's, else its own).
pub fn configurator_icon(mode: &str) -> Option<String> {
    let id = match mode {
        "configurate_items" => "transmission/items",
        "configurate_fluids" => "transmission/fluids",
        "configurate_chemicals" => "transmission/chemicals",
        "configurate_energy" => "transmission/energy",
        "configurate_heat" => "transmission/heat",
        "empty" => "radial/empty",
        "rotate" => "radial/rotate",
        "wrench" => "radial/wrench",
        _ => return None,
    };
    Some(format!("mekanism:{id}"))
}

/// `ConfiguratorMode`'s colours.
fn configurator_color(mode: &str) -> u32 {
    match mode {
        "empty" => DARK_RED,
        "rotate" => YELLOW,
        "wrench" => PINK,
        _ => BRIGHT_GREEN,
    }
}

/// `ConfiguratorMode.sliceName`: a configurating mode is named by its transmission type alone.
fn configurator_label(mode: &str) -> String {
    match mode.strip_prefix("configurate_") {
        Some(t) => format!("transmission.mekanism.{t}"),
        None => format!("configurator.mekanism.{mode}"),
    }
}

/// The atomic disassembler's (`DisassemblerMode`: fast shares the extreme icon, vein the
/// Meka-Tool's).
pub fn disassembler_icon(mode: &str) -> String {
    if mode == "vein" {
        return "mekanism:radial/vein_normal".to_owned();
    }
    let speed = if mode == "fast" { "extreme" } else { mode };
    format!("mekanism:radial/speed_{speed}")
}

/// `DisassemblerMode`'s colours.
fn disassembler_color(mode: &str) -> u32 {
    match mode {
        "slow" => PINK,
        "fast" => RED,
        "vein" => AQUA,
        "off" => WHITE,
        _ => BRIGHT_GREEN,
    }
}

/// A Meka-Tool module setting's value icon (`ExcavationMode`, `BlastRadius`, the vein modes),
/// or the module's own (`value` none: its nested ring's, `NestedRadialMode`).
pub fn tool_icon(setting: &str, value: Option<usize>) -> Option<String> {
    let id = match (setting, value) {
        ("efficiency", None) => "speed_normal".to_owned(),
        ("efficiency", Some(v)) => format!("speed_{}", modules::EXCAVATION.get(v)?.replace("super_fast", "super")),
        ("blast_radius", None) => "blasting_low".to_owned(),
        ("blast_radius", Some(v)) => format!("blasting_{}", modules::RADIUS.get(v)?),
        ("extended_mode", None | Some(0)) => "vein_normal".to_owned(),
        ("extended_mode", Some(1)) => "vein_extended".to_owned(),
        _ => return None,
    };
    Some(format!("mekanism:radial/{id}"))
}

/// The colours of `ExcavationMode`, `BlastRadius` and the vein modes, by value.
fn tool_color(setting: &str, value: usize) -> u32 {
    let colors: &[u32] = match setting {
        "efficiency" => &[WHITE, PINK, BRIGHT_GREEN, YELLOW, ORANGE, RED],
        "blast_radius" => &[WHITE, BRIGHT_GREEN, YELLOW, ORANGE, RED],
        _ => &[AQUA, PINK],
    };
    colors.get(value).copied().unwrap_or(WHITE)
}

/// What an item's first ring holds (`RadialData`): two equal ones are the same ring.
#[derive(Clone, Debug, PartialEq)]
enum Root {
    /// The item's own modes, by its id.
    Item(&'static str),
    /// The Meka-Tool's radial modules (places in [`TOOL_MODULES`]) with how many values each has.
    Tool(Vec<(usize, usize)>),
}

impl Root {
    fn item(&self) -> &'static str {
        match self {
            Root::Item(id) => id,
            Root::Tool(_) => TOOL,
        }
    }

    /// The module whose values are shown with `opened` picked: a lone module needs no picking.
    fn module(&self, opened: Option<usize>) -> Option<usize> {
        match self {
            Root::Item(_) => None,
            Root::Tool(list) if list.len() == 1 => Some(list[0].0),
            Root::Tool(_) => opened,
        }
    }

    /// Whether `module`'s values can be opened from the first ring.
    fn nests(&self, module: usize) -> bool {
        matches!(self, Root::Tool(list) if list.len() > 1 && list.iter().any(|(m, _)| *m == module))
    }
}

/// The Meka-Tool's enabled radial modules, in the order they were installed
/// (`IRadialModuleContainerItem.getRadialData`). Vein mining is there only with
/// `mekaToolExtendedMining` (`ModuleVeinMiningUnit.addRadialModes`).
fn tool_modules(c: &Container, extended_mining: bool) -> Vec<(usize, usize)> {
    let place = |id: &str| TOOL_MODULES.iter().position(|t| t.id == id && (t.setting != "extended_mode" || extended_mining));
    let enabled = c.modules.iter().filter(|m| m.enabled);
    enabled.filter_map(|m| place(&m.id).map(|i| (i, tool_values(TOOL_MODULES[i].id, TOOL_MODULES[i].setting, m.amount).len()))).collect()
}

/// `getRadialData`: the first ring of `stack`, if it has one.
fn root(host: &dyn ClientHost, stack: &ItemStack) -> Option<Root> {
    match stack.item().id(host).as_str() {
        CONFIGURATOR => Some(Root::Item(CONFIGURATOR)),
        crate::disassembler::ID => Some(Root::Item(crate::disassembler::ID)),
        _ if modules::kind_of(stack) == Some(modules::Kind::Tool) => {
            let list = tool_modules(&Container::of(stack), crate::config::gear::MEKATOOL_EXTENDED_MINING.get());
            (!list.is_empty()).then_some(Root::Tool(list))
        }
        _ => None,
    }
}

/// Whether `stack` opens a ring, so the mode key doesn't step it (`IModeItem.isModeItem` without
/// radial items).
pub fn has_ring(host: &dyn ClientHost, stack: &ItemStack) -> bool {
    root(host, stack).is_some()
}

/// The open ring (`GuiRadialSelector`).
struct Open {
    /// In the off hand.
    off: bool,
    root: Root,
    /// The module opened from the first ring (`parents` isn't empty).
    module: Option<usize>,
    /// The wedge the mouse points to, as last drawn.
    selection: Option<usize>,
    over_back: bool,
    /// `ScrollIncrementer`: what is left of the wheel's steps, and when it last turned.
    scrolled: f64,
    scrolled_at: u64,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);
/// Whether the key was down on the last tick: its later clicks are repeats.
static DOWN: AtomicBool = AtomicBool::new(false);

/// The angle in degrees from `size`'s middle to the mouse, clockwise from the right; none within
/// the middle (`SELECT_RADIUS`, or the back button). Mekanism takes the mouse in whole pixels.
fn aim(mouse: [f32; 2], size: [f32; 2], nested: bool) -> Option<f32> {
    let (dx, dy) = (mouse[0].trunc() - size[0] / 2.0, mouse[1].trunc() - size[1] / 2.0);
    let middle = if nested { SELECT_RADIUS_WITH_PARENT } else { SELECT_RADIUS };
    (dx.hypot(dy) > middle).then(|| dy.atan2(dx).to_degrees())
}

/// The wedge at `angle` of `n` wedges starting at the top, clockwise.
fn sector(angle: f32, n: usize) -> usize {
    let target = (angle + 180.0 / n as f32 + 90.0).rem_euclid(360.0);
    ((target * (n as f32 / 360.0)) as usize).min(n - 1)
}

/// Where wedge `i` of `n` starts, in degrees.
fn wedge_start(i: usize, n: usize) -> f32 {
    -90.0 + 360.0 * (-0.5 + i as f32) / n as f32
}

/// The middle of wedge `i` of `n`, from the ring's centre.
fn wedge_middle(i: usize, n: usize) -> [f32; 2] {
    let angle = (270.0 + 360.0 * (i as f32 / n as f32)).to_radians();
    [angle.cos() * MIDDLE_DISTANCE, angle.sin() * MIDDLE_DISTANCE]
}

/// `VertexConsumer.setColor` with float parts, as ARGB.
fn argb([r, g, b]: [f32; 3], a: f32) -> u32 {
    let byte = |v: f32| (v * 255.0) as u8;
    u32::from_be_bytes([a, r, g, b].map(byte))
}

fn grey(v: f32, a: f32) -> u32 {
    argb([v, v, v], a)
}

/// `EnumColor.getColor`: the parts of `rgb` from 0 to 1.
fn parts(rgb: u32) -> [f32; 3] {
    let [_, r, g, b] = rgb.to_be_bytes();
    [r, g, b].map(|v| f32::from(v) / 255.0)
}

/// `TorusRenderState.buildVertices`: a triangle strip from `start` over `size` degrees between
/// two radii, a step each half degree.
fn torus(centre: [f32; 2], start: f32, size: f32, [inner, outer]: [f32; 2], argb: u32) -> Vec<[GuiVertex; 3]> {
    let at = |step: u32, r: f32| {
        let (sin, cos) = (start + step as f32 / DRAWS * 360.0).to_radians().sin_cos();
        GuiVertex { pos: [centre[0] + r * cos, centre[1] + r * sin], argb }
    };
    let steps = (DRAWS * (size / 360.0)) as u32;
    let mut out = Vec::with_capacity(2 * steps as usize);
    for i in 0..steps {
        let (a, b, c, d) = (at(i, outer), at(i, inner), at(i + 1, outer), at(i + 1, inner));
        out.push([a, b, c]);
        out.push([b, c, d]);
    }
    out
}

fn tr(host: &dyn ClientHost, key: &str) -> String {
    crate::mb_screen::tr(host, key, &[])
}

/// The wedges of `root`'s first ring, or of its module `opened`, for `stack` as it is now.
fn entries(host: &dyn ClientHost, stack: &ItemStack, root: &Root, opened: Option<usize>) -> Vec<Entry> {
    match root {
        Root::Item(CONFIGURATOR) => {
            let now = crate::configurator::mode(stack);
            let modes = crate::configurator::MODES.iter().enumerate();
            modes
                .map(|(i, m)| {
                    let color = configurator_color(m);
                    Entry { label: tr(host, &configurator_label(m)), text: color, color, icon: configurator_icon(m), pick: Pick::Set(i), current: *m == now }
                })
                .collect()
        }
        Root::Item(_) => {
            let now = crate::disassembler::mode(stack);
            let modes = crate::disassembler::Mode::ALL.iter().enumerate().filter(|(_, m)| m.enabled());
            modes
                .map(|(i, m)| Entry {
                    label: tr(host, &m.lang()),
                    // `DisassemblerMode.getTextComponent` gives the colour to `translate` as an
                    // argument, not as the text's colour: its labels are white.
                    text: WHITE,
                    color: disassembler_color(m.name()),
                    icon: Some(disassembler_icon(m.name())),
                    pick: Pick::Set(i),
                    current: *m == now,
                })
                .collect()
        }
        Root::Tool(list) => match root.module(opened) {
            None => list
                .iter()
                .map(|(m, _)| {
                    let t = &TOOL_MODULES[*m];
                    Entry { label: tr(host, t.label), text: t.color, color: t.color, icon: tool_icon(t.setting, None), pick: Pick::Open(*m), current: false }
                })
                .collect(),
            Some(m) => {
                let t = &TOOL_MODULES[m];
                let c = Container::of(stack);
                let now = c.setting(t.id, t.setting);
                tool_values(t.id, t.setting, c.count(t.id))
                    .iter()
                    .enumerate()
                    .map(|(i, key)| {
                        let color = tool_color(t.setting, i);
                        Entry { label: tr(host, key), text: color, color, icon: tool_icon(t.setting, Some(i)), pick: Pick::Set(i), current: now == Some(i) }
                    })
                    .collect()
            }
        },
    }
}

/// The label keys of a radial module setting's values open with `installed` modules.
pub fn tool_values(module: &str, setting: &str, installed: u8) -> Vec<String> {
    let open = modules::def_of(module).and_then(|d| d.configs.iter().find(|c| c.name() == setting)).map_or(0, |c| c.open(installed));
    match setting {
        "efficiency" => modules::EXCAVATION.iter().take(open).map(|v| format!("radial.mekanism.excavation_speed.{v}")).collect(),
        "blast_radius" => modules::RADIUS.iter().take(open).map(|v| format!("radial.mekanism.blasting_power.{v}")).collect(),
        "extended_mode" => vec!["radial.mekanism.vein.normal".into(), "radial.mekanism.vein.extended".into()],
        _ => Vec::new(),
    }
}

fn hand(off: bool) -> Hand {
    if off { Hand::Off } else { Hand::Main }
}

fn held(host: &dyn ClientHost, off: bool) -> Option<ItemStack> {
    let player = host.local_player()?;
    host.living(player.entity())?.hand_item(host, hand(off))
}

/// `updateSelection`: goes into the module or back out of it, or says what to send for a mode
/// that isn't the current one.
fn update(host: &dyn ClientHost, open: &mut Open) -> Option<RadialPick> {
    let Some(at) = open.selection else {
        if open.over_back {
            open.over_back = false;
            open.module = None;
        }
        return None;
    };
    let stack = held(host, open.off)?;
    let list = entries(host, &stack, &open.root, open.module);
    let entry = list.get(at)?;
    match entry.pick {
        Pick::Open(module) => {
            open.module = Some(module);
            open.selection = None;
            None
        }
        Pick::Set(_) if entry.current => None,
        Pick::Set(value) => {
            let module = open.root.module(open.module).map_or("", |m| TOOL_MODULES[m].id);
            Some(RadialPick { off: open.off, item: open.root.item().to_owned(), module: module.to_owned(), value: value as i32 })
        }
    }
}

fn send(host: &mut dyn ClientHost, pick: &RadialPick) {
    if let Some(token) = PICK.get() {
        let _ = token.send(host, pick);
    }
}

/// `MekKeyHandler.isRadialPressed`: the key or mouse button itself is read too, as a mapping is
/// let go when a screen opens. A binding without a modifier stays pressed whatever modifier is
/// held, and so does one that is a modifier key.
fn pressed(host: &dyn ClientHost) -> bool {
    if host.is_down(MOD_ID, KEY) {
        return true;
    }
    let Some((key, needed)) = host.mod_key(MOD_ID, KEY) else { return false };
    (host.modifiers().bits & needed.bits == needed.bits || is_modifier(&key)) && host.is_key_down(&key)
}

/// `KeyModifier.isKeyCodeModifier`.
fn is_modifier(key: &str) -> bool {
    [".shift", ".control", ".alt"].iter().any(|k| key.ends_with(k))
}

/// `GuiRadialSelector.removed`: the ring closes and the wedge under the mouse is picked. False
/// when none was open.
fn removed(host: &mut dyn ClientHost) -> bool {
    let taken = OPEN.lock().unwrap().take();
    let Some(mut open) = taken else { return false };
    if let Some(pick) = update(&*host, &mut open) {
        send(host, &pick);
    }
    true
}

/// The mode key each client tick, with its `clicks` since the last: a press steps the mode of an
/// item without a ring (`step`), and the ring is open while the key is held
/// (`ClientTickHandler.onTick`).
pub fn key_tick(host: &mut dyn ClientHost, clicks: u32, mut step: impl FnMut(&mut dyn ClientHost)) {
    // `MekKeyBinding.setDown`: a press counts, its repeats don't.
    let down = host.is_down(MOD_ID, KEY);
    if !DOWN.swap(down, Ordering::Relaxed) {
        for _ in 0..clicks.min(8) {
            step(host);
        }
    }
    let picks = std::mem::take(&mut *SEND.lock().unwrap());
    for pick in &picks {
        send(host, pick);
    }
    let ours = host.mod_screen() == Some(MOD_ID);
    if !ours {
        removed(host);
    } else if OPEN.lock().unwrap().is_none() {
        // Another of the mod's screens.
        return;
    }
    let found = if pressed(&*host) { [false, true].into_iter().find_map(|off| Some((off, root(&*host, &held(&*host, off)?)?))) } else { None };
    let Some((off, root)) = found else {
        if removed(host) {
            host.mod_screen_close(MOD_ID);
        }
        return;
    };
    // `hasMatchingData`.
    if OPEN.lock().unwrap().as_ref().is_some_and(|o| o.off == off && o.root == root) {
        return;
    }
    let old = OPEN.lock().unwrap().take();
    let mut module = None;
    if let Some(mut old) = old {
        // `tryInheritCurrentPath`: the same module's ring if it is still there.
        module = old.module.filter(|m| root.nests(*m));
        if module.is_none()
            && let Some(pick) = update(&*host, &mut old)
        {
            send(host, &pick);
        }
    } else {
        if !host.mod_screen_open(MOD_ID) {
            return;
        }
        crate::seismic::forget();
    }
    *OPEN.lock().unwrap() = Some(Open { off, root, module, selection: None, over_back: false, scrolled: 0.0, scrolled_at: 0 });
}

fn is_open(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(MOD_ID) && OPEN.lock().unwrap().is_some()
}

/// `shouldHideCrosshair`: the back button is where the crosshair would be.
pub fn hides_crosshair(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(MOD_ID) && OPEN.lock().unwrap().as_ref().is_some_and(|o| o.module.is_some())
}

/// Draws the ring (`extractRadialState`).
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderPostEvent<'_>) {
    if !is_open(host) {
        return;
    }
    let mut open = OPEN.lock().unwrap();
    let Some(open) = open.as_mut() else { return };
    let Some(stack) = held(host, open.off) else { return };
    let list = entries(host, &stack, &open.root, open.module);
    let n = list.len();
    if n == 0 {
        return;
    }
    let mouse = event.screen.mouse;
    let draw = &mut *event.draw;
    let size = draw.size();
    let c = [size[0] / 2.0, size[1] / 2.0];
    let nested = open.module.is_some();
    let ring = [INNER, OUTER];
    let angle_size = 360.0 / n as f32;

    draw.triangles(&torus(c, 0.0, 360.0, ring, grey(0.3, 0.5)));
    if let Some(i) = list.iter().position(|e| e.current) {
        draw.triangles(&torus(c, wedge_start(i, n), angle_size, ring, argb(parts(list[i].color), 0.3)));
    }
    let angle = aim(mouse, size, nested);
    open.selection = angle.map(|a| sector(a, n));
    open.over_back = nested && angle.is_none();
    if let (Some(angle), Some(i)) = (angle, open.selection) {
        // The highlight around the mouse, then the wedge it points to.
        draw.triangles(&torus(c, angle - 180.0 / n as f32, angle_size, ring, grey(0.8, 0.3)));
        draw.triangles(&torus(c, wedge_start(i, n), angle_size, ring, grey(0.6, 0.7)));
    }
    if nested {
        let color = if open.over_back { grey(0.8, 0.3) } else { grey(0.3, 0.5) };
        draw.triangles(&torus(c, 0.0, 360.0, [0.0, SELECT_RADIUS_WITH_PARENT], color));
        crate::gui::whole(draw, "mekanism:radial/back", [c[0] - 12.0, c[1] - 18.0, 24.0, 24.0], None);
    }
    for (i, icon) in list.iter().enumerate().filter_map(|(i, e)| Some((i, e.icon.as_deref()?))) {
        let [x, y] = wedge_middle(i, n);
        // `Math.round`: halves go up.
        let at = [(x - 12.0 + 0.5).floor(), (y - 20.0 + 0.5).floor()];
        crate::gui::whole(draw, icon, [c[0] + at[0], c[1] + at[1], 24.0, 24.0], None);
    }
    let white = crate::config::client::WHITE_RADIAL_TEXT.get();
    if nested {
        label(draw, &tr(host, "gui.mekanism.back"), c, WHITE);
    }
    for (i, e) in list.iter().enumerate() {
        let [x, y] = wedge_middle(i, n);
        label(draw, &e.label, [c[0] + x, c[1] + y], if white { WHITE } else { e.text });
    }
}

/// A label centred under `at`, a line down, at 0.8 of the size.
fn label(draw: &mut dyn DrawContext, text: &str, at: [f32; 2], rgb: u32) {
    let x = (-draw.text_width(text) / 2.0).trunc();
    draw.text_scaled(text, [at[0] + x * TEXT_SCALE, at[1] + LINE_HEIGHT * TEXT_SCALE], 0xCC00_0000 | rgb, true, TEXT_SCALE);
}

/// `mouseClicked`: any button picks the wedge under the mouse, or goes back; the ring stays open.
pub fn clicked(host: &dyn ClientHost) -> Flow {
    if !is_open(host) {
        return Flow::Continue;
    }
    if let Some(open) = OPEN.lock().unwrap().as_mut()
        && let Some(pick) = update(host, open)
    {
        SEND.lock().unwrap().push(pick);
    }
    Flow::Cancel
}

/// `ScrollIncrementer.scroll`, one step at most: `left` is what is left of the earlier turns,
/// dropped after a second.
fn scroll_step(left: &mut f64, since: u64, delta: f64) -> i64 {
    if since > 1000 {
        *left = 0.0;
    }
    let total = *left + delta;
    *left = total % 1.0;
    (total.trunc() as i64).clamp(-1, 1)
}

/// `mouseScrolled`: the wheel sets the mode after or before the current one.
pub fn scrolled(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseScrolledPreEvent<'_>) -> Flow {
    if !is_open(host) || event.scroll[1] == 0.0 {
        return Flow::Continue;
    }
    let mut open = OPEN.lock().unwrap();
    let Some(open) = open.as_mut() else { return Flow::Continue };
    let now = host.millis();
    let shift = scroll_step(&mut open.scrolled, now.saturating_sub(open.scrolled_at), event.scroll[1]);
    open.scrolled_at = now;
    if shift == 0 {
        return Flow::Cancel;
    }
    let Some(stack) = held(host, open.off) else { return Flow::Cancel };
    let list = entries(host, &stack, &open.root, open.module);
    // The ring of modules has no current one.
    if let Some(at) = list.iter().position(|e| e.current) {
        open.selection = Some((at as i64 + shift).rem_euclid(list.len() as i64) as usize);
        if let Some(pick) = update(host, open) {
            SEND.lock().unwrap().push(pick);
        }
    }
    Flow::Cancel
}

/// `keyPressed`: the ring takes every key and does nothing with it, so Escape doesn't close it.
pub fn key_pressed(host: &dyn ClientHost) -> Flow {
    if is_open(host) { Flow::Cancel } else { Flow::Continue }
}

/// Server: applies a pick to the item it was made for, if it is still in that hand
/// (`PacketRadialModeChange.handle`). Mekanism says nothing on the action bar.
fn apply(host: &mut dyn ServerHost, player: PlayerRef, pick: &RadialPick) -> Option<()> {
    let living = host.living(player.entity())?;
    let mut stack = living.hand_item(&*host, hand(pick.off))?;
    if stack.item().id(&*host) != pick.item {
        return None;
    }
    let v = usize::try_from(pick.value).ok()?;
    let mut patch = Compound::new();
    match pick.item.as_str() {
        CONFIGURATOR => {
            let m = *crate::configurator::MODES.get(v)?;
            patch.insert(crate::configurator::COMPONENT.into(), Tag::String(m.into()));
        }
        crate::disassembler::ID => {
            let m = *crate::disassembler::Mode::ALL.get(v).filter(|m| m.enabled())?;
            patch.insert(crate::disassembler::MODE.into(), Tag::String(m.name().into()));
        }
        _ if modules::kind_of(&stack) == Some(modules::Kind::Tool) => {
            let mut c = Container::of(&stack);
            let open = tool_modules(&c, crate::config::gear::MEKATOOL_EXTENDED_MINING.get());
            let (at, values) = open.into_iter().find(|(m, _)| TOOL_MODULES[*m].id == pick.module)?;
            let t = &TOOL_MODULES[at];
            if v >= values || c.setting(t.id, t.setting)? == v || !c.set_value(t.id, t.setting, pick.value) {
                return None;
            }
            stack = modules::rewrite(&stack, &c);
        }
        _ => return None,
    }
    if !patch.is_empty() {
        stack.apply_components(&patch).ok()?;
    }
    living.set_hand_item(host, hand(pick.off), Some(stack)).ok()?;
    Some(())
}

pub fn register(r: &mut dyn Registrar) {
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<RadialPick>(PayloadId("mekanism:radial_pick".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        apply(host, player, &value);
        Ok(())
    });
    let _ = PICK.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [f32; 2] = [200.0, 200.0];

    fn at(mouse: [f32; 2], n: usize) -> Option<usize> {
        aim(mouse, SIZE, false).map(|a| sector(a, n))
    }

    #[test]
    fn the_ring_starts_at_the_top_and_goes_clockwise() {
        assert_eq!(at([100.0, 40.0], 4), Some(0), "above");
        assert_eq!(at([160.0, 100.0], 4), Some(1), "right");
        assert_eq!(at([100.0, 160.0], 4), Some(2), "below");
        assert_eq!(at([40.0, 100.0], 4), Some(3), "left");
        assert_eq!(at([101.0, 101.0], 4), None, "the middle");
        // Three wedges: just left of the top is still the first.
        assert_eq!(at([95.0, 40.0], 3), Some(0));
        // Outside the ring still points to a wedge.
        assert_eq!(at([199.0, 100.0], 4), Some(1));
    }

    #[test]
    fn the_middle_is_wider_with_a_back_button() {
        assert!(aim([110.0, 100.0], SIZE, false).is_none(), "10 pixels are the middle");
        assert!(aim([111.9, 100.0], SIZE, false).is_some());
        assert!(aim([120.0, 100.0], SIZE, true).is_none());
        assert!(aim([121.0, 100.0], SIZE, true).is_some());
    }

    #[test]
    fn the_torus_steps_half_a_degree_between_its_radii() {
        let c = [100.0, 50.0];
        let whole = torus(c, 0.0, 360.0, [INNER, OUTER], 0x7F4C_4C4C);
        assert_eq!(whole.len(), 1440);
        for v in whole.iter().flatten() {
            let r = (v.pos[0] - c[0]).hypot(v.pos[1] - c[1]);
            assert!((r - INNER).abs() < 0.01 || (r - OUTER).abs() < 0.01, "{r}");
            assert_eq!(v.argb, 0x7F4C_4C4C);
        }
        // The first of four wedges: 45 degrees either side of the top.
        let wedge = torus(c, wedge_start(0, 4), 90.0, [INNER, OUTER], 0);
        assert_eq!(wedge.len(), 360);
        let half = std::f32::consts::FRAC_1_SQRT_2 * OUTER;
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.01;
        assert!(near(wedge[0][0].pos, [c[0] - half, c[1] - half]), "{:?}", wedge[0]);
        assert!(near(wedge[359][1].pos, [c[0] + half, c[1] - half]), "{:?}", wedge[359]);
        // Mekanism's strip stops at the last whole step.
        assert_eq!(torus(c, 0.0, 360.0 / 7.0, [INNER, OUTER], 0).len(), 204);
    }

    #[test]
    fn icons_and_labels_sit_in_the_middle_of_their_wedge() {
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.01;
        assert!(near(wedge_middle(0, 4), [0.0, -70.0]));
        assert!(near(wedge_middle(1, 4), [70.0, 0.0]));
        assert!(near(wedge_middle(2, 4), [0.0, 70.0]));
        for n in 2..=8 {
            for i in 0..n {
                let [x, y] = wedge_middle(i, n);
                assert_eq!(at([100.5 + x, 100.5 + y], n), Some(i), "{i} of {n}");
            }
        }
    }

    #[test]
    fn colours_are_cut_to_bytes_as_mekanisms() {
        assert_eq!(grey(0.3, 0.5), 0x7F4C_4C4C);
        assert_eq!(grey(0.6, 0.7), 0xB299_9999);
        assert_eq!(grey(0.8, 0.3), 0x4CCC_CCCC);
        assert_eq!(argb(parts(WHITE), 0.3), 0x4CFF_FFFF);
        assert_eq!(configurator_color("configurate_heat"), BRIGHT_GREEN);
        assert_eq!(configurator_label("configurate_heat"), "transmission.mekanism.heat");
        assert_eq!(configurator_label("wrench"), "configurator.mekanism.wrench");
        assert_eq!((tool_color("efficiency", 5), tool_color("blast_radius", 0), tool_color("extended_mode", 1)), (RED, WHITE, PINK));
    }

    #[test]
    fn the_wheel_steps_once_and_forgets_after_a_second() {
        let mut left = 0.0;
        assert_eq!(scroll_step(&mut left, 0, 0.5), 0);
        assert_eq!(scroll_step(&mut left, 100, 0.5), 1);
        assert_eq!(scroll_step(&mut left, 100, -3.0), -1, "one step at most");
        assert_eq!(scroll_step(&mut left, 100, 0.75), 0);
        assert_eq!(scroll_step(&mut left, 1001, 0.5), 0, "the rest is dropped");
    }

    #[test]
    fn the_tools_first_ring_lists_enabled_modules_in_order() {
        let mut c = Container::default();
        assert!(tool_modules(&c, true).is_empty());
        c.install(modules::Kind::Tool, "mekanism:vein_mining_unit", 1);
        assert!(tool_modules(&c, false).is_empty(), "no extended mining");
        let lone = Root::Tool(tool_modules(&c, true));
        assert_eq!(lone, Root::Tool(vec![(2, 2)]));
        assert_eq!(lone.module(None), Some(2), "a lone module's values are the ring");
        assert!(!lone.nests(2));
        c.install(modules::Kind::Tool, "mekanism:excavation_escalation_unit", 1);
        let both = Root::Tool(tool_modules(&c, true));
        assert_eq!(both, Root::Tool(vec![(2, 2), (0, 3)]));
        assert_eq!((both.module(None), both.module(Some(0))), (None, Some(0)));
        assert!(both.nests(0) && !both.nests(1));
        c.set_enabled("mekanism:excavation_escalation_unit", false);
        assert_eq!(Root::Tool(tool_modules(&c, true)), lone);
    }

    #[test]
    fn a_modifier_key_is_told_by_its_name() {
        assert!(is_modifier("key.keyboard.left.shift") && is_modifier("key.keyboard.right.alt") && is_modifier("key.keyboard.left.control"));
        assert!(!is_modifier("key.keyboard.n") && !is_modifier("key.mouse.4"));
    }

    #[test]
    fn every_wedge_icon_is_a_converted_sprite() {
        let mut icons: Vec<String> = crate::configurator::MODES.iter().map(|m| configurator_icon(m).unwrap()).collect();
        icons.extend(crate::disassembler::Mode::ALL.iter().map(|m| disassembler_icon(m.name())));
        for (setting, n) in [("efficiency", 6), ("blast_radius", 5), ("extended_mode", 2)] {
            icons.push(tool_icon(setting, None).unwrap());
            icons.extend((0..n).map(|v| tool_icon(setting, Some(v)).unwrap()));
        }
        icons.push("mekanism:radial/back".to_owned());
        assert_eq!(tool_icon("efficiency", Some(4)).as_deref(), Some("mekanism:radial/speed_super"));
        assert_eq!(disassembler_icon("fast"), "mekanism:radial/speed_extreme");
        let root = env!("CARGO_MANIFEST_DIR");
        for id in icons {
            let path = id.strip_prefix("mekanism:").unwrap();
            assert!(std::path::Path::new(root).join(format!("assets/mekanism/textures/gui/sprites/{path}.png")).exists(), "{id}");
        }
    }

    #[test]
    fn tool_rings_open_what_the_installed_modules_allow() {
        assert_eq!(tool_values("mekanism:excavation_escalation_unit", "efficiency", 1).len(), 3);
        assert_eq!(tool_values("mekanism:excavation_escalation_unit", "efficiency", 4).len(), 6);
        assert_eq!(tool_values("mekanism:blasting_unit", "blast_radius", 2).len(), 3);
        assert_eq!(tool_values("mekanism:vein_mining_unit", "extended_mode", 1), vec!["radial.mekanism.vein.normal".to_owned(), "radial.mekanism.vein.extended".to_owned()]);
    }
}
