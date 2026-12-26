//! In-world game tests (docs/E2E.md), registered only when the game runs with `--game-tests`.
//!
//! Horizon's runner places each test's structure (data/mekanism/structure/test/, written by
//! tools/gen_test_structures.py), lets the world run for the test's setup ticks, then calls its
//! function once: so a test here is a setup in a structure plus the checks below. Each result is
//! also printed as `[mekanism-e2e] <id> PASS|FAIL <why>` for tools/e2e/vm_e2e.ps1.

use crate::entity_data::EntityData;
use mod_api::{GameTestContext, GameTestDefinition, GameTestFunction, GameTestResult, Host, HostTransaction, ServerHost, Tag};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Called from `register` with `RegistrationContext::game_tests_enabled`.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// One thing a test expects once its setup ticks have run, at a structure-relative position.
pub enum Check {
    /// The block entity's slot holds at least `min` of `item`.
    Item { pos: [i32; 3], slot: u32, item: &'static str, min: u32 },
    /// The block entity's `energy` is at least `min`.
    EnergyAtLeast { pos: [i32; 3], min: i64 },
    /// The block entity's `energy` is below `max` (it gave energy away).
    EnergyBelow { pos: [i32; 3], max: i64 },
    /// The block's 64-bit energy (`ENERGY_LONG`, unsided) holds at least `min`, and its 32-bit
    /// `ENERGY` view the same clamped to `u32::MAX`.
    EnergyLong { pos: [i32; 3], min: u64 },
    /// The machine takes up to `joules` from a cable above it, by the upgrades it has
    /// (`MachineEnergyContainer.getCapacityAsLong`), and no more.
    EnergyCapacity { pos: [i32; 3], joules: u32 },
    /// A Robit put on the chargepad at `pos` works ([`crate::robit::game_test`]).
    Robit { pos: [i32; 3] },
    /// A full hive put at `pos` gives its honey to the Meka-Tool, and its bee's time is up.
    HiveSheared { pos: [i32; 3] },
    /// Some slot of the first 27 holds at least `min` of `item` (a chest).
    AnyItem { pos: [i32; 3], item: &'static str, min: u32 },
    /// No slot of the first 27 holds `item`, and nothing is in transit there (a transporter):
    /// everything moved on. The failure says what is left, and where a transporter's stacks head.
    NoItem { pos: [i32; 3], item: &'static str },
    /// The block entity's first fluid tank holds at least `min` mB.
    Fluid { pos: [i32; 3], min: u32 },
    /// The fluid tank's valve shows `fluid` falling in (`tank_valve.rs`).
    Valve { pos: [i32; 3], fluid: &'static str },
    /// The block entity's first chemical tank holds at least `min` mB.
    Chemical { pos: [i32; 3], min: u64 },
    /// The block at `pos` is part of a formed multiblock.
    Formed { pos: [i32; 3], kind: Multiblock },
    /// The turbine rotor at `pos` has been told the turbine it turns in and a flow ratio.
    RotorTurns { pos: [i32; 3] },
    /// The block at `pos` stands, and is gone once the one at `support` is taken away.
    HangsOn { pos: [i32; 3], support: [i32; 3] },
    /// The block at `pos` has `property` set to `value` (its `active` state reaching clients).
    State { pos: [i32; 3], property: &'static str, value: &'static str },
    /// The module item (MekaSuit piece, Meka-Tool) in `slot` has at least `min` of `module`.
    Module { pos: [i32; 3], slot: u32, module: &'static str, min: u8 },
    /// The block entity's `slot` is empty.
    Empty { pos: [i32; 3], slot: u32 },
    /// The multiblock's keeper at `pos` gives slot 0's stack of `count` to the cache when it is
    /// broken, and gets it back once, no more.
    KeeperCache { pos: [i32; 3], count: u32 },
    /// The block entity has `count` speed upgrades installed (`upgrade_install.rs`).
    Installed { pos: [i32; 3], count: u32 },
    /// The machine contains the experience of `count` crafts of `recipe` (`xp_containment.rs`).
    Contains { pos: [i32; 3], recipe: &'static str, count: i32 },
    /// The chest's first nine slots, as a 3×3 crafting grid, craft `result` through the game's
    /// recipes (`minecraft:crafting`), and the result kept at least `min` of `item` in its saved
    /// slots (`mekanism:saved_data`; `item` "" for none) and `energy` joules.
    Craft { pos: [i32; 3], result: &'static str, item: &'static str, min: u32, energy: i64 },
    /// The chest's grid crafts `result` with its `component` set to `value` (a typed upgrade or
    /// module, `mekanism:shaped_with_components`), the same stack the structures give machines
    /// and stations; an upgrade must also fit `fits`' upgrade slots, a module be one the
    /// modification station takes.
    CraftTyped { pos: [i32; 3], result: &'static str, component: &'static str, value: &'static str, fits: &'static str },
    /// `/setblock ... air destroy` on the block drops it as `drop`, which kept at least `min` of
    /// `item` in its saved slots and `energy` joules (`keep.rs` `level_drops`), and nothing else.
    Destroyed { pos: [i32; 3], drop: &'static str, item: &'static str, min: u32, energy: i64 },
    /// `/loot spawn ... mine` on the block gives one `drop` with `component`, and the block stays.
    Mined { pos: [i32; 3], drop: &'static str, component: &'static str },
    /// An inferno flame (`flame.rs`) shot from a quarter into the block at `from` along +x of the
    /// structure ends in exactly `ticks` of its ticks, with `block` then at `pos`.
    Flame { from: [i32; 3], ticks: i32, pos: [i32; 3], block: &'static str },
    /// Every baby mob spawned at `pos`, as its egg does, has half its parent's maximum health.
    BabyHealth { pos: [i32; 3] },
    /// A sword held by any baby mob spawned at `pos` counts, as in its parent's hand (#70).
    BabySword { pos: [i32; 3] },
    /// Blocks placed in water at `pos` keep it, a bucket empties and fills them, and they leave it
    /// behind; a tall machine's bounding block above does the same (#69).
    HoldsWater { pos: [i32; 3] },
    /// Stone put in place of the bounding block at `part` takes the machine at `pos` with it.
    BoundingReplaced { pos: [i32; 3], part: [i32; 3] },
    /// An item put in the entangloporter at `pos` is in the one at `to` at once, and out of both
    /// when the transaction is undone.
    Entangled { pos: [i32; 3], to: [i32; 3] },
    /// A baby skeleton that froze is a stray with its gear (`Skeleton`'s conversion).
    BabyFreezes { pos: [i32; 3] },
    /// A balloon let go at `pos` goes to where it should be, two blocks up, as over a flying player.
    BalloonFollows { pos: [i32; 3] },
    /// The arrow in flight at `pos` pops a balloon in its way and is spent; one beside it stays.
    BalloonShot { pos: [i32; 3] },
    /// Exactly `count` entities of `kind` are within two and a half blocks of `pos`.
    Entities { pos: [i32; 3], kind: &'static str, count: usize },
    /// The chest's grid crafts `result`, whose saved tanks hold exactly this chemical and this
    /// fluid (id and mB, "" for none).
    CraftTanks { pos: [i32; 3], result: &'static str, chemical: (&'static str, u64), fluid: (&'static str, u32) },
    /// The locked bin at `pos` holds `count` of `item`, so does its `/clone` at `copy`, and so
    /// does the bin itself once a tier installer made it `to`.
    BinKeeps { pos: [i32; 3], copy: [i32; 3], to: &'static str, item: &'static str, count: u64 },
    /// The dynamic tank with its lowest corner at `pos` holds `amount` mB of fluid, and holds it
    /// again after its wall at `wall`, then that corner itself, was broken and replaced.
    TankRebuilt { pos: [i32; 3], wall: [i32; 3], amount: u64 },
    /// What the open screen of the machine at `pos` shows (its menu data slots) stays when a
    /// tube writes to its saved data between two of its ticks.
    MenuKept { pos: [i32; 3] },
    /// The evaporation tower with its lowest corner at `pos` is at least `above` K warmer than the air.
    TowerWarmer { pos: [i32; 3], above: f64 },
    /// The frequency of the QIO block at `pos` stores exactly `count` of `item`.
    QioStores { pos: [i32; 3], item: &'static str, count: u64 },
}

#[derive(Clone, Copy, Debug)]
pub enum Multiblock {
    DynamicTank,
    InductionMatrix,
    FissionReactor,
    Turbine,
}

pub struct Test {
    /// `mekanism:<id>`, its structure `mekanism:test/<structure>`.
    pub id: &'static str,
    pub structure: &'static str,
    /// Ticks the world runs before the checks (the solar tests rely on the e2e script's
    /// `time set day`).
    pub setup_ticks: i32,
    pub checks: &'static [Check],
    /// Why a known failure is accepted for now: the test still runs, is optional for the
    /// runner and reports `XFAIL` (docs/E2E.md, Known failures).
    pub known_failure: Option<&'static str>,
}

const M: [i32; 3] = [1, 0, 0];
const OPERATION: i32 = 200 + 40;

const fn out(slot: u32, item: &'static str, min: u32) -> Check {
    Check::Item { pos: M, slot, item, min }
}

pub const TESTS: &[Test] = &[
    // The digital miner's ports, all on its bounding blocks (`bounding_ports.rs`): a hopper on
    // top puts replacement blocks in and no others, a transporter pulling at the back takes the
    // mined stone out into a chest and leaves the replacements, a cube beside it powers it, and
    // a comparator on the other side reads its inventory.
    Test {
        id: "bounding/miner_ports",
        structure: "miner_ports",
        setup_ticks: 160,
        checks: &[
            Check::AnyItem { pos: [3, 1, 1], item: "minecraft:dirt", min: 2 },
            Check::AnyItem { pos: [3, 2, 4], item: "minecraft:cobblestone", min: 5 },
            Check::NoItem { pos: [3, 2, 4], item: "minecraft:dirt" },
            Check::AnyItem { pos: [3, 3, 1], item: "minecraft:gravel", min: 1 },
            Check::EnergyAtLeast { pos: [3, 1, 1], min: 1 },
            Check::State { pos: [1, 1, 1], property: "powered", value: "true" },
        ],
        known_failure: None,
    },
    // `#c:ores` names Mekanism's ores too, as NeoForge's own tag does through `#minecraft:ores`.
    Test {
        id: "machine/miner_ore_tag",
        structure: "miner_ore_tag",
        setup_ticks: 200,
        checks: &[Check::AnyItem { pos: [3, 1, 1], item: "mekanism:raw_osmium", min: 1 }],
        known_failure: None,
    },
    // A corner of the miner's upper layer, which doesn't touch the miner itself.
    Test {
        id: "bounding/replaced",
        structure: "miner_ports",
        setup_ticks: 5,
        checks: &[Check::BoundingReplaced { pos: [3, 1, 1], part: [2, 2, 0] }],
        known_failure: None,
    },
    Test {
        id: "machine/entangloporter_shares",
        structure: "entangloporters",
        setup_ticks: 5,
        checks: &[Check::Entangled { pos: [0, 0, 0], to: [2, 0, 0] }],
        known_failure: None,
    },
    // 3.75 blocks to the wall at half a block a tick; fire then on the floor before it.
    Test {
        id: "gear/flame_inferno",
        structure: "flame_inferno",
        setup_ticks: 5,
        checks: &[Check::Flame { from: [0, 1, 0], ticks: 8, pos: [3, 1, 0], block: "minecraft:fire" }],
        known_failure: None,
    },
    Test { id: "machine/enrichment_chamber", structure: "enrichment_chamber", setup_ticks: OPERATION, checks: &[out(1, "mekanism:dust_iron", 2), Check::EnergyCapacity { pos: M, joules: 1_000 }], known_failure: None },
    Test { id: "machine/crusher", structure: "crusher", setup_ticks: OPERATION, checks: &[out(1, "mekanism:dust_osmium", 1)], known_failure: None },
    Test { id: "machine/energized_smelter", structure: "energized_smelter", setup_ticks: OPERATION, checks: &[out(1, "minecraft:stone", 1)], known_failure: None },
    Test { id: "machine/metallurgic_infuser", structure: "metallurgic_infuser", setup_ticks: OPERATION, checks: &[out(2, "mekanism:enriched_iron", 1)], known_failure: None },
    Test { id: "machine/osmium_compressor", structure: "osmium_compressor", setup_ticks: OPERATION, checks: &[out(2, "mekanism:ingot_refined_obsidian", 1)], known_failure: None },
    Test { id: "machine/combiner", structure: "combiner", setup_ticks: OPERATION, checks: &[out(2, "minecraft:deepslate_iron_ore", 1)], known_failure: None },
    Test { id: "machine/purification_chamber", structure: "purification_chamber", setup_ticks: OPERATION, checks: &[out(2, "mekanism:clump_iron", 3), Check::MenuKept { pos: M }], known_failure: None },
    Test { id: "machine/chemical_injection_chamber", structure: "chemical_injection_chamber", setup_ticks: OPERATION, checks: &[out(2, "mekanism:shard_iron", 1)], known_failure: None },
    // The chemical machines' fluid item slots (`FluidInventorySlot`): the container goes on to
    // the output slot, on the separator it stays.
    Test { id: "machine/washer_fluid_slot", structure: "washer_fluid_slot", setup_ticks: 20, checks: &[out(5, "minecraft:bucket", 1), Check::Empty { pos: [1, 0, 0], slot: 4 }, Check::Fluid { pos: [1, 0, 0], min: 1000 }], known_failure: None },
    Test { id: "machine/separator_fluid_slot", structure: "separator_fluid_slot", setup_ticks: 20, checks: &[out(5, "minecraft:bucket", 1), Check::Chemical { pos: [1, 0, 0], min: 1 }], known_failure: None },
    Test { id: "machine/rotary_fluid_slot", structure: "rotary_fluid_slot", setup_ticks: 20, checks: &[out(5, "minecraft:water_bucket", 1), Check::Empty { pos: [1, 0, 0], slot: 4 }], known_failure: None },
    Test { id: "machine/precision_sawmill", structure: "precision_sawmill", setup_ticks: OPERATION, checks: &[out(1, "minecraft:oak_planks", 6)], known_failure: None },
    Test {
        id: "factory/basic_smelting_factory",
        structure: "basic_smelting_factory",
        setup_ticks: OPERATION,
        checks: &[out(3, "minecraft:stone", 1), out(4, "minecraft:stone", 1), out(5, "minecraft:stone", 1)], known_failure: None
    },
    // Auto-sort: 8 iron ores in input 1 only spread 3/3/2 over the processes (`factory_sort.rs`),
    // and with 8 speed upgrades (20 ticks an operation) all of them are enriched: 16 dust, which
    // only a spread makes in outputs 3 and 5.
    Test {
        id: "factory/auto_sort",
        structure: "factory_auto_sort",
        setup_ticks: 120,
        checks: &[out(3, "mekanism:dust_iron", 6), out(4, "mekanism:dust_iron", 6), out(5, "mekanism:dust_iron", 4)],
        known_failure: None,
    },
    // Redstone control: HIGH waits for a signal, LOW stops on one (`canFunction`).
    Test { id: "redstone/high_unpowered", structure: "redstone_high_unpowered", setup_ticks: OPERATION, checks: &[Check::NoItem { pos: M, item: "mekanism:dust_iron" }], known_failure: None },
    Test { id: "redstone/high_powered", structure: "redstone_high_powered", setup_ticks: OPERATION, checks: &[out(1, "mekanism:dust_iron", 2)], known_failure: None },
    Test { id: "redstone/low_powered", structure: "redstone_low_powered", setup_ticks: OPERATION, checks: &[Check::NoItem { pos: M, item: "mekanism:dust_iron" }], known_failure: None },
    // The electric pump takes energy at its back only (`BACK_ONLY`).
    Test { id: "machine/pump_back_energy", structure: "pump_back_energy", setup_ticks: 20, checks: &[Check::EnergyAtLeast { pos: M, min: 1 }], known_failure: None },
    Test { id: "machine/pump_front_energy", structure: "pump_front_energy", setup_ticks: 20, checks: &[Check::EnergyBelow { pos: M, max: 1 }], known_failure: None },
    // So does the laser: not at its front, nor at a side.
    Test { id: "machine/laser_back_energy", structure: "laser_back_energy", setup_ticks: 20, checks: &[Check::EnergyAtLeast { pos: M, min: 1 }], known_failure: None },
    Test { id: "machine/laser_front_energy", structure: "laser_front_energy", setup_ticks: 20, checks: &[Check::EnergyBelow { pos: M, max: 1 }], known_failure: None },
    Test { id: "machine/laser_side_energy", structure: "laser_side_energy", setup_ticks: 20, checks: &[Check::EnergyBelow { pos: M, max: 1 }], known_failure: None },
    // A machine that ejects into one line keeps being fed by another.
    Test { id: "logistics/fed_while_ejecting", structure: "fed_while_ejecting", setup_ticks: 300, checks: &[Check::AnyItem { pos: [4, 0, 0], item: "minecraft:iron_ore", min: 5 }], known_failure: None },
    // A crusher with a full output waits, its input untouched.
    Test {
        id: "machine/crusher_output_full",
        structure: "crusher_output_full",
        setup_ticks: OPERATION,
        checks: &[out(0, "mekanism:ingot_osmium", 3), out(1, "mekanism:dust_osmium", 64), Check::State { pos: M, property: "active", value: "false" }],
        known_failure: None,
    },
    // 500 cobblestone in a locked basic bin.
    Test {
        id: "bin/keeps_contents",
        structure: "bin_keeps",
        setup_ticks: 5,
        checks: &[Check::Mined { pos: [0, 0, 0], drop: "mekanism:basic_bin", component: crate::bins::CONTENTS }, Check::BinKeeps { pos: [0, 0, 0], copy: [2, 0, 0], to: "mekanism:advanced_bin", item: "minecraft:cobblestone", count: 500 }],
        known_failure: None,
    },
    // A chest's items into a drive (`tryImport`: one type every 11 ticks), and only the filtered
    // cobblestone out of it into the other chest.
    Test {
        id: "qio/import_export",
        structure: "qio_import_export",
        setup_ticks: 80,
        checks: &[
            Check::NoItem { pos: [0, 0, 0], item: "minecraft:cobblestone" },
            Check::NoItem { pos: [0, 0, 0], item: "minecraft:dirt" },
            Check::AnyItem { pos: [4, 0, 0], item: "minecraft:cobblestone", min: 20 },
            Check::NoItem { pos: [4, 0, 0], item: "minecraft:dirt" },
            Check::QioStores { pos: [2, 0, 0], item: "minecraft:dirt", count: 7 },
            Check::QioStores { pos: [2, 0, 0], item: "minecraft:cobblestone", count: 0 },
        ],
        known_failure: None,
    },
    Test {
        id: "multiblock/dynamic_tank_rebuilt",
        structure: "dynamic_tank_water",
        setup_ticks: 20,
        checks: &[Check::TankRebuilt { pos: [0, 0, 0], wall: [2, 1, 1], amount: 5_000 }],
        known_failure: None,
    },
    // A fuelwood heater burning coal beside a wall block of the smallest tower,
    // whose controller is lit while it stands.
    Test {
        id: "heat/fuelwood_warms_tower",
        structure: "fuelwood_tower",
        setup_ticks: 160,
        checks: &[Check::State { pos: [0, 0, 1], property: "active", value: "true" }, Check::State { pos: [2, 1, 0], property: "active", value: "true" }, Check::TowerWarmer { pos: [1, 0, 0], above: 5.0 }],
        known_failure: None,
    },
    // 8 speed upgrades: 20 ticks an operation, so 60 ticks make at least two (an unupgraded
    // chamber makes none).
    Test { id: "upgrade/speed", structure: "speed_upgrade", setup_ticks: 60, checks: &[out(1, "mekanism:dust_iron", 4)], known_failure: None },
    // Upgrades put in count only after 20 ticks (`TileComponentUpgrade.UPGRADE_TICKS_REQUIRED`).
    Test { id: "upgrade/install_waits", structure: "upgrade_install", setup_ticks: 10, checks: &[Check::Installed { pos: M, count: 0 }], known_failure: None },
    Test { id: "upgrade/install_done", structure: "upgrade_install", setup_ticks: 30, checks: &[Check::Installed { pos: M, count: 8 }], known_failure: None },
    // An adapter of an older world gives its target item back and keeps watching the type.
    Test {
        id: "qio/old_dashboard",
        structure: "qio_dashboard_old",
        setup_ticks: 5,
        checks: &[
            Check::Item { pos: [0, 0, 0], slot: 47, item: "minecraft:cobblestone", min: 3 },
            Check::Item { pos: [0, 0, 0], slot: 61, item: "minecraft:dirt", min: 2 },
            Check::Item { pos: [0, 0, 0], slot: 74, item: "minecraft:gravel", min: 4 },
            Check::Empty { pos: [0, 0, 0], slot: 2 },
            Check::Empty { pos: [0, 0, 0], slot: 56 },
        ],
        known_failure: None,
    },
    Test { id: "qio/redstone_adapter_ghost", structure: "redstone_adapter_old", setup_ticks: 5, checks: &[Check::Empty { pos: [0, 0, 0], slot: 1 }], known_failure: None },
    Test { id: "upgrade/xp_containment", structure: "xp_containment", setup_ticks: OPERATION, checks: &[Check::Contains { pos: M, recipe: "minecraft:stone", count: 1 }], known_failure: None },
    // 8 energy upgrades: 1 J a tick instead of 5, so the 200 J the chamber starts with (and no
    // power) last one whole operation (an unupgraded chamber stops after 40 ticks).
    Test { id: "upgrade/energy", structure: "energy_upgrade", setup_ticks: OPERATION, checks: &[out(1, "mekanism:dust_iron", 2)], known_failure: None },
    // Crafting gives the typed upgrade and module (task #105: the creative tab had only plain
    // ones): the speed upgrade the `upgrade/speed` structure installs, fitting the chamber, and
    // the energy unit the station installs.
    Test {
        id: "craft/speed_upgrade",
        structure: "craft_speed_upgrade",
        setup_ticks: 1,
        checks: &[Check::CraftTyped { pos: [0, 0, 0], result: "mekanism:upgrade", component: "mekanism:upgrade_type", value: "mekanism:speed", fits: "mekanism:enrichment_chamber" }],
        known_failure: None,
    },
    Test {
        id: "craft/energy_unit",
        structure: "craft_energy_unit",
        setup_ticks: 1,
        checks: &[Check::CraftTyped { pos: [0, 0, 0], result: "mekanism:module", component: "mekanism:module_type", value: "mekanism:energy_unit", fits: "" }],
        known_failure: None,
    },
    Test { id: "mekatool/shears_a_hive", structure: "additions_entities", setup_ticks: 1, checks: &[Check::HiveSheared { pos: [1, 1, 1] }], known_failure: None },
    Test { id: "additions/baby_health", structure: "additions_entities", setup_ticks: 1, checks: &[Check::BabyHealth { pos: [1, 1, 1] }], known_failure: None },
    Test { id: "additions/baby_sword", structure: "additions_entities", setup_ticks: 1, checks: &[Check::BabySword { pos: [1, 1, 1] }], known_failure: None },
    Test { id: "blocks/hold_water", structure: "additions_entities", setup_ticks: 1, checks: &[Check::HoldsWater { pos: [1, 1, 1] }], known_failure: None },
    Test { id: "additions/baby_freezes", structure: "additions_entities", setup_ticks: 1, checks: &[Check::BabyFreezes { pos: [1, 1, 1] }], known_failure: None },
    Test { id: "additions/balloon_follows", structure: "additions_entities", setup_ticks: 1, checks: &[Check::BalloonFollows { pos: [1, 1, 1] }], known_failure: None },
    Test {
        id: "additions/balloon_popped_by_arrow",
        structure: "additions_balloon_arrow",
        setup_ticks: 5,
        checks: &[Check::BalloonShot { pos: [1, 1, 1] }],
        known_failure: None,
    },
    // A plastic road pushes what lies still on it to the south (`BlockPlasticRoad.stepOn`).
    Test {
        id: "additions/plastic_road_pushes",
        structure: "additions_plastic_road",
        setup_ticks: 40,
        checks: &[Check::Entities { pos: [1, 1, 7], kind: "minecraft:item", count: 1 }, Check::Entities { pos: [1, 1, 0], kind: "minecraft:item", count: 0 }],
        known_failure: None,
    },
    // A pig whose head is in a road suffocates there, as in any full block, and leaves its porkchops.
    Test {
        id: "additions/plastic_road_suffocates",
        structure: "additions_plastic_road_pig",
        setup_ticks: 300,
        checks: &[Check::Entities { pos: [1, 1, 1], kind: "minecraft:pig", count: 0 }, Check::Entities { pos: [1, 1, 1], kind: "minecraft:item", count: 1 }],
        known_failure: None,
    },
    Test { id: "entity/robit", structure: "robit_chargepad", setup_ticks: 5, checks: &[Check::Robit { pos: [1, 1, 1] }], known_failure: None },
    // The game's own freezing makes a baby stray of a baby skeleton, not a grown one.
    Test {
        id: "additions/baby_conversion",
        structure: "additions_baby_conversion",
        setup_ticks: 40,
        checks: &[
            Check::Entities { pos: [1, 1, 1], kind: "mekanismadditions:baby_stray", count: 1 },
            Check::Entities { pos: [1, 1, 1], kind: "mekanismadditions:baby_skeleton", count: 0 },
            Check::Entities { pos: [1, 1, 1], kind: "minecraft:stray", count: 0 },
        ],
        known_failure: None,
    },
    // A panel making energy shows it (`setActive(lastProductionAmount > 0)`), which is how its
    // clients hear it.
    Test {
        id: "generator/solar",
        structure: "solar_generator",
        setup_ticks: 40,
        checks: &[Check::EnergyAtLeast { pos: [0, 0, 0], min: 1 }, Check::State { pos: [0, 0, 0], property: "active", value: "true" }],
        known_failure: None,
    },
    Test { id: "generator/advanced_solar", structure: "advanced_solar_generator", setup_ticks: 40, checks: &[Check::EnergyAtLeast { pos: [0, 0, 0], min: 1 }], known_failure: None },
    // In rain (the `rain` environment) a basic panel makes 0.4 a tick, which once rounded to none.
    Test { id: "generator/solar_in_rain", structure: "solar_generator_rain", setup_ticks: 60, checks: &[Check::EnergyAtLeast { pos: [0, 0, 0], min: 1 }], known_failure: None },
    Test { id: "generator/heat", structure: "heat_generator", setup_ticks: 60, checks: &[Check::EnergyAtLeast { pos: M, min: 1 }], known_failure: None },
    // `ResistiveHeater`: energy only on its left and right, buffering four ticks of its usage.
    Test { id: "heater/resistive_side", structure: "resistive_heater_side", setup_ticks: 20, checks: &[Check::EnergyAtLeast { pos: [1, 0, 0], min: 100 }], known_failure: None },
    Test { id: "heater/resistive_front", structure: "resistive_heater_front", setup_ticks: 20, checks: &[Check::EnergyBelow { pos: [1, 0, 0], max: 1 }], known_failure: None },
    // `HeatNetwork`: two conductors carry a heater's heat to the bottom of a heat generator,
    // which has no other source of energy.
    Test { id: "heat/conductor_line", structure: "heat_conductor_line", setup_ticks: 100, checks: &[Check::EnergyAtLeast { pos: [3, 1, 0], min: 1 }], known_failure: None },
    Test { id: "energy_cube/charges", structure: "energy_cube_charges", setup_ticks: 20, checks: &[Check::EnergyAtLeast { pos: M, min: 1 }], known_failure: None },
    Test {
        id: "energy_cube/discharges",
        structure: "energy_cube_discharges",
        setup_ticks: OPERATION,
        checks: &[Check::EnergyBelow { pos: [0, 0, 0], max: 1_000_000 }, out(1, "mekanism:dust_iron", 2)], known_failure: None
    },
    // Systems: what the transmitters carry, and multiblocks forming.
    Test { id: "system/universal_cable", structure: "universal_cable", setup_ticks: OPERATION, checks: &[Check::Item { pos: [3, 0, 0], slot: 1, item: "mekanism:dust_iron", min: 2 }], known_failure: None },
    Test { id: "system/mechanical_pipe", structure: "mechanical_pipe", setup_ticks: 60, checks: &[Check::Fluid { pos: [0, 0, 0], min: 1 }], known_failure: None },
    Test { id: "system/fluid_tank_valve", structure: "mechanical_pipe", setup_ticks: 10, checks: &[Check::Valve { pos: [0, 0, 0], fluid: "minecraft:water" }], known_failure: None },
    Test { id: "system/fluid_tank_bucket", structure: "fluid_tank_bucket", setup_ticks: 20, checks: &[Check::Item { pos: [0, 0, 0], slot: 1, item: "minecraft:water_bucket", min: 1 }], known_failure: None },
    Test { id: "system/pressurized_tube", structure: "pressurized_tube", setup_ticks: 60, checks: &[Check::Chemical { pos: [2, 0, 0], min: 1 }], known_failure: None },
    // `ChemicalInventorySlot.fillTank` / `drainTank`: a filled tank item empties into the tank.
    Test { id: "system/chemical_tank_item", structure: "chemical_tank_item", setup_ticks: 60, checks: &[Check::Chemical { pos: [0, 0, 0], min: 3000 }], known_failure: None },
    // Ten basic cables share one buffer: the far cube gets the first cable's 400 J a tick
    // within a tick or two (hop by hop, a few ticks would bring it next to nothing).
    Test { id: "system/cable_network", structure: "cable_network", setup_ticks: 12, checks: &[Check::EnergyAtLeast { pos: [11, 0, 0], min: 2_000 }], known_failure: None },
    Test { id: "system/cable_none_side", structure: "cable_none_side", setup_ticks: 20, checks: &[Check::EnergyBelow { pos: [3, 0, 0], max: 1 }], known_failure: None },
    Test { id: "system/cable_push_side", structure: "cable_push_side", setup_ticks: 20, checks: &[Check::EnergyBelow { pos: [2, 0, 0], max: 1 }], known_failure: None },
    Test { id: "system/fluid_tank_item", structure: "fluid_tank_item", setup_ticks: 20, checks: &[Check::Fluid { pos: [0, 0, 0], min: 1_000 }], known_failure: None },
    Test { id: "system/pipe_pull", structure: "pipe_pull", setup_ticks: 40, checks: &[Check::Fluid { pos: [3, 0, 0], min: 1 }], known_failure: None },
    // A machine destroyed by a command drops one item holding its slots and energy.
    Test {
        id: "system/setblock_destroy",
        structure: "setblock_destroy",
        setup_ticks: 5,
        checks: &[
            Check::Mined { pos: [0, 0, 0], drop: "mekanism:energized_smelter", component: crate::keep::COMPONENT },
            Check::Destroyed { pos: [0, 0, 0], drop: "mekanism:energized_smelter", item: "minecraft:dirt", min: 7, energy: 1_000 },
        ],
        known_failure: None,
    },
    Test {
        id: "system/logistical_transporter",
        structure: "logistical_transporter",
        setup_ticks: 160,
        // A vanilla chest's slots are read through its items capability: `item_slot` found none
        // there, which made this test fail although the line delivered.
        checks: &[
            Check::NoItem { pos: [0, 0, 0], item: "minecraft:cobblestone" },
            Check::NoItem { pos: [1, 0, 0], item: "minecraft:cobblestone" },
            Check::AnyItem { pos: [2, 0, 0], item: "minecraft:cobblestone", min: 4 },
        ],
        known_failure: None,
    },
    Test {
        id: "system/transporter_long_line",
        structure: "transporter_long_line",
        setup_ticks: 160,
        checks: &[
            Check::NoItem { pos: [0, 0, 0], item: "minecraft:cobblestone" },
            Check::AnyItem { pos: [25, 0, 0], item: "minecraft:cobblestone", min: 4 },
        ],
        known_failure: None,
    },
    Test { id: "multiblock/dynamic_tank", structure: "dynamic_tank", setup_ticks: 20, checks: &[Check::Formed { pos: [0, 0, 0], kind: Multiblock::DynamicTank }], known_failure: None },
    // The twelve filter rows of an old sorter work on as a list, their slots emptied.
    Test {
        id: "system/sorter_legacy_filters",
        structure: "sorter_legacy_filters",
        setup_ticks: 60,
        checks: &[
            Check::AnyItem { pos: [2, 0, 0], item: "minecraft:cobblestone", min: 7 },
            Check::AnyItem { pos: [0, 0, 0], item: "minecraft:dirt", min: 5 },
            Check::Empty { pos: [1, 0, 0], slot: 0 },
        ],
        known_failure: None,
    },
    // Fourteen filters: the last takes 5 of 7 gravel (then fewer than its min of 2 never stay:
    // the other 2 follow), a disabled one nothing, an exact one no damaged sword, a fuzzy axe and
    // an exactly damaged pickaxe go.
    Test {
        id: "system/sorter_filter_list",
        structure: "sorter_filter_list",
        setup_ticks: 80,
        checks: &[
            Check::AnyItem { pos: [2, 0, 0], item: "minecraft:gravel", min: 7 },
            Check::AnyItem { pos: [2, 0, 0], item: "minecraft:iron_axe", min: 1 },
            Check::AnyItem { pos: [2, 0, 0], item: "minecraft:iron_pickaxe", min: 1 },
            Check::AnyItem { pos: [0, 0, 0], item: "minecraft:iron_sword", min: 1 },
            Check::AnyItem { pos: [0, 0, 0], item: "minecraft:dirt", min: 5 },
        ],
        known_failure: None,
    },
    // A glow panel on a wall and one on a ceiling fall when the block behind them goes.
    Test {
        id: "system/glow_panel_support",
        structure: "glow_panel_support",
        setup_ticks: 5,
        checks: &[Check::HangsOn { pos: [1, 1, 0], support: [0, 1, 0] }, Check::HangsOn { pos: [2, 0, 0], support: [2, 1, 0] }],
        known_failure: None,
    },
    Test { id: "multiblock/induction_matrix", structure: "induction_matrix", setup_ticks: 20, checks: &[Check::Formed { pos: [0, 0, 0], kind: Multiblock::InductionMatrix }], known_failure: None },
    // The slots belong to the tank: a water bucket in another casing (as worlds before 0.5.0
    // have them) moves to the lowest corner, which empties it into the tank.
    Test {
        id: "multiblock/dynamic_tank_slots",
        structure: "dynamic_tank_slots",
        setup_ticks: 20,
        checks: &[Check::Empty { pos: [2, 0, 0], slot: 0 }, Check::Empty { pos: [0, 0, 0], slot: 0 }, Check::Item { pos: [0, 0, 0], slot: 1, item: "minecraft:bucket", min: 1 }],
        known_failure: None,
    },
    // An item in the matrix's slot survives its keeper: into the cache and back, once.
    Test {
        id: "multiblock/induction_matrix_slots",
        structure: "induction_matrix_slots",
        setup_ticks: 45,
        checks: &[Check::Empty { pos: [3, 0, 0], slot: 0 }, Check::KeeperCache { pos: [0, 0, 0], count: 5 }],
        known_failure: None,
    },
    // 250 kJ of an ultimate cell's matrix, kept in its corner as before 0.6.0: the cell takes it,
    // and its port answers it through `ENERGY_LONG` and the 32-bit key. A shape not found is asked for again
    // after a second (`cuboid::cached`), so the cell may get it a second late.
    Test {
        id: "multiblock/induction_matrix_kept_energy",
        structure: "induction_matrix_energy",
        setup_ticks: 45,
        checks: &[Check::EnergyLong { pos: [1, 1, 0], min: 250_000 }, Check::EnergyAtLeast { pos: [1, 1, 1], min: 250_000 }],
        known_failure: None,
    },
    Test { id: "multiblock/fission_reactor", structure: "fission_reactor", setup_ticks: 20, checks: &[Check::Formed { pos: [0, 0, 0], kind: Multiblock::FissionReactor }], known_failure: None },
    Test { id: "multiblock/industrial_turbine", structure: "industrial_turbine", setup_ticks: 20, checks: &[Check::Formed { pos: [0, 0, 0], kind: Multiblock::Turbine }, Check::RotorTurns { pos: [2, 1, 2] }], known_failure: None },
    // The modification station installs a module from its module slot into the Meka-Tool in its
    // container slot after 10 ticks: a bare tool (as crafted and put in by hand), and a charged
    // one already holding modules (as the showcase world's, whose write-back Horizon refused).
    Test {
        id: "station/install",
        structure: "station_install",
        setup_ticks: 40,
        checks: &[Check::Module { pos: M, slot: 1, module: "mekanism:excavation_escalation_unit", min: 1 }, Check::Empty { pos: M, slot: 0 }],
        known_failure: None,
    },
    Test {
        id: "station/install_charged",
        structure: "station_install_charged",
        setup_ticks: 40,
        checks: &[Check::Module { pos: M, slot: 1, module: "mekanism:silk_touch_unit", min: 1 }, Check::Empty { pos: M, slot: 0 }],
        known_failure: None,
    },
    // An energy unit, as crafted, into a MekaSuit bodyarmor.
    Test {
        id: "station/install_energy_unit",
        structure: "station_install_energy_unit",
        setup_ticks: 40,
        checks: &[Check::Module { pos: M, slot: 1, module: "mekanism:energy_unit", min: 1 }, Check::Empty { pos: M, slot: 0 }],
        known_failure: None,
    },
    // Tier-up crafting (`mek_data`, `RecipeUpgradeData`): an energized smelter holding five raw
    // iron becomes a basic smelting factory holding them in an input; a charged basic energy
    // cube becomes an advanced one keeping its energy.
    Test {
        id: "craft/tier_up_keeps_items",
        structure: "craft_smelting_factory",
        setup_ticks: 1,
        checks: &[Check::Craft { pos: [0, 0, 0], result: "mekanism:basic_smelting_factory", item: "minecraft:raw_iron", min: 5, energy: 0 }],
        known_failure: None,
    },
    Test {
        id: "craft/tier_up_keeps_energy",
        structure: "craft_energy_cube",
        setup_ticks: 1,
        checks: &[Check::Craft { pos: [0, 0, 0], result: "mekanism:advanced_energy_cube", item: "", min: 0, energy: 4_000 }],
        known_failure: None,
    },
    // `ResourceRecipeData`: a filled tank a tier up, and a filled chemical tank and a filled
    // fluid tank into one machine that has both.
    Test {
        id: "craft/tier_up_keeps_chemical",
        structure: "craft_chemical_tank",
        setup_ticks: 1,
        checks: &[Check::CraftTanks { pos: [0, 0, 0], result: "mekanism:advanced_chemical_tank", chemical: ("mekanism:hydrogen", 8_000), fluid: ("", 0) }],
        known_failure: None,
    },
    Test {
        id: "craft/two_tanks_into_one_machine",
        structure: "craft_rotary",
        setup_ticks: 1,
        checks: &[Check::CraftTanks {
            pos: [0, 0, 0],
            result: "mekanism:rotary_condensentrator",
            chemical: ("mekanism:hydrogen", 5_000),
            fluid: ("minecraft:water", 4_000),
        }],
        known_failure: None,
    },
];

/// The chest's grid at `rel` crafted through the game's recipes, which must make `result`.
fn craft_grid(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], result: &str) -> Result<mod_api::ItemStack, String> {
    let pos = context.absolute_pos(rel);
    let cap = context.level.capability(host, &mod_api::ITEMS, pos, None).ok_or_else(|| format!("no items at {rel:?}"))?;
    let slots: Vec<Option<mod_api::ItemStack>> = (0..9)
        .map(|slot| {
            let n = cap.amount(host, slot);
            cap.resource(host, slot).filter(|_| n > 0).and_then(|r| r.to_stack(1))
        })
        .collect();
    let id = mod_api::Identifier::parse("minecraft:crafting").map_err(|e| format!("{e:?}"))?;
    let found = context
        .level
        .recipe_for(&*host, &id, &mod_api::RecipeInput::Crafting { width: 3, height: 3, slots: slots.clone() })
        .map_err(|e| format!("recipe lookup failed: {e:?}"))?;
    let Some(found) = found else {
        let grid: Vec<String> = slots.iter().map(|s| s.as_ref().map_or("-".into(), |s| s.item().id(&*host))).collect();
        return Err(format!("no recipe for {grid:?}"));
    };
    let out = found.output;
    let out_id = out.item().id(&*host);
    if out_id != result {
        return Err(format!("crafted {out_id}, expected {result}"));
    }
    Ok(out)
}

/// [`Check::CraftTyped`].
fn craft_typed(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], result: &str, component: &str, value: &str, fits: &str) -> Result<(), String> {
    let out = craft_grid(host, context, rel, result)?;
    let comps = out.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    match comps.get(&component.into()) {
        Some(Tag::String(v)) if v.to_string_lossy() == value => {}
        other => return Err(format!("crafted {result} has {component} {other:?}, expected {value} (components {comps:?})")),
    }
    if result == crate::modules::MODULE_ITEM {
        if crate::modules::module_type(&out).as_deref() != Some(value) {
            return Err(format!("crafted module reads as {:?}, expected {value}", crate::modules::module_type(&out)));
        }
    } else if crate::machines::upgrade_type(&*host, &out).as_deref() != Some(value) {
        return Err(format!("crafted upgrade reads as {:?}, expected {value}", crate::machines::upgrade_type(&*host, &out)));
    } else if !fits.is_empty() && !crate::machines::upgrade_fits(&*host, fits, &out) {
        return Err(format!("crafted {value} upgrade doesn't fit {fits}"));
    }
    Ok(())
}

/// [`Check::Craft`]: crafts the chest's grid and reads what the result kept.
fn craft(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], result: &str, item: &str, min: u32, energy: i64) -> Result<(), String> {
    let out = craft_grid(host, context, rel, result)?;
    kept(&out, result, item, min, energy)
}

/// [`Check::HangsOn`]: takes `support` away by command and looks whether the block fell.
fn hangs_on(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], support: [i32; 3]) -> Result<(), String> {
    let (pos, on) = (context.absolute_pos(rel), context.absolute_pos(support));
    let id = |host: &dyn ServerHost| host.level(host.dimension()).and_then(|l| l.block_state(host, pos)).map(|s| s.block().id(host).to_string());
    let before = id(&*host);
    if before.as_deref().is_none_or(|b| b == "minecraft:air") {
        return Err(format!("nothing stands at {rel:?} ({before:?})"));
    }
    let _ = host.commands().run_command_with_output(&format!("setblock {} {} {} minecraft:air", on[0], on[1], on[2]));
    match id(&*host).as_deref() {
        Some("minecraft:air") => Ok(()),
        after => Err(format!("{after:?} still hangs at {rel:?} without {support:?}")),
    }
}

/// The items lying about `pos`, taken away.
fn dropped_at(host: &mut dyn ServerHost, context: &GameTestContext, pos: [i32; 3]) -> Vec<mod_api::ItemStack> {
    let at = pos.map(f64::from);
    let found = context.level.entities_in(&*host, at.map(|v| v - 1.0), at.map(|v| v + 2.0)).unwrap_or_default();
    let mut out = Vec::new();
    for entity in found {
        if let Some(stack) = host.item_entity(entity).and_then(|i| i.stack(&*host)) {
            out.push(stack);
            let _ = entity.discard(host);
        }
    }
    out
}

/// [`Check::Mined`].
fn mined(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], drop: &str, component: &str) -> Result<(), String> {
    let pos = context.absolute_pos(rel);
    let ran = host.commands().run_command_with_output(&format!("loot spawn {0} {1} {2} mine {0} {1} {2}", pos[0], pos[1], pos[2]));
    if !ran.success {
        return Err(format!("loot mine failed: {:?}", ran.feedback));
    }
    let stacks = dropped_at(host, context, pos);
    match stacks.as_slice() {
        [one] if one.item().id(&*host) == drop => {
            let comps = one.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
            if comps.contains_key(&component.into()) { Ok(()) } else { Err(format!("mined {drop} has no {component}: {comps:?}")) }
        }
        _ => Err(format!("mined {:?}, expected only {drop}", stacks.iter().map(|s| s.item().id(&*host).to_string()).collect::<Vec<_>>())),
    }
}

/// [`Check::Destroyed`]: destroys the block by command and reads its drop off the ground.
fn destroyed(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], drop: &str, item: &str, min: u32, energy: i64) -> Result<(), String> {
    let pos = context.absolute_pos(rel);
    let ran = host.commands().run_command_with_output(&format!("setblock {} {} {} minecraft:air destroy", pos[0], pos[1], pos[2]));
    if !ran.success {
        return Err(format!("setblock destroy failed: {:?}", ran.feedback));
    }
    let at = pos.map(f64::from);
    let found = context
        .level
        .entities_in(&*host, at.map(|v| v - 1.0), at.map(|v| v + 2.0))
        .ok_or("no entity lookup")?;
    let stacks: Vec<mod_api::ItemStack> = found.into_iter().filter_map(|e| host.item_entity(e)).filter_map(|i| i.stack(&*host)).collect();
    let ids: Vec<String> = stacks.iter().map(|s| s.item().id(&*host).to_string()).collect();
    match stacks.as_slice() {
        [one] if ids[0] == drop => kept(one, drop, item, min, energy),
        _ => Err(format!("dropped {ids:?}, expected only {drop}")),
    }
}

/// Whether a machine item kept `min` of `item` in its saved slots and `energy` joules.
fn kept(out: &mod_api::ItemStack, result: &str, item: &str, min: u32, energy: i64) -> Result<(), String> {
    let comps = out.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    if !item.is_empty() {
        let saved = match comps.get(&crate::keep::COMPONENT.into()) {
            Some(Tag::Compound(c)) => c.clone(),
            _ => mod_api::Compound::new(),
        };
        let kept: u32 = match saved.get(&"items".into()) {
            Some(Tag::List(list)) => list
                .iter()
                .filter_map(|e| match e {
                    Tag::Compound(c) => match c.get(&"item".into()) {
                        Some(Tag::Compound(i)) if i.get(&"id".into()) == Some(&Tag::String(item.into())) => match i.get(&"count".into()) {
                            Some(Tag::Int(n)) => Some((*n).max(0) as u32),
                            _ => Some(1),
                        },
                        _ => None,
                    },
                    _ => None,
                })
                .sum(),
            _ => 0,
        };
        if kept < min {
            return Err(format!("{result} kept {kept}x {item}, expected {min} (components {comps:?})"));
        }
    }
    let joules = crate::energy_items::stored(out).unwrap_or(0);
    if joules < energy {
        return Err(format!("{result} kept {joules} J, expected at least {energy}"));
    }
    Ok(())
}

/// [`Check::CraftTanks`].
fn craft_tanks(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], result: &str, chemical: (&str, u64), fluid: (&str, u32)) -> Result<(), String> {
    let out = craft_grid(host, context, rel, result)?;
    let comps = out.components().map(|c| c.as_nbt().clone()).unwrap_or_default();
    let saved = match comps.get(&crate::keep::COMPONENT.into()) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => mod_api::Compound::new(),
    };
    let has = (crate::chem_items::saved_tank(&saved).unwrap_or_default(), crate::fluid_tank_item::saved_fluid(&saved).unwrap_or_default());
    if has == ((chemical.0.to_owned(), chemical.1), (fluid.0.to_owned(), fluid.1)) {
        Ok(())
    } else {
        Err(format!("{result} kept {has:?}, expected {chemical:?} and {fluid:?} (components {comps:?})"))
    }
}

/// Puts `block` at `pos` by command, and lets the multiblocks look at the world again.
fn set_block(host: &mut dyn ServerHost, pos: [i32; 3], block: &str) -> Result<(), String> {
    let ran = host.commands().run_command_with_output(&format!("setblock {} {} {} {block}", pos[0], pos[1], pos[2]));
    crate::cuboid::forget();
    if ran.success { Ok(()) } else { Err(format!("setblock {block} failed: {:?}", ran.feedback)) }
}

/// [`Check::BinKeeps`].
fn bin_keeps(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], copy: [i32; 3], to: &str, item: &str, count: u64) -> Result<(), String> {
    let (level, pos, copy) = (context.level, context.absolute_pos(rel), context.absolute_pos(copy));
    let block = |host: &dyn Host, at| level.block(host, at).map(|b| b.id(host).to_string()).unwrap_or_default();
    let holds = |host: &dyn Host, at, what: &str| match crate::bins::held_at(host, level, at) {
        Some((id, n, true)) if id == item && n == count => Ok(()),
        other => Err(format!("{what} ({}) holds {other:?}, expected {count}x {item}, locked", block(host, at))),
    };
    holds(&*host, pos, "the bin")?;
    let [x, y, z] = pos;
    let ran = host.commands().run_command_with_output(&format!("clone {x} {y} {z} {x} {y} {z} {} {} {}", copy[0], copy[1], copy[2]));
    if !ran.success {
        return Err(format!("clone failed: {:?}", ran.feedback));
    }
    holds(&*host, copy, "its clone")?;
    let from = block(&*host, pos);
    crate::installers::install(host, pos, &from, to).ok_or_else(|| format!("{from} didn't become {to}"))?;
    let now = block(&*host, pos);
    if now != to {
        return Err(format!("the installer made {now}, expected {to}"));
    }
    holds(&*host, pos, "the upgraded bin")
}

/// What the tick of the member at `pos` of a structure does with its caches.
fn member_tick(host: &mut dyn ServerHost, level: mod_api::LevelRef, family: &'static str, c: crate::cuboid::Cuboid, pos: [i32; 3]) -> Result<(), String> {
    let entity = host.block_entity(level, pos).ok_or_else(|| format!("no block entity at {pos:?}"))?;
    let mut nbt = entity.data(&*host).unwrap_or_default();
    crate::mb_cache::restore(host, level, family, c.min, c.max, c.min, pos, &mut nbt);
    entity.merge(host, nbt).map(|_| ()).map_err(|e| format!("the block at {pos:?} refuses its data: {e:?}"))
}

/// [`Check::MenuKept`].
fn menu_kept(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3]) -> Result<(), String> {
    let (level, pos) = (context.level, context.absolute_pos(rel));
    let slots = |host: &dyn Host| host.block_entity(level, pos).and_then(|e| e.data_slots(host)).unwrap_or_default();
    let before = slots(&*host);
    if before.iter().all(|v| *v == 0) {
        return Err(format!("the menu data at {rel:?} is empty before the write: {before:?}"));
    }
    let entity = host.block_entity(level, pos).ok_or("no block entity")?;
    let mut tank = crate::chemical::ChemicalTank::new(1_000);
    tank.insert("mekanism:oxygen", 7, false);
    let mut patch = mod_api::Compound::new();
    patch.insert("chemicals".into(), crate::tanks::chemicals_tag(&[tank]));
    match entity.merge(host, patch) {
        Ok(true) => {}
        other => return Err(format!("the write changed nothing: {other:?}")),
    }
    let after = slots(&*host);
    if after == before { Ok(()) } else { Err(format!("the menu data went from {before:?} to {after:?}")) }
}

/// [`Check::TankRebuilt`]: the wall by command, the corner as when a player breaks it
/// (`mb_cache::break_block` before the block goes, `restore` in the new corner's tick).
fn tank_rebuilt(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], wall: [i32; 3], amount: u64) -> Result<(), String> {
    const CASING: &str = "mekanism:dynamic_tank";
    let (level, pos, wall) = (context.level, context.absolute_pos(rel), context.absolute_pos(wall));
    let formed = |host: &dyn Host| crate::dynamic_tank::tank_at(host, level, pos);
    let data = |host: &dyn Host| host.block_entity(level, pos).and_then(|e| e.data(host)).unwrap_or_default();
    let held = |nbt: &mod_api::Compound, when: &str| match crate::dynamic_tank::Contents::read(nbt).amount {
        n if n == amount => Ok(()),
        n => Err(format!("{when}, the tank holds {n} mB, expected {amount}")),
    };
    formed(&*host).ok_or("no tank formed")?;
    held(&data(&*host), "at first")?;
    set_block(host, wall, "minecraft:air")?;
    if formed(&*host).is_some() {
        return Err("the tank is still formed with a wall gone".into());
    }
    set_block(host, wall, CASING)?;
    formed(&*host).ok_or("the tank didn't form again with its wall back")?;
    held(&data(&*host), "with its wall back")?;
    crate::mb_cache::break_block(host, pos);
    set_block(host, pos, "minecraft:air")?;
    set_block(host, pos, CASING)?;
    let tank = formed(&*host).ok_or("the tank didn't form again with its corner back")?;
    // The new corner knows nothing of the tank; the wall beside it does, and brings it back.
    member_tick(host, level, "dynamic_tank", tank, pos)?;
    held(&data(&*host), "with a new corner").err().ok_or("the new corner has the contents by itself")?;
    member_tick(host, level, "dynamic_tank", tank, [pos[0], pos[1], pos[2] + 1])?;
    held(&data(&*host), "with its corner back")
}

/// [`Check::TowerWarmer`].
fn tower_warmer(host: &dyn Host, context: &GameTestContext, rel: [i32; 3], above: f64) -> Result<(), String> {
    let pos = context.absolute_pos(rel);
    crate::evaporation::tower_at(host, context.level, pos).ok_or_else(|| format!("no tower at {rel:?}"))?;
    let data = host.block_entity(context.level, pos).and_then(|e| e.data(host)).unwrap_or_default();
    let temperature = match data.get(&"evaporation".into()) {
        Some(Tag::Compound(c)) => crate::heat::double(c, "temperature"),
        _ => None,
    };
    let air = crate::heat::ambient_at(host, context.level, pos);
    if temperature.is_some_and(|t| t >= air + above) { Ok(()) } else { Err(format!("the tower is at {temperature:?} K, the air at {air} K, expected {above} K more")) }
}

/// [`Check::QioStores`].
fn qio_stores(host: &dyn Host, context: &GameTestContext, rel: [i32; 3], item: &str, count: u64) -> Result<(), String> {
    let freq = crate::qio::block_frequency(host, context.level, context.absolute_pos(rel)).ok_or_else(|| format!("no frequency at {rel:?}"))?;
    let (all, capacity, _) = crate::qio::stored(host, &freq);
    let id = Some(&Tag::String(item.into()));
    let have: u64 = all.iter().filter(|(i, _)| i.get(&"id".into()) == id).map(|(_, n)| n).sum();
    if have == count && capacity > 0 { Ok(()) } else { Err(format!("{freq} stores {have}x {item} of {capacity} items, expected {count} ({all:?})")) }
}

struct Run(&'static Test);

impl GameTestFunction for Run {
    fn run(&self, host: &mut dyn ServerHost, context: &GameTestContext) -> GameTestResult {
        let failures: Vec<String> = self
            .0
            .checks
            .iter()
            .filter_map(|c| {
                if let Check::Craft { pos, result, item, min, energy } = c {
                    return craft(host, context, *pos, result, item, *min, *energy).err();
                }
                if let Check::CraftTyped { pos, result, component, value, fits } = c {
                    return craft_typed(host, context, *pos, result, component, value, fits).err();
                }
                if let Check::Destroyed { pos, drop, item, min, energy } = c {
                    return destroyed(host, context, *pos, drop, item, *min, *energy).err();
                }
                if let Check::Mined { pos, drop, component } = c {
                    return mined(host, context, *pos, drop, component).err();
                }
                if let Check::HangsOn { pos, support } = c {
                    return hangs_on(host, context, *pos, *support).err();
                }
                if let Check::EnergyLong { pos, min } = c {
                    return energy_long(host, context, *pos, *min).err();
                }
                if let Check::EnergyCapacity { pos, joules } = c {
                    return energy_capacity(host, context, *pos, *joules).err();
                }
                if let Check::KeeperCache { pos, count } = c {
                    return keeper_cache(host, context, *pos, *count).err();
                }
                if let Check::Flame { from, ticks, pos, block } = c {
                    return flame(host, context, *from, *ticks, *pos, block).err();
                }
                if let Check::BoundingReplaced { pos, part } = c {
                    return bounding_replaced(host, context, *pos, *part).err();
                }
                if let Check::Entangled { pos, to } = c {
                    return entangled(host, context, *pos, *to).err();
                }
                if let Check::BabyHealth { pos } = c {
                    return baby_health(host, context, *pos).err();
                }
                if let Check::BabySword { pos } = c {
                    return baby_sword(host, context, *pos).err();
                }
                if let Check::HoldsWater { pos } = c {
                    return holds_water(host, context, *pos).err();
                }
                if let Check::Robit { pos } = c {
                    return crate::robit::game_test(host, context.level, context.absolute_pos(*pos)).err();
                }
                if let Check::HiveSheared { pos } = c {
                    return hive_sheared(host, context, *pos).err();
                }
                if let Check::CraftTanks { pos, result, chemical, fluid } = c {
                    return craft_tanks(host, context, *pos, result, *chemical, *fluid).err();
                }
                if let Check::BinKeeps { pos, copy, to, item, count } = c {
                    return bin_keeps(host, context, *pos, *copy, to, item, *count).err();
                }
                if let Check::MenuKept { pos } = c {
                    return menu_kept(host, context, *pos).err();
                }
                if let Check::TankRebuilt { pos, wall, amount } = c {
                    return tank_rebuilt(host, context, *pos, *wall, *amount).err();
                }
                if let Check::TowerWarmer { pos, above } = c {
                    return tower_warmer(&*host, context, *pos, *above).err();
                }
                if let Check::QioStores { pos, item, count } = c {
                    return qio_stores(&*host, context, *pos, item, *count).err();
                }
                if let Check::BalloonFollows { pos } = c {
                    return crate::balloons::follows(host, context.level, centre(context, *pos)).err();
                }
                if let Check::BalloonShot { pos } = c {
                    return crate::balloons::shot(host, context.level, centre(context, *pos)).err();
                }
                if let Check::BabyFreezes { pos } = c {
                    return crate::baby_mobs::freezes(host, context.level, centre(context, *pos)).err();
                }
                if let Check::Entities { pos, kind, count } = c {
                    return entities(&*host, context, *pos, kind, *count).err();
                }
                let via_items = match c {
                    Check::AnyItem { pos, item, .. } | Check::NoItem { pos, item } => held(host, context, *pos, item),
                    _ => None,
                };
                check(&*host, context, c, via_items).err()
            })
            .collect();
        let id = format!("mekanism:{}", self.0.id);
        if failures.is_empty() {
            eprintln!("[mekanism-e2e] {id} PASS");
            GameTestResult::Pass
        } else {
            let why = failures.join("; ");
            let status = if self.0.known_failure.is_some() { "XFAIL" } else { "FAIL" };
            eprintln!("[mekanism-e2e] {id} {status} {why}");
            GameTestResult::Fail(why)
        }
    }
}

fn energy(nbt: &mod_api::Compound) -> i64 {
    crate::power::energy_of(nbt)
}

/// [`Check::KeeperCache`], on an induction matrix.
fn keeper_cache(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], count: u32) -> Result<(), String> {
    let pos = context.absolute_pos(rel);
    let c = crate::induction::matrix_at(&*host, context.level, pos).ok_or("no matrix")?.cuboid;
    let held = |host: &dyn Host| host.block_entity(context.level, pos).and_then(|e| e.item_slot(host, 0).ok().flatten()).map_or(0, |s| s.count());
    let before = held(&*host);
    crate::mb_slots::break_block(host, pos);
    let after = held(&*host);
    // A new corner in its place: the wall beside it remembers the matrix.
    for id in ["minecraft:air", "mekanism:induction_casing"] {
        set_block(host, pos, id)?;
    }
    for at in [pos, [pos[0], pos[1], pos[2] + 1]] {
        member_tick(host, context.level, "induction", c, at)?;
    }
    let mut back = Vec::new();
    for _ in 0..2 {
        let (mut items, mut nbt) = (vec![None, None], mod_api::Compound::new());
        crate::mb_slots::settle(host, "induction", c.min, c.max, c.min, pos, &mut items, &mut nbt);
        back.push(items[0].as_ref().map_or(0, |s| s.count()));
    }
    if (before, after, back.as_slice()) == (count, 0, &[count, 0]) {
        Ok(())
    } else {
        Err(format!("the keeper held {before}, {after} once broken, and got back {back:?}; expected {count}, 0 and [{count}, 0]"))
    }
}

/// [`Check::Flame`]: ticks the flame itself, within this one game tick.
fn flame(host: &mut dyn ServerHost, context: &GameTestContext, from: [i32; 3], ticks: i32, pos: [i32; 3], block: &str) -> Result<(), String> {
    let (a, b) = (context.absolute_pos(from), context.absolute_pos([from[0] + 1, from[1], from[2]]));
    let motion: [f64; 3] = std::array::from_fn(|i| f64::from(b[i] - a[i]) * 0.5);
    let shot = crate::flame::Flame { mode: crate::weapons::Mode::Inferno, owner: None, left_owner: true, motion, born: 0 };
    let at = std::array::from_fn(|i| f64::from(a[i]) + 0.5 - motion[i] * 0.5);
    let e = crate::flame::spawn(host, context.level, at, [0.0, 0.0], &shot).ok_or("no flame spawned")?;
    let mut age = 0;
    while e.is_alive(&*host) == Some(true) && age <= crate::flame::LIFESPAN {
        age += 1;
        crate::flame::tick(host, context.level, e, age);
    }
    let found = context.level.block(&*host, context.absolute_pos(pos)).map(|b| b.id(&*host).to_string()).unwrap_or_default();
    if age != ticks || found != block {
        return Err(format!("the flame ended after {age} ticks with {found} at {pos:?}, expected {ticks} and {block}"));
    }
    Ok(())
}

/// [`Check::BoundingReplaced`].
fn bounding_replaced(host: &mut dyn ServerHost, context: &GameTestContext, main: [i32; 3], part: [i32; 3]) -> Result<(), String> {
    let id = |host: &dyn ServerHost, rel: [i32; 3]| context.level.block(host, context.absolute_pos(rel)).map(|b| b.id(host).to_string()).unwrap_or_default();
    if id(host, part) != crate::bounding::BOUNDING {
        return Err(format!("{} at {part:?}, not a bounding block", id(host, part)));
    }
    let stone = host.block_state_id("minecraft:stone").ok_or("no stone")?;
    let flags = mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS;
    context.level.set_block(host, context.absolute_pos(part), stone, flags).map_err(|e| format!("{e:?}"))?;
    crate::bounding::tick(host);
    let (at, put) = (id(host, main), id(host, part));
    if at != "minecraft:air" || put != "minecraft:stone" {
        return Err(format!("{at} at {main:?} and {put} at {part:?} after the bounding block was replaced"));
    }
    Ok(())
}

/// [`Check::Entangled`].
fn entangled(host: &mut dyn ServerHost, context: &GameTestContext, from: [i32; 3], to: [i32; 3]) -> Result<(), String> {
    let [a, b] = [from, to].map(|rel| context.absolute_pos(rel));
    let top = Some(mod_api::Direction::Up);
    let put = context.level.capability(host, &mod_api::ITEMS, a, top).ok_or("no items in the first")?;
    let seen = context.level.capability(host, &mod_api::ITEMS, b, top).ok_or("no items in the second")?;
    let dirt = mod_api::Identifier::parse("minecraft:dirt").ok().and_then(|id| host.item_key(&id)).ok_or("no dirt")?;
    let dirt = mod_api::ItemResource::of(&mod_api::ItemStack::of(dirt));
    let mut counts = Vec::new();
    for keep in [false, true] {
        let done: Result<(), ()> = host.transaction(|host, tx| {
            counts.push(put.insert(host, tx, 0, &dirt, 3));
            counts.push(seen.amount(host, 0));
            if keep { Ok(()) } else { Err(()) }
        });
        if done.is_ok() != keep {
            return Err("the transaction ended the other way".into());
        }
        counts.push(seen.amount(host, 0));
    }
    if counts == [3, 3, 0, 3, 3, 3] { Ok(()) } else { Err(format!("inserted, seen inside and after, undone then kept: {counts:?}")) }
}

/// The middle of the floor of the block at `rel`.
fn centre(context: &GameTestContext, rel: [i32; 3]) -> [f64; 3] {
    let [x, y, z] = context.absolute_pos(rel).map(f64::from);
    [x + 0.5, y, z + 0.5]
}

/// [`Check::Entities`].
fn entities(host: &dyn Host, context: &GameTestContext, rel: [i32; 3], kind: &str, count: usize) -> Result<(), String> {
    let at = centre(context, rel);
    let around = context.level.entities_in(host, at.map(|v| v - 2.5), at.map(|v| v + 2.5)).ok_or("the level lists no entities")?;
    let kinds: Vec<String> = around.iter().filter(|e| e.is_alive(host) != Some(false)).filter_map(|e| Some(e.kind(host)?.id(host).to_string())).collect();
    let found = kinds.iter().filter(|k| *k == kind).count();
    if found == count { Ok(()) } else { Err(format!("{found} {kind}, expected {count}, among {kinds:?}")) }
}

/// [`Check::HiveSheared`].
fn hive_sheared(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3]) -> Result<(), String> {
    let pos = context.absolute_pos(rel);
    let full = host.block_state_id("minecraft:beehive[facing=north,honey_level=5]").ok_or("no full beehive state")?;
    let flags = mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS;
    let _ = context.level.set_block(host, pos, full, flags);
    let entity = host.block_entity(context.level, pos).ok_or("the hive has no block entity")?;
    let text = |s: &str| Tag::String(s.into());
    let bee: mod_api::Compound = [
        ("entity_data".into(), Tag::Compound([("id".into(), text("minecraft:bee"))].into_iter().collect())),
        ("ticks_in_hive".into(), Tag::Int(0)),
        ("min_ticks_in_hive".into(), Tag::Int(600)),
    ]
    .into_iter()
    .collect();
    let mut data = entity.data(&*host).unwrap_or_default();
    data.insert("bees".into(), Tag::List(vec![Tag::Compound(bee)]));
    entity.replace(host, data).map_err(|e| format!("the hive takes no bee: {e:?}"))?;
    let tool = mod_api::Identifier::parse("mekanism:meka_tool").ok().and_then(|id| host.item_key(&id)).map(mod_api::ItemStack::of).ok_or("no Meka-Tool")?;
    let sheared = crate::mekatool::shear_hive(host, context.level, pos, &tool);
    let state = context.level.block_state(&*host, pos).and_then(|s| host.block_state_string(s)).unwrap_or_default();
    let after = host.block_entity(context.level, pos).and_then(|e| e.data(&*host)).unwrap_or_default();
    let done = match after.get(&"bees".into()) {
        Some(Tag::List(bees)) => bees.iter().all(|b| matches!(b, Tag::Compound(b) if matches!(b.get(&"ticks_in_hive".into()), Some(Tag::Int(t)) if *t > 600))),
        _ => false,
    };
    // Bees stay in at night and in the rain.
    let stay = context.level.environment_value(&*host, "minecraft:gameplay/bees_stay_in_hive", pos.map(f64::from)) == Some(mod_api::EnvironmentValue::Bool(true));
    let _ = set_block(host, pos, "minecraft:air");
    if sheared && state.contains("honey_level=0") && (done || stay) { Ok(()) } else { Err(format!("sheared {sheared}, {state}, bees {after:?}, stay {stay}")) }
}

/// [`Check::BabyHealth`].
fn baby_health(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3]) -> Result<(), String> {
    let at = centre(context, rel);
    // (health, maximum health) of a fresh mob, which is taken away again.
    let mut health = |kind: &str| -> Result<(f32, f32), String> {
        let spawn = mod_api::EntitySpawn::new(mod_api::SpawnBody::Living { reason: mod_api::SpawnReason::SpawnItemUse });
        let e = context.level.spawn_entity(host, kind, at, &spawn).ok_or_else(|| format!("{kind} did not spawn"))?;
        let found = host.living(e).and_then(|l| Some((l.health(&*host)?, l.max_health(&*host)?)));
        let _ = e.discard(host);
        found.ok_or_else(|| format!("{kind} is no living entity"))
    };
    let mut wrong = vec![];
    for (parent, baby) in crate::baby_mobs::BABIES {
        match (health(parent), health(baby)) {
            (Ok((_, full)), Ok((now, max))) if (max - full * 0.5).abs() < 1e-3 && now <= max => {}
            (Ok((_, full)), Ok((now, max))) => wrong.push(format!("{baby} has {now} of {max} health, its parent {full}")),
            (a, b) => wrong.extend([a.err(), b.err()].into_iter().flatten()),
        }
    }
    if wrong.is_empty() { Ok(()) } else { Err(wrong.join(", ")) }
}

/// [`Check::BabySword`].
fn baby_sword(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3]) -> Result<(), String> {
    let at = centre(context, rel);
    let sword = mod_api::Identifier::parse("minecraft:stone_sword").ok().and_then(|id| host.item_key(&id)).map(mod_api::ItemStack::of).ok_or("no stone sword")?;
    let mut wrong = vec![];
    // A creeper has no attack damage, in Mekanism neither.
    for (_, baby) in crate::baby_mobs::BABIES.into_iter().filter(|(parent, _)| *parent != "minecraft:creeper") {
        let spawn = mod_api::EntitySpawn::new(mod_api::SpawnBody::Living { reason: mod_api::SpawnReason::SpawnItemUse });
        let mob = context.level.spawn_entity(host, baby, at, &spawn).ok_or_else(|| format!("{baby} did not spawn"))?;
        let living = host.living(mob).ok_or_else(|| format!("{baby} is no living entity"))?;
        let _ = living.set_equipment(host, mod_api::EquipmentSlot::MainHand, Some(sword.clone()));
        let held = living.attribute_modifiers(&*host, "minecraft:attack_damage").unwrap_or_default();
        if !held.iter().any(|m| m.id.to_string() == "minecraft:base_attack_damage") {
            wrong.push(format!("{baby}'s sword does not count: {held:?}"));
        }
        let _ = mob.discard(host);
    }
    if wrong.is_empty() { Ok(()) } else { Err(wrong.join(", ")) }
}

/// Every kind of block that holds water (`fluid_log.rs`), with a tier or colour each.
const WATER_HOLDERS: [&str; 14] = [
    "mekanism:chemical_infuser",
    "mekanism:metallurgic_infuser",
    "mekanism:basic_smelting_factory",
    "mekanism:basic_energy_cube",
    "mekanism:basic_chemical_tank",
    "mekanism:basic_fluid_tank",
    "mekanism:basic_mechanical_pipe",
    "mekanism:basic_universal_cable",
    "mekanism:laser",
    "mekanism:personal_chest",
    "mekanismgenerators:heat_generator",
    "mekanismadditions:red_glow_panel",
    "mekanismadditions:red_plastic_fence_gate",
    "mekanismadditions:obsidian_tnt",
];

/// [`Check::HoldsWater`].
fn holds_water(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3]) -> Result<(), String> {
    let (level, pos) = (context.level, context.absolute_pos(rel));
    let above = [pos[0], pos[1] + 1, pos[2]];
    let water = host.fluid_key("minecraft:water").ok_or("no water")?;
    let flags = mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS;
    let text = |host: &dyn ServerHost, at| level.block_state(host, at).and_then(|s| host.block_state_string(s)).unwrap_or_default();
    let wet = |host: &dyn ServerHost, at| level.fluid_state(host, at).is_some_and(|f| f.fluid == water && f.is_source());
    let place = |host: &mut dyn ServerHost, id: &str| -> Result<(), String> {
        let block = host.block_key(id).ok_or_else(|| format!("no {id}"))?;
        let at = mod_api::PlacementContext::new(mod_api::BlockPos { x: pos[0], y: pos[1], z: pos[2] }, mod_api::Direction::Up, None);
        let state = level.state_for_placement(host, block, &at).map_err(|e| format!("{id}: {e:?}"))?.ok_or_else(|| format!("{id} can't be placed"))?;
        level.set_block(host, pos, state, flags).map_err(|e| format!("{id}: {e:?}"))?;
        Ok(())
    };
    // Not `setblock`, which fails where the block is there already.
    let put = |host: &mut dyn ServerHost, at, id: &str| {
        if let Some(state) = host.block_state_id(id) {
            let _ = level.set_block(host, at, state, flags);
        }
    };
    let mut wrong = vec![];
    for id in WATER_HOLDERS {
        put(host, pos, "minecraft:water");
        place(host, id)?;
        if !text(host, pos).starts_with(id) || !wet(host, pos) {
            wrong.push(format!("{} after placing {id} in water", text(host, pos)));
        }
        let mut drained = None;
        let _: Result<(), ()> = host.transaction(|h, tx| {
            drained = level.pickup_fluid(h, pos, None, tx);
            Ok(())
        });
        if drained.is_none() || !text(host, pos).starts_with(id) || wet(host, pos) {
            wrong.push(format!("{} after a bucket took {drained:?} from {id}", text(host, pos)));
        }
        let mut filled = false;
        let _: Result<(), ()> = host.transaction(|h, tx| {
            filled = level.place_fluid(h, pos, water, None, true, tx);
            Ok(())
        });
        if !filled || !text(host, pos).starts_with(id) || !wet(host, pos) {
            wrong.push(format!("{} after a bucket filled {id}: {filled}", text(host, pos)));
        }
        if id.ends_with("_factory") {
            // A tier installer keeps the water (`installers.rs`).
            let next = crate::fluid_log::replacing(&*host, level, pos, "mekanism:advanced_smelting_factory").and_then(|s| host.block_state_string(s)).unwrap_or_default();
            if !next.contains("waterlogged=true") || !next.contains("facing=") {
                wrong.push(format!("{next} would replace {}", text(host, pos)));
            }
        }
        level.remove_block(host, pos, false);
        if !text(host, pos).starts_with("minecraft:water") {
            wrong.push(format!("{} where {id} stood in water", text(host, pos)));
        }
    }
    // The bounding block holds its own water.
    put(host, pos, "minecraft:air");
    put(host, above, "minecraft:water");
    place(host, "mekanism:security_desk")?;
    if wet(host, pos) || !text(host, above).starts_with(crate::bounding::BOUNDING) || !wet(host, above) {
        wrong.push(format!("{} below {} of a desk with water above", text(host, pos), text(host, above)));
    }
    level.remove_block(host, pos, false);
    if !text(host, above).starts_with("minecraft:water") {
        wrong.push(format!("{} where a bounding block stood in water", text(host, above)));
    }
    put(host, above, "minecraft:air");
    // A full block of Mekanism's holds none.
    put(host, pos, "minecraft:water");
    place(host, "mekanism:enrichment_chamber")?;
    if wet(host, pos) {
        wrong.push(format!("{} holds water", text(host, pos)));
    }
    put(host, pos, "minecraft:air");
    if wrong.is_empty() { Ok(()) } else { Err(wrong.join(", ")) }
}

/// [`Check::EnergyCapacity`]: a cable's fill is tried and taken back.
fn energy_capacity(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], joules: u32) -> Result<(), String> {
    use mod_api::HostTransaction;
    let pos = context.absolute_pos(rel);
    let cap = context.level.capability(host, &mod_api::ENERGY, pos, Some(mod_api::Direction::Up)).ok_or_else(|| format!("no energy at {rel:?}"))?;
    let mut seen = (0, 0, 0);
    let _: Result<(), ()> = host.transaction(|h, tx| {
        seen = (cap.capacity(h), cap.amount(h), cap.insert(h, tx, u32::MAX));
        Err(())
    });
    let (capacity, amount, went) = seen;
    if capacity != joules || amount + went != joules {
        return Err(format!("energy at {rel:?} is {amount} / {capacity} and takes {went}, expected {joules} in all"));
    }
    Ok(())
}

/// [`Check::EnergyLong`].
fn energy_long(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], min: u64) -> Result<(), String> {
    let pos = context.absolute_pos(rel);
    let Some(long) = context.level.capability(host, &mod_api::ENERGY_LONG, pos, None) else {
        // What is there, to tell a missing block entity from a missing capability.
        let block = context.level.block(&*host, pos).map(|b| b.id(&*host));
        let entity = host.block_entity(context.level, pos).and_then(|e| e.kind(&*host)).map(|k| k.id(&*host));
        let short = context.level.capability(host, &mod_api::ENERGY, pos, None).map(|c| (c.amount(host), c.capacity(host)));
        let formed = crate::induction::matrix_at(&*host, context.level, pos).is_some();
        return Err(format!("no 64-bit energy at {rel:?} (block {block:?}, block entity {entity:?}, 32-bit energy {short:?}, matrix formed {formed})"));
    };
    let (amount, capacity) = (long.amount(host), long.capacity(host));
    if amount < min || capacity < amount {
        return Err(format!("64-bit energy at {rel:?} is {amount} / {capacity}, expected at least {min}"));
    }
    let short = context.level.capability(host, &mod_api::ENERGY, pos, None).ok_or_else(|| format!("no 32-bit energy at {rel:?}"))?;
    let clamped = u64::from(short.amount(host));
    if clamped != amount.min(u64::from(u32::MAX)) {
        return Err(format!("32-bit energy at {rel:?} is {clamped}, expected {}", amount.min(u64::from(u32::MAX))));
    }
    Ok(())
}

/// How much of `item` the block at `rel` holds through its items capability (unsided): a
/// vanilla container's slots as the game keeps them, which `item_slot` may not reach.
fn held(host: &mut dyn ServerHost, context: &GameTestContext, rel: [i32; 3], item: &str) -> Option<u32> {
    let pos = context.absolute_pos(rel);
    let cap = context.level.capability(host, &mod_api::ITEMS, pos, None)?;
    let mut count = 0;
    for slot in 0..cap.size(host) {
        let Some(resource) = cap.resource(host, slot) else { continue };
        let id = resource.as_stack().to_nbt(&*host).and_then(|n| match n.get(&"id".into()) {
            Some(Tag::String(id)) => Some(id.to_string_lossy()),
            _ => None,
        });
        if id.as_deref() == Some(item) {
            count += cap.amount(host, slot);
        }
    }
    Some(count)
}

/// `via_items`: what [`held`] found for an item check, counted besides `item_slot`.
fn check(host: &dyn Host, context: &GameTestContext, check: &Check, via_items: Option<u32>) -> Result<(), String> {
    let rel = match check {
        Check::Item { pos, .. }
        | Check::EnergyAtLeast { pos, .. }
        | Check::EnergyBelow { pos, .. }
        | Check::EnergyLong { pos, .. }
        | Check::EnergyCapacity { pos, .. }
        | Check::AnyItem { pos, .. }
        | Check::NoItem { pos, .. }
        | Check::Fluid { pos, .. }
        | Check::Chemical { pos, .. }
        | Check::Formed { pos, .. }
        | Check::RotorTurns { pos }
        | Check::HangsOn { pos, .. }
        | Check::State { pos, .. }
        | Check::Module { pos, .. }
        | Check::Empty { pos, .. }
        | Check::KeeperCache { pos, .. }
        | Check::Installed { pos, .. }
        | Check::Contains { pos, .. }
        | Check::Craft { pos, .. }
        | Check::CraftTyped { pos, .. }
        | Check::Valve { pos, .. }
        | Check::Destroyed { pos, .. }
        | Check::Mined { pos, .. }
        | Check::Flame { pos, .. }
        | Check::BabyHealth { pos }
        | Check::BabySword { pos }
        | Check::HoldsWater { pos }
        | Check::BoundingReplaced { pos, .. }
        | Check::Entangled { pos, .. }
        | Check::HiveSheared { pos }
        | Check::Robit { pos }
        | Check::BabyFreezes { pos }
        | Check::CraftTanks { pos, .. }
        | Check::BinKeeps { pos, .. }
        | Check::TankRebuilt { pos, .. }
        | Check::MenuKept { pos }
        | Check::TowerWarmer { pos, .. }
        | Check::QioStores { pos, .. }
        | Check::Entities { pos, .. }
        | Check::BalloonFollows { pos } => *pos,
        Check::BalloonShot { pos } => *pos,
    };
    let pos = context.absolute_pos(rel);
    if let Check::State { property, value, .. } = check {
        let found = context.level.block_property(host, pos, property);
        return if found.as_deref() == Some(*value) { Ok(()) } else { Err(format!("{property} at {rel:?} is {found:?}, expected {value}")) };
    }
    if let Check::Formed { kind, .. } = check {
        let level = context.level;
        let formed = match kind {
            Multiblock::DynamicTank => crate::dynamic_tank::tank_at(host, level, pos).is_some(),
            Multiblock::InductionMatrix => crate::induction::matrix_at(host, level, pos).is_some(),
            Multiblock::FissionReactor => crate::fission::reactor_at(host, level, pos).is_some(),
            Multiblock::Turbine => crate::turbine::turbine_at(host, level, pos).is_some(),
        };
        return if formed { Ok(()) } else { Err(format!("{kind:?} at {rel:?} did not form")) };
    }
    if let Check::RotorTurns { .. } = check {
        return match crate::turbine::rotor_ratio(host, context.level, pos) {
            Some(ratio) if ratio > 0 => Ok(()),
            other => Err(format!("the rotor at {rel:?} has flow ratio {other:?}")),
        };
    }
    let entity = host.block_entity(context.level, pos).ok_or_else(|| format!("no block entity at {rel:?}"))?;
    let slot_of = |slot: u32| -> (String, u32) {
        entity
            .item_slot(host, slot)
            .ok()
            .flatten()
            .and_then(|s| s.to_nbt(host).map(|n| (n, s.count())))
            .map(|(n, c)| (if let Some(Tag::String(id)) = n.get(&"id".into()) { id.to_string_lossy() } else { String::new() }, c))
            .unwrap_or_default()
    };
    match check {
        Check::Formed { .. }
        | Check::RotorTurns { .. }
        | Check::HangsOn { .. } | Check::State { .. }
        | Check::Craft { .. }
        | Check::CraftTyped { .. }
        | Check::Destroyed { .. }
        | Check::Mined { .. }
        | Check::EnergyLong { .. }
        | Check::EnergyCapacity { .. }
        | Check::KeeperCache { .. }
        | Check::Flame { .. }
        | Check::BabyHealth { .. }
        | Check::BabySword { .. }
        | Check::HoldsWater { .. }
        | Check::BoundingReplaced { .. }
        | Check::Entangled { .. }
        | Check::HiveSheared { .. }
        | Check::Robit { .. }
        | Check::BabyFreezes { .. }
        | Check::CraftTanks { .. }
        | Check::BinKeeps { .. }
        | Check::TankRebuilt { .. }
        | Check::MenuKept { .. }
        | Check::TowerWarmer { .. }
        | Check::QioStores { .. }
        | Check::Entities { .. }
        | Check::BalloonFollows { .. }
        | Check::BalloonShot { .. } => unreachable!(),
        Check::AnyItem { item, min, .. } => {
            let slots: u32 = (0..27).map(slot_of).filter(|(id, _)| id == item).map(|(_, c)| c).sum();
            let count = slots.max(via_items.unwrap_or(0));
            if count >= *min { Ok(()) } else { Err(format!("{rel:?} holds {slots}x {item} (items capability: {via_items:?}), expected at least {min}")) }
        }
        Check::NoItem { item, .. } => {
            let count: u32 = (0..27).map(slot_of).filter(|(id, _)| id == item).map(|(_, c)| c).sum::<u32>().max(via_items.unwrap_or(0));
            let transit = entity.data(host).map(|n| crate::transporters::read_transit(&n)).unwrap_or_default();
            if count == 0 && transit.is_empty() {
                return Ok(());
            }
            let moving: Vec<String> = transit.iter().map(|s| format!("{}x {:?} at {} via {:?}", s.count, s.heading, s.progress, s.path)).collect();
            Err(format!("{rel:?} still holds {count}x {item}, in transit {moving:?}"))
        }
        Check::Fluid { min, .. } => {
            let amount = entity.data(host).map_or(0, |n| crate::tanks::read_fluids(&n, &[u32::MAX]).remove(0).amount);
            if amount >= *min { Ok(()) } else { Err(format!("fluid at {rel:?} is {amount} mB, expected at least {min}")) }
        }
        Check::Valve { fluid, .. } => {
            let shown = entity.data(host).and_then(|n| crate::tank_valve::fluid(&n));
            if shown.as_deref() == Some(*fluid) { Ok(()) } else { Err(format!("the valve at {rel:?} shows {shown:?}, expected {fluid}")) }
        }
        Check::Chemical { min, .. } => {
            let amount = entity.data(host).map_or(0, |n| crate::tanks::read_chemicals(&n, &[u64::MAX]).remove(0).amount);
            if amount >= *min { Ok(()) } else { Err(format!("chemical at {rel:?} is {amount} mB, expected at least {min}")) }
        }
        Check::Item { slot, item, min, .. } => {
            let (id, count) = slot_of(*slot);
            if id == *item && count >= *min {
                Ok(())
            } else {
                Err(format!("slot {slot} at {rel:?}: expected {min}x {item}, found {count}x {id}"))
            }
        }
        Check::EnergyAtLeast { min, .. } => {
            let e = entity.data(host).map_or(0, |n| energy(&n));
            if e >= *min {
                return Ok(());
            }
            // What a generator sees, to tell a missing sun from a broken generator.
            let level = context.level;
            let sky: Vec<_> = (1..=4).map(|dy| level.can_see_sky(host, [pos[0], pos[1] + dy, pos[2]])).collect();
            Err(format!(
                "energy at {rel:?} is {e}, expected at least {min} (sky above +1..+4: {sky:?}, day time {:?}, raining {:?})",
                level.day_time(host),
                level.is_raining(host)
            ))
        }
        Check::EnergyBelow { max, .. } => {
            let e = entity.data(host).map_or(i64::MAX, |n| energy(&n));
            if e < *max { Ok(()) } else { Err(format!("energy at {rel:?} is {e}, expected below {max}")) }
        }
        Check::Module { slot, module, min, .. } => {
            let stack = entity.item_slot(host, *slot).ok().flatten();
            let c = stack.as_ref().map(crate::modules::Container::of).unwrap_or_default();
            if c.count(module) >= *min {
                return Ok(());
            }
            let have: Vec<String> = c.modules.iter().map(|m| format!("{}x{}", m.id, m.amount)).collect();
            Err(format!("slot {slot} at {rel:?} ({:?}) has modules {have:?}, expected {min}x {module}", stack.and_then(|s| s.to_nbt(host))))
        }
        Check::Empty { slot, .. } => {
            let (id, count) = slot_of(*slot);
            if count == 0 { Ok(()) } else { Err(format!("slot {slot} at {rel:?} still holds {count}x {id}")) }
        }
        Check::Installed { count, .. } => {
            let st = entity.data(host).and_then(|n| crate::upgrade_install::Component::read(&n));
            let n = st.as_ref().map_or(0, |s| s.count("mekanism:speed"));
            if n == *count { Ok(()) } else { Err(format!("{rel:?} has {n} installed ({st:?}), expected {count}")) }
        }
        Check::Contains { recipe, count, .. } => {
            let n = entity.data(host).map_or(0, |n| crate::xp_containment::Store::read(&n).count(recipe));
            if n == *count { Ok(()) } else { Err(format!("{rel:?} contains {n} of {recipe}, expected {count}")) }
        }
    }
}

/// The `register_game_tests` hook: nothing at all unless the game runs with game tests on.
pub fn register(event: &mut mod_api::RegisterGameTestsEvent<'_>) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    for test in TESTS {
        let function = format!("mekanism:e2e/{}", test.id);
        if let Err(e) = event.functions.register(&function, Arc::new(Run(test))) {
            eprintln!("[mekanism-e2e] mekanism:{} FAIL function refused: {e}", test.id);
            continue;
        }
        let mut def = GameTestDefinition::new(format!("mekanism:test/{}", test.structure), function);
        def.setup_ticks = test.setup_ticks;
        def.max_ticks = test.setup_ticks + 20;
        def.required = test.known_failure.is_none();
        if test.structure.ends_with("_rain") {
            def.environment = "mekanism:rain".into();
        }
        if let Err(e) = event.functions.register_test(&format!("mekanism:{}", test.id), def) {
            eprintln!("[mekanism-e2e] mekanism:{} FAIL test refused: {e}", test.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_test_has_its_structure() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/structure/test");
        for t in TESTS {
            assert!(dir.join(format!("{}.nbt", t.structure)).exists(), "{} has no structure; run tools/gen_test_structures.py", t.id);
        }
    }

    #[test]
    fn test_ids_are_unique() {
        let mut ids: Vec<_> = TESTS.iter().map(|t| t.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), TESTS.len());
    }
}
