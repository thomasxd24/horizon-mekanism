Title: `mod API: variable-size cuboid multiblock matching`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 7ec3f5b and main 738a2172.

**What is missing.** `mod_api::Pattern` (`horizon-mod-vocab/src/multiblock.rs`, from #22536) matches one fixed layered shape. Nothing finds a hollow cuboid whose size the player chooses.

**What the mod does with it.** Most of Mekanism's multiblocks are hollow cuboids built at any size within limits:
- the dynamic tank and the induction matrix: 3×3×3 up to 18×18×18;
- the thermoelectric boiler, industrial turbine and fission reactor;
- the fusion reactor and the SPS;
- the thermal evaporation plant: 4×4 base, up to 18 tall.

Each has rules for its frame, faces and interior, and special blocks on its faces (valves, ports, glass, a controller). Every size would need its own `Pattern`.

A mod can walk the frame itself with `LevelRef::block`; the Mekanism port does so for the dynamic tank and the induction matrix (`src/cuboid.rs`), reading up to every block of an 18×18×18 cuboid and keeping the result for a second so a pipe on a valve doesn't repeat the walk each tick. A shared matcher would read only loaded chunks, keep the work per call bounded, and spare every tech mod the same code.

**Counterpart.** None in NeoForge or Fabric. Mekanism (`MultiblockManager`, `CuboidStructureValidator`), Thermal and Immersive Engineering each carry their own.

**Sketch.** Reuses `CellMatcher`:

```rust
let spec = CuboidPattern {
    min: [3, 3, 3],
    max: [18, 18, 18],
    frame: CellMatcher::Tag("mekanism:dynamic_tank_frame".into()),
    faces: CellMatcher::Tag("mekanism:dynamic_tank_faces".into()), // casing, valves, glass
    interior: CellMatcher::Air,
};
// Grows from `origin`, a frame block, to the cuboid it belongs to.
let found: Option<CuboidMatch> = spec.find(level, host, origin);
// found.min(), found.max(), found.positions_matching(&CellMatcher::Block(valve))
```
