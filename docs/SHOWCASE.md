# The showcase world

A creative world where Mekanism: Horizon Edition is set up and running: eight halls around a
plaza, every exhibit with its sign, every machine powered by a creative energy cube and fed by
creative bins and tanks. It is for screenshots, videos and anyone who wants to walk through the
mod before playing it.

Download: the `showcase-world-v1` release
(<https://github.com/thomasxd24/horizon-mekanism/releases/tag/showcase-world-v1>),
`mekanism-showcase-world.zip`.

## Install

1. Install the mod in a Horizon instance (README, "Install"); the world was built with the mod
   at the release's commit and Horizon `c666da0` (Minecraft 26.3).
2. Unzip `mekanism-showcase-world.zip` into the instance's `saves` folder, so that
   `saves/Mekanism Showcase/level.dat` exists. On Windows that is
   `%APPDATA%\horizon\instances\<instance>\saves`.
3. Start Horizon and open **Mekanism Showcase**.

You start on the plaza, in creative with cheats on. Daylight and weather are fixed (noon, clear),
mobs don't spawn and you keep your inventory. Two chests at spawn hold a starter kit: charged
gear (Meka-Tool, atomic disassembler, free runners, portable teleporter...) and machine blocks.

## Map

The halls are 56 × 56 on a 3 × 3 grid of 64-block cells, joined by plastic roads; signposts on
the plaza point to each one. Coordinates are each hall's centre.

| | West | Middle | East |
| --- | --- | --- | --- |
| **North** | 7 Gear (-64, -64) | 1 Ore processing (0, -64) | 2 Energy (64, -64) |
| **Middle** | 8 Additions & decoration (-64, 0) | Plaza, spawn (0, 0) | 3 Chemicals (64, 0) |
| **South** | 6 Logistics (-64, 64) | 5 Multiblocks (0, 64) | 4 Fluids (64, 64) |

1. **Ore processing.** The nine basic machines in a row, each fed from a creative bin by a
   transporter and ejecting into a chest (the chemical ones with a creative tank behind them).
   Four ore chains from raw iron to ingots: 2× (basic enriching and smelting factories), 3×
   (advanced purifying, crushing, enriching, smelting), 4× (elite injecting first) and 5×
   (dissolution chamber, washer, crystallizer, then the ultimate factories).
2. **Energy.** A wind generator on a 108-block tower, solar and advanced solar generators, heat,
   bio and gas-burning generators each burning into a resistive heater, an induction matrix with
   every cell and provider tier, the four universal cable tiers carrying power, the energy cube
   tiers, a laser into a laser amplifier and a chargepad.
3. **Chemicals.** All fourteen chemical machines in working chains: sulfur to sulfuric acid to
   hydrofluoric acid to uranium hexafluoride to fissile fuel; water through the electrolytic
   separator into the pressurized reaction chamber (ethene and substrate); dyes through the
   pigment extractors and mixer into the painting machine; the antiprotonic nucleosynthesizer;
   nuclear waste through every tube and tank tier into the solar neutron activator; slurry
   through the washer and crystallizer; the rotary condensentrator both ways.
4. **Fluids.** Two thermal evaporation plants (water to brine, brine to lithium) with advanced
   solar generators and heaters, two dynamic tanks, an electric pump over a pool, a fluidic
   plenisher filling a glass-roofed lava pit, a loop of the four pipe tiers between the fluid
   tank tiers, and the nutritional liquifier.
5. **Multiblocks.** A fission reactor burning at 0.1 mB/t with water in and steam and waste out,
   an industrial turbine on creative steam, a thermoelectric boiler heated by resistive heaters,
   the supercritical phase shifter making antimatter from polonium, and a fusion reactor saved
   already burning deuterium and tritium.
6. **Logistics.** One line per transporter kind (basic to ultimate, restrictive, diversion,
   some painted), a logistical sorter splitting by mod, a digital miner mining an ore pit, a QIO
   network (drive array, dashboard, importer, exporter), a teleporter pair and a quantum
   entangloporter pair.
7. **Gear.** Armour stands in the MekaSuit, jetpacks, free runners, hazmat and scuba gear and
   every material's armour; item frames with every tool, paxel, shield, gadget, upgrade and
   module; a modification station holding a Meka-Tool with its modules.
8. **Additions and decoration.** Every plastic block form in all 18 colours, glow panels,
   balloons, baby mob spawn eggs, obsidian TNT behind glass (unlit), a plastic rainbow.

## Regenerate

Everything is generated: change a hall, then build the world again.

| File | What |
| --- | --- |
| `tools/showcase/showcase.py` | Writes one structure template per hall (`--check` only checks them), the server commands and the superflat settings |
| `tools/showcase/halls/<hall>.py` | One hall each: `build(h)` places blocks in hall-local coordinates |
| `tools/showcase/build_world.ps1` | On Windows: builds the mod's native code, starts a dedicated superflat server, places the halls with `/place template`, lets the world run a few minutes, saves and zips it |
| `tools/showcase/run_vm.py` | From JARVIS's `run_script`: runs all of that on VM Windows and fetches the zip, then `patch_world.py` (names, creative, cheats) |
| `tools/showcase/inspect.ps1`, `shots.py` | Opens the built world offscreen with horizon-ctl, reports which machines are active per hall and takes the screenshots `shots.py` lists |

```sh
python3 tools/showcase/showcase.py --check          # every hall builds
```

```python
# in JARVIS's run_script; --install <instance> also puts the world in that instance's saves
import runpy, sys
repo = "/home/node/workspace/.worktrees/horizon-mekanism/<worktree>"
sys.argv = ["run_vm.py", "--repo", repo, "--install", "mekanism-showcase"]
runpy.run_path(repo + "/tools/showcase/run_vm.py", init_globals={"jarvis": jarvis}, run_name="__main__")
```

Blocks get their block entity data straight from the template, as the game tests do
(`tools/gen_test_structures.py`): side configuration, ejecting, tank and bin contents and
multiblock state. Things learned on the way:

- Every Mekanism block needs a block entity in the template, even plain casing: without one it
  has no capabilities (a boiler took no heat from a heater beside it). `Hall.set` adds one.
- The fission, turbine and fusion blocks are `mekanismgenerators:` blocks with `mekanism:`
  block entity types; a template naming the block's own id gets no block entity.
- A mod block entity's `Items` must be in slot order, or the block entity never ticks with
  them (a creative bin with slot 2 listed before slot 1 never gave anything).
- A template doesn't run `on_place`, so the halls place bounding blocks themselves.
- The dedicated server writes the world with the server's level name; `patch_world.py` renames
  it, turns on creative and cheats and rewrites the zip with forward slashes.

## Known gaps

- Horizon doesn't draw Mekanism's own armour models yet: the MekaSuit, jetpacks, free runners
  and scuba gear show as items on the stands, not worn (hazmat and material armour do show).
- The modification station holds a finished Meka-Tool instead of installing modules: installing
  from template data had Horizon reject the station's write-back (`InvalidStack`).
- Balloons are in item frames: tied balloon entities can't be placed from a template yet.
- Output chests fill after an hour or more of play; empty them to keep things moving.
