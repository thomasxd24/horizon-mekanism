"""Hall 6: Logistics. Logistical transporters of every kind, a logistical sorter, a digital
miner over an ore pit, a QIO network, a teleporter pair and a quantum entangloporter pair.

Layout (hall-local x east, z south; cross aisles at x = 26..29 and z = 26..29 kept clear):

    NW (x 4..17, z 4..19, plaques x = 19 facing east): six transporter lines, one per row
        (basic, advanced red, elite, ultimate lime, restrictive, diversion orange): creative bin >
        10 transporters > a creative bin of the item (it takes all, so the line never stops).
    NE (x 34..41, z 4..16, plaques z = 13 facing south): creative bins of osmium ingots and iron
        ingots > hub chest > logistical sorter (mod id filter "mekanism" sends red, the rest goes
        by auto-eject in blue) > unpainted trunk > red branch north to a creative bin, blue branch
        south to a creative bin.
    NE edge (x 46..50, z 6 and 16, plaques z = 8 / 18): an oredictionificator turning deepslate
        iron ore into iron ore, a formulaic assemblicator crafting planks out of logs.
    SW (x 6..18, z 37..49, plaque z = 51 facing south): an 11 x 11 pit of stone and ores ten
        deep, ringed with orange plastic and glass, a digital miner on a platform in the middle
        with two filters (the `minecraft:ores` tag and coal ore, each replaced by stone from its stone
        generator upgrade), auto-ejecting into a chest behind its top.
    SE (x 33..47, z 34..50, plaques facing north): three QIO drive arrays + dashboard (three
        crafting windows laid out) + importer (on a creative bin) + exporter (into a creative
        bin) + redstone adapter with a lamp, all on public frequency "Showcase QIO"; a teleporter pair on public
        frequency "Showcase" (lime: patch_world.py gives the frequency its colour); a quantum
        entangloporter pair on public frequency "Showcase Items" moving emeralds between bins.
"""
import random

from showcase import DEPTH, FLOOR_Y, Byte, Int, Long, item, side_config, standard_floor, upgrade  # noqa: F401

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
        h.creative_bin((15, y, z), item_id, "east")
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
    # Creative bins take all of it; a chest was full within half an hour.
    h.creative_bin((40, y, 4), "mekanism:ingot_osmium", "south")
    for z in range(11, 16):
        transporter(h, (40, y, z), color="blue")
    h.creative_bin((40, y, 16), "minecraft:iron_ingot", "north")

    h.plaque((34, y, 13), ["Creative bins", "osmium + iron", "> hub chest", ""], "south")
    h.plaque((37, y, 13), ["Logistical", "Sorter", "mekanism > red", "rest=blue"], "south")
    h.plaque((42, y, 5), ["Red line:", "osmium ingots", "(filter)", ""], "east")
    h.plaque((42, y, 15), ["Blue line:", "iron ingots", "(auto-eject)", ""], "east")


def bytearray_tag(values):
    from showcase import ByteArray
    return ByteArray([v & 0xFF for v in values])


# ---- NE edge: machines that turn items into other items ----------------------------------------
def converters(h):
    """Each between a creative bin on top (a transporter, or a hopper, takes it down into the top
    face) and a creative bin of its output (east, its right side), on a creative cube."""
    y, x = 1, 47
    sides = side_config(item={"default": "input", "right": "output", "bottom": "none"}, item_eject=True)

    def line(z, block, source, made, items=(), hopper=False, **data):
        h.creative_cube((x, y - 1, z), "up")
        h.mek((x, y, z), f"mekanism:{block}", {"facing": "south"}, items, side_config=sides, **data)
        if hopper:
            h.set((x, y + 1, z), "minecraft:hopper", {"facing": "down", "enabled": "true"}, {"id": "minecraft:hopper"})
        else:
            transporter(h, (x, y + 1, z), up="pull")
        h.creative_bin((x, y + 2, z), source, "south")
        transporter(h, (x + 1, y, z))
        h.creative_bin((x + 2, y, z), made, "south")

    # By hopper: up to 0.6.0 a transporter feeding it could stop for good (src/transporters.rs, SENDING).
    line(6, "oredictionificator", "minecraft:deepslate_iron_ore", "minecraft:iron_ore", hopper=True,
         filters=[{"tag": "c:ores/iron", "selected": "minecraft:iron_ore", "enabled": Byte(1)}])
    h.plaque((x, y, 8), ["Oredictionifi-", "cator: any iron", "ore becomes the", "one you pick"], "south")
    # A formula of one log, on automatic (src/assemblicator.rs).
    formula = {"items": [{"id": "minecraft:oak_log"}] + [{}] * 8, "invalid": Byte(0)}
    line(16, "formulaic_assemblicator", "minecraft:oak_log", "minecraft:oak_planks",
         [item(0, "mekanism:crafting_formula", 1, {"mekanism:formula": formula})], auto=Byte(1))
    h.plaque((x, y, 18), ["Formulaic", "assemblicator", "crafts planks", "from a formula"], "south")


# ---- SW: digital miner over an ore pit ---------------------------------------------------------
ORES = ["minecraft:iron_ore", "minecraft:gold_ore", "minecraft:coal_ore", "minecraft:copper_ore", "minecraft:redstone_ore",
        "mekanism:osmium_ore", "mekanism:tin_ore", "mekanism:lead_ore", "mekanism:uranium_ore", "mekanism:fluorite_ore"]


def miner(h):
    cx, cz, r = 12, 43, 5
    lo_x, hi_x, lo_z, hi_z = cx - r, cx + r, cz - r, cz + r
    rng = random.Random(6)
    # The pit's fill alone, for the refill below.
    refill = type(h)("miner_pit")
    # Walls and floor of the pit (outside the mined range), then the fill.
    for y in range(-11, 0):
        for x in range(lo_x - 1, hi_x + 2):
            for z in range(lo_z - 1, hi_z + 2):
                edge = x in (lo_x - 1, hi_x + 1) or z in (lo_z - 1, hi_z + 1)
                if y == -11 or edge:
                    h.set((x, y, z), "minecraft:stone_bricks")
                else:
                    block = rng.choice(ORES) if rng.random() < 0.25 else "minecraft:stone"
                    h.set((x, y, z), block)
                    refill.set((x, y, z), block)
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
    # Miner facing north, energy from a creative cube under it. Two filters (src/miner_config.rs:
    # type 1 a block tag, 0 an item), each putting stone back where it mined, made by its stone
    # generator upgrade: it mines only the ores and leaves the pit's stone. Search pre-started
    # (search 1 = searching) and running; one block every 4 s. `minecraft:ores`, not `c:ores`:
    # up to 0.6.0 the mod's `c:ores` missed Mekanism's own ores.
    filters = [
        {"type": Byte(1), "item": "", "text": "minecraft:ores", "replace": "minecraft:stone", "requires": Byte(0), "enabled": Byte(1)},
        {"type": Byte(0), "item": "minecraft:coal_ore", "text": "", "replace": "minecraft:stone", "requires": Byte(0), "enabled": Byte(1)},
    ]
    h.mek(
        (cx, 1, cz), "mekanism:digital_miner", {"facing": "north"}, [upgrade(28, "stone_generator", 1)],
        radius=Int(r), min_y=Int(FLOOR_Y - 10), max_y=Int(FLOOR_Y - 1),
        inverse=Byte(0), running=Byte(1), eject=Byte(1), search=Int(1), cursor=Int(0), mine_cursor=Int(-1),
        energy=Long(1_000_000), miner_filters=filters,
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
    # The miner is done after one pass (about 300 ores, 20 minutes), as Mekanism's is. Three
    # command blocks under the pit then start it over: the first, always running, waits for a
    # finished miner nobody stopped (src/miner.rs: search 2 = finished) and puts the ores back;
    # the next two, chained to its success, restart the search and empty the chest, which would
    # otherwise fill up after a few passes. Stop and Reset in the screen still hold.
    h.extra["miner_pit"] = refill
    under = [(cx + dx, -DEPTH, cz) for dx in (-1, 0, 1)]
    for pos in under:
        h.set(pos, "minecraft:stone_bricks")

    def chain(kind, props, command):
        def make(at, miner, chest, corner):
            text = command.format(miner="%d %d %d" % miner, chest="%d %d %d" % chest, corner="%d %d %d" % corner)
            return f"setblock {at[0]} {at[1]} {at[2]} minecraft:{kind}[facing=east{props}]{{auto:1b,TrackOutput:0b,Command:\"{text}\"}}"
        return make

    places = ((cx, 1, cz), (cx, 2, cz + 2), (0, -DEPTH, 0))
    # The chained ones first: the repeating one starts as soon as it stands.
    h.command(chain("chain_command_block", ",conditional=true", "data merge block {chest} {{Items:[]}}"), under[2], *places)
    h.command(chain("chain_command_block", ",conditional=true",
                    "data merge block {miner} {{search:1,cursor:0,mine_cursor:-1}}"), under[1], *places)
    h.command(chain("repeating_command_block", "",
                    "execute if data block {miner} {{search:2,to_mine:0,running:1b}} run place template showcase:miner_pit {corner}"),
              under[0], *places)

    h.plaque((cx + 1, 1, hi_z + 3), ["Digital Miner", "filters: #ores", "and coal ore,", "stone put back"], "south")
    h.plaque((cx - 1, 1, hi_z + 3), ["Ore pit", "stone + ores", "drops > chest", "on the platform"], "south")
    h.plaque((cx + 3, 1, hi_z + 3), ["Open it: filter", "list, stone", "gen. upgrade;", "Reset > Start"], "south")


# ---- SE: QIO, teleporters, entangloporters ----------------------------------------------------
def drive_contents(*pairs):
    """A QIO drive's `mekanism:drive_contents`: (item id, count) pairs."""
    return {"mekanism:drive_contents": [{"item": {"id": i, "count": Int(1)}, "count": Long(n)} for i, n in pairs]}


# Six drives from empty to full (src/qio.rs DRIVES: base 16,000 items, hyper-dense 128,000,
# time-dilating 1,024,000, supermassive 16 billion): the array's lights show how full each is.
DRIVES = [
    ("mekanism:qio_drive_base", None),
    ("mekanism:qio_drive_base", drive_contents(("minecraft:cobblestone", 9_000))),
    ("mekanism:qio_drive_base", drive_contents(("minecraft:stone", 16_000))),
    ("mekanism:qio_drive_hyper_dense", drive_contents(("minecraft:iron_ingot", 40_000))),
    ("mekanism:qio_drive_time_dilating", drive_contents(("minecraft:gold_ingot", 600_000), ("minecraft:redstone", 300_000))),
    ("mekanism:qio_drive_supermassive", None),
]
# The two arrays on top of the first: many types, so the dashboard's list has something to sort,
# search and scroll; a full array of twelve.
MORE = ["minecraft:" + n for n in (
    "oak_log oak_planks stick glass sand gravel dirt diamond emerald lapis_lazuli quartz coal charcoal copper_ingot "
    "netherite_ingot ender_pearl blaze_rod slime_ball string leather paper book bread apple carrot potato wheat "
    "bone gunpowder obsidian glowstone_dust clay_ball brick torch ladder rail hopper piston").split()]
MEK = ["mekanism:" + n for n in (
    "ingot_osmium ingot_steel ingot_tin ingot_lead ingot_bronze ingot_refined_obsidian alloy_infused alloy_reinforced "
    "alloy_atomic basic_control_circuit advanced_control_circuit elite_control_circuit ultimate_control_circuit "
    "steel_casing hdpe_sheet pellet_polonium pellet_plutonium pellet_antimatter").split()]
ARRAYS = [
    [("mekanism:qio_drive_time_dilating", drive_contents(*[(n, 1_000 + 777 * i) for i, n in enumerate(MORE[k::4])])) for k in range(4)],
    [("mekanism:qio_drive_base", drive_contents((n, 64 * (i + 3)))) for i, n in enumerate(MEK[:12])],
]
GRIDS = [
    # A chest, a pickaxe, a furnace: the three crafting windows, grid slots 47..55, 57..65, 66..74.
    (47, ["minecraft:oak_planks"] * 4 + [None] + ["minecraft:oak_planks"] * 4),
    (57, ["minecraft:iron_ingot"] * 3 + [None, "minecraft:stick", None, None, "minecraft:stick", None]),
    (66, ["minecraft:cobblestone"] * 4 + [None] + ["minecraft:cobblestone"] * 4),
]


def qio(h):
    y, z = 1, 36
    freq = "public:Showcase QIO"
    drives = [item(i, d, 1, c) for i, (d, c) in enumerate(DRIVES)]
    h.mek((34, y, z), "mekanism:qio_drive_array", {"facing": "north"}, drives, frequency=freq)
    for i, held in enumerate(ARRAYS):
        h.mek((34, y + 1 + i, z), "mekanism:qio_drive_array", {"facing": "north"},
              [item(k, d, 1, c) for k, (d, c) in enumerate(held)], frequency=freq)
    grids = [item(start + k, it, 1) for start, layout in GRIDS for k, it in enumerate(layout) if it]
    h.mek((36, y, z), "mekanism:qio_dashboard", {"facing": "north"}, grids, frequency=freq)
    h.creative_bin((38, y, z), "minecraft:diamond", "north")
    h.mek((38, y + 1, z), "mekanism:qio_importer", {"facing": "up"}, frequency=freq)
    h.creative_bin((40, y, z), "minecraft:diamond", "north")
    h.mek((40, y + 1, z), "mekanism:qio_exporter", {"facing": "up"}, frequency=freq, without_filter=Byte(1))
    # Emits while the frequency holds 1,000 iron ingots: the lamp beside it is on.
    h.mek((42, y, z), "mekanism:qio_redstone_adapter", {"facing": "up", "active": "false", "emitting": "false"},
          frequency=freq, item_type={"id": "minecraft:iron_ingot"}, amount=Long(1_000))
    h.set((43, y, z), "minecraft:redstone_lamp", {"lit": "false"})
    p = z - 2
    h.plaque((34, y, p), ["QIO Drive", "Arrays: lights", "show how full", "each drive is"], "north")
    h.plaque((36, y, p), ["QIO Dashboard:", "open the three", "crafting", "windows (left)"], "north")
    h.plaque((38, y, p), ["QIO Importer", "on a creative", "bin (diamonds)", ""], "north")
    h.plaque((40, y, p), ["QIO Exporter", "into a creative", "bin (no filter:", "exports all)"], "north")
    h.plaque((42, y, p), ["QIO Redstone", "Adapter: on at", "1,000 iron", "ingots stored"], "north")


def teleporters(h):
    z = 42
    freq = "public:Showcase"
    for x in (36, 46):
        # `sends`: versions up to 0.6.0 told clients about the portal only with their upgrades, so
        # one of the two stayed unseen after loading.
        h.mek((x, 0, z), "mekanism:teleporter", None, frequency=freq, upgrades={"installed": {}, "ticks": Int(0), "sends": Int(1_000_000_000)})
        h.creative_cube((x, -1, z), "up")
        for k in range(4):
            h.set((x - 1, k, z), "mekanism:teleporter_frame")
            h.set((x + 1, k, z), "mekanism:teleporter_frame")
        h.set((x, 3, z), "mekanism:teleporter_frame")
        h.plaque((x - 3, 1, z - 2), ["Teleporter:", "walk into it", "> the other one", "freq: Showcase"], "north")
        h.plaque((x + 3, 1, z - 2), ["Portal colour =", "the frequency's", "colour (lime):", "set it in GUI"], "north")


def entangloporters(h):
    y, z = 1, 48
    freq = "public:Showcase Items"
    h.creative_bin((34, y, z), "minecraft:emerald", "north")
    transporter(h, (35, y, z), west="pull")
    h.mek((36, y, z), "mekanism:quantum_entangloporter", {"facing": "north"}, frequency=freq,
          side_config=side_config(item={"default": "input"}))
    h.mek((44, y, z), "mekanism:quantum_entangloporter", {"facing": "north"}, frequency=freq,
          side_config=side_config(item={"default": "output"}, item_eject=True))
    h.creative_bin((45, y, z), "minecraft:emerald", "north")
    h.plaque((35, y, z - 2), ["Quantum", "Entangloporter", "in: emeralds", "Showcase Items"], "north")
    h.plaque((44, y, z - 2), ["Quantum", "Entangloporter", "out > bin", "Showcase Items"], "north")


def build(h):
    standard_floor(h)
    transporter_lines(h)
    sorter(h)
    converters(h)
    miner(h)
    qio(h)
    teleporters(h)
    entangloporters(h)
    h.stop("6.1", (24, 1, 14), ["Transporters:", "every kind, a", "sorter by mod"], "south")
    h.stop("6.2", (31, 1, 14), ["The sorter's", "red and blue", "branches"], "south")
    h.stop("6.3", (24, 1, 31), ["Digital miner", "with filters", "over ore pit"], "north")
    h.stop("6.4", (31, 1, 31), ["QIO, teleport-", "ers, entanglo-", "porters"], "north")
