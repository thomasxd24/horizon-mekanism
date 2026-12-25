# The showcase world

A creative world where Mekanism: Horizon Edition is set up and running: eight hall buildings
around a plaza, a numbered tour through them, every exhibit with its sign, every machine powered
by a creative energy cube and fed by creative bins and tanks, every line ending in a sink so the
world keeps running for hours. It is for screenshots, videos and anyone who wants to walk through the
mod before playing it.

Download: the `showcase-world-v3` release
(<https://github.com/thomasxd24/horizon-mekanism/releases/tag/showcase-world-v3>),
`mekanism-showcase-world.zip` (under 1 MB). The older ones, `showcase-world-v1` and `-v2`, stay up.

## Install

1. Install the mod, version 0.6.0 or newer, in a Horizon instance (README, "Install"); the world
   was built with 0.6.0 and Horizon `4d72ee1` (Minecraft 26.4.1).
2. Unzip `mekanism-showcase-world.zip` into the instance's `saves` folder, so that
   `saves/Mekanism Showcase/level.dat` exists. On Windows that is
   `%APPDATA%\horizon\instances\<instance>\saves`.
3. Start Horizon and open **Mekanism Showcase**.

You start on the plaza facing the welcome board (the mod's version, its registry name and how to
report a bug), in creative with cheats on. Daylight and weather are fixed (noon, clear), mobs
don't spawn and you keep your inventory. Two chests by the spawn hold a starter kit: charged
gear (Meka-Tool, atomic disassembler, free runners, portable teleporter, MekaSuit...) and
creative cubes, bins, tanks and machine blocks. Behind the board a 40-block viewpoint tower
(ladder on its south face, or fly) looks over every hall.

## Map

The halls are 56 × 56 buildings on a 3 × 3 grid of 60-block cells, joined by paths of plain
plastic (a plastic road would shoot whoever walks on it away):
steel casing and structural glass walls, a glass roof with glow panels, a door in the middle of
each wall under the hall's name in big glowing plastic letters. The tour follows the yellow line
from the plaza north into Hall 1, then clockwise; each hall has numbered stops (`Stop 3.2`) and
a "Tour: next" sign by the door it leaves by. Coordinates are each hall's centre.

| | West | Middle | East |
| --- | --- | --- | --- |
| **North** | 8 Additions & decoration (-60, -60) | 1 Ore processing (0, -60) | 2 Energy (60, -60) |
| **Middle** | 7 Gear (-60, 0) | Plaza, spawn (0, 0) | 3 Chemicals (60, 0) |
| **South** | 6 Logistics (-60, 60) | 5 Multiblocks (0, 60) | 4 Fluids (60, 60) |

East of Hall 2 and Hall 4 runs the **road ride**: two lanes of plastic road, 162 blocks one way
south and the other back north, between glass walls. A road pushes you along at about 47 blocks a
second while you walk; plain plastic at the end stops you, and a hay wall whoever jumps.

1. **Ore processing.** The nine basic machines in a row, each fed from a creative bin by a
   transporter and ejecting into a creative bin of its output (the chemical ones with a creative
   tank behind them). Four ore chains from raw iron to ingots: 2× (basic enriching and smelting
   factories), 3× (advanced purifying, crushing, enriching, smelting), 4× (elite injecting
   first) and 5× (dissolution chamber, washer, crystallizer, then the ultimate factories).
2. **Energy.** A wind generator on a 108-block tower through the roof, solar and advanced solar
   generators under a skylight, heat, bio and gas-burning generators, each generator's cube
   burnt by a resistive heater; an induction matrix with every cell and provider tier, the four
   universal cable tiers carrying power, the energy cube tiers, a laser into a laser amplifier,
   a chargepad, three Robits on chargepads of their own (right-click one for its menus; one has
   smelted a stack of iron), and the four thermodynamic conductor tiers glowing with a heater's
   heat.
3. **Chemicals.** All fourteen chemical machines in working chains: sulfur to sulfuric acid to
   hydrofluoric acid to uranium hexafluoride to fissile fuel; water through the electrolytic
   separator into the pressurized reaction chamber (ethene and substrate); dyes through the
   pigment extractors and mixer into the painting machine; the antiprotonic nucleosynthesizer;
   nuclear waste through every tube and tank tier into the solar neutron activator; slurry
   through the washer and crystallizer; two rotary condensentrators, oxygen to liquid oxygen
   and back. Chemical lines end in tanks set to dump their excess.
4. **Fluids.** Two thermal evaporation plants (water to brine, brine to lithium) under a
   skylight, two dynamic tanks, an electric pump over a pool filling the big one, a closed lava
   loop (a pump takes lava out of a trough, a fluidic plenisher puts it back), a loop of the four
   pipe tiers between the fluid tank tiers, the tank tiers (the lava ones glow), a dark booth lit
   only by a lava tank, and the nutritional liquifier pouring paste through a plenisher into a
   pit under the floor.
5. **Multiblocks.** A fission reactor burning at 0.1 mB/t with water in and steam and waste out,
   an industrial turbine on creative steam, a thermoelectric boiler heated by resistive heaters,
   the supercritical phase shifter making antimatter from polonium, a fusion reactor saved
   already burning deuterium and tritium, and an empty pad with the `/mek build` commands on
   signs.
6. **Logistics.** One line per transporter kind (basic to ultimate, restrictive, diversion,
   some painted), a logistical sorter splitting by mod, a digital miner with two filters
   (`#minecraft:ores` and coal ore, each putting stone back from its stone generator upgrade) mining the
   ores out of a pit that fills up again when it is done, a QIO network (three drive arrays, a
   dashboard with its three crafting windows laid out, importer, exporter, a redstone adapter
   with a lamp), a teleporter pair you walk through (lime portals), a quantum entangloporter
   pair, an oredictionificator turning deepslate ore into plain ore and a formulaic
   assemblicator crafting planks on automatic.
7. **Gear.** Armour stands in the MekaSuit, jetpacks, free runners, hazmat, scuba gear and every
   material's armour; a full MekaSuit with its modules and a Meka-Tool on a lit pedestal; item
   frames with every tool, paxel, shield, gadget, upgrade and module; mannequins, a zombie and a
   skeleton wearing the MekaSuit, jetpacks, scuba gear and free runners; a modification station
   held half way through installing a teleportation unit (flip the lever beside it to finish),
   and a sign for the Module Tweaker (`\` key).
8. **Additions and decoration.** Every plastic block form in all 18 colours, glow panels,
   balloons in item frames, ten tied to plastic fences, eight free ones in a glass room to push
   about and one holding an armour stand in the air, baby mob spawn eggs, the seven baby mobs in
   glass pens, obsidian TNT behind glass (unlit), a plastic rainbow.

## Regenerate

Everything is generated: change a hall, then build the world again.

| File | What |
| --- | --- |
| `tools/showcase/showcase.py` | Writes one structure template per hall (`--check` only checks them), the server commands and the superflat settings; `standard_floor` builds each hall's building, tour line and exit sign |
| `tools/showcase/halls/<hall>.py` | One hall each: `build(h)` places blocks in hall-local coordinates |
| `tools/showcase/build_world.ps1` | On Windows: builds the mod's native code, starts a dedicated superflat server, places the halls with `/place template`, lets the world run a few minutes, saves and zips it |
| `tools/showcase/run_vm.py` | From JARVIS's `run_script`: runs all of that on VM Windows and fetches the zip, then `patch_world.py` (name, creative, cheats, the spawn's view, the teleporters' portal colour) |
| `tools/showcase/scan_world.py` | Lists what is stalled in the saved world: machines without energy, full chests, transporters with nowhere to send to |
| `tools/showcase/inspect.ps1`, `shots.py` | Opens the built world offscreen with horizon-ctl, reports which machines are active per hall and takes the screenshots `shots.py` lists |

```sh
python3 tools/showcase/showcase.py --check          # every hall builds
SHOWCASE_LINT=1 python3 tools/showcase/showcase.py --check   # list long sign lines and blocks
                                                             # that overwrite a sign or machine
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
- Walls and roofs are placed with `Hall.deco`, without block entities: thousands of casing and
  glass block entities would tick for nothing.
- What a template can't hold goes through `Hall.command`, or `Hall.summon` for an entity: the
  balloons and Robits are summoned after the halls are placed, since their tie or home is a world
  position. Horizon refuses a summoned mod entity without a `UUID`, so each gets a fixed one.
  A Robit without a `home` in its attachment is gone at once.
- Peaceful refuses and removes monsters, `PersistenceRequired` or not. The server starts peaceful
  and the commands switch the world to easy just before the baby mobs are summoned; the
  `spawn_mobs` and `spawn_monsters` rules stay off. Switching the world to peaceful deletes the
  baby mobs. Their pens have an opaque roof, since the undead burn under the hall's glass one.
- A teleporter portal's colour is its frequency's, kept in the mod's world data (no command sets
  it): `patch_world.py` writes it into `dimensions/minecraft/overworld/data/horizon/attachments.dat`.
- Pumps, plenishers, seismic vibrators and lasers take energy at their back only: put the cube there.
- A line that ends in a chest or a plain tank stops within the hour. Lines end in a creative bin
  of their output (it takes all of it), a chemical tank dumping its excess, a resistive heater
  burning energy, or a closed loop.

## Known gaps

- Worn MekaSuits on armour stands have no enchantment glint, and the stand's wood shows where the
  suit leaves it bare (#19). On players, mannequins and mobs they show in full.
- The digital miner mines every ore in its pit in about 20 minutes. Command blocks under the pit
  then put the ores back, empty its chest and start it again (`tools/showcase/halls/logistics.py`).
  They need the world's `generated/showcase/structures/miner_pit.nbt` and the
  `command_blocks_work` rule on. A
  miner you stop or reset stays stopped; one started with filters that match nothing in the pit
  makes them refill it after every search.
- The nutritional paste pit fills after about five hours of play.
- `/mek build` needs a player, so the build pad is left empty with the commands on signs.
