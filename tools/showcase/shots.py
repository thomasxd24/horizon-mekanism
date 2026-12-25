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
    # The spawn view (what a new player sees), the viewpoint tower's views, each hall's door.
    ("00_spawn", "plaza", (28, 1.62, 53), (28, 6, 38)),
    ("01_viewpoint_north", "plaza", (28, 46, 24), (28, 0, -50)),
    ("02_viewpoint_south", "plaza", (28, 46, 32), (28, 0, 106)),
    ("03_world", "plaza", (28, 110, 150), (28, 0, 28)),
    ("04_plaza", "plaza", (6, 16, 62), (28, 8, 34)),
    ("05_ride_door", "plaza", (117, 4, -14), (122, 5, -32)),
    ("06_ride_lanes", "plaza", (127, 6, -36), (127, 0, 20)),
    ("10_ore_door", "ore_processing", (28, 3, 66), (28, 6, 55)),
    ("11_ore_machines", "ore_processing", (25, 7, 14), (25, 1, 4)),
    ("12_ore_chains", "ore_processing", (40, 8, 50), (40, 1, 40)),
    ("20_energy_matrix", "energy", (34, 8, 20), (42, 3, 10)),
    ("21_energy_generators", "energy", (15, 6, 46), (15, 1, 36)),
    ("22_energy_conductors", "energy", (36, 4, 48), (39, 1, 52)),
    ("23_energy_robits", "energy", (45, 3.2, 40), (50, 1.2, 40)),
    ("24_energy_robit_close", "energy", (47.8, 2.4, 37.5), (50, 1.4, 36)),
    ("30_chem_acid_line", "chemicals", (12, 9, 17), (11, 1, 5)),
    ("31_chem_pigments", "chemicals", (40, 7, 16), (40, 1, 8)),
    ("32_chem_rotary", "chemicals", (38, 6, 28), (39, 1, 36)),
    ("40_fluids_evaporation", "fluids", (12, 10, 20), (12, 3, 6)),
    ("41_fluids_tanks", "fluids", (38, 9, 24), (39, 2, 6)),
    ("42_fluids_lava_booth", "fluids", (47, 2, 43), (47, 1, 47)),
    ("43_fluids_plenisher", "fluids", (6, 5, 35), (6, 0, 41)),
    ("44_fluids_paste_pit", "fluids", (44, 6, 36), (48, -4, 41)),
    ("45_fluids_pump", "fluids", (47, 6, 12), (42, 1, 5)),
    ("67_logi_sorter", "logistics", (45, 6, 14), (37, 1, 10)),
    ("50_multi_fission", "multiblocks", (15, 9, 18), (6, 3, 8)),
    ("51_multi_turbine_boiler", "multiblocks", (40, 10, 20), (40, 3, 8)),
    ("52_multi_sps", "multiblocks", (19, 10, 30), (9, 4, 39)),
    ("53_multi_fusion", "multiblocks", (34, 9, 30), (40, 3, 38)),
    ("60_logi_transporters", "logistics", (11, 7, 24), (11, 1, 10)),
    ("61_logi_miner", "logistics", (22, 10, 34), (12, 0, 43)),
    ("62_logi_qio", "logistics", (36, 4, 30), (36, 1, 36)),
    ("63_logi_teleporters", "logistics", (41, 3, 35), (41, 1.5, 42)),
    ("64_logi_qio_close", "logistics", (36.5, 3, 32.5), (37.5, 1.5, 36)),
    ("65_logi_converters", "logistics", (44, 5, 12), (48, 1.5, 6)),
    ("66_logi_assemblicator", "logistics", (45, 4, 22), (48, 1.5, 16)),
    ("70_gear_suits", "gear", (13, 3, 11), (13, 2, 5)),
    ("71_gear_frames", "gear", (12, 4, 9), (12, 3, 13)),
    ("72_gear_pedestal", "gear", (19, 4, 28), (19, 3, 21)),
    ("73_gear_armour", "gear", (41, 3, 11), (41, 2, 5)),
    ("74_gear_station", "gear", (36, 4, 27), (36, 1.5, 21)),
    ("75_gear_wearers", "gear", (14, 3.4, 31), (14, 3, 38)),
    ("76_gear_wearers_close", "gear", (9.5, 3.6, 34.5), (9.5, 3, 38)),
    ("77_gear_mobs_close", "gear", (18.5, 3.6, 34.5), (18.5, 3, 38)),
    ("80_deco_rainbow", "decoration", (27, 5, 30), (27, 5, 46)),
    ("81_deco_plastics", "decoration", (13, 8, 2), (13, 0, 16)),
    ("82_deco_balloons", "decoration", (18, 3.5, 48), (26, 3, 51)),
    ("83_deco_baby_mobs", "decoration", (40, 3, 40), (48, 2.5, 40)),
    ("84_deco_balloon_room", "decoration", (45, 4, 27), (45, 2, 18)),
    ("85_deco_lifted_stand", "decoration", (50, 3, 23), (51, 2.5, 18)),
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
