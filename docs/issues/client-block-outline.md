Title: `mod API: a block's placed outline and the high contrast outline option on the client`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 0342a42bd8.

**What is missing.** On a client `state_outline` gives the outline of a state alone; `level_block_shape`, which knows the position (block entities, shulker boxes, neighbours), answers on the server only. `ClientGuiOptions::high_contrast` is the resource pack: the option `highContrastBlockOutline`, which vanilla's own outline follows, is not exposed.

**What the mod does with it.** The Meka-Tool outlines every block its blast will take as vanilla outlines the aimed one (`RenderTickHandler.onBlockHover`, `:274-313`).

**Counterpart.** Vanilla: `BlockState.getShape(level, pos, context)`, `Options.highContrastBlockOutline()`.

**Sketch.**

```rust
/// Side: both.
fn level_block_shape(&self, level: LevelRef, state: BlockState, pos: [i32; 3], kind: BlockShapeKind) -> Option<Vec<[f64; 6]>>;
// ClientOptionsClientHost
fn high_contrast_block_outline(&self) -> bool;
```
