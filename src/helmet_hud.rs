//! The MekaSuit helmet's HUD (`HUDRenderer`, drawn while a MekaSuit helmet is worn): a compass
//! in the bottom left with the block position, the energy of each MekaSuit piece and held
//! Meka-Tool in the top left, and the modules' readouts (`addHUDElements`) up the right edge:
//! vision enhancement and gravitational modulation on or off, the jetpack unit's mode and
//! hydrogen, the nutritional injection unit's paste, the dosimeter's dose and the geiger unit's
//! dose rate (with their decay times). It sways a little with the player's turning (`hudJitter`).
//!
//! The radiation the client shows comes from the server once a second when it changes by what
//! the display shows (`PacketEnvironmentalRadiationData`, `PacketPlayerRadiationData`).
//!
//! Adapted: the compass is drawn flat with the GUI's triangles (Mekanism: its ring texture in a
//! tilted picture-in-picture); it doesn't avoid the subtitles. Colours, opacity, jitter and the
//! compass are settings (`settings.rs`), as `ClientConfig`'s.

use crate::modules::{Container, Kind};
use mod_api::{ClientHost, DrawContext, EquipmentSlot, GuiVertex, ItemStack, PayloadCodec, PayloadId, Registrar, ToClient};
use std::sync::{Mutex, OnceLock};

/// `client.hudColor`, `hudWarningColor`, `hudDangerColor` at `hudOpacity` 0.4.
pub const REGULAR: u32 = 0x66_40_F5_F0;
pub const FADED: u32 = 0x66_20_7A_78;
pub const WARNING: u32 = 0x66_FF_DD_4F;
pub const DANGER: u32 = 0x66_FF_38_3C;
/// `client.hudJitter`'s default.
const JITTER: f32 = 6.0;

/// A default colour as the player set the HUD: `REGULAR`, `FADED` (half the regular),
/// `WARNING` and `DANGER` take the `hud_*color` settings at the `hud_opacity` alpha
/// (`HUDElement.HUDColor.getColorARGB`).
fn themed(host: &dyn ClientHost, c: u32) -> u32 {
    use crate::settings::{client_color, client_f64};
    let alpha = ((client_f64(host, crate::settings::HUD_OPACITY, 0.4).clamp(0.0, 1.0) * 255.0).round() as u32) << 24;
    let rgb = match c {
        REGULAR => client_color(host, crate::settings::HUD_COLOR, 0x40_F5_F0),
        FADED => (client_color(host, crate::settings::HUD_COLOR, 0x40_F5_F0) >> 1) & 0x7F_7F_7F,
        WARNING => client_color(host, crate::settings::HUD_WARNING_COLOR, 0xFF_DD_4F),
        DANGER => client_color(host, crate::settings::HUD_DANGER_COLOR, 0xFF_38_3C),
        other => return other,
    };
    alpha | rgb
}

/// What the client knows of its radiation: the dose rate where it stands, the strongest source
/// in reach (for the decay time) and its dose.
#[derive(PayloadCodec, Clone, Copy, Debug, Default, PartialEq)]
pub struct Exposure {
    pub rate: f64,
    pub max: f64,
    pub dose: f64,
}

static TOKEN: OnceLock<ToClient<Exposure>> = OnceLock::new();
static CLIENT: Mutex<Option<Exposure>> = Mutex::new(None);

/// Sends a player what it is exposed to.
pub fn send(host: &mut dyn mod_api::ServerHost, player: mod_api::PlayerRef, e: Exposure) {
    if let Some(token) = TOKEN.get() {
        let _ = token.send(host, player, &e);
    }
}

pub(crate) fn exposure() -> Exposure {
    CLIENT.lock().unwrap().unwrap_or(Exposure { rate: crate::radiation::BASELINE, max: crate::radiation::BASELINE, dose: crate::radiation::BASELINE })
}

/// One readout (`HUDElement`): a `hud/` icon, its text and colour.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub icon: &'static str,
    pub text: String,
    pub color: u32,
}

/// `hudElementPercent`: green above 20%, warning above 10%, else danger.
pub fn percent_color(ratio: f64) -> u32 {
    if ratio > 0.2 {
        REGULAR
    } else if ratio > 0.1 {
        WARNING
    } else {
        DANGER
    }
}

/// `RadiationScale` colours of the dose (`ModuleDosimeterUnit`) and the rate (`ModuleGeigerUnit`).
pub fn dose_color(dose: f64) -> u32 {
    if dose < crate::radiation::MIN_MAGNITUDE {
        REGULAR
    } else if dose < 0.1 {
        WARNING
    } else {
        DANGER
    }
}

pub fn rate_color(rate: f64) -> u32 {
    if rate <= crate::radiation::BASELINE {
        REGULAR
    } else if rate < 0.1 {
        WARNING
    } else {
        DANGER
    }
}

/// The jetpack unit's HUD icon for its mode (`JetpackMode.hudIcon`).
pub fn jetpack_icon(mode: usize) -> &'static str {
    ["jetpack_normal", "jetpack_hover", "jetpack_vector", "jetpack_off"][mode.min(3)]
}

fn elements(host: &dyn ClientHost, stack: &ItemStack) -> Vec<Element> {
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let percent = |ratio: f64| Element { icon: "", text: tr("generic.mekanism.percent", &[&format!("{}", (ratio * 100.0).round() as i64)]), color: percent_color(ratio) };
    let on_off = |icon: &'static str, on: bool| Element {
        icon,
        text: tr(if on { "boolean.mekanism.on_caps" } else { "boolean.mekanism.off_caps" }, &[]),
        color: if on { REGULAR } else { FADED },
    };
    let decay = |text: String, ticks: u64| {
        let (h, m) = crate::radiation::hours_minutes(ticks);
        let time = if h > 0 { tr("generic.mekanism.hours_minutes", &[&h.to_string(), &m.to_string()]) } else { tr("generic.mekanism.minutes", &[&m.to_string()]) };
        tr("generic.mekanism.with_parenthesis", &[&text, &time])
    };
    let mut out = Vec::new();
    for m in &Container::of(stack).modules {
        match m.id.as_str() {
            "mekanism:vision_enhancement_unit" => out.push(on_off("vision_enhancement_unit", m.enabled)),
            "mekanism:gravitational_modulating_unit" => out.push(on_off("gravitational_modulation_unit", m.enabled)),
            "mekanism:jetpack_unit" if m.enabled => {
                let ratio = crate::gear::hydrogen(stack) as f64 / crate::gear::suit_hydrogen_capacity(stack).max(1) as f64;
                out.push(Element { icon: jetpack_icon(m.choice("jetpack_mode")), ..percent(ratio) });
            }
            "mekanism:nutritional_injection_unit" if m.enabled => {
                let most = crate::mekasuit::nutrition_capacity();
                let ratio = f64::from(crate::liquifier::paste_in(stack).min(most)) / f64::from(most);
                out.push(Element { icon: "nutritional_injection_unit", ..percent(ratio) });
            }
            "mekanism:dosimeter_unit" if m.enabled => {
                let dose = exposure().dose;
                let mut text = crate::radiation::display_places(dose, "Sv", 2);
                if dose > crate::radiation::MIN_MAGNITUDE {
                    text = decay(text, crate::radiation::decay_ticks(dose));
                }
                out.push(Element { icon: "dosimeter", text, color: dose_color(dose) });
            }
            "mekanism:geiger_unit" if m.enabled => {
                let e = exposure();
                let mut text = crate::radiation::display_places(e.rate, "Sv/h", 2);
                if e.rate > crate::radiation::BASELINE {
                    text = decay(text, crate::radiation::decay_ticks(e.max));
                }
                out.push(Element { icon: "geiger_counter", text, color: rate_color(e.rate) });
            }
            _ => {}
        }
    }
    out
}

/// Where the compass letters go: `shift` round from north, for a player facing `yaw`, on a ring
/// of `radius` tilted back 60° (`CompassPiP`), from the compass centre in GUI pixels.
pub fn letter_at(yaw: f32, shift: f32, radius: f32) -> [f32; 2] {
    let angle = std::f32::consts::PI - yaw.to_radians() + shift;
    let (s, c) = angle.sin_cos();
    // R(angle)·(0, −radius), then the tilt halves y.
    [radius * s, -radius * c * 0.5]
}

/// The sway (`HUDRenderer.update`): the last frame's lagging rotation and game tick.
struct Sway {
    yaw: f32,
    pitch: f32,
    tick: i64,
}

thread_local! {
    static SWAY: std::cell::RefCell<Option<Sway>> = const { std::cell::RefCell::new(None) };
}

/// Follows the rotation by 1/6 a frame and gives the offset (`−√|Δ|` keeping the sign).
pub fn sway(prev: [f32; 2], now: [f32; 2], jitter: f32) -> ([f32; 2], [f32; 2]) {
    let abs_sqrt = |v: f32| if v < 0.0 { -v.abs().sqrt() } else { v.sqrt() };
    let offset = [-abs_sqrt(now[0] - prev[0]), -abs_sqrt(now[1] - prev[1])];
    let next = [prev[0] + (now[0] - prev[0]) / jitter, prev[1] + (now[1] - prev[1]) / jitter];
    (offset, next)
}

fn ellipse(draw: &mut dyn DrawContext, centre: [f32; 2], radius: f32, width: f32, argb: u32, dashes: bool) {
    const N: usize = 64;
    let mut tris = Vec::new();
    for i in 0..N {
        if dashes && i % 8 >= 6 {
            continue;
        }
        let at = |k: usize, r: f32| {
            let a = k as f32 / N as f32 * std::f32::consts::TAU;
            GuiVertex { pos: [centre[0] + r * a.sin(), centre[1] - r * a.cos() * 0.5], argb }
        };
        let (a, b, c, d) = (at(i, radius), at(i + 1, radius), at(i + 1, radius - width), at(i, radius - width));
        tris.push([a, b, c]);
        tris.push([a, c, d]);
    }
    draw.triangles(&tris);
}

/// The compass centre: 75 pixels from the left, or from the right with the HUD reversed, above
/// the text HUD (`HUDRenderer.renderHUD`'s `posX`, `posY` and the middle of its 100 pixels).
pub fn compass_centre(size: [f32; 2], text_top: f32, reverse: bool) -> [f32; 2] {
    [if reverse { size[0] - 75.0 } else { 75.0 }, (size[1] - 20.0).min(text_top) - 30.0]
}

/// Where a module readout `text` pixels wide has its icon and its text
/// (`renderMekaSuitModuleIcons`): the icon last at the right edge, first at the left one when
/// the HUD is reversed.
pub fn readout_at(width: f32, text: f32, reverse: bool) -> [f32; 2] {
    if reverse {
        [10.0, 28.0]
    } else {
        let left = width - 10.0 - (24.0 + text);
        [left + text + 2.0, left]
    }
}

/// Draws the helmet's HUD; `text_top` is where the text HUD starts, and `reverse` swaps the
/// sides of the compass and the module readouts (`ClientConfig.reverseHUD`). `hudScale` is the
/// text HUD's alone, as in `MekanismHUD.render`.
pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, text_top: f32, reverse: bool) {
    let Some(player) = host.local_player() else { return };
    let entity = player.entity();
    let Some(living) = host.living(entity) else { return };
    let Some(helmet) = living.equipment(host, EquipmentSlot::Head) else { return };
    if crate::modules::kind_of(&helmet) != Some(Kind::Helmet) {
        return;
    }
    // `HUDRenderer.renderHUD`: nothing below 5% opacity.
    if crate::settings::client_f64(host, crate::settings::HUD_OPACITY, 0.4) < 0.05 {
        return;
    }
    let jitter = crate::settings::client_f64(host, crate::settings::HUD_JITTER, f64::from(JITTER)).clamp(1.0, 100.0) as f32;
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let rotation = entity.rotation(host).unwrap_or_default();
    let tick = entity.level(host).and_then(|l| l.game_time(host)).unwrap_or(0);
    let offset = SWAY.with(|s| {
        let mut s = s.borrow_mut();
        let prev = match s.as_ref() {
            Some(p) if tick - p.tick <= 1 => [p.yaw, p.pitch],
            _ => rotation,
        };
        let (offset, next) = sway(prev, rotation, jitter);
        let next = if s.as_ref().is_some_and(|p| p.tick == tick) { prev } else { next };
        *s = Some(Sway { yaw: next[0], pitch: next[1], tick });
        offset
    });
    let [w, h] = draw.size();
    draw.push_translation();
    draw.translate(offset);
    // The compass (`hudCompassEnabled`).
    let regular = themed(host, REGULAR);
    let centre = compass_centre([w, h], text_top, reverse);
    let compass = entity.position(host).filter(|_| crate::settings::client_bool(host, crate::settings::HUD_COMPASS, true));
    if let Some(pos) = compass {
        ellipse(draw, centre, 42.0, 1.0, regular, false);
        ellipse(draw, centre, 38.0, 1.0, regular, true);
        for (key, shift) in [("north", 0.0f32), ("east", 90.0), ("south", 180.0), ("west", -90.0)] {
            let p = letter_at(rotation[0], shift.to_radians(), 50.0);
            let letter = tr(&format!("direction.mekanism.{key}.short"), &[]);
            draw.text_scaled(&letter, [centre[0] + p[0] - 2.5, centre[1] + p[1] - 4.0], regular, false, 1.0);
        }
        let [x, y, z] = pos.map(|v| (v.floor() as i64).to_string());
        let coords = tr("generic.mekanism.block_pos", &[&x, &y, &z]);
        let width = draw.text_width(&coords) * 0.7;
        draw.text_scaled(&coords, [centre[0] - width / 2.0, centre[1] - 2.8], regular, false, 0.7);
    }
    // Energy, top left: the four pieces, then each hand's Meka-Tool.
    let mut x = 10.0;
    let pieces = [
        (EquipmentSlot::Head, Kind::Helmet, "mekasuit_helmet"),
        (EquipmentSlot::Chest, Kind::Chest, "mekasuit_chest"),
        (EquipmentSlot::Legs, Kind::Legs, "mekasuit_leggings"),
        (EquipmentSlot::Feet, Kind::Feet, "mekasuit_boots"),
        (EquipmentSlot::MainHand, Kind::Tool, "mekatool"),
        (EquipmentSlot::OffHand, Kind::Tool, "mekatool"),
    ];
    for (slot, kind, icon) in pieces {
        let Some(stack) = living.equipment(host, slot).filter(|s| crate::modules::kind_of(s) == Some(kind)) else { continue };
        let cap = crate::modules::capacity_of(&stack).unwrap_or(0).max(1) as f64;
        let ratio = (crate::energy_items::stored(&stack).unwrap_or(0).max(0) as f64 / cap).min(1.0);
        let text = tr("generic.mekanism.percent", &[&format!("{}", (ratio * 100.0).round() as i64)]);
        let color = themed(host, percent_color(ratio));
        draw.sprite(&format!("mekanism:hud/{icon}"), [0.0, 0.0, 16.0, 16.0], [x, 10.0, 16.0, 16.0], Some(color));
        draw.text_scaled(&text, [x + 18.0, 15.0], color, false, 1.0);
        x += 48.0;
    }
    // Module readouts, bottom right going up.
    let mut y = h - 10.0;
    for slot in [EquipmentSlot::Head, EquipmentSlot::Chest, EquipmentSlot::Legs, EquipmentSlot::Feet, EquipmentSlot::MainHand, EquipmentSlot::OffHand] {
        let Some(stack) = living.equipment(host, slot).filter(|s| crate::modules::kind_of(s).is_some()) else { continue };
        for e in elements(host, &stack) {
            y -= 18.0;
            let tw = draw.text_width(&e.text);
            let [icon, text] = readout_at(w, tw, reverse);
            let color = themed(host, e.color);
            draw.sprite(&format!("mekanism:hud/{}", e.icon), [0.0, 0.0, 16.0, 16.0], [icon, y, 16.0, 16.0], Some(color));
            draw.text_scaled(&e.text, [text, y + 5.0], color, false, 1.0);
        }
    }
    draw.pop_translation();
}

pub fn register(r: &mut dyn Registrar) {
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Exposure>(PayloadId("mekanism:radiation".into()), |e, _| {
        *CLIENT.lock().unwrap() = Some(e);
        Ok(())
    });
    let _ = TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_compass_puts_north_ahead_when_facing_north() {
        // Facing north (yaw 180): north is ahead, up the screen; east to the right.
        let n = letter_at(180.0, 0.0, 50.0);
        assert!(n[0].abs() < 1e-3 && (n[1] + 25.0).abs() < 1e-3);
        let e = letter_at(180.0, 90f32.to_radians(), 50.0);
        assert!((e[0] - 50.0).abs() < 1e-3 && e[1].abs() < 1e-3);
        // Facing south (yaw 0): north behind, down the screen; east to the left.
        let n = letter_at(0.0, 0.0, 50.0);
        assert!((n[1] - 25.0).abs() < 1e-3);
        assert!((letter_at(0.0, 90f32.to_radians(), 50.0)[0] + 50.0).abs() < 1e-3);
    }

    #[test]
    fn readout_colours_follow_mekanisms_thresholds() {
        assert_eq!([percent_color(0.5), percent_color(0.15), percent_color(0.05)], [REGULAR, WARNING, DANGER]);
        assert_eq!([dose_color(0.000_001), dose_color(0.01), dose_color(1.0)], [REGULAR, WARNING, DANGER]);
        assert_eq!([rate_color(crate::radiation::BASELINE), rate_color(0.01), rate_color(0.5)], [REGULAR, WARNING, DANGER]);
        assert_eq!(jetpack_icon(1), "jetpack_hover");
        assert_eq!(jetpack_icon(9), "jetpack_off");
    }

    #[test]
    fn the_hud_sways_toward_the_turn() {
        assert_eq!(compass_centre([400.0, 240.0], 240.0, false), [75.0, 190.0]);
        assert_eq!(compass_centre([400.0, 240.0], 200.0, true), [325.0, 170.0]);
        assert_eq!(readout_at(400.0, 20.0, false), [368.0, 346.0]);
        assert_eq!(readout_at(400.0, 20.0, true), [10.0, 28.0]);
        let (offset, next) = sway([0.0, 0.0], [36.0, -4.0], JITTER);
        assert_eq!(offset, [-6.0, 2.0]);
        assert_eq!(next, [6.0, -4.0 / 6.0]);
    }
}
