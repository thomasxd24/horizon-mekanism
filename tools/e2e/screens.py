"""Prints the steps `screens.ps1` runs: every block with a screen, opened and pictured, then the
entities and worn gear. usage: screens.py [blocks|windows|entities|gear]... (all by default), or
blocks by name: screens.py block:crusher block:miner"""
import sys

AT = (400, 70, 400)
MACHINES = [
    "enrichment_chamber", "crusher", "combiner", "energized_smelter", "precision_sawmill", "osmium_compressor",
    "purification_chamber", "chemical_injection_chamber", "metallurgic_infuser", "basic_smelting_factory",
    "ultimate_enriching_factory", "ultimate_infusing_factory", "ultimate_sawing_factory",
    "electrolytic_separator", "rotary_condensentrator", "chemical_oxidizer", "chemical_infuser",
    "chemical_dissolution_chamber", "chemical_washer", "chemical_crystallizer", "pressurized_reaction_chamber",
    "isotopic_centrifuge", "antiprotonic_nucleosynthesizer", "pigment_extractor", "pigment_mixer", "painting_machine",
    "solar_neutron_activator", "nutritional_liquifier", "digital_miner", "electric_pump", "fluidic_plenisher",
    "formulaic_assemblicator", "oredictionificator", "modification_station", "teleporter", "quantum_entangloporter",
    "logistical_sorter", "dimensional_stabilizer", "resistive_heater", "fuelwood_heater", "seismic_vibrator",
    "laser_amplifier", "laser_tractor_beam", "security_desk", "personal_chest", "basic_fluid_tank",
    "basic_chemical_tank", "basic_energy_cube", "qio_drive_array", "qio_dashboard", "qio_importer", "qio_exporter",
    "qio_redstone_adapter",
]
GENERATORS = ["heat_generator", "bio_generator", "gas_burning_generator", "solar_generator", "advanced_solar_generator", "wind_generator"]
BABIES = ["creeper", "enderman", "skeleton", "stray", "wither_skeleton", "bogged", "parched"]


def arena():
    x, y, z = AT
    yield f"tp {x} {y + 6} {z}"
    yield "wait 60"
    yield f"command fill {x - 12} {y} {z - 12} {x + 12} {y + 9} {z + 12} minecraft:air"
    yield f"command fill {x - 12} {y - 1} {z - 12} {x + 12} {y - 1} {z + 12} minecraft:smooth_stone"
    yield "command time set 6000"
    yield "command gamerule minecraft:advance_time false"
    yield "command gamerule minecraft:send_command_feedback false"
    yield "command gamerule minecraft:announce_advancements false"
    yield f"tp {x + 0.5} {y} {z + 0.5}"
    yield "wait 20"


def blocks():
    x, y, z = AT
    for ns, names in (("mekanism", MACHINES), ("mekanismgenerators", GENERATORS)):
        for name in names:
            yield f"command setblock {x} {y} {z + 2} {ns}:{name}"
            yield "wait 10"
            yield f"interact {x} {y} {z + 2}"
            yield f"shot gui_{name}"
            yield "close"
            yield f"command fill {x - 2} {y} {z + 1} {x + 2} {y + 5} {z + 4} minecraft:air"
            yield "command kill @e[type=item]"


def opened(block, clicks, name, data=""):
    """`block` opened, then clicked at panel positions of a 176 wide, `h` high panel at GUI scale 3."""
    x, y, z = AT
    yield f"command setblock {x} {y} {z + 2} {block}{data}"
    yield "wait 10"
    yield f"interact {x} {y} {z + 2}"
    yield "wait 5"
    for i, (px, py, h) in enumerate(clicks):
        yield f"click-at {(427 - 176) // 2 + px} {(240 - h) // 2 + py}"
        yield "wait 10"
    yield f"shot win_{name}"
    yield "close"
    yield "close"
    yield f"command fill {x - 2} {y} {z + 1} {x + 2} {y + 5} {z + 4} minecraft:air"


def windows():
    x, y, z = AT
    yield from opened("mekanism:crusher", [(189, 19, 166)], "upgrades")
    yield from opened("mekanism:crusher", [(-13, 19, 166)], "side_config")
    yield from opened("mekanism:crusher", [(-13, 47, 166)], "transporter_config")
    yield from opened("mekanism:qio_drive_array", [(189, 49, 204)], "qio_frequency")
    yield from opened("mekanism:oredictionificator", [(60, 86, 210)], "oredict_filter")
    # The miner covers a 3 by 4 by 3 space: opened from further back.
    yield f"command setblock {x} {y} {z + 4} mekanism:digital_miner"
    yield "wait 20"
    yield f"tp {x + 0.5} {y} {z + 0.5}"
    yield f"interact {x} {y + 1} {z + 3}"
    yield "shot win_miner"
    yield "close"
    yield f"command fill {x - 3} {y} {z + 1} {x + 3} {y + 6} {z + 8} minecraft:air"


def entities():
    x, y, z = AT
    yield "command difficulty easy"
    yield "command time set 18000"
    for i, name in enumerate(BABIES):
        yield f"command summon mekanismadditions:baby_{name} {x - 4.5 + 1.5 * i} {y} {z + 5.5} {{NoAI:1b,Silent:1b,PersistenceRequired:1b,Rotation:[180f,0f]}}"
    yield f"camera pose {x + 0.5} {y + 1.6} {z + 1.0} 0 12"
    yield "command time set 6000"
    yield "shot entity_babies"
    yield "command time set 18000"
    yield "command kill @e[type=!player]"
    yield "command time set 6000"
    yield "camera off"
    yield f"tp {x + 0.5} {y} {z + 0.5}"
    yield "look 0 0"
    yield "give mekanismadditions:red_balloon"
    yield "select mekanismadditions:red_balloon"
    yield "use-item"
    yield f"camera pose {x + 0.5} {y + 1.6} {z - 3.5} 0 0"
    yield "shot entity_balloon"
    yield "wait 40"
    yield "shot entity_balloon_later"
    yield "camera off"


def gear():
    x, y, z = AT
    yield "command clear @s"
    for slot, item in (("head", "mekasuit_helmet"), ("chest", "mekasuit_bodyarmor"), ("legs", "mekasuit_pants"), ("feet", "mekasuit_boots")):
        yield f"command item replace entity @s armor.{slot} with mekanism:{item}"
    yield "command item replace entity @s weapon.mainhand with mekanism:meka_tool"
    # Third person, from the front (F5 twice).
    yield "key f5 tap"
    yield "wait 5"
    yield "key f5 tap"
    yield "shot gear_mekasuit"
    yield "command item replace entity @s armor.head with mekanism:scuba_mask"
    yield "command item replace entity @s armor.chest with mekanism:jetpack"
    yield "command item replace entity @s armor.legs with minecraft:air"
    yield "command item replace entity @s armor.feet with mekanism:free_runners"
    yield "command item replace entity @s weapon.offhand with mekanismtools:steel_shield"
    yield "shot gear_jetpack"
    yield "key f5 tap"
    yield "wait 5"
    yield "camera off"
    yield "command item replace entity @s weapon.offhand with minecraft:air"
    for item in ("portable_teleporter", "portable_qio_dashboard", "dictionary"):
        yield f"command item replace entity @s weapon.mainhand with mekanism:{item}"
        yield "wait 5"
        yield "use-item"
        yield f"shot item_{item}"
        yield "close"


PARTS = {"blocks": blocks, "windows": windows, "entities": entities, "gear": gear}
if __name__ == "__main__":
    named = [a[6:] for a in sys.argv[1:] if a.startswith("block:")]
    if named:
        MACHINES[:] = [n for n in MACHINES if n in named]
        GENERATORS[:] = [n for n in GENERATORS if n in named]
    parts = [a for a in sys.argv[1:] if a in PARTS] or (["blocks"] if named else list(PARTS))
    for part in [arena] + [PARTS[p] for p in parts]:
        print("\n".join(part()))
