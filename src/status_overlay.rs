//! The name of the held item's mode over the hotbar (`MekanismStatusOverlay`): shown for five
//! seconds, fading, after the mode key or sneaking and scrolling changed it in the main hand
//! (`IModeItem.displayModeChange`). A mode changed in the off hand goes on the action bar.

use crate::modules::{self, Container};
use mod_api::{ClientHost, DrawContext, GameMode, Hand, ItemStack, PayloadCodec, PayloadId, PlayerRef, Registrar, ServerHost, ToClient};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};

pub const LAYER: &str = "mekanism:status_overlay";
/// `BASE_TIMER`: five seconds.
const BASE_TIMER: i32 = 100;

/// `EnumColor`s of the texts.
const WHITE: u32 = 0xFF_FF_FF;
const GRAY: u32 = 0xCF_CF_CF;
const INDIGO: u32 = 0x55_9E_FF;
const AQUA: u32 = 0x30_FF_F9;
const PINK: u32 = 0xD5_5E_CB;
const BRIGHT_GREEN: u32 = 0x75_FF_89;
const RED: u32 = 0xFF_38_3C;
const DARK_RED: u32 = 0xC9_07_1F;
const YELLOW: u32 = 0xFF_DD_4F;
const ORANGE: u32 = 0xFF_A1_60;

/// `modeSwitchTimer`: ticks left.
static TIMER: AtomicI32 = AtomicI32::new(0);

/// `PacketHandler.showModeChange`.
#[derive(PayloadCodec)]
pub struct ShowModeChange {}

static TOKEN: OnceLock<ToClient<ShowModeChange>> = OnceLock::new();

/// `setTimer`.
pub fn show() {
    TIMER.store(BASE_TIMER, Ordering::Relaxed);
}

/// Each client tick.
pub fn client_tick() {
    let _ = TIMER.try_update(Ordering::Relaxed, Ordering::Relaxed, |t| (t > 0).then_some(t - 1));
}

/// A mode step asked for (`PacketModeChange`): the hand, which way, and whether the client
/// already shows it (`DisplayChange.NONE`).
#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub hand: Hand,
    pub back: bool,
    pub quiet: bool,
}

impl Step {
    pub fn shift(self) -> i32 {
        if self.back { -1 } else { 1 }
    }
}

/// `DisplayChange.sendMessage`: tells `player` that the mode of a held item changed; `message` is
/// what the action bar says for the off hand.
pub fn changed(host: &mut dyn ServerHost, player: PlayerRef, step: Step, message: &str) {
    if step.quiet {
        return;
    }
    if step.hand == Hand::Main {
        if let Some(token) = TOKEN.get() {
            let _ = token.send(host, player, &ShowModeChange {});
        }
    } else {
        crate::configurator::actionbar(host, player, message);
    }
}

/// A piece of text in its colour.
type Run = (String, u32);

/// The translated `pattern`, in `base`, with each `args` in its own colour. `tr` puts the
/// arguments it is given into a language key's text.
fn styled(tr: &dyn Fn(&str, &[&str]) -> String, key: &str, base: u32, args: &[Run]) -> Vec<Run> {
    // Marks where the arguments went.
    let marks: Vec<String> = (0..args.len()).map(|i| format!("\u{1}{i}\u{1}")).collect();
    let text = tr(key, &marks.iter().map(String::as_str).collect::<Vec<_>>());
    let part = |(i, part): (usize, &str)| {
        let arg = (i % 2 == 1).then(|| part.parse::<usize>().ok().and_then(|n| args.get(n).cloned())).flatten();
        arg.unwrap_or_else(|| (part.to_owned(), base))
    };
    text.split('\u{1}').enumerate().map(part).filter(|(t, _)| !t.is_empty()).collect()
}

/// `getScrollTextComponent`: what a held item says about its mode; none for one without modes.
fn text(host: &dyn ClientHost, stack: &ItemStack) -> Option<Vec<Run>> {
    let tr = |key: &str, args: &[&str]| crate::mb_screen::tr(host, key, args);
    let on_off = |on: bool| if on { (tr("boolean.mekanism.on", &[]), BRIGHT_GREEN) } else { (tr("boolean.mekanism.off", &[]), RED) };
    let speed = |name: String, color: u32, efficiency: f32| styled(&tr, "generic.mekanism.with_parenthesis", INDIGO, &[(tr(&name, &[]), color), (format!("{efficiency}"), AQUA)]);
    let id = stack.item().id(host);
    Some(match id.as_str() {
        "mekanism:configurator" => {
            let mode = crate::configurator::mode(stack);
            let color = match mode.as_str() {
                "empty" => DARK_RED,
                "rotate" => YELLOW,
                "wrench" => PINK,
                _ => BRIGHT_GREEN,
            };
            vec![(crate::hud::configurator_label(host, &mode), color)]
        }
        crate::disassembler::ID => {
            let mode = crate::disassembler::mode(stack);
            speed(mode.lang(), INDIGO, mode.efficiency())
        }
        crate::weapons::BOW => styled(&tr, "tooltip.mekanism.fire_mode", PINK, &[on_off(crate::weapons::fire_mode(stack))]),
        crate::weapons::FLAMETHROWER => {
            use crate::weapons::Mode;
            let mode = crate::weapons::flame_mode(stack);
            let color = match mode {
                Mode::Combat => YELLOW,
                Mode::Heat => ORANGE,
                Mode::Inferno => DARK_RED,
            };
            vec![(tr(&format!("flamethrower.mekanism.{}", mode.name()), &[]), color)]
        }
        crate::walkie::ID => styled(&tr, "walkie.mekanismadditions.channel", GRAY, &[(crate::walkie::data(stack).0.to_string(), WHITE)]),
        // `IModuleContainerItem.getScrollTextComponent`: the first module whose mode the key
        // steps, which most say nothing about.
        "mekanism:meka_tool" => {
            let c = Container::of(stack);
            let first = c.modules.iter().find(|m| m.enabled && m.mode_key)?;
            match first.id.as_str() {
                "mekanism:excavation_escalation_unit" => {
                    let i = first.choice("efficiency");
                    // `ExcavationMode.color`, by `sliceName`.
                    let color = [WHITE, PINK, BRIGHT_GREEN, YELLOW, ORANGE, RED][i.min(5)];
                    speed(format!("radial.mekanism.excavation_speed.{}", modules::EXCAVATION[i]), color, modules::EFFICIENCY[i])
                }
                "mekanism:vein_mining_unit" if first.flag("extended_mode") && crate::config::gear::MEKATOOL_EXTENDED_MINING.get() => vec![(tr("radial.mekanism.vein.extended", &[]), PINK)],
                "mekanism:vein_mining_unit" => vec![(tr("radial.mekanism.vein.normal", &[]), AQUA)],
                _ => return None,
            }
        }
        _ if crate::fluid_tank_item::tank_info(stack.item()).is_some() => styled(&tr, "tooltip.mekanism.bucket_mode", GRAY, &[on_off(crate::fluid_tank_item::bucket_mode(stack))]),
        _ => return None,
    })
}

/// How far over the bottom the text goes, for the taller of the bars beside the hotbar (39 with
/// none: `Hud.leftHeight`).
fn shift(bars: f32, can_be_hurt: bool, message: bool) -> f32 {
    let base = bars.max(59.0);
    let base = match (can_be_hurt, message) {
        (false, _) => base - 14.0,
        (true, true) => base + 14.0,
        (true, false) => base,
    };
    base + 13.0
}

/// The layer's draw.
pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    let timer = TIMER.load(Ordering::Relaxed);
    if timer <= 1 {
        return;
    }
    let Some(player) = host.local_player() else { return };
    let mode = player.game_mode(host);
    if mode == Some(GameMode::Spectator) {
        return;
    }
    let Some(stack) = host.living(player.entity()).and_then(|l| l.hand_item(host, Hand::Main)) else { return };
    let Some(runs) = text(host, &stack) else { return };
    let [w, h] = draw.size();
    // `leftHeight` and `rightHeight`: 10 over the top of the highest bar.
    let bars = ["player_health", "armor_level", "food_level", "vehicle_health", "air_level"].map(|l| (format!("minecraft:{l}"), 10.0));
    let bars = bars.into_iter().chain([(crate::hud::ENERGY_LAYER.to_owned(), 10.0)]);
    let tallest = bars.filter_map(|(layer, over)| Some(h - host.hud_layer_bounds(&layer)?[1] + over)).fold(39.0, f32::max);
    let hurt = mode != Some(GameMode::Creative);
    let up = shift(tallest, hurt, host.hud_layer_bounds("minecraft:overlay_message").is_some());
    let width: f32 = runs.iter().map(|(t, _)| draw.text_width(t)).sum();
    let (mut x, y) = ((w - width) / 2.0, h - up);
    let fade = timer as f32 / BASE_TIMER as f32;
    // `GuiUtils.drawBackdrop`: the accessibility option's text background.
    let background = host.gui_options().background_color(0.0);
    if background != 0 {
        draw.fill([x - 2.0, y - 2.0, width + 4.0, 13.0], faded(background, fade));
    }
    for (text, rgb) in &runs {
        draw.text(text, [x, y], faded(0xFF00_0000 | rgb, fade), true);
        x += draw.text_width(text);
    }
}

/// `argb` with its alpha times `by`.
fn faded(argb: u32, by: f32) -> u32 {
    let alpha = ((argb >> 24) as f32 * by).round() as u32;
    alpha << 24 | argb & 0xFF_FF_FF
}

pub fn register(r: &mut dyn Registrar) {
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<ShowModeChange>(PayloadId("mekanism:show_mode_change".into()), |_, _| {
        show();
        Ok(())
    });
    let _ = TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_keep_their_colours() {
        let tr = |key: &str, args: &[&str]| args.iter().enumerate().fold(key.to_owned(), |t, (i, a)| t.replace(&format!("%{}$s", i + 1), a));
        let runs = styled(&tr, "%1$s (%2$s)", WHITE, &[("Fast".into(), INDIGO), ("32".into(), AQUA)]);
        assert_eq!(runs, [("Fast".into(), INDIGO), (" (".into(), WHITE), ("32".into(), AQUA), (")".into(), WHITE)]);
        assert_eq!(styled(&tr, "Channel: %1$s", GRAY, &[("3".into(), WHITE)]), [("Channel: ".into(), GRAY), ("3".into(), WHITE)]);
    }

    #[test]
    fn the_text_stands_over_the_bars() {
        assert_eq!((shift(49.0, true, false), shift(49.0, true, true)), (72.0, 86.0));
        assert_eq!((shift(39.0, false, true), shift(69.0, true, false)), (58.0, 82.0));
        assert_eq!((faded(0xFF_12_34_56, 0.5), faded(0x80_00_00_00, 0.5)), (0x80_12_34_56, 0x40_00_00_00));
    }
}
