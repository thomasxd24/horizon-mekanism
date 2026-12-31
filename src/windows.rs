//! Windows over a screen that can be dragged about by their top 18 pixels (`GuiWindow`).
//!
//! A window is known by a key; its place is its first one until it is dragged, kept on the
//! screen. One without a type of its own starts at its first place every time it opens
//! (`WindowType.UNSPECIFIED`: [`forget`] it). The others ([`SAVED`]) open where they were left,
//! also after a restart: their places are client settings (`ClientConfig.lastWindowPositions`),
//! written by the client tick after the window was let go.

use mod_api::{ClientHost, Flow, Registrar, SettingSpec};
use std::cell::RefCell;
use std::collections::HashMap;

/// `GuiWindow.onClick`: the part a window is dragged by.
const GRIP: f32 = 18.0;
/// Where every window's close button is, or a filter window's larger back button.
const CORNER_BUTTON: [f32; 4] = [6.0, 6.0, 11.0, 11.0];

/// The delete dialog of the frequency screens (`GuiConfirmationDialog`), centred on its screen.
const CONFIRMATION: &str = "frequency_delete";
/// The windows whose places are saved, with their `WindowType.saveName` and its title.
const SAVED: [(&str, &str, &str); 5] = [
    ("color", "color", "Color"),
    (CONFIRMATION, "confirmation", "Confirmation"),
    ("mekasuit_helmet", "mekasuit_helmet", "Mekasuit Helmet"),
    ("rename", "rename", "Rename"),
    ("skin_select", "skin_select", "Skin Select"),
];
/// A coordinate's setting while its window has no place yet (Mekanism: `Integer.MAX_VALUE`), one
/// past the largest place.
const UNSET: f64 = 4096.0;

struct Drag {
    key: &'static str,
    /// The window's place on the whole GUI when it was grabbed, its screen's corner, and where.
    from: [f32; 4],
    origin: [f32; 2],
    mouse: [f32; 2],
}

#[derive(Default)]
struct State {
    /// Where the windows were left, from their screen's corner (`getRelativeX`).
    places: HashMap<&'static str, [f32; 2]>,
    /// What the settings were last seen to hold, for each of [`SAVED`].
    stored: HashMap<&'static str, Option<[f32; 2]>>,
    drag: Option<Drag>,
    /// The whole GUI's size, from the last draw.
    gui: [f32; 2],
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with_borrow_mut(f)
}

/// Where a window of `size` first opens on a screen of `gui`: in its middle, rounded as Java's
/// integer division does (`GuiWindow.calculateTarget`).
pub const fn centred(gui: [f32; 2], size: [f32; 2]) -> [f32; 4] {
    [((gui[0] - size[0]) / 2.0) as i32 as f32, ((gui[1] - size[1]) / 2.0) as i32 as f32, size[0], size[1]]
}

/// Where window `key` is now, first placed at `first` (from the screen's corner).
pub fn place(key: &'static str, first: [f32; 4]) -> [f32; 4] {
    let [_, _, w, h] = first;
    with(|s| {
        let Some(&[x, y]) = s.places.get(key) else { return first };
        if key != CONFIRMATION || s.drag.is_some() || s.gui == [0.0; 2] {
            return [x, y, w, h];
        }
        // The dialog isn't opened with `reopen`; its screen is centred, which tells its corner.
        let corner: [f32; 2] = std::array::from_fn(|i| ((s.gui[i] - first[i + 2]) / 2.0).floor() - first[i]);
        let to = on_screen([corner[0] + x, corner[1] + y, w, h], s.gui);
        [to[0] - corner[0], to[1] - corner[1], w, h]
    })
}

/// Keeps `r` (on the whole GUI) on a GUI of `size` (`calculateTarget`).
pub fn on_screen(r: [f32; 4], size: [f32; 2]) -> [f32; 2] {
    std::array::from_fn(|i| r[i].min(size[i] - r[i + 2]).max(0.0))
}

/// Noted at every draw: how large the GUI is.
pub fn gui(size: [f32; 2]) {
    with(|s| s.gui = size);
}

/// Window `key` opens on a screen at `origin`: at `first` the first time, else where it was left,
/// moved onto the GUI if it would reach past it (`calculateTarget`).
pub fn reopen(key: &'static str, first: [f32; 4], origin: [f32; 2]) {
    with(|s| {
        let gui = s.gui;
        let Some(at) = s.places.get_mut(key) else {
            s.places.insert(key, [first[0], first[1]]);
            return;
        };
        let to = on_screen([origin[0] + at[0], origin[1] + at[1], first[2], first[3]], gui);
        *at = [to[0] - origin[0], to[1] - origin[1]];
    });
}

/// A left press at `at` in the window at `now`, both from the screen's corner `origin`: its top
/// starts a drag, but not on the close (or back) button there.
pub fn press(key: &'static str, now: [f32; 4], origin: [f32; 2], at: [f32; 2]) {
    let grip = [now[0], now[1], now[2], GRIP];
    let button = [now[0] + CORNER_BUTTON[0], now[1] + CORNER_BUTTON[1], CORNER_BUTTON[2], CORNER_BUTTON[3]];
    with(|s| {
        s.drag = (crate::mb_screen::inside(at, grip) && !crate::mb_screen::inside(at, button)).then(|| Drag {
            key,
            from: [origin[0] + now[0], origin[1] + now[1], now[2], now[3]],
            origin,
            mouse: [origin[0] + at[0], origin[1] + at[1]],
        });
    });
}

/// The mouse moved to `mouse` (on the whole GUI) with its button held.
pub fn dragged(mouse: [f32; 2]) -> Flow {
    with(|s| {
        let Some(d) = &s.drag else { return Flow::Continue };
        let by: [f32; 2] = std::array::from_fn(|i| (mouse[i] - d.mouse[i]).round());
        let to = on_screen([d.from[0] + by[0], d.from[1] + by[1], d.from[2], d.from[3]], s.gui);
        s.places.insert(d.key, std::array::from_fn(|i| to[i] - d.origin[i]));
        Flow::Cancel
    })
}

pub fn released() {
    with(|s| s.drag = None);
}

/// Puts window `key` at `at`, from its screen's corner.
pub fn put(key: &'static str, at: [f32; 2]) {
    with(|s| {
        s.places.insert(key, at);
    });
}

/// Window `key` closed: it opens at its first place again, unless its place is saved.
pub fn forget(key: &'static str) {
    with(|s| {
        if !SAVED.iter().any(|(k, ..)| *k == key) {
            s.places.remove(key);
        }
        s.drag.take_if(|d| d.key == key);
    });
}

/// The settings with the saved window `name`'s x and y.
fn setting_keys(name: &str) -> [String; 2] {
    ["x", "y"].map(|axis| format!("last_window_positions.{name}.{axis}"))
}

/// Brings saved window `key` and its settings, which hold `stored`, together: a place that is new
/// to them (at the start of the game, or set on the settings page) moves the window; else the
/// place to write, once the window was moved and let go.
fn sync(key: &'static str, stored: Option<[f32; 2]>) -> Option<[f32; 2]> {
    with(|s| {
        if s.stored.insert(key, stored) != Some(stored) {
            match stored {
                Some(at) => s.places.insert(key, at),
                None => s.places.remove(key),
            };
            return None;
        }
        let at = s.places.get(key).copied().filter(|at| Some(*at) != stored && s.drag.is_none())?;
        s.stored.insert(key, Some(at));
        Some(at)
    })
}

/// A window's place from its two settings; `None` while either is unset.
fn stored_place(xy: [f64; 2]) -> Option<[f32; 2]> {
    xy.iter().all(|v| *v < UNSET).then(|| xy.map(|v| v as f32))
}

/// Client tick: reads the saved places and writes the changed ones
/// (`SelectedWindowData.getLastPosition`, `updateLastPosition`).
pub fn client_tick(host: &dyn ClientHost) {
    for (key, name, _) in SAVED {
        let [x, y] = setting_keys(name);
        let (Some(at_x), Some(at_y)) = (host.setting_f64(&x), host.setting_f64(&y)) else { continue };
        if let Some(to) = sync(key, stored_place([at_x, at_y])) {
            for (setting, v) in [x, y].iter().zip(to) {
                host.set_setting(crate::MOD_ID, setting, &v.to_string());
            }
        }
    }
}

/// The saved places as settings, under a heading of their own.
pub fn register_settings(r: &mut dyn Registrar) {
    for (_, name, title) in SAVED {
        for (key, axis) in setting_keys(name).into_iter().zip(["X", "Y"]) {
            let spec = SettingSpec::range(key.clone(), format!("{title} window {axis}"), -UNSET, UNSET, 1.0, UNSET)
                .tooltip(format!("The last position the {title} window was in when it was closed. {UNSET} for none."));
            if r.register_setting(spec).is_ok() {
                let _ = r.categorize_setting(&key, "Last window positions");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_window_is_written_once_let_go_and_read_back() {
        let first = [10.0, 10.0, 100.0, 60.0];
        gui([400.0, 300.0]);
        assert_eq!(sync("color", None), None);
        reopen("color", first, [50.0, 50.0]);
        assert_eq!(sync("color", None), Some([10.0, 10.0]));
        press("color", first, [50.0, 50.0], [20.0, 15.0]);
        let _ = dragged([90.0, 85.0]);
        assert_eq!(sync("color", Some([10.0, 10.0])), None, "not while it is held");
        released();
        assert_eq!(sync("color", Some([10.0, 10.0])), Some([30.0, 30.0]));
        assert_eq!(sync("color", Some([30.0, 30.0])), None);
        // The next session.
        with(|s| *s = State::default());
        gui([400.0, 300.0]);
        assert_eq!(sync("color", stored_place([30.0, 30.0])), None);
        reopen("color", first, [50.0, 50.0]);
        assert_eq!(place("color", first), [30.0, 30.0, 100.0, 60.0]);
        // Reset on the settings page.
        assert_eq!(sync("color", stored_place([UNSET, 30.0])), None);
        assert_eq!(place("color", first), first);
    }

    #[test]
    fn a_window_first_opens_in_the_middle() {
        assert_eq!(centred([176.0, 166.0], [198.0, 94.0]), [-11.0, 36.0, 198.0, 94.0]);
        // `GuiRobitSkinSelect` is taller than its screen.
        assert_eq!(centred([176.0, 166.0], [168.0, 190.0]), [4.0, -12.0, 168.0, 190.0]);
        // Java rounds -13 / 2 to -6.
        assert_eq!(centred([155.0, 166.0], [168.0, 90.0])[0], -6.0);
    }

    #[test]
    fn the_confirmation_keeps_its_place_on_the_gui() {
        let first = [40.0, 60.0, 100.0, 60.0];
        gui([400.0, 300.0]);
        // Its screen, 180 wide and high, has its corner at 110, 60.
        assert_eq!(sync(CONFIRMATION, Some([-100.0, 0.0])), None);
        forget(CONFIRMATION);
        assert_eq!(place(CONFIRMATION, first), [-100.0, 0.0, 100.0, 60.0]);
        gui([200.0, 200.0]);
        assert_eq!(place(CONFIRMATION, first), [-10.0, 0.0, 100.0, 60.0]);
    }

    #[test]
    fn the_saved_places_are_valid_settings() {
        for (_, name, _) in SAVED {
            for key in setting_keys(name) {
                assert_eq!(SettingSpec::range(key, "x", -UNSET, UNSET, 1.0, UNSET).check(), Ok(()));
            }
        }
    }

    #[test]
    fn a_window_reopens_where_it_was_left() {
        let (small, large) = ([53.0, 23.0, 158.0, 140.0], [53.0, 23.0, 267.0, 152.0]);
        let origin = [50.0, 20.0];
        gui([400.0, 240.0]);
        // The first time it isn't moved, even off the GUI.
        reopen("off", [300.0, 0.0, 158.0, 140.0], origin);
        assert_eq!(place("off", small)[..2], [300.0, 0.0]);
        reopen("r", small, origin);
        assert_eq!(place("r", small), small);
        press("r", small, origin, [60.0, 25.0]);
        let _ = dragged([210.0, 55.0]);
        released();
        reopen("r", small, origin);
        assert_eq!(place("r", small), [153.0, 33.0, 158.0, 140.0]);
        // A wider one moves back until it fits.
        reopen("r", large, origin);
        assert_eq!(place("r", large), [83.0, 33.0, 267.0, 152.0]);
    }

    #[test]
    fn a_window_moves_by_its_top_and_stays_on_the_screen() {
        gui([400.0, 300.0]);
        press("x", [38.0, 30.0, 200.0, 90.0], [50.0, 20.0], [47.0, 39.0]);
        assert_eq!(dragged([160.0, 90.0]), Flow::Continue, "nor its close button");
        let first = [38.0, 30.0, 200.0, 90.0];
        press("t", place("t", first), [50.0, 20.0], [100.0, 60.0]);
        assert_eq!(dragged([160.0, 90.0]), Flow::Continue, "its body doesn't");
        press("t", place("t", first), [50.0, 20.0], [100.0, 40.0]);
        assert_eq!(dragged([160.4, 70.0]), Flow::Cancel);
        assert_eq!(place("t", first), [48.0, 40.0, 200.0, 90.0]);
        let _ = dragged([9000.0, -50.0]);
        assert_eq!(place("t", first), [150.0, -20.0, 200.0, 90.0]);
        released();
        assert_eq!(dragged([0.0, 0.0]), Flow::Continue);
        forget("t");
        assert_eq!(place("t", first), first);
    }
}
