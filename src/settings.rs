//! Mekanism's config options that are settings here (Options > Mods > Mekanism), as
//! `MekanismConfig` reads them: the client's mode scrolling and HUD, and the server's radiation,
//! laser world damage and transmitter alloy upgrades. Retrogen has its own (`retrogen.rs`).
//!
//! The server reads a setting where the world runs (`Host::setting`): on a dedicated server its
//! own data folder, in single player the player's choice.

use mod_api::{ClientHost, Host, Registrar, SettingSpec};

/// `ClientConfig.allowModeScroll`.
pub const MODE_SCROLL: &str = "allow_mode_scroll";
/// `ClientConfig.enableHUD`, which the HUD key toggles.
pub const HUD: &str = "enable_hud";
/// `GeneralConfig.radiationEnabled`.
pub const RADIATION: &str = "radiation_enabled";
/// `GeneralConfig.aestheticWorldDamage`.
pub const WORLD_DAMAGE: &str = "aesthetic_world_damage";
/// `GeneralConfig.allowChunkloading` (true): the stabilizer and anchor upgrades keep chunks.
pub const ALLOW_CHUNKLOADING: &str = "allow_chunkloading";
/// `GeneralConfig.allowProtection` (true): security and owners count at all.
pub const ALLOW_PROTECTION: &str = "allow_protection";
/// `GeneralConfig.opsBypassRestrictions` (false): operators pass every block's security.
pub const OPS_BYPASS: &str = "ops_bypass_restrictions";
/// `GeneralConfig.transmitterAlloyUpgrade`.
pub const ALLOY_UPGRADE: &str = "transmitter_alloy_upgrade";

/// `ClientConfig.hudScale` (0.25 to 1).
pub const HUD_SCALE: &str = "hud_scale";
/// `ClientConfig.reverseHUD`: the HUD's lines on the right.
pub const HUD_REVERSE: &str = "hud_reverse";
/// `ClientConfig.hudOpacity` of the MekaSuit helmet's HUD (below 0.05 it isn't drawn).
pub const HUD_OPACITY: &str = "hud_opacity";
/// `ClientConfig.hudColor`, `hudWarningColor`, `hudDangerColor`.
pub const HUD_COLOR: &str = "hud_color";
pub const HUD_WARNING_COLOR: &str = "hud_warning_color";
pub const HUD_DANGER_COLOR: &str = "hud_danger_color";
/// `ClientConfig.hudJitter` (1 to 100).
pub const HUD_JITTER: &str = "hud_jitter";
/// `ClientConfig.hudCompassEnabled`.
pub const HUD_COMPASS: &str = "meka_suit_helmet_compass";
/// `LocalConfig.enableDecayTimers`: the time radiation takes to decay on the MekaSuit's HUD.
pub const DECAY_TIMERS: &str = "enable_decay_timers";

/// `ClientConfig.qioAutoFocusSearchBar`, also switched by the QIO dashboards' tab.
pub const QIO_AUTO_FOCUS: &str = "qio_auto_focus_search_bar";
/// `ClientConfig.qioItemViewerSortType`: the sort type both QIO dashboards open with.
pub const QIO_SORT: &str = "qio_sort_type";
/// `ClientConfig.qioItemViewerSortDirection`: descending instead of ascending.
pub const QIO_DESCENDING: &str = "qio_sort_descending";

/// `ClientConfig.qioRejectsToInventory`: what a recipe viewer's transfer moves out of a crafting
/// window goes to the inventory before the frequency.
pub const QIO_REJECTS: &str = "qio_rejects_to_inventory";

/// `ClientConfig.qioItemViewerSlotsX`: the slots a row of the dashboards' list has.
pub const QIO_SLOTS_WIDE: &str = "qio_slots_wide";
/// `ClientConfig.qioItemViewerSlotsY`: the rows the dashboards show, also set by their height
/// control.
pub const QIO_SLOTS_TALL: &str = "qio_slots_tall";

/// `ClientConfig.baseSoundVolume` (0 to 10): Mekanism's machine, gear and UI sounds scale by it.
pub const BASE_VOLUME: &str = "base_sound_volume";
/// `ClientConfig.enablePlayerSounds`: the jetpack, scuba mask, flamethrower and gravitational
/// modulation loops.
pub const PLAYER_SOUNDS: &str = "enable_player_sounds";

/// The base sound volume.
pub fn base_volume(host: &dyn ClientHost) -> f32 {
    client_f64(host, BASE_VOLUME, 1.0).clamp(0.0, 10.0) as f32
}

/// A client number as the player chose it, else `default`.
pub fn client_f64(host: &dyn ClientHost, key: &str, default: f64) -> f64 {
    host.setting_f64(key).filter(|v| v.is_finite()).unwrap_or(default)
}

/// A client colour (`0xRRGGBB`) as the player chose it, else `default`.
pub fn client_color(host: &dyn ClientHost, key: &str, default: u32) -> u32 {
    host.setting_color(key).unwrap_or(default) & 0xFF_FF_FF
}

/// A setting's stored text as a toggle, else `default`.
pub fn parse(value: Option<&str>, default: bool) -> bool {
    match value.map(str::trim) {
        Some("true" | "1" | "on") => true,
        Some("false" | "0" | "off") => false,
        _ => default,
    }
}

/// A toggle as the world's side reads it.
pub fn server_bool(host: &dyn Host, key: &str, default: bool) -> bool {
    parse(host.setting(crate::MOD_ID, key).as_deref(), default)
}

/// A toggle as the player chose it.
pub fn client_bool(host: &dyn ClientHost, key: &str, default: bool) -> bool {
    host.setting_bool(key).unwrap_or(default)
}

/// Flips a client toggle and keeps it; the new value.
pub fn toggle_client(host: &dyn ClientHost, key: &str, default: bool) -> bool {
    let on = !client_bool(host, key, default);
    host.set_setting(crate::MOD_ID, key, if on { "true" } else { "false" });
    on
}

/// The HUD key's mapping name (`MekanismKeyHandler.hudKey`, H).
const HUD_KEY: &str = "key_hud";

/// Client tick: each press of the HUD key flips `enableHUD` (`MekanismKeyHandler`).
pub fn client_tick(host: &mut dyn ClientHost) {
    crate::windows::client_tick(&*host);
    while host.consume_click(crate::MOD_ID, HUD_KEY) {
        toggle_client(&*host, HUD, true);
    }
}

pub fn register(r: &mut dyn Registrar) {
    r.register_key_mapping(
        mod_api::KeyRegistration::new(HUD_KEY, "key.keyboard.h")
            .label("key.mekanism.key_hud")
            .category("key.category.mekanism.main")
            .context(mod_api::KeyConflictContext::InGame),
    );
    for spec in [
        SettingSpec::toggle(MODE_SCROLL, "Sneak + scroll changes the held item's mode", true),
        SettingSpec::toggle(HUD, "Show the HUD (toggled with the HUD key)", true),
        SettingSpec::range(HUD_SCALE, "HUD scale", 0.25, 1.0, 0.05, 0.6),
        SettingSpec::toggle(HUD_REVERSE, "HUD on the right", false),
        SettingSpec::range(HUD_OPACITY, "MekaSuit helmet HUD opacity", 0.0, 1.0, 0.01, 0.4),
        SettingSpec::color(HUD_COLOR, "MekaSuit helmet HUD colour", 0x40_F5_F0),
        SettingSpec::color(HUD_WARNING_COLOR, "MekaSuit helmet HUD warning colour", 0xFF_DD_4F),
        SettingSpec::color(HUD_DANGER_COLOR, "MekaSuit helmet HUD danger colour", 0xFF_38_3C),
        SettingSpec::range(HUD_JITTER, "MekaSuit helmet HUD jitter", 1.0, 100.0, 0.1, 6.0),
        SettingSpec::toggle(HUD_COMPASS, "MekaSuit helmet compass", true),
        SettingSpec::toggle(DECAY_TIMERS, "Radiation decay times on the MekaSuit helmet HUD", true),
        SettingSpec::toggle(crate::machine_sound::SETTING, "Machine sounds", true),
        SettingSpec::toggle(PLAYER_SOUNDS, "Gear sounds (jetpack, scuba mask, flamethrower)", true),
        SettingSpec::range(BASE_VOLUME, "Mekanism sound volume", 0.0, 10.0, 0.1, 1.0),
        SettingSpec::toggle(QIO_AUTO_FOCUS, "QIO dashboards focus their search bar when opened", true),
        SettingSpec::choice(crate::units::TEMPERATURE, "Temperature unit", crate::units::NAMES, 0),
        SettingSpec::choice(QIO_SORT, "QIO dashboards sort by", crate::qio::SORTS.map(|(name, _)| name), 0),
        SettingSpec::toggle(QIO_REJECTS, "Recipe viewers move what is in a QIO crafting window to the inventory first", false),
        SettingSpec::range(QIO_SLOTS_WIDE, "QIO dashboards' slots in a row", crate::qio_viewer::COLUMNS[0] as f64, crate::qio_viewer::COLUMNS[1] as f64, 1.0, crate::qio_viewer::DEFAULT[0] as f64),
        SettingSpec::range(QIO_SLOTS_TALL, "QIO dashboards' item rows", crate::qio_viewer::ROWS[0] as f64, crate::qio_viewer::ROWS[1] as f64, 1.0, crate::qio_viewer::DEFAULT[1] as f64),
        SettingSpec::toggle(QIO_DESCENDING, "QIO dashboards sort descending", false),
        SettingSpec::toggle(crate::holiday::SETTING, "Holiday greetings and Christmas machine tunes", true),
        SettingSpec::toggle(RADIATION, "Radiation (server)", true),
        SettingSpec::toggle(WORLD_DAMAGE, "Lasers break blocks (server)", true),
        SettingSpec::toggle(ALLOW_CHUNKLOADING, "Chunk loading by stabilizers and anchor upgrades (server)", true),
        SettingSpec::toggle(ALLOW_PROTECTION, "Security and owners on blocks and items (server)", true),
        SettingSpec::toggle(OPS_BYPASS, "Operators bypass security (server)", false),
        SettingSpec::toggle(ALLOY_UPGRADE, "Alloys upgrade transmitters (server)", true),
    ] {
        let _ = r.register_setting(spec);
    }
    crate::windows::register_settings(r);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_fall_back_to_their_default() {
        assert!(parse(None, true));
        assert!(!parse(Some("false"), true));
        assert!(parse(Some(" on "), false));
        assert!(!parse(Some("maybe"), false));
    }
}
