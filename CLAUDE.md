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

## Rules for our own game ports

Every 8bitninja64 port that ships Recomp Hub follows these. The work is done in the game's own
project, when the user asks for it there; how to do it is in `docs/ADDING_A_GAME.md` ("The game's
art" and "The in-game menu (F1)").

- **Game art:** the launcher shows the game's logo, background and menu font. The game's program
  makes them from the player's own copy (`[artwork.prepared]`); they are never shipped or committed.
- **F1 menu matches the launcher:** same colors, rounded shapes, font, logo and focus outline, the
  same names and order of pages, and the same settings keys.
- **Same two buttons in the F1 menu:** "Join 8bitninja64 on Discord" and "Buy me a coffee", side by
  side, with the launcher's addresses, pictures and texts. Both show the address and a QR code
  before anything opens.
- When the launcher's look, buttons or addresses change, tell the user which ports need the same
  change; do not edit them unasked.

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
