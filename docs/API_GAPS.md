# API gaps

What `horizon-mod-api` (SDK 7ec3f5b) lacks for a full Mekanism port, and which Mekanism feature each gap
blocks. Each one also has a ready-to-post issue in [issues/](issues/). Nothing here was patched in Horizon.

Gaps are listed in order of impact.

| # | Gap | Blocks in Mekanism | Workaround in this port | Issue to post |
| - | --- | --- | --- | --- |
| 1 | **64-bit energy amounts.** `EnergyHandler` reports amount and capacity as `u32` and `ModEnergyBuffer` holds `i32`; NeoForge reports both as `long` (transfers stay `int` per call there too). | Induction matrix, creative energy cube. | Buffers clamped to `i32::MAX`, transfers to `u32::MAX`. The induction matrix keeps its own 64-bit count and reports at most `u32::MAX` through its ports (B62). | [64-bit-energy.md](issues/64-bit-energy.md) |
| 2 | **Block entity components on its drop.** No `BlockEntityPart` hook puts components on the item a block becomes. | Bins, cubes and tanks keeping contents when destroyed by a command, a piston or another mod; Ctrl pick-block with contents. | Contents saved in `break_block` and `explosion_detonate`, patched onto the drop in `loot_drops` (`src/bins.rs`). | [block-entity-components.md](issues/block-entity-components.md) |
| 3 | **Variable-size cuboid multiblocks.** `Pattern` matches fixed shapes only. | Dynamic tank, induction matrix, boiler, turbine, fission and fusion reactors, SPS, evaporation plant. | The dynamic tank, induction matrix, evaporation plant, SPS, boiler, turbine, fission and fusion reactors walk their own walls (`src/cuboid.rs`, B49, B61 to B67), keeping a found shape for a second; the others are B49 todo. | [cuboid-multiblocks.md](issues/cuboid-multiblocks.md) |
| 4 | **Menu data wider than 16 bits.** Data slots reach the client as shorts. | Every machine screen's energy, fluid and chemical gauges. | Each value split over two slots (`machine::split_data`), capped at 2³²−1. | [wide-menu-data.md](issues/wide-menu-data.md) |
| 5 | **Block entity data in the testing host.** `mod_api::testing` doesn't model `data`/`merge_data`. | End-to-end tests of tanks, tubes, bins and the pump. | Rule tests on the pure functions, then play-tests. | [test-host-block-entity-data.md](issues/test-host-block-entity-data.md) |

Each file in [issues/](issues/) starts with the title to use (`mod API: ...`, as Horizon's CONTRIBUTING.md asks), then the body to paste. None has been posted. Before posting one, search open issues for a duplicate; #22536 (fixed-shape patterns) is the closest one found, and it doesn't cover gap 3.

## Not gaps (checked, the API has them)

These looked like gaps at first. The API covers them; this port just doesn't use them yet (see PORT_STATUS.md):

- Mod datapack registries: `Registrar::declare_datapack_registry` declares one with a field schema (lists and objects included), syncs it to clients and supports its tags. Mekanism's chemicals and upgrades can move there from the compiled-in table.
- Per-block-entity sides: `block_entity_capability_before_game` answers `ITEMS`, `ENERGY` and `FLUIDS` per block entity and per side, ahead of the declared `ModContainer` faces, and hoppers ask capabilities too. The port's side configuration (B14, `src/sides.rs`) uses it.
- Registry names from keys: `key.id(host)` gives the registry name of a `BlockKey`, `ItemKey` or `FluidKey` (Horizon's `docs/modding/src/concepts/registry-keys.md`, "Registry lookup and enumeration"), already at SDK 7ec3f5b. A Horizon maintainer pointed this out on the issue drafted for it. The pump now names any mod's fluid this way.
- A block entity's own capability during its tick: by design the entity is out of the world while it ticks and has its slots in hand (`hooks/notes.rs`); per-entity state attachments (`block_entity_part_with_state`) cover what this port needs.

- Mod advancement triggers: `PlayerRef::trigger_criterion` fires a mod's own trigger id with no registration. The port fires `mekanism:logged_in` and `mekanism:use_tier_installer` (`src/advancements.rs`).
- Mod capabilities: `CapabilityKey::new("mekanism:heat")` declares one as `mekanism:chemical` already is, so Mekanism's heat capability needs nothing new.
- Level, chunk, player and entity attachments (`AttachmentHolder`): enough for radiation per chunk and per player, and for teleporter and QIO frequencies per level.
- Block entity renderers: enough for items moving through logistical transporters.

- OBJ models (`neoforge:obj`) and composite models load. Transmitters use generated multipart models instead, because their arms are chosen by Java code.
- Custom blockstate definition types, special item model types, item tint sources and item model properties can be registered (`register_special_model_types`, `register_item_tint_sources`, `item_model_*_property`). That covers `mekanism:energy_cube_sided`, `mekanism:special/transmitter`, `mekanism:color_component`, and others. For now the converter falls back to each one's base model.
- Mod capabilities (`CapabilityKey::new("mekanism:chemical")`), item energy components, fluid tanks (`ModFluidTanks`), chunk tickets, attachments, block state writes from a tick (`set_block_property`), and the item max stack size (`ItemsHost::max_stack_size`).
