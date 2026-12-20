//! The configuration card (`ItemConfigurationCard`): a sneaking use on a configurable block copies
//! its configuration onto the card, a use on a block of the same kind pastes it, and a sneaking
//! use in the air clears the card. Each fires `mekanism:configuration_card` (`copy` true or
//! false).
//!
//! The configuration is the block entity's side configuration (`side_config`: items, energy and
//! chemicals per face) and redstone control (`redstone_control`).
//!
//! Adapted: data is compatible only between blocks of the same id (Mekanism also lets some
//! related blocks share it); the miner's filters and settings aren't copied.

use mod_api::{Compound, CriterionContext, CriterionTest, CriterionTestError, Hand, HostSide, Identifier, InteractionResult, ItemStack, ServerHost, Tag};
use std::sync::Arc;

/// The card's data component: `{name, type, config}` (`ConfigurationData`).
pub const COMPONENT: &str = "mekanism:configuration_data";
/// The block entity data keys a card carries.
pub const KEYS: [&str; 2] = ["side_config", "redstone_control"];

struct Raw;
impl mod_api::Component for Raw {
    type Value = Tag;
    fn id(&self) -> &str {
        COMPONENT
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

fn string(c: &Compound, key: &str) -> Option<String> {
    match c.get(&key.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// What a card holds: the block id it came from and the copied keys.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub block: String,
    pub config: Compound,
}

impl Card {
    pub fn of(stack: &ItemStack) -> Option<Self> {
        let Some(Tag::Compound(c)) = stack.get(&Raw) else { return None };
        let block = string(&c, "type")?;
        let config = match c.get(&"config".into()) {
            Some(Tag::Compound(cfg)) => cfg.clone(),
            _ => Compound::new(),
        };
        Some(Card { block, config })
    }

    pub fn to_tag(&self) -> Tag {
        let mut c = Compound::new();
        c.insert("name".into(), Tag::String(name_key(&self.block).as_str().into()));
        c.insert("type".into(), Tag::String(self.block.as_str().into()));
        if !self.config.is_empty() {
            c.insert("config".into(), Tag::Compound(self.config.clone()));
        }
        Tag::Compound(c)
    }
}

/// The block's translation key (`getConfigCardName`).
pub fn name_key(block: &str) -> String {
    let (ns, path) = block.split_once(':').unwrap_or(("minecraft", block));
    format!("block.{ns}.{path}")
}

/// The keys of `data` a card copies.
pub fn copy(data: &Compound) -> Compound {
    let mut out = Compound::new();
    for k in KEYS {
        if let Some(v) = data.get(&k.into()) {
            out.insert(k.into(), v.clone());
        }
    }
    out
}

/// `mekanism:configuration_card`'s test: the criterion's `copy` matches (any when absent).
struct Copied(bool);

impl CriterionTest for Copied {
    fn test(&self, criterion: &dyn CriterionContext) -> Result<bool, CriterionTestError> {
        Ok(copy_matches(&criterion.conditions_json(), self.0))
    }
}

pub fn copy_matches(conditions: &str, copied: bool) -> bool {
    let Ok(c) = mod_api::serde_json::from_str::<mod_api::serde_json::Value>(conditions) else { return true };
    c["copy"].as_bool().is_none_or(|want| want == copied)
}

fn fire(host: &mut dyn ServerHost, player: mod_api::PlayerRef, copied: bool) {
    let Ok(id) = Identifier::parse("mekanism:configuration_card") else { return };
    let _ = player.trigger_criterion(host, &id, Arc::new(Copied(copied)));
}

fn set_hand(host: &mut dyn ServerHost, player: mod_api::PlayerRef, hand: Hand, stack: ItemStack) {
    if let Some(living) = host.living(player.entity()) {
        let _ = living.set_hand_item(host, hand, Some(stack));
    }
}

fn text_with(key: &str, color: &str, with: &str) -> String {
    format!("{{\"translate\":\"{key}\",\"color\":\"gray\",\"with\":[{{\"translate\":\"{with}\",\"color\":\"{color}\"}}]}}")
}

struct ConfigurationCard;

#[mod_api::horizon_part]
impl mod_api::ItemPart for ConfigurationCard {
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let block = level.block(&*host, event.pos)?;
        if !crate::sides::configurable(block) {
            return None;
        }
        let entity = host.block_entity(level, event.pos)?;
        let data = entity.data(&*host)?;
        let id = block.id(&*host);
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            let card = Card { block: id.clone(), config: copy(&data) };
            let mut stack = event.stack.clone();
            stack.set(&Raw, card.to_tag()).ok()?;
            set_hand(host, player, event.hand, stack);
            crate::configurator::actionbar(host, player, &text_with("configuration_card.mekanism.got", "dark_purple", &name_key(&id)));
            fire(host, player, true);
            return Some(InteractionResult::Success);
        }
        let card = Card::of(event.stack)?;
        if card.block != id {
            crate::configurator::actionbar(host, player, "{\"translate\":\"configuration_card.mekanism.unequal\",\"color\":\"red\"}");
            return Some(InteractionResult::Success);
        }
        if !card.config.is_empty() {
            let _ = entity.merge_data(host, card.config.clone());
        }
        crate::configurator::actionbar(host, player, &text_with("configuration_card.mekanism.set", "dark_purple", &name_key(&card.block)));
        fire(host, player, false);
        Some(InteractionResult::Success)
    }

    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.entity().is_shift_key_down(&*host) != Some(true) {
            return None;
        }
        let mut stack = event.stack.clone();
        stack.remove(&Raw);
        set_hand(host, player, event.hand, stack);
        crate::configurator::actionbar(host, player, "{\"translate\":\"configuration_card.mekanism.cleared\",\"color\":\"gray\"}");
        Some(InteractionResult::Success)
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let key = r.item_key("mekanism:configuration_card");
    r.item_part(key, ConfigurationCard);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_copies_only_the_configuration() {
        let mut data = Compound::new();
        data.insert("side_config".into(), Tag::Compound(Compound::new()));
        data.insert("redstone_control".into(), Tag::String("high".into()));
        data.insert("energy".into(), Tag::Int(500));
        let c = copy(&data);
        assert_eq!(c.len(), 2);
        assert!(!c.contains_key(&"energy".into()));
        let card = Card { block: "mekanism:crusher".into(), config: c };
        let Tag::Compound(t) = card.to_tag() else { panic!() };
        assert_eq!(string(&t, "name").as_deref(), Some("block.mekanism.crusher"));
    }

    #[test]
    fn criteria_follow_copy_or_paste() {
        assert!(copy_matches("{\"copy\":true}", true));
        assert!(!copy_matches("{\"copy\":true}", false));
        assert!(copy_matches("{\"copy\":false}", false));
        assert!(copy_matches("{}", true));
    }
}
