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
//! Frequencies are world data, as in Mekanism (`world_data.rs`); each desk also keeps a copy of
//! its owner's, which brings it back if the world data lacks it.

use crate::personal::Security;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, InteractionResult, ItemKey, ItemStack, LevelSide,
    ModContainer, Registrar, ServerHost, Tag,
};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const ID: &str = "mekanism:security_desk";
const UNLOCK_SLOT: usize = 0;
const LOCK_SLOT: usize = 1;
/// Characters of a name in menu data (Minecraft names are at most 16).
const NAME: usize = 8;
/// Menu data: mode, override, owner known, x/y/z (two halves each), trusted count, owner name,
/// the trusted names the list shows (from the first shown), then the first shown. The list has
/// no limit, as Mekanism's; the desk keeps how far it is scrolled (`trusted_scroll`).
const D_MODE: usize = 0;
const D_OVERRIDE: usize = 1;
const D_POS: usize = 3;
const D_COUNT: usize = 9;
const D_OWNER: usize = 10;
const D_TRUSTED: usize = D_OWNER + NAME;
const D_TOP: usize = D_TRUSTED + NAME * ROWS;
pub(crate) const DATA: usize = D_TOP + 1;
const SCROLL: &str = "trusted_scroll";
/// Buttons: scroll the list a row up or down; remove trusted player `REMOVE_BASE + i`.
const SCROLL_UP: i32 = 200;
const SCROLL_DOWN: i32 = 201;
const REMOVE_BASE: i32 = 1000;

/// The first shown of `count` trusted players, scrolled to `scroll`.
fn top(scroll: i32, count: usize) -> usize {
    (scroll.max(0) as usize).min(count.saturating_sub(ROWS))
}

const LIST: [f32; 4] = [13.0, 13.0, 114.0, 42.0];
/// `GuiSecurityDesk`'s scroll list bar, right of the names.
const SCROLL_BAR: [f32; 4] = [127.0, 13.0, 8.0, 42.0];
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

    /// `addTrusted`: once each.
    pub fn add_trusted(&mut self, id: u128, name: &str) -> bool {
        if self.is_trusted(id) {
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

/// The frequencies by owner, read from the world data (`world_data.rs`) of the generation noted.
static FREQUENCIES: Mutex<Option<(u64, HashMap<u128, Frequency>)>> = Mutex::new(None);

#[derive(Clone, Debug, Default, PartialEq)]
struct Frequencies(Vec<(u128, Frequency)>);

fn encode_all(f: &Frequencies) -> Compound {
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
    out
}

fn decode_all(c: &Compound) -> Frequencies {
    let Some(Tag::List(list)) = c.get(&"frequencies".into()) else { return Frequencies::default() };
    Frequencies(
        list.iter()
            .filter_map(|t| match t {
                Tag::Compound(e) => match e.get(&"owner".into()) {
                    Some(Tag::String(o)) => Some((u128::from_str_radix(&o.to_string_lossy(), 16).ok()?, Frequency::read(e))),
                    _ => None,
                },
                _ => None,
            })
            .collect(),
    )
}

fn with_frequencies<T>(f: impl FnOnce(&mut HashMap<u128, Frequency>) -> T) -> T {
    let generation = crate::world_data::generation();
    let mut guard = FREQUENCIES.lock().unwrap();
    if guard.as_ref().is_none_or(|(g, _)| *g != generation) {
        let saved = crate::world_data::section("security").map(|c| decode_all(&c)).unwrap_or_default();
        *guard = Some((generation, saved.0.into_iter().collect()));
    }
    f(&mut guard.as_mut().expect("loaded").1)
}

/// `owner`'s frequency, if they have set one up.
pub fn frequency(_: &mut dyn ServerHost, owner: u128) -> Option<Frequency> {
    with_frequencies(|m| m.get(&owner).cloned())
}

/// Every owner's frequency, by owner.
pub fn all_frequencies() -> Vec<(u128, Frequency)> {
    let mut v = with_frequencies(|m| m.iter().map(|(o, f)| (*o, f.clone())).collect::<Vec<_>>());
    v.sort_by_key(|(o, _)| *o);
    v
}

/// Stores `owner`'s frequency in the world data, and tells every client (`security_tab.rs`:
/// they refuse to dig what the frequency now closes).
pub fn save(host: &mut dyn ServerHost, owner: u128, freq: &Frequency) {
    let all = with_frequencies(|m| {
        m.insert(owner, freq.clone());
        let mut v: Vec<(u128, Frequency)> = m.iter().map(|(o, f)| (*o, f.clone())).collect();
        v.sort_by_key(|(o, _)| *o);
        Frequencies(v)
    });
    crate::world_data::set_section("security", encode_all(&all));
    crate::security_tab::send_frequencies(host, None);
}

/// `ISecurityUtils.canAccess` for player `player` on a block or item secured as `security`:
/// everyone with protection off (`allowProtection`); operators only when
/// `opsBypassRestrictions` is on (off by default, then `mekanism.bypass_security` is an op).
pub fn can_access(host: &mut dyn ServerHost, security: &Security, player: u128) -> bool {
    let Some(owner) = security.owner else { return true };
    if owner == player || !crate::settings::server_bool(&*host, crate::settings::ALLOW_PROTECTION, true) {
        return true;
    }
    if crate::settings::server_bool(&*host, crate::settings::OPS_BYPASS, false) && host.operator_level(player).unwrap_or(0) >= 2 {
        return true;
    }
    let freq = frequency(host, owner);
    allows(security, freq.as_ref(), player)
}

/// Whether `owner` trusts `player` (`SecurityFrequency.isTrusted`), whatever the desk's mode.
pub fn trusts(owner: u128, player: u128) -> bool {
    with_frequencies(|all| all.get(&owner).is_some_and(|f| f.is_trusted(player)))
}

/// Whether automation may reach a block secured as `security` (public in effect).
pub fn public(host: &mut dyn ServerHost, security: &Security) -> bool {
    let Some(owner) = security.owner else { return true };
    if !crate::settings::server_bool(&*host, crate::settings::ALLOW_PROTECTION, true) {
        return true;
    }
    let freq = frequency(host, owner);
    effective_mode(security.mode, freq.as_ref()) == 0
}

static LOCKABLE: OnceLock<Vec<ItemKey>> = OnceLock::new();

/// The owner and mode an item carries for the block it places (`keep.rs`'s saved data).
pub(crate) fn item_security(stack: &ItemStack) -> Security {
    let nbt = stack.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    match nbt.get(&crate::keep::COMPONENT.into()) {
        Some(Tag::Compound(saved)) => Security::read(saved),
        _ => Security::default(),
    }
}

pub(crate) fn set_item_security(stack: &mut ItemStack, s: Option<Security>) {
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
        host.block_entity_sync(event.pos);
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
            let first = top(scroll_of(&fields.nbt), freq.trusted.len());
            for i in first..first + ROWS {
                data.extend(pack_name(freq.trusted.get(i).map_or("", |(_, n)| n.as_str())));
            }
            data.push(first as i32);
            fields.data[..DATA].copy_from_slice(&data);
        }
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    /// 0 to 2: the mode buttons; 3: override; 200 and 201 scroll the list; 1000 + i: remove
    /// trusted player i.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let Some(owner) = owner_of(&event.entity.nbt) else { return };
        if owner != event.context.player {
            return;
        }
        let mut freq = frequency(host, owner).unwrap_or_default();
        if matches!(event.context.id, SCROLL_UP | SCROLL_DOWN) {
            let now = top(scroll_of(&event.entity.nbt), freq.trusted.len());
            let next = if event.context.id == SCROLL_UP { now.saturating_sub(1) } else { top(now as i32 + 1, freq.trusted.len()) };
            let mut fields = (*event.entity).clone();
            fields.nbt.insert(SCROLL.into(), Tag::Int(next as i32));
            *event.entity = fields;
            return;
        }
        match event.context.id {
            i @ 0..=2 => freq.mode = i as usize,
            3 => freq.overridden = !freq.overridden,
            i if i >= REMOVE_BASE => {
                freq.remove_trusted((i - REMOVE_BASE) as usize);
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
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        let mut ui = UI.lock().unwrap();
        let focused = crate::mb_screen::inside(event.at, FIELD);
        crate::text_input::set_focus(ID, focused);
        if focused {
            return None;
        }
        let count = event.data.get(D_COUNT).copied().unwrap_or(0).max(0) as usize;
        let first = event.data.get(D_TOP).copied().unwrap_or(0).max(0) as usize;
        if crate::mb_screen::inside(event.at, SCROLL_BAR) {
            // The bar's top half scrolls up, its bottom half down (Mekanism: a scroll bar).
            return Some(if event.at[1] < SCROLL_BAR[1] + SCROLL_BAR[3] / 2.0 { SCROLL_UP } else { SCROLL_DOWN });
        }
        if let Some(row) = row_at(event.at) {
            let i = first + row;
            ui.selected = (i < count).then_some(i);
            return None;
        }
        if crate::mb_screen::inside(event.at, LIST) {
            // A right click in the list scrolls up, a left one down.
            return Some(if event.right { SCROLL_UP } else { SCROLL_DOWN });
        }
        if crate::mb_screen::inside(event.at, REMOVE) {
            return ui.selected.take().map(|i| REMOVE_BASE + i as i32);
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
        crate::text_input::attach(ID, [join(&d[D_POS..]), join(&d[D_POS + 2..]), join(&d[D_POS + 4..])], 16, valid_name_char);
        let count = d[D_COUNT].max(0) as usize;
        let first = d[D_TOP].max(0) as usize;
        if ui.selected.is_some_and(|s| s >= count) {
            ui.selected = None;
        }
        // Trusted list.
        let list = at(LIST);
        draw.fill(list, 0xFF_00_00_00);
        draw.fill([list[0] + 1.0, list[1] + 1.0, list[2] - 2.0, list[3] - 2.0], 0xFF_8B_8B_8B);
        for row in 0..ROWS {
            let i = first + row;
            if i >= count {
                break;
            }
            let name = crate::mb_screen::unpack_text(&d[D_TRUSTED + row * NAME..D_TRUSTED + (row + 1) * NAME]);
            let r = at(row_rect(row));
            if ui.selected == Some(i) {
                draw.fill(r, 0xFF_5A_5A_5A);
            }
            draw.text_scaled(&name, [r[0] + 2.0, r[1] + 1.0], 0xFF_FF_FF_FF, false, 0.8);
        }
        // The scroll bar: its thumb's place follows the first shown.
        let bar = at(SCROLL_BAR);
        draw.fill(bar, 0xFF_00_00_00);
        let span = count.saturating_sub(ROWS);
        let thumb_h = 15.0f32;
        let y = if span == 0 { 0.0 } else { (bar[3] - 2.0 - thumb_h) * first as f32 / span as f32 };
        draw.fill([bar[0] + 1.0, bar[1] + 1.0 + y, bar[2] - 2.0, thumb_h], if span == 0 { 0xFF_6B_6B_6B } else { 0xFF_C6_C6_C6 });
        draw.text_scaled(&tr("security.mekanism.trusted_players", &[]), [ox + 13.0, oy + 57.0], 0xFF_40_40_40, false, 0.8);
        // Name field.
        draw.text_scaled(&tr("security.mekanism.add", &[]), [ox + 13.0, oy + 70.0], 0xFF_40_40_40, false, 0.8);
        field(draw, at(FIELD), ID);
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
        // `GuiSecurityDesk`: the title at y 4; `renderInventoryTextAndOther`: the inventory label at
        // (8, 136) and the owner right-aligned on the same line, from x 58 to 6 short of the edge.
        crate::gui::title(draw, [ox, oy], &tr("container.mekanism.security_desk", &[]), [0.0, 176.0], 4.0);
        crate::gui::inventory_label(draw, [ox, oy], &tr("container.inventory", &[]), [8.0, 136.0]);
        let owner = if owner.is_empty() { tr("owner.mekanism.none", &[]) } else { tr("owner.mekanism.format", &[&owner]) };
        let w = draw.text_width(&owner);
        let scale = if w > 112.0 { 112.0 / w } else { 1.0 };
        draw.text_scaled(&owner, [ox + 170.0 - w * scale, oy + 136.0], crate::gui::TEXT, false, scale);
    }
}

fn row_rect(row: usize) -> [f32; 4] {
    [LIST[0] + 1.0, LIST[1] + 1.0 + 10.0 * row as f32, LIST[2] - 2.0, 10.0]
}

fn row_at(at: [f32; 2]) -> Option<usize> {
    (0..ROWS).find(|r| crate::mb_screen::inside(at, row_rect(*r)))
}

/// The desk screen's client side: the selected trusted player.
#[derive(Default)]
struct Ui {
    selected: Option<usize>,
}

/// How far the desk's trusted list is scrolled.
fn scroll_of(nbt: &Compound) -> i32 {
    match nbt.get(&SCROLL.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

static UI: Mutex<Ui> = Mutex::new(Ui { selected: None });

/// Draws the text field of `menu` in `r`.
pub fn field(draw: &mut dyn mod_api::DrawContext, r: [f32; 4], menu: &'static str) {
    let (text, focused) = crate::text_input::shown(menu);
    draw.fill(r, if focused { 0xFF_FF_FF_FF } else { 0xFF_A0_A0_A0 });
    draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], 0xFF_00_00_00);
    crate::text_input::draw_selection(draw, &text, focused, [r[0] + 2.0, r[1] + 1.0], r[3] - 2.0, 0.8);
    draw.text_scaled(&text, [r[0] + 2.0, r[1] + 2.0], 0xFF_E0_E0_E0, false, 0.8);
}

pub fn valid_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `TileEntitySecurityDesk.addTrusted`: the owner, within reach of their desk, trusts a player
/// the server knows by name.
pub fn add_trusted(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], name: &str) {
    let _ = try_add_trusted(host, player, pos, name);
}

fn try_add_trusted(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], name: &str) -> Option<()> {
    let level = crate::text_input::near(host, player, pos, ID)?;
    let be = host.block_entity(level, pos)?;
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
    let be = r.block_entity_type(&crate::mek_id("security_desk")).blocks(&[ID]).build();
    r.block_entity_part(&be, Desk).expect("mekanism security desk type");
    crate::security_tab::secured(&be);
    crate::own_block_part(r, block, Desk);
    crate::use_prediction::opens_on_use(block);
    let _ = LOCKABLE.set(["mekanism:personal_chest", "mekanism:personal_barrel"].iter().map(|id| r.item_key(id)).collect());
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
    fn a_frequency_round_trips_and_has_no_cap() {
        let mut f = Frequency { mode: 2, overridden: true, trusted: vec![] };
        for i in 0..20 {
            f.add_trusted(100 + i, &format!("p{i}"));
        }
        assert!(!f.add_trusted(100, "p0"), "once each");
        assert_eq!(f.trusted.len(), 20);
        assert_eq!((top(0, 20), top(99, 20), top(5, 3)), (0, 16, 0));
        assert_eq!(Frequency::read(&f.write()), f);
        let all = Frequencies(vec![(7, f.clone())]);
        assert_eq!(decode_all(&encode_all(&all)), all);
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
