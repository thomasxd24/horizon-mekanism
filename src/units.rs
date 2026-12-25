//! The unit temperatures show in (`LocalConfig.tempUnit`, `UnitDisplayUtils.TemperatureUnit`):
//! a setting, also stepped by a click on any screen's heat tab (`GuiHeatTab.onClick`). A
//! server's own setting decides what the network reader says.

use mod_api::{ClientHost, Flow, Host};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// `LocalConfig.tempUnit` (`temperatureUnit`).
pub const TEMPERATURE: &str = "temperature_unit";

struct Unit {
    name: &'static str,
    symbol: &'static str,
    /// The heat tab's picture (`getTabName`).
    tab: &'static str,
    zero: f64,
    interval: f64,
}

const UNITS: [Unit; 5] = [
    Unit { name: "Kelvin", symbol: "K", tab: "k", zero: 0.0, interval: 1.0 },
    Unit { name: "Celsius", symbol: "°C", tab: "c", zero: 273.15, interval: 1.0 },
    Unit { name: "Rankine", symbol: "R", tab: "r", zero: 0.0, interval: 1.8 },
    Unit { name: "Fahrenheit", symbol: "°F", tab: "f", zero: 459.67, interval: 1.8 },
    Unit { name: "Ambient", symbol: "+STP", tab: "stp", zero: 300.0, interval: 1.0 },
];
/// The units' names, for the setting.
pub const NAMES: [&str; 5] = [UNITS[0].name, UNITS[1].name, UNITS[2].name, UNITS[3].name, UNITS[4].name];

/// The unit this client shows, kept from its setting.
static SHOWN: AtomicUsize = AtomicUsize::new(0);
/// The heat tab last drawn, and when.
static TAB: Mutex<Option<([f32; 4], Instant)>> = Mutex::new(None);

fn parse(value: Option<&str>) -> usize {
    let Some(v) = value.map(str::trim) else { return 0 };
    v.parse().ok().or_else(|| NAMES.iter().position(|n| n.eq_ignore_ascii_case(v))).filter(|i| *i < UNITS.len()).unwrap_or(0)
}

/// A number with an SI prefix, two decimals cut, a whole one bare (`UnitDisplayUtils.getDisplayBase`).
fn si(v: f64) -> String {
    const PREFIXES: [(&str, f64); 14] = [
        ("f", 1e-15), ("p", 1e-12), ("n", 1e-9), ("µ", 1e-6), ("m", 1e-3), ("", 1.0), ("k", 1e3),
        ("M", 1e6), ("G", 1e9), ("T", 1e12), ("P", 1e15), ("E", 1e18), ("Z", 1e21), ("Y", 1e24),
    ];
    if v == 0.0 {
        return "0".to_owned();
    }
    let last = PREFIXES.len() - 1;
    let i = PREFIXES.iter().rposition(|(_, s)| v.abs() >= *s).unwrap_or(0).min(last);
    let (symbol, scale) = PREFIXES[i];
    format!("{}{symbol}", ((v / scale) * 100.0).trunc() / 100.0)
}

fn show(unit: usize, kelvin: f64, zero: bool) -> String {
    let u = &UNITS[unit];
    format!("{}{}", si(kelvin * u.interval - if zero { u.zero } else { 0.0 }), u.symbol)
}

/// A temperature (`MekanismUtils.getTemperatureDisplay` with `shift`) in the client's unit.
pub fn temperature(kelvin: f64) -> String {
    show(SHOWN.load(Ordering::Relaxed), kelvin, true)
}

/// A difference of temperatures (without `shift`) in the client's unit.
pub fn change(kelvin: f64) -> String {
    show(SHOWN.load(Ordering::Relaxed), kelvin, false)
}

/// A temperature or, unless `zero`, a difference, in the unit the server is set to.
pub fn server(host: &dyn Host, kelvin: f64, zero: bool) -> String {
    show(parse(host.setting(crate::MOD_ID, TEMPERATURE).as_deref()), kelvin, zero)
}

/// The heat tab's sprite, drawn at `rect` now.
pub fn tab(rect: [f32; 4]) -> String {
    *TAB.lock().unwrap() = Some((rect, Instant::now()));
    format!("mekanism:tab/heat_info_{}", UNITS[SHOWN.load(Ordering::Relaxed)].tab)
}

/// The tab's last tooltip line, the unit.
pub fn line(host: &dyn ClientHost) -> String {
    let unit = UNITS[SHOWN.load(Ordering::Relaxed)].name.to_lowercase();
    crate::mb_screen::tr(host, "gui.mekanism.unit", &[&crate::mb_screen::tr(host, &format!("temperature.mekanism.{unit}.short"), &[])])
}

/// `GuiHeatTab.onClick`: left the next unit, right the one before.
pub fn clicked(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    let drawn = TAB.lock().unwrap().filter(|(_, at)| at.elapsed() < Duration::from_millis(250));
    let step = match event.button {
        0 => 1,
        1 => UNITS.len() - 1,
        _ => return Flow::Continue,
    };
    if drawn.is_none_or(|(r, _)| !crate::mb_screen::inside(event.screen.mouse, r)) {
        return Flow::Continue;
    }
    let next = (SHOWN.load(Ordering::Relaxed) + step) % UNITS.len();
    host.set_setting(crate::MOD_ID, TEMPERATURE, &next.to_string());
    SHOWN.store(next, Ordering::Relaxed);
    Flow::Cancel
}

pub fn client_tick(host: &dyn ClientHost) {
    let set = host.setting_choice(TEMPERATURE).unwrap_or(0) as usize;
    SHOWN.store(set.min(UNITS.len() - 1), Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temperatures_show_as_mekanism_writes_them() {
        assert_eq!(show(0, 300.0, true), "300K");
        assert_eq!(show(0, 1.0e8, true), "100MK");
        assert_eq!(show(0, 1_234_567.0, true), "1.23MK");
        assert_eq!((show(0, 0.0, true), show(0, 0.0015, false)), ("0K".to_owned(), "1.5mK".to_owned()));
        assert_eq!((show(1, 300.0, true), show(1, 0.5, false)), ("26.85°C".to_owned(), "500m°C".to_owned()));
        assert_eq!((show(2, 100.0, true), show(3, 300.0, true)), ("180R".to_owned(), "80.32°F".to_owned()));
        assert_eq!((show(4, 300.0, true), show(4, 200.0, true)), ("0+STP".to_owned(), "-100+STP".to_owned()));
    }

    #[test]
    fn the_setting_is_an_index_or_a_name() {
        assert_eq!([None, Some("3"), Some("celsius"), Some("9"), Some("x")].map(parse), [0, 3, 1, 0, 0]);
    }
}
