Title: `launcher: GitHub mods from a commit fail on Windows with "Could not unpack the source" (archive unpacked while it downloads)`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against `launcher@0.2.111` and `main` at 68f65887a9.

**What happens.** On Windows 11 (VM, Defender real-time protection on), `horizon-launcher mods update-github mekanism` (and `mods add-github .../commit/<sha>`) fails almost every time, after 90 to 150 s, with one of:

```
error: Could not unpack the source: failed to unpack `C:\Users\…\horizon-launcher\native\github\0fc23c6…\source\horizon-mekanism-0fc23c6…\data\mekanismadditions\advancement\recipes\building_blocks\plastic\road\brown.json`
error: Could not unpack the source: failed to unpack `…\src\gear.rs`
error: Source interrupted: An existing connection was forcibly closed by the remote host. (os error 10054)
```

5 of 5 tries failed in a row on the same commit, each on a different file. Clearing `native\github\<sha>` does not help. The repository's archive is ordinary: 5.9 MB compressed, 36 MB and 14,152 files unpacked, longest path 115 characters, no links, no names Windows refuses, no case clashes.

**Cause.** `unpack_archive_until` (launcher/src/native_mods.rs) feeds the HTTP response straight into `tar::Archive::unpack_in`, entry by entry, so the download stays open for as long as the unpack takes. On that machine `curl` fetches the same archive in 1.3 s and `tar.exe -xzf` unpacks it in 22 s, but the launcher's per-entry unpack (canonicalised parent, file, times, permissions, each scanned by Defender) takes about two minutes, and the connection to codeload.github.com is reset before it ends (10054). The `tar` error hides that: `failed to unpack <path>` is only the outer message, and `e.to_string()` drops its source, so the player sees a file name that has nothing wrong with it.

Mods installed from a release are not affected (`download` reads the `.hmod` into memory first). Mods installed from a commit, or from a repository without releases, always take the archive path, and `update-github` keeps them on it (`Origin::follows` → `Target::Head`).

**Sketch.**
1. Download the archive to a temporary file (or memory, it is bounded by `MAX_ARCHIVE` anyway) and close the request, then unpack from the file. A network error then reads "Download interrupted: …" and the unpack can't be cut by the network.
2. Report the whole error chain in "Could not unpack the source: {error}" (walk `std::error::Error::source`), so a real disk error (path too long, access denied by an antivirus) is visible.
3. Optionally retry the download once on a reset, as `download` could too.

**Workaround in the mod.** horizon-mekanism now publishes a release with its `.hmod` for every green commit and tells players to install from the repository link, so the launcher takes the release path. Mods without releases still hit this.
