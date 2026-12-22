//! Moving energy: universal cables, energy cubes and the simple generators (heat, solar,
//! advanced solar, wind).
//!
//! Every holder keeps its joules in its block entity's `energy` field, the buffer Horizon's
//! `ENERGY` capability reads and fills, so Mekanism's blocks and other mods' meet through it.
//! Mekanism joins cables into networks that share one buffer; here each cable keeps its own and
//! passes energy on each tick (to non-cables freely, to cables down the gradient), which carries
//! power along a line of cables without a network object.

use crate::energy::{self, ENERGY_CUBES};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, Compound, Direction, Host, HostTransaction, LevelRef, LevelSide,
    ModEnergyBuffer, Registrar, ServerHost, Tag, ENERGY,
};
use std::sync::OnceLock;

static CABLES: OnceLock<Vec<BlockKey>> = OnceLock::new();
static LAVA: OnceLock<BlockKey> = OnceLock::new();

pub(crate) fn energy_of(nbt: &Compound) -> i64 {
    match nbt.get(&"energy".into()) {
        Some(Tag::Int(v)) => i64::from(*v),
        Some(Tag::Long(v)) => *v,
        _ => 0,
    }
}

pub(crate) fn set_energy(nbt: &mut Compound, value: i64) {
    nbt.insert("energy".into(), Tag::Int(energy::clamp_i32(value)));
}

fn offset(pos: [i32; 3], side: Direction) -> [i32; 3] {
    let n = side.normal();
    [pos[0] + n[0], pos[1] + n[1], pos[2] + n[2]]
}

fn direction(name: &str) -> Option<Direction> {
    Some(match name {
        "down" => Direction::Down,
        "up" => Direction::Up,
        "north" => Direction::North,
        "south" => Direction::South,
        "west" => Direction::West,
        "east" => Direction::East,
        _ => return None,
    })
}

/// How much each receiver may take: a receiver that is a cable takes only half the difference
/// (so two cables settle instead of passing the same joules back and forth), others what fits.
pub fn plan_push(budget: i64, mine: i64, receivers: &[(bool, i64, i64)]) -> Vec<i64> {
    // (is_cable, amount, room)
    let limits: Vec<i64> = receivers
        .iter()
        .map(|&(cable, amount, room)| if cable { ((mine - amount) / 2).clamp(0, room) } else { room.max(0) })
        .collect();
    let mut out = vec![0; receivers.len()];
    let mut left = budget.max(0);
    // Hand out evenly, then give what a full receiver couldn't take to the others.
    loop {
        let open: Vec<usize> = (0..out.len()).filter(|&i| out[i] < limits[i]).collect();
        if open.is_empty() || left == 0 {
            break;
        }
        let shares = energy::split_evenly(left, open.len());
        let mut gave = 0;
        for (i, share) in open.into_iter().zip(shares) {
            let take = share.min(limits[i] - out[i]);
            out[i] += take;
            gave += take;
        }
        if gave == 0 {
            break;
        }
        left -= gave;
    }
    out
}

/// Pushes up to `max_out` of `stored` into the energy handlers on `sides`; returns what left.
pub(crate) fn push(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], sides: &[Direction], stored: i64, max_out: i64) -> i64 {
    let budget = stored.min(max_out);
    if budget <= 0 {
        return 0;
    }
    let cables = CABLES.get().map(Vec::as_slice).unwrap_or(&[]);
    let mut targets = Vec::new();
    for &side in sides {
        let at = offset(pos, side);
        let Some(cap) = level.capability(host, &ENERGY, at, Some(side.opposite())) else { continue };
        let is_cable = level.block(host, at).is_some_and(|b| cables.contains(&b));
        let amount = i64::from(cap.amount(host));
        let room = i64::from(cap.capacity(host)) - amount;
        targets.push((cap, is_cable, amount, room));
    }
    if targets.is_empty() {
        return 0;
    }
    let plan = plan_push(budget, stored, &targets.iter().map(|t| (t.1, t.2, t.3)).collect::<Vec<_>>());
    let mut moved = 0;
    let mut delivered = 0u64;
    for ((cap, is_cable, ..), amount) in targets.iter().zip(plan) {
        if amount <= 0 {
            continue;
        }
        let amount = amount.min(i64::from(u32::MAX)) as u32;
        let inserted: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert(h, tx, amount)));
        let went = inserted.unwrap_or(0);
        moved += i64::from(went);
        if !is_cable {
            delivered += u64::from(went);
        }
    }
    crate::readers::flowed(&*host, level, pos, delivered);
    moved
}

fn level_of(host: &dyn Host) -> Option<LevelRef> {
    host.level(host.dimension())
}

/// A block entity part that holds energy and pushes it on.
struct Holder {
    kind: HolderKind,
    capacity: i64,
}

#[derive(Clone, Copy)]
enum HolderKind {
    Cable { rate: i64 },
    Cube { output: i64, creative: bool },
    Solar { max: i64 },
    Wind,
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for Holder {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Holder {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        set_energy(&mut nbt, if matches!(self.kind, HolderKind::Cube { creative: true, .. }) { self.capacity } else { 0 });
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        match self.kind {
            HolderKind::Cable { .. } => Some(crate::transmitter_model::cable_update_tag(&event.entity.nbt)),
            HolderKind::Cube { creative, .. } => Some(crate::visuals::cube_update_tag(&event.entity.nbt, self.capacity, creative)),
            _ => None,
        }
    }

    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        match self.kind {
            HolderKind::Cable { .. } => crate::transmitter_model::submit_cable(host, event),
            HolderKind::Cube { creative, .. } => crate::visuals::cube_submit(host, event, creative),
            _ => {}
        }
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = level_of(host) else { return };
        let pos = event.pos;
        if let HolderKind::Cube { output, creative } = self.kind {
            cube_tick(host, level, event, self.capacity, output, creative);
            return;
        }
        let before = energy_of(&event.entity.nbt);
        let mut stored = before;
        let mut touched = false;
        let (sides, rate): (Vec<Direction>, i64) = match self.kind {
            HolderKind::Cable { rate } => (Direction::ALL.to_vec(), rate),
            HolderKind::Cube { .. } => return,
            HolderKind::Solar { max } => {
                // The advanced panel sits on a pole: its 3×3 panel is two blocks up, so the
                // sky is checked above the panel, not above the pole's bounding block.
                let sky_at = if max > 2 { 3 } else { 1 };
                // Mekanism produces fractions of a unit (rain: 20% of 2 a tick); the remainder
                // is kept in thousandths, or a basic panel would make nothing in the rain.
                let left_before = match event.entity.nbt.get(&"solar_milli".into()) {
                    Some(Tag::Int(v)) => i64::from(*v),
                    _ => 0,
                };
                let milli = solar_production(host, level, pos, max, sky_at) + left_before;
                stored += milli / 1000;
                if milli % 1000 != left_before {
                    event.entity.nbt.insert("solar_milli".into(), Tag::Int((milli % 1000) as i32));
                    touched = true;
                }
                (generator_sides(host, level, pos), self.capacity)
            }
            HolderKind::Wind => {
                stored += wind_production(host, level, pos);
                (generator_sides(host, level, pos), self.capacity)
            }
        };
        stored = stored.min(self.capacity);
        let moved = push(host, level, pos, &sides, stored, rate);
        stored -= moved;
        if let HolderKind::Cable { .. } = self.kind {
            // The energy clients see (`RenderUniversalCable`), synced only when its level changes.
            let glow_before = match event.entity.nbt.get(&"glow".into()) {
                Some(Tag::Long(v)) => *v,
                _ => 0,
            };
            let glow = crate::transmitter_model::cable_glow(glow_before, stored, self.capacity, moved > 0);
            if glow != glow_before {
                let seen = crate::transmitter_model::cable_update_tag(&event.entity.nbt);
                event.entity.nbt.insert("glow".into(), Tag::Long(glow));
                set_energy(&mut event.entity.nbt, stored);
                let now = crate::transmitter_model::cable_update_tag(&event.entity.nbt);
                crate::transmitter_model::sync_if_changed(host, pos, &seen, &now);
                return;
            }
        }
        if stored == before && !touched {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            set_energy(&mut event.entity.nbt, stored);
        }
    }

    /// The energy cube's screen: its side configuration.
    fn menu_button(&self, _: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let Some(sides) = CUBE_SIDES.get() else { return };
        let mut fields = (*event.entity).clone();
        if crate::sides::press(&mut fields.nbt, sides, event.context.id) {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        matches!(self.kind, HolderKind::Cube { .. }).then(|| mod_api::Screen {
            width: 176.0,
            height: 166.0,
            slots: crate::machine::screen_slots(CUBE_SLOTS.to_vec()),
            inventory_x: 8.0,
            inventory_y: 84.0,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::side_screen::screen_click(host, event, CUBE_SIDE_DATA, 176.0)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        crate::side_screen::screen_tooltip(host, event, CUBE_SIDE_DATA, 176.0);
        let d = event.data;
        if d.len() < CUBE_DATA {
            return;
        }
        if crate::mb_screen::inside(event.at, CUBE_GAUGE) {
            let (energy, cap) = (crate::mb_screen::join64(&d[0..4]), crate::mb_screen::join64(&d[4..8]));
            event.lines.push(format!("{} / {}", crate::mb_screen::joules(energy), crate::mb_screen::joules(cap)));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < CUBE_DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let kinds = [crate::gui::SlotKind::Power, crate::gui::SlotKind::Power];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &CUBE_SLOTS, |i| kinds[i], [8.0, 84.0]);
        let draw = &mut *event.draw;
        let (energy, cap) = (crate::mb_screen::join64(&d[0..4]), crate::mb_screen::join64(&d[4..8]));
        let fill = if cap == 0 { 0.0 } else { (energy as f64 / cap as f64) as f32 };
        let g = CUBE_GAUGE;
        crate::gui::gauge(draw, [ox + g[0], oy + g[1], g[2], g[3]], fill, 0xFF_3C_FE_9A);
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let title = tr(&format!("block.{}", event.block.replacen(':', ".", 1)), &[]);
        draw.text_scaled(&title, [ox + 8.0, oy + 5.0], 0xFF_40_40_40, false, 0.8);
        // `GuiEnergyCube`'s minus (gives the cube energy) and plus (charged) slot overlays.
        draw.text("-", [ox + 22.0, oy + 26.0], 0xFF_A0_00_00, false);
        draw.text("+", [ox + 148.0, oy + 26.0], 0xFF_00_80_00, false);
        let max = tr("gui.mekanism.max_output", &[&crate::mb_screen::joules(crate::mb_screen::join64(&d[8..12]))]);
        draw.text_scaled(&format!("{} / {}", crate::mb_screen::joules(energy), crate::mb_screen::joules(cap)), [ox + 55.0, oy + 70.0], 0xFF_40_40_40, false, 0.6);
        draw.text_scaled(&max, [ox + 55.0, oy + 76.0], 0xFF_40_40_40, false, 0.6);
        crate::side_screen::screen_draw(host, event, CUBE_SIDE_DATA, 176.0);
    }
}

/// The energy cube's slots (`TileEntityEnergyCube.getInitialInventory`): the discharge slot
/// gives the cube an item's energy, the charge slot charges an item from the cube.
pub mod cube_slot {
    pub const DISCHARGE: usize = 0;
    pub const CHARGE: usize = 1;
    pub const COUNT: usize = 2;
}
const CUBE_SLOTS: [Option<[f32; 2]>; 2] = [Some([17.0, 35.0]), Some([143.0, 35.0])];
/// `GuiEnergyGauge` of `GaugeType.WIDE` at 55, 18.
const CUBE_GAUGE: [f32; 4] = [55.0, 18.0, 66.0, 50.0];
/// Menu data: energy (4), capacity (4), output rate (4), then the side configuration.
const CUBE_SIDE_DATA: usize = 12;
pub(crate) const CUBE_DATA: usize = CUBE_SIDE_DATA + crate::sides::MENU_SLOTS;
static CUBE_SIDES: OnceLock<std::sync::Arc<crate::sides::BlockSides>> = OnceLock::new();

/// One tick of an energy cube (`TileEntityEnergyCube.onUpdateServer`): charge the item in the
/// charge slot, take the discharge slot's item's energy, give energy out of its output faces.
fn cube_tick(host: &mut dyn ServerHost, level: LevelRef, event: &mut BlockEntityTickEvent<'_>, capacity: i64, output: i64, creative: bool) {
    let pos = event.pos;
    let before = (*event.entity).clone();
    let mut fields = before.clone();
    fields.items.resize(fields.items.len().max(cube_slot::COUNT), None);
    fields.data.resize(fields.data.len().max(CUBE_DATA), 0);
    let mut stored = if creative { capacity } else { energy_of(&fields.nbt).min(capacity) };
    if let Some(stack) = fields.items[cube_slot::CHARGE].clone() {
        let (went, charged) = crate::energy_items::charge(&*host, &stack, stored.min(output));
        if went > 0 {
            fields.items[cube_slot::CHARGE] = Some(charged);
            if !creative {
                stored -= went;
            }
        }
    }
    if !creative {
        crate::machines::charge_from_slot(&*host, &mut fields.items, cube_slot::DISCHARGE, &mut stored, capacity);
    }
    let facing = level.block_property(&*host, pos, "facing").and_then(|f| direction(&f)).unwrap_or(Direction::North);
    let sides = crate::sides::cube_out_sides(&fields.nbt, facing);
    let moved = push(host, level, pos, &sides, stored, output);
    if !creative {
        stored -= moved;
    }
    // `TileEntityEnergyCube.getRedstoneLevel`.
    crate::comparator::report(host, level, pos, crate::comparator::from_contents(stored.max(0) as u128, capacity.max(0) as u128));
    set_energy(&mut fields.nbt, stored);
    if crate::mb_screen::viewed(host.dimension(), pos) {
        let mut d = Vec::with_capacity(CUBE_DATA);
        d.extend(crate::mb_screen::split64(stored.max(0) as u64));
        d.extend(crate::mb_screen::split64(capacity.max(0) as u64));
        d.extend(crate::mb_screen::split64(output.max(0) as u64));
        if let Some(s) = CUBE_SIDES.get() {
            d.extend(crate::sides::menu_data(&fields.nbt, s));
        }
        d.resize(CUBE_DATA, 0);
        fields.data[..CUBE_DATA].copy_from_slice(&d);
    }
    if fields == before {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
    } else {
        *event.entity = fields;
    }
}

/// What goes in an energy cube's slots by hand: energy items, or anything the discharge slot
/// turns into energy (redstone).
struct CubeSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for CubeSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container != mod_api::MenuContainer::Main {
            return;
        }
        match event.slot {
            cube_slot::CHARGE => event.may_place &= crate::energy_items::capacity(host, event.stack).is_some(),
            cube_slot::DISCHARGE => event.may_place &= crate::machines::charges(host, event.stack),
            _ => {}
        }
    }
}

/// Generators give energy out of their back (Mekanism's `RelativeSide.BACK` default), or any
/// side when the block has no facing.
fn generator_sides(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Vec<Direction> {
    match level.block_property(host, pos, "facing").and_then(|f| direction(&f)) {
        Some(front) => vec![front.opposite()],
        None => Direction::ALL.to_vec(),
    }
}

/// Whether an advanced solar generator at `pos` sees the sun: open sky above its panel
/// (two blocks up) in the day (`WorldUtils.canSeeSun`, here by the time of day rather
/// than the sky's darkness).
pub(crate) fn sees_sun(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    level.can_see_sky(host, [pos[0], pos[1] + 3, pos[2]]) == Some(true) && level.day_time(host).is_some_and(|t| sun_brightness(t) > 0.0)
}

/// `LightLevelUtils.getSunBrightness`, from the time of day: 1 at noon, 0 at night.
pub fn sun_brightness(day_time: i64) -> f64 {
    // Vanilla's celestial angle with the day starting at 6:00 (time 0).
    let t = (day_time.rem_euclid(24_000) as f64) / 24_000.0 - 0.25;
    let angle = t.rem_euclid(1.0);
    let smooth = 1.0 - ((angle * std::f64::consts::PI).cos() + 1.0) / 2.0;
    let celestial = angle + (smooth - angle) / 3.0;
    let brightness = (celestial * std::f64::consts::TAU).cos() * 2.0 + 0.5;
    brightness.clamp(0.0, 1.0)
}

/// What a panel makes this tick, in thousandths of a unit.
fn solar_production(host: &dyn Host, level: LevelRef, pos: [i32; 3], max: i64, sky_at: i32) -> i64 {
    let above = [pos[0], pos[1] + sky_at, pos[2]];
    if level.can_see_sky(host, above) != Some(true) {
        return 0;
    }
    let mut factor = level.day_time(host).map_or(0.0, sun_brightness);
    if level.is_raining(host) == Some(true) {
        // Mekanism's `SolarCheck` lowers output in rain (to 20% outside dry biomes).
        factor *= 0.2;
    }
    (max as f64 * factor * 1000.0) as i64
}

pub fn heat_production(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> i64 {
    const LAVA_PER_SIDE: i64 = 7;
    const NETHER: i64 = 10;
    let lava = LAVA.get().copied();
    let sides = Direction::ALL
        .iter()
        .filter(|&&side| lava.is_some() && level.block(host, offset(pos, side)) == lava)
        .count() as i64;
    let nether = if host.dimension() == "minecraft:the_nether" { NETHER } else { 0 };
    sides * LAVA_PER_SIDE + nether
}

/// `TileEntityWindGenerator`: more output higher up, between y 24 and the build limit.
pub fn wind_at(y: i32) -> i64 {
    const MIN: f64 = 1.0;
    const MAX: f64 = 5.0;
    const MIN_Y: f64 = 24.0;
    const MAX_Y: f64 = 320.0;
    let f = ((f64::from(y) - MIN_Y) / (MAX_Y - MIN_Y)).clamp(0.0, 1.0);
    (MIN + (MAX - MIN) * f).round() as i64
}

fn wind_production(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> i64 {
    // The wind generator is five blocks tall (bounding blocks up to y+4); it needs open
    // sky above its top.
    let top = [pos[0], pos[1] + 5, pos[2]];
    if level.can_see_sky(host, top) != Some(true) {
        return 0;
    }
    wind_at(pos[1])
}

pub fn register(r: &mut dyn Registrar) {
    let _ = LAVA.set(r.block_key("minecraft:lava"));
    let mut cable_keys = Vec::new();
    let mut holders: Vec<(String, &'static str, HolderKind, i64)> = Vec::new();
    for (tier, rate) in energy::CABLE_CAPACITY {
        let id = format!("mekanism:{tier}_universal_cable");
        cable_keys.push(r.block_key(&id));
        holders.push((id, "universal_cable", HolderKind::Cable { rate }, rate));
    }
    let _ = CABLES.set(cable_keys);
    for cube in ENERGY_CUBES {
        let id = format!("mekanism:{}_energy_cube", cube.name);
        let creative = cube.name == "creative";
        holders.push((id, "energy_cube", HolderKind::Cube { output: cube.output, creative }, cube.capacity));
    }
    holders.push(("mekanismgenerators:solar_generator".into(), "solar_generator", HolderKind::Solar { max: 2 }, 40));
    holders.push(("mekanismgenerators:advanced_solar_generator".into(), "advanced_solar_generator", HolderKind::Solar { max: 12 }, 240));
    holders.push(("mekanismgenerators:wind_generator".into(), "wind_generator", HolderKind::Wind, 200));

    for (id, family, kind, capacity) in holders {
        let block = r.block_key(&id);
        let capacity = capacity.min(i64::from(i32::MAX));
        let cap = energy::clamp_i32(capacity);
        // Cables and cubes take energy on every side (a cube's faces then follow its side
        // configuration, `sides::provide_cube_energy`); generators take none.
        let takes = !matches!(kind, HolderKind::Solar { .. } | HolderKind::Wind);
        r.block_energy(
            &block,
            ModEnergyBuffer {
                capacity: cap,
                max_insert: if takes { cap } else { 0 },
                max_extract: 0,
                insert_faces: [takes; 6],
                extract_faces: [false; 6],
                ..Default::default()
            },
        );
        let name = id.split(':').nth(1).unwrap_or(family);
        let ns = id.split(':').next().unwrap_or("mekanism");
        let type_id = format!("{ns}:{name}");
        let be = r.block_entity_type(&type_id).blocks(&[id.as_str()]).build();
        if matches!(kind, HolderKind::Cube { .. }) {
            crate::sides::provide_cube_energy(r, block, &be);
            r.block_container(
                &block,
                mod_api::ModContainer {
                    slots: cube_slot::COUNT,
                    faces: std::array::from_fn(|_| vec![cube_slot::DISCHARGE, cube_slot::CHARGE]),
                    inputs: vec![cube_slot::DISCHARGE, cube_slot::CHARGE],
                    outputs: vec![cube_slot::DISCHARGE, cube_slot::CHARGE],
                    menu: Some(id.clone()),
                    ..Default::default()
                },
            );
            let layout = crate::sides::ItemSlots { inputs: vec![cube_slot::CHARGE], outputs: vec![cube_slot::DISCHARGE], energy: crate::sides::NO_ENERGY, extra: None, pair: true, ..Default::default() };
            let items = crate::sides::provide(r, block, &be, layout, |_, _| false);
            let _ = CUBE_SIDES.set(std::sync::Arc::new(crate::sides::BlockSides { items: Some(items), ..Default::default() }));
            crate::use_prediction::open_menu(r, block);
            r.menu_part(&id, CubeSlots);
        }
        r.block_entity_part(&be, Holder { kind, capacity }).expect("mekanism energy type");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cables_settle_and_machines_fill() {
        // A cable with 100 next to an empty cable gives half the difference.
        assert_eq!(plan_push(100, 100, &[(true, 0, 1000)]), vec![50]);
        // Never uphill.
        assert_eq!(plan_push(100, 10, &[(true, 50, 1000)]), vec![0]);
        // A machine takes what fits; the rest goes to the other.
        assert_eq!(plan_push(100, 100, &[(false, 0, 10), (false, 0, 1000)]), vec![10, 90]);
        // Nothing more than the budget.
        assert_eq!(plan_push(30, 100, &[(false, 0, 1000), (false, 0, 1000)]).iter().sum::<i64>(), 30);
    }

    #[test]
    fn the_sun_rises_and_sets() {
        assert!((sun_brightness(6_000) - 1.0).abs() < 1e-9);
        assert_eq!(sun_brightness(18_000), 0.0);
        assert!(sun_brightness(1_000) > 0.5);
    }

    #[test]
    fn wind_grows_with_height() {
        assert_eq!(wind_at(0), 1);
        assert_eq!(wind_at(320), 5);
        assert!(wind_at(170) >= 2 && wind_at(170) <= 4);
    }
}
