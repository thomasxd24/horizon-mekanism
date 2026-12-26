//! `/mek build` (`BuildCommand`, `StructureBuilder`, `Builders`, `GeneratorsBuilders`): builds a
//! test multiblock on the block the player looks at (within 100 blocks), or from a given corner,
//! full or `empty`; `remove` clears every Mekanism block connected to the one looked at.
//!
//! Structures: `boiler` (18³, superheating elements and pressure dispersers), `matrix` (18³,
//! ultimate cells and a layer of ultimate providers), `tank` (18³), `evaporation` (4 × 18 × 4 with
//! its controller), `sps` (7³), `turbine` (17 × 18 × 17) and `turbine-mini` (5³), each with a
//! rotor column whose rotors hold two blades, the complex, dispersers, condensers and coils,
//! `fission` (18³, fuel assemblies and control rods in a checkerboard) and `fusion` (5³ with its
//! controller). Writes go in Mekanism's order with `setBlockAndUpdate`'s flags.
//!
//! Adapted: Mekanism's matrix fills cells up to `sizeY - -3` (`Builders.java:76`), through the
//! roof and four layers above it, a typo for `sizeY - 3`; here the cells stop under the provider
//! layer. A removed block's contents are skipped as `clearContent` does (no spill), and it
//! becomes water when waterlogged, else air (`createLegacyBlock`).

use crate::entity_data::EntityData;
use mod_api::text::TextStyle;
use mod_api::{BlockUpdateFlags, CommandInvocation, Compound, LevelRef, ServerHost, Tag, Text};

/// One block write: offset from the start corner, block id, and block entity data to merge.
pub type Write = ([i32; 3], &'static str, Option<Compound>);

const GLASS: &str = "mekanism:structural_glass";
const AIR: &str = "minecraft:air";
/// `CuboidStructureValidator.MAX_SIZE`, `TurbineValidator.MAX_BASE`, `EvaporationMultiblockData.MAX_HEIGHT`.
const MAX_SIZE: i32 = 18;
const TURBINE_BASE: i32 = 17;
const EVAPORATION_HEIGHT: i32 = 18;

/// The structures, by subcommand: name, lang key of what it builds.
pub const STRUCTURES: [(&str, &str); 9] = [
    ("boiler", "boiler.mekanism.thermoelectric_boiler"),
    ("matrix", "matrix.mekanism.induction_matrix"),
    ("tank", "gui.mekanism.dynamic_tank"),
    ("evaporation", "evaporation.mekanism.evaporation_plant"),
    ("sps", "sps.mekanism.sps"),
    ("turbine", "turbine.mekanismgenerators.industrial_turbine"),
    ("turbine-mini", "turbine.mekanismgenerators.industrial_turbine"),
    ("fission", "fission.mekanismgenerators.fission_reactor"),
    ("fusion", "reactor.mekanismgenerators.fusion_reactor"),
];

/// A structure's size and its frame, wall, floor and roof blocks (`StructureBuilder`).
struct Builder {
    size: [i32; 3],
    casing: &'static str,
    wall: fn([i32; 3], [i32; 3]) -> &'static str,
    roof: fn([i32; 3], [i32; 3]) -> &'static str,
    out: Vec<Write>,
}

fn glass(_: [i32; 3], _: [i32; 3]) -> &'static str {
    GLASS
}

impl Builder {
    fn new(size: [i32; 3], casing: &'static str) -> Self {
        Builder { size, casing, wall: glass, roof: glass, out: Vec::new() }
    }

    fn set(&mut self, at: [i32; 3], block: &'static str) {
        self.out.push((at, block, None));
    }

    /// `buildPartialFrame`: the twelve edges, without `cutoff + 1` blocks at each end.
    fn partial_frame(&mut self, cutoff: i32) {
        let [sx, sy, sz] = self.size;
        let c = self.casing;
        for x in 0..sx {
            if x > cutoff && x < sx - 1 - cutoff {
                for at in [[x, 0, 0], [x, sy - 1, 0], [x, 0, sz - 1], [x, sy - 1, sz - 1]] {
                    self.set(at, c);
                }
            }
        }
        for y in 0..sy {
            if y > cutoff && y < sy - 1 - cutoff {
                for at in [[0, y, 0], [sx - 1, y, 0], [0, y, sz - 1], [sx - 1, y, sz - 1]] {
                    self.set(at, c);
                }
            }
        }
        for z in 0..sz {
            if z > cutoff && z < sz - 1 - cutoff {
                for at in [[0, 0, z], [sx - 1, 0, z], [0, sy - 1, z], [sx - 1, sy - 1, z]] {
                    self.set(at, c);
                }
            }
        }
    }

    fn frame(&mut self) {
        self.partial_frame(-1);
    }

    /// `buildWalls`: floor (casing) and roof, then the four sides (Mekanism runs the x loop to
    /// `sizeZ`; every builder is square).
    fn walls(&mut self) {
        let [sx, sy, sz] = self.size;
        for x in 1..sx - 1 {
            for z in 1..sz - 1 {
                let c = self.casing;
                self.set([x, 0, z], c);
                let roof = (self.roof)([x, sy - 1, z], self.size);
                self.set([x, sy - 1, z], roof);
            }
        }
        for y in 1..sy - 1 {
            for x in 1..sz - 1 {
                for at in [[x, y, 0], [x, y, sz - 1]] {
                    let w = (self.wall)(at, self.size);
                    self.set(at, w);
                }
            }
            for z in 1..sz - 1 {
                for at in [[0, y, z], [sz - 1, y, z]] {
                    let w = (self.wall)(at, self.size);
                    self.set(at, w);
                }
            }
        }
    }

    fn layer(&mut self, y: i32, block: &'static str) {
        let [sx, _, sz] = self.size;
        for x in 1..sx - 1 {
            for z in 1..sz - 1 {
                self.set([x, y, z], block);
            }
        }
    }

    fn layers(&mut self, from: i32, to: i32, block: &'static str) {
        for y in from..=to {
            self.layer(y, block);
        }
    }

    /// `buildPlane`: x from `x1` to `x2 - 2`, z likewise.
    fn plane(&mut self, [x1, z1]: [i32; 2], [x2, z2]: [i32; 2], y: i32, block: &'static str) {
        for x in x1..x2 - 1 {
            for z in z1..z2 - 1 {
                self.set([x, y, z], block);
            }
        }
    }

    fn column(&mut self, at: [i32; 3], height: i32, block: &'static str, data: Option<&Compound>) {
        for y in 0..height {
            self.out.push(([at[0], at[1] + y, at[2]], block, data.cloned()));
        }
    }
}

/// What `name` (`empty` or full) writes, in order; None for an unknown name.
pub fn plan(name: &str, empty: bool) -> Option<Vec<Write>> {
    let b = match name {
        "boiler" => {
            let mut b = Builder::new([MAX_SIZE; 3], "mekanism:boiler_casing");
            let sy = MAX_SIZE;
            b.frame();
            b.walls();
            b.layers(2, sy - 4, AIR);
            b.layer(sy - 2, AIR);
            if empty {
                b.layer(1, AIR);
                b.layer(sy - 3, AIR);
            } else {
                b.layer(1, "mekanism:superheating_element");
                b.layer(sy - 3, "mekanism:pressure_disperser");
            }
            b
        }
        "tank" => {
            let mut b = Builder::new([MAX_SIZE; 3], "mekanism:dynamic_tank");
            b.frame();
            b.walls();
            b.layers(1, MAX_SIZE - 2, AIR);
            b
        }
        "matrix" => {
            let mut b = Builder::new([MAX_SIZE; 3], "mekanism:induction_casing");
            let sy = MAX_SIZE;
            b.frame();
            b.walls();
            if empty {
                b.layers(1, sy - 2, AIR);
            } else {
                b.layers(1, sy - 3, "mekanism:ultimate_induction_cell");
                b.layer(sy - 2, "mekanism:ultimate_induction_provider");
            }
            b
        }
        "evaporation" => {
            let mut b = Builder::new([4, EVAPORATION_HEIGHT, 4], "mekanism:thermal_evaporation_block");
            b.frame();
            b.walls();
            b.layers(1, EVAPORATION_HEIGHT - 1, AIR);
            b.set([1, 1, 0], "mekanism:thermal_evaporation_controller");
            b
        }
        "sps" => {
            let mut b = Builder::new([7, 7, 7], "mekanism:sps_casing");
            b.partial_frame(1);
            b.walls();
            b.layers(1, 5, AIR);
            for x in -2..2 {
                for y in -2..2 {
                    for z in -2..2 {
                        // Mekanism's chain, evaluated left to right (`Builders.java:121`).
                        #[allow(clippy::nonminimal_bool, clippy::bool_comparison)]
                        let corner = (((((x == -1) == (y == -1)) == (z == -1)) == (x == 0)) == (y == 0)) != (z == 0);
                        let inner = (x == -1 || x == 0) && (y == -1 || y == 0) && (z == -1 || z == 0);
                        if corner && !inner {
                            let at = |v: i32| if v < 0 { 7 + v } else { v };
                            b.set([at(x), at(y), at(z)], "mekanism:sps_casing");
                        }
                    }
                }
            }
            b
        }
        "turbine" | "turbine-mini" => {
            let (sx, sy) = if name == "turbine" { (TURBINE_BASE, MAX_SIZE) } else { (5, 5) };
            let mut b = Builder::new([sx, sy, sx], "mekanismgenerators:turbine_casing");
            b.wall = |at, size| if at[1] >= size[1] - 3 { "mekanismgenerators:turbine_vent" } else { GLASS };
            b.roof = |_, _| "mekanismgenerators:turbine_vent";
            b.frame();
            b.walls();
            b.layers(1, sy - 4, AIR);
            if empty {
                b.layers(sy - 3, sy - 2, AIR);
            } else {
                // Two blades a rotor (`rotor.blades = 2`).
                let mut blades = Compound::new();
                blades.insert("blades".into(), Tag::Int(2));
                b.column([sx / 2, 1, sx / 2], sy - 4, "mekanismgenerators:turbine_rotor", Some(&blades));
                b.layer(sy - 3, "mekanism:pressure_disperser");
                b.set([sx / 2, sy - 3, sx / 2], "mekanismgenerators:rotational_complex");
                b.layer(sy - 2, "mekanismgenerators:saturating_condenser");
                let r = sx / 2 / 2;
                b.plane([sx / 2 - r + 1, sx / 2 - r + 1], [sx / 2 + r + 1, sx / 2 + r + 1], sy - 2, "mekanismgenerators:electromagnetic_coil");
            }
            b
        }
        "fission" => {
            let mut b = Builder::new([MAX_SIZE; 3], "mekanismgenerators:fission_reactor_casing");
            b.wall = |_, _| "mekanismgenerators:reactor_glass";
            b.roof = b.wall;
            b.frame();
            b.walls();
            if empty {
                b.layers(1, 16, AIR);
            } else {
                for x in 1..MAX_SIZE - 1 {
                    for z in 1..MAX_SIZE - 1 {
                        if x % 2 == z % 2 {
                            b.column([x, 1, z], 15, "mekanismgenerators:fission_fuel_assembly", None);
                            b.set([x, MAX_SIZE - 2, z], "mekanismgenerators:control_rod_assembly");
                        } else {
                            b.column([x, 1, z], 16, AIR, None);
                        }
                    }
                }
            }
            b
        }
        "fusion" => {
            let mut b = Builder::new([5, 5, 5], "mekanismgenerators:fusion_reactor_frame");
            b.wall = |_, _| "mekanismgenerators:fusion_reactor_frame";
            b.roof = b.wall;
            b.partial_frame(1);
            b.walls();
            b.layers(1, 3, AIR);
            b.set([2, 4, 2], "mekanismgenerators:fusion_reactor_controller");
            b
        }
        _ => return None,
    };
    Some(b.out)
}

/// `setBlockAndUpdate`: neighbours and clients.
fn update_all() -> BlockUpdateFlags {
    BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS
}

pub(crate) fn colored(t: Text, rgb: &str) -> Text {
    let mut style = TextStyle::default();
    style.color = Some(rgb.to_owned());
    t.with_style(style)
}

/// `EnumColor.GRAY` and `INDIGO`.
const GRAY: &str = "#CFCFCF";
const INDIGO: &str = "#559EFF";

fn miss(host: &mut dyn ServerHost) {
    let _ = host.commands().failure(Text::translate("command.mekanism.error.build.miss", vec![]));
}

/// The block the player looks at within 100 blocks (`rayTracePos`).
fn looked_at(host: &mut dyn ServerHost, c: &CommandInvocation) -> Option<(LevelRef, [i32; 3])> {
    let e = c.entity?;
    let uuid = e.uuid(host)?;
    let player = host.player(uuid)?;
    let level = player.level(&*host)?;
    let hit = e.pick(&*host, 100.0).filter(|h| !h.miss)?;
    Some((level, hit.block))
}

/// `/mek build <name> [empty] [start]`.
pub fn build(host: &mut dyn ServerHost, c: &CommandInvocation, name: &str, empty: bool, start: Option<[i32; 3]>) {
    let Some((_, key)) = STRUCTURES.iter().find(|(n, _)| *n == name) else { return };
    let Some(writes) = plan(name, empty) else { return };
    let (level, start) = match start {
        Some(p) => {
            let uuid = match c.entity {
                Some(e) => e.uuid(host),
                None => None,
            };
            let Some(level) = uuid.and_then(|u| host.player(u)).and_then(|p| p.level(&*host)) else { return };
            (level, p)
        }
        None => match looked_at(host, c) {
            Some((level, p)) => (level, [p[0], p[1] + 1, p[2]]),
            None => return miss(host),
        },
    };
    for (at, id, data) in writes {
        let pos = [start[0] + at[0], start[1] + at[1], start[2] + at[2]];
        let Some(state) = host.block_state_id(id) else { continue };
        let _ = level.set_block(host, pos, state, update_all());
        if let Some(data) = data
            && let Some(be) = host.block_entity(level, pos)
        {
            let _ = be.merge(host, data);
        }
    }
    let built = if empty { "command.mekanism.build.built.empty" } else { "command.mekanism.build.built" };
    let text = colored(Text::translate(built, vec![colored(Text::translate(*key, vec![]), INDIGO)]), GRAY);
    let _ = host.commands().feedback_broadcast(text);
}

/// Whether a block id is Mekanism's (`isMekanismBlock`: the namespace starts with `mekanism`).
pub fn is_mekanism(id: &str) -> bool {
    id.split_once(':').is_some_and(|(ns, _)| ns.starts_with("mekanism"))
}

/// `/mek build remove`: every Mekanism block joined to the one looked at goes, without drops.
pub fn remove(host: &mut dyn ServerHost, c: &CommandInvocation) {
    let Some((level, hit)) = looked_at(host, c) else { return miss(host) };
    let id_at = |host: &dyn mod_api::Host, p: [i32; 3]| level.block_state(host, p).map(|s| s.block().id(host));
    if !id_at(&*host, hit).is_some_and(|id| is_mekanism(&id)) {
        return miss(host);
    }
    let flags = update_all() | BlockUpdateFlags::SUPPRESS_DROPS | BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
    let air = host.block_state_id(AIR);
    let water = host.block_state_id("minecraft:water");
    let mut seen = std::collections::HashSet::from([hit]);
    let mut open = std::collections::VecDeque::from([hit]);
    while let Some(p) = open.pop_front() {
        if !id_at(&*host, p).is_some_and(|id| is_mekanism(&id)) {
            continue;
        }
        let wet = level.block_property(&*host, p, "waterlogged").as_deref() == Some("true");
        if let Some(state) = if wet { water } else { air } {
            let _ = level.set_block(host, p, state, flags);
        }
        for d in mod_api::Direction::ALL {
            let q = crate::transfer::offset(p, d);
            if seen.insert(q) {
                open.push_back(q);
            }
        }
    }
    let _ = host.commands().feedback_broadcast(colored(Text::translate("command.mekanism.build.removed", vec![]), GRAY));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// The final block at each offset.
    fn result(name: &str, empty: bool) -> HashMap<[i32; 3], &'static str> {
        plan(name, empty).unwrap().into_iter().map(|(at, id, _)| (at, id)).collect()
    }

    #[test]
    fn every_structure_has_a_plan_inside_its_box() {
        for (name, _) in STRUCTURES {
            for empty in [false, true] {
                let r = result(name, empty);
                assert!(!r.is_empty(), "{name}");
                assert!(r.keys().all(|p| p.iter().all(|v| (0..MAX_SIZE).contains(v))), "{name} stays in its box");
            }
        }
        assert!(plan("castle", false).is_none());
    }

    #[test]
    fn the_boiler_matches_boiler_builder() {
        let r = result("boiler", false);
        assert_eq!(r[&[0, 0, 0]], "mekanism:boiler_casing");
        assert_eq!(r[&[5, 0, 5]], "mekanism:boiler_casing", "floor");
        assert_eq!(r[&[5, 17, 5]], GLASS, "roof");
        assert_eq!(r[&[0, 5, 5]], GLASS, "wall");
        assert_eq!(r[&[5, 1, 5]], "mekanism:superheating_element");
        assert_eq!(r[&[5, 15, 5]], "mekanism:pressure_disperser");
        assert_eq!(r[&[5, 16, 5]], AIR);
        assert_eq!(result("boiler", true)[&[5, 1, 5]], AIR);
        assert_eq!(r.len(), 18 * 18 * 18);
    }

    #[test]
    fn turbines_have_a_rotor_column_with_blades_and_coils() {
        let w = plan("turbine", false).unwrap();
        let rotors: Vec<&Write> = w.iter().filter(|(_, id, _)| *id == "mekanismgenerators:turbine_rotor").collect();
        assert_eq!(rotors.len(), 14);
        assert!(rotors.iter().all(|(at, _, d)| at[0] == 8 && at[2] == 8 && d.as_ref().and_then(|d| d.get(&"blades".into())) == Some(&Tag::Int(2))));
        let r = result("turbine", false);
        assert_eq!(r[&[8, 15, 8]], "mekanismgenerators:rotational_complex");
        assert_eq!(r[&[1, 15, 1]], "mekanism:pressure_disperser");
        assert_eq!(r[&[0, 15, 5]], "mekanismgenerators:turbine_vent", "the top three wall rows are vents");
        assert_eq!(r[&[0, 14, 5]], GLASS);
        assert_eq!(r[&[5, 17, 5]], "mekanismgenerators:turbine_vent", "roof");
        // Coils: radius 17 / 2 / 2 = 4 round the middle, x and z from 5 to 11.
        assert_eq!(r[&[5, 16, 5]], "mekanismgenerators:electromagnetic_coil");
        assert_eq!(r[&[11, 16, 11]], "mekanismgenerators:electromagnetic_coil");
        assert_eq!(r[&[12, 16, 12]], "mekanismgenerators:saturating_condenser");
        let mini = result("turbine-mini", false);
        assert_eq!(mini[&[2, 1, 2]], "mekanismgenerators:turbine_rotor");
        assert_eq!(mini[&[2, 2, 2]], "mekanismgenerators:rotational_complex");
        assert_eq!(mini[&[2, 3, 2]], "mekanismgenerators:electromagnetic_coil");
        assert_eq!(mini[&[1, 3, 1]], "mekanismgenerators:saturating_condenser");
    }

    #[test]
    fn sps_fusion_fission_evaporation_and_matrix() {
        let sps = result("sps", false);
        assert!(!sps.contains_key(&[0, 0, 0]), "the SPS frame skips its corners");
        assert_eq!(sps[&[2, 0, 0]], "mekanism:sps_casing");
        assert_eq!(sps[&[3, 3, 3]], AIR);
        let fusion = result("fusion", false);
        assert_eq!(fusion[&[2, 4, 2]], "mekanismgenerators:fusion_reactor_controller");
        assert!(!fusion.contains_key(&[0, 0, 0]) && !fusion.contains_key(&[1, 0, 0]));
        let fission = result("fission", false);
        assert_eq!(fission[&[1, 1, 1]], "mekanismgenerators:fission_fuel_assembly");
        assert_eq!(fission[&[1, 15, 1]], "mekanismgenerators:fission_fuel_assembly");
        assert_eq!(fission[&[1, 16, 1]], "mekanismgenerators:control_rod_assembly");
        assert_eq!(fission[&[1, 5, 2]], AIR);
        assert_eq!(fission[&[0, 5, 5]], "mekanismgenerators:reactor_glass");
        let evap = result("evaporation", false);
        assert_eq!(evap[&[1, 1, 0]], "mekanism:thermal_evaporation_controller");
        assert_eq!(evap[&[1, 17, 1]], AIR, "open top");
        let matrix = result("matrix", false);
        assert_eq!(matrix[&[5, 15, 5]], "mekanism:ultimate_induction_cell");
        assert_eq!(matrix[&[5, 16, 5]], "mekanism:ultimate_induction_provider");
        assert_eq!(matrix[&[5, 17, 5]], GLASS, "the roof stays glass");
        assert!(is_mekanism("mekanismgenerators:turbine_casing") && !is_mekanism("minecraft:stone"));
    }
}
