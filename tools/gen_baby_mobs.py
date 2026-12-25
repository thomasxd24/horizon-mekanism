#!/usr/bin/env python3
"""Writes Mekanism Additions' baby mobs as Horizon data into tools/overrides (convert.py then
copies them into data/): the entity types of `AdditionsEntityTypes`.

The spawns and their costs are src/baby_mobs.rs's. Mekanism reads the parents' costs from the
biomes when a world loads; Horizon has no hook for that, so with --jar this prints the vanilla
biomes' for its `PARENT_COSTS`.

    python3 tools/gen_baby_mobs.py [--jar <26.4.1.jar>]
    python3 tools/convert.py --mekanism <mekanism>
"""
import argparse
import json
import zipfile
from pathlib import Path

# Parent -> (its width, its height, `heightScale`): `AdditionsEntityTypes.baby`.
WIDTH_SCALE = 0.817
MOBS = {
    "bogged": (0.6, 1.99, 0.5),
    "creeper": (0.6, 1.7, 0.6),
    "enderman": (0.6, 2.9, 0.625),
    "parched": (0.6, 1.99, 0.5),
    "skeleton": (0.6, 1.99, 0.5),
    "stray": (0.6, 1.99, 0.5),
    "wither_skeleton": (0.7, 2.4, 0.5),
}
EXPERIENCE = 2.5


def main() -> None:
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--jar", type=Path)
    jar = args.parse_args().jar
    out = Path(__file__).resolve().parent / "overrides" / "data" / "mekanismadditions"

    def write(path: Path, value: dict) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(value, indent=2) + "\n")

    for mob, (width, height, scale) in MOBS.items():
        write(out / "horizon" / "entity_type" / f"baby_{mob}.json", {
            "template": f"minecraft:{mob}",
            "baby": True,
            "width": round(width * WIDTH_SCALE, 5),
            "height": round(height * scale, 5),
            "experience_multiplier": EXPERIENCE,
        })

    if jar:
        print_costs(zipfile.ZipFile(jar))


def print_costs(jar: zipfile.ZipFile) -> None:
    """The parents' spawn costs: parent, biome, charge, energy budget."""
    prefix = "data/minecraft/worldgen/biome/"
    for name in sorted(jar.namelist()):
        if not (name.startswith(prefix) and name.endswith(".json")):
            continue
        biome = json.loads(jar.read(name))
        biome_id = "minecraft:" + name[len(prefix):-len(".json")]
        settings = biome.get("attributes", {}).get("minecraft:gameplay/natural_mob_spawns", {}).get("argument", {})
        # A biome may list a parent twice; its babies' cost is the same.
        parents = {s["type"] for s in settings.get("spawns_by_category", {}).get("monster", [])}
        for parent in sorted(parents):
            mob = parent.removeprefix("minecraft:")
            cost = settings.get("spawn_costs", {}).get(parent)
            if mob in MOBS and cost:
                print(parent, biome_id, cost["charge"], cost["energy_budget"])


if __name__ == "__main__":
    main()
