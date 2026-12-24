"""Hall 1: Ore processing. The nine basic item machines running side by side, and raw iron
going through the 2x, 3x, 4x and 5x ore processing chains of factories into ingots.

Layout (hall-local x east, z south; cross aisles at x = 26..29 and z = 26..29 kept clear):

    North row (z = 4, machines facing south, plaques z = 6 facing south):
        x 3..25: enrichment chamber, crusher, energized smelter, metallurgic infuser,
                 osmium compressor
        x 31..48: purification chamber, combiner, chemical injection chamber, precision sawmill
      Each machine: creative cube under it, a creative bin on top (y 3) with a transporter
      (y 2) pulling it down into the machine's top (input) face, its output ejected out of its
      right (east) face into a transporter and a chest; chemicals from a creative chemical tank
      behind it (north, z = 3) facing south; the combiner's extra slot (cobblestone) moved to
      its left (west) face, fed from a bin + transporter there.
    Chains (factories facing south: input left/west, output ejected right/east, chemicals from a
    creative tank behind them, north), plaques two blocks south of each row, facing south:
        z = 14, x 3..10:  2x  enriching > smelting (basic)
        z = 14, x 31..42: 3x  purifying (O2) > crushing > enriching > smelting (advanced)
        z = 40, x 3..16:  4x  injecting (HCl) > purifying (O2) > crushing > enriching >
                              smelting (elite)
        z = 40, x 31..49: 5x  dissolution (H2SO4) > washer (water) > crystallizer > injecting
                              > purifying > crushing > enriching > smelting (ultimate);
                              pressurized tubes between the chemical machines.
"""
from showcase import rel_dir, side_config, standard_floor  # noqa: F401

TRANSPORTER = "mekanism:basic_logistical_transporter"
TUBE = "mekanism:basic_pressurized_tube"
Y = 1


def eject_items(**item):
    if item:
        return side_config(item=item, item_eject=True)
    return side_config(item_eject=True)


def machine(h, pos, block, facing="south", items=(), **data):
    """A machine facing `facing`, powered by a creative cube in the floor under it."""
    x, y, z = pos
    h.mek(pos, f"mekanism:{block}", {"facing": facing}, items, **data)
    h.creative_cube((x, y - 1, z), "up")


# ---- north row: the nine basic machines --------------------------------------------------------
BASIC = [
    # x, block, input item, chemical (from a tank behind), extra item (from the west), output,
    # plaque
    (3, "enrichment_chamber", "minecraft:raw_iron", None, None, "mekanism:dust_iron", ["Enrichment", "Chamber", "raw iron >", "iron dust"]),
    (8, "crusher", "minecraft:cobblestone", None, None, "minecraft:gravel", ["Crusher", "cobblestone >", "gravel", ""]),
    (13, "energized_smelter", "minecraft:raw_iron", None, None, "minecraft:iron_ingot", ["Energized", "Smelter", "raw iron >", "iron ingot"]),
    (18, "metallurgic_infuser", "minecraft:copper_ingot", "mekanism:redstone", None, "mekanism:alloy_infused", ["Metallurgic", "Infuser: copper", "+ redstone >", "infused alloy"]),
    (23, "osmium_compressor", "mekanism:dust_refined_obsidian", "mekanism:osmium", None, "mekanism:ingot_refined_obsidian", ["Osmium", "Compressor", "ref. obsidian", "dust > ingot"]),
    (31, "purification_chamber", "minecraft:raw_iron", "mekanism:oxygen", None, "mekanism:clump_iron", ["Purification", "Chamber: raw", "iron + oxygen", "> iron clumps"]),
    (36, "combiner", "minecraft:flint", None, "minecraft:cobblestone", "minecraft:gravel", ["Combiner", "flint + cobble-", "stone (west)", "> gravel"]),
    (41, "chemical_injection_chamber", "minecraft:raw_iron", "mekanism:hydrogen_chloride", None, "mekanism:shard_iron", ["Chem. Injection", "Chamber: raw", "iron + HCl >", "iron shards"]),
    (46, "precision_sawmill", "minecraft:oak_log", None, None, "minecraft:oak_planks", ["Precision", "Sawmill: log >", "6 planks +", "sawdust"]),
]


def sink(h, pos, item_id):
    """Where a line ends: a creative bin of its output takes all of it for ever (a chest would
    fill within the hour and stop the line)."""
    h.creative_bin(pos, item_id, "south")


def basic_machines(h):
    z = 4
    for x, block, inp, chem, extra, out, text in BASIC:
        if extra:
            # Extra slot on the left (west) face instead of the bottom, where the cube is.
            config = eject_items(default="input", right="output", back="energy", left="extra")
            h.creative_bin((x - 2, Y, z), extra, "south")
            h.transmitter((x - 1, Y, z), TRANSPORTER, west="pull")
        else:
            config = eject_items()
        machine(h, (x, Y, z), block, "south", side_config=config)
        # Input: a bin on top, a transporter pulling it down into the top face.
        h.transmitter((x, Y + 1, z), TRANSPORTER, up="pull")
        h.creative_bin((x, Y + 2, z), inp, "south")
        if chem:
            h.creative_chemical_tank((x, Y, z - 1), chem, "south")
        # Output: ejected east into a transporter and a creative bin of the output.
        h.transmitter((x + 1, Y, z), TRANSPORTER)
        sink(h, (x + 2, Y, z), out)
        if block == "precision_sawmill":
            sink(h, (x + 1, Y, z + 1), "mekanism:sawdust")  # its secondary output
        h.plaque((x, Y, z + 2), text, "south")


# ---- ore chains ---------------------------------------------------------------------------------
STAGE_TEXT = {
    "enriching": ["{T}", "Enriching", "Factory", ""],
    "smelting": ["{T}", "Smelting", "Factory", "> iron ingots"],
    "purifying": ["{T}", "Purifying", "Factory", "+ oxygen"],
    "crushing": ["{T}", "Crushing", "Factory", ""],
    "injecting": ["{T}", "Injecting", "Factory", "+ HCl"],
}
STAGE_CHEM = {"purifying": "mekanism:oxygen", "injecting": "mekanism:hydrogen_chloride"}


def factories(h, x, z, tier, stages):
    """Factories of `tier` from x eastwards, each followed by a transporter; returns the x after
    the last transporter."""
    for stage in stages:
        machine(h, (x, Y, z), f"{tier}_{stage}_factory", "south", side_config=eject_items())
        if stage in STAGE_CHEM:
            h.creative_chemical_tank((x, Y, z - 1), STAGE_CHEM[stage], "south")
        h.transmitter((x + 1, Y, z), TRANSPORTER)
        h.plaque((x, Y, z + 2), [s.format(T=tier.capitalize()) for s in STAGE_TEXT[stage]], "south")
        x += 2
    return x


def item_chain(h, x0, z, tier, stages, title):
    h.plaque((x0 - 1, Y, z + 2), title, "south")
    h.creative_bin((x0, Y, z), "minecraft:raw_iron", "south")
    h.transmitter((x0 + 1, Y, z), TRANSPORTER, west="pull")
    x = factories(h, x0 + 2, z, tier, stages)
    sink(h, (x, Y, z), "minecraft:iron_ingot")


def five_x(h, x0, z):
    h.plaque((x0 - 1, Y, z + 2), ["5x ore (ult.)", "+ slurries", "3 raw iron >", "10 ingots"], "south")
    # Sulfuric acid in from the west; raw iron from a bin on top; dirty slurry out east.
    h.creative_chemical_tank((x0, Y, z), "mekanism:sulfuric_acid", "east")
    machine(h, (x0 + 1, Y, z), "chemical_dissolution_chamber", "south")
    h.transmitter((x0 + 1, Y + 1, z), TRANSPORTER, up="pull")
    h.creative_bin((x0 + 1, Y + 2, z), "minecraft:raw_iron", "south")
    h.transmitter((x0 + 2, Y, z), TUBE)
    # Washer: dirty slurry from the west, water poured from a creative tank on top.
    machine(h, (x0 + 3, Y, z), "chemical_washer", "south")
    h.creative_fluid_tank((x0 + 3, Y + 1, z), "minecraft:water")
    h.transmitter((x0 + 4, Y, z), TUBE)
    # Crystallizer: clean slurry from the west, crystals ejected east.
    machine(h, (x0 + 5, Y, z), "chemical_crystallizer", "south", side_config=eject_items())
    h.transmitter((x0 + 6, Y, z), TRANSPORTER)
    x = factories(h, x0 + 7, z, "ultimate", ["injecting", "purifying", "crushing", "enriching", "smelting"])
    sink(h, (x, Y, z), "minecraft:iron_ingot")
    h.plaque((x0 + 1, Y, z + 2), ["Chem. Dissolu-", "tion Chamber", "raw iron + acid", "> dirty slurry"], "south")
    h.plaque((x0 + 3, Y, z + 2), ["Chemical", "Washer: water", "> clean slurry", ""], "south")
    h.plaque((x0 + 5, Y, z + 2), ["Chemical", "Crystallizer", "> iron", "crystals"], "south")


def build(h):
    standard_floor(h)
    basic_machines(h)
    item_chain(h, 4, 14, "basic", ["enriching", "smelting"], ["2x ore (basic)", "enrich, smelt", "3 raw iron >", "4 ingots"])
    item_chain(h, 32, 14, "advanced", ["purifying", "crushing", "enriching", "smelting"], ["3x ore (adv.)", "+ purifying", "1 raw iron >", "2 ingots"])
    item_chain(h, 4, 40, "elite", ["injecting", "purifying", "crushing", "enriching", "smelting"], ["4x ore (elite)", "+ injecting", "3 raw iron >", "8 ingots"])
    five_x(h, 32, 40)
    h.stop("1.1", (25, Y, 9), ["The 9 basic", "machines, each", "fed by a bin"], "south")
    h.stop("1.2", (25, Y, 20), ["Ore x2 (basic)", "and x3 (adv.)", "factory chains"], "south")
    h.stop("1.3", (25, Y, 35), ["Ore x4 (elite):", "injecting >", "smelting"], "north")
    h.stop("1.4", (30, Y, 35), ["Ore x5: acid,", "slurries, then", "ultimate fact."], "north")
    h.plaque((30, Y, 9), ["Lines end in", "creative bins:", "they take all,", "so none stop"], "south")
