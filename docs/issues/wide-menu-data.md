Title: `mod API: menu data slots wider than 16 bits`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 7ec3f5b and main 738a2172.

**What is missing.** A mod menu's data slots (`BlockEntityRef::set_data_slots`, `ScreenDrawEvent::data`) are `i32` in the API, but they reach the client in vanilla's `ContainerSetData`, whose value is a `short`. Any value over 32,767 needs splitting across slots by hand.

**What the mod does with it.** Every Mekanism machine screen shows amounts far over 16 bits:
- energy, often millions of FE, and the induction matrix up to `long`;
- fluid and chemical amounts, up to 8,192,000 mB in an ultimate chemical tank.

The port splits every value over two slots (`machine::split_data`). That caps what a screen shows at 2³²−1 and costs two slots per gauge.

**Counterpart.** NeoForge mods send their own packets for this: Mekanism syncs `long`, `FloatingLong` and fluid stacks through its `SyncableLong`/`ContainerSync` payloads. Horizon has `send_payload_to_players`, but nothing ties a payload to an open menu and its screen.

**Sketch.**

```json
// data/<ns>/horizon/menu/<name>.json
{ "slots": 6, "data_slots": 2, "long_data_slots": 3 }
```

```rust
// BlockEntityRef
fn set_long_data_slots(&self, host: &mut dyn ServerHost, values: &[i64]);
// ScreenDrawEvent / ScreenClickEvent
pub long_data: &'a [i64], // sent as varlongs, only when changed, like data
```
