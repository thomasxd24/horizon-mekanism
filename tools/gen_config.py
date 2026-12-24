#!/usr/bin/env python3
"""Writes src/generated/config.rs, the typed table of Mekanism's config options, from Mekanism's
own config classes: name, default, range and comment of each. Defaults are Mekanism's because they
are read from its code.

    python3 tools/gen_config.py --mekanism ../refs/mekanism

An option in SKIP is left out (with its reason): the port has nothing that would read it. Every
other one must be read by the code; `config::tests::every_option_is_read` checks it.
"""
import argparse
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
INT_MAX, LONG_MAX = 2**31 - 1, 2**63 - 1
MAX_VOLUME = 18**3
TIERS = ["BASIC", "ADVANCED", "ELITE", "ULTIMATE"]

# (module, Java class, file name)
FILES = [
    ("general", "GeneralConfig"), ("usage", "UsageConfig"), ("storage", "StorageConfig"), ("gear", "GearConfig"),
    ("tiers", "TierConfig"), ("world", "WorldConfig"), ("client", "ClientConfig"), ("startup", "MekanismStartupConfig"),
]

SKIP = {
    "general.logPackets": "a debug log of Mekanism's own packets; the port's packets are others",
    "client.hudAvoidSoundSubtitleOverlay": "the game's subtitle overlay isn't visible to a mod",
}

VALUES = {
    "Integer.MAX_VALUE": INT_MAX, "Long.MAX_VALUE": LONG_MAX, "Double.MIN_VALUE": 5e-324, "Double.MAX_VALUE": 1.7976931348623157e308,
    "Float.MAX_VALUE": 3.4028234663852886e38, "FluidInstance.BUCKET_VOLUME": 1000, "SharedConstants.TICKS_PER_SECOND": 20,
    "SharedConstants.TICKS_PER_MINUTE": 1200, "maxVolume": MAX_VOLUME, "FoodConstants.MAX_FOOD": 20,
    "EvaporationMultiblockData.MAX_HEIGHT": 18, "HeatAPI.DEFAULT_HEAT_CAPACITY": 1,
    "ModuleGravitationalModulatingUnit.BOOST_ENERGY_MULTIPLIER": 4, "Attributes.ATTACK_SPEED.value().getDefaultValue()": 4.0,
    "EnergyCubeTier.ULTIMATE.getBaseCapacity()": 75_000, "FluidTankTier.ULTIMATE.getBaseCapacity()": 256_000,
    "ChemicalTankTier.ULTIMATE.getBaseCapacity()": 8_192_000,
    "ArmorMaterials.NETHERITE.defense().get(ArmorType.HELMET)": 3, "ArmorMaterials.NETHERITE.defense().get(ArmorType.CHESTPLATE)": 8,
    "ArmorMaterials.NETHERITE.defense().get(ArmorType.LEGGINGS)": 6, "ArmorMaterials.NETHERITE.defense().get(ArmorType.BOOTS)": 3,
    "ArmorMaterials.NETHERITE.toughness()": 3.0, "ArmorMaterials.NETHERITE.knockbackResistance()": 0.1,
    "QIOItemViewerContainer.SLOTS_X_MIN": 8, "QIOItemViewerContainer.SLOTS_X_MAX": 16,
    "QIOItemViewerContainer.SLOTS_Y_MIN": 2, "QIOItemViewerContainer.SLOTS_Y_MAX": 48,
    "FREE_RUNNER_CATEGORY": "free_runner", "GearConfig.FREE_RUNNER_CATEGORY": "free_runner",
    "JETPACK_CATEGORY": "jetpack", "GearConfig.JETPACK_CATEGORY": "jetpack",
    "MEKASUIT_CATEGORY": "mekasuit", "GearConfig.MEKASUIT_CATEGORY": "mekasuit", "MEKASUIT_DAMAGE_CATEGORY": "damage_absorption",
    "ARMORED_SUBCATEGORY": "armored",
}


def value(expr):
    """A Java constant expression's value."""
    e = expr.strip()
    for name in sorted(VALUES, key=len, reverse=True):
        e = e.replace(name, repr(VALUES[name]))
    e = re.sub(r"(?<=[0-9a-fA-F])_(?=[0-9a-fA-F])", "", e)
    e = re.sub(r"\b(\d+(?:\.\d+)?)[LDFdf]\b", r"\1", e)
    if re.fullmatch(r"[\d\s+*/().\-e]*", e):
        # Java's integer division where both sides are integers.
        return eval(e if "." in e else e.replace("/", "//"))  # noqa: S307 (Mekanism's constants)
    return eval(e, {"true": True, "false": False})  # noqa: S307


def snake(name):
    return re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "_", name).upper().replace("MEKA_SUIT", "MEKASUIT").replace("MEKA_TOOL", "MEKATOOL")


def split_args(text):
    args, depth, at, quoted = [], 0, 0, False
    for i, c in enumerate(text):
        if c == '"':
            quoted = not quoted
        elif quoted:
            continue
        elif c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif c == "," and depth == 0:
            args.append(text[at:i].strip())
            at = i + 1
    return args + [text[at:].strip()]


def call_args(text, at):
    """The text between the parenthesis at `at` and its match."""
    depth, quoted = 0, False
    for i in range(at, len(text)):
        c = text[i]
        if c == '"':
            quoted = not quoted
        elif quoted:
            continue
        elif c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0:
                return text[at + 1:i]
    raise ValueError(text[at:at + 80])


def rust(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return f"{v:_}"
    return repr(float(v))


def text(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def translations(java):
    """Each translation's English comment."""
    out = {}
    for m in re.finditer(r"^    ([A-Z][A-Z0-9_]+)\(", java, re.M):
        args = split_args(call_args(java, m.end() - 1))
        strings = ["".join(re.findall(r'"((?:[^"\\]|\\.)*)"', a)).replace('\\"', '"') for a in args]
        if args[0].startswith("TranslationPreset."):
            preset = {"ENERGY_STORAGE": "Base energy capacity of: ", "ENERGY_USAGE": "Energy per operation of: "}[args[0].split(".")[1]]
            out[m[1]] = preset + strings[1] + "".join(strings[2:])
        elif len(strings) >= 3:
            out[m[1]] = strings[2]
    return out


class Table:
    def __init__(self, comments):
        self.comments = comments
        self.modules = {}
        self.skipped = set()

    def add(self, module, name, kind, path, args, comment):
        if f"{module}.{path.rsplit('.', 1)[-1]}" in SKIP or f"{module}.{name}" in SKIP or f"{module}.{path}" in SKIP:
            self.skipped.add(path)
            return
        self.modules.setdefault(module, []).append((name, kind, path, args, comment))

    def entry(self, module, kind, path, args, comment):
        file = module.capitalize()
        return f"{kind}::new(File::{file}, {text(path)}, {args}, {text(comment)})"


def parse(table, module, source):
    """The options a config class's constructor defines, in order."""
    start = re.search(r"\n    (?:private |public )?\w+Config\(\) \{", source).end()
    body = re.sub(r"//.*", "", source[start:source.index("configSpec = builder.build()", start)])
    sections = []
    pattern = re.compile(
        r"MekanismConfigTranslations\.(\w+)(?:\.applyToBuilder\(builder\))?((?:\s*\.(?:worldRestart|gameRestart)\(\))*)\s*\.push\("
        r"|builder\.pop\((\d*)\)"
        r"|(\w+) = Cached(\w+?)Value\.(wrap|definePositive|definedMin|define)\(")
    at = 0
    while m := pattern.search(body, at):
        at = m.end()
        if m[4] is None:
            if m[0].startswith("builder.pop"):
                del sections[len(sections) - int(m[3] or 1):]
            else:
                expr = call_args(body, m.end() - 1)
                sections.append("".join(str(VALUES.get(p.strip(), p.strip().strip('"'))) for p in expr.split("+")))
            continue
        field, java_type, how = m[4], m[5], m[6]
        inner = call_args(body, m.end() - 1)
        at = m.end() + len(inner)
        comment = table.comments[re.search(r"MekanismConfigTranslations\.(\w+)", inner)[1]]
        if how == "define":  # the oredictionificator's map of namespaces to prefixes
            name = re.search(r'"(\w+)", \(\) ->', inner)[1]
        elif how != "wrap":
            args = split_args(inner)[3:]
            name = args[0].strip('"')
            lo = "0" if how == "definePositive" else args[2]
            args = [args[1], lo, "Long.MAX_VALUE"]
        else:
            d = re.search(r"\.(define\w*)\(", inner)
            args = split_args(call_args(inner, d.end() - 1))
            name, args = args[0].strip('"'), args[1:]
        path = ".".join(sections + [name])
        if java_type == "Boolean":
            table.add(module, snake(field), "Bool", path, rust(value(args[0])), comment)
        elif java_type == "Enum":
            options = {"ListSortType": ["NAME", "SIZE", "MOD", "REGISTRY_NAME"], "SortDirection": ["ASCENDING", "DESCENDING"]}[args[0].split(".")[0]]
            table.add(module, snake(field), "Choice", path, f"{options.index(args[0].split('.')[1])}, &{options}".replace("'", '"'), comment)
        elif java_type in ("Config", "OredictionificatorConfig"):
            strings = re.findall(r'"([^"]*/)"', inner)
            path = path + (".c" if strings else "")
            table.add(module, snake(field), "List", path, "&[" + ", ".join(map(text, strings)) + "]", comment)
        else:
            if len(args) == 1:  # energyColor: any int
                args += ["0", "0xFFFFFF"]
            v = [value(a) for a in args[:3]]
            if java_type in ("Double", "Float"):
                table.add(module, snake(field), "Float", path, ", ".join(rust(float(x)) for x in v), comment)
            else:
                assert all(x == int(x) for x in v), (path, v)
                kind = "Color" if "olor" in field else "Int"
                shown = [f"0x{int(v[0]):06X}"] if kind == "Color" else [rust(int(x)) for x in v]
                table.add(module, snake(field), kind, path, ", ".join(shown), comment)


def tier_rows(src, name):
    java = (src / f"mekanism/common/tier/{name}.java").read_text()
    return {m[1]: split_args(m[2]) for m in re.finditer(r"BaseTier\.(\w+), (.*?)\)[,;]", java) if m[1] in TIERS + ["CREATIVE"]}


def tiers(table, src):
    """`TierConfig`: loops over each tier enum there, arrays here."""
    def rows(static, enum, path, what, arg, comment, kind="Int", lo="1", creative=False):
        data = tier_rows(src, enum)
        entries = []
        for tier in TIERS + (["CREATIVE"] if creative else []):
            given = data[tier]
            v = value(given[arg]) if arg < len(given) else value(given[0])
            if kind == "Int":
                args = f"{rust(v)}, {lo}, {rust(LONG_MAX if what == 'Capacity' or 'PROVIDER' in static else INT_MAX)}"
            else:
                args = f"{rust(float(v))}, {rust(float(lo))}, f64::MAX"
            entries.append(table.entry("tiers", kind, f"{path}.{tier.lower()}{what}", args, comment.format(tier=tier.capitalize())))
        table.modules.setdefault("tiers", []).append((static, kind, entries))
    rows("ENERGY_CUBE_CAPACITY", "EnergyCubeTier", "energy_cubes", "Capacity", 0, "Maximum number of Joules {tier} energy cubes can store.", creative=True)
    # `EnergyCubeTier(tier, max)` gives a transfer rate of a tenth, unless it names one.
    data = tier_rows(src, "EnergyCubeTier")
    java = (src / "mekanism/common/tier/EnergyCubeTier.java").read_text()
    ratio = re.search(r"EnergyCubeTier\(BaseTier \w+, (?:long|int) (\w+)\) \{\s*this\(\w+, \w+, (.*?)\);", java, re.S)
    entries = []
    for tier, args in ((t, data[t]) for t in TIERS + ["CREATIVE"]):
        given = value(args[1]) if len(args) > 1 else int(eval(re.sub(r"\((?:int|long)\)|MathUtils\.\w+|\b" + ratio[1] + r"\b", lambda m: str(value(args[0])) if m[0] == ratio[1] else "", ratio[2]).replace("/", "//")))  # noqa: S307
        entries.append(table.entry("tiers", "Int", f"energy_cubes.{tier.lower()}Output", f"{rust(given)}, 1, {rust(INT_MAX)}", f"Output rate in Joules of {tier.capitalize()} energy cubes."))
    table.modules["tiers"].append(("ENERGY_CUBE_OUTPUT", "Int", entries))
    rows("FLUID_TANK_CAPACITY", "FluidTankTier", "fluid_tanks", "Capacity", 0, "Storage size of {tier} fluid tanks in mB.", creative=True)
    rows("FLUID_TANK_OUTPUT", "FluidTankTier", "fluid_tanks", "Output", 1, "Output rate of {tier} fluid tanks in mB.", creative=True)
    rows("CHEMICAL_TANK_CAPACITY", "ChemicalTankTier", "chemical_tanks", "Capacity", 0, "Storage size of {tier} chemical tanks in mB.", creative=True)
    rows("CHEMICAL_TANK_OUTPUT", "ChemicalTankTier", "chemical_tanks", "Output", 1, "Output rate of {tier} chemical tanks in mB.", creative=True)
    rows("BIN_CAPACITY", "BinTier", "bins", "Capacity", 0, "The number of items {tier} bins can store.")
    rows("INDUCTION_CELL_CAPACITY", "InductionCellTier", "induction", "Capacity", 0, "Maximum number of Joules {tier} induction cells can store.")
    rows("INDUCTION_PROVIDER_OUTPUT", "InductionProviderTier", "induction", "Output", 0, "Maximum number of Joules {tier} induction providers can output or accept.")
    rows("CABLE_CAPACITY", "CableTier", "transmitters.energy", "Capacity", 0, "Internal buffer in Joules of each {tier} universal cable.")
    rows("PIPE_CAPACITY", "PipeTier", "transmitters.fluid", "Capacity", 0, "Capacity of {tier} mechanical pipes in mB.")
    rows("PIPE_PULL", "PipeTier", "transmitters.fluid", "PullAmount", 1, "Pump rate of {tier} mechanical pipes in mB/t.")
    rows("TUBE_CAPACITY", "TubeTier", "transmitters.chemical", "Capacity", 0, "Capacity of {tier} pressurized tubes in mB.")
    rows("TUBE_PULL", "TubeTier", "transmitters.chemical", "PullAmount", 1, "Pump rate of {tier} pressurized tubes in mB/t.")
    rows("TRANSPORTER_PULL", "TransporterTier", "transmitters.items", "PullAmount", 0, "Item throughput rate of {tier} logistical transporters in items/half second.")
    rows("TRANSPORTER_SPEED", "TransporterTier", "transmitters.items", "Speed", 1, "Five times the travel speed in m/s of {tier} logistical transporter.")
    rows("CONDUCTOR_INVERSE_CONDUCTION", "ConductorTier", "transmitters.heat", "InverseConduction", 0, "Conduction value of {tier} thermodynamic conductors.", "Float")
    rows("CONDUCTOR_HEAT_CAPACITY", "ConductorTier", "transmitters.heat", "HeatCapacity", 1, "Heat capacity of {tier} thermodynamic conductors.", "Float")
    rows("CONDUCTOR_INSULATION", "ConductorTier", "transmitters.heat", "Insulation", 2, "Insulation value of {tier} thermodynamic conductors.", "Float", "0")


def world(table, src):
    """`WorldConfig.OreConfig` for each ore's veins, and the salt."""
    java = (src / "mekanism/common/resource/ore/OreType.java").read_text()
    veins = []
    for ore in re.finditer(r"^    ([A-Z]+)\(\w+\.\w+,(.*?)\n    \)", java, re.M | re.S):
        name = ore[1].lower()
        for vein in re.finditer(r"new BaseOreConfig\((.*)\)", ore[2]):
            a = split_args(vein[1])
            kind = a[0].strip('"')
            path = f"{name}.{kind}"
            long = f"{kind.capitalize()} {name.capitalize()} Vein"

            def entry(k, key, args, comment):
                return table.entry("world", k, f"{path}.{key}", args, comment)

            def anchor(key, expr, word):
                m = re.fullmatch(r"OreAnchor\.(\w+)\((-?\d+)\)", expr)
                kinds = ["absolute", "aboveBottom", "belowTop"]
                return (f'{entry("Choice", key + ".type", f"{kinds.index(m[1])}, &ANCHORS", "ABSOLUTE (y = value), ABOVE_BOTTOM (y = minY + value) or BELOW_TOP (y = depth - 1 + minY - value).")}, '
                        f'{entry("Int", key + ".value", f"{m[2]}, -2_147_483_648, 2_147_483_647", f"{word} (inclusive) height anchor for {long}s.")}')
            veins.append("OreVein {\n" + "".join(f"            {k}: {v},\n" for k, v in [
                ("feature", text(f"ore_{name}_{kind}")),
                ("ore_generates", "&" + name.upper() + "_GENERATES"),
                ("generates", entry("Bool", "shouldGenerate", "true", f"Determines if {long}s should be added to world generation. Note: Requires generating {name} ore to be enabled.")),
                ("per_chunk", entry("Int", "perChunk", f"{a[1]}, 1, 256", f"Chance that {long}s generates in a chunk.")),
                ("max_size", entry("Int", "maxVeinSize", f"{a[3]}, 1, 64", f"Maximum number of blocks in a {long}.")),
                ("air_discard", entry("Float", "discardChanceOnAirExposure", f"{rust(float(value(a[2])))}, 0.0, 1.0", f"Chance that blocks that are directly exposed to air in a {long} are not placed.")),
                ("shape", entry("Choice", "shape", f"{0 if a[4].endswith('TRAPEZOID') else 1}, &SHAPES", f"Distribution shape for placing {long}s.")),
                ("plateau", entry("Int", "plateau", f"{a[7] if len(a) > 7 else 0}, 0, 2_147_483_647", "Half length of short side of trapezoid, only used if shape is TRAPEZOID. A value of zero means the shape is a triangle.")),
                ("min", f"({anchor('minInclusive', a[5], 'Minimum')})"),
                ("max", f"({anchor('maxInclusive', a[6], 'Maximum')})"),
            ]) + "        }")
        table.add("world", f"{ore[1]}_GENERATES", "Bool", f"{name}.shouldGenerate", "true", f"Determines if {name} ore should be added to world generation.")
    table.modules["world"].append(("VEINS", None, veins))
    salt = [value(x) for x in split_args(re.search(r"new SaltConfig\(this, builder, (.*?)\)", (src / "mekanism/common/config/WorldConfig.java").read_text())[1])]
    table.add("world", "SALT_GENERATES", "Bool", "salt.shouldGenerate", "true", table.comments["WORLD_SALT_SHOULD_GENERATE"])
    for static, key, default, lo, hi, comment in [
        ("SALT_PER_CHUNK", "perChunk", salt[0], 1, 256, "WORLD_SALT_PER_CHUNK"), ("SALT_MIN_RADIUS", "minRadius", salt[1], 0, 8, "WORLD_SALT_RADIUS_MIN"),
        ("SALT_MAX_RADIUS", "maxRadius", salt[2], 0, 8, "WORLD_SALT_RADIUS_MAX"), ("SALT_HALF_HEIGHT", "halfHeight", salt[3], 0, 4, "WORLD_SALT_HALF_HEIGHT"),
    ]:
        table.add("world", static, "Int", f"salt.{key}", f"{default}, {lo}, {hi}", table.comments[comment])


def write(table):
    out = ["// Generated by tools/gen_config.py from Mekanism's config classes: do not edit.\n"]
    every = []
    for module, java in FILES:
        entries = table.modules.get(module, [])
        out.append(f"/// `{java}`.\npub mod {module} {{\n    use super::*;\n")
        for e in entries:
            if len(e) == 3 and e[0] == "VEINS":
                out.append(f"    pub static VEINS: [OreVein; {len(e[2])}] = [\n" + "".join(f"        {v},\n" for v in e[2]) + "    ];\n")
                every.append("world::VEINS.iter().for_each(|v| v.each(f));")
            elif len(e) == 3:
                out.append(f"    pub static {e[0]}: [{e[1]}; {len(e[2])}] = [\n" + "".join(f"        {v},\n" for v in e[2]) + "    ];\n")
                every.append(f"{module}::{e[0]}.iter().for_each(|e| f(&e.0));")
            else:
                name, kind, path, args, comment = e
                out.append(f"    pub static {name}: {kind} = {table.entry(module, kind, path, args, comment)};\n")
                every.append(f"f(&{module}::{name}.0);")
        out.append("}\n\n")
    out.append("/// Calls `f` with every option, always in the same order.\npub fn each(f: &mut dyn FnMut(&'static Entry)) {\n" + "".join(f"    {e}\n" for e in every) + "}\n")
    (HERE / "src/generated/config.rs").write_text("".join(out))
    print(len(every), "statics;", "skipped:", ", ".join(sorted(table.skipped)) or "none")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mekanism", required=True, type=Path)
    src = parser.parse_args().mekanism / "src/main/java"
    config = src / "mekanism/common/config"
    table = Table(translations((config / "MekanismConfigTranslations.java").read_text()))
    for module, java in FILES:
        if module == "tiers":
            tiers(table, src)
        else:
            parse(table, module, (config / f"{java}.java").read_text())
        if module == "world":
            world(table, src)
    write(table)


if __name__ == "__main__":
    main()
