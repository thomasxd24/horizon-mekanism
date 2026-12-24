//! The quantum entangloporter (`TileEntityQuantumEntangloporter`, `InventoryFrequency`): every
//! entangloporter on a frequency shares one item slot, fluid tank, chemical tank, energy buffer
//! and heat capacitor, wherever they are. Each face is configured per transmission type (none
//! by default; input, output or both; heat only both) with the configurator or the side
//! configuration tab, and ejects to its output faces when ejecting is on and redstone control
//! (`canFunction`, the tab on the right) lets it.
//!
//! Frequencies are named and public or private (the placer's), and live in the world data
//! (`world_data.rs`), as Mekanism's frequency manager keeps them in saved data.
//!
//! Capability calls come inside the caller's transaction, which may abort (a simulation), and
//! only block entity data is journaled. So a change through a face is kept as a pending change
//! with a marker in the entangloporter's own saved data: what callers see is the frequency with
//! every pending change whose marker is still there, and the next tick with no transaction open
//! folds the marked changes in and drops the rest.

use crate::chemical::{ChemicalStack, ChemicalTank};
use crate::heat::{self, Capacitor, HeatHandler, Spec};
use crate::mb_screen::{self, Tank};
use crate::personal::Security;
use crate::sides::{self, BlockSides, DataType, Transmission};
use crate::tanks::FluidTank;
use crate::transfer::{self, ChemicalHandler, CHEMICAL};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, BlockSide, Compound, Direction, EnergyHandler, FluidResource, FluidStack, Host, HostTransaction, ItemResource,
    ItemStack, LevelRef, LevelSide, ModContainer, Registrar, ResourceHandler, ServerHost, Tag, Transaction, ENERGY, FLUIDS, ITEMS,
};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

pub const ID: &str = "mekanism:quantum_entangloporter";
/// `entangloporterFluidBuffer`: an ultimate fluid tank.
pub fn fluid_capacity() -> u32 {
    crate::config::general::ENTANGLOPORTER_FLUID_BUFFER.fluid_amount()
}
/// `entangloporterChemicalBuffer`: an ultimate chemical tank.
pub fn chemical_capacity() -> u64 {
    crate::config::general::ENTANGLOPORTER_CHEMICAL_BUFFER.get() as u64
}
/// `entangloporterEnergyBuffer`: an ultimate energy cube.
pub fn energy_capacity() -> u64 {
    crate::config::general::ENTANGLOPORTER_ENERGY_BUFFER.get() as u64
}
/// `BasicHeatCapacitor.create(DEFAULT_HEAT_CAPACITY, DEFAULT_INVERSE_CONDUCTION, 1_000)`.
pub const HEAT_SPEC: Spec = Spec { capacity: 1.0, inverse_conduction: 1.0, inverse_insulation: 1_000.0 };
/// What the screen lists: frequencies, characters of a name.
const LIST: usize = 5;
const NAME: usize = 8;

/// A frequency's name and owner (none for a public one).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub owner: Option<u128>,
    pub name: String,
}

impl Key {
    pub(crate) fn encode(&self) -> String {
        match self.owner {
            Some(o) => format!("{o:032x}:{}", self.name),
            None => format!("public:{}", self.name),
        }
    }

    pub(crate) fn decode(s: &str) -> Option<Self> {
        let (owner, name) = s.split_once(':')?;
        let owner = if owner == "public" { None } else { Some(u128::from_str_radix(owner, 16).ok()?) };
        Some(Key { owner, name: name.to_owned() })
    }

    fn read(nbt: &Compound) -> Option<Self> {
        match nbt.get(&"frequency".into()) {
            Some(Tag::String(s)) => Key::decode(&s.to_string_lossy()),
            _ => None,
        }
    }

    /// Whether `player` may use it: anyone a public one, the owner a private one.
    pub fn usable_by(&self, player: u128) -> bool {
        self.owner.is_none_or(|o| o == player)
    }
}

/// What a frequency holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Contents {
    /// The item, saved as one, and how many.
    pub item: Option<(Compound, u32)>,
    pub fluid: FluidTank,
    pub chemical: ChemicalTank,
    pub energy: u64,
    pub heat: f64,
}

impl Default for Contents {
    fn default() -> Self {
        Contents { item: None, fluid: FluidTank::new(fluid_capacity()), chemical: ChemicalTank::new(chemical_capacity()), energy: 0, heat: HEAT_SPEC.capacity * heat::AMBIENT }
    }
}

impl Contents {
    fn write(&self) -> Compound {
        let mut c = Compound::new();
        if let Some((item, count)) = &self.item {
            c.insert("item".into(), Tag::Compound(item.clone()));
            c.insert("count".into(), Tag::Int(*count as i32));
        }
        crate::tanks::write_fluids(&mut c, std::slice::from_ref(&self.fluid));
        crate::tanks::write_chemicals(&mut c, std::slice::from_ref(&self.chemical));
        c.insert("energy".into(), Tag::Long(self.energy as i64));
        heat::put_double(&mut c, "heat", self.heat);
        c
    }

    fn read(c: &Compound) -> Self {
        let mut out = Contents::default();
        if let (Some(Tag::Compound(item)), Some(Tag::Int(n))) = (c.get(&"item".into()), c.get(&"count".into()))
            && *n > 0
        {
            out.item = Some((item.clone(), *n as u32));
        }
        if let Some(f) = crate::tanks::read_fluids(c, &[fluid_capacity()]).pop() {
            out.fluid = f;
        }
        if let Some(t) = crate::tanks::read_chemicals(c, &[chemical_capacity()]).pop() {
            out.chemical = t;
        }
        if let Some(Tag::Long(e)) = c.get(&"energy".into()) {
            out.energy = (*e).clamp(0, energy_capacity() as i64) as u64;
        }
        if let Some(h) = heat::double(c, "heat") {
            out.heat = h.max(0.0);
        }
        out
    }

    /// Applies `change`; what doesn't fit (or isn't there) is left out.
    pub fn apply(&mut self, change: &Change) {
        match change {
            Change::Item(item, n) => match &mut self.item {
                Some((held, count)) if held == item => {
                    *count = (i64::from(*count) + n).max(0) as u32;
                    if *count == 0 {
                        self.item = None;
                    }
                }
                None if *n > 0 => self.item = Some((item.clone(), *n as u32)),
                _ => {}
            },
            Change::Fluid(id, n) => {
                if *n > 0 {
                    self.fluid.insert(id, *n as u32, false);
                } else if self.fluid.fluid.as_deref() == Some(id) {
                    self.fluid.extract((-n) as u32);
                }
            }
            Change::Chemical(id, n) => {
                if *n > 0 {
                    self.chemical.insert(id, *n as u64, false);
                } else if self.chemical.chemical.as_deref() == Some(id) {
                    self.chemical.extract((-n) as u64, false);
                }
            }
            Change::Energy(n) => self.energy = (self.energy as i64).saturating_add(*n).clamp(0, energy_capacity() as i64) as u64,
            Change::Heat(n) => self.heat = (self.heat + n).max(0.0),
        }
    }
}

/// A change to a frequency's contents.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Item(Compound, i64),
    Fluid(String, i64),
    Chemical(String, i64),
    Energy(i64),
    Heat(f64),
}

/// A change made through a face inside a transaction: kept while its marker is in the saved
/// data of the entangloporter at `pos`.
#[derive(Clone)]
struct Pending {
    id: i64,
    level: LevelRef,
    pos: [i32; 3],
    key: Key,
    change: Change,
}

struct Store {
    generation: u64,
    frequencies: BTreeMap<Key, Contents>,
    pending: Vec<Pending>,
    next_id: i64,
    dirty: bool,
    /// The game tick each frequency's heat last went to the air.
    cooled: HashMap<Key, i64>,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn decode_all(c: &Compound) -> BTreeMap<Key, Contents> {
    let mut out = BTreeMap::new();
    if let Some(Tag::List(list)) = c.get(&"frequencies".into()) {
        for t in list {
            if let Tag::Compound(e) = t
                && let Some(Tag::String(k)) = e.get(&"key".into())
                && let Some(key) = Key::decode(&k.to_string_lossy())
            {
                out.insert(key, Contents::read(e));
            }
        }
    }
    out
}

fn encode_all(all: &BTreeMap<Key, Contents>) -> Compound {
    let list = all
        .iter()
        .map(|(k, v)| {
            let mut c = v.write();
            c.insert("key".into(), Tag::String(k.encode().as_str().into()));
            Tag::Compound(c)
        })
        .collect();
    let mut out = Compound::new();
    out.insert("frequencies".into(), Tag::List(list));
    out
}

fn with_store<T>(f: impl FnOnce(&mut Store) -> T) -> T {
    let generation = crate::world_data::generation();
    let mut guard = STORE.lock().unwrap();
    if guard.as_ref().is_none_or(|s| s.generation != generation) {
        let frequencies = crate::world_data::section("entangloporter").map(|c| decode_all(&c)).unwrap_or_default();
        *guard = Some(Store { generation, frequencies, pending: Vec::new(), next_id: 1, dirty: false, cooled: HashMap::new() });
    }
    f(guard.as_mut().expect("loaded"))
}

/// Writes the frequencies into the world data (before it saves).
pub fn flush() {
    let data = with_store(|s| {
        if !s.dirty {
            return None;
        }
        s.dirty = false;
        Some(encode_all(&s.frequencies))
    });
    if let Some(d) = data {
        crate::world_data::set_section("entangloporter", d);
    }
}

fn markers(nbt: &Compound) -> Vec<i64> {
    match nbt.get(&"qe_ops".into()) {
        Some(Tag::LongArray(v)) => v.clone(),
        _ => Vec::new(),
    }
}

/// Whether pending change `p`'s marker is in its entangloporter's data (`own` stands in for
/// the one ticking, which the world doesn't show while it ticks).
fn marked(host: &mut dyn ServerHost, p: &Pending, own: Option<([i32; 3], &Compound)>) -> bool {
    if let Some((pos, nbt)) = own
        && pos == p.pos
    {
        return markers(nbt).contains(&p.id);
    }
    host.block_entity(p.level, p.pos).and_then(|e| e.data(&*host)).is_some_and(|d| markers(&d).contains(&p.id))
}

/// With no transaction open, folds the marked pending changes into their frequencies and drops
/// the rest.
fn settle(host: &mut dyn ServerHost, own: Option<([i32; 3], &Compound)>) {
    if host.transaction_current().is_some() {
        return;
    }
    let pending = with_store(|s| std::mem::take(&mut s.pending));
    if pending.is_empty() {
        return;
    }
    let kept: Vec<Pending> = pending.into_iter().filter(|p| marked(host, p, own)).collect();
    with_store(|s| {
        for p in kept {
            s.frequencies.entry(p.key).or_default().apply(&p.change);
            s.dirty = true;
        }
    });
}

/// What frequency `key` holds now, with the pending changes still marked.
pub fn view(host: &mut dyn ServerHost, key: &Key) -> Contents {
    let (mut contents, pending): (Contents, Vec<Pending>) =
        with_store(|s| (s.frequencies.get(key).cloned().unwrap_or_default(), s.pending.iter().filter(|p| p.key == *key).cloned().collect()));
    for p in pending {
        if marked(host, &p, None) {
            contents.apply(&p.change);
        }
    }
    contents
}

/// Records `change` to `key` made through the entangloporter at `at`, inside the open
/// transaction: its marker goes in the entangloporter's data, where an abort takes it out.
fn record(host: &mut dyn ServerHost, at: BlockSide, key: &Key, change: Change) -> bool {
    let Some(entity) = host.block_entity(at.level, at.pos) else { return false };
    let Some(data) = entity.data(&*host) else { return false };
    let id = with_store(|s| {
        s.next_id += 1;
        s.next_id
    });
    let mut list = markers(&data);
    list.push(id);
    let mut patch = Compound::new();
    patch.insert("qe_ops".into(), Tag::LongArray(list));
    if entity.merge_data(host, patch).is_err() {
        return false;
    }
    with_store(|s| s.pending.push(Pending { id, level: at.level, pos: at.pos, key: key.clone(), change }));
    true
}

/// Changes `key` directly (the entangloporter's own tick, outside any transaction).
fn change_now(key: &Key, change: &Change) {
    with_store(|s| {
        s.frequencies.entry(key.clone()).or_default().apply(change);
        s.dirty = true;
    });
}

/// The frequencies `player` may pick: public ones and their own, by name.
pub fn listed(player: u128) -> Vec<Key> {
    with_store(|s| s.frequencies.keys().filter(|k| k.usable_by(player)).cloned().collect())
}

static SIDES: OnceLock<Arc<BlockSides>> = OnceLock::new();

/// The frequency of the entangloporter at `at` and the type of the face asked through for
/// `t` (none without a frequency or a side).
fn open(host: &mut dyn ServerHost, at: BlockSide, t: Transmission) -> Option<(Key, DataType)> {
    let side = at.side?;
    let data = host.block_entity(at.level, at.pos)?.data(&*host)?;
    let key = Key::read(&data)?;
    let facing = sides::facing(&*host, at.level, at.pos);
    let kind = sides::read(&data, t, [DataType::None; 6])[sides::relative(facing, side) as usize];
    (kind != DataType::None).then_some((key, kind))
}

fn can_in(t: DataType) -> bool {
    matches!(t, DataType::Input | DataType::InputOutput)
}

fn can_out(t: DataType) -> bool {
    matches!(t, DataType::Output | DataType::InputOutput)
}

struct Items(BlockSide);

impl ResourceHandler<ItemResource> for Items {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, _: usize) -> Option<ItemResource> {
        let (key, _) = open(host, self.0, Transmission::Item)?;
        let (item, _) = view(host, &key).item?;
        ItemStack::from_nbt(&*host, &item).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, _: usize) -> u32 {
        open(host, self.0, Transmission::Item).and_then(|(k, _)| view(host, &k).item).map_or(0, |(_, n)| n)
    }
    fn capacity(&self, host: &mut dyn ServerHost, _: usize, resource: &ItemResource) -> u32 {
        host.max_stack_size(resource.item()).unwrap_or(64)
    }
    fn is_valid(&self, host: &mut dyn ServerHost, _: usize, _: &ItemResource) -> bool {
        open(host, self.0, Transmission::Item).is_some_and(|(_, t)| can_in(t))
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &ItemResource, amount: u32) -> u32 {
        let Some((key, t)) = open(host, self.0, Transmission::Item) else { return 0 };
        if !can_in(t) {
            return 0;
        }
        let Some(item) = resource.to_stack(1).and_then(|s| s.to_nbt(&*host)) else { return 0 };
        let limit = host.max_stack_size(resource.item()).unwrap_or(64);
        let held = match view(host, &key).item {
            Some((i, n)) if i == item => n,
            Some(_) => return 0,
            None => 0,
        };
        let went = amount.min(limit.saturating_sub(held));
        if went == 0 || !record(host, self.0, &key, Change::Item(item, i64::from(went))) {
            return 0;
        }
        went
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &ItemResource, amount: u32) -> u32 {
        let Some((key, t)) = open(host, self.0, Transmission::Item) else { return 0 };
        if !can_out(t) {
            return 0;
        }
        let Some(item) = resource.to_stack(1).and_then(|s| s.to_nbt(&*host)) else { return 0 };
        let held = match view(host, &key).item {
            Some((i, n)) if i == item => n,
            _ => return 0,
        };
        let came = amount.min(held);
        if came == 0 || !record(host, self.0, &key, Change::Item(item, -i64::from(came))) {
            return 0;
        }
        came
    }
}

struct Fluids(BlockSide);

impl ResourceHandler<FluidResource> for Fluids {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, _: usize) -> Option<FluidResource> {
        let (key, _) = open(host, self.0, Transmission::Fluid)?;
        let tank = view(host, &key).fluid;
        let id = tank.fluid.filter(|_| tank.amount > 0)?;
        Some(FluidResource::of(&FluidStack::new(host.fluid_key(&id)?, 1)))
    }
    fn amount(&self, host: &mut dyn ServerHost, _: usize) -> u32 {
        open(host, self.0, Transmission::Fluid).map_or(0, |(k, _)| view(host, &k).fluid.amount)
    }
    fn capacity(&self, _: &mut dyn ServerHost, _: usize, _: &FluidResource) -> u32 {
        fluid_capacity()
    }
    fn is_valid(&self, host: &mut dyn ServerHost, _: usize, _: &FluidResource) -> bool {
        open(host, self.0, Transmission::Fluid).is_some_and(|(_, t)| can_in(t))
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some((key, t)) = open(host, self.0, Transmission::Fluid) else { return 0 };
        let Some(fluid) = resource.fluid().key() else { return 0 };
        if !can_in(t) {
            return 0;
        }
        let id = fluid.id(&*host);
        let went = view(host, &key).fluid.insert(&id, amount, true);
        if went == 0 || !record(host, self.0, &key, Change::Fluid(id, i64::from(went))) {
            return 0;
        }
        went
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some((key, t)) = open(host, self.0, Transmission::Fluid) else { return 0 };
        let Some(fluid) = resource.fluid().key() else { return 0 };
        if !can_out(t) {
            return 0;
        }
        let id = fluid.id(&*host);
        let tank = view(host, &key).fluid;
        if tank.fluid.as_deref() != Some(id.as_str()) {
            return 0;
        }
        let came = amount.min(tank.amount);
        if came == 0 || !record(host, self.0, &key, Change::Fluid(id, -i64::from(came))) {
            return 0;
        }
        came
    }
}

struct Chemicals(BlockSide);

impl ChemicalHandler for Chemicals {
    fn tanks(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn contents(&self, host: &mut dyn ServerHost, _: usize) -> Option<ChemicalStack> {
        let (key, _) = open(host, self.0, Transmission::Chemical)?;
        let tank = view(host, &key).chemical;
        Some(ChemicalStack { id: tank.chemical.filter(|_| tank.amount > 0)?, amount: tank.amount })
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: &str, amount: u64) -> u64 {
        let Some((key, t)) = open(host, self.0, Transmission::Chemical) else { return 0 };
        if !can_in(t) {
            return 0;
        }
        let went = view(host, &key).chemical.insert(chemical, amount, true);
        if went == 0 || !record(host, self.0, &key, Change::Chemical(chemical.to_owned(), went as i64)) {
            return 0;
        }
        went
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let (key, t) = open(host, self.0, Transmission::Chemical)?;
        if !can_out(t) {
            return None;
        }
        let tank = view(host, &key).chemical;
        let id = tank.chemical.clone().filter(|c| tank.amount > 0 && chemical.is_none_or(|w| w == c))?;
        let came = amount.min(tank.amount);
        if came == 0 || !record(host, self.0, &key, Change::Chemical(id.clone(), -(came as i64))) {
            return None;
        }
        Some(ChemicalStack { id, amount: came })
    }
}

struct Energy(BlockSide);

impl EnergyHandler for Energy {
    fn amount(&self, host: &mut dyn ServerHost) -> u32 {
        open(host, self.0, Transmission::Energy).map_or(0, |(k, _)| view(host, &k).energy.min(u64::from(u32::MAX)) as u32)
    }
    fn capacity(&self, _: &mut dyn ServerHost) -> u32 {
        energy_capacity().min(u64::from(u32::MAX)) as u32
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, amount: u32) -> u32 {
        let Some((key, t)) = open(host, self.0, Transmission::Energy) else { return 0 };
        if !can_in(t) {
            return 0;
        }
        let went = u64::from(amount).min(energy_capacity().saturating_sub(view(host, &key).energy)) as u32;
        if went == 0 || !record(host, self.0, &key, Change::Energy(i64::from(went))) {
            return 0;
        }
        went
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, amount: u32) -> u32 {
        let Some((key, t)) = open(host, self.0, Transmission::Energy) else { return 0 };
        if !can_out(t) {
            return 0;
        }
        let came = u64::from(amount).min(view(host, &key).energy) as u32;
        if came == 0 || !record(host, self.0, &key, Change::Energy(-i64::from(came))) {
            return 0;
        }
        came
    }
}

struct Heat(BlockSide);

impl HeatHandler for Heat {
    fn temperature(&self, host: &mut dyn ServerHost) -> f64 {
        open(host, self.0, Transmission::Heat).map_or(heat::AMBIENT, |(k, _)| view(host, &k).heat / HEAT_SPEC.capacity)
    }
    fn heat_capacity(&self, _: &mut dyn ServerHost) -> f64 {
        HEAT_SPEC.capacity
    }
    fn inverse_conduction(&self, _: &mut dyn ServerHost) -> f64 {
        HEAT_SPEC.inverse_conduction
    }
    fn handle_heat(&self, host: &mut dyn ServerHost, _: &Transaction, amount: f64) -> bool {
        let Some((key, _)) = open(host, self.0, Transmission::Heat) else { return false };
        record(host, self.0, &key, Change::Heat(amount))
    }
}

/// The faces of `t` set to `kinds`.
fn faces(data: &Compound, facing: Direction, t: Transmission, kinds: fn(DataType) -> bool) -> Vec<Direction> {
    let types = sides::read(data, t, [DataType::None; 6]);
    Direction::ALL.into_iter().filter(|d| kinds(types[sides::relative(facing, *d) as usize])).collect()
}

/// One tick's ejecting (`TileComponentEjector` and the frequency's own handling): what the
/// frequency holds goes to the output faces of each type that ejects; heat goes to the
/// neighbours on heat faces, and once a tick a frequency's heat to the air. Held by redstone
/// (`can_function` false) it ejects nothing but still passes heat: items' ejector
/// `setCanEject(type -> hasFrequency() && canFunction())`, and `InventoryFrequency.handleEject`
/// skips a QE that can't function for energy, fluids and chemicals.
fn eject(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], data: &Compound, key: &Key, can_function: bool) {
    let facing = sides::facing(&*host, level, pos);
    let mut c = with_store(|s| s.frequencies.get(key).cloned().unwrap_or_default());
    let before = c.clone();
    let out = |t| if can_function && sides::ejecting(data, t, false) { faces(data, facing, t, |d| d == DataType::Output) } else { Vec::new() };
    // Items, every half second.
    let item_faces = out(Transmission::Item);
    if !item_faces.is_empty()
        && level.game_time(&*host).unwrap_or(0) % 10 == 0
        && let Some((item, n)) = c.item.clone()
        && let Some(stack) = ItemStack::from_nbt(&*host, &item)
    {
        let resource = ItemResource::of(&stack);
        let mut left = n;
        for side in item_faces {
            let Some(cap) = level.capability(host, &ITEMS, transfer::offset(pos, side), Some(side.opposite())) else { continue };
            let took: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert_any(h, tx, &resource, left)));
            left -= took.unwrap_or(0).min(left);
        }
        c.item = (left > 0).then_some((item, left));
    }
    let fluid_faces = out(Transmission::Fluid);
    if !fluid_faces.is_empty() {
        transfer::emit_fluid(host, level, pos, &fluid_faces, &mut c.fluid, u32::MAX);
    }
    let chem_faces = out(Transmission::Chemical);
    if !chem_faces.is_empty() {
        transfer::emit_chemical(host, level, pos, &chem_faces, &mut c.chemical, u64::MAX);
    }
    for side in out(Transmission::Energy) {
        if c.energy == 0 {
            break;
        }
        let Some(cap) = level.capability(host, &ENERGY, transfer::offset(pos, side), Some(side.opposite())) else { continue };
        let offer = c.energy.min(u64::from(u32::MAX)) as u32;
        let took: Result<u32, ()> = host.transaction(|h, tx| Ok(cap.insert(h, tx, offer)));
        c.energy -= u64::from(took.unwrap_or(0).min(offer));
    }
    // Heat: to cooler neighbours on heat faces, and to the air once a tick per frequency.
    let mut cap = Capacitor { heat: c.heat, spec: HEAT_SPEC };
    for side in faces(data, facing, Transmission::Heat, |d| d == DataType::InputOutput) {
        let Some(h) = level.capability(host, &heat::HEAT, transfer::offset(pos, side), Some(side.opposite())) else { continue };
        let sink = heat::Sink { temperature: h.temperature(host), capacity: h.heat_capacity(host), inverse_conduction: h.inverse_conduction(host) };
        let given = heat::to_neighbour(&cap, &sink);
        if given > heat::EPSILON {
            let ok: Result<bool, ()> = host.transaction(|hh, tx| Ok(h.handle_heat(hh, tx, given)));
            if ok.unwrap_or(false) {
                cap.handle(-given);
            }
        }
    }
    let now = level.game_time(&*host).unwrap_or(0);
    if with_store(|s| s.cooled.insert(key.clone(), now) != Some(now)) {
        heat::simulate(&mut cap, &[], heat::ambient_at(&*host, level, pos));
    }
    c.heat = cap.heat;
    if c != before {
        // Applied as changes, so what others did through faces this tick isn't lost.
        let mut changes = Vec::new();
        if c.item != before.item
            && let Some((item, n)) = before.item.clone()
        {
            changes.push(Change::Item(item, i64::from(c.item.as_ref().map_or(0, |(_, m)| *m)) - i64::from(n)));
        }
        if let Some(id) = before.fluid.fluid.clone().filter(|_| c.fluid.amount != before.fluid.amount) {
            changes.push(Change::Fluid(id, i64::from(c.fluid.amount) - i64::from(before.fluid.amount)));
        }
        if let Some(id) = before.chemical.chemical.clone().filter(|_| c.chemical.amount != before.chemical.amount) {
            changes.push(Change::Chemical(id, c.chemical.amount as i64 - before.chemical.amount as i64));
        }
        if c.energy != before.energy {
            changes.push(Change::Energy(c.energy as i64 - before.energy as i64));
        }
        if (c.heat - before.heat).abs() > 0.0 {
            changes.push(Change::Heat(c.heat - before.heat));
        }
        for change in changes {
            change_now(key, &change);
        }
    }
}

/// Menu data: has a frequency, public; its name; the listed frequencies (public flag + name);
/// the item's count and id; fluid and chemical gauges; energy; temperature; side configuration.
const D_NAME: usize = 2;
const D_LIST: usize = D_NAME + NAME;
const D_ITEM: usize = D_LIST + LIST * (NAME + 1);
const D_FLUID: usize = D_ITEM + 1 + mb_screen::TEXT;
const D_CHEM: usize = D_FLUID + mb_screen::TANK;
const D_ENERGY: usize = D_CHEM + mb_screen::TANK;
const D_TEMP: usize = D_ENERGY + 4;
const D_POS: usize = D_TEMP + 2;
const SIDE_DATA: usize = D_POS + 6;
pub(crate) const DATA: usize = SIDE_DATA + sides::MENU_SLOTS;

/// How far the frequency list is scrolled (`GuiFrequencySelector`'s scroll bar), and the
/// buttons that move it a row.
fn scroll(nbt: &Compound) -> usize {
    match nbt.get(&"frequency_scroll".into()) {
        Some(Tag::Int(v)) => (*v).max(0) as usize,
        _ => 0,
    }
}
const UP: [f32; 4] = [158.0, 15.0, 9.0, 10.0];
const DOWN: [f32; 4] = [158.0, 55.0, 9.0, 10.0];

fn pack_name(name: &str) -> Vec<i32> {
    mb_screen::pack_text(name)[..NAME].to_vec()
}

fn menu_data(host: &mut dyn ServerHost, pos: [i32; 3], nbt: &Compound, viewer: Option<u128>) -> Vec<i32> {
    let key = Key::read(nbt);
    let mut d = vec![0; DATA];
    if let Some(k) = &key {
        d[0] = 1;
        d[1] = i32::from(k.owner.is_none());
        d[D_NAME..D_NAME + NAME].copy_from_slice(&pack_name(&k.name));
    }
    let owner = viewer.or_else(|| Security::read(nbt).owner).unwrap_or(0);
    for (i, k) in listed(owner).iter().skip(scroll(nbt)).take(LIST).enumerate() {
        let at = D_LIST + i * (NAME + 1);
        d[at] = 1 + i32::from(k.owner.is_none());
        d[at + 1..at + 1 + NAME].copy_from_slice(&pack_name(&k.name));
    }
    let c = key.as_ref().map(|k| view(host, k)).unwrap_or_default();
    if let Some((item, n)) = &c.item {
        d[D_ITEM] = (*n).min(32_767) as i32;
        let id = match item.get(&"id".into()) {
            Some(Tag::String(s)) => s.to_string_lossy(),
            _ => String::new(),
        };
        d[D_ITEM + 1..D_ITEM + 1 + mb_screen::TEXT].copy_from_slice(&mb_screen::pack_text(&id));
    }
    let fluid = Tank { kind: i32::from(c.fluid.amount > 0), amount: u64::from(c.fluid.amount), capacity: u64::from(fluid_capacity()), tint: 0xFF_3F_76_E4, id: c.fluid.fluid.clone().unwrap_or_default() };
    d[D_FLUID..D_FLUID + mb_screen::TANK].copy_from_slice(&fluid.write());
    let chem_id = c.chemical.chemical.clone().filter(|_| c.chemical.amount > 0).unwrap_or_default();
    let chem = Tank { kind: if chem_id.is_empty() { 0 } else { 2 }, amount: c.chemical.amount, capacity: chemical_capacity(), tint: crate::chemical::tint(&chem_id), id: chem_id };
    d[D_CHEM..D_CHEM + mb_screen::TANK].copy_from_slice(&chem.write());
    d[D_ENERGY..D_ENERGY + 4].copy_from_slice(&mb_screen::split64(c.energy));
    let kelvin = (c.heat / HEAT_SPEC.capacity).round().clamp(0.0, f64::from(u32::MAX)) as u32;
    d[D_TEMP] = (kelvin & 0xFFFF) as i32;
    d[D_TEMP + 1] = (kelvin >> 16) as i32;
    for (i, v) in pos.iter().enumerate() {
        d[D_POS + 2 * i] = v >> 16;
        d[D_POS + 2 * i + 1] = v & 0xFFFF;
    }
    if let Some(s) = SIDES.get() {
        d[SIDE_DATA..DATA].copy_from_slice(&sides::menu_data(nbt, s));
    }
    d
}

struct Qe;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Qe {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut mod_api::SetPlacedByEvent<'_>) {
        let Some(placer) = event.placer else { return };
        let Some(uuid) = placer.uuid(host) else { return };
        let Some(be) = host.block_entity(event.level, event.pos) else { return };
        let mut patch = Compound::new();
        Security { owner: Some(uuid), mode: 0 }.write(&mut patch);
        let _ = be.merge_data(host, patch);
        host.block_entity_sync(event.pos);
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Qe {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        settle(host, Some((pos, &fields.nbt)));
        fields.nbt.remove(&"qe_ops".into());
        // An anchor upgrade keeps its chunk loaded.
        fields.items.resize(fields.items.len().max(SLOTS), None);
        let anchored = crate::upgrade_install::tick(&*host, "quantum_entangloporter", &mut fields.items, UPGRADES, &mut fields.nbt).has("mekanism:anchor");
        crate::upgrade_install::send(host, pos, &mut fields.nbt);
        let want = if anchored { vec![[pos[0] >> 4, pos[2] >> 4]] } else { vec![] };
        crate::stabilizer::keep_forced(host, level, pos, &mut fields.nbt, &want);
        let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
        if let Some(key) = Key::read(&fields.nbt) {
            eject(host, level, pos, &fields.nbt, &key, can_function);
        }
        if level.game_time(&*host).unwrap_or(0) % 100 == 0 {
            flush();
        }
        fields.data.resize(fields.data.len().max(DATA), 0);
        if mb_screen::viewed(host.dimension(), pos) {
            let d = menu_data(host, pos, &fields.nbt, None);
            fields.data[..DATA].copy_from_slice(&d);
        }
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    /// 200 + i: pick listed frequency i (from where the list is scrolled); 199: leave the
    /// frequency; 195 and 196 scroll; the side configuration's.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        let id = event.context.id;
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, UPGRADES, event.context) {
            *event.entity = fields;
            return;
        }
        match id {
            199 => {
                fields.nbt.remove(&"frequency".into());
            }
            crate::frequencies::SCROLL_UP | crate::frequencies::SCROLL_DOWN => {
                let n = listed(event.context.player).len();
                let top = scroll(&fields.nbt).min(n.saturating_sub(LIST));
                let next = if id == crate::frequencies::SCROLL_UP { top.saturating_sub(1) } else { (top + 1).min(n.saturating_sub(LIST)) };
                fields.nbt.insert("frequency_scroll".into(), Tag::Int(next as i32));
            }
            200..210 => {
                let n = listed(event.context.player).len();
                let top = scroll(&fields.nbt).min(n.saturating_sub(LIST));
                let Some(k) = listed(event.context.player).into_iter().nth(top + (id - 200) as usize) else { return };
                fields.nbt.insert("frequency".into(), Tag::String(k.encode().as_str().into()));
            }
            _ => {
                let Some(s) = SIDES.get() else { return };
                if !sides::press(&mut fields.nbt, s, id) {
                    return;
                }
            }
        }
        *event.entity = fields;
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        // The upgrades live in the upgrade window: their real slots sit off the screen.
        let slots = vec![None, Some([-10_000.0, -10_000.0]), Some([-10_000.0, -10_000.0])];
        Some(mod_api::Screen { width: 176.0, height: 220.0, slots, inventory_x: 8.0, inventory_y: 138.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        if let Some(b) = crate::side_screen::screen_click(host, event, SIDE_DATA, 176.0) {
            return Some(b);
        }
        if let Some(b) = crate::machine_screen::click(&spec(), event.at, event.right) {
            return Some(b);
        }
        let focused = mb_screen::inside(event.at, FIELD);
        crate::text_input::set_focus(ID, focused);
        if focused {
            return None;
        }
        if mb_screen::inside(event.at, MODE) {
            let mut p = PUBLIC.lock().unwrap();
            *p = !*p;
            crate::text_input::set_prefix(ID, if *p { "public:" } else { "private:" });
            return None;
        }
        if mb_screen::inside(event.at, LEAVE) {
            return Some(199);
        }
        if mb_screen::inside(event.at, UP) {
            return Some(crate::frequencies::SCROLL_UP);
        }
        if mb_screen::inside(event.at, DOWN) {
            return Some(crate::frequencies::SCROLL_DOWN);
        }
        (0..LIST).find(|i| mb_screen::inside(event.at, row(*i))).filter(|i| event.data.get(D_LIST + i * (NAME + 1)).is_some_and(|v| *v > 0)).map(|i| 200 + i as i32)
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        crate::side_screen::screen_tooltip(host, event, SIDE_DATA, 176.0);
        if event.data.len() >= DATA {
            event.lines.extend(crate::machine_screen::tooltip(host, &spec(), 0, 0, 0, event.at, sides::shown_redstone(&event.data[SIDE_DATA..])));
        }
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 220.0], &[], |_| crate::gui::SlotKind::Normal, [8.0, 138.0]);
        let pos: [i32; 3] = std::array::from_fn(|i| (d[D_POS + 2 * i] << 16) | (d[D_POS + 2 * i + 1] & 0xFFFF));
        crate::text_input::attach(ID, pos, 16, valid_char);
        let public = *PUBLIC.lock().unwrap();
        crate::text_input::set_prefix(ID, if public { "public:" } else { "private:" });
        let draw = &mut *event.draw;
        let tr = |k: &str, a: &[&str]| mb_screen::tr(host, k, a);
        // `GuiQuantumEntangloporter`: the title at y 4, the inventory label 1 lower than vanilla's.
        crate::gui::title(draw, [ox, oy], &tr("block.mekanism.quantum_entangloporter", &[]), [0.0, 176.0], 4.0);
        crate::gui::inventory_label(draw, [ox, oy], &tr("container.inventory", &[]), [8.0, 220.0 - 94.0 + 1.0]);
        // Frequency list.
        let list = at([8.0, 14.0, 160.0, 52.0]);
        draw.fill(list, 0xFF_00_00_00);
        draw.fill([list[0] + 1.0, list[1] + 1.0, list[2] - 2.0, list[3] - 2.0], 0xFF_8B_8B_8B);
        let current = (d[0] != 0).then(|| (mb_screen::unpack_text(&d[D_NAME..D_NAME + NAME]), d[1] != 0));
        for i in 0..LIST {
            let base = D_LIST + i * (NAME + 1);
            if d[base] == 0 {
                continue;
            }
            let name = mb_screen::unpack_text(&d[base + 1..base + 1 + NAME]);
            let is_public = d[base] == 2;
            let r = at(row(i));
            if current.as_ref() == Some(&(name.clone(), is_public)) {
                draw.fill(r, 0xFF_5A_5A_5A);
            }
            let mode = tr(if is_public { "security.mekanism.public" } else { "security.mekanism.private" }, &[]);
            draw.text_scaled(&format!("{name} ({mode})"), [r[0] + 2.0, r[1] + 1.0], 0xFF_FF_FF_FF, false, 0.7);
        }
        mb_screen::button(draw, at(UP), "^", true, 0xFF_40_40_40);
        mb_screen::button(draw, at(DOWN), "v", true, 0xFF_40_40_40);
        // New frequency: name, public or private, Enter.
        crate::security::field(draw, at(FIELD), ID);
        let mode = tr(if public { "security.mekanism.public" } else { "security.mekanism.private" }, &[]);
        mb_screen::button(draw, at(MODE), &mode, true, 0xFF_40_40_40);
        mb_screen::button(draw, at(LEAVE), "X", current.is_some(), 0xFF_A0_00_00);
        // Readout.
        let none = tr("gui.mekanism.none", &[]);
        let freq_line = match &current {
            Some((n, p)) => format!("{n} ({})", tr(if *p { "security.mekanism.public" } else { "security.mekanism.private" }, &[])),
            None => tr("frequency.mekanism.none", &[]),
        };
        let item = if d[D_ITEM] > 0 {
            let id = mb_screen::unpack_text(&d[D_ITEM + 1..D_ITEM + 1 + mb_screen::TEXT]);
            let key = id.replacen(':', ".", 1);
            let name = host.translate(&format!("item.{key}")).or_else(|| host.translate(&format!("block.{key}"))).unwrap_or(id);
            format!("{name} x{}", d[D_ITEM])
        } else {
            none.clone()
        };
        let tank_line = |t: Option<Tank>| match t {
            Some(t) if t.kind != 0 => format!("{} {} mB", t.name(host), mb_screen::format(t.amount)),
            _ => none.clone(),
        };
        let kelvin = (d[D_TEMP] as u32 & 0xFFFF) | ((d[D_TEMP + 1] as u32) << 16);
        let lines = [
            freq_line,
            item,
            tank_line(Tank::read(&d[D_FLUID..D_FLUID + mb_screen::TANK])),
            tank_line(Tank::read(&d[D_CHEM..D_CHEM + mb_screen::TANK])),
            format!("{} / {}", mb_screen::joules(mb_screen::join64(&d[D_ENERGY..D_ENERGY + 4])), mb_screen::joules(energy_capacity())),
            format!("{kelvin} K"),
        ];
        mb_screen::inner_screen(draw, at([8.0, 84.0, 160.0, 50.0]), &lines, 0.7);
        crate::redstone::draw_tab(draw, event.origin, 176.0, sides::shown_redstone(&d[SIDE_DATA..]));
        crate::machine_screen::draw_tab(spec(), draw, event.origin);
        crate::side_screen::screen_draw(host, event, SIDE_DATA, 176.0);
    }
}

/// The upgrade input and output (`AttributeUpgradeSupport.ANCHOR_ONLY`), after the unused slot.
const UPGRADES: [usize; 2] = [1, 2];
pub(crate) const SLOTS: usize = 3;

fn spec() -> crate::machine_screen::Spec {
    crate::machine_screen::Spec::with("quantum_entangloporter", 0, UPGRADES, false)
}

/// Which upgrades go in the upgrade input.
struct QeSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for QeSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, "quantum_entangloporter", UPGRADES, event);
    }
}

const FIELD: [f32; 4] = [8.0, 69.0, 100.0, 12.0];
const MODE: [f32; 4] = [110.0, 68.0, 42.0, 14.0];
const LEAVE: [f32; 4] = [154.0, 68.0, 14.0, 14.0];
static PUBLIC: Mutex<bool> = Mutex::new(true);

fn row(i: usize) -> [f32; 4] {
    [9.0, 15.0 + 10.0 * i as f32, 158.0, 10.0]
}

/// Characters of a frequency name.
pub fn valid_char(c: char) -> bool {
    c.is_ascii_graphic() || c == ' '
}

/// `PacketSetFrequency`: the player at the entangloporter at `pos` entered `text`
/// (`public:<name>` or `private:<name>`): its frequency becomes that one, made if new.
pub fn set_frequency(host: &mut dyn ServerHost, player: u128, pos: [i32; 3], text: &str) {
    let Some(level) = crate::text_input::near(host, player, pos, ID) else { return };
    let Some((mode, name)) = text.split_once(':') else { return };
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 16 {
        return;
    }
    let key = Key { owner: (mode == "private").then_some(player), name: name.to_owned() };
    with_store(|s| {
        if !s.frequencies.contains_key(&key) {
            s.frequencies.insert(key.clone(), Contents::default());
            s.dirty = true;
        }
    });
    let Some(be) = host.block_entity(level, pos) else { return };
    let mut patch = Compound::new();
    patch.insert("frequency".into(), Tag::String(key.encode().as_str().into()));
    let _ = be.merge_data(host, patch);
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    // One unused, hidden slot (all there was before 0.5.0), then the upgrades'.
    r.block_container(&block, ModContainer { slots: SLOTS, faces: std::array::from_fn(|_| vec![]), menu: Some(ID.to_owned()), ..Default::default() });
    r.menu_part(ID, QeSlots);
    let be = r.block_entity_type(&crate::mek_id("quantum_entangloporter")).blocks(&[ID]).build();
    r.block_entity_part(&be, Qe).expect("mekanism quantum entangloporter type");
    crate::own_block_part(r, block, Qe);
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
    sides::register_qe(block);
    let _ = SIDES.set(Arc::new(BlockSides { qe: true, ..Default::default() }));
    r.block_entity_capability_offer(&ITEMS, &be, transfer::always(|at| Box::new(Items(at)) as Box<dyn ResourceHandler<ItemResource>>));
    r.block_entity_capability_offer(&FLUIDS, &be, transfer::always(|at| Box::new(Fluids(at)) as Box<dyn ResourceHandler<FluidResource>>));
    r.block_entity_capability_offer(&CHEMICAL, &be, transfer::always(|at| Box::new(Chemicals(at)) as Box<dyn ChemicalHandler>));
    r.block_entity_capability_offer(&ENERGY, &be, transfer::always(|at| Box::new(Energy(at)) as Box<dyn EnergyHandler>));
    r.block_entity_capability_offer(&heat::HEAT, &be, transfer::always(|at| Box::new(Heat(at)) as Box<dyn HeatHandler>));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_private_ones_are_the_owners() {
        let public = Key { owner: None, name: "base: main".into() };
        let private = Key { owner: Some(0xABC), name: "mine".into() };
        assert_eq!(Key::decode(&public.encode()), Some(public.clone()));
        assert_eq!(Key::decode(&private.encode()), Some(private.clone()));
        assert!(public.usable_by(7) && private.usable_by(0xABC) && !private.usable_by(7));
    }

    #[test]
    fn changes_add_up_and_stay_in_bounds() {
        let mut c = Contents::default();
        let mut cobble = Compound::new();
        cobble.insert("id".into(), Tag::String("minecraft:cobblestone".into()));
        c.apply(&Change::Item(cobble.clone(), 40));
        c.apply(&Change::Item(cobble.clone(), -15));
        assert_eq!(c.item.as_ref().map(|(_, n)| *n), Some(25));
        let mut dirt = Compound::new();
        dirt.insert("id".into(), Tag::String("minecraft:dirt".into()));
        c.apply(&Change::Item(dirt, 5));
        assert_eq!(c.item.as_ref().map(|(i, _)| i.clone()), Some(cobble.clone()));
        c.apply(&Change::Item(cobble, -25));
        assert_eq!(c.item, None);
        c.apply(&Change::Fluid("minecraft:water".into(), 300_000));
        assert_eq!(c.fluid.amount, fluid_capacity());
        c.apply(&Change::Fluid("minecraft:lava".into(), -10));
        assert_eq!(c.fluid.amount, fluid_capacity());
        c.apply(&Change::Energy(100_000));
        assert_eq!(c.energy, energy_capacity());
        c.apply(&Change::Energy(-5_000));
        assert_eq!(c.energy, 70_000);
        c.apply(&Change::Chemical("mekanism:hydrogen".into(), 1_000));
        assert_eq!(Contents::read(&c.write()), c);
        // New frequencies start at the air's temperature.
        assert_eq!(Contents::default().heat, 300.0);
    }

    #[test]
    fn the_screen_data_fits() {
        const { assert!(DATA < 250) };
        assert_eq!(mb_screen::unpack_text(&pack_name("Base 1")), "Base 1");
        let all: BTreeMap<Key, Contents> = [(Key { owner: None, name: "a".into() }, Contents::default())].into_iter().collect();
        assert_eq!(decode_all(&encode_all(&all)), all);
    }
}
