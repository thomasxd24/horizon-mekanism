# mod API: mod advancement criterion triggers

## Need

Advancements whose criteria use a mod's own trigger type (`"trigger": "mekanism:sps_experiment"`) can't load, because a mod can't register a `CriterionTrigger`. Horizon has `PlayerRef::trigger_*` for vanilla's triggers only. Mekanism ships 17 advancements on its own triggers, among them its configuration card, damage and SPS milestones. The port leaves them out.

## Sketch

```rust
// Hooks::register
r.criterion_trigger("mekanism:configuration_card"); // conditions: a JSON object kept as is
// Server, when it happens:
player.trigger_criterion(host, "mekanism:configuration_card", |conditions: &serde_json::Value| -> bool {
    conditions.get("player").is_none() // the mod decides whether each listening criterion matches
})?;
```
