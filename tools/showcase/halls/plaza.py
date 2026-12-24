"""The spawn plaza: the welcome board (the mod, its version and registry name, how to report
bugs) under the mod's name in big glowing letters, the starter chests (a creative kit), the
viewpoint tower over the halls, signposts to the eight halls and rings of plastic round the
spawn point.

Layout (hall-local; the plaza has no walls or roof):

    z 23..33  viewpoint tower (x 26..30, z 26..30), platform at y 40 (x 23..33), ladder on
              its south face (x 28, z 31)
    z 38      welcome board facing south (x 22..34, y 1..6), signs on z 39; the title
              MEKANISM over it (x 12..44, y 8..14)
    z 53      spawn (28, 1, 53) looking north at the board; rings of plastic round it, the
              starter chests either side (x 25 and 31, z 52)
"""
import os
import re

from showcase import CELLS, HALL_SIZE, REPO, SPAWN_LOCAL, TITLES, Long, standard_floor, text_columns

SX, _, SZ = SPAWN_LOCAL

COLOURS = ["red", "orange", "yellow", "lime", "green", "aqua", "light_blue", "blue", "purple", "magenta", "pink", "white"]
A = "mekanismadditions:"


def version():
    with open(os.path.join(REPO, "horizon-mod.toml")) as f:
        text = f.read()
    v = re.search(r'^version\s*=\s*"([^"]+)"', text, re.M)
    return v.group(1) if v else "?"


def horizon_commit():
    with open(os.path.join(REPO, "horizon-mod.toml")) as f:
        m = re.search(r'^horizon\s*=\s*"([0-9a-f]{7})', f.read(), re.M)
    return m.group(1) if m else "?"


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
    ("mekanism:mekasuit_helmet", 1),
    ("mekanism:mekasuit_bodyarmor", 1),
    ("mekanism:mekasuit_pants", 1),
    ("mekanism:mekasuit_boots", 1),
    ("mekanismadditions:red_balloon", 16),
    ("mekanismadditions:walkie_talkie", 1),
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


def spawn_ring(h):
    """Rings of coloured plastic round the spawn, its centre a glowing tile."""
    for x in range(SX - 6, SX + 7):
        for z in range(SZ - 6, SZ + 7):
            d = ((x - SX) ** 2 + (z - SZ) ** 2) ** 0.5
            if d <= 6.4 and 0 < z < HALL_SIZE - 1:
                ring = min(int(d), len(COLOURS) - 1)
                h.set((x, 0, z), f"{A}{COLOURS[ring]}_plastic")
    h.set((SX, 0, SZ), f"{A}white_plastic_glow")


def welcome_board(h):
    """A wall of black plastic north of the spawn, framed in aqua glow, 5 x 3 signs, under
    MEKANISM in big glowing letters on a black plate."""
    z = 38
    for x in range(22, 35):
        for y in range(1, 6):
            edge = x in (22, 34) or y == 5
            h.deco((x, y, z), f"{A}aqua_plastic_glow" if edge else f"{A}black_plastic")
    for x in range(21, 36):
        h.deco((x, 6, z), f"{A}aqua_plastic_glow")
    # The title: MEKANISM, 31 columns over x 13..43, rows y 13 (top) .. 9, on a plate y 8..14.
    cols = text_columns("MEKANISM")
    x0 = 28 - len(cols) // 2
    for x in range(x0 - 1, x0 + len(cols) + 1):
        for y in range(7, 15):
            c, row = x - x0, 13 - y
            lit = 0 <= c < len(cols) and 0 <= row < 5 and cols[c][row]
            edge = x in (x0 - 1, x0 + len(cols)) or y in (7, 14)
            h.deco((x, y, z), f"{A}aqua_plastic_glow" if lit else (f"{A}white_plastic_glow" if edge else f"{A}black_plastic"))
    v, hz = version(), horizon_commit()
    board = {
        (24, 4): ["Welcome to the", "Mekanism:", "Horizon Edition", "showcase v2"],
        (26, 4): ["Registry name:", "Mekanism: Hori-", "zon Edition", ""],
        (28, 4): ["Registry id:", "mekanism_", "horizon", f"version {v}"],
        (30, 4): ["Built for", "Minecraft 26.4.1", "on Horizon", hz],
        (32, 4): ["Port of", "Mekanism 10.8", "by Aidan Brady", "& co. (MIT)"],
        (24, 3): ["Found a bug?", "Open an issue", "on GitHub with", "latest.log"],
        (26, 3): ["github.com/", "thomasxd24/", "horizon-", "mekanism"],
        (28, 3): ["then: Issues >", "New issue", "(bug template)", "+ a screenshot"],
        (30, 3): ["Tour: 8 halls", "Hall 1 north,", "then clockwise:", "the yellow line"],
        (32, 3): ["Viewpoint tower", "behind the", "board: fly or", "climb ladder"],
        (24, 2): ["Everything runs", "on creative", "cubes, bins", "and tanks"],
        (26, 2): ["Outputs end in", "creative bins", "and dumping", "tanks: no jams"],
        (28, 2): ["Each stop and", "exhibit has", "a sign: read", "as you go"],
        (30, 2): ["Starter kit in", "the chests by", "the spawn", "(creative)"],
        (32, 2): ["/mek build in", "Hall 5, Module", "Tweaker (\\ key)", "in Hall 7"],
    }
    for (x, y), lines in board.items():
        h.sign((x, y, z + 1), lines, facing="south", color="white", glow=True, wood="dark_oak")


def tower(h):
    """The viewpoint tower: 5x5, steel casing corners and structural glass, glow bands every
    eight blocks, an 11x11 platform at y 40 with a glass parapet, a ladder on its south face."""
    x0, z0, top = 26, 26, 40
    for y in range(1, top):
        for x in range(x0, x0 + 5):
            for z in range(z0, z0 + 5):
                wall = x in (x0, x0 + 4) or z in (z0, z0 + 4)
                if not wall:
                    continue
                corner = x in (x0, x0 + 4) and z in (z0, z0 + 4)
                if corner:
                    block = "mekanism:steel_casing"
                elif y % 8 == 0:
                    block = f"{A}aqua_plastic_glow"
                else:
                    block = "mekanism:structural_glass"
                h.deco((x, y, z), block)
        h.deco((28, y, z0 + 5), "minecraft:ladder", {"facing": "south"})
    for x in range(x0 - 3, x0 + 8):
        for z in range(z0 - 3, z0 + 8):
            edge = x in (x0 - 3, x0 + 7) or z in (z0 - 3, z0 + 7)
            h.deco((x, top, z), f"{A}aqua_plastic_glow" if edge else f"{A}white_slick_plastic")
            if edge:
                h.deco((x, top + 1, z), "minecraft:glass")
    # The ladder comes up through the platform's south side.
    h.deco((28, top, z0 + 5), "minecraft:ladder", {"facing": "south"})
    for p, f, lines in (
        ((28, top + 1, z0 - 2), "south", ["Viewpoint", "Halls 1-3 north", "and east", ""]),
        ((28, top + 1, z0 + 6), "north", ["Viewpoint", "Halls 4-6 south", "", ""]),
        ((x0 - 2, top + 1, 28), "east", ["Viewpoint", "Halls 7-8 west", "", ""]),
    ):
        h.sign(p, lines, facing=f, wall=False, color="white", glow=True, wood="dark_oak")
    h.plaque((31, 1, 33), ["Viewpoint tower", "40 blocks up:", "ladder (south)", "or fly"], facing="south")


def starter_chests(h):
    for x, stacks in ((SX - 3, KIT_TOOLS), (SX + 3, KIT_BLOCKS)):
        h.chest((x, 1, SZ - 1), stacks, facing="south")
        h.set((x, 2, SZ - 1), f"{A}aqua_glow_panel", {"facing": "up"})
    h.plaque((SX - 5, 1, SZ - 1), ["Starter kit:", "charged gear,", "MekaSuit, tools", ""], facing="south")
    h.plaque((SX + 5, 1, SZ - 1), ["Starter kit:", "creative cubes,", "bins, tanks,", "machines"], facing="south")


def signposts(h):
    """A signpost at each edge and corner of the plaza towards the hall beyond it."""
    m = HALL_SIZE // 2
    for (cx, cz), way in WAYS.items():
        name = next(n for n, c in CELLS.items() if c == (cx, cz))
        x = min(max(m + cx * 24, 4), HALL_SIZE - 5)
        z = min(max(m + cz * 24, 4), HALL_SIZE - 5)
        if (cx, cz) == (0, -1):
            x = m + 3  # beside the tour line
        h.deco((x, 1, z), "minecraft:polished_andesite_wall")
        facing = {(0, -1): "south", (0, 1): "north", (1, 0): "west", (-1, 0): "east"}.get((cx, cz), "north" if cz > 0 else "south")
        h.sign((x, 2, z), [way, TITLES[name][0], TITLES[name][1], ""], facing=facing, wall=False, color="black")
    h.stop("0", (m - 3, 1, 3), ["Tour start:", "Hall 1, north:", "follow the line"], facing="south")


def build(h):
    standard_floor(h)
    spawn_ring(h)
    welcome_board(h)
    tower(h)
    starter_chests(h)
    signposts(h)
