# Differences from the original

> This list was written before play-test round 8 (21 Dec 2026) and moved here from the README.
> Several "not there yet" items have been ported since (screens for the multiblocks, QIO, teleporter,
> digital miner, MekaSuit, Meka-Tool...). Where it disagrees with [PARITY.md](PARITY.md) or
> [PORT_STATUS.md](../PORT_STATUS.md), those are more recent.

Rows marked `played:` in [PORT.md](../PORT.md) were tried in a creative world on Horizon 7ec3f5b; the
rest are written and unit-tested only. The row ids are those of PORT.md.

## Not there yet

- B50: QIO, the teleporter, digital miner, Robit, radiation, MekaSuit, Meka-Tool and jetpack.
- B68: lasers draw no beam, aren't stopped by MekaSuit armour, and take energy from every side; an
  amplifier's redstone control steps with a sneaking configurator click, where Mekanism has a screen.
- B49: the fusion reactor has no screen (a click says its state; a sneaking configurator click on the
  controller steps the injection rate), and its logic adapters give no
  redstone. A hohlraum fills when used on a block that gives D-T fuel.
- B67: the fission reactor has no screen: it burns at the default 0.1 mB/t, starts only from a
  logic adapter on activation with redstone, and never melts down or gives radiation.
- B66: the turbine has no screen (a click says its steam, energy and flow), and its rotors don't show
  their blades.
- B65: the boiler has no screen (a click says its temperature and tanks).
- B64: the SPS has no screen (a click says its tanks), doesn't hurt what is inside it, and keeps its
  tanks in one casing block.
- B63: the evaporation plant has no screen or item slots (a click says its temperature and tanks),
  and keeps its tanks in its lowest corner.
- B62: the induction matrix has no screen (a click says what it holds), no charge slots, and keeps
  its energy in its lowest corner rather than in its cells, so breaking that corner loses it.
- B61: the dynamic tank has no screen (a click says what it holds), no item slots, no fluid
  shown inside, and its contents sit in its lowest corner, so breaking that corner loses them.
- QIO, teleporter, digital miner, Robit, radiation,
  MekaSuit and Meka-Tool, and the jetpack.
  Their blocks and items exist; they do nothing yet.
- B14, B60: side configuration covers items and energy on the nine machines and the factories,
  chemicals on machines, factories and chemical tanks, and energy on chemical machines. Items and
  fluids on chemical machines and every face of a generator stay open, there's no side screen, and
  ejecting can't be turned off. The configurator's fluid and heat modes do nothing yet.
- B5: no ore retrogen in old chunks.

## Works differently

- Liquids, slurries, energy and the teleporter's portal have textures drawn for this port, and the dye
  base another dish: Mekanism's have Minecraft's pictures in them. The bio fuel block's sides use the
  game's spruce planks. Other textures with parts of Minecraft's are made from the player's own as the
  game loads ([BUILDING.md](BUILDING.md#minecrafts-textures)).
- B3: `mek_data` and paxel recipes are plain shaped recipes; they don't copy the ingredient's contents.
- B4: ores use Mekanism's default config, turned into vanilla placements; the config can't change them.
- B8, B53: energy buffers stop at 2,147,483,647 J, and screens show amounts up to 4,294,967,295.
- B15: cables pass energy neighbour to neighbour instead of through a network.
- B6: Mekanism's advancements load, but only `logged_in` and `use_tier_installer` fire yet; the
  others wait for their features (laser, radiation, Robit, SPS...).
- B20: the heat generator turns heat into energy one for one, not through its temperature.
- B48: the electric pump tries sources in a fixed order rather than shuffled, and takes energy on every face.
- B27: the oxidizer uses 200 J/t; Mekanism's wiki also says 50 J/t.
- B33: the rotary condensentrator's direction is set by redstone (powered: back to liquid), not a
  button.
- B36: the solar neutron activator only checks for sky and daytime.
- B37, B38: chemical machines' tanks hold 10,000 mB; the pigment machines and the nucleosynthesizer
  use estimated speeds and costs.
- B39: chemical machines push their outputs to every side.
- B40, B43: pressurized tube capacities and fluid tank sizes and rates are estimates.
- B46: factory auto-sort (the left sorting tab) has no recipe cache to ask first: a stack's recipe
  is the first its processes find, and it sorts every tick it is on.
- B47: a bin keeps its contents when a player breaks it or it is blown up, not when a command,
  a piston or another mod destroys it.
- B55: tier installers restart a factory's progress.
- B45: transporters work out each stack's path from where it is, without Mekanism's network-wide
  count of items already heading somewhere, so more can head for an almost full inventory and
  come back. Lost stacks wait in their transporter instead of wandering the line. No colours or
  round robin; the diversion transporter ignores redstone.
- B56: conductors tick one by one rather than as a network; the air's temperature comes from the
  biome alone, not the height.
- B57: the resistive heater always uses 100 FE/t (no screen to change it) and takes energy on
  every face.
- B58: the configurator's connection modes don't change how a transmitter looks; cables ignore
  them, and pipes and tubes only use pull and none.
- B51: paxels mine like a pickaxe only.
- B54: the mod ships the vanilla members of the conventional `c:` tags its recipes use, which
  NeoForge provides in the Java game.
- B52: screens draw plain bars on Horizon's default panel, not Mekanism's GUI textures.

## Written, not yet checked against the original

The other `coded` rows of PORT.md follow the original's source, wiki and data, but nobody has
compared them side by side with the Java game: B7 B9 B10 B11 B12 B13 B16 B17 B18 B19 B21 B22 B23 B24 B25 B26 B28 B29 B30 B31 B34 B35 B41 B42 B44.
