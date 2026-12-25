//! Mekanism's holidays (`HolidayManager`, `Holiday`): on Christmas, New Year, the 4th of May and
//! in June a greeting in chat the first time a player is seen that day, and on Christmas five
//! machines play a nutcracker tune instead of their own sound (`XMAS_FILTERABLE_SOUNDS`). The
//! `holidays` setting turns both off (`MekanismConfig.local.holidays`).
//!
//! Adapted: Mekanism greets from the client on its first tick in a world; here the server greets
//! a player when they log in, once a day. Dates are read in UTC (Rust's standard library has no
//! local time zone).

use mod_api::ServerHost;
use std::collections::HashSet;
use std::sync::Mutex;

/// `ClientConfig.holidays`.
pub const SETTING: &str = "holidays";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holiday {
    Christmas,
    May4,
    NewYear,
    Pride,
}

/// The (month, day) of a day count since 1970-01-01 (Howard Hinnant's `civil_from_days`).
pub fn month_day(days: i64) -> (u32, u32, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (month, day, year)
}

fn today() -> (u32, u32, i64, i64) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let days = secs.div_euclid(86_400);
    let (m, d, y) = month_day(days);
    (m, d, y, days)
}

/// The holiday on `month`/`day`, if any (`Holiday.VALUES` order).
pub fn on(month: u32, day: u32) -> Option<Holiday> {
    match (month, day) {
        (12, 25) => Some(Holiday::Christmas),
        (5, 4) => Some(Holiday::May4),
        (1, 1) => Some(Holiday::NewYear),
        (6, _) => Some(Holiday::Pride),
        _ => None,
    }
}

/// The machine sound to play instead on Christmas (`XMAS_FILTERABLE_SOUNDS`).
pub fn christmas_sound(sound: &str) -> Option<&'static str> {
    Some(match sound {
        "mekanism:tile.machine.enrichment_chamber" => "mekanism:tile.christmas.1",
        "mekanism:tile.machine.metallurgic_infuser" => "mekanism:tile.christmas.2",
        "mekanism:tile.machine.purification_chamber" => "mekanism:tile.christmas.3",
        "mekanism:tile.machine.energized_smelter" => "mekanism:tile.christmas.4",
        "mekanism:tile.machine.crusher" => "mekanism:tile.christmas.5",
        _ => return None,
    })
}

/// A machine's sound today (`HolidayManager.filterSound`).
pub fn filter_sound(host: &dyn mod_api::ClientHost, sound: String) -> String {
    let (m, d, _, _) = today();
    match christmas_sound(&sound) {
        Some(s) if on(m, d) == Some(Holiday::Christmas) && crate::settings::client_bool(host, SETTING, true) => s.to_owned(),
        _ => sound,
    }
}

/// `getThemedLines`: `amount` dashes cycling through `colors`.
fn themed(amount: usize, colors: &[&str]) -> String {
    (0..amount).map(|i| format!("{{\"text\":\"-\",\"color\":\"{}\"}}", colors[i % colors.len()])).collect::<Vec<_>>().join(",")
}

/// `HolidayManager.hasRobitSkinsToday`.
pub fn robit_skins_today(_: &dyn mod_api::Host) -> bool {
    let (m, d, _, _) = today();
    on(m, d) == Some(Holiday::Pride)
}

/// The chat lines of `holiday`'s greeting to `name`, as tellraw JSON (`Holiday.getMessage`,
/// `notify`), the borders included.
pub fn message(holiday: Holiday, name: &str, year: i64) -> Vec<String> {
    let line = |key: &str, color: &str| format!("{{\"translate\":\"holiday.mekanism.{key}\",\"color\":\"{color}\"}}");
    let greet = |key: &str, color: &str| format!("{{\"translate\":\"holiday.mekanism.{key}\",\"color\":\"{color}\",\"with\":[{{\"text\":\"{name}\",\"color\":\"dark_blue\"}}]}}");
    let signature = line("signature", "dark_gray");
    let (lines, body) = match holiday {
        Holiday::Christmas => (
            themed(13, &["dark_green", "dark_red"]),
            vec![greet("christmas.1", "red"), line("christmas.2", "red"), line("christmas.3", "red"), line("christmas.4", "red"), signature],
        ),
        Holiday::May4 => (themed(15, &["black", "gray", "black", "yellow", "black"]), vec![greet("may_4.1", "gray")]),
        Holiday::NewYear => (
            themed(13, &["white", "yellow"]),
            vec![
                greet("new_year.1", "aqua"),
                line("new_year.2", "aqua"),
                format!("{{\"translate\":\"holiday.mekanism.new_year.3\",\"color\":\"aqua\",\"with\":[\"{year}\"]}}"),
                signature,
            ],
        ),
        Holiday::Pride => (
            themed(12, &["#E40303", "#FF8C00", "#FFED00", "#008026", "#24408E", "#732982"]),
            vec![greet("pride.1", "light_purple"), line("pride.2", "light_purple"), line("pride.3", "light_purple"), signature],
        ),
    };
    let border = |middle: &str| format!("[\"\",{lines},{middle},{lines}]");
    let mut out = vec![border("{\"text\":\"[\",\"color\":\"dark_blue\"},{\"translate\":\"constants.mekanism.mod_name\",\"color\":\"dark_blue\"},{\"text\":\"]\",\"color\":\"dark_blue\"}")];
    out.extend(body);
    out.push(border("{\"text\":\"[=======]\",\"color\":\"dark_blue\"}"));
    out
}

/// `CommonPlayerTracker.ALPHA_WARNING`, a line of chat for a player who joins.
const ALPHA_WARNING: &str = concat!(
    r#"{"translate":"constants.mekanism.log_format","color":"red","with":[{"translate":"constants.mekanism.mod_name"},"#,
    r#"{"translate":"constants.mekanism.alpha_warning","color":"gray","with":[{"translate":"constants.mekanism.alpha_warning.here","#,
    r##""color":"#559EFF","underlined":true,"click_event":{"action":"open_url","url":"https://github.com/mekanism/Mekanism#alpha-status"}}]}]}"##
);

/// Tells a player who joined that Mekanism is in alpha (`onPlayerLoginEvent`).
pub fn alpha_warning(host: &mut dyn ServerHost, player: u128) {
    if !crate::config::general::ENABLE_ALPHA_WARNING.get() {
        return;
    }
    if let Some(name) = host.player(player).and_then(|p| p.name(&*host)) {
        let _ = host.commands().run_command(&format!("tellraw {name} {ALPHA_WARNING}"));
    }
}

/// Players greeted today: (day, names).
static GREETED: Mutex<Option<(i64, HashSet<String>)>> = Mutex::new(None);

/// A player logged in: today's greeting, once a day (`HolidayManager.notify`).
pub fn logged_in(host: &mut dyn ServerHost, player: u128) {
    let (m, d, y, days) = today();
    let Some(holiday) = on(m, d) else { return };
    if !crate::settings::parse(host.setting(crate::MOD_ID, SETTING).as_deref(), true) {
        return;
    }
    let Some(name) = host.player(player).and_then(|p| p.name(&*host)) else { return };
    {
        let mut g = GREETED.lock().unwrap();
        let seen = g.get_or_insert_with(|| (days, HashSet::new()));
        if seen.0 != days {
            *seen = (days, HashSet::new());
        }
        if !seen.1.insert(name.clone()) {
            return;
        }
    }
    for line in message(holiday, &name, y) {
        let _ = host.commands().run_command(&format!("tellraw {name} {line}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_alpha_warning_is_a_text() {
        let text: mod_api::serde_json::Value = mod_api::serde_json::from_str(ALPHA_WARNING).unwrap();
        assert_eq!(text["with"][1]["with"][0]["click_event"]["action"], "open_url");
    }

    #[test]
    fn dates_come_out_of_the_day_count() {
        assert_eq!(month_day(0), (1, 1, 1970));
        // 2026-12-25 is day 20,812.
        assert_eq!(month_day(20_812), (12, 25, 2026));
        assert_eq!(month_day(20_454), (1, 1, 2026));
        assert_eq!(on(12, 25), Some(Holiday::Christmas));
        assert_eq!(on(6, 17), Some(Holiday::Pride));
        assert_eq!(on(12, 24), None);
    }

    #[test]
    fn christmas_swaps_five_machine_sounds() {
        assert_eq!(christmas_sound("mekanism:tile.machine.crusher"), Some("mekanism:tile.christmas.5"));
        assert_eq!(christmas_sound("mekanism:tile.machine.combiner"), None);
    }

    #[test]
    fn the_greeting_is_framed_by_its_borders() {
        let m = message(Holiday::Christmas, "Steve", 2026);
        assert_eq!(m.len(), 7);
        assert!(m[1].contains("christmas.1") && m[1].contains("Steve"));
        assert!(m[6].contains("[=======]"));
        for line in &m {
            assert!(mod_api::serde_json::from_str::<mod_api::serde_json::Value>(line).is_ok(), "{line}");
        }
    }
}
