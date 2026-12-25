"""Hall 7, Gear: armour stands in the MekaSuit (with modules), the jetpacks, hazmat suit, scuba
gear, free runners and every Mekanism Tools material; walls of item frames with every tool,
paxel, gadget, upgrade and module; a full MekaSuit with its Meka-Tool on a lit pedestal; a
modification station held half way through installing a module (a lever finishes it).

Map (x east, z south; S = armour stand, P = plaque, # = display wall, F = item frames):

    z  3  ##################### (backdrop)      ##################### (backdrop)
    z  5  S  S  S  S  S  S  S   x 4..22        S  S  S  S  S  S  S   x 32..50
    z  7  P  P  P  P  P  P  P                  P  P  P  P  P  P  P
    z 8-12           aisle                               aisle
    z 13  F material tools (6 rows) facing N   F gadgets (Meka-Tool...) facing N
    z 14  ##################### x 3..22         ##################### x 31..52
    z 15  F vanilla paxels facing S             F upgrades + modules facing S
    z16-19           aisle                               aisle
    z 19-24  MekaSuit pedestal (x 17..21)        modification station (36, 21) + lever
    z 36-41  mannequins and mobs in gear in a booth (x 7..21), plaques z 34 facing N
"""
from showcase import Byte, Int, Long, item, standard_floor, rel_dir, DIRS

ACCENT = "mekanismadditions:aqua_plastic"
WALL = "mekanismadditions:black_plastic"
CAP = "mekanismadditions:aqua_plastic_glow"

MATERIALS = ["bronze", "lapis_lazuli", "osmium", "refined_glowstone", "refined_obsidian", "steel"]
MATERIAL_NAMES = {
    "bronze": "Bronze", "lapis_lazuli": "Lapis lazuli", "osmium": "Osmium",
    "refined_glowstone": "Ref. glowstone", "refined_obsidian": "Ref. obsidian", "steel": "Steel",
}
TOOL_KINDS = ["pickaxe", "axe", "shovel", "hoe", "sword", "spear", "paxel", "shield",
              "helmet", "chestplate", "leggings", "boots", "horse_armor", "nautilus_armor"]
VANILLA_PAXELS = ["wood", "stone", "copper", "iron", "gold", "diamond", "netherite"]

UPGRADES = ["speed", "energy", "filter", "muffling", "chemical", "anchor", "stone_generator", "xp_containment"]
MODULES = [
    "mekanism:energy_unit", "mekanism:color_modulation_unit", "mekanism:laser_dissipation_unit",
    "mekanism:radiation_shielding_unit", "mekanism:excavation_escalation_unit", "mekanism:attack_amplification_unit",
    "mekanism:farming_unit", "mekanism:shearing_unit", "mekanism:silk_touch_unit", "mekanism:fortune_unit",
    "mekanism:blasting_unit", "mekanism:vein_mining_unit", "mekanism:teleportation_unit",
    "mekanism:electrolytic_breathing_unit", "mekanism:inhalation_purification_unit", "mekanism:vision_enhancement_unit",
    "mekanism:nutritional_injection_unit", "mekanism:dosimeter_unit", "mekanism:geiger_unit", "mekanism:jetpack_unit",
    "mekanism:charge_distribution_unit", "mekanism:gravitational_modulating_unit", "mekanism:elytra_unit",
    "mekanism:locomotive_boosting_unit", "mekanism:gyroscopic_stabilization_unit", "mekanism:hydrostatic_repulsor_unit",
    "mekanism:motorized_servo_unit", "mekanism:hydraulic_propulsion_unit", "mekanism:magnetic_attraction_unit",
    "mekanism:frost_walker_unit", "mekanism:soul_surfer_unit", "mekanismgenerators:solar_recharging_unit",
    "mekanismgenerators:geothermal_generator_unit",
]

# src/modules.rs Kind::base_capacity, doubled per energy unit (8 units: x256).
BASE_CAPACITY = {"tool": 2_500, "helmet": 400, "chest": 600, "legs": 500, "feet": 400}


def energy(joules):
    return {"mekanism:energy": Long(joules)}


def modules(kind, *installed):
    """A MekaSuit piece / Meka-Tool stack's components: its module container (src/modules.rs
    Container::to_tag: {modules: [{type, amount Int, enabled Byte}]}) with 8 energy units, and
    charged full (`mekanism:energy`)."""
    mods = [("mekanism:energy_unit", 8)] + list(installed)
    container = {"modules": [{"type": t, "amount": Int(n), "enabled": Byte(1)} for t, n in mods]}
    return {"mekanism:module_container": container, "mekanism:energy": Long(BASE_CAPACITY[kind] * 256)}


MEKA_TOOL = ("mekanism:meka_tool", modules("tool",
    ("mekanism:excavation_escalation_unit", 4), ("mekanism:attack_amplification_unit", 4),
    ("mekanism:silk_touch_unit", 1), ("mekanism:vein_mining_unit", 4), ("mekanism:farming_unit", 4)))
MEKA_HELMET = ("mekanism:mekasuit_helmet", modules("helmet",
    ("mekanism:electrolytic_breathing_unit", 4), ("mekanism:inhalation_purification_unit", 1),
    ("mekanism:vision_enhancement_unit", 4), ("mekanism:nutritional_injection_unit", 1),
    ("mekanismgenerators:solar_recharging_unit", 8)))
MEKA_BODY = ("mekanism:mekasuit_bodyarmor", modules("chest",
    ("mekanism:jetpack_unit", 4), ("mekanism:gravitational_modulating_unit", 1),
    ("mekanism:charge_distribution_unit", 1), ("mekanism:dosimeter_unit", 1), ("mekanism:geiger_unit", 1),
    ("mekanism:radiation_shielding_unit", 1)))
MEKA_PANTS = ("mekanism:mekasuit_pants", modules("legs",
    ("mekanism:locomotive_boosting_unit", 4), ("mekanism:gyroscopic_stabilization_unit", 1),
    ("mekanism:hydrostatic_repulsor_unit", 4), ("mekanism:motorized_servo_unit", 5)))
MEKA_BOOTS = ("mekanism:mekasuit_boots", modules("feet",
    ("mekanism:hydraulic_propulsion_unit", 4), ("mekanism:magnetic_attraction_unit", 4),
    ("mekanism:frost_walker_unit", 2)))

# Capacities from src/energy_items.rs ENERGY_ITEMS (gear.rs, weapons.rs, teleporter.rs, disassembler.rs).
FREE_RUNNERS = ("mekanism:free_runners", energy(430))
FREE_RUNNERS_ARMORED = ("mekanism:free_runners_armored", energy(430))

GADGETS = [
    ("Meka-Tool", [MEKA_TOOL, ("mekanism:atomic_disassembler", energy(1_500)), ("mekanism:flamethrower", None),
                   ("mekanism:electric_bow", energy(128)), ("mekanism:portable_teleporter", energy(1_000)),
                   ("mekanism:energy_tablet", energy(1_000_000)), ("mekanism:hdpe_elytra", None),
                   ("mekanism:canteen", None)]),
    ("Utilities", [("mekanism:configurator", None), ("mekanism:network_reader", None), ("mekanism:gauge_dropper", None),
                   ("mekanism:dictionary", None), ("mekanism:configuration_card", None), ("mekanism:seismic_reader", None),
                   ("mekanism:portable_qio_dashboard", None), ("mekanismadditions:walkie_talkie", None)]),
    ("Radiation", [("mekanism:geiger_counter", None), ("mekanism:dosimeter", None), ("mekanism:hazmat_mask", None),
                   ("mekanism:hazmat_gown", None), ("mekanism:hazmat_pants", None), ("mekanism:hazmat_boots", None)]),
    ("Wearables", [("mekanism:jetpack", None), ("mekanism:jetpack_armored", None), ("mekanism:scuba_mask", None),
                   ("mekanism:scuba_tank", None), FREE_RUNNERS, FREE_RUNNERS_ARMORED]),
    ("MekaSuit", [MEKA_HELMET, MEKA_BODY, MEKA_PANTS, MEKA_BOOTS, ("mekanism:module_base", None),
                  ("mekanism:modification_station", None)]),
]


def wall(h, x0, x1, z, top=6):
    h.fill((x0, 1, z), (x1, top, z), WALL)
    h.fill((x0, top + 1, z), (x1, top + 1, z), CAP)


def frame_row(h, x0, y, z, facing, label, stacks):
    """A wall sign naming the row at x0, then frames eastwards. `stacks`: (id, components)."""
    h.sign((x0, y, z), [label], facing=facing, color="white", glow=True, wood="dark_oak")
    for i, (ident, comps) in enumerate(stacks):
        h.item_frame((x0 + 1 + i, y, z), facing, ident, comps)


def stand(h, x, lines, **gear):
    h.armor_stand((x, 1, 5), yaw=0.0, **gear)
    h.plaque((x, 1, 7), lines, facing="south")


def build(h):
    standard_floor(h)

    # ---- armour stands along the north side ----
    h.fill((3, 1, 3), (23, 3, 3), ACCENT)
    h.fill((31, 1, 3), (51, 3, 3), ACCENT)
    h.fill((3, 4, 3), (23, 4, 3), CAP)
    h.fill((31, 4, 3), (51, 4, 3), CAP)

    stand(h, 4, ["MekaSuit", "full modules", "Meka-Tool", "(charged)"],
          head=MEKA_HELMET, chest=MEKA_BODY, legs=MEKA_PANTS, feet=MEKA_BOOTS, mainhand=MEKA_TOOL)
    stand(h, 7, ["MekaSuit", "(no modules)", "", ""],
          head="mekanism:mekasuit_helmet", chest="mekanism:mekasuit_bodyarmor",
          legs="mekanism:mekasuit_pants", feet="mekanism:mekasuit_boots", mainhand="mekanism:meka_tool")
    stand(h, 10, ["Jetpack", "Free runners", "", ""],
          chest="mekanism:jetpack", feet=FREE_RUNNERS, mainhand=("mekanism:electric_bow", energy(128)))
    stand(h, 13, ["Armoured", "jetpack and", "free runners", ""],
          chest="mekanism:jetpack_armored", feet=FREE_RUNNERS_ARMORED, mainhand="mekanism:flamethrower")
    stand(h, 16, ["Hazmat suit", "", "", ""],
          head="mekanism:hazmat_mask", chest="mekanism:hazmat_gown", legs="mekanism:hazmat_pants",
          feet="mekanism:hazmat_boots", mainhand="mekanism:geiger_counter", offhand="mekanism:dosimeter")
    stand(h, 19, ["Scuba mask", "Scuba tank", "", ""],
          head="mekanism:scuba_mask", chest="mekanism:scuba_tank", feet=FREE_RUNNERS)
    stand(h, 22, ["HDPE elytra", "", "", ""],
          chest="mekanism:hdpe_elytra", mainhand=("mekanism:atomic_disassembler", energy(1_500)))

    for i, m in enumerate(MATERIALS):
        x = 32 + 3 * i
        stand(h, x, [MATERIAL_NAMES[m], "armour, paxel", "and shield", ""],
              head=f"mekanismtools:{m}_helmet", chest=f"mekanismtools:{m}_chestplate",
              legs=f"mekanismtools:{m}_leggings", feet=f"mekanismtools:{m}_boots",
              mainhand=f"mekanismtools:{m}_paxel" if i % 2 else f"mekanismtools:{m}_sword",
              offhand=f"mekanismtools:{m}_shield")
    stand(h, 50, ["Vanilla", "material paxels", "", ""],
          head="minecraft:netherite_helmet", chest="minecraft:netherite_chestplate",
          legs="minecraft:netherite_leggings", feet="minecraft:netherite_boots",
          mainhand="mekanismtools:netherite_paxel", offhand="mekanismtools:diamond_paxel")

    # ---- west display wall: material tools (north face), vanilla paxels (south face) ----
    wall(h, 3, 22, 14, top=6)
    for row, m in enumerate(MATERIALS):
        y = 6 - row
        frame_row(h, 4, y, 13, "north", MATERIAL_NAMES[m],
                  [(f"mekanismtools:{m}_{k}", None) for k in TOOL_KINDS])
    h.plaque((2, 1, 12), ["Mekanism Tools", "every tool and", "armour piece", "per material"], facing="north")

    frame_row(h, 4, 3, 15, "south", "Paxels", [(f"mekanismtools:{p}_paxel", None) for p in VANILLA_PAXELS])
    frame_row(h, 13, 3, 15, "south", "Horse armour", [(f"mekanismtools:{m}_horse_armor", None) for m in MATERIALS])
    frame_row(h, 13, 2, 15, "south", "Nautilus arm.", [(f"mekanismtools:{m}_nautilus_armor", None) for m in MATERIALS])
    frame_row(h, 4, 2, 15, "south", "Shields", [(f"mekanismtools:{m}_shield", None) for m in MATERIALS])
    h.plaque((2, 1, 16), ["Paxels of the", "vanilla tiers,", "shields, horse", "+nautilus armor"], facing="south")

    # ---- east display wall: gadgets (north face), upgrades and modules (south face) ----
    wall(h, 31, 52, 14, top=6)
    for row, (label, stacks) in enumerate(GADGETS):
        frame_row(h, 31, 6 - row, 13, "north", label, stacks)
    h.plaque((53, 1, 12), ["Tools, gadgets", "and wearables", "(charged ones", "show energy)"], facing="north")

    frame_row(h, 31, 6, 15, "south", "Upgrades",
              [("mekanism:upgrade", {"mekanism:upgrade_type": f"mekanism:{u}"}) for u in UPGRADES])
    mod_stacks = [("mekanism:module", {"mekanism:module_type": m}) for m in MODULES]
    for row in range(3):
        chunk = mod_stacks[row * 12:(row + 1) * 12]
        frame_row(h, 31, 5 - row, 15, "south", "Modules" if row == 0 else f"Modules {row + 1}", chunk)
    h.plaque((53, 1, 16), ["Upgrades and", "MekaSuit /", "Meka-Tool", "modules"], facing="south")

    pedestal(h)
    station(h)
    wearers(h)
    h.stop("7.1", (24, 1, 9), ["Worn gear:", "MekaSuit, jet-", "packs, hazmat"], "south")
    h.stop("7.2", (31, 1, 9), ["Each material's", "armour, paxel", "and shield"], "south")
    h.stop("7.3", (24, 1, 18), ["Walls of tools,", "gadgets, upgr-", "ades, modules"], "north")
    h.stop("7.4", (24, 1, 24), ["The MekaSuit on", "a pedestal, the", "modif. station"], "south")
    h.stop("7.5", (24, 1, 31), ["Mannequins and", "mobs wearing", "the gear"], "north")


SUIT = {"head": MEKA_HELMET, "chest": MEKA_BODY, "legs": MEKA_PANTS, "feet": MEKA_BOOTS, "mainhand": MEKA_TOOL}
WEARERS = [
    ("mannequin", SUIT, ["Mannequin in", "the MekaSuit", "and its modules", ""]),
    ("mannequin", {"chest": "mekanism:jetpack_armored", "feet": FREE_RUNNERS_ARMORED, "mainhand": "mekanism:flamethrower"},
     ["Mannequin:", "armoured jet-", "pack and free", "runners"]),
    ("mannequin", {"head": "mekanism:scuba_mask", "chest": "mekanism:scuba_tank", "feet": FREE_RUNNERS},
     ["Mannequin:", "scuba gear and", "free runners", ""]),
    ("zombie", SUIT, ["Zombie in the", "MekaSuit", "", ""]),
    ("skeleton", {"chest": "mekanism:jetpack", "feet": FREE_RUNNERS, "mainhand": ("mekanism:electric_bow", energy(128))},
     ["Skeleton:", "jetpack, free", "runners and the", "electric bow"]),
]


def wearers(h):
    """Mannequins and mobs in Mekanism's gear, whose worn models are layers on their own bodies
    (src/mekasuit_model.rs, gear_model.rs; armour stands have theirs drawn over them). A booth
    under an opaque roof, as the monsters would burn under the glass one; barriers in front, as
    glass hides half of them."""
    x0, x1, z0, z1 = 6, 22, 36, 41
    h.fill((x0, 1, z0), (x1, 1, z1), WALL)
    h.fill((x0, 2, z1), (x1, 5, z1), ACCENT)
    h.fill((x0, 6, z0), (x1, 6, z1), WALL)
    h.fill((x0, 6, z0), (x1, 6, z0), CAP)
    h.fill((x0, 2, z0), (x1, 5, z0), "minecraft:barrier")
    for x in (x0, x1):
        h.fill((x, 2, z0), (x, 5, z1), WALL)
    for i, (kind, gear, lines) in enumerate(WEARERS):
        x = 8 + 3 * i
        h.set((x, 1, 38), CAP)
        h.set((x, 5, 38), CAP)
        if i:
            h.fill((x - 1, 2, z0 + 1), (x - 1, 5, z1 - 1), "minecraft:glass")
        equipment = {}
        for slot, it in gear.items():
            ident, comps = (it, None) if isinstance(it, str) else it
            equipment[slot] = dict({"id": ident, "count": Int(1)}, **({"components": comps} if comps else {}))
        nbt = {"equipment": equipment, "Invulnerable": Byte(1), "Silent": Byte(1)}
        if kind == "mannequin":
            nbt.update(immovable=Byte(1), hide_description=Byte(1))
        else:
            nbt.update(NoAI=Byte(1), PersistenceRequired=Byte(1))
        h.summon(f"minecraft:{kind}", (x + 0.5, 2, 38.5), (2003132018, i + 1), nbt, yaw=180.0)
        h.plaque((x, 1, 34), lines, facing="north")


def pedestal(h):
    """A full MekaSuit with every piece's modules and a Meka-Tool on a lit pedestal facing the
    cross aisle, and a sign for the Module Tweaker."""
    x, z = 19, 21
    for dx in (-1, 0, 1):
        for dz in (-1, 0, 1):
            h.set((x + dx, 1, z + dz), CAP if (dx, dz) == (0, 0) else "mekanism:steel_casing")
            h.set((x + dx, 0, z + dz), CAP)
    for dx, dz in ((-2, -2), (2, -2), (-2, 2), (2, 2)):
        h.set((x + dx, 1, z + dz), CAP)
        h.set((x + dx, 2, z + dz), "mekanismadditions:aqua_glow_panel", {"facing": "up"})
    h.armor_stand((x, 2, z), yaw=0.0, head=MEKA_HELMET, chest=MEKA_BODY, legs=MEKA_PANTS, feet=MEKA_BOOTS, mainhand=MEKA_TOOL)
    h.plaque((x - 1, 1, z + 3), ["MekaSuit, every", "piece with its", "modules, and", "the Meka-Tool"], facing="south")
    h.plaque((x + 1, 1, z + 3), ["Module Tweaker:", "hold or wear", "MekaSuit/Tool,", "press \\ key"], facing="south")


def station(h):
    """A modification station frozen half way through installing a teleportation unit into a
    Meka-Tool: redstone control `high` with no signal holds its progress at 5 of 10 ticks
    (src/station.rs: held by redstone, the progress stays). The lever beside it gives the
    signal: flip it and the install finishes."""
    st = (36, 1, 21)
    facing = "south"
    h.fill((33, 0, 19), (39, 0, 24), "mekanismadditions:aqua_slick_plastic")
    h.creative_cube((st[0], 0, st[2]), "up")  # energy enters its bottom face
    h.mek(st, "mekanism:modification_station", {"facing": facing},
          [item(0, "mekanism:module", 1, {"mekanism:module_type": "mekanism:teleportation_unit"}),
           item(1, MEKA_TOOL[0], 1, MEKA_TOOL[1])],
          energy=Long(0), progress=Int(5), redstone_control="high")
    # Its bounding blocks (src/bounding.rs Footprint::Station: above, right, right-above); a
    # template doesn't run on_place, so they are placed here.
    dx, _, dz = DIRS[rel_dir(facing, "right")]
    for off in ((0, 1, 0), (dx, 0, dz), (dx, 1, dz)):
        h.set((st[0] + off[0], st[1] + off[1], st[2] + off[2]), "mekanism:bounding_block")
    lever = (st[0] - dx, 1, st[2] - dz)
    h.set(lever, "minecraft:lever", {"face": "floor", "facing": "south", "powered": "false"})
    h.plaque((st[0], 1, st[2] + 3), ["Modification", "station: mid-", "install (open", "it: 5/10 ticks)"], facing="south")
    h.plaque((lever[0], 1, st[2] + 3), ["Flip the lever", "to finish the", "teleportation", "unit install"], facing="south")
