# Recomp Hub

**One launcher. Every recompilation.** Recomp Hub is a native, controller-friendly launcher for
native PC ports and static recompilations. A game describes itself in a small `recomp-hub.toml`
manifest. Recomp Hub then provides first-time setup, verification of the player's own game files,
the game's one-time preparation step, settings, mods, updates, diagnostics and launching, all in
one consistent interface that works with a controller, a keyboard or a mouse.

> Open Recomp Hub → complete setup if necessary → Play.

Recomp Hub is not a web app. It is written in Rust with a [Slint](https://slint.dev) interface,
drawn directly by the GPU. No browser engine is involved. It never includes or downloads game
data: the player brings their own copy.

![Home screen](docs/images/home.png)

## Status

Version 0.1.0 is the first public release, a preview ([Releases](https://github.com/8bitninja64/recomp-hub/releases)). Five development phases are
done in code and tests. **Much of the interface has only been checked by automated tests and
rendered images, not by people using it**: the details are in [docs/STATUS.md](docs/STATUS.md).
In short:

- Tested automatically on Windows 11 and Linux (WSL2 Ubuntu): manifest validation, setup,
  preparation, launching, updates against a local server, mods, settings writes, diagnostics,
  translations, packaging, and every screen rendered headless at five window sizes.
- Used by a person in a real window: only the Phase 1 screens on Windows.
- **Not tested yet:** a physical controller, a Linux desktop window, a Steam Deck, a screen
  reader, a real game update from GitHub.

## Features

| Feature | What it does | Phase |
| --- | --- | --- |
| Manifest | `recomp-hub.toml`, strictly validated untrusted data; no field can run a command | 1 |
| Home | Game name or logo, artwork, status (Ready to Play, Setup Required, Installation Problem), Play | 1 |
| Guided setup | Welcome, where to install, your game files, preparation, controller, graphics, shaders, ready; resumes after interruption. The launcher opens after it | 1 |
| Install location | Copies the game to the folder the player chooses, every file checked; never over existing files | 5 |
| Game look | The game's logo, artwork, font and menu style, from its release or made from the player's files | 5 |
| Compile Shaders | Runs the game's own shader step ahead of play, in setup or from the menu | 5 |
| File verification | Size, CRC-32 and SHA-256 against known dumps; folder requirements | 1 |
| Preparation step | Runs the game's own one-time step with progress and Cancel; success only when its result files exist | 1 |
| Play | Start-failure detection with the log path; Minimize, keep open or close Recomp Hub while playing | 1 |
| Skip the launcher | Skips the window and waits for the game, so Steam sees one session (`--show-hub` to get the window back) | 1 |
| Graphics presets | Written into the game's own settings file, keeping comments, with a one-time backup | 1 |
| In-app file browser | Works with a controller and in Steam Deck Game Mode, where system dialogs often do not | 1 |
| Game updates | From the game's GitHub Releases: SHA-256 checked, optional minisign signature, safe extraction, one transaction, return to the previous version | 2 |
| Diagnostics | Installation check, redacted report preview, diagnostic ZIP (never sent anywhere), repairs with a second press to confirm | 2 |
| Safe Mode | Play once with mods or extras off; the settings are put back afterwards | 2 |
| Shader cache | Size shown, cleared on request or when the graphics driver changed | 2 |
| Mods | The game's own mod system: add mods you already have, switch, order, remove to a recoverable store, conflicts, what the game loaded last time | 3 |
| Game settings | Display, graphics, sound, cheats... as the launcher's menu: the game's own settings, the same keys its in-game menu writes, read back after every write | 4 |
| Multiplayer setup | Online on/off, network choice, this PC's address (VPN aware), online name, firewall guidance; nothing is sent | 4 |
| Languages | English, Deutsch, Français, Español, Italiano (machine-drafted, review welcome), or the system language | 5 |
| Accessibility | Screen-reader roles and labels, on-screen keyboard, focus restoration, reduced motion, high contrast, 4.5:1 text contrast also for game themes | 5 |
| Interface size | Automatic (follows the window) or 75-200%; compact and ultrawide layouts | 5 |
| About | Version, build, license, third-party licenses, source code link | 5 |
| Support link | A game's optional, voluntary support link, only in Game Info and About, shown before it opens; can be hidden | 5 |
| Buy me a coffee | Recomp Hub's own voluntary Ko-fi link on the main screen; shows the address and a QR code (for a phone) before anything opens; hidden with Show support links | 5 |
| Join 8bitninja64 on Discord | The developer's Discord server, beside the coffee button; shown before it opens, hidden with Show support links | 5 |
| One window per game | A second Recomp Hub for the same game says so and starts nothing | 5 |
| Packages | Windows ZIP, Linux tar.gz and AppImage, SHA256SUMS (made by CI; not released yet) | 5 |

Recomp Hub hides what a game does not offer or what is not implemented; it has no placeholder
buttons.

| | |
| --- | --- |
| ![Setup: preparing the game](docs/images/setup-prepare.png) | ![Settings](docs/images/settings.png) |
| ![Diagnostics](docs/images/diagnostics.png) | ![Recomp Options](docs/images/options-page.png) |

(Screenshots: the UI tests' layout snapshots at 1280x800 in English, filled with sample data for
"Example Game", not a real game.)

## Install (players)

Recomp Hub runs from the game's folder. Many ports will ship it with the game; otherwise:

**Windows (x64; tested on Windows 11)**

1. Unpack `recomp-hub-<version>-windows-x64.zip`.
2. Copy `recomp-hub.exe` into the game's folder (next to the game's own `.exe`).
3. The folder needs a `recomp-hub.toml`. If the game does not include one, copy the game's
   manifest from `adapters/` in the ZIP, or start from `adapters/generic/recomp-hub.toml`
   (docs/ADDING_A_GAME.md).
4. Start `recomp-hub.exe`. Windows SmartScreen may warn, because the program is not signed with a
   code-signing certificate.

**Linux (x64)**

- tar.gz: unpack it and copy the `recomp-hub` program into the game's folder, with the game's
  `recomp-hub.toml` as above.
- AppImage: put `recomp-hub-<version>-x86_64.AppImage` into the game's folder, make it executable
  (`chmod +x`) and start it. It treats the folder it is in as its own. It needs libfuse2 on the
  system, or start it with `--appimage-extract-and-run`.

**Steam Deck / SteamOS**

1. In Desktop Mode, put the Linux program or the AppImage into the game's folder as above (the
   SD card works).
2. In Steam: *Add a Game* > *Add a Non-Steam Game*, choose Recomp Hub.
3. In Game Mode, start it from the library. Steam Input presents the Deck's controls as an
   ordinary controller, which Recomp Hub reads like any other (not yet tried on a Deck).
4. Optional: turn on *Skip the launcher*. Recomp Hub then starts the game
   without showing its window, waits for it and exits with it, so Steam sees one session. Add
   `--show-hub` to the launch options to see the launcher again.

Recomp Hub finds the manifest next to itself, in the current folder, or in the last game folder
it opened. `recomp-hub --game <folder>` names the folder; without one it offers to choose it.

Player guide: [docs/USER_GUIDE.md](docs/USER_GUIDE.md). Controls: D-pad or left stick move, A
(Cross on PlayStation, A on Nintendo) selects, B goes back; on a keyboard the arrows move, Enter
selects, Esc goes back, and Ctrl with + / - / 0 changes the interface size.

## For port maintainers

[docs/ADDING_A_GAME.md](docs/ADDING_A_GAME.md) walks through a manifest with the test game and
explains how to ship Recomp Hub with a port. The full schema is
[docs/MANIFEST.md](docs/MANIFEST.md); templates are in `adapters/`.

## Building

Rust 1.88 or newer (developed and tested in CI with 1.100.1).

```
cargo run --release -q -p package -- build   # release program without this PC's folder names
cargo test --workspace
```

A plain `cargo build --release -p recomp-hub` works too, but the program then contains the
building PC's folder paths, including the user name; do not share such a build.

Linux needs `libudev-dev libxkbcommon-dev libfontconfig1-dev libwayland-dev libasound2-dev`
(Debian/Ubuntu names). The program itself then needs `libasound.so.2` (ALSA) and, on X11,
`libxkbcommon-x11.so.0` (Debian/Ubuntu: `libxkbcommon-x11-0`). Most desktop systems have both.

To try the launcher without any game data, use the test fixture (see
[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)).

## Layout

```
crates/hub-manifest      recomp-hub.toml schema, parsing, validation
crates/hub-core          game context, setup state, verification, prepare step, launching,
                         settings files, Recomp Options, online setup, Safe Mode, single instance
crates/hub-update        game updates from GitHub Releases
crates/hub-mods          the mod manager
crates/hub-diagnostics   installation check, redacted reports, diagnostic ZIP, repairs
crates/hub-i18n          translations for the Rust side (tr!, trn!)
apps/recomp-hub          the application (Slint UI in ui/, translations/, controller input)
adapters/                manifests: generic template
examples/test-game       demo manifest for the test fixture
tools/test-game          test fixture that behaves like a native port (not a game)
tools/i18n               translation catalog tool (extract, merge, check, pseudo)
tools/make-icons         renders the icon sizes from assets/icon/recomp-hub.svg
tools/package            release archives and SHA256SUMS
packaging/linux          .desktop file and AppStream metainfo
docs/                    specification, architecture, decisions, status, guides
```

## Documentation

- Players: [USER_GUIDE.md](docs/USER_GUIDE.md)
- Port maintainers: [ADDING_A_GAME.md](docs/ADDING_A_GAME.md), [MANIFEST.md](docs/MANIFEST.md)
- Contributors: [CONTRIBUTING.md](CONTRIBUTING.md), [DEVELOPMENT.md](docs/DEVELOPMENT.md),
  [ARCHITECTURE.md](docs/ARCHITECTURE.md), [DESIGN_SYSTEM.md](docs/DESIGN_SYSTEM.md),
  [TRANSLATING.md](docs/TRANSLATING.md), [RELEASING.md](docs/RELEASING.md)
- State of things: [STATUS.md](docs/STATUS.md), [CHANGELOG.md](CHANGELOG.md)
- Security: [SECURITY.md](SECURITY.md)

## Principles

- A manifest is data. It holds no commands. Programs must be executables inside the game
  folder, and paths cannot leave their folders. See [docs/MANIFEST.md](docs/MANIFEST.md#security-rules).
- Nothing is shown as done until it is checked on disk.
- Player files are never silently replaced. A settings file gets a one-time backup first.
- No game data is ever included or downloaded.
- The game must keep working without Recomp Hub.
- No telemetry. The only network traffic is the game-update check against GitHub (automatic
  once a day only when the player turned it on) and links the player opens.

## License

GPL-3.0-or-later. Slint is used under its GPLv3 license option. The licenses of the libraries
Recomp Hub is built with are in `THIRD_PARTY_NOTICES.txt` in the release packages and in
Settings > About.
