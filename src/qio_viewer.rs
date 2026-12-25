//! The screen of both QIO dashboards (`GuiQIOItemViewer`, `GuiQIODashboard`,
//! `GuiPortableQIODashboard`): the frequency's items in a list 8 to 16 slots wide, sorted and
//! searched by the client, and up to three crafting windows (`GuiCraftingWindow`) that float over
//! it, are dragged about and may be pinned. The server's side is `qio_dashboard.rs`.
//!
//! A mod's screen can't move its menu's slots once it is open, so the crafting windows' slots stay
//! off the screen for the game: here they are drawn, shown their tooltips and clicked (`MenuClick`,
//! which the game predicts and sends as its own clicks). A window is drawn over everything under
//! it, and what it covers is out of reach while the mouse is over it.

use crate::mb_screen::{inside, tr};
use crate::qio::{self, Search, SORTS};
use crate::qio_dashboard::{self as server, op, Act, Info, Rows, INPUTS, PER_WINDOW, SLOTS, WINDOWS};
use crate::machine::Stack;
use crate::settings::{QIO_AUTO_FOCUS, QIO_DESCENDING, QIO_REJECTS, QIO_SLOTS_TALL, QIO_SLOTS_WIDE, QIO_SORT};
use mod_api::{ClientHost, DragKind, DrawContext, Flow, ItemStack, MenuClick, MouseButton, SwapWith, Text};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// `QIOItemViewerContainer.SLOTS_X_MIN` and `SLOTS_X_MAX`, `SLOTS_Y_MIN` and `SLOTS_Y_MAX`, and
/// `ClientConfig`'s default size.
pub const COLUMNS: [usize; 2] = [8, 16];
pub const ROWS: [usize; 2] = [2, 48];
pub const DEFAULT: [usize; 2] = [8, 4];
/// `SLOTS_START_Y`, and the list's left edge.
const LIST: [f32; 2] = [7.0, 43.0];
/// The scroll bar's width and its handle's size (`GuiScrollBar`).
const BAR_W: f32 = 14.0;
const HANDLE: [f32; 2] = [12.0, 15.0];
/// The tabs' tops (`GuiQIOItemViewer.addGuiElements`): crafting windows, target direction.
const CRAFTING_TAB: [f32; 4] = [-26.0, 34.0, 26.0, 26.0];
const TARGET_TAB: [f32; 4] = [-26.0, 60.0, 26.0, 26.0];
/// `GuiCraftingWindow`: its size, and in it the inputs, the arrow, the output and the clear button.
const WINDOW: [f32; 2] = [124.0, 80.0];
const GRID: [f32; 2] = [8.0, 18.0];
const ARROW: [f32; 2] = [70.0, 38.0];
const OUTPUT: [f32; 2] = [100.0, 36.0];
const CLEAR: [f32; 4] = [104.0, 60.0, 14.0, 14.0];
/// `GuiWindow`'s own buttons.
const CLOSE: [f32; 4] = [6.0, 6.0, 8.0, 8.0];
const PIN: [f32; 4] = [16.0, 6.0, 16.0, 8.0];
const KEYS: [&str; WINDOWS] = ["qio_crafting0", "qio_crafting1", "qio_crafting2"];
/// Off the screen, yet a slot that can come back.
const OFF: [f32; 2] = [-10_000.0, -10_000.0];
/// `GuiSlot.DEFAULT_HOVER_COLOR`.
const HOVERED: u32 = 0x80_FF_FF_FF;
/// `SpecialColors.TEXT_SCREEN`.
const SCREEN_TEXT: u32 = 0xFF_3C_FE_9A;

/// The size a dashboard opened now has, the one the open screen was laid out with, and the
/// GUI's height, noted by [`refresh`].
static WANTED: [AtomicUsize; 2] = [AtomicUsize::new(DEFAULT[0]), AtomicUsize::new(DEFAULT[1])];
static LAID: [AtomicUsize; 2] = [AtomicUsize::new(DEFAULT[0]), AtomicUsize::new(DEFAULT[1])];
static GUI_HEIGHT: AtomicUsize = AtomicUsize::new(0);

fn load(of: &[AtomicUsize; 2]) -> [usize; 2] {
    [of[0].load(Ordering::Relaxed), of[1].load(Ordering::Relaxed)]
}

/// `QIOItemViewerContainer.getSlotsYMax` of a GUI `height` high.
pub fn rows_max(height: usize) -> usize {
    ((height as f64 * 0.05 - 8.0).ceil() as i64 + 1).clamp(ROWS[0] as i64, ROWS[1] as i64) as usize
}

/// Sends what the screen did.
pub fn client_tick(host: &mut dyn ClientHost) {
    for act in std::mem::take(&mut *OUT.lock().unwrap()) {
        server::act(host, &act);
    }
    let clicks = with(|v| std::mem::take(&mut v.clicks));
    if !clicks.is_empty()
        && let Some(menu) = host.local_player().and_then(|p| p.container_menu(&*host)).filter(|m| ids(m.kind(&*host).flatten().as_deref()).is_some())
    {
        menu.click(host, &clicks);
    }
}

/// Follows the settings and the game window.
fn refresh(host: &dyn ClientHost) {
    if let (Some([_, h]), Some(scale)) = (host.window_size(), host.gui_scale()) {
        GUI_HEIGHT.store(h.div_ceil(scale.max(1)) as usize, Ordering::Relaxed);
    }
    let read = |key, default: usize, [least, most]: [usize; 2]| (crate::settings::client_f64(host, key, default as f64) as usize).clamp(least, most);
    WANTED[0].store(read(QIO_SLOTS_WIDE, DEFAULT[0], COLUMNS), Ordering::Relaxed);
    WANTED[1].store(read(QIO_SLOTS_TALL, DEFAULT[1], ROWS), Ordering::Relaxed);
}

static OUT: Mutex<Vec<Act>> = Mutex::new(Vec::new());

// ------------------------------------------------------------------ state

/// One item type of the frequency.
struct Entry {
    stack: ItemStack,
    name: String,
    id: String,
    count: u64,
    tags: Option<Vec<String>>,
    /// Its tooltip's lines, once a search wanted them.
    lines: Option<Vec<String>>,
}

/// What stays when the screen is laid out anew (`recreateViewer`).
struct Kept {
    text: String,
    open: Vec<usize>,
    row: usize,
}

/// The held stack drawn over slots (`AbstractContainerScreen.isQuickCrafting`).
struct Drag {
    button: i32,
    slots: Vec<usize>,
    /// The press was the second of a double click: letting go gathers the item.
    double: bool,
}

#[derive(Default)]
struct View {
    menu: Option<&'static str>,
    window: i32,
    info: Option<Info>,
    entries: HashMap<i32, Entry>,
    /// The rows listed, sorted and searched; made anew when `stale`.
    listed: Vec<i32>,
    stale: bool,
    query: String,
    search: Search,
    /// The first row shown.
    row: usize,
    /// The open crafting windows, the one with the focus last, and the pinned ones.
    open: Vec<usize>,
    pinned: [bool; WINDOWS],
    dropdown: bool,
    bar_held: bool,
    /// The expand button was pressed at its most: its tooltip shows until then (`tooltipTicks`).
    compensate: Option<Instant>,
    /// The listed item under the mouse.
    hover: Option<(i32, usize)>,
    drag: Option<Drag>,
    /// The slot last pressed, when, with which button, and what it held then.
    last: Option<(usize, Instant, i32, Option<ItemStack>)>,
    /// Clicks on slots for the next tick.
    clicks: Vec<MenuClick>,
    sent_select: Option<i32>,
    /// The screen's corner when last drawn.
    origin: [f32; 2],
    /// Something is drawn: set by the background, taken by the foreground.
    drawn: bool,
    opening: bool,
    kept: Option<Kept>,
}

static VIEW: Mutex<Option<View>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut View) -> T) -> T {
    let mut view = VIEW.lock().unwrap();
    f(view.get_or_insert_with(View::default))
}

fn ids(menu: Option<&str>) -> Option<&'static str> {
    [qio::DASHBOARD, crate::portable_qio::ID].into_iter().find(|id| menu == Some(*id))
}

impl View {
    fn act(&self, op: i32, a: i32, b: i32) {
        OUT.lock().unwrap().push(Act { window: self.window, op, a, b });
    }
}

/// The server's list, or what changed in it (`QIOItemViewerContainer.handleUpdate`).
pub fn rows(host: &dyn ClientHost, rows: Rows) {
    with(|v| {
        if rows.reset {
            v.entries.clear();
            v.listed.clear();
            v.window = rows.window;
        } else if rows.window != v.window {
            return;
        }
        for row in rows.rows {
            let count = row.count.max(0) as u64;
            if let Some(e) = v.entries.get_mut(&row.id) {
                e.count = count;
            } else if let Some(stack) = Some(row.item).filter(|t| !t.is_empty()).and_then(|t| host.item_from_snbt(&t)) {
                let id = stack.item().id(host);
                let name = host.hover_name_text(&stack).ok().and_then(|t| host.text_string(&t).ok()).filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone());
                v.entries.insert(row.id, Entry { stack, name, id, count, tags: None, lines: None });
            }
        }
        v.stale = true;
    });
}

pub fn info(info: Info) {
    with(|v| {
        v.window = info.window;
        v.info = Some(info);
    });
}

fn matches(host: &dyn ClientHost, search: &Search, e: &mut Entry) -> bool {
    let wants = |kind| search.iter().flatten().any(|(k, _)| *k == kind);
    if wants('#') && e.tags.is_none() {
        e.tags = Some(crate::filters::item_tags(host, &e.stack));
    }
    if wants('$') && e.lines.is_none() {
        let creative = host.local_player().and_then(|p| p.is_creative(host)) == Some(true);
        let lines = mod_api::ItemResource::of(&e.stack).tooltip(host, true, creative).unwrap_or_default();
        let text = |l| match l {
            mod_api::TooltipElement::Text(t, _) => host.text_string(&t).ok().map(|t| t.to_lowercase()),
            _ => None,
        };
        e.lines = Some(lines.into_iter().filter_map(text).collect());
    }
    qio::search_matches(search, &e.name, &e.id, e.tags.as_deref().unwrap_or_default(), e.lines.as_deref().unwrap_or_default())
}

/// Lists the rows anew. While `paused` (Shift held) the order stays: new items come last and
/// those gone stay as a yellow 0 (`QIOItemViewerContainer.pauseSorting`).
fn list(host: &dyn ClientHost, v: &mut View, paused: bool) {
    let search = &v.search;
    let mut found: Vec<i32> = v.entries.iter_mut().filter_map(|(id, e)| (e.count > 0 && (search.is_empty() || matches(host, search, e))).then_some(*id)).collect();
    if paused {
        let listed: std::collections::HashSet<i32> = v.listed.iter().copied().collect();
        found.retain(|id| !listed.contains(id));
        found.sort_unstable();
        v.listed.extend(found);
        return;
    }
    found.sort_unstable();
    let mut rows: Vec<(String, String, u64, i32)> = found.into_iter().map(|id| (v.entries[&id].name.clone(), v.entries[&id].id.clone(), v.entries[&id].count, id)).collect();
    let (sort, descending) = sorting(host);
    qio::sort_rows(&mut rows, sort, descending);
    v.listed = rows.into_iter().map(|(_, _, _, id)| id).collect();
}

/// The player's sort type and direction (`qioItemViewerSortType`, `qioItemViewerSortDirection`).
fn sorting(host: &dyn ClientHost) -> (usize, bool) {
    let sort = host.setting_choice(QIO_SORT).unwrap_or(0) as usize;
    (sort.min(SORTS.len() - 1), crate::settings::client_bool(host, QIO_DESCENDING, false))
}

/// What the search takes (`GuiQIOItemViewer.isValidSearchChar`).
pub fn search_char(c: char) -> bool {
    "_ -/.\"'|():~@$#".contains(c) || c.is_numeric() || c.is_alphabetic()
}

/// A count in the list (`GuiSlotScroll.renderSlot`): none for one, whole below 10,000, then with
/// a unit and one decimal.
pub fn count_text(n: u64) -> Option<String> {
    match n {
        1 => None,
        0..10_000 => Some(n.to_string()),
        _ => {
            let (unit, scale) = [("E", 1e18), ("P", 1e15), ("T", 1e12), ("G", 1e9), ("M", 1e6), ("k", 1e3)].into_iter().find(|(_, s)| n as f64 >= *s).unwrap_or(("", 1.0));
            Some(format!("{}{unit}", (n as f64 / scale * 10.0).trunc() / 10.0))
        }
    }
}

// ------------------------------------------------------------------ places

/// `calcWidth`, `calcHeight`.
fn size([columns, rows]: [usize; 2]) -> [f32; 2] {
    [16.0 + columns as f32 * 18.0 + 18.0, LIST[1] + rows as f32 * 18.0 + 96.0]
}

/// The player's inventory: under the list, in the middle of it.
fn inventory([columns, rows]: [usize; 2]) -> [f32; 2] {
    [8.0 + (columns - COLUMNS[0]) as f32 * 9.0, LIST[1] + rows as f32 * 18.0 + 15.0]
}

fn list_rect([columns, rows]: [usize; 2]) -> [f32; 4] {
    [LIST[0], LIST[1], columns as f32 * 18.0, rows as f32 * 18.0]
}

fn bar_rect(laid: [usize; 2]) -> [f32; 4] {
    let [x, y, w, h] = list_rect(laid);
    [x + w + 4.0, y, BAR_W, h]
}

fn search_field(laid: [usize; 2]) -> [f32; 4] {
    [50.0, 30.0, size(laid)[0] - 60.0, 10.0]
}

fn sort_rect(laid: [usize; 2]) -> [f32; 4] {
    [size(laid)[0] - 63.0, LIST[1] + laid[1] as f32 * 18.0 + 1.0, 41.0, 12.0]
}

/// The option `i` of the open dropdown.
fn sort_option(laid: [usize; 2], i: usize) -> [f32; 4] {
    let [x, y, w, h] = sort_rect(laid);
    [x + 1.0, y + h + 10.0 * i as f32, w - 2.0, 10.0]
}

fn direction_rect(laid: [usize; 2]) -> [f32; 4] {
    [size(laid)[0] - 21.0, sort_rect(laid)[1], 12.0, 12.0]
}

fn rejects_tab(laid: [usize; 2]) -> [f32; 4] {
    [-26.0, size(laid)[1] - 35.0, 26.0, 26.0]
}

fn focus_tab(laid: [usize; 2]) -> [f32; 4] {
    [size(laid)[0], 6.0, 26.0, 26.0]
}

/// `GuiResizeControls`: its top at the middle of the screen; its expand and shrink buttons.
fn resize_tab(laid: [usize; 2]) -> [f32; 4] {
    [-26.0, (size(laid)[1] / 2.0).floor(), 26.0, 40.0]
}

fn resize_buttons(laid: [usize; 2]) -> [[f32; 4]; 2] {
    let [x, y, ..] = resize_tab(laid);
    [[x + 4.0, y + 5.0, 19.0, 9.0], [x + 4.0, y + 26.0, 19.0, 9.0]]
}

/// The height after a press (`resize`): one row more or less, with Shift the most or least.
fn resized(tall: usize, most: usize, more: bool, shift: bool) -> usize {
    match (more, shift) {
        (true, true) => most,
        (true, false) => tall + 1,
        (false, true) => ROWS[0],
        (false, false) => tall.saturating_sub(1),
    }
    .clamp(ROWS[0], most)
}

/// Where a crafting window opens (`GuiCraftingWindowTab`).
fn first_place(laid: [usize; 2]) -> [f32; 4] {
    [((size(laid)[0] - WINDOW[0]) / 2.0).floor(), 15.0, WINDOW[0], WINDOW[1]]
}

fn window_rect(laid: [usize; 2], w: usize) -> [f32; 4] {
    crate::windows::place(KEYS[w], first_place(laid))
}

fn add([x, y, ..]: [f32; 4], r: [f32; 4]) -> [f32; 4] {
    [x + r[0], y + r[1], r[2], r[3]]
}

/// Slot `i` (nine inputs, then the output) in its window: the item's corner.
fn window_slot(i: usize) -> [f32; 2] {
    if i == INPUTS { [OUTPUT[0] + 1.0, OUTPUT[1] + 1.0] } else { [GRID[0] + 1.0 + (i % 3) as f32 * 18.0, GRID[1] + 1.0 + (i / 3) as f32 * 18.0] }
}

/// The row under a handle held at `y` of a bar `height` high.
fn row_at(y: f32, height: f32, last: usize) -> usize {
    let part = (y - 1.0 - HANDLE[1] / 2.0) / (height - 2.0 - HANDLE[1]).max(1.0);
    (part.clamp(0.0, 1.0) * last as f32).round() as usize
}

/// The cell of the list at `at`: only its inside counts, not its border.
fn cell_at(laid: [usize; 2], at: [f32; 2]) -> Option<usize> {
    let [x, y, w, h] = list_rect(laid);
    if !inside(at, [x, y, w, h]) {
        return None;
    }
    let [dx, dy] = [at[0] - x, at[1] - y];
    let border = |d: f32| (1.0..17.0).contains(&(d % 18.0));
    (border(dx) && border(dy)).then_some((dy / 18.0) as usize * laid[0] + (dx / 18.0) as usize)
}

impl View {
    fn last_row(&self, laid: [usize; 2]) -> usize {
        self.listed.len().div_ceil(laid[0]).saturating_sub(laid[1])
    }

    /// The listed row in `cell`, and the cell.
    fn row_in(&self, laid: [usize; 2], cell: usize) -> Option<(i32, usize)> {
        Some((*self.listed.get(self.row * laid[0] + cell)?, cell))
    }

    /// The window at `at`, the topmost first.
    fn window_at(&self, laid: [usize; 2], at: [f32; 2]) -> Option<usize> {
        self.open.iter().rev().copied().find(|w| inside(at, window_rect(laid, *w)))
    }

    fn focus(&mut self, w: usize) {
        self.open.retain(|o| *o != w);
        self.open.push(w);
    }

    /// The menu slot at `at`, none under a window that covers it.
    fn slot_at(&self, laid: [usize; 2], at: [f32; 2]) -> Option<usize> {
        if let Some(w) = self.window_at(laid, at) {
            let r = window_rect(laid, w);
            return (0..PER_WINDOW).find(|i| inside([at[0] - r[0], at[1] - r[1]], box_of(window_slot(*i)))).map(|i| w * PER_WINDOW + i);
        }
        inventory_places(laid).into_iter().position(|to| inside(at, box_of(to))).map(|i| SLOTS + i)
    }
}

/// What the game takes for the slot whose item is at `at` (`isHovering`: a pixel around it).
fn box_of([x, y]: [f32; 2]) -> [f32; 4] {
    [x - 1.0, y - 1.0, 18.0, 18.0]
}

fn cell_place(laid: [usize; 2], cell: usize) -> [f32; 2] {
    [LIST[0] + 1.0 + (cell % laid[0]) as f32 * 18.0, LIST[1] + 1.0 + (cell / laid[0]) as f32 * 18.0]
}

/// The main inventory's slots, then the hotbar's.
fn inventory_places(laid: [usize; 2]) -> Vec<[f32; 2]> {
    let [x, y] = inventory(laid);
    (0..36).map(|i| [x + (i % 9) as f32 * 18.0, y + (i / 9) as f32 * 18.0 + if i >= 27 { 4.0 } else { 0.0 }]).collect()
}

// ------------------------------------------------------------------ the crafting windows' places

/// `ClientConfig.lastWindowPositions`: each window's last place from the screen's corner and
/// whether it is pinned, a line each.
fn saved_path() -> Option<mod_api::ConfigPath> {
    mod_api::ConfigPath::new(&format!("{}/qio_windows.txt", crate::MOD_ID)).ok()
}

type Saved = [Option<([f32; 2], bool)>; WINDOWS];

fn read_saved(text: &str) -> Saved {
    let mut out = [None; WINDOWS];
    for (slot, line) in out.iter_mut().zip(text.lines()) {
        let mut parts = line.split(' ');
        let mut number = || parts.next()?.parse::<f32>().ok().filter(|n| n.is_finite());
        if let (Some(x), Some(y)) = (number(), number()) {
            *slot = Some(([x, y], parts.next() == Some("pinned")));
        }
    }
    out
}

fn write_saved(saved: &Saved) -> String {
    saved.iter().map(|s| s.map_or("-\n".to_owned(), |([x, y], pinned)| format!("{x} {y} {}\n", if pinned { "pinned" } else { "free" }))).collect()
}

fn load_saved(host: &dyn ClientHost) -> Saved {
    saved_path().and_then(|p| host.config_files().read(&p).ok()).map(|b| read_saved(&String::from_utf8_lossy(&b))).unwrap_or_default()
}

/// `updateLastPosition` of `windows`, as they are.
fn save(host: &dyn ClientHost, v: &View, laid: [usize; 2], windows: &[usize]) {
    let old = load_saved(host);
    let mut new = old;
    for w in windows {
        let [x, y, ..] = window_rect(laid, *w);
        new[*w] = Some(([x, y], v.pinned[*w]));
    }
    if new != old && let Some(path) = saved_path() {
        let _ = host.config_files().write(&path, write_saved(&new).as_bytes());
    }
}

/// Opens window `w` where it was last, on a GUI of `gui` around the screen at `origin`
/// (`GuiWindow.calculateTarget`).
fn open_window(host: &dyn ClientHost, v: &mut View, w: usize, laid: [usize; 2], origin: [f32; 2], gui: [f32; 2]) {
    let first = first_place(laid);
    let saved = load_saved(host)[w];
    let [x, y] = saved.map_or([first[0], first[1]], |(at, _)| at);
    let on = crate::windows::on_screen([origin[0] + x, origin[1] + y, first[2], first[3]], gui);
    crate::windows::put(KEYS[w], [on[0] - origin[0], on[1] - origin[1]]);
    v.pinned[w] = saved.is_some_and(|(_, pinned)| pinned);
    v.focus(w);
}

fn close_window(host: &dyn ClientHost, v: &mut View, w: usize, laid: [usize; 2]) {
    save(host, v, laid, &[w]);
    v.open.retain(|o| *o != w);
}

/// The screen closed: its windows remember their places. (One laid out anew keeps them open.)
pub fn closed(host: &dyn ClientHost) {
    with(|v| {
        if v.menu.take().is_none() {
            return;
        }
        save(host, v, load(&LAID), &v.open);
        *v = View { kept: v.kept.take(), ..View::default() };
        crate::windows::released();
    });
}

// ------------------------------------------------------------------ drawing

/// `menu_screen`: the screen of either dashboard as large as the player set it.
pub fn screen(host: &dyn ClientHost) -> mod_api::Screen {
    refresh(host);
    let [columns, rows] = load(&WANTED);
    let height = GUI_HEIGHT.load(Ordering::Relaxed);
    let laid = [columns, if height == 0 { rows } else { rows.min(rows_max(height)) }];
    LAID[1].store(laid[1], Ordering::Relaxed);
    LAID[0].store(laid[0], Ordering::Relaxed);
    with(|v| v.opening = true);
    let ([width, height], [inventory_x, inventory_y]) = (size(laid), inventory(laid));
    mod_api::Screen { width, height, slots: vec![Some(OFF); SLOTS], inventory_x, inventory_y, own_background: true, own_labels: true, ..Default::default() }
}

/// The screen's first draw: the search field, the pinned windows (`initPinnedWindows`) or those
/// kept from before it was laid out anew.
fn opened(host: &dyn ClientHost, v: &mut View, menu: &'static str, laid: [usize; 2], origin: [f32; 2], gui: [f32; 2]) {
    v.opening = false;
    v.menu = Some(menu);
    (v.sent_select, v.hover, v.drag, v.last, v.stale) = (None, None, None, None, true);
    v.clicks.clear();
    crate::text_input::reset();
    crate::text_input::attach(menu, [0; 3], 50, search_char);
    let auto = crate::settings::client_bool(host, QIO_AUTO_FOCUS, true);
    crate::text_input::set_focus(menu, auto);
    match v.kept.take() {
        Some(kept) => {
            crate::text_input::set_text(menu, &kept.text);
            v.row = kept.row;
            for w in kept.open {
                open_window(host, v, w, laid, origin, gui);
            }
        }
        None => {
            let saved = load_saved(host);
            for w in (0..WINDOWS).filter(|w| saved[*w].is_some_and(|(_, pinned)| pinned)) {
                open_window(host, v, w, laid, origin, gui);
            }
        }
    }
    v.act(op::REJECTS, i32::from(crate::settings::client_bool(host, QIO_REJECTS, false)), 0);
}

/// `recreateViewer`: the server opens the screen again, at its new size.
fn lay_out_anew(host: &dyn ClientHost, v: &mut View, laid: [usize; 2]) {
    save(host, v, laid, &v.open);
    v.kept = Some(Kept { text: v.menu.map(crate::text_input::typed).unwrap_or_default(), open: v.open.clone(), row: v.row });
    v.act(op::REOPEN, 0, 0);
}

/// `menu_screen_draw`: everything but the windows and the open dropdown, which are drawn over the
/// slots' items ([`render`]).
pub fn menu_draw(host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
    let Some(menu) = ids(Some(event.menu)) else { return };
    refresh(host);
    let laid = load(&LAID);
    let origin @ [ox, oy] = event.origin;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let draw = &mut *event.draw;
    let gui = draw.size();
    let shift = shift_down(host);
    with(|v| {
        if v.opening || v.menu != Some(menu) {
            opened(host, v, menu, laid, origin, gui);
        }
        if v.kept.is_none() && laid[1] > rows_max(gui[1] as usize) {
            // The game window shrank (`repositionElements`).
            host.set_setting(crate::MOD_ID, QIO_SLOTS_TALL, &rows_max(gui[1] as usize).to_string());
            WANTED[1].store(rows_max(gui[1] as usize), Ordering::Relaxed);
            lay_out_anew(host, v, laid);
        }
        let query = crate::text_input::typed(menu);
        if query != v.query {
            v.search = qio::parse_search(&query);
            v.query = query;
            v.listed.clear();
            v.stale = true;
        }
        // What came while Shift was held is sorted in once it is let go.
        if v.stale {
            list(host, v, shift);
            v.stale = shift;
        }
        v.row = v.row.min(v.last_row(laid));
        let cursor = host.cursor();
        let mouse = [cursor[0] - ox, cursor[1] - oy];
        let covered = v.window_at(laid, mouse).is_some() || v.dropdown && dropdown_at(laid, mouse).is_some();
        v.hover = cell_at(laid, mouse).filter(|_| !covered).and_then(|cell| v.row_in(laid, cell));
        let selected = v.open.last().map_or(-1, |w| *w as i32);
        if v.sent_select != Some(selected) {
            v.sent_select = Some(selected);
            v.act(op::SELECT, selected, 0);
        }
        let inventory_at = inventory(laid);
        crate::gui::background(draw, origin, size(laid), &[], |_| crate::gui::SlotKind::Normal, inventory_at);
        let width = size(laid)[0];
        let title = tr(host, if menu == qio::DASHBOARD { "block.mekanism.qio_dashboard" } else { "item.mekanism.portable_qio_dashboard" }, &[]);
        crate::gui::title(draw, origin, &title, [0.0, width], 5.0);
        // The frequency.
        let r = at([7.0, 15.0, width - 16.0, 12.0]);
        crate::mb_screen::inner_screen(draw, r, &[], 1.0);
        let line = match v.info.as_ref().filter(|i| i.linked) {
            Some(i) => tr(host, "frequency.mekanism.format", &[&i.name]),
            None => tr(host, "frequency.mekanism.none", &[]),
        };
        crate::gui::scroll_text(draw, &line, [r[0] + 3.0, r[1] + 2.0], r[2] - 6.0, SCREEN_TEXT, 1.0);
        // The search.
        right_text(draw, &tr(host, "qio.mekanism.list_search", &[]), [ox + 4.0, oy + 31.0], 46.0, 3.0);
        let field = at(search_field(laid));
        crate::gui::holder(draw, [field[0] - 1.0, field[1] - 1.0, field[2] + 2.0, field[3] + 2.0]);
        let (text, focused) = crate::text_input::shown(menu);
        crate::text_input::draw_text(draw, &text, focused, field, [2.0, 1.0], 1.0, 0xFF_FF_FF_FF);
        // The list.
        for cell in 0..laid[0] * laid[1] {
            let [x, y] = cell_place(laid, cell);
            crate::gui::slot_frame(draw, [ox + x - 1.0, oy + y - 1.0], crate::gui::SlotKind::Normal);
            let Some((id, _)) = v.row_in(laid, cell) else { continue };
            let Some(entry) = v.entries.get(&id) else { continue };
            draw.item_stack(&entry.stack, [ox + x, oy + y], 16.0);
            draw_count(draw, entry.count, [ox + x, oy + y]);
            if v.hover == Some((id, cell)) {
                draw.fill([ox + x, oy + y, 16.0, 16.0], HOVERED);
            }
        }
        draw_bar(draw, at(bar_rect(laid)), v.row, v.last_row(laid));
        // Under it.
        crate::gui::inventory_label(draw, origin, &tr(host, "container.inventory", &[]), [inventory_at[0], size(laid)[1] - 93.0]);
        let sort = sort_rect(laid);
        right_text(draw, &tr(host, "qio.mekanism.list_sort", &[]), [ox + sort[0] - 60.0, oy + size(laid)[1] - 93.0], 65.0, 6.0);
        draw_dropdown(host, draw, origin, laid, None);
        let r = at(direction_rect(laid));
        crate::mb_screen::inner_screen(draw, r, &[], 1.0);
        let arrow = if sorting(host).1 { "mekanism:button/arrow_down" } else { "mekanism:button/arrow_up" };
        crate::gui::whole(draw, arrow, [r[0] + 3.0, r[1] + 3.0, 6.0, 6.0], None);
        draw_tabs(host, draw, origin, v, laid);
        v.origin = origin;
        v.drawn = true;
    });
}

fn draw_bar(draw: &mut dyn DrawContext, r: [f32; 4], row: usize, last: usize) {
    crate::gui::holder(draw, r);
    let part = if last == 0 { 0.0 } else { row.min(last) as f32 / last as f32 };
    let handle = [r[0] + 1.0, r[1] + 1.0 + ((r[3] - 2.0 - HANDLE[1]) * part).floor(), HANDLE[0], HANDLE[1]];
    if !crate::gui::whole(draw, if last == 0 { "container/creative_inventory/scroller_disabled" } else { "container/creative_inventory/scroller" }, handle, None) {
        draw.fill(handle, 0xFF_8B_8B_8B);
    }
}

/// `text` in `room` from `at`, its end `pad` before the room's.
fn right_text(draw: &mut dyn DrawContext, text: &str, at: [f32; 2], room: f32, pad: f32) {
    let w = draw.text_width(text).min(room - 2.0 * pad);
    crate::gui::scroll_text(draw, text, [at[0] + room - pad - w, at[1]], room - 2.0 * pad, crate::gui::TEXT, 1.0);
}

/// `GuiSlotScroll`: at the item's lower right corner, 0.6 as large as text, 0.5 when that is as
/// wide as the item.
fn draw_count(draw: &mut dyn DrawContext, count: u64, [x, y]: [f32; 2]) {
    let Some(text) = count_text(count) else { return };
    let width = draw.text_width(&text);
    let scale = if width * 0.6 >= 16.0 { 0.5 } else { 0.6 };
    let left = x + (16.0 - width * scale).max(0.0);
    draw.text_scaled(&text, [left, y + 9.0 + 4.5 * (1.0 - scale)], if count == 0 { 0xFF_FF_FF_55 } else { 0xFF_FF_FF_FF }, true, scale);
}

/// An item as a slot shows it.
fn draw_stack(draw: &mut dyn DrawContext, stack: &ItemStack, [x, y]: [f32; 2]) {
    draw.item_stack(stack, [x, y], 16.0);
    if stack.count() > 1 {
        let text = stack.count().to_string();
        let w = draw.text_width(&text);
        draw.text(&text, [x + 17.0 - w, y + 9.0], 0xFF_FF_FF_FF, true);
    }
}

/// `GuiDropdown`, closed or, over the items, open with the mouse at `open`.
fn draw_dropdown(host: &dyn ClientHost, draw: &mut dyn DrawContext, [ox, oy]: [f32; 2], laid: [usize; 2], open: Option<[f32; 2]>) {
    let [x, y, w, h] = sort_rect(laid);
    let tall = if open.is_some() { h + 10.0 * SORTS.len() as f32 + 1.0 } else { h };
    crate::mb_screen::inner_screen(draw, [ox + x, oy + y, w, tall], &[], 1.0);
    let name = |draw: &mut dyn DrawContext, i: usize, dy: f32| {
        crate::gui::scroll_text(draw, &tr(host, SORTS[i].0, &[]), [ox + x + 3.0, oy + y + dy + 0.9], w - 6.0, SCREEN_TEXT, 0.8);
    };
    name(draw, sorting(host).0, 2.0);
    let Some(mouse) = open else { return };
    for i in 0..SORTS.len() {
        name(draw, i, h + 1.0 + 10.0 * i as f32);
    }
    if let Some(i) = dropdown_at(laid, mouse).flatten() {
        let r = sort_option(laid, i);
        outline(draw, [ox + r[0], oy + r[1], r[2], r[3]], SCREEN_TEXT);
    }
}

fn outline(draw: &mut dyn DrawContext, [x, y, w, h]: [f32; 4], color: u32) {
    for r in [[x, y, w, 1.0], [x, y + h - 1.0, w, 1.0], [x, y + 1.0, 1.0, h - 2.0], [x + w - 1.0, y + 1.0, 1.0, h - 2.0]] {
        draw.fill(r, color);
    }
}

/// Whether `at` is in the open dropdown, and the option there.
fn dropdown_at(laid: [usize; 2], at: [f32; 2]) -> Option<Option<usize>> {
    let [x, y, w, h] = sort_rect(laid);
    inside(at, [x, y, w, h + 10.0 * SORTS.len() as f32 + 1.0]).then(|| (at[1] >= y + 11.0).then(|| (((at[1] - y - 11.0) / 10.0) as usize).min(SORTS.len() - 1)))
}

fn draw_tabs(host: &dyn ClientHost, draw: &mut dyn DrawContext, origin @ [ox, oy]: [f32; 2], v: &View, laid: [usize; 2]) {
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let on = |key, default| crate::settings::client_bool(host, key, default);
    let mut tab = |r, left, overlay: &str| crate::gui::side_tab(draw, at(r), left, crate::gui::tab_color::PLAIN, overlay);
    let into_window = v.info.as_ref().is_some_and(|i| i.into_window);
    tab(TARGET_TAB, true, if into_window { "mekanism:button/crafting_in" } else { "mekanism:button/crafting_out" });
    tab(rejects_tab(laid), true, if on(QIO_REJECTS, false) { "mekanism:button/recipe_viewer_frequency" } else { "mekanism:button/recipe_viewer_inventory" });
    tab(focus_tab(laid), false, if on(QIO_AUTO_FOCUS, true) { "mekanism:button/searchbar_autofocus_on" } else { "mekanism:button/searchbar_autofocus_off" });
    tab(CRAFTING_TAB, true, "mekanism:button/crafting");
    if v.open.len() == WINDOWS {
        crate::gui::image_button(draw, crate::gui::tab_button(at(CRAFTING_TAB), true), "mekanism:button/crafting", false);
    }
    crate::qio_select::draw_tab(draw, origin);
    let r = at(resize_tab(laid));
    crate::gui::side_holder(draw, r, true, crate::gui::tab_color::PLAIN);
    let label = tr(host, "gui.mekanism.height", &[]);
    let w = (draw.text_width(&label) * 0.6).min(r[2] - 8.0);
    crate::gui::scroll_text(draw, &label, [r[0] + (r[2] - w) / 2.0, r[1] + 17.8], r[2] - 8.0, crate::gui::TEXT, 0.6);
    let most = rows_max(GUI_HEIGHT.load(Ordering::Relaxed));
    for ((r, active), icon) in resize_buttons(laid).into_iter().zip([laid[1] < most, laid[1] > ROWS[0]]).zip(["mekanism:button/plus", "mekanism:button/minus"]) {
        crate::gui::image_button(draw, at(r), icon, active);
    }
}

/// `screen_render_foreground`: over the slots' items, the open dropdown and the windows, the one
/// with the focus last and the others dimmed.
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderForegroundEvent<'_>) {
    with(|v| {
        if !std::mem::take(&mut v.drawn) || ids(event.screen.menu).is_none() {
            return;
        }
        let laid = load(&LAID);
        let origin @ [ox, oy] = [event.screen.rect[0], event.screen.rect[1]];
        let mouse = [event.screen.mouse[0] - ox, event.screen.mouse[1] - oy];
        let draw = &mut *event.draw;
        crate::windows::gui(draw.size());
        if v.dropdown {
            draw_dropdown(host, draw, origin, laid, Some(mouse));
        }
        let menu = host.local_player().and_then(|p| p.container_menu(host));
        let over = v.window_at(laid, mouse);
        // A drag shows what each slot will hold (`extractSlot`).
        let carried = menu.and_then(|m| m.carried(host)).flatten();
        let dragged = v.drag.as_ref().filter(|d| d.slots.len() > 1).zip(carried).map(|(d, c)| (d.slots.clone(), shares(host, menu, d, &c), c));
        let share = |slot: usize| {
            let (slots, counts, stack) = dragged.as_ref()?;
            Some(stack.with_count(counts[slots.iter().position(|s| *s == slot)?]))
        };
        for (i, [x, y]) in inventory_places(laid).into_iter().enumerate() {
            if let Some(stack) = share(SLOTS + i) {
                draw.fill([ox + x, oy + y, 16.0, 16.0], HOVERED);
                draw_stack(draw, &stack, [ox + x, oy + y]);
            }
        }
        for (n, w) in v.open.iter().enumerate() {
            let own = window_rect(laid, *w);
            let [x, y, width, height] = [ox + own[0], oy + own[1], own[2], own[3]];
            let at = |r| add([x, y, 0.0, 0.0], r);
            crate::gui::shadow(draw, [x, y, width, height]);
            crate::gui::window(draw, [x, y, width, height]);
            crate::gui::image_button(draw, at(CLOSE), "mekanism:button/close", true);
            crate::gui::image_button(draw, at(PIN), if v.pinned[*w] { "mekanism:button/pinned" } else { "mekanism:button/unpinned" }, true);
            let title = tr(host, "gui.mekanism.crafting.window", &[&(w + 1).to_string()]);
            crate::gui::title(draw, [x, y], &title, [30.0, width], 6.0);
            for i in 0..PER_WINDOW {
                let [sx, sy] = window_slot(i);
                let to = [x + sx, y + sy];
                crate::gui::slot_frame(draw, [to[0] - 1.0, to[1] - 1.0], crate::gui::SlotKind::Normal);
                let slot = w * PER_WINDOW + i;
                if let Some(stack) = share(slot) {
                    draw.fill([to[0], to[1], 16.0, 16.0], HOVERED);
                    draw_stack(draw, &stack, to);
                } else if let Some(stack) = menu.and_then(|m| m.slot(host, slot)).flatten() {
                    draw_stack(draw, &stack, to);
                }
                if over == Some(*w) && inside([mouse[0] - own[0], mouse[1] - own[1]], box_of([sx, sy])) {
                    draw.fill([to[0], to[1], 16.0, 16.0], HOVERED);
                }
            }
            crate::gui::whole(draw, "mekanism:arrow/right", [x + ARROW[0], y + ARROW[1], 22.0, 15.0], None);
            crate::gui::image_button(draw, at(CLEAR), "mekanism:button/clear_sides", true);
            if n + 1 < v.open.len() {
                crate::gui::blur(draw, [x, y, width, height]);
            }
        }
    });
}

/// `menu_screen_tooltip`.
pub fn tooltip(host: &dyn ClientHost, at: [f32; 2], lines: &mut Vec<String>) {
    let laid = load(&LAID);
    let on = |key, default| crate::settings::client_bool(host, key, default);
    with(|v| {
        if let Some(w) = v.window_at(laid, at) {
            let own = window_rect(laid, w);
            if inside(at, add(own, PIN)) {
                lines.push(tr(host, if v.pinned[w] { "gui.mekanism.unpin" } else { "gui.mekanism.pin" }, &[]));
            } else if inside(at, add(own, CLEAR)) {
                lines.push(tr(host, "gui.mekanism.crafting.window.clear", &[]));
            }
            return;
        }
        if v.dropdown && let Some(option) = dropdown_at(laid, at) {
            lines.extend(option.map(|i| tr(host, SORTS[i].1, &[])));
            return;
        }
        if inside(at, [7.0, 15.0, size(laid)[0] - 16.0, 12.0])
            && let Some(i) = v.info.as_ref().filter(|i| i.linked)
        {
            let items: u64 = v.entries.values().map(|e| e.count).sum();
            let types = v.entries.values().filter(|e| e.count > 0).count() as u64;
            lines.push(tr(host, "qio.mekanism.items_detail", &[&qio::grouped(items), &qio::grouped(i.capacity.max(0) as u64)]));
            lines.push(tr(host, "qio.mekanism.types_detail", &[&qio::grouped(types), &qio::grouped(i.types.max(0) as u64)]));
        }
        let key = if inside(at, direction_rect(laid)) {
            if sorting(host).1 { "qio.mekanism.sort_descending_desc" } else { "qio.mekanism.sort_ascending_desc" }
        } else if inside(at, TARGET_TAB) {
            // These say what the button will do.
            if v.info.as_ref().is_some_and(|i| i.into_window) { "qio.mekanism.transfer.to_frequency" } else { "qio.mekanism.transfer.to_window" }
        } else if inside(at, rejects_tab(laid)) {
            if on(QIO_REJECTS, false) { "qio.mekanism.recipe_viewer.to_frequency" } else { "qio.mekanism.recipe_viewer.to_inventory" }
        } else if inside(at, focus_tab(laid)) {
            if on(QIO_AUTO_FOCUS, true) { "qio.mekanism.search.focus.manual" } else { "qio.mekanism.search.focus.auto" }
        } else if inside(at, CRAFTING_TAB) {
            lines.push(tr(host, "gui.mekanism.crafting.tab", &[&v.open.len().to_string(), &WINDOWS.to_string()]));
            return;
        } else if inside(at, resize_tab(laid)) && v.compensate.is_some_and(|t| Instant::now() < t) && laid[1] >= rows_max(GUI_HEIGHT.load(Ordering::Relaxed)) {
            "qio.mekanism.compensate_tooltip"
        } else {
            crate::qio_select::tab_tooltip(host, at, lines);
            return;
        };
        lines.push(tr(host, key, &[]));
    });
}

/// What each slot of a drag holds after it.
fn shares(host: &dyn ClientHost, menu: Option<mod_api::MenuRef>, drag: &Drag, carried: &ItemStack) -> Vec<u32> {
    let max = host.max_stack_size(carried.item()).unwrap_or(64);
    let held: Vec<(u32, u32)> = drag.slots.iter().map(|s| (menu.and_then(|m| m.slot(host, *s)).flatten().map_or(0, |h| h.count()), max)).collect();
    crate::portable_qio::drag_counts(carried.count(), drag.button == 1, &held).0
}

/// `screen_render_post`: the tooltip of the item under the mouse in the list or a window.
pub fn render_tooltip(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderPostEvent<'_>) {
    if ids(event.screen.menu).is_none() {
        return;
    }
    let laid = load(&LAID);
    let at = [event.screen.mouse[0] - event.screen.rect[0], event.screen.mouse[1] - event.screen.rect[1]];
    let menu = host.local_player().and_then(|p| p.container_menu(host));
    if menu.and_then(|m| m.carried(host)).flatten().is_some() {
        return;
    }
    let Some((stack, count)) = with(|v| {
        if let Some(e) = v.hover.and_then(|(id, _)| v.entries.get(&id)) {
            return Some((e.stack.clone(), e.count));
        }
        let slot = v.slot_at(laid, at).filter(|s| *s < SLOTS)?;
        Some((menu?.slot(host, slot).flatten()?, 0))
    }) else {
        return;
    };
    let elements = mod_api::ItemResource::of(&stack).tooltip(host, host.gui_options().advanced_item_tooltips, false).unwrap_or_default();
    let mut lines: Vec<Text> = elements
        .into_iter()
        .filter_map(|e| match e {
            mod_api::TooltipElement::Text(text, _) => Some(text),
            _ => None,
        })
        .collect();
    // The exact count when the list shortens it (`QIO_STORED_COUNT`).
    if count >= 10_000 {
        lines.push(crate::mek_build::colored(Text::literal(tr(host, "qio.mekanism.stored_count", &[&qio::grouped(count)])), "#AAAAAA"));
    }
    let _ = event.draw.gui_tooltip(&lines, event.screen.mouse);
}

/// `render_tooltip_pre`: whether the game's own tooltip is for a slot under a window.
pub fn covers_tooltip(host: &dyn ClientHost) -> bool {
    if host.local_player().and_then(|p| p.container_menu(host)).and_then(|m| m.kind(host)).flatten().is_none_or(|k| ids(Some(&k)).is_none()) {
        return false;
    }
    let [x, y] = host.cursor();
    with(|v| v.window_at(load(&LAID), [x - v.origin[0], y - v.origin[1]]).is_some())
}

/// `getExclusionAreas`: the tabs and windows, which recipe viewers keep clear of.
pub fn exclusion(event: &mut mod_api::ScreenExclusionAreasEvent<'_>) {
    if ids(event.screen.menu).is_none() {
        return;
    }
    let laid = load(&LAID);
    let at = |r: [f32; 4]| [event.screen.rect[0] + r[0], event.screen.rect[1] + r[1], r[2], r[3]];
    with(|v| {
        let tabs = [crate::qio_select::TAB, CRAFTING_TAB, TARGET_TAB, resize_tab(laid), rejects_tab(laid), focus_tab(laid)];
        event.areas.extend(tabs.into_iter().chain(v.open.iter().map(|w| window_rect(laid, *w))).map(at));
    });
}

// ------------------------------------------------------------------ input

fn shift_down(host: &dyn ClientHost) -> bool {
    host.modifiers().bits & 1 != 0
}

fn click_sound(host: &dyn ClientHost) {
    let _ = host.play_local_sound(&mod_api::SoundPlay::ui("minecraft:ui.button.click").with_volume(0.25), 0);
}

/// `screen_mouse_button_pressed_pre`: everything on the screen but the slots.
pub fn clicked(host: &dyn ClientHost, event: &mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    let Some(menu) = ids(event.screen.menu) else { return Flow::Continue };
    let laid = load(&LAID);
    let origin = [event.screen.rect[0], event.screen.rect[1]];
    let at = [event.screen.mouse[0] - origin[0], event.screen.mouse[1] - origin[1]];
    let (left, shift) = (event.button == 0, event.modifiers & 1 != 0);
    with(|v| {
        let slot = v.slot_at(laid, at);
        let mine = !v.open.is_empty() && !(v.dropdown && dropdown_at(laid, at).is_some());
        if let Some(slot) = slot.filter(|_| mine)
            && v.press_slot(host, slot, event.button, shift)
        {
            crate::text_input::set_focus(menu, false);
            return Flow::Cancel;
        }
        if let Some(w) = v.window_at(laid, at) {
            v.focus(w);
            let own = window_rect(laid, w);
            let part = [at[0] - own[0], at[1] - own[1]];
            if !left {
                return Flow::Cancel;
            }
            if inside(part, CLOSE) {
                click_sound(host);
                close_window(host, v, w, laid);
            } else if inside(part, PIN) {
                click_sound(host);
                v.pinned[w] = !v.pinned[w];
            } else if inside(part, CLEAR) {
                click_sound(host);
                v.act(op::CLEAR, w as i32, i32::from(shift));
            } else {
                crate::windows::press(KEYS[w], own, origin, at);
            }
            return Flow::Cancel;
        }
        if v.dropdown {
            v.dropdown = false;
            if let Some(option) = dropdown_at(laid, at).filter(|_| left) {
                crate::gui::beep(host, true);
                if let Some(i) = option {
                    host.set_setting(crate::MOD_ID, QIO_SORT, &i.to_string());
                    v.stale = true;
                }
                return Flow::Cancel;
            }
        }
        if (0..=2).contains(&event.button) && inside(at, list_rect(laid)) {
            let row = cell_at(laid, at).and_then(|c| v.row_in(laid, c)).filter(|(id, _)| v.entries.get(id).is_some_and(|e| e.count > 0));
            let id = row.map_or(-1, |(id, _)| id);
            if !shift {
                v.act(op::LIST, id, event.button);
            } else if id >= 0 {
                v.act(op::SHIFT_TAKE, id, 0);
            }
            crate::text_input::set_focus(menu, false);
            return Flow::Cancel;
        }
        if inside(at, search_field(laid)) {
            if event.button == 1 {
                crate::text_input::set_text(menu, "");
            }
            crate::text_input::set_focus(menu, true);
            return Flow::Cancel;
        }
        if !left || !pressed(host, v, laid, origin, at, shift) {
            return Flow::Continue;
        }
        crate::text_input::set_focus(menu, false);
        Flow::Cancel
    })
}

/// A left click on a tab or control; false for one on nothing here.
fn pressed(host: &dyn ClientHost, v: &mut View, laid: [usize; 2], origin: [f32; 2], at: [f32; 2], shift: bool) -> bool {
    if inside(at, bar_rect(laid)) {
        v.bar_held = true;
        let r = bar_rect(laid);
        v.row = row_at(at[1] - r[1], r[3], v.last_row(laid));
        return true;
    }
    if inside(at, sort_rect(laid)) {
        v.dropdown = true;
        crate::gui::beep(host, true);
        return true;
    }
    if inside(at, direction_rect(laid)) {
        crate::settings::toggle_client(host, QIO_DESCENDING, false);
        v.stale = true;
        crate::gui::beep(host, true);
        return true;
    }
    if inside(at, resize_tab(laid)) {
        let most = rows_max(GUI_HEIGHT.load(Ordering::Relaxed));
        if let Some(i) = resize_buttons(laid).iter().position(|r| inside(at, *r)) {
            let next = resized(laid[1], most, i == 0, shift);
            if next != laid[1] {
                click_sound(host);
                host.set_setting(crate::MOD_ID, QIO_SLOTS_TALL, &next.to_string());
                WANTED[1].store(next, Ordering::Relaxed);
                lay_out_anew(host, v, laid);
            } else if i == 0 {
                v.compensate = Some(Instant::now() + Duration::from_secs(5));
            }
        }
        return true;
    }
    if inside(at, CRAFTING_TAB) {
        // The first window that isn't open (`getNextWindowData`).
        if let Some(w) = (0..WINDOWS).find(|w| !v.open.contains(w)) {
            click_sound(host);
            let gui = [host.window_size(), host.gui_scale().map(|s| [s.max(1); 2])];
            let gui = if let [Some([w, h]), Some([s, _])] = gui { [w.div_ceil(s) as f32, h.div_ceil(s) as f32] } else { [f32::MAX; 2] };
            open_window(host, v, w, laid, origin, gui);
        }
        return true;
    }
    if inside(at, TARGET_TAB) {
        v.act(op::TARGET, 0, 0);
    } else if inside(at, rejects_tab(laid)) {
        let on = crate::settings::toggle_client(host, QIO_REJECTS, false);
        v.act(op::REJECTS, i32::from(on), 0);
    } else if inside(at, focus_tab(laid)) {
        crate::settings::toggle_client(host, QIO_AUTO_FOCUS, true);
    } else if inside(at, crate::qio_select::TAB) {
        v.act(op::FREQUENCY, 0, 0);
    } else {
        return false;
    }
    click_sound(host);
    true
}

pub fn dragged(host: &dyn ClientHost, event: &mod_api::ScreenMouseDraggedPreEvent<'_>) -> Flow {
    if ids(event.screen.menu).is_none() {
        return Flow::Continue;
    }
    let laid = load(&LAID);
    with(|v| {
        let at = [event.screen.mouse[0] - event.screen.rect[0], event.screen.mouse[1] - event.screen.rect[1]];
        let slot = v.slot_at(laid, at);
        if let Some(drag) = &mut v.drag {
            if let (Some(slot), Some(menu)) = (slot, host.local_player().and_then(|p| p.container_menu(host))) {
                drag.add(host, menu, slot);
            }
            return Flow::Cancel;
        }
        if !v.bar_held {
            return Flow::Continue;
        }
        let r = bar_rect(laid);
        v.row = row_at(event.screen.mouse[1] - event.screen.rect[1] - r[1], r[3], v.last_row(laid));
        Flow::Cancel
    })
}

/// `mouseReleased`: a drag over several slots is shared out, over one or none it is a click.
pub fn released(host: &dyn ClientHost, event: &mod_api::ScreenMouseButtonReleasedPreEvent<'_>) {
    let laid = load(&LAID);
    let at = [event.screen.mouse[0] - event.screen.rect[0], event.screen.mouse[1] - event.screen.rect[1]];
    with(|v| {
        v.bar_held = false;
        let Some(drag) = v.drag.take() else { return };
        let slot = v.slot_at(laid, at);
        let output = |s: usize| s < SLOTS && s % PER_WINDOW == INPUTS;
        if let Some(slot) = slot.filter(|s| drag.double && !output(*s)) {
            v.clicks.push(MenuClick::PickupAll { slot });
            return;
        }
        if drag.slots.len() > 1 {
            v.clicks.push(MenuClick::Drag { kind: if drag.button == 1 { DragKind::One } else { DragKind::Split }, slots: drag.slots });
        } else if let Some(slot) = drag.slots.first().copied().or(slot) {
            v.clicks.push(MenuClick::Pickup { slot: Some(slot), button: button_of(drag.button) });
        } else if !inside(at, [0.0, 0.0, size(laid)[0], size(laid)[1]]) && v.window_at(laid, at).is_none() {
            v.clicks.push(MenuClick::Pickup { slot: None, button: button_of(drag.button) });
        }
        let _ = host;
    });
}

fn button_of(button: i32) -> MouseButton {
    if button == 1 { MouseButton::Right } else { MouseButton::Left }
}

impl View {
    /// `AbstractContainerScreen.mouseClicked` on menu slot `slot` while a window is open; false
    /// leaves it to the game, which knows the player's own slots.
    fn press_slot(&mut self, host: &dyn ClientHost, slot: usize, button: i32, shift: bool) -> bool {
        let Some(menu) = host.local_player().and_then(|p| p.container_menu(host)) else { return false };
        let held = menu.slot(host, slot).flatten();
        let carried = menu.carried(host).flatten();
        let now = Instant::now();
        let double = self.last.as_ref().is_some_and(|(s, at, b, _)| *s == slot && *b == button && now - *at < Duration::from_millis(250));
        let before = self.last.take().and_then(|l| l.3);
        self.last = Some((slot, now, button, if double { before.clone() } else { held.clone() }));
        if slot < SLOTS {
            self.focus(slot / PER_WINDOW);
        }
        if carried.is_some() && (0..=1).contains(&button) {
            // Spread over the slots it is dragged across; with Shift not at all.
            let mut drag = Drag { button, slots: Vec::new(), double: double && button == 0 };
            if !shift {
                drag.add(host, menu, slot);
            }
            self.drag = Some(drag);
            return true;
        }
        if slot >= SLOTS {
            return false;
        }
        match button {
            // The second click with Shift moves every slot of that item.
            0 if shift && double && let Some(item) = before => {
                let same = (0..SLOTS + 36).filter(|s| *s >= SLOTS || s % PER_WINDOW != INPUTS).filter(|s| menu.slot(host, *s).flatten().is_some_and(|h| h.stacks_with(&item)));
                self.clicks.extend(same.filter(|s| (*s < SLOTS) == (slot < SLOTS)).map(|slot| MenuClick::QuickMove { slot }));
            }
            0 | 1 if shift => self.clicks.push(MenuClick::QuickMove { slot }),
            0 | 1 => self.clicks.push(MenuClick::Pickup { slot: Some(slot), button: button_of(button) }),
            2 => self.clicks.push(MenuClick::Clone { slot }),
            _ => {}
        }
        true
    }
}

impl Drag {
    /// Adds `slot` when the held stack goes there: no output, empty or the same item, and one
    /// item left for it.
    fn add(&mut self, host: &dyn ClientHost, menu: mod_api::MenuRef, slot: usize) {
        let Some(carried) = menu.carried(host).flatten() else { return };
        if self.slots.contains(&slot) || slot < SLOTS && slot % PER_WINDOW == INPUTS || self.slots.len() >= carried.count() as usize {
            return;
        }
        if menu.slot(host, slot).flatten().is_none_or(|h| h.stacks_with(&carried)) {
            self.slots.push(slot);
        }
    }
}

/// The wheel over the list or its bar: a row a notch.
pub fn scrolled(event: &mod_api::ScreenMouseScrolledPreEvent<'_>) -> Flow {
    if ids(event.screen.menu).is_none() {
        return Flow::Continue;
    }
    let laid = load(&LAID);
    let at = [event.screen.mouse[0] - event.screen.rect[0], event.screen.mouse[1] - event.screen.rect[1]];
    let [x, y, w, h] = list_rect(laid);
    with(|v| {
        if v.window_at(laid, at).is_some() {
            return Flow::Cancel;
        }
        if !inside(at, [x, y, w + 4.0 + BAR_W, h]) || event.scroll[1] == 0.0 {
            return Flow::Continue;
        }
        v.row = if event.scroll[1] > 0.0 { v.row.saturating_sub(1) } else { (v.row + 1).min(v.last_row(laid)) };
        Flow::Cancel
    })
}

/// Escape closes the window with the focus unless it is pinned (`GuiWindow.keyPressed`); Enter
/// does nothing in the search, which follows the typing.
pub fn key_pressed(host: &dyn ClientHost, event: &mod_api::ScreenKeyPressedPreEvent<'_>) -> Flow {
    let Some(menu) = ids(event.screen.menu) else { return Flow::Continue };
    let laid = load(&LAID);
    match event.key {
        "key.keyboard.escape" => with(|v| {
            let Some(w) = v.open.iter().rev().copied().find(|w| !v.pinned[*w]) else { return Flow::Continue };
            close_window(host, v, w, laid);
            Flow::Cancel
        }),
        "key.keyboard.enter" | "key.keyboard.keypad.enter" if crate::text_input::shown(menu).1 => Flow::Cancel,
        key if !crate::text_input::shown(menu).1 => {
            // Over a window, the keys that act on a slot act on its own.
            let at = [event.screen.mouse[0] - event.screen.rect[0], event.screen.mouse[1] - event.screen.rect[1]];
            with(|v| {
                if v.window_at(laid, at).is_none() {
                    return Flow::Continue;
                }
                let Some(id) = host.all_keybinds().into_iter().find(|b| b.owner.is_empty() && b.key == key && slot_key(&b.id)).map(|b| b.id) else { return Flow::Continue };
                let Some(slot) = v.slot_at(laid, at) else { return Flow::Cancel };
                v.clicks.push(match id.as_str() {
                    "key.drop" => MenuClick::Throw { slot, whole_stack: event.modifiers & 2 != 0 },
                    "key.swapOffhand" => MenuClick::Swap { slot, with: SwapWith::Offhand },
                    _ => MenuClick::Swap { slot, with: SwapWith::Hotbar(id[HOTBAR.len()..].parse::<u8>().unwrap_or(1) - 1) },
                });
                Flow::Cancel
            })
        }
        _ => Flow::Continue,
    }
}

const HOTBAR: &str = "key.hotbar.";

/// Whether the vanilla mapping `id` acts on the slot under the mouse.
fn slot_key(id: &str) -> bool {
    matches!(id, "key.drop" | "key.swapOffhand") || id.strip_prefix(HOTBAR).and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=9).contains(&n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_grows_with_its_list() {
        assert_eq!(size(DEFAULT), [178.0, 211.0]);
        assert_eq!(size([16, 10]), [322.0, 319.0]);
        assert_eq!((inventory(DEFAULT), inventory([16, 4])), ([8.0, 130.0], [80.0, 130.0]));
        // 240 high: four rows and one; 480: 17; 1080: 47; tiny: two.
        assert_eq!([240, 480, 1080, 4000, 100].map(rows_max), [5, 17, 47, 48, 2]);
        for laid in [[8, 2], [16, 48]] {
            let [w, h] = size(laid);
            for p in inventory_places(laid) {
                assert!(p[0] >= 8.0 && p[0] + 16.0 <= w && p[1] + 16.0 <= h, "{p:?}");
            }
            let [x, y, bw, bh] = bar_rect(laid);
            assert!(x + bw <= w && y + bh <= h);
        }
    }

    #[test]
    fn cells_leave_their_borders_out() {
        assert_eq!(cell_at([8, 4], [7.0, 43.0]), None);
        assert_eq!(cell_at([8, 4], [8.0, 44.0]), Some(0));
        assert_eq!(cell_at([8, 4], [7.0 + 18.0 * 7.0 + 5.0, 43.0 + 18.0 * 3.0 + 5.0]), Some(31));
        assert_eq!(cell_at([8, 4], [7.0 + 18.0 * 8.0 + 5.0, 50.0]), None);
        assert_eq!(cell_place([8, 4], 31), [134.0, 98.0]);
    }

    #[test]
    fn counts_shorten_from_ten_thousand() {
        let text = |n| count_text(n).unwrap_or_default();
        assert_eq!([text(0), text(1), text(9_999), text(10_000), text(12_345), text(16_000_000_000)], ["0", "", "9999", "10k", "12.3k", "16G"].map(str::to_owned));
    }

    #[test]
    fn a_window_hides_the_slots_under_the_mouse() {
        let laid = [8, 4];
        let mut v = View::default();
        for key in KEYS {
            crate::windows::forget(key);
        }
        v.open = vec![0, 1];
        let [x, y, ..] = first_place(laid);
        crate::windows::put(KEYS[1], [x + 40.0, y + 30.0]);
        let r = window_rect(laid, 1);
        // Over the upper window's title: a slot of the one below it is out of reach there.
        let [sx, sy] = window_slot(INPUTS);
        let below = window_rect(laid, 0);
        let mouse = [below[0] + sx + 3.0, below[1] + sy + 3.0];
        assert!(inside(mouse, r));
        assert_eq!(v.slot_at(laid, mouse), None, "the title over the lower one's output");
        assert_eq!(v.slot_at(laid, [r[0] + sx, r[1] + sy]), Some(PER_WINDOW + INPUTS));
        let under = inventory_places(laid)[0];
        assert_eq!(v.slot_at(laid, under), Some(SLOTS));
        v.focus(0);
        assert_eq!(v.slot_at(laid, mouse), Some(INPUTS));
    }

    #[test]
    fn places_are_kept_between_games() {
        let saved = [Some(([-20.0, 15.5], true)), None, Some(([3.0, 4.0], false))];
        assert_eq!(read_saved(&write_saved(&saved)), saved);
        assert_eq!(read_saved("nonsense\n1 NaN pinned"), [None; WINDOWS]);
    }

    #[test]
    fn heights_stay_in_range() {
        assert_eq!((resized(4, 5, true, false), resized(5, 5, true, false)), (5, 5));
        assert_eq!((resized(4, 5, false, true), resized(2, 5, false, false), resized(2, 5, true, true)), (2, 2, 5));
    }

    #[test]
    fn the_bar_reaches_both_ends() {
        assert_eq!((row_at(0.0, 90.0, 40), row_at(90.0, 90.0, 40), row_at(45.0, 90.0, 40)), (0, 40, 20));
    }

    #[test]
    fn the_search_takes_letters_of_any_script() {
        assert!("é鉄@#$~|()\"' _-/.:9".chars().all(search_char) && !"\n\\<%".chars().any(search_char));
    }
}
