# recomp-hub.toml — manifest schema 1

A game folder contains `recomp-hub.toml`. Recomp Hub reads it, validates every field, and shows
only the features it describes. Unknown keys are errors. A manifest with a higher `schema` than
this Recomp Hub understands is refused with "this game needs a newer Recomp Hub".

Complete examples: [adapters/generic](../adapters/generic/recomp-hub.toml), [examples/test-game](../examples/test-game/recomp-hub.toml).

## Placeholders

| Placeholder | Meaning |
| --- | --- |
| `{game_dir}` | the folder holding recomp-hub.toml |
| `{data}` | the game's data folder (`[paths] data`; `{game_dir}/user` if absent) |
| `{appdata}` `{local_appdata}` | Windows `%APPDATA%` / `%LOCALAPPDATA%` (XDG equivalents on Linux) |
| `{xdg_data}` `{xdg_config}` | `$XDG_DATA_HOME` (`~/.local/share`) / `$XDG_CONFIG_HOME` (`~/.config`) |
| `{home}` | the user's home folder |
| `{input:<id>}` | the path the player chose for an input (arguments and environment only) |

**Path templates** (`[paths]`, `prepare.done`, `launch.working_directory`) may start with one
folder placeholder, followed by relative segments. With no placeholder they are relative to
`{game_dir}`. `..`, absolute paths, drive letters and placeholders after the start are rejected.

## Sections

```toml
schema = 1                      # required

[game]                          # required
id = "my-game"                  # 1-64 of a-z 0-9 - _ ; keys Recomp Hub's per-game state
name = "My Game"
platform = "Xbox 360"           # display only
version = "0.5.0"               # optional
developer = "..."               # optional
description = "..."             # optional
launcher_name = "Shinobi Gate"   # optional, at most 60 characters. The launcher always goes by
                                 # the game's name: "<name> Launcher" (translated) in its window,
                                 # header, footer and texts, with just the game's name as the window
                                 # title; this replaces that name. About still credits Recomp Hub

[launch]                        # required
args = ["{input:game}"]         # argument templates; no shell is ever involved
working_directory = "{game_dir}"   # optional
env = { MY_GAME_FLAG = "1" }    # optional; PATH, LD_PRELOAD, DYLD_*, ... are refused
supports_direct_launch = true   # default true: the game runs without Recomp Hub

[launch.windows]                # at least one system
program = ["Game.exe"]          # candidates, first existing wins; must be .exe
args = ["..."]                  # optional: replaces launch.args on this system

[launch.linux]
program = ["Game.AppImage", "Game"]   # .exe is refused (Proton is not native)

[paths]                         # all optional
data.windows = "{appdata}/MyGame"
data.linux = "{xdg_data}/MyGame"
portable_marker = "portable.txt"       # if this file exists in the game folder...
portable_data = "{game_dir}/user"      # ...{data} is this instead
config = "{game_dir}/MyGame.ini"       # the settings file the game's own menu uses
config_appimage = "{data}/MyGame.ini"  # optional: config when the Linux program is an .AppImage
config_style = "sections"              # or "flat": key=value lines without [sections]
saves = "{data}/saves"
mods = "{game_dir}/mods"               # starts with {game_dir} or {data}
mods_appimage = "{data}/mods"          # optional: mods when the Linux program is an .AppImage
logs = "{data}/logs"
cache = "{data}/cache"

[[inputs]]                      # what the player supplies (their own copy)
id = "game"
label = "Your copy of My Game (.iso)"
help = "..."
kinds = ["file", "folder"]
extensions = ["iso"]            # lower case, no dot; required for file inputs
folder_requires = ["default.xex"]   # a chosen folder must contain these (any case)
require_known = false           # true: only listed dumps are accepted

[[inputs.known]]                # optional known good dumps
name = "USA"
size = 7835492352               # at least one of size / crc32 / sha256
crc32 = "b26af6db"
sha256 = "..."

[install]                       # optional: first-time setup asks where the game goes
folder = "My Game"              # the folder made there; see "Install" below

[prepare]                       # optional: the game's own one-time preparation
args = ["--prepare", "--disc={input:game}"]
label = "Compiling the game code (once)"
done = ["{data}/game_code.ready"]   # all must exist afterwards, or the step failed
progress = "lines"              # "lines" (default) or "none"
space_mb = 4096                 # optional: free space needed on the drive of {data} (1-10000000)
# [prepare.windows] / [prepare.linux] program = [...]  (default: the launch program)

# ...or several steps, run in order by the same program (then no args/done in [prepare]):
# [[prepare.steps]]
# id = "code"                   # a-z 0-9 _, unique; at most 16 steps
# label = "Compiling the game code"
# args = ["--prepare=code", "--disc={input:game}"]
# done = ["{data}/code.ready"]  # this step's results
# stamp = ["{input:game}"]      # optional: run again when these files (or the program) change

[artwork]                       # optional, relative to the game folder (png/jpg/webp/svg)
background = "assets/background.png"
logo = "assets/logo.png"
cover = "assets/cover.png"
icon = "assets/icon.png"
font = "assets/menu.ttf"        # the launcher's text; .ttf or .otf you may redistribute

[artwork.prepared]              # optional: pictures the game's own program makes from the
background = "{data}/launcher/background.png"   # player's files (never shipped). Start from
logo = "{data}/launcher/logo.png"               # {data} or {game_dir}; png/jpg/webp/svg.
# cover, icon as above. Used when they exist; see docs/THEME_SYSTEM.md.
# font = "{data}/launcher/menu.ttf"           # a font made from the player's files
# background_frames = "{data}/launcher/frames"  # a folder of .png/.jpg frames (a moving
# background_fps = 8                            # background), 1-30; THEME_SYSTEM.md

[sounds.prepared]               # optional: interface sounds the game's own program makes
navigate = "{data}/launcher/move.wav"     # from the player's files (never shipped). Start
confirm = "{data}/launcher/confirm.wav"   # from {data} or {game_dir}; .wav only.
# back, start as above. See "Sounds" below.

[theme]                         # optional, "#RRGGBB"
primary = "#25394F"
accent = "#D5B277"
background = "#0E131B"
corners = "round"               # "round" or "square": accepted, not used (always rounded)
selection = "plate"             # "plate", "bar" or "underline": accepted, not used
capitals = true                 # menu entries in capitals; default false

[features]                      # what the game offers; each must be backed by data
first_time_setup = true         # needs [[inputs]] or [prepare]
updates = true                  # needs [updates]
mods = true                     # needs paths.mods and [mods] with at least one kind
graphics_presets = true         # needs [graphics]
multiplayer = true              # needs [online]
shader_preparation = false      # needs [shaders] with shaders.prepare
diagnostics = true              # shows the Diagnostics screen

[updates]                       # game updates from GitHub Releases
provider = "github"             # the only provider
repository = "owner/name"       # two parts of 1-100 of A-Z a-z 0-9 - _ . (not "." or "..")
channels = ["stable", "experimental"]   # default ["stable"]; experimental adds pre-releases
preserve = ["MyGame.ini", "mods"]       # relative paths an update never replaces
version_args = ["--version"]    # optional: makes the program print its version and exit
signing_key = "RW..."           # optional minisign public key
signature_suffix = ".minisig"   # default ".minisig"

[updates.assets]                # release file names per system, in order of preference
windows = ["MyGame-windows-x64.zip"]
linux = ["MyGame-linux-x64.tar.xz", "MyGame.AppImage"]

[safe_mode]                     # optional: play once with mods (or extras) switched off
label = "Play in Safe Mode"     # default; 1-60 characters
description = "..."             # optional, at most 300 characters
args = ["--no-mods"]            # extra argument templates for this run
env = { MYGAME_NO_MODS = "1" }  # extra environment for this run (same rules as launch.env)
config = { "mods/enabled" = "false" }   # set in paths.config for this run, restored afterwards

[shaders]                       # optional: the game's shader / pipeline cache
cache = "{data}/shadercache"    # path template; must be a sub-folder (it is cleared)
driver_sensitive = true         # default true: cleared when the graphics driver changed

[shaders.prepare]               # optional: the game's own step that builds shaders ahead of play
args = ["--build-shaders"]
label = "Building shaders"
progress = "lines"              # same protocol as [prepare]

[diagnostics]                   # optional
issues_url = "https://github.com/owner/name/issues"
crash_reports = "{data}/crashes"
logs = ["{data}/logs", "{game_dir}/game.log"]   # files or folders offered in the report
redact = ['\b[0-9A-Z]{4}-[0-9A-Z]{4}\b']        # game-specific secrets hidden in reports

[graphics]
format = "ini"                  # written into paths.config

[[graphics.presets]]
id = "performance"
label = "Performance"
description = "..."
set = { "display/resolution_scale" = "1", "display/frame_rate_limit" = "60" }

[mods]                          # optional: the game's own mod system (Phase 3)
log_prefix = "[mods] "          # optional: the game's log lines about mods start with this

[[mods.kinds]]                  # one section of the Mods screen per kind
id = "files"
label = "File mods"
description = "..."             # optional
folder = "files"                # below paths.mods
entries = ["folder", "zip"]     # what one mod is: "folder", "zip", "file"
extensions = []                 # with "file": accepted extensions (".dds")
order = "alphabetical"          # default; or "none"
conflicts = true                # default false
switch = "mods/file_mods"       # optional section/key in paths.config for the whole kind
toggle = "ini"                  # "ini", "move" or "none" (default)
ini = { file = "mods.ini", key = "enabled", on = "true", off = "false" }   # toggle = "ini" only
skip = []                       # names in the folder that are not mods

[options]                       # optional: Recomp Options (Phase 4), rows written into paths.config
format = "ini"                  # the only format; needs paths.config
reset = true                    # default false: offer "Reset to defaults" per category

[[options.categories]]          # one page per category
id = "display"                  # 1-64 of a-z 0-9 _
label = "Display"
help = "..."                    # optional

[[options.categories.rows]]     # a list of choices...
id = "frame_rate"               # 1-64 of a-z 0-9 _, unique across all categories
label = "Frame rate limit"
help = "..."                    # optional, at most 300 characters
restart = false                 # default false: true shows "Applies at the next start"
default = "60"                  # optional: the choice "Reset to defaults" writes
choices = [
  { id = "30", label = "30 (original)", set = { "display/frame_rate_limit" = "30" } },
  { id = "60", label = "60", set = { "display/frame_rate_limit" = "60" } },
]

[[options.categories.rows]]     # ...or a validated text value
id = "player_name"
label = "Player name"
kind = "text"                   # "choice" (default), "text" or "slider"
key = "profile/name"
max_length = 15                 # 1-64
allowed = "letters digits space _ - ."

[[options.categories.rows]]     # ...or a whole number in a range
id = "volume"
label = "Volume"
kind = "slider"
key = "audio/volume"
min = 0
max = 100
step = 5                        # positions 0, 5, ... 100 (at most 101)
default = "100"                 # optional: one of the positions, as plain digits

[[options.categories.rows]]     # ...or a game control and the controller button it is on
id = "jump"
label = "Jump"                  # at most 40 characters
kind = "button"
key = "controller/jump"
default = "a"                   # a button by its place on an Xbox controller

[[options.categories.rows]]     # any row may apply only while another row has some values
id = "hud"
label = "HUD"
when = { row = "widescreen", choices = ["on"] }   # optional: greyed out otherwise
choices = [ ... ]

[online]                        # optional: the online setup page (Phase 4)
label = "Multiplayer"           # default
description = "..."
enabled_key = "multiplayer/enabled"   # required: the on/off key
on = "true"                     # default "true"
off = "false"                   # default "false"
restart = true                  # default true
note = "..."
guide_url = "https://..."       # optional, https only
report_url = "https://..."      # optional, https only

[online.network]                # optional: how players find each other
key = "multiplayer/network"
[[online.network.choices]]
id = "lan"
value = "lan"                   # written to network.key
label = "LAN or VPN"
help = "..."
needs = ["firewall"]            # read-only checks shown as notes: "firewall", "steam"

[online.address]                # optional: which of this PC's addresses the game uses
key = "multiplayer/address"
automatic = "auto"              # the value meaning "let the game choose"
vpn_names = ["tailscale", "zt"] # adapter names that mark a VPN
vpn_ranges = ["100.64.0.0/10"]  # IPv4 networks that mark a VPN

[online.name]                   # optional: the player's online name
key = "multiplayer/name"
max_length = 15
allowed = "letters digits space _ - ."

[[online.ports]]                # firewall guidance only; Recomp Hub never opens ports
protocol = "udp"                # "udp" or "tcp"
ports = [11000, 11001]

[[online.extra]]                # optional extra on/off switches
key = "multiplayer/steam_findable"
label = "..."
on = "true"                     # default "true"
off = "false"                   # default "false"
only_for = "steam"              # optional: shown only for this network choice

[[links]]                       # https only
label = "Project page"
url = "https://github.com/owner/name"

[support]                       # optional voluntary donation link, https only
url = "https://ko-fi.com/name"
label = "Support the developer"
message = "..."
```

## Install (`[install]`)

With `[install]`, first-time setup asks where the game goes, right after Welcome. Recomp Hub then
copies the folder it was opened from to `<place>/<folder>`.

- `folder` is one folder name of 1-80 characters, not a path, not starting with a dot.
- The place offered first is `Games` in the player's home folder. **Change Folder...** opens the
  built-in browser; **Keep It Where It Is** copies nothing.
- The copy is made in a hidden folder beside the final one. Every file is read back and compared
  (SHA-256) before the folder gets its name, so the final folder is complete or not there. Free
  space is checked first. Cancel removes the unfinished copy.
- An existing folder is used only when it is empty. One that already holds this game is offered
  as "Use That Copy". Nothing is ever overwritten.
- The original folder is not changed or deleted. Opening it again opens the installed copy, as
  long as that copy exists.
- With `paths.portable_marker`, the player can choose to keep saves in the new folder too; the
  marker file is then put in the copy. This is on at first, unless the game already has data in
  its usual folder. Without `[install]`, setup puts the marker in the game folder under the same
  condition.
- Nothing of the game runs for this step, and no shortcut is made. `.recomp-hub` and
  `recomp-hub-data` are not copied. A link that leads out of the folder stops the copy.

## Phase 2 sections: validation rules

**`[updates]`**

- `features.updates = true` needs `[updates]`.
- `repository` is `owner/name`; each part is 1-100 characters of `A-Z a-z 0-9 - _ .` and is not
  `.` or `..`.
- `assets`: at least one name for `windows` or `linux`. Each name is a plain file name: not
  empty, at most 200 characters, no `/ \ : NUL`, not starting with `.`.
  Windows names are archives (`.zip`, `.tar.xz`, `.tar.gz`, `.tgz`) or an `.exe`. Linux names
  are archives or a native program; `.exe` and script types are refused.
  An archive holds the game folder. Any other asset is a single program file, used only when
  the game's launch program has that name (version parts such as `-v1.2.0` are ignored).
  Names are matched exactly in the release, in the order given.
- `channels`: `stable` and/or `experimental`. Pre-releases are offered only when the manifest
  lists `experimental` **and** the player turned test versions on.
- `preserve`: each entry is a non-empty relative path inside the game folder (no `..`, no
  absolute path, no drive letter or `:`, no placeholders). A preserved folder preserves
  everything below it; matching ignores case. The launcher's program and
  `recomp-hub.toml` are updated with the game unless listed here (ADDING_A_GAME.md, `[updates]`).
  Recomp Hub always adds its portable files and `.recomp-hub/`, `*.recomp-hub-backup`, `paths.config`, `paths.mods`, the portable
  marker and data folder, and any of `paths.saves/logs/cache`, the data folder, the shader cache,
  diagnostics folders or a chosen input that lies inside the game folder.
- `version_args`: plain arguments with no placeholders and no control characters. The program
  runs in the game folder for at most 10 seconds without a window; the first non-empty output
  line must contain a version. After an install the reported version must equal the release
  tag, or the install is undone.
- `signing_key`: a minisign public key, 56 characters of base64 starting with `RW`. With a key,
  every asset needs a `<asset><signature_suffix>` asset that verifies; otherwise the install is
  refused.
- `signature_suffix`: 1-20 characters, no `/` or `\`.
- Every release file must have a GitHub `sha256:` digest; files without one are not installed.

**`[safe_mode]`**

- `label` 1-60 characters, `description` at most 300; no control characters.
- `args` and `env` follow the rules of `launch.args` / `launch.env` (known placeholders only,
  every `{input:x}` names an input, forbidden variables refused).
- `config` keys are `section/key` (each part `A-Z a-z 0-9 _ . -`), or a plain `key` when
  `paths.config_style = "flat"` (see "Flat settings files" below). Values are one line
  without `;`, `#`, `[`, `]` or control characters, with no space at the start or end, at most
  200 bytes (the same rule applies to every value written into `paths.config`: graphics
  presets, Recomp Options and online setup). `config` needs `paths.config`.
- At least one of `args`, `env` or `config` must be given.

**`[shaders]`**

- `cache` is a path template that names a sub-folder, never a base folder such as `{data}`
  itself. The same applies to `paths.cache`.
- `prepare.args` follow the rules of `launch.args`; `prepare.label` is 1-200 characters.
- `[[prepare.steps]]` (at most 16) replace `prepare.args` and `prepare.done`, and
  `prepare.windows.args` / `prepare.linux.args` are not used with them (they would replace every
  step's arguments). Each step has an `id` (`a-z 0-9 _`, unique), a `label` (1-200), `args`
  (rules of `launch.args`) and at least one `done` file. `stamp` (optional, at most 16, each
  once) lists `{input:<id>}` of an input that is always a file, or files under `{game_dir}` or
  `{data}`.
- `features.shader_preparation = true` needs `[shaders]` and `shaders.prepare`. It adds **Compile
  Shaders** to the launcher's menu and an optional step to setup. Recomp Hub calls the shaders
  compiled only when the step succeeded and the cache folder holds files, for the graphics
  driver that is installed now.

**`[diagnostics]`**

- `issues_url` is an `https://` address without user information, spaces or control
  characters, at most 2000 characters.
- `crash_reports` and each entry of `logs` are path templates. At most 16 `logs` entries. The
  ZIP holds at most 32 MiB of log text; further files are listed as skipped, with the reason.
- `redact` (optional) lists regular expressions for secrets the game itself writes into its
  logs, such as a friend code. Every match is replaced with `[redacted]` in the diagnostic
  report and in every log, file list and entry name of the diagnostic ZIP, before the player
  sees the preview. They are applied **after** Recomp Hub's built-in redaction (home folder,
  user and online names, adapter names, addresses, e-mail addresses, tokens), so a pattern can
  only hide more. The text they see already has `~`, `<user>`, `<ip>` and similar marks in
  place of those details: write each pattern for the secret's own shape (`\b[0-9]{4}-[0-9]{4}\b`),
  not for the text around it. All patterns search the same text in one pass; overlapping
  matches become one `[redacted]`. The copy of `recomp-hub.toml` in the ZIP is kept as is. Rules: at most
  16 patterns, each 1-200 characters; syntax of the Rust `regex` crate (linear time, no
  backreferences or look-around); each is compiled with a size limit, and a pattern that is
  invalid, too large or matches the empty text rejects the manifest. Use TOML literal strings
  (`'...'`) so backslashes need no escaping. Add a pattern only for something the game really
  logs; it is data, never a command.

## `[mods]`: the game's own mod system

Recomp Hub does not invent a mod format. `[mods]` describes, as data, where the game looks for
mods and how it switches them on and off; the Mods screen then offers the same operations with a
controller. Everything Recomp Hub writes is in the game's own format and files, so the game works
the same without Recomp Hub. Design and safety rules: [PHASE3_DESIGN.md](PHASE3_DESIGN.md).

**Kinds.** Each `[[mods.kinds]]` is a folder `<paths.mods>/<folder>`. Its top-level entries are
the mods (not recursive):

- `entries = ["folder"]`: each sub-folder is one mod, named by the folder;
- `"zip"`: each `.zip` file is one mod, named by the file name without `.zip`;
- `"file"`: each file with one of `extensions` is one mod, named by its full file name.

Names starting with `.`, names in `skip` (compared ignoring case), links and other files are
ignored and never touched.

**Order and conflicts.** `order = "alphabetical"` (the default) means the game applies the mods
in order of name and, for a file two mods replace, the later name wins. The order is the byte
order of the UTF-8 names, case-sensitive (`Zeta` before `alpha`), as a C++ `std::sort` of the
names gives; a game that sorts another way needs a new `order` value. With `conflicts = true`
the Mods screen reports files that several enabled folder mods both contain and which one wins.
Zip mods are matched to game files by the game itself, so they are not compared.

**Switching mods on and off** (`toggle`):

- `"ini"`: the game reads one section per mod from an ini file below `paths.mods`:
  `[<mod name>]` with `<key> = <on>` or `<key> = <off>`. A missing file, section or key means on;
  a value equal to `on` (ignoring ASCII case) is on, anything else off. Recomp Hub changes only
  that one value and keeps every other byte of the file. On Windows the file ends, for the game
  and for Recomp Hub, at the first Ctrl+Z byte (0x1A), as a C runtime reading in text mode does;
  bytes after it are kept but never read.
- `"move"`: the game has no per-mod switch. Turning a mod off moves it to Recomp Hub's own store
  (`<hub data>/games/<id>/mods/disabled/<kind>/`); turning it on moves it back.
- `"none"` (the default): mods are always on; only `switch` controls them.

**Master switch** (`switch`): a `section/key` in `paths.config` that turns the whole kind off. It
is read as on when missing or exactly `true`, `1`, `yes` or `on` (lower case; `TRUE` is off, as
in a game that compares exactly), and written as `true` / `false`. A write is refused, with the
file unchanged, when the file is ambiguous for the key (see `hub_core::ini`); such a file also
shows the switch as unreadable, with the reason, rather than on or off. While Safe Mode
holds the key (a restore is pending), the switch is shown but cannot be changed.

**Last run's report** (`log_prefix`). The Mods screen shows the lines of the newest game log that
start with `log_prefix` (lines must start with it; a logger that writes a timestamp first is not
matched). Candidates are the files and folders of `diagnostics.logs` and `paths.logs`, plus
Recomp Hub's own capture of the game's output (`<hub data>/games/<id>/logs/last-run.log`). A
file named directly is always a candidate; inside a folder only regular files whose name has a
`.log` or `.txt` part and does not start with `.` count, so put the game's log in its own folder
when the data folder also holds other `.txt` files.

**When `[mods]` is used.** The Mods screen appears only with `features.mods = true`, which needs
`paths.mods` and a `[mods]` section with at least one kind. A `[mods]` section without
`features.mods` is allowed (for example while a game's mod support is being tried out): it is
validated by the same rules but not offered.

**Validation rules:**

- `features.mods = true` needs `paths.mods` and at least one `[[mods.kinds]]`.
- `paths.mods` (and `paths.mods_appimage`) starts with `{game_dir}` or `{data}`, or lies in
  `paths.portable_data`: a mods folder is one of the game's own folders, never somewhere else in
  the player's files (`{appdata}/...`, `{home}/...`). This applies whenever it is set.
- A `[mods]` section with kinds needs `paths.mods`, and `paths.mods` must be a sub-folder, not a
  base folder such as `{game_dir}` or `{data}` itself (mods are added and removed in it), also
  not one in disguise (`{data}/.`, `{game_dir}/ `). After its placeholder it is a plain relative
  path by the `folder` rules below, and no part of it may be named like Recomp Hub's own folders
  (`RecompHub`, `recomp-hub-data`, `.recomp-hub`).
- `paths.mods` may not be, contain or lie inside `paths.saves` or `paths.cache`. No data folder
  (`paths.data.windows`, `paths.data.linux`, `paths.portable_data`) and no launch program may lie
  inside it. `paths.config`, `paths.logs` and `launch.working_directory` may not lie inside a
  kind's folder (they would be taken for mods). These are compared for every folder `{data}` can
  be (`{data}/x` and `{game_dir}/user/x` are the same when `paths.data` is unset); folders named
  from different bases (`{appdata}`, `{home}`) cannot be compared here and are checked again on
  disk by the mod manager.
- Names are compared the way Windows compares them: every character is case-folded (Unicode, not
  only A-Z: `ı` and `ſ` match `I` and `S`). This applies to the overlap rules and to Recomp Hub's
  own folder names.
- `log_prefix`: 1-60 characters on one line, no control characters.
- At most 16 kinds. `id`: 1-64 of `a-z 0-9 - _`, starting with a letter or digit, unique.
  `label`: 1-60 characters; `description`: at most 300; no control characters.
- `folder`: a plain relative path below `paths.mods`: `/`-separated parts, each non-empty and not
  `.` or `..`, no placeholders, no `\`, no `:` (drive letters), no leading `/`, no control
  characters, no part starting with a space or ending with a dot or space, at most 200 bytes.
  No part may be something Windows opens as another name: a device name (`CON`, `PRN`, `AUX`,
  `NUL`, `CONIN$`, `CONOUT$`, `CLOCK$`, `COM1`-`COM9`, `LPT1`-`LPT9`, also with `¹ ² ³`, with or
  without an extension), an 8.3 short name (`~` followed by a digit, such as `FILES~1`), or a name
  with `< > " | ? *`. No part may be named like Recomp Hub's own folders. Two kinds may not use
  the same folder, and one kind's folder may not lie inside another's (compared case-folded).
- `entries`: at least one, none twice.
- `extensions`: each starts with `.`, is 2-16 characters of `a-z 0-9 .` (lower case, no `..`,
  not ending with `.`), none twice. `entries` with `"file"` needs at least one; without `"file"`
  `extensions` must be empty. Program, script and shortcut types are refused, also as the last
  part of a longer extension (`.exe .dll .so .dylib .sh .bash .bat .cmd .ps1 .psm1 .com .scr .msi
  .appimage .py .pl .rb .js .jse .vbs .vbe .wsf .wsh .hta .cpl .jar .reg .pif .lnk .url
  .desktop`, and further types Windows, a script host or a shell runs or installs: `.msp .mst
  .msix .appx .psd1 .ps1xml .psc1 .gadget .application .xbap .wsc .sct .scf .jnlp .pyw .pyz .pyc
  .mjs .cjs .csh .ksh .zsh .fish .command .ocx .xll .msc .diagcab .vb .run`; the list is
  `hub_manifest::MOD_REFUSED_EXTENSIONS`, and the mod manager refuses the same types inside
  folder and zip mods): the launcher never installs a program as a "mod". `.zip` is refused when
  `entries` also has `"zip"` (it would be both).
- `conflicts = true` needs `order = "alphabetical"` (otherwise no file has a winner) and
  `entries` with `"folder"` (only folder mods are compared).
- `switch`: `section/key` (each part `A-Z a-z 0-9 _ . -`), and needs `paths.config`.
- `toggle = "ini"` needs `ini`; `ini` with another `toggle` is an error.
- `ini.file`: a plain relative path below `paths.mods` (same rules as `folder`) ending in `.ini`,
  and not inside any kind's folder (it would be listed or moved as a mod).
- `ini.key`, `ini.on`, `ini.off`: 1-100 bytes, no `=`, `[`, `]`, `;`, `#`, line breaks or other
  control characters, no space at the start or end, and printable ASCII only (they must read
  back the same through the game's line parser, which compares bytes: a look-alike letter would
  read as on in Recomp Hub and off in the game). `on` and `off` differ, ignoring ASCII case.
- `skip`: plain names (not empty, not `.` or `..`, no `/`, `\`, `:` or control characters).
- There is no field that runs a command, and no download address: mods are added only from files
  the player already has.
- `paths.mods_appimage` follows every rule above for `paths.mods`, and `paths.config_appimage`
  the rules for `paths.config`.

## Linux AppImage locations

A game that keeps its settings and mods next to its program may keep them elsewhere when it runs
as an AppImage (a mounted AppImage is read-only). `paths.config_appimage` and
`paths.mods_appimage` name those locations; Recomp Hub uses them when the program it would
launch on this system is a file whose name ends in `.AppImage` (any case).

- Same template rules as `config` / `mods`; `config_appimage` needs `config`, `mods_appimage`
  needs `mods`.
- At least one `launch.linux` program must end in `.AppImage`, otherwise the field is never used
  and is refused.
- The chosen location is used everywhere the settings file or mods folder is used: graphics
  presets, Recomp Options, online setup, Safe Mode, the Mods screen and mod switches, the
  diagnostics check, report and settings-backup tools. Shader-cache clearing protects both
  locations, and updates preserve both, whichever program is found now (the player's files may
  be in either place).
- The choice follows the program found now (the first existing `launch.linux` candidate). An
  AppImage that is not marked executable is not found, so the normal locations are used until
  it is (launching is refused with a clear error in that state anyway).

## Phase 4 sections: `[options]` and `[online]`

Both edit keys of the game's own settings file (`paths.config`), the same keys the game's own
menus use, with the strict INI writer of `hub_core::ini`. Design and behaviour:
[PHASE4_DESIGN.md](PHASE4_DESIGN.md).

**`[options]` validation rules:**

- `format = "ini"` (the only format) and `paths.config` is required.
- 1-16 categories, each with at least one row; at most 64 rows in all. Category and row ids are
  1-64 of `a-z 0-9 _` (starting with a letter or digit); category ids are unique, row ids unique
  across all categories. Labels 1-60 characters, help at most 300; no control characters.
- Choice rows (`kind = "choice"`, the default): 2-32 choices. Choice ids are 1-64 of
  `a-z 0-9 - _`, unique in the row; labels unique in the row. Every `set` is non-empty, its keys
  are `section/key` and its values follow the value rule of `safe_mode.config`. All choices of a
  row set the same keys, and no two choices set the same values (for a key whose values are all
  the boolean words `true/1/yes/on` / `false/0/no/off`, words with the same meaning count as the
  same value). `default`, when present, names one of the row's choices. `key`, `max_length` and
  `allowed` are not used.
- Text rows (`kind = "text"`): `key` (`section/key`), `max_length` 1-64 and `allowed` are
  required; no `choices` and no `default`. `allowed` lists, separated by spaces, `letters` (ASCII
  A-Z a-z), `digits`, `space`, and single printable ASCII punctuation characters other than
  `; # [ ] = " \`; at least one, none twice, no line breaks, tabs or other control characters.
- Slider rows (`kind = "slider"`): `key`, and whole-number `min` < `max` (within
  -1000000..1000000) and `step` >= 1 with `max - min` a multiple of `step`, at most 101
  positions; `default`, when present, is one of the positions as plain digits (`100`, `-5`: no
  `+`, leading zero, decimal point or spaces). No `choices`, `max_length` or `allowed`; other
  kinds do not use `min`, `max` and `step`. The value is written as plain digits and read back
  exactly; a value in the file that is not exactly a position (`33`, `100.0`) shows as
  "Custom (...)" and is left as it is until the player picks a position. On screen a slider is a
  list of its positions, like a choice row, so a controller needs no extra buttons.
- Button rows (`kind = "button"`): `key` and `default` are required; no `choices`, `when`,
  `min`/`max`/`step`, `max_length` or `allowed`; labels at most 40 characters; at most 24 per
  category. The buttons are `a b x y lb rb lt rt back start ls rs dpad_up dpad_down dpad_left
  dpad_right`, by their place on an Xbox controller (`a` is the bottom one, also on Nintendo
  controllers). The key gets the button's own name, or the game's word for it from
  `[options] buttons = { a = "South", b = "East" }`; then only the buttons named there are
  offered (at least two, each with a value of its own). A category's button rows are not on its
  page: **Controller buttons** opens a page of their own, with a picture of the controller, and
  their own "Reset controller to defaults" (also when `reset` is off). Several controls may be on
  one button; the page says so. A Recomp Hub that does not know button rows refuses the manifest:
  ship one that does.
- `when` (any kind of row but button rows): `row` is the id of another choice or slider row, which has no
  `when` of its own (one level only); `choices` lists, each once and at least one, choice ids of
  that row (slider rows: positions as plain digits). The row applies only while that row is on
  one of them, read from the settings file like the row itself; when that row's keys are
  missing, its `default` counts. An unclear value (unreadable, "Custom (...)", "Not set") does
  not count. A row that does not apply is shown greyed out with its value and the note "Used
  only while ...", and Recomp Hub refuses to change it; its value stays in the file. "Reset to
  defaults" still resets it.
- A key is written by at most one row (two rows writing one key would fight), and not by
  `[online]`. Graphics presets, `safe_mode.config` and a mods `switch` may share a key with a row.

**`[online]` validation rules:**

- `paths.config` is required; `features.multiplayer = true` needs `[online]`.
- `label` 1-60 characters, `description` and `note` at most 300; `guide_url` / `report_url`
  are https addresses (same rule as `diagnostics.issues_url`).
- Every key (`enabled_key`, `network.key`, `address.key`, `name.key`, each `extra.key`) is
  `section/key`, used once on the page, and not written by an `[options]` row.
- `on` / `off` (of `[online]` and of each `[[online.extra]]`): non-empty, the value rule of
  `safe_mode.config`, and different: not equal, not equal ignoring ASCII case, and not boolean
  words with the same meaning (`true` and `1`).
- `network.choices`: 2-16; ids 1-64 of `a-z 0-9 - _` and unique; values non-empty, valid values,
  unique; labels 1-60 and unique; help at most 300; `needs` from `firewall`, `steam`, none twice.
  A choice that needs `firewall` requires `[[online.ports]]` (the guidance shows them).
- `address.automatic`: a non-empty valid value that is not itself an IPv4 address.
  `vpn_names`: at most 32, each 1-32 of `a-z 0-9 _ -`, none twice. `vpn_ranges`: at most 32 IPv4
  networks `a.b.c.d/n` (decimal without leading zeros, `n` 1-32, no address bits beyond the
  prefix), none twice.
- `name`: `max_length` 1-64 and `allowed` as for text rows.
- `ports`: at most 16 rules of 1-32 ports each; ports are 1-65535, protocol `udp` or `tcp`; a
  port is listed once per protocol.
- `extra`: at most 8; `label` 1-60; `only_for` needs `[online.network]` and names one of its
  choice ids.
- No field names a server, a program or a command (unknown keys are refused). Recomp Hub opens no
  ports, changes no firewall rule and sends nothing for this page.

**Rules for everything written into `paths.config`** (graphics presets, `safe_mode.config`, mods
`switch`, `[options]`, `[online]`):

- When anything writes into it, `paths.config` and `paths.config_appimage` must name an `.ini`
  or `.cfg` file whose name does not start with `.` (so a manifest cannot make Recomp Hub write
  `key=value` lines into a shell start-up file, an `environment.d` file or a `.desktop` file).
  A settings file nothing writes (for example one only backed up by diagnostics) may have
  another extension. Always: it names a file, not a base folder; no Windows device names
  (`CON.ini`) or 8.3 short names (`G~1`); not inside Recomp Hub's own data folder. Trailing dots
  and spaces are ignored, as Windows does.
- Sections and keys that differ only by ASCII case are refused anywhere in the manifest (the
  game lower-cases keys, and Recomp Hub refuses to write next to a case variant).
- Written values are plain printable ASCII (no look-alike letters, zero-width or no-break
  spaces, direction characters or BOM).
- At most 32 keys per preset, choice or `safe_mode.config`; at most 32 graphics presets.

**Other limits:** at most 32 `[[links]]`; a manifest is at most 256 KiB (`Manifest::load` reads
no more); displayed texts may not contain text-direction override or isolate characters
(U+202A-202E, U+2066-2069); `paths.data.*` and `paths.portable_data` may not be a bare user
folder (`{home}`, `{appdata}`, `{local_appdata}`, `{xdg_data}`, `{xdg_config}`), because mods,
the cache and the settings file go inside it (`{game_dir}` is allowed for portable games).

**What the player sees** (so a manifest author can predict it; details in PHASE4_DESIGN.md):

- A choice row shows the choice whose values the file holds exactly, `<default> (default)` when
  every key is missing, `Custom (<raw values>)` otherwise, and "Cannot be read safely" (no
  writes) when the file holds a key ambiguously: a key twice in different case, a value with an
  inline-comment look (`60 ; note`), a BOM right before the section, and the other cases
  `hub_core::ini` refuses. Choose choice values exactly as the game writes them back.
- Keys that a pending Safe Mode run holds show the player's own value and cannot be changed
  until that run ends. If the Safe Mode record cannot be read, every key is held.
- Every change is refused while the game runs, and is shown as done only after it was read
  back from the file.

## Preparation progress protocol

With `progress = "lines"`, the preparation program writes one message per line to standard output:

```
progress <0..1> <text>        e.g. "progress 0.42 Compiling functions"
wrong-input <input id> <msg>  the chosen file is not usable; setup returns to that input
```

Other lines are shown as detail and kept in `prepare.log`. The step succeeds only if the program
exits with 0 **and** every `done` file exists. Cancelling ends the program and everything it
started, also processes it left running after it exited: on Windows the program runs in a Job
Object, which is terminated on Cancel and closed when the run ends (so nothing it started keeps
running); on Linux it leads its own process group, which gets SIGTERM and, 3 seconds later,
SIGKILL. With `space_mb`, the drive of `{data}` (or of its nearest existing folder) must have that
much free space before the first step that is going to run; otherwise nothing runs and setup
shows the space needed and free.
The single step uses `prepare.windows.args` / `prepare.linux.args` when `[prepare]` names its own
program, otherwise `prepare.args`; never the launch program's own arguments.

**Steps.** With `[[prepare.steps]]`, the program runs once per step, in order, and the progress
bar covers all of them (a step's `progress 0.5` in step 2 of 4 shows as 37.5%). A step whose
`done` files exist is skipped, except a step with `stamp` files: it is skipped only while its
stamp matches. The stamp is a SHA-256 over the program file, the step's arguments and its stamp
files, kept in Recomp Hub's state for the game (never in the game's folders) when the step
succeeds. A stamp file whose size and modification time are unchanged is not read again; a
changed one is read, and the step runs only if the content differs. The game counts as prepared
only while every step is done this way, so a new program (an update) or a different disc makes
setup offer preparation again, and only the steps whose stamps changed run. A step that fails or
is cancelled loses its stamp; the steps before it keep theirs. A stamp file that is missing when
its step is due stops the preparation with a message.

**After an update.** When the game was prepared before an update and is not after it, the update
page and its message list the steps that look changed and send the player to Set Up; only those
whose files really changed run. Until preparation succeeds, the kept backup is the last version
that was prepared, so another update is refused (the player prepares first or returns to that
version). A failed preparation says that the previous version is still kept.
A game that already has a `--prepare` command can usually print these lines with small changes.

## Security rules

A manifest may come from an untrusted download. Recomp Hub treats it as data:

- **Programs** are file names inside the game folder. Absolute paths, `..`, placeholders and
  script or shortcut types (`.bat .cmd .ps1 .sh .py .lnk .desktop ...`) are refused. A Windows
  program must be `.exe`. The resolved file must still be inside the game folder after symbolic
  links are followed. On Linux it must be executable.
- **Arguments** are passed as separate arguments without a shell. Only known placeholders are
  expanded, and every `{input:x}` must name an input.
- **Environment** names are upper-case. Variables that change how programs are found or loaded
  (`PATH`, `LD_PRELOAD`, `LD_LIBRARY_PATH`, `DYLD_*`, `PYTHONPATH`, `COMSPEC`, ...) are refused.
- **Paths** start from a known folder and cannot leave it.
- **Links** are `https://` without user information, printable ASCII only, no backslash, a host
  starting with a letter or digit, and an optional port 1-65535. They open in the system browser
  only when the player presses them.
- **Graphics presets** write only `section/key = value` lines of one-line values into the
  configured settings file. Recomp Hub keeps a one-time backup (`<file>.recomp-hub-backup`).
- **Mods** (`[mods]`) name only folders and one ini file below `paths.mods` and `section/key`
  switches in `paths.config`. Program and script extensions are refused, and nothing is
  downloaded or run.
- **Recomp Options and online setup** (`[options]`, `[online]`) write only validated
  `section/key = value` lines into `paths.config`. Ports are shown as firewall guidance and are
  never opened; no field names a server, a program or a command.
- **Sounds** (`[sounds.prepared]`) are read only from `{data}` or `{game_dir}`, as WAV files of
  at most 2 MiB and 5 seconds, and are never run.
- **Components** (`[[components]]`) are GitHub release downloads only (the hosts updates
  already use), pinned by size and SHA-256, placed in a folder that holds nothing else of the
  game's. They are never run, and no field names a program or a command.

## Sounds (`[sounds.prepared]`)

Interface sounds for a game's theme, made by the game's own program from the player's game files
(for example during `[prepare]`). Like `[artwork.prepared]`, none ship with a release or with
Recomp Hub, and a sound that does not exist yet is simply not played.

| Key | Plays when |
|---|---|
| `navigate` | the focus moves to another button (arrows, a controller's directions) |
| `confirm` | a button is pressed |
| `back` | Back leaves a screen |
| `start` | the game starts |

- **Files:** WAV, mono or stereo, 8000 to 192000 Hz, 8 to 32-bit whole-number samples or 32-bit
  floating point, at most 2 MiB and 5 seconds. OGG and other formats are not read. A file outside
  these limits is not played, and Recomp Hub's log says why.
- **Volume:** Settings > Interface sounds (shown when the manifest names sounds): Off, 25, 50
  (the default), 75 or 100%. It applies to every game.
- One sound plays at a time; a new one replaces the last. The sound device is opened only when a
  sound plays and closed again after 10 seconds without one, so it is not held while the game
  runs. No sound plays while the game runs.
- Files are read again when their size or time changes (after preparation, say).

## Components (`[[components]]`)

Optional downloads a game can use (HD textures, an upscaler library). They are listed under
Settings > Components only when the manifest names some.

```toml
[[components]]
id = "hd_textures"                 # a-z 0-9 _, unique
label = "HD textures"
description = "Sharper textures."  # optional, at most 500 characters
url = "https://github.com/owner/pack/releases/download/v1.0/hd-textures.zip"
size = 262144000                   # bytes, 1 to 16 GiB
sha256 = "<64 hex digits>"
folder = "{game_dir}/addons/hd"    # a sub-folder of {game_dir} or {data}
license = "LICENSE.txt"            # relative to folder; the download must contain it
gpu = ["nvidia"]                   # optional: nvidia, amd, intel
```

- **Address:** `https://github.com/<owner>/<repository>/releases/download/<tag>/<file>` only.
  Downloads follow the update rules (HTTPS, GitHub's download hosts, resumable, at most 16
  components).
- **Folder:** a sub-folder of `{game_dir}` or `{data}`, not Recomp Hub's own folder. It may not
  hold the program, the data folder, `paths.config` or `paths.mods`, nor overlap another
  component's folder. A link that leads out of the game's folders is refused when used.
- **File:** a `.zip`, `.tar.gz`/`.tgz` or `.tar.xz`/`.txz` file is unpacked into the folder (with
  the update limits on names, sizes and entries); any other file is placed there under its own
  name.
- **Install, update, repair:** the folder may hold only files Recomp Hub placed for this
  component; otherwise nothing is done and the files are named. The download must match `size`
  and `sha256` and contain `license`. It is unpacked next to the folder, then swapped in (the
  old folder is renamed aside and removed afterwards; an interrupted swap is put right at the
  next start). A new `sha256` in the manifest shows as an update. Check files reads every placed
  file and offers Repair when one changed. Downloads and removals are confirmed by pressing the
  button again.
- **Remove** deletes the placed files that are unchanged, then empty folders. Changed files and
  files someone else put there stay, and are named.
- **`gpu`** only adds a note when the system report shows no graphics card of those vendors; the
  component can still be installed.
- What Recomp Hub placed (file sizes and SHA-256) is kept in its state for the game, not in the
  game's folders.

## Flat settings files (`paths.config_style = "flat"`)

Some games keep their settings as `key=value` lines without `[section]` headers. With
`config_style = "flat"`, every key Recomp Hub writes into `paths.config` (graphics presets,
`safe_mode.config`, mod switches, `[options]`, `[online]`) is a plain key such as
`video.fullscreen` or `master_volume` (`A-Z a-z 0-9 _ . -`); with the default `"sections"`,
every key is `section/key`. Mixing the two is refused, as are keys that differ only by case.

Flat readers are simpler than sectioned ones, and some do not trim spaces, so Recomp Hub
(`hub_core::ini`) is stricter:

- it writes `key=value` without spaces, and adds a missing key at the end of the file;
- it refuses to read or write a key whose last line is not exactly `key=value` (a space around
  the key, `=` or value), and any file that has a line looking like a section header;
- a new file starts with `#` comments, which every flat reader skips.

`config_style` needs `paths.config`.

## Imported: `recomplauncher.json`

A game folder without `recomp-hub.toml` can still open in Recomp Hub when it has a
`recomplauncher.json` (format 1), the settings contract several recompilations already ship.
`hub_manifest::compat` translates it into a manifest and checks the result with every rule above.
A hand-written `recomp-hub.toml` always wins over it.

| recomplauncher.json | Becomes |
|---|---|
| `name` | `game.name`; `game.id` is made from it (`My Game` -> `my-game`) |
| `start.program`, `start.args` | `[launch.windows]` (`.exe`) and `[launch.linux]` (the rest), `launch.args` |
| `prepare.program/args/label/done` | `[prepare]` with `progress = "none"` |
| `inputs[]` (`formats`, `dumps`) | `[[inputs]]` with `kinds`, `extensions`, `known` (size, crc32, sha256) |
| `config[0]` of format `ini` | `paths.config`; `config_style = "flat"` when no settings key names a section |
| `folders.saves/logs/mods/cache[0]` | `paths.saves/logs/mods/cache` (else the first folder in `saves`) |
| `settings[]` with `choices` | `[options]` rows, one category per `group`; `defaults` picks the row's default |
| `settings[]` with `slider` | a slider row, when `min`, `max`, `step` are whole numbers and `format` is `%.0f`, `%g`, `%d` or `%i` (each writes a whole number as plain digits) |
| `settings[].when` | `when`, when it names one key with one text value, that key is the only key another imported row (without a `when`) writes, and some of that row's choices write exactly that value |
| `repo` | `diagnostics.issues_url` only |
| `{install}` | `{game_dir}` |

`{data}` in that format is a folder the launcher hands to the game in the environment variable
`RECOMPLAUNCHER_DATA`. Recomp Hub does the same: an imported game gets
`{appdata}/RecompHub/game-data/<id>` (Linux: `{xdg_data}/recomp-hub/game-data/<id>`) as its
`{data}`, and `launch.env.RECOMPLAUNCHER_DATA = "{data}"`. Saves and settings of such a game
therefore live there, not where the game keeps them when started on its own. A game that should
share its files with direct starts needs a hand-written `recomp-hub.toml`.

**Left out, never guessed**, and listed in Diagnostics > Check installation ("Manifest"):

- rows with a `when` that is not one key of another row with a value it writes exactly (the
  format compares loosely: `1.0` is `1`, case is ignored), and sliders with a fractional range,
  another number format or none (the written form would be a guess);
- in a file with sections, rows whose keys name no section (and the other way round), rows
  whose choices set different keys, and rows that change a key another row already changes;
- `inputs[].check` (disc IDs: the game checks its own files when it prepares);
- `actions`, `system`, `exit_codes`, `groups`, `prepare.env`, `prepare.keeps_copy`,
  `config[].game_path`;
- updates (no `[updates]`): the game keeps its own updater.

Refused like a hand-written manifest: script programs (`.cmd`, `.sh`), paths outside the game's
folders, files over 256 KB, and any format other than 1.

To see what Recomp Hub makes of a file:
`cargo run -p hub-manifest --example import_check -- <path>/recomplauncher.json --toml`

## Versioning

Additions that older Recomp Hub versions can safely ignore still change the schema number,
because unknown keys are errors by design. A new Recomp Hub reads all older schemas.
