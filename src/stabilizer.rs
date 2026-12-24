//! The dimensional stabilizer (`TileEntityDimensionalStabilizer`): keeps chunks loaded around it,
//! its own always and any of the 24 around it within two chunks picked on its screen, for 15 J a
//! tick per chunk. While it has the energy it is active, forces its chunks (natural spawning
//! on, as Mekanism's `ChunkLoader(tile, true)`) and gives a comparator 15; without, it lets them
//! go. The chunks picked stay with the item (`keep.rs`).
//!
//! On the screen each square toggles a chunk; the centre one turns on the nearest ring with a
//! chunk off (left click) or turns off the farthest ring with a chunk on (right click).
//!
//! Energy upgrades (its only supported kind, `#mekanism:dimensional_stabilizer`) go in the slot
//! on the screen's left edge and only raise the buffer (`StabilizerEnergyContainer`). The visuals
//! tab (right edge) shows this client the loaded chunks as white walls the height of the world.

use crate::energy;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, Host, LevelRef, LevelSide, ModContainer, ModEnergyBuffer, Registrar, ServerHost, Tag, TicketController,
    TicketOwner,
};
use std::sync::{Mutex, OnceLock};

pub const ID: &str = "mekanism:dimensional_stabilizer";
/// `UsageConfig.dimensionalStabilizer`: J a tick per chunk.
pub fn usage() -> i64 {
    crate::config::usage::DIMENSIONAL_STABILIZER.get()
}
pub const RADIUS: i32 = 2;
pub const DIAMETER: usize = 5;
pub const CENTRE: usize = 12;
const ENERGY_SLOT: usize = 0;
const UPGRADE_SLOT: usize = 1;
/// Menu data: the 25 chunks (x * 5 + z), energy (4), chunk x and z (two halves each), capacity (4),
/// the block's x (two halves), y and z (two halves), the redstone control
/// ([`crate::redstone::data`]), what it used last tick (two halves).
pub(crate) const DATA: usize = 25 + 4 + 4 + 4 + 5 + 1 + 2;
/// The redstone control's menu data slot.
const REDSTONE: usize = 42;
const GRID: [f32; 2] = [63.0, 19.0];
const POWER_BAR: [f32; 4] = [164.0, 15.0, 6.0, 54.0];
/// The upgrade lives in the upgrade window, so its real slot sits off the screen.
const UPGRADE_AT: [f32; 2] = [-10_000.0, -10_000.0];
/// The visuals tab (`GuiVisualsTab`, -26, 6), left of the panel.
const VISUALS_TAB: [f32; 4] = [-26.0, 6.0, 26.0, 26.0];

/// The machine frame: title, inventory label, the upgrade window (energy upgrades), redstone
/// and security tabs; the energy tab is drawn here (it uses per chunk, not per process).
fn spec() -> crate::machine_screen::Spec {
    // `GuiDimensionalStabilizer`: the inventory label 2 lower than vanilla's.
    crate::machine_screen::Spec { inventory_label: [8.0, 74.0], ..crate::machine_screen::Spec::single("dimensional_stabilizer", usage() as u32, UPGRADE_SLOT, false) }
}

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

/// The buffer (`StabilizerEnergyContainer.calculateMaxEnergy`): four ticks of what it uses, or
/// with `energy_upgrades` four ticks of all 25 chunks times 10^(fraction − 1), so only a full set
/// of upgrades reaches that.
pub fn capacity(chunks: &Chunks, energy_upgrades: u32) -> i64 {
    if energy_upgrades == 0 {
        return usage() * chunks.count() * energy::STORAGE_MULTIPLIER;
    }
    let fraction = f64::from(energy_upgrades.min(energy::MAX_UPGRADES)) / f64::from(energy::MAX_UPGRADES);
    let most = (energy::STORAGE_MULTIPLIER * usage() * (DIAMETER * DIAMETER) as i64) as f64;
    (most * energy::max_upgrade_multiplier().powf(fraction - 1.0)) as i64
}

/// The energy upgrades in the upgrade slot.
fn energy_upgrades(host: &dyn Host, items: &[Option<mod_api::ItemStack>]) -> u32 {
    match items.get(UPGRADE_SLOT).and_then(Option::as_ref) {
        Some(s) if crate::machines::upgrade_type(host, s).as_deref() == Some("mekanism:energy") => s.count(),
        _ => 0,
    }
}

thread_local! {
    /// Stabilizers this client shows the visuals of (`clientRendering`), with their chunks as
    /// last seen on the screen.
    static VISUALS: std::cell::RefCell<std::collections::HashMap<[i32; 3], Chunks>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// The outline of the loaded chunks of a stabilizer in chunk (`cx`, `cz`), as wall segments in
/// block x/z: each edge of a loaded chunk whose neighbour across it isn't loaded
/// (`RenderDimensionalStabilizer.calculateRenderPieces` merges them; the outline is the same).
pub fn outline(chunks: &Chunks, cx: i32, cz: i32) -> Vec<([i32; 2], [i32; 2])> {
    let on = |x: i32, z: i32| (0..DIAMETER as i32).contains(&x) && (0..DIAMETER as i32).contains(&z) && chunks.0[(x * 5 + z) as usize];
    let mut walls = Vec::new();
    for x in 0..DIAMETER as i32 {
        for z in 0..DIAMETER as i32 {
            if !on(x, z) {
                continue;
            }
            let bx = (cx + x - RADIUS) * 16;
            let bz = (cz + z - RADIUS) * 16;
            if !on(x - 1, z) {
                walls.push(([bx, bz], [bx, bz + 16]));
            }
            if !on(x + 1, z) {
                walls.push(([bx + 16, bz], [bx + 16, bz + 16]));
            }
            if !on(x, z - 1) {
                walls.push(([bx, bz], [bx + 16, bz]));
            }
            if !on(x, z + 1) {
                walls.push(([bx, bz + 16], [bx + 16, bz + 16]));
            }
        }
    }
    walls
}

/// `submit_custom_geometry`: the walls of every stabilizer this client shows, white and
/// see-through (Mekanism: 0.82 white north and south, 0.78 east and west), both faces.
pub fn draw_visuals(host: &dyn mod_api::ClientHost, event: &mut mod_api::SubmitCustomGeometryEvent<'_>) {
    let shown: Vec<([i32; 3], Chunks)> = VISUALS.with(|v| v.borrow().iter().map(|(p, c)| (*p, *c)).collect());
    if shown.is_empty() {
        return;
    }
    let Some(level) = host.level(host.dimension()) else { return };
    let id = host.block_key(ID);
    let (min_y, height) = level.height(host).unwrap_or((-64, 384));
    let (y0, y1) = (f64::from(min_y), f64::from(min_y + height));
    let mut quads = Vec::new();
    for (pos, chunks) in shown {
        if id.is_some() && level.block(host, pos).is_some_and(|b| Some(b) != id) {
            VISUALS.with(|v| v.borrow_mut().remove(&pos));
            continue;
        }
        for ([ax, az], [bx, bz]) in outline(&chunks, pos[0] >> 4, pos[2] >> 4) {
            let colour = if ax == bx { 0x50_C6_C6_C6 } else { 0x50_D1_D1_D1 };
            let (ax, az, bx, bz) = (f64::from(ax), f64::from(az), f64::from(bx), f64::from(bz));
            let front = [[ax, y1, az], [ax, y0, az], [bx, y0, bz], [bx, y1, bz]];
            let back = [[bx, y1, bz], [bx, y0, bz], [ax, y0, az], [ax, y1, az]];
            quads.push(mod_api::WorldQuad::new(front, colour, mod_api::WorldDepth::Tested));
            quads.push(mod_api::WorldQuad::new(back, colour, mod_api::WorldDepth::Tested));
        }
    }
    let _ = event.draw.quads(&quads);
}

/// Whether the block at `pos` loads chunks with this controller: a stabilizer or a teleporter
/// (with an anchor upgrade, `teleporter.rs`).
fn is_loader(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    let block = level.block(host, pos);
    block.is_some() && (block == host.block_key(ID) || block == host.block_key(crate::teleporter::ID) || block == host.block_key(crate::miner::ID))
}

pub(crate) fn forced(nbt: &Compound, pos: [i32; 3]) -> Vec<[i32; 2]> {
    // Only tickets this very block holds: a placed item's saved list names another position.
    match (nbt.get(&"forced_at".into()), nbt.get(&"forced".into())) {
        (Some(Tag::IntArray(at)), Some(Tag::IntArray(v))) if at.as_slice() == pos => v.as_chunks::<2>().0.to_vec(),
        _ => vec![],
    }
}

/// Forces `want` and lets go of the rest of `had`, as `refreshChunkTickets` does.
pub(crate) fn refresh(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], had: &[[i32; 2]], want: &[[i32; 2]]) {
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

/// Forces `want` for the block at `pos` if it isn't already, and notes it in `nbt`. With
/// chunk loading off (`allowChunkloading`) nothing is kept loaded.
pub(crate) fn keep_forced(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], nbt: &mut Compound, want: &[[i32; 2]]) {
    let want = if crate::settings::server_bool(&*host, crate::settings::ALLOW_CHUNKLOADING, true) { want } else { &[] };
    let had = forced(nbt, pos);
    if had != want {
        refresh(host, level, pos, &had, want);
        nbt.insert("forced_at".into(), Tag::IntArray(pos.to_vec()));
        nbt.insert("forced_dim".into(), Tag::String(host.dimension().into()));
        nbt.insert("forced".into(), Tag::IntArray(want.iter().flatten().copied().collect()));
    }
}

/// A chunk loader's block entity going away other than by a player: let go next tick.
pub(crate) fn pre_remove(nbt: &Compound, pos: [i32; 3]) {
    if let Some((dim, chunks)) = removed(nbt, pos) {
        REMOVED.lock().unwrap().push((dim, pos, chunks));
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
        if is_loader(&*host, level, pos) {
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
    for (pos, _) in event.validation.block_tickets() {
        if !is_loader(&*host, level, pos) {
            event.validation.remove_block_tickets(pos);
        }
    }
}

/// A broken stabilizer or teleporter lets its chunks go.
pub fn break_block(host: &mut dyn ServerHost, pos: [i32; 3]) {
    let Some(level) = host.level(host.dimension()) else { return };
    let Some(be) = host.block_entity(level, pos) else { return };
    if !is_loader(&*host, level, pos) {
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
        pre_remove(&event.entity.nbt, [event.pos.x, event.pos.y, event.pos.z]);
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(2), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        let chunks = Chunks::read(&fields.nbt);
        let cap = capacity(&chunks, energy_upgrades(&*host, &fields.items));
        let mut stored = crate::power::energy_of(&fields.nbt).clamp(0, cap);
        crate::machines::charge_from_slot(&*host, &mut fields.items, ENERGY_SLOT, &mut stored, cap);
        let per_tick = usage() * chunks.count();
        // `if (allowChunkloading && canFunction())`: held by redstone, it uses nothing, is
        // inactive and so lets its chunks go.
        let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
        let active = can_function && stored >= per_tick;
        if active {
            stored -= per_tick;
        }
        crate::power::set_energy(&mut fields.nbt, stored);
        let want = if active { chunks.chunk_set(pos) } else { vec![] };
        keep_forced(host, level, pos, &mut fields.nbt, &want);
        let active_text = if active { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").is_some_and(|v| v != active_text) {
            host.set_block_property(pos, "active", active_text);
        }
        crate::comparator::report(host, level, pos, if active { 15 } else { 0 });
        let mut data: Vec<i32> = chunks.0.iter().map(|b| i32::from(*b)).collect();
        data.extend(crate::mb_screen::split64(stored as u64));
        data.extend(halves(pos[0] >> 4));
        data.extend(halves(pos[2] >> 4));
        data.extend(crate::mb_screen::split64(cap as u64));
        data.extend(halves(pos[0]));
        data.push(pos[1]);
        data.extend(halves(pos[2]));
        data.push(crate::redstone::data(&fields.nbt));
        data.extend(crate::machine::split_data(if active { per_tick } else { 0 }));
        fields.data[..DATA].copy_from_slice(&data);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    /// 0 to 24 toggle a chunk; 30 and 31 are the centre's left and right click; the redstone
    /// tab's buttons.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        if crate::machine_screen::press(host, &mut fields.items, [UPGRADE_SLOT; 2], event.context) || crate::redstone::press(&mut fields.nbt, event.context.id) {
            *event.entity = fields;
            return;
        }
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
            slots: crate::machine::screen_slots(vec![Some([143.0, 35.0]), Some(UPGRADE_AT)]),
            inventory_x: 8.0,
            inventory_y: 84.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if crate::mb_screen::inside(event.at, VISUALS_TAB) {
            let pos = pos_of(event.data)?;
            let chunks = chunks_of(event.data);
            VISUALS.with(|v| {
                let mut v = v.borrow_mut();
                if v.remove(&pos).is_none() {
                    v.insert(pos, chunks);
                }
            });
            return None;
        }
        if let Some(b) = crate::machine_screen::click(&spec(), event.at, event.right) {
            return Some(b);
        }
        let i = square_at(event.at)?;
        Some(if i == CENTRE { if event.right { 31 } else { 30 } } else { i as i32 })
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let stored = crate::mb_screen::join64(&d[25..29]);
        let cap = crate::mb_screen::join64(&d[33..37]);
        event.lines.extend(crate::machine_screen::tooltip(host, &spec(), 0, stored as i64, cap as i64, event.at, crate::redstone::shown(d[REDSTONE])));
        if crate::machine_screen::window_covers(&spec(), event.at) || !event.lines.is_empty() {
            return;
        }
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        if crate::mb_screen::inside(event.at, crate::machine_screen::ENERGY_TAB) {
            // `GuiEnergyTab(energyContainer, getActive)`: the chunks' use while it loads them.
            let used = crate::machine::join_data(d[43], d[44]).max(0) as u64;
            event.lines.push(tr("gui.mekanism.using", &[&crate::mb_screen::joules(used)]));
            event.lines.push(tr("gui.mekanism.needed", &[&crate::mb_screen::joules(cap.saturating_sub(stored))]));
            return;
        }
        if crate::mb_screen::inside(event.at, VISUALS_TAB) {
            let on = pos_of(d).is_some_and(|p| VISUALS.with(|v| v.borrow().contains_key(&p)));
            event.lines.push(tr("gui.mekanism.visuals", &[&tr(if on { "boolean.mekanism.on" } else { "boolean.mekanism.off" }, &[])]));
            return;
        }
        if crate::mb_screen::inside(event.at, POWER_BAR) {
            event.lines.push(format!("{} / {}", crate::mb_screen::joules(crate::mb_screen::join64(&d[25..29])), crate::mb_screen::joules(crate::mb_screen::join64(&d[33..37]))));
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
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let slots = [Some([143.0, 35.0]), Some(UPGRADE_AT)];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &slots, |i| if i == 0 { crate::gui::SlotKind::Power } else { crate::gui::SlotKind::Normal }, [8.0, 84.0]);
        let draw = &mut *event.draw;
        let c = chunks_of(d);
        // Visuals follow the chunks while the screen is open.
        if let Some(p) = pos_of(d) {
            VISUALS.with(|v| {
                if let Some(shown) = v.borrow_mut().get_mut(&p) {
                    *shown = c;
                }
            });
        }
        let tab = [ox + VISUALS_TAB[0], oy + VISUALS_TAB[1], VISUALS_TAB[2], VISUALS_TAB[3]];
        crate::gui::side_tab(draw, tab, true, crate::gui::tab_color::PLAIN, "mekanism:button/visuals");
        let cap = crate::mb_screen::join64(&d[33..37]).max(1);
        crate::gui::power_bar(draw, [ox + POWER_BAR[0], oy + POWER_BAR[1], POWER_BAR[2], POWER_BAR[3]], (crate::mb_screen::join64(&d[25..29]) as f64 / cap as f64) as f32);
        for (i, on) in c.0.iter().enumerate() {
            let r = square(i);
            let r = [ox + r[0], oy + r[1], r[2], r[3]];
            draw.fill(r, 0xFF_00_00_00);
            let color = if i == CENTRE { 0xFF_00_00_AA } else if *on { 0xFF_55_55_FF } else { 0xFF_8B_8B_8B };
            draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], color);
        }
        crate::gui::energy_tab(draw, [ox + crate::machine_screen::ENERGY_TAB[0], oy + crate::machine_screen::ENERGY_TAB[1], 26.0, 26.0]);
        crate::machine_screen::draw(host, spec(), draw, event.origin, crate::redstone::shown(d[REDSTONE]));
    }
}

/// The block's position, from menu data.
fn pos_of(d: &[i32]) -> Option<[i32; 3]> {
    (d.len() >= DATA).then(|| [join(&d[37..39]), d[39], join(&d[40..42])])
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

/// Only energy upgrades go in the upgrade slot.
struct StabilizerSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for StabilizerSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main && event.slot == UPGRADE_SLOT {
            event.may_place &= crate::machines::upgrade_type(host, event.stack).as_deref() == Some("mekanism:energy");
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let _ = CONTROLLER.set(r.register_ticket_controller("mekanism:dimensional_stabilizer", true));
    let block = r.block_key(ID);
    r.block_container(
        &block,
        ModContainer { slots: 2, faces: std::array::from_fn(|_| vec![ENERGY_SLOT]), inputs: vec![ENERGY_SLOT], menu: Some(ID.to_owned()), ..Default::default() },
    );
    let most = energy::clamp_i32(capacity(&Chunks([true; 25]), energy::MAX_UPGRADES));
    r.block_energy(&block, ModEnergyBuffer { capacity: most, max_insert: most, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() });
    let be = r.block_entity_type(&crate::mek_id(ID)).blocks(&[ID]).build();
    r.block_entity_part(&be, Stabilizer).expect("mekanism dimensional stabilizer type");
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
    r.menu_part(ID, StabilizerSlots);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn energy_upgrades_raise_the_buffer_to_all_chunks_at_eight() {
        let one = Chunks::default();
        assert_eq!(capacity(&one, 8), 1_500);
        assert_eq!(capacity(&one, 4), (1_500.0 * 10f64.powf(-0.5)) as i64);
        assert_eq!(capacity(&one, 12), 1_500);
    }

    #[test]
    fn the_visuals_outline_the_loaded_chunks() {
        // Only the centre: its four edges, chunk (0, 0) at block 0..16.
        let walls = outline(&Chunks::default(), 0, 0);
        assert_eq!(walls.len(), 4);
        assert!(walls.contains(&([0, 0], [0, 16])) && walls.contains(&([16, 0], [16, 16])));
        // The 3 by 3 ring: twelve outer edges, none between loaded chunks.
        let mut ring = Chunks::default();
        ring.centre_click(false);
        let walls = outline(&ring, 0, 0);
        assert_eq!(walls.len(), 12);
        assert!(!walls.contains(&([0, 0], [0, 16])));
        assert!(walls.contains(&([-16, -16], [-16, 0])));
        let d: Vec<i32> = { let mut d = vec![0; 37]; d.extend(halves(-70)); d.push(-12); d.extend(halves(1_000_000)); d.extend([0; 3]); d };
        assert_eq!(pos_of(&d), Some([-70, -12, 1_000_000]));
    }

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
        assert_eq!((c.count(), capacity(&c, 0)), (1, 60));
        // The centre can't be turned off.
        c.toggle(CENTRE);
        assert_eq!(c.count(), 1);
        // Left click on the centre turns on ring 1, then ring 2; right click turns off ring 2 first.
        c.centre_click(false);
        assert_eq!(c.count(), 9);
        c.centre_click(false);
        assert_eq!(c.count(), 25);
        assert_eq!(capacity(&c, 0), 1_500);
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
