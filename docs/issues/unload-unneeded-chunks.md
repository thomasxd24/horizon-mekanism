Title: `mod API: unload a level's chunks that no ticket holds, now (ServerChunkCache.tick)`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK c666da0 (Nightly 2026-12-20).

**What is missing.** A mod can list a level's loaded chunks (`LevelRef::loaded_chunks`) and add or remove its own tickets, but it can't ask the server to drop the chunks nothing holds any more right away; they go on the server's own schedule.

**What the mod does with it.** Mekanism's debug command `/mek chunk flush` counts the loaded chunks, runs the chunk cache's tick so every chunk with no ticket unloads, and reports how many went (`ChunkCommand.FlushCommand`, message `command.mekanism.chunk.flush`). Together with `/mek chunk watch` it is how chunk-loader problems are debugged.

**Counterpart.** Vanilla: `ServerChunkCache.tick(BooleanSupplier hasTimeLeft, boolean tickChunks)` with `() -> true` and `false`, then `getLoadedChunksCount()`.

**Sketch.**

```rust
// LevelRef, server: unloads the chunks no ticket holds now; how many went. None on a client
// or for a stale handle.
fn unload_unneeded_chunks(self, host: &mut dyn ServerHost) -> Option<u32>;
```
