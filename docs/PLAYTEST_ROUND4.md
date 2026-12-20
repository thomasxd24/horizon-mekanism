# Play-test: round 4

Everything here is new and not played yet. It needs Horizon Nightly 2026-12-20 (c666da0) and the
mod from main (launcher: `mods update-github mekanism`, or the CI artifact `.hmod`). Use a
creative world. About 45 minutes.

## Machines and simple blocks (~10 min)

1. **Side configuration.** Open any chemical machine and click the side config tab. Set a face to output, turn on auto-eject, put a chest on that face: items should come out every half second.
2. **Chargepad.** Power it and stand on it holding an energy tablet: the tablet charges.
3. **Radioactive waste barrel.** Pipe in nuclear waste. It decays 1 mB a second; a comparator next to it reads its fill.
4. **Placement.** Place a machine against a wall: it faces the clicked face, as in Mekanism.
5. **Industrial alarm and active lights.** Power an alarm: it plays its sound and glows. Running machines glow too.
6. **Comparators.** Put one next to an energy cube, a bin or a tank: the signal follows the fill.

## Multiblock screens (~15 min)

For each multiblock, click any of its blocks once it is formed. The screen should open and show live values.

1. **Dynamic tank.** Shows the gauge and contents. A bucket in the input slot fills or empties it; the edit mode tab works.
2. **Induction matrix.** Shows energy and the in/out rates. The stats tab works; an energy item in a slot charges.
3. **Thermal evaporation.** Shows temperature, brine and lithium; buckets in the slots work.
4. **Thermoelectric boiler.** Shows the four gauges, the boil rate and the max boil rate.
5. **Industrial turbine.** Shows the steam gauge, production and flow.
6. **SPS.** Shows the polonium and antimatter gauges and the progress bar.
7. **Fission reactor.** Activate and SCRAM work. The ±0.1 and ±1 buttons change the rate limit, and the burn rate follows it.
8. **Fusion reactor.**
   1. Shows five gauges, energy, plasma and case temperatures, and the injection rate.
   2. The ±2 buttons step the injection rate (0 to 98).
   3. Hover over the readout to see the stats (ignition and max plasma temperature, air- and water-cooled).
9. **Fusion logic adapter.**
   1. Click it and pick "Ready for Ignition".
   2. Put redstone dust outside the reactor next to it.
   3. Heat the reactor with lasers: the dust lights once the plasma passes the ignition temperature.
   4. Repeat with "Insufficient Fuel" on an empty reactor: the dust should light.

## New blocks and items (~20 min)

1. **Personal chest and barrel.**
   1. Place one and put items in.
   2. Click the padlock tab: Public → Private → Trusted.
   3. A second player can't open it while it's private, and a hopper under it stops pulling.
   4. The barrel looks open while you're in it.
   5. Break it with items inside: they come back when you place it again.
2. **Fluidic plenisher.**
   1. Place it over a hole and power it.
   2. Pipe water in through the top, or put a water bucket in its slot.
   3. It should fill the hole a block a second, from the bottom up, never above itself.
   4. Sneak-right-click with an empty hand: you see "Reset Fluidic Plenisher calculation".
3. **Laser tractor beam.**
   1. Point a laser or an amplifier into its back, and aim the tractor beam at some stone.
   2. The dug stone (and any dropped items on the beam's path) lands in its 27 slots.
   3. With the slots full, the rest drops two blocks in front of it.
4. **Dimensional stabilizer.**
   1. Power it and open it. Click squares of the 5×5 grid; the centre square toggles whole rings (left click on, right click off).
   2. Fly far away: a furnace smelting in a loaded chunk keeps smelting.
   3. A comparator reads 15 while it's active.
5. **Nutritional liquifier and canteen.**
   1. Power the liquifier and feed it steak: 400 mB of paste per steak. Mushroom stew leaves a bowl in the output.
   2. Put a canteen in the top right slot: it fills.
   3. Get hungry (`/effect give @s hunger 30 255`), then hold right-click with the canteen: you drink for 1.6 s and your food goes up.

## Report back

Anything that doesn't match. Screenshots of any broken screen help.
