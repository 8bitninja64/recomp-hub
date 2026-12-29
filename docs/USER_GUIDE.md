# Recomp Hub user guide

Recomp Hub is the launcher of a native PC port. It sets the game up from your own copy, starts
it, and looks after its settings, mods, updates and problems. Everything works with a controller,
a keyboard or a mouse.

What you see depends on the game: Recomp Hub shows only what the game's manifest
(`recomp-hub.toml`) describes. A game without mods has no Mods button, for example.

Installing Recomp Hub: see the [README](../README.md#install-players).

## Controls

| Action | Controller | Keyboard | Mouse |
| --- | --- | --- | --- |
| Move between buttons | D-pad or left stick (held: repeats) | Arrow keys, Tab / Shift+Tab | Point |
| Select | A (Xbox), Cross (PlayStation), A (Nintendo, the right button) | Enter or Space | Click |
| Back | B (Xbox), Circle (PlayStation), B (Nintendo, the lower button) | Esc or Backspace | The Back button |
| Scroll a long text | Directions (at its end the focus moves on) | Arrows, Page Up/Down, Home, End | Wheel |
| Interface size | | Ctrl and + / - ; Ctrl and 0 = Automatic | |

The bar at the bottom shows the buttons of the controller you are using (Xbox, PlayStation or
Nintendo style, drawn as shapes) or the keyboard keys when no controller is connected.

Moving follows one order on every screen: down and right go to the next button, up and left to
the previous one. When you come back from a screen, the button that opened it has the focus
again.

## Home

The game's name or logo, its artwork, a status and **Play**:

- **Ready to Play**: everything was checked on disk just now (the program exists, your game files
  are where they were and unchanged, the preparation result exists).
- **Setup Required**: the button says **Set Up** and opens setup at the step that is missing (for
  example "Your game files changed since setup").
- **Installation Problem**: the game's program is missing or not usable. **Details** opens Game
  Info with the reason.
- **Playing** while the game runs, **Updating** while an update is installed.

Below Play is the game's menu: its settings pages (for example **Display**, **Graphics**,
**Sound**, **Cheats**, as the game names them), **Multiplayer**, **Mods**, **Compile Shaders** and
**Updates**. Only what the game offers is there. Back returns to the same entry. Under the menu
are **Setup & Repair**, **Game Info** and **Settings** (Recomp Hub's own). **Exit**, at the top
right, closes the launcher. When an update was
found, a button "Update available" opens Updates.

The game's logo is at the top left and its artwork fills the window. A game can also bring its
own font and menu style. They come from the game's release or from your own game files; Recomp Hub
downloads none of it.

If the game closes with an error within 4 seconds of starting, Recomp Hub says it could not
start and names the log file with the game's output.

## Setup

Until the game is set up, Recomp Hub shows only setup; the launcher opens after it. You can quit
and continue later where you stopped. The steps (only those the game needs):

1. **Welcome**: lists the folders that setup and the game use.
2. **Install**: choose where the game goes. Recomp Hub copies it there and checks every file. The
   folder you opened stays as it is, and opening it later opens the installed copy. **Keep It
   Where It Is** copies nothing. Recomp Hub makes no desktop shortcut.
3. **Game files**: choose your own copy of the game (a file or folder, as the game says) with
   the built-in file browser. Recomp Hub checks it (size, CRC-32 or SHA-256 against known good
   copies, required files in a folder) and says whether it was recognized. It never copies or
   uploads your files; the game reads them where they are.
4. **Prepare**: the game's own one-time step (for example compiling its code), with progress and
   Cancel. It counts as done only when the game's step succeeded and its result files exist. If
   the step says the chosen file is wrong, setup goes back to the file step.
5. **Shaders**: compile them now for less stutter while playing, or skip. The launcher's menu has
   the same step as **Compile Shaders**, for example after a graphics driver update.
6. **Ready**: Start Launcher.

**File browser**: lists places (home folder, drives, `/run/media` for SD cards and USB drives on
Linux), folders and the files the game accepts. **Use this folder** appears only on a folder that
qualifies. Up and down move, Page Up/Down jump, Select opens, Back closes. It never writes
anything.

## Graphics

The first row of the game's Graphics page opens its presets (or the menu's Graphics entry itself,
when the game has no such page). A preset is marked as selected only when the game's settings file holds all
its values right now; otherwise the screen says your settings match no preset. **Apply** writes
the values into the game's own settings file, keeping its comments and other settings, after
making a one-time backup (`<settings file>.recomp-hub-backup`). It is refused while the game
runs.

## Game Info

The game's description, its **folders** (game folder, game data, saves, mods, game logs, Recomp
Hub logs, as far as the game names them; Select opens one in your file manager; a folder the
game has not created yet says so), the game's
**links** (they open in your web browser) and, if the game has one, its **support link**
(below).

## Settings

| Row | What it does |
| --- | --- |
| Skip the launcher | When the game is ready, opening Recomp Hub starts the game without showing the window, waits for it and exits with it (Steam sees one session). To come back, choose Open Launcher in the game, if it has that, or start Recomp Hub with `--show-hub`. Shown only when the game supports it |
| While playing | Minimize Recomp Hub, Keep it open, or Close Recomp Hub while the game runs |
| Language | System (the system's language when Recomp Hub has it, else English), English, Deutsch, Français, Español, Italiano. Changes at once |
| Reduced motion | Turns off every animation |
| High contrast | Black background, white text, yellow accent and focus; the game's background artwork is hidden |
| Interface size | Automatic (follows the window: 1280x800 is 100%, a 1080p TV about 135%), or 100-200%, 75%, 90%. It never grows beyond what fits the window ("fitted to window") |
| Show support links | Shows or hides the Discord and coffee buttons on the main screen, and the game's own support link if it has one |
| Diagnostics | Checks, reports and repairs, when the game offers them |
| About Recomp Hub | Version, build, platform, license, third-party licenses, source code link |

On the first start on Windows, Recomp Hub takes the system's "Show animations" (off = reduced
motion on) and high-contrast settings; after that your own choices count. On Linux these system
settings are not read.

## Game settings

The game's own settings, the same ones its in-game menu changes. Each page is an entry of the
launcher's menu. Each row shows the value the settings file holds now:

- Select a row to choose from its values, or to type a text value.
- **Custom**: the file holds a value that is none of the choices (for example edited by hand).
- **Not set**: the file has no value; the game uses its default.
- **Cannot be read safely**: the file holds the key in a way that could be misread (duplicates,
  an inline comment). Recomp Hub shows it and never writes it; fix the file or use the game's
  menu.
- "Applies at the next start" marks settings the game reads only when it starts.
- **Reset to defaults** (when the game offers it) lists the changes first and asks to confirm.

Every change is written into the game's settings file and read back; only then is it shown as
done. Changes are refused while the game runs (it rewrites its settings when it exits), and
settings held by a Safe Mode run stay as they are until that run ends.

**Text values** (names, titles): only the characters the game allows can be typed, up to its
length limit; the screen shows what will be saved. With a controller, Select on the field opens
an **on-screen keyboard** with only the allowed keys, plus Shift (one letter), Space, Backspace,
Done (saves) and Cancel (leaves the value unchanged). When Recomp Hub runs inside Steam Big
Picture or Game Mode, Steam's own keyboard is used instead (Steam button + X on a Steam Deck).

**Controller buttons** (when the game lets the launcher change them): the game's controls stand on
both sides of a picture of your controller, and a line shows the button each one is on. Choose a
control and press the new button; Esc or waiting 10 seconds cancels. Without a controller you pick
the button from a list. Buttons that do several things are listed under the picture. **Reset
controller to defaults** shows its changes first.

## Multiplayer

The game's online setup (its own name may differ): online play on or off, how players connect
(each way with its explanation), this PC's address for LAN or VPN play (Automatic is right for
most players), your online name, and firewall guidance with the ports the game uses. Recomp Hub
only lists this PC's network addresses and checks whether Steam runs; it sends nothing and never
opens ports or changes the firewall. Changes follow the rules of the game settings.

## Mods

Recomp Hub uses the game's own mod system and only adds mods you already have; it downloads
nothing. Changes apply the next time the game starts. Per kind of mod:

- **Add mod**: choose a folder or `.zip` with the file browser. Recomp Hub checks it (no programs
  or scripts, no unsafe names, nothing outside the mod folder) and copies it; the original stays
  where it is.
- A mod with the same name as one you have can **Replace** it (its on/off state stays).
- Select a mod to switch it on or off, if the game supports that. A switch for the whole kind
  ("Use these mods") turns all of its mods off at once.
- When the game loads mods in a fixed order and two mods change the same files, the overlap is
  shown, so you know which one wins.
- **Open folder** opens the kind's folder in your file manager.
- **Remove** (after you confirm) moves a mod to **Removed mods** in Recomp Hub's own folder. From there **Put back**
  returns it, **Delete for good** deletes it after you confirm.
- **What the game loaded last time**: the game's own log lines about mods from its last start.

Nothing can be changed while the game runs or an update is installed. Links in the mod folder are
listed as skipped and never followed or changed.

## Updates

For games published on GitHub. **Check for updates** asks GitHub for new releases of the game
(not of Recomp Hub). If one is newer, its notes are shown with **Install** and **Skip this
version**. During an install you can cancel; your settings, saves and mods are kept.

- Every file must have the SHA-256 checksum GitHub publishes; when the game's maintainer set a
  signing key, its signature must verify too. Otherwise nothing is installed.
- The install is one transaction: if anything fails (or the power goes out), the previous version
  is put back, at the latest when Recomp Hub starts again.
- **Return to the previous version** puts back the version the last update replaced (press twice
  to confirm).
- **Check automatically** (off until you turn it on) checks once a day when Recomp Hub opens. It
  never installs without your choice. **Include test versions** adds pre-releases, when the game
  offers them.

A game's update can bring a new launcher too. Recomp Hub then asks you to restart it (**Restart**
on the Updates page); until then the old one keeps running. Returning to the previous version also
brings back the previous launcher. Recomp Hub does not look for new versions of itself.

## Diagnostics

The **installation check** lists what is fine (green), what needs a look (yellow) and what is
wrong (red). Then:

- **Save a diagnostic report**: shows the report first, then **Save ZIP** writes it to Recomp
  Hub's `diagnostics` folder and opens that folder. Attach it to a bug report yourself; Recomp Hub
  sends nothing (see Privacy below).
- **Report a problem**: opens the game's issue page in your web browser.
- **Safe Mode** (the game's own label, such as "Play in Safe Mode"): starts the game once with
  mods or extras off, as the game describes. Settings changed for that run are put back when the
  game ends; settings you changed in the game during the run are kept.
- **Clear shader cache** (with its size): the game rebuilds shaders while you play, so the first
  minutes may stutter. When the graphics driver changed, Recomp Hub clears the cache by itself at
  the next start and says so.
- **Clear cache**: deletes the game's temporary files.
- **Reset game settings**: renames the settings file (it is kept), so the game starts with its
  defaults.
- **Restore settings from before Recomp Hub**: puts back the backup Recomp Hub made before it
  first changed the settings file; the current file is kept.

Every repair needs a second press ("Press again to confirm") and is refused while the game runs.

### Privacy of diagnostic reports

The report preview is exactly what is saved. Before you see it, Recomp Hub replaces:

- your home folder (`~`) and user name (`<user>`),
- the paths of your game files (only the file name stays),
- IP addresses (`<ip>`), e-mail addresses (`<email>`), access tokens and values of settings
  named like passwords, tokens or keys (`<hidden>`),
- your online names from the game's settings (`<name>`) and this PC's network adapter names
  (`<adapter>`; default names such as `Ethernet 2` or `Wi-Fi` stay),
- anything the game's manifest marks as secret, such as a friend code (`[redacted]`).

The ZIP also holds the game's `recomp-hub.toml` and the end of the game's log files, with the
same replacements. Read the preview before you share it: Recomp Hub cannot know every personal
detail a game writes into its logs.

## About and support links

Settings > **About Recomp Hub** shows the version, the build, the platform, the license
(GPL-3.0-or-later), **Third-party licenses** (the libraries Recomp Hub is built with; local
builds without the file say so) and **Source code** (opens the repository in your browser).

A game may offer a **support link** for its developers. It appears only in Game Info and About,
never during setup, on Home or before playing, with no reminders. It is voluntary: the game and
Recomp Hub work fully without it. Selecting it first shows the full address; only **Open in your
browser** opens it. Settings > **Show support links** hides it.

## Troubleshooting

| Problem | What to do |
| --- | --- |
| "No game found" | Recomp Hub looks next to itself, in the current folder and in the last game folder. Put it into the game's folder with its `recomp-hub.toml`, start it with `--game <folder>`, or choose **Choose Game Folder...** |
| "The game folder's recomp-hub.toml could not be used" | The manifest has an error (the message names it). Get a corrected manifest from the game's maintainer; Recomp Hub refuses unsafe or unknown fields on purpose |
| "This game needs a newer Recomp Hub" | Use the Recomp Hub version that came with the game, or a newer one |
| "Already open" | Recomp Hub is already open for this game (maybe minimized, or waiting for the game with "Skip the launcher"). Use that window; the second one starts nothing |
| "Recomp Hub could not check whether it is already open for this game" | Its lock file in the data folder could not be used (no permission, a read-only or network folder). Recomp Hub works normally, but cannot stop a second window for the same game: close any other one before playing. The reason is in `recomp-hub.log` |
| Setup Required after it worked before | Your game files were moved or changed, or the preparation result is gone. Select **Set Up** and follow the step it opens |
| Installation Problem | The game's program is missing, outside the game folder or (Linux) not executable. Reinstall the game, or on Linux `chmod +x` the program or AppImage |
| The game "could not start" | It ended within 4 seconds. The message names its log (`last-run.log`); Game Info > Recomp Hub logs opens the folder. Try Settings > Diagnostics > Safe Mode, then report a problem with a diagnostic report |
| The game starts by itself and the window never shows | "Skip the launcher" is on. Choose Open Launcher in the game if it has that, or start Recomp Hub with `--show-hub` and turn it off |
| Text is too large or too small | Ctrl and + / - / 0, or Settings > Interface size |
| Recomp Hub does not open and says `libxkbcommon-x11.so` could not be loaded (Linux) | Install that library with your system's package manager (Debian/Ubuntu: `libxkbcommon-x11-0`) |
| An AppImage does not start (Linux) | Install libfuse2, or start it with `--appimage-extract-and-run` |
| Windows SmartScreen warns | The program is not code-signed. Check the download against `SHA256SUMS` from the release |
| A controller does nothing | Check that the system sees it. Recomp Hub reads XInput/Windows.Gaming.Input pads on Windows and evdev on Linux; with Steam running, Steam Input may take the controller over. Keyboard and mouse always work |

## Where Recomp Hub keeps its files

- Its own data: `recomp-hub-data` next to the program. The per-user folder (`%APPDATA%\RecompHub` on
  Windows, `~/.local/share/RecompHub` on Linux) is used instead when it already holds this game's
  data, or when the program's folder cannot be written to. A file
  named `recomp-hub.portable` next to the program always keeps it next to the program (for a USB
  drive, for example).
  - `settings.json` (your Recomp Hub settings; if you edit it by hand, a value of the wrong
    type is ignored and the others are kept, and a file that is not JSON at all is renamed to
    `settings.json.damaged` and the defaults are used), `recomp-hub.log` (its log),
  - `games/<game>/` per game: setup state, logs of the last runs and the preparation, removed
    mods, the Safe Mode record during such a run,
  - `diagnostics/` saved reports.
- The game's saves and settings: in the game's folder when the game supports that and has no data
  in your user folder yet, otherwise where the game keeps them. Setup's first page shows the
  folders. Recomp Hub writes there only when you ask
  (a preset, an option, a mod change, a repair, an update), and keeps a backup of the settings
  file the first time it changes it.
