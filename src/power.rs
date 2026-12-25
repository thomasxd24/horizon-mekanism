//! Moving energy: universal cables, energy cubes and the simple generators (heat, solar,
//! advanced solar, wind).
//!
//! Every holder keeps its joules in its block entity's `energy` field, the buffer Horizon's
//! `ENERGY` capability reads and fills, so Mekanism's blocks and other mods' meet through it.
//! Cables join networks that share one buffer, as Mekanism's (`networks.rs`).

use crate::config::{CREATIVE, TIERS};
use crate::energy;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, Compound, Direction, Host, HostTransaction, LevelRef, LevelSide,
    ModEnergyBuffer, Registrar, ServerHost, Tag, ENERGY_LONG,
};
use std::sync::OnceLock;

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

/// How much each receiver may take of `budget`, given each one's room: evenly, and what a full
/// one can't take goes to the others.
pub fn plan_push(budget: i64, rooms: &[i64]) -> Vec<i64> {
    let limits: Vec<i64> = rooms.iter().map(|r| (*r).max(0)).collect();
    let mut out = vec![0; rooms.len()];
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
    let mut targets = Vec::new();
    for &side in sides {
        let at = offset(pos, side);
        // The 64-bit key: a 32-bit block answers it too (at most `u32::MAX` a call), and an
        // induction port takes more.
        let Some(cap) = level.capability(host, &ENERGY_LONG, at, Some(side.opposite())) else { continue };
        let room = cap.capacity(host).saturating_sub(cap.amount(host)).min(i64::MAX as u64) as i64;
        targets.push((cap, room));
    }
    if targets.is_empty() {
        return 0;
    }
    let plan = plan_push(budget, &targets.iter().map(|t| t.1).collect::<Vec<_>>());
    let mut moved = 0;
    for ((cap, _), amount) in targets.iter().zip(plan) {
        if amount <= 0 {
            continue;
        }
        let inserted: Result<u64, ()> = host.transaction(|h, tx| Ok(cap.insert(h, tx, amount as u64)));
        moved += inserted.unwrap_or(0).min(amount as u64) as i64;
    }
    moved
}

fn level_of(host: &dyn Host) -> Option<LevelRef> {
    host.level(host.dimension())
}

/// A block entity part that holds energy and pushes it on.
struct Holder {
    kind: HolderKind,
    /// A generator's buffer; what a cable or a cube holds is its tier's, [`Holder::capacity`].
    buffer: i64,
}

impl Holder {
    /// What it holds as the settings have it now.
    fn capacity(&self) -> i64 {
        match self.kind {
            HolderKind::Cable(tier) => energy::cable_buffer(tier),
            HolderKind::Cube(tier) => energy::cube_buffer(tier),
            HolderKind::Solar { .. } | HolderKind::Wind => self.buffer,
        }
    }
}

/// Cables and cubes by tier.
#[derive(Clone, Copy)]
enum HolderKind {
    Cable(usize),
    Cube(usize),
    Solar { max: i64 },
    Wind,
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for Holder {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Holder {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        set_energy(&mut nbt, if matches!(self.kind, HolderKind::Cube(CREATIVE)) { self.capacity() } else { 0 });
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let tag = match self.kind {
            HolderKind::Cable(_) => Some(crate::transmitter_model::cable_update_tag(&event.entity.nbt)),
            HolderKind::Cube(tier) => Some(crate::visuals::cube_update_tag(&event.entity.nbt, self.capacity(), tier == CREATIVE)),
            HolderKind::Wind => Some(crate::looks::wind_update_tag(&event.entity.nbt)),
            _ => None,
        };
        crate::security_tab::with_security(&event.entity.nbt, tag)
    }

    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        match self.kind {
            HolderKind::Cable(_) => crate::transmitter_model::submit_cable(host, event),
            HolderKind::Cube(tier) => crate::visuals::cube_submit(host, event, tier == CREATIVE),
            HolderKind::Wind => crate::looks::wind_submit(host, event),
            _ => {}
        }
    }

    /// The wind generator's blades reach 2.5 blocks round their hub, 4.5 blocks up
    /// (`RenderWindGenerator.getRenderBoundingBox`).
    fn block_entity_render_bounding_box(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntityRenderBoundingBoxEvent<'_>) {
        if let HolderKind::Wind = self.kind {
            *event.bounds = [-2.0, -1.0, -2.0, 3.0, 7.0, 3.0];
        }
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = level_of(host) else { return };
        let pos = event.pos;
        if let HolderKind::Cube(tier) = self.kind {
            cube_tick(host, level, event, self.capacity(), energy::energy_cube(tier).output, tier == CREATIVE);
            return;
        }
        if let HolderKind::Cable(_) = self.kind {
            cable_tick(host, level, event, self.capacity());
            return;
        }
        let before = energy_of(&event.entity.nbt);
        let mut stored = before;
        // The muffling upgrade (`AttributeUpgradeSupport.MUFFLING_ONLY`).
        let mut upgrading = false;
        if let Some(id) = level.block(&*host, pos).map(|b| b.id(&*host)) {
            let was = (*event.entity).clone();
            let mut fields = was.clone();
            fields.items.resize(fields.items.len().max(GEN_SLOTS.len()), None);
            crate::upgrade_install::tick(&*host, &id, &mut fields.items, GEN_UPGRADES, &mut fields.nbt);
            crate::upgrade_install::send(host, pos, &mut fields.nbt);
            if fields != was {
                *event.entity = fields;
                upgrading = true;
            }
        }
        // Generators' `canFunction` (`TileEntityGenerator`, `TileEntitySolarGenerator`,
        // `TileEntityWindGenerator`): held by redstone, they make and give out nothing.
        let was = crate::redstone::powered(&event.entity.nbt);
        let can = crate::redstone::check(&*host, level, pos, &mut event.entity.nbt);
        let mut touched = upgrading || crate::redstone::powered(&event.entity.nbt) != was;
        if !can {
            show_active(host, level, pos, false);
            touched |= generator_screen(host, level, pos, event, stored, self.buffer, 0, 0);
            if !touched {
                *event.reply = mod_api::BlockEntityTickReply::Unchanged;
            }
            return;
        }
        let (sides, rate, production, flags): (Vec<Direction>, i64, i64, i32) = match self.kind {
            HolderKind::Cable(_) | HolderKind::Cube(_) => return,
            HolderKind::Solar { max } => {
                // The advanced panel sits on a pole: its 3×3 panel is two blocks up, so the
                // sky is checked above the panel, not above the pole's bounding block.
                let sky_at = if max > 2 { 3 } else { 1 };
                // `SolarCheck`'s peak multipliers, worked out once per panel (Mekanism: when
                // the block entity loads).
                let checks = solar_checks(pos, sky_at, max > 2);
                let peaks = match event.entity.nbt.get(&"solar_peaks".into()) {
                    Some(Tag::IntArray(v)) if v.len() == checks.len() => v.iter().map(|b| f32::from_bits(*b as u32)).collect(),
                    _ => {
                        let peaks: Vec<f32> = checks.iter().map(|p| solar_peak(host, level, *p)).collect();
                        event.entity.nbt.insert("solar_peaks".into(), Tag::IntArray(peaks.iter().map(|p| p.to_bits() as i32).collect()));
                        event.entity.nbt.remove(&"solar_milli".into());
                        touched = true;
                        peaks
                    }
                };
                let made = solar_production(host, level, &checks, &peaks, max);
                // `setActive(lastProductionAmount > 0)`.
                show_active(host, level, pos, made > 0);
                stored += made;
                let flags = i32::from(sees_sky(host, level, &checks));
                let mut out = vec![Direction::Down];
                if max > 2 {
                    out.extend(front_of(host, level, pos));
                }
                (out, self.buffer, made, flags)
            }
            HolderKind::Wind => {
                // `TileEntityWindGenerator`: the multiplier is worked out again once a second.
                let due = level.game_time(host).is_none_or(|t| t % 20 == 0);
                let saved = match event.entity.nbt.get(&"wind".into()) {
                    Some(Tag::Double(v)) => Some(f64::from_bits(*v)),
                    _ => None,
                };
                let multiplier = match saved {
                    Some(m) if !due => m,
                    _ => {
                        let m = wind_multiplier(host, level, pos);
                        if saved != Some(m) {
                            event.entity.nbt.insert("wind".into(), Tag::Double(m.to_bits()));
                            touched = true;
                        }
                        // The blades' speed clients see (`getActive`, `getHeightSpeedRatio`).
                        let spin = match level.dimension_type(host) {
                            Some(d) if m > 0.0 => blade_speed(pos[1], d.min_y, d.height),
                            _ => 0.0,
                        };
                        let before = event.entity.nbt.get(&"spin".into()).cloned();
                        let now = Tag::Float(spin.to_bits());
                        if before.as_ref() != Some(&now) {
                            event.entity.nbt.insert("spin".into(), now);
                            touched = true;
                            if before.is_some() || spin > 0.0 {
                                host.block_entity_sync(pos);
                            }
                        }
                        m
                    }
                };
                // `setActive(canFunction() && currentMultiplier != 0)`.
                show_active(host, level, pos, multiplier != 0.0);
                // `getCurrentGeneration`: the minimum (1) times the multiplier, cut to a whole unit.
                let production = (WIND_MIN as f64 * multiplier) as i64;
                stored += production;
                let mut out = vec![Direction::Down];
                out.extend(front_of(host, level, pos));
                (out, self.buffer, production, i32::from(multiplier != 0.0))
            }
        };
        stored = stored.min(self.buffer);
        // `EnergyInventorySlot.drainContainer`: the slot's item is charged from the generator.
        if let Some(stack) = event.entity.items.first().cloned().flatten() {
            let (went, charged) = crate::energy_items::charge(&*host, &stack, stored);
            if went > 0 {
                event.entity.items[0] = Some(charged);
                stored -= went;
                touched = true;
            }
        }
        let moved = push(host, level, pos, &sides, stored, rate);
        stored -= moved;
        touched |= generator_screen(host, level, pos, event, stored, self.buffer, production, flags);
        if stored == before && !touched {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            set_energy(&mut event.entity.nbt, stored);
        }
    }

    /// The energy cube's screen: its side configuration. A solar or wind generator's: the
    /// upgrade window's uninstall.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        if matches!(self.kind, HolderKind::Solar { .. } | HolderKind::Wind) {
            let mut fields = (*event.entity).clone();
            if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, GEN_UPGRADES, event.context) {
                *event.entity = fields;
                return;
            }
        }
        let Some(sides) = CUBE_SIDES.get() else { return };
        let mut fields = (*event.entity).clone();
        if crate::sides::press(&mut fields.nbt, sides, event.context.id) {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        if matches!(self.kind, HolderKind::Solar { .. } | HolderKind::Wind) {
            return Some(mod_api::Screen {
                width: 176.0,
                height: 166.0,
                slots: crate::machine::screen_slots(GEN_SLOTS.to_vec()),
                inventory_x: 8.0,
                inventory_y: 84.0,
                own_background: true,
                own_labels: true,
                ..Default::default()
            });
        }
        matches!(self.kind, HolderKind::Cube(_)).then(|| {
            mod_api::Screen {
                width: 176.0,
                height: 166.0,
                slots: crate::machine::screen_slots(CUBE_SLOTS.to_vec()),
                inventory_x: 8.0,
                inventory_y: 84.0,
                own_background: true,
                own_labels: true,
                ..Default::default()
            }
        })
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if matches!(self.kind, HolderKind::Solar { .. } | HolderKind::Wind) {
            return crate::machine_screen::click(&gen_spec(event.block), event.at, event.right);
        }
        crate::side_screen::screen_click(host, event, CUBE_SIDE_DATA, 176.0).or_else(|| crate::redstone::click(176.0, event.at, event.right))
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if matches!(self.kind, HolderKind::Solar { .. } | HolderKind::Wind) {
            generator_tooltip(host, event, matches!(self.kind, HolderKind::Wind));
            return;
        }
        crate::side_screen::screen_tooltip(host, event, CUBE_SIDE_DATA, 176.0);
        let d = event.data;
        if d.len() < CUBE_DATA {
            return;
        }
        event.lines.extend(crate::redstone::tooltip(host, 176.0, event.at, crate::sides::shown_redstone(&d[CUBE_SIDE_DATA..])));
        if crate::mb_screen::inside(event.at, CUBE_GAUGE) {
            let (energy, cap) = (crate::mb_screen::join64(&d[0..4]), crate::mb_screen::join64(&d[4..8]));
            event.lines.push(format!("{} / {}", crate::mb_screen::joules(energy), crate::mb_screen::joules(cap)));
        }
        if crate::mb_screen::inside(event.at, crate::machine_screen::ENERGY_TAB) {
            // `GuiEnergyCube`'s energy tab: the input rate and the tier's output.
            let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
            event.lines.push(tr("matrix.mekanism.input_rate", &[&crate::mb_screen::joules(crate::mb_screen::join64(&d[12..16]))]));
            event.lines.push(tr("gui.mekanism.max_output", &[&crate::mb_screen::joules(crate::mb_screen::join64(&d[8..12]))]));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        if matches!(self.kind, HolderKind::Solar { .. } | HolderKind::Wind) {
            crate::gui::ARMOR_GENERATOR.draw(&mut *event.draw, event.origin);
            generator_draw(host, event, matches!(self.kind, HolderKind::Wind));
            return;
        }
        if matches!(self.kind, HolderKind::Cube { .. }) {
            crate::gui::ARMOR_CUBE.draw(&mut *event.draw, event.origin);
        }
        let d = event.data;
        if d.len() < CUBE_DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let kinds = [crate::gui::SlotKind::PowerBare, crate::gui::SlotKind::PowerBare];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &CUBE_SLOTS, |i| kinds[i], [8.0, 84.0]);
        let draw = &mut *event.draw;
        let (energy, cap) = (crate::mb_screen::join64(&d[0..4]), crate::mb_screen::join64(&d[4..8]));
        let fill = if cap == 0 { 0.0 } else { (energy as f64 / cap as f64) as f32 };
        let g = CUBE_GAUGE;
        crate::gui::gauge_of(draw, [ox + g[0], oy + g[1], g[2], g[3]], fill, 0xFF_3C_FE_9A, crate::gui::Fill::Energy);
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        // `GuiEnergyCube.drawForegroundText`: the title and the inventory label.
        let title = tr(&format!("block.{}", event.block.replacen(':', ".", 1)), &[]);
        crate::gui::title(draw, event.origin, &title, [0.0, 176.0], 6.0);
        crate::gui::inventory_label(draw, event.origin, &tr("container.inventory", &[]), [8.0, 72.0]);
        // `SlotOverlay.MINUS` (gives the cube energy) and `PLUS` (charged) over the slots.
        for (at, overlay) in CUBE_SLOTS.iter().flatten().zip(["mekanism:slot/overlay/minus", "mekanism:slot/overlay/plus"]) {
            crate::gui::whole(draw, overlay, [ox + at[0] - 1.0, oy + at[1] - 1.0, 18.0, 18.0], None);
        }
        crate::gui::energy_tab(draw, [ox + crate::machine_screen::ENERGY_TAB[0], oy + crate::machine_screen::ENERGY_TAB[1], 26.0, 26.0]);
        // Mekanism draws no energy text under the gauge: the gauge and the energy tab tell it.
        crate::redstone::draw_tab(draw, event.origin, 176.0, crate::sides::shown_redstone(&d[CUBE_SIDE_DATA..]));
        // `GuiMekanismTile.addSecurityTab`: the security tab at y 34 on the right edge.
        crate::security_tab::machine_screen();
        crate::side_screen::screen_draw(host, event, CUBE_SIDE_DATA, 176.0);
    }
}

/// One tick of a universal cable: its share of its network's buffer (`networks.rs`), and the
/// glow clients see (`RenderUniversalCable`), synced only when its level changes.
fn cable_tick(host: &mut dyn ServerHost, level: LevelRef, event: &mut BlockEntityTickEvent<'_>, capacity: i64) {
    let pos = event.pos;
    let before = energy_of(&event.entity.nbt);
    let o = crate::networks::tick(host, level, pos, crate::networks::Medium::Energy, &event.entity.nbt, capacity.max(0) as u64);
    let stored = o.amount.min(i64::MAX as u64) as i64;
    let glow_before = match event.entity.nbt.get(&"glow".into()) {
        Some(Tag::Long(v)) => *v,
        _ => 0,
    };
    // Every member holds the same share of its capacity, so its own fill is the network's.
    let glow = crate::transmitter_model::cable_glow(glow_before, stored, capacity, o.moved);
    if glow != glow_before {
        let seen = crate::transmitter_model::cable_update_tag(&event.entity.nbt);
        event.entity.nbt.insert("glow".into(), Tag::Long(glow));
        set_energy(&mut event.entity.nbt, stored);
        let now = crate::transmitter_model::cable_update_tag(&event.entity.nbt);
        crate::transmitter_model::sync_if_changed(host, pos, &seen, &now);
    } else if stored != before {
        set_energy(&mut event.entity.nbt, stored);
    } else {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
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
/// Menu data: energy (4), capacity (4), output rate (4), received last tick (4), then the side
/// configuration.
const CUBE_SIDE_DATA: usize = 16;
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
    // Over a lowered capacity it keeps what it has and takes no more (`BasicEnergyContainer`).
    let mut stored = if creative { capacity } else { energy_of(&fields.nbt) };
    // `getInputRate` (`LastEnergyTracker`): what reached it from outside since its last tick.
    let last_end = match fields.nbt.get(&"last_end".into()) {
        Some(Tag::Long(v)) => *v,
        _ => stored,
    };
    let received = if creative { 0 } else { (stored - last_end).max(0) };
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
    // `setCanEject(_ -> canFunction())`: held by redstone, the cube gives nothing out.
    let sides = if crate::redstone::check(&*host, level, pos, &mut fields.nbt) { crate::sides::cube_out_sides(&fields.nbt, facing) } else { Vec::new() };
    let moved = push(host, level, pos, &sides, stored, output);
    if !creative {
        stored -= moved;
    }
    // `TileEntityEnergyCube.getRedstoneLevel`.
    crate::comparator::report(host, level, pos, crate::comparator::from_contents(stored.max(0) as u128, capacity.max(0) as u128));
    set_energy(&mut fields.nbt, stored);
    if !creative && fields.nbt.get(&"last_end".into()) != Some(&Tag::Long(stored)) {
        fields.nbt.insert("last_end".into(), Tag::Long(stored));
    }
    if crate::mb_screen::viewed(host.dimension(), pos) {
        let mut d = Vec::with_capacity(CUBE_DATA);
        d.extend(crate::mb_screen::split64(stored.max(0) as u64));
        d.extend(crate::mb_screen::split64(capacity.max(0) as u64));
        d.extend(crate::mb_screen::split64(output.max(0) as u64));
        d.extend(crate::mb_screen::split64(received as u64));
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
            cube_slot::CHARGE => event.may_place &= crate::energy_items::takes(event.stack),
            cube_slot::DISCHARGE => event.may_place &= crate::machines::charges(host, event.stack),
            _ => {}
        }
    }
}

/// The solar and wind generators' one slot, charging an item (`EnergyInventorySlot.drain` at
/// 143, 35).
/// Then the upgrade slot (`MUFFLING_ONLY`), in the upgrade window: its real slot sits off the
/// screen.
pub(crate) const GEN_SLOTS: [Option<[f32; 2]>; 3] = [Some([143.0, 35.0]), Some([-10_000.0, -10_000.0]), Some([-10_000.0, -10_000.0])];
/// The upgrade input and output slots.
const GEN_UPGRADES: [usize; 2] = [1, 2];

/// The machine frame of a solar or wind generator's screen: title, inventory label, the upgrade
/// window (muffling), redstone and security tabs (the energy tab is its own).
fn gen_spec(block: &str) -> crate::machine_screen::Spec {
    let id = ["mekanismgenerators:solar_generator", "mekanismgenerators:advanced_solar_generator", "mekanismgenerators:wind_generator"]
        .into_iter()
        .find(|b| *b == block)
        .unwrap_or("mekanismgenerators:solar_generator");
    crate::machine_screen::Spec::with(id, 0, GEN_UPGRADES, false)
}
/// Menu data: energy (4), capacity (4), production a tick (4), flags (1: sees the sun or the
/// wind blows), the redstone control.
pub(crate) const GEN_DATA: usize = 14;
const GEN_REDSTONE: usize = 13;
/// `GuiEnergyTab` at -26, 137; `GuiVerticalPowerBar` at 164, 15; `GuiStateTexture` at 18, 35.
const GEN_ENERGY_TAB: [f32; 4] = [-26.0, 137.0, 26.0, 26.0];
const GEN_POWER_BAR: [f32; 4] = [164.0, 15.0, 6.0, 54.0];
const GEN_STATE: [f32; 4] = [18.0, 35.0, 18.0, 18.0];

/// Whether a panel sees the sun (`canSeeSun`): sky light, the sky darkened by less than 4, and
/// open sky over more than half its checks.
fn sees_sky(host: &dyn Host, level: LevelRef, checks: &[[i32; 3]]) -> bool {
    let lit = level.dimension_type(host).is_none_or(|d| d.has_skylight) && level.get_sky_darken(host).is_some_and(|d| d < 4);
    lit && checks.iter().filter(|p| level.can_see_sky(host, **p) == Some(true)).count() * 2 > checks.len()
}

/// Fills a solar or wind generator's menu data while someone looks; whether it changed.
#[allow(clippy::too_many_arguments)]
fn generator_screen(host: &dyn Host, _: LevelRef, pos: [i32; 3], event: &mut BlockEntityTickEvent<'_>, stored: i64, capacity: i64, production: i64, flags: i32) -> bool {
    if !crate::mb_screen::viewed(host.dimension(), pos) {
        return false;
    }
    let mut d = Vec::with_capacity(GEN_DATA);
    d.extend(crate::mb_screen::split64(stored.max(0) as u64));
    d.extend(crate::mb_screen::split64(capacity.max(0) as u64));
    d.extend(crate::mb_screen::split64(production.max(0) as u64));
    d.push(flags);
    d.push(crate::redstone::data(&event.entity.nbt));
    if event.entity.data.len() < GEN_DATA {
        event.entity.data.resize(GEN_DATA, 0);
    }
    if event.entity.data[..GEN_DATA] == d[..] {
        return false;
    }
    event.entity.data[..GEN_DATA].copy_from_slice(&d);
    true
}

fn generator_tooltip(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>, wind: bool) {
    let d = event.data;
    if d.len() < GEN_DATA {
        return;
    }
    let spec = gen_spec(event.block);
    event.lines.extend(crate::machine_screen::tooltip(host, &spec, 0, 0, 0, event.at, crate::redstone::shown(d[GEN_REDSTONE])));
    if crate::machine_screen::window_covers(&spec, event.at) || !event.lines.is_empty() {
        return;
    }
    if crate::mb_screen::inside(event.at, GEN_ENERGY_TAB) {
        let active = !wind || d[12] & 1 != 0;
        let made = if active { crate::mb_screen::join64(&d[8..12]) } else { 0 };
        event.lines.push(crate::mb_screen::tr(host, "gui.mekanismgenerators.producing.amount", &[&crate::mb_screen::joules(made)]));
    }
    crate::gui::screen_tooltip(host, event);
}

/// `GuiSolarGenerator` and `GuiWindGenerator`: an inner screen with the energy and what it makes,
/// the sun or wind state, the power bar, the energy tab and the redstone tab.
fn generator_draw(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>, wind: bool) {
    let d = event.data;
    if d.len() < GEN_DATA {
        return;
    }
    let [ox, oy] = event.origin;
    crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &GEN_SLOTS[..1], |_| crate::gui::SlotKind::Power, [8.0, 84.0]);
    let draw = &mut *event.draw;
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let j = |v: u64| crate::mb_screen::joules(v);
    let (energy, cap, made) = (crate::mb_screen::join64(&d[0..4]), crate::mb_screen::join64(&d[4..8]), crate::mb_screen::join64(&d[8..12]));
    let on = d[12] & 1 != 0;
    let energy_line = tr("generic.mekanism.fraction", &[&j(energy), &j(cap)]);
    let (rect, lines) = if wind {
        let mut lines = vec![energy_line, tr("gui.mekanismgenerators.power", &[&j(made)])];
        if !on {
            // "No wind" is for dimension types tagged `c:no_wind`, which none is by default.
            lines.push(tr("wind_generator.mekanismgenerators.sky_blocked", &[]));
        }
        ([48.0, 21.0, 80.0, 44.0], lines)
    } else {
        ([40.0, 23.0, 96.0, 40.0], vec![energy_line, tr("gui.mekanismgenerators.producing.amount", &[&j(made)])])
    };
    crate::mb_screen::inner_screen(draw, at(rect), &lines, 0.8);
    let state = match (wind, on) {
        (true, true) => "mekanismgenerators:state/wind_on",
        (true, false) => "mekanismgenerators:state/wind_off",
        (false, true) => "mekanismgenerators:state/sees_sun",
        (false, false) => "mekanismgenerators:state/no_sun",
    };
    // `GuiStateTexture`: its holder, 16 wide, and the 12 wide state in it.
    let [sx, sy, ..] = at(GEN_STATE);
    crate::gui::whole(draw, "mekanismgenerators:state/holder", [sx, sy, 16.0, 16.0], None);
    crate::gui::whole(draw, state, [sx + 2.0, sy + 2.0, 12.0, 12.0], None);
    let fill = if cap == 0 { 0.0 } else { (energy as f64 / cap as f64) as f32 };
    crate::gui::power_bar(draw, at(GEN_POWER_BAR), fill);
    crate::gui::retip(crate::gui::Tip::Energy(energy, cap));
    crate::gui::energy_tab(draw, at(GEN_ENERGY_TAB));
    crate::machine_screen::draw(host, gen_spec(event.block), draw, event.origin, crate::redstone::shown(d[GEN_REDSTONE]));
}

/// The solar and wind generators' slot takes only items that hold energy, their upgrade slot
/// only a muffling upgrade.
struct GeneratorSlot(String);

#[mod_api::horizon_part]
impl mod_api::MenuPart for GeneratorSlot {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main && event.slot == 0 {
            event.may_place &= crate::energy_items::takes(event.stack);
        }
        crate::upgrade_install::slot_rule(host, &self.0, GEN_UPGRADES, event);
    }
}

/// A generator's front (its `facing`), if it has one. Solar generators give energy out of their
/// bottom (`TileEntitySolarGenerator.ENERGY_SIDES`), the advanced solar and wind generators out
/// of their front and bottom.
fn front_of(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Direction> {
    level.block_property(host, pos, "facing").and_then(|f| direction(&f))
}

/// Whether an advanced solar generator at `pos` sees the sun (`canSeeSun`, as the evaporation
/// tower asks it): sky light in the dimension, the sky darkened by less than 4 (so light rain
/// still counts, a thunderstorm does not), and open sky over more than 4 of its 9 checks.
pub(crate) fn sees_sun(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    let lit = level.dimension_type(host).is_none_or(|d| d.has_skylight) && level.get_sky_darken(host).is_some_and(|d| d < 4);
    lit && solar_checks(pos, 3, true).iter().filter(|p| level.can_see_sky(host, **p) == Some(true)).count() > 4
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

/// Where a panel checks the sky: above a basic panel; for the advanced one the middle of its
/// 3×3 panel and the eight around it (`TileEntityAdvancedSolarGenerator.recheckSettings`).
fn solar_checks(pos: [i32; 3], sky_at: i32, advanced: bool) -> Vec<[i32; 3]> {
    let top = [pos[0], pos[1] + sky_at, pos[2]];
    if !advanced {
        return vec![top];
    }
    let mut out = vec![top];
    for dx in -1..=1 {
        for dz in -1..=1 {
            if (dx, dz) != (0, 0) {
                out.push([top[0] + dx, top[1], top[2] + dz]);
            }
        }
    }
    out
}

/// `WorldUtils.calculateSolarProduction`: 1, plus 0.3 × (0.8 − the biome's temperature), less
/// 0.3 × its downfall where it can rain; never below 0.
fn solar_peak(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> f32 {
    let Some(p) = level.biome_at(host, pos).and_then(|b| level.biome_properties(host, &b)) else { return 1.0 };
    let sea = level.sea_level(host).unwrap_or(63);
    peak_for(p.temperature, p.downfall, p.has_precipitation, pos[1], sea)
}

/// [`solar_peak`] from a biome's numbers. The temperature falls above the snow line as
/// `Biome.getHeightAdjustedTemperature` has it, without its noise.
pub fn peak_for(temperature: f32, downfall: f32, rains: bool, y: i32, sea_level: i32) -> f32 {
    let snow_line = sea_level + 17;
    let t = if y > snow_line { temperature - (y - snow_line) as f32 * 0.05 / 40.0 } else { temperature };
    let temp_eff = 0.3 * (0.8 - t);
    let humidity_eff = if rains { -0.3 * downfall } else { 0.0 };
    (1.0 + temp_eff + humidity_eff).max(0.0)
}

/// What a panel makes this tick (`TileEntitySolarGenerator.getProduction`): its most times the
/// sky's light factor (`LightLevelUtils.getSunBrightness`, lower in rain and at dusk) times the
/// mean of its checks' peaks (0 for a check that can't see the sun), cut to a whole unit. A
/// panel makes nothing unless it sees the sun (`canSeeSun`: sky light in the dimension, the sky
/// darkened by less than 4, open sky; for the advanced one at more than 4 of its 9 checks).
/// Sets the generator's `active` state (`TileEntityMekanism.setActive`), which clients light,
/// sound and animate from.
fn show_active(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], on: bool) {
    crate::active::show(host, level, pos, on);
}

fn solar_production(host: &dyn Host, level: LevelRef, checks: &[[i32; 3]], peaks: &[f32], max: i64) -> i64 {
    let lit = level.dimension_type(host).is_none_or(|d| d.has_skylight) && level.get_sky_darken(host).is_some_and(|d| d < 4);
    if !lit {
        return 0;
    }
    let sees: Vec<bool> = checks.iter().map(|p| level.can_see_sky(host, *p) == Some(true)).collect();
    let seen = sees.iter().filter(|s| **s).count();
    if seen * 2 <= checks.len() {
        return 0;
    }
    let multiplier: f32 = sees.iter().zip(peaks).map(|(s, p)| if *s { *p } else { 0.0 }).sum::<f32>() / checks.len() as f32;
    let first = checks[0];
    let brightness = level
        .environment_float(host, "visual/sky_light_factor", [f64::from(first[0]) + 0.5, f64::from(first[1]) + 0.5, f64::from(first[2]) + 0.5])
        .unwrap_or(0.0)
        .max(0.0);
    (max as f32 * (brightness * multiplier)) as i64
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

/// `generators.windGenerationMin`, `Max`, `MinY` (the most is the level's top).
const WIND_MIN: i64 = 1;
const WIND_MAX: i64 = 5;
const WIND_MIN_Y: i32 = 24;

/// `TileEntityWindGenerator.getMultiplier` at height `top` (the generator's top block, y + 4)
/// in a level whose lowest block is `min_y`, `height` tall with `logical_height`: from 1 at
/// y 24 up to 5 at the top of the logical world, as a multiple of the minimum.
pub fn wind_at(top: i32, min_y: i32, height: i32, logical_height: i32) -> f64 {
    let max_level = (min_y + height).min(min_y + logical_height) - 1;
    let low = WIND_MIN_Y.max(min_y);
    let high = max_level;
    if high <= low {
        return 1.0;
    }
    let y = top.clamp(low, high);
    let slope = (WIND_MAX - WIND_MIN) as f64 / f64::from(high - low);
    (WIND_MIN as f64 + slope * f64::from(y - low)) / WIND_MIN as f64
}

/// `TileEntityWindGenerator.SPEED`: the blades' degrees a tick at the top of the world.
const BLADE_SPEED: f32 = 32.0;

/// `getHeightSpeedRatio`: the blades' degrees a tick of a generator at `y` (its top is y + 4) in
/// a level whose lowest block is `min_y` and that is `height` tall.
pub fn blade_speed(y: i32, min_y: i32, height: i32) -> f32 {
    BLADE_SPEED * (y + 4 - min_y) as f32 / height.max(1) as f32
}

/// The wind multiplier for a generator at `pos`: 0 unless its top is dry and under open sky.
fn wind_multiplier(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> f64 {
    let top = [pos[0], pos[1] + 4, pos[2]];
    if level.fluid_state(host, top).is_some_and(|f| !f.is_empty()) {
        return 0.0;
    }
    // Adapted: the sky is checked one block above the top bounding block (Mekanism: at it), as
    // the port always has.
    if level.can_see_sky(host, [top[0], top[1] + 1, top[2]]) != Some(true) {
        return 0.0;
    }
    let Some(d) = level.dimension_type(host) else { return 0.0 };
    wind_at(top[1], d.min_y, d.height, d.logical_height)
}

/// The generators here and what they hold (`GeneratorsStorageConfig`): the solar ones, and the
/// wind generator's 5 a tick for a second.
pub const GENERATOR_ENERGY: [(&str, i64); 3] =
    [("mekanismgenerators:solar_generator", 40), ("mekanismgenerators:advanced_solar_generator", 240), ("mekanismgenerators:wind_generator", 100)];

pub fn register(r: &mut dyn Registrar) {
    let _ = LAVA.set(r.block_key("minecraft:lava"));
    let mut holders: Vec<(String, &'static str, HolderKind, i64)> = Vec::new();
    // The game's buffer is declared once, so cables and cubes declare the most it can be; what
    // reaches it is held to the tier's capacity (`networks::provide_sided`,
    // `sides::provide_cube_energy`).
    let most = i64::from(i32::MAX);
    for (tier, name) in TIERS.into_iter().enumerate().take(CREATIVE) {
        let id = format!("mekanism:{name}_universal_cable");
        crate::networks::add_member(crate::networks::Medium::Energy, r.block_key(&id), tier);
        holders.push((id, "universal_cable", HolderKind::Cable(tier), most));
    }
    for (tier, name) in TIERS.into_iter().enumerate() {
        holders.push((format!("mekanism:{name}_energy_cube"), "energy_cube", HolderKind::Cube(tier), most));
    }
    for ((id, most), kind) in GENERATOR_ENERGY.into_iter().zip([HolderKind::Solar { max: 2 }, HolderKind::Solar { max: 12 }, HolderKind::Wind]) {
        holders.push((id.to_owned(), id.trim_start_matches("mekanismgenerators:"), kind, most));
    }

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
        let be = r.block_entity_type(&crate::mek_id(&type_id)).blocks(&[id.as_str()]).build();
        if let HolderKind::Cable(tier) = kind {
            crate::networks::provide_sided(r, crate::networks::Medium::Energy, &be, tier);
        }
        if let HolderKind::Cube(tier) = kind {
            crate::sides::provide_cube_energy(r, block, &be, tier);
            if tier == CREATIVE {
                crate::sides::provide_creative_cube_long(r, &be);
            }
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
            crate::security_tab::secured(&be);
            r.menu_part(&id, CubeSlots);
            crate::gui::ARMOR_CUBE.declare(r, &id);
        }
        if matches!(kind, HolderKind::Solar { .. } | HolderKind::Wind) {
            r.block_container(
                &block,
                mod_api::ModContainer { slots: GEN_SLOTS.len(), faces: std::array::from_fn(|_| vec![0]), inputs: vec![0], outputs: vec![0], menu: Some(id.clone()), ..Default::default() },
            );
            crate::use_prediction::open_menu(r, block);
            crate::security_tab::secured(&be);
            r.menu_part(&id, GeneratorSlot(id.clone()));
            crate::gui::ARMOR_GENERATOR.declare(r, &id);
        }
        r.block_entity_part(&be, Holder { kind, buffer: capacity }).expect("mekanism energy type");
        crate::machine_sound::attach(r, &be, &id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The advanced tiers only: other tests read the others' defaults.
    #[test]
    fn a_changed_setting_changes_what_a_cube_or_cable_holds() {
        use crate::config::tiers;
        let cube = Holder { kind: HolderKind::Cube(1), buffer: 0 };
        let setting = &tiers::ENERGY_CUBE_CAPACITY[1].0;
        setting.read(Some("50"));
        let small = cube.capacity();
        setting.read(Some("9223372036854775807"));
        let large = cube.capacity();
        setting.read(None);
        assert_eq!((small, large, cube.capacity()), (50, i64::from(i32::MAX), 10_000));
    }

    #[test]
    fn pushes_fill_what_has_room() {
        // A machine takes what fits; the rest goes to the other.
        assert_eq!(plan_push(100, &[10, 1000]), vec![10, 90]);
        // Nothing more than the budget.
        assert_eq!(plan_push(30, &[1000, 1000]).iter().sum::<i64>(), 30);
    }

    #[test]
    fn the_sun_rises_and_sets() {
        assert!((sun_brightness(6_000) - 1.0).abs() < 1e-9);
        assert_eq!(sun_brightness(18_000), 0.0);
        assert!(sun_brightness(1_000) > 0.5);
    }

    #[test]
    fn blades_turn_faster_higher_up() {
        // An overworld generator at y 60: its top at 64 is 128 of 384 blocks up.
        assert!((blade_speed(60, -64, 384) - 32.0 * 128.0 / 384.0).abs() < 1e-5);
        assert!((blade_speed(316, -64, 384) - 32.0).abs() < 1e-5);
    }

    #[test]
    fn wind_grows_with_height() {
        // The overworld: -64, 384 tall; the multiplier runs from y 24 to 319.
        assert_eq!(wind_at(0, -64, 384, 384), 1.0);
        assert_eq!(wind_at(319, -64, 384, 384), 5.0);
        assert_eq!(wind_at(400, -64, 384, 384), 5.0);
        // A generator at y 64 (top 68) makes one unit a tick, as Mekanism's does.
        let m = wind_at(68, -64, 384, 384);
        assert!(m > 1.5 && m < 2.0, "{m}");
        assert_eq!((WIND_MIN as f64 * m) as i64, 1);
    }

    #[test]
    fn solar_peak_follows_temperature_and_rain() {
        // Plains (0.8, downfall 0.4): 0.88; a desert (2.0, no rain): 0.64; snowy (0.0, 0.5): 1.09.
        assert!((peak_for(0.8, 0.4, true, 64, 63) - 0.88).abs() < 1e-5);
        assert!((peak_for(2.0, 0.0, false, 64, 63) - 0.64).abs() < 1e-5);
        assert!((peak_for(0.0, 0.5, true, 64, 63) - 1.09).abs() < 1e-5);
        // Never below 0, and cooler (so better) high up.
        assert_eq!(peak_for(9.0, 1.0, true, 64, 63), 0.0);
        assert!(peak_for(0.8, 0.4, true, 200, 63) > peak_for(0.8, 0.4, true, 64, 63));
    }
}
