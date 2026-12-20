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
