//! The electric pump: takes fluid source blocks, the block below first and then the sources
//! around those it already found, into a 10,000 mB tank, and pushes the fluid up into the
//! block above.
//!
//! Values are Mekanism 10.8's defaults (`docs/SOURCE_FACTS.md`, Electric pump).

use crate::energy::{self, Upgrades};
use crate::machine;
use crate::tanks::{self, FluidTank};
use crate::transfer;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Direction, Host, HostTransaction, InteractionResult, LevelRef,
    LevelSide, ModContainer, ModEnergyBuffer, ModFluidTanks, Registrar, Screen, ScreenDrawEvent, ScreenEvent,
    ServerHost, Tag, UseWithoutItemEvent,
};

pub const ID: &str = "mekanism:electric_pump";
/// Ticks one block takes (`BASE_TICKS_REQUIRED`).
pub const BASE_TICKS: u32 = 19;
/// FE a tick (`UsageConfig.electricPump`).
pub const BASE_USAGE: u32 = 2;
/// The tank, mB (`MAX_FLUID`).
pub const TANK: u32 = 10_000;
/// mB a tick pushed up, times one more than the speed upgrades (`BASE_OUTPUT_RATE`).
pub const BASE_OUTPUT: u32 = 256;
/// How far from the pump it takes sources (`GeneralConfig.maxPumpRange`).
pub const RANGE: f64 = 80.0;
/// Heavy water a water source gives with a filter upgrade (`GeneralConfig.pumpHeavyWaterAmount`).
pub const HEAVY_WATER: u32 = 10;
pub const BUCKET: u32 = 1_000;

static EMPTY_BUCKET: std::sync::OnceLock<mod_api::ItemKey> = std::sync::OnceLock::new();

/// Slots: a container to fill from the tank, where it goes when full, the energy item, upgrades.
pub mod slot {
    pub const INPUT: usize = 0;
    pub const OUTPUT: usize = 1;
    pub const ENERGY: usize = 2;
    pub const UPGRADES: [usize; 2] = [3, 4];
    pub const COUNT: usize = 5;
}

/// Menu data slots: energy (2), max energy (2), tank fill in thousandths, progress, ticks, the
/// redstone control ([`crate::redstone::data`]).
pub(crate) const DATA: usize = 8;
/// The redstone control's menu data slot.
const REDSTONE: usize = 7;

/// Screen slots: bucket in, bucket out, energy, two upgrades.
const SCREEN_SLOTS: [Option<[f32; 2]>; 5] = [Some([28.0, 20.0]), Some([28.0, 51.0]), Some([143.0, 35.0]), Some([8.0, 26.0]), Some([8.0, 44.0])];

/// What one source gives: `(fluid, mB)`. A filter turns water into heavy water.
pub fn output_of(fluid: &str, filter: bool) -> (&str, u32) {
    if filter && fluid == "minecraft:water" {
        ("mekanism:heavy_water", HEAVY_WATER)
    } else {
        (fluid, BUCKET)
    }
}

/// What the pump takes next must fit whole: a bucket, or a heavy water share when the tank holds
/// heavy water (`estimateIncrementAmount`).
pub fn next_amount(tank: &FluidTank) -> u32 {
    if tank.fluid.as_deref() == Some("mekanism:heavy_water") { HEAVY_WATER } else { BUCKET }
}

/// Straight-line distance between two blocks (`WorldUtils.distanceBetween`).
pub fn distance(a: [i32; 3], b: [i32; 3]) -> f64 {
    let d = |i: usize| f64::from(a[i] - b[i]);
    (d(0) * d(0) + d(1) * d(1) + d(2) * d(2)).sqrt()
}

/// The pump's saved state besides its slots and tank.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub energy: i64,
    pub progress: u32,
    /// The fluid it is taking; it takes no other until reset.
    pub active: Option<String>,
    /// Sources it took, whose neighbours it looks at next.
    pub nodes: Vec<[i32; 3]>,
    /// Turns the order the nodes are tried in (Mekanism shuffles them).
    pub turn: u32,
}

impl State {
    fn read(nbt: &Compound) -> Self {
        let int = |k: &str| match nbt.get(&k.into()) {
            Some(Tag::Int(v)) => i64::from(*v),
            Some(Tag::Long(v)) => *v,
            _ => 0,
        };
        let nodes = match nbt.get(&"nodes".into()) {
            Some(Tag::IntArray(v)) => v.as_chunks::<3>().0.to_vec(),
            _ => vec![],
        };
        let active = match nbt.get(&"active_fluid".into()) {
            Some(Tag::String(s)) => Some(s.to_string_lossy()),
            _ => None,
        };
        Self { energy: int("energy"), progress: int("progress").max(0) as u32, active, nodes, turn: int("turn").max(0) as u32 }
    }

    fn write(&self, nbt: &mut Compound) {
        nbt.insert("energy".into(), Tag::Int(energy::clamp_i32(self.energy)));
        nbt.insert("progress".into(), Tag::Int(self.progress as i32));
        nbt.insert("turn".into(), Tag::Int(self.turn as i32));
        match &self.active {
            Some(f) => nbt.insert("active_fluid".into(), Tag::String(f.as_str().into())),
            None => nbt.remove(&"active_fluid".into()),
        };
        nbt.insert("nodes".into(), Tag::IntArray(self.nodes.iter().flatten().copied().collect()));
    }

    /// Forgets the fluid and the sources it found (`reset`).
    pub fn reset(&mut self) {
        self.active = None;
        self.nodes.clear();
    }
}

/// The pump's view of the world, so the search can be tested without one.
pub trait World {
    /// The source fluid at `pos`, if a source block is there.
    fn source(&mut self, pos: [i32; 3]) -> Option<String>;
    /// Whether a source of `fluid` refills itself (its source-conversion game rule).
    fn infinite(&mut self, fluid: &str) -> bool;
    /// Takes the source at `pos`: the fluid it gave, or none.
    fn take(&mut self, pos: [i32; 3]) -> Option<String>;
}

/// Tries to take the source at `pos` into `tank`. `add` keeps `pos` as a node to search around.
fn suck_at(world: &mut dyn World, state: &mut State, tank: &mut FluidTank, pos: [i32; 3], filter: bool, add: bool) -> bool {
    let Some(fluid) = world.source(pos) else { return false };
    let (out, amount) = output_of(&fluid, filter);
    if state.active.as_deref().is_some_and(|a| a != out) || tank.insert(out, amount, true) < amount {
        return false;
    }
    let out = out.to_owned();
    if !world.infinite(&fluid) {
        match world.take(pos) {
            Some(taken) if taken == fluid => {}
            _ => return false,
        }
    }
    tank.insert(&out, amount, false);
    state.active = Some(out);
    if add && !state.nodes.contains(&pos) {
        state.nodes.push(pos);
    }
    true
}

/// One operation (`suck`): the block below, else a known node, else a neighbour of a node in
/// range; nodes with nothing left around them are dropped. Whether it took a source.
pub fn suck(world: &mut dyn World, state: &mut State, tank: &mut FluidTank, pump: [i32; 3], filter: bool) -> bool {
    if suck_at(world, state, tank, transfer::offset(pump, Direction::Down), filter, true) {
        return true;
    }
    let mut order = state.nodes.clone();
    if !order.is_empty() {
        let k = state.turn as usize % order.len();
        order.rotate_left(k);
        state.turn = state.turn.wrapping_add(1);
    }
    for node in order {
        if suck_at(world, state, tank, node, filter, false) {
            return true;
        }
        for d in Direction::ALL {
            let at = transfer::offset(node, d);
            if distance(pump, at) <= RANGE && suck_at(world, state, tank, at, filter, true) {
                return true;
            }
        }
        state.nodes.retain(|n| *n != node);
    }
    false
}

/// The real world around a pump.
struct Level<'a> {
    host: &'a mut dyn ServerHost,
    level: LevelRef,
}

impl World for Level<'_> {
    fn source(&mut self, pos: [i32; 3]) -> Option<String> {
        let state = self.level.fluid_state(&*self.host, pos)?;
        if state.source { Some(state.fluid.id(&*self.host)) } else { None }
    }

    fn infinite(&mut self, fluid: &str) -> bool {
        let rule = match fluid {
            "minecraft:water" => "minecraft:water_source_conversion",
            "minecraft:lava" => "minecraft:lava_source_conversion",
            _ => return false,
        };
        matches!(self.host.game_rule(rule), Ok(mod_api::GameRuleValue::Bool(true)))
    }

    fn take(&mut self, pos: [i32; 3]) -> Option<String> {
        let level = self.level;
        let taken: Result<Option<mod_api::FluidStack>, ()> = self.host.transaction(|h, tx| Ok(level.pickup_fluid(h, pos, None, tx)));
        let stack = taken.ok().flatten()?;
        stack.fluid.key().map(|k| k.id(&*self.host))
    }
}

fn filter_in(host: &dyn Host, items: &[Option<mod_api::ItemStack>]) -> bool {
    slot::UPGRADES.iter().any(|&i| {
        items.get(i).and_then(Option::as_ref).is_some_and(|s| crate::machines::upgrade_type(host, s).as_deref() == Some("mekanism:filter"))
    })
}

/// Fills an empty bucket in the input slot from the tank into the output slot.
fn fill_container(host: &dyn Host, items: &mut [Option<mod_api::ItemStack>], tank: &mut FluidTank) {
    let Some(input) = items[slot::INPUT].clone() else { return };
    if items[slot::OUTPUT].is_some() || tank.amount < BUCKET || EMPTY_BUCKET.get() != Some(&input.item()) {
        return;
    }
    let Some(fluid) = tank.fluid.clone() else { return };
    let Some(full) = host.fluid_bucket(&fluid) else { return };
    tank.extract(BUCKET);
    machine::take(&mut items[slot::INPUT], 1);
    items[slot::OUTPUT] = Some(mod_api::ItemStack::of(full));
}

struct Pump;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Pump {
    /// Sneak right-click with an empty hand forgets the fluid and the sources found.
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        if player.entity().is_crouching(&*host) != Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        let entity = host.block_entity(level, click.pos)?;
        let mut data = Compound::new();
        data.insert("nodes".into(), Tag::IntArray(vec![]));
        data.insert("active_fluid".into(), Tag::String("".into()));
        let _ = entity.merge_data(host, data);
        let name = player.name(&*host).unwrap_or_default();
        let _ = host.commands().run_command(&format!("title {name} actionbar {{\"translate\":\"configurator.mekanism.pump_reset\"}}"));
        Some(InteractionResult::Success)
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Pump {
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
        if state.active.as_deref() == Some("") {
            state.active = None;
        }
        let mut tank = tanks::read_fluids(&fields.nbt, &[TANK]).remove(0);
        let upgrades: Upgrades = crate::machines::upgrades_in(&fields.items, slot::UPGRADES, &*host);
        let filter = filter_in(&*host, &fields.items);
        let per_tick = energy::energy_per_tick(BASE_USAGE, &upgrades);
        let ticks = energy::ticks_required(BASE_TICKS, &upgrades);
        let cap = energy::max_energy(BASE_USAGE, BASE_TICKS, 1, &upgrades);
        state.energy = state.energy.clamp(0, cap);
        crate::machines::charge_from_slot(&*host, &mut fields.items, slot::ENERGY, &mut state.energy, cap);
        fill_container(&*host, &mut fields.items, &mut tank);
        // `if (canFunction() && ...)`: held by redstone, it neither pumps nor uses energy.
        let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
        let mut active = false;
        if can_function && (tank.amount == 0 || next_amount(&tank) <= tank.room()) && state.energy >= per_tick {
            // Mekanism spends energy only once it knows a fluid; the first search is free.
            let spend = state.active.is_some();
            state.progress += 1;
            if state.progress >= ticks {
                state.progress = 0;
                let mut world = Level { host: &mut *host, level };
                if suck(&mut world, &mut state, &mut tank, pos, filter) {
                    active = true;
                } else {
                    state.reset();
                }
            }
            if spend || active {
                state.energy -= per_tick;
                active = true;
            }
        }
        if tank.amount > 0 {
            let rate = BASE_OUTPUT * (upgrades.speed + 1);
            transfer::emit_fluid(host, level, pos, &[Direction::Up], &mut tank, rate);
        }
        let active_text = if active { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").is_some_and(|v| v != active_text) {
            host.set_block_property(pos, "active", active_text);
        }
        state.write(&mut fields.nbt);
        let fill = (u64::from(tank.amount) * 1000 / u64::from(TANK)) as i32;
        // `TileEntityElectricPump.getRedstoneLevel`: its fluid tank.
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
    let _ = EMPTY_BUCKET.set(r.item_key("minecraft:bucket"));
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
    // Mekanism takes energy from the back only. Declared faces are fixed per block, not turned
    // with it; a per-side `block_entity_capability_before_game` provider could do it (B14).
    r.block_energy(&block, ModEnergyBuffer { capacity: most, max_insert: most, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() });
    let mut fluids = ModFluidTanks::default();
    fluids.tanks = vec![TANK as i32];
    fluids.faces = std::array::from_fn(|_| vec![0]);
    fluids.outputs = vec![0];
    r.block_fluids(&block, fluids);
    let be = r.block_entity_type(ID).blocks(&[ID]).build();
    r.block_entity_part(&be, Pump).expect("mekanism electric pump type");
    crate::use_prediction::open_menu(r, block);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A flat pool of sources; water refills when `infinite_water`.
    struct Pool {
        sources: HashMap<[i32; 3], String>,
        infinite_water: bool,
    }

    impl World for Pool {
        fn source(&mut self, pos: [i32; 3]) -> Option<String> {
            self.sources.get(&pos).cloned()
        }
        fn infinite(&mut self, fluid: &str) -> bool {
            self.infinite_water && fluid == "minecraft:water"
        }
        fn take(&mut self, pos: [i32; 3]) -> Option<String> {
            self.sources.remove(&pos)
        }
    }

    fn pool(fluid: &str, infinite_water: bool) -> Pool {
        let mut sources = HashMap::new();
        for x in -2..=2 {
            for z in -2..=2 {
                sources.insert([x, -1, z], fluid.to_owned());
            }
        }
        Pool { sources, infinite_water }
    }

    #[test]
    fn the_pump_drains_a_lava_pool_from_below_outwards() {
        let mut world = pool("minecraft:lava", false);
        let mut state = State::default();
        let mut tank = FluidTank::new(TANK * 3);
        let mut taken = 0;
        while suck(&mut world, &mut state, &mut tank, [0, 0, 0], false) {
            taken += 1;
        }
        assert_eq!(taken, 25);
        assert!(world.sources.is_empty());
        assert_eq!(tank.amount, 25 * BUCKET);
        assert_eq!(state.active.as_deref(), Some("minecraft:lava"));
    }

    #[test]
    fn water_that_refills_stays_and_a_filter_makes_heavy_water() {
        let mut world = pool("minecraft:water", true);
        let mut state = State::default();
        let mut tank = FluidTank::new(TANK);
        assert!(suck(&mut world, &mut state, &mut tank, [0, 0, 0], true));
        assert_eq!(world.sources.len(), 25);
        assert_eq!((tank.fluid.as_deref(), tank.amount), (Some("mekanism:heavy_water"), HEAVY_WATER));
        assert_eq!(next_amount(&tank), HEAVY_WATER);
    }

    #[test]
    fn a_pump_takes_one_fluid_until_reset() {
        let mut world = pool("minecraft:lava", false);
        world.sources.insert([0, -1, 0], "minecraft:water".into());
        let mut state = State { active: Some("minecraft:lava".into()), ..Default::default() };
        let mut tank = FluidTank::new(TANK);
        // The water below is skipped; with no lava node known yet there is nothing else to try.
        assert!(!suck(&mut world, &mut state, &mut tank, [0, 0, 0], false));
        state.reset();
        assert!(suck(&mut world, &mut state, &mut tank, [0, 0, 0], false));
        assert_eq!(tank.fluid.as_deref(), Some("minecraft:water"));
    }

    #[test]
    fn nothing_out_of_range_is_taken() {
        let mut sources = HashMap::new();
        for x in 0..=90 {
            sources.insert([x, -1, 0], "minecraft:lava".to_owned());
        }
        let mut world = Pool { sources, infinite_water: false };
        let mut state = State::default();
        let mut tank = FluidTank::new(u32::MAX);
        while suck(&mut world, &mut state, &mut tank, [0, 0, 0], false) {}
        assert_eq!(world.sources.keys().map(|p| p[0]).min(), Some(80));
    }

    #[test]
    fn the_pump_uses_the_sources_values() {
        assert_eq!(energy::energy_per_tick(BASE_USAGE, &Upgrades::default()), 2);
        assert_eq!(energy::ticks_required(BASE_TICKS, &Upgrades::default()), 19);
        assert_eq!(BASE_OUTPUT * (Upgrades { speed: 8, ..Default::default() }.speed + 1), 2_304);
    }
}
