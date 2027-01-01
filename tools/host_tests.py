#!/usr/bin/env python3
"""Run the tests that need the SDK's fake host (`#[cfg(all(test, host_tests))]`).

The launcher refuses any SDK feature request in the mod's Cargo.toml, `[dev-dependencies]` included,
and the packager takes in any Cargo.toml beside the mod's. So this writes a throwaway crate under
target/ (never packaged) that builds src/ with the SDK's `testing` feature, and runs its tests.

Usage: python3 tools/host_tests.py [extra cargo test arguments]
"""
import os
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[1]
CRATE = ROOT / "target" / "host-tests"

MANIFEST = """[package]
name = "mod-mekanism-host-tests"
version = "0.0.0"
edition = "2024"
publish = false

[lib]
path = "../../src/lib.rs"

[dependencies]
horizon-mod-api = { path = "../../.horizon/sdk/api/crates/horizon-mod-api", features = ["testing"] }

[lints.rust]
unexpected_cfgs = { level = "warn", check-cfg = ["cfg(host_tests)"] }
"""


def main():
    (CRATE / ".cargo").mkdir(parents=True, exist_ok=True)
    (CRATE / "Cargo.toml").write_text(MANIFEST, encoding="utf-8")
    (CRATE / ".cargo" / "config.toml").write_text('[build]\nrustflags = ["--cfg", "host_tests"]\n', encoding="utf-8")
    # CARGO_MANIFEST_DIR points into target/, so run only the fake-host tests here.
    cmd = ["cargo", "test", *sys.argv[1:], "--", "host_tests"]
    # A RUSTFLAGS variable replaces the config's rustflags, which would silently skip every test.
    env = dict(os.environ)
    if "RUSTFLAGS" in env:
        env["RUSTFLAGS"] += " --cfg host_tests"
    return subprocess.call(cmd, cwd=CRATE, env=env)


if __name__ == "__main__":
    sys.exit(main())
