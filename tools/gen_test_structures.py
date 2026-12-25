#!/usr/bin/env python3
"""Writes the game test structures (vanilla structure template NBT, gzipped) into
data/mekanism/structure/test/. Each one is a small setup the matching test in
src/game_tests.rs checks after its setup ticks (docs/E2E.md). Run it after changing a layout;
the files are committed.

A block is (pos, block id, properties, block entity data). Block entity data uses the save
format Horizon reads for mod block entities: `Items` as vanilla containers write it (Slot,
id, count, components), every other key the mod's own data (`energy`, `chemicals`, ...).
"""
import gzip
import json
import os
import struct

DATA_VERSION = 5141  # horizon_core::version::DATA_VERSION for 26.4.1
OUT = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "data/mekanism/structure/test")

# ---- a minimal NBT writer ------------------------------------------------------------------
class Byte(int): pass
class Int(int): pass
class Long(int): pass
class IntList(list): pass
class ByteArray(list): pass
# For entities (tools/showcase/): rotations, positions and hanging entities' block_pos.
class Short(int): pass
class Float(float): pass
class Double(float): pass
class IntArray(list): pass
class LongArray(list): pass  # in commands only (tools/showcase/), never written to a template


def _str(s):
    b = s.encode("utf-8")
    return struct.pack(">H", len(b)) + b


def _tag_id(v):
    if isinstance(v, Byte): return 1
    if isinstance(v, Short): return 2
    if isinstance(v, Float): return 5
    if isinstance(v, (Double, float)): return 6
    if isinstance(v, ByteArray): return 7
    if isinstance(v, IntArray): return 11
    if isinstance(v, Long): return 4
    if isinstance(v, (Int, int)) and not isinstance(v, bool): return 3
    if isinstance(v, str): return 8
    if isinstance(v, (list, IntList)): return 9
    if isinstance(v, dict): return 10
    raise TypeError(v)


def _payload(v):
    t = _tag_id(v)
    if t == 1: return struct.pack(">b", v)
    if t == 2: return struct.pack(">h", v)
    if t == 5: return struct.pack(">f", v)
    if t == 6: return struct.pack(">d", v)
    if t == 11: return struct.pack(">i", len(v)) + b"".join(struct.pack(">i", x) for x in v)
    if t == 3: return struct.pack(">i", v)
    if t == 4: return struct.pack(">q", v)
    if t == 7: return struct.pack(">i", len(v)) + bytes(b & 0xFF for b in v)
    if t == 8: return _str(v)
    if t == 9:
        inner = _tag_id(v[0]) if v else 0
        if isinstance(v, IntList): inner = 3
        return struct.pack(">bi", inner, len(v)) + b"".join(_payload(x) for x in v)
    if t == 10:
        return b"".join(struct.pack(">b", _tag_id(x)) + _str(k) + _payload(x) for k, x in v.items()) + b"\x00"


def write_nbt(path, root):
    data = b"\x0a" + _str("") + _payload(root)
    with open(path, "wb") as f:
        # mtime 0: the same layout always writes the same bytes.
        with gzip.GzipFile(fileobj=f, mode="wb", mtime=0) as g:
            g.write(data)


# ---- layouts -------------------------------------------------------------------------------
def item(slot, id, count=1, components=None):
    s = {"Slot": Byte(slot), "id": id, "count": Int(count)}
    if components:
        s["components"] = components
    return s


def be(id, items=(), **extra):
    d = {"id": id, "Items": list(items)}
    d.update(extra)
    return d


def chemicals(*pairs):
    return [{"id": c, "amount": Long(a)} for c, a in pairs]


CUBE = ((0, 0, 0), "mekanism:creative_energy_cube", {"facing": "east"}, be("mekanism:creative_energy_cube"))


def powered(machine, items, **extra):
    """A creative energy cube facing east into the machine at (1, 0, 0)."""
    return [CUBE, ((1, 0, 0), f"mekanism:{machine}", {"facing": "north"}, be(f"mekanism:{machine}", items, **extra))]


SPEED = {"mekanism:upgrade_type": "mekanism:speed"}


def arms(**modes):
    """A transmitter's `connections` (down, up, north, south, west, east): 0 normal, 1 push,
    2 pull, 3 none."""
    return [Byte(modes.get(s, 0)) for s in ("down", "up", "north", "south", "west", "east")]

STRUCTURES = {
    # A digital miner facing north with its bounding blocks (x 2-4, y 1-2, z 0-2), idle, in
    # inverse mode with dirt as its replacement: a hopper on the top port, a pulling transporter
    # and chest at the back port, a cube at the east power port, a comparator reading the west.
    "miner_ports": [
        ((3, 1, 1), "mekanism:digital_miner", {"facing": "north"}, be(
            "mekanism:digital_miner", [item(0, "minecraft:cobblestone", 5)],
            energy=Long(0), inverse=Int(1), inverse_replace="minecraft:dirt")),
        *[((x, y, z), "mekanism:bounding_block", {}, None)
          for x in (2, 3, 4) for y in (1, 2) for z in (0, 1, 2) if (x, y, z) != (3, 1, 1)],
        ((3, 3, 1), "minecraft:hopper", {"facing": "down"}, {"id": "minecraft:hopper", "Items": [
            item(0, "minecraft:gravel"), item(1, "minecraft:dirt", 2)]}),
        ((3, 2, 3), "mekanism:basic_logistical_transporter", {}, be("mekanism:basic_logistical_transporter", connections=ByteArray(arms(north=2)))),
        ((3, 2, 4), "minecraft:chest", {"facing": "south"}, {"id": "minecraft:chest", "Items": []}),
        ((5, 1, 1), "mekanism:creative_energy_cube", {"facing": "west"}, be("mekanism:creative_energy_cube")),
        ((1, 0, 1), "minecraft:stone", {}, None),
        ((1, 1, 1), "minecraft:comparator", {"facing": "east"}, {"id": "minecraft:comparator", "OutputSignal": Int(0)}),
    ],
    # A miner with a `#c:ores` filter over one of Mekanism's own ores.
    "miner_ore_tag": [
        ((3, 1, 1), "mekanism:digital_miner", {"facing": "north"}, be(
            "mekanism:digital_miner", radius=Int(2), min_y=Int(-64), max_y=Int(319), running=Byte(1), search=Int(1),
            miner_filters=[{"type": Byte(1), "item": "", "text": "c:ores", "replace": "", "requires": Byte(0), "enabled": Byte(1)}])),
        *[((x, y, z), "mekanism:bounding_block", {}, None)
          for x in (2, 3, 4) for y in (1, 2) for z in (0, 1, 2) if (x, y, z) != (3, 1, 1)],
        ((5, 1, 1), "mekanism:creative_energy_cube", {"facing": "west"}, be("mekanism:creative_energy_cube")),
        ((1, 0, 1), "mekanism:osmium_ore", {}, None),
    ],
    # The nine basic machines, each with one recipe's input (src/machine.rs slot layouts).
    "enrichment_chamber": powered("enrichment_chamber", [item(0, "minecraft:iron_ore")]),
    "crusher": powered("crusher", [item(0, "mekanism:ingot_osmium")]),
    "energized_smelter": powered("energized_smelter", [item(0, "minecraft:cobblestone")]),
    "metallurgic_infuser": powered("metallurgic_infuser", [item(0, "minecraft:iron_ingot"), item(1, "minecraft:coal", 4)]),
    "osmium_compressor": powered("osmium_compressor", [item(0, "mekanism:dust_refined_obsidian"), item(1, "mekanism:ingot_osmium", 2)]),
    "combiner": powered("combiner", [item(0, "minecraft:raw_iron", 8), item(1, "minecraft:cobbled_deepslate")]),
    "purification_chamber": powered("purification_chamber", [item(0, "minecraft:iron_ore"), item(1, "minecraft:flint", 32)]),
    "chemical_injection_chamber": powered("chemical_injection_chamber", [item(0, "minecraft:iron_ore")], chemicals=chemicals(("mekanism:hydrogen_chloride", 210))),
    "precision_sawmill": powered("precision_sawmill", [item(0, "minecraft:oak_log")]),
    # The fluid item slots (src/chem_fluid_slots.rs): a water bucket emptied by the washer and
    # the separator, an empty one filled by a condensentrating rotary condensentrator.
    "washer_fluid_slot": powered("chemical_washer", [item(4, "minecraft:water_bucket")]),
    "separator_fluid_slot": powered("electrolytic_separator", [item(5, "minecraft:water_bucket")]),
    "rotary_fluid_slot": powered("rotary_condensentrator", [item(4, "minecraft:bucket")], fluids=[{"Fluid": "minecraft:water", "Amount": Int(5000)}]),
    # A basic smelting factory: three processes, inputs 0-2, outputs 3-5.
    "basic_smelting_factory": powered("basic_smelting_factory", [item(i, "minecraft:cobblestone") for i in range(3)]),
    # A basic enriching factory with auto-sort on and 8 ores in input 1 only (upgrades in 7):
    # sorting spreads them 3/3/2 over the three processes.
    "factory_auto_sort": powered(
        "basic_enriching_factory",
        [item(1, "minecraft:iron_ore", 8), item(7, "mekanism:upgrade", 8, SPEED)],
        sorting=Byte(1),
    ),
    # Redstone control (src/redstone.rs): a chamber set to HIGH waits without a signal and runs
    # with a redstone block on top; one set to LOW (inverted) stops under it.
    "redstone_high_unpowered": powered("enrichment_chamber", [item(0, "minecraft:iron_ore")], redstone_control="high"),
    "redstone_high_powered": powered("enrichment_chamber", [item(0, "minecraft:iron_ore")], redstone_control="high")
    + [((1, 1, 0), "minecraft:redstone_block", {}, None)],
    "redstone_low_powered": powered("enrichment_chamber", [item(0, "minecraft:iron_ore")], redstone_control="low")
    + [((1, 1, 0), "minecraft:redstone_block", {}, None)],
    # A QIO redstone adapter of an older world, its target a real item.
    "redstone_adapter_old": [((0, 0, 0), "mekanism:qio_redstone_adapter", {}, be("mekanism:qio_redstone_adapter", [item(1, "minecraft:dirt")]))],
    # A QIO dashboard from before its crafting windows floated: window 2 was shown, 1 and 3 stored
    # after it; the list's slots held copies.
    "qio_dashboard_old": [((0, 0, 0), "mekanism:qio_dashboard", {}, be("mekanism:qio_dashboard", [item(2, "minecraft:stone", 64), item(51, "minecraft:dirt", 2), item(56, "minecraft:stick"), item(57, "minecraft:cobblestone", 3), item(74, "minecraft:gravel", 4)], view=[], craft_window=Int(1)))],
    # An experience containment upgrade: the smelter counts the recipe it finishes.
    "xp_containment": powered("energized_smelter", [item(0, "minecraft:cobblestone"), item(3, "mekanism:upgrade", 1, {"mekanism:upgrade_type": "mekanism:xp_containment"})]),
    # Eight speed upgrades: 20 ticks an operation instead of 200.
    "speed_upgrade": powered("enrichment_chamber", [item(0, "minecraft:iron_ore", 8), item(3, "mekanism:upgrade", 8, SPEED)]),
    # Eight speed upgrades just put in (src/upgrade_install.rs: none installed yet): they count
    # after 20 ticks (`TileComponentUpgrade`).
    "upgrade_install": powered("enrichment_chamber", [item(3, "mekanism:upgrade", 8, SPEED)],
                               upgrades={"installed": {}, "ticks": Int(0), "sends": Int(0)}),
    # Eight energy upgrades (1 J a tick instead of 5) and 200 J, no power: one whole operation.
    "energy_upgrade": [((1, 0, 0), "mekanism:enrichment_chamber", {"facing": "north"}, be("mekanism:enrichment_chamber", [
        item(0, "minecraft:iron_ore"), item(3, "mekanism:upgrade", 8, {"mekanism:upgrade_type": "mekanism:energy"}),
    ], energy=Int(200)))],
    # Generators: open sky (the test sets the time to noon), lava beside the heat generator.
    "solar_generator": [((0, 0, 0), "mekanismgenerators:solar_generator", {"facing": "north"}, be("mekanismgenerators:solar_generator"))],
    # A floor with room above for the baby mobs and a balloon.
    "additions_entities": [((x, 0, z), "minecraft:stone", {}, None) for x in range(3) for z in range(3)],
    "advanced_solar_generator": [((0, 0, 0), "mekanismgenerators:advanced_solar_generator", {"facing": "north"}, be("mekanismgenerators:advanced_solar_generator"))],
    "heat_generator": [
        ((0, 0, 0), "minecraft:lava", {"level": "0"}, None),
        ((1, 0, 0), "mekanismgenerators:heat_generator", {"facing": "north"}, be("mekanismgenerators:heat_generator")),
        ((2, 0, 0), "minecraft:lava", {"level": "0"}, None),
    ],
    # A creative cube feeding a resistive heater: through its left side (facing north), and not
    # through its front (facing west).
    "resistive_heater_side": [CUBE, ((1, 0, 0), "mekanism:resistive_heater", {"facing": "north"}, be("mekanism:resistive_heater"))],
    "resistive_heater_front": [CUBE, ((1, 0, 0), "mekanism:resistive_heater", {"facing": "west"}, be("mekanism:resistive_heater"))],
    # A heater at 10,000 FE a tick, two conductors, and a heat generator standing on the second.
    "heat_conductor_line": [
        CUBE,
        ((1, 0, 0), "mekanism:resistive_heater", {"facing": "north"}, be("mekanism:resistive_heater", usage=Int(10000))),
        ((2, 0, 0), "mekanism:basic_thermodynamic_conductor", {}, be("mekanism:basic_thermodynamic_conductor")),
        ((3, 0, 0), "mekanism:basic_thermodynamic_conductor", {}, be("mekanism:basic_thermodynamic_conductor")),
        ((3, 1, 0), "mekanismgenerators:heat_generator", {"facing": "north"}, be("mekanismgenerators:heat_generator")),
    ],
    # An empty basic energy cube charged by the creative one.
    "energy_cube_charges": [CUBE, ((1, 0, 0), "mekanism:basic_energy_cube", {"facing": "east"}, be("mekanism:basic_energy_cube"))],
    # A charged basic energy cube running an enrichment chamber.
    "energy_cube_discharges": [
        ((0, 0, 0), "mekanism:basic_energy_cube", {"facing": "east"}, be("mekanism:basic_energy_cube", energy=Int(1_000_000))),
        ((1, 0, 0), "mekanism:enrichment_chamber", {"facing": "north"}, be("mekanism:enrichment_chamber", [item(0, "minecraft:iron_ore")])),
    ],
    # The modification station (src/station.rs; slots: module 0, item 1, energy 2), powered by
    # the cube: one excavation escalation unit into a bare Meka-Tool.
    "station_install": powered("modification_station", [
        item(0, "mekanism:module", 1, {"mekanism:module_type": "mekanism:excavation_escalation_unit"}),
        item(1, "mekanism:meka_tool"),
    ], energy=Long(0), progress=Int(0)),
    # A silk touch unit into a charged Meka-Tool that already holds modules, written as the
    # showcase world writes it (tools/showcase/halls/gear.py `modules`).
    "station_install_charged": powered("modification_station", [
        item(0, "mekanism:module", 1, {"mekanism:module_type": "mekanism:silk_touch_unit"}),
        item(1, "mekanism:meka_tool", 1, {
            "mekanism:module_container": {"modules": [
                {"type": "mekanism:energy_unit", "amount": Int(8), "enabled": Byte(1)},
                {"type": "mekanism:excavation_escalation_unit", "amount": Int(4), "enabled": Byte(1)},
            ]},
            "mekanism:energy": Long(2_500 * 256),
        }),
    ], energy=Long(0), progress=Int(0)),
    # An energy unit (as its recipe makes it) into a bare MekaSuit bodyarmor.
    "station_install_energy_unit": powered("modification_station", [
        item(0, "mekanism:module", 1, {"mekanism:module_type": "mekanism:energy_unit", "minecraft:rarity": "uncommon"}),
        item(1, "mekanism:mekasuit_bodyarmor"),
    ], energy=Long(0), progress=Int(0)),
}


def shell(size, casing, inner=None):
    """A hollow cuboid of `casing` with `inner` inside (one block id, or {pos: id}, else air):
    a multiblock's smallest form."""
    sx, sy, sz = size
    out = []
    for x in range(sx):
        for y in range(sy):
            for z in range(sz):
                edge = x in (0, sx - 1) or y in (0, sy - 1) or z in (0, sz - 1)
                if edge:
                    out.append(((x, y, z), casing, {}, None))
                elif isinstance(inner, dict):
                    if (x, y, z) in inner:
                        out.append(((x, y, z), inner[(x, y, z)], {}, None))
                elif inner:
                    out.append(((x, y, z), inner, {}, None))
    return out


# Systems: transmitters between two blocks, and multiblocks that must form.
STRUCTURES.update({
    # Creative cube -> two basic universal cables -> enrichment chamber.
    "universal_cable": [
        CUBE,
        ((1, 0, 0), "mekanism:basic_universal_cable", {}, be("mekanism:basic_universal_cable")),
        ((2, 0, 0), "mekanism:basic_universal_cable", {}, be("mekanism:basic_universal_cable")),
        ((3, 0, 0), "mekanism:enrichment_chamber", {"facing": "north"}, be("mekanism:enrichment_chamber", [item(0, "minecraft:iron_ore")])),
    ],
    # An active fluid tank outputs downwards: water tank -> mechanical pipe -> empty tank.
    "mechanical_pipe": [
        ((0, 2, 0), "mekanism:basic_fluid_tank", {"active": "true"}, be("mekanism:basic_fluid_tank", fluids=[{"Fluid": "minecraft:water", "Amount": Int(8000)}])),
        ((0, 1, 0), "mekanism:basic_mechanical_pipe", {}, be("mekanism:basic_mechanical_pipe")),
        ((0, 0, 0), "mekanism:basic_fluid_tank", {}, be("mekanism:basic_fluid_tank")),
    ],
    # A fluid tank fills the empty bucket in its input slot and moves it to the output.
    "fluid_tank_bucket": [
        ((0, 0, 0), "mekanism:basic_fluid_tank", {}, be("mekanism:basic_fluid_tank", [item(0, "minecraft:bucket")], fluids=[{"Fluid": "minecraft:water", "Amount": Int(8000)}])),
    ],
    # A fluid tank item holding water is a fluid container (src/fluid_tank_item.rs): an empty tank
    # drains it from its input slot.
    "fluid_tank_item": [
        ((0, 0, 0), "mekanism:basic_fluid_tank", {}, be("mekanism:basic_fluid_tank", [
            item(0, "mekanism:basic_fluid_tank", 1, {"mekanism:saved_data": {"fluids": [{"Fluid": "minecraft:water", "Amount": Int(3000)}]}}),
        ])),
    ],
    # A chemical tank item holding hydrogen empties into the tank from its filling slot
    # (src/item_chemicals.rs).
    "chemical_tank_item": [
        ((0, 0, 0), "mekanism:basic_chemical_tank", {"facing": "east"}, be("mekanism:basic_chemical_tank", [
            item(1, "mekanism:basic_chemical_tank", 1, {"mekanism:saved_data": {"chemicals": chemicals(("mekanism:hydrogen", 3000))}}),
        ])),
    ],
    # A chemical tank outputs from its front: hydrogen tank facing east -> tube -> empty tank.
    "pressurized_tube": [
        ((0, 0, 0), "mekanism:basic_chemical_tank", {"facing": "east"}, be("mekanism:basic_chemical_tank", chemicals=chemicals(("mekanism:hydrogen", 8000)))),
        ((1, 0, 0), "mekanism:basic_pressurized_tube", {}, be("mekanism:basic_pressurized_tube")),
        ((2, 0, 0), "mekanism:basic_chemical_tank", {"facing": "east"}, be("mekanism:basic_chemical_tank")),
    ],
    # Networks (src/networks.rs): a line of ten basic cables shares one 80,000 J buffer, so the
    # far cube fills at the first cable's 8,000 J a tick, not hop by hop.
    "cable_network": [CUBE]
    + [((x, 0, 0), "mekanism:basic_universal_cable", {}, be("mekanism:basic_universal_cable")) for x in range(1, 11)]
    + [((11, 0, 0), "mekanism:ultimate_energy_cube", {"facing": "east"}, be("mekanism:ultimate_energy_cube"))],
    # A cable side set to none cuts the line; a push side facing the cube takes nothing from it.
    "cable_none_side": [
        CUBE,
        ((1, 0, 0), "mekanism:basic_universal_cable", {}, be("mekanism:basic_universal_cable", connections=ByteArray(arms(east=3)))),
        ((2, 0, 0), "mekanism:basic_universal_cable", {}, be("mekanism:basic_universal_cable")),
        ((3, 0, 0), "mekanism:basic_energy_cube", {"facing": "east"}, be("mekanism:basic_energy_cube")),
    ],
    "cable_push_side": [
        CUBE,
        ((1, 0, 0), "mekanism:basic_universal_cable", {}, be("mekanism:basic_universal_cable", connections=ByteArray(arms(west=1)))),
        ((2, 0, 0), "mekanism:basic_energy_cube", {"facing": "east"}, be("mekanism:basic_energy_cube")),
    ],
    # A pipe's pull side drains an idle water tank; the line fills the tank at the far end.
    "pipe_pull": [
        ((0, 0, 0), "mekanism:basic_fluid_tank", {}, be("mekanism:basic_fluid_tank", fluids=[{"Fluid": "minecraft:water", "Amount": Int(8000)}])),
        ((1, 0, 0), "mekanism:basic_mechanical_pipe", {}, be("mekanism:basic_mechanical_pipe", connections=ByteArray(arms(west=2)))),
        ((2, 0, 0), "mekanism:basic_mechanical_pipe", {}, be("mekanism:basic_mechanical_pipe")),
        ((3, 0, 0), "mekanism:basic_fluid_tank", {}, be("mekanism:basic_fluid_tank")),
    ],
    # A smelter with items it can't smelt and some energy, for `/setblock ... destroy`.
    "setblock_destroy": [
        ((0, 0, 0), "mekanism:energized_smelter", {"facing": "north"}, be("mekanism:energized_smelter", [item(0, "minecraft:dirt", 7)], energy=Int(1000))),
    ],
    # Glow panels on the side of a stone and under another.
    "glow_panel_support": [
        ((0, 1, 0), "minecraft:stone", {}, None),
        ((1, 1, 0), "mekanismadditions:red_glow_panel", {"facing": "east"}, None),
        ((2, 1, 0), "minecraft:stone", {}, None),
        ((2, 0, 0), "mekanismadditions:red_glow_panel", {"facing": "down"}, None),
    ],
    # A hopper pushes into a logistical transporter, which carries the items into a chest.
    "logistical_transporter": [
        ((0, 0, 0), "minecraft:hopper", {"facing": "east"}, {"id": "minecraft:hopper", "Items": [item(0, "minecraft:cobblestone", 4)]}),
        ((1, 0, 0), "mekanism:basic_logistical_transporter", {}, be("mekanism:basic_logistical_transporter")),
        ((2, 0, 0), "minecraft:chest", {"facing": "west"}, {"id": "minecraft:chest", "Items": []}),
    ],
    # The same over 24 transporters: past every open side next to air on the way.
    "transporter_long_line": [
        ((0, 0, 0), "minecraft:hopper", {"facing": "east"}, {"id": "minecraft:hopper", "Items": [item(0, "minecraft:cobblestone", 4)]}),
        *[((x, 0, 0), "mekanism:ultimate_logistical_transporter", {}, be("mekanism:ultimate_logistical_transporter")) for x in range(1, 25)],
        ((25, 0, 0), "minecraft:chest", {"facing": "west"}, {"id": "minecraft:chest", "Items": []}),
    ],
    "dynamic_tank": shell((3, 3, 3), "mekanism:dynamic_tank"),
    # Items in a casing that isn't the lowest corner, as worlds before 0.5.0 have them.
    "dynamic_tank_slots": [
        (p, b, s, be(b, [item(0, "minecraft:water_bucket", 1)]) if p == (2, 0, 0) else be(b) if p == (0, 0, 0) else d)
        for p, b, s, d in shell((3, 3, 3), "mekanism:dynamic_tank")
    ],
    "induction_matrix_slots": [
        (p, b, s, be(b, [item(0, "minecraft:cobblestone", 5)]) if p == (3, 0, 0) else be(b) if p in ((0, 0, 0), (0, 0, 1)) else d)
        for p, b, s, d in shell((4, 3, 3), "mekanism:induction_casing", {(1, 1, 1): "mekanism:basic_induction_cell", (2, 1, 1): "mekanism:basic_induction_provider"})
    ],
    # A sorter saved with twelve filter rows: cobblestone in the first filter slot, gravel by tag
    # in the last. Both go on; dirt stays.
    "sorter_legacy_filters": [
        ((0, 0, 0), "minecraft:chest", {"facing": "north"}, {"id": "minecraft:chest", "Items": [item(0, "minecraft:dirt", 5), item(1, "minecraft:cobblestone", 7)]}),
        ((1, 0, 0), "mekanism:logistical_sorter", {"facing": "east"},
         be("mekanism:logistical_sorter", [item(0, "minecraft:cobblestone")], filter_colors=ByteArray([255] * 12), size_min=ByteArray([0] * 12), size_max=ByteArray([4] + [0] * 11))),
        ((2, 0, 0), "minecraft:chest", {"facing": "north"}, {"id": "minecraft:chest", "Items": []}),
    ],
    # Fourteen filters, more than the twelve there used to be: only the last names the gravel;
    # the one naming dirt is off, and so is the exact sword's match for a damaged one.
    "sorter_filter_list": [
        ((0, 0, 0), "minecraft:chest", {"facing": "north"}, {"id": "minecraft:chest", "Items": [
            item(0, "minecraft:dirt", 5), item(1, "minecraft:gravel", 7), item(2, "minecraft:iron_sword", 1, {"minecraft:damage": Int(5)}),
            item(3, "minecraft:iron_axe", 1, {"minecraft:damage": Int(5)}), item(4, "minecraft:iron_pickaxe", 1, {"minecraft:damage": Int(5)})]}),
        ((1, 0, 0), "mekanism:logistical_sorter", {"facing": "east"},
         be("mekanism:logistical_sorter", sorter_filters=[
             {"type": Byte(0), "item": '{id:"minecraft:dirt",count:1}', "text": "", "enabled": Byte(0)},
             {"type": Byte(0), "item": '{id:"minecraft:iron_sword",count:1}', "text": "", "enabled": Byte(1)},
             {"type": Byte(0), "item": '{id:"minecraft:iron_axe",count:1}', "text": "", "enabled": Byte(1), "fuzzy": Byte(1)},
             {"type": Byte(0), "item": '{id:"minecraft:iron_pickaxe",count:1,components:{"minecraft:damage":5}}', "text": "", "enabled": Byte(1)},
             *({"type": Byte(1), "item": "", "text": f"c:nothing_{i}", "enabled": Byte(1)} for i in range(9)),
             {"type": Byte(0), "item": '{id:"minecraft:gravel",count:1}', "text": "", "enabled": Byte(1), "size": Byte(1), "min": Int(2), "max": Int(5)},
         ])),
        ((2, 0, 0), "minecraft:chest", {"facing": "north"}, {"id": "minecraft:chest", "Items": []}),
    ],
    # A matrix forms only with a cell and a provider inside (`MatrixValidator.postcheck`).
    "induction_matrix": shell((4, 3, 3), "mekanism:induction_casing", {(1, 1, 1): "mekanism:basic_induction_cell", (2, 1, 1): "mekanism:basic_induction_provider"}),
    # 5 GJ (past 2^32 J) in an ultimate cell, kept in the lowest corner (`matrix_energy`), with
    # an induction port in the north wall. They and the cell carry block entity data, so the structure places
    # their block entities.
    "induction_matrix_64_bit": [
        (p, "mekanism:induction_port" if p == (1, 1, 0) else b, s,
         be("mekanism:induction_casing", matrix_energy=Long(5_000_000_000)) if p == (0, 0, 0)
         else be("mekanism:induction_port") if p == (1, 1, 0) else be(b) if p == (1, 1, 1) else d)
        for p, b, s, d in shell((4, 3, 3), "mekanism:induction_casing",
                                {(1, 1, 1): "mekanism:ultimate_induction_cell", (2, 1, 1): "mekanism:basic_induction_provider"})
    ],
    # A reactor needs a fuel column under one control rod.
    "fission_reactor": shell((3, 4, 3), "mekanismgenerators:fission_reactor_casing", {(1, 1, 1): "mekanismgenerators:fission_fuel_assembly", (1, 2, 1): "mekanismgenerators:control_rod_assembly"}),
    # The smallest turbine, full of steam (`turbine`), one rotor with two blades: it runs, and
    # its rotor is told how fast to turn (`RenderTurbineRotor`).
    "industrial_turbine": [
        (p, "mekanismgenerators:turbine_vent" if p == (2, 3, 0) else b, s,
         be("mekanism:turbine_casing", turbine={"steam": Long(1_600_000)}) if p == (0, 0, 0)
         else be("mekanism:turbine_vent") if p == (2, 3, 0)
         else be("mekanism:turbine_rotor", blades=Int(2)) if p == (2, 1, 2) else d)
        for p, b, s, d in shell((5, 5, 5), "mekanismgenerators:turbine_casing", {
            (2, 1, 2): "mekanismgenerators:turbine_rotor",
            (2, 2, 2): "mekanismgenerators:rotational_complex",
            (2, 3, 2): "mekanismgenerators:electromagnetic_coil",
            **{(x, 2, z): "mekanism:pressure_disperser" for x in (1, 2, 3) for z in (1, 2, 3) if (x, z) != (2, 2)},
        })
    ],
})


def grid_chest(cells):
    """A chest whose first nine slots are a 3×3 crafting grid (rows of three)."""
    return [((0, 0, 0), "minecraft:chest", {"facing": "north"},
             {"id": "minecraft:chest", "Items": [c(i) for i, c in enumerate(cells) if c]})]


def ing(id, components=None):
    return lambda slot: item(slot, id, 1, components)


# Tier-up crafting (src/game_tests.rs `Check::Craft`): the smelter holds five raw iron in its
# input (`mekanism:saved_data` items), the basic cube 4,000 of its 5,000 J (the advanced one
# holds 10,000; Mekanism caps what doesn't fit, `EnergyRecipeData.applyToStack`).
STRUCTURES.update({
    "craft_smelting_factory": grid_chest([
        ing("minecraft:redstone"), ing("mekanism:basic_control_circuit"), ing("minecraft:redstone"),
        ing("minecraft:iron_ingot"),
        ing("mekanism:energized_smelter", {"mekanism:saved_data": {"items": [{"slot": Int(0), "item": {"id": "minecraft:raw_iron", "count": Int(5)}}]}}),
        ing("minecraft:iron_ingot"),
        ing("minecraft:redstone"), ing("mekanism:basic_control_circuit"), ing("minecraft:redstone"),
    ]),
    "craft_energy_cube": grid_chest([
        ing("mekanism:alloy_infused"), ing("mekanism:energy_tablet"), ing("mekanism:alloy_infused"),
        ing("mekanism:ingot_osmium"),
        ing("mekanism:basic_energy_cube", {"mekanism:energy": Long(4_000)}),
        ing("mekanism:ingot_osmium"),
        ing("mekanism:alloy_infused"), ing("mekanism:energy_tablet"), ing("mekanism:alloy_infused"),
    ]),
    # Typed results (`mekanism:shaped_with_components`): a speed upgrade and an energy unit.
    "craft_speed_upgrade": grid_chest([
        None, ing("minecraft:glass"), None,
        ing("mekanism:alloy_infused"), ing("mekanism:dust_osmium"), ing("mekanism:alloy_infused"),
        None, ing("minecraft:glass"), None,
    ]),
    "craft_energy_unit": grid_chest([
        ing("mekanism:alloy_infused"), ing("mekanism:basic_induction_cell"), ing("mekanism:alloy_infused"),
        ing("mekanism:alloy_infused"), ing("mekanism:module_base"), ing("mekanism:alloy_infused"),
        ing("mekanism:hdpe_sheet"), ing("mekanism:hdpe_sheet"), ing("mekanism:hdpe_sheet"),
    ]),
})

# The solar tests need open sky: a tall box of air clears whatever terrain stands above the spot
# the runner picks (the basic panel's test once landed under it: no sky at +1..+4).
TALL = {"solar_generator": 24, "advanced_solar_generator": 24}
# A copy of the basic panel's test run in rain: it still makes 0.4 a tick there (fixed 0f4fe11).
STRUCTURES["solar_generator_rain"] = STRUCTURES["solar_generator"]
# The creative cube against an electric pump's back, and against its front.
STRUCTURES["pump_back_energy"] = [CUBE, ((1, 0, 0), "mekanism:electric_pump", {"facing": "east"}, be("mekanism:electric_pump"))]
STRUCTURES["pump_front_energy"] = [CUBE, ((1, 0, 0), "mekanism:electric_pump", {"facing": "west"}, be("mekanism:electric_pump"))]
# Two entangloporters on one frequency, their top faces taking and giving items (`sides.rs`).
QE_TOP = ByteArray([0, 0, 0, 0, 7, 0])  # `Relative::Top`: `DataType::InputOutput`
STRUCTURES["entangloporters"] = [((x, 0, 0), "mekanism:quantum_entangloporter", {"facing": "north"}, be("mekanism:quantum_entangloporter", frequency="public:e2e", side_config={"item": QE_TOP})) for x in (0, 2)]
# The same against a laser's back, front and side. Bedrock ends the running laser's beam.
STRUCTURES["laser_back_energy"] = [CUBE, ((1, 0, 0), "mekanism:laser", {"facing": "east"}, be("mekanism:laser")), ((2, 0, 0), "minecraft:bedrock", {}, None)]
STRUCTURES["laser_front_energy"] = [CUBE, ((1, 0, 0), "mekanism:laser", {"facing": "west"}, be("mekanism:laser"))]
STRUCTURES["laser_side_energy"] = [CUBE, ((1, 0, 0), "mekanism:laser", {"facing": "up"}, be("mekanism:laser")), ((1, 1, 0), "minecraft:bedrock", {}, None)]
# An oredictionificator (no `active` state, so its block never changes) that ejects into a line
# before the transporter feeding it looks for a way: that search once found nothing there for good.
STRUCTURES["fed_while_ejecting"] = [
    ((0, 0, 0), "minecraft:chest", {"facing": "north"}, be("minecraft:chest", [item(0, "minecraft:deepslate_iron_ore", 64)])),
    ((1, 0, 0), "mekanism:basic_logistical_transporter", {}, be("mekanism:basic_logistical_transporter", connections=ByteArray(arms(west=2)), delay=Int(40))),
    ((2, 0, 0), "mekanism:oredictionificator", {"facing": "south"}, be("mekanism:oredictionificator", [item(0, "minecraft:deepslate_iron_ore", 1)],
        side_config={"item": ByteArray([Byte(1), Byte(1), Byte(4), Byte(1), Byte(1), Byte(1)]), "item_eject": Byte(1)},
        filters=[{"tag": "c:ores/iron", "selected": "minecraft:iron_ore", "enabled": Byte(1)}])),
    ((3, 0, 0), "mekanism:basic_logistical_transporter", {}, be("mekanism:basic_logistical_transporter")),
    ((4, 0, 0), "minecraft:chest", {"facing": "north"}, be("minecraft:chest")),
]
# A crusher whose output slot is full.
STRUCTURES["crusher_output_full"] = powered("crusher", [item(0, "mekanism:ingot_osmium", 3), item(1, "mekanism:dust_osmium", 64)])
# A locked bin: 499 cobblestone counted and the one it remembers in slot 2 (src/bins.rs); room
# for its clone at x 2.
STRUCTURES["bin_keeps"] = [
    ((0, 0, 0), "mekanism:basic_bin", {"facing": "north"}, be("mekanism:basic_bin", [item(2, "minecraft:cobblestone")], stored=Long(499), locked=Byte(1))),
    ((2, 0, 0), "minecraft:air", {}, None),
]
# Chest -> importer (it takes from behind) -> a drive array -> exporter -> chest, all three on
# the frequency of the clay ball in the frequency slot they had once (array 12, importer and
# exporter 0: `adopt_item`); the exporter's first old filter slot (1) names cobblestone.
STRUCTURES["qio_import_export"] = [
    ((0, 0, 0), "minecraft:chest", {"facing": "north"}, {"id": "minecraft:chest", "Items": [item(0, "minecraft:cobblestone", 20), item(5, "minecraft:dirt", 7)]}),
    ((1, 0, 0), "mekanism:qio_importer", {"facing": "east"}, be("mekanism:qio_importer", [item(0, "minecraft:clay_ball")])),
    ((2, 0, 0), "mekanism:qio_drive_array", {"facing": "north"}, be("mekanism:qio_drive_array", [item(0, "mekanism:qio_drive_base"), item(12, "minecraft:clay_ball")])),
    ((3, 0, 0), "mekanism:qio_exporter", {"facing": "west"}, be("mekanism:qio_exporter", [item(0, "minecraft:clay_ball"), item(1, "minecraft:cobblestone")])),
    ((4, 0, 0), "minecraft:chest", {"facing": "north"}, {"id": "minecraft:chest", "Items": []}),
]
# 5,000 mB of water in the lowest corner, which keeps the tank's contents.
STRUCTURES["dynamic_tank_water"] = [
    (p, b, s, be(b, dynamic_tank={"fluid": "minecraft:water", "chemical": "", "amount": Long(5000)}) if p == (0, 0, 0) else be(b) if p == (0, 0, 1) else d)
    for p, b, s, d in shell((3, 3, 3), "mekanism:dynamic_tank")
]
# The smallest evaporation tower (4×4×3, open on top, x 1-4) and a fuelwood heater with coal
# against its west wall.
STRUCTURES["fuelwood_tower"] = [
    ((0, 0, 1), "mekanism:fuelwood_heater", {"facing": "west"}, be("mekanism:fuelwood_heater", [item(0, "minecraft:coal", 4)])),
] + [
    ((x, y, z), f"mekanism:{name}", {}, be(f"mekanism:{name}"))
    for x in range(1, 5) for y in range(3) for z in range(4)
    if y == 0 or x in (1, 4) or z in (0, 3)
    for name in ["thermal_evaporation_controller" if (x, y, z) == (2, 1, 0) else "thermal_evaporation_block"]
]
# Filled tanks in recipes (`ResourceRecipeData`).
HYDROGEN = {"mekanism:saved_data": {"chemicals": chemicals(("mekanism:hydrogen", 8_000))}}
STRUCTURES["craft_chemical_tank"] = grid_chest([
    ing("mekanism:alloy_infused"), ing("mekanism:ingot_osmium"), ing("mekanism:alloy_infused"),
    ing("mekanism:ingot_osmium"), ing("mekanism:basic_chemical_tank", HYDROGEN), ing("mekanism:ingot_osmium"),
    ing("mekanism:alloy_infused"), ing("mekanism:ingot_osmium"), ing("mekanism:alloy_infused"),
])
STRUCTURES["craft_rotary"] = grid_chest([
    ing("minecraft:glass"), ing("mekanism:basic_control_circuit"), ing("minecraft:glass"),
    ing("mekanism:basic_chemical_tank", {"mekanism:saved_data": {"chemicals": chemicals(("mekanism:hydrogen", 5_000))}}),
    ing("mekanism:energy_tablet"),
    ing("mekanism:basic_fluid_tank", {"mekanism:saved_data": {"fluids": [{"Fluid": "minecraft:water", "Amount": Int(4000)}]}}),
    ing("minecraft:glass"), ing("mekanism:basic_control_circuit"), ing("minecraft:glass"),
])
# A chargepad on a floor, for a Robit (src/robit.rs).
STRUCTURES["robit_chargepad"] = [((x, 0, z), "minecraft:stone", {}, None) for x in range(3) for z in range(3)] + [
    ((1, 1, 1), "mekanism:chargepad", {"facing": "north"}, {"id": "mekanism:chargepad"}),
]
# An inferno flame's flight (src/flame.rs): open along a stone floor to a stone wall.
STRUCTURES["flame_inferno"] = [((x, 0, 0), "minecraft:stone", {}, None) for x in range(5)] + [((4, 1, 0), "minecraft:stone", {}, None)]
TALL["solar_generator_rain"] = 24

# Test environments (`test_environment`), by id under mekanism: the rain one sets rain while its
# tests run (src/game_tests.rs, `environment`).
ENVIRONMENTS = {"rain": {"type": "minecraft:weather", "weather": "rain"}}


def entity(id, pos, **nbt):
    """An entity a structure spawns at `pos` when it is placed."""
    at = [Double(c) for c in pos]
    return {"pos": at, "blockPos": IntList([Int(int(c)) for c in pos]), "nbt": {"id": id, "Pos": at, **nbt}}


# What must live for some ticks before its test looks at it, which runs once.
ENTITIES = {
    # A slow arrow in flight, for the balloons the test spawns.
    "additions_balloon_arrow": [
        entity("minecraft:arrow", (0.5, 2.0, 1.5), Motion=[Double(0.05), Double(0.0), Double(0.0)], NoGravity=Byte(1)),
    ],
    # An item lying at the near end of a road.
    "additions_plastic_road": [
        entity("minecraft:item", (1.5, 1.05, 0.5), Item={"id": "minecraft:stick", "count": Int(1)}),
    ],
    # A pig inside a road.
    "additions_plastic_road_pig": [entity("minecraft:pig", (1.5, 1.0, 1.5), Health=3.0)],
    # A baby skeleton in powder snow, nearly a stray (`ConversionTracker.readAdditionalSaveData`).
    "additions_baby_conversion": [
        entity("mekanismadditions:baby_skeleton", (1.5, 1.0, 1.5), FreezingTime=Int(140), StrayConversionTime=Int(10), PersistenceRequired=Byte(1)),
    ],
}
STRUCTURES["additions_balloon_arrow"] = STRUCTURES["additions_entities"]
# Nine blocks of plastic road to the south between walls.
STRUCTURES["additions_plastic_road"] = [((x, 0, z), "mekanismadditions:red_plastic_road", {}, None) for x in range(3) for z in range(9)] + [
    ((x, 1, z), "minecraft:glass", {}, None) for x in range(3) for z in range(9) if x != 1 or z == 8
]
STRUCTURES["additions_plastic_road_pig"] = STRUCTURES["additions_entities"] + [
    ((x, y, z), "mekanismadditions:red_plastic_road" if (x, y, z) == (1, 1, 1) else "minecraft:glass", {}, None)
    for y in (1, 2) for x in range(3) for z in range(3) if (x, y, z) != (1, 2, 1)
]
# Walled in, or it would walk out of the snow.
STRUCTURES["additions_baby_conversion"] = STRUCTURES["additions_entities"] + [
    ((x, y, z), "minecraft:powder_snow" if (x, z) == (1, 1) else "minecraft:glass", {}, None) for y in (1, 2) for x in range(3) for z in range(3)
]


def template(blocks, height=4, entities=()):
    palette, index, out = [], {}, []
    size = [1, 1, 1]
    for pos, name, props, nbt in blocks:
        key = (name, tuple(sorted(props.items())))
        if key not in index:
            index[key] = len(palette)
            entry = {"Name": name}
            if props:
                entry["Properties"] = dict(props)
            palette.append(entry)
        b = {"pos": IntList([Int(c) for c in pos]), "state": Int(index[key])}
        if nbt is not None:
            b["nbt"] = nbt
        out.append(b)
        size = [max(s, c + 1) for s, c in zip(size, pos)]
    # Room above for the sky checks and the advanced solar generator's panel.
    size[1] = max(size[1], height)
    # Air everywhere else: a template leaves positions it doesn't list as they were (terrain).
    taken = {tuple(pos) for pos, *_ in blocks}
    air = None
    for x in range(size[0]):
        for y in range(size[1]):
            for z in range(size[2]):
                if (x, y, z) in taken:
                    continue
                if air is None:
                    air = len(palette)
                    palette.append({"Name": "minecraft:air"})
                out.append({"pos": IntList([Int(x), Int(y), Int(z)]), "state": Int(air)})
    return {"DataVersion": Int(DATA_VERSION), "size": IntList([Int(s) for s in size]), "palette": palette, "blocks": out, "entities": list(entities)}


def main(out=OUT):
    """Also called by tools/convert.py, which rewrites data/."""
    os.makedirs(out, exist_ok=True)
    for name, blocks in STRUCTURES.items():
        write_nbt(os.path.join(out, f"{name}.nbt"), template(blocks, TALL.get(name, 4), ENTITIES.get(name, ())))
    envs = os.path.join(out, "..", "..", "test_environment")
    os.makedirs(envs, exist_ok=True)
    for name, env in ENVIRONMENTS.items():
        with open(os.path.join(envs, f"{name}.json"), "w") as f:
            json.dump(env, f, indent=2)
            f.write("\n")
    print(f"wrote {len(STRUCTURES)} structures and {len(ENVIRONMENTS)} test environments under {out}")


if __name__ == "__main__":
    main()
