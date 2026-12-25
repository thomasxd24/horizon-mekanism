#!/usr/bin/env python3
"""Writes the Mekanism: Horizon Edition showcase world's structures (docs/SHOWCASE.md).

The world is a superflat creative world: a spawn plaza in the middle and eight themed halls
around it, each one structure template (vanilla structure NBT, written with
tools/gen_test_structures.py's writer). tools/showcase/build_world.ps1 makes the world on a
dedicated server, copies these templates into its `generated/showcase/structures/` folder and
places them with `/place template`, so the block entities come pre-configured (side
configuration, tanks, fuel, upgrades) exactly as the game tests' do.

Run it, then tools/showcase/run_vm.py (or build_world.ps1 by hand):

    python3 tools/showcase/showcase.py            # writes target/showcase/
    python3 tools/showcase/showcase.py --check    # builds every hall, writes nothing

Coordinates inside a hall are hall-local: x east, z south, y up from the floor (y = 0 is the
floor layer, which replaces the grass; exhibits stand on y = 1). Each hall is a template placed
with its floor at world y = FLOOR_Y, its north-west corner at the hall's cell (CELLS).
"""
import argparse
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.join(REPO, "tools"))
sys.path.insert(0, HERE)

from gen_test_structures import (  # noqa: E402  (the shared NBT writer and save formats)
    DATA_VERSION, Byte, ByteArray, Double, Float, Int, IntArray, IntList, Long, LongArray, Short, arms, be, chemicals, item, write_nbt,
)

__all__ = [
    "Byte", "ByteArray", "Double", "Float", "Int", "IntArray", "IntList", "Long", "Short", "arms", "be", "chemicals", "item",
    "Hall", "rel_dir", "side_config", "upgrade", "SPEED", "ENERGY", "fluids", "DIRS", "snbt", "LongArray", "entity_uuid",
]

# ---- world layout ------------------------------------------------------------------------------
# Superflat layers: bedrock, stone to y 58, dirt to 62, grass at 63: walk at 64, as sea level.
FLAT = {
    "layers": [
        {"block": "minecraft:bedrock", "height": 1},
        {"block": "minecraft:stone", "height": 122},
        {"block": "minecraft:dirt", "height": 4},
        {"block": "minecraft:grass_block", "height": 1},
    ],
    "biome": "minecraft:plains",
    "features": False,
    "lakes": False,
    "structure_overrides": [],
}
FLOOR_Y = 63
# How far below the floor a hall's template reaches (the digital miner's pit, foundations).
DEPTH = 12
CELL = 60
HALL_SIZE = 56  # x and z: each hall fits a 56x56 cell, 4 blocks of road between cells.
# Hall buildings: walls up to y 11, the roof at y 12, doors (x or z 26..29, y 1..4) in the
# middle of every wall, on the hall's cross aisles.
ROOF_Y = 12
PILLARS = (0, 11, 22, 33, 44, 55)
DOOR = (26, 29)
DOOR_TOP = 4
# The spawn: on the plaza, south of the welcome board, looking north at it (patch_world.py
# writes the yaw and pitch into level.dat).
SPAWN_LOCAL = (28, 1, 53)
SPAWN = (SPAWN_LOCAL[0] - HALL_SIZE // 2, FLOOR_Y + 1, SPAWN_LOCAL[2] - HALL_SIZE // 2)
SPAWN_YAW, SPAWN_PITCH = 180.0, -15.0

# Hall name -> grid cell (east, south) around the plaza at (0, 0): Hall 1 north, then
# clockwise to Hall 8 north-west.
CELLS = {
    "plaza": (0, 0),
    "ore_processing": (0, -1),
    "energy": (1, -1),
    "chemicals": (1, 0),
    "fluids": (1, 1),
    "multiblocks": (0, 1),
    "logistics": (-1, 1),
    "gear": (-1, 0),
    "decoration": (-1, -1),
}
TITLES = {
    "plaza": ("", "Spawn plaza"),
    "ore_processing": ("Hall 1", "Ore processing"),
    "energy": ("Hall 2", "Energy"),
    "chemicals": ("Hall 3", "Chemicals"),
    "fluids": ("Hall 4", "Fluids"),
    "multiblocks": ("Hall 5", "Multiblocks"),
    "logistics": ("Hall 6", "Logistics"),
    "gear": ("Hall 7", "Gear"),
    "decoration": ("Hall 8", "Additions, deco"),
}
# The big plastic letters over every door (3x5 font, at most 13 characters).
BIG_TITLES = {
    "ore_processing": "1 PROCESSING",
    "energy": "2 ENERGY",
    "chemicals": "3 CHEMICALS",
    "fluids": "4 FLUIDS",
    "multiblocks": "5 MULTIBLOCKS",
    "logistics": "6 LOGISTICS",
    "gear": "7 GEAR",
    "decoration": "8 ADDITIONS",
}
# The tour: which door each hall's tour leaves by (the plaza's is its north edge), towards
# which hall.
TOUR_NEXT = {
    "plaza": ("north", "ore_processing"),
    "ore_processing": ("east", "energy"),
    "energy": ("south", "chemicals"),
    "chemicals": ("south", "fluids"),
    "fluids": ("west", "multiblocks"),
    "multiblocks": ("west", "logistics"),
    "logistics": ("north", "gear"),
    "gear": ("north", "decoration"),
    "decoration": ("east", "ore_processing"),
}


def cell_origin(name):
    """World position of a hall's north-west floor corner."""
    cx, cz = CELLS[name]
    return (cx * CELL - HALL_SIZE // 2, FLOOR_Y, cz * CELL - HALL_SIZE // 2)


# ---- directions and side configuration ---------------------------------------------------------
DIRS = {"north": (0, 0, -1), "south": (0, 0, 1), "west": (-1, 0, 0), "east": (1, 0, 0), "up": (0, 1, 0), "down": (0, -1, 0)}
_CW = {"north": "east", "east": "south", "south": "west", "west": "north"}
_CCW = {v: k for k, v in _CW.items()}
_OPP = {"north": "south", "south": "north", "east": "west", "west": "east", "up": "down", "down": "up"}
RELATIVE = ["front", "left", "right", "back", "top", "bottom"]
DATA_TYPES = ["none", "input", "input_1", "input_2", "output", "output_1", "output_2", "input_output", "energy", "extra"]


def rel_dir(facing, rel):
    """The world direction of relative side `rel` of a block facing `facing` (horizontal
    facings), as src/sides.rs `relative` reads it: right is counter-clockwise of the facing."""
    return {
        "front": facing,
        "back": _OPP[facing],
        "left": _CW[facing],
        "right": _CCW[facing],
        "top": "up",
        "bottom": "down",
    }[rel]


def side_config(**types):
    """A block entity's `side_config` (src/sides.rs): per transmission (`item`, `fluid`,
    `chemical`, `energy`, `heat`) a dict {relative side: data type name} (unnamed sides take the
    `default` entry of that dict, else none), and `<transmission>_eject=True/False`."""
    out = {}
    for key, value in types.items():
        if key.endswith("_eject"):
            out[key] = Byte(1 if value else 0)
            continue
        default = value.get("default", "none")
        out[key] = ByteArray([DATA_TYPES.index(value.get(r, default)) for r in RELATIVE])
    return out


SPEED = {"mekanism:upgrade_type": "mekanism:speed"}
ENERGY = {"mekanism:upgrade_type": "mekanism:energy"}


def upgrade(slot, kind="speed", count=8):
    return item(slot, "mekanism:upgrade", count, {"mekanism:upgrade_type": f"mekanism:{kind}"})


def fluids(*pairs):
    return [{"Fluid": f, "Amount": Int(a)} for f, a in pairs]


def snbt(v):
    """The writer's typed values as a command's SNBT (summon, setblock)."""
    if isinstance(v, Byte): return f"{int(v)}b"
    if isinstance(v, Short): return f"{int(v)}s"
    if isinstance(v, Long): return f"{int(v)}L"
    if isinstance(v, Float): return f"{float(v):g}f"
    if isinstance(v, float): return f"{float(v)}d"
    if isinstance(v, int): return str(int(v))
    if isinstance(v, str): return '"' + v.replace("\\", "\\\\").replace('"', '\\"') + '"'
    if isinstance(v, ByteArray): return "[B;" + ",".join(f"{int(x)}b" for x in v) + "]"
    if isinstance(v, IntArray): return "[I;" + ",".join(str(int(x)) for x in v) + "]"
    if isinstance(v, LongArray): return "[L;" + ",".join(f"{int(x)}L" for x in v) + "]"
    if isinstance(v, list): return "[" + ",".join(snbt(x) for x in v) + "]"
    if isinstance(v, dict): return "{" + ",".join((k if k.isidentifier() else f'"{k}"') + ":" + snbt(x) for k, x in v.items()) + "}"
    raise TypeError(v)


BE_NAMESPACES = {"mekanism", "mekanismgenerators"}
# Generators blocks whose block entity type the port registers under `mekanism:` (fission.rs,
# turbine.rs, fusion.rs: `mek_id(name)`); a template naming the block's own id gets no block
# entity there, so the multiblock never kept its state.
BE_TYPE = {f"mekanismgenerators:{n}": f"mekanism:{n}" for n in (
    "fission_reactor_casing", "fission_reactor_port", "fission_reactor_logic_adapter",
    "turbine_casing", "turbine_valve", "turbine_vent", "turbine_rotor",
    "fusion_reactor_controller", "fusion_reactor_frame", "fusion_reactor_port",
    "fusion_reactor_logic_adapter", "laser_focus_matrix")}


# ---- a hall ------------------------------------------------------------------------------------
class Hall:
    """One structure template. `set` places a block, `entity` an entity; positions hall-local."""

    def __init__(self, name):
        self.name = name
        self.blocks = {}
        self.entities = []
        # Server commands run after the halls are placed: (maker, hall-local positions).
        self.commands = []
        # More templates in this hall's coordinates, by name: written beside the halls, placed
        # only by the hall's own command blocks.
        self.extra = {}

    # blocks
    def set(self, pos, block, props=None, nbt=None):
        x, y, z = pos
        if not (0 <= x < HALL_SIZE and 0 <= z < HALL_SIZE and -DEPTH <= y):
            raise ValueError(f"{self.name}: {block} at {pos} is outside the hall")
        if nbt is None and block.split(":")[0] in BE_NAMESPACES:
            # Every Mekanism block gets its block entity, as when a player places it: a
            # template block without one has none, so it has none of its capabilities (a
            # boiler casing took no heat from the heater beside it). Blocks without a block
            # entity type ignore it.
            nbt = {"id": block}
        if nbt is not None and nbt.get("id") in BE_TYPE:
            nbt = dict(nbt, id=BE_TYPE[nbt["id"]])
        old = self.blocks.get((x, y, z))
        if os.environ.get("SHOWCASE_LINT") and old and old[0] != block and ("sign" in old[0] or (old[2] and len(old[2]) > 1)):
            print(f"OVERWRITE {self.name}: {old[0]} at {pos} by {block}")
        self.blocks[(x, y, z)] = (block, dict(props or {}), nbt)

    def deco(self, pos, block, props=None):
        """A block placed for its looks only, without a block entity (walls and roofs of
        structural glass and steel casing: thousands of block entities would tick for nothing)."""
        x, y, z = pos
        if not (0 <= x < HALL_SIZE and 0 <= z < HALL_SIZE and -DEPTH <= y):
            raise ValueError(f"{self.name}: {block} at {pos} is outside the hall")
        self.blocks[(x, y, z)] = (block, dict(props or {}), None)

    def fill(self, a, b, block, props=None):
        for x in range(min(a[0], b[0]), max(a[0], b[0]) + 1):
            for y in range(min(a[1], b[1]), max(a[1], b[1]) + 1):
                for z in range(min(a[2], b[2]), max(a[2], b[2]) + 1):
                    self.set((x, y, z), block, props)

    def mek(self, pos, block, props=None, items=(), **data):
        """A block with a block entity of its own id: `be(block, items, **data)`."""
        self.set(pos, block, props, be(block, items, **data))

    # common exhibits
    def creative_cube(self, pos, facing="up"):
        """A creative energy cube giving energy out of its front (six-way facing)."""
        self.mek(pos, "mekanism:creative_energy_cube", {"facing": facing})

    def creative_bin(self, pos, item_id, facing="south"):
        """A creative bin that never runs out of `item_id` (transporters pull from it)."""
        self.mek(pos, "mekanism:creative_bin", {"facing": facing}, [item(2, item_id, 1), item(1, item_id, 64)], stored=Long(2**31 - 1))

    def creative_chemical_tank(self, pos, chemical, facing):
        """A creative chemical tank of `chemical`, giving it out of its front."""
        self.mek(pos, "mekanism:creative_chemical_tank", {"facing": facing}, chemicals=chemicals((chemical, 2**62)))

    def creative_fluid_tank(self, pos, fluid, active=True):
        """A creative fluid tank of `fluid`; while active it pours downwards."""
        self.mek(pos, "mekanism:creative_fluid_tank", {"active": "true" if active else "false"}, fluids=fluids((fluid, 2**31 - 1)))

    def transmitter(self, pos, block, **modes):
        """A cable, pipe, tube, transporter or conductor; `modes` per direction: normal, push,
        pull or none (src/transporters.rs, `arms`)."""
        codes = {"normal": 0, "push": 1, "pull": 2, "none": 3}
        data = {}
        if modes:
            data["connections"] = ByteArray(arms(**{d: codes[m] for d, m in modes.items()}))
        self.mek(pos, block, None, **data)

    def line(self, start, direction, length, block, **modes):
        """`length` transmitters from `start` along `direction` (a DIRS key)."""
        dx, dy, dz = DIRS[direction]
        for i in range(length):
            self.transmitter((start[0] + dx * i, start[1] + dy * i, start[2] + dz * i), block, **modes)

    # signs
    def sign(self, pos, lines, facing="south", wall=True, color="black", glow=False, wood="oak"):
        """A waxed sign (up to 4 lines of about 15 characters). A wall sign hangs on the block
        behind it (opposite `facing`); a standing sign faces `facing`."""
        lines = (list(lines) + ["", "", "", ""])[:4]
        for line in lines:
            if len(line) > 15:
                if os.environ.get("SHOWCASE_LINT"):
                    print(f"LONG {self.name}: {line!r}")
                    continue
                raise ValueError(f"{self.name}: sign line too long: {line!r}")
        text = {"messages": lines, "color": color, "has_glowing_text": Byte(1 if glow else 0)}
        nbt = {"id": "minecraft:sign", "front_text": text, "back_text": {"messages": ["", "", "", ""], "color": "black", "has_glowing_text": Byte(0)}, "is_waxed": Byte(1)}
        if wall:
            self.set(pos, f"minecraft:{wood}_wall_sign", {"facing": facing}, nbt)
        else:
            rot = {"south": "0", "west": "4", "north": "8", "east": "12"}[facing]
            self.set(pos, f"minecraft:{wood}_sign", {"rotation": rot}, nbt)

    def plaque(self, pos, lines, facing="south", color="black"):
        """A standing sign naming an exhibit, on a polished andesite post."""
        self.sign(pos, lines, facing=facing, wall=False, color=color)

    def stop(self, number, pos, lines, facing="south"):
        """A numbered tour stop: a glowing floor tile under a standing sign headed `Stop n`
        (n = hall.number, e.g. 3.2), with three lines saying what is there."""
        x, y, z = pos
        self.set((x, 0, z), f"mekanismadditions:{ACCENTS[self.name]}_plastic_glow")
        self.sign((x, 1, z), [f"Stop {number}"] + list(lines)[:3], facing=facing, wall=False, color="blue")

    def command(self, make, *positions):
        """A server command run after placing the halls: `make(*world_positions)` writes it from
        the world positions of the given hall-local points."""
        self.commands.append((make, positions))

    def summon(self, kind, pos, key, nbt=None, yaw=None):
        """An entity summoned after the halls are placed: what a template can't hold (Mekanism's
        entities, monsters, whatever names a world position). `pos` is hall-local and may have
        fractions; `key` (a, b) makes its fixed UUID, which Horizon wants on a mod's entity;
        `nbt` is a dict, or a function of a hall-to-world converter that returns one."""
        def make(at):
            def world(p):
                return [at[i] + p[i] for i in range(3)]
            data = {"UUID": IntArray(entity_uuid(key))}
            if yaw is not None:
                data["Rotation"] = [Float(yaw), Float(0.0)]
            data.update((nbt(world) if callable(nbt) else nbt) or {})
            # Two decimals: a whole x would be moved to the middle of its block.
            return "summon %s %.2f %.2f %.2f %s" % (kind, *world(pos), snbt(data))
        self.command(make, (0, 0, 0))

    # entities
    def entity(self, pos, nbt, block_pos=None):
        x, y, z = pos
        bp = block_pos or (int(x // 1), int(y // 1), int(z // 1))
        self.entities.append((tuple(float(c) for c in pos), tuple(bp), nbt))

    def armor_stand(self, pos, yaw=0.0, head=None, chest=None, legs=None, feet=None, mainhand=None, offhand=None, name=None):
        """An armour stand with arms, standing at block `pos` (its feet), facing yaw (0 south,
        90 west, 180 north, 270 east). Equipment: item ids or (id, components)."""
        equipment = {}
        for slot, it in (("head", head), ("chest", chest), ("legs", legs), ("feet", feet), ("mainhand", mainhand), ("offhand", offhand)):
            if it is None:
                continue
            ident, comps = (it, None) if isinstance(it, str) else it
            stack = {"id": ident, "count": Int(1)}
            if comps:
                stack["components"] = comps
            equipment[slot] = stack
        nbt = {
            "id": "minecraft:armor_stand",
            "equipment": equipment,
            "ShowArms": Byte(1),
            "NoBasePlate": Byte(1),
            "Invulnerable": Byte(1),
            "Rotation": [Float(yaw), Float(0.0)],
        }
        if name:
            nbt["CustomName"] = name
            nbt["CustomNameVisible"] = Byte(1)
        x, y, z = pos
        self.entity((x + 0.5, float(y), z + 0.5), nbt, (x, y, z))

    def item_frame(self, pos, facing, item_id, components=None, glow=True):
        """A fixed (glow) item frame in block `pos`, hanging on the block behind it, showing
        `item_id`. `facing` is the way the frame looks (north, south, east, west, up, down)."""
        stack = {"id": item_id, "count": Int(1)}
        if components:
            stack["components"] = components
        facing_byte = {"down": 0, "up": 1, "north": 2, "south": 3, "west": 4, "east": 5}[facing]
        dx, dy, dz = DIRS[facing]
        x, y, z = pos
        # The entity sits against the wall behind it.
        centre = (x + 0.5 - dx * 0.46875, y + 0.5 - dy * 0.46875, z + 0.5 - dz * 0.46875)
        nbt = {
            "id": "minecraft:glow_item_frame" if glow else "minecraft:item_frame",
            "Facing": Byte(facing_byte),
            "Item": stack,
            "ItemRotation": Byte(0),
            "Fixed": Byte(1),
            "Invulnerable": Byte(1),
            "block_pos": IntArray([x, y, z]),
        }
        self.entity(centre, nbt, (x, y, z))

    def chest(self, pos, stacks, facing="south", block="minecraft:chest"):
        """A chest holding `stacks`: (id, count) or (id, count, components), slot by slot."""
        items = []
        for i, s in enumerate(stacks):
            ident, count, *rest = s
            items.append(item(i, ident, count, rest[0] if rest else None))
        self.set(pos, block, {"facing": facing}, {"id": "minecraft:chest", "Items": items})

    # output
    def template(self):
        palette, index, out = [], {}, []
        size = [1, 1, 1]
        for (x, y, z), (name, props, nbt) in sorted(self.blocks.items(), key=lambda kv: (kv[0][1], kv[0][2], kv[0][0])):
            key = (name, tuple(sorted(props.items())))
            if key not in index:
                index[key] = len(palette)
                entry = {"Name": name}
                if props:
                    entry["Properties"] = dict(props)
                palette.append(entry)
            pos = (x, y + DEPTH, z)
            b = {"pos": IntList([Int(c) for c in pos]), "state": Int(index[key])}
            if nbt is not None:
                # Horizon (c666da0) reads a mod block entity's `Items` only in slot order: a
                # list out of order leaves the block entity untouched by its tick (a creative
                # bin with slot 2 before slot 1 never gave anything).
                if isinstance(nbt.get("Items"), list):
                    nbt = dict(nbt, Items=sorted(nbt["Items"], key=lambda s: int(s["Slot"])))
                b["nbt"] = nbt
            out.append(b)
            size = [max(s, c + 1) for s, c in zip(size, pos)]
        entities = []
        for (x, y, z), (bx, by, bz), nbt in self.entities:
            entities.append({
                "pos": [Double(x), Double(y + DEPTH), Double(z)],
                "blockPos": IntList([Int(bx), Int(by + DEPTH), Int(bz)]),
                "nbt": nbt,
            })
            size = [max(s, c + 1) for s, c in zip(size, (bx, by + DEPTH, bz))]
        return {"DataVersion": Int(DATA_VERSION), "size": IntList([Int(s) for s in size]), "palette": palette, "blocks": out, "entities": entities}


def entity_uuid(key):
    """The four ints of a summoned entity's fixed UUID."""
    return [1835297377, 1819243375, key[0], key[1]]


ACCENTS = {
    "plaza": "white",
    "ore_processing": "orange",
    "energy": "red",
    "chemicals": "yellow",
    "fluids": "blue",
    "multiblocks": "purple",
    "logistics": "lime",
    "gear": "aqua",
    "decoration": "pink",
}


def standard_floor(h, accent=None):
    """The hall's floor (y = 0): polished andesite with a border of the hall's colour in slick
    plastic, the tour's yellow line along the cross aisles (plain plastic: a plastic road pushes
    whoever stands on it at 40 blocks a second, src/plastic_road.rs), and (not on the plaza) the hall
    building: walls, a door in each wall under the hall's title in big plastic letters, a glass
    roof with glow panels. Exhibits stay inside x, z = 2..53 and under y = 11, except where
    `skylights(h, ...)` opens the roof."""
    accent = accent or ACCENTS[h.name]
    h.fill((0, 0, 0), (HALL_SIZE - 1, 0, HALL_SIZE - 1), "minecraft:polished_andesite")
    for i in range(1, HALL_SIZE - 1):
        for j in (27, 28):
            h.set((i, 0, j), "mekanismadditions:yellow_plastic")
            h.set((j, 0, i), "mekanismadditions:yellow_plastic")
    for i in range(HALL_SIZE):
        for p in ((i, 0, 0), (i, 0, HALL_SIZE - 1), (0, 0, i), (HALL_SIZE - 1, 0, i)):
            h.set(p, f"mekanismadditions:{accent}_slick_plastic")
    if h.name != "plaza":
        building(h, accent)


# ---- hall buildings ----------------------------------------------------------------------------
# A 3x5 pixel font for the titles: five rows of three (M and N need more), top row first.
FONT = {
    "A": ["###", "#.#", "###", "#.#", "#.#"], "B": ["##.", "#.#", "##.", "#.#", "##."],
    "C": ["###", "#..", "#..", "#..", "###"], "D": ["##.", "#.#", "#.#", "#.#", "##."],
    "E": ["###", "#..", "##.", "#..", "###"], "F": ["###", "#..", "##.", "#..", "#.."],
    "G": ["###", "#..", "#.#", "#.#", "###"], "H": ["#.#", "#.#", "###", "#.#", "#.#"],
    "I": ["###", ".#.", ".#.", ".#.", "###"], "K": ["#.#", "#.#", "##.", "#.#", "#.#"],
    "L": ["#..", "#..", "#..", "#..", "###"], "M": ["#...#", "##.##", "#.#.#", "#...#", "#...#"],
    "N": ["#..#", "##.#", "#.##", "#..#", "#..#"], "O": ["###", "#.#", "#.#", "#.#", "###"],
    "P": ["###", "#.#", "###", "#..", "#.."], "R": ["##.", "#.#", "##.", "#.#", "#.#"],
    "S": ["###", "#..", "###", "..#", "###"], "T": ["###", ".#.", ".#.", ".#.", ".#."],
    "U": ["#.#", "#.#", "#.#", "#.#", "###"], "W": ["#.#", "#.#", "###", "###", "#.#"],
    "Y": ["#.#", "#.#", "###", ".#.", ".#."], "Z": ["###", "..#", ".#.", "#..", "###"],
    "1": [".#.", "##.", ".#.", ".#.", "###"], "2": ["##.", "..#", ".#.", "#..", "###"],
    "3": ["##.", "..#", ".#.", "..#", "##."], "4": ["#.#", "#.#", "###", "..#", "..#"],
    "5": ["###", "#..", "##.", "..#", "##."], "6": [".##", "#..", "###", "#.#", "###"],
    "7": ["###", "..#", ".#.", ".#.", ".#."], "8": ["###", "#.#", "###", "#.#", "###"],
    " ": ["...", "...", "...", "...", "..."], ":": ["...", ".#.", "...", ".#.", "..."],
}


def text_columns(text):
    """The title as columns of five pixels (top first), one blank column between letters."""
    cols = []
    for k, ch in enumerate(text):
        glyph = FONT[ch]
        if k:
            cols.append([False] * 5)
        for c in range(len(glyph[0])):
            cols.append([glyph[r][c] == "#" for r in range(5)])
    return cols


SIDES = ("north", "south", "west", "east")


def side_pos(side, i, y):
    """Hall-local position of wall block `i` (0..55 along the wall) at height y on `side`."""
    last = HALL_SIZE - 1
    return {"north": (i, y, 0), "south": (i, y, last), "west": (0, y, i), "east": (last, y, i)}[side]


def building(h, accent):
    """Walls, doors, titles, roof and lights of a hall (see standard_floor). Each wall: steel
    casing posts and structural glass up to the door's top, then a black plastic panel (y 5..11)
    with the hall's title in glowing plastic of its colour, read from outside."""
    casing, glass = "mekanism:steel_casing", "mekanism:structural_glass"
    light, black = f"mekanismadditions:{accent}_plastic_glow", "mekanismadditions:black_plastic"
    cols = text_columns(BIG_TITLES[h.name])
    start = (HALL_SIZE - len(cols)) // 2
    top_row = DOOR_TOP + 6  # the title's top row (y 10), five rows down to y 6
    for side in SIDES:
        # Read from outside: left to right is +x on the south wall, -x on the north, +z on the
        # west and -z on the east.
        mirrored = side in ("north", "east")
        for i in range(HALL_SIZE):
            for y in range(1, ROOF_Y):
                pos = side_pos(side, i, y)
                if DOOR[0] <= i <= DOOR[1] and y <= DOOR_TOP:
                    h.deco(pos, "minecraft:air")
                elif i in (0, HALL_SIZE - 1):
                    h.deco(pos, casing)
                elif y > DOOR_TOP:
                    c = i - start
                    if mirrored:
                        c = len(cols) - 1 - c
                    row = top_row - y
                    lit = 0 <= row < 5 and 0 <= c < len(cols) and cols[c][row]
                    h.deco(pos, light if lit else black)
                elif i in PILLARS or i in (DOOR[0] - 1, DOOR[1] + 1) or y == 1:
                    h.deco(pos, casing)
                else:
                    h.deco(pos, glass)
    # Roof: a steel casing grid over structural glass, glow panels hanging at the crossings.
    for x in range(HALL_SIZE):
        for z in range(HALL_SIZE):
            h.deco((x, ROOF_Y, z), casing if (x in PILLARS or z in PILLARS) else glass)
    for x in PILLARS[1:-1]:
        for z in PILLARS[1:-1]:
            h.deco((x, ROOF_Y - 1, z), "mekanismadditions:white_glow_panel", {"facing": "down"})
    # The tour's exit: a sign inside, beside the door it leaves by.
    side, nxt = TOUR_NEXT[h.name]
    inward = {"north": "south", "south": "north", "west": "east", "east": "west"}[side]
    dx, _, dz = DIRS[inward]
    x, _, z = side_pos(side, DOOR[0] - 1, 3)
    h.sign((x + dx, 3, z + dz), ["Tour: next", TITLES[nxt][0], TITLES[nxt][1], "this way"], facing=inward, color="white", glow=True, wood="dark_oak")


def skylights(h, *rects):
    """Opens the roof over (x0, z0, x1, z1) rectangles: solar panels, the laser's beam."""
    for x0, z0, x1, z1 in rects:
        for x in range(x0, x1 + 1):
            for z in range(z0, z1 + 1):
                h.deco((x, ROOF_Y, z), "minecraft:air")
                if (x, ROOF_Y - 1, z) in h.blocks and h.blocks[(x, ROOF_Y - 1, z)][0].endswith("glow_panel"):
                    h.deco((x, ROOF_Y - 1, z), "minecraft:air")


def walkway_commands():
    """`fill` commands for the paths in the gaps between the cells (a # grid), with a yellow
    line down the middle, and a ring path round the outside. Plain plastic: a plastic road would
    shoot whoever walks on it away."""
    gap = CELL - HALL_SIZE
    lo, hi = -(CELL + HALL_SIZE // 2) - gap, CELL + HALL_SIZE // 2 + gap - 1
    out = []
    for c in (-1, 0):
        a = c * CELL + HALL_SIZE // 2  # first block of the gap east/south of cell c
        b = a + gap - 1
        mid = (a + b) // 2
        out.append(f"fill {a} {FLOOR_Y} {lo} {b} {FLOOR_Y} {hi} mekanismadditions:black_plastic")
        out.append(f"fill {lo} {FLOOR_Y} {a} {hi} {FLOOR_Y} {b} mekanismadditions:black_plastic")
        out.append(f"fill {mid} {FLOOR_Y} {lo} {mid + 1} {FLOOR_Y} {hi} mekanismadditions:yellow_plastic")
        out.append(f"fill {lo} {FLOOR_Y} {mid} {hi} {FLOOR_Y} {mid + 1} mekanismadditions:yellow_plastic")
    # The outer ring.
    for a, b in ((lo, lo + gap - 1), (hi - gap + 1, hi)):
        out.append(f"fill {a} {FLOOR_Y} {lo} {b} {FLOOR_Y} {hi} mekanismadditions:black_plastic")
        out.append(f"fill {lo} {FLOOR_Y} {a} {hi} {FLOOR_Y} {b} mekanismadditions:black_plastic")
    return out


# ---- the road ride -----------------------------------------------------------------------------
# Two lanes of plastic road east of the ring path, one each way, between glass walls, from a
# platform opposite Hall 2's east door to one south of Hall 4's. World x and z.
RIDE_X = (94, 104)
RIDE_SOUTH, RIDE_NORTH = (95, 98), (100, 103)  # the lanes, by the way they go
RIDE_Z = (-55, 106)  # the road: 18 colours, 9 blocks each
RIDE_ENDS = (-75, 126)  # the platforms' far ends; a hay wall stands past each
RIDE_DOORS = ((-62, -59), (116, 119))  # the gaps in the west wall, one a platform
RIDE_COLOURS = ["red", "dark_red", "orange", "yellow", "lime", "green", "cyan", "aqua", "light_blue",
                "blue", "purple", "magenta", "pink", "brown", "white", "light_gray", "gray", "black"]


def ride_commands():
    """The road ride. A road pushes along the way you walk at about 47 blocks a second, and south
    when you stand still, so the first lane goes south; past the road's end plain plastic stops
    a rider within six blocks (26 in the air), and a hay wall whoever jumps."""
    (x0, x1), (z0, z1), (e0, e1) = RIDE_X, RIDE_Z, RIDE_ENDS
    y, p = FLOOR_Y, "mekanismadditions:"
    out = [f"fill {x0} {y} {e0} {x1} {y} {e1} {p}light_gray_plastic"]
    for i, colour in enumerate(RIDE_COLOURS):
        a = z0 + 9 * i
        for lane in (RIDE_SOUTH, RIDE_NORTH):
            out.append(f"fill {lane[0]} {y} {a} {lane[1]} {y} {a + 8} {p}{colour}_plastic_road")
    assert z0 + 9 * len(RIDE_COLOURS) - 1 == z1
    # Walls: a glowing kerb under three blocks of glass; between the lanes only along the road.
    for x, a, b in ((x0, e0, e1), (x1, e0, e1), (RIDE_SOUTH[1] + 1, z0, z1)):
        out.append(f"fill {x} {y} {a} {x} {y} {b} {p}aqua_plastic_glow")
        out.append(f"fill {x} {y + 1} {a} {x} {y + 3} {b} minecraft:glass")
    for z in (e0 - 1, e1 + 1):
        out.append(f"fill {x0} {y} {z} {x1} {y} {z} {p}aqua_plastic_glow")
        out.append(f"fill {x0} {y + 1} {z} {x1} {y + 4} {z} minecraft:hay_block")
    for a, b in RIDE_DOORS:
        out.append(f"fill {x0} {y + 1} {a} {x0} {y + 3} {b} minecraft:air")
    # The way in from the ring path, and the south platform's way back to it.
    out.append(f"fill 92 {y} {RIDE_DOORS[0][0]} {x0 - 1} {y} {RIDE_DOORS[0][1]} {p}yellow_plastic")
    out.append(f"fill 90 {y} 92 91 {y} {RIDE_DOORS[1][1]} {p}yellow_plastic")
    out.append(f"fill 92 {y} {RIDE_DOORS[1][0]} {x0 - 1} {y} {RIDE_DOORS[1][1]} {p}yellow_plastic")
    # Its name over the west wall by the north door, read from the ring path (looking east: left
    # to right is north to south).
    cols = text_columns("ROAD RIDE")
    first = (RIDE_DOORS[0][0] + RIDE_DOORS[0][1] + 1) // 2 - len(cols) // 2
    out.append(f"fill {x0} {y + 4} {first - 1} {x0} {y + 10} {first + len(cols)} {p}black_plastic")
    for c, col in enumerate(cols):
        r = 0
        while r < 5:
            if not col[r]:
                r += 1
                continue
            end = r
            while end + 1 < 5 and col[end + 1]:
                end += 1
            out.append(f"fill {x0} {y + 9 - end} {first + c} {x0} {y + 9 - r} {first + c} {p}aqua_plastic_glow")
            r = end + 1
    signs = [
        ((93, -63), 4, ["Plastic road", "ride: 162", "blocks south,", "162 back north"]),
        ((93, -58), 4, ["A road pushes", "you as you walk", "47 blocks a", "second"]),
        ((97, -57), 8, ["This lane goes", "south: walk on", "and hold", "forward"]),
        ((102, -57), 8, ["Arrivals from", "the south lane", "stop here", ""]),
        ((102, 109), 0, ["This lane goes", "north: walk on", "and keep hold", "of forward"]),
        ((97, 109), 0, ["Arrivals: plain", "plastic stops", "you", ""]),
    ]
    for (x, z), rot, lines in signs:
        assert all(len(s) <= 15 for s in lines), lines
        nbt = {"front_text": {"messages": lines, "color": "blue"}, "is_waxed": Byte(1)}
        out.append(f"setblock {x} {y + 1} {z} minecraft:oak_sign[rotation={rot}]{snbt(nbt)}")
    return out


# ---- the world ---------------------------------------------------------------------------------
def build_halls(only=None):
    import importlib
    built = {}
    for name in CELLS:
        if only and name not in only:
            continue
        try:
            module = importlib.import_module(f"halls.{name}")
        except ModuleNotFoundError as e:
            if e.name != f"halls.{name}":
                raise
            print(f"{name}: no halls/{name}.py yet, skipped")
            continue
        h = Hall(name)
        module.build(h)
        built[name] = h
    return built


def placements(built):
    """(template id, world x, y, z) for each hall, plaza first."""
    out = []
    for name in built:
        x, y, z = cell_origin(name)
        out.append((f"showcase:{name}", x, y - DEPTH, z))
    return out


def commands(built):
    """What build_world.ps1 sends the server once it is up, in order."""
    # The halls and the road round them.
    gap = CELL - HALL_SIZE
    lo = -(CELL + HALL_SIZE // 2) - gap
    hi = CELL + HALL_SIZE // 2 + gap - 1
    cmds = [
        "gamerule advance_time false",
        "gamerule advance_weather false",
        "gamerule spawn_mobs false",
        "gamerule spawn_monsters false",
        "gamerule spawn_phantoms false",
        "gamerule spawn_patrols false",
        "gamerule spawn_wandering_traders false",
        "gamerule keep_inventory true",
        "gamerule mob_griefing false",
        "gamerule tnt_explodes false",
        "gamerule fire_spread_radius_around_player 0",
        # The miner's command blocks (halls/logistics.py) would fill the chat.
        "gamerule command_block_output false",
        "time set 6000",
        "weather clear",
        f"forceload add {lo} {lo} {hi} {hi}",
        f"forceload add {hi + 1} {RIDE_ENDS[0] - 1} {RIDE_X[1]} {RIDE_ENDS[1] + 1}",
        f"forceload add {hi - 3} {hi + 1} {hi} {RIDE_ENDS[1] + 1}",
        "WAIT 20",
    ] + walkway_commands() + ride_commands()
    for tid, x, y, z in placements(built):
        cmds.append(f"place template {tid} {x} {y} {z}")
        cmds.append("WAIT 3")
    cmds += [f"setworldspawn {SPAWN[0]} {SPAWN[1]} {SPAWN[2]}", "gamerule respawn_radius 0"]
    # The baby mobs of halls/decoration.py are monsters, which peaceful refuses and removes. The
    # rules above keep others from spawning.
    cmds.append("difficulty easy")
    # What the halls can't hold in a template (balloons tied to world positions, the baby mobs).
    for name, h in built.items():
        ox, oy, oz = cell_origin(name)
        for make, positions in h.commands:
            cmds.append(make(*[(x + ox, y + oy, z + oz) for x, y, z in positions]))
    return cmds


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--out", default=os.path.join(REPO, "target/showcase"))
    p.add_argument("--check", action="store_true", help="build every hall, write nothing")
    p.add_argument("--only", nargs="*", help="just these halls")
    a = p.parse_args()
    built = build_halls(a.only)
    for name, h in built.items():
        print(f"{name}: {len(h.blocks)} blocks, {len(h.entities)} entities")
    if a.check:
        return
    structures = os.path.join(a.out, "generated/showcase/structures")
    os.makedirs(structures, exist_ok=True)
    for name, h in built.items():
        write_nbt(os.path.join(structures, f"{name}.nbt"), h.template())
        for extra, part in h.extra.items():
            write_nbt(os.path.join(structures, f"{extra}.nbt"), part.template())
    with open(os.path.join(a.out, "commands.txt"), "w") as f:
        f.write("\n".join(commands(built)) + "\n")
    with open(os.path.join(a.out, "halls.txt"), "w") as f:
        for name in built:
            x, _, z = cell_origin(name)
            f.write(f"{name} {x} {z}\n")
    with open(os.path.join(a.out, "flat.json"), "w") as f:
        json.dump(FLAT, f, separators=(",", ":"))
    print(f"wrote {len(built)} structures, commands.txt and flat.json under {a.out}")


if __name__ == "__main__":
    main()
