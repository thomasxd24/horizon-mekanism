//! Generators that burn fuel: the heat generator (lava, furnace fuel turned into lava, and lava
//! around it), the gas-burning generator (hydrogen, ethene) and the bio-generator (bio fuel).
//!
//! Values are Mekanism 10.8's defaults (`docs/SOURCE_FACTS.md`, Generators). Energy is in FE.

use crate::chemical::ChemicalTank;
use crate::machine;
use crate::tanks::{self, FluidTank};
use crate::transfer::{self, ChemicalPorts};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Direction, Host, ItemStack, LevelRef, LevelSide, ModContainer,
    ModEnergyBuffer, ModFluidTanks, Registrar, Screen, ScreenDrawEvent, ScreenEvent, ServerHost, Tag,
};
use std::sync::OnceLock;

/// Heat generator: its lava tank, the lava it burns a tick for `HEAT_PER_BURN` heat, and the most
/// it makes a tick (`GeneratorsConfig`, `TileEntityHeatGenerator`).
pub const LAVA_TANK: u32 = 1_000;
pub const LAVA_PER_TICK: u32 = 100;
pub const HEAT_PER_BURN: i64 = 100;
pub const HEAT_MAX: i64 = 159;
/// The heat generator's heat holder (`HEAT_CAPACITY`, `INVERSE_CONDUCTION_COEFFICIENT`,
/// `INVERSE_INSULATION_COEFFICIENT`) and `THERMAL_EFFICIENCY`.
pub const HEAT_SPEC: crate::heat::Spec = crate::heat::Spec { capacity: 10.0, inverse_conduction: 5.0, inverse_insulation: 100.0 };
const THERMAL_EFFICIENCY: f64 = 0.5;

/// `TileEntityHeatGenerator.simulate`'s energy step: the heat it loses toward the air's
/// temperature (half the difference), and the energy that makes by Carnot's efficiency, at most
/// [`HEAT_MAX`], with the fraction carried to the next tick. `(heat lost, energy, carry)`; `room`
/// is what the buffer still takes (a full buffer makes nothing and keeps the carry).
pub fn heat_to_energy(temperature: f64, ambient: f64, carry: f64, room: i64) -> (f64, i64, f64) {
    let carnot = 1.0 - ambient.min(temperature) / ambient.max(temperature);
    let lost = THERMAL_EFFICIENCY * (temperature - ambient);
    let energy = (lost.abs() * carnot).min(HEAT_MAX as f64);
    if energy <= 0.0 || room <= 0 {
        return (lost, 0, carry);
    }
    let total = carry + energy;
    let made = (total.floor() as i64).min(HEAT_MAX);
    let mut rest = if made == HEAT_MAX { 0.0 } else { total - made as f64 };
    let went = made.min(room);
    if went < made {
        rest = 0.0;
    }
    (lost, went, rest)
}
/// A lava bucket's furnace burn time: furnace fuel becomes `1,000 × burn ÷ this` mB of lava.
pub const LAVA_BUCKET_BURN: i64 = 20_000;
/// Gas-burning generator's tank, mB.
pub const GAS_TANK: u64 = 1_000;
/// Bio-generator: its bioethanol tank, mB per bio fuel item, and FE a tick for 1 mB.
pub const BIO_TANK: u32 = 576;
pub const BIO_PER_ITEM: u32 = 64;
pub const BIO_PER_TICK: i64 = 25;

/// A gas fuel: FE per mB, and the most mB it burns a tick with a full tank.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GasFuel {
    pub chemical: &'static str,
    pub energy_per_mb: i64,
    pub max_burn: u64,
}

pub const GAS_FUELS: [GasFuel; 2] = [
    GasFuel { chemical: "mekanism:hydrogen", energy_per_mb: 2, max_burn: 10 },
    GasFuel { chemical: "mekanism:ethene", energy_per_mb: 8, max_burn: 10 },
];

/// One tick of a gas-burning generator: `min(ceil(max_burn × fullness), stored)` mB, its energy
/// limited by the buffer's room, and the mB that energy used (rounded up). `(mB, FE)`.
pub fn gas_tick(fuel: &GasFuel, stored: u64, capacity: u64, energy_room: i64) -> (u64, i64) {
    if capacity == 0 || stored == 0 || energy_room <= 0 {
        return (0, 0);
    }
    let burn = (u128::from(fuel.max_burn) * u128::from(stored)).div_ceil(u128::from(capacity)) as u64;
    let burn = burn.min(stored);
    let made = (burn as i64 * fuel.energy_per_mb).min(energy_room);
    let used = (made as u64).div_ceil(fuel.energy_per_mb.max(1) as u64);
    (used, made)
}

/// `FluidInventorySlot.fillTank` on a one-item stack in a fuel slot: the item's own fluid
/// handler gives up to `room` mB of a fluid `accepts` takes, and the emptied item stays in the
/// slot. `(fluid, mB)` moved, or `None` (not a container, wrong fluid, a stack of several).
fn drain_container(host: &mut dyn ServerHost, slot: &mut Option<ItemStack>, accepts: impl Fn(&str) -> bool, room: u32) -> Option<(String, u32)> {
    use mod_api::HostTransaction;
    let stack = slot.clone().filter(|s| s.count() == 1)?;
    if room == 0 {
        return None;
    }
    let outcome: Result<(String, u32, Option<ItemStack>), ()> = host.transaction(|h, tx| {
        let place = h.scratch_slots(tx, stack.clone()).ok().flatten().ok_or(())?;
        let cap = place.capability(h, &mod_api::ITEM_FLUIDS).ok_or(())?;
        for i in 0..cap.size(h) {
            if cap.amount(h, i) == 0 {
                continue;
            }
            let Some(resource) = cap.resource(h, i) else { continue };
            let Some(key) = resource.fluid().key() else { continue };
            let id = key.id(&*h);
            if !accepts(&id) {
                continue;
            }
            let took = cap.extract(h, tx, i, &resource, room);
            if took > 0 {
                let after = h.scratch_take_slots(tx, &place).and_then(|(first, caught)| first.or(caught));
                return Ok((id, took, after));
            }
        }
        Err(())
    });
    let (id, took, after) = outcome.ok()?;
    *slot = after;
    Some((id, took))
}

/// Lava a furnace fuel with burn time `burn` turns into, mB.
pub fn lava_for(burn: i32) -> u32 {
    (i64::from(LAVA_TANK) * i64::from(burn.max(0)) / LAVA_BUCKET_BURN) as u32
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Heat,
    Gas,
    Bio,
}

impl Kind {
    fn id(self) -> &'static str {
        match self {
            Kind::Heat => "mekanismgenerators:heat_generator",
            Kind::Gas => "mekanismgenerators:gas_burning_generator",
            Kind::Bio => "mekanismgenerators:bio_generator",
        }
    }
    /// Energy buffer, FE (`GeneratorsStorageConfig`; the gas-burning generator holds a tank of
    /// hydrogen's worth).
    fn capacity(self) -> i64 {
        match self {
            Kind::Heat => 240,
            Kind::Gas => GAS_TANK as i64 * GAS_FUELS[0].energy_per_mb,
            Kind::Bio => 600,
        }
    }
    /// Fuel slot, then the slot that charges an item from the generator.
    fn slots(self) -> usize {
        match self {
            Kind::Heat | Kind::Gas | Kind::Bio => 2,
        }
    }
}

static BIO_FUEL: OnceLock<mod_api::ItemKey> = OnceLock::new();

fn int(nbt: &Compound, key: &str) -> i64 {
    match nbt.get(&key.into()) {
        Some(Tag::Int(v)) => i64::from(*v),
        Some(Tag::Long(v)) => *v,
        _ => 0,
    }
}

struct Generator(Kind);

#[mod_api::horizon_part]
impl mod_api::BlockPart for Generator {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Generator {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        nbt.insert("energy".into(), Tag::Int(0));
        match self.0 {
            Kind::Gas => tanks::write_chemicals(&mut nbt, &[ChemicalTank::new(GAS_TANK)]),
            Kind::Bio => tanks::write_fluids(&mut nbt, &[FluidTank::new(BIO_TANK)]),
            Kind::Heat => tanks::write_fluids(&mut nbt, &[FluidTank::new(LAVA_TANK)]),
        }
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
        let kind = self.0;
        if fields.items.len() < SLOT_COUNT {
            fields.items.resize(SLOT_COUNT, None);
        }
        if fields.data.len() < DATA {
            fields.data.resize(DATA, 0);
        }
        crate::upgrade_install::tick(&*host, kind.id(), &mut fields.items, UPGRADES, &mut fields.nbt);
        crate::upgrade_install::send(host, pos, &mut fields.nbt);
        let cap = kind.capacity();
        let mut energy = int(&fields.nbt, "energy").clamp(0, cap);
        let mut active = false;
        // What the screen shows: energy made this tick, chemical burnt (hundredths of a mB),
        // the heat generator's temperature, heat passed on and lost (kelvin), and the tank.
        let mut production = 0i64;
        let mut used = 0u64;
        let mut heat_shown = [0.0f64; 3];
        let mut shown = crate::mb_screen::Tank::default();
        // `canFunction`: held by redstone, a generator burns nothing and gives nothing out.
        let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
        // `getRedstoneLevel` of the heat, gas-burning and bio generators: their fuel tank.
        let (fuel_fill, signal) = match kind {
            Kind::Heat => {
                let mut tank = tanks::read_fluids(&fields.nbt, &[LAVA_TANK]).remove(0);
                // A lava container (a Mekanism tank, a modded bucket) fills the tank first
                // (`FluidFuelInventorySlot.fillOrBurn`).
                let room = LAVA_TANK.saturating_sub(tank.amount);
                if let Some((id, took)) = drain_container(host, &mut fields.items[0], |f| f == "minecraft:lava" || f == "minecraft:flowing_lava", room) {
                    tank.insert(&id, took, false);
                }
                // Furnace fuel becomes lava when all of it fits.
                if let Some(stack) = fields.items[0].clone()
                    && let Some(burn) = host.item_burn_time(stack.item()).filter(|t| *t > 0)
                {
                    let lava = lava_for(burn);
                    // A lava bucket leaves its bucket, as a furnace does.
                    let remainder = host.item_crafting_remainder(&stack);
                    let single = stack.count() == 1;
                    if lava > 0 && (remainder.is_none() || single) && tank.insert("minecraft:lava", lava, true) == lava {
                        tank.insert("minecraft:lava", lava, false);
                        machine::take(&mut fields.items[0], 1);
                        if let Some(rest) = remainder {
                            fields.items[0] = Some(rest);
                        }
                    }
                }
                // `onUpdateServer`: lava beside it (and the Nether) and burnt lava heat it; it loses
                // heat toward the air, made into energy by Carnot's efficiency; then it passes
                // heat to a heat holder below it and to the air on each side (`simulate`).
                let ambient = match crate::heat::double(&fields.nbt, "ambient") {
                    Some(a) => a,
                    None => {
                        let a = crate::heat::ambient_at(&*host, level, pos);
                        crate::heat::put_double(&mut fields.nbt, "ambient", a);
                        a
                    }
                };
                let mut c = crate::heat::read(&fields.nbt, HEAT_SPEC);
                c.handle(crate::power::heat_production(&*host, level, pos) as f64);
                if can_function && tank.amount >= LAVA_PER_TICK && energy < cap {
                    tank.extract(LAVA_PER_TICK);
                    c.handle(HEAT_PER_BURN as f64);
                    active = true;
                }
                let carry = crate::heat::double(&fields.nbt, "partial_energy").unwrap_or(0.0);
                let (lost, made, carry) = heat_to_energy(c.temperature(), ambient, carry, cap - energy);
                c.handle(-lost);
                energy += made;
                production = made;
                crate::heat::put_double(&mut fields.nbt, "partial_energy", carry);
                // `getAdjacent`: only through the bottom face.
                let below = [pos[0], pos[1] - 1, pos[2]];
                if let Some(h) = level.capability(host, &crate::heat::HEAT, below, Some(Direction::Up)) {
                    let sink = crate::heat::Sink { temperature: h.temperature(host), capacity: h.heat_capacity(host), inverse_conduction: h.inverse_conduction(host) };
                    let given = crate::heat::to_neighbour(&c, &sink);
                    if given > crate::heat::EPSILON {
                        heat_shown[1] = given / HEAT_SPEC.capacity;
                        c.handle(-given);
                        let _: Result<bool, ()> = mod_api::HostTransaction::transaction(host, |hh, tx| Ok(h.handle_heat(hh, tx, given)));
                    }
                }
                // To the air: the bottom with no insulation (`DefaultInsulationCapacitor`).
                for side in Direction::ALL {
                    let insulation = if side == Direction::Down { 0.0 } else { HEAT_SPEC.inverse_insulation };
                    let inverse = crate::heat::AIR_INVERSE + insulation + HEAT_SPEC.inverse_conduction;
                    let t = c.temperature();
                    let to_air = (t - ambient) / inverse;
                    c.handle(-to_air * HEAT_SPEC.capacity);
                    heat_shown[2] += to_air.max(0.0);
                }
                heat_shown[0] = c.temperature();
                crate::heat::write(&mut fields.nbt, &c);
                shown = fluid_shown(&tank);
                let fill = (u64::from(tank.amount) * 1000 / u64::from(LAVA_TANK)) as i32;
                let signal = crate::comparator::from_contents(u128::from(tank.amount), u128::from(LAVA_TANK));
                tanks::write_fluids(&mut fields.nbt, &[tank]);
                (fill, signal)
            }
            Kind::Gas => {
                let mut tank = tanks::read_chemicals(&fields.nbt, &[GAS_TANK]).remove(0);
                // The fuel slot empties a chemical item of a fuel into the tank.
                if let Some(stack) = fields.items[0].clone()
                    && let Some((id, _)) = crate::chem_items::contents(&stack)
                    && gas_fuel(0, &id)
                    && (tank.amount == 0 || tank.chemical.as_deref() == Some(id.as_str()))
                {
                    let room = tank.capacity.saturating_sub(tank.amount);
                    if room > 0
                        && let Some((id, took, emptied)) = crate::chem_items::drain(&stack, Some(&id), room)
                    {
                        tank.insert(&id, took, false);
                        fields.items[0] = Some(emptied);
                    }
                }
                if let Some(fuel) = tank.chemical.as_deref().and_then(|c| GAS_FUELS.iter().find(|f| f.chemical == c)).filter(|_| can_function) {
                    let (burnt, made) = gas_tick(fuel, tank.amount, tank.capacity, cap - energy);
                    if burnt > 0 {
                        tank.extract(burnt, false);
                        energy += made;
                        production = made;
                        used = burnt * 100;
                        active = true;
                    }
                }
                if let Some(id) = tank.chemical.clone().filter(|_| tank.amount > 0) {
                    shown = crate::mb_screen::Tank { kind: 2, amount: tank.amount, capacity: tank.capacity, tint: crate::chemical::tint(&id), id };
                } else {
                    shown.capacity = tank.capacity;
                }
                let fill = (tank.amount * 1000 / GAS_TANK) as i32;
                let signal = crate::comparator::from_contents(u128::from(tank.amount), u128::from(GAS_TANK));
                tanks::write_chemicals(&mut fields.nbt, &[tank]);
                (fill, signal)
            }
            Kind::Bio => {
                let mut tank = tanks::read_fluids(&fields.nbt, &[BIO_TANK]).remove(0);
                let is_bio = |s: &ItemStack| BIO_FUEL.get().is_some_and(|k| *k == s.item());
                // A bioethanol container fills the tank (`FluidFuelInventorySlot.forFuel`'s
                // fluid side).
                let room = BIO_TANK.saturating_sub(tank.amount);
                if let Some((id, took)) = drain_container(host, &mut fields.items[0], |f| f == "mekanismgenerators:bioethanol", room) {
                    tank.insert(&id, took, false);
                }
                if fields.items[0].as_ref().is_some_and(is_bio) && tank.insert("mekanismgenerators:bioethanol", BIO_PER_ITEM, true) == BIO_PER_ITEM {
                    tank.insert("mekanismgenerators:bioethanol", BIO_PER_ITEM, false);
                    machine::take(&mut fields.items[0], 1);
                }
                if can_function && tank.amount > 0 && cap - energy >= BIO_PER_TICK {
                    tank.extract(1);
                    energy += BIO_PER_TICK;
                    production = BIO_PER_TICK;
                    active = true;
                }
                shown = fluid_shown(&tank);
                let fill = (u64::from(tank.amount) * 1000 / u64::from(BIO_TANK)) as i32;
                let signal = crate::comparator::from_contents(u128::from(tank.amount), u128::from(BIO_TANK));
                tanks::write_fluids(&mut fields.nbt, &[tank]);
                (fill, signal)
            }
        };
        crate::comparator::report(host, level, pos, signal);
        // Charge an item in the charge slot.
        if kind.slots() > 1
            && let Some(stack) = fields.items[1].clone()
        {
            let (went, charged) = crate::energy_items::charge(&*host, &stack, energy.min(i64::from(i32::MAX)));
            if went > 0 {
                energy -= went;
                fields.items[1] = Some(charged);
            }
        }
        // Out of the front only (`TileEntityGenerator`).
        let sides = match level.block_property(&*host, pos, "facing").and_then(|f| transfer::direction(&f)) {
            Some(front) => vec![front],
            None => Direction::ALL.to_vec(),
        };
        if can_function {
            energy -= push_energy(host, level, pos, &sides, energy);
        }
        let active_text = if active { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").is_some_and(|v| v != active_text) {
            host.set_block_property(pos, "active", active_text);
        }
        fields.nbt.insert("energy".into(), Tag::Int(crate::energy::clamp_i32(energy)));
        let [e0, e1] = machine::split_data(energy);
        let [m0, m1] = machine::split_data(cap);
        let mut values = vec![e0, e1, m0, m1, fuel_fill, i32::from(active), crate::redstone::data(&fields.nbt)];
        values.extend(machine::split_data(production));
        values.extend(machine::split_data(used.min(i64::MAX as u64) as i64));
        for v in heat_shown {
            values.extend(machine::split_data((v * 10_000.0).round().clamp(0.0, i64::MAX as f64) as i64));
        }
        values.extend(shown.write());
        fields.data[..DATA].copy_from_slice(&values);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        let slots = slot_positions(self.0);
        Some(Screen { width: 176.0, height: 166.0, slots: crate::machine::screen_slots(slots), inventory_y: 84.0, inventory_x: 8.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, UPGRADES, event.context) || crate::redstone::press(&mut fields.nbt, event.context.id) {
            *event.entity = fields;
        }
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::machine_screen::click(&spec(self.0), event.at, event.right)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        event.lines.extend(crate::machine_screen::tooltip(host, &spec(self.0), 0, 0, 0, event.at, v.redstone));
        if crate::machine_screen::window_covers(&spec(self.0), event.at) || !event.lines.is_empty() {
            return;
        }
        if crate::mb_screen::inside(event.at, crate::machine_screen::ENERGY_TAB) {
            // `GuiEnergyTab`: what it makes a tick.
            event.lines.push(tr("gui.mekanismgenerators.producing.amount", &[&crate::mb_screen::joules(v.production.max(0) as u64)]));
            return;
        }
        if self.0 == Kind::Heat && crate::mb_screen::inside(event.at, crate::gui::HEAT_TAB) {
            let k = |x: f64| format!("{} K", crate::gui::kelvin(x));
            event.lines.push(tr("temperature.mekanism.short", &[&k(v.heat[0])]));
            event.lines.push(tr("gui.mekanism.transferred_rate", &[&k(v.heat[1])]));
            event.lines.push(tr("gui.mekanism.dissipated", &[&k(v.heat[2])]));
            return;
        }
        let gauge = if self.0 == Kind::Bio { BIO_BAR } else { WIDE_GAUGE };
        if crate::mb_screen::inside(event.at, gauge) {
            // `GuiGauge.getTooltipText`: the contents' name and amount, or empty.
            event.lines.push(if v.tank.kind == 0 { tr("gui.mekanism.empty", &[]) } else { format!("{}: {} mB", v.tank.name(host), crate::mb_screen::format(v.tank.amount)) });
            return;
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let d = event.data;
        let Some(v) = Shown::read(d) else { return };
        let [ox, oy] = event.origin;
        crate::gui::ARMOR_GENERATOR.draw(&mut *event.draw, event.origin);
        let slots = slot_positions(self.0);
        // The fuel slot on the left, the charge slot on the right.
        let kinds: Vec<crate::gui::SlotKind> =
            slots.iter().map(|s| if s.is_some_and(|p| p[0] > 100.0) { crate::gui::SlotKind::Power } else { crate::gui::SlotKind::Input }).collect();
        let slots: Vec<Option<[f32; 2]>> = slots.into_iter().map(|s| s.filter(|p| p[0] >= 0.0)).collect();
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &slots, |i| kinds[i], [8.0, 84.0]);
        let draw = &mut *event.draw;
        let energy = machine::join_data(d[0], d[1]) as f32;
        let max = machine::join_data(d[2], d[3]).max(1) as f32;
        // `GuiVerticalPowerBar` at 164, 15.
        crate::gui::power_bar(draw, [ox + 164.0, oy + 15.0, 6.0, 54.0], energy / max);
        crate::gui::retip(crate::gui::Tip::Energy(energy.max(0.0) as u64, max as u64));
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        match self.0 {
            Kind::Bio => {
                // `GuiFluidBar` 7,15 4×52 and the inner screen 48,23 80×40.
                let r = at(BIO_BAR);
                draw.fill(r, 0xFF_37_37_37);
                let h = ((r[3] - 2.0) * v.tank.fill()).round();
                crate::gui::fill_with(draw, [r[0] + 1.0, r[1] + r[3] - 1.0 - h, r[2] - 2.0, h], v.tank.look(), v.tank.tint);
                let producing = crate::mb_screen::joules(v.production.max(0) as u64);
                let lines = [
                    crate::mb_screen::joules(energy.max(0.0) as u64),
                    tr("gui.mekanismgenerators.bio_generator.bio_fuel", &[&crate::mb_screen::format(v.tank.amount)]),
                    tr("gui.mekanismgenerators.producing.amount", &[&producing]),
                ];
                crate::mb_screen::inner_screen(draw, at([48.0, 23.0, 80.0, 40.0]), &lines, 0.8);
            }
            _ => {
                // `GuiFluidGauge` / `GuiChemicalGauge`, `GaugeType.WIDE` at 55,18.
                v.tank.gauge(draw, at(WIDE_GAUGE), v.tank.tint | 0xFF_00_00_00);
            }
        }
        if self.0 == Kind::Gas {
            // `renderInventoryTextAndOther`: the burn rate right-aligned on the inventory line.
            let rate = tr("gui.mekanismgenerators.gas_burning_generator.burn_rate", &[&crate::gui::kelvin(v.used as f64 / 100.0)]);
            draw.text(&rate, [ox + 170.0 - draw.text_width(&rate), oy + 72.0], crate::gui::TEXT, false);
        }
        crate::gui::energy_tab(draw, at(crate::machine_screen::ENERGY_TAB));
        if self.0 == Kind::Heat {
            crate::gui::heat_tab(draw, [ox, oy]);
        }
        // The title centred, the inventory label at 8, 72, the upgrade window (muffling), the
        // redstone and security tabs.
        crate::machine_screen::draw(host, spec(self.0), draw, event.origin, v.redstone);
    }
}

/// The upgrade input and output slots (`AttributeUpgradeSupport.MUFFLING_ONLY`), shown in the
/// upgrade window.
const UPGRADES: [usize; 2] = [2, 3];
pub(crate) const SLOT_COUNT: usize = 4;

fn spec(kind: Kind) -> crate::machine_screen::Spec {
    crate::machine_screen::Spec::with(kind.id(), 0, UPGRADES, false)
}

/// Only a muffling upgrade goes in the upgrade slot.
struct UpgradeSlot(&'static str);

#[mod_api::horizon_part]
impl mod_api::MenuPart for UpgradeSlot {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, self.0, UPGRADES, event);
    }
}

/// The generator's slots on its screen: fuel on the left, charge on the right (the gas-burning
/// generator's fuel slot takes chemical tank items, `ChemicalInventorySlot.fillOrConvert`).
fn slot_positions(kind: Kind) -> Vec<Option<[f32; 2]>> {
    let mut slots = vec![Some([17.0, 35.0])];
    if kind.slots() > 1 {
        slots.push(Some([143.0, 35.0]));
    }
    // The upgrades live in the upgrade window, so their real slots sit off the screen.
    slots.resize(SLOT_COUNT, Some([-10_000.0, -10_000.0]));
    slots
}

/// Menu data slots: energy (2), max energy (2), fuel fill in thousandths, burning, the redstone
/// control, energy made this tick (2), chemical burnt (hundredths of a mB, 2), the heat
/// generator's temperature, heat passed on and lost (ten-thousandths of a kelvin, 2 each), then
/// the fuel tank.
pub(crate) const DATA: usize = 17 + crate::mb_screen::TANK;
const REDSTONE: usize = 6;
/// `GaugeType.WIDE` (64 × 48 inside its border) at 55,18; the bio-generator's fluid bar.
const WIDE_GAUGE: [f32; 4] = [55.0, 18.0, 66.0, 50.0];
const BIO_BAR: [f32; 4] = [7.0, 15.0, 4.0, 52.0];

/// What a generator's screen shows, read back from its menu data.
struct Shown {
    production: i64,
    used: i64,
    heat: [f64; 3],
    redstone: usize,
    tank: crate::mb_screen::Tank,
}

impl Shown {
    fn read(d: &[i32]) -> Option<Self> {
        if d.len() < DATA {
            return None;
        }
        let j = |i: usize| machine::join_data(d[i], d[i + 1]);
        Some(Shown {
            production: j(7),
            used: j(9),
            heat: [j(11) as f64 / 10_000.0, j(13) as f64 / 10_000.0, j(15) as f64 / 10_000.0],
            redstone: crate::redstone::shown(d[REDSTONE]),
            tank: crate::mb_screen::Tank::read(&d[17..DATA])?,
        })
    }
}

/// A fluid tank as the screen shows it.
fn fluid_shown(tank: &FluidTank) -> crate::mb_screen::Tank {
    match tank.fluid.clone().filter(|_| tank.amount > 0) {
        Some(id) => crate::mb_screen::Tank { kind: 1, amount: u64::from(tank.amount), capacity: u64::from(tank.capacity), tint: crate::chem_machines::fluid_tint(&id), id },
        None => crate::mb_screen::Tank { capacity: u64::from(tank.capacity), ..Default::default() },
    }
}

/// Pushes up to `stored` joules into the energy handlers on `sides`; what went.
fn push_energy(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], stored: i64) -> i64 {
    use mod_api::HostTransaction;
    let mut moved = 0;
    for &side in sides {
        let left = stored - moved;
        if left <= 0 {
            break;
        }
        let Some(cap) = level.capability(host, &mod_api::ENERGY, transfer::offset(pos, side), Some(side.opposite())) else { continue };
        let amount = left.min(i64::from(u32::MAX)) as u32;
        let went: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert(h, tx, amount)));
        moved += i64::from(went.unwrap_or(0));
    }
    moved
}

fn gas_fuel(_: usize, chemical: &str) -> bool {
    GAS_FUELS.iter().any(|f| f.chemical == chemical)
}

pub fn register(r: &mut dyn Registrar) {
    let _ = BIO_FUEL.set(r.item_key("mekanism:bio_fuel"));
    for kind in [Kind::Heat, Kind::Gas, Kind::Bio] {
        let id = kind.id();
        let block = r.block_key(id);
        // Automation reaches the fuel and charge slots, not the upgrade.
        let all: Vec<usize> = (0..kind.slots()).collect();
        r.menu_part(id, UpgradeSlot(id));
        crate::gui::ARMOR_GENERATOR.declare(r, id);
        r.block_container(
            &block,
            ModContainer { slots: SLOT_COUNT, faces: std::array::from_fn(|_| all.clone()), inputs: all.clone(), outputs: vec![], menu: Some(id.to_owned()), ..Default::default() },
        );
        let cap = crate::energy::clamp_i32(kind.capacity());
        // Generators take no energy in; they push it out themselves.
        r.block_energy(&block, ModEnergyBuffer { capacity: cap, max_insert: 0, max_extract: 0, insert_faces: [false; 6], extract_faces: [false; 6], ..Default::default() });
        if matches!(kind, Kind::Bio | Kind::Heat) {
            let mut fluids = ModFluidTanks::default();
            fluids.tanks = vec![if matches!(kind, Kind::Bio) { BIO_TANK } else { LAVA_TANK } as i32];
            fluids.faces = std::array::from_fn(|_| vec![0]);
            fluids.inputs = vec![0];
            r.block_fluids(&block, fluids);
        }
        let name = id.split(':').nth(1).unwrap_or(id);
        let be = r.block_entity_type(&format!("mekanismgenerators:{name}")).blocks(&[id]).build();
        crate::machine_sound::attach(r, &be, id);
        if matches!(kind, Kind::Heat) {
            crate::heat::provide(r, &be, HEAT_SPEC);
        }
        if matches!(kind, Kind::Gas) {
            transfer::provide(r, &be, ChemicalPorts { capacities: vec![GAS_TANK], inputs: vec![0], outputs: vec![], accepts: Box::new(gas_fuel) });
        }
        r.block_entity_part(&be, Generator(kind)).expect("mekanism generator type");
        crate::use_prediction::open_menu(r, block);
        crate::security_tab::secured(&be);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_heat_generator_makes_energy_by_carnot() {
        // 500 K in 300 K air: loses 100 heat, 40% of it as energy, the half carried.
        let (lost, made, carry) = heat_to_energy(500.0, 300.0, 0.5, 1_000);
        assert!((lost - 100.0).abs() < 1e-9);
        assert_eq!(made, 40);
        assert!((carry - 0.5).abs() < 1e-9);
        // A nearly full buffer takes what fits and drops the carry; a full one keeps it.
        assert_eq!(heat_to_energy(500.0, 300.0, 0.5, 10), (100.0, 10, 0.0));
        assert_eq!(heat_to_energy(500.0, 300.0, 0.5, 0), (100.0, 0, 0.5));
        // Capped at 159 a tick, with no carry then; at the air's temperature, nothing.
        assert_eq!(heat_to_energy(10_000.0, 300.0, 0.0, 1_000).1, HEAT_MAX);
        assert_eq!(heat_to_energy(300.0, 300.0, 0.0, 1_000), (0.0, 0, 0.0));
        // Steady with 100 heat a tick from lava: 500 K before the loss (490 after) and 40 FE/t.
        let mut c = crate::heat::Capacitor::at(HEAT_SPEC, 300.0);
        let mut total = 0;
        let mut carry = 0.0;
        for _ in 0..400 {
            c.handle(100.0);
            let (lost, made, rest) = heat_to_energy(c.temperature(), 300.0, carry, i64::MAX);
            c.handle(-lost);
            carry = rest;
            total = made;
        }
        assert!((c.temperature() - 490.0).abs() < 1.0 && (38..=41).contains(&total), "{} {total}", c.temperature());
    }

    #[test]
    fn a_full_tank_burns_ten_mb_of_hydrogen_a_tick() {
        let hydrogen = GAS_FUELS[0];
        assert_eq!(gas_tick(&hydrogen, GAS_TANK, GAS_TANK, i64::MAX), (10, 20));
        // A tenth full: one mB.
        assert_eq!(gas_tick(&hydrogen, 100, GAS_TANK, i64::MAX), (1, 2));
        // Room for 5 FE: 3 mB (rounded up) for 5 FE.
        assert_eq!(gas_tick(&hydrogen, GAS_TANK, GAS_TANK, 5), (3, 5));
        assert_eq!(gas_tick(&hydrogen, GAS_TANK, GAS_TANK, 0), (0, 0));
    }

    #[test]
    fn furnace_fuel_turns_into_lava_by_burn_time() {
        // A lava bucket is a bucket; coal (1,600 ticks) is 80 mB.
        assert_eq!(lava_for(20_000), 1_000);
        assert_eq!(lava_for(1_600), 80);
    }

    #[test]
    fn generator_buffers_follow_the_source() {
        assert_eq!(Kind::Heat.capacity(), 240);
        assert_eq!(Kind::Gas.capacity(), 2_000);
        assert_eq!(Kind::Bio.capacity(), 600);
    }
}
