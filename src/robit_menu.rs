//! The Robit's menus on the server (`inventory/container/entity/robit`, `PacketRobitName`,
//! `PacketRobitSkin`, `PacketEntityGuiInteract`). Main, inventory and smelting are menus of the
//! mod over the Robit's own slots; crafting and repair are the game's crafting table and anvil,
//! opened with no block. The screens are in [`crate::robit_screen`].

use mod_api::{EntityRef, ItemKey, MenuKey, MenuReplace, MenuSlotPlace, PayloadCodec, PayloadId, PlayerRef, Registrar, ServerHost, Text, ToClient, ToServer};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use crate::personal::Security;
use crate::robit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Main,
    Crafting,
    Inventory,
    Smelting,
    Repair,
}

impl Page {
    /// In the order of the side buttons.
    pub const ALL: [Self; 5] = [Self::Main, Self::Crafting, Self::Inventory, Self::Smelting, Self::Repair];

    pub fn menu(self) -> &'static str {
        match self {
            Self::Main => "mekanism:main_robit",
            Self::Crafting => "minecraft:crafting",
            Self::Inventory => "mekanism:inventory_robit",
            Self::Smelting => "mekanism:smelting_robit",
            Self::Repair => "minecraft:anvil",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Main => "robit.mekanism.robit",
            Self::Crafting => "robit.mekanism.crafting",
            Self::Inventory => "robit.mekanism.inventory",
            Self::Smelting => "robit.mekanism.smelting",
            Self::Repair => "robit.mekanism.repair",
        }
    }

    /// The Robit's slots this menu shows.
    fn slots(self) -> std::ops::Range<usize> {
        match self {
            Self::Main => robit::ENERGY..robit::ENERGY + 1,
            Self::Inventory => 0..robit::INVENTORY,
            Self::Smelting => robit::INPUT..robit::OUTPUT + 1,
            Self::Crafting | Self::Repair => 0..0,
        }
    }
}

/// What the open screen shows.
#[derive(PayloadCodec, Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub page: i32,
    pub name: String,
    pub owner: String,
    pub energy: i64,
    pub capacity: i64,
    pub follow: bool,
    pub pickup: bool,
    pub skin: String,
    pub progress: i32,
    /// [`crate::machines::warn`].
    pub issues: i32,
    /// The skins this player may choose, the default one first (`MainRobitContainer.setSkins`).
    pub skins: Vec<String>,
}

/// A press on the screen.
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Act {
    pub op: i32,
    pub text: String,
}

/// [`Act::op`]: below 5 a page's number, then these.
pub mod op {
    pub const HOME: i32 = 10;
    pub const FOLLOW: i32 = 11;
    pub const PICKUP: i32 = 12;
    pub const COLLECT_XP: i32 = 13;
    pub const RENAME: i32 = 14;
    pub const SKIN: i32 = 15;
}

struct Open {
    entity: u32,
    page: Page,
    window: i32,
    sent: Option<Info>,
    skins: Vec<String>,
}

static OPEN: Mutex<BTreeMap<u128, Open>> = Mutex::new(BTreeMap::new());
static INFO: OnceLock<ToClient<Info>> = OnceLock::new();
pub static ACT: OnceLock<ToServer<Act>> = OnceLock::new();
static KEYS: OnceLock<Vec<(String, MenuKey)>> = OnceLock::new();

fn key(host: &dyn mod_api::Host, id: &str) -> Option<MenuKey> {
    KEYS.get_or_init(|| host.menu_keys().into_iter().map(|k| (k.id(host), k)).collect()).iter().find(|(i, _)| i == id).map(|(_, k)| *k)
}

fn places(e: EntityRef, page: Page) -> Vec<MenuSlotPlace> {
    page.slots()
        .map(|slot| {
            let place = MenuSlotPlace::EntityItems { entity: e, slot };
            if slot == robit::OUTPUT { place.into_result() } else { place }
        })
        .collect()
}

/// Opens `page` of the Robit `e` for `player`.
pub fn open(host: &mut dyn ServerHost, player: PlayerRef, e: EntityRef, page: Page) -> Option<()> {
    let menu = key(&*host, page.menu())?;
    let window = match page {
        Page::Crafting | Page::Repair => {
            // `stillValid` is the Robit being there, which [`tick`] sees to. Horizon closes a
            // station once the player holds none of the items it was opened for: here any item.
            let any: Vec<ItemKey> = host.item_keys();
            player.open_station(host, menu, Vec::new(), any).ok()??
        }
        _ => {
            let window = player.open_mod_menu(host, menu, Text::translate(page.title(), vec![]), Vec::new(), None, MenuReplace::InPlace).ok()??;
            if player.back_mod_menu_slots(host, window, places(e, page)).is_err() {
                host.close_menu(player.uuid());
                return None;
            }
            window
        }
    };
    let mut skins = Vec::new();
    if page == Page::Main {
        skins.push(robit::BASE_SKIN.to_owned());
        for (id, ..) in crate::generated::ROBIT_SKINS {
            if *id != robit::BASE_SKIN && robit::unlocked(host, player, id) {
                skins.push((*id).to_owned());
            }
        }
    }
    OPEN.lock().unwrap().insert(player.uuid(), Open { entity: e.id(), page, window, sent: None, skins });
    send(host, player.uuid());
    let security = Security::read(&robit::look(host, e));
    crate::security_tab::send_entity_info(host, player.uuid(), e.id(), &security);
    Some(())
}

/// The slots of `e` changed on their own: the open menus show them again.
pub fn refresh_slots(host: &mut dyn ServerHost, e: EntityRef) {
    let open: Vec<(u128, Page, i32)> = OPEN.lock().unwrap().iter().filter(|(_, o)| o.entity == e.id()).map(|(u, o)| (*u, o.page, o.window)).collect();
    for (uuid, page, window) in open {
        if !page.slots().is_empty()
            && let Some(player) = host.player(uuid)
        {
            let _ = player.back_mod_menu_slots(host, window, places(e, page));
        }
    }
}

/// Sends the open screen's data when it changed; closes it when the Robit is gone.
fn send(host: &mut dyn ServerHost, uuid: u128) {
    let Some((id, page, skins)) = OPEN.lock().unwrap().get(&uuid).map(|o| (o.entity, o.page, o.skins.clone())) else { return };
    let Some(player) = host.player(uuid) else {
        OPEN.lock().unwrap().remove(&uuid);
        return;
    };
    let robit = host.entity(id).filter(|e| e.is_alive(&*host) == Some(true) && robit::is_robit(&*host, *e));
    let Some(e) = robit else {
        OPEN.lock().unwrap().remove(&uuid);
        host.close_menu(uuid);
        return;
    };
    let (look, held) = (robit::look(host, e), robit::inside(host, e));
    let smelting = page == Page::Smelting;
    let info = Info {
        page: page as i32,
        name: e.name(&*host).unwrap_or_default(),
        owner: robit::text(&look, "owner_name").unwrap_or_default(),
        energy: if page == Page::Main { robit::energy_of(&held) } else { 0 },
        capacity: robit::capacity(),
        follow: robit::flag(&look, "follow"),
        pickup: robit::flag(&look, "pickup"),
        skin: robit::skin_of(&look),
        progress: if smelting { robit::progress_of(&held) as i32 } else { 0 },
        issues: if smelting { robit::issues(&*host, &held) } else { 0 },
        skins,
    };
    {
        let mut all = OPEN.lock().unwrap();
        let Some(o) = all.get_mut(&uuid) else { return };
        if o.sent.as_ref() == Some(&info) {
            return;
        }
        o.sent = Some(info.clone());
    }
    if let Some(token) = INFO.get() {
        let _ = token.send(host, player, &info);
    }
}

/// Every server tick.
pub fn tick(host: &mut dyn ServerHost) {
    let open: Vec<u128> = OPEN.lock().unwrap().keys().copied().collect();
    for uuid in open {
        send(host, uuid);
    }
}

pub fn closed(event: &mod_api::MenuClosedEvent) {
    let mut all = OPEN.lock().unwrap();
    if all.get(&event.uuid).is_some_and(|o| o.window == event.window) {
        all.remove(&event.uuid);
    }
}

/// The Robit whose screen `player` has open, when they may use it.
fn robit_of(host: &mut dyn ServerHost, uuid: u128) -> Option<EntityRef> {
    let id = OPEN.lock().unwrap().get(&uuid).map(|o| o.entity)?;
    let e = host.entity(id).filter(|e| robit::is_robit(&*host, *e))?;
    let security = Security::read(&robit::look(host, e));
    crate::security::can_access(host, &security, uuid).then_some(e)
}

fn act(host: &mut dyn ServerHost, player: PlayerRef, act: &Act) -> Option<()> {
    let e = robit_of(host, player.uuid())?;
    let toggle = |host: &mut dyn ServerHost, key: &str| {
        let mut look = robit::look(host, e);
        let on = !robit::flag(&look, key);
        robit::set_flag(&mut look, key, on);
        robit::set_look(host, e, look);
    };
    match act.op {
        op::HOME => {
            robit::go_home(host, e);
            host.close_menu(player.uuid());
        }
        op::FOLLOW => toggle(host, "follow"),
        op::PICKUP => toggle(host, "pickup"),
        op::COLLECT_XP => {
            let mut held = robit::inside(host, e);
            if crate::xp_containment::collect(host, &mut held, player.uuid()) {
                robit::set_inside(host, e, held);
            }
        }
        op::RENAME => robit::rename(host, e, &act.text),
        op::SKIN => {
            let _ = robit::set_skin(host, e, &act.text, Some(player));
        }
        page => open(host, player, e, *Page::ALL.get(usize::try_from(page).ok()?)?)?,
    }
    Some(())
}

/// A press on the security tab (`NEXT_SECURITY_MODE`): the owner steps the mode, and whoever may
/// not look any more is put out (`EntitySecurityUtils.securityChanged`).
pub fn cycle_security(host: &mut dyn ServerHost, uuid: u128, back: bool) -> Option<()> {
    let e = robit_of(host, uuid)?;
    let mut look = robit::look(host, e);
    let mut security = Security::read(&look);
    if security.owner != Some(uuid) {
        return None;
    }
    let old = security.mode;
    security.mode = crate::security_tab::step_mode(old, back);
    security.write(&mut look);
    robit::set_look(host, e, look);
    let viewers: Vec<u128> = OPEN.lock().unwrap().iter().filter(|(_, o)| o.entity == e.id()).map(|(u, _)| *u).collect();
    for viewer in viewers {
        if crate::security_tab::more_restrictive(old, security.mode) && !crate::security::can_access(host, &security, viewer) {
            host.close_menu(viewer);
        } else {
            crate::security_tab::send_entity_info(host, viewer, e.id(), &security);
        }
    }
    Some(())
}

pub fn register(r: &mut dyn Registrar) {
    let info = r.payload_handlers().registrar("1").play_to_client_typed::<Info>(PayloadId("mekanism:robit_info".into()), |info, _| {
        crate::robit_screen::show(info);
        Ok(())
    });
    let _ = INFO.set(info);
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<Act>(PayloadId("mekanism:robit_act".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        let _ = act(host, player, &value);
        Ok(())
    });
    let _ = ACT.set(token);
}
