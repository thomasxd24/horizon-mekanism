//! The fluid tank as an item (`ItemBlockFluidTank`): its fluid as a fluid container, and its
//! bucket mode.
//!
//! A broken tank keeps its fluid in `mekanism:saved_data` (`keep.rs`), under `fluids` as the
//! block entity saves it; [`TankItem`] answers `ITEM_FLUIDS` over it, so the item fills and
//! empties in fluid container slots and through the game's fluid helpers. In bucket mode
//! (`mekanism:bucket_mode`, off by default, toggled with the mode key) the item doesn't place
//! the tank: a click picks up the fluid source looked at, a sneaking click places a bucket of
//! what it holds; it milks cows, goats and mooshrooms, fills from and empties into cauldrons,
//! and a dispenser uses it as a bucket.

use crate::tanks::{self, FluidTank};
use mod_api::{
    ClipBlock, ClipFluid, Compound, Direction, FluidResource, FluidStack, Hand, HostSide, HostTransaction, InteractionResult, ItemComponentHandler,
    ItemKey, ItemPlace, ItemStack, PlayerRef, Registrar, ResourceHandler, ServerHost, Tag, Transaction,
};
use std::sync::OnceLock;

/// `MekanismDataComponents.BUCKET_MODE`.
pub const BUCKET_MODE: &str = "mekanism:bucket_mode";
/// Vanilla's block interaction range, which `getPlayerPOVHitResult` reaches.
const REACH: f64 = 4.5;
/// `FluidType.BUCKET_VOLUME`.
const BUCKET: u32 = 1000;

/// The tank items, by tier.
static TANKS: OnceLock<Vec<ItemKey>> = OnceLock::new();

fn tank_of(item: ItemKey) -> Option<(u32, bool)> {
    let tier = TANKS.get()?.iter().position(|k| *k == item)?;
    Some((crate::logistics::fluid_tank(tier).0, tier == crate::config::CREATIVE))
}

/// A fluid tank item's capacity and whether it is creative; none for another item.
pub fn tank_info(item: ItemKey) -> Option<(u32, bool)> {
    tank_of(item)
}

/// Whether `stack` is a fluid tank in bucket mode.
pub fn bucket_mode(stack: &ItemStack) -> bool {
    tank_of(stack.item()).is_some()
        && stack.components().is_some_and(|c| matches!(c.as_nbt().get(&BUCKET_MODE.into()), Some(Tag::Byte(b)) if *b != 0))
}

/// The fluid a tank item's saved data holds.
pub fn saved_fluid(saved: &Compound) -> Option<(String, u32)> {
    let t = tanks::read_fluids(saved, &[u32::MAX]).remove(0);
    t.fluid.filter(|_| t.amount > 0).map(|f| (f, t.amount))
}

/// `saved` with its fluid set to `amount` of `fluid` (emptied for 0).
pub fn with_fluid(mut saved: Compound, fluid: &str, amount: u32, capacity: u32) -> Compound {
    let mut t = FluidTank::new(capacity);
    if amount > 0 {
        // Unchecked: it may hold more than a capacity lowered since (`setContents`).
        (t.fluid, t.amount) = (Some(fluid.to_owned()), amount);
    }
    tanks::write_fluids(&mut saved, &[t]);
    saved
}

/// `ITEM_FLUIDS` of a fluid tank item: one tank of its tier's capacity in its saved data. A
/// creative tank gives without running out and takes nothing.
struct TankItem {
    item: ItemComponentHandler,
    capacity: u32,
    creative: bool,
}

impl TankItem {
    fn saved(&self, host: &mut dyn ServerHost) -> Compound {
        match self.item.read(host) {
            Some(Tag::Compound(c)) => c,
            _ => Compound::new(),
        }
    }

    fn held(&self, host: &mut dyn ServerHost) -> Option<(String, u32)> {
        saved_fluid(&self.saved(host))
    }

    fn write(&self, host: &mut dyn ServerHost, tx: &Transaction, fluid: &str, amount: u32, moved: u32) -> u32 {
        let saved = with_fluid(self.saved(host), fluid, amount, self.capacity);
        if self.item.write(host, tx, Some(Tag::Compound(saved))) { moved } else { 0 }
    }
}

fn id_of(host: &dyn mod_api::Host, resource: &FluidResource) -> Option<String> {
    resource.fluid().key().map(|k| k.id(host))
}

impl ResourceHandler<FluidResource> for TankItem {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<FluidResource> {
        let (id, _) = self.held(host).filter(|_| index == 0)?;
        let key = host.fluid_key(&id)?;
        Some(FluidResource::of(&FluidStack::new(key, 1)))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.held(host).filter(|_| index == 0).map_or(0, |(_, a)| a)
    }
    fn capacity(&self, _: &mut dyn ServerHost, index: usize, _: &FluidResource) -> u32 {
        if index == 0 { self.capacity } else { 0 }
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        if index != 0 || self.creative {
            return 0;
        }
        let Some(id) = id_of(&*host, resource) else { return 0 };
        let (have, held) = self.held(host).map_or((0, None), |(f, a)| (a, Some(f)));
        if held.as_deref().is_some_and(|h| h != id) {
            return 0;
        }
        match amount.min(self.capacity.saturating_sub(have)) {
            0 => 0,
            went => self.write(host, tx, &id, have + went, went),
        }
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &FluidResource, amount: u32) -> u32 {
        let Some((held, have)) = self.held(host).filter(|_| index == 0) else { return 0 };
        if id_of(&*host, resource).as_deref() != Some(held.as_str()) {
            return 0;
        }
        let came = amount.min(have);
        if came == 0 || self.creative {
            return came;
        }
        self.write(host, tx, &held, have - came, came)
    }
}

/// The mode key on a fluid tank in `player`'s main hand, else the off hand: toggles bucket
/// mode (`changeMode`, an odd shift), shown as `Bucket Mode: on/off`. False when neither hand
/// holds a tank.
pub fn change_mode(host: &mut dyn ServerHost, player: PlayerRef, step: crate::status_overlay::Step) -> bool {
    let Some(living) = host.living(player.entity()) else { return false };
    let Some(mut stack) = living.hand_item(&*host, step.hand).filter(|s| tank_of(s.item()).is_some()) else {
        return false;
    };
    let on = !bucket_mode(&stack);
    let mut patch = Compound::new();
    patch.insert(BUCKET_MODE.into(), Tag::Byte(i8::from(on)));
    if stack.apply_components(&patch).is_ok() && living.set_hand_item(host, step.hand, Some(stack)).is_ok() {
        let (word, color) = if on { ("boolean.mekanism.on", "green") } else { ("boolean.mekanism.off", "red") };
        crate::status_overlay::changed(
            host,
            player,
            step,
            &format!("{{\"translate\":\"tooltip.mekanism.bucket_mode\",\"color\":\"gray\",\"with\":[{{\"translate\":\"{word}\",\"color\":\"{color}\"}}]}}"),
        );
    }
    true
}

/// The look ray of `player` (`getPlayerPOVHitResult`), through fluids as `fluids` says.
fn pov_hit(host: &dyn mod_api::Host, player: PlayerRef, fluids: ClipFluid) -> Option<mod_api::ClipHit> {
    let level = player.level(host)?;
    let eye = player.entity().eye_position(host)?;
    let dir = player.entity().view_vector(host)?;
    let to = std::array::from_fn(|i| eye[i] + dir[i] * REACH);
    level.clip(host, eye, to, ClipBlock::Outline, fluids).filter(|h| !h.miss)
}

fn hand_place(player: PlayerRef, hand: Hand) -> ItemPlace {
    ItemPlace::OneByOne(Box::new(ItemPlace::PlayerHand { player: player.uuid(), hand }))
}

fn sneaking(host: &dyn mod_api::Host, player: PlayerRef) -> bool {
    player.entity().is_shift_key_down(host) == Some(true)
}

/// The entity milk sound of `kind`, if it gives milk (`getMilkSound`).
pub fn milk_sound(kind: &str, screaming: bool) -> Option<&'static str> {
    match kind {
        "minecraft:goat" if screaming => Some("minecraft:entity.goat.screaming.milk"),
        "minecraft:goat" => Some("minecraft:entity.goat.milk"),
        "minecraft:mooshroom" => Some("minecraft:entity.mooshroom.milk"),
        "minecraft:cow" => Some("minecraft:entity.cow.milk"),
        _ => None,
    }
}

struct BucketMode;

#[mod_api::horizon_part]
impl mod_api::ItemPart for BucketMode {
    /// In bucket mode the tank isn't placed (`useOn` passes on to `use`), except on a cauldron,
    /// which it fills from or empties into (`FluidTankCauldronInteraction`).
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        if !bucket_mode(event.stack) {
            return None;
        }
        let HostSide::Server(host) = host else { return Some(InteractionResult::Pass) };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let cauldron = level.block(&*host, event.pos).is_some_and(|b| b.id(&*host).ends_with("cauldron"));
        if cauldron && mod_api::fluid_util::interact_with_fluid_handler(host, player, event.hand, level, event.pos, Some(Direction::Up)) {
            return Some(InteractionResult::Success);
        }
        Some(InteractionResult::Pass)
    }

    /// `ItemBlockFluidTank.use`: picks up the source looked at, or, sneaking, places a bucket of
    /// what it holds there or against the face looked at.
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        if !bucket_mode(event.stack) {
            return None;
        }
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => {
                let player = host.player(event.player)?;
                let fluids = if sneaking(&*host, player) { ClipFluid::None } else { ClipFluid::SourceOnly };
                return pov_hit(&*host, player, fluids).map(|_| InteractionResult::Success);
            }
        };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let sneak = sneaking(&*host, player);
        let hit = pov_hit(&*host, player, if sneak { ClipFluid::None } else { ClipFluid::SourceOnly })?;
        let place = hand_place(player, event.hand);
        let cap = place.capability(host, &mod_api::ITEM_FLUIDS)?;
        let done = if sneak {
            let n = match hit.face {
                mod_api::BlockFace::Down => [0, -1, 0],
                mod_api::BlockFace::Up => [0, 1, 0],
                mod_api::BlockFace::North => [0, 0, -1],
                mod_api::BlockFace::South => [0, 0, 1],
                mod_api::BlockFace::West => [-1, 0, 0],
                _ => [1, 0, 0],
            };
            let beside = [hit.block[0] + n[0], hit.block[1] + n[1], hit.block[2] + n[2]];
            mod_api::fluid_util::try_place_fluid(host, &cap, Some(player), level, hit.block, true).is_some()
                || mod_api::fluid_util::try_place_fluid(host, &cap, Some(player), level, beside, true).is_some()
        } else {
            mod_api::fluid_util::try_pickup_world_fluid(host, &cap, Some(player), level, hit.block).is_some()
        };
        Some(if done { InteractionResult::Success } else { InteractionResult::Fail })
    }

    /// `interactLivingEntity`: milks a grown cow, mooshroom or goat into the tank.
    fn item_interact_mob(&self, host: HostSide<'_>, event: &mut mod_api::ItemInteractMobEvent<'_>) -> Option<InteractionResult> {
        if !bucket_mode(event.stack) {
            return None;
        }
        milk_sound(event.kind, false)?;
        let HostSide::Server(host) = host else { return Some(InteractionResult::Success) };
        let target = host.entity(event.entity as u32)?;
        let nbt = target.nbt(host).unwrap_or_default();
        if matches!(nbt.get(&"Age".into()), Some(Tag::Int(a)) if *a < 0) {
            return None;
        }
        let screaming = matches!(nbt.get(&"IsScreamingGoat".into()), Some(Tag::Byte(b)) if *b != 0);
        // The hook names no player: the nearest one holding this tank in that hand.
        let at = target.position(&*host)?;
        let level = host.level(host.dimension())?;
        let near = level.entities_in(&*host, std::array::from_fn(|i| at[i] - 8.0), std::array::from_fn(|i| at[i] + 8.0)).unwrap_or_default();
        let players: Vec<PlayerRef> = near.into_iter().filter_map(|e| e.uuid(host).and_then(|u| host.player(u))).collect();
        let player = players.into_iter().find(|p| {
            host.living(p.entity()).and_then(|l| l.hand_item(&*host, event.hand)).is_some_and(|s| s.item() == event.stack.item() && bucket_mode(&s))
        })?;
        let milk = ["neoforge:milk", "minecraft:milk"].into_iter().find_map(|id| host.fluid_key(id))?;
        let place = ItemPlace::PlayerHand { player: player.uuid(), hand: event.hand };
        let cap = place.capability(host, &mod_api::ITEM_FLUIDS)?;
        let resource = FluidResource::of(&FluidStack::new(milk, 1));
        let went: Result<u32, ()> = host.transaction(|h, tx| match cap.insert_any(h, tx, &resource, BUCKET) {
            0 => Err(()),
            n => Ok(n),
        });
        if went.is_err() {
            return Some(InteractionResult::Fail);
        }
        if let (Some(sound), Some(pos)) = (milk_sound(event.kind, screaming), player.entity().position(&*host)) {
            let _ = level.play_sound(host, sound, pos, mod_api::SoundSource::Players, 1.0, 1.0);
        }
        Some(InteractionResult::Success)
    }

    /// `FluidTankItemDispenseBehavior`: in bucket mode a dispenser uses it as a bucket.
    fn dispense_item(&self, host: &mut dyn ServerHost, event: &mut mod_api::DispenseItemEvent<'_>) -> Option<mod_api::Dispensed> {
        if !bucket_mode(event.stack) {
            return None;
        }
        mod_api::fluid_util::dispense_container(host, event)
    }
}

/// The fluid a mod bucket holds, as its `neoforge:fluid_container` model draws it. NeoForge
/// answers `FluidUtil.getFirstStackContained` for every `BucketItem` (`BucketResourceHandler`),
/// so Mekanism's buckets draw their fluid's still sprite tinted; Horizon only does that for
/// vanilla's buckets and asks a mod's own item, else the white sprite draws untinted.
struct BucketFluid(mod_api::FluidKey);

#[mod_api::horizon_part]
impl mod_api::ItemPart for BucketFluid {
    fn contained_fluid(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ContainedFluidEvent<'_>) {
        *event.fluid = Some(self.0);
    }
}

/// Each mod fluid with a bucket (`<fluid>_bucket`); spent nuclear waste has none.
pub fn bucket_fluids() -> impl Iterator<Item = (String, &'static str)> {
    crate::chemical::FLUIDS
        .iter()
        .filter(|f| !f.starts_with("minecraft:") && **f != "mekanism:spent_nuclear_waste")
        .map(|f| (format!("{f}_bucket"), *f))
}

pub fn register(r: &mut dyn Registrar) {
    for (bucket, fluid) in bucket_fluids() {
        let key = r.fluid_key(fluid);
        let item = r.item_key(&bucket);
        r.item_part(item, BucketFluid(key));
    }
    let mut tanks = Vec::new();
    for (tier, name) in crate::config::TIERS.into_iter().enumerate() {
        let id = format!("mekanism:{name}_fluid_tank");
        let key = r.item_key(&id);
        tanks.push(key);
        r.item_part(key, BucketMode);
        r.item_capability(&mod_api::ITEM_FLUIDS, &id, move |_, place: &ItemPlace| {
            let component = mod_api::ComponentId::new(crate::keep::COMPONENT)?;
            let (capacity, creative) = (crate::logistics::fluid_tank(tier).0, tier == crate::config::CREATIVE);
            Some(Box::new(TankItem { item: ItemComponentHandler::new(place.clone(), component), capacity, creative }) as Box<dyn ResourceHandler<FluidResource>>)
        });
    }
    let _ = TANKS.set(tanks);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mod_fluid_but_waste_has_a_bucket() {
        let buckets: Vec<_> = bucket_fluids().collect();
        assert_eq!(buckets.len(), 22);
        assert!(buckets.contains(&("mekanism:brine_bucket".into(), "mekanism:brine")));
        assert!(buckets.contains(&("mekanismgenerators:fusion_fuel_bucket".into(), "mekanismgenerators:fusion_fuel")));
    }

    #[test]
    fn the_saved_fluid_round_trips_and_keeps_the_rest() {
        let mut saved = Compound::new();
        saved.insert("active".into(), Tag::Byte(1));
        assert_eq!(saved_fluid(&saved), None);
        let saved = with_fluid(saved, "minecraft:water", 3_000, 32_000);
        assert_eq!(saved_fluid(&saved), Some(("minecraft:water".into(), 3_000)));
        assert_eq!(saved.get(&"active".into()), Some(&Tag::Byte(1)));
        let saved = with_fluid(saved, "minecraft:water", 0, 32_000);
        assert_eq!(saved_fluid(&saved), None);
    }

    #[test]
    fn cows_goats_and_mooshrooms_give_milk() {
        assert_eq!(milk_sound("minecraft:cow", false), Some("minecraft:entity.cow.milk"));
        assert_eq!(milk_sound("minecraft:goat", true), Some("minecraft:entity.goat.screaming.milk"));
        assert_eq!(milk_sound("minecraft:pig", false), None);
    }
}
