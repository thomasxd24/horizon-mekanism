"""Hall 5: Multiblocks. A fission reactor burning slowly, an industrial turbine on creative steam,
a thermoelectric boiler, the supercritical phase shifter and a fusion reactor.

Map (x east, z south; y 1 unless said; aisles x 26..29 and z 26..29 stay plain floor):
  NW  x 3..12,  z 4..12  fission reactor 5x5x5 (x 4..8, z 6..10), plaque z 13
  NE  x 31..52, z 4..12  turbine 5x5x6 (x 33..37) | boiler (x 43..49), plaques z 13
  SW  x 4..14,  z 33..42 SPS 7x7x7 (x 6..12, z 36..42), plaques z 33 facing north
  SE  x 36..43, z 33..41 fusion reactor 5x5x5 (x 38..42, z 36..40), plaques z 33
  W   x 4..21,  z 16..23 an empty build pad with the `/mek build` commands on signs

Chemical outputs end in tanks dumping their excess; the energy the turbine and the fusion
reactor make is burnt by a resistive heater after their cubes, so nothing fills up.
"""
from showcase import Byte, Double, Int, Long, standard_floor

G = "mekanismgenerators:"


def cuboid(h, lo, hi, frame, face, special=None, inside=None, corner_data=None):
    """A multiblock box: `frame` on the edges, `face` (a block id) on the faces unless `special`
    {pos: (block, props, data)} says otherwise, `inside` {pos: (block, props, data)} within.
    `corner_data` goes into the lowest corner's block entity (where every port keeps state)."""
    special = dict(special or {})
    inside = dict(inside or {})
    for x in range(lo[0], hi[0] + 1):
        for y in range(lo[1], hi[1] + 1):
            for z in range(lo[2], hi[2] + 1):
                pos = (x, y, z)
                n = sum([x in (lo[0], hi[0]), y in (lo[1], hi[1]), z in (lo[2], hi[2])])
                if n == 0:
                    if pos in inside:
                        block, props, data = inside.pop(pos)
                        if data is None:
                            h.set(pos, block, props)
                        else:
                            h.mek(pos, block, props, **data)
                    continue
                if pos in special:
                    if n != 1:
                        raise ValueError(f"{pos} is not on a face")
                    block, props, data = special.pop(pos)
                    h.mek(pos, block, props, **(data or {}))
                elif pos == tuple(lo) and corner_data:
                    h.mek(pos, frame, None, **corner_data)
                elif n >= 2:
                    h.set(pos, frame)
                else:
                    h.set(pos, face)
    if special or inside:
        raise ValueError(f"parts outside the box: {special} {inside}")


def chem_tank(h, pos, facing, tier="ultimate"):
    """An output tank dumping its excess, so the multiblock never stops for a full tank."""
    h.mek(pos, f"mekanism:{tier}_chemical_tank", {"facing": facing}, dumping="dumping_excess")


def heater_load(h, pos, facing):
    """A resistive heater on a casing post burning a cube's output (1 MJ a tick), so the cube
    never fills and the generator before it keeps running."""
    x, y, z = pos
    h.mek(pos, "mekanism:resistive_heater", {"facing": facing, "active": "false"}, usage=Int(1_000_000))
    for py in range(1, y):
        h.set((x, py, z), "mekanism:steel_casing")


BUILDS = [
    ("boiler", ["Thermoelectric", "boiler"]),
    ("matrix", ["Induction", "matrix"]),
    ("tank", ["Dynamic tank", ""]),
    ("evaporation", ["Thermal evapo-", "ration plant"]),
    ("sps", ["Supercritical", "phase shifter"]),
    ("turbine", ["Industrial", "turbine"]),
    ("fission", ["Fission", "reactor"]),
    ("fusion", ["Fusion reactor", ""]),
]


def build_pad(h):
    """An empty pad to try `/mek build <name>` on: the command needs a player looking at a
    block, so the server can't run it here. A sign per structure names its command."""
    h.fill((4, 0, 16), (21, 0, 23), "mekanismadditions:purple_slick_plastic")
    h.fill((5, 0, 17), (20, 0, 22), "mekanismadditions:white_plastic")
    for i, (name, title) in enumerate(BUILDS):
        x = 5 + 2 * i
        h.plaque((x, 1, 24), title + [f"/mek build", name], facing="south")
    h.plaque((3, 1, 24), ["Look at the pad", "and type:", "/mek build", "<name> [empty]"], facing="south")


def build(h):
    standard_floor(h)
    fission(h)
    turbine(h)
    boiler(h)
    sps(h)
    fusion(h)
    build_pad(h)
    h.stop("5.1", (24, 1, 14), ["Fission reactor", "burning slowly", "water > steam"], "south")
    h.stop("5.2", (31, 1, 14), ["Turbine, boiler", "heated by", "heaters"], "south")
    h.stop("5.3", (24, 1, 31), ["Supercritical", "phase shifter:", "antimatter"], "north")
    h.stop("5.4", (31, 1, 31), ["Fusion reactor", "burning D-T", "since saved"], "north")


# ---- fission reactor (src/fission.rs) --------------------------------------------------------

def fission(h):
    """5x5x5, reactor glass faces, four 2-high fuel columns each under a control rod. Ports by
    their `mode` block property: input (fuel, water), output_coolant (steam), output_waste.
    The state lives in the lowest corner under `fission`; active, burning 0.1 mB/t (the
    default rate). A full steam tank is safe: steam past the tank is dumped while the water
    still boils (State::run), so it only heats if the water stops."""
    lo, hi = (4, 1, 6), (8, 5, 10)
    inside = {}
    for x, z in [(5, 7), (7, 7), (5, 9), (7, 9)]:
        inside[(x, 2, z)] = (G + "fission_fuel_assembly", None, None)
        inside[(x, 3, z)] = (G + "fission_fuel_assembly", None, None)
        inside[(x, 4, z)] = (G + "control_rod_assembly", None, None)
    port = G + "fission_reactor_port"
    special = {
        (6, 5, 8): (port, {"mode": "input"}, None),             # water, poured from above
        (4, 3, 8): (port, {"mode": "input"}, None),             # fissile fuel from the west
        (8, 2, 8): (port, {"mode": "output_coolant"}, None),    # steam out east
        (6, 2, 10): (port, {"mode": "output_waste"}, None),     # waste out south
    }
    state = {
        "fuel": Long(0), "waste": Long(0), "coolant": "", "coolant_amount": Long(0),
        "heated": "", "heated_amount": Long(0), "active": Byte(1), "force_disabled": Byte(0),
        "rate_limit": Double(0.1),
    }
    cuboid(h, lo, hi, G + "fission_reactor_casing", G + "reactor_glass", special, inside,
           corner_data={"fission": state})
    h.creative_fluid_tank((6, 6, 8), "minecraft:water", active=True)
    h.creative_chemical_tank((3, 3, 8), "mekanism:fissile_fuel", "east")
    h.set((3, 2, 8), "mekanism:steel_casing")
    h.set((3, 1, 8), "mekanism:steel_casing")
    chem_tank(h, (9, 2, 8), "east")       # steam
    h.set((9, 1, 8), "mekanism:steel_casing")
    chem_tank(h, (6, 2, 11), "south")     # nuclear waste
    h.set((6, 1, 11), "mekanism:steel_casing")
    h.plaque((6, 1, 13), ["Fission reactor", "5x5x5, burning", "0.1 mB/t: water", "-> steam, waste"])
    h.plaque((3, 1, 13), ["Fissile fuel in", "(creative tank)", "water poured", "in from above"])
    h.plaque((10, 1, 13), ["Steam (east)", "and nuclear", "waste (south)", "into tanks"])


# ---- industrial turbine (src/turbine.rs) -----------------------------------------------------

def turbine(h):
    """5x5x6: rotors (2 blades each) at y 2..3 in the middle, the rotational complex at y 4 with
    a full layer of pressure dispersers round it, nine electromagnetic coils on top (seven
    count), vents at the coil layer, no condensers (so no water to get rid of). Creative steam
    into the west valve; energy pushed out of every valve into the ultimate cube east."""
    x0, z0 = 33, 6
    lo, hi = (x0, 1, z0), (x0 + 4, 6, z0 + 4)
    cx, cz = x0 + 2, z0 + 2
    inside = {
        (cx, 2, cz): (G + "turbine_rotor", None, {"blades": Int(2)}),
        (cx, 3, cz): (G + "turbine_rotor", None, {"blades": Int(2)}),
        (cx, 4, cz): (G + "rotational_complex", None, None),
    }
    for x in range(cx - 1, cx + 2):
        for z in range(cz - 1, cz + 2):
            if (x, z) != (cx, cz):
                inside[(x, 4, z)] = ("mekanism:pressure_disperser", None, None)
            inside[(x, 5, z)] = (G + "electromagnetic_coil", None, None)
    special = {
        (x0, 2, cz): (G + "turbine_valve", None, None),
        (x0 + 4, 2, cz): (G + "turbine_valve", None, None),
        (cx, 5, z0): (G + "turbine_vent", None, None),
        (cx, 5, z0 + 4): (G + "turbine_vent", None, None),
    }
    cuboid(h, lo, hi, G + "turbine_casing", "mekanism:structural_glass", special, inside,
           corner_data={"turbine": {"steam": Long(0), "water": Long(0), "energy": Long(0)}})
    h.creative_chemical_tank((x0 - 1, 2, cz), "mekanism:steam", "east")
    h.set((x0 - 1, 1, cz), "mekanism:steel_casing")
    h.mek((x0 + 5, 2, cz), "mekanism:ultimate_energy_cube", {"facing": "east"})
    h.set((x0 + 5, 1, cz), "mekanism:steel_casing")
    heater_load(h, (x0 + 6, 2, cz), "south")  # its left side (west) faces the cube
    h.plaque((cx, 1, 13), ["Industrial", "turbine: steam", "-> energy, 4", "blades, 7 coils"])


# ---- thermoelectric boiler (src/boiler.rs) ---------------------------------------------------

def boiler(h):
    """5x5x6: five superheating elements (a plus) at y 2 in the water cavity, a full layer of
    pressure dispersers at y 3, steam cavity y 4..5. Valves by their `mode` property: water
    poured into the top one (input), steam out of the east one (output_steam). Heat from two
    resistive heaters against the west wall (heat goes in through any boiler block), each
    powered on its left/right side by a creative cube. When the steam tank is full it just
    stops boiling."""
    x0, z0 = 43, 6
    lo, hi = (x0, 1, z0), (x0 + 4, 6, z0 + 4)
    cx, cz = x0 + 2, z0 + 2
    inside = {}
    for x in range(cx - 1, cx + 2):
        for z in range(cz - 1, cz + 2):
            inside[(x, 3, z)] = ("mekanism:pressure_disperser", None, None)
            if x == cx or z == cz:
                inside[(x, 2, z)] = ("mekanism:superheating_element", None, None)
    special = {
        (cx, 6, cz): ("mekanism:boiler_valve", {"mode": "input"}, None),
        (x0 + 4, 5, cz): ("mekanism:boiler_valve", {"mode": "output_steam"}, None),
    }
    cuboid(h, lo, hi, "mekanism:boiler_casing", "mekanism:structural_glass", special, inside,
           corner_data={"boiler": {"water": Long(0), "steam": Long(0)}})
    h.creative_fluid_tank((cx, 7, cz), "minecraft:water", active=True)
    chem_tank(h, (x0 + 5, 5, cz), "east")
    h.fill((x0 + 5, 1, cz), (x0 + 5, 4, cz), "mekanism:steel_casing")
    # Heaters facing west: energy only on their north/south sides.
    h.creative_cube((x0 - 1, 1, cz - 2), "south")
    h.mek((x0 - 1, 1, cz - 1), "mekanism:resistive_heater", {"facing": "west", "active": "false"}, usage=Int(200_000))
    h.mek((x0 - 1, 1, cz), "mekanism:resistive_heater", {"facing": "west", "active": "false"}, usage=Int(200_000))
    h.creative_cube((x0 - 1, 1, cz + 1), "north")
    h.plaque((cx, 1, 13), ["Thermoelectric", "boiler: heat +", "water -> steam", "(5 elements)"])
    h.plaque((x0 - 1, 1, 13), ["Resistive", "heaters heat", "the boiler"])


# ---- supercritical phase shifter (src/sps.rs) ------------------------------------------------

SPS_GRID = [
    [0, 0, 1, 1, 1, 0, 0],
    [0, 1, 2, 2, 2, 1, 0],
    [1, 2, 2, 2, 2, 2, 1],
    [1, 2, 2, 2, 2, 2, 1],
    [1, 2, 2, 2, 2, 2, 1],
    [0, 1, 2, 2, 2, 1, 0],
    [0, 0, 1, 1, 1, 0, 0],
]


def sps_cell(lo, p):
    """The grid value of a shell position (sps.rs `face`: x walls first, then z, then y), or
    None inside."""
    r = [p[i] - lo[i] for i in range(3)]
    if r[0] in (0, 6):
        return SPS_GRID[r[2]][r[1]]
    if r[2] in (0, 6):
        return SPS_GRID[r[0]][r[1]]
    if r[1] in (0, 6):
        return SPS_GRID[r[0]][r[2]]
    return None


def sps(h):
    """7x7x7 on Mekanism's grid: free corners, sps_casing rings, structural glass middles.
    Two input ports on the west face each with a supercharged coil right behind it: one takes
    polonium, one energy (only coil-backed ports pass energy on). An output port (`active` =
    true) on the east face pushes antimatter into a tank. State: the casing at the middle of the
    lowest west edge."""
    lo = (6, 1, 36)
    port_in_energy, port_in_polonium = (6, 2, 39), (6, 2, 38)
    port_out = (12, 2, 39)
    ports = {
        port_in_energy: {"active": "false"},
        port_in_polonium: {"active": "false"},
        port_out: {"active": "true"},
    }
    for x in range(lo[0], lo[0] + 7):
        for y in range(lo[1], lo[1] + 7):
            for z in range(lo[2], lo[2] + 7):
                p = (x, y, z)
                g = sps_cell(lo, p)
                if g is None or g == 0:
                    continue
                if p in ports:
                    if g != 2:
                        raise ValueError(f"SPS port {p} off the grid")
                    h.mek(p, "mekanism:sps_port", ports[p])
                elif g == 1:
                    h.set(p, "mekanism:sps_casing")
                else:
                    h.set(p, "mekanism:structural_glass")
    h.mek((7, 2, 39), "mekanism:supercharged_coil")
    h.mek((7, 2, 38), "mekanism:supercharged_coil")
    h.creative_cube((5, 2, 39), "east")
    h.creative_chemical_tank((5, 2, 38), "mekanism:polonium", "east")
    h.set((5, 1, 39), "mekanism:steel_casing")
    h.set((5, 1, 38), "mekanism:steel_casing")
    chem_tank(h, (13, 2, 39), "east")
    h.set((13, 1, 39), "mekanism:steel_casing")
    h.plaque((9, 1, 33), ["Supercritical", "phase shifter:", "polonium + 1MJ", "-> antimatter"], facing="north")
    h.plaque((4, 1, 33), ["Creative cube", "and polonium", "into 2 coil", "ports (west)"], facing="north")
    h.plaque((14, 1, 33), ["Antimatter out", "(east port)", "1 mB per", "1000 polonium"], facing="north")


# ---- fusion reactor (src/fusion.rs) ----------------------------------------------------------

FUSION_GRID = [[0, 0, 1, 0, 0], [0, 1, 2, 1, 0], [1, 2, 2, 2, 1], [0, 1, 2, 1, 0], [0, 0, 1, 0, 0]]


def fusion(h):
    """5x5x5 on Mekanism's grid (frames, reactor glass crosses, the controller at the middle of
    the top). Ports: input (`active` false) take water from above, deuterium from the west,
    tritium from the east; outputs (`active` true) push steam south into a tank and energy
    north into a cube. The controller keeps the state: saved already burning (plasma at
    150 MK, 10 mB of D-T as a hohlraum would give), injecting 2 mB/t, which fusion.rs runs
    as lit (State::run_with burns while plasma >= 100 MK and `burning`)."""
    lo = (38, 1, 36)
    cx, cz, top = lo[0] + 2, lo[2] + 2, lo[1] + 4
    port = G + "fusion_reactor_port"
    parts = {
        (cx - 1, top, cz): (port, {"active": "false"}),          # water from above
        (lo[0], lo[1] + 2, cz): (port, {"active": "false"}),     # deuterium, west
        (lo[0] + 4, lo[1] + 2, cz): (port, {"active": "false"}),  # tritium, east
        (cx, lo[1] + 1, lo[2] + 4): (port, {"active": "true"}),   # steam out, south
        (cx, lo[1] + 1, lo[2]): (port, {"active": "true"}),       # energy out, north
        (cx, lo[1] + 3, lo[2] + 4): (G + "laser_focus_matrix", None),
        (cx, lo[1] + 3, lo[2]): (G + "laser_focus_matrix", None),
    }
    state = {
        "plasma": Double(1.5e8), "case": Double(0.0), "burning": Byte(1), "rate": Int(2),
        "deuterium": Long(1000), "tritium": Long(1000), "fuel": Long(10),
        "water": Long(0), "steam": Long(0), "energy": Long(0), "hohlraum": Long(-1),
    }
    for x in range(lo[0], lo[0] + 5):
        for y in range(lo[1], lo[1] + 5):
            for z in range(lo[2], lo[2] + 5):
                p = (x, y, z)
                r = (x - lo[0], y - lo[1], z - lo[2])
                axis = next((i for i in range(3) if r[i] in (0, 4)), None)
                if axis is None:
                    continue
                a, b = [r[i] for i in range(3) if i != axis]
                g = FUSION_GRID[a][b]
                if g == 0:
                    continue
                if p == (cx, top, cz):
                    h.mek(p, G + "fusion_reactor_controller", None, fusion=state)
                elif p in parts:
                    if g != 2:
                        raise ValueError(f"fusion part {p} off the grid")
                    block, props = parts.pop(p)
                    h.mek(p, block, props)
                elif g == 1:
                    h.set(p, G + "fusion_reactor_frame")
                else:
                    h.set(p, G + "reactor_glass")
    if parts:
        raise ValueError(f"fusion parts not placed: {parts}")
    h.creative_fluid_tank((cx - 1, top + 1, cz), "minecraft:water", active=True)
    h.creative_chemical_tank((lo[0] - 1, lo[1] + 2, cz), "mekanismgenerators:deuterium", "east")
    h.fill((lo[0] - 1, 1, cz), (lo[0] - 1, lo[1] + 1, cz), "mekanism:steel_casing")
    h.creative_chemical_tank((lo[0] + 5, lo[1] + 2, cz), "mekanismgenerators:tritium", "west")
    h.fill((lo[0] + 5, 1, cz), (lo[0] + 5, lo[1] + 1, cz), "mekanism:steel_casing")
    chem_tank(h, (cx, lo[1] + 1, lo[2] + 5), "south")
    h.mek((cx, lo[1] + 1, lo[2] - 1), "mekanism:ultimate_energy_cube", {"facing": "north"})
    heater_load(h, (cx, lo[1] + 1, lo[2] - 2), "east")  # its left side (south) faces the cube
    h.set((cx, 1, lo[2] + 5), "mekanism:steel_casing")
    h.set((cx, 1, lo[2] - 1), "mekanism:steel_casing")
    h.plaque((cx, 1, 33), ["Fusion reactor", "burning D-T,", "2 mB/t: heat ->", "steam + energy"], facing="north")
    h.plaque((lo[0] - 2, 1, 33), ["Deuterium in", "(west) and", "tritium (east)"], facing="north")
