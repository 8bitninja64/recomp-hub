# Architecture and decisions

## Shape

```
apps/recomp-hub  ── UI (Slint), controller thread, file browser, wiring
      │            ui_logic: palette/contrast, layout rules, on-screen keyboard, focus memory
      │            ui_harness: headless snapshots, accessibility and focus tests
      ▼
crates/hub-update       game updates from GitHub Releases (verify, extract, transaction, rollback)
crates/hub-mods         the game's own mod system (scan, add, remove, switch, recover)
crates/hub-diagnostics  installation check, redacted report, diagnostic ZIP, repairs
crates/hub-i18n         embedded gettext catalogs, tr!/trn!, plural rules, system language
      │
      ▼
crates/hub-core  ── GameContext (manifest + folder + path templates)
      │            state      per-game JSON in Recomp Hub's own data folder (atomic writes)
      │            verify     input checks: kind, extension, required files, known dumps
      │            install    copy the release folder to a chosen place, verified file by file
      │            prepare    the game's own preparation step + progress protocol
      │            launch     program resolution, confinement, spawning, exit classification
      │            status     Ready / SetupRequired / Problem, from facts on disk only
      │            ini        value edits that keep comments, plus a one-time backup
      │            theme      colors and pictures from layers (docs/THEME_SYSTEM.md)
      │            options, online, net, safe_mode, shaders, system, instance (hub.lock)
      ▼
crates/hub-manifest ── schema types, template parser, validation (no I/O beyond reading the file)
                       compat: recomplauncher.json (format 1) -> manifest

tools/  test-game (fixture), i18n (catalog tool), make-icons, package (release archives)
```

The UI never makes decisions the core can make. Everything in `hub-core` is tested without a
window, including end-to-end runs against `tools/test-game`.

Game-specific behavior is data (the manifest), not code. A game that needs more than the manifest
can describe gets a thin adapter later. That will not happen before two games need the same thing.

## Decisions

### D1 UI toolkit: Slint (Rust), not Tauri or Electron (2026-12-16)

Considered: Slint 1.19, Tauri 2 (Tauri 3 is still alpha), egui/iced, Electron.

- **Steam Deck Game Mode:** Tauri renders through WebKitGTK on Linux. WebKitGTK needs the right
  version on the host, is heavy, and has known GPU-compositing problems under gamescope. Slint
  draws with its own OpenGL renderer through winit. It also has a software-renderer fallback.
- **Size and startup:** one native executable with no web runtime and no JavaScript bundle.
- **Controller-first focus:** Slint has real focus handling (FocusScope, Tab order). Directions
  are mapped to that one focus chain, so keyboard and controller behave identically.
- **Accessibility:** Slint uses AccessKit (Windows UIA, Linux AT-SPI). This gives basic
  screen-reader semantics. Since Phase 5 every control sets roles and labels (checked by the UI
  harness, and once in a Windows UI Automation dump); nobody has listened to it with a screen
  reader yet.
- **License:** Slint is GPLv3, royalty-free (with attribution) or commercial. Recomp Hub is
  GPL-3.0-or-later, which is compatible.
- **Cost:** Slint's markup is less widely known than HTML/CSS. Slint does not scroll to the
  focused control, so `ScrollPage` does this itself.
- egui/iced: weaker accessibility and theming for this "console-like" look. Electron was rejected
  for size, memory and startup.

### D2 Controller input: gilrs, not SDL3 (2026-12-16)

gilrs 0.11 is pure Rust: Windows.Gaming.Input/XInput on Windows and evdev on Linux. That means no C
library to build or ship. Steam Input exposes virtual XInput/evdev pads, so the Steam Deck works.
A known SDL2 problem (raw-input pads need the message pump, so SDL on a worker thread loses
Xbox pads) does not apply to gilrs's backends, but it is still a reason to test real pads on
Windows. SDL3 stays an option if gilrs misses devices. Not yet verified with physical controllers.

### D3 In-app file browser instead of system dialogs (2026-12-16)

System dialogs (portals, GTK) often do not appear in Steam Deck Game Mode, and they are hard to
use with a controller. The browser lists places (home, drives, `/run/media` SD cards), filters by
the input's extensions, and offers "Use this folder" only for folders that qualify. It never writes.

### D4 Games are integrated through their existing launcher contract (2026-12-16)

The first real game already implemented `--prepare --disc=` with `progress` lines and a
`game_code.ready` marker, and read its settings file and `mods/` next to the executable. Its
manifest uses exactly those, and **sets none of the game's own data-folder overrides**. As a
result, a run through Recomp Hub and a direct run of the game share saves, settings and compiled
code. Nothing in the game's repository was changed for this.

Its Linux AppImage build keeps the settings file and `mods/` in its data folder, not next to the
AppImage. Since Phase 4 the manifest names those locations (`paths.config_appimage`,
`paths.mods_appimage`) and `GameContext::config_path()` / `mods_path()` pick them when the
program that would be launched is a `*.AppImage` file (docs/PHASE4_DESIGN.md). The game's
own environment overrides stay unused: they would make the
in-game menu and the INI disagree.

### D5 One settings source of truth

Recomp Hub owns only its own state: chosen inputs, setup progress, launcher preferences. Game
settings stay in the game's file. Presets edit values in place and keep comments and unknown
keys. Recomp Options (in-game) and Recomp Hub therefore never disagree. A preset is shown as
selected only if the file currently holds all its values.

Since Phase 4 every writer of the game's file (graphics presets, Recomp Options, online setup,
mod switches, Safe Mode) uses the strict rules of `hub_core::ini`: a key the file holds
ambiguously is shown as "Cannot be read safely" and never written, and presets and option rows
share one matcher (`options::current_choice`).

### D6 Direct launch waits for the game

With "Skip the launcher", Recomp Hub starts the game without a window and waits
for it to exit. Steam (on Windows it tracks only the launched process) therefore sees one
session. If the game fails within 4 s, the launcher window opens with the error.

The way back is a file, not a command: the game gets `RECOMP_HUB_RETURN` (a path in Recomp Hub's
data folder). If that file exists when the game has ended, the same Recomp Hub process opens its
window, whatever "Skip the launcher" and "While playing" say. Recomp Hub never reads the content.

### D7 Localization: one gettext catalog for Slint and Rust (2026-12-17)

Considered: Slint's bundled gettext translations plus a small own crate, Fluent (`fluent-rs`),
the `gettext` / `tr` crates, runtime `.po` files next to the program.

- **One catalog.** Slint 1.19 compiles `@tr("...")` against bundled `.po` files
  (`slint_build::CompilerConfiguration::with_bundled_translations`). The Rust side uses the same
  files through `crates/hub-i18n` (`tr!`, `trn!`), so a message is translated once. Slint is
  built with `DefaultTranslationContext::None`, so a msgid means the same in both.
- **Embedded, no file reads.** `hub-i18n` embeds the `.po` files with `include_str!` and parses
  them once. Nothing is loaded from disk at run time, so a damaged or planted catalog next to the
  program cannot change the text. Missing or fuzzy translations show the English text, never an
  empty string.
- **Checked at compile and test time.** `tr!`/`trn!` check their named placeholders at compile
  time; `tools/i18n` (`extract`, `merge`, `check`, `pseudo`) runs its check as a normal test, so
  CI fails on a stale template, a placeholder mismatch or a wrong plural header.
- **Gettext over Fluent:** Slint already speaks gettext, and translators know `.po` tools.
  Fluent would have needed a second catalog for the window.
- **Language choice:** Settings > Language (System, English, Deutsch, Français, Español,
  Italiano). System: Windows `GetUserDefaultLocaleName`; Unix `LC_ALL`, `LC_MESSAGES`, `LANG`.
  Switching applies at once (`slint::select_bundled_translation` plus the Rust language).
- **Pseudo-locale** `x-pseudo` (accented, about 40% longer) is generated from the template and
  bundled for tests and `RECOMP_HUB_PSEUDO_LOCALE=1`; it is never in the language list.
- **Cost / gaps:** text from a game's manifest and the detail of errors from the core crates
  stay English (a translated lead sentence is shown before them); log files stay English. The
  four shipped languages are machine-drafted (docs/TRANSLATING.md).

### D8 Packaging and release (2026-12-17)

- **Portable archives, no installers.** Windows: `recomp-hub-<v>-windows-x64.zip`; Linux:
  `recomp-hub-<v>-linux-x64.tar.gz` and `recomp-hub-<v>-x86_64.AppImage`. Recomp Hub lives next to
  a game, so an installer would add nothing. MSI/NSIS, Flatpak and macOS are out of scope.
- **Own `tools/package`** makes the archives reproducibly (fixed order, owner, modes and times
  from `SOURCE_DATE_EPOCH`), reads every archive back before naming it, and writes `SHA256SUMS`.
- **Windows resources written by `build.rs`** as a `.res` file (icon group, version information,
  application manifest with PerMonitorV2 DPI awareness, long paths and `asInvoker`), not by the
  `winresource` crate: it was not available offline, and the MSVC linker takes `.res` files
  directly. `package check-exe` checks the result in CI.
- **AppImage** is built in CI only, on ubuntu-22.04 (glibc that SteamOS can run), with
  appimagetool 1.9.1 and the type2 runtime 20251108, both pinned by URL and SHA-256 (the old
  AppImageKit release 13 download is gone). The type2 runtime needs a FUSE mount helper on the
  player's system, or `--appimage-extract-and-run`. Run as an AppImage, Recomp Hub treats
  the folder of the `.AppImage` file as its own folder (it reads `$APPIMAGE`).
- **Release workflow** (`.github/workflows/release.yml`): a `v*.*.*` tag makes a **draft**
  release after checking tag, workspace version and changelog; a person publishes it. Signing of
  `SHA256SUMS` with minisign is optional and never faked; `package sign` (tools/package, the
  minisign crate) signs and verifies the signature before naming it. Archives are reproducible
  for the same program; the program itself is not bit-reproducible (Windows links with
  `/Brepro`, but code bytes and build paths still differ between builds). Third-party notices come from
  `cargo about`; `cargo deny check licenses` keeps dependencies compatible with
  GPL-3.0-or-later.
- **Recomp Hub does not look for its own releases.** It is updated with the game (a game's update
  replaces the launcher and manifest when its package brings new ones, PHASE2_DESIGN.md "The
  launcher and its manifest") or by hand.
- **One Recomp Hub per game** (`hub.lock`, held while running, released by the OS after a crash),
  so two windows never write the same game's files.
- Details and steps: docs/RELEASING.md, docs/PHASE5_DESIGN.md sections 7-8.

### D9 Themes from layers, game art made by the game (2026-12-18)

FaceShip decodes its game's formats inside the launcher (docs/FACESHIP_RESEARCH.md). Recomp Hub
stays game-agnostic: the game's own program may write pictures from the player's files, which the
manifest names in `[artwork.prepared]`. `hub_core::theme::resolve` picks colors from a built-in
theme or the game, plus the player's accent. It picks each picture from the player's choice, then
the game-made pictures, then the release's art. Every picture is size-checked before decoding, and
it falls back to the next layer, with the reason logged. Details: docs/THEME_SYSTEM.md.

### D10 Reading `recomplauncher.json` (2026-12-18)

Several recompilations already publish `recomplauncher.json` (format 1). Recomp Hub translates it
into its own manifest when no `recomp-hub.toml` exists (`hub_manifest::compat`), instead of
inventing a second contract. The result passes the same validation. Unclear parts are left out
and listed, never guessed. An imported game gets a data folder of its own through
`RECOMPLAUNCHER_DATA`, which is what that format expects. This differs from D4 on purpose: a
hand-written manifest is how a game shares files with direct starts. Details: docs/MANIFEST.md.

### D11 Installer first, then the game's launcher (2026-12-20)

Asked for by the owner. Until setup is finished Recomp Hub is an installer: only the setup pages,
under its own name. After that the window is the game's launcher: the game's logo, art, font and
menu style, with every settings page as a menu entry. The manifest's option categories are the
menu, so "Cheats" or "Sound" need no code.

- **Installing is copying** (`hub_core::install`): verified, never over existing files, the source
  left alone. No registry entries, shortcuts or administrator rights; this keeps D8 (no system
  installers). The game's state records `from` and `to`, so the first folder opens the copy.
- **Opening a page replaces the menu**; Back returns to the same entry. One focus chain stays
  enough for controllers.
- **Fonts** use Slint's unstable fontique feature, held at 1.19.x and kept in `fonts.rs`.

## Error and honesty rules

- `Status::Ready` requires that the program exists inside the folder, every chosen input
  still exists with the same size and time, and every `prepare.done` file exists.
- Preparation succeeds only with exit code 0 **and** its result files present.
- A game that exits with an error within `START_GRACE` (4 s) is "could not start", with its log path.
