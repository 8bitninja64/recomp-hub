# Contributing to Recomp Hub

Thank you for helping. Recomp Hub is a launcher for many games, so its rules are strict: please
read them before opening a pull request.

## Before you start

- Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) (decisions D1-D8) and
  [docs/STATUS.md](docs/STATUS.md) (what works, what is untested, known gaps).
- For a larger change, open an issue first and describe the problem and the plan.
- Bug reports: attach a diagnostic report (Settings > Diagnostics > Save a diagnostic report).
  Read its preview before you share it.
- Security problems: do **not** open a public issue; see [SECURITY.md](SECURITY.md).

## Rules

- **Game-agnostic code.** No game names in code. Game specifics live in manifests (`adapters/`).
- **A manifest is untrusted data.** A new manifest field needs validation in `crates/hub-manifest`
  and tests in `crates/hub-manifest/src/tests.rs` (accepted and refused cases). Never add a field
  that runs a command, names a program outside the game folder or a path outside its folder.
- **Never show success that was not checked on disk** (`hub_core::status`, read-back after
  writes).
- **Never modify player files silently**, and never include or download game data.
- **Do not change other projects** (game ports) to fit the launcher. Integrate through what they
  already offer and document any gap in `docs/STATUS.md`.
- **Hide unimplemented features.** No decorative or placeholder buttons.
- **No new network traffic.** The only requests Recomp Hub makes are the game-update checks and
  downloads in `hub-update` (GitHub, HTTPS only) and links the player opens. No telemetry.
- **Text files are LF** (`.gitattributes`). Watch out for tools that write CRLF on Windows.

## Code

- Rust (edition 2024, see `rust-version` in `Cargo.toml`), UI in Slint 1.19 (`apps/recomp-hub/ui`).
- Logic belongs in the crates (`hub-core`, `hub-update`, `hub-mods`, `hub-diagnostics`,
  `hub-manifest`) where it can be tested without a window; the app wires it to the UI.
- **Write a failing test first** for each rule where practical. End-to-end behaviour is tested
  against `tools/test-game`, which acts like a port.
- **User-visible text** goes through `@tr("...")` in Slint and `tr!` / `trn!` in Rust, with named
  placeholders. Run `cargo run -p hub-i18n-tool -- merge` after adding or changing text; new
  messages may stay untranslated (they show in English). Give translators a
  `// TRANSLATORS:` note where a word is ambiguous. See [docs/TRANSLATING.md](docs/TRANSLATING.md).
- **UI changes**: use the tokens and components of [docs/DESIGN_SYSTEM.md](docs/DESIGN_SYSTEM.md),
  keep everything reachable with a controller (one focus chain, an autofocus button per screen),
  and look at the layout snapshots in English, German and the pseudo-locale at every size
  (`cargo test -p recomp-hub ui_harness`, images in `target/ui-snapshots/`).
- Slint notes for 1.19: use `content-y`/`content-height` on Flickable; Flickables do not follow
  focus (use `ScrollPage`); directions become Tab/Backtab key events.

## Before a pull request

```
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Both run in CI on Windows and Ubuntu 22.04, together with a license check of the dependencies
(`cargo deny check licenses`). On Linux, install `libudev-dev libxkbcommon-dev libfontconfig1-dev
libwayland-dev libasound2-dev` first. `cargo fmt` is not enforced (the tree is not rustfmt-formatted); do not
reformat files you are not changing.

In the pull request, say what you tested and how, including what you could **not** test (a
physical controller, a Steam Deck, a screen reader...). Update `docs/STATUS.md` when you change
what is verified, `CHANGELOG.md` under `[Unreleased]`, and `docs/MANIFEST.md` for manifest
changes.

New dependencies must have a license compatible with GPL-3.0-or-later (`deny.toml` lists the
allowed ones) and should be pure Rust where possible.

## Translations

Reviews by native speakers are especially welcome: the shipped German, French, Spanish and
Italian texts are machine-drafted. See [docs/TRANSLATING.md](docs/TRANSLATING.md).

## Adding a game

Manifests for new games are welcome in `adapters/`. See
[docs/ADDING_A_GAME.md](docs/ADDING_A_GAME.md).

## License

By contributing you agree that your contribution is licensed under GPL-3.0-or-later, the license
of this project.
