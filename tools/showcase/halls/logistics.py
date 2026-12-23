"""Hall 6: Logistics. Logistical transporters of every kind, a logistical sorter, a digital
miner over an ore pit, a QIO network, a teleporter pair and a quantum entangloporter pair.

Layout (hall-local x east, z south; cross aisles at x = 26..29 and z = 26..29 kept clear):

    NW (x 4..17, z 4..19, plaques x = 19 facing east): six transporter lines, one per row
        (basic, advanced red, elite, ultimate lime, restrictive, diversion orange): creative bin >
        10 transporters > chest > 1 transporter > chest.
    NE (x 34..41, z 4..16, plaques z = 13 facing south): creative bins of osmium ingots and iron
        ingots > hub chest > logistical sorter (mod id filter "mekanism" sends red, the rest goes
        by auto-eject in blue) > unpainted trunk > red branch north to a chest, blue branch south
        to a chest.
    SW (x 6..18, z 37..49, plaque z = 51 facing south): an 11 x 11 pit of stone and ores ten
        deep, ringed with orange plastic and glass, a digital miner on a platform in the middle
        (inverse mode, no filters: mines everything), auto-ejecting into a chest behind its top.
    SE (x 33..47, z 34..50, plaques facing north): QIO drive array + dashboard + importer (on a
        creative bin) + exporter (on a chest), all on public frequency "Showcase QIO"; a teleporter
        pair on public frequency "Showcase"; a quantum entangloporter pair on public frequency
        "Showcase Items" moving emeralds from a creative bin into a chest.
"""
import random

from showcase import FLOOR_Y, Byte, Int, Long, item, side_config, standard_floor  # noqa: F401

COLOR = {"black": 0, "blue": 1, "green": 2, "cyan": 3, "dark_red": 4, "purple": 5, "orange": 6, "light_gray": 7, "gray": 8, "light_blue": 9, "lime": 10, "aqua": 11, "red": 12, "magenta": 13, "yellow": 14, "white": 15, "brown": 16, "pink": 17}
BASIC = "mekanism:basic_logistical_transporter"


def transporter(h, pos, block=BASIC, color=None, **modes):
    """A transporter, optionally painted (`color` byte, src/transporters.rs `color_of`)."""
    h.transmitter(pos, block, **modes)
    if color is not None:
        h.blocks[pos][2]["color"] = Byte(COLOR[color])


# ---- NW: one line per transporter kind ---------------------------------------------------------
LINES = [
    ("mekanism:basic_logistical_transporter", None, "minecraft:cobblestone", ["Basic", "logistical", "transporter", ""]),
    ("mekanism:advanced_logistical_transporter", "red", "minecraft:iron_ingot", ["Advanced", "logistical", "transporter", "(painted red)"]),
    ("mekanism:elite_logistical_transporter", None, "minecraft:gold_ingot", ["Elite", "logistical", "transporter", ""]),
    ("mekanism:ultimate_logistical_transporter", "lime", "minecraft:redstone", ["Ultimate", "logistical", "transporter", "(painted lime)"]),
    ("mekanism:restrictive_transporter", None, "minecraft:coal", ["Restrictive", "transporter", "paths avoid it", ""]),
    ("mekanism:diversion_transporter", "orange", "minecraft:lapis_lazuli", ["Diversion", "transporter", "redstone gates", "painted orange"]),
]


def transporter_lines(h):
    y = 1
    for i, (block, color, item_id, text) in enumerate(LINES):
        z = 4 + 3 * i
        h.creative_bin((4, y, z), item_id, "east")
        transporter(h, (5, y, z), block, color, west="pull")
        for x in range(6, 15):
            transporter(h, (x, y, z), block, color)
        h.chest((15, y, z), [], facing="east")
        # A second hop so the first chest keeps passing items on once it is full.
        transporter(h, (16, y, z), block, color, west="pull")
        h.chest((17, y, z), [], facing="east")
        h.plaque((19, y, z), text, "east")


# ---- NE: logistical sorter ---------------------------------------------------------------------
def sorter(h):
    y = 1
    hub = (36, y, 10)
    # Two creative bins feed the hub chest the sorter empties.
    h.creative_bin((34, y, 10), "mekanism:ingot_osmium", "east")
    transporter(h, (35, y, 10), west="pull")
    h.creative_bin((36, y, 8), "minecraft:iron_ingot", "south")
    transporter(h, (36, y, 9), north="pull")
    h.chest(hub, [], facing="south")
    # Sorter facing east: takes from the chest behind it (west), sends out of its front (east).
    # Filter 0: mod id "mekanism", painted red; everything else auto-ejected painted blue.
    filter_colors = [COLOR["red"]] + [0xFF] * 11
    h.mek(
        (37, y, 10), "mekanism:logistical_sorter", {"facing": "east"},
        filter_config=[{"mode": Byte(2), "requires": Byte(0), "text": "mekanism"}],
        filter_colors=bytearray_tag(filter_colors),
        color=Byte(COLOR["blue"]),
        auto_eject=Byte(1),
    )
    for x in (38, 39, 40):
        transporter(h, (x, y, 10))
    for z in range(5, 10):
        transporter(h, (40, y, z), color="red")
    h.chest((40, y, 4), [], facing="south")
    for z in range(11, 16):
        transporter(h, (40, y, z), color="blue")
    h.chest((40, y, 16), [], facing="north")

    h.plaque((34, y, 13), ["Creative bins", "osmium + iron", "> hub chest", ""], "south")
    h.plaque((37, y, 13), ["Logistical", "Sorter", "mekanism > red", "rest=blue"], "south")
    h.plaque((42, y, 5), ["Red line:", "osmium ingots", "(filter)", ""], "east")
    h.plaque((42, y, 15), ["Blue line:", "iron ingots", "(auto-eject)", ""], "east")


def bytearray_tag(values):
    from showcase import ByteArray
    return ByteArray([v & 0xFF for v in values])


# ---- SW: digital miner over an ore pit ---------------------------------------------------------
ORES = ["minecraft:iron_ore", "minecraft:gold_ore", "minecraft:coal_ore", "minecraft:copper_ore", "minecraft:redstone_ore",
        "mekanism:osmium_ore", "mekanism:tin_ore", "mekanism:lead_ore", "mekanism:uranium_ore", "mekanism:fluorite_ore"]


def miner(h):
    cx, cz, r = 12, 43, 5
    lo_x, hi_x, lo_z, hi_z = cx - r, cx + r, cz - r, cz + r
    rng = random.Random(6)
    # Walls and floor of the pit (outside the mined range), then the fill.
    for y in range(-11, 0):
        for x in range(lo_x - 1, hi_x + 2):
            for z in range(lo_z - 1, hi_z + 2):
                edge = x in (lo_x - 1, hi_x + 1) or z in (lo_z - 1, hi_z + 1)
                if y == -11 or edge:
                    h.set((x, y, z), "minecraft:stone_bricks")
                else:
                    h.set((x, y, z), rng.choice(ORES) if rng.random() < 0.25 else "minecraft:stone")
    # Open the floor over the pit, ring it with plastic and a glass parapet.
    for x in range(lo_x - 1, hi_x + 2):
        for z in range(lo_z - 1, hi_z + 2):
            if x in (lo_x - 1, hi_x + 1) or z in (lo_z - 1, hi_z + 1):
                h.set((x, 0, z), "mekanismadditions:orange_slick_plastic")
                h.set((x, 1, z), "minecraft:glass")
            else:
                h.set((x, 0, z), "minecraft:air")
    # Platform for the miner and its chest, and a bridge to the south edge.
    h.fill((cx - 1, 0, cz - 1), (cx + 1, 0, cz + 2), "minecraft:polished_andesite")
    h.fill((cx, 0, cz + 3), (cx, 0, hi_z + 1), "minecraft:polished_andesite")
    h.set((cx, 1, hi_z + 1), "minecraft:air")
    # Miner facing north, energy from a creative cube under it. Inverse with no filters mines
    # every block; search pre-started (search 1 = searching) and running.
    h.mek(
        (cx, 1, cz), "mekanism:digital_miner", {"facing": "north"},
        radius=Int(r), min_y=Int(FLOOR_Y - 10), max_y=Int(FLOOR_Y - 1),
        inverse=Byte(1), running=Byte(1), eject=Byte(1), search=Int(1), cursor=Int(0), mine_cursor=Int(-1),
        energy=Long(1_000_000),
    )
    h.creative_cube((cx, 0, cz), "up")
    for dx in (-1, 0, 1):
        for dy in (0, 1):
            for dz in (-1, 0, 1):
                if (dx, dy, dz) != (0, 0, 0):
                    h.set((cx + dx, 1 + dy, cz + dz), "mekanism:bounding_block")
    # Auto-eject: behind the top, two blocks back (src/miner.rs `eject_target`).
    h.set((cx, 1, cz + 2), "minecraft:polished_andesite")
    h.chest((cx, 2, cz + 2), [], facing="south")

    h.plaque((cx + 1, 1, hi_z + 3), ["Digital Miner", "radius 5, y-1..", "-10, inverse:", "mines all"], "south")
    h.plaque((cx - 1, 1, hi_z + 3), ["Ore pit", "stone + ores", "drops > chest", "on the platform"], "south")


# ---- SE: QIO, teleporters, entangloporters ----------------------------------------------------
def qio(h):
    y, z = 1, 36
    freq = "public:Showcase QIO"
    h.mek((34, y, z), "mekanism:qio_drive_array", {"facing": "north"}, [item(0, "mekanism:qio_drive_supermassive", 1)], frequency=freq)
    h.mek((36, y, z), "mekanism:qio_dashboard", {"facing": "north"}, frequency=freq)
    h.creative_bin((38, y, z), "minecraft:diamond", "north")
    h.mek((38, y + 1, z), "mekanism:qio_importer", {"facing": "up"}, frequency=freq)
    h.chest((40, y, z), [], facing="north")
    h.mek((40, y + 1, z), "mekanism:qio_exporter", {"facing": "up"}, frequency=freq, without_filter=Byte(1))
    p = z - 2
    h.plaque((34, y, p), ["QIO Drive", "Array", "supermassive", "drive"], "north")
    h.plaque((36, y, p), ["QIO", "Dashboard", "freq:", "Showcase QIO"], "north")
    h.plaque((38, y, p), ["QIO Importer", "on a creative", "bin (diamonds)", ""], "north")
    h.plaque((40, y, p), ["QIO Exporter", "into a chest", "(no filter:", "exports all)"], "north")


def teleporters(h):
    z = 42
    freq = "public:Showcase"
    for x in (36, 46):
        h.mek((x, 0, z), "mekanism:teleporter", None, frequency=freq)
        h.creative_cube((x, -1, z), "up")
        for k in range(4):
            h.set((x - 1, k, z), "mekanism:teleporter_frame")
            h.set((x + 1, k, z), "mekanism:teleporter_frame")
        h.set((x, 3, z), "mekanism:teleporter_frame")
        h.plaque((x - 3, 1, z - 2), ["Teleporter", "walk in > other", "frame", "freq: Showcase"], "north")


def entangloporters(h):
    y, z = 1, 48
    freq = "public:Showcase Items"
    h.creative_bin((34, y, z), "minecraft:emerald", "north")
    transporter(h, (35, y, z), west="pull")
    h.mek((36, y, z), "mekanism:quantum_entangloporter", {"facing": "north"}, frequency=freq,
          side_config=side_config(item={"default": "input"}))
    h.mek((44, y, z), "mekanism:quantum_entangloporter", {"facing": "north"}, frequency=freq,
          side_config=side_config(item={"default": "output"}, item_eject=True))
    h.chest((45, y, z), [], facing="north")
    h.plaque((35, y, z - 2), ["Quantum", "Entangloporter", "in: emeralds", "Showcase Items"], "north")
    h.plaque((44, y, z - 2), ["Quantum", "Entangloporter", "out > chest", "Showcase Items"], "north")


def build(h):
    standard_floor(h)
    transporter_lines(h)
    sorter(h)
    miner(h)
    qio(h)
    teleporters(h)
    entangloporters(h)
