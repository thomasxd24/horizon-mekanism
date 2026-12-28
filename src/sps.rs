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
//! plain click on its casing or a port opens its screen. Its effects (core, orbs, bolts) are
//! `sps_render.rs`'s.

use crate::entity_data::EntityData;
use crate::chemical::ChemicalStack;
use crate::transfer::ChemicalHandler;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, Direction, Host, InteractionResult, LevelRef, LevelSide,
    ModEnergyBuffer, Registrar, ServerHost, Tag, Transaction, UseItemOnEvent,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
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
pub fn input_per_antimatter() -> u64 {
    crate::config::general::SPS_INPUT_PER_ANTIMATTER.get() as u64
}
/// `spsEnergyPerInput`: joules per mB of polonium.
pub fn energy_per_input() -> u64 {
    crate::config::general::SPS_ENERGY_PER_INPUT.get() as u64
}
/// `getMaxInputGas`: twice the input per antimatter.
pub fn input_capacity() -> u64 {
    input_per_antimatter() * 2
}
/// `spsOutputTankCapacity`.
pub fn output_capacity() -> u64 {
    crate::config::general::SPS_OUTPUT_TANK_CAPACITY.get() as u64
}
/// `MekanismConfig.storage.spsPort`.
pub fn port_buffer() -> i32 {
    crate::energy::clamp_i32(crate::config::storage::SPS_PORT.get())
}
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
    /// What it received the last time it ran, for the screen.
    pub last_received: u64,
    /// The polonium it processed the last time it ran (`lastProcessed`), for the screen.
    pub last_processed: f64,
    /// Each port's coil level this tick (`CoilData.laserLevel`), by its index in `Sps::ports`.
    pub coils: Vec<i32>,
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
            last_processed: crate::heat::double(c, "last_processed").unwrap_or(0.0),
            coils: match c.get(&"coils".into()) {
                Some(Tag::IntArray(v)) => v.clone(),
                _ => Vec::new(),
            },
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
        crate::heat::put_double(&mut c, "last_processed", self.last_processed);
        c.insert("coils".into(), Tag::IntArray(self.coils.clone()));
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
    }

    /// `canOperate`: polonium in, room for antimatter.
    pub fn can_operate(&self) -> bool {
        self.input > 0 && self.output < output_capacity()
    }

    /// `process`: takes up to `operations` mB of polonium and makes the antimatter it completes;
    /// none when the antimatter wouldn't fit. How much polonium it took.
    fn process(&mut self, operations: u64) -> u64 {
        if operations == 0 || self.input == 0 {
            return 0;
        }
        let taken = operations.min(self.input);
        let mut total = self.input_processed + taken;
        if total >= input_per_antimatter() {
            let made = total / input_per_antimatter();
            if self.output + made > output_capacity() {
                return 0;
            }
            self.output += made;
            total %= input_per_antimatter();
        }
        self.input -= taken;
        self.input_processed = total;
        taken
    }

    /// One tick of the SPS (`SPSMultiblockData.tick`) with the energy received since the last.
    pub fn run(&mut self) {
        let received = std::mem::take(&mut self.received);
        self.last_received = received;
        self.last_processed = 0.0;
        if !self.can_operate() || received == 0 {
            return;
        }
        // Saturating: a smaller option may have left more behind than it now allows.
        let needed = input_per_antimatter().saturating_sub(self.input_processed).saturating_add(input_per_antimatter().saturating_mul(output_capacity() - self.output - 1));
        let processable = received as f64 / energy_per_input() as f64;
        if processable + self.progress >= needed as f64 {
            self.last_processed = self.process(needed) as f64;
            self.progress = 0.0;
        } else {
            let mut processed = processable;
            self.progress += processable;
            let to_process = self.progress.floor() as u64;
            let done = self.process(to_process);
            if done < to_process {
                self.progress -= (to_process - done) as f64;
                processed -= (to_process - done) as f64;
            }
            self.progress %= 1.0;
            self.last_processed = processed;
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

/// `SPSMultiblockData.kill`: what is inside a running SPS takes `received / 1000` of SPS damage;
/// a pig, mooshroom, villager or creeper that lives through it takes lightning's effect without a
/// bolt (`thunderHit` with a visual-only bolt, its fire ticks put back: it turns as lightning
/// turns it) and the players within 15 blocks get `mekanism:sps_experiment`.
fn kill(host: &mut dyn ServerHost, level: LevelRef, sps: &Sps, received: u64) {
    let (min, max) = death_zone(sps);
    let damage = received as f32 / 1_000.0;
    for e in level.entities_in(&*host, min, max).unwrap_or_default() {
        if e.hurt(host, "mekanism:sps", damage, None, None) != Some(true) || e.is_alive(&*host) != Some(true) {
            continue;
        }
        let Some(kind) = e.kind(&*host).map(|k| k.id(&*host)) else { continue };
        if !host.entity_type_in_tag(&kind, "mekanism:valid_sps_experiment") {
            continue;
        }
        // `entity.thunderHit(world, bolt)` with `setRemainingFireTicks` after; `Some(false)`:
        // `onEntityStruckByLightning` cancelled it, so no experiment.
        // Mekanism's bolt has no damage (`setDamage(0)`): `struck` takes the hit's 5 off.
        STRUCK.store(true, Ordering::Relaxed);
        let hit = e.thunder_hit(host, false);
        STRUCK.store(false, Ordering::Relaxed);
        if hit != Some(true) {
            continue;
        }
        let lo = [min[0] - 15.0, min[1] - 15.0, min[2] - 15.0];
        let hi = [max[0] + 15.0, max[1] + 15.0, max[2] + 15.0];
        let near = level.entities_in(&*host, lo, hi).unwrap_or_default();
        let mut players = Vec::new();
        for p in near {
            if let Some(u) = p.uuid(host)
                && host.player(u).is_some()
            {
                players.push(u);
            }
        }
        for p in players {
            crate::advancements::fire_entity(host, p, "mekanism:sps_experiment", &kind);
        }
    }
}

/// While [`kill`] strikes an entity. The hit and its damage hook run within that call.
static STRUCK: AtomicBool = AtomicBool::new(false);

/// Whether the lightning damage now coming in is the SPS's, whose bolt has none.
pub fn struck(source: &str) -> bool {
    source == "minecraft:lightning_bolt" && STRUCK.load(Ordering::Relaxed)
}

/// The air inside the shell (`deathZone`).
pub fn death_zone(sps: &Sps) -> ([f64; 3], [f64; 3]) {
    let min = sps.min.map(|v| f64::from(v + 1));
    let max = sps.min.map(|v| f64::from(v + SIZE - 1));
    (min, max)
}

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
    keeper.merge(host, state.write()).is_ok()
}

/// The gauge dropper on tank `index` of the SPS at `pos`: polonium in, antimatter out.
pub fn gauge(host: &mut dyn ServerHost, at: (LevelRef, [i32; 3]), index: u8, offer: Option<(&str, bool)>, edit: crate::dropper::Edit<'_>) -> Option<bool> {
    let (_, keeper, mut s) = open(host, at.0, at.1)?;
    let (id, amount, capacity) = match index {
        0 => (POLONIUM, &mut s.input, input_capacity()),
        1 => (ANTIMATTER, &mut s.output, output_capacity()),
        _ => return None,
    };
    let changed = crate::dropper::on_fixed(id, amount, capacity, false, index == 0 && offer == Some((POLONIUM, false)), edit);
    Some(changed && save(host, keeper, &s))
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
        let went = amount.min(input_capacity().saturating_sub(s.input));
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

impl crate::transfer::ChemicalPermissions for Port {
    fn can_extract(&self, host: &mut dyn ServerHost, tank: usize) -> bool {
        let level = self.at.level;
        tank == 1 && is_output(&*host, level, self.at.pos) && open(host, level, self.at.pos).is_some()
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
        let level = player.level(&*host)?;
        sps_at(&*host, level, event.click.pos)?;
        // Any item opens the screen, as an empty hand does.
        Some(InteractionResult::TryWithEmptyHand)
    }

    /// A formed SPS's casing or port opens its screen (`GuiSPS`).
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        if sps_at(&*host, level, event.click.pos).is_some() { None } else { Some(InteractionResult::Pass) }
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for SpsBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// A port with a coil behind it hands its energy to the SPS while it can run
    /// (`TileEntitySPSPort.onUpdateServer`); an output port pushes antimatter out; the first
    /// port runs the SPS.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let mut restored = false;
        if crate::mb_cache::due(host, level, "sps", pos, &event.entity.nbt)
            && let Some(s) = sps_at(&*host, level, pos)
        {
            let max = [s.min[0] + 6, s.min[1] + 6, s.min[2] + 6];
            restored = crate::mb_cache::restore(host, level, "sps", s.min, max, s.keeper(), pos, &mut event.entity.nbt);
        }
        let is_port = KEYS.get().is_some_and(|k| level.block(&*host, pos) == Some(k.port));
        if !is_port {
            // A casing only fills its screen's data, while someone looks.
            if !restored {
                *event.reply = mod_api::BlockEntityTickReply::Unchanged;
            }
            if crate::mb_screen::viewed(host.dimension(), pos) && let Some((_, _, s)) = open(host, level, pos) {
                show(&s, event);
            }
            // A keeper of an SPS that broke stops showing its effects.
            if event.entity.nbt.contains_key(&crate::sps_render::KEY.into())
                && level.game_time(&*host).unwrap_or(0) % 20 == 0
                && sps_at(&*host, level, pos).is_none_or(|s| s.keeper() != pos)
            {
                event.entity.nbt.remove(&crate::sps_render::KEY.into());
                host.block_entity_sync(pos);
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
            // A casing left playing by an SPS that broke or stopped falls silent.
            if crate::machine_sound::flagged(&event.entity.nbt) && level.game_time(&*host).unwrap_or(0) % 20 == 0 {
                let still = open(host, level, pos).is_some_and(|(sps, _, s)| s.last_processed > 0.0 && sound_spots(&sps).contains(&pos));
                if !still && crate::machine_sound::set_flag_in(&mut event.entity.nbt, false) {
                    host.block_entity_sync(pos);
                    *event.reply = mod_api::BlockEntityTickReply::Changed;
                }
            }
            return;
        }
        let opened = open(host, level, pos);
        // `SPSMultiblockData.getMultiblockRedstoneLevel`: the polonium tank's fill.
        let signal = opened.as_ref().map_or(0, |(_, _, s)| crate::comparator::from_contents(u128::from(s.input), u128::from(input_capacity())));
        crate::comparator::report(host, level, pos, signal);
        let Some((sps, keeper, mut s)) = opened else { return };
        crate::sparkle::seen(host, level, sps.min, sps.min.map(|v| v + SIZE - 1), pos);
        let before = s.clone();
        let index = sps.ports.iter().position(|(p, _)| *p == pos);
        let coiled = find_coiled(&sps, host, level);
        let stored = crate::power::energy_of(&event.entity.nbt);
        if stored > 0 && s.can_operate() && let Some(i) = index.filter(|i| *i < coiled) {
            s.received = s.received.saturating_add(stored as u64);
            crate::power::set_energy(&mut event.entity.nbt, 0);
            if s.coils.len() <= i {
                s.coils.resize(i + 1, 0);
            }
            s.coils[i] = s.coils[i].saturating_add(crate::sps_render::coil_level(stored));
        }
        if index == Some(0) {
            let could_operate = s.can_operate();
            // `SyncableCoilData.tick`: this tick's levels are shown, and start again.
            let levels = std::mem::take(&mut s.coils);
            s.run();
            show_fx(host, &sps, keeper, &s, &levels);
            // Two casings hum while it processes (`handlesSound`, `lastProcessed > 0`).
            for spot in sound_spots(&sps) {
                crate::machine_sound::set_flag(host, level, spot, s.last_processed > 0.0);
            }
            // One tick in twenty by chance (`nextInt() % TICKS_PER_SECOND == 0`).
            if s.last_received > 0 && could_operate && level.with_random(host, |r| mod_api::RandomSource::next_int(r) % 20 == 0) == Some(true) {
                kill(host, level, &sps, s.last_received);
            }
        }
        if s.output > 0 && is_output(&*host, level, pos)
            && let Some((_, side)) = sps.ports.iter().find(|(p, _)| *p == pos)
        {
            let mut tank = crate::chemical::ChemicalTank::new(output_capacity());
            tank.insert(ANTIMATTER, s.output, false);
            crate::transfer::emit_chemical(host, level, pos, &[*side], &mut tank, output_capacity());
            s.output = tank.amount;
        }
        if s != before {
            save(host, keeper, &s);
        }
        if crate::mb_screen::viewed(host.dimension(), pos) {
            show(&s, event);
        }
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let mut tag = Compound::new();
        crate::machine_sound::copy_flag(&event.entity.nbt, &mut tag);
        if let Some(fx) = event.entity.nbt.get(&crate::sps_render::KEY.into()) {
            tag.insert(crate::sps_render::KEY.into(), fx.clone());
        }
        Some(tag)
    }

    /// The keeper draws the SPS's effects (`RenderSPS`).
    fn block_entity_submit(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        if let Some(fx) = crate::sps_render::Fx::read(&event.entity.nbt) {
            crate::sps_render::submit(event.pos, fx, event.draw.game_time());
        }
    }

    fn block_entity_render_bounding_box(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntityRenderBoundingBoxEvent<'_>) {
        if event.entity.nbt.contains_key(&crate::sps_render::KEY.into()) {
            *event.bounds = [0.0, 0.0, -3.0, 7.0, 7.0, 4.0];
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen { width: 176.0, height: 182.0, slots: Vec::new(), inventory_y: 100.0, inventory_x: 8.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        for (r, t) in [(IN_GAUGE, &v.input), (OUT_GAUGE, &v.output)] {
            if crate::mb_screen::inside(event.at, r) {
                event.lines.push(if t.kind == 0 {
                    crate::mb_screen::tr(host, "gui.mekanism.empty", &[])
                } else {
                    format!("{}: {} mB", t.name(host), crate::mb_screen::format(t.amount))
                });
            }
        }
        if crate::mb_screen::inside(event.at, PROGRESS_BAR) {
            event.lines.push(crate::mb_screen::tr(host, "gui.mekanism.progress", &[&format!("{:.0}%", v.progress * 100.0)]));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        let [ox, oy] = event.origin;
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 182.0], &[], |_| crate::gui::SlotKind::Normal, [8.0, 100.0]);
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        v.input.gauge(draw, at(IN_GAUGE), v.input.tint);
        crate::gui::tank(0);
        v.output.gauge(draw, at(OUT_GAUGE), v.output.tint);
        crate::gui::tank(1);
        let active = v.processed > 0.0;
        let state = tr(if active { "boolean.mekanism.active" } else { "chemical_mode.mekanism.idle" }, &[]);
        let mut lines = vec![tr("status.mekanism.format", &[&state])];
        if active {
            lines.push(tr("sps.mekanism.energy_input", &[&crate::mb_screen::joules(v.energy)]));
            lines.push(tr("gui.mekanism.process_rate_mb", &[&format!("{}", (v.processed / input_per_antimatter() as f64 * 1000.0).round() / 1000.0)]));
        }
        crate::mb_screen::inner_screen(draw, at([27.0, 17.0, 122.0, 60.0]), &lines, 0.75);
        // `GuiDynamicHorizontalRateBar`, purple.
        let bar = at(PROGRESS_BAR);
        draw.fill(bar, 0xFF_3C_2D_4A);
        let w = (v.progress.clamp(0.0, 1.0) * f64::from(bar[2] - 2.0)) as f32;
        draw.fill([bar[0] + 1.0, bar[1] + 1.0, w, bar[3] - 2.0], 0xFF_64_1E_AA);
        // `GuiSPS`: the title at y 6, the inventory label 2 lower than vanilla's.
        crate::gui::title(draw, event.origin, &tr("sps.mekanism.sps", &[]), [0.0, 176.0], 6.0);
        crate::gui::inventory_label(draw, event.origin, &tr("container.inventory", &[]), [8.0, 182.0 - 94.0 + 2.0]);
    }
}

const IN_GAUGE: [f32; 4] = [7.0, 17.0, 18.0, 60.0];
const OUT_GAUGE: [f32; 4] = [151.0, 17.0, 18.0, 60.0];
const PROGRESS_BAR: [f32; 4] = [7.0, 79.0, 160.0, 8.0];
/// Menu data: energy received last tick (four slots), polonium processed and progress
/// (thousandths, two slots each), then the polonium and antimatter tanks.
pub const DATA: usize = 8 + 2 * crate::mb_screen::TANK;

pub struct Shown {
    pub energy: u64,
    pub processed: f64,
    pub progress: f64,
    pub input: crate::mb_screen::Tank,
    pub output: crate::mb_screen::Tank,
}

impl Shown {
    pub fn read(d: &[i32]) -> Option<Self> {
        if d.len() < DATA {
            return None;
        }
        let t = crate::mb_screen::TANK;
        let thousandths = |i: usize| crate::machine::join_data(d[i], d[i + 1]) as f64 / 1000.0;
        Some(Shown {
            energy: crate::mb_screen::join64(&d[0..4]),
            processed: thousandths(4),
            progress: thousandths(6),
            input: crate::mb_screen::Tank::read(&d[8..8 + t])?,
            output: crate::mb_screen::Tank::read(&d[8 + t..8 + 2 * t])?,
        })
    }
}

/// The screen's data for `s` (`getScaledProgress`: processed polonium and progress over 1,000).
pub fn values(s: &State) -> Vec<i32> {
    let mut v = crate::mb_screen::split64(s.last_received).to_vec();
    v.extend(crate::machine::split_data((s.last_processed * 1000.0).round() as i64));
    let scaled = (s.input_processed as f64 + s.progress) / input_per_antimatter() as f64;
    v.extend(crate::machine::split_data((scaled * 1000.0).round() as i64));
    let tank = |id: &str, amount: u64, capacity: u64| crate::mb_screen::Tank {
        kind: if amount > 0 { 2 } else { 0 },
        amount,
        capacity,
        tint: crate::chemical::tint(id),
        id: id.to_owned(),
    };
    v.extend(tank(POLONIUM, s.input, input_capacity()).write());
    v.extend(tank(ANTIMATTER, s.output, output_capacity()).write());
    v
}

fn show(s: &State, event: &mut BlockEntityTickEvent<'_>) {
    let v = values(s);
    if event.entity.data.len() < DATA {
        event.entity.data.resize(DATA, 0);
    }
    if event.entity.data[..DATA] != v[..] {
        event.entity.data[..DATA].copy_from_slice(&v);
        *event.reply = mod_api::BlockEntityTickReply::Changed;
    }
}

/// Hands the keeper what its effects show (`RenderSPS`), when that changed, and resyncs it.
fn show_fx(host: &mut dyn ServerHost, sps: &Sps, keeper: mod_api::BlockEntityRef, s: &State, levels: &[i32]) {
    let k = sps.keeper();
    let coils = levels
        .iter()
        .enumerate()
        .filter(|(_, l)| **l > 0)
        .filter_map(|(i, l)| {
            let (p, side) = sps.ports.get(i)?;
            let d = Direction::ALL.iter().position(|x| x == side)? as i32;
            Some([p[0] - k[0], p[1] - k[1], p[2] - k[2], d, *l])
        })
        .collect();
    let fx = crate::sps_render::Fx { processed: s.last_processed, received: s.last_received, coils };
    let data = keeper.data(&*host).unwrap_or_default();
    if crate::sps_render::Fx::read(&data).as_ref() == Some(&fx) {
        return;
    }
    let mut patch = Compound::new();
    patch.insert(crate::sps_render::KEY.into(), Tag::Compound(fx.write()));
    if keeper.merge(host, patch).is_ok() {
        host.block_entity_sync(k);
    }
}

/// The casings that play the SPS's sound (`SPSMultiblockData.handlesSound`: the minimum
/// corner moved 3 along x, and the maximum moved back 3).
fn sound_spots(sps: &Sps) -> [[i32; 3]; 2] {
    let m = sps.min;
    [[m[0] + 3, m[1], m[2]], [m[0] + SIZE - 4, m[1] + SIZE - 1, m[2] + SIZE - 1]]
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
    crate::mb_cache::add_family("sps", vec![casing], &[KEY], |h, l, p| sps_at(h, l, p).map(|s| s.keeper()));
    let _ = KEYS.set(Keys { casing, port, glass, coil, air });
    r.block_energy(
        &port,
        ModEnergyBuffer { capacity: port_buffer(), max_insert: port_buffer(), max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() },
    );
    for (name, block) in [("sps_casing", casing), ("sps_port", port)] {
        let id = format!("mekanism:{name}");
        // Horizon menus have at least one slot; the screen leaves it out, so nothing reaches it.
        r.block_container(&block, mod_api::ModContainer { slots: 1, menu: Some("mekanism:sps".to_owned()), ..Default::default() });
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, SpsBlock).expect("mekanism sps type");
        crate::config::ber_range(r, &kind);
        crate::machine_sound::attach(r, &kind, &id);
        if name == "sps_port" {
            crate::transfer::provide_chemical(r, &kind, |_| true, |at| Port { at });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_death_zone_is_the_air_inside_the_shell() {
        let sps = Sps { min: [10, 60, -4], ports: vec![] };
        assert_eq!(death_zone(&sps), ([11.0, 61.0, -3.0], [16.0, 66.0, 2.0]));
    }

    #[test]
    fn the_screen_shows_what_was_processed_and_the_progress() {
        let mut s = State { input: 2_000, received: 2_500_000, ..Default::default() };
        s.run();
        // 2.5 mB of polonium for 2.5 MJ: two processed now, half kept as progress.
        assert!((s.last_processed - 2.5).abs() < 1e-9);
        let v = Shown::read(&values(&s)).unwrap();
        assert_eq!(v.energy, 2_500_000);
        assert!((v.processed - 2.5).abs() < 1e-9);
        assert!((v.progress - 0.0025).abs() < 1e-3);
        assert_eq!((v.input.amount, v.input.capacity, v.output.kind), (1_998, input_capacity(), 0));
        // Nothing received: idle.
        s.run();
        assert_eq!(s.last_processed, 0.0);
    }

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
        let mut full = State { input: 10, output: output_capacity(), ..State::default() };
        assert!(!full.can_operate());
        full.received = 5_000_000;
        full.run();
        assert_eq!(full.input, 10);
        assert_eq!(State::read(&s.write()), s);
    }
}
