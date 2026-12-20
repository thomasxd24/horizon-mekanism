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
