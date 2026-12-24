# End-to-end checks in the real game

Unit tests (FakeHost) and CI can't load the mod into Horizon: that needs Mojang's 26.4.1 files.
These checks run on **VM Windows** (Proxmox VM 206, JARVIS computer "VM Windows"), which has the
Horizon launcher signed in and the Nightly the mod pins prepared.

## What runs

`tools/e2e/vm_e2e.ps1` (on the VM):

1. **Build**: installs the given `mekanism_horizon.hmod` into its own instance, `Mekanism E2E`
   (`mekanism-e2e`, pinned to the Nightly of `[native] horizon`), and runs
   `horizon-launcher native-build --trust-native-code --instance mekanism-e2e`. The instance
   Thomas plays (`Mekanism Test`) is never touched. (`native-build --server-output` would be
   simpler but refuses on Windows: "Horizon has no game package for its system yet".)
2. **Load test**: that build's `horizon-client.exe --dedicated --nogui --resources <nightly>\.local\horizon-client\<game version>`
   on a fresh world in `C:\hz-e2e\run-load`. It must print `Done (`, place four Mekanism blocks
   (`setblock` answers `Changed the block`), and stop cleanly. Any crash report, non-zero exit,
   or log line matching panic / refused / ERROR / `No component with type` / couldn't read /
   failed to load|parse|read / unknown item|block|tag|component fails it (a short allowlist of
   lines every Horizon run prints is in the script).
3. **Game tests** (`-GameTests`): a second fresh server with `--game-tests` runs
   `test run mekanism:*` and waits for the runner's summary. Per-test results come from the
   runner (`<id> passed!`, `<id> failed! <why>`) and from the mod's own
   `[mekanism-e2e] <id> PASS|FAIL <why>` lines on stderr.

Everything lands in `C:\hz-e2e\<commit>\out\` (`build.log`, `load.log`, `gametests.log`,
`result.json`).

`tools/e2e/run_vm.py` (in JARVIS's workspace) drives it: `cargo horizon-mod build` here, copies
the `.hmod` and the script to the VM, starts the script as a background job, waits, fetches the
logs and writes `/home/node/workspace/horizon-mekanism-vm/e2e-<commit>.md` with the logs in
`e2e-<commit>/`. Exit 0 = everything passed, 1 = a failure, 2 = still running.

## Usage (JARVIS)

It calls JARVIS tools (computer_file_put, computer_shell, computer_job, computer_file_get), so it
runs inside `run_script` (Python), never from a plain shell:

```python
import runpy, sys
repo = "/home/node/workspace/.worktrees/horizon-mekanism/<worktree>"   # its HEAD is tested
sys.argv = ["run_vm.py", "--repo", repo]          # add "--load-only" to skip game tests
try:
    runpy.run_path(repo + "/tools/e2e/run_vm.py", init_globals={"jarvis": jarvis}, run_name="__main__")
except SystemExit as e:
    print("exit", e.code)
```

Use `timeout_seconds: 900`. A full run takes 6-12 min (native build ~3-6 min, each server
~1-3 min). If it prints "still running", run again with `--phase wait`.

To test main: `git -C /home/node/workspace/horizon-mekanism fetch origin` and point `--repo` at a
worktree checked out at `origin/main`.

## Game tests

`src/game_tests.rs` registers them through `register_game_tests`, only when
`RegistrationContext::game_tests_enabled()` (`--game-tests`); otherwise the hook returns at once.
A test is a structure template the runner places (`data/mekanism/structure/test/<name>.nbt`,
written by `tools/gen_test_structures.py`, which `tools/convert.py` also runs since it rewrites
`data/`), the test's setup ticks, then one function call that checks block entity slots, energy,
tanks or whether a multiblock formed. Block entity data in a template uses the save format
Horizon reads for mod block entities (`Items` like a vanilla container, the mod's own keys beside).
To add one: a layout in `gen_test_structures.py`, a `Test` in `TESTS`, run the generator.

| Test | Checks |
| --- | --- |
| machine/* (9) | each basic machine, powered by a creative energy cube, makes its recipe's output within 240 ticks |
| factory/basic_smelting_factory | all three processes smelt |
| factory/auto_sort | a basic enriching factory with auto-sort on spreads 8 iron ores from input 1 over all three processes (6/6/4 dust) and enriches them all |
| upgrade/speed | 8 speed upgrades make 4+ dust in 60 ticks |
| upgrade/install_waits, upgrade/install_done | 8 speed upgrades just put in are not installed after 10 ticks, and all are after 30 (`TileComponentUpgrade`'s 20) |
| generator/solar, generator/advanced_solar, generator/heat | produce energy (day, open sky; lava beside the heat generator) |
| generator/solar_in_rain | a basic panel still produces in rain (test environment `mekanism:rain`, written by the generator) |
| energy_cube/charges, energy_cube/discharges | a basic cube fills from a creative one; a charged one runs a machine and loses energy |
| system/universal_cable, system/mechanical_pipe, system/pressurized_tube | energy, water and hydrogen arrive through two cables, a pipe, a tube |
| system/logistical_transporter | hopper -> transporter -> chest: the hopper and the transporter end empty, the chest holds all 4 |
| multiblock/dynamic_tank, multiblock/induction_matrix, multiblock/fission_reactor | form (smallest valid shape) |
| station/install, station/install_charged | the modification station installs a module into a bare Meka-Tool, and into a charged one already holding modules (the showcase's format); the module slot ends empty |
| craft/tier_up_keeps_items, craft/tier_up_keeps_energy | a chest's 3×3 grid crafted through the game's recipes (`Check::Craft`): an energized smelter's input items go into the basic smelting factory, a basic cube's energy into the advanced one |

Not covered, because a game test can't reach it: QIO storing and returning an item (needs a
frequency set through the GUI text input and a player), a tier-up recipe keeping its energy (no
crafting-result API from a test function), boiler and turbine (big structures; the fission reactor
stands in for "a multiblock forms").

## Known failures

None. (`system/logistical_transporter` was one until 2026-12-22: the line delivered, but the test
read the chest with `BlockEntityRef::item_slot`, which finds no slots in a vanilla container.
Item checks now also count through the items capability, which reads the game's own slots.)

## Bugs the tests found

- Coal and charcoal never turned into carbon (metallurgic infuser): Horizon's ingredients don't
  read `neoforge:or`; the converter now splits such recipes (12 files, also gasification and biofuel).
- A basic solar panel made nothing in the rain (0.4 a tick rounded to 0); the remainder is now kept.
  `generator/solar_in_rain` covers it; the infuser test covers coal → carbon.
- The modification station installed nothing (and the showcase world's write-back was refused):
  `ItemStack::set_components` replaces a stack's whole component patch, so writing the attack
  modifiers after the module container wiped the container and the energy. Every partial write
  now merges (`apply_components`): the station, the radial menu, the configurator, the fluid tank's
  bucket mode, the atomic disassembler and the Meka-Tool's modifiers. `station/*` cover it.

## Gotchas

- The dedicated server pauses after 60 s without players: the script sets
  `pause-when-empty-seconds=-1`, or game tests would never tick.
- Since Nightly 2026-12-23 a `horizon-client.exe` started from inside `%APPDATA%\horizon-launcher` refuses to run unless the launcher registered the run ("isn't registered in ...\run-leases", exit 78). The script copies the native build to `C:\hz-e2e\game` first; a copy with no `run-leases` folder above it starts as a standalone install.
- Console commands go through stdin; the script writes them only after `Done (`.
- `test runall` doesn't exist in Horizon's grammar; `test run mekanism:*` runs every mod test.
- A structure template leaves positions it doesn't list as they were: the generator fills its
  box with air, and the solar ones are 24 high so terrain above the runner's spot is cleared.
- Each build leaves a `native-<horizon sha7>-<hash>` folder in `%APPDATA%\horizon-launcher\versions`;
  prune old ones with `horizon-launcher remove <name>` now and then.
- If downloads hang on the VM, a leftover NordVPN tunnel is back: kill `openvpn-nordvpn` as SYSTEM.

## Proof

A throwaway branch that attached the plenisher's Part as both a block Part and a block entity
Part (the 2026-12-21 crash) failed the load test with `Mod parts refused` and a crash report;
the same tree without it passed.
