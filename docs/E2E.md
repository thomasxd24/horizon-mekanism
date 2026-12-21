# End-to-end checks in the real game

Unit tests (FakeHost) and CI can't load the mod into Horizon: that needs Mojang's 26.3 files.
These checks run on **VM Windows** (Proxmox VM 206, JARVIS computer "VM Windows"), which has the
Horizon launcher signed in and the Nightly the mod pins prepared.

## What runs

`tools/e2e/vm_e2e.ps1` (on the VM):

1. **Build**: installs the given `mekanism.hmod` into its own instance, `Mekanism E2E`
   (`mekanism-e2e`, pinned to the Nightly of `[native] horizon`), and runs
   `horizon-launcher native-build --trust-native-code --instance mekanism-e2e`. The instance
   Thomas plays (`Mekanism Test`) is never touched. (`native-build --server-output` would be
   simpler but refuses on Windows: "Horizon has no game package for its system yet".)
2. **Load test**: that build's `horizon-client.exe --dedicated --nogui --resources <nightly>\.local\horizon-client\26.3`
   on a fresh world in `C:\hz-e2e\run-load`. It must print `Done (`, place four Mekanism blocks
   (`setblock` answers `Changed the block`), and stop cleanly. Any crash report, non-zero exit,
   or log line matching panic / refused / ERROR / `No component with type` / couldn't read /
   failed to load|parse|read / unknown item|block|tag|component fails it (a short allowlist of
   lines every Horizon c666da0 run prints is in the script).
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

## Gotchas

- The dedicated server pauses after 60 s without players: the script sets
  `pause-when-empty-seconds=-1`, or game tests would never tick.
- Console commands go through stdin; the script writes them only after `Done (`.
- `test runall` doesn't exist in Horizon's grammar; `test run mekanism:*` runs every mod test.
- Each build leaves a `native-c666da0-<hash>` folder in `%APPDATA%\horizon-launcher\versions`;
  prune old ones with `horizon-launcher remove <name>` now and then.
- If downloads hang on the VM, a leftover NordVPN tunnel is back: kill `openvpn-nordvpn` as SYSTEM.

## Proof

A throwaway branch that attached the plenisher's Part as both a block Part and a block entity
Part (the 2026-12-21 crash) failed the load test with `Mod parts refused` and a crash report;
the same tree without it passed.
