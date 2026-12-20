//! Mekanism's security system: the security desk (`TileEntitySecurityDesk`, `GuiSecurityDesk`)
//! and the per-owner security frequency (`SecurityFrequency`) every owned block and item reads.
//!
//! Each owner has one frequency: a security mode, an override flag and a trusted list. With the
//! override on, every block the owner has secured uses the frequency's mode instead of its own
//! (`ISecurityUtils.getEffectiveSecurityMode`); a trusted block lets in the players on the list.
//! The owner edits it at a security desk: the trusted list (type a name and press Enter; select
//! one and Remove), the three mode buttons and the override toggle. The desk's top slot takes the
//! owner's items off them (`unlock`), its bottom slot puts them on the owner and gives them the
//! frequency's mode (`lock`). Only the owner opens a desk.
//!
//! Mekanism keeps frequencies in world saved data; Horizon gives mods attachments, so a frequency
//! lives in a server-wide map, mirrored into the level of each desk that edits or holds it, into
//! the owner's player data while they are online, and into the desk itself, and is read back
//! from whichever of those loads first.

use crate::personal::Security;
use mod_api::{
    AttachmentCodec, AttachmentError, AttachmentType, BlockEntityEvent, BlockEntityTickEvent, Compound, Holder, Host, InteractionResult, ItemKey, ItemStack, LevelSide,
    ModContainer, PayloadCodec, PayloadId, Registrar, ServerHost, Tag, ToServer,
};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const ID: &str = "mekanism:security_desk";
const UNLOCK_SLOT: usize = 0;
const LOCK_SLOT: usize = 1;
/// The most players a frequency trusts (Mekanism has no limit; menu data has room for this many).
pub const MAX_TRUSTED: usize = 12;
/// Characters of a name in menu data (Minecraft names are at most 16).
const NAME: usize = 8;
/// Menu data: mode, override, owner known, x/y/z (two halves each), trusted count, owner name,
/// then each trusted name.
const D_MODE: usize = 0;
const D_OVERRIDE: usize = 1;
const D_POS: usize = 3;
const D_COUNT: usize = 9;
const D_OWNER: usize = 10;
const D_TRUSTED: usize = D_OWNER + NAME;
const DATA: usize = D_TRUSTED + NAME * MAX_TRUSTED;

const LIST: [f32; 4] = [13.0, 13.0, 122.0, 42.0];
const ROWS: usize = 4;
const FIELD: [f32; 4] = [35.0, 68.0, 99.0, 11.0];
const REMOVE: [f32; 4] = [13.0, 81.0, 122.0, 20.0];
const MODE_BUTTONS: [[f32; 4]; 3] = [[13.0, 113.0, 40.0, 16.0], [54.0, 113.0, 40.0, 16.0], [95.0, 113.0, 40.0, 16.0]];
const OVERRIDE: [f32; 4] = [146.0, 59.0, 16.0, 16.0];
const SLOT_POSITIONS: [[f32; 2]; 2] = [[146.0, 18.0], [146.0, 97.0]];

/// An owner's security frequency.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frequency {
    pub mode: usize,
    pub overridden: bool,
    pub trusted: Vec<(u128, String)>,
}

impl Frequency {
    pub fn read(c: &Compound) -> Self {
        let mode = match c.get(&"security".into()) {
            Some(Tag::Byte(b)) => (*b).clamp(0, 2) as usize,
            _ => 0,
        };
        let overridden = matches!(c.get(&"override".into()), Some(Tag::Byte(1)));
        let mut trusted = Vec::new();
        if let Some(Tag::List(list)) = c.get(&"trusted".into()) {
            for t in list {
                let Tag::Compound(e) = t else { continue };
                if let (Some(Tag::String(id)), Some(Tag::String(name))) = (e.get(&"id".into()), e.get(&"name".into()))
                    && let Ok(id) = u128::from_str_radix(&id.to_string_lossy(), 16)
                {
                    trusted.push((id, name.to_string_lossy()));
                }
            }
        }
        Frequency { mode, overridden, trusted }
    }

    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("security".into(), Tag::Byte(self.mode as i8));
        c.insert("override".into(), Tag::Byte(i8::from(self.overridden)));
        let list = self
            .trusted
            .iter()
            .map(|(id, name)| {
                let mut e = Compound::new();
                e.insert("id".into(), Tag::String(format!("{id:032x}").as_str().into()));
                e.insert("name".into(), Tag::String(name.as_str().into()));
                Tag::Compound(e)
            })
            .collect();
        c.insert("trusted".into(), Tag::List(list));
        c
    }

    pub fn is_trusted(&self, player: u128) -> bool {
        self.trusted.iter().any(|(id, _)| *id == player)
    }

    /// `addTrusted`: once each, up to `MAX_TRUSTED`.
    pub fn add_trusted(&mut self, id: u128, name: &str) -> bool {
        if self.is_trusted(id) || self.trusted.len() >= MAX_TRUSTED {
            return false;
        }
        self.trusted.push((id, name.to_owned()));
        true
    }

    /// `removeTrusted(index)`.
    pub fn remove_trusted(&mut self, index: usize) -> Option<u128> {
        (index < self.trusted.len()).then(|| self.trusted.remove(index).0)
    }
}

/// `getEffectiveSecurityMode`: the frequency's mode while overridden, else the block's own.
pub fn effective_mode(own: usize, freq: Option<&Frequency>) -> usize {
    match freq {
        Some(f) if f.overridden => f.mode,
        _ => own,
    }
}

/// `canAccessObject` without the operator bypass: the owner and anyone while public or unowned,
/// the trusted list while trusted, nobody else.
pub fn allows(security: &Security, freq: Option<&Frequency>, player: u128) -> bool {
    let Some(owner) = security.owner else { return true };
    if owner == player {
        return true;
    }
    match effective_mode(security.mode, freq) {
        0 => true,
        2 => freq.is_some_and(|f| f.is_trusted(player)),
        _ => false,
    }
}

static FREQUENCIES: Mutex<Option<HashMap<u128, Frequency>>> = Mutex::new(None);

#[derive(Clone, Debug, Default, PartialEq)]
struct Frequencies(Vec<(u128, Frequency)>);

fn encode_all(f: &Frequencies) -> Result<Compound, AttachmentError> {
    let list = f
        .0
        .iter()
        .map(|(owner, freq)| {
            let mut c = freq.write();
            c.insert("owner".into(), Tag::String(format!("{owner:032x}").as_str().into()));
            Tag::Compound(c)
        })
        .collect();
    let mut out = Compound::new();
    out.insert("frequencies".into(), Tag::List(list));
    Ok(out)
}

fn decode_all(c: &Compound) -> Result<Frequencies, AttachmentError> {
    let Some(Tag::List(list)) = c.get(&"frequencies".into()) else { return Ok(Frequencies::default()) };
    Ok(Frequencies(
        list.iter()
            .filter_map(|t| match t {
                Tag::Compound(e) => match e.get(&"owner".into()) {
                    Some(Tag::String(o)) => Some((u128::from_str_radix(&o.to_string_lossy(), 16).ok()?, Frequency::read(e))),
                    _ => None,
                },
                _ => None,
            })
            .collect(),
    ))
}

fn encode_one(f: &Frequency) -> Result<Compound, AttachmentError> {
    Ok(f.write())
}

fn decode_one(c: &Compound) -> Result<Frequency, AttachmentError> {
    Ok(Frequency::read(c))
}

/// The frequencies desks in this level edited or hold.
static LEVEL: AttachmentType<Frequencies> = AttachmentType {
    namespace: "mekanism",
    name: "security_frequencies",
    default: Frequencies::default,
    codec: Some(AttachmentCodec { encode: encode_all, decode: decode_all }),
    copy_on_death: false,
    sync: false,
};

/// The owner's own frequency, on the owner.
static PLAYER: AttachmentType<Frequency> = AttachmentType {
    namespace: "mekanism",
    name: "security_frequency",
    default: Frequency::default,
    codec: Some(AttachmentCodec { encode: encode_one, decode: decode_one }),
    copy_on_death: true,
    sync: false,
};

/// `owner`'s frequency: the server's map, else this level's, else the owner's own if online.
pub fn frequency(host: &mut dyn ServerHost, owner: u128) -> Option<Frequency> {
    if let Some(f) = FREQUENCIES.lock().unwrap().as_ref().and_then(|m| m.get(&owner)) {
        return Some(f.clone());
    }
    let from_level = LEVEL.get_existing(host.attachments(), Holder::Level).ok().flatten().and_then(|all| all.0.into_iter().find(|(o, _)| *o == owner).map(|(_, f)| f));
    let found = from_level.or_else(|| {
        host.player(owner)?;
        PLAYER.get_existing(host.attachments(), Holder::Player(owner)).ok().flatten()
    })?;
    FREQUENCIES.lock().unwrap().get_or_insert_with(HashMap::new).insert(owner, found.clone());
    Some(found)
}

/// Stores `owner`'s frequency everywhere it is kept.
pub fn save(host: &mut dyn ServerHost, owner: u128, freq: &Frequency) {
    FREQUENCIES.lock().unwrap().get_or_insert_with(HashMap::new).insert(owner, freq.clone());
    let mut all = LEVEL.get_existing(host.attachments(), Holder::Level).ok().flatten().unwrap_or_default();
    all.0.retain(|(o, _)| *o != owner);
    all.0.push((owner, freq.clone()));
    let _ = LEVEL.set(host.attachments(), Holder::Level, all);
    if host.player(owner).is_some() {
        let _ = PLAYER.set(host.attachments(), Holder::Player(owner), freq.clone());
    }
}

/// An owner logging in brings their frequency into the server's map if nothing loaded it yet.
pub fn logged_in(host: &mut dyn ServerHost, player: u128) {
    let _ = frequency(host, player);
}

/// `ISecurityUtils.canAccess` for player `player` on a block or item secured as `security`:
/// operators (level 2 and up) pass, as Mekanism's `mekanism.bypass_security` lets them.
pub fn can_access(host: &mut dyn ServerHost, security: &Security, player: u128) -> bool {
    let Some(owner) = security.owner else { return true };
    if owner == player || host.operator_level(player).unwrap_or(0) >= 2 {
        return true;
    }
    let freq = frequency(host, owner);
    allows(security, freq.as_ref(), player)
}

/// Whether automation may reach a block secured as `security` (public in effect).
pub fn public(host: &mut dyn ServerHost, security: &Security) -> bool {
    let Some(owner) = security.owner else { return true };
    let freq = frequency(host, owner);
    effective_mode(security.mode, freq.as_ref()) == 0
}

static LOCKABLE: OnceLock<Vec<ItemKey>> = OnceLock::new();

/// The owner and mode an item carries for the block it places (`keep.rs`'s saved data).
fn item_security(stack: &ItemStack) -> Security {
    let nbt = stack.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    match nbt.get(&crate::keep::COMPONENT.into()) {
        Some(Tag::Compound(saved)) => Security::read(saved),
        _ => Security::default(),
    }
}

fn set_item_security(stack: &mut ItemStack, s: Option<Security>) {
    let mut patch = stack.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    let mut saved = match patch.get(&crate::keep::COMPONENT.into()) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    saved.remove(&"owner".into());
    saved.remove(&"security".into());
    if let Some(s) = s {
        s.write(&mut saved);
    }
    if saved.is_empty() {
        patch.remove(&crate::keep::COMPONENT.into());
    } else {
        patch.insert(crate::keep::COMPONENT.into(), Tag::Compound(saved));
    }
    let _ = stack.set_components(patch);
}

/// `SecurityInventorySlot.unlock`: an item of the owner's loses its owner and turns public.
pub fn unlock(stack: &mut ItemStack, owner: u128) -> bool {
    let s = item_security(stack);
    if s.owner != Some(owner) {
        return false;
    }
    set_item_security(stack, None);
    true
}

/// `SecurityInventorySlot.lock`: an unowned item becomes the owner's; the owner's items take the
/// frequency's mode.
pub fn lock(stack: &mut ItemStack, owner: u128, mode: usize) -> bool {
    let s = item_security(stack);
    let owned = s.owner.unwrap_or(owner);
    if owned != owner || (s.owner == Some(owner) && s.mode == mode) {
        return false;
    }
    set_item_security(stack, Some(Security { owner: Some(owner), mode }));
    true
}

fn lockable(stack: &ItemStack) -> bool {
    LOCKABLE.get().is_some_and(|l| l.contains(&stack.item()))
}

/// `PacketAddTrusted`: a name typed at the desk at `pos`.
#[derive(PayloadCodec)]
pub struct AddTrusted {
    pos: Vec<i32>,
    name: String,
}

static ADD_TRUSTED: OnceLock<ToServer<AddTrusted>> = OnceLock::new();

fn owner_of(nbt: &Compound) -> Option<u128> {
    Security::read(nbt).owner
}

struct Desk;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Desk {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        let Some(placer) = event.placer else { return };
        let Some(uuid) = placer.uuid(host) else { return };
        if host.player(uuid).is_none() {
            return;
        }
        let Some(be) = host.block_entity(event.level, event.pos) else { return };
        let mut patch = Compound::new();
        Security { owner: Some(uuid), mode: 1 }.write(&mut patch);
        let _ = be.merge_data(host, patch);
    }

    /// Only the owner opens it (`BlockSecurityDesk.useWithoutItem`).
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        open(host, event.click.pos, event.click.player)
    }

    fn use_item_on(&self, _: &mut dyn ServerHost, _: &mut mod_api::UseItemOnEvent<'_>) -> Option<InteractionResult> {
        Some(InteractionResult::TryWithEmptyHand)
    }
}

/// Opens the desk at `pos` for its owner; tells anyone else they have no access.
pub fn open(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let p = host.player(player)?;
    let level = p.level(&*host)?;
    let data = host.block_entity(level, pos)?.data(&*host).unwrap_or_default();
    if owner_of(&data).is_some_and(|o| o != player) {
        crate::configurator::actionbar(host, p, "{\"translate\":\"security.mekanism.no_access\",\"color\":\"red\"}");
        return Some(InteractionResult::Fail);
    }
    crate::machines::open_machine_menu(host, pos, player)
}

fn halves(v: i32) -> [i32; 2] {
    [v >> 16, v & 0xFFFF]
}

fn join(d: &[i32]) -> i32 {
    (d[0] << 16) | (d[1] & 0xFFFF)
}

/// A name in `NAME` slots, two 7-bit characters each.
fn pack_name(name: &str) -> Vec<i32> {
    crate::mb_screen::pack_text(name)[..NAME].to_vec()
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Desk {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(2), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        let Some(owner) = owner_of(&fields.nbt) else {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
            return;
        };
        // The desk holds a copy of its owner's frequency: whichever is known wins.
        let saved = match fields.nbt.get(&"frequency".into()) {
            Some(Tag::Compound(c)) => Some(Frequency::read(c)),
            _ => None,
        };
        let freq = match frequency(host, owner) {
            Some(f) => f,
            None => {
                let f = saved.clone().unwrap_or_default();
                save(host, owner, &f);
                f
            }
        };
        if saved.as_ref() != Some(&freq) {
            fields.nbt.insert("frequency".into(), Tag::Compound(freq.write()));
        }
        if let Some(stack) = fields.items[UNLOCK_SLOT].as_mut()
            && lockable(stack)
        {
            unlock(stack, owner);
        }
        if let Some(stack) = fields.items[LOCK_SLOT].as_mut()
            && lockable(stack)
        {
            lock(stack, owner, freq.mode);
        }
        if crate::mb_screen::viewed(host.dimension(), event.pos) {
            let owner_name = host.profile_by_uuid(owner).map(|p| p.name).unwrap_or_default();
            let mut data = vec![freq.mode as i32, i32::from(freq.overridden), 1];
            for v in event.pos {
                data.extend(halves(v));
            }
            data.push(freq.trusted.len() as i32);
            data.extend(pack_name(&owner_name));
            for i in 0..MAX_TRUSTED {
                data.extend(pack_name(freq.trusted.get(i).map_or("", |(_, n)| n.as_str())));
            }
            fields.data[..DATA].copy_from_slice(&data);
        }
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    /// 0 to 2: the mode buttons; 3: override; 100 + i: remove trusted player i.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let Some(owner) = owner_of(&event.entity.nbt) else { return };
        if owner != event.context.player {
            return;
        }
        let mut freq = frequency(host, owner).unwrap_or_default();
        match event.context.id {
            i @ 0..=2 => freq.mode = i as usize,
            3 => freq.overridden = !freq.overridden,
            i @ 100..=199 => {
                freq.remove_trusted((i - 100) as usize);
            }
            _ => return,
        }
        save(host, owner, &freq);
        let mut fields = (*event.entity).clone();
        fields.nbt.insert("frequency".into(), Tag::Compound(freq.write()));
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: 176.0,
            height: 230.0,
            slots: crate::machine::screen_slots(SLOT_POSITIONS.iter().map(|p| Some(*p)).collect()),
            inventory_x: 8.0,
            inventory_y: 148.0,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        let mut ui = UI.lock().unwrap();
        ui.focused = crate::mb_screen::inside(event.at, FIELD);
        if ui.focused {
            return None;
        }
        if let Some(row) = row_at(event.at) {
            let count = event.data.get(D_COUNT).copied().unwrap_or(0).max(0) as usize;
            let i = ui.scroll + row;
            ui.selected = (i < count).then_some(i);
            return None;
        }
        if crate::mb_screen::inside(event.at, LIST) {
            // The list's edge scrolls it: top half up, bottom half down.
            let count = event.data.get(D_COUNT).copied().unwrap_or(0).max(0) as usize;
            ui.scroll = if event.right { ui.scroll.saturating_sub(1) } else { (ui.scroll + 1).min(count.saturating_sub(ROWS)) };
            return None;
        }
        if crate::mb_screen::inside(event.at, REMOVE) {
            return ui.selected.take().map(|i| 100 + i as i32);
        }
        if let Some(i) = (0..3).find(|i| crate::mb_screen::inside(event.at, MODE_BUTTONS[*i])) {
            return Some(i as i32);
        }
        crate::mb_screen::inside(event.at, OVERRIDE).then_some(3)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        if crate::mb_screen::inside(event.at, OVERRIDE) {
            let on = tr(if d[D_OVERRIDE] != 0 { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[]);
            event.lines.push(tr("security.mekanism.override", &[&on]));
        }
        for (i, key) in ["public", "private", "trusted"].iter().enumerate() {
            if crate::mb_screen::inside(event.at, MODE_BUTTONS[i]) {
                event.lines.push(tr(&format!("security.mekanism.{key}.mode"), &[]));
            }
        }
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 230.0], &SLOT_POSITIONS.map(Some), |_| crate::gui::SlotKind::Normal, [8.0, 148.0]);
        let draw = &mut *event.draw;
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let mut ui = UI.lock().unwrap();
        ui.pos = Some([join(&d[D_POS..]), join(&d[D_POS + 2..]), join(&d[D_POS + 4..])]);
        let count = (d[D_COUNT].max(0) as usize).min(MAX_TRUSTED);
        if ui.selected.is_some_and(|s| s >= count) {
            ui.selected = None;
        }
        ui.scroll = ui.scroll.min(count.saturating_sub(ROWS));
        // Trusted list.
        let list = at(LIST);
        draw.fill(list, 0xFF_00_00_00);
        draw.fill([list[0] + 1.0, list[1] + 1.0, list[2] - 2.0, list[3] - 2.0], 0xFF_8B_8B_8B);
        for row in 0..ROWS {
            let i = ui.scroll + row;
            if i >= count {
                break;
            }
            let name = crate::mb_screen::unpack_text(&d[D_TRUSTED + i * NAME..D_TRUSTED + (i + 1) * NAME]);
            let r = at(row_rect(row));
            if ui.selected == Some(i) {
                draw.fill(r, 0xFF_5A_5A_5A);
            }
            draw.text_scaled(&name, [r[0] + 2.0, r[1] + 1.0], 0xFF_FF_FF_FF, false, 0.8);
        }
        draw.text_scaled(&tr("security.mekanism.trusted_players", &[]), [ox + 13.0, oy + 57.0], 0xFF_40_40_40, false, 0.8);
        // Name field.
        draw.text_scaled(&tr("security.mekanism.add", &[]), [ox + 13.0, oy + 70.0], 0xFF_40_40_40, false, 0.8);
        let f = at(FIELD);
        draw.fill(f, if ui.focused { 0xFF_FF_FF_FF } else { 0xFF_A0_A0_A0 });
        draw.fill([f[0] + 1.0, f[1] + 1.0, f[2] - 2.0, f[3] - 2.0], 0xFF_00_00_00);
        let shown = if ui.focused { format!("{}_", ui.typed) } else { ui.typed.clone() };
        draw.text_scaled(&shown, [f[0] + 2.0, f[1] + 2.0], 0xFF_E0_E0_E0, false, 0.8);
        crate::mb_screen::button(draw, at(REMOVE), &tr("button.mekanism.remove", &[]), ui.selected.is_some(), 0xFF_40_40_40);
        let mode = (d[D_MODE].max(0) as usize).min(2);
        for (i, key) in ["public", "private", "trusted"].iter().enumerate() {
            let r = at(MODE_BUTTONS[i]);
            crate::mb_screen::button(draw, r, "", i != mode, 0xFF_40_40_40);
            draw.sprite(&format!("mekanism:security/button_{key}"), [0.0, 0.0, 18.0, 18.0], [r[0] + 11.0, r[1], 18.0, 16.0], None);
        }
        let o = at(OVERRIDE);
        crate::mb_screen::button(draw, o, "!", true, if d[D_OVERRIDE] != 0 { 0xFF_00_A0_00 } else { 0xFF_A0_00_00 });
        let owner = crate::mb_screen::unpack_text(&d[D_OWNER..D_OWNER + NAME]);
        draw.text_scaled(&owner, [ox + 140.0, oy + 136.0], 0xFF_40_40_40, false, 0.6);
        let title = tr("container.mekanism.security_desk", &[]);
        draw.text_scaled(&title, [ox + 8.0, oy + 3.0], 0xFF_40_40_40, false, 0.8);
    }
}

fn row_rect(row: usize) -> [f32; 4] {
    [LIST[0] + 1.0, LIST[1] + 1.0 + 10.0 * row as f32, LIST[2] - 2.0, 10.0]
}

fn row_at(at: [f32; 2]) -> Option<usize> {
    (0..ROWS).find(|r| crate::mb_screen::inside(at, row_rect(*r)))
}

/// The desk screen's client side: the name being typed, the selected and first shown trusted
/// player, the desk's position, and a name waiting to go to the server.
#[derive(Default)]
struct Ui {
    focused: bool,
    typed: String,
    selected: Option<usize>,
    scroll: usize,
    pos: Option<[i32; 3]>,
    pending: Option<([i32; 3], String)>,
}

static UI: Mutex<Ui> = Mutex::new(Ui { focused: false, typed: String::new(), selected: None, scroll: 0, pos: None, pending: None });

fn on_desk(menu: Option<&str>) -> bool {
    menu == Some(ID)
}

/// Keys while the name field has focus: Backspace deletes, Enter sends, Escape lets go; the rest
/// stay out of the screen (no inventory key closing it).
pub fn key_pressed(event: &mut mod_api::ScreenKeyPressedPreEvent<'_>) -> mod_api::Flow {
    if !on_desk(event.screen.menu) {
        return mod_api::Flow::Continue;
    }
    let mut ui = UI.lock().unwrap();
    if !ui.focused {
        return mod_api::Flow::Continue;
    }
    match event.key {
        "key.keyboard.escape" => {
            ui.focused = false;
            return mod_api::Flow::Continue;
        }
        "key.keyboard.backspace" => {
            ui.typed.pop();
        }
        "key.keyboard.enter" | "key.keyboard.keypad.enter" => {
            let name = std::mem::take(&mut ui.typed);
            if let (Some(pos), false) = (ui.pos, name.is_empty()) {
                ui.pending = Some((pos, name));
            }
        }
        _ => {}
    }
    mod_api::Flow::Cancel
}

/// Characters typed into the focused name field (Minecraft names: letters, digits, underscore).
pub fn char_typed(event: &mut mod_api::ScreenCharTypedPreEvent<'_>) -> mod_api::Flow {
    if !on_desk(event.screen.menu) {
        return mod_api::Flow::Continue;
    }
    let mut ui = UI.lock().unwrap();
    if !ui.focused {
        return mod_api::Flow::Continue;
    }
    if valid_name_char(event.c) && ui.typed.chars().count() < 16 {
        ui.typed.push(event.c);
    }
    mod_api::Flow::Cancel
}

pub fn valid_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Sends a name entered at the desk.
pub fn client_tick(host: &mut dyn mod_api::ClientHost) {
    let pending = UI.lock().unwrap().pending.take();
    if let (Some((pos, name)), Some(token)) = (pending, ADD_TRUSTED.get()) {
        let _ = token.send(host, &AddTrusted { pos: pos.to_vec(), name });
    }
}

/// `TileEntitySecurityDesk.addTrusted`: the owner, within reach of their desk, trusts a player
/// the server knows by name.
fn add_trusted(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], name: &str) -> Option<()> {
    let p = host.player(player)?;
    let level = p.level(&*host)?;
    let here = p.entity().position(&*host)?;
    if (0..3).any(|i| (here[i] - f64::from(pos[i]) - 0.5).abs() > 10.0) {
        return None;
    }
    let be = host.block_entity(level, pos)?;
    if level.block(&*host, pos) != host.block_key(ID) {
        return None;
    }
    let data = be.data(&*host)?;
    if owner_of(&data) != Some(player) {
        return None;
    }
    let profile = host.profile_by_name(name)?;
    if profile.uuid == player {
        return None;
    }
    let mut freq = frequency(host, player).unwrap_or_default();
    if freq.add_trusted(profile.uuid, &profile.name) {
        save(host, player, &freq);
    }
    Some(())
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    r.block_container(
        &block,
        ModContainer {
            slots: 2,
            faces: std::array::from_fn(|_| vec![]),
            menu: Some(ID.to_owned()),
            ..Default::default()
        },
    );
    let be = r.block_entity_type("security_desk").blocks(&[ID]).build();
    r.block_entity_part(&be, Desk).expect("mekanism security desk type");
    r.block_part(block, Desk);
    let _ = LOCKABLE.set(["mekanism:personal_chest", "mekanism:personal_barrel"].iter().map(|id| r.item_key(id)).collect());
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<AddTrusted>(PayloadId("mekanism:add_trusted".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        if let [x, y, z] = value.pos[..] {
            let uuid = player.uuid();
            add_trusted(host, uuid, [x, y, z], &value.name);
        }
        Ok(())
    });
    let _ = ADD_TRUSTED.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_players_get_into_trusted_blocks_and_override_wins() {
        let owner = 1_u128;
        let friend = 2_u128;
        let stranger = 3_u128;
        let mut f = Frequency::default();
        assert!(f.add_trusted(friend, "Friend"));
        assert!(!f.add_trusted(friend, "Friend"));
        let trusted_chest = Security { owner: Some(owner), mode: 2 };
        assert!(allows(&trusted_chest, Some(&f), friend));
        assert!(!allows(&trusted_chest, Some(&f), stranger));
        assert!(allows(&trusted_chest, Some(&f), owner));
        // Without a frequency nobody else is trusted.
        assert!(!allows(&trusted_chest, None, friend));
        // The override puts the frequency's mode on every block of the owner.
        let public_chest = Security { owner: Some(owner), mode: 0 };
        f.mode = 1;
        assert!(allows(&public_chest, Some(&f), stranger));
        f.overridden = true;
        assert!(!allows(&public_chest, Some(&f), stranger));
        assert_eq!(effective_mode(0, Some(&f)), 1);
        f.mode = 2;
        assert!(allows(&public_chest, Some(&f), friend) && !allows(&public_chest, Some(&f), stranger));
        // Unowned blocks are open.
        assert!(allows(&Security { owner: None, mode: 1 }, Some(&f), stranger));
        assert_eq!(f.remove_trusted(0), Some(friend));
        assert_eq!(f.remove_trusted(0), None);
    }

    #[test]
    fn a_frequency_round_trips_and_caps_its_list() {
        let mut f = Frequency { mode: 2, overridden: true, trusted: vec![] };
        for i in 0..20 {
            f.add_trusted(100 + i, &format!("p{i}"));
        }
        assert_eq!(f.trusted.len(), MAX_TRUSTED);
        assert_eq!(Frequency::read(&f.write()), f);
        let all = Frequencies(vec![(7, f.clone())]);
        assert_eq!(decode_all(&encode_all(&all).unwrap()).unwrap(), all);
    }

    #[test]
    fn names_fit_their_slots_and_positions_split() {
        assert_eq!(crate::mb_screen::unpack_text(&pack_name("Thomasxd24_abcde")), "Thomasxd24_abcde");
        assert_eq!(join(&halves(-30_000_000)), -30_000_000);
        assert!(valid_name_char('_') && !valid_name_char(' '));
        assert_eq!(row_at([20.0, 15.0]), Some(0));
        assert_eq!(row_at([20.0, 44.0]), Some(3));
        const { assert!(DATA < 200) };
    }
}
