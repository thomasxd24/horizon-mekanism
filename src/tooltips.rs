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
//! Left out: the owner line (needs the owner's name), installed upgrades and modules, and the
//! transmitter, induction and factory tier lines.

use crate::generated::KEPT_PARTS;
use mod_api::text::TextStyle;
use mod_api::{ClientHost, Compound, ItemStack, Tag, Text};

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
    pub const INDIGO: u32 = 0x559EFF;
    pub const BRIGHT_GREEN: u32 = 0x75FF89;
    pub const AQUA: u32 = 0x30FFF9;
    pub const RED: u32 = 0xFF383C;
    pub const PINK: u32 = 0xD55ECB;
    pub const YELLOW: u32 = 0xFFDD4F;
    pub const WHITE: u32 = 0xFFFFFF;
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

const ENERGY: u8 = 1;
const ITEMS: u8 = 2;
const CHEMICALS: u8 = 4;
const FLUIDS: u8 = 8;
const SECURITY: u8 = 16;
const UPGRADE_BITS: u8 = 32;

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

fn styled(text: Text, rgb: u32) -> Text {
    let mut style = TextStyle::default();
    style.color = Some(format!("#{:06X}", rgb & 0xFF_FFFF));
    text.with_style(style)
}

/// One argument of a line, with its colour (`translateColored`'s `EnumColor` before it).
struct Arg(String, u32);

/// `ILangEntry.translateColored`: `key`'s text in `base`, each argument in its own colour.
fn line(host: &dyn ClientHost, key: &str, base: u32, args: &[Arg]) -> Text {
    let template = host.translate(key).unwrap_or_else(|| key.to_owned());
    let mut out = Text::literal("");
    let mut rest = template.as_str();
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
        if let Some(Arg(text, rgb)) = args.get(index) {
            out = out.append(styled(Text::literal(text.as_str()), *rgb));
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

/// Whether the key bound to Mekanism's mapping `id` is held (`MekKeyHandler.isKeyPressed`: the
/// key itself, as a key mapping isn't updated behind a screen).
fn held(host: &dyn ClientHost, id: &str) -> bool {
    host.mod_key(crate::MOD_ID, id).is_some_and(|(key, _)| host.is_key_down(&key))
}

/// The bound key's name, as `getTranslatedKeyMessage` gives it.
fn key_name(host: &dyn ClientHost, id: &str, default: &str) -> String {
    let key = host.mod_key(crate::MOD_ID, id).map_or_else(|| default.to_owned(), |(k, _)| k);
    host.translate(&key).unwrap_or(key)
}

fn tier_color(name: &str) -> u32 {
    TIER_COLORS.iter().find(|(t, _)| name.starts_with(&format!("{t}_"))).map_or(color::GRAY, |(_, c)| *c)
}

fn stored_mb(host: &dyn ClientHost, name: String, amount: Option<u64>, rgb: u32) -> Text {
    match amount {
        Some(a) => line(host, "generic.mekanism.stored.mb", rgb, &[Arg(name, rgb), Arg(crate::mb_screen::format(a), color::GRAY)]),
        None => line(host, "generic.mekanism.stored", rgb, &[Arg(name, rgb), Arg(tr(host, "gui.mekanism.infinite"), color::GRAY)]),
    }
}

/// The lines Mekanism adds for `stack`.
pub fn lines(host: &dyn ClientHost, stack: &ItemStack) -> Vec<Text> {
    let Some((id, components)) = id_and_components(host, stack) else { return Vec::new() };
    if !id.starts_with("mekanism") {
        return Vec::new();
    }
    let name = id.split_once(':').map_or(id.as_str(), |(_, n)| n).to_owned();
    let mut out = Vec::new();
    let description = description_key(host, &id);
    if let Some(key) = &description
        && held(host, DESCRIPTION_KEY)
    {
        // `shouldHideDetails`: the description alone.
        out.push(Text::literal(tr(host, key)));
        return out;
    }
    let full = held(host, DETAILS_KEY) || host.is_key_down("key.keyboard.left.shift");
    let kept = KEPT_PARTS.iter().find(|(b, _)| *b == id).map_or(0, |(_, bits)| *bits);
    let saved = match components.get(&crate::keep::COMPONENT.into()) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    // SECURITY, before all.
    if kept & SECURITY != 0 && id != crate::security::ID {
        let mode = crate::personal::Security::read(&saved).mode;
        let key = ["security.mekanism.public", "security.mekanism.private", "security.mekanism.trusted"][mode.min(2)];
        out.push(line(host, "tooltip.mekanism.security", color::GRAY, &[Arg(tr(host, key), color::GRAY)]));
    }
    // MODULE_CONTAINER: what a Meka-Tool or MekaSuit piece has installed.
    if crate::modules::Kind::ALL.iter().any(|k| k.item_id() == id) {
        let installed = crate::modules::Container::of(stack);
        if !full {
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
        Some(Tag::String(m)) if id == "mekanism:module" => Some(m.to_string_lossy()),
        _ => None,
    };
    if let Some(d) = module_type.and_then(|m| crate::modules::def_of(&m)) {
        out.push(line(host, "tooltip.mekanism.module.type", color::PURPLE, &[Arg(module_name(host, d), color::DARK_AQUA)]));
        out.push(line(host, "module.mekanism.stackable", color::GRAY, &[Arg(d.max.to_string(), color::AQUA)]));
        out.push(Text::literal(tr(host, &format!("description.{}.{}", d.namespace(), d.path()))));
        if full {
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
    if kept & UPGRADE_BITS != 0 {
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
    if let Some(kind) = crate::machines::upgrade_type(host, stack).and_then(|k| k.strip_prefix("mekanism:").map(str::to_owned))
        && let Some((_, max, rgb)) = UPGRADES.iter().find(|(n, ..)| *n == kind)
    {
        out.push(line(host, "tooltip.mekanism.upgrade.type", color::PURPLE, &[Arg(tr(host, &format!("upgrade.mekanism.{kind}")), *rgb)]));
        out.push(line(host, "tooltip.mekanism.upgrade.max_installed", color::GRAY, &[Arg(max.to_string(), color::AQUA)]));
        out.push(Text::literal(tr(host, &format!("upgrade.mekanism.{kind}.description"))));
    }
    // ATTACHED_ENERGY, then ENERGY_CUBE_TIER.
    let capacity = crate::energy_items::capacity_of(stack).map(|c| c.max(0) as u64);
    let stored = crate::energy_items::stored(stack).map(|v| v as u64);
    if kept & ENERGY != 0 || capacity.is_some() {
        let have = stored.unwrap_or(0);
        let shown = match capacity.filter(|_| have < i64::MAX as u64) {
            Some(c) => tr(host, "generic.mekanism.fraction").replace("%1$s", &energy(have, full)).replace("%2$s", &energy(c, full)),
            None => energy(have, full),
        };
        out.push(line(host, "tooltip.mekanism.stored_energy", color::BRIGHT_GREEN, &[Arg(shown, color::GRAY)]));
        if name.ends_with("_energy_cube")
            && let Some(c) = capacity
        {
            out.push(line(host, "capacity.mekanism.generic", tier_color(&name), &[Arg(energy(c, full), color::GRAY)]));
        }
    }
    // ATTACHED_CHEMICALS, then CHEMICAL_TANK_TIER.
    if let Some(h) = crate::chem_items::holds(stack) {
        let creative = h.store == crate::chem_items::Store::Creative;
        match crate::chem_items::contents(stack) {
            Some((chem, amount)) => out.push(stored_mb(host, chemical_name(host, &chem), (!creative).then_some(amount), color::ORANGE)),
            None => match h.chemical {
                Some(chem) => out.push(stored_mb(host, chemical_name(host, chem), Some(0), color::ORANGE)),
                None => out.push(styled(Text::literal(tr(host, "tooltip.mekanism.no_chemical")), color::DARK_RED)),
            },
        }
        if name.ends_with("_chemical_tank") {
            out.push(capacity_line(host, &name, creative, h.capacity, "capacity.mekanism.mb"));
        }
    } else if kept & CHEMICALS != 0 {
        let tanks: Vec<_> = crate::tanks::read_chemicals(&saved, &[u64::MAX; 8]).into_iter().filter_map(|t| t.chemical.filter(|_| t.amount > 0).map(|c| (c, t.amount))).collect();
        stored_list(host, &mut out, tanks.into_iter().map(|(c, a)| (chemical_name(host, &c), a)).collect(), "tooltip.mekanism.no_chemical", "tooltip.mekanism.stored.chemical", color::ORANGE, kept & FLUIDS != 0);
    }
    // ATTACHED_FLUIDS, then FLUID_TANK_TIER.
    if kept & FLUIDS != 0 {
        let tanks: Vec<_> = crate::tanks::read_fluids(&saved, &[u32::MAX; 8]).into_iter().filter_map(|t| t.fluid.filter(|_| t.amount > 0).map(|f| (f, u64::from(t.amount)))).collect();
        if let Some((cap, creative)) = crate::fluid_tank_item::tank_info(stack.item()) {
            match tanks.first() {
                Some((f, a)) => out.push(stored_mb(host, fluid_name(host, f), (!creative).then_some(*a), color::PINK)),
                None => out.push(styled(Text::literal(tr(host, "tooltip.mekanism.no_fluid")), color::DARK_RED)),
            }
            out.push(capacity_line(host, &name, creative, u64::from(cap), "capacity.mekanism.mb"));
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
        if let (true, Some(item)) = (locked, &item) {
            out.push(line(host, "tooltip.mekanism.locked", color::AQUA, &[Arg(name_of(host, item), color::GRAY)]));
        }
        match (item, count) {
            (Some(item), Some(count)) if count > 0 => {
                out.push(line(host, "gui.mekanism.storing", color::BRIGHT_GREEN, &[Arg(name_of(host, &item), color::GRAY)]));
                let amount = if capacity.is_none() { tr(host, "gui.mekanism.infinite") } else { crate::mb_screen::format(count) };
                out.push(line(host, "tooltip.mekanism.item_amount", color::PURPLE, &[Arg(amount, color::GRAY)]));
            }
            _ => out.push(styled(Text::literal(tr(host, "gui.mekanism.empty")), color::DARK_RED)),
        }
        out.push(capacity_line(host, &name, capacity.is_none(), capacity.unwrap_or(0), "capacity.mekanism.items"));
    } else if kept & ITEMS != 0 {
        let has = matches!(saved.get(&"items".into()), Some(Tag::List(l)) if !l.is_empty());
        let (key, rgb) = if has { ("boolean.mekanism.yes", color::BRIGHT_GREEN) } else { ("boolean.mekanism.no", color::RED) };
        out.push(line(host, "tooltip.mekanism.inventory", color::AQUA, &[Arg(tr(host, key), rgb)]));
    }
    // BUCKET_MODE.
    if crate::fluid_tank_item::tank_info(stack.item()).is_some() {
        let on = crate::fluid_tank_item::bucket_mode(stack);
        let (key, rgb) = if on { ("boolean.mekanism.yes", color::BRIGHT_GREEN) } else { ("boolean.mekanism.no", color::RED) };
        out.push(line(host, "tooltip.mekanism.bucket_mode", color::INDIGO, &[Arg(tr(host, key), rgb)]));
    }
    // BLOCK_DATA (`BlockData.addToTooltip`): whether a cardboard box holds a block, and which.
    if id == crate::cardboard::ID {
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
        }
    }
    // CONFIGURATION_DATA (`ConfigurationData.addToTooltip`): the block the card copied, or none.
    if id == "mekanism:configuration_card" {
        let name = crate::config_card::Card::of(stack).map_or_else(|| tr(host, "gui.mekanism.none"), |c| tr(host, &crate::config_card::name_key(&c.block)));
        out.push(line(host, "configuration_card.mekanism.has_data", color::GRAY, &[Arg(name, color::INDIGO)]));
    }
    // CONFIGURATOR_MODE, DISASSEMBLER_MODE, ELECTRIC_BOW_MODE, FLAMETHROWER_MODE,
    // FREE_RUNNER_MODE, JETPACK_MODE, SCUBA_TANK_MODE: the item's mode.
    out.extend(mode_lines(host, &id, &components));
    // DESCRIPTION, after all.
    if description.is_some() {
        let key = key_name(host, DESCRIPTION_KEY, "key.keyboard.left.alt");
        out.push(line(host, "tooltip.mekanism.hold_for_description", color::GRAY, &[Arg(key, color::AQUA)]));
    }
    out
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
            let rgb = match m {
                crate::disassembler::Mode::Normal => color::BRIGHT_GREEN,
                crate::disassembler::Mode::Slow => color::PINK,
                crate::disassembler::Mode::Fast => color::RED,
                crate::disassembler::Mode::Vein => color::AQUA,
                crate::disassembler::Mode::Off => color::WHITE,
            };
            vec![
                line(host, "tooltip.mekanism.mode", color::INDIGO, &[Arg(tr(host, &m.lang()), rgb)]),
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

/// The `item_tooltip` hook: Mekanism's lines go before the advanced id and component count.
pub fn item_tooltip(host: &dyn ClientHost, event: &mut mod_api::ItemTooltipEvent<'_>) {
    let add = lines(host, event.stack);
    if add.is_empty() {
        return;
    }
    let tail = if event.advanced { 2.min(event.lines.len().saturating_sub(1)) } else { 0 };
    let at = event.lines.len() - tail;
    for (i, t) in add.into_iter().enumerate() {
        event.lines.insert(at + i, (t, u32::MAX));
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
    fn upgrades_and_tiers_follow_mekanism() {
        assert_eq!(UPGRADES.iter().find(|u| u.0 == "speed").map(|u| u.1), Some(8));
        assert_eq!(tier_color("elite_fluid_tank"), 0x4BF8FF);
        assert_eq!(tier_color("crusher"), color::GRAY);
        assert!(KEPT_PARTS.iter().any(|(b, bits)| *b == "mekanism:crusher" && bits & ENERGY != 0 && bits & ITEMS != 0));
    }
}
