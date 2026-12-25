"""Hall 2: Energy. Every generator of the port running (solar, advanced solar, wind on a tall
tower, heat, bio, gas-burning), an induction matrix charged by a creative cube, universal cables
of the four tiers, the energy cubes of every tier, a laser into a laser amplifier and a chargepad.

Layout (hall-local x east, z south; aisles along x = 26..29 and z = 26..29 stay plain floor):

    NW: wind tower (8, 8) top at y 110 | basic solar (16, 21) | advanced solar (21, 20)
    NE: induction matrix 5x5x5 at x 40..44, z 8..12 | energy cube display z = 20, x 33..45
    SW: heat generator (8, 36) | bio generator (16, 36) | gas-burning generator (22, 36)
    SE: universal cable tiers z = 33, 37, 41, 45 (x 33..43) | laser (35, 50) | chargepad (45, 50)
        thermodynamic conductors z = 52 (x 33..45) | three Robits on chargepads x = 50, z 36, 40, 44

Every generator's cube gives into a resistive heater that burns the energy, so no cube fills and
no generator stops; the roof is open over the solars and the laser.
"""
from showcase import Byte, Int, IntArray, Long, item, chemicals, fluids, skylights, standard_floor

TIERS = ["basic", "advanced", "elite", "ultimate"]
CUBE_CAP = {"basic": 5_000, "advanced": 10_000, "elite": 25_000, "ultimate": 75_000}
CASING = "mekanism:steel_casing"


def cable(h, pos, tier="basic"):
    h.transmitter(pos, f"mekanism:{tier}_universal_cable")


def cube(h, pos, tier, facing, energy=0):
    """An energy cube (it gives energy out of its front only, so the front faces a load or air)."""
    if energy:
        h.mek(pos, f"mekanism:{tier}_energy_cube", {"facing": facing}, energy=Int(energy))
    else:
        h.mek(pos, f"mekanism:{tier}_energy_cube", {"facing": facing})


def heater(h, pos, facing, usage):
    """A resistive heater as a load: it takes energy through its left and right sides only."""
    h.mek(pos, "mekanism:resistive_heater", {"facing": facing, "active": "false"}, usage=Int(usage))


def bounding(h, main, offsets):
    """The bounding blocks a tall machine fills (src/bounding.rs `offsets`)."""
    x, y, z = main
    for dx, dy, dz in offsets:
        h.set((x + dx, y + dy, z + dz), "mekanism:bounding_block")


# ---- NW: solar and wind ---------------------------------------------------------------------
def wind_tower(h):
    x, z = 8, 8
    top = 110  # world y 173: the blades' top at 177 gives a multiplier of 3.07 (3 FE a tick)
    for cx in (x - 1, x + 1):
        for cz in (z - 1, z + 1):
            h.fill((cx, 1, cz), (cx, top - 2, cz), CASING)
    for cx in range(x - 1, x + 2):
        for cz in range(z - 1, z + 2):
            if (cx, cz) != (x, z):
                h.set((cx, top - 1, cz), CASING)
    # The generator gives energy out of its bottom (and front) down a cable column to a cube.
    cube(h, (x, 1, z), "ultimate", "south")
    heater(h, (x, 1, z + 1), "east", 100)  # its right side (north) faces the cube
    h.line((x, 2, z), "up", top - 2, "mekanism:basic_universal_cable")
    h.mek((x, top, z), "mekanismgenerators:wind_generator", {"facing": "south", "active": "false"})
    bounding(h, (x, top, z), [(0, dy, 0) for dy in range(1, 5)])
    h.plaque((x, 1, z + 3), ["Wind generator", "110 blocks up:", "cable > cube", "> heater"], facing="south")


def solars(h):
    # Basic solar: energy out of its bottom only, into the cube under it.
    cube(h, (16, 1, 21), "basic", "south")
    heater(h, (16, 1, 22), "east", 100)
    h.mek((16, 2, 21), "mekanismgenerators:solar_generator", {"active": "false"})
    h.plaque((16, 1, 24), ["Solar", "generator", "into a basic", "cube > heater"], facing="south")
    # Advanced solar: a pole and a 3x3 panel; energy out of its front (and bottom).
    main = (21, 1, 19)
    h.mek(main, "mekanismgenerators:advanced_solar_generator", {"facing": "south", "active": "false"})
    bounding(h, main, [(0, 1, 0)] + [(dx, 2, dz) for dx in (-1, 0, 1) for dz in (-1, 0, 1)])
    cube(h, (21, 1, 20), "elite", "east")
    heater(h, (22, 1, 20), "south", 100)  # its left side (west) faces the cube
    h.plaque((21, 1, 23), ["Advanced solar", "generator", "into an elite", "cube > heater"], facing="south")


# ---- SW: fuel generators --------------------------------------------------------------------
def generator_load(h, x, z, tier, usage):
    """Two cables south of a generator's front at (x, z), a cube, a heater burning it away."""
    cable(h, (x, 1, z + 1))
    cable(h, (x, 1, z + 2))
    cube(h, (x, 1, z + 3), tier, "east")
    heater(h, (x + 1, 1, z + 3), "south", usage)  # its left side (west) faces the cube


def heat_generator(h):
    x, z = 8, 36
    h.mek((x, 1, z), "mekanismgenerators:heat_generator", {"facing": "south", "active": "false"},
          fluids=fluids(("minecraft:lava", 1000)))
    # Lava on three sides (7 heat a side), held in a glass basin.
    for p in ((x - 1, 1, z), (x + 1, 1, z), (x, 0, z)):
        h.set(p, "minecraft:lava", {"level": "0"})
    for p in ((x - 2, 1, z), (x + 2, 1, z), (x - 1, 1, z - 1), (x + 1, 1, z - 1), (x, 1, z - 1), (x - 1, 1, z + 1), (x + 1, 1, z + 1)):
        h.set(p, "minecraft:glass")
    # A creative lava tank on top pours into its tank: it burns 100 mB a tick for 100 heat.
    h.creative_fluid_tank((x, 2, z), "minecraft:lava")
    generator_load(h, x, z, "elite", 200)
    h.plaque((x, 1, z - 3), ["Heat generator", "lava around,", "lava tank above", "-> cube, heater"], facing="north")


def bio_generator(h):
    x, z = 16, 36
    h.creative_bin((x, 1, z - 2), "mekanism:bio_fuel", facing="north")
    h.transmitter((x, 1, z - 1), "mekanism:basic_logistical_transporter", north="pull")
    h.mek((x, 1, z), "mekanismgenerators:bio_generator", {"facing": "south", "active": "false"},
          [item(0, "mekanism:bio_fuel", 64)], fluids=fluids(("mekanismgenerators:bioethanol", 576)))
    generator_load(h, x, z, "basic", 50)
    h.plaque((x + 1, 1, z - 3), ["Bio-generator", "bio fuel from a", "creative bin", "-> cube, heater"], facing="north")


def gas_generator(h):
    x, z = 22, 36
    h.creative_chemical_tank((x, 1, z - 1), "mekanism:ethene", "south")
    h.mek((x, 1, z), "mekanismgenerators:gas_burning_generator", {"facing": "south", "active": "false"},
          chemicals=chemicals(("mekanism:ethene", 1000)))
    generator_load(h, x, z, "advanced", 100)
    h.plaque((x - 1, 1, z - 3), ["Gas-burning", "generator", "on ethene", "-> cube, heater"], facing="north")


# ---- NE: induction matrix and the energy cubes ----------------------------------------------
def induction_matrix(h):
    x0, y0, z0, n = 40, 1, 8, 5
    lo, hi = (x0, y0, z0), (x0 + n - 1, y0 + n - 1, z0 + n - 1)
    providers = {(41, 3, 9): "basic", (43, 3, 9): "advanced", (41, 3, 11): "elite", (43, 3, 11): "ultimate"}
    for x in range(lo[0], hi[0] + 1):
        for y in range(lo[1], hi[1] + 1):
            for z in range(lo[2], hi[2] + 1):
                on = sum((x in (lo[0], hi[0]), y in (lo[1], hi[1]), z in (lo[2], hi[2])))
                if on >= 2:
                    h.set((x, y, z), "mekanism:induction_casing")
                elif on == 1:
                    h.set((x, y, z), "mekanism:structural_glass")
                elif (x, y, z) in providers:
                    h.set((x, y, z), f"mekanism:{providers[(x, y, z)]}_induction_provider")
                else:
                    h.set((x, y, z), f"mekanism:{TIERS[(x + y + z) % 4]}_induction_cell")
    # In: a creative cube into an input port on the west face.
    h.set((39, 1, 10), CASING)
    h.creative_cube((39, 2, 10), "east")
    h.set((40, 2, 10), "mekanism:induction_port", {"active": "false"})
    # Out: an output port on the south face into an ultimate cube, burnt by a heater.
    h.set((42, 2, 12), "mekanism:induction_port", {"active": "true"})
    h.set((42, 1, 13), CASING)
    h.set((43, 1, 13), CASING)
    cube(h, (42, 2, 13), "ultimate", "east")
    heater(h, (43, 2, 13), "south", 1000)
    h.plaque((40, 1, 15), ["Induction", "matrix 5x5x5", "creative cube", "-> input port"], facing="south")
    h.plaque((44, 1, 15), ["Output port", "-> ultimate", "cube -> heater", ""], facing="south")


def cube_display(h):
    for i, tier in enumerate(TIERS + ["creative"]):
        x = 33 + 3 * i
        if tier == "creative":
            h.creative_cube((x, 1, 20), "south")
        else:
            cube(h, (x, 1, 20), tier, "south", CUBE_CAP[tier])
        h.plaque((x, 1, 22), [tier.capitalize(), "energy cube", "(full)" if tier != "creative" else "(endless)", ""], facing="south")


# ---- SE: cables, laser, chargepad -----------------------------------------------------------
def cable_tiers(h):
    for i, tier in enumerate(TIERS):
        z = 33 + 4 * i
        h.creative_cube((33, 1, z), "east")
        h.line((34, 1, z), "east", 8, f"mekanism:{tier}_universal_cable")
        cube(h, (42, 1, z), tier, "east")
        heater(h, (43, 1, z), "south", 1000)
        h.plaque((31, 1, z), [tier.capitalize(), "universal", "cable", "-> cube, heater"], facing="west")


def laser(h):
    # Creative cube -> laser (east) -> amplifier firing up into the open sky. The block between
    # is kept free of players: glass under and over it (a block in the beam would be dug).
    # A laser takes energy at its back only.
    h.set((34, 1, 50), CASING)
    h.creative_cube((34, 2, 50), "east")
    h.set((35, 1, 50), CASING)
    h.mek((35, 2, 50), "mekanism:laser", {"facing": "east", "active": "false"})
    h.set((36, 1, 50), "minecraft:glass")
    h.set((36, 3, 50), "minecraft:glass")
    h.set((37, 1, 50), CASING)
    h.mek((37, 2, 50), "mekanism:laser_amplifier", {"facing": "up"})
    h.plaque((36, 1, 48), ["Laser", "-> laser", "amplifier,", "firing upwards"], facing="north")


def chargepad(h):
    h.creative_cube((45, 0, 50), "up")
    h.mek((45, 1, 50), "mekanism:chargepad", {"facing": "north", "active": "false"})
    h.plaque((45, 1, 48), ["Chargepad", "stand on it to", "charge your", "gear"], facing="north")


def conductors(h):
    """A resistive heater burning 5,000 J a tick into a line of thermodynamic conductors of the
    four tiers: they glow with the heat they carry."""
    z = 52
    h.creative_cube((32, 1, z), "east")
    heater(h, (33, 1, z), "south", 5000)  # its left side (west) faces the cube
    x = 34
    for tier in TIERS:
        for _ in range(3):
            h.transmitter((x, 1, z), f"mekanism:{tier}_thermodynamic_conductor")
            x += 1
    h.plaque((30, 1, z), ["Thermodynamic", "conductors:", "heater > 4", "tiers, glowing"], facing="west")


# (skin, name, what its smelter holds)
ROBITS = [("robit", "Robit", ("minecraft:raw_iron", 64)), ("pride", "Pride", None), ("trans", "Trans", None)]


def robits(h):
    """Three Robits on their chargepads (src/robit.rs). They have no owner, so anyone may open
    them and none walks off after a player; their home (without one a Robit is gone at once) is a
    world position, so the server summons them after placing the halls."""
    x = 50
    for i, (skin, name, smelts) in enumerate(ROBITS):
        pad = (x, 1, 36 + 4 * i)
        h.creative_cube((x, 0, pad[2]), "up")
        h.mek(pad, "mekanism:chargepad", {"facing": "west", "active": "false"})

        def nbt(world, pad=pad, skin=skin, name=name, smelts=smelts):
            look = {"owner_name": "", "skin": f"mekanism:{skin}", "manual": Byte(1),
                    "home": IntArray(world(pad)), "home_level": "minecraft:overworld"}
            inside = {"energy": Long(100_000)}
            if smelts:
                inside["items"] = [{"slot": Int(28), "item": {"id": smelts[0], "count": Int(smelts[1])}}]
            return {"PersistenceRequired": Byte(1), "CustomName": name, "horizon:attachments": {"mekanism": {
                "robit": {"value": look, "sync": Byte(1)}, "robit_inside": {"value": inside}}}}
        h.summon("mekanism:robit", (x + 0.5, 1.3, pad[2] + 0.5), (1919902313, i + 1), nbt, yaw=90.0)
    h.plaque((47, 1, 36), ["Robits on their", "chargepads:", "right-click one", "for its menus"], facing="west")
    h.plaque((47, 1, 40), ["It smelts,", "crafts, repairs", "and carries 27", "stacks"], facing="west")
    h.plaque((47, 1, 44), ["Skins: pick one", "in its menu.", "Yours follows", "you"], facing="west")


def build(h):
    standard_floor(h)
    # Sky over the solar panels and the amplifier's beam.
    skylights(h, (13, 17, 24, 24), (35, 48, 39, 52))
    conductors(h)
    h.stop("2.1", (24, 1, 9), ["Wind tower and", "solars, each", "into a heater"], "south")
    h.stop("2.2", (31, 1, 24), ["Induction", "matrix, energy", "cube tiers"], "south")
    h.stop("2.3", (24, 1, 31), ["Heat, bio and", "gas-burning", "generators"], "north")
    h.stop("2.4", (31, 1, 29), ["Cables, laser,", "chargepads,", "Robits"], "north")
    wind_tower(h)
    solars(h)
    heat_generator(h)
    bio_generator(h)
    gas_generator(h)
    induction_matrix(h)
    cube_display(h)
    cable_tiers(h)
    laser(h)
    chargepad(h)
    robits(h)
