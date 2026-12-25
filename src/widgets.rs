//! Mekanism's shared screen widgets: the slider (`GuiSlider`), the colour picker
//! (`GuiColorWindow`, `GuiColorPickerSlot`) and the module settings screen (`GuiModuleScreen`
//! with its `BooleanToggle`, `EnumToggle` and `ColorSelection`).
//!
//! Each widget is drawn at an absolute position and hit-tested with the same rectangle; the
//! screen that shows it keeps its state and passes on presses, drags and typed characters.

use crate::modules::{self, Cfg, Container};
use crate::text_input::Field;
use mod_api::{ClientHost, DrawContext, GuiVertex};
use std::cell::Cell;

thread_local! {
    /// When the open screen was first drawn (`getTimeOpened`), and when it last was.
    static CLOCK: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
}

/// A screen's frame: moves the clock scrolling texts go by.
pub fn tick(host: &dyn ClientHost) {
    let now = host.millis();
    CLOCK.with(|c| c.set(Some((c.get().map_or(now, |(opened, _)| opened), now))));
}

/// The next screen's texts start from their beginning.
pub fn screen_closed() {
    CLOCK.with(|c| c.set(None));
}

/// How long the open screen has been shown, in milliseconds.
pub fn visible_ms() -> u64 {
    CLOCK.with(Cell::get).map_or(0, |(opened, now)| now.saturating_sub(opened))
}

/// `SpecialColors.TEXT_SCREEN`.
pub const SCREEN_TEXT: u32 = 0xFF_3C_FE_9A;

pub fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

pub fn tr(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
}

pub(crate) fn outline(draw: &mut dyn DrawContext, r: [f32; 4], argb: u32) {
    let [x, y, w, h] = r;
    draw.fill([x, y, w, 1.0], argb);
    draw.fill([x, y + h - 1.0, w, 1.0], argb);
    draw.fill([x, y + 1.0, 1.0, h - 2.0], argb);
    draw.fill([x + w - 1.0, y + 1.0, 1.0, h - 2.0], argb);
}

/// `TextAlignment`: where a text that fits stands in its room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// `IFancyFontRenderer.getOverflowedBy`: how far a text `over` pixels too long has scrolled `ms`
/// after its screen opened: from its start to its end and back, slower near both.
pub fn scroll_offset(over: f32, ms: u64) -> f32 {
    use std::f64::consts::{FRAC_PI_2, TAU};
    let over = f64::from(over);
    let period = (over * 0.5).max(3.0);
    let wave = -(TAU * (ms as f64 / 1000.0) / period).cos();
    (((FRAC_PI_2 * wave).sin() / 2.0 + 0.5) * over) as f32
}

/// `drawScaledScrollingString` at `area` (x, y, width; one 9 pixel line high): `text` at `scale`,
/// centred on the line's height, scrolling through its room when it doesn't fit.
pub fn scroll_text(draw: &mut dyn DrawContext, ms: u64, text: &str, area: [f32; 3], align: Align, scale: f32, argb: u32) {
    scroll_line(draw, ms, text, area, align, (scale, false), argb);
}

fn scroll_line(draw: &mut dyn DrawContext, ms: u64, text: &str, area: [f32; 3], align: Align, (scale, shadow): (f32, bool), argb: u32) {
    let [x, y, width] = area;
    let w = draw.text_width(text) * scale;
    let top = y + 4.5 * (1.0 - scale);
    if w > width {
        if draw.push_clip([x, y, width, 9.0]).is_ok() {
            draw.text_scaled(text, [x - scroll_offset(w - width, ms), top], argb, shadow, scale);
            let _ = draw.pop_clip();
        }
        return;
    }
    let left = match align {
        Align::Left => x,
        Align::Center => x + (width - w) / 2.0,
        Align::Right => x + width - w,
    };
    draw.text_scaled(text, [left, top], argb, shadow, scale);
}

/// `MekanismButton.extractText`: the label of the button at `r`, 2 pixels clear of its ends.
pub fn button_label(draw: &mut dyn DrawContext, r: [f32; 4], label: &str, argb: u32) {
    scroll_line(draw, visible_ms(), label, [r[0] + 2.0, r[1] + (r[3] - 8.0) / 2.0, r[2] - 4.0], Align::Center, (1.0, true), argb);
}

/// `GuiSlider`: 12 high; the grey track and the handle at `value` (0 to 1).
pub fn slider(draw: &mut dyn DrawContext, at: [f32; 2], width: f32, value: f64) {
    draw.fill([at[0] + 2.0, at[1] + 3.0, width - 4.0, 6.0], 0xFF_55_55_55);
    let x = at[0] + (value * f64::from(width - 6.0)).floor() as f32;
    if !draw.sprite("mekanism:slider/smooth", [0.0, 0.0, 7.0, 12.0], [x, at[1], 7.0, 12.0], None) {
        draw.fill([x, at[1], 7.0, 12.0], 0xFF_A0_A0_A0);
    }
}

/// `GuiSlider.set`: the value a press `x` pixels into a slider `width` wide gives.
pub fn slider_value(x: f32, width: f32) -> f64 {
    f64::from((x - 2.0) / (width - 6.0)).clamp(0.0, 1.0)
}

/// `Color.hsv` (hue 0 to 360) as opaque ARGB.
pub fn hsv(h: f32, s: f32, v: f32) -> u32 {
    let index = f64::from(h % 360.0) / 60.0;
    let (s, v) = (f64::from(s), f64::from(v));
    let i = index as i32;
    let diff = index - f64::from(i);
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * diff);
    let t = v * (1.0 - s * (1.0 - diff));
    let (r, g, b) = match i {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    let byte = |c: f64| (c * 255.0).round() as u32;
    0xFF00_0000 | byte(r) << 16 | byte(g) << 8 | byte(b)
}

/// `Color.hsvArray`.
pub fn to_hsv(argb: u32) -> [f32; 3] {
    let c = |shift: u32| f64::from(argb >> shift & 0xFF) / 255.0;
    let (r, g, b) = (c(16), c(8), c(0));
    let (min, max) = (r.min(g).min(b), r.max(g).max(b));
    let delta = max - min;
    let mut h = if delta == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta) % 6.0
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    } * 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    [h as f32, if max == 0.0 { 0.0 } else { (delta / max) as f32 }, max as f32]
}

/// `TRANSPARENCY_GRID`: the 2 × 2 checkerboard tiled over `r`.
fn grid(draw: &mut dyn DrawContext, r: [f32; 4]) {
    if !draw.tiled_sprite("mekanism:transparency_grid", r, 2.0, 0xFF_FF_FF_FF) {
        draw.fill(r, 0xFF_C0_C0_C0);
    }
}

/// `GuiColorPickerSlot`: 18 × 18, the colour in a holder.
pub fn color_slot(draw: &mut dyn DrawContext, at: [f32; 2], argb: u32) {
    crate::gui::holder(draw, [at[0], at[1], 18.0, 18.0]);
    draw.fill([at[0] + 1.0, at[1] + 1.0, 16.0, 16.0], argb);
}

/// `GuiColorPickerSlot.updateTooltip`: the colour in hex, without its alpha, in grey.
pub fn color_tooltip(host: &dyn ClientHost, argb: u32) -> String {
    hex_tooltip(host, &format!("{:06X}", argb & 0xFF_FF_FF))
}

fn hex_tooltip(host: &dyn ClientHost, hex: &str) -> String {
    format!("§7{}", tr(host, "generic.mekanism.hex").replace("%1$s", hex))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picker {
    Shade,
    Hue,
    Alpha,
}

/// What a press in the colour window asks of its screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorPress {
    Stay,
    /// On nothing of its own: the window's top drags it.
    Grip,
    /// The close button, or nothing chosen.
    Close,
    /// Confirm: take [`ColorWindow::argb`] and close.
    Confirm,
}

/// `GuiColorWindow`: a preview of the colour, the saturation and value square, the hue bar, the
/// alpha bar when `alpha` is handled, the numbers as text and Confirm.
#[derive(Clone, Debug)]
pub struct ColorWindow {
    hue: f32,
    saturation: f32,
    value: f32,
    alpha: f32,
    handles_alpha: bool,
    /// Whether the armour preview is shown (83 wider).
    pub preview: bool,
    text: Field,
    dragging: Option<Picker>,
    /// `GuiEntityPreview.rotation`: how far the preview is turned from facing the viewer, in
    /// degrees, counterclockwise seen from above; and whether the mouse is turning it.
    turn: f32,
    turning: bool,
    /// Where the window first opens, relative to the screen.
    first: [f32; 2],
    /// Whether the close button and Confirm are lit (the mouse or the keyboard's focus on them).
    pub lit: [bool; 2],
}

/// `WindowType.COLOR`, for [`crate::windows`].
pub const COLOR_WINDOW: &str = "color";

impl ColorWindow {
    /// The window over a screen `gui` in size, centred as `ColorSelection` and
    /// `GuiColorPickerSlot` do.
    pub fn new(gui: [f32; 2], argb: u32, handles_alpha: bool, preview: bool) -> Self {
        let first = [((gui[0] - 160.0) / 2.0).floor(), ((gui[1] - 120.0) / 2.0).floor()];
        let text = Field::standalone(if handles_alpha { 15 } else { 11 }, |c| c.is_ascii_digit() || c == ',');
        let mut w = Self { hue: 0.0, saturation: 0.5, value: 0.5, alpha: 1.0, handles_alpha, preview, text, dragging: None, turn: 0.0, turning: false, first, lit: [false; 2] };
        w.set_from(argb);
        w.text.set(&w.numbers());
        w
    }

    pub fn size(&self) -> [f32; 2] {
        let (w, h) = if self.handles_alpha { (184.0, 152.0) } else { (158.0, 140.0) };
        [w + if self.preview { 83.0 } else { 0.0 }, h]
    }

    /// Where the window first opens, relative to the screen.
    pub fn first(&self) -> [f32; 4] {
        let [w, h] = self.size();
        [self.first[0], self.first[1], w, h]
    }

    /// Where the window is now, relative to the screen.
    pub fn rect(&self) -> [f32; 4] {
        crate::windows::place(COLOR_WINDOW, self.first())
    }

    /// `GuiColorView`, relative to the window.
    fn view(&self) -> [f32; 4] {
        [7.0, 18.0, if self.handles_alpha { 45.0 } else { 39.0 }, 80.0]
    }

    /// `GuiColorView.updateTooltip`: the colour's hex, its alpha first when it has one, while
    /// `at` (relative to the screen) is on the colour; or the close button's tooltip.
    pub fn tooltip(&self, host: &dyn ClientHost, at: [f32; 2]) -> Option<String> {
        if self.button_at(at) == Some(ColorPress::Close) {
            return Some(tr(host, "gui.mekanism.close"));
        }
        inside(self.local(at), self.view()).then(|| hex_tooltip(host, &self.hex()))
    }

    fn hex(&self) -> String {
        if self.handles_alpha { format!("{:08X}", self.argb()) } else { format!("{:06X}", self.argb() & 0xFF_FF_FF) }
    }

    /// The button at `at`, relative to the screen.
    pub fn button_at(&self, at: [f32; 2]) -> Option<ColorPress> {
        let at = self.local(at);
        if inside(at, CLOSE) {
            return Some(ColorPress::Close);
        }
        inside(at, self.confirm()).then_some(ColorPress::Confirm)
    }

    /// Whether the numbers have the keyboard's focus.
    pub fn text_focused(&self) -> bool {
        self.text.has_focus()
    }

    /// Gives the numbers the keyboard's focus, the cursor after them, or takes it away.
    pub fn focus_text(&mut self, on: bool) {
        self.text.click(on.then_some(f32::MAX), false);
        self.text.release();
    }

    /// The chosen colour; opaque when the window doesn't handle alpha.
    pub fn argb(&self) -> u32 {
        let alpha = if self.handles_alpha { (self.alpha * 255.0).round() as u32 } else { 0xFF };
        hsv(self.hue, self.saturation, self.value) & 0xFF_FF_FF | alpha << 24
    }

    fn set_from(&mut self, argb: u32) {
        [self.hue, self.saturation, self.value] = to_hsv(argb);
        self.alpha = if self.handles_alpha { (argb >> 24) as f32 / 255.0 } else { 1.0 };
    }

    fn numbers(&self) -> String {
        let c = self.argb();
        let mut s = format!("{},{},{}", c >> 16 & 0xFF, c >> 8 & 0xFF, c & 0xFF);
        if self.handles_alpha {
            s += &format!(",{}", c >> 24);
        }
        s
    }

    /// `updateColorFromText`: the typed numbers, when they are all there and all bytes.
    fn read_text(&mut self) {
        let Ok(v) = self.text.text().split(',').map(str::parse::<u8>).collect::<Result<Vec<_>, _>>() else { return };
        if v.len() == if self.handles_alpha { 4 } else { 3 } {
            self.set_from(u32::from_be_bytes([v.get(3).copied().unwrap_or(0xFF), v[0], v[1], v[2]]));
        }
    }

    fn extra(&self) -> f32 {
        if self.handles_alpha { 26.0 } else { 0.0 }
    }

    /// The rectangle of a picker, relative to the window.
    fn picker(&self, p: Picker) -> [f32; 4] {
        match p {
            Picker::Shade if self.handles_alpha => [57.0, 18.0, 120.0, 80.0],
            Picker::Shade => [51.0, 18.0, 100.0, 80.0],
            Picker::Hue => [7.0, 104.0, 144.0 + self.extra(), 8.0],
            Picker::Alpha => [7.0, 116.0, 144.0 + self.extra(), 8.0],
        }
    }

    fn field(&self) -> [f32; 4] {
        let shift = if self.handles_alpha { 6.0 } else { 0.0 };
        [30.0 + shift, self.size()[1] - 20.0, 63.0 + self.extra() - shift, 12.0]
    }

    /// How far into the field's text `at` (relative to the window) is.
    fn text_x(&self, at: [f32; 2]) -> f32 {
        at[0] - self.field()[0] - TEXT_INSET[0]
    }

    fn confirm(&self) -> [f32; 4] {
        [98.0 + self.extra(), self.size()[1] - 21.0, 54.0, 14.0]
    }

    /// Where the armour preview goes, relative to the screen.
    pub fn preview_rect(&self) -> [f32; 4] {
        let [x, y, _, h] = self.rect();
        [x + 155.0 + self.extra(), y + 17.0, 80.0, h - 24.0]
    }

    /// How far the armour preview is turned, in degrees ([`mod_api::GuiEntityLook::Turned`]).
    pub fn turn(&self) -> f32 {
        self.turn
    }

    fn turn_by(&mut self, degrees: f32) {
        self.turn = (self.turn + degrees).rem_euclid(360.0);
    }

    /// `GuiEntityPreview.mouseScrolled`: the wheel at `at` turns the preview by 20 degrees a
    /// step; false when the mouse isn't over it.
    pub fn scroll(&mut self, at: [f32; 2], delta: f64) -> bool {
        let over = self.preview && inside(at, self.preview_rect());
        if over {
            self.turn_by(-20.0 * delta as f32);
        }
        over
    }

    fn pick(&mut self, p: Picker, at: [f32; 2]) {
        let r = self.picker(p);
        let x = ((at[0] - r[0]) / r[2]).clamp(0.0, 1.0);
        match p {
            Picker::Shade => {
                self.saturation = x;
                self.value = 1.0 - ((at[1] - r[1]) / r[3]).clamp(0.0, 1.0);
            }
            Picker::Hue => self.hue = x * 360.0,
            Picker::Alpha => self.alpha = x,
        }
        self.text.set(&self.numbers());
    }

    fn local(&self, at: [f32; 2]) -> [f32; 2] {
        let [x, y, ..] = self.rect();
        [at[0] - x, at[1] - y]
    }

    /// A left press at `at` (relative to the screen), with `shift` extending the selection of the
    /// numbers.
    pub fn press(&mut self, at: [f32; 2], shift: bool) -> ColorPress {
        self.turning = self.preview && inside(at, self.preview_rect());
        let button = self.button_at(at);
        let at = self.local(at);
        let x = inside(at, self.field()).then(|| self.text_x(at));
        self.text.click(x, shift);
        if let Some(button) = button {
            return button;
        }
        let pickers = [Some(Picker::Shade), Some(Picker::Hue), self.handles_alpha.then_some(Picker::Alpha)];
        if let Some(p) = pickers.into_iter().flatten().find(|p| inside(at, self.picker(*p))) {
            self.dragging = Some(p);
            self.pick(p, at);
            return ColorPress::Stay;
        }
        if self.turning || x.is_some() { ColorPress::Stay } else { ColorPress::Grip }
    }

    /// The mouse dragged to `at`, `dx` pixels to the right.
    pub fn drag(&mut self, at: [f32; 2], dx: f32) {
        if let Some(p) = self.dragging {
            self.pick(p, self.local(at));
        } else if self.turning {
            // A tenth of the pixels, 20 degrees each.
            self.turn_by(2.0 * dx);
        } else {
            let x = self.text_x(self.local(at));
            self.text.drag(x);
        }
    }

    pub fn release(&mut self) {
        self.dragging = None;
        self.turning = false;
        self.text.release();
    }

    /// A key in the text field; whether the window took it.
    pub fn key(&mut self, host: &dyn ClientHost, key: &str, modifiers: u32) -> bool {
        if !self.text.has_focus() {
            return false;
        }
        let before = self.text.text().to_owned();
        // GLFW's control bit.
        if key == "key.keyboard.v" && modifiers & 2 != 0 {
            if let Some(text) = crate::text_input::clipboard(host) {
                self.paste(&text);
            }
        } else {
            self.text.edit_key(host, key, modifiers);
        }
        if self.text.text() != before {
            self.read_text();
        }
        true
    }

    /// A typed character: digits and commas, up to 11 (15 with alpha).
    pub fn char_typed(&mut self, c: char) {
        if self.text.has_focus() {
            self.text.type_char(c);
            self.read_text();
        }
    }

    /// Pasted text goes in at the cursor, its spaces dropped (`setPasteTransformer`): all of it
    /// that fits, or nothing when it holds any other character.
    fn paste(&mut self, text: &str) {
        self.text.paste_whole(&text.replace(' ', ""));
    }

    pub fn draw(&mut self, host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2]) {
        let [x, y, w, h] = self.rect();
        let [ox, oy] = [origin[0] + x, origin[1] + y];
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        crate::gui::floating_window(draw, [ox, oy, w, h]);
        crate::gui::close_button(draw, at(CLOSE), self.lit[0]);
        crate::gui::title(draw, [ox, oy], &tr(host, "gui.mekanism.color_picker"), [12.0, w], 6.0);
        // `GuiColorView`.
        let view = at(self.view());
        if self.handles_alpha {
            grid(draw, view);
        }
        draw.fill(view, self.argb());
        let frame = |draw: &mut dyn DrawContext, r: [f32; 4]| crate::gui::holder(draw, [r[0] - 1.0, r[1] - 1.0, r[2] + 2.0, r[3] + 2.0]);
        // `GuiShadePicker`: 10 × 10 tiles, each shaded between its corners' colours.
        let shade = at(self.picker(Picker::Shade));
        frame(draw, shade);
        draw.triangles(&shade_mesh(self.hue, shade));
        let mark = [shade[0] + (self.saturation * shade[2]).round() - 2.0, shade[1] + ((1.0 - self.value) * shade[3]).round() - 2.0, 5.0, 5.0];
        outline(draw, mark, 0xFF_FF_FF_FF);
        draw.fill([mark[0] + 1.0, mark[1] + 1.0, 3.0, 3.0], self.argb() | 0xFF00_0000);
        // `GuiHuePicker`.
        let handle = |draw: &mut dyn DrawContext, r: [f32; 4], share: f32| {
            let x = r[0] + (share * (r[2] - 3.0)).round();
            let _ = draw.sprite("mekanism:slider/color_picker", [0.0, 0.0, 7.0, 12.0], [x - 2.0, r[1] - 2.0, 7.0, 12.0], None);
            [x, r[1], 3.0, 8.0]
        };
        let hue = at(self.picker(Picker::Hue));
        frame(draw, hue);
        for i in 0..hue[2] as u32 {
            draw.fill([hue[0] + i as f32, hue[1], 1.0, hue[3]], hsv(360.0 * i as f32 / hue[2], 1.0, 1.0));
        }
        let knob = handle(draw, hue, self.hue / 360.0);
        draw.fill(knob, hsv(self.hue, 1.0, 1.0));
        // `GuiAlphaPicker`.
        if self.handles_alpha {
            let bar = at(self.picker(Picker::Alpha));
            frame(draw, bar);
            grid(draw, bar);
            for i in 0..bar[2] as u32 {
                let a = (i as f32 / bar[2] * 255.0) as u32;
                draw.fill([bar[0] + i as f32, bar[1], 1.0, bar[3]], self.argb() & 0xFF_FF_FF | a << 24);
            }
            let knob = handle(draw, bar, self.alpha);
            grid(draw, knob);
            draw.fill(knob, self.argb());
        }
        let field = at(self.field());
        crate::gui::holder(draw, field);
        let label = tr(host, if self.handles_alpha { "gui.mekanism.rgba" } else { "gui.mekanism.rgb" });
        scroll_text(draw, visible_ms(), &label, [ox + 4.0, oy + h - 18.0, field[0] - ox - 6.0], Align::Right, 1.0, crate::gui::TEXT);
        self.text.draw(draw, host.millis(), field, TEXT_INSET, 0xFF_FF_FF_FF);
        crate::gui::text_button(draw, at(self.confirm()), &tr(host, "button.mekanism.confirm"), true, self.lit[1]);
    }
}

/// Where the colour window's numbers start in their field.
const TEXT_INSET: [f32; 2] = [2.0, 3.0];

/// A window's close button.
const CLOSE: [f32; 4] = [6.0, 6.0, 8.0, 8.0];

/// `drawTiledGradient`: saturation to the right, value upwards.
fn shade_mesh(hue: f32, r: [f32; 4]) -> Vec<[GuiVertex; 3]> {
    let (tw, th) = (r[2] / 10.0, r[3] / 10.0);
    let vertex = |i: u32, j: u32| GuiVertex { pos: [r[0] + j as f32 * tw, r[1] + (10 - i) as f32 * th], argb: hsv(hue, j as f32 / 10.0, i as f32 / 10.0) };
    let mut out = Vec::with_capacity(200);
    for i in 0..10 {
        for j in 0..10 {
            let (tl, tr, bl, br) = (vertex(i + 1, j), vertex(i + 1, j + 1), vertex(i, j), vertex(i, j + 1));
            out.push([bl, br, tr]);
            out.push([bl, tr, tl]);
        }
    }
    out
}

/// Which setting of a module an element of the module screen edits.
pub const ENABLED: u8 = 0;
pub const MODE_KEY: u8 = 1;
/// `ModuleConfig.RENDER_HUD_KEY`.
pub const RENDER_HUD: u8 = u8::MAX;
/// The first of the module's own settings.
pub const SETTING: u8 = 2;

/// What an element of the module screen shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// `BooleanToggle`.
    Toggle(bool),
    /// `EnumToggle`: the options' names (or icons), and the chosen one.
    Enum { options: Vec<String>, icons: Option<&'static [&'static str]>, now: usize },
    /// `ColorSelection`.
    Color(u32),
}

/// One `MiniElement` of the module screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub control: u8,
    pub label: String,
    /// The top, in the unscrolled screen.
    pub y: f32,
    pub kind: Kind,
}

impl Kind {
    /// `getNeededHeight`.
    fn height(&self) -> f32 {
        match self {
            Kind::Toggle(_) | Kind::Color(_) => 20.0,
            Kind::Enum { icons: Some(_), .. } => 31.0,
            Kind::Enum { .. } => 28.0,
        }
    }
}

/// `ELEMENT_SPACER`.
const SPACER: f32 = 4.0;
/// `EnumToggle.BAR_START`.
const BAR_START: f32 = 10.0;

/// `IHasModeIcon`: the options of the settings drawn as icons.
fn icons(setting: &str) -> Option<&'static [&'static str]> {
    (setting == "jetpack_mode").then_some(&["mekanism:mode/jetpack_normal", "mekanism:mode/jetpack_hover", "mekanism:mode/jetpack_vector", "mekanism:mode/jetpack_off"])
}

/// `JetpackMode`'s colours, the only options drawn as icons.
const ICON_COLORS: [u32; 4] = [0xFF_59_C1_5F, 0xFF_00_F3_D0, 0xFF_FF_A1_60, 0xFF_C9_07_1F];

/// `EnumToggle`: the colour of option `i`: its own (`JetpackMode`), else the screen's.
fn option_color(icons: bool, i: usize) -> u32 {
    if icons { ICON_COLORS.get(i).copied().unwrap_or(SCREEN_TEXT) } else { SCREEN_TEXT }
}

/// The settings module `def` has with `amount` installed, in Mekanism's order.
pub fn settings(def: &modules::Def, amount: u8) -> Vec<&'static Cfg> {
    def.configs.iter().filter(|c| c.present(amount)).collect()
}

/// `GuiModuleScreen.getStartY`: under the notes on exclusiveness and count.
fn start_y(def: &modules::Def) -> f32 {
    SPACER + 1.0 + if def.exclusive != 0 { 13.0 } else { 0.0 } + if def.max > 1 { 13.0 } else { 0.0 }
}

/// `GuiModuleScreen.setModule`: the elements of module `row` of `c`, and their full height.
pub fn module_elements(translate: &dyn Fn(&str) -> String, c: &Container, row: usize) -> (Vec<Element>, f32) {
    let Some((m, def)) = c.modules.get(row).and_then(|m| Some((m, m.def()?))) else { return (Vec::new(), 0.0) };
    let mut out: Vec<Element> = Vec::new();
    let mut y = start_y(def);
    let mut push = |control: u8, name: &str, kind: Kind| {
        let height = kind.height();
        out.push(Element { control, label: translate(&format!("module.mekanism.{name}")), y, kind });
        y += height + SPACER;
    };
    if def.can_disable {
        push(ENABLED, "enabled", Kind::Toggle(m.enabled));
    }
    if def.mode_key {
        push(MODE_KEY, "handle_mode_change", Kind::Toggle(m.mode_key));
    }
    if def.renders_hud() {
        push(RENDER_HUD, "render_hud", Kind::Toggle(m.hud));
    }
    for (i, cfg) in settings(def, m.amount).into_iter().enumerate() {
        // `isConfigDisabled`: left out, the others keep their numbers.
        if cfg.name() == "extended_mode" && !crate::config::gear::MEKATOOL_EXTENDED_MINING.get() {
            continue;
        }
        let now = c.setting(&m.id, cfg.name()).unwrap_or(0);
        let kind = match cfg {
            Cfg::Bool { .. } => Kind::Toggle(now != 0),
            Cfg::Color { default, .. } => Kind::Color(c.color(&m.id, cfg.name()).unwrap_or(*default)),
            Cfg::Enum { .. } => Kind::Enum {
                options: (0..cfg.open(m.amount))
                    .map(|i| {
                        let value = modules::value_label(cfg.name(), i);
                        value.strip_prefix('#').map(translate).unwrap_or(value)
                    })
                    .collect(),
                icons: icons(cfg.name()),
                now,
            },
        };
        push(SETTING + i as u8, cfg.name(), kind);
    }
    let end = if out.is_empty() { y } else { y - SPACER };
    (out, end)
}

/// The scroll bar's track in a module screen at `r`.
fn track(r: [f32; 4]) -> [f32; 4] {
    [r[0] + r[2] - 6.0, r[1] + 2.0, 4.0, r[3] - 4.0]
}

/// `getCurrentSelection`: how many pixels a screen `height` high is scrolled down.
pub fn scrolled(full: f32, height: f32, scroll: f32) -> f32 {
    let over = full - (height - 2.0);
    if over > 0.0 { ((over + 0.5) * scroll).floor() } else { 0.0 }
}

/// `adjustScroll`: `scroll` after one wheel step, ten pixels.
pub fn scroll_step(full: f32, height: f32, scroll: f32, delta: f64) -> f32 {
    let steps = ((full - (height - 2.0)) / 10.0).ceil();
    if steps <= 0.0 || delta == 0.0 {
        return scroll;
    }
    (scroll - delta.signum() as f32 / steps).clamp(0.0, 1.0)
}

/// `EnumToggle.optionDistance`, whole pixels.
fn option_distance(bar: f32, options: usize) -> f32 {
    (bar / (options.max(2) - 1) as f32).floor()
}

/// `EnumToggle.setDataFromPosition`: the option `x` pixels into the element.
pub fn enum_at(x: f32, width: f32, options: usize) -> usize {
    let last = options.saturating_sub(1);
    let bar = width - 6.0 - 24.0;
    ((x - BAR_START) / bar * last as f32).round().clamp(0.0, last as f32) as usize
}

/// Where `EnumToggle` writes option `i`, `text` wide, of a bar with options `step` apart: from
/// where in the element, and how wide (cut at the element's ends).
fn option_room(width: f32, step: f32, i: usize, text: f32) -> [f32; 2] {
    let center = BAR_START + step * i as f32;
    let half = (step / 2.0).floor();
    if center < text / 2.0 {
        return [0.0, BAR_START + half];
    }
    let left = center - half;
    // The element is 2 into the screen, which ends a pixel before the scroll bar.
    let end = width - 1.0 - 2.0;
    [left, if left + text.ceil() > end { end - left } else { step }]
}

/// What a press in the module screen does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulePress {
    /// Sets a switch.
    Toggle(u8, bool),
    /// Takes hold of an option bar's arrow; it has `usize` options.
    Hold(u8, usize),
    /// Sets an option.
    Choose(u8, usize),
    /// Opens the colour window on this colour.
    Color(u8, u32),
    /// Takes hold of the scroll bar this far down it.
    Scroll(i32),
}

/// `GuiModuleScreen.onClick`: a press at `at` in the screen at `r` (both relative alike).
pub fn module_press(elements: &[Element], full: f32, r: [f32; 4], scroll: f32, at: [f32; 2]) -> Option<ModulePress> {
    let t = track(r);
    let bar = t[1] + ((t[3] - 4.0) * scroll).floor();
    if inside(at, [t[0], bar, 5.0, 5.0]) && full > r[3] - 2.0 {
        return Some(ModulePress::Scroll((at[1] - bar) as i32));
    }
    if !inside(at, r) {
        return None;
    }
    let width = r[2] - 6.0;
    let x = at[0] - r[0] - 2.0;
    let y = at[1] - r[1] + scrolled(full, r[3], scroll);
    elements.iter().find_map(|e| {
        let p = [x, y - e.y];
        match &e.kind {
            Kind::Toggle(true) if inside(p, [50.0, 11.0, 8.0, 8.0]) => Some(ModulePress::Toggle(e.control, false)),
            Kind::Toggle(false) if inside(p, [4.0, 11.0, 8.0, 8.0]) => Some(ModulePress::Toggle(e.control, true)),
            Kind::Enum { options, now, .. } => {
                let bar = width - 24.0;
                let center = option_distance(bar, options.len()) * *now as f32;
                if inside(p, [BAR_START + center - 2.0, 11.0, 5.0, 6.0]) {
                    Some(ModulePress::Hold(e.control, options.len()))
                } else if inside(p, [BAR_START, 10.0, bar, 12.0]) {
                    let to = enum_at(x, r[2], options.len());
                    (to != *now).then_some(ModulePress::Choose(e.control, to))
                } else {
                    None
                }
            }
            Kind::Color(argb) if inside(p, [width - 26.0, 1.0, 18.0, 18.0]) => Some(ModulePress::Color(e.control, *argb)),
            _ => None,
        }
    })
}

/// `GuiScrollableElement.onDrag`: the scroll with the mouse at `y`, holding the bar `offset` down.
pub fn scroll_drag(r: [f32; 4], y: f32, offset: i32) -> f32 {
    let t = track(r);
    ((y - t[1] - offset as f32) / (t[3] - 4.0)).clamp(0.0, 1.0)
}

/// `GuiModuleScreen`: the screen at `r` with module `row` of `c`; `mouse` lights a radio button.
pub fn module_screen(host: &dyn ClientHost, draw: &mut dyn DrawContext, r: [f32; 4], c: &Container, row: Option<usize>, scroll: f32, mouse: [f32; 2]) {
    crate::mb_screen::inner_screen(draw, r, &[], 1.0);
    let found = row.and_then(|i| Some((i, c.modules.get(i)?))).and_then(|(i, m)| Some((i, m, m.def()?)));
    let (elements, full) = found.map_or((Vec::new(), 0.0), |(i, ..)| module_elements(&|k| tr(host, k), c, i));
    let over = full > r[3] - 2.0;
    crate::gui::scroll_bar(draw, track(r), if over { scroll } else { 0.0 });
    let Some((_, m, def)) = found else { return };
    let clipped = draw.push_clip([r[0], r[1] + 1.0, r[2], r[3] - 2.0]).is_ok();
    let shift = scrolled(full, r[3], scroll);
    let width = r[2] - 6.0;
    let x = r[0] + 2.0;
    let mut y = r[1] - shift + SPACER + 1.0;
    let ms = visible_ms();
    let line = |draw: &mut dyn DrawContext, text: &str, area: [f32; 3], argb: u32| scroll_text(draw, ms, text, area, Align::Left, 0.8, argb);
    if def.exclusive != 0 {
        line(draw, &tr(host, "module.mekanism.exclusive"), [x + 2.0, y, width - 10.0], 0xFF_63_5B_D4);
        y += 13.0;
    }
    if def.max > 1 {
        let text = tr(host, "module.mekanism.installed").replace("%1$s", &m.amount.to_string());
        line(draw, &text, [x + 2.0, y, width - 10.0], SCREEN_TEXT);
    }
    for e in &elements {
        let y = r[1] + e.y - shift;
        if y + e.kind.height() <= r[1] || y >= r[1] + r[3] {
            continue;
        }
        match &e.kind {
            Kind::Toggle(on) => {
                line(draw, &e.label, [x + 2.0, y, width - 10.0], SCREEN_TEXT);
                for (dx, chosen, sprite, key) in [(4.0, *on, "selected", "gui.mekanism.true"), (50.0, !*on, "no_selected", "gui.mekanism.false")] {
                    let radio = [x + dx, y + 11.0, 8.0, 8.0];
                    let sprite = if chosen {
                        sprite
                    } else if inside(mouse, radio) {
                        "hovered"
                    } else {
                        "base"
                    };
                    if !draw.sprite(&format!("mekanism:button/radio/{sprite}"), [0.0, 0.0, 8.0, 8.0], radio, None) {
                        outline(draw, radio, SCREEN_TEXT);
                    }
                    line(draw, &tr(host, key), [radio[0] + 11.0, y + 11.0, 32.0], SCREEN_TEXT);
                }
            }
            Kind::Enum { options, icons, now } => {
                let bar = width - 24.0;
                let step = option_distance(bar, options.len());
                let arrow = [x + BAR_START + step * *now as f32 - 2.0, y + 11.0, 5.0, 6.0];
                let _ = draw.sprite("mekanism:slider/arrow", [0.0, 0.0, 5.0, 5.0], arrow, None);
                if !draw.sprite("mekanism:slider/bar", [0.0, 0.0, 2.0, 2.0], [x + BAR_START, y + 17.0, bar, 2.0], None) {
                    draw.fill([x + BAR_START, y + 17.0, bar, 2.0], SCREEN_TEXT);
                }
                if icons.is_some() {
                    // `GENERIC_STORED`: the chosen mode after the name, in its own colour.
                    let value = options.get(*now).map_or("", String::as_str);
                    let runs = [(format!("{}: ", e.label), SCREEN_TEXT), (value.to_owned(), option_color(true, *now))];
                    small_runs(draw, ms, &runs, [x + 2.0, y, width - 10.0]);
                } else {
                    line(draw, &e.label, [x + 2.0, y, width - 10.0], SCREEN_TEXT);
                }
                for (i, option) in options.iter().enumerate() {
                    let cx = x + BAR_START + step * i as f32;
                    draw.fill([cx, y + 17.0, 1.0, 3.0], option_color(icons.is_some(), i));
                    if let Some(icon) = icons.and_then(|all| all.get(i)) {
                        let _ = crate::gui::whole(draw, icon, [cx - 8.0, y + 19.0, 16.0, 16.0], None);
                    } else {
                        let [left, room] = option_room(width, step, i, draw.text_width(option) * 0.7);
                        scroll_text(draw, ms, option, [x + left + 1.0, y + 20.0, room - 2.0], Align::Center, 0.7, SCREEN_TEXT);
                    }
                }
            }
            Kind::Color(argb) => {
                let swatch = [x + width - 26.0, y + 1.0, 18.0, 18.0];
                outline(draw, swatch, SCREEN_TEXT);
                let fill = [swatch[0] + 1.0, swatch[1] + 1.0, 16.0, 16.0];
                grid(draw, fill);
                draw.fill(fill, *argb);
                line(draw, &e.label, [x + 3.0, y, width - 32.0], SCREEN_TEXT);
                scroll_text(draw, ms, &format!("#{argb:08X}"), [x + 3.0, y + 11.0, width - 32.0], Align::Left, 1.0, SCREEN_TEXT);
            }
        }
    }
    if clipped {
        let _ = draw.pop_clip();
    }
}

/// [`scroll_text`] of runs in their own colours from the left at the module screen's scale.
fn small_runs(draw: &mut dyn DrawContext, ms: u64, runs: &[(String, u32)], [x, y, width]: [f32; 3]) {
    let over = runs.iter().map(|(t, _)| draw.text_width(t) * 0.8).sum::<f32>() - width;
    let clipped = over > 0.0 && draw.push_clip([x, y, width, 9.0]).is_ok();
    let mut x = if over > 0.0 { x - scroll_offset(over, ms) } else { x };
    for (text, argb) in runs {
        draw.text_scaled(text, [x, y + 4.5 * (1.0 - 0.8)], *argb, false, 0.8);
        x += draw.text_width(text) * 0.8;
    }
    if clipped {
        let _ = draw.pop_clip();
    }
}

/// One row of the module list.
pub struct ListItem {
    pub def: &'static modules::Def,
    pub amount: u8,
    pub enabled: bool,
}

impl ListItem {
    /// The modules of `c`, as listed.
    pub fn all(c: &Container) -> Vec<Self> {
        c.modules.iter().filter_map(|m| Some(Self { def: m.def()?, amount: m.amount, enabled: m.enabled })).collect()
    }
}

/// `GuiInstallableScrollList`'s element height.
const LIST_ROW: f32 = 12.0;

/// `getFocusedElements`: how many rows a list `height` high shows.
fn list_rows(height: f32) -> usize {
    ((height - 2.0) / LIST_ROW) as usize
}

/// `getCurrentSelection`: the first row shown of `count`.
pub fn list_first(height: f32, count: usize, scroll: f32) -> usize {
    match count.saturating_sub(list_rows(height)) {
        0 => 0,
        over => ((over as f32 + 0.5) * scroll) as usize,
    }
}

/// `adjustScroll`: `scroll` after one wheel step, one row.
pub fn list_step(height: f32, count: usize, scroll: f32, delta: f64) -> f32 {
    match count.saturating_sub(list_rows(height)) {
        0 => scroll,
        _ if delta == 0.0 => scroll,
        over => (scroll - delta.signum() as f32 / over as f32).clamp(0.0, 1.0),
    }
}

/// What a press in the module list does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListPress {
    /// Selects a row, or none when the press is under the last one.
    Select(Option<usize>),
    /// Takes hold of the scroll bar this far down it.
    Scroll(i32),
}

/// `GuiScrollList.onClick` for a list of `count` at `r`.
pub fn list_press(r: [f32; 4], count: usize, scroll: f32, at: [f32; 2]) -> Option<ListPress> {
    let t = track(r);
    let bar = t[1] + ((t[3] - 4.0) * scroll).floor();
    if count > list_rows(r[3]) && inside(at, [t[0], bar, 5.0, 5.0]) {
        return Some(ListPress::Scroll((at[1] - bar) as i32));
    }
    if !inside(at, [r[0] + 1.0, r[1] + 1.0, r[2] - 8.0, r[3] - 2.0]) {
        return None;
    }
    let shown = ((at[1] - r[1] - 1.0) / LIST_ROW) as usize;
    let row = list_first(r[3], count, scroll) + shown;
    Some(ListPress::Select((shown < list_rows(r[3]) && row < count).then_some(row)))
}

/// `GuiModuleScrollList.updateTooltip`: how many of the module under the mouse are installed.
pub fn list_tooltip(host: &dyn ClientHost, r: [f32; 4], items: &[ListItem], scroll: f32, at: [f32; 2]) -> Option<String> {
    let Some(ListPress::Select(Some(row))) = list_press(r, items.len(), scroll, at) else { return None };
    let m = &items[row];
    Some(tr(host, "module.mekanism.installed").replace("%1$s", &format!("§7{}/{}", m.amount, m.def.max)))
}

/// `GuiModuleScrollList`: the holder, the scroll bar and each module's icon and name; exclusive
/// modules are purple, disabled ones dark.
#[allow(clippy::too_many_arguments)]
pub fn module_list(host: &dyn ClientHost, draw: &mut dyn DrawContext, r: [f32; 4], items: &[ListItem], selected: Option<usize>, scroll: f32, mouse: [f32; 2]) {
    crate::gui::holder(draw, r);
    let rows = list_rows(r[3]);
    crate::gui::scroll_bar(draw, track(r), if items.len() > rows { scroll } else { 0.0 });
    let first = list_first(r[3], items.len(), scroll);
    for (i, m) in items.iter().enumerate().skip(first).take(rows) {
        let y = r[1] + 1.0 + LIST_ROW * (i - first) as f32;
        let row = [r[0] + 1.0, y, r[2] - 8.0, LIST_ROW];
        let (bar, slot) = if selected == Some(i) {
            ("mekanism:list/selected", "mekanism:list/slot_selected")
        } else if inside(mouse, row) {
            ("mekanism:list/hovered", "mekanism:list/slot_hovered")
        } else {
            ("mekanism:list/base", "mekanism:list/slot")
        };
        for (src, to) in crate::gui::nine_slice([12.0, 12.0], 1.0, row) {
            let _ = draw.sprite(bar, src, to, None);
        }
        let _ = draw.sprite(slot, [0.0, 0.0, 10.0, 10.0], [r[0] + 2.0, y + 1.0, 10.0, 10.0], None);
        if let Some(stack) = modules::module_stack(m.def.id, 1) {
            draw.item_stack(&stack, [r[0] + 3.0, y + 2.0], 8.0);
        }
        let color = match (m.def.exclusive != 0, m.enabled) {
            (true, true) => 0xFF_63_5B_D4,
            (true, false) => 0xFF_2E_2A_69,
            (false, true) => crate::gui::TEXT,
            (false, false) => 0xFF_5E_1D_1D,
        };
        let name = tr(host, &format!("module.{}.{}", m.def.namespace(), m.def.path()));
        scroll_text(draw, visible_ms(), &name, [r[0] + 13.0, y + 2.0, r[2] - 22.0], Align::Left, 0.7, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_list_selects_and_scrolls() {
        // The station's list: 74 high, six rows.
        let r = [28.0, 20.0, 120.0, 74.0];
        assert_eq!(list_press(r, 3, 0.0, [40.0, 20.0 + 1.0 + 25.0]), Some(ListPress::Select(Some(2))));
        assert_eq!(list_press(r, 3, 0.0, [40.0, 20.0 + 1.0 + 40.0]), Some(ListPress::Select(None)));
        assert_eq!(list_press(r, 3, 0.0, [143.0, 23.0]), None);
        assert_eq!(list_press(r, 10, 0.0, [143.0, 23.0]), Some(ListPress::Scroll(1)));
        let mut s = 0.0;
        for first in 1..=4 {
            s = list_step(r[3], 10, s, -1.0);
            assert_eq!(list_first(r[3], 10, s), first);
        }
        assert_eq!(list_step(r[3], 10, s, -1.0), 1.0);
        assert_eq!(list_press(r, 10, 1.0, [40.0, 22.0]), Some(ListPress::Select(Some(4))));
        assert_eq!(list_step(r[3], 6, 0.0, -1.0), 0.0);
    }

    #[test]
    fn colours_go_to_hsv_and_back() {
        for c in [0xFF_FF_FF_FF, 0xFF_00_00_00, 0xFF_40_F5_F0, 0xFF_FF_DD_4F, 0xFF_FF_38_3C, 0xFF_12_34_56, 0xFF_80_00_7F] {
            let [h, s, v] = to_hsv(c);
            assert_eq!(hsv(h, s, v), c, "{c:08X}");
        }
        assert_eq!(hsv(360.0, 1.0, 1.0), 0xFF_FF_00_00);
    }

    #[test]
    fn long_texts_scroll_to_their_end_and_back() {
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        // Three seconds there and back, from the start; longer for a text far too long.
        for (over, ms, at) in [(4.0, 0, 0.0), (4.0, 750, 2.0), (4.0, 1500, 4.0), (4.0, 3000, 0.0), (20.0, 5000, 20.0), (20.0, 10_000, 0.0)] {
            assert!(near(scroll_offset(over, ms), at), "{over} {ms}");
        }
        assert!(scroll_offset(4.0, 200) < 0.1);
    }

    #[test]
    fn option_names_stay_in_the_module_screen() {
        // Four options 26 apart in a screen 102 wide.
        assert_eq!(option_room(102.0, 26.0, 0, 30.0), [0.0, 23.0]);
        assert_eq!(option_room(102.0, 26.0, 1, 30.0), [23.0, 26.0]);
        assert_eq!(option_room(102.0, 26.0, 3, 30.0), [75.0, 24.0]);
    }

    #[test]
    fn slider_ends_reach_zero_and_one() {
        assert_eq!(slider_value(0.0, 120.0), 0.0);
        assert_eq!(slider_value(2.0 + 57.0, 120.0), 0.5);
        assert_eq!(slider_value(120.0, 120.0), 1.0);
    }

    #[test]
    fn colour_window_moves_and_names_its_colour() {
        let mut w = ColorWindow::new([266.0, 186.0], 0x80_12_34_56, true, false);
        assert_eq!((w.hex(), ColorWindow::new([266.0, 186.0], 0xAB_CD_EF, false, false).hex()), ("80123456".into(), "ABCDEF".into()));
        crate::windows::gui([500.0, 400.0]);
        assert_eq!(w.press([150.0, 36.0], false), ColorPress::Grip);
        crate::windows::press(COLOR_WINDOW, w.rect(), [10.0, 10.0], [150.0, 36.0]);
        let _ = crate::windows::dragged([180.0, 56.0]);
        crate::windows::released();
        assert_eq!(w.rect(), [73.0, 43.0, 184.0, 152.0]);
        // Its controls move along.
        assert_eq!(w.button_at([80.0, 50.0]), Some(ColorPress::Close));
        w.focus_text(true);
        assert!(w.text_focused());
        assert_eq!(w.press([110.0, 43.0 + 134.0], false), ColorPress::Stay);
    }

    #[test]
    fn jetpack_modes_have_their_own_colours() {
        assert_eq!((option_color(true, 0), option_color(true, 3)), (0xFF_59_C1_5F, 0xFF_C9_07_1F));
        assert_eq!(option_color(false, 0), SCREEN_TEXT);
    }

    #[test]
    fn colour_window_picks_types_and_confirms() {
        let mut w = ColorWindow::new([266.0, 186.0], 0x80_FF_00_00, true, false);
        assert_eq!((w.argb(), w.text.text()), (0x80_FF_00_00, "255,0,0,128"));
        assert_eq!(w.rect(), [53.0, 33.0, 184.0, 152.0]);
        let at = |w: &ColorWindow, x: f32, y: f32| [w.rect()[0] + x, w.rect()[1] + y];
        // A third along the hue bar is green; dragging past the end stops at red again.
        assert_eq!(w.press(at(&w, 7.0 + 170.0 / 3.0, 106.0), false), ColorPress::Stay);
        assert_eq!(w.argb(), 0x80_00_FF_00);
        w.drag(at(&w, 500.0, 0.0), 0.0);
        assert_eq!(w.argb(), 0x80_FF_00_00);
        w.release();
        w.drag(at(&w, 7.0, 106.0), 0.0);
        assert_eq!(w.argb(), 0x80_FF_00_00);
        // Full alpha at the end of its bar.
        w.press(at(&w, 7.0, 118.0), false);
        w.drag(at(&w, 400.0, 118.0), 0.0);
        w.release();
        assert_eq!(w.argb(), 0xFF_FF_00_00);
        // Typing needs the field; a colour counts once all four numbers are there.
        w.char_typed('1');
        assert_eq!(w.text.text(), "255,0,0,255");
        w.press(at(&w, 40.0, 134.0), false);
        w.text.set("");
        "1,2,3x,300".chars().for_each(|c| w.char_typed(c));
        assert_eq!((w.text.text(), w.argb()), ("1,2,3,300", 0x1E_01_02_03));
        w.text.set("");
        w.paste("rgb(1)");
        assert_eq!(w.text.text(), "");
        w.paste("10, 20, 30, 40");
        w.read_text();
        assert_eq!((w.text.text(), w.argb()), ("10,20,30,40", 0x28_0A_14_1E));
        assert_eq!(w.press(at(&w, 130.0, 135.0), false), ColorPress::Confirm);
        assert_eq!(w.press(at(&w, 8.0, 8.0), false), ColorPress::Close);
    }

    #[test]
    fn the_preview_turns_with_a_drag_and_the_wheel() {
        let mut w = ColorWindow::new([266.0, 186.0], 0xFF_FF_00_00, true, true);
        let r = w.preview_rect();
        let at = [r[0] + 5.0, r[1] + 5.0];
        w.drag(at, 10.0);
        assert_eq!(w.turn(), 0.0);
        w.press(at, false);
        w.drag(at, 10.0);
        assert_eq!(w.turn(), 20.0);
        w.release();
        assert!(w.scroll(at, 1.0) && !w.scroll([0.0, 0.0], 1.0));
        assert_eq!(w.turn(), 0.0);
        w.scroll(at, 1.0);
        assert_eq!(w.turn(), 340.0);
    }

    #[test]
    fn module_screen_elements_and_presses() {
        let mut c = Container::default();
        c.install(modules::Kind::Chest, "mekanism:jetpack_unit", 1);
        c.install(modules::Kind::Chest, "mekanism:color_modulation_unit", 1);
        let same = |k: &str| k.to_owned();
        let r = [0.0, 0.0, 108.0, 134.0];
        let (e, full) = module_elements(&same, &c, 1);
        assert_eq!((e.len(), full), (1, 25.0));
        let press = |e: &[Element], full: f32, s: f32, at: [f32; 2]| module_press(e, full, r, s, at);
        assert_eq!(press(&e, full, 0.0, [80.0, 10.0]), Some(ModulePress::Color(SETTING, 0xFFFF_FFFF)));
        assert_eq!(press(&e, full, 0.0, [20.0, 10.0]), None);
        let (e, full) = module_elements(&same, &c, 0);
        assert!(matches!(e[0].kind, Kind::Toggle(true)));
        assert_eq!(press(&e, full, 0.0, [2.0 + 52.0, e[0].y + 13.0]), Some(ModulePress::Toggle(ENABLED, false)));
        assert_eq!(press(&e, full, 0.0, [2.0 + 6.0, e[0].y + 13.0]), None);
        let mode = e.iter().find(|e| matches!(e.kind, Kind::Enum { icons: Some(_), .. })).unwrap();
        let Kind::Enum { options, now, .. } = &mode.kind else { unreachable!() };
        assert_eq!(*now, 0);
        assert_eq!(press(&e, full, 0.0, [12.0, mode.y + 13.0]), Some(ModulePress::Hold(mode.control, options.len())));
        assert_eq!(press(&e, full, 0.0, [2.0 + 10.0 + 77.0, mode.y + 18.0]), Some(ModulePress::Choose(mode.control, options.len() - 1)));
        // The wheel scrolls ten pixels a step, only when there is more than fits.
        assert_eq!(scroll_step(100.0, 134.0, 0.0, -1.0), 0.0);
        assert_eq!(scroll_step(152.0, 134.0, 0.0, -1.0), 0.5);
        assert_eq!((scrolled(152.0, 134.0, 1.0), scrolled(100.0, 134.0, 1.0)), (20.0, 0.0));
    }
}
