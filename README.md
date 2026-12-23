# Mekanism for Horizon

A native [Horizon](https://github.com/horizon-rust/horizon) mod that ports
[Mekanism](https://github.com/mekanism/Mekanism) (10.8, Minecraft 26.3) to Horizon, the Rust
rewrite of Minecraft: Java Edition 26.3.

**Based on Mekanism by Aidan C. Brady and contributors (MIT).** Mekanism's textures and models
are by **CyanideX, Ridanisaurus, Cheapshot and Archadia**. Mekanism's licence is kept in
[LICENSE-MEKANISM](LICENSE-MEKANISM); this port is MIT as well ([LICENSE](LICENSE)).

This is an unofficial port: please report problems here, not to the Mekanism team.

Java mods can't run on Horizon, so this is a rewrite: Mekanism's logic in Rust on
`horizon-mod-api`, with Mekanism's own assets and data reused as they are. One `.hmod` holds all
four Mekanism modules (core, Generators, Additions, Tools) under their original namespaces
(`mekanism`, `mekanismgenerators`, `mekanismadditions`, `mekanismtools`), so ids match the Java mod.

How far along it is: see [PORT.md](PORT.md) (every behaviour, its evidence and its proof) and
[PORT_STATUS.md](PORT_STATUS.md). What Horizon's mod API still lacks for
a full port: [docs/API_GAPS.md](docs/API_GAPS.md).

## Layout

| Path | What |
| --- | --- |
| `horizon-mod.toml` | The manifest (id `mekanism_horizon`, the Horizon registry's; owns Mekanism's four namespaces) |
| `src/` | The native code: energy, machines, recipes, side config, upgrades, transmitters, generators |
| `assets/`, `data/` | Generated from Mekanism by `tools/convert.py`: never edit by hand |
| `tools/convert.py` | The converter: Mekanism's resources and generated data to Horizon's content format |
| `tools/check_refs.py` | Self-check run in CI: every id a generated tag, model, blockstate or item definition names exists |
| `tools/vanilla_ids.json` | Vanilla 26.3's ids (blocks, items, entity types, tags, models, textures...) the two scripts check against |
| `tools/overrides/` | Hand-written content the converter merges in (block classes, stats) |
| `docs/API_GAPS.md`, `docs/issues/` | Missing mod API hooks, with ready-to-post issue drafts |
| `tools/showcase/`, `docs/SHOWCASE.md` | The showcase world: eight halls of running machines, its generator and how to install it |

## Build

You need Rust 1.95+ and the mod tool:

```sh
cargo install --locked --git https://github.com/horizon-rust/horizon cargo-horizon-mod
rustup target add wasm32-unknown-unknown   # cargo horizon-mod check also checks the wasm build
```

Then, from this folder:

```sh
cargo horizon-mod build      # target/horizon-mod/mekanism_horizon.hmod (+ a local native library)
cargo horizon-mod check      # the registry's checks on the project
cargo test                   # unit tests of the machine logic
python3 tools/host_tests.py  # the tests on the SDK's fake host (the launcher refuses SDK features in Cargo.toml)
cargo clippy --all-targets
```

### Regenerating the content

The content in `assets/` and `data/` is generated from a Mekanism checkout (branch `26.3`):

```sh
git clone --depth 1 -b 26.3 https://github.com/mekanism/Mekanism /tmp/mek
python3 tools/convert.py --mekanism /tmp/mek
python3 tools/check_refs.py   # fails if anything names an id neither the mod nor vanilla provides
```

The converter is deterministic: running it twice gives the same files.

`tools/vanilla_ids.json` comes from the 26.3 client jar: extract its `assets/` and `data/`, list its
png files in `textures.txt`, then run `python3 tools/check_refs.py --snapshot <that folder>`.

## Play

It is in testing: please play it and [report what breaks](https://github.com/thomasxd24/horizon-mekanism/issues/new/choose).

**From the Horizon registry** (reviewed releases): in Horizon Launcher, open **Mods**, pick **Horizon**
(beside Modrinth), search for **Mekanism: Horizon Edition** and install it into a Horizon instance. It
is a native mod, so the launcher asks you to allow native code, then compiles it for your instance
before the next play. Its registry id is `mekanism_horizon`.

Don't turn it on together with the registry's other Mekanism entries (`mekanism`,
`mekanismgenerators`, `mekanismtools`...): that is a different port, and both use Mekanism's
namespaces, so the game refuses to load the two at once.

**From GitHub** (every green commit on `main`, newer than the registry's version):

```sh
horizon-launcher mods add-github https://github.com/thomasxd24/horizon-mekanism --trust-native-code
horizon-launcher mods update-github mekanism_horizon   # later, for each new version
```

Use the repository link as above, not a `commit/` or `tree/` link: the repository link follows the
latest release, a single `.hmod` that CI publishes for every green commit on `main`. A commit link
makes the launcher unpack the whole repository archive instead, which often fails on Windows with
"Could not unpack the source" ([docs/issues/launcher-unpack-stream.md](docs/issues/launcher-unpack-stream.md)).
A mod installed before releases existed follows commits: run the `add-github` line once to switch.
A copy installed before the mod's id became `mekanism_horizon` (December 2026): remove the old
`mekanism` mod from the instance and run the `add-github` line again.

By hand:
This is a native mod: copy `target/horizon-mod/mekanism_horizon.hmod` into your game folder's
`horizon-native-mods/` folder (the folder that holds `options.txt`) and add `mod.mekanism_horizon:true` to
`horizon-mods.txt` beside it (or run `cargo horizon-mod run -- --resources <path>`). The launcher
compiles the native code for your instance before the next play. Native code is not sandboxed: it
runs with your rights.

## Differences from the original

Rows marked `played:` in [PORT.md](PORT.md) were tried in a creative world on Horizon 7ec3f5b; the
rest are written and unit-tested only. The row ids are those of PORT.md.

### Not there yet

- B50: QIO, the teleporter, digital miner, Robit, radiation, MekaSuit, Meka-Tool and jetpack.
- B68: lasers draw no beam, aren't stopped by MekaSuit armour, and take energy from every side; an
  amplifier's redstone control steps with a sneaking configurator click, where Mekanism has a screen.
- B49: the fusion reactor has no screen (a click says its state; a sneaking configurator click on the
  controller steps the injection rate), and its logic adapters give no
  redstone. A hohlraum fills when used on a block that gives D-T fuel.
- B67: the fission reactor has no screen: it burns at the default 0.1 mB/t, starts only from a
  logic adapter on activation with redstone, and never melts down or gives radiation.
- B66: the turbine has no screen (a click says its steam, energy and flow), and its rotors don't show
  their blades.
- B65: the boiler has no screen (a click says its temperature and tanks).
- B64: the SPS has no screen (a click says its tanks), doesn't hurt what is inside it, and keeps its
  tanks in one casing block.
- B63: the evaporation plant has no screen or item slots (a click says its temperature and tanks),
  and keeps its tanks in its lowest corner.
- B62: the induction matrix has no screen (a click says what it holds), no charge slots, and keeps
  its energy in its lowest corner rather than in its cells, so breaking that corner loses it.
- B61: the dynamic tank has no screen (a click says what it holds), no item slots, no fluid
  shown inside, and its contents sit in its lowest corner, so breaking that corner loses them.
- QIO, teleporter, digital miner, Robit, radiation,
  MekaSuit and Meka-Tool, and the jetpack.
  Their blocks and items exist; they do nothing yet.
- B14, B60: side configuration covers items and energy on the nine machines and the factories,
  chemicals on machines, factories and chemical tanks, and energy on chemical machines. Items and
  fluids on chemical machines and every face of a generator stay open, there's no side screen, and
  ejecting can't be turned off. The configurator's fluid and heat modes do nothing yet.
- B5: no ore retrogen in old chunks.

### Works differently

- B3: `mek_data` and paxel recipes are plain shaped recipes; they don't copy the ingredient's contents.
- B4: ores use Mekanism's default config, turned into vanilla placements; the config can't change them.
- B8, B53: energy buffers stop at 2,147,483,647 J, and screens show amounts up to 4,294,967,295.
- B15: cables pass energy neighbour to neighbour instead of through a network.
- B6: Mekanism's advancements load, but only `logged_in` and `use_tier_installer` fire yet; the
  others wait for their features (laser, radiation, Robit, SPS...).
- B20: the heat generator turns heat into energy one for one, not through its temperature.
- B48: the electric pump tries sources in a fixed order rather than shuffled, and takes energy on every face.
- B27: the oxidizer uses 200 J/t; Mekanism's wiki also says 50 J/t.
- B33: the rotary condensentrator's direction is set by redstone (powered: back to liquid), not a
  button.
- B36: the solar neutron activator only checks for sky and daytime.
- B37, B38: chemical machines' tanks hold 10,000 mB; the pigment machines and the nucleosynthesizer
  use estimated speeds and costs.
- B39: chemical machines push their outputs to every side.
- B40, B43: pressurized tube capacities and fluid tank sizes and rates are estimates.
- B46: factory auto-sort (the left sorting tab) has no recipe cache to ask first: a stack's recipe
  is the first its processes find, and it sorts every tick it is on.
- B47: a bin keeps its contents when a player breaks it or it is blown up, not when a command,
  a piston or another mod destroys it.
- B55: tier installers restart a factory's progress.
- B45: transporters work out each stack's path from where it is, without Mekanism's network-wide
  count of items already heading somewhere, so more can head for an almost full inventory and
  come back. Lost stacks wait in their transporter instead of wandering the line. No colours or
  round robin; the diversion transporter ignores redstone.
- B56: conductors tick one by one rather than as a network; the air's temperature comes from the
  biome alone, not the height.
- B57: the resistive heater always uses 100 FE/t (no screen to change it) and takes energy on
  every face.
- B58: the configurator's connection modes don't change how a transmitter looks; cables ignore
  them, and pipes and tubes only use pull and none.
- B51: paxels mine like a pickaxe only.
- B54: the mod ships the vanilla members of the conventional `c:` tags its recipes use, which
  NeoForge provides in the Java game.
- B52: screens draw plain bars on Horizon's default panel, not Mekanism's GUI textures.

### Written, not yet checked against the original

The other `coded` rows of PORT.md follow the original's source, wiki and data, but nobody has
compared them side by side with the Java game: B7 B9 B10 B11 B12 B13 B16 B17 B18 B19 B21 B22 B23 B24 B25 B26 B28 B29 B30 B31 B34 B35 B41 B42 B44.
