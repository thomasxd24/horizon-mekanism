//! The radial mode menu (`GuiRadialSelector`, `IRadialModeItem`, `IRadialModule`,
//! `PacketRadialModeChange`).
//!
//! Holding the mode key (N) with a configurator, an atomic disassembler, a flamethrower or a
//! Meka-Tool in the main hand opens a ring of its modes around the cursor; a click or letting go
//! of the key picks the one under the cursor. The Meka-Tool's ring lists its radial modules
//! (excavation speed, blasting power, vein mining) and picking one opens a ring of its values.
//! A tap of the key still steps the mode (`configurator.rs`).
//!
//! Each wedge shows its mode's icon (`IRadialMode.icon`, 24 pixels over the label) as
//! Mekanism's do.
//!
//! Adapted: the ring is drawn with flat wedges; the
//! selection follows the cursor over a free pointer (Mekanism also frees it); the key's release
//! is read from the screen's key events, so a key bound to a mouse button picks only by click.

use crate::modules::{self, Container};
use mod_api::{ClientHost, Compound, Flow, Hand, ItemStack, PayloadCodec, PayloadId, PlayerRef, Registrar, ServerHost, Tag, ToServer};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::MOD_ID;
/// Ticks the key is held before the ring opens.
const HOLD: u32 = 5;
const INNER: f32 = 34.0;
const OUTER: f32 = 86.0;

/// The Meka-Tool's radial modules and their mode settings, with the ring's label keys.
const TOOL_MODULES: [(&str, &str, &str); 3] = [
    ("mekanism:excavation_escalation_unit", "efficiency", "radial.mekanism.excavation_speed"),
    ("mekanism:blasting_unit", "blast_radius", "radial.mekanism.blasting_power"),
    ("mekanism:vein_mining_unit", "extended_mode", "radial.mekanism.vein"),
];

/// `PacketRadialModeChange`: set the main hand item's mode (`module` and `setting` name a
/// Meka-Tool module's setting; empty for the item's own mode).
#[derive(PayloadCodec)]
pub struct RadialPick {
    item: String,
    module: String,
    setting: String,
    value: i32,
}

/// A pick made in a screen hook, sent on the next client tick (sending needs the mutable host).
static SEND: Mutex<Option<RadialPick>> = Mutex::new(None);

static PICK: OnceLock<ToServer<RadialPick>> = OnceLock::new();

/// One wedge: its label and what picking it does.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub label: String,
    pub pick: Pick,
    pub current: bool,
    /// The GUI sprite of its icon (`IRadialMode.icon`), if it has one.
    pub icon: Option<String>,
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

/// The atomic disassembler's (`DisassemblerMode`: fast shares the extreme icon, vein the
/// Meka-Tool's).
pub fn disassembler_icon(mode: &str) -> String {
    if mode == "vein" {
        return "mekanism:radial/vein_normal".to_owned();
    }
    let speed = if mode == "fast" { "extreme" } else { mode };
    format!("mekanism:radial/speed_{speed}")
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

#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// Sets the item's own mode, or a module setting, to this value.
    Set { module: String, setting: String, value: u32 },
    /// Opens the values of a Meka-Tool module's setting.
    Open { module: String, setting: String },
}

struct Open {
    item: String,
    entries: Vec<Entry>,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);
static HELD: AtomicU32 = AtomicU32::new(0);
static PENDING: AtomicU32 = AtomicU32::new(0);
/// The ring was picked from a hook that can't close screens; the next client tick closes it.
static CLOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The wedge under `at`, from the ring's centre, of `n` wedges starting at the top, clockwise;
/// none inside the hole.
pub fn sector(at: [f32; 2], centre: [f32; 2], n: usize) -> Option<usize> {
    let (dx, dy) = (at[0] - centre[0], at[1] - centre[1]);
    if n == 0 || dx.hypot(dy) < INNER * 0.5 {
        return None;
    }
    let step = std::f32::consts::TAU / n as f32;
    let a = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU);
    Some((((a + step / 2.0) / step) as usize) % n)
}

fn tr(host: &dyn ClientHost, key: &str) -> String {
    crate::mb_screen::tr(host, key, &[])
}

fn component(stack: &ItemStack, id: &str) -> Option<String> {
    match stack.components()?.as_nbt().get(&id.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

fn own(label: String, value: usize, current: bool, icon: Option<String>) -> Entry {
    Entry { label, pick: Pick::Set { module: String::new(), setting: String::new(), value: value as u32 }, current, icon }
}

/// The ring for `stack`: its modes, or the Meka-Tool's modules (`module`: one module's values).
fn entries(host: &dyn ClientHost, stack: &ItemStack, module: Option<(&str, &str)>) -> Option<Vec<Entry>> {
    let id = stack.item().id(host);
    Some(match id.as_str() {
        "mekanism:configurator" => {
            let now = crate::configurator::mode(stack);
            crate::configurator::MODES.iter().enumerate().map(|(i, m)| own(crate::hud::configurator_label(host, m), i, *m == now, configurator_icon(m))).collect()
        }
        crate::disassembler::ID => {
            let now = crate::disassembler::mode(stack);
            let modes = crate::disassembler::Mode::ALL.iter().enumerate().filter(|(_, m)| m.enabled());
            modes.map(|(i, m)| own(tr(host, &m.lang()), i, *m == now, Some(disassembler_icon(m.name())))).collect()
        }
        crate::weapons::FLAMETHROWER => {
            let now = component(stack, crate::weapons::FLAMETHROWER_MODE).unwrap_or_else(|| "combat".into());
            crate::weapons::Mode::ALL.iter().enumerate().map(|(i, m)| own(tr(host, &format!("flamethrower.mekanism.{}", m.name())), i, m.name() == now, None)).collect()
        }
        _ if modules::kind_of(stack) == Some(modules::Kind::Tool) => {
            let c = Container::of(stack);
            match module {
                None => TOOL_MODULES
                    .iter()
                    .filter(|(m, s, _)| c.enabled(m).is_some() && c.setting(m, s).is_some())
                    .map(|(m, s, label)| Entry { label: tr(host, label), pick: Pick::Open { module: (*m).into(), setting: (*s).into() }, current: false, icon: tool_icon(s, None) })
                    .collect(),
                Some((m, s)) => {
                    let now = c.setting(m, s)?;
                    tool_values(m, s, c.count(m))
                        .into_iter()
                        .enumerate()
                        .map(|(i, key)| Entry { label: tr(host, &key), pick: Pick::Set { module: m.into(), setting: s.into(), value: i as u32 }, current: i == now, icon: tool_icon(s, Some(i)) })
                        .collect()
                }
            }
        }
        _ => return None,
    })
    .filter(|e: &Vec<Entry>| !e.is_empty())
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

fn main_hand(host: &dyn ClientHost) -> Option<ItemStack> {
    let player = host.local_player()?;
    host.living(player.entity())?.hand_item(host, Hand::Main)
}

/// The mode key each client tick: `down` whether it is held, `clicks` the presses since the
/// last. A tap steps the mode (`step(back)`); holding it opens the ring when the item has one.
pub fn key_tick(host: &mut dyn ClientHost, down: bool, clicks: u32, mut step: impl FnMut(&mut dyn ClientHost)) {
    if host.mod_screen() != Some(MOD_ID) {
        *OPEN.lock().unwrap() = None;
    }
    let pick = SEND.lock().unwrap().take();
    if let Some(pick) = pick
        && let Some(token) = PICK.get()
    {
        let _ = token.send(host, &pick);
    }
    if CLOSE.swap(false, Ordering::Relaxed) && host.mod_screen() == Some(MOD_ID) {
        host.mod_screen_close(MOD_ID);
    }
    let pending = PENDING.fetch_add(clicks, Ordering::Relaxed) + clicks;
    if down {
        let held = HELD.fetch_add(1, Ordering::Relaxed) + 1;
        if held == HOLD
            && let Some(stack) = main_hand(host)
            && let Some(list) = entries(host, &stack, None)
            && host.mod_screen_open(MOD_ID)
        {
            crate::seismic::forget();
            *OPEN.lock().unwrap() = Some(Open { item: stack.item().id(host), entries: list });
            PENDING.store(0, Ordering::Relaxed);
        }
        return;
    }
    HELD.store(0, Ordering::Relaxed);
    if pending > 0 && !is_open(host) {
        PENDING.store(0, Ordering::Relaxed);
        for _ in 0..pending.min(8) {
            step(host);
        }
    }
}

fn is_open(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(MOD_ID) && OPEN.lock().unwrap().is_some()
}

fn centre(screen: &mod_api::ScreenView<'_>) -> [f32; 2] {
    let r = screen.rect;
    [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0]
}

/// Draws the ring (`screen_render_post`).
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderPostEvent<'_>) {
    if !is_open(host) {
        return;
    }
    let open = OPEN.lock().unwrap();
    let Some(open) = open.as_ref() else { return };
    let c = centre(event.screen);
    let n = open.entries.len();
    let hovered = sector(event.screen.mouse, c, n);
    let draw = &mut *event.draw;
    let step = std::f32::consts::TAU / n as f32;
    let point = |a: f32, r: f32| [c[0] + r * a.sin(), c[1] - r * a.cos()];
    for (i, e) in open.entries.iter().enumerate() {
        let colour = if hovered == Some(i) {
            0xC0_5A_8C_FF
        } else if e.current {
            0xB0_3C_7A_3C
        } else {
            0xA0_20_20_20
        };
        let (from, to) = (i as f32 * step - step / 2.0, i as f32 * step + step / 2.0);
        let parts = 6;
        for k in 0..parts {
            let a0 = from + (to - from) * k as f32 / parts as f32 + 0.01;
            let a1 = from + (to - from) * (k + 1) as f32 / parts as f32 - if k + 1 == parts { 0.01 } else { 0.0 };
            draw.quad([point(a0, INNER), point(a0, OUTER), point(a1, OUTER), point(a1, INNER)], colour);
        }
        let mid = point(i as f32 * step, (INNER + OUTER) / 2.0);
        // `GuiRadialSelector`: the icon 24 pixels wide above the middle, the label under it.
        let icon = e.icon.as_deref().is_some_and(|id| crate::gui::whole(draw, id, [(mid[0] - 12.0).round(), (mid[1] - 20.0).round(), 24.0, 24.0], None));
        let scale = if icon { 0.8 } else { 0.7 };
        let w = draw.text_width(&e.label) * scale;
        let y = if icon { mid[1] + 9.0 * scale } else { mid[1] - 3.0 };
        draw.text_scaled(&e.label, [mid[0] - w / 2.0, y], 0xCC_FF_FF_FF, true, scale);
    }
}

fn choose(host: &dyn ClientHost, at: [f32; 2], screen: &mod_api::ScreenView<'_>) -> bool {
    let mut open = OPEN.lock().unwrap();
    let Some(o) = open.as_mut() else { return false };
    let Some(i) = sector(at, centre(screen), o.entries.len()) else { return false };
    match o.entries[i].pick.clone() {
        Pick::Open { module, setting } => {
            if let Some(stack) = main_hand(host)
                && let Some(list) = entries(host, &stack, Some((&module, &setting)))
            {
                o.entries = list;
            }
            false
        }
        Pick::Set { module, setting, value } => {
            *SEND.lock().unwrap() = Some(RadialPick { item: o.item.clone(), module, setting, value: value as i32 });
            *open = None;
            true
        }
    }
}

/// A left click picks the wedge under the cursor.
pub fn clicked(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    if !is_open(host) || event.button != 0 {
        return Flow::Continue;
    }
    if choose(host, event.screen.mouse, event.screen) {
        CLOSE.store(true, Ordering::Relaxed);
    }
    Flow::Cancel
}

/// Letting go of the mode key picks the wedge under the cursor.
pub fn key_released(host: &dyn ClientHost, event: &mut mod_api::ScreenKeyReleasedPreEvent<'_>) -> Flow {
    if !is_open(host) || host.mod_key(MOD_ID, "mode").is_none_or(|(k, _)| k != event.key) {
        return Flow::Continue;
    }
    // A module's values stay open until one is picked.
    if choose(host, event.screen.mouse, event.screen) {
        CLOSE.store(true, Ordering::Relaxed);
    }
    Flow::Cancel
}

/// Server: applies a pick to the main hand item, if it is still the one picked for.
fn apply(host: &mut dyn ServerHost, player: PlayerRef, pick: &RadialPick) -> Option<()> {
    let living = host.living(player.entity())?;
    let mut stack = living.hand_item(&*host, Hand::Main)?;
    if stack.item().id(&*host) != pick.item {
        return None;
    }
    let v = usize::try_from(pick.value).ok()?;
    let mut patch = Compound::new();
    let json = match pick.item.as_str() {
        "mekanism:configurator" => {
            let m = *crate::configurator::MODES.get(v)?;
            patch.insert(crate::configurator::COMPONENT.into(), Tag::String(m.into()));
            format!("{{\"translate\":\"configurator.mekanism.configure_state\",\"color\":\"gray\",\"with\":[{}]}}", crate::configurator::mode_json(m))
        }
        crate::disassembler::ID => {
            let m = *crate::disassembler::Mode::ALL.get(v).filter(|m| m.enabled())?;
            patch.insert(crate::disassembler::MODE.into(), Tag::String(m.name().into()));
            format!("{{\"translate\":\"radial.mekanism.excavation_speed.{}\",\"color\":\"dark_purple\"}}", m.name())
        }
        crate::weapons::FLAMETHROWER => {
            let m = *crate::weapons::Mode::ALL.get(v)?;
            patch.insert(crate::weapons::FLAMETHROWER_MODE.into(), Tag::String(m.name().into()));
            format!("{{\"translate\":\"flamethrower.mekanism.mode_change\",\"color\":\"gray\",\"with\":[{{\"translate\":\"flamethrower.mekanism.{}\"}}]}}", m.name())
        }
        _ if modules::kind_of(&stack) == Some(modules::Kind::Tool) => {
            let mut c = Container::of(&stack);
            c.enabled(&pick.module)?;
            let now = c.setting(&pick.module, &pick.setting)?;
            if v >= tool_values(&pick.module, &pick.setting, c.count(&pick.module)).len() {
                return None;
            }
            if v != now && !c.cycle(&pick.module, &pick.setting, v as i32 - now as i32) {
                return None;
            }
            stack = modules::rewrite(&stack, &c);
            modules::mode_change_json(&pick.setting, &modules::value_label(&pick.setting, v))
        }
        _ => return None,
    };
    if !patch.is_empty() {
        stack.apply_components(&patch).ok()?;
    }
    living.set_hand_item(host, Hand::Main, Some(stack)).ok()?;
    crate::configurator::actionbar(host, player, &json);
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

    #[test]
    fn the_ring_starts_at_the_top_and_goes_clockwise() {
        let c = [100.0, 100.0];
        assert_eq!(sector([100.0, 40.0], c, 4), Some(0), "above");
        assert_eq!(sector([160.0, 100.0], c, 4), Some(1), "right");
        assert_eq!(sector([100.0, 160.0], c, 4), Some(2), "below");
        assert_eq!(sector([40.0, 100.0], c, 4), Some(3), "left");
        assert_eq!(sector([101.0, 101.0], c, 4), None, "the hole");
        assert_eq!(sector([100.0, 40.0], c, 0), None);
        // Three wedges: just left of the top is still the first.
        assert_eq!(sector([95.0, 40.0], c, 3), Some(0));
    }

    #[test]
    fn every_wedge_icon_is_a_converted_sprite() {
        let mut icons: Vec<String> = crate::configurator::MODES.iter().map(|m| configurator_icon(m).unwrap()).collect();
        icons.extend(crate::disassembler::Mode::ALL.iter().map(|m| disassembler_icon(m.name())));
        for (setting, n) in [("efficiency", 6), ("blast_radius", 5), ("extended_mode", 2)] {
            icons.push(tool_icon(setting, None).unwrap());
            icons.extend((0..n).map(|v| tool_icon(setting, Some(v)).unwrap()));
        }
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
