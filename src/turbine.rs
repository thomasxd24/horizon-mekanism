//! The industrial turbine (`TurbineValidator`, `TurbineMultiblockData`, `TileEntityTurbineRotor`,
//! `BlockTurbineRotor`): a cuboid that turns steam into energy and water.
//!
//! Shape: a cuboid of turbine casing with valves, vents and structural glass in its walls, odd in
//! length and width (5 to 17) and 3 to 18 high. Inside: a column of turbine rotors in the middle
//! from the floor up, a rotational complex on top of them, a full layer of pressure dispersers
//! around the complex, electromagnetic coils touching one another and the block over the
//! complex, saturating condensers above the dispersers, and air. Vents sit at or above the
//! disperser layer. The rotors need blades: a click with a turbine blade adds one (two a rotor,
//! filling from the bottom), a click with an empty hand takes the top one back.
//!
//! Each tick it takes `min(steam, max flow) × steam ÷ capacity` mB of steam, the max flow being
//! the least of 1,280 mB per disperser per block of the rotor section and 32,000 mB per vent.
//! At a flow ratio of at least 10 % plus 1.5 % per blade it makes that ratio of its top
//! production, 143 J per coil (at most seven coils count); condensers turn up to 64,000 mB of
//! the used steam each into water, given out of the vents. Valves take steam and give energy,
//! pushing it out of their faces. Everything is kept in the casing at the lowest corner; a plain
//! click on a casing, valve or vent says what it holds, where Mekanism opens a screen.

use crate::entity_data::EntityData;
use crate::chemical::ChemicalStack;
use crate::cuboid::{self, Cell, Cuboid};
use crate::transfer::ChemicalHandler;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockKey, BlockSide, Compound, Direction, EnergyHandler, Host, InteractionResult, ItemKey,
    LevelRef, LevelSide, Registrar, ServerHost, Tag, Transaction, UseItemOnEvent, ENERGY,
};
use std::collections::{HashSet, VecDeque};
use std::sync::OnceLock;

/// `TurbineValidator.MAX_BASE`: the largest odd length and width.
pub const MAX_BASE: i32 = 17;
/// `TurbineValidator.MAX_BLADES`.
pub const MAX_BLADES: u32 = 28;
/// `turbineBladesPerCoil`.
const BLADES_PER_COIL: u32 = 4;
/// `turbineEnergyPerCoil`: `⌈1000 ÷ (28 ÷ 4)⌉`.
pub const ENERGY_PER_COIL: u64 = 143;
/// `turbineDisperserChemicalFlow`, `turbineVentChemicalFlow`, `condenserRate`.
const DISPERSER_FLOW: f64 = 1_280.0;
const VENT_FLOW: f64 = 32_000.0;
pub const CONDENSER_RATE: u64 = 64_000;
/// `turbineChemicalPerTank`, `turbineEnergyCapacityPerVolume`.
pub const STEAM_PER_BLOCK: u64 = 64_000;
pub const ENERGY_PER_BLOCK: u64 = 100;
/// `MIN_FLOW_ROTATION_RATIO`, `EXTRA_RATIO_PER_BLADE`.
const MIN_FLOW: f64 = 0.1;
const FLOW_PER_BLADE: f64 = 0.015;
const STEAM: &str = "mekanism:steam";
const KEY: &str = "turbine";

/// What a block inside a turbine is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inner {
    Disperser,
    Rotor(u32),
    Complex,
    Coil,
    Condenser,
    Air,
}

/// A formed turbine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turbine {
    pub cuboid: Cuboid,
    pub blades: u32,
    pub coils: u32,
    pub condensers: u32,
    /// Its walls' vents, with the face each is in.
    pub vents: Vec<([i32; 3], Direction)>,
    /// Blocks of the rotor section: length × width × rotors.
    pub lower_volume: u64,
}

impl Turbine {
    fn size(&self, i: usize) -> i64 {
        i64::from(self.cuboid.max[i] - self.cuboid.min[i] + 1)
    }
    pub fn steam_capacity(&self) -> u64 {
        self.lower_volume * STEAM_PER_BLOCK
    }
    pub fn energy_capacity(&self) -> u64 {
        self.cuboid.volume() * ENERGY_PER_BLOCK
    }
    /// `getDispersers`: the disperser layer.
    pub fn dispersers(&self) -> u64 {
        ((self.size(0) - 2) * (self.size(2) - 2) - 1) as u64
    }
    /// `getMaxFlowRateDouble`.
    pub fn max_flow(&self) -> f64 {
        (self.lower_volume as f64 * self.dispersers() as f64 * DISPERSER_FLOW).min(self.vents.len() as f64 * VENT_FLOW)
    }
    /// `getMaxProduction`: coils past what the blades can turn don't count.
    pub fn max_production(&self) -> u64 {
        u64::from(self.coils.min(MAX_BLADES / BLADES_PER_COIL)) * ENERGY_PER_COIL
    }
    /// `getMaxWaterOutput`, also the vents' tank.
    pub fn water_capacity(&self) -> u64 {
        u64::from(self.condensers) * CONDENSER_RATE
    }
    /// `minFlowRateForSpin`.
    pub fn min_flow_ratio(&self) -> f64 {
        MIN_FLOW + f64::from(self.blades) * FLOW_PER_BLADE
    }
}

/// What the corner draws (`RenderIndustrialTurbine`): the steam filling the inside from the floor
/// as many blocks up as the rotor section is tall (`lowerVolume` over the footprint).
pub fn layers(t: &Turbine, s: &State) -> Vec<crate::mb_render::Layer> {
    let (length, width) = (t.size(0), t.size(2));
    let height = (t.lower_volume as i64 / (length * width).max(1)) as i32;
    let size = [length as i32 - 2, height, width as i32 - 2];
    crate::mb_render::Layer::of([1, 1, 1], size, Some(STEAM), true, s.steam, t.steam_capacity()).into_iter().collect()
}

/// Checks the inside of `cuboid` as `TurbineValidator.postcheck` does, with `inner` telling what
/// is inside and `vent` whether a wall block is a vent.
pub fn shape(cuboid: Cuboid, mut inner: impl FnMut([i32; 3]) -> Inner, mut vent: impl FnMut([i32; 3]) -> bool) -> Option<Turbine> {
    let (min, max) = (cuboid.min, cuboid.max);
    let (length, width) = (max[0] - min[0] + 1, max[2] - min[2] + 1);
    if length % 2 != 1 || width % 2 != 1 || length < 5 || width < 5 || length > MAX_BASE || width > MAX_BASE {
        return None;
    }
    let (cx, cz) = (min[0] + (length - 1) / 2, min[2] + (width - 1) / 2);
    let mut complex = None;
    let mut rotors = HashSet::new();
    let mut dispersers = HashSet::new();
    let mut coils = HashSet::new();
    let mut condensers = Vec::new();
    let mut blades_at = std::collections::HashMap::new();
    for p in cuboid.inside() {
        match inner(p) {
            Inner::Complex => {
                if complex.is_some() || p[0] != cx || p[2] != cz {
                    return None;
                }
                complex = Some(p);
            }
            Inner::Rotor(b) => {
                if p[0] != cx || p[2] != cz {
                    return None;
                }
                rotors.insert(p);
                blades_at.insert(p, b);
            }
            Inner::Disperser => {
                dispersers.insert(p);
            }
            Inner::Coil => {
                coils.insert(p);
            }
            Inner::Condenser => condensers.push(p),
            Inner::Air => {}
        }
    }
    let complex = complex?;
    let height = complex[1] - min[1] + 1;
    if (length.min(width) - 3) / 2 < height / 4 || coils.is_empty() || dispersers.is_empty() {
        return None;
    }
    // A full disperser layer around the complex, and no other dispersers.
    for x in min[0] + 1..max[0] {
        for z in min[2] + 1..max[2] {
            if (x, z) != (cx, cz) && !dispersers.remove(&[x, complex[1], z]) {
                return None;
            }
        }
    }
    if !dispersers.is_empty() || condensers.iter().any(|c| c[1] <= complex[1]) {
        return None;
    }
    // Rotors all the way down from the complex, none elsewhere, and some blades on them.
    let mut blades = 0;
    let mut turbine_height = 0;
    for y in (min[1] + 1..complex[1]).rev() {
        let p = [cx, y, cz];
        if !rotors.remove(&p) {
            return None;
        }
        turbine_height += 1;
        blades += blades_at[&p];
    }
    if !rotors.is_empty() || blades == 0 {
        return None;
    }
    // Coils touching one another from the block over the complex.
    let first = [complex[0], complex[1] + 1, complex[2]];
    let mut seen = HashSet::new();
    if coils.contains(&first) {
        seen.insert(first);
        let mut queue = VecDeque::from([first]);
        while let Some(p) = queue.pop_front() {
            for d in Direction::ALL {
                let n = d.normal();
                let q = [p[0] + n[0], p[1] + n[1], p[2] + n[2]];
                if coils.contains(&q) && seen.insert(q) {
                    queue.push_back(q);
                }
            }
        }
    }
    if seen.len() < coils.len() {
        return None;
    }
    // Vents, none below the disperser layer.
    let mut vents = Vec::new();
    for x in min[0]..=max[0] {
        for y in min[1]..=max[1] {
            for z in min[2]..=max[2] {
                let p = [x, y, z];
                if let Some(side) = cuboid.side(p)
                    && vent(p)
                {
                    if y < complex[1] {
                        return None;
                    }
                    vents.push((p, side));
                }
            }
        }
    }
    if vents.is_empty() {
        return None;
    }
    Some(Turbine {
        cuboid,
        blades,
        coils: coils.len() as u32,
        condensers: condensers.len() as u32,
        vents,
        lower_volume: (i64::from(length) * i64::from(width) * i64::from(turbine_height)) as u64,
    })
}

/// The turbine's tanks and buffer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub steam: u64,
    pub water: u64,
    pub energy: u64,
    /// Steam used and energy made the last tick, for the click.
    pub flow: u64,
    pub production: u64,
    /// Steam the valves took since the last tick (`steamInputJournal`), and what the last
    /// tick saw of it (`lastSteamInput`).
    pub input: u64,
    pub last_input: u64,
}

impl State {
    pub fn read(data: &Compound) -> Self {
        let Some(Tag::Compound(c)) = data.get(&KEY.into()) else { return Self::default() };
        let long = |k: &str| match c.get(&k.into()) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            _ => 0,
        };
        State {
            steam: long("steam"),
            water: long("water"),
            energy: long("energy"),
            flow: long("flow"),
            production: long("production"),
            input: long("input"),
            last_input: long("last_input"),
        }
    }

    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        let values = [
            ("steam", self.steam),
            ("water", self.water),
            ("energy", self.energy),
            ("flow", self.flow),
            ("production", self.production),
            ("input", self.input),
            ("last_input", self.last_input),
        ];
        for (k, v) in values {
            c.insert(k.into(), Tag::Long(v.min(i64::MAX as u64) as i64));
        }
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
    }

    /// One tick (`TurbineMultiblockData.tick`): uses steam, makes energy and water. Nothing
    /// changes when the water would not fit.
    pub fn run(&mut self, turbine: &Turbine) {
        self.last_input = std::mem::take(&mut self.input);
        self.flow = 0;
        self.production = 0;
        if self.steam == 0 {
            return;
        }
        let max_flow = turbine.max_flow();
        let filled = self.steam as f64 / turbine.steam_capacity() as f64;
        let to_process = (self.steam as f64).min(max_flow) * filled;
        if to_process < 1.0 {
            return;
        }
        let flow = (to_process as u64).min(self.steam);
        let water = flow.min(turbine.water_capacity());
        if water > 0 && self.water + water > turbine.water_capacity() {
            return;
        }
        let ratio = to_process / max_flow;
        if ratio >= turbine.min_flow_ratio() {
            let made = (turbine.max_production() as f64 * ratio) as u64;
            let went = made.min(turbine.energy_capacity().saturating_sub(self.energy));
            self.energy += went;
            self.production = made;
        }
        self.steam -= flow;
        self.water += water;
        self.flow = flow;
    }
}

struct Keys {
    casing: BlockKey,
    valve: BlockKey,
    vent: BlockKey,
    glass: BlockKey,
    disperser: BlockKey,
    rotor: BlockKey,
    complex: BlockKey,
    coil: BlockKey,
    condenser: BlockKey,
    air: [BlockKey; 3],
    blade: ItemKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn cell_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Cell {
    let Some(k) = KEYS.get() else { return Cell::Unknown };
    match level.block(host, pos) {
        None => Cell::Unknown,
        Some(b) if b == k.casing => Cell::Frame,
        Some(b) if b == k.valve || b == k.vent || b == k.glass => Cell::Face,
        Some(b) if [k.disperser, k.rotor, k.complex, k.coil, k.condenser].contains(&b) => Cell::Inner,
        Some(b) if k.air.contains(&b) => Cell::Air,
        Some(_) => Cell::Other,
    }
}

fn blades_of(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> u32 {
    let data = host.block_entity(level, pos).and_then(|be| be.data(host)).unwrap_or_default();
    match data.get(&"blades".into()) {
        Some(Tag::Int(b)) => (*b).clamp(0, 2) as u32,
        _ => 0,
    }
}

/// The turbine the block at `pos` is part of, if formed.
pub fn turbine_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Turbine> {
    let k = KEYS.get()?;
    let cuboid = cuboid::cached("turbine", host, level, pos, |p| cell_at(host, level, p))?;
    shape(
        cuboid,
        |p| match level.block(host, p) {
            Some(b) if b == k.disperser => Inner::Disperser,
            Some(b) if b == k.rotor => Inner::Rotor(blades_of(host, level, p)),
            Some(b) if b == k.complex => Inner::Complex,
            Some(b) if b == k.coil => Inner::Coil,
            Some(b) if b == k.condenser => Inner::Condenser,
            _ => Inner::Air,
        },
        |p| level.block(host, p) == Some(k.vent),
    )
}

fn open(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<(Turbine, mod_api::BlockEntityRef, State)> {
    let turbine = turbine_at(&*host, level, pos)?;
    let corner = host.block_entity(level, turbine.cuboid.min)?;
    let data = corner.data(&*host).unwrap_or_default();
    Some((turbine, corner, State::read(&data)))
}

fn save(host: &mut dyn ServerHost, corner: mod_api::BlockEntityRef, state: &State) -> bool {
    corner.merge(host, state.write()).is_ok()
}

/// The gauge dropper on the steam tank of the turbine at `pos`.
pub fn gauge(host: &mut dyn ServerHost, at: (LevelRef, [i32; 3]), _: u8, offer: Option<(&str, bool)>, edit: crate::dropper::Edit<'_>) -> Option<bool> {
    let (turbine, corner, mut s) = open(host, at.0, at.1)?;
    let changed = crate::dropper::on_fixed(STEAM, &mut s.steam, turbine.steam_capacity(), false, offer == Some((STEAM, false)), edit);
    Some(changed && save(host, corner, &s))
}

/// Valves take steam.
struct Steam {
    at: BlockSide,
}

impl ChemicalHandler for Steam {
    fn tanks(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn contents(&self, host: &mut dyn ServerHost, _: usize) -> Option<ChemicalStack> {
        let (_, _, s) = open(host, self.at.level, self.at.pos)?;
        (s.steam > 0).then(|| ChemicalStack { id: STEAM.into(), amount: s.steam })
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: &str, amount: u64) -> u64 {
        if chemical != STEAM {
            return 0;
        }
        let Some((turbine, corner, mut s)) = open(host, self.at.level, self.at.pos) else { return 0 };
        let went = amount.min(turbine.steam_capacity().saturating_sub(s.steam));
        if went == 0 {
            return 0;
        }
        s.steam += went;
        s.input += went;
        if save(host, corner, &s) { went } else { 0 }
    }
    fn extract(&self, _: &mut dyn ServerHost, _: &Transaction, _: Option<&str>, _: u64) -> Option<ChemicalStack> {
        None
    }
}

/// Steam only goes in.
impl crate::transfer::ChemicalPermissions for Steam {}

/// Valves give energy.
struct Power {
    at: BlockSide,
}

impl EnergyHandler for Power {
    fn amount(&self, host: &mut dyn ServerHost) -> u32 {
        open(host, self.at.level, self.at.pos).map_or(0, |(_, _, s)| s.energy.min(u64::from(u32::MAX)) as u32)
    }
    fn capacity(&self, host: &mut dyn ServerHost) -> u32 {
        turbine_at(&*host, self.at.level, self.at.pos).map_or(0, |t| t.energy_capacity().min(u64::from(u32::MAX)) as u32)
    }
    fn insert(&self, _: &mut dyn ServerHost, _: &Transaction, _: u32) -> u32 {
        0
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, amount: u32) -> u32 {
        let Some((_, corner, mut s)) = open(host, self.at.level, self.at.pos) else { return 0 };
        let came = u64::from(amount).min(s.energy);
        if came == 0 {
            return 0;
        }
        s.energy -= came;
        if save(host, corner, &s) { came as u32 } else { 0 }
    }
}

struct TurbineBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for TurbineBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        turbine_at(&*host, level, event.click.pos)?;
        // Any item opens the screen, as an empty hand does.
        Some(InteractionResult::TryWithEmptyHand)
    }

    /// A formed turbine's casing, valve or vent opens its screen (`GuiIndustrialTurbine`).
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        if turbine_at(&*host, level, event.click.pos).is_some() { None } else { Some(InteractionResult::Pass) }
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for TurbineBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// The casing at the lowest corner runs the turbine, gives water out of the vents and
    /// energy out of the valves. It reads and writes its own data through the tick.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        if crate::mb_screen::viewed(host.dimension(), pos) || crate::mb_page::viewed(host.dimension(), pos) {
            show(host, level, pos, event);
        }
        if KEYS.get().is_some_and(|k| level.block(&*host, pos) == Some(k.valve)) {
            // `TurbineMultiblockData.getMultiblockRedstoneLevel`: the steam tank's fill.
            let signal = open(host, level, pos).map_or(0, |(t, _, s)| crate::comparator::from_contents(u128::from(s.steam), u128::from(t.steam_capacity())));
            crate::comparator::report(host, level, pos, signal);
        }
        if KEYS.get().is_none_or(|k| level.block(&*host, pos) != Some(k.casing)) {
            return;
        }
        let part = |p: [i32; 3]| matches!(cell_at(&*host, level, p), Cell::Frame | Cell::Face);
        if part([pos[0] - 1, pos[1], pos[2]]) || part([pos[0], pos[1] - 1, pos[2]]) || part([pos[0], pos[1], pos[2] - 1]) {
            if stop_rotors(host, level, &mut event.entity.nbt) {
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
            return;
        }
        let Some(turbine) = turbine_at(&*host, level, pos) else {
            // No turbine any more: no steam to draw.
            let stopped = stop_rotors(host, level, &mut event.entity.nbt);
            if crate::mb_render::write(&mut event.entity.nbt, &[]) || stopped {
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
            return;
        };
        if turbine.cuboid.min != pos {
            return;
        }
        crate::sparkle::seen(host, level, turbine.cuboid.min, turbine.cuboid.max, pos);
        let mut s = State::read(&event.entity.nbt);
        let before = s.clone();
        s.run(&turbine);
        if crate::mb_render::write(&mut event.entity.nbt, &layers(&turbine, &s)) {
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        // The rotors' spin follows the flow ratio (`clientFlowRatio`), sent on a change.
        let ratio = blade_ratio(s.flow, turbine.max_flow(), turbine.min_flow_ratio());
        let sent = match event.entity.nbt.get(&"sent_ratio".into()) {
            Some(Tag::Int(v)) => *v,
            _ => -1,
        };
        // A turbine of an older version has no `shaft` yet: its rotors don't know their corner.
        if ratio != sent || xyz(&event.entity.nbt, "shaft").is_none() {
            let (x, z) = ((turbine.cuboid.min[0] + turbine.cuboid.max[0]) / 2, (turbine.cuboid.min[2] + turbine.cuboid.max[2]) / 2);
            let shaft = [x, turbine.cuboid.min[1] + 1, z];
            send_ratio(host, level, shaft, ratio, &[turbine.cuboid.min, turbine.cuboid.max].concat());
            event.entity.nbt.insert("shaft".into(), Tag::IntArray(shaft.to_vec()));
            event.entity.nbt.insert("sent_ratio".into(), Tag::Int(ratio));
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        if s.water > 0 {
            let mut tank = crate::tanks::FluidTank::new(turbine.water_capacity().min(u64::from(u32::MAX)) as u32);
            tank.insert("minecraft:water", s.water.min(u64::from(u32::MAX)) as u32, false);
            for (vent, side) in &turbine.vents {
                crate::transfer::emit_fluid(host, level, *vent, &[*side], &mut tank, u32::MAX);
            }
            s.water = u64::from(tank.amount);
        }
        if s.energy > 0 {
            let valves: Vec<([i32; 3], Direction)> = cuboid_faces(&turbine.cuboid)
                .filter(|p| KEYS.get().is_some_and(|k| level.block(&*host, *p) == Some(k.valve)))
                .filter_map(|p| Some((p, turbine.cuboid.side(p)?)))
                .collect();
            for (valve, side) in valves {
                let left = s.energy.min(i64::MAX as u64) as i64;
                let moved = crate::power::push(host, level, valve, &[side], left, left);
                s.energy -= moved.max(0) as u64;
            }
        }
        if s != before {
            for (k, v) in s.write().iter() {
                event.entity.nbt.insert(k.clone(), v.clone());
            }
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        Some(crate::mb_render::update_tag(&event.entity.nbt))
    }

    /// The steam in the rotor section (`RenderIndustrialTurbine`), drawn by the corner.
    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        crate::mb_render::submit(host, &event.entity.nbt, &mut *event.draw);
    }

    fn block_entity_render_bounding_box(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntityRenderBoundingBoxEvent<'_>) {
        if let Some(b) = crate::mb_render::render_box(&event.entity.nbt, []) {
            *event.bounds = b;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen { width: WIDTH, height: 166.0, slots: Vec::new(), inventory_y: 84.0, inventory_x: 15.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::mb_screen::inside(event.at, STAT_TAB).then_some(crate::mb_page::BUTTON + crate::mb_page::TURBINE_STATS as i32)
    }

    /// The stats tab (`GuiTurbineTab`, `TurbineTab.STAT`).
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        crate::mb_page::press(host, event.context.player, event.context.pos, event.context.id);
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let j = crate::mb_screen::joules;
        if crate::mb_screen::inside(event.at, STAT_TAB) {
            event.lines.push(tr("turbine.mekanismgenerators.stats", &[]));
        } else if crate::mb_screen::inside(event.at, ENERGY_TAB) {
            event.lines.extend(energy_lines(host, &v));
        } else if crate::mb_screen::inside(event.at, GAUGE) {
            event.lines.push(if v.steam.kind == 0 { tr("gui.mekanism.empty", &[]) } else { format!("{}: {} mB", v.steam.name(host), crate::mb_screen::format(v.steam.amount)) });
        } else if crate::mb_screen::inside(event.at, POWER_BAR) {
            event.lines.push(format!("{} / {}", j(v.energy), j(v.energy_capacity)));
        } else if crate::mb_screen::inside(event.at, RATE_BAR) {
            event.lines.push(tr("turbine.mekanismgenerators.steam_input", &[&crate::mb_screen::format(v.input)]));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let Some(v) = Shown::read(event.data) else { return };
        let [ox, oy] = event.origin;
        crate::gui::background(&mut *event.draw, event.origin, [WIDTH, 166.0], &[], |_| crate::gui::SlotKind::Normal, [15.0, 84.0]);
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let f = crate::mb_screen::format;
        // The page tab (`GuiTabElementType`, -26, 6) and `GuiEnergyTab` (-26, 137), both left.
        crate::gui::side_tab(draw, at(STAT_TAB), true, crate::gui::tab_color::PLAIN, "mekanism:button/stats");
        crate::gui::energy_tab(draw, at(ENERGY_TAB));
        v.steam.gauge(draw, at(GAUGE), v.steam.tint);
        crate::gui::tank(0);
        let fill = if v.energy_capacity == 0 { 0.0 } else { (v.energy as f64 / v.energy_capacity as f64) as f32 };
        crate::gui::power_bar(draw, at(POWER_BAR), fill);
        let r = at(RATE_BAR);
        draw.fill(r, 0xFF_37_37_37);
        // `lastSteamInput` against the most the dispersers and vents pass.
        let level = if v.max_flow == 0 { 0.0 } else { (v.input as f64 / v.max_flow as f64).min(1.0) };
        let h = (level * f64::from(r[3] - 2.0)) as f32;
        draw.fill([r[0] + 1.0, r[1] + r[3] - 1.0 - h, r[2] - 2.0, h], 0xFF_FF_6A_00);
        let lines = vec![
            tr("turbine.mekanismgenerators.production_amount", &[&format!("{}/t", crate::mb_screen::joules(v.production))]),
            tr("turbine.mekanismgenerators.flow_rate", &[&f(v.flow), &format!("{:.0}", v.ratio * 100.0)]),
            tr("turbine.mekanismgenerators.flow_ratio_required", &[&format!("{:.0}", v.min_ratio * 100.0)]),
            tr("turbine.mekanismgenerators.capacity", &[&f(v.steam.capacity)]),
            tr("turbine.mekanismgenerators.stats.max_flow", &[&f(v.max_flow)]),
        ];
        crate::mb_screen::inner_screen(draw, at([50.0, 13.0, 126.0, 60.0]), &lines, 0.7);
        // `GuiIndustrialTurbine`: the title at y 5, the inventory label at (15, 74).
        crate::gui::title(draw, event.origin, &tr("turbine.mekanismgenerators.industrial_turbine", &[]), [0.0, WIDTH], 5.0);
        crate::gui::inventory_label(draw, event.origin, &tr("container.inventory", &[]), [15.0, 74.0]);
    }
}

/// The screen (`GuiIndustrialTurbine`), 190 wide: steam gauge, flow bar, energy bar.
const WIDTH: f32 = 190.0;
const GAUGE: [f32; 4] = [6.0, 13.0, 34.0, 56.0];
const RATE_BAR: [f32; 4] = [40.0, 13.0, 8.0, 60.0];
const POWER_BAR: [f32; 4] = [178.0, 13.0, 6.0, 58.0];
/// The stats tab (`GuiTurbineTab`, -26, 6) and the energy tab (`GuiEnergyTab`, -26, 137).
const STAT_TAB: [f32; 4] = [-26.0, 6.0, 26.0, 26.0];
const ENERGY_TAB: [f32; 4] = [-26.0, 137.0, 26.0, 26.0];

/// The stats screen (`GuiTurbineStats`).
pub static STATS_PAGE: crate::mb_page::Page = crate::mb_page::Page {
    id: "mekanismgenerators:turbine_stats",
    title: "turbine.mekanismgenerators.stats",
    size: [WIDTH, 166.0],
    draw: draw_stats,
    tooltip: |host, at, data, lines| {
        if crate::mb_screen::inside(at, STAT_TAB) {
            lines.push(crate::mb_screen::tr(host, "tab.mekanism.main", &[]));
        } else if crate::mb_screen::inside(at, ENERGY_TAB)
            && let Some(v) = Shown::read(data)
        {
            lines.extend(energy_lines(host, &v));
        }
    },
    click: |at, _| crate::mb_screen::inside(at, STAT_TAB).then_some(crate::mb_page::MAIN),
    formed: |host, level, pos| turbine_at(host, level, pos).is_some(),
};

/// `GuiEnergyTab`'s lines on both screens.
fn energy_lines(host: &dyn mod_api::ClientHost, v: &Shown) -> [String; 2] {
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    let j = crate::mb_screen::joules;
    [tr("gui.mekanism.storing", &[&format!("{} / {}", j(v.energy), j(v.energy_capacity))]), tr("gui.mekanismgenerators.producing.amount", &[&j(v.production)])]
}

/// `GuiTurbineStats.extractLabels`, and its tabs.
fn draw_stats(host: &dyn mod_api::ClientHost, draw: &mut dyn mod_api::DrawContext, [ox, oy]: [f32; 2], data: &[i32]) {
    let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, &format!("turbine.mekanismgenerators.stats{k}"), a);
    crate::gui::side_tab(draw, at(STAT_TAB), true, crate::gui::tab_color::PLAIN, "mekanism:transmission/chemicals");
    crate::gui::energy_tab(draw, at(ENERGY_TAB));
    crate::gui::title(draw, [ox, oy], &tr("", &[]), [0.0, WIDTH], 6.0);
    let Some(s) = Stats::read(data) else { return };
    let limiting = tr(".limiting", &[]);
    let lim = |on: bool| if on { limiting.as_str() } else { "" };
    let [dl, vl, bl, cl] = s.limits();
    let heading = 0xFF_20_20_80;
    let rows: [(f32, f32, String, u32); 9] = [
        (0.0, 26.0, tr(".tank_volume", &[&s.lower_volume.to_string()]), crate::gui::TEXT),
        (0.0, 40.0, tr(".steam_flow", &[]), heading),
        (4.0, 49.0, tr(".dispersers", &[&s.dispersers.to_string(), lim(dl)]), crate::gui::TEXT),
        (4.0, 58.0, tr(".vents", &[&s.vents.to_string(), lim(vl)]), crate::gui::TEXT),
        (0.0, 72.0, tr(".production", &[]), heading),
        (4.0, 81.0, tr(".blades", &[&s.blades.to_string(), lim(bl)]), crate::gui::TEXT),
        (4.0, 90.0, tr(".coils", &[&s.coils.to_string(), lim(cl)]), crate::gui::TEXT),
        (0.0, 104.0, tr(".max_production", &[&crate::mb_screen::joules(s.max_production)]), crate::gui::TEXT),
        (0.0, 113.0, tr(".max_water_output", &[&crate::mb_screen::format(s.max_water)]), crate::gui::TEXT),
    ];
    for (x, y, text, colour) in rows {
        draw.text_scaled(&text, [ox + 6.0 + x, oy + y], colour, false, 1.0);
    }
}

/// Menu data after [`DATA`] for the stats page: lower volume, dispersers, vents, blades, coils
/// (one slot each), max production and max water output (four each).
pub const STATS_DATA: usize = 5 + 8;
/// Everything the screen reads: the main page, the stats, then `lastSteamInput` (four).
pub const SCREEN_DATA: usize = DATA + STATS_DATA + 4;

/// The stats page (`GuiTurbineStats`).
#[derive(Debug, PartialEq, Eq)]
pub struct Stats {
    pub lower_volume: u64,
    pub dispersers: u64,
    pub vents: u64,
    pub blades: u32,
    pub coils: u32,
    pub max_production: u64,
    pub max_water: u64,
}

impl Stats {
    fn of(t: &Turbine) -> Self {
        Stats {
            lower_volume: t.lower_volume,
            dispersers: t.dispersers(),
            vents: t.vents.len() as u64,
            blades: t.blades,
            coils: t.coils,
            max_production: t.max_production(),
            max_water: t.water_capacity(),
        }
    }
    fn write(&self) -> Vec<i32> {
        let c = |v: u64| v.min(0x7FFF) as i32;
        let mut d = vec![c(self.lower_volume), c(self.dispersers), c(self.vents), c(u64::from(self.blades)), c(u64::from(self.coils))];
        d.extend(crate::mb_screen::split64(self.max_production));
        d.extend(crate::mb_screen::split64(self.max_water));
        d
    }
    pub fn read(d: &[i32]) -> Option<Self> {
        let d = d.get(DATA..DATA + STATS_DATA)?;
        let u = |k: usize| d[k].max(0) as u64;
        Some(Stats {
            lower_volume: u(0),
            dispersers: u(1),
            vents: u(2),
            blades: u(3) as u32,
            coils: u(4) as u32,
            max_production: crate::mb_screen::join64(&d[5..9]),
            max_water: crate::mb_screen::join64(&d[9..13]),
        })
    }
    /// Which of dispersers, vents, blades and coils is limiting, as `GuiTurbineStats` marks them.
    pub fn limits(&self) -> [bool; 4] {
        let disperser_flow = self.lower_volume as f64 * self.dispersers as f64 * DISPERSER_FLOW;
        let vent_flow = self.vents as f64 * VENT_FLOW;
        let coil_blades = self.coils * BLADES_PER_COIL;
        [disperser_flow < vent_flow, disperser_flow > vent_flow, self.blades < MAX_BLADES && coil_blades > self.blades, coil_blades < self.blades]
    }
}
/// Menu data: energy and its capacity, production, flow, max flow (four slots each, the
/// energy reaching past 2^32), flow ratio and the minimum ratio (thousandths), then the steam.
pub const DATA: usize = 20 + 2 + crate::mb_screen::TANK;

pub struct Shown {
    pub energy: u64,
    pub energy_capacity: u64,
    pub production: u64,
    pub flow: u64,
    pub max_flow: u64,
    pub ratio: f64,
    pub min_ratio: f64,
    pub steam: crate::mb_screen::Tank,
    /// `lastSteamInput`, after the stats.
    pub input: u64,
}

impl Shown {
    pub fn read(d: &[i32]) -> Option<Self> {
        if d.len() < DATA {
            return None;
        }
        let w = |k: usize| crate::mb_screen::join64(&d[4 * k..4 * k + 4]);
        Some(Shown {
            energy: w(0),
            energy_capacity: w(1),
            production: w(2),
            flow: w(3),
            max_flow: w(4),
            ratio: f64::from(d[20]) / 1000.0,
            min_ratio: f64::from(d[21]) / 1000.0,
            steam: crate::mb_screen::Tank::read(&d[22..DATA])?,
            input: d.get(DATA + STATS_DATA..DATA + STATS_DATA + 4).map_or(0, crate::mb_screen::join64),
        })
    }
}

/// Puts what the screen shows in the menu data of the block at `pos`.
fn show(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], event: &mut BlockEntityTickEvent<'_>) {
    let Some(turbine) = turbine_at(&*host, level, pos) else {
        crate::mb_page::close(host, pos);
        return;
    };
    let s = if pos == turbine.cuboid.min {
        State::read(&event.entity.nbt)
    } else {
        State::read(&host.block_entity(level, turbine.cuboid.min).and_then(|e| e.data(&*host)).unwrap_or_default())
    };
    let max_flow = turbine.max_flow();
    let ratio = if max_flow > 0.0 { s.flow as f64 / max_flow } else { 0.0 };
    let mut values = Vec::with_capacity(DATA);
    for v in [s.energy, turbine.energy_capacity(), s.production, s.flow, max_flow as u64] {
        values.extend(crate::mb_screen::split64(v));
    }
    values.push((ratio * 1000.0).round().clamp(0.0, 32_000.0) as i32);
    values.push((turbine.min_flow_ratio() * 1000.0).round().clamp(0.0, 32_000.0) as i32);
    let steam = crate::mb_screen::Tank {
        kind: if s.steam > 0 { 2 } else { 0 },
        amount: s.steam,
        capacity: turbine.steam_capacity(),
        tint: crate::chemical::tint("mekanism:steam"),
        id: "mekanism:steam".to_owned(),
    };
    values.extend(steam.write());
    values.extend(Stats::of(&turbine).write());
    values.extend(crate::mb_screen::split64(s.last_input));
    crate::mb_page::update(host, pos, &values);
    let n = SCREEN_DATA;
    if event.entity.data.len() < n {
        event.entity.data.resize(n, 0);
    }
    if event.entity.data[..n] != values[..] {
        event.entity.data[..n].copy_from_slice(&values);
        *event.reply = mod_api::BlockEntityTickReply::Changed;
    }
}

/// The wall blocks of `cuboid` that sit in one face (not on an edge).
fn cuboid_faces(c: &Cuboid) -> impl Iterator<Item = [i32; 3]> + '_ {
    let (a, b) = (c.min, c.max);
    (a[0]..=b[0]).flat_map(move |x| (a[1]..=b[1]).flat_map(move |y| (a[2]..=b[2]).map(move |z| [x, y, z]))).filter(|p| c.side(*p).is_some())
}

/// A rotor's blades: a click with a turbine blade adds one to the lowest rotor of its run with
/// room (`TileEntityTurbineRotor.addBlade`), a click with an empty hand takes back the top one
/// (`removeBlade`).
struct Rotor;

fn set_blades(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], blades: u32) -> bool {
    let Some(be) = host.block_entity(level, pos) else { return false };
    let mut patch = Compound::new();
    patch.insert("blades".into(), Tag::Int(blades as i32));
    be.merge(host, patch).is_ok()
}

fn is_rotor(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    KEYS.get().is_some_and(|k| level.block(host, pos) == Some(k.rotor))
}

/// The flow ratio (thousandths) the rotor at `pos` was last told, if a turbine told it one.
pub fn rotor_ratio(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<i32> {
    let data = host.block_entity(level, pos)?.data(host)?;
    matches!(data.get(&"corners".into()), Some(Tag::IntArray(v)) if v.len() == 6).then(|| int(&data, "ratio"))
}

/// The position kept under `key`.
fn xyz(nbt: &Compound, key: &str) -> Option<[i32; 3]> {
    match nbt.get(&key.into()) {
        Some(Tag::IntArray(v)) => v.as_slice().try_into().ok(),
        _ => None,
    }
}

/// Gives the rotors of the shaft that starts at `shaft` the flow ratio they spin by and the
/// `corners` of their turbine, lowest then highest (empty: no turbine). Goes on past gaps: a
/// broken shaft has to stop too.
fn send_ratio(host: &mut dyn ServerHost, level: LevelRef, shaft: [i32; 3], ratio: i32, corners: &[i32]) {
    for y in 0..MAX_SHAFT {
        let at = [shaft[0], shaft[1] + y, shaft[2]];
        if is_rotor(&*host, level, at)
            && let Some(be) = host.block_entity(level, at)
        {
            let mut patch = Compound::new();
            patch.insert("ratio".into(), Tag::Int(ratio));
            patch.insert("corners".into(), Tag::IntArray(corners.to_vec()));
            let _ = be.merge(host, patch);
        }
    }
}

/// Stops the rotors of the turbine this corner ran until now; whether there was one.
fn stop_rotors(host: &mut dyn ServerHost, level: LevelRef, nbt: &mut Compound) -> bool {
    let Some(shaft) = xyz(nbt, "shaft") else { return false };
    send_ratio(host, level, shaft, 0, &[]);
    nbt.remove(&"shaft".into());
    nbt.remove(&"sent_ratio".into());
    true
}

/// Where `addBlade` from `pos` puts the blade: down while the rotor below has room, then up to
/// the first with room.
pub fn add_at(mut pos: [i32; 3], mut blades: impl FnMut([i32; 3]) -> Option<u32>) -> Option<[i32; 3]> {
    while let Some(b) = blades([pos[0], pos[1] - 1, pos[2]]) {
        if b >= 2 {
            break;
        }
        pos[1] -= 1;
    }
    loop {
        if blades(pos)? < 2 {
            return Some(pos);
        }
        pos[1] += 1;
    }
}

/// Where `removeBlade` from `pos` takes a blade: up while the rotor above has some, else here,
/// else down.
pub fn remove_at(mut pos: [i32; 3], mut blades: impl FnMut([i32; 3]) -> Option<u32>) -> Option<[i32; 3]> {
    while blades([pos[0], pos[1] + 1, pos[2]]).is_some_and(|b| b > 0) {
        pos[1] += 1;
    }
    loop {
        if blades(pos)? > 0 {
            return Some(pos);
        }
        pos[1] -= 1;
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for Rotor {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let stack = click.stack?;
        let keys = KEYS.get()?;
        if stack.item() != keys.blade {
            return None;
        }
        let player = host.player(click.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        let level = player.level(&*host)?;
        let at = add_at(click.pos, |p| is_rotor(&*host, level, p).then(|| blades_of(&*host, level, p)))?;
        let now = blades_of(&*host, level, at);
        if !set_blades(host, level, at, now + 1) {
            return None;
        }
        crate::cuboid::forget();
        if player.is_creative(&*host) != Some(true) {
            let left = stack.count() - 1;
            let slot = match click.hand {
                mod_api::Hand::Main => player.selected_slot(&*host)? as u32,
                _ => 40,
            };
            let _ = player.set_inventory_slot(host, slot, (left > 0).then(|| crate::machine::Stack::with_count(stack, left)));
        }
        Some(InteractionResult::Success)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let keys = KEYS.get()?;
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        let pos = event.click.pos;
        if blades_of(&*host, level, pos) == 0 {
            return None;
        }
        let at = remove_at(pos, |p| is_rotor(&*host, level, p).then(|| blades_of(&*host, level, p)))?;
        let now = blades_of(&*host, level, at);
        if !set_blades(host, level, at, now - 1) {
            return None;
        }
        crate::cuboid::forget();
        let _ = player.give_stack(host, mod_api::ItemStack::of(keys.blade));
        Some(InteractionResult::Success)
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Rotor {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut c = Compound::new();
        c.insert("blades".into(), Tag::Int(0));
        Some(c)
    }

    /// The client sees the blades, the flow ratio and the turbine's corners.
    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let mut tag = Compound::new();
        for k in ["blades", "ratio", "corners"] {
            if let Some(v) = event.entity.nbt.get(&k.into()) {
                tag.insert(k.into(), v.clone());
            }
        }
        Some(tag)
    }

    /// The blades (`RenderTurbineRotor`): Mekanism's model once for each blade, the lower a
    /// quarter of the block up, the upper three quarters, turned on each frame in a turbine.
    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        let nbt = &event.entity.nbt;
        let blades = int(nbt, "blades").clamp(0, 2);
        if blades == 0 {
            return;
        }
        let position = position(host, event.pos);
        let turbine = turbine_of(host, nbt);
        let ratio = if turbine.is_some() { int(nbt, "ratio") } else { 0 };
        let draw = &mut *event.draw;
        let now = draw.animation_time();
        if let Some(light) = turbine.and_then(|corners| turbine_light(host, corners, now)) {
            draw.set_light(light);
        }
        let turned = SPINS.with_borrow_mut(|s| {
            let spin = s.entry(event.pos).or_insert(Spin { turned: [0.0; 2], drawn: now });
            spin.frame(now, ratio, position);
            spin.turned
        });
        BLADES.with_borrow_mut(|model| {
            for b in 0..blades as u32 {
                pose_blades(model, position * 2 + b);
                draw.push();
                draw.translate([0.5, if b == 0 { -1.0 } else { -0.5 }, 0.5]);
                draw.rotate_about([0.0, 1.0, 0.0], turned[b as usize], [0.0; 3]);
                draw.model_part(model, BLADE_SPRITE, 0xFF_FF_FF);
                draw.pop();
            }
        });
    }

    /// `getRenderBoundingBox`: the blades' radius about the rotor. In a turbine Mekanism draws
    /// them within the whole structure's box: here the tilted tips get the same room up and down.
    fn block_entity_render_bounding_box(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntityRenderBoundingBoxEvent<'_>) {
        if int(&event.entity.nbt, "blades") > 0 {
            let r = radius(position(host, event.pos)) as f32;
            let up = if turbine_of(host, &event.entity.nbt).is_some() { r } else { 0.0 };
            *event.bounds = [-r, -up, -r, 1.0 + r, 1.0 + up, 1.0 + r];
        }
    }
}

/// Mekanism's `render/turbine.png`, copied into the block atlas by `tools/convert.py`.
const BLADE_SPRITE: &str = "mekanismgenerators:block/turbine_blades";
/// The most rotors a shaft can have: the tallest turbine's inside.
const MAX_SHAFT: i32 = 16;
/// `RenderTurbineRotor.BASE_SPEED`.
const BASE_SPEED: f32 = 512.0;

/// A rotor's `rotationLower` and `rotationUpper` in degrees, and the animation clock when it was
/// last drawn.
struct Spin {
    turned: [f32; 2],
    drawn: f64,
}

impl Spin {
    /// One frame (`RenderIndustrialTurbine.extractRenderState`): Mekanism turns the blades by the
    /// frame, not by the time it took. The clock stands still while the game is paused or frozen
    /// (`isTickingNormally`), and so do they.
    fn frame(&mut self, now: f64, ratio: i32, position: u32) {
        if now == self.drawn {
            return;
        }
        self.drawn = now;
        let speed = ratio as f32 / 1000.0 * BASE_SPEED;
        for (b, turned) in self.turned.iter_mut().enumerate() {
            *turned = (*turned + speed / (position * 2 + b as u32 + 1) as f32) % 360.0;
        }
    }
}

thread_local! {
    static SPINS: std::cell::RefCell<std::collections::HashMap<[i32; 3], Spin>> = std::cell::RefCell::default();
    static BLADES: std::cell::RefCell<mod_api::ModelPart> = std::cell::RefCell::new(blade_model());
    /// A turbine's light by its lowest corner, and the animation clock when it was read.
    static LIGHTS: std::cell::RefCell<std::collections::HashMap<[i32; 3], (f64, u32)>> = std::cell::RefCell::default();
}

fn int(nbt: &Compound, key: &str) -> i32 {
    match nbt.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

/// `TileEntityTurbineRotor.getPosition` as the client sees it: the rotors right below.
fn position(host: &dyn mod_api::ClientHost, pos: [i32; 3]) -> u32 {
    let (Some(level), Some(k)) = (host.client_session().client_level(), KEYS.get()) else { return 0 };
    let mut below = 0;
    while level.block(host, [pos[0], pos[1] - 1 - below, pos[2]]) == Some(k.rotor) {
        below += 1;
    }
    below as u32
}

/// The corners of the turbine that last gave the rotor its flow, while its lowest one stands
/// (that casing tells the rotors of any other end of the turbine).
fn turbine_of(host: &dyn mod_api::ClientHost, nbt: &Compound) -> Option<[[i32; 3]; 2]> {
    let (level, k) = (host.client_session().client_level()?, KEYS.get()?);
    let Some(Tag::IntArray(v)) = nbt.get(&"corners".into()) else { return None };
    let [min, max] = *v.as_chunks::<3>().0 else { return None };
    (level.block(host, min) == Some(k.casing)).then_some([min, max])
}

/// `MultiblockContentsRenderState.calculateLightCoords`: the most light of each kind inside the
/// frame, block light one more (what the glass has). Adapted: read once a second, not each frame.
fn turbine_light(host: &dyn mod_api::ClientHost, [min, max]: [[i32; 3]; 2], now: f64) -> Option<u32> {
    let level = host.client_session().client_level()?;
    let kept = LIGHTS.with_borrow(|l| l.get(&min).copied());
    if let Some((at, light)) = kept
        && (at..at + 20.0).contains(&now)
    {
        return Some(light);
    }
    let (mut sky, mut block) = (0, 0);
    for x in min[0] + 1..max[0] {
        for y in min[1] + 1..max[1] {
            for z in min[2] + 1..max[2] {
                sky = sky.max(level.brightness(host, mod_api::LightLayer::Sky, [x, y, z]).unwrap_or(0));
                block = block.max(level.brightness(host, mod_api::LightLayer::Block, [x, y, z]).unwrap_or(0));
            }
        }
    }
    let light = light_coords(sky, block);
    LIGHTS.with_borrow_mut(|l| l.insert(min, (now, light)));
    Some(light)
}

/// The light inside a multiblock as `BlockEntityDrawContext::set_light` takes it.
fn light_coords(sky: i32, block: i32) -> u32 {
    let block = if (1..15).contains(&block) { block + 1 } else { block };
    (sky.clamp(0, 15) as u32) << 4 | (block.clamp(0, 15) as u32) << 12
}

/// `TileEntityTurbineRotor.updateRadius`, in blocks.
fn radius(position: u32) -> u32 {
    1 + position / 4
}

/// `ModelTurbine.createLayerDefinition`: four arms, each an extension and a blade, tilted 24°.
fn blade_model() -> mod_api::ModelPart {
    use mod_api::{CubeListBuilder, PartPose};
    const TILT: f32 = 0.418_879;
    /// Texture offset, origin and size of a box.
    type Cube = ([i32; 2], [f32; 3], [f32; 3]);
    const ARMS: [(&str, [f32; 2], Cube, Cube); 4] = [
        ("north", [0.0, TILT], ([0, 9], [-1.0, 0.0, -4.0], [2.0, 1.0, 3.0]), ([0, 0], [-1.5, 0.0, -8.0], [3.0, 1.0, 4.0])),
        ("east", [-TILT, 0.0], ([0, 13], [1.0, 0.0, -1.0], [3.0, 1.0, 2.0]), ([0, 5], [4.0, 0.0, -1.5], [4.0, 1.0, 3.0])),
        ("south", [0.0, -TILT], ([0, 9], [-1.0, 0.0, 1.0], [2.0, 1.0, 3.0]), ([0, 0], [-1.5, 0.0, 4.0], [3.0, 1.0, 4.0])),
        ("west", [TILT, 0.0], ([0, 13], [-4.0, 0.0, -1.0], [3.0, 1.0, 2.0]), ([0, 5], [-8.0, 0.0, -1.5], [4.0, 1.0, 3.0])),
    ];
    let mut mesh = mod_api::MeshDefinition::new();
    let root = mesh.root();
    for (name, [x, z], extension, blade) in ARMS {
        let arm = mesh.add_or_replace_child(root, name, CubeListBuilder::create(), PartPose::offset_and_rotation(0.0, 20.0, 0.0, x, 0.0, z));
        for (part, (tex, origin, size)) in [("extension", extension), ("blade", blade)] {
            mesh.add_or_replace_child(arm, part, CubeListBuilder::create().tex_offs(tex[0], tex[1]).add_box(origin, size), PartPose::ZERO);
        }
    }
    mod_api::LayerDefinition::create(mesh, 16, 16).bake_root()
}

/// `ModelTurbine.setupAnim`: blade `index` up the shaft is turned 5° a blade, and its arms reach
/// 2 pixels a blade further out.
fn pose_blades(model: &mut mod_api::ModelPart, index: u32) {
    model.reset_all_poses();
    let i = index as f32;
    model.offset_rotation([0.0, (5.0 * i).to_radians(), 0.0]);
    let (long, wide, out) = (i * 0.5, i * 0.5 / 16.0, 2.0 * i);
    for (arm, pos, scale) in [
        ("west", [out, 0.0, 0.0], [long, 0.0, wide]),
        ("east", [-out, 0.0, 0.0], [long, 0.0, wide]),
        ("north", [0.0, 0.0, out], [wide, 0.0, long]),
        ("south", [0.0, 0.0, -out], [wide, 0.0, long]),
    ] {
        if let Some(blade) = model.get_child_mut(arm).and_then(|a| a.get_child_mut("blade")) {
            blade.offset_pos(pos);
            blade.offset_scale(scale);
        }
    }
}

/// The flow ratio in thousandths (`clientFlowRatio`, sent past `FLOW_RATIO_UPDATE_THRESHOLD`):
/// none unless it is past the least that spins the turbine.
pub fn blade_ratio(flow: u64, max_flow: f64, min_ratio: f64) -> i32 {
    let ratio = if max_flow <= 0.0 { 0.0 } else { flow as f64 / max_flow };
    if ratio > min_ratio { (ratio.min(1.0) * 1000.0).round() as i32 } else { 0 }
}

pub fn register(r: &mut dyn Registrar) {
    let g = |r: &mut dyn Registrar, n: &str| r.block_key(&format!("mekanismgenerators:{n}"));
    crate::cuboid::register_pattern("turbine", g(r, "turbine_casing"));
    let keys = Keys {
        casing: g(r, "turbine_casing"),
        valve: g(r, "turbine_valve"),
        vent: g(r, "turbine_vent"),
        glass: r.block_key("mekanism:structural_glass"),
        disperser: r.block_key("mekanism:pressure_disperser"),
        rotor: g(r, "turbine_rotor"),
        complex: g(r, "rotational_complex"),
        coil: g(r, "electromagnetic_coil"),
        condenser: g(r, "saturating_condenser"),
        air: [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")],
        blade: r.item_key("mekanismgenerators:turbine_blade"),
    };
    let _ = KEYS.set(keys);
    for name in ["turbine_casing", "turbine_valve", "turbine_vent"] {
        let id = format!("mekanismgenerators:{name}");
        let block = r.block_key(&id);
        // Horizon menus have at least one slot; the screen leaves it out, so nothing reaches it.
        r.block_container(&block, mod_api::ModContainer { slots: 1, menu: Some("mekanismgenerators:industrial_turbine".to_owned()), ..Default::default() });
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, TurbineBlock).expect("mekanism turbine type");
        crate::config::ber_range(r, &kind);
        if name == "turbine_valve" {
            crate::transfer::provide_chemical(r, &kind, |_| true, |at| Steam { at });
            r.block_entity_capability_offer(&ENERGY, &kind, crate::transfer::always(|at| Box::new(Power { at }) as Box<dyn EnergyHandler>));
        }
    }
    let kind = r.block_entity_type(&crate::mek_id("turbine_rotor")).blocks(&["mekanismgenerators:turbine_rotor"]).build();
    r.block_entity_part(&kind, Rotor).expect("mekanism turbine rotor type");
    crate::config::ber_range(r, &kind);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn blades_spin_with_the_flow_by_the_frame() {
        assert_eq!(blade_ratio(500, 1000.0, 0.13), 500);
        assert_eq!(blade_ratio(130, 1000.0, 0.13), 0);
        assert_eq!(blade_ratio(5, 0.0, 0.1), 0);
        assert_eq!(blade_ratio(2000, 1000.0, 0.1), 1000);
        let mut spin = Spin { turned: [0.0; 2], drawn: 0.0 };
        spin.frame(0.0, 1000, 0);
        assert_eq!(spin.turned, [0.0; 2], "a paused clock");
        spin.frame(0.3, 1000, 0);
        assert_eq!(spin.turned, [512.0 - 360.0, 256.0]);
        spin.frame(0.6, 0, 0);
        assert_eq!(spin.turned, [152.0, 256.0], "no flow");
        let mut third = Spin { turned: [0.0; 2], drawn: 0.0 };
        third.frame(0.3, 500, 3);
        assert_eq!(third.turned, [256.0 / 7.0, 32.0]);
    }

    #[test]
    fn blades_reach_two_pixels_further_a_blade() {
        assert_eq!([light_coords(15, 0), light_coords(0, 14), light_coords(3, 15)], [0xF0, 0xF000, 0xF030]);
        let mut model = blade_model();
        for index in [5, 0, 1, 27] {
            pose_blades(&mut model, index);
            assert!((model.y_rot.to_degrees() - 5.0 * index as f32).abs() < 1e-3);
            for (arm, axis, sign) in [("north", 2, -1.0), ("south", 2, 1.0), ("west", 0, -1.0), ("east", 0, 1.0)] {
                let part = model.get_child(arm).unwrap();
                assert_eq!((part.y, part.children().count()), (20.0, 2));
                let blade = part.get_child("blade").unwrap();
                let (pos, scale) = ([blade.x, blade.y, blade.z], [blade.x_scale, blade.y_scale, blade.z_scale]);
                let reach = |r: f32| sign * r * scale[axis] + pos[axis];
                // The root of the blade stays on the extension; the tip goes out.
                assert!((reach(4.0) - sign * 4.0).abs() < 1e-3);
                assert!((reach(8.0) - sign * (8.0 + 2.0 * index as f32)).abs() < 1e-3);
                assert_eq!((pos[1], scale[1], scale[2 - axis]), (0.0, 1.0, 1.0 + index as f32 / 32.0));
            }
        }
        assert_eq!([0, 3, 4, 13].map(radius), [1, 1, 2, 4]);
    }

    #[test]
    fn the_screen_reads_back_energy_flow_and_steam() {
        let mut d = Vec::new();
        for v in [5_000_000_000u64, 16_000_000_000, 48_000, 1_200, 6_400] {
            d.extend(crate::mb_screen::split64(v));
        }
        d.extend([188, 110]);
        let steam = crate::mb_screen::Tank { kind: 2, amount: 64_000, capacity: 640_000, tint: 1, id: "mekanism:steam".into() };
        d.extend(steam.write());
        let v = Shown::read(&d).unwrap();
        assert_eq!((v.energy, v.energy_capacity, v.production, v.flow, v.max_flow), (5_000_000_000, 16_000_000_000, 48_000, 1_200, 6_400));
        assert!((v.ratio - 0.188).abs() < 1e-9 && (v.min_ratio - 0.11).abs() < 1e-9);
        assert_eq!(v.steam, steam);
        // Mekanism's `%%` reads as one percent sign.
        assert_eq!("%1$s%%".replace("%1$s", "18").replace("%%", "%"), "18%");
    }

    #[test]
    fn the_stats_page_reads_back_and_marks_what_limits() {
        let s = Stats { lower_volume: 50, dispersers: 8, vents: 1, blades: 4, coils: 1, max_production: 143, max_water: 64_000 };
        let mut d = vec![0; DATA];
        d.extend(s.write());
        assert_eq!(Stats::read(&d), Some(Stats { ..s }));
        assert_eq!(Stats::read(&d[..DATA + 3]), None);
        // 50 × 8 × 1,280 mB of dispersers beat one vent's 32,000; four blades are what one coil turns.
        let s = Stats::read(&d).unwrap();
        assert_eq!(s.limits(), [false, true, false, false]);
        let few_dispersers = Stats { lower_volume: 2, vents: 4, blades: 9, coils: 2, ..s };
        assert_eq!(few_dispersers.limits(), [true, false, false, true]);
        let few_blades = Stats { blades: 3, ..few_dispersers };
        assert_eq!(few_blades.limits()[2..], [true, false]);
    }

    /// A 5 by `h` by 5 turbine: rotors with two blades each up to the complex at `complex_y`,
    /// dispersers around it, one coil above it, a vent at the top of the west wall.
    fn world(h: i32, complex_y: i32) -> (Cuboid, HashMap<[i32; 3], Inner>, HashSet<[i32; 3]>) {
        let cuboid = Cuboid { min: [0, 0, 0], max: [4, h - 1, 4] };
        let mut inside = HashMap::new();
        for y in 1..complex_y {
            inside.insert([2, y, 2], Inner::Rotor(2));
        }
        inside.insert([2, complex_y, 2], Inner::Complex);
        for x in 1..4 {
            for z in 1..4 {
                if (x, z) != (2, 2) {
                    inside.insert([x, complex_y, z], Inner::Disperser);
                }
            }
        }
        inside.insert([2, complex_y + 1, 2], Inner::Coil);
        (cuboid, inside, HashSet::from([[0, h - 2, 2]]))
    }

    fn form(w: &(Cuboid, HashMap<[i32; 3], Inner>, HashSet<[i32; 3]>)) -> Option<Turbine> {
        shape(w.0, |p| w.1.get(&p).copied().unwrap_or(Inner::Air), |p| w.2.contains(&p))
    }

    #[test]
    fn a_turbine_needs_rotors_under_a_centred_complex_dispersers_coils_and_a_vent() {
        let w = world(7, 3);
        let t = form(&w).expect("forms");
        assert_eq!((t.blades, t.coils, t.condensers, t.vents.len()), (4, 1, 0, 1));
        assert_eq!(t.lower_volume, 5 * 5 * 2);
        assert_eq!(t.steam_capacity(), 50 * 64_000);
        assert_eq!(t.energy_capacity(), 175 * 100);
        assert_eq!(t.dispersers(), 8);
        assert_eq!(t.max_flow(), 32_000.0);
        assert_eq!(t.max_production(), 143);
        // No blades; a gap in the rotors; a vent below the dispersers; a stray coil.
        let mut bare = world(7, 3);
        bare.1.insert([2, 1, 2], Inner::Rotor(0));
        bare.1.insert([2, 2, 2], Inner::Rotor(0));
        assert_eq!(form(&bare), None);
        let mut gap = world(7, 3);
        gap.1.remove(&[2, 1, 2]);
        assert_eq!(form(&gap), None);
        let mut low = world(7, 3);
        low.2.insert([0, 1, 2]);
        assert_eq!(form(&low), None);
        let mut stray = world(7, 3);
        stray.1.insert([1, 5, 1], Inner::Coil);
        assert_eq!(form(&stray), None);
        // Even widths don't form.
        let mut even = world(7, 3);
        even.0.max[0] = 5;
        assert_eq!(form(&even), None);
    }

    #[test]
    fn steam_flows_by_how_full_the_turbine_is_and_spins_it_past_the_blade_ratio() {
        let (c, inside, vents) = world(7, 3);
        let t = shape(c, |p| inside.get(&p).copied().unwrap_or(Inner::Air), |p| vents.contains(&p)).unwrap();
        // Full: 32,000 mB a tick at ratio 1, all 143 J.
        let mut s = State { steam: t.steam_capacity(), ..State::default() };
        s.run(&t);
        assert_eq!((s.flow, s.production, s.energy), (32_000, 143, 143));
        // Ten percent full: 32,000 × 0.1 = 3,200 mB, ratio 0.1 under the 0.16 four blades need.
        let mut low = State { steam: t.steam_capacity() / 10, ..State::default() };
        low.run(&t);
        assert_eq!((low.flow, low.production), (3_200, 0));
        // Without condensers no water is made, and water left from removed ones doesn't stop it.
        assert_eq!(low.water, 0);
        let mut left = State { steam: t.steam_capacity(), water: 64_000, ..State::default() };
        left.run(&t);
        assert_eq!((left.flow, left.water), (32_000, 64_000));
        // With a condenser, a full vent tank stops it.
        let wet = Turbine { condensers: 1, ..t.clone() };
        let mut full = State { steam: t.steam_capacity(), water: 64_000, ..State::default() };
        full.run(&wet);
        assert_eq!((full.flow, full.steam), (0, t.steam_capacity()));
        let mut room = State { steam: t.steam_capacity(), ..State::default() };
        room.run(&wet);
        assert_eq!((room.flow, room.water), (32_000, 32_000));
        assert_eq!(State::read(&s.write()), s);
    }

    #[test]
    fn blades_fill_rotors_from_the_bottom_and_come_off_the_top() {
        let column: HashMap<[i32; 3], u32> = HashMap::from([([0, 1, 0], 2), ([0, 2, 0], 1), ([0, 3, 0], 0)]);
        let look = |p: [i32; 3]| column.get(&p).copied();
        assert_eq!(add_at([0, 3, 0], look), Some([0, 2, 0]));
        assert_eq!(remove_at([0, 1, 0], look), Some([0, 2, 0]));
        let full: HashMap<[i32; 3], u32> = HashMap::from([([0, 1, 0], 2)]);
        assert_eq!(add_at([0, 1, 0], |p| full.get(&p).copied()), None);
    }
}
