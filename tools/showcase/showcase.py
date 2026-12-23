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
    DATA_VERSION, Byte, ByteArray, Double, Float, Int, IntArray, IntList, Long, Short, arms, be, chemicals, item, write_nbt,
)

__all__ = [
    "Byte", "ByteArray", "Double", "Float", "Int", "IntArray", "IntList", "Long", "Short", "arms", "be", "chemicals", "item",
    "Hall", "rel_dir", "side_config", "upgrade", "SPEED", "ENERGY", "fluids", "DIRS",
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
CELL = 64
HALL_SIZE = 56  # x and z: each hall fits a 56x56 cell, 8 blocks of walkway between cells.
SPAWN = (0, FLOOR_Y + 1, 0)

# Hall name -> grid cell (east, south) around the plaza at (0, 0).
CELLS = {
    "plaza": (0, 0),
    "ore_processing": (0, -1),
    "energy": (1, -1),
    "chemicals": (1, 0),
    "fluids": (1, 1),
    "multiblocks": (0, 1),
    "logistics": (-1, 1),
    "decoration": (-1, 0),
    "gear": (-1, -1),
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
        self.blocks[(x, y, z)] = (block, dict(props or {}), nbt)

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
    plastic, and its title on a glowing sign at the middle of each edge, facing in. Exhibits
    stay inside x, z = 2..53."""
    accent = accent or ACCENTS[h.name]
    h.fill((0, 0, 0), (HALL_SIZE - 1, 0, HALL_SIZE - 1), "minecraft:polished_andesite")
    for i in range(HALL_SIZE):
        for p in ((i, 0, 0), (i, 0, HALL_SIZE - 1), (0, 0, i), (HALL_SIZE - 1, 0, i)):
            h.set(p, f"mekanismadditions:{accent}_slick_plastic")
    title = TITLES[h.name]
    m = HALL_SIZE // 2
    for pos, facing in (((m, 1, 0), "south"), ((m, 1, HALL_SIZE - 1), "north"), ((0, 1, m), "east"), ((HALL_SIZE - 1, 1, m), "west")):
        h.set(pos, f"mekanismadditions:{accent}_plastic_glow")
        dx, _, dz = DIRS[facing]
        h.sign((pos[0] + dx, 2, pos[2] + dz), [title[0], title[1], "", "Mekanism"], facing=facing, color="white", glow=True, wood="dark_oak")
        h.set((pos[0], 2, pos[2]), f"mekanismadditions:{accent}_plastic_glow")


def walkway_commands():
    """`fill` commands for the plastic roads in the gaps between the cells (a # grid)."""
    lo, hi = -(CELL + HALL_SIZE // 2) - 8, CELL + HALL_SIZE // 2 + 7
    out = []
    for c in (-1, 0):
        a = c * CELL + HALL_SIZE // 2  # first block of the gap east/south of cell c
        b = a + (CELL - HALL_SIZE) - 1
        mid = (a + b) // 2
        out.append(f"fill {a} {FLOOR_Y} {lo} {b} {FLOOR_Y} {hi} mekanismadditions:black_plastic_road")
        out.append(f"fill {lo} {FLOOR_Y} {a} {hi} {FLOOR_Y} {b} mekanismadditions:black_plastic_road")
        out.append(f"fill {mid} {FLOOR_Y} {lo} {mid} {FLOOR_Y} {hi} mekanismadditions:yellow_plastic_road")
        out.append(f"fill {lo} {FLOOR_Y} {mid} {hi} {FLOOR_Y} {mid} mekanismadditions:yellow_plastic_road")
    # The outer ring.
    for a, b in ((lo, lo + 7), (hi - 7, hi)):
        out.append(f"fill {a} {FLOOR_Y} {lo} {b} {FLOOR_Y} {hi} mekanismadditions:black_plastic_road")
        out.append(f"fill {lo} {FLOOR_Y} {a} {hi} {FLOOR_Y} {b} mekanismadditions:black_plastic_road")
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
    # The halls and the road round them: 14x14 chunks.
    lo = -(CELL + HALL_SIZE // 2) - 8
    hi = CELL + HALL_SIZE // 2 + 7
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
        "time set 6000",
        "weather clear",
        f"forceload add {lo} {lo} {hi} {hi}",
        "WAIT 20",
    ] + walkway_commands()
    for tid, x, y, z in placements(built):
        cmds.append(f"place template {tid} {x} {y} {z}")
        cmds.append("WAIT 3")
    cmds += [f"setworldspawn {SPAWN[0]} {SPAWN[1]} {SPAWN[2]}", "gamerule respawn_radius 0"]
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
