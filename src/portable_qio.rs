//! The portable QIO dashboard (`ItemPortableQIODashboard`): a QIO dashboard in the hand.
//!
//! Its frequency is taken from a QIO block by sneak-using it on the block (its named frequency
//! or frequency item), or from the frequency item in the other hand by sneak-using it in the
//! air. Using it opens a six-row chest screen
//! with the frequency's items, most first, 45 a page; the bottom row turns pages and shows the
//! totals. A click on an item puts up to a stack of it in your inventory; a click on a stack in
//! your inventory stores it. Mekanism's screen (crafting grids, search, sorting, the cursor
//! carrying items) is a Java screen; this is a vanilla chest screen.

use crate::qio;
use mod_api::{Compound, Hand, Host, HostSide, InteractionResult, ItemStack, MenuReplace, PlayerRef, Registrar, ServerHost, Tag, Text};
use std::collections::HashMap;
use std::sync::Mutex;

pub const ID: &str = "mekanism:portable_qio_dashboard";
/// The frequency the dashboard is linked to (`teleporter::frequency` of the item).
pub const LINK: &str = "mekanism:qio_link";
const VIEW: usize = 45;
const PREV: usize = 45;
const INFO: usize = 49;
const NEXT: usize = 53;
/// A chest menu's own slots; the player's inventory follows (27 main, then 9 hotbar).
const MENU_SLOTS: i32 = 54;

struct Link;
impl mod_api::Component for Link {
    type Value = String;
    fn id(&self) -> &str {
        LINK
    }
    fn decode(&self, value: &Tag) -> Option<String> {
        match value {
            Tag::String(s) => Some(s.to_string_lossy()),
            _ => None,
        }
    }
    fn encode(&self, value: String) -> Tag {
        Tag::String(value.as_str().into())
    }
}

/// An open portable dashboard: its window, frequency, page and what each view slot shows.
struct Open {
    window: i32,
    freq: String,
    page: usize,
    shown: Vec<Option<Compound>>,
}

static OPEN: Mutex<Option<HashMap<u128, Open>>> = Mutex::new(None);

/// The inventory slot (0–8 hotbar, 9–35 main) a click on menu slot `slot` names.
pub fn inventory_slot(slot: i32) -> Option<u32> {
    match slot - MENU_SLOTS {
        s @ 0..27 => Some(s as u32 + 9),
        s @ 27..36 => Some(s as u32 - 27),
        _ => None,
    }
}

/// The page a frequency of `types` types shows, `page` asked for.
pub fn clamp_page(page: usize, types: usize) -> usize {
    page.min(types.div_ceil(VIEW).max(1) - 1)
}

fn named(host: &dyn Host, id: &str, name: Tag) -> Option<ItemStack> {
    let key = host.item_key(&mod_api::Identifier::parse(id).ok()?)?;
    let mut stack = ItemStack::new(key, 1)?;
    let mut patch = Compound::new();
    patch.insert("minecraft:custom_name".into(), name);
    stack.set_components(patch).ok()?;
    Some(stack)
}

fn translated(key: &str, with: [u64; 2]) -> Tag {
    let mut c = Compound::new();
    c.insert("translate".into(), Tag::String(key.into()));
    c.insert("with".into(), Tag::List(with.iter().map(|n| Tag::String(n.to_string().as_str().into())).collect()));
    Tag::Compound(c)
}

/// The info slot's name: page, items and types (`qio.mekanism.items_detail`, `types_detail`).
fn info(page: usize, pages: usize, items: [u64; 2], types: [u64; 2]) -> Tag {
    let mut c = Compound::new();
    c.insert("text".into(), Tag::String(format!("{page}/{pages} · ").as_str().into()));
    c.insert("extra".into(), Tag::List(vec![translated("qio.mekanism.items_detail", items), Tag::String(" · ".into()), translated("qio.mekanism.types_detail", types)]));
    Tag::Compound(c)
}

/// The menu's items for `freq` at `page`, and what each view slot shows.
fn build(host: &dyn Host, freq: &str, page: usize) -> (Vec<Option<ItemStack>>, Vec<Option<Compound>>, usize) {
    let (all, cap, cap_types) = qio::stored(host, freq);
    let total: u64 = all.iter().map(|(_, n)| n).sum();
    let types = all.len();
    let page = clamp_page(page, types);
    let pages = types.div_ceil(VIEW).max(1);
    let list = qio::sorted(all);
    let mut items = vec![None; MENU_SLOTS as usize];
    let mut shown = vec![None; VIEW];
    for (i, (item, n)) in list.iter().skip(page * VIEW).take(VIEW).enumerate() {
        let max = ItemStack::from_nbt(host, item).and_then(|s| host.max_stack_size(s.item())).unwrap_or(64);
        items[i] = qio::stack_of(host, item, (*n).min(u64::from(max)).max(1) as u32);
        shown[i] = Some(item.clone());
    }
    items[PREV] = named(host, "minecraft:arrow", Tag::String("<".into()));
    items[NEXT] = named(host, "minecraft:spectral_arrow", Tag::String(">".into()));
    items[INFO] = named(host, "minecraft:paper", info(page + 1, pages, [total, cap], [types as u64, cap_types as u64]));
    (items, shown, page)
}

fn refresh(host: &mut dyn ServerHost, uuid: u128) {
    let Some((window, freq, page)) = OPEN.lock().ok().and_then(|o| o.as_ref()?.get(&uuid).map(|s| (s.window, s.freq.clone(), s.page))) else { return };
    let (items, shown, page) = build(&*host, &freq, page);
    let _ = host.menu_set_items(uuid, window, items);
    if let Ok(mut o) = OPEN.lock()
        && let Some(s) = o.as_mut().and_then(|m| m.get_mut(&uuid))
    {
        s.shown = shown;
        s.page = page;
    }
}

fn open(host: &mut dyn ServerHost, player: PlayerRef, freq: String) {
    let uuid = player.uuid();
    let (items, shown, page) = build(&*host, &freq, 0);
    let title = Text::translate("item.mekanism.portable_qio_dashboard", vec![]);
    let Ok(Some(window)) = host.open_menu(uuid, 6, title, items, MenuReplace::CloseFirst) else { return };
    if let Ok(mut o) = OPEN.lock() {
        o.get_or_insert_with(HashMap::new).insert(uuid, Open { window, freq, page, shown });
    }
}

/// `menu_clicked`: a click in an open portable dashboard.
pub fn clicked(host: &mut dyn ServerHost, event: &mut mod_api::MenuClickedEvent) {
    let Some((freq, page, shown)) = OPEN.lock().ok().and_then(|o| {
        let s = o.as_ref()?.get(&event.uuid)?;
        (s.window == event.window).then(|| (s.freq.clone(), s.page, s.shown.clone()))
    }) else {
        return;
    };
    let Some(player) = host.player(event.uuid) else { return };
    let slot = event.slot;
    if (0..VIEW as i32).contains(&slot) {
        let Some(Some(item)) = shown.get(slot as usize) else { return };
        let max = ItemStack::from_nbt(&*host, item).and_then(|s| host.max_stack_size(s.item())).unwrap_or(64);
        // Right click takes half a stack, as a click on a stack does.
        let want = if event.button == 1 { max.div_ceil(2) } else { max };
        let got = qio::remove(host, &freq, item, u64::from(want)) as u32;
        if got > 0
            && let Some(stack) = qio::stack_of(&*host, item, got)
        {
            let _ = player.give_stack(host, stack);
        }
    } else if slot == PREV as i32 || slot == NEXT as i32 {
        let types = qio::stored(&*host, &freq).0.len();
        let pages = types.div_ceil(VIEW).max(1);
        let next = if slot == NEXT as i32 { (page + 1) % pages } else { (page + pages - 1) % pages };
        if let Ok(mut o) = OPEN.lock()
            && let Some(s) = o.as_mut().and_then(|m| m.get_mut(&event.uuid))
        {
            s.page = next;
        }
    } else if let Some(inv) = inventory_slot(slot) {
        let Some(stack) = player.inventory_slots(&*host).and_then(|all| all.into_iter().find(|(i, _)| *i == inv)).map(|(_, s)| s) else { return };
        let Some(key) = qio::key_of(&*host, &stack) else { return };
        let went = (qio::add(host, &freq, &key, u64::from(stack.count())) as u32).min(stack.count());
        if went > 0 {
            let left = stack.count() - went;
            let _ = player.set_inventory_slot(host, inv, (left > 0).then(|| crate::machine::Stack::with_count(&stack, left)));
        }
    }
    refresh(host, event.uuid);
}

/// `menu_closed`.
pub fn closed(event: &mod_api::MenuClosedEvent) {
    if let Ok(mut o) = OPEN.lock()
        && let Some(m) = o.as_mut()
        && m.get(&event.uuid).is_some_and(|s| s.window == event.window)
    {
        m.remove(&event.uuid);
    }
}

struct Portable;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Portable {
    /// Sneak-used on a QIO block: takes that block's frequency.
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.entity().is_crouching(&*host) != Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        let freq = qio::block_frequency(&*host, level, event.pos)?;
        let mut stack = event.stack.clone();
        stack.set(&Link, freq).ok()?;
        let living = host.living(player.entity())?;
        let _ = living.set_hand_item(host, event.hand, Some(stack));
        crate::configurator::actionbar(host, player, "{\"translate\":\"qio.mekanism.set_frequency\",\"color\":\"green\"}");
        Some(InteractionResult::Success)
    }

    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return Some(InteractionResult::Consume) };
        let player = host.player(event.player)?;
        let living = host.living(player.entity())?;
        if player.entity().is_crouching(&*host) == Some(true) {
            // Link to the frequency of the item in the other hand.
            let other = if event.hand == Hand::Main { Hand::Off } else { Hand::Main };
            let freq_item = living.hand_item(&*host, other)?;
            let freq = crate::teleporter::frequency(&*host, &freq_item);
            let mut stack = event.stack.clone();
            stack.set(&Link, freq).ok()?;
            let _ = living.set_hand_item(host, event.hand, Some(stack));
            crate::configurator::actionbar(host, player, "{\"translate\":\"qio.mekanism.set_frequency\",\"color\":\"green\"}");
            return Some(InteractionResult::SuccessServer);
        }
        let Some(freq) = event.stack.get(&Link) else {
            let _ = player.tell(host, Text::translate("frequency.mekanism.none", vec![]));
            return Some(InteractionResult::Fail);
        };
        open(host, player, freq);
        Some(InteractionResult::SuccessServer)
    }
}

pub fn register(r: &mut dyn Registrar) {
    let key = r.item_key(ID);
    r.item_part(key, Portable);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_clicks_map_to_slots() {
        assert_eq!(inventory_slot(53), None);
        assert_eq!(inventory_slot(54), Some(9));
        assert_eq!(inventory_slot(80), Some(35));
        assert_eq!(inventory_slot(81), Some(0));
        assert_eq!(inventory_slot(89), Some(8));
        assert_eq!(inventory_slot(90), None);
    }

    #[test]
    fn pages_stay_in_range() {
        assert_eq!(clamp_page(3, 0), 0);
        assert_eq!(clamp_page(3, 45), 0);
        assert_eq!(clamp_page(3, 46), 1);
        assert_eq!(clamp_page(1, 200), 1);
    }
}
