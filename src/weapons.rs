//! The electric bow (`ItemElectricBow`) and the flamethrower (`ItemFlamethrower`, `EntityFlame`).
//!
//! The electric bow is a bow (its template is `minecraft:bow`) that needs 1 J a shot (5 J in
//! fire mode): without it, it doesn't draw. The mode key toggles fire mode, in which the bow
//! counts as enchanted with Flame ([`get_enchantment_level`]), without a glint.
//!
//! The flamethrower holds 24,000 mB of hydrogen (filled in a tank's item slot, as the
//! jetpack) and burns 1 mB a tick while used, shooting a flame each (`flame.rs`): Combat burns
//! entities, Heat also smelts blocks and dropped items, Inferno also sets fire where it hits.

use crate::energy_items;
use mod_api::{
    Compound, Hand, Host, HostSide, InteractionResult, ItemStack, PlayerRef, Registrar, ServerHost, Tag, UseAnimation,
};
use std::sync::OnceLock;

pub const BOW: &str = "mekanism:electric_bow";
static BOW_KEY: OnceLock<mod_api::ItemKey> = OnceLock::new();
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

    pub fn parse(s: &str) -> Self {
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

pub fn fire_mode(stack: &ItemStack) -> bool {
    stack.get(&Flag(BOW_MODE)).unwrap_or(false)
}

pub fn flame_mode(stack: &ItemStack) -> Mode {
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

    /// Bows of older worlds had fire mode's Flame stored on them.
    fn inventory_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::InventoryTickEvent<'_>) {
        let Some(clean) = without_flame(event.stack) else { return };
        let Some(player) = host.acting_player() else { return };
        if event.slot == OFF_HAND_SLOT {
            set_hand(host, player, Hand::Off, clean);
        } else if let Ok(slot @ 0..36) = u32::try_from(event.slot) {
            let _ = player.set_inventory_slot(host, slot, Some(clean));
        }
    }
}

/// The off hand's slot as `Inventory` saves it.
const OFF_HAND_SLOT: i32 = -106;
const FLAME: &str = "minecraft:flame";

/// Fire mode as the bow's Flame enchantment (`getAllEnchantments`).
pub fn get_enchantment_level(event: &mut mod_api::GetEnchantmentLevelEvent<'_>) {
    if BOW_KEY.get() != Some(&event.stack.item()) || !fire_mode(event.stack) {
        return;
    }
    let Ok(id) = mod_api::Identifier::parse(FLAME) else { return };
    if event.target.is_none_or(|t| *t == id) {
        event.enchantments.upgrade(id, 1);
    }
}

/// The levels without Flame, which can't be put on the bow (`supportsEnchantment`); none when
/// there is nothing to take off.
fn levels_without_flame(mut levels: Compound) -> Option<Compound> {
    levels.remove(&FLAME.into())?;
    Some(levels)
}

/// The stack without a stored Flame, its other enchantments kept; none when it has none.
fn without_flame(stack: &ItemStack) -> Option<ItemStack> {
    let Some(Tag::Compound(levels)) = stack.get(&RawTag(ENCHANTMENTS)) else { return None };
    let mut clean = stack.clone();
    clean.set(&RawTag(ENCHANTMENTS), Tag::Compound(levels_without_flame(levels)?)).ok()?;
    Some(clean)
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

/// The mode key with the bow or the flamethrower in a hand (`changeMode`). True when it
/// was there.
pub fn change_mode(host: &mut dyn ServerHost, player: PlayerRef, step: crate::status_overlay::Step) -> bool {
    let Some(mut stack) = hand_item(host, player, step.hand) else { return false };
    let id = stack.item().id(&*host);
    let json = if id == BOW {
        let on = !fire_mode(&stack);
        if stack.set(&Flag(BOW_MODE), on).is_err() {
            return true;
        }
        stack = without_flame(&stack).unwrap_or(stack);
        let state = if on { "on" } else { "off" };
        format!(
            "{{\"translate\":\"tooltip.mekanism.fire_mode\",\"color\":\"light_purple\",\"with\":[{{\"translate\":\"boolean.mekanism.{state}\",\"color\":\"{}\"}}]}}",
            if on { "green" } else { "red" }
        )
    } else if id == FLAMETHROWER {
        let next = flame_mode(&stack).adjust(step.shift());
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
    set_hand(host, player, step.hand, stack);
    crate::status_overlay::changed(host, player, step, &json);
    true
}

struct Flamethrower;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Flamethrower {
    /// `ItemFlamethrower.useOn`: on a block, once the block itself let the click through, it
    /// starts without a swing. The game counts it as used, as `ItemStack.useOn` does.
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        if crate::gear::hydrogen(event.stack) == 0 {
            return None;
        }
        if let HostSide::Server(host) = host {
            let player = host.player(event.player)?;
            host.living(player.entity())?.start_using_item(host, event.hand);
        }
        Some(InteractionResult::Consume)
    }

    /// `ItemFlamethrower.use`: both sides answer; the client takes up the use the server starts.
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        if crate::gear::hydrogen(event.stack) == 0 {
            // The other hand goes on; `use_duration` keeps the game from starting this one.
            return Some(InteractionResult::Pass);
        }
        if let HostSide::Server(host) = host {
            let player = host.player(event.player)?;
            let _ = player.award_stat(host, mod_api::StatType::Used, FLAMETHROWER, 1);
            host.living(player.entity())?.start_using_item(host, event.hand);
        }
        Some(InteractionResult::Success)
    }

    fn use_duration(&self, _: &dyn Host, event: &mut mod_api::UseDurationEvent<'_>) {
        // Java's is always `USE_FOREVER`; the game starts using any passed item with a duration.
        event.duration = if crate::gear::hydrogen(event.stack) == 0 { 0 } else { USE_FOREVER };
    }

    /// Java leaves `getUseAnimation` alone: no pose.
    fn use_animation_v2(&self, _: &dyn Host, event: &mut mod_api::UseAnimationV2Event<'_>) {
        *event.animation = UseAnimation::None;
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
        let hand = living.and_then(|l| l.used_item_hand(&*host)).unwrap_or(Hand::Main);
        crate::flame::shoot(host, player, hand, flame_mode(event.stack));
        if !creative(&*host, player)
            && let Some(held) = hand_item(host, player, hand)
        {
            set_hand(host, player, hand, crate::gear::with_hydrogen(&held, crate::gear::hydrogen(&held).saturating_sub(1)));
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let bow = r.item_key(BOW);
    r.item_part(bow, Bow);
    let _ = BOW_KEY.set(bow);
    let flamethrower = r.item_key(FLAMETHROWER);
    r.item_part(flamethrower, Flamethrower);
    crate::chem_items::add(r, FLAMETHROWER, Some("mekanism:hydrogen"), flamethrower_capacity(), &crate::config::gear::FLAMETHROWER_FILL_RATE);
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
    fn only_flame_comes_off_an_old_bow() {
        let levels: Compound = [("minecraft:flame".into(), Tag::Int(1)), ("minecraft:power".into(), Tag::Int(3))].into_iter().collect();
        let kept = levels_without_flame(levels).unwrap();
        assert!(matches!(kept.get(&"minecraft:power".into()), Some(Tag::Int(3))));
        assert_eq!(kept.len(), 1);
        assert_eq!(levels_without_flame(kept), None, "nothing left to take");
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
