//! The supercritical phase shifter (`SPSValidator`, `SPSMultiblockData`, `TileEntitySPSPort`):
//! a 7 by 7 by 7 shell that turns polonium into antimatter with a great deal of energy.
//!
//! Shape: every face follows Mekanism's grid, its corners free, the ring next to them SPS
//! casing and its middle 3 by 3 casing, ports or structural glass; inside, air and supercharged
//! coils, each right behind a port. The SPS finds itself from any of its blocks by walking the
//! connected blocks (`crate::cuboid::walk`).
//!
//! Ports take energy (a 1 GJ buffer each) and, while the SPS has polonium and room for
//! antimatter, hand all of it each tick to the SPS through the coil behind them. Every
//! 1,000,000 J processes 1 mB of polonium, and every 1,000 mB processed makes 1 mB of
//! antimatter, fractions carried over. A port on input (its default) takes polonium into a
//! 2,000 mB tank; on output it gives antimatter from a 1,000 mB tank and pushes it into the
//! block outside its wall; a sneaking configurator click switches it, as the induction port.
//!
//! Everything is kept in the block entity of the casing at the middle of the lowest west edge,
//! which the grid always makes casing. The port lowest in the list runs the SPS each tick. A
//! plain click says what it holds, where Mekanism opens a screen; the SPS doesn't hurt what is
//! inside it, and its coils don't light up.

use crate::chemical::ChemicalStack;
use crate::transfer::{ChemicalHandler, CHEMICAL};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, Direction, Host, InteractionResult, LevelRef, LevelSide,
    ModEnergyBuffer, Registrar, ServerHost, Tag, Transaction, UseItemOnEvent,
};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const SIZE: i32 = 7;
/// `SPSValidator.ALLOWED_GRID`: 0 free, 1 SPS casing, 2 casing, port or glass.
const GRID: [[u8; 7]; 7] = [
    [0, 0, 1, 1, 1, 0, 0],
    [0, 1, 2, 2, 2, 1, 0],
    [1, 2, 2, 2, 2, 2, 1],
    [1, 2, 2, 2, 2, 2, 1],
    [1, 2, 2, 2, 2, 2, 1],
    [0, 1, 2, 2, 2, 1, 0],
    [0, 0, 1, 1, 1, 0, 0],
];
/// `spsInputPerAntimatter`: mB of polonium per mB of antimatter.
pub const INPUT_PER_ANTIMATTER: u64 = 1_000;
/// `spsEnergyPerInput`: joules per mB of polonium.
pub const ENERGY_PER_INPUT: u64 = 1_000_000;
/// `getMaxInputGas`: twice the input per antimatter.
pub const INPUT_CAPACITY: u64 = INPUT_PER_ANTIMATTER * 2;
/// `spsOutputTankCapacity`.
pub const OUTPUT_CAPACITY: u64 = 1_000;
/// `MekanismConfig.storage.spsPort`.
pub const PORT_BUFFER: i32 = 1_000_000_000;
const POLONIUM: &str = "mekanism:polonium";
const ANTIMATTER: &str = "mekanism:antimatter";

/// What a block is to the SPS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Casing,
    Port,
    Glass,
    Coil,
    Air,
    Other,
    Unknown,
}

impl Part {
    fn shell(self) -> bool {
        matches!(self, Part::Casing | Part::Port | Part::Glass)
    }
}

/// A formed SPS: its lowest corner, and its ports with the face they sit in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sps {
    pub min: [i32; 3],
    pub ports: Vec<([i32; 3], Direction)>,
}

impl Sps {
    /// Where the SPS keeps its state: the middle of the lowest west edge.
    pub fn keeper(&self) -> [i32; 3] {
        [self.min[0], self.min[1], self.min[2] + 3]
    }
}

/// The face a wall block is part of (`VoxelCuboid.getSide`: x first, then z, then y), and the
/// grid coordinates on it.
fn face(min: [i32; 3], max: [i32; 3], p: [i32; 3]) -> Option<(Direction, usize, usize)> {
    let rel = |i: usize| (p[i] - min[i]) as usize;
    let (side, a, b) = if p[0] == min[0] || p[0] == max[0] {
        (if p[0] == min[0] { Direction::West } else { Direction::East }, 2, 1)
    } else if p[2] == min[2] || p[2] == max[2] {
        (if p[2] == min[2] { Direction::North } else { Direction::South }, 0, 1)
    } else if p[1] == min[1] || p[1] == max[1] {
        (if p[1] == min[1] { Direction::Down } else { Direction::Up }, 0, 2)
    } else {
        return None;
    };
    Some((side, rel(a), rel(b)))
}

/// The SPS the block at `start` belongs to, if it forms one, reading blocks through `part`.
pub fn find(start: [i32; 3], mut part: impl FnMut([i32; 3]) -> Part) -> Option<Sps> {
    let (min, max) = crate::cuboid::walk(start, |p| part(p).shell())?;
    if (0..3).any(|i| max[i] - min[i] + 1 != SIZE) {
        return None;
    }
    let mut ports = Vec::new();
    let mut coils = Vec::new();
    for x in min[0]..=max[0] {
        for y in min[1]..=max[1] {
            for z in min[2]..=max[2] {
                let pos = [x, y, z];
                let here = part(pos);
                match face(min, max, pos) {
                    Some((side, h, v)) => match GRID[h][v] {
                        0 => {}
                        1 if here != Part::Casing => return None,
                        _ if !here.shell() => return None,
                        _ => {
                            if here == Part::Port {
                                ports.push((pos, side));
                            }
                        }
                    },
                    None => match here {
                        Part::Air => {}
                        Part::Coil => coils.push(pos),
                        _ => return None,
                    },
                }
            }
        }
    }
    // Every coil sits right behind a port (`SPSValidator.postcheck`); ports keep their coil.
    let behind = |(p, side): &([i32; 3], Direction)| {
        let n = side.normal();
        [p[0] - n[0], p[1] - n[1], p[2] - n[2]]
    };
    if coils.iter().any(|c| !ports.iter().any(|p| behind(p) == *c)) {
        return None;
    }
    ports.retain(|p| coils.contains(&behind(p)));
    // Ports without a coil still take and give chemicals; keep them all, coils first.
    Some(Sps { min, ports: ports_with_all(min, max, &mut part, ports) })
}

/// The coil-backed ports first, then the shell's other ports.
fn ports_with_all(min: [i32; 3], max: [i32; 3], part: &mut impl FnMut([i32; 3]) -> Part, coiled: Vec<([i32; 3], Direction)>) -> Vec<([i32; 3], Direction)> {
    let mut all = coiled;
    for x in min[0]..=max[0] {
        for y in min[1]..=max[1] {
            for z in min[2]..=max[2] {
                let pos = [x, y, z];
                if let Some((side, ..)) = face(min, max, pos)
                    && part(pos) == Part::Port
                    && !all.iter().any(|(p, _)| *p == pos)
                {
                    all.push((pos, side));
                }
            }
        }
    }
    all
}

/// The SPS's tanks and progress.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub input: u64,
    pub output: u64,
    pub progress: f64,
    pub input_processed: u64,
    /// Energy the coils handed over since the SPS last ran.
    pub received: u64,
    /// What it received the last time it ran, for the click.
    pub last_received: u64,
}

const KEY: &str = "sps";

impl State {
    pub fn read(data: &Compound) -> Self {
        let Some(Tag::Compound(c)) = data.get(&KEY.into()) else { return Self::default() };
        let long = |k: &str| match c.get(&k.into()) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            Some(Tag::Int(v)) => (*v).max(0) as u64,
            _ => 0,
        };
        State {
            input: long("input"),
            output: long("output"),
            progress: crate::heat::double(c, "progress").unwrap_or(0.0),
            input_processed: long("input_processed"),
            received: long("received"),
            last_received: long("last_received"),
        }
    }

    /// Every key: the patch is merged into the keeper's data.
    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        for (k, v) in [
            ("input", self.input),
            ("output", self.output),
            ("input_processed", self.input_processed),
            ("received", self.received),
            ("last_received", self.last_received),
        ] {
            c.insert(k.into(), Tag::Long(v.min(i64::MAX as u64) as i64));
        }
        crate::heat::put_double(&mut c, "progress", self.progress);
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
    }

    /// `canOperate`: polonium in, room for antimatter.
    pub fn can_operate(&self) -> bool {
        self.input > 0 && self.output < OUTPUT_CAPACITY
    }

    /// `process`: takes up to `operations` mB of polonium and makes the antimatter it completes;
    /// none when the antimatter wouldn't fit. How much polonium it took.
    fn process(&mut self, operations: u64) -> u64 {
        if operations == 0 || self.input == 0 {
            return 0;
        }
        let taken = operations.min(self.input);
        let mut total = self.input_processed + taken;
        if total >= INPUT_PER_ANTIMATTER {
            let made = total / INPUT_PER_ANTIMATTER;
            if self.output + made > OUTPUT_CAPACITY {
                return 0;
            }
            self.output += made;
            total %= INPUT_PER_ANTIMATTER;
        }
        self.input -= taken;
        self.input_processed = total;
        taken
    }

    /// One tick of the SPS (`SPSMultiblockData.tick`) with the energy received since the last.
    pub fn run(&mut self) {
        let received = std::mem::take(&mut self.received);
        self.last_received = received;
        if !self.can_operate() || received == 0 {
            return;
        }
        let needed = (INPUT_PER_ANTIMATTER - self.input_processed) + INPUT_PER_ANTIMATTER * (OUTPUT_CAPACITY - self.output - 1);
        let processable = received as f64 / ENERGY_PER_INPUT as f64;
        if processable + self.progress >= needed as f64 {
            self.process(needed);
            self.progress = 0.0;
        } else {
            self.progress += processable;
            let to_process = self.progress.floor() as u64;
            let done = self.process(to_process);
            if done < to_process {
                self.progress -= (to_process - done) as f64;
            }
            self.progress %= 1.0;
        }
    }
}

struct Keys {
    casing: BlockKey,
    port: BlockKey,
    glass: BlockKey,
    coil: BlockKey,
    air: [BlockKey; 3],
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn part_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Part {
    let Some(keys) = KEYS.get() else { return Part::Unknown };
    match level.block(host, pos) {
        None => Part::Unknown,
        Some(k) if k == keys.casing => Part::Casing,
        Some(k) if k == keys.port => Part::Port,
        Some(k) if k == keys.glass => Part::Glass,
        Some(k) if k == keys.coil => Part::Coil,
        Some(k) if keys.air.contains(&k) => Part::Air,
        Some(_) => Part::Other,
    }
}

type Found = HashMap<(LevelRef, [i32; 3]), (i64, Option<Sps>)>;
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

/// The SPS the block at `pos` is part of, if formed (kept for a second, forgotten when a block
/// breaks).
pub fn sps_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Sps> {
    let now = level.game_time(host).unwrap_or(0);
    if let Some((at, found)) = FOUND.lock().unwrap().get_or_insert_with(HashMap::new).get(&(level, pos)).cloned()
        && now >= at
        && now - at < 20
    {
        return found;
    }
    let found = find(pos, |p| part_at(host, level, p));
    let mut cache = FOUND.lock().unwrap();
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() > 4096 {
        map.clear();
    }
    map.insert((level, pos), (now, found.clone()));
    found
}

pub fn forget() {
    if let Some(map) = FOUND.lock().unwrap().as_mut() {
        map.clear();
    }
}

fn open(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<(Sps, mod_api::BlockEntityRef, State)> {
    let sps = sps_at(&*host, level, pos)?;
    let keeper = host.block_entity(level, sps.keeper())?;
    let data = keeper.data(&*host).unwrap_or_default();
    Some((sps, keeper, State::read(&data)))
}

fn save(host: &mut dyn ServerHost, keeper: mod_api::BlockEntityRef, state: &State) -> bool {
    keeper.merge_data(host, state.write()).is_ok()
}

/// Whether the port at `pos` gives out (its `active` state).
fn is_output(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    level.block_property(host, pos, "active").as_deref() == Some("true")
}

/// The SPS's chemicals as a port reaches them: polonium in on input, antimatter out on output.
struct Port {
    at: BlockSide,
}

impl ChemicalHandler for Port {
    fn tanks(&self, _: &mut dyn ServerHost) -> usize {
        2
    }
    fn contents(&self, host: &mut dyn ServerHost, tank: usize) -> Option<ChemicalStack> {
        let (_, _, s) = open(host, self.at.level, self.at.pos)?;
        match tank {
            0 if s.input > 0 => Some(ChemicalStack { id: POLONIUM.into(), amount: s.input }),
            1 if s.output > 0 => Some(ChemicalStack { id: ANTIMATTER.into(), amount: s.output }),
            _ => None,
        }
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: &str, amount: u64) -> u64 {
        let level = self.at.level;
        if chemical != POLONIUM || is_output(&*host, level, self.at.pos) {
            return 0;
        }
        let Some((_, keeper, mut s)) = open(host, level, self.at.pos) else { return 0 };
        let went = amount.min(INPUT_CAPACITY.saturating_sub(s.input));
        if went == 0 {
            return 0;
        }
        s.input += went;
        if save(host, keeper, &s) { went } else { 0 }
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let level = self.at.level;
        if chemical.is_some_and(|c| c != ANTIMATTER) || !is_output(&*host, level, self.at.pos) {
            return None;
        }
        let (_, keeper, mut s) = open(host, level, self.at.pos)?;
        let came = amount.min(s.output);
        if came == 0 {
            return None;
        }
        s.output -= came;
        save(host, keeper, &s).then(|| ChemicalStack { id: ANTIMATTER.into(), amount: came })
    }
}

/// Casing and ports: their block entity, the ports' tick and the click.
struct SpsBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for SpsBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        say(host, player, event.click.pos)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        say(host, player, event.click.pos)
    }
}

/// Says what the SPS holds, where Mekanism's screen shows it.
fn say(host: &mut dyn ServerHost, player: mod_api::PlayerRef, pos: [i32; 3]) -> Option<InteractionResult> {
    let level = player.level(&*host)?;
    let (_, _, s) = open(host, level, pos)?;
    let json = format!(
        "[{{\"translate\":\"sps.mekanism.sps\",\"color\":\"gray\"}},\": \",{{\"translate\":\"generic.mekanism.stored.mb\",\"with\":[{{\"translate\":\"chemical.mekanism.polonium\"}},\"{} / {}\"]}},\", \",{{\"translate\":\"generic.mekanism.stored.mb\",\"with\":[{{\"translate\":\"chemical.mekanism.antimatter\"}},\"{} / {}\"]}},\", \",{{\"translate\":\"sps.mekanism.energy_input\",\"with\":[\"{} J\"]}}]",
        s.input, INPUT_CAPACITY, s.output, OUTPUT_CAPACITY, s.last_received
    );
    crate::configurator::actionbar(host, player, &json);
    Some(InteractionResult::Success)
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for SpsBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = event.block == "mekanism:sps_port";
    }

    /// A port with a coil behind it hands its energy to the SPS while it can run
    /// (`TileEntitySPSPort.onUpdateServer`); an output port pushes antimatter out; the first
    /// port runs the SPS.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let Some((sps, keeper, mut s)) = open(host, level, pos) else { return };
        let before = s.clone();
        let index = sps.ports.iter().position(|(p, _)| *p == pos);
        let coiled = find_coiled(&sps, host, level);
        let stored = crate::power::energy_of(&event.entity.nbt);
        if stored > 0 && s.can_operate() && index.is_some_and(|i| i < coiled) {
            s.received = s.received.saturating_add(stored as u64);
            crate::power::set_energy(&mut event.entity.nbt, 0);
        }
        if index == Some(0) {
            s.run();
        }
        if s.output > 0 && is_output(&*host, level, pos)
            && let Some((_, side)) = sps.ports.iter().find(|(p, _)| *p == pos)
        {
            let mut tank = crate::chemical::ChemicalTank::new(OUTPUT_CAPACITY);
            tank.insert(ANTIMATTER, s.output, false);
            crate::transfer::emit_chemical(host, level, pos, &[*side], &mut tank, OUTPUT_CAPACITY);
            s.output = tank.amount;
        }
        if s != before {
            save(host, keeper, &s);
        }
    }
}

/// How many of `sps.ports` (the first ones) have a coil behind them.
fn find_coiled(sps: &Sps, host: &dyn Host, level: LevelRef) -> usize {
    sps.ports
        .iter()
        .take_while(|(p, side)| {
            let n = side.normal();
            part_at(host, level, [p[0] - n[0], p[1] - n[1], p[2] - n[2]]) == Part::Coil
        })
        .count()
}

/// A sneaking configurator click in a configurating mode on an SPS port: switches it between
/// input and output and says the new mode (`TileEntitySPSPort.onSneakRightClick`).
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let keys = KEYS.get()?;
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    if level.block(&*host, pos)? != keys.port || player.entity().is_shift_key_down(&*host) != Some(true) {
        return None;
    }
    let output = !is_output(&*host, level, pos);
    host.set_block_property(pos, "active", if output { "true" } else { "false" });
    let (key, color) = if output { ("boolean.mekanism.output", "#FF5555") } else { ("boolean.mekanism.input", "#75FF89") };
    crate::configurator::actionbar(
        host,
        player,
        &format!("{{\"translate\":\"sps.mekanism.port_mode\",\"color\":\"gray\",\"with\":[{{\"translate\":\"{key}\",\"color\":\"{color}\"}}]}}"),
    );
    Some(InteractionResult::Success)
}

pub fn register(r: &mut dyn Registrar) {
    let casing = r.block_key("mekanism:sps_casing");
    let port = r.block_key("mekanism:sps_port");
    let glass = r.block_key("mekanism:structural_glass");
    let coil = r.block_key("mekanism:supercharged_coil");
    let air = [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")];
    let _ = KEYS.set(Keys { casing, port, glass, coil, air });
    r.block_energy(
        &port,
        ModEnergyBuffer { capacity: PORT_BUFFER, max_insert: PORT_BUFFER, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() },
    );
    for name in ["sps_casing", "sps_port"] {
        let id = format!("mekanism:{name}");
        let kind = r.block_entity_type(name).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, SpsBlock).expect("mekanism sps type");
        if name == "sps_port" {
            r.block_entity_capability(&CHEMICAL, &kind, crate::transfer::always(|at| Box::new(Port { at }) as Box<dyn ChemicalHandler>));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An SPS from `min` with ports in the middle of the west and east faces, coils behind them.
    fn world(min: [i32; 3]) -> HashMap<[i32; 3], Part> {
        let max = [min[0] + 6, min[1] + 6, min[2] + 6];
        let mut w = HashMap::new();
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    let p = [x, y, z];
                    let part = match face(min, max, p) {
                        Some((_, h, v)) => match GRID[h][v] {
                            0 => Part::Air,
                            _ => Part::Casing,
                        },
                        None => Part::Air,
                    };
                    w.insert(p, part);
                }
            }
        }
        w.insert([min[0], min[1] + 3, min[2] + 3], Part::Port);
        w.insert([min[0] + 1, min[1] + 3, min[2] + 3], Part::Coil);
        w.insert([max[0], min[1] + 3, min[2] + 3], Part::Port);
        w.insert([max[0] - 1, min[1] + 3, min[2] + 3], Part::Coil);
        w
    }

    fn look(w: &HashMap<[i32; 3], Part>) -> impl FnMut([i32; 3]) -> Part + '_ {
        |p| w.get(&p).copied().unwrap_or(Part::Air)
    }

    #[test]
    fn an_sps_is_mekanisms_seven_cube_with_coils_behind_ports() {
        let w = world([0, 0, 0]);
        let sps = find([0, 3, 3], look(&w)).expect("forms");
        assert_eq!(sps.min, [0, 0, 0]);
        assert_eq!(sps.keeper(), [0, 0, 3]);
        assert_eq!(sps.ports.len(), 2);
        assert_eq!(find([3, 0, 3], look(&w)).map(|s| s.min), Some([0, 0, 0]));
        // Glass in the middle of a face is fine; on its ring it isn't.
        let mut w2 = w.clone();
        w2.insert([3, 3, 0], Part::Glass);
        assert!(find([0, 3, 3], look(&w2)).is_some());
        w2.insert([1, 1, 0], Part::Glass);
        assert_eq!(find([0, 3, 3], look(&w2)), None);
        // A coil not behind a port.
        let mut w3 = w.clone();
        w3.insert([3, 3, 3], Part::Coil);
        assert_eq!(find([0, 3, 3], look(&w3)), None);
        // A block inside.
        let mut w4 = w;
        w4.insert([3, 3, 3], Part::Other);
        assert_eq!(find([0, 3, 3], look(&w4)), None);
    }

    #[test]
    fn a_million_joules_process_a_millibucket_and_a_thousand_make_antimatter() {
        let mut s = State { input: 2_000, ..State::default() };
        s.received = 500_000;
        s.run();
        assert_eq!((s.input, s.input_processed, s.output), (2_000, 0, 0));
        assert!((s.progress - 0.5).abs() < 1e-9);
        s.received = 1_500_000_000;
        s.run();
        assert_eq!((s.input, s.input_processed, s.output), (500, 500, 1));
        assert!((s.progress - 0.5).abs() < 1e-9);
        assert_eq!(s.last_received, 1_500_000_000);
        // No energy is taken while it can't run.
        let mut full = State { input: 10, output: OUTPUT_CAPACITY, ..State::default() };
        assert!(!full.can_operate());
        full.received = 5_000_000;
        full.run();
        assert_eq!(full.input, 10);
        assert_eq!(State::read(&s.write()), s);
    }
}
