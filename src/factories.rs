//! Factories: a basic machine's recipes run in several processes side by side, one input and
//! output per process, sharing one energy buffer, chemical tank and set of upgrades.
//!
//! Mekanism's wiki gives the process count of the basic, advanced and elite tiers (3, 5, 7) and
//! says energy use grows with the process count (a basic smelting factory uses three smelters'
//! worth). The ultimate tier's 9 and the shared tank's size are `assumed` (PORT.md).

use crate::chemical::ChemicalTank;
use crate::energy::{self, Upgrades};
use crate::machine::{self, Layout, MachineDef, Step, MACHINES};
use crate::machines::{self, Proc, RECIPES};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, LevelSide, MenuContainer, MenuSlotRulesEvent, ModContainer,
    ModEnergyBuffer, Registrar, Screen, ScreenDrawEvent, ScreenEvent, ServerHost, Tag,
};

/// Tier names and their process counts.
pub const TIERS: [(&str, usize); 4] = [("basic", 3), ("advanced", 5), ("elite", 7), ("ultimate", 9)];

/// The factory's word in its block id, and the machine whose recipes it runs.
pub const KINDS: [(&str, &str); 9] = [
    ("smelting", "energized_smelter"),
    ("enriching", "enrichment_chamber"),
    ("crushing", "crusher"),
    ("compressing", "osmium_compressor"),
    ("combining", "combiner"),
    ("purifying", "purification_chamber"),
    ("injecting", "chemical_injection_chamber"),
    ("infusing", "metallurgic_infuser"),
    ("sawing", "precision_sawmill"),
];

/// A factory's slots: inputs 0..n, outputs n..2n, the sawmill's secondary outputs 2n..3n, then
/// the shared extra slot (combiner's extra input or the chemical item), energy and upgrades.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FactoryLayout {
    pub processes: usize,
    pub secondary: bool,
    pub extra: Option<usize>,
    pub energy: usize,
    pub upgrades: [usize; 2],
    pub count: usize,
}

impl FactoryLayout {
    pub fn new(machine: Layout, processes: usize) -> Self {
        let secondary = machine == Layout::Sawing;
        let mut next = processes * if secondary { 3 } else { 2 };
        let extra = matches!(machine, Layout::ItemChemical | Layout::Combining).then(|| {
            next += 1;
            next - 1
        });
        Self { processes, secondary, extra, energy: next, upgrades: [next + 1, next + 2], count: next + 3 }
    }

    pub(crate) fn proc(&self, p: usize) -> Proc {
        let n = self.processes;
        Proc { input: p, extra: self.extra, outputs: [Some(n + p), self.secondary.then_some(2 * n + p)] }
    }

    pub fn outputs(&self) -> Vec<usize> {
        let n = self.processes;
        (n..if self.secondary { 3 * n } else { 2 * n }).collect()
    }
}

/// One factory block.
#[derive(Debug)]
pub struct FactoryDef {
    pub id: String,
    pub machine: &'static MachineDef,
    pub layout: FactoryLayout,
}

impl FactoryDef {
    pub fn tank_capacity(&self) -> u64 {
        self.machine.chemical_capacity * self.layout.processes as u64
    }
    pub fn max_energy(&self, upgrades: &Upgrades) -> i64 {
        let m = self.machine;
        energy::max_energy(m.usage(), m.base_ticks, self.layout.processes as u32, upgrades)
    }
    fn buffer_capacity(&self) -> i32 {
        energy::clamp_i32(self.max_energy(&Upgrades { speed: energy::MAX_UPGRADES, ..Default::default() }))
    }
}

/// Every factory, in tier then kind order.
pub fn all() -> Vec<FactoryDef> {
    let mut out = Vec::new();
    for (tier, processes) in TIERS {
        for (word, machine_id) in KINDS {
            let machine = MACHINES.iter().find(|m| m.id == machine_id).expect("factory machine");
            out.push(FactoryDef {
                id: format!("{tier}_{word}_factory"),
                machine,
                layout: FactoryLayout::new(machine.layout, processes),
            });
        }
    }
    out
}

/// Menu data slots: ticks per operation, energy (2), max energy (2), tank amount, tank
/// capacity, tank tint (2), then each process's progress, then auto-sort (`factory_sort.rs`).
pub mod data {
    pub const TICKS: usize = 0;
    pub const ENERGY: usize = 1;
    pub const MAX_ENERGY: usize = 3;
    pub const TANK: usize = 5;
    pub const TANK_MAX: usize = 6;
    /// What the tank holds (`chemical::resource_index`).
    pub const TINT: usize = 7;
    /// The warnings all processes share (`machines::warn::GLOBAL`).
    pub const ISSUES: usize = 8;
    /// Each process's progress, its own warnings (`machines::warn`) above [`ISSUE_SHIFT`].
    pub const PROGRESS: usize = 9;
    pub const ISSUE_SHIFT: u32 = 16;
    pub fn progress(d: &[i32], process: usize) -> i32 {
        d[PROGRESS + process] & 0xFFFF
    }
    pub fn process_issues(d: &[i32], process: usize) -> i32 {
        d[PROGRESS + process] >> ISSUE_SHIFT
    }
    /// Every process's warnings and the shared ones.
    pub fn issues(d: &[i32], processes: usize) -> i32 {
        (0..processes).fold(d[ISSUES], |all, p| all | process_issues(d, p))
    }
    /// 1 while auto-sort is on.
    pub const fn sorting(processes: usize) -> usize {
        PROGRESS + processes
    }
    pub const fn count(processes: usize) -> usize {
        PROGRESS + processes + 1
    }
    /// With the side configuration's slots after the processes.
    pub const fn total(processes: usize) -> usize {
        count(processes) + crate::sides::MENU_SLOTS
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    energy: i64,
    progress: Vec<u32>,
    used_so_far: Vec<u32>,
    tank: ChemicalTank,
    sorting: bool,
}

fn ints(nbt: &Compound, key: &str, n: usize) -> Vec<u32> {
    let mut out = match nbt.get(&key.into()) {
        Some(Tag::IntArray(v)) => v.iter().map(|x| (*x).max(0) as u32).collect(),
        _ => Vec::new(),
    };
    out.resize(n, 0);
    out
}

impl State {
    fn read(nbt: &Compound, def: &FactoryDef) -> Self {
        let n = def.layout.processes;
        let energy = match nbt.get(&"energy".into()) {
            Some(Tag::Int(v)) => i64::from(*v),
            Some(Tag::Long(v)) => *v,
            _ => 0,
        };
        Self {
            energy,
            progress: ints(nbt, "progress", n),
            used_so_far: ints(nbt, "used_so_far", n),
            tank: crate::tanks::read_chemicals(nbt, &[def.tank_capacity()]).remove(0),
            sorting: crate::factory_sort::is_on(nbt),
        }
    }

    fn write(&self, nbt: &mut Compound) {
        let arr = |v: &[u32]| Tag::IntArray(v.iter().map(|x| *x as i32).collect());
        nbt.insert("energy".into(), Tag::Int(energy::clamp_i32(self.energy)));
        nbt.insert("progress".into(), arr(&self.progress));
        nbt.insert("used_so_far".into(), arr(&self.used_so_far));
        crate::tanks::write_chemicals(nbt, std::slice::from_ref(&self.tank));
        crate::factory_sort::set(nbt, self.sorting);
    }
}

type Recipe = crate::recipe::MachineRecipe<mod_api::Ingredient, mod_api::ItemStack>;

/// The recipe questions auto-sort asks (`TileEntityFactory.getRecipeForInput`, `findRecipe`
/// with the item's type only, and `isCachedRecipeValid`): the item matches a recipe's main
/// input whatever the count, the combiner's extra slot and the chemical tank are empty or
/// match, and the process's output slots are empty or hold what the recipe makes.
struct SortLookup<'a> {
    def: &'static FactoryDef,
    recipes: &'a std::collections::HashMap<&'static str, Vec<Recipe>>,
    host: &'a dyn Host,
    tank: &'a ChemicalTank,
}

impl SortLookup<'_> {
    fn recipe(&self, items: &[Option<mod_api::ItemStack>], p: usize, item: &mod_api::ItemStack) -> Option<&Recipe> {
        use crate::machine::Stack;
        let proc = self.def.layout.proc(p);
        let holds = |slot: Option<usize>, out: &mod_api::ItemStack| slot.and_then(|i| items[i].as_ref()).is_none_or(|held| held.stacks_with(&out.with_count(held.count())));
        self.def.machine.recipe_types.iter().flat_map(|k| self.recipes.get(k).into_iter().flatten()).find(|r| {
            if !r.input().ingredient.test(self.host, item) {
                return false;
            }
            match r {
                Recipe::ItemToItem { output, .. } => holds(proc.outputs[0], output),
                Recipe::ItemChemicalToItem { chemical, output, .. } => {
                    (self.tank.amount == 0 || self.tank.holds(&chemical.ingredient)) && holds(proc.outputs[0], output)
                }
                Recipe::Combining { extra, output, .. } => {
                    proc.extra.and_then(|i| items[i].as_ref()).is_none_or(|s| extra.ingredient.test(self.host, s)) && holds(proc.outputs[0], output)
                }
                Recipe::Sawing { main, secondary, .. } => {
                    main.as_ref().is_none_or(|m| holds(proc.outputs[0], m)) && secondary.as_ref().is_none_or(|s| holds(proc.outputs[1], s))
                }
                Recipe::ItemToChemical { .. } => false,
            }
        })
    }
}

impl crate::factory_sort::Lookup<mod_api::ItemStack> for SortLookup<'_> {
    fn needed(&self, items: &[Option<mod_api::ItemStack>], p: usize, item: &mod_api::ItemStack) -> Option<u32> {
        self.recipe(items, p, item).map(|r| r.input().count)
    }
    fn produces_output(&self, items: &[Option<mod_api::ItemStack>], p: usize, item: &mod_api::ItemStack) -> bool {
        let out = self.def.layout.proc(p).outputs[0];
        out.is_none_or(|o| items[o].is_none()) || self.recipe(items, p, item).is_some()
    }
    fn max_stack(&self, item: &mod_api::ItemStack) -> u32 {
        self.host.max_stack_size(item.item()).unwrap_or(64)
    }
}

struct Factory(&'static FactoryDef, std::sync::Arc<crate::sides::BlockSides>);

#[mod_api::horizon_part]
impl mod_api::BlockPart for Factory {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Factory {
    /// `TileEntityFactory.preRemoveSideEffects`: the contained experience drops.
    fn pre_remove_side_effects(&self, _: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::PreRemoveSideEffectsEvent<'_>) {
        crate::xp_containment::pre_remove(&event.entity.nbt, [event.pos.x, event.pos.y, event.pos.z]);
    }

    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        let n = self.0.layout.processes;
        State { progress: vec![0; n], used_so_far: vec![0; n], tank: ChemicalTank::new(self.0.tank_capacity()), ..Default::default() }
            .write(&mut nbt);
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, server: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let def = self.0;
        let m = def.machine;
        let l = def.layout;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        if fields.items.len() < l.count {
            fields.items.resize(l.count, None);
        }
        let count = data::count(l.processes);
        if fields.data.len() < data::total(l.processes) {
            fields.data.resize(data::total(l.processes), 0);
        }
        let mut state = State::read(&fields.nbt, def);
        let installed = crate::upgrade_install::tick(&*server, m.id, &mut fields.items, l.upgrades, &mut fields.nbt);
        let upgrades = installed.upgrades();
        crate::xp_containment::tick(server, event.pos, &mut fields.nbt, installed.has(crate::xp_containment::UPGRADE));
        crate::upgrade_install::send(server, event.pos, &mut fields.nbt);
        let host: &dyn Host = &*server;
        let ticks_required = m.ticks_required(&upgrades);
        let per_tick = m.energy_per_tick(&upgrades);
        let max = def.max_energy(&upgrades);
        crate::sides::note_energy_capacity(&mut fields.nbt, max);
        state.energy = state.energy.clamp(0, max);
        machines::charge_from_slot(host, &mut fields.items, l.energy, &mut state.energy, max);
        // Each process's `CachedRecipe` asks `canFunction`: held by redstone, none runs.
        let can_function = crate::redstone::check_here(server, event.pos, &mut fields.nbt);

        let mut active = false;
        let mut issues = vec![0; l.processes];
        let guard = RECIPES.read().unwrap();
        if let Some(recipes) = guard.as_ref() {
            machines::fill_tank(m, recipes, host, &mut fields.items, &mut state.tank, l.extra);
            if state.sorting {
                let inputs: Vec<usize> = (0..l.processes).map(|p| l.proc(p).input).collect();
                let lookup = SortLookup { def, recipes, host, tank: &state.tank };
                crate::factory_sort::sort(&mut fields.items, &inputs, &lookup);
            }
            let base_total = energy::base_chemical_usage(m.base_ticks, &upgrades, m.chemical_upgrades);
            for p in (0..l.processes).filter(|_| can_function) {
                let proc = l.proc(p);
                let found = machines::find_recipe(m, recipes, host, &fields.items, &state.tank, proc);
                let mut can_run = found.is_some_and(|r| machines::outputs_fit(r, &fields.items, host, proc));
                let use_now = energy::constant_use(base_total, state.used_so_far[p], ticks_required, state.progress[p]);
                issues[p] = machines::recipe_issues(m, recipes, host, &fields.items, &state.tank, proc, u64::from(use_now), state.energy < per_tick);
                let mut chemical_now = 0;
                let mut units = 0;
                if let Some(crate::recipe::MachineRecipe::ItemChemicalToItem { chemical, per_tick: true, .. }) = found {
                    units = use_now;
                    chemical_now = chemical.amount * u64::from(units);
                    can_run &= state.tank.amount >= chemical_now;
                }
                let step = machine::process(&mut state.energy, &mut state.progress[p], per_tick, ticks_required, can_run);
                if matches!(step, Step::Running | Step::Finished) {
                    active = true;
                    if chemical_now > 0 {
                        state.tank.extract(chemical_now, false);
                        state.used_so_far[p] += units;
                    }
                }
                match (step, found) {
                    (Step::Finished, Some(recipe)) => {
                        machines::finish(recipe, &mut fields.items, &mut state.tank, proc, recipes, &mut fields.nbt, p);
                        state.used_so_far[p] = 0;
                    }
                    (Step::Idle, _) => state.used_so_far[p] = 0,
                    _ => {}
                }
            }
        }
        drop(guard);

        let active_text = if active { "true" } else { "false" };
        if let Some(level) = host.level(host.dimension()) {
            if level.block_property(host, event.pos, "active").is_some_and(|v| v != active_text) {
                server.set_block_property(event.pos, "active", active_text);
            }
            if let Some(items) = &self.1.items {
                crate::sides::eject_items(server, level, event.pos, &fields.nbt, items, &mut fields.items);
            }
            // `TileEntityMekanism.getRedstoneLevel`: the inventory's slots (upgrades are not in it).
            let signal = crate::comparator::from_items(&*server, &fields.items[..l.upgrades[0].min(fields.items.len())]);
            crate::comparator::report(server, level, event.pos, signal);
        }
        state.write(&mut fields.nbt);
        let [e0, e1] = machine::split_data(state.energy);
        let [m0, m1] = machine::split_data(max);
        // What the tank holds, by its index (clients take the tint and name from it).
        let held = crate::chemical::resource_index(state.tank.chemical.as_deref().filter(|_| state.tank.amount > 0));
        let head = [
            ticks_required.min(0xFFFF) as i32,
            e0,
            e1,
            m0,
            m1,
            state.tank.amount.min(0xFFFF) as i32,
            def.tank_capacity().min(0xFFFF) as i32,
            held,
            issues.iter().fold(0, |all, i| all | i & machines::warn::GLOBAL),
        ];
        fields.data[..data::PROGRESS].copy_from_slice(&head);
        for (p, progress) in state.progress.iter().enumerate() {
            fields.data[data::PROGRESS + p] = (*progress).min(0xFFFF) as i32 | (issues[p] & !machines::warn::GLOBAL) << data::ISSUE_SHIFT;
        }
        fields.data[data::sorting(l.processes)] = i32::from(state.sorting);
        fields.data[count..data::total(l.processes)].copy_from_slice(&crate::sides::menu_data(&fields.nbt, &self.1));
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        if event.context.id == machines::DUMP_ID {
            // `IHasDumpButton.dump`: the shared chemical tank is emptied, radiating what was
            // radioactive in it (`dumpOrClearContents`).
            if self.0.machine.layout != Layout::ItemChemical {
                return;
            }
            crate::radiation::dump_or_clear(host, event.context.pos, &mut fields.nbt);
            *event.entity = fields;
            return;
        }
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, self.0.layout.upgrades, event.context)
            || crate::factory_sort::press(&mut fields.nbt, event.context.id)
            || crate::sides::press(&mut fields.nbt, &self.1, event.context.id)
        {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(screen_for(self.0))
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        let n = self.0.layout.processes;
        crate::machine_screen::click(&spec(self.0), event.at, event.right)
            .or_else(|| crate::side_screen::screen_click(host, event, data::count(n), width(self.0)))
            .or_else(|| crate::factory_sort::click(event.at))
            .or_else(|| dump_button(self.0).filter(|r| crate::mb_screen::inside(event.at, *r)).map(|_| machines::DUMP_ID))
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let n = self.0.layout.processes;
        let d = event.data;
        if d.len() >= data::count(n) {
            event.lines.extend(crate::gui::warning_tooltip(host, event.at, width(self.0), &machines::warnings(data::issues(d, n))));
            let energy = machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]);
            let max = machine::join_data(d[data::MAX_ENERGY], d[data::MAX_ENERGY + 1]);
            let running = (0..n).filter(|&p| data::progress(d, p) > 0).count() as u32;
            let redstone = crate::sides::shown_redstone(&d[data::count(n)..]);
            let lines = crate::machine_screen::tooltip(host, &spec(self.0), running, energy, max, event.at, redstone);
            event.lines.extend(lines);
            if !crate::machine_screen::window_covers(&spec(self.0), event.at) {
                event.lines.extend(crate::factory_sort::tooltip(host, event.at));
            }
        }
        crate::side_screen::screen_tooltip(host, event, data::count(n), width(self.0));
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        draw(host, self.0, event);
        let n = self.0.layout.processes;
        let redstone = crate::sides::shown_redstone(event.data.get(data::count(n)..).unwrap_or(&[]));
        crate::machine_screen::draw(host, spec(self.0), &mut *event.draw, event.origin, redstone);
        let on = event.data.get(data::sorting(n)).is_some_and(|v| *v != 0);
        crate::factory_sort::draw(host, &mut *event.draw, event.origin, on);
        if let Some(r) = dump_button(self.0) {
            machines::draw_dump_button(&mut *event.draw, event.origin, r);
        }
        crate::side_screen::screen_draw(host, event, data::count(n), width(self.0));
    }
}

/// `GuiDumpButton` (21 × 10) on the chemical factories, right of the chemical bar.
fn dump_button(def: &FactoryDef) -> Option<[f32; 4]> {
    (def.machine.layout == Layout::ItemChemical).then_some([if def.layout.processes >= 9 { 182.0 } else { 148.0 }, 76.0, 21.0, 10.0])
}

/// `GuiFactory`'s size: 176 × 166, 34 wider for the ultimate tier, 11 taller with the chemical
/// bar, 21 for the sawmill's second output row.
fn width(def: &FactoryDef) -> f32 {
    if def.layout.processes >= 9 { 210.0 } else { 176.0 }
}

fn height(def: &FactoryDef) -> f32 {
    match def.machine.layout {
        Layout::ItemChemical => 177.0,
        Layout::Sawing => 187.0,
        _ => 166.0,
    }
}

/// Where the inventory goes: 18 further right on the ultimate tier.
fn inventory_x(def: &FactoryDef) -> f32 {
    8.0 + (width(def) - 176.0) / 2.0
}

fn spec(def: &'static FactoryDef) -> crate::machine_screen::Spec {
    let label_dy = if matches!(def.machine.layout, Layout::ItemChemical | Layout::Sawing) { 2.0 } else { 3.0 };
    crate::machine_screen::Spec {
        id: &def.id,
        base_usage: def.machine.usage(),
        upgrades: def.layout.upgrades,
        width: width(def),
        title_y: 4.0,
        inventory_label: [8.0 + if def.layout.processes >= 9 { 18.0 } else { 0.0 }, height(def) - 94.0 + label_dy],
        energy_tab: true,
        redstone: true,
        title_span: None,
    }
}

/// The first process's x and the step between processes (`GuiFactory`, `TileEntityFactory`).
fn columns(processes: usize) -> (f32, f32) {
    match processes {
        3 => (55.0, 38.0),
        5 => (35.0, 26.0),
        7 => (29.0, 19.0),
        _ => (27.0, 19.0),
    }
}

/// Item positions (a Mekanism slot's frame + 1): inputs at y 13, outputs at 57 (the sawmill's
/// second row at 77), the energy slot at (7, 13), the extra slot at (7, 57); the upgrade slots
/// off the screen (`machine_screen.rs`, not hidden: Horizon refuses clicks on hidden slots).
fn slot_positions(l: &FactoryLayout) -> Vec<Option<[f32; 2]>> {
    let mut out = vec![None; l.count];
    let (base, step) = columns(l.processes);
    for p in 0..l.processes {
        let x = base + step * p as f32 + 1.0;
        let proc = l.proc(p);
        out[proc.input] = Some([x, 14.0]);
        out[proc.outputs[0].unwrap()] = Some([x, 58.0]);
        if let Some(s) = proc.outputs[1] {
            out[s] = Some([x, 78.0]);
        }
    }
    if let Some(e) = l.extra {
        out[e] = Some([8.0, 58.0]);
    }
    out[l.energy] = Some([8.0, 14.0]);
    out[l.upgrades[0]] = Some([-10_000.0, -10_000.0]);
    out[l.upgrades[1]] = Some([-10_000.0, -10_000.0]);
    out
}

fn screen_for(def: &FactoryDef) -> Screen {
    Screen {
        width: width(def),
        height: height(def),
        slots: crate::machine::screen_slots(slot_positions(&def.layout)),
        inventory_y: height(def) - 82.0,
        inventory_x: inventory_x(def),
        own_background: true,
        own_labels: true,
        ..Default::default()
    }
}

fn draw(host: &dyn mod_api::ClientHost, def: &FactoryDef, event: &mut ScreenDrawEvent<'_>) {
    let n = def.layout.processes;
    let d = event.data;
    if d.len() < data::count(n) {
        return;
    }
    let [ox, oy] = event.origin;
    let (w, h) = (width(def), height(def));
    let l = &def.layout;
    let inputs: Vec<usize> = (0..n).map(|p| l.proc(p).input).collect();
    let outputs: Vec<usize> = (0..n).flat_map(|p| l.proc(p).outputs.into_iter().flatten()).collect();
    let mut shown = slot_positions(l);
    for i in l.upgrades {
        shown[i] = None;
    }
    crate::gui::background(&mut *event.draw, event.origin, [w, h], &shown, |i| {
        if inputs.contains(&i) {
            crate::gui::SlotKind::Input
        } else if outputs.contains(&i) {
            crate::gui::SlotKind::Output
        } else if i == l.energy {
            crate::gui::SlotKind::Power
        } else if Some(i) == l.extra {
            crate::gui::SlotKind::Extra
        } else {
            crate::gui::SlotKind::Normal
        }
    }, [inventory_x(def), h - 82.0]);
    let draw = &mut *event.draw;
    let ticks = d[data::TICKS].max(1) as f32;
    // `ProgressType.DOWN` (8 × 20) under each input.
    let (base, step) = columns(n);
    for p in 0..n {
        let r = [ox + 4.0 + base + step * p as f32, oy + 33.0, 8.0, 20.0];
        let f = (data::progress(d, p) as f32 / ticks).min(1.0);
        let issues = data::process_issues(d, p);
        let proc = l.proc(p);
        for (bit, slot) in [(machines::warn::INPUT, Some(proc.input)), (machines::warn::OUTPUT, proc.outputs[0]), (machines::warn::SECOND_OUTPUT, proc.outputs[1])] {
            if issues & bit != 0 {
                machines::slot_warning(draw, event.origin, slot.and_then(|i| shown[i]));
            }
        }
        if !draw.sprite("mekanism:progress/down/empty", [0.0, 0.0, 8.0, 20.0], r, None) {
            draw.fill(r, 0xFF_37_37_37);
        }
        let filled = (20.0 * f).round();
        if issues & machines::warn::MISMATCH != 0 {
            draw.sprite("mekanism:progress/down/warning", [0.0, 0.0, 8.0, 20.0], r, None);
        } else if filled > 0.0 {
            draw.sprite("mekanism:progress/down/full", [0.0, 0.0, 8.0, filled], [r[0], r[1], 8.0, filled], None);
        }
        crate::gui::hover(r, crate::gui::Tip::Progress(f));
    }
    // `GuiVerticalPowerBar` at (imageWidth - 12, 16), 52 tall (73 on the sawmill), framed.
    let energy = machine::join_data(d[data::ENERGY], d[data::ENERGY + 1]) as f32;
    let max = machine::join_data(d[data::MAX_ENERGY], d[data::MAX_ENERGY + 1]).max(1) as f32;
    let bar_h = if def.machine.layout == Layout::Sawing { 75.0 } else { 54.0 };
    let bar = [ox + w - 12.0, oy + 16.0, 6.0, bar_h];
    crate::gui::power_bar(draw, bar, energy / max);
    if d[data::ISSUES] & machines::warn::ENERGY != 0 {
        crate::gui::bar_warning(draw, bar, energy / max);
    }
    crate::gui::retip(crate::gui::Tip::Energy(energy.max(0.0) as u64, max as u64));
    // `GuiChemicalBar` (7, 76), 138 (172) × 4, framed.
    if def.tank_capacity() > 0 {
        let tint = crate::chemical::resource_at(d[data::TINT]).map_or(0, crate::chemical::tint);
        let frac = (d[data::TANK].max(0) as f32 / d[data::TANK_MAX].max(1) as f32).min(1.0);
        let r = [ox + 7.0, oy + 76.0, if n >= 9 { 174.0 } else { 140.0 }, 6.0];
        crate::gui::horizontal_bar_of(draw, r, frac, tint, crate::gui::Fill::of_resource(d[data::TINT], true));
        if d[data::ISSUES] & machines::warn::EXTRA != 0 {
            crate::gui::bar_warning(draw, r, frac);
        }
        let name = crate::chemical::resource_name(host, d[data::TINT], true);
        crate::gui::hover(r, crate::gui::Tip::Amount { key: name, amount: d[data::TANK].max(0) as u64 });
    }
    // `GuiCombiningFactory`: the extra slot, for all processes.
    if def.tank_capacity() == 0 && d[data::ISSUES] & machines::warn::EXTRA != 0 {
        machines::slot_warning(draw, event.origin, l.extra.and_then(|i| shown[i]));
    }
    crate::gui::warning_tab(draw, event.origin, w, &machines::warnings(data::issues(d, n)));
}

/// Upgrade slots take only upgrades; outputs take nothing from the player.
struct FactorySlots(&'static FactoryDef);

#[mod_api::horizon_part]
impl mod_api::MenuPart for FactorySlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main {
            return;
        }
        let l = &self.0.layout;
        crate::upgrade_install::slot_rule(host, self.0.machine.id, l.upgrades, event);
        if l.outputs().contains(&event.slot) {
            event.may_place = false;
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    for def in all() {
        let def: &'static FactoryDef = Box::leak(Box::new(def));
        let id = format!("mekanism:{}", def.id);
        let block = r.block_key(&id);
        let l = def.layout;
        let sides = crate::sides::ItemSlots { inputs: (0..l.processes).collect(), outputs: l.outputs(), energy: l.energy, extra: l.extra, pair: false, ..Default::default() };
        let (inputs, outputs) = crate::sides::container_slots(&sides);
        let all: Vec<usize> = (0..l.count).collect();
        r.block_container(
            &block,
            ModContainer {
                slots: l.count,
                faces: std::array::from_fn(|_| all.clone()),
                inputs,
                outputs,
                menu: Some(id.clone()),
                ..Default::default()
            },
        );
        let cap = def.buffer_capacity();
        r.block_energy(
            &block,
            ModEnergyBuffer { capacity: cap, max_insert: cap, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() },
        );
        let kind = r.block_entity_type(&crate::mek_id(&def.id)).blocks(&[id.as_str()]).build();
        crate::machine_sound::attach(r, &kind, &id);
        let items = crate::sides::provide(r, block, &kind, sides, machines::charges);
        let chem = if def.tank_capacity() > 0 { crate::sides::chem_config_of(def.machine.id) } else { None };
        let block_sides = std::sync::Arc::new(crate::sides::BlockSides { items: Some(items), chem, fluid: None, energy: true, qe: false });
        r.block_entity_part(&kind, Factory(def, block_sides)).expect("mekanism factory type");
        if def.tank_capacity() > 0 {
            let machine = def.machine;
            let chem_sides = crate::sides::chem_config(machine.id).expect("factory side configuration");
            let outputs = if chem_sides.supports(crate::sides::DataType::Output) { vec![0] } else { vec![] };
            crate::transfer::provide_sided(
                r,
                block,
                &kind,
                crate::transfer::ChemicalPorts {
                    capacities: vec![def.tank_capacity()],
                    inputs: vec![0],
                    outputs,
                    accepts: Box::new(move |_, chemical| machines::uses_chemical(machine, chemical)),
                },
                chem_sides,
            );
        }
        r.menu_part(&id, FactorySlots(def));
        crate::use_prediction::open_menu(r, block);
        crate::security_tab::secured(&kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::serde_json::{self, Value};

    #[test]
    fn tiers_have_the_wikis_process_counts() {
        let counts: Vec<usize> = TIERS.iter().map(|t| t.1).collect();
        assert_eq!(&counts[..3], &[3, 5, 7]);
    }

    #[test]
    fn slots_do_not_overlap_and_cover_the_container() {
        for def in all() {
            let l = def.layout;
            let mut seen = vec![false; l.count];
            let mut mark = |i: usize| {
                assert!(!seen[i], "{}: slot {i} used twice", def.id);
                seen[i] = true;
            };
            for p in 0..l.processes {
                let proc = l.proc(p);
                mark(proc.input);
                proc.outputs.iter().flatten().for_each(|&o| mark(o));
            }
            l.extra.into_iter().chain([l.energy]).chain(l.upgrades).for_each(&mut mark);
            assert!(seen.iter().all(|s| *s), "{}: unused slots", def.id);
            assert_eq!(slot_positions(&l).iter().filter(|p| p.is_some()).count(), l.count);
            let screen = screen_for(&def);
            crate::gui::assert_slots_inside(&def.id, [screen.width, screen.height], screen.inventory_y, &screen.slots);
        }
    }

    #[test]
    fn energy_grows_with_processes() {
        let up = Upgrades::default();
        let defs = all();
        let smelting = |tier: &str| defs.iter().find(|d| d.id == format!("{tier}_smelting_factory")).unwrap();
        let smelter = MACHINES.iter().find(|m| m.id == "energized_smelter").unwrap();
        // Three processes running use three smelters' energy, and the buffer holds three times as much.
        assert_eq!(smelting("basic").max_energy(&up), 3 * smelter.max_energy(&up));
        assert_eq!(smelting("advanced").max_energy(&up), 5 * smelter.max_energy(&up));
    }

    #[test]
    fn menus_match_the_factories() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon/menu");
        for def in all() {
            let path = root.join(format!("{}.json", def.id));
            let json: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(json["slots"].as_u64(), Some(def.layout.count as u64), "{}", def.id);
            assert_eq!(json["data_slots"].as_u64(), Some(data::total(def.layout.processes) as u64), "{}", def.id);
            let results: Vec<usize> = json["results"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect();
            assert_eq!(results, def.layout.outputs(), "{}", def.id);
        }
    }
}
