//! The ore veins and salt disks themselves (`ResizableOreFeature`, `ResizableDiskFeature`), whose
//! sizes are `WorldConfig` options: `maxVeinSize` and `discardChanceOnAirExposure` of each vein,
//! `minRadius`, `maxRadius` and `halfHeight` of the salt. A change counts for chunks generated
//! afterwards.
//!
//! They are the feature types `mekanism:ore` and `mekanism:disk`. A feature names its vein
//! (`tools/convert.py`, `fix_worldgen`), as the placement modifiers do (`vein_placement.rs`).
//!
//! The vein is Mekanism's own copy of an older `OreFeature`, step by step (`RetrogenOreFeature`),
//! so a few of its blocks differ from what the game's `minecraft:ore` places for the same draws.
//! `retro_gen` isn't read: a live world answers `OCEAN_FLOOR_WG` as `OCEAN_FLOOR`.
//!
//! Adapted: vanilla's disk marks the two blocks above each run for post-processing, which a mod's
//! feature can't do; an ore that reaches into a chunk that is already complete is left out there.

use crate::config::world;
use crate::vein_placement::vein;
use mod_api::feature::RandomSource;
use mod_api::{
    BlockKey, BlockState, BlockUpdateFlags, DatapackField, DatapackFieldKind, DatapackValue, FeatureContext, FeatureError, FeatureType, HeightmapType,
    Identifier, Registrar, TagKey, strict_math,
};

const SIDES: [[i32; 3]; 6] = [[0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]];

fn field<'a>(object: Option<&'a DatapackValue>, name: &str) -> Option<&'a DatapackValue> {
    match object {
        Some(DatapackValue::Object(fields)) => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn text(value: Option<&DatapackValue>) -> &str {
    match value {
        Some(DatapackValue::Text(text)) => text,
        _ => "",
    }
}

fn list(value: Option<&DatapackValue>) -> &[DatapackValue] {
    match value {
        Some(DatapackValue::List(values)) => values,
        _ => &[],
    }
}

/// The `RuleTest`s the ores' targets are made of.
enum Rule {
    Tag(TagKey),
    /// The lowest and highest Y.
    Height(i64, i64),
    All(Vec<Rule>),
    Any(Vec<Rule>),
    /// A kind of test the ores don't use.
    Never,
}

impl Rule {
    fn parse(rule: Option<&DatapackValue>) -> Self {
        let rules = || list(field(rule, "rules")).iter().map(|r| Self::parse(Some(r))).collect();
        let number = |name: &str| match field(rule, name) {
            Some(DatapackValue::Int(v)) => *v,
            _ => 0,
        };
        match text(field(rule, "predicate_type")) {
            "minecraft:tag_match" => {
                let id = Identifier::parse(text(field(rule, "tag"))).ok();
                id.and_then(|id| mod_api::__private::tag_key(&id)).map_or(Self::Never, Self::Tag)
            }
            "minecraft:height_match" => Self::Height(number("min_inclusive"), number("max_inclusive")),
            "minecraft:all_of" => Self::All(rules()),
            "minecraft:any_of" => Self::Any(rules()),
            _ => Self::Never,
        }
    }

    fn test(&self, context: &mut dyn FeatureContext, pos: [i32; 3]) -> bool {
        match self {
            Self::Tag(tag) => context.block_in_tag(pos, *tag) == Some(true),
            Self::Height(min, max) => (*min..=*max).contains(&i64::from(pos[1])),
            Self::All(rules) => rules.iter().all(|r| r.test(&mut *context, pos)),
            Self::Any(rules) => rules.iter().any(|r| r.test(&mut *context, pos)),
            Self::Never => false,
        }
    }
}

/// What a vein asks of the world it grows in.
trait Cells {
    fn random(&mut self) -> &mut dyn RandomSource;
    fn height(&mut self, x: i32, z: i32) -> i32;
    /// Whether the position is inside the build height and may be written.
    fn writable(&mut self, pos: [i32; 3]) -> bool;
    /// How many `BlockReplacement`s the ore has.
    fn targets(&self) -> usize;
    fn matches(&mut self, target: usize, pos: [i32; 3]) -> bool;
    /// `Feature.isAdjacentToAir`.
    fn by_air(&mut self, pos: [i32; 3]) -> bool;
    fn set(&mut self, target: usize, pos: [i32; 3]);
}

struct Level<'a> {
    context: &'a mut dyn FeatureContext,
    min_y: i32,
    max_y: i32,
    targets: Vec<(Rule, BlockState)>,
}

impl Cells for Level<'_> {
    fn random(&mut self) -> &mut dyn RandomSource {
        self.context.random()
    }
    fn height(&mut self, x: i32, z: i32) -> i32 {
        self.context.height(HeightmapType::OceanFloorWg, x, z).unwrap_or(i32::MIN)
    }
    fn writable(&mut self, pos: [i32; 3]) -> bool {
        (self.min_y..=self.max_y).contains(&pos[1]) && self.context.ensure_can_write(pos)
    }
    fn targets(&self) -> usize {
        self.targets.len()
    }
    fn matches(&mut self, target: usize, pos: [i32; 3]) -> bool {
        self.targets[target].0.test(&mut *self.context, pos)
    }
    fn by_air(&mut self, [x, y, z]: [i32; 3]) -> bool {
        SIDES.iter().any(|[dx, dy, dz]| {
            let side = [x + dx, y + dy, z + dz];
            // `BulkSectionAccess` reads air outside the build height.
            !(self.min_y..=self.max_y).contains(&side[1]) || self.context.block(side).is_some_and(|s| self.context.is_air(s))
        })
    }
    fn set(&mut self, target: usize, pos: [i32; 3]) {
        // Mekanism writes into the chunk's section: no neighbour, shape or on-place updates.
        let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::KNOWN_SHAPE | BlockUpdateFlags::SKIP_ON_PLACE;
        self.context.set_block(pos, self.targets[target].1, flags);
    }
}

/// `Mth.sin` of an angle that isn't negative: the nearest entry of its table of 65536.
fn mth_sin(angle: f64) -> f32 {
    const SCALE: f64 = 10430.378350470453;
    match (angle * SCALE + 0.5) as i64 & 65535 {
        0 | 32768 => 0.0,
        16384 => 1.0,
        49152 => -1.0,
        at => strict_math::sin(at as f64 / SCALE) as f32,
    }
}

/// `AbstractOreFeature.shouldSkipAirCheck`: draws only for a chance between 0 and 1.
fn skips_air_check(random: &mut dyn RandomSource, discard: f32) -> bool {
    discard <= 0.0 || (discard < 1.0 && random.next_float() >= discard)
}

/// `RetrogenOreFeature.place`: a line of spheres through the origin, when any of it is under the
/// ocean floor.
fn place_vein(cells: &mut impl Cells, [ox, oy, oz]: [i32; 3], size: i32, discard: f32) -> bool {
    let dir = f64::from(cells.random().next_float() * std::f32::consts::PI);
    let spread = size as f32 / 8.0;
    let max_radius = ((size as f32 / 16.0 * 2.0 + 1.0) / 2.0).ceil() as i32;
    let dx = strict_math::sin(dir) * f64::from(spread);
    let dz = strict_math::cos(dir) * f64::from(spread);
    let y0 = f64::from(oy + cells.random().next_int_bound(3) - 2);
    let y1 = f64::from(oy + cells.random().next_int_bound(3) - 2);
    let from = [f64::from(ox) + dx, y0, f64::from(oz) + dz];
    let to = [f64::from(ox) - dx, y1, f64::from(oz) - dz];
    let reach = spread.ceil() as i32 + max_radius;
    let start = [ox - reach, oy - 2 - max_radius, oz - reach];
    let size_xz = 2 * reach;
    let size_y = 2 * (2 + max_radius);
    for x in start[0]..=start[0] + size_xz {
        for z in start[2]..=start[2] + size_xz {
            if start[1] <= cells.height(x, z) {
                let spheres = spheres(cells.random(), size, from, to);
                return place_spheres(cells, &spheres, start, size_xz, size_y, discard);
            }
        }
    }
    false
}

/// The first half of `RetrogenOreFeature.doPlace`: each sphere's centre and radius, the radius -1
/// for one inside another.
fn spheres(random: &mut dyn RandomSource, size: i32, from: [f64; 3], to: [f64; 3]) -> Vec<[f64; 4]> {
    let mut spheres: Vec<[f64; 4]> = (0..size)
        .map(|i| {
            let step = i as f32 / size as f32;
            let at = |axis: usize| from[axis] + f64::from(step) * (to[axis] - from[axis]);
            let ss = random.next_double() * f64::from(size) / 16.0;
            let r = (f64::from(mth_sin(f64::from(std::f32::consts::PI * step)) + 1.0) * ss + 1.0) / 2.0;
            [at(0), at(1), at(2), r]
        })
        .collect();
    for i in 0..spheres.len() {
        if spheres[i][3] <= 0.0 {
            continue;
        }
        for j in i + 1..spheres.len() {
            let (a, b) = (spheres[i], spheres[j]);
            if b[3] <= 0.0 {
                continue;
            }
            let [dx, dy, dz, dr] = [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
            if dr * dr > dx * dx + dy * dy + dz * dz {
                let inner = if dr > 0.0 { j } else { i };
                spheres[inner][3] = -1.0;
            }
        }
    }
    spheres
}

/// The second half of `RetrogenOreFeature.doPlace`: every block of the spheres once, sphere by
/// sphere. An ore refused for touching air leaves the block to the targets after it.
fn place_spheres(cells: &mut impl Cells, spheres: &[[f64; 4]], start: [i32; 3], size_xz: i32, size_y: i32, discard: f32) -> bool {
    let mut placed = false;
    let mut tested = vec![false; (size_xz * size_y * size_xz) as usize];
    for &[cx, cy, cz, r] in spheres {
        if r < 0.0 {
            continue;
        }
        let range = |c: f64, start: i32| {
            let min = ((c - r).floor() as i32).max(start);
            min..=((c + r).floor() as i32).max(min)
        };
        // How far the block's middle is from the sphere's, squared, in radii.
        let away = |v: i32, c: f64| {
            let d = (f64::from(v) + 0.5 - c) / r;
            d * d
        };
        for x in range(cx, start[0]) {
            let dx = away(x, cx);
            if dx >= 1.0 {
                continue;
            }
            for y in range(cy, start[1]) {
                let dy = away(y, cy);
                if dx + dy >= 1.0 {
                    continue;
                }
                for z in range(cz, start[2]) {
                    if dx + dy + away(z, cz) >= 1.0 {
                        continue;
                    }
                    let index = x - start[0] + (y - start[1]) * size_xz + (z - start[2]) * size_xz * size_y;
                    let Some(seen) = tested.get_mut(index as usize) else { continue };
                    let pos = [x, y, z];
                    if std::mem::replace(seen, true) || !cells.writable(pos) {
                        continue;
                    }
                    for target in 0..cells.targets() {
                        if cells.matches(target, pos) && (skips_air_check(cells.random(), discard) || !cells.by_air(pos)) {
                            cells.set(target, pos);
                            placed = true;
                            break;
                        }
                    }
                }
            }
        }
    }
    placed
}

/// `mekanism:ore`.
struct Ore;

impl FeatureType for Ore {
    fn place(&self, context: &mut dyn FeatureContext, origin: [i32; 3]) -> Result<bool, FeatureError> {
        let Some(v) = vein(text(context.config().get("vein"))) else { return Ok(false) };
        let (Some(min_y), Some(max_y)) = (context.min_y(), context.max_y()) else { return Ok(false) };
        let mut targets = Vec::new();
        for target in list(context.config().get("targets")) {
            if let Some(block) = mod_api::__private::block_key(text(field(Some(target), "state"))) {
                targets.push((Rule::parse(field(Some(target), "target")), context.state(block)));
            }
        }
        let mut level = Level { context, min_y, max_y, targets };
        Ok(place_vein(&mut level, origin, v.max_size.get() as i32, v.air_discard.get() as f32))
    }
}

/// The blocks of a disk in `DiskFeature.place`'s order: its columns by x, then z, each from the
/// top down.
fn disk([ox, oy, oz]: [i32; 3], radius: i32, half_height: i32) -> impl Iterator<Item = [i32; 3]> {
    (-radius..=radius).flat_map(move |dz| {
        let columns = (-radius..=radius).filter(move |dx| dx * dx + dz * dz <= radius * radius);
        columns.flat_map(move |dx| (oy - half_height..=oy + half_height).rev().map(move |y| [ox + dx, y, oz + dz]))
    })
}

/// `mekanism:disk`: the salt, its radius from `ConfigurableUniformInt`.
struct Disk;

impl FeatureType for Disk {
    fn place(&self, context: &mut dyn FeatureContext, origin: [i32; 3]) -> Result<bool, FeatureError> {
        let config = context.config();
        let Some(block) = mod_api::__private::block_key(text(field(config.get("state_provider"), "id"))) else { return Ok(false) };
        let replaced: Vec<BlockKey> =
            list(field(config.get("target"), "blocks")).iter().filter_map(|b| mod_api::__private::block_key(text(Some(b)))).collect();
        let state = context.state(block);
        let (min, max) = (world::SALT_MIN_RADIUS.get() as i32, world::SALT_MAX_RADIUS.get() as i32);
        let radius = context.random().next_int_between_inclusive(min, max);
        let mut placed = false;
        for pos in disk(origin, radius, world::SALT_HALF_HEIGHT.get() as i32) {
            if context.block(pos).is_some_and(|s| replaced.contains(&s.block())) {
                context.set_block(pos, state, BlockUpdateFlags::CLIENTS);
                placed = true;
            }
        }
        Ok(placed)
    }
}

fn object(fields: Vec<DatapackField>) -> DatapackFieldKind {
    DatapackFieldKind::Object { fields, max_len: 1 << 16 }
}

fn vein_field() -> DatapackField {
    DatapackField::required("vein", DatapackFieldKind::Text { max_len: 64 })
}

/// A `RuleTest`'s fields, with rules inside rules `nesting` deep.
fn rule_kind(nesting: u32) -> DatapackFieldKind {
    let y = || DatapackFieldKind::Int { min: i64::from(i32::MIN), max: i64::from(i32::MAX) };
    let mut fields = vec![
        DatapackField::required("predicate_type", DatapackFieldKind::Identifier),
        DatapackField::with_default("tag", DatapackFieldKind::Text { max_len: 256 }, DatapackValue::Text(String::new())),
        DatapackField::with_default("min_inclusive", y(), DatapackValue::Int(i64::from(i32::MIN))),
        DatapackField::with_default("max_inclusive", y(), DatapackValue::Int(i64::from(i32::MAX))),
    ];
    if nesting > 0 {
        let rules = DatapackFieldKind::List { element: Box::new(rule_kind(nesting - 1)), max_len: 16 };
        fields.push(DatapackField::with_default("rules", rules, DatapackValue::List(Vec::new())));
    }
    object(fields)
}

fn ore_fields() -> Vec<DatapackField> {
    let target = object(vec![
        DatapackField::required("state", DatapackFieldKind::Identifier),
        DatapackField::required("target", rule_kind(2)),
    ]);
    vec![vein_field(), DatapackField::required("targets", DatapackFieldKind::List { element: Box::new(target), max_len: 64 })]
}

fn disk_fields() -> Vec<DatapackField> {
    let blocks = DatapackFieldKind::List { element: Box::new(DatapackFieldKind::Identifier), max_len: 256 };
    vec![
        vein_field(),
        DatapackField::required("state_provider", object(vec![DatapackField::required("id", DatapackFieldKind::Identifier)])),
        DatapackField::required(
            "target",
            object(vec![DatapackField::required("type", DatapackFieldKind::Identifier), DatapackField::required("blocks", blocks)]),
        ),
    ]
}

pub fn register(r: &mut dyn Registrar) {
    r.register_feature_type("mekanism:ore", ore_fields(), Ore);
    r.register_feature_type("mekanism:disk", disk_fields(), Disk);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lowest float, the highest int and a big double, with a note of each draw.
    #[derive(Default)]
    struct Draws(String);
    impl RandomSource for Draws {
        fn next_int(&mut self) -> i32 {
            unreachable!()
        }
        fn next_int_bound(&mut self, bound: i32) -> i32 {
            self.0 += &bound.to_string();
            bound - 1
        }
        fn next_long(&mut self) -> i64 {
            unreachable!()
        }
        fn next_boolean(&mut self) -> bool {
            unreachable!()
        }
        fn next_float(&mut self) -> f32 {
            self.0.push('f');
            0.0
        }
        fn next_double(&mut self) -> f64 {
            self.0.push('d');
            0.9
        }
        fn next_gaussian(&mut self) -> f64 {
            unreachable!()
        }
    }

    /// Rock up to `floor`, with two targets that both match.
    #[derive(Default)]
    struct Rock {
        draws: Draws,
        floor: i32,
        by_air: bool,
        placed: Vec<[i32; 3]>,
    }
    impl Cells for Rock {
        fn random(&mut self) -> &mut dyn RandomSource {
            &mut self.draws
        }
        fn height(&mut self, _: i32, _: i32) -> i32 {
            self.floor
        }
        fn writable(&mut self, _: [i32; 3]) -> bool {
            true
        }
        fn targets(&self) -> usize {
            2
        }
        fn matches(&mut self, _: usize, _: [i32; 3]) -> bool {
            true
        }
        fn by_air(&mut self, _: [i32; 3]) -> bool {
            self.by_air
        }
        fn set(&mut self, target: usize, pos: [i32; 3]) {
            assert_eq!(target, 0);
            self.placed.push(pos);
        }
    }

    const ORIGIN: [i32; 3] = [100, 10, -50];
    /// The draws before the first block: the direction, both ends' heights, nine radii.
    const START: &str = "f33ddddddddd";

    #[test]
    fn a_vein_is_placed_sphere_by_sphere() {
        let mut rock = Rock { floor: 64, ..Default::default() };
        assert!(place_vein(&mut rock, ORIGIN, 9, 0.0));
        let block = |[x, y, z]: [i32; 3]| [ORIGIN[0] + x, ORIGIN[1] + y, ORIGIN[2] + z];
        let mut expected = Vec::new();
        for z in [0, -1] {
            expected.extend([[-1, -1, z], [-1, 0, z], [0, -1, z], [0, 0, z]].map(block));
        }
        assert_eq!(rock.placed, expected);
        assert_eq!(rock.draws.0, START);
    }

    #[test]
    fn air_exposure_draws_for_every_target() {
        let vein = |discard| {
            let mut rock = Rock { floor: 64, by_air: true, ..Default::default() };
            let placed = place_vein(&mut rock, ORIGIN, 9, discard);
            assert_eq!(placed, !rock.placed.is_empty());
            (rock.placed.len(), rock.draws.0)
        };
        assert_eq!(vein(0.0), (8, START.to_owned()));
        assert_eq!(vein(0.5), (0, format!("{START}{}", "f".repeat(16))));
        assert_eq!(vein(1.0), (0, START.to_owned()));
    }

    #[test]
    fn a_vein_above_the_ground_is_left_out() {
        // The vein's lowest block is 4 under its origin.
        let mut rock = Rock { floor: ORIGIN[1] - 5, ..Default::default() };
        assert!(!place_vein(&mut rock, ORIGIN, 9, 0.0));
        assert_eq!(rock.draws.0, "f33");
        rock.floor += 1;
        assert!(place_vein(&mut rock, ORIGIN, 9, 0.0));
    }

    #[test]
    fn a_sphere_inside_another_is_dropped() {
        let at = [0.0; 3];
        let kept: Vec<bool> = spheres(&mut Draws::default(), 3, at, at).iter().map(|s| s[3] > 0.0).collect();
        // The same middle for all three, the first the smallest; the last two are equally wide but
        // for the sine's rounding.
        assert!(!kept[0] && (kept[1] || kept[2]));
    }

    #[test]
    fn disks_run_from_the_top_of_each_column() {
        let blocks: Vec<_> = disk(ORIGIN, 2, 1).collect();
        assert_eq!(blocks.len(), 13 * 3);
        assert_eq!(blocks[..4], [[100, 11, -52], [100, 10, -52], [100, 9, -52], [99, 11, -51]]);
        assert_eq!(disk(ORIGIN, 0, 0).collect::<Vec<_>>(), [ORIGIN]);
    }

    /// Every feature of the mod's own types reads against its schema, and names a vein the config
    /// has: its own.
    #[test]
    fn features_name_the_configs_veins() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/mekanism/worldgen/feature");
        let (mut ores, mut disks) = (0, 0);
        for file in std::fs::read_dir(dir).unwrap() {
            let file = file.unwrap();
            let json = std::fs::read_to_string(file.path()).unwrap();
            let stem = file.file_name().to_string_lossy().replace(".json", "");
            if json.contains("\"mekanism:ore\"") {
                let config = mod_api::__private::decode_feature_config(&ore_fields(), &json).unwrap();
                assert_eq!(text(config.get("vein")), stem);
                assert!(vein(&stem).is_some(), "{stem}");
                let rules: Vec<_> = list(config.get("targets")).iter().map(|t| Rule::parse(field(Some(t), "target"))).collect();
                assert!(matches!(&rules[..], [Rule::Tag(_), Rule::Tag(_), Rule::All(both), Rule::Tag(_)]
                    if matches!(&both[..], [Rule::Height(4, 2031), Rule::Tag(_)])), "{stem}");
                ores += 1;
            } else if json.contains("\"mekanism:disk\"") {
                let config = mod_api::__private::decode_feature_config(&disk_fields(), &json).unwrap();
                assert_eq!((text(config.get("vein")), stem.as_str()), ("salt", "salt"));
                assert_eq!(text(field(config.get("state_provider"), "id")), "mekanism:block_salt");
                assert_eq!(list(field(config.get("target"), "blocks")).len(), 2);
                disks += 1;
            }
        }
        assert_eq!((ores, disks), (world::VEINS.len(), 1));
    }
}
