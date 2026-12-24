//! The scroll bar of both QIO dashboards (`GuiSlotScroll`, `GuiScrollBar`) and their height
//! control (`GuiResizeControls`). The list's slots are the menu's, always as many; scrolling is a
//! menu button that carries the first row wanted, so players whose screens have different heights
//! can use one dashboard.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use mod_api::{ClientHost, DrawContext, Flow};

use crate::qio::{COLUMNS, MAX_ROWS, MIN_ROWS, WIDTH};

/// Buttons from here on ask for a first row: this plus the row.
const SCROLL_TO: i32 = 100_000;
/// The dashboard opens again at its new height (`GuiQIOItemViewer.resize` lays the screen out
/// again, which here only an opening does).
pub const REOPEN: i32 = 745;

/// Where the list starts, and the bar: 4 right of the slots, 14 wide.
const LIST: [f32; 2] = [7.0, 21.0];
const BAR_X: f32 = LIST[0] + COLUMNS as f32 * 18.0 + 4.0;
const BAR_W: f32 = 14.0;
/// The bar's handle.
const HANDLE: [f32; 2] = [12.0, 15.0];

/// `ClientConfig.qioItemViewerSlotsY`, kept for `screen`, which has no client host.
static TALL: AtomicUsize = AtomicUsize::new(DEFAULT_ROWS);
pub const DEFAULT_ROWS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Bar {
    menu: &'static str,
    row: usize,
    total: usize,
    rows: usize,
}

thread_local! {
    /// What the last frame showed.
    static BAR: Cell<Option<Bar>> = const { Cell::new(None) };
    /// The row asked for and when, until the server shows it.
    static WANTED: Cell<Option<(usize, Instant)>> = const { Cell::new(None) };
    static DRAGGED: Cell<bool> = const { Cell::new(false) };
    /// The expand button was pressed at its most: its tooltip shows until then (`tooltipTicks`).
    static COMPENSATE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The most first row that still fills the screen.
fn last_row(total: usize, rows: usize) -> usize {
    total.saturating_sub(rows)
}

/// The row a scroll button asks for, in a list of `total` rows.
pub fn asked(id: i32, total: usize) -> Option<usize> {
    let row = usize::try_from(id.checked_sub(SCROLL_TO)?).ok()?;
    Some(row.min(last_row(total, MIN_ROWS)))
}

/// The row under a handle held at `y` of a bar `height` high.
fn row_at(y: f32, height: f32, last: usize) -> usize {
    let part = (y - 1.0 - HANDLE[1] / 2.0) / (height - 2.0 - HANDLE[1]).max(1.0);
    (part.clamp(0.0, 1.0) * last as f32).round() as usize
}

pub fn tall() -> usize {
    TALL.load(Ordering::Relaxed)
}

/// Follows the setting.
pub fn client_tick(host: &dyn ClientHost) {
    let rows = crate::settings::client_f64(host, crate::settings::QIO_SLOTS_TALL, DEFAULT_ROWS as f64);
    TALL.store((rows as usize).clamp(MIN_ROWS, MAX_ROWS), Ordering::Relaxed);
}

fn want(row: usize) {
    WANTED.set(Some((row, Instant::now())));
}

/// The row the player looks at: the one asked for while the server hasn't answered.
fn current(bar: Bar) -> usize {
    WANTED.get().filter(|(_, at)| at.elapsed() < Duration::from_millis(500)).map_or(bar.row, |(row, _)| row)
}

fn ask(row: usize) -> i32 {
    want(row);
    SCROLL_TO + row as i32
}

fn bar_rect(rows: usize) -> [f32; 4] {
    [BAR_X, LIST[1], BAR_W, rows as f32 * 18.0]
}

/// `GuiResizeControls`: left, its top at the middle of the screen.
fn controls(rows: usize) -> [f32; 4] {
    [-26.0, ((crate::qio::DASH_H - crate::qio::lift(rows)) / 2.0).floor(), 26.0, 40.0]
}

fn buttons(rows: usize) -> [[f32; 4]; 2] {
    let [x, y, _, _] = controls(rows);
    [[x + 4.0, y + 5.0, 19.0, 9.0], [x + 4.0, y + 26.0, 19.0, 9.0]]
}

/// The height after a press (`resize`): one row more or less, with shift the most or least.
fn resized(tall: usize, most: usize, more: bool, shift: bool) -> usize {
    match (more, shift) {
        (true, true) => most,
        (true, false) => tall + 1,
        (false, true) => MIN_ROWS,
        (false, false) => tall.saturating_sub(1),
    }
    .clamp(MIN_ROWS, most)
}

/// Draws both; `row` and `total` are the server's.
pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], menu: &'static str, row: i32, total: i32, rows: usize) {
    let bar = Bar { menu, row: row.max(0) as usize, total: total.max(1) as usize, rows };
    BAR.set(Some(bar));
    if WANTED.get().is_some_and(|(w, _)| w == bar.row) {
        WANTED.set(None);
    }
    let last = last_row(bar.total, rows);
    // The list shrank under the player, or a shorter screen left it further down.
    if bar.row > last && WANTED.get().is_none_or(|(_, at)| at.elapsed() > Duration::from_millis(500)) {
        crate::machine_screen::send_button(ask(last));
    }
    let at = |r: [f32; 4]| [origin[0] + r[0], origin[1] + r[1], r[2], r[3]];
    let r = at(bar_rect(rows));
    crate::gui::holder(draw, r);
    let part = if last == 0 { 0.0 } else { current(bar).min(last) as f32 / last as f32 };
    let handle = [r[0] + 1.0, r[1] + 1.0 + ((r[3] - 2.0 - HANDLE[1]) * part).floor(), HANDLE[0], HANDLE[1]];
    let sprite = if last == 0 { "mekanism:scroll/bar_inactive" } else { "mekanism:scroll/bar" };
    if !crate::gui::whole(draw, sprite, handle, None) {
        draw.fill(handle, 0xFF_8B_8B_8B);
    }

    let tr = |key: &str| host.translate(key).unwrap_or_else(|| key.to_owned());
    let tab = at(controls(rows));
    crate::mb_screen::panel(draw, tab);
    let label = tr("gui.mekanism.height");
    let w = draw.text_width(&label) * 0.6;
    draw.text_scaled(&label, [tab[0] + (tab[2] - w) / 2.0, tab[1] + 17.0], crate::gui::TEXT, false, 0.6);
    let active = [tall() < crate::qio::rows_max(), tall() > MIN_ROWS];
    for ((r, on), text) in buttons(rows).into_iter().zip(active).zip(["+", "-"]) {
        crate::mb_screen::button(draw, at(r), text, on, 0xFF_55_55_55);
    }
}

/// A press at `at`: on the bar, the row under it; on the height control, the new height.
pub fn click(host: &dyn ClientHost, at: [f32; 2], rows: usize) -> Option<i32> {
    let r = bar_rect(rows);
    if crate::mb_screen::inside(at, r) {
        let bar = BAR.get()?;
        DRAGGED.set(true);
        return Some(ask(row_at(at[1] - r[1], r[3], last_row(bar.total, rows))));
    }
    let i = buttons(rows).iter().position(|r| crate::mb_screen::inside(at, *r))?;
    let most = crate::qio::rows_max();
    let next = resized(tall(), most, i == 0, crate::side_screen::sneaking(host));
    if next == tall() {
        if i == 0 {
            COMPENSATE.set(Some(Instant::now() + Duration::from_secs(5)));
        }
        return Some(crate::sides::button::NOTHING);
    }
    host.set_setting(crate::MOD_ID, crate::settings::QIO_SLOTS_TALL, &next.to_string());
    TALL.store(next, Ordering::Relaxed);
    Some(REOPEN)
}

pub fn tooltip(host: &dyn ClientHost, at: [f32; 2], rows: usize, lines: &mut Vec<String>) {
    if crate::mb_screen::inside(at, controls(rows)) && tall() >= crate::qio::rows_max() && COMPENSATE.get().is_some_and(|t| Instant::now() < t) {
        lines.extend(host.translate("qio.mekanism.compensate_tooltip"));
    }
}

fn shown(menu: Option<&str>) -> Option<Bar> {
    BAR.get().filter(|b| menu == Some(b.menu))
}

/// The wheel over the list or its bar: a row a notch.
pub fn scrolled(event: &mod_api::ScreenMouseScrolledPreEvent<'_>) -> Flow {
    let Some(bar) = shown(event.screen.menu) else { return Flow::Continue };
    let at = [event.screen.mouse[0] - event.screen.rect[0], event.screen.mouse[1] - event.screen.rect[1]];
    let list = [LIST[0], LIST[1], WIDTH - 2.0 * LIST[0], bar.rows as f32 * 18.0];
    if !crate::mb_screen::inside(at, list) || event.scroll[1] == 0.0 {
        return Flow::Continue;
    }
    let now = current(bar);
    let next = if event.scroll[1] > 0.0 { now.saturating_sub(1) } else { (now + 1).min(last_row(bar.total, bar.rows)) };
    if next != now {
        crate::machine_screen::send_button(ask(next));
    }
    Flow::Cancel
}

/// The bar's handle follows the mouse.
pub fn dragged(event: &mod_api::ScreenMouseDraggedPreEvent<'_>) -> Flow {
    let Some(bar) = shown(event.screen.menu).filter(|_| DRAGGED.get()) else { return Flow::Continue };
    let r = bar_rect(bar.rows);
    let row = row_at(event.screen.mouse[1] - event.screen.rect[1] - r[1], r[3], last_row(bar.total, bar.rows));
    if row != current(bar) {
        crate::machine_screen::send_button(ask(row));
    }
    Flow::Cancel
}

pub fn released() {
    DRAGGED.set(false);
}

pub fn closed() {
    BAR.set(None);
    WANTED.set(None);
    DRAGGED.set(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_carry_the_row() {
        assert_eq!(asked(SCROLL_TO + 3, 10), Some(3));
        assert_eq!(asked(SCROLL_TO + 30, 10), Some(8), "past the end: the last two rows");
        assert_eq!(asked(SCROLL_TO + 3, 1), Some(0));
        assert_eq!(asked(REOPEN, 10), None);
    }

    #[test]
    fn the_bar_reaches_both_ends() {
        assert_eq!((row_at(0.0, 90.0, 40), row_at(90.0, 90.0, 40), row_at(45.0, 90.0, 40)), (0, 40, 20));
        assert_eq!(row_at(50.0, 90.0, 0), 0);
    }

    #[test]
    fn heights_stay_in_range() {
        assert_eq!((resized(4, 5, true, false), resized(5, 5, true, false)), (5, 5));
        assert_eq!((resized(4, 5, false, true), resized(2, 5, false, false), resized(2, 5, true, true)), (2, 2, 5));
        assert_eq!(resized(5, 3, false, false), 3, "a window that fits three rows");
    }
}
