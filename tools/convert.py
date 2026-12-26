#!/usr/bin/env python3
"""Convert Mekanism's resources and generated data into Horizon's content format.

Usage: python3 tools/convert.py --mekanism /path/to/Mekanism [--out .]

Mekanism (branch 26.4) already targets Minecraft 26.4.1, so most files are copied as they are.
What the converter adds or rewrites:

* `data/<ns>/horizon/block/*.json` and `item/*.json`: one declaration per Mekanism block and
  item, starting from a vanilla template (Horizon has no Java classes to copy), with the state
  properties read from Mekanism's blockstates, shapes computed from the block models, and stats
  from the table in `tools/overrides/stats.json`.
* `data/<ns>/horizon/fluid/*.json`: Mekanism's liquids, with their bucket and block.
* `data/<ns>/horizon/creative_tab/*.json`: one creative tab per module.
* Worldgen: Mekanism's configurable ore placements resolved to vanilla ones with its default
  config values; retrogen placed features kept without their biome filter (`src/retrogen.rs`
  places them), retrogen configured features dropped (they equal the normal ones).
* Recipes: `mekanism:mek_data`, `mekanismtools:paxel` and the special recipes (bin insert and
  extract, clear configuration) keep their types, the mod's own crafting kinds
  (`src/component_recipes.rs`); Mekanism's machine recipe types are kept
  and registered by the native code (`src/generated/recipe_types.rs`).
* Item model and blockstate nodes of Mekanism's own types (drawn by Java code) fall back to
  their base model; transmitters get generated multipart models.
* Item model nodes reading Mekanism's own data components fall back to their default branch;
  NeoForge's `trimmed_armor` becomes vanilla's form (a `trim_material` select over generated
  `<item>_<material>_trim` models).
* Tags: files the modules share (`mekanism:structures`, `minecraft:*`) are merged as NeoForge
  merges packs, the `c` tags NeoForge itself ships are added where Mekanism builds on them,
  entries naming what the port doesn't register are dropped (or made optional for data it ships
  but Horizon may not bind), and `minecraft` tags carry their non-vanilla sub-tags inline, so a
  loader reading only `minecraft` tags never drops a vanilla tag. `tools/check_refs.py` checks
  the result.
* `src/generated/`: tables the native code needs (recipe types, component types, chemicals,
  block classes, fluids), written as Rust and JSON.

The output is deterministic: files are written with sorted keys and stable ordering.
"""
from __future__ import annotations

import argparse
import copy
import json
import os
import re
import shutil
import struct
import sys
import zlib
from pathlib import Path

MODULES = [
    ("mekanism", "main"),
    ("mekanismgenerators", "generators"),
    ("mekanismadditions", "additions"),
    ("mekanismtools", "tools"),
]
OWN = {ns for ns, _ in MODULES}
# Each cuboid multiblock's wall blocks (`src/cuboid.rs`; the `cell_at` of each module).
CUBOID_WALLS = {
    "dynamic_tank": ["mekanism:dynamic_tank", "mekanism:dynamic_valve", "mekanism:structural_glass"],
    "induction_matrix": ["mekanism:induction_casing", "mekanism:induction_port", "mekanism:structural_glass"],
    "boiler": ["mekanism:boiler_casing", "mekanism:boiler_valve", "mekanism:structural_glass"],
    "turbine": ["mekanismgenerators:turbine_casing", "mekanismgenerators:turbine_valve", "mekanismgenerators:turbine_vent", "mekanism:structural_glass"],
    "fission": ["mekanismgenerators:fission_reactor_casing", "mekanismgenerators:fission_reactor_port", "mekanismgenerators:fission_reactor_logic_adapter", "mekanismgenerators:reactor_glass", "mekanism:structural_glass"],
}
# Mekanism's crafting recipe types the mod registers as its own crafting kinds
# (src/component_recipes.rs): shaped ones it reads, and special ones with a fixed rule.
OWN_CRAFTING_SHAPED = ("mekanism:mek_data", "mekanismtools:paxel")
OWN_CRAFTING_SPECIAL = ("mekanism:bin_insert", "mekanism:bin_extract", "mekanism:clear_configuration")
TIERS = ["basic", "advanced", "elite", "ultimate", "creative"]
# Mekanism's transmitter OBJ groups are `<side><STATUS>` (`VisualConnectionStatus.partName`);
# sides in `Direction` order, as `src/transmitter_model.rs` reads them.
TRANSMITTER_SIDES = ["down", "up", "north", "south", "west", "east"]
TRANSMITTER_STATUSES = ["none", "normal", "push", "pull"]
# The sides beside each side whose joins make its cap contiguous (`TransmitterModelData.getVisualStatus`):
# both of the first pair joined and neither of the second (`NONE_CONTIGUOUS`), or the reverse
# (`NONE_CONTIGUOUS_ROTATED`).
TRANSMITTER_PERPENDICULAR = {
    "down": (("north", "south"), ("east", "west")),
    "up": (("north", "south"), ("east", "west")),
    "north": (("up", "down"), ("east", "west")),
    "south": (("up", "down"), ("east", "west")),
    "west": (("up", "down"), ("north", "south")),
    "east": (("up", "down"), ("north", "south")),
}
# Vanilla ToolMaterial durability and speed (read in 26.3), which Mekanism's vanilla-material paxels use.
VANILLA_TOOL_MATERIALS = {
    "wood": (59, 2.0),
    "stone": (131, 4.0),
    "copper": (190, 5.0),
    "iron": (250, 6.0),
    "gold": (32, 12.0),
    "diamond": (1561, 8.0),
    "netherite": (2031, 9.0),
}


def _modifier(kind: str, mid: str, amount: float, slot: str) -> dict:
    return {"type": f"minecraft:{kind}", "id": mid, "amount": amount, "operation": "add_value", "slot": slot}


# Free runners in their default mode (`FreeRunnerMode.NORMAL`): ItemFreeRunners' movement efficiency
# and PlayerState's step assist (`getStepBoost`, 0.5). `src/gear.rs` rewrites them on a mode change.
FREE_RUNNER_MODIFIERS = [
    _modifier("movement_efficiency", "mekanism:free_runners", 1.0, "feet"),
    _modifier("step_height", "mekanism:step_assist", 0.5, "feet"),
]
# MekanismArmorMaterials.armoredFreeRunners / armoredJetpack with MekanismStartupConfig's defaults
# (armor 3 / 8, toughness 2, no knockback resistance), as vanilla's ArmorMaterial names them.
ARMORED_FREE_RUNNERS = [
    _modifier("armor", "minecraft:armor.boots", 3.0, "feet"),
    _modifier("armor_toughness", "minecraft:armor.boots", 2.0, "feet"),
]
ARMORED_JETPACK = [
    _modifier("armor", "minecraft:armor.chestplate", 8.0, "chest"),
    _modifier("armor_toughness", "minecraft:armor.chestplate", 2.0, "chest"),
]


def _worn(slot: str, asset: str | None = None, rarity: str = "rare", **components) -> dict:
    equippable = {"slot": slot, "asset_id": asset or "mekanism:special"}
    if asset == "":
        del equippable["asset_id"]
    comps = {"minecraft:equippable": equippable}
    comps.update({f"minecraft:{k}": v for k, v in components.items()})
    return {"template": "minecraft:stick", "max_stack_size": 1, "rarity": rarity, "components": comps}


# Mekanism's worn gear (MekanismItems, ItemSpecialArmor, ItemHazmatSuitArmor, ItemScubaMask): worn in
# its slot. Jetpacks, scuba gear and free runners are drawn by Java renderers (marker equipment
# assets), so here theirs is `mekanism:special`, with no layers: without one, the game would draw a
# worn helmet's item icon on the head (`CustomHeadLayer`). The scuba mask has none (""), since that
# layer draws its item model, which is the mask itself.
GEAR = {
    "mekanism:free_runners": _worn("feet", attribute_modifiers=FREE_RUNNER_MODIFIERS),
    "mekanism:free_runners_armored": _worn("feet", attribute_modifiers=ARMORED_FREE_RUNNERS + FREE_RUNNER_MODIFIERS),
    "mekanism:jetpack": _worn("chest"),
    "mekanism:jetpack_armored": _worn("chest", attribute_modifiers=ARMORED_JETPACK),
    "mekanism:scuba_tank": _worn("chest"),
    "mekanism:scuba_mask": _worn("head", "", enchantable={"value": 9}),
    "mekanism:hazmat_mask": _worn("head", "mekanism:hazmat", "uncommon"),
    "mekanism:hazmat_gown": _worn("chest", "mekanism:hazmat", "uncommon"),
    "mekanism:hazmat_pants": _worn("legs", "mekanism:hazmat", "uncommon"),
    "mekanism:hazmat_boots": _worn("feet", "mekanism:hazmat", "uncommon"),
}
# ItemAtomicDisassembler: one rare energy tool that drops whatever the basic tools can, except
# `mekanism:incorrect_for_disassembler`; its speed per mode and its hit's damage (4 empty, 20 charged,
# GearConfig) are set by `src/disassembler.rs`.
ATOMIC_DISASSEMBLER = {
    "template": "minecraft:stick",
    "max_stack_size": 1,
    "rarity": "rare",
    "components": {
        "minecraft:tool": {
            "rules": [{"blocks": "#mekanism:incorrect_for_disassembler", "correct_for_drops": False}]
            + [{"blocks": f"#minecraft:{t}", "correct_for_drops": True} for t in ("mineable/pickaxe", "mineable/axe", "mineable/shovel", "mineable/hoe", "sword_efficient")]
            # Java's rule takes every block; a cobweb is the one the tags leave out.
            + [{"blocks": "minecraft:cobweb", "correct_for_drops": True}],
            "default_mining_speed": 1.0,
            "damage_per_block": 0,
            "can_destroy_blocks_in_creative": True,
        },
        "minecraft:weapon": {"item_damage_per_attack": 0, "disable_blocking_for_seconds": 2.5},
        # `delayedHolderComponent(DAMAGE_TYPE, DISASSEMBLING)`: its hits are `mekanism:disassembling`.
        "minecraft:damage_type": "mekanism:disassembling",
        "minecraft:attribute_modifiers": [
            _modifier("attack_damage", "minecraft:base_attack_damage", 4.0, "mainhand"),
            _modifier("attack_speed", "minecraft:base_attack_speed", -2.4, "mainhand"),
        ],
    },
}
GEAR["mekanism:atomic_disassembler"] = ATOMIC_DISASSEMBLER
# ItemMekaTool: an epic, fire-proof energy tool that drops whatever the basic tools can, except
# `mekanism:incorrect_for_meka_tool`. Its speed, energy and modules live in `src/mekatool.rs`, which
# rewrites the attack damage as attack amplification and the energy held change.
MEKA_TOOL = copy.deepcopy(ATOMIC_DISASSEMBLER)
MEKA_TOOL["rarity"] = "epic"
MEKA_TOOL["components"]["minecraft:tool"]["rules"][0]["blocks"] = "#mekanism:incorrect_for_meka_tool"
MEKA_TOOL["components"]["minecraft:damage_resistant"] = {"types": "#minecraft:is_fire"}
del MEKA_TOOL["components"]["minecraft:weapon"]["disable_blocking_for_seconds"]
GEAR["mekanism:meka_tool"] = MEKA_TOOL
GEAR["mekanism:energy_tablet"] = {"template": "minecraft:stick", "max_stack_size": 1, "rarity": "uncommon"}
# ItemMekaSuitArmor: epic, fire-proof, with netherite's armour (MekanismArmorMaterials.mekaSuit with
# MekanismStartupConfig's defaults); `src/modules.rs` rewrites the modifiers as modules add theirs.
# Mekanism draws the suit with a Java model renderer, so its equipment asset is the empty marker.
for _slot, _id, _armor, _name in (("head", "helmet", 3.0, "helmet"), ("chest", "bodyarmor", 8.0, "chestplate"), ("legs", "pants", 6.0, "leggings"), ("feet", "boots", 3.0, "boots")):
    GEAR[f"mekanism:mekasuit_{_id}"] = _worn(
        _slot,
        rarity="epic",
        damage_resistant={"types": "#minecraft:is_fire"},
        attribute_modifiers=[
            _modifier("armor", f"minecraft:armor.{_name}", _armor, _slot),
            _modifier("armor_toughness", f"minecraft:armor.{_name}", 3.0, _slot),
            _modifier("knockback_resistance", f"minecraft:armor.{_name}", 0.1, _slot),
        ],
    )
COLORS = [
    "black", "red", "green", "brown", "blue", "purple", "cyan", "light_gray", "gray", "pink",
    "lime", "yellow", "light_blue", "magenta", "orange", "white", "dark_red", "aqua",
]

# Asset folders copied from a module's own namespace. Others (shaders, render, texts,
# female_gender_mod) belong to Java renderers or other mods' integrations.
# Mekanism's near copies of Minecraft's textures: the models name the game's own instead.
GAME_TEXTURES = {
    "mekanism:block/bio_fuel_block_bottom": "minecraft:block/barrel_bottom",
    "mekanism:block/lit_redstone_torch": "minecraft:block/redstone_torch",
}
ASSET_DIRS = {"blockstates", "models", "items", "textures", "lang", "sounds", "particles", "equipment", "atlases"}
ASSET_FILES = {"sounds.json"}
SKIP_SUFFIXES = (".blend", ".blend1", ".bbmodel", ".py", ".txt", ".md")
# Data folders copied from a module's own namespace.
DATA_DIRS = {"recipe", "loot_table", "tags", "advancement", "worldgen", "neoforge", "damage_type", "trim_material"}
# Tag folders Horizon reads (registries it knows); Mekanism's own registries (chemical...) go to src/generated.
TAG_REGISTRIES = {"block", "item", "fluid", "entity_type", "worldgen", "damage_type", "enchantment", "banner_pattern", "painting_variant", "instrument", "point_of_interest_type", "game_event"}

VANILLA_ITEM_MODEL_TYPES = {
    "minecraft:empty", "minecraft:model", "minecraft:composite", "minecraft:condition", "minecraft:select",
    "minecraft:range_dispatch", "minecraft:special", "minecraft:bundle/selected_item", "neoforge:fluid_container",
}
VANILLA_SPECIAL_TYPES = {
    "minecraft:bed", "minecraft:banner", "minecraft:chest", "minecraft:conduit", "minecraft:copper_golem_statue",
    "minecraft:decorated_pot", "minecraft:end_cube", "minecraft:head", "minecraft:player_head",
    "minecraft:shield", "minecraft:shulker_box", "minecraft:standing_sign", "minecraft:hanging_sign",
    "minecraft:trident",
}
NEOFORGE_BUCKET_MASK = "neoforge:item/mask/bucket_fluid"
BUCKET_MASK = "mekanism:item/mask/bucket_fluid"
SUPPORTED_LOADERS = {"neoforge:composite", "neoforge:obj"}
# Mekanism's special item model types this port draws natively (`src/visuals.rs` and
# `src/looks.rs` register a special model renderer for each), kept as they are.
NATIVE_SPECIAL_TYPES = {"mekanism:energy_cube", "mekanism:qio_drive_item", "mekanism:fluid_tank", "mekanismgenerators:wind_generator_model"}
# Vanilla's banner patterns (their textures are `minecraft:entity/shield/<name>`), as
# `PATTERNS` in src/shield_look.rs.
SHIELD_PATTERNS = (
    "base border bricks circle creeper cross curly_border diagonal_left diagonal_right diagonal_up_left diagonal_up_right "
    "flow flower globe gradient gradient_up guster half_horizontal half_horizontal_bottom half_vertical half_vertical_right "
    "mojang piglin rhombus skull small_stripes square_bottom_left square_bottom_right square_top_left square_top_right "
    "straight_cross stripe_bottom stripe_center stripe_downleft stripe_downright stripe_left stripe_middle stripe_right "
    "stripe_top triangle_bottom triangle_top triangles_bottom triangles_top"
).split()
# Mekanism's blockstate model types whose Java-drawn parts this port's block entity renderers
# draw (energy cube sides and QIO drives in `src/visuals.rs`, transmitter arms in `src/transmitter_model.rs`).
NATIVE_BLOCKSTATE_TYPES = {"mekanism:energy_cube_sided", "mekanism:special/transmitter", "mekanism:qio_drive"}
# Item model select properties this port answers (`register_select_item_model_property` in
# `src/visuals.rs`); a select on one of these Mekanism components becomes a select on the
# property of the same name.
NATIVE_SELECT_PROPERTIES = {
    "mekanism:configurator_mode", "mekanism:crafting_formula", "mekanism:upgrade_type", "mekanism:module_type",
    "mekanism:client_radiation", "mekanismadditions:walkie_data", "mekanism:robit_skin",
}
# Conditional item model properties this port answers (`item_model_property` in `src/looks.rs`):
# Mekanism's own (`ConfigCardEncoded`), and a `minecraft:has_component` on a Mekanism component,
# which becomes a condition on the property of the component's name.
NATIVE_CONDITION_PROPERTIES = {"mekanism:config_card", "mekanism:block_data"}
# Item tint sources this port computes (`item_tint_source` in `src/looks.rs`).
NATIVE_TINT_SOURCES = {"mekanism:color_component", "mekanism:color_modulation_unit"}
# Mekanism's energy cube sides (`RelativeSide`), as its base model names them.
CUBE_SIDES = ["front", "left", "right", "back", "top", "bottom"]
# Fill levels of the fluid tank item's contents (`RenderFluidTankItem`), one model each.
TANK_FILL_LEVELS = 16
# Lengths of the fluid falling from the tank's valve (`RenderFluidTank`), one model each.
VALVE_LEVELS = 16
# Textures of the pipes' and tubes' contents models: the fluids' still sprites and every
# chemical's (`ICONS` in src/chemical.rs), by their id as Horizon names sprites.
CONTENTS_SPRITES = [
    "block/water_still", "block/lava_still", "mekanism:mek_liquid/liquid", "mekanism:mek_liquid/steam",
    "mekanism:mek_chemical/infuse_type/base", "mekanism:mek_chemical/infuse_type/bio", "mekanism:mek_chemical/infuse_type/fungi",
    "mekanism:mek_chemical/pigment/base", "mekanism:mek_chemical/slurry/clean", "mekanism:mek_chemical/slurry/dirty",
]
# Blocks Mekanism gives an `active` state (`AttributeStateActive`: every `Machine` and
# `Generator`, and the blocks `with(Attributes.ACTIVE...)`) whose blockstate files don't name it,
# since their model doesn't change. The state is how a client knows the block runs: it lights,
# sounds and smokes from it.
EXTRA_ACTIVE_BLOCKS = {
    "mekanism:metallurgic_infuser", "mekanism:pressurized_reaction_chamber", "mekanism:chemical_crystallizer",
    "mekanism:chemical_dissolution_chamber", "mekanism:chemical_infuser", "mekanism:chemical_oxidizer", "mekanism:chemical_washer",
    "mekanism:rotary_condensentrator", "mekanism:electrolytic_separator", "mekanism:formulaic_assemblicator", "mekanism:electric_pump",
    "mekanism:fluidic_plenisher", "mekanism:seismic_vibrator", "mekanism:isotopic_centrifuge", "mekanism:antiprotonic_nucleosynthesizer",
    "mekanism:chargepad", "mekanism:laser", "mekanism:oredictionificator", "mekanism:radioactive_waste_barrel",
    "mekanismgenerators:bio_generator", "mekanismgenerators:solar_generator", "mekanismgenerators:advanced_solar_generator",
    "mekanismgenerators:wind_generator", "mekanismgenerators:gas_burning_generator",
}
# Biome modifier types Horizon reads (others are skipped with a warning).
SUPPORTED_BIOME_MODIFIERS = {
    "neoforge:add_features", "neoforge:remove_features", "neoforge:add_spawns", "neoforge:remove_spawns",
    "neoforge:add_carvers", "neoforge:remove_carvers", "neoforge:add_spawn_costs", "neoforge:remove_spawn_costs",
    "neoforge:none", "horizon:modify_biome",
}
# Registries whose mod entries the mod ships as data but Horizon doesn't bind into every tag
# loader yet (no mod datapack registries): tags name them optionally.
SOFT_REGISTRIES = {"damage_type"}
# The `c` tags NeoForge ships for vanilla content, for those Mekanism adds to or names. Horizon has
# no `c` tags of its own, so without these a `#c:...` entry names nothing.
NEOFORGE_C_TAGS = {
    # `minecraft:ores` is vanilla's ores and, from its own tag file, Mekanism's.
    ("block", "c:ores"): ["#minecraft:ores", "minecraft:ancient_debris"],
    ("item", "c:bricks"): ["minecraft:brick", "minecraft:nether_brick", "minecraft:resin_brick"],
    ("item", "c:ingots/iron"): ["minecraft:iron_ingot"],
    ("item", "c:ingots/gold"): ["minecraft:gold_ingot"],
    ("item", "c:ingots/copper"): ["minecraft:copper_ingot"],
    ("item", "c:cobblestones/normal"): ["minecraft:cobblestone"],
    ("worldgen/biome", "c:is_overworld"): ["#minecraft:is_overworld"],
    ("entity_type", "c:creepers"): ["minecraft:creeper"],
    ("entity_type", "c:endermen"): ["minecraft:enderman"],
    ("entity_type", "c:stray"): ["minecraft:stray"],
    ("entity_type", "c:bogged"): ["minecraft:bogged"],
    ("entity_type", "c:parched"): ["minecraft:parched"],
}


def die(msg: str) -> None:
    print(f"convert: {msg}", file=sys.stderr)
    sys.exit(1)


def load(path: Path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def dump(path: Path, value) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(value, f, indent=2, sort_keys=True, ensure_ascii=False)
        f.write("\n")


def shield_element(origin, size, tex, texture_size=64) -> dict:
    """A `ModelPart` box (`CubeListBuilder.addBox(origin, size)` at texture offset `tex`) as a
    block model element after `scale(1, -1, -1)`: y and z turned over, each face with the part of
    the texture `ModelPart.Cube` gives it, laid out as `FaceBakery` reads a face's UV."""
    (x0, y0, z0), (dx, dy, dz), (u, v) = origin, size, tex
    f4, f5, f6, f7, f8, f9 = u, u + dz, u + dz + dx, u + dz + 2 * dx, u + 2 * dz + dx, u + 2 * dz + 2 * dx
    f10, f11, f12 = v, v + dz, v + dz + dy
    k = 16 / texture_size
    uv = lambda a, b, c, d: [a * k, b * k, c * k, d * k]  # noqa: E731
    return {
        "from": [x0, -(y0 + dy), -(z0 + dz)],
        "to": [x0 + dx, -y0, -z0],
        "faces": {
            # The model's front (-z, `ModelPart`'s north) faces +z once turned, and so on.
            "south": {"texture": "#shield", "uv": uv(f5, f11, f6, f12)},
            "north": {"texture": "#shield", "uv": uv(f8, f11, f9, f12)},
            "west": {"texture": "#shield", "uv": uv(f4, f11, f5, f12)},
            "east": {"texture": "#shield", "uv": uv(f6, f11, f8, f12)},
            "up": {"texture": "#shield", "uv": uv(f5, f10, f6, f11)},
            "down": {"texture": "#shield", "uv": uv(f6, f11, f7, f10)},
        },
    }


def split_or(value) -> list:
    """`value` once per alternative of its first `neoforge:or` ingredient (recursively, so
    every combination), or `[value]` without one."""
    def find(v, path):
        if isinstance(v, dict):
            if v.get("type") == "neoforge:or" and isinstance(v.get("values"), list):
                return path, v["values"]
            items = v.items()
        elif isinstance(v, list):
            items = enumerate(v)
        else:
            return None
        for k, x in items:
            found = find(x, path + [k])
            if found:
                return found
        return None

    found = find(value, [])
    if not found:
        return [value]
    path, alternatives = found
    out = []
    for alt in alternatives:
        v = copy.deepcopy(value)
        holder = v
        for k in path[:-1]:
            holder = holder[k]
        holder[path[-1]] = alt
        out.extend(split_or(v))
    return out


MAX_SHAPE_BOXES = 16


def fit_shape(boxes: list) -> list:
    """Horizon's shape rule: at most 16 finite boxes, each with min < max on every axis.
    Flat or inverted boxes are dropped, then the pair whose union grows the least is merged
    until 16 are left (deterministic: ties go to the first pair)."""
    import math

    def ok(b):
        return all(math.isfinite(v) for v in b) and all(b[i] < b[i + 3] for i in range(3))

    out = [[round(v, 6) for v in b] for b in boxes if len(b) == 6 and ok(b)]

    def vol(b):
        return (b[3] - b[0]) * (b[4] - b[1]) * (b[5] - b[2])

    def union(a, b):
        return [min(a[0], b[0]), min(a[1], b[1]), min(a[2], b[2]), max(a[3], b[3]), max(a[4], b[4]), max(a[5], b[5])]

    while len(out) > MAX_SHAPE_BOXES:
        best = None
        for i in range(len(out)):
            for j in range(i + 1, len(out)):
                u = union(out[i], out[j])
                cost = vol(u) - vol(out[i]) - vol(out[j])
                if best is None or cost < best[0]:
                    best = (cost, i, j, u)
        _, i, j, u = best
        out[i] = u
        del out[j]
    return out


# Vanilla blocks with an item handler, which logistical transporters join.
VANILLA_ITEM_HOLDERS = ["minecraft:chest", "minecraft:trapped_chest", "minecraft:barrel", "minecraft:hopper", "minecraft:dropper", "minecraft:dispenser", "minecraft:furnace", "minecraft:blast_furnace", "minecraft:smoker", "minecraft:brewing_stand", "minecraft:shulker_box", "minecraft:white_shulker_box", "minecraft:orange_shulker_box", "minecraft:magenta_shulker_box", "minecraft:light_blue_shulker_box", "minecraft:yellow_shulker_box", "minecraft:lime_shulker_box", "minecraft:pink_shulker_box", "minecraft:gray_shulker_box", "minecraft:light_gray_shulker_box", "minecraft:cyan_shulker_box", "minecraft:purple_shulker_box", "minecraft:blue_shulker_box", "minecraft:brown_shulker_box", "minecraft:green_shulker_box", "minecraft:red_shulker_box", "minecraft:black_shulker_box"]


class Report:
    def __init__(self) -> None:
        self.counts: dict[str, int] = {}
        self.notes: dict[str, list[str]] = {}

    def count(self, key: str, n: int = 1) -> None:
        self.counts[key] = self.counts.get(key, 0) + n

    def note(self, key: str, item: str) -> None:
        self.notes.setdefault(key, []).append(item)


class Converter:
    def __init__(self, mek: Path, out: Path) -> None:
        self.mek = mek
        self.src = mek / "src"
        self.out = out
        self.report = Report()
        self.stats = load(out / "tools" / "overrides" / "stats.json")
        # Layered views of every module's assets and data: (namespace, relative path) -> source file.
        self.assets: dict[str, Path] = {}
        self.data: dict[str, Path] = {}
        # Every module's copy of a path, in module order (tags and atlases merge across modules,
        # as NeoForge merges the modules' packs).
        self.asset_layers: dict[str, list[Path]] = {}
        self.data_layers: dict[str, list[Path]] = {}
        self.vanilla = load(out / "tools" / "vanilla_ids.json")
        self.blocks: dict[str, dict] = {}  # "ns:name" -> declaration
        self.block_class: dict[str, str] = {}  # "ns:name" -> class used by the native code
        self.items: dict[str, dict] = {}
        self.fluids: dict[str, dict] = {}
        self.models_cache: dict[str, dict | None] = {}
        self.extra_models: dict[str, dict] = {}  # generated assets path -> model
        self.recipe_types: set[str] = set()
        # Criteria of Mekanism's own triggers, rewritten to `minecraft:impossible` and granted by
        # src/advancements.rs: (advancement, criterion, trigger, conditions JSON).
        self.mod_criteria: list[tuple[str, str, str, str]] = []
        # Items and #tags named by `mekanism:shaped_with_components` recipes (src/component_recipes.rs).
        self.component_recipe_refs: set[str] = set()
        self.component_types: set[str] = set()
        self.lang_order: dict[str, list[str]] = {}

    # ------------------------------------------------------------------ inputs
    def collect(self) -> None:
        for ns, module in MODULES:
            # Hand-written resources first, then datagen output over them (as Gradle merges them).
            roots = [self.src / module / "resources", self.src / "datagen" / "generated" / ns]
            module_files: dict[tuple[str, str], Path] = {}
            for root in roots:
                if not root.is_dir():
                    continue
                for kind, table in (("assets", self.assets), ("data", self.data)):
                    base = root / kind
                    if not base.is_dir():
                        continue
                    for path in sorted(base.rglob("*")):
                        if path.is_file():
                            rel = path.relative_to(base).as_posix()
                            table[rel] = path
                            module_files[(kind, rel)] = path
            for (kind, rel), path in sorted(module_files.items()):
                layers = self.asset_layers if kind == "assets" else self.data_layers
                layers.setdefault(rel, []).append(path)

    def lang(self, ns: str) -> dict[str, str]:
        return load(self.assets[f"{ns}/lang/en_us.json"])

    # ------------------------------------------------------------------ models
    def model(self, ident: str) -> dict | None:
        """A block or item model by id, resolved through its parents (elements and textures)."""
        if ident in self.models_cache:
            return self.models_cache[ident]
        ns, _, path = ident.partition(":") if ":" in ident else ("minecraft", "", ident)
        src = self.assets.get(f"{ns}/models/{path}.json")
        result = None
        if src is not None:
            raw = load(src)
            result = {"elements": raw.get("elements"), "loader": raw.get("loader"), "parent": raw.get("parent"), "children": raw.get("children")}
            parent = raw.get("parent")
            if result["elements"] is None and parent and not parent.startswith("minecraft:") and ":" in parent:
                inherited = self.model(parent)
                if inherited:
                    result["elements"] = inherited.get("elements")
                    result["loader"] = result["loader"] or inherited.get("loader")
                    result["children"] = result["children"] or inherited.get("children")
            if result["elements"] is None and result.get("children"):
                elements = []
                children = result["children"]
                values = children.values() if isinstance(children, dict) else children
                for child in values:
                    if isinstance(child, dict):
                        if "elements" in child:
                            elements.extend(child["elements"])
                        elif "parent" in child:
                            sub = self.model(child["parent"])
                            if sub and sub.get("elements"):
                                elements.extend(sub["elements"])
                result["elements"] = elements or None
        self.models_cache[ident] = result
        return result

    @staticmethod
    def full_cube(elements) -> bool:
        if not elements:
            return True
        for e in elements:
            if e.get("from") == [0, 0, 0] and e.get("to") == [16, 16, 16]:
                return True
        return False

    @staticmethod
    def rotate_box(box, x: int, y: int):
        x0, y0, z0, x1, y1, z1 = box
        pts = [(x0, y0, z0), (x1, y1, z1)]
        for _ in range((x // 90) % 4):
            pts = [(px, pz, 16 - py) for px, py, pz in pts]
        for _ in range((y // 90) % 4):
            pts = [(16 - pz, py, px) for px, py, pz in pts]
        (ax, ay, az), (bx, by, bz) = pts
        return [min(ax, bx), min(ay, by), min(az, bz), max(ax, bx), max(ay, by), max(az, bz)]

    def boxes_for(self, model_id: str, x: int = 0, y: int = 0):
        m = self.model(model_id)
        if not m or not m.get("elements"):
            return None
        elements = m["elements"]
        if self.full_cube(elements):
            return None
        boxes = []
        for e in elements:
            f, t = e.get("from"), e.get("to")
            if not f or not t:
                continue
            box = [max(0.0, min(16.0, float(v))) for v in (*f, *t)]
            box = [min(box[0], box[3]), min(box[1], box[4]), min(box[2], box[5]), max(box[0], box[3]), max(box[1], box[4]), max(box[2], box[5])]
            # Thin decorations (flat planes) don't make a useful outline.
            if box[3] - box[0] < 0.5 and box[4] - box[1] < 0.5 or box[3] - box[0] < 0.01 or box[4] - box[1] < 0.01 or box[5] - box[2] < 0.01:
                continue
            boxes.append(self.rotate_box(box, x, y))
        if not boxes:
            return None
        if len(boxes) > 24:
            # Too many parts: use their bounding box.
            boxes = [[min(b[i] for b in boxes) for i in range(3)] + [max(b[i] for b in boxes) for i in range(3, 6)]]
        return [[round(v / 16, 5) for v in b] for b in boxes]

    # ------------------------------------------------------------------ blockstates
    def blockstate_info(self, ns: str, name: str):
        """(properties {name: [values]}, variant list [(props dict, model, x, y)])."""
        path = self.assets.get(f"{ns}/blockstates/{name}.json")
        if path is None:
            return {}, []
        d = load(path)
        if any(isinstance(v, dict) and v.get("type") == "mekanism:special/qio_redstone_adapter" for v in d.get("variants", {}).values()):
            d = self.qio_redstone_adapter_states(d)
        props: dict[str, list[str]] = {}
        variants = []

        def add(p, v):
            values = props.setdefault(p, [])
            if v not in values:
                values.append(v)

        def pick(v):
            if isinstance(v, list):
                v = v[0]
            if v.get("type") and v.get("type") != "minecraft:model":
                for key in ("model", "tier_model"):
                    if isinstance(v.get(key), dict):
                        v = v[key]
                        break
                else:
                    v = dict(v, model=self.typed_variant_model(v))
            return v

        for key, v in d.get("variants", {}).items():
            state = {}
            if key:
                for kv in key.split(","):
                    p, val = kv.split("=")
                    add(p, val)
                    state[p] = val
            v = pick(v)
            variants.append((state, v.get("model"), v.get("x", 0), v.get("y", 0)))
        for part in d.get("multipart", []):
            when = part.get("when", {})
            conds = when.get("OR") or when.get("AND") or [when]
            for c in conds:
                for p, val in c.items():
                    for vv in str(val).split("|"):
                        add(p, vv)
        return props, variants

    # ------------------------------------------------------------------ blocks
    @staticmethod
    def typed_variant_model(var: dict) -> str | None:
        """The plain model of a blockstate variant of a Java-drawn type: its `model`, or the
        resting look of types that name their models otherwise (`unlit` of the QIO redstone
        adapter's `lit`/`unlit` pair)."""
        for key in ("model", "unlit", "base"):
            if isinstance(var.get(key), str):
                return var[key]
        for key in sorted(var):
            if key != "type" and isinstance(var[key], str) and ":" in var[key]:
                return var[key]
        return None

    def stat(self, key: str):
        return self.stats["classes"][key]

    def classify_block(self, ns: str, name: str, props: dict[str, list[str]]) -> tuple[str, dict]:
        """The block's class (what the native code does with it) and its declaration skeleton."""
        s = self.stats
        decl: dict = {}
        cls = "simple"
        full = f"{ns}:{name}"
        if full in s["blocks"]:
            entry = s["blocks"][full]
            cls = entry["class"]
            decl = copy.deepcopy(entry.get("decl", {}))
        elif name.endswith("_ore"):
            deep = name.startswith("deepslate_")
            coal = "fluorite" in name
            decl = {"template": f"minecraft:{'deepslate_' if deep else ''}{'coal' if coal else 'iron'}_ore"}
            cls = "ore"
        elif name.startswith("block_raw_"):
            res = name[len("block_raw_"):]
            h, r = s["resources"][res]
            decl = {"template": "minecraft:raw_iron_block", "properties": {"hardness": h, "explosion_resistance": r}}
            cls = "storage"
        elif name.startswith("block_") and name[6:] in s["resources"]:
            h, r = s["resources"][name[6:]]
            decl = {"template": "minecraft:iron_block", "properties": {"hardness": h, "explosion_resistance": r}}
            if name == "block_refined_glowstone":
                decl["properties"]["light"] = 15
            if name == "block_refined_obsidian":
                decl["properties"]["light"] = 8
                decl["properties"]["push_reaction"] = "IMMOVEABLE"
            cls = "storage"
        elif ns == "mekanismadditions" and "plastic" in name or name.endswith("_glow_panel"):
            cls, decl = self.classify_plastic(name)
        elif re.search(r"_(universal_cable|mechanical_pipe|pressurized_tube|logistical_transporter|thermodynamic_conductor)$", name) or name in ("restrictive_transporter", "diversion_transporter"):
            kind = re.sub(r"^(basic|advanced|elite|ultimate)_", "", name)
            if name.endswith("_transporter"):
                kind = "logistical_transporter"
            large = kind in ("mechanical_pipe", "logistical_transporter")
            decl = {
                "template": "minecraft:chorus_plant",
                "connects_to": f"#mekanism:transmitter_connects/{kind}",
                "thickness": 8 if large else 6,
                "properties": {"hardness": 1.0, "explosion_resistance": 6.0, "sounds": "minecraft:iron_block", "push_reaction": "IMMOVEABLE"},
            }
            cls = f"transmitter:{kind}"
        else:
            cls = "machine"
            decl = {"template": "minecraft:iron_block", "properties": dict(self.stat("tile"))}
        return cls, decl

    def classify_plastic(self, name: str) -> tuple[str, dict]:
        base = {"hardness": 5.0, "explosion_resistance": 6.0}
        if name.endswith("_glow_panel"):
            return "glow_panel", {"template": "minecraft:stone", "properties": {"hardness": 1.0, "explosion_resistance": 6.0, "light": 15, "occludes": False, "sounds": "minecraft:glass"}}
        light = 10 if "_glow" in name else None
        if "reinforced" in name:
            base = {"hardness": 50.0, "explosion_resistance": 1200.0}
        props = dict(base)
        if light:
            props["light"] = light
        # `BlockPlasticTransparent*`: no occlusion, so light and neighbours' faces pass (the
        # stairs and slabs as well as the full block).
        if "transparent" in name:
            props["occludes"] = False
        if name.endswith("_slab"):
            return "plastic", {"template": "minecraft:smooth_stone_slab", "properties": props}
        if name.endswith("_stairs"):
            return "plastic", {"template": "minecraft:stone_stairs", "properties": props}
        if name.endswith("_fence_gate"):
            return "plastic", {"template": "minecraft:oak_fence_gate", "properties": props}
        if name.endswith("_fence"):
            return "plastic", {"template": "minecraft:nether_brick_fence", "properties": props}
        if "transparent" in name:
            return "plastic", {"template": "minecraft:glass", "properties": props}
        if "slick" in name:
            props["friction"] = 0.98
        if "road" in name:
            # A hair low under entities, so that they count as inside it and `entity_inside` can push
            # them on both sides (src/plastic_road.rs); a full cube for all else (what it holds up).
            top = {"default": [[0, 0, 0, 1, 1 - 1 / 1024, 1]]}
            return "plastic_road", {"template": "minecraft:stone", "properties": props, "collision_context_shapes": {k: top for k in ("item", "living", "other", "player")}}
        return "plastic", {"template": "minecraft:stone", "properties": props}

    def build_blocks(self) -> None:
        template_props = self.stats["template_properties"]
        holds_water = self.water_holders()
        for ns, _ in MODULES:
            lang = self.lang(ns)
            names = [k.split(".", 2)[2] for k in lang if k.startswith(f"block.{ns}.") and k.count(".") == 2]
            for name in sorted(names):
                full = f"{ns}:{name}"
                if full in self.fluids_by_block:
                    continue
                props, variants = self.blockstate_info(ns, name)
                if full in EXTRA_ACTIVE_BLOCKS:
                    props.setdefault("active", ["false", "true"])
                cls, decl = self.classify_block(ns, name, props)
                template = decl["template"]
                inherited = set(template_props.get(template, []))
                state_props = {}
                for p, values in props.items():
                    if p in inherited:
                        continue
                    if set(values) <= {"true", "false"}:
                        state_props[p] = {"type": "boolean"}
                    else:
                        state_props[p] = {"type": "enum", "values": self.order_values(p, values)}
                if name.endswith(holds_water) and "waterlogged" not in inherited:
                    # False by default, which is also what a world saved without it reads.
                    state_props["waterlogged"] = {"type": "boolean"}
                    self.report.count("blocks.waterlogged")
                if state_props:
                    decl.setdefault("state_properties", {}).update(state_props)
                    defaults = {}
                    for p in state_props:
                        if p == "facing":
                            defaults[p] = "north"
                    if defaults:
                        decl["default_state"] = defaults
                    # Blocks with an `active` state light up while active (`AttributeStateActive`);
                    # the native code says how bright (`src/light.rs`).
                    if "active" in state_props:
                        decl.setdefault("properties", {})["dynamic_light"] = True
                # Shapes from the block's models, for blocks that aren't full cubes.
                if not template.endswith(("_slab", "_stairs", "_fence", "_fence_gate", "chorus_plant", "glass")):
                    shape = self.shape_table(variants, decl.get("state_properties", {}))
                    if shape:
                        decl["shapes"] = shape
                        decl.setdefault("properties", {})["occludes"] = False
                if not self.assets.get(f"{ns}/items/{name}.json"):
                    decl["item"] = False
                if decl.get("properties") == {}:
                    del decl["properties"]
                self.blocks[full] = decl
                self.block_class[full] = cls
                self.report.count(f"blocks.{ns}")
                self.report.count(f"blocks.class.{cls.split(':')[0]}")

    def water_holders(self) -> tuple[str, ...]:
        """How the names end of the blocks whose Java class holds water (`IStateFluidLoggable`,
        `SimpleWaterloggedBlock`), itself or by a class it extends: read from the block classes and
        the registries. Horizon has a state for water only (docs/API_GAPS.md has lava)."""
        parent: dict[str, str] = {}
        holds = set()
        registries = []
        for path in sorted(self.src.glob("*/java/mekanism/**/*.java")):
            if path.name.endswith("Blocks.java") and path.parent.name == "registries":
                registries.append(path.read_text())
            if "block" not in path.parts:
                continue
            text = path.read_text()
            # Generics off, inside out: `class A<T extends B<T>> extends C<T> implements D`.
            while (bare := re.sub(r"<[^<>;{}()]*>", "", text)) != text:
                text = bare
            for name, extends, implements in re.findall(r"\bclass (\w+)(?:\s+extends ([\w.]+))?(?:\s+implements ([\w.,\s]+))?\s*\{", text):
                parent[name] = extends.split(".")[-1]
                if re.search(r"\b(IStateFluidLoggable|IStateExtendedFluidLoggable|SimpleWaterloggedBlock)\b", implements):
                    holds.add(name)

        def held(cls: str) -> bool:
            return cls in holds or cls in parent and held(parent[cls])

        names = set()
        for text in registries:
            for statement in text.split(";"):
                classes = re.findall(r"\bnew (Block\w+)|\b(Block\w+)::new", statement)
                if any(held(a or b) for a, b in classes):
                    # The name, or what follows its tier or colour (`tier + "_" + type + "_factory"`).
                    names.update(re.findall(r'"([a-z_]{3,})"', statement)[-1:])
        if "digital_miner" not in names or "_factory" not in names:
            die(f"water holders not found: {sorted(names)}")
        return tuple(sorted(names))

    @staticmethod
    def order_values(prop: str, values: list[str]) -> list[str]:
        if prop == "facing":
            order = ["north", "south", "west", "east", "up", "down"]
            return [v for v in order if v in values] + sorted(v for v in values if v not in order)
        return sorted(values)

    def shape_table(self, variants, state_props) -> dict | None:
        """Outline shapes per state. Horizon takes at most MAX_SHAPE_BOXES finite boxes with
        min < max on every axis; a block breaking that rule makes the game refuse the whole mod."""
        if not variants:
            return None
        keys = [p for p in sorted({p for st, *_ in variants for p in st}) if p in state_props]
        values = {}
        any_shape = False
        for state, model, x, y in variants:
            if not model:
                continue
            boxes = self.boxes_for(model, x, y)
            if boxes is not None:
                boxes = fit_shape(boxes)
            if not boxes:
                boxes = [[0, 0, 0, 1, 1, 1]]
            else:
                any_shape = True
            if keys:
                key = ",".join(state.get(p, "") for p in keys)
                if "" in key.split(","):
                    continue
                values[key] = boxes
            else:
                values["*"] = boxes
        if not any_shape:
            return None
        if not keys:
            return {"default": values["*"]}
        # Collapse identical entries into a default.
        first = next(iter(values.values()))
        if all(v == first for v in values.values()):
            return {"default": first}
        return {"properties": keys, "values": dict(sorted(values.items())), "default": [[0, 0, 0, 1, 1, 1]]}

    # ------------------------------------------------------------------ fluids
    def build_fluids(self) -> None:
        self.fluids_by_block: set[str] = set()
        for ns, _ in MODULES:
            lang = self.lang(ns)
            buckets = sorted(k.split(".", 2)[2] for k in lang if k.startswith(f"item.{ns}.") and k.endswith("_bucket") and k.count(".") == 2)
            for bucket in buckets:
                name = bucket[: -len("_bucket")]
                info = self.stats["fluids"].get(f"{ns}:{name}", {})
                decl = {"world": {}}
                decl["sprite"] = info.get("sprite", "mekanism:mek_liquid/liquid")
                if "tint" in info:
                    decl["tint"] = info["tint"]
                self.fluids[f"{ns}:{name}"] = decl
                self.fluids_by_block.add(f"{ns}:{name}")
                self.report.count("fluids")

    # `getInteractionShape`: the shape a click's face is read from, for blocks whose outline
    # isn't a full cube. Full cube (`withFullBlockInteraction`; the energy cube; the centrifuge
    # and the vibrator, whose upper part is their bounding block's).
    FULL_INTERACTION = (
        "heat_generator", "bio_generator", "gas_burning_generator", "fission_fuel_assembly",
        "control_rod_assembly", "metallurgic_infuser", "pressurized_reaction_chamber",
        "chemical_crystallizer", "chemical_dissolution_chamber", "chemical_infuser", "chemical_oxidizer",
        "chemical_washer", "rotary_condensentrator", "electrolytic_separator", "laser_amplifier",
        "laser_tractor_beam", "resistive_heater", "quantum_entangloporter",
        "antiprotonic_nucleosynthesizer", "qio_drive_array", "isotopic_centrifuge", "seismic_vibrator",
    )
    # Columns along the facing, `(width, height)` in sixteenths, standing on the block behind.
    FACING_INTERACTION = {
        "laser": (8, 16), "qio_importer": (8, 10), "qio_exporter": (8, 10),
        "qio_redstone_adapter": (8, 11), "supercharged_coil": (4, 16),
    }

    @staticmethod
    def facing_column(width: float, height: float, facing: str) -> list:
        """A column `width` sixteenths wide and `height` long, from the face opposite `facing`."""
        axis = {"west": 0, "east": 0, "down": 1, "up": 1, "north": 2, "south": 2}[facing]
        low, high = (16 - width) / 2 / 16, (16 + width) / 2 / 16
        box = [low, low, low, high, high, high]
        backwards = facing in ("north", "west", "down")
        box[axis], box[axis + 3] = (1 - height / 16, 1.0) if backwards else (0.0, height / 16)
        return box

    def interaction_shapes(self) -> None:
        facings = ("north", "south", "west", "east", "up", "down")
        for full, decl in self.blocks.items():
            name = full.split(":")[1]
            if name in self.FULL_INTERACTION or name.endswith(("_energy_cube", "_factory")):
                shape = {"default": [[0, 0, 0, 1, 1, 1]]}
            elif name.endswith("_chemical_tank"):
                shape = {"default": [[3 / 16, 0, 3 / 16, 13 / 16, 1, 13 / 16]]}
            elif name == "obsidian_tnt":
                shape = {"default": [[0, 0, 0, 1, 13.8 / 16, 1]]}
            elif name in self.FACING_INTERACTION:
                width, height = self.FACING_INTERACTION[name]
                values = {f: [self.facing_column(width, height, f)] for f in facings}
                shape = {"properties": ["facing"], "values": values, "default": values["north"]}
            elif name == "logistical_sorter":
                # `SORTER_INTERACTION` is `Shapes.rotateAll` of an upright column, so it stays
                # upright facing sideways and lies along z facing up or down.
                values = {f: [self.facing_column(12, 16, "south" if f in ("up", "down") else "up")] for f in facings}
                shape = {"properties": ["facing"], "values": values, "default": values["north"]}
            else:
                continue
            decl["interaction_shapes"] = shape
            self.report.count("interaction_shapes")

    # The machines with bounding blocks and their footprints, as `src/bounding.rs` has them.
    BOUNDING_MACHINES = {
        "mekanism:digital_miner": "miner", "mekanism:modification_station": "station",
        "mekanism:solar_neutron_activator": "above", "mekanism:seismic_vibrator": "above",
        "mekanism:security_desk": "above", "mekanism:isotopic_centrifuge": "above",
        "mekanism:pigment_mixer": "above", "mekanismgenerators:wind_generator": "wind",
        "mekanismgenerators:advanced_solar_generator": "solar",
    }

    @staticmethod
    def bounding_offsets(footprint: str, facing: str) -> list:
        if footprint == "above":
            return [(0, 1, 0)]
        if footprint == "miner":
            return [(x, y, z) for x in (-1, 0, 1) for y in (0, 1) for z in (-1, 0, 1) if (x, y, z) != (0, 0, 0)]
        if footprint == "station":
            rx, rz = {"north": (-1, 0), "south": (1, 0), "east": (0, -1), "west": (0, 1)}[facing]
            return [(0, 1, 0), (rx, 0, rz), (rx, 1, rz)]
        if footprint == "wind":
            return [(0, y, 0) for y in range(1, 5)]
        return [(0, 1, 0)] + [(x, 2, z) for x in (-1, 0, 1) for z in (-1, 0, 1)]

    # The machines' shapes in `BlockShapes`.
    BLOCK_SHAPES = {
        "mekanism:digital_miner": "DIGITAL_MINER",
        "mekanism:modification_station": "MODIFICATION_STATION",
        "mekanism:solar_neutron_activator": "SOLAR_NEUTRON_ACTIVATOR",
        "mekanism:seismic_vibrator": "SEISMIC_VIBRATOR",
        "mekanism:security_desk": "SECURITY_DESK",
        "mekanism:isotopic_centrifuge": "ISOTOPIC_CENTRIFUGE",
        "mekanism:pigment_mixer": "PIGMENT_MIXER",
        "mekanismgenerators:wind_generator": "WIND_GENERATOR",
        "mekanismgenerators:advanced_solar_generator": "ADVANCED_SOLAR_GENERATOR",
    }

    def java_shape(self, block: str) -> list:
        """The boxes of the machine's `BlockShapes` constant as it faces north, in sixteenths, moved
        by its `.move(x, y, z)` (in blocks)."""
        constant = self.BLOCK_SHAPES[block]
        module = "generators/java/mekanism/generators" if block.startswith("mekanismgenerators:") else "main/java/mekanism"
        path = self.src / module / "common/content/blocktype/BlockShapes.java"
        text = path.read_text()
        m = re.search(rf"VoxelShape> {constant} = Shapes\.rotateHorizontal\((.*?)\);\n", text, re.S)
        if not m:
            die(f"{path}: no {constant}")
        number = r"\s*(-?[\d.]+)\s*"
        boxes = [[float(v) for v in b] for b in re.findall(r"\bbox\(" + ",".join([number] * 6) + r"\)", m.group(1))]
        move = re.search(r"\.move\(" + ",".join([number] * 3) + r"\)", m.group(1))
        by = [float(v) * 16 for v in move.groups()] if move else [0.0] * 3
        return [[v + by[i % 3] for i, v in enumerate(b)] for b in boxes]

    @staticmethod
    def shape_cell(boxes: list, o: tuple) -> list:
        """The part of `boxes` (sixteenths) in the block at offset `o`, in blocks."""
        cell = []
        for b in boxes:
            c = [max(0.0, min(1.0, b[i] / 16 - o[i % 3])) for i in range(6)]
            if all(c[i + 3] - c[i] > 0.01 for i in range(3)):
                cell.append([round(v, 5) for v in c])
        cell = [list(c) for c in sorted(set(map(tuple, cell)))]
        cell = [c for c in cell if not any(d != c and all(d[i] <= c[i] and d[i + 3] >= c[i + 3] for i in range(3)) for d in cell)]
        return fit_shape(cell)

    def bounding_shapes(self) -> None:
        """`TileEntityBoundingBlock.proxyShape`: the part of the machine's shape over each bounding
        block, as values of the bounding block's `shape` state, and the table the native code
        picks them from. A spot the shape leaves empty stays a full cube (`full`)."""
        shapes: dict[str, list] = {"full": [[0, 0, 0, 1, 1, 1]]}
        names: dict[str, str] = {}
        rows = []
        for full, footprint in self.BOUNDING_MACHINES.items():
            seen = set()
            java = self.java_shape(full)
            own = {}
            for state, model, x, y in self.blockstate_info(*full.split(":"))[1]:
                facing = state.get("facing")
                if not facing or facing in seen:
                    continue
                seen.add(facing)
                boxes = [self.rotate_box(b, x, y) for b in java]
                own[facing] = self.shape_cell(boxes, (0, 0, 0))
                for o in self.bounding_offsets(footprint, facing):
                    cell = self.shape_cell(boxes, o)
                    if not cell:
                        continue
                    key = json.dumps(cell)
                    if key not in names:
                        names[key] = f"s{len(names)}"
                        shapes[names[key]] = cell
                    rows.append((full, facing, o, names[key]))
            self.blocks[full]["shapes"] = {"properties": ["facing"], "values": dict(sorted(own.items())), "default": [[0, 0, 0, 1, 1, 1]]}
        decl = self.blocks["mekanism:bounding_block"]
        decl["state_properties"] = {"shape": {"type": "enum", "values": list(shapes)}}
        decl["state_properties"]["waterlogged"] = {"type": "boolean"}
        decl["default_state"] = {"shape": "full"}
        decl["shapes"] = {"properties": ["shape"], "values": shapes, "default": shapes["full"]}
        self.report.count("bounding_shapes", len(shapes))
        # Written with the other generated files (`main`), which empties their folder first.
        self.bounding_table = [
            "// Generated by tools/convert.py (`bounding_shapes`): don't edit.",
            "",
            "/// The `shape` state of the bounding block at an offset from a machine facing a way; `full`",
            "/// where none is listed.",
            f"pub const SHAPES: [(&str, &str, [i32; 3], &str); {len(rows)}] = [",
            *[f"    (\"{m}\", \"{f}\", [{o[0]}, {o[1]}, {o[2]}], \"{n}\")," for m, f, o, n in rows],
            "];",
        ]

    # ------------------------------------------------------------------ items
    def classify_item(self, ns: str, name: str) -> dict:
        s = self.stats
        full = f"{ns}:{name}"
        if full in s["items"]:
            return copy.deepcopy(s["items"][full])
        if ns == "mekanismtools":
            return self.tool_item(name)
        if full in GEAR:
            return copy.deepcopy(GEAR[full])
        if name.endswith("_spawn_egg"):
            # The entity types are tools/gen_baby_mobs.py's.
            entity = f"{ns}:{name[:-len('_spawn_egg')]}"
            return {"template": f"minecraft:{name.removeprefix('baby_')}", "components": {"minecraft:entity_data": {"id": entity}}}
        for prefix in s["plain_item_prefixes"]:
            if name.startswith(prefix):
                return {"template": "minecraft:iron_ingot"}
        return {"template": "minecraft:stick", "max_stack_size": 1}

    def incorrect_tag(self, tag: str) -> str:
        """A mod `incorrect_for_*` block tag that only names one vanilla tag resolves to it, so the
        tool rule doesn't depend on mod block tags loading."""
        ns, _, path = tag.partition(":")
        src = self.data.get(f"{ns}/tags/block/{path}.json")
        values = load(src).get("values", []) if src else []
        if len(values) == 1 and isinstance(values[0], str) and values[0].startswith("#minecraft:"):
            return values[0][1:]
        return tag

    @staticmethod
    def tool_component(mines: list[str], speed: float, incorrect: str) -> dict:
        """Vanilla's `ToolMaterial.applyToolProperties`: blocks of `incorrect` drop nothing, blocks
        of each `mines` tag mine at `speed` and drop."""
        rules = [{"blocks": f"#{incorrect}", "correct_for_drops": False}]
        rules += [{"blocks": f"#minecraft:mineable/{m}", "correct_for_drops": True, "speed": speed} for m in mines]
        return {"rules": rules, "default_mining_speed": 1.0, "damage_per_block": 1, "can_destroy_blocks_in_creative": True}

    @staticmethod
    def attack(mat: dict, kind: str) -> list:
        """Vanilla's `Item.Properties.tool`/`sword` attribute modifiers: damage is the kind's plus the
        material's bonus (BaseMekanismMaterial's defaults; axes per material; paxels an axe's + 1)."""
        bonus = mat["attack_bonus"]
        axe_damage, axe_speed = mat["axe"]
        damage, speed = {
            "sword": (3.0, -2.4),
            "shovel": (1.5, -3.0),
            "pickaxe": (1.0, -2.8),
            "axe": (axe_damage, axe_speed),
            "hoe": (-bonus, bonus - 3.0),
            "paxel": (axe_damage + 1.0, -2.4),
        }[kind]
        return [
            {"type": "minecraft:attack_damage", "id": "minecraft:base_attack_damage", "amount": round(damage + bonus, 4), "operation": "add_value", "slot": "mainhand"},
            {"type": "minecraft:attack_speed", "id": "minecraft:base_attack_speed", "amount": round(speed, 4), "operation": "add_value", "slot": "mainhand"},
        ]

    # Attack duration, damage multiplier, delay, then time and speed threshold of the dismount, the
    # knockback and the damage, in seconds and blocks a second (`*MaterialDefaults.spear*`; 5.1 and
    # 4.6 are BaseMekanismMaterial's defaults).
    SPEARS = {
        "bronze": (0.9, 0.88, 0.65, 3.25, 11.5, 7.5, 5.1, 11.75, 4.6),
        "lapis_lazuli": (0.8, 0.82, 0.65, 4.0, 13.0, 8.75, 5.1, 13.25, 4.6),
        "osmium": (1.15, 1.2, 0.7, 2.5, 8.25, 5.5, 5.1, 8.5, 4.6),
        "refined_glowstone": (0.95, 0.95, 0.6, 3.0, 12.0, 7.5, 5.1, 12.5, 4.6),
        "refined_obsidian": (1.55, 1.7, 0.2, 1.5, 5.0, 2.75, 5.1, 3.75, 4.6),
        "steel": (1.05, 1.075, 0.55, 2.75, 10.5, 6.5, 5.1, 10.5, 4.6),
    }

    @classmethod
    def spear(cls, material: str, mat: dict) -> dict:
        """Vanilla's `Item.Properties.spear` with the material's numbers; the components that don't
        depend on the material (piercing, reach, charge, damage type) stay the template's."""
        duration, multiplier, delay, off_t, off_v, kb_t, kb_v, hurt_t, hurt_v = cls.SPEARS[material]
        ticks = lambda s: round(s * 20)  # noqa: E731
        return {
            "minecraft:max_damage": mat["durability"],
            "minecraft:kinetic_weapon": {
                "contact_cooldown_ticks": 10,
                "delay_ticks": ticks(delay),
                "dismount_conditions": {"max_duration_ticks": ticks(off_t), "min_speed": off_v},
                "knockback_conditions": {"max_duration_ticks": ticks(kb_t), "min_speed": kb_v},
                "damage_conditions": {"max_duration_ticks": ticks(hurt_t), "min_relative_speed": hurt_v},
                "forward_movement": 0.38,
                "damage_multiplier": multiplier,
                "sound": "minecraft:item.spear.use",
                "hit_sound": "minecraft:item.spear.hit",
            },
            "minecraft:attack_animation": {"type": "stab", "duration": ticks(duration)},
            "minecraft:attribute_modifiers": [
                {"type": "minecraft:attack_damage", "id": "minecraft:base_attack_damage", "amount": mat["attack_bonus"], "operation": "add_value", "slot": "mainhand"},
                {"type": "minecraft:attack_speed", "id": "minecraft:base_attack_speed", "amount": round(1.0 / duration - 4.0, 4), "operation": "add_value", "slot": "mainhand"},
            ],
        }

    @staticmethod
    def material_common(mat: dict, components: dict, armor: bool = False) -> dict:
        """`ToolsItems.setCommonProperties` and the material's `toToolMaterial`/`toArmorMaterial`:
        its own enchantability and repair items (not the vanilla template's), fire-proof when it
        doesn't burn (refined obsidian)."""
        components["minecraft:enchantable"] = {"value": mat["armor_enchantability" if armor else "enchantability"]}
        components["minecraft:repairable"] = {"items": mat["repair"]}
        if mat["vanilla"] == "netherite":
            components["minecraft:damage_resistant"] = {"types": "#minecraft:is_fire"}
        return components

    @staticmethod
    def armor_modifiers(mat: dict, kind: str, slot: str) -> list:
        """`ArmorMaterial.createAttributes`: the piece's defense, the material's toughness and
        knockback resistance (when above 0), under `minecraft:armor.<type>`."""
        mid = f"minecraft:armor.{kind}"
        out = [_modifier("armor", mid, float(mat["defense"][kind]), slot), _modifier("armor_toughness", mid, float(mat["toughness"]), slot)]
        if mat["knockback_resistance"] > 0:
            out.append(_modifier("knockback_resistance", mid, float(mat["knockback_resistance"]), slot))
        return out

    def tool_item(self, name: str) -> dict:
        tools = self.stats["tools"]
        paxel_mines = ["pickaxe", "axe", "shovel"]
        for material, mat in tools["materials"].items():
            if not name.startswith(material + "_"):
                continue
            kind = name[len(material) + 1:]
            incorrect = self.incorrect_tag(f"mekanismtools:incorrect_for_{material}_tool")
            common = lambda c, armor=False: self.material_common(mat, c, armor)  # noqa: E731
            if kind == "paxel":
                # ToolsItems.paxel: the material's tool properties over the paxel tag, and the
                # axe's block transformer (stripping); twice the durability (BaseMekanismMaterial).
                return {
                    "template": f"minecraft:{mat['vanilla']}_pickaxe",
                    "components": common({
                        "minecraft:max_damage": mat["durability"] * 2,
                        "minecraft:tool": self.tool_component(paxel_mines, mat["speed"], incorrect),
                        "minecraft:block_transformer": "minecraft:axe",
                        "minecraft:attribute_modifiers": self.attack(mat, kind),
                    }),
                }
            if kind in ("pickaxe", "axe", "shovel", "hoe"):
                return {
                    "template": f"minecraft:{mat['vanilla']}_{kind}",
                    "components": common({
                        "minecraft:max_damage": mat["durability"],
                        "minecraft:tool": self.tool_component([kind], mat["speed"], incorrect),
                        "minecraft:attribute_modifiers": self.attack(mat, kind),
                    }),
                }
            if kind == "sword":
                return {
                    "template": f"minecraft:{mat['vanilla']}_{kind}",
                    "components": common({"minecraft:max_damage": mat["durability"], "minecraft:attribute_modifiers": self.attack(mat, kind)}),
                }
            if kind in ("helmet", "chestplate", "leggings", "boots"):
                slot = {"helmet": "head", "chestplate": "chest", "leggings": "legs", "boots": "feet"}[kind]
                sound = "minecraft:item.armor.equip_diamond" if material == "lapis_lazuli" else "minecraft:item.armor.equip_iron"
                return {
                    "template": f"minecraft:{mat['armor_vanilla']}_{kind}",
                    "components": common({
                        "minecraft:max_damage": mat["armor"][kind],
                        "minecraft:equippable": {"slot": slot, "asset_id": f"mekanismtools:{material}", "equip_sound": sound},
                        "minecraft:attribute_modifiers": self.armor_modifiers(mat, kind, slot),
                    }, armor=True),
                }
            if kind == "spear":
                return {"template": f"minecraft:{mat['vanilla']}_spear", "components": common(self.spear(material, mat))}
            if kind in ("horse_armor", "nautilus_armor"):
                vanilla = "diamond" if mat["armor_vanilla"] in ("diamond", "netherite") else "iron"
                # `Item.Properties.horseArmor`/`nautilusArmor` with the material's BODY armour.
                # Its `equippable` is vanilla's with the material's asset.
                horse = kind == "horse_armor"
                equippable = {
                    "slot": "body",
                    "asset_id": f"mekanismtools:{material}",
                    "equip_sound": "minecraft:entity.horse.armor" if horse else "minecraft:item.armor.equip_nautilus",
                    "allowed_entities": "#minecraft:can_wear_horse_armor" if horse else "#minecraft:can_wear_nautilus_armor",
                    "damage_on_hurt": False,
                    "can_be_sheared": True,
                    "shearing_sound": "minecraft:item.horse_armor.unequip" if horse else "minecraft:item.armor.unequip_nautilus",
                }
                if not horse:
                    equippable["equip_on_interact"] = True
                components = {"minecraft:equippable": equippable, "minecraft:attribute_modifiers": self.armor_modifiers(mat, "body", "body")}
                if mat["vanilla"] == "netherite":
                    components["minecraft:damage_resistant"] = {"types": "#minecraft:is_fire"}
                return {"template": f"minecraft:{vanilla}_{kind}", "components": components}
            if kind == "shield":
                # ToolCollection's shield: the material's `BlocksAttacks` (block delay, damage
                # reduction factor, item damage threshold), repair items and enchantability.
                sh = mat["shield"]
                return {
                    "template": "minecraft:shield",
                    "components": common({
                        "minecraft:max_damage": mat["shield_durability"],
                        "minecraft:blocks_attacks": {
                            "block_delay_seconds": sh["block_delay"],
                            "disable_cooldown_scale": 1.0,
                            "damage_reductions": [{"horizontal_blocking_angle": 90.0, "base": 0.0, "factor": sh["reduction_factor"]}],
                            "item_damage": {"threshold": sh["threshold"], "base": 1.0, "factor": 1.0},
                            "bypassed_by": "#minecraft:bypasses_shield",
                            "block_sound": "minecraft:item.shield.block",
                            "disabled_sound": "minecraft:item.shield.break",
                        },
                    }),
                }
        # Vanilla-material paxels (wood, stone, iron, gold, diamond, netherite).
        m = re.match(r"(wood|stone|copper|iron|gold|diamond|netherite)_paxel$", name)
        if m:
            vanilla = {"wood": "wooden", "gold": "golden"}.get(m.group(1), m.group(1))
            # VanillaPaxelMaterialCreator: the vanilla material's speed and tier, twice its durability.
            durability, speed = VANILLA_TOOL_MATERIALS[m.group(1)]
            return {
                "template": f"minecraft:{vanilla}_pickaxe",
                "components": {
                    "minecraft:max_damage": durability * 2,
                    "minecraft:tool": self.tool_component(paxel_mines, speed, f"minecraft:incorrect_for_{'wooden' if m.group(1) == 'wood' else m.group(1)}_tool"),
                    "minecraft:block_transformer": "minecraft:axe",
                },
            }
        self.report.note("tool items with no stats (plain item)", name)
        return {"template": "minecraft:stick", "max_stack_size": 1}

    def build_items(self) -> None:
        for ns, _ in MODULES:
            lang = self.lang(ns)
            names = [k.split(".", 2)[2] for k in lang if k.startswith(f"item.{ns}.") and k.count(".") == 2]
            for name in sorted(names):
                if name.endswith("_bucket") and f"{ns}:{name[:-7]}" in self.fluids:
                    continue
                self.items[f"{ns}:{name}"] = self.classify_item(ns, name)
                self.report.count(f"items.{ns}")

    # ------------------------------------------------------------------ writing
    def write(self) -> None:
        for d in ("assets", "data"):
            shutil.rmtree(self.out / d, ignore_errors=True)
        gen = self.out / "src" / "generated"
        # `tools/gen_config.py` writes this one.
        config = gen / "config.rs"
        kept = config.read_bytes() if config.exists() else None
        shutil.rmtree(gen, ignore_errors=True)
        if kept is not None:
            gen.mkdir(parents=True)
            config.write_bytes(kept)
        self.write_assets()
        self.write_data()
        # The game test structures (src/game_tests.rs) live in data/ too, which this rewrites.
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import gen_test_structures
        gen_test_structures.main(self.out / "data/mekanism/structure/test")
        self.write_declarations()
        self.write_transmitters()
        self.write_generated()
        (gen / "bounding_shapes.rs").write_text("\n".join(self.bounding_table) + "\n")
        self.write_overrides()
        self.write_report()

    def keep_asset(self, rel: str) -> bool:
        parts = rel.split("/")
        ns = parts[0]
        if rel.endswith(SKIP_SUFFIXES):
            return False
        if ns == "minecraft":
            return parts[1] == "atlases"
        if ns not in OWN:
            return False
        if len(parts) == 2:
            return parts[1] in ASSET_FILES
        return parts[1] in ASSET_DIRS

    def game_textures(self) -> dict:
        """Leaves out the textures that are Minecraft's own pictures, copied or recoloured
        (`tools/overrides/game_textures.json`, by `tools/gen_game_textures.py`): ones drawn for this
        mod stand in, `src/game_textures.rs` makes them from the player's textures, or models and
        screens name the game's own. `tools/check_textures.py` fails when one is back."""
        made = load(self.out / "tools/overrides/game_textures.json")
        for rel in made["left_out"]:
            drawn = self.out / "tools/overrides/assets" / rel
            if drawn.exists():
                self.assets[rel] = drawn
                self.report.count("assets.textures_drawn")
            else:
                del self.assets[rel]
                self.report.count("assets.textures_from_the_game")
        return made

    def write_assets(self) -> None:
        made = self.game_textures()
        for rel, src in sorted(self.assets.items()):
            if not self.keep_asset(rel):
                if rel.split("/")[0] in OWN | {"minecraft"}:
                    self.report.count("assets.skipped")
                continue
            parts = rel.split("/")
            if parts[1] == "lang":
                # Horizon resource paths are lowercase (`ry_UA.json` is vanilla's `ry_ua`).
                rel = rel.lower()
            dst = self.out / "assets" / rel
            if parts[-1] == "refined_glowstone.png" and "/textures/entity/equipment/humanoid" in rel:
                # `GlowArmor` draws the worn piece at full light: an emissive overlay (`_e`, which
                # Horizon draws full bright over the layer) of the whole texture does the same.
                glow = dst.with_name("refined_glowstone_e.png")
                glow.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, glow)
            if parts[1] == "items" and rel.endswith(".json"):
                d = load(src)
                # Components the original model reads stay registered for the native code, even
                # where the model falls back (Horizon's item models read only vanilla ones).
                self.collect_components(d)
                d["model"] = self.fix_item_model(d["model"], rel)
                dump(dst, d)
            elif rel in ("minecraft/atlases/blocks.json", "minecraft/atlases/items.json") or parts[1] == "atlases" and rel.endswith(".json") and len(self.asset_layers.get(rel, [])) > 1:
                # Several modules add to one atlas: the packs' sources add up.
                sources = []
                for layer in self.asset_layers[rel]:
                    for s in load(layer).get("sources", []):
                        if s not in sources:
                            sources.append(s)
                if rel == "minecraft/atlases/blocks.json":
                    # Native code draws the baby mobs' models from sprites (src/baby_models.rs).
                    sources.append({"type": "minecraft:directory", "source": "entity/baby", "prefix": "entity/baby/"})
                    # The laser's beam is drawn from its particle texture (src/laser.rs).
                    sources.append({"type": "minecraft:single", "resource": "mekanism:particle/laser"})
                    # Banner patterns on the shields' models (`shield_patterns`).
                    sources.append({"type": "minecraft:directory", "source": "entity/shield", "prefix": "entity/shield/"})
                    # The Robit's skins (src/robit_screen.rs), an atlas of their own in Mekanism.
                    sources.append({"type": "minecraft:directory", "source": "entity/robit", "prefix": "entity/robit/"})
                    # The MekaSuit's see-through modulator tank (src/mekasuit_model.rs).
                    sources.append({"type": "minecraft:single", "resource": "mekanism:entity/armor/mekasuit_gravitational_modulator"})
                # The textures made from the game's own while it loads (src/game_textures.rs).
                sources += made.get(Path(rel).stem, [])
                dump(dst, {"sources": sources})
            elif parts[1] == "blockstates" and rel.endswith(".json"):
                dump(dst, self.fix_blockstate(load(src), rel))
            elif parts[1] == "models" and rel.endswith(".json"):
                dump(dst, self.fix_model(load(src), rel))
            else:
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dst)
            self.report.count("assets.files")
        # The universal cable's energy (`MekanismRenderer.ENERGY_ICON_LOCATION`) is drawn by its
        # block entity, which takes sprites from the folders Horizon packs: a copy under `block/`.
        for ext in (".png", ".png.mcmeta"):
            src = self.assets.get(f"mekanism/textures/mek_liquid/energy{ext}")
            if src:
                dst = self.out / "assets/mekanism/textures/block/transmitter_energy" f"{ext}"
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dst)
        # Gauges and bars draw a chemical's texture (`Chemical.icon`) and energy's
        # (`mek_liquid/energy`) tiled and tinted (`GuiGauge`, `GuiBar`); screens draw only GUI
        # sprites, so the still textures get copies under `gui/sprites/chemical/` (`src/gui.rs`).
        for rel, src in sorted(self.assets.items()):
            m = re.match(r"mekanism/textures/(mek_liquid|mek_chemical)/(.+?)(\.png(?:\.mcmeta)?)$", rel)
            if m and not m.group(2).endswith("_flow"):
                dst = self.out / "assets/mekanism/textures/gui/sprites/chemical" / m.group(1) / f"{m.group(2)}{m.group(3)}"
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dst)
                self.report.count("assets.gui_chemical_sprites")
        # The SPS's effects (`RenderSPS`: `render/energy_effect.png`, `render/sps_orbit_effect.png`)
        # are drawn by its keeper's block entity from the block atlas: copies under `block/sps/`.
        for name, out in (("energy_effect", "energy_effect"), ("sps_orbit_effect", "orbit_effect")):
            src = self.assets.get(f"mekanism/render/{name}.png")
            if src:
                dst = self.out / "assets/mekanism/textures/block/sps" / f"{out}.png"
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dst)
        # The turbine's blades (`ModelTurbine`: `render/turbine.png`), the same way (`src/turbine.rs`).
        src = self.assets.get("mekanismgenerators/render/turbine.png")
        if src:
            shutil.copyfile(src, self.out / "assets/mekanismgenerators/textures/block/turbine_blades.png")
        self.flame_model()
        self.bucket_fluid_mask()
        self.fluid_tank_fill_models()
        self.teleporter_portal_model()
        for rel, model in sorted(self.extra_models.items()):
            dump(self.out / "assets" / rel, model)
            self.report.count("assets.generated_models")

    def fix_item_model(self, node, rel):
        """Walks an item model tree (only the nodes that are models: tints, properties and
        cases keep their own `type`s) and swaps Mekanism's Java-drawn kinds for their base model."""
        if not isinstance(node, dict):
            return node
        kind = node.get("type")
        node = dict(node)
        if kind == "minecraft:condition" and all(self.is_shield(node.get(k)) for k in ("on_true", "on_false")):
            # The shield model below is already in the item's space (`scale(1, -1, -1)` applied).
            node.pop("transformation", None)
        if self.is_shield(node):
            return self.shield_model(node)
        if kind == "minecraft:special":
            special = node.get("model", {}).get("type")
            if special == "mekanism:robit":
                return self.robit_item()
            if special in NATIVE_SPECIAL_TYPES:
                self.report.count("item_models.native_special")
                return node
            if special not in VANILLA_SPECIAL_TYPES:
                self.report.note("item models drawn by Java renderers (static base model for now)", f"{rel} ({special})")
                return {"type": "minecraft:model", "model": node["base"]}
            return node
        if kind == "mekanism:qio_drive_item":
            # `QIODriveArrayItemModel`: drawn by the port's special renderer (`src/visuals.rs`).
            self.report.count("item_models.native_special")
            return {"type": "minecraft:special", "base": node["model"], "model": {"type": kind}}
        if kind == "neoforge:trimmed_armor":
            return self.trimmed_armor(node, rel)
        if kind == "neoforge:fluid_container":
            # NeoForge's bucket mask isn't in Horizon's assets, and a missing mask draws the
            # fluid over the whole square: the mod ships its own (`bucket_fluid_mask`).
            node["textures"] = {k: (BUCKET_MASK if v == NEOFORGE_BUCKET_MASK else v) for k, v in node.get("textures", {}).items()}
            self.report.count("item_models.fluid_container_own_mask")
            return node
        if kind == "mekanism:component_item":
            return self.component_item(node, rel)
        prop = node.get("property")
        component = node.get("component")
        if prop == "minecraft:component" and component in NATIVE_SELECT_PROPERTIES:
            # A select on a Mekanism component the port answers itself (`src/visuals.rs`).
            node = {k: v for k, v in node.items() if k != "component"}
            node["property"] = component
            prop, component = component, None
            self.report.count("item_models.native_select")
        if prop == "minecraft:has_component" and component in NATIVE_CONDITION_PROPERTIES:
            node = {k: v for k, v in node.items() if k not in ("component", "ignore_default")}
            node["property"] = component
            prop, component = component, None
        if prop in NATIVE_CONDITION_PROPERTIES:
            self.report.count("item_models.native_condition")
            for key in ("on_true", "on_false"):
                node[key] = self.fix_item_model(node[key], rel)
            return node
        if prop in NATIVE_SELECT_PROPERTIES:
            # A case on a component's fields (the walkie-talkie's `{channel, running}`) is told as
            # `field=value,...` in name order, which the property answers the same way.
            def when(w):
                if isinstance(w, list):
                    return [when(x) for x in w]
                if isinstance(w, dict):
                    return ",".join(f"{k}={json.dumps(v)}" for k, v in sorted(w.items()))
                return w
            node["cases"] = [dict(c, when=when(c["when"]), model=self.fix_item_model(c["model"], rel)) for c in node.get("cases", [])]
            if "fallback" in node:
                node["fallback"] = self.fix_item_model(node["fallback"], rel)
            return node
        if prop in ("minecraft:component", "minecraft:has_component") and isinstance(component, str) and component.split(":")[0] in OWN:
            # Horizon reads only vanilla component types here: show the default branch.
            self.report.note("item models reading Mekanism data components (default branch shown)", f"{rel} ({component})")
            branch = node.get("fallback") or node.get("on_false")
            if branch is None:
                branch = {"type": "minecraft:model", "model": self.find_model_string(node) or "minecraft:item/barrier"}
            return self.fix_item_model(branch, rel)
        if isinstance(prop, str) and prop.split(":")[0] in OWN:
            # A property Mekanism's Java code computes: show the default branch.
            self.report.note("item model properties computed by Java code (default branch shown)", f"{rel} ({prop})")
            branch = node.get("fallback") or node.get("on_false")
            if branch is None:
                branch = {"type": "minecraft:model", "model": self.find_model_string(node) or "minecraft:item/barrier"}
            return self.fix_item_model(branch, rel)
        if kind == "minecraft:model" and isinstance(node.get("tints"), list):
            tints = []
            for t in node["tints"]:
                if isinstance(t, dict) and t.get("type") in NATIVE_TINT_SOURCES:
                    self.report.count("item_models.native_tint")
                elif isinstance(t, dict) and str(t.get("type", "")).split(":")[0] in OWN:
                    self.report.note("item tints computed by Java code (untinted for now)", f"{rel} ({t['type']})")
                    t = {"type": "minecraft:constant", "value": -1}
                tints.append(t)
            node["tints"] = tints
        if kind == "minecraft:composite":
            node["models"] = [self.fix_item_model(m, rel) for m in node.get("models", [])]
        elif kind == "minecraft:condition":
            for key in ("on_true", "on_false"):
                if key in node:
                    node[key] = self.fix_item_model(node[key], rel)
        elif kind in ("minecraft:select", "minecraft:range_dispatch"):
            for key in ("cases", "entries"):
                if key in node:
                    node[key] = [dict(c, model=self.fix_item_model(c["model"], rel)) for c in node[key]]
            if "fallback" in node:
                node["fallback"] = self.fix_item_model(node["fallback"], rel)
        elif kind and kind not in VANILLA_ITEM_MODEL_TYPES:
            model = node.get("model") if isinstance(node.get("model"), str) else node.get("base")
            if not isinstance(model, str):
                model = self.find_model_string(node) or "minecraft:item/barrier"
            self.report.note("item models drawn by Java renderers (static base model for now)", f"{rel} ({kind})")
            return {"type": "minecraft:model", "model": model}
        return node

    def robit_skins(self):
        """Mekanism's robit skins (a datapack registry): id, the advancement that unlocks it or
        None, its model and its textures."""
        out = []
        for rel, src in sorted(self.data.items()):
            m = re.match(r"(mekanism\w*)/mekanism/robit_skin/(.+)\.json$", rel)
            if m:
                skin = load(src)
                out.append((f"{m.group(1)}:{m.group(2)}", skin.get("advancement"), skin.get("custom_model", "mekanism:robit/robit"), skin["textures"]))
        return out

    def robit_item(self):
        """`RenderRobitItem`: the Robit in its skin's first texture. A select on the skin
        (`src/looks.rs`) over a model each; every texture has a plain model for the entity too."""
        transforms = load(self.assets["mekanism/models/item/robit_transforms.json"])
        cases, fallback = [], None
        for skin, _, model, textures in self.robit_skins():
            name, shape = skin.split(":")[1], model.split("/")[-1]
            base = f"mekanism/models/item/robit/base_{shape}.json"
            if base not in self.extra_models:
                src = load(self.assets[f"mekanism/models/{model.split(':')[1]}.json"])
                self.extra_models[base] = {**src, "display": transforms["display"], "gui_light": "side", "textures": {**src.get("textures", {}), **transforms["textures"]}}
            for texture in textures:
                ns, path = texture.split(":")
                self.extra_models[f"{ns}/models/robit/skin/{path}.json"] = {"parent": model, "textures": {"robit": f"{ns}:entity/robit/{path}", "particle": f"{ns}:entity/robit/{path}"}}
            ns, path = textures[0].split(":")
            self.extra_models[f"mekanism/models/item/robit/{name}.json"] = {"parent": f"mekanism:item/robit/base_{shape}", "textures": {"robit": f"{ns}:entity/robit/{path}"}}
            shown = {"type": "minecraft:model", "model": f"mekanism:item/robit/{name}"}
            cases.append({"when": skin, "model": shown})
            if skin == "mekanism:robit":
                fallback = shown
        return {"type": "minecraft:select", "property": "mekanism:robit_skin", "cases": cases, "fallback": fallback}

    def component_item(self, node, rel):
        """Mekanism's `component_item` model (`ComponentItemModel`): the base model with its
        texture `<ns>:item/<registry>/<key>` by the stack's upgrade or module type. Here a select
        on `mekanism:<registry>_type` (answered by `src/visuals.rs`) over one generated model per
        texture; the fallback is the first one."""
        reg_ns, reg = node["mek_data"].split(":")
        prefix = f"{reg_ns}/textures/item/{reg}/"
        names = sorted(r[len(prefix):-4] for r in self.assets if r.startswith(prefix) and r.endswith(".png"))
        if not names:
            die(f"{rel}: no textures under {prefix}")
        cases = []
        for name in names:
            model = f"{reg_ns}:item/{reg}/{name}"
            self.extra_models[f"{reg_ns}/models/item/{reg}/{name}.json"] = {
                "parent": node["model"],
                "textures": {"layer0": f"{reg_ns}:item/{reg}/{name}", reg: f"{reg_ns}:item/{reg}/{name}"},
            }
            cases.append({"when": f"{reg_ns}:{name}", "model": {"type": "minecraft:model", "model": model}})
        self.report.count("item_models.component_item")
        return {"type": "minecraft:select", "property": f"{reg_ns}:{reg}_type", "cases": cases, "fallback": cases[0]["model"]}

    def trimmed_armor(self, node, rel):
        """NeoForge's `trimmed_armor` as vanilla writes trimmed armour: a `trim_material` select
        over one `<item>_<material>_trim` model per vanilla trim material (layer0 the armour,
        layer1 the trim sprite vanilla's items atlas makes). Mekanism's own trim materials need
        their palettes in the atlas, which NeoForge adds at runtime: they show the plain item."""
        base = node["base_model"]
        base_id = base.get("model") if isinstance(base, dict) else None
        ns, _, path = base_id.partition(":")
        src = self.assets.get(f"{ns}/models/{path}.json")
        layer0 = load(src).get("textures", {}).get("layer0") if src else None
        if not layer0:
            self.report.note("trimmed armour without a layer0 texture (plain model)", rel)
            return self.fix_item_model(base, rel)
        trim = node["base_trim_texture"]
        replacement = node.get("palette_replacement") or {}
        sprites = set(self.vanilla["textures"])
        item_ns, _, item_path = rel.partition("/items/")
        item_name = item_path[: -len(".json")]
        cases = []
        for material in self.vanilla["registries"]["trim_material"]:
            palette = material
            if replacement.get("target") == f"minecraft:trim/{material}":
                wanted = replacement["replacement"]
                if wanted.startswith("minecraft:trim/") and f"{trim.split(':', 1)[1]}_{wanted.split('/', 1)[1]}" in sprites:
                    palette = wanted.split("/", 1)[1]
                else:
                    self.report.note("armour trim palette replacements needing NeoForge's runtime palettes (vanilla palette used)", f"{rel} ({wanted})")
            sprite = f"{trim}_{palette}"
            if sprite.split(":", 1)[1] not in sprites:
                die(f"{rel}: trim sprite {sprite} isn't in vanilla's items atlas")
            model = f"{item_ns}:item/{item_name}_{material}_trim"
            self.extra_models[f"{item_ns}/models/item/{item_name}_{material}_trim.json"] = {
                "parent": "minecraft:item/generated",
                "textures": {"layer0": layer0, "layer1": sprite},
            }
            cases.append({"when": f"minecraft:{material}", "model": {"type": "minecraft:model", "model": model}})
        self.report.count("item_models.trimmed_armor")
        return {"type": "minecraft:select", "property": "minecraft:trim_material", "cases": cases, "fallback": self.fix_item_model(base, rel)}

    def find_model_string(self, node):
        if isinstance(node, dict):
            for k, v in node.items():
                if k == "model" and isinstance(v, str):
                    return v
                r = self.find_model_string(v)
                if r:
                    return r
        if isinstance(node, list):
            for v in node:
                r = self.find_model_string(v)
                if r:
                    return r
        return None

    def fix_blockstate(self, d, rel):
        if any(isinstance(v, dict) and v.get("type") == "mekanism:special/qio_redstone_adapter" for v in d.get("variants", {}).values()):
            d = self.qio_redstone_adapter_states(d)
            self.report.count("blockstates.qio_redstone_adapter")
        for key, v in list(d.get("variants", {}).items()):
            vs = v if isinstance(v, list) else [v]
            fixed = []
            for var in vs:
                if var.get("type") and var["type"] != "minecraft:model":
                    inner = None
                    for k in ("tier_model",):
                        if isinstance(var.get(k), dict):
                            inner = var[k]
                    if inner is None:
                        inner = {k: val for k, val in var.items() if k in ("model", "x", "y", "uvlock", "weight")}
                        model = self.typed_variant_model(var)
                        if model:
                            inner["model"] = model
                    if var["type"] in NATIVE_BLOCKSTATE_TYPES:
                        self.report.count("blockstates.native_drawn")
                    else:
                        self.report.note("blockstate variants drawn by Java code (plain model for now)", f"{rel} ({var['type']})")
                    var = inner
                fixed.append(var)
            d["variants"][key] = fixed if isinstance(v, list) else fixed[0]
        return d

    def qio_redstone_adapter_states(self, d):
        """`QIORedstoneAdapterModel`: an online adapter shows its lit model while it emits
        (`TileEntityQIORedstoneAdapter.EMITTING`, model data) and its unlit one otherwise. Horizon
        models have no block entity data, so this is an `emitting` block state property the
        adapter sets (`src/qio.rs`)."""
        variants = {}
        for key, var in d["variants"].items():
            props = dict(p.split("=", 1) for p in key.split(",") if p)
            for emitting in ("false", "true"):
                k = ",".join(f"{n}={v}" for n, v in sorted(dict(props, emitting=emitting).items()))
                if isinstance(var, dict) and var.get("type") == "mekanism:special/qio_redstone_adapter":
                    model = var["lit"] if emitting == "true" else var["unlit"]
                    inner = {n: val for n, val in var.items() if n in ("x", "y", "uvlock")}
                    variants[k] = dict(inner, model=model)
                else:
                    variants[k] = var
        return dict(d, variants=variants)

    def fix_model(self, d, rel):
        if d.get("textures"):
            d = {**d, "textures": {k: GAME_TEXTURES.get(t, t) if isinstance(t, str) else t for k, t in d["textures"].items()}}
        loader = d.get("loader")
        if loader == "mekanism:energy_cube":
            return self.energy_cube_model(d, rel)
        if loader and loader not in SUPPORTED_LOADERS:
            self.report.note("models with a Java loader (loader dropped)", f"{rel} ({loader})")
            d = {k: v for k, v in d.items() if k != "loader"}
            if "parent" not in d and "elements" not in d:
                d["parent"] = "minecraft:block/cube_all"
        return d

    def energy_cube_model(self, d, rel):
        """Mekanism's energy cube base (`EnergyCubeBaseGeometry`): the frame is the block's own
        model; each side's LEDs (unlit, or lit with Mekanism's UV shift and full emission) and
        port become models under `block/energy_cube/side/`, drawn by `src/visuals.rs` by the
        cube's energy configuration (`CubeSideState`)."""
        ns = rel.split("/")[0]
        textures = d.get("textures", {})
        shift_u, shift_v = d["leds"]["lit_uv_shift"]

        def lit(element):
            e = dict(element, light_emission=15)
            faces = {}
            for face, f in element["faces"].items():
                f = dict(f)
                if "uv" in f:
                    u0, v0, u1, v1 = f["uv"]
                    f["uv"] = [u0 + shift_u, v0 + shift_v, u1 + shift_u, v1 + shift_v]
                faces[face] = f
            e["faces"] = faces
            return e

        for side in CUBE_SIDES:
            parts = {
                "led": d["leds"][side],
                "led_lit": [lit(e) for e in d["leds"][side]],
                "port": d["ports"][side],
            }
            for part, elements in parts.items():
                self.extra_models[f"{ns}/models/block/energy_cube/side/{part}_{side}.json"] = {"textures": textures, "elements": elements}
        self.report.count("energy_cube_side_models", 3 * len(CUBE_SIDES))
        return {"parent": d.get("parent", "block/block"), "textures": textures, "elements": d["frame"]}

    @staticmethod
    def is_shield(node) -> bool:
        return isinstance(node, dict) and node.get("type") == "minecraft:special" and node.get("model", {}).get("type") == "mekanismtools:shield"

    def shield_model(self, node) -> dict:
        """`RenderMekanismShieldItem`: vanilla's `ShieldModel` (a 12x22x1 plate at texture 0,0 and a
        2x6x6 handle at 26,0, 64x64) with the material's `entity/shield/<material>` texture. Here
        it is a model of two elements, in the item's space (the model's +y down and front -z
        turned by the item definition's `scale(1, -1, -1)`), with the texture copied under
        `item/shield/` so models can use it."""
        base = node["base"]
        bns, bpath = base.split(":", 1)
        tns, tpath = node["model"]["texture"].split(":", 1)
        src = self.assets.get(f"{tns}/textures/entity/shield/{tpath}.png")
        if src:
            dst = self.out / "assets" / tns / "textures/item/shield" / f"{tpath}.png"
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dst)
        elements = [shield_element((-6, -11, -2), (12, 22, 1), (0, 0)), shield_element((-1, -3, -1), (2, 6, 6), (26, 0))]
        name = bpath.split("/")[-1]
        self.extra_models[f"{bns}/models/item/shield/{name}.json"] = {
            "parent": base,
            "textures": {"shield": f"{tns}:item/shield/{tpath}", "particle": f"{tns}:item/shield/{tpath}"},
            "elements": elements,
        }
        self.report.count("item_models.shield_models")
        model = f"{bns}:item/shield/{name}"
        self.shield_patterns()
        # A banner's colour and patterns are drawn over it by `src/shield_look.rs`.
        return {
            "type": "minecraft:condition",
            "property": "minecraft:has_component",
            "component": "minecraft:base_color",
            "on_true": {"type": "minecraft:special", "base": model, "model": {"type": "mekanismtools:shield", "shield": model}},
            "on_false": {"type": "minecraft:model", "model": model},
        }

    def shield_patterns(self) -> None:
        """A model of the shield's plate for each vanilla banner pattern, tinted by its dye
        (`BannerRenderer.submitPatterns`)."""
        for pattern in SHIELD_PATTERNS:
            plate = shield_element((-6, -11, -2), (12, 22, 1), (0, 0))
            for face in plate["faces"].values():
                face["tintindex"] = 0
            texture = f"minecraft:entity/shield/{pattern}"
            self.extra_models[f"mekanismtools/models/item/shield/pattern/{pattern}.json"] = {
                "textures": {"shield": texture, "particle": texture},
                "elements": [plate],
            }
            # The same as an item model, for the layers of an enchanted shield (their glint).
            self.extra_models[f"mekanismtools/items/shield_pattern/{pattern}.json"] = {"model": {
                "type": "minecraft:model",
                "model": f"mekanismtools:item/shield/pattern/{pattern}",
                "tints": [{"type": "minecraft:custom_model_data", "index": 0, "default": -1}],
            }}

    def teleporter_portal_model(self) -> None:
        """The teleporter's portal (`RenderTeleporter`: a cuboid of `teleporter_portal` on every
        face, the frequency's colour at 75% alpha): a unit cube with that sprite, tinted, scaled to
        the portal's box and drawn translucent by `src/teleporter.rs`."""
        sprite = "mekanism:block/teleporter_portal"
        face = {"texture": "#portal", "tintindex": 0, "uv": [0, 0, 16, 16]}
        self.extra_models["mekanism/models/block/teleporter_portal.json"] = {
            "textures": {"portal": sprite, "particle": sprite},
            "elements": [{
                "from": [0, 0, 0],
                "to": [16, 16, 16],
                "shade": False,
                "faces": {f: dict(face) for f in ("up", "down", "north", "south", "west", "east")},
            }],
        }
        self.report.count("teleporter_portal_model")

    def bucket_fluid_mask(self) -> None:
        """NeoForge's `item/mask/bucket_fluid`: the pixels of vanilla's bucket that hold the
        fluid (rows 3 to 5 of `water_bucket`), opaque white on transparent, as a 16 × 16 RGBA
        PNG under the mod's own namespace (`BUCKET_MASK`)."""
        rows = {3: range(4, 12), 4: range(3, 13), 5: range(5, 11)}
        raw = b""
        for y in range(16):
            raw += b"\x00" + b"".join(b"\xff\xff\xff\xff" if x in rows.get(y, ()) else b"\x00\x00\x00\x00" for x in range(16))

        def chunk(kind, data):
            return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

        png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 16, 16, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
        ns, path = BUCKET_MASK.split(":")
        dst = self.out / "assets" / ns / "textures" / f"{path}.png"
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(png)

    def fluid_tank_fill_models(self) -> None:
        """The fluid tank item's contents (`RenderFluidTankItem`, `RenderFluidTank`'s box from
        0.135 to 0.865 across, rising from 0.12375 by 0.75225 at full): one model per fill
        level, water's still sprite tinted with the fluid's colour by `src/visuals.rs` (lava's
        own sprite for lava, `lava_<level>`)."""
        lo, hi, y0, height = 0.135 * 16, 0.865 * 16, 0.12375 * 16, 0.75225 * 16
        for prefix, sprite in (("", "minecraft:block/water_still"), ("lava_", "minecraft:block/lava_still")):
            for level in range(1, TANK_FILL_LEVELS + 1):
                top = round(y0 + height * level / TANK_FILL_LEVELS, 4)
                face = {"texture": "#fluid", "tintindex": 0}
                self.extra_models[f"mekanism/models/block/fluid_tank_fill/{prefix}{level}.json"] = {
                    "textures": {"fluid": sprite, "particle": sprite},
                    "elements": [{
                        "from": [lo, y0, lo],
                        "to": [hi, top, hi],
                        "shade": False,
                        "faces": {f: dict(face) for f in ("up", "down", "north", "south", "west", "east")},
                    }],
                }
                self.report.count("fluid_tank_fill_models")
        # The valve (`VALVE_MIN_XZ` to `VALVE_MAX_XZ`, from the surface to `VALVE_MAX_Y`): four sides
        # of the flowing sprite.
        lo, hi, top = 0.3225 * 16, 0.6775 * 16, 0.87625 * 16
        flows = {"water_still": "minecraft:block/water_flow", "lava_still": "minecraft:block/lava_flow",
                 "liquid": "mekanism:mek_liquid/liquid_flow", "steam": "mekanism:mek_liquid/steam_flow"}
        for name, sprite in flows.items():
            for level in range(VALVE_LEVELS):
                self.extra_models[f"mekanism/models/block/fluid_tank_valve/{name}_{level}.json"] = {
                    "textures": {"fluid": sprite, "particle": sprite},
                    "elements": [{
                        "from": [lo, round(y0 + 0.7525 * 16 * level / VALVE_LEVELS, 4), lo],
                        "to": [hi, top, hi],
                        "shade": False,
                        "faces": {f: {"texture": "#fluid", "tintindex": 0} for f in ("north", "south", "west", "east")},
                    }],
                }
                self.report.count("fluid_tank_valve_models")

    def collect_components(self, node):
        if isinstance(node, dict):
            if node.get("property") in ("minecraft:component", "minecraft:has_component") and isinstance(node.get("component"), str):
                self.add_component(node["component"])
            for k, v in node.items():
                if k == "components" and isinstance(v, dict):
                    for c in v:
                        self.add_component(c.lstrip("!"))
                self.collect_components(v)
        elif isinstance(node, list):
            for v in node:
                self.collect_components(v)

    def add_component(self, ident: str) -> None:
        if ident.split(":")[0] in OWN:
            self.component_types.add(ident)

    def keep_data(self, rel: str) -> bool:
        parts = rel.split("/")
        ns = parts[0]
        if rel.endswith(SKIP_SUFFIXES):
            return False
        if ns in ("minecraft", "c"):
            return len(parts) > 2 and parts[1] == "tags" and parts[2] in TAG_REGISTRIES
        if ns not in OWN:
            return False
        if len(parts) < 3 or parts[1] not in DATA_DIRS:
            return False
        if parts[1] == "tags" and parts[2] not in TAG_REGISTRIES:
            return False
        if parts[1] == "neoforge" and parts[2] != "biome_modifier":
            return False
        return True

    def write_data(self) -> None:
        self.tag_files: dict[tuple[str, str], dict] = {}
        for rel, src in sorted(self.data.items()):
            if not self.keep_data(rel):
                self.report.count("data.skipped")
                parts = rel.split("/")
                if len(parts) > 2 and parts[0] in OWN and parts[1] == "dispense_behavior":
                    # 26.4's data-driven dispenser behaviours: Mekanism's own types (fluid tank,
                    # balloons, MekaSuit, modules, obsidian TNT) are Java code the game can't read.
                    self.report.note("dispenser behaviours of Mekanism's own types (left out)", rel)
                continue
            parts = rel.split("/")
            dst = self.out / "data" / rel
            if not rel.endswith(".json"):
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dst)
                continue
            if parts[1] == "tags":
                self.collect_tag(rel)
                continue
            d = load(src)
            if parts[1] == "recipe":
                d = self.fix_recipe(d, rel)
            elif parts[1] == "advancement":
                d = self.fix_advancement(d, rel)
            elif parts[1] == "loot_table":
                d = self.fix_loot_table(d, rel)
            elif parts[1] == "worldgen":
                d = self.fix_worldgen(d, rel)
            elif parts[1] == "neoforge":
                d = self.fix_biome_modifier(d, rel)
            if d is None:
                continue
            self.collect_components(d)
            if parts[1] == "recipe":
                # Horizon's ingredients don't read NeoForge's `neoforge:or` (coal or coal dust
                # into carbon): one recipe per alternative instead, `<name>_or<i>` after the first.
                for i, variant in enumerate(split_or(d)):
                    dump(dst if i == 0 else dst.with_name(f"{dst.stem}_or{i}.json"), variant)
                    if i:
                        self.report.count("recipes.split_neoforge_or")
            else:
                dump(dst, d)
            self.report.count(f"data.{parts[1]}")
        self.write_extra_tags()
        self.write_tags()

    def fix_recipe(self, d, rel):
        kind = d.get("type", "")
        conds = d.get("neoforge:conditions", [])
        for c in conds:
            if c.get("type") == "neoforge:mod_loaded" and c.get("modid") not in OWN:
                self.report.count("recipes.dropped_other_mod")
                return None
        if kind in OWN_CRAFTING_SHAPED:
            # Shaped recipes whose result keeps the ingredients' data (mek_data) or durability
            # (paxel): the mod's own crafting kinds read them (src/component_recipes.rs).
            self.report.count(f"recipes.own_kind.{kind}")
            self.add_component_recipe_refs(d)
            return d
        if kind in OWN_CRAFTING_SPECIAL:
            # Mekanism's special recipes (bin insert and extract, clear configuration): fixed
            # rules the mod's own crafting kinds apply (src/component_recipes.rs).
            self.report.count(f"recipes.own_kind.{kind}")
            return d
        if kind.split(":")[0] in OWN:
            self.recipe_types.add(kind)
        result = d.get("result")
        own = isinstance(result, dict) and any(c.lstrip("!").split(":")[0] in OWN for c in result.get("components", {}))
        if kind == "minecraft:crafting_shaped" and own:
            # The game checks a vanilla recipe's result components when the world's recipes load,
            # before it knows the component types native mods register: such a recipe fails and
            # the world won't load. src/component_recipes.rs reads these as its own kind.
            self.report.count("recipes.rewritten.shaped_with_components")
            self.add_component_recipe_refs(d)
            return dict(d, type="mekanism:shaped_with_components")
        if own:
            raise SystemExit(f"{rel}: a {kind} recipe whose result carries a Mekanism component fails to load in Horizon")
        return d

    def add_component_recipe_refs(self, d):
        """Items and #tags a shaped recipe of the mod's own kinds names, resolved when tags bind."""
        for v in d.get("key", {}).values():
            for i in v if isinstance(v, list) else [v]:
                if isinstance(i, str):
                    self.component_recipe_refs.add(i)
                elif isinstance(i, dict) and "item" in i:
                    self.component_recipe_refs.add(i["item"])
                elif isinstance(i, dict) and "tag" in i:
                    self.component_recipe_refs.add("#" + i["tag"])
        self.component_recipe_refs.add(d["result"]["id"])

    def fix_advancement(self, d, rel):
        # Horizon (c666da0) refuses the whole world's data when an advancement names a trigger
        # type vanilla doesn't have, though a mod fires its own with `trigger_criterion`. So a
        # criterion of Mekanism's own trigger becomes `minecraft:impossible`, and
        # src/advancements.rs grants it (`award_advancement`) when its trigger and conditions pass.
        criteria = d.get("criteria", {})
        if not any(not str(c.get("trigger", "")).startswith("minecraft:") for c in criteria.values()):
            return d
        self.report.count("advancement.mekanism_trigger")
        ns, path = rel.split("/", 1)
        adv = f"{ns}:{path.removeprefix('advancement/').removesuffix('.json')}"
        d = dict(d, criteria=dict(criteria))
        for name, c in criteria.items():
            trigger = str(c.get("trigger", ""))
            if trigger.startswith("minecraft:"):
                continue
            if trigger.split(":")[0] not in OWN:
                raise SystemExit(f"{rel}: criterion {name} names another mod's trigger {trigger}")
            self.mod_criteria.append((adv, name, trigger, json.dumps(c.get("conditions", {}), sort_keys=True, separators=(",", ":"))))
            d["criteria"][name] = {"trigger": "minecraft:impossible"}
        return d

    # Loot functions of Mekanism's that the port does another way (`keep.rs` puts a personal
    # chest's or barrel's contents on its drop). Horizon refuses a loot table naming a function
    # type it doesn't know, and the world with it.
    DROPPED_LOOT_FUNCTIONS = {"mekanism:personal_storage_contents"}
    # Added where a table puts what the block entity holds on the drop (`keep::rolled`): a bonus
    # of nothing, whose enchantment read tells the mod which block is rolled, then the mod's own
    # function. `/loot ... mine` tells a mod the place no other way.
    KEPT_LOOT = [
        {
            "type": "minecraft:apply_bonus",
            "enchantment": "minecraft:silk_touch",
            "formula": "minecraft:binomial_with_bonus_count",
            "parameters": {"extra": 0, "probability": 0.0},
        },
        {"type": "mekanism:kept"},
    ]

    def fix_loot_table(self, d, rel):
        def keeps(f):
            kind = f.get("function", f.get("type"))
            return kind in self.DROPPED_LOOT_FUNCTIONS or (kind == "minecraft:copy_components" and f.get("source") == "block_entity")

        def walk(node):
            if isinstance(node, dict):
                out = {}
                for k, v in node.items():
                    if k == "modifier" and node.get("type") == "minecraft:item" and any(keeps(f) for f in (v if isinstance(v, list) else [v])):
                        self.report.count("loot.kept_contents")
                        out[k] = [walk(f) for f in (v if isinstance(v, list) else [v]) if f.get("type") not in self.DROPPED_LOOT_FUNCTIONS] + self.KEPT_LOOT
                    elif k in ("functions", "modifier") and isinstance(v, list):
                        kept = []
                        for f in v:
                            kind = f.get("function", f.get("type")) if isinstance(f, dict) else None
                            if kind in self.DROPPED_LOOT_FUNCTIONS:
                                self.report.count(f"loot.dropped_function.{kind}")
                                continue
                            if isinstance(kind, str) and kind.split(":")[0] in OWN:
                                raise SystemExit(f"{rel}: loot function {kind} isn't ported (Horizon refuses unknown loot function types)")
                            kept.append(walk(f))
                        out[k] = kept
                    else:
                        out[k] = walk(v)
                return out
            if isinstance(node, list):
                return [walk(v) for v in node]
            return node

        return walk(d)

    @staticmethod
    def anchor(a):
        kind, value = a
        return {kind: value}

    def fix_worldgen(self, d, rel):
        name = rel.rsplit("/", 1)[1][:-5]
        if name.endswith("_retrogen"):
            if "placed_feature" not in rel:
                # Retrogen's configured features equal the normal ones: the placed one points there.
                self.report.count("worldgen.retrogen_features_shared")
                return None
            # `src/retrogen.rs` places these: the normal feature's placement without the biome
            # filter, which a direct placement can't run (it checks the biome itself).
            placed = self.fix_worldgen(dict(d, feature=d["feature"].removesuffix("_retrogen")), rel.replace("_retrogen", ""))
            placed["placement"] = [p for p in placed["placement"] if p.get("type") != "minecraft:biome"]
            self.report.count("worldgen.retrogen_placed")
            return placed
        kind = d.get("type") or ("placed" if "feature" in d and "placement" in d else None)
        if d.get("type") == "mekanism:ore":
            # `src/ore_feature.rs`: the sizes are options (`WorldConfig`), read by the vein's name.
            return {"type": "mekanism:ore", "vein": name, "targets": d["targets"]}
        if d.get("type") == "mekanism:disk":
            return {"type": "mekanism:disk", "vein": name, "state_provider": d["state_provider"], "target": d["target"]}
        if kind == "placed":
            placement = []
            ore = None
            # `src/vein_placement.rs`: the modifiers that read `WorldConfig`, by the vein's name.
            vein = name.removeprefix("ice_cave_")
            for p in d["placement"]:
                t = p.get("type")
                if t == "mekanism:disableable":
                    ore = p.get("ore_type")
                    placement.append({"type": "mekanism:disableable", "vein": vein})
                    continue
                if t == "minecraft:count" and isinstance(p.get("count"), dict) and p["count"].get("type") == "mekanism:configurable_constant" and "ore_type" in p["count"]:
                    placement.append({"type": "mekanism:configurable_count", "vein": vein})
                    continue
                if t == "minecraft:count" and isinstance(p.get("count"), dict) and p["count"].get("type", "").startswith("mekanism:"):
                    placement.append({"type": "mekanism:configurable_count", "vein": vein})
                    continue
                if t == "minecraft:height_range" and p["height"].get("type") == "mekanism:configurable":
                    placement.append({"type": "mekanism:configurable_height", "vein": vein})
                    continue
                if str(t).startswith("mekanism:"):
                    self.report.note("worldgen placements with Mekanism types (dropped)", f"{rel} ({t})")
                    continue
                placement.append(p)
            return {"feature": d["feature"], "placement": placement}
        return d

    def fix_biome_modifier(self, d, rel):
        if d.get("type") not in SUPPORTED_BIOME_MODIFIERS:
            # Mekanism Additions' `baby_mob_spawn`s are written out by tools/gen_baby_mobs.py.
            self.report.note("biome modifiers of types Horizon doesn't read (left out)", f"{rel} ({d.get('type')})")
            return None
        feats = d.get("features")
        if isinstance(feats, list):
            d["features"] = [f for f in feats if not f.endswith("_retrogen")]
        return d

    # ------------------------------------------------------------------ tags
    @staticmethod
    def tag_key(rel: str) -> tuple[str, str]:
        """`<ns>/tags/<registry>/<path>.json` -> (registry, `ns:path`); worldgen registries are two folders deep."""
        parts = rel[: -len(".json")].split("/")
        n = 2 if parts[2] == "worldgen" else 1
        return "/".join(parts[2:2 + n]), f"{parts[0]}:{'/'.join(parts[2 + n:])}"

    @staticmethod
    def entry_id(v) -> str:
        return v["id"] if isinstance(v, dict) else v

    @staticmethod
    def entry_optional(v) -> bool:
        return isinstance(v, dict) and v.get("required", True) is False

    def add_tag_values(self, key: tuple[str, str], values: list, replace: bool = False) -> None:
        tag = self.tag_files.setdefault(key, {"values": []})
        if replace:
            tag["replace"] = True
        seen = {self.entry_id(v) for v in tag["values"]}
        for v in values:
            if self.entry_id(v) not in seen:
                seen.add(self.entry_id(v))
                tag["values"].append(v)

    def collect_tag(self, rel: str) -> None:
        """Every module's copy of a tag file, merged as NeoForge merges the modules' packs; entries
        naming other mods (optional in Mekanism) are dropped."""
        for layer in self.data_layers.get(rel, [self.data[rel]]):
            d = load(layer)
            values = [v for v in d.get("values", []) if self.entry_id(v).lstrip("#").split(":")[0] in OWN | {"minecraft", "c"}]
            self.add_tag_values(self.tag_key(rel), values, bool(d.get("replace")))
        self.report.count("data.tags")

    def known_ids(self) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
        """(ids every tag loader knows, ids the mod ships as data that tags may name only
        optionally), per registry: vanilla's (tools/vanilla_ids.json) and the port's own."""
        hard = {reg: {f"minecraft:{i}" for i in ids} for reg, ids in self.vanilla["registries"].items()}
        soft: dict[str, set[str]] = {}
        for full, decl in self.blocks.items():
            hard["block"].add(full)
            if decl.get("item", True):
                hard["item"].add(full)
        hard["item"] |= set(self.items)
        for full in self.fluids:
            ns, name = full.split(":")
            hard["fluid"] |= {full, f"{ns}:flowing_{name}"}
            hard["block"].add(full)
            hard["item"].add(f"{full}_bucket")
        for rel in self.data:
            parts = rel[: -len(".json")].split("/")
            if parts[0] not in OWN or not rel.endswith(".json") or len(parts) < 3:
                continue
            if parts[1] == "worldgen" and len(parts) > 3 and (not parts[-1].endswith("_retrogen") or parts[2] == "placed_feature"):
                hard.setdefault(f"worldgen/{parts[2]}", set()).add(f"{parts[0]}:{'/'.join(parts[3:])}")
            elif parts[1] == "trim_material":
                hard.setdefault("trim_material", set()).add(f"{parts[0]}:{'/'.join(parts[2:])}")
            elif parts[1] in SOFT_REGISTRIES:
                soft.setdefault(parts[1], set()).add(f"{parts[0]}:{'/'.join(parts[2:])}")
        return hard, soft

    def write_tags(self) -> None:
        """Fixes the merged tags so each one loads in Horizon (a tag with one required entry
        missing is dropped whole, vanilla's included), then writes them."""
        tags = self.tag_files
        hard, soft = self.known_ids()
        referenced = {(reg, self.entry_id(v)[1:]) for (reg, _), t in tags.items() for v in t["values"] if self.entry_id(v).startswith("#")}
        # The c tags NeoForge ships, under Mekanism's additions to them.
        for key, values in NEOFORGE_C_TAGS.items():
            if key in tags or key in referenced:
                tag = tags.setdefault(key, {"values": []})
                tag["values"] = values + [v for v in tag["values"] if self.entry_id(v) not in values]
        defined = set(tags) | {(reg, f"minecraft:{t}") for reg, ts in self.vanilla["tags"].items() for t in ts}
        dropped = "tag entries naming what the port doesn't register (left out)"
        for (reg, tid), tag in sorted(tags.items()):
            values = []
            for v in tag["values"]:
                ident = self.entry_id(v)
                if ident.startswith("#"):
                    if (reg, ident[1:]) not in defined:
                        self.report.note(dropped, f"{reg} #{tid}: {ident}")
                        continue
                elif ident not in hard.get(reg, set()):
                    if ident in soft.get(reg, set()):
                        # Shipped as data; Horizon's synced registries may not have it yet.
                        v = {"id": ident, "required": False}
                        self.report.note("tag entries made optional (mod data Horizon may not bind yet)", f"{reg} #{tid}: {ident}")
                    else:
                        self.report.note(dropped, f"{reg} #{tid}: {ident}")
                        continue
                values.append(v)
            tag["values"] = values

        # Some of Horizon's tag loaders read only `minecraft` tags (no `c`, no mod namespaces):
        # there a `minecraft` tag naming `#mekanism:...` would be dropped whole. Such tags carry
        # what their sub-tags hold inline, and name the sub-tag optionally for the other loaders.
        def expand(reg: str, tid: str, seen: set) -> list:
            out = []
            for v in tags[(reg, tid)]["values"]:
                ident = self.entry_id(v)
                if ident.startswith("#") and not ident.startswith("#minecraft:"):
                    if ident not in seen:
                        seen.add(ident)
                        out += expand(reg, ident[1:], seen)
                else:
                    out.append(v)
            return out

        for (reg, tid), tag in sorted(tags.items()):
            if not tid.startswith("minecraft:"):
                continue
            values = []
            for v in tag["values"]:
                ident = self.entry_id(v)
                if ident.startswith("#") and not ident.startswith("#minecraft:"):
                    values += expand(reg, ident[1:], {ident})
                    values.append({"id": ident, "required": False})
                    self.report.count("tags.sub_tags_inlined")
                else:
                    values.append(v)
            unique, seen = [], set()
            for v in values:
                if self.entry_id(v) not in seen:
                    seen.add(self.entry_id(v))
                    unique.append(v)
            tag["values"] = unique

        for (reg, tid), tag in sorted(tags.items()):
            ns, path = tid.split(":", 1)
            out = {"values": tag["values"]}
            if tag.get("replace"):
                out["replace"] = True
            dump(self.out / "data" / ns / "tags" / reg / f"{path}.json", out)

    def write_extra_tags(self) -> None:
        """Tags the generated declarations need: what each transmitter kind connects to."""
        machines = sorted(b for b, c in self.block_class.items() if c in ("machine", "generator", "energy_cube", "multiblock"))
        kinds = sorted({c.split(":")[1] for c in self.block_class.values() if c.startswith("transmitter:")})
        for kind in kinds:
            members = sorted(b for b, c in self.block_class.items() if c == f"transmitter:{kind}")
            # Transporters also join vanilla's item holders, as Mekanism joins anything with an
            # item handler.
            extra = VANILLA_ITEM_HOLDERS if kind == "logistical_transporter" else []
            self.add_tag_values(("block", f"mekanism:transmitter_connects/{kind}"), members + machines + extra)
        # What may stand in a cuboid multiblock's walls besides its frame (`src/cuboid.rs`,
        # Horizon's `CuboidPattern` faces): the casing, valves or ports, and glass.
        for kind, members in CUBOID_WALLS.items():
            self.add_tag_values(("block", f"mekanism:cuboid_walls/{kind}"), members)

    def write_declarations(self) -> None:
        for full, decl in sorted(self.blocks.items()):
            ns, name = full.split(":")
            dump(self.out / "data" / ns / "horizon" / "block" / f"{name}.json", decl)
        for full, decl in sorted(self.items.items()):
            ns, name = full.split(":")
            dump(self.out / "data" / ns / "horizon" / "item" / f"{name}.json", decl)
        for full, decl in sorted(self.fluids.items()):
            ns, name = full.split(":")
            dump(self.out / "data" / ns / "horizon" / "fluid" / f"{name}.json", decl)
        # One creative tab per module, items in the order of Mekanism's language file.
        titles = {"mekanism": "Mekanism", "mekanismgenerators": "Mekanism: Generators", "mekanismadditions": "Mekanism: Additions", "mekanismtools": "Mekanism: Tools"}
        icons = {"mekanism": "mekanism:atomic_disassembler", "mekanismgenerators": "mekanismgenerators:heat_generator", "mekanismadditions": "mekanismadditions:black_plastic", "mekanismtools": "mekanismtools:refined_obsidian_pickaxe"}
        for ns, _ in MODULES:
            entries = [b for b, d in sorted(self.blocks.items()) if b.startswith(ns + ":") and d.get("item", True)]
            # The upgrade and the module are listed once per type by the native code
            # (`src/creative.rs`), as Mekanism lists no plain one.
            entries += [i for i in sorted(self.items) if i.startswith(ns + ":") and i not in ("mekanism:upgrade", "mekanism:module")]
            entries += [f"{f}_bucket" for f in sorted(self.fluids) if f.startswith(ns + ":")]
            dump(self.out / "data" / ns / "horizon" / "creative_tab" / f"{ns}.json", {"title": titles[ns], "icon": icons[ns], "items": entries})

    # ------------------------------------------------------------------ transmitters
    def write_transmitters(self) -> None:
        """Transmitter models from Mekanism's own OBJ (`TransmitterBlockStateModel`): one model per
        OBJ group (`<side><STATUS>`, every other group hidden), plus its glass on transporters.
        The blockstate draws the core's cap (`NONE`) on each side that isn't joined; the block
        entity renderer (`src/transmitter_model.rs`) draws the joined sides' arms (`NORMAL`,
        `PUSH`, `PULL`, or the cap for a side set to none), which Java picks from the block
        entity. The contents model (`TransmitterContentsManager`, the cable's energy) is split
        the same way under `transmitter_gen/contents/`, with the energy texture."""
        contents = load(self.assets["mekanism/models/transmitter_contents.json"])
        groups = [f"{d}{s.upper()}" for d in TRANSMITTER_SIDES for s in TRANSMITTER_STATUSES]
        for d in TRANSMITTER_SIDES:
            for s in TRANSMITTER_STATUSES:
                shown = f"{d}{s.upper()}"
                dump(self.out / "assets/mekanism/models/block/transmitter_gen/contents" / f"{d}_{s}.json", {
                    "parent": "mekanism:transmitter_contents",
                    "textures": {"contents": "mekanism:block/transmitter_energy", "particle": "mekanism:block/transmitter_energy"},
                    "visibility": {g: g == shown for g in groups},
                })
                # A conductor's heat (`RenderThermodynamicConductor`: `mek_liquid/heat`).
                for sprite in CONTENTS_SPRITES:
                    texture = sprite if ":" in sprite else f"minecraft:{sprite}"
                    folder = sprite.removeprefix("mekanism:").replace("/", "_")
                    dump(self.out / "assets/mekanism/models/block/transmitter_gen/contents_look" / folder / f"{d}_{s}.json", {
                        "parent": "mekanism:transmitter_contents",
                        "textures": {"contents": texture, "particle": texture},
                        "visibility": {g: g == shown for g in groups},
                    })
                dump(self.out / "assets/mekanism/models/block/transmitter_gen/contents_heat" / f"{d}_{s}.json", {
                    "parent": "mekanism:transmitter_contents",
                    "textures": {"contents": "mekanism:mek_liquid/heat", "particle": "mekanism:mek_liquid/heat"},
                    "visibility": {g: g == shown for g in groups},
                })
        assert contents.get("loader") == "neoforge:obj", "transmitter_contents is no longer an OBJ model"
        for full, cls in sorted(self.block_class.items()):
            if not cls.startswith("transmitter:"):
                continue
            ns, name = full.split(":")
            variant = load(self.assets[f"{ns}/blockstates/{name}.json"])["variants"][""]
            groups = [f"{d}{s.upper()}" for d in TRANSMITTER_SIDES for s in TRANSMITTER_STATUSES]
            gen = self.out / "assets" / ns / "models" / "block" / "transmitter_gen" / name
            sources = [("", variant["model"])] + ([("glass_", variant["glass"])] if variant.get("glass") else [])
            for prefix, model in sources:
                for d in TRANSMITTER_SIDES:
                    for s in TRANSMITTER_STATUSES:
                        shown = f"{d}{s.upper()}"
                        dump(gen / f"{prefix}{d}_{s}.json", {"parent": model, "visibility": {g: g == shown for g in groups}})
            # The contiguous cap (`NoneSegmentRemap`): the side's cap with its directional
            # textures swapped for the side's, drawn (turned for `NONE_CONTIGUOUS_ROTATED`) by the
            # block entity renderer.
            contiguous = variant.get("hideContiguousJoin", True)
            if contiguous:
                remap = {f"center_{x}": "#side" for x in TRANSMITTER_SIDES} | {f"center_glass_{x}": "#side_glass" for x in TRANSMITTER_SIDES}
                for prefix, model in sources:
                    for d in TRANSMITTER_SIDES:
                        dump(gen / f"{prefix}{d}_contig.json", {"parent": model, "textures": remap, "visibility": {g: g == f"{d}NONE" for g in groups}})
            # Nothing drawn, but the particle (`#center_down`) for breaking, when every side is joined.
            dump(gen / "particle.json", {"parent": variant["model"], "visibility": {g: False for g in groups}})
            parts = [{"apply": {"model": f"{ns}:block/transmitter_gen/{name}/particle"}}]
            for d in TRANSMITTER_SIDES:
                cap = {"model": f"{ns}:block/transmitter_gen/{name}/{d}_none"}
                if not contiguous:
                    parts.append({"when": {d: "false"}, "apply": cap})
                    continue
                (a1, a2), (c1, c2) = TRANSMITTER_PERPENDICULAR[d]
                cases = []
                for bits in range(16):
                    a, b, c, e = (bool(bits & 1), bool(bits & 2), bool(bits & 4), bool(bits & 8))
                    if (a and b and not c and not e) or (c and e and not a and not b):
                        continue  # contiguous: the block entity renderer draws it
                    cases.append({d: "false", a1: str(a).lower(), a2: str(b).lower(), c1: str(c).lower(), c2: str(e).lower()})
                parts.append({"when": {"OR": cases}, "apply": cap})
            dump(self.out / "assets" / ns / "blockstates" / f"{name}.json", {"multipart": parts})
            self.report.count("transmitter_models")

    # ------------------------------------------------------------------ generated code
    def stand_suit_models(self, gen: Path) -> None:
        """The MekaSuit cut into models of its own for armour stands (`src/stand_model.rs`): one for
        each set of OBJ objects that are always drawn together, as the parent model with the other
        objects hidden."""
        parts = ("head", "body", "left_arm", "right_arm", "left_leg", "right_leg", "left_wing", "right_wing")
        specs = ("jetpack", "modulator", "elytra", "solar_helmet")
        tool = ("finger1", "finger2", "finger3", "finger4", "lower_plate", "exo_brace3")
        names, replaced = {}, set()
        for ns, model in (("mekanism", "mekasuit"), ("mekanism", "mekasuit_modules"), ("mekanismgenerators", "mekasuit_modules")):
            obj = self.out / "assets" / ns / "models" / "entity" / f"{model}.obj"
            if obj.exists():
                names[ns, model] = [line.split()[1] for line in obj.read_text(encoding="utf-8").splitlines() if line.startswith("o ")]

        def spec_of(name: str) -> str | None:
            return min((name.find(f"{s}_"), s) for s in specs if f"{s}_" in name)[1] if any(f"{s}_" in name for s in specs) else None

        for (_, model), objects in names.items():
            if model == "mekasuit_modules":
                replaced.update(o.replace("override_", "", 1).replace(f"{spec_of(o)}_", "", 1) for o in objects if o.startswith("override_"))
        table = []
        for (ns, model), objects in names.items():
            groups: dict[str, list[str]] = {}
            for o in objects:
                on = next((p for p in parts if p in o), None)
                # The see-through tank is `mekasuit_glass_tank`; a stand never glides, so its wings stay folded.
                if on is None or "glass" in o or on.endswith("wing"):
                    continue
                if model == "mekasuit":
                    key = o[:o.index(on) + len(on)]
                    key += "_tool" if o[len(key) + 1:] in tool and "_arm" in key else "_replaced" if o in replaced else ""
                else:
                    spec = spec_of(o)
                    key = ("inactive_" if f"inactive_{spec}_" in o else "") + f"{spec}_{on}"
                groups.setdefault(key + ("_led" if "_led" in o else ""), []).append(o)
            for key, shown in sorted(groups.items()):
                dump(self.out / "assets" / ns / "models" / "entity" / "mekasuit_stand" / f"{key}.json", {
                    "parent": f"{ns}:entity/{model}",
                    "visibility": {o: False for o in objects if o not in shown},
                })
                table.append((f"{ns}:entity/mekasuit_stand/{key}", shown[0]))
        (gen / "mekasuit_stand.rs").write_text("\n".join([
            "// Generated by tools/convert.py from the MekaSuit's OBJ models: do not edit.",
            "",
            "/// The suit's models for armour stands, with one of the objects each shows.",
            f"pub const MODELS: [(&str, &str); {len(table)}] = [",
            *[f"    (\"{model}\", \"{shown}\")," for model, shown in table],
            "];",
            "",
        ]), encoding="utf-8")

    def write_generated(self) -> None:
        gen = self.out / "src" / "generated"
        gen.mkdir(parents=True, exist_ok=True)
        # Chemicals: Mekanism's datapack registry, read by the native code.
        chemicals = {}
        for rel, src in sorted(self.data.items()):
            m = re.match(r"(mekanism\w*)/mekanism/chemical/(.+)\.json$", rel)
            if m:
                chemicals[f"{m.group(1)}:{m.group(2)}"] = load(src)
        chem_tags = {}
        for rel, src in sorted(self.data.items()):
            m = re.match(r"(\w+)/tags/mekanism/chemical/(.+)\.json$", rel)
            if m:
                chem_tags[f"{m.group(1)}:{m.group(2)}"] = load(src).get("values", [])
        dump(gen / "chemicals.json", {"chemicals": chemicals, "tags": chem_tags})
        upgrades = {}
        for rel, src in sorted(self.data.items()):
            m = re.match(r"(mekanism\w*)/mekanism/upgrade/(.+)\.json$", rel)
            if m:
                upgrades[f"{m.group(1)}:{m.group(2)}"] = load(src)
        dump(gen / "upgrades.json", upgrades)
        # The MekaSuit modules' one see-through part (`modulator_body_glass_tank`) as a model of its
        # own, each side seen from both faces.
        def pane(at, to, front, back, uv):
            flipped = [uv[2], uv[1], uv[0], uv[3]]
            return {"from": at, "to": to, "faces": {front: {"texture": "#tank", "uv": uv}, back: {"texture": "#tank", "uv": flipped}}}
        tank = "mekanism:entity/armor/mekasuit_gravitational_modulator"
        dump(self.out / "assets/mekanism/models/entity/mekasuit_glass_tank.json", {
            "render_type": "minecraft:translucent",
            "textures": {"tank": tank, "particle": tank},
            "elements": [
                pane([3, 17.5, 5.5], [3, 22.5, 7.5], "east", "west", [15, 0, 16, 3]),
                pane([-3, 17.5, 7.5], [3, 22.5, 7.5], "south", "north", [13.5, 0, 16, 3]),
                pane([-3, 17.5, 5.5], [-3, 22.5, 7.5], "west", "east", [15, 0, 16, 3]),
            ],
        })
        # The MekaSuit's OBJ model, which `src/mekasuit_model.rs` draws itself (the native build
        # stages only the .rs files of src/, so it is written as a Rust string constant there).
        for ns, name, rust, const in (
            ("mekanism", "mekasuit", "mekasuit", "OBJ"),
            ("mekanism", "mekasuit_modules", "mekasuit_modules", "MODULES_OBJ"),
            ("mekanismgenerators", "mekasuit_modules", "mekasuit_solar", "SOLAR_OBJ"),
        ):
            stale = gen / f"{name}.obj"
            if stale.exists():
                stale.unlink()
            suit = self.out / "assets" / ns / "models" / "entity" / f"{name}.obj"
            if suit.exists():
                text = suit.read_text(encoding="utf-8")
                if '"####' in text:
                    raise SystemExit(f"{suit}: contains the raw string delimiter")
                (gen / f"{rust}_obj.rs").write_text(
                    f"// Generated by tools/convert.py from {name}.obj; do not edit.\n"
                    f"pub const {const}: &str = r####\"{text}\"####;\n",
                    encoding="utf-8",
                )
        self.stand_suit_models(gen)
        dump(gen / "blocks.json", {"classes": dict(sorted(self.block_class.items()))})
        horizontal = sorted(b for b, d in self.blocks.items() if len(d.get("state_properties", {}).get("facing", {}).get("values", [])) == 4)
        all_facing = sorted(b for b, d in self.blocks.items() if len(d.get("state_properties", {}).get("facing", {}).get("values", [])) == 6)
        active = sorted(b for b, d in self.blocks.items() if "active" in d.get("state_properties", {}))
        keeps = self.blocks_keeping_contents()
        kept_parts = self.kept_parts()
        rt = sorted(self.recipe_types)
        ct = sorted(self.component_types | set(self.stats.get("extra_components", [])))
        lines = [
            "// Generated by tools/convert.py from Mekanism's data: do not edit.",
            "",
            "/// Mekanism's machine recipe types, registered so their recipes load and the machines read them.",
            f"pub const RECIPE_TYPES: [&str; {len(rt)}] = [",
            *[f"    \"{t}\"," for t in rt],
            "];",
            "",
            "/// Item component types Mekanism's data uses, registered so items, recipes and models load.",
            f"pub const COMPONENT_TYPES: [&str; {len(ct)}] = [",
            *[f"    \"{t}\"," for t in ct],
            "];",
            "",
            "/// Criteria of Mekanism's own triggers: (advancement, criterion, trigger, conditions JSON). The files",
            "/// say `minecraft:impossible`; `src/advancements.rs` grants them when their trigger fires and passes.",
            f"pub const MOD_CRITERIA: [(&str, &str, &str, &str); {len(self.mod_criteria)}] = [",
            *[f'    ("{a}", "{n}", "{t}", r##"{c}"##),' for a, n, t, c in sorted(self.mod_criteria)],
            "];",
            "",
            "/// The Robit's skins: id, the advancement that unlocks it, the models of its textures in turn.",
            f"pub const ROBIT_SKINS: &[(&str, Option<&str>, &[&str])] = &[",
            *[f'    ("{skin}", {f'Some("{adv}")' if adv else "None"}, &[{", ".join(chr(34) + t.replace(":", ":robit/skin/") + chr(34) for t in textures)}]),' for skin, adv, _, textures in self.robit_skins()],
            "];",
            "",
            "/// Items and `#tags` the `mekanism:shaped_with_components` recipes name, resolved when tags bind.",
            f"pub const COMPONENT_RECIPE_REFS: [&str; {len(self.component_recipe_refs)}] = [",
            *[f"    \"{t}\"," for t in sorted(self.component_recipe_refs)],
            "];",
            "",
            "/// Blocks that face one of four ways, toward whoever placed them.",
            f"pub const HORIZONTAL_FACING: [&str; {len(horizontal)}] = [",
            *[f"    \"{t}\"," for t in horizontal],
            "];",
            "",
            "/// Blocks that face any of six ways.",
            f"pub const ALL_FACING: [&str; {len(all_facing)}] = [",
            *[f"    \"{t}\"," for t in all_facing],
            "];",
            "",
            "/// Blocks with an `active` state, declared `dynamic_light` (`src/light.rs` lights them).",
            f"pub const ACTIVE_BLOCKS: [&str; {len(active)}] = [",
            *[f"    \"{t}\"," for t in active],
            "];",
            "",
            "/// Blocks whose drop keeps what the block held (their loot tables copy `mekanism:energy`,",
            "/// `items`, `chemicals`, `fluids`, `heat` or `upgrades` from the block entity); bins aside.",
            f"pub const KEEPS_CONTENTS: [&str; {len(keeps)}] = [",
            *[f"    \"{t}\"," for t in keeps],
            "];",
            "",
            "/// What each block's drop carries over (its loot table's `copy_components`), as bits: 1",
            "/// energy, 2 items, 4 chemicals, 8 fluids, 16 security, 32 upgrades (the item tooltips).",
            f"pub const KEPT_PARTS: [(&str, u8); {len(kept_parts)}] = [",
            *[f"    (\"{t}\", {bits})," for t, bits in kept_parts],
            "];",
            "",
        ]
        # Every tag the dictionary can name, by registry: vanilla's and the ones this mod ships.
        vanilla_tags = load(Path(__file__).parent / "vanilla_ids.json")["tags"]
        for registry in ("block", "fluid", "entity_type", "item"):
            names = {f"minecraft:{t}" for t in vanilla_tags.get(registry, [])}
            for f in (self.out / "data").glob(f"*/tags/{registry}/**/*.json"):
                ns = f.relative_to(self.out / "data").parts[0]
                rel = f.relative_to(self.out / "data" / ns / "tags" / registry).with_suffix("").as_posix()
                names.add(f"{ns}:{rel}")
            names = sorted(names)
            lines += [
                f"/// The {registry} tags the dictionary checks (vanilla's and this mod's).",
                f"pub const {registry.upper()}_TAGS: [&str; {len(names)}] = [",
                *[f"    \"{t}\"," for t in names],
                "];",
                "",
            ]
        # The launcher packs only Rust sources from src/, so data the crate reads is embedded here.
        chem_json = (gen / "chemicals.json").read_text(encoding="utf-8")
        assert '"#####' not in chem_json
        lines += [
            "/// Mekanism's chemicals and chemical tags (the same as chemicals.json).",
            f'pub const CHEMICALS_JSON: &str = r#####"{chem_json}"#####;',
            "",
        ]
        # `gui::whole` draws a sprite by its real size.
        sizes = {}
        for f in (self.out / "assets").glob("*/textures/gui/sprites/**/*.png"):
            ns = f.relative_to(self.out / "assets").parts[0]
            name = f.relative_to(self.out / "assets" / ns / "textures/gui/sprites").with_suffix("").as_posix()
            head = f.read_bytes()[16:24]
            sizes[f"{ns}:{name}"] = (int.from_bytes(head[:4], "big"), int.from_bytes(head[4:], "big"))
        lines += [
            "/// The GUI sprites' width and height in pixels, by name.",
            f"pub const SPRITE_SIZES: [(&str, u16, u16); {len(sizes)}] = [",
            *[f'    ("{n}", {w}, {h}),' for n, (w, h) in sorted(sizes.items())],
            "];",
            "",
        ]
        (gen / "tables.rs").write_text("\n".join(lines), encoding="utf-8")

    def flame_model(self) -> None:
        """The flamethrower's flame (`FlameModel`, `render/flame.png`) as a model `src/flame.rs`
        draws copies of: two crossed planes along +x, the front of the box's texture on one side
        and its back on the other."""
        src = self.assets.get("mekanism/render/flame.png")
        if not src:
            return
        shutil.copyfile(src, self.out / "assets/mekanism/textures/block/flame.png")
        faces = {"north": {"uv": [8, 0, 16, 2.5], "texture": "#flame"}, "south": {"uv": [0, 0, 8, 2.5], "texture": "#flame"}}
        self.extra_models["mekanism/models/item/render_flame.json"] = {
            "textures": {"flame": "mekanism:block/flame", "particle": "mekanism:block/flame"},
            "elements": [{
                "from": [0, 6, 8], "to": [16, 10, 8], "shade": False, "faces": faces,
                "rotation": {"origin": [8, 8, 8], "axis": "x", "angle": angle},
            } for angle in (45, -45)],
        }

    def blocks_keeping_contents(self) -> list[str]:
        """Blocks whose loot table copies what the block entity holds onto the drop."""
        held = {f"mekanism:{c}" for c in ("energy", "items", "chemicals", "fluids", "heat", "upgrades")}
        out = []
        for rel, src in sorted(self.data.items()):
            m = re.match(r"(mekanism\w*)/loot_table/blocks/(\w+)\.json$", rel)
            if not m or f"{m.group(1)}:{m.group(2)}" not in self.blocks:
                continue
            copied = set()
            for pool in load(src).get("pools", []):
                for entry in pool.get("entries", []):
                    mods = entry.get("functions", [])
                    mods = mods + (entry["modifier"] if isinstance(entry.get("modifier"), list) else [entry["modifier"]] if "modifier" in entry else [])
                    for f in mods:
                        if f.get("type") == "minecraft:copy_components":
                            copied |= set(f.get("include", []))
            if copied & held and "mekanism:lock" not in copied:
                out.append(f"{m.group(1)}:{m.group(2)}")
        return out

    def kept_parts(self) -> list[tuple[str, int]]:
        """Each block's copied components as bits (`KEPT_PARTS`)."""
        bits = {"energy": 1, "items": 2, "chemicals": 4, "fluids": 8, "security": 16, "upgrades": 32}
        out = []
        for rel, src in sorted(self.data.items()):
            m = re.match(r"(mekanism\w*)/loot_table/blocks/(\w+)\.json$", rel)
            if not m or f"{m.group(1)}:{m.group(2)}" not in self.blocks:
                continue
            mask = 0
            for pool in load(src).get("pools", []):
                for entry in pool.get("entries", []):
                    mods = entry.get("functions", [])
                    mods = mods + (entry["modifier"] if isinstance(entry.get("modifier"), list) else [entry["modifier"]] if "modifier" in entry else [])
                    for f in mods:
                        if f.get("type") == "minecraft:copy_components":
                            for c in f.get("include", []):
                                mask |= bits.get(c.removeprefix("mekanism:"), 0) if c.startswith("mekanism:") else 0
            if mask:
                out.append((f"{m.group(1)}:{m.group(2)}", mask))
        return out

    def write_overrides(self) -> None:
        """Hand-written files in tools/overrides/{assets,data} go over the converted ones."""
        base = self.out / "tools" / "overrides"
        for kind in ("assets", "data"):
            root = base / kind
            if not root.is_dir():
                continue
            for path in sorted(root.rglob("*")):
                if path.is_file():
                    dst = self.out / kind / path.relative_to(root)
                    dst.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(path, dst)
                    self.report.count("overrides")

    def write_report(self) -> None:
        r = self.report
        lines = ["# Converter report", "", "Generated by `tools/convert.py`: what was converted, and what was left out or simplified.", "", "## Counts", "", "| What | Count |", "| --- | ---: |"]
        for k, v in sorted(r.counts.items()):
            lines.append(f"| {k} | {v} |")
        lines += ["", "## Simplified or left out", ""]
        for k, items in sorted(r.notes.items()):
            lines.append(f"### {k} ({len(items)})")
            lines.append("")
            for it in sorted(set(items))[:400]:
                lines.append(f"- `{it}`")
            lines.append("")
        (self.out / "docs").mkdir(exist_ok=True)
        (self.out / "docs" / "CONVERTER_REPORT.md").write_text("\n".join(lines), encoding="utf-8")

    def run(self) -> None:
        self.collect()
        self.build_fluids()
        self.build_blocks()
        self.bounding_shapes()
        self.interaction_shapes()
        self.build_items()
        self.write()
        print("convert: " + ", ".join(f"{k}={v}" for k, v in sorted(self.report.counts.items()) if not k.startswith("assets.files")))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--mekanism", required=True, type=Path, help="a Mekanism checkout, branch 26.4")
    ap.add_argument("--out", default=Path(__file__).resolve().parent.parent, type=Path)
    args = ap.parse_args()
    if not (args.mekanism / "src" / "datagen" / "generated").is_dir():
        die(f"{args.mekanism} is not a Mekanism checkout (no src/datagen/generated)")
    Converter(args.mekanism, args.out).run()


if __name__ == "__main__":
    main()
