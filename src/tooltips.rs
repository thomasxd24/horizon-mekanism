//! Mekanism's item tooltip lines (`MekanismDataComponents.registerTooltipAppenders`, the tier
//! enums' `TooltipProvider`s, `ItemTooltipUtils`): what a stack holds and what it is.
//!
//! Every block item whose drop keeps contents (`KEPT_PARTS`, from its loot table) shows them as
//! Mekanism's default components do: `Security: Public`, `Stored energy`, the chemicals and fluids
//! it holds (`No chemicals stored.` / `No fluid stored.` when empty), `Inventory: no`/`yes`. Energy
//! items show their charge out of their capacity; chemical items (jetpacks, scuba tank,
//! flamethrower) their chemical; energy cubes, fluid and chemical tanks and bins their tier's
//! capacity; bins what they store and whether locked; fluid tanks their bucket mode; upgrades their
//! type, maximum and description. A block with a description (`IHasDescription`) adds "Hold Left
//! Alt for a description." and, while the description key is held, shows it in place of the rest
//! (`shouldHideDetails`). Energy reads in FE as Mekanism shows it; held Shift shows it in full.
//!
//! An owned item names its owner, a linked one its frequency; machines with factories and the
//! factories name their recipe type; transmitters, induction cells and providers and the waste
//! barrel show their tier's or configured numbers; QIO drives how full they are.
//!
//! Adapted: a client knows the names of the players its Tab list has shown it; any other owner
//! reads as `<uuid>`, as Mekanism shows one it has no name for. An item linked to a public
//! frequency before its owner was saved with the link has no owner line.

use crate::generated::KEPT_PARTS;
use mod_api::item::item_tooltip::TooltipDisplay;
use mod_api::text::{TextContent, TextStyle};
use mod_api::{ClientHost, Compound, ItemStack, Tag, Text};
use std::collections::HashMap;
use std::sync::Mutex;

/// `MekanismKeyHandler.detailsKey` (left shift) and `descriptionKey` (left alt).
pub const DETAILS_KEY: &str = "details";
pub const DESCRIPTION_KEY: &str = "description";

/// `EnumColor`'s colours.
mod color {
    pub const DARK_GREEN: u32 = 0x59C15F;
    pub const DARK_AQUA: u32 = 0x00F3D0;
    pub const DARK_RED: u32 = 0xC9071F;
    pub const PURPLE: u32 = 0xA460D9;
    pub const ORANGE: u32 = 0xFFA160;
    pub const GRAY: u32 = 0xCFCFCF;
    pub const DARK_GRAY: u32 = 0x7A7A7A;
    pub const INDIGO: u32 = 0x559EFF;
    pub const BRIGHT_GREEN: u32 = 0x75FF89;
    pub const AQUA: u32 = 0x30FFF9;
    pub const RED: u32 = 0xFF383C;
    pub const PINK: u32 = 0xD55ECB;
    pub const YELLOW: u32 = 0xFFDD4F;
}

/// `BaseTier`'s text colours, basic to creative.
const TIER_COLORS: [(&str, u32); 5] = [("basic", 0x5FFFB8), ("advanced", 0xFF806A), ("elite", 0x4BF8FF), ("ultimate", 0xF787FF), ("creative", 0x585858)];

/// The upgrades (`MekanismUpgrades`): type, maximum installed and text colour.
const UPGRADES: [(&str, u32, u32); 8] = [
    ("speed", 8, color::RED),
    ("energy", 8, color::BRIGHT_GREEN),
    ("filter", 1, color::DARK_AQUA),
    ("chemical", 8, color::YELLOW),
    ("muffling", 1, color::INDIGO),
    ("anchor", 1, color::DARK_GREEN),
    ("stone_generator", 1, color::ORANGE),
    ("xp_containment", 1, color::BRIGHT_GREEN),
];

pub(crate) const ENERGY: u8 = 1;
pub(crate) const ITEMS: u8 = 2;
pub(crate) const CHEMICALS: u8 = 4;
pub(crate) const FLUIDS: u8 = 8;
pub(crate) const SECURITY: u8 = 16;
pub(crate) const UPGRADE_BITS: u8 = 32;

/// `BlockData.addDataToTooltip`'s own lines: what a boxed spawner spawns, a decorated pot's sides
/// (`PotDecorations.addToTooltip`: front, left, right, back), and a hive's bees and honey.
fn boxed_lines(host: &dyn ClientHost, block: &str, state: &Compound, data: Option<&Compound>, out: &mut Vec<Text>) {
    match block {
        "minecraft:spawner" | "minecraft:trial_spawner" => {
            if let Some(kind) = data.and_then(|d| spawned(block, d)) {
                let name = tr(host, &format!("entity.{}", kind.replacen(':', ".", 1)));
                out.push(line(host, "cardboard_box.mekanism.block_entity.spawn_type", color::INDIGO, &[Arg(name, color::GRAY)]));
            }
        }
        "minecraft:decorated_pot" => {
            let Some(sides) = data.and_then(pot_sides) else { return };
            out.push(Text::literal(""));
            out.push(line(host, "cardboard_box.mekanism.block_entity.decoration", color::INDIGO, &[]));
            for item in sides {
                let name = tr(host, &format!("item.{}", item.replacen(':', ".", 1)));
                out.push(line(host, "generic.mekanism.list", color::INDIGO, &[Arg(name, color::GRAY)]));
            }
        }
        "minecraft:beehive" | "minecraft:bee_nest" => {
            let gray = |key, n: usize, most: &str| line(host, key, 0xAA_AA_AA, &[Arg(n.to_string(), 0xAA_AA_AA), Arg(most.to_owned(), 0xAA_AA_AA)]);
            if let Some(Tag::List(bees)) = data.and_then(|d| d.get(&"bees".into())) {
                out.push(gray("container.beehive.bees", bees.len(), "3"));
            }
            if let Some(honey) = honey_level(state) {
                out.push(gray("container.beehive.honey", honey, "5"));
            }
        }
        _ => {}
    }
}

/// The entity type id in a (trial) spawner's next spawn.
fn spawned(block: &str, data: &Compound) -> Option<String> {
    let key = if block == "minecraft:spawner" { "SpawnData" } else { "spawn_data" };
    let Some(Tag::Compound(next)) = data.get(&key.into()) else { return None };
    let Some(Tag::Compound(entity)) = next.get(&"entity".into()) else { return None };
    match entity.get(&"id".into()) {
        Some(Tag::String(id)) => Some(id.to_string_lossy()),
        _ => None,
    }
}

/// A decorated pot's items front, left, right and back (saved back, left, right, front), a brick
/// where a side is plain; none for a pot of four bricks.
fn pot_sides(data: &Compound) -> Option<[String; 4]> {
    const BRICK: &str = "minecraft:brick";
    let Some(Tag::List(sherds)) = data.get(&"sherds".into()) else { return None };
    let side = |i: usize| match sherds.get(i) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => BRICK.to_owned(),
    };
    let sides = [3, 1, 2, 0].map(side);
    sides.iter().any(|s| s != BRICK).then_some(sides)
}

/// A packed hive state's `honey_level`.
fn honey_level(state: &Compound) -> Option<usize> {
    let Some(Tag::Compound(properties)) = state.get(&"Properties".into()) else { return None };
    match properties.get(&"honey_level".into()) {
        Some(Tag::String(v)) => v.to_string_lossy().parse().ok(),
        _ => None,
    }
}

/// What block item `id` can carry (`KEPT_PARTS`), as the bits above.
pub(crate) fn kept_parts(id: &str) -> u8 {
    KEPT_PARTS.iter().find(|(b, _)| *b == id).map_or(0, |(_, bits)| *bits)
}

/// A module's name (`ModuleData.getTranslationKey`).
fn module_name(host: &dyn ClientHost, d: &crate::modules::Def) -> String {
    tr(host, &format!("module.{}.{}", d.namespace(), d.path()))
}

/// A broken machine's installed upgrades, by kind (`speed`) in Mekanism's order: the saved counts,
/// or for an item from before 0.5.0 (which has none) the upgrades in its saved slots.
pub fn saved_upgrades(saved: &Compound) -> Vec<(&'static str, u32)> {
    if let Some(c) = crate::upgrade_install::Component::read(saved) {
        return UPGRADES.iter().map(|(k, ..)| (*k, c.count(&format!("mekanism:{k}")))).filter(|(_, n)| *n > 0).collect();
    }
    let Some(Tag::List(items)) = saved.get(&"items".into()) else { return Vec::new() };
    let mut counts = [0u32; UPGRADES.len()];
    for entry in items {
        let Tag::Compound(e) = entry else { continue };
        let Some(Tag::Compound(item)) = e.get(&"item".into()) else { continue };
        if !matches!(item.get(&"id".into()), Some(Tag::String(id)) if id.to_string_lossy() == "mekanism:upgrade") {
            continue;
        }
        let Some(Tag::Compound(components)) = item.get(&"components".into()) else { continue };
        let Some(Tag::String(kind)) = components.get(&"mekanism:upgrade_type".into()) else { continue };
        let kind = kind.to_string_lossy();
        let Some(i) = UPGRADES.iter().position(|(k, ..)| kind.strip_prefix("mekanism:") == Some(*k)) else { continue };
        let count = match item.get(&"count".into()) {
            Some(Tag::Int(n)) => (*n).max(0) as u32,
            Some(Tag::Byte(n)) => (*n).max(0) as u32,
            _ => 1,
        };
        counts[i] = (counts[i] + count).min(UPGRADES[i].1);
    }
    UPGRADES.iter().zip(counts).filter(|(_, n)| *n > 0).map(|((k, ..), n)| (*k, n)).collect()
}

pub(crate) fn styled(text: Text, rgb: u32) -> Text {
    let mut style = TextStyle::default();
    style.color = Some(format!("#{:06X}", rgb & 0xFF_FFFF));
    text.with_style(style)
}

/// One argument of a line, with its colour (`translateColored`'s `EnumColor` before it).
struct Arg(String, u32);

/// `ILangEntry.translateColored`: `key`'s text in `base`, each argument in its own colour.
fn line(host: &dyn ClientHost, key: &str, base: u32, args: &[Arg]) -> Text {
    let args: Vec<Text> = args.iter().map(|Arg(text, rgb)| styled(Text::literal(text.as_str()), *rgb)).collect();
    let template = host.translate(key).unwrap_or_else(|| key.to_owned());
    filled(&template, base, &args)
}

/// `template` in `base` with `args`, styled already, in its places.
fn filled(template: &str, base: u32, args: &[Text]) -> Text {
    let mut out = Text::literal("");
    let mut rest = template;
    let mut next = 0;
    while let Some(at) = rest.find('%') {
        let after = &rest[at + 1..];
        let (index, len) = if after.starts_with('s') {
            let i = next;
            next += 1;
            (Some(i), 1)
        } else if let Some(end) = after.find("$s") {
            match after[..end].parse::<usize>() {
                Ok(n) if n >= 1 => (Some(n - 1), end + 2),
                _ => (None, 0),
            }
        } else {
            (None, 0)
        };
        let Some(index) = index else {
            out = out.append(styled(Text::literal(&rest[..=at]), base));
            rest = after;
            continue;
        };
        if at > 0 {
            out = out.append(styled(Text::literal(&rest[..at]), base));
        }
        if let Some(arg) = args.get(index) {
            out = out.append(arg.clone());
        }
        rest = &after[len..];
    }
    if !rest.is_empty() {
        out = out.append(styled(Text::literal(rest), base));
    }
    out
}

fn tr(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
}

/// The id of `stack`'s item and its components.
fn id_and_components(host: &dyn ClientHost, stack: &ItemStack) -> Option<(String, Compound)> {
    let nbt = stack.to_nbt(host)?;
    let Some(Tag::String(id)) = nbt.get(&"id".into()) else { return None };
    let components = match nbt.get(&"components".into()) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    Some((id.to_string_lossy(), components))
}

pub(crate) fn name_of(host: &dyn ClientHost, id: &str) -> String {
    let key = id.replacen(':', ".", 1);
    host.translate(&format!("item.{key}")).or_else(|| host.translate(&format!("block.{key}"))).unwrap_or_else(|| id.to_owned())
}

fn chemical_name(host: &dyn ClientHost, id: &str) -> String {
    host.translate(&format!("chemical.{}", id.replacen(':', ".", 1))).unwrap_or_else(|| id.to_owned())
}

fn fluid_name(host: &dyn ClientHost, id: &str) -> String {
    let key = id.replacen(':', ".", 1);
    host.translate(&format!("fluid_type.{key}")).or_else(|| host.translate(&format!("block.{key}"))).unwrap_or_else(|| id.to_owned())
}

/// `UnitDisplayUtils.getEnergyDisplay`: compact unless `full` (Shift held).
fn energy(v: u64, full: bool) -> String {
    if full && v < i64::MAX as u64 { format!("{} FE", crate::mb_screen::format(v)) } else { crate::mb_screen::joules(v) }
}

/// The description key a block item shows (`IHasDescription`): its own, or its family's.
fn description_key(host: &dyn ClientHost, id: &str) -> Option<String> {
    if let Some(key) = item_description(id) {
        return Some(key.to_owned());
    }
    let (ns, name) = id.split_once(':')?;
    host.translate(&format!("block.{ns}.{name}"))?;
    let mut names = vec![name.to_owned()];
    let untiered = TIER_COLORS.iter().find_map(|(t, _)| name.strip_prefix(&format!("{t}_"))).unwrap_or(name);
    names.push(untiered.to_owned());
    for (suffix, family) in [
        ("_factory", "factory"),
        ("universal_cable", "cable"),
        ("mechanical_pipe", "pipe"),
        ("pressurized_tube", "tube"),
        ("logistical_transporter", "transporter"),
        ("thermodynamic_conductor", "conductor"),
        ("diversion_transporter", "diversion"),
        ("restrictive_transporter", "restrictive"),
        ("glow_panel", "glow_panel"),
    ] {
        if name.ends_with(suffix) {
            names.push(family.to_owned());
        }
    }
    if let Some(ore) = name.strip_prefix("deepslate_") {
        names.push(ore.to_owned());
    }
    names.into_iter().map(|n| format!("description.{ns}.{n}")).find(|k| host.translate(k).is_some())
}

/// The plain items with a description component (`ItemDictionary`, `ItemSeismicReader`).
fn item_description(id: &str) -> Option<&'static str> {
    match id {
        crate::readers::DICTIONARY => Some("description.mekanism.dictionary"),
        "mekanism:seismic_reader" => Some("description.mekanism.seismic_reader"),
        _ => None,
    }
}

/// Whether the key bound to Mekanism's mapping `id` is held (`MekKeyHandler.isKeyPressed`: the
/// key itself, as a key mapping isn't updated behind a screen, with the modifier it is bound to).
fn held(host: &dyn ClientHost, id: &str) -> bool {
    host.mod_key(crate::MOD_ID, id).is_some_and(|(key, needed)| modifiers_held(&key, needed.bits, host.modifiers().bits) && host.is_key_down(&key))
}

/// Shift, control and alt among a binding's modifier bits.
const MODIFIERS: u32 = 7;

/// `KeyModifier.isActive` in a screen: the bound modifier is down, or none is for a binding
/// without one. A key that is itself a modifier (`isKeyCodeModifier`) needs neither.
fn modifiers_held(key: &str, needed: u32, down: u32) -> bool {
    let (needed, down) = (needed & MODIFIERS, down & MODIFIERS);
    [".shift", ".control", ".alt"].iter().any(|k| key.ends_with(k)) || if needed == 0 { down == 0 } else { down & needed == needed }
}

/// The bound key's name, as `getTranslatedKeyMessage` gives it (`KeyModifier.getCombinedName`).
fn key_name(host: &dyn ClientHost, id: &str, default: &str) -> String {
    let (key, needed) = host.mod_key(crate::MOD_ID, id).map_or_else(|| (default.to_owned(), 0), |(k, m)| (k, m.bits));
    combined_name(host.translate(&key).unwrap_or(key), needed)
}

/// `name` with the binding's modifiers before it.
fn combined_name(name: String, needed: u32) -> String {
    [(1, "SHIFT"), (4, "ALT"), (2, "CTRL")].iter().filter(|(bit, _)| needed & bit != 0).fold(name, |name, (_, modifier)| format!("{modifier} + {name}"))
}

fn tier_color(name: &str) -> u32 {
    TIER_COLORS.iter().find(|(t, _)| name.starts_with(&format!("{t}_"))).map_or(color::GRAY, |(_, c)| *c)
}

/// The names of the players this client has seen (`MekanismClient.clientUUIDMap`).
static NAMES: Mutex<Option<HashMap<u128, String>>> = Mutex::new(None);

/// `OwnerDisplay.getOwnerName` on a client: the player's name, or `<uuid>` when not known.
fn owner_name(host: &dyn ClientHost, owner: u128) -> String {
    let mut guard = NAMES.lock().unwrap();
    let names = guard.get_or_insert_with(HashMap::new);
    if !names.contains_key(&owner)
        && host.local_player().is_some()
        && let Some(list) = host.client_session().client_tab_list()
    {
        names.extend(list.entries.into_iter().map(|e| (e.uuid, e.name)));
    }
    names.get(&owner).cloned().unwrap_or_else(|| format!("<{}>", uuid_text(owner)))
}

/// `UUID.toString`.
pub(crate) fn uuid_text(id: u128) -> String {
    let h = format!("{id:032x}");
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// `ISecurityUtils.moreRestrictive`: public, then trusted, then private (modes 0, 2 and 1).
fn more_restrictive(base: usize, other: usize) -> bool {
    let rank = |mode: usize| [0, 2, 1][mode.min(2)];
    rank(other) > rank(base)
}

/// OWNER, then SECURITY: `owned` when the owner may show, `secured` when the item has a security
/// mode to show.
fn security_lines(host: &dyn ClientHost, saved: &Compound, owned: bool, secured: bool) -> Vec<Text> {
    let mut out = Vec::new();
    let security = crate::personal::Security::read(saved);
    if let Some(owner) = security.owner.filter(|_| owned) {
        let mine = host.local_player().is_some_and(|p| p.uuid() == owner);
        let rgb = if mine { color::BRIGHT_GREEN } else { color::RED };
        out.push(line(host, "owner.mekanism.format", color::DARK_GRAY, &[Arg(owner_name(host, owner), rgb)]));
    }
    if secured {
        let (mut mode, mut overridden) = (security.mode, false);
        if !crate::security_tab::client_protection() {
            mode = 0;
        } else if let Some(desk) = security.owner.and_then(crate::security_tab::client_frequency).filter(|f| f.overridden)
            && more_restrictive(mode, desk.mode)
        {
            (mode, overridden) = (desk.mode, true);
        }
        out.push(line(host, "tooltip.mekanism.security", color::GRAY, &[Arg(tr(host, MODE_KEYS[mode.min(2)]), color::GRAY)]));
        if overridden {
            out.push(styled(Text::literal(tr(host, "security.mekanism.overridden")), color::RED));
        }
    }
    out
}

/// `SecurityMode`'s names, by the saved mode.
const MODE_KEYS: [&str; 3] = ["security.mekanism.public", "security.mekanism.private", "security.mekanism.trusted"];

/// `FrequencyAware.TOOLTIP_PROVIDER`: a block's saved frequency, or the one a portable
/// teleporter or QIO dashboard is linked to.
fn frequency_lines(host: &dyn ClientHost, id: &str, components: &Compound, saved: &Compound) -> Vec<Text> {
    let link = match id {
        crate::portable_teleporter::ID => Some(crate::teleporter::LINK),
        crate::portable_qio::ID => Some(crate::portable_qio::LINK),
        _ => None,
    };
    let key = match link.map(|l| components.get(&l.into())) {
        Some(Some(Tag::String(s))) => s.to_string_lossy().strip_prefix("named|").and_then(crate::entangloporter::Key::decode),
        Some(_) => None,
        None => crate::frequencies::of(saved),
    };
    let Some(key) = key else { return Vec::new() };
    let owner = key.owner.or_else(|| crate::freq_select::saved_maker(saved, &key));
    let mode = match (key.owner, key.trusted) {
        (None, _) => 0,
        (Some(_), true) => 2,
        (Some(_), false) => 1,
    };
    let mut out = vec![line(host, "frequency.mekanism.format", color::INDIGO, &[Arg(key.name, color::GRAY)])];
    if let Some(owner) = owner {
        out.push(line(host, "owner.mekanism.format", color::INDIGO, &[Arg(owner_name(host, owner), color::GRAY)]));
    }
    out.push(line(host, "tooltip.mekanism.mode", color::INDIGO, &[Arg(tr(host, MODE_KEYS[mode]), color::GRAY)]));
    out
}

/// The recipe type (`FactoryType`) of a factory, or of a machine that has factories.
fn factory_type(name: &str) -> Option<&str> {
    const MACHINES: [(&str, &str); 9] = [
        ("energized_smelter", "smelting"),
        ("enrichment_chamber", "enriching"),
        ("crusher", "crushing"),
        ("osmium_compressor", "compressing"),
        ("combiner", "combining"),
        ("purification_chamber", "purifying"),
        ("chemical_injection_chamber", "injecting"),
        ("metallurgic_infuser", "infusing"),
        ("precision_sawmill", "sawing"),
    ];
    match name.strip_suffix("_factory") {
        Some(tiered) => tiered.split_once('_').map(|(_, kind)| kind),
        None => MACHINES.iter().find(|(m, _)| *m == name).map(|(_, kind)| *kind),
    }
}

/// `Double.toString` of `UnitDisplayUtils.roundDecimals`: cut to two decimals, at least one shown.
fn two_decimals(v: f64) -> String {
    format!("{:?}", (v * 100.0).trunc() / 100.0)
}

/// The transmitters' and induction cells' and providers' lines (`CableTier`, `ConductorTier`,
/// `PipeTier`, `TubeTier`, `TransporterTier`, `SpecializedTransporter`, `InductionProviderTier`,
/// `InductionCellTier`).
fn tier_lines(host: &dyn ClientHost, name: &str, full: bool) -> Vec<Text> {
    use crate::config::tiers;
    // The restrictive and diversion transporters move as a basic one does.
    let (tier, kind) = match name {
        "restrictive_transporter" | "diversion_transporter" => (0, "logistical_transporter"),
        _ => {
            let Some((tier, kind)) = name.split_once('_') else { return Vec::new() };
            let Some(tier) = TIER_COLORS[..4].iter().position(|(t, _)| *t == tier) else { return Vec::new() };
            (tier, kind)
        }
    };
    let stat = |key: &str, value: String| line(host, key, color::INDIGO, &[Arg(value, color::GRAY)]);
    let number = |v: i64| crate::mb_screen::format(v.max(0) as u64);
    let joules = |v: i64| energy(v.max(0) as u64, full);
    let moves = |key: &str, by: &str| line(host, key, color::GRAY, &[Arg(tr(host, by), color::PURPLE)]);
    let (mut out, what) = match kind {
        "universal_cable" => (
            vec![stat("capacity.mekanism.per_tick", joules(tiers::CABLE_CAPACITY[tier].get()))],
            vec![line(
                host,
                "generic.mekanism.transfer",
                color::GRAY,
                &[Arg(tr(host, "energy.mekanism.forge.short"), color::GRAY), Arg(tr(host, "constants.mekanism.forge"), color::PURPLE)],
            )],
        ),
        "thermodynamic_conductor" => (
            vec![
                stat("transmitter.mekanism.conduction", format!("{:?}", tiers::CONDUCTOR_INVERSE_CONDUCTION[tier].get())),
                stat("transmitter.mekanism.insulation", format!("{:?}", tiers::CONDUCTOR_INSULATION[tier].get())),
                stat("transmitter.mekanism.heat_capacity", format!("{:?}", tiers::CONDUCTOR_HEAT_CAPACITY[tier].get())),
            ],
            vec![moves("transmitter.mekanism.heat", "constants.mekanism.mod_name")],
        ),
        "mechanical_pipe" => (
            vec![
                stat("capacity.mekanism.mb.per_tick", number(tiers::PIPE_CAPACITY[tier].get())),
                stat("transmitter.mekanism.pump_rate.mb", number(tiers::PIPE_PULL[tier].get())),
            ],
            vec![moves("transmitter.mekanism.fluids", "constants.mekanism.forge")],
        ),
        "pressurized_tube" => (
            vec![
                stat("capacity.mekanism.mb.per_tick", number(tiers::TUBE_CAPACITY[tier].get())),
                stat("transmitter.mekanism.pump_rate.mb", number(tiers::TUBE_PULL[tier].get())),
            ],
            vec![moves("transmitter.mekanism.chemicals", "constants.mekanism.mod_name")],
        ),
        "logistical_transporter" => {
            // The level's ticks a second (`TickRateManager.MIN_TICKRATE` at least).
            let rate = host.tick_rate().map_or(20.0, |t| f64::from(t.tick_rate)).max(1.0);
            (
                vec![
                    stat("transmitter.mekanism.speed", two_decimals(tiers::TRANSPORTER_SPEED[tier].get() as f64 * rate / 100.0)),
                    stat("transmitter.mekanism.pump_rate", two_decimals(tiers::TRANSPORTER_PULL[tier].get() as f64 * rate / 10.0)),
                ],
                vec![moves("transmitter.mekanism.items", "transmitter.mekanism.universal"), moves("transmitter.mekanism.blocks", "transmitter.mekanism.universal")],
            )
        }
        "induction_provider" => {
            let output = joules(tiers::INDUCTION_PROVIDER_OUTPUT[tier].get());
            return vec![line(host, "matrix.mekanism.induction_port.output_rate", tier_color(name), &[Arg(output, color::GRAY)])];
        }
        "induction_cell" => {
            let capacity = joules(tiers::INDUCTION_CELL_CAPACITY[tier].get());
            return vec![line(host, "capacity.mekanism.generic", tier_color(name), &[Arg(capacity, color::GRAY)])];
        }
        _ => return Vec::new(),
    };
    out.push(Text::literal(""));
    out.push(styled(Text::literal(tr(host, "transmitter.mekanism.capable_of_transferring")), color::DARK_GRAY));
    out.extend(what);
    match name {
        "restrictive_transporter" => out.push(styled(Text::literal(tr(host, "description.mekanism.restrictive")), color::DARK_RED)),
        "diversion_transporter" => out.push(styled(Text::literal(tr(host, "description.mekanism.diversion")), color::DARK_RED)),
        _ => {}
    }
    out
}

/// `amount / ticks` as the waste barrel shows it: cut to four decimals, then written as
/// `NumberFormat` does, with three at most and no trailing zeros.
fn decay_rate(amount: i64, ticks: i64) -> String {
    let cut = (amount as f64 / ticks.max(1) as f64 * 10_000.0).trunc() / 10_000.0;
    let text = format!("{cut:.3}");
    let (whole, rest) = text.split_once('.').unwrap_or((&text, ""));
    let whole = whole.parse::<u64>().map_or_else(|_| whole.to_owned(), crate::mb_screen::format);
    match rest.trim_end_matches('0') {
        "" => whole,
        rest => format!("{whole}.{rest}"),
    }
}

/// WASTE_DECAY: the radioactive waste barrel's capacity and how fast it decays.
fn waste_barrel_lines(host: &dyn ClientHost) -> Vec<Text> {
    let number = |v: i64| crate::mb_screen::format(v.max(0) as u64);
    let set = crate::server_config::get();
    let (ticks, amount) = (i64::from(set.waste_barrel_process_ticks), set.waste_barrel_decay_amount as i64);
    let mut out = vec![line(host, "capacity.mekanism.mb", color::INDIGO, &[Arg(crate::mb_screen::format(crate::waste_barrel::capacity()), color::GRAY)])];
    let rate = if amount == 0 || ticks == 1 { number(amount) } else { decay_rate(amount, ticks) };
    out.push(line(host, "waste_barrel.mekanism.decay_rate", color::INDIGO, &[Arg(rate, color::GRAY)]));
    if amount != 0 && ticks != 1 {
        out.push(line(host, "waste_barrel.mekanism.decay_rate.actual", color::INDIGO, &[Arg(number(amount), color::GRAY), Arg(number(ticks), color::GRAY)]));
    }
    out
}

/// The gauge dropper's one line: its chemical, its fluid, or that it is empty.
fn dropper_line(host: &dyn ClientHost, stack: &ItemStack) -> Text {
    let (key, stored) = if let Some((chemical, n)) = crate::dropper::held(stack) {
        ("gui.mekanism.chemical", stored_mb(host, chemical_name(host, &chemical), Some(n), color::ORANGE))
    } else if let Some((fluid, n)) = crate::dropper::fluid_held(stack) {
        ("gui.mekanism.liquid", stored_mb(host, fluid_name(host, &fluid), Some(u64::from(n)), color::PINK))
    } else {
        return styled(Text::literal(tr(host, "gui.mekanism.empty")), color::DARK_RED);
    };
    let template = tr(host, key);
    let (before, after) = template.split_once("%1$s").or_else(|| template.split_once("%s")).unwrap_or((&template, ""));
    Text::literal("").append(styled(Text::literal(before), color::YELLOW)).append(stored).append(styled(Text::literal(after), color::YELLOW))
}

fn stored_mb(host: &dyn ClientHost, name: String, amount: Option<u64>, rgb: u32) -> Text {
    match amount {
        Some(a) => line(host, "generic.mekanism.stored.mb", rgb, &[Arg(name, rgb), Arg(crate::mb_screen::format(a), color::GRAY)]),
        None => line(host, "generic.mekanism.stored", rgb, &[Arg(name, rgb), Arg(tr(host, "gui.mekanism.infinite"), color::GRAY)]),
    }
}

/// The lines Mekanism adds for a stack, by where they go.
#[derive(Default)]
struct Groups {
    /// Right under the name: the owner and security (`registerComponentAppenderBeforeAll`).
    top: Vec<Text>,
    /// Before the attribute modifiers.
    details: Vec<Text>,
    /// After all components: the description (`registerComponentAppenderAfterAll`).
    last: Vec<Text>,
}

/// The component Mekanism shows a transmitter's, cell's or provider's lines for.
fn tier_component(name: &str) -> &'static str {
    match name {
        "restrictive_transporter" | "diversion_transporter" => "specialized_transporter",
        _ if name.ends_with("_universal_cable") => "tier/cable",
        _ if name.ends_with("_thermodynamic_conductor") => "tier/conductor",
        _ if name.ends_with("_mechanical_pipe") => "tier/pipe",
        _ if name.ends_with("_pressurized_tube") => "tier/tube",
        _ if name.ends_with("_logistical_transporter") => "tier/transporter",
        _ if name.ends_with("_induction_provider") => "tier/induction_provider",
        _ => "tier/induction_cell",
    }
}

/// The component a mode item keeps its mode in.
fn mode_component(id: &str) -> &'static str {
    match id {
        "mekanism:configurator" => "configurator_mode",
        "mekanism:atomic_disassembler" => "disassembler_mode",
        "mekanism:electric_bow" => "electric_bow_mode",
        "mekanism:flamethrower" => "flamethrower_mode",
        "mekanism:free_runners" | "mekanism:free_runners_armored" => "free_runner_mode",
        "mekanism:jetpack" | "mekanism:jetpack_armored" => "jetpack_mode",
        _ => "scuba_tank_mode",
    }
}

/// The lines Mekanism adds for `stack`, without those of components `display` hides
/// (`ItemTooltipUtils.createSimpleAppender`).
fn lines(host: &dyn ClientHost, stack: &ItemStack, display: &TooltipDisplay<'_>) -> Groups {
    let mut groups = Groups::default();
    let shows = |component: &str| display.shows(&format!("mekanism:{component}"));
    let Some((id, components)) = id_and_components(host, stack) else { return groups };
    if !id.starts_with("mekanism") {
        return groups;
    }
    let name = id.split_once(':').map_or(id.as_str(), |(_, n)| n).to_owned();
    let mut out = Vec::new();
    let description = if shows("description") { description_key(host, &id) } else { None };
    if let Some(key) = &description
        && held(host, DESCRIPTION_KEY)
    {
        // `shouldHideDetails`: the description alone.
        groups.last.push(Text::literal(tr(host, key)));
        return groups;
    }
    // `shouldDisplayDetails` goes by the details key; `EnergyDisplay` by Shift itself.
    let details = held(host, DETAILS_KEY);
    let full = ["key.keyboard.left.shift", "key.keyboard.right.shift"].iter().any(|k| host.is_key_down(k));
    let kept = kept_parts(&id);
    let saved = match components.get(&crate::keep::COMPONENT.into()) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    // OWNER and SECURITY, before all; then the frequencies. The robit's item is no block's, but
    // has a security mode (`ItemRobit`).
    let secured = (kept & SECURITY != 0 && id != crate::security::ID) || id == ROBIT;
    groups.top = security_lines(host, &saved, shows("owner"), secured && shows("security"));
    if id == ROBIT {
        // ROBIT_NAME and ROBIT_SKIN, before the owner.
        let robit = robit_lines(host, &components, shows("robit_name"), shows("robit_skin"));
        groups.top.splice(0..0, robit);
    }
    if shows(frequency_component(&id)) {
        out.extend(frequency_lines(host, &id, &components, &saved));
    }
    // MODULE_CONTAINER: what a Meka-Tool or MekaSuit piece has installed.
    if shows("module_container") && crate::modules::Kind::ALL.iter().any(|k| k.item_id() == id) {
        let installed = crate::modules::Container::of(stack);
        if !details {
            let key = key_name(host, DETAILS_KEY, "key.keyboard.left.shift");
            out.push(line(host, "tooltip.mekanism.hold_for_modules", color::GRAY, &[Arg(key, color::INDIGO)]));
        } else if installed.modules.is_empty() {
            out.push(styled(Text::literal(tr(host, "module.mekanism.installed.none")), color::DARK_RED));
        } else {
            out.push(styled(Text::literal(tr(host, "module.mekanism.installed.list")), color::BRIGHT_GREEN));
            for m in &installed.modules {
                let Some(d) = m.def() else { continue };
                let module = module_name(host, d);
                out.push(if m.amount > 1 {
                    let amount = tr(host, "generic.mekanism.fraction").replace("%1$s", &m.amount.to_string()).replace("%2$s", &d.max.to_string());
                    line(host, "generic.mekanism.transfer", color::GRAY, &[Arg(module, color::GRAY), Arg(amount, color::GRAY)])
                } else {
                    line(host, "generic.mekanism.list", color::GRAY, &[Arg(module, color::GRAY)])
                });
            }
        }
    }
    // MODULE_TYPE: a module item.
    // Read from the stack's components as the client sees them (`stack.get` answers nothing
    // for a creative tab's stack there).
    let module_type = match components.get(&crate::modules::MODULE_TYPE.into()) {
        Some(Tag::String(m)) if id == "mekanism:module" && shows("module_type") => Some(m.to_string_lossy()),
        _ => None,
    };
    if let Some(d) = module_type.and_then(|m| crate::modules::def_of(&m)) {
        out.push(line(host, "tooltip.mekanism.module.type", color::PURPLE, &[Arg(module_name(host, d), color::DARK_AQUA)]));
        out.push(line(host, "module.mekanism.stackable", color::GRAY, &[Arg(d.max.to_string(), color::AQUA)]));
        out.push(Text::literal(tr(host, &format!("description.{}.{}", d.namespace(), d.path()))));
        if details {
            out.push(styled(Text::literal(tr(host, "module.mekanism.supported")), color::BRIGHT_GREEN));
            for k in crate::modules::Kind::ALL.iter().filter(|k| d.fits(**k)) {
                out.push(line(host, "generic.mekanism.list", color::GRAY, &[Arg(name_of(host, k.item_id()), color::GRAY)]));
            }
            let conflicting: Vec<_> = crate::modules::MODULES.iter().filter(|o| o.id != d.id && o.exclusive & d.exclusive != 0).collect();
            if !conflicting.is_empty() {
                out.push(styled(Text::literal(tr(host, "module.mekanism.conflicting")), color::RED));
                for o in conflicting {
                    out.push(line(host, "generic.mekanism.list", color::GRAY, &[Arg(module_name(host, o), color::GRAY)]));
                }
            }
        } else {
            let key = key_name(host, DETAILS_KEY, "key.keyboard.left.shift");
            out.push(line(host, "tooltip.mekanism.hold_for_supported_items", color::GRAY, &[Arg(key, color::INDIGO)]));
        }
    }
    // UPGRADES: what a broken machine had installed.
    if kept & UPGRADE_BITS != 0 && shows("upgrades") {
        let upgrades = saved_upgrades(&saved);
        if !upgrades.is_empty() {
            out.push(styled(Text::literal(tr(host, "tooltip.mekanism.upgrade.installed.list")), color::ORANGE));
            for (kind, n) in upgrades {
                let Some((_, max, rgb)) = UPGRADES.iter().find(|(k, ..)| *k == kind) else { continue };
                let upgrade = tr(host, &format!("upgrade.mekanism.{kind}"));
                // `UpgradeDisplay`: a level for the kinds that stack.
                out.push(if *max > 1 {
                    line(host, "upgrade.mekanism.display.level", *rgb, &[Arg(upgrade, *rgb), Arg(n.to_string(), color::GRAY)])
                } else {
                    line(host, "generic.mekanism.list", *rgb, &[Arg(upgrade, *rgb)])
                });
            }
        }
    }
    // UPGRADE_TYPE.
    if shows("upgrade_type")
        && let Some(kind) = crate::machines::upgrade_type(host, stack).and_then(|k| k.strip_prefix("mekanism:").map(str::to_owned))
        && let Some((_, max, rgb)) = UPGRADES.iter().find(|(n, ..)| *n == kind)
    {
        out.push(line(host, "tooltip.mekanism.upgrade.type", color::PURPLE, &[Arg(tr(host, &format!("upgrade.mekanism.{kind}")), *rgb)]));
        out.push(line(host, "tooltip.mekanism.upgrade.max_installed", color::GRAY, &[Arg(max.to_string(), color::AQUA)]));
        out.push(Text::literal(tr(host, &format!("upgrade.mekanism.{kind}.description"))));
    }
    // DRIVE_METADATA.
    if shows("drive_metadata")
        && let Some((_, size, types)) = crate::qio::DRIVES.iter().find(|(d, ..)| *d == id)
    {
        let contents = crate::qio::Contents::read(components.get(&crate::qio::CONTENTS.into()));
        let number = crate::mb_screen::format;
        out.push(line(host, "qio.mekanism.items_detail", color::GRAY, &[Arg(number(contents.total()), color::INDIGO), Arg(number(*size), color::GRAY)]));
        out.push(line(host, "qio.mekanism.types_detail", color::GRAY, &[Arg(number(contents.0.len() as u64), color::INDIGO), Arg(number(*types as u64), color::GRAY)]));
    }
    if id.starts_with("mekanism:") {
        // FACTORY_TYPE.
        if let Some(kind) = factory_type(&name).filter(|_| shows("factory_type")) {
            out.push(line(host, "factory.mekanism.type", color::INDIGO, &[Arg(tr(host, &format!("factory.mekanism.{kind}")), color::GRAY)]));
        }
        // CABLE_TIER to INDUCTION_CELL_TIER.
        if shows(tier_component(&name)) {
            out.extend(tier_lines(host, &name, full));
        }
    }
    // ATTACHED_ENERGY, then ENERGY_CUBE_TIER.
    let gear = crate::energy_items::capacity_of(stack).is_some();
    let capacity = crate::energy_items::full_capacity(stack, &id).map(|c| c.max(0) as u64);
    let stored = crate::energy_items::stored(stack).map(|v| v as u64);
    if kept & ENERGY != 0 || gear {
        let have = stored.unwrap_or(0);
        let shown = match capacity.filter(|_| have < i64::MAX as u64) {
            Some(c) => tr(host, "generic.mekanism.fraction").replace("%1$s", &energy(have, full)).replace("%2$s", &energy(c, full)),
            None => energy(have, full),
        };
        if shows("energy") {
            out.push(line(host, "tooltip.mekanism.stored_energy", color::BRIGHT_GREEN, &[Arg(shown, color::GRAY)]));
        }
        if name.ends_with("_energy_cube")
            && shows("tier/energy_cube")
            && let Some(c) = capacity
        {
            out.push(line(host, "capacity.mekanism.generic", tier_color(&name), &[Arg(energy(c, full), color::GRAY)]));
        }
    }
    // WASTE_DECAY.
    if id == "mekanism:radioactive_waste_barrel" && shows("waste_decay") {
        out.extend(waste_barrel_lines(host));
    }
    // ATTACHED_CHEMICALS, then CHEMICAL_TANK_TIER.
    if id == "mekanism:gauge_dropper" {
        let fluid = crate::dropper::held(stack).is_none() && crate::dropper::fluid_held(stack).is_some();
        if shows(if fluid { "fluids" } else { "chemicals" }) {
            out.push(dropper_line(host, stack));
        }
    } else if let Some(h) = crate::chem_items::holds(stack) {
        let creative = h.store == crate::chem_items::Store::Creative;
        match crate::chem_items::contents(stack) {
            _ if !shows("chemicals") => {}
            Some((chem, amount)) => out.push(stored_mb(host, chemical_name(host, &chem), (!creative).then_some(amount), color::ORANGE)),
            None => match h.chemical {
                Some(chem) => out.push(stored_mb(host, chemical_name(host, chem), Some(0), color::ORANGE)),
                None => out.push(styled(Text::literal(tr(host, "tooltip.mekanism.no_chemical")), color::DARK_RED)),
            },
        }
        if name.ends_with("_chemical_tank") && shows("tier/chemical_tank") {
            out.push(capacity_line(host, &name, creative, h.capacity, "capacity.mekanism.mb"));
        }
    } else if kept & CHEMICALS != 0 && shows("chemicals") {
        let tanks: Vec<_> = crate::tanks::read_chemicals(&saved, &[u64::MAX; 8]).into_iter().filter_map(|t| t.chemical.filter(|_| t.amount > 0).map(|c| (c, t.amount))).collect();
        stored_list(host, &mut out, tanks.into_iter().map(|(c, a)| (chemical_name(host, &c), a)).collect(), "tooltip.mekanism.no_chemical", "tooltip.mekanism.stored.chemical", color::ORANGE, kept & FLUIDS != 0);
    }
    // ATTACHED_FLUIDS, then FLUID_TANK_TIER.
    if !shows("fluids") {
        if let Some((cap, creative)) = crate::fluid_tank_item::tank_info(stack.item()).filter(|_| shows("tier/fluid_tank")) {
            out.push(capacity_line(host, &name, creative, u64::from(cap), "capacity.mekanism.mb"));
        }
    } else if id == crate::liquifier::CANTEEN {
        out.push(stored_mb(host, fluid_name(host, crate::liquifier::PASTE), Some(u64::from(crate::liquifier::paste_in(stack))), color::PINK));
    } else if id == "mekanism:mekasuit_helmet" && crate::modules::Container::of(stack).get("mekanism:nutritional_injection_unit").is_some() {
        out.push(match crate::liquifier::paste_in(stack) {
            0 => styled(Text::literal(tr(host, "tooltip.mekanism.no_fluid")), color::DARK_RED),
            n => stored_mb(host, fluid_name(host, crate::liquifier::PASTE), Some(u64::from(n)), color::PINK),
        });
    } else if kept & FLUIDS != 0 {
        let tanks: Vec<_> = crate::tanks::read_fluids(&saved, &[u32::MAX; 8]).into_iter().filter_map(|t| t.fluid.filter(|_| t.amount > 0).map(|f| (f, u64::from(t.amount)))).collect();
        if let Some((cap, creative)) = crate::fluid_tank_item::tank_info(stack.item()) {
            match tanks.first() {
                Some((f, a)) => out.push(stored_mb(host, fluid_name(host, f), (!creative).then_some(*a), color::PINK)),
                None => out.push(styled(Text::literal(tr(host, "tooltip.mekanism.no_fluid")), color::DARK_RED)),
            }
            if shows("tier/fluid_tank") {
                out.push(capacity_line(host, &name, creative, u64::from(cap), "capacity.mekanism.mb"));
            }
        } else {
            stored_list(host, &mut out, tanks.into_iter().map(|(f, a)| (fluid_name(host, &f), a)).collect(), "tooltip.mekanism.no_fluid", "tooltip.mekanism.stored.fluid", color::PINK, kept & CHEMICALS != 0);
        }
    }
    // LOCK, ATTACHED_ITEMS, BIN_TIER.
    if let Some(capacity) = crate::bins::item_capacity(stack.item()) {
        let contents = match components.get(&crate::bins::CONTENTS.into()) {
            Some(Tag::Compound(c)) => Some(c.clone()),
            _ => None,
        };
        let item = contents.as_ref().and_then(|c| match c.get(&"item".into()) {
            Some(Tag::Compound(i)) => match i.get(&"id".into()) {
                Some(Tag::String(s)) => Some(s.to_string_lossy()),
                _ => None,
            },
            _ => None,
        });
        let count = contents.as_ref().and_then(|c| match c.get(&"count".into()) {
            Some(Tag::Long(v)) => Some((*v).max(0) as u64),
            _ => None,
        });
        let locked = contents.as_ref().is_some_and(|c| matches!(c.get(&"locked".into()), Some(Tag::Byte(1))));
        if let (true, Some(item)) = (locked && shows("lock"), &item) {
            out.push(line(host, "tooltip.mekanism.locked", color::AQUA, &[Arg(name_of(host, item), color::GRAY)]));
        }
        match (item, count) {
            _ if !shows("items") => {}
            (Some(item), Some(count)) if count > 0 => {
                out.push(line(host, "gui.mekanism.storing", color::BRIGHT_GREEN, &[Arg(name_of(host, &item), color::GRAY)]));
                let amount = if capacity.is_none() { tr(host, "gui.mekanism.infinite") } else { crate::mb_screen::format(count) };
                out.push(line(host, "tooltip.mekanism.item_amount", color::PURPLE, &[Arg(amount, color::GRAY)]));
            }
            _ => out.push(styled(Text::literal(tr(host, "gui.mekanism.empty")), color::DARK_RED)),
        }
        if shows("tier/bin") {
            out.push(capacity_line(host, &name, capacity.is_none(), capacity.unwrap_or(0), "capacity.mekanism.items"));
        }
    } else if kept & ITEMS != 0 && shows("items") {
        let has = matches!(saved.get(&"items".into()), Some(Tag::List(l)) if !l.is_empty());
        let (key, rgb) = if has { ("boolean.mekanism.yes", color::BRIGHT_GREEN) } else { ("boolean.mekanism.no", color::RED) };
        out.push(line(host, "tooltip.mekanism.inventory", color::AQUA, &[Arg(tr(host, key), rgb)]));
    }
    // BUCKET_MODE.
    if crate::fluid_tank_item::tank_info(stack.item()).is_some() && shows("bucket_mode") {
        let on = crate::fluid_tank_item::bucket_mode(stack);
        let (key, rgb) = if on { ("boolean.mekanism.yes", color::BRIGHT_GREEN) } else { ("boolean.mekanism.no", color::RED) };
        out.push(line(host, "tooltip.mekanism.bucket_mode", color::INDIGO, &[Arg(tr(host, key), rgb)]));
    }
    // BLOCK_DATA (`BlockData.addToTooltip`): whether a cardboard box holds a block, and which.
    if id == crate::cardboard::ID && shows("block_data") {
        let packed = crate::cardboard::held(stack);
        let entity = packed.as_ref().and_then(crate::cardboard::entity_id);
        let held = packed.and_then(|c| crate::cardboard::unpack(&c));
        let (key, rgb) = if held.is_some() { ("boolean.mekanism.yes", color::BRIGHT_GREEN) } else { ("boolean.mekanism.no", color::RED) };
        out.push(line(host, "cardboard_box.mekanism.block_data", color::INDIGO, &[Arg(tr(host, key), rgb)]));
        if let Some((state, data, _)) = held {
            let block = crate::cardboard::state_id(&state).unwrap_or_default();
            out.push(line(host, "cardboard_box.mekanism.block", color::INDIGO, &[Arg(tr(host, &crate::config_card::name_key(&block)), color::GRAY)]));
            if entity.is_some() || data.is_some() {
                let kind = entity.unwrap_or_else(|| tr(host, "tooltip.mekanism.unknown"));
                out.push(line(host, "cardboard_box.mekanism.block_entity", color::INDIGO, &[Arg(kind, color::GRAY)]));
            }
            boxed_lines(host, &block, &state, data.as_ref(), &mut out);
        }
    }
    // CONFIGURATION_DATA (`ConfigurationData.addToTooltip`): the block the card copied, or none.
    if id == "mekanism:configuration_card" && shows("configuration_data") {
        let name = crate::config_card::Card::of(stack).map_or_else(|| tr(host, "gui.mekanism.none"), |c| tr(host, &crate::config_card::name_key(&c.block)));
        out.push(line(host, "configuration_card.mekanism.has_data", color::GRAY, &[Arg(name, color::INDIGO)]));
    }
    // CONFIGURATOR_MODE, DISASSEMBLER_MODE, ELECTRIC_BOW_MODE, FLAMETHROWER_MODE,
    // FREE_RUNNER_MODE, JETPACK_MODE, SCUBA_TANK_MODE: the item's mode.
    if shows(mode_component(&id)) {
        out.extend(mode_lines(host, &id, &components));
    }
    groups.details = out;
    // DESCRIPTION, after all.
    if description.is_some() {
        let key = key_name(host, DESCRIPTION_KEY, "key.keyboard.left.alt");
        groups.last.push(line(host, "tooltip.mekanism.hold_for_description", color::GRAY, &[Arg(key, color::AQUA)]));
    }
    groups
}

const ROBIT: &str = "mekanism:robit";

/// ROBIT_NAME, then ROBIT_SKIN, those that may show. `ItemRobit` has both by default, so an item
/// without them saved shows "Robit" and the default skin.
fn robit_lines(host: &dyn ClientHost, components: &Compound, named: bool, skinned: bool) -> Vec<Text> {
    let mut out = Vec::new();
    if named && !removed(components, "mekanism:robit_name") {
        let saved = components.get(&"mekanism:robit_name".into()).and_then(|t| host.text_from_nbt(t).ok().flatten());
        let name = saved.unwrap_or_else(|| Text::literal(tr(host, "robit.mekanism.robit")));
        out.push(filled(&tr(host, "robit.mekanism.name"), color::INDIGO, &[or_coloured(name, color::GRAY)]));
    }
    if skinned && !removed(components, "mekanism:robit_skin") {
        let skin = tr(host, &robit_skin_key(components));
        out.push(line(host, "robit.mekanism.skin", color::INDIGO, &[Arg(skin, color::GRAY)]));
    }
    out
}

/// Whether a stack's components take default `component` away.
fn removed(components: &Compound, component: &str) -> bool {
    components.contains_key(&format!("!{component}").as_str().into())
}

/// `text` in `rgb` unless it has a colour of its own.
fn or_coloured(mut text: Text, rgb: u32) -> Text {
    text.style.color.get_or_insert_with(|| format!("#{:06X}", rgb & 0xFF_FFFF));
    text
}

/// `RobitSkin.getTranslationKey` of the item's skin, `MekanismRobitSkins.BASE` without one.
fn robit_skin_key(components: &Compound) -> String {
    let skin = match components.get(&"mekanism:robit_skin".into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => ROBIT.to_owned(),
    };
    let (ns, path) = skin.split_once(':').unwrap_or(("minecraft", &skin));
    format!("robit_skin.{ns}.{}", path.replace('/', "."))
}

/// The component a linked item's or block's frequency is in.
fn frequency_component(id: &str) -> &'static str {
    match id {
        crate::portable_teleporter::ID | "mekanism:teleporter" => "teleporter_frequency",
        "mekanism:quantum_entangloporter" => "inventory_frequency",
        _ => "qio_frequency",
    }
}

/// The mode lines of a mode item (`MekanismDataComponents`' mode appenders), defaults for an
/// item that never had its mode set.
fn mode_lines(host: &dyn ClientHost, id: &str, components: &Compound) -> Vec<Text> {
    let text = |key: &str, default: &str| match components.get(&key.into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => default.to_owned(),
    };
    let flag = |key: &str| matches!(components.get(&key.into()), Some(Tag::Byte(1)));
    let mode = |name: String, rgb: u32| line(host, "tooltip.mekanism.mode", color::GRAY, &[Arg(name, rgb)]);
    match id {
        "mekanism:configurator" => {
            let m = text(crate::configurator::COMPONENT, "configurate_items");
            let (name, rgb) = match m.as_str() {
                "empty" => (tr(host, "configurator.mekanism.empty"), color::DARK_RED),
                "rotate" => (tr(host, "configurator.mekanism.rotate"), color::YELLOW),
                "wrench" => (tr(host, "configurator.mekanism.wrench"), color::PINK),
                m => {
                    let kind = tr(host, &format!("transmission.mekanism.{}", m.strip_prefix("configurate_").unwrap_or("items")));
                    (tr(host, "configurator.mekanism.configurate").replace("%1$s", &kind), color::BRIGHT_GREEN)
                }
            };
            vec![line(host, "configurator.mekanism.state", color::PINK, &[Arg(name, rgb)])]
        }
        "mekanism:atomic_disassembler" => {
            let m = crate::disassembler::Mode::parse(&text(crate::disassembler::MODE, "normal"));
            // `DisassemblerMode.getTextComponent` hands its colour to `translate`, which only
            // takes it as an argument: the name stays in the line's.
            vec![
                line(host, "tooltip.mekanism.mode", color::INDIGO, &[Arg(tr(host, &m.lang()), color::INDIGO)]),
                line(host, "disassembler.mekanism.efficiency", color::INDIGO, &[Arg((m.efficiency() as i32).to_string(), color::INDIGO)]),
            ]
        }
        "mekanism:electric_bow" => {
            let on = if flag(crate::weapons::BOW_MODE) { "boolean.mekanism.on" } else { "boolean.mekanism.off" };
            vec![line(host, "tooltip.mekanism.fire_mode", color::PINK, &[Arg(tr(host, on), color::PINK)])]
        }
        "mekanism:flamethrower" => {
            let m = text(crate::weapons::FLAMETHROWER_MODE, "combat");
            let rgb = match m.as_str() {
                "heat" => color::ORANGE,
                "inferno" => color::DARK_RED,
                _ => color::YELLOW,
            };
            vec![mode(tr(host, &format!("flamethrower.mekanism.{m}")), rgb)]
        }
        "mekanism:free_runners" | "mekanism:free_runners_armored" => {
            let m = text(crate::gear::FREE_RUNNER_MODE, "normal");
            let rgb = match m.as_str() {
                "safety" => color::ORANGE,
                "disabled" => color::DARK_RED,
                _ => color::DARK_GREEN,
            };
            vec![mode(tr(host, &format!("free_runner.mekanism.{m}")), rgb)]
        }
        "mekanism:jetpack" | "mekanism:jetpack_armored" => {
            let m = text(crate::gear::JETPACK_MODE, "normal");
            let rgb = match m.as_str() {
                "hover" => color::DARK_AQUA,
                "vector" => color::ORANGE,
                "disabled" => color::DARK_RED,
                _ => color::DARK_GREEN,
            };
            vec![mode(tr(host, &format!("jetpack.mekanism.{m}")), rgb)]
        }
        "mekanism:scuba_tank" => {
            let (key, rgb) = if flag(crate::gear::SCUBA_TANK_MODE) { ("boolean.mekanism.yes", color::BRIGHT_GREEN) } else { ("boolean.mekanism.no", color::RED) };
            vec![line(host, "tooltip.mekanism.flowing", color::GRAY, &[Arg(tr(host, key), rgb)])]
        }
        _ => Vec::new(),
    }
}

/// `IStorageTier.addCapacityTooltip`.
fn capacity_line(host: &dyn ClientHost, name: &str, creative: bool, capacity: u64, key: &str) -> Text {
    let rgb = tier_color(name);
    if creative {
        line(host, "capacity.mekanism.generic", rgb, &[Arg(tr(host, "gui.mekanism.infinite"), color::GRAY)])
    } else {
        line(host, key, rgb, &[Arg(crate::mb_screen::format(capacity), color::GRAY)])
    }
}

/// `ResourceContainerType.addStoredResource` for a block holding several tanks.
fn stored_list(host: &dyn ClientHost, out: &mut Vec<Text>, tanks: Vec<(String, u64)>, empty: &str, header: &str, rgb: u32, as_list: bool) {
    if tanks.is_empty() {
        out.push(styled(Text::literal(tr(host, empty)), color::DARK_RED));
        return;
    }
    if as_list || tanks.len() > 1 {
        out.push(styled(Text::literal(tr(host, header)), color::YELLOW));
    }
    let listed = as_list || tanks.len() > 1;
    for (n, a) in tanks {
        let t = stored_mb(host, n, Some(a), rgb);
        out.push(if listed { Text::literal("- ").append(t) } else { t });
    }
}

/// What a line of the game's tooltip is, to place Mekanism's by.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Blank,
    /// "When in Main Hand:" and the like.
    Slot,
    Unbreakable,
    /// Durability, id, component count, disabled item and operator warning.
    Tail,
    Other,
}

/// The slot groups with a heading (`EquipmentSlotGroup`).
const SLOTS: [&str; 11] = ["any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor", "body", "saddle"];

/// Whether `text` is the line of translation `key`: by its key, else by its words up to the first
/// argument.
fn says(host: &dyn ClientHost, text: &Text, plain: &str, key: &str) -> bool {
    if let TextContent::Translatable { key: k, .. } = &text.content {
        return k == key;
    }
    let words = tr(host, key);
    match words.split_once('%') {
        Some((before, _)) => !before.is_empty() && plain.starts_with(before),
        None => !words.is_empty() && plain == words,
    }
}

fn mark(host: &dyn ClientHost, text: &Text, id: &str, advanced: bool) -> Mark {
    let plain = text.plain();
    if plain.is_empty() {
        return Mark::Blank;
    }
    let says = |key: &str| says(host, text, &plain, key);
    if SLOTS.iter().any(|s| says(&format!("item.modifiers.{s}"))) {
        return Mark::Slot;
    }
    if says("item.unbreakable") {
        return Mark::Unbreakable;
    }
    let count = || tr(host, "item.components").split_once("%s").is_some_and(|(a, b)| plain.strip_prefix(a).and_then(|p| p.strip_suffix(b)).is_some_and(|n| n.parse::<u32>().is_ok()));
    let tail = (advanced && (plain == id || says("item.durability") || count()))
        || ["item.disabled", "item.op_warning.line1", "item.op_warning.line2", "item.op_warning.line3"].iter().any(|k| says(k));
    if tail { Mark::Tail } else { Mark::Other }
}

/// Where the three groups go among the game's lines: under the name, before the attribute lines
/// (and the blank line above them), and after every component's lines.
fn places(marks: &[Mark]) -> [usize; 3] {
    let top = marks.len().min(1);
    let last = marks.iter().rposition(|m| *m == Mark::Tail).map_or(marks.len(), |end| marks[..end].iter().rposition(|m| *m != Mark::Tail).map_or(0, |i| i + 1)).max(top);
    let heading = (top..last).find(|&i| marks[i] == Mark::Slot && i > top && marks[i - 1] == Mark::Blank).map(|i| i - 1);
    let details = heading.or_else(|| (top..last).rfind(|&i| marks[i] == Mark::Unbreakable)).unwrap_or(last);
    [top, details, last]
}

/// The `item_tooltip` hook: Mekanism's lines go where `registerTooltipAppenders` puts them.
pub fn item_tooltip(host: &dyn ClientHost, event: &mut mod_api::ItemTooltipEvent<'_>) {
    let add = lines(host, event.stack, event.display);
    if add.top.is_empty() && add.details.is_empty() && add.last.is_empty() {
        return;
    }
    let id = event.stack.item().id(host);
    let marks: Vec<Mark> = event.lines.iter().map(|(t, _)| mark(host, t, &id, event.advanced)).collect();
    let [top, details, last] = places(&marks);
    // From the end, so that the earlier places stay right.
    for (at, group) in [(last, add.last), (details, add.details), (top, add.top)] {
        event.lines.splice(at..at, group.into_iter().map(|t| (t, u32::MAX)));
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    for (id, key) in [(DETAILS_KEY, "key.keyboard.left.shift"), (DESCRIPTION_KEY, "key.keyboard.left.alt")] {
        r.register_key_mapping(
            mod_api::KeyRegistration::new(id, key)
                .label(&format!("key.mekanism.{id}"))
                .category("key.category.mekanism.main")
                .context(mod_api::KeyConflictContext::Gui),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_robits_item_names_its_skin_and_keeps_its_names_style() {
        let mut c = Compound::new();
        assert_eq!(robit_skin_key(&c), "robit_skin.mekanism.robit");
        c.insert("mekanism:robit_skin".into(), Tag::String("mekanism:trans".into()));
        assert_eq!(robit_skin_key(&c), "robit_skin.mekanism.trans");
        assert!(!removed(&c, "mekanism:robit_skin"));
        c.insert("!mekanism:robit_skin".into(), Tag::Compound(Compound::new()));
        assert!(removed(&c, "mekanism:robit_skin"));
        let gold = or_coloured(styled(Text::literal("Bob"), 0xFF_AA_00), color::GRAY);
        assert_eq!(gold.style.color.as_deref(), Some("#FFAA00"));
        let shown = filled("Name: %1$s", color::INDIGO, &[or_coloured(Text::literal("Bob"), color::GRAY)]);
        assert_eq!(shown.plain(), "Name: Bob");
        assert_eq!(shown.children[1].style.color.as_deref(), Some("#CFCFCF"));
    }

    #[test]
    fn lines_go_under_the_name_before_the_attributes_and_last() {
        use Mark::{Blank, Other, Slot, Tail, Unbreakable};
        assert_eq!(places(&[Other]), [1, 1, 1]);
        // A plain block with advanced tooltips.
        assert_eq!(places(&[Other, Tail, Tail]), [1, 1, 1]);
        // Name, enchantment, blank, heading, modifier, durability, id, count.
        assert_eq!(places(&[Other, Other, Blank, Slot, Other, Tail, Tail, Tail]), [1, 2, 5]);
        // Only the first heading counts, and a second mod's line after the id stays there.
        assert_eq!(places(&[Other, Blank, Slot, Other, Blank, Slot, Other, Tail, Other]), [1, 1, 7]);
        assert_eq!(places(&[Other, Other, Unbreakable]), [1, 2, 3]);
        // A lore line that reads like a heading has no blank line above.
        assert_eq!(places(&[Other, Slot, Other]), [1, 3, 3]);
        assert_eq!(places(&[]), [0, 0, 0]);
    }

    #[test]
    fn hidden_components_name_mekanisms() {
        assert_eq!(tier_component("elite_universal_cable"), "tier/cable");
        assert_eq!(tier_component("diversion_transporter"), "specialized_transporter");
        assert_eq!(mode_component("mekanism:jetpack_armored"), "jetpack_mode");
        assert_eq!(frequency_component("mekanism:portable_teleporter"), "teleporter_frequency");
        assert_eq!(frequency_component("mekanism:qio_exporter"), "qio_frequency");
    }

    #[test]
    fn a_boxed_block_tells_what_it_holds() {
        let compound = |pairs: &[(&str, Tag)]| {
            let mut c = Compound::new();
            for (k, v) in pairs {
                c.insert((*k).into(), v.clone());
            }
            c
        };
        let next = compound(&[("entity", Tag::Compound(compound(&[("id", Tag::String("minecraft:zombie".into()))])))]);
        assert_eq!(spawned("minecraft:spawner", &compound(&[("SpawnData", Tag::Compound(next.clone()))])).as_deref(), Some("minecraft:zombie"));
        assert_eq!(spawned("minecraft:trial_spawner", &compound(&[("spawn_data", Tag::Compound(next))])).as_deref(), Some("minecraft:zombie"));
        let pot = |ids: [&str; 4]| compound(&[("sherds", Tag::List(ids.map(|i| Tag::String(i.into())).to_vec()))]);
        let brick = "minecraft:brick";
        assert_eq!(pot_sides(&pot([brick; 4])), None);
        assert_eq!(pot_sides(&pot(["b", "l", "r", "f"])), Some(["f", "l", "r", "b"].map(String::from)));
        let hive = compound(&[("Properties", Tag::Compound(compound(&[("honey_level", Tag::String("4".into()))])))]);
        assert_eq!(honey_level(&hive), Some(4));
    }

    #[test]
    fn saved_upgrades_are_counted_and_capped() {
        let upgrade = |kind: &str, count: i32| {
            let mut components = Compound::new();
            components.insert("mekanism:upgrade_type".into(), Tag::String(kind.into()));
            let mut item = Compound::new();
            item.insert("id".into(), Tag::String("mekanism:upgrade".into()));
            item.insert("count".into(), Tag::Int(count));
            item.insert("components".into(), Tag::Compound(components));
            let mut e = Compound::new();
            e.insert("slot".into(), Tag::Int(3));
            e.insert("item".into(), Tag::Compound(item));
            Tag::Compound(e)
        };
        let mut saved = Compound::new();
        saved.insert("items".into(), Tag::List(vec![upgrade("mekanism:muffling", 4), upgrade("mekanism:speed", 3), upgrade("mekanism:speed", 7)]));
        assert_eq!(saved_upgrades(&saved), vec![("speed", 8), ("muffling", 1)]);
    }

    #[test]
    fn tier_and_security_text_reads_as_mekanisms() {
        assert_eq!(factory_type("elite_infusing_factory"), Some("infusing"));
        assert_eq!(factory_type("crusher"), Some("crushing"));
        assert_eq!(factory_type("laser"), None);
        assert_eq!(two_decimals(5.0 * 20.0 / 100.0), "1.0");
        assert_eq!(decay_rate(1, 20), "0.05");
        assert_eq!(decay_rate(20, 20), "1");
        assert_eq!(uuid_text(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef), "01234567-89ab-cdef-0123-456789abcdef");
        // A desk's trusted mode overrides public, not private.
        assert!(more_restrictive(0, 2) && more_restrictive(2, 1) && !more_restrictive(1, 2) && !more_restrictive(0, 0));
    }

    #[test]
    fn upgrades_and_tiers_follow_mekanism() {
        assert_eq!(UPGRADES.iter().find(|u| u.0 == "speed").map(|u| u.1), Some(8));
        assert_eq!(tier_color("elite_fluid_tank"), 0x4BF8FF);
        assert_eq!(tier_color("crusher"), color::GRAY);
        assert!(KEPT_PARTS.iter().any(|(b, bits)| *b == "mekanism:crusher" && bits & ENERGY != 0 && bits & ITEMS != 0));
    }

    #[test]
    fn a_bound_modifier_is_needed_and_named() {
        let k = "key.keyboard.k";
        assert!(modifiers_held(k, 2, 2) && modifiers_held(k, 2, 3));
        assert!(!modifiers_held(k, 2, 0) && !modifiers_held(k, 2, 1));
        assert!(modifiers_held(k, 0, 0) && !modifiers_held(k, 0, 1), "a plain key with shift down isn't it");
        assert!(modifiers_held("key.keyboard.left.shift", 0, 1) && modifiers_held("key.keyboard.left.alt", 0, 5));
        assert_eq!(combined_name("K".into(), 2), "CTRL + K");
        assert_eq!(combined_name("K".into(), 0), "K");
    }

    #[test]
    fn the_dictionary_and_seismic_reader_have_a_description() {
        let lang = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/mekanism/lang/en_us.json")).unwrap();
        for id in ["mekanism:dictionary", "mekanism:seismic_reader"] {
            assert!(lang.contains(&format!("\"{}\"", item_description(id).unwrap())), "{id}");
        }
        assert_eq!(item_description("mekanism:network_reader"), None);
    }
}
