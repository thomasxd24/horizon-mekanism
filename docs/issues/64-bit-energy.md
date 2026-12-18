Title: `mod API: 64-bit energy amounts in EnergyHandler and ModEnergyBuffer`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 7ec3f5b and main 738a2172.

**What is missing.** `EnergyHandler::amount`, `capacity`, `insert` and `extract` (`horizon-mod-vocab/src/item/energy_capability.rs`) count in `u32`, and `ModEnergyBuffer { capacity, max_insert, max_extract }` (`src/item/containers.rs`) in `i32`. No call or buffer holds or moves more than about 2.1 billion FE at once.

**What the mod does with it.** Mekanism stores and moves energy as `long`:
- the induction matrix holds up to `Long.MAX_VALUE`;
- the creative energy cube is unlimited;
- ultimate universal cables and the fusion reactor move more than 2.1 billion FE a tick at high configurations.

The port clamps every buffer to `i32::MAX` and every transfer to `u32::MAX`. The creative cube ends up finite, and an induction matrix couldn't be ported faithfully.

**Counterpart.** NeoForge 26.3's transfer API (`EnergyHandler`) counts in `long`. Fabric's Team Reborn Energy `EnergyStorage` also uses `long`.

**Sketch.**

```rust
pub trait EnergyHandler {
    fn amount(&self, host: &mut dyn ServerHost) -> u64;
    fn capacity(&self, host: &mut dyn ServerHost) -> u64;
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u64) -> u64;
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u64) -> u64;
}
pub struct ModEnergyBuffer { pub capacity: u64, pub max_insert: u64, pub max_extract: u64, /* .. */ }
// The saved `energy` field written as a Long, still read from an Int.
```

If changing `ENERGY` breaks too much, a second capability (`ENERGY_LONG`) with a clamping adapter between the two would also work.
