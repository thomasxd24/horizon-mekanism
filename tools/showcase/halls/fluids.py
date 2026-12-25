"""Hall 4: Fluids. Two thermal evaporation plants (water -> brine -> lithium) under skylights, a
5x5x5 glass dynamic tank filled by an electric pump over a water pool, a closed lava loop (a pump
takes lava out of a trough, a fluidic plenisher puts it back), the four mechanical pipe tiers
carrying water round a loop of the four fluid tank tiers, a fluid tank display, a dark booth lit
by a lava tank and a nutritional liquifier pouring paste through a plenisher into a pit.

Map (x east, z south; y 1 unless said):
  z 4..10   x 3..24  evaporation plant A (x 4..7) and B (x 15..18), brine tank (11,6),
                     lithium store dynamic tank (x 21..23)
            x 31..47 creative water -> 5x5x5 dynamic tank (x 33..37) <- pump over pool (x 42..46)
  z 12      plaques facing the aisle z 13..15
  z 38..42  x 4..8   lava loop: trough (y -1) under a glass floor, plenisher (5) and pump (6)
  z 34..46  x 34..44 pipe loop of tanks; x 47..51 liquifier over a paste pit (x 43..51, z 36..44,
                     y -11..-1); z 48 tank display, plaques z 50; dark booth x 45..49, z 45..49
"""
from showcase import Byte, Double, Int, Long, fluids, item, skylights, standard_floor, upgrade

# ---- helpers ---------------------------------------------------------------------------------

EVAP_BLOCK = "mekanism:thermal_evaporation_block"
SOLAR = "mekanismgenerators:advanced_solar_generator"
BOUNDING = "mekanism:bounding_block"


def solar(h, pos):
    """An advanced solar generator with its bounding blocks (src/bounding.rs, Footprint::Solar:
    one above, then 3x3 two above), which a template doesn't place by itself."""
    x, y, z = pos
    h.mek(pos, SOLAR, {"facing": "north"})
    h.set((x, y + 1, z), BOUNDING)
    for dx in (-1, 0, 1):
        for dz in (-1, 0, 1):
            h.set((x + dx, y + 2, z + dz), BOUNDING)


def evaporation_tower(h, x0, z0, height, controller, controller_facing, valves, state):
    """A 4 x height x 4 tower (src/evaporation.rs `find`): bottom layer and vertical edges plain
    blocks, other wall blocks block/valve/controller, top layer a ring with the 2x2 middle open
    and an advanced solar generator on each top corner. `state` pre-fills the `evaporation`
    compound kept in the lowest corner's block entity."""
    top = height
    special = {controller: ("mekanism:thermal_evaporation_controller", {"facing": controller_facing, "active": "false"})}
    for v in valves:
        special[v] = ("mekanism:thermal_evaporation_valve", None)
    for x in range(x0, x0 + 4):
        for z in range(z0, z0 + 4):
            xw, zw = x in (x0, x0 + 3), z in (z0, z0 + 3)
            for y in range(1, top + 1):
                pos = (x, y, z)
                if y == top:
                    if xw and zw:
                        solar(h, pos)
                    elif xw or zw:
                        h.set(pos, EVAP_BLOCK)
                    continue
                n = int(xw) + int(zw) + int(y == 1)
                if n == 0:
                    continue  # air inside
                if pos in special:
                    if n != 1:
                        raise ValueError(f"evaporation part {pos} must be on a wall face")
                    block, props = special.pop(pos)
                    h.mek(pos, block, props)
                elif (x, y, z) == (x0, 1, z0):
                    h.mek(pos, EVAP_BLOCK, None, evaporation=state)
                else:
                    h.set(pos, EVAP_BLOCK)
    if special:
        raise ValueError(f"evaporation parts outside the walls: {special}")


def evap_state(input_id, input_amount, temperature):
    return {
        "input": input_id,
        "input_amount": Long(input_amount),
        "output": "",
        "output_amount": Long(0),
        "temperature": Double(temperature),
        "progress": Int(0),
    }


def dynamic_tank(h, lo, hi, valves, fluid=None, amount=0):
    """A hollow cuboid (src/dynamic_tank.rs, src/cuboid.rs): casing on every edge, structural
    glass on the faces except the `valves`, air inside. The contents live in the lowest corner's
    block entity under `dynamic_tank` {fluid, chemical, amount}."""
    valves = set(valves)
    for x in range(lo[0], hi[0] + 1):
        for y in range(lo[1], hi[1] + 1):
            for z in range(lo[2], hi[2] + 1):
                on = [x in (lo[0], hi[0]), y in (lo[1], hi[1]), z in (lo[2], hi[2])]
                n = sum(on)
                pos = (x, y, z)
                if n == 0:
                    continue
                if n >= 2:
                    if pos == tuple(lo) and fluid:
                        h.mek(pos, "mekanism:dynamic_tank", None,
                              dynamic_tank={"fluid": fluid, "chemical": "", "amount": Long(amount)})
                    else:
                        h.set(pos, "mekanism:dynamic_tank")
                elif pos in valves:
                    valves.discard(pos)
                    h.mek(pos, "mekanism:dynamic_valve")
                else:
                    h.set(pos, "mekanism:structural_glass")
    if valves:
        raise ValueError(f"dynamic tank valves not on a face: {valves}")


def tank(h, pos, tier, fluid=None, amount=0, active=False):
    data = {"fluids": fluids((fluid, amount))} if fluid else {}
    h.mek(pos, f"mekanism:{tier}_fluid_tank", {"active": "true" if active else "false"}, **data)


def pipe(h, pos, tier, **modes):
    h.transmitter(pos, f"mekanism:{tier}_mechanical_pipe", **modes)


# ---- the hall --------------------------------------------------------------------------------

def build(h):
    standard_floor(h)
    # Open sky over the evaporation plants' solar panels.
    skylights(h, (2, 3, 9, 10), (13, 3, 20, 10))
    evaporation(h)
    dynamic_and_pump(h)
    plenisher(h)
    pipe_loop(h)
    tank_display(h)
    liquifier(h)
    h.stop("4.1", (24, 1, 14), ["Thermal evapo-", "ration: water >", "brine > lithium"], "south")
    h.stop("4.2", (31, 1, 14), ["Dynamic tank", "filled by a", "pump, a pool"], "south")
    h.stop("4.3", (24, 1, 31), ["Pump and", "plenisher", "moving lava"], "north")
    h.stop("4.4", (31, 1, 31), ["Pipe tiers,", "glowing lava", "tanks, liquify"], "north")


def evaporation(h):
    # Plant A: water -> brine. 4x5x4 at x 4..7, z 5..8; solars on the top corners (y 5).
    evaporation_tower(h, 4, 5, 5, controller=(5, 3, 8), controller_facing="south",
                      valves=[(6, 2, 8), (7, 2, 6)], state=evap_state("minecraft:water", 200_000, 800.0))
    # Water in: creative tank (idle) <- pull pipe, up into the south valve.
    h.creative_fluid_tank((6, 1, 10), "minecraft:water", active=False)
    pipe(h, (6, 1, 9), "elite", south="pull")
    pipe(h, (6, 2, 9), "elite")
    # A resistive heater against the bottom wall, powered on its left (west) face.
    h.mek((5, 1, 9), "mekanism:resistive_heater", {"facing": "south", "active": "false"})
    h.creative_cube((4, 1, 9), "east")
    # Brine out of the east valve -> elite tank (buffer) -> plant B's west valve.
    pipe(h, (8, 2, 6), "advanced", west="pull")
    for x in (9, 10, 11):
        pipe(h, (x, 2, 6), "advanced")
    tank(h, (11, 1, 6), "elite", "mekanism:brine", 16_000)
    pipe(h, (12, 1, 6), "advanced", west="pull")
    pipe(h, (13, 1, 6), "advanced")
    pipe(h, (14, 1, 6), "advanced")
    pipe(h, (14, 2, 6), "advanced")
    # Plant B: brine -> lithium. x 15..18, z 5..8.
    evaporation_tower(h, 15, 5, 5, controller=(16, 3, 8), controller_facing="south",
                      valves=[(15, 2, 6), (18, 2, 6)], state=evap_state("mekanism:brine", 50_000, 800.0))
    h.mek((16, 1, 9), "mekanism:resistive_heater", {"facing": "south", "active": "false"})
    h.creative_cube((15, 1, 9), "east")
    # Lithium out of the east valve into a 3x3x3 glass dynamic tank (432,000 buckets: never full).
    pipe(h, (19, 2, 6), "basic", west="pull")
    pipe(h, (20, 2, 6), "basic")
    dynamic_tank(h, (21, 1, 5), (23, 3, 7), valves=[(21, 2, 6)], fluid="mekanism:lithium", amount=150_000_000)

    h.plaque((6, 1, 12), ["Thermal evap.", "plant A:", "water -> brine", "solar + heater"])
    h.plaque((11, 1, 12), ["Brine buffer", "(elite tank)"])
    h.plaque((17, 1, 12), ["Thermal evap.", "plant B:", "brine->lithium", "solar + heater"])
    h.plaque((22, 1, 12), ["Dynamic tank", "3x3x3 lithium", "store"])


def dynamic_and_pump(h):
    # The 5x5x5 dynamic tank, glass walls, 30% full of water, filled through its east valve by
    # the pump only (it takes days to fill). The creative tank beside it is only on show: piped
    # in, it would fill the tank within the hour and stop the pump.
    dynamic_tank(h, (33, 1, 4), (37, 5, 8), valves=[(33, 2, 6), (37, 3, 6)],
                 fluid="minecraft:water", amount=600_000_000)
    h.creative_fluid_tank((31, 1, 6), "minecraft:water", active=False)
    # Water pool (sources at y -1..0; water source conversion keeps it from emptying).
    for x in range(42, 47):
        for z in range(4, 9):
            for y in (-1, 0):
                h.set((x, y, z), "minecraft:water", {"level": "0"})
    h.mek((44, 1, 6), "mekanism:electric_pump", {"facing": "south", "active": "false"}, [upgrade(3, "speed", 4)])
    h.creative_cube((44, 1, 5), "south")  # a pump takes energy at its back only
    # The pump pushes up into an ultimate tank; a pipe pulls it on into the dynamic tank.
    tank(h, (44, 2, 6), "ultimate", "minecraft:water", 64_000)
    pipe(h, (44, 3, 6), "ultimate", down="pull")
    for x in range(38, 44):
        pipe(h, (x, 3, 6), "ultimate")

    h.plaque((31, 1, 12), ["Creative fluid", "tank (water)", "on show"])
    h.plaque((35, 1, 12), ["Dynamic tank", "5x5x5, glass", "water in from", "the pump"])
    h.plaque((44, 1, 12), ["Electric pump", "over a water", "pool -> tank", "-> dynamic tank"])


def plenisher(h):
    """A closed lava loop: a glass trough (x 5..7, z 41, y -1) of lava under a glass floor. An
    electric pump over its middle takes lava out of the block beside it under the plenisher
    (the pump searches round the sources it took) and pushes it up a pipe back to a fluidic
    plenisher, which puts it back into that block: a finished plenisher refills the block below
    it (src/plenisher.rs `operate`). Speed upgrades make the plenisher refill faster than the
    pump empties, so the pump always finds a source and both keep working for ever."""
    for x in range(4, 9):
        for z in range(40, 43):
            for y in (-2, -1):
                wall = x in (4, 8) or z in (40, 42) or y == -2
                h.set((x, y, z), "minecraft:glass" if wall else "minecraft:lava", None if wall else {"level": "0"})
    h.fill((4, 0, 40), (8, 0, 42), "minecraft:glass")
    plen, pump = (5, 0, 41), (6, 0, 41)
    h.mek(plen, "mekanism:fluidic_plenisher", {"facing": "north", "active": "false"},
          [upgrade(3, "speed", 8)], fluids=fluids(("minecraft:lava", 10_000)), finished=Byte(1))
    h.creative_cube((5, 0, 42), "north")
    h.mek(pump, "mekanism:electric_pump", {"facing": "north", "active": "false"})
    h.creative_cube((6, 0, 42), "north")
    # The pump pushes up into a pipe that carries the lava back over the plenisher's top.
    pipe(h, (6, 1, 41), "basic")
    pipe(h, (5, 1, 41), "basic")
    h.plaque((4, 1, 38), ["Fluidic", "plenisher: puts", "lava back into", "the trough"], facing="north")
    h.plaque((7, 1, 38), ["Electric pump", "takes lava out", "and pipes it", "back (west)"], facing="north")
    h.plaque((6, 1, 36), ["A closed loop:", "pump > pipe >", "plenisher >", "lava, forever"], facing="north")


def pipe_loop(h):
    # Four tanks at the corners of a loop, each pipe tier pulling from one into the next; the
    # basic pipe (250 mB/t) is the bottleneck, so water keeps circling for ever.
    b, a, e, u = (34, 1, 36), (44, 1, 36), (44, 1, 42), (34, 1, 42)
    tank(h, b, "basic", "minecraft:water", 32_000)
    tank(h, a, "advanced", "minecraft:water", 40_000)
    tank(h, e, "elite", "minecraft:water", 60_000)
    tank(h, u, "ultimate")
    for x in range(35, 44):  # basic -> advanced
        pipe(h, (x, 1, 36), "advanced", **({"west": "pull"} if x == 35 else {}))
    for z in range(37, 42):  # advanced -> elite
        pipe(h, (44, 1, z), "elite", **({"north": "pull"} if z == 37 else {}))
    for x in range(43, 34, -1):  # elite -> ultimate
        pipe(h, (x, 1, 42), "ultimate", **({"east": "pull"} if x == 43 else {}))
    for z in range(41, 36, -1):  # ultimate -> basic
        pipe(h, (34, 1, z), "basic", **({"south": "pull"} if z == 41 else {}))
    h.plaque((39, 1, 34), ["Mechanical", "pipes: 4 tiers", "in a loop of", "fluid tanks"], facing="north")


def tank_display(h):
    h.creative_fluid_tank((34, 1, 48), "minecraft:lava", active=False)
    tank(h, (36, 1, 48), "basic", "minecraft:lava", 32_000)
    tank(h, (38, 1, 48), "advanced", "minecraft:water", 40_000)
    tank(h, (40, 1, 48), "elite", "minecraft:lava", 100_000)
    tank(h, (42, 1, 48), "ultimate", "minecraft:water", 256_000)
    h.plaque((34, 1, 50), ["Creative", "fluid tank"])
    h.plaque((39, 1, 50), ["Fluid tanks:", "basic, advanced", "elite, ultimate", "lava ones glow"])
    # A dark booth (no sky) lit only by the lava in a fluid tank: a tank's light is its
    # fluid's (lava 15).
    for x in range(45, 50):
        for z in range(45, 50):
            for y in range(1, 5):
                wall = x in (45, 49) or z in (45, 49) or y == 4
                door = z == 45 and 46 <= x <= 48 and y <= 2
                if wall and not door:
                    h.deco((x, y, z), "mekanismadditions:black_plastic")
    tank(h, (47, 1, 47), "elite", "minecraft:lava", 64_000)
    h.plaque((44, 1, 44), ["Dark booth: the", "lava tank in it", "lights it up", "(light 15)"], facing="north")


def liquifier(h):
    """Liquifier facing north: bread in on its left (east) face from a creative bin, paste out
    of its right (west) face (ejecting by default, src/sides.rs) down a pipe into a fluidic
    plenisher in the floor, which pours it into a glass-roofed pit under the hall (9x9, 11 deep:
    891 buckets, about five hours of the liquifier's 2.5 mB a tick) instead of a tank that would
    fill in one."""
    h.mek((49, 1, 40), "mekanism:nutritional_liquifier", {"facing": "north", "active": "false"})
    h.creative_cube((49, 1, 41), "north")
    h.transmitter((50, 1, 40), "mekanism:basic_logistical_transporter", east="pull")
    h.creative_bin((51, 1, 40), "minecraft:bread", facing="west")
    pipe(h, (48, 1, 40), "basic")
    pipe(h, (47, 1, 40), "basic")
    lo, hi = (43, -11, 36), (51, -1, 44)
    for x in range(lo[0] - 1, hi[0] + 2):
        for z in range(lo[2] - 1, hi[2] + 2):
            for y in range(lo[1] - 1, 1):
                wall = x in (lo[0] - 1, hi[0] + 1) or z in (lo[2] - 1, hi[2] + 1) or y == lo[1] - 1
                if y == 0:
                    h.set((x, y, z), "minecraft:glass")
                else:
                    h.set((x, y, z), "minecraft:glass" if wall else "minecraft:air")
    h.mek((47, 0, 40), "mekanism:fluidic_plenisher", {"facing": "north", "active": "false"})
    h.creative_cube((47, 0, 41), "north")  # as a plenisher does
    h.plaque((49, 1, 38), ["Nutritional", "liquifier:", "bread -> paste", "-> plenisher"], facing="north")
    h.plaque((47, 1, 38), ["Look down: the", "plenisher fills", "a pit below", "with paste"], facing="north")
