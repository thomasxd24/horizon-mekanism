//! The dimensional stabilizer (`TileEntityDimensionalStabilizer`): keeps chunks loaded around it,
//! its own always and any of the 24 around it within two chunks picked on its screen, for 15 J a
//! tick per chunk. While it has the energy it is active, forces its chunks (natural spawning
//! on, as Mekanism's `ChunkLoader(tile, true)`) and gives a comparator 15; without, it lets them
//! go. The chunks picked stay with the item (`keep.rs`).
//!
//! On the screen each square toggles a chunk; the centre one turns on the nearest ring with a
//! chunk off (left click) or turns off the farthest ring with a chunk on (right click).

use crate::energy;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, LevelRef, LevelSide, ModContainer, ModEnergyBuffer, Registrar, ServerHost, Tag, TicketController,
    TicketOwner,
};
use std::sync::{Mutex, OnceLock};

pub const ID: &str = "mekanism:dimensional_stabilizer";
/// `UsageConfig.dimensionalStabilizer`: J a tick per chunk.
pub const USAGE: i64 = 15;
pub const RADIUS: i32 = 2;
pub const DIAMETER: usize = 5;
pub const CENTRE: usize = 12;
const ENERGY_SLOT: usize = 0;
/// Menu data: the 25 chunks (x * 5 + z), energy (4), chunk x and z (two halves each).
const DATA: usize = 25 + 4 + 4;
const GRID: [f32; 2] = [63.0, 19.0];
const POWER_BAR: [f32; 4] = [164.0, 15.0, 6.0, 54.0];

static CONTROLLER: OnceLock<TicketController> = OnceLock::new();

/// Which chunks it loads, by `x * 5 + z` with the stabilizer's chunk at 12.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chunks(pub [bool; 25]);

impl Default for Chunks {
    fn default() -> Self {
        let mut c = [false; 25];
        c[CENTRE] = true;
        Chunks(c)
    }
}

impl Chunks {
    pub fn read(nbt: &Compound) -> Self {
        let mut c = Chunks::default();
        if let Some(Tag::ByteArray(b)) = nbt.get(&"chunks".into()) {
            for (i, v) in b.iter().take(25).enumerate() {
                c.0[i] = *v != 0 || i == CENTRE;
            }
        }
        c
    }

    pub fn write(&self, nbt: &mut Compound) {
        nbt.insert("chunks".into(), Tag::ByteArray(self.0.iter().map(|b| u8::from(*b)).collect()));
    }

    pub fn count(&self) -> i64 {
        self.0.iter().filter(|b| **b).count() as i64
    }

    /// `toggleChunkLoadingAt`: never the centre.
    pub fn toggle(&mut self, i: usize) {
        if i < 25 && i != CENTRE {
            self.0[i] = !self.0[i];
        }
    }

    fn ring(radius: i32) -> impl Iterator<Item = usize> {
        (-radius..=radius).flat_map(move |x| (-radius..=radius).filter(move |z| x.abs() == radius || z.abs() == radius).map(move |z| ((x + RADIUS) * 5 + z + RADIUS) as usize))
    }

    /// `hasAtRadius`.
    pub fn has_at(&self, radius: i32, state: bool) -> bool {
        Self::ring(radius).any(|i| self.0[i] == state)
    }

    /// `adjustChunkLoadingRadius`.
    pub fn set_ring(&mut self, radius: i32, load: bool) {
        if (1..=RADIUS).contains(&radius) {
            for i in Self::ring(radius) {
                self.0[i] = load;
            }
        }
    }

    /// The centre button: left turns on the nearest ring with one off, right turns off the
    /// farthest ring with one on.
    pub fn centre_click(&mut self, right: bool) {
        if right {
            if let Some(r) = (1..=RADIUS).rev().find(|r| self.has_at(*r, true)) {
                self.set_ring(r, false);
            }
        } else if let Some(r) = (1..=RADIUS).find(|r| self.has_at(*r, false)) {
            self.set_ring(r, true);
        }
    }

    /// `getChunkSet` for a stabilizer at block `pos`.
    pub fn chunk_set(&self, pos: [i32; 3]) -> Vec<[i32; 2]> {
        let (cx, cz) = (pos[0] >> 4, pos[2] >> 4);
        (0..25).filter(|i| self.0[*i]).map(|i| [cx + i as i32 / 5 - RADIUS, cz + i as i32 % 5 - RADIUS]).collect()
    }
}

/// The buffer: four ticks of what it uses (`StabilizerEnergyContainer` without energy upgrades).
pub fn capacity(chunks: &Chunks) -> i64 {
    USAGE * chunks.count() * energy::STORAGE_MULTIPLIER
}

fn forced(nbt: &Compound, pos: [i32; 3]) -> Vec<[i32; 2]> {
    // Only tickets this very block holds: a placed item's saved list names another position.
    match (nbt.get(&"forced_at".into()), nbt.get(&"forced".into())) {
        (Some(Tag::IntArray(at)), Some(Tag::IntArray(v))) if at.as_slice() == pos => v.as_chunks::<2>().0.to_vec(),
        _ => vec![],
    }
}

/// Forces `want` and lets go of the rest of `had`, as `refreshChunkTickets` does.
fn refresh(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], had: &[[i32; 2]], want: &[[i32; 2]]) {
    let Some(controller) = CONTROLLER.get().copied() else { return };
    for c in had.iter().filter(|c| !want.contains(c)) {
        if let Some(chunk) = level.chunk_ref(&*host, *c) {
            chunk.set_mod_forced(host, controller, TicketOwner::Block(pos), false, true);
        }
    }
    for c in want.iter().filter(|c| !had.contains(c)) {
        if let Some(chunk) = level.chunk_ref(&*host, *c) {
            chunk.set_mod_forced(host, controller, TicketOwner::Block(pos), true, true);
        }
    }
}

/// Stabilizers removed other than by a player (an explosion, a command, a piston can't): their
/// dimension, position and chunks, let go on the next server tick (`pre_remove_side_effects`
/// answers from inside the level's write).
static REMOVED: Mutex<Vec<Removed>> = Mutex::new(Vec::new());

/// A removed stabilizer's dimension, position and forced chunks.
type Removed = (String, [i32; 3], Vec<[i32; 2]>);

/// Whether the removed block entity data `nbt` at `pos` held tickets, and where.
pub fn removed(nbt: &Compound, pos: [i32; 3]) -> Option<(String, Vec<[i32; 2]>)> {
    let chunks = forced(nbt, pos);
    if chunks.is_empty() {
        return None;
    }
    let dim = match nbt.get(&"forced_dim".into()) {
        Some(Tag::String(d)) => d.to_string_lossy(),
        _ => "minecraft:overworld".to_owned(),
    };
    Some((dim, chunks))
}

/// Lets go of the chunks of stabilizers removed since the last tick.
pub fn tick(host: &mut dyn ServerHost) {
    let pending = std::mem::take(&mut *REMOVED.lock().unwrap());
    for (dim, pos, chunks) in pending {
        let Some(level) = host.level(&dim) else { continue };
        // Placed again at the same spot meanwhile: its own tick keeps what it wants.
        if level.block(&*host, pos) == host.block_key(ID) {
            continue;
        }
        refresh(host, level, pos, &chunks, &[]);
    }
}

/// A level's saved tickets: those of a position with no stabilizer go
/// (`LoadingValidationCallback`).
pub fn validate(host: &mut dyn ServerHost, event: &mut mod_api::ValidateTicketsEvent<'_>) {
    if CONTROLLER.get() != Some(&event.controller) {
        return;
    }
    let Some(level) = host.level(event.dimension) else { return };
    let id = host.block_key(ID);
    for (pos, _) in event.validation.block_tickets() {
        if level.block(&*host, pos) != id {
            event.validation.remove_block_tickets(pos);
        }
    }
}

/// A broken stabilizer lets its chunks go.
pub fn break_block(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let Some(level) = host.level(host.dimension()) else { return };
    let Some(be) = host.block_entity(level, pos) else { return };
    if level.block(&*host, pos) != host.block_key(ID) {
        return;
    }
    let nbt = be.data(&*host).unwrap_or_default();
    refresh(host, level, pos, &forced(&nbt, pos), &[]);
}

fn halves(v: i32) -> [i32; 2] {
    [v >> 16, v & 0xFFFF]
}

fn join(d: &[i32]) -> i32 {
    (d[0] << 16) | (d[1] & 0xFFFF)
}

struct Stabilizer;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Stabilizer {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Stabilizer {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        Chunks::default().write(&mut nbt);
        Some(nbt)
    }

    fn pre_remove_side_effects(&self, _: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::PreRemoveSideEffectsEvent<'_>) {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        if let Some((dim, chunks)) = removed(&event.entity.nbt, pos) {
            REMOVED.lock().unwrap().push((dim, pos, chunks));
        }
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(1), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        let chunks = Chunks::read(&fields.nbt);
        let cap = capacity(&chunks);
        let mut stored = crate::power::energy_of(&fields.nbt).clamp(0, cap);
        crate::machines::charge_from_slot(&*host, &mut fields.items, ENERGY_SLOT, &mut stored, cap);
        let per_tick = USAGE * chunks.count();
        let active = stored >= per_tick;
        if active {
            stored -= per_tick;
        }
        crate::power::set_energy(&mut fields.nbt, stored);
        let had = forced(&fields.nbt, pos);
        let want = if active { chunks.chunk_set(pos) } else { vec![] };
        if had != want {
            refresh(host, level, pos, &had, &want);
            fields.nbt.insert("forced_at".into(), Tag::IntArray(pos.to_vec()));
            fields.nbt.insert("forced_dim".into(), Tag::String(host.dimension().into()));
            fields.nbt.insert("forced".into(), Tag::IntArray(want.iter().flatten().copied().collect()));
        }
        let active_text = if active { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").is_some_and(|v| v != active_text) {
            host.set_block_property(pos, "active", active_text);
        }
        crate::comparator::report(host, level, pos, if active { 15 } else { 0 });
        let mut data: Vec<i32> = chunks.0.iter().map(|b| i32::from(*b)).collect();
        data.extend(crate::mb_screen::split64(stored as u64));
        data.extend(halves(pos[0] >> 4));
        data.extend(halves(pos[2] >> 4));
        fields.data[..DATA].copy_from_slice(&data);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    /// 0 to 24 toggle a chunk; 30 and 31 are the centre's left and right click.
    fn menu_button(&self, _: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        let mut c = Chunks::read(&fields.nbt);
        match event.context.id {
            i @ 0..=24 => c.toggle(i as usize),
            30 => c.centre_click(false),
            31 => c.centre_click(true),
            _ => return,
        }
        c.write(&mut fields.nbt);
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: 176.0,
            height: 166.0,
            slots: crate::machine::screen_slots(vec![Some([143.0, 35.0])]),
            inventory_x: 8.0,
            inventory_y: 84.0,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        let i = square_at(event.at)?;
        Some(if i == CENTRE { if event.right { 31 } else { 30 } } else { i as i32 })
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        if crate::mb_screen::inside(event.at, POWER_BAR) {
            let c = chunks_of(d);
            event.lines.push(format!("{} / {}", crate::mb_screen::joules(crate::mb_screen::join64(&d[25..29])), crate::mb_screen::joules(capacity(&c) as u64)));
            return;
        }
        let Some(i) = square_at(event.at) else { return };
        let (cx, cz) = (join(&d[29..31]) + i as i32 / 5 - RADIUS, join(&d[31..33]) + i as i32 % 5 - RADIUS);
        let (x, z) = (cx.to_string(), cz.to_string());
        if i == CENTRE {
            let c = chunks_of(d);
            event.lines.push(tr("gui.mekanism.stabilizer.center", &[&x, &z]));
            if let Some(r) = (1..=RADIUS).find(|r| c.has_at(*r, false)) {
                event.lines.push(tr("gui.mekanism.stabilizer.radius.enable", &[&r.to_string(), &x, &z]));
            }
            if let Some(r) = (1..=RADIUS).rev().find(|r| c.has_at(*r, true)) {
                event.lines.push(tr("gui.mekanism.stabilizer.radius.disable", &[&r.to_string(), &x, &z]));
            }
        } else {
            let state = tr(if d[i] != 0 { "boolean.mekanism.off" } else { "boolean.mekanism.on" }, &[]);
            event.lines.push(tr("gui.mekanism.stabilizer.toggle_loading", &[&state, &x, &z]));
        }
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &[Some([143.0, 35.0])], |_| crate::gui::SlotKind::Power, [8.0, 84.0]);
        let draw = &mut *event.draw;
        let c = chunks_of(d);
        crate::gui::power_bar(draw, [ox + POWER_BAR[0], oy + POWER_BAR[1], POWER_BAR[2], POWER_BAR[3]], (crate::mb_screen::join64(&d[25..29]) as f64 / capacity(&c).max(1) as f64) as f32);
        for (i, on) in c.0.iter().enumerate() {
            let r = square(i);
            let r = [ox + r[0], oy + r[1], r[2], r[3]];
            draw.fill(r, 0xFF_00_00_00);
            let color = if i == CENTRE { 0xFF_00_00_AA } else if *on { 0xFF_55_55_FF } else { 0xFF_8B_8B_8B };
            draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], color);
        }
        let title = crate::mb_screen::tr(host, "container.mekanism.dimensional_stabilizer", &[]);
        draw.text_scaled(&title, [ox + 8.0, oy + 5.0], 0xFF_40_40_40, false, 0.9);
    }
}

fn chunks_of(d: &[i32]) -> Chunks {
    let mut c = Chunks([false; 25]);
    for (i, v) in d.iter().take(25).enumerate() {
        c.0[i] = *v != 0;
    }
    c
}

/// Square `i` (x * 5 + z) of the grid: x across, z down, 10 pixels each.
fn square(i: usize) -> [f32; 4] {
    [GRID[0] + 10.0 * (i / DIAMETER) as f32, GRID[1] + 10.0 * (i % DIAMETER) as f32, 10.0, 10.0]
}

fn square_at(at: [f32; 2]) -> Option<usize> {
    (0..25).find(|i| crate::mb_screen::inside(at, square(*i)))
}

pub fn register(r: &mut dyn Registrar) {
    let _ = CONTROLLER.set(r.register_ticket_controller("dimensional_stabilizer", true));
    let block = r.block_key(ID);
    r.block_container(
        &block,
        ModContainer { slots: 1, faces: std::array::from_fn(|_| vec![ENERGY_SLOT]), inputs: vec![ENERGY_SLOT], menu: Some(ID.to_owned()), ..Default::default() },
    );
    let most = energy::clamp_i32(capacity(&Chunks([true; 25])));
    r.block_energy(&block, ModEnergyBuffer { capacity: most, max_insert: most, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() });
    let be = r.block_entity_type(ID).blocks(&[ID]).build();
    r.block_entity_part(&be, Stabilizer).expect("mekanism dimensional stabilizer type");
    r.block_part(block, crate::machines::OpenMenu);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_stabilizer_names_its_own_tickets_only() {
        let mut nbt = Compound::new();
        assert_eq!(removed(&nbt, [0, 64, 0]), None);
        nbt.insert("forced_at".into(), Tag::IntArray(vec![0, 64, 0]));
        nbt.insert("forced".into(), Tag::IntArray(vec![0, 0, 1, 0]));
        nbt.insert("forced_dim".into(), Tag::String("minecraft:the_nether".into()));
        assert_eq!(removed(&nbt, [0, 64, 0]), Some(("minecraft:the_nether".to_owned(), vec![[0, 0], [1, 0]])));
        // A placed item's list names where it was before.
        assert_eq!(removed(&nbt, [5, 64, 0]), None);
    }

    #[test]
    fn the_stabilizer_loads_its_chunk_and_the_rings_picked() {
        let mut c = Chunks::default();
        assert_eq!((c.count(), capacity(&c)), (1, 60));
        // The centre can't be turned off.
        c.toggle(CENTRE);
        assert_eq!(c.count(), 1);
        // Left click on the centre turns on ring 1, then ring 2; right click turns off ring 2 first.
        c.centre_click(false);
        assert_eq!(c.count(), 9);
        c.centre_click(false);
        assert_eq!(c.count(), 25);
        assert_eq!(capacity(&c), 1_500);
        c.centre_click(true);
        assert_eq!(c.count(), 9);
        // A single chunk north-west of the stabilizer at block (-1, 64, 40): chunk (-1, 2).
        let mut one = Chunks::default();
        one.toggle(5 + 1);
        assert_eq!(one.chunk_set([-1, 64, 40]), vec![[-2, 1], [-1, 2]]);
        let mut nbt = Compound::new();
        one.write(&mut nbt);
        assert_eq!(Chunks::read(&nbt), one);
        assert_eq!(join(&halves(-123_456)), -123_456);
        assert_eq!(square_at([64.0, 20.0]), Some(0));
        assert_eq!(square_at([84.0 + 5.0, 40.0 + 5.0]), Some(CENTRE));
    }
}
