Title: `mod API: overlay coordinates, additive blending and glint for translucent draws in an entity render layer`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 0342a42bd8.

**What is missing.** `BlockEntityDrawContext`, which an entity render layer draws with, takes a tint for `model_part` and an alpha for `terrain_model_colored`, but no overlay coordinates and no additive blending, and `set_glint` has no effect on a terrain model.

**What the mod does with it.** Additions' baby mobs have their own bodies: a hurt one gets the red overlay, a swelling baby creeper the white one (`BabyCreeperRenderer`, `LivingEntityRenderer.getOverlayCoords`) and a charged one vanilla's additive energy swirl (`BabyCreeperPowerLayer`). An enchanted MekaSuit's see-through modulator tank has a glint (`MekaSuitArmor`, `ARMOR_TRANSLUCENT_GLINT`).

**Counterpart.** NeoForge render layers call `submitNodeCollector.submitModel` with overlay coordinates and any render type.

**Sketch.**

```rust
// BlockEntityDrawContext
fn set_overlay(&mut self, overlay: Overlay); // OverlayTexture.pack(u, v); Overlay::NONE by default
fn set_additive(&mut self, on: bool); // RenderPipelines.ENERGY_SWIRL's blending
// set_glint(true) also covers terrain_model_colored with an alpha under 255
```
