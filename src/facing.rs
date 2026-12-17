//! Which way a Mekanism block faces when placed: toward the player, as `AttributeStateFacing`
//! sets it (four ways for machines, six for energy cubes and glow panels).

use crate::generated::{ALL_FACING, HORIZONTAL_FACING};
use mod_api::{BlockState, LevelHost, Registrar, StateForPlacementEvent};

/// The horizontal direction a player looking along `yaw` faces (`Direction.fromYRot`).
pub fn horizontal_from_yaw(yaw: f32) -> &'static str {
    let quarter = ((f64::from(yaw) / 90.0 + 0.5).floor() as i64).rem_euclid(4);
    ["south", "west", "north", "east"][quarter as usize]
}

pub fn opposite(direction: &'static str) -> &'static str {
    match direction {
        "north" => "south",
        "south" => "north",
        "east" => "west",
        "west" => "east",
        "up" => "down",
        _ => "up",
    }
}

/// The six-way facing toward a player (`Direction.orderedByNearest(...)[0].getOpposite()`).
pub fn six_way(yaw: f32, pitch: f32) -> &'static str {
    if pitch > 45.0 {
        "up"
    } else if pitch < -45.0 {
        "down"
    } else {
        opposite(horizontal_from_yaw(yaw))
    }
}

struct FaceHorizontal;
#[mod_api::horizon_part]
impl mod_api::BlockPart for FaceHorizontal {
    fn state_for_placement(&self, level: &dyn LevelHost, event: &mut StateForPlacementEvent<'_>) -> Option<Option<BlockState>> {
        let facing = opposite(horizontal_from_yaw(event.context.yaw));
        level.state_with_property(event.state, "facing", facing).map(Some)
    }
}

struct FaceAll;
#[mod_api::horizon_part]
impl mod_api::BlockPart for FaceAll {
    fn state_for_placement(&self, level: &dyn LevelHost, event: &mut StateForPlacementEvent<'_>) -> Option<Option<BlockState>> {
        let facing = six_way(event.context.yaw, event.context.pitch);
        level.state_with_property(event.state, "facing", facing).map(Some)
    }
}

pub fn register(r: &mut dyn Registrar) {
    for id in HORIZONTAL_FACING {
        let key = r.block_key(id);
        r.block_part(key, FaceHorizontal);
    }
    for id in ALL_FACING {
        let key = r.block_key(id);
        r.block_part(key, FaceAll);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_maps_like_vanilla() {
        assert_eq!(horizontal_from_yaw(0.0), "south");
        assert_eq!(horizontal_from_yaw(90.0), "west");
        assert_eq!(horizontal_from_yaw(180.0), "north");
        assert_eq!(horizontal_from_yaw(-90.0), "east");
        assert_eq!(horizontal_from_yaw(-135.1), "north");
    }

    #[test]
    fn machines_face_the_placer() {
        // A player looking north places a machine whose front faces south, toward them.
        assert_eq!(opposite(horizontal_from_yaw(180.0)), "south");
        assert_eq!(six_way(0.0, 80.0), "up");
        assert_eq!(six_way(0.0, -80.0), "down");
    }
}
