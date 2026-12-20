# Port status

Mekanism 10.8.0 (branch 26.3, commit in `tools/MEKANISM_COMMIT`) on Horizon SDK c666da0 (Nightly 2026-12-20; play-tests so far on 7ec3f5b). ✅ works · 🟡 partial · ⛔ stubbed or missing.

Some of it has been played: see the `played:` proofs in [PORT.md](PORT.md). "Works" means the code is written, unit-tested, and passes `cargo horizon-mod check` and Horizon's own content loader (`horizon-mod-package`'s `Content::read`). It has not been tried in a world.

## Content (data, from `tools/convert.py`)

| Area | Status | Notes |
| --- | --- | --- |
| Blocks (477: 182 core, 24 generators, 271 additions) | ✅ | Declarations from vanilla templates, with Mekanism's strengths, light, state properties and outline shapes computed from the models. |
| Items (265) and buckets of 22 fluids | ✅ | Tools and armour get vanilla templates with Mekanism's durability; pickaxes, axes, shovels, hoes and paxels carry Mekanism's mining speed and tier as a `minecraft:tool` component. |
| Recipes (3,221) | ✅ | Crafting, smelting and all machine recipe types load. `mek_data` and `paxel` recipes become plain shaped recipes (no data copying from ingredients). 3 special recipes left out. |
| Tags, loot tables, damage types, trim materials | ✅ | Loot `copy_components` from block entities is done by native code (`keep.rs`, below); the cardboard box fills `mekanism:block_data` itself (`cardboard.rs`). |
| Models, textures, blockstates, lang, sounds, particles, atlases | ✅ | 70 Java-drawn blockstate variants and 27 item models fall back to their base model (energy cube sides, tanks' fluid, QIO, shields). |
| Transmitter models | 🟡 | Generated multipart core plus arms per side (Mekanism uses an OBJ model with Java-picked parts). Mekanism's tier colours and transporter glass are approximate. |
| Ores and worldgen | ✅ | Tin, osmium, uranium, fluorite and lead veins and salt disks, with Mekanism's default config values resolved to vanilla placements. Retrogen left out. |
| Tier installers | ✅ | Machine to factory and factory, bin, cube and tank tiers up, keeping contents. |
| Advancements | 🟡 | All load; `logged_in`, `use_tier_installer`, `alloy_upgrade`, `teleport` and `damage` (laser death), `configuration_card`, `unbox_cardboard_box` and `use_gauge_dropper` fire; the SPS experiments, shield-blocked lasers, radiation, Robit skins, vibrations and teleporter wait for their features. |
| Alloy upgrades (`alloys.rs`) | ✅ | Infused, reinforced and atomic alloys right-clicked on a cable, pipe, tube, transporter or conductor upgrade the eight nearest transmitters one tier below in its network, keeping connections and contents, and use one alloy. Not played. |
| Creative tabs | ✅ | One per module. |

## Native code (`src/`)

| System | Status | Notes |
| --- | --- | --- |
| Energy in joules, upgrade math (`energy.rs`) | ✅ | Speed, energy and chemical upgrades follow Mekanism's formulas; unit-tested. Buffers are clamped to `i32` ([gap 1](docs/API_GAPS.md)). |
| Chemicals (`chemical.rs`, `tanks.rs`, `transfer.rs`) | 🟡 | Ids, tags, tints, saved tanks, and a `mekanism:chemical` capability between blocks. No chemical items yet. |
| Recipes (`recipe.rs`) | ✅ | Enriching, crushing, smelting, compressing, purifying, injecting, infusing, combining, sawing, chemical conversion and oxidizing parsed. A test parses every converted file. |
| Block facing on placement | ✅ | 90 four-way and 28 six-way blocks face the placer. |
| Basic machines (9) | ✅ | Enrichment chamber, crusher, energized smelter, metallurgic infuser, osmium compressor, combiner, purification chamber, chemical injection chamber, precision sawmill. Each has energy, processing, chemical tank filled from items, upgrade slots, the `active` state, hopper I/O, a menu, and a screen with progress, energy and chemical bars. |
| Side configuration (`sides.rs`, `side_screen.rs`) | 🟡 | Items and energy per face on the nine machines, factories and chemical machines; chemicals on chemical machines, advanced machines, factories and chemical tanks; fluids on the washer, separator, reaction chamber and rotary condensentrator. Mekanism's presets, set with the configurator or a side configuration window (a tab on the machine screen's right edge: each transmission's faces in Mekanism's cross, click steps, right click back, sneak sets none, auto-eject toggle, clear and clear all). Auto-eject pushes output slots' items every half second and chemicals and fluids through output faces, with Mekanism's defaults (items off). Configurator played; the window and fluid sides not yet. Not there: energy cubes' side configuration, a window on chemical tanks (no screen), Mekanism's own item presets on chemical machines (their extra item slots aren't ported, so they get the basic machine preset), the transporter colour tab. |
| Energy items in machines' energy slot | ✅ | Energy items (`mekanism:energy` component) and energy-conversion recipes charge machines; generators charge items. |
| GUI look (`gui.rs`) | ✅ | Machine, chemical machine, factory, generator, pump and fuelwood heater screens draw Mekanism's own sprites: the nine-sliced panel, red input, blue output and power slots, the vertical power bar, gauges with their scale and the progress bar. Not played. Mekanism's side tabs (upgrades, side configuration, redstone) and its exact widget positions aren't there; gauges are filled with the chemical's tint, not its texture. |
| Universal cables | ✅ | Four tiers with Mekanism's rates. Energy passes cable to cable down the gradient and freely into machines (no network object). |
| Energy cubes | ✅ | Five tiers; output from the front face, input on all faces (Mekanism: all but the front). |
| Generators: solar, advanced solar, heat (lava, nether and furnace fuel), wind | ✅ | `fuel_generators.rs` has the heat generator. |
| Generators: gas-burning, bio | ✅ | Hydrogen and ethene with the wiki's burn rate; bio fuel to bioethanol. |
| Mechanical pipes, pressurized tubes, chemical and fluid tanks (`logistics.rs`) | ✅ | Four tiers each, moving down the gradient; pipe and tube arms set to pull take from the block beside them; tanks output from the front (chemical) or downwards (fluid). |
| Logistical transporters, thermodynamic conductors, heaters (`transporters.rs`, `heat.rs`) | 🟡 | Transporters: five kinds, Mekanism's speeds and pull amounts, cheapest-path routing, pull sides, hopper input, return home, drops, items drawn moving. Conductors and resistive and fuelwood heaters with Mekanism's heat model through a `mekanism:heat` capability. Configurator sneak right-click sets transporter and conductor sides to normal, push, pull or none (played). |
| Chemical machines (`chem_machines.rs`, `chem_engine.rs`): oxidizer, dissolution chamber, washer, crystallizer, infuser, electrolytic separator, rotary condensentrator, isotopic centrifuge, solar neutron activator, PRC, pigment extractor and mixer, painting machine, nucleosynthesizer | ✅ | Ore processing to ×4 works end to end. ×5 needs the purification and injection chain plus the chemical machines; all are there. |
| Factories (`factories.rs`) | ✅ | 36 factories, 3 / 5 / 7 / 9 processes, shared energy, tank and upgrades. No tier installers. Smelting and sawing played. |
| Bins (`bins.rs`) | ✅ | Five bins: hopper I/O, right-click and double-click insert, front left-click takes one (sneak: a stack), sneak lock; a broken or blown-up bin keeps its contents. Played. |
| Blocks keep their contents when broken (`keep.rs`) | ✅ | The 108 blocks whose Mekanism loot tables copy energy, items, chemicals, fluids, heat or upgrades (machines, factories, generators, energy cubes, fluid and chemical tanks, heaters...) drop as one item carrying them, nothing spilt, and get them back when placed; a broken energy cube's item charges like an energy tablet. Broken by a player or an explosion only (API gap 2). Not played yet. |
| Electric pump (`pump.rs`) | ✅ | Pumps source blocks below and around within 80, pushes fluid up, filter makes heavy water. Played. |
| Bounding blocks (`bounding.rs`) | ✅ | The digital miner, modification station, solar neutron activator, seismic vibrator, security desk, isotopic centrifuge, pigment mixer, wind generator and advanced solar generator fill Mekanism's footprints with bounding blocks: placed only where there is room, removed with the machine, broken together (with the machine's drop and contents), and a click opens the machine. Not played. Bounding blocks are full cubes and pass no capabilities, redstone or comparator output to the machine. |
| Digital miner (`miner.rs`) | 🟡 | Searches its area (radius 10 to 32, any Y range) for what its filters name and mines it top down, 80 ticks a block at 40 J/t plus Mekanism's area and silk touch costs, drops into its 27 slots (it waits when full); start, stop, reset, silk touch, inverse, radius and Y range on its screen; speed and energy upgrades. Filters are seven slots taking an item each (Mekanism: a filter screen with item, tag and mod filters and replacement blocks). No auto-eject, auto-pull, replacement, chunk loading or XP. Not played. |
| Teleporter (`teleporter.rs`) | 🟡 | With a frame of teleporter frames (any side, upright or flat), sends what walks into it to the nearest loaded teleporter on its frequency, here first, then in other dimensions, at Mekanism's cost (100 J + 2 J a block, 1,000 J more across dimensions, times riders); arrivals face out and aren't sent back until they step out; sounds and the `teleport` advancement. The frequency is the item in its frequency slot (same item and name links teleporters) instead of Mekanism's named public or private frequencies. The portable teleporter (1,000 J) takes a teleporter's frequency when used on it, then goes to the nearest one on it when used, at 100 J + 1 J a block. No portal drawn, no chunk loading. Not played. |
| QIO (`qio.rs`) | 🟡 | Drives (Mekanism's four sizes) hold items wherever they go; drive arrays put 12 on a frequency; the dashboard lists the frequency's items 45 a page, most first, to take out, with a deposit slot; importers pull and exporters push a stack every half second through the block behind them, by item filters; the redstone adapter signals while its target count is stored. The frequency is the item in each block's frequency slot (as the teleporter). No crafting window, search, upgrades, tag or mod filters, or portable dashboard. Not played. |
| Robit | ⛔ | Item only (needs a mod entity type Horizon can't declare yet, API gap 5). |

## Not started

These blocks and items load (model, recipe, loot) but do nothing yet. Found by checking every block and item id against `src/` on 2026-12-20; the rows above didn't list them.

| Block or item | Status | Notes |
| --- | --- | --- |
| Personal chest and personal barrel | ⛔ | No inventory or owner lock. |
| Chargepad | ⛔ | Doesn't charge what stands on it. |
| Nutritional liquifier, canteen | ⛔ | No food to nutritional paste; the canteen doesn't drink. |
| Fluidic plenisher | ⛔ | Doesn't place fluids. |
| Radioactive waste barrel | ⛔ | Holds nothing. |
| Industrial alarm | ⛔ | Silent. |
| Dimensional stabilizer | ⛔ | Loads no chunks. |
| Laser tractor beam | ⛔ | Not a laser receptor; collects no drops. |
| Logistical sorter | ⛔ | No filters, doesn't sort. |
| Quantum entangloporter | ⛔ | No frequency inventory, tanks, energy or heat. |
| Seismic vibrator, seismic reader | ⛔ | The vibrator fills its bounding blocks only; the reader shows nothing. |
| Formulaic assemblicator, crafting formula | ⛔ | No auto-crafting. |
| Security desk | ⛔ | Fills its bounding block only; no ownership or security modes anywhere. |
| Electric bow, flamethrower | ⛔ | Items only. |
| Dictionary, network reader | ⛔ | Items only (Mekanism: tags of a block or item; a transmitter network's state). |
| Portable QIO dashboard | ⛔ | Item only. |
| Walkie-talkie (Additions) | ⛔ | Item only (Mekanism hooks voice chat mods). |
| Dynamic tank (`dynamic_tank.rs`) | 🟡 | Forms at any size from 3 to 18, 16,000 mB per block, one fluid or chemical; valves take and give both, buckets fill and empty it. Played. No screen, item slots or fluid render; contents kept in the lowest corner. |
| Induction matrix (`induction.rs`) | 🟡 | Forms at any size with cells and providers, stores and moves what they give, ports switch input and output with the configurator and push out. Played. No screen or charge slots; energy kept in the lowest corner. |
| Thermal evaporation plant (`evaporation.rs`) | 🟡 | Forms 4×4, 3 to 18 high; heated by heaters and advanced solar generators, makes brine and lithium at Mekanism's rate; valves fill and drain it. Played. No screen or item slots. |
| Supercritical phase shifter (`sps.rs`) | 🟡 | Forms on Mekanism's 7×7×7 grid with coils behind ports; turns polonium into antimatter at 1 MJ per mB; ports switch between input and output. Played. No screen, no damage inside. |
| Thermoelectric boiler (`boiler.rs`) | 🟡 | Forms with a disperser layer and superheating elements; boils water to steam with heat at Mekanism's rate; takes superheated sodium from a fission reactor and gives back sodium; valves switch input, output steam, output coolant. Played. No screen. |
| Industrial turbine (`turbine.rs`) | 🟡 | Forms with rotors, complex, dispersers, coils, condensers and vents; blades go on by clicking; turns steam into energy and water at Mekanism's rate. Played. No screen, no rotor animation. |
| Fission reactor (`fission.rs`) | 🟡 | Forms with fuel columns under control rods; burns fuel, heats, boils water to steam or sodium to superheated sodium, takes damage; ports switch modes; a logic adapter starts it with redstone. Played. Melts down, releasing radiation, and waste with no room left becomes radiation (not played). No screen or rate limit. |
| Fusion reactor (`fusion.rs`) | 🟡 | Forms; lasers heat it, a hohlraum lights it, burns deuterium and tritium, makes steam and energy, kills what is inside it; ports switch input/output. Played. No screen, no logic adapter output. |
| Laser, laser amplifier (`laser.rs`) | 🟡 | Fire into amplifiers and focus matrices, dig blocks, burn and hurt entities (MekaSuit laser dissipation soaks up and lets through part of the beam); amplifier redstone control. Played. No beam drawn; shields don't block it. |
| Tools module | 🟡 | All tools, armour and shields as vanilla-template items with Mekanism's durability. Tools mine at their material's speed and tier (osmium at iron tier, refined glowstone at diamond...); paxels mine everything a pickaxe, axe or shovel does and strip logs like an axe, with twice the durability. Not played. Mekanism-material swords, tools and paxels hit with Mekanism's attack damage and speed (refined obsidian sword 12); vanilla-material paxels keep the pickaxe's. Paxels don't flatten paths or till; horse and nautilus armour textures and shield rendering are approximate. |
| Additions module | 🟡 | Plastic blocks, glow panels, fences, slabs, stairs, roads. Obsidian TNT (`obsidian_tnt.rs`) primes with a 5-second fuse and a radius-12 blast (it looks like vanilla primed TNT; not played). Balloons are items only. Baby mobs need entity types Horizon can't declare yet (API gap 5): their spawn eggs place the adult vanilla mob. |
| Cardboard box (`cardboard.rs`) | ✅ | Packs a block with its block entity and items into a box, unpacks it with a sneaking empty-hand use; a broken packed box keeps the block on its drop. Not played. |
| Gauge dropper (`dropper.rs`) | 🟡 | Holds 16,000 mB of a chemical, drawn from or emptied into a block's chemical tanks by using it on the block; sneak-use in the air dumps it. Not played. No fluids; doesn't work on screen gauges. |
| Configuration card (`config_card.rs`) | ✅ | Sneak-use copies a block's side configuration and redstone control, use pastes it on the same kind of block, sneak-use in the air clears it; fires the configuration advancements. Not played. Miner filters aren't carried. |
| Configurator (`configurator.rs`) | 🟡 | Mode switch key (N, sneak for back), item, fluid, chemical and energy sides, transmitter connections, empty, rotate and wrench. Played (fluids not). Heat mode does nothing on any ported block, as in Mekanism (only the quantum entangloporter, not ported, has a heat configuration). No radial menu yet. |
| Free runners, jetpacks, scuba gear, hazmat suit (`gear.rs`) | ✅ | Worn in their slots. Free runners (430 J, charged like energy items) absorb falls at 1 J per half heart and, in regular mode, step up half a block; jetpacks burn 1 mB of hydrogen a tick for Mekanism's thrust in regular, hover and vector modes (the client moves itself, the server burns fuel and forgets the fall); a scuba tank switched on with a mask tops up air from its oxygen. Chest (G) and feet (B) mode keys. Jetpacks and scuba tanks fill by a click on a block giving hydrogen or oxygen (Mekanism: a tank's item slot). Not played. Jetpacks, scuba gear and free runners show nothing on the body (Java renderers); the gas mask's protection from magic damage and its effect speed-up aren't there; no HUD. |
| Atomic disassembler (`disassembler.rs`) | 🟡 | A 1,500 J tool that breaks and drops anything the basic tools can, at speed 20 (slow 8, fast 128, off), 1 J a block (fast 5 J), slower with too little energy; hits for 20 (4 empty) using 5 J; the mode key steps its mode. Energy items now show a charge bar. No vein mode. Not played. |
| Radiation and gauges (`radiation.rs`) | 🟡 | Radioactive chemicals released (a broken tank or machine, fission waste with no room, a meltdown) become sources that fall off with distance² and decay; players in reach take a dose, shielded by the hazmat suit, and a heavy dose hurts and tires them; the geiger counter and dosimeter report the dose rate and dose with decay times. Only players are irradiated; no geiger sounds or HUD. Not played. |
| Modules and modification station (`modules.rs`, `station.rs`) | ✅ | All 33 module types with Mekanism's stacks, slots, exclusives and settings, saved on the item; energy units double capacity. The station installs a module stack in 10 ticks at 10 J/t; its screen lists the modules and switches, steps, sets the mode-key flag of, and takes out the selected one. Not played. The screen is a text list with buttons (no icons, sliders or colour picker); modules on Java-world stacks aren't read. |
| Meka-Tool (`mekatool.rs`) | 🟡 | Breaks anything but `incorrect_for_meka_tool` at the excavation unit's speed and energy; blasting, vein mining (ores and extended), silk touch, fortune, attack amplification, farming (till, flatten, strip in a square), shearing abilities and teleportation work with Mekanism's costs; the mode key (N) steps its modules. Not played. No radial menu or lightning; shearing mobs is free; no dispenser use. |
| MekaSuit (`mekasuit.rs`) | 🟡 | Netherite armour; charged pieces take Mekanism's share of hits (15/40/30/15%) at 1 J a point for the damage types it supports; inhalation purification (magic, effects), electrolytic breathing, vision (night vision), solar and geothermal charging, jetpack unit (as the jetpack, with multipliers), elytra unit, gravitational modulation (flight), charge distribution, magnetic attraction, radiation shielding, laser dissipation, locomotive boosting (sprinting), hydraulic jump boost (boost key, left Ctrl) and step assist, servo, repulsor and soul surfer attributes, frost walker and soul speed. Head, chest, legs and feet mode keys. Not played. No body model or HUD; the gravitational boost and nutritional injection do nothing yet; the suit's share comes off before armour rather than after. |

## Checks

- `cargo test`: unit tests for energy and upgrade math, chemicals, recipe parsing (every converted recipe), processing ticks, slots, data packing, cable pushing, solar and wind output, and facing.
- `cargo clippy --all-targets -- -D warnings`
- `cargo horizon-mod check` and `cargo horizon-mod check target/horizon-mod/mekanism.hmod`
- CI (`.github/workflows/check.yml`) runs all of these. It also re-runs the converter against the pinned Mekanism commit and fails if the committed files differ.
