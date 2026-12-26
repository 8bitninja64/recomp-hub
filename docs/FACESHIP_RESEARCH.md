# FaceShip research

FaceShip (https://github.com/tangerineturtle1/Faceship, GPL-3.0-or-later) is a static
recompilation, in Rust, of one Wii game, with its own launcher and setup program. This file records
what its source actually does, read at commit `f1f2754` (2026-12-16, release v1.0.0), so Recomp Hub
can borrow ideas without copying code or claims.

Nothing of FaceShip was run. Every point below was read in its source; points that only its
documents claim are marked **(docs only)**. Paths are relative to the FaceShip repository.

## Shape

- One Cargo workspace of about 141,000 lines of Rust: `crates/*` (formats, disc, recomp, runtime,
  render, audio, input, settings, look, kits, ...), `tools/sb4` (setup and build program),
  `tools/hd-pack` (HD texture builder, separate workspace), `launcher/`, and `game/` (a separate
  workspace that only exists in full after the local recompile).
- The launcher is **egui/eframe 0.29** on wgpu (Vulkan; Metal on macOS), with `rfd` dialogs and
  `gilrs` gamepads (`launcher/Cargo.toml`).

## Launcher look from the player's game files

- The launcher decodes the game's own fonts (BRFNT), pictures (BTI/TPL in Yaz0 U8 archives), logo
  layout (BRLYT), sound bank (BAA/AW), music (AST) and title text (MSBT) at every start, on a
  background thread (`crates/look/src/assets.rs`, `crates/formats/src/*`). Files over 48 MiB are
  skipped during the search.
- Nothing game-derived is written to disk in normal use; only explicit command-line dumps write
  PNG/WAV (`launcher/src/main.rs:160-217`).
- **There is no built-in look.** Without a body font and button art from the game, the launcher
  does not open; it asks for the game folder or a disc image until it gets one, or quits
  (`launcher/src/app.rs:187-238`). A failed reload keeps the previous look.
- An optional `launcher-theme.toml` beside the settings can point any slot at another asset of the
  game.

## Settings shared by launcher and game

- One TOML file (`%APPDATA%\sb4-recomp\settings.toml` or the XDG equivalent), one serde struct in
  the `sb4-settings` crate that both the launcher and the game link (`crates/settings/src/lib.rs`).
- `SCHEMA_VERSION = 4` with ordered `from_version_N` migrations; a file that does not parse keeps
  every key that parses on its own (`usable_part`); values are clamped after loading.
- Unknown keys are **not** kept: saving re-serializes the struct. A file that cannot be read is
  copied to `settings.unreadable.toml` before it is replaced, and the player is told.
- Writes: temporary file named with the process ID, fsync, rename ("launcher and game may be
  writing at the same moment").
- Two writers: the launcher polls the file's modification time each second and takes a table from
  disk only when it has no unsaved change in that table; the game reloads and applies only its own
  before-and-after difference (`Settings::apply_changes`). The launcher saves a moment after the
  last change, never while a slider is held.
- The in-game settings menu is the launcher's own egui settings screen, drawn inside the game's
  renderer: the same code on both sides.

## First-time setup (`tools/sb4`)

- One program asks every question first (folder, game, key, what to install, optional parts,
  shortcuts), checks disk space, then works without further input (`tools/sb4/src/setup.rs`).
- The game is found beside the program, in the current folder and in Downloads, Desktop, Documents
  and the home folder (one level deep). It is identified by its 6-byte game ID only: **no image
  hash** is checked.
- Extraction is atomic: into `extracted.partial` with a marker, then renamed. A folder in the way is
  moved aside (`extracted.old-N`), never deleted.
- Disk space counts only what is missing. Further checks before work starts: the build tool is
  present, path length on Windows, and that the program files are not in use.

## Local recompilation

- `sb4-recomp` turns the game's executable and a small declarative config into Rust (one function
  per guest function, split into about 96 crates). Files are written only when their content
  changed, so the next `cargo build` is incremental.
- **The player's PC needs Rust 1.95 or newer.** If it is missing, setup downloads `rustup-init`,
  checks its published SHA-256 and runs it ("about 1 GB"). On Windows it can install the MSVC Build
  Tools through `winget` (about 5 GB); on Linux, distribution packages through pkexec or sudo. Each
  install needs an explicit yes.
- The build prints `==> [n/m] step` headings that the setup window and the updater parse; common
  failures (disk full, file in use, path too long, no linker, network) become plain advice.
- A step is skipped when a SHA-256 stamp over its inputs (including the tool's own executable)
  matches **and** its key outputs exist (`tools/sb4/src/build.rs:536-554`).
- Cancelling ends the whole process tree (a Windows Job Object; process groups on Unix).

## Updates

- The launcher updates only git checkouts: `git ls-remote` for `v*` tags, fast-forward only,
  refused with local edits; then `cargo build` and the local game build. Setup-made folders are
  updated by running a newer setup program **(docs only)**.
- **No signature or hash verification** of tags, commits or releases anywhere in the update code.
- The transaction is careful: a lock file with a heartbeat, a saved from/to state, running programs
  renamed to `*.old` with a copy left in place, put back on failure with `git reset --keep`, and
  leftovers settled at the next start. Rollback does not restore the generated code or build cache.

## Saves

- Backups before every change: the last 10 automatic ones, manual ones forever. Writes go to a new
  file, are synced, read back, compared and renamed (`launcher/src/saves.rs`).

## Optional components

- **HD textures** (`tools/hd-pack`): burn 0.22 on Vulkan or Metal, ESRGAN-family models downloaded
  from pinned URLs with SHA-256, `.pth` read without running pickle code, BC7 DDS with mips.
  Builds into `pack.next`, then swaps with `pack.old`; one build at a time; a failure keeps the
  previous pack. Half precision is used only when it matches full precision on a test picture.
- **DLSS, FSR 3, XeSS**: never in the repository; downloaded at build time from pinned URLs with
  size and hash checks, only the needed files plus their licence files extracted. DLSS libraries
  are checked for NVIDIA's signatures when loaded.

## Shaders

- WGSL is compiled to SPIR-V ahead of time and committed; a test fails when one is stale. At run
  time a generic pipeline is used until the specialised one is compiled in the background. The
  driver pipeline cache is a file with a header (magic, version, shader hash) checked against the
  GPU's vendor, device and `pipelineCacheUUID`, written atomically.

## Releases

- One workflow (macOS setup program, started by hand). The build job is read-only; a separate job
  that runs no project code uploads assets and `SHA256SUMS.txt`. Windows and Linux setup programs
  are built on the maintainer's PC **(docs only)**. No code signing; checksums are not signed.

## Platform claims (its README)

Windows: played through. Linux and macOS: experimental; Linux builds and passes its tests, the game
ran headless but not yet with a window and a GPU **(docs only)**.

## Licence

FaceShip is GPL-3.0-or-later, like Recomp Hub, so code could legally be combined. We still copy no
code: its code is specific to one game and one UI toolkit, and Recomp Hub reimplements the ideas in
its own crates. The DLSS, FSR and XeSS SDKs keep their own licences and are not part of either
project's source.

## What Recomp Hub takes, and what it does not

See `docs/INTEGRATION_PLAN.md` for the comparison with each Recomp Hub system and the decisions.
