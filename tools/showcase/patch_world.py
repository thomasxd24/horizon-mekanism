#!/usr/bin/env python3
"""Finishes the showcase world zip for single player (docs/SHOWCASE.md): a dedicated server
writes level.dat without cheats and in survival, so this sets `GameType` 1 (creative),
`allowCommands` 1, the world's name and the spawn's view (yaw, pitch), gives the showcase
teleporters' frequency its colour in the mod's world data (no command sets one), then writes the
zip back.

    python3 tools/showcase/patch_world.py <world.zip> [--name "Mekanism Showcase"]
"""
import argparse
import gzip
import io
import os
import struct
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from showcase import SPAWN, SPAWN_PITCH, SPAWN_YAW  # noqa: E402

# Teleporter frequency -> colour index (src/teleporter.rs COLORS: 10 lime), saved by the mod
# under its `mekanism:world_data` level attachment, section `frequency_colors_teleporter`.
TELEPORTER_COLOURS = {"public:Showcase": 10}


# ---- a small NBT reader and writer that keeps every tag's type -----------------------------------
def _read(buf, t):
    if t == 1: return buf.read_fmt(">b")
    if t == 2: return buf.read_fmt(">h")
    if t == 3: return buf.read_fmt(">i")
    if t == 4: return buf.read_fmt(">q")
    if t == 5: return buf.read_fmt(">f")
    if t == 6: return buf.read_fmt(">d")
    if t == 7:
        n = buf.read_fmt(">i")
        return buf.read(n)
    if t == 8:
        n = buf.read_fmt(">H")
        return buf.read(n).decode("utf-8", "surrogatepass")
    if t == 9:
        inner = buf.read_fmt(">b")
        n = buf.read_fmt(">i")
        return (inner, [_read(buf, inner) for _ in range(n)])
    if t == 10:
        out = []
        while True:
            tt = buf.read_fmt(">b")
            if tt == 0:
                return out
            name = _read(buf, 8)
            out.append([tt, name, _read(buf, tt)])
    if t == 11:
        n = buf.read_fmt(">i")
        return [buf.read_fmt(">i") for _ in range(n)]
    if t == 12:
        n = buf.read_fmt(">i")
        return [buf.read_fmt(">q") for _ in range(n)]
    raise ValueError(f"tag type {t}")


def _write(out, t, v):
    if t == 1: out.write(struct.pack(">b", v))
    elif t == 2: out.write(struct.pack(">h", v))
    elif t == 3: out.write(struct.pack(">i", v))
    elif t == 4: out.write(struct.pack(">q", v))
    elif t == 5: out.write(struct.pack(">f", v))
    elif t == 6: out.write(struct.pack(">d", v))
    elif t == 7: out.write(struct.pack(">i", len(v)) + bytes(v))
    elif t == 8:
        b = v.encode("utf-8", "surrogatepass")
        out.write(struct.pack(">H", len(b)) + b)
    elif t == 9:
        inner, items = v
        out.write(struct.pack(">bi", inner, len(items)))
        for x in items:
            _write(out, inner, x)
    elif t == 10:
        for tt, name, x in v:
            out.write(struct.pack(">b", tt))
            _write(out, 8, name)
            _write(out, tt, x)
        out.write(b"\x00")
    elif t == 11: out.write(struct.pack(">i", len(v)) + b"".join(struct.pack(">i", x) for x in v))
    elif t == 12: out.write(struct.pack(">i", len(v)) + b"".join(struct.pack(">q", x) for x in v))


class _Buf(io.BytesIO):
    def read_fmt(self, fmt):
        return struct.unpack(fmt, self.read(struct.calcsize(fmt)))[0]


def read_nbt(data):
    buf = _Buf(gzip.decompress(data))
    t = buf.read_fmt(">b")
    name = _read(buf, 8)
    return t, name, _read(buf, t)


def write_nbt(root):
    t, name, value = root
    out = io.BytesIO()
    out.write(struct.pack(">b", t))
    _write(out, 8, name)
    _write(out, t, value)
    return gzip.compress(out.getvalue(), mtime=0)


def put(compound, name, t, value):
    for entry in compound:
        if entry[1] == name:
            entry[0], entry[2] = t, value
            return
    compound.append([t, name, value])


def child(compound, name):
    """The compound `name` inside `compound`, added if missing."""
    for entry in compound:
        if entry[1] == name and entry[0] == 10:
            return entry[2]
    new = []
    compound.append([10, name, new])
    return new


def patch_level(data, name):
    root = read_nbt(data)
    data_tag = next(v for t, n, v in root[2] if n == "Data")
    put(data_tag, "GameType", 3, 1)
    put(data_tag, "allowCommands", 1, 1)
    put(data_tag, "LevelName", 8, name)
    spawn = child(data_tag, "spawn")
    put(spawn, "dimension", 8, "minecraft:overworld")
    put(spawn, "pos", 11, list(SPAWN))
    put(spawn, "yaw", 5, SPAWN_YAW)
    put(spawn, "pitch", 5, SPAWN_PITCH)
    return write_nbt(root)


def patch_attachments(data):
    root = read_nbt(data)
    value = child(child(child(child(root[2], "data"), "mekanism"), "world_data"), "value")
    colours = child(value, "frequency_colors_teleporter")
    for key, colour in TELEPORTER_COLOURS.items():
        put(colours, key, 1, colour)
    return write_nbt(root)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("zip")
    p.add_argument("--name", default="Mekanism Showcase")
    a = p.parse_args()
    with zipfile.ZipFile(a.zip) as z:
        entries = [(i, z.read(i)) for i in z.infolist()]
    patched = 0
    with zipfile.ZipFile(a.zip, "w", zipfile.ZIP_DEFLATED) as z:
        for info, data in entries:
            norm = info.filename.replace("\\", "/")
            if norm.endswith("/level.dat") and norm.count("/") == 1:
                data = patch_level(data, a.name)
                patched += 1
            elif norm.endswith("/dimensions/minecraft/overworld/data/horizon/attachments.dat"):
                data = patch_attachments(data)
            info.filename = norm
            z.writestr(info, data)
    if patched != 1:
        raise SystemExit(f"expected one level.dat at the top of the world folder, patched {patched}")
    print(f"patched level.dat in {a.zip}: creative, cheats on, named {a.name!r}")


if __name__ == "__main__":
    main()
