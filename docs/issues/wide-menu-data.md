# mod API: 32/64-bit menu data slots

## Need

A mod menu's data slots (`ContainerData`) cross the network as 16-bit shorts, as vanilla's do. Machine GUIs show energy, fluid and chemical amounts that need 32 or 64 bits. NeoForge mods sync these with their own packets (Mekanism's `SyncableLong`).

The port splits each value over two shorts (`machine::split_data`). That caps shown values at 2³²−1 and costs extra slots for every bar.

## Sketch

```json
// data/<ns>/horizon/menu/<name>.json
{ "slots": 6, "data_slots": 4, "long_data_slots": 3 }
```

```rust
// ModBlockEntityFields
pub long_data: Vec<i64>,     // synced as varlongs, only on change, like data
// ScreenDrawEvent / ScreenClickEvent
pub long_data: &'a [i64],
```
