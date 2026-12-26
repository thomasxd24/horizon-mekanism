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
//!
//! Used in the air, the item opens its own 54 slots (`ItemBlockPersonalStorage.use`,
//! `PersonalStorageItemContainer`), for whoever its owner and mode let in; what is in it lives
//! on the item (`keep.rs`'s saved data), so placing it puts it all back.
//!
//! The chest is drawn as the game's chest model with Mekanism's texture
//! (`RenderPersonalChest`), its lid opening while someone looks, and both blocks play the
//! chest's or barrel's open and close sounds (`ContainerOpenersCounter`).
//!
//! Adapted: the item's screen is the game's six-row chest screen, and a click moves a whole
//! stack across (a click on the chest's stack gives it to you; one on your inventory puts it
//! in), as Horizon's mod-opened menus move nothing themselves; a personal chest or barrel can't
//! go inside one.

use crate::entity_data::EntityData;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Hand, Host, HostSide, InteractionResult, ItemResource, ItemStack, LevelSide, MenuReplace, Registrar,
    ResourceHandler, ServerHost, Tag, Text, Transaction, UseItemOnEvent, ITEMS,
};
use crate::machine::Stack;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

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
    pub fn step(&mut self, player: u128, back: bool) -> bool {
        if self.owner.is_some_and(|o| o != player) {
            return false;
        }
        self.mode = crate::security_tab::step_mode(self.mode, back);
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
        let _ = be.merge(host, patch);
        host.block_entity_sync(event.pos);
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

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let mut tag = Compound::new();
        if let Some(v) = event.entity.nbt.get(&LID.into()) {
            tag.insert(LID.into(), v.clone());
        }
        crate::security_tab::tag_into(&event.entity.nbt, &mut tag);
        Some(tag)
    }

    /// The chest (`RenderPersonalChest`): vanilla's chest model in Mekanism's texture, turned to
    /// its facing, its lid swinging.
    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        if event.block != CHEST {
            return;
        }
        let states = mod_api::HostBlockStates::block_states(host);
        let yaw = match event.state.property(&states, "facing").ok().flatten() {
            Some("south") => 0.0,
            Some("west") => 90.0,
            Some("east") => 270.0,
            _ => 180.0,
        };
        let open = matches!(event.entity.nbt.get(&LID.into()), Some(Tag::Byte(b)) if *b != 0);
        let now = event.draw.game_time();
        let since = LIDS.with(|l| {
            let mut l = l.borrow_mut();
            let entry = l.entry(event.pos).or_insert((open, now - 100));
            if entry.0 != open {
                *entry = (open, now);
            }
            (now - entry.1) as f32 + event.draw.partial()
        });
        let angle = lid_angle(open, since);
        CHEST_MODEL.with(|m| {
            let mut m = m.borrow_mut();
            let model = m.get_or_insert_with(|| host.bake_layer("minecraft:chest#main"));
            let Some(model) = model.as_mut() else { return };
            for part in ["lid", "lock"] {
                if let Some(p) = model.get_child_mut(part) {
                    p.x_rot = angle;
                }
            }
            let draw = &mut *event.draw;
            draw.push();
            draw.rotate_about([0.0, 1.0, 0.0], -yaw, [0.5, 0.5, 0.5]);
            draw.model_part(model, "mekanism:block/models/personal_chest", 0xFF_FF_FF);
            draw.pop();
        });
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

    /// Buttons 0 and 1: the security tab, left and right clicked.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        if !matches!(event.context.id, 0 | 1) {
            return;
        }
        let mut fields = (*event.entity).clone();
        let mut s = Security::read(&fields.nbt);
        let old = s.mode;
        if s.step(event.context.player, event.context.id == 1) {
            s.write(&mut fields.nbt);
            *event.entity = fields;
            host.block_entity_sync(event.context.pos);
            if let Some(be) = host.level(host.dimension()).and_then(|l| host.block_entity(l, event.context.pos)) {
                crate::security_tab::changed(host, be, old, &s);
            }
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
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::mb_screen::inside(event.at, TAB).then_some(i32::from(event.right))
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
        let icon = ["mekanism:security/public", "mekanism:security/private", "mekanism:security/protected"][mode];
        crate::gui::side_tab(draw, r, false, crate::gui::tab_color::SECURITY, icon);
        // `GuiPersonalStorageTile`: the title at y 6, the inventory label at (8, imageHeight - 94).
        let title = crate::mb_screen::tr(host, &format!("container.{}", event.block.replacen(':', ".", 1)), &[]);
        crate::gui::title(draw, [ox, oy], &title, [0.0, 176.0], 6.0);
        crate::gui::inventory_label(draw, [ox, oy], &crate::mb_screen::tr(host, "container.inventory", &[]), [8.0, 222.0 - 94.0]);
    }
}

/// `PersonalStorageManager.createSlots`: six rows of nine from 8,18.
pub fn slot_positions() -> Vec<Option<[f32; 2]>> {
    (0..SLOTS).map(|i| Some([8.0 + (i % 9) as f32 * 18.0, 18.0 + (i / 9) as f32 * 18.0])).collect()
}

/// A barrel shows itself open while someone looks (`TileEntityPersonalBarrel.onOpen`/`onClose`).
/// Both play their open and close sounds, and the chest tells its clients to swing its lid.
pub fn viewers(host: &mut dyn ServerHost, dimension: &str, pos: [i32; 3], viewers: u32, previous: u32) {
    if host.dimension() != dimension {
        return;
    }
    let Some(level) = host.level(dimension) else { return };
    let Some(block) = level.block(&*host, pos) else { return };
    let barrel = BARREL_KEY.get() == Some(&block);
    if !barrel && CHEST_KEY.get() != Some(&block) {
        return;
    }
    let at = pos.map(|v| f64::from(v) + 0.5);
    // `random.nextFloat() * 0.1 + 0.9`, from the game time and place.
    let now = level.game_time(&*host).unwrap_or(0);
    let pitch = |_: &mut dyn ServerHost| 0.9 + 0.1 * ((now.wrapping_mul(31).wrapping_add(i64::from(pos[0] ^ pos[2]))).rem_euclid(100) as f32 / 100.0);
    let kind = if barrel { "barrel" } else { "chest" };
    if previous == 0 && viewers > 0 {
        let p = pitch(host);
        let _ = level.play_sound(host, &format!("minecraft:block.{kind}.open"), at, mod_api::SoundSource::Blocks, 0.5, p);
    } else if previous > 0 && viewers == 0 {
        let p = pitch(host);
        let _ = level.play_sound(host, &format!("minecraft:block.{kind}.close"), at, mod_api::SoundSource::Blocks, 0.5, p);
    }
    if !barrel {
        if let Some(be) = host.block_entity(level, pos) {
            let mut patch = Compound::new();
            patch.insert(LID.into(), Tag::Byte(i8::from(viewers > 0)));
            let _ = be.merge(host, patch);
        }
        return;
    }
    let open = if viewers > 0 { "true" } else { "false" };
    if level.block_property(&*host, pos, "open").as_deref() != Some(open) {
        host.set_block_property(pos, "open", open);
    }
}

static BARREL_KEY: OnceLock<mod_api::BlockKey> = OnceLock::new();
static CHEST_KEY: OnceLock<mod_api::BlockKey> = OnceLock::new();
/// Saved: whether the chest's lid is open (someone looks), sent to clients.
const LID: &str = "lid_open";

/// How far the lid is up after `ticks` since it began opening or closing: 0.1 a tick
/// (`ChestLidController`), eased as `ChestRenderer` does (`1 − (1 − o)³`), as the lid's angle.
pub fn lid_angle(open: bool, ticks: f32) -> f32 {
    let step = (ticks * 0.1).clamp(0.0, 1.0);
    let o = if open { step } else { 1.0 - step };
    let eased = 1.0 - (1.0 - o).powi(3);
    -(eased * std::f32::consts::FRAC_PI_2)
}

thread_local! {
    /// The chest model, baked once (`minecraft:chest#main`).
    static CHEST_MODEL: std::cell::RefCell<Option<Option<mod_api::ModelPart>>> = const { std::cell::RefCell::new(None) };
    /// Each chest's lid: open or not, and the game time it last changed.
    static LIDS: std::cell::RefCell<HashMap<[i32; 3], (bool, i64)>> = std::cell::RefCell::new(HashMap::new());
}

/// Who has a personal storage item open: the window and the hand holding it.
static OPEN: Mutex<Option<HashMap<u128, (i32, Hand)>>> = Mutex::new(None);

/// The saved data a personal storage item carries (`keep.rs`).
fn saved_of(stack: &ItemStack) -> Compound {
    match stack.components().and_then(|c| c.as_nbt().get(&crate::keep::COMPONENT.into()).cloned()) {
        Some(Tag::Compound(c)) => c,
        _ => Compound::new(),
    }
}

fn is_personal(host: &dyn Host, stack: &ItemStack) -> bool {
    let id = stack.item().id(host);
    id == CHEST || id == BARREL
}

/// The item's 54 slots.
fn slots_of(host: &dyn Host, saved: &Compound) -> Vec<Option<ItemStack>> {
    let mut out = vec![None; SLOTS];
    if let Some(Tag::List(list)) = saved.get(&"items".into()) {
        for entry in list {
            let Tag::Compound(c) = entry else { continue };
            if let (Some(Tag::Int(slot)), Some(Tag::Compound(item))) = (c.get(&"slot".into()), c.get(&"item".into()))
                && let Some(s) = out.get_mut(*slot as usize)
            {
                *s = ItemStack::from_nbt(host, item);
            }
        }
    }
    out
}

/// The item with `slots` written back.
fn with_slots(host: &dyn Host, stack: &ItemStack, slots: &[Option<ItemStack>]) -> ItemStack {
    let mut saved = saved_of(stack);
    let list: Vec<Tag> = slots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let nbt = s.as_ref()?.to_nbt(host)?;
            let mut c = Compound::new();
            c.insert("slot".into(), Tag::Int(i as i32));
            c.insert("item".into(), Tag::Compound(nbt));
            Some(Tag::Compound(c))
        })
        .collect();
    if list.is_empty() {
        saved.remove(&"items".into());
    } else {
        saved.insert("items".into(), Tag::List(list));
    }
    let mut patch = Compound::new();
    if saved.is_empty() {
        patch.insert(format!("!{}", crate::keep::COMPONENT).as_str().into(), Tag::Compound(Compound::new()));
    } else {
        patch.insert(crate::keep::COMPONENT.into(), Tag::Compound(saved));
    }
    let mut out = stack.clone();
    let _ = out.apply_components(&patch);
    out
}

/// Puts `stack` into `slots`: onto stacks of the same first, then the first empty slot. What
/// didn't fit.
pub fn store<S: Stack>(slots: &mut [Option<S>], stack: &S, max: u32) -> u32 {
    let mut left = stack.count();
    for s in slots.iter_mut().flatten() {
        if left == 0 {
            break;
        }
        if s.stacks_with(stack) && s.count() < max {
            let n = (max - s.count()).min(left);
            *s = s.with_count(s.count() + n);
            left -= n;
        }
    }
    for s in slots.iter_mut() {
        if left == 0 {
            break;
        }
        if s.is_none() {
            let n = max.min(left);
            *s = Some(stack.with_count(n));
            left -= n;
        }
    }
    left
}

/// The personal storage item the player still holds in `hand`.
fn held(host: &dyn Host, player: mod_api::PlayerRef, hand: Hand) -> Option<ItemStack> {
    host.living(player.entity())?.hand_item(host, hand).filter(|s| is_personal(host, s))
}

/// `menu_clicked`: a click in an open personal storage item.
pub fn clicked(host: &mut dyn ServerHost, event: &mut mod_api::MenuClickedEvent) {
    let Some(hand) = OPEN.lock().ok().and_then(|o| o.as_ref()?.get(&event.uuid).filter(|(w, _)| *w == event.window).map(|(_, h)| *h)) else { return };
    let Some(player) = host.player(event.uuid) else { return };
    let Some(stack) = held(&*host, player, hand) else {
        let _ = host.menu_set_items(event.uuid, event.window, vec![None; SLOTS]);
        return;
    };
    let mut slots = slots_of(&*host, &saved_of(&stack));
    let slot = event.slot;
    // Vanilla's clicks: a pick-up (left whole, right half; placing one or all) or a shift-click
    // moving a stack across (`PersonalStorageItemContainer`, a normal chest menu).
    let (right, shift) = (event.button == 1, event.mode == 1);
    if !matches!(event.mode, 0 | 1) {
        return;
    }
    let Some((place, held)) = crate::portable_qio::cursor(host, event.uuid) else { return };
    let max = |h: &dyn mod_api::Host, s: &ItemStack| h.max_stack_size(s.item()).unwrap_or(64);
    if (0..SLOTS as i32).contains(&slot) {
        let i = slot as usize;
        if shift {
            let Some(taken) = slots[i].take() else { return };
            if player.give_stack(host, taken).is_err() {
                return;
            }
        } else {
            // A personal storage item doesn't go inside one.
            if held.as_ref().is_some_and(|h| is_personal(&*host, h)) {
                return;
            }
            let (now, carried) = crate::portable_qio::pickup(slots[i].clone(), held, right, |s| max(&*host, s));
            if !crate::portable_qio::set_cursor(host, &place, carried) {
                return;
            }
            slots[i] = now;
        }
    } else if let Some(inv) = crate::portable_qio::inventory_slot(slot, SLOTS) {
        // The slot of the item that is open stays put (Mekanism locks it).
        let own = match hand {
            mod_api::Hand::Main => player.selected_slot(&*host).map(|s| s as u32),
            _ => Some(40),
        };
        if own == Some(inv) {
            return;
        }
        let moving = player.inventory_slots(&*host).and_then(|all| all.into_iter().find(|(i, _)| *i == inv)).map(|(_, s)| s);
        if shift {
            let Some(moving) = moving else { return };
            if is_personal(&*host, &moving) {
                return;
            }
            let left = store(&mut slots, &moving, max(&*host, &moving));
            if left == moving.count() {
                return;
            }
            let _ = player.set_inventory_slot(host, inv, (left > 0).then(|| moving.with_count(left)));
        } else {
            let (now, carried) = crate::portable_qio::pickup(moving, held, right, |s| max(&*host, s));
            if crate::portable_qio::set_cursor(host, &place, carried) {
                let _ = player.set_inventory_slot(host, inv, now);
            }
            return;
        }
    } else {
        return;
    }
    let next = with_slots(&*host, &stack, &slots);
    if let Some(living) = host.living(player.entity()) {
        let _ = living.set_hand_item(host, hand, Some(next));
    }
    let _ = host.menu_set_items(event.uuid, event.window, slots);
}

/// `menu_closed`.
pub fn closed(event: &mod_api::MenuClosedEvent) {
    if let Ok(mut o) = OPEN.lock()
        && let Some(m) = o.as_mut()
        && m.get(&event.uuid).is_some_and(|(w, _)| *w == event.window)
    {
        m.remove(&event.uuid);
    }
}

struct PersonalItem;

#[mod_api::horizon_part]
impl mod_api::ItemPart for PersonalItem {
    /// Opens the item's inventory for whoever may (`ItemBlockPersonalStorage.use`).
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return Some(InteractionResult::Consume) };
        let player = host.player(event.player)?;
        let saved = saved_of(event.stack);
        if !crate::security::can_access(host, &Security::read(&saved), event.player) {
            crate::configurator::actionbar(host, player, "{\"translate\":\"security.mekanism.no_access\",\"color\":\"red\"}");
            return Some(InteractionResult::Fail);
        }
        let items = slots_of(&*host, &saved);
        let title = Text::translate(format!("container.{}", event.stack.item().id(&*host).replacen(':', ".", 1)), vec![]);
        let Ok(Some(window)) = host.open_menu(event.player, 6, title, items, MenuReplace::CloseFirst) else { return Some(InteractionResult::Fail) };
        if let Ok(mut o) = OPEN.lock() {
            o.get_or_insert_with(HashMap::new).insert(event.player, (window, event.hand));
        }
        Some(InteractionResult::SuccessServer)
    }
}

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
        } else {
            let _ = CHEST_KEY.set(block);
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
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id]).build();
        r.block_entity_part(&kind, Personal).expect("mekanism personal storage type");
        crate::security_tab::secured(&kind);
        crate::own_block_part(r, block, Personal);
        crate::use_prediction::opens_on_use(block);
        let item = r.item_key(id);
        r.item_part(item, PersonalItem);
        // Automation goes through `Reach`, which asks the game while public and refuses otherwise.
        r.block_entity_capability_offer_before_game(&ITEMS, &kind, move |_, _, side, offer| {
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
        assert!(!s.step(99, false));
        assert!(s.step(owner, false));
        assert_eq!(MODES[s.mode], "private");
        assert!(!crate::security::allows(&s, None, 99) && crate::security::allows(&s, None, owner) && !s.public());
        assert!(s.step(owner, false));
        assert_eq!(MODES[s.mode], "trusted");
        assert!(!crate::security::allows(&s, None, 99));
        assert!(s.step(owner, false));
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

    #[derive(Clone, Debug, PartialEq)]
    struct S(&'static str, u32);
    impl Stack for S {
        fn count(&self) -> u32 {
            self.1
        }
        fn with_count(&self, count: u32) -> Self {
            S(self.0, count)
        }
        fn stacks_with(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    #[test]
    fn the_lid_swings_open_over_ten_ticks() {
        assert_eq!(lid_angle(true, 0.0), 0.0);
        assert!((lid_angle(true, 10.0) + std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert!((lid_angle(true, 50.0) + std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        // Halfway is eased: 1 - 0.5^3 of the way up.
        assert!((lid_angle(true, 5.0) + 0.875 * std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert!((lid_angle(false, 0.0) + std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert_eq!(lid_angle(false, 10.0), 0.0);
    }

    #[test]
    fn a_stack_put_in_tops_up_its_kind_then_takes_a_free_slot() {
        let mut slots = vec![None, Some(S("stone", 60)), Some(S("dirt", 10)), None];
        assert_eq!(store(&mut slots, &S("stone", 10), 64), 0);
        assert_eq!(slots, vec![Some(S("stone", 6)), Some(S("stone", 64)), Some(S("dirt", 10)), None]);
        // Too much for the room left: what's over comes back.
        let mut full = vec![Some(S("dirt", 60))];
        assert_eq!(store(&mut full, &S("dirt", 10), 64), 6);
        assert_eq!(full, vec![Some(S("dirt", 64))]);
    }
}
