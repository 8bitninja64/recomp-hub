# Phase 5 design: polish and distribution

Brief (master prompt, phase 5): animations, responsive layouts, localization, accessibility,
packaging, release automation, documentation, optional developer support links. Plus the
accessibility list of section 16 (D-pad and stick, Confirm/Back, focus, scrolling, on-screen
prompts, mouse and keyboard, focus restoration, animation timing, UI scaling, reduced motion,
high contrast, readable type, screen-reader semantics, localization-ready strings, Steam Deck
screen and TV).

The rules of the earlier phases still hold: nothing shown as done unless checked; hidden, not
decorative, when not implemented; manifests are untrusted data; player files are never changed
silently; game-agnostic code.

## 1. Localization

### Languages

- English is the source language (the msgid).
- Shipped translations: German (`de`), French (`fr`), Spanish (`es`), Italian (`it`), the
  languages the first real game offers. They are **machine-drafted** and not yet reviewed by native
  speakers. `docs/TRANSLATING.md` and STATUS say so. The language list shows each language by
  its own name (`Deutsch`), with no "draft" mark in the UI (the docs carry that).
- A pseudo-locale (accented, 40% longer text in brackets: `[Ƥŀåý Ĝåɱé ~~~~]`) is generated in
  code for tests and layout snapshots. It is not offered in the UI. It can be chosen with the
  environment variable `RECOMP_HUB_PSEUDO_LOCALE=1` for development; document it in
  DEVELOPMENT.md.

### One catalog for Slint and Rust

- Files: `apps/recomp-hub/translations/recomp-hub.pot` (template) and
  `apps/recomp-hub/translations/<lang>/LC_MESSAGES/recomp-hub.po`, the layout
  `slint_build::CompilerConfiguration::with_bundled_translations` expects. Check the domain name
  Slint uses (the crate name) in slint-build 1.19.1 and use exactly that.
- Slint strings use `@tr("...")`, compiled with bundled translations and
  `DefaultTranslationContext::None`, so a msgid means the same thing in Slint and Rust. Use an
  explicit context (`@tr("ctx" => "...")`) only where one English word needs two translations.
- Rust strings use a new crate `crates/hub-i18n`:
  - `tr!("text")`, `tr!("Hello {name}", name = x)` (named placeholders), and
    `trn!("{n} mod", "{n} mods", n)`. A missing placeholder value is a compile error if the
    macro can manage it, otherwise a test failure.
  - The `.po` files are embedded with `include_str!` (no file reads at run time) and parsed once.
    The parser handles msgctxt, msgid_plural, msgstr[n], escapes, multi-line strings, `#,
    fuzzy` (a fuzzy entry is treated as untranslated) and obsolete `#~` entries (ignored).
  - Plural rules for en, de, es, it (`n != 1`) and fr (`n > 1`), taken from each file's
    `Plural-Forms` header and checked against this list. An unknown rule falls back to English.
  - Missing or empty translation → the English text. Never an empty string.
- Language selection: `HubSettings.language: Option<String>` (None = follow the system).
  - System language: Windows `GetUserDefaultLocaleName`; Unix `LC_ALL`, then `LC_MESSAGES`,
    then `LANG` (`de_DE.UTF-8` → `de`; `C`/`POSIX` → English). A language without a translation
    → English.
  - Switching takes effect at once: `slint::select_bundled_translation` for Slint, the
    `hub-i18n` current language for Rust, then the current screen is filled again.
- Tools (`tools/i18n`, a small Rust binary, no network):
  - `extract` writes the `.pot` from every `@tr(...)` in `apps/recomp-hub/ui/**/*.slint` and
    every `tr!`/`trn!` in `apps/recomp-hub/src/**/*.rs` (with `#: file:line` references).
  - `check` fails when a `.po` has a msgid not in the `.pot` (stale), when placeholders differ
    between msgid and msgstr (`{name}`, `{}`, `{0}`, `{n}`), when a plural entry has the wrong
    number of forms, or when the `.pot` is out of date with the sources.
  - `check` runs as a normal `cargo test` (a test in `tools/i18n`), so CI catches a string added
    without extraction. Untranslated entries are reported as counts, not failures.
- Not translated (documented gaps): text from the game's manifest (labels, help, option rows),
  and the detail text of errors from the core crates (`hub-core`, `hub-update`, `hub-mods`,
  ...). The app shows a translated lead sentence and then the English detail. Log files stay
  English.

### Glossary (all translators use it)

Recomp Hub, Steam, Steam Deck, SteamOS, AppImage: never translated. "Safe Mode", "mods",
"Recomp Options", "Play": use the usual term in games of that language; list the chosen words at
the top of each `.po` as translator comments so all screens use the same term.

## 2. Accessibility and controller

- **Screen-reader semantics.** Slint's AccessKit support (feature `accessibility`, on in the
  default backend; check it is enabled) gets real data:
  - Every interactive component sets `accessible-role`, `accessible-label` (the visible text),
    `accessible-description` (the hint), `accessible-checked` for on/off rows,
    `accessible-value` / min / max for progress, `accessible-enabled`, and
    `accessible-action-default` → the same callback as a press.
  - Headings use `accessible-role: text` with the heading text; decorative images and glyphs are
    `accessible-role: none`.
  - Status pills and toasts are text with a label. Slint 1.19 has no live-region announcement;
    if that is true, list it as a gap.
- **Automated check**: tests with `i-slint-backend-testing` (dev-dependency) open each screen and
  assert that every element with a button-like role has a non-empty label, and that focus moves
  through the expected labels in order on Home and Settings.
- **Windows UI Automation check (final verification only)**: start one Recomp Hub process with
  `examples/test-game`, dump its UIA tree with a PowerShell script (no clicks, no keys), stop
  that process by its own PID. Record the result in STATUS.
- **On-screen keyboard.** Text fields (online name, text option rows) can be typed with only a
  controller: pressing Confirm on a field without Steam opens a keyboard panel. It offers only
  characters the row's `TextRule` allows (letters, digits, space, allowed punctuation),
  Backspace, Space, Shift, Done and Cancel. Directions move between keys (the keyboard is its own
  focus group). Done saves like Return; Cancel leaves the field unchanged. When Steam is running
  in Big Picture / Game Mode, Steam's keyboard still works as before.
- **Focus restoration.** Leaving a sub-screen focuses the button that opened it. Closing a
  dialog focuses the control that opened it. After a list changes (mod removed), focus goes to
  the next item, else the previous, else the screen's first control.
- **Controller prompts.** The prompt bar shows the glyphs for the active style (Xbox,
  PlayStation, Nintendo, keyboard) and translated action words. Glyphs are drawn shapes, never
  copied console artwork.
- **System preferences on first run.** When there is no settings file yet: Windows high contrast
  on (`SPI_GETHIGHCONTRAST`) → high contrast on. Linux: not detected (gap). Once the player
  changes a setting, their choice wins. Reduced motion always starts off (Windows "Show
  animations" is not read: it is often off on PCs set for speed, and it stopped every
  animation); the player turns it on in Settings.
- **Contrast.** The default and high-contrast themes have text/background contrast of at least
  4.5:1 (WCAG AA) for every text token on every surface it is used on, checked by a unit test. A
  manifest theme whose colors fall below that is corrected at run time (text and on-accent are
  picked for contrast; an accent too close to the background is lightened or darkened until
  3:1). The manifest itself is not rejected.
- **Readable type.** The body size stays 18 logical px at 100%; no text below 15 px at 100%.

## 3. Animation

Restrained, purposeful, and off under reduced motion (`Theme.anim` = 0):

- Screen change: the new screen fades in with a short upward slide (8u), 160 ms ease-out. The old
  screen is not animated out (no double layers).
- Focus ring: border and glow animate (exists); add a slight scale on the focused HubButton
  (1.00 → 1.02) only when motion is on.
- Toasts slide in from the bottom and fade out after their time.
- Progress bars animate their width (exists); an indeterminate bar moves only when motion is on,
  otherwise it shows a static striped bar with the word "Working".
- No looping decoration, no parallax, nothing that flashes more than 3 times a second.
- Timings are tokens in `theme.slint` (`anim`, `anim-slow`) only.

## 4. Responsive layouts

- **Interface size "Automatic"** becomes the default for new settings files (existing files keep
  their percentage): scale = clamp(window height / 800, 1.0, 2.0) in steps of 0.05, still limited
  by `Theme.fit`. Steam Deck 1280x800 → 100%; a 1080p TV → 135%; 4K at OS scale 200% → 135%.
  Manual percentages stay available (75–200%).
- **Breakpoints** (logical size after scale):
  - Wide (width ≥ 1100u): current layouts.
  - Compact (width < 1100u, or portrait): two-column screens become one column (menu above
    content; Home artwork above the title and Play). Nothing is hidden.
  - Ultrawide (aspect > 2.1): content stays centered at max 1600u wide; the background artwork
    fills the window.
- Minimum window size 640x400 logical; below `fit` 0.6 the pages scroll (existing ScrollPage).
- **Layout snapshots**: a test renders every screen with Slint's software renderer (no window)
  at 1280x800, 1920x1080, 1180x780 at 200%, 800x600 (compact) and 2560x1080 (ultrawide), in
  English, German and the pseudo-locale, into `target/ui-snapshots/<locale>/<screen>-<size>.png`.
  The test fails if rendering fails. A human or reviewer looks at the images; an automated check
  asserts that no text element's width exceeds its parent (where the testing backend exposes
  geometry).

## 5. Optional developer support link

Already parsed (`[support]` url/label/message) and shown in Settings. Phase 5 completes the rules:

- Shown only in Settings > About and Game Info, never in setup, on Home, before Play, or in a
  dialog. No timer, no repeated reminder, no badge.
- The button text is the maintainer's label; under it a fixed, translated line: "Voluntary. The
  game and Recomp Hub work fully without it." The maintainer's message follows.
- Pressing it shows the full URL and "Open in your browser" / "Back". Only then is the URL opened
  with the OS handler (existing `open_url`, https only).
- A player setting "Show support links" (default on) hides it. A manifest without `[support]`
  shows nothing.
- No claim of anonymity anywhere.

## 6. About screen

Settings > About: Recomp Hub version, build commit (from `RECOMP_HUB_COMMIT` set by CI, else
"local build"), platform, license (GPL-3.0-or-later, short text), "Third-party licenses" (shows
`THIRD_PARTY_NOTICES.txt` from next to the program in a scroll box; if missing, says the file is
not included in this build), source code link (`repository` from Cargo.toml, opened only on
press), the game's support link (section 5).

## 7. Packaging

- **Icon**: an original design (no console or third-party branding): `assets/icon/recomp-hub.svg`
  as the source, PNG 16–512 and a multi-size `.ico`, made by `tools/make-icons` (resvg) and
  committed. The window icon is the app icon unless the manifest's `artwork.icon` loads, then
  that one (closes a known gap).
- **Windows**: `build.rs` embeds the icon and version info (`winresource`), and an application
  manifest with per-monitor DPI awareness v2 and long-path awareness. Package: portable ZIP
  `recomp-hub-<version>-windows-x64.zip` with `recomp-hub.exe`, `LICENSE`, `README.md`,
  `THIRD_PARTY_NOTICES.txt`, `adapters/`.
- **Linux**: `recomp-hub-<version>-linux-x64.tar.gz` (binary, docs, notices, adapters, `.desktop`
  file, icons, AppStream metainfo) and `recomp-hub-<version>-x86_64.AppImage`. App id
  `io.github._8bitninja64.RecompHub`. The AppImage is built in CI only, with appimagetool pinned
  by version and SHA-256. Built on ubuntu-22.04 for glibc compatibility (SteamOS).
- **Packaging tool** `tools/package` (Rust): given a built binary, makes the ZIP or tar.gz with
  fixed file order and timestamps (reproducible), and writes `SHA256SUMS`. Tests check archive
  contents.
- **Third-party notices**: `cargo about` (pinned version, installed in CI) generates
  `THIRD_PARTY_NOTICES.txt` from `about.toml` and a template; `cargo deny check licenses` with an
  allow-list compatible with GPL-3.0-or-later fails CI on a new incompatible license. Fonts
  bundled by Slint are listed too.
- **Single instance per game**: a lock file `<hub data>/games/<id>/hub.lock` (fs4, exclusive,
  held while running). A second Recomp Hub for the same game shows "Recomp Hub is already open
  for <game>" and exits without launching anything (direct launch included). A stale lock after a
  crash is released by the OS. End-to-end test with two processes.
- Bundling with a game: `docs/ADDING_A_GAME.md` explains how a port ships `recomp-hub(.exe)` next
  to its program with its manifest.

## 8. Release automation

- `.github/workflows/release.yml`, on tags `v*.*.*` and `workflow_dispatch` (dry run):
  1. Fails if the tag differs from the workspace version.
  2. Windows and ubuntu-22.04: `cargo test --workspace --locked`, release build,
     `RECOMP_HUB_COMMIT` set, notices generated, packages made, AppImage on Linux.
  3. `SHA256SUMS` for all assets. If the secret `MINISIGN_SECRET_KEY` exists, `SHA256SUMS.minisig`
     is made; otherwise the job log says the release is unsigned (never a fake signature).
  4. A **draft** GitHub Release with the assets and the changelog section for that version. A
     person publishes it. Nothing is published automatically.
- `ci.yml` gains: `cargo clippy -D warnings`, `cargo fmt --check` only if the tree is already
  formatted (check first; do not reformat the codebase in this phase), the i18n check (part of
  `cargo test`), `cargo deny check licenses`.
- `CHANGELOG.md` (Keep a Changelog) with an entry per phase, used by the release job.
- No tag is pushed and no release is made in this phase without the user's go-ahead. The
  workspace version stays `0.1.0` until the user chooses the first release number.
- Recomp Hub does not look for its own releases (out of scope; it is updated with the game or by
  hand).

## 9. Known gaps fixed in this phase

- Second Recomp Hub process (section 7).
- Window icon (section 7).
- Focus after leaving Recomp Options / Multiplayer (section 2).
- Text fields without Steam need a keyboard (section 2).
- Mods screen worker errors not logged: give workers the log path.
- Diagnostics: adapter names in the game's log are redacted (names from `net::adapters()` at
  report time, also the Windows adapter descriptions). New optional manifest
  `[diagnostics] redact = ["<regex>", ...]` for game-specific secrets (friend codes): at most 16
  patterns, each at most 200 characters, compiled with the `regex` crate (linear time) with a size
  limit; invalid patterns reject the manifest. Matches are replaced with `[redacted]` in the
  report and ZIP preview, before the player sees or shares it. A game's manifest adds a pattern
  only if the game's log really prints a friend code (check its sources; if it
  does not, add none and say so).

## 10. Documentation

- `README.md`: current feature table (all phases), screenshots taken from the layout snapshots
  (English, 1280x800) stored under `docs/images/`, install for players, Steam Deck steps.
- `docs/USER_GUIDE.md`: for players, every screen, controller and keyboard, troubleshooting.
- `docs/ADDING_A_GAME.md`: for port maintainers: manifest walkthrough, testing with the test game,
  bundling, support link rules.
- `docs/DESIGN_SYSTEM.md`: tokens (colors, type, spacing, motion), components, focus, dialogs,
  progress, toasts, theme variants, how a game themes itself, contrast rules.
- `docs/TRANSLATING.md`, `docs/RELEASING.md`, `CONTRIBUTING.md`, `SECURITY.md`, `CHANGELOG.md`.
- `docs/STATUS.md` and `docs/ARCHITECTURE.md` (decision D7 localization, D8 packaging).

## 11. Out of scope (documented)

Self-update of Recomp Hub, installers (MSI/NSIS), Flatpak/Flathub, macOS, Android, code-signing
certificates (Windows SmartScreen warns on unsigned programs), translated manifest text, live
announcements for screen readers if Slint lacks them, Linux system accessibility preferences.

## Settled during implementation

(Agents add entries here: what was decided and why.)

- core-gaps: `hub_core::instance::acquire(hub_dir, game_id)` takes `<hub>/games/<id>/hub.lock`
  with fs4's `try_lock` (called fully qualified: std's own `File::try_lock` would shadow it).
  The file is opened without truncation and never written or deleted, by the holder or a loser:
  deleting it could let a third process lock a fresh file while the second holds the old one.
  Tested with two handles in one process, a foreign handle, and a child process that is killed.
- core-gaps: `hub_core::system_accessibility()` returns `Accessibility { reduced_motion,
  high_contrast }` (both `Option<bool>`); a failed `SystemParametersInfoW` call gives `None`
  rather than a guess. Applying it to a new settings file is the app/state side.
- core-gaps: manifest `redact` patterns are compiled by `hub_manifest::compile_redact_pattern`
  (one place for the rules): size limit and DFA size limit 1 MiB each; length counted in
  characters; a pattern that matches the empty text is refused (it would mark every gap), and at
  redaction time empty matches are skipped anyway. Only the first 16 are compiled during
  validation (bounded work).
- core-gaps: redact patterns run first, on the game's raw text, before the built-in rules (a
  maintainer writes them against the game's log). The manifest copy in the ZIP is not redacted
  (it holds the patterns, no player data).
- core-gaps: adapter names become `<adapter>` as whole words (ASCII case ignored), after online
  names and before the user name (a name such as "Alice Home LAN" is hidden whole). Default
  names that identify nobody (`Ethernet 2`, `Wi-Fi`, `Local Area Connection* 10`, `eth0`,
  `wlan0`, `lo`) are kept, like generic account names, so logs stay readable. The names are read
  from `hub_core::net::game_list` in `Redactor::from_env` (report time); a redactor built by
  hand (tests) has none, so tests do not depend on this PC's adapters.
- core-gaps: the first real game gets no redact pattern: in its sources the log never prints the friend code; it prints only the
  address, adapter name and online name, which the built-in rules hide.
- i18n: the gettext domain is `recomp-hub`: slint-build 1.19.1 sets `translation_domain` from
  `CARGO_PKG_NAME` and loads `<dir>/<lang>/LC_MESSAGES/recomp-hub.po` (folders without that file,
  the `.pot` and a README are skipped). Slint looks a message up by msgid + msgctxt only and
  treats fuzzy/empty entries as untranslated; hub-i18n does the same (checked against rspolib).
- i18n: `@tr` syntax understood by the extractor is exactly slint 1.19's: plain literal,
  optional `"ctx" =>`, optional `| "plural" % expr`, then arguments; escapes `\" \\ \n \u{..}`;
  `{}`, `{0}`, `{n}` placeholders, `{{`/`}}` literal braces. `@tr` inside `\{ }` string templates
  is found; `@tr` in comments or plain strings is not.
- i18n: `tr!`/`trn!` check placeholders in an inline `const` block: a `{name}` without a value,
  an unused value, `{}` (unnamed) or `n` given as a named value in `trn!` fails to compile
  (compile_fail doctests). `tr!("ctx" => "text")` and `trn!("ctx" => ...)` take a context.
- i18n: the "outdated .pot" check compares messages (context, msgid, plural, order), not the
  `#: file:line` references, so moving code does not fail CI; `extract` still writes references.
- i18n: extra tool commands: `merge` (extract, then update every `.po`: translations, translator
  comments and flags kept, new messages empty, removed ones kept as `#~`, revived when used
  again) and `pseudo OUT` (writes a complete pseudo-locale `.po`). The check also fails on a
  wrong `Language` header, a `Plural-Forms` that is not the language's rule, a partly filled
  plural, and a `.po` folder hub-i18n does not embed (or the reverse).
- i18n: pseudo-locale code is `x-pseudo` (`hub_i18n::PSEUDO_LOCALE`); `set_language("x-pseudo")`
  switches Rust text, and `hub_i18n::pseudo_po(pot)` can generate a catalog so Slint text can be
  bundled in the pseudo-locale too (for snapshots). Never in `hub_i18n::LANGUAGES`.
- i18n: `HubSettings` keeps `ui_scale: u32` and adds `ui_scale_auto: bool` (so existing code
  compiles; the percentage is remembered while Automatic is on). Missing fields in an existing
  file: `ui_scale_auto` = no `ui_scale` saved; `system_preferences_applied` = true (a file that
  exists is not a first run). `HubSettings::default()` (no file) has Automatic on and the flag
  off; `apply_system_preferences_once(high_contrast)` turns preferences on only
  once and returns whether to save. A damaged file starts over like a first run.
- i18n: glossary words chosen in the `.po` headers: de Spielen / Abgesicherter Modus / Mods /
  Recomp-Optionen; fr Jouer / Mode sans échec / mods / Options Recomp; es Jugar / Modo seguro /
  mods / Opciones de Recomp; it Gioca / Modalità provvisoria / mod / Opzioni Recomp.
- packaging: Windows resources are written by `build.rs` itself as a `.res` file (icon group,
  VS_VERSIONINFO, RT_MANIFEST) and passed with `cargo:rustc-link-arg-bins`; the MSVC linker
  takes `.res` directly. Not `winresource`: it is not in the local cargo registry and this phase
  allows no downloads. GNU-target builds get a warning and no resources. CI checks the result
  with `package check-exe` (icon sizes, FileVersion, PerMonitorV2, longPathAware, asInvoker).
- packaging: `RECOMP_HUB_COMMIT` must be 1-64 chars of `[0-9A-Za-z._-]` (else the build fails);
  it is passed as `rustc-env` and appended to the Windows ProductVersion (`0.1.0 (abc1234)`).
- packaging: with no `<lang>/LC_MESSAGES/recomp-hub.po` present, build.rs skips bundling with a
  cargo warning (Slint refuses an empty folder) instead of failing the build.
- packaging: icon = play triangle inside a circular "rebuild" arrow on a dark rounded square,
  drawn on a 64-unit grid. ICO entries below 256 are 32-bit BMP (every Windows component reads
  them), 256 is PNG; 512 exists only as PNG (ICO cannot hold it). The committed-files test
  compares decoded pixels with a tolerance of 2 per channel, so a rasterizer float difference
  between machines cannot make CI flaky.
- packaging: archives have one top-level folder `recomp-hub-<v>-<platform>`; both also carry
  `CHANGELOG.md`. Entry time = `--mtime`, else `SOURCE_DATE_EPOCH` (CI: commit time), else
  1980-01-01, rounded down to an even second (ZIP's 2-second steps) so ZIP and tar agree; the
  archive is read back and compared with the plan before it gets its final name.
- packaging: the Linux tar.gz uses an FHS-like `share/` tree (applications, metainfo,
  hicolor icons incl. scalable SVG). The AppDir maps metainfo to `usr/share/metainfo/<id>.appdata.xml`
  (the name appimagetool 13 looks for) and adapters to `usr/share/recomp-hub/adapters/`.
- packaging: appimagetool is AppImageKit release 13 (the last numbered release; the newer
  appimagetool only has a moving "continuous" tag), run with `--appimage-extract-and-run
  --no-appstream` (no FUSE on runners; AppStream is validated in ci.yml instead).
- packaging: THIRD_PARTY_NOTICES.txt is generated once (Linux job) and shared by both builds;
  about.toml covers both targets. Slint 1.19.1 embeds its Inter font only on wasm/QNX, so the
  Windows/Linux program contains no font file; the notices say text uses system fonts.
- packaging: `cargo fmt --check` is not in CI: the tree is not rustfmt-clean (no rustfmt.toml;
  long lines throughout), checked 2026-12-16.
- packaging: CI and release pin Rust 1.100.1 with `rustup` (no third-party toolchain action);
  cargo-deny, cargo-about and rsign2 are installed with `cargo install --locked --version`.
  Signing uses rsign2 (minisign-compatible) and expects a key without a password.
- harness: one headless platform for both jobs: `i-slint-backend-testing`'s `TestingBackend`
  with `renderer_name: "software"` (mock time, no event loop) renders with
  `Window::take_snapshot` and answers element queries. The platform is per thread in Slint
  1.19.1, so each test installs it on its own thread and the sizes render in parallel (one test
  per size). No other test in the recomp-hub binary may create a Slint window.
- harness: "1180x780 at 200%" is a window scale factor of 2 (physical 2360x1560, file
  `-1180x780@2x.png`): the interface size setting would be capped by `Theme.fit` there and
  render the same as 100%.
- harness: snapshot locales come from `RECOMP_HUB_SNAPSHOT_LOCALES` (default `en`); a locale
  not bundled in the Slint translations fails the test (no silent English fallback). The
  fixture text set from Rust is English in every locale until the fixture goes through `tr!`.
- harness: element queries need the Slint compiler's debug info; without it the checks fail
  with a message instead of passing on an empty tree. Accessibility and focus checks use a
  1280x2400 window (interface size still 100%) because the queries skip what a scrolling page
  clips away.
- harness: "missing role" = a `TouchArea`/`FocusScope`/`TextInput` with no role that is not
  inside an element with a control role (button, checkbox, combobox, switch, radio, tab, list
  item, slider, spinbox, text input); a TouchArea and FocusScope with the same bounds count as
  one control. Landmark and container roles do not cover their contents. Ratchet per screen in
  `MISSING_ROLE_BASELINE`; `RECOMP_HUB_A11Y_STRICT=1` requires 0. Unlabeled button-like roles
  always fail.
- harness: focus order = HubButtons in reading order (rows by y within 4 px, then x), checked by
  Tab presses and `Theme.focus-*`. The autofocused first button is checked by the wrap-around
  (its `changed focused` handler does not fire for focus taken in `init`).
- harness: no "text wider than its parent" check: the testing API has no parent access; the
  images are reviewed by people instead.
- ui: the accent is kept at 4.5:1 (not only 3:1) against bg, surface and surface-2, because
  setting values are drawn in the accent color as text. Muted and status colors are moved
  towards the text color until they reach 4.5:1; a middle-grey manifest background is moved away
  from the text color. `ui_logic::palette` does it; theme.slint's defaults equal the default
  palette (unit test).
- ui: Compact is decided on the chosen interface size (not the fitted one) and has its own
  design size 640x600, so 800x600 is one column at 100% instead of a shrunken wide layout.
  The window computes size and breakpoints in theme.slint; `ui_logic` holds the same rule and
  the harness checks they agree.
- ui: Ctrl+0 sets Automatic. The Settings row cycles Automatic, 100, 125, 150, 175, 200, 75, 90.
- ui: focus restoration uses a `Focus` global: HubButton has a `restore-key`, the focused
  button's key is in `Focus.current`; Rust remembers it per screen when the screen is left and
  sets `Focus.restore` (for 250 ms) only for a key whose button is on the target screen now, so
  a missing button never leaves a screen without focus.
- ui: an autofocused button reports its position 200 ms after it is created (after the 8u entry
  slide); the harness accepts up to 8 px of vertical difference for it.
- ui: on-screen keyboard: Rust builds the keys from the TextRule and moves the focus
  (`kb-nav`, `want-focus`); Shift is one-shot; Done saves only when Save would be offered;
  Cancel and Back put the text back. Controller directions become arrow keys while it is open.
  Steam's keyboard is assumed when SteamTenfoot, SteamGamepadUI or SteamDeck is "1"; then
  Confirm keeps arriving as Return.
- ui: ScrollBox has role region with a label; the harness rule is "an interactive element has,
  or is inside, an element with a role other than none/text and a non-empty label".
- ui: single instance: an `Io` error from the lock is logged and Recomp Hub opens without it. A
  second process shows "Already open" with Quit only (no game folder choice) and starts
  nothing; with `RECOMP_HUB_NO_DIALOG=1` it prints the message and exits with code 2 (used by
  the two-process test `apps/recomp-hub/tests/single_instance.rs`).
- ui: the controller's directions are now Up/Down/Left/Right (left stick: the larger axis);
  outside the keyboard Up/Left are Shift+Tab and Down/Right Tab, as before.
- ui: the log path is a process-wide `Mutex`, so worker threads (mods, updates, reports) log.
- ui: the Mods card holds its two pages in a VerticalLayout (it was blank). After a remove or
  delete the next mod row takes the focus, else the previous one, else the first button.
- ui: the source link is `CARGO_PKG_REPOSITORY` (set in apps/recomp-hub/Cargo.toml), shown only
  when it is https and opened only when pressed. The support button opens its address only
  after the open-a-link step (URL shown, Back focused); the game's other links open directly as
  before.
- strings: `slint_text_check` (test in apps/recomp-hub) flags any quoted literal with a letter in
  text, label, hint, title, value, detail, message, footer, placeholder-text, accessible-* or a
  `property <string>` default that is not inside `@tr(...)`. Allowed: the brand ("Recomp Hub",
  "RECOMP HUB", " - Recomp Hub" window title) and the key caps "Enter"/"Esc".
- strings: translator notes are written as `// TRANSLATORS:` comments next to the message; the
  extractor does not copy them into the .pot yet (request to the i18n tool owner).
- strings: errors from the core crates are shown as a translated lead sentence plus the English
  detail (`"The update failed: {error}"`); log lines stay English and keep the plain detail.
- strings: on/off, Place and similar words are never put into a sentence: each state has its own
  full sentence (`"{name} is now on…"` / `"…off…"`), so translations can inflect.
- strings: English lists join with `options_view::list_text` (`"{list} and {last}"`); sizes are
  formatted before translation (`"{size} MB"`), as placeholders take no format specs.
- strings: not translated: brand name, controller brand names, key caps, platform names, CLI
  `--help`/`--version` and stderr, the comment header Recomp Hub writes into the game's
  settings file, manifest text, file names, URLs and log lines.
- strings: HubButton values wrap (at most 240 units wide, at least their own width up to 96
  units), so a long translated value no longer pushes the button out of a narrow column.
- strings: the Game Info folder list no longer compares its translated label: Recomp Hub's own
  logs are recognised as the last entry.
- translate-de: German uses informal "du"; update = Update, setup = Einrichtung, diagnostics =
  Diagnose, shader = Shader, controller = Controller, home screen = Startseite, Removed mods =
  Entfernte Mods; keys Strg/Umschalt/Rücktaste/Leertaste; file-type lists go in brackets
  ("Datei ({extensions})") so any extension list reads correctly. The `.po` has no `#:`
  references (`merge` adds them from the template).
- translate-fr: French uses "vous"; update = mise à jour, setup = configuration, diagnostics =
  diagnostic, shader = shader, controller = manette, settings = paramètres, preset = préréglage,
  Removed mods = Mods retirés; keys Ctrl/Maj/Retour arrière/Espace; sizes Ko/Mo/Go/To. Button
  names in sentences go in « ». Sentences that would need gender agreement with an inserted
  value use a colon instead ("{setting} est maintenant : {value}", "Accepte : {what}"). Spaces
  before : ; ? % are plain (the edit tools cannot write U+00A0; no-break spaces are a later
  review item). No `#:` references (`merge` adds them).
- translate-it: Italian uses informal "tu"; update = aggiornamento, setup = configurazione
  (button Configura, Setup & Repair = Configura e ripara), diagnostics = Diagnostica, shader =
  shader, controller = controller, mod is masculine and invariable (il mod, i mod), Removed mods
  = Mod rimossi, on/off = Attivo/Disattivo, home screen = schermata principale, About = Info su
  Recomp Hub; keys Maiusc/Backspace/Spazio/Ctrl. "The game uses it at its next start" becomes
  "Vale dal prossimo avvio del gioco" (no pronoun to agree with the mod). No `#:` references.
- translate-es: Spanish (Spain) uses "tú"; update = actualización, setup = configuración (button
  Configurar, Setup & Repair = Configurar y reparar), settings = ajustes (so it never clashes
  with setup), diagnostics = Diagnóstico, shader = shader (la caché de shaders), controller =
  mando, preset = preajuste, Removed mods = Mods quitados (Quitar / Recuperar / Eliminar del
  todo), on/off = Activado/Desactivado; keys Mayús/Retroceso/Espacio/Ctrl. Button names in
  sentences go in « » only where English quotes them. "{setting} is now {value}" becomes
  "{setting}: ahora {value}" (no gender agreement). `#:` references kept as in the template.
- integrate: build.rs turns on Slint debug info when `PROFILE` is `debug` (so plain
  `cargo test` runs the harness's element queries; release builds have none) and prints
  `rerun-if-changed=ui` on every host, not only Windows.
- integrate: the pseudo-locale is bundled as one more Slint language (`x-pseudo`) in every
  build: build.rs copies the catalogs into `OUT_DIR/translations` and writes
  `hub_i18n::pseudo_po(pot)` there (a file is rewritten only when its bytes change, so Cargo
  does not rerun the script on every build). It is still never in the language list;
  `RECOMP_HUB_PSEUDO_LOCALE=1` now switches the window's text too. hub-i18n is a build
  dependency of the app for this.
- integrate: snapshot locales default to `en,de,x-pseudo` (`pseudo` accepted as an alias). For
  `x-pseudo` the fixture text set from Rust goes through `hub_i18n::pseudo` as well; brand,
  versions, URLs and key caps stay raw.
- integrate: pseudo-locale padding comes in runs of at most 10 tildes separated by spaces. One
  unbreakable run of up to 30 tildes was wider than any real word and pushed the diagnostics
  value out of its column, a problem no real translation has.
- integrate: `hub_i18n::set_thread_language(Some(code))` overrides the language on one thread
  (tests only; the app uses `set_language`), so the language-switch test can run in parallel
  with tests that expect English. `main.rs` `language_for(settings)` is split out of
  `apply_language` so the test uses the app's own rule.
- integrate: the two-process test lives in `apps/recomp-hub/tests/single_instance.rs` (it needs
  `CARGO_BIN_EXE_recomp-hub`). Its "game" is the test binary itself (filter `game_stand_in`,
  enabled by the manifest's `[launch.env] RECOMP_HUB_TEST_STAND_IN = "1"`), so it needs no
  other package's binary and runs with `cargo test -p recomp-hub`.
- integrate: the extractor copies a `// TRANSLATORS:` comment (plus `//` lines directly under
  it) that ends at most 3 lines above a message into the template as `#.`; `merge` then put the
  `#.` and `#:` lines into every `.po` (no `msgstr` changed).
- integrate: `hub_core::net::labels()` lists every adapter name and Windows adapter description
  once; the report redactor uses it, so descriptions are hidden too.
- integrate: on Linux the end-to-end tests that copy a program and then run it copy it with
  `cp` in a child process: a file the test process held open for writing is inherited by a
  process another test thread starts at that moment, and running the copy then fails with
  ETXTBSY ("Text file busy"; reproduced under load, gone in 150 loaded runs). Lock tests that
  take a lock right after releasing it retry for up to 5 s for the same reason (a forked child
  holds the `flock` until its exec). Recomp Hub itself opens its files close-on-exec.
- integrate: the workspace optimizes `i-slint-renderer-software`, `i-slint-core`, `png`,
  `fdeflate` and `miniz_oxide` in dev/test builds (snapshot rendering), no behaviour change.
- review-i18n: `check` requires `{n}` in every plural form that a language uses for more than
  one count (`PluralRule::single_count`): form 1 everywhere and French form 0 (0 and 1), so
  "Un mod" cannot show for 0. French "The check is fine." became "{n} vérification réussie.".
- review-i18n: `check` also requires a line break at the start or end of a translation exactly
  where the source has one (gettext `msgfmt -c` rule).
- review-i18n: at run time hub-i18n leaves out an entry whose placeholders do not match its
  source (`placeholders::translation_fits`), so that message is English instead of showing a
  raw `{name}` or losing a value; a test checks that no shipped entry is dropped this way.
- review-i18n: a repository test keeps safety words identical across screens per language
  (Safe Mode, "for good", Removed mods, "not deleted", "cannot be undone", Voluntary, "Nothing
  is sent", "sends nothing", "opens no ports", "Nothing is installed without your choice").
- review-i18n: Spanish "Delete for good" is "Eliminar definitivamente" (was "Eliminar del todo",
  which reads as "delete completely"); German Safe Mode restores use "wiederherstellen", not
  "zurücksetzen" (which reads as "reset to defaults").
- review-trust: manifest `redact` patterns now run last, after every built-in rule
  (supersedes the core-gaps "patterns run first" entry). Run first, a hostile pattern such as
  `\.5\b` or `@` split an address so the built-in rule missed the rest ("192.168.1[redacted]").
  Run last, a pattern can only hide more. A pattern for the secret's own shape (a friend code)
  is unaffected; one that relies on surrounding text may see `<user>`, `<ip>` etc. there.
- review-trust: all patterns search the same text in one pass (a flag per byte; overlapping or
  touching matches become one `[redacted]`). Applied one after another, each pattern also
  matched the previous ones' `[redacted]`: 5 patterns grew 1152 bytes to 4.8 MB, 16 would run
  out of memory. Output is now at most about 5.5x the input.
- review-trust: measured cost of the worst accepted patterns (lazy-DFA blow-ups such as
  `[01]*1[01]{20}`, `\w*a\w{15}`, Unicode classes, `(.*)` chains): release, 1 MiB, one
  pattern: 50-210 ms (built-in rules alone 65 ms); all 16 at once over 256 KiB: 96 ms release,
  1.9 s debug. Linear; patterns like `\w{1,30}@\w{1,30}` are refused by the 1 MiB size limit.
- review-trust: `[diagnostics] logs` takes at most 16 entries (`MAX_DIAGNOSTIC_LOGS`; each can
  bring 20 files of 1 MiB). The ZIP holds at most 32 MiB of log text (`LOG_BUDGET`); a file
  that would go over it is listed as skipped with the reason. `redact_patterns()` never
  compiles more than 16, even for an unvalidated manifest.
- review-trust: adapter names are hidden only when at least 4 characters with at least 2
  letters or digits (matched as plain text, so regex characters mean nothing). An adapter named
  "Net", "VPN" or "----" garbled every "[net]" prefix, "LAN/VPN" and separator line; such short
  names identify nobody.
- review-trust: the lock file is opened on Windows without `FILE_SHARE_DELETE`, so while it is
  held nobody can delete or rename it and give a second Recomp Hub a fresh file to lock (std's
  default share mode allowed that). On Unix another program of the same user could still unlink
  it; Recomp Hub never does. A read-only lock file is opened for reading and still locks.
- review-trust: a lock file that cannot be used (folder in its place, no permission, a network
  file system without locks such as NFS without lockd) is `InstanceError::Io`, whose text names
  the file and says the game is not protected against a second Recomp Hub; the player still
  plays (the ui entry above). SMB shares on Windows lock normally; a lock held over a share by a
  PC that crashed is released when the server drops its session.
- review-a11y: a component whose root sets `accessible-role: none` becomes, wherever it is used,
  an accessibility node with no role and no name (Slint 1.19 `lower_accessibility`: the use
  inherits the binding, so it is marked accessible; AccessKit maps it to `Unknown`, UIA shows an
  unnamed "Custom"). That was the prompt glyphs' empty elements. Glyph's root now has no role
  and its key cap text is `none`; `slint_text_check::no_component_root_sets_role_none` keeps it
  so (the testing backend cannot tell the two cases apart, so the check reads the sources).
- review-a11y: texts that can be empty are created only when they have text (header game name,
  home subtitle, prompt footer); the harness fails on any text element with an empty name.
- review-a11y: the focused button, focused primary button and selected browser row get their
  own color tokens (`focus-surface`, `accent-focus`, `selected`) from `ui_logic::palette`
  instead of `brighter()`/`transparentize()` in Slint: the default theme keeps the same colors
  (unit test), and a theme where the lighter surface would make text unreadable (mid-tone or
  saturated colors) gets one pulled back towards its base until every text on it reaches 4.5:1.
  The background correction also checks a pill tinted with the text color, so status colors
  moved towards the text later cannot push the pills below 4.5:1. A sweep of 5000 manifest
  color sets checks every pair.
- review-a11y: reduced motion is checked twice: `slint_text_check::every_animation_follows_reduced_motion`
  (every `animate` uses `Theme.anim`/`anim-slow`, every `animation-tick()` sits in an
  `if ... !Theme.reduced-motion`) and a harness test that a new screen is in place at once.
- review-a11y: the focus test walks every screen with Tab and Shift+Tab (enabled HubButtons and
  ScrollBoxes in element order, which is Slint's focus chain); the file browser (its list keeps
  Tab and the directions) and the text field (its own test) are checked separately.
- review-a11y: Home's status detail is drawn in the opaque text color (it was 85%, which fell
  below 4.5:1 on saturated manifest backgrounds; found by the color sweep).
- review-a11y: Windows UI Automation dump of the debug build with examples/test-game (temporary
  APPDATA, process stopped by its PID): 13 elements, all named (window, 7 texts, 5 buttons;
  the 2 unnamed glyph elements and the empty header text of the integration run are gone).
- review-packaging: `cargo about generate` gets `--config about.toml`: with `--manifest-path
  apps/recomp-hub/Cargo.toml` cargo-about looks for `about.toml` next to that manifest, so the
  root allow-list would not have been used. A test keeps deny.toml `allow` and about.toml
  `accepted` identical (every license in Cargo.lock is covered; listed from `cargo metadata`).
- review-packaging: SHA256SUMS is signed by `package sign` (minisign crate 0.11, already in
  Cargo.lock) instead of rsign2: rsign2's handling of password-less keys could not be checked
  offline, and minisign 0.11 refuses to load an unencrypted key through the normal path. The
  tool takes the key only from `MINISIGN_SECRET_KEY`, accepts only Ed25519 keys without a
  password (SLH-DSA, the minisign 2 default, cannot be checked by minisign 0.12 or
  minisign-verify 0.3), checks the key against `MINISIGN_PUBLIC_KEY` when set, verifies the
  written signature before naming it `.minisig`, and never repeats key text in errors. It is
  built in the step before the key enters the environment.
- review-packaging: build.rs passes `/Brepro` to the MSVC linker (no link time in the PE
  header). Two release builds of the same sources still differ in `.text` (the Slint generated
  code was identical), so the program itself is not bit-reproducible; archives are, given the
  same program (checked: two runs, same SHA-256 for the ZIP and the tar.gz).
- review-packaging: workflow rules are tested as text in tools/package: one `contents: write`
  (draft job, push only, `--draft --verify-tag`), appimagetool checksum checked before
  `chmod`/run, every `cargo install` pinned and `--locked`, secrets only as step env values.
- review-visual: cards with `max-width` also set the same `preferred-width`, so a card keeps
  its width whatever its content (choice, text field, graphics and link cards were shrinking,
  and the text-field card jumped when the keyboard opened).
- review-visual: `ScrollBox` lays its content from the top (`alignment: start`); diagnostics
  rows were spread over the whole box.
- review-visual: Home text is limited to a 600u column, and with game art the scrim is opaque
  enough behind that column (plus a band behind the footer) for 4.5:1 over white art. Tested by
  `home_text_is_readable_over_bright_art` at every snapshot size, with and without Automatic
  size. Without art Home looks as before.
- review-visual: snapshots use the Automatic interface size like the app; fixture labels are
  translated into the snapshot locale (only strings with a catalog entry change); a `home-art`
  shot shows Home over bright generated art; Mods and Recomp Options start with focus on their
  first row, as the app does.
- review-visual: the compact Updates release-notes box is 140u high (220u otherwise), so the
  heading and Install button fit in 800x600 together.
- review-visual: Info columns get equal width (`preferred-width: 1px` on both); the setup
  controller names are left-aligned next to their dot.
- docs: README screenshots are copies of the English 1280x800 layout snapshots (UI test sample
  data "Example Game"): home, setup-prepare, settings, diagnostics, options-page in
  `docs/images/`; refresh them by copying from `<target dir>/ui-snapshots/en/` after a visible
  UI change.
- docs: SECURITY.md asks for reports through GitHub's private vulnerability reporting on the
  repository, with a contact-request issue as fallback; whether private reporting is enabled
  was not checked.
- docs: ADDING_A_GAME.md tells port maintainers that game updates installed through Recomp Hub
  never replace `recomp-hub.toml` or `recomp-hub(.exe)` (the updater's always-preserve list), so
  manifest changes reach only players who install a release by hand. (Changed in 0.3.0:
  PHASE2_DESIGN.md "The launcher and its manifest".)
- final: every `HubSettingsFile` field is read leniently (`state::lenient`): a value of the
  wrong type is read as missing, so one hand-edited field no longer sets the whole
  `settings.json` aside and resets every choice. A file that is not JSON (or not an object of
  settings) is still moved to `.json.damaged`. Tested in `crates/hub-core/tests/settings_compat.rs`.
- final: when the lock file cannot be used (`InstanceError::Io`), Recomp Hub still opens and
  adds one start-up note: "Recomp Hub could not check whether it is already open for this
  game. Close any other Recomp Hub window for it before playing." (shown once per start, like
  the other start-up notes; the reason stays in the log).
- final: the details Recomp Hub writes itself are translated: "{file} is not a text settings
  file", the internal-error text of the preset read (reuses the options screens' text), and the
  mod read-back failure as two full sentences ("{name} is still on" / "{name} is still off")
  instead of an English sentence around a translated On/Off.
- final: README screenshots refreshed from the final English 1280x800 snapshots (after the
  review-visual and review-a11y changes).
