#!/usr/bin/env python3
"""The showcase world's screenshot list for tools/showcase/inspect.ps1 (docs/SHOWCASE.md): one
line `name x y z yaw pitch` per shot, a camera at a hall-local point looking at another.

    python3 tools/showcase/shots.py > target/showcase/shots.txt
"""
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from showcase import CELLS, CELL, FLOOR_Y, HALL_SIZE  # noqa: E402

# (name, hall, camera (hall-local x, y above the floor, z), target (same)).
SHOTS = [
    ("00_world", "plaza", (28, 150, 210), (28, 0, 20)),
    ("01_plaza_welcome", "plaza", (28, 2, 32), (28, 3, 20)),
    ("02_plaza_overview", "plaza", (-4, 24, -4), (28, 0, 28)),
    ("10_ore_machines", "ore_processing", (25, 7, 14), (25, 1, 4)),
    ("11_ore_chains", "ore_processing", (40, 8, 50), (40, 1, 40)),
    ("12_ore_overview", "ore_processing", (-4, 24, -4), (28, 0, 28)),
    ("20_energy_matrix", "energy", (34, 8, 20), (42, 3, 10)),
    ("21_energy_generators", "energy", (15, 6, 46), (15, 1, 36)),
    ("22_energy_overview", "energy", (-4, 30, 60), (28, 10, 20)),
    ("30_chem_acid_line", "chemicals", (12, 9, 17), (11, 1, 5)),
    ("31_chem_pigments", "chemicals", (40, 7, 16), (40, 1, 8)),
    ("32_chem_overview", "chemicals", (-4, 24, -4), (28, 0, 28)),
    ("40_fluids_evaporation", "fluids", (12, 10, 20), (12, 3, 6)),
    ("41_fluids_tanks", "fluids", (38, 9, 24), (39, 2, 6)),
    ("42_fluids_overview", "fluids", (-4, 24, -4), (28, 0, 28)),
    ("50_multi_fission", "multiblocks", (15, 9, 18), (6, 3, 8)),
    ("51_multi_turbine_boiler", "multiblocks", (40, 10, 20), (40, 3, 8)),
    ("52_multi_sps", "multiblocks", (19, 10, 30), (9, 4, 39)),
    ("53_multi_fusion", "multiblocks", (34, 9, 30), (40, 3, 38)),
    ("54_multi_overview", "multiblocks", (-4, 24, -4), (28, 0, 28)),
    ("60_logi_transporters", "logistics", (11, 7, 24), (11, 1, 10)),
    ("61_logi_miner", "logistics", (22, 10, 34), (12, 0, 43)),
    ("62_logi_qio_teleporters", "logistics", (40, 7, 28), (40, 1, 42)),
    ("63_logi_overview", "logistics", (-4, 24, -4), (28, 0, 28)),
    ("70_gear_suits", "gear", (13, 3, 11), (13, 2, 5)),
    ("71_gear_frames", "gear", (12, 4, 9), (12, 3, 13)),
    ("73_gear_armour", "gear", (41, 3, 11), (41, 2, 5)),
    ("72_gear_overview", "gear", (-4, 24, -4), (28, 0, 28)),
    ("80_deco_rainbow", "decoration", (27, 6, 30), (27, 10, 46)),
    ("81_deco_plastics", "decoration", (13, 8, 2), (13, 0, 16)),
    ("82_deco_overview", "decoration", (-4, 24, -4), (28, 0, 28)),
]


def world(hall, p):
    cx, cz = CELLS[hall]
    x0 = cx * CELL - HALL_SIZE // 2
    z0 = cz * CELL - HALL_SIZE // 2
    return (x0 + p[0] + 0.5, FLOOR_Y + p[1] + 0.5, z0 + p[2] + 0.5)


def main():
    for name, hall, cam, target in SHOTS:
        c, t = world(hall, cam), world(hall, target)
        dx, dy, dz = t[0] - c[0], t[1] - c[1], t[2] - c[2]
        yaw = math.degrees(math.atan2(-dx, dz))
        pitch = -math.degrees(math.atan2(dy, math.hypot(dx, dz)))
        print(f"{name} {c[0]:.1f} {c[1]:.1f} {c[2]:.1f} {yaw:.1f} {pitch:.1f}")


if __name__ == "__main__":
    main()
