# Play-test: round 7

Everything here is new and not played yet. It needs Horizon Nightly 2026-12-20 (c666da0) and the
mod from main (launcher: `mods update-github mekanism`, or the CI artifact `.hmod`). Use a
creative world. Rounds 4 to 6 ([PLAYTEST_ROUND4.md](PLAYTEST_ROUND4.md),
[PLAYTEST_ROUND5.md](PLAYTEST_ROUND5.md), [PLAYTEST_ROUND6.md](PLAYTEST_ROUND6.md)) are still
waiting too; [PORT_STATUS.md](../PORT_STATUS.md) marks every row that only needs playing with
"needs play-test".

## Turbine stats tab (~3 min)

1. Build the 5 by 7 by 5 turbine from round 4 and open it (click a casing or valve).
2. Right of the screen there are two tabs. Hover the lower one: "Storing: x / y" and "Producing: z/t".
3. Click the upper (stats) tab: the page becomes "Turbine Statistics" with Tank Volume, Steam Flow (Dispersers, Vents), Production (Blades, Coils), Max Production and Max Water Output.
4. With one vent, "Vents: 1 (Limiting)" is red-marked text; add vents until the dispersers are marked instead.
5. With 2 blades and 1 coil, nothing is marked under Production; add 3 more blades: "Coils: 1 (Limiting)".
6. Click the tab again: back to the main page.

## Paxels (~2 min)

1. Survival or creative, hold any paxel (e.g. a steel paxel). Use it on an oak log: it strips (the axe goes first).
2. Use it on a grass block with air above: it becomes a dirt path with the shovel sound; in survival the paxel loses 1 durability.
3. Light a campfire and use the paxel on it: it goes out.
4. Use it on stone: nothing happens.

## Meka-Tool shearing and bolts (~5 min)

1. Survival. A Meka-Tool with a shearing unit and a little energy (charge it to, say, 10 J): right-click a sheep: it is sheared and the tool loses 1 J (HUD line or tooltip).
2. Drain the tool to 0 J and right-click another sheep: nothing happens.
3. Charged again, right-click vines: they are trimmed for 1 J.
4. Put the charged tool in a dispenser facing a sheep, power it: the sheep is sheared and the tool stays in the dispenser. With nothing in front, the dispenser clicks (fail) and keeps it.
5. Swap the shearing unit for a vein mining unit. Mine one block of a coal vein: blue-white sparks run between the ores mined.
6. Swap for a farming unit set to radius 3; right-click grass with air above: the 3×3 becomes path with sparks from the centre to each block.

## Dimensional stabilizer upgrades and visuals (~4 min)

1. Place a dimensional stabilizer next to a creative energy cube and open it: a new slot on the left edge and a tab on the right edge.
2. Try a speed upgrade in the left slot: refused. Put in 4 energy upgrades: the power bar's tooltip capacity becomes 474 J (1,500 × 10^−0.5); 8 upgrades: 1,500 J.
3. Hover the right tab: "Visuals: off". Click it: white see-through walls rise round the stabilizer's chunk from bedrock to the sky. Tooltip says "Visuals: on".
4. Click the centre square (left) to load the 3×3: the walls move out to the 3×3's outline, none between loaded chunks.
5. Close the screen: the walls stay. Break the stabilizer: they go.

## Dynamic tank contents drawn (~4 min)

1. Build a 5×5×5 dynamic tank with structural glass on one wall so you can look in.
2. Empty: nothing inside. Pour a water bucket in: a thin water layer on the floor of the inside (1/1000 of its 3 blocks... about a sliver).
3. Fill it to half with a creative fluid tank on a valve: the water stands 1.5 blocks deep, animated, 0.01 in from the walls.
4. Fill it: water reaches just under the roof. Drain it with buckets: the level drops.
5. Empty it and pour in deuterium (creative chemical tank): the whole inside turns its colour, faint at first, more opaque as it fills. Sulfuric acid instead: fills by level, opaque.
6. Break a wall casing: the contents vanish; replace it: they come back. Look away so the lowest corner is off screen: they may vanish (known).

## Radiation: crackle, mobs, helmet HUD (~8 min)

1. Survival. Put on a full MekaSuit, the helmet charged. The helmet HUD appears: a compass ring bottom left with N/E/S/W and your block position (turn: the letters move round, north ahead when you face north); energy percentages top left for each piece; module readouts on the right (install a vision enhancement unit: "ON" next to its icon).
2. Install a dosimeter unit and a geiger unit in the bodyarmor: two lines on the right, `100.00 nSv` and `100.00 nSv/h`, cyan.
3. Fill a basic chemical tank with ~1,000 mB of nuclear waste (creative chemical tank) and break it next to you: a slow crackle starts; the geiger line turns yellow with a decay time in brackets; the dose climbs.
4. Walk up to the spot (closer: faster crackle once over 1 mSv/h). Walk ~40 blocks away: the crackle stops once under 10 µSv/h.
5. Spawn a few cows near the spot (or pen them there) and wait a few minutes with a strong source (break a tank of 10,000 mB polonium): they take radiation damage. Take one far away: it keeps getting hurt now and then until its dose decays.
6. Take the helmet off: the helmet HUD goes; the old bottom-left lines stay.

## Gauge dropper fluids (~3 min)

1. Use an empty gauge dropper on a basic fluid tank holding water: it takes up to 16,000 mB with the bucket-fill sound (tooltip shows water).
2. Use it on an empty fluid tank: the water goes in with the empty sound.
3. Put the filled dropper in an electric pump's or rotary condensentrator's fluid container slot: it empties or fills like a bucket.
4. Holding water, use it on a chemical tank: nothing. Sneak-use in the air: it empties.

## Personal chest opened in hand (~3 min)

1. Place a personal chest, put a few stacks in, break it (survival): the item keeps them.
2. Hold it and use it in the air: a six-row chest screen with the same items.
3. Click a stack in it: the whole stack goes to your inventory. Click a stack in your inventory: it goes in, topping up the same item first. Click the chest item itself in your hotbar: nothing.
4. Close, place the chest: the items are inside where you left them.
5. Set it private (security tab), break it; a second player using the item in the air gets "no access".

## Teleporter colours, portal, anchor (~6 min)

1. Build two teleporters with frames, power them, name the same public frequency on both.
2. Both are ready: a purple portal fills each frame (1×2, glowing, visible from both sides).
3. Click the colour button (right of the status screen, bottom): the swatch and both portals turn black, then blue...; right-click steps back. Hover: the colour's name.
4. Turn the frame sideways (lying) on one: the portal lies flat in it.
5. Unpower one (break its power): its portal goes.
6. Put an anchor upgrade in the slot next to the energy slot (only an anchor fits). Fly 300+ blocks away from the second teleporter, walk into the first: you arrive at the second (its chunk stayed loaded). Take the anchor out and repeat from far away: "no destination".
7. Break an anchored teleporter: its chunk is let go (no error in the log on the next restart).

## Personal chest drawn, lid and sounds (~2 min)

1. Place a personal chest facing each way: a chest with Mekanism's grey-and-blue texture shows (before this it was invisible), its latch to the front.
2. Open it: the chest-open sound plays, the lid swings up over half a second; close: it swings down with the close sound. A second player opening it while open: no second sound.
3. Personal barrel: barrel open/close sounds, and it shows open while viewed.

## MekaSuit body model (~4 min)

1. Put on the MekaSuit helmet only, F5 to see yourself: Mekanism's white helmet with its visor shows on your head and turns with it; its blue LEDs glow in the dark.
2. Add the bodyarmor, pants, boots one at a time: each adds its plates on the right limbs; arms and legs swing with walking, sneaking bends the body.
3. Boots without pants: a shin plate shows on each leg; put pants on: it goes and the leg frame stays (no flicker or double plates).
4. Look at another player wearing it (or ask a second client): same model.
5. Known gaps: no jetpack/elytra module models, no colour from the colour modulation unit, no enchanted glint, first-person arm shows your skin.

## Network reader lines, dictionary tags (~3 min)

1. Lay 10 basic universal cables from an energy cube to a machine. Use the network reader on a cable: Transmitters 10, Acceptors 2, Needed, Buffer, Throughput (e.g. "…J/t" while the machine runs, 0 J/t when it's full), Capacity 80 kJ (10 × 8 kJ).
2. Same on a line of mechanical pipes from a pump into a tank: capacity 2,000 mB per basic pipe; throughput in mB/t.
3. Use the dictionary on a log: tags such as `minecraft:logs`, `minecraft:logs_that_burn`, `c:...` (any mod's now). Sneak-use with an ingot in the off hand: its item tags, including `c:ingots`.

## Digital miner: eject, replace, pull, anchor (~6 min)

1. Place a miner facing north with a chest two blocks behind it (south) at the height of its top half. Filter: stone. Turn Auto-eject on (button under its slots): mined stone shows up in the chest about twice a second.
2. Put cobblestone in the new slot top right (under the energy slot): every mined stone is replaced by cobblestone taken from its slots; with none left, blocks are just mined.
3. Put a stone generator upgrade in an upgrade slot: replacement cobblestone needs no stock.
4. Remove the upgrade, put a chest with cobblestone on top of the miner, turn Auto-pull on: replacements come from that chest.
5. Anchor upgrade in, fly 200 blocks away: it keeps mining (to-mine count still drops when you come back).

## Diversion transporter (~3 min)

1. Chest → diversion transporter → two chests, one on each side of it (A east, B west).
2. Configurator (configurate mode), click without sneaking on the east arm: action bar "Diverter mode changed to: Active with signal". Click the west arm twice: "Active without signal".
3. No redstone: items go to B only. Put a lever on the transporter, on: items go to A only.
