//! The induction matrix (`MatrixMultiblockData`, `MatrixValidator`, `MatrixEnergyContainer`): a
//! hollow cuboid of induction casing, ports and structural glass with induction cells and
//! providers inside, storing energy.
//!
//! The shape comes from `crate::cuboid`: casing is the frame, ports and glass the faces, and
//! the inside air, cells and providers, with at least one of each of those two. It stores what
//! its cells hold together (8 GJ to 4 TJ each) and moves at most what its providers give
//! together each tick, in and out counted apart (256 kJ to 131 MJ each).
//!
//! A port takes energy in on input (its default) and gives it out on output, where it also
//! pushes into the block outside its wall each tick; a sneaking configurator click in a
//! configurating mode switches it and says the new mode (`TileEntityInductionPort`). Its
//! mode is the block's `active` state, so the output texture shows.
//!
//! Mekanism keeps the energy in the cells, so it travels with them; here it is kept in the
//! block entity of the cuboid's lowest corner, like the dynamic tank's contents, and cut to
//! the matrix's capacity when the matrix shrinks. A plain click says what it holds, where
//! Mekanism opens its screen.

use crate::cuboid::{Cell, Cuboid};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, EnergyHandler, Host, InteractionResult, LevelRef, LevelSide,
    Registrar, ServerHost, Tag, Transaction, UseItemOnEvent, ENERGY,
};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// What each induction cell tier stores (`InductionCellTier`), in joules.
pub const CELLS: [(&str, u64); 4] = [
    ("basic", 8_000_000_000),
    ("advanced", 64_000_000_000),
    ("elite", 512_000_000_000),
    ("ultimate", 4_000_000_000_000),
];
/// What each induction provider tier moves a tick (`InductionProviderTier`), in joules.
pub const PROVIDERS: [(&str, u64); 4] = [("basic", 256_000), ("advanced", 2_048_000), ("elite", 16_384_000), ("ultimate", 131_072_000)];
/// Where the corner keeps the energy.
const KEY: &str = "matrix_energy";

struct Keys {
    casing: BlockKey,
    port: BlockKey,
    glass: BlockKey,
    air: [BlockKey; 3],
    cells: Vec<(BlockKey, u64)>,
    providers: Vec<(BlockKey, u64)>,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn cell_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Cell {
    let Some(keys) = KEYS.get() else { return Cell::Unknown };
    match level.block(host, pos) {
        None => Cell::Unknown,
        Some(k) if k == keys.casing => Cell::Frame,
        Some(k) if k == keys.port || k == keys.glass => Cell::Face,
        Some(k) if keys.air.contains(&k) => Cell::Air,
        Some(k) if keys.cells.iter().chain(&keys.providers).any(|(c, _)| *c == k) => Cell::Inner,
        Some(_) => Cell::Other,
    }
}

/// A formed matrix: its cuboid, what it stores at most and what it moves a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Matrix {
    pub cuboid: Cuboid,
    pub capacity: u64,
    pub transfer: u64,
}

/// The matrix's capacity and transfer from what is inside it; none without a cell or a
/// provider (`MatrixValidator.postcheck`).
pub fn rate<K: PartialEq + Copy>(inside: impl Iterator<Item = Option<K>>, cells: &[(K, u64)], providers: &[(K, u64)]) -> Option<(u64, u64)> {
    let (mut capacity, mut transfer, mut n_cells, mut n_providers) = (0u64, 0u64, 0, 0);
    for k in inside.flatten() {
        if let Some((_, c)) = cells.iter().find(|(b, _)| *b == k) {
            capacity = capacity.saturating_add(*c);
            n_cells += 1;
        } else if let Some((_, t)) = providers.iter().find(|(b, _)| *b == k) {
            transfer = transfer.saturating_add(*t);
            n_providers += 1;
        }
    }
    (n_cells > 0 && n_providers > 0).then_some((capacity, transfer))
}

/// Capacity and transfer by matrix, with the game time they were counted.
type Rates = HashMap<(LevelRef, Cuboid), (i64, Option<(u64, u64)>)>;
static RATES: Mutex<Option<Rates>> = Mutex::new(None);

/// The matrix the block at `pos` is part of, if formed.
pub fn matrix_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Matrix> {
    let cuboid = crate::cuboid::cached("induction_matrix", host, level, pos, |p| cell_at(host, level, p))?;
    let keys = KEYS.get()?;
    let now = level.game_time(host).unwrap_or(0);
    let known = RATES.lock().unwrap().get_or_insert_with(HashMap::new).get(&(level, cuboid)).copied();
    let rates = match known {
        Some((at, r)) if now >= at && now - at < 20 => r,
        _ => {
            let r = rate(cuboid.inside().map(|p| level.block(host, p)), &keys.cells, &keys.providers);
            let mut cache = RATES.lock().unwrap();
            let map = cache.get_or_insert_with(HashMap::new);
            if map.len() > 1024 {
                map.clear();
            }
            map.insert((level, cuboid), (now, r));
            r
        }
    };
    let (capacity, transfer) = rates?;
    Some(Matrix { cuboid, capacity, transfer })
}

/// What has gone in and out of each matrix this tick (`queuedInput`, `queuedOutput`).
type Moved = HashMap<(LevelRef, [i32; 3]), (i64, u64, u64)>;
static MOVED: Mutex<Option<Moved>> = Mutex::new(None);

/// The energy in and out of `m` so far in tick `now`.
fn moved(level: LevelRef, m: &Matrix, now: i64) -> (u64, u64) {
    match MOVED.lock().unwrap().get_or_insert_with(HashMap::new).get(&(level, m.cuboid.min)) {
        Some((t, i, o)) if *t == now => (*i, *o),
        _ => (0, 0),
    }
}

fn count(level: LevelRef, m: &Matrix, now: i64, input: u64, output: u64) {
    let mut cache = MOVED.lock().unwrap();
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() > 1024 {
        map.clear();
    }
    let entry = map.entry((level, m.cuboid.min)).or_insert((now, 0, 0));
    if entry.0 != now {
        *entry = (now, 0, 0);
    }
    entry.1 += input;
    entry.2 += output;
}

fn read_energy(data: &Compound) -> u64 {
    match data.get(&KEY.into()) {
        Some(Tag::Long(v)) => (*v).max(0) as u64,
        _ => 0,
    }
}

/// The energy the matrix holds, cut to its capacity.
fn stored(host: &dyn Host, level: LevelRef, m: &Matrix) -> u64 {
    let data = host.block_entity(level, m.cuboid.min).and_then(|e| e.data(host)).unwrap_or_default();
    read_energy(&data).min(m.capacity)
}

fn set_stored(host: &mut dyn ServerHost, level: LevelRef, m: &Matrix, energy: u64) -> bool {
    let Some(corner) = host.block_entity(level, m.cuboid.min) else { return false };
    let mut patch = Compound::new();
    patch.insert(KEY.into(), Tag::Long(energy.min(i64::MAX as u64) as i64));
    corner.merge_data(host, patch).is_ok()
}

/// Whether the port at `pos` gives energy out (its `active` state).
fn is_output(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    level.block_property(host, pos, "active").as_deref() == Some("true")
}

/// The matrix's energy as a port reaches it: in on input, out on output.
struct Port {
    at: BlockSide,
}

impl EnergyHandler for Port {
    fn amount(&self, host: &mut dyn ServerHost) -> u32 {
        matrix_at(&*host, self.at.level, self.at.pos).map_or(0, |m| stored(&*host, self.at.level, &m).min(u64::from(u32::MAX)) as u32)
    }
    fn capacity(&self, host: &mut dyn ServerHost) -> u32 {
        matrix_at(&*host, self.at.level, self.at.pos).map_or(0, |m| m.capacity.min(u64::from(u32::MAX)) as u32)
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, amount: u32) -> u32 {
        let level = self.at.level;
        if is_output(&*host, level, self.at.pos) {
            return 0;
        }
        let Some(m) = matrix_at(&*host, level, self.at.pos) else { return 0 };
        let now = level.game_time(&*host).unwrap_or(0);
        let (input, _) = moved(level, &m, now);
        let have = stored(&*host, level, &m);
        let went = u64::from(amount).min(m.capacity - have).min(m.transfer.saturating_sub(input));
        if went == 0 || !set_stored(host, level, &m, have + went) {
            return 0;
        }
        count(level, &m, now, went, 0);
        went as u32
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, amount: u32) -> u32 {
        let level = self.at.level;
        if !is_output(&*host, level, self.at.pos) {
            return 0;
        }
        let Some(m) = matrix_at(&*host, level, self.at.pos) else { return 0 };
        let now = level.game_time(&*host).unwrap_or(0);
        let (_, output) = moved(level, &m, now);
        let have = stored(&*host, level, &m);
        let came = u64::from(amount).min(have).min(m.transfer.saturating_sub(output));
        if came == 0 || !set_stored(host, level, &m, have - came) {
            return 0;
        }
        count(level, &m, now, 0, came);
        came as u32
    }
}

/// Casing and ports: their block entity, a port's push, and the click.
struct MatrixBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for MatrixBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        say(host, player, click.pos)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        say(host, player, event.click.pos)
    }
}

/// Says what the matrix holds, where Mekanism's screen shows it.
fn say(host: &mut dyn ServerHost, player: mod_api::PlayerRef, pos: [i32; 3]) -> Option<InteractionResult> {
    let level = player.level(&*host)?;
    let m = matrix_at(&*host, level, pos)?;
    let energy = stored(&*host, level, &m);
    crate::configurator::actionbar(
        host,
        player,
        &format!(
            "{{\"translate\":\"generic.mekanism.stored\",\"color\":\"gray\",\"with\":[{{\"translate\":\"matrix.mekanism.induction_matrix\"}},\"{energy} / {} J, {} J/t\"]}}",
            m.capacity, m.transfer
        ),
    );
    Some(InteractionResult::Success)
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for MatrixBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = event.block == "mekanism:induction_port";
    }

    /// An output port pushes into the block outside its wall (`MatrixEnergyContainer.tick`,
    /// `EnergyUtils.emit` over the output ports).
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        if !is_output(&*host, level, pos) {
            return;
        }
        let Some(m) = matrix_at(&*host, level, pos) else { return };
        let Some(side) = m.cuboid.side(pos) else { return };
        let now = level.game_time(&*host).unwrap_or(0);
        let (_, output) = moved(level, &m, now);
        let have = stored(&*host, level, &m);
        let budget = m.transfer.saturating_sub(output).min(have);
        if budget == 0 {
            return;
        }
        let sent = crate::power::push(host, level, pos, &[side], budget as i64, budget as i64).max(0) as u64;
        if sent > 0 && set_stored(host, level, &m, have - sent.min(have)) {
            count(level, &m, now, 0, sent);
        }
    }
}

/// A sneaking configurator click in a configurating mode on an induction port: switches it
/// between input and output and says the new mode (`TileEntityInductionPort.onSneakRightClick`).
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let keys = KEYS.get()?;
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    if level.block(&*host, pos)? != keys.port || player.entity().is_shift_key_down(&*host) != Some(true) {
        return None;
    }
    let output = !is_output(&*host, level, pos);
    host.set_block_property(pos, "active", if output { "true" } else { "false" });
    // `InputOutput.of(oldMode, true)`: input in bright green, output in red.
    let (key, color) = if output { ("boolean.mekanism.output", "#FF5555") } else { ("boolean.mekanism.input", "#75FF89") };
    crate::configurator::actionbar(
        host,
        player,
        &format!("{{\"translate\":\"matrix.mekanism.induction_port.configurator_mode\",\"color\":\"gray\",\"with\":[{{\"translate\":\"{key}\",\"color\":\"{color}\"}}]}}"),
    );
    Some(InteractionResult::Success)
}

pub fn register(r: &mut dyn Registrar) {
    let casing = r.block_key("mekanism:induction_casing");
    let port = r.block_key("mekanism:induction_port");
    let glass = r.block_key("mekanism:structural_glass");
    let air = [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")];
    let cells = CELLS.iter().map(|(t, c)| (r.block_key(&format!("mekanism:{t}_induction_cell")), *c)).collect();
    let providers = PROVIDERS.iter().map(|(t, c)| (r.block_key(&format!("mekanism:{t}_induction_provider")), *c)).collect();
    let _ = KEYS.set(Keys { casing, port, glass, air, cells, providers });
    for name in ["induction_casing", "induction_port"] {
        let id = format!("mekanism:{name}");
        let kind = r.block_entity_type(name).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, MatrixBlock).expect("mekanism induction matrix type");
        if name == "induction_port" {
            r.block_entity_capability(&ENERGY, &kind, crate::transfer::always(|at| Box::new(Port { at }) as Box<dyn EnergyHandler>));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_matrix_needs_a_cell_and_a_provider_and_adds_them_up() {
        let (cell, provider, other) = (1u32, 2u32, 3u32);
        let cells = [(cell, CELLS[0].1)];
        let providers = [(provider, PROVIDERS[0].1)];
        let inside = [Some(cell), Some(cell), Some(provider), None, Some(other)];
        assert_eq!(rate(inside.into_iter(), &cells, &providers), Some((16_000_000_000, 256_000)));
        assert_eq!(rate([Some(cell)].into_iter(), &cells, &providers), None);
        assert_eq!(rate([Some(provider)].into_iter(), &cells, &providers), None);
    }
}
