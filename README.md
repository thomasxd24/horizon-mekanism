<div align="center">

<img src="icon.png" alt="Mekanism: Horizon Edition icon" width="96" height="96">

# Mekanism: Horizon Edition

**All four Mekanism modules, rewritten in Rust as a native mod for [Horizon](https://github.com/horizon-rust/horizon), the Rust rewrite of Minecraft: Java Edition (26.4.1).**

[![CI](https://github.com/thomasxd24/horizon-mekanism/actions/workflows/check.yml/badge.svg?branch=main)](https://github.com/thomasxd24/horizon-mekanism/actions/workflows/check.yml)
[![Release](https://img.shields.io/github/v/release/thomasxd24/horizon-mekanism?filter=v*&label=release)](https://github.com/thomasxd24/horizon-mekanism/releases/tag/v0.7.0)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](LICENSE)
[![Horizon Nightly 2026-12-27 32847fd](https://img.shields.io/badge/Horizon-Nightly%202026--12--27%2032847fd-8a2be2)](https://github.com/horizon-rust/horizon/commit/32847fd831fbc510add5a2596e3350a8df2d0790)
[![Horizon registry: listed](https://img.shields.io/badge/registry-listed-brightgreen)](https://playhorizon.dev/mods/mekanism_horizon)

<img src="docs/images/hero-plaza.webp" alt="The showcase world's plaza, with the halls of running Mekanism machines around it" width="100%">

</div>

Mekanism: Horizon Edition (`mekanism_horizon`) ports [Mekanism](https://github.com/mekanism/Mekanism)
10.8 (its Minecraft 26.4 branch) to Horizon. Java mods can't run on Horizon, so this is a rewrite:
Mekanism's logic in Rust on `horizon-mod-api`, with Mekanism's own textures, models, sounds,
translations, recipes and loot tables converted from its source. One `.hmod` holds Mekanism,
Generators, Additions and Tools under their original namespaces (`mekanism`, `mekanismgenerators`,
`mekanismadditions`, `mekanismtools`), so ids match the Java mod.

> [!NOTE]
> **It's in testing.** Most of it is written and unit-tested, and a part of it has been played in a world.
> Expect bugs, and please [report them](#testing-and-bug-reports). This is an unofficial port, not
> affiliated with the Mekanism team: report problems here, not to them.

## Screenshots

From the [showcase world](docs/SHOWCASE.md) (v3), a creative world with eight hall buildings of running machines.

<table>
  <tr>
    <td width="50%"><img src="docs/images/ore-machines.webp" alt="The nine basic machines in a row"><br><sub><b>Ore processing:</b> the nine basic machines, each fed by a transporter from a bin.</sub></td>
    <td width="50%"><img src="docs/images/ore-chains.webp" alt="An ore processing chain"><br><sub><b>Ore chains</b> from raw iron to ingots, ×2 up to ×5.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/energy-generators.webp" alt="Generators burning into resistive heaters, a wind generator tower behind"><br><sub><b>Generators:</b> heat, bio and gas-burning generators, a wind generator on its tower.</sub></td>
    <td><img src="docs/images/energy-matrix.webp" alt="An induction matrix"><br><sub><b>Induction matrix</b> with every cell and provider tier.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/chem-acid-line.webp" alt="A chain of chemical machines"><br><sub><b>Chemicals:</b> sulfur to sulfuric acid, hydrofluoric acid, uranium hexafluoride and fissile fuel.</sub></td>
    <td><img src="docs/images/fluids-evaporation.webp" alt="Two thermal evaporation plants"><br><sub><b>Thermal evaporation:</b> water to brine, brine to lithium.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/multi-fission.webp" alt="A fission reactor"><br><sub><b>Fission reactor</b> burning fissile fuel, water in, steam and waste out.</sub></td>
    <td><img src="docs/images/multi-fusion.webp" alt="A fusion reactor"><br><sub><b>Fusion reactor</b> burning deuterium and tritium.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/multi-turbine-boiler.webp" alt="An industrial turbine and a thermoelectric boiler"><br><sub><b>Industrial turbine</b> and <b>thermoelectric boiler</b>.</sub></td>
    <td><img src="docs/images/multi-sps.webp" alt="A supercritical phase shifter"><br><sub><b>Supercritical phase shifter</b> making antimatter from polonium.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/logi-transporters.webp" alt="Lines of logistical transporters into creative bins"><br><sub><b>Logistical transporters,</b> one line per kind, some painted.</sub></td>
    <td><img src="docs/images/logi-qio-teleporters.webp" alt="A teleporter pair and a QIO network"><br><sub><b>Teleporters, QIO</b> and the quantum entangloporter.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/gear-armour.webp" alt="Armour stands in Mekanism's material armour"><br><sub><b>Tools module</b> armour on stands.</sub></td>
    <td><img src="docs/images/gear-frames.webp" alt="Item frames with tools, paxels, gadgets and upgrades"><br><sub>Every tool, paxel, shield, gadget, upgrade and module.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/gear-wearers.webp" alt="A zombie, a skeleton and mannequins wearing the MekaSuit, jetpacks and scuba gear"><br><sub><b>Worn gear</b> on mannequins and mobs: MekaSuit, jetpacks, scuba gear, free runners.</sub></td>
    <td><img src="docs/images/energy-robits.webp" alt="Three Robits on their chargepads"><br><sub><b>Robits</b> on their chargepads, three of the skins.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/fluids-paste-pit.webp" alt="A plenisher pouring pink paste into a glass-roofed pit"><br><sub><b>Nutritional liquifier</b> and fluidic plenisher filling a pit with paste.</sub></td>
    <td><img src="docs/images/road-ride.webp" alt="Two lanes of coloured plastic road between glass walls"><br><sub><b>Road ride:</b> 162 blocks of plastic road each way.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/gui-enrichment-upgrades.webp" alt="The enrichment chamber's upgrade window"><br><sub>Machine screens with Mekanism's sprites: the <b>upgrade window</b>.</sub></td>
    <td><img src="docs/images/gui-oxidizer-gauge.webp" alt="The chemical oxidizer's screen with a gauge tooltip"><br><sub><b>Chemical oxidizer</b> screen, gauge tooltip and side tabs.</sub></td>
  </tr>
  <tr>
    <td colspan="2" align="center"><img src="docs/images/deco-plastics.webp" alt="Plastic blocks in many colours" width="50%"><br><sub><b>Additions:</b> plastic blocks in all 18 colours.</sub></td>
  </tr>
</table>

## Features

**Mekanism**
- The nine basic machines and all 36 factories (basic to ultimate), with speed, energy and chemical
  upgrades, side configuration, auto-eject and redstone control.
- Ore processing from ×2 to ×5, and all fourteen chemical machines (oxidizer, dissolution chamber,
  washer, crystallizer, infuser, electrolytic separator, rotary condensentrator, isotopic centrifuge,
  solar neutron activator, reaction chamber, pigment machines, painting machine, nucleosynthesizer).
- Universal cables, mechanical pipes and pressurized tubes (four tiers, shared networks), logistical
  transporters (routing, paint, restrictive and diversion), thermodynamic conductors and heaters.
- Energy cubes, fluid and chemical tanks, bins, the radioactive waste barrel; blocks keep their
  contents when broken; tier installers.
- Multiblocks: dynamic tank, induction matrix, thermal evaporation plant, thermoelectric boiler,
  supercritical phase shifter.
- Digital miner, logistical sorter, QIO (drives, dashboard, importer, exporter, portable dashboard),
  teleporter and portable teleporter, quantum entangloporter, security desk, personal chest and barrel.
- Gear: MekaSuit and its modules, Meka-Tool, jetpacks, free runners, scuba and hazmat gear,
  atomic disassembler, configurator, configuration card, gauge dropper, electric bow, flamethrower.
- The Robit, with its chargepad, menus and skins.
- Radiation, ores (tin, osmium, uranium, fluorite, lead, salt) with optional retrogen, advancements,
  `/mek` commands, machine sounds and particles.

**Generators**
- Solar, advanced solar, wind, heat, bio and gas-burning generators.
- Industrial turbine, fission reactor (with meltdowns) and fusion reactor, with their screens and logic adapters.

**Additions**
- Plastic blocks, slabs, stairs, fences and roads in 18 colours, glow panels, balloons, obsidian TNT,
  the walkie-talkie (no voice chat) and the seven baby mobs.

**Tools**
- Tools, paxels, spears, armour, shields, horse and nautilus armour in Mekanism's six materials
  (osmium, bronze, steel, lapis lazuli, refined obsidian, refined glowstone), and mobs spawning with them.

What each of these does, and how it differs from Mekanism: [PORT_STATUS.md](PORT_STATUS.md),
[docs/PARITY.md](docs/PARITY.md) and [PORT.md](PORT.md).

## Status

**Progress is tracked in GitHub issues:** the pinned [Port status issue (#57)](https://github.com/thomasxd24/horizon-mekanism/issues/57)
links one issue per parity section, every Horizon API gap and the open work.

**Parity with Mekanism** ([docs/PARITY.md](docs/PARITY.md)): an audit of every block, item, screen,
recipe type, multiblock, module, config option, advancement, command and client feature, read from
Mekanism's Java source and this port's code. Recounted with `tools/parity_counts.py`:

| ✅ same | 🟡 differs | ⛔ missing | 🚫 blocked by Horizon | Rows |
| :---: | :---: | :---: | :---: | :---: |
| 412 | 1 | 1 | 13 | 427 |

"Same" means the code matches Mekanism's, not that it has been played: many rows still wait for a
play-test (PORT_STATUS.md says which).

**In-game tests** ([docs/E2E.md](docs/E2E.md)): beside CI's unit and fake-host tests, the mod is built by
the launcher on Windows, loaded on a dedicated Horizon server, and runs 89 game tests (the nine machines, factories,
upgrades, generators, energy cubes, cables, pipes, tubes, transporters, tanks, resistive heaters,
redstone control and the dynamic tank, induction matrix and fission reactor forming, an induction matrix past 2³² J, crafting, the modification station, bins, QIO
import and export, lasers, balloons, the flamethrower's flame, the baby mobs and the Robit). A tour then opens every block's
screen in a real client and pictures it (`tools/e2e/screens.ps1`).
The last run (ff0a017, 2026-12-25) passed 89/89.

**Blocked by Horizon** ([docs/API_GAPS.md](docs/API_GAPS.md)): what Horizon's mod API still lacks.
Eight earlier gaps were fixed in Nightly 2026-12-23 (4d72ee1); 0.4.0 uses seven of those fixes (64-bit
energy, pick-block components, cuboid multiblocks, wide menu data, comparator data after a reload,
lightning on one entity, entity type tags). The baby mobs use the eighth since 0.5.0.

| Gap | Effect here | Upstream |
| --- | --- | --- |
| MekaSuit boots on powder snow | You sink in | [#19001](https://github.com/horizon-rust/horizon/issues/19001) · [#18](https://github.com/thomasxd24/horizon-mekanism/issues/18) |
| Mod layers on armour stands | Mekanism's gear is drawn on them by the port, without glint and with the stand's wood showing | [#28555](https://github.com/horizon-rust/horizon/issues/28555) · [#19](https://github.com/thomasxd24/horizon-mekanism/issues/19) |
| Text and list settings | Two lists are set in files, not on the settings page | merged ([#28390](https://github.com/horizon-rust/horizon/pull/28390)), in the Nightly 0.7.0 uses, not adopted yet · [#63](https://github.com/thomasxd24/horizon-mekanism/issues/63) |
| Hiding the block an enderman carries | A baby enderman's carried block is half of Mekanism's size | [draft](docs/issues/enderman-carried-block.md) · [#67](https://github.com/thomasxd24/horizon-mekanism/issues/67) |
| A viewer's dragged ingredient | It can't be dropped on Mekanism's ghost slots; the held item can | needs the JEI port · [#58](https://github.com/thomasxd24/horizon-mekanism/issues/58) |
| Microphone capture | The walkie-talkie carries no voice | [draft](docs/issues/microphone-capture.md) · [#68](https://github.com/thomasxd24/horizon-mekanism/issues/68) |

## Install

Version 0.7.0 targets Horizon **Nightly 2026-12-27 (32847fd, Minecraft 26.4.1)** and exposes a
[versioned chemical capability](docs/CHEMICAL_API_V1.md) to Wasm add-ons. Version 0.6.1 targets
Nightly 2026-12-23 (4d72ee1); 0.2.1 is the last one for Nightly 2026-12-20 (Minecraft 26.3).

**From the Horizon registry** (reviewed releases, [listing](https://playhorizon.dev/mods/mekanism_horizon)):
in Horizon Launcher, open **Mods**, pick **Horizon** (beside Modrinth), search for
**Mekanism: Horizon Edition** and install it into a Horizon instance. It is a native mod, so the
launcher asks you to allow native code, then compiles it for your instance before the next play.
Native code is not sandboxed: it runs with your rights.

**From GitHub** (every green commit on `main`, newer than the registry's version):

```sh
horizon-launcher mods add-github https://github.com/thomasxd24/horizon-mekanism --trust-native-code
horizon-launcher mods update-github mekanism_horizon   # later, for each new version
```

Use the repository link as above, not a `commit/` or `tree/` link: the repository link follows the
latest release, a single `.hmod` that CI publishes for every green commit on `main`. A commit link
makes the launcher download and unpack the whole repository instead, which is slower and stays on
that commit.

> [!IMPORTANT]
> **Installed it before December 2026 under the id `mekanism`?** The mod's id is now `mekanism_horizon`.
> Remove the old `mekanism` mod from the instance, then run the `add-github` line again (or install it
> from the registry). Worlds keep working: block and item ids didn't change. A copy installed before
> releases existed follows commits: run the `add-github` line once to switch too.

Don't turn it on together with the registry's other Mekanism entries (`mekanism`,
`mekanismgenerators`, `mekanismtools`...): that is a different port, and both use Mekanism's
namespaces, so the game refuses to load the two at once.

**Showcase world:** to walk through the mod before playing it, download `mekanism-showcase-world.zip`
from the [showcase-world-v3 release](https://github.com/thomasxd24/horizon-mekanism/releases/tag/showcase-world-v3)
and follow [docs/SHOWCASE.md](docs/SHOWCASE.md).

## Testing and bug reports

Please play it and [open a bug report](https://github.com/thomasxd24/horizon-mekanism/issues/new?template=bug_report.yml).
The form asks what happened, how to make it happen, the mod version, your Horizon build and system,
where it happened, and the log or crash report. Check [docs/PARITY.md](docs/PARITY.md) and
[docs/API_GAPS.md](docs/API_GAPS.md) first: a known difference or a Horizon gap is already listed there.

## Contributing

Build, test and regenerate the content as described in [docs/BUILDING.md](docs/BUILDING.md). In short:

```sh
cargo horizon-mod build && cargo horizon-mod check
cargo test && python3 tools/host_tests.py
cargo clippy --all-targets -- -D warnings
python3 tools/check_refs.py
python3 tools/check_textures.py
```

- `assets/` and `data/` are generated by `tools/convert.py` from Mekanism's source: change the
  converter or `tools/overrides/`, never the files, and commit the regenerated `docs/CONVERTER_REPORT.md`
  (CI fails if the converter's output differs from what's committed).
- Port behaviour from Mekanism's Java source and note how it differs in PORT.md and docs/PARITY.md.
- What's left is in the "Next" list of [docs/PARITY.md](docs/PARITY.md); in-game checks are in
  [docs/E2E.md](docs/E2E.md); the older list of differences is [docs/DIFFERENCES.md](docs/DIFFERENCES.md).

## Credits and licence

**Based on Mekanism by Aidan C. Brady and contributors (MIT).** Mekanism's textures and models
are by **CyanideX, Ridanisaurus, Cheapshot and Archadia**. Mekanism's licence is kept in
[LICENSE-MEKANISM](LICENSE-MEKANISM); this port is MIT as well ([LICENSE](LICENSE)), see also [NOTICE](NOTICE).

This is an unofficial port, not affiliated with or endorsed by the Mekanism team. Please report
problems here, not to them. Horizon is by the [horizon-rust](https://github.com/horizon-rust) project.
