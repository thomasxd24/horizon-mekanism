Title: `mod API: change an active effect's duration`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 0342a42bd8.

**What is missing.** `living_add_effect` follows `MobEffectInstance.update`, which never shortens an effect, and `living_remove_effect` drops the weaker, longer effects hidden under it. No call sets an active instance's duration.

**What the mod does with it.** The inhalation purification unit makes harmful effects run out ten times as fast (`ModuleInhalationPurificationUnit`, `MekanismUtils.speedUpEffectSafely`: `effect.tick` nine more times).

**Counterpart.** Vanilla: `MobEffectInstance.tickDownDuration`, `tickServer`; mods call them on the instance `getActiveEffects` returns.

**Sketch.**

```rust
/// Side: server. Runs `ticks` off the active effect at once, hidden effects included.
fn living_age_effect(&mut self, living: LivingRef, effect: EffectKey, ticks: i32) -> bool;
```
