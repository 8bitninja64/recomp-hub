# Development

## Trying the launcher without game data

```
cargo build --workspace
mkdir local\test-game
copy target\debug\test-game.exe local\test-game\TestGame.exe
copy examples\test-game\recomp-hub.toml local\test-game\
echo GOOD > local\disc.iso
target\debug\recomp-hub.exe --game local\test-game
```

(`local/` is git-ignored.) In setup, browse to `local/disc.iso`. A file that contains `BAD` is
refused by the fixture's prepare step, which exercises the "wrong input" path. Play runs the
fixture for 5 seconds. Add `--crash` to `launch.args` to see start-failure handling.

## Tests

`cargo test --workspace` runs:

- manifest validation (unsafe programs, paths, env, links, placeholders, schema versions)
- path templates, portable mode, argument expansion
- state persistence, damaged state files, portable hub data
- input verification by CRC-32/SHA-256, folder requirements, cancellation
- INI edits that keep comments, add keys and sections, keep CRLF, back up once
- end to end with the fixture: setup → prepare (progress, refusal, cancel) → Ready → play →
  changed disc sends the player back to setup; crash on start; missing program; symlink escape (Linux)
- file browser listing, folder qualification, scrolling; controller style detection
- updates against a local HTTP server (`tools/test-game/tests/update_end_to_end.rs`), mods
  (`mods_end_to_end.rs`), Recomp Options and online setup (`options_end_to_end.rs`), each with
  folder snapshots that prove nothing else changed
- hostile archives, redaction, the diagnostic ZIP, Safe Mode restores
- translations: the catalog check (`tools/i18n/tests/repo.rs`), untranslated Slint literals
  (`slint_text_check`), placeholders at compile time
- the UI harness (below), the single-instance test with two real processes
  (`apps/recomp-hub/tests/single_instance.rs`), the exit code without a display or OpenGL on Linux
  (`apps/recomp-hub/tests/no_window.rs`), icons (`make-icons`) and packages (`package`)

`cargo clippy --workspace --all-targets -- -D warnings` must be clean too (CI runs it).

## Where things are stored

- Recomp Hub: `recomp-hub-data` next to the executable, or `%APPDATA%\RecompHub` /
  `~/.local/share/RecompHub` when that already holds the game's state or the executable's folder
  is not writable (`state::choose_hub_dir`): `settings.json`, `recomp-hub.log`,
  `games/<id>/state.json`, `games/<id>/logs/{last-run,previous-run,prepare}.log`,
  `games/<id>/hub.lock` (the single-instance lock; held while Recomp Hub runs, released by the
  OS, never deleted), `games/<id>/safe-mode-restore.json` (only during a Safe Mode run),
  `games/<id>/mods/removed/` (mods the player removed, until deleted for good) and
  `diagnostics/` (saved diagnostic ZIPs).
- The game's own files: wherever its manifest says. Recomp Hub writes there only when the
  player asks for it: graphics presets, Recomp Options, online setup and Safe Mode (values in
  the settings file, with a one-time `<file>.recomp-hub-backup`), the Mods screen (the game's
  mod folder and mod ini), the Diagnostics repairs (each confirmed by a second press), and
  updates (`<game folder>/.recomp-hub/` holds the transaction and the previous version).

## Pseudo-locale

`RECOMP_HUB_PSEUDO_LOCALE=1` shows every text in the pseudo-locale `x-pseudo`: accented letters,
about 40% longer, in brackets (`[Ƥŀåý ~~~~]`). Text that stays plain English was not translated
(manifest text and the detail of core errors stay English by design, see TRANSLATING.md); text
that is cut or overlaps shows a layout that is too tight for longer languages. The catalog is
generated from the template (`hub_i18n::pseudo_po`) by `build.rs` and bundled like a language,
but it is never in the language list. `cargo run -p hub-i18n-tool -- pseudo OUT` writes the same
catalog to a file.

```
set RECOMP_HUB_PSEUDO_LOCALE=1          (PowerShell: $env:RECOMP_HUB_PSEUDO_LOCALE = "1")
target\debug\recomp-hub.exe --game local\test-game
```

## UI tests (layout snapshots, accessibility, focus)

`cargo test -p recomp-hub ui_harness` runs the window on Slint's headless testing backend (no
display needed):

- Layout snapshots of every screen at 1280x800, 1920x1080, 1180x780 at scale 2, 800x600 and
  2560x1080 in English, German and the pseudo-locale, written to
  `<target dir>/ui-snapshots/<locale>/<screen>-<size>.png` (`target/` unless
  `CARGO_TARGET_DIR` says otherwise; `@2x` marks scale 2). Nothing compares pixels (fonts differ
  between machines): look at the images after a layout change. One test per size:
  `cargo test -p recomp-hub ui_harness::snapshots_1280x800`.
- The screens are filled with sample data from Rust (`ui_harness.rs`, "Example Game"), not
  from a real game folder. The list of states is `SHOTS` in `ui_harness.rs` (home, menu styles,
  home-art (Home over bright generated art), every setup page, settings, info, browser,
  graphics, updates, diagnostics, report, no-game, mods, options-page, choice, text-field,
  keyboard, confirm, about, link-confirm, notices). A new screen gets a line there. The
  snapshots use the Automatic interface size, like the app; sample labels that have a catalog
  entry are shown in the snapshot's language.
- Accessibility: every control has a role and a label, and no text element has an empty name
  (report in `<target dir>/ui-snapshots/accessibility.txt`); Tab order on Home and Settings and
  a Tab/Shift+Tab walk of every screen; focus restoration; the on-screen keyboard; the language
  switch; reduced motion; Home text contrast over bright game art.

Debug builds carry the Slint debug info these queries need (`build.rs`). The software renderer is
optimized in dev builds too (workspace `Cargo.toml`), so the snapshots take well under a minute
per size.

## Environment variables

| Variable | Effect |
| --- | --- |
| `RECOMP_HUB_PSEUDO_LOCALE=1` | The pseudo-locale (`[Ƥŀåý ~~]`) for every text, to find untranslated text and tight layouts. Development only, never in the language list |
| `RECOMP_HUB_SNAPSHOT_LOCALES=en,fr` | Locales of the layout snapshots (default `en,de,x-pseudo`; `pseudo` means `x-pseudo`) |
| `RECOMP_HUB_A11Y_STRICT=1` | The accessibility test requires zero missing roles everywhere (the default already does, per screen baseline) |
| `RECOMP_HUB_NO_DIALOG=1` | A second Recomp Hub for an open game prints the message to stderr and exits with code 2 instead of showing it (used by `apps/recomp-hub/tests/single_instance.rs`) |
| `RECOMP_HUB_COMMIT=<id>` | At build time: the commit shown in Settings > About and in the Windows ProductVersion (CI sets it) |

## Translations, icons, packages

- Translations: `cargo run -p hub-i18n-tool -- extract|merge|check|pseudo OUT`, see
  [TRANSLATING.md](TRANSLATING.md). Mark a note for translators with a `// TRANSLATORS:` comment
  right above the `tr!` / `@tr` (it becomes a `#.` line in the catalogs).
- Icons: edit `assets/icon/recomp-hub.svg`, then `cargo run -p make-icons` writes the PNGs and the
  `.ico` (`--check` compares instead of writing).
- Packages: `cargo run -p package -- archive|appdir|sums|list|version|check-exe`, see
  [RELEASING.md](RELEASING.md).
