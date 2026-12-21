//! Mekanism's GUI look, drawn from its own sprites (`assets/mekanism/textures/gui/sprites/`):
//! the nine-sliced panel, coloured slots, the vertical power bar, gauges and progress bars, as
//! its Java widgets draw them (`GuiMekanism`, `GuiSlot`, `GuiVerticalPowerBar`, `GuiGauge`,
//! `GuiProgress`). Screens that use it set `own_background`, so Horizon leaves out its plain
//! panel and slot frames. Without the sprites (a resource pack hiding them), plain fills stand in.

use mod_api::DrawContext;

/// Which of Mekanism's slot sprites a slot gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    Normal,
    Input,
    Output,
    Power,
    Extra,
}

impl SlotKind {
    fn sprite(self) -> &'static str {
        match self {
            SlotKind::Normal => "mekanism:slot/normal",
            SlotKind::Input => "mekanism:slot/input",
            SlotKind::Output => "mekanism:slot/output",
            SlotKind::Power => "mekanism:slot/power",
            SlotKind::Extra => "mekanism:slot/extra",
        }
    }
}

/// Nine-slice rectangles for a `size`-pixel sprite with `border`, stretched over `dst`: the
/// `(src, dst)` pairs (corners kept, edges and middle stretched).
pub fn nine_slice(size: [f32; 2], border: f32, dst: [f32; 4]) -> Vec<([f32; 4], [f32; 4])> {
    let [sw, sh] = size;
    let [x, y, w, h] = dst;
    let b = border.min(w / 2.0).min(h / 2.0);
    let cols = [(0.0, border, x, b), (border, sw - 2.0 * border, x + b, w - 2.0 * b), (sw - border, border, x + w - b, b)];
    let rows = [(0.0, border, y, b), (border, sh - 2.0 * border, y + b, h - 2.0 * b), (sh - border, border, y + h - b, b)];
    let mut out = Vec::with_capacity(9);
    for (sy, sh_, dy, dh) in rows {
        for (sx, sw_, dx, dw) in cols {
            if dw > 0.0 && dh > 0.0 {
                out.push(([sx, sy, sw_, sh_], [dx, dy, dw, dh]));
            }
        }
    }
    out
}

fn sliced(draw: &mut dyn DrawContext, name: &str, size: [f32; 2], border: f32, dst: [f32; 4]) -> bool {
    sliced_tinted(draw, name, size, border, dst, None)
}

fn sliced_tinted(draw: &mut dyn DrawContext, name: &str, size: [f32; 2], border: f32, dst: [f32; 4], tint: Option<u32>) -> bool {
    let mut ok = true;
    for (src, to) in nine_slice(size, border, dst) {
        ok &= draw.sprite(name, src, to, tint);
    }
    ok
}

/// Mekanism's tab colours (`SpecialColors`, from `colormap/gui_objects.png`).
pub mod tab_color {
    pub const PLAIN: u32 = 0xFF_FF_FF_FF;
    pub const REDSTONE: u32 = 0xFF_C9_07_1F;
    pub const SECURITY: u32 = 0xFF_FF_A1_60;
}

/// A side tab (`GuiInsetElement` on a `GuiSideHolder`): the 26-wide holder tinted `tint`, on the
/// screen's left edge (`left`, x = -26) or right edge, with an 18 × 18 button showing `overlay`.
/// `rect` is the holder's, in screen pixels.
pub fn side_tab(draw: &mut dyn DrawContext, rect: [f32; 4], left: bool, tint: u32, overlay: &str) {
    let holder = if left { "mekanism:holder_left" } else { "mekanism:holder_right" };
    if !sliced_tinted(draw, holder, [26.0, 9.0], 4.0, rect, Some(tint)) {
        draw.fill(rect, 0xFF_C6_C6_C6);
    }
    let button = tab_button(rect, left);
    if !sliced(draw, "mekanism:button", [200.0, 20.0], 2.0, button) {
        draw.fill(button, 0xFF_8B_8B_8B);
    }
    draw.sprite(overlay, [0.0, 0.0, 18.0, 18.0], button, None);
}

/// The button inside a side tab's holder (`GuiInsetElement.getButtonX`): 4 in, one pixel
/// further out.
pub fn tab_button(rect: [f32; 4], left: bool) -> [f32; 4] {
    [rect[0] + 4.0 + if left { 1.0 } else { -1.0 }, rect[1] + 4.0, 18.0, 18.0]
}

/// The energy info tab (`GuiEnergyTab`), 26 × 26 at `rect`.
pub fn energy_tab(draw: &mut dyn DrawContext, rect: [f32; 4]) {
    if !draw.sprite("mekanism:tab/energy_info", [0.0, 0.0, 26.0, 26.0], rect, None) {
        draw.fill(rect, 0xFF_59_C1_5F);
    }
}

/// A Mekanism window's panel (`GuiWindow`): the base nine-slice.
pub fn window(draw: &mut dyn DrawContext, rect: [f32; 4]) {
    if !sliced(draw, "mekanism:base", [16.0, 16.0], 4.0, rect) {
        draw.fill(rect, 0xFF_C6_C6_C6);
    }
}

/// A slot frame (`GuiSlot`) whose item is drawn at `at` (its top left).
pub fn slot_frame(draw: &mut dyn DrawContext, at: [f32; 2], kind: SlotKind) {
    let dst = [at[0] - 1.0, at[1] - 1.0, 18.0, 18.0];
    if !draw.sprite(kind.sprite(), [0.0, 0.0, 18.0, 18.0], dst, None) {
        draw.fill(dst, 0xFF_8B_8B_8B);
    }
}

/// A nine-sliced holder for lists (`element_holder`).
pub fn holder(draw: &mut dyn DrawContext, rect: [f32; 4]) {
    if !sliced(draw, "mekanism:element_holder", [16.0, 16.0], 2.0, rect) {
        draw.fill(rect, 0xFF_8B_8B_8B);
    }
}

/// Mekanism's title colour (`titleTextColor`).
pub const TEXT: u32 = 0xFF_40_40_40;

/// Mekanism's panel `w` × `h` at `origin`, with a slot sprite under each visible slot (top
/// left at its item position) and the player inventory's 36 slots from `inventory`.
pub fn background(draw: &mut dyn DrawContext, origin: [f32; 2], size: [f32; 2], slots: &[Option<[f32; 2]>], kind: impl Fn(usize) -> SlotKind, inventory: [f32; 2]) {
    let [ox, oy] = origin;
    if !sliced(draw, "mekanism:base", [16.0, 16.0], 4.0, [ox, oy, size[0], size[1]]) {
        draw.fill([ox, oy, size[0], size[1]], 0xFF_C6_C6_C6);
    }
    let slot = |draw: &mut dyn DrawContext, at: [f32; 2], kind: SlotKind| {
        let dst = [ox + at[0] - 1.0, oy + at[1] - 1.0, 18.0, 18.0];
        if !draw.sprite(kind.sprite(), [0.0, 0.0, 18.0, 18.0], dst, None) {
            draw.fill(dst, 0xFF_8B_8B_8B);
        }
        // `EnergyInventorySlot`'s `SlotOverlay.POWER`: the bolt over an energy slot.
        if kind == SlotKind::Power {
            draw.sprite("mekanism:slot/overlay/power", [0.0, 0.0, 18.0, 18.0], dst, None);
        }
    };
    for (i, at) in slots.iter().enumerate() {
        if let Some(at) = at {
            slot(draw, *at, kind(i));
        }
    }
    let [ix, iy] = inventory;
    for row in 0..3 {
        for col in 0..9 {
            slot(draw, [ix + 18.0 * col as f32, iy + 18.0 * row as f32], SlotKind::Normal);
        }
    }
    for col in 0..9 {
        slot(draw, [ix + 18.0 * col as f32, iy + 58.0], SlotKind::Normal);
    }
}

/// Mekanism's vertical power bar (`GuiVerticalPowerBar`): a framed bar filling from the bottom.
pub fn power_bar(draw: &mut dyn DrawContext, rect: [f32; 4], fraction: f32) {
    let [x, y, w, h] = rect;
    if !sliced(draw, "mekanism:bar/base", [5.0, 5.0], 1.0, rect) {
        draw.fill(rect, 0xFF_37_37_37);
    }
    let inner = h - 2.0;
    let filled = (inner * fraction.clamp(0.0, 1.0)).round();
    if filled > 0.0 && !draw.sprite("mekanism:bar/vertical_power", [0.0, 0.0, 2.0, 2.0], [x + 1.0, y + 1.0 + inner - filled, w - 2.0, filled], None) {
        draw.fill([x + 1.0, y + 1.0 + inner - filled, w - 2.0, filled], 0xFF_D0_30_30);
    }
}

/// Gauge rectangles drawn this frame, and last frame's.
type Drawn = (Vec<[f32; 4]>, Vec<[f32; 4]>);

thread_local! {
    /// The gauges drawn this frame, and last frame's (what a click finds).
    static GAUGES: std::cell::RefCell<Drawn> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

/// The frame is drawn: its gauges are the ones clicks find until the next.
pub fn frame_done() {
    GAUGES.with(|g| {
        let mut g = g.borrow_mut();
        g.1 = std::mem::take(&mut g.0);
    });
}

/// Whether `at` is on a gauge the last frame drew.
pub fn gauge_at(at: [f32; 2]) -> bool {
    GAUGES.with(|g| g.borrow().1.iter().any(|r| at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]))
}

/// A Mekanism gauge (`GuiGauge`) filling from the bottom with `argb`, its scale lines over it.
pub fn gauge(draw: &mut dyn DrawContext, rect: [f32; 4], fraction: f32, argb: u32) {
    GAUGES.with(|g| g.borrow_mut().0.push(rect));
    let [x, y, w, h] = rect;
    if !sliced(draw, "mekanism:gauge/normal", [5.0, 5.0], 2.0, rect) {
        draw.fill(rect, 0xFF_37_37_37);
    }
    let inner = h - 2.0;
    let filled = (inner * fraction.clamp(0.0, 1.0)).round();
    if filled > 0.0 {
        draw.fill([x + 1.0, y + 1.0 + inner - filled, w - 2.0, filled], 0xFF00_0000 | (argb & 0x00FF_FFFF));
    }
    let overlay = if w > 18.0 { ("mekanism:gauge/overlay/medium", [32.0, 58.0]) } else { ("mekanism:gauge/overlay/standard", [16.0, 58.0]) };
    draw.sprite(overlay.0, [0.0, 0.0, overlay.1[0], overlay.1[1]], [x + 1.0, y + 1.0, w - 2.0, h - 2.0], None);
}

/// Mekanism's progress bar (`ProgressType.BAR`, 25 × 9) filling to the right.
pub fn progress(draw: &mut dyn DrawContext, at: [f32; 2], fraction: f32) {
    let [x, y] = at;
    let f = fraction.clamp(0.0, 1.0);
    if !draw.sprite("mekanism:progress/bar/empty", [0.0, 0.0, 25.0, 9.0], [x, y, 25.0, 9.0], None) {
        draw.fill([x, y, 25.0, 9.0], 0xFF_37_37_37);
        draw.fill([x, y, 25.0 * f, 9.0], 0xFF_3C_D3_3C);
        return;
    }
    let w = (25.0 * f).round();
    if w > 0.0 {
        draw.sprite("mekanism:progress/bar/full", [0.0, 0.0, w, 9.0], [x, y, w, 9.0], None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_find_the_gauges_of_the_last_frame() {
        GAUGES.with(|g| g.borrow_mut().0.push([100.0, 50.0, 16.0, 58.0]));
        assert!(!gauge_at([105.0, 60.0]), "not until the frame is done");
        frame_done();
        assert!(gauge_at([105.0, 60.0]));
        assert!(!gauge_at([99.0, 60.0]));
        assert!(!gauge_at([105.0, 108.0]));
        frame_done();
        assert!(!gauge_at([105.0, 60.0]), "a frame without it forgets it");
    }

    #[test]
    fn nine_slices_keep_corners_and_stretch_the_rest() {
        let parts = nine_slice([16.0, 16.0], 4.0, [10.0, 20.0, 176.0, 166.0]);
        assert_eq!(parts.len(), 9);
        assert_eq!(parts[0], ([0.0, 0.0, 4.0, 4.0], [10.0, 20.0, 4.0, 4.0]));
        assert_eq!(parts[4], ([4.0, 4.0, 8.0, 8.0], [14.0, 24.0, 168.0, 158.0]));
        assert_eq!(parts[8], ([12.0, 12.0, 4.0, 4.0], [182.0, 182.0, 4.0, 4.0]));
        // The pieces tile the destination exactly.
        let area: f32 = parts.iter().map(|(_, d)| d[2] * d[3]).sum();
        assert_eq!(area, 176.0 * 166.0);
    }

    #[test]
    fn a_thin_bar_keeps_its_one_pixel_frame() {
        let parts = nine_slice([5.0, 5.0], 1.0, [0.0, 0.0, 6.0, 54.0]);
        assert_eq!(parts.len(), 9);
        assert_eq!(parts[4].1, [1.0, 1.0, 4.0, 52.0]);
    }
}
