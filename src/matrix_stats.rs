//! The induction matrix's stats page (`GuiMatrixStats`, `MekanismContainerTypes.MATRIX_STATS`):
//! a menu of its own without slots or the player's inventory (`EmptyTileContainer`), opened by
//! the stats tab and left by the main tab.
//!
//! It is a menu type of its own (`mekanism:matrix_stats`); its one declared slot and the
//! inventory a menu always has are laid out off the screen. While someone has it open, the
//! matrix's lowest corner sends it the same values the main screen's menu data carries
//! (`induction::DATA`) whenever they change. It closes when the matrix breaks.

use crate::induction::{Shown, DATA};
use mod_api::{ClientHost, Host, LevelRef, MenuKey, MenuReplace, PayloadCodec, PayloadId, Registrar, ServerHost, Text, ToClient};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const ID: &str = "mekanism:matrix_stats";
/// Where a slot nobody may see goes: a hidden one would refuse to open.
const OFF: f32 = -10_000.0;

/// The values the page shows (`mekanism:matrix_stats`).
#[derive(PayloadCodec)]
pub struct Info {
    values: Vec<i32>,
}

struct Session {
    dimension: String,
    keeper: [i32; 3],
    sent: Vec<i32>,
}

static MENU_KEY: OnceLock<MenuKey> = OnceLock::new();
static INFO_TOKEN: OnceLock<ToClient<Info>> = OnceLock::new();
/// Who has the page open, on the server.
static SESSIONS: Mutex<Option<HashMap<u128, Session>>> = Mutex::new(None);
/// What this client's page shows.
static SHOWN: Mutex<Vec<i32>> = Mutex::new(Vec::new());

/// The stats tab: the page of the matrix kept at `keeper` replaces the main screen.
pub fn open(host: &mut dyn ServerHost, uuid: u128, keeper: [i32; 3]) {
    let Some(player) = host.player(uuid) else { return };
    let key = match MENU_KEY.get() {
        Some(k) => *k,
        None => {
            let Some(k) = host.menu_keys().into_iter().find(|k| k.id(&*host) == ID) else { return };
            *MENU_KEY.get_or_init(|| k)
        }
    };
    let title = Text::translate("matrix.mekanism.stats", vec![]);
    if !matches!(player.open_mod_menu(host, key, title, Vec::new(), Some(keeper), MenuReplace::InPlace), Ok(Some(_))) {
        return;
    }
    let dimension = host.dimension().to_owned();
    SESSIONS.lock().unwrap().get_or_insert_with(HashMap::new).insert(uuid, Session { dimension, keeper, sent: Vec::new() });
}

pub fn closed(event: &mod_api::MenuClosedEvent) {
    if let Some(m) = SESSIONS.lock().unwrap().as_mut() {
        m.remove(&event.uuid);
    }
}

fn watchers(dimension: &str, keeper: [i32; 3]) -> Vec<u128> {
    let sessions = SESSIONS.lock().unwrap();
    sessions.iter().flatten().filter(|(_, s)| s.keeper == keeper && s.dimension == dimension).map(|(u, _)| *u).collect()
}

/// Whether someone has the page of the matrix kept at `keeper` open.
pub fn viewed(dimension: &str, keeper: [i32; 3]) -> bool {
    !watchers(dimension, keeper).is_empty()
}

/// The matrix is gone: its pages close.
pub fn close(host: &mut dyn ServerHost, keeper: [i32; 3]) {
    for uuid in watchers(host.dimension(), keeper) {
        host.close_menu(uuid);
    }
}

/// Sends the matrix's values to every open page that hasn't got them.
pub fn update(host: &mut dyn ServerHost, keeper: [i32; 3], values: &[i32]) {
    let Some(token) = INFO_TOKEN.get() else { return };
    for uuid in watchers(host.dimension(), keeper) {
        let stale = SESSIONS.lock().unwrap().as_mut().and_then(|m| m.get_mut(&uuid)).is_some_and(|s| {
            let stale = s.sent != values;
            if stale {
                s.sent = values.to_vec();
            }
            stale
        });
        if stale && let Some(player) = host.player(uuid) {
            let _ = token.send(host, player, &Info { values: values.to_vec() });
        }
    }
}

const GAUGE: [f32; 4] = [6.0, 13.0, 18.0, 60.0];
/// `GuiVerticalRateBar`: 6 × 58 in a frame.
const IN_BAR: [f32; 4] = [30.0, 13.0, 8.0, 60.0];
const OUT_BAR: [f32; 4] = [38.0, 13.0, 8.0, 60.0];

/// How much of a rate bar's 58 pixels is filled (`GuiBar.calculateSize`).
pub fn bar_height(rate: u64, transfer: u64) -> f32 {
    if transfer == 0 {
        return 0.0;
    }
    ((rate as f64 / transfer as f64).min(1.0) * 58.0).round() as f32
}

struct StatsPage;

#[mod_api::horizon_part]
impl mod_api::MenuPart for StatsPage {
    fn menu_screen(&self, _: &dyn ClientHost, _: &mut mod_api::MenuScreenEvent<'_>) -> Option<mod_api::Screen> {
        SHOWN.lock().unwrap().clear();
        Some(mod_api::Screen {
            width: 176.0,
            height: 166.0,
            slots: crate::machine::screen_slots(vec![Some([OFF, OFF])]),
            inventory_x: OFF,
            inventory_y: OFF,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn menu_screen_click(&self, _: &dyn ClientHost, event: &mut mod_api::MenuScreenClickEvent<'_>) -> Option<i32> {
        crate::mb_screen::inside(event.at, crate::induction::STAT_TAB).then_some(0)
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenTooltipEvent<'_>) {
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        if crate::mb_screen::inside(event.at, crate::induction::STAT_TAB) {
            event.lines.push(tr("tab.mekanism.main", &[]));
        }
        let Some(v) = Shown::read(&SHOWN.lock().unwrap()) else { return };
        let j = crate::mb_screen::joules;
        if crate::mb_screen::inside(event.at, GAUGE) {
            event.lines.push(format!("{} / {}", j(v.energy), j(v.capacity)));
        } else if crate::mb_screen::inside(event.at, IN_BAR) {
            event.lines.push(tr("matrix.mekanism.receiving_rate", &[&j(v.input)]));
        } else if crate::mb_screen::inside(event.at, OUT_BAR) {
            event.lines.push(tr("matrix.mekanism.outputting_rate", &[&j(v.output)]));
        } else if crate::mb_screen::inside(event.at, crate::induction::ENERGY_TAB) {
            event.lines.extend(crate::induction::energy_lines(host, &v));
        }
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let j = crate::mb_screen::joules;
        // The panel alone: no slots, no inventory (`EmptyTileContainer`).
        if !crate::gui::sliced(draw, "mekanism:base", [16.0, 16.0], 4.0, at([0.0, 0.0, 176.0, 166.0])) {
            draw.fill(at([0.0, 0.0, 176.0, 166.0]), 0xFF_C6_C6_C6);
        }
        crate::gui::side_tab(draw, at(crate::induction::STAT_TAB), true, crate::gui::tab_color::PLAIN, "mekanism:transmission/energy");
        crate::gui::energy_tab(draw, at(crate::induction::ENERGY_TAB));
        crate::gui::title(draw, [ox, oy], &tr("matrix.mekanism.stats", &[]), [0.0, 176.0], 5.0);
        let Some(v) = Shown::read(&SHOWN.lock().unwrap()) else { return };
        let fill = if v.capacity == 0 { 0.0 } else { (v.energy as f64 / v.capacity as f64) as f32 };
        crate::gui::gauge_of(draw, at(GAUGE), fill, 0xFF_3C_FE_9A, crate::gui::Fill::Energy);
        for (r, rate) in [(IN_BAR, v.input), (OUT_BAR, v.output)] {
            let r = at(r);
            draw.fill(r, 0xFF_37_37_37);
            let h = bar_height(rate, v.transfer);
            let dst = [r[0] + 1.0, r[1] + 59.0 - h, 6.0, h];
            if h > 0.0 && !draw.sprite("mekanism:bar/vertical_rate", [0.0, 58.0 - h, 6.0, h], dst, None) {
                draw.fill(dst, 0xFF_FF_6A_00);
            }
        }
        // `extractLabels`: each text 8 in from the x it is given (`maxLengthPad`).
        let heading = 0xFF_20_20_80;
        let size = tr("matrix.mekanism.dimensions.representation", &[&v.size[0].to_string(), &v.size[1].to_string(), &v.size[2].to_string()]);
        let rows: [(f32, f32, String, u32); 9] = [
            (53.0, 26.0, tr("boolean.mekanism.input", &[]), heading),
            (59.0, 35.0, format!("{} / {}", j(v.input), j(v.transfer)), crate::gui::TEXT),
            (53.0, 46.0, tr("boolean.mekanism.output", &[]), heading),
            (59.0, 55.0, format!("{} / {}", j(v.output), j(v.transfer)), crate::gui::TEXT),
            (8.0, 82.0, tr("matrix.mekanism.dimensions", &[]), heading),
            (14.0, 91.0, size, crate::gui::TEXT),
            (8.0, 102.0, tr("matrix.mekanism.constituents", &[]), heading),
            (14.0, 111.0, tr("matrix.mekanism.cells", &[&v.cells.to_string()]), crate::gui::TEXT),
            (14.0, 120.0, tr("matrix.mekanism.providers", &[&v.providers.to_string()]), crate::gui::TEXT),
        ];
        for (x, y, text, colour) in rows {
            draw.text_scaled(&text, [ox + x, oy + y], colour, false, 1.0);
        }
    }

    /// The main tab: back to the matrix's screen, where its slots are.
    fn menu_button_click(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonClickEvent<'_>) {
        let uuid = event.context.player;
        let keeper = SESSIONS.lock().unwrap().as_mut().and_then(|m| m.remove(&uuid).map(|s| s.keeper));
        let (Some(keeper), Some(player)) = (keeper, host.player(uuid)) else { return };
        if let Some(level) = player.level(&*host)
            && crate::induction::matrix_at(&*host, level, keeper).is_some_and(|m| m.cuboid.min == keeper)
            && let Some(entity) = host.block_entity(level, keeper)
        {
            let _ = player.open_menu(host, entity);
        }
    }

    fn blockless_menu_still_valid(&self, _: &dyn mod_api::LoopContext, event: &mut mod_api::BlocklessMenuStillValidEvent<'_>) {
        if let Some(clicked) = crate::mb_slots::clicked(event.player, event.pos) {
            event.valid = crate::mb_slots::near(event.eye, clicked);
        }
    }
}

/// The matrix whose shell holds `pos` is losing that block: its pages close with it.
pub fn break_block(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    let open = SESSIONS.lock().unwrap().as_ref().is_some_and(|m| !m.is_empty());
    if open && let Some(m) = crate::induction::matrix_at(&*host as &dyn Host, level, pos) {
        close(host, m.cuboid.min);
    }
}

pub fn register(r: &mut dyn Registrar) {
    r.menu_part(ID, StatsPage);
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Info>(PayloadId(ID.into()), |info, _| {
        if info.values.len() == DATA {
            *SHOWN.lock().unwrap() = info.values;
        }
        Ok(())
    });
    let _ = INFO_TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_bar_fills_against_the_transfer_cap() {
        assert_eq!(bar_height(0, 256_000), 0.0);
        assert_eq!(bar_height(128_000, 256_000), 29.0);
        assert_eq!(bar_height(512_000, 256_000), 58.0);
        assert_eq!(bar_height(5, 0), 0.0);
    }
}
