# Publishing on the Horizon registry

The mod is listed on the [Horizon mod registry](https://github.com/horizon-rust/horizon-mods) as
`mekanism_horizon` ("Mekanism: Horizon Edition"), entry `mods/mekanism_horizon.toml` there. A registry
project's id must be its manifest's `id` (the registry's index check compares them), and `mekanism` was
already another author's port, so `horizon-mod.toml` says `id = "mekanism_horizon"` and owns
`mekanism`, `mekanismgenerators`, `mekanismadditions` and `mekanismtools` as namespaces: every content id
stays Mekanism's. Code that needs the mod's id (settings, key mappings, mod screens) uses
`crate::MOD_ID`; a bare id the mod declares goes through `crate::mek_id`, or the game would put it under
`mekanism_horizon:`.

## A new version

1. Bump `version` in `horizon-mod.toml` (the registry compares it with the entry's version) on `main`
   and let CI and the VM e2e go green.
2. Take that commit's CI build (`build-<date>-<sha>` release, `mekanism_horizon.hmod`), rename it
   `mekanism_horizon-<version>.hmod`, sign it with the project's minisign key and make release `v<version>`
   at that commit with both files, not marked latest (the `build-*` releases stay the launcher's
   GitHub "latest"). CI's cleanup deletes only `build-*` releases.
3. Open a pull request on horizon-rust/horizon-mods from a fork that adds a `[[versions]]` record on
   top of `mods/mekanism_horizon.toml`: `version`, `published`, `game` (the pinned SDK's `sdk.json` `build.game`, "26.4.1" since 0.3.0), `file`, `sha256`, the
   `.minisig` text as `signature`, `changelog`. Link the release file in the description; its `stage`
   workflow fetches it. Include the build proof (CI run, `cargo horizon-mod check`, the launcher's
   native build of that exact file on VM Windows and the e2e result).

The entry has a minisign `key`: every version must be signed with the same key, or the registry
refuses it.
