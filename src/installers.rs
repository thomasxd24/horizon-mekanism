//! Tier installers: right-clicking a basic machine with a basic tier installer turns it into the
//! basic factory of its kind, and a factory with the next tier's installer into the next tier
//! (Mekanism wiki, Factory). The block keeps its facing, items, energy, chemical, redstone
//! control, side configuration, security and each process's progress (`MachineUpgradeData`,
//! `inheritSavedOperatingTicks`).

use crate::entity_data::EntityData;
use crate::factories::{self, FactoryLayout, KINDS, TIERS};
use crate::machine::MACHINES;
use mod_api::{
    BlockUpdateFlags, Compound, HostTransaction, InteractionResult, ItemKey, ItemStack, Registrar, ServerHost,
    UseItemOnEvent,
};

/// Tiered storage blocks a tier installer moves up a tier, keeping everything they hold
/// (`MekanismBlockTypes`: bins, energy cubes, fluid and chemical tanks).
pub const TIERED: [&str; 4] = ["bin", "energy_cube", "fluid_tank", "chemical_tank"];

/// The block a tier installer turns `block` into: `Some((installer tier, new block))`.
pub fn upgrade_of(block: &str) -> Option<(&'static str, String)> {
    let name = block.strip_prefix("mekanism:")?;
    if let Some((word, _)) = KINDS.iter().find(|(_, machine)| *machine == name) {
        return Some((TIERS[0].0, format!("mekanism:{}_{word}_factory", TIERS[0].0)));
    }
    for family in TIERED {
        for (i, (tier, _)) in TIERS.iter().enumerate().take(TIERS.len() - 1) {
            if name == format!("{tier}_{family}") {
                let next = TIERS[i + 1].0;
                return Some((next, format!("mekanism:{next}_{family}")));
            }
        }
    }
    for (i, (tier, _)) in TIERS.iter().enumerate().take(TIERS.len() - 1) {
        if let Some(word) = name.strip_prefix(&format!("{tier}_")).and_then(|r| r.strip_suffix("_factory")) {
            let next = TIERS[i + 1].0;
            return Some((next, format!("mekanism:{next}_{word}_factory")));
        }
    }
    None
}

/// A block's slots: each process's, then the shared ones.
#[derive(Clone, Debug)]
pub struct Plan {
    procs: Vec<crate::machines::Proc>,
    extra: Option<usize>,
    energy: usize,
    upgrades: [usize; 2],
    count: usize,
}

impl From<&FactoryLayout> for Plan {
    fn from(l: &FactoryLayout) -> Self {
        Self { procs: (0..l.processes).map(|p| l.proc(p)).collect(), extra: l.extra, energy: l.energy, upgrades: l.upgrades, count: l.count }
    }
}

/// Where each old slot goes in the new block: `map[old] = new`.
pub fn slot_map(from: &Plan, to: &Plan) -> Vec<Option<usize>> {
    let mut map = vec![None; from.count];
    for (a, b) in from.procs.iter().zip(&to.procs) {
        map[a.input] = Some(b.input);
        for (x, y) in a.outputs.iter().zip(b.outputs.iter()) {
            if let (Some(x), Some(y)) = (x, y) {
                map[*x] = Some(*y);
            }
        }
    }
    if let (Some(x), Some(y)) = (from.extra, to.extra) {
        map[x] = Some(y);
    }
    map[from.energy] = Some(to.energy);
    map[from.upgrades[0]] = Some(to.upgrades[0]);
    map[from.upgrades[1]] = Some(to.upgrades[1]);
    map
}

/// What a machine's or factory's slot is for, as `ItemSlotsBuilder` makes it (`addInput`,
/// `addOutput`, `addEnergy`) for its item's attached inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Input,
    /// The combiner's second input, or a machine's chemical slot (`addChemicalFillOrConvertSlot`).
    Extra,
    Output,
    Energy,
    Upgrade,
    /// Empties its item into this chemical tank; `convert`: or uses an item up for its chemical.
    ChemicalFill { tank: usize, convert: bool },
    /// Fills its item from this chemical tank.
    ChemicalDrain(usize),
    FluidFill,
    FluidDrain,
    /// A QIO drive (`addQIODriveSlots`).
    Drive,
}

/// Each slot's role of the machine, factory or QIO drive array `block` (by id).
pub fn roles(block: &str) -> Option<Vec<Role>> {
    match block {
        crate::pump::ID => return Some(vec![Role::FluidDrain, Role::Output, Role::Energy, Role::Upgrade, Role::Upgrade]),
        crate::plenisher::ID => return Some(vec![Role::FluidFill, Role::Output, Role::Energy, Role::Upgrade, Role::Upgrade]),
        "mekanism:qio_drive_array" => return Some(vec![Role::Drive; crate::qio::DRIVE_SLOTS]),
        _ => {}
    }
    if let Some(def) = crate::chem_machines::CHEM_MACHINES.iter().find(|d| d.id == block) {
        return Some(chem_roles(def));
    }
    let plan = layout_of(block)?;
    let mut out = vec![Role::Input; plan.count];
    let mut set = |slot: Option<usize>, role: Role| {
        if let Some(r) = slot.and_then(|s| out.get_mut(s)) {
            *r = role;
        }
    };
    for p in &plan.procs {
        set(Some(p.input), Role::Input);
        set(p.extra, Role::Extra);
        for o in p.outputs {
            set(o, Role::Output);
        }
    }
    set(plan.extra, Role::Extra);
    set(Some(plan.energy), Role::Energy);
    for u in plan.upgrades {
        set(Some(u), Role::Upgrade);
    }
    Some(out)
}

/// [`roles`] of a chemical machine.
fn chem_roles(def: &crate::chem_engine::ChemDef) -> Vec<Role> {
    use crate::chem_machines::ChemSlot;
    let l = &def.layout;
    let mut out = vec![Role::Output; crate::chem_machines::total_slots(def)];
    if let Some(s) = l.item_in {
        out[s] = Role::Input;
    }
    if let Some(s) = l.energy {
        out[s] = Role::Energy;
    }
    for s in l.upgrades {
        out[s] = Role::Upgrade;
    }
    let convert = ["mekanism:chemical_dissolution_chamber", "mekanism:antiprotonic_nucleosynthesizer"].contains(&def.id);
    for (slot, tank, kind) in crate::chem_machines::chem_slots(def) {
        out[slot] = match kind {
            // A new condensentrator turns chemicals into fluids.
            ChemSlot::Fill | ChemSlot::Rotary => Role::ChemicalFill { tank, convert },
            ChemSlot::Drain => Role::ChemicalDrain(tank),
        };
    }
    if let Some(f) = crate::chem_machines::fluid_slots(def) {
        out[f.input] = if def.id == "mekanism:rotary_condensentrator" { Role::FluidDrain } else { Role::FluidFill };
    }
    out
}

/// The recipe types whose inputs `block`'s input slots take.
pub fn recipe_types(block: &str) -> &'static [&'static str] {
    if let Some(def) = crate::chem_machines::CHEM_MACHINES.iter().find(|d| d.id == block) {
        return def.recipe_types;
    }
    let Some(name) = block.strip_prefix("mekanism:") else { return &[] };
    if let Some(m) = MACHINES.iter().find(|m| m.id == name) {
        return m.recipe_types;
    }
    factories::all().into_iter().find(|f| f.id == name).map_or(&[], |f| f.machine.recipe_types)
}

/// A machine's or factory's slots.
fn layout_of(block: &str) -> Option<Plan> {
    let name = block.strip_prefix("mekanism:")?;
    if let Some(m) = MACHINES.iter().find(|m| m.id == name) {
        let s = m.layout.slots();
        return Some(Plan { procs: vec![crate::machines::Proc::of(&s)], extra: s.extra, energy: s.energy, upgrades: s.upgrades, count: s.count });
    }
    factories::all().into_iter().find(|f| format!("mekanism:{}", f.id) == block).map(|f| Plan::from(&f.layout))
}

static INSTALLERS: std::sync::OnceLock<Vec<(&'static str, ItemKey)>> = std::sync::OnceLock::new();

/// Whether `item` is a tier installer.
pub fn is_installer(item: ItemKey) -> bool {
    INSTALLERS.get().is_some_and(|v| v.iter().any(|(_, k)| *k == item))
}

struct Installable(&'static str);

#[mod_api::horizon_part]
impl mod_api::BlockPart for Installable {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let stack = click.stack?;
        let (tier, target) = upgrade_of(self.0)?;
        if INSTALLERS.get()?.iter().find(|(t, _)| *t == tier).map(|(_, k)| *k) != Some(stack.item()) {
            return None;
        }
        // `ItemTierInstaller.useOn`: only on blocks the player may access.
        let level = host.player(click.player)?.level(&*host)?;
        if !crate::security_tab::may_use(host, level, click.pos, click.player) {
            return Some(InteractionResult::Fail);
        }
        install(host, click.pos, self.0, &target)?;
        let player = host.player(click.player)?;
        if player.is_creative(&*host) != Some(true) {
            let left = stack.count() - 1;
            let slot = match click.hand {
                mod_api::Hand::Main => player.selected_slot(&*host)? as u32,
                _ => 40,
            };
            let _ = player.set_inventory_slot(host, slot, (left > 0).then(|| crate::machine::Stack::with_count(stack, left)));
        }
        crate::advancements::fire(host, click.player, "mekanism:use_tier_installer");
        Some(InteractionResult::Success)
    }
}

pub(crate) fn install(host: &mut dyn ServerHost, pos: [i32; 3], from: &str, to: &str) -> Option<()> {
    let tiered = TIERED.iter().any(|f| from.ends_with(&format!("_{f}")));
    let (old, map) = if tiered {
        // The same block a tier up: every slot and value stays where it is.
        let level = host.level(host.dimension())?;
        let entity = host.block_entity(level, pos)?;
        let count = (0..64u32).take_while(|i| entity.item_slot(&*host, *i).is_ok()).count();
        (Plan { procs: vec![], extra: None, energy: 0, upgrades: [0, 0], count }, (0..count).map(Some).collect())
    } else {
        let (old, new) = (layout_of(from)?, layout_of(to)?);
        let map = slot_map(&old, &new);
        (old, map)
    };
    let level = host.level(host.dimension())?;
    let entity = host.block_entity(level, pos)?;
    let nbt = entity.data(&*host)?;
    let items: Vec<Option<ItemStack>> = (0..old.count).map(|i| entity.item_slot(&*host, i as u32).ok().flatten()).collect();
    let state = match level.block_property(&*host, pos, "facing") {
        Some(facing) => host.block_state_id(&format!("{to}[facing={facing}]"))?,
        None => host.block_state_id(to)?,
    };
    // Empty the old block first, so replacing it spills nothing.
    let _: Result<(), ()> = host.transaction(|h, tx| {
        for i in 0..old.count {
            let _ = entity.set_item_slot(h, tx, i as u32, None);
        }
        Ok(())
    });
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    if level.set_block(host, pos, state, flags) != Ok(true) {
        // The block stayed: give its items back.
        let _: Result<(), ()> = host.transaction(|h, tx| {
            for (i, stack) in items.iter().enumerate() {
                let _ = entity.set_item_slot(h, tx, i as u32, stack.clone());
            }
            Ok(())
        });
        return None;
    }
    let entity = host.block_entity(level, pos)?;
    let _: Result<(), ()> = host.transaction(|h, tx| {
        for (stack, to) in items.into_iter().zip(&map) {
            if let (Some(stack), Some(to)) = (stack, to) {
                let _ = entity.set_item_slot(h, tx, *to as u32, Some(stack));
            }
        }
        Ok(())
    });
    let _ = entity.merge(host, carried_data(&nbt));
    Some(())
}

/// What the new block takes from the old one's saved data: everything but its identity and
/// items, as `MachineUpgradeData` (energy, redstone control, sorting, the components: side
/// configuration, ejector, security, upgrades) with each process's progress
/// (`inheritSavedOperatingTicks`): a machine's single counters become the first process's.
pub fn carried_data(nbt: &Compound) -> Compound {
    use mod_api::Tag;
    let mut data = Compound::new();
    for (key, tag) in nbt.iter() {
        let name = key.to_string_lossy();
        // The contained experience dropped as the old block went.
        if ["id", "x", "y", "z", "Items", crate::xp_containment::KEY].contains(&name.as_str()) {
            continue;
        }
        let tag = match (name.as_str(), tag) {
            ("progress" | "used_so_far", Tag::Int(v)) => Tag::IntArray(vec![*v]),
            // Clients hear of the new block's upgrades again.
            (crate::upgrade_install::KEY, t) => crate::upgrade_install::kept(nbt).unwrap_or_else(|| t.clone()),
            _ => tag.clone(),
        };
        data.insert(key.clone(), tag);
    }
    data
}

pub fn register(r: &mut dyn Registrar) {
    let _ = INSTALLERS.set(TIERS.iter().map(|(t, _)| (*t, r.item_key(&format!("mekanism:{t}_tier_installer")))).collect());
    let mut blocks: Vec<String> = KINDS.iter().map(|(_, m)| format!("mekanism:{m}")).collect();
    for family in TIERED {
        blocks.extend(TIERS.iter().map(|(t, _)| format!("mekanism:{t}_{family}")));
    }
    blocks.extend(factories::all().iter().map(|f| format!("mekanism:{}", f.id)));
    for id in blocks {
        if upgrade_of(&id).is_none() {
            continue;
        }
        let id: &'static str = Box::leak(id.into_boxed_str());
        let block = r.block_key(id);
        r.block_part(block, Installable(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machines_progress_becomes_its_factorys_first_process() {
        use mod_api::Tag;
        let mut nbt = Compound::new();
        nbt.insert("id".into(), Tag::String("mekanism:crusher".into()));
        nbt.insert("progress".into(), Tag::Int(120));
        nbt.insert("redstone_control".into(), Tag::String("high".into()));
        nbt.insert("energy".into(), Tag::Int(5_000));
        let out = carried_data(&nbt);
        assert_eq!(out.get(&"progress".into()), Some(&Tag::IntArray(vec![120])));
        assert_eq!(out.get(&"redstone_control".into()), Some(&Tag::String("high".into())));
        assert_eq!(out.get(&"energy".into()), Some(&Tag::Int(5_000)));
        assert!(!out.contains_key(&"id".into()));
        // A factory's arrays go up a tier as they are (the new processes start at zero).
        nbt.insert("progress".into(), Tag::IntArray(vec![1, 2, 3]));
        assert_eq!(carried_data(&nbt).get(&"progress".into()), Some(&Tag::IntArray(vec![1, 2, 3])));
    }

    #[test]
    fn installers_climb_one_tier_at_a_time() {
        assert_eq!(upgrade_of("mekanism:crusher"), Some(("basic", "mekanism:basic_crushing_factory".into())));
        assert_eq!(upgrade_of("mekanism:basic_crushing_factory"), Some(("advanced", "mekanism:advanced_crushing_factory".into())));
        assert_eq!(upgrade_of("mekanism:elite_sawing_factory"), Some(("ultimate", "mekanism:ultimate_sawing_factory".into())));
        assert_eq!(upgrade_of("mekanism:ultimate_sawing_factory"), None);
        assert_eq!(upgrade_of("mekanism:basic_bin"), Some(("advanced", "mekanism:advanced_bin".into())));
        assert_eq!(upgrade_of("mekanism:elite_energy_cube"), Some(("ultimate", "mekanism:ultimate_energy_cube".into())));
        assert_eq!(upgrade_of("mekanism:ultimate_chemical_tank"), None);
        assert_eq!(upgrade_of("mekanism:creative_fluid_tank"), None);
    }

    #[test]
    fn every_slot_finds_a_home_one_tier_up() {
        for (_, machine) in KINDS {
            let mut from = format!("mekanism:{machine}");
            while let Some((_, to)) = upgrade_of(&from) {
                let (a, b) = (layout_of(&from).unwrap(), layout_of(&to).unwrap());
                let map = slot_map(&a, &b);
                assert!(map.iter().all(|m| m.is_some()), "{from} to {to}");
                let mut seen: Vec<usize> = map.iter().flatten().copied().collect();
                seen.sort();
                seen.dedup();
                assert_eq!(seen.len(), a.count, "{from} to {to}: two slots land together");
                from = to;
            }
        }
    }
}
