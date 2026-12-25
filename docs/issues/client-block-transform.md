Title: `mod API: preview a tool's block transformation on the client`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 0342a42bd8.

**What is missing.** `level_block_transform` (the preview of `block_transformer` data) answers on the server only. `use_item_on_block` runs on both sides, and the client has to give the same answer to swing the arm and to keep the off hand from acting.

**What the mod does with it.** The Meka-Tool's farming and shearing units turn soil, logs and vines like the vanilla tools (`ModuleFarmingUnit`, `ModuleShearingUnit`): both sides call `getToolModifiedState`.

**Counterpart.** NeoForge: `BlockState.getToolModifiedState(context, ability, simulate)`, on both sides.

**Sketch.**

```rust
/// Side: both. On a client, from the block transformers the server synced; no loot rolled.
fn level_block_transform(&self, level: LevelRef, pos: [i32; 3], ...) -> Option<BlockTransformPreview>;
```
