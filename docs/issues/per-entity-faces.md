# mod API: per-block-entity container faces and energy sides

## Need

`ModContainer` (faces, inputs, outputs) and `ModEnergyBuffer` (capacity, insert and extract faces) are declared once per block. Tech mods let the player configure each face of each machine. Mekanism's side configuration sets every face to input, output, energy, chemical, or nothing, and the result differs from one block entity to the next. Energy upgrades also change a machine's capacity per entity.

A mod can register its own `ITEMS` and `ENERGY` providers to answer other mods. Vanilla hoppers and droppers, though, still read the static `faces`, so the configuration can't reach them.

## Sketch

Let the block entity answer, and fall back to the declaration:

```rust
// BlockEntityPart
fn container_faces(&self, host: &dyn Host, event: &mut ContainerFacesEvent<'_>) {
    // event.entity: the block entity's fields; event.side: Direction
    // event.slots: &mut Vec<usize>, pre-filled from ModContainer.faces[side]
    // event.can_insert / can_extract: per slot, pre-filled from inputs/outputs
}
fn energy_sides(&self, host: &dyn Host, event: &mut EnergySidesEvent<'_>) {
    // event.capacity: &mut i64, event.insert: &mut bool, event.extract: &mut bool for event.side
}
```

Or a lighter option: let `ModContainer.faces` be read from a named compound in the entity's saved data (`"horizon:faces": [[...], ...]`) when it's there.
