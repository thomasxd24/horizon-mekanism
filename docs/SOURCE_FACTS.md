# Values read from Mekanism's source

At the owner's request, facts are taken from Mekanism's own source (MIT) at commit
`03ddc82a27eece35f8201f2d90f888614316ecfd` (branch `26.3`, after tag `v1.21.1-10.7.19.85`). Paths are relative to
`src/main/java/mekanism/common/` unless they start with `generators/` (`src/generators/java/mekanism/generators/common/`).
Energy is in FE. `PORT.md` cites these as `docs: Mekanism source, <file>`.
The port now converts from branch `26.4` (`tools/MEKANISM_COMMIT`), which forked from that commit; its
changes are mostly the GUI rework, so the values below still hold, though line numbers may have moved.

## Upstream baseline

Covered up to `26.4` commit `cfbb1e804b93682794248945a00b67240758b959` (10.8.1, 2026-12-30). The next check starts at
`git log cfbb1e80..origin/26.4`. From 10.8.1 the port took the windows' first place (`6134cc15`, the middle of the
screen: `windows.rs` `centred`), the experience tab's new picture (`dba6987a`) and the fission ports' LEDs
(`e68f2f30`); its other commits fix Java code the port does not share. The commits from `7e3a61f2` to `5563f646` changed the induction cells and providers,
universal cables, SPS input rate and port buffer, laser amplifier buffer, fusion `joulesPerEnergy` and redstone's
energy value (all in the tables below or in the generated config and recipes).

## Basic machines

| Fact | Value | Where |
|---|---|---|
| Ticks per operation | 200 for all nine | `tile/prefab/TileEntityElectricMachine.java:58`, `TileEntityAdvancedElectricMachine.java:81`, `TileEntityMetallurgicInfuser.java:84`, `TileEntityCombiner.java:66`, `TileEntityPrecisionSawmill.java:67` |
| Usage FE/t | enrichment 5, compressor 15, combiner 5, crusher 8, infuser 5, purification 10, smelter 5, injection 15, sawmill 5 | `config/UsageConfig.java:52-80` |
| Capacity | usage × max(ticks, 4) × ops per tick | `block/attribute/AttributeEnergy.java:31-45` |
| Speed upgrades | ticks = max(1, (int)(base × 10^(−s/8))) | `util/UpgradeUtils.java:75-86` |
| Energy per tick | ceil(base × 10^(2s/8 − e/8)) | `capabilities/energy/MachineEnergyContainer.java:115-129` |
| Upgrade limits | speed 8, energy 8, chemical 8 | `registries/MekanismDatapackRegistries.java:203-207` |
| Chemical upgrade | purification and injection only | `registries/MekanismBlockTypes.java:235,245` |
| Tanks | compressor, purification, injection 210 mB; infuser 1,000 mB | `TileEntityAdvancedElectricMachine.java:82`, `TileEntityMetallurgicInfuser.java:83` |
| Per-tick chemical | compressor total stays 200 a run; purification and injection use ≈ 200 × 10^((s − g)/8), randomised by default | `util/UpgradeUtils.java:49-68,107-117` |
| Progress | pauses without energy, output room or per-tick chemical; resets when the main input or a one-off chemical is missing | api `CachedRecipe.java:316-320,396-401`, `InputResourceHandler.java:92-96` |

## Factories

| Fact | Value | Where |
|---|---|---|
| Processes | 3 / 5 / 7 / 9 | `tier/FactoryTier.java:17-20` |
| Energy | the machine's usage per running process; capacity × processes | `tile/factory/TileEntityFactory.java:254`, `content/blocktype/Factory.java:44` |
| Tank | 210 × processes (infusing 1,000 × processes) | `tile/factory/TileEntityItemStackChemicalToItemStackFactory.java:133-137` |
| Extra slot | one shared chemical item or combiner extra slot; sawing has a secondary output per process | same file `:147`, `TileEntityCombiningFactory.java:80`, `TileEntitySawingFactory.java:102-111` |
| Auto-sort | off by default; spreads inputs of one kind evenly over empty processes | `TileEntityFactory.java:101,602-760` |

## Tier installer

| Fact | Value | Where |
|---|---|---|
| Steps | basic: machine → basic factory; advanced, elite, ultimate: one tier up | `registries/MekanismItems.java:147-150`, `item/ItemTierInstaller.java:80` |
| Blocks | factory machines, factories, bins, energy cubes, fluid tanks, chemical tanks; not transmitters | `content/blocktype/Machine.java:33`, `Factory.java:37-39`, `registries/MekanismBlockTypes.java:845-870,929-959` |
| Kept | facing, energy, items, per-process progress, upgrades, side config, chemical tank | `upgrade/MachineUpgradeData.java`, `AdvancedMachineUpgradeData.java:19-21` |
| Refused | while someone has the menu open | `item/ItemTierInstaller.java:87` |
| Consumed | one item, not in creative | `item/ItemTierInstaller.java:146` |

## Electric pump (`tile/machine/TileEntityElectricPump.java`)

Ticks 19 (`:83`); 2 FE/t every tick while it can store another bucket (`config/UsageConfig.java:68`, `:150-172`);
tank 10,000 mB (`:84`); pushes up to 256 × (speed + 1) mB/t into the block above (`:85,176-181,393-397`); energy
from the back only (`:132`); range 80 (`config/GeneralConfig.java:234-235`). Search: the block below first, then
neighbours of known sources within the range, one fluid kind at a time (`:202-250`). Water or lava stays when its
source-conversion game rule is on (`:310-321`); with a filter upgrade water gives 10 mB of heavy water (`:323-328`).

## Generators

| Block | Facts | Where |
|---|---|---|
| Heat | 240 FE; lava tank 1,000 mB burning 100 mB/t for 100 heat; item fuel = 1,000 × burn time ÷ lava bucket's mB; +7 heat per adjacent lava, +10 in the Nether; up to 159 FE/t | `generators/config/GeneratorsConfig.java:121-130`, `GeneratorsStorageConfig.java:22-23`, `tile/TileEntityHeatGenerator.java:67-69,113,187-204` |
| Gas-burning | 1,000 mB tank; 2,000 FE; hydrogen 2 FE/mB, ethene 8 FE/mB, at most 10 mB/t × tank fullness | `generators/config/GeneratorsConfig.java:136-137`, datagen `chemical_attribute_fuel.json` |
| Bio | 600 FE; 64 mB per bio fuel; 576 mB tank; 25 FE/t burning 1 mB/t | `generators/config/GeneratorsConfig.java:108-115`, `GeneratorsStorageConfig.java:24-25` |
| Solar, advanced solar | 2 / 12 FE/t peak; 40 / 240 FE | `generators/config/GeneratorsConfig.java:99-102` |
| Wind | 1 to 5 FE/t by height; 100 FE | `generators/config/GeneratorsConfig.java:143-153` |

Generators push energy from the front only (`generators/tile/TileEntityGenerator.java`).

## Storage and transmitters

| Fact | Value | Where |
|---|---|---|
| Energy cubes | 5,000 / 10,000 / 25,000 / 75,000 FE, output capacity ÷ 10 (ultimate unlimited) | `tier/EnergyCubeTier.java:28-32` |
| Chemical tanks | 64,000/1,000, 256,000/16,000, 1,024,000/128,000, 8,192,000/512,000 mB and mB/t | `tier/ChemicalTankTier.java:27-31` |
| Fluid tanks | 32,000/1,000, 64,000/4,000, 128,000/16,000, 256,000/64,000 | `tier/FluidTankTier.java:27-31` |
| Universal cables | 400 / 1,600 / 6,400 / 25,600 FE/t | `tier/CableTier.java:29-32` |
| Mechanical pipes | 2,000/250, 8,000/1,000, 32,000/8,000, 128,000/32,000 | `tier/PipeTier.java:30-33` |
| Pressurized tubes | 4,000/750, 16,000/2,000, 256,000/64,000, 1,024,000/256,000 | `tier/TubeTier.java:30-33` |
| Thermodynamic conductors | conduction 5, heat capacity 1, insulation 10 / 400 / 8,000 / 100,000 | `tier/ConductorTier.java:30-33` |
| Logistical transporters | items per pull 1 / 16 / 32 / 64, speed 5 / 10 / 20 / 50 (100 = one block) | `tier/TransporterTier.java:32-35` |
| Transporter pulls | every 3 ticks; 10 after a pull; back-off up to 40 | `content/network/transmitter/LogisticalTransporterBase.java:158-219` |
| Lost items | go home, else idle along the line, else drop | `content/transporter/TransporterPathfinder.java:167-290` |
| Transporter progress | 0 entering, 50 the middle, 100 leaving; + speed a tick; a stack turned back restarts at 0, one rerouted where it stands at 50 | `content/network/transmitter/LogisticalTransporterBase.java:244,295-297` |
| Transporter pulls (exact) | every 3 ticks while nothing comes; 10 after a pull; after n failed pulls min(40, e^n) | `LogisticalTransporterBase.java:163,211,218` |
| Transporter path cost | ultimate speed ÷ own speed per transporter (restrictive 1,000); cheapest destination first, then the shorter path | `LogisticalTransporterBase.java:429`, `RestrictiveTransporter.java:13-14`, `content/transporter/TransporterPathfinder.java:59,341,459,504` |
| Inserting into a transporter | takes up to the pull amount on sides that accept, when a destination takes it | `capabilities/item/TransporterItemHandler.java:48,60` |
| Connection modes | normal → push → pull → none (configurator sneak right-click on the side pointed at); normal and pull accept, normal and push send | `lib/transmitter/ConnectionType.java:66-71`, `tile/transmitter/TileEntityTransmitter.java:254-267` |

## Bins

| Fact | Value | Where |
|---|---|---|
| Capacity | 4,096 / 8,192 / 32,768 / 262,144; creative unlimited | `tier/BinTier.java:25-29` |
| Front only | clicks on other faces pass | `block/basic/BlockBin.java:83-84` |
| Right-click | inserts the held stack; a second right-click within 5 ticks inserts every matching item | `BlockBin.java:95-143` |
| Left-click front | takes 1 item; a stack while sneaking | `BlockBin.java:37-69` |
| Lock | sneak right-click front with an empty hand; locks to the stored item; not on empty or creative bins | `BlockBin.java:86-87`, `inventory/slot/BinInventorySlot.java:108-118` |
| Automation | every face inserts and extracts | `tile/TileEntityBin.java:73-74` |
| Dropped item | keeps contents in `mekanism:items` and lock in `mekanism:lock` | `registries/MekanismDataComponents.java:131-145` |
| Comparator | amount ÷ capacity × 15 | `component/containers/type/ResourceContainerType.java:313-331` |
| Creative | manual insert fills it; automation insert voids; contents never change | `BinInventorySlot.java:56-93` |
| Bins in bins | refused | `BinInventorySlot.java:28` |

## Advancement triggers

| Trigger | Fired when | Where |
|---|---|---|
| `logged_in` | a player logs in | `CommonPlayerTracker.java:42-48` |
| `use_tier_installer` | a block was upgraded; condition: tier | `item/ItemTierInstaller.java:147-149` |
| `alloy_upgrade` | an alloy upgraded a transmitter | `tile/transmitter/TileEntityTransmitter.java:336-390` |
| `use_gauge_dropper` | a tank was dumped, filled or drained; condition: action | `network/to_server/PacketDropperUse.java:108-156` |
| `configuration_card` | data copied (`copy: true`) or pasted | `item/ItemConfigurationCard.java:83,105` |
| `damage` | laser or radiation damage; condition: type, killed | `tile/laser/TileEntityBasicLaser.java:265`, `lib/radiation/capability/RadiationEntity.java:69` |
| others | cardboard box unboxed, Robit skin, seismic reader, SPS experiment, laser blocked, teleport | see `advancements/MekanismCriteriaTriggers.java:35-46` |

## Side configuration

Data types: none, input, input 1, input 2, output, output 1, output 2, input-output, energy, extra
(`tile/component/config/DataType.java:22-31`). The enrichment chamber starts with front, left, top and bottom on input,
right on output and back on energy; energy enters from every side (`component/component/AttachedSideConfig.java:296-316`).
Left is the facing turned clockwise. A configurator sneak right-click steps the clicked face to the next type
(`item/ItemConfigurator.java:121-145`).
Machines with an extra slot (combiner, metallurgic infuser, compressor, purification and injection
chambers) start with the bottom on extra (`EXTRA_MACHINE`, `AttachedSideConfig.java:14-15`); factories take
their machine's (`registries/MekanismBlocks.java:1121-1126`). Input reaches the input slots to put in, output the
outputs to take out, input-output both, energy and extra their slot both ways
(`tile/component/TileComponentConfig.java:184-207`; factories add extra, `tile/factory/TileEntityFactory.java:149-157`).
Relative sides of a block facing up or down are as if it faced north turned about the x axis
(`api/RelativeSide.java`, `fromDirections`). The configurator's mode is the item's
`mekanism:configurator_mode` component, items by default (`item/ItemConfigurator.java:79`).

## Chemical side configuration

Presets (`component/component/AttachedSideConfig.java:31-181`, `LightConfigInfo` at `:223-327`), by block
(`registries/MekanismBlocks.java:281-873`): the osmium compressor and metallurgic infuser `ADVANCED_MACHINE`
(chemicals all input, right output, not ejecting); purification and injection chambers and the nucleosynthesizer
`ADVANCED_MACHINE_INPUT_ONLY`; oxidizer and pigment extractor `CHEMICAL_OUT_MACHINE` (only the right face, output,
ejecting); dissolution chamber `DISSOLUTION` and washer `WASHER` (all input, right output, ejecting);
crystallizer `CRYSTALLIZER` and painting machine `PAINTING` (all input); chemical infuser and pigment mixer
`TWO_INPUT_AND_OUT` (left input 1, right input 2, front output); separator `TWO_OUTPUT` (left output 1, right
output 2); rotary condensentrator `OUT_EJECT_LEFT`; centrifuge and solar neutron activator `FRONT_OUT_EJECT_NO_TOP`
(all input, front output, top closed); reaction chamber `REACTION` (`OUT_EJECT`); chemical tanks `CHEMICAL_TANK`
(all input, front output, ejecting). What each type reaches is set by `setupInputConfig`, `setupOutputConfig`
and `setupIOConfig` (`tile/component/TileComponentConfig.java:143-180`) or the tile's own `ChemicalSlotInfo`s
(infuser, mixer, separator). The ejector pushes each output tank through every face whose type can output
(output, input-output, output 1, output 2) and reaches it (`tile/component/TileComponentEjector.java:180-215`,
`tile/component/config/DataType.java:68-70`).

## Configurator modes

The modes, in order: configurate items, fluids, chemicals, energy, heat, then empty, rotate and wrench
(`item/ItemConfigurator.java:237-244`). The "Item Mode Switch" key (`key.mekanism.mode`, N by default,
in the Mekanism category) steps the held configurator's mode, backwards with sneak held, and the server says
"Configure State: <mode>" (`client/key/MekanismKeyHandler.java:33-47`,
`network/to_server/PacketModeChange.java:43-52`, `ItemConfigurator.java:208-215`). A configurating mode is
shown as "Configurate (<transmission>)" in bright green; empty is dark red, rotate yellow, wrench pink.
Rotate mode lets a plain click turn a directional block (four-way blocks clockwise, six-way through
north, east, down, south, west, up) and a sneaking click face it away from the clicked face; wrench mode
dismantles on a sneaking click into the player's inventory; empty drops every slot's items, a creative bin
only for a creative player (`ItemConfigurator.java:84-106`, `:155-191`, `:198-200`;
`tile/base/TileEntityMekanism.java:516-566`; `util/MekanismUtils.java:236-248`;
`util/WorldUtils.java:449-475`).

## Heat

Constants from the API (`src/api/java/mekanism/api/heat/HeatAPI.java`): ambient 300 K, air inverse coefficient 10,000,
default heat capacity 1, inverse conduction 1, inverse insulation 0; ambient = 300 + 25 × (biome temperature − 0.8),
the biome temperature clamped to ±5.

| Fact | Value | Where |
|---|---|---|
| To a neighbour | only to a cooler one: (T − T_final) ÷ (both inverse conductions) × capacity, T_final by calorimetry | `capabilities/heat/ITileHeatHandler.java:63-90` |
| To the air | each of six sides: (T − ambient) ÷ (10,000 + insulation + conduction) × capacity | `ITileHeatHandler.java:42-51` |
| Conductors | inverse conduction 5, capacity 1, insulation 10 / 400 / 8,000 / 100,000 | `tier/ConductorTier.java:30-33` |
| Resistive heater | capacity 100, conduction 5, insulation 10; 100 FE/t; 0.24 heat per FE; energy on its left and right | `tile/machine/TileEntityResistiveHeater.java:49-53,81,100`, `config/GeneralConfig.java:145` |
| Fuelwood heater | capacity 100, conduction 5, insulation 10; 400 heat a tick while burning; fuel burns half its furnace time | `tile/machine/TileEntityFuelwoodHeater.java:34-36,64,80`, `inventory/slot/FuelInventorySlot.java:35`, `config/GeneralConfig.java:141` |

## Dynamic tank

The shape (`lib/multiblock/CuboidStructureValidator.java:26-180`): a cuboid 3 to 18 blocks along each axis; a
block on an edge must be a frame (the dynamic tank casing, `content/tank/TankValidator.java:12-21`), any other wall
block a casing, valve or structural glass (glass interfaces as `IStructuralMultiblock`), and every block inside air.
The tank holds the whole cuboid's volume, walls included, times `dynamicTankFluidPerTank`, 16,000 mB by default
(`lib/multiblock/MultiblockData.java:183-190`, `content/tank/TankMultiblockData.java:147-152`,
`config/GeneralConfig.java:164-165`), in one `MergedTank` of a fluid or a chemical (`TankMultiblockData.java:68-76`).
A plain click with a fluid or chemical container on a formed tank fills or empties it through the tank's handlers;
any other plain click opens its screen (`tile/multiblock/TileEntityDynamicTank.java:32-46`).

## Induction matrix

The shape is the cuboid of the dynamic tank with induction casing as the frame and induction ports as the valves
(`content/matrix/MatrixValidator.java:26-35`); inside, besides air, it takes induction cells and providers of every
tier (`:37-57`), and fails to form without at least one of each (`:59-75`). A cell stores 20,000 J (basic),
40,000, 100,000 or 300,000 (`tier/InductionCellTier.java:28-31`); a provider moves 256 J a tick (basic), 2,048,
16,384 or 131,072 (`tier/InductionProviderTier.java:28-31`). The matrix stores the sum of its cells and takes
in, and separately gives out, at most the sum of its providers a tick (`content/matrix/MatrixEnergyContainer.java:209`,
`:260-266`). A port takes energy on input and gives it on output, its `active` state, and on output emits into the
block beside it each tick (`tile/multiblock/TileEntityInductionPort.java:40-61`, `MatrixMultiblockData.updateEjectors`);
a sneaking right click with a configurator switches it and says `matrix.mekanism.induction_port.configurator_mode`
with Input in bright green or Output in red (`TileEntityInductionPort.java:64-70`,
`util/text/BooleanStateDisplay.java`).

## Thermal evaporation plant

The shape (`content/evaporation/EvaporationValidator.java:23-82`): a cuboid 4 by 4 and 3 to 18 high
(`EvaporationMultiblockData.java:87`), walked without its top; thermal evaporation blocks are the frame, valves the
valves and the controller an `OTHER` casing, exactly one of it. On the top layer the corners are ignored, the edges
take any casing and the middle must be open. Every tick (`EvaporationMultiblockData.java:181-185`, `:253-271`) the
tower gains `solars × 0.2 × capacity` heat, one per advanced solar generator on a top corner that sees the sun
(`:371-377`), then moves toward the average of its eight corners' biome temperatures (`:162`) by
`0.02 × √|T − ambient|` (to it outright within 0.001 K); its heat capacity is 100 per layer and every one of its blocks
answers the heat capability with it (`tile/multiblock/TileEntityThermalEvaporationBlock.java:58-60`). The rate is
`(min(T, 3000) − 300) × 0.4 × height ÷ 18` (`:88`, `:184`); below one a recipe takes `⌈1 ÷ rate⌉` ticks for one
operation, otherwise one tick for `⌊rate⌋` operations (`:335-336`). The input tank holds the volume over four times
64,000 mB and takes only recipe inputs; the output tank holds 10,000 mB (`:278-282`, `config/GeneralConfig.java:287-298`);
valves fill the input and drain the output. The recipes (`data/mekanism/recipe/evaporating`) turn 10 mB of
`#minecraft:water` into 1 mB of brine and 10 mB of `#c:brine` into 1 mB of lithium.

## Pulling transmitters

A pipe or tube side set to pull takes, each tick, up to its tier's transfer rate (limited by its room) from the block
beside it, the first resource that block gives (`content/network/transmitter/BufferedResourceTransmitter.java:183-218`).
Pipe rates are 250, 1,000, 8,000 and 32,000 mB (`tier/PipeTier.java:30-33`), tube rates 750, 2,000, 64,000 and
256,000 mB (`tier/TubeTier.java:30-33`). Pipes are large transmitters (core 4 to 12 sixteenths), tubes small (5 to 11)
(`block/transmitter/BlockLargeTransmitter.java`, `BlockSmallTransmitter.java`).

## Supercritical phase shifter

The shape (`content/sps/SPSValidator.java:31-98`): a 7 by 7 by 7 cuboid whose every face follows `ALLOWED_GRID`,
0 ignored, 1 frame (SPS casing) and 2 other (casing, port or structural glass); inside, air or supercharged coils, and
every coil must be right behind a port (`postcheck`). The grid is symmetric, so which face axis is horizontal does not
matter. Each tick (`content/sps/SPSMultiblockData.java:109-185`) a port with a coil behind it hands all of its energy
to the SPS while it can run (polonium in, antimatter not full; `TileEntitySPSPort.java:52-62`, `:258-275`); the SPS
needs `(1,000 − processed) + 1,000 × (room − 1)` mB to fill up, processes `energy ÷ 4,000` mB of polonium a tick
(`spsEnergyPerInput`), carries fractions over, and makes 1 mB of antimatter per 1,000 mB processed
(`spsInputPerAntimatter`, `:187-222`, `config/GeneralConfig.java:302-307`). The input tank holds twice that
(`:104-106`), the output tank 1,000 mB, and each port buffers 400 kJ (`config/StorageConfig.java:26-27`). A port on
input takes chemicals, on output gives them and pushes antimatter out of its face; a sneak click toggles it
(`TileEntitySPSPort.java:66-69`, `:95-100`).

## Thermoelectric boiler

The shape (`content/boiler/BoilerValidator.java:43-144`): a cuboid of boiler casing (frame), boiler valves and
structural glass; inside, air, pressure dispersers and superheating elements. There must be dispersers and elements;
the dispersers must fill one whole inner layer and be the only ones; the elements must all touch one another below
that layer (`HEATING_ELEMENT_CHECKER`). The water cavity is every air or frame block from the floor up to under the
dispersers, connected from one of them, and every air block above the floor must be in it; the steam cavity is the full
width and length from above the dispersers to the roof (`renderLocation` is the lowest corner moved up one,
`MultiblockData.java:186`). Water holds 16,000 mB and steam 160,000 mB a block (`BoilerMultiblockData.java:315-329`,
`config/GeneralConfig.java:272-275`). The heat capacity is 50 per wall block (`:64`, `:150`); the boiler loses
`(T − ambient) ÷ 110,001` of it a tick (`simulateEnvironment`, `:304-309`). Above 373.15 K (`util/HeatUtils.java:17`) it
boils `⌊0.2 × min((T − 373.15) × capacity × 0.7, 16,000,000 × elements) ÷ 10⌋` mB, limited by the steam room, and loses
`10 ÷ 0.2` heat a mB (`:166-232`, `:298-301`, `maxEnergyPerSteam` 10 at `config/GeneralConfig.java:185`). Superheated sodium (`chemical_attribute_heated_coolant.json`: enthalpy 5, and
`HeatedCoolant.java:30-35` defaults: conductivity 0.4, temperature 100,000 K) is held 256,000 mB a water-cavity block and
cooled sodium 256,000 mB a steam-cavity block (`config/GeneralConfig.java:276-279`); each tick, after the air,
`round(0.4 × hot × (1 − T ÷ 100,000))` mB turn back into sodium, as room allows, adding 5 heat each (`BoilerMultiblockData.java:175-190`). The casing and
valves answer the heat capability with the boiler's (`TileEntityBoilerCasing.java:42-44`). Valves take water on input,
give steam on output steam and cooled coolant on output coolant (`TileEntityBoilerValve.java:51-58`), and a sneak
click steps to the next mode, saying it in green, red or cyan (`:96-101`, `AttributeStateBoilerValveMode.java:45-47`).

## Industrial turbine

The shape (generators `content/turbine/TurbineValidator.java:57-203`): a cuboid at least 5 by 3 by 5 and at most 17 by 18 by 17
(`MAX_BASE`), odd in length and width, of turbine casing (frame) with valves and vents (vents count as other casing)
and structural glass in the walls. Inside: one rotational complex in the centre column, turbine rotors only in that
column and in an unbroken run from the floor to under the complex, with blades on them; a full layer of pressure
dispersers around the complex and no others; at least one electromagnetic coil, all connected to the block above the
complex; saturating condensers only above the complex; at least one vent, none below the complex. The structure must
be wide enough: `(min(length, width) − 3) ÷ 2 ≥ (complex height + 1) ÷ 4`. The rotor section holds 64,000 mB of steam a
block (`TurbineMultiblockData.java:249-251`) and the whole turbine 100 J a block (`:258-263`). Each tick (`:146-201`) it
uses `min(steam, max flow) × steam ÷ capacity`, max flow being the least of `section blocks × dispersers × 1,280` and
`vents × 32,000` (`:209-212`); when the flow ratio reaches `0.1 + 0.015 × blades` (`:53-54`) it makes the ratio of
`min(coils, 28 ÷ 4) × 143` J (`:214-216`, `:276-278`, `config/GeneratorsConfig.java:21-22`), and it condenses
`min(flow, 64,000 × condensers)` mB of water, doing nothing that tick if the water would not fit (`:286-288`). A turbine
blade click on a rotor adds a blade to the lowest rotor below with room, then upwards; an empty-hand click takes the
top blade off (`tile/turbine/TileEntityTurbineRotor.java:83-140`, `block/turbine/BlockTurbineRotor.java:33-67`).

## Fission reactor

The shape (generators `content/fission/FissionReactorValidator.java:52-177`): a cuboid of fission reactor casing (frame)
with ports (valves), logic adapters (other) and structural glass in the walls; inside, air, fission fuel assemblies
and control rod assemblies. Each column holding either must have exactly one control rod, at least one fuel assembly,
the assemblies unbroken, and the rod right above the top one. The surface area counts 6 a fuel assembly less 2 for
each touching pair. Fuel holds 8,000 mB an assembly, cooled coolant 100,000 mB and heated coolant 1,000,000 mB a block
of the whole reactor (`FissionReactorMultiblockData.java:604-617`, `config/GeneratorsConfig.java:190-196`); heat
capacity is 1,000 per wall block (`:182-183`). Each tick (`:201-283`): when active it burns `min(rate limit 0.1,
stored, assemblies × 1)` mB, keeping the fraction, and adds `burn × 1,000,000` heat and as much waste, whole mB going to
the waste tank (`:496-528`, `config/GeneratorsConfig.java:180-189`); it turns
`efficiency × (heat − 373.15 × capacity) × conductivity ÷ enthalpy` mB of coolant into its heated form, where the
efficiency is `min(1, surface ÷ assemblies ÷ 4)`, water's conductivity is 0.5 and enthalpy `10 ÷ 0.2`, sodium's 1 and
5 (`:436-494`, `:584-590`, data map `chemical_attribute_cooled_coolant.json`); it loses
`(T − ambient) ÷ 20,010` of its heat (`:278-283`); above 1,200 K damage grows by `min(T, 1,800) ÷ 12,000` a tick, below
it heals by `(1,200 − T) ÷ 120,000`; at full damage and over 1,200 K a roll under `damage ÷ 100 × 0.001` melts it down
(meltdowns are on by default; with them off it is force-disabled until under 1,200 K and below full damage instead,
`:325-358`). A meltdown (`common/lib/radiation/Meltdown.java`) lasts 100 ticks; each tick, when a random int is a
multiple of 10 and a roll is under the reactor's heat × `EXPLOSION_CHANCE` 1/512,000 (`:85`), an explosion of radius
8 (`config/GeneratorsConfig.java:204-205`) with fire goes off at a random block of the reactor, and the first one also
breaks the wall block nearest it on every axis; the reactor then dumps its heated coolant and is switched off
(`meltdownHappened`, `:365-398`). A port's sneak
click steps input, output waste, output coolant (`TileEntityFissionReactorPort.java:90-95`,
`AttributeStateFissionPortMode.java:46-49`); a logic adapter on activation sets the reactor active when its redstone
changes (`TileEntityFissionReactorLogicAdapter.java:159-168`).

## Fusion reactor

The shape (generators `content/fusion/FusionReactorValidator.java:27-82`): a 5 by 5 by 5 cuboid whose faces follow the
grid `{0,0,1,0,0},{0,1,2,1,0},{1,2,2,2,1},{0,1,2,1,0},{0,0,1,0,0}` (0 ignored, 1 frame, 2 frame, port or other: the
controller, logic adapter and laser focus matrix); the controller must be in the middle of the top and nowhere else;
the inside is air. Constants (`FusionReactorMultiblockData.java:85-93`, `config/GeneratorsConfig.java:23-24`,
`:217-243`): plasma heat capacity 100, casing heat capacity 1, plasma-to-casing conductivity 0.2, burn temperature
100,000,000 K, 10,000,000 heat per mB of fuel, thermocouple efficiency 0.02, casing-to-air conductivity 0.1, water
heating ratio 0.3, 1,000 mB fuel tanks, 1,000,000,000 energy, 1,000,000 mB water and 100,000,000 mB steam per
injection rate, 50 J per energy unit, at most 1,000 passive generation; the default injection rate is 2, at most 98.
Laser energy adds `energy × 20 ÷ 100` K to the plasma, ten times that before it burns (`:226-237`). Each tick (`:239-436`):
at or over the burn temperature, a reactor not burning empties a full hohlraum (10 mB, `:88-95`) into its fuel tank
and lights; a burning one injects `min(room, 2 × min(deuterium, tritium), rate)` rounded down to even, half from each,
then burns `clamp(T − 100,000,000, 0, fuel)` mB, adding `10,000,000 × burned ÷ 100` K, and goes out when it burns none;
below it, it goes out. Then the plasma gives `0.2 × (Tp − Tc)` heat to the casing; with water,
`0.3 × (Tc − ambient)` heat makes `0.2 × heat ÷ 10` mB of steam as room allows, taking 50 heat a mB; and
`0.1 × (Tc − ambient)` goes to the air, `heat × 0.02 ÷ (980,000,001 × 0.02) × 1,000` of it made into energy. Ports
switch between input and output on a sneak click (`TileEntityFusionReactorPort.java:98-103`); a creative player's click
on a focus matrix sets the plasma to `rate × 10,000,000 + 100,000,000` (`TileEntityLaserFocusMatrix.java:23-50`).

## Lasers

A laser (`tile/laser/TileEntityLaser.java:19-27`) uses 20 a tick (`config/UsageConfig.java:93-94`) and stores four
ticks of it (`block/attribute/AttributeEnergy.java:11`), taken from its back. Each tick a laser with that much fires it
along its facing up to 64 blocks (`config/GeneralConfig.java:219-220`), hitting the first block in the way; a laser
receptor there takes what it takes, other blocks are dug and entities hurt (`TileEntityBasicLaser.java:92-127`,
`:309-312`). Entities in the beam's box (`getEnergyScale`, `:425-428`: energy ÷ 20 ÷ 10, at most 0.6, wide) are, nearest
first, set on fire for `energy ÷ 2,500` ticks unless fire-immune and hurt with `mekanism:laser` for `energy ÷ 2,500`
(`laserEnergyPerDamage`, `config/GeneralConfig.java:223-224`); each takes from the beam 2,500 per point of health it
lost (`:238-292`). Any other block hit is dug, dropping as to a fake player holding an atomic disassembler, once
100,000 × its hardness (`laserEnergyPerHardness`, `:221-222`) has hit it; the progress resets when the beam moves or
stops (`:298-330`; `aestheticWorldDamage`, on by default, `:129-130`). A burning fusion reactor hurts every entity in
its inside with `mekanismgenerators:fusion` for 50,000 every tick (`FusionReactorMultiblockData.java:284-286`,
`:317-324`). An amplifier (`TileEntityLaserAmplifier.java:68-104`) stores 80,000,000 (`config/StorageConfig.java:20-21`)
from beams only (`TileEntityLaserReceptor.java:18-22`), gives it to any side, and fires
`clamp(stored, min threshold 0, max threshold 80,000,000)` each tick its delay (0) and redstone control allow: ignored,
with a signal, without one, or on a rising edge (`tile/base/TileEntityMekanism.java:1120-1131`).
