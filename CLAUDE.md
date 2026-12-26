# Recomp Hub — notes for Claude Code

Universal launcher for native PC recompilations (Rust + Slint). Read `docs/ARCHITECTURE.md`
(decisions D1-D6) and `docs/STATUS.md` before changing anything.

## Rules

- Game-agnostic: no game names in code. Game specifics live in manifests (`adapters/`).
- A manifest is untrusted data. New manifest fields need validation in `hub-manifest` and tests
  in `crates/hub-manifest/src/tests.rs`. Never add a field that runs a command.
- Never show success that was not checked on disk (`hub_core::status`).
- Never modify player files silently; never include or download game data.
- Do not change other projects (game repositories) to fit the launcher. Integrate through what they
  already offer, and document any gap in `docs/STATUS.md`.
- Hide unimplemented features; never ship decorative buttons.
- Keep text files LF (`.gitattributes`). Edit files with the editor tools. Python rewrites on
  Windows once produced `\r\r\n`.

## Commands

```
cargo test --workspace              # all tests, including end-to-end with tools/test-game
cargo run --release -q -p package -- build   # release build; never share a plain cargo build (it has this PC's paths)
```

Linux check from Windows, run in the repository folder (WSL starts there): `wsl -d Ubuntu -- bash -lc 'CARGO_TARGET_DIR=$HOME/rh-target cargo test --workspace'`

## Slint notes (1.19)

- Slint is held at 1.19.x: `fonts.rs` uses the `unstable-fontique-012` feature.
- Use `content-y`/`content-height` on Flickable (`viewport-*` is deprecated).
- Flickables do not follow focus: `ScrollPage` (components.slint) uses `Theme.focus-*`, which
  HubButton sets when it gains focus.
- Interface size is limited by window size (`Theme.fit`), so layouts designed for 1180x780 at
  100% always fit.
- Directions are turned into Tab/Backtab key events (`Nav.move`, gamepad thread), so all
  navigation follows Slint's focus chain.
