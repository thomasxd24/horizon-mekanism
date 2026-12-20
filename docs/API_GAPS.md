# API gaps

What `horizon-mod-api` (SDK c666da0, Nightly 2026-12-20) lacks for a full Mekanism port, and which Mekanism feature each gap
blocks. Each one also has a ready-to-post issue in [issues/](issues/). Nothing here was patched in Horizon.

Gaps are listed in order of impact.

| # | Gap | Blocks in Mekanism | Workaround in this port | Issue to post |
| - | --- | --- | --- | --- |
| 1 | **64-bit energy amounts.** `EnergyHandler` reports amount and capacity as `u32` and `ModEnergyBuffer` holds `i32`; NeoForge reports both as `long` (transfers stay `int` per call there too). | Induction matrix, creative energy cube. | Buffers clamped to `i32::MAX`, transfers to `u32::MAX`. The induction matrix keeps its own 64-bit count and reports at most `u32::MAX` through its ports (B62). | [64-bit-energy.md](issues/64-bit-energy.md), posted as [horizon#25222](https://github.com/horizon-rust/horizon/issues/25222) (open) |
| 2 | **Block entity components on its drop.** No `BlockEntityPart` hook puts components on the item a block becomes. | Bins, cubes and tanks keeping contents when destroyed by a command, a piston or another mod; Ctrl pick-block with contents. | Contents saved in `break_block` and `explosion_detonate`, patched onto the drop in `loot_drops` (`src/bins.rs`; machines, cubes and tanks in `src/keep.rs`). | [block-entity-components.md](issues/block-entity-components.md), posted as [horizon#25223](https://github.com/horizon-rust/horizon/issues/25223) (open) |
| 3 | **Variable-size cuboid multiblocks.** `Pattern` matches fixed shapes only. Fixed upstream (see below) but not yet in a Nightly. | Dynamic tank, induction matrix, boiler, turbine, fission and fusion reactors, SPS, evaporation plant. | The dynamic tank, induction matrix, evaporation plant, SPS, boiler, turbine, fission and fusion reactors walk their own walls (`src/cuboid.rs`, B49, B61 to B67), keeping a found shape for a second. Move to `CuboidPattern` once a Nightly after c666da0 ships it. | [cuboid-multiblocks.md](issues/cuboid-multiblocks.md), posted as [horizon#25224](https://github.com/horizon-rust/horizon/issues/25224) (closed) |
| 4 | **Menu data wider than 16 bits.** Data slots reach the client as shorts. | Every machine screen's energy, fluid and chemical gauges. | Each value split over two slots (`machine::split_data`), capped at 2³²−1. | [wide-menu-data.md](issues/wide-menu-data.md), posted as [horizon#25226](https://github.com/horizon-rust/horizon/issues/25226) (open) |
| 5 | **Living entity types from more templates, always a baby.** Content `entity_type` copies only zombie, skeleton, drowned, villager, wandering trader, wolf, cat and parrot, and `MobRef::set_baby` refuses species with no baby form. | Additions' seven baby mobs (creeper, enderman, skeleton, stray, wither skeleton, bogged, parched); the Robit (a `PathfinderMob` owned by whoever places it, which none of the allowed templates is). | Spawn eggs place the adult vanilla mob; the baby mobs' biome modifiers are dropped; the Robit item does nothing. | [baby-mob-types.md](issues/baby-mob-types.md) (not posted yet) |
| 6 | **A mod block entity's data from `analog_output`.** The hook gets a `LevelHost`, which reads block entity data only by `BlockEntityRef` and can't find one by position. | Comparator levels from energy, tanks and bin counts (`IComparatorSupport`) on cubes, tanks, bins, the waste barrel, machines and factories. | Each tick reports its level to a static map and wakes comparators on a change; `analog_output` reads the map (`src/comparator.rs`, B92). A block reads 0 until its first tick after loading. | [comparator-block-entity.md](issues/comparator-block-entity.md) (not posted yet) |

Each file in [issues/](issues/) starts with the title to use (`mod API: ...`, as Horizon's CONTRIBUTING.md asks), then the body to paste. Before posting one, search open issues for a duplicate; #22536 (fixed-shape patterns) is the closest one found, and it doesn't cover gap 3.

## Resolved upstream

| Gap | Horizon fix | In this port |
| --- | --- | --- |
| Block entity data in the testing host (`BlockEntityRef::data`, `merge_data` on `mod_api::testing::FakeHost`); blocked end-to-end tests of tanks, tubes, bins and the pump | [horizon#25233](https://github.com/horizon-rust/horizon/pull/25233), closing [#25227](https://github.com/horizon-rust/horizon/issues/25227); in Nightly 2026-12-20 (c666da0) | Pin moved to c666da0. Fake-host tests now fill and drain a chemical tank through its saved data (`transfer::host_tests`), run in CI by `tools/host_tests.py`. The fake's own slots, tanks and energy are still kept apart from `data` (the PR's stated limit). |
| Variable-size cuboid multiblocks (`CuboidPattern` in `horizon-mod-vocab`'s `multiblock.rs`, `find` / `find_level` from any frame or face block, sides 3 to 64) | [horizon#25343](https://github.com/horizon-rust/horizon/pull/25343) (merged 2026-12-19 23:05, commit ac652f5), closing [#25224](https://github.com/horizon-rust/horizon/issues/25224) | Not in Nightly 2026-12-20 (c666da0, cut before it): `src/cuboid.rs` stays until the next Nightly, then the walkers move to `CuboidPattern`. |
| A fluid's, item's or block's registry name from its key | Not a gap: [#25225](https://github.com/horizon-rust/horizon/issues/25225) closed by a maintainer pointing to `key.id(host)` (below) | Used by the pump. |

## Not gaps (checked, the API has them)

These looked like gaps at first. The API covers them; this port just doesn't use them yet (see PORT_STATUS.md):

- Mod datapack registries: `Registrar::declare_datapack_registry` declares one with a field schema (lists and objects included), syncs it to clients and supports its tags. Mekanism's chemicals and upgrades can move there from the compiled-in table.
- Per-block-entity sides: `block_entity_capability_before_game` answers `ITEMS`, `ENERGY` and `FLUIDS` per block entity and per side, ahead of the declared `ModContainer` faces, and hoppers ask capabilities too. The port's side configuration (B14, `src/sides.rs`) uses it.
- Registry names from keys: `key.id(host)` gives the registry name of a `BlockKey`, `ItemKey` or `FluidKey` (Horizon's `docs/modding/src/concepts/registry-keys.md`, "Registry lookup and enumeration"), already at SDK 7ec3f5b. A Horizon maintainer pointed this out on the issue drafted for it. The pump now names any mod's fluid this way.
- A block entity's own capability during its tick: by design the entity is out of the world while it ticks and has its slots in hand (`hooks/notes.rs`); per-entity state attachments (`block_entity_part_with_state`) cover what this port needs.

- Damage type tags: `Tags::damage_type_in_tag` (through `LevelHost::tags()`, e.g. in `living_incoming_damage`) answers the loaded tags, so the MekaSuit reads `#mekanism:mekasuit_always_supported`, `#minecraft:bypasses_armor` and the rest live.
- Item-entity pulls, jump boosts, gliding and flight: `HostItemEntities::item_entity`, `living_jump_velocity`, `item_can_glide` / `item_glide_tick` and `PlayerRef::set_abilities` cover the MekaSuit's magnetic, hydraulic, elytra and gravitational units.
- Mod advancement triggers: `PlayerRef::trigger_criterion` fires a mod's own trigger id with no registration. The port fires `mekanism:logged_in` and `mekanism:use_tier_installer` (`src/advancements.rs`).
- Mod capabilities: `CapabilityKey::new("mekanism:heat")` declares one as `mekanism:chemical` already is, so Mekanism's heat capability needs nothing new.
- Level, chunk, player and entity attachments (`AttachmentHolder`): enough for radiation per chunk and per player, and for teleporter and QIO frequencies per level.
- Block entity renderers: enough for items moving through logistical transporters.

- OBJ models (`neoforge:obj`) and composite models load. Transmitters use generated multipart models instead, because their arms are chosen by Java code.
- Custom blockstate definition types, special item model types, item tint sources and item model properties can be registered (`register_special_model_types`, `register_item_tint_sources`, `item_model_*_property`). That covers `mekanism:energy_cube_sided`, `mekanism:special/transmitter`, `mekanism:color_component`, and others. For now the converter falls back to each one's base model.
- Mod capabilities (`CapabilityKey::new("mekanism:chemical")`), item energy components, fluid tanks (`ModFluidTanks`), chunk tickets, attachments, block state writes from a tick (`set_block_property`), and the item max stack size (`ItemsHost::max_stack_size`).
