//! The atomic disassembler (`ItemAtomicDisassembler`, `GearConfig` disassembler settings).
//!
//! An energy tool (1,500 J) that breaks everything a pickaxe, axe, shovel, hoe or sword can, with
//! drops, at its mode's speed: normal 20, slow 8, fast 128, off 0. Each block costs 1 J (fast 5 J;
//! half for blocks with no hardness; slow mode only half the time); with too little energy it digs
//! slower in proportion. It hits for 20 (down to 4 when out of energy) at Mekanism's attack speed,
//! using 5 J a hit. The mode key (N, sneak for back) steps its mode.
//!
//! The vein mode, off unless `atomic_disassembler.veinMining` is set, also breaks the ores
//! joined to a mined one (`mekatool::disassembler_vein`), at normal speed and cost for the first
//! and more the further away for the others.

use mod_api::{
    AttributeModifier, AttributeOperation, EquipmentSlotGroup, Hand, HostSide, Identifier, ItemAttributeModifierEvent, ItemKey, ItemStack, PlayerBreakSpeedEvent, PlayerRef, ServerHost, Tag,
};
use std::sync::OnceLock;

pub const ID: &str = "mekanism:atomic_disassembler";
pub const MODE: &str = "mekanism:disassembler_mode";
/// `disassemblerMaxEnergy`, `disassemblerEnergyUsage`, `disassemblerFastEnergyUsage`,
/// `disassemblerEnergyUsageWeapon`, `disassemblerMinDamage`, `disassemblerMaxDamage`,
/// `disassemblerSlowEnergyChance`, `disassemblerAttackSpeed`.
use crate::config::gear as config;
pub fn weapon_usage() -> i64 {
    config::DISASSEMBLER_ENERGY_USAGE_WEAPON.get()
}
pub fn attack_speed() -> f64 {
    config::DISASSEMBLER_ATTACK_SPEED.get()
}

/// `DisassemblerMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Slow,
    Fast,
    Vein,
    Off,
}

impl Mode {
    pub const ALL: [Mode; 5] = [Mode::Normal, Mode::Slow, Mode::Fast, Mode::Vein, Mode::Off];

    /// `isEnabled`: `disassemblerSlowMode`, `disassemblerFastMode` and `disassemblerVeinMining`
    /// turn a mode on or off.
    pub fn enabled(self) -> bool {
        match self {
            Mode::Slow => config::DISASSEMBLER_SLOW_MODE.get(),
            Mode::Fast => config::DISASSEMBLER_FAST_MODE.get(),
            Mode::Vein => config::DISASSEMBLER_VEIN_MINING.get(),
            Mode::Normal | Mode::Off => true,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Normal => "normal",
            Mode::Slow => "slow",
            Mode::Fast => "fast",
            Mode::Vein => "vein",
            Mode::Off => "off",
        }
    }

    /// The mode's name (`langEntry`).
    pub fn lang(self) -> String {
        match self {
            Mode::Vein => "radial.mekanism.vein.normal".to_owned(),
            _ => format!("radial.mekanism.excavation_speed.{}", self.name()),
        }
    }

    pub fn parse(s: &str) -> Mode {
        Mode::ALL.into_iter().find(|m| m.name() == s && m.enabled()).unwrap_or(Mode::Normal)
    }

    pub fn efficiency(self) -> f32 {
        match self {
            Mode::Normal | Mode::Vein => 20.0,
            Mode::Slow => 8.0,
            Mode::Fast => 128.0,
            Mode::Off => 0.0,
        }
    }

    pub fn usage(self) -> i64 {
        match self {
            Mode::Fast => config::DISASSEMBLER_FAST_ENERGY_USAGE.get(),
            Mode::Off => 0,
            _ => config::DISASSEMBLER_ENERGY_USAGE.get(),
        }
    }

    /// `adjust`: the next enabled mode, wrapping.
    pub fn adjust(self, shift: i32) -> Mode {
        let on: Vec<Mode> = Mode::ALL.into_iter().filter(|m| m.enabled()).collect();
        let i = on.iter().position(|m| *m == self).unwrap_or(0) as i32;
        on[(i + shift).rem_euclid(on.len() as i32) as usize]
    }
}

/// `getDestroyEnergy`.
pub fn destroy_energy(usage: i64, hardness: f32) -> i64 {
    if hardness == 0.0 { (usage / 2).max(1) } else { usage }
}

/// `getDestroySpeed`: the mode's efficiency, slowed in proportion when the energy falls short.
pub fn destroy_speed(mode: Mode, energy: i64, hardness: f32) -> f32 {
    if mode == Mode::Off {
        return 0.0;
    }
    let required = destroy_energy(mode.usage(), hardness);
    if energy < required {
        return mode.efficiency() * energy.max(0) as f32 / required as f32;
    }
    mode.efficiency()
}

/// `adjustAttributes`: the hit's damage for the energy held.
pub fn attack_damage(energy: i64) -> f64 {
    let (least, most) = (config::DISASSEMBLER_MIN_DAMAGE.get() as f64, config::DISASSEMBLER_MAX_DAMAGE.get() as f64);
    if energy < weapon_usage() {
        return least + (most - least) * energy.max(0) as f64 / weapon_usage() as f64;
    }
    most
}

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

pub fn mode(stack: &ItemStack) -> Mode {
    match stack.get(&Raw(MODE)) {
        Some(Tag::String(s)) => Mode::parse(&s.to_string_lossy()),
        _ => Mode::Normal,
    }
}

fn energy(stack: &ItemStack) -> i64 {
    crate::energy_items::stored(stack).unwrap_or(0)
}

fn is_disassembler(host: &dyn mod_api::Host, stack: &ItemStack) -> bool {
    stack.item().id(host) == ID
}

/// `player_break_speed`: the tool's speed in its mode (its `minecraft:tool` rules give 1).
pub fn break_speed(host: HostSide<'_>, event: &mut PlayerBreakSpeedEvent) {
    let host: &dyn mod_api::Host = match &host {
        HostSide::Server(h) => &**h,
        HostSide::Client(h) => &**h,
    };
    let Some(entity) = host.entity(event.player) else { return };
    let Some(stack) = host.living(entity).and_then(|l| l.hand_item(host, Hand::Main)) else { return };
    if !is_disassembler(host, &stack) {
        return;
    }
    let hardness = entity
        .level(host)
        .and_then(|l| l.block_state(host, event.pos))
        .and_then(|s| mod_api::HostBlockStates::block_states(host).destroy_speed(s))
        .unwrap_or(1.0);
    event.new_speed = event.original_speed * destroy_speed(mode(&stack), energy(&stack), hardness);
}

fn with_energy(stack: &ItemStack, energy: i64) -> ItemStack {
    crate::energy_items::with_stored(stack, energy)
}

/// `mineBlock`: a block broken with the disassembler in hand costs its energy.
/// In creative the game never calls it.
pub fn destroyed(host: &mut dyn ServerHost, pos: [i32; 3], hardness: f32) {
    if crate::mekatool::is_breaking() {
        return;
    }
    let Some(player) = host.acting_player() else { return };
    let Some(living) = host.living(player.entity()) else { return };
    let Some(stack) = living.hand_item(&*host, Hand::Main) else { return };
    if !is_disassembler(&*host, &stack) || player.is_creative(&*host).unwrap_or(false) {
        return;
    }
    let m = mode(&stack);
    if m == Mode::Off || (m == Mode::Slow && !crate::mekatool::lucky(host, player, config::DISASSEMBLER_SLOW_ENERGY_CHANCE.get())) {
        return;
    }
    let held = energy(&stack);
    let required = destroy_energy(m.usage(), hardness);
    let mut left = held - required.min(held);
    if m == Mode::Vein && left >= required {
        left = crate::mekatool::disassembler_vein(host, player, pos, m.usage(), left);
    }
    if left != held
        && let Some(now) = living.hand_item(&*host, Hand::Main).filter(|s| is_disassembler(&*host, s))
    {
        let _ = living.set_hand_item(host, Hand::Main, Some(with_energy(&now, left)));
    }
}

static KEY: OnceLock<ItemKey> = OnceLock::new();

/// The attack modifiers for the energy held: attribute, modifier id and amount.
fn modifiers(energy: i64) -> [(&'static str, &'static str, f64); 2] {
    [("minecraft:attack_damage", "minecraft:base_attack_damage", attack_damage(energy)), ("minecraft:attack_speed", "minecraft:base_attack_speed", attack_speed())]
}

/// `adjustAttributes`: the hit's damage and speed for the energy the stack holds, in place of any
/// the stack has of its own.
pub fn attributes(event: &mut ItemAttributeModifierEvent<'_>) {
    if KEY.get() != Some(&event.stack.item()) {
        return;
    }
    for (attribute, id, amount) in modifiers(energy(event.stack)) {
        let (Ok(attribute), Ok(id)) = (Identifier::parse(attribute), Identifier::parse(id)) else { continue };
        event.modifiers.replace(attribute, AttributeModifier::new(id, amount, AttributeOperation::AddValue), EquipmentSlotGroup::MainHand);
    }
}

struct Disassembler;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Disassembler {
    /// `postHurtEnemy`: a hit uses 5 J.
    fn hurt_enemy(&self, host: &mut dyn ServerHost, event: &mut mod_api::HurtEnemyEvent<'_>) {
        let Some(player) = host.acting_player() else { return };
        let Some(living) = host.living(player.entity()) else { return };
        let held = energy(event.stack);
        if held <= 0 {
            return;
        }
        let _ = living.set_hand_item(host, Hand::Main, Some(with_energy(event.stack, held - weapon_usage().min(held))));
    }
}

/// `DISASSEMBLER_MODE_CHANGE`: the mode's name and its speed, as the mode key says it for the
/// off hand.
fn mode_message(mode: Mode) -> String {
    format!(
        "{{\"translate\":\"disassembler.mekanism.mode_change\",\"with\":[{{\"translate\":\"{}\",\"color\":\"#559EFF\"}},{{\"text\":\"{}\",\"color\":\"#30FFF9\"}}]}}",
        mode.lang(),
        mode.efficiency()
    )
}

/// The mode key with the disassembler in a hand (`changeMode`). True when it was there.
pub fn change_mode(host: &mut dyn ServerHost, player: PlayerRef, step: crate::status_overlay::Step) -> bool {
    let Some(living) = host.living(player.entity()) else { return false };
    let Some(mut stack) = living.hand_item(&*host, step.hand) else { return false };
    if !is_disassembler(&*host, &stack) {
        return false;
    }
    let next = mode(&stack).adjust(step.shift());
    let mut patch = mod_api::Compound::new();
    patch.insert(MODE.into(), Tag::String(next.name().into()));
    if stack.apply_components(&patch).is_err() {
        return true;
    }
    let _ = living.set_hand_item(host, step.hand, Some(stack));
    crate::status_overlay::changed(host, player, step, &mode_message(next));
    true
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let key = r.item_key(ID);
    let _ = KEY.set(key);
    r.item_part(key, Disassembler);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_cycle_and_keep_mekanisms_speeds() {
        assert_eq!(Mode::Normal.adjust(1), Mode::Slow);
        assert_eq!(Mode::Off.adjust(1), Mode::Normal);
        assert_eq!(Mode::Normal.adjust(-1), Mode::Off);
        // Vein mining is off as shipped: skipped by the mode key and read as normal.
        assert!(Mode::ALL.iter().filter(|m| **m != Mode::Vein).all(|m| m.enabled() && Mode::parse(m.name()) == *m));
        assert!(!Mode::Vein.enabled());
        assert_eq!(Mode::Fast.adjust(1), Mode::Off);
        assert_eq!((Mode::Vein.efficiency(), Mode::Vein.usage()), (20.0, Mode::Normal.usage()));
        assert_eq!(Mode::parse("fast"), Mode::Fast);
        assert_eq!(Mode::parse("vein"), Mode::Normal);
        assert_eq!([Mode::Normal, Mode::Slow, Mode::Fast, Mode::Off].map(Mode::efficiency), [20.0, 8.0, 128.0, 0.0]);
    }

    #[test]
    fn short_energy_slows_digging_in_proportion() {
        assert_eq!(destroy_speed(Mode::Normal, 1_500, 1.5), 20.0);
        assert_eq!(destroy_speed(Mode::Fast, 5, 1.5), 128.0);
        assert_eq!(destroy_speed(Mode::Fast, 2, 1.5), 128.0 * 2.0 / 5.0);
        assert_eq!(destroy_speed(Mode::Normal, 0, 1.5), 0.0);
        assert_eq!(destroy_speed(Mode::Off, 1_500, 1.5), 0.0);
        // Hardness 0 needs half (at least 1).
        assert_eq!(destroy_energy(5, 0.0), 2);
        assert_eq!(destroy_energy(1, 0.0), 1);
    }

    #[test]
    fn hits_weaken_without_energy() {
        assert_eq!(attack_damage(1_500), 20.0);
        assert_eq!(attack_damage(0), 4.0);
        assert!((attack_damage(2) - (4.0 + 16.0 * 0.4)).abs() < 1e-9);
        assert_eq!(modifiers(1_500)[0], ("minecraft:attack_damage", "minecraft:base_attack_damage", 20.0));
        assert_eq!(modifiers(0).map(|m| m.2), [4.0, attack_speed()]);
    }

    #[test]
    fn the_mode_key_shows_the_name_and_speed_alone() {
        let json: mod_api::serde_json::Value = mod_api::serde_json::from_str(&mode_message(Mode::Fast)).unwrap();
        assert_eq!(json["translate"], "disassembler.mekanism.mode_change");
        assert_eq!((json["with"][0]["translate"].as_str(), json["with"][1]["text"].as_str()), (Some("radial.mekanism.excavation_speed.fast"), Some("128")));
    }
}
