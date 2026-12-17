# mod API: registries a mod declares and data packs fill

## Need

NeoForge mods declare their own data pack registries (`DataPackRegistryEvent.NewRegistry`), and data packs then add entries under `data/<ns>/<registry path>/`. Mekanism keeps several of its core concepts in such registries:

- chemicals (`data/*/mekanism/chemical/*.json`, 68 entries)
- upgrades (`mekanism/upgrade`)
- MekaSuit and Meka-Tool modules
- robit skins

Their tags live under `tags/mekanism/chemical`.

With no such hook, the port compiles Mekanism's chemicals into the crate. Other data packs can't add chemicals, `/reload` doesn't change them, and they don't sync to clients as registry data.

## Sketch

```rust
// In Hooks::register:
r.datapack_registry::<serde_json::Value>("mekanism:chemical")
    .synced(true)          // sent to clients in the configuration phase
    .build();
// On the server and the client once loaded:
host.datapack_registry("mekanism:chemical") -> Option<Arc<[(Identifier, Arc<serde_json::Value>)]>>
host.datapack_tag("mekanism:chemical", "mekanism:carbon") -> Option<Arc<[Identifier]>>
// And a hook when it (re)loads, like tags_updated.
```
