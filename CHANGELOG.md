# Changelog

All notable changes to Recomp Hub are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

The release workflow uses the section whose heading is the released version
(`## [x.y.z] - YYYY-MM-DD`), so rename `[Unreleased]` when making a release (docs/RELEASING.md).

## [Unreleased]

## [0.4.1] - 2026-12-31

### Fixed

- Recomp Hub ends with exit code 1 when its window cannot be opened because OpenGL is missing
  (seen on Linux). It ended with 0, so a game that had started it could not tell and nothing
  appeared.

## [0.4.0] - 2026-12-29

### Added

- "Join 8bitninja64 on Discord" on the main screen, beside "Buy me a coffee". It shows the address
  and a QR code before anything opens, and Settings > Show support links hides both.

## [0.3.0] - 2026-12-28

### Changed

- A game's update now also replaces the launcher and `recomp-hub.toml` when the release brings new
  ones, in the same transaction as the game's files, and "Return to the previous version" brings
  the old ones back. Recomp Hub then offers a restart. A new launcher is installed only when it
  starts on the player's system, a new manifest only when it is for the same game. A game keeps
  either file by listing it in `updates.preserve`. Players on 0.2.0 or older need to install one
  release of their game by hand first; see docs/ADDING_A_GAME.md.
- An update that was cut off is undone before Recomp Hub looks for the game's manifest.

## [0.2.0] - 2026-12-26

### Added

- The launcher goes by the game's own name: with a game open it is "<game> Launcher" (for example
  "Tenchu Z Launcher", translated) in its window title, header, footer, headings and texts, so
  every game ships it as its own launcher. `launcher_name` in a game's `[game]` section picks
  another name. About still says it is built on Recomp Hub (GPL-3.0-or-later). The program may
  also be renamed (`launcher.exe`); see docs/ADDING_A_GAME.md.

## [0.1.0] - 2026-12-26

First public release, a **preview**. Not yet tried with physical controllers, on a Steam Deck or
on SteamOS; the German, French, Spanish and Italian translations are machine-drafted and not yet
reviewed by native speakers; and this release is not signed (check the files against
`SHA256SUMS`). What has and has not been checked is in
[docs/STATUS.md](https://github.com/8bitninja64/recomp-hub/blob/main/docs/STATUS.md).

It contains the five development phases below.

### Phase 5: polish and distribution

#### Added

- "Buy me a coffee" on the main screen: Recomp Hub's own voluntary Ko-fi link, hidden with
  Settings > Show support links (now always offered). Every "open this address" step also shows
  the address as a QR code, drawn by the program (`qrcode` crate), to open it on a phone.
- `package build` makes the release program without the building PC's folder paths (which carry
  the user name) and refuses one that still contains them; `package check-paths` checks any
  program. CI and the release workflow build with it.

- Install location (manifest `[install]`): setup copies the game to the folder the player chooses
  and checks every file; the first folder then opens the installed copy.
- A way back from the game: a game can offer "Open Launcher" (`RECOMP_HUB_RETURN`), also when the
  launcher is skipped. "Launch directly into the game" is now called "Skip the launcher".
- The window opens completely inside the screen's free area (Windows).
- Compile Shaders, in setup and in the launcher's menu, for games with a shader step.
- The game's font (`artwork.font`, `artwork.prepared.font`) and menu style (`[theme] corners`,
  `selection`, `capitals`).
- Original Recomp Hub icon (`assets/icon`), generated PNG sizes and a multi-size Windows `.ico`
  (`tools/make-icons`); Windows builds embed the icon, version information and an application
  manifest (per-monitor DPI awareness v2, long paths).
- Release packaging (`tools/package`): reproducible Windows ZIP and Linux tar.gz with fixed file
  order and times, an AppImage folder, and `SHA256SUMS`.
- Linux desktop integration: `.desktop` file and AppStream metainfo
  (`io.github._8bitninja64.RecompHub`).
- Release workflow: version check, tests, release builds, third-party notices, packages,
  AppImage, checksums, an optional minisign signature (made and verified by `tools/package`,
  only when the signing key is configured), and a draft GitHub release (a person publishes it).
- CI: clippy with warnings as errors and a license check (`cargo deny`).
- Languages: German, French, Spanish and Italian (machine-drafted, review welcome), chosen in
  Settings > Language or taken from the system; one gettext catalog for the window and the
  program (`crates/hub-i18n`, `tools/i18n`), and a pseudo-locale for testing
  (`RECOMP_HUB_PSEUDO_LOCALE=1`).
- Accessibility: roles and labels for screen readers, an on-screen keyboard for text fields
  without Steam, focus returns to where it was, controller prompt glyphs per controller style,
  system reduced-motion and high-contrast preferences on first run (Windows), contrast of at
  least 4.5:1 also for game themes.
- Interface size "Automatic" (the default for new settings), compact and ultrawide layouts,
  restrained animations that reduced motion turns off.
- Settings > About with version, build, license, third-party licenses and source link; the
  game's support link only in About and Game Info, opened after showing its address, and a
  "Show support links" setting.
- One Recomp Hub per game: a second one says the game is already open and starts nothing.
- The window icon comes from the game's manifest, else the Recomp Hub icon.
- Diagnostics: network adapter names and descriptions are hidden in reports, and a manifest can
  declare `[diagnostics] redact` patterns for game-specific secrets.
- UI tests without a display: layout snapshots of every screen in English, German and the
  pseudo-locale, and an accessibility and focus check.
- This changelog.

#### Changed

- Reduced motion starts off on a first run; it is no longer taken from Windows "Show
  animations", which stopped every animation on PCs set for speed. High contrast is still taken
  from the system. The Ko-fi mug on "Buy me a coffee" now always plays (still under reduced
  motion).
- Until the game is set up only setup is shown. After it the launcher opens: the logo at the top
  left, the artwork, and the game's settings pages, Multiplayer, Mods, Compile Shaders and Updates
  as its menu. They are no longer under Settings.

#### Fixed

- The Mods screen's worker threads write to the Recomp Hub log.

### Phase 4

#### Added

- Manifest `[options]` and `[online]` sections with strict validation: one key per row,
  plain-ASCII values, no case-variant keys or sections, https-only links, and a settings file of
  type `.ini`/`.cfg` when Recomp Hub writes to it.
- Recomp Options: row states read with the strict INI rules, writes read back, refused while the
  game runs or Safe Mode holds the key; reset per category with a confirm step.
- Multiplayer setup: this PC's IPv4 adapters (read only, no traffic), VPN and "Automatic" address
  chosen like the game does, Steam running check, firewall guidance only.
- `paths.config_appimage` / `paths.mods_appimage` for games shipped as AppImage.
- Settings > Recomp Options and Settings > Multiplayer screens.

#### Changed

- Safe Mode uses the strict INI rules; a damaged restore record is reported, never shown as
  restored.
- Diagnostics redact online names and IPv6 addresses.

### Phase 3

#### Added

- Mod manager (`hub-mods`): mod kinds described by the manifest, scan without following links,
  byte-preserving `mods.ini` read/write with read-back, checked add of ZIPs and folders (no
  programs or scripts, no unsafe names), remove to a store with Put back, Delete for good with
  confirmation, load order, conflicts, last-run report, journal and recovery.
- Strict INI reader/writer that refuses files a game could read differently and verifies every
  write.
- Manifest `[mods]` section with validation.
- Settings > Mods screen; recovery of interrupted mod changes at start-up.

### Phase 2

#### Added

- Updater (`hub-update`): GitHub releases over HTTPS (fixed hosts), resumable download with
  required SHA-256 and optional minisign signature, ZIP/tar.gz/tar.xz extraction with path and
  size checks, journaled install that keeps player files, version check, rollback, and recovery
  of interrupted installs.
- Diagnostics (`hub-diagnostics`): checks, a redacted report and a local diagnostic ZIP (nothing
  is uploaded); cache and settings maintenance with confirmation.
- System information, shader cache clearing on driver change, and Safe Mode with restore.
- Manifest sections `[updates]`, `[safe_mode]`, `[shaders]` and `[diagnostics]`.
- Updates and Diagnostics screens; the automatic update check is off by default.

### Phase 1

#### Added

- Manifest schema 1 (`recomp-hub.toml`) with strict validation: confined paths, no scripts,
  https-only links, known placeholders.
- Core services: game context and path templates, setup state, verification of the player's game
  files (size, CRC-32, SHA-256), the game's own preparation step with progress, launching with
  start-failure detection, and graphics presets written into the game's own settings file.
- Launcher window (Slint): Home with status and Play, resumable setup wizard, in-app file
  browser, launcher settings, Game Info, controller navigation (gilrs), interface size fitted to
  the window, reduced motion and high contrast.
- "Launch directly into the game" for Steam and Steam Deck.
- CI for Windows and Linux.
