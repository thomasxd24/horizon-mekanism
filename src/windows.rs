//! Windows over a screen that can be dragged about by their top 18 pixels (`GuiWindow`).
//!
//! A window is known by a key; its place is its first one plus how far it was dragged, kept on
//! the screen. One without a type of its own starts at its first place every time it opens
//! (`WindowType.UNSPECIFIED`: [`forget`] it).

use mod_api::Flow;
use std::cell::RefCell;
use std::collections::HashMap;

/// `GuiWindow.onClick`: the part a window is dragged by.
const GRIP: f32 = 18.0;

struct Drag {
    key: &'static str,
    /// The window's place on the whole GUI and its offset when it was grabbed, and where.
    from: [f32; 4],
    offset: [f32; 2],
    mouse: [f32; 2],
}

#[derive(Default)]
struct State {
    offsets: HashMap<&'static str, [f32; 2]>,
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

/// Where window `key` is now, first placed at `first` (from the screen's corner).
pub fn place(key: &'static str, first: [f32; 4]) -> [f32; 4] {
    let [x, y] = with(|s| s.offsets.get(key).copied().unwrap_or_default());
    [first[0] + x, first[1] + y, first[2], first[3]]
}

/// Keeps `r` (on the whole GUI) on a GUI of `size` (`calculateTarget`).
pub fn on_screen(r: [f32; 4], size: [f32; 2]) -> [f32; 2] {
    std::array::from_fn(|i| r[i].min(size[i] - r[i + 2]).max(0.0))
}

/// Noted at every draw: how large the GUI is.
pub fn gui(size: [f32; 2]) {
    with(|s| s.gui = size);
}

/// A left press at `at` in the window at `now`, both from the screen's corner `origin`: its top
/// starts a drag.
pub fn press(key: &'static str, now: [f32; 4], origin: [f32; 2], at: [f32; 2]) {
    let grip = [now[0], now[1], now[2], GRIP];
    with(|s| {
        s.drag = crate::mb_screen::inside(at, grip).then(|| Drag {
            key,
            from: [origin[0] + now[0], origin[1] + now[1], now[2], now[3]],
            offset: s.offsets.get(key).copied().unwrap_or_default(),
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
        let offset = std::array::from_fn(|i| d.offset[i] + to[i] - d.from[i]);
        s.offsets.insert(d.key, offset);
        Flow::Cancel
    })
}

pub fn released() {
    with(|s| s.drag = None);
}

/// Window `key` opens at its first place again.
pub fn forget(key: &'static str) {
    with(|s| {
        s.offsets.remove(key);
        s.drag.take_if(|d| d.key == key);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_moves_by_its_top_and_stays_on_the_screen() {
        let first = [38.0, 30.0, 200.0, 90.0];
        gui([400.0, 300.0]);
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
