# API gaps

What `horizon-mod-api` (SDK 7ec3f5b) lacks for a full Mekanism port, and which Mekanism feature each gap
blocks. Each one also has a ready-to-post issue in [issues/](issues/). Nothing here was patched in Horizon.

Gaps are listed in order of impact. The first five are the top five.

| # | Gap | Blocks in Mekanism | Workaround in this port | Issue |
| - | --- | --- | --- | --- |
| 1 | **64-bit energy.** `EnergyHandler` counts `u32` and `ModEnergyBuffer` counts `i32`. | Induction Matrix (up to ~9.2 EJ), the creative energy cube, ultimate cables over 2.1 GJ/t at high configs, fusion reactor output, MekaSuit and energy tablets at high tiers. | Every buffer is clamped to `i32::MAX` (`energy::clamp_i32`). | [64-bit-energy](issues/64-bit-energy.md) |
| 2 | **Mod datapack registries.** A mod can't declare a registry that data packs fill (NeoForge's `DataPackRegistryEvent.NewRegistry`). | Chemicals (`data/*/mekanism/chemical`), upgrades (`mekanism/upgrade`), MekaSuit modules, robit skins: other packs can't add chemicals and `/reload` can't change them. | The converter writes Mekanism's chemicals and upgrades to `src/generated/` and the crate compiles them in. | [datapack-registries](issues/datapack-registries.md) |
| 3 | **Per-block-entity container faces and energy sides.** `ModContainer.faces/inputs/outputs` and `ModEnergyBuffer.insert_faces/extract_faces/capacity` are fixed per block. | Mekanism's side configuration (each face of each machine set to input, output, energy, chemical...), the energy cube's output face, and energy upgrades raising a machine's capacity. | Every face reaches every slot. The buffer is sized for the most any upgrades need, and the tick caps it. A custom `ITEMS`/`ENERGY` provider could answer other mods, but vanilla hoppers still read the static faces. | [per-entity-faces](issues/per-entity-faces.md) |
| 4 | **Wide menu data slots.** Menu data slots cross the network as 16-bit shorts. | Every Mekanism GUI that shows energy, chemical or fluid amounts (`long` values). | Each value is split over two slots (`machine::split_data`), so values cap at 2³²−1. | [wide-menu-data](issues/wide-menu-data.md) |
| 5 | **Mod advancement criterion triggers.** A mod can't register a `CriterionTrigger` type for advancements. | 17 Mekanism advancements (`mekanism:sps_experiment`, `mekanism:damage`, `mekanism:configuration_card`, ...). | Those advancements are left out (docs/CONVERTER_REPORT.md). | [criterion-triggers](issues/criterion-triggers.md) |
| 6 | **Variable-size multiblock validation.** `mod_api::Pattern` matches fixed shapes only. | Dynamic tank, induction matrix, thermoelectric boiler, industrial turbine, fission and fusion reactors, SPS and thermal evaporation: hollow cuboids from 3×3×3 to 18×18×18 with frames, valves and inner structure. | None yet. A mod can walk the frame with `LevelRef::block` itself, so this is a convenience gap, not a blocker. | [cuboid-multiblocks](issues/cuboid-multiblocks.md) |
| 7 | **Block entity energy during its own tick.** While a block entity ticks, it is out of the world, so a capability lookup at its own position finds nothing. | Mekanism's network code, which asks its own and its neighbours' handlers in one pass. | The tick edits its own `energy` field directly and only asks the neighbours. | [own-capability-in-tick](issues/own-capability-in-tick.md) |

## Not gaps (checked, the API has them)

These looked like gaps at first. The API covers them; this port just doesn't use them yet (see PORT_STATUS.md):

- OBJ models (`neoforge:obj`) and composite models load. Transmitters use generated multipart models instead, because their arms are chosen by Java code.
- Custom blockstate definition types, special item model types, item tint sources and item model properties can be registered (`register_special_model_types`, `register_item_tint_sources`, `item_model_*_property`). That covers `mekanism:energy_cube_sided`, `mekanism:special/transmitter`, `mekanism:color_component`, and others. For now the converter falls back to each one's base model.
- Mod capabilities (`CapabilityKey::new("mekanism:chemical")`), item energy components, fluid tanks (`ModFluidTanks`), chunk tickets, attachments, block state writes from a tick (`set_block_property`), and the item max stack size (`ItemsHost::max_stack_size`).
