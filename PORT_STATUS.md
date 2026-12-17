# Port status

Mekanism 10.8.0 (branch 26.3, commit in `tools/MEKANISM_COMMIT`) on Horizon SDK 7ec3f5b. ✅ works · 🟡 partial · ⛔ stubbed or missing.

Nothing has been played in the game yet. "Works" means the code is written, unit-tested, and passes `cargo horizon-mod check` and Horizon's own content loader (`horizon-mod-package`'s `Content::read`). It has not been tried in a world.

## Content (data, from `tools/convert.py`)

| Area | Status | Notes |
| --- | --- | --- |
| Blocks (477: 182 core, 24 generators, 271 additions) | ✅ | Declarations from vanilla templates, with Mekanism's strengths, light, state properties and outline shapes computed from the models. |
| Items (265) and buckets of 22 fluids | ✅ | Tools and armour get vanilla templates with Mekanism's durability. Paxels copy the pickaxe; they don't mine as an axe or shovel yet. |
| Recipes (3,221) | ✅ | Crafting, smelting and all machine recipe types load. `mek_data` and `paxel` recipes become plain shaped recipes (no data copying from ingredients). 3 special recipes left out. |
| Tags, loot tables, damage types, trim materials | ✅ | `mekanism:block_data` copying in loot is a registered component, but no code fills it yet. |
| Models, textures, blockstates, lang, sounds, particles, atlases | ✅ | 70 Java-drawn blockstate variants and 27 item models fall back to their base model (energy cube sides, tanks' fluid, QIO, shields). |
| Transmitter models | 🟡 | Generated multipart core plus arms per side (Mekanism uses an OBJ model with Java-picked parts). Mekanism's tier colours and transporter glass are approximate. |
| Ores and worldgen | ✅ | Tin, osmium, uranium, fluorite and lead veins and salt disks, with Mekanism's default config values resolved to vanilla placements. Retrogen left out. |
| Advancements | 🟡 | 17 on Mekanism's own triggers left out ([API gap 5](docs/API_GAPS.md)). |
| Creative tabs | ✅ | One per module. |

## Native code (`src/`)

| System | Status | Notes |
| --- | --- | --- |
| Energy in joules, upgrade math (`energy.rs`) | ✅ | Speed, energy and chemical upgrades follow Mekanism's formulas; unit-tested. Buffers are clamped to `i32` ([gap 1](docs/API_GAPS.md)). |
| Chemicals (`chemical.rs`) | 🟡 | Ids, tags, tints and tanks inside machines. No chemical capability, pipes or chemical items yet. |
| Recipes (`recipe.rs`) | ✅ | Enriching, crushing, smelting, compressing, purifying, injecting, infusing, combining, sawing, chemical conversion and oxidizing parsed. A test parses every converted file. |
| Block facing on placement | ✅ | 90 four-way and 28 six-way blocks face the placer. |
| Basic machines (9) | ✅ | Enrichment chamber, crusher, energized smelter, metallurgic infuser, osmium compressor, combiner, purification chamber, chemical injection chamber, precision sawmill. Each has energy, processing, chemical tank filled from items, upgrade slots, the `active` state, hopper I/O, a menu, and a screen with progress, energy and chemical bars. |
| Side configuration | ⛔ | Every face reaches every slot ([gap 3](docs/API_GAPS.md)). |
| Energy items in machines' energy slot | ⛔ | The slot exists; charging from items isn't written. |
| GUI look | 🟡 | Plain bars over Horizon's default panel; Mekanism's GUI textures aren't drawn. |
| Universal cables | ✅ | Four tiers with Mekanism's rates. Energy passes cable to cable down the gradient and freely into machines (no network object). |
| Energy cubes | ✅ | Five tiers; output from the front face, input on all faces (Mekanism: all but the front). |
| Generators: solar, advanced solar, heat (passive lava and nether), wind | ✅ | Heat generator fuel burning isn't written. |
| Generators: gas-burning, bio | ⛔ | Need fuel tanks. |
| Mechanical pipes, pressurized tubes, logistical transporters, thermodynamic conductors | ⛔ | Blocks, models and connections only. |
| Ore processing ×3 to ×5 (dissolution, washing, crystallizing), chemical machines | ⛔ | Recipes load; machines not written. |
| Factories, bins, tanks, teleporter, digital miner, QIO, Robit | ⛔ | Blocks and items only. |
| Multiblocks (dynamic tank, induction matrix, boiler, evaporation, SPS, turbine, fission, fusion) | ⛔ | Blocks only ([gap 6](docs/API_GAPS.md)). |
| Tools module | 🟡 | All tools, armour and shields as vanilla-template items with Mekanism's durability. Paxel multi-tool mining, horse and nautilus armour textures and shield rendering are approximate. |
| Additions module | 🟡 | Plastic blocks, glow panels, fences, slabs, stairs, roads; balloons, obsidian TNT, baby mobs and spawn eggs are items/blocks only. |
| Radiation, MekaSuit, Meka-Tool, jetpack, gauges, configurator | ⛔ | Items only. |

## Checks

- `cargo test`: unit tests for energy and upgrade math, chemicals, recipe parsing (every converted recipe), processing ticks, slots, data packing, cable pushing, solar and wind output, and facing.
- `cargo clippy --all-targets -- -D warnings`
- `cargo horizon-mod check` and `cargo horizon-mod check target/horizon-mod/mekanism.hmod`
- CI (`.github/workflows/check.yml`) runs all of these. It also re-runs the converter against the pinned Mekanism commit and fails if the committed files differ.
