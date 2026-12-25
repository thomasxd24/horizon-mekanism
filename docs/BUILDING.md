# Building and contributing

How the repository is laid out, how to build and check the mod, and how the content is generated.
For what's left to port, see [PARITY.md](PARITY.md) (its "Next" list) and [API_GAPS.md](API_GAPS.md).

## Layout

| Path | What |
| --- | --- |
| `horizon-mod.toml` | The manifest (id `mekanism_horizon`, the Horizon registry's; owns Mekanism's four namespaces) |
| `src/` | The native code: energy, machines, recipes, side config, upgrades, transmitters, generators |
| `assets/`, `data/` | Generated from Mekanism by `tools/convert.py`: never edit by hand |
| `tools/convert.py` | The converter: Mekanism's resources and generated data to Horizon's content format |
| `tools/check_refs.py` | Self-check run in CI: every id a generated tag, model, blockstate or item definition names exists |
| `tools/check_textures.py` | Self-check run in CI: no texture in `assets/` is Minecraft's own picture, copied or recoloured |
| `tools/gen_game_textures.py` | Takes Minecraft's pictures out of Mekanism's textures (see [Minecraft's textures](#minecrafts-textures)) |
| `tools/vanilla_ids.json` | Vanilla 26.4.1's ids (blocks, items, entity types, tags, models, textures...) the two scripts check against |
| `tools/overrides/` | Hand-written content the converter merges in (block classes, stats) |
| `docs/API_GAPS.md`, `docs/issues/` | Missing mod API hooks, with ready-to-post issue drafts |
| `tools/showcase/`, `docs/SHOWCASE.md` | The showcase world: eight halls of running machines, its generator and how to install it |
| `tools/e2e/`, `docs/E2E.md` | The in-game checks (load test and game tests) run on a Windows machine with Horizon |
| `docs/images/` | The README's screenshots (left out of the source archive by `.gitattributes`) |

## Build

You need Rust 1.95+ and the mod tool:

```sh
cargo install --locked --git https://github.com/horizon-rust/horizon cargo-horizon-mod
rustup target add wasm32-unknown-unknown   # cargo horizon-mod check also checks the wasm build
```

Then, from the repository root:

```sh
cargo horizon-mod build      # target/horizon-mod/mekanism_horizon.hmod (+ a local native library)
cargo horizon-mod check      # the registry's checks on the project
cargo test                   # unit tests of the machine logic
python3 tools/host_tests.py  # the tests on the SDK's fake host (the launcher refuses SDK features in Cargo.toml)
cargo clippy --all-targets
```

To try a local build by hand: copy `target/horizon-mod/mekanism_horizon.hmod` into your game folder's
`horizon-native-mods/` folder (the folder that holds `options.txt`) and add `mod.mekanism_horizon:true` to
`horizon-mods.txt` beside it (or run `cargo horizon-mod run -- --resources <path>`). The launcher
compiles the native code for your instance before the next play. Native code is not sandboxed: it
runs with your rights.

## Regenerating the content

The content in `assets/` and `data/` is generated from a Mekanism checkout (branch `26.4`, at the commit in
`tools/MEKANISM_COMMIT`):

```sh
git init -q /tmp/mek
git -C /tmp/mek fetch -q --depth 1 https://github.com/mekanism/Mekanism "$(cat tools/MEKANISM_COMMIT)"
git -C /tmp/mek checkout -q FETCH_HEAD
python3 tools/convert.py --mekanism /tmp/mek
python3 tools/check_refs.py   # fails if anything names an id neither the mod nor vanilla provides
python3 tools/check_textures.py   # fails if a packaged texture is one of Minecraft's
```

The converter is deterministic: running it twice gives the same files. It also writes
`docs/CONVERTER_REPORT.md` and the game test structures (`tools/gen_test_structures.py`); commit
them with the content.

`tools/vanilla_ids.json` comes from the 26.4.1 client jar: extract its `assets/` and `data/`, list its
png files in `textures.txt`, then run `python3 tools/check_refs.py --snapshot <that folder>`.

## CI

`.github/workflows/check.yml` runs on every push and pull request:

1. Re-runs the converter against the pinned Mekanism commit and fails if any committed file
   (content or `docs/CONVERTER_REPORT.md`) differs.
2. `python3 tools/check_refs.py`: every tag, model, blockstate, item and data component id exists
   in the mod or in vanilla 26.4.1, and no mod component sits in a vanilla recipe or loot table.
3. `python3 tools/check_textures.py`: no packaged texture is one of Minecraft's, copied or recoloured.
4. `cargo horizon-mod check`, `cargo test`, `python3 tools/host_tests.py`,
   `cargo clippy --all-targets -- -D warnings`.
4. Builds the `.hmod` and checks it. On `main`, publishes it as the latest `build-*` release, which
   `horizon-launcher mods add-github` / `update-github` downloads.

CI can't start the game (that needs Mojang's 26.4.1 files): the in-game checks are in [E2E.md](E2E.md).
Registry releases (`v*` tags) are described in [PUBLISHING.md](PUBLISHING.md).

## Minecraft's textures

Some of Mekanism's textures are Minecraft's pictures, copied or in other colours, or have parts of
them. The Horizon registry doesn't allow those in a package, so `tools/gen_game_textures.py` sorts
them out and `tools/convert.py` leaves them out (`left_out` in `tools/overrides/game_textures.json`):

- **Copies** aren't shipped: the models and screens name the game's texture (the QIO's scroll bar,
  the experience bottle, the adapter's torch, the bio fuel block's bottom).
- **Recolours and mixes** are made while the game loads, from the player's own textures
  (`src/game_textures.rs`, an atlas source): horse and nautilus armour, the HDPE elytra's icons, the
  bronze nugget, ores, spears, the netherite paxel, the electric bow's arrows, the baby mobs and their
  eggs, the Robit's allay costume and the bio fuel block. The package has only the colours, and
  Mekanism's own pixels. A resource pack that changes the game's texture changes these too.
- **Liquids** in Mekanism are Minecraft's water in grey. The script draws new ones from noise.
- The **dye base** lies in a clay dish the script draws, not in the game's dye bowl.

Run it by hand after a new Mekanism or Minecraft version, then the converter:

```
python3 tools/gen_game_textures.py --mekanism /tmp/mek --vanilla <extracted client jar>
```

`tools/check_textures.py` compares every packaged texture with fingerprints of Minecraft's
(`tools/vanilla_textures.json`: hashes, no pixels). It finds exact copies and one-to-one recolours. It
doesn't find a crop or a redrawn shape, so look at new textures yourself too.
