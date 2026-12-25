#!/usr/bin/env python3
"""Self-check of the converted content: every id a generated tag, model, blockstate or item
definition names must be one the mod or vanilla Minecraft 26.4.1 provides.

Usage:
  python3 tools/check_refs.py [--root .]                  check assets/ and data/ (CI runs this)
  python3 tools/check_refs.py --snapshot <vanilla dir>    rewrite tools/vanilla_ids.json from an
                                                          extracted 26.4.1 client jar (assets/, data/,
                                                          and textures.txt listing its png files)

Why it matters: Horizon drops a tag WHOLE when one required entry is missing (vanilla's
`minecraft:skeletons` included, which breaks vanilla behaviour), and it refuses an item definition
or blockstate naming something it can't load. The rules mirror Horizon at the pinned commit:

* tags: a required entry must exist (an element of its registry, or a tag that is defined and
  loads), and a `minecraft` tag may require only `minecraft` tags (some loaders read no
  other namespace's tags); an optional entry (`"required": false`) must still name something the mod ships, so
  no entry ever points at an id nothing declares;
* item definitions: only vanilla node types and `neoforge:fluid_container`, vanilla special
  model types, `minecraft:component`/`has_component` on vanilla component types, and leaf models
  that exist;
* blockstates: every variant and multipart part names a model that exists;
* models: parents and textures exist (a texture may be an atlas sprite, e.g. armour trims);
* biome modifiers: only the types Horizon reads;
* data components: every component id in data/ (`components` maps of recipes, loot tables,
  advancements...) is vanilla's or one the mod registers (`component_types` in src/lib.rs), and no
  vanilla-typed recipe or loot table carries a mod component: Horizon checks those when the world's
  data loads, before it knows the types native mods register, and a failed recipe stops the load.
* advancements and loot tables: only vanilla trigger types (Horizon refuses a mod's own, though a mod
  can fire one) and only vanilla loot function and condition types (the mod listens to neither loot
  hook); either refusal stops the world's load.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

OWN = {"mekanism", "mekanismgenerators", "mekanismadditions", "mekanismtools"}
# The client look modules that register item model properties, tint sources and special renderers.
_SRC = Path(__file__).resolve().parent.parent / "src"
VISUALS_SOURCE = "".join((_SRC / f).read_text(encoding="utf-8") for f in ("visuals.rs", "looks.rs", "shield_look.rs") if (_SRC / f).exists())
# The component types Horizon takes on a mod's item (`mod_content::patch_components`): those vanilla
# 26.4.1's items carry (its `items.json`), then the others it decodes (`item::DECODED_COMPONENTS`);
# one other and it loads none of the mod's content.
ITEM_COMPONENTS = {f"minecraft:{c}" for c in (
    "attack_animation attack_range attribute_modifiers banner_patterns bees block_state block_transformer "
    "blocks_attacks break_sound brewing_fuel bucket_entity_data bundle_contents charged_projectiles chicken/variant "
    "compostable consumable container cooking_fuel cushion/color damage damage_resistant damage_type "
    "death_protection debug_stick_state dispense_behavior dye enchantable enchantment_glint_override enchantments "
    "entity_data equippable fireworks food glider instrument interact_animation item_model item_name "
    "jukebox_playable kinetic_weapon lore map_decorations max_damage max_stack_size minimum_attack_charge "
    "mob_visibility ominous_bottle_amplifier piercing_weapon pot_decorations potion_contents potion_duration_scale "
    "provides_banner_patterns provides_pottery_pattern provides_trim_material rarity recipes repair_cost repairable "
    "sign_text_back sign_text_front stored_enchantments suspicious_stew_effects tool tooltip_display use_cooldown "
    "use_effects use_remainder villager_food weapon writable_book_content "
    "axolotl/variant base_color block_entity_data cat/collar cat/sound_variant cat/variant container_loot "
    "custom_model_data custom_name dyed_color fox/variant horse/variant intangible_projectile llama/variant "
    "lodestone_tracker map_id mooshroom/variant note_block_sound parrot/variant rabbit/variant salmon/size "
    "sheep/color shulker/color tooltip_style tropical_fish/base_color tropical_fish/pattern "
    "tropical_fish/pattern_color unbreakable waxed wolf/collar wolf/sound_variant wolf/variant "
).split()}
VANILLA_FLUIDS = ["empty", "water", "flowing_water", "lava", "flowing_lava"]
ITEM_MODEL_TYPES = {
    "minecraft:empty", "minecraft:model", "minecraft:composite", "minecraft:condition", "minecraft:select",
    "minecraft:range_dispatch", "minecraft:special", "minecraft:bundle/selected_item", "neoforge:fluid_container",
}
SPECIAL_TYPES = {
    "minecraft:bed", "minecraft:banner", "minecraft:bell", "minecraft:chest", "minecraft:conduit",
    "minecraft:copper_golem_statue", "minecraft:decorated_pot", "minecraft:end_cube", "minecraft:head",
    "minecraft:player_head", "minecraft:shield", "minecraft:shulker_box", "minecraft:standing_sign",
    "minecraft:hanging_sign", "minecraft:trident",
}
# Special model types the mod registers itself (`register_special_model_renderer` in
# `src/visuals.rs` and `src/looks.rs`); each must appear there.
NATIVE_SPECIAL_TYPES = {"mekanism:energy_cube", "mekanism:qio_drive_item", "mekanism:fluid_tank", "mekanismgenerators:wind_generator_model", "mekanismtools:shield"}
BIOME_MODIFIER_TYPES = {
    "neoforge:add_features", "neoforge:remove_features", "neoforge:add_spawns", "neoforge:remove_spawns",
    "neoforge:add_carvers", "neoforge:remove_carvers", "neoforge:add_spawn_costs", "neoforge:remove_spawn_costs",
    "neoforge:none", "horizon:modify_biome",
}
# Registries whose mod entries Horizon doesn't bind into its synced registries yet (no mod
# datapack registries): the mod ships the files, so tags may name them, but only optionally.
SOFT_REGISTRIES = {"damage_type"}


def load(path: Path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def qualify(ident: str) -> str:
    return ident if ":" in ident else f"minecraft:{ident}"


def files(base: Path, suffix: str = ".json"):
    if base.is_dir():
        for p in sorted(base.rglob(f"*{suffix}")):
            if p.is_file():
                yield p.relative_to(base).as_posix()[: -len(suffix)], p


def split_registry(rel: str) -> tuple[str, str]:
    """`worldgen/biome/foo/bar` -> (`worldgen/biome`, `foo/bar`); `block/x` -> (`block`, `x`)."""
    parts = rel.split("/")
    n = 2 if parts[0] == "worldgen" else 1
    return "/".join(parts[:n]), "/".join(parts[n:])


# ---------------------------------------------------------------------- snapshot
def snapshot(vanilla: Path, out: Path) -> None:
    regs: dict[str, set[str]] = {}
    tags: dict[str, set[str]] = {}
    data = vanilla / "data" / "minecraft"
    assets = vanilla / "assets" / "minecraft"
    regs["block"] = {n for n, _ in files(assets / "blockstates")}
    regs["item"] = {n for n, _ in files(assets / "items")}
    regs["fluid"] = set(VANILLA_FLUIDS)
    lang = load(assets / "lang" / "en_us.json")
    regs["entity_type"] = {k.split(".")[2] for k in lang if k.startswith("entity.minecraft.") and k.count(".") == 2}
    for d in sorted(data.iterdir()):
        if d.is_dir() and d.name not in ("tags", "worldgen", "advancement", "recipe", "loot_table", "datapacks", "structure"):
            regs[d.name] = {n for n, _ in files(d)}
    for d in sorted((data / "worldgen").iterdir()):
        regs[f"worldgen/{d.name}"] = {n for n, _ in files(d)}
    for rel, p in files(data / "tags"):
        reg, name = split_registry(rel)
        tags.setdefault(reg, set()).add(name)
        # Whatever vanilla's own tags name exists (game events, POI types and others with no files).
        for v in load(p).get("values", []):
            ident = v["id"] if isinstance(v, dict) else v
            if not ident.startswith("#") and qualify(ident).startswith("minecraft:"):
                regs.setdefault(reg, set()).add(qualify(ident).split(":", 1)[1])
    models = {n for n, _ in files(assets / "models")}
    textures = set()
    for line in (vanilla / "textures.txt").read_text(encoding="utf-8").split():
        if line.startswith("assets/minecraft/textures/") and line.endswith(".png"):
            textures.add(line[len("assets/minecraft/textures/"):-4])
    # Atlas sprites with no file of their own (armour trims: paletted permutations).
    for _, p in files(assets / "atlases"):
        for src in load(p).get("sources", []):
            if src.get("type") == "minecraft:paletted_permutations":
                sep = src.get("separator", "_")
                for tex in src["textures"]:
                    for key in src["permutations"]:
                        textures.add(f"{qualify(tex).split(':', 1)[1]}{sep}{key}")
    result = {
        "_comment": "Vanilla Minecraft 26.4.1 ids (minecraft namespace, no prefix) for tools/check_refs.py and tools/convert.py. Regenerate with tools/check_refs.py --snapshot.",
        "registries": {k: sorted(v) for k, v in sorted(regs.items())},
        "tags": {k: sorted(v) for k, v in sorted(tags.items())},
        "models": sorted(models),
        "textures": sorted(textures),
    }
    # The client jar lists no data component types: keep the ones taken from Horizon's pinned
    # registry table (horizon-protocol `adapter/pinned_ids.rs`, `data_component_type::NAMES`).
    if out.exists() and "components" in load(out):
        result["components"] = load(out)["components"]
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        json.dump(result, f, indent=0, sort_keys=True)
        f.write("\n")
    print(f"check_refs: wrote {out} ({sum(len(v) for v in regs.values())} registry ids, {len(models)} models, {len(textures)} textures)")


# ---------------------------------------------------------------------- ids
class Ids:
    """What the mod and vanilla provide, from the generated files and the vanilla snapshot."""

    def __init__(self, root: Path) -> None:
        self.root = root
        snap = load(root / "tools" / "vanilla_ids.json")
        self.hard: dict[str, set[str]] = {k: {f"minecraft:{v}" for v in vs} for k, vs in snap["registries"].items()}
        self.soft: dict[str, set[str]] = {}
        self.vanilla_tags: dict[str, set[str]] = {k: {f"minecraft:{v}" for v in vs} for k, vs in snap["tags"].items()}
        self.models = {f"minecraft:{m}" for m in snap["models"]}
        self.textures = {f"minecraft:{t}" for t in snap["textures"]}
        self.vanilla_components = {f"minecraft:{c}" for c in snap.get("components", [])}
        self.mod_components = registered_components(root)
        data, assets = root / "data", root / "assets"

        def add(reg: str, ident: str) -> None:
            self.hard.setdefault(reg, set()).add(ident)

        for ns_dir in sorted(p for p in data.iterdir() if p.is_dir()):
            ns = ns_dir.name
            horizon = ns_dir / "horizon"
            for name, p in files(horizon / "block"):
                add("block", f"{ns}:{name}")
                if load(p).get("item", True):
                    add("item", f"{ns}:{name}")
            for name, _ in files(horizon / "item"):
                add("item", f"{ns}:{name}")
            for name, p in files(horizon / "fluid"):
                decl = load(p)
                add("fluid", f"{ns}:{name}")
                if "world" in decl:
                    add("fluid", f"{ns}:flowing_{name}")
                    add("block", f"{ns}:{name}")
                    if decl["world"].get("bucket", True):
                        add("item", f"{ns}:{name}_bucket")
            for name, _ in files(horizon / "entity_type"):
                add("entity_type", f"{ns}:{name}")
            for name, _ in files(horizon / "mob_effect"):
                add("mob_effect", f"{ns}:{name}")
            for reg in SOFT_REGISTRIES:
                for name, _ in files(ns_dir / reg):
                    self.soft.setdefault(reg, set()).add(f"{ns}:{name}")
            if (ns_dir / "worldgen").is_dir():
                for rel, _ in files(ns_dir / "worldgen"):
                    reg, name = split_registry("worldgen/" + rel)
                    add(reg, f"{ns}:{name}")
            for name, _ in files(ns_dir / "trim_material"):
                add("trim_material", f"{ns}:{name}")
        for ns_dir in sorted(p for p in assets.iterdir() if p.is_dir()):
            ns = ns_dir.name
            self.models |= {f"{ns}:{n}" for n, _ in files(ns_dir / "models")}
            self.textures |= {f"{ns}:{n}" for n, _ in files(ns_dir / "textures", ".png")}
        # The sprites `src/game_textures.rs` makes while the game loads.
        for _, p in files(assets / "minecraft" / "atlases"):
            self.textures |= {s["sprite"] for s in load(p)["sources"] if s["type"] == "mekanism:game_texture"}

    def element(self, reg: str, ident: str, optional: bool) -> bool:
        if ident in self.hard.get(reg, ()):
            return True
        return optional and ident in self.soft.get(reg, ())


# ---------------------------------------------------------------------- checks
def check_tags(ids: Ids, errors: list[str]) -> None:
    data = ids.root / "data"
    ours: dict[tuple[str, str], list] = {}
    for ns_dir in sorted(p for p in data.iterdir() if p.is_dir()):
        for rel, p in files(ns_dir / "tags"):
            reg, name = split_registry(rel)
            ours[(reg, f"{ns_dir.name}:{name}")] = load(p).get("values", [])
    defined = {(reg, t) for reg, ts in ids.vanilla_tags.items() for t in ts} | set(ours)
    failed: set[tuple[str, str]] = set()
    problems: dict[tuple[str, str], list[str]] = {}
    changed = True
    while changed:
        changed = False
        for key, values in ours.items():
            if key in failed:
                continue
            reg, _ = key
            missing = []
            for v in values:
                ident = v["id"] if isinstance(v, dict) else v
                optional = isinstance(v, dict) and v.get("required", True) is False
                if ident.startswith("#"):
                    ref = (reg, qualify(ident[1:]))
                    ok = ref in defined and (optional or ref not in failed)
                    # Some Horizon loaders read only `minecraft` tags: there a vanilla tag
                    # requiring `#c:...` or `#mekanism:...` would be dropped whole.
                    if ok and not optional and key[1].startswith("minecraft:") and not ref[1].startswith("minecraft:"):
                        ok = False
                else:
                    ok = ids.element(reg, qualify(ident), optional)
                if not ok:
                    missing.append(ident + (" (optional)" if optional else ""))
            if missing:
                problems[key] = missing
                if any(not m.endswith("(optional)") for m in missing):
                    failed.add(key)
                    changed = True
    for (reg, tag), missing in sorted(problems.items()):
        errors.append(f"tag {reg} #{tag}: names ids nothing provides: {', '.join(missing)}")


def check_models(ids: Ids, errors: list[str]) -> None:
    assets = ids.root / "assets"

    def walk(node, where):
        if isinstance(node, dict):
            parent = node.get("parent")
            if isinstance(parent, str) and not parent.startswith("builtin/") and qualify(parent) not in ids.models:
                errors.append(f"model {where}: parent {parent} doesn't exist")
            tex = node.get("textures")
            if isinstance(tex, dict):
                for key, t in tex.items():
                    if isinstance(t, str) and not t.startswith("#") and qualify(t) not in ids.textures:
                        errors.append(f"model {where}: texture {key}={t} doesn't exist")
            for k, v in node.items():
                if k not in ("textures", "parent"):
                    walk(v, where)
        elif isinstance(node, list):
            for v in node:
                walk(v, where)

    for ns_dir in sorted(p for p in assets.iterdir() if p.is_dir()):
        for name, p in files(ns_dir / "models"):
            walk(load(p), f"{ns_dir.name}:{name}")


def check_item_definitions(ids: Ids, errors: list[str]) -> None:
    assets = ids.root / "assets"

    def node(n, where):
        if not isinstance(n, dict):
            errors.append(f"item definition {where}: a model node is not an object")
            return
        kind = qualify(str(n.get("type", "")))
        if kind not in ITEM_MODEL_TYPES:
            errors.append(f"item definition {where}: unknown item model type {kind}")
            return
        prop = n.get("property")
        if prop in ("minecraft:component", "minecraft:has_component", "component", "has_component"):
            comp = qualify(str(n.get("component", "")))
            if not comp.startswith("minecraft:"):
                errors.append(f"item definition {where}: unknown data component type {comp}")
        elif isinstance(prop, str) and prop.split(":")[0] in OWN and f'"{prop}"' not in VISUALS_SOURCE:
            errors.append(f"item definition {where}: property {prop} isn't registered in src/visuals.rs")
        if kind == "minecraft:model":
            if qualify(str(n.get("model", ""))) not in ids.models:
                errors.append(f"item definition {where}: model {n.get('model')} doesn't exist")
            for t in n.get("tints", []):
                tint = qualify(str(t.get("type", ""))) if isinstance(t, dict) else ""
                if tint.split(":")[0] in OWN and f'"{tint}"' not in VISUALS_SOURCE:
                    errors.append(f"item definition {where}: tint source {tint} isn't registered in src/looks.rs")
        elif kind == "minecraft:special":
            special = qualify(str(n.get("model", {}).get("type", "")))
            native = special in NATIVE_SPECIAL_TYPES and f'"{special}"' in VISUALS_SOURCE
            if special not in SPECIAL_TYPES and not native:
                errors.append(f"item definition {where}: unknown special model type {special}")
            if qualify(str(n.get("base", ""))) not in ids.models:
                errors.append(f"item definition {where}: base {n.get('base')} doesn't exist")
        elif kind == "minecraft:composite":
            for m in n.get("models", []):
                node(m, where)
        elif kind == "minecraft:condition":
            node(n.get("on_true"), where)
            node(n.get("on_false"), where)
        elif kind in ("minecraft:select", "minecraft:range_dispatch"):
            for c in n.get("cases", []) + n.get("entries", []):
                node(c.get("model"), where)
            if "fallback" in n:
                node(n["fallback"], where)

    for ns_dir in sorted(p for p in assets.iterdir() if p.is_dir()):
        for name, p in files(ns_dir / "items"):
            node(load(p).get("model"), f"{ns_dir.name}:{name}")


def check_blockstates(ids: Ids, errors: list[str]) -> None:
    assets = ids.root / "assets"

    def model(v, where):
        for var in v if isinstance(v, list) else [v]:
            m = var.get("model") if isinstance(var, dict) else None
            if not isinstance(m, str):
                errors.append(f"blockstate {where}: a variant has no model")
            elif qualify(m) not in ids.models:
                errors.append(f"blockstate {where}: model {m} doesn't exist")

    for ns_dir in sorted(p for p in assets.iterdir() if p.is_dir()):
        for name, p in files(ns_dir / "blockstates"):
            d = load(p)
            where = f"{ns_dir.name}:{name}"
            for v in d.get("variants", {}).values():
                model(v, where)
            for part in d.get("multipart", []):
                model(part.get("apply"), where)


def check_biome_modifiers(ids: Ids, errors: list[str]) -> None:
    data = ids.root / "data"
    for ns_dir in sorted(p for p in data.iterdir() if p.is_dir()):
        for name, p in files(ns_dir / "neoforge" / "biome_modifier"):
            kind = load(p).get("type")
            if kind not in BIOME_MODIFIER_TYPES:
                errors.append(f"biome modifier {ns_dir.name}:{name}: type {kind} isn't read")


def registered_components(root: Path) -> set[str]:
    """The component types the mod registers: `generated::COMPONENT_TYPES` and the constants
    `component_types` in src/lib.rs chains after it."""
    src = root / "src"
    out: set[str] = set()
    tables = (src / "generated" / "tables.rs").read_text(encoding="utf-8") if (src / "generated" / "tables.rs").exists() else ""
    m = re.search(r"pub const COMPONENT_TYPES: \[&str; \d+\] = \[(.*?)\];", tables, re.S)
    if m:
        out |= set(re.findall(r'"([^"]+)"', m.group(1)))
    lib = (src / "lib.rs").read_text(encoding="utf-8") if (src / "lib.rs").exists() else ""
    m = re.search(r"fn component_types\(.*?\.chain\(&\[(.*?)\]\)", lib, re.S)
    for module, const in re.findall(r"(\w+)::(\w+)", m.group(1) if m else ""):
        path = src / f"{module}.rs"
        text = path.read_text(encoding="utf-8") if path.exists() else ""
        found = re.search(rf'const {const}: &str = "([^"]+)"', text)
        if not found:
            raise SystemExit(f"check_refs: can't read {module}::{const} (src/lib.rs component_types)")
        out.add(found.group(1))
    return out


def check_data_components(ids: Ids, errors: list[str]) -> None:
    data = ids.root / "data"

    def walk(node, found: set[str]):
        if isinstance(node, dict):
            for k, v in node.items():
                if k == "components" and isinstance(v, dict):
                    found |= {qualify(c.lstrip("!")) for c in v}
                walk(v, found)
        elif isinstance(node, list):
            for v in node:
                walk(v, found)

    for ns_dir in sorted(p for p in data.iterdir() if p.is_dir()):
        for rel, p in files(ns_dir):
            if rel.startswith("horizon/"):
                own = load(p).get("components") if rel.startswith(("horizon/item/", "horizon/block/")) else None
                for c in sorted({qualify(c.lstrip("!")) for c in own or {}} - ITEM_COMPONENTS):
                    errors.append(f"data {ns_dir.name}/{rel}: {c} is no component type Horizon takes on an item, so it refuses all the mod's content")
                continue
            d = load(p)
            found: set[str] = set()
            walk(d, found)
            where = f"{ns_dir.name}/{rel}"
            for c in sorted(found):
                if c not in ids.vanilla_components and c not in ids.mod_components:
                    errors.append(f"data {where}: data component type {c} is neither vanilla's nor registered by the mod")
            vanilla_typed = rel.startswith("loot_table/") or (
                rel.startswith("recipe/") and isinstance(d, dict) and qualify(str(d.get("type", ""))).startswith("minecraft:")
            )
            own = sorted(c for c in found if c.split(":")[0] in OWN)
            if vanilla_typed and own:
                errors.append(f"data {where}: carries {', '.join(own)}, which Horizon checks in vanilla recipes and loot tables before it knows mod component types (the load fails)")


# Loot condition types Horizon reads besides vanilla's (registry_graph/fields.rs `loot_extension`).
LOOT_CONDITIONS_READ = {"neoforge:loot_table_id", "neoforge:can_item_perform_ability"}


def check_data_types(ids: Ids, errors: list[str]) -> None:
    data = ids.root / "data"

    def loot(node, where):
        if isinstance(node, dict):
            for k, v in node.items():
                if k in ("functions", "modifier") and isinstance(v, list):
                    for f in v:
                        kind = qualify(str(f.get("function", f.get("type", "")))) if isinstance(f, dict) else ""
                        # `mekanism:kept`: the mod's own (`keep::loot_function`).
                        if kind and not kind.startswith("minecraft:") and kind != "mekanism:kept":
                            errors.append(f"loot table {where}: loot function type {kind} isn't vanilla's")
                if k in ("conditions", "terms") and isinstance(v, list):
                    for c in v:
                        kind = qualify(str(c.get("condition", ""))) if isinstance(c, dict) else ""
                        if kind and not kind.startswith("minecraft:") and kind not in LOOT_CONDITIONS_READ:
                            errors.append(f"loot table {where}: loot condition type {kind} isn't vanilla's")
                loot(v, where)
        elif isinstance(node, list):
            for v in node:
                loot(v, where)

    for ns_dir in sorted(p for p in data.iterdir() if p.is_dir()):
        for name, p in files(ns_dir / "advancement"):
            for crit, c in load(p).get("criteria", {}).items():
                trigger = qualify(str(c.get("trigger", "")))
                if not trigger.startswith("minecraft:"):
                    errors.append(f"advancement {ns_dir.name}:{name}: criterion {crit} names trigger type {trigger}, which Horizon refuses")
        for name, p in files(ns_dir / "loot_table"):
            loot(load(p), f"{ns_dir.name}:{name}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--root", default=Path(__file__).resolve().parent.parent, type=Path)
    ap.add_argument("--snapshot", type=Path, help="an extracted vanilla 26.4.1 client jar")
    args = ap.parse_args()
    if args.snapshot:
        snapshot(args.snapshot, args.root / "tools" / "vanilla_ids.json")
        return
    ids = Ids(args.root)
    errors: list[str] = []
    for check in (check_tags, check_item_definitions, check_blockstates, check_models, check_biome_modifiers, check_data_components, check_data_types):
        check(ids, errors)
    for e in errors:
        print(e)
    if errors:
        print(f"check_refs: {len(errors)} problem(s)", file=sys.stderr)
        sys.exit(1)
    print("check_refs: every tag, model, blockstate, item definition and data component names ids that exist")


if __name__ == "__main__":
    main()
