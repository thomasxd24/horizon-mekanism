//! The QIO frequency select screens (`GuiQIOTileFrequencySelect`, `GuiQIOItemFrequencySelect`):
//! screens of their own, opened by the tab on the left edge of every QIO block's screen and of
//! the portable dashboard's (`GuiQIOFrequencyTab`), with [`crate::freq_select`]'s part and a
//! button back. Also a frequency's colour (`QIOFrequency.color`), the QIO's own world data.

use crate::entangloporter::Key;
use crate::freq_select::{Selector, Target};
use crate::mb_screen::inside;
use crate::teleporter::{COLORS, step_color};
use mod_api::{ClientHost, Compound, DrawContext, Hand, MenuKey, MenuReplace, PlayerRef, Registrar, ServerHost, Tag, Text};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

pub const KIND: &str = "qio";
/// World data: each frequency's colour.
const COLORS_SECTION: &str = "frequency_colors_qio";
/// `QIOFrequency.color` at first: `EnumColor.INDIGO`, registered as light blue.
const DEFAULT_COLOR: &str = "light_blue";
/// The block's colour (`TileEntityQIOComponent.lastColor`), for its tint.
pub const BLOCK_COLOR: &str = "qio_color";

/// The menus, for a block and for the item in a hand (`MekanismContainerTypes`).
pub const TILE_MENU: &str = "mekanism:qio_frequency_select_tile";
pub const ITEM_MENU: &str = "mekanism:qio_frequency_select_item";
/// The tab's button on the screens that have it.
pub const OPEN: i32 = 712;
/// The button back to the block's or item's own screen.
const BACK: i32 = 1;
const SIZE: [f32; 2] = [176.0, 155.0];
const BACK_BUTTON: [f32; 4] = [6.0, 6.0, 14.0, 14.0];
/// `GuiQIOFrequencyTab`.
pub const TAB: [f32; 4] = [-26.0, 6.0, 26.0, 26.0];
const OFF: [f32; 2] = [-10_000.0, -10_000.0];

fn selector(menu: &'static str) -> Selector {
    Selector { menu, y: 17.0, color: true, size: SIZE }
}

/// A frequency's colour, as a place in [`COLORS`].
pub fn color_of(key: &Key) -> usize {
    match crate::world_data::section(COLORS_SECTION).as_ref().and_then(|c| c.get(&key.encode().as_str().into())) {
        Some(Tag::Byte(b)) => (*b.max(&0) as usize).min(COLORS.len() - 1),
        _ => COLORS.iter().position(|(name, _)| *name == DEFAULT_COLOR).unwrap_or(0),
    }
}

fn set_color(key: &Key, color: usize) {
    let mut c = crate::world_data::section(COLORS_SECTION).unwrap_or_default();
    c.insert(key.encode().as_str().into(), Tag::Byte(color as i8));
    crate::world_data::set_section(COLORS_SECTION, c);
}

/// `key` was deleted: made again, it starts with the default colour.
pub fn forget_color(key: &Key) {
    let Some(mut c) = crate::world_data::section(COLORS_SECTION) else { return };
    if c.remove(&key.encode().as_str().into()).is_some() {
        crate::world_data::set_section(COLORS_SECTION, c);
    }
}

/// `PacketSetFrequencyColor`: the next or the previous colour.
pub fn step(key: &Key, next: bool) {
    set_color(key, step_color(color_of(key), next));
}

/// `TileEntityQIOComponent.onUpdateServer`, after [`crate::frequencies::prune`]: the block takes
/// its frequency's colour.
pub fn update_block(nbt: &mut Compound) {
    match crate::frequencies::of(nbt) {
        Some(k) => {
            nbt.insert(BLOCK_COLOR.into(), Tag::Byte(color_of(&k) as i8));
        }
        // A client keeps what an update tag leaves out, so having none is sent too.
        None if nbt.contains_key(&BLOCK_COLOR.into()) => {
            nbt.insert(BLOCK_COLOR.into(), Tag::Byte(-1));
        }
        None => {}
    }
}

pub fn draw_tab(draw: &mut dyn DrawContext, origin: [f32; 2]) {
    let r = [origin[0] + TAB[0], origin[1] + TAB[1], TAB[2], TAB[3]];
    crate::gui::side_tab(draw, r, true, crate::gui::tab_color::QIO_FREQUENCY, "mekanism:button/frequency");
}

/// The tab's button when `at` is on it.
pub fn tab_click(at: [f32; 2], right: bool) -> Option<i32> {
    (!right && inside(at, TAB)).then_some(OPEN)
}

pub fn tab_tooltip(host: &dyn ClientHost, at: [f32; 2], lines: &mut Vec<String>) {
    if inside(at, TAB) {
        lines.push(crate::mb_screen::tr(host, "qio.mekanism.set_frequency", &[]));
    }
}

static MENU_KEYS: [OnceLock<MenuKey>; 2] = [const { OnceLock::new() }; 2];
/// The hand each player picks a frequency for the dashboard in.
static HANDS: Mutex<BTreeMap<u128, Hand>> = Mutex::new(BTreeMap::new());

fn open(host: &mut dyn ServerHost, player: PlayerRef, menu: &'static str, pos: Option<[i32; 3]>) -> Option<i32> {
    let slot = &MENU_KEYS[usize::from(menu == ITEM_MENU)];
    let key = match slot.get() {
        Some(k) => *k,
        None => {
            let k = host.menu_keys().into_iter().find(|k| k.id(&*host) == menu)?;
            *slot.get_or_init(|| k)
        }
    };
    let title = Text::translate("qio.mekanism.qio_frequency_select", vec![]);
    player.open_mod_menu(host, key, title, Vec::new(), pos, MenuReplace::InPlace).ok()?
}

/// The tab of the block at `pos` (`ClickedTileButton.QIO_FREQUENCY_SELECT`).
pub fn open_tile(host: &mut dyn ServerHost, uuid: u128, pos: [i32; 3]) -> Option<()> {
    let player = host.player(uuid)?;
    let dimension = host.dimension().to_owned();
    let window = open(host, player, TILE_MENU, Some(pos))?;
    crate::freq_select::opened(host, uuid, TILE_MENU, KIND, Target::Block(dimension, pos), window);
    Some(())
}

/// The tab of the dashboard in `hand` (`ClickedItemButton.QIO_FREQUENCY_SELECT`).
pub fn open_item(host: &mut dyn ServerHost, uuid: u128, hand: Hand) -> Option<()> {
    let player = host.player(uuid)?;
    let window = open(host, player, ITEM_MENU, None)?;
    HANDS.lock().unwrap().insert(uuid, hand);
    crate::freq_select::opened(host, uuid, ITEM_MENU, KIND, Target::Item, window);
    Some(())
}

/// The frequency of the dashboard whose screen this is.
pub fn picked(host: &mut dyn ServerHost, uuid: u128) -> Option<Key> {
    let hand = HANDS.lock().unwrap().get(&uuid).copied()?;
    crate::portable_qio::key_in(host, uuid, hand)
}

pub fn pick(host: &mut dyn ServerHost, uuid: u128, key: &Key) {
    let Some(hand) = HANDS.lock().unwrap().get(&uuid).copied() else { return };
    let _ = crate::portable_qio::link(host, uuid, hand, key);
}

struct Screen(&'static str);

#[mod_api::horizon_part]
impl mod_api::MenuPart for Screen {
    /// The hidden slot takes nothing.
    fn menu_slot_rules(&self, _: &dyn mod_api::Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main {
            event.may_place = false;
        }
    }

    /// No inventory on the screen (`EmptyTileContainer`, `IEmptyContainer`).
    fn menu_screen(&self, _: &dyn ClientHost, _: &mut mod_api::MenuScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen { width: SIZE[0], height: SIZE[1], slots: crate::machine::screen_slots(vec![Some(OFF)]), inventory_x: OFF[0], inventory_y: OFF[1], own_background: true, own_labels: true, ..Default::default() })
    }

    fn menu_screen_click(&self, _: &dyn ClientHost, event: &mut mod_api::MenuScreenClickEvent<'_>) -> Option<i32> {
        (!event.right && inside(event.at, BACK_BUTTON)).then_some(BACK)
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenTooltipEvent<'_>) {
        selector(self.0).tooltip(host, event.at, event.lines);
        if inside(event.at, BACK_BUTTON) {
            event.lines.push(crate::mb_screen::tr(host, "gui.mekanism.back", &[]));
        }
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let origin = event.origin;
        crate::gui::background(&mut *event.draw, origin, SIZE, &[], |_| crate::gui::SlotKind::Normal, OFF);
        let draw = &mut *event.draw;
        crate::gui::title(draw, origin, &crate::mb_screen::tr(host, "qio.mekanism.qio_frequency_select", &[]), [17.0, SIZE[0]], 5.0);
        selector(self.0).draw(host, draw, origin);
        let back = [origin[0] + BACK_BUTTON[0], origin[1] + BACK_BUTTON[1], BACK_BUTTON[2], BACK_BUTTON[3]];
        crate::gui::image_button(draw, back, "mekanism:button/back", true);
    }

    fn menu_button_click(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonClickEvent<'_>) {
        if event.context.id != BACK {
            return;
        }
        let uuid = event.context.player;
        if self.0 == ITEM_MENU {
            let hand = HANDS.lock().unwrap().get(&uuid).copied();
            if let Some(hand) = hand {
                let _ = crate::portable_qio::open_held(host, uuid, hand);
            }
        } else if let Some(pos) = crate::freq_select::block_of(uuid) {
            crate::machines::open_machine_menu(host, pos, uuid);
        }
    }

    /// Near the block while it stands there, or with the dashboard in the hand (checked by
    /// [`tick`]).
    fn blockless_menu_still_valid(&self, _: &dyn mod_api::LoopContext, event: &mut mod_api::BlocklessMenuStillValidEvent<'_>) {
        if let Some(p) = event.pos {
            event.valid = crate::mb_slots::near(event.eye, p);
        }
    }
}

/// Every server tick: the screen of a dashboard that left the hand, or of a block that is gone or
/// no longer the player's to use, closes.
pub fn tick(host: &mut dyn ServerHost) {
    for (uuid, menu, target) in crate::freq_select::open_screens() {
        let valid = match (&target, menu) {
            (Target::Item, ITEM_MENU) => {
                let hand = HANDS.lock().unwrap().get(&uuid).copied();
                hand.is_some_and(|h| crate::portable_qio::holds(host, uuid, h))
            }
            (Target::Block(dimension, pos), TILE_MENU) => {
                let nbt = host.level(dimension).and_then(|l| host.block_entity(l, *pos)).and_then(|b| b.data(&*host));
                nbt.is_some_and(|n| crate::security::can_access(host, &crate::personal::Security::read(&n), uuid))
            }
            _ => true,
        };
        if !valid {
            host.close_menu(uuid);
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    r.menu_part(TILE_MENU, Screen(TILE_MENU));
    r.menu_part(ITEM_MENU, Screen(ITEM_MENU));
}

/// `QIOBlockTintSource`: a placed QIO block takes its frequency's colour, white without one.
pub struct BlockTint;

/// The colour a block entity's client data holds.
fn tint(nbt: Option<&Compound>) -> u32 {
    match nbt.and_then(|c| c.get(&BLOCK_COLOR.into())) {
        Some(Tag::Byte(b)) if *b >= 0 => 0xFF00_0000 | COLORS[(b.unsigned_abs() as usize).min(COLORS.len() - 1)].1,
        _ => 0xFFFF_FFFF,
    }
}

impl mod_api::BlockTintSource for BlockTint {
    fn color(&self, _: &mod_api::BlockState, _: &dyn mod_api::BlockMetadata) -> u32 {
        0xFFFF_FFFF
    }
    fn color_in_world(&self, _: &mod_api::BlockState, _: &dyn mod_api::BlockMetadata, level: &dyn mod_api::BlockAndTintGetter, pos: [i32; 3]) -> u32 {
        tint(level.model_data(pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frequencies::{add, all, delete, deleted, maker, prune};

    #[test]
    fn a_frequency_keeps_its_colour_until_it_is_deleted() {
        let _world = crate::world_data::test_guard();
        let (me, other) = (7001, 7002);
        let k = Key { owner: None, trusted: false, name: "select-a".into() };
        add(KIND, &k, me);
        let mut nbt = Compound::new();
        nbt.insert("frequency".into(), Tag::String(k.encode().as_str().into()));
        assert_eq!(COLORS[color_of(&k)], ("light_blue", 0x559EFF));
        step(&k, true);
        assert_eq!(COLORS[color_of(&k)].0, "lime");
        update_block(&mut nbt);
        assert_eq!(tint(Some(&nbt)), 0xFF00_0000 | COLORS[color_of(&k)].1);
        assert!(!delete(KIND, &k, other) && delete(KIND, &k, me));
        assert!(deleted(KIND, &k) && !all(KIND).contains(&k));
        // A block on it loses it on its next tick, and its tint with it.
        prune(KIND, &mut nbt);
        update_block(&mut nbt);
        assert!(crate::frequencies::of(&nbt).is_none());
        assert_eq!(tint(Some(&nbt)), 0xFFFF_FFFF);
        // Made again, it is its new maker's, in the default colour.
        add(KIND, &k, other);
        assert!(!deleted(KIND, &k) && maker(KIND, &k) == Some(other));
        assert_eq!(COLORS[color_of(&k)].0, DEFAULT_COLOR);
    }
}
