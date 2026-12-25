Title: `mod API: microphone capture behind open_microphone_capture`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 4d72ee1 (Nightly 2026-12-23) and Horizon 9c2963791b.

**What is missing.** #24918 added the surface (`microphone_permission`, `request_microphone_permission`, `open_microphone_capture`, `[native] microphone = true`), but no platform has a backend yet: `native_local_sounds.rs` always answers `Denied` and refuses every capture.

**What the mod does with it.** Additions' walkie-talkies carry voice between players on the same channel while a key is held (`client/voice/VoiceInput.java`: 16 kHz, 16 bit, mono). Sending it by payload and playing it with `open_audio_stream` already work.

**Counterpart.** Java: `javax.sound.sampled.TargetDataLine`.

**Sketch.** No new API: a cpal input stream behind the existing calls on desktop, and the game asking the player once per mod in `request_microphone_permission`.
