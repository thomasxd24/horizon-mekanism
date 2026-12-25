Title: `mod API: a drop of a recipe viewer's dragged ingredient on another mod's screen`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 100b25a290.

**What is missing.** A recipe viewer's mod and a mod with ghost slots can't meet. The viewer knows which ingredient is dragged, the screen's mod knows which of its rectangles takes one, and nothing carries either to the other: `panel_event` reports clicks on the game's own item panel only (`Clicked`, `Search`, `Key`), and viewers that draw their own list (both JEI ports on the registry) keep their drag to themselves. `menu_transfer` solves the same meeting for the "+" button.

**What the mod does with it.** Mekanism's filter windows (logistical sorter, digital miner, QIO importer and exporter, oredictionificator), the QIO redstone adapter and the formulaic assemblicator let the player drag an item from the viewer's list onto their ghost slot (`IRecipeViewerGhostTarget`, `GuiMekanism.getGhostTargets` through JEI's `IGhostIngredientHandler`).

**Counterpart.** None in NeoForge: JEI `IGhostIngredientHandler`, EMI `EmiDragDropHandler`, REI `DraggableStackVisitor`.

**Sketch.**

```rust
// Client. The open screen's mod answers where a dragged ingredient may be dropped (GUI pixels) ...
fn screen_ingredient_targets(&self, host: &dyn ClientHost, event: &mut IngredientTargetsEvent<'_>) -> Vec<[f32; 4]>;
// ... and hears the drop. A viewer asks and tells through the host:
fn ingredient_targets(&self, stack: &Stack) -> Vec<[f32; 4]>;
fn drop_ingredient(&mut self, stack: &Stack, at: [f32; 2]) -> bool;
```
