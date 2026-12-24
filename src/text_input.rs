//! A text field in a block's screen (Mekanism's `GuiTextField`): the security desk's trusted
//! name, the quantum entangloporter's frequency. One screen is open at a time, so one field
//! state serves them all: the screen focuses it on a click, keys go to it while it has focus,
//! Enter sends the text with the block's position to the server (`mekanism:text_entry`), which
//! hands it to the block's module by menu id.

use mod_api::{ClientHost, Flow, PayloadCodec, PayloadId, Registrar, ServerHost, ToServer};
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct Field {
    menu: Option<&'static str>,
    focused: bool,
    typed: String,
    /// Where typing goes, in characters, and where the selection started (the same: none).
    cursor: usize,
    anchor: usize,
    /// The first character drawn when the text is longer than its field.
    scroll: usize,
    /// A click (or, extending the selection, a drag or shift-click) the next draw places.
    press: Option<([f32; 2], bool)>,
    /// The last click was in the field: a drag selects.
    dragging: bool,
    max: usize,
    allowed: Option<fn(char) -> bool>,
    pos: Option<[i32; 3]>,
    /// A prefix the screen adds to what is sent (e.g. the chosen public or private mode).
    prefix: String,
    pending: Option<(String, [i32; 3], String)>,
}

static FIELD: Mutex<Option<Field>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Field) -> T) -> T {
    let mut guard = FIELD.lock().unwrap();
    f(guard.get_or_insert_with(Field::default))
}

/// The screen of `menu` at `pos` is drawn: the field belongs to it from now on (a field left on
/// another screen starts empty). Returns whether it is new to this screen.
pub fn attach(menu: &'static str, pos: [i32; 3], max: usize, allowed: fn(char) -> bool) -> bool {
    with(|f| {
        let new = f.menu != Some(menu) || f.pos != Some(pos);
        if new {
            *f = Field { menu: Some(menu), pos: Some(pos), max, allowed: Some(allowed), pending: f.pending.take(), ..Default::default() };
        }
        new
    })
}

/// A screen opens anew: whatever field was there starts empty when it attaches.
pub fn reset() {
    with(|f| *f = Field { pending: f.pending.take(), ..Default::default() });
}

/// Whether the field of `menu` has a text (its checkmark button is active then).
pub fn has_text(menu: &'static str) -> bool {
    with(|f| f.menu == Some(menu) && !f.typed.is_empty())
}

/// The checkmark button (`GuiTextField.addCheckmarkButton`): as Enter, and the field keeps the
/// focus.
pub fn submit(menu: &'static str) {
    with(|f| {
        if f.menu == Some(menu) {
            f.enter();
            f.focused = true;
        }
    });
}

impl Field {
    /// Leaves the text to be sent and empties the field.
    fn enter(&mut self) {
        let text = std::mem::take(&mut self.typed);
        (self.cursor, self.anchor) = (0, 0);
        // An empty text clears a search or filter; a frequency needs a name.
        let empty_ok = !self.prefix.is_empty() && self.prefix != "public:" && self.prefix != "private:";
        if let (Some(menu), Some(pos), false) = (self.menu, self.pos, text.is_empty() && !empty_ok) {
            self.pending = Some((menu.to_owned(), pos, format!("{}{text}", self.prefix)));
        }
    }

    fn len(&self) -> usize {
        self.typed.chars().count()
    }

    /// The selected characters: from the first to after the last.
    fn selection(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    fn selected(&self) -> String {
        let (from, to) = self.selection();
        self.typed.chars().skip(from).take(to - from).collect()
    }

    /// `EditBox.insertText`: `text` in place of the selection, as far as it is allowed and fits.
    fn insert(&mut self, text: &str) {
        let (from, to) = self.selection();
        let room = self.max.saturating_sub(self.len() - (to - from));
        let new: String = text.chars().filter(|c| self.allowed.is_some_and(|ok| ok(*c))).take(room).collect();
        let head: String = self.typed.chars().take(from).collect();
        let tail: String = self.typed.chars().skip(to).collect();
        self.cursor = from + new.chars().count();
        self.anchor = self.cursor;
        self.typed = format!("{head}{new}{tail}");
    }

    /// Where the cursor goes from here: one character, or with `word` over a word and its spaces
    /// (`EditBox.getWordPosition`).
    fn toward(&self, back: bool, word: bool) -> usize {
        let chars: Vec<char> = self.typed.chars().collect();
        let mut at = self.cursor;
        if !word {
            return if back { at.saturating_sub(1) } else { (at + 1).min(chars.len()) };
        }
        if back {
            while at > 0 && chars[at - 1] == ' ' {
                at -= 1;
            }
            while at > 0 && chars[at - 1] != ' ' {
                at -= 1;
            }
        } else {
            while at < chars.len() && chars[at] != ' ' {
                at += 1;
            }
            while at < chars.len() && chars[at] == ' ' {
                at += 1;
            }
        }
        at
    }

    fn move_to(&mut self, at: usize, select: bool) {
        self.cursor = at;
        if !select {
            self.anchor = at;
        }
    }

    /// Backspace and Delete: the selection, else what lies on that side of the cursor.
    fn delete(&mut self, back: bool, word: bool) {
        if self.cursor == self.anchor {
            self.cursor = self.toward(back, word);
        }
        self.insert("");
    }

    /// The text with its cursor, as vanilla's: `_` after the end, `|` within.
    fn shown(&self) -> String {
        if !self.focused {
            return self.typed.clone();
        }
        if self.cursor >= self.len() {
            return format!("{}_", self.typed);
        }
        let head: String = self.typed.chars().take(self.cursor).collect();
        format!("{head}|{}", &self.typed[head.len()..])
    }
}

pub fn set_focus(menu: &'static str, focused: bool) {
    with(|f| f.focused = focused && f.menu == Some(menu));
}

pub fn set_prefix(menu: &'static str, prefix: &str) {
    with(|f| {
        if f.menu == Some(menu) {
            f.prefix = prefix.to_owned();
        }
    });
}

/// What the field takes from now on (one screen may have several fields: a frequency name, a
/// filter's tag, a search).
pub fn set_rules(menu: &'static str, max: usize, allowed: fn(char) -> bool) {
    with(|f| {
        if f.menu == Some(menu) {
            f.max = max;
            f.allowed = Some(allowed);
        }
    });
}

/// Sets the prefix unless another field of the screen claimed it (a prefix other than the
/// frequency window's `public:` / `private:`).
pub fn set_default_prefix(menu: &'static str, prefix: &str) {
    with(|f| {
        if f.menu == Some(menu) && (f.prefix.is_empty() || f.prefix == "public:" || f.prefix == "private:") {
            f.prefix = prefix.to_owned();
        }
    });
}

/// The prefix the field of `menu` sends with (which of a screen's fields has it).
pub fn prefix(menu: &'static str) -> String {
    with(|f| if f.menu == Some(menu) { f.prefix.clone() } else { String::new() })
}

/// What the field shows: the text, with a cursor while focused.
pub fn shown(menu: &'static str) -> (String, bool) {
    with(|f| if f.menu == Some(menu) { (f.shown(), f.focused) } else { (String::new(), false) })
}

/// The characters drawn of a text with these `widths` in `room` (`EditBox.scrollTo`): from where
/// it was scrolled to, moved so that the one at `cursor` is seen and no room is left at the end.
fn view(widths: &[f32], cursor: usize, scroll: usize, room: f32) -> (usize, usize) {
    let sum = |from: usize, to: usize| widths[from..to].iter().sum::<f32>();
    let cursor = cursor.min(widths.len().saturating_sub(1));
    let mut from = scroll.min(cursor);
    while from < cursor && sum(from, cursor + 1) > room {
        from += 1;
    }
    while from > 0 && sum(from - 1, widths.len()) <= room {
        from -= 1;
    }
    let mut to = from;
    while to < widths.len() && sum(from, to + 1) <= room {
        to += 1;
    }
    (from, to)
}

/// Which character of the text drawn from `from` a click `x` after its start falls on
/// (`EditBox.findClickedPositionInText`: those wholly before it stay before the cursor).
fn clicked(widths: &[f32], from: usize, x: f32) -> usize {
    let mut end = 0.0;
    from + widths[from..].iter().take_while(|w| { end += **w; end <= x }).count()
}

/// Draws `shown` in the field `r`, `inset` from its corner: as much as fits, scrolled to the
/// cursor in the `focused` field, its selection marked. A click in it places the cursor.
pub fn draw_text(draw: &mut dyn mod_api::DrawContext, shown: &str, focused: bool, r: [f32; 4], inset: [f32; 2], scale: f32, color: u32) {
    let widths: Vec<f32> = shown.chars().map(|c| draw.text_width(c.encode_utf8(&mut [0; 4])) * scale).collect();
    let (left, room) = (r[0] + inset[0], r[2] - 2.0 * inset[0]);
    let (from, to, marked) = with(|f| {
        if !focused || !f.focused || f.shown() != shown {
            let (from, to) = view(&widths, 0, 0, room);
            return (from, to, None);
        }
        let (from, to) = view(&widths, f.cursor, f.scroll, room);
        f.scroll = from;
        // The cursor is a character of the text drawn: before the selection or after it.
        let marked = (f.cursor != f.anchor).then(|| f.selection()).map(|(a, b)| (a.clamp(from, to), (b + 1).clamp(from, to)));
        // The text drawn has the cursor where it was; the next one has it at the click.
        if let Some((at, extend)) = f.press.take()
            && (f.dragging && extend || crate::mb_screen::inside(at, r))
        {
            let i = clicked(&widths, from, at[0] - left).min(f.len() + 1);
            f.dragging = true;
            f.move_to(if i > f.cursor { i - 1 } else { i }, extend);
        }
        (from, to, marked)
    });
    if let Some((a, b)) = marked.filter(|(a, b)| a < b) {
        let x = left + widths[from..a].iter().sum::<f32>();
        draw.fill([x, r[1] + 1.0, widths[a..b].iter().sum(), r[3] - 2.0], 0xFF_30_50_C0);
    }
    let part: String = shown.chars().skip(from).take(to - from).collect();
    draw.text_scaled(&part, [left, r[1] + inset[1]], color, false, scale);
}

/// A mouse button went down at `at` on a screen; the field drawn there takes it.
pub fn mouse_pressed(at: [f32; 2], button: i32, modifiers: u32) {
    /// `GLFW_MOD_SHIFT`.
    const SHIFT: u32 = 1;
    with(|f| {
        f.dragging = false;
        f.press = (button == 0).then_some((at, f.focused && modifiers & SHIFT != 0));
    });
}

/// The mouse is dragged from a click in the field: it selects up to there.
pub fn mouse_dragged(at: [f32; 2]) {
    with(|f| {
        if f.dragging && f.focused {
            f.press = Some((at, true));
        }
    });
}

/// The text itself, without a cursor.
pub fn typed(menu: &'static str) -> String {
    with(|f| if f.menu == Some(menu) { f.typed.clone() } else { String::new() })
}

/// Fills the field in (one that starts with a value).
pub fn set_text(menu: &'static str, text: &str) {
    with(|f| {
        if f.menu == Some(menu) {
            f.typed = text.to_owned();
            let end = f.len();
            f.move_to(end, false);
        }
    });
}

/// The clipboard's text while a key is handled. A wasm build's host has no clipboard.
#[cfg(not(target_arch = "wasm32"))]
pub fn clipboard(host: &dyn ClientHost) -> Option<String> {
    host.clipboard_text()
}
#[cfg(target_arch = "wasm32")]
pub fn clipboard(_: &dyn ClientHost) -> Option<String> {
    None
}

/// Puts text on the clipboard; false when it can't.
#[cfg(not(target_arch = "wasm32"))]
fn set_clipboard(host: &dyn ClientHost, text: &str) -> bool {
    host.set_clipboard_text(text)
}
#[cfg(target_arch = "wasm32")]
fn set_clipboard(_: &dyn ClientHost, _: &str) -> bool {
    false
}

fn focused_on(menu: Option<&str>) -> bool {
    with(|f| f.focused && f.menu.is_some() && f.menu == menu)
}

/// Keys while a field has focus (`EditBox.keyPressed`): the arrows, Home and End move the cursor
/// (with Shift they select, with Control by words), Backspace and Delete, Control with A, C, X
/// and V; Enter sends, Escape lets go; the rest stay out of the screen (no inventory key closing
/// it).
pub fn key_pressed(host: &dyn ClientHost, event: &mut mod_api::ScreenKeyPressedPreEvent<'_>) -> Flow {
    if !focused_on(event.screen.menu) {
        return Flow::Continue;
    }
    // GLFW's shift and control bits.
    let (shift, control) = (event.modifiers & 1 != 0, event.modifiers & 2 != 0);
    with(|f| match event.key {
        "key.keyboard.escape" => {
            f.focused = false;
            Flow::Continue
        }
        "key.keyboard.backspace" => {
            f.delete(true, control);
            Flow::Cancel
        }
        "key.keyboard.delete" => {
            f.delete(false, control);
            Flow::Cancel
        }
        "key.keyboard.left" | "key.keyboard.right" => {
            let at = f.toward(event.key == "key.keyboard.left", control);
            f.move_to(at, shift);
            Flow::Cancel
        }
        "key.keyboard.home" => {
            f.move_to(0, shift);
            Flow::Cancel
        }
        "key.keyboard.end" => {
            let end = f.len();
            f.move_to(end, shift);
            Flow::Cancel
        }
        "key.keyboard.a" if control => {
            (f.anchor, f.cursor) = (0, f.len());
            Flow::Cancel
        }
        "key.keyboard.c" | "key.keyboard.x" if control => {
            let text = f.selected();
            if !text.is_empty() && set_clipboard(host, &text) && event.key == "key.keyboard.x" {
                f.insert("");
            }
            Flow::Cancel
        }
        "key.keyboard.v" if control => {
            if let Some(text) = clipboard(host) {
                f.insert(&text);
            }
            Flow::Cancel
        }
        "key.keyboard.enter" | "key.keyboard.keypad.enter" => {
            f.enter();
            Flow::Cancel
        }
        _ => Flow::Cancel,
    })
}

pub fn char_typed(event: &mut mod_api::ScreenCharTypedPreEvent<'_>) -> Flow {
    if !focused_on(event.screen.menu) {
        return Flow::Continue;
    }
    with(|f| {
        if f.allowed.is_some_and(|ok| ok(event.c)) {
            f.insert(&event.c.to_string());
        }
    });
    Flow::Cancel
}

/// `PacketGuiSetText`-like: a text entered in the screen of `menu` at `pos`.
#[derive(PayloadCodec)]
pub struct TextEntry {
    menu: String,
    pos: Vec<i32>,
    text: String,
}

static TOKEN: OnceLock<ToServer<TextEntry>> = OnceLock::new();

/// Sends `text` for the block of `menu` at `pos` with the next tick (a window's Save).
pub fn send(menu: &'static str, pos: [i32; 3], text: String) {
    OUT.lock().unwrap().push((menu, pos, text));
}

static OUT: Mutex<Vec<(&'static str, [i32; 3], String)>> = Mutex::new(Vec::new());

/// Sends what Enter left waiting.
pub fn client_tick(host: &mut dyn ClientHost) {
    for (menu, pos, text) in std::mem::take(&mut *OUT.lock().unwrap()) {
        if let Some(token) = TOKEN.get() {
            let _ = token.send(host, &TextEntry { menu: menu.to_owned(), pos: pos.to_vec(), text });
        }
    }
    let pending = with(|f| f.pending.take());
    // The sorter's fields belong to a window on the client (`GuiFilter`): nothing to send yet.
    if let Some((menu, _, text)) = &pending
        && menu == crate::sorter::ID
    {
        crate::sorter_filters::entered(&*host, text);
        return;
    }
    if let Some((menu, _, text)) = &pending
        && menu == crate::oredictionificator::ID
    {
        crate::oredict_filter::entered(&*host, text);
        return;
    }
    if let (Some((menu, pos, text)), Some(token)) = (pending, TOKEN.get()) {
        let _ = token.send(host, &TextEntry { menu, pos: pos.to_vec(), text });
    }
}

/// Where a text goes on the server: the menu id and its handler (player, position, text).
type Handler = fn(&mut dyn ServerHost, u128, [i32; 3], &str);

pub fn register(r: &mut dyn Registrar, handlers: &'static [(&'static str, Handler)]) {
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<TextEntry>(PayloadId("mekanism:text_entry".into()), move |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        let uuid = player.uuid();
        if let (&[x, y, z], Some((_, handle))) = (&value.pos[..], handlers.iter().find(|(m, _)| *m == value.menu))
            && value.text.chars().count() <= 64
        {
            handle(host, uuid, [x, y, z], &value.text);
        }
        Ok(())
    });
    let _ = TOKEN.set(token);
}

/// Whether the player at `player` is within reach (10 blocks) of `pos`, with the block `id` there.
pub fn near(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], id: &str) -> Option<mod_api::LevelRef> {
    let p = host.player(player)?;
    let level = p.level(&*host)?;
    let here = p.entity().position(&*host)?;
    if (0..3).any(|i| (here[i] - f64::from(pos[i]) - 0.5).abs() > 10.0) {
        return None;
    }
    (level.block(&*host, pos) == host.block_key(id)).then_some(level)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_moves_selects_and_types_within_the_text() {
        // Ten characters of width 1 in a field of 4: the cursor stays in sight.
        let w = [1.0; 10];
        assert_eq!(view(&w, 0, 0, 4.0), (0, 4));
        assert_eq!(view(&w, 9, 0, 4.0), (6, 10));
        assert_eq!(view(&w, 7, 6, 4.0), (6, 10));
        assert_eq!(view(&w, 3, 6, 4.0), (3, 7));
        assert_eq!(view(&w[..3], 2, 6, 4.0), (0, 3));
        assert_eq!(view(&[], 0, 0, 4.0), (0, 0));
        assert_eq!((clicked(&w, 6, -1.0), clicked(&w, 6, 1.5), clicked(&w, 6, 50.0)), (6, 7, 10));
        let mut f = Field { max: 8, allowed: Some(|c| c != '!'), focused: true, ..Default::default() };
        f.insert("ab!cd");
        assert_eq!((f.shown().as_str(), f.cursor), ("abcd_", 4));
        let at = f.toward(true, false);
        f.move_to(at, false);
        assert_eq!(f.shown(), "abc|d");
        f.move_to(1, true);
        assert_eq!((f.selected().as_str(), f.selection()), ("bc", (1, 3)));
        // Typing replaces the selection, and what is too long is cut.
        f.insert("é 23456789");
        assert_eq!((f.typed.as_str(), f.cursor), ("aé 2345d", 7));
        let at = f.toward(true, true);
        assert_eq!(at, 3);
        f.delete(true, true);
        assert_eq!((f.typed.as_str(), f.cursor, f.anchor), ("aé d", 3, 3));
        f.delete(false, false);
        f.delete(false, false);
        assert_eq!((f.typed.as_str(), f.shown().as_str()), ("aé ", "aé _"));
        f.enter();
        assert_eq!((f.cursor, f.anchor, f.shown().as_str()), (0, 0, "_"));
    }

    #[test]
    fn entering_a_text_leaves_it_to_be_sent_and_empties_the_field() {
        let mut f = Field { menu: Some("a:b"), pos: Some([1, 2, 3]), typed: "2.5".into(), ..Default::default() };
        f.enter();
        assert_eq!(f.pending.take(), Some(("a:b".into(), [1, 2, 3], "2.5".into())));
        // Nothing typed sends nothing, but clears a search.
        f.enter();
        assert_eq!((f.typed.as_str(), f.pending.take()), ("", None));
        f.prefix = "search:".into();
        f.enter();
        assert_eq!(f.pending, Some(("a:b".into(), [1, 2, 3], "search:".into())));
    }
}
