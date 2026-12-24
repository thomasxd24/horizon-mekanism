//! The gauge dropper (`ItemGaugeDropper`): holds up to 16,000 mB of one chemical
//! (`mekanism:chemicals`) or one fluid (`mekanism:dropper_fluid`), never both (`MergedTank`).
//! Used on a block with chemical or fluid tanks, an empty dropper draws from it (chemicals
//! first) and a filled one empties into it; a sneaking use in the air dumps what it holds. Each
//! fires `mekanism:use_gauge_dropper`. Its fluid is an item fluid tank too, so machines' fluid
//! container slots fill and empty it.
//!
//! On a screen, the dropper on the cursor clicked on a tank gauge (`GuiTankGauge`) works on that
//! gauge's own tank ([`act_on`]): a left click fills the dropper (`FILL_DROPPER`: what it already
//! holds, or anything when empty), a right click empties it into the tank (`DRAIN_DROPPER`), a
//! shift left click voids the tank (`DUMP_TANK`, radiation leaks out; not on a creative tank
//! unless the player is in creative). As by hand in Mekanism, input tanks give their contents
//! back and output tanks take nothing.

use crate::chemical::ChemicalStack;
use crate::gear::{chemical_list, CHEMICALS};
use crate::transfer::CHEMICAL;
use mod_api::{Compound, Direction, FluidResource, FluidStack, Hand, HostSide, HostTransaction, InteractionResult, ItemPlace, ItemStack, PlayerRef, ResourceHandler, ServerHost, Tag, Transaction, FLUIDS};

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

/// Which way a use moves: what the dropper holds goes into the block, an empty one draws.
#[derive(Debug, PartialEq, Eq)]
pub enum Move {
    EmptyChemical,
    EmptyFluid,
    Draw,
}

pub fn way(chemical: bool, fluid: bool) -> Move {
    if chemical {
        Move::EmptyChemical
    } else if fluid {
        Move::EmptyFluid
    } else {
        Move::Draw
    }
}

/// Puts up to `amount` of `fluid` in `handler`'s tanks: how much went.
fn fill(host: &mut dyn ServerHost, handler: &dyn ResourceHandler<FluidResource>, fluid: &FluidResource, amount: u32) -> u32 {
    let went: Result<u32, ()> = host.transaction(|h, tx| {
        let mut left = amount;
        for i in 0..handler.size(h) {
            if left == 0 {
                break;
            }
            left -= handler.insert(h, tx, i, fluid, left).min(left);
        }
        Ok(amount - left)
    });
    went.unwrap_or(0)
}

/// Takes up to `amount` of the first fluid `handler` holds.
fn draw(host: &mut dyn ServerHost, handler: &dyn ResourceHandler<FluidResource>, amount: u32) -> Option<(FluidResource, u32)> {
    let got: Result<Option<(FluidResource, u32)>, ()> = host.transaction(|h, tx: &Transaction| {
        for i in 0..handler.size(h) {
            let Some(r) = handler.resource(h, i) else { continue };
            if handler.amount(h, i) == 0 {
                continue;
            }
            let came = handler.extract(h, tx, i, &r, amount);
            if came > 0 {
                return Ok(Some((r, came)));
            }
        }
        Ok(None)
    });
    got.ok().flatten()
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
    Some(entity.merge_data(host, patch).is_ok() && cap.amount(host, i) == want)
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
        crate::radiation::radiate(host, pos, leak);
        crate::advancements::fire(host, player, "mekanism:use_gauge_dropper");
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
    crate::advancements::fire(host, player, "mekanism:use_gauge_dropper");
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

struct GaugeDropper;

#[mod_api::horizon_part]
impl mod_api::ItemPart for GaugeDropper {
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let side = Direction::ALL.into_iter().find(|d| d.normal() == event.face)?;
        let chem = held(event.stack);
        let fluid = fluid_held(event.stack);
        let centre = event.pos.map(|v| f64::from(v) + 0.5);
        let next = match way(chem.is_some(), fluid.is_some()) {
            Move::Draw => {
                let from_chemicals = level.capability(host, &CHEMICAL, event.pos, Some(side)).and_then(|cap| {
                    let got: Result<Option<ChemicalStack>, ()> = host.transaction(|h, tx| Ok(cap.extract(h, tx, None, capacity())));
                    got.ok().flatten().filter(|c| c.amount > 0)
                });
                match from_chemicals {
                    Some(came) => with(event.stack, &came.id, came.amount),
                    None => {
                        let cap = level.capability(host, &FLUIDS, event.pos, Some(side))?;
                        let (r, came) = draw(host, &*cap, fluid_capacity())?;
                        let id = r.fluid().key()?.id(&*host);
                        mod_api::fluid_util::trigger_sound_and_game_event(host, &r, level, centre, Some(player), true);
                        with_fluid(event.stack, &id, came)
                    }
                }
            }
            Move::EmptyFluid => {
                let (id, amount) = fluid?;
                let cap = level.capability(host, &FLUIDS, event.pos, Some(side))?;
                let r = FluidResource::of(&FluidStack::new(host.fluid_key(&id)?, 1));
                let went = fill(host, &*cap, &r, amount);
                if went == 0 {
                    return None;
                }
                mod_api::fluid_util::trigger_sound_and_game_event(host, &r, level, centre, Some(player), false);
                with_fluid(event.stack, &id, amount - went.min(amount))
            }
            Move::EmptyChemical => {
                let (chemical, amount) = chem?;
                let cap = level.capability(host, &CHEMICAL, event.pos, Some(side))?;
                let went: Result<u64, ()> = host.transaction(|h, tx| Ok(cap.insert(h, tx, &chemical, amount)));
                let went = went.ok().filter(|w| *w > 0)?;
                with(event.stack, &chemical, amount - went.min(amount))
            }
        };
        put_back(host, player, event.hand, next);
        crate::advancements::fire(host, event.player, "mekanism:use_gauge_dropper");
        Some(InteractionResult::Success)
    }

    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.entity().is_shift_key_down(&*host) != Some(true) || (held(event.stack).is_none() && fluid_held(event.stack).is_none()) {
            return None;
        }
        put_back(host, player, event.hand, with_fluid(&with(event.stack, "", 0), "", 0));
        crate::advancements::fire(host, event.player, "mekanism:use_gauge_dropper");
        Some(InteractionResult::Success)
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

pub fn register(r: &mut dyn mod_api::Registrar) {
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<DropperUse>(mod_api::PayloadId("mekanism:dropper_use".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        if let (&[x, y, z], Some(action)) = (&value.pos[..], Action::of(value.action)) {
            let _ = gauge_click(host, player.uuid(), [x, y, z], action, value.tank);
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
        // A chemical empties first, then a fluid; an empty one draws.
        assert_eq!(way(true, false), Move::EmptyChemical);
        assert_eq!(way(false, true), Move::EmptyFluid);
        assert_eq!(way(false, false), Move::Draw);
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
