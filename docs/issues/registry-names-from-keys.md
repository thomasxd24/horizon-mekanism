Title: `mod API: a fluid's, item's or block's registry name from its key`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 7ec3f5b and main 738a2172.

**What is missing.** A mod can turn a name into a key (`host.fluid_key("minecraft:lava")`, `Registrar::item_key`), but has no call to turn a key back into its name. The SDK can already do it, but none of these is public to mods:
- `KeysBackend::fluid_key_id` and `item_key_id` (`src/host/keys.rs`);
- `registry_keys::fluid_id` and `item_id` (`pub(crate) mod registry_keys`).

**What the mod does with it.** Mekanism's electric pump:
1. reads `LevelRef::fluid_state(pos)`, which gives a `FluidKey`;
2. keeps its tank by fluid name, as the saved `fluids` list does.

Without the name, the port can only pump fluids from a list of names it resolves at registration (vanilla and Mekanism's own), so another mod's fluid can't be pumped. Mekanism's filters (digital miner, QIO, logistical sorter) and configuration cards need the same for items and blocks.

**Counterpart.** `BuiltInRegistries.FLUID.getKey(fluid)` and `BuiltInRegistries.ITEM.getKey(item)`, available to NeoForge and Fabric mods alike.

**Sketch.**

```rust
// Host, both sides
fn fluid_name(&self, key: FluidKey) -> Option<String>;
fn item_name(&self, key: ItemKey) -> Option<String>;
fn block_name(&self, key: BlockKey) -> Option<String>;
```

Or make `fluid_id`, `item_id` and `block_id` in `registry_keys` public, returning `Option<&'static str>` as they do now.
