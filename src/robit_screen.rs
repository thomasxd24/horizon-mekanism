//! The Robit on the client: its look (`RenderRobit`, `getModelTexture`) and its screens
//! (`client/gui/robit`, `GuiRobitRename`, `GuiRobitSkinSelect`). The column of page buttons is
//! drawn beside the game's crafting and anvil screens too while they are a Robit's.

use mod_api::{AttachmentQueries, ClientHost, DrawContext, Flow, GuiEntity, GuiEntityLook, GuiEntityView, ModelRef, Registrar};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::gui::SlotKind;
use crate::mb_screen::{inside, tr};
use crate::robit::{self, LOOK};
use crate::robit_menu::{ACT, Act, Info, Page, op};
use crate::text_input::Field;

const W: f32 = 176.0;
const H: f32 = 166.0;
/// `GuiRobit`: the holder of the page buttons, and the security tab under it.
const HOLDER: [f32; 4] = [W, 6.0, 26.0, 106.0];
pub const SECURITY_Y: f32 = 120.0;
const ICONS: [&str; 5] = ["mekanism:button/main", "mekanism:button/crafting", "mekanism:button/inventory", "mekanism:button/smelting", "mekanism:button/repair"];
/// `GuiXpContainmentTab` on the left, 34, up 28 to the recipe book tab's place (there is none).
const XP: [f32; 4] = [-26.0, 6.0, 26.0, 18.0];
const SCREEN: [f32; 4] = [27.0, 16.0, 122.0, 56.0];
const BAR: [f32; 4] = [27.0, 74.0, 120.0, 4.0];
/// `GuiRobitMain`'s buttons: what they do, where, their icon and tooltip.
const BUTTONS: [(Press, [f32; 4], &str, &str); 5] = [
    (Press::Act(op::HOME), [6.0, 16.0, 18.0, 18.0], "mekanism:button/home", "robit.mekanism.teleport"),
    (Press::Rename, [6.0, 35.0, 18.0, 18.0], "mekanism:button/rename", "robit.mekanism.rename"),
    (Press::Skin, [6.0, 54.0, 18.0, 18.0], "mekanism:button/skin", "robit.mekanism.skin.select"),
    (Press::Act(op::PICKUP), [152.0, 35.0, 18.0, 18.0], "mekanism:button/drop", "robit.mekanism.toggle_pickup"),
    (Press::Act(op::FOLLOW), [152.0, 54.0, 18.0, 18.0], "mekanism:button/follow", "robit.mekanism.toggle_follow"),
];
const RENAME: [f32; 4] = [27.0, 16.0, 172.0, 58.0];
const RENAME_FIELD: [f32; 4] = [21.0, 17.0, 130.0, 12.0];
const RENAME_CONFIRM: [f32; 4] = [56.0, 32.0, 60.0, 20.0];
const SKINS: [f32; 4] = [4.0, -12.0, 168.0, 190.0];
const SKIN_LIST: [f32; 2] = [6.0, 18.0];
const SKIN_CELL: f32 = 48.0;
const SKIN_CANCEL: [f32; 4] = [23.0, 165.0, 60.0, 20.0];
const SKIN_CONFIRM: [f32; 4] = [85.0, 165.0, 60.0, 20.0];
/// `GuiWindow`'s close button.
const CLOSE: [f32; 4] = [6.0, 6.0, 8.0, 8.0];
/// The windows' keys in [`crate::windows`].
const RENAME_KEY: &str = "rename";
const SKIN_KEY: &str = "skin_select";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    Act(i32),
    Rename,
    Skin,
}

/// An open window (`GuiWindow`).
enum Window {
    Rename(Box<Field>),
    Skin { chosen: String, row: usize },
}

static SHOWN: Mutex<Option<Info>> = Mutex::new(None);
static PENDING: Mutex<Vec<Act>> = Mutex::new(Vec::new());

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
    static ORIGIN: Cell<[f32; 2]> = const { Cell::new([0.0; 2]) };
}

pub fn show(info: Info) {
    *SHOWN.lock().unwrap() = Some(info);
}

/// The Robit's data when `menu` is the page it has open.
fn shown(menu: Option<&str>) -> Option<(Page, Info)> {
    let info = SHOWN.lock().unwrap().clone()?;
    let page = *Page::ALL.get(info.page as usize)?;
    (menu == Some(page.menu())).then_some((page, info))
}

/// Whether `menu` is a page of a Robit.
pub fn is_page(menu: Option<&str>) -> bool {
    shown(menu).is_some()
}

fn act(op: i32, text: String) {
    PENDING.lock().unwrap().push(Act { op, text });
}

fn page_button(n: usize) -> [f32; 4] {
    [W + 3.0, 10.0 + 20.0 * n as f32, 18.0, 18.0]
}

fn offset(r: [f32; 4], [x, y]: [f32; 2]) -> [f32; 4] {
    [r[0] + x, r[1] + y, r[2], r[3]]
}

// ------------------------------------------------------------------ the entity

/// What the renderer knows of a Robit: its skin and which of its textures shows.
struct Seen {
    skin: String,
    at: [f64; 3],
    frame: usize,
}

static SEEN: Mutex<Option<HashMap<u32, Seen>>> = Mutex::new(None);
/// The skin and texture a [`preview`] draws the Robit in.
static PREVIEW: Mutex<Option<(String, usize)>> = Mutex::new(None);
static MODELS: Mutex<Option<HashMap<&'static str, ModelRef>>> = Mutex::new(None);

fn textures(skin: &str) -> &'static [&'static str] {
    let find = |id: &str| crate::generated::ROBIT_SKINS.iter().find(|(s, ..)| *s == id).map(|(_, _, t)| *t);
    find(skin).or_else(|| find(robit::BASE_SKIN)).unwrap_or(&[])
}

pub fn standalone_models(event: &mut mod_api::StandaloneModelsEvent<'_>) {
    event.models.extend(crate::generated::ROBIT_SKINS.iter().flat_map(|(_, _, t)| t.iter().map(|m| (*m).to_owned())));
}

pub fn resolve(host: &dyn ClientHost) {
    let assets = host.render_assets();
    let all = crate::generated::ROBIT_SKINS.iter().flat_map(|(_, _, t)| t.iter());
    *MODELS.lock().unwrap() = Some(all.filter_map(|id| Some((*id, assets.model(&mod_api::Identifier::parse(id).ok()?).ok()?))).collect());
}

/// `getModelTexture`: a moving Robit steps through its skin's textures every third tick.
fn step(last: Option<Seen>, skin: String, at: [f64; 3], tick: i64) -> Seen {
    let moved = last.as_ref().is_some_and(|l| (l.at[0] - at[0]).abs() + (l.at[2] - at[2]).abs() > 0.001);
    let frame = last.map_or(0, |l| l.frame) + usize::from(moved && tick % 3 == 0);
    Seen { frame: frame % textures(&skin).len().max(1), skin, at }
}

fn follow_entities(host: &dyn ClientHost) {
    let tick = host.level(host.dimension()).and_then(|l| l.game_time(host)).unwrap_or(0);
    let mut seen = SEEN.lock().unwrap();
    let mut old = seen.take().unwrap_or_default();
    let mut now = HashMap::new();
    if let Ok(robits) = host.query(&LOOK) {
        for row in robits.iter().filter_map(Result::ok) {
            let mod_api::AttachmentHolder::Entity(e) = row.holder else { continue };
            let Some(at) = e.position(host) else { continue };
            now.insert(e.id(), step(old.remove(&e.id()), robit::skin_of(row.value), at, tick));
        }
    }
    *seen = Some(now);
}

struct Renderer;

impl mod_api::EntityRenderer for Renderer {
    fn submit(&self, entity: &mod_api::EntityRenderState, draw: &mut dyn mod_api::BlockEntityDrawContext) -> Result<(), String> {
        let model = {
            let seen = SEEN.lock().unwrap();
            let shown = PREVIEW.lock().unwrap();
            let (skin, frame) = shown.as_ref().map(|(s, f)| (s.as_str(), *f)).or_else(|| seen.as_ref().and_then(|s| s.get(&entity.id)).map(|s| (s.skin.as_str(), s.frame))).unwrap_or((robit::BASE_SKIN, 0));
            let list = textures(skin);
            let name = list.get(frame).or(list.first());
            name.and_then(|n| MODELS.lock().unwrap().as_ref()?.get(n).copied())
        };
        let Some(model) = model else { return Ok(()) };
        let (yaw, scale) = entity.living.as_ref().map_or((entity.yaw, 1.0), |l| (l.body_rot, l.scale));
        draw.push();
        draw.scale([scale; 3]);
        // `RenderRobit.submit`: `setupRotations`, the mirrored model frame and its own half turn
        // leave the model's block, centred, turned by the body.
        draw.rotate_about([0.0, 1.0, 0.0], -yaw, [0.0; 3]);
        draw.translate([-0.5, 0.001, -0.5]);
        let drawn = draw.model(model, 0xFFFF_FFFF);
        draw.pop();
        drawn.map_err(|e| format!("{e:?}"))
    }
}

pub fn register_renderer(event: &mut mod_api::RegisterEntityRenderersEvent<'_>) {
    event.renderers.register(robit::ID.to_owned(), Arc::new(Renderer));
}

// ------------------------------------------------------------------ the screens

struct Screen(Page);

fn slots(page: Page) -> Vec<Option<[f32; 2]>> {
    match page {
        Page::Main => vec![Some([153.0, 17.0])],
        Page::Smelting => vec![Some([51.0, 35.0]), Some([116.0, 35.0])],
        _ => (0..robit::INVENTORY).map(|i| Some([8.0 + 18.0 * (i % 9) as f32, 18.0 + 18.0 * (i / 9) as f32])).collect(),
    }
}

#[mod_api::horizon_part]
impl mod_api::MenuPart for Screen {
    fn menu_slot_rules(&self, host: &dyn mod_api::Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container != mod_api::MenuContainer::Main {
            return;
        }
        event.may_place = match (self.0, event.slot) {
            (Page::Main, _) => crate::machines::charges(host, event.stack),
            (Page::Smelting, 0) => crate::machines::smelts(host, event.stack),
            (Page::Smelting, _) => false,
            _ => return,
        };
    }

    fn menu_screen(&self, _: &dyn ClientHost, _: &mut mod_api::MenuScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: W,
            height: H,
            slots: crate::machine::screen_slots(slots(self.0)),
            inventory_x: 8.0,
            inventory_y: 84.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let origin = event.origin;
        ORIGIN.set(origin);
        let page = self.0;
        let kind = |i: usize| match (page, i) {
            (Page::Main, _) => SlotKind::Power,
            (Page::Smelting, 0) => SlotKind::Input,
            (Page::Smelting, _) => SlotKind::Output,
            _ => SlotKind::Normal,
        };
        crate::gui::background(&mut *event.draw, origin, [W, H], &slots(page), kind, [8.0, 84.0]);
        let draw = &mut *event.draw;
        page_buttons(draw, origin);
        crate::gui::title(draw, origin, &tr(host, page.title(), &[]), [0.0, W], 6.0);
        let info = shown(Some(page.menu())).map(|(_, i)| i).unwrap_or_default();
        match page {
            Page::Main => draw_main(host, draw, origin, &info),
            _ => crate::gui::inventory_label(draw, origin, &tr(host, "container.inventory", &[]), [8.0, H - 94.0 + 1.0]),
        }
        if page == Page::Smelting {
            use crate::machines::warn;
            let fraction = info.progress as f32 / robit::TICKS as f32;
            let at = [origin[0] + 78.0, origin[1] + 38.0];
            if info.issues & warn::MISMATCH != 0 {
                crate::gui::progress_warned(draw, "bar", at, fraction);
            } else {
                crate::gui::progress_of(draw, "bar", at, fraction);
            }
            for (bit, slot) in [(warn::INPUT, 0), (warn::OUTPUT, 1)] {
                if info.issues & bit != 0 {
                    crate::machines::slot_warning(draw, origin, slots(page)[slot]);
                }
            }
            crate::gui::warning_tab(draw, origin, W, &crate::machines::warnings(info.issues));
            crate::gui::side_tab(draw, offset(XP, origin), true, crate::laser::XP_TAB_COLOR, "mekanism:tab/xp_containment");
        }
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenTooltipEvent<'_>) {
        if window_at(event.at) {
            return;
        }
        let Some((_, info)) = shown(Some(self.0.menu())) else { return };
        match self.0 {
            Page::Main => {
                if let Some((.., key)) = BUTTONS.iter().find(|(_, r, ..)| inside(event.at, *r)) {
                    event.lines.push(tr(host, key, &[]));
                }
                if inside(event.at, BAR) {
                    event.lines.push(energy(&info));
                }
            }
            Page::Smelting => {
                if inside(event.at, XP) {
                    event.lines.push(tr(host, "tab.mekanism.xp_containment", &[]));
                }
                event.lines.extend(crate::gui::warning_tooltip(host, event.at, W, &crate::machines::warnings(info.issues)));
            }
            _ => {}
        }
    }
}

/// `EnergyDisplay.of(container)`.
fn energy(info: &Info) -> String {
    let joules = |v: i64| crate::mb_screen::joules(v.max(0) as u64);
    format!("{}/{}", joules(info.energy), joules(info.capacity))
}

fn draw_main(host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], info: &Info) {
    let on = |v: bool| tr(host, if v { "gui.mekanism.true" } else { "gui.mekanism.false" }, &[]);
    let lines = [
        tr(host, "robit.mekanism.greeting", &[&info.name]),
        String::new(),
        tr(host, "gui.mekanism.energy", &[&energy(info)]),
        tr(host, "robit.mekanism.following", &[&on(info.follow)]),
        tr(host, "robit.mekanism.drop_pickup", &[&on(info.pickup)]),
        tr(host, "robit.mekanism.owner", &[&info.owner]),
    ];
    let screen = offset(SCREEN, origin);
    crate::mb_screen::inner_screen(draw, screen, &[], 1.0);
    for (i, line) in lines.iter().enumerate() {
        let at = [screen[0] + 2.0, screen[1] + 2.0 + 9.0 * i as f32, screen[2] - 4.0];
        crate::widgets::scroll_text(draw, crate::widgets::visible_ms(), line, at, crate::widgets::Align::Left, 1.0, crate::widgets::SCREEN_TEXT);
    }
    // `GuiHorizontalPowerBar`.
    let bar = offset([BAR[0], BAR[1], BAR[2] + 2.0, BAR[3] + 2.0], origin);
    crate::gui::sliced(draw, "mekanism:bar/base", [5.0, 5.0], 1.0, bar);
    let filled = (BAR[2] * (info.energy as f32 / info.capacity.max(1) as f32).clamp(0.0, 1.0)).round();
    if filled > 0.0 {
        crate::gui::whole(draw, "mekanism:bar/horizontal_power", [bar[0] + 1.0, bar[1] + 1.0, filled, BAR[3]], None);
    }
    let open = WINDOW.with_borrow(|w| w.as_ref().map(|w| if matches!(w, Window::Rename(_)) { Press::Rename } else { Press::Skin }));
    for (press, r, icon, _) in BUTTONS {
        crate::gui::image_button(draw, offset(r, origin), icon, open != Some(press));
    }
}

fn window_rect() -> Option<[f32; 4]> {
    WINDOW.with_borrow(|w| {
        w.as_ref().map(|w| match w {
            Window::Rename(_) => crate::windows::place(RENAME_KEY, RENAME),
            Window::Skin { .. } => crate::windows::place(SKIN_KEY, SKINS),
        })
    })
}

/// Whether `at`, from the screen's corner, is on the open window.
fn window_at(at: [f32; 2]) -> bool {
    window_rect().is_some_and(|r| inside(at, r))
}

fn close_window() {
    WINDOW.set(None);
}

/// `screen_render_post`: the page buttons beside every page.
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderPostEvent<'_>) {
    if !is_page(event.screen.menu) {
        return;
    }
    let origin = [event.screen.rect[0], event.screen.rect[1]];
    let mouse = event.screen.mouse;
    let draw = &mut *event.draw;
    // The port's own pages draw theirs under their windows (`menu_screen_draw`).
    if matches!(shown(event.screen.menu), Some((Page::Crafting | Page::Repair, _))) {
        page_buttons(draw, origin);
    }
    let local = [mouse[0] - origin[0], mouse[1] - origin[1]];
    let skin = shown(event.screen.menu).zip(window_rect()).and_then(|((_, info), win)| {
        WINDOW.with_borrow(|w| match w {
            Some(Window::Skin { row, .. }) => skin_at(&info.skins, *row, [local[0] - win[0], local[1] - win[1]]).map(|s| skin_name(host, s)),
            _ => None,
        })
    });
    if let Some(name) = skin {
        let _ = draw.gui_tooltip(&[mod_api::Text::literal(tr(host, "robit.mekanism.skin", &[&name]))], mouse);
    }
    let over = (0..ICONS.len()).find(|n| inside(mouse, offset(page_button(*n), origin)));
    if let Some(n) = over.filter(|_| !window_at(local)) {
        let _ = draw.gui_tooltip(&[mod_api::Text::literal(tr(host, Page::ALL[n].title(), &[]))], mouse);
    }
}

/// The side tab with the five pages (`GuiRobit.addGuiElements`).
fn page_buttons(draw: &mut dyn DrawContext, origin: [f32; 2]) {
    crate::gui::side_holder(draw, offset(HOLDER, origin), false, crate::gui::tab_color::PLAIN);
    for (n, icon) in ICONS.iter().enumerate() {
        crate::gui::image_button(draw, offset(page_button(n), origin), icon, true);
    }
}

/// `RobitSkinPreviewPiP`: the Robit in `skin`, turning four degrees a tick and going through its
/// textures twice a second.
fn preview(draw: &mut dyn DrawContext, cell: [f32; 4], skin: &str, millis: u64) {
    let ticks = millis as f64 / 50.0;
    let yaw = -((ticks * 4.0) % 360.0) as f32;
    *PREVIEW.lock().unwrap() = Some((skin.to_owned(), (ticks / 10.0) as usize % textures(skin).len().max(1)));
    let view = GuiEntityView::new([cell[0], cell[1], cell[0] + cell[2], cell[1] + cell[3]], cell[3], 0.0, GuiEntityLook::Turned { yaw, pitch: 0.0 });
    let _ = draw.entity(&GuiEntity::kind(robit::ID), view);
    *PREVIEW.lock().unwrap() = None;
}

fn skin_name(host: &dyn ClientHost, skin: &str) -> String {
    let (ns, path) = skin.split_once(':').unwrap_or(("minecraft", skin));
    tr(host, &format!("robit_skin.{ns}.{}", path.replace('/', ".")), &[])
}

/// The skin under `at` (from the window's corner).
fn skin_at(skins: &[String], row: usize, at: [f32; 2]) -> Option<&String> {
    let cell = |v: f32| (0.0..3.0 * SKIN_CELL).contains(&v).then_some((v / SKIN_CELL) as usize);
    let (x, y) = (cell(at[0] - SKIN_LIST[0])?, cell(at[1] - SKIN_LIST[1])?);
    skins.get((row + y) * 3 + x)
}

/// The last row the list scrolls to (`GuiScrollBar`: three rows show).
fn last_row(skins: usize) -> usize {
    skins.div_ceil(3).saturating_sub(3)
}

/// `screen_render_foreground`: the open window.
pub fn render_window(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderForegroundEvent<'_>) {
    let Some((Page::Main, info)) = shown(event.screen.menu) else { return };
    let origin = [event.screen.rect[0], event.screen.rect[1]];
    ORIGIN.set(origin);
    let mouse = event.screen.mouse;
    let draw = &mut *event.draw;
    crate::windows::gui(draw.size());
    let Some(rect) = window_rect() else { return };
    let win = offset(rect, origin);
    let corner = [win[0], win[1]];
    let at = |r: [f32; 4]| offset(r, corner);
    let button = |draw: &mut dyn DrawContext, r: [f32; 4], key: &str| {
        crate::gui::text_button(draw, at(r), &tr(host, key, &[]), true, inside(mouse, at(r)));
    };
    WINDOW.with_borrow_mut(|w| {
        let Some(w) = w else { return };
        crate::gui::floating_window(draw, win);
        crate::gui::close_button(draw, at(CLOSE), inside(mouse, at(CLOSE)));
        match w {
            Window::Rename(field) => {
                crate::gui::title(draw, corner, &tr(host, "robit.mekanism.rename", &[]), [12.0, win[2]], 7.0);
                let r = at(RENAME_FIELD);
                draw.fill(r, 0xFF_A0_A0_A0);
                draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], 0xFF_00_00_00);
                field.draw(draw, host.millis(), r, [2.0, 2.0], 0xFF_E0_E0_E0);
                button(draw, RENAME_CONFIRM, "button.mekanism.confirm");
            }
            Window::Skin { chosen, row } => {
                crate::gui::title(draw, corner, &tr(host, "robit.mekanism.skin.select", &[]), [12.0, win[2]], 7.0);
                let over = skin_at(&info.skins, *row, [mouse[0] - win[0], mouse[1] - win[1]]);
                for i in 0..9 {
                    let cell = at([SKIN_LIST[0] + SKIN_CELL * (i % 3) as f32, SKIN_LIST[1] + SKIN_CELL * (i / 3) as f32, SKIN_CELL, SKIN_CELL]);
                    let skin = info.skins.get(*row * 3 + i);
                    if skin.is_some_and(|s| s == chosen) {
                        crate::mb_screen::inner_screen(draw, cell, &[], 1.0);
                    } else {
                        crate::gui::holder(draw, cell);
                    }
                    let Some(skin) = skin else { continue };
                    preview(draw, cell, skin, crate::widgets::visible_ms());
                    if over == Some(skin) {
                        draw.fill(cell, 0x70_FF_EA_00);
                    }
                }
                let last = last_row(info.skins.len());
                let track = at([SKIN_LIST[0] + 3.0 * SKIN_CELL + 5.0, SKIN_LIST[1] + 1.0, 4.0, 3.0 * SKIN_CELL - 2.0]);
                crate::gui::scroll_bar(draw, track, if last == 0 { 0.0 } else { *row as f32 / last as f32 });
                button(draw, SKIN_CANCEL, "button.mekanism.cancel");
                button(draw, SKIN_CONFIRM, "button.mekanism.confirm");
            }
        }
    });
}

/// Confirms the rename (`GuiRobitRename.changeName`).
fn confirm_name(text: &str) {
    if robit::has_content(text.trim()) {
        act(op::RENAME, text.trim().to_owned());
        close_window();
    }
}

/// A press on the open window, `at` from the screen's corner.
fn press_window(host: &dyn ClientHost, at: [f32; 2], rect: [f32; 4], info: &Info, shift: bool) {
    let rel = [at[0] - rect[0], at[1] - rect[1]];
    if inside(rel, CLOSE) {
        crate::gui::click_sound(host);
        return close_window();
    }
    let mut done = None;
    WINDOW.with_borrow_mut(|w| match w {
        Some(Window::Rename(field)) => {
            if inside(rel, RENAME_CONFIRM) {
                done = Some(Act { op: op::RENAME, text: field.text().to_owned() });
            } else if inside(rel, RENAME_FIELD) {
                field.click(Some(rel[0] - RENAME_FIELD[0] - 2.0), shift);
            } else {
                crate::windows::press(RENAME_KEY, rect, ORIGIN.get(), at);
            }
        }
        Some(Window::Skin { chosen, row }) => {
            if inside(rel, SKIN_CONFIRM) || inside(rel, SKIN_CANCEL) {
                let text = if inside(rel, SKIN_CONFIRM) { chosen.clone() } else { info.skin.clone() };
                done = Some(Act { op: op::SKIN, text });
            } else if let Some(skin) = skin_at(&info.skins, *row, rel) {
                chosen.clone_from(skin);
            } else {
                crate::windows::press(SKIN_KEY, rect, ORIGIN.get(), at);
            }
        }
        None => {}
    });
    let Some(press) = done else { return };
    crate::gui::click_sound(host);
    if press.op == op::RENAME {
        confirm_name(&press.text);
    } else {
        if press.text != info.skin {
            act(op::SKIN, press.text);
        }
        close_window();
    }
}

pub fn clicked(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    let Some((page, info)) = shown(event.screen.menu) else { return Flow::Continue };
    let origin = [event.screen.rect[0], event.screen.rect[1]];
    let at = [event.screen.mouse[0] - origin[0], event.screen.mouse[1] - origin[1]];
    ORIGIN.set(origin);
    if let Some(rect) = window_rect().filter(|r| inside(at, *r)) {
        if event.button == 0 {
            press_window(host, at, rect, &info, event.modifiers & 1 != 0);
        }
        return Flow::Cancel;
    }
    if event.button != 0 {
        return Flow::Continue;
    }
    if let Some(n) = (0..ICONS.len()).find(|n| inside(at, page_button(*n))) {
        crate::gui::click_sound(host);
        if Page::ALL[n] != page {
            act(n as i32, String::new());
        }
        return Flow::Cancel;
    }
    if page == Page::Smelting && inside(at, XP) {
        crate::gui::click_sound(host);
        act(op::COLLECT_XP, String::new());
        return Flow::Cancel;
    }
    if page != Page::Main {
        return Flow::Continue;
    }
    let Some((press, ..)) = BUTTONS.iter().find(|(_, r, ..)| inside(at, *r)) else { return Flow::Continue };
    crate::gui::click_sound(host);
    match press {
        Press::Act(op) => act(*op, String::new()),
        Press::Rename => {
            let mut field = Field::standalone(50, |c| !c.is_control());
            field.click(Some(0.0), false);
            crate::windows::reopen(RENAME_KEY, RENAME, origin);
            WINDOW.set(Some(Window::Rename(Box::new(field))));
        }
        Press::Skin => {
            crate::windows::reopen(SKIN_KEY, SKINS, origin);
            WINDOW.set(Some(Window::Skin { chosen: info.skin, row: 0 }));
        }
    }
    Flow::Cancel
}

pub fn scrolled(event: &mod_api::ScreenMouseScrolledPreEvent<'_>) -> Flow {
    let Some((Page::Main, info)) = shown(event.screen.menu) else { return Flow::Continue };
    WINDOW.with_borrow_mut(|w| {
        let Some(Window::Skin { row, .. }) = w else { return Flow::Continue };
        let last = last_row(info.skins.len());
        *row = if event.scroll[1] > 0.0 { row.saturating_sub(1) } else { (*row + 1).min(last) };
        Flow::Cancel
    })
}

pub fn key_pressed(host: &dyn ClientHost, event: &mod_api::ScreenKeyPressedPreEvent<'_>) -> Flow {
    if !is_page(event.screen.menu) || window_rect().is_none() {
        return Flow::Continue;
    }
    let mut confirm = None;
    match event.key {
        "key.keyboard.escape" => close_window(),
        "key.keyboard.enter" | "key.keyboard.keypad.enter" => {
            WINDOW.with_borrow(|w| {
                if let Some(Window::Rename(f)) = w {
                    confirm = Some(f.text().to_owned());
                }
            });
        }
        key => WINDOW.with_borrow_mut(|w| {
            if let Some(Window::Rename(f)) = w {
                f.edit_key(host, key, event.modifiers);
            }
        }),
    }
    if let Some(text) = confirm {
        confirm_name(&text);
    }
    Flow::Cancel
}

pub fn char_typed(event: &mod_api::ScreenCharTypedPreEvent<'_>) -> Flow {
    if !is_page(event.screen.menu) {
        return Flow::Continue;
    }
    WINDOW.with_borrow_mut(|w| {
        let Some(Window::Rename(f)) = w else { return Flow::Continue };
        f.type_char(event.c);
        Flow::Cancel
    })
}

pub fn closed() {
    close_window();
    *SHOWN.lock().unwrap() = None;
}

pub fn client_tick(host: &mut dyn ClientHost) {
    follow_entities(&*host);
    let pending = std::mem::take(&mut *PENDING.lock().unwrap());
    if let Some(token) = ACT.get() {
        for press in pending {
            let _ = token.send(host, &press);
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    for page in [Page::Main, Page::Inventory, Page::Smelting] {
        r.menu_part(page.menu(), Screen(page));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slots_lie_in_the_panel() {
        for page in [Page::Main, Page::Inventory, Page::Smelting] {
            crate::gui::assert_slots_inside(page.menu(), [W, H], 84.0, &slots(page));
        }
    }

    #[test]
    fn a_moving_robit_steps_through_its_textures() {
        let still = step(None, "mekanism:pan".into(), [0.0; 3], 0);
        assert_eq!(still.frame, 0);
        let still = step(Some(still), "mekanism:pan".into(), [0.0; 3], 3);
        assert_eq!(still.frame, 0);
        let mut now = still;
        for t in 1..=18 {
            now = step(Some(now), "mekanism:pan".into(), [t as f64, 0.0, 0.0], t);
        }
        assert_eq!((textures("mekanism:pan").len(), now.frame), (6, 0), "six steps go once round");
        assert_eq!(textures("other:gone"), textures(robit::BASE_SKIN));
    }

    #[test]
    fn the_skin_list_scrolls_by_rows_of_three() {
        assert_eq!((last_row(9), last_row(10), last_row(13)), (0, 1, 2));
        let skins: Vec<String> = (0..13).map(|i| i.to_string()).collect();
        assert_eq!(skin_at(&skins, 0, [7.0, 19.0]), Some(&"0".to_owned()));
        assert_eq!(skin_at(&skins, 2, [7.0, 19.0 + 96.0]), Some(&"12".to_owned()));
        assert_eq!(skin_at(&skins, 2, [60.0, 19.0 + 96.0]), None);
        assert_eq!(skin_at(&skins, 0, [2.0, 19.0]), None);
    }
}
