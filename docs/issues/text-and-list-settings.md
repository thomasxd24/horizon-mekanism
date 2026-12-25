Title: `mod API: text and list settings`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 0342a42bd8.

**What is missing.** `SettingKind` has `Toggle`, `Choice`, `Range` and `Color`. A setting that is a word or a list of ids has no kind, so it can't be shown on the mod's settings page, saved by the game or synced.

**What the mod does with it.** `modBlacklist` (mods whose blocks a cardboard box may not pack, `GeneralConfig.java:152`) and `validOredictionificatorFilters` (tag prefixes the oredictionificator takes, `:230`) are lists.

**Counterpart.** NeoForge: `ModConfigSpec.defineListAllowEmpty`, `define(String)`, both on its config screen.

**Sketch.**

```rust
pub enum SettingKind {
    // ...
    Text { default: String, max_length: u32 },
    List { default: Vec<String>, max_entries: u32 },
}
```
