//! Mekanism's worn gear: free runners, jetpacks, and the scuba tank with its mask
//! (`ItemFreeRunners`, `ItemJetpack`, `ItemScubaTank`, `ItemScubaMask`, `CommonPlayerTickHandler`,
//! `ClientTickHandler`).
//!
//! - Free runners hold 430 J (`mekanism:energy`, charged like any energy item) and, worn and
//!   charged in regular or safety mode, absorb fall damage at 1 J per half heart
//!   (`livingFall`); in regular mode they also step up half a block and mine faster on foot
//!   (attribute modifiers on the stack).
//! - A jetpack holds 24,000 mB of hydrogen (`mekanism:chemicals`). Worn, with jump held (or
//!   airborne in hover mode), it burns 1 mB a tick for 0.15 thrust (`useJetpackFuel`,
//!   `handleJetpackMotion`) and the fall is forgotten. The client moves its own player, as
//!   Mekanism's `ClientTickHandler` does; the server burns the fuel, told by the client when
//!   jump is held (`KeySync.ASCEND`).
//! - A scuba tank holds 24,000 mB of oxygen. Turned on and worn with a scuba mask, it tops the
//!   wearer's air up from the tank, at least 1 mB a tick.
//! - Chest Mode Switch (G) and Feet Mode Switch (B) step the worn jetpack, scuba tank or free
//!   runners' mode, backwards with sneak (`changeMode`).
//!
//! Jetpacks and scuba tanks fill in a tank's item slot (`chem_items.rs`).

use crate::energy_items;
use mod_api::{
    Compound, EquipmentSlot, HostSide, ItemKey, ItemStack, LivingFallEvent, LoopContext, LoopSide, PayloadCodec,
    PayloadId, PlayerRef, Registrar, ServerHost, Tag, ToClient, ToServer,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

/// What a MekaSuit bodyarmor holds: `mekaSuitJetpackMaxStorage` for each installed jetpack unit,
/// enabled or not (`ItemMekaSuitArmor.java:122-130`).
pub fn suit_hydrogen_capacity(stack: &ItemStack) -> u64 {
    crate::config::gear::MEKASUIT_JETPACK_MAX_STORAGE.get() as u64 * u64::from(crate::modules::Container::of(stack).count("mekanism:jetpack_unit"))
}
/// `ItemJetpack.useJetpackFuel`: thrust per mB burnt, one mB a tick.
pub const THRUST_PER_MB: f64 = 0.15;
/// Vanilla's `Attributes.SAFE_FALL_DISTANCE` default.
const SAFE_FALL: f64 = 3.0;

pub const CHEMICALS: &str = "mekanism:chemicals";
pub const JETPACK_MODE: &str = "mekanism:jetpack_mode";
pub const FREE_RUNNER_MODE: &str = "mekanism:free_runner_mode";
pub const SCUBA_TANK_MODE: &str = "mekanism:scuba_tank_mode";
const HYDROGEN: &str = "mekanism:hydrogen";
const OXYGEN: &str = "mekanism:oxygen";

/// `JetpackMode`, in Mekanism's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jetpack {
    Normal,
    Hover,
    Vector,
    Disabled,
}

impl Jetpack {
    const ALL: [Jetpack; 4] = [Jetpack::Normal, Jetpack::Hover, Jetpack::Vector, Jetpack::Disabled];
    fn name(self) -> &'static str {
        match self {
            Jetpack::Normal => "normal",
            Jetpack::Hover => "hover",
            Jetpack::Vector => "vector",
            Jetpack::Disabled => "disabled",
        }
    }
    fn color(self) -> &'static str {
        match self {
            Jetpack::Normal => "dark_green",
            Jetpack::Hover => "dark_aqua",
            Jetpack::Vector => "gold",
            Jetpack::Disabled => "dark_red",
        }
    }
    fn parse(s: &str) -> Self {
        Self::ALL.into_iter().find(|m| m.name() == s).unwrap_or(Jetpack::Normal)
    }
    fn adjust(self, shift: i32) -> Self {
        let at = Self::ALL.iter().position(|m| *m == self).unwrap_or(0) as i32;
        Self::ALL[(at + shift).rem_euclid(4) as usize]
    }
}

/// `FreeRunnerMode`: whether it stops falls and whether it steps up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreeRunner {
    Normal,
    Safety,
    Disabled,
}

impl FreeRunner {
    const ALL: [FreeRunner; 3] = [FreeRunner::Normal, FreeRunner::Safety, FreeRunner::Disabled];
    fn name(self) -> &'static str {
        match self {
            FreeRunner::Normal => "normal",
            FreeRunner::Safety => "safety",
            FreeRunner::Disabled => "disabled",
        }
    }
    fn color(self) -> &'static str {
        match self {
            FreeRunner::Normal => "dark_green",
            FreeRunner::Safety => "gold",
            FreeRunner::Disabled => "dark_red",
        }
    }
    fn parse(s: &str) -> Self {
        Self::ALL.into_iter().find(|m| m.name() == s).unwrap_or(FreeRunner::Normal)
    }
    fn adjust(self, shift: i32) -> Self {
        let at = Self::ALL.iter().position(|m| *m == self).unwrap_or(0) as i32;
        Self::ALL[(at + shift).rem_euclid(3) as usize]
    }
    pub fn prevents_fall_damage(self) -> bool {
        self != FreeRunner::Disabled
    }
    pub fn steps_up(self) -> bool {
        self == FreeRunner::Normal
    }
}

/// A string component (a mode by its serialized name).
struct Text(&'static str);
impl mod_api::Component for Text {
    type Value = String;
    fn id(&self) -> &str {
        self.0
    }
    fn decode(&self, value: &Tag) -> Option<String> {
        match value {
            Tag::String(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        }
    }
    fn encode(&self, value: String) -> Tag {
        Tag::String(value.as_str().into())
    }
}

/// A boolean component.
struct Flag(&'static str);
impl mod_api::Component for Flag {
    type Value = bool;
    fn id(&self) -> &str {
        self.0
    }
    fn decode(&self, value: &Tag) -> Option<bool> {
        match value {
            Tag::Byte(b) => Some(*b != 0),
            _ => None,
        }
    }
    fn encode(&self, value: bool) -> Tag {
        Tag::Byte(value as i8)
    }
}

/// Any component as its NBT.
struct Raw(&'static str);
impl mod_api::Component for Raw {
    type Value = Tag;
    fn id(&self) -> &str {
        self.0
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

/// The amount of `chemical` in a `mekanism:chemicals` list.
pub fn chemical_in(list: &Tag, chemical: &str) -> u64 {
    let Tag::List(list) = list else { return 0 };
    list.iter()
        .find_map(|t| match t {
            Tag::Compound(c) => match (c.get(&"id".into()), c.get(&"amount".into())) {
                (Some(Tag::String(id)), Some(Tag::Long(a))) if id.to_string_lossy() == chemical => Some((*a).max(0) as u64),
                (Some(Tag::String(id)), Some(Tag::Int(a))) if id.to_string_lossy() == chemical => Some((*a).max(0) as u64),
                _ => None,
            },
            _ => None,
        })
        .unwrap_or(0)
}

/// A `mekanism:chemicals` list holding `amount` of `chemical` (empty when none).
pub fn chemical_list(chemical: &str, amount: u64) -> Tag {
    if amount == 0 {
        return Tag::List(Vec::new());
    }
    let mut c = Compound::new();
    c.insert("id".into(), Tag::String(chemical.into()));
    c.insert("amount".into(), Tag::Long(amount as i64));
    Tag::List(vec![Tag::Compound(c)])
}

fn held(stack: &ItemStack, chemical: &str) -> u64 {
    stack.get(&Raw(CHEMICALS)).map_or(0, |t| chemical_in(&t, chemical))
}

fn with_chemical(stack: &ItemStack, chemical: &str, amount: u64) -> ItemStack {
    let mut out = stack.clone();
    let _ = out.set(&Raw(CHEMICALS), chemical_list(chemical, amount));
    out
}

fn jetpack_mode(stack: &ItemStack) -> Jetpack {
    stack.get(&Text(JETPACK_MODE)).map_or(Jetpack::Normal, |s| Jetpack::parse(&s))
}

pub(crate) fn hydrogen(stack: &ItemStack) -> u64 {
    held(stack, HYDROGEN)
}

pub(crate) fn with_hydrogen(stack: &ItemStack, amount: u64) -> ItemStack {
    with_chemical(stack, HYDROGEN, amount)
}

/// The jetpack a chest item is, if any: its mode and thrust multiplier. A MekaSuit bodyarmor's
/// enabled jetpack unit flies with its own mode and multipliers (`ModuleJetpackUnit`).
fn jetpack_of(k: &Keys, stack: &ItemStack) -> Option<(Jetpack, f64)> {
    if is_jetpack(k, stack) {
        return Some((jetpack_mode(stack), 1.0));
    }
    let c = crate::modules::Container::of(stack);
    let m = c.enabled("mekanism:jetpack_unit")?;
    let mode = Jetpack::ALL[m.choice("jetpack_mode").min(3)];
    let mult = if mode == Jetpack::Hover { m.choice("jetpack_mult.hover") } else { m.choice("jetpack_mult") };
    Some((mode, crate::modules::THRUST_MULT[mult.min(4)]))
}

fn free_runner_mode(stack: &ItemStack) -> FreeRunner {
    stack.get(&Text(FREE_RUNNER_MODE)).map_or(FreeRunner::Normal, |s| FreeRunner::parse(&s))
}

fn scuba_on(stack: &ItemStack) -> bool {
    stack.get(&Flag(SCUBA_TANK_MODE)).unwrap_or(false)
}

pub(crate) fn modifier(kind: &str, id: &str, amount: f64, slot: &str) -> Tag {
    let mut c = Compound::new();
    c.insert("type".into(), Tag::String(format!("minecraft:{kind}").as_str().into()));
    c.insert("id".into(), Tag::String(id.into()));
    c.insert("amount".into(), Tag::Double(amount.to_bits()));
    c.insert("operation".into(), Tag::String("add_value".into()));
    c.insert("slot".into(), Tag::String(slot.into()));
    Tag::Compound(c)
}

/// The free runners' attribute modifiers in `mode` (`ItemFreeRunners.adjustAttributes`,
/// `PlayerState.updateStepAssist`), after the armored ones' armour
/// (`MekanismArmorMaterials.armoredFreeRunners`). The converter writes the regular-mode list
/// into the item's data (`tools/convert.py`, `FREE_RUNNER_MODIFIERS`).
pub fn free_runner_modifiers(mode: FreeRunner, armored: bool) -> Vec<Tag> {
    let mut list = Vec::new();
    if armored {
        list.push(modifier("armor", "minecraft:armor.boots", 3.0, "feet"));
        list.push(modifier("armor_toughness", "minecraft:armor.boots", 2.0, "feet"));
    }
    if mode == FreeRunner::Normal {
        list.push(modifier("movement_efficiency", "mekanism:free_runners", 1.0, "feet"));
    }
    if mode.steps_up() {
        list.push(modifier("step_height", "mekanism:step_assist", 0.5, "feet"));
    }
    list
}

/// What a fall of `distance` blocks costs free runners holding `stored` J (`livingFall`):
/// `None` when it wouldn't hurt; else the joules taken and the distance left to hurt by (0 when
/// all of it is absorbed and the fall is cancelled).
pub fn absorb_fall(distance: f64, multiplier: f64, stored: i64, suit: bool) -> Option<(i64, f64)> {
    let fallen = (distance - SAFE_FALL).max(0.0);
    if fallen <= 1e-5 {
        return None;
    }
    let damage = (fallen * multiplier).ceil();
    if damage <= 0.0 {
        return None;
    }
    // `getFallAbsorptionEnergyInfo`: the boots have their own ratio and cost.
    use crate::config::gear as c;
    let (ratio, cost) = if suit {
        (c::MEKASUIT_FALL_DAMAGE_RATIO.get(), c::MEKASUIT_ENERGY_USAGE_FALL.get())
    } else {
        (c::FREE_RUNNER_FALL_DAMAGE_RATIO.get(), c::FREE_RUNNER_FALL_ENERGY_COST.get())
    };
    let amount = damage * ratio;
    let needed = (cost as f64 * amount).ceil() as i64;
    let (taken, ratio) = if needed <= 0 {
        (0, ratio)
    } else {
        let taken = stored.clamp(0, needed);
        (taken, ratio * taken as f64 / needed as f64)
    };
    if ratio <= 0.0 {
        return None;
    }
    let remaining = damage * (1.0 - ratio).max(0.0);
    if remaining <= 1e-5 {
        return Some((taken, 0.0));
    }
    Some((taken, remaining / multiplier + SAFE_FALL))
}

/// What a player does this tick, for the jetpack (`getPlayerJetpackMode`, `handleJetpackMotion`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Flight {
    pub ascending: bool,
    pub descending: bool,
    /// On the ground, sleeping or flying in creative (`isOnGroundOrSleeping`).
    pub grounded: bool,
    pub fall_flying: bool,
    pub spectator: bool,
    /// Yaw and pitch in degrees.
    pub rotation: [f32; 2],
}

/// The mode the jetpack runs in this tick, `Disabled` when it doesn't (`getPlayerJetpackMode`).
pub fn active_mode(mode: Jetpack, f: &Flight) -> Jetpack {
    if f.spectator || mode == Jetpack::Disabled {
        return Jetpack::Disabled;
    }
    match mode {
        Jetpack::Hover if (f.ascending && !f.descending) || !f.grounded => mode,
        Jetpack::Hover => Jetpack::Disabled,
        _ if f.ascending => mode,
        _ => Jetpack::Disabled,
    }
}

/// Vanilla's `Entity.calculateViewVector`.
fn view_vector(pitch: f32, yaw: f32) -> [f64; 3] {
    let f = f64::from(pitch).to_radians();
    let g = -f64::from(yaw).to_radians();
    let (h, i, j, k) = (g.cos(), g.sin(), f.cos(), f.sin());
    [i * j, -k, h * j]
}

fn vertical_coefficient(y: f64) -> f64 {
    (-y).exp().min(1.0)
}

/// The motion after a tick of thrust in `mode` (`handleJetpackMotion`), and whether the fall is
/// forgotten (not while gliding with an elytra).
pub fn jetpack_motion(mode: Jetpack, thrust: f64, motion: [f64; 3], f: &Flight) -> ([f64; 3], bool) {
    let [x, y, z] = motion;
    let mode = if mode == Jetpack::Vector && f.descending { Jetpack::Normal } else { mode };
    let [yaw, pitch] = f.rotation;
    match mode {
        Jetpack::Normal | Jetpack::Vector if f.fall_flying => {
            let forward = view_vector(pitch, yaw);
            let mut out = motion;
            for a in 0..3 {
                let drag = (forward[a] * 1.5 - motion[a]) * 0.5;
                out[a] += forward[a] * thrust + drag;
            }
            (out, false)
        }
        Jetpack::Normal => ([x + 0.08 * x, y + thrust * vertical_coefficient(y), z + 0.08 * z], true),
        Jetpack::Vector => {
            let up = view_vector(pitch - 90.0, yaw);
            ([x + up[0] * thrust, y + up[1] * thrust * vertical_coefficient(y), z + up[2] * thrust], true)
        }
        Jetpack::Hover => {
            let y = if f.ascending == f.descending {
                if y > 0.0 {
                    (y - thrust).max(0.0)
                } else if y < 0.0 && !f.grounded {
                    (y + thrust).min(0.0)
                } else {
                    y
                }
            } else if f.ascending {
                (y + thrust).min(2.0 * thrust)
            } else if !f.grounded {
                (y - thrust).max(-2.0 * thrust)
            } else {
                y
            };
            ([x, y, z], true)
        }
        Jetpack::Disabled => (motion, false),
    }
}

struct Keys {
    free_runners: ItemKey,
    free_runners_armored: ItemKey,
    jetpack: ItemKey,
    jetpack_armored: ItemKey,
    scuba_tank: ItemKey,
    scuba_mask: ItemKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();
static MODE_SWITCH: OnceLock<ToServer<ArmorMode>> = OnceLock::new();
static ASCEND: OnceLock<ToServer<Ascend>> = OnceLock::new();
/// Players (by UUID) whose client holds jump (`Mekanism.keyMap`, `KeySync.ASCEND`).
static ASCENDING: Mutex<BTreeSet<u128>> = Mutex::new(BTreeSet::new());
/// The client's last sent jump state.
static SENT_ASCEND: Mutex<Option<bool>> = Mutex::new(None);
/// Server players (by entity id) wearing free runners that stop falls or MekaSuit boots, with
/// their joules, and whether it is the boots.
static FALL_GUARDS: Mutex<BTreeMap<u32, (i64, bool)>> = Mutex::new(BTreeMap::new());
/// Joules owed by free runners for falls they absorbed, by entity id.
static FALL_BILLS: Mutex<BTreeMap<u32, i64>> = Mutex::new(BTreeMap::new());

const MOD: &str = crate::MOD_ID;
const HEAD_KEY: &str = "head_mode";
const CHEST_KEY: &str = "chest_mode";
const LEGS_KEY: &str = "legs_mode";
const FEET_KEY: &str = "feet_mode";

/// `PacketModeChange` for an armour slot (head, chest, legs, feet): step the worn item's mode,
/// backwards with sneak.
#[derive(PayloadCodec)]
pub struct ArmorMode {
    slot: u8,
    back: bool,
}

/// `PacketKey` for `KeySync.ASCEND`: the client holds jump, or let go.
#[derive(PayloadCodec)]
pub struct Ascend {
    down: bool,
}

fn is_jetpack(k: &Keys, stack: &ItemStack) -> bool {
    stack.item() == k.jetpack || stack.item() == k.jetpack_armored
}

fn is_free_runners(k: &Keys, stack: &ItemStack) -> bool {
    stack.item() == k.free_runners || stack.item() == k.free_runners_armored
}

/// How much higher worn free runners let their wearer step.
pub fn free_runner_step(stack: &ItemStack) -> f64 {
    let ours = KEYS.get().is_some_and(|k| is_free_runners(k, stack));
    if ours && free_runner_mode(stack).steps_up() { 0.5 } else { 0.0 }
}

/// Steps the mode of the item worn on the chest or the feet (`changeMode`).
fn change_mode(host: &mut dyn ServerHost, player: PlayerRef, feet: bool, back: bool) -> Option<()> {
    let k = KEYS.get()?;
    let living = host.living(player.entity())?;
    let slot = if feet { EquipmentSlot::Feet } else { EquipmentSlot::Chest };
    let mut stack = living.equipment(&*host, slot)?;
    let shift = if back { -1 } else { 1 };
    let json = if is_jetpack(k, &stack) {
        let next = jetpack_mode(&stack).adjust(shift);
        stack.set(&Text(JETPACK_MODE), next.name().to_owned()).ok()?;
        format!("{{\"translate\":\"jetpack.mekanism.mode_change\",\"color\":\"gray\",\"with\":[{{\"translate\":\"jetpack.mekanism.{}\",\"color\":\"{}\"}}]}}", next.name(), next.color())
    } else if stack.item() == k.scuba_tank {
        let on = !scuba_on(&stack);
        stack.set(&Flag(SCUBA_TANK_MODE), on).ok()?;
        let (word, color) = if on { ("on", "green") } else { ("off", "dark_red") };
        format!("{{\"translate\":\"tooltip.mekanism.flowing\",\"color\":\"gray\",\"with\":[{{\"translate\":\"boolean.mekanism.{word}\",\"color\":\"{color}\"}}]}}")
    } else if is_free_runners(k, &stack) {
        let next = free_runner_mode(&stack).adjust(shift);
        stack.set(&Text(FREE_RUNNER_MODE), next.name().to_owned()).ok()?;
        let armored = stack.item() == k.free_runners_armored;
        stack.set(&Raw("minecraft:attribute_modifiers"), Tag::List(free_runner_modifiers(next, armored))).ok()?;
        format!("{{\"translate\":\"free_runner.mekanism.mode_change\",\"color\":\"gray\",\"with\":[{{\"translate\":\"free_runner.mekanism.{}\",\"color\":\"{}\"}}]}}", next.name(), next.color())
    } else {
        return None;
    };
    living.set_equipment(host, slot, Some(stack)).ok()?;
    crate::configurator::actionbar(host, player, &json);
    Some(())
}

/// Client: the mode keys, and the jump state the server needs for the jetpack.
pub fn client_tick(host: &mut dyn mod_api::ClientHost) {
    for (key, slot) in [(HEAD_KEY, 0), (CHEST_KEY, 1), (LEGS_KEY, 2), (FEET_KEY, 3)] {
        while host.consume_click(MOD, key) {
            let back = host.mapping("key.sneak").ok().flatten().is_some_and(|m| m.down);
            if let Some(token) = MODE_SWITCH.get() {
                let _ = token.send(host, &ArmorMode { slot, back });
            }
            let worn = [EquipmentSlot::Head, EquipmentSlot::Chest, EquipmentSlot::Legs, EquipmentSlot::Feet][slot as usize];
            let id = host.local_player().and_then(|p| host.living(p.entity())).and_then(|l| l.equipment(&*host, worn)).map(|s| (s.item().id(&*host), s));
            if id.as_ref().is_some_and(|(id, s)| is_mode_item_for(id, s, worn)) {
                hydraulic(host);
            }
        }
    }
}

/// `MekanismKeyHandler.handlePotentialModeItem`: a mode key that reached a mode item clicks.
pub fn hydraulic(host: &mut dyn mod_api::ClientHost) {
    let _ = host.play_local_sound(&mod_api::SoundPlay::ui("mekanism:item.hydraulic"), 0);
}

/// `IModeItem.isModeItem(stack, slot)`: the item changes modes from `slot`. MekaSuit pieces and
/// the Meka-Tool only with an enabled module that the mode key reaches (`handlesModeChange`).
pub fn is_mode_item_for(id: &str, stack: &ItemStack, slot: EquipmentSlot) -> bool {
    let by_modules = || crate::modules::Container::of(stack).modules.iter().any(|m| m.enabled && m.mode_key && m.def().is_some_and(|d| d.mode_key));
    match (slot, id) {
        (EquipmentSlot::Chest, "mekanism:jetpack" | "mekanism:jetpack_armored" | "mekanism:scuba_tank") => true,
        (EquipmentSlot::Feet, "mekanism:free_runners" | "mekanism:free_runners_armored") => true,
        (EquipmentSlot::Head, "mekanism:mekasuit_helmet")
        | (EquipmentSlot::Chest, "mekanism:mekasuit_bodyarmor")
        | (EquipmentSlot::Legs, "mekanism:mekasuit_pants")
        | (EquipmentSlot::Feet, "mekanism:mekasuit_boots")
        | (EquipmentSlot::MainHand, "mekanism:meka_tool") => by_modules(),
        _ => false,
    }
}

/// `PacketPlayerData`: whether a player's jetpack thrusts and gravitational modulation flies,
/// for the other clients' sounds and exhaust (the server works it out from the jump key, fuel
/// and abilities it already has).
#[derive(PayloadCodec)]
pub struct PlayerData {
    entity: i32,
    jetpack: bool,
    gravity: bool,
}

static PLAYER_DATA: OnceLock<ToClient<PlayerData>> = OnceLock::new();
/// A player's state (jetpack, gravitational modulation), by entity id; none when both are off.
type Flying = std::collections::BTreeMap<u32, (bool, bool)>;
/// Server: every player's state, and the players that were sent the others'.
static SERVER_FLYING: Mutex<Flying> = Mutex::new(Flying::new());
static SYNCED: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());
/// Client: the other players' state (`PlayerState`).
static CLIENT_FLYING: Mutex<Flying> = Mutex::new(Flying::new());

/// Stores a player's state; whether it changed.
fn note(flying: &mut Flying, id: u32, state: (bool, bool)) -> bool {
    let was = if state == (false, false) { flying.remove(&id) } else { flying.insert(id, state) };
    was.unwrap_or_default() != state
}

/// Server: notes whether `player`'s jetpack thrusts and modulation flies, telling every client on
/// a change, and sends a player new to this sync the others' state (`PacketResetPlayerClient` on
/// login).
fn sync_flying(host: &mut dyn ServerHost, player: PlayerRef, flying: bool) {
    let Some(token) = PLAYER_DATA.get() else { return };
    let id = player.entity().id();
    let gravity = crate::mekasuit::gravitational_modulation_on(&*host, player);
    if note(&mut SERVER_FLYING.lock().unwrap(), id, (flying, gravity)) {
        let _ = token.send_to_all(host, &PlayerData { entity: id as i32, jetpack: flying, gravity });
    }
    if SYNCED.lock().unwrap().insert(id) {
        let others: Vec<(u32, (bool, bool))> = SERVER_FLYING.lock().unwrap().iter().map(|(e, s)| (*e, *s)).filter(|(e, _)| *e != id).collect();
        for (e, (jetpack, gravity)) in others {
            let _ = token.send(host, player, &PlayerData { entity: e as i32, jetpack, gravity });
        }
    }
}

/// Client: a worn jetpack moves the local player (`ClientTickHandler`); every player's jetpack
/// and scuba mask sound while in use (`JetpackSound`, `ScubaMaskSound`), with their exhaust,
/// bubbles and flamethrower sounds and pilot flame (`RenderTickHandler` draws them for all).
fn client_player_tick(host: &mut dyn mod_api::ClientHost, player: PlayerRef) -> Option<()> {
    let (flying, gravity) = if host.local_player() == Some(player) {
        crate::gear_sound::geiger(host, player);
        (jetpack_tick(host, player).is_some(), crate::mekasuit::gravitational_modulation_on(&*host, player))
    } else {
        CLIENT_FLYING.lock().unwrap().get(&player.entity().id()).copied().unwrap_or_default()
    };
    crate::gear_sound::set(host, player, crate::gear_sound::Kind::Jetpack, flying);
    crate::gear_sound::set(host, player, crate::gear_sound::Kind::GravitationalModulation, gravity);
    let scuba = scuba_mask_on(host, player);
    crate::gear_sound::set(host, player, crate::gear_sound::Kind::ScubaMask, scuba);
    crate::gear_sound::flamethrower(host, player);
    let e = player.entity();
    let pose = e.pose(&*host);
    let lean = {
        let mut leans = LEANS.lock().unwrap();
        // Only those leaning are worth keeping.
        leans.retain(|id, l| *id == e.id() || *l != Lean::default());
        let lean = leans.entry(e.id()).or_default();
        lean.tick(pose);
        *lean
    };
    if flying {
        jetpack_particles(host, player, lean);
    }
    if e.tick_count(&*host).unwrap_or(0) % 4 == 0 {
        if scuba && e.is_in_water(&*host) == Some(true) {
            scuba_particles(host, player);
        }
        // An idle flamethrower's pilot flame, in the hand not being used.
        let used = host.living(e).and_then(|l| l.used_item_hand(&*host));
        let hands = match used {
            Some(mod_api::Hand::Main) => vec![mod_api::Hand::Off],
            Some(mod_api::Hand::Off) => vec![mod_api::Hand::Main],
            None => vec![mod_api::Hand::Main, mod_api::Hand::Off],
        };
        for hand in hands {
            if pilot_flame(host, player, hand).is_some() {
                break;
            }
        }
    }
    Some(())
}

/// `tryAddIdleFlamethrowerParticles`: a flamethrower holding hydrogen in `hand` shows a small
/// flame at its nozzle (none while it fires: that hand is in use).
fn pilot_flame(host: &mut dyn mod_api::ClientHost, player: PlayerRef, hand: mod_api::Hand) -> Option<()> {
    let [flame, ..] = *PARTICLES.get()?;
    let e = player.entity();
    let living = host.living(e)?;
    let slot = if hand == mod_api::Hand::Main { EquipmentSlot::MainHand } else { EquipmentSlot::OffHand };
    let stack = living.equipment(&*host, slot)?;
    if Some(stack.item()) != FLAMETHROWER.get().copied() || !matches!(crate::chem_items::contents(&stack), Some((ref c, n)) if c == HYDROGEN && n > 0) {
        return None;
    }
    let right_arm = e.main_arm(&*host) != Some(mod_api::MainHand::Left);
    let right = (hand == mod_api::Hand::Main) == right_arm;
    let vehicle = e.vehicle(&*host);
    let offset = if host.local_player() == Some(player) && host.camera_type() == mod_api::CameraType::FirstPerson {
        let view = e.view_vector(&*host)?;
        let angle = if right { -15f64 } else { 15.0 }.to_radians();
        let v = rotate(view, 0.0, angle);
        [v[0], v[1] + e.eye_height(&*host).map_or(1.62, f64::from) - 0.5, v[2]]
    } else {
        let (mut x, mut y, mut z) = (if right { -0.35 } else { 0.35 }, 0.65, 1.35);
        if e.is_crouching(&*host) == Some(true) {
            x += if right { -0.05 } else { 0.05 };
            y -= 0.7;
            z -= 0.4;
        } else if vehicle.is_some() {
            y += 0.4;
            z += 0.1;
        }
        rotate([x, y, z], 0.0, -f64::from(e.body_yaw(&*host).unwrap_or(0.0)).to_radians())
    };
    let feet = e.position(&*host)?;
    let motion = vehicle.unwrap_or(e).velocity(&*host)?;
    let level = vehicle.is_some() || e.on_ground(&*host) == Some(true);
    let (at, velocity) = flame_start(std::array::from_fn(|i| feet[i] + offset[i]), [motion[0], if level { 0.0 } else { motion[1] }, motion[2]]);
    let _ = host.add_particle(&mod_api::ParticleOptions::simple(flame), at, velocity);
    Some(())
}

/// The particles' keys: Mekanism's own flame, smoke and bubble, which are the vanilla ones drawn
/// brighter (`JetpackFlameParticle`, `JetpackSmokeParticle`) or living twice as long
/// (`ScubaBubbleParticle`), and none before their first tick.
///
/// What they do is in `assets/mekanism/polytone/custom_particles/`: Horizon runs particle types
/// written that way, and only there can a mod's particle have a light of its own (block light 12
/// of 15, 192 of 240; Mekanism: 190 to 210 by the brightness setting). Their constructors' random
/// starts are [`flame_start`], [`smoke_start`] and [`bubble_start`].
static PARTICLES: OnceLock<[mod_api::ParticleKey; 3]> = OnceLock::new();
static FLAMETHROWER: OnceLock<ItemKey> = OnceLock::new();
static FX_RANDOM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x2545_F491_4F6C_DD1D);

pub(crate) fn fx_random() -> f64 {
    use std::sync::atomic::Ordering;
    let mut x = FX_RANDOM.load(Ordering::Relaxed);
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    FX_RANDOM.store(x, Ordering::Relaxed);
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// The velocity vanilla's `Particle` constructor draws around none, from four draws of 0 to 1.
fn drift(r: [f64; 4]) -> [f64; 3] {
    let v = [r[0], r[1], r[2]].map(|r| (r * 2.0 - 1.0) * 0.4);
    let length = v.iter().map(|c| c * c).sum::<f64>().sqrt().max(1e-9);
    let speed = (r[3] + 1.0) * 0.15;
    [v[0] / length * speed * 0.4, v[1] / length * speed * 0.4 + 0.1, v[2] / length * speed * 0.4]
}

fn drifting() -> [f64; 3] {
    drift([fx_random(), fx_random(), fx_random(), fx_random() + fx_random()])
}

/// `RisingParticle`'s constructor: the velocity a flame sets off with, and up to 0.05 blocks of
/// scatter.
fn flame_start(at: [f64; 3], velocity: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let d = drifting();
    (at.map(|c| c + (fx_random() - fx_random()) * 0.05), std::array::from_fn(|i| d[i] * 0.01 + velocity[i]))
}

/// `BaseAshSmokeParticle`'s constructor, as `SmokeParticle` calls it.
fn smoke_start(velocity: [f64; 3]) -> [f64; 3] {
    let d = drifting();
    std::array::from_fn(|i| d[i] * 0.1 + velocity[i])
}

/// `BubbleParticle`'s constructor.
fn bubble_start(velocity: [f64; 3]) -> [f64; 3] {
    velocity.map(|c| c * 0.2 + (fx_random() * 2.0 - 1.0) * 0.02)
}

/// `Vec3.xRot` then `Vec3.yRot`.
fn rotate(v: [f64; 3], x_angle: f64, y_angle: f64) -> [f64; 3] {
    let (c, s) = (x_angle.cos(), x_angle.sin());
    let v = [v[0], v[1] * c + v[2] * s, v[2] * c - v[1] * s];
    let (c, s) = (y_angle.cos(), y_angle.sin());
    [v[0] * c + v[2] * s, v[1], v[2] * c - v[0] * s]
}

/// How far a player has leant into swimming or gliding.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Lean {
    /// `LivingEntity.swimAmount`: 0 to 1.
    swim: f32,
    /// `LivingEntity.fallFlyTicks`.
    fall_flying: u32,
}

impl Lean {
    /// `updateSwimAmount` and the count of ticks spent gliding.
    fn tick(&mut self, pose: Option<&str>) {
        self.swim = if pose == Some("swimming") { (self.swim + 0.09).min(1.0) } else { (self.swim - 0.09).max(0.0) };
        self.fall_flying = if pose == Some("fall_flying") { self.fall_flying.saturating_add(1) } else { 0 };
    }

    /// `doJetpackRender`'s `xAngle` in degrees, of a player not crouching.
    fn angle(self, pitch: f64, in_water: bool) -> f64 {
        if self.fall_flying > 0 {
            // `AvatarRenderState.fallFlyingScale`.
            (f64::from(self.fall_flying).powi(2) / 100.0).min(1.0) * (-90.0 - pitch)
        } else {
            f64::from(self.swim) * if in_water { -90.0 - pitch } else { -90.0 }
        }
    }
}

/// Every player's lean on this client, by entity id.
static LEANS: Mutex<BTreeMap<u32, Lean>> = Mutex::new(BTreeMap::new());

/// Where `RenderTickHandler.doJetpackRender` puts the exhaust, from the player's feet: the left
/// and right nozzles and the centre, with the angle it tilts by (standing or crouching).
pub fn jetpack_nozzles(eye_height: f64, crouching: bool, body_yaw: f32, centre_x: f64) -> [[f64; 3]; 4] {
    let y_angle = -f64::from(body_yaw).to_radians();
    let (x_angle, base, side_z, centre_z) = if crouching {
        (20f64.to_radians(), [0.0, eye_height + 0.5, 0.0], -0.8, -0.9)
    } else {
        (0.0, rotate([0.0, eye_height, 0.0], 0.0, y_angle), -0.54, -0.2)
    };
    [
        base,
        rotate([-0.43, -0.55, side_z], x_angle, y_angle),
        rotate([0.43, -0.55, side_z], x_angle, y_angle),
        rotate([centre_x, -0.86, centre_z], x_angle, y_angle),
    ]
}

/// [`jetpack_nozzles`] of a player leaning by `angle` degrees ([`Lean::angle`]): gliding on an
/// elytra (`Some` in `gliding`, true unless it is the local player in first person), or `None`,
/// in or on the way out of a swim (`swimming` while still in its pose).
fn jetpack_nozzles_lying(eye_height: f64, angle: f64, gliding: Option<bool>, swimming: bool, body_yaw: f32, centre_x: f64) -> [[f64; 3]; 4] {
    let y_angle = -f64::from(body_yaw).to_radians();
    let x_angle = angle.to_radians();
    let (eye, lift, centre_z) = match gliding {
        Some(true) => (1.62, 0.5, -0.3),
        Some(false) => (eye_height, 0.0, -0.2),
        None => (eye_height, if swimming { 0.5 } else { 0.0 }, -0.2),
    };
    let base = rotate([0.0, eye, 0.0], x_angle, y_angle);
    [
        [base[0], base[1] + lift, base[2]],
        rotate([-0.43, -0.55, -0.54], x_angle, y_angle),
        rotate([0.43, -0.55, -0.54], x_angle, y_angle),
        rotate([centre_x, -0.86, centre_z], x_angle, y_angle),
    ]
}

/// A player's jetpack exhaust: a flame and a smoke from each nozzle every tick.
fn jetpack_particles(host: &mut dyn mod_api::ClientHost, player: PlayerRef, lean: Lean) -> Option<()> {
    let [flame, smoke, _] = *PARTICLES.get()?;
    let e = player.entity();
    let feet = e.position(&*host)?;
    let motion = e.velocity(&*host)?;
    let crouching = e.is_crouching(&*host) == Some(true);
    let eye = e.eye_height(&*host).map_or(1.62, f64::from);
    let yaw = e.body_yaw(&*host).unwrap_or(0.0);
    let random = (fx_random() - 0.5) * 0.1;
    let centre_x = (fx_random() - 0.5) * 0.4;
    let pitch = -e.view_vector(&*host).map_or(0.0, |v| v[1].clamp(-1.0, 1.0).asin().to_degrees());
    let in_water = e.is_in_water(&*host) == Some(true);
    let angle = lean.angle(pitch, in_water);
    let [base, left, right, centre] = match e.pose(&*host) {
        _ if crouching => jetpack_nozzles(eye, true, yaw, centre_x),
        Some("fall_flying") => {
            let first_person = host.local_player() == Some(player) && host.camera_type() == mod_api::CameraType::FirstPerson;
            jetpack_nozzles_lying(eye, angle, Some(!first_person), false, yaw, centre_x)
        }
        pose => jetpack_nozzles_lying(eye, angle, None, pose == Some("swimming"), yaw, centre_x),
    };
    let at = |v: [f64; 3]| std::array::from_fn::<f64, 3, _>(|i| feet[i] + base[i] + v[i] + motion[i]);
    for (v, jitter) in [(left, random), (right, random), (centre, 0.0)] {
        let velocity = std::array::from_fn(|i| v[i] * 0.2 + motion[i] + v[i] * jitter);
        let (from, off) = flame_start(at(v), velocity);
        let _ = host.add_particle(&mod_api::ParticleOptions::simple(flame), from, off);
        let _ = host.add_particle(&mod_api::ParticleOptions::simple(smoke), at(v), smoke_start(velocity));
    }
    Some(())
}

/// `doScubaRender`: a bubble in front of the mask.
fn scuba_particles(host: &mut dyn mod_api::ClientHost, player: PlayerRef) -> Option<()> {
    let [_, _, bubble] = *PARTICLES.get()?;
    let e = player.entity();
    let view = e.view_vector(&*host)?;
    let eye = e.eye_position(&*host)?;
    let motion = e.velocity(&*host)?;
    let v = [0.4 * view[0], 0.4 * view[1] - 0.2, 0.4 * view[2]];
    let at = std::array::from_fn(|i| eye[i] + v[i]);
    let velocity = [v[0] * 0.2 + motion[0], v[1] * 0.2 + motion[1] + 0.2, v[2] * 0.2 + motion[2]];
    let _ = host.add_particle(&mod_api::ParticleOptions::simple(bubble), at, bubble_start(velocity));
    Some(())
}

/// `CommonPlayerTickHandler.isScubaMaskOn`: a scuba mask on the head, a scuba tank turned on and
/// holding oxygen on the chest.
fn scuba_mask_on(host: &dyn mod_api::ClientHost, player: PlayerRef) -> bool {
    let (Some(k), Some(living)) = (KEYS.get(), host.living(player.entity())) else { return false };
    let mask = living.equipment(host, EquipmentSlot::Head);
    let tank = living.equipment(host, EquipmentSlot::Chest);
    mask.is_some_and(|m| m.item() == k.scuba_mask) && tank.is_some_and(|t| t.item() == k.scuba_tank && scuba_on(&t) && held(&t, OXYGEN) > 0)
}

/// The local player's jetpack: Some when it thrusts this tick.
fn jetpack_tick(host: &mut dyn mod_api::ClientHost, player: PlayerRef) -> Option<()> {
    let k = KEYS.get()?;
    let ascending = host.mapping("key.jump").ok().flatten().is_some_and(|m| m.down);
    {
        let mut sent = SENT_ASCEND.lock().unwrap();
        if *sent != Some(ascending) {
            if let Some(token) = ASCEND.get() {
                let _ = token.send(host, &Ascend { down: ascending });
            }
            *sent = Some(ascending);
        }
    }
    let living = host.living(player.entity())?;
    let chest = living.equipment(&*host, EquipmentSlot::Chest)?;
    let (worn_mode, mult) = jetpack_of(k, &chest)?;
    if held(&chest, HYDROGEN) == 0 {
        return None;
    }
    let flight = Flight {
        ascending,
        descending: host.mapping("key.sneak").ok().flatten().is_some_and(|m| m.down),
        grounded: host.local_is_on_ground() || host.local_is_flying(),
        fall_flying: host.local_is_fall_flying(),
        spectator: player.is_spectator(&*host).unwrap_or(false),
        rotation: host.local_rotation().unwrap_or([0.0, 0.0]),
    };
    let mode = active_mode(worn_mode, &flight);
    if mode == Jetpack::Disabled {
        return None;
    }
    let motion = player.entity().velocity(&*host)?;
    let (next, _) = jetpack_motion(mode, THRUST_PER_MB * mult, motion, &flight);
    host.set_local_player_velocity(next);
    Some(())
}

/// Server: a worn jetpack burns fuel, a scuba tank gives air, and free runners are noted for
/// the falls of this tick and pay for the last ones.
fn server_player_tick(host: &mut dyn ServerHost, player: PlayerRef) -> Option<()> {
    let k = KEYS.get()?;
    let living = host.living(player.entity())?;
    let id = player.entity().id();

    // Free runners: pay for absorbed falls, then note what they can absorb next.
    let feet = living.equipment(&*host, EquipmentSlot::Feet);
    let bill = FALL_BILLS.lock().unwrap().remove(&id).unwrap_or(0);
    let mut guard = None;
    let suit = feet.as_ref().is_some_and(|s| s.item().id(&*host) == "mekanism:mekasuit_boots");
    if let Some(mut boots) = feet.filter(|s| suit || is_free_runners(k, s)) {
        let mut stored = energy_items::stored(&boots).unwrap_or(0);
        if bill > 0 && stored > 0 {
            let (_, paid) = energy_items::discharge(&boots, stored, bill);
            boots = paid;
            stored = energy_items::stored(&boots).unwrap_or(0);
            let _ = living.set_equipment(host, EquipmentSlot::Feet, Some(boots.clone()));
        }
        if stored > 0 && (suit || free_runner_mode(&boots).prevents_fall_damage()) {
            guard = Some((stored, suit));
        }
    }
    {
        let mut guards = FALL_GUARDS.lock().unwrap();
        match guard {
            Some(j) => guards.insert(id, j),
            None => guards.remove(&id),
        };
    }

    let chest = living.equipment(&*host, EquipmentSlot::Chest);
    // The gas mask guard: a scuba mask over a scuba tank that is on and holds oxygen.
    let masked = chest.as_ref().is_some_and(|c| c.item() == k.scuba_tank && scuba_on(c) && held(c, OXYGEN) > 0)
        && living.equipment(&*host, EquipmentSlot::Head).is_some_and(|m| m.item() == k.scuba_mask);
    {
        let mut guarded = MASKED.lock().unwrap();
        if masked {
            guarded.insert(id as i32);
        } else {
            guarded.remove(&(id as i32));
        }
    }
    if !chest.as_ref().is_some_and(|c| jetpack_of(k, c).is_some()) {
        sync_flying(host, player, false);
    }
    let chest = chest?;
    if let Some((worn_mode, mult)) = jetpack_of(k, &chest) {
        let fuel = held(&chest, HYDROGEN);
        if fuel == 0 {
            sync_flying(host, player, false);
            return None;
        }
        let entity = player.entity();
        let flight = Flight {
            ascending: ASCENDING.lock().unwrap().contains(&player.uuid()),
            descending: entity.is_shift_key_down(&*host).unwrap_or(false),
            grounded: entity.on_ground(&*host).unwrap_or(true)
                || living.is_sleeping(&*host).unwrap_or(false)
                || player.abilities(&*host).is_some_and(|a| a.flying),
            fall_flying: living.is_gliding(&*host).unwrap_or(false),
            spectator: player.is_spectator(&*host).unwrap_or(false),
            rotation: entity.rotation(&*host).unwrap_or([0.0, 0.0]),
        };
        let mode = active_mode(worn_mode, &flight);
        sync_flying(host, player, mode != Jetpack::Disabled);
        if mode == Jetpack::Disabled {
            return None;
        }
        let (_, forgets_fall) = jetpack_motion(mode, THRUST_PER_MB * mult, [0.0; 3], &flight);
        // `useJetpackFuel`: a whole mB per started unit of thrust multiplier.
        let burn = (mult.ceil() as u64).max(1).min(fuel);
        let _ = living.set_equipment(host, EquipmentSlot::Chest, Some(with_chemical(&chest, HYDROGEN, fuel - burn)));
        crate::vibrations::jetpack(host, player);
        if forgets_fall {
            entity.reset_fall_distance(host);
        }
    } else if chest.item() == k.scuba_tank && scuba_on(&chest) {
        let mask = living.equipment(&*host, EquipmentSlot::Head);
        let oxygen = held(&chest, OXYGEN);
        if oxygen == 0 || !mask.is_some_and(|m| m.item() == k.scuba_mask) {
            return None;
        }
        let entity = player.entity();
        let air = entity.air_supply(&*host)?;
        let max = entity.max_air_supply(&*host)?;
        let needed = (max - air).max(0) as u64;
        let taken = needed.max(1).min(oxygen);
        let _ = living.set_equipment(host, EquipmentSlot::Chest, Some(with_chemical(&chest, OXYGEN, oxygen - taken)));
        if needed > 0 {
            entity.set_air_supply(host, air + taken as i32);
        }
        // With full air, every effect runs out ten times as fast (`speedUpEffectSafely` nine
        // more times a tick).
        if entity.air_supply(&*host) == Some(max) {
            for e in living.effects(&*host).unwrap_or_default() {
                if e.duration <= 0 {
                    continue;
                }
                crate::mekasuit::speed_up(host, living, &e);
            }
        }
    }
    Some(())
}

/// Entities whose scuba mask stops preventable magic this tick.
static MASKED: Mutex<std::collections::BTreeSet<i32>> = Mutex::new(std::collections::BTreeSet::new());

/// `onEntityAttacked`'s gas mask check: damage in `#mekanism:is_preventable_magic` doesn't reach
/// a wearer of a scuba mask over a working scuba tank.
pub fn masked(entity: i32) -> bool {
    MASKED.lock().unwrap().contains(&entity)
}

pub fn player_tick_pre(host: HostSide<'_>, player: PlayerRef) {
    if let HostSide::Client(host) = host {
        client_player_tick(host, player);
    }
}

pub fn player_tick_post(host: HostSide<'_>, player: PlayerRef) {
    if let HostSide::Server(host) = host {
        server_player_tick(host, player);
    }
}

/// Free runners take the fall (`livingFall`), billed to them on the wearer's next tick.
pub fn living_fall(context: &dyn LoopContext, event: &mut LivingFallEvent<'_>) -> mod_api::Flow {
    if !matches!(context.side(), LoopSide::Server) {
        return mod_api::Flow::Continue;
    }
    let Some((stored, suit)) = FALL_GUARDS.lock().unwrap().get(&event.entity).copied() else { return mod_api::Flow::Continue };
    let Some((taken, left)) = absorb_fall(event.distance, f64::from(event.multiplier), stored, suit) else { return mod_api::Flow::Continue };
    *FALL_BILLS.lock().unwrap().entry(event.entity).or_insert(0) += taken;
    if let Some((j, _)) = FALL_GUARDS.lock().unwrap().get_mut(&event.entity) {
        *j -= taken;
    }
    if left <= 0.0 {
        return mod_api::Flow::Cancel;
    }
    event.distance = left;
    mod_api::Flow::Continue
}

pub fn register(r: &mut dyn Registrar) {
    let keys = Keys {
        free_runners: r.item_key("mekanism:free_runners"),
        free_runners_armored: r.item_key("mekanism:free_runners_armored"),
        jetpack: r.item_key("mekanism:jetpack"),
        jetpack_armored: r.item_key("mekanism:jetpack_armored"),
        scuba_tank: r.item_key("mekanism:scuba_tank"),
        scuba_mask: r.item_key("mekanism:scuba_mask"),
    };
    let jetpack = crate::config::gear::JETPACK_CAPACITY.get() as u64;
    let scuba = crate::config::gear::SCUBA_TANK_CAPACITY.get() as u64;
    crate::chem_items::add(r, "mekanism:jetpack", Some(HYDROGEN), jetpack, &crate::config::gear::JETPACK_FILL_RATE);
    crate::chem_items::add(r, "mekanism:jetpack_armored", Some(HYDROGEN), jetpack, &crate::config::gear::JETPACK_FILL_RATE);
    crate::chem_items::add(r, "mekanism:scuba_tank", Some(OXYGEN), scuba, &crate::config::gear::SCUBA_FILL_RATE);
    crate::chem_items::add(r, "mekanism:mekasuit_bodyarmor", Some(HYDROGEN), 0, &crate::config::gear::MEKASUIT_JETPACK_TRANSFER_RATE);
    let _ = KEYS.set(keys);
    let _ = FLAMETHROWER.set(r.item_key(crate::weapons::FLAMETHROWER));
    let _ = PARTICLES.set([r.particle_key("mekanism:jetpack_flame"), r.particle_key("mekanism:jetpack_smoke"), r.particle_key("mekanism:scuba_bubble")]);
    for (key, code) in [(HEAD_KEY, "key.keyboard.v"), (CHEST_KEY, "key.keyboard.g"), (LEGS_KEY, "key.keyboard.j"), (FEET_KEY, "key.keyboard.b")] {
        r.register_key_mapping(
            mod_api::KeyRegistration::new(key, code)
                .label(&format!("key.mekanism.{key}"))
                .category("key.category.mekanism.main")
                .context(mod_api::KeyConflictContext::InGame),
        );
    }
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<ArmorMode>(PayloadId("mekanism:armor_mode_change".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        let slot = [EquipmentSlot::Head, EquipmentSlot::Chest, EquipmentSlot::Legs, EquipmentSlot::Feet][usize::from(value.slot.min(3))];
        if !crate::mekasuit::change_mode(host, player, slot, value.back) && matches!(value.slot, 1 | 3) {
            change_mode(host, player, value.slot == 3, value.back);
        }
        Ok(())
    });
    let _ = MODE_SWITCH.set(token);
    let token = r.payload_handlers().registrar("1").play_to_server_typed::<Ascend>(PayloadId("mekanism:ascend".into()), |value, cx| {
        let player = cx.player().map_err(|e| format!("{e:?}"))?;
        let mut set = ASCENDING.lock().unwrap();
        if value.down {
            set.insert(player.uuid());
        } else {
            set.remove(&player.uuid());
        }
        Ok(())
    });
    let _ = ASCEND.set(token);
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<PlayerData>(PayloadId("mekanism:player_data".into()), |value, _| {
        note(&mut CLIENT_FLYING.lock().unwrap(), value.entity as u32, (value.jetpack, value.gravity));
        Ok(())
    });
    let _ = PLAYER_DATA.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhaust_sets_off_as_vanillas_constructors_do() {
        // The extremes of `Particle`'s draws: at most 0.3 * 0.4... of speed, 0.1 of it upwards.
        let d = drift([1.0, 0.5, 0.5, 2.0]);
        assert!((d[0] - 0.18).abs() < 1e-9 && (d[1] - 0.1).abs() < 1e-9 && d[2].abs() < 1e-9, "{d:?}");
        for _ in 0..200 {
            let (at, v) = flame_start([0.0; 3], [1.0, 0.0, 0.0]);
            assert!(at.iter().all(|c| c.abs() <= 0.05) && (v[0] - 1.0).abs() <= 0.0018 + 1e-9);
            assert!((smoke_start([0.0; 3])[1] - 0.01).abs() <= 0.018 + 1e-9);
            assert!((bubble_start([1.0, 0.0, 0.0])[0] - 0.2).abs() <= 0.02 + 1e-9);
        }
    }

    #[test]
    fn mekanisms_particles_are_declared_with_their_sprites() {
        for (name, declared, sprites) in [
            ("jetpack_flame", include_str!("../assets/mekanism/polytone/custom_particles/jetpack_flame.json"), include_str!("../assets/mekanism/particles/jetpack_flame.json")),
            ("jetpack_smoke", include_str!("../assets/mekanism/polytone/custom_particles/jetpack_smoke.json"), include_str!("../assets/mekanism/particles/jetpack_smoke.json")),
            ("scuba_bubble", include_str!("../assets/mekanism/polytone/custom_particles/scuba_bubble.json"), include_str!("../assets/mekanism/particles/scuba_bubble.json")),
        ] {
            let def: mod_api::serde_json::Value = mod_api::serde_json::from_str(declared).unwrap();
            assert_eq!(def["initializer"]["size"], "0", "{name} isn't drawn before its first tick");
            // `withBlock(coords, 190..210)` shifts by 4, past the light map's end at any gamma: 15.
            assert_eq!(def.get("light_level").and_then(|l| l.as_i64()), (name != "scuba_bubble").then_some(15), "{name}");
            let set: mod_api::serde_json::Value = mod_api::serde_json::from_str(sprites).unwrap();
            assert!(!set["textures"].as_array().unwrap().is_empty(), "{name}");
        }
    }

    #[test]
    fn jetpack_exhaust_trails_a_lying_player() {
        // Swimming level, facing south (+z): the eyes are ahead, the nozzles behind them.
        let [base, left, ..] = jetpack_nozzles_lying(0.4, -90.0, None, true, 0.0, 0.0);
        assert!((base[1] - 0.5).abs() < 1e-9 && (base[2].abs() - 0.4).abs() < 1e-9, "{base:?}");
        assert!(left[2] * base[2] < 0.0, "{left:?}");
        // Gliding straight down in third person: upside down from the standing eyes.
        let [base, ..] = jetpack_nozzles_lying(0.4, -180.0, Some(true), false, 0.0, 0.0);
        assert!((base[1] - (0.5 - 1.62)).abs() < 1e-9, "{base:?}");
        // Upright, it is the standing exhaust.
        assert_eq!(jetpack_nozzles_lying(1.62, 0.0, None, false, 30.0, 0.1), jetpack_nozzles(1.62, false, 30.0, 0.1));
    }

    #[test]
    fn the_jetpack_leans_in_and_out() {
        let mut lean = Lean::default();
        assert_eq!(lean.angle(30.0, true), 0.0);
        for _ in 0..5 {
            lean.tick(Some("swimming"));
        }
        assert!((lean.angle(30.0, true) + 0.45 * 120.0).abs() < 1e-4, "{lean:?}");
        assert!((lean.angle(30.0, false) + 0.45 * 90.0).abs() < 1e-4, "on land it doesn't follow the pitch");
        for _ in 0..20 {
            lean.tick(Some("swimming"));
        }
        assert_eq!(lean.swim, 1.0);
        lean.tick(None);
        assert!((lean.swim - 0.91).abs() < 1e-6);
        let mut lean = Lean::default();
        for _ in 0..5 {
            lean.tick(Some("fall_flying"));
        }
        assert!((lean.angle(0.0, false) + 22.5).abs() < 1e-9);
        for _ in 0..20 {
            lean.tick(Some("fall_flying"));
        }
        assert!((lean.angle(0.0, false) + 90.0).abs() < 1e-9);
        lean.tick(Some("standing"));
        assert_eq!(lean, Lean::default());
    }

    #[test]
    fn jetpack_exhaust_sits_behind_the_back() {
        let [base, left, right, centre] = jetpack_nozzles(1.62, false, 0.0, 0.0);
        assert_eq!(base, [0.0, 1.62, 0.0]);
        assert_eq!(left, [-0.43, -0.55, -0.54]);
        assert_eq!(right, [0.43, -0.55, -0.54]);
        assert_eq!(centre, [0.0, -0.86, -0.2]);
        // Facing west (yaw 90), the back is to the east.
        let [_, left, ..] = jetpack_nozzles(1.62, false, 90.0, 0.0);
        assert!((left[0] - 0.54).abs() < 1e-9 && (left[2] + 0.43).abs() < 1e-9);
    }

    #[test]
    fn free_runners_absorb_a_fall_at_a_joule_a_half_heart() {
        // Three blocks are safe.
        assert_eq!(absorb_fall(3.0, 1.0, 430, false), None);
        // Ten blocks: 7 damage, 7 J, all absorbed.
        assert_eq!(absorb_fall(10.0, 1.0, 430, false), Some((7, 0.0)));
        assert_eq!(absorb_fall(10.0, 1.0, 430, true), Some((7, 0.0)));
        // With 3 J only 3/7 is absorbed: 4 damage left, as a 7-block fall.
        let (taken, left) = absorb_fall(10.0, 1.0, 3, false).unwrap();
        assert_eq!(taken, 3);
        assert!((left - 7.0).abs() < 1e-9, "{left}");
        // Empty runners do nothing.
        assert_eq!(absorb_fall(10.0, 1.0, 0, false), None);
    }

    #[test]
    fn the_jetpack_runs_when_jump_is_held_and_hover_keeps_it_up() {
        let mut f = Flight { grounded: true, ..Flight::default() };
        assert_eq!(active_mode(Jetpack::Normal, &f), Jetpack::Disabled);
        f.ascending = true;
        assert_eq!(active_mode(Jetpack::Normal, &f), Jetpack::Normal);
        assert_eq!(active_mode(Jetpack::Disabled, &f), Jetpack::Disabled);
        let airborne = Flight { grounded: false, ..Flight::default() };
        assert_eq!(active_mode(Jetpack::Hover, &airborne), Jetpack::Hover);
        assert_eq!(active_mode(Jetpack::Hover, &Flight { grounded: true, ..Flight::default() }), Jetpack::Disabled);
        assert_eq!(active_mode(Jetpack::Normal, &Flight { ascending: true, spectator: true, ..Flight::default() }), Jetpack::Disabled);
    }

    #[test]
    fn normal_thrust_lifts_and_hover_holds_height() {
        let f = Flight { ascending: true, ..Flight::default() };
        let (m, forgets) = jetpack_motion(Jetpack::Normal, THRUST_PER_MB, [0.0, 0.0, 0.0], &f);
        assert!((m[1] - 0.15).abs() < 1e-12 && forgets);
        // Rising fast, the thrust fades (exp(-y)).
        let (m, _) = jetpack_motion(Jetpack::Normal, THRUST_PER_MB, [0.0, 1.0, 0.0], &f);
        assert!((m[1] - (1.0 + 0.15 * (-1.0f64).exp())).abs() < 1e-12);
        // Hovering with no key held, a fall slows to a stop.
        let still = Flight { grounded: false, ..Flight::default() };
        let (m, _) = jetpack_motion(Jetpack::Hover, THRUST_PER_MB, [0.0, -0.1, 0.0], &still);
        assert_eq!(m[1], 0.0);
        let (m, _) = jetpack_motion(Jetpack::Hover, THRUST_PER_MB, [0.0, 0.0, 0.0], &f);
        assert!((m[1] - 0.15).abs() < 1e-12);
        let (m, _) = jetpack_motion(Jetpack::Hover, THRUST_PER_MB, [0.0, 0.25, 0.0], &f);
        assert!((m[1] - 0.3).abs() < 1e-12, "capped at twice the thrust");
        // Vector looking straight ahead pushes up.
        let (m, _) = jetpack_motion(Jetpack::Vector, THRUST_PER_MB, [0.0; 3], &f);
        assert!((m[1] - 0.15).abs() < 1e-9 && m[0].abs() < 1e-9 && m[2].abs() < 1e-9, "{m:?}");
        // Gliding, the fall isn't forgotten.
        let glide = Flight { ascending: true, fall_flying: true, ..Flight::default() };
        assert!(!jetpack_motion(Jetpack::Normal, THRUST_PER_MB, [0.0; 3], &glide).1);
    }

    #[test]
    fn modes_step_and_wrap() {
        assert_eq!(Jetpack::Normal.adjust(1), Jetpack::Hover);
        assert_eq!(Jetpack::Normal.adjust(-1), Jetpack::Disabled);
        assert_eq!(FreeRunner::Disabled.adjust(1), FreeRunner::Normal);
        assert_eq!(Jetpack::parse("vector"), Jetpack::Vector);
        assert_eq!(FreeRunner::parse("bogus"), FreeRunner::Normal);
    }

    #[test]
    fn chemical_lists_round_trip() {
        let list = chemical_list(HYDROGEN, 1_234);
        assert_eq!(chemical_in(&list, HYDROGEN), 1_234);
        assert_eq!(chemical_in(&list, OXYGEN), 0);
        assert_eq!(chemical_list(OXYGEN, 0), Tag::List(Vec::new()));
    }

    /// The converter's regular-mode modifiers (in the item data) are what a mode change back to
    /// regular writes.
    #[test]
    fn the_data_modifiers_are_regular_modes() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/horizon/item");
        for (name, armored) in [("free_runners", false), ("free_runners_armored", true)] {
            let text = std::fs::read_to_string(root.join(format!("{name}.json"))).unwrap();
            let json: mod_api::serde_json::Value = mod_api::serde_json::from_str(&text).unwrap();
            let data = json["components"]["minecraft:attribute_modifiers"].as_array().unwrap();
            let ours = free_runner_modifiers(FreeRunner::Normal, armored);
            assert_eq!(data.len(), ours.len(), "{name}");
            for (d, o) in data.iter().zip(&ours) {
                let Tag::Compound(o) = o else { panic!() };
                assert_eq!(Some(&Tag::String(d["id"].as_str().unwrap().into())), o.get(&"id".into()), "{name}");
                assert_eq!(Some(&Tag::Double(d["amount"].as_f64().unwrap().to_bits())), o.get(&"amount".into()), "{name}");
            }
        }
        assert!(free_runner_modifiers(FreeRunner::Disabled, false).is_empty());
        assert_eq!(free_runner_modifiers(FreeRunner::Safety, true).len(), 2);
    }
}
