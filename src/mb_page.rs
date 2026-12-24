//! The second screens of Generators' multiblocks (`GuiTurbineStats`, `GuiFissionReactorStats`,
//! `GuiFusionReactorHeat`, `…Fuel`, `…Stats`): each a menu type of its own without slots or the
//! player's inventory (`GeneratorsContainerTypes.registerEmpty`, `EmptyTileContainer`), opened by
//! the tabs of the block's screen (`PacketGeneratorsTileButtonPress`).
//!
//! A menu's one declared slot and the inventory it always has are laid out off the screen. While
//! someone has a page open, the block it was opened from sends it the same values its main
//! screen's menu data carries whenever they change. The page closes when the structure breaks,
//! and when the block stops feeding it (it is gone, or its chunk isn't loaded).

use mod_api::{ClientHost, DrawContext, LevelRef, MenuKey, MenuReplace, PayloadCodec, PayloadId, Registrar, ServerHost, Text, ToClient};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Where a slot nobody may see goes: a hidden one would refuse to open.
const OFF: f32 = -10_000.0;
/// The button id a page is opened by, on the block's screen and on other pages: this plus its
/// index in [`PAGES`].
pub const BUTTON: i32 = 100;
/// The button id that goes back to the block's own screen.
pub const MAIN: i32 = 99;
/// Ticks a page may go without its block ticking before it closes.
const STARVED: u32 = 40;

/// One page: its menu id, title key, size, what it draws and tells, and whether the block at a
/// position belongs to a formed structure of its kind.
pub struct Page {
    pub id: &'static str,
    pub title: &'static str,
    pub size: [f32; 2],
    pub draw: fn(&dyn ClientHost, &mut dyn DrawContext, [f32; 2], &[i32]),
    pub tooltip: fn(&dyn ClientHost, [f32; 2], &[i32], &mut Vec<String>),
    pub click: fn([f32; 2], &[i32]) -> Option<i32>,
    pub formed: fn(&dyn mod_api::Host, LevelRef, [i32; 3]) -> bool,
}

pub const TURBINE_STATS: usize = 0;
pub const FISSION_STATS: usize = 1;
/// The fusion reactor's heat page; fuel and stats follow it.
pub const FUSION: usize = 2;

static PAGES: [&Page; 5] = [&crate::turbine::STATS_PAGE, &crate::fission::STATS_PAGE, &crate::fusion::PAGES[0], &crate::fusion::PAGES[1], &crate::fusion::PAGES[2]];

/// The values the page of `menu` shows (`mekanism:mb_page`).
#[derive(PayloadCodec)]
pub struct Info {
    menu: String,
    values: Vec<i32>,
}

struct Session {
    page: usize,
    dimension: String,
    pos: [i32; 3],
    sent: Vec<i32>,
    /// Ticks since the block last fed the page.
    starved: u32,
}

static MENU_KEYS: [OnceLock<MenuKey>; PAGES.len()] = [const { OnceLock::new() }; PAGES.len()];
static INFO_TOKEN: OnceLock<ToClient<Info>> = OnceLock::new();
/// Who has a page open, on the server.
static SESSIONS: Mutex<Option<HashMap<u128, Session>>> = Mutex::new(None);
/// The page this client shows, by menu id, and its values.
static SHOWN: Mutex<(&str, Vec<i32>)> = Mutex::new(("", Vec::new()));

/// The page a button opens.
fn page_of(button: i32) -> Option<usize> {
    usize::try_from(button.checked_sub(BUTTON)?).ok().filter(|p| *p < PAGES.len())
}

/// A tab pressed on the screen of the block at `pos`: its page replaces the screen. Returns
/// whether `button` was a page's.
pub fn press(host: &mut dyn ServerHost, uuid: u128, pos: [i32; 3], button: i32) -> bool {
    let Some(page) = page_of(button) else { return false };
    let def = PAGES[page];
    let Some(player) = host.player(uuid) else { return true };
    if !player.level(&*host).is_some_and(|level| (def.formed)(&*host, level, pos)) {
        return true;
    }
    let key = match MENU_KEYS[page].get() {
        Some(k) => *k,
        None => {
            let Some(k) = host.menu_keys().into_iter().find(|k| k.id(&*host) == def.id) else { return true };
            *MENU_KEYS[page].get_or_init(|| k)
        }
    };
    if matches!(player.open_mod_menu(host, key, Text::translate(def.title, vec![]), Vec::new(), Some(pos), MenuReplace::InPlace), Ok(Some(_))) {
        let dimension = host.dimension().to_owned();
        SESSIONS.lock().unwrap().get_or_insert_with(HashMap::new).insert(uuid, Session { page, dimension, pos, sent: Vec::new(), starved: 0 });
    }
    true
}

pub fn closed(event: &mod_api::MenuClosedEvent) {
    if let Some(m) = SESSIONS.lock().unwrap().as_mut() {
        m.remove(&event.uuid);
    }
}

fn watchers(dimension: &str, pos: [i32; 3]) -> Vec<u128> {
    let sessions = SESSIONS.lock().unwrap();
    sessions.iter().flatten().filter(|(_, s)| s.pos == pos && s.dimension == dimension).map(|(u, _)| *u).collect()
}

/// Whether someone has a page of the block at `pos` open.
pub fn viewed(dimension: &str, pos: [i32; 3]) -> bool {
    SESSIONS.lock().unwrap().iter().flatten().any(|(_, s)| s.pos == pos && s.dimension == dimension)
}

/// The structure is gone: the pages opened from the block at `pos` close
/// (`TileEntityMultiblock.onUpdateServer`).
pub fn close(host: &mut dyn ServerHost, pos: [i32; 3]) {
    for uuid in watchers(host.dimension(), pos) {
        host.close_menu(uuid);
    }
}

/// Sends the block's values to every page open from it that hasn't got them.
pub fn update(host: &mut dyn ServerHost, pos: [i32; 3], values: &[i32]) {
    let Some(token) = INFO_TOKEN.get() else { return };
    for uuid in watchers(host.dimension(), pos) {
        let stale = SESSIONS.lock().unwrap().as_mut().and_then(|m| m.get_mut(&uuid)).and_then(|s| feed(s, values));
        if let Some(page) = stale
            && let Some(player) = host.player(uuid)
        {
            let _ = token.send(host, player, &Info { menu: PAGES[page].id.to_owned(), values: values.to_vec() });
        }
    }
}

/// The block fed a page: the page to send `values` to, if it hasn't got them.
fn feed(s: &mut Session, values: &[i32]) -> Option<usize> {
    s.starved = 0;
    if s.sent == values {
        return None;
    }
    s.sent = values.to_vec();
    Some(s.page)
}

struct PagePart(&'static Page);

#[mod_api::horizon_part]
impl mod_api::MenuPart for PagePart {
    fn menu_screen(&self, _: &dyn ClientHost, _: &mut mod_api::MenuScreenEvent<'_>) -> Option<mod_api::Screen> {
        *SHOWN.lock().unwrap() = (self.0.id, Vec::new());
        crate::text_input::reset();
        Some(mod_api::Screen {
            width: self.0.size[0],
            height: self.0.size[1],
            slots: crate::machine::screen_slots(vec![Some([OFF, OFF])]),
            inventory_x: OFF,
            inventory_y: OFF,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn menu_screen_click(&self, _: &dyn ClientHost, event: &mut mod_api::MenuScreenClickEvent<'_>) -> Option<i32> {
        let values = SHOWN.lock().unwrap().1.clone();
        (self.0.click)(event.at, &values)
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenTooltipEvent<'_>) {
        let values = SHOWN.lock().unwrap().1.clone();
        (self.0.tooltip)(host, event.at, &values, &mut *event.lines);
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let values = SHOWN.lock().unwrap().1.clone();
        // The panel alone: no slots, no inventory (`EmptyTileContainer`).
        crate::gui::window(&mut *event.draw, [ox, oy, self.0.size[0], self.0.size[1]]);
        (self.0.draw)(host, &mut *event.draw, [ox, oy], &values);
    }

    /// A tab to another page, or back to the block's screen.
    fn menu_button_click(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonClickEvent<'_>) {
        let uuid = event.context.player;
        let Some(pos) = SESSIONS.lock().unwrap().as_ref().and_then(|m| m.get(&uuid).map(|s| s.pos)) else { return };
        if event.context.id != MAIN {
            press(host, uuid, pos, event.context.id);
            return;
        }
        let Some(player) = host.player(uuid) else { return };
        if let Some(level) = player.level(&*host)
            && (self.0.formed)(&*host, level, pos)
            && let Some(entity) = host.block_entity(level, pos)
        {
            let _ = player.open_menu(host, entity);
        }
    }

    /// Near the block, as any block's menu, and only while the block still feeds the page.
    fn blockless_menu_still_valid(&self, _: &dyn mod_api::LoopContext, event: &mut mod_api::BlocklessMenuStillValidEvent<'_>) {
        if let Some(s) = SESSIONS.lock().unwrap().as_mut().and_then(|m| m.get_mut(&event.player)) {
            s.starved += 1;
            event.valid = s.starved <= STARVED && crate::mb_slots::near(event.eye, s.pos);
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    for page in PAGES {
        r.menu_part(page.id, PagePart(page));
    }
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Info>(PayloadId("mekanism:mb_page".into()), |info, _| {
        let mut shown = SHOWN.lock().unwrap();
        if shown.0 == info.menu {
            shown.1 = info.values;
        }
        Ok(())
    });
    let _ = INFO_TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_buttons_open_only_pages() {
        assert_eq!(page_of(BUTTON), Some(0));
        assert_eq!(page_of(BUTTON + 4), Some(4));
        assert_eq!(page_of(BUTTON + 5), None);
        assert_eq!(page_of(MAIN), None);
        assert_eq!(page_of(i32::MIN), None);
        assert_eq!(PAGES[FUSION].id, "mekanismgenerators:fusion_reactor_heat");
        assert_eq!(PAGES[TURBINE_STATS].id, "mekanismgenerators:turbine_stats");
        assert_eq!(PAGES[FISSION_STATS].id, "mekanismgenerators:fission_reactor_stats");
    }

    #[test]
    fn a_fed_page_gets_only_new_values() {
        let mut s = Session { page: 1, dimension: String::new(), pos: [0; 3], sent: Vec::new(), starved: 30 };
        assert_eq!(feed(&mut s, &[1, 2]), Some(1));
        assert_eq!((s.starved, feed(&mut s, &[1, 2])), (0, None));
        assert_eq!(feed(&mut s, &[1, 3]), Some(1));
    }

    /// Every page's menu is declared with its one slot and no data, or it never opens.
    #[test]
    fn every_page_has_its_menu_file() {
        for page in PAGES {
            let (space, name) = page.id.split_once(':').unwrap();
            for root in ["data", "tools/overrides/data"] {
                let path = format!("{}/{root}/{space}/horizon/menu/{name}.json", env!("CARGO_MANIFEST_DIR"));
                let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
                assert!(text.contains("\"slots\": 1") && text.contains("\"data_slots\": 0"), "{path}: {text}");
            }
        }
    }
}
