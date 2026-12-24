//! The dynamic tank (`TankMultiblockData`, `TankValidator`): a hollow cuboid of dynamic tank
//! casing, valves and structural glass that holds one fluid or one chemical.
//!
//! The shape is Mekanism's `CuboidStructureValidator`: 3 to 18 blocks along each axis, every
//! edge a dynamic tank casing, every other wall block a casing, valve or structural glass, and
//! air inside. It holds 16,000 buckets per block of the whole cuboid, walls included
//! (`setShape`, `dynamicTankFluidPerTank` = `16_000L * BUCKET_VOLUME`), of one fluid or one
//! chemical at a time
//! (`MergedTank`).
//!
//! The tank finds its cuboid with `crate::cuboid`: casing is the frame, valves and glass the
//! faces, and the inside air.
//!
//! The contents live in the block entity of the cuboid's lowest corner (a casing, as every
//! corner is), not in a world-wide cache as Mekanism keeps them, so breaking that corner loses
//! them; breaking any other block keeps them for when the same cuboid forms again.
//!
//! Valves answer `FLUIDS` and this mod's `mekanism:chemical` on every face. A click with a
//! bucket or other fluid container on any casing or valve fills or empties it
//! (`TileEntityDynamicTank.onActivate`); any other click on a formed tank opens its screen
//! (`GuiDynamicTank`): the merged gauge, what it holds and its capacity, and an input and output
//! slot that fill or empty fluid containers as the container edit mode tab says (both, fill,
//! empty; `HybridInventorySlot.handleTank`). The slots and the mode belong to the tank: its
//! lowest corner keeps them, and every block of the shell opens that corner's menu
//! (`mb_slots.rs`).
//!
//! The contents are drawn inside the tank (`RenderDynamicTank`) by the corner's block entity: a
//! fluid at the height its fill reaches (in thousandths of a block per block of height, as
//! Mekanism's stages), a gaseous chemical filling the whole inside, more opaque as it fills.

use crate::chemical::ChemicalStack;
use crate::machine::Stack;
use crate::transfer::{ChemicalHandler, CHEMICAL};
use mod_api::{
    fluid_util, BlockEntityEvent, BlockKey, BlockSide, Compound, FluidResource, FluidStack, Host, HostTransaction, InteractionResult, LevelRef, LevelSide,
    Registrar, ResourceHandler, ServerHost, Tag, Transaction, UseItemOnEvent, FLUIDS,
};
use crate::cuboid::{Cell, Cuboid};
use std::sync::OnceLock;

/// Millibuckets per block of the cuboid (`dynamicTankFluidPerTank`: 16,000 buckets).
pub fn per_block() -> u64 {
    crate::config::general::DYNAMIC_TANK_FLUID_PER_TANK.get() as u64
}
/// Where the corner keeps the contents.
const KEY: &str = "dynamic_tank";

fn capacity(tank: &Cuboid) -> u64 {
    tank.volume() * per_block()
}

/// What the corner sends its clients to draw: the cuboid's size, the fill in thousandths, and
/// the fluid or chemical.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Render {
    pub size: [i32; 3],
    pub fill: i32,
    pub id: String,
    pub chemical: bool,
}

impl Render {
    pub fn of(tank: &Cuboid, c: &Contents) -> Option<Self> {
        let id = c.fluid.clone().or_else(|| c.chemical.clone()).filter(|_| c.amount > 0)?;
        let size = std::array::from_fn(|i| tank.max[i] - tank.min[i] + 1);
        let fill = (c.amount as f64 / capacity(tank).max(1) as f64 * 1000.0).round().clamp(1.0, 1000.0) as i32;
        Some(Render { size, fill, id, chemical: c.chemical.is_some() })
    }

    pub fn write(&self, nbt: &mut Compound) {
        nbt.insert(RENDER.into(), Tag::IntArray(vec![self.size[0], self.size[1], self.size[2], self.fill, i32::from(self.chemical)]));
        nbt.insert(RENDER_ID.into(), Tag::String(self.id.as_str().into()));
    }

    pub fn read(nbt: &Compound) -> Option<Self> {
        let Some(Tag::IntArray(v)) = nbt.get(&RENDER.into()) else { return None };
        let Some(Tag::String(id)) = nbt.get(&RENDER_ID.into()) else { return None };
        let &[sx, sy, sz, fill, chemical] = v.as_slice() else { return None };
        Some(Render { size: [sx, sy, sz], fill, id: id.to_string_lossy(), chemical: chemical != 0 })
    }

    /// Whether it fills the whole inside (`MekanismAPITags.Chemicals.GASEOUS`).
    fn gaseous(&self) -> bool {
        let tags = crate::chemical::tags();
        self.chemical && ["mekanism:gaseous", "c:gaseous"].iter().any(|t| tags.get(*t).is_some_and(|s| s.contains(&self.id)))
    }

    /// The box drawn, in blocks from the corner (`ModelRenderer.getMaxY`, 0.01 in from the walls),
    /// and its colour for a chemical (`MekanismRenderer.getColorARGB`: gaseous ones fade in).
    pub fn bounds(&self) -> [f32; 6] {
        let height = (self.size[1] - 2).max(0);
        let stages = (height * 1000).max(1);
        let stage = if height == 0 { 1 } else if self.gaseous() { stages } else { (self.fill * height).min(stages) };
        let max_y = (height as f32 * stage as f32 / stages as f32 - 0.02).max(0.02);
        [1.01, 1.01, 1.01, (self.size[0] - 1) as f32 - 0.01, 1.0 + max_y, (self.size[2] - 1) as f32 - 0.01]
    }

    pub fn argb(&self) -> u32 {
        let tint = crate::chemical::tint(&self.id) & 0x00FF_FFFF;
        let alpha = if self.gaseous() { (self.fill as f32 / 1000.0 + 0.2).min(1.0) } else { 1.0 };
        ((alpha * 255.0).round() as u32) << 24 | tint
    }
}

const RENDER: &str = "render";
const RENDER_ID: &str = "render_id";
/// The fluid whose plain look (`mekanism:mek_liquid/liquid`) a chemical is drawn with, in its
/// own colour.
const CHEMICAL_LOOK: &str = "mekanism:hydrogen";

struct Keys {
    casing: BlockKey,
    valve: BlockKey,
    glass: BlockKey,
    air: [BlockKey; 3],
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn cell_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Cell {
    let Some(keys) = KEYS.get() else { return Cell::Unknown };
    match level.block(host, pos) {
        None => Cell::Unknown,
        Some(k) if k == keys.casing => Cell::Frame,
        Some(k) if k == keys.valve || k == keys.glass => Cell::Face,
        Some(k) if keys.air.contains(&k) => Cell::Air,
        Some(_) => Cell::Other,
    }
}

/// The tank the block at `pos` is part of, if formed.
pub fn tank_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Cuboid> {
    crate::cuboid::cached("dynamic_tank", host, level, pos, |p| cell_at(host, level, p))
}

/// What a tank holds: one fluid or one chemical, by id, and how much.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub fluid: Option<String>,
    pub chemical: Option<String>,
    pub amount: u64,
}

impl Contents {
    pub fn read(data: &Compound) -> Self {
        let Some(Tag::Compound(c)) = data.get(&KEY.into()) else { return Self::default() };
        let text = |k: &str| match c.get(&k.into()) {
            Some(Tag::String(s)) => Some(s.to_string_lossy()).filter(|s| !s.is_empty()),
            _ => None,
        };
        let amount = match c.get(&"amount".into()) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            Some(Tag::Int(v)) => (*v).max(0) as u64,
            _ => 0,
        };
        let out = Contents { fluid: text("fluid"), chemical: text("chemical"), amount };
        if out.amount == 0 { Self::default() } else { out }
    }

    /// Every key, empty ones too: the patch is merged into the corner's data, so a key left out
    /// would keep its old value.
    pub fn write(&self) -> Compound {
        let mut c = Compound::new();
        let held = self.amount > 0;
        let name = |v: &Option<String>| v.as_deref().filter(|_| held).unwrap_or_default().into();
        c.insert("fluid".into(), Tag::String(name(&self.fluid)));
        c.insert("chemical".into(), Tag::String(name(&self.chemical)));
        c.insert("amount".into(), Tag::Long(self.amount as i64));
        let mut patch = Compound::new();
        patch.insert(KEY.into(), Tag::Compound(c));
        patch
    }

    /// Puts up to `amount` of fluid `fluid` (or chemical, with `chemical`) in a tank of
    /// `capacity`: how much went. A tank holding the other kind, or another of the same kind,
    /// takes none (`MergedTank`).
    pub fn fill(&mut self, id: &str, chemical: bool, amount: u64, capacity: u64) -> u64 {
        let (same, other) = if chemical { (&self.chemical, &self.fluid) } else { (&self.fluid, &self.chemical) };
        if self.amount > 0 && (other.is_some() || same.as_deref() != Some(id)) {
            return 0;
        }
        let went = amount.min(capacity.saturating_sub(self.amount));
        if went > 0 {
            if chemical {
                self.chemical = Some(id.to_owned());
                self.fluid = None;
            } else {
                self.fluid = Some(id.to_owned());
                self.chemical = None;
            }
            self.amount += went;
        }
        went
    }

    /// Takes up to `amount` of what it holds out, if it is fluid (or chemical) `id` (any, when
    /// none is named): how much came.
    pub fn drain(&mut self, id: Option<&str>, chemical: bool, amount: u64) -> u64 {
        let held = if chemical { &self.chemical } else { &self.fluid };
        if self.amount == 0 || held.is_none() || id.is_some_and(|i| held.as_deref() != Some(i)) {
            return 0;
        }
        let came = amount.min(self.amount);
        self.amount -= came;
        if self.amount == 0 {
            *self = Self::default();
        }
        came
    }
}

/// The tank at `at` (formed), its contents and the corner keeping them.
fn open(host: &mut dyn ServerHost, at: &BlockSide) -> Option<(Cuboid, mod_api::BlockEntityRef, Contents)> {
    let tank = tank_at(&*host, at.level, at.pos)?;
    let corner = host.block_entity(at.level, tank.min)?;
    let data = corner.data(&*host).unwrap_or_default();
    Some((tank, corner, Contents::read(&data)))
}

fn save(host: &mut dyn ServerHost, corner: mod_api::BlockEntityRef, contents: &Contents) -> bool {
    corner.merge_data(host, contents.write()).is_ok()
}

/// The tank's fluid side as `FLUIDS` sees it: one tank.
struct Fluids {
    at: BlockSide,
}

impl ResourceHandler<FluidResource> for Fluids {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, _: usize) -> Option<FluidResource> {
        let (_, _, c) = open(host, &self.at)?;
        let key = host.fluid_key(c.fluid.as_deref()?)?;
        Some(FluidResource::of(&FluidStack::new(key, 1)))
    }
    fn amount(&self, host: &mut dyn ServerHost, _: usize) -> u32 {
        open(host, &self.at).filter(|(_, _, c)| c.fluid.is_some()).map_or(0, |(_, _, c)| c.amount.min(u64::from(u32::MAX)) as u32)
    }
    fn capacity(&self, host: &mut dyn ServerHost, _: usize, _: &FluidResource) -> u32 {
        tank_at(&*host, self.at.level, self.at.pos).map_or(0, |t| capacity(&t).min(u64::from(u32::MAX)) as u32)
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some(key) = resource.fluid().key() else { return 0 };
        let id = key.id(&*host);
        let Some((tank, corner, mut c)) = open(host, &self.at) else { return 0 };
        let went = c.fill(&id, false, u64::from(amount), capacity(&tank));
        if went > 0 && !save(host, corner, &c) {
            return 0;
        }
        if went > 0 {
            crate::mb_render::valve_used(&*host, self.at.level, self.at.pos);
        }
        went as u32
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, _: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some(key) = resource.fluid().key() else { return 0 };
        let id = key.id(&*host);
        let Some((_, corner, mut c)) = open(host, &self.at) else { return 0 };
        let came = c.drain(Some(&id), false, u64::from(amount));
        if came > 0 && !save(host, corner, &c) {
            return 0;
        }
        if came > 0 {
            crate::mb_render::valve_used(&*host, self.at.level, self.at.pos);
        }
        came as u32
    }
}

/// The tank's chemical side as this mod's `mekanism:chemical` sees it.
struct Chemicals {
    at: BlockSide,
}

impl ChemicalHandler for Chemicals {
    fn tanks(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn contents(&self, host: &mut dyn ServerHost, _: usize) -> Option<ChemicalStack> {
        let (_, _, c) = open(host, &self.at)?;
        Some(ChemicalStack { id: c.chemical?, amount: c.amount })
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: &str, amount: u64) -> u64 {
        let Some((tank, corner, mut c)) = open(host, &self.at) else { return 0 };
        let went = c.fill(chemical, true, amount, capacity(&tank));
        if went > 0 && !save(host, corner, &c) {
            return 0;
        }
        went
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, chemical: Option<&str>, amount: u64) -> Option<ChemicalStack> {
        let (_, corner, mut c) = open(host, &self.at)?;
        let id = c.chemical.clone()?;
        let came = c.drain(chemical, true, amount);
        if came == 0 || !save(host, corner, &c) {
            return None;
        }
        Some(ChemicalStack { id, amount: came })
    }
}

/// The container edit modes (`ContainerEditMode`): both, fill (the item), empty (the item).
pub const MODES: [&str; 3] = ["both", "fill", "empty"];
pub(crate) const MODE_KEY: &str = "edit_mode";
/// Menu data: the tank, then the edit mode.
pub const DATA: usize = crate::mb_screen::TANK + 1;
/// The edit mode tab, right of the panel (`GuiContainerEditModeTab`).
pub(crate) const MODE_TAB: [f32; 4] = [176.0, 138.0, 26.0, 18.0];
const INPUT: usize = 0;
const OUTPUT: usize = 1;
/// What a broken corner leaves for the tank that forms there next (`TankCache`): the contents and
/// the edit mode. A block that isn't the corner but still has a mode of its own (saved before the
/// tank kept it) hands it over the same way.
const CACHED: &[&str] = &[KEY, MODE_KEY];
/// In the corner's data: the block whose slots hold the tank's containers.
const SLOTS_AT: &str = "slots_at";

fn slots_at(corner: &Compound) -> Option<[i32; 3]> {
    match corner.get(&SLOTS_AT.into()) {
        Some(Tag::IntArray(v)) => v.as_slice().try_into().ok(),
        _ => None,
    }
}

/// Mekanism's two slots belong to the tank, whichever block opened the screen. Adapted: a menu's
/// slots are those of the block clicked, so the containers follow the screen: the viewed block at
/// `pos` takes them from the block that has them (`corner` data's `slots_at`), unless someone is
/// looking at that one too. Returns whether `pos` is now the block to look for them in.
fn share_slots(host: &mut dyn ServerHost, level: LevelRef, tank: &Cuboid, pos: [i32; 3], corner: &Compound, items: &mut [Option<mod_api::ItemStack>]) -> bool {
    let has_items = items.iter().any(Option::is_some);
    let at = slots_at(corner);
    if at == Some(pos) {
        return false;
    }
    let other = at.filter(|p| tank_at(&*host, level, *p).is_some_and(|t| t.min == tank.min)).and_then(|p| Some((p, host.block_entity(level, p)?)));
    let held = other.map(|(_, e)| [INPUT, OUTPUT].map(|i| e.item_slot(&*host, i as u32).ok().flatten())).unwrap_or_default();
    let Some((from, entity)) = other.filter(|_| held.iter().any(Option::is_some)) else { return has_items };
    if has_items || crate::mb_screen::viewed(host.dimension(), from) {
        return false;
    }
    let emptied: Result<(), ()> = host.transaction(|h, tx| {
        for i in [INPUT, OUTPUT] {
            entity.set_item_slot(h, tx, i as u32, None).map_err(|_| ())?;
        }
        Ok(())
    });
    if emptied.is_err() {
        return false;
    }
    for (slot, stack) in items.iter_mut().zip(held) {
        *slot = stack;
    }
    true
}

pub(crate) fn mode_of(nbt: &Compound) -> usize {
    match nbt.get(&MODE_KEY.into()) {
        Some(Tag::Byte(v)) => (*v as usize).min(2),
        _ => 0,
    }
}

/// Which way a container goes this tick: `Some(true)` the item into the tank, `Some(false)` the
/// tank into the item, as the mode says; in both, whichever the item can (`BOTH`'s first try is
/// filling the item, then emptying it).
pub fn direction(mode: usize, item_holds_fluid: bool) -> bool {
    match mode {
        1 => false,
        2 => true,
        _ => item_holds_fluid,
    }
}

/// Fills or empties one container from the input slot against the tank, as `mode` says, and
/// moves it to the output once it can't go further. Returns whether anything changed.
pub(crate) fn handle_container(host: &mut dyn ServerHost, items: &mut [Option<mod_api::ItemStack>], c: &mut Contents, capacity: u64, mode: usize) -> bool {
    use mod_api::HostTransaction;
    let max = |s: &mod_api::ItemStack| host.max_stack_size(s.item()).unwrap_or(64);
    let out_max = items[OUTPUT].as_ref().map_or(64, &max);
    let Some(input) = items[INPUT].clone() else { return false };
    let one = input.with_count(1);
    let held = c.clone();
    // Run the item's own fluid handler on a copy of one item, outside the world.
    let outcome: Result<(Contents, Option<mod_api::ItemStack>, bool), ()> = host.transaction(|h, tx| {
        let place = h.scratch_slots(tx, one.clone()).ok().flatten().ok_or(())?;
        let cap = place.capability(h, &mod_api::ITEM_FLUIDS).ok_or(())?;
        let mut tank = held.clone();
        let holds = (0..cap.size(h)).any(|i| cap.amount(h, i) > 0);
        let mut moved = false;
        if direction(mode, holds) {
            for i in 0..cap.size(h) {
                if cap.amount(h, i) == 0 {
                    continue;
                }
                let Some(resource) = cap.resource(h, i) else { continue };
                let Some(key) = resource.fluid().key() else { continue };
                let id = key.id(&*h);
                let room = tank.clone().fill(&id, false, u64::from(u32::MAX), capacity);
                let took = cap.extract(h, tx, i, &resource, room.min(u64::from(u32::MAX)) as u32);
                if took > 0 {
                    tank.fill(&id, false, u64::from(took), capacity);
                    moved = true;
                }
            }
        } else if let Some(id) = tank.fluid.clone().filter(|_| tank.amount > 0) {
            let key = h.fluid_key(&id).ok_or(())?;
            let resource = FluidResource::of(&FluidStack::new(key, 1));
            let went = cap.insert_any(h, tx, &resource, tank.amount.min(u64::from(u32::MAX)) as u32);
            if went > 0 {
                tank.drain(Some(&id), false, u64::from(went));
                moved = true;
            }
        }
        let after = h.scratch_take_slots(tx, &place).and_then(|(first, caught)| first.or(caught));
        Ok((tank, after, !moved))
    });
    let Ok((tank, after, done)) = outcome else {
        // Not a fluid container: Mekanism moves it out of the way.
        return move_out(items, &input, out_max);
    };
    if done {
        // Nothing moved: in both, Mekanism moves the container out of the way
        // (`tryFillOrMove`); in fill or empty it waits.
        return mode == 0 && move_out(items, &input, out_max);
    }
    {
        let Some(result) = after else { return false };
        // The changed item goes to the output (`InOutSlotResourceItemAccess`): only if it fits.
        if !fits(items[OUTPUT].as_ref(), &result, out_max) {
            return false;
        }
        *c = tank;
        take_one(items);
        put(items, result);
        true
    }
}

fn fits(out: Option<&mod_api::ItemStack>, stack: &mod_api::ItemStack, max: u32) -> bool {
    match out {
        None => true,
        Some(o) => o.stacks_with(stack) && o.count() + stack.count() <= max,
    }
}

fn take_one(items: &mut [Option<mod_api::ItemStack>]) {
    if let Some(s) = items[INPUT].take() {
        let left = s.count() - 1;
        items[INPUT] = (left > 0).then(|| s.with_count(left));
    }
}

fn put(items: &mut [Option<mod_api::ItemStack>], stack: mod_api::ItemStack) {
    items[OUTPUT] = Some(match items[OUTPUT].take() {
        Some(o) => o.with_count(o.count() + stack.count()),
        None => stack,
    });
}

/// Moves one input item that can't be used any further to the output, if it fits.
fn move_out(items: &mut [Option<mod_api::ItemStack>], input: &mod_api::ItemStack, max: u32) -> bool {
    let one = input.with_count(1);
    if !fits(items[OUTPUT].as_ref(), &one, max) {
        return false;
    }
    take_one(items);
    put(items, one);
    true
}

/// The casing, valves and glass: their block entity, and the click.
struct TankBlock;

#[mod_api::horizon_part]
impl mod_api::BlockPart for TankBlock {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        let level = player.level(&*host)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        tank_at(&*host, level, click.pos)?;
        // A fluid container fills from or empties into the tank, through its handler without a
        // side (`getDirectFluidHandler`), which every casing and valve answers.
        if fluid_util::interact_with_fluid_handler(host, player, click.hand, level, click.pos, None) {
            return Some(InteractionResult::Success);
        }
        // Anything else opens the screen, as an empty hand does (`TRY_WITH_EMPTY_HAND`).
        Some(InteractionResult::TryWithEmptyHand)
    }

    /// A formed tank's casing or valve opens its screen; glass, or an unformed tank, does nothing.
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(&*host)?;
        let formed = tank_at(&*host, level, event.click.pos);
        let glass = KEYS.get().is_some_and(|k| level.block(&*host, event.click.pos) == Some(k.glass));
        match formed {
            Some(tank) if glass => say(host, player, level, tank),
            Some(tank) => crate::mb_slots::open(host, player, event.click.player, level, tank.min, event.click.pos),
            None => Some(InteractionResult::Pass),
        }
    }
}

/// Says what the tank holds, where Mekanism's screen shows it.
fn say(host: &mut dyn ServerHost, player: mod_api::PlayerRef, level: LevelRef, tank: Cuboid) -> Option<InteractionResult> {
    let data = host.block_entity(level, tank.min).and_then(|e| e.data(&*host)).unwrap_or_default();
    let c = Contents::read(&data);
    let name = match (&c.fluid, &c.chemical) {
        (Some(f), _) => format!("{{\"translate\":\"block.{}\"}}", f.replacen(':', ".", 1)),
        (_, Some(g)) => format!("{{\"translate\":\"chemical.{}\"}}", g.replacen(':', ".", 1)),
        _ => "{\"translate\":\"gui.mekanism.empty\"}".to_owned(),
    };
    let amount = format!("{} / {}", c.amount, capacity(&tank));
    crate::configurator::actionbar(
        host,
        player,
        &format!("{{\"translate\":\"generic.mekanism.stored.mb\",\"color\":\"gray\",\"with\":[{name},\"{amount}\"]}}"),
    );
    Some(InteractionResult::Success)
}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for TankBlock {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// Only a block with something in its slots or its screen open does anything.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let pos = event.pos;
        // A cache of a tank broken here goes back once it forms again (`mb_cache.rs`).
        if (crate::mb_cache::pending(host, "dynamic_tank") || crate::mb_cache::holds("dynamic_tank", &event.entity.nbt))
            && let Some(level) = host.level(host.dimension())
            && let Some(t) = tank_at(&*host, level, pos)
            && crate::mb_cache::restore(host, level, "dynamic_tank", t.min, t.max, t.min, pos, &mut event.entity.nbt)
        {
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
        // A corner holding something keeps its clients' picture of it current.
        if Contents::read(&event.entity.nbt).amount > 0 || event.entity.nbt.contains_key(&RENDER.into()) {
            let level = host.level(host.dimension());
            let mut want = level.and_then(|l| tank_at(&*host, l, pos)).filter(|t| t.min == pos).and_then(|t| Render::of(&t, &Contents::read(&event.entity.nbt)));
            // The fill eases towards its target (`prevScale`, `MekanismUtils.getScale`).
            let had = Render::read(&event.entity.nbt);
            if let (Some(w), Some(h)) = (want.as_mut(), had.as_ref())
                && w.id == h.id
                && w.size == h.size
            {
                w.fill = crate::mb_render::ease(h.fill, w.fill).max(1);
            }
            if want != had {
                match want {
                    Some(r) => r.write(&mut event.entity.nbt),
                    None => {
                        event.entity.nbt.remove(&RENDER.into());
                        event.entity.nbt.remove(&RENDER_ID.into());
                    }
                }
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
        // The valves that moved fluid stream it (`IValveHandler.ValveData`).
        if let Some(level) = host.level(host.dimension()) {
            let valves = match tank_at(&*host, level, pos).filter(|t| t.min == pos) {
                Some(t) => crate::mb_render::active_valves(&*host, level, &t, pos),
                None => Vec::new(),
            };
            if crate::mb_render::write_valves(&mut event.entity.nbt, &valves) {
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
        // A valve's comparator reads the tank's fill (`TankMultiblockData.getMultiblockRedstoneLevel`).
        if let Some(level) = host.level(host.dimension())
            && KEYS.get().is_some_and(|k| level.block(&*host, pos) == Some(k.valve))
        {
            let signal = match tank_at(&*host, level, pos) {
                Some(tank) => {
                    let data = if pos == tank.min { event.entity.nbt.clone() } else { host.block_entity(level, tank.min).and_then(|e| e.data(&*host)).unwrap_or_default() };
                    crate::comparator::from_contents(u128::from(Contents::read(&data).amount), u128::from(capacity(&tank)))
                }
                None => 0,
            };
            crate::comparator::report(host, level, pos, signal);
        }
        let Some(level) = host.level(host.dimension()) else { return };
        let viewed = crate::mb_screen::viewed(host.dimension(), pos);
        let formed = tank_at(&*host, level, pos);
        if viewed && formed.is_none_or(|t| t.min != pos) {
            crate::mb_slots::close(host, level, pos);
        }
        let Some(tank) = formed else { return };
        {
            let entity = &mut *event.entity;
            if crate::mb_slots::settle(host, "dynamic_tank", tank.min, tank.max, pos, &mut entity.items, &mut entity.nbt) {
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
        // The rest is the tank's own tick, its keeper's.
        let has_items = event.entity.items.iter().any(Option::is_some);
        if pos != tank.min || (!has_items && !viewed) {
            return;
        }
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        if fields.items.len() < 2 {
            fields.items.resize(2, None);
        }
        if fields.data.len() < DATA {
            fields.data.resize(DATA, 0);
        }
        let mut c = Contents::read(&fields.nbt);
        let cap = capacity(&tank);
        let mode = mode_of(&data);
        if share_slots(host, level, &tank, pos, &data, &mut fields.items) {
            let mut patch = Compound::new();
            patch.insert(SLOTS_AT.into(), Tag::IntArray(pos.to_vec()));
            if corner {
                fields.nbt.extend(patch);
            } else if let Some(e) = host.block_entity(level, tank.min) {
                let _ = e.merge_data(host, patch);
            }
        }
        if has_items && handle_container(host, &mut fields.items, &mut c, cap, mode) {
            // Every key of the contents' compound is written, so replacing it is the merge.
            fields.nbt.extend(c.write());
        }
        let shown = crate::mb_screen::Tank {
            kind: if c.fluid.is_some() { 1 } else if c.chemical.is_some() { 2 } else { 0 },
            amount: c.amount,
            capacity: cap,
            tint: c.fluid.as_deref().map(crate::chem_machines::fluid_tint).or(c.chemical.as_deref().map(crate::chemical::tint)).unwrap_or(0),
            id: c.fluid.clone().or(c.chemical.clone()).unwrap_or_default(),
        };
        let mut values = shown.write();
        values.push(mode as i32);
        fields.data[..DATA].copy_from_slice(&values);
        if fields != before {
            *event.entity = fields;
            *event.reply = mod_api::BlockEntityTickReply::Changed;
        }
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let mut tag = Compound::new();
        if let Some(r) = Render::read(&event.entity.nbt) {
            r.write(&mut tag);
        }
        crate::mb_render::write_valves(&mut tag, &crate::mb_render::read_valves(&event.entity.nbt));
        Some(tag)
    }

    /// The contents inside the tank (`RenderDynamicTank`), drawn by the corner.
    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        let Some(r) = Render::read(&event.entity.nbt) else { return };
        let look = if r.chemical { CHEMICAL_LOOK } else { r.id.as_str() };
        let Some(key) = host.fluid_key(look) else { return };
        let mut options = mod_api::FluidBoxOptions::new(true, 0.0);
        if r.chemical {
            options = options.with_argb(r.argb());
        }
        let _ = event.draw.fluid_box(&FluidStack::new(key, 1), r.bounds(), options);
        // Streams from the valves that moved fluid (`RenderResizableCuboid.renderValves`).
        if !r.chemical {
            let layer = crate::mb_render::Layer {
                from: [1, 1, 1],
                size: [r.size[0] - 2, r.size[1] - 2, r.size[2] - 2],
                fill: r.fill,
                id: r.id.clone(),
                chemical: false,
                gaseous: false,
                shrunk: false,
            };
            for v in crate::mb_render::read_valves(&event.entity.nbt) {
                if let Some(b) = crate::mb_render::valve_box(&layer, v) {
                    let _ = event.draw.fluid_box(&FluidStack::new(key, 1), b, mod_api::FluidBoxOptions::new(true, 0.0));
                }
            }
        }
    }

    /// The mode is the tank's (`TankMultiblockData.editMode`), so the corner keeps it.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        // 0: next mode, 1: previous (`GuiInteraction.NEXT_MODE`, `PREVIOUS_MODE`).
        let step = match event.context.id {
            0 => 1,
            1 => 2,
            _ => return,
        };
        let pos = event.context.pos;
        let Some(level) = host.level(host.dimension()) else { return };
        let Some(tank) = tank_at(&*host, level, pos) else { return };
        let next = |nbt: &Compound| Tag::Byte(((mode_of(nbt) + step) % MODES.len()) as i8);
        if tank.min == pos {
            let mut fields = (*event.entity).clone();
            let mode = next(&fields.nbt);
            fields.nbt.insert(MODE_KEY.into(), mode);
            *event.entity = fields;
        } else if let Some(e) = host.block_entity(level, tank.min) {
            let mut patch = Compound::new();
            patch.insert(MODE_KEY.into(), next(&e.data(&*host).unwrap_or_default()));
            let _ = e.merge_data(host, patch);
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: 176.0,
            height: 166.0,
            slots: crate::machine::screen_slots(vec![Some([146.0, 21.0]), Some([146.0, 51.0])]),
            inventory_y: 84.0,
            inventory_x: 8.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::mb_screen::inside(event.at, MODE_TAB).then_some(if event.right { 1 } else { 0 })
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        if crate::mb_screen::inside(event.at, MODE_TAB) {
            event.lines.push(crate::mb_screen::tr(host, &format!("fluid_container.mekanism.{}", MODES[(d[DATA - 1] as usize).min(2)]), &[]));
        } else if crate::mb_screen::inside(event.at, GAUGE)
            && let Some(t) = crate::mb_screen::Tank::read(d)
        {
            let line = if t.kind == 0 {
                crate::mb_screen::tr(host, "gui.mekanism.empty", &[])
            } else {
                format!("{}: {} mB", t.name(host), crate::mb_screen::format(t.amount))
            };
            event.lines.push(line);
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let d = event.data;
        let Some(t) = crate::mb_screen::Tank::read(d).filter(|_| d.len() >= DATA) else { return };
        let [ox, oy] = event.origin;
        crate::gui::ARMOR_TANK.draw(&mut *event.draw, event.origin);
        let slots = [Some([146.0, 21.0]), Some([146.0, 51.0])];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &slots, |i| if i == 0 { crate::gui::SlotKind::Input } else { crate::gui::SlotKind::Output }, [8.0, 84.0]);
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        t.gauge(draw, at(GAUGE), t.tint);
        let mut lines = Vec::new();
        if t.kind == 0 {
            lines.push(crate::mb_screen::tr(host, "gui.mekanism.empty", &[]));
        } else {
            lines.push(format!("{}:", t.name(host)));
            lines.push(crate::mb_screen::tr(host, "generic.mekanism.mb", &[&crate::mb_screen::format(t.amount)]));
        }
        lines.push(crate::mb_screen::tr(host, "capacity.mekanism.generic", &[""]));
        lines.push(crate::mb_screen::tr(host, "generic.mekanism.mb", &[&crate::mb_screen::format(t.capacity)]));
        crate::mb_screen::inner_screen(draw, at([49.0, 21.0, 84.0, 46.0]), &lines, 0.7);
        draw.sprite("mekanism:arrow/down", [0.0, 0.0, 8.0, 10.0], at([150.0, 39.0, 8.0, 10.0]), None);
        // The container edit mode tab.
        let tab = at(MODE_TAB);
        crate::mb_screen::panel(draw, tab);
        let mode = MODES[(d[DATA - 1] as usize).min(2)];
        if !draw.sprite(&format!("mekanism:container_edit_mode/{mode}"), [0.0, 0.0, 18.0, 18.0], [tab[0] + 4.0, tab[1], 18.0, 18.0], None) {
            draw.text_scaled(&mode[..1].to_uppercase(), [tab[0] + 10.0, tab[1] + 5.0], 0xFF_40_40_40, false, 0.9);
        }
        // `GuiDynamicTank`: the title at y 6, the inventory label at (8, 74).
        crate::gui::title(draw, [ox, oy], &crate::mb_screen::tr(host, "gui.mekanism.dynamic_tank", &[]), [0.0, 176.0], 6.0);
        crate::gui::inventory_label(draw, [ox, oy], &crate::mb_screen::tr(host, "container.inventory", &[]), [8.0, 74.0]);
    }
}

/// The merged gauge (`GuiMergedTankGauge`, medium).
const GAUGE: [f32; 4] = [7.0, 16.0, 34.0, 56.0];

pub fn register(r: &mut dyn Registrar) {
    let casing = r.block_key("mekanism:dynamic_tank");
    crate::cuboid::register_pattern("dynamic_tank", casing);
    let valve = r.block_key("mekanism:dynamic_valve");
    let glass = r.block_key("mekanism:structural_glass");
    let air = [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")];
    crate::mb_cache::add_family("dynamic_tank", vec![casing], CACHED);
    crate::mb_slots::register(r, "mekanism:dynamic_tank");
    let _ = KEYS.set(Keys { casing, valve, glass, air });
    crate::gui::ARMOR_TANK.declare(r, "mekanism:dynamic_tank");
    for (name, block) in [("dynamic_tank", casing), ("dynamic_valve", valve)] {
        let id = format!("mekanism:{name}");
        r.block_container(
            &block,
            mod_api::ModContainer {
                slots: 2,
                inputs: vec![INPUT],
                outputs: vec![OUTPUT],
                menu: Some("mekanism:dynamic_tank".to_owned()),
                ..Default::default()
            },
        );
        let kind = r.block_entity_type(&crate::mek_id(name)).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, TankBlock).expect("mekanism dynamic tank type");
        crate::config::ber_range(r, &kind);
        let is_valve = block == valve;
        // Valves answer on every face; a casing only without a side (a bucket click).
        let on = move |side: Option<mod_api::Direction>| is_valve || side.is_none();
        r.block_entity_capability_offer(&FLUIDS, &kind, crate::transfer::only_on(on, |at| Box::new(Fluids { at }) as Box<dyn ResourceHandler<FluidResource>>));
        r.block_entity_capability_offer(&CHEMICAL, &kind, crate::transfer::only_on(on, |at| Box::new(Chemicals { at }) as Box<dyn ChemicalHandler>));
    }
    r.block_part(glass, TankBlock);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_contents_are_drawn_to_their_fill_inside_the_walls() {
        let tank = Cuboid { min: [0, 0, 0], max: [4, 5, 3] };
        let half = Contents { fluid: Some("minecraft:water".into()), chemical: None, amount: capacity(&tank) / 2 };
        let r = Render::of(&tank, &half).unwrap();
        assert_eq!((r.size, r.fill, r.chemical), ([5, 6, 4], 500, false));
        // Four blocks of inside height, half full: two blocks up from the floor, less 0.02.
        let b = r.bounds();
        assert_eq!([b[0], b[3], b[5]], [1.01, 3.99, 2.99]);
        assert!((b[4] - (1.0 + 2.0 - 0.02)).abs() < 1e-5);
        let mut nbt = Compound::new();
        r.write(&mut nbt);
        assert_eq!(Render::read(&nbt), Some(r));
        assert_eq!(Render::of(&tank, &Contents::default()), None);
        // A gaseous chemical fills it all, fading in; another chemical fills by level, opaque.
        let gas = Render { size: [5, 6, 4], fill: 300, id: "mekanismgenerators:deuterium".into(), chemical: true };
        assert!((gas.bounds()[4] - (1.0 + 4.0 - 0.02)).abs() < 1e-5);
        assert_eq!(gas.argb() >> 24, 128);
        let brine = Render { id: "mekanism:sulfuric_acid".into(), ..gas };
        assert_eq!(brine.argb() >> 24, 255);
        // A speck shows as the thinnest layer.
        let speck = Contents { amount: 1, ..half };
        assert_eq!(Render::of(&tank, &speck).unwrap().fill, 1);
    }

    #[test]
    fn the_edit_mode_picks_which_way_a_container_goes() {
        // The corner's cache takes the contents and the mode.
        let mut nbt = Contents { fluid: Some("minecraft:water".into()), chemical: None, amount: 5 }.write();
        assert!(crate::mb_cache::contents(&nbt, CACHED).1);
        nbt.insert(MODE_KEY.into(), Tag::Byte(2));
        let kept = crate::mb_cache::merge(&Contents::default().write(), &crate::mb_cache::contents(&nbt, CACHED).0);
        assert_eq!((Contents::read(&kept).amount, mode_of(&kept)), (5, 2));
        // A block with only a mode of its own hands that over; the tank's own mode wins.
        let mut mode = Compound::new();
        mode.insert(MODE_KEY.into(), Tag::Byte(1));
        assert!(crate::mb_cache::contents(&mode, CACHED).1);
        assert_eq!(mode_of(&crate::mb_cache::merge(&kept, &mode)), 2);
        nbt.insert(SLOTS_AT.into(), Tag::IntArray(vec![1, -2, 3]));
        assert_eq!(slots_at(&nbt), Some([1, -2, 3]));
        // Both: a full container empties into the tank, an empty one fills from it.
        assert!(direction(0, true));
        assert!(!direction(0, false));
        // Fill fills the item; empty empties it, whatever it holds.
        assert!(!direction(1, true));
        assert!(direction(2, false));
        assert_eq!(MODES.len(), 3);
    }

    #[test]
    fn a_tank_holds_sixteen_thousand_buckets_per_block() {
        let tank = Cuboid { min: [0, 0, 0], max: [4, 3, 5] };
        assert_eq!(capacity(&tank), 120 * 16_000_000);
    }

    #[test]
    fn the_tank_holds_one_fluid_or_one_chemical() {
        let mut c = Contents::default();
        assert_eq!(c.fill("minecraft:water", false, 1000, 5000), 1000);
        assert_eq!(c.fill("minecraft:lava", false, 1000, 5000), 0);
        assert_eq!(c.fill("mekanism:hydrogen", true, 1000, 5000), 0);
        assert_eq!(c.fill("minecraft:water", false, 9000, 5000), 4000);
        assert_eq!(c.drain(Some("minecraft:lava"), false, 100), 0);
        assert_eq!(c.drain(None, true, 100), 0);
        assert_eq!(c.drain(None, false, 6000), 5000);
        assert_eq!(c, Contents::default());
        let water = {
            let mut w = Contents::default();
            w.fill("minecraft:water", false, 1000, 5000);
            w.write()
        };
        assert_eq!(c.fill("mekanism:hydrogen", true, 1000, 5000), 1000);
        assert_eq!(Contents::read(&c.write()), c);
        // Written over a tank that held water, the patch clears the water.
        let mut merged = water;
        crate::evaporation::tests::merge(&mut merged, &c.write());
        assert_eq!(Contents::read(&merged), c);
    }
}
