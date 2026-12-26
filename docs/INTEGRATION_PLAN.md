# Integration plan: FaceShip ideas in Recomp Hub

Branch: `feature/faceship-integration`. Baseline before any change: commit `2b776cd`,
`cargo test --workspace --locked` 666 passed, 0 failed (Windows, 2026-12-18).

FaceShip's source is summarized in `docs/FACESHIP_RESEARCH.md`. Both projects are
GPL-3.0-or-later; no FaceShip code is copied (decision F0 below).

## Audit: what Recomp Hub already has

| System | Where | State |
|---|---|---|
| Manifest (untrusted, validated, versioned `schema = 1`) | `crates/hub-manifest` | done, tested |
| Theme colors (`[theme]`) with contrast correction; artwork from the game folder (`[artwork]`) | `ui_logic::palette`, `GameContext::artwork` | done; no player choice, no built-in themes, no game-derived art |
| Launcher settings with per-field tolerant parsing | `hub_core::state` | done |
| Game settings edited in the game's own INI (keeps comments, unknown keys; refuses ambiguity) | `hub_core::ini`, `options` | done (decision D5) |
| One preparation step run by the game's own program, progress lines, `done` markers | `hub_core::prepare` | done; one step only |
| Updates from GitHub Releases: checksums, optional minisign, staging, journaled transaction, rollback, crash recovery | `crates/hub-update` | done, tested end to end |
| Mods through the game's own mod system | `crates/hub-mods` | done |
| Safe Mode, shader cache status and clearing, diagnostics ZIP, installation check, repairs | `hub-core`, `hub-diagnostics` | done |
| Controller navigation through Slint's focus chain, gilrs | `apps/recomp-hub` | done; not yet tested by hand on a Steam Deck |

So most of FaceShip's launcher systems already have a counterpart. The gaps are a player-facing
theme system, settings contracts the recomps already publish, a multi-step preparation pipeline,
and optional components.

## Comparison and decisions

Each row: our implementation / FaceShip's approach / benefit / dependencies / platforms /
licence / complexity / decision.

### 1. Themes from the player's game (THEME_SYSTEM.md)
- **Ours:** manifest colors and artwork files from the game's release folder.
- **FaceShip:** decodes the Wii game's own formats at every start; no built-in look.
- **Benefit:** a launcher that looks like the game, without shipping the game's art.
- **Dependencies:** none new for pictures (Slint loads PNG, JPEG and SVG).
- **Platforms:** all.
- **Licence:** game art stays on the player's PC; never bundled.
- **Complexity:** medium.
- **Decision:** **adopt the idea, not the method.**
  - Recomp Hub cannot decode console formats: that is game-specific and against "no game names in code".
  - Instead, a theme provider chain: built-in original themes, then the game's release art, then pictures the game's own program made from the player's files (declared paths under `{data}`/`{cache}`), then the player's own pictures and accent color.
  - Every picture slot falls back to the next layer when missing or unreadable, and the screen says where each picture comes from.
  - Game-derived fonts and sounds come later (an audio stack is a new dependency, see 8).

### 2. Shared settings contract (MANIFEST.md, "Imported: recomplauncher.json")
- **Ours:** `[options]` rows in our manifest that map onto INI keys.
- **FaceShip:** one Rust struct shared by launcher and game.
- **Found during the audit:** seven of the owner's recomps already ship `recomplauncher.json` (format 1): inputs with known dumps, start and prepare programs, an INI config file, settings rows (choices, sliders, groups, conditions), folders, saves, actions and system requirements. It is a portable JSON contract any runtime (C++, Rust) can publish.
- **Benefit:** these games work in Recomp Hub without a hand-written manifest, and both launchers read the same description.
- **Dependencies:** `serde_json` (already used).
- **Licence:** a data format; we use its file, not its launcher's name or branding.
- **Complexity:** medium.
- **Decision:** **adopt as an importer.**
  - A game folder with `recomp-hub.toml` uses it.
  - Otherwise `recomplauncher.json` is translated into the same validated manifest.
  - Constructs whose meaning cannot be verified (keys outside a section, dotted keys, `when` conditions) are left out of the imported rows and listed in Diagnostics, never guessed.
  - Rust-struct sharing does not transfer: we cannot assume Rust.

### 3. Settings write discipline
- **FaceShip:** temporary file named per process, fsync, rename; a copy of an unreadable file is kept; each writer writes only its own change; the launcher follows the file.
- **Ours:** `ini::apply_file` already writes atomically, reads back, edits only the changed keys and keeps everything else, and refuses while the game runs.
- **Decision:** already equivalent or stronger; keep. The temporary name gains the process ID (cheap).

### 4. Multi-step preparation pipeline (planned)
- **Ours:** one `[prepare]` step.
- **FaceShip:** fixed steps with input stamps (skip when inputs and the tool are unchanged and outputs exist), atomic folders, disk-space preflight counting only what is missing, failures mapped to advice, process-tree cancellation.
- **Decision:** **adopt.**
  - `[[prepare.steps]]`: each step runs the game's own program (never a shell), with `done` outputs and optional `stamp` inputs. Recomp Hub hashes the inputs and the program into a stamp in its own data folder, and skips the step only when the stamp matches and the outputs exist.
  - Add free-space preflight (`[prepare] space_mb`) and cancellation of the process tree.
  - Recomp Hub never installs compilers or system packages itself; a step's `requires` is shown with sizes and links.

### 5. Updates
- **FaceShip:** git fast-forward plus local rebuild, no signatures.
- **Ours:** release archives with checksums and optional minisign, plus a journaled transaction.
- **Decision:**
  - Keep ours (strategy A).
  - Strategy B (local rebuild after an update) becomes: after a verified update, rerun the preparation steps whose stamps changed.
  - The previous build is kept by the existing backup until the new preparation succeeded.
  - No git-based updates.

### 6. Optional components (implemented: ROADMAP item 9, see MANIFEST.md "Components")
- **FaceShip:** pinned URL, size and SHA-256 downloads with licence files; opt-in; DLSS on by default only on NVIDIA.
- **Decision:** **adopt later (phase 5).**
  - `[[components]]` declare pinned downloads (HTTPS, size, SHA-256, licence file) and the folder they go in.
  - Recomp Hub enforces the pins, never runs a component, and shows a component only when the manifest says the game uses it.
  - GPU-vendor checks come from Recomp Hub's own system report.

### 7. Shaders
- **FaceShip:** the game's own pipeline cache keyed by GPU and driver.
- **Ours:** cache status, clearing, driver-change detection, the game's own step.
- **Decision:** already matches; nothing to add in the launcher. Cache keying belongs in each game.

### 8. Sounds and fonts from the game
- **Decision:** sounds implemented, fonts deferred.
  - Sounds: `[sounds.prepared]` WAV files the game's own program makes, played with cpal (not
    rodio, whose decoders are MPL-2.0, a license not on Recomp Hub's list); a volume setting;
    ALSA headers for the Linux build. Implemented, unit-tested; played on a real device on
    Windows by an opt-in test; not heard with a real game.
  - Fonts need a font registration path in Slint. Recorded in ROADMAP.md.

### 9. HD texture builder
- **FaceShip:** a large ML stack in the game's own tool.
- **Decision:** **not in the launcher.**
  - A game that has such a tool exposes it as a preparation step or component.
  - Recomp Hub shows progress and keeps the result reversible (the existing mod and texture-pack switches).

### 10. Two-writer settings merge, restart protocol, in-game egui menu
- **Decision:** not adopted. They need the game's cooperation in code; CLAUDE.md forbids changing other projects. Recomp Hub refuses to write while the game runs instead.

### F0. Licence
- No FaceShip source is copied, even though the licences match. The ideas are reimplemented in Recomp Hub's own crates with their own tests.

## Order of work on this branch

1. Research and this plan (done).
2. Theme provider: built-in themes, game-derived pictures, player choices, fallbacks, Settings page.
3. `recomplauncher.json` importer (shared settings contract).
4. Preparation steps with stamps, free-space preflight, cancellation.
5. Component manager.
6. Polish, Steam Deck checks, documentation.

The status of each item (implemented, unit-tested, integration-tested, tested in a game, not
verified) is kept in `docs/STATUS.md`.
