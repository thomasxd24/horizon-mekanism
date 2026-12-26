//! Side configuration (`TileComponentConfig`): which slots and chemical tanks each face of a
//! machine, factory or chemical tank reaches and whether energy goes in there, kept per block
//! entity and changed with the configurator.
//!
//! Each face holds a data type per transmission type, by its side relative to the machine's
//! facing (front, left, right, back, top, bottom). Mekanism's defaults: every face is an input,
//! except the right, which is the output, the back, which reaches the energy slot, and the bottom
//! of a machine with an extra slot, which reaches that slot (`AttachedSideConfig.LightConfigInfo`
//! `MACHINE` and `EXTRA_MACHINE`). Energy goes in on every face (`INPUT_ONLY`).
//!
//! Hoppers, transporters and other mods reach the slots through the `ITEMS` capability, which
//! this answers ahead of the game for each face: a narrowed view of the game's own handler (the
//! one without a side, which reaches every slot). Chemicals go through this mod's own
//! `mekanism:chemical` capability (`crate::transfer`), which narrows itself by [`ChemSides`].

use crate::entity_data::EntityData;
use mod_api::{
    BlockEntityTypeKey, BlockKey, BlockSide, Compound, Direction, EnergyHandler, FluidResource, Host, HostTransaction, InteractionResult, ItemResource, ItemStack, LevelRef, Registrar,
    ResourceHandler, ServerHost, Tag, Transaction, ENERGY, FLUIDS, ITEMS,
};
use std::cell::Cell;
use std::sync::{Arc, Mutex};

/// Where the configuration sits in the block entity's data.
const KEY: &str = "side_config";

/// A face's role for one transmission type (`DataType`), in Mekanism's order, which the
/// configurator steps through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataType {
    None,
    Input,
    Input1,
    Input2,
    Output,
    Output1,
    Output2,
    InputOutput,
    Energy,
    Extra,
}

impl DataType {
    pub const ALL: [DataType; 10] = [
        DataType::None,
        DataType::Input,
        DataType::Input1,
        DataType::Input2,
        DataType::Output,
        DataType::Output1,
        DataType::Output2,
        DataType::InputOutput,
        DataType::Energy,
        DataType::Extra,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    fn from_byte(b: u8) -> Option<Self> {
        Self::ALL.get(usize::from(b)).copied()
    }

    /// The next type `supports` takes, wrapping (`IIncrementalEnum.getNext`).
    pub fn next(self, supports: impl Fn(DataType) -> bool) -> Self {
        let start = self.index();
        (1..=Self::ALL.len()).map(|k| Self::ALL[(start + k) % Self::ALL.len()]).find(|t| supports(*t)).unwrap_or(self)
    }

    /// The type before, wrapping (`IIncrementalEnum.getPrevious`).
    pub fn previous(self, supports: impl Fn(DataType) -> bool) -> Self {
        let n = Self::ALL.len();
        let start = self.index();
        (1..=n).map(|k| Self::ALL[(start + n - k) % n]).find(|t| supports(*t)).unwrap_or(self)
    }

    /// The name in Mekanism's language keys (`side_data.mekanism.<name>`).
    pub fn name(self) -> &'static str {
        match self {
            DataType::None => "none",
            DataType::Input => "input",
            DataType::Input1 => "input_1",
            DataType::Input2 => "input_2",
            DataType::Output => "output",
            DataType::Output1 => "output_1",
            DataType::Output2 => "output_2",
            DataType::InputOutput => "input_output",
            DataType::Energy => "energy",
            DataType::Extra => "extra",
        }
    }

    /// Mekanism's colour for it as `#RRGGBB`.
    pub(crate) fn rgb(self) -> &'static str {
        self.color().0
    }

    /// Mekanism's colour for it (`DataType.getColor`): its RGB and its `color.mekanism` name.
    fn color(self) -> (&'static str, &'static str) {
        match self {
            DataType::None => ("#CFCFCF", "light_gray"),
            DataType::Input | DataType::Input1 => ("#C9071F", "dark_red"),
            DataType::Input2 => ("#FFA160", "orange"),
            DataType::Output | DataType::Output1 => ("#366BD0", "blue"),
            DataType::Output2 => ("#00F3D0", "cyan"),
            DataType::InputOutput => ("#A460D9", "purple"),
            DataType::Energy => ("#59C15F", "green"),
            DataType::Extra => ("#FFDD4F", "yellow"),
        }
    }
}

/// A side of a block relative to the way it faces (`RelativeSide`), in Mekanism's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relative {
    Front,
    Left,
    Right,
    Back,
    Top,
    Bottom,
}

/// `Direction.getClockWise` seen from above (north, east, south, west).
fn clockwise(d: Direction) -> Direction {
    match d {
        Direction::North => Direction::East,
        Direction::East => Direction::South,
        Direction::South => Direction::West,
        Direction::West => Direction::North,
        other => other,
    }
}

fn counter_clockwise(d: Direction) -> Direction {
    match d {
        Direction::North => Direction::West,
        Direction::West => Direction::South,
        Direction::South => Direction::East,
        Direction::East => Direction::North,
        other => other,
    }
}

/// Which relative side `side` is of a block facing `facing` (`RelativeSide.fromDirections`).
pub fn relative(facing: Direction, side: Direction) -> Relative {
    if side == facing {
        return Relative::Front;
    }
    if side == facing.opposite() {
        return Relative::Back;
    }
    if matches!(facing, Direction::Down | Direction::Up) {
        return match side {
            Direction::North if facing == Direction::Down => Relative::Top,
            Direction::North => Relative::Bottom,
            Direction::South if facing == Direction::Down => Relative::Bottom,
            Direction::South => Relative::Top,
            Direction::West => Relative::Right,
            _ => Relative::Left,
        };
    }
    match side {
        Direction::Down => Relative::Bottom,
        Direction::Up => Relative::Top,
        s if s == counter_clockwise(facing) => Relative::Right,
        s if s == clockwise(facing) => Relative::Left,
        _ => Relative::Front,
    }
}

/// A transmission type the configurator sets (`TransmissionType`), in the configurator's
/// order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transmission {
    Item,
    Fluid,
    Chemical,
    Energy,
    Heat,
}

impl Transmission {
    pub const ALL: [Transmission; 5] = [Transmission::Item, Transmission::Fluid, Transmission::Chemical, Transmission::Energy, Transmission::Heat];

    fn key(self) -> &'static str {
        match self {
            Transmission::Item => "item",
            Transmission::Fluid => "fluid",
            Transmission::Chemical => "chemical",
            Transmission::Energy => "energy",
            Transmission::Heat => "heat",
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    /// Its name in Mekanism's language keys (`transmission.mekanism.<name>`).
    pub fn lang(self) -> &'static str {
        match self {
            Transmission::Item => "items",
            Transmission::Fluid => "fluids",
            Transmission::Chemical => "chemicals",
            Transmission::Energy => "energy",
            Transmission::Heat => "heat",
        }
    }
}

/// What a face of one data type reaches in a block's chemical tanks: the tanks, and whether it
/// fills and drains them (`ChemicalSlotInfo`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChemInfo {
    pub data: DataType,
    pub tanks: Vec<usize>,
    pub fill: bool,
    pub drain: bool,
}

/// A block's chemical (or fluid) configuration: its default types (`AttachedSideConfig`),
/// what each type reaches (`setupInputConfig`, `setupOutputConfig`, `setupIOConfig` and the
/// `ChemicalSlotInfo`s some machines add), and whether it ejects by default
/// (`LightConfigInfo.isEjecting`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChemSides {
    pub defaults: [DataType; 6],
    pub infos: Vec<ChemInfo>,
    pub eject: bool,
}

fn info(data: DataType, tanks: &[usize], fill: bool, drain: bool) -> ChemInfo {
    ChemInfo { data, tanks: tanks.to_vec(), fill, drain }
}

/// `LightConfigInfo.create`: every face an input, `output` the output.
fn all_input(output: Option<Relative>) -> [DataType; 6] {
    let mut sides = [DataType::Input; 6];
    if let Some(o) = output {
        sides[o as usize] = DataType::Output;
    }
    sides
}

impl ChemSides {
    pub fn supports(&self, t: DataType) -> bool {
        t == DataType::None || self.infos.iter().any(|i| i.data == t)
    }

    /// What a face of type `t` reaches; None for a closed face.
    pub fn reach(&self, t: DataType) -> Option<&ChemInfo> {
        self.infos.iter().find(|i| i.data == t)
    }

    /// Whether a face type of this configuration outputs, so it can eject
    /// (`ConfigInfo.canEject`).
    pub fn can_eject(&self) -> bool {
        self.infos.iter().any(|i| outputs(i.data))
    }

    /// `setupInputConfig`: input fills `tank` (`INPUT_ONLY`, no ejecting).
    fn input(defaults: [DataType; 6], tank: usize) -> Self {
        ChemSides { defaults, infos: vec![info(DataType::Input, &[tank], true, false)], eject: false }
    }

    /// `setupOutputConfig`: output drains `tank` (`RIGHT_OUTPUT`, ejecting).
    fn output(defaults: [DataType; 6], tank: usize) -> Self {
        ChemSides { defaults, infos: vec![info(DataType::Output, &[tank], false, true)], eject: true }
    }

    /// `setupIOConfig(type, input, output, alwaysAllowInput, alwaysAllowOutput)`.
    fn io(defaults: [DataType; 6], input: usize, output: usize, always_in: bool, always_out: bool, eject: bool) -> Self {
        let both: Vec<usize> = if input == output { vec![input] } else { vec![input, output] };
        ChemSides {
            defaults,
            infos: vec![
                info(DataType::Input, &[input], true, always_out),
                info(DataType::Output, &[output], always_in, true),
                info(DataType::InputOutput, &both, true, true),
            ],
            eject,
        }
    }

    /// The chemical infuser's and pigment mixer's own infos over `TWO_INPUT_AND_OUT`.
    fn two_inputs(left: usize, right: usize, out: usize) -> Self {
        let mut defaults = [DataType::None; 6];
        defaults[Relative::Left as usize] = DataType::Input1;
        defaults[Relative::Right as usize] = DataType::Input2;
        defaults[Relative::Front as usize] = DataType::Output;
        ChemSides {
            defaults,
            infos: vec![
                info(DataType::Input1, &[left], true, false),
                info(DataType::Input2, &[right], true, false),
                info(DataType::Output, &[out], false, true),
                info(DataType::InputOutput, &[left, right, out], true, true),
            ],
            eject: true,
        }
    }
}

/// Whether faces of type `t` output, so ejecting goes through them (`DataType.canOutput`).
pub fn outputs(t: DataType) -> bool {
    matches!(t, DataType::Output | DataType::Output1 | DataType::Output2 | DataType::InputOutput)
}

/// The chemical configuration of the block (or, for a factory, of the machine) with id `id`, by
/// its tanks in this port's order: Mekanism's preset for it and its tiles' setup.
pub fn chem_config(id: &str) -> Option<ChemSides> {
    let name = id.strip_prefix("mekanism:").unwrap_or(id);
    let right = Some(Relative::Right);
    // `FRONT_OUT_EJECT_NO_TOP`: front out, top closed.
    let mut front_no_top = all_input(Some(Relative::Front));
    front_no_top[Relative::Top as usize] = DataType::None;
    let mut right_only = [DataType::None; 6];
    right_only[Relative::Right as usize] = DataType::Output;
    Some(match name {
        // `ADVANCED_MACHINE`: the compressor and infuser let their tank be drained
        // (`OUT_NO_EJECT`).
        "osmium_compressor" | "metallurgic_infuser" => ChemSides::io(all_input(right), 0, 0, false, false, false),
        // `ADVANCED_MACHINE_INPUT_ONLY` and the input-only machines.
        "purification_chamber" | "chemical_injection_chamber" | "antiprotonic_nucleosynthesizer" | "chemical_crystallizer" | "painting_machine" => {
            ChemSides::input(all_input(None), 0)
        }
        // `CHEMICAL_OUT_MACHINE`: the right face only, the output.
        "chemical_oxidizer" | "pigment_extractor" => ChemSides::output(right_only, 0),
        // `OUT_EJECT`.
        "chemical_dissolution_chamber" | "chemical_washer" => ChemSides::io(all_input(right), 0, 1, false, false, true),
        "pressurized_reaction_chamber" => ChemSides::io(all_input(right), 0, 1, false, true, true),
        "isotopic_centrifuge" | "solar_neutron_activator" => ChemSides::io(front_no_top, 0, 1, false, true, true),
        "chemical_infuser" | "pigment_mixer" => ChemSides::two_inputs(0, 1, 2),
        "electrolytic_separator" => {
            let mut defaults = [DataType::None; 6];
            defaults[Relative::Left as usize] = DataType::Output1;
            defaults[Relative::Right as usize] = DataType::Output2;
            ChemSides { defaults, infos: vec![info(DataType::Output1, &[0], false, true), info(DataType::Output2, &[1], false, true)], eject: true }
        }
        // `OUT_EJECT_LEFT`, one tank both ways (`setupIOConfig(gasTank, true)`).
        "rotary_condensentrator" => ChemSides::io(all_input(Some(Relative::Left)), 0, 0, true, true, true),
        // `FRONT_OUT_EJECT`.
        n if n.ends_with("_chemical_tank") => ChemSides::io(all_input(Some(Relative::Front)), 0, 0, false, false, true),
        _ => return None,
    })
}

/// The fluid configuration of the block with id `id`, by its fluid tanks in this port's order
/// (`AttachedSideConfig`'s `FLUID` entry and the tile's `setup*Config(TransmissionType.FLUID)`).
pub fn fluid_config(id: &str) -> Option<ChemSides> {
    let name = id.strip_prefix("mekanism:").unwrap_or(id);
    Some(match name {
        // `INPUT_ONLY`: the washer's water, the separator's and the reaction chamber's input.
        "chemical_washer" | "electrolytic_separator" | "pressurized_reaction_chamber" => ChemSides::input(all_input(None), 0),
        // `OUT_EJECT`, one tank both ways (`setupIOConfig(fluidTank, true)`).
        "rotary_condensentrator" => ChemSides::io(all_input(Some(Relative::Right)), 0, 0, true, true, true),
        // `RIGHT_OUTPUT`: the paste out of the right face only, ejecting.
        "nutritional_liquifier" => {
            let mut right_only = [DataType::None; 6];
            right_only[Relative::Right as usize] = DataType::Output;
            ChemSides::output(right_only, 0)
        }
        _ => return None,
    })
}

/// A machine's slots as its item configuration groups them (`setupItemIOConfig`, with
/// `setupItemIOExtraConfig`'s extra slot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemSlots {
    pub inputs: Vec<usize>,
    pub outputs: Vec<usize>,
    /// The energy slot, or [`NO_ENERGY`] for a block without one.
    pub energy: usize,
    pub extra: Option<usize>,
    /// A fill and drain pair, as the energy cube's and chemical tank's slots
    /// (`setupIOConfig(ITEM, filling, emptying, true)`): inputs are the slot filling an item,
    /// outputs the one emptying it, each face reaches its slot both ways, the front gives out
    /// (`FRONT_OUT_NO_EJECT`), no energy face, no item ejecting; an item leaves the filling slot
    /// only when full, the emptying one only when empty.
    pub pair: bool,
    /// The block's own defaults where Mekanism's preset isn't `MACHINE` or `EXTRA_MACHINE`
    /// (`TWO_INPUT_ITEM`, `TWO_OUTPUT_ITEM`, `without(..., TOP)`).
    pub preset: Option<[DataType; 6]>,
    /// Numbered types and their slots (`INPUT_1`, `INPUT_2`, `OUTPUT_1`, `OUTPUT_2`), reached
    /// both ways as Mekanism's `InventorySlotInfo(true, true, ...)`.
    pub numbered: Vec<(DataType, Vec<usize>)>,
    /// Chemical item slots (`ChemicalInventorySlot`): automation may put items in them whatever
    /// their type, and an item leaves one filling it (`Some(true)`) only once full, one emptying
    /// it (`Some(false)`) only once empty, one doing either (`None`, the rotary condensentrator's)
    /// once full or empty.
    pub chemical: Vec<(usize, Option<bool>)>,
    /// Slots whose fluid container empties into the machine (`FluidInventorySlot.fill`):
    /// automation takes the container only once it holds nothing.
    pub fluid: Vec<usize>,
    /// Input faces take items out too (`InventorySlotInfo(true, true, ...)`: the electrolytic
    /// separator's fluid slot).
    pub input_both: bool,
}

impl Default for ItemSlots {
    fn default() -> Self {
        ItemSlots {
            inputs: Vec::new(),
            outputs: Vec::new(),
            energy: NO_ENERGY,
            extra: None,
            pair: false,
            preset: None,
            numbered: Vec::new(),
            chemical: Vec::new(),
            fluid: Vec::new(),
            input_both: false,
        }
    }
}

/// `LightConfigInfo.TWO_INPUT_ITEM`: left input 1, right input 2, front output, back energy.
pub const TWO_INPUT_ITEM: [DataType; 6] = [DataType::Output, DataType::Input1, DataType::Input2, DataType::Energy, DataType::None, DataType::None];
/// `LightConfigInfo.TWO_OUTPUT_ITEM`: front input, left output 1, right output 2, back energy.
pub const TWO_OUTPUT_ITEM: [DataType; 6] = [DataType::Input, DataType::Output1, DataType::Output2, DataType::Energy, DataType::None, DataType::None];

/// `ItemSlots::energy` of a block with no energy slot (the oredictionificator,
/// `setupIOConfig(ITEM, input, output)`): no energy face, the back takes input.
pub const NO_ENERGY: usize = usize::MAX;

impl ItemSlots {
    /// The defaults: `EXTRA_MACHINE` with an extra slot, else `MACHINE`; without an energy
    /// slot `OUT_NO_EJECT` (input everywhere, output right).
    pub fn defaults(&self) -> [DataType; 6] {
        if let Some(preset) = self.preset {
            return preset;
        }
        let mut sides = [DataType::Input; 6];
        if self.pair {
            sides[Relative::Front as usize] = DataType::Output;
            return sides;
        }
        sides[Relative::Right as usize] = DataType::Output;
        if self.energy != NO_ENERGY {
            sides[Relative::Back as usize] = DataType::Energy;
        }
        if self.extra.is_some() {
            sides[Relative::Bottom as usize] = DataType::Extra;
        }
        sides
    }

    pub fn supports(&self, t: DataType) -> bool {
        match t {
            DataType::None | DataType::Input | DataType::Output | DataType::InputOutput => true,
            DataType::Energy => self.energy != NO_ENERGY,
            DataType::Extra => self.extra.is_some(),
            t => self.numbered.iter().any(|(n, _)| *n == t),
        }
    }

    /// What a face of type `t` reaches: its slots, then whether it puts in and takes out
    /// (`InventorySlotInfo`).
    pub fn reach(&self, t: DataType) -> (Vec<usize>, bool, bool) {
        match t {
            DataType::Input => (self.inputs.clone(), true, self.pair || self.input_both),
            DataType::Output => (self.outputs.clone(), self.pair, true),
            DataType::InputOutput => (self.inputs.iter().chain(&self.outputs).chain(self.numbered.iter().flat_map(|(_, s)| s)).copied().collect(), true, true),
            DataType::Energy if self.energy != NO_ENERGY => (vec![self.energy], true, true),
            DataType::Extra => (self.extra.into_iter().collect(), true, true),
            t => match self.numbered.iter().find(|(n, _)| *n == t) {
                Some((_, slots)) => (slots.clone(), true, true),
                None => (Vec::new(), false, false),
            },
        }
    }

    /// Whether anything may be put into `slot` from outside: inputs, the extra slot and the
    /// energy slot, never an output (`OutputInventorySlot`).
    fn takes_in(&self, slot: usize) -> bool {
        self.inputs.contains(&slot)
            || self.extra == Some(slot)
            || self.energy == slot
            || (self.pair && self.outputs.contains(&slot))
            || self.numbered.iter().any(|(t, slots)| matches!(t, DataType::Input1 | DataType::Input2) && slots.contains(&slot))
            || self.chemical.iter().any(|(s, _)| *s == slot)
    }
}

/// The energy configuration's types (`setupInputConfig`): none or input.
fn energy_supports(t: DataType) -> bool {
    matches!(t, DataType::None | DataType::Input)
}

/// The configuration kept in `data`, or the defaults.
pub fn read(data: &Compound, transmission: Transmission, defaults: [DataType; 6]) -> [DataType; 6] {
    let Some(Tag::Compound(config)) = data.get(&KEY.into()) else { return defaults };
    let Some(Tag::ByteArray(bytes)) = config.get(&transmission.key().into()) else { return defaults };
    let mut sides = defaults;
    for (i, b) in bytes.iter().take(6).enumerate() {
        if let Some(t) = DataType::from_byte(*b) {
            sides[i] = t;
        }
    }
    sides
}

/// The patch that saves `sides` for `transmission`, keeping `data`'s other types.
pub fn write(data: &Compound, transmission: Transmission, sides: [DataType; 6]) -> Compound {
    let mut config = match data.get(&KEY.into()) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    let bytes = sides.iter().map(|t| t.index() as u8).collect();
    config.insert(transmission.key().into(), Tag::ByteArray(bytes));
    let mut patch = Compound::new();
    patch.insert(KEY.into(), Tag::Compound(config));
    patch
}

/// The machine's facing, from its block state.
pub(crate) fn facing(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Direction {
    level.block_property(host, pos, "facing").and_then(|f| crate::transfer::direction(&f)).unwrap_or(Direction::North)
}

/// The data type of face `side` of the machine at `at`.
pub(crate) fn type_at(host: &mut dyn ServerHost, at: BlockSide, side: Direction, transmission: Transmission, defaults: [DataType; 6]) -> DataType {
    let rel = relative(facing(&*host, at.level, at.pos), side);
    let data = host.block_entity(at.level, at.pos).and_then(|e| e.data(&*host)).unwrap_or_default();
    read(&data, transmission, defaults)[rel as usize]
}

thread_local! {
    /// Set while a narrowed handler asks the game for its own: the providers then stand aside.
    static INNER: Cell<bool> = const { Cell::new(false) };
}

/// The game's handler for every slot of the block entity at `at`.
fn game_items(host: &mut dyn ServerHost, at: BlockSide) -> Option<mod_api::Capability<dyn ResourceHandler<ItemResource>>> {
    INNER.with(|c| c.set(true));
    let found = at.level.capability(host, &ITEMS, at.pos, None);
    INNER.with(|c| c.set(false));
    found
}

/// What an item in the energy slot may do: whether it may go in, and whether it may come out.
pub type EnergySlotRule = fn(&dyn Host, &ItemStack) -> bool;

/// What a block lets automation put into one of its input slots, beyond its side configuration
/// (an `InputInventorySlot`'s insert predicate): the block, the slot and the item.
pub type InsertRule = fn(&mut dyn ServerHost, BlockSide, usize, &ItemResource) -> bool;

/// One face's view of a machine's slots.
struct Sided {
    at: BlockSide,
    slots: Vec<usize>,
    can_in: bool,
    can_out: bool,
    layout: Arc<ItemSlots>,
    charges: EnergySlotRule,
    rule: Option<InsertRule>,
}

impl Sided {
    fn slot(&self, index: usize) -> Option<usize> {
        self.slots.get(index).copied()
    }

    fn may_insert(&self, host: &dyn Host, slot: usize, resource: &ItemResource) -> bool {
        if !self.can_in || !self.layout.takes_in(slot) {
            return false;
        }
        if slot == self.layout.energy {
            return resource.to_stack(1).is_some_and(|s| (self.charges)(host, &s));
        }
        true
    }
}

impl ResourceHandler<ItemResource> for Sided {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        self.slots.len()
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        let slot = self.slot(index)?;
        game_items(host, self.at)?.resource(host, slot)
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        let Some(slot) = self.slot(index) else { return 0 };
        game_items(host, self.at).map_or(0, |h| h.amount(host, slot))
    }
    fn capacity(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> u32 {
        let Some(slot) = self.slot(index) else { return 0 };
        game_items(host, self.at).map_or(0, |h| h.capacity(host, slot, resource))
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> bool {
        let Some(slot) = self.slot(index) else { return false };
        self.may_insert(&*host, slot, resource) && self.rule.is_none_or(|ok| ok(host, self.at, slot, resource)) && game_items(host, self.at).is_some_and(|h| h.is_valid(host, slot, resource))
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &ItemResource, amount: u32) -> u32 {
        let Some(slot) = self.slot(index) else { return 0 };
        if !self.may_insert(&*host, slot, resource) || self.rule.is_some_and(|ok| !ok(host, self.at, slot, resource)) {
            return 0;
        }
        game_items(host, self.at).map_or(0, |h| h.insert(host, tx, slot, resource, amount))
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &ItemResource, amount: u32) -> u32 {
        let Some(slot) = self.slot(index) else { return 0 };
        if !self.can_out {
            return 0;
        }
        // An item still charging the machine stays (`EnergyInventorySlot`'s extract rule).
        if slot == self.layout.energy && resource.to_stack(1).is_some_and(|s| (self.charges)(&*host, &s)) {
            return 0;
        }
        if self.layout.pair && resource.to_stack(1).is_some_and(|s| !pair_item_leaves(host, &s, self.layout.inputs.contains(&slot))) {
            return 0;
        }
        if resource.to_stack(1).is_some_and(|s| !chemical_item_leaves(host, &self.layout, slot, &s)) {
            return 0;
        }
        if self.layout.fluid.contains(&slot) && resource.to_stack(1).is_some_and(|s| crate::chem_fluid_slots::holds_any(host, &s)) {
            return 0;
        }
        game_items(host, self.at).map_or(0, |h| h.extract(host, tx, slot, resource, amount))
    }
}

/// Whether an item may leave chemical item slot `slot` of `layout` (any other slot: yes).
fn chemical_item_leaves(host: &mut dyn ServerHost, layout: &ItemSlots, slot: usize, stack: &ItemStack) -> bool {
    let Some((_, filling)) = layout.chemical.iter().find(|(s, _)| *s == slot) else { return true };
    match filling {
        Some(f) => crate::item_chemicals::done(host, stack, *f),
        None => crate::item_chemicals::done(host, stack, true) || crate::item_chemicals::done(host, stack, false),
    }
}

/// Whether a fill and drain pair lets an item out of its filling slot (`filling`: only once
/// full) or its emptying slot (only once empty); an item holding no energy or chemical always
/// leaves (`EnergyInventorySlot.drain` / `fillOrConvert`, `ChemicalInventorySlot.drain` / `fill`
/// extract predicates).
pub fn pair_item_leaves(host: &mut dyn ServerHost, stack: &ItemStack, filling: bool) -> bool {
    if crate::item_chemicals::fits(&*host, stack) {
        return crate::item_chemicals::done(host, stack, filling);
    }
    let Some(cap) = crate::energy_items::capacity(&*host, stack) else { return true };
    cube_leaves(crate::energy_items::stored(stack).unwrap_or(0), cap, filling)
}

/// [`cube_item_leaves`] by the joules held.
pub fn cube_leaves(stored: i64, capacity: i64, charging: bool) -> bool {
    if charging { stored >= capacity } else { stored <= 0 }
}

/// Every slot the game's container must open for the narrowed views: all but the upgrades in,
/// and out. The views decide what each face may do.
pub fn container_slots(layout: &ItemSlots) -> (Vec<usize>, Vec<usize>) {
    let mut ins: Vec<usize> = layout.inputs.clone();
    ins.extend(layout.extra);
    if layout.energy != NO_ENERGY {
        ins.push(layout.energy);
    }
    for (t, slots) in &layout.numbered {
        if matches!(t, DataType::Input1 | DataType::Input2) {
            ins.extend(slots);
        }
    }
    let mut outs = ins.clone();
    outs.extend(&layout.outputs);
    for (t, slots) in &layout.numbered {
        if matches!(t, DataType::Output1 | DataType::Output2) {
            outs.extend(slots);
        }
    }
    for (slot, _) in &layout.chemical {
        if !ins.contains(slot) {
            ins.push(*slot);
        }
    }
    ins.sort_unstable();
    outs.sort_unstable();
    outs.dedup();
    (ins, outs)
}

/// Answers `ITEMS` and `ENERGY` for block entity type `kind` by its side configuration.
/// Without a side, a caller reaches the inputs and the extra slot to put in and the outputs to
/// take out, as before side configuration.
pub fn provide(r: &mut dyn Registrar, block: BlockKey, kind: &BlockEntityTypeKey, layout: ItemSlots, charges: EnergySlotRule) -> Arc<ItemSlots> {
    provide_with_rule(r, block, kind, layout, charges, None)
}

/// [`provide`], with `rule` deciding what automation may put into the inputs.
pub fn provide_with_rule(r: &mut dyn Registrar, block: BlockKey, kind: &BlockEntityTypeKey, layout: ItemSlots, charges: EnergySlotRule, rule: Option<InsertRule>) -> Arc<ItemSlots> {
    let layout = Arc::new(layout);
    let kept = layout.clone();
    CONFIGURABLE.lock().unwrap().push((block, layout.clone()));
    let items = layout.clone();
    r.block_entity_capability_offer_before_game(&ITEMS, kind, move |_, _, _, offer| {
        if INNER.with(Cell::get) {
            return;
        }
        let items = items.clone();
        offer.offer(move |host, at| {
            let (slots, can_in, can_out) = match at.side {
                Some(side) => items.reach(type_at(host, at, side, Transmission::Item, items.defaults())),
                None => {
                    let mut slots: Vec<usize> = items.inputs.iter().chain(&items.extra).chain(&items.outputs).copied().collect();
                    slots.sort_unstable();
                    (slots, true, true)
                }
            };
            let without_side = at.side.is_none();
            let handler = Sided { at, slots, can_in, can_out, layout: items.clone(), charges, rule };
            if without_side {
                return Box::new(NoSide(handler)) as Box<dyn ResourceHandler<ItemResource>>;
            }
            Box::new(handler) as Box<dyn ResourceHandler<ItemResource>>
        });
    });
    if kept.energy != NO_ENERGY {
        provide_energy(r, block, kind);
    }
    kept
}

/// Answers `FLUIDS` for block entity type `kind` by its fluid configuration: a face reaches
/// the tanks its type does, filling and draining them as the type allows; a face set to none
/// reaches nothing. Without a side, the game's handler answers.
pub fn provide_fluids(r: &mut dyn Registrar, block: BlockKey, kind: &BlockEntityTypeKey, sides: Arc<ChemSides>) {
    FLUID_CONFIGURABLE.lock().unwrap().push((block, sides.clone()));
    r.block_entity_capability_offer_before_game(&FLUIDS, kind, move |_, _, side, offer| {
        if side.is_none() || INNER.with(Cell::get) {
            return;
        }
        let sides = sides.clone();
        offer.offer(move |_, at| Box::new(SidedFluids { at, sides: sides.clone() }) as Box<dyn ResourceHandler<FluidResource>>);
    });
}

/// One face's view of a machine's fluid tanks.
struct SidedFluids {
    at: BlockSide,
    sides: Arc<ChemSides>,
}

impl SidedFluids {
    /// The tanks this face reaches, whether it fills and drains them, and the game's handler.
    fn open(&self, host: &mut dyn ServerHost) -> Option<(ChemInfo, mod_api::Capability<dyn ResourceHandler<FluidResource>>)> {
        let side = self.at.side?;
        let t = type_at(host, self.at, side, Transmission::Fluid, self.sides.defaults);
        let reach = self.sides.reach(t)?.clone();
        INNER.with(|c| c.set(true));
        let found = self.at.level.capability(host, &FLUIDS, self.at.pos, None);
        INNER.with(|c| c.set(false));
        Some((reach, found?))
    }
}

impl ResourceHandler<FluidResource> for SidedFluids {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        self.open(host).map_or(0, |(r, _)| r.tanks.len())
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<FluidResource> {
        let (r, h) = self.open(host)?;
        h.resource(host, *r.tanks.get(index)?)
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        let Some((r, h)) = self.open(host) else { return 0 };
        r.tanks.get(index).map_or(0, |&t| h.amount(host, t))
    }
    fn capacity(&self, host: &mut dyn ServerHost, index: usize, resource: &FluidResource) -> u32 {
        let Some((r, h)) = self.open(host) else { return 0 };
        r.tanks.get(index).map_or(0, |&t| h.capacity(host, t, resource))
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &FluidResource) -> bool {
        let Some((r, h)) = self.open(host) else { return false };
        r.fill && r.tanks.get(index).is_some_and(|&t| h.is_valid(host, t, resource))
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some((r, h)) = self.open(host) else { return 0 };
        match r.tanks.get(index) {
            Some(&t) if r.fill => h.insert(host, tx, t, resource, amount),
            _ => 0,
        }
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some((r, h)) = self.open(host) else { return 0 };
        match r.tanks.get(index) {
            Some(&t) if r.drain => h.extract(host, tx, t, resource, amount),
            _ => 0,
        }
    }
}

/// Pushes what the output slots hold into the inventories beside the faces whose item type
/// outputs, when item ejecting is on (`TileComponentEjector.outputItems`, every half second):
/// each slot's stack goes to the first face that takes it, then the next.
pub fn eject_items(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], data: &Compound, layout: &ItemSlots, items: &mut [Option<ItemStack>]) {
    if !ejecting(data, Transmission::Item, false) {
        return;
    }
    if level.game_time(&*host).unwrap_or(0) % 10 != 0 {
        return;
    }
    let facing = facing(&*host, level, pos);
    let types = read(data, Transmission::Item, layout.defaults());
    for side in Direction::ALL {
        let t = types[relative(facing, side) as usize];
        if !outputs(t) {
            continue;
        }
        let (slots, _, can_out) = layout.reach(t);
        if !can_out {
            continue;
        }
        let target = crate::transfer::offset(pos, side);
        // Into a transporter, painted with the configured colour (`TileComponentEjector`'s
        // `outputColor`).
        let transporter = crate::transporters::is_transporter(&*host, level, target);
        let color = ejector(data).output;
        let cap = if transporter { None } else { level.capability(host, &ITEMS, target, Some(side.opposite())) };
        if !transporter && cap.is_none() {
            continue;
        }
        let ejects = |s: &usize| layout.outputs.contains(s) || layout.numbered.iter().any(|(t, slots)| matches!(t, DataType::Output1 | DataType::Output2) && slots.contains(s));
        for slot in slots.into_iter().filter(ejects) {
            let Some(stack) = items.get(slot).cloned().flatten() else { continue };
            if !chemical_item_leaves(host, layout, slot, &stack) {
                continue;
            }
            let resource = ItemResource::of(&stack);
            let n = stack.count();
            let took = match &cap {
                Some(cap) => host.transaction(|h, tx| Ok::<u32, ()>(cap.insert_any(h, tx, &resource, n))).unwrap_or(0),
                None => crate::transporters::insert(host, level, target, side.opposite(), &resource, n, color),
            };
            let took = took.min(n);
            if took > 0 {
                crate::machine::take(&mut items[slot], took);
            }
        }
    }
}

/// Everything a block's side configuration covers, for its screen and its menu buttons.
#[derive(Clone, Debug, Default)]
pub struct BlockSides {
    pub items: Option<Arc<ItemSlots>>,
    pub fluid: Option<Arc<ChemSides>>,
    pub chem: Option<Arc<ChemSides>>,
    pub energy: bool,
    /// The quantum entangloporter's configuration: every transmission, none on every face by
    /// default, input, output or both (heat: both), ejecting what it can.
    pub qe: bool,
}

/// What the quantum entangloporter's configuration of `t` takes (`setupConfig`: input, output,
/// input-output; heat only input-output).
pub fn qe_supports(t: Transmission, d: DataType) -> bool {
    match t {
        Transmission::Heat => matches!(d, DataType::None | DataType::InputOutput),
        _ => matches!(d, DataType::None | DataType::Input | DataType::Output | DataType::InputOutput),
    }
}

/// Which data types a configuration takes.
type Supports<'a> = dyn Fn(DataType) -> bool + 'a;

/// One transmission's configuration on a block: its defaults, the types it takes, whether it
/// ejects by default and whether it can eject at all.
struct TypeConfig<'a> {
    defaults: [DataType; 6],
    supports: Box<Supports<'a>>,
    eject: bool,
    can_eject: bool,
}

impl BlockSides {
    /// The configuration of `t`, if the block has one.
    fn config(&self, t: Transmission) -> Option<TypeConfig<'_>> {
        if self.qe {
            return Some(TypeConfig { defaults: [DataType::None; 6], supports: Box::new(move |d| qe_supports(t, d)), eject: false, can_eject: t != Transmission::Heat });
        }
        let chem = |c: &'_ Arc<ChemSides>| {
            let s = c.clone();
            TypeConfig { defaults: c.defaults, supports: Box::new(move |d| s.supports(d)), eject: c.eject, can_eject: c.can_eject() }
        };
        match t {
            // Item ejecting is off in every Mekanism preset; the energy cube can't eject items.
            Transmission::Item => self.items.as_ref().map(|l| TypeConfig { defaults: l.defaults(), supports: Box::new(|d| l.supports(d)), eject: false, can_eject: !l.pair }),
            Transmission::Fluid => self.fluid.as_ref().map(chem),
            Transmission::Chemical => self.chem.as_ref().map(chem),
            // The energy cube's `FRONT_OUT_EJECT`.
            Transmission::Energy if self.items.as_ref().is_some_and(|l| l.pair) && self.chem.is_none() => {
                Some(TypeConfig { defaults: cube_defaults(), supports: Box::new(cube_supports), eject: true, can_eject: true })
            }
            // `INPUT_ONLY`: nothing to eject.
            Transmission::Energy => self.energy.then(|| TypeConfig { defaults: [DataType::Input; 6], supports: Box::new(energy_supports), eject: false, can_eject: false }),
            Transmission::Heat => None,
        }
    }
}

/// The menu data slots the side configuration window reads: the supported, ejecting and
/// can-eject transmissions as bits, then two slots per transmission of three faces each
/// (four bits a face, the data type's index), then the transporter configuration: strict input
/// and the output colour (colour + 1, 0 for none) shifted one, with the redstone control's
/// [`crate::redstone::data`] from bit 6, then two slots of three input colours, five bits each.
pub const MENU_SLOTS: usize = 14;
/// Where the transporter configuration starts in the side data.
pub const EJECTOR_DATA: usize = 11;

pub fn menu_data(data: &Compound, sides: &BlockSides) -> [i32; MENU_SLOTS] {
    let mut out = [0; MENU_SLOTS];
    for t in Transmission::ALL {
        let Some(TypeConfig { defaults, eject, can_eject, .. }) = sides.config(t) else { continue };
        let bit = t.index();
        out[0] |= 1 << bit;
        if can_eject && ejecting(data, t, eject) {
            out[0] |= 1 << (5 + bit);
        }
        if can_eject {
            out[0] |= 1 << (10 + bit);
        }
        let faces = read(data, t, defaults);
        for (i, f) in faces.iter().enumerate() {
            out[1 + 2 * bit + i / 3] |= (f.index() as i32) << (4 * (i % 3));
        }
    }
    let e = ejector(data);
    out[EJECTOR_DATA] = i32::from(e.strict) | (i32::from(color_byte(e.output)) << 1) | (crate::redstone::data(data) << 6);
    for (i, c) in e.inputs.iter().enumerate() {
        out[EJECTOR_DATA + 1 + i / 3] |= i32::from(color_byte(*c)) << (5 * (i % 3));
    }
    out
}

/// The redstone control mode in side data `d` (the slots [`menu_data`] wrote).
pub fn shown_redstone(d: &[i32]) -> usize {
    crate::redstone::shown(d.get(EJECTOR_DATA).copied().unwrap_or(0) >> 6)
}

/// The transporter configuration in side data `d`.
pub fn shown_ejector(d: &[i32]) -> Ejector {
    let at = |i: usize| d.get(EJECTOR_DATA + i).copied().unwrap_or(0);
    let mut e = Ejector { strict: at(0) & 1 != 0, output: byte_color(((at(0) >> 1) & 0x1F) as u8), ..Default::default() };
    for (i, c) in e.inputs.iter_mut().enumerate() {
        *c = byte_color(((at(1 + i / 3) >> (5 * (i % 3))) & 0x1F) as u8);
    }
    e
}

/// What the window shows of `d` (the slots [`menu_data`] wrote) for `t`: whether the block has
/// it, the six faces' types, ejecting and whether it can eject.
pub fn shown(d: &[i32], t: Transmission) -> Option<([DataType; 6], bool, bool)> {
    let head = *d.first()?;
    let bit = t.index();
    if head & (1 << bit) == 0 {
        return None;
    }
    let mut faces = [DataType::None; 6];
    for (i, f) in faces.iter_mut().enumerate() {
        let v = d.get(1 + 2 * bit + i / 3).copied().unwrap_or(0) >> (4 * (i % 3));
        *f = DataType::from_byte((v & 0xF) as u8).unwrap_or(DataType::None);
    }
    Some((faces, head & (1 << (5 + bit)) != 0, head & (1 << (10 + bit)) != 0))
}

/// Menu button ids of the side configuration window: `BUTTONS + 100 × transmission + 10 × face
/// + click` for a face (click 0 steps on, 1 back, 2 sets none), `+ 90` toggles ejecting, `+ 91`
/// sets every face of the transmission to none and `+ 92` every face of every transmission.
pub mod button {
    pub const BUTTONS: i32 = 10_000;
    /// Transporter configuration: strict input toggle, then the output colour (`+ click`, 0 on,
    /// 1 back, 2 none), then each relative side's input colour (`+ 10 × face + click`).
    pub const STRICT: i32 = 10_500;
    pub const OUT_COLOR: i32 = 10_510;
    pub const IN_COLOR: i32 = 10_520;
    pub const EJECT: i32 = 90;
    pub const CLEAR: i32 = 91;
    pub const CLEAR_ALL: i32 = 92;
    /// A press only the client's window uses (opening it, picking a transmission).
    pub const NOTHING: i32 = 9_999;
}

/// Applies side configuration button `id` to the block entity data `data` (Mekanism's
/// `PacketSideData`, `PacketEjectConfiguration` and `PacketBatchConfiguration`). Returns
/// whether it was one.
pub fn press(data: &mut Compound, sides: &BlockSides, id: i32) -> bool {
    // The redstone tab sits on the same screens (`GuiRedstoneControlTab`).
    if id == button::NOTHING || crate::redstone::press(data, id) {
        return true;
    }
    if (button::STRICT..button::IN_COLOR + 60).contains(&id) {
        // Only blocks with an item configuration have the transporter tab.
        if sides.items.is_none() {
            return true;
        }
        let mut e = ejector(data);
        let step = |c: Option<u8>, click: i32| match click {
            0 => crate::transporters::next_color(c),
            1 => previous_color(c),
            _ => None,
        };
        match id {
            button::STRICT => e.strict = !e.strict,
            i if i < button::IN_COLOR => e.output = step(e.output, i - button::OUT_COLOR),
            i => {
                let face = ((i - button::IN_COLOR) / 10) as usize;
                e.inputs[face] = step(e.inputs[face], (i - button::IN_COLOR) % 10);
            }
        }
        merge(data, write_ejector(data, e));
        return true;
    }
    if !(button::BUTTONS..button::BUTTONS + 500).contains(&id) {
        return false;
    }
    let rest = id - button::BUTTONS;
    let Some(&t) = Transmission::ALL.get((rest / 100) as usize) else { return false };
    let action = rest % 100;
    let apply = |data: &mut Compound, t: Transmission, f: &FaceEdit<'_>| {
        let Some(c) = sides.config(t) else { return };
        let mut faces = read(data, t, c.defaults);
        f(&mut faces, &*c.supports);
        merge(data, write(data, t, faces));
    };
    match action {
        button::EJECT => {
            if let Some(TypeConfig { eject, can_eject: true, .. }) = sides.config(t) {
                let now = ejecting(data, t, eject);
                merge(data, write_eject(data, t, !now));
            }
        }
        button::CLEAR => apply(data, t, &|faces, _| *faces = [DataType::None; 6]),
        button::CLEAR_ALL => {
            for t in Transmission::ALL {
                apply(data, t, &|faces, _| *faces = [DataType::None; 6]);
            }
        }
        a if a < 60 => {
            let (face, click) = ((a / 10) as usize, a % 10);
            apply(data, t, &|faces, supports| {
                faces[face] = match click {
                    0 => faces[face].next(supports),
                    1 => faces[face].previous(supports),
                    _ => DataType::None,
                };
            });
        }
        _ => {}
    }
    true
}

/// A change to a transmission's six faces, given the types it takes.
type FaceEdit<'a> = dyn Fn(&mut [DataType; 6], &Supports<'_>) + 'a;

fn merge(data: &mut Compound, patch: Compound) {
    for (k, v) in patch.iter() {
        data.insert(k.clone(), v.clone());
    }
}

/// The energy cube's energy configuration (`ItemBlockEnergyCube.SIDE_CONFIG`,
/// `FRONT_OUT_EJECT`): every face takes energy, the front gives it out, ejecting.
pub fn cube_defaults() -> [DataType; 6] {
    all_input(Some(Relative::Front))
}

/// What the cube's configuration takes (`setupIOConfig(ENERGY, container)`).
pub fn cube_supports(t: DataType) -> bool {
    matches!(t, DataType::None | DataType::Input | DataType::Output | DataType::InputOutput)
}

/// The faces an energy cube gives energy out of: none while ejecting is off, else those whose
/// type outputs.
pub fn cube_out_sides(data: &Compound, facing: Direction) -> Vec<Direction> {
    if !ejecting(data, Transmission::Energy, true) {
        return Vec::new();
    }
    let types = read(data, Transmission::Energy, cube_defaults());
    Direction::ALL.into_iter().filter(|&d| outputs(types[relative(facing, d) as usize])).collect()
}

/// Answers `ENERGY` for the energy cube type `kind` by its configuration: faces set to none or
/// output take nothing, the others up to what `tier` holds now.
pub fn provide_cube_energy(r: &mut dyn Registrar, block: BlockKey, kind: &BlockEntityTypeKey, tier: usize) {
    CUBES.lock().unwrap().push(block);
    r.block_entity_capability_offer_before_game(&ENERGY, kind, move |_, _, _, offer| {
        if INNER.with(Cell::get) {
            return;
        }
        offer.offer(move |_, at| Box::new(SidedEnergy { at, faces: Faces::Cube(tier) }) as Box<dyn EnergyHandler>);
    });
}

/// Answers `ENERGY` for block entity type `kind` by its energy configuration: a face set to
/// none takes nothing.
pub fn provide_energy(r: &mut dyn Registrar, block: BlockKey, kind: &BlockEntityTypeKey) {
    ENERGY_CONFIGURABLE.lock().unwrap().push(block);
    r.block_entity_capability_offer_before_game(&ENERGY, kind, move |_, _, side, offer| {
        // Without a side, or while a face's view asks the game for its own buffer, the game's
        // handler answers.
        if side.is_none() || INNER.with(Cell::get) {
            return;
        }
        offer.offer(|_, at| Box::new(SidedEnergy { at, faces: Faces::Machine }) as Box<dyn EnergyHandler>);
    });
}

/// Answers `ENERGY` for block entity type `kind` at its back only (`BasicSingleHolder` with
/// `BACK_ONLY`): the other faces take nothing.
pub fn provide_back_energy(r: &mut dyn Registrar, kind: &BlockEntityTypeKey) {
    r.block_entity_capability_offer_before_game(&ENERGY, kind, move |_, _, side, offer| {
        if side.is_none() || INNER.with(Cell::get) {
            return;
        }
        offer.offer(|_, at| Box::new(SidedEnergy { at, faces: Faces::Back }) as Box<dyn EnergyHandler>);
    });
}

/// Answers `ENERGY` for block entity type `kind` as the game's buffer does, up to the capacity
/// its upgrades give it now ([`note_energy_capacity`]).
pub fn provide_capped_energy(r: &mut dyn Registrar, kind: &BlockEntityTypeKey) {
    r.block_entity_capability_offer_before_game(&ENERGY, kind, move |_, _, side, offer| {
        if side.is_none() || INNER.with(Cell::get) {
            return;
        }
        offer.offer(|_, at| Box::new(SidedEnergy { at, faces: Faces::Game }) as Box<dyn EnergyHandler>);
    });
}

/// The joules a machine holds with the upgrades and recipe it has now
/// (`MachineEnergyContainer.currentMaxEnergy`): the game's buffer is registered once a block, for
/// the most any upgrades need, so the machine's tick saves this one for [`SidedEnergy`].
const ENERGY_CAPACITY: &str = "energy_capacity";

pub fn note_energy_capacity(nbt: &mut Compound, capacity: i64) {
    nbt.insert(ENERGY_CAPACITY.into(), Tag::Int(crate::energy::clamp_i32(capacity)));
}

/// The capacity `nbt` notes, at most the game's own.
fn energy_capacity(nbt: Option<&Compound>, game: u32) -> u32 {
    match nbt.and_then(|c| c.get(&ENERGY_CAPACITY.into())) {
        Some(Tag::Int(v)) => u32::try_from(*v).unwrap_or(0).min(game),
        _ => game,
    }
}

/// Which faces of a block take energy.
#[derive(Clone, Copy, PartialEq)]
enum Faces {
    /// Those its energy configuration opens.
    Machine,
    /// The configuration of an energy cube of this tier.
    Cube(usize),
    /// Its back.
    Back,
    /// Those the game's buffer opens.
    Game,
}

/// One face of a block's energy: closed or the game's buffer.
struct SidedEnergy {
    at: BlockSide,
    faces: Faces,
}

impl SidedEnergy {
    fn open(&self, host: &mut dyn ServerHost) -> Option<mod_api::Capability<dyn EnergyHandler>> {
        let cube = matches!(self.faces, Faces::Cube(_));
        let Some(side) = self.at.side else {
            // A cube without a side: all of it, still held to its tier's capacity.
            return if cube { self.game(host) } else { None };
        };
        let open = if self.faces == Faces::Game {
            true
        } else if self.faces == Faces::Back {
            relative(facing(&*host, self.at.level, self.at.pos), side) == Relative::Back
        } else {
            let defaults = if cube { cube_defaults() } else { [DataType::Input; 6] };
            let t = type_at(host, self.at, side, Transmission::Energy, defaults);
            t != DataType::None && !(cube && t == DataType::Output)
        };
        if open { self.game(host) } else { None }
    }

    /// The game's own buffer.
    fn game(&self, host: &mut dyn ServerHost) -> Option<mod_api::Capability<dyn EnergyHandler>> {
        INNER.with(|c| c.set(true));
        let found = self.at.level.capability(host, &ENERGY, self.at.pos, self.at.side);
        INNER.with(|c| c.set(false));
        found
    }
}

impl EnergyHandler for SidedEnergy {
    fn amount(&self, host: &mut dyn ServerHost) -> u32 {
        self.open(host).map_or(0, |e| e.amount(host))
    }
    fn capacity(&self, host: &mut dyn ServerHost) -> u32 {
        let Some(game) = self.open(host).map(|e| e.capacity(host)) else { return 0 };
        if let Faces::Cube(tier) = self.faces {
            return game.min(crate::energy::cube_buffer(tier) as u32);
        }
        let data = host.block_entity(self.at.level, self.at.pos).and_then(|e| e.data(&*host));
        energy_capacity(data.as_ref(), game)
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u32) -> u32 {
        let Some(e) = self.open(host) else { return 0 };
        let room = self.capacity(host).saturating_sub(e.amount(host));
        if room == 0 { 0 } else { e.insert(host, tx, amount.min(room)) }
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u32) -> u32 {
        self.open(host).map_or(0, |e| e.extract(host, tx, amount))
    }
}

/// Answers `ENERGY_LONG` for the creative energy cube: always full at `Long.MAX_VALUE` joules
/// (`EnergyCubeTier.CREATIVE`), seen on the faces its configuration opens. It takes nothing (it
/// is full) and gives by pushing, as the other cubes; a 32-bit `ENERGY` lookup still reaches the
/// game's buffer through [`provide_cube_energy`].
pub fn provide_creative_cube_long(r: &mut dyn Registrar, kind: &BlockEntityTypeKey) {
    r.block_entity_capability_offer(&mod_api::ENERGY_LONG, kind, move |_, _, side, offer| {
        if side.is_none() {
            return;
        }
        offer.offer(|_, at| Box::new(CreativeCubeLong { at }) as Box<dyn mod_api::LongEnergyHandler>);
    });
}

struct CreativeCubeLong {
    at: BlockSide,
}

impl CreativeCubeLong {
    fn open(&self, host: &mut dyn ServerHost) -> bool {
        let Some(side) = self.at.side else { return false };
        let t = type_at(host, self.at, side, Transmission::Energy, cube_defaults());
        t != DataType::None && t != DataType::Output
    }
}

impl mod_api::LongEnergyHandler for CreativeCubeLong {
    fn amount(&self, host: &mut dyn ServerHost) -> u64 {
        if self.open(host) { i64::MAX as u64 } else { 0 }
    }
    fn capacity(&self, host: &mut dyn ServerHost) -> u64 {
        self.amount(host)
    }
    fn insert(&self, _: &mut dyn ServerHost, _: &Transaction, _: u64) -> u64 {
        0
    }
    fn extract(&self, _: &mut dyn ServerHost, _: &Transaction, _: u64) -> u64 {
        0
    }
}

/// The chemical configuration of `id`, made once.
pub fn chem_config_of(id: &str) -> Option<Arc<ChemSides>> {
    static MADE: Mutex<Vec<(String, Option<Arc<ChemSides>>)>> = Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap();
    if let Some((_, c)) = made.iter().find(|(k, _)| k == id) {
        return c.clone();
    }
    let c = chem_config(id).map(Arc::new);
    made.push((id.to_owned(), c.clone()));
    c
}

/// The faces that eject chemical tank `tank` (`TileComponentEjector.eject`): none while
/// ejecting is off, else those whose type outputs (output, output 1, output 2, input-output)
/// and reaches the tank, by the configuration kept in `data` of a block facing `facing`.
pub fn eject_sides(data: &Compound, facing: Direction, sides: &ChemSides, tank: usize) -> Vec<Direction> {
    eject_sides_of(data, facing, Transmission::Chemical, sides, tank)
}

/// [`eject_sides`] for fluid tank `tank` and the fluid configuration.
pub fn fluid_eject_sides(data: &Compound, facing: Direction, sides: &ChemSides, tank: usize) -> Vec<Direction> {
    eject_sides_of(data, facing, Transmission::Fluid, sides, tank)
}

fn eject_sides_of(data: &Compound, facing: Direction, transmission: Transmission, sides: &ChemSides, tank: usize) -> Vec<Direction> {
    if !ejecting(data, transmission, sides.eject) {
        return Vec::new();
    }
    let types = read(data, transmission, sides.defaults);
    Direction::ALL
        .into_iter()
        .filter(|d| {
            let t = types[relative(facing, *d) as usize];
            outputs(t) && sides.reach(t).is_some_and(|i| i.tanks.contains(&tank))
        })
        .collect()
}

/// Whether `transmission` ejects, by the toggle kept in `data`, else `default` (the preset's).
pub fn ejecting(data: &Compound, transmission: Transmission, default: bool) -> bool {
    let Some(Tag::Compound(config)) = data.get(&KEY.into()) else { return default };
    match config.get(&format!("{}_eject", transmission.key()).as_str().into()) {
        Some(Tag::Byte(b)) => *b != 0,
        _ => default,
    }
}

/// The patch that sets `transmission`'s eject toggle, keeping the rest of the configuration.
pub fn write_eject(data: &Compound, transmission: Transmission, on: bool) -> Compound {
    let mut config = match data.get(&KEY.into()) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    config.insert(format!("{}_eject", transmission.key()).as_str().into(), Tag::Byte(i8::from(on)));
    let mut patch = Compound::new();
    patch.insert(KEY.into(), Tag::Compound(config));
    patch
}

/// The transporter configuration (`TileComponentEjector`, set in `GuiTransporterConfig`): strict
/// input, the colour ejected stacks are painted, and each relative side's input colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ejector {
    pub strict: bool,
    pub output: Option<u8>,
    pub inputs: [Option<u8>; 6],
}

const EJECTOR: &str = "ejector";

fn color_byte(c: Option<u8>) -> u8 {
    c.map_or(0, |c| c + 1)
}

fn byte_color(b: u8) -> Option<u8> {
    (b > 0 && usize::from(b) <= crate::transporters::COLORS.len()).then(|| b - 1)
}

/// The block's transporter configuration, saved in its side configuration.
pub fn ejector(data: &Compound) -> Ejector {
    let Some(Tag::Compound(config)) = data.get(&KEY.into()) else { return Ejector::default() };
    let Some(Tag::Compound(e)) = config.get(&EJECTOR.into()) else { return Ejector::default() };
    let mut out = Ejector { strict: matches!(e.get(&"strict".into()), Some(Tag::Byte(b)) if *b != 0), ..Default::default() };
    if let Some(Tag::Byte(b)) = e.get(&"color".into()) {
        out.output = byte_color(*b as u8);
    }
    if let Some(Tag::ByteArray(bytes)) = e.get(&"inputs".into()) {
        for (i, b) in bytes.iter().take(6).enumerate() {
            out.inputs[i] = byte_color(*b);
        }
    }
    out
}

/// The patch that saves `e`, keeping the rest of the configuration.
pub fn write_ejector(data: &Compound, e: Ejector) -> Compound {
    let mut config = match data.get(&KEY.into()) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    let mut c = Compound::new();
    c.insert("strict".into(), Tag::Byte(i8::from(e.strict)));
    c.insert("color".into(), Tag::Byte(color_byte(e.output) as i8));
    c.insert("inputs".into(), Tag::ByteArray(e.inputs.iter().map(|c| color_byte(*c)).collect()));
    config.insert(EJECTOR.into(), Tag::Compound(c));
    let mut patch = Compound::new();
    patch.insert(KEY.into(), Tag::Compound(config));
    patch
}

/// Whether a stack painted `color` coming from a transporter may go into face `face` of the
/// block at `pos` (`TransporterUtils.canInsert`): with strict input on, a face with an input
/// colour takes only that colour.
pub fn accepts_color(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], face: Direction, color: Option<u8>) -> bool {
    let Some(data) = host.block_entity(level, pos).and_then(|e| e.data(&*host)) else { return true };
    let e = ejector(&data);
    if !e.strict {
        return true;
    }
    let rel = relative(facing(&*host, level, pos), face);
    e.inputs[rel as usize].is_none_or(|want| Some(want) == color)
}

/// `TransporterUtils.decrement`: none, then each colour backwards.
pub fn previous_color(color: Option<u8>) -> Option<u8> {
    match color {
        None => Some(crate::transporters::COLORS.len() as u8 - 1),
        Some(0) => None,
        Some(c) => Some(c - 1),
    }
}

/// Records `block`'s chemical configuration for the configurator.
pub fn register_chemicals(block: BlockKey, sides: Arc<ChemSides>) {
    CHEM_CONFIGURABLE.lock().unwrap().push((block, sides));
}

/// The view without a side: puts into inputs and the extra slot only, takes out of outputs only.
struct NoSide(Sided);

impl ResourceHandler<ItemResource> for NoSide {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        self.0.size(host)
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        self.0.resource(host, index)
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.0.amount(host, index)
    }
    fn capacity(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> u32 {
        self.0.capacity(host, index, resource)
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> bool {
        self.0.slot(index).is_some_and(|s| !self.0.layout.outputs.contains(&s)) && self.0.is_valid(host, index, resource)
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &ItemResource, amount: u32) -> u32 {
        match self.0.slot(index) {
            Some(s) if !self.0.layout.outputs.contains(&s) => self.0.insert(host, tx, index, resource, amount),
            _ => 0,
        }
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &ItemResource, amount: u32) -> u32 {
        match self.0.slot(index) {
            Some(s) if self.0.layout.outputs.contains(&s) => self.0.extract(host, tx, index, resource, amount),
            _ => 0,
        }
    }
}

/// The blocks with an item configuration, and their slots.
static CONFIGURABLE: Mutex<Vec<(BlockKey, Arc<ItemSlots>)>> = Mutex::new(Vec::new());
/// The blocks with an energy configuration.
static ENERGY_CONFIGURABLE: Mutex<Vec<BlockKey>> = Mutex::new(Vec::new());
/// The blocks with a chemical configuration.
static CHEM_CONFIGURABLE: Mutex<Vec<(BlockKey, Arc<ChemSides>)>> = Mutex::new(Vec::new());
/// The blocks with a fluid configuration.
static FLUID_CONFIGURABLE: Mutex<Vec<(BlockKey, Arc<ChemSides>)>> = Mutex::new(Vec::new());
/// Energy cubes.
static CUBES: Mutex<Vec<BlockKey>> = Mutex::new(Vec::new());
/// Blocks configured as the quantum entangloporter is.
static QE_CONFIGURABLE: Mutex<Vec<BlockKey>> = Mutex::new(Vec::new());

pub fn register_qe(block: BlockKey) {
    QE_CONFIGURABLE.lock().unwrap().push(block);
}

/// Whether `block` has a side configuration (or redstone control) a configuration card can copy.
pub fn configurable(block: BlockKey) -> bool {
    CONFIGURABLE.lock().unwrap().iter().any(|(k, _)| *k == block)
        || ENERGY_CONFIGURABLE.lock().unwrap().contains(&block)
        || CHEM_CONFIGURABLE.lock().unwrap().iter().any(|(k, _)| *k == block)
        || FLUID_CONFIGURABLE.lock().unwrap().iter().any(|(k, _)| *k == block)
        || QE_CONFIGURABLE.lock().unwrap().contains(&block)
        || CUBES.lock().unwrap().contains(&block)
        || crate::laser::is_amplifier(block)
}

/// A sneaking configurator click in a configurating mode on face `face` of the block at `pos`
/// (`ItemConfigurator.useOn`): steps the face's type for `mode`'s transmission and says the new
/// one (a click without sneak says the current one). None when the block has no side
/// configuration for it.
pub fn click(host: &mut dyn ServerHost, pos: [i32; 3], face: [i32; 3], player: u128, mode: &str) -> Option<InteractionResult> {
    let transmission = match mode {
        "configurate_items" => Transmission::Item,
        "configurate_fluids" => Transmission::Fluid,
        "configurate_energy" => Transmission::Energy,
        "configurate_chemicals" => Transmission::Chemical,
        "configurate_heat" => Transmission::Heat,
        _ => return None,
    };
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    let block = level.block(&*host, pos)?;
    let qe = QE_CONFIGURABLE.lock().unwrap().contains(&block);
    let (defaults, supports): ([DataType; 6], Box<dyn Fn(DataType) -> bool>) = match transmission {
        // Only the quantum entangloporter has a heat configuration in Mekanism.
        t if qe => ([DataType::None; 6], Box::new(move |d| qe_supports(t, d))),
        Transmission::Item => {
            let layout = CONFIGURABLE.lock().unwrap().iter().find(|(k, _)| *k == block).map(|(_, l)| l.clone())?;
            (layout.defaults(), Box::new(move |t| layout.supports(t)))
        }
        Transmission::Energy if CUBES.lock().unwrap().contains(&block) => (cube_defaults(), Box::new(cube_supports)),
        Transmission::Energy => {
            ENERGY_CONFIGURABLE.lock().unwrap().contains(&block).then_some(())?;
            ([DataType::Input; 6], Box::new(energy_supports))
        }
        Transmission::Chemical => {
            let sides = CHEM_CONFIGURABLE.lock().unwrap().iter().find(|(k, _)| *k == block).map(|(_, c)| c.clone())?;
            (sides.defaults, Box::new(move |t| sides.supports(t)))
        }
        Transmission::Fluid => {
            let sides = FLUID_CONFIGURABLE.lock().unwrap().iter().find(|(k, _)| *k == block).map(|(_, c)| c.clone())?;
            (sides.defaults, Box::new(move |t| sides.supports(t)))
        }
        Transmission::Heat => return None,
    };
    let side = Direction::ALL.into_iter().find(|d| d.normal() == face)?;
    let entity = host.block_entity(level, pos)?;
    let data = entity.data(&*host)?;
    let rel = relative(facing(&*host, level, pos), side) as usize;
    let mut sides = read(&data, transmission, defaults);
    let sneaking = player.entity().is_shift_key_down(&*host) == Some(true);
    let key = if sneaking {
        sides[rel] = sides[rel].next(supports);
        let _ = entity.merge(host, write(&data, transmission, sides));
        "configurator.mekanism.toggle_mode"
    } else {
        "configurator.mekanism.view_mode"
    };
    let t = sides[rel];
    let (rgb, color) = t.color();
    let name = player.name(&*host).unwrap_or_default();
    let _ = host.commands().run_command(&format!(
        "title {name} actionbar {{\"translate\":\"{key}\",\"color\":\"gray\",\"with\":[{{\"translate\":\"transmission.mekanism.{}\"}},{{\"translate\":\"side_data.mekanism.{}\",\"color\":\"{rgb}\"}},{{\"translate\":\"color.mekanism.{color}\",\"color\":\"{rgb}\"}}]}}",
        transmission.lang(),
        t.name(),
    ));
    Some(InteractionResult::Success)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_noted_capacity_caps_the_games() {
        let mut nbt = Compound::new();
        assert_eq!(energy_capacity(Some(&nbt), 50_000), 50_000);
        note_energy_capacity(&mut nbt, 1_000);
        assert_eq!((energy_capacity(Some(&nbt), 50_000), energy_capacity(Some(&nbt), 500), energy_capacity(None, 7)), (1_000, 500, 7));
        note_energy_capacity(&mut nbt, i64::MAX);
        assert_eq!(energy_capacity(Some(&nbt), u32::MAX), i32::MAX as u32);
    }

    #[test]    fn an_energy_cube_gives_out_of_its_front_until_configured() {
        let empty = Compound::new();
        assert_eq!(cube_out_sides(&empty, Direction::Up), vec![Direction::Up]);
        assert_eq!(cube_out_sides(&empty, Direction::East), vec![Direction::East]);
        let mut faces = cube_defaults();
        faces[Relative::Back as usize] = DataType::InputOutput;
        let data = write(&empty, Transmission::Energy, faces);
        assert_eq!(cube_out_sides(&data, Direction::North), vec![Direction::North, Direction::South]);
        let off = write_eject(&data, Transmission::Energy, false);
        assert!(cube_out_sides(&off, Direction::North).is_empty());
        assert!(cube_supports(DataType::Output) && !cube_supports(DataType::Energy));
    }

    #[test]
    fn relative_sides_follow_mekanisms_table() {
        // A machine facing north: its right is west, its left east (`fromDirections`).
        assert_eq!(relative(Direction::North, Direction::North), Relative::Front);
        assert_eq!(relative(Direction::North, Direction::South), Relative::Back);
        assert_eq!(relative(Direction::North, Direction::West), Relative::Right);
        assert_eq!(relative(Direction::North, Direction::East), Relative::Left);
        assert_eq!(relative(Direction::North, Direction::Up), Relative::Top);
        assert_eq!(relative(Direction::East, Direction::North), Relative::Right);
        assert_eq!(relative(Direction::East, Direction::South), Relative::Left);
        // Facing up: turned about the x axis from north.
        assert_eq!(relative(Direction::Up, Direction::South), Relative::Top);
        assert_eq!(relative(Direction::Up, Direction::West), Relative::Right);
        assert_eq!(relative(Direction::Down, Direction::North), Relative::Top);
    }

    fn machine(extra: bool) -> ItemSlots {
        ItemSlots { inputs: vec![0], outputs: vec![2], energy: 3, extra: extra.then_some(1), pair: false, ..Default::default() }
    }

    #[test]
    fn an_energy_cube_takes_items_everywhere_and_gives_them_at_the_front() {
        use DataType::{Energy, Input, InputOutput, Output};
        let cube = ItemSlots { inputs: vec![1], outputs: vec![0], energy: NO_ENERGY, extra: None, pair: true, ..Default::default() };
        assert_eq!(cube.defaults(), [Output, Input, Input, Input, Input, Input]);
        assert!(!cube.supports(Energy) && cube.supports(InputOutput));
        // `alwaysAllow`: each face reaches its slot both ways.
        assert_eq!(cube.reach(Input), (vec![1], true, true));
        assert_eq!(cube.reach(Output), (vec![0], true, true));
        assert!(cube.takes_in(0) && cube.takes_in(1));
        // A charged item leaves the charge slot only when full, the discharge slot only when empty.
        assert!(!cube_leaves(10, 100, true) && cube_leaves(100, 100, true));
        assert!(!cube_leaves(10, 100, false) && cube_leaves(0, 100, false));
        let sides = BlockSides { items: Some(Arc::new(cube)), ..Default::default() };
        let d = menu_data(&Compound::new(), &sides);
        let (energy, eject, can) = shown(&d, Transmission::Energy).unwrap();
        assert_eq!(energy, cube_defaults());
        assert!(eject && can);
        assert!(!shown(&d, Transmission::Item).unwrap().2);
        let plain = ItemSlots { inputs: vec![0], outputs: vec![1], energy: NO_ENERGY, extra: None, pair: false, ..Default::default() };
        assert_eq!(plain.defaults(), [Input, Input, Output, Input, Input, Input]);
        assert_eq!(container_slots(&plain).0, vec![0]);
    }

    #[test]
    fn defaults_are_inputs_with_output_right_energy_back_and_extra_below() {
        use DataType::*;
        assert_eq!(machine(false).defaults(), [Input, Input, Output, Energy, Input, Input]);
        assert_eq!(machine(true).defaults(), [Input, Input, Output, Energy, Input, Extra]);
    }

    #[test]
    fn the_configurator_steps_through_the_supported_types_and_wraps() {
        use DataType::*;
        let m = machine(false);
        let steps: Vec<DataType> = std::iter::successors(Some(None), |t| Some(t.next(|x| m.supports(x)))).take(6).collect();
        assert_eq!(steps, [None, Input, Output, InputOutput, Energy, None]);
        assert_eq!(Energy.next(|x| machine(true).supports(x)), Extra);
        assert_eq!(Input.next(energy_supports), None);
    }

    #[test]
    fn a_face_reaches_the_slots_of_its_type() {
        let m = machine(true);
        assert_eq!(m.reach(DataType::Input), (vec![0], true, false));
        assert_eq!(m.reach(DataType::Output), (vec![2], false, true));
        assert_eq!(m.reach(DataType::InputOutput), (vec![0, 2], true, true));
        assert_eq!(m.reach(DataType::Energy), (vec![3], true, true));
        assert_eq!(m.reach(DataType::Extra), (vec![1], true, true));
        assert_eq!(m.reach(DataType::None).0, Vec::<usize>::new());
    }

    #[test]
    fn a_saved_configuration_reads_back_and_keeps_the_other_types() {
        use DataType::*;
        let m = machine(false);
        let set = [None, Output, Input, Energy, InputOutput, Input];
        let data = write(&Compound::new(), Transmission::Item, set);
        assert_eq!(read(&data, Transmission::Item, m.defaults()), set);
        assert_eq!(read(&data, Transmission::Energy, [Input; 6]), [Input; 6]);
        let both = write(&data, Transmission::Energy, [None; 6]);
        assert_eq!(read(&both, Transmission::Item, m.defaults()), set);
        assert_eq!(read(&both, Transmission::Energy, [Input; 6]), [None; 6]);
    }

    #[test]
    fn every_chemical_machine_has_mekanisms_chemical_preset() {
        for def in &crate::chem_machines::CHEM_MACHINES {
            assert!(chem_config(def.id).is_some(), "{}", def.id);
        }
        // `CHEMICAL_INFUSING`: left input 1, right input 2, front output, the rest closed.
        let infuser = chem_config("mekanism:chemical_infuser").unwrap();
        assert_eq!(infuser.defaults[Relative::Left as usize], DataType::Input1);
        assert_eq!(infuser.defaults[Relative::Front as usize], DataType::Output);
        assert_eq!(infuser.defaults[Relative::Top as usize], DataType::None);
        assert_eq!(infuser.reach(DataType::Input2).unwrap().tanks, vec![1]);
        // The centrifuge's top is closed and its front drains the output tank.
        let centrifuge = chem_config("mekanism:isotopic_centrifuge").unwrap();
        assert_eq!(centrifuge.defaults[Relative::Top as usize], DataType::None);
        assert!(centrifuge.reach(DataType::Output).unwrap().drain);
        assert!(!centrifuge.supports(DataType::Input1));
    }

    #[test]
    fn fluid_sides_follow_mekanisms_presets() {
        // `INPUT_ONLY` on the washer: every face fills, nothing ejects.
        let washer = fluid_config("mekanism:chemical_washer").unwrap();
        assert_eq!(washer.defaults, [DataType::Input; 6]);
        assert!(!washer.can_eject() && !washer.eject);
        // `OUT_EJECT` on the rotary condensentrator: the right face ejects its one tank.
        let rotary = fluid_config("mekanism:rotary_condensentrator").unwrap();
        assert!(rotary.eject);
        assert_eq!(fluid_eject_sides(&Compound::new(), Direction::North, &rotary, 0), vec![Direction::West]);
        assert!(fluid_config("mekanism:chemical_oxidizer").is_none());
    }

    #[test]
    fn the_eject_toggle_stops_and_restarts_ejecting() {
        let oxidizer = chem_config("mekanism:chemical_oxidizer").unwrap();
        let off = write_eject(&Compound::new(), Transmission::Chemical, false);
        assert!(eject_sides(&off, Direction::North, &oxidizer, 0).is_empty());
        let on = write_eject(&off, Transmission::Chemical, true);
        assert_eq!(eject_sides(&on, Direction::North, &oxidizer, 0), vec![Direction::West]);
        // Advanced machines don't eject by default (`OUT_NO_EJECT`); the toggle keeps faces.
        assert!(!chem_config("mekanism:osmium_compressor").unwrap().eject);
        let faces = write(&on, Transmission::Chemical, [DataType::Output; 6]);
        assert!(ejecting(&faces, Transmission::Chemical, false));
        assert_eq!(DataType::Input.previous(|t| matches!(t, DataType::None | DataType::Input)), DataType::None);
    }

    #[test]
    fn outputs_eject_only_through_their_faces() {
        let oxidizer = chem_config("mekanism:chemical_oxidizer").unwrap();
        // Facing north, the right face (west) is the output.
        assert_eq!(eject_sides(&Compound::new(), Direction::North, &oxidizer, 0), vec![Direction::West]);
        let separator = chem_config("mekanism:electrolytic_separator").unwrap();
        assert_eq!(eject_sides(&Compound::new(), Direction::North, &separator, 0), vec![Direction::East]);
        assert_eq!(eject_sides(&Compound::new(), Direction::North, &separator, 1), vec![Direction::West]);
        let tank = chem_config("mekanism:basic_chemical_tank").unwrap();
        assert_eq!(eject_sides(&Compound::new(), Direction::South, &tank, 0), vec![Direction::South]);
    }

    #[test]
    fn transporter_configuration_round_trips_through_the_menu_data() {
        let sides = BlockSides { items: Some(Arc::new(ItemSlots { inputs: vec![0], outputs: vec![1], energy: 2, ..Default::default() })), ..Default::default() };
        let mut data = Compound::new();
        assert_eq!(ejector(&data), Ejector::default());
        press(&mut data, &sides, button::STRICT);
        press(&mut data, &sides, button::OUT_COLOR + 1);
        press(&mut data, &sides, button::IN_COLOR + 10 * 5);
        press(&mut data, &sides, button::IN_COLOR + 10 * 5);
        let e = ejector(&data);
        assert!(e.strict);
        // Back from none is the last colour; on twice from none is the second.
        assert_eq!(e.output, Some(17));
        assert_eq!(e.inputs, [None, None, None, None, None, Some(1)]);
        let d = menu_data(&data, &sides);
        assert!(d.iter().all(|v| (0..0x8000).contains(v)), "fits a signed short");
        assert_eq!(shown_ejector(&d), e);
        press(&mut data, &sides, button::IN_COLOR + 10 * 5 + 2);
        assert_eq!(ejector(&data).inputs[5], None);
        // The side configuration is kept.
        press(&mut data, &sides, button::BUTTONS);
        assert!(ejector(&data).strict);
    }
}
