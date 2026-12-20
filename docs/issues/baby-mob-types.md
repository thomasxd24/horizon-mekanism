Title: `mod API: living entity types from any hostile mob template, always a baby`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK c666da0 (Nightly 2026-12-20).

**What is missing.** A content `entity_type` can copy only `minecraft:zombie`, `skeleton`, `drowned`, `villager`, `wandering_trader`, `wolf`, `cat` and `parrot` (`content-mods.md`, living types). There is also no way to make a type always a baby: `MobRef::set_baby` refuses a species with no baby form (skeletons, creepers, endermen), and nothing in the type's JSON says "baby".

**What the mod does with it.** Mekanism Additions adds seven baby mobs, each its own entity type of a vanilla class that answers `isBaby()` true, with half-size boxes, 2.5× experience and the baby renderer scale:
- `mekanismadditions:baby_creeper` (`Creeper`; its blast is half as strong),
- `baby_enderman`, `baby_skeleton`, `baby_stray`, `baby_wither_skeleton`, `baby_bogged`, `baby_parched`.

They spawn through biome modifiers next to their adults and have spawn eggs. The port can only make the spawn eggs place the adult vanilla mob.

The same limit blocks Mekanism's Robit, a `PathfinderMob` with an owner, energy and an inventory: no allowed template is a plain owned pathfinder (the tameable ones tame with their own item and fight).

**Counterpart.** NeoForge: `EntityType.Builder.of(EntityBabyCreeper::new, MobCategory.MONSTER)`, a subclass overriding `isBaby()`; Fabric does the same with `FabricEntityTypeBuilder`.

**Sketch.**

```json
// data/mekanismadditions/horizon/entity_type/baby_creeper.json
{ "template": "minecraft:creeper", "baby": true, "width": 0.3, "height": 0.85, "experience_multiplier": 2.5 }
```

`template` open to every vanilla `Monster` (or a documented list including creeper, enderman, stray, wither skeleton, bogged, parched), and `baby: true` making `isBaby()` answer true always, so the template's renderer draws it at its baby scale. A creeper type's blast strength could be left to an `explosion_start` hook, which already exists.
