Title: `mod API: the particles of a block being dug`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 0342a42bd8.

**What is missing.** Vanilla's `ClientLevel.addBreakingBlockEffect(pos, side)` spawns the small slow chips of a block being mined, on the face that is hit. The API has block particles by `ParticleOptions::Block`, always at full size and speed; `ParticleOptions` has no scale or power.

**What the mod does with it.** A laser digging a block sends out these chips every tick (`TileEntityBasicLaser.java:327`, `PacketHitBlockEffect`).

**Counterpart.** NeoForge: `ClientLevel.addBreakingBlockEffects(pos, direction, playSound)`.

**Sketch.**

```rust
/// Side: client. `ClientLevel.addBreakingBlockEffect`.
fn breaking_block_effect(&mut self, pos: [i32; 3], face: BlockFace);
```
