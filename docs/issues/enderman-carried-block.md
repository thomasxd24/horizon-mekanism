Title: `mod API: hide or move the block an enderman carries`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 0342a42bd8.

**What is missing.** The block an enderman carries is drawn straight from the mob's transform (`crates/horizon-client/src/game/mobs/mob_blocks.rs`). It is no stock layer a mod can hide (`stock_layer_mask.rs` has none for endermen), and no client call reads which block is carried.

**What the mod does with it.** Additions' baby enderman carries a full-size block (`BabyEndermanCarriedBlockLayer`: half a block wide, a little lower and further forward), where the game draws a baby at half scale and its block with it.

**Counterpart.** NeoForge: `CarriedBlockLayer` is a render layer; a renderer leaves it out and adds its own, with `EndermanRenderState.carriedBlock`.

**Sketch.**

```rust
// A stock layer mods may hide per entity type
StockLayer::EndermanCarriedBlock
/// Side: client. EnderMan.getCarriedBlock.
fn enderman_carried_block(&self, entity: EntityRef) -> Option<BlockState>;
```
