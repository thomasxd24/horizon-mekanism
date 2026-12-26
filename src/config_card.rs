//! The configuration card (`ItemConfigurationCard`): a sneaking use on a configurable block copies
//! its configuration onto the card, a use on a block of the same kind pastes it, and a sneaking
//! use in the air clears the card. Each fires `mekanism:configuration_card` (`copy` true or
//! false).
//!
//! The configuration is the block entity's side configuration (`side_config`: items, energy and
//! chemicals per face), redstone control (`redstone_control`) and named frequency (`frequency`,
//! `TileComponentFrequency.writeConfiguredFrequencies`: QIO blocks, teleporter, entangloporter).
//! A pasted frequency is taken only if it is public or the player's own; a card without one
//! leaves the block's (`readConfiguredFrequencies`). Any other setting a card has none of goes
//! back to its default.
//!
//! The digital miner's card also carries its sustained data (`writeSustainedData`): radius, Y
//! range, auto-eject and auto-pull, silk touch, inverse mode and its replacement, and the filters;
//! a paste restarts a running miner's search (`configurationDataSet`). Other blocks' sustained
//! data is listed in [`sustained`], the logistical sorter's filters among it.
//!
//! A machine and the factories of its type, of any tier, take each other's data
//! (`isConfigurationDataCompatible`, [`compatible`]).
//!
//! A card written while the QIO importer's and exporter's filters were nine rows with real items
//! still pastes: they become the list's.

use crate::entity_data::EntityData;
use mod_api::{BlockKey, Compound, Hand, Host, HostSide, InteractionResult, ItemStack, ServerHost, Tag};

const ID: &str = "mekanism:configuration_card";
/// The card's data component: `{name, type, config}` (`ConfigurationData`).
pub const COMPONENT: &str = "mekanism:configuration_data";
/// The block entity data keys a card carries.
pub const KEYS: [&str; 3] = ["side_config", "redstone_control", FREQUENCY];
const FREQUENCY: &str = "frequency";
/// The block's custom name (`SerializationConstants.CUSTOM_NAME`), a text component as the block
/// entity saves it. Cards from before that hold plain text, which is one too.
const CUSTOM_NAME: &str = "CustomName";
/// The digital miner's settings a card carries besides [`KEYS`].
const MINER_KEYS: [&str; 10] = ["radius", "min_y", "max_y", "eject", "pull", "silk_touch", "inverse", "inverse_replace", "inverse_requires", crate::miner_config::KEY];

/// Blocks a card works on besides those with side configuration: every other block with
/// redstone control or a frequency (`TileEntityMekanism` is `IConfigCardAccess`).
const EXTRA: [&str; 23] = [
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
    crate::fission::ADAPTER,
    crate::fusion::ADAPTER,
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
        "mekanism:qio_importer" => &["without_filter", crate::sorter_filters::KEY],
        "mekanism:qio_exporter" => &["without_filter", "round_robin", crate::sorter_filters::KEY],
        "mekanism:qio_redstone_adapter" => &["inverse", "fuzzy", "amount", crate::qio::RA_ITEM],
        "mekanism:qio_dashboard" => &[crate::qio::INTO_WINDOW],
        // `TileEntityResistiveHeater.writeConfigurationData`.
        "mekanism:resistive_heater" => &["usage"],
        crate::fission::ADAPTER => &["logic"],
        crate::fusion::ADAPTER => &["logic", "active_cooled"],
        _ if id.ends_with("_factory") => &[crate::factory_sort::KEY],
        _ if id.ends_with("_chemical_tank") => &["dumping"],
        _ if id.ends_with("_fluid_tank") => &[crate::dynamic_tank::MODE_KEY],
        _ => &[],
    }
}

/// Blocks whose filters were `crate::filters` with an item slot each once.
const SLOT_FILTERS: [&str; 2] = ["mekanism:qio_importer", "mekanism:qio_exporter"];
const FILTER_COUNT: usize = 9;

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

/// The block data a card pastes onto `data` of block `id` by `player`: the copied keys, the
/// defaults of those the card has none of (no name among them), and a frequency only if `player`
/// may use it.
pub fn paste(id: &str, data: &Compound, config: &Compound, player: u128) -> Compound {
    let mut out = data.clone();
    // `readSustainedData`: an absent setting is its default. A card's filters from before the
    // ghost items make new ones from their ids.
    for &k in KEYS.iter().filter(|k| **k != FREQUENCY).chain(sustained(id)).chain(&[CUSTOM_NAME]) {
        if !config.contains_key(&k.into()) {
            out.remove(&k.into());
        }
    }
    for (k, v) in config.iter() {
        if k.to_string_lossy() != FREQUENCY {
            out.insert(k.clone(), v.clone());
        }
    }
    // A card from when the filters were rows with item slots.
    if SLOT_FILTERS.contains(&id) && config.contains_key(&"filter_config".into()) {
        let items: Vec<String> = crate::filters::read(config, FILTER_COUNT)
            .iter()
            .map(|f| if f.mode == crate::filters::Mode::Item && !f.text.is_empty() { format!("{{count:1,id:\"{}\"}}", f.text.trim_start_matches('=')) } else { String::new() })
            .collect();
        crate::sorter_filters::write(&mut out, &crate::sorter_filters::from_legacy(config, &items));
        out.remove(&"filter_config".into());
    }
    if FREQUENCY_HOLDERS.contains(&id)
        && let Some(key) = crate::frequencies::of(config).filter(|k| k.usable_by(player))
    {
        out.insert(FREQUENCY.into(), Tag::String(key.encode().as_str().into()));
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

/// `TileEntityDigitalMiner.readSustainedData`: a miner's radius at most `radius`, its heights
/// inside `range`, the level's lowest and highest block.
fn fit_miner(data: &mut Compound, range: Option<(i32, i32)>, radius: i32) {
    let mut s = crate::miner::State::read(data);
    s.radius = s.radius.min(radius);
    if let Some((bottom, top)) = range {
        s.min_y = s.min_y.max(bottom);
        s.max_y = s.max_y.min(top);
    }
    s.write(data);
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

/// The keys of `data` of block `id` a card copies (`getConfigurationData`), its name with its
/// formatting among them.
pub fn copy(id: &str, data: &Compound) -> Compound {
    let mut out = Compound::new();
    for &k in KEYS.iter().chain(sustained(id)).chain(&[CUSTOM_NAME]) {
        if let Some(v) = data.get(&k.into()) {
            out.insert(k.into(), v.clone());
        }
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

/// `ILangEntry.translate(EnumColor.INDIGO, name)`: white, the block's name in indigo.
fn text_with(key: &str, name: &str) -> String {
    format!("{{\"translate\":\"{key}\",\"with\":[{{\"translate\":\"{name}\",\"color\":\"#559EFF\"}}]}}")
}

/// The block a click at `pos` is for: a bounding block's machine (`BlockBounding` answers with
/// its machine's `CONFIG_CARD`), else the block itself.
pub(crate) fn target(host: &dyn Host, level: mod_api::LevelRef, pos: [i32; 3]) -> [i32; 3] {
    crate::bounding::broken_main(host, level, pos).unwrap_or(pos)
}

struct ConfigurationCard;

/// Whether a card works on `block` (`Capabilities.CONFIG_CARD`).
fn takes_card(block: BlockKey, id: &str) -> bool {
    crate::sides::configurable(block) || EXTRA.contains(&id) || FREQUENCY_HOLDERS.contains(&id) || !sustained(id).is_empty()
}

/// Whether a click on `block` with `held` in the main hand goes to the card instead of opening
/// the block's screen (`TileEntityMekanism.openGui`).
pub(crate) fn skips_screen(host: &dyn Host, block: BlockKey, held: &ItemStack) -> bool {
    held.item().id(host) == ID && takes_card(block, &block.id(host))
}

#[mod_api::horizon_part]
impl mod_api::ItemPart for ConfigurationCard {
    fn use_on(&self, host: HostSide<'_>, event: &mut mod_api::UseOnEvent<'_>) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => {
                // Answered here too, or the client goes on to use the card in the air, which
                // clears it.
                let host: &dyn Host = &*host;
                let player = host.player(event.player)?;
                let level = player.level(host)?;
                let block = level.block(host, target(host, level, event.pos))?;
                let used = player.entity().is_shift_key_down(host) == Some(true) || Card::of(event.stack).is_some();
                return (used && takes_card(block, &block.id(host))).then_some(InteractionResult::SuccessServer);
            }
        };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let pos = target(&*host, level, event.pos);
        let block = level.block(&*host, pos)?;
        let id = block.id(&*host);
        if !takes_card(block, &id) {
            return None;
        }
        // `ItemConfigurationCard.useOn`: only on blocks the player may access.
        if !crate::security_tab::may_use(host, level, pos, event.player) {
            return Some(InteractionResult::Fail);
        }
        let entity = host.block_entity(level, pos)?;
        let data = entity.data(&*host)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            let card = Card { block: id.clone(), config: copy(&id, &data) };
            let mut stack = event.stack.clone();
            stack.set(&Raw, card.to_tag()).ok()?;
            set_hand(host, player, event.hand, stack);
            crate::configurator::actionbar(host, player, &text_with("configuration_card.mekanism.got", &name_key(&id)));
            fire(host, player, true);
            return Some(InteractionResult::SuccessServer);
        }
        let card = Card::of(event.stack)?;
        if !compatible(&id, &card.block) {
            crate::configurator::actionbar(host, player, "{\"translate\":\"configuration_card.mekanism.unequal\",\"color\":\"#FF383C\"}");
            return Some(InteractionResult::SuccessServer);
        }
        let uuid = event.player;
        let mut pasted = paste(&id, &data, &card.config, uuid);
        if id == crate::miner::ID {
            let range = level.height(&*host).map(|(min, height)| (min, min + height - 1));
            fit_miner(&mut pasted, range, crate::miner::max_radius());
        }
        if pasted != data {
            let _ = entity.replace(host, pasted);
        }
        crate::configurator::actionbar(host, player, &text_with("configuration_card.mekanism.set", &name_key(&card.block)));
        fire(host, player, false);
        Some(InteractionResult::SuccessServer)
    }

    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => {
                let player = host.player(event.player)?;
                return (player.entity().is_shift_key_down(&*host) == Some(true)).then_some(InteractionResult::SuccessServer);
            }
        };
        let player = host.player(event.player)?;
        if player.entity().is_shift_key_down(&*host) != Some(true) {
            return None;
        }
        let mut stack = event.stack.clone();
        stack.remove(&Raw);
        set_hand(host, player, event.hand, stack);
        crate::configurator::actionbar(host, player, "{\"translate\":\"configuration_card.mekanism.cleared\"}");
        Some(InteractionResult::SuccessServer)
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let key = r.item_key(ID);
    r.item_part(key, ConfigurationCard);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_carries_the_name_and_a_heaters_usage() {
        let id = "mekanism:resistive_heater";
        let mut styled = Compound::new();
        styled.insert("text".into(), Tag::String("Boiler".into()));
        styled.insert("color".into(), Tag::String("gold".into()));
        let mut data = Compound::new();
        data.insert("usage".into(), Tag::Int(700));
        // Formatted, and plain as in a card from before.
        for name in [Tag::Compound(styled), Tag::String("Boiler".into())] {
            data.insert(CUSTOM_NAME.into(), name.clone());
            let pasted = paste(id, &Compound::new(), &copy(id, &data), 1);
            assert_eq!(crate::heat::usage(&pasted), 700);
            assert_eq!(pasted.get(&CUSTOM_NAME.into()), Some(&name));
        }
        // A nameless block's card takes the name away.
        assert!(!paste(id, &data, &copy(id, &Compound::new()), 1).contains_key(&CUSTOM_NAME.into()));
    }

    #[test]
    fn the_messages_are_white_with_the_name_in_indigo() {
        let json: mod_api::serde_json::Value = mod_api::serde_json::from_str(&text_with("a.b", "block.c")).unwrap();
        assert!(json["color"].is_null());
        assert_eq!((json["with"][0]["translate"].as_str(), json["with"][0]["color"].as_str()), (Some("block.c"), Some("#559EFF")));
    }

    #[test]
    fn a_card_carries_filters_and_the_fluid_tanks_mode() {
        let id = "mekanism:qio_importer";
        let filter = |item: &str| crate::sorter_filters::SorterFilter { item: item.into(), ..crate::sorter_filters::SorterFilter::new(crate::filters::Mode::Item) };
        let mut data = Compound::new();
        crate::sorter_filters::write(&mut data, &[filter("{count:1,id:\"minecraft:stone\"}")]);
        let read = |data: &Compound| crate::sorter_filters::read(data);
        assert_eq!(read(&paste(id, &Compound::new(), &copy(id, &data), 1)), read(&data));
        // An old card's rows become filters.
        let mut old = Compound::new();
        crate::filters::write(&mut old, &[crate::filters::Filter { text: "minecraft:stone".into(), ..Default::default() }]);
        let pasted = paste(id, &data, &old, 1);
        assert_eq!(read(&pasted).iter().map(|f| f.item.clone()).collect::<Vec<_>>(), ["{count:1,id:\"minecraft:stone\"}"]);
        assert!(!pasted.contains_key(&"filter_config".into()));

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
        // A block that never had either set: the paste gives both their defaults back.
        let reset = paste("mekanism:crusher", &data, &Compound::new(), 1);
        assert_eq!((reset.len(), reset.contains_key(&"energy".into())), (1, true));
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
    fn a_pasted_miner_stays_in_the_level_and_its_radius() {
        let mut data = Compound::new();
        crate::miner::State { radius: 40, min_y: -64, max_y: 319, silk: true, ..Default::default() }.write(&mut data);
        fit_miner(&mut data, Some((0, 255)), 32);
        let s = crate::miner::State::read(&data);
        assert_eq!((s.radius, s.min_y, s.max_y, s.silk), (32, 0, 255, true));
        fit_miner(&mut data, Some((-64, 319)), 64);
        let s = crate::miner::State::read(&data);
        assert_eq!((s.radius, s.min_y, s.max_y), (32, 0, 255), "nothing grows");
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
        assert!(crate::frequencies::of(&paste(qio, &tuned, &Compound::new(), 7)).is_some(), "a card without one leaves it");
        assert!(crate::frequencies::of(&paste("mekanism:crusher", &tuned, &Compound::new(), 7)).is_some());
    }

    #[test]
    fn a_card_carries_a_logic_adapters_and_a_dashboards_settings() {
        for (id, key) in [(crate::fission::ADAPTER, "logic"), (crate::fusion::ADAPTER, "active_cooled"), ("mekanism:qio_dashboard", crate::qio::INTO_WINDOW)] {
            let mut data = Compound::new();
            data.insert(key.into(), Tag::Byte(1));
            data.insert("powered".into(), Tag::Byte(1));
            let card = copy(id, &data);
            assert_eq!((card.len(), card.contains_key(&key.into())), (1, true), "{id}");
            assert!(!paste(id, &data, &Compound::new(), 1).contains_key(&key.into()), "{id}");
        }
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
