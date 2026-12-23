"""The spawn plaza: the welcome board with the mod's name, version and repo, the starter chests
(a creative kit), signposts to the eight halls and a ring of plastic round the spawn point."""
import os
import re

from showcase import HALL_SIZE, REPO, TITLES, CELLS, Long, standard_floor

M = HALL_SIZE // 2  # spawn: world (0, 64, 0) is hall (28, 1, 28)

COLOURS = ["red", "orange", "yellow", "lime", "green", "aqua", "light_blue", "blue", "purple", "magenta", "pink", "white"]


def version():
    with open(os.path.join(REPO, "horizon-mod.toml")) as f:
        text = f.read()
    v = re.search(r'^version\s*=\s*"([^"]+)"', text, re.M)
    return v.group(1) if v else "?"


def charged(ident, joules):
    """A stack holding `joules` (exactly its capacity in src/energy_items.rs: full)."""
    return (ident, 1, {"mekanism:energy": Long(joules)})


# A creative kit: the tools to look inside every exhibit, and the creative blocks to build more.
KIT_TOOLS = [
    ("mekanism:configurator", 1),
    ("mekanism:network_reader", 1),
    ("mekanism:dictionary", 1),
    ("mekanism:gauge_dropper", 1),
    ("mekanism:geiger_counter", 1),
    ("mekanism:dosimeter", 1),
    ("mekanism:configuration_card", 1),
    ("mekanism:seismic_reader", 1),
    charged("mekanism:atomic_disassembler", 1_500),
    charged("mekanism:portable_teleporter", 1_000),
    ("mekanism:meka_tool", 1),
    ("mekanism:portable_qio_dashboard", 1),
    charged("mekanism:free_runners", 430),
    ("mekanism:jetpack", 1),
    ("mekanism:flamethrower", 1),
    charged("mekanism:electric_bow", 128),
    ("mekanism:canteen", 1),
    charged("mekanism:energy_tablet", 1_000_000),
]
KIT_BLOCKS = [
    ("mekanism:creative_energy_cube", 4),
    ("mekanism:creative_bin", 4),
    ("mekanism:creative_fluid_tank", 4),
    ("mekanism:creative_chemical_tank", 4),
    ("mekanism:ultimate_universal_cable", 64),
    ("mekanism:ultimate_logistical_transporter", 64),
    ("mekanism:ultimate_pressurized_tube", 64),
    ("mekanism:ultimate_mechanical_pipe", 64),
    ("mekanism:ultimate_thermodynamic_conductor", 64),
    ("mekanism:upgrade", 64, {"mekanism:upgrade_type": "mekanism:speed"}),
    ("mekanism:upgrade", 64, {"mekanism:upgrade_type": "mekanism:energy"}),
    ("mekanism:enrichment_chamber", 8),
    ("mekanism:ultimate_enriching_factory", 4),
    ("mekanism:ultimate_smelting_factory", 4),
    ("mekanism:digital_miner", 1),
    ("mekanism:teleporter", 2),
    ("mekanism:teleporter_frame", 64),
    ("mekanism:qio_drive_array", 1),
    ("mekanism:qio_drive_supermassive", 4),
    ("mekanism:qio_dashboard", 1),
    ("mekanism:cardboard_box", 16),
    ("mekanism:alloy_atomic", 64),
    ("mekanism:basic_tier_installer", 16),
    ("mekanism:ultimate_tier_installer", 16),
    ("mekanismadditions:obsidian_tnt", 4),
    ("mekanismgenerators:solar_generator", 16),
    ("mekanismgenerators:wind_generator", 4),
]

# Where each hall is from the plaza, for the signposts.
WAYS = {
    (0, -1): "North",
    (1, -1): "North-east",
    (1, 0): "East",
    (1, 1): "South-east",
    (0, 1): "South",
    (-1, 1): "South-west",
    (-1, 0): "West",
    (-1, -1): "North-west",
}


def build(h):
    standard_floor(h)
    # A ring of coloured plastic round the spawn, its centre a glowing tile.
    for x in range(M - 6, M + 7):
        for z in range(M - 6, M + 7):
            d = ((x - M) ** 2 + (z - M) ** 2) ** 0.5
            if d <= 6.4:
                ring = min(int(d), len(COLOURS) - 1)
                h.set((x, 0, z), f"mekanismadditions:{COLOURS[ring]}_plastic")
    h.set((M, 0, M), "mekanismadditions:white_plastic_glow")

    # The welcome board north of the spawn: a wall of glowing plastic, signs on its south face.
    wall_z = M - 9
    for x in range(M - 4, M + 5):
        for y in range(1, 5):
            h.set((x, y, wall_z), "mekanismadditions:black_plastic")
    for x in range(M - 5, M + 6):
        h.set((x, 5, wall_z), "mekanismadditions:aqua_plastic_glow")
    v = version()
    board = {
        (M - 2, 4): ["", "Mekanism", "Horizon Edition", ""],
        (M, 4): ["mod id", "mekanism_", "horizon", ""],
        (M + 2, 4): ["", f"version {v}", "Minecraft 26.3", ""],
        (M - 2, 3): ["Port of", "Mekanism 10.8", "by Aidan Brady", "& contributors"],
        (M, 3): ["github.com/", "thomasxd24/", "horizon-", "mekanism"],
        (M + 2, 3): ["Native Rust mod", "for Horizon", "", "MIT licensed"],
        (M - 2, 2): ["Eight halls", "round this", "plaza: follow", "the roads"],
        (M, 2): ["Everything here", "runs on", "creative cubes,", "bins and tanks"],
        (M + 2, 2): ["Starter kit in", "the chests", "behind you", ""],
    }
    for (x, y), lines in board.items():
        h.sign((x, y, wall_z + 1), lines, facing="south", color="white", glow=True, wood="dark_oak")

    # Starter chests south of the spawn, facing north (towards the board).
    chest_z = M + 5
    h.chest((M - 1, 1, chest_z), KIT_TOOLS, facing="north")
    h.chest((M + 1, 1, chest_z), KIT_BLOCKS, facing="north")
    h.set((M - 1, 2, chest_z), "mekanismadditions:aqua_glow_panel", {"facing": "up"})
    h.set((M + 1, 2, chest_z), "mekanismadditions:aqua_glow_panel", {"facing": "up"})
    h.plaque((M, 1, chest_z), ["Starter kit", "tools | blocks", "(creative)", ""], facing="north")

    # Signposts to the halls, along each edge of the ring.
    for (cx, cz), way in WAYS.items():
        name = next(n for n, c in CELLS.items() if c == (cx, cz))
        x = M + cx * 8
        z = M + cz * 8
        if (cx, cz) == (0, -1):
            x = M + 6  # beside the welcome board
        h.set((x, 1, z), "minecraft:polished_andesite_wall")
        facing = {(0, -1): "south", (0, 1): "north", (1, 0): "west", (-1, 0): "east"}.get((cx, cz), "north" if cz > 0 else "south")
        h.sign((x, 2, z), [way, TITLES[name][0], TITLES[name][1], ""], facing=facing, wall=False, color="black")
