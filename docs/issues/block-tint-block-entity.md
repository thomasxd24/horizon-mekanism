Title: `mod API: block tint sources that read the block entity (colorInWorld with getBlockEntity)`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK c666da0 (Nightly 2026-12-20).

**What is missing.** A `BlockTintSource`'s `color_in_world(state, metadata, level, pos)` gets a `BlockAndTintGetter` over the section and its neighbours with block and fluid states, light and biome colours, but no block entities (the `register_block_tint_sources` notes say so). Vanilla's `BlockAndTintGetter` is a `BlockGetter`, so `colorInWorld` may call `level.getBlockEntity(pos)`, and NeoForge mods do.

**What the mod does with it.** Mekanism's QIO blocks (drive array, dashboard, importer, exporter, redstone adapter) tint their frame with their frequency's colour: `QIOBlockTintSource.colorInWorld` reads `TileEntityQIOComponent.getColor()` from the block entity at `pos`. The colour lives only in the block entity (it follows the frequency, which players recolour from a screen), so a block state property can't carry it without one state per colour on every QIO block.

**Counterpart.** `BlockTintSource.colorInWorld(BlockState, BlockAndTintGetter, BlockPos)` with `BlockGetter.getBlockEntity(BlockPos)` on the chunk render region (`RenderSectionRegion`), which copies the section's block entities for the mesher.

**Sketch.** A read-only view of a mod block entity's client NBT (what `block_entity_update_tag` sent) on the tint getter, e.g. `level.block_entity_nbt(pos) -> Option<&Compound>`, and a re-mesh of the section when that block entity's client data changes (as vanilla re-renders on `sendBlockUpdated`).
