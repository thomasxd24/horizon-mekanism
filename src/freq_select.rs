//! `GuiFrequencySelector`: the part of a screen that lists the frequencies of the teleporters, the
//! QIO and the quantum entangloporter, with buttons for the three modes, a scrolling list, the
//! picked one's name, owner and security, a field for a new name, Set, Delete (asked again first)
//! and, where the frequency has a colour, the colour button.
//!
//! What it lists goes to each viewer apart, as Mekanism's containers track it for their player
//! (`TileComponentFrequency.track`, `FrequencyItemContainer`): whoever looks sees their own
//! private frequencies, not those of the block's owner. The mode shown, the row picked and the
//! scroll are the client's alone.

use crate::entangloporter::Key;
use crate::frequencies::{self, PRIVATE, PUBLIC, TRUSTED};
use crate::mb_screen::{inside, tr};
use mod_api::{ClientHost, Compound, DrawContext, Flow, PayloadCodec, PayloadId, Registrar, ServerHost, Tag, ToClient, ToServer};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

/// A frequency as a row shows it.
#[derive(PayloadCodec, Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// [`Key::encode`]; empty for none.
    key: String,
    /// Its maker's name (`Frequency.getOwnerName`); empty when nobody is known to have made it.
    maker: String,
    /// The viewer made it.
    mine: bool,
}

impl Row {
    fn key(&self) -> Option<Key> {
        Key::decode(&self.key)
    }
}

/// What a viewer's selector shows.
#[derive(PayloadCodec, Clone, Debug, Default, PartialEq)]
pub struct Info {
    menu: String,
    /// The block; empty for a held item.
    pos: Vec<i32>,
    current: Row,
    /// The frequency's colour (a place in [`crate::teleporter::COLORS`]), -1 without.
    color: i32,
    rows: Vec<Row>,
}

const SET: i32 = 0;
const REMOVE: i32 = 1;
const NEXT_COLOR: i32 = 2;
const PREVIOUS_COLOR: i32 = 3;

/// `PacketSetTileFrequency`, `PacketSetItemFrequency` and `PacketSetFrequencyColor`.
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Act {
    menu: String,
    op: i32,
    key: String,
}

static TO_CLIENT: OnceLock<ToClient<Info>> = OnceLock::new();
static TO_SERVER: OnceLock<ToServer<Act>> = OnceLock::new();

// ------------------------------------------------------------------ server

/// What a viewer picks a frequency for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Block(String, [i32; 3]),
    /// The item in their hand, which `menu`'s own code knows.
    Item,
}

struct Session {
    menu: &'static str,
    kind: &'static str,
    target: Target,
    /// The window of a menu opened for this; None on a block's own screen.
    window: Option<i32>,
    /// Ticks since the player was last seen at the block's own screen.
    missed: u32,
    sent: Option<Info>,
}

static SESSIONS: Mutex<BTreeMap<u128, Session>> = Mutex::new(BTreeMap::new());
/// The blocks with the selector on their own screen that someone has open, noted by their tick.
static WATCHED: Mutex<BTreeSet<(Target, &'static str, &'static str)>> = Mutex::new(BTreeSet::new());

/// Called in the tick of a block with the selector on its own screen while someone has that open.
pub fn watch(dimension: &str, pos: [i32; 3], menu: &'static str, kind: &'static str) {
    WATCHED.lock().unwrap().insert((Target::Block(dimension.to_owned(), pos), menu, kind));
}

/// `player` opened a screen of its own for this.
pub fn opened(host: &mut dyn ServerHost, player: u128, menu: &'static str, kind: &'static str, target: Target, window: i32) {
    SESSIONS.lock().unwrap().insert(player, Session { menu, kind, target, window: Some(window), missed: 0, sent: None });
    send(host, player);
}

/// The screens opened for this alone: whose, which menu and what for.
pub fn open_screens() -> Vec<(u128, &'static str, Target)> {
    SESSIONS.lock().unwrap().iter().filter(|(_, s)| s.window.is_some()).map(|(u, s)| (*u, s.menu, s.target.clone())).collect()
}

/// The block `player`'s own screen for this is for, while it is open.
pub fn block_of(player: u128) -> Option<[i32; 3]> {
    match &SESSIONS.lock().unwrap().get(&player)?.target {
        Target::Block(_, pos) => Some(*pos),
        Target::Item => None,
    }
}

pub fn closed_menu(event: &mod_api::MenuClosedEvent) {
    let mut all = SESSIONS.lock().unwrap();
    if all.get(&event.uuid).is_some_and(|s| s.window.is_none_or(|w| w == event.window)) {
        all.remove(&event.uuid);
    }
}

/// Every server tick: new viewers get their lists at once, all of them what changed every fifth
/// tick (`TileComponentFrequency.tickServer`).
pub fn tick(host: &mut dyn ServerHost) {
    static TICKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let all = TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed).is_multiple_of(5);
    {
        let mut sessions = SESSIONS.lock().unwrap();
        for s in sessions.values_mut() {
            s.missed += 1;
        }
    }
    for (target, menu, kind) in std::mem::take(&mut *WATCHED.lock().unwrap()) {
        let Target::Block(dimension, pos) = &target else { continue };
        let Some(level) = host.level(dimension) else { continue };
        let viewers = host.block_entity(level, *pos).and_then(|be| be.viewers(&*host)).unwrap_or_default();
        let mut sessions = SESSIONS.lock().unwrap();
        for v in viewers {
            let new = || Session { menu, kind, target: target.clone(), window: None, missed: 0, sent: None };
            let s = sessions.entry(v.uuid()).or_insert_with(new);
            if s.window.is_none() && (s.menu != menu || s.target != target) {
                *s = new();
            }
            s.missed = 0;
        }
    }
    // A block's own screen was closed when its tick no longer sees the player there.
    SESSIONS.lock().unwrap().retain(|_, s| s.window.is_some() || s.missed < 3);
    let due: Vec<u128> = SESSIONS.lock().unwrap().iter().filter(|(_, s)| all || s.sent.is_none()).map(|(u, _)| *u).collect();
    for player in due {
        send(host, player);
    }
}

fn target_of(player: u128) -> Option<(&'static str, &'static str, Target)> {
    SESSIONS.lock().unwrap().get(&player).map(|s| (s.menu, s.kind, s.target.clone()))
}

/// The frequency `player`'s target is on.
fn picked(host: &mut dyn ServerHost, player: u128, menu: &str, kind: &str, target: &Target) -> Option<Key> {
    match target {
        Target::Block(dimension, pos) => {
            let level = host.level(dimension)?;
            frequencies::of(&host.block_entity(level, *pos)?.data(&*host)?).filter(|k| !frequencies::deleted(kind, k))
        }
        Target::Item if menu == crate::portable_teleporter::ID => crate::portable_teleporter::picked(host, player),
        Target::Item => crate::qio_select::picked(host, player),
    }
}

fn color_of(kind: &str, key: &Key) -> i32 {
    match kind {
        crate::teleporter::KIND => crate::teleporter::color_of(key) as i32,
        crate::qio_select::KIND => crate::qio_select::color_of(key) as i32,
        _ => -1,
    }
}

fn send(host: &mut dyn ServerHost, player: u128) {
    let Some((menu, kind, target)) = target_of(player) else { return };
    let Some(p) = host.player(player) else {
        SESSIONS.lock().unwrap().remove(&player);
        return;
    };
    let current = picked(host, player, menu, kind, &target);
    let row = |host: &dyn ServerHost, key: &Key| {
        let maker = frequencies::maker(kind, key);
        Row { key: key.encode(), maker: maker.map(|m| frequencies::player_name(host, m)).unwrap_or_default(), mine: maker == Some(player) }
    };
    let info = Info {
        menu: menu.to_owned(),
        pos: match &target {
            Target::Block(_, pos) => pos.to_vec(),
            Target::Item => Vec::new(),
        },
        color: current.as_ref().map_or(-1, |k| color_of(kind, k)),
        current: current.as_ref().map(|k| row(&*host, k)).unwrap_or_default(),
        rows: frequencies::listed(kind, player).iter().map(|k| row(&*host, k)).collect(),
    };
    {
        let mut all = SESSIONS.lock().unwrap();
        let Some(s) = all.get_mut(&player) else { return };
        if s.sent.as_ref() == Some(&info) {
            return;
        }
        s.sent = Some(info.clone());
    }
    if let Some(token) = TO_CLIENT.get() {
        let _ = token.send(host, p, &info);
    }
}

fn put(host: &mut dyn ServerHost, player: u128, menu: &str, kind: &str, target: &Target, key: Key) {
    let key = frequencies::resolve(kind, key, player);
    frequencies::add(kind, &key, player);
    match target {
        Target::Block(dimension, pos) => {
            if let Some(level) = host.level(dimension) {
                frequencies::set_block(host, level, *pos, &key);
            }
        }
        Target::Item if menu == crate::portable_teleporter::ID => crate::portable_teleporter::pick(host, player, &key),
        Target::Item => crate::qio_select::pick(host, player, &key),
    }
    if *target == Target::Item {
        save_maker(host, player, kind, &key);
    }
}

/// In a linked item's saved data: a public frequency and its owner (`FrequencyIdentity.ownerUUID`),
/// which its key leaves out.
const MAKER: &str = "frequency_owner";

/// Notes the owner of the public frequency `key` on the held items linked to it, for their tooltip.
fn save_maker(host: &mut dyn ServerHost, player: u128, kind: &str, key: &Key) {
    let Some(maker) = frequencies::maker(kind, key).filter(|_| key.owner.is_none()) else { return };
    let Some(p) = host.player(player) else { return };
    let (item, link) = if kind == crate::teleporter::KIND { (crate::portable_teleporter::ID, crate::teleporter::LINK) } else { (crate::portable_qio::ID, crate::portable_qio::LINK) };
    for hand in [mod_api::Hand::Main, mod_api::Hand::Off] {
        let Some(mut stack) = host.living(p.entity()).and_then(|l| l.hand_item(&*host, hand)) else { continue };
        let mut patch = stack.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
        let linked = matches!(patch.get(&link.into()), Some(Tag::String(s)) if s.to_string_lossy() == frequencies::link(key));
        if !linked || stack.item().id(&*host) != item {
            continue;
        }
        let mut saved = match patch.get(&crate::keep::COMPONENT.into()) {
            Some(Tag::Compound(c)) => c.clone(),
            _ => Compound::new(),
        };
        if saved_maker(&saved, key) == Some(maker) {
            continue;
        }
        write_maker(&mut saved, key, maker);
        patch.insert(crate::keep::COMPONENT.into(), Tag::Compound(saved));
        if stack.set_components(patch).is_ok() {
            crate::teleporter::set_held(host, p, hand, stack);
        }
    }
}

fn write_maker(saved: &mut Compound, key: &Key, maker: u128) {
    let mut c = Compound::new();
    c.insert("key".into(), Tag::String(key.encode().as_str().into()));
    c.insert("owner".into(), Tag::String(format!("{maker:032x}").as_str().into()));
    saved.insert(MAKER.into(), Tag::Compound(c));
}

/// The owner of the public frequency `key` as an item's saved data notes it; none when the note is
/// of another frequency.
pub fn saved_maker(saved: &Compound, key: &Key) -> Option<u128> {
    let Some(Tag::Compound(c)) = saved.get(&MAKER.into()) else { return None };
    let text = |k: &str| match c.get(&k.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    };
    if text("key")? != key.encode() {
        return None;
    }
    u128::from_str_radix(&text("owner")?, 16).ok()
}

/// A name typed into the field of the menu `player` has open (`mekanism:text_entry`:
/// `public:<name>`, `trusted:<name>` or `private:<name>`): made if new, and picked.
pub fn typed(host: &mut dyn ServerHost, player: u128, _: [i32; 3], text: &str) {
    let Some((menu, kind, target)) = target_of(player) else { return };
    let Some(key) = frequencies::parse(text, player) else { return };
    put(host, player, menu, kind, &target, key);
    send(host, player);
}

fn received(host: &mut dyn ServerHost, player: u128, act: &Act) {
    let Some((menu, kind, target)) = target_of(player).filter(|(menu, ..)| *menu == act.menu) else { return };
    let Some(key) = Key::decode(&act.key).filter(|k| !k.name.is_empty() && k.name.chars().count() <= 16 && k.name.chars().all(frequencies::valid_char)) else { return };
    match act.op {
        SET => put(host, player, menu, kind, &target, key),
        REMOVE => {
            let _ = frequencies::delete(kind, &key, player);
        }
        // `PacketSetFrequencyColor.handle`: the owner's only.
        NEXT_COLOR | PREVIOUS_COLOR if frequencies::maker(kind, &key) == Some(player) => {
            let next = act.op == NEXT_COLOR;
            match kind {
                crate::teleporter::KIND => crate::teleporter::set_color(&key, crate::teleporter::step_color(crate::teleporter::color_of(&key), next)),
                crate::qio_select::KIND => crate::qio_select::step(&key, next),
                _ => {}
            }
        }
        _ => {}
    }
    send(host, player);
}

pub fn register(r: &mut dyn Registrar) {
    let to_client = r.payload_handlers().registrar("1").play_to_client_typed::<Info>(PayloadId("mekanism:frequencies".into()), |info, _| {
        *SHOWN.lock().unwrap() = Some(info);
        Ok(())
    });
    let _ = TO_CLIENT.set(to_client);
    let to_server = r.payload_handlers().registrar("1").play_to_server_typed::<Act>(PayloadId("mekanism:frequency_act".into()), |act, cx| {
        let uuid = cx.player().map_err(|e| format!("{e:?}"))?.uuid();
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        received(host, uuid, &act);
        Ok(())
    });
    let _ = TO_SERVER.set(to_server);
}

// ------------------------------------------------------------------ client

static SHOWN: Mutex<Option<Info>> = Mutex::new(None);

/// Where and how a screen has the selector: at (27, `y`), 132 × 121.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selector {
    pub menu: &'static str,
    pub y: f32,
    /// `IGuiColorFrequencySelector`: narrower Set and Delete buttons and the colour button.
    pub color: bool,
    /// The screen's size, for the dialog.
    pub size: [f32; 2],
}

const X: f32 = 27.0;
/// The list's row height and how many it shows (`GuiTextScrollList`: 10 in 42 less the edges).
const ROW: f32 = 10.0;
const ROWS: usize = 4;
/// The dialog's window (`GuiConfirmationDialog`).
const DIALOG: &str = "frequency_delete";
const DIALOG_WIDTH: f32 = 140.0;

impl Selector {
    fn part(&self, x: f32, y: f32, w: f32, h: f32) -> [f32; 4] {
        [X + x, self.y + y, w, h]
    }
    fn mode(&self, mode: i32) -> [f32; 4] {
        let x = match mode {
            PUBLIC => 0.0,
            TRUSTED => 42.0,
            _ => 84.0,
        };
        self.part(x, 0.0, 38.0, 20.0)
    }
    fn list(&self) -> [f32; 4] {
        self.part(0.0, 22.0, 122.0, 42.0)
    }
    /// The scroll bar's track (`GuiScrollableElement`: 6 from the list's right edge, 2 down).
    fn bar(&self) -> [f32; 4] {
        self.part(116.0, 24.0, 4.0, 38.0)
    }
    fn row(&self, i: usize) -> [f32; 4] {
        self.part(1.0, 23.0 + ROW * i as f32, 114.0, ROW)
    }
    fn field(&self) -> [f32; 4] {
        self.part(23.0, 99.0, 98.0, 11.0)
    }
    fn button_width(&self) -> f32 {
        if self.color { 50.0 } else { 60.0 }
    }
    fn set(&self) -> [f32; 4] {
        self.part(0.0, 113.0, self.button_width(), 18.0)
    }
    fn delete(&self) -> [f32; 4] {
        self.part(2.0 + self.button_width(), 113.0, self.button_width(), 18.0)
    }
    fn color(&self) -> [f32; 4] {
        self.part(105.0, 114.0, 16.0, 16.0)
    }
    /// The dialog for a text of `lines` lines.
    fn dialog(&self, lines: usize) -> [f32; 4] {
        let h = 33.0 + 9.0 * lines as f32;
        crate::windows::place(DIALOG, [((self.size[0] - DIALOG_WIDTH) / 2.0).floor(), ((self.size[1] - h) / 2.0).floor(), DIALOG_WIDTH, h])
    }
}

#[derive(Default)]
struct Client {
    at: Option<Selector>,
    /// The mode listed; None until the frequency is known.
    mode: Option<i32>,
    /// The picked row's key.
    selected: Option<String>,
    top: usize,
    /// The grab point on the scroll bar's knob while it is dragged.
    drag: Option<f32>,
    /// The delete dialog is up, and how many lines its text took.
    confirm: bool,
    lines: usize,
    drawn: bool,
    queue: Vec<Act>,
}

thread_local! {
    static CLIENT: RefCell<Client> = RefCell::new(Client::default());
}

fn with<T>(f: impl FnOnce(&mut Client) -> T) -> T {
    CLIENT.with_borrow_mut(f)
}

/// The lists for `menu`, once they came.
fn shown(menu: &str) -> Option<Info> {
    SHOWN.lock().unwrap().clone().filter(|i| i.menu == menu)
}

/// The frequency `menu`'s target is on ([`Key::encode`]).
pub fn current(menu: &str) -> Option<String> {
    shown(menu).map(|i| i.current.key).filter(|k| !k.is_empty())
}

impl Client {
    fn mode(&self) -> i32 {
        self.mode.unwrap_or(PUBLIC)
    }
    /// The rows of the mode shown.
    fn rows(&self, info: &Info) -> Vec<Row> {
        info.rows.iter().filter(|r| r.key().is_some_and(|k| k.mode() == self.mode())).cloned().collect()
    }
    fn selected(&self, info: &Info) -> Option<Row> {
        let key = self.selected.as_ref()?;
        self.rows(info).into_iter().find(|r| r.key == *key)
    }
    /// The Set and Delete buttons (`updateButtons`).
    fn active(&self, info: &Info) -> (bool, bool) {
        self.selected(info).map_or((false, false), |r| (r.key != info.current.key, r.mine))
    }
    fn act(&mut self, menu: &str, op: i32, key: String) {
        self.queue.push(Act { menu: menu.to_owned(), op, key });
    }
    fn close_dialog(&mut self) {
        self.confirm = false;
        crate::windows::forget(DIALOG);
    }
}

fn steps(rows: usize) -> usize {
    rows.saturating_sub(ROWS)
}

/// The screen closed.
pub fn closed() {
    with(|c| {
        c.close_dialog();
        let queue = std::mem::take(&mut c.queue);
        *c = Client { queue, ..Client::default() };
    });
    *SHOWN.lock().unwrap() = None;
}

pub fn client_tick(host: &mut dyn ClientHost) {
    crate::dictionary::client_tick(host);
    let queue = with(|c| std::mem::take(&mut c.queue));
    if let Some(token) = TO_SERVER.get() {
        for act in &queue {
            let _ = token.send(host, act);
        }
    }
}

/// `text` in lines at most `width` wide (`WrappedTextRenderer`).
fn wrap(draw: &dyn DrawContext, text: &str, width: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match lines.last_mut() {
            Some(line) if draw.text_width(&format!("{line} {word}")) <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

/// `EnumColor`s as text: `BRIGHT_GREEN`, `RED`, `DARK_RED`, `INDIGO`.
const BRIGHT_GREEN: u32 = 0xFF_75_FF_89;
const RED: u32 = 0xFF_FF_38_3C;
const DARK_RED: u32 = 0xFF_C9_07_1F;
const INDIGO: u32 = 0xFF_55_9E_FF;
/// `SpecialColors.TEXT_SUBHEADING`.
const SUBHEADING: u32 = 0xFF_78_78_78;

/// The translation of `key` with `value` in its own colour, the rest in the title's.
fn colored(host: &dyn ClientHost, key: &str, value: &str, color: u32) -> Vec<(String, u32)> {
    const MARK: &str = "\u{1}";
    let text = tr(host, key, &[MARK]);
    let (before, after) = text.split_once(MARK).unwrap_or((&text, ""));
    vec![(before.to_owned(), crate::gui::TEXT), (value.to_owned(), color), (after.to_owned(), crate::gui::TEXT)]
}

/// `OwnerDisplay`: the owner's name green for the player's own, red for another's.
fn owner_line(host: &dyn ClientHost, current: &Row) -> Vec<(String, u32)> {
    if current.key.is_empty() {
        return colored(host, "owner.mekanism.format", &tr(host, "gui.mekanism.none", &[]), DARK_RED);
    }
    if current.maker.is_empty() {
        return vec![(tr(host, "owner.mekanism.none", &[]), RED)];
    }
    colored(host, "owner.mekanism.format", &current.maker, if current.mine { BRIGHT_GREEN } else { RED })
}

/// `SecurityMode`'s colour.
fn mode_color(mode: i32) -> u32 {
    match mode {
        PUBLIC => BRIGHT_GREEN,
        TRUSTED => INDIGO,
        _ => RED,
    }
}

impl Selector {
    /// Draws the selector on a screen at `origin`; the dialog comes with [`render`].
    pub fn draw(self, host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2]) {
        let info = shown(self.menu).unwrap_or_default();
        let pos = <[i32; 3]>::try_from(info.pos.as_slice()).unwrap_or_default();
        crate::text_input::attach(self.menu, pos, 16, frequencies::valid_char);
        with(|c| {
            c.at = Some(self);
            c.drawn = true;
            if c.mode.is_none() && info.menu == self.menu {
                c.mode = Some(info.current.key().map_or(PUBLIC, |k| k.mode()));
            }
            self.draw_with(host, draw, origin, &info, c);
        });
    }

    fn draw_with(self, host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], info: &Info, c: &mut Client) {
        let at = |r: [f32; 4]| [origin[0] + r[0], origin[1] + r[1], r[2], r[3]];
        for (mode, sprite) in [(PUBLIC, "mekanism:security/button_public"), (TRUSTED, "mekanism:security/button_trusted"), (PRIVATE, "mekanism:security/button_private")] {
            crate::gui::image_button(draw, at(self.mode(mode)), sprite, c.mode.is_some() && mode != c.mode());
        }
        // `GuiTextScrollList`.
        let list = at(self.list());
        crate::mb_screen::inner_screen(draw, list, &[], 1.0);
        let rows = c.rows(info);
        c.top = c.top.min(steps(rows.len()));
        let scroll = if steps(rows.len()) == 0 { 0.0 } else { c.top as f32 / steps(rows.len()) as f32 };
        crate::gui::scroll_bar(draw, at(self.bar()), scroll);
        for (i, row) in rows.iter().skip(c.top).take(ROWS).enumerate() {
            let r = at(self.row(i));
            if c.selected.as_ref() == Some(&row.key) {
                crate::gui::whole(draw, "mekanism:scroll/list_selection", r, None);
            }
            crate::gui::scroll_text(draw, &row_text(row), [r[0] + 1.0, r[1] + 2.0], 112.0, SCREEN_TEXT, 0.8);
        }
        // `extractElementRenderState`.
        let [x, y, ..] = at(self.part(0.0, 0.0, 0.0, 0.0));
        let width = self.size[0] - X - 10.0;
        let none = || tr(host, "gui.mekanism.none", &[]);
        let key = info.current.key();
        let (name, name_color) = key.as_ref().map_or_else(|| (none(), DARK_RED), |k| (k.name.clone(), SUBHEADING));
        let (mode, color) = key.as_ref().map_or_else(|| (none(), DARK_RED), |k| (tr(host, frequencies::mode_key(k.mode()), &[]), mode_color(k.mode())));
        crate::gui::scroll_runs(draw, &colored(host, "frequency.mekanism.format", &name, name_color), [x, y + 67.0], width);
        crate::gui::scroll_runs(draw, &owner_line(host, &info.current), [x, y + 77.0], width);
        crate::gui::scroll_runs(draw, &colored(host, "tooltip.mekanism.security", &mode, color), [x, y + 87.0], width);
        // Right against the field, from the screen's edge.
        let label = tr(host, "gui.mekanism.set", &[]);
        let room = X + 23.0 - 10.0;
        let w = draw.text_width(&label).min(room);
        crate::gui::scroll_text(draw, &label, [x + 18.0 - w, y + 100.0], room, crate::gui::TEXT, 1.0);
        let field = at(self.field());
        crate::text_input::set_prefix(self.menu, frequencies::prefix(c.mode()));
        crate::mb_screen::inner_screen(draw, field, &[], 1.0);
        let (text, focused) = crate::text_input::shown(self.menu);
        crate::text_input::draw_text(draw, &text, focused, [field[0], field[1], field[2] - 11.0, field[3]], [2.0, 2.0], 1.0, SCREEN_TEXT);
        crate::gui::draw_checkmark(draw, field, false, crate::text_input::has_text(self.menu));

        let (set, delete) = c.active(info);
        crate::miner_config::text_button(draw, at(self.set()), &tr(host, "button.mekanism.set", &[]), set);
        crate::miner_config::text_button(draw, at(self.delete()), &tr(host, "button.mekanism.delete", &[]), delete);
        if self.color {
            let r = at(self.color());
            crate::gui::slot_frame(draw, [r[0] - 1.0, r[1] - 1.0], crate::gui::SlotKind::Normal);
            if let Some(&(_, rgb)) = usize::try_from(info.color).ok().and_then(|i| crate::teleporter::COLORS.get(i)) {
                draw.fill(r, 0xFF00_0000 | rgb);
            }
        }
    }

    pub fn tooltip(self, host: &dyn ClientHost, at: [f32; 2], lines: &mut Vec<String>) {
        if with(|c| c.confirm) {
            return;
        }
        if let Some(mode) = [PUBLIC, TRUSTED, PRIVATE].into_iter().find(|m| inside(at, self.mode(*m))) {
            lines.push(tr(host, frequencies::mode_key(mode), &[]));
        } else if self.color && inside(at, self.color()) {
            // `ColorButton`: the colour's name, "None" without a frequency.
            let color = shown(self.menu).and_then(|i| crate::teleporter::COLORS.get(usize::try_from(i.color).ok()?));
            lines.push(tr(host, &color.map_or("gui.mekanism.none".into(), |(name, _)| format!("color.mekanism.{name}")), &[]));
        }
    }

    /// A press at `at`; whether something took it.
    fn press(self, at: [f32; 2], right: bool, info: &Info, c: &mut Client) -> bool {
        if c.confirm {
            self.press_dialog(at, info, c);
            return true;
        }
        if inside(at, self.field()) {
            if inside(at, crate::gui::checkmark(self.field())) {
                crate::text_input::submit(self.menu);
            } else {
                crate::text_input::set_rules(self.menu, 16, frequencies::valid_char);
                crate::text_input::set_focus(self.menu, true);
            }
            return true;
        }
        crate::text_input::set_focus(self.menu, false);
        if self.color && inside(at, self.color()) {
            if !info.current.key.is_empty() {
                c.act(self.menu, if right { PREVIOUS_COLOR } else { NEXT_COLOR }, info.current.key.clone());
            }
            return true;
        }
        if right {
            return false;
        }
        if let Some(mode) = [PUBLIC, TRUSTED, PRIVATE].into_iter().find(|m| inside(at, self.mode(*m))) {
            if c.mode.is_some() && mode != c.mode() {
                (c.mode, c.selected, c.top) = (Some(mode), None, 0);
            }
            return true;
        }
        let rows = c.rows(info);
        let bar = self.bar();
        if inside(at, bar) {
            if steps(rows.len()) > 0 {
                let knob = bar[1] + (bar[3] - 4.0) * c.top as f32 / steps(rows.len()) as f32;
                c.drag = (at[1] >= knob && at[1] <= knob + 4.0).then_some(at[1] - knob);
            }
            return true;
        }
        if inside(at, self.list()) {
            // A press beside the rows leaves none picked.
            let row = (0..ROWS).find(|&i| inside(at, self.row(i))).and_then(|i| rows.get(c.top + i));
            if at[0] < bar[0] - 1.0 {
                c.selected = row.map(|r| r.key.clone());
            }
            return true;
        }
        let (set, delete) = c.active(info);
        if inside(at, self.set()) {
            if set && let Some(row) = c.selected(info) {
                c.act(self.menu, SET, row.key);
            }
            return true;
        }
        if inside(at, self.delete()) {
            c.confirm = delete;
            return true;
        }
        false
    }

    fn press_dialog(self, at: [f32; 2], info: &Info, c: &mut Client) {
        let d = self.dialog(c.lines);
        if inside(at, confirm_button(d)) {
            if let Some(row) = c.selected(info) {
                c.act(self.menu, REMOVE, row.key);
            }
            c.selected = None;
            c.close_dialog();
        } else if inside(at, cancel_button(d)) {
            c.close_dialog();
        }
    }
}

/// `GuiTextScrollList`'s text (`screenTextColor`).
const SCREEN_TEXT: u32 = 0xFF_3C_FE_9A;

fn cancel_button(d: [f32; 4]) -> [f32; 4] {
    [d[0] + d[2] / 2.0 - 51.0, d[1] + d[3] - 24.0, 50.0, 18.0]
}

fn confirm_button(d: [f32; 4]) -> [f32; 4] {
    [d[0] + d[2] / 2.0 + 1.0, d[1] + d[3] - 24.0, 50.0, 18.0]
}

/// A row's text (`updateButtons`): all but private ones name their maker.
fn row_text(row: &Row) -> String {
    let Some(key) = row.key() else { return String::new() };
    if key.mode() == PRIVATE || row.maker.is_empty() { key.name } else { format!("{} ({})", key.name, row.maker) }
}

/// `screen_render_foreground`: the delete dialog, over a darkened screen (`isFocusOverlay`).
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderForegroundEvent<'_>) {
    let origin = [event.screen.rect[0], event.screen.rect[1]];
    let menu = event.screen.menu;
    if !with(|c| c.confirm) {
        crate::portable_teleporter::status_tip(host, event);
    }
    with(|c| {
        let Some(sel) = c.at.filter(|s| std::mem::take(&mut c.drawn) && menu == Some(s.menu) && c.confirm) else { return };
        let draw = &mut *event.draw;
        let size = draw.size();
        crate::windows::gui(size);
        draw.fill([0.0, 0.0, size[0], size[1]], 0x80_3C_3C_3C);
        let lines = wrap(draw, &tr(host, "frequency.mekanism.delete_confirm", &[]), DIALOG_WIDTH - 10.0);
        c.lines = lines.len();
        let d = sel.dialog(c.lines);
        let at = |r: [f32; 4]| [origin[0] + r[0], origin[1] + r[1], r[2], r[3]];
        crate::gui::window(draw, at(d));
        for (i, line) in lines.iter().enumerate() {
            let x = origin[0] + d[0] + (d[2] - draw.text_width(line)) / 2.0;
            draw.text(line, [x, origin[1] + d[1] + 6.0 + 9.0 * i as f32], crate::gui::TEXT, false);
        }
        crate::miner_config::text_button(draw, at(cancel_button(d)), &tr(host, "button.mekanism.cancel", &[]), true);
        let r = at(confirm_button(d));
        crate::gui::tinted_button(draw, r, RED);
        let label = tr(host, "button.mekanism.confirm", &[]);
        let w = draw.text_width(&label);
        draw.text(&label, [r[0] + (r[2] - w) / 2.0, r[1] + 5.0], 0xFF_FF_FF_FF, true);
    });
}

pub fn clicked(event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    let [ox, oy, ..] = event.screen.rect;
    let at = [event.screen.mouse[0] - ox, event.screen.mouse[1] - oy];
    let (menu, button) = (event.screen.menu, event.button);
    if button > 1 {
        return Flow::Continue;
    }
    with(|c| {
        let Some(sel) = c.at.filter(|s| menu == Some(s.menu)) else { return Flow::Continue };
        let info = shown(sel.menu).unwrap_or_default();
        if c.confirm && button == 0 {
            crate::windows::press(DIALOG, sel.dialog(c.lines), [ox, oy], at);
        }
        if sel.press(at, button == 1, &info, c) { Flow::Cancel } else { Flow::Continue }
    })
}

/// The scroll bar's knob follows the mouse (`GuiScrollableElement.onDrag`).
pub fn dragged(event: &mut mod_api::ScreenMouseDraggedPreEvent<'_>) -> Flow {
    let y = event.screen.mouse[1] - event.screen.rect[1];
    with(|c| {
        let (Some(sel), Some(grab)) = (c.at, c.drag) else { return Flow::Continue };
        let rows = steps(c.rows(&shown(sel.menu).unwrap_or_default()).len());
        let bar = sel.bar();
        c.top = (((y - bar[1] - grab) / (bar[3] - 4.0)).clamp(0.0, 1.0) * rows as f32).round() as usize;
        Flow::Cancel
    })
}

pub fn released() {
    with(|c| c.drag = None);
}

pub fn scrolled(event: &mut mod_api::ScreenMouseScrolledPreEvent<'_>) -> Flow {
    let at = [event.screen.mouse[0] - event.screen.rect[0], event.screen.mouse[1] - event.screen.rect[1]];
    let (menu, up) = (event.screen.menu, event.scroll[1] > 0.0);
    with(|c| {
        let Some(sel) = c.at.filter(|s| menu == Some(s.menu)) else { return Flow::Continue };
        if c.confirm {
            return Flow::Cancel;
        }
        if !inside(at, sel.list()) {
            return Flow::Continue;
        }
        let most = steps(c.rows(&shown(sel.menu).unwrap_or_default()).len());
        c.top = if up { c.top.saturating_sub(1) } else { (c.top + 1).min(most) };
        Flow::Cancel
    })
}

/// Escape closes the dialog first.
pub fn key_pressed(event: &mut mod_api::ScreenKeyPressedPreEvent<'_>) -> Flow {
    with(|c| {
        if !c.confirm || c.at.is_none_or(|s| event.screen.menu != Some(s.menu)) {
            return Flow::Continue;
        }
        if event.key == "key.keyboard.escape" {
            c.close_dialog();
        }
        Flow::Cancel
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEL: Selector = Selector { menu: "test:frequencies", y: 14.0, color: true, size: [176.0, 240.0] };

    fn row(key: &str, maker: &str, mine: bool) -> Row {
        Row { key: frequencies::parse(key, 7).unwrap().encode(), maker: maker.into(), mine }
    }

    fn mid(r: [f32; 4]) -> [f32; 2] {
        [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0]
    }

    #[test]
    fn rows_name_their_maker_but_for_private_ones() {
        assert_eq!(row_text(&row("public:spawn", "Alex", false)), "spawn (Alex)");
        assert_eq!(row_text(&row("trusted:shop", "Steve", true)), "shop (Steve)");
        assert_eq!(row_text(&row("private:home", "Steve", true)), "home");
        assert_eq!(row_text(&row("public:old", "", false)), "old");
    }

    #[test]
    fn a_row_is_picked_then_set_or_deleted_once_confirmed() {
        let list = |n: usize| (0..n).map(|i| row(&format!("public:f{i}"), "Steve", i != 1)).collect::<Vec<_>>();
        let mut info = Info { menu: SEL.menu.into(), rows: list(6), color: -1, ..Info::default() };
        info.rows.push(row("trusted:t", "Steve", true));
        let mut c = Client { mode: Some(PUBLIC), lines: 3, ..Client::default() };
        assert_eq!(c.rows(&info).len(), 6);
        assert!(SEL.press(mid(SEL.set()), false, &info, &mut c) && c.queue.is_empty(), "nothing is picked");
        SEL.press(mid(SEL.row(1)), false, &info, &mut c);
        assert_eq!(c.active(&info), (true, false), "another's can't be deleted");
        SEL.press(mid(SEL.delete()), false, &info, &mut c);
        assert!(!c.confirm);
        SEL.press(mid(SEL.set()), false, &info, &mut c);
        assert_eq!(c.queue.pop().map(|a| (a.op, a.key)), Some((SET, info.rows[1].key.clone())));
        info.current = info.rows[1].clone();
        assert_eq!(c.active(&info), (false, false), "it is the one set");
        // Scrolled down by two, the first row is the third.
        c.top = 2;
        SEL.press(mid(SEL.row(0)), false, &info, &mut c);
        assert_eq!(c.selected.as_ref(), Some(&info.rows[2].key));
        SEL.press(mid(SEL.delete()), false, &info, &mut c);
        assert!(c.confirm);
        SEL.press(mid(SEL.mode(TRUSTED)), false, &info, &mut c);
        assert!(c.mode() == PUBLIC && c.queue.is_empty(), "the dialog takes the click");
        SEL.press(mid(cancel_button(SEL.dialog(3))), false, &info, &mut c);
        assert!(!c.confirm && c.queue.is_empty());
        SEL.press(mid(SEL.delete()), false, &info, &mut c);
        SEL.press(mid(confirm_button(SEL.dialog(3))), false, &info, &mut c);
        assert_eq!(c.queue.pop().map(|a| (a.op, a.key)), Some((REMOVE, info.rows[2].key.clone())));
        assert!(!c.confirm && c.selected.is_none());
        // The colour steps both ways; another mode starts at its top with none picked.
        SEL.press(mid(SEL.color()), true, &info, &mut c);
        assert_eq!(c.queue.pop().map(|a| a.op), Some(PREVIOUS_COLOR));
        SEL.press(mid(SEL.mode(TRUSTED)), false, &info, &mut c);
        assert_eq!((c.mode(), c.top, c.rows(&info).len()), (TRUSTED, 0, 1));
        assert!(!SEL.press([170.0, 200.0], false, &info, &mut c));
    }

    #[test]
    fn an_item_notes_who_made_its_public_frequency() {
        let key = |name: &str| Key { owner: None, trusted: false, name: name.into() };
        let mut saved = Compound::new();
        assert_eq!(saved_maker(&saved, &key("base")), None, "an item from before");
        write_maker(&mut saved, &key("base"), 7);
        assert_eq!(saved_maker(&saved, &key("base")), Some(7));
        assert_eq!(saved_maker(&saved, &key("mine")), None, "linked to another since");
    }

    #[test]
    fn its_parts_keep_apart() {
        let parts = [SEL.mode(PUBLIC), SEL.mode(TRUSTED), SEL.mode(PRIVATE), SEL.list(), SEL.field(), SEL.set(), SEL.delete(), SEL.color()];
        for (i, a) in parts.iter().enumerate() {
            for b in &parts[i + 1..] {
                assert!(a[0] + a[2] <= b[0] || b[0] + b[2] <= a[0] || a[1] + a[3] <= b[1] || b[1] + b[3] <= a[1], "{a:?} {b:?}");
            }
        }
    }
}
