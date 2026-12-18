Title: `mod API: 64-bit energy amounts in EnergyHandler and ModEnergyBuffer`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 7ec3f5b and main 738a2172.

**What is missing.** `EnergyHandler::amount` and `capacity` (`horizon-mod-vocab/src/item/energy_capability.rs`) report `u32`, and `ModEnergyBuffer { capacity, .. }` (`src/item/containers.rs`) holds `i32`. A block can't report or store more than about 4.3 billion (handler) or 2.1 billion (buffer) units.

**What the mod does with it.** Mekanism stores energy as `long`:
- an induction matrix holds up to 4 TJ per ultimate cell, with no cap on the sum;
- the creative energy cube holds `Long.MAX_VALUE`.

The port keeps the matrix's count itself, as a `Long` in its block entity, but its ports can only report `min(stored, u32::MAX)`. Cables, gauges and other mods then see a full 4.3 GJ matrix as nearly full or empty when it holds terajoules. The creative cube's buffer is clamped to `i32::MAX`.

**Counterpart.** NeoForge 26.3's transfer API (`net.neoforged.neoforge.transfer.energy.EnergyHandler`) reports `getAmountAsLong()` and `getCapacityAsLong()` as `long` and moves `int` per `insert` / `extract` call. Mekanism implements exactly that (`common/capabilities/proxy/ProxyEnergyHandler.java:25-49`). Horizon's `u32` transfers already cover the per-call part.

**Sketch.**

```rust
pub trait EnergyHandler {
    fn amount(&self, host: &mut dyn ServerHost) -> u64;
    fn capacity(&self, host: &mut dyn ServerHost) -> u64;
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u32) -> u32;
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u32) -> u32;
}
pub struct ModEnergyBuffer { pub capacity: u64, /* max_insert, max_extract stay per call */ .. }
// The saved `energy` field written as a Long, still read from an Int.
```

If widening `amount` and `capacity` breaks too much, `amount_u64` / `capacity_u64` default methods that fall back to the `u32` ones would also work.
