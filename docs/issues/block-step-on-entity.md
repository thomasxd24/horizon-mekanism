Title: `mod API: change the stepping entity's motion from block_step_on`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK c666da0 (Nightly 2026-12-20).

**What is missing.** `Hooks::block_step_on` (vanilla `Block.stepOn`) tells a mod which entity stepped on its block, but gets no host ("the simulation owns the entity during this callback"), so it can only watch. Vanilla blocks use `stepOn` to act on the entity there and then (magma blocks hurt it, redstone ore lights up, turtle eggs crack). It also runs only on the server, while vanilla calls `stepOn` on the client for the local player, whose movement the client owns.

**What the mod does with it.** Mekanism's plastic roads speed up whatever walks on them: `BlockPlasticRoad.stepOn` adds `(sin a, 0, cos a) × 1.6 × friction` to the entity's delta movement, `a` being the direction it moves in. Done on both sides, a player feels it with no lag.

The port can't do this: setting the velocity later from a server tick fights the client's own movement of players, so the roads are plain blocks for now.

**Counterpart.** Vanilla `Block.stepOn(Level, BlockPos, BlockState, Entity)`, called from `Entity.move` on whichever side moves the entity (NeoForge adds nothing).

**Sketch.**

```rust
// Both sides, as Entity.move calls it: the entity's motion this tick, which the mod may change.
pub struct BlockStepOnEvent<'a> {
    pub dimension: &'a str,
    pub entity: i32,
    pub kind: &'a str,
    pub state: BlockState,
    pub position: [i32; 3],
    pub delta_movement: &'a mut [f64; 3],
}
```
