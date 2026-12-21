# Play-test: round 8

Everything here is new and not played yet. It needs Horizon Nightly 2026-12-20 (c666da0) and the
mod from main (launcher: `mods update-github mekanism`, or the CI artifact `.hmod`). Use a
creative world. Rounds 4 to 7 ([PLAYTEST_ROUND4.md](PLAYTEST_ROUND4.md) to
[PLAYTEST_ROUND7.md](PLAYTEST_ROUND7.md)) are still waiting too; [PORT_STATUS.md](../PORT_STATUS.md)
marks every row that only needs playing with "needs play-test".

## Transmitter models (~4 min)

1. Place a basic universal cable on its own: a small cube with Mekanism's cable texture on all six faces (no arms).
2. Place a second cable east of it: both show Mekanism's round-edged arm between them; the faces that touch nothing stay capped.
3. Put an energy cube west of the first cable: an arm reaches into the cube.
4. Hold a configurator and sneak right-click that west arm (on the arm, not the core): the action bar says "Push" and the arm changes to Mekanism's ridged push arm. Again: "Pull", a wider flanged arm. Again: "None", the arm disappears and the core is capped there. Again: back to the plain arm.
5. Set the arm between the two cables to push: it stays plain (toward another transmitter Mekanism always draws the plain arm).
6. Repeat 2 to 4 with a mechanical pipe (large) and a thermodynamic conductor: the same, in their textures.
7. Paint a basic logistical transporter (sneak configurator click on its core, next to a joined arm): the glass over its core and arms turns the paint's colour; step through to none: the glass goes.
8. Break a cable: breaking particles show its texture.

## Chemical tank items and chemical item slots (~5 min)

1. Fill a basic chemical tank with hydrogen (an electrolytic separator, or the creative chemical tank), break it: the dropped tank item keeps its hydrogen (tooltip or place it back).
2. Put that tank item in another chemical tank's bottom (fill) slot: its hydrogen pours in and the item comes out empty. Put an empty tank item in the top (drain) slot: it fills.
3. A stack of two empty tank items in a slot: nothing moves (one at a time).
4. Open a chemical infuser: under the gauges there is a row of slots, two red (inputs) on the left and a blue one (output) on the right; the inventory sits lower than before.
5. In a chemical oxidizer making sulfur dioxide, put an empty basic chemical tank item in the blue slot under the output gauge: it fills with sulfur dioxide.
6. Put a tank item of hydrogen in a chemical crystallizer's red slot (crystallizers use slurries only): nothing moves.
7. A creative chemical tank item (holding hydrogen) in a red slot of a machine that uses hydrogen: the machine's tank fills and the item keeps its hydrogen.
8. Rotary condensentrator: with a tank item of water vapour in its slot while condensentrating (no redstone), it empties into the machine; with a redstone signal (decondensentrating) an empty tank item fills.

## Chemical machine item sides and the transporter tab (~6 min)

1. Place a chemical infuser facing you and open it. Click the side tab (right edge, top): with Items picked, the left face is dark red (input 1), the right orange (input 2), the front blue (output), the back green (energy), top and bottom grey.
2. Put a hopper above the infuser's left side pointing into it, holding a chemical tank item of hydrogen: it goes into the left red slot under the left gauge. Same on the right: the right slot.
3. Open an electrolytic separator's side tab: left face output 1 (blue), right output 2 (cyan), front input. With auto-eject on, a full tank item in the left output slot goes into a chest on the left; a tank item still filling stays.
4. Open a chemical dissolution chamber's side tab: its bottom face is yellow (extra). Put a basic logistical transporter under it set to pull (sneak configurator on that arm twice) leading to a chest. A tank item of sulfuric acid in the chamber's left chemical slot empties into the chamber; only once empty does the transporter pull it out to the chest.
5. Any machine with item sides (an enrichment chamber): under the side tab there is a second tab (Transporter Config). Click it: a window with "Strict Input (Off)", an exclamation button, an output colour square and the six faces with grey squares.
6. Click the output colour square: it turns black; right click: back to none, right click again: pink. Turn on auto-eject in the side window, set the chamber's right face to output and put a basic logistical transporter there leading to a chest: ejected dust travels in a pink box.
7. Back in the transporter window, click the chamber's top face square twice (blue) and press the exclamation button (Strict Input (On)). Feed the top from a transporter carrying unpainted ore: it doesn't go in (it goes back or waits); paint that transporter blue (sneak configurator): the ore goes in.

## Transporters reckon items on their way (~3 min)

1. Chest A full of cobblestone (27 stacks) → a basic logistical transporter set to pull → a 20-block line of basic transporters → a hopper (5 slots) at the end, with nothing under the hopper.
2. Watch the line: about 5 stacks set off for the hopper and the rest wait in chest A (before round 8, stack after stack left and bounced back home from the full hopper).
3. Put a chest under the hopper: as it drains, new stacks leave A.

## Digital miner filters and XP (~8 min)

The miner's screen is taller now: a second row of slots under the seven filter slots (one replacement block per filter), the main grid lower down.

1. Place a digital miner over a stone area with iron and coal ore, power it (an energy cube), radius 10.
2. Click the F tab on the screen's right edge: a "Digital Miner Config" window opens left of the screen with seven rows (Item / text / R) and an inverse row.
3. Row 1: click "Item" until it says "Tag"; click the black text box, type `c:ores/*` (or `minecraft:iron_ores`) and press Enter: the row shows it. Start: "To mine" counts only ores.
4. Row 2: switch to "Mod", type `mekanism`: Mekanism's ores (osmium, tin...) count too after a reset.
5. Put cobblestone in the slot under filter 1 (its replacement), click its "R" (turns green). With no cobblestone in the miner's slots and no stone generator, mining stops ("Missing block" behaviour: it waits). Put a stack of cobblestone in its main slots: it goes on, and each mined ore is replaced by cobblestone.
6. Put an experience containment upgrade in an upgrade slot: an "XP" button appears top right. Mine some coal ore (coal drops XP): hover the button, the XP count grows; click it: you get the experience.
7. Take the upgrade out, mine more coal: no orbs appear on the ground (Mekanism loses it).
8. Break the miner holding stored XP: orbs pop out where it stood.

## QIO: search, crafting, filters, upgrades (~10 min)

The dashboard is taller: a 3×3 crafting grid with a result slot sits under the item view.

1. Set up a drive array with a drive and a dashboard on one frequency; deposit iron ingots, sticks, oak planks and cobblestone.
2. Dashboard search: click the black field at the top (left of the page arrows), type `iron`, Enter: only iron items show. Type `@minecraft`, then `#planks`: only matching items. Click the field and press Enter with it empty: everything shows again.
3. Crafting: put 3 cobblestone in the top row and sticks in the middle column (a stone pickaxe): the result slot shows it. Take it: the grid uses one of each, and slots that emptied refill from the frequency while it has more.
4. Importer: put a chest behind it with iron ore, coal and dirt. Open it: a "Filters:" tab top right opens the filter window on the left. Row 1: click "Item" to "Tag", type `c:ores*`, Enter: only the iron ore goes in. Row 2: "Mod", `minecraft`: everything from vanilla goes in. Clicking a row's text and pressing Enter with it empty clears that filter.
5. Clear the rows (switch back to Item with no item), click "Import Without Filter: On" to Off: nothing moves.
6. Exporter: same window; with no filters, switch "Export Without Filter" On: it empties the frequency into the chest behind it.
7. Put 8 speed upgrades in the importer's upgrade slot (bottom right of its filter row): it moves 5 types / 320 items each half second.

## Logistical sorter: tag / mod filters, size, allow default, round robin (~10 min)

1. Chest with iron ingots, gold ingots, cobblestone and Mekanism osmium ingots behind a sorter; transporters out of its front to two chests (A and B) side by side.
2. Open the sorter: a new "Filters:" tab at the top right opens a window on the left with 12 rows: mode button, text, "D" (allow default), min, max.
3. Row 1: "Item" → "Tag", type `c:ingots/*`, Enter. All ingots leave, cobblestone stays.
4. Row 1 → "Mod" (click twice more until "Mod"), type `mekanism`: only osmium leaves.
5. Size: back to the tag filter; left-click its max cell up to 16 and min to 8: it waits until 8 ingots of one kind are there and sends 16 at most at a time. Right-click lowers. Switch "Single" on: size no longer applies.
6. Auto-eject ("Eject") on with the tag filter: cobblestone goes out (default colour) but ingots don't by default; click the row's "D" green: ingots may also go by default when the filter can't send them.
7. "RR" on: stacks alternate between chest A and chest B instead of all to the nearest.

## Security tab on every machine (~6 min, needs a second player)

1. Place a new enrichment chamber (machines placed before this build have no owner). Open it: a padlock tab sits on the right edge, under the side configuration tab. Hover: "Public Mode", "Owner: <you>".
2. Click the tab: Private Mode; again: Trusted Mode; again: Public.
3. Set Private. A second (non-operator) player right-clicks the chamber: "You don't have access." on the action bar, no screen.
4. Trusted: add the second player at your security desk's trusted list; they can open it now.
5. Desk override on (public): they can open the private one too.
6. As an operator the second player always gets in.

## Gauge dropper on screen gauges (~4 min)

1. Chemical infuser or electrolytic separator with hydrogen in a tank; open its screen; pick up an empty gauge dropper onto the cursor.
2. Left-click the hydrogen gauge: the dropper fills (tooltip shows hydrogen), the gauge drops.
3. Right-click the gauge with it: it empties back.
4. A fluid machine (the electrolytic separator's water gauge): same with water. Multiblock screens (dynamic tank, boiler...) don't take gauge clicks yet.
5. Clicking a gauge with any other item on the cursor does what it did before.

## Screens that never opened before (~5 min, do this first)

Until this build, 25 blocks' screens could not open at all (no declared menu type). Right-click each once and check a screen appears with its slots: digital miner, formulaic assemblicator, oredictionificator, QIO drive array / dashboard / importer / exporter / redstone adapter, logistical sorter, security desk, seismic vibrator, modification station, teleporter, quantum entangloporter, fuelwood heater, an energy cube, a chemical tank, the dimensional stabilizer. Note any that still don't open.

## Formulaic assemblicator: recipe matching, stock control, upgrades (~8 min)

1. Encode a formula for a chest from 8 oak planks. Put it in, then put birch planks in the inputs: Fill Grid uses them; Auto-Mode crafts chests.
2. With the formula in, try to shift-click dirt into the inputs: refused. A hopper above can't push dirt either.
3. Click "S" (Stock Control, green when on): the inputs sort, planks first in their slots, other items to the end.
4. Put 8 speed upgrades in the upgrade slot right of the Auto button: a craft takes a fraction of 2 s and the power bar's maximum grows.

## Portable QIO dashboard screen (~6 min)

1. Link a portable dashboard to a frequency holding planks, cobblestone and a few other items (sneak-use on a drive array). Use it: a Mekanism-style screen opens (search field, Size button, arrow, page arrows, crafting grid bottom left). If nothing opens, note it: the screen is a new blockless menu.
2. Click a cobblestone stack: it lands on the cursor. Click the list again: it goes back in. Shift-click: into the inventory.
3. Type "plank" in the search field, Enter: only planks. Empty + Enter: all again. Try "@minecraft" and "#minecraft:logs".
4. Click Size → Name → Mod; the arrow flips the order.
5. Put a plank into each of the top two grid slots of a column (click planks onto the cursor, right-click into grid slots): sticks show in the result. Click it: sticks on the cursor, the grid refills from the frequency. Shift-click the result: many sticks into the inventory.
6. Close with items in the grid: they go back into the frequency.

## Additions balloons (~5 min)

1. Use a red balloon in the air: a red balloon appears beside you and floats up. If nothing shows, note whether it exists at all (`/kill @e[type=mekanismadditions:balloon]` reports a count).
2. Sneak-use a blue balloon on the top of a block with air above: it stays tied over the block. Break the block: it floats away.
3. Sneak-use a balloon on a pig: it rides over the pig's head and lifts it about one block over the ground. Walk the pig off a ledge: it drifts down slowly.
4. Punch a balloon: it pops with Mekanism's pop sound. (If a punch passes through it, note it: the hit box is Horizon's.)

## MekaSuit module models, colour, glint, first-person arm (~6 min)

1. Wear the full MekaSuit; install a jetpack unit in the body armour (modification station). Press F5: a jetpack pack on the back replaces the back brace.
2. Install a gravitational modulating unit: its tank and arms show on the back too.
3. Swap for an elytra unit: folded wing parts on the arms; glide (jump off a height, press jump): wings open on the back.
4. Install a colour modulation unit in the helmet and set a colour: the helmet's plates take that colour (the lit visor doesn't).
5. Enchant a piece (anvil + book): it shimmers with the armour glint.
6. In first person with an empty main hand: your arm shows the suit's arm.
