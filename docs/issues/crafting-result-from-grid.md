Title: `mod API: compute a crafting recipe's result from the grid (assemble), and special crafting recipe types`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK c666da0 (Nightly 2026-12-20).

**What is missing.** A mod can't make a crafting recipe's result depend on the stacks in the grid. Vanilla does this through `CraftingRecipe.assemble(CraftingInput)` (overridden by `ShapedRecipe` subclasses) and through special recipe types (`CustomRecipe`: `matches` plus `assemble`, e.g. `minecraft:crafting_special_bookcloning`). In the SDK:

- `prepare_item_craft` tells the player and the crafting table's position but not the grid, and its dispatch returns early when the game already made a result (`if result.is_some() { return; }`), so it can only fill an empty result, not change one.
- `item_crafted` sees the grid (`inputs`) and the taken stack, but only after the take, and can't change what was taken.
- `crafting_recipe_choice` sees the grid but only picks among matching recipes.
- `player_container_menu` refuses crafting tables, so the grid can't be read from the menu either.
- There is no recipe serializer or recipe type a mod can register with its own `matches` / `assemble`.

**What the mod does with it.**

- Mekanism's `mekanism:mek_data` shaped recipes (86 recipes: tier upgrades of energy cubes, tanks, bins, factories and more) copy the ingredients' data onto the result (`MekanismShapedRecipe.assemble`, `RecipeUpgradeData`): energy, fluids, chemicals, items, upgrades, side configuration, security. The port ships them as plain shaped recipes, so crafting a tier up empties the block.
- Mekanism Tools' `mekanismtools:paxel` recipes (12) give the paxel the combined durability fraction of the pickaxe, axe and shovel (`PaxelRecipe.assemble`), and refuse when that rounds to 0. The port ships plain shaped recipes: a paxel made from worn tools comes out new.
- Mekanism's special recipes `mekanism:bin_insert`, `mekanism:bin_extract` (put items into a bin item, or take a stack out, in the grid) and `mekanism:clear_configuration` (a configuration card or configured block back to blank) are left out.

**Counterpart.** Vanilla `CraftingRecipe.assemble(CraftingInput)`, `CustomRecipe`, `RecipeSerializer` registration (NeoForge `RegisterEvent` for `Registries.RECIPE_SERIALIZER`); Fabric the same through the vanilla registry.

**Sketch.** Either would do:

```rust
// 1. A hook that may change a crafting result, told the grid, for every crafting grid
//    (inventory, crafting table, crafter, a mod's crafting menu):
fn crafting_assemble(&self, host: &dyn Host, event: &mut CraftingAssembleEvent<'_>);
pub struct CraftingAssembleEvent<'a> {
    pub recipe: &'a str,                      // the matched recipe's id
    pub grid: &'a [Option<ItemStack>],        // row by row, `width` wide
    pub width: u32,
    pub result: &'a mut Option<ItemStack>,    // the recipe's result; None makes nothing
}

// 2. A mod recipe type of the crafting category, with its own match and assemble:
r.register_crafting_recipe_type("mekanism:bin_insert", |grid, width| -> Option<ItemStack> { ... });
```
