# mod API: variable-size cuboid multiblock patterns

## Need

`mod_api::Pattern` matches fixed shapes. Most tech-mod multiblocks are hollow cuboids that the player sizes freely, within limits. Examples are Mekanism's dynamic tank, induction matrix, boiler, turbine, fission and fusion reactors, SPS and thermal evaporation (3×3×3 up to 18×18×18). Each has frame, face and interior rules and special blocks (valves, ports, controllers) on its faces.

A mod can walk the frame itself with `LevelRef::block`. A shared helper would avoid duplicating that, and would let the engine read only loaded chunks and cap the work per tick.

## Sketch

```rust
let spec = CuboidPattern {
    min: [3, 3, 3], max: [18, 18, 18],
    frame: CellMatcher::Tag("mekanism:dynamic_tank_casing".into()),
    faces: CellMatcher::Tag("mekanism:dynamic_tank_faces".into()), // casing, valves, glass
    interior: CellMatcher::Air,
};
// Grows from `origin` (a casing block) to find the largest matching cuboid.
let found: Option<CuboidMatch> = spec.find_level(level, host, origin);
found.map(|m| (m.min(), m.max(), m.positions("valve")));
```
