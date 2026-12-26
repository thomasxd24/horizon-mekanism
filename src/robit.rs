//! The Robit (`EntityRobit`, `ItemRobit`, `ai/RobitAI*`): an owned helper that lives on a chargepad.
//!
//! Horizon builds living types on a vanilla template, and the Robit's is the wandering trader:
//! its goals are taken away once and the Robit's own movement runs here, in the entity's tick.
//! What it is (owner, security, skin, home, switches) is in [`LOOK`], which clients see; what it
//! holds (items, joules, smelting progress, contained experience) is in [`INSIDE`]. Both are saved
//! with the entity and take part in the game's transactions, so its menus can work on them.

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use mod_api::{
    AttachmentCodec, AttachmentError, AttachmentType, Compound, EntityRef, Flow, GoalSpec, Holder, Host, HostSide, InteractionResult, ItemResource, ItemStack, LevelRef, PathType, PlayerRef,
    Registrar, ResourceHandler, ServerHost, SpawnReason, Tag, Text, Transaction,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

use crate::personal::Security;

pub const ID: &str = "mekanism:robit";
pub const CHARGEPAD: &str = "mekanism:chargepad";
/// `MekanismRobitSkins.BASE`.
pub const BASE_SKIN: &str = "mekanism:robit";
pub const NAME: &str = "mekanism:robit_name";
pub const SKIN: &str = "mekanism:robit_skin";
pub const MANUAL: &str = "mekanism:default_manually_selected";

/// The inventory's 27 slots, then these (`EntityRobit`'s order).
pub const INVENTORY: usize = 27;
pub const ENERGY: usize = 27;
pub const INPUT: usize = 28;
pub const OUTPUT: usize = 29;
pub const SLOTS: usize = 30;
/// `ticksRequired`.
pub const TICKS: u32 = 100;
/// `RobitAIPickup.SEARCH_RADIUS`.
const SEARCH: f64 = 10.0;
/// `RobitAIFollow`'s distances: it sets off beyond the first and stops within the second.
const FOLLOW_FROM: f64 = 4.0;
const FOLLOW_TO: f64 = 2.0;
/// `DamageTypeTags.IS_FIRE`; the Robit is immune (`fireImmune`).
const FIRE: [&str; 7] = ["in_fire", "campfire", "on_fire", "lava", "hot_floor", "unattributed_fireball", "fireball"];

fn copy(c: &Compound) -> Result<Compound, AttachmentError> {
    Ok(c.clone())
}

/// `owner`, `security`, `owner_name`, `follow`, `pickup`, `manual`, `skin`, `home`, `home_level`.
pub static LOOK: AttachmentType<Compound> =
    AttachmentType { namespace: "mekanism", name: "robit", default: Compound::new, codec: Some(AttachmentCodec { encode: copy, decode: copy }), copy_on_death: false, sync: true };

/// `items`, `energy`, `progress` and [`crate::xp_containment`]'s store.
pub static INSIDE: AttachmentType<Compound> =
    AttachmentType { namespace: "mekanism", name: "robit_inside", default: Compound::new, codec: Some(AttachmentCodec { encode: copy, decode: copy }), copy_on_death: false, sync: false };

pub fn capacity() -> i64 {
    crate::config::gear::ROBIT_MAX_ENERGY.get()
}

/// `EnergyUtils.calculateRate`: the most others give it a tick.
fn charge_rate() -> i64 {
    crate::energy_items::rate_of(capacity(), crate::config::gear::ROBIT_CHARGE_RATE.get())
}

// ------------------------------------------------------------------ state

pub fn look(host: &mut dyn ServerHost, e: EntityRef) -> Compound {
    LOOK.get_existing(host.attachments(), Holder::Entity(e.id())).ok().flatten().unwrap_or_default()
}

pub fn set_look(host: &mut dyn ServerHost, e: EntityRef, c: Compound) {
    let _ = LOOK.set(host.attachments(), Holder::Entity(e.id()), c);
}

pub fn inside(host: &mut dyn ServerHost, e: EntityRef) -> Compound {
    INSIDE.get_existing(host.attachments(), Holder::Entity(e.id())).ok().flatten().unwrap_or_default()
}

pub fn set_inside(host: &mut dyn ServerHost, e: EntityRef, c: Compound) -> bool {
    INSIDE.set(host.attachments(), Holder::Entity(e.id()), c).is_ok()
}

pub fn flag(c: &Compound, key: &str) -> bool {
    matches!(c.get(&key.into()), Some(Tag::Byte(b)) if *b != 0)
}

pub fn set_flag(c: &mut Compound, key: &str, on: bool) {
    c.insert(key.into(), Tag::Byte(i8::from(on)));
}

pub fn text(c: &Compound, key: &str) -> Option<String> {
    match c.get(&key.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

pub fn skin_of(look: &Compound) -> String {
    text(look, "skin").unwrap_or_else(|| BASE_SKIN.to_owned())
}

pub fn energy_of(inside: &Compound) -> i64 {
    match inside.get(&"energy".into()) {
        Some(Tag::Long(v)) => (*v).max(0),
        _ => 0,
    }
}

fn set_energy(inside: &mut Compound, joules: i64) {
    inside.insert("energy".into(), Tag::Long(joules.max(0)));
}

pub fn progress_of(inside: &Compound) -> u32 {
    match inside.get(&"progress".into()) {
        Some(Tag::Int(v)) => (*v).max(0) as u32,
        _ => 0,
    }
}

fn home_of(look: &Compound) -> Option<(String, [i32; 3])> {
    match look.get(&"home".into()) {
        Some(Tag::IntArray(p)) if p.len() == 3 => Some((text(look, "home_level")?, [p[0], p[1], p[2]])),
        _ => None,
    }
}

fn saved_slot(inside: &Compound, slot: usize) -> Option<&Compound> {
    let Some(Tag::List(list)) = inside.get(&"items".into()) else { return None };
    list.iter().find_map(|e| match e {
        Tag::Compound(c) if c.get(&"slot".into()) == Some(&Tag::Int(slot as i32)) => match c.get(&"item".into()) {
            Some(Tag::Compound(item)) => Some(item),
            _ => None,
        },
        _ => None,
    })
}

pub fn items_of(host: &dyn Host, inside: &Compound) -> Vec<Option<ItemStack>> {
    (0..SLOTS).map(|i| ItemStack::from_nbt(host, saved_slot(inside, i)?)).collect()
}

fn set_items(host: &dyn Host, inside: &mut Compound, items: &[Option<ItemStack>]) {
    let list: Vec<Tag> = items
        .iter()
        .enumerate()
        .filter_map(|(slot, stack)| {
            let mut c = Compound::new();
            c.insert("slot".into(), Tag::Int(slot as i32));
            c.insert("item".into(), Tag::Compound(stack.as_ref()?.to_nbt(host)?));
            Some(Tag::Compound(c))
        })
        .collect();
    if list.is_empty() {
        inside.remove(&"items".into());
    } else {
        inside.insert("items".into(), Tag::List(list));
    }
}

/// Whether slot `slot` takes `stack` from a player, or from what it picks up.
fn takes(host: &dyn Host, slot: usize, stack: &ItemStack) -> bool {
    match slot {
        ENERGY => crate::machines::charges(host, stack),
        INPUT => crate::machines::smelts(host, stack),
        OUTPUT => false,
        _ => slot < SLOTS,
    }
}

/// `IMekanismResourceHandler.insert`: onto the stacks of the same first, then the empty slots.
/// How many went in.
fn insert(host: &dyn Host, items: &mut [Option<ItemStack>], stack: &ItemStack) -> u32 {
    use crate::machine::Stack;
    let max = host.max_stack_size(stack.item()).unwrap_or(64);
    let mut left = ItemStack::count(stack);
    for empty in [false, true] {
        for (slot, held) in items.iter_mut().enumerate() {
            if left == 0 {
                break;
            }
            if held.is_none() != empty || !takes(host, slot, stack) {
                continue;
            }
            let has = held.as_ref().map_or(0, ItemStack::count);
            if held.as_ref().is_some_and(|h| !h.stacks_with(stack)) || has >= max {
                continue;
            }
            let n = (max - has).min(left);
            *held = Some(stack.with_count(has + n));
            left -= n;
        }
    }
    ItemStack::count(stack) - left
}

pub fn is_robit(host: &dyn Host, e: EntityRef) -> bool {
    e.kind(host).is_some_and(|k| k.id(host) == ID)
}

// ------------------------------------------------------------------ skins

/// `RobitSkin.isUnlocked`: a skin of an advancement needs it done.
pub fn unlocked(host: &mut dyn ServerHost, player: PlayerRef, skin: &str) -> bool {
    let Some((_, advancement, _)) = crate::generated::ROBIT_SKINS.iter().find(|(id, ..)| *id == skin) else { return false };
    let Some(advancement) = advancement else { return true };
    let Ok(id) = mod_api::Identifier::parse(advancement) else { return false };
    player.advancement_progress(host, &id).is_some_and(|p| {
        let got = |name: &String| p.criteria.iter().any(|c| c.name == *name && c.obtained_at.is_some());
        !p.requirements.is_empty() && p.requirements.iter().all(|group| group.iter().any(got))
    })
}

/// `EntityRobit.setSkin`, by `player` when one chose it.
pub fn set_skin(host: &mut dyn ServerHost, e: EntityRef, skin: &str, player: Option<PlayerRef>) -> bool {
    let mut state = look(host, e);
    if skin_of(&state) == skin {
        return true;
    }
    if let Some(player) = player {
        if !unlocked(host, player, skin) {
            return false;
        }
        crate::advancements::fire(host, player.uuid(), "mekanism:change_robit_skin");
    }
    state.insert("skin".into(), Tag::String(skin.into()));
    if skin == BASE_SKIN {
        set_flag(&mut state, "manual", true);
    }
    set_look(host, e, state);
    true
}

/// `Holiday.Pride`'s skins, in `RobitPrideSkinData`'s order.
const PRIDE: [&str; 11] = ["pride", "lesbian", "trans", "aro", "ace", "bi", "enby", "pan", "gay", "agender", "genderfluid"];

fn pick<'a>(names: &[&'a str]) -> &'a str {
    names[((crate::machines::roll() * names.len() as f64) as usize).min(names.len() - 1)]
}

fn holiday_skin(host: &dyn Host) -> Option<String> {
    crate::holiday::robit_skins_today(host).then(|| format!("mekanism:{}", pick(&PRIDE)))
}

/// `PacketRobitName.hasContent`: something besides colour codes.
pub fn has_content(name: &str) -> bool {
    let mut code = false;
    for c in name.chars() {
        if c == '§' {
            code = true;
        } else if !code {
            return true;
        } else {
            code = false;
        }
    }
    false
}

/// `PacketRobitName.handle`.
pub fn rename(host: &mut dyn ServerHost, e: EntityRef, name: &str) {
    let name: String = name.trim().chars().take(50).collect();
    if !has_content(&name) {
        return;
    }
    let _ = e.set_custom_name(host, Some(Text::literal(name.clone())));
    if name.to_lowercase() == "sara" && skin_of(&look(host, e)) == BASE_SKIN {
        let _ = set_skin(host, e, &format!("mekanism:{}", pick(&["trans", "lesbian"])), None);
    }
}

// ------------------------------------------------------------------ the item

static ITEM: OnceLock<mod_api::ItemKey> = OnceLock::new();

/// A plain Robit item.
pub fn stack() -> Option<ItemStack> {
    ItemStack::new(*ITEM.get()?, 1)
}

/// `EntityRobit.getItemVariant`: the item that holds all of it.
pub fn to_item(host: &mut dyn ServerHost, e: EntityRef) -> Option<ItemStack> {
    let (state, held) = (look(host, e), inside(host, e));
    let mut saved = Compound::new();
    Security::read(&state).write(&mut saved);
    if let Some(items) = held.get(&"items".into()) {
        saved.insert("items".into(), items.clone());
    }
    let mut patch = Compound::new();
    patch.insert(crate::keep::COMPONENT.into(), Tag::Compound(saved));
    if energy_of(&held) > 0 {
        patch.insert(crate::energy_items::COMPONENT.into(), Tag::Long(energy_of(&held)));
    }
    if let Ok(Some(name)) = e.custom_name(&*host)
        && let Ok(tag) = host.text_to_nbt(&name)
    {
        patch.insert(NAME.into(), tag);
    }
    patch.insert(MANUAL.into(), Tag::Byte(i8::from(flag(&state, "manual"))));
    patch.insert(SKIN.into(), Tag::String(skin_of(&state).as_str().into()));
    let mut stack = stack()?;
    stack.set_components(patch).ok()?;
    Some(stack)
}

/// `EntityRobit.drop`, then gone.
fn drop(host: &mut dyn ServerHost, e: EntityRef) {
    let (Some(at), Some(level), Some(stack)) = (e.position(&*host), e.level(&*host), to_item(host, e)) else { return };
    let up = (crate::machines::roll() + crate::machines::roll() - 1.0) * 0.05 + 0.2;
    if !matches!(level.spawn_item_with_motion(host, at[0], at[1] + 0.3, at[2], stack, [0.0, up, 0.0], 10), Ok(Some(_))) {
        return;
    }
    let held = inside(host, e);
    crate::xp_containment::spill(&held, level.dimension_id(), at.map(|v| v.floor() as i32));
    let _ = e.discard(host);
}

struct Item;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Item {
    /// `ItemRobit.useOn`: the Robit comes out on a chargepad that charges nothing.
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let pad = |host: &dyn Host| {
            let level = host.level(host.dimension())?;
            let on = level.block(host, event.pos)?.id(host) == CHARGEPAD;
            (on && level.block_property(host, event.pos, "active").as_deref() != Some("true")).then_some(level)
        };
        let host = match host {
            HostSide::Client(host) => return pad(&*host).map(|_| InteractionResult::Success),
            HostSide::Server(host) => host,
        };
        let level = pad(&*host)?;
        let player = host.player(event.player)?;
        if place(host, level, event.pos, Some(player), event.stack).is_none() {
            return Some(InteractionResult::Fail);
        }
        if player.game_mode(&*host) != Some(mod_api::GameMode::Creative)
            && let Some(living) = host.living(player.entity())
        {
            let left = ItemStack::count(event.stack) - 1;
            let _ = living.set_hand_item(host, event.hand, (left > 0).then(|| crate::machine::Stack::with_count(event.stack, left)));
        }
        Some(InteractionResult::SuccessServer)
    }

    /// `ItemRobit.inventoryTick`: a holiday dresses a Robit in the default skin.
    fn inventory_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::InventoryTickEvent<'_>) {
        let nbt = event.stack.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
        if flag(&nbt, MANUAL) || text(&nbt, SKIN).is_some_and(|s| s != BASE_SKIN) {
            return;
        }
        let Some(skin) = holiday_skin(&*host) else { return };
        let Some(player) = host.acting_player() else { return };
        let mut patch = Compound::new();
        patch.insert(SKIN.into(), Tag::String(skin.as_str().into()));
        let mut stack = event.stack.clone();
        if stack.apply_components(&patch).is_ok() && event.slot >= 0 {
            let _ = player.set_inventory_slot(host, event.slot as u32, Some(stack));
        }
    }
}

/// Puts the Robit of `stack` on the chargepad at `pos`.
pub fn place(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], player: Option<PlayerRef>, stack: &ItemStack) -> Option<EntityRef> {
    let at = [f64::from(pos[0]) + 0.5, f64::from(pos[1]) + 0.3, f64::from(pos[2]) + 0.5];
    let e = level.spawn_mob(host, ID, at, SpawnReason::SpawnItemUse)?;
    let nbt = stack.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    let mut security = crate::security::item_security(stack);
    security.owner = security.owner.or(player.map(|p| p.uuid()));
    let mut state = Compound::new();
    security.write(&mut state);
    let name = security.owner.and_then(|o| host.profile_by_uuid(o)).map(|p| p.name).unwrap_or_default();
    state.insert("owner_name".into(), Tag::String(name.as_str().into()));
    state.insert("home".into(), Tag::IntArray(pos.to_vec()));
    state.insert("home_level".into(), Tag::String(level.dimension_id().into()));
    set_look(host, e, state);
    let mut held = Compound::new();
    set_energy(&mut held, crate::energy_items::stored(stack).unwrap_or(0).min(capacity()));
    if let Some(Tag::Compound(saved)) = nbt.get(&crate::keep::COMPONENT.into())
        && let Some(items) = saved.get(&"items".into())
    {
        held.insert("items".into(), items.clone());
    }
    set_inside(host, e, held);
    let name = nbt.get(&NAME.into()).and_then(|t| host.text_from_nbt(t).ok().flatten());
    let _ = e.set_custom_name(host, Some(name.unwrap_or_else(|| Text::translate("robit.mekanism.robit", vec![]))));
    if let Some(skin) = text(&nbt, SKIN) {
        let _ = set_skin(host, e, &skin, player);
    }
    let mut state = look(host, e);
    set_flag(&mut state, "manual", flag(&nbt, MANUAL));
    set_look(host, e, state);
    let _ = e.game_event(host, "minecraft:entity_place");
    // `CriteriaTriggers.SUMMONED_ENTITY`, which only this advancement asks about a Robit.
    if let (Some(player), Ok(id)) = (player, mod_api::Identifier::parse("mekanism:robit")) {
        let _ = player.award_advancement(host, &id, Some("summon"));
    }
    Some(e)
}

// ------------------------------------------------------------------ the entity

/// What a Robit is doing (`RobitAIPickup` before `RobitAIFollow`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Task {
    #[default]
    None,
    Pickup(u32),
    Follow,
}

#[derive(Default)]
struct Brain {
    task: Task,
    /// `timeToRecalcPath`.
    recalc: i32,
}

static BRAINS: Mutex<BTreeMap<u32, Brain>> = Mutex::new(BTreeMap::new());
/// Joules that damage took since the last tick, by entity.
static HURT: Mutex<BTreeMap<u32, i64>> = Mutex::new(BTreeMap::new());

pub fn left(entity: u32) {
    BRAINS.lock().unwrap().remove(&entity);
    HURT.lock().unwrap().remove(&entity);
}

/// The trader's goals out, the Robit's idle ones in, as a new or loaded one starts.
fn prepare(host: &mut dyn ServerHost, e: EntityRef) {
    let Some(mob) = host.mob(e) else { return };
    let ids: BTreeSet<&'static str> = mob.goals(&*host).unwrap_or_default().iter().map(|g| g.id).collect();
    for id in ids {
        let _ = mob.remove_goal(host, id);
    }
    let _ = mob.add_goal(host, 3, &GoalSpec::LookAtPlayer { range: 8.0, probability: 0.02, only_horizontal: false, mobs: false, only: None });
    let _ = mob.add_goal(host, 3, &GoalSpec::RandomLookAround);
    let _ = mob.add_goal(host, 4, &GoalSpec::Float);
    let _ = mob.set_persistence_required(host);
    let _ = mob.set_can_float(host, false);
    let _ = mob.set_pathfinding_malus(host, PathType::UnpassableRail, 0.0);
    let _ = e.set_custom_name_visible(host, true);
}

fn distance_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

/// `EntityRobit.isItemValid`.
fn wanted(host: &dyn Host, item: EntityRef) -> Option<ItemStack> {
    let entity = host.item_entity(item)?;
    if item.is_alive(host) != Some(true) || entity.pickup_delay(host).unwrap_or(0) > 0 {
        return None;
    }
    entity.stack(host).filter(|s| s.item().id(host) != ID)
}

/// `WalkNodeEvaluator` walkable, not on leaves, and room for it (`canTeleportTo`).
fn can_stand(host: &dyn Host, level: LevelRef, [x, y, z]: [i32; 3]) -> bool {
    let below = [x, y - 1, z];
    let leaves = level.block(host, below).is_some_and(|b| b.id(host).ends_with("_leaves"));
    let dry = level.fluid_state(host, [x, y, z]).is_none_or(|f| f.is_empty());
    let solid = level.block_face_sturdy(host, below, mod_api::BlockFace::Up, mod_api::SupportType::Full) == Some(true);
    let (cx, cy, cz) = (f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5);
    solid && dry && !leaves && level.has_collisions(host, [cx - 0.3, cy + 0.001, cz - 0.3, cx + 0.3, cy + 0.65, cz + 0.3]) == Some(false)
}

/// `teleportToAroundBlockPos`.
fn teleport_near(host: &mut dyn ServerHost, e: EntityRef, level: LevelRef, around: [i32; 3]) {
    let within = |n: i32| ((crate::machines::roll() * f64::from(2 * n + 1)) as i32).min(2 * n) - n;
    for _ in 0..10 {
        let (dx, dz) = (within(3), within(3));
        if dx.abs() < 2 && dz.abs() < 2 {
            continue;
        }
        let to = [around[0] + dx, around[1] + within(1), around[2] + dz];
        if can_stand(&*host, level, to) {
            let _ = e.teleport_to(host, [f64::from(to[0]) + 0.5, f64::from(to[1]), f64::from(to[2]) + 0.5], None);
            if let Some(mob) = host.mob(e) {
                let _ = mob.stop(host);
            }
            return;
        }
    }
}

/// The owner, when they are in the Robit's level.
fn owner(host: &dyn Host, level: LevelRef, state: &Compound) -> Option<PlayerRef> {
    let player = host.player(Security::read(state).owner?)?;
    (player.level(host) == Some(level) && player.is_spectator(host) != Some(true)).then_some(player)
}

/// Picks this tick's task and moves the Robit along it.
fn think(host: &mut dyn ServerHost, e: EntityRef, level: LevelRef, at: [f64; 3], state: &Compound, energy: i64) {
    let Some(mob) = host.mob(e) else { return };
    let (was, recalc) = BRAINS.lock().unwrap().get(&e.id()).map_or((Task::None, 0), |b| (b.task, b.recalc));
    let moving = mob.is_done(&*host) == Some(false);
    let owner = owner(&*host, level, state);
    let owner_at = owner.and_then(|p| p.entity().position(&*host));
    let mut task = Task::None;
    if flag(state, "pickup") && energy > 0 {
        let near = |host: &dyn Host, item: EntityRef| {
            let d = distance_sq(at, item.position(host)?);
            (d <= SEARCH * SEARCH && wanted(host, item).is_some()).then_some(d)
        };
        task = match was {
            Task::Pickup(id) if (moving || recalc > 0) && host.entity(id).is_some_and(|i| near(&*host, i).is_some()) => was,
            _ => {
                let found = level.entities_in(&*host, at.map(|v| v - SEARCH), at.map(|v| v + SEARCH)).unwrap_or_default();
                let closest = found.into_iter().filter_map(|i| Some((near(&*host, i)?, i.id()))).min_by(|a, b| a.0.total_cmp(&b.0));
                closest.map_or(Task::None, |(_, id)| Task::Pickup(id))
            }
        };
    }
    if task == Task::None
        && let Some(there) = owner_at
    {
        let d = distance_sq(at, there);
        let follow = flag(state, "follow") && energy > 0;
        let on = if was == Task::Follow && (moving || recalc > 0) { d > FOLLOW_TO * FOLLOW_TO } else { d >= FOLLOW_FROM * FOLLOW_FROM };
        if follow && on {
            task = Task::Follow;
        } else if !flag(state, "follow") {
            // Looks up at its owner when it stays.
            let _ = mob.look_at(host, [there[0], there[1] + 1.62, there[2]]);
        }
    }
    let mut recalc = if std::mem::discriminant(&task) == std::mem::discriminant(&was) { recalc } else { 0 };
    if was != Task::None && task == Task::None {
        let _ = mob.stop(host);
        let _ = mob.set_pathfinding_malus(host, PathType::Water, 8.0);
    } else if was == Task::None && task != Task::None {
        let _ = mob.set_pathfinding_malus(host, PathType::Water, 0.0);
    }
    let target = match task {
        Task::None => None,
        Task::Pickup(id) => host.entity(id).and_then(|i| i.position(&*host)),
        Task::Follow => owner_at,
    };
    if let Some(to) = target {
        let eyes = if task == Task::Follow { 1.62 } else { 0.0 };
        let _ = mob.look_at(host, [to[0], to[1] + eyes, to[2]]);
        recalc -= 1;
        if recalc <= 0 {
            recalc = 10;
            if e.is_passenger(&*host) != Some(true) {
                if distance_sq(at, to) >= 144.0 {
                    teleport_near(host, e, level, to.map(|v| v.floor() as i32));
                } else {
                    let _ = mob.move_to(host, to, 1.0);
                }
            }
        }
    }
    BRAINS.lock().unwrap().insert(e.id(), Brain { task, recalc });
}

/// `EntityRobit.goHome`.
pub fn go_home(host: &mut dyn ServerHost, e: EntityRef) {
    let mut state = look(host, e);
    let Some((dimension, pos)) = home_of(&state) else { return };
    set_flag(&mut state, "follow", false);
    set_look(host, e, state);
    let at = [f64::from(pos[0]) + 0.5, f64::from(pos[1]) + 0.3, f64::from(pos[2]) + 0.5];
    if e.level(&*host).map(|l| l.dimension_id()) == Some(dimension.as_str()) {
        let _ = e.set_velocity(host, [0.0; 3]);
        let _ = e.teleport_to(host, at, None);
    } else {
        let _ = e.teleport_to_level(host, &dimension, at, None);
    }
}

fn is_pad(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    level.block(host, pos).is_some_and(|b| b.id(host) == CHARGEPAD)
}

/// `EntityRobit.collectItems`: one item entity a tick.
fn collect(host: &mut dyn ServerHost, e: EntityRef, level: LevelRef, at: [f64; 3], held: &mut Compound) -> bool {
    let (min, max) = ([at[0] - 1.8, at[1] - 1.5, at[2] - 1.8], [at[0] + 1.8, at[1] + 2.15, at[2] + 1.8]);
    for item in level.entities_in(&*host, min, max).unwrap_or_default() {
        let Some(stack) = wanted(&*host, item) else { continue };
        let mut items = items_of(&*host, held);
        let went = insert(&*host, &mut items, &stack);
        if went == 0 {
            continue;
        }
        let left = ItemStack::count(&stack) - went;
        let done = if left == 0 {
            item.discard(host)
        } else {
            host.item_entity(item).is_some_and(|i| i.set_stack(host, crate::machine::Stack::with_count(&stack, left)) == Ok(true))
        };
        if !done {
            continue;
        }
        set_items(&*host, held, &items);
        let pitch = ((crate::machines::roll() - crate::machines::roll()) * 0.7 + 1.0) * 2.0;
        let _ = e.play_sound(host, "minecraft:entity.item.pickup", 1.0, pitch as f32);
        return true;
    }
    false
}

struct Robit;

#[mod_api::horizon_part]
impl mod_api::EntityPart for Robit {
        fn general_entity_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::GeneralEntityTickEvent<'_>) {
        tick(host, event.entity);
    }
}

/// `EntityRobit.tick` and `baseTick`.
fn tick(host: &mut dyn ServerHost, e: EntityRef) {
    let (Some(level), Some(at)) = (e.level(&*host), e.position(&*host)) else { return };
    let state = look(host, e);
    let Some((home_level, home)) = home_of(&state) else {
        // One without a home (`/summon`) has nowhere to be.
        let _ = e.discard(host);
        return;
    };
    let ticks = e.tick_count(&*host).unwrap_or(0);
    if ticks % 20 == 0
        && let Some(there) = host.level(&home_level)
        && there.is_loaded(&*host, home)
        && !is_pad(&*host, there, home)
    {
        drop(host, e);
        return;
    }
    let new = !BRAINS.lock().unwrap().contains_key(&e.id());
    if new {
        prepare(host, e);
    }
    let _ = e.clear_fire(host);
    let before = inside(host, e);
    let mut held = before.clone();
    let mut energy = energy_of(&held).min(capacity());
    if let Some(lost) = HURT.lock().unwrap().remove(&e.id()) {
        energy = (energy - lost).max(0);
    }
    if flag(&state, "follow")
        && energy > 0
        && owner(&*host, level, &state).and_then(|p| p.entity().position(&*host)).is_some_and(|p| distance_sq(at, p) > 4.0)
        && host.mob(e).is_some_and(|m| m.is_done(&*host) == Some(false))
    {
        // `getRoundedTravelEnergy`.
        let moved = e.previous_position(&*host).map_or(0.0, |p| distance_sq(at, p).sqrt());
        energy = (energy - (1.5 * moved).ceil() as i64).max(0);
    }
    if flag(&state, "pickup") {
        collect(host, e, level, at, &mut held);
    }
    let home_now = energy == 0 && !is_pad(&*host, level, e.block_position(&*host).unwrap_or_default());
    work(host, &mut held, &mut energy);
    set_energy(&mut held, energy);
    if held != before {
        let items = held.get(&"items".into()) != before.get(&"items".into());
        set_inside(host, e, held);
        if items {
            crate::robit_menu::refresh_slots(host, e);
        }
    }
    if home_now {
        go_home(host, e);
    }
    let now = look(host, e);
    think(host, e, level, at, &now, energy);
    if !flag(&state, "manual")
        && skin_of(&state) == BASE_SKIN
        && let Some(skin) = holiday_skin(&*host)
    {
        let _ = set_skin(host, e, &skin, None);
    }
}

/// [`crate::game_tests::Check::Robit`]: one on the chargepad at `pos` smelts, keeps what a cancelled
/// transaction took, pays for damage with its energy and comes back as an item once the pad goes.
pub fn game_test(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Result<(), String> {
    use mod_api::HostTransaction;
    let item = |host: &dyn ServerHost, id: &str| mod_api::Identifier::parse(id).ok().and_then(|i| host.item_key(&i)).and_then(|k| ItemStack::new(k, 1)).ok_or(format!("no {id}"));
    let plain = stack().ok_or("no robit item")?;
    let e = place(host, level, pos, None, &plain).ok_or("it did not spawn")?;
    let iron = item(&*host, "minecraft:raw_iron")?;
    let mut held = inside(host, e);
    set_energy(&mut held, capacity());
    set_inside(host, e, held);
    let taken = host.transaction(|host, tx| if Slots(e).insert(host, tx, INPUT, &ItemResource::of(&iron), 3) == 3 { Err::<(), ()>(()) } else { Ok(()) });
    let held = inside(host, e);
    if taken.is_ok() || saved_slot(&held, INPUT).is_some() {
        return Err(format!("a cancelled insert stayed: {held:?}"));
    }
    let _ = host.transaction(|host, tx| {
        Slots(e).insert(host, tx, INPUT, &ItemResource::of(&iron), 1);
        Ok::<(), ()>(())
    });
    for _ in 0..TICKS {
        tick(host, e);
    }
    let held = inside(host, e);
    let made = ItemStack::from_nbt(&*host, saved_slot(&held, OUTPUT).ok_or(format!("nothing smelted: {held:?}"))?).map(|s| s.item().id(&*host));
    if made.as_deref() != Some("minecraft:iron_ingot") || saved_slot(&held, INPUT).is_some() || energy_of(&held) >= capacity() {
        return Err(format!("smelted {made:?}: {held:?}"));
    }
    let id = e.uuid(host).map(crate::tooltips::uuid_text).unwrap_or_default();
    let before = energy_of(&held);
    let hit = host.commands().run_command_with_output(&format!("damage {id} 0.2 minecraft:generic"));
    tick(host, e);
    if e.is_alive(&*host) != Some(true) || energy_of(&inside(host, e)) >= before {
        return Err(format!("damage {:?} left {:?} joules of {before}, alive {:?}", hit.feedback, energy_of(&inside(host, e)), e.is_alive(&*host)));
    }
    drop(host, e);
    let at = pos.map(f64::from);
    let found = level.entities_in(&*host, at.map(|v| v - 1.0), at.map(|v| v + 2.0)).unwrap_or_default();
    let back = found.into_iter().find_map(|e| host.item_entity(e)?.stack(&*host).filter(|s| s.item().id(&*host) == ID)).ok_or("no item came back")?;
    let kept = back.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    match kept.get(&crate::keep::COMPONENT.into()) {
        Some(Tag::Compound(saved)) if saved_slot(saved, OUTPUT).is_some() && kept.contains_key(&crate::energy_items::COMPONENT.into()) => Ok(()),
        _ => Err(format!("the item keeps only {kept:?}")),
    }
}

/// The energy slot, then a tick of smelting (`fillContainerOrConvert`, `updateAndProcess`).
fn work(host: &dyn Host, held: &mut Compound, energy: &mut i64) {
    if saved_slot(held, ENERGY).is_none() && saved_slot(held, INPUT).is_none() {
        held.remove(&"progress".into());
        return;
    }
    let mut items = items_of(host, held);
    let before = items.clone();
    crate::machines::charge_from_slot(host, &mut items, ENERGY, energy, capacity());
    let mut progress = progress_of(held);
    crate::xp_containment::contain(held);
    crate::machines::smelt_step(host, &mut items, [INPUT, OUTPUT], energy, &mut progress, TICKS, held);
    held.insert("progress".into(), Tag::Int(progress as i32));
    if items != before {
        set_items(host, held, &items);
    }
}

/// Why the smelter waits, as [`crate::machines::warn`] bits.
pub fn issues(host: &dyn Host, held: &Compound) -> i32 {
    crate::machines::smelt_issues(host, &items_of(host, held), [INPUT, OUTPUT], energy_of(held))
}

// ------------------------------------------------------------------ hooks

/// `EntityRobit.mobInteract`.
pub fn interact(host: HostSide<'_>, event: &mut mod_api::EntityInteractEvent<'_>) -> Option<InteractionResult> {
    if event.kind != ID {
        return None;
    }
    let HostSide::Server(host) = host else { return None };
    let player = host.players().acting_player()?;
    let e = host.entity(event.entity as u32)?;
    let held = event.stack.map(|s| s.item().id(&*host)).unwrap_or_default();
    if held == "minecraft:name_tag" {
        return None;
    }
    let security = Security::read(&look(host, e));
    if !crate::security::can_access(host, &security, player.uuid()) {
        crate::configurator::actionbar(host, player, "{\"translate\":\"security.mekanism.no_access\",\"color\":\"red\"}");
        return Some(InteractionResult::Fail);
    }
    if player.entity().is_crouching(&*host) == Some(true) {
        if held != "mekanism:configurator" {
            return Some(InteractionResult::Pass);
        }
        drop(host, e);
        return Some(InteractionResult::SuccessServer);
    }
    let _ = e.game_event(host, "minecraft:entity_interact");
    crate::robit_menu::open(host, player, e, crate::robit_menu::Page::Main);
    Some(InteractionResult::SuccessServer)
}

/// `fireImmune`: fire doesn't touch it.
pub fn incoming_damage(event: &mod_api::LivingIncomingDamageEvent<'_>) -> Flow {
    let kind = event.source.damage_type;
    if event.kind == ID && FIRE.contains(&kind.strip_prefix("minecraft:").unwrap_or(kind)) { Flow::Cancel } else { Flow::Continue }
}

/// `actuallyHurt` and `onDamageTaken`: damage costs joules, never its life (`/kill` does).
pub fn damage_pre(event: &mut mod_api::LivingDamagePreEvent<'_>) {
    if event.kind != ID {
        return;
    }
    let damage = event.container.new_damage();
    *HURT.lock().unwrap().entry(event.entity as u32).or_default() += (1_000.0 * f64::from(damage)) as i64;
    if event.source.damage_type.strip_prefix("minecraft:").unwrap_or(event.source.damage_type) != "generic_kill" {
        event.container.set_new_damage(0.0);
    }
}

/// Zombies and illagers hunt wandering traders; a Robit is none.
pub fn change_target(host: &dyn Host, event: &mod_api::LivingChangeTargetEvent<'_>) -> Flow {
    let hunted = event.new_target.as_ref().is_some_and(|t| is_robit(host, t.entity()));
    if hunted && !event.is_brain { Flow::Cancel } else { Flow::Continue }
}

/// Gives `e` up to `max` joules at its rate (`TileEntityChargepad.provideEnergy`): how many went.
pub fn charge(host: &mut dyn ServerHost, e: EntityRef, max: i64) -> i64 {
    let mut held = inside(host, e);
    let stored = energy_of(&held);
    let went = max.min(charge_rate()).min(capacity() - stored).max(0);
    if went == 0 {
        return 0;
    }
    set_energy(&mut held, stored + went);
    if set_inside(host, e, held) { went } else { 0 }
}

/// Its energy for others: in at its rate, never out (`BasicEnergyContainer.notExternal`).
struct Energy(EntityRef);

impl mod_api::EnergyHandler for Energy {
    fn amount(&self, host: &mut dyn ServerHost) -> u32 {
        energy_of(&inside(host, self.0)).min(i64::from(u32::MAX)) as u32
    }
    fn capacity(&self, _: &mut dyn ServerHost) -> u32 {
        capacity().min(i64::from(u32::MAX)) as u32
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, amount: u32) -> u32 {
        charge(host, self.0, i64::from(amount)) as u32
    }
    fn extract(&self, _: &mut dyn ServerHost, _: &Transaction, _: u32) -> u32 {
        0
    }
}

/// Its slots, for its own menus ([`crate::robit_menu`]).
struct Slots(EntityRef);

impl ResourceHandler<ItemResource> for Slots {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        SLOTS
    }
    fn resource(&self, host: &mut dyn ServerHost, i: usize) -> Option<ItemResource> {
        let held = inside(host, self.0);
        ItemStack::from_nbt(&*host, saved_slot(&held, i)?).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, i: usize) -> u32 {
        let held = inside(host, self.0);
        saved_slot(&held, i).and_then(|c| ItemStack::from_nbt(&*host, c)).map_or(0, |s| ItemStack::count(&s))
    }
    fn capacity(&self, host: &mut dyn ServerHost, _: usize, resource: &ItemResource) -> u32 {
        host.max_stack_size(resource.item()).unwrap_or(64)
    }
    fn is_valid(&self, host: &mut dyn ServerHost, i: usize, resource: &ItemResource) -> bool {
        resource.to_stack(1).is_some_and(|s| takes(&*host, i, &s))
    }
    fn insert(&self, host: &mut dyn ServerHost, _: &Transaction, i: usize, resource: &ItemResource, amount: u32) -> u32 {
        use crate::machine::Stack;
        let Some(one) = resource.to_stack(1).filter(|s| takes(&*host, i, s)) else { return 0 };
        let mut held = inside(host, self.0);
        let mut items = items_of(&*host, &held);
        let Some(slot) = items.get_mut(i) else { return 0 };
        if slot.as_ref().is_some_and(|s| !s.stacks_with(&one)) {
            return 0;
        }
        let has = slot.as_ref().map_or(0, ItemStack::count);
        let went = amount.min(host.max_stack_size(resource.item()).unwrap_or(64).saturating_sub(has));
        if went == 0 {
            return 0;
        }
        *slot = Some(one.with_count(has + went));
        set_items(&*host, &mut held, &items);
        if set_inside(host, self.0, held) { went } else { 0 }
    }
    fn extract(&self, host: &mut dyn ServerHost, _: &Transaction, i: usize, resource: &ItemResource, amount: u32) -> u32 {
        use crate::machine::Stack;
        let mut held = inside(host, self.0);
        let mut items = items_of(&*host, &held);
        let Some(slot) = items.get_mut(i) else { return 0 };
        let Some(stack) = slot.clone().filter(|s| ItemResource::of(s) == *resource) else { return 0 };
        let has = ItemStack::count(&stack);
        let came = amount.min(has);
        if came == 0 {
            return 0;
        }
        *slot = (has > came).then(|| stack.with_count(has - came));
        set_items(&*host, &mut held, &items);
        if set_inside(host, self.0, held) { came } else { 0 }
    }
}

pub fn register(r: &mut dyn Registrar) {
    // `EntityRobit.getDefaultAttributes`, the values its entity type file gives.
    if let Err(why) = r.declare_entity_attributes("mekanism:robit", "minecraft:wandering_trader", vec![("minecraft:max_health".into(), 1.0), ("minecraft:movement_speed".into(), 0.3)]) {
        eprintln!("[mekanism] no attributes for the robit: {why:?}");
    }
    #[cfg(not(target_arch = "wasm32"))]
    r.entity_part(ID, Robit);
    let item = r.item_key(ID);
    let _ = ITEM.set(item);
    r.item_part(item, Item);
    r.entity_capability_before_game(&mod_api::ENTITY_ITEMS, ID, |_, e, ()| Some(Box::new(Slots(e)) as Box<dyn ResourceHandler<ItemResource>>));
    r.entity_capability(&mod_api::ENTITY_ENERGY, ID, |_, e, _| Some(Box::new(Energy(e)) as Box<dyn mod_api::EnergyHandler>));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_needs_more_than_colours() {
        assert!(has_content("Bob") && has_content("§cBob"));
        assert!(!has_content("") && !has_content("§c") && !has_content("§c§l"));
    }

    #[test]
    fn every_pride_skin_exists_and_the_allays_is_locked() {
        let skins = crate::generated::ROBIT_SKINS;
        for name in PRIDE {
            assert!(skins.iter().any(|(id, a, t)| *id == format!("mekanism:{name}") && a.is_none() && !t.is_empty()), "{name}");
        }
        let allay = skins.iter().find(|(id, ..)| *id == "mekanism:allay").unwrap();
        assert_eq!(allay.1, Some("minecraft:husbandry/allay_deliver_item_to_player"));
        assert!(skins.iter().any(|(id, ..)| *id == BASE_SKIN));
    }

    #[test]
    fn its_state_reads_back() {
        let mut c = Compound::new();
        assert_eq!((skin_of(&c).as_str(), home_of(&c), energy_of(&c)), (BASE_SKIN, None, 0));
        c.insert("home".into(), Tag::IntArray(vec![1, 2, 3]));
        c.insert("home_level".into(), Tag::String("minecraft:overworld".into()));
        set_energy(&mut c, 500);
        set_flag(&mut c, "follow", true);
        assert_eq!(home_of(&c), Some(("minecraft:overworld".to_owned(), [1, 2, 3])));
        assert!(energy_of(&c) == 500 && flag(&c, "follow") && !flag(&c, "pickup"));
    }

    #[test]
    fn it_takes_a_percent_of_its_energy_a_tick() {
        assert_eq!((capacity(), charge_rate()), (1_000, 10));
    }
}
