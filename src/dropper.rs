//! The gauge dropper (`ItemGaugeDropper`): holds up to 16,000 mB of one chemical
//! (`mekanism:chemicals`) or one fluid (`mekanism:dropper_fluid`), never both (`MergedTank`).
//! A sneaking use dumps what it holds (radiation leaks out at the player); a use on a block does
//! nothing of its own. Its fluid is an item fluid tank too, so machines' fluid container slots
//! and a click on a fluid tank fill and empty it. Its bar shows how full it is, in its contents'
//! colour.
//!
//! On a screen, the dropper on the cursor clicked on a tank gauge (`GuiTankGauge`) works on that
//! gauge's own tank ([`act_on`]): a left click fills the dropper (`FILL_DROPPER`: what it already
//! holds, or anything when empty), a right click empties it into the tank (`DRAIN_DROPPER`), a
//! shift left click voids the tank (`DUMP_TANK`, radiation leaks out; not on a creative tank
//! unless the player is in creative). As by hand in Mekanism, input tanks give their contents
//! back and output tanks take nothing. Only these clicks fire `mekanism:use_gauge_dropper`, with
//! what they did (`PacketDropperUse`).

use crate::entity_data::EntityData;
use crate::gear::{chemical_list, CHEMICALS};
use crate::transfer::CHEMICAL;
use mod_api::{Compound, FluidResource, FluidStack, Hand, HostSide, HostTransaction, InteractionResult, ItemPlace, ItemStack, PlayerRef, ResourceHandler, ServerHost, Tag, Transaction, FLUIDS};

/// `gaugeDropperCapacity`.
pub fn capacity() -> u64 {
    crate::config::gear::GAUGE_DROPPER_CAPACITY.get() as u64
}

/// Adapted: a fluid amount is 32-bit in the game.
fn fluid_capacity() -> u32 {
    crate::config::gear::GAUGE_DROPPER_CAPACITY.fluid_amount()
}
/// Where the dropper keeps a fluid.
pub const FLUID: &str = "mekanism:dropper_fluid";

struct Raw;
impl mod_api::Component for Raw {
    type Value = Tag;
    fn id(&self) -> &str {
        CHEMICALS
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

/// What a dropper holds: its chemical and amount.
pub fn held(stack: &ItemStack) -> Option<(String, u64)> {
    parse(&stack.get(&Raw)?)
}

/// The first non-empty entry of a `mekanism:chemicals` list.
pub fn parse(list: &Tag) -> Option<(String, u64)> {
    let Tag::List(list) = list else { return None };
    list.iter().find_map(|t| {
        let Tag::Compound(c) = t else { return None };
        let id = match c.get(&"id".into()) {
            Some(Tag::String(s)) => s.to_string_lossy(),
            _ => return None,
        };
        let amount = match c.get(&"amount".into()) {
            Some(Tag::Long(a)) => (*a).max(0) as u64,
            Some(Tag::Int(a)) => (*a).max(0) as u64,
            _ => 0,
        };
        (amount > 0).then_some((id, amount))
    })
}

fn with(stack: &ItemStack, chemical: &str, amount: u64) -> ItemStack {
    let mut out = stack.clone();
    if amount == 0 {
        out.remove(&Raw);
    } else {
        let _ = out.set(&Raw, chemical_list(chemical, amount));
    }
    out
}

/// The fluid a dropper holds and how much.
pub fn fluid_held(stack: &ItemStack) -> Option<(String, u32)> {
    match stack.components()?.as_nbt().get(&FLUID.into()) {
        Some(Tag::Compound(c)) => match (c.get(&"id".into()), c.get(&"amount".into())) {
            (Some(Tag::String(id)), Some(Tag::Int(n))) if *n > 0 => Some((id.to_string_lossy(), *n as u32)),
            _ => None,
        },
        _ => None,
    }
}

fn with_fluid(stack: &ItemStack, fluid: &str, amount: u32) -> ItemStack {
    let mut out = stack.clone();
    let mut patch = Compound::new();
    if amount == 0 {
        patch.insert(format!("!{FLUID}").as_str().into(), Tag::Compound(Compound::new()));
    } else {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(fluid.into()));
        c.insert("amount".into(), Tag::Int(amount as i32));
        patch.insert(FLUID.into(), Tag::Compound(c));
    }
    let _ = out.apply_components(&patch);
    out
}

fn put_back(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand, stack: ItemStack) {
    if let Some(living) = host.living(player.entity()) {
        let _ = living.set_hand_item(host, hand, Some(stack));
    }
}

/// `PacketDropperUse.DropperAction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Fill,
    Drain,
    Dump,
}

impl Action {
    fn of(n: u8) -> Option<Self> {
        [Action::Fill, Action::Drain, Action::Dump].get(usize::from(n)).copied()
    }

    /// Its name in the advancement trigger (`UseDropperAction`).
    fn name(self) -> &'static str {
        match self {
            Action::Fill => "fill",
            Action::Drain => "drain",
            Action::Dump => "dump",
        }
    }

    /// What a click on a gauge does (`GuiTankGauge.onClick`).
    pub fn clicked(button: i32, shift: bool) -> Option<Self> {
        match (button, shift) {
            (0, true) => Some(Action::Dump),
            (0, false) => Some(Action::Fill),
            (1, _) => Some(Action::Drain),
            _ => None,
        }
    }
}

/// Tank numbers from here on are a machine's fluid tanks, below its chemical tanks
/// (`PacketDropperUse.TankType`). A multiblock's gauges count its tanks from 0.
pub const FLUID_TANK: u8 = 64;

/// A tank as a gauge click sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Own {
    pub id: Option<String>,
    pub amount: u64,
    pub capacity: u64,
    /// Whether it holds a fluid rather than a chemical.
    pub fluid: bool,
    /// Whether it takes what the dropper holds.
    pub takes: bool,
    pub creative: bool,
}

/// Changes a tank; whether it did.
pub type Edit<'a> = &'a mut dyn FnMut(&mut Own) -> bool;

/// Runs `edit` on a tank that only ever holds `id`.
pub fn on_fixed(id: &str, amount: &mut u64, capacity: u64, fluid: bool, takes: bool, edit: Edit<'_>) -> bool {
    let mut own = Own { id: (*amount > 0).then(|| id.to_owned()), amount: *amount, capacity, fluid, takes, creative: false };
    let changed = edit(&mut own);
    *amount = own.amount;
    changed
}

/// What a dropper holds: the id, the amount and whether it is a fluid.
type Held = (String, u64, bool);

/// One action between a tank and a dropper holding `held`: what the dropper holds afterwards,
/// `None` when nothing happens. A creative tank never empties, and an empty one is full of
/// whatever goes in.
pub fn act(action: Action, tank: &mut Own, held: Option<&Held>) -> Option<Option<Held>> {
    let same = tank.amount == 0 || held.is_none_or(|(id, _, fluid)| tank.id.as_ref() == Some(id) && tank.fluid == *fluid);
    match action {
        Action::Fill => {
            let id = tank.id.clone().filter(|_| same)?;
            let have = held.map_or(0, |(_, n, _)| *n);
            let n = tank.amount.min(capacity().saturating_sub(have));
            if n == 0 {
                return None;
            }
            let fluid = tank.fluid;
            if !tank.creative {
                tank.amount -= n;
                if tank.amount == 0 {
                    tank.id = None;
                }
            }
            Some(Some((id, have + n, fluid)))
        }
        Action::Drain => {
            let (id, have, fluid) = held.filter(|_| same && tank.takes)?;
            let n = (*have).min(tank.capacity.saturating_sub(tank.amount));
            if n == 0 {
                return None;
            }
            tank.amount = if tank.creative { tank.capacity } else { tank.amount + n };
            (tank.id, tank.fluid) = (Some(id.clone()), *fluid);
            Some((n < *have).then(|| (id.clone(), have - n, *fluid)))
        }
        Action::Dump => {
            (tank.id, tank.amount) = (None, 0);
            Some(held.cloned())
        }
    }
}

/// Lets `edit` change tank `tank` of the block or multiblock at `at`: a multiblock's by the
/// place of its gauge, a machine's chemical tanks from 0 and fluid tanks from [`FLUID_TANK`]
/// (0 is its fluid tank when it has no chemical ones). Whether the change is saved.
pub fn act_on(host: &mut dyn ServerHost, at: (mod_api::LevelRef, [i32; 3]), tank: u8, offer: Option<(&str, bool)>, edit: Edit<'_>) -> bool {
    type Multi = fn(&mut dyn ServerHost, (mod_api::LevelRef, [i32; 3]), u8, Option<(&str, bool)>, Edit<'_>) -> Option<bool>;
    const MULTIBLOCKS: [Multi; 7] = [
        crate::dynamic_tank::gauge,
        crate::evaporation::gauge,
        crate::boiler::gauge,
        crate::sps::gauge,
        crate::turbine::gauge,
        crate::fission::gauge,
        crate::fusion::gauge,
    ];
    for gauge in MULTIBLOCKS {
        if let Some(done) = gauge(host, at, tank, offer, edit) {
            return done;
        }
    }
    if tank < FLUID_TANK {
        let chemical = offer.filter(|(_, fluid)| !fluid).map(|(id, _)| id);
        if let Some(cap) = at.0.capability(host, &CHEMICAL, at.1, None)
            && let Some(done) = cap.by_hand(host, usize::from(tank), chemical, edit)
        {
            return done;
        }
    }
    let fluid = offer.filter(|(_, fluid)| *fluid).map(|(id, _)| id);
    fluid_by_hand(host, at, usize::from(tank % FLUID_TANK), fluid, edit).unwrap_or(false)
}

/// [`act_on`] for a machine's fluid tank `i`: the block entity's saved `fluids`, taking what the
/// machine's own fluid handler takes there.
fn fluid_by_hand(host: &mut dyn ServerHost, at: (mod_api::LevelRef, [i32; 3]), i: usize, offer: Option<&str>, edit: Edit<'_>) -> Option<bool> {
    let cap = at.0.capability(host, &FLUIDS, at.1, None)?;
    let n = cap.size(host);
    let entity = host.block_entity(at.0, at.1)?;
    let mut list = crate::tanks::read_fluids(&entity.data(&*host)?, &vec![u32::MAX; n]);
    let offered = offer.and_then(|id| host.fluid_key(id)).map(|k| FluidResource::of(&FluidStack::new(k, 1)));
    let (mut takes, mut capacity) = (false, 0);
    if let Some(r) = &offered {
        capacity = cap.capacity(host, i, r);
        // Tried and rolled back.
        let _: Result<(), ()> = host.transaction(|h, tx| {
            takes = cap.insert(h, tx, i, r, 1) > 0;
            Err(())
        });
    }
    let t = list.get_mut(i)?;
    let mut own = Own { id: t.fluid.clone(), amount: u64::from(t.amount), capacity: u64::from(capacity), fluid: true, takes, creative: false };
    if !edit(&mut own) {
        return Some(false);
    }
    (t.fluid, t.amount) = (own.id, u32::try_from(own.amount).unwrap_or(u32::MAX));
    let want = t.amount;
    let mut patch = Compound::new();
    crate::tanks::write_fluids(&mut patch, &list);
    Some(entity.merge(host, patch).is_ok() && cap.amount(host, i) == want)
}

/// The middle of the box from `min` to `max` (`VoxelCuboid.getCenter`, whole numbers rounded to 0).
fn middle(min: [i32; 3], max: [i32; 3]) -> [i32; 3] {
    std::array::from_fn(|i| (min[i] + max[i]) / 2)
}

/// The middle of the formed multiblock the block at `pos` is part of, where what a dump leaks
/// goes (`structure.getBounds().getCenter()`).
fn multiblock_middle(host: &dyn ServerHost, level: mod_api::LevelRef, pos: [i32; 3]) -> Option<[i32; 3]> {
    let cuboid = crate::dynamic_tank::tank_at(host, level, pos)
        .or_else(|| crate::boiler::boiler_at(host, level, pos).map(|b| b.cuboid))
        .or_else(|| crate::turbine::turbine_at(host, level, pos).map(|t| t.cuboid))
        .or_else(|| crate::fission::reactor_at(host, level, pos).map(|r| r.cuboid))
        .or_else(|| crate::fusion::reactor_at(host, level, pos));
    cuboid
        .map(|c| middle(c.min, c.max))
        .or_else(|| crate::evaporation::tower_at(host, level, pos).map(|t| middle(t.min, t.max)))
        .or_else(|| crate::sps::sps_at(host, level, pos).map(|s| middle(s.min, s.min.map(|v| v + crate::sps::SIZE - 1))))
}

/// A gauge click on the screen of the block at `pos` with a dropper on `player`'s cursor
/// (`PacketDropperUse.handle`): `action` on tank `tank`.
pub fn gauge_click(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], action: Action, tank: u8) -> Option<()> {
    let p = host.player(player)?;
    let level = p.level(&*host)?;
    let here = p.entity().position(&*host)?;
    if (0..3).any(|i| (here[i] - f64::from(pos[i]) - 0.5).abs() > 10.0) {
        return None;
    }
    let menu = p.container_menu(&*host)?;
    let stack = menu.carried(&*host)??;
    if stack.item().id(&*host) != "mekanism:gauge_dropper" {
        return None;
    }
    let block = level.block_state(&*host, pos)?.block().id(&*host);
    let creative = matches!(block.as_str(), "mekanism:creative_fluid_tank" | "mekanism:creative_chemical_tank");
    if action == Action::Dump && creative && !p.is_creative(&*host).unwrap_or(false) {
        return None;
    }
    let holds: Option<Held> = held(&stack).map(|(id, n)| (id, n, false)).or_else(|| fluid_held(&stack).map(|(id, n)| (id, u64::from(n), true)));
    let offer = holds.as_ref().map(|(id, _, fluid)| (id.as_str(), *fluid));
    let (mut after, mut leak) = (None, 0.0);
    let saved = act_on(host, (level, pos), tank, offer, &mut |own| {
        own.creative = creative;
        let before = own.clone();
        after = act(action, own, holds.as_ref());
        if action == Action::Dump && !before.fluid {
            leak = before.id.as_deref().map_or(0.0, crate::radiation::radioactivity) * before.amount as f64;
        }
        after.is_some()
    });
    let after = after.filter(|_| saved)?;
    if action == Action::Dump {
        if leak > 0.0 {
            let at = multiblock_middle(&*host, level, pos).unwrap_or(pos);
            crate::radiation::radiate(host, at, leak);
        }
        crate::advancements::fire_dropper(host, player, action.name());
        return Some(());
    }
    let empty = with_fluid(&with(&stack, "", 0), "", 0);
    let next = match after {
        Some((id, n, true)) => with_fluid(&empty, &id, n as u32),
        Some((id, n, false)) => with(&empty, &id, n),
        None => empty,
    };
    let place = menu.cursor();
    let done: Result<bool, ()> = host.transaction(|h, tx| Ok(place.edit(h, tx, |s| *s = next.clone())));
    if done != Ok(true) {
        return None;
    }
    crate::advancements::fire_dropper(host, player, action.name());
    Some(())
}

/// A gauge click waiting for the client tick: the block, the action and the tank.
static PENDING: std::sync::Mutex<Option<([i32; 3], Action, u8)>> = std::sync::Mutex::new(None);

/// A dropper use on a screen gauge (`PacketDropperUse`).
#[derive(mod_api::PayloadCodec)]
pub struct DropperUse {
    pos: Vec<i32>,
    action: u8,
    tank: u8,
}

static TOKEN: std::sync::OnceLock<mod_api::ToServer<DropperUse>> = std::sync::OnceLock::new();

/// The client's half: a click on a tank gauge (`crate::gui::tank_at`) of a Mekanism screen with a
/// gauge dropper on the cursor goes to the server instead of the slot under it.
pub fn clicked(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> mod_api::Flow {
    if !event.screen.menu.is_some_and(|m| m.starts_with("mekanism")) {
        return mod_api::Flow::Continue;
    }
    let Some(action) = Action::clicked(event.button, event.modifiers & 1 != 0) else {
        return mod_api::Flow::Continue;
    };
    let Some(tank) = crate::gui::tank_at(event.screen.mouse) else {
        return mod_api::Flow::Continue;
    };
    let carried = host.screen_menu().and_then(|m| m.carried(host)).flatten();
    if !carried.is_some_and(|s| s.item().id(host) == "mekanism:gauge_dropper") {
        return mod_api::Flow::Continue;
    }
    let Some(pos) = crate::security_tab::shown_pos() else { return mod_api::Flow::Continue };
    *PENDING.lock().unwrap() = Some((pos, action, tank));
    mod_api::Flow::Cancel
}

pub fn client_tick(host: &mut dyn mod_api::ClientHost) {
    let pending = PENDING.lock().unwrap().take();
    if let (Some((pos, action, tank)), Some(token)) = (pending, TOKEN.get()) {
        let _ = token.send(host, &DropperUse { pos: pos.to_vec(), action: action as u8, tank });
    }
}

/// The bar of a dropper holding `amount` (`StorageUtils.getBarWidth`): hidden while empty.
fn bar_width(amount: u64) -> i32 {
    ((13.0 * amount as f64 / capacity().max(1) as f64).round() as i32).clamp(0, 13)
}

struct GaugeDropper;

#[mod_api::horizon_part]
impl mod_api::ItemPart for GaugeDropper {
    /// `ItemGaugeDropper.isBarVisible`, `getBarWidth`, `getBarColor`.
    fn item_bar(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ItemBarEvent<'_>) {
        let shown = match fluid_held(event.stack) {
            // `FluidContainerType.getRGBDurabilityForDisplay`: lava has its own colour.
            Some((id, n)) => Some((u64::from(n), if id == "minecraft:lava" { 0xDB_6B_19 } else { crate::chem_machines::fluid_tint(&id) })),
            None => held(event.stack).map(|(id, n)| (n, crate::chemical::tint(&id))),
        };
        *event.bar = shown.map(|(n, argb)| (bar_width(n), argb & 0x00FF_FFFF));
    }

    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => {
                let player = host.player(event.player)?;
                return (player.entity().is_shift_key_down(&*host) == Some(true)).then_some(InteractionResult::SuccessServer);
            }
        };
        let player = host.player(event.player)?;
        if player.entity().is_shift_key_down(&*host) != Some(true) {
            return None;
        }
        if held(event.stack).is_none() && fluid_held(event.stack).is_none() {
            return Some(InteractionResult::SuccessServer);
        }
        // `ContainerType.CHEMICAL.tryDumpContents` at the player's block.
        if let (Some((id, n)), Some(at)) = (held(event.stack), player.entity().position(&*host)) {
            crate::radiation::radiate(host, at.map(|v| v.floor() as i32), crate::radiation::radioactivity(&id) * n as f64);
        }
        put_back(host, player, event.hand, with_fluid(&with(event.stack, "", 0), "", 0));
        Some(InteractionResult::SuccessServer)
    }
}

/// The dropper's fluid as an item tank: refused while it holds a chemical.
struct DropperTank(mod_api::ItemComponentFluidTank, ItemPlace);

impl DropperTank {
    fn holds_chemical(&self, host: &mut dyn ServerHost) -> bool {
        self.1.stack(host).is_some_and(|s| held(&s).is_some())
    }
}

impl ResourceHandler<FluidResource> for DropperTank {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        self.0.size(host)
    }
    fn resource(&self, host: &mut dyn ServerHost, i: usize) -> Option<FluidResource> {
        self.0.resource(host, i)
    }
    fn amount(&self, host: &mut dyn ServerHost, i: usize) -> u32 {
        self.0.amount(host, i)
    }
    fn capacity(&self, host: &mut dyn ServerHost, i: usize, resource: &FluidResource) -> u32 {
        if self.holds_chemical(host) { 0 } else { self.0.capacity(host, i, resource) }
    }
    fn is_valid(&self, host: &mut dyn ServerHost, i: usize, resource: &FluidResource) -> bool {
        !self.holds_chemical(host) && self.0.is_valid(host, i, resource)
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, i: usize, resource: &FluidResource, amount: u32) -> u32 {
        if self.holds_chemical(host) {
            return 0;
        }
        self.0.insert(host, tx, i, resource, amount)
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, i: usize, resource: &FluidResource, amount: u32) -> u32 {
        self.0.extract(host, tx, i, resource, amount)
    }
}

/// A click's player, block, action and tank.
type Click = (u128, [i32; 3], Action, u8);

/// Gauge clicks since the last tick: a payload handler can't reach the player's cursor.
static CLICKS: std::sync::Mutex<Vec<Click>> = std::sync::Mutex::new(Vec::new());

pub fn tick(host: &mut dyn ServerHost) {
    let clicks = CLICKS.lock().map(|mut c| std::mem::take(&mut *c)).unwrap_or_default();
    for (player, pos, action, tank) in clicks {
        let _ = gauge_click(host, player, pos, action, tank);
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<DropperUse>(mod_api::PayloadId("mekanism:dropper_use".into()), |value, cx| {
        let uuid = cx.player().map_err(|e| format!("{e:?}"))?.uuid();
        if let (&[x, y, z], Some(action)) = (&value.pos[..], Action::of(value.action)) {
            CLICKS.lock().map_err(|e| e.to_string())?.push((uuid, [x, y, z], action, value.tank));
        }
        Ok(())
    });
    let _ = TOKEN.set(token);
    let key = r.item_key("mekanism:gauge_dropper");
    r.item_part(key, GaugeDropper);
    crate::chem_items::add(r, "mekanism:gauge_dropper", None, capacity(), &crate::config::gear::GAUGE_DROPPED_TRANSFER_RATE);
    r.item_capability(&mod_api::ITEM_FLUIDS, "mekanism:gauge_dropper", |_, place: &ItemPlace| {
        let id = mod_api::ComponentId::new(FLUID)?;
        Some(Box::new(DropperTank(mod_api::ItemComponentFluidTank::new(place.clone(), id, fluid_capacity()), place.clone())) as Box<dyn ResourceHandler<FluidResource>>)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dropper_reads_what_it_holds() {
        assert_eq!(parse(&chemical_list("mekanism:oxygen", 1_000)), Some(("mekanism:oxygen".into(), 1_000)));
        assert_eq!(parse(&chemical_list("mekanism:oxygen", 0)), None, "empty");
        assert_eq!((capacity(), fluid_capacity()), (16_000, 16_000));
    }

    #[test]
    fn the_bar_and_the_leak_follow_mekanism() {
        assert_eq!([bar_width(0), bar_width(8_000), bar_width(16_000)], [0, 7, 13]);
        assert_eq!(middle([0, 60, -10], [6, 66, -5]), [3, 63, -7]);
        assert_eq!([Action::Fill, Action::Drain, Action::Dump].map(Action::name), ["fill", "drain", "dump"]);
    }

    #[test]
    fn a_gauge_click_moves_between_that_tank_and_the_dropper() {
        let full = Own { id: Some("mekanism:oxygen".into()), amount: 20_000, capacity: 64_000, fluid: false, takes: false, creative: false };
        let mut t = full.clone();
        assert_eq!(act(Action::Fill, &mut t, None), Some(Some(("mekanism:oxygen".into(), 16_000, false))));
        assert_eq!(t.amount, 4_000);
        let other = ("mekanism:hydrogen".to_owned(), 10, false);
        assert_eq!(act(Action::Fill, &mut t, Some(&other)), None, "another chemical");
        let some = ("mekanism:oxygen".to_owned(), 500, false);
        assert_eq!(act(Action::Drain, &mut t, Some(&some)), None, "an output tank takes nothing");
        t.takes = true;
        assert_eq!(act(Action::Drain, &mut t, Some(&some)), Some(None));
        assert_eq!(t.amount, 4_500);
        t.capacity = 4_600;
        assert_eq!(act(Action::Drain, &mut t, Some(&some)), Some(Some(("mekanism:oxygen".into(), 400, false))));
        assert_eq!(act(Action::Dump, &mut t, Some(&some)), Some(Some(some.clone())), "the dropper keeps its contents");
        assert_eq!((t.id.clone(), t.amount), (None, 0));
        let mut endless = Own { creative: true, takes: true, ..full };
        assert!(act(Action::Fill, &mut endless, None).is_some());
        assert_eq!(endless.amount, 20_000);
        assert_eq!(Action::clicked(0, true), Some(Action::Dump));
        assert_eq!(Action::clicked(1, true), Some(Action::Drain));
    }
}
