Title: `mod API: a block entity puts components on the item it drops (collectImplicitComponents)`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 7ec3f5b and main 738a2172.

**What is missing.** No `BlockEntityPart` hook lets a block entity add data components to the item it becomes when its block is destroyed. `ItemPart::on_block_placed_by` already covers the way back (placed stack → block entity).

**What the mod does with it.** Mekanism's bins, energy cubes, and fluid and chemical tanks keep what they hold when broken:
- the dropped item carries the contents (`mekanism:items`, `mekanism:energy`, `mekanism:fluids`, `mekanism:chemicals`);
- the placed block takes them back;
- machines keep their security and side configuration the same way.

The port saves a bin's contents from `Hooks::break_block` and `Hooks::explosion_detonate`, then patches the drop in `Hooks::loot_drops` by position. A block destroyed any other way drops an empty item and the contents are lost:
- `/setblock ... destroy`;
- a piston;
- another mod.

Ctrl pick-block in creative also gives an empty bin.

**Counterpart.** Vanilla `BlockEntity.collectImplicitComponents` and `applyImplicitComponents`, with the loot function `minecraft:copy_components` (`source: block_entity`). NeoForge and Fabric use the same vanilla methods.

**Sketch.**

```rust
// BlockEntityPart
/// Components this block entity puts on the item it becomes: its drop (read by
/// `copy_components` with `source: block_entity`) and a creative pick-block with data.
fn collect_components(&self, host: &dyn Host, event: &mut CollectComponentsEvent<'_>) {}

pub struct CollectComponentsEvent<'a> {
    pub pos: [i32; 3],
    pub entity: &'a BlockEntityFields,
    /// Components to add, by id (`mekanism:items` → value).
    pub components: &'a mut Compound,
}
```
