#!/usr/bin/env python3
"""Run horizon-mekanism's end-to-end checks in the real game on VM Windows (docs/E2E.md).

Runs inside JARVIS's run_script (Python), which provides the `jarvis` tool bridge:

    import runpy, sys
    repo = "/home/node/workspace/.worktrees/horizon-mekanism/<worktree>"
    sys.argv = ["run_vm.py", "--repo", repo]
    runpy.run_path(repo + "/tools/e2e/run_vm.py", init_globals={"jarvis": jarvis}, run_name="__main__")

Phases: `start` builds the .hmod here (cargo horizon-mod build), copies it and vm_e2e.ps1 to the
VM and starts vm_e2e.ps1 there in the background; `wait` follows that job, fetches the logs and
writes the report; `all` (default) does both. One run takes about 6 min of native build plus
2-3 min per server; `wait` stops waiting after --wait-minutes (run it again to keep waiting).

Report: /home/node/workspace/horizon-mekanism-vm/e2e-<commit>.md, logs beside it in
e2e-<commit>/. Exit code 0 only when every check passed (2: still running).
"""
import argparse
import json
import os
import re
import subprocess
import sys
import time

COMPUTER = "VM Windows"
OUT_ROOT = "/home/node/workspace/horizon-mekanism-vm"
VM_ROOT = "C:\\hz-e2e"
HZ_ENV = "/home/node/workspace/.tools/hz-env.sh"


def call(name, args):
    bridge = globals().get("jarvis")
    if bridge is None:
        sys.exit("run_vm.py needs JARVIS's run_script (the `jarvis` tool bridge)")
    return bridge.call(name, args)


def sh(cmd, cwd):
    return subprocess.run(["bash", "-lc", cmd], cwd=cwd, capture_output=True, text=True)


def state_path(sha):
    return os.path.join(OUT_ROOT, f"e2e-{sha}.state.json")


def horizon_commit(repo):
    with open(os.path.join(repo, "horizon-mod.toml")) as f:
        m = re.search(r'^horizon\s*=\s*"([0-9a-f]{7,})', f.read(), re.M)
    return m.group(1)[:7] if m else "4d72ee1"


def manifest_id(repo):
    """The mod's id (horizon-mod.toml `id`): `cargo horizon-mod build` names the .hmod after it."""
    with open(os.path.join(repo, "horizon-mod.toml")) as f:
        m = re.search(r'^id\s*=\s*"([a-z0-9_]+)"', f.read(), re.M)
    return m.group(1) if m else "mekanism_horizon"


def start(repo, sha, game_tests):
    mod_id = manifest_id(repo)
    print(f"building {mod_id}.hmod at {sha} in {repo}", flush=True)
    r = sh(f". {HZ_ENV} && cargo horizon-mod build", repo)
    if r.returncode != 0:
        print(r.stdout[-3000:], r.stderr[-3000:])
        sys.exit("cargo horizon-mod build failed")
    hmod = os.path.join(repo, f"target/horizon-mod/{mod_id}.hmod")
    vm_dir = f"{VM_ROOT}\\{sha}"
    call("computer_file_put", {"computer": COMPUTER, "file": hmod, "path": f"{vm_dir}\\{mod_id}.hmod", "overwrite": True})
    call("computer_file_put", {"computer": COMPUTER, "file": os.path.join(repo, "tools/e2e/vm_e2e.ps1"), "path": f"{VM_ROOT}\\vm_e2e.ps1", "overwrite": True})
    flags = " -GameTests" if game_tests else ""
    cmd = (
        f"powershell -NoProfile -ExecutionPolicy Bypass -File {VM_ROOT}\\vm_e2e.ps1 -Hmod {vm_dir}\\{mod_id}.hmod "
        f"-Out {vm_dir}\\out -HorizonCommit {horizon_commit(repo)}{flags}; \"exit $LASTEXITCODE\""
    )
    out = call("computer_shell", {"computer": COMPUTER, "command": cmd, "background": True})
    m = re.search(r"job (\d+)", out)
    if not m:
        sys.exit(f"could not start the VM job: {out}")
    st = {"sha": sha, "job": int(m.group(1)), "vm_dir": vm_dir, "game_tests": game_tests, "started": time.time()}
    st["tests"] = declared_tests(repo) if game_tests else []
    os.makedirs(OUT_ROOT, exist_ok=True)
    with open(state_path(sha), "w") as f:
        json.dump(st, f)
    print(f"VM job {st['job']} started", flush=True)
    return st


def declared_tests(repo):
    """The ids of the game tests in src/game_tests.rs."""
    with open(os.path.join(repo, "src/game_tests.rs")) as f:
        return sorted(set(re.findall(r'\bid: "([a-z0-9_]+(?:/[a-z0-9_]+)+)"', f.read())))


def not_run(declared, result):
    """The declared tests the VM didn't run: with any, the game ran another build of the mod."""
    ran = {t.get("id", "").removeprefix("mekanism:") for t in result.get("tests") or []}
    return [t for t in declared if t not in ran]


def wait(st, minutes):
    deadline = time.time() + minutes * 60
    while True:
        status = call("computer_job", {"computer": COMPUTER, "action": "status", "job": st["job"], "wait": 240, "tail": 2000})
        if "still running" not in status:
            break
        if time.time() > deadline:
            print(f"still running on the VM (job {st['job']}); run the wait phase again")
            sys.exit(2)
    print(status[-1500:], flush=True)
    sha = st["sha"]
    local = os.path.join(OUT_ROOT, f"e2e-{sha}")
    os.makedirs(local, exist_ok=True)
    for name in ["result.json", "build.log", "load.log", "gametests.log"]:
        try:
            call("computer_file_get", {"computer": COMPUTER, "path": f"{st['vm_dir']}\\out\\{name}", "save_as": f"horizon-mekanism-vm/e2e-{sha}/{name}"})
        except Exception as e:  # a step that did not run leaves no log
            print(f"(no {name}: {str(e)[:120]})")
    try:
        with open(os.path.join(local, "result.json"), encoding="utf-8-sig") as f:
            result = json.load(f)
    except Exception as e:
        result = {"ok": False, "failures": [f"no result.json from the VM ({e}); job said: {status[-500:]}"], "tests": [], "steps": {}}
    missing = not_run(st.get("tests") or [], result)
    if missing and result.get("ok"):
        result["ok"] = False
        result["failures"] = [f"gametests: declared but not run, so another build of the mod was loaded: {', '.join(missing[:8])}"]
    report = os.path.join(OUT_ROOT, f"e2e-{sha}.md")
    with open(report, "w") as f:
        f.write(render(sha, result))
    print(f"report: {report}")
    print("PASS" if result.get("ok") else "FAIL")
    for line in result.get("failures") or []:
        print(" -", line)
    return 0 if result.get("ok") else 1


def render(sha, result):
    steps = result.get("steps") or {}
    tests = result.get("tests") or []
    if isinstance(tests, dict):
        tests = [tests]
    lines = [f"# horizon-mekanism e2e at {sha}", "", f"**Result: {'PASS' if result.get('ok') else 'FAIL'}**", ""]
    lines += ["| Step | Result |", "| --- | --- |"]
    for name, info in steps.items():
        lines.append(f"| {name} | `{json.dumps(info)}` |")
    if tests:
        passed = sum(1 for t in tests if t.get("status") == "PASS")
        lines += ["", f"## Game tests: {passed}/{len(tests)} passed", "", "| Test | Status | Message |", "| --- | --- | --- |"]
        for t in sorted(tests, key=lambda t: t.get("id", "")):
            msg = (t.get("message") or "").replace("|", "\\|")
            lines.append(f"| {t.get('id')} | {t.get('status')} | {msg} |")
    fails = result.get("failures") or []
    if isinstance(fails, str):
        fails = [fails]
    if fails:
        lines += ["", "## Failures", ""] + [f"- {x}" for x in fails]
    lines += ["", f"Logs: e2e-{sha}/ (build.log, load.log, gametests.log, result.json)", ""]
    return "\n".join(lines)


def main():
    here = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    p = argparse.ArgumentParser()
    p.add_argument("--repo", default=here, help="checkout to build (its HEAD is the commit tested)")
    p.add_argument("--phase", choices=["all", "start", "wait"], default="all")
    p.add_argument("--load-only", action="store_true", help="skip the game tests")
    p.add_argument("--wait-minutes", type=float, default=13)
    a = p.parse_args()
    sha = sh("git rev-parse --short=10 HEAD", a.repo).stdout.strip()
    if sh("git status --porcelain --untracked-files=no", a.repo).stdout.strip():
        sha += "-dirty"
    if a.phase in ("all", "start"):
        st = start(a.repo, sha, not a.load_only)
        if a.phase == "start":
            return 0
    else:
        with open(state_path(sha)) as f:
            st = json.load(f)
    return wait(st, a.wait_minutes)


if __name__ == "__main__":
    code = main()
    if code:
        sys.exit(code)
