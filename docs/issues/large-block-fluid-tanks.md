Title: `mod API: block fluid tanks over 1,000,000 mB`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 0342a42bd8.

**What is missing.** `native_hooks/shared.rs` `native_fluid_tables` clamps each tank a block declares to `1..=1_000_000`, and fluid amounts are `i32`. A larger tank is cut without a message.

**What the mod does with it.** Tier capacities are settings (`TierConfig`): a server may give fluid tanks and pipes any size up to 2^31-1 mB.

**Counterpart.** NeoForge: `ResourceHandler<FluidResource>.getCapacityAsLong`.

**Sketch.**

```rust
// Registrar::block_fluids: accept capacities up to i32::MAX, or refuse with an error instead of cutting
```
