//! The fluidic plenisher (`TileEntityFluidicPlenisher`): places the fluid in its 10,000 mB tank
//! as source blocks, a bucket a second, starting below it and spreading down and sideways
//! (never up) through air, flowing fluid and blocks the fluid replaces, up to 4,000 blocks; it
//! then keeps filling the block below. Sneak right-click with an empty hand starts the search
//! over. The tank fills from the top face and from fluid containers in its input slot.
//!
//! Values are Mekanism 10.8's defaults: 2 J a tick (`UsageConfig.fluidicPlenisher`), 20 ticks
//! an operation (`BASE_TICKS_REQUIRED`), 4,000 nodes (`GeneralConfig.maxPlenisherNodes`).

use crate::energy::{self, Upgrades};
use crate::machine;
use crate::tanks::{self, FluidTank};
use crate::transfer;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Direction, Host, HostTransaction, InteractionResult, LevelRef, LevelSide, ModContainer,
    ModEnergyBuffer, ModFluidTanks, Registrar, Screen, ScreenDrawEvent, ScreenEvent, ServerHost, Tag, UseWithoutItemEvent,
};
use std::collections::HashSet;

pub const ID: &str = "mekanism:fluidic_plenisher";
pub const BASE_TICKS: u32 = 20;
pub const BASE_USAGE: u32 = 2;
pub const TANK: u32 = 10_000;
pub const MAX_NODES: usize = 4_000;
pub const BUCKET: u32 = 1_000;

pub mod slot {
    pub const INPUT: usize = 0;
    pub const OUTPUT: usize = 1;
    pub const ENERGY: usize = 2;
    pub const UPGRADES: [usize; 2] = [3, 4];
    pub const COUNT: usize = 5;
}

/// Menu data: energy (2), max energy (2), tank fill in thousandths, progress, ticks, the
/// redstone control ([`crate::redstone::data`]).
pub(crate) const DATA: usize = 8;
/// The redstone control's menu data slot.
const REDSTONE: usize = 7;
const SCREEN_SLOTS: [Option<[f32; 2]>; 5] = [Some([28.0, 20.0]), Some([28.0, 51.0]), Some([143.0, 35.0]), Some([8.0, 26.0]), Some([8.0, 44.0])];

/// What is at a position, as `canReplace` sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Air,
    /// Fluid that isn't a source.
    Flowing,
    Source,
    /// Any other block: whether the fluid may go in is asked of the world.
    Block,
    Unloaded,
}

/// The plenisher's view of the world, so the search can be tested without one.
pub trait World {
    fn spot(&mut self, pos: [i32; 3]) -> Spot;
    /// Whether `fluid` may be placed into the block at `pos` (replaced, or waterlogged).
    fn takes(&mut self, pos: [i32; 3], fluid: &str) -> bool;
    /// Places a source of `fluid` at `pos`.
    fn place(&mut self, pos: [i32; 3], fluid: &str) -> bool;
}

/// The plenisher's saved state besides its slots and tank.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub energy: i64,
    pub progress: u32,
    pub finished: bool,
    pub active: Vec<[i32; 3]>,
    pub used: Vec<[i32; 3]>,
}

fn positions(nbt: &Compound, key: &str) -> Vec<[i32; 3]> {
    match nbt.get(&key.into()) {
        Some(Tag::IntArray(v)) => v.as_chunks::<3>().0.to_vec(),
        _ => vec![],
    }
}

impl State {
    fn read(nbt: &Compound) -> Self {
        let int = |k: &str| match nbt.get(&k.into()) {
            Some(Tag::Int(v)) => i64::from(*v),
            Some(Tag::Long(v)) => *v,
            _ => 0,
        };
        State {
            energy: int("energy"),
            progress: int("progress").max(0) as u32,
            finished: matches!(nbt.get(&"finished".into()), Some(Tag::Byte(1))),
            active: positions(nbt, "active_nodes"),
            used: positions(nbt, "used_nodes"),
        }
    }

    fn write(&self, nbt: &mut Compound) {
        nbt.insert("energy".into(), Tag::Int(energy::clamp_i32(self.energy)));
        nbt.insert("progress".into(), Tag::Int(self.progress as i32));
        nbt.insert("finished".into(), Tag::Byte(i8::from(self.finished)));
        nbt.insert("active_nodes".into(), Tag::IntArray(self.active.iter().flatten().copied().collect()));
        nbt.insert("used_nodes".into(), Tag::IntArray(self.used.iter().flatten().copied().collect()));
    }

    /// `reset`.
    pub fn reset(&mut self) {
        self.active.clear();
        self.used.clear();
        self.finished = false;
    }
}

/// `canReplace`.
fn can_replace(world: &mut dyn World, used: &HashSet<[i32; 3]>, pos: [i32; 3], check_nodes: bool, pathfinding: bool, fluid: &str) -> bool {
    if check_nodes && used.contains(&pos) {
        return false;
    }
    match world.spot(pos) {
        Spot::Air | Spot::Flowing => true,
        Spot::Source => pathfinding,
        Spot::Block => world.takes(pos, fluid),
        Spot::Unloaded => false,
    }
}

/// One operation (`onUpdateServer` once `operatingTicks` is reached): places a bucket of
/// `fluid` from `tank` and finds the next nodes, or once finished fills the block below.
pub fn operate(world: &mut dyn World, state: &mut State, tank: &mut FluidTank, at: [i32; 3]) {
    let Some(fluid) = tank.fluid.clone().filter(|_| tank.amount >= BUCKET) else { return };
    let below = transfer::offset(at, Direction::Down);
    let mut used: HashSet<[i32; 3]> = state.used.iter().copied().collect();
    if state.finished {
        if can_replace(world, &used, below, false, false, &fluid) && world.place(below, &fluid) {
            tank.extract(BUCKET);
        }
        return;
    }
    // `doPlenish`.
    if used.len() >= MAX_NODES {
        state.finished = true;
        return;
    }
    if state.active.is_empty() {
        if !used.is_empty() || !can_replace(world, &used, below, true, true, &fluid) {
            state.finished = true;
            return;
        }
        state.active.push(below);
    }
    let node = state.active.remove(0);
    if world.spot(node) != Spot::Unloaded {
        if can_replace(world, &used, node, true, false, &fluid) && world.place(node, &fluid) {
            tank.extract(BUCKET);
        }
        for d in [Direction::Down, Direction::North, Direction::South, Direction::West, Direction::East] {
            let next = transfer::offset(node, d);
            if next != node && !state.active.contains(&next) && can_replace(world, &used, next, true, true, &fluid) {
                state.active.push(next);
            }
        }
    }
    used.insert(node);
    state.used.push(node);
}

/// The real world around a plenisher.
struct Level<'a> {
    host: &'a mut dyn ServerHost,
    level: LevelRef,
}

impl Level<'_> {
    /// Tries placing `fluid` at `pos`, kept only when `commit`.
    fn try_place(&mut self, pos: [i32; 3], fluid: &str, commit: bool) -> bool {
        let Some(key) = self.host.fluid_key(fluid) else { return false };
        let level = self.level;
        let mut placed = false;
        let kept: Result<(), ()> = self.host.transaction(|h, tx| {
            placed = level.place_fluid(h, pos, key, None, true, tx);
            if placed && commit { Ok(()) } else { Err(()) }
        });
        if commit { kept.is_ok() } else { placed }
    }
}

impl World for Level<'_> {
    fn spot(&mut self, pos: [i32; 3]) -> Spot {
        let Some(state) = self.level.block_state(&*self.host, pos) else { return Spot::Unloaded };
        if let Some(f) = self.level.fluid_state(&*self.host, pos).filter(|f| f.amount > 0) {
            return if f.source { Spot::Source } else { Spot::Flowing };
        }
        if mod_api::HostBlockStates::block_states(&*self.host).is_air(state) == Some(true) { Spot::Air } else { Spot::Block }
    }

    fn takes(&mut self, pos: [i32; 3], fluid: &str) -> bool {
        self.try_place(pos, fluid, false)
    }

    fn place(&mut self, pos: [i32; 3], fluid: &str) -> bool {
        self.try_place(pos, fluid, true)
    }
}

/// `isValidFluid`: a fluid with a world form (here: one with a bucket).
fn placeable(host: &dyn Host, fluid: &str) -> bool {
    host.fluid_bucket(fluid).is_some()
}

struct Plenisher;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Plenisher {
    /// Sneak right-click with an empty hand starts the search over (`onSneakRightClick`).
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        if player.entity().is_crouching(&*host) != Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        let entity = host.block_entity(level, click.pos)?;
        let mut data = Compound::new();
        let mut s = State::read(&entity.data(&*host).unwrap_or_default());
        s.reset();
        s.write(&mut data);
        let _ = entity.merge_data(host, data);
        crate::configurator::actionbar(host, player, "{\"translate\":\"configurator.mekanism.plenisher_reset\"}");
        Some(InteractionResult::SuccessServer)
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Plenisher {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        State::default().write(&mut nbt);
        tanks::write_fluids(&mut nbt, &[FluidTank::new(TANK)]);
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(slot::COUNT), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        let mut state = State::read(&fields.nbt);
        let mut tank = tanks::read_fluids(&fields.nbt, &[TANK]).remove(0);
        let upgrades: Upgrades = crate::machines::upgrades_in(&fields.items, slot::UPGRADES, &*host);
        let per_tick = energy::energy_per_tick(BASE_USAGE, &upgrades);
        let ticks = energy::ticks_required(BASE_TICKS, &upgrades);
        let cap = energy::max_energy(BASE_USAGE, BASE_TICKS, 1, &upgrades);
        state.energy = state.energy.clamp(0, cap);
        crate::machines::charge_from_slot(&*host, &mut fields.items, slot::ENERGY, &mut state.energy, cap);
        // `fillTankFromSlot`: a container's fluid goes in when it is placeable and fits.
        let held = tank.fluid.clone().filter(|_| tank.amount > 0);
        let room = u64::from(tank.room());
        let fill_room = |h: &dyn Host, id: &str| if held.as_deref().is_some_and(|f| f != id) || !placeable(h, id) { 0 } else { room };
        if let crate::mb_screen::Moved::Took(id, n) = crate::mb_screen::empty_item(host, &mut fields.items, slot::INPUT, slot::OUTPUT, fill_room) {
            tank.insert(&id, n.min(u64::from(u32::MAX)) as u32, false);
        }
        // `if (canFunction() && ...)`: held by redstone, it neither places nor uses energy.
        let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
        let mut active = false;
        if can_function && tank.amount >= BUCKET && state.energy >= per_tick {
            state.energy -= per_tick;
            state.progress += 1;
            if state.progress >= ticks {
                state.progress = 0;
                let had = tank.amount;
                let finished = state.finished;
                let mut world = Level { host: &mut *host, level };
                operate(&mut world, &mut state, &mut tank, pos);
                active = !finished || tank.amount < had;
                if finished && tank.amount == had {
                    // Mekanism spends the energy only when the block below took the fluid.
                    state.energy += per_tick;
                }
            } else {
                active = !state.finished;
            }
        }
        let active_text = if active { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").is_some_and(|v| v != active_text) {
            host.set_block_property(pos, "active", active_text);
        }
        state.write(&mut fields.nbt);
        let fill = (u64::from(tank.amount) * 1000 / u64::from(TANK)) as i32;
        // `TileEntityFluidicPlenisher.getRedstoneLevel`: its fluid tank.
        crate::comparator::report(host, level, pos, crate::comparator::from_contents(u128::from(tank.amount), u128::from(TANK)));
        tanks::write_fluids(&mut fields.nbt, &[tank]);
        let [e0, e1] = machine::split_data(state.energy);
        let [m0, m1] = machine::split_data(cap);
        fields.data[..DATA].copy_from_slice(&[e0, e1, m0, m1, fill, state.progress as i32, ticks as i32, crate::redstone::data(&fields.nbt)]);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen { width: 176.0, height: 166.0, slots: crate::machine::screen_slots(SCREEN_SLOTS.to_vec()), inventory_y: 84.0, inventory_x: 8.0, own_background: true, ..Default::default() })
    }

    fn menu_button(&self, _: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        if crate::redstone::press(&mut fields.nbt, event.context.id) {
            *event.entity = fields;
        }
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::redstone::click(176.0, event.at, event.right)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if let Some(v) = event.data.get(REDSTONE) {
            event.lines.extend(crate::redstone::tooltip(host, 176.0, event.at, crate::redstone::shown(*v)));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, _: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let kinds = [crate::gui::SlotKind::Input, crate::gui::SlotKind::Output, crate::gui::SlotKind::Power, crate::gui::SlotKind::Normal, crate::gui::SlotKind::Normal];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &SCREEN_SLOTS, |i| kinds[i], [8.0, 84.0]);
        let draw = &mut *event.draw;
        let energy = machine::join_data(d[0], d[1]) as f32;
        let max = machine::join_data(d[2], d[3]).max(1) as f32;
        crate::gui::power_bar(draw, [ox + 163.0, oy + 14.0, 6.0, 56.0], energy / max);
        crate::gui::retip(crate::gui::Tip::Energy(energy.max(0.0) as u64, max as u64));
        crate::gui::gauge(draw, [ox + 54.0, oy + 14.0, 16.0, 56.0], d[4].clamp(0, 1000) as f32 / 1000.0, 0xFF_30_60_E0);
        let p = (d[5].max(0) as f32 / d[6].max(1) as f32).min(1.0);
        crate::gui::progress(draw, [ox + 80.0, oy + 38.0], p);
        crate::redstone::draw_tab(draw, event.origin, 176.0, crate::redstone::shown(d[REDSTONE]));
    }
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    let all: Vec<usize> = (0..slot::COUNT).collect();
    r.block_container(
        &block,
        ModContainer {
            slots: slot::COUNT,
            faces: std::array::from_fn(|_| all.clone()),
            inputs: vec![slot::INPUT, slot::ENERGY],
            outputs: vec![slot::OUTPUT],
            menu: Some(ID.to_owned()),
            ..Default::default()
        },
    );
    let most = energy::clamp_i32(energy::max_energy(BASE_USAGE, BASE_TICKS, 1, &Upgrades { speed: energy::MAX_UPGRADES, ..Default::default() }));
    r.block_energy(&block, ModEnergyBuffer { capacity: most, max_insert: most, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() });
    // The tank fills from the top (`RelativeSide.TOP`).
    let mut fluids = ModFluidTanks::default();
    fluids.tanks = vec![TANK as i32];
    fluids.faces = std::array::from_fn(|i| if i == 1 { vec![0] } else { vec![] });
    fluids.inputs = vec![0];
    r.block_fluids(&block, fluids);
    let be = r.block_entity_type(ID).blocks(&[ID]).build();
    r.block_entity_part(&be, Plenisher).expect("mekanism fluidic plenisher type");
    crate::own_block_part(r, block, Plenisher);
    crate::use_prediction::open_menu(r, block);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Air in a box from -3 to 3 below y 0, stone around; `placed` keeps what went in.
    struct Pit {
        placed: HashMap<[i32; 3], String>,
    }

    impl World for Pit {
        fn spot(&mut self, pos: [i32; 3]) -> Spot {
            if self.placed.contains_key(&pos) {
                Spot::Source
            } else if (-2..=2).contains(&pos[0]) && (-2..=2).contains(&pos[2]) && (-3..=-1).contains(&pos[1]) {
                Spot::Air
            } else {
                Spot::Block
            }
        }
        fn takes(&mut self, _: [i32; 3], _: &str) -> bool {
            false
        }
        fn place(&mut self, pos: [i32; 3], fluid: &str) -> bool {
            self.placed.insert(pos, fluid.to_owned()).is_none()
        }
    }

    #[test]
    fn the_plenisher_fills_a_pit_down_and_sideways_then_the_block_below() {
        let mut world = Pit { placed: HashMap::new() };
        let mut state = State::default();
        let mut tank = FluidTank::new(u32::MAX);
        tank.insert("minecraft:water", 200 * BUCKET, false);
        for _ in 0..200 {
            operate(&mut world, &mut state, &mut tank, [0, 0, 0]);
        }
        // 5 by 5 by 3 blocks, a bucket each.
        assert_eq!(world.placed.len(), 75);
        assert_eq!(tank.amount, 125 * BUCKET);
        assert!(state.finished);
        // Finished: it fills only the block below, which is full.
        world.placed.remove(&[0, -1, 0]);
        operate(&mut world, &mut state, &mut tank, [0, 0, 0]);
        assert_eq!((world.placed.len(), tank.amount), (75, 124 * BUCKET));
        // Never upwards.
        assert!(world.placed.keys().all(|p| p[1] < 0));
    }

    #[test]
    fn a_blocked_plenisher_finishes_and_a_reset_starts_over() {
        let mut world = Pit { placed: HashMap::new() };
        let mut state = State::default();
        let mut tank = FluidTank::new(TANK);
        tank.insert("minecraft:lava", TANK, false);
        // Placed on stone at y 5: nothing below to fill.
        operate(&mut world, &mut state, &mut tank, [10, 5, 10]);
        assert!(state.finished && world.placed.is_empty());
        state.reset();
        assert!(!state.finished && state.used.is_empty());
        // Less than a bucket does nothing.
        let mut low = FluidTank::new(TANK);
        low.insert("minecraft:lava", 999, false);
        let mut fresh = State::default();
        operate(&mut world, &mut fresh, &mut low, [0, 0, 0]);
        assert_eq!(fresh, State::default());
    }
}
