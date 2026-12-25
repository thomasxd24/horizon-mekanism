#!/usr/bin/env python3
"""Reads the saved showcase world and lists what looks stalled: machines without energy, chests
and tanks that are full, transporters with nowhere to send to. A line that is meant to be full (a
creative bin, a display tank) is listed too: read the list, don't gate on it.

    python3 tools/showcase/scan_world.py <world.zip>
"""
import os
import struct
import sys
import zipfile
import zlib
from collections import defaultdict

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from patch_world import _Buf, _read  # noqa: E402


def plain(t, v):
    """The tag as Python values: dicts, lists, numbers and strings."""
    if t == 10:
        return {name: plain(tt, x) for tt, name, x in v}
    if t == 9:
        return [plain(v[0], x) for x in v[1]]
    return v


def block_entities(path):
    with zipfile.ZipFile(path) as z:
        for name in z.namelist():
            if "/minecraft/overworld/region/" not in name or not name.endswith(".mca"):
                continue
            d = z.read(name)
            for i in range(1024 if d else 0):
                at = struct.unpack(">I", d[i * 4:i * 4 + 4])[0] >> 8
                if not at:
                    continue
                size, kind = struct.unpack(">IB", d[at * 4096:at * 4096 + 5])
                if kind != 2:
                    raise SystemExit(f"{name}: compression {kind}")
                buf = _Buf(zlib.decompress(d[at * 4096 + 5:at * 4096 + 4 + size]))
                t = buf.read_fmt(">b")
                _read(buf, 8)
                yield from plain(t, _read(buf, t)).get("block_entities", [])


def stalled(e):
    cap = e.get("energy_capacity", 0)
    if cap and e.get("energy", 0) == 0:
        return "no energy"
    if e["id"] == "minecraft:chest" and len(e.get("Items", [])) == 27 and all(i["count"] >= 64 for i in e["Items"]):
        return "chest full"
    if e.get("failures", 0) >= 64:
        return "transporter finds no way"
    return None


def main():
    found = defaultdict(list)
    for e in block_entities(sys.argv[1]):
        why = stalled(e)
        if why:
            found[(why, e["id"])].append((e["x"], e["y"], e["z"]))
    for (why, block), at in sorted(found.items()):
        print(f"{why}: {block} x{len(at)}: {at[:8]}")


if __name__ == "__main__":
    main()
