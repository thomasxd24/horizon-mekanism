"""Hall 3: Chemicals. All fourteen chemical machines of src/chem_machines.rs, running, most in
working lines joined with pressurized tubes, plus chemical tanks and tubes of every tier.

Layout (hall-local x east, z south; cross aisles at x = 26..29 and z = 26..29 kept clear):

    NW (x 3..16, z 2..9, plaques z = 10 facing south):
        sulfur bin > oxidizer > SO2 ─┐
        separator (water) > O2 ──────┴> infuser 1 > SO3 ─┐
        rotary condensentrator (water > water vapour) ───┴> infuser 2 > sulfuric acid
        > dissolution chamber (+ fluorite) > hydrofluoric acid
        > infuser 3 (+ uranium oxide) > UF6 > isotopic centrifuge > fissile fuel > ultimate tank
        separator H2 > pressurized reaction chamber (+ water, bio fuel) > ethene + substrate
    NE (x 35..45, z 6..16, plaques z = 11 / 18 facing south):
        red dye > pigment extractor ─┐
        yellow dye > pigment extractor ┴> pigment mixer > orange > painting machine (dye base)
        coal + antimatter > antiprotonic nucleosynthesizer > diamonds
    SW (x 4..18, z 36..39, plaques z = 34 facing north):
        creative tank (nuclear waste) > basic tube > basic tank > advanced tube > advanced tank
        > elite tube > elite tank > ultimate tube > ultimate tank > solar neutron activator
        > polonium > ultimate tank
    SE (x 33..43, z 35..36, plaques z = 33 facing north):
        dirty iron slurry > chemical washer (water) > clean slurry > chemical crystallizer > bin
        creative oxygen > rotary condensentrator (condensentrating) > liquid oxygen > pipe
        > rotary condensentrator (decondensentrating) > oxygen > dumping tank

Every electric machine stands on a creative energy cube set into the floor, facing up. Lines end
in creative bins of their output or chemical tanks dumping their excess: nothing fills up.
"""
from showcase import Byte, item, rel_dir, side_config, skylights, standard_floor  # noqa: F401

TUBE = "mekanism:{}_pressurized_tube"
TRANSPORTER = "mekanism:basic_logistical_transporter"


def machine(h, pos, block, facing, items=(), **data):
    """A chemical machine facing `facing`, powered by a creative cube in the floor under it."""
    x, y, z = pos
    h.mek(pos, f"mekanism:{block}", {"facing": facing}, items, **data)
    h.creative_cube((x, y - 1, z), "up")


def end_tank(h, pos, tier="ultimate", facing="south"):
    """Where a chemical line ends: a tank dumping its excess, so it never fills and the line
    never stops."""
    h.mek(pos, f"mekanism:{tier}_chemical_tank", {"facing": facing}, dumping="dumping_excess")


def bounding(h, pos):
    """The bounding block above a two-high machine (a template doesn't run `on_place`)."""
    x, y, z = pos
    h.set((x, y + 1, z), "mekanism:bounding_block")


def tubes(h, positions, tier="basic"):
    for p in positions:
        h.transmitter(p, TUBE.format(tier))


def feeder(h, bin_pos, transporter_pos, item_id, pull):
    """A creative bin and a transporter pulling from it (`pull`: the bin's direction from the
    transporter), which delivers into the machine on its other side."""
    h.creative_bin(bin_pos, item_id, "south")
    h.transmitter(transporter_pos, TRANSPORTER, **{pull: "pull"})


def eject_items():
    return side_config(item_eject=True)


# ---- NW: sulfuric acid, hydrofluoric acid, uranium hexafluoride, ethene ------------------------
def acid_lines(h):
    y = 1
    # Sulfur dust > oxidizer (facing south: input from the west/left, SO2 out of the east/right).
    feeder(h, (3, y, 6), (4, y, 6), "mekanism:dust_sulfur", "west")
    machine(h, (5, y, 6), "chemical_oxidizer", "south")
    tubes(h, [(6, y, 6), (7, y, 6)])
    # Infuser 1 facing north: right (west) input 2 = SO2, left (east) input 1 = O2, front
    # (north) out = SO3.
    machine(h, (8, y, 6), "chemical_infuser", "north")
    tubes(h, [(9, y, 6)])
    # Separator facing north: left (east) output 1 hydrogen, right (west) output 2 oxygen; water
    # poured in from a creative tank on top. Both outputs dump their excess so it never stalls.
    machine(h, (10, y, 6), "electrolytic_separator", "north", dump_left="dumping_excess", dump_right="dumping_excess")
    h.creative_fluid_tank((10, y + 1, 6), "minecraft:water")
    # SO3 north into infuser 2 facing east: left (south) input 1 = SO3, right (north) input 2 =
    # water vapour, front (east) out = sulfuric acid.
    tubes(h, [(8, y, 5)])
    machine(h, (8, y, 4), "chemical_infuser", "east")
    tubes(h, [(8, y, 3)])
    # Rotary condensentrator facing east, decondensentrating (mode 1): water from the creative
    # tank above becomes water vapour, out of its left (south) face.
    machine(h, (8, y, 2), "rotary_condensentrator", "east", mode=Byte(1))
    h.creative_fluid_tank((8, y + 1, 2), "minecraft:water")
    # Sulfuric acid east into the dissolution chamber (facing south: acid in from the west,
    # hydrofluoric acid out of the east), fluorite from a bin on top through a transporter.
    tubes(h, [(9, y, 4), (10, y, 4), (11, y, 4)])
    machine(h, (12, y, 4), "chemical_dissolution_chamber", "south")
    h.transmitter((12, y + 1, 4), TRANSPORTER, up="pull")
    h.creative_bin((12, y + 2, 4), "mekanism:fluorite_gem", "south")
    tubes(h, [(13, y, 4), (14, y, 4)])
    # Infuser 3 facing south: left (west) HF, right (east) uranium oxide, front (south) UF6.
    machine(h, (15, y, 4), "chemical_infuser", "south")
    h.creative_chemical_tank((16, y, 4), "mekanism:uranium_oxide", "west")
    tubes(h, [(15, y, 5)])
    # Isotopic centrifuge facing south: UF6 in from the north, fissile fuel out of the front.
    machine(h, (15, y, 6), "isotopic_centrifuge", "south")
    bounding(h, (15, y, 6))
    tubes(h, [(15, y, 7)])
    end_tank(h, (15, y, 8))
    # Hydrogen from the separator's east face south into the reaction chamber (facing west:
    # left = north takes the hydrogen, front = west the bio fuel, top the water; items out of its
    # right (south) into a chest; its chemical output moved to the back (east) so the right
    # face only gives items).
    tubes(h, [(11, y, 6), (11, y, 7)])
    feeder(h, (9, y, 8), (10, y, 8), "mekanism:bio_fuel", "west")
    machine(
        h, (11, y, 8), "pressurized_reaction_chamber", "west",
        side_config=side_config(
            item={"default": "input", "right": "output", "back": "energy"},
            chemical={"default": "input", "right": "none", "back": "output"},
            item_eject=True,
            chemical_eject=True,
        ),
    )
    h.creative_fluid_tank((11, y + 1, 8), "minecraft:water")
    h.creative_bin((11, y, 9), "mekanism:substrate", "south")
    tubes(h, [(12, y, 8)])
    end_tank(h, (13, y, 8), "elite")

    z = 10
    h.plaque((4, y, z), ["Sulfuric acid", "line: S > SO2", "> SO3 > H2SO4", "> HF > UF6"], "south")
    h.plaque((5, y, z), ["Chemical", "Oxidizer", "sulfur dust >", "sulfur dioxide"], "south")
    h.plaque((7, y, z), ["Rotary", "Condensentrator", "water > water", "vapour (north)"], "south")
    h.plaque((8, y, z), ["Chemical", "Infusers", "O2+SO2 > SO3", "SO3+vapour>acid"], "south")
    h.plaque((10, y, z), ["Electrolytic", "Separator", "water > H2 + O2", ""], "south")
    h.plaque((12, y, z), ["Chem. Dissolu-", "tion Chamber", "fluorite + acid", "> HF acid"], "south")
    h.plaque((14, y, z), ["Pressurized", "Reaction Chamb.", "H2+water+bio", "> ethene"], "south")
    h.plaque((15, y, z), ["Isotopic", "Centrifuge", "UF6 > fissile", "fuel"], "south")
    h.plaque((16, y, z), ["Infuser:", "HF + uranium", "oxide > UF6", ""], "south")


# ---- NE: pigments, painting, nucleosynthesis ---------------------------------------------------
def pigment_lines(h):
    y = 1
    # Red: bin > transporter > extractor facing south (item in from the west, pigment out east).
    feeder(h, (35, y, 6), (36, y, 6), "minecraft:red_dye", "west")
    machine(h, (37, y, 6), "pigment_extractor", "south")
    tubes(h, [(38, y, 6), (39, y, 6)])
    # Mixer facing south: left (west) input 1 = red, right (east) input 2 = yellow, front
    # (south) orange.
    machine(h, (40, y, 6), "pigment_mixer", "south")
    bounding(h, (40, y, 6))
    tubes(h, [(41, y, 6), (42, y, 6)])
    # Yellow: extractor facing north (item in from the east, pigment out west).
    machine(h, (43, y, 6), "pigment_extractor", "north")
    feeder(h, (45, y, 6), (44, y, 6), "minecraft:yellow_dye", "east")
    tubes(h, [(40, y, 7), (40, y, 8)])
    # Painting machine facing south: orange pigment in from the north, dye base from the west,
    # orange dye ejected east into a chest.
    machine(h, (40, y, 9), "painting_machine", "south", side_config=eject_items())
    feeder(h, (38, y, 9), (39, y, 9), "mekanism:dye_base", "west")
    h.creative_bin((41, y, 9), "minecraft:orange_dye", "south")

    z = 11
    h.plaque((37, y, z), ["Pigment", "Extractor", "red dye > red", "pigment"], "south")
    h.plaque((39, y, z), ["Pigment Mixer", "red + yellow", "> orange", ""], "south")
    h.plaque((41, y, z), ["Painting", "Machine", "dye base +", "orange > dye"], "south")
    h.plaque((43, y, z), ["Pigment", "Extractor", "yellow dye >", "yellow pigment"], "south")

    # Antiprotonic nucleosynthesizer facing south: antimatter from a creative tank behind it,
    # coal from the west, diamonds out of the east into a chest.
    h.creative_chemical_tank((40, y, 15), "mekanism:antimatter", "south")
    machine(h, (40, y, 16), "antiprotonic_nucleosynthesizer", "south", side_config=eject_items())
    feeder(h, (38, y, 16), (39, y, 16), "minecraft:coal", "west")
    h.creative_bin((41, y, 16), "minecraft:diamond", "south")
    h.plaque((40, y, 18), ["Antiprotonic", "Nucleosynthe-", "sizer: coal +", "antimatter>gem"], "south")


# ---- SW: chemical tanks and tubes of every tier, into the solar neutron activator --------------
def tank_tiers(h):
    y, z = 1, 36
    h.creative_chemical_tank((4, y, z), "mekanism:nuclear_waste", "east")
    x = 5
    for tier in ("basic", "advanced", "elite", "ultimate"):
        tubes(h, [(x, y, z), (x + 1, y, z)], tier)
        h.mek((x + 2, y, z), f"mekanism:{tier}_chemical_tank", {"facing": "east"})
        x += 3
    tubes(h, [(17, y, z)], "ultimate")
    # The activator: no power, open sky; waste in from the west, polonium out of its front.
    h.mek((18, y, z), "mekanism:solar_neutron_activator", {"facing": "south"})
    bounding(h, (18, y, z))
    tubes(h, [(18, y, z + 1)])
    end_tank(h, (18, y, z + 2))

    p = 34
    h.plaque((4, y, p), ["Creative", "chemical tank", "nuclear waste", ""], "north")
    for px, tier in ((7, "Basic"), (10, "Advanced"), (13, "Elite"), (16, "Ultimate")):
        h.plaque((px, y, p), [tier, "chemical tank", f"+ {tier.lower()}", "press. tubes"], "north")
    h.plaque((18, y, p), ["Solar Neutron", "Activator", "waste >", "polonium"], "north")
    h.plaque((19, y, z + 2), ["Polonium", "(ultimate", "chemical tank)", ""], "east")


# ---- SE: slurry washing and crystallizing; condensentrating ------------------------------------
def slurry_and_rotary(h):
    y, z = 1, 36
    h.creative_chemical_tank((33, y, z), "mekanism:dirty_iron", "east")
    # Washer facing south: slurry in from the west, water from above, clean slurry out east.
    machine(h, (34, y, z), "chemical_washer", "south")
    h.creative_fluid_tank((34, y + 1, z), "minecraft:water")
    tubes(h, [(35, y, z)])
    # Crystallizer facing south: clean slurry in from the west, crystals ejected east.
    machine(h, (36, y, z), "chemical_crystallizer", "south", side_config=eject_items())
    h.creative_bin((37, y, z), "mekanism:crystal_iron", "south")
    # Rotary condensentrator facing north, condensentrating (mode 0): oxygen in from the creative
    # tank at its front, liquid oxygen out of its right (west) face down a pipe into a second
    # one facing south, decondensentrating (mode 1): liquid oxygen in on its right (east) face,
    # oxygen out of its left (west) into a dumping tank.
    h.creative_chemical_tank((42, y, z - 1), "mekanism:oxygen", "south")
    machine(h, (42, y, z), "rotary_condensentrator", "north", mode=Byte(0))
    h.transmitter((41, y, z), "mekanism:basic_mechanical_pipe")
    machine(h, (40, y, z), "rotary_condensentrator", "south", mode=Byte(1))
    end_tank(h, (39, y, z), "basic")

    p = 33
    h.plaque((33, y, p), ["Creative tank", "dirty iron", "slurry", ""], "north")
    h.plaque((34, y, p), ["Chemical", "Washer", "dirty > clean", "slurry"], "north")
    h.plaque((36, y, p), ["Chemical", "Crystallizer", "clean slurry >", "iron crystals"], "north")
    h.plaque((40, y, p), ["Rotary", "Condensentrator", "liquid oxygen", "> oxygen gas"], "north")
    h.plaque((43, y, p), ["Rotary", "Condensentrator", "oxygen gas >", "liquid oxygen"], "north")


def build(h):
    standard_floor(h)
    acid_lines(h)
    pigment_lines(h)
    tank_tiers(h)
    slurry_and_rotary(h)
    # Open sky for the solar neutron activator.
    skylights(h, (16, 34, 20, 38))
    h.stop("3.1", (24, 1, 12), ["Acid lines:", "sulfur to UF6,", "fissile fuel"], "south")
    h.stop("3.2", (31, 1, 12), ["Pigments, the", "painting mach.,", "nucleosynth."], "south")
    h.stop("3.3", (24, 1, 31), ["Tank and tube", "tiers into the", "neutron activ."], "north")
    h.stop("3.4", (31, 1, 31), ["Slurries, two", "condensers in", "a loop"], "north")
