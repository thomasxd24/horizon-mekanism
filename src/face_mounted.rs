//! Blocks that hang on the face behind them: glow panels (`BlockGlowPanel`) and the industrial
//! alarm (`BlockIndustrialAlarm`). Both can only be placed where the block they hang on covers
//! their foot (`canSurvive`), and break with their drops once that block no longer does
//! (`updateShape`).
//!
//! Adapted: the support shape (`getBlockSupportShape`) is the collision shape with vanilla's
//! exceptions: leaves support nothing, and a face the engine calls sturdy (soul sand, mud) always
//! supports.

use mod_api::{BlockFace, BlockState, CanSurviveEvent, Direction, LevelHost, LevelTicksHost, SupportType, UpdateShapeEvent};

/// `BlockGlowPanel.MIN_SHAPES`: the foot spans 4 to 12 sixteenths.
const PANEL_FOOT: [f64; 2] = [4.0 / 16.0, 12.0 / 16.0];
/// `BlockIndustrialAlarm.MIN_SHAPES`: 5 to 11 sixteenths.
const ALARM_FOOT: [f64; 2] = [5.0 / 16.0, 11.0 / 16.0];

/// A block hanging on the block behind its `facing`; `foot` is the square it needs there.
struct FaceMounted {
    foot: [f64; 2],
}

fn block_face(side: Direction) -> BlockFace {
    match side {
        Direction::Down => BlockFace::Down,
        Direction::Up => BlockFace::Up,
        Direction::North => BlockFace::North,
        Direction::South => BlockFace::South,
        Direction::West => BlockFace::West,
        Direction::East => BlockFace::East,
    }
}

fn direction(name: &str) -> Option<Direction> {
    Some(match name {
        "down" => Direction::Down,
        "up" => Direction::Up,
        "north" => Direction::North,
        "south" => Direction::South,
        "west" => Direction::West,
        "east" => Direction::East,
        _ => return None,
    })
}

/// Whether the face of `boxes` towards `side` covers the square `foot` at its centre
/// (`Shapes.joinIsNotEmpty(face, foot, ONLY_SECOND)` is false).
pub fn covers(boxes: &[[f64; 6]], side: [i32; 3], foot: [f64; 2]) -> bool {
    const EPS: f64 = 1.0e-7;
    let Some(axis) = side.iter().position(|n| *n != 0) else { return false };
    let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
    let on_face: Vec<[f64; 4]> = boxes
        .iter()
        .filter(|x| if side[axis] > 0 { x[axis + 3] >= 1.0 - EPS } else { x[axis] <= EPS })
        .map(|x| [x[a], x[a + 3], x[b], x[b + 3]])
        .collect();
    // Cut the foot along every box edge; each piece must lie under some box.
    let cuts = |lo: usize| {
        let mut v = foot.to_vec();
        v.extend(on_face.iter().flat_map(|r| [r[lo], r[lo + 1]]).filter(|c| *c > foot[0] && *c < foot[1]));
        v.sort_by(f64::total_cmp);
        v
    };
    let (ca, cb) = (cuts(0), cuts(2));
    ca.windows(2).filter(|w| w[1] - w[0] > EPS).all(|wa| {
        let u = (wa[0] + wa[1]) / 2.0;
        cb.windows(2).filter(|w| w[1] - w[0] > EPS).all(|wb| {
            let v = (wb[0] + wb[1]) / 2.0;
            on_face.iter().any(|r| r[0] <= u && u <= r[1] && r[2] <= v && v <= r[3])
        })
    })
}

impl FaceMounted {
    /// `canSurvive`; None when the level can't tell (an unloaded neighbour), which keeps the block.
    fn survives(&self, level: &dyn LevelHost, pos: [i32; 3], state: BlockState) -> Option<bool> {
        let side = direction(level.state_property(state, "facing")?)?;
        let n = side.normal();
        let on = [pos[0] - n[0], pos[1] - n[1], pos[2] - n[2]];
        let block = level.block_state(on)?.block();
        if side == Direction::Down && level.block_in_tag(block, "minecraft:unstable_bottom_center") == Some(true) {
            return Some(false);
        }
        if level.face_sturdy(on, block_face(side), SupportType::Full)? {
            return Some(true);
        }
        if level.block_in_tag(block, "minecraft:leaves") == Some(true) {
            return Some(false);
        }
        Some(covers(&level.collision_shape(on)?, n, self.foot))
    }
}

#[mod_api::horizon_part]
impl mod_api::BlockPart for FaceMounted {
    fn can_survive(&self, level: &dyn LevelHost, event: &mut CanSurviveEvent) -> Option<bool> {
        self.survives(level, [event.pos.x, event.pos.y, event.pos.z], event.state)
    }

    fn update_shape(&self, level: &mut dyn LevelTicksHost, event: &mut UpdateShapeEvent) -> Option<BlockState> {
        let side = direction(level.state_property(event.state, "facing")?)?;
        if event.direction != side.opposite() || self.survives(&*level, [event.pos.x, event.pos.y, event.pos.z], event.state) != Some(false) {
            return None;
        }
        crate::fluid_log::left_by(&*level, event.state)
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    for (colour, _) in crate::transporters::COLORS {
        let key = r.block_key(&format!("mekanismadditions:{colour}_glow_panel"));
        crate::own_block_part(r, key, FaceMounted { foot: PANEL_FOOT });
    }
    let key = r.block_key("mekanism:industrial_alarm");
    crate::own_block_part(r, key, FaceMounted { foot: ALARM_FOOT });
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: [i32; 3] = [0, 1, 0];
    const DOWN: [i32; 3] = [0, -1, 0];
    const EAST: [i32; 3] = [1, 0, 0];

    fn px(b: [i32; 6]) -> [f64; 6] {
        b.map(|v| f64::from(v) / 16.0)
    }

    #[test]
    fn a_fence_post_is_too_thin_for_a_panel_and_a_wall_post_is_not() {
        let fence = [px([6, 0, 6, 10, 16, 10])];
        let wall = [px([4, 0, 4, 12, 16, 12])];
        assert!(!covers(&fence, UP, PANEL_FOOT) && !covers(&fence, UP, ALARM_FOOT));
        assert!(covers(&wall, UP, PANEL_FOOT) && covers(&wall, UP, ALARM_FOOT));
        // Its sides stand back from the block's faces.
        assert!(!covers(&wall, EAST, PANEL_FOOT));
    }

    #[test]
    fn a_bottom_slab_holds_a_panel_below_it_only() {
        let slab = [px([0, 0, 0, 16, 8, 16])];
        assert!(covers(&slab, DOWN, PANEL_FOOT));
        assert!(!covers(&slab, UP, PANEL_FOOT));
        assert!(!covers(&slab, EAST, PANEL_FOOT));
        assert!(!covers(&[], UP, PANEL_FOOT));
    }

    #[test]
    fn boxes_side_by_side_cover_together() {
        // A stair seen from its half-filled side: the lower slab and the upper half behind it.
        let stair = [px([0, 0, 0, 16, 8, 16]), px([0, 8, 0, 16, 16, 8])];
        assert!(!covers(&stair, EAST, PANEL_FOOT));
        assert!(covers(&stair, [0, 0, -1], PANEL_FOOT));
        let halves = [px([0, 0, 0, 16, 16, 8]), px([0, 0, 8, 16, 16, 16])];
        assert!(covers(&halves, EAST, PANEL_FOOT));
    }
}
