Title: `mod API: list the tags of an entity type and of a block entity type`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK c666da0 (Nightly 2026-12-20).

**What is missing.** `Tags` lists the tags of an item, a block and a fluid (`item_tags`, `block_tags`, `fluid_tags`, plus `*_tag_names`). For entity types there is only the yes/no `Host::entity_type_in_tag(type, tag)`, and for block entity types nothing at all, so a mod can't say which tags a mob's or a block entity's type is in without already knowing every tag name.

**What the mod does with it.** Mekanism's dictionary prints every tag of what it is used on: a block's block, fluid and block entity type tags, and a mob's entity type tags (`ItemDictionary.useOn`, `interactLivingEntity`). The port can list block, fluid and item tags from any mod, but for a mob it can only test the vanilla and Mekanism entity type tag names it ships, and it shows no block entity type tags.

**Counterpart.** Vanilla: `EntityType.builtInRegistryHolder().tags()` (`entity.getType().getTags()`), `BuiltInRegistries.BLOCK_ENTITY_TYPE.wrapAsHolder(type).tags()`.

**Sketch.**

```rust
// Tags, as item_tags/block_tags/fluid_tags: every tag the type is in, over the merged tags.
fn entity_type_tags(&self, entity_type: &str) -> Option<Vec<TagKey>>;
fn block_entity_type_tags(&self, block_entity_type: &str) -> Option<Vec<TagKey>>;
```
