//! Side configuration for machines and factories (`TileComponentConfig`): which slots each face
//! reaches and whether energy goes in there, kept per block entity and changed with the
//! configurator.
//!
//! Each face holds a data type per transmission type, by its side relative to the machine's
//! facing (front, left, right, back, top, bottom). Mekanism's defaults: every face is an input,
//! except the right, which is the output, the back, which reaches the energy slot, and the bottom
//! of a machine with an extra slot, which reaches that slot (`AttachedSideConfig.LightConfigInfo`
//! `MACHINE` and `EXTRA_MACHINE`). Energy goes in on every face (`INPUT_ONLY`).
//!
//! Hoppers, transporters and other mods reach the slots through the `ITEMS` capability, which
//! this answers ahead of the game for each face: a narrowed view of the game's own handler (the
//! one without a side, which reaches every slot).

use mod_api::{
    BlockEntityTypeKey, BlockKey, BlockSide, HostSide, UseOnEvent, Compound, Direction, EnergyHandler, Host, InteractionResult, ItemResource, ItemStack, LevelRef, Registrar, ResourceHandler,
    ServerHost, Tag, Transaction, UseItemOnEvent, ENERGY, ITEMS,
};
use std::cell::Cell;
use std::sync::{Arc, Mutex, OnceLock};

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

/// A transmission type the configurator sets (`TransmissionType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transmission {
    Item,
    Energy,
}

impl Transmission {
    fn key(self) -> &'static str {
        match self {
            Transmission::Item => "item",
            Transmission::Energy => "energy",
        }
    }
}

/// A machine's slots as its item configuration groups them (`setupItemIOConfig`, with
/// `setupItemIOExtraConfig`'s extra slot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemSlots {
    pub inputs: Vec<usize>,
    pub outputs: Vec<usize>,
    pub energy: usize,
    pub extra: Option<usize>,
}

impl ItemSlots {
    /// The defaults: `EXTRA_MACHINE` with an extra slot, else `MACHINE`.
    pub fn defaults(&self) -> [DataType; 6] {
        let mut sides = [DataType::Input; 6];
        sides[Relative::Right as usize] = DataType::Output;
        sides[Relative::Back as usize] = DataType::Energy;
        if self.extra.is_some() {
            sides[Relative::Bottom as usize] = DataType::Extra;
        }
        sides
    }

    pub fn supports(&self, t: DataType) -> bool {
        match t {
            DataType::None | DataType::Input | DataType::Output | DataType::InputOutput | DataType::Energy => true,
            DataType::Extra => self.extra.is_some(),
            _ => false,
        }
    }

    /// What a face of type `t` reaches: its slots, then whether it puts in and takes out
    /// (`InventorySlotInfo`).
    pub fn reach(&self, t: DataType) -> (Vec<usize>, bool, bool) {
        match t {
            DataType::Input => (self.inputs.clone(), true, false),
            DataType::Output => (self.outputs.clone(), false, true),
            DataType::InputOutput => (self.inputs.iter().chain(&self.outputs).copied().collect(), true, true),
            DataType::Energy => (vec![self.energy], true, true),
            DataType::Extra => (self.extra.into_iter().collect(), true, true),
            _ => (Vec::new(), false, false),
        }
    }

    /// Whether anything may be put into `slot` from outside: inputs, the extra slot and the
    /// energy slot, never an output (`OutputInventorySlot`).
    fn takes_in(&self, slot: usize) -> bool {
        self.inputs.contains(&slot) || self.extra == Some(slot) || self.energy == slot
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
fn facing(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Direction {
    level.block_property(host, pos, "facing").and_then(|f| crate::transfer::direction(&f)).unwrap_or(Direction::North)
}

/// The data type of face `side` of the machine at `at`.
fn type_at(host: &mut dyn ServerHost, at: BlockSide, side: Direction, transmission: Transmission, defaults: [DataType; 6]) -> DataType {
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

/// One face's view of a machine's slots.
struct Sided {
    at: BlockSide,
    slots: Vec<usize>,
    can_in: bool,
    can_out: bool,
    layout: Arc<ItemSlots>,
    charges: EnergySlotRule,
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
        self.may_insert(&*host, slot, resource) && game_items(host, self.at).is_some_and(|h| h.is_valid(host, slot, resource))
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &ItemResource, amount: u32) -> u32 {
        let Some(slot) = self.slot(index) else { return 0 };
        if !self.may_insert(&*host, slot, resource) {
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
        game_items(host, self.at).map_or(0, |h| h.extract(host, tx, slot, resource, amount))
    }
}

/// A face that takes no energy.
struct Closed;

impl EnergyHandler for Closed {
    fn amount(&self, _: &mut dyn ServerHost) -> u32 {
        0
    }
    fn capacity(&self, _: &mut dyn ServerHost) -> u32 {
        0
    }
    fn insert(&self, _: &mut dyn ServerHost, _: &Transaction, _: u32) -> u32 {
        0
    }
    fn extract(&self, _: &mut dyn ServerHost, _: &Transaction, _: u32) -> u32 {
        0
    }
}

/// Every slot the game's container must open for the narrowed views: all but the upgrades in,
/// and out. The views decide what each face may do.
pub fn container_slots(layout: &ItemSlots) -> (Vec<usize>, Vec<usize>) {
    let mut ins: Vec<usize> = layout.inputs.clone();
    ins.extend(layout.extra);
    ins.push(layout.energy);
    let mut outs = ins.clone();
    outs.extend(&layout.outputs);
    outs.sort_unstable();
    (ins, outs)
}

/// Answers `ITEMS` and `ENERGY` for block entity type `kind` by its side configuration.
/// Without a side, a caller reaches the inputs and the extra slot to put in and the outputs to
/// take out, as before side configuration.
pub fn provide(r: &mut dyn Registrar, block: BlockKey, kind: &BlockEntityTypeKey, layout: ItemSlots, charges: EnergySlotRule) {
    let layout = Arc::new(layout);
    CONFIGURABLE.lock().unwrap().push((block, layout.clone()));
    r.block_part(block, Configurable);
    let items = layout.clone();
    r.block_entity_capability_before_game(&ITEMS, kind, move |host, at| {
        if INNER.with(Cell::get) {
            return None;
        }
        let (slots, can_in, can_out) = match at.side {
            Some(side) => items.reach(type_at(host, at, side, Transmission::Item, items.defaults())),
            None => {
                let mut slots: Vec<usize> = items.inputs.iter().chain(&items.extra).chain(&items.outputs).copied().collect();
                slots.sort_unstable();
                (slots, true, true)
            }
        };
        let without_side = at.side.is_none();
        let handler = Sided { at, slots, can_in, can_out, layout: items.clone(), charges };
        if without_side {
            return Some(Box::new(NoSide(handler)) as Box<dyn ResourceHandler<ItemResource>>);
        }
        Some(Box::new(handler) as Box<dyn ResourceHandler<ItemResource>>)
    });
    r.block_entity_capability_before_game(&ENERGY, kind, move |host, at| {
        let side = at.side?;
        (type_at(host, at, side, Transmission::Energy, [DataType::Input; 6]) == DataType::None).then(|| Box::new(Closed) as Box<dyn EnergyHandler>)
    });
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

static CONFIGURATOR: OnceLock<mod_api::ItemKey> = OnceLock::new();

/// The configurator's mode, from its `mekanism:configurator_mode` component
/// (`ConfiguratorMode`'s serialized names); `configurate_items` when it has none.
pub fn configurator_mode(stack: &ItemStack) -> String {
    let nbt = stack.components().map(|c| c.as_nbt());
    match nbt.as_ref().and_then(|n| n.get(&"mekanism:configurator_mode".into())) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => "configurate_items".into(),
    }
}

/// The blocks with a side configuration, and their slots.
static CONFIGURABLE: Mutex<Vec<(BlockKey, Arc<ItemSlots>)>> = Mutex::new(Vec::new());

/// A configurator click on face `face` of the block at `pos` (`ItemConfigurator.useOn` in a
/// configurating mode): says the face's type, or with sneak steps it to the next. None when the
/// block has no side configuration or the configurator is in another mode.
fn click(host: &mut dyn ServerHost, pos: [i32; 3], face: [i32; 3], player: u128, stack: &ItemStack) -> Option<InteractionResult> {
    if Some(stack.item()) != CONFIGURATOR.get().copied() {
        return None;
    }
    let transmission = match configurator_mode(stack).as_str() {
        "configurate_items" => Transmission::Item,
        "configurate_energy" => Transmission::Energy,
        _ => return None,
    };
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    let block = level.block(&*host, pos)?;
    let layout = CONFIGURABLE.lock().unwrap().iter().find(|(k, _)| *k == block).map(|(_, l)| l.clone())?;
    let side = Direction::ALL.into_iter().find(|d| d.normal() == face)?;
    let entity = host.block_entity(level, pos)?;
    let data = entity.data(&*host)?;
    let (defaults, supports): ([DataType; 6], Box<dyn Fn(DataType) -> bool>) = match transmission {
        Transmission::Item => (layout.defaults(), Box::new(move |t| layout.supports(t))),
        Transmission::Energy => ([DataType::Input; 6], Box::new(energy_supports)),
    };
    let rel = relative(facing(&*host, level, pos), side) as usize;
    let mut sides = read(&data, transmission, defaults);
    let sneaking = player.entity().is_shift_key_down(&*host) == Some(true);
    let key = if sneaking {
        sides[rel] = sides[rel].next(supports);
        let _ = entity.merge_data(host, write(&data, transmission, sides));
        "configurator.mekanism.toggle_mode"
    } else {
        "configurator.mekanism.view_mode"
    };
    let t = sides[rel];
    let (rgb, color) = t.color();
    let name = player.name(&*host).unwrap_or_default();
    let _ = host.commands().run_command(&format!(
        "title {name} actionbar {{\"translate\":\"{key}\",\"color\":\"gray\",\"with\":[{{\"translate\":\"transmission.mekanism.{}\"}},{{\"translate\":\"side_data.mekanism.{}\",\"color\":\"{rgb}\"}},{{\"translate\":\"color.mekanism.{color}\",\"color\":\"{rgb}\"}}]}}",
        transmission_lang(transmission),
        t.name(),
    ));
    Some(InteractionResult::Success)
}

/// A plain configurator click on a machine: the block hears it first, ahead of its menu.
struct Configurable;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Configurable {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let c = event.click;
        click(host, c.pos, c.hit.face, c.player, c.stack?)
    }
}

/// A sneaking click goes to the item, the block passed over (vanilla's secondary use): steps a
/// transmitter's side or a machine's face.
struct Configurator;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Configurator {
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        if let Some(done) = crate::transporters::configure(host, event.pos, &event.hit, event.player) {
            return Some(done);
        }
        click(host, event.pos, event.face, event.player, event.stack)
    }
}

fn transmission_lang(t: Transmission) -> &'static str {
    match t {
        Transmission::Item => "items",
        Transmission::Energy => "energy",
    }
}

/// Resolves the configurator's key once, at registration.
pub fn register(r: &mut dyn Registrar) {
    let configurator = r.item_key("mekanism:configurator");
    let _ = CONFIGURATOR.set(configurator);
    r.item_part(configurator, Configurator);
}

#[cfg(test)]
mod tests {
    use super::*;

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
        ItemSlots { inputs: vec![0], outputs: vec![2], energy: 3, extra: extra.then_some(1) }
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
}
