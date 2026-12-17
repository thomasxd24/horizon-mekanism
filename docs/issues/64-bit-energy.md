# mod API: 64-bit energy amounts (EnergyHandler, ModEnergyBuffer)

## Need

`EnergyHandler::amount/capacity/insert/extract` use `u32` and `ModEnergyBuffer` uses `i32`. Tech mods store and move far more energy than that. Mekanism's induction matrix holds up to `Long.MAX_VALUE` joules, its creative cube is infinite, and high-tier cables and fusion reactors move more than 2.1 GJ per tick. NeoForge 26.3's `EnergyHandler` counts in `long` for the same reason.

The Mekanism port (github.com/thomasxd24/horizon-mekanism) clamps every buffer to `i32::MAX`. That breaks the induction matrix and the creative cube, and it caps cable throughput.

## Sketch

Widen the API types (a breaking change, best done before 1.0):

```rust
pub trait EnergyHandler {
    fn amount(&self, host: &mut dyn ServerHost) -> u64;
    fn capacity(&self, host: &mut dyn ServerHost) -> u64;
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u64) -> u64;
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u64) -> u64;
}
pub struct ModEnergyBuffer { pub capacity: u64, pub max_insert: u64, pub max_extract: u64, .. }
// The saved `energy` field becomes a Long (Int still read for old saves).
pub fn move_energy(host, from, to, max: u64, tx) -> Result<u64, Overanswered>;
```

Alternatively, keep `ENERGY` as it is and add `ENERGY_LONG` with an adapter that clamps between the two.
