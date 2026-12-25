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
    /// A power slot with its own overlay (the energy cube's minus and plus) instead of the bolt.
    PowerBare,
    Extra,
}

impl SlotKind {
    fn sprite(self) -> &'static str {
        match self {
            SlotKind::Normal => "mekanism:slot/normal",
            SlotKind::Input => "mekanism:slot/input",
            SlotKind::Output => "mekanism:slot/output",
            SlotKind::Power | SlotKind::PowerBare => "mekanism:slot/power",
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

pub(crate) fn sliced(draw: &mut dyn DrawContext, name: &str, size: [f32; 2], border: f32, dst: [f32; 4]) -> bool {
    sliced_tinted(draw, name, size, border, dst, None)
}

fn sliced_tinted(draw: &mut dyn DrawContext, name: &str, size: [f32; 2], border: f32, dst: [f32; 4], tint: Option<u32>) -> bool {
    let mut ok = true;
    for (src, to) in nine_slice(size, border, dst) {
        ok &= draw.sprite(name, src, to, tint);
    }
    ok
}

/// `GuiScrollableElement.drawScrollBar`: the border around the track `track` (bar x, top,
/// width 4, most height) and the 4 × 4 bar `scroll` (0 top, 1 bottom) down it.
pub fn scroll_bar(draw: &mut dyn DrawContext, track: [f32; 4], scroll: f32) {
    let [x, y, w, h] = track;
    if !sliced(draw, "mekanism:scroll/list_border", [6.0, 6.0], 2.0, [x - 1.0, y - 1.0, w + 2.0, h + 2.0]) {
        draw.fill([x - 1.0, y - 1.0, w + 2.0, h + 2.0], 0xFF_37_37_37);
    }
    let top = y + (h - 4.0).max(0.0) * scroll.clamp(0.0, 1.0);
    if !draw.sprite("mekanism:scroll/list_bar", [0.0, 0.0, 4.0, 4.0], [x, top, 4.0, 4.0], None) {
        draw.fill([x, top, 4.0, 4.0], 0xFF_8B_8B_8B);
    }
}

/// Mekanism's tab colours (`SpecialColors`, from `colormap/gui_objects.png`).
pub mod tab_color {
    pub const PLAIN: u32 = 0xFF_FF_FF_FF;
    pub const REDSTONE: u32 = 0xFF_C9_07_1F;
    pub const SECURITY: u32 = 0xFF_FF_A1_60;
    pub const QIO_FREQUENCY: u32 = 0xFF_FF_FF_FF;
}

/// `GuiSideHolder`: the frame of a tab on the screen's left or right edge.
pub fn side_holder(draw: &mut dyn DrawContext, rect: [f32; 4], left: bool, tint: u32) {
    let holder = if left { "mekanism:holder_left" } else { "mekanism:holder_right" };
    if !sliced_tinted(draw, holder, [26.0, 9.0], 4.0, rect, Some(tint)) {
        draw.fill(rect, 0xFF_C6_C6_C6);
    }
}

/// A side tab (`GuiInsetElement` on a `GuiSideHolder`): the 26-wide holder tinted `tint`, on the
/// screen's left edge (`left`, x = -26) or right edge, with an 18 × 18 button showing `overlay`.
/// `rect` is the holder's, in screen pixels.
pub fn side_tab(draw: &mut dyn DrawContext, rect: [f32; 4], left: bool, tint: u32, overlay: &str) {
    let button = empty_tab(draw, rect, left, tint);
    whole(draw, overlay, button, None);
}

/// The stored experience's tab (`GuiXpContainmentTab`). Mekanism's `tab/xp_containment` is the
/// game's experience bottle, so this draws the player's own.
pub fn xp_tab(draw: &mut dyn DrawContext, rect: [f32; 4], left: bool) {
    let [x, y, w, h] = empty_tab(draw, rect, left, crate::laser::XP_TAB_COLOR);
    whole(draw, "item/experience_bottle", [x + 1.0, y + 1.0, w - 2.0, h - 2.0], None);
}

/// A side tab's holder and its button, whose place it gives.
fn empty_tab(draw: &mut dyn DrawContext, rect: [f32; 4], left: bool, tint: u32) -> [f32; 4] {
    side_holder(draw, rect, left, tint);
    let button = tab_button(rect, left);
    if !sliced(draw, "mekanism:button", [200.0, 20.0], 2.0, button) {
        draw.fill(button, 0xFF_8B_8B_8B);
    }
    button
}

/// `blitSprite`: the whole of `sprite` over `to`, whatever its size (`DrawContext::sprite` takes the
/// part to draw in the sprite's own pixels, and cuts what doesn't fit it).
pub fn whole(draw: &mut dyn DrawContext, sprite: &str, to: [f32; 4], tint: Option<u32>) -> bool {
    let table = &crate::generated::SPRITE_SIZES;
    let size = table.binary_search_by(|(name, ..)| (*name).cmp(sprite)).map_or([to[2], to[3]], |i| [f32::from(table[i].1), f32::from(table[i].2)]);
    draw.sprite(sprite, [0.0, 0.0, size[0], size[1]], to, tint)
}

/// `MekanismImageButton`: the button frame (`button`, or `button_inactive` when it can't be
/// pressed) with `icon` over it at its size.
pub fn image_button(draw: &mut dyn DrawContext, rect: [f32; 4], icon: &str, active: bool) {
    button_frame(draw, rect, active);
    whole(draw, icon, rect, None);
}

/// `MekanismButton`'s frame (`button`, or `button_inactive` when it can't be pressed).
pub fn button_frame(draw: &mut dyn DrawContext, rect: [f32; 4], active: bool) {
    let frame = if active { "mekanism:button" } else { "mekanism:button_inactive" };
    if !sliced(draw, frame, [200.0, 20.0], 2.0, rect) {
        draw.fill(rect, 0xFF_8B_8B_8B);
    }
}

/// `GuiSlot` of `kind` stretched over `rect` (the assemblicator's output area).
pub fn slot_area(draw: &mut dyn DrawContext, rect: [f32; 4], kind: SlotKind) {
    if !sliced(draw, kind.sprite(), [18.0, 18.0], 1.0, rect) {
        draw.fill(rect, 0xFF_8B_8B_8B);
    }
}

/// The button inside a side tab's holder (`GuiInsetElement.getButtonX`): 4 in, one pixel
/// further out.
pub fn tab_button(rect: [f32; 4], left: bool) -> [f32; 4] {
    [rect[0] + 4.0 + if left { 1.0 } else { -1.0 }, rect[1] + 4.0, 18.0, 18.0]
}

/// The beep of a digital switch or toggle (`GuiDigitalSwitch.clickSound`): `beep_off` when it
/// turns off, `beep_on` when it turns on or for a plain digital button.
pub fn beep(host: &dyn mod_api::ClientHost, on: bool) {
    let id = if on { "mekanism:gui.digital_beep_on" } else { "mekanism:gui.digital_beep_off" };
    // `SoundHandler.playSound`: a UI sound at `baseSoundVolume`.
    let _ = host.play_local_sound(&mod_api::SoundPlay::ui(id).with_volume(crate::settings::base_volume(host)), 0);
}

/// The energy info tab (`GuiEnergyTab`), 26 × 26 at `rect`.
pub fn energy_tab(draw: &mut dyn DrawContext, rect: [f32; 4]) {
    if !draw.sprite("mekanism:tab/energy_info", [0.0, 0.0, 26.0, 26.0], rect, None) {
        draw.fill(rect, 0xFF_59_C1_5F);
    }
}

/// `GuiHeatTab`: the heat info tab on the left edge, 109 down.
pub const HEAT_TAB: [f32; 4] = [-26.0, 109.0, 26.0, 26.0];

/// Draws the heat tab (in kelvin, Mekanism's default unit) at `origin`.
pub fn heat_tab(draw: &mut dyn DrawContext, origin: [f32; 2]) {
    let r = [origin[0] + HEAT_TAB[0], origin[1] + HEAT_TAB[1], HEAT_TAB[2], HEAT_TAB[3]];
    if !draw.sprite(&crate::units::tab(r), [0.0, 0.0, 26.0, 26.0], r, None) {
        draw.fill(r, 0xFF_FF_6A_00);
    }
}

/// The heat tab's tooltip (`DISSIPATED_RATE` with `lastEnvironmentLoss`) when `at` is on it.
pub fn heat_tab_tooltip(host: &dyn mod_api::ClientHost, at: [f32; 2], loss: f64) -> Vec<String> {
    if !crate::mb_screen::inside(at, HEAT_TAB) {
        return Vec::new();
    }
    vec![crate::mb_screen::tr(host, "gui.mekanism.dissipated", &[&crate::units::change(loss)]), crate::units::line(host)]
}

/// `GuiWarningTab` on the right edge (`width`, 109), shown only while there is a warning.
fn warning_rect(width: f32) -> [f32; 4] {
    [width, 109.0, 26.0, 26.0]
}

/// Draws the warning tab when `warnings` isn't empty.
pub fn warning_tab(draw: &mut dyn DrawContext, origin: [f32; 2], width: f32, warnings: &[&str]) {
    if warnings.is_empty() {
        return;
    }
    let w = warning_rect(width);
    let r = [origin[0] + w[0], origin[1] + w[1], w[2], w[3]];
    if !draw.sprite("mekanism:tab/warning_info_right", [0.0, 0.0, 26.0, 26.0], r, None) {
        draw.fill(r, 0xFF_FF_DD_4F);
    }
}

/// The warning tab's tooltip: "Issues:" then each warning's line (`gui.mekanism.issues.<key>`).
pub fn warning_tooltip(host: &dyn mod_api::ClientHost, at: [f32; 2], width: f32, warnings: &[&str]) -> Vec<String> {
    if warnings.is_empty() || !crate::mb_screen::inside(at, warning_rect(width)) {
        return Vec::new();
    }
    let mut out = vec![crate::mb_screen::tr(host, "gui.mekanism.issues", &[])];
    out.extend(warnings.iter().map(|w| crate::mb_screen::tr(host, &format!("gui.mekanism.issues.{w}"), &[])));
    out
}

/// The shadow around a floating window (`GuiWindow`), drawn before it.
pub fn shadow(draw: &mut dyn DrawContext, [x, y, w, h]: [f32; 4]) {
    sliced_tinted(draw, "mekanism:shadow", [9.0, 9.0], 3.0, [x - 3.0, y - 3.0, w + 6.0, h + 6.0], Some(0xBF_FF_FF_FF));
}

/// Over a window without the focus (`GuiWindow.renderBlur`).
pub fn blur(draw: &mut dyn DrawContext, rect: [f32; 4]) {
    sliced_tinted(draw, "mekanism:blur", [9.0, 9.0], 4.0, rect, Some(0x4C_FF_FF_FF));
}

/// A Mekanism window's panel (`GuiWindow`): the base nine-slice.
pub fn window(draw: &mut dyn DrawContext, rect: [f32; 4]) {
    if !sliced(draw, "mekanism:base", [16.0, 16.0], 4.0, rect) {
        draw.fill(rect, 0xFF_C6_C6_C6);
    }
}

/// `GuiWindow.extractElementRenderState`: a window's shadow, 3 pixels larger, and its panel.
pub fn floating_window(draw: &mut dyn DrawContext, rect: [f32; 4]) {
    let [x, y, w, h] = rect;
    draw.gui_nine_slice("mekanism:shadow", [x - 3.0, y - 3.0, w + 6.0, h + 6.0], 0xBF_FF_FF_FF);
    window(draw, rect);
}

/// `GuiWindow.renderBlur`: over a window that lies under another.
pub fn window_blur(draw: &mut dyn DrawContext, rect: [f32; 4]) {
    draw.gui_nine_slice("mekanism:blur", rect, 0x4C_FF_FF_FF);
}

/// `MekanismButton` with `label`; `lit` while the mouse is on it or it has the keyboard's focus.
pub fn text_button(draw: &mut dyn DrawContext, rect: [f32; 4], label: &str, active: bool, lit: bool) {
    if active && lit {
        draw.gui_nine_slice("mekanism:button_focus", rect, 0xFF_FF_FF_FF);
        crate::widgets::button_label(draw, rect, label, 0xFF_FF_FF_FF);
    } else {
        crate::miner_config::text_button(draw, rect, label, active);
    }
}

/// `MekanismButton.closeButton` at `rect`, lit as [`text_button`].
pub fn close_button(draw: &mut dyn DrawContext, rect: [f32; 4], lit: bool) {
    if lit {
        draw.gui_nine_slice("mekanism:button_focus", rect, 0xFF_FF_FF_FF);
    }
    if !draw.sprite("mekanism:button/close", [0.0, 0.0, 12.0, 12.0], rect, None) {
        draw.text("x", [rect[0] + 1.0, rect[1]], TEXT, false);
    }
}

/// `AbstractWidget.playDownSound`: a button's click.
pub fn click_sound(host: &dyn mod_api::ClientHost) {
    let _ = host.play_local_sound(&mod_api::SoundPlay::ui("minecraft:ui.button.click").with_volume(0.25), 0);
}

/// The next control the Tab key goes to (`ContainerEventHandler.handleTabNavigation`): the one
/// after `now` of `count`, or before it with `back`, round the ends.
pub fn next_focus(count: usize, now: Option<usize>, back: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match (now, back) {
        (Some(i), false) if i < last => i + 1,
        (_, false) => 0,
        (Some(i), true) if i > 0 => i - 1,
        (_, true) => last,
    })
}

/// `KeyEvent.isSelection`: the keys that press the focused button.
pub fn is_selection(key: &str) -> bool {
    matches!(key, "key.keyboard.enter" | "key.keyboard.keypad.enter" | "key.keyboard.space")
}

/// A slot frame (`GuiSlot`) whose item is drawn at `at` (its top left).
pub fn slot_frame(draw: &mut dyn DrawContext, at: [f32; 2], kind: SlotKind) {
    let dst = [at[0] - 1.0, at[1] - 1.0, 18.0, 18.0];
    if !draw.sprite(kind.sprite(), [0.0, 0.0, 18.0, 18.0], dst, None) {
        draw.fill(dst, 0xFF_8B_8B_8B);
    }
}

/// A `GuiSideHolder` with a slot in it: the side holder `rect`, on the screen's left edge
/// (`left`) or right.
pub fn slot_holder(draw: &mut dyn DrawContext, rect: [f32; 4], left: bool) {
    let holder = if left { "mekanism:holder_left" } else { "mekanism:holder_right" };
    if !sliced_tinted(draw, holder, [26.0, 9.0], 4.0, rect, None) {
        draw.fill(rect, 0xFF_C6_C6_C6);
    }
}

/// Mekanism's armour side bar: the player's armour (head to feet) and off-hand slots beside a
/// screen (`ContainerBuilder.armorSideBar(x, y, 0)`, the off hand right under the boots) in a
/// white `GuiSideHolder` (`TAB_ARMOR_SLOTS`). The menu declares `player_equipment`.
pub struct ArmorBar {
    /// The helmet slot's item position.
    pub slots: [f32; 2],
    /// The holder, 26 × 98.
    pub holder: [f32; 2],
    pub left: bool,
}

/// Generators (`armorSideBar(-20, 11, 0)`, holder -26,6).
pub const ARMOR_GENERATOR: ArmorBar = ArmorBar { slots: [-20.0, 11.0], holder: [-26.0, 6.0], left: true };
/// Tanks and the dynamic tank (`armorSideBar()`: -20, 67; `armorHolder` -26,62).
pub const ARMOR_TANK: ArmorBar = ArmorBar { slots: [-20.0, 67.0], holder: [-26.0, 62.0], left: true };
/// The induction matrix (-20, 41; holder -26,36).
pub const ARMOR_MATRIX: ArmorBar = ArmorBar { slots: [-20.0, 41.0], holder: [-26.0, 36.0], left: true };
/// Energy cubes (180, 41; holder on the right at 176,36).
pub const ARMOR_CUBE: ArmorBar = ArmorBar { slots: [180.0, 41.0], holder: [176.0, 36.0], left: false };

impl ArmorBar {
    /// Places the equipment slots on the screens of `menu`.
    pub fn declare(&self, r: &mut dyn mod_api::Registrar, menu: &str) {
        let [x, y] = self.slots;
        r.menu_screen_extras(menu, mod_api::ScreenExtras::new().equipment([x, y], [x, y + 4.0 * 18.0]));
    }

    /// Draws the holder and its five slot frames.
    pub fn draw(&self, draw: &mut dyn DrawContext, origin: [f32; 2]) {
        slot_holder(draw, [origin[0] + self.holder[0], origin[1] + self.holder[1], 26.0, 98.0], self.left);
        for i in 0..5 {
            slot_frame(draw, [origin[0] + self.slots[0], origin[1] + self.slots[1] + 18.0 * i as f32], SlotKind::Normal);
        }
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

/// `IFancyFontRenderer.getOverflowedBy`: how far a text `over` pixels too long is scrolled
/// `seconds` after its screen opened.
pub fn overflowed(over: f64, seconds: f64) -> f64 {
    /// `ActiveTextCollector.PERIOD_PER_SCROLLED_PIXEL` and `MIN_SCROLL_PERIOD`.
    const PERIOD: [f64; 2] = [0.5, 3.0];
    let period = (over * PERIOD[0]).max(PERIOD[1]);
    let speed = -(std::f64::consts::TAU * seconds / period).cos();
    ((std::f64::consts::FRAC_PI_2 * speed).sin() / 2.0 + 0.5) * over
}

thread_local! {
    /// When the screen first drew a text that scrolls (`getTimeOpened`).
    static OPENED: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// Seconds since the open screen first asked.
pub fn seconds_open() -> f64 {
    OPENED.with(|o| {
        let at = o.get().unwrap_or_else(std::time::Instant::now);
        o.set(Some(at));
        at.elapsed().as_secs_f64()
    })
}

/// A screen closed: the next one's texts start over.
pub fn closed() {
    OPENED.with(|o| o.set(None));
}

/// `drawScrollingString`: `text` at `at`, scrolling to and fro in `width` when it is longer.
pub fn scroll_text(draw: &mut dyn DrawContext, text: &str, at: [f32; 2], width: f32, color: u32, scale: f32) {
    let over = draw.text_width(text) * scale - width;
    if over <= 0.0 {
        draw.text_scaled(text, at, color, false, scale);
        return;
    }
    let x = at[0] - overflowed(f64::from(over), seconds_open()) as f32;
    let clipped = draw.push_clip([at[0], at[1] - 1.0, width, 10.0 * scale + 1.0]).is_ok();
    draw.text_scaled(text, [x, at[1]], color, false, scale);
    if clipped {
        let _ = draw.pop_clip();
    }
}

/// [`scroll_text`] of runs in their own colours, at the text's own size.
pub fn scroll_runs(draw: &mut dyn DrawContext, runs: &[(String, u32)], at: [f32; 2], width: f32) {
    let over = runs.iter().map(|(t, _)| draw.text_width(t)).sum::<f32>() - width;
    let clipped = over > 0.0 && draw.push_clip([at[0], at[1] - 1.0, width, 11.0]).is_ok();
    let mut x = at[0] - if over > 0.0 { overflowed(f64::from(over), seconds_open()) as f32 } else { 0.0 };
    for (text, color) in runs {
        draw.text(text, [x, at[1]], *color, false);
        x += draw.text_width(text);
    }
    if clipped {
        let _ = draw.pop_clip();
    }
}

/// A button in a colour of its own (`blitColor`).
pub fn tinted_button(draw: &mut dyn DrawContext, rect: [f32; 4], tint: u32) {
    if !sliced_tinted(draw, "mekanism:button", [200.0, 20.0], 2.0, rect, Some(tint)) {
        draw.fill(rect, tint);
    }
}

/// `GuiDigitalSwitch`, 15 × 17 at `at`: on above off, the state's half lit.
pub fn digital_switch(host: &dyn mod_api::ClientHost, draw: &mut dyn DrawContext, at: [f32; 2], on: bool) {
    for (i, (lit, key)) in [(on, "boolean.mekanism.on"), (!on, "boolean.mekanism.off")].into_iter().enumerate() {
        let r = [at[0], at[1] + 9.0 * i as f32, 15.0, 8.0];
        draw.sprite(if lit { "mekanism:switch/selected" } else { "mekanism:switch/unselected" }, [0.0, 0.0, 15.0, 8.0], r, None);
        let label = crate::mb_screen::tr(host, key, &[]);
        let w = draw.text_width(&label) * 0.6;
        draw.text_scaled(&label, [r[0] + (15.0 - w) / 2.0, r[1] + 1.8], 0xFF_10_10_10, false, 0.6);
    }
}

/// `GuiScreenSwitch`: an inner screen 22 high with `label` and a switch at its right end.
pub const SWITCH_HEIGHT: f32 = 22.0;
pub fn screen_switch(host: &dyn mod_api::ClientHost, draw: &mut dyn DrawContext, r: [f32; 4], label: &str, on: bool) {
    crate::mb_screen::inner_screen(draw, r, &[], 1.0);
    scroll_text(draw, label, [r[0] + 4.0, r[1] + 4.0], r[2] - 8.0 - 17.0, 0xFF_3C_FE_9A, 1.0);
    digital_switch(host, draw, [r[0] + r[2] - 17.0, r[1] + 2.0], on);
}
/// The switch itself in a [`screen_switch`] at `r`, what a click must hit.
pub fn switch_part(r: [f32; 4]) -> [f32; 4] {
    [r[0] + r[2] - 17.0, r[1] + 2.0, 15.0, 17.0]
}

/// The check mark at the right end of a text field (`GuiTextField.addCheckmarkButton`): as wide
/// as the field is high.
pub fn checkmark(field: [f32; 4]) -> [f32; 4] {
    [field[0] + field[2] - field[3], field[1], field[3], field[3]]
}
/// Draws it, `digital` or as a plain button, lit while there is something to enter.
pub fn draw_checkmark(draw: &mut dyn DrawContext, field: [f32; 4], digital: bool, active: bool) {
    let r = checkmark(field);
    if digital {
        let frame = if active { "mekanism:button_digital" } else { "mekanism:button_digital_inactive" };
        sliced(draw, frame, [3.0, 3.0], 1.0, r);
        whole(draw, "mekanism:button/checkmark_digital", r, None);
    } else {
        image_button(draw, r, "mekanism:button/checkmark", active);
    }
}

/// `GuiMekanism.renderTitleText` / `renderTitleTextWithOffset`: `title` centred between `span`
/// (x from the screen's left) at `y`, 4 pixels clear of each end, scrolling to and fro where it
/// is longer. Screens that draw it set `own_labels`, so Horizon draws no title of its own.
pub fn title(draw: &mut dyn DrawContext, origin: [f32; 2], title: &str, span: [f32; 2], y: f32) {
    let room = (span[1] - span[0] - 8.0).max(1.0);
    let w = draw.text_width(title).min(room);
    scroll_text(draw, title, [origin[0] + (span[0] + span[1] - w) / 2.0, origin[1] + y], room, TEXT, 1.0);
}

/// `GuiMekanism.renderInventoryText`: the player inventory's label (`container.inventory`) at
/// `at` (`inventoryLabelX`, `inventoryLabelY`: 8 and `imageHeight - 94` unless the screen moves it).
pub fn inventory_label(draw: &mut dyn DrawContext, origin: [f32; 2], label: &str, at: [f32; 2]) {
    draw.text(label, [origin[0] + at[0], origin[1] + at[1]], TEXT, false);
}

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
/// Its tooltip is the fill as a percentage until the screen gives the joules with [`retip`].
pub fn power_bar(draw: &mut dyn DrawContext, rect: [f32; 4], fraction: f32) {
    hover(rect, Tip::EnergyPercent(fraction));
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

/// A framed horizontal bar (`GuiBar`, e.g. `GuiChemicalBar`) filling from the left with `argb`.
pub fn horizontal_bar(draw: &mut dyn DrawContext, rect: [f32; 4], fraction: f32, argb: u32) {
    horizontal_bar_of(draw, rect, fraction, argb, Fill::Plain);
}

/// [`horizontal_bar`] drawing what it holds with its texture (`GuiChemicalBar`).
pub fn horizontal_bar_of(draw: &mut dyn DrawContext, rect: [f32; 4], fraction: f32, argb: u32, fill: Fill<'_>) {
    let [x, y, w, h] = rect;
    if !sliced(draw, "mekanism:bar/base", [5.0, 5.0], 1.0, rect) {
        draw.fill(rect, 0xFF_37_37_37);
    }
    let filled = ((w - 2.0) * fraction.clamp(0.0, 1.0)).round();
    if filled > 0.0 {
        fill_with(draw, [x + 1.0, y + 1.0, filled, h - 2.0], fill, argb);
    }
}

/// A framed vertical `GuiChemicalBar`, `rect` with its frame, filling from the bottom. A click
/// or a tooltip finds it as it does a gauge ([`tank`], [`retip`]); with `warning` the empty part
/// is striped ([`bar_warning`]).
pub fn chemical_bar(draw: &mut dyn DrawContext, rect: [f32; 4], fraction: f32, argb: u32, fill: Fill<'_>, warning: bool) {
    GAUGE.with(|g| g.set(Some(rect)));
    hover(rect, Tip::Fill(fraction));
    let [x, y, w, h] = rect;
    if !sliced(draw, "mekanism:bar/base", [5.0, 5.0], 1.0, rect) {
        draw.fill(rect, 0xFF_37_37_37);
    }
    if warning {
        bar_warning(draw, rect, fraction);
    }
    let filled = ((h - 2.0) * fraction.clamp(0.0, 1.0)).round();
    if filled > 0.0 {
        fill_with(draw, [x + 1.0, y + h - 1.0 - filled, w - 2.0, filled], fill, argb);
    }
}

/// `GuiDigitalBar`: the QIO's green bar, `rect` with its frame.
pub fn digital_bar(draw: &mut dyn DrawContext, rect: [f32; 4], fraction: f32) {
    let [x, y, w, h] = rect;
    if !sliced(draw, "mekanism:bar/digital", [5.0, 5.0], 1.0, rect) {
        draw.fill(rect, 0xFF1E_4632);
    }
    let filled = ((w - 2.0) * fraction.clamp(0.0, 1.0)).round();
    let inner = [x + 1.0, y + 1.0, filled, h - 2.0];
    if filled > 0.0 && !draw.sprite("mekanism:bar/digital_internal", [0.0, 0.0, 1.0, 1.0], inner, None) {
        draw.fill(inner, 0xFF_3C_FE_9A);
    }
}

/// What a hovered gauge, bar or progress arrow says (`getTooltip` of Mekanism's widgets),
/// worked out when the tooltip shows, where the host translates.
#[derive(Clone, Debug, PartialEq)]
pub enum Tip {
    /// `GuiVerticalPowerBar` / `GuiEnergyGauge`: stored / capacity in joules (`EnergyDisplay`).
    Energy(u64, u64),
    /// A held item's energy in joules, without its capacity.
    Stored(u64),
    /// A power bar whose screen gave only its fill.
    EnergyPercent(f32),
    /// A gauge whose screen gave only its fill.
    Fill(f32),
    /// `GuiFluidGauge` / `GuiChemicalGauge`: the amount in mB, with the contents' lang key
    /// when the screen knows it.
    Amount { key: Option<String>, amount: u64 },
    /// `GuiProgress`: how far the recipe is.
    Progress(f32),
}

/// Hover areas drawn this frame (absolute) and last frame's (from the screen's top left).
type Hovers = (Vec<([f32; 4], Tip)>, Vec<([f32; 4], Tip)>);
/// Tank gauges drawn this frame and last frame's (absolute), with the tank each shows.
type Tanks = (Vec<([f32; 4], u8)>, Vec<([f32; 4], u8)>);

thread_local! {
    /// The tank gauges of this frame and the last.
    static TANKS: std::cell::RefCell<Tanks> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
    /// The gauge drawn last.
    static GAUGE: std::cell::Cell<Option<[f32; 4]>> = const { std::cell::Cell::new(None) };
    /// What the gauges, bars and progress arrows drawn this frame say when hovered.
    static HOVERS: std::cell::RefCell<Hovers> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

/// Adds a hover area at `rect` (absolute, as drawn) for this frame.
pub fn hover(rect: [f32; 4], tip: Tip) {
    HOVERS.with(|h| h.borrow_mut().0.push((rect, tip)));
}

/// Gives the element drawn last its real tooltip (e.g. the amount after [`gauge`]).
pub fn retip(tip: Tip) {
    HOVERS.with(|h| {
        if let Some(last) = h.borrow_mut().0.last_mut() {
            last.1 = tip;
        }
    });
}

/// The frame is drawn, on a screen whose top left is `origin`: its gauges are the ones clicks
/// find, and its hover areas the ones tooltips find, until the next.
pub fn frame_done(origin: [f32; 2]) {
    TANKS.with(|t| {
        let mut t = t.borrow_mut();
        t.1 = std::mem::take(&mut t.0);
    });
    HOVERS.with(|h| {
        let mut h = h.borrow_mut();
        let drawn = std::mem::take(&mut h.0);
        h.1 = drawn.into_iter().map(|(r, t)| ([r[0] - origin[0], r[1] - origin[1], r[2], r[3]], t)).collect();
    });
}

/// The tip under `at` (from the screen's top left) on the last frame, the topmost first.
pub fn tip_at(at: [f32; 2]) -> Option<Tip> {
    HOVERS.with(|h| h.borrow().1.iter().rev().find(|(r, _)| at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]).map(|(_, t)| t.clone()))
}

/// A tip's lines, in Mekanism's words.
pub fn tip_lines(host: &dyn mod_api::ClientHost, tip: &Tip) -> Vec<String> {
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let percent = |f: f32| tr("generic.mekanism.percent", &[&format!("{}", (f.clamp(0.0, 1.0) * 100.0).round() as u32)]);
    match tip {
        Tip::Energy(0, _) | Tip::Amount { amount: 0, .. } => vec![tr("gui.mekanism.empty", &[])],
        Tip::Fill(f) if *f <= 0.0 => vec![tr("gui.mekanism.empty", &[])],
        Tip::Energy(stored, capacity) => vec![tr("generic.mekanism.fraction", &[&crate::mb_screen::joules(*stored), &crate::mb_screen::joules(*capacity)])],
        Tip::Stored(stored) => vec![crate::mb_screen::joules(*stored)],
        Tip::EnergyPercent(f) => vec![tr("gui.mekanism.energy", &[&percent(*f)])],
        Tip::Fill(f) => vec![tr("gui.mekanism.storing", &[&percent(*f)])],
        Tip::Amount { key, amount } => {
            let n = crate::mb_screen::format(*amount);
            vec![match key {
                Some(k) => tr("generic.mekanism.stored.mb", &[&tr(k, &[]), &n]),
                None => tr("generic.mekanism.mb", &[&n]),
            }]
        }
        Tip::Progress(f) => vec![tr("gui.mekanism.progress", &[&percent(*f)])],
    }
}

/// For a screen's `screen_tooltip`: the hovered gauge's, bar's or progress arrow's lines, when
/// nothing else (a tab, a button) gave lines first.
pub fn screen_tooltip(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
    if !event.lines.is_empty() {
        return;
    }
    if let Some(tip) = tip_at(event.at) {
        event.lines.extend(tip_lines(host, &tip));
    }
}

/// Says which of the block's tanks the gauge drawn last shows (`GuiTankGauge`'s container
/// index), as `dropper::act_on` counts them.
pub fn tank(tank: u8) {
    if let Some(r) = GAUGE.with(std::cell::Cell::get) {
        TANKS.with(|t| t.borrow_mut().0.push((r, tank)));
    }
}

/// [`tank`] for a bar drawn at `rect` (`GuiTankBar`).
pub fn tank_bar(rect: [f32; 4], tank: u8) {
    TANKS.with(|t| t.borrow_mut().0.push((rect, tank)));
}

/// The tank of the gauge at `at` on the last frame; `None` off the gauges and on those that
/// show no tank (energy, heat).
pub fn tank_at(at: [f32; 2]) -> Option<u8> {
    TANKS.with(|t| t.borrow().1.iter().find(|(r, _)| at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]).map(|(_, n)| *n))
}

/// What a gauge holds, which picks the texture its fill is drawn with (`GuiGauge.getIcon`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill<'a> {
    /// A flat colour (what no texture stands for: heat, plasma).
    Plain,
    /// A fluid by id: its still sprite tinted with its colour (`GuiFluidGauge`).
    Fluid(&'a str),
    /// A chemical by id: its texture (`Chemical.icon`) tinted with its colour (`GuiChemicalGauge`).
    Chemical(&'a str),
    /// Energy: `mek_liquid/energy`, untinted (`GuiEnergyGauge`).
    Energy,
}

impl Fill<'static> {
    /// What a screen's resource index ([`crate::chemical::resource_index`]) stands for.
    pub fn of_resource(index: i32, chemical: bool) -> Self {
        match crate::chemical::resource_at(index) {
            Some(id) if chemical => Fill::Chemical(id),
            Some(id) => Fill::Fluid(id),
            None => Fill::Plain,
        }
    }
}

/// The GUI sprite a gauge tiles for energy (`MekanismRenderer.ENERGY_ICON_LOCATION`).
pub const ENERGY_SPRITE: &str = "mekanism:chemical/mek_liquid/energy";

/// `GuiUtils.drawTiledSprite` with `TilingDirection.UP_RIGHT`: 16-pixel tiles of `sprite` from the
/// bottom left of `rect`, the top row and right column cut. False when there is no such sprite.
fn tiled(draw: &mut dyn DrawContext, sprite: &str, rect: [f32; 4], tint: Option<u32>) -> bool {
    let [x, y, w, h] = rect;
    let mut row = 0.0;
    while row < h {
        let th = (h - row).min(16.0);
        let ty = y + h - row - th;
        let mut col = 0.0;
        while col < w {
            let tw = (w - col).min(16.0);
            // The cut top row shows the tile's lower part, as the tiling's shift does.
            if !draw.sprite(sprite, [0.0, 16.0 - th, tw, th], [x + col, ty, tw, th], tint) {
                return false;
            }
            col += 16.0;
        }
        row += 16.0;
    }
    true
}

/// [`Fill`]'s texture over `rect`; false when it has none (a plain fill, or a missing sprite).
fn textured(draw: &mut dyn DrawContext, fill: Fill<'_>, rect: [f32; 4], argb: u32) -> bool {
    match fill {
        Fill::Plain => false,
        Fill::Energy => tiled(draw, ENERGY_SPRITE, rect, None),
        Fill::Chemical(id) => tiled(draw, &crate::chemical::gui_sprite(crate::chemical::icon(id)), rect, Some(argb)),
        Fill::Fluid(id) => {
            // The game draws a fluid's own sprite in its colour; cut to the filled part.
            if draw.push_clip(rect).is_err() {
                return false;
            }
            let [x, y, w, h] = rect;
            let mut row = 0.0;
            while row < h {
                let mut col = 0.0;
                while col < w {
                    draw.fluid(id, [x + col, y + h - row - 16.0], 16.0);
                    col += 16.0;
                }
                row += 16.0;
            }
            let _ = draw.pop_clip();
            true
        }
    }
}

/// `rect` filled with what `fill` holds, its texture tinted with `argb` (a bar's or gauge's
/// filled part), else flat `argb`.
pub fn fill_with(draw: &mut dyn DrawContext, rect: [f32; 4], fill: Fill<'_>, argb: u32) {
    let argb = 0xFF00_0000 | (argb & 0x00FF_FFFF);
    if !textured(draw, fill, rect, argb) {
        draw.fill(rect, argb);
    }
}

/// A Mekanism gauge (`GuiGauge`) filling from the bottom, its scale lines over it. It draws what
/// it holds with its texture (`fill`), as Mekanism's gauges do: the fluid's or chemical's sprite
/// tinted with `argb`, energy's own; a flat `argb` without one. Its tooltip is the fill until
/// the screen gives the amount with [`retip`].
pub fn gauge_of(draw: &mut dyn DrawContext, rect: [f32; 4], fraction: f32, argb: u32, fill: Fill<'_>) {
    gauge_warned(draw, rect, fraction, argb, fill, false);
}

/// [`gauge_of`] with `GuiGauge`'s warning: the striped background behind the contents, and
/// over them once the gauge is all but full.
pub fn gauge_warned(draw: &mut dyn DrawContext, rect: [f32; 4], fraction: f32, argb: u32, fill: Fill<'_>, warning: bool) {
    GAUGE.with(|g| g.set(Some(rect)));
    hover(rect, Tip::Fill(fraction));
    let [x, y, w, h] = rect;
    if !sliced(draw, "mekanism:gauge/normal", [5.0, 5.0], 2.0, rect) {
        draw.fill(rect, 0xFF_37_37_37);
    }
    let inner = h - 2.0;
    let filled = (inner * fraction.clamp(0.0, 1.0)).round();
    let inside = [x + 1.0, y + 1.0, w - 2.0, inner];
    if warning {
        tiled(draw, "mekanism:warning_background", inside, None);
    }
    if filled > 0.0 {
        fill_with(draw, [x + 1.0, y + 1.0 + inner - filled, w - 2.0, filled], fill, argb);
    }
    if warning && filled / inner > 0.98 {
        tiled(draw, "mekanism:warning", inside, None);
    }
    // `GaugeType`'s overlay by size: WIDE, MEDIUM, SMALL_MED, SMALL, else STANDARD.
    let overlay = match (w as i32, h as i32) {
        (66, _) => ("mekanism:gauge/overlay/wide", [64.0, 48.0]),
        (w, _) if w > 18 => ("mekanism:gauge/overlay/medium", [32.0, 58.0]),
        (_, 48) => ("mekanism:gauge/overlay/small_med", [16.0, 46.0]),
        (_, 30) => ("mekanism:gauge/overlay/small", [16.0, 28.0]),
        _ => ("mekanism:gauge/overlay/standard", [16.0, 58.0]),
    };
    draw.sprite(overlay.0, [0.0, 0.0, overlay.1[0], overlay.1[1]], [x + 1.0, y + 1.0, w - 2.0, h - 2.0], None);
}

/// A `GuiProgress` of `ProgressType` `kind` (its sprite folder) at `at`: the empty sprite, then
/// the full one blending from `from` to `to` over the whole arrow (`GuiProgress.colored`), a
/// column of pixels at a time; an arrow pointing left starts at its right end.
pub fn progress_colored(draw: &mut dyn DrawContext, kind: &str, at: [f32; 2], fraction: f32, from: u32, to: u32) {
    progress_of(draw, kind, at, 0.0);
    let f = fraction.clamp(0.0, 1.0);
    retip(Tip::Progress(f));
    let w: f32 = if kind.starts_with("small") { 28.0 } else { 48.0 };
    let left = kind.ends_with("_left");
    for i in 0..(w * f).round() as i32 {
        let i = i as f32;
        let sx = if left { w - 1.0 - i } else { i };
        let tint = lerp_argb(i / (w - 1.0), from, to);
        draw.sprite(&format!("mekanism:progress/{kind}/full"), [sx, 0.0, 1.0, 8.0], [at[0] + sx, at[1], 1.0, 8.0], Some(tint));
    }
}

/// `GuiProgress` with its warning on: `ProgressType`'s warning sprite over the whole arrow; the
/// tooltip keeps the real `fraction`.
pub fn progress_warned(draw: &mut dyn DrawContext, kind: &str, at: [f32; 2], fraction: f32) {
    progress_of(draw, kind, at, 0.0);
    retip(Tip::Progress(fraction.clamp(0.0, 1.0)));
    let [w, h] = progress_size(kind);
    draw.sprite(&format!("mekanism:progress/{kind}/warning"), [0.0, 0.0, w, h], [at[0], at[1], w, h], None);
}

/// `ProgressType`'s width and height by its sprite folder.
fn progress_size(kind: &str) -> [f32; 2] {
    match kind {
        "large_right" | "large_left" => [48.0, 8.0],
        "tall_right" => [20.0, 15.0],
        "right" => [32.0, 8.0],
        "small_right" | "small_left" => [28.0, 8.0],
        "bidirectional" => [16.0, 6.0],
        _ => [25.0, 9.0],
    }
}

/// `ARGB.srgbLerp`: each channel on its own.
pub fn lerp_argb(t: f32, from: u32, to: u32) -> u32 {
    [24, 16, 8, 0].into_iter().fold(0, |out, s| {
        let (a, b) = ((from >> s & 0xFF) as f32, (to >> s & 0xFF) as f32);
        out | (((a + (b - a) * t.clamp(0.0, 1.0)).round() as u32) << s)
    })
}

/// `GuiBar`'s warning: the striped background in the part of the bar `rect` that `fraction`
/// leaves empty (filling upwards when taller than wide, else to the right).
pub fn bar_warning(draw: &mut dyn DrawContext, rect: [f32; 4], fraction: f32) {
    let [x, y, w, h] = rect;
    let f = 1.0 - fraction.clamp(0.0, 1.0);
    let empty = if h > w {
        [x + 1.0, y + 1.0, w - 2.0, ((h - 2.0) * f).round()]
    } else {
        let wide = ((w - 2.0) * f).round();
        [x + w - 1.0 - wide, y + 1.0, wide, h - 2.0]
    };
    if empty[2] > 0.0 && empty[3] > 0.0 {
        tiled(draw, "mekanism:warning_background", empty, None);
    }
}

/// A `GuiProgress` of `ProgressType` `kind` (its sprite folder) at `at`: the empty sprite, then
/// the full one cut to `fraction`, from the right for the left-pointing kinds.
pub fn progress_of(draw: &mut dyn DrawContext, kind: &str, at: [f32; 2], fraction: f32) {
    let [w, h] = progress_size(kind);
    let [x, y] = at;
    let f = fraction.clamp(0.0, 1.0);
    hover([x, y, w, h], Tip::Progress(f));
    if !draw.sprite(&format!("mekanism:progress/{kind}/empty"), [0.0, 0.0, w, h], [x, y, w, h], None) {
        draw.fill([x, y, w, h], 0xFF_37_37_37);
    }
    let filled = (w * f).round();
    if filled <= 0.0 {
        return;
    }
    let left = kind.ends_with("_left");
    let sx = if left { w - filled } else { 0.0 };
    draw.sprite(&format!("mekanism:progress/{kind}/full"), [sx, 0.0, filled, h], [x + sx, y, filled, h], None);
}

/// Mekanism's progress bar (`ProgressType.BAR`, 25 × 9) filling to the right.
pub fn progress(draw: &mut dyn DrawContext, at: [f32; 2], fraction: f32) {
    let [x, y] = at;
    let f = fraction.clamp(0.0, 1.0);
    hover([x, y, 25.0, 9.0], Tip::Progress(f));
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
/// Every slot a screen shows lies in its panel (`size`, with the frame) and above the player
/// inventory (its first row at `inventory_y`), and no two overlap. A slot on a left side holder
/// ([`slot_holder`]) must stand wholly beside the panel; slots parked far off the screen are
/// left out.
pub(crate) fn assert_slots_inside(name: &str, size: [f32; 2], inventory_y: f32, slots: &[Option<[f32; 2]>]) {
    let shown: Vec<[f32; 2]> = slots.iter().flatten().copied().filter(|p| p[0] > -1000.0).collect();
    for (i, a) in shown.iter().enumerate() {
        let [x, y] = [a[0] - 1.0, a[1] - 1.0];
        let held = x >= -26.0 && x + 18.0 <= 0.0;
        assert!((held || x >= 0.0) && y >= 0.0 && x + 18.0 <= size[0] && y + 18.0 <= size[1], "{name}: the slot at {a:?} leaves the {size:?} panel");
        assert!(held || y + 18.0 <= inventory_y - 1.0, "{name}: the slot at {a:?} runs into the inventory at {inventory_y}");
        for b in &shown[i + 1..] {
            assert!((a[0] - b[0]).abs() >= 18.0 || (a[1] - b[1]).abs() >= 18.0, "{name}: {a:?} and {b:?} overlap");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_find_the_gauges_of_the_last_frame() {
        GAUGE.with(|g| g.set(Some([100.0, 50.0, 16.0, 58.0])));
        tank(3);
        GAUGE.with(|g| g.set(Some([130.0, 50.0, 16.0, 58.0])));
        assert_eq!(tank_at([105.0, 60.0]), None, "not until the frame is done");
        frame_done([0.0, 0.0]);
        assert_eq!(tank_at([105.0, 60.0]), Some(3));
        assert_eq!(tank_at([135.0, 60.0]), None, "an energy gauge has no tank");
        assert_eq!(tank_at([99.0, 60.0]), None);
        assert_eq!(tank_at([105.0, 108.0]), None);
        frame_done([0.0, 0.0]);
        assert_eq!(tank_at([105.0, 60.0]), None, "a frame without it forgets it");
    }

    #[test]
    fn tooltips_find_what_the_last_frame_drew_from_the_screens_top_left() {
        // The power bar at (164, 16) of a screen drawn at (100, 40), then given its joules.
        hover([264.0, 56.0, 6.0, 54.0], Tip::EnergyPercent(0.5));
        retip(Tip::Energy(1000, 2000));
        hover([186.0, 78.0, 25.0, 9.0], Tip::Progress(0.25));
        assert_eq!(tip_at([166.0, 30.0]), None, "not until the frame is done");
        frame_done([100.0, 40.0]);
        assert_eq!(tip_at([166.0, 30.0]), Some(Tip::Energy(1000, 2000)));
        assert_eq!(tip_at([90.0, 42.0]), Some(Tip::Progress(0.25)));
        assert_eq!(tip_at([163.0, 30.0]), None);
        assert_eq!(tip_at([166.0, 70.0]), None);
        frame_done([100.0, 40.0]);
        assert_eq!(tip_at([166.0, 30.0]), None, "a frame without it forgets it");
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

    /// Records sprite draws.
    #[derive(Default)]
    struct Sprites(Vec<SpriteDraw>);

    /// A sprite draw: name, source, destination, tint.
    type SpriteDraw = (String, [f32; 4], [f32; 4], Option<u32>);

    impl DrawContext for Sprites {
        fn sprite(&mut self, name: &str, src: [f32; 4], dst: [f32; 4], tint: Option<u32>) -> bool {
            self.0.push((name.to_owned(), src, dst, tint));
            true
        }
        fn fill(&mut self, _: [f32; 4], _: u32) {}
    }

    /// A chemical gauge tiles the chemical's texture from the bottom, tinted, the top row cut to
    /// its lower part (`TilingDirection.UP_RIGHT`); energy draws its own sprite untinted.
    #[test]
    fn gauges_tile_their_contents_texture_from_the_bottom() {
        let mut d = Sprites::default();
        // A standard 18 × 60 gauge, half full: 29 of its 58 inner rows.
        gauge_of(&mut d, [0.0, 0.0, 18.0, 60.0], 0.5, 0xFF11_2233, Fill::Chemical("mekanism:hydrogen"));
        let tiles: Vec<_> = d.0.iter().filter(|(n, ..)| n.starts_with("mekanism:chemical/")).collect();
        assert_eq!(tiles.len(), 2, "{:?}", d.0);
        assert_eq!(tiles[0].0, "mekanism:chemical/mek_liquid/liquid");
        assert_eq!(tiles[0].2, [1.0, 43.0, 16.0, 16.0]);
        assert_eq!(tiles[1].1, [0.0, 3.0, 16.0, 13.0]);
        assert_eq!(tiles[1].2, [1.0, 30.0, 16.0, 13.0]);
        assert_eq!(tiles[0].3, Some(0xFF11_2233));
        let mut d = Sprites::default();
        gauge_of(&mut d, [0.0, 0.0, 18.0, 60.0], 1.0, 0xFF3C_FE9A, Fill::Energy);
        assert!(d.0.iter().any(|(n, _, _, t)| n == ENERGY_SPRITE && t.is_none()));
    }

    /// Records text draws; every character is 6 pixels wide.
    #[derive(Default)]
    struct Texts(Vec<(String, [f32; 2], f32)>);

    impl DrawContext for Texts {
        fn text(&mut self, text: &str, at: [f32; 2], _: u32, _: bool) {
            self.0.push((text.to_owned(), at, 1.0));
        }
        fn text_scaled(&mut self, text: &str, at: [f32; 2], _: u32, _: bool, scale: f32) {
            self.0.push((text.to_owned(), at, scale));
        }
        fn text_width(&self, text: &str) -> f32 {
            6.0 * text.chars().count() as f32
        }
        fn push_clip(&mut self, r: [f32; 4]) -> Result<(), mod_api::GuiClipRefusal> {
            self.0.push(("clip".into(), [r[0], r[2]], 0.0));
            Ok(())
        }
        fn pop_clip(&mut self) -> Result<(), mod_api::GuiClipRefusal> {
            Ok(())
        }
    }

    #[test]
    fn long_texts_scroll_to_and_fro() {
        assert!(overflowed(72.0, 0.0).abs() < 1e-9, "from the start");
        // 36 s for 72 pixels: at the end halfway through.
        assert!((overflowed(72.0, 18.0) - 72.0).abs() < 1e-9);
        assert!((overflowed(72.0, 9.0) - 36.0).abs() < 1e-9);
        assert!((overflowed(2.0, 1.5) - 2.0).abs() < 1e-9, "3 s at least");
    }

    #[test]
    fn titles_are_centred_once_and_scroll_when_too_long() {
        let mut d = Texts::default();
        title(&mut d, [100.0, 50.0], "Energy Cube", [0.0, 176.0], 6.0);
        assert_eq!(d.0, vec![("Energy Cube".to_owned(), [100.0 + (176.0 - 66.0) / 2.0, 56.0], 1.0)]);
        // Too long for 24..176 less 4 each side: cut to those 144 pixels, from its start at first.
        let mut d = Texts::default();
        title(&mut d, [0.0, 0.0], &"x".repeat(36), [24.0, 176.0], 6.0);
        assert_eq!(d.0[0], ("clip".to_owned(), [28.0, 144.0], 0.0));
        assert!((d.0[1].1[0] - 28.0).abs() < 0.5 && d.0[1].2 == 1.0, "{:?}", d.0);
        let mut d = Texts::default();
        inventory_label(&mut d, [10.0, 20.0], "Inventory", [8.0, 72.0]);
        assert_eq!(d.0, vec![("Inventory".to_owned(), [18.0, 92.0], 1.0)]);
    }

    /// Every `Screen` this mod declares sets `own_labels` and its file draws a title and the
    /// inventory label: with Horizon's labels on too, each screen showed its title and
    /// "Inventory" twice (task #101).
    #[test]
    fn every_screen_draws_its_own_labels_and_horizon_none() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut screens = 0;
        for entry in std::fs::read_dir(&src).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let file = path.file_name().unwrap().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&path).unwrap();
            let mut declared = false;
            for (at, _) in text.match_indices("Screen {") {
                let before = &text[..at];
                // A struct literal, not `struct Screen {` or `impl … for Screen {`.
                let line_start = before.rfind('\n').map_or(0, |i| i + 1);
                let line = &text[line_start..at];
                if line.contains("struct") || line.contains("impl") || line.contains("fn ") || line.contains("->") {
                    continue;
                }
                let mut depth = 0;
                let mut end = at;
                for (i, c) in text[at..].char_indices() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                end = at + i;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                let body = &text[at..end];
                if !body.contains("inventory_y") {
                    continue;
                }
                screens += 1;
                declared = true;
                assert!(body.contains("own_labels: true"), "{file}: a Screen without own_labels: Horizon draws a second title and inventory label: {body}");
            }
            if declared {
                let shared = ["machine_screen::draw(", "pump_screen::draw("];
                // The portable dashboard's title row holds its search field (`qio::dashboard_labels`).
                // `mb_page.rs` lays out the screens that `turbine.rs`, `fission.rs` and `fusion.rs`
                // draw, title included.
                let titled = shared.iter().any(|s| text.contains(s)) || text.contains("gui::title(") || text.contains("draw.text(&title") || file == "portable_qio.rs" || file == "mb_page.rs";
                // `GuiModuleTweaker` draws no inventory label (only `renderTitleTextWithOffset`);
                // `GuiMatrixStats` and `GuiPortableTeleporter` have no inventory.
                let labelled = shared.iter().any(|s| text.contains(s))
                    || text.contains("inventory_label(")
                    || text.contains("\"container.inventory\"")
                    || text.contains("dashboard_labels(")
                    || ["tweaker.rs", "matrix_stats.rs", "portable_teleporter.rs", "qio_select.rs", "mb_page.rs"].iter().any(|f| file == *f);
                assert!(titled, "{file} declares a screen but draws no title");
                assert!(labelled, "{file} declares a screen but draws no inventory label");
            }
        }
        assert!(screens >= 40, "found only {screens} screens: the scan missed some");
    }

    #[test]
    fn a_thin_bar_keeps_its_one_pixel_frame() {
        let parts = nine_slice([5.0, 5.0], 1.0, [0.0, 0.0, 6.0, 54.0]);
        assert_eq!(parts.len(), 9);
        assert_eq!(parts[4].1, [1.0, 1.0, 4.0, 52.0]);
    }
}
