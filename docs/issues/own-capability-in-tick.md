# mod API: a block entity's own capabilities during its tick

## Need

While a block entity's `block_entity_tick` runs, the entity is out of the world. `level.capability(host, &ENERGY, event.pos, ..)` and `host.block_entity(level, event.pos)` find nothing, so code that asks every holder in a network in one pass (Mekanism's energy and chemical networks) needs a special path for "self" that edits `event.entity` directly.

## Sketch

Either answer a lookup at `event.pos` during the tick from the entity being ticked (its declared buffers over `event.entity`'s fields), or hand the tick a ready handler:

```rust
// BlockEntityTickEvent
pub fn energy(&mut self) -> Option<impl EnergyHandler + '_>; // over the entity's own `energy` field
pub fn items(&mut self) -> Option<impl ResourceHandler<ItemResource> + '_>;
```
