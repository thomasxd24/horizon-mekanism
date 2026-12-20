Title: `mod API: read a mod block entity from analog_output (comparator output from its contents)`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK c666da0 (Nightly 2026-12-20).

**What is missing.** `analog_output` gets a `&dyn LevelHost`, the block's `pos` and `state`. A block whose comparator level comes from its block entity's contents has no way to read them there: `LevelHost::block_entity_data` takes a `BlockEntityRef`, and nothing on `LevelHost` turns a position into one.

**What the mod does with it.** Mekanism gives a comparator level to energy cubes (stored / capacity), chemical and fluid tanks, bins, the waste barrel, every machine and factory (`IComparatorSupport.getRedstoneLevel`), all from block entity data the mod keeps in `ModBlockEntity.nbt`. `block_container` covers vanilla's item calculation, but not energy, tanks, or a bin's count past its slots.

The port works around it: each block's server tick works out its level, stores it in a static map by dimension and position, calls `update_neighbors(.., NeighbourUpdate::OutputSignal)` when it changes, and `analog_output` reads the map. That costs a lock per tick per block, reads 0 for a block that hasn't ticked since the world loaded, and keeps stale entries for removed blocks.

**Counterpart.** NeoForge: `Block.getAnalogOutputSignal(state, level, pos)` gets the `Level`, so `level.getBlockEntity(pos)` reads the tile (Mekanism's `BlockMekanism.getAnalogOutputSignal`).

**Sketch.** Either of:

```rust
// LevelHost
fn block_entity_data_at(&self, pos: [i32; 3]) -> Option<Compound>;
```

or a block entity side of the hook:

```rust
// BlockEntityPart, server
fn block_entity_analog_output(&self, level: &dyn LevelHost, event: &mut BlockEntityAnalogOutputEvent<'_>);
// event.entity: &ModBlockEntity, event.face, event.output: i32
```
