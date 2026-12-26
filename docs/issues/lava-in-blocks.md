Title: `mod API: a declared block state that holds a fluid other than water`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23).

**What is missing.** A content block can declare a boolean `waterlogged` state property, and the game then does everything `SimpleWaterloggedBlock` does. The fluid of a declared state is water or nothing: `mod_content/block_rules.rs` writes `FluidKind::Water` into the rows of the wet states, `validate_waterlogged` takes no other property, and no hook answers for `BlockState.getFluidState` or `LiquidBlockContainer.canPlaceLiquid`. `bucket_empty` and `fill_bucket` could swap a state, but the fluid would not be drawn, flow, burn or give light.

**What the mod does with it.** Mekanism's machines, bounding blocks, transmitters, glow panels, personal chests and plastic fence gates hold water or lava (`IStateFluidLoggable`): placed in a source they keep it, a bucket fills or empties them, and the lava gives its light.

**Counterpart.** Java: `BlockBehaviour.getFluidState(state)`, with `BucketPickup` and `LiquidBlockContainer` on the block.

**Sketch.** An enum state property whose values name the fluid they hold, for instance `"fluid_logged": { "type": "fluid", "values": ["empty", "minecraft:water", "minecraft:lava"] }`: the same rows `waterlogged` fills, with the value's fluid, and the same bucket and placement rules for a source of any listed fluid.
