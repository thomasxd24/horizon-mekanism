#!/usr/bin/env python3
"""Fails when a packaged texture is Minecraft's own picture, copied or recoloured. CI runs this.

* No file `tools/overrides/game_textures.json` leaves out is in assets/, unless one of
  tools/overrides/assets (drawn for this mod) stands in its place.
* No PNG in assets/ has the fingerprint of a Minecraft texture (`tools/vanilla_textures.json`,
  written by `tools/gen_game_textures.py`): its exact pixels, or its shapes, meaning which pixels
  share a colour, whatever that colour is. So a texture with each shade swapped is found too.

Usage: python3 tools/check_textures.py [--root .]     (standard library only)
"""
from __future__ import annotations

import argparse
import hashlib
import json
import struct
import sys
import zlib
from pathlib import Path

EXACT, RECOLOUR = "exact", "recolour"
# Fewer shades than this draw shapes too plain to tell whose they are.
SHADES = 4
# An empty slot is the game's by design, so it matches the inventory around it. The Horizon
# registry's reviewer accepted these on 25 December 2026 (horizon-rust/horizon-mods#4114).
ALLOWED = "mekanism/textures/gui/sprites/slot/"


def rgba(data: bytes) -> tuple[int, int, list[tuple[int, int, int, int]]]:
    """A PNG's pixels, in eight bits a channel."""
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
    at, packed, palette, alphas, head = 8, b"", b"", b"", None
    while at < len(data):
        size, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + size]
        at += size + 12
        if kind == b"IHDR":
            head = struct.unpack(">IIBBBBB", body)
        elif kind == b"PLTE":
            palette = body
        elif kind == b"tRNS":
            alphas = body
        elif kind == b"IDAT":
            packed += body
    w, h, depth, colour, _, _, interlace = head
    channels = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}[colour]
    step, scale = max(1, channels * depth // 8), 255 / ((1 << depth) - 1)
    raw, at, out = zlib.decompress(packed), 0, [(0, 0, 0, 0)] * (w * h)
    # Adam7's seven passes, or the whole picture as one.
    passes = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)] if interlace else [(0, 0, 1, 1)]
    for x0, y0, dx, dy in passes:
        columns = range(x0, w, dx)
        row = (len(columns) * channels * depth + 7) // 8
        above = bytearray(row)
        for y in range(y0, h, dy) if columns else ():
            how, line = raw[at], bytearray(raw[at + 1:at + 1 + row])
            at += row + 1
            for i in range(row):
                a = line[i - step] if i >= step else 0
                b, c = above[i], above[i - step] if i >= step else 0
                if how == 1:
                    by = a
                elif how == 2:
                    by = b
                elif how == 3:
                    by = (a + b) // 2
                elif how == 4:
                    p = a + b - c
                    by = min((abs(p - a), 0, a), (abs(p - b), 1, b), (abs(p - c), 2, c))[2]
                else:
                    by = 0
                line[i] = (line[i] + by) & 255
            above = line
            bits = int.from_bytes(line, "big")
            for n, x in enumerate(columns):
                v = [bits >> (row * 8 - (n * channels + i + 1) * depth) & (1 << depth) - 1 for i in range(channels)] if depth != 8 else line[n * channels:(n + 1) * channels]
                if colour == 3:
                    i = v[0]
                    out[y * w + x] = (*palette[i * 3:i * 3 + 3], alphas[i] if i < len(alphas) else 255)
                    continue
                clear = colour in (0, 2) and len(alphas) == 2 * channels and struct.unpack(f">{channels}H", alphas) == tuple(v)
                v = [int(c * scale) for c in v]
                alpha = v[-1] if colour in (4, 6) else 0 if clear else 255
                out[y * w + x] = (*(v[:3] if colour in (2, 6) else v[:1] * 3), alpha)
    return w, h, out


def fingerprints(data: bytes) -> list[tuple[str, str]]:
    """The exact and the colour-blind fingerprint of a texture (of its first frame, for a strip)
    without its empty border."""
    w, h, px = rgba(data)
    if h > w and h % w == 0:
        h, px = w, px[:w * w]
    seen = [(i % w, i // w) for i, p in enumerate(px) if p[3]]
    if not seen:
        return []
    x0, x1 = min(x for x, _ in seen), max(x for x, _ in seen)
    y0, y1 = min(y for _, y in seen), max(y for _, y in seen)
    cut = [px[y * w + x] if px[y * w + x][3] else (0, 0, 0, 0) for y in range(y0, y1 + 1) for x in range(x0, x1 + 1)]
    first: dict[tuple, int] = {(0, 0, 0, 0): 0}
    shapes = [first.setdefault(p, len(first)) for p in cut]
    # A row of single pixels (a trim palette) has no shapes either.
    if not SHADES <= len(first) - 1 < len(cut) - shapes.count(0):
        return []
    size = struct.pack(">II", x1 - x0 + 1, y1 - y0 + 1)
    name = lambda b: hashlib.sha256(size + b).hexdigest()[:12]  # noqa: E731
    return [(EXACT, name(bytes(v for p in cut for v in p))), (RECOLOUR, name(struct.pack(f">{len(shapes)}I", *shapes)))]


def problems(root: Path) -> list[str]:
    assets, own = root / "assets", root / "tools" / "overrides"
    out = []
    for rel in json.loads((own / "game_textures.json").read_text(encoding="utf-8"))["left_out"]:
        ours = own / "assets" / rel
        if (assets / rel).exists() and not (ours.exists() and ours.read_bytes() == (assets / rel).read_bytes()):
            out.append(f"{rel}: back in the package, though tools/overrides/game_textures.json leaves it out")
    known = {k: set(v.split()) for k, v in json.loads((root / "tools" / "vanilla_textures.json").read_text(encoding="utf-8")).items() if k != "_comment"}
    for path in sorted(assets.rglob("*.png")):
        rel = path.relative_to(assets).as_posix()
        if rel.startswith(ALLOWED):
            continue
        hits = [kind for kind, print_ in fingerprints(path.read_bytes()) if print_ in known[kind]]
        if hits:
            out.append(f"{rel}: is a Minecraft texture ({hits[0]})")
    return out


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--root", default=Path(__file__).resolve().parent.parent, type=Path)
    found = problems(ap.parse_args().root)
    print("\n".join(found) or "check_textures: no Minecraft texture in assets/")
    sys.exit(bool(found))


if __name__ == "__main__":
    main()
