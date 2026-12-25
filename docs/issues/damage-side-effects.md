Title: `mod API: let a damage listener stop a hit's knock and flash`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 0342a42bd8.

**What is missing.** The damage container records `should_cause_side_effects`, but nothing reads a value a listener would set: `mobs.rs` calls `record_should_cause_side_effects(!window)` and then knocks and flashes by its own local. `set_should_cause_side_effects` does not exist.

**What the mod does with it.** A MekaSuit that takes a hit whole also takes its knock and its flash (`CommonPlayerTickHandler.onEntityAttacked`, `setShouldCauseSideEffects(false)`).

**Counterpart.** NeoForge: `DamageContainer.setShouldCauseSideEffects(boolean)`, read by `LivingEntity.hurtServer`.

**Sketch.**

```rust
// DamageContainer, in living_damage_pre
fn set_should_cause_side_effects(&mut self, on: bool);
```
