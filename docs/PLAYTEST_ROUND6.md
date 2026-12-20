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

## Painted transporters (~3 min)

1. Lay a line of basic logistical transporters with a bend. Sneak-right-click the core of one with a configurator until it says "Color bumped to: Red": its core and joined arms show red glass.
2. Keep clicking through the colours: the glass follows; past pink it goes back to none and the glass disappears.
3. Paint the line blue, feed it from a sorter with a blue filter (round 5 steps): the moving items travel inside small blue boxes.
4. Break and replace a neighbour: the glass arm toward it disappears and comes back.

## Energy cube screen (~4 min)

1. Place a basic energy cube with some energy (a charged one from creative, or fed by a generator) and right-click it: a screen with a wide green gauge, "x / 5 kJ", "Max Output", a slot left and right, and the side tab on the right edge.
2. Put an empty energy tablet in the right slot: it charges and the gauge drops. Put a charged tablet in the left slot: its charge goes into the cube. Redstone dust in the left slot is used up as energy.
3. A hopper above the cube with an empty tablet: it lands in the right slot; a hopper under the front face pulls the left slot's emptied tablet, never a half-full one.
4. In the side tab, pick items: the front is Output (blue/red as Mekanism), the rest Input; there is no eject button for items. Pick energy: front Output, eject on.
5. Configurator in item mode, sneak-right-click a face: it steps Input, Output, Input/Output, None.

## Chemical tank screen (~5 min)

1. Place a basic chemical tank and fill it with hydrogen (electrolytic separator, or a creative chemical tank next to it). Right-click it: a bar along the top in hydrogen's colour, "Chemical: Hydrogen" and "x/64,000" on the green screen, two slots on the left and a small dump button bottom right.
2. Put an empty jetpack in the top slot: it fills and the tank drops. Put a full scuba tank (oxygen) in the bottom slot of an empty tank: the tank fills with oxygen.
3. Click the dump button: orange (dumping excess); a full tank drops to 85% and stops. Click again: red (dumping); the tank empties at 160 mB a tick and gives nothing out of its front. Again: grey (idle).
4. Side tab: chemical front Output (eject on), items front Output, no item eject button.
5. A hopper above with an empty jetpack: it goes to the top slot and comes out of the front only when full.

## MekaSuit: nutritional injection and flight boost (~5 min, survival)

1. In a modification station, install a nutritional injection unit in a charged MekaSuit helmet, and a gravitational modulating unit in a charged bodyarmor.
2. Put the helmet in the nutritional liquifier's container slot (top right) with paste in the liquifier: it fills (the paste bar in the liquifier drops).
3. Wear it in survival, get hungry (sprint and jump): the hunger bar refills on its own, and the helmet's energy drops 20 kJ a point.
4. Wear the bodyarmor, double-jump to fly, hold left Ctrl while flying forward: noticeably faster; the bodyarmor's energy drains faster than plain flight. Set the unit's speed boost to Off in the station: Ctrl does nothing.

## Named teleporter and QIO frequencies (~8 min)

1. Place two teleporters with frames (as before), each placed by you. Right-click one: a taller screen with a frequency list at the top, a name field, a Public/Private button and X. Type `home`, press Enter: "home (Public)" appears highlighted and on the green screen.
2. Open the other teleporter: "home (Public)" is listed; click it. Charge both: walking into one frame sends you to the other, as with the frequency item.
3. Click Public so it reads Private, type `secret`, Enter: listed as "secret (Private)". A second player (or another account) does not see it.
4. X leaves the frequency ("No frequency"); a frequency item in the slot then links as before.
5. QIO: place a drive array with a drive and a dashboard. In each screen click the F tab on the right edge: a window with the same list. Name `base` on the drive array, pick it on the dashboard: the dashboard shows the drive's items. Importer, exporter and redstone adapter have the same tab.
6. Sneak-use a portable QIO dashboard on the drive array: "Set Frequency"; use it in the air: it shows the same items.

## Laser beam and shields (~4 min)

1. Power a laser (a generator or creative energy cube behind it): a bright red bar comes out of its front to the first block, and the block gets dug as before. A laser amplifier fed by lasers draws a thicker bar.
2. Stand in the beam holding a shield up, facing the laser: no damage, the shield's durability drops, the beam stops at you, and you get the "Stopping lasers" advancement. Turn your back to it: you take damage.

## SPS death zone (~5 min, needs a running SPS)

1. With the SPS running (polonium in, energy through coiled ports), break a glass block and push a pig inside, then close it.
2. Within a few seconds the pig is hurt, struck by lightning and turns into a zombified piglin; you (within 15 blocks) get the hidden pig experiment advancement. A cow inside just takes damage.

## HUD (~3 min)

1. Hold a configurator: bottom-left, small grey "Mode: ..." text. Switch mode (mode key): the line follows. Hold an atomic disassembler in the off hand too: its mode and efficiency show as a second group.
2. Wear a jetpack with hydrogen: "Jetpack Mode: Regular" and "Jetpack Fuel: N (P%)". Free runners: mode and energy.
3. Wear charged MekaSuit pieces (survival): a green bar above the armour row fills with their total energy; it drains as you fly or take damage.

## Radial menu (~4 min)

1. Configurator in the main hand: tap N, the mode steps (action bar), as before but on release. Hold N: a ring of 8 modes opens around the screen centre, the current one green. Move the mouse over "Rotate" and let go of N: the action bar says the new mode and the ring closes. Hold again and click a wedge instead: same.
2. Atomic disassembler: a ring of Normal / Slow / Fast / Off. Flamethrower: Combat / Heat / Inferno.
3. Meka-Tool with an excavation escalation unit (2 installed) and a vein mining unit: hold N, a ring with Excavation Speed and Vein Mining; click Excavation Speed, a ring of Off..Fast (4 values) opens; pick Fast, then break stone: noticeably faster. Escape closes without changes.

## Turbine blades (~3 min, needs a formed turbine)

1. Look through the turbine's structural glass: each rotor with blades shows one or two crosses of tilted grey blades; higher blades reach further out.
2. Feed steam: the blades turn, faster with more flow, the higher ones slower. Stop the steam: they stop within a moment.
