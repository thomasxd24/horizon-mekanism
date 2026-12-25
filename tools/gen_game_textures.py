#!/usr/bin/env python3
"""Takes Minecraft's own pictures out of Mekanism's textures. Run by hand; its output is committed.

Some of Mekanism's textures are copies or recolours of Minecraft's, and the mod must not package
those. For each one this writes, under tools/overrides/:

* `game_textures.json`: how `src/game_textures.rs` makes the sprite while the game loads, from the
  player's own Minecraft textures (so a resource pack shows), and `left_out`, the files
  `tools/convert.py` never copies;
* that texture's file with only what is Mekanism's own in it (an ore's specks, a spear's head), to
  lie over the game's part, or a plain dot for a recoloured item: `cargo horizon-mod check` wants a
  file for every texture a model names, and a resource pack's picture there still wins;
* `assets/mekanism/textures/{mek_liquid,mek_chemical/slurry}/...`: liquids drawn here from noise,
  where Mekanism has Minecraft's water in grey;

and `tools/vanilla_textures.json`, fingerprints (no pixels) of every Minecraft texture, for
`tools/check_textures.py`.

Usage: gen_game_textures.py --mekanism <checkout> --vanilla <extracted client jar>
Needs numpy and Pillow.
"""
from __future__ import annotations

import argparse
import json
import sys
from collections import Counter, defaultdict
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from check_textures import EXACT, RECOLOUR, fingerprints  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "tools" / "overrides"
BABIES = {"creeper": "creeper", "enderman": "enderman", "bogged": "skeleton", "parched": "skeleton", "skeleton": "skeleton", "stray": "skeleton", "wither_skeleton": "skeleton"}
MATERIALS = ("bronze", "lapis_lazuli", "osmium", "refined_glowstone", "refined_obsidian", "steel")


def image(path: Path) -> np.ndarray:
    return np.asarray(Image.open(path).convert("RGBA")).astype(int)


class Generator:
    def __init__(self, mekanism: Path, vanilla: Path) -> None:
        self.vanilla = vanilla / "assets" / "minecraft" / "textures"
        self.roots = [d for d in (mekanism / "src").glob("*/resources/assets")]
        self.sources: dict[str, list[dict]] = {"blocks": [], "items": []}
        self.left_out: list[str] = []

    def ours(self, sprite: str) -> np.ndarray:
        ns, path = sprite.split(":")
        found = [f for r in self.roots if (f := r / ns / "textures" / f"{path}.png").exists()]
        assert len(found) == 1, (sprite, found)
        return image(found[0])

    def leave_out(self, sprite: str) -> None:
        ns, path = sprite.split(":")
        self.left_out.append(f"{ns}/textures/{path}.png")

    def add(self, sprite: str, **how) -> None:
        self.leave_out(sprite)
        atlas = "items" if sprite.split(":")[1].startswith("item/") else "blocks"
        self.sources[atlas].append({"type": "mekanism:game_texture", "sprite": sprite, **how})

    def write(self, sprite: str, pixels: np.ndarray) -> None:
        ns, path = sprite.split(":")
        dst = OUT / "assets" / ns / "textures" / f"{path}.png"
        dst.parent.mkdir(parents=True, exist_ok=True)
        Image.fromarray(pixels.astype(np.uint8), "RGBA").save(dst, optimize=True)

    def recolour(self, sprite: str, game: str) -> None:
        """The game's texture with each of its shades turned into the one Mekanism has there."""
        a, b = self.ours(sprite), image(self.vanilla / f"{game}.png")
        assert a.shape == b.shape, sprite
        turned: dict[tuple, Counter] = defaultdict(Counter)
        for x, y in zip(a.reshape(-1, 4), b.reshape(-1, 4)):
            if x[3] and y[3]:
                turned[tuple(map(int, y[:3]))]["%02x%02x%02x" % tuple(x[:3])] += 1
        groups: dict[str, list[str]] = defaultdict(list)
        for y, c in sorted(turned.items(), key=lambda t: np.dot(t[0], (299, 587, 114))):
            flat = max(y) - min(y) < 4
            # The copper armour's green gems and grey straps turn by scales of their own.
            kind = "all" if "copper" not in game else "strap" if flat else "gem" if y[1] > y[0] else "metal"
            groups[kind].append("%02x%02x%02x>%s" % (*y, c.most_common(1)[0][0]))
        if ":item/" in sprite:
            shades = groups.get("metal") or groups["all"]
            middle = shades[len(shades) // 2].split(">")[1]
            y, x = np.mgrid[:16, :16]
            dot = np.zeros((16, 16, 4), int)
            dot[(x - 7.5) ** 2 + (y - 7.5) ** 2 < 26] = [int(middle[i:i + 2], 16) for i in (0, 2, 4)] + [255]
            self.write(sprite, dot)
        self.add(sprite, texture=f"minecraft:{game}", ramps=[" ".join(g) for _, g in sorted(groups.items())])

    def offsets(self, sprite: str, game: str, least: int) -> list[tuple[int, int]]:
        """Where parts of the game's texture lie in one that was cut and shrunk from it: the
        places that match the most of what is left, until one matches fewer than `least` pixels."""
        a, b = self.ours(sprite), image(self.vanilla / f"{game}.png")
        (h, w), (gh, gw) = a.shape[:2], b.shape[:2]
        left, found = a[..., 3] > 0, []
        while True:
            best = (0, 0, 0, None)
            for dy in range(1 - gh, h):
                for dx in range(1 - gw, w):
                    here = np.s_[max(0, dy):min(h, gh + dy), max(0, dx):min(w, gw + dx)]
                    there = np.s_[here[0].start - dy:here[0].stop - dy, here[1].start - dx:here[1].stop - dx]
                    n = int(((a[here] == b[there]).all(-1) & left[here]).sum())
                    if n > best[0]:
                        best = (n, dx, dy, (here, there))
            if best[0] < least:
                return found
            here, there = best[3]
            left[here] &= ~(a[here] == b[there]).all(-1)
            found.append((best[1], best[2]))

    def compose(self, sprite: str, game: str, offsets=((0, 0),), whole: bool = False, own=None) -> None:
        """The game's pixels where Mekanism's are the very same, with the others from Mekanism.
        `whole` lays Mekanism's over all of the game's texture; `own` overrides which are ours."""
        a, b = self.ours(sprite), image(self.vanilla / f"{game}.png")
        h, w = a.shape[:2]
        left = a[..., 3] > 0
        runs = []
        for dx, dy in offsets:
            same = np.zeros((h, w), bool)
            for y in range(h):
                for x in range(w):
                    sx, sy = x - dx, y - dy
                    same[y, x] = left[y, x] and 0 <= sx < w and 0 <= sy < h and (a[y, x] == b[sy, sx]).all()
            for y in range(h):
                x = 0
                while x < w:
                    n = 0
                    while x + n < w and same[y, x + n]:
                        n += 1
                    if n:
                        runs.append(f"{x - dx},{y - dy},{n}>{x},{y}")
                    x += max(n, 1)
            left &= ~same
        if own is not None:
            left = own(a, b)
        # Flat where the game's pixels come, so the file keeps the picture's outline.
        rest = 0 if whole else np.where(a[..., 3:] > 0, [127, 127, 127, 255], 0)
        self.write(sprite, np.where(left[..., None], a, rest))
        how = {"size": f"{w}x{h}"}
        if not whole:
            how["runs"] = " ".join(runs)
            how["of"] = f"{b.shape[1]}x{b.shape[0]}"
        self.add(sprite, texture=f"minecraft:{game}", **how)

    def liquid(self, path: str, dark: str, light: str, seed: int, flow: bool = False, streak=(1.1, 3.6), calm: float = 1.0) -> None:
        """An animated liquid of our own: noise that repeats in both directions and in time, so it
        tiles and loops, in a few shades from `dark` to `light`."""
        self.leave_out(f"mekanism:{path}")
        rng = np.random.default_rng(seed)
        side, frames = (32, 32) if flow else (16, 32)

        def noise(shape, wide):
            spectrum = np.fft.fftn(rng.normal(size=shape))
            for axis, (n, s) in enumerate(zip(shape, wide)):
                f = np.fft.fftfreq(n)
                spectrum = spectrum * np.exp(-2 * (np.pi * f * s) ** 2).reshape([-1 if i == axis else 1 for i in range(len(shape))])
            v = np.fft.ifftn(spectrum).real
            return (v - v.mean()) / v.std()

        if flow:
            # A sheet of streaks that runs down one texel a frame.
            sheet = noise((side, side), (4.5, 0.75)) + 0.45 * noise((side, side), (1.2, 0.6))
            v = np.stack([np.roll(sheet, t, axis=0) for t in range(frames)])
        else:
            tall, wide = streak
            v = noise((frames, side, side), (2.2 * calm, tall, wide)) + 0.4 * noise((frames, side, side), (1.6 * calm, 0.55, 1.1))
        v = (v - v.mean()) / v.std()
        # Mostly calm, with rare bright crests.
        level = np.interp(v, [-1.6, -0.6, 0.3, 1.1, 1.9, 2.7], [0.0, 0.14, 0.27, 0.45, 0.75, 1.0])
        level = np.round(level * 9) / 9
        lo, hi = (np.array([int(c[i:i + 2], 16) for i in (0, 2, 4)]) for c in (dark, light))
        rgb = np.round(lo + (hi - lo) * level[..., None]).astype(np.uint8)
        strip = np.concatenate([rgb.reshape(frames * side, side, 3), np.full((frames * side, side, 1), 255, np.uint8)], axis=2)
        self.write(f"mekanism:{path}", strip)

    def dye_base(self) -> None:
        """The dye base's heap is Mekanism's; it lies in Minecraft's dye bowl, so it gets a plain
        clay dish drawn here instead."""
        sprite = "mekanism:item/dye_base"
        a, b = self.ours(sprite), image(self.vanilla / "item/orange_dye.png")
        a = np.where(((a == b).all(-1) & (a[..., 3] > 0))[..., None], 0, a)
        a[11:, :] = np.where((a[11:, :, 0] > a[11:, :, 2])[..., None], 0, a[11:, :])
        a[10:12] = np.where((a[10:12, :, 0] > a[10:12, :, 2] + 8)[..., None], 0, a[10:12])
        shades = {"o": "43241d", "d": "74402f", "m": "965640", "l": "b87256", "h": "d69878"}
        dish = {11: ".ohh........lmo.", 12: "..olhhllllmmdo..", 13: "...ommllmmddo...", 14: "....oommddoo....", 15: "......oooo......"}
        for y, row in dish.items():
            for x, c in enumerate(row):
                if c != ".":
                    a[y, x] = [int(shades[c][i:i + 2], 16) for i in (0, 2, 4)] + [255]
        self.leave_out(sprite)
        self.write(sprite, a)

    def run(self) -> None:
        for m in MATERIALS:
            for kind in ("horse", "nautilus"):
                self.recolour(f"mekanismtools:item/{m}/{kind}_armor", f"item/copper_{kind}_armor")
                self.recolour(f"mekanismtools:entity/equipment/{kind}_body/{m}", f"entity/equipment/{kind}_body/copper")
            self.compose(f"mekanismtools:item/{m}/spear", "item/golden_spear")
            self.compose(f"mekanismtools:item/{m}/spear_in_hand", "item/golden_spear_in_hand")
        self.recolour("mekanism:item/hdpe_elytra", "item/elytra")
        self.recolour("mekanism:item/hdpe_elytra_broken", "item/elytra_broken")
        self.recolour("mekanism:item/nugget_bronze", "item/gold_nugget")
        for ore in ("osmium", "tin", "lead", "uranium", "fluorite"):
            differs = lambda a, b: (a != b).any(-1)  # noqa: E731
            self.compose(f"mekanism:block/{ore}_ore", "block/stone", whole=True, own=differs)
            self.compose(f"mekanism:block/deepslate_{ore}_ore", "block/deepslate", whole=True, own=differs)
        self.compose("mekanismtools:item/netherite_paxel", "item/netherite_hoe", offsets=((0, 1),))
        for i in range(3):
            self.compose(f"mekanism:item/electric_bow_pulling_{i}", f"item/bow_pulling_{i}")
        # The baby mobs are the grown ones' textures cut smaller, and so are their eggs.
        for mob, family in BABIES.items():
            for ours, game, least in ((f"entity/baby/{family}/{mob}", f"entity/{family}/{mob}", 6), (f"item/baby_{mob}_spawn_egg", f"item/{mob}_spawn_egg", 3)):
                sprite = f"mekanismadditions:{ours}"
                self.compose(sprite, game, offsets=self.offsets(sprite, game, least))
        self.compose("mekanismadditions:entity/baby/creeper/creeper_armor", "entity/creeper/creeper_armor")
        # The Robit dressed as an allay: the allay's head, body and arms at other places.
        for skin in ("allay", "allay2"):
            self.compose(f"mekanism:entity/robit/{skin}", "entity/allay/allay", offsets=((0, 0), (-7, 20), (22, 6), (-15, -5), (8, 5)))
        # The bio fuel's crate: a barrel's rim and planks around Mekanism's fuel.
        wood = {tuple(p) for f in ("barrel_top", "barrel_top_open", "barrel_bottom", "barrel_side", "spruce_planks", "spruce_log", "spruce_log_top")
                for p in image(self.vanilla / f"block/{f}.png").reshape(-1, 4).tolist()}

        def inside(a, _):
            box = np.zeros(a.shape[:2], bool)
            box[2:14, 2:14] = True
            return box

        def fuel(a, _):
            return np.array([[y in (3, 7, 11) and tuple(p) not in wood for p in row] for y, row in enumerate(a.tolist())])

        self.compose("mekanism:block/bio_fuel_block_top", "block/barrel_top_open", whole=True, own=inside)
        self.compose("mekanism:block/bio_fuel_block_side", "block/spruce_planks", whole=True, own=fuel)
        # Exact copies whose models and screens name the game's texture (`tools/convert.py`, `src/`).
        for sprite in ("block/bio_fuel_block_bottom", "block/lit_redstone_torch", "gui/sprites/tab/xp_containment", "gui/sprites/scroll/bar", "gui/sprites/scroll/bar_inactive", "gui/sprites/button/recipe_book"):
            self.leave_out(f"mekanism:{sprite}")
        self.liquid("mek_liquid/liquid", "bcbfc4", "ffffff", 11)
        self.liquid("mek_liquid/liquid_flow", "bcbfc4", "ffffff", 12, flow=True)
        self.liquid("mek_liquid/steam", "bdbdbf", "ffffff", 21, streak=(1.8, 2.4), calm=1.5)
        self.liquid("mek_liquid/steam_flow", "bdbdbf", "ffffff", 22, flow=True)
        self.liquid("mek_liquid/heat", "bcc6d9", "f4f8ff", 31, streak=(1.5, 1.5))
        self.liquid("mek_liquid/energy", "51a585", "38e096", 41, streak=(0.7, 4.5), calm=0.8)
        self.liquid("mek_chemical/slurry/clean", "bac4d8", "eaf0fb", 51, calm=1.6)
        self.liquid("mek_chemical/slurry/dirty", "85886a", "a39f66", 61, calm=1.8)
        self.liquid("block/teleporter_portal", "bcbec2", "ffffff", 71, streak=(2.0, 2.0), calm=0.8)
        self.dye_base()

        exact, recolour = set(), set()
        for f in sorted(self.vanilla.rglob("*.png")):
            for kind, print_ in fingerprints(f.read_bytes()):
                (exact if kind == EXACT else recolour).add(print_)
        with open(ROOT / "tools" / "vanilla_textures.json", "w", encoding="utf-8", newline="\n") as f:
            json.dump({"_comment": "Fingerprints of Minecraft 26.4.1's textures for tools/check_textures.py; by tools/gen_game_textures.py.", EXACT: " ".join(sorted(exact)), RECOLOUR: " ".join(sorted(recolour))}, f, indent=1)
            f.write("\n")
        result = {"_comment": "Generated by tools/gen_game_textures.py; read by tools/convert.py and tools/check_textures.py.", "left_out": sorted(self.left_out), **self.sources}
        with open(OUT / "game_textures.json", "w", encoding="utf-8", newline="\n") as f:
            json.dump(result, f, indent=1)
            f.write("\n")
        print(f"gen_game_textures: {len(self.left_out)} files left out, {sum(map(len, self.sources.values()))} made at load, {len(exact)} fingerprints")


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--mekanism", required=True, type=Path)
    ap.add_argument("--vanilla", required=True, type=Path)
    args = ap.parse_args()
    Generator(args.mekanism, args.vanilla).run()
