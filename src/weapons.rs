//! The electric bow (`ItemElectricBow`) and the flamethrower (`ItemFlamethrower`, `EntityFlame`).
//!
//! The electric bow is a bow (its template is `minecraft:bow`) that needs 1 J a shot (5 J in
//! fire mode): without it, it doesn't draw. The mode key toggles fire mode, which is the bow's
//! Flame enchantment.
//!
//! The flamethrower holds 24,000 mB of hydrogen (filled by a click on a block giving it, as the
//! jetpack) and burns 1 mB a tick while used. Mekanism shoots flame entities flying 0.5 blocks a
//! tick for 4 seconds; Horizon can't declare that entity, so each tick's flame strikes at once
//! along the player's aim (up to 10 blocks), with flame particles along the way. What it hits
//! depends on the mode (mode key): Combat burns entities (10 damage, 5 s on fire); Heat also
//! smelts the block it hits and dropped items; Inferno also sets fire where it hits.

use crate::energy_items;
use mod_api::{
    BlockFace, ClipBlock, ClipFluid, Compound, Hand, Host, HostSide, Identifier, InteractionResult, ItemStack, PlayerRef, RecipeInput, Registrar, ServerHost,
    Tag, UseAnimation,
};

pub const BOW: &str = "mekanism:electric_bow";
pub const FLAMETHROWER: &str = "mekanism:flamethrower";
/// `gear.electricBow.maxEnergy`.
/// `gear.electricBow.energyUsage`, `energyUsageFlame`.
pub fn bow_usage(fire: bool) -> i64 {
    use crate::config::gear::{ELECTRIC_BOW_ENERGY_USAGE, ELECTRIC_BOW_ENERGY_USAGE_FIRE};
    if fire { ELECTRIC_BOW_ENERGY_USAGE_FIRE.get() } else { ELECTRIC_BOW_ENERGY_USAGE.get() }
}
pub const BOW_MODE: &str = "mekanism:electric_bow_mode";
pub const FLAMETHROWER_MODE: &str = "mekanism:flamethrower_mode";
/// `gear.flamethrower.capacity`.
pub fn flamethrower_capacity() -> u64 {
    crate::config::gear::FLAMETHROWER_CAPACITY.get() as u64
}
/// How far a tick's flame reaches (a flame entity's 4 s at 0.5 blocks a tick would be 40).
const REACH: f64 = 10.0;
/// `EntityFlame.DAMAGE`.
const FLAME_DAMAGE: f32 = 10.0;
const USE_FOREVER: i32 = 72_000;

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
        Tag::Byte(i8::from(value))
    }
}

struct Name(&'static str);
impl mod_api::Component for Name {
    type Value = String;
    fn id(&self) -> &str {
        self.0
    }
    fn decode(&self, value: &Tag) -> Option<String> {
        match value {
            Tag::String(s) => Some(s.to_string_lossy()),
            _ => None,
        }
    }
    fn encode(&self, value: String) -> Tag {
        Tag::String(value.as_str().into())
    }
}

/// `FlamethrowerMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Combat,
    Heat,
    Inferno,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Combat, Mode::Heat, Mode::Inferno];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Combat => "combat",
            Mode::Heat => "heat",
            Mode::Inferno => "inferno",
        }
    }

    fn parse(s: &str) -> Self {
        Mode::ALL.into_iter().find(|m| m.name() == s).unwrap_or(Mode::Combat)
    }

    pub fn adjust(self, by: i32) -> Self {
        let i = Mode::ALL.iter().position(|m| *m == self).unwrap_or(0) as i32;
        Mode::ALL[(i + by).rem_euclid(3) as usize]
    }

    fn color(self) -> &'static str {
        match self {
            Mode::Combat => "yellow",
            Mode::Heat => "gold",
            Mode::Inferno => "dark_red",
        }
    }
}

fn fire_mode(stack: &ItemStack) -> bool {
    stack.get(&Flag(BOW_MODE)).unwrap_or(false)
}

fn flame_mode(stack: &ItemStack) -> Mode {
    stack.get(&Name(FLAMETHROWER_MODE)).map_or(Mode::Combat, |s| Mode::parse(&s))
}

/// The direction a yaw and pitch (degrees) look (`Entity.calculateViewVector`).
pub fn look(rotation: [f32; 2]) -> [f64; 3] {
    let (yaw, pitch) = (f64::from(rotation[0]).to_radians(), f64::from(rotation[1]).to_radians());
    [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()]
}

fn creative(host: &dyn Host, player: PlayerRef) -> bool {
    player.is_creative(host) == Some(true)
}

fn hand_item(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> Option<ItemStack> {
    host.living(player.entity())?.hand_item(&*host, hand)
}

fn set_hand(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand, stack: ItemStack) {
    if let Some(living) = host.living(player.entity()) {
        let _ = living.set_hand_item(host, hand, Some(stack));
    }
}

struct Bow;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Bow {
    /// No draw without the energy for a shot (`releaseUsing` fails then).
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        let need = bow_usage(fire_mode(event.stack));
        if creative(&*host, player) || energy_items::stored(event.stack).unwrap_or(0) >= need {
            return None;
        }
        Some(InteractionResult::Fail)
    }

    /// After vanilla's shot: its energy.
    fn release_using(&self, host: HostSide<'_>, event: &mut mod_api::ReleaseUsingEvent<'_>) {
        let HostSide::Server(host) = host else { return };
        if !event.used {
            return;
        }
        let Some(id) = event.entity else { return };
        let Some(player) = host.entity(id as u32).and_then(|e| e.uuid(host)).and_then(|u| host.player(u)) else { return };
        if creative(&*host, player) {
            return;
        }
        let need = bow_usage(fire_mode(event.stack));
        let hand = if hand_item(host, player, Hand::Main).is_some_and(|s| s.item() == event.stack.item()) { Hand::Main } else { Hand::Off };
        if let Some(held) = hand_item(host, player, hand) {
            let stored = energy_items::stored(&held).unwrap_or(0);
            set_hand(host, player, hand, energy_items::with_stored(&held, (stored - need).max(0)));
        }
    }
}

/// Fire mode as the bow's Flame enchantment (`getAllEnchantments` adds Flame in fire mode;
/// Flame can't be put on otherwise, `supportsEnchantment`).
fn set_flame(stack: &mut ItemStack, on: bool) -> bool {
    let mut levels = match stack.get(&RawTag(ENCHANTMENTS)) {
        Some(Tag::Compound(c)) => c,
        _ => Compound::new(),
    };
    if on {
        levels.insert("minecraft:flame".into(), Tag::Int(1));
    } else {
        levels.remove(&"minecraft:flame".into());
    }
    stack.set(&RawTag(ENCHANTMENTS), Tag::Compound(levels)).is_ok()
}

const ENCHANTMENTS: &str = "minecraft:enchantments";

struct RawTag(&'static str);
impl mod_api::Component for RawTag {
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

/// The mode key with the bow or the flamethrower in the main hand (`changeMode`). True when it
/// was there.
pub fn change_mode(host: &mut dyn ServerHost, player: PlayerRef, back: bool) -> bool {
    let Some(mut stack) = hand_item(host, player, Hand::Main) else { return false };
    let id = stack.item().id(&*host);
    let json = if id == BOW {
        let on = !fire_mode(&stack);
        if stack.set(&Flag(BOW_MODE), on).is_err() || !set_flame(&mut stack, on) {
            return true;
        }
        let state = if on { "on" } else { "off" };
        format!(
            "{{\"translate\":\"tooltip.mekanism.fire_mode\",\"color\":\"light_purple\",\"with\":[{{\"translate\":\"boolean.mekanism.{state}\",\"color\":\"{}\"}}]}}",
            if on { "green" } else { "red" }
        )
    } else if id == FLAMETHROWER {
        let next = flame_mode(&stack).adjust(if back { -1 } else { 1 });
        if stack.set(&Name(FLAMETHROWER_MODE), next.name().to_owned()).is_err() {
            return true;
        }
        format!(
            "{{\"translate\":\"flamethrower.mekanism.mode_change\",\"color\":\"gray\",\"with\":[{{\"translate\":\"flamethrower.mekanism.{}\",\"color\":\"{}\"}}]}}",
            next.name(),
            next.color()
        )
    } else {
        return false;
    };
    set_hand(host, player, Hand::Main, stack);
    crate::configurator::actionbar(host, player, &json);
    true
}

struct Flamethrower;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Flamethrower {
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        if crate::gear::hydrogen(event.stack) == 0 {
            return Some(InteractionResult::Pass);
        }
        let player = host.player(event.player)?;
        let living = host.living(player.entity())?;
        living.start_using_item(host, event.hand);
        Some(InteractionResult::Consume)
    }

    fn use_duration(&self, _: &dyn Host, event: &mut mod_api::UseDurationEvent<'_>) {
        event.duration = USE_FOREVER;
    }

    fn use_animation_v2(&self, _: &dyn Host, event: &mut mod_api::UseAnimationV2Event<'_>) {
        *event.animation = UseAnimation::Bow;
    }

    fn on_use_tick(&self, host: HostSide<'_>, event: &mut mod_api::OnUseTickEvent<'_>) {
        let HostSide::Server(host) = host else { return };
        let Some(id) = event.entity else { return };
        let Some(player) = host.entity(id as u32).and_then(|e| e.uuid(host)).and_then(|u| host.player(u)) else { return };
        let have = crate::gear::hydrogen(event.stack);
        let living = host.living(player.entity());
        if have == 0 {
            if let Some(l) = living {
                l.release_using_item(host);
            }
            return;
        }
        flame(host, player, flame_mode(event.stack));
        if !creative(&*host, player) {
            let hand = if hand_item(host, player, Hand::Main).is_some_and(|s| s.item() == event.stack.item()) { Hand::Main } else { Hand::Off };
            if let Some(held) = hand_item(host, player, hand) {
                set_hand(host, player, hand, crate::gear::with_hydrogen(&held, crate::gear::hydrogen(&held).saturating_sub(1)));
            }
        }
    }
}

/// One tick's flame from `player` (`EntityFlame`, struck at once).
fn flame(host: &mut dyn ServerHost, player: PlayerRef, mode: Mode) {
    let (Some(eye), Some(rotation), Some(level)) = (player.entity().eye_position(&*host), player.entity().rotation(&*host), player.level(&*host)) else { return };
    let dir = look(rotation);
    let from = [eye[0], eye[1] - 0.1, eye[2]];
    let to = std::array::from_fn(|i| from[i] + dir[i] * REACH);
    let hit = level.clip(&*host, from, to, ClipBlock::Collider, ClipFluid::Any).filter(|h| !h.miss);
    let end = hit.as_ref().map_or(to, |h| h.location);
    let dim = host.dimension().to_owned();
    let _ = host.commands().run_command(&format!(
        "execute in {dim} run particle minecraft:flame {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} 0.02 6 force",
        (from[0] + end[0]) / 2.0,
        (from[1] + end[1]) / 2.0,
        (from[2] + end[2]) / 2.0,
        (end[0] - from[0]).abs() / 4.0,
        (end[1] - from[1]).abs() / 4.0,
        (end[2] - from[2]).abs() / 4.0
    ));
    // The first entity along the way (`ProjectileUtil.getEntityHitResult`, inflated by 1).
    let min = std::array::from_fn(|i| from[i].min(end[i]) - 1.0);
    let max = std::array::from_fn(|i| from[i].max(end[i]) + 1.0);
    let me = player.entity();
    let mut first: Option<(f64, mod_api::EntityRef)> = None;
    for e in level.entities_in(&*host, min, max).unwrap_or_default() {
        if e == me {
            continue;
        }
        let Some(p) = e.position(&*host) else { continue };
        let centre = [p[0], p[1] + 0.5, p[2]];
        let t = (0..3).map(|i| (centre[i] - from[i]) * dir[i]).sum::<f64>();
        let reach = (0..3).map(|i| (end[i] - from[i]).powi(2)).sum::<f64>().sqrt();
        if t < 0.0 || t > reach + 0.5 {
            continue;
        }
        let off = (0..3).map(|i| (from[i] + dir[i] * t - centre[i]).powi(2)).sum::<f64>().sqrt();
        if off <= 1.2 && first.is_none_or(|(d, _)| t < d) {
            first = Some((t, e));
        }
    }
    if let Some((_, target)) = first {
        let is_item = target.kind(&*host).is_some_and(|k| k.id(&*host) == "minecraft:item");
        if is_item && mode == Mode::Heat {
            smelt_item(host, level, target);
        } else if !is_item || FLAMETHROWER_DESTROYS_ITEMS {
            burn(host, me, target);
        }
        return;
    }
    let Some(hit) = hit else { return };
    let pos = hit.block;
    let fluid = level.fluid_state(&*host, pos).is_some_and(|f| !f.is_empty());
    if fluid {
        let _ = host.commands().run_command(&format!("execute in {dim} run playsound minecraft:block.fire.extinguish block @a {} {} {} 1 1", pos[0], pos[1], pos[2]));
        return;
    }
    // `aestheticWorldDamage`: off, the flame changes no block.
    if !crate::settings::server_bool(&*host, crate::settings::WORLD_DAMAGE, true) {
        return;
    }
    match mode {
        Mode::Heat => smelt_block(host, level, pos, player),
        Mode::Inferno => {
            let n = face_normal(hit.face);
            let side = [pos[0] + n[0], pos[1] + n[1], pos[2] + n[2]];
            if level.block(&*host, side).is_some_and(|b| b.id(&*host).ends_with(":air")) {
                let _ = host.commands().run_command(&format!("execute in {dim} run setblock {} {} {} minecraft:fire keep", side[0], side[1], side[2]));
            }
        }
        Mode::Combat => {}
    }
}

/// `gear.flamethrower.destroyItems`.
const FLAMETHROWER_DESTROYS_ITEMS: bool = true;

fn face_normal(face: BlockFace) -> [i32; 3] {
    match face {
        BlockFace::Down => [0, -1, 0],
        BlockFace::Up => [0, 1, 0],
        BlockFace::North => [0, 0, -1],
        BlockFace::South => [0, 0, 1],
        BlockFace::West => [-1, 0, 0],
        _ => [1, 0, 0],
    }
}

/// `EntityFlame.burn`: 10 flamethrower damage, then 5 s on fire.
fn burn(host: &mut dyn ServerHost, by: mod_api::EntityRef, target: mod_api::EntityRef) {
    if target.fire_immune(&*host) == Some(true) {
        return;
    }
    if target.hurt(host, "mekanism:flamethrower", FLAME_DAMAGE, Some(by), Some(by)) == Some(true) {
        target.set_remaining_fire_ticks(host, 100);
    }
}

fn smelted(host: &dyn Host, level: mod_api::LevelRef, stack: &ItemStack) -> Option<ItemStack> {
    let id = Identifier::parse("minecraft:smelting").ok()?;
    level.recipe_for(host, &id, &RecipeInput::Single(stack.clone())).ok()?.map(|m| m.output)
}

/// `EntityFlame.smeltItem`: a dropped stack becomes what it smelts into, all of it.
fn smelt_item(host: &mut dyn ServerHost, level: mod_api::LevelRef, item: mod_api::EntityRef) {
    let Some(entity) = host.item_entity(item) else { return };
    let Some(stack) = entity.stack(&*host) else { return };
    let Some(out) = smelted(&*host, level, &stack) else { return };
    let n = out.count() * stack.count();
    let _ = entity.set_stack(host, crate::machine::Stack::with_count(&out, n));
}

/// `EntityFlame.smeltBlock`: a block whose item smelts into a block becomes it; into an item,
/// it breaks into that item.
fn smelt_block(host: &mut dyn ServerHost, level: mod_api::LevelRef, pos: [i32; 3], player: PlayerRef) {
    let Some(block) = level.block(&*host, pos) else { return };
    let id = block.id(&*host).to_string();
    let Some(item) = Identifier::parse(&id).ok().and_then(|i| host.item_key(&i)) else { return };
    let Some(stack) = ItemStack::new(item, 1) else { return };
    let Some(out) = smelted(&*host, level, &stack) else { return };
    if player.may_build(&*host) == Some(false) {
        return;
    }
    let out_id = out.item().id(&*host).to_string();
    let dim = host.dimension().to_owned();
    let is_block = host.block_key(&out_id).is_some();
    if is_block {
        let _ = host.commands().run_command(&format!("execute in {dim} run setblock {} {} {} {out_id}", pos[0], pos[1], pos[2]));
    } else {
        let _ = host.commands().run_command(&format!("execute in {dim} run setblock {} {} {} minecraft:air", pos[0], pos[1], pos[2]));
        let _ = level.spawn_item(host, f64::from(pos[0]) + 0.5, f64::from(pos[1]) + 0.5, f64::from(pos[2]) + 0.5, out, 10);
    }
    let _ = host.commands().run_command(&format!("execute in {dim} run particle minecraft:smoke {} {} {} 0.3 0.3 0.3 0 10", f64::from(pos[0]) + 0.5, f64::from(pos[1]) + 0.5, f64::from(pos[2]) + 0.5));
}

pub fn register(r: &mut dyn Registrar) {
    let bow = r.item_key(BOW);
    r.item_part(bow, Bow);
    let flamethrower = r.item_key(FLAMETHROWER);
    r.item_part(flamethrower, Flamethrower);
    r.item_part(flamethrower, crate::gear::hydrogen_tank(flamethrower_capacity()));
    crate::chem_items::add(flamethrower, Some("mekanism:hydrogen"), flamethrower_capacity());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fire_mode_costs_five_times_a_shot() {
        assert_eq!((bow_usage(true), bow_usage(false)), (5, 1));
        assert_eq!(ENCHANTMENTS, "minecraft:enchantments");
    }

    #[test]
    fn looking_and_modes() {
        let ahead = look([0.0, 0.0]);
        assert!((ahead[2] - 1.0).abs() < 1e-9);
        let up = look([0.0, -90.0]);
        assert!((up[1] - 1.0).abs() < 1e-9);
        assert_eq!(Mode::Combat.adjust(1), Mode::Heat);
        assert_eq!(Mode::Combat.adjust(-1), Mode::Inferno);
        assert_eq!(Mode::parse("inferno"), Mode::Inferno);
    }
}
