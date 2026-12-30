# Adding a game to Recomp Hub

For maintainers of a native PC port or static recompilation. Recomp Hub needs no code from your
game: one file, `recomp-hub.toml`, next to your program describes it. This guide walks through
that file with the test game. The complete reference with every field and rule is
[MANIFEST.md](MANIFEST.md).

## What Recomp Hub expects from a game

Nothing beyond what a well-behaved port already does:

- **It runs without Recomp Hub.** Recomp Hub starts your program with arguments you declare; the
  player can always start the game directly too. Do not make the game depend on the launcher.
- **A program in the game folder.** `.exe` on Windows; a native program or `.AppImage` on Linux
  (`.exe` under Proton is refused: Recomp Hub launches native programs only).
- **Optional: a one-time preparation step** (extracting or compiling from the player's copy) that
  prints `progress <0..1> <text>` lines and creates result files. See "Preparation" below.
- **Optional: a plain INI settings file** (`.ini` or `.cfg`) if you want presets, Recomp Options,
  online setup, Safe Mode settings or mod switches. Recomp Hub edits values in place and keeps
  comments, unknown keys and line endings.
- **Optional: a mod folder** the game reads at start, and GitHub Releases for updates.

If your game already has a launcher contract (arguments, files, environment), describe it in the
manifest instead of changing the game. Recomp Hub's own repository does not change games to fit
it either.

## Rules that never change

- **The manifest is untrusted data.** It may come from a download. No field can run a command,
  name a program outside the game folder, a script, a shell or a path outside its folder.
  Unknown keys are errors. Links must be `https://`.
- **Recomp Hub hides what a manifest does not describe** (no Mods button without `[mods]`).
- **Nothing is shown as done unless checked on disk** (preparation result files, settings read
  back after writing, updates verified).
- **No game data in the manifest or alongside Recomp Hub.** The player supplies their own copy;
  `[[inputs.known]]` holds only sizes and checksums.

## Try it with the test game

`tools/test-game` is a small program that behaves like a port (it is not a game): it has a
preparation step, reads `TestGame.ini`, loads mods and logs what it saw. Its manifest
[examples/test-game/recomp-hub.toml](../examples/test-game/recomp-hub.toml) uses most sections.

Windows (from the repository root):

```
cargo build --workspace
mkdir local\test-game
copy target\debug\test-game.exe local\test-game\TestGame.exe
copy examples\test-game\recomp-hub.toml local\test-game\
echo GOOD > local\disc.iso
target\debug\recomp-hub.exe --game local\test-game
```

Linux:

```
cargo build --workspace
mkdir -p local/test-game
cp target/debug/test-game local/test-game/TestGame
cp examples/test-game/recomp-hub.toml local/test-game/
echo GOOD > local/disc.iso
target/debug/recomp-hub --game local/test-game
```

Then: setup asks for the disc (choose `local/disc.iso`; a file containing `BAD` is refused by
the fixture's preparation and sends setup back to that step), runs the preparation with
progress, and offers the graphics presets. Play runs the fixture for 5 seconds. Settings shows
Recomp Options, Multiplayer and Mods; Game Info shows the folders, a link and the support link.

To try your own manifest, copy your program and manifest into a folder the same way and start
`recomp-hub --game <folder>`. A manifest with an error opens a screen that lists every problem
(field name and rule); fix them one by one.

## Walkthrough

The sections below follow the order of the file. Each says what the player sees.

### `schema` and `[game]` (required)

```toml
schema = 1

[game]
id = "test-game"            # 1-64 of a-z 0-9 - _ ; never change it after release
name = "Test Game"
platform = "Test Console"   # shown on Home
version = "0.1.0"
description = "..."
```

`id` keys the player's setup state, logs and the single-instance lock in Recomp Hub's own
folder. Changing it later makes Recomp Hub treat the game as new (setup runs again).

### `[launch]` (required)

```toml
[launch]
args = ["{input:game}", "--seconds", "5"]

[launch.windows]
program = ["TestGame.exe"]

[launch.linux]
program = ["TestGame"]
```

- `program` lists candidate file names in the game folder; the first that exists wins. List the
  `.AppImage` first if you ship one (`["MyGame.AppImage", "MyGame"]`).
- `args` are passed as separate arguments, never through a shell. Placeholders: `{game_dir}`,
  `{data}`, `{input:<id>}` and the system folders listed in MANIFEST.md.
- `env` adds environment variables; variables that change how programs are found or loaded
  (`PATH`, `LD_PRELOAD`, ...) are refused.
- `supports_direct_launch` (default true) offers "Skip the launcher" on the main page and in Settings.
  Recomp Hub then starts the game without its window and waits for it, so Steam sees one
  session. Set it to false if your game needs the launcher open.
- Give the player a way back: when the environment variable `RECOMP_HUB_RETURN` is set, show
  "Open Launcher" in the game's menu. When it is chosen, write a file at that path (any content) and
  quit normally; Recomp Hub, which waits for the game, then opens its window. A game started without
  Recomp Hub can start `recomp-hub --show-hub` from its own folder, if it is there, and quit. A game
  that starts itself again must remove the variable first: Recomp Hub waits only for the program it
  started.
- If your game starts Recomp Hub first, start the game itself when Recomp Hub is missing or ends with
  an error soon after the start. Exit codes: 0 = closed normally (also when it only told the player
  that the game is already open); 1 = its window could not be opened, with the reason on stderr and in
  `recomp-hub.log`; 2 = already open, only with `RECOMP_HUB_NO_DIALOG=1`. With "Skip the launcher" it
  returns the code of the game. Version 0.4.0 and older can also return 0 without a window on Linux without
  OpenGL.
- A game that ends with an error within 4 seconds is reported as "could not start", with its
  output in `last-run.log`.

### `[paths]`

```toml
[paths]
config = "{game_dir}/TestGame.ini"   # the settings file your in-game menu writes
saves = "{data}/saves"
logs = "{data}/logs"
mods = "{data}/mods"
```

`{data}` is the game's data folder: `data.windows` / `data.linux`, or `{game_dir}/user` when not
given; `portable_marker` + `portable_data` switch it for portable installs. Paths start with one
placeholder and cannot leave it (`..` and absolute paths are refused). Game Info lists these
folders. If your Linux AppImage keeps its settings or mods elsewhere, add `config_appimage` /
`mods_appimage`; they are used when the program that runs is the `.AppImage`.

### `[[inputs]]`: the player's own copy

```toml
[[inputs]]
id = "game"
label = "Your test disc image"
help = "..."
kinds = ["file"]            # and/or "folder"
extensions = ["iso"]

[[inputs.known]]            # optional, one per known good dump
name = "USA"
size = 7835492352
sha256 = "..."
```

Setup's "Game files" step opens the file browser filtered by `extensions` (or folders that
contain `folder_requires`). Known dumps are checked by size, CRC-32 and/or SHA-256; with
`require_known = true` other files are refused. The path is passed to the game with
`{input:game}`; Recomp Hub never copies the file. If the player moves or changes it, Home says
"Setup Required".

### `[install]`: choosing where the game goes

```toml
[install]
folder = "My Game"
```

Setup then asks for a place and copies the release folder there, checking every file. Add it when
players get your game as an archive. The game must work from any folder, and its files must not
name the old one. See MANIFEST.md "Install".

### `[prepare]`: one-time preparation

```toml
[prepare]
args = ["--prepare", "--disc={input:game}"]
label = "The test game builds itself from the disc (a few seconds)."
done = ["{data}/prepared.ready"]
```

Your program (or `prepare.windows/linux.program`) runs with these arguments. With
`progress = "lines"` (the default) it prints one message per line:

```
progress 0.42 Compiling functions
wrong-input game This is not the right disc.
```

`wrong-input <input id> <message>` sends setup back to that input. Other lines are shown as
detail and kept in `prepare.log`. The step succeeds only when the program exits with 0 **and**
every `done` file exists; Home checks the `done` files at every start. Cancel ends the program
and its child processes.

### `[artwork]` and `[theme]`

```toml
[artwork]
background = "assets/background.png"   # relative to the game folder; png/jpg/webp/svg
logo = "assets/logo.png"
icon = "assets/icon.png"               # the window icon; else Recomp Hub's own

[theme]
primary = "#3B2A55"
accent = "#C9A2FF"
capitals = true                        # menu entries in capitals, like your game's own
```

To look like the game, have your program write its logo, a background and (as a `.ttf`) its menu
font from the player's files, and name them in `[artwork.prepared]`
([THEME_SYSTEM.md](THEME_SYSTEM.md)). Never ship the game's art or font.

Missing images are skipped. Theme colors are corrected at run time when they would make text
unreadable (every text color reaches 4.5:1 contrast; see [DESIGN_SYSTEM.md](DESIGN_SYSTEM.md));
the manifest is not refused for its colors. High contrast mode ignores the theme and the
background art.

#### The game's art

A finished port shows its own logo, background and menu font in the launcher, not the plain
colors:

1. Have your program make them from the player's files, during preparation or in a step of its
   own, for example `{data}/launcher/logo.png`, `background.png` and `menu.ttf`.
2. Name them in `[artwork.prepared]`, and set `primary` and `accent` to the colors of the game's
   own menus.
3. If a file cannot be made, leave it out: the launcher then shows the game's name and colors.
   Pictures of your own (not the game's) can go in `[artwork]` as the fallback.

### `[features]`

Each `true` needs its data section (`graphics_presets` needs `[graphics]`, `mods` needs `[mods]`
and `paths.mods`, `updates` needs `[updates]`, `multiplayer` needs `[online]`, ...). A feature
the manifest does not back is a validation error, so no button ever leads nowhere. The other way
round, a `[mods]` section without `features.mods = true` is validated but not offered (useful
while mod support is being tried out).

### `[graphics]`: presets

```toml
[graphics]
format = "ini"

[[graphics.presets]]
id = "performance"
label = "Performance"
description = "Lower resolution, higher frame rate."
set = { "display/resolution_scale" = "1", "display/frame_rate_limit" = "60" }
```

`set` keys are `section/key` in `paths.config`. A preset shows as selected only while the file
holds all its values. The first write makes a one-time backup `<file>.recomp-hub-backup`.

### `[options]`: the game's settings

Each category is an entry of the launcher's menu (Display, Graphics, Sound, Cheats, ...). Give the
graphics page the id `graphics`: its first row then opens the presets. Cheats are an ordinary
category, so your game must read them from its settings file. Rows are written into `paths.config`: choice rows (each choice
sets one or more keys) and text rows (`kind = "text"`, `max_length`, `allowed = "letters digits
space _ - ."`). `restart = true` marks a row "Applies at the next start"; `default` and
`reset = true` offer "Reset to defaults". Use exactly the keys and values your game's menu
writes, so Recomp Hub and the game never disagree. Rows that share a key with a preset share one
matcher. See MANIFEST.md "Phase 4 sections" for every rule.

### `[online]`: Multiplayer setup

An on/off key, optional network choices with explanations and read-only checks (`firewall`,
`steam`), an address choice with VPN rules, an online name, ports (shown as firewall guidance,
never opened) and extra switches. No field names a server or a program; Recomp Hub sends no
network traffic for this page.

### `[mods]`: the game's own mod system

Describe where your game looks for mods (`[[mods.kinds]]`, folders below `paths.mods`), what one
mod is (`folder`, `zip`, `file` with extensions), how it is switched (`toggle = "ini"` with your
mod ini, `"move"`, or `"none"`), an optional `switch` key for the whole kind, whether order and
conflicts matter, and `log_prefix` for "What the game loaded last time". Recomp Hub does not
invent a mod format: everything it writes is in your game's own files. See MANIFEST.md
"`[mods]`".

### `[updates]`: game updates from GitHub Releases

```toml
[updates]
provider = "github"
repository = "owner/name"
channels = ["stable", "experimental"]
preserve = ["MyGame.ini", "mods"]
version_args = ["--version"]
signing_key = "RW..."                  # optional minisign public key

[updates.assets]
windows = ["MyGame-windows-x64.zip"]
linux = ["MyGame-linux-x64.tar.xz", "MyGame.AppImage"]
```

- Name the release files exactly; an archive holds the game folder with the launch program at
  its root (a program in a sub-folder is not found).
- GitHub publishes a SHA-256 digest for each release file; files without one are not installed.
  With `signing_key`, every asset also needs a `.minisig` signature.
- `preserve` lists player files an update never replaces. Recomp Hub always preserves
  its portable files, the settings file, the mod folder, data, saves, logs and caches inside the
  game folder.
- `version_args` lets Recomp Hub ask the installed program for its version; after an install it
  must equal the release tag, or the install is undone.

**The launcher and the manifest are updated with the game** (since 0.3.0): put the launcher
program, under the same file name as before, and `recomp-hub.toml` into the release archive.

- To give players a newer Recomp Hub, ship it in your next release. An update installs whatever
  launcher the archive holds, so do not ship an older one than before.
- The new launcher is started once with `--version` before it is installed. If it does not start,
  the old launcher stays and the rest of the update is installed.
- The new manifest must have the same `game.id`. When the launcher is not replaced in the same
  update, the manifest must also be valid for the launcher the player has.
- Players restart the launcher after the update (Recomp Hub offers a button). **Return to the
  previous version** brings back the old launcher and manifest too.
- What was not installed, and why, is noted in `.recomp-hub/update.log` in the game folder.
- To keep one of the files as it is, list it in `preserve`.
- **Players with Recomp Hub 0.2.0 or older** keep their launcher and manifest when they update
  through it. They need to install one release by hand; after that updates bring both.

### `[safe_mode]`, `[shaders]`, `[diagnostics]`

- `[safe_mode]`: extra `args`, `env` and/or `config` values for one run "with mods or extras
  off". Settings changed for the run are put back when it ends.
- `[shaders]`: the shader cache folder (shown with its size and cleared on request, or when the
  graphics driver changed with `driver_sensitive = true`) and an optional shader preparation step
  with the same progress protocol. With `features.shader_preparation = true`, setup offers it and
  the menu has **Compile Shaders**. Your program must write its cache and exit without playing.
- `[diagnostics]`: `issues_url` (the "Report a problem" button), crash and log locations offered
  in the report, and `redact` patterns for secrets your game logs (friend codes...). Add a
  pattern only for something your game really writes; at most 16, each at most 200 characters,
  Rust `regex` syntax. Patterns run after the built-in redaction, on text where user names,
  addresses and the home folder are already replaced (`<user>`, `<ip>`, `~`), so write each
  pattern for the secret's own shape, not for the words around it. At most 16 `logs` entries;
  the ZIP holds at most 32 MiB of log text.

### `[[links]]` and `[support]`

```toml
[[links]]
label = "Project page"
url = "https://github.com/owner/name"

[support]
url = "https://ko-fi.com/name"
label = "Support the developer"    # 1-60 characters (this is the default)
message = "Example donation link." # optional, at most 300 characters
```

Links appear in Game Info and open in the browser only when pressed. The **support link** rules
are fixed by Recomp Hub, not by the manifest:

- shown only in Game Info and Settings > About; never in setup, on Home, before Play or in a
  dialog; no timers, reminders or badges;
- under your label Recomp Hub adds: "Voluntary. The game and Recomp Hub work fully without it."
  Your message follows;
- pressing it first shows the full address; only "Open in your browser" opens it;
- players can hide it (Settings > Show support links);
- `https://` only. Do not promise anonymity or rewards in the message.

## The in-game menu (F1)

If your port has a menu of its own over the game (often on F1), make it look and work like the
launcher, so players meet one interface and not two:

- **Colors:** the launcher's palette for your game, which it builds from `[theme]` `primary` and
  `accent` (`palette` in `apps/recomp-hub/src/ui_logic.rs`): background, panels, text, accent and
  the status colors.
- **Shapes:** rounded buttons (corner radius 16 in a window 780 high) and panels (24), and a white
  outline on the entry in focus. `corners` and `selection` in `[theme]` no longer change the
  launcher, so do not follow them here either.
- **Art:** the same logo and menu font, read from the files made for the launcher. Without them,
  the game's name in the system font.
- **Pages:** the same names, order and wording as the launcher's menu, for the settings both have.
  Both write the same keys of the same settings file.
- **Input:** everything works with a controller, the keyboard and the mouse.

**Links.** A port may repeat the launcher's two buttons, side by side at the edge of the menu:

| Button | Address | Picture |
| --- | --- | --- |
| Join 8bitninja64 on Discord | `https://discord.gg/sQuA4pDQE3` | the speech bubble of `DiscordButton` in `apps/recomp-hub/ui/app.slint` |
| Buy me a coffee | `https://ko-fi.com/8bitninja64` | `assets/ko-fi/rainbow-mug.png` (read its README first) |

These two are for 8bitninja64's own ports; other ports use their own links and pictures. Pressing
one first shows the address and its QR code, with **Back** in focus; only "Open in your browser"
opens it. Say that support is voluntary. No reminders, and nothing during play.

## Bundling Recomp Hub with your port

1. Take `recomp-hub.exe` (Windows ZIP) or `recomp-hub` / the AppImage (Linux) from a Recomp Hub
   release, and check it against that release's `SHA256SUMS`.
2. Put it next to your program with your `recomp-hub.toml`:

   ```
   MyGame/
     MyGame.exe
     recomp-hub.exe
     recomp-hub.toml
     LICENSE-recomp-hub.txt           (Recomp Hub's LICENSE)
     THIRD_PARTY_NOTICES-recomp-hub.txt
   ```

   Recomp Hub's About screen looks for `THIRD_PARTY_NOTICES.txt` next to the program; if your
   own package already uses that name, the About screen shows yours.
3. Recomp Hub is GPL-3.0-or-later. Shipping it unmodified with your game is fine whatever your
   game's license; include its license text and say where its source code is (the repository
   link is also in Settings > About). If you change Recomp Hub, your changed version is
   GPL-3.0-or-later too. (A summary, not legal advice.)
4. Players start `recomp-hub(.exe)`; your program stays startable on its own. For Steam, players
   add `recomp-hub` as a non-Steam game (see the README).
5. Recomp Hub keeps its own data in `recomp-hub-data/` beside it, unless the player already has
   data for the game in the per-user folder. To keep it beside the program always (USB drives),
   ship an empty `recomp-hub.portable` file next to Recomp Hub.
6. The launcher is your game's own: with a game open it goes by "<name> Launcher" (for example
   "My Game Launcher", translated), the window title shows only the game's name, and the header,
   footer, headings and texts use that name in place of "Recomp Hub". `launcher_name` in `[game]`
   picks another name. About still says the launcher is built on Recomp Hub (GPL-3.0-or-later),
   and the license and notices stay with it. You may also rename the program (`launcher.exe`,
   `launcher`); ship the notices as `THIRD_PARTY_NOTICES.txt` next to it so About can show them.

If you want your manifest in this repository's `adapters/`, add a test in
`crates/hub-manifest/src/tests.rs` that parses it (like the generic adapter), and
keep game-specific knowledge in the manifest: Recomp Hub's code has no game names.

## Checklist

- [ ] The game starts and works without Recomp Hub.
- [ ] `recomp-hub --game <folder>` opens without manifest errors on Windows and Linux.
- [ ] With `[install]`: the installed copy works, and the original folder opens it.
- [ ] Setup accepts a good copy and refuses a wrong one; preparation creates every `done` file.
- [ ] Every preset, option and online value is exactly what your in-game menu writes; the game
      reads it after a restart.
- [ ] Mods added through Recomp Hub load in the game; switching them off works in the game.
- [ ] Updates: release file names match `[updates.assets]`; a test release installs and "Return to
      the previous version" works.
- [ ] Diagnostics: the report hides your game's secrets (add `redact` patterns if needed).
- [ ] The launcher shows the game's logo, background and font, made from the player's copy; none of
      them is in the release or the repository.
- [ ] The in-game menu (F1) matches the launcher: colors, rounded shapes, font, page names.
- [ ] The in-game menu's links show their address and QR code first, and open the right pages.
- [ ] Support link (if any) is https and the message is honest.
