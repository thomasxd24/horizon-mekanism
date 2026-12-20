Title: `mod API: apply lightning's effect to one entity without a bolt (Entity.thunderHit)`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK c666da0 (Nightly 2026-12-20).

**What is missing.** A mod can strike lightning (`LevelRef::strike_lightning(host, at, visual_only)`), but not give one entity a bolt's effect on its own. A real bolt sets fire, deals its damage and hits every entity in its box; a visual-only bolt hits nothing, so nothing converts.

**What the mod does with it.** Mekanism's supercritical phase shifter hurts what is inside it while it runs; a pig, mooshroom, villager or creeper that lives through that is converted as if struck (zombified piglin, brown mooshroom, witch, charged creeper) by a visual-only, zero-damage `LightningBolt` passed to `entity.thunderHit(level, bolt)`, after `EventHooks.onEntityStruckByLightning`, and its fire ticks are put back so it doesn't burn (`SPSMultiblockData.kill`). It drives four hidden challenge advancements.

The port strikes a real bolt at the entity instead: the conversion happens, but the entity and anything near it also take the bolt's damage and fire.

**Counterpart.** Vanilla: `Entity.thunderHit(ServerLevel, LightningBolt)`, overridden by `Pig`, `MushroomCow`, `Villager`, `Creeper`, `CopperGolem`; NeoForge fires `EntityStruckByLightningEvent` first.

**Sketch.**

```rust
// EntityRef, server: thunderHit with a harmless, visual-only bolt at the entity; true when the
// entity_struck_by_lightning hook didn't cancel it. `burn`: keep the bolt's fire ticks.
fn thunder_hit(self, host: &mut dyn ServerHost, burn: bool) -> Option<bool>;
```
