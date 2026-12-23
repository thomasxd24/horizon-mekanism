#!/usr/bin/env python3
"""Build the showcase world on VM Windows (docs/SHOWCASE.md), from JARVIS's run_script (Python):

    import runpy, sys
    repo = "/home/node/workspace/.worktrees/horizon-mekanism/<worktree>"
    sys.argv = ["run_vm.py", "--repo", repo]
    runpy.run_path(repo + "/tools/showcase/run_vm.py", init_globals={"jarvis": jarvis}, run_name="__main__")

Writes the hall templates (tools/showcase/showcase.py), builds the .hmod here unless --hmod
names one, copies both to the VM, runs build_world.ps1 there in the background and fetches
the world zip and logs into /home/node/workspace/horizon-mekanism-vm/showcase/.
--phase start|wait|all as tools/e2e/run_vm.py; --install <instance> also copies the world into
that instance's saves (e.g. mekanism-test).
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time

COMPUTER = "VM Windows"
OUT_ROOT = "/home/node/workspace/horizon-mekanism-vm/showcase"
VM_ROOT = "C:\\hz-e2e\\showcase"
HZ_ENV = "/home/node/workspace/.tools/hz-env.sh"


def call(name, args):
    bridge = globals().get("jarvis")
    if bridge is None:
        sys.exit("run_vm.py needs JARVIS's run_script (the `jarvis` tool bridge)")
    return bridge.call(name, args)


def sh(cmd, cwd):
    return subprocess.run(["bash", "-lc", cmd], cwd=cwd, capture_output=True, text=True)


def horizon_commit(repo):
    with open(os.path.join(repo, "horizon-mod.toml")) as f:
        m = re.search(r'^horizon\s*=\s*"([0-9a-f]{7,})', f.read(), re.M)
    return m.group(1)[:7] if m else "c666da0"


def start(a):
    os.makedirs(OUT_ROOT, exist_ok=True)
    shutil.rmtree(os.path.join(a.repo, "target/showcase"), ignore_errors=True)
    only = f" --only {' '.join(a.only)}" if a.only else ""
    r = sh(f"python3 tools/showcase/showcase.py{only}", a.repo)
    print(r.stdout[-2000:], r.stderr[-2000:], flush=True)
    if r.returncode != 0:
        sys.exit("showcase.py failed")
    pack = os.path.join(OUT_ROOT, "structures")
    shutil.make_archive(pack, "zip", os.path.join(a.repo, "target/showcase"))
    hmod = a.hmod
    if a.vm_hmod:
        hmod = None
    elif not hmod:
        r = sh(f". {HZ_ENV} && cargo horizon-mod build", a.repo)
        if r.returncode != 0:
            print(r.stdout[-3000:], r.stderr[-3000:])
            sys.exit("cargo horizon-mod build failed")
        hmod = os.path.join(a.repo, "target/horizon-mod/mekanism_horizon.hmod")
    put = lambda f, p: call("computer_file_put", {"computer": COMPUTER, "file": f, "path": p, "overwrite": True})
    if hmod:
        put(hmod, f"{VM_ROOT}\\mekanism_horizon.hmod")
    else:
        call("computer_shell", {"computer": COMPUTER, "command": f"New-Item -ItemType Directory -Force {VM_ROOT} | Out-Null; Copy-Item -Force '{a.vm_hmod}' {VM_ROOT}\\mekanism_horizon.hmod"})
    put(pack + ".zip", f"{VM_ROOT}\\structures.zip")
    put(os.path.join(a.repo, "tools/showcase/build_world.ps1"), f"{VM_ROOT}\\build_world.ps1")
    flags = f" -RunMinutes {a.minutes}"
    if a.skip_build:
        flags += " -SkipBuild"
    if a.install:
        flags += f" -InstallInstance {a.install}"
    cmd = (
        f"Remove-Item -Recurse -Force {VM_ROOT}\\structures -ErrorAction SilentlyContinue; "
        f"Expand-Archive {VM_ROOT}\\structures.zip -DestinationPath {VM_ROOT}\\structures; "
        f"powershell -NoProfile -ExecutionPolicy Bypass -File {VM_ROOT}\\build_world.ps1 -Hmod {VM_ROOT}\\mekanism_horizon.hmod "
        f"-Structures {VM_ROOT}\\structures -Out {VM_ROOT}\\out -HorizonCommit {horizon_commit(a.repo)}{flags}; \"exit $LASTEXITCODE\""
    )
    out = call("computer_shell", {"computer": COMPUTER, "command": cmd, "background": True})
    m = re.search(r"job (\d+)", out)
    if not m:
        sys.exit(f"could not start the VM job: {out}")
    st = {"job": int(m.group(1)), "started": time.time(), "install": a.install}
    with open(os.path.join(OUT_ROOT, "state.json"), "w") as f:
        json.dump(st, f)
    print(f"VM job {st['job']} started", flush=True)
    return st


def wait(st, minutes):
    deadline = time.time() + minutes * 60
    while True:
        status = call("computer_job", {"computer": COMPUTER, "action": "status", "job": st["job"], "wait": 240, "tail": 3000})
        if "still running" not in status:
            break
        if time.time() > deadline:
            print(f"still running on the VM (job {st['job']}); run --phase wait again")
            sys.exit(2)
    print(status[-1500:], flush=True)
    for name in ["result.json", "server.log", "build.log", "mekanism-showcase-world.zip"]:
        try:
            call("computer_file_get", {"computer": COMPUTER, "path": f"{VM_ROOT}\\out\\{name}", "save_as": f"horizon-mekanism-vm/showcase/{name}"})
        except Exception as e:
            print(f"(no {name}: {str(e)[:160]})")
    try:
        with open(os.path.join(OUT_ROOT, "result.json"), encoding="utf-8-sig") as f:
            result = json.load(f)
    except Exception as e:
        print(f"no result.json: {e}")
        return 1
    print(json.dumps(result, indent=1)[:4000])
    if not result.get("ok"):
        return 1
    # The zip Compress-Archive wrote has backslashed names and the server's level name: give it
    # forward slashes, creative with cheats on and the world's title (patch_world.py), then
    # install that copy, so the instance and the release hold the same world.
    zip_path = os.path.join(OUT_ROOT, "mekanism-showcase-world.zip")
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import patch_world
    sys.argv = ["patch_world.py", zip_path]
    patch_world.main()
    if st.get("install"):
        remote = f"{VM_ROOT}\\out\\mekanism-showcase-world-final.zip"
        call("computer_file_put", {"computer": COMPUTER, "file": "horizon-mekanism-vm/showcase/mekanism-showcase-world.zip", "path": remote, "overwrite": True})
        saves = f"$env:APPDATA\\horizon\\instances\\{st['install']}\\saves"
        print(call("computer_shell", {"computer": COMPUTER, "command":
            f"Remove-Item -Recurse -Force \"{saves}\\Mekanism Showcase\" -ErrorAction SilentlyContinue; "
            f"New-Item -ItemType Directory -Force \"{saves}\" | Out-Null; "
            f"Expand-Archive -Force \"{remote}\" -DestinationPath \"{saves}\"; "
            f"Get-Item \"{saves}\\Mekanism Showcase\\level.dat\" | Select-Object FullName, Length | Out-String"}))
    return 0


def main():
    here = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    p = argparse.ArgumentParser()
    p.add_argument("--repo", default=here)
    p.add_argument("--phase", choices=["all", "start", "wait"], default="all")
    p.add_argument("--hmod", help="use this .hmod instead of building one")
    p.add_argument("--vm-hmod", help="use this .hmod already on the VM (e.g. an e2e run's)")
    p.add_argument("--skip-build", action="store_true", help="reuse the VM instance's native build")
    p.add_argument("--install", default="", help="also install the world into this instance (e.g. mekanism-test)")
    p.add_argument("--only", nargs="*", help="just these halls")
    p.add_argument("--minutes", type=int, default=4, help="how long the world runs before it is saved")
    p.add_argument("--wait-minutes", type=float, default=14)
    a = p.parse_args()
    if a.phase in ("all", "start"):
        st = start(a)
        if a.phase == "start":
            return 0
    else:
        with open(os.path.join(OUT_ROOT, "state.json")) as f:
            st = json.load(f)
    return wait(st, a.wait_minutes)


if __name__ == "__main__":
    code = main()
    if code:
        sys.exit(code)
