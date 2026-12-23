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
/// `GeneralConfig.transmitterAlloyUpgrade`.
pub const ALLOY_UPGRADE: &str = "transmitter_alloy_upgrade";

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
    parse(host.setting("mekanism", key).as_deref(), default)
}

/// A toggle as the player chose it.
pub fn client_bool(host: &dyn ClientHost, key: &str, default: bool) -> bool {
    host.setting_bool(key).unwrap_or(default)
}

/// Flips a client toggle and keeps it; the new value.
pub fn toggle_client(host: &dyn ClientHost, key: &str, default: bool) -> bool {
    let on = !client_bool(host, key, default);
    host.set_setting("mekanism", key, if on { "true" } else { "false" });
    on
}

/// The HUD key's mapping name (`MekanismKeyHandler.hudKey`, H).
const HUD_KEY: &str = "key_hud";

/// Client tick: each press of the HUD key flips `enableHUD` (`MekanismKeyHandler`).
pub fn client_tick(host: &mut dyn ClientHost) {
    while host.consume_click("mekanism", HUD_KEY) {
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
        SettingSpec::toggle(crate::machine_sound::SETTING, "Machine sounds", true),
        SettingSpec::toggle(crate::holiday::SETTING, "Holiday greetings and Christmas machine tunes", true),
        SettingSpec::toggle(RADIATION, "Radiation (server)", true),
        SettingSpec::toggle(WORLD_DAMAGE, "Lasers break blocks (server)", true),
        SettingSpec::toggle(ALLOY_UPGRADE, "Alloys upgrade transmitters (server)", true),
    ] {
        let _ = r.register_setting(spec);
    }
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
