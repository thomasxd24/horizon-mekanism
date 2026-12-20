//! The personal chest and personal barrel (`TileEntityPersonalStorage`, `BlockPersonalChest`,
//! `BlockPersonalBarrel`): 54 slots in six rows of nine, an owner (whoever placed it) and a
//! security mode (`SecurityMode`: public, private, trusted).
//!
//! Anyone may open a public one; a private one only its owner, a trusted one also the players
//! on the owner's security desk list, and the desk's override puts its mode on every one of the
//! owner's (`security.rs`). Automation reaches the slots only while public in effect, as
//! Mekanism's `canInteract` allows. The owner switches
//! the mode with the security tab on the screen. The barrel shows itself `open` while someone
//! looks. Owner and mode stay with the item when broken (`keep.rs`), as Mekanism's components do.

use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, InteractionResult, ItemResource, LevelSide, Registrar, ResourceHandler, ServerHost, Tag,
    Transaction, UseItemOnEvent, ITEMS,
};
use std::cell::Cell;
use std::sync::OnceLock;

pub const SLOTS: usize = 54;
/// `SecurityMode`, in Mekanism's order.
pub const MODES: [&str; 3] = ["public", "private", "trusted"];
const CHEST: &str = "mekanism:personal_chest";
const BARREL: &str = "mekanism:personal_barrel";
/// The security tab (`GuiSecurityTab`), right of the screen.
const TAB: [f32; 4] = [176.0, 6.0, 26.0, 26.0];

/// The saved owner and mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Security {
    pub owner: Option<u128>,
    pub mode: usize,
}

impl Security {
    pub fn read(nbt: &Compound) -> Self {
        let owner = match nbt.get(&"owner".into()) {
            Some(Tag::String(s)) => u128::from_str_radix(&s.to_string_lossy(), 16).ok(),
            _ => None,
        };
        let mode = match nbt.get(&"security".into()) {
            Some(Tag::Byte(b)) => (*b).clamp(0, 2) as usize,
            _ => 0,
        };
        Security { owner, mode }
    }

    pub fn write(&self, nbt: &mut Compound) {
        if let Some(owner) = self.owner {
            nbt.insert("owner".into(), Tag::String(format!("{owner:032x}").as_str().into()));
        }
        nbt.insert("security".into(), Tag::Byte(self.mode as i8));
    }

    /// Whether automation may reach the slots.
    pub fn public(&self) -> bool {
        self.mode == 0
    }

    /// The security tab: the owner (anyone, while there is none) steps the mode.
    pub fn step(&mut self, player: u128) -> bool {
        if self.owner.is_some_and(|o| o != player) {
            return false;
        }
        self.mode = (self.mode + 1) % MODES.len();
        true
    }
}

struct Personal;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Personal {
    /// The placer owns it (a placed item that carries an owner gets it back after, in `keep.rs`).
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        let Some(placer) = event.placer else { return };
        let Some(uuid) = placer.uuid(host) else { return };
        if host.player(uuid).is_none() {
            return;
        }
        let Some(be) = host.block_entity(event.level, event.pos) else { return };
        let mut patch = Compound::new();
        Security { owner: Some(uuid), mode: 0 }.write(&mut patch);
        let _ = be.merge_data(host, patch);
    }

    fn use_item_on(&self, _: &mut dyn ServerHost, _: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        // Any item opens it, as an empty hand does.
        Some(InteractionResult::TryWithEmptyHand)
    }

    /// Opens the screen for whoever may (`BlockPersonalStorage.useWithoutItem`); others are told.
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        let data = host.block_entity(level, event.click.pos)?.data(&*host).unwrap_or_default();
        if crate::security::can_access(host, &Security::read(&data), event.click.player) {
            return None;
        }
        crate::configurator::actionbar(host, player, "{\"translate\":\"security.mekanism.no_access\",\"color\":\"red\"}");
        Some(InteractionResult::Fail)
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Personal {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// Keeps the screen's data (the mode) up to date while someone looks.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        if !crate::mb_screen::viewed(host.dimension(), event.pos) {
            return;
        }
        let s = Security::read(&event.entity.nbt);
        if event.entity.data.first().copied() != Some(s.mode as i32) {
            if event.entity.data.is_empty() {
                event.entity.data.push(0);
            }
            event.entity.data[0] = s.mode as i32;
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
    }

    fn can_place_item(&self, event: &mut mod_api::CanPlaceItemEvent<'_>) -> Option<bool> {
        (!Security::read(&event.entity.nbt).public()).then_some(false)
    }

    /// Button 0: the security tab.
    fn menu_button(&self, _: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        if event.context.id != 0 {
            return;
        }
        let mut fields = (*event.entity).clone();
        let mut s = Security::read(&fields.nbt);
        if s.step(event.context.player) {
            s.write(&mut fields.nbt);
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: 176.0,
            height: 222.0,
            slots: crate::machine::screen_slots(slot_positions()),
            inventory_x: 8.0,
            inventory_y: 140.0,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::mb_screen::inside(event.at, TAB).then_some(0)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if crate::mb_screen::inside(event.at, TAB) {
            let mode = (event.data.first().copied().unwrap_or(0).max(0) as usize).min(2);
            event.lines.push(crate::mb_screen::tr(host, &format!("security.mekanism.{}.mode", MODES[mode]), &[]));
        }
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 222.0], &slot_positions(), |_| crate::gui::SlotKind::Normal, [8.0, 140.0]);
        let draw = &mut *event.draw;
        let mode = (event.data.first().copied().unwrap_or(0).max(0) as usize).min(2);
        let r = [ox + TAB[0], oy + TAB[1], TAB[2], TAB[3]];
        crate::mb_screen::panel(draw, r);
        draw.sprite(&format!("mekanism:security/button_{}", MODES[mode]), [0.0, 0.0, 18.0, 18.0], [r[0] + 4.0, r[1] + 4.0, 18.0, 18.0], None);
        let title = crate::mb_screen::tr(host, &format!("container.{}", event.block.replacen(':', ".", 1)), &[]);
        draw.text_scaled(&title, [ox + 8.0, oy + 6.0], 0xFF_40_40_40, false, 1.0);
    }
}

/// `PersonalStorageManager.createSlots`: six rows of nine from 8,18.
pub fn slot_positions() -> Vec<Option<[f32; 2]>> {
    (0..SLOTS).map(|i| Some([8.0 + (i % 9) as f32 * 18.0, 18.0 + (i / 9) as f32 * 18.0])).collect()
}

/// A barrel shows itself open while someone looks (`TileEntityPersonalBarrel.onOpen`/`onClose`).
pub fn viewers(host: &mut dyn ServerHost, dimension: &str, pos: [i32; 3], viewers: u32) {
    if host.dimension() != dimension {
        return;
    }
    let Some(level) = host.level(dimension) else { return };
    let Some(block) = level.block(&*host, pos) else { return };
    if BARREL_KEY.get() != Some(&block) {
        return;
    }
    let open = if viewers > 0 { "true" } else { "false" };
    if level.block_property(&*host, pos, "open").as_deref() != Some(open) {
        host.set_block_property(pos, "open", open);
    }
}

static BARREL_KEY: OnceLock<mod_api::BlockKey> = OnceLock::new();

thread_local! {
    static INNER: Cell<bool> = const { Cell::new(false) };
}

/// Every slot, through the game's own handler, for automation while public.
struct Reach {
    at: mod_api::BlockSide,
}

impl Reach {
    fn game(&self, host: &mut dyn ServerHost) -> Option<mod_api::Capability<dyn ResourceHandler<ItemResource>>> {
        INNER.with(|c| c.set(true));
        let found = self.at.level.capability(host, &ITEMS, self.at.pos, None);
        INNER.with(|c| c.set(false));
        found
    }

    fn open(&self, host: &mut dyn ServerHost) -> bool {
        let Some(data) = host.block_entity(self.at.level, self.at.pos).and_then(|e| e.data(&*host)) else { return false };
        crate::security::public(host, &Security::read(&data))
    }
}

impl ResourceHandler<ItemResource> for Reach {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        if self.open(host) { SLOTS } else { 0 }
    }
    fn resource(&self, host: &mut dyn ServerHost, i: usize) -> Option<ItemResource> {
        self.game(host)?.resource(host, i)
    }
    fn amount(&self, host: &mut dyn ServerHost, i: usize) -> u32 {
        self.game(host).map_or(0, |h| h.amount(host, i))
    }
    fn capacity(&self, host: &mut dyn ServerHost, i: usize, resource: &ItemResource) -> u32 {
        self.game(host).map_or(0, |h| h.capacity(host, i, resource))
    }
    fn is_valid(&self, host: &mut dyn ServerHost, i: usize, resource: &ItemResource) -> bool {
        self.open(host) && self.game(host).is_some_and(|h| h.is_valid(host, i, resource))
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, i: usize, resource: &ItemResource, amount: u32) -> u32 {
        if !self.open(host) {
            return 0;
        }
        self.game(host).map_or(0, |h| h.insert(host, tx, i, resource, amount))
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, i: usize, resource: &ItemResource, amount: u32) -> u32 {
        if !self.open(host) {
            return 0;
        }
        self.game(host).map_or(0, |h| h.extract(host, tx, i, resource, amount))
    }
}

pub fn register(r: &mut dyn Registrar) {
    for id in [CHEST, BARREL] {
        let block = r.block_key(id);
        if id == BARREL {
            let _ = BARREL_KEY.set(block);
        }
        let all: Vec<usize> = (0..SLOTS).collect();
        r.block_container(
            &block,
            mod_api::ModContainer {
                slots: SLOTS,
                faces: std::array::from_fn(|_| all.clone()),
                inputs: all.clone(),
                outputs: all.clone(),
                menu: Some("mekanism:personal_storage".to_owned()),
                ..Default::default()
            },
        );
        let name = id.split(':').nth(1).unwrap_or(id);
        let kind = r.block_entity_type(name).blocks(&[id]).build();
        r.block_entity_part(&kind, Personal).expect("mekanism personal storage type");
        r.block_part(block, Personal);
        // Automation goes through `Reach`, which asks the game while public and refuses otherwise.
        r.block_entity_capability_before_game(&ITEMS, &kind, move |_, _, side, offer| {
            if INNER.with(Cell::get) || side.is_none() {
                return;
            }
            offer.offer(move |_, at| Box::new(Reach { at }) as Box<dyn ResourceHandler<ItemResource>>);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owner_opens_a_private_chest_and_changes_its_mode() {
        let owner = 0x1234_u128;
        let mut s = Security { owner: Some(owner), mode: 0 };
        assert!(crate::security::allows(&s, None, 99) && s.public());
        // Someone else can't change it.
        assert!(!s.step(99));
        assert!(s.step(owner));
        assert_eq!(MODES[s.mode], "private");
        assert!(!crate::security::allows(&s, None, 99) && crate::security::allows(&s, None, owner) && !s.public());
        assert!(s.step(owner));
        assert_eq!(MODES[s.mode], "trusted");
        assert!(!crate::security::allows(&s, None, 99));
        assert!(s.step(owner));
        assert!(s.public());
        // Saved and read back.
        s.mode = 1;
        let mut nbt = Compound::new();
        s.write(&mut nbt);
        assert_eq!(Security::read(&nbt), s);
        // Without an owner anyone may.
        let nobody = Security { owner: None, mode: 1 };
        assert!(crate::security::allows(&nobody, None, 7));
        assert_eq!(slot_positions()[53], Some([152.0, 108.0]));
    }
}
