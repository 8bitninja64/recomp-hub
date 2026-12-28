# Theme system

A game's pages in Recomp Hub can look like the game, with the game's own pictures, while Recomp
Hub ships no game art. Code: `crates/hub-core/src/theme.rs` (layers, picture checks),
`apps/recomp-hub/src/main.rs` (`apply_theme`, `apply_pictures`, `theme_action`), the Settings
rows in `apps/recomp-hub/ui/app.slint`. The idea comes from FaceShip
(`docs/FACESHIP_RESEARCH.md`), whose launcher decodes the game's own formats. Recomp Hub cannot
do that and stay game-agnostic, so the game's own program makes the pictures and Recomp Hub only
reads them.

## Layers

Colors:

1. **Built-in theme**, when the player chose one in Settings > Theme. These are original color
   sets: Recomp Hub, Night, Ember, Forest, Violet, Paper (light).
2. Otherwise **the game's `[theme]`** (`primary`, `accent`, `background`).
3. Otherwise **Recomp Hub's defaults**.
4. **The player's accent color** (Settings > Accent color), on top of whichever of these is used.

The colors are then corrected for contrast by `ui_logic::palette`: text, accent and status
colors stay at least 4.5:1 against every panel. A test checks every built-in theme with every
offered accent. High contrast replaces all of this with its own palette.

Pictures (background, logo, cover, window icon). The first usable one wins:

1. **The player's own background picture** (background only; `.png` or `.jpg`; Settings >
   Background picture). Recomp Hub keeps only its path and never copies or changes the file.
2. **Made from the player's game files**: `[artwork.prepared]` paths under `{data}` or
   `{game_dir}`. The game's own program writes them, for example during its preparation step,
   from the player's disc. They are never part of a release. A picture that does not exist yet
   is simply skipped.
3. **Shipped with the game's release**: `[artwork]`, relative to the game folder.

"Game pictures: Off" skips layers 2 and 3 for the background, logo and cover. The window icon
always comes from the game when it has one, because it identifies the window.

## The game's font and menu style

- **Font:** `[artwork.prepared] font` (made by the game from the player's files), else `[artwork]
  font` (shipped, only if its license allows that). A `.ttf` or `.otf` file of at most 16 MB; it
  must start like a font and is then read by Slint's own font reader. It is registered under a
  name of Recomp Hub's own, so it never replaces a system font. Characters it lacks come from the
  system's fonts. A refused font gives the normal one, with the reason in the log. Console games
  often have bitmap fonts: the game's program must turn them into a real font file first.
- **Menu style:** `[theme] capitals` (docs/MANIFEST.md). `corners` and `selection` are accepted but
  not used: buttons and panels are always rounded, and the entry in focus is outlined.
- The menu style applies with Theme on "Game colors", the font with "Game pictures" on. High
  contrast always uses the system's font.
- Registering fonts uses Slint's `unstable-fontique-012` feature. Its API may change in any Slint
  release, so `Cargo.toml` holds Slint at 1.19.x; only `apps/recomp-hub/src/fonts.rs` uses it.

## Picture checks (untrusted files)

Before a file reaches the image decoder (`theme::check_picture`):

- it is a regular file of at most 16 MB (SVG: 2 MB);
- PNG and JPEG: the header must parse and the size must be at most 8192 pixels on each side, so
  a small file cannot decode into a huge image;
- other extensions are refused. WebP from a manifest is checked by size only, as before.

A refused or undecodable picture falls back to the next layer. The reason goes into Recomp Hub's
log, and the Game pictures row says how many choices or pictures could not be used. A picture the
player chooses and that is refused gets a translated message saying why.

## Player choices

Stored per game in `GameState.theme` (`games/<id>.json` in Recomp Hub's data folder):

```json
"theme": { "preset": "night", "accent": "#4FC3C9", "game_art": true, "background": "D:/Pictures/bg.jpg" }
```

Every field is read leniently: a damaged value becomes its default and does not reset the rest of
the file. An unknown preset or a malformed accent falls back to the game's colors and is
reported.

## Settings rows (with a game open)

| Row | Action |
|---|---|
| Theme | cycles Game colors → each built-in theme → Game colors |
| Accent color | cycles Theme's own → Gold, Coral, Rose, Lilac, Sky, Teal, Mint → Theme's own |
| Game pictures | On/Off. The hint says where the background and logo come from now |
| Background picture | opens the in-app file browser (`.png`, `.jpg`) |
| Remove background picture | shown only when one is set |
| Reset theme | shown only when anything differs from the defaults |

Changes apply at once, so the whole window is the preview. There is no separate preview screen.

## For a game project

To dress Recomp Hub in your game's pictures without shipping them:

1. In your preparation step (or at first start), have your program write PNG or JPEG files made
   from the player's own files, for example to `{data}/launcher/background.png` and
   `{data}/launcher/logo.png`.
2. Name them in your manifest:

   ```toml
   [artwork.prepared]
   background = "{data}/launcher/background.png"
   logo = "{data}/launcher/logo.png"
   ```

3. Optionally ship original art of your own (not the game's) in `[artwork]` as the fallback.

## Moving backgrounds

A game can also make a moving background: a folder of frames, shown one after another.

```toml
[artwork.prepared]
background = "{data}/launcher/background.png"   # still shown until the frames are read
background_frames = "{data}/launcher/frames"    # a folder of its own
background_fps = 8                              # 1 to 30, default 8
```

- **Frames:** the `.png`, `.jpg` and `.jpeg` files directly in the folder, in file name order
  (name them `000.png`, `001.png`, ...). Other files are ignored. 2 to 60 frames, all the same
  size, each passing the picture checks above, and at most 24 million pixels together (for
  example 11 frames of 1920x1080, or 26 of 1280x720). If one frame fails, the whole animation
  is not used, the still background stays, and the log says why.
- **When it shows:** with Game pictures on and no background picture of the player's. It takes
  the place of the still game background.
- **Reduced motion** shows the first frame only. **High contrast** shows no background, as for
  still pictures. The frames stop while the game runs and go on after it.
- The frames are read and decoded off the window's thread, and read again when a file in the
  folder changes (after preparation, say). Videos are not read.

## Not done yet (see ROADMAP.md)

- Music in the launcher. Interface sounds made by the game are done: `[sounds.prepared]` in
  docs/MANIFEST.md "Sounds".
- Videos as backgrounds (frames are done, above).
