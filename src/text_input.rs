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
        // An empty text clears a search or filter; a frequency needs a name.
        let empty_ok = !self.prefix.is_empty() && self.prefix != "public:" && self.prefix != "private:";
        if let (Some(menu), Some(pos), false) = (self.menu, self.pos, text.is_empty() && !empty_ok) {
            self.pending = Some((menu.to_owned(), pos, format!("{}{text}", self.prefix)));
        }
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
    with(|f| if f.menu == Some(menu) { (if f.focused { format!("{}_", f.typed) } else { f.typed.clone() }, f.focused) } else { (String::new(), false) })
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

fn focused_on(menu: Option<&str>) -> bool {
    with(|f| f.focused && f.menu.is_some() && f.menu == menu)
}

/// Keys while a field has focus: Backspace deletes, Enter sends, Escape lets go; the rest stay
/// out of the screen (no inventory key closing it).
pub fn key_pressed(event: &mut mod_api::ScreenKeyPressedPreEvent<'_>) -> Flow {
    if !focused_on(event.screen.menu) {
        return Flow::Continue;
    }
    with(|f| match event.key {
        "key.keyboard.escape" => {
            f.focused = false;
            Flow::Continue
        }
        "key.keyboard.backspace" => {
            f.typed.pop();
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
        if f.allowed.is_some_and(|ok| ok(event.c)) && f.typed.chars().count() < f.max {
            f.typed.push(event.c);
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
