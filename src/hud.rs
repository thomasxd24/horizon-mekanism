//! Mekanism's HUD layers (`MekanismHUD`, `MekaSuitEnergyLevel`).
//!
//! - `mekanism:energy_level`, above the player's health layer (Horizon draws the armour bar in
//!   it; NeoForge has a separate `armor_level`): one bar of the energy all worn MekaSuit
//!   pieces hold, 79 pixels for full, where the next row of the left column goes.
//! - `mekanism:hud`, above subtitles: in the bottom left, a group of lines for each held or
//!   worn item with something to say (off hand, main hand, head, chest, legs, feet): the
//!   configurator's mode, the atomic disassembler's mode and efficiency, the electric bow's fire
//!   mode, the flamethrower's fuel or mode, the jetpack's mode and fuel, the scuba tank's mode
//!   and oxygen, the free runners' mode and energy, and a MekaSuit bodyarmor's jetpack unit.
//!
//! Adapted: the energy bar goes at the usual height of the armour row's neighbour (Horizon gives
//! no `leftHeight`), so with absorption hearts it can overlap them. Scale and side are the
//! `hud_scale` and `hud_reverse` settings (Mekanism's defaults: 0.6, left). The MekaSuit helmet's
//! compass and module overlay (`HUDRenderer`) is `helmet_hud.rs`, drawn in the same layer.

use mod_api::{ClientHost, DrawContext, EquipmentSlot, GuiLayer, GuiLayerPlacement, ItemStack};

pub const ENERGY_LAYER: &str = "mekanism:energy_level";
pub const HUD_LAYER: &str = "mekanism:hud";
/// `client.hudScale`'s default (the `hud_scale` setting).
const SCALE: f32 = 0.6;
const ORDER: [Option<EquipmentSlot>; 6] = [None, None, Some(EquipmentSlot::Head), Some(EquipmentSlot::Chest), Some(EquipmentSlot::Legs), Some(EquipmentSlot::Feet)];

pub fn layers() -> Vec<GuiLayer> {
    vec![
        GuiLayer { id: ENERGY_LAYER.into(), placement: GuiLayerPlacement::Above("minecraft:player_health".into()) },
        GuiLayer { id: HUD_LAYER.into(), placement: GuiLayerPlacement::Above("minecraft:subtitle_overlay".into()) },
        GuiLayer { id: crate::status_overlay::LAYER.into(), placement: GuiLayerPlacement::Above("minecraft:selected_item_name".into()) },
    ]
}

/// The bar's filled length (`MekaSuitEnergyLevel`: `round(stored / capacity × 79)`).
pub fn bar_length(stored: u64, capacity: u64) -> i32 {
    if capacity == 0 { 0 } else { ((stored as f64 / capacity as f64).min(1.0) * 79.0).round() as i32 }
}

/// Where the first line goes, in scaled pixels: `height / scale − (groups × 2 + lines × 9)`.
pub fn first_line(height: f32, groups: &[usize], scale: f32) -> f32 {
    let lines: usize = groups.iter().sum();
    (height / scale + 1e-3).floor() - (groups.len() * 2 + lines * 9) as f32
}

/// The jetpack's fuel as a whole percentage (`%.0f`).
pub fn percent(stored: u64, capacity: u64) -> String {
    if capacity == 0 { "0".into() } else { format!("{:.0}", 100.0 * stored as f64 / capacity as f64) }
}

fn component(stack: &ItemStack, id: &str) -> Option<String> {
    let nbt = stack.components()?.as_nbt();
    match nbt.get(&id.into()) {
        Some(mod_api::Tag::String(s)) => Some(s.to_string_lossy()),
        Some(mod_api::Tag::Byte(b)) => Some(if *b != 0 { "true".into() } else { "false".into() }),
        _ => None,
    }
}

/// A configurator mode's name (`ConfiguratorMode.getTextComponent`).
pub fn configurator_label(host: &dyn ClientHost, mode: &str) -> String {
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    match mode.strip_prefix("configurate_") {
        Some(t) => tr("configurator.mekanism.configurate", &[&tr(&format!("transmission.mekanism.{t}"), &[])]),
        None => tr(&format!("configurator.mekanism.{mode}"), &[]),
    }
}

/// What one item says (`IItemHUDProvider.addHUDStrings`).
fn lines(host: &dyn ClientHost, stack: &ItemStack, slot: Option<EquipmentSlot>) -> Vec<String> {
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let id = stack.item().id(host);
    let chem = || crate::chem_items::contents(stack).map_or(0, |(_, n)| n);
    let mut out = Vec::new();
    match id.as_str() {
        "mekanism:configurator" => {
            let name = configurator_label(host, &crate::configurator::mode(stack));
            out.push(tr("tooltip.mekanism.mode", &[&name]));
        }
        crate::disassembler::ID => {
            let mode = crate::disassembler::mode(stack);
            out.push(tr("tooltip.mekanism.mode", &[&tr(&mode.lang(), &[])]));
            out.push(tr("disassembler.mekanism.efficiency", &[&format!("{}", mode.efficiency())]));
        }
        crate::weapons::BOW => {
            let on = component(stack, crate::weapons::BOW_MODE).as_deref() == Some("true");
            out.push(tr("tooltip.mekanism.fire_mode", &[&tr(if on { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[])]));
        }
        crate::weapons::FLAMETHROWER => {
            let n = chem();
            if n > 0 {
                out.push(tr("tooltip.mekanism.stored.flamethrower", &[&n.to_string()]));
            } else {
                out.push(tr("tooltip.mekanism.no_chemical", &[]));
            }
            let mode = component(stack, crate::weapons::FLAMETHROWER_MODE).unwrap_or_else(|| "combat".into());
            out.push(tr("tooltip.mekanism.mode", &[&tr(&format!("flamethrower.mekanism.{mode}"), &[])]));
        }
        "mekanism:jetpack" | "mekanism:jetpack_armored" if slot == Some(EquipmentSlot::Chest) => {
            let mode = component(stack, crate::gear::JETPACK_MODE).unwrap_or_else(|| "normal".into());
            out.push(tr("tooltip.mekanism.mode.jetpack", &[&tr(&format!("jetpack.mekanism.{mode}"), &[])]));
            let cap = crate::chem_items::holds(stack).map_or(1, |h| h.capacity);
            out.push(tr("tooltip.mekanism.stored.jetpack", &[&chem().to_string(), &percent(chem(), cap)]));
        }
        "mekanism:scuba_tank" if slot == Some(EquipmentSlot::Chest) => {
            let on = component(stack, crate::gear::SCUBA_TANK_MODE).as_deref() == Some("true");
            out.push(tr("tooltip.mekanism.mode.scuba_tank", &[&tr(if on { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[])]));
            out.push(tr("generic.mekanism.stored", &[&tr("chemical.mekanism.oxygen", &[]), &chem().to_string()]));
        }
        "mekanism:free_runners" | "mekanism:free_runners_armored" if slot == Some(EquipmentSlot::Feet) => {
            let mode = component(stack, crate::gear::FREE_RUNNER_MODE).unwrap_or_else(|| "normal".into());
            out.push(tr("tooltip.mekanism.mode.free_runners", &[&tr(&format!("free_runner.mekanism.{mode}"), &[])]));
            let e = crate::energy_items::stored(stack).unwrap_or(0).max(0) as u64;
            out.push(tr("tooltip.mekanism.stored.free_runners", &[&crate::mb_screen::joules(e)]));
        }
        // The suit's units say nothing here: they are on the helmet's HUD (`addHUDElements`).
        _ if crate::modules::kind_of(stack) == Some(crate::modules::Kind::Tool) => {
            out.extend(tool_lines(&crate::modules::Container::of(stack), &tr));
        }
        _ => {}
    }
    out
}

/// The Meka-Tool's units (`ModuleContainer.getHUDStrings`), in the order they were installed.
fn tool_lines(c: &crate::modules::Container, tr: &dyn Fn(&str, &[&str]) -> String) -> Vec<String> {
    let line = |m: &crate::modules::Installed| match m.id.as_str() {
        "mekanism:excavation_escalation_unit" => {
            Some(tr("disassembler.mekanism.efficiency", &[&format!("{:?}", crate::modules::EFFICIENCY[m.choice("efficiency")])]))
        }
        "mekanism:blasting_unit" => {
            let across = (2 * crate::modules::BLAST_RADIUS[m.choice("blast_radius")] + 1).to_string();
            Some(tr("module.mekanism.blasting_enabled", &[&tr("module.mekanism.blast_area", &[&across])]))
        }
        "mekanism:vein_mining_unit" if crate::config::gear::MEKATOOL_EXTENDED_MINING.get() => {
            let state = if m.flag("extended_mode") { "module.mekanism.enabled_lower" } else { "module.mekanism.disabled_lower" };
            Some(tr("module.mekanism.extended_enabled", &[&tr(state, &[])]))
        }
        "mekanism:attack_amplification_unit" => {
            Some(tr("module.mekanism.damage", &[&crate::modules::ATTACK_DAMAGE[m.choice("bonus_attack_damage")].to_string()]))
        }
        _ => None,
    };
    c.modules.iter().filter(|m| m.enabled && m.hud).filter_map(line).collect()
}

fn held(host: &dyn ClientHost) -> Option<Vec<(Option<EquipmentSlot>, ItemStack)>> {
    let player = host.local_player()?;
    let living = host.living(player.entity())?;
    let mut out = Vec::new();
    for (i, slot) in ORDER.iter().enumerate() {
        let stack = match slot {
            Some(s) => living.equipment(host, *s),
            None => living.hand_item(host, if i == 0 { mod_api::Hand::Off } else { mod_api::Hand::Main }),
        };
        if let Some(stack) = stack {
            out.push((*slot, stack));
        }
    }
    Some(out)
}

/// Draws one of Mekanism's layers.
pub fn draw(host: &dyn ClientHost, layer: &str, draw: &mut dyn DrawContext) {
    match layer {
        ENERGY_LAYER => energy_level(host, draw),
        HUD_LAYER if crate::settings::client_bool(host, crate::settings::HUD, true) => hud(host, draw),
        crate::status_overlay::LAYER => crate::status_overlay::draw(host, draw),
        _ => {}
    }
}

fn energy_level(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    if !crate::config::client::HUD_RENDER_MEKASUIT_ENERGY_BAR.get() {
        return;
    }
    let Some(items) = held(host) else { return };
    let (mut stored, mut capacity) = (0u64, 0u64);
    for (slot, stack) in &items {
        if slot.is_some_and(|s| s != EquipmentSlot::Head || crate::modules::kind_of(stack) == Some(crate::modules::Kind::Helmet))
            && let Some(cap) = crate::modules::capacity_of(stack)
            && crate::modules::kind_of(stack) != Some(crate::modules::Kind::Tool)
        {
            capacity = capacity.saturating_add(cap.max(0) as u64);
            stored = stored.saturating_add(crate::energy_items::stored(stack).unwrap_or(0).max(0) as u64);
        }
    }
    if capacity == 0 {
        return;
    }
    let [w, h] = draw.size();
    // `leftHeight + 2` above the armour icons, the top of the health layer (more hearts push
    // them up).
    let top = host.hud_layer_bounds("minecraft:player_health").map_or(h - 49.0, |b| b[1]);
    let (x, y) = ((w / 2.0).floor() - 91.0, top - 8.0);
    // `blitSprite` of `GuiBar.BAR`, then of `GuiHorizontalPowerBar.ENERGY_BAR`.
    crate::gui::sliced(draw, "mekanism:bar/base", [5.0, 5.0], 1.0, [x, y, 81.0, 6.0]);
    let length = bar_length(stored, capacity) as f32;
    if length > 0.0 {
        crate::gui::whole(draw, "mekanism:bar/horizontal_power", [x + 1.0, y + 1.0, length, 4.0], None);
    }
}

fn hud(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    let Some(items) = held(host) else { return };
    let groups: Vec<Vec<String>> = items.iter().map(|(slot, stack)| lines(host, stack, *slot)).filter(|g| !g.is_empty()).collect();
    let sizes: Vec<usize> = groups.iter().map(Vec::len).collect();
    let scale = crate::settings::client_f64(host, crate::settings::HUD_SCALE, f64::from(SCALE)).clamp(0.25, 1.0) as f32;
    let reverse = crate::settings::client_bool(host, crate::settings::HUD_REVERSE, false);
    let top = if groups.is_empty() { draw.size()[1] } else { first_line(draw.size()[1], &sizes, scale) * scale };
    crate::helmet_hud::draw(host, draw, top, reverse);
    if groups.is_empty() {
        return;
    }
    let mut y = first_line(draw.size()[1], &sizes, scale);
    let width = (draw.size()[0] / scale).floor();
    // `GuiUtils.drawBackdrop`: the accessibility option's text background, down past the screen.
    let background = host.gui_options().background_color(0.0);
    if background != 0 {
        let widest = groups.iter().flatten().map(|line| draw.text_width(line)).fold(0.0, f32::max);
        let x = if reverse { width - widest - 2.0 } else { 2.0 };
        draw.fill([(x - 2.0) * scale, (y - 2.0) * scale, (widest + 4.0) * scale, draw.size()[1] - (y - 2.0) * scale], background);
    }
    for group in &groups {
        for line in group {
            // Right-aligned when reversed; 2 pixels from the edge either way.
            let x = if reverse { width - draw.text_width(line) - 2.0 } else { 2.0 };
            draw.text_scaled(line, [x * scale, y * scale], 0xFF_C8_C8_C8, true, scale);
            y += 9.0;
        }
        y += 2.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meka_tools_units_say_their_modes() {
        use crate::modules::{Container, Kind};
        let mut c = Container::default();
        c.install(Kind::Tool, "mekanism:excavation_escalation_unit", 1);
        c.install(Kind::Tool, "mekanism:attack_amplification_unit", 1);
        c.install(Kind::Tool, "mekanism:silk_touch_unit", 1);
        let said = tool_lines(&c, &|k, a| format!("{k} {}", a.join(",")));
        assert_eq!(said, ["disassembler.mekanism.efficiency 16.0", "module.mekanism.damage 8"]);
    }

    #[test]
    fn the_hud_sits_in_the_bottom_left_and_the_bar_fills_to_79() {
        assert_eq!(bar_length(0, 100), 0);
        assert_eq!(bar_length(50, 100), 40);
        assert_eq!(bar_length(100, 100), 79);
        assert_eq!(bar_length(5, 0), 0);
        // Two groups of 2 and 1 lines on a 240 high GUI: 400 − (4 + 27).
        assert_eq!(first_line(240.0, &[2, 1], SCALE), 369.0);
        assert_eq!(percent(12_000, 24_000), "50");
        assert_eq!(layers().len(), 3);
    }
}
