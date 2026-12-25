"""Hall 8, Additions and decoration: Mekanism Additions' plastic in all 18 colours and every
form (a colour gallery), glow panels of every colour, balloons, baby-mob spawn eggs and the
walkie-talkie in frames, obsidian TNT behind glass, a rainbow, balloons tied to plastic fences,
the seven baby mobs in glass pens, and an arch at the entrance from Hall 1.

Map (x east, z south):

    z 2-3   aisle                     | x 34: frame wall (z 4..23):
    z 4,5   colour rows (pairs)       |   west face: glow panels, all colours
    z 6-7   aisle                     |   east face: balloons, spawn eggs, walkie-talkie
    ...     x 6..20 one block per form| x 42..48 z 6..10: obsidian TNT in a glass case
    z 36,37 last pair; z 38-39 aisle  | x 40..48 z 15..21: balloon room, stand lifted at (50, 18)
                                      | x 52..53 z 24..31: entrance arch (plaza side),
    z 46    rainbow arc (x 18..36)    |   plastic road z 27..28 from the arch to x 22
    z 51    balloons tied to fences   | x 47..50 z 33..47: baby mob pens, seen from the west
            (x 8..44)                 |
"""
from showcase import Byte, Int, IntArray, LongArray, entity_uuid, standard_floor

COLOURS = ["red", "dark_red", "orange", "yellow", "lime", "green", "cyan", "aqua", "light_blue",
           "blue", "purple", "magenta", "pink", "brown", "white", "light_gray", "gray", "black"]
NAMES = {c: c.replace("_", " ").capitalize() for c in COLOURS}

# (id suffix template, block state properties) in gallery order, x = 6 + index.
FORMS = [
    ("{c}_plastic", None),
    ("{c}_slick_plastic", None),
    ("{c}_plastic_glow", None),
    ("{c}_plastic_transparent", None),
    ("{c}_reinforced_plastic", None),
    ("{c}_plastic_road", None),
    ("{c}_plastic_stairs", "stairs"),
    ("{c}_plastic_slab", None),
    ("{c}_plastic_glow_stairs", "stairs"),
    ("{c}_plastic_glow_slab", None),
    ("{c}_plastic_transparent_stairs", "stairs"),
    ("{c}_plastic_transparent_slab", None),
    ("{c}_plastic_fence", None),
    ("{c}_plastic_fence_gate", "gate"),
    ("{c}_glow_panel", "panel"),
]
BALLOONS = ["aqua", "black", "blue", "brown", "cyan", "dark_red", "gray", "green", "light_blue", "light_gray",
            "lime", "magenta", "orange", "pink", "purple", "red", "white", "yellow"]
EGGS = ["baby_creeper", "baby_skeleton", "baby_stray", "baby_wither_skeleton", "baby_bogged", "baby_parched",
        "baby_enderman"]

A = "mekanismadditions:"


def gallery(h):
    for i, c in enumerate(COLOURS):
        z = 4 + (i // 2) * 4 + (i % 2)
        aisle = "north" if i % 2 == 0 else "south"  # the row is seen from the aisle on this side
        for j, (form, kind) in enumerate(FORMS):
            x = 6 + j
            props = None
            if kind == "stairs":
                props = {"facing": "south" if aisle == "north" else "north"}  # steps rise away from the viewer
            elif kind == "gate":
                props = {"facing": aisle}
            elif kind == "panel":
                props = {"facing": "up"}
            h.set((x, 1, z), A + form.format(c=c), props)
        h.plaque((5, 1, z), [NAMES[c], "plastic", "", ""], facing=aisle)
    h.plaque((22, 1, 3), ["Plastic gallery", "18 colours x 15", "forms: block to", "glow panel"], facing="north")
    h.plaque((22, 1, 6), ["West to east:", "block, slick,", "glow, clear...", "fence, panel"], facing="south")


def panels_and_frames(h):
    wall = A + "black_plastic"
    h.fill((34, 1, 4), (34, 4, 23), wall)
    h.fill((34, 5, 4), (34, 5, 23), A + "white_plastic_glow")
    # West face: a glow panel of every colour, and one on top of each wall block facing up.
    for i, c in enumerate(COLOURS):
        z = 4 + i
        h.set((33, 2, z), A + f"{c}_glow_panel", {"facing": "west"})
        h.set((34, 6, z), A + f"{c}_glow_panel", {"facing": "up"})
    h.plaque((31, 1, 13), ["Glow panels", "every colour", "(also on top", "of the wall)"], facing="west")

    # East face: balloons, spawn eggs and the walkie-talkie in fixed glow frames.
    for i, b in enumerate(BALLOONS):
        h.item_frame((35, 3, 4 + i), "east", A + f"{b}_balloon")
    for i, e in enumerate(EGGS):
        h.item_frame((35, 2, 5 + i), "east", A + f"{e}_spawn_egg")
    h.item_frame((35, 2, 14), "east", A + "walkie_talkie")
    h.item_frame((35, 2, 16), "east", A + "obsidian_tnt")
    h.plaque((37, 1, 6), ["Baby mob", "spawn eggs", "(lower row)", ""], facing="east")
    h.plaque((37, 1, 12), ["Balloons", "(upper row)", "", ""], facing="east")
    h.plaque((37, 1, 15), ["Walkie-talkie", "Obsidian TNT", "", ""], facing="east")


def tnt_case(h):
    # Obsidian TNT on an obsidian plinth inside a glass case: placed unlit (default state).
    x0, x1, z0, z1 = 42, 48, 6, 10
    h.fill((x0, 1, z0), (x1, 4, z1), "minecraft:glass")
    h.fill((x0 + 1, 1, z0 + 1), (x1 - 1, 3, z1 - 1), "minecraft:air")
    h.fill((x0 + 1, 1, z0 + 1), (x1 - 1, 1, z1 - 1), "minecraft:obsidian")
    for x in (x0 + 2, x0 + 3, x0 + 4):
        h.set((x, 2, z0 + 2), A + "obsidian_tnt")
    h.set((x0 + 3, 3, z0 + 2), A + "obsidian_tnt")
    h.plaque((45, 1, 12), ["Obsidian TNT", "not lit: behind", "glass", ""], facing="south")


def arch(h):
    """The arch at the east entrance (towards the plaza), over a white path into the hall."""
    for z in (24, 31):
        h.fill((52, 1, z), (53, 5, z), A + "pink_reinforced_plastic")
        h.set((52, 6, z), A + "pink_plastic_glow")
        h.set((53, 6, z), A + "pink_plastic_glow")
    for z in range(24, 32):
        for x in (52, 53):
            h.set((x, 7, z), A + "magenta_plastic_glow")
    for z in range(25, 31):
        h.set((52, 6, z), A + "white_plastic_slab")
        h.set((53, 6, z), A + "white_plastic_slab")
    # Upside-down stairs in the inner corners.
    for x in (52, 53):
        h.set((x, 6, 25), A + "pink_plastic_stairs", {"facing": "north", "half": "top"})
        h.set((x, 6, 30), A + "pink_plastic_stairs", {"facing": "south", "half": "top"})
        h.set((x, 8, 24), A + "pink_glow_panel", {"facing": "up"})
        h.set((x, 8, 31), A + "pink_glow_panel", {"facing": "up"})
    h.fill((22, 0, 27), (53, 0, 28), A + "white_plastic")
    h.plaque((51, 1, 23), ["Mekanism", "Additions:", "plastic, glow,", "balloons, TNT"], facing="east")


def rainbow(h):
    """A rainbow arc of glowing plastic, under the roof."""
    cx, z = 27, 46
    bands = ["red", "orange", "yellow", "lime", "light_blue", "blue", "purple"]
    for x in range(2, 54):
        for y in range(1, 11):
            d = ((x - cx) ** 2 + (y - 1) ** 2) ** 0.5
            band = int(9.99 - d)
            if 0 <= band < len(bands):
                h.set((x, y, z), A + f"{bands[band]}_plastic_glow")
    h.plaque((27, 1, 44), ["Rainbow of", "glowing plastic", "", ""], facing="north")


TIED = ["red", "orange", "yellow", "lime", "aqua", "blue", "purple", "magenta", "pink", "white"]
COLOUR_RGB = {"red": 0xFF383C, "orange": 0xFFA160, "yellow": 0xFFDD4F, "lime": 0x75FF89, "aqua": 0x30FFF9,
              "blue": 0x366BD0, "purple": 0xA460D9, "magenta": 0xD55ECB, "pink": 0xFFBCC4, "white": 0xFFFFFF}


def balloons(h):
    """Balloons tied to a row of plastic fence posts (src/balloons.rs: a balloon entity with its
    colour and the block it is tied to in its `mekanismadditions:balloon` attachment). A template
    can't hold them (the tie is a world position), so the server summons them after placing the
    halls; Horizon wants a UUID on a summoned mod entity, so each gets a fixed one."""
    z = 51
    for i, name in enumerate(TIED):
        x = 8 + 4 * i
        post = (x, 1, z)
        h.set(post, f"{A}{name}_plastic_fence")
        h.set((x, 0, z), f"{A}{name}_plastic_glow")

        def make(at, tied, rgb=COLOUR_RGB[name], i=i):
            nbt = ('{UUID:[I;1835297377,1819243375,1869508608,%d],'
                   '"horizon:attachments":{mekanismadditions:{balloon:{value:{color:%d,pos:[I;%d,%d,%d]},sync:1b}}}}'
                   % (i + 1, rgb, tied[0], tied[1], tied[2]))
            return f"summon {A}balloon {at[0] + 0.5:g} {at[1] + 2:g} {at[2] + 0.5:g} {nbt}"
        h.command(make, post, post)
    h.plaque((6, 1, 49), ["Balloons tied", "to plastic", "fences (sneak-", "use to tie one)"], facing="north")


# (id after `baby_`, what it holds): a summon with data gives no equipment, so it is named here.
BABIES = [("creeper", None), ("skeleton", "bow"), ("stray", "bow"), ("wither_skeleton", "stone_sword"),
          ("bogged", "bow"), ("parched", "bow"), ("enderman", None)]


def balloon(rgb, **tie):
    return {"horizon:attachments": {"mekanismadditions": {"balloon": {"value": dict({"color": Int(rgb)}, **tie), "sync": Byte(1)}}}}


def balloon_room(h):
    """Free balloons in a glass room: they rise, rest under its ceiling and drift away from who
    walks into them. Beside it an armour stand a balloon holds up in the air: a tied entity
    floats a block over the ground."""
    x0, x1, z0, z1, top = 40, 48, 15, 21, 4
    h.fill((x0, 1, z0), (x1, top, z1), "minecraft:glass")
    h.fill((x0 + 1, 1, z0 + 1), (x1 - 1, top - 1, z1 - 1), "minecraft:air")
    h.fill((x0, top, z0), (x1, top, z1), A + "white_plastic_transparent")
    # A doorway two high: the balloons rest over it.
    h.fill((44, 1, z1), (44, 2, z1), "minecraft:air")
    for i, name in enumerate(TIED[:8]):
        x, z = x0 + 1.5 + 2 * (i % 4), z0 + 2.0 + 2 * (i // 4)
        h.summon(A + "balloon", (x, 1.5, z), (1718773093, i + 1), balloon(COLOUR_RGB[name]))
    h.plaque((43, 1, 23), ["Free balloons:", "walk in and", "push them", "about"], facing="south")

    stand = (1937006950, 1)
    h.set((51, 0, 18), A + "red_plastic_glow")
    h.summon("minecraft:armor_stand", (51.5, 1, 18.5), stand, {"Invulnerable": Byte(1), "ShowArms": Byte(1), "NoBasePlate": Byte(1)}, yaw=0.0)
    a, b, c, d = (v & 0xFFFFFFFF for v in entity_uuid(stand))
    longs = [v - (1 << 64) if v >> 63 else v for v in ((a << 32) | b, (c << 32) | d)]
    h.summon(A + "balloon", (51.5, 3.8, 18.5), (1718773093, 9), balloon(COLOUR_RGB["red"], entity=LongArray(longs)))
    h.plaque((51, 1, 21), ["A balloon tied", "to an entity", "holds it in the", "air"], facing="south")


def baby_mobs(h):
    """The seven baby mobs (src/baby_mobs.rs) side by side in glass pens on a plinth, facing west.
    The pens' roof is opaque: the hall's is glass, and most of them burn under the open sky.
    Summoned after the halls, as the balloons are, once the world is off peaceful
    (`commands` in showcase.py), which removes monsters whatever their data says."""
    front, back, z0 = 47, 50, 33
    z1 = z0 + 2 * len(BABIES)
    h.fill((front, 1, z0), (back, 1, z1), A + "black_plastic")
    h.fill((front, 2, z0), (front, 4, z1), "minecraft:glass")
    h.fill((back, 2, z0), (back, 4, z1), A + "white_plastic")
    h.fill((front, 5, z0), (back, 5, z1), A + "black_plastic")
    for i, (name, held) in enumerate(BABIES):
        z = z0 + 1 + 2 * i
        h.fill((front + 1, 2, z - 1), (back - 1, 4, z - 1), "minecraft:glass")
        h.set((front + 1, 1, z), A + "white_plastic_glow")
        h.set((back - 1, 1, z), A + "white_plastic_glow")
        words = name.split("_")
        h.sign((front - 1, 1, z), ["Baby"] + words, facing="west")

        def make(at, name=name, held=held, i=i):
            # Without its attribute modifiers: Horizon (4d72ee1) has no attributes for a mod's
            # mob and logs a refused one every tick (the wither skeleton's sword).
            holds = f',equipment:{{mainhand:{{id:"minecraft:{held}",count:1,components:{{"minecraft:attribute_modifiers":[]}}}}}}' if held else ""
            # `.0`: a whole x would be moved to the middle of its block.
            return (f"summon {A}baby_{name} {at[0]}.0 {at[1]} {at[2] + 0.5:g} "
                    f"{{UUID:[I;1835297377,1819243375,1650549369,{i + 1}],NoAI:1b,PersistenceRequired:1b,"
                    f"Invulnerable:1b,Silent:1b,Rotation:[90f,0f]{holds}}}")
        # Between the two blocks of depth.
        h.command(make, (back - 1, 2, z))
    h.fill((front + 1, 2, z1), (back - 1, 4, z1), "minecraft:glass")


def build(h):
    standard_floor(h)
    balloons(h)
    balloon_room(h)
    baby_mobs(h)
    gallery(h)
    panels_and_frames(h)
    tnt_case(h)
    arch(h)
    rainbow(h)
    h.stop("8.1", (24, 1, 24), ["Plastic in 18", "colours and", "every form"], "south")
    h.stop("8.2", (31, 1, 24), ["Glow panels,", "frames, the", "obsidian TNT"], "south")
    h.stop("8.3", (24, 1, 31), ["Balloons and", "a plastic", "rainbow"], "north")
    h.stop("8.4", (43, 1, 31), ["The seven", "baby mobs", "in glass pens"], "north")
    h.plaque((31, 1, 31), ["End of the tour", "Hall 1 is east,", "plaza south-", "east. Thanks!"], facing="north")
