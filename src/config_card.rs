//! The configuration card (`ItemConfigurationCard`): a sneaking use on a configurable block copies
//! its configuration onto the card, a use on a block of the same kind pastes it, and a sneaking
//! use in the air clears the card. Each fires `mekanism:configuration_card` (`copy` true or
//! false).
//!
//! The configuration is the block entity's side configuration (`side_config`: items, energy and
//! chemicals per face), redstone control (`redstone_control`) and named frequency (`frequency`,
//! `TileComponentFrequency.writeConfiguredFrequencies`: QIO blocks, teleporter, entangloporter).
//! A pasted frequency is taken only if it is public or the player's own; a card without one
//! clears the block's (`readConfiguredFrequencies`).
//!
//! The digital miner's card also carries its sustained data (`writeSustainedData`): radius, Y
//! range, auto-eject and auto-pull, silk touch, inverse mode and its replacement, and the filters;
//! a paste restarts a running miner's search (`configurationDataSet`). Other blocks' sustained
//! data is listed in [`sustained`], the logistical sorter's filters among it.
//!
//! A machine and the factories of its type, of any tier, take each other's data
//! (`isConfigurationDataCompatible`, [`compatible`]).
//!
//! Adapted: the QIO importer's and exporter's item filters have real items in slots here, so a
//! card carries the item's id: a pasted filter works by it, before what its slot held at the
//! time, until another item goes in ([`crate::filters::item_of`]). The item a QIO redstone
//! adapter watches isn't copied.

use mod_api::{Compound, Hand, HostSide, InteractionResult, ItemStack, ServerHost, Tag};

/// The card's data component: `{name, type, config}` (`ConfigurationData`).
pub const COMPONENT: &str = "mekanism:configuration_data";
/// The block entity data keys a card carries.
pub const KEYS: [&str; 3] = ["side_config", "redstone_control", FREQUENCY];
const FREQUENCY: &str = "frequency";
/// The digital miner's settings a card carries besides [`KEYS`].
const MINER_KEYS: [&str; 10] = ["radius", "min_y", "max_y", "eject", "pull", "silk_touch", "inverse", "inverse_replace", "inverse_requires", crate::miner_config::KEY];

/// Blocks a card works on besides those with side configuration: every other block with
/// redstone control or a frequency (`TileEntityMekanism` is `IConfigCardAccess`).
const EXTRA: [&str; 21] = [
    "mekanism:digital_miner",
    "mekanism:oredictionificator",
    "mekanism:teleporter",
    "mekanism:logistical_sorter",
    "mekanism:qio_drive_array",
    "mekanism:qio_dashboard",
    "mekanism:qio_importer",
    "mekanism:qio_exporter",
    "mekanism:qio_redstone_adapter",
    "mekanism:electric_pump",
    "mekanism:fluidic_plenisher",
    "mekanism:seismic_vibrator",
    "mekanism:dimensional_stabilizer",
    "mekanism:modification_station",
    "mekanism:resistive_heater",
    "mekanismgenerators:heat_generator",
    "mekanismgenerators:gas_burning_generator",
    "mekanismgenerators:bio_generator",
    "mekanismgenerators:solar_generator",
    "mekanismgenerators:advanced_solar_generator",
    "mekanismgenerators:wind_generator",
];

/// Blocks with a named frequency.
const FREQUENCY_HOLDERS: [&str; 7] = [
    "mekanism:teleporter",
    "mekanism:quantum_entangloporter",
    "mekanism:qio_drive_array",
    "mekanism:qio_dashboard",
    "mekanism:qio_importer",
    "mekanism:qio_exporter",
    "mekanism:qio_redstone_adapter",
];

/// The settings block `id` keeps besides [`KEYS`] (its `writeSustainedData`).
fn sustained(id: &str) -> &'static [&'static str] {
    match id {
        crate::miner::ID => &MINER_KEYS,
        crate::sorter::ID => &["color", "auto_eject", "single_item", "round_robin", crate::sorter_filters::KEY],
        "mekanism:oredictionificator" => &["filters"],
        "mekanism:rotary_condensentrator" => &[crate::chem_machines::rotary::KEY],
        "mekanism:electrolytic_separator" => &crate::chem_machines::dump::KEYS,
        "mekanism:dimensional_stabilizer" => &["chunks"],
        crate::laser::AMPLIFIER => &["min", "max", "delay", "output_mode"],
        "mekanism:qio_importer" => &["without_filter"],
        "mekanism:qio_exporter" => &["without_filter", "round_robin"],
        "mekanism:qio_redstone_adapter" => &["inverse", "fuzzy", "amount"],
        _ if id.ends_with("_factory") => &[crate::factory_sort::KEY],
        _ if id.ends_with("_chemical_tank") => &["dumping"],
        _ if id.ends_with("_fluid_tank") => &[crate::dynamic_tank::MODE_KEY],
        _ => &[],
    }
}

/// Blocks whose filters are `crate::filters` with an item slot each, from slot 1.
const SLOT_FILTERS: [&str; 2] = ["mekanism:qio_importer", "mekanism:qio_exporter"];
const FILTER_COUNT: usize = 9;

/// The item ids in the filter slots of block data `data`.
fn filter_slots(data: &Compound) -> Vec<Option<String>> {
    let mut out = vec![None; FILTER_COUNT];
    for (slot, item) in crate::keep::saved_items(data) {
        if let Some(o) = (slot as usize).checked_sub(1).and_then(|i| out.get_mut(i)) {
            *o = string(&item, "id");
        }
    }
    out
}

/// The factory type of a machine or factory (`AttributeFactoryType`), as an index into
/// `factories::KINDS`.
fn factory_type(id: &str) -> Option<usize> {
    let path = id.strip_prefix("mekanism:")?;
    crate::factories::KINDS.iter().position(|(word, machine)| {
        path == *machine || path.strip_suffix("_factory").and_then(|p| p.strip_suffix(word)).is_some_and(|tier| tier.ends_with('_'))
    })
}

/// Whether block `id` takes a card copied from `from` (`isConfigurationDataCompatible`).
pub fn compatible(id: &str, from: &str) -> bool {
    id == from || factory_type(id).is_some_and(|t| factory_type(from) == Some(t))
}

/// The block data a card pastes onto `data` of block `id` by `player`: the copied keys, a
/// frequency only if `player` may use it, and none when the card has none.
pub fn paste(id: &str, data: &Compound, config: &Compound, player: u128) -> Compound {
    let mut out = data.clone();
    for (k, v) in config.iter() {
        if k.to_string_lossy() != FREQUENCY {
            out.insert(k.clone(), v.clone());
        }
    }
    if SLOT_FILTERS.contains(&id) && config.contains_key(&"filter_config".into()) {
        let mut filters = crate::filters::read(config, FILTER_COUNT);
        for (f, slot) in filters.iter_mut().zip(filter_slots(data)) {
            if f.mode == crate::filters::Mode::Item && slot.is_some() {
                f.text.insert(0, '=');
            }
        }
        crate::filters::write(&mut out, &filters);
    }
    // `readSustainedData`: a card without the mode is one with the default (`BOTH`).
    if id.ends_with("_fluid_tank") && !config.contains_key(&crate::dynamic_tank::MODE_KEY.into()) {
        out.remove(&crate::dynamic_tank::MODE_KEY.into());
    }
    if FREQUENCY_HOLDERS.contains(&id) {
        match crate::frequencies::of(config) {
            Some(key) if key.usable_by(player) => {
                out.insert(FREQUENCY.into(), Tag::String(key.encode().as_str().into()));
            }
            Some(_) => {}
            None => {
                out.remove(&FREQUENCY.into());
            }
        }
    }
    if id == crate::miner::ID {
        let mut s = crate::miner::State::read(&out);
        s.reconfigured();
        s.write(&mut out);
    }
    // A sorter that never had a filter saved none: the paste leaves none.
    if id == crate::sorter::ID && !config.contains_key(&crate::sorter_filters::KEY.into()) {
        crate::sorter_filters::write(&mut out, &[]);
    }
    out
}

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

/// The keys of `data` of block `id` a card copies.
pub fn copy(id: &str, data: &Compound) -> Compound {
    let mut out = Compound::new();
    for &k in KEYS.iter().chain(sustained(id)) {
        if let Some(v) = data.get(&k.into()) {
            out.insert(k.into(), v.clone());
        }
    }
    if SLOT_FILTERS.contains(&id) {
        let mut filters = crate::filters::read(data, FILTER_COUNT);
        for (f, slot) in filters.iter_mut().zip(filter_slots(data)) {
            if f.mode == crate::filters::Mode::Item {
                f.text = crate::filters::item_of(f, slot).unwrap_or_default();
            }
        }
        crate::filters::write(&mut out, &filters);
    }
    out
}

/// `mekanism:configuration_card`'s test: the criterion's `copy` matches (any when absent).
pub fn copy_matches(conditions: &str, copied: bool) -> bool {
    let Ok(c) = mod_api::serde_json::from_str::<mod_api::serde_json::Value>(conditions) else { return true };
    c["copy"].as_bool().is_none_or(|want| want == copied)
}

fn fire(host: &mut dyn ServerHost, player: mod_api::PlayerRef, copied: bool) {
    crate::advancements::award(host, player, "mekanism:configuration_card", |c| copy_matches(c, copied));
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
        let id = block.id(&*host);
        if !crate::sides::configurable(block) && !EXTRA.contains(&id.as_str()) && !FREQUENCY_HOLDERS.contains(&id.as_str()) && sustained(&id).is_empty() {
            return None;
        }
        // `ItemConfigurationCard.useOn`: only on blocks the player may access.
        if !crate::security_tab::may_use(host, level, event.pos, event.player) {
            return Some(InteractionResult::Fail);
        }
        let entity = host.block_entity(level, event.pos)?;
        let data = entity.data(&*host)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            let card = Card { block: id.clone(), config: copy(&id, &data) };
            let mut stack = event.stack.clone();
            stack.set(&Raw, card.to_tag()).ok()?;
            set_hand(host, player, event.hand, stack);
            crate::configurator::actionbar(host, player, &text_with("configuration_card.mekanism.got", "dark_purple", &name_key(&id)));
            fire(host, player, true);
            return Some(InteractionResult::Success);
        }
        let card = Card::of(event.stack)?;
        if !compatible(&id, &card.block) {
            crate::configurator::actionbar(host, player, "{\"translate\":\"configuration_card.mekanism.unequal\",\"color\":\"red\"}");
            return Some(InteractionResult::Success);
        }
        let uuid = event.player;
        let pasted = paste(&id, &data, &card.config, uuid);
        if pasted != data {
            let _ = entity.replace_data(host, pasted);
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
    fn a_card_carries_filters_and_the_fluid_tanks_mode() {
        let block = |slot_item: Option<&str>, f: crate::filters::Filter| {
            let mut data = Compound::new();
            crate::filters::write(&mut data, &[f]);
            if let Some(id) = slot_item {
                let mut c = Compound::new();
                c.insert("Slot".into(), Tag::Byte(1));
                c.insert("id".into(), Tag::String(id.into()));
                c.insert("count".into(), Tag::Int(1));
                data.insert("Items".into(), Tag::List(vec![Tag::Compound(c)]));
            }
            data
        };
        let id = "mekanism:qio_importer";
        let card = copy(id, &block(Some("minecraft:stone"), Default::default()));
        assert!(!card.contains_key(&"Items".into()), "no real items on a card");
        let first = |data: &Compound| crate::filters::read(data, FILTER_COUNT).remove(0).text;
        assert_eq!(first(&card), "minecraft:stone");
        assert_eq!(first(&paste(id, &block(None, Default::default()), &card, 1)), "minecraft:stone");
        assert_eq!(first(&paste(id, &block(Some("minecraft:dirt"), Default::default()), &card, 1)), "=minecraft:stone");

        let mut tank = Compound::new();
        tank.insert("edit_mode".into(), Tag::Byte(2));
        let card = copy("mekanism:basic_fluid_tank", &tank);
        assert_eq!(card, tank);
        assert_eq!(paste("mekanism:basic_fluid_tank", &Compound::new(), &card, 1), tank);
        assert!(paste("mekanism:basic_fluid_tank", &tank, &Compound::new(), 1).is_empty());
    }

    #[test]
    fn a_card_copies_only_the_configuration() {
        let mut data = Compound::new();
        data.insert("side_config".into(), Tag::Compound(Compound::new()));
        data.insert("redstone_control".into(), Tag::String("high".into()));
        data.insert("energy".into(), Tag::Int(500));
        let c = copy("mekanism:crusher", &data);
        assert_eq!(c.len(), 2);
        assert!(!c.contains_key(&"energy".into()));
        let card = Card { block: "mekanism:crusher".into(), config: c };
        let Tag::Compound(t) = card.to_tag() else { panic!() };
        assert_eq!(string(&t, "name").as_deref(), Some("block.mekanism.crusher"));
    }

    #[test]
    fn a_miner_card_carries_its_settings_and_filters_and_restarts_it() {
        let mut s = crate::miner::State { radius: 4, min_y: -20, inverse: true, silk: true, ..Default::default() };
        s.inverse_replace = "minecraft:stone".into();
        let mut data = Compound::new();
        s.write(&mut data);
        let mut f = crate::miner_config::MinerFilter::new(crate::filters::Mode::Tag);
        f.text = "c:ores".into();
        crate::miner_config::write(&mut data, std::slice::from_ref(&f));
        let c = copy(crate::miner::ID, &data);
        assert!(!c.contains_key(&"energy".into()) && !c.contains_key(&"cursor".into()));
        assert!(!copy("mekanism:crusher", &data).contains_key(&"radius".into()));
        let mut target = crate::miner::State { running: true, search: crate::miner::Search::Finished, to_mine: 9, ..Default::default() };
        let mut block = Compound::new();
        target.write(&mut block);
        let pasted = paste(crate::miner::ID, &block, &c, 1);
        target = crate::miner::State::read(&pasted);
        assert_eq!((target.radius, target.min_y, target.inverse, target.silk, target.inverse_replace.as_str()), (4, -20, true, true, "minecraft:stone"));
        assert_eq!((target.running, target.search, target.to_mine), (true, crate::miner::Search::Searching, 0), "a running miner searches again");
        assert_eq!(crate::miner_config::read(&pasted), vec![f]);
    }

    #[test]
    fn a_frequency_pastes_only_for_who_may_use_it() {
        assert!(compatible("mekanism:qio_importer", "mekanism:qio_importer"));
        let mut config = Compound::new();
        config.insert("frequency".into(), Tag::String(format!("{:032x}:base", 7u128).as_str().into()));
        config.insert("redstone_control".into(), Tag::String("low".into()));
        let block = Compound::new();
        let qio = "mekanism:qio_importer";
        assert_eq!(crate::frequencies::of(&paste(qio, &block, &config, 7)).map(|k| k.name), Some("base".into()));
        let other = paste(qio, &block, &config, 8);
        assert!(crate::frequencies::of(&other).is_none(), "someone else's private frequency");
        assert_eq!(other.get(&"redstone_control".into()), Some(&Tag::String("low".into())));
        let mut tuned = Compound::new();
        tuned.insert("frequency".into(), Tag::String("public:x".into()));
        assert!(crate::frequencies::of(&paste(qio, &tuned, &Compound::new(), 7)).is_none(), "a card without one clears it");
        assert!(crate::frequencies::of(&paste("mekanism:crusher", &tuned, &Compound::new(), 7)).is_some());
    }

    #[test]
    fn criteria_follow_copy_or_paste() {
        assert!(copy_matches("{\"copy\":true}", true));
        assert!(!copy_matches("{\"copy\":true}", false));
        assert!(copy_matches("{\"copy\":false}", false));
        assert!(copy_matches("{}", true));
    }

    #[test]
    fn a_machine_and_its_factories_share_a_card() {
        assert!(compatible("mekanism:energized_smelter", "mekanism:elite_smelting_factory"));
        assert!(compatible("mekanism:basic_smelting_factory", "mekanism:energized_smelter"));
        assert!(compatible("mekanism:basic_smelting_factory", "mekanism:ultimate_smelting_factory"));
        assert!(!compatible("mekanism:basic_smelting_factory", "mekanism:basic_crushing_factory"));
        assert!(!compatible("mekanism:crusher", "mekanism:enrichment_chamber"));
        assert!(!compatible("mekanism:teleporter", "mekanism:digital_miner"));
    }

    #[test]
    fn a_sorter_card_carries_its_filters_and_modes() {
        let settings = crate::sorter::Settings { default: Some(3), auto_eject: true, single: true, rr_target: Some(([1, 2, 3], mod_api::Direction::Up)), ..Default::default() };
        let mut data = Compound::new();
        settings.write(&mut data);
        data.insert(crate::sorter_filters::KEY.into(), Tag::String("kept".into()));
        let c = copy(crate::sorter::ID, &data);
        assert!(!c.contains_key(&"rr_target".into()));
        let pasted = paste(crate::sorter::ID, &Compound::new(), &c, 1);
        assert_eq!(crate::sorter::Settings::read(&pasted), crate::sorter::Settings { rr_target: None, ..settings });
        assert_eq!(pasted.get(&crate::sorter_filters::KEY.into()), Some(&Tag::String("kept".into())));
        // A sorter without filters clears the target's.
        assert!(crate::sorter_filters::read(&paste(crate::sorter::ID, &data, &Compound::new(), 1)).is_empty());
    }
}
