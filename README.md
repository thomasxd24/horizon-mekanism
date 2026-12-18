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

How far along it is: see [PORT_STATUS.md](PORT_STATUS.md). What Horizon's mod API still lacks for
a full port: [docs/API_GAPS.md](docs/API_GAPS.md).

## Layout

| Path | What |
| --- | --- |
| `horizon-mod.toml` | The manifest (id `mekanism`, owns the three other namespaces) |
| `src/` | The native code: energy, machines, recipes, side config, upgrades, transmitters, generators |
| `assets/`, `data/` | Generated from Mekanism by `tools/convert.py`: never edit by hand |
| `tools/convert.py` | The converter: Mekanism's resources and generated data to Horizon's content format |
| `tools/check_refs.py` | Self-check run in CI: every id a generated tag, model, blockstate or item definition names exists |
| `tools/vanilla_ids.json` | Vanilla 26.3's ids (blocks, items, entity types, tags, models, textures...) the two scripts check against |
| `tools/overrides/` | Hand-written content the converter merges in (block classes, stats) |
| `docs/API_GAPS.md`, `docs/issues/` | Missing mod API hooks, with ready-to-post issue drafts |

## Build

You need Rust 1.95+ and the mod tool:

```sh
cargo install --locked --git https://github.com/horizon-rust/horizon cargo-horizon-mod
rustup target add wasm32-unknown-unknown   # cargo horizon-mod check also checks the wasm build
```

Then, from this folder:

```sh
cargo horizon-mod build      # target/horizon-mod/mekanism.hmod (+ a local native library)
cargo horizon-mod check      # the registry's checks on the project
cargo test                   # unit tests of the machine logic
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

Copy `target/horizon-mod/mekanism.hmod` into your instance's `horizon-mods/` folder and add
`mod.mekanism:true` to `horizon-mods.txt` (or run `cargo horizon-mod run -- --resources <path>`).
The launcher compiles the native code for your instance the first time.
