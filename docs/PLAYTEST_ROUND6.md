# Play-test: round 6

Everything here is new and not played yet. It needs Horizon Nightly 2026-12-20 (c666da0) and the
mod from main (launcher: `mods update-github mekanism`, or the CI artifact `.hmod`). Use a
creative world. Rounds 4 and 5 ([PLAYTEST_ROUND4.md](PLAYTEST_ROUND4.md),
[PLAYTEST_ROUND5.md](PLAYTEST_ROUND5.md)) are still waiting too; [PORT_STATUS.md](../PORT_STATUS.md)
marks every row that only needs playing with "needs play-test".

## Oredictionificator (~5 min)

1. Place an oredictionificator and open it: an empty filter list, a text field, input (left) and output (right) slots.
2. Click the field, type `ingots/iron`, press Enter: a row appears with an iron ingot icon, `c:ingots/iron` and "Iron Ingot".
3. Type `gems/diamond`, Enter: nothing is added and the action bar says "Unsupported tag". Type `a/b:ingots/iron`: "Invalid tag namespace".
4. Add `ingots/copper`. Click `>` on its row: the output steps to another item of the tag if one exists (with only vanilla and Mekanism loaded, `c:ingots/copper` has one member, so it stays).
5. Add `ores/osmium`. Put osmium ore and deepslate osmium ore in the input: both come out as osmium ore (the first member) in the output. Click `>`: new input now becomes deepslate osmium ore.
6. Try to put a diamond in the input by hand: refused (no filterable tag).
7. Click "On" on the osmium row (turns "Off"): ore in the input stays. Click "X": the row goes.
8. Add four filters: `^` and `v` page through them three at a time.
9. A hopper above pushing cobblestone: refused; osmium ore: accepted (with its filter on). Turn item ejecting on in the side tab (right edge) with a chest on the machine's right face: converted items go into the chest.
10. Break it and place it again: filters and items are still there.
