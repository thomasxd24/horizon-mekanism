//! Water held by blocks (`IStateFluidLoggable`, `BlockStateHelper.FLUID_LOGGED`): machines with a
//! model of their own, bounding blocks, transmitters, glow panels, personal chests, plastic fence
//! gates and obsidian TNT keep the water they are placed in, and a bucket fills or empties them.
//!
//! The state is Horizon's `waterlogged`, given by tools/convert.py (`water_holders`), and the game
//! does the buckets and the flow. Here is what it leaves to the mod: a state the mod chooses itself
//! (a block's facing, a bounding block, the next tier) keeps the water that was there.
//!
//! Mekanism's blocks also hold lava. Horizon has no state for that (docs/API_GAPS.md).

use mod_api::{BlockState, Host, LevelHost, LevelRef};

const WET: &str = "waterlogged";

/// `BlockStateHelper.getStateForPlacement`: `state`, about to stand at `pos`, with the water source
/// there. A block that holds none stays as it is.
pub fn placed(level: &dyn LevelHost, state: BlockState, pos: [i32; 3]) -> BlockState {
    if level.state_property(state, WET).is_none() {
        return state;
    }
    let Some(wet) = level.state_with_property(state, WET, "true") else { return state };
    let there = level.fluid_state(pos);
    if there.is_some() && there == level.state_fluid_state(wet) { wet } else { state }
}

/// What a block with `state` leaves behind when it goes (`FluidState.createLegacyBlock`).
pub fn left_by(level: &dyn LevelHost, state: BlockState) -> Option<BlockState> {
    let wet = level.state_property(state, WET) == Some("true");
    level.block_state_id(if wet { "minecraft:water" } else { "minecraft:air" })
}

/// `BlockStateHelper.copyStateData`: the state of `block` that takes the place of the one at `pos`,
/// facing the same way and with its water.
pub fn replacing(host: &dyn Host, level: LevelRef, pos: [i32; 3], block: &str) -> Option<BlockState> {
    let facing = level.block_property(host, pos, "facing").map(|f| format!("facing={f}"));
    let wet = level.block_property(host, pos, WET).filter(|w| w == "true").map(|w| format!("{WET}={w}"));
    let state = |properties: &[&Option<String>]| {
        let listed: Vec<&str> = properties.iter().filter_map(|p| p.as_deref()).collect();
        host.block_state_id(&if listed.is_empty() { block.to_owned() } else { format!("{block}[{}]", listed.join(",")) })
    };
    // The other block may hold no water.
    state(&[&facing, &wet]).or_else(|| state(&[&facing]))
}
