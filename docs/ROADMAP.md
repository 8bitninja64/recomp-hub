# Roadmap

What comes next, in order, and why. What is done is in docs/STATUS.md. The reasons behind the
FaceShip-inspired items are in docs/INTEGRATION_PLAN.md.

## Now: check what exists

1. Use the theme rows and an imported game in a real window, with a controller, at 1180x780 and
   on a Steam Deck. Hand-test the Phase 2–5 screens (docs/STATUS.md "Next steps").
   2026-12-19: Mods, Recomp Options and Multiplayer checked on Windows at 1180x780 with the
   keyboard and mouse; three faults found and fixed (docs/STATUS.md "Real-window check").
   A second pass covered first-time setup, Play, Game Info, Language, About, licences and
   "Already open"; five more faults fixed (docs/STATUS.md "Second real-window pass").
   A third pass covered Diagnostics, the report, Safe Mode, a failed update check and the link
   step; four more faults fixed (docs/STATUS.md "Third real-window pass").
   2026-12-20: the window was run on Linux for the first time (WSLg, X11) and used with a virtual
   controller only, from first-time setup to Play, options, the on-screen keyboard and the mod
   browser; five faults fixed (docs/STATUS.md "Linux window and controller pass").
   2026-12-20: first real game set up, played and closed through Recomp Hub on Windows
   with a physical controller (docs/STATUS.md "First real game").
   Still to do: Wayland, a Steam Deck, more real games, and options, mods and updates with them.
2. Ask one game project to write `[artwork.prepared]` pictures during its preparation step. This
   is the first real test of game-made themes. Recomp Hub does not change other projects itself.

## Next: settings contracts

3. ~~Flat INI files~~ done: `paths.config_style = "flat"` (docs/MANIFEST.md). Still to check
   with a real game: change a setting of an imported flat-file game and start it.
4. ~~Sliders~~ done: `kind = "slider"`, whole numbers only (docs/MANIFEST.md). Fractional
   sliders would need a pinned decimal format per game; none of the local projects has one.
5. ~~Conditional rows~~ done: `when = { row, choices }` (docs/MANIFEST.md). A row that does not
   apply is greyed out and keeps its value, as in the source format. Still to check with a real
   game: the greyed rows in a window, with a controller.

## Then: preparation pipeline (INTEGRATION_PLAN.md item 4)

6. ~~`[[prepare.steps]]`~~ done (docs/MANIFEST.md "Steps"): steps run by the game's own program,
   each with `done` outputs and optional `stamp` inputs; stamps in Recomp Hub's game state. Still
   to check with a real game: no local project prepares in several steps yet.
7. ~~Free space and process trees~~ done: `[prepare] space_mb`, and Cancel ends the whole process
   tree (Windows Job Object, Unix process group), also what the program left behind. The space
   asked for is the manifest's number; Recomp Hub does not subtract what earlier runs made.
8. ~~Preparation after an update~~ done: after a verified update the player is sent to prepare
   again, only steps whose stamps changed run, and another update is refused until that
   succeeds, so the backup keeps the last prepared version. Preparation is not started by itself
   after the update: the player starts it.

## Later: optional components (INTEGRATION_PLAN.md item 6)

9. ~~`[[components]]`~~ done: pinned GitHub release downloads (size, SHA-256, licence file) into
   a folder of the game, shown only when the manifest names them; install, update, remove,
   check and repair. Recomp Hub never runs a component. `gpu` adds a note from the system
   report. Only GitHub release addresses are accepted (the update hosts); other hosts would need
   a new network rule.

## Later: theme extras

10. ~~Game sounds~~ done: `[sounds.prepared]` navigate, confirm, back and start, WAV files the
    game makes (docs/MANIFEST.md "Sounds"), played with cpal; Settings > Interface sounds sets
    the volume or turns them off. The Linux build needs `libasound2-dev`. OGG is not read: no
    local tool could make a test file, and WAV is enough for short sounds. Still to check: a
    real game making its sounds, and hearing them in a window, with a controller.
11. ~~Game fonts~~ done (2026-12-20): `font` in `[artwork]` and `[artwork.prepared]`, plus the menu
    style in `[theme]` (docs/THEME_SYSTEM.md). It uses Slint's `unstable-fontique-012` feature, so
    Slint is held at 1.19.x: check `fonts.rs` at every Slint update. Still to check: a real game
    making its font.
12. ~~Animated backgrounds~~ done: `background_frames` (a folder of 2 to 60 PNG/JPEG frames,
    24 million pixels together) and `background_fps` (docs/THEME_SYSTEM.md "Moving
    backgrounds"). Reduced motion shows the first frame; the frames stop while the game runs.
    Videos are not read (a video decoder would be a large new dependency). Still to check: a
    real game making frames, and watching them in a window.

## Installer and launcher (docs/ARCHITECTURE.md D11)

13. ~~Install location, compile shaders, the launcher as the game's menu~~ done and run in a window
    on Windows with the test game (docs/STATUS.md). For a real game the game's own program has to
    offer: launcher pictures and a font made from the player's files, cheats read from its
    settings file, and a step that compiles shaders ahead of play.
14. Desktop and Start menu shortcuts to the installed copy, if wanted: not done.

## Not planned

- Decoding console formats inside Recomp Hub (FaceShip's approach): game-specific, so it belongs
  in each game's own program.
- Installing compilers or system packages for a game: Recomp Hub may show what is missing, with
  sizes and links, but never installs it.
- Updates through git with a local rebuild and no signatures.
