Title: `mod API: NeoForge's swim speed attribute (neoforge:swim_speed)`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK c666da0 (Nightly 2026-12-20).

**What is missing.** NeoForge adds a `neoforge:swim_speed` attribute (`NeoForgeMod.SWIM_SPEED`, default 1.0) that `LivingEntity.travelInWater` multiplies the swimming speed by. Horizon's attributes are vanilla's only: `surface.json` has no swim speed, and an attribute a mod might register is not read by the engine's water movement.

**What the mod does with it.** The MekaSuit's hydrostatic repulsor unit, with all 4 units installed and its swim boost on, adds a +1 `SWIM_SPEED` modifier on the legs while the suit has 500 J a tick to spend (`ModuleHydrostaticRepulsorUnit.adjustAttributes` and `tickServer`). The port gives the units their `water_movement_efficiency` (as Mekanism also does), but the swim boost has nothing to act on, so the setting does nothing.

Setting the velocity from a server tick instead would fight the client's own movement of the player.

**Counterpart.** `NeoForgeMod.SWIM_SPEED` (registered as `neoforge:swim_speed`), applied in NeoForge's patch to `LivingEntity.travelInWater` (`speed *= getAttributeValue(SWIM_SPEED)`), on both sides.

**Sketch.** The attribute in the game's registry under its NeoForge id, so `ItemAttributeModifiers` and `add_attribute_modifier` can name it, and the water movement multiplying by it on client and server.
