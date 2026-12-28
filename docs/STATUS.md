# Status

## Phase 1: working foundation

| Item | State | Evidence |
| --- | --- | --- |
| Manifest schema 1, validation | done | 13 manifest tests |
| Core services (context, state, verify, prepare, launch, status, INI) | done | 13 core tests + 5 end-to-end with the fixture |
| Launcher window: home, setup, settings, info, graphics, file browser | done | built; run by the user on Windows 11 ("looks good") |
| Interface size larger than the window | fixed | scale limited to fit the window, focus-following scroll pages, Ctrl +/-/0. **Needs a visual check** |
| Controller navigation | implemented | style detection unit-tested; used in a real window on Linux with a virtual pad (2026-12-20, "Linux window and controller pass"); **not yet tested with a physical pad**, nor with any pad on Windows |
| Windows x86-64 build + tests | pass | `cargo test --workspace` on Windows 11, Rust 1.100.1 |
| Linux x86-64 build + tests | pass | WSL2 Ubuntu, native Linux build (not Proton), 36/36 incl. symlink-escape test |
| Linux window run (X11/Wayland) | X11 run under WSLg (2026-12-20) | see "Linux window and controller pass". **Wayland not run**: Slint always picks X11 under WSL. No real Linux desktop yet |
| SteamOS / Steam Deck | not yet tested | needs hardware: Game Mode launch, Steam Input, file browser on SD card |
| First real game with its manifest | run on Windows (2026-12-20) | setup, preparation, a preset, Play and quitting with the owner's disc and controller; see "First real game". Not a published release, not on Linux |

## Phase 2: updates, diagnostics, safe mode, shaders

| Item | State | Evidence |
| --- | --- | --- |
| Updater (GitHub releases, verified download, zip/tar.gz/tar.xz, transaction, rollback, recover) | implemented | 111 hub-update tests + 8 end-to-end update tests against a local server (`tools/test-game/tests/update_end_to_end.rs`) |
| Diagnostics (check, report, redaction, ZIP, maintenance) | implemented | 29 hub-diagnostics tests |
| Safe mode, shader cache, system info | implemented | hub-core tests (34 in total) |
| Updates / Diagnostics / report screens, Safe Mode play, shader check at launch | built | compiles, 14 app unit tests; **not yet run in the window** |
| Real GitHub over HTTPS | release check verified | `cargo test -p hub-update --test live_github -- --ignored` (2026-12-16): a real game's releases (v0.5.3) listed with SHA-256 for every asset; stable and experimental both offer its v0.5.3 Windows ZIP. A real download and install of a game release has not been run |

## Phase 3: mod manager

| Item | State | Evidence |
| --- | --- | --- |
| Manifest `[mods]` (kinds, toggles, switch, validation) | done | 38 hub-manifest tests (22 for `[mods]` and `paths.mods`), test-game manifest checked by tests |
| `hub-mods`: scan, game-exact ini read/write, checks, add/remove/switch/move, removed store, journal + recover, conflicts, last-run report | implemented | 103 hub-mods unit tests (Windows, incl. a real junction); Linux adds the symlink tests |
| Test game mod loader (`mods/files`, `mods.ini`, `[mods] file_mods`, zips by directory) | implemented | used by 8 end-to-end tests (`tools/test-game/tests/mods_end_to_end.rs`): add folder + zip, ini toggle, master switch, remove / put back / delete for good, Replace keeps the state, hostile zips and program folders refused with nothing written, move toggle round trip (same volume and simulated cross-volume), interrupted add recovered, ini bytes kept (CRLF, comments, part lines). Folder snapshots (path -> SHA-256) prove nothing else changed |
| Mods screen (Settings > Mods), confirmations, recovery at start-up | built | compiles, 33 app unit tests. **Run by hand on Windows** (2026-12-19, test game, 1180x780, keyboard and mouse): two mods with a shared file show both conflict notes; switching a mod off writes `mods.ini` and clears the notes; Remove asks first (Cancel focused), moves the mod to Removed, Put back restores it; the page scrolls to the focused button. **Not checked**: 200% on this screen, the close-while-busy refusal, a controller |
| A real game's `[mods]` | not yet run | needs a game release with mods support, the owner's game files and real mods |

## Phase 4: Recomp Options and online setup

Design: [PHASE4_DESIGN.md](PHASE4_DESIGN.md) (including "Settled during implementation").

| Item | State | Evidence |
| --- | --- | --- |
| Manifest `[options]`, `[online]`, `paths.config_appimage` / `mods_appimage` (validation) | done | 68 hub-manifest tests (accept and reject per rule, including the manifest-trust rules: settings file type, case-variant keys, ASCII values, links, direction characters, bare user data folders, size caps); the first real game's manifest (5 categories, 22 rows, defaults checked against the game's own defaults), test-game manifest and the generic template checked by tests |
| `hub_core::options` (states, Custom, Default, Unreadable, writes with read-back, text cleaning, reset, Safe Mode holds) | implemented | hub-core unit tests (`options::`) |
| `hub_core::online` + `hub_core::net` (addresses, VPN rule, Steam check, firewall text, setters with read-back) | implemented | hub-core unit tests (`online::`, `net::`); `getifaddrs` and `/proc` Steam check run on Linux (WSL), `GetAdaptersAddresses` on Windows (addresses matched `ipconfig` on the dev PC) |
| Options and online end to end with the real test game | pass | `tools/test-game/tests/options_end_to_end.rs`, 9 tests: choice and text rows seen by the game (`user/options-seen.txt`), file created when missing, Custom for a hand-edited value, Unreadable (inline-comment look, case-variant duplicate) with nothing written, reset to defaults, every online setter seen by the game, Safe Mode holds refuse writes and the restore is byte-exact (BOM, CRLF, no final newline), game-running refusal, AppImage path selection. Folder snapshots and exact bytes prove only the intended lines changed |
| Safe Mode on the strict INI rules | fixed | `safe_mode` uses `ini::Doc` / `write_atomic`; refuses ambiguous files before writing anything; byte-exact restore checked in hub-core tests and end to end |
| Linux AppImage settings and mods locations | fixed (path selection verified) | `GameContext::config_path()` / `mods_path()` used by options, online, presets, Safe Mode, Mods screen, mod switches, diagnostics; updater preserves both forms; on Linux the end-to-end test makes an executable `TestGame.AppImage` and checks that options write `{data}/TestGame.ini` and the mods kind uses `{data}/appimage-mods`. The test game itself reads only next to its program, so no game run reads the AppImage file; not tried with a real game AppImage |
| Settings > Recomp Options and Settings > Multiplayer screens; presets use `options::current_choice` | built | compiles, 51 app unit tests (17 for the view models). **Run by hand on Windows** (2026-12-19, test game, 1180x780, keyboard and mouse): a choice row opens its list and saves to `TestGame.ini`; the text field shows what will be saved and warns about a refused character; Reset lists what changes, focuses Cancel, and resets only rows with a default; Multiplayer lays out and scrolls to Back; at 200% the size is fitted to the window. **Not checked**: Steam keyboard, a controller |
| A real game's `[options]` / `[online]` | not yet run | needs a game release, the owner's game files, and for online a second PC or Steam |

## Phase 5: polish and distribution

Design: [PHASE5_DESIGN.md](PHASE5_DESIGN.md) (including "Settled during implementation").
"Harness" below means the headless UI tests in `apps/recomp-hub/src/ui_harness.rs` (Slint's
testing backend and software renderer, no display): they render and query the real window
component, but nobody has used these screens in a real window yet.

| Item | State | Evidence |
| --- | --- | --- |
| Localization: one gettext catalog for Slint and Rust, `hub-i18n` (`tr!`/`trn!`, plural rules, fallback to English), `tools/i18n` (extract, merge, check, pseudo) | done | 22 hub-i18n tests + doctests (2 compile_fail), 15 tool tests, `tools/i18n/tests/repo.rs` (2: the real catalogs, and the safety words kept identical on every screen) on every `cargo test`; `slint_text_check` fails on an untranslated Slint literal. A translation whose placeholders do not match falls back to English; a damaged catalog gives English |
| Translations de, fr, es, it | complete, **machine-drafted, not reviewed by native speakers** | `check`: 469/469 messages in each language; translator notes (`#.`) and references (`#:`) merged in. Read side by side by an agent (meaning, consistency, safety wording; not native fluency), 4 wording fixes |
| Language setting (System + 5 languages), live switch | implemented | harness test `language_setting_switches_rust_and_window_texts`: settings language `de` gives German `tr!` text and the bundled German Slint translation on Home ("Einstellungen", "Spielinfo"), then English again |
| Pseudo-locale (`RECOMP_HUB_PSEUDO_LOCALE=1`, bundled as `x-pseudo`) | implemented | snapshots in `x-pseudo` (below) |
| Layout snapshots (25 states x 5 sizes x en, de, x-pseudo = 375 images; fr, es, it on request) | rendered | harness `snapshots_*` on Windows and in WSL, at the Automatic interface size like the app, sample labels translated where the catalog has them. Visual review (agent) rendered all 6 locales (750 images): all en and de images at 1280x800, 1920x1080 and 800x600, en at 2560x1080, and spot checks of the rest; 9 layout fixes (card widths, diagnostics rows, Home over bright art, compact Updates, Info columns, setup controller names). About 7 sheets of en 1180x780@2x and most de 1180x780@2x / 2560x1080 images were rendered but not opened. Not compared automatically; no "text wider than its parent" check (the testing API has no parent access) |
| Accessibility: roles, labels, descriptions, checked/value states, live region for status and toasts | implemented | harness: 0 controls without role and label and 0 empty text elements on all 25 states (`MISSING_ROLE_BASELINE` is 0); Tab order on Home and Settings; Tab/Shift+Tab walk of every screen; button states and default action; reduced motion; focus restoration; Mods rows; source checks (no component root with role none, every animation follows reduced motion) |
| Windows UI Automation tree (screen reader view) | checked | debug build, `examples/test-game`, temporary APPDATA, PowerShell UIA dump with no clicks or keys (2026-12-17, process stopped by its PID): window "Test Game - Recomp Hub", 7 texts (Test Game, subtitle, status pill, status detail, Select, Back, footer), 5 buttons (Details focused, Setup & Repair, Graphics, Game Info, Settings): 13 elements, 0 unnamed. The empty Text and the two unnamed glyph elements of the first dump are fixed. Narrator/NVDA output itself was not listened to |
| On-screen keyboard (controller without Steam), Steam keyboard detection | implemented | ui_logic unit tests (allowed characters, typing, directions, Steam environment detection); harness test for keys and first focus. **Not tried with a real controller or on Steam Deck** |
| Focus restoration after sub-screens, dialogs and list changes | implemented | ui_logic `FocusMemory` tests, harness `focus_restore_returns_to_the_button_that_left` |
| Controller prompt glyphs per style, translated action words | implemented | snapshots; style detection unit tests |
| First run: system high contrast (Windows); reduced motion starts off | implemented | hub-core `system_accessibility` test (reads the real values), HubSettings tests; Linux is not detected (gap) |
| Contrast 4.5:1 for every text token, manifest themes corrected at run time | implemented | ui_logic palette unit tests (default, high contrast, hostile manifest colors; theme.slint defaults equal the tested palette), including the derived focus-surface / accent-focus / selected colors and a sweep of 5000 generated manifest palettes; harness `home_text_is_readable_over_bright_art` (Home text over white art at every snapshot size) |
| Animation (screen fade/slide, focus scale, toasts, static busy bar), off under reduced motion | implemented | built and in snapshots (static states only); timing and feel **not seen in a real window** |
| Interface size Automatic (default for new settings), breakpoints Compact / Ultrawide, minimum 640x400 | implemented | ui_logic tests; harness `window_layout_rules_match_ui_logic` (Slint and Rust rules agree); 800x600 and 2560x1080 snapshots |
| Support link rules (game links in About and Game Info, open-a-link step, "Show support links") | implemented | ui_logic support tests, snapshots `about`, `link-confirm` |
| "Buy me a coffee" (Recomp Hub's own Ko-fi link on the main screen) and a QR code on every open-a-link step | checked | ui_logic `hub_support_follows_the_setting`, `qr` tests (white border, finder patterns, too-long text), snapshots `home-*`, `link-confirm`; CI green on Windows and Linux (PRs 2, 3). QR code scanned with a phone by the maintainer (2026-12-21): it opens the Ko-fi page. Ko-fi artwork (`assets/ko-fi/`) used with permission; it plays when Reduced motion is off |
| About (version, commit, platform, license, third-party licenses, source link) | implemented | ui_logic/main tests (commit text, notices next to the program or in the AppImage's `usr/share/doc`, https-only source link); snapshots `about`, `notices` |
| Single instance per game (`hub.lock`) | implemented | hub-core `instance` tests (incl. a killed child process); `apps/recomp-hub/tests/single_instance.rs`: two real Recomp Hub processes with direct launch: the second for the same game exits with code 2 and the message and starts no game; a Recomp Hub for another game is not blocked; after the first exits the game opens again. On Windows the held lock file cannot be deleted or renamed; a read-only lock file still locks; a lock file that cannot be used (`Io`) lets Recomp Hub open with a start-up note that it cannot check for a second window (main.rs test `an_unusable_lock_file_is_told_to_the_player`). With a window (no `RECOMP_HUB_NO_DIALOG`) the "Already open" screen is **not seen in a real window** |
| Settings file from earlier versions | fixed | `crates/hub-core/tests/settings_compat.rs` (4): Phase 1-4 files keep every value; a field of the wrong type is ignored and the other values stay (it used to reset every setting) |
| Window icon (manifest `artwork.icon`, else the app icon) | implemented | built; not seen on screen |
| Diagnostics: adapter names and Windows adapter descriptions redacted, manifest `[diagnostics] redact` patterns | implemented | hub-manifest, hub-diagnostics (42) and `net::labels` tests. Manifest patterns run after the built-in rules, all in one pass (a hostile pattern can neither undo built-in redaction nor grow the text); measured linear cost (16 hostile patterns over 256 KiB: 96 ms release); at most 16 `logs` entries and 32 MiB of log text per ZIP; adapter names hidden only from 4 characters with 2 letters or digits, matched as plain text |
| Mods screen workers log to the hub log | fixed | process-wide log path; Mods card no longer blank (harness `mods_screen_shows_its_rows`) |
| Icon, Windows resources (icon, version info, DPI/long-path manifest) | done | make-icons tests (8); `package check-exe` on the release build: icon sizes 16-256, ProductVersion "0.1.0 (wf5test)", PerMonitorV2, longPathAware, asInvoker; linked with `/Brepro` (no link time in the header; the program is still not bit-reproducible, see Known gaps) |
| Packages (Windows ZIP, Linux tar.gz, AppDir), SHA256SUMS | done | package tests (29, including `package sign`: Ed25519 key pairs generated in the test, signature verified with minisign-verify, wrong/password-protected/SLH-DSA/garbage keys refused, and the workflow rules read from release.yml, ci.yml, deny.toml and about.toml); Windows ZIP made locally from the release build and listed (below); Linux tar.gz made in WSL and listed; two runs of `package archive` on the same program gave the same SHA-256 (ZIP and tar.gz). AppImage, cargo-about notices, cargo-deny, signing in CI and the draft release run only in CI and **have not run yet** |
| Release workflow, CI additions (clippy, license check, metainfo validation) | yes | CI green on both platforms (commit 47adb16 and later). Release dry run (workflow_dispatch, run 50001497757, commit d6e5238): version check, notices, Windows and Linux builds, AppImage, SHA256SUMS all passed; the draft step is skipped by design. The downloaded ZIP, tar.gz and AppImage match SHA256SUMS, contain no game data, and each prints `Recomp Hub 0.1.0` for `--version` (Windows, WSL Ubuntu). Signing and the tag-triggered draft release have not run (no key, no tag) |
| Documentation | done | README (feature table, status, install, Steam Deck steps, screenshots from the English 1280x800 snapshots in `docs/images/`), USER_GUIDE.md, ADDING_A_GAME.md, DESIGN_SYSTEM.md, CONTRIBUTING.md, SECURITY.md, ARCHITECTURE D7/D8 written; DEVELOPMENT, TRANSLATING, RELEASING, MANIFEST extended. The user guide follows the code and the snapshots, not observed use |

Local packages (2026-12-17, `--mtime 1797379200`, no `--notices` because cargo-about is not
installed locally):

- `recomp-hub-0.1.0-windows-x64.zip` (Windows release build, 35.8 MB exe): `recomp-hub.exe`,
  `LICENSE`, `README.md`, `CHANGELOG.md`, `adapters/generic/recomp-hub.toml`
  in `recomp-hub-0.1.0-windows-x64/`, modes 755/644.
- `recomp-hub-0.1.0-linux-x64.tar.gz` (WSL Ubuntu release build): the `recomp-hub` program
  (755), the same documents and adapters, `share/applications/<id>.desktop`,
  `share/metainfo/<id>.metainfo.xml`, `share/icons/hicolor/{16..512}x*/apps/<id>.png` and
  `scalable/apps/<id>.svg`; owner 0/0, one fixed time. `recomp-hub --version` of that build:
  "Recomp Hub 0.1.0". `package sums` wrote and re-read SHA256SUMS for both archives.

## Installer, then the game's launcher (2026-12-20)

Design: docs/ARCHITECTURE.md D11. All on the branch below.

| Item | Tested | Seen in a window (Windows, test game, mouse) |
| --- | --- | --- |
| Install location | `hub_core::install` (5 tests), `install_screen` (2) | yes: chose a folder, copied, four files compared byte for byte by hand, the first folder opened the copy |
| Setup first, launcher after it | harness test | yes, from Welcome to the launcher |
| Compile Shaders | core and end to end with the test game (a failed step is not believed) | in setup yes; from the menu no |
| Game font, menu style | `fonts`, theme and harness tests | yes: a TrueType font, square corners, bar, capitals |
| Settings pages as the menu, Cheats | harness; the game reads `cheats/invincible` | Cheats: switched on, the game read it |

Not checked: a controller on these pages, a window on Linux, Cancel and "Use That Copy" in a
window, and any real game. The disc of that run was put into the saved state by hand (the file
browser itself was tested before).

**The first real game with its own look (2026-12-20, Windows).** The game's local branch
(not pushed) now has what this needs: `--launcher-art` makes the logo, the background and a TrueType
font from the player's disc, `--compile-shaders` fills the shader cache, and `[cheats]` in
its settings file is read at the start. Its `recomp-hub.toml` uses them (`[[prepare.steps]]`,
`[artwork.prepared]`, `[shaders.prepare]`, a Cheats page with 17 switches). Seen in a copy of the
trial folder with the release build: an already prepared game was asked only for the new step, the
look changed at the end of setup, 430 shaders compiled, Infinite health switched on in the launcher
was on in the game, and the first mission loaded 72 shaders from the cache and compiled none.
Multiplayer starts with the cheats off. Not checked: a controller on these pages, switching a cheat
in the game's own menu by hand, Linux in a window. On Linux both steps ran without a window: the
same 430 shaders, and pictures and font identical to the Windows ones, byte for byte.

**Skip the launcher and come back (2026-12-20, Windows).** "Skip the launcher" is on the main page
(and first in Settings). The game has "Open Launcher" in its Esc menu and in Options > Recomp Settings
> Game (`RECOMP_HUB_RETURN`, D6). Seen in the same trial copy with the release build: switched on,
closed, opened again: the game started without the window; Open Launcher in Options, confirmed, closed
the game, and the launcher came up again, also after Play with "While playing" set to Close. A game
started without Recomp Hub opened the `recomp-hub` next to it. Not checked by hand: the Esc menu's
button (its place was seen; it calls the same code), Linux in a window, AppImage and Steam.
The window used to open with its bottom row below the screen's edge on 1920x1080 at 125%; on Windows
it is now moved and shrunk to fit (seen with the release build).

The adapter in this repository stays as it is, because it is meant for published releases of the game,
which do not have these steps yet: with them, setup would fail and the Cheats page would do nothing.

## FaceShip integration (branch `feature/faceship-integration`, not merged)

Research: docs/FACESHIP_RESEARCH.md. Decisions and order: docs/INTEGRATION_PLAN.md.

| Item | Implemented | Unit-tested | Integration-tested | Seen in a window | In a real game |
| --- | --- | --- | --- | --- | --- |
| Theme layers: built-in themes, player accent, game-made pictures (`[artwork.prepared]`), player background, fallbacks, picture checks (D9) | yes | yes (`hub_core::theme`, manifest rules, palette contrast of every theme and accent) | builds; app tests pass | **no** | **no**: no game writes `[artwork.prepared]` pictures yet |
| Settings > Theme rows (theme, accent, game pictures, background picture, remove, reset) | yes | the rows are built by the layout snapshots of the harness | — | **no** | — |
| `recomplauncher.json` import (D10) | yes | yes (`hub-manifest` tests, `hub-core` context test) | read by the example against the owner's 7 local project files: 6 imported, 1 refused (starts through .cmd/.sh scripts) | **no** | **no** game started from an imported manifest |
| Diagnostics: "Manifest" item names the imported file and what was left out | yes | existing check tests | — | no | — |
| Moving backgrounds (`background_frames`) | yes | yes (manifest rules, frame checks, layer rule, decoding) | — | yes on Windows: frames change; Reduced motion keeps the first frame | **no**: no game makes frames yet |
| Interface sounds (`[sounds.prepared]`, Settings > Interface sounds) | yes | yes (manifest rules, WAV limits, conversion, player, settings value) | a clip played on a real Windows device (opt-in test); Linux: no device in WSL2 | **no** | **no**: no game makes sounds yet |

Tests on this branch (2026-12-20, `cargo test --workspace`, with the installer and launcher
above): Windows 751 passed, 0 failed, 3 ignored; Linux (WSL2 Ubuntu) 757 passed, 0 failed, 3 ignored.
clippy `--workspace --all-targets -D warnings` is clean on both. Catalogs 577/577. Translations: de, fr, es and it are
511/511 (machine drafts, like the rest).

Results of the import check (2026-12-18, `--example import_check`; local files, not in this
repository):

- Game A (both checkouts): 9 option rows.
- Game B: 12 rows, all of them (2 with `when`).
- Game C: 23 rows, all of them (1 with `when`).
- Game D: 8 of 8 rows (flat INI, `video.fullscreen` keys; 1 with `when`). Was 0 before flat
  files were supported.
- Game E: 31 rows, all of them (flat INI, bare keys). Was 0 before.

Moving backgrounds (roadmap item 12, `background_frames`): manifest rules, the frame checks
(name order, ignored files, one size, damaged frames, frame and pixel limits) and the layer rule
(game pictures on, no player background) are unit-tested; decoding in order and a frame that
does not decode are tested in the app. Seen in a real window on Windows (2026-12-19, a portable copy
with a copy of the demo manifest and 3 made-up frames at 2 per second): with Reduced motion on
(this PC's system setting, taken over on the first run) the first frame stayed; with it off the
frames changed between screenshots. Not verified: no game makes frames yet,
and not watched with a controller or on a Steam Deck.

Real-window check (2026-12-19, roadmap item 1, Windows, a portable copy with the test game at
1180x780, keyboard and mouse; no controller): Home, Settings, Mods, Recomp Options, Display,
Multiplayer and the confirm screens (rows above). It found three faults, now fixed and covered by
harness tests:

- A mouse click on a button that did not have the focus only focused it; a second click pressed
  it. The button's FocusScope lies over its TouchArea and Slint's default `focus-on-click` takes
  that first press (`focus-on-click: false` on HubButton and the file list; test
  `one_click_presses_an_unfocused_button`).
- After a mouse click, going back to the screen focused its first button instead of the clicked
  one: `changed focused` runs after the click handler has already left the screen, so the button
  is now recorded for focus restoration in the click handler (same test).
- The keyboard prompt "Enter" in the footer was cut to "Ent": the key cap did not grow with its
  label (test `optional_texts_and_glyphs_are_not_read_empty` checks its width).

Seen and left as they are: a toast covers the lowest row for a few seconds; a row without a
description has its label centred (Recomp Options "Graphics" next to "Display").

Second real-window pass (2026-12-19, same setup, debug build except where noted): first-time
setup from Welcome to Done (file browser, a refused disc sent back to Game Files with the game's
reason, a good disc prepared with live progress, Controller, Graphics preset written, Done),
Play (Recomp Hub minimized while the test game ran and came back Ready), Game Info, Language in
all five (each switches at once and stays after a restart), About, third-party licences (a
600 KB notices file: 2 to 7 s to open in the debug build, under 1 s in a release build; PageDown
and End scroll it), and "Already open" for a second Recomp Hub of the same game (Quit ends only
that one). Faults found and fixed:

- The file browser's marks came from the system font, which has no "▸" on Windows: folders
  showed an empty box. The marks, the controller dot and the on-screen keyboard's cursor are now
  drawn (`Mark` in components.slint); test `no_shape_characters_in_slint_code` keeps U+2580 to
  U+25FF out of Slint code.
- Folder paths and link addresses on Game Info ran past their buttons' edge (word wrapping has
  no space to break at in a path): they now break anywhere (`hint-wrap: char-wrap`). Checked by
  eye; no automatic check measures drawn text.
- In Spanish, "Desactivado" was split as "Desactivad / o": a button's value may now shrink only
  to 128u, not 96u. Checked by eye in Spanish.
- A manifest that leaves out the support, multiplayer or Safe Mode label got hub-manifest's
  English default, shown untranslated in every language. These defaults are now named constants
  and the app shows its own translation for them (tests in hub-manifest and the app; 552/552 in
  each catalog). A game's own label is still shown as written.
- After a refused file, the browser opened at the start places again: it now opens in the
  folder of the last file chosen in this run (unit test; seen in a window in the third pass).

Third real-window pass (2026-12-19, same setup, with Reduced motion off and a scratch manifest
that also turns on Updates, Diagnostics and Safe Mode): the file browser's start folder after a
refused disc; the step before a web link (address shown, Back focused, the focus returns to the
link; the browser itself was not opened); Updates with a check that GitHub answers "repository not
found" (shown as a failed check); Diagnostics, whose five checks matched the disk; Safe Mode
(`mods/file_mods` false during the run, the settings file the same byte for byte afterwards);
Reset game settings (second press needed, the old file renamed and unchanged); the report preview
and the saved ZIP (no user name in any of its files). Screens end in the right state with motion
on; the 160 ms transitions themselves are too short for the screenshots used. Faults found and
fixed:

- The report showed a four-part graphics driver version (`5.3.57.114`) as `<ip>`. Driver versions
  now start with "v", which the address rule leaves alone (test
  `four_part_driver_versions_are_kept`).
- Reports, logs and licences were in a proportional font on Windows, which has no family called
  "monospace". `Theme.mono` is Consolas there (test `font_families_come_from_the_theme`).
- A window restored without getting the focus stayed blank until the next input (Slint 1.19 on
  Windows). The window now asks for a new frame when it is restored. Checked by hand, with slow and
  quick restores; no automatic test (the headless backend has no minimized window).
- On Diagnostics, a focused button's outline lost its left and right ends with motion on (test
  `scrolling_pages_leave_room_for_the_focus_outline`, every screen in one column and wide).

Linux window and controller pass (2026-12-20, debug build, test game, WSL2 Ubuntu with WSLg, X11,
1280x800, a **virtual** controller made with the kernel's `uinput`, so the whole path from evdev
through gilrs to the window ran; no keyboard or mouse): first-time setup from Welcome to Done with a
refused disc and then the right one; Play (presses while the game ran did nothing); Settings
and back; Recomp Options with a choice and a text typed on the on-screen keyboard (Shift, Done,
Back) and found in `TestGame.ini`; Multiplayer switched on; the Mods page and its browser (no mod was
added). D-pad, left stick and holding a direction work. Prompts are A/B for an Xbox pad, ✕/○ for
a DualSense, and on a Switch Pro pad the right button (A) confirms. WSL had no
`libxkbcommon-x11`; nothing was installed: a copy from a Steam runtime already on the machine was used
for the run. Faults found and fixed:

- Without `libxkbcommon-x11` the program ended with a panic that its log did not mention. It now
  logs and prints the reason and ends with code 1 (test
  `a_panic_while_opening_the_window_is_an_error`); README.md names the library.
- The file browser listed drives in random order, took the folders on a card mounted at
  `/run/media/<card>` for drives, and showed the user's name instead of the disk for
  `/media/<user>/<disk>`. It now looks at what is mounted (test
  `drives_are_what_is_mounted_in_order_of_name`; no real card or USB disk was tried).
- The scroll bar moved up and out of sight while the page was scrolled down (all systems; test
  `scroll_thumb_follows_the_page`).
- After the game ended the focus stayed on Game Info; it is back on Play (all systems; test
  `play_has_the_focus_again_after_the_game`).
- A page opened from the on-screen keyboard was scrolled with its title cut off: Slint scrolls
  towards a control that takes the focus before the page is laid out (all systems; test
  `pages_open_at_their_top`).

First real game (2026-12-20, Windows, release build, the game from its `main`, packaged with
`recomp-hub.exe` and the manifest on that project's local branch; portable
copy, driven by the owner): the disc was recognised as "USA, Europe", preparation compiled the game
in 203 s, the Quality preset was written and the game's log shows its 4x anti-aliasing in use, two
runs started and ended with code 0, and an 8BitDo Ultimate 2 controller worked in the launcher and
the game. The game's normal data folder was unchanged. Not checked: Recomp Options rows one by one,
mods, multiplayer, an update, Safe Mode, Linux. Found for other projects:

- The adapter here is older than the game: `display/console_gamma` and `color/light_sources` are
  only in the game's own manifest. The manifest belongs in the game's repository, next to the
  settings code; compare its keys with the game's defaults whenever either changes.
- There is no command that checks a `recomp-hub.toml` without opening the window. An automatic
  integration needs one.
- A game that writes its own log only without a redirected output leaves none when started
  here: its output is in Recomp Hub's `last-run.log`, which the diagnostic report includes.
- Test hooks of a game that replace the controller (a fake-input variable) pass through Recomp Hub's
  environment to the game. Never set one for a hand test.
- A local build can carry an old version name (here v0.3.3), so an update check would offer the
  published release. Do not install updates in a trial copy.

Interface sounds (roadmap item 10, `[sounds.prepared]`): manifest rules unit-tested; the WAV
limits (channels, rate, length, size, damaged and cut files), conversion to the device's rate
and channels, volume and the one-voice player are unit-tested; files are read on the sound
thread and read again only when they change (tested). An opt-in test played a clip on the real
sound device: on Windows (WASAPI) the device took the whole clip. On
Linux it was not tried on a real device: WSL2 has no ALSA output (WSLg offers PulseAudio, and
the ALSA plugin that would reach it, `libasound2-plugins`, is a system package that was not
installed), so the test met "no sound device", the case where Recomp Hub logs it and plays
nothing. Not verified: no game makes sounds yet, nobody has listened
to them in a real window, and the Linux AppImage was not built with them.

Components (roadmap item 9, `[[components]]`): manifest rules unit-tested
(`crates/hub-manifest/src/tests.rs`); install, update, repair, check, remove, a refused pin, a
missing licence, files Recomp Hub did not place, a plain-file download and interrupted swaps
integration-tested against a local stand-in for GitHub (`tools/test-game/tests/
update_end_to_end.rs`); the folder-link refusal is tested on Linux (on Windows only when the
account may create links). Settings > Components is in the UI harness snapshots. Not verified:
no real game names a component, no real download was made, and the screen was not used in a
real window or with a controller.

Preparation after an update (roadmap item 8): integration-tested with the test game and a local
stand-in for GitHub (`tools/test-game/tests/update_end_to_end.rs`: prepare, update, only the step
whose file changed runs again, the backup kept throughout, return to the previous version
works). The rule that refuses another update is unit-tested (`hub_update::prepare_first`). The
app's messages and the refusal are built but not tried in a real window, and no real game with
preparation steps has been updated this way.

Free space and process trees (roadmap item 7): implemented and integration-tested with the test
game on Windows and Linux. A helper process that outlives the preparation program is ended on
Cancel; with the Job Object or the process group switched off, the same test fails (the helper
held the preparation for 60 s), so the test checks the fix. `space_mb` refuses before anything
runs. Not verified with a real game's build tools.

Preparation steps (roadmap item 6, `[[prepare.steps]]` with `stamp`): implemented and
integration-tested with the test game (`tools/test-game/tests/end_to_end.rs`: steps in order,
progress over all steps, skipping done and unchanged steps, a touched but unchanged disc or
program checked by content and not run again, a changed disc running only its step, a failed or
cancelled step losing its stamp while earlier ones keep theirs). Manifest rules are unit-tested.
Fixed on the way: a single `[prepare]` step without its own program no longer takes the launch
program's per-system arguments. Not verified: no local game prepares in several steps, and the
setup page with steps has not been looked at in a real window. After an update the game asks
for preparation again when a stamped step's program changed (roadmap item 8 is otherwise open:
the update screen does not start it by itself).

Conditional rows (roadmap item 5, `when = { row, choices }`): implemented and unit-tested
(manifest rules, reading the other row from the settings file or its default, greyed-out rows
that refuse changes and keep their value, the note on screen, import). All 4 conditions in the
local files import. The source format's own launcher compares values loosely (numbers, case);
Recomp Hub imports a condition only when a choice writes exactly that value, and reads it with
its own exact rules. Not verified in a real window or with a game.

Slider rows (roadmap item 4, `kind = "slider"`): implemented and unit-tested (manifest rules,
reading, writing with read-back, reset, flat files, import). All 5 sliders of the local files
import (whole numbers, `%.0f` or `%g`): Game B 10 rows, Game C 22. Not verified in a real
window or with a game.

Flat settings files (roadmap item 3, `paths.config_style = "flat"`): implemented and
unit-tested, including tests that check every read against models of both games' flat readers
(the one that trims and the one that does not; written from their source, which is not changed).
Not verified: no flat-file game has been started from Recomp Hub with a changed setting.
- Game F: refused (scripts).

## Platform evidence

| Platform | Compile | Unit/E2E tests | Window opens | Game launched |
| --- | --- | --- | --- | --- |
| Windows 11 x64 | yes | 666 passed, 0 failed, 2 ignored (the network test and a helper the lock test starts as a child process), twice in a row with the same result (Phase 5 final, 2026-12-17, `cargo test --workspace --locked`; recomp-hub binary 108 incl. 375 layout snapshots); clippy `--workspace --all-targets -D warnings` clean | yes (user, Phase 1 screens); Phase 5: one start for the UIA dump only | test fixture and test binary via tests |
| Linux x64 (WSL2 Ubuntu) | yes | 670 passed, 0 failed, 2 ignored (Phase 5 final, 2026-12-17; the count differs from Windows by the platform-specific tests; recomp-hub binary 108), snapshots rendered with the system fonts; `tools/test-game/tests/end_to_end.rs` also passed 150 runs in a row under CPU load after the "Text file busy" fix; clippy not installed there | yes, X11 under WSLg (2026-12-20) | test fixture and test binary via tests |
| SteamOS | no | no | no | no |

## Known gaps / blockers

- Phase 4: the Recomp Options and Multiplayer screens have not been run by hand (see above).
- `online::steam_running()` returns `bool`: a process list that cannot be read counts as "not
  running". The note never claims the player is signed in.
- The Multiplayer page lists adapters and processes on the UI thread when shown (read-only,
  quick). A settings page left open is read again when a mod change, update, rollback, repair or
  the game ends; a file changed outside Recomp Hub while the page is open shows on the next
  display or write.
- First real game: everything that writes depth of field also writes `[game] settings_revision = 2`
  (the game's one-time revision-2 change would otherwise undo "On" in a file Recomp Hub
  created). A settings file from before game v0.4.3 shows that row as Custom. If the game moves
  to settings revision 3, the adapter must change with it, or the game would run its
  revision-3 change again.
- Safe Mode: if Recomp Hub crashes during a Safe Mode run and is restarted while the game still
  runs, the start-up restore puts the values back, the game then saves its in-memory safe
  values on exit, and mods stay off silently. Fixing it needs detection of a game started
  outside Recomp Hub. A damaged `safe-mode-restore.json` is moved to `.json.damaged` and
  reported once; the settings may still hold the safe values, and a later Safe Mode run takes
  them as the player's own.
- Diagnostics: online names, adapter names and (Windows) adapter descriptions are redacted. A
  game-specific secret such as a friend code is hidden only when the game's manifest declares a
  `[diagnostics] redact` pattern; the first real game's manifest has none, because the sources available
  showed no log line with the friend code (if the game logs it, add a pattern).
- Text rows show the file's value with control characters removed, not the game's cleaned form
  (`Kage!!` shows as `Kage!!`; the game uses `Kage`).
- The VPN name rule is ASCII-only, like the game in the default C locale; a game run under a
  Turkish locale could differ. Adapter names over 255 UTF-8 bytes differ from the game's.
- On Unix systems without `/proc` (macOS), the Steam pid-file check is covered by unit tests
  only.
- A manifest whose settings file is not `.ini` or `.cfg` can no longer use presets, options,
  online, `safe_mode.config` or mods switches. Another extension must be added to
  `SETTINGS_FILE_EXTENSIONS` on purpose (never `.conf` or no extension). `{data}` may still be a
  user sub-folder such as `{home}/Documents` (only bare user folders are refused).
- Screens: after a Reset list changes while its confirm step is open, focus stays where it was.
  (Focus restoration after sub-screens and the on-screen keyboard for text fields came in
  Phase 5; neither has been tried with a real controller.)
- An AppImage that is not marked executable is "not found", so the normal settings and mods
  locations are used until it is (launching is refused in that state).
- The test game reads its config only next to its program; the AppImage settings location is
  tested as the file Recomp Hub writes, not as a file the game reads.
- First real game: the in-game Recomp Settings categories and row order could not be checked (only
  part of its options source was available), the language codes come from its default settings
  file and its old launcher's data, and whether HDR is actually in effect cannot be shown. The game's
  own environment overrides are deliberately unused. Its AppImage locations come from its
  settings code.
- `paths.mods` must now start with `{game_dir}` or `{data}`, or lie inside
  `paths.portable_data` (manifests that used other folders are refused).
- The first real game loads every folder in `mods/files`, including names starting with `.`. If Recomp Hub
  crashed during an add and the game is then started directly (not through Recomp Hub), the game
  would load the half-copied `.recomp-hub-adding-<name>` folder. `recover()` at Recomp Hub's
  start moves it away. A fix belongs in the game (skip dot-names), not in the launcher.
- Mod names containing `]` cannot be switched with an ini toggle (refused as a section name),
  although the game's parser would read `[[HD] Pack]`. They are listed and can be removed.
- Links in a kind's folder are listed as skipped and never touched, and names starting with `.`
  are not listed, but the game loads `.`-names and may follow links. What the Mods screen lists
  can be less than what the game loads.
- OneDrive and other cloud placeholder files are reparse points on Windows and are refused as
  links when adding or copying, even though the player sees plain files.
- Folder copies (adding, moves across volumes) are compared by file count and total size only;
  zips are compared by SHA-256. A same-size change to a folder file during a copy is not caught by
  that comparison.
- The last-run report matches lines that start with `log_prefix`; a game whose logger writes a
  timestamp first is not matched.
- Screen-reader output: roles and labels are checked by the harness and a Windows UI Automation
  dump (13 elements, all named); nobody has listened to Narrator or NVDA, and Linux (AT-SPI) is
  unchecked. Status pills and toasts are polite live regions (`accessible-live-region`), but
  whether a screen reader announces their changes has not been heard.
- Home over game art: the text column is tested at 4.5:1 over white art, but other art (and
  manifests with unusual colors over art) is checked only by that one generated image.
- Game updates replace the launcher and `recomp-hub.toml` since 0.3.0. Tested: a real process that
  replaces its own running file, twice, with rollback; a crash at every step; the real program
  started with the manifest missing after a cut-off update. **Not tried:** the whole path in a
  window with a real release (install, press Restart, the new launcher opens), and an AppImage
  launcher. Players on 0.2.0 or older need one release installed by hand first (ADDING_A_GAME.md).
- SECURITY.md points to GitHub private vulnerability reporting; it must be turned on for the
  repository.
- The Windows program is not bit-reproducible: with `/Brepro` the header time is fixed, but two
  release builds of the same sources still differ in code bytes, and build-folder paths are
  embedded. Archives are reproducible for the same program.
- Single instance: on Unix another program of the same user could unlink a held lock file;
  a network file system without locks makes the lock unusable (Recomp Hub then opens with a
  note). Neither was tried on a real share.
- A hostile manifest's diagnostic report can take seconds to about a minute and a half in the
  worst case (32 MiB of logs x 16 expensive patterns); it runs on the report worker, not the UI
  thread. Not measured end to end.
- The Settings hint for "Skip the launcher" can break the line inside `--show-hub`
  (at its hyphen) in some languages and sizes.
- At 800x600 the on-screen keyboard needs scrolling to reach Done (focus scrolling follows).
- Some sample texts of the UI tests have no catalog entry, so they stay English in the de, fr,
  es and it snapshots (sample data only; the app's own texts are translated).
- The on-screen keyboard's Done/Cancel code in main.rs (`close_keyboard`) is reviewed by
  reading, not by an automated test (the harness drives the window without the app).
- Language detection on Unix reads `LC_ALL`, `LC_MESSAGES` and `LANG`, not GNU `LANGUAGE`.
- French no-break spaces before `: ; ? %` are plain spaces.
- Linux system high contrast is not detected.
- Translations are machine-drafted; native-speaker review is still needed. Text from manifests
  and the detail of core-crate errors stay English; a translated error saved in the game state
  (`last_error` of updates) stays in the language it was made in until the next check.
- About, the licences viewer, Language and "Already open" were seen in a real window on
  Windows (2026-12-19), and the on-screen keyboard on Linux under WSLg (2026-12-20). None of them
  were seen on a real Linux desktop or on a Steam Deck.
- `cargo fmt --check` is not in CI (the tree is not rustfmt-clean).
- Updates: only the first screen and a failed check were seen in a window. An update found,
  installing with Cancel, and the return to the previous version were not; nor was scrolling the
  Diagnostics list with a controller.
- `.tar.xz` packages whose single xz block unpacks to more than 1 GiB are refused (the xz
  decoder holds a block in memory). Multi-block xz, `.tar.gz` and `.zip` are not limited this way.
- A program in a sub-folder of the package (`bin/Game.exe`) is not found by the updater: the
  package root must hold the launch program.
- Release automation: the dry run passed (packages, AppImage, notices, checksums), but signing
  (no key set up) and the tag-triggered draft release have never run. The packaged programs were
  only started with `--version`, not opened as a window.
- FaceShip integration: a `when` of `recomplauncher.json` is imported only when it is one key
  that another row alone writes, with a value one of its choices writes exactly. Sliders are
  offered only for whole-number ranges written as plain digits. Flat INI files are read and written, but Recomp Hub refuses a flat file that has
  a section header or spaces around a key's `=` (it never rewrites the player's spacing).
- An imported game's saves and settings live in Recomp Hub's `game-data/<id>` folder (the
  format's `RECOMPLAUNCHER_DATA` model), not where a direct start of the game keeps them.
- Game sounds are WAV only; moving backgrounds are frame folders, not videos.

## Next steps

1. Visual check of the scale fix; physical controller test (Xbox, DualSense) on Windows.
2. Run against a real game release folder with its manifest.
3. Linux window on a real desktop, also under Wayland (X11 under WSLg was run on 2026-12-20), then
   Steam Deck Game Mode.
4. Phase 2: one update against a real GitHub release (Diagnostics, the report and Safe Mode were
   checked by hand on 2026-12-19).
5. Phase 3: Settings > Mods was checked with the keyboard and mouse (2026-12-19); still to do
   with a controller, then a real game with real mods.
6. Phase 4: Settings > Recomp Options and Multiplayer were checked with the keyboard and mouse
   (2026-12-19); still to do with a controller and the Steam keyboard, then a real game,
   including a Linux AppImage release.
7. Phase 5: the language switch, About, the licences viewer and the second Recomp Hub were
   checked in a real window on Windows (2026-12-19). Still to do: the support link step, typing
   a name with the on-screen keyboard using only a controller, and the animations with reduced
   motion off and on. Listen to the window with Narrator or NVDA (including whether
   status and toast changes are announced). Then a release dry run (Actions > Release > Run
   workflow), turning on GitHub private vulnerability reporting, and native-speaker reviews of
   de, fr, es, it.
