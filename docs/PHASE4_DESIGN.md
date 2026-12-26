# Phase 4 design: Recomp Options and online setup

Binding contract for Phase 4. Code that disagrees with this file is wrong, or this file is
updated first with the reason.

Both features follow decision D5 (docs/ARCHITECTURE.md): the game's own config file is the one
source of truth. Recomp Hub reads and writes the same keys the game's in-game menus use, in the
game's format, so the in-game menu and Recomp Hub never disagree, and the game works the same
without Recomp Hub. Nothing in Phase 4 runs a program, opens a port, changes the firewall or
talks to a server.

First target: the first real game (its source, read-only):

- Settings file (`Game.ini`) sections and keys: the game's settings reader and its table of
  written values. Booleans are read as `true`/`1`/`yes`/`on`; the game writes
  `true`/`false`.
- In-game "Options > Recomp Settings" (`runtime/host/recomp_options.h`): categories of rows,
  each a toggle or a list of choices, some marked "applies at the next start", plus "Reset to
  Defaults".
- `recomplauncher.json` in the repository already lists launcher-facing settings (window,
  resolution, aspect ratio, frame rate, vsync, anti-aliasing, depth of field, FPS counter,
  language) with labels, help and defaults. The adapter reuses that wording.
- Multiplayer (`docs/multiplayer-guide.md`, `runtime/net/config.cpp`): `[multiplayer]`
  `enabled`, `network` (`lan` | `steam`), `address` (`auto` or an IPv4 of this PC), `name`
  (online name: letters, digits, space, `_`, `-`, `.`, at most 15, trimmed), `steam_findable`.
  "auto" prefers a VPN adapter (names starting with tailscale/zerotier/radmin/hamachi/wireguard/
  wg0/ztn/zt, or addresses in 100.64.0.0/10, 26.0.0.0/8, 25.0.0.0/8), else the first LAN
  adapter; 169.254.x.x is skipped. Steam mode needs Steam running and signed in. LAN/VPN play
  needs the firewall to allow UDP 11000/11001/11004/11010 and TCP 11003 on the trusted
  network; the guide says not to disable the firewall or forward ports to the internet.
  While multiplayer is on the game runs at 30 FPS. Changes apply at the next start.
  The game also reads its own environment overrides; Recomp Hub does not use them
  (they would make the menu and the INI disagree).

## Manifest: `[options]` (Recomp Options)

```toml
[options]
format = "ini"              # only "ini" (same writer as graphics presets); requires paths.config
reset = true                # offer "Reset to defaults" per category (uses each row's default)

[[options.categories]]
id = "display"
label = "Display"
help = "..."

[[options.categories.rows]]
id = "frame_rate"            # [a-z0-9_], unique across all categories
label = "Frame rate limit"
help = "30 is the console's pacing. ..."   # at most 300 characters
restart = false              # true: "applies at the next start"
default = "60"               # the choice id used by Reset to defaults; optional
choices = [
  { id = "30", label = "30 (original)", set = { "display/frame_rate_limit" = "30" } },
  { id = "60", label = "60", set = { "display/frame_rate_limit" = "60" } },
]

[[options.categories.rows]]
id = "online_name"
label = "Online name"
kind = "text"                # "choice" (default) or "text"
key = "multiplayer/name"     # text rows only
max_length = 15
allowed = "letters digits space _ - ."   # text rows only: classes from a fixed vocabulary
```

Validation (`hub-manifest`, tests in `tests.rs`):

- `format = "ini"` and `paths.config` required. Keys are `section/key` with the same rules and
  value checks as graphics presets (`check_config_values`: no `;`, `#`, newline, `[`, `]` in
  values; section and key `[A-Za-z0-9_.-]`).
- Every row has 2-32 choices (choice rows) with unique ids and labels; every choice's `set`
  is non-empty; all choices of one row set the **same set of keys** (otherwise "which choice is
  active" is undefined).
- `default`, when present, names one of the row's choices.
- Text rows: `key` required, no `choices`, `max_length` 1-64, `allowed` only from
  `letters`, `digits`, `space`, and single printable ASCII punctuation characters other than
  `;`, `#`, `[`, `]`, `=`, `"`, `\`; never newline or control characters.
- A key may appear in at most one row (two rows writing one key would fight). A key may also be
  used by graphics presets, by `safe_mode.config` and by `mods.kinds[].switch`; that is allowed
  and the screens show the shared state.
- Category and row ids unique; at most 16 categories, 64 rows in total; labels 1-60 characters.

## Manifest: `[online]` (online setup)

```toml
[online]
label = "Multiplayer"
description = "System Link over your LAN, a private VPN, or Steam. Experimental."
enabled_key = "multiplayer/enabled"     # boolean key; on/off values below
on = "true"
off = "false"
restart = true
note = "While multiplayer is on, the game runs at 30 FPS for everyone."
guide_url = "https://github.com/example/my-game/blob/main/docs/multiplayer-guide.md"
report_url = "https://github.com/example/my-game/issues/new?template=multiplayer.yml"

[online.network]                         # optional: how players find each other
key = "multiplayer/network"
[[online.network.choices]]
id = "lan"
value = "lan"
label = "LAN or VPN"
help = "Players in the same house, or connected through a private VPN such as Tailscale, ZeroTier or Radmin VPN."
needs = ["firewall"]                     # checks from a fixed list: "firewall", "steam"
[[online.network.choices]]
id = "steam"
value = "steam"
label = "Steam"
help = "Steam must be running and signed in. No VPN and no open ports are needed."
needs = ["steam"]

[online.address]                         # optional: which of this PC's addresses to use
key = "multiplayer/address"
automatic = "auto"                       # the value meaning "let the game choose"
vpn_names = ["tailscale", "zerotier", "radmin", "hamachi", "wireguard", "wg0", "ztn", "zt"]
vpn_ranges = ["100.64.0.0/10", "26.0.0.0/8", "25.0.0.0/8"]

[online.name]                            # optional: the player's online name
key = "multiplayer/name"
max_length = 15
allowed = "letters digits space _ - ."

[[online.ports]]                         # shown as firewall guidance; never opened by Recomp Hub
protocol = "udp"
ports = [11000, 11001, 11004, 11010]
[[online.ports]]
protocol = "tcp"
ports = [11003]

[[online.extra]]                         # optional extra boolean switches of this page
key = "multiplayer/steam_findable"
label = "Players who know my friend code can find me"
on = "true"
off = "false"
only_for = "steam"                       # shown only when this network choice is selected
```

Validation: keys as for options; `guide_url`/`report_url` https only (same rule as
diagnostics.issues_url); `vpn_names` lower-case `[a-z0-9_-]`, 1-32 each, at most 32;
`vpn_ranges` valid IPv4 CIDR; ports 1-65535, protocol `udp`|`tcp`; `needs` from the fixed list;
`only_for` names a network choice; `on` != `off`. `features.multiplayer = true` requires
`[online]`. No field names a server, a program or a command.

## Behaviour (`hub-core`: `options.rs`, `online.rs`, `net.rs`)

### Reading state

- A choice row's current choice is the first choice whose every `set` key has exactly that
  value in the config, read with `hub_core::ini::read` (the strict reader: a key the file
  holds ambiguously is shown as "Cannot be read safely: <reason>" and the row offers no
  writes). Values compare exactly, except that for keys whose choice values are all boolean
  words, the lower-case words `true/1/yes/on` are equal and `false/0/no/off` are equal
  (`hub_core::ini::classic_bool`). No match: "Custom (`<value>`)", showing the raw values; the row still
  offers every choice. A missing key: the row's default is shown as "(default)" if it has one,
  else "Not set".
- Text rows show the raw value (control characters removed).
- Graphics presets reuse the same matching (fixes the earlier preset matcher if it differs).
- When Safe Mode holds a key (a pending `hub_core::safe_mode` restore), the row shows the
  player's own value that Safe Mode will put back, marked "held by Safe Mode".

### Writing

- Through `hub_core::ini` (the same writer as graphics presets and the mods switch): only the
  keys of the chosen choice change, all other bytes stay; the file is read back and the row
  re-read; success is shown only when the read-back matches.
- Refused while the game is running (the game rewrites its INI on exit and on menu changes).
- While a Safe Mode restore is pending for a key, writing that key is refused with the reason
  ("Safe Mode is holding this setting; it is restored when that game run ends") — the
  restore would otherwise overwrite the player's new choice or put back a stale one.
- Text rows: the value is cleaned exactly like the game's `cleanName` (allowed classes only,
  cut at `max_length`, trimmed); the screen shows the cleaned value before saving and saves
  that.
- Reset to defaults (per category): confirm step listing the rows that will change; writes
  each row's default choice in one INI write; rows without a default are left alone.
- `restart = true` rows: after a change, "Applies at the next start" (and nothing else claims
  it took effect).

### Online setup

- **This PC's addresses** (`hub_core::net::adapters()`): IPv4 addresses of up interfaces
  (Windows `GetAdaptersAddresses`, Unix `getifaddrs`), skipping loopback and 169.254/16; each
  with its adapter name and a VPN flag from the manifest's `vpn_names`/`vpn_ranges` (game
  rule: a name starts with an entry, or contains an entry longer than 3 characters). Read-only;
  no traffic is sent. The address row offers "Automatic (`<what the game would pick>`)" plus
  each address; an address in the config that this PC no longer has is shown as
  "`<addr>` (not on this PC now)" and kept unless the player changes it.
- **Checks** (`needs`), read-only, shown as notes, never blocking a save:
  - `steam`: whether a Steam client process is running (Windows: process name `steam.exe`;
    Linux: a process whose `/proc/<pid>/comm` is `steam`; only on Unix systems without `/proc`,
    the `~/.steam/steam.pid` file naming a live process of this user; see "Settled").
    It cannot tell whether the player is signed in; the note says so.
  - `firewall`: the ports from `[[online.ports]]` and the program name, as guidance text
    ("allow <program> on your private network for UDP ... and TCP ..."), with the
    guide's warning not to disable the firewall or forward ports. Recomp Hub does not read or
    change firewall rules in Phase 4 (changing them needs administrator rights and is a
    security setting the player should make themselves).
- The page shows `note`, the guide link and the report link (opened in the system browser
  only when the player presses them).
- Privacy: addresses and names are never sent anywhere; the diagnostics redactor removes
  IPv4/IPv6 addresses and the player's online names from reports and ZIPs (see "Settled").

## UI

- Settings > **Recomp Options** (when `[options]` exists): one page per category; each row a
  HubButton showing label and current value; activating a choice row opens the list of
  choices (controller: up/down + A; Back cancels); text rows open an on-screen text field
  (keyboard; on Steam Deck the Steam keyboard). Help text of the focused row at the bottom.
  "Reset to defaults" at the end of each category (confirm step).
- Settings > **Multiplayer** (when `features.multiplayer` and `[online]`): on/off, network
  choice with its help and check notes, address choice, online name, extra switches, firewall
  guidance, note, guide and report links, and "Applies at the next start" after a change.
- Both pages refuse writes while the game is running and say why; both re-read the config
  when shown and after every write.

## Linux AppImage config location (Phase 1 gap, fixed here)

The first target keeps `Game.ini` (and `mods/`) next to the executable, except when it runs as an
AppImage (or under its own data-folder override, which Recomp Hub does not set), where they live in
its data folder. The manifest gains a narrow, data-only rule:

```toml
[paths]
config = "{game_dir}/Game.ini"
config_appimage = "{data}/Game.ini"   # used when the chosen Linux program ends in .AppImage
mods = "{game_dir}/mods"
mods_appimage = "{data}/mods"
```

`GameContext::config_path()` / `mods_path()` pick the `_appimage` form when the program that
would be launched on this system is a file whose name ends in `.AppImage` (case-insensitive).
Validation: same rules as `config`/`mods`; only allowed together with them.

## Safe Mode on the strict INI rules

`hub_core::safe_mode` still has its own looser INI editor. It moves onto `hub_core::ini::Doc`
and `ini::write_atomic`: no BOM stripping, exact section and key matching, refusal (before the
restore file is written) when the file is ambiguous for a key, byte-exact restore.

## Test game

The test game gains a `[multiplayer]` section reader and writes `<data>/options-seen.txt`
with the values it read for every key the example manifest's options and online sections use,
so end-to-end tests prove the game sees what Recomp Hub wrote.

## Settled during implementation

Decisions the contract above left open, or changed with a reason:

- **Validation (stricter than listed above).** The value rule (`check_config_values`) also
  refuses values that start or end with a space (the INI writer trims, so they would never read
  back the same) or are longer than 200 bytes; this applies to graphics presets and
  `safe_mode.config` too. An `[options]` row and `[online]` may not write the same key. Also
  refused: `[options]` without categories or a category without rows; two choices of a row
  setting equal values (boolean words of the same meaning count as equal); `default`/`choices`
  on text rows and `key`/`max_length`/`allowed` on choice rows; `[online]` without
  `paths.config`; network with fewer than 2 or more than 16 choices; a `firewall` need without
  `[[online.ports]]`; `address.automatic` that is itself an IPv4 address; more than 8 extras,
  16 port rules or 32 ports per rule; `on`/`off` equal ignoring ASCII case or boolean meaning;
  `paths.*_appimage` when no `launch.linux` program ends in `.AppImage`. VPN ranges are strict
  CIDR (no leading zeros, prefix 1-32, no host bits). Choice ids and network choice ids use the
  general identifier rule `[a-z0-9_-]` (ids such as `16_9`, `4k`).
- **`paths.mods`** (and `mods_appimage`) must start with `{game_dir}` or `{data}`, or lie inside
  `paths.portable_data` (Phase 3 follow-up).
- **Row states.** A row whose keys are all missing and that has a default shows
  "`<label>` (default)" and counts as already at its default: Reset to defaults does not write
  it (no "60 (default) -> 60" lines). With `[options].reset = false`, the reset preview is empty
  and nothing is written. Text rows ignore `default` and are never part of a reset. Picking the
  choice that is already set writes nothing.
- **Read-back failures** are `IniError::NotVerified` (key: the row id or `section/key`, found:
  the state read back); there is no separate options error for it.
- **Created files** start with a comment line naming Recomp Hub (options: "; `<game>` settings,
  created by Recomp Hub." plus how to get the game's full defaults; online: the mods-switch
  header).
- **Safe Mode holds.** `SafeModeHold::load` uses `safe_mode::held_keys`. When a restore is
  pending but its file cannot be read, every key counts as held (`SafeModeHold::unreadable`):
  writes are refused and rows show the file's current values. hub-mods' switch check uses the
  same rule (it used to match keys ignoring case; now exact, like everything else). The app
  loads the hold again before every write.
- **Safe Mode on the strict rules** additionally: `apply` refuses, before writing anything, a
  file that its own restore could not give back byte for byte (the known case: a file ending
  with an empty header of the section Safe Mode adds a key to). `restore` leaves alone, and
  reports as kept, a key that has become ambiguous during the run. The safe-value comparison
  after the run is exact (`OFF` is not `off`).
- **AppImage locations.** `runs_appimage()` uses the launch program lookup
  (`launch::find_program`), so an AppImage that is not executable yet counts as "not found" and
  the normal locations are used. Shader-cache clearing protects both the normal and the AppImage
  folders, and the updater preserves both forms, whichever is chosen now. The Mods screen,
  mod switches, diagnostics (check, report, settings backup) and graphics presets all go
  through `GameContext::config_path()` / `mods_path()`.
- **Online.** The address row compares the manifest's `automatic` value exactly (the game also
  treats empty or `AUTO` as automatic; those show as Custom, per D5 and game-agnostic code).
  Check notes are made only for the current network choice; with Not set or Custom there are
  none, and `only_for` extras are hidden. The firewall text names the program found by
  `launch::find_program`, else the first candidate's file name, else the game's name.
  `steam_running()` stays `bool`: a failed process listing reads as "not running" (the note
  says Recomp Hub cannot tell whether the player is signed in either way). On Linux (where
  `/proc` can be listed) only a process whose `/proc/<pid>/comm` is `steam` counts; a stale
  `~/.steam/steam.pid` whose pid was reused, or one naming pid 1, used to make "Steam is
  running" up. The pid file is used only on Unix systems without `/proc`, read only if it is a
  regular file of at most 32 bytes (`comm` at most 64), and its pid is alive only when
  `kill(pid, 0)` succeeds (EPERM: another user's process, not running); no signal is sent.
  "Automatic" is decided on the game's own address list (`net::game_list`: only 169.254 is
  skipped, as the game does), so "Automatic (`<addr>`)" names what the game binds; the choices
  offered are that list without loopback and 0.0.0.0 (`net::usable`). "On this PC" is checked
  against the game's list.
- **Privacy in diagnostics.** Reports and ZIPs hide the player's online names as `<name>`
  (`Redactor::for_game`, called by `report::build` and `bundle::write`). Sources
  (`online::names_to_hide`): the online name key's values in the settings file under any case
  and section (also cut at an inline `;`/`#`), the name a pending Safe Mode restore puts back,
  and the user names, each also cleaned by the name rule. Names are hidden as whole words,
  ignoring ASCII case; names shorter than 3 characters, generic names and placeholder words
  (`user`, `name`, `ip`, `email`, `hidden`) are skipped. An IPv6 address of eight digit-only
  groups is redacted too. Adapter names in the game's log are not redacted (see STATUS.md).
- **Writes that change nothing.** `options::choose` writes nothing when the row already reads
  as that choice (including equal boolean words: `vsync = yes` stays `yes` when "On" is
  picked). Saving a text that, once cleaned, equals what the file holds writes nothing.
- **Damaged Safe Mode record.** `safe_mode::restore` moves an unreadable
  `safe-mode-restore.json` aside to `.json.damaged` and returns an `InvalidData` error naming
  it (it used to return "nothing kept", and the app said the settings were restored). The app
  shows the error once and promises a retry only when the restore file is still pending.
- **Screens, refined.** Confirming Reset to defaults reads the list again; if it changed since
  it was shown, the new list is shown to confirm instead of being written. Values from the
  settings file (Custom, switches, address, text rows' file values) are shown with control
  characters removed and cut at 64 characters with "…". With an unreadable Safe Mode record,
  rows say Recomp Hub cannot read Safe Mode's record and show what the file holds now (never
  "this is your own setting"). Disabled rows ignore presses. A page left open while a mod
  change, update, rollback or repair finishes is read again. An internal error reading options
  shows the error and no rows. Text field: Escape/Up/Down are handled in the TextInput's own
  `key-pressed` (Slint's TextInput takes Up/Down before a parent FocusScope sees them).
- **Manifest trust, stricter.** When anything writes into it, `paths.config` /
  `config_appimage` must be an `.ini` or `.cfg` file whose name does not start with `.`; always
  a file (not a base folder), no Windows device or 8.3 short names, never in Recomp Hub's own
  data (trailing dots and spaces ignored, as Windows does). Sections and keys written into
  `paths.config` may not differ only by ASCII case anywhere in the manifest. Written values are
  ASCII. Links: printable ASCII, no backslash, host starting with a letter or digit, optional
  port 1-65535. Displayed texts refuse direction override and isolate characters.
  `paths.data.*` / `portable_data` may not be a bare user folder. Caps: 32 keys per preset,
  choice or `safe_mode.config`; 32 presets; 32 links; 256 KiB per manifest. Details in
  MANIFEST.md.
- **UI.** One generic page screen serves both Recomp Options and Multiplayer, plus a shared
  choice list, text field and confirm step. Rows that cannot be read safely or that Safe Mode
  holds are disabled, with the reason as a note under the row. The network, address and name
  rows use fixed, game-neutral labels ("How players connect", "This PC's address", "Online
  name"). Writes run on the UI thread (single small INI writes) inside `catch_unwind`.
- **Test game.** `options-seen.txt` lists every key of `[display]`, `[graphics]` and
  `[multiplayer]`; it is not written (an old one is removed) when `TestGame.ini` is missing.
  The test game reads its config only next to the executable, so the AppImage location is
  tested as path selection (and, on Linux, as the file Recomp Hub writes), not through the game.
- **First target's manifest.** Categories Display, Graphics, Audio, Controls, Game are the adapter's
  own grouping (only part of its options source was available). Every value is one the
  game writes back unchanged (checked against `saveSettings()`), and every default equals a new
  `Game.ini` at settings revision 2. Stepped rows (volume 10%, vibration and sharpening 25%)
  show other values as Custom. `restart = true` only on rows the game documents as applying at
  the next start. Everything that writes `graphics/depth_of_field` (the four presets and both
  choices of the depth-of-field row) also writes `game/settings_revision = 2`: the game turns
  depth of field off once in a file without revision 2 (`instance()`), and the first setup does
  not create `Game.ini`, so "On" in a file Recomp Hub created would be lost at the first
  start. A file from before game v0.4.3 (revision < 2) therefore shows that row as Custom. If the
  game's settings revision changes, the adapter must change with it.

## Out of scope for Phase 4

- Changing firewall rules, port forwarding, UPnP.
- Any matchmaking, relay, account or presence service, and the game's own environment
  overrides.
- Reading or showing the game's friend code or `identity.key` (a secret of the player's).
- Free numeric sliders (rows are choices or validated text only).
