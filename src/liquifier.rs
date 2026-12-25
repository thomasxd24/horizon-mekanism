//! The nutritional liquifier (`TileEntityNutritionalLiquifier`) and the canteen (`ItemCanteen`).
//!
//! The liquifier turns one food at a time into nutritional paste, 50 mB per point of the food's
//! nutrition, in 100 ticks at 8 J a tick, into a 10,000 mB tank; what the food leaves behind (a
//! bowl, a bottle: its `use_remainder`) goes to the output slot. A fluid container in the fill
//! slot is filled from the tank. Items, fluid and energy follow its side configuration
//! (`AttachedSideConfig.LIQUIFIER`: the machine's item faces, the paste out of the right face,
//! ejecting), set with the configurator or the side tab. Speed and energy upgrades go in its
//! two upgrade slots (left edge), as Mekanism's `DEFAULT_MACHINE_UPGRADES`.
//!
//! The canteen holds up to 64,000 mB of paste. A hungry player with at least 50 mB in it drinks
//! for 1.6 seconds and gets back as much food as the paste covers (50 mB a point, saturation
//! 0.8 a point, as `FoodData.eat`).

use crate::energy::{self, Upgrades};
use crate::machine;
use crate::tanks::{self, FluidTank};
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, Compound, FluidResource, Host, HostSide, InteractionResult, ItemPlace, LevelSide, ModContainer, ModEnergyBuffer,
    ModFluidTanks, Registrar, ResourceHandler, Screen, ScreenDrawEvent, ScreenEvent, ServerHost, Tag, Transaction,
};
use std::sync::OnceLock;

pub const ID: &str = "mekanism:nutritional_liquifier";
pub const CANTEEN: &str = "mekanism:canteen";
pub const PASTE: &str = "mekanism:nutritional_paste";
/// The canteen's component: `{id, amount}` as Horizon's item fluid tanks keep it.
pub const COMPONENT: &str = "mekanism:canteen_fluid";
pub const BASE_TICKS: u32 = 100;
/// `UsageConfig.nutritionalLiquifier`.
pub fn base_usage() -> u32 {
    crate::config::usage::NUTRITIONAL_LIQUIFIER.get() as u32
}
pub const TANK: u32 = 10_000;
/// `GeneralConfig.nutritionalPasteMBPerFood`, `nutritionalPasteSaturation`.
pub fn per_food() -> u32 {
    crate::config::general::NUTRITIONAL_PASTE_MBPER_FOOD.get() as u32
}
pub fn saturation() -> f32 {
    crate::config::general::NUTRITIONAL_PASTE_SATURATION.get() as f32
}
/// `GearConfig.canteenMaxStorage`.
pub fn canteen_capacity() -> u32 {
    crate::config::gear::CANTEEN_MAX_STORAGE.fluid_amount()
}
pub const MAX_FOOD: i32 = 20;

pub mod slot {
    pub const INPUT: usize = 0;
    pub const OUTPUT: usize = 1;
    pub const FILL: usize = 2;
    pub const FILLED: usize = 3;
    pub const ENERGY: usize = 4;
    pub const UPGRADES: [usize; 2] = [5, 6];
    pub const COUNT: usize = 7;
}

/// Menu data: energy (2), max energy (2), tank fill in thousandths, progress, ticks, warnings
/// ([`warn`]), then the side configuration.
const SIDE_DATA: usize = 8;
pub(crate) const DATA: usize = SIDE_DATA + crate::sides::MENU_SLOTS;
/// The upgrades live in the upgrade window, so their real slots sit off the screen.
const SCREEN_SLOTS: [Option<[f32; 2]>; 7] =
    [Some([26.0, 36.0]), Some([110.0, 36.0]), Some([155.0, 25.0]), Some([155.0, 56.0]), Some([155.0, 5.0]), OFF, OFF];
const OFF: Option<[f32; 2]> = Some([-10_000.0, -10_000.0]);
/// `GuiNutritionalLiquifier`: the standard paste gauge at 133,13, the horizontal power bar at
/// 115,75, the large progress arrow at 54,40 and the down arrow at 159,44.
const GAUGE: [f32; 4] = [133.0, 13.0, 18.0, 60.0];
const POWER_BAR: [f32; 4] = [115.0, 75.0, 54.0, 6.0];
const PROGRESS: [f32; 4] = [54.0, 40.0, 48.0, 8.0];

/// The screen's warnings (`RecipeError`s it tracks).
mod warn {
    pub const NO_SPACE: i32 = 1;
    pub const NO_ENERGY: i32 = 2;
    pub const NO_OUTPUT: i32 = 4;
}

fn spec() -> crate::machine_screen::Spec {
    crate::machine_screen::Spec {
        id: "nutritional_liquifier",
        base_usage: base_usage(),
        upgrades: slot::UPGRADES,
        width: 176.0,
        title_y: 6.0,
        inventory_label: [8.0, 72.0],
        energy_tab: true,
        redstone: true,
        title_span: None,
    }
}

fn warnings(flags: i32) -> Vec<&'static str> {
    let mut out = Vec::new();
    if flags & warn::NO_OUTPUT != 0 {
        out.push("input_doesnt_produce_output");
    }
    if flags & warn::NO_SPACE != 0 {
        out.push("no_space");
    }
    if flags & warn::NO_ENERGY != 0 {
        out.push("no_energy");
    }
    out
}

static CANTEEN_KEY: OnceLock<mod_api::ItemKey> = OnceLock::new();
static SIDES: OnceLock<std::sync::Arc<crate::sides::BlockSides>> = OnceLock::new();

/// The paste one food gives (`getRecipe`): none for food with no nutrition.
pub fn paste_for(nutrition: i32) -> Option<u32> {
    (nutrition > 0).then(|| (nutrition as u32).saturating_mul(per_food()))
}

/// A stack's nutrition: its own `minecraft:food`, else its item's.
fn nutrition(host: &dyn Host, stack: &mod_api::ItemStack) -> i32 {
    let own = stack.components().and_then(|c| c.as_nbt().get(&"minecraft:food".into()).cloned());
    let food = own.or_else(|| host.item_default_component(stack.item(), "minecraft:food"));
    match food {
        Some(Tag::Compound(c)) => match c.get(&"nutrition".into()) {
            Some(Tag::Int(n)) => *n,
            _ => 0,
        },
        _ => 0,
    }
}

/// What eating leaves: `minecraft:use_remainder`, own else the item's.
fn remainder(host: &dyn Host, stack: &mod_api::ItemStack) -> Option<mod_api::ItemStack> {
    let own = stack.components().and_then(|c| c.as_nbt().get(&"minecraft:use_remainder".into()).cloned());
    match own.or_else(|| host.item_default_component(stack.item(), "minecraft:use_remainder")) {
        Some(Tag::Compound(c)) => mod_api::ItemStack::from_nbt(host, &c),
        _ => None,
    }
}

/// `FoodData.eat(food, saturation)`: the new food level and saturation.
pub fn eat(level: i32, before: f32, food: i32) -> (i32, f32) {
    let level = (level + food).clamp(0, MAX_FOOD);
    (level, (before + food as f32 * saturation() * 2.0).min(level as f32))
}

/// How many food points a drink gives a player at `level` from `paste` mB (`finishUsingItem`).
pub fn drink(level: i32, paste: u32) -> i32 {
    (MAX_FOOD - level).max(0).min((paste / per_food()) as i32)
}

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    energy: i64,
    progress: u32,
}

impl State {
    fn read(nbt: &Compound) -> Self {
        let int = |k: &str| match nbt.get(&k.into()) {
            Some(Tag::Int(v)) => i64::from(*v),
            Some(Tag::Long(v)) => *v,
            _ => 0,
        };
        State { energy: int("energy"), progress: int("progress").max(0) as u32 }
    }

    fn write(&self, nbt: &mut Compound) {
        nbt.insert("energy".into(), Tag::Int(energy::clamp_i32(self.energy)));
        nbt.insert("progress".into(), Tag::Int(self.progress as i32));
    }
}

struct Liquifier;

/// What clients draw in it (`writeReducedUpdatedTag`): the food in the input slot (`item`) and
/// how high the paste stands (`paste`, of [`crate::looks::PASTE_STAGES`]).
pub const LOOK: &str = "look";

/// The paste's stage at `fill` thousandths of the tank (`ModelRenderer.getStage`): at least one
/// while there is any.
pub fn paste_stage(fill: i32) -> i32 {
    if fill <= 0 { 0 } else { (fill * crate::looks::PASTE_STAGES / 1000).max(1) }
}

fn look(host: &dyn Host, input: Option<&mod_api::ItemStack>, fill: i32) -> Option<Tag> {
    let mut c = Compound::new();
    if let Some(item) = input.and_then(|s| machine::Stack::with_count(s, 1).to_nbt(host)) {
        c.insert("item".into(), Tag::Compound(item));
    }
    let stage = paste_stage(fill);
    if stage > 0 {
        c.insert("paste".into(), Tag::Int(stage));
    }
    (c != Compound::new()).then_some(Tag::Compound(c))
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for Liquifier {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Liquifier {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        let mut nbt = Compound::new();
        State::default().write(&mut nbt);
        tanks::write_fluids(&mut nbt, &[FluidTank::new(TANK)]);
        Some(nbt)
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn can_place_item(&self, event: &mut mod_api::CanPlaceItemEvent<'_>) -> Option<bool> {
        let at = event.slot as usize;
        (at == slot::INPUT || slot::UPGRADES.contains(&at)).then_some(true)
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(slot::COUNT), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        let mut state = State::read(&fields.nbt);
        let mut tank = tanks::read_fluids(&fields.nbt, &[TANK]).remove(0);
        let upgrades = crate::upgrade_install::tick(&*host, "nutritional_liquifier", &mut fields.items, slot::UPGRADES, &mut fields.nbt).upgrades();
        crate::upgrade_install::send(host, pos, &mut fields.nbt);
        let per_tick = energy::energy_per_tick(base_usage(), &upgrades);
        let ticks = energy::ticks_required(BASE_TICKS, &upgrades);
        let cap = energy::max_energy(base_usage(), BASE_TICKS, 1, &upgrades);
        crate::sides::note_energy_capacity(&mut fields.nbt, cap);
        state.energy = state.energy.clamp(0, cap);
        crate::machines::charge_from_slot(&*host, &mut fields.items, slot::ENERGY, &mut state.energy, cap);
        if tank.amount > 0
            && let crate::mb_screen::Moved::Gave(n) = crate::mb_screen::fill_item(host, &mut fields.items, slot::FILL, slot::FILLED, PASTE, u64::from(tank.amount))
        {
            tank.extract(n.min(u64::from(u32::MAX)) as u32);
        }
        // The food in, what it makes, and whether both have room.
        let input = fields.items[slot::INPUT].clone();
        let job = input.as_ref().and_then(|s| Some((paste_for(nutrition(&*host, s))?, remainder(&*host, s))));
        let fits = job.as_ref().is_some_and(|(paste, rest)| {
            tank.insert(PASTE, *paste, true) == *paste
                && rest.as_ref().is_none_or(|r| machine::fits(&fields.items[slot::OUTPUT], r, host.max_stack_size(r.item()).unwrap_or(64)))
        });
        // `CachedRecipe.setCanHolderFunction(this::canFunction)`: held by redstone, it makes
        // nothing this tick and keeps its progress.
        let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
        let has_job = job.is_some();
        let mut active = false;
        if fits && can_function && state.energy >= per_tick {
            state.energy -= per_tick;
            state.progress += 1;
            active = true;
            if state.progress >= ticks {
                state.progress = 0;
                if let Some((paste, rest)) = job {
                    tank.insert(PASTE, paste, false);
                    machine::take(&mut fields.items[slot::INPUT], 1);
                    if let Some(r) = rest {
                        machine::put(&mut fields.items[slot::OUTPUT], &r);
                    }
                }
            }
        } else if !fits {
            state.progress = 0;
        }
        if let Some(sides) = SIDES.get() {
            let facing = crate::sides::facing(&*host, level, pos);
            if let Some(f) = &sides.fluid
                && crate::sides::ejecting(&fields.nbt, crate::sides::Transmission::Fluid, f.eject)
            {
                let out = crate::sides::fluid_eject_sides(&fields.nbt, facing, f, 0);
                crate::transfer::emit_fluid(host, level, pos, &out, &mut tank, TANK);
            }
            if let Some(items) = &sides.items {
                crate::sides::eject_items(host, level, pos, &fields.nbt.clone(), items, &mut fields.items);
            }
        }
        let active_text = if active { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").is_some_and(|v| v != active_text) {
            host.set_block_property(pos, "active", active_text);
        }
        state.write(&mut fields.nbt);
        let fill = (u64::from(tank.amount) * 1000 / u64::from(TANK)) as i32;
        tanks::write_fluids(&mut fields.nbt, &[tank]);
        let [e0, e1] = machine::split_data(state.energy);
        let [m0, m1] = machine::split_data(cap);
        let mut flags = 0;
        if input.is_some() && !has_job {
            flags |= warn::NO_OUTPUT;
        }
        if has_job && !fits {
            flags |= warn::NO_SPACE;
        }
        if fits && state.energy < per_tick {
            flags |= warn::NO_ENERGY;
        }
        fields.data[..SIDE_DATA].copy_from_slice(&[e0, e1, m0, m1, fill, state.progress as i32, ticks as i32, flags]);
        if let Some(sides) = SIDES.get() {
            fields.data[SIDE_DATA..DATA].copy_from_slice(&crate::sides::menu_data(&fields.nbt, sides));
        }
        // `TileEntityMekanism.getRedstoneLevel`: the inventory slots' mean fill (upgrades aren't
        // inventory slots).
        let n = fields.items.len().min(slot::UPGRADES[0]);
        let signal = crate::comparator::from_items(&*host, &fields.items[..n]);
        crate::comparator::report(host, level, event.pos, signal);
        // Clients draw the paste and the food in it.
        match look(&*host, fields.items[slot::INPUT].as_ref(), fill) {
            Some(look) => fields.nbt.insert(LOOK.into(), look),
            None => fields.nbt.remove(&LOOK.into()),
        };
        if fields.nbt.get(&LOOK.into()) != before.nbt.get(&LOOK.into()) {
            host.block_entity_sync(pos);
        }
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let nbt = &event.entity.nbt;
        let mut tag = Compound::new();
        if let Some(look) = nbt.get(&LOOK.into()) {
            tag.insert(LOOK.into(), look.clone());
        }
        crate::security_tab::tag_into(nbt, &mut tag);
        Some(tag)
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let Some(sides) = SIDES.get() else { return };
        let mut fields = (*event.entity).clone();
        if crate::machine_screen::press(host, &mut fields.items, &mut fields.nbt, slot::UPGRADES, event.context) || crate::sides::press(&mut fields.nbt, sides, event.context.id) {
            *event.entity = fields;
        }
    }

    fn screen_click(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        // The redstone tab's presses are handled by `sides::press`.
        crate::machine_screen::click(&spec(), event.at, event.right).or_else(|| crate::side_screen::screen_click(host, event, SIDE_DATA, 176.0))
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let energy = machine::join_data(d[0], d[1]);
        let max = machine::join_data(d[2], d[3]);
        let redstone = crate::sides::shown_redstone(&d[SIDE_DATA..]);
        let running = u32::from(d[5] > 0);
        event.lines.extend(crate::machine_screen::tooltip(host, &spec(), running, energy, max, event.at, redstone));
        if crate::machine_screen::window_covers(&spec(), event.at) || !event.lines.is_empty() {
            return;
        }
        crate::side_screen::screen_tooltip(host, event, SIDE_DATA, 176.0);
        event.lines.extend(crate::gui::warning_tooltip(host, event.at, 176.0, &warnings(d[7])));
        if event.lines.is_empty() && crate::mb_screen::inside(event.at, GAUGE) {
            let amount = u64::from(TANK) * d[4].clamp(0, 1000) as u64 / 1000;
            let name = crate::mb_screen::tr(host, "block.mekanism.nutritional_paste", &[]);
            event.lines.push(if amount == 0 { crate::mb_screen::tr(host, "gui.mekanism.empty", &[]) } else { format!("{name}: {} mB", crate::mb_screen::format(amount)) });
            return;
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen { width: 176.0, height: 166.0, slots: machine::screen_slots(SCREEN_SLOTS.to_vec()), inventory_y: 84.0, inventory_x: 8.0, own_background: true, own_labels: true, ..Default::default() })
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        let kinds = [
            crate::gui::SlotKind::Input,
            crate::gui::SlotKind::Output,
            crate::gui::SlotKind::Normal,
            crate::gui::SlotKind::Output,
            crate::gui::SlotKind::Power,
            crate::gui::SlotKind::Normal,
            crate::gui::SlotKind::Normal,
        ];
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &SCREEN_SLOTS, |i| kinds[i], [8.0, 84.0]);
        let draw = &mut *event.draw;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        let energy = machine::join_data(d[0], d[1]) as f32;
        let max = machine::join_data(d[2], d[3]).max(1) as f32;
        let flags = d[7];
        crate::gui::horizontal_bar(draw, at(POWER_BAR), energy / max, 0xFF_3C_FE_9A);
        crate::gui::hover(at(POWER_BAR), crate::gui::Tip::Energy(energy.max(0.0) as u64, max as u64));
        crate::gui::gauge_of(draw, at(GAUGE), d[4].clamp(0, 1000) as f32 / 1000.0, crate::chem_machines::fluid_tint(PASTE) | 0xFF_00_00_00, crate::gui::Fill::Fluid(PASTE));
        crate::gui::tank(crate::dropper::FLUID_TANK);
        let p = (d[5].max(0) as f32 / d[6].max(1) as f32).min(1.0);
        // `ProgressType.LARGE_RIGHT` (48 × 8), its warning look while the food makes nothing.
        let r = at(PROGRESS);
        let empty = if flags & warn::NO_OUTPUT != 0 { "mekanism:progress/large_right/warning" } else { "mekanism:progress/large_right/empty" };
        if !draw.sprite(empty, [0.0, 0.0, 48.0, 8.0], r, None) {
            draw.fill(r, 0xFF_37_37_37);
        }
        let w = (48.0 * p).round();
        if w > 0.0 {
            draw.sprite("mekanism:progress/large_right/full", [0.0, 0.0, w, 8.0], [r[0], r[1], w, 8.0], None);
        }
        draw.sprite("mekanism:arrow/down", [0.0, 0.0, 8.0, 9.0], [ox + 159.0, oy + 44.0, 8.0, 9.0], None);
        crate::gui::warning_tab(draw, event.origin, 176.0, &warnings(flags));
        crate::machine_screen::draw(host, spec(), draw, event.origin, crate::sides::shown_redstone(&d[SIDE_DATA..]));
        crate::side_screen::screen_draw(host, event, SIDE_DATA, 176.0);
    }
}

/// Only upgrades go in the upgrade slots.
struct LiquifierSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for LiquifierSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        crate::upgrade_install::slot_rule(host, "nutritional_liquifier", slot::UPGRADES, event);
    }
}

/// The canteen's tank, and the MekaSuit helmet's: paste only, at its transfer rate.
struct CanteenTank(mod_api::ItemComponentFluidTank, &'static crate::config::Int);

impl CanteenTank {
    fn paste(resource: &FluidResource, host: &dyn Host) -> bool {
        resource.fluid().key().is_some_and(|k| k.id(host) == PASTE)
    }
}

impl ResourceHandler<FluidResource> for CanteenTank {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        self.0.size(host)
    }
    fn resource(&self, host: &mut dyn ServerHost, i: usize) -> Option<FluidResource> {
        self.0.resource(host, i)
    }
    fn amount(&self, host: &mut dyn ServerHost, i: usize) -> u32 {
        self.0.amount(host, i)
    }
    fn capacity(&self, host: &mut dyn ServerHost, i: usize, resource: &FluidResource) -> u32 {
        if Self::paste(resource, &*host) { self.0.capacity(host, i, resource) } else { 0 }
    }
    fn is_valid(&self, host: &mut dyn ServerHost, i: usize, resource: &FluidResource) -> bool {
        Self::paste(resource, &*host) && self.0.is_valid(host, i, resource)
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, i: usize, resource: &FluidResource, amount: u32) -> u32 {
        if !Self::paste(resource, &*host) {
            return 0;
        }
        // `canteenTransferRate`, `mekaSuitNutritionalTransferRate`. Adapted: per transfer, not
        // summed over the tick.
        self.0.insert(host, tx, i, resource, amount.min(self.1.fluid_amount()))
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, i: usize, resource: &FluidResource, amount: u32) -> u32 {
        self.0.extract(host, tx, i, resource, amount.min(self.1.fluid_amount()))
    }
}

/// The paste in a canteen stack.
pub fn paste_in(stack: &mod_api::ItemStack) -> u32 {
    match stack.components().and_then(|c| c.as_nbt().get(&COMPONENT.into()).cloned()) {
        Some(Tag::Compound(c)) => match (c.get(&"id".into()), c.get(&"amount".into())) {
            (Some(Tag::String(id)), Some(Tag::Int(n))) if id.to_string_lossy() == PASTE => (*n).max(0) as u32,
            _ => 0,
        },
        _ => 0,
    }
}

pub(crate) fn with_paste(stack: &mod_api::ItemStack, amount: u32) -> mod_api::ItemStack {
    let mut out = stack.clone();
    let mut patch = Compound::new();
    if amount == 0 {
        patch.insert(format!("!{COMPONENT}").as_str().into(), Tag::Compound(Compound::new()));
    } else {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(PASTE.into()));
        c.insert("amount".into(), Tag::Int(amount as i32));
        patch.insert(COMPONENT.into(), Tag::Compound(c));
    }
    let _ = out.apply_components(&patch);
    out
}

struct Canteen;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Canteen {
    /// Drinking starts only for a player who can eat, with a point's worth of paste (`use`).
    fn use_item(&self, host: HostSide, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.needs_food(&*host) == Some(true) && paste_in(event.stack) >= per_food() { None } else { Some(InteractionResult::Pass) }
    }

    fn use_duration(&self, _: &dyn Host, event: &mut mod_api::UseDurationEvent<'_>) {
        event.duration = 32;
    }

    fn use_animation_v2(&self, _: &dyn Host, event: &mut mod_api::UseAnimationV2Event<'_>) {
        *event.animation = mod_api::UseAnimation::Drink;
    }

    fn item_bar(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ItemBarEvent<'_>) {
        let paste = paste_in(event.stack);
        *event.bar = (paste > 0).then(|| (((13 * u64::from(paste)) / u64::from(canteen_capacity())).min(13) as i32, 0xF0_C0_60));
    }
}

/// The end of a drink (`finishUsingItem`): food for the paste it covers.
pub fn finish_using(host: HostSide, event: &mut mod_api::LivingEntityUseItemFinishEvent<'_>) {
    let HostSide::Server(host) = host else { return };
    if CANTEEN_KEY.get() != Some(&event.stack.item()) {
        return;
    }
    let Some(entity) = event.entity.and_then(|id| host.entity(id as u32)) else { return };
    let Some(player) = entity.uuid(host).and_then(|u| host.player(u)) else { return };
    let Some(food) = player.food(&*host) else { return };
    let held = event.result.clone().unwrap_or_else(|| event.stack.clone());
    let paste = paste_in(&held);
    let points = drink(food.level, paste);
    if points <= 0 {
        return;
    }
    let (level, saturation) = eat(food.level, food.saturation, points);
    let _ = player.set_food_level(host, level);
    let _ = player.set_saturation(host, saturation);
    *event.result = Some(with_paste(&held, paste - points as u32 * per_food()));
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(ID);
    let all: Vec<usize> = (0..slot::COUNT).collect();
    r.block_container(
        &block,
        ModContainer {
            slots: slot::COUNT,
            faces: std::array::from_fn(|_| all.clone()),
            inputs: vec![slot::INPUT, slot::FILL, slot::ENERGY],
            outputs: vec![slot::OUTPUT, slot::FILLED],
            menu: Some(ID.to_owned()),
            ..Default::default()
        },
    );
    let most = energy::clamp_i32(energy::max_energy(base_usage(), BASE_TICKS, 1, &Upgrades { speed: energy::MAX_UPGRADES, ..Default::default() }));
    r.block_energy(&block, ModEnergyBuffer { capacity: most, max_insert: most, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() });
    let mut fluids = ModFluidTanks::default();
    fluids.tanks = vec![TANK as i32];
    fluids.faces = std::array::from_fn(|_| vec![0]);
    fluids.outputs = vec![0];
    r.block_fluids(&block, fluids);
    let be = r.block_entity_type(&crate::mek_id(ID)).blocks(&[ID]).build();
    crate::machine_sound::attach(r, &be, ID);
    let layout = crate::sides::ItemSlots { inputs: vec![slot::INPUT, slot::FILL], outputs: vec![slot::OUTPUT, slot::FILLED], energy: slot::ENERGY, extra: None, pair: false, ..Default::default() };
    let items = crate::sides::provide(r, block, &be, layout, crate::machines::charges);
    let fluid = crate::sides::fluid_config(ID).map(std::sync::Arc::new);
    if let Some(f) = &fluid {
        crate::sides::provide_fluids(r, block, &be, f.clone());
    }
    let _ = SIDES.set(std::sync::Arc::new(crate::sides::BlockSides { items: Some(items), chem: None, fluid, energy: true, qe: false }));
    r.block_entity_part(&be, Liquifier).expect("mekanism nutritional liquifier type");
    r.block_entity_part(&be, crate::looks::LiquifierLook).expect("mekanism nutritional liquifier look");
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
    r.menu_part(ID, LiquifierSlots);
    let canteen = r.item_key(CANTEEN);
    let _ = CANTEEN_KEY.set(canteen);
    r.item_part(canteen, Canteen);
    r.item_capability(&mod_api::ITEM_FLUIDS, CANTEEN, |_, place: &ItemPlace| {
        let id = mod_api::ComponentId::new(COMPONENT)?;
        Some(Box::new(CanteenTank(mod_api::ItemComponentFluidTank::new(place.clone(), id, canteen_capacity()), &crate::config::gear::CANTEEN_TRANSFER_RATE)) as Box<dyn ResourceHandler<FluidResource>>)
    });
    // A MekaSuit helmet with a nutritional injection unit holds paste as a canteen does
    // (`ModuleNutritionalInjectionUnit`, `mekaSuitNutritionalMaxStorage`): fill it in the
    // liquifier's container slot.
    r.item_capability(&mod_api::ITEM_FLUIDS, "mekanism:mekasuit_helmet", |host, place: &ItemPlace| {
        let stack = place.stack(host)?;
        crate::modules::Container::of(&stack).get("mekanism:nutritional_injection_unit")?;
        let id = mod_api::ComponentId::new(COMPONENT)?;
        Some(Box::new(CanteenTank(mod_api::ItemComponentFluidTank::new(place.clone(), id, crate::mekasuit::nutrition_capacity()), &crate::config::gear::MEKASUIT_NUTRITIONAL_TRANSFER_RATE)) as Box<dyn ResourceHandler<FluidResource>>)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slots_lie_in_the_panel() {
        crate::gui::assert_slots_inside("nutritional_liquifier", [176.0, 166.0], 84.0, &SCREEN_SLOTS);
        crate::gui::assert_slots_inside("electric_pump", [176.0, 166.0], 84.0, &crate::pump_screen::SLOTS);
    }

    #[test]
    fn food_becomes_paste_and_the_canteen_feeds_what_it_covers() {
        // A steak (8) makes 400 mB; a food with no nutrition makes none.
        assert_eq!(paste_for(8), Some(400));
        assert_eq!(paste_for(0), None);
        // At 14 food with 1,000 mB: six points, not twenty.
        assert_eq!(drink(14, 1_000), 6);
        // At 14 food with 120 mB: two whole points.
        assert_eq!(drink(14, 120), 2);
        assert_eq!(drink(20, 5_000), 0);
        // `FoodData.eat`: saturation grows by food * 0.8 * 2, capped at the food level.
        assert_eq!(eat(14, 1.0, 6), (20, 10.6));
        assert_eq!(eat(2, 0.0, 2), (4, 3.2));
        assert_eq!(eat(1, 0.0, 1).1, 1.6f32.min(2.0));
    }
}
