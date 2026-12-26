# Phase 3 design: mod manager

Binding contract for Phase 3. Code that disagrees with this file is wrong, or this file is
updated first with the reason.

The mod manager does not invent a mod system. A game that supports mods already decides where
they go and how they are switched on. The manifest describes that, as data, and Recomp Hub
offers the same operations with a controller-friendly screen. The game stays the authority:
everything Recomp Hub writes is in the game's own format, in the game's own files, and the game
still works the same when Recomp Hub is not used.

First target: the first real game (its modding guide and mod manager source, read-only). Its contract, as found:

- `mods/files/<name>/` is a file mod folder laid out like the disc; `mods/files/<name>.zip` is a
  mod as downloaded (the game installs it into `mods/cache/<name>/` at its next start, and
  deletes that cache when the zip is gone).
- `mods/mods.ini` holds the choices: `[<mod name>]` (folder name, or zip name without `.zip`),
  `enabled = true|false`, and `part <root>|<group> = true|false` lines that only the game can
  compute (they need the player's disc). A mod with no section is on. The game reads the file
  once per run, writes it whole when the player changes a switch in Esc > Mods, and keeps its
  sections sorted by name.
- Mods apply in alphabetical order of their names (zips and folders together); for a file two
  mods replace, the later name wins. "Alphabetical" is `std::sort` of `std::string`: byte order,
  case-sensitive (`Zeta` before `alpha`).
- `mods/textures/` holds texture packs (any sub-folders, `.dds` files). The game has no per-pack
  switch, only `[mods] texture_packs` in its settings file for all of them.
- `[mods] file_mods` in the settings file switches all file mods off or on.
- The game logs `[mods] <name>: N files` and `[mods] <name>.zip: not installed: <reason>`.

## Manifest: `[mods]`

`features.mods = true` requires `paths.mods` and a `[mods]` section with at least one kind.

```toml
[mods]
# Lines of the game's log that report on mods start with this text (shown on the Mods screen).
log_prefix = "[mods] "

[[mods.kinds]]
id = "files"                 # [a-z0-9_-], unique
label = "File mods"
description = "Replace game files. Applied in alphabetical order: for a file two mods change, the later name wins."
folder = "files"             # below paths.mods; plain relative path, no templates, no "..", not empty
entries = ["folder", "zip"]  # what one mod is: "folder", "zip", "file" (a single file)
extensions = []              # for entries = "file": accepted extensions (".dds"); required then
order = "alphabetical"       # "alphabetical" (later name wins) or "none"
conflicts = true             # report files several enabled folder mods both contain
switch = "mods/file_mods"    # optional: a config key ("section/key") that turns the whole kind off
toggle = "ini"               # "ini", "move" or "none" (see below)
ini = { file = "mods.ini", key = "enabled", on = "true", off = "false" }  # toggle = "ini" only
skip = []                    # entry names in `folder` that are not mods (case-insensitive)

[[mods.kinds]]
id = "textures"
label = "Texture packs"
folder = "textures"
entries = ["folder", "file"]
extensions = [".dds"]
order = "none"
conflicts = false
switch = "mods/texture_packs"
toggle = "move"
```

Validation (`hub-manifest`, with tests in `tests.rs`):

- `folder`: relative, no template, no `..`, no leading `/` or drive, no empty part. Two kinds may
  not use the same folder, and one kind's folder may not lie inside another's.
- `ini.file`: a plain relative path below `paths.mods`, no template, ending in `.ini`.
  `ini.key`, `on`, `off`: non-empty, no `=`, `[`, `]`, `;`, `#`, newline, no leading or trailing
  space; `on` differs from `off` (compared ignoring ASCII case).
- `switch`: `section/key` like graphics presets, and requires `paths.config`.
- `extensions`: each starts with `.`, 2-16 characters, `[a-z0-9.]`; `entries` containing
  `"file"` requires at least one. Executable and script extensions (`.exe`, `.dll`, `.so`,
  `.sh`, `.bat`, `.cmd`, `.ps1`, `.com`, `.scr`, `.msi`, `.appimage`, `.py`, `.js`, `.vbs`,
  `.lnk`, `.desktop`) are refused: the launcher never installs a program as a "mod".
- `entries`: non-empty, no duplicates. `toggle = "ini"` requires `ini`; `ini` without
  `toggle = "ini"` is an error.
- `skip`: plain names (no separators).
- No field runs a command. There is no download URL: mods are added from files the player
  already has (see "Out of scope").

## What a mod is (`crates/hub-mods`)

Listing `<paths.mods>/<kind.folder>` (not recursive at the top level):

- a folder (when `entries` has `"folder"`): one mod, named by the folder;
- a `.zip` file (when `entries` has `"zip"`): one mod, named by the file name without `.zip`;
- a file with an accepted extension (when `entries` has `"file"`): one mod, named by the file
  name with its extension.

Ignored and never touched: names in `skip`, names starting with `.`, links/junctions (reported
as "skipped: link", never followed), other files. Names are shown as the game sees them.
`Mod { kind, name, source: Folder|Zip|File, path, size, files, modified, enabled, state }`.
`size`/`files` are counted with limits (100k entries, depth 32) and without following links.

Enabled state:

- `toggle = "ini"`: from the ini file, parsed the way the game parses it: trailing `\r` and
  spaces are trimmed; lines starting with `#` or `;` are comments; `[x]` starts section `x`;
  a key line is split at the **last** `" = "`. Section `[<name>]`, key `ini.key`: a missing file,
  section or key means **on**; otherwise on exactly when the value equals `ini.on` ignoring
  ASCII case, off for any other value (the first target reads only `true` as on).
- `toggle = "move"`: a mod is off when it sits in the disabled store (below) instead of the
  kind's folder. Both places are listed; the same name in both is a conflict shown to the player
  ("in both places"), and neither is moved until they pick which one to keep.
- `toggle = "none"`: always on (the kind's `switch` is the only control).

## Operations and their safety rules

1. **Not while the game runs.** Every write is refused while Recomp Hub's game process is
   running (the game owns `mods.ini` then and would overwrite it on its next change).
2. **Writing the ini file.** Only the one line (or section) for that mod changes:
   - existing `[name]` with the key: the value after the last `" = "` is replaced; everything
     else on that line and every other line keeps its bytes (part lines, comments, other
     sections, line endings, unknown keys);
   - existing `[name]` without the key: `key = value` is inserted right after the header;
   - no `[name]`: `\n[name]\nkey = value\n` is appended (the game re-sorts on its next save);
   - names containing `]`, newline, or control characters are refused (cannot be a section);
   - written to `<file>.recomp-hub-tmp`, flushed, then renamed over; the first time Recomp Hub
     changes the file a copy is kept as `<file>.recomp-hub-backup` (never overwritten later);
   - after writing, the file is read back and parsed; the operation reports success only when
     the parsed state equals the requested state (rule: never show unchecked success).
   - Recomp Hub never deletes sections: turning a mod on writes `key = on`.
3. **Master switch** (`switch`): written through the existing INI writer (`hub_core::ini`), same
   read-back rule, and the screen shows when Safe Mode currently holds it (pending restore).
4. **Adding a mod** (from the in-app file browser; controller-usable):
   - accepted: a `.zip` when `entries` has `"zip"`; a folder when `"folder"`; a file with an
     accepted extension when `"file"`. Anything else is refused with the reason.
   - zips are checked before copying, without extracting: opens as a zip; not encrypted; at most
     100k entries; total uncompressed size at most 16 GiB; every entry name passes
     `hub_update::archive::check_name` (no absolute paths, `..`, drive letters, device names,
     backslashes, control characters); no entry is a link. The game unpacks the zip itself,
     but a zip that fails these checks is refused so no tool is ever handed a hostile one.
     The game's own limits (no ZIP64, stored/deflate only) are shown as warnings, not refusals,
     when the manifest's kind is "zip" (other games may accept more).
   - folders are copied recursively: regular files and folders only (links are refused, not
     followed), same count/size limits, names checked like zip entries, and a folder that
     contains an executable or script (extensions above, or a file starting with `MZ` or
     `\x7fELF`) is refused for every kind. The source is never modified.
   - the copy goes to `<folder>/.recomp-hub-adding-<name>` first, is checked (file count and
     total size equal the source; zips also hash-equal), then renamed to its final name.
   - the source must not lie inside the kind's folder or the mods folder itself.
   - if a mod with the same name (ignoring case) exists: the player chooses Replace or Cancel.
     Replace first moves the old one to the removed store (rule 5), then installs the new one;
     its enabled state in the ini file is kept as it was.
   - free space is checked first (size + 64 MiB).
5. **Removing a mod** never deletes it. It is moved to the removed store
   `<hub data>/games/<id>/mods/removed/<unix time>-<kind>-<name>` with a `removed.json`
   (`kind`, `name`, `source`, `from`, `removed_unix`, `files`, `size`). Same volume: rename. Other
   volume: copy, compare count and size, then delete the original (deletion only after the copy
   was checked). The ini section is left as is (harmless, and restoring finds it again).
   The Mods screen lists removed mods with **Put back** (refused if a mod of that name now
   exists) and **Delete for good** (a confirmation that names the mod and says it cannot be
   undone; the only permanent delete in Phase 3).
6. **Turning a `move` mod off/on** moves it between the kind's folder and the disabled store
   `<hub data>/games/<id>/mods/disabled/<kind>/<name>`, with the same same-volume/copy rules.
7. **Paths.** Every path the module writes is checked to lie inside the kind's folder, the mods
   folder or the hub's own store (lexically and after resolving links); anything else is an
   error. Names are checked with the same rules as zip entries, plus: not `.`/`..`, at most 200
   bytes, no trailing dot or space (Windows).
8. **Recovery.** Each move/copy writes `<hub data>/games/<id>/mods/journal.json` first
   (`op`, `from`, `to`, `stage`); `hub_mods::recover` at start-up finishes or undoes an
   interrupted operation (a half-copied `.recomp-hub-adding-*` folder is moved to the removed
   store, not deleted).
9. **Nothing else.** No mod is extracted, merged or patched by Recomp Hub. No game file outside
   `paths.mods` and the config key in `switch` is touched. Nothing is downloaded.

## Conflicts and order

For kinds with `conflicts = true` and `order = "alphabetical"`: among enabled **folder** mods,
files with the same relative path (compared ignoring case, `/` separators) are conflicts; the
mod whose name sorts later in the game's order wins. The game's order is the byte order of the
UTF-8 names (case-sensitive, `hub_mods::conflicts::game_order`). This file first said "ASCII
case-insensitive"; the first target's code sorts by bytes, and any other order would name the wrong
winner. A game that sorts differently needs a new `order` value. The screen shows,
per mod, "N files also changed by <other>" and who wins. Zip contents are matched to game files
by the game itself (it needs the disc), so zip mods show "checked by the game" instead, plus the
last run's log lines for them.

## Last run's report

When `[mods].log_prefix` is set and `diagnostics.logs`/`paths.logs` name the game's log, the
Mods screen shows the lines of the newest game log that start with the prefix (at most 200,
plain text, control characters removed), under "What the game loaded last time". A mod named in
a `not installed` line is marked with that reason. If the log is older than the newest change
made on the Mods screen, the list says so ("changes apply at the next start").

## UI

Settings > **Mods** (shown only when `features.mods`). One section per kind:

- the kind's switch (if any) at the top, with its state read from the config file;
- the list: name, source (folder/zip/file), size, on/off switch, conflict note, game report note;
- **Add mod** (file browser filtered to what the kind accepts), **Open folder**, per mod
  **Remove** (confirm step naming the mod);
- a "Removed mods" section with Put back / Delete for good;
- "Parts of a mod are switched in the game (Esc > Mods)" when the ini section has lines other
  than the key Recomp Hub manages (the count of such lines is shown, never their meaning).

All controls are HubButtons in the focus chain; every action shows the checked result or the
error text; nothing is decorative.

## Test game

`tools/test-game` gains the same mod contract (so end-to-end tests check what a game reads, not
what Recomp Hub thinks it wrote): on start it reads `<data>/mods/mods.ini` and
`<data>/mods/files/*` (folders and zips by name, in byte order like the game), and writes
`<data>/mods-loaded.txt` with one line per enabled mod (`name\tfolder|zip\tfiles`) and
`[mods] <name>: N files` (zips: `<name>.zip: N files`), `[mods] <name>: off` and
`[mods] <name>.zip: not installed: <reason>` lines to `<data>/logs/test-game.log` (its own
folder, so the report never picks `mods-loaded.txt` as the log). `[mods] file_mods` in
`TestGame.ini` next to the executable switches all file mods off (the manifest's
`switch = "mods/file_mods"`). `tests/mods_end_to_end.rs` drives `hub_mods` and then runs the test
game.

## Settled during implementation

Details the text above left open, or changed with the reason given:

- **Validation** has extra refusals for cases this file left undefined (`paths.mods` must be a
  sub-folder, `conflicts` needs `alphabetical` and folder entries, at most 16 kinds, length
  limits, Windows-unsafe folder parts, `ini.file` not inside a kind folder, and more); the full
  list is in [MANIFEST.md](MANIFEST.md) "`[mods]`". The refused extensions are
  `hub_manifest::MOD_REFUSED_EXTENSIONS` (the list above plus other script types), and the
  folder/zip check of `hub-mods` uses the same list.
- **Ini reading** follows the game exactly, also where that is surprising: a UTF-8 BOM is not
  stripped (the game does not strip it), section names match case-sensitively, and a later key
  line wins, also across repeated sections. Section names are refused only when empty or holding
  `]` or a control character. Values written must themselves pass the manifest's `on`/`off`
  rules.
- **Master switch**: read as on when missing or exactly `true`/`1`/`yes`/`on` (lower case, as
  the game's `parseBool` compares; `TRUE` is off, superseding "ignoring case" here earlier);
  written as `true`/`false` (a missing config file is created with a one-line comment header).
  While Safe Mode holds the key, `set_switch` refuses. Reading and writing follow the strict INI
  rule below.
- **Adding**: zips whose entries have a program or script extension are refused (as folders
  are). ZIP64 is detected the way the game's reader does it, so a small zip with ZIP64 size
  fields gets the warning. The source may also not lie inside Recomp Hub's store, nor contain the
  kind or mods folder. With Replace the new copy is made and checked first; only then does the
  old mod go to the removed store and the new one take its name (a failed copy never removes the
  old mod). A copy that fails or is cancelled while running (original untouched) is deleted: it is
  Recomp Hub's own incomplete duplicate. Only copies interrupted by a crash go to the removed
  store through `recover`.
- **Removed store**: the entry keeps the mod's on-disk file name,
  `removed/<unix>-<kind>-<name>/<file>` (`Foo.zip` for zip mod `Foo`), so it can be put back
  exactly. Characters other than letters, digits and `-_. ()` become `_` in the id; a taken id
  gets `-2`, `-3`. `removed.json` `files` counts files on disk (a zip is one file). A move-kind
  mod removed from the disabled store goes back there on Put back, so it stays off.
- **Moves across volumes** copy to a hidden `.recomp-hub-adding-<file>` next to the target, check
  it, rename it into place, and only then delete the original. Tests force this path with
  `ops::simulate_cross_volume`.
- **Report**: besides `diagnostics.logs` / `paths.logs`, the newest of them and Recomp Hub's own
  capture `<hub_game_dir>/logs/last-run.log` is read (some games write their own log only when its
  output is not redirected). Inside a log folder only files with a `.log`/`.txt` name part
  count. Not-installed marks apply only to mods in the active place.
- **UI**: the parts note is game-agnostic ("Parts of this mod are switched in the game's own mod
  menu (N settings there)"). Remove, Keep this one, Replace and Delete for good each open a
  confirm view naming the mod, with Cancel focused. Removed mods are grouped per kind, plus a
  group for removed mods whose kind the manifest no longer has (Delete for good only). A running
  mod change blocks Play, update install, rollback and repairs. `ops::recover` runs at start-up
  before the Safe Mode restore.

### Settled in review

- **Names Recomp Hub reserves.** `removed.json` and any `removed.json.<anything>` (compared
  ignoring ASCII case) are refused as a mod name on add, and an existing entry with such a name is
  never moved (remove, switch, Put back): it would land next to, or over, a removed entry's
  record. Names starting with `.` are never mods (rule 7), so Recomp Hub's own temporary files
  are hidden names: `removed.json` and `journal.json` are written through `.<file>.tmp`, then
  renamed; an added or cross-volume copy is first `.recomp-hub-adding-<file>`. A removed entry
  ignores hidden names when it looks for its mod.
- **Existing names ending in a dot or space** (made by another system, or a tool using `\\?\`
  paths) are refused for every move on Windows (remove, switch, Put back): Windows would open
  `Foo.` as `Foo` and move another mod. They are listed and must be renamed first. New mods with
  such names are refused on every system (rule 7).
- **Removed ids** keep at most 120 bytes of the mod name (cut at a character boundary, trailing
  dots and spaces dropped), so `<unix>-<kind>-<name>-<n>` stays below the 255-byte name limit;
  the entry keeps the full name inside.
- **Put back and Delete for good** take the id exactly as `list_removed` lists it: one entry
  directly below `removed/`, compared byte for byte with the folder's names. Ids that are empty,
  hidden, end in a dot or space, or contain `/ \ : ~` or control characters are "not found"
  (Windows would open them as another folder).
- **Skip names on add.** A source whose name the kind would not list as a mod (a `skip` name, a
  hidden name, or the wrong type for the kind) is refused: the copy would sit in the game's folder
  without being shown.
- **Add re-checks its copy.** After copying, the copy (in the hidden staging name) is checked
  again in full: folders by the whole folder check with the same file count and size, files by
  the file check, zips by the whole zip check and the same SHA-256. A source that changed between
  the check and the copy is refused and its copy deleted; nothing is added.
- **Recovery sweep of removed entries.** Besides the journal and the kinds' folders, `recover`
  looks in every removed entry for a `.recomp-hub-adding-*` copy (a move into the store that
  stopped before the copy took its name) and lists it as its own removed entry (never deleted).
  An entry left holding only its `removed.json` is Recomp Hub's own record and is removed.
- **Ctrl+Z in `mods.ini` (Windows).** The game reads `mods.ini` through its C runtime in text
  mode, which stops at the first Ctrl+Z byte (0x1A). On Windows Recomp Hub reads only the part
  before it, writes changes there (an appended section goes right before the Ctrl+Z), and keeps
  the bytes from the Ctrl+Z on unchanged. On other systems it is an ordinary byte.
- **Manifest trust** (`hub-manifest`, full list in [MANIFEST.md](MANIFEST.md)):
  - `paths.mods` is a known folder followed by a plain relative path (the `folder` rules), never
    a base folder itself, also not in disguise (`{data}/.`, `{game_dir}/ `).
  - Every part of `paths.mods`, `folder` and `ini.file` is refused when Windows would open it as
    something else: a device name (`CON`, `NUL`, `COM1`, `COM¹`, with or without extension), an
    8.3 short name (`~` followed by a digit), or `< > " | ? *`.
  - Folder names are compared with a Unicode case fold (upper- then lower-case of every
    character, so `ı`/`ſ` match `I`/`S` as Windows does), for the overlap rules and Recomp Hub's
    own folder names. Over-folding only refuses more.
  - `paths.mods` may not be, contain or lie inside `paths.saves` or `paths.cache`; no data folder
    (`paths.data.*`, `paths.portable_data`) and no launch program may lie inside it; and
    `paths.config`, `paths.logs` and `launch.working_directory` may not lie inside a kind's
    folder. Compared for each data folder `{data}` can be; folders from different bases cannot
    be compared here and are checked again on disk.
  - Neither `paths.mods` nor a kind's `folder` may have a part named like Recomp Hub's own folders
    (`RecompHub`, `recomp-hub-data`, `.recomp-hub`, folded).
  - `ini.key`, `ini.on`, `ini.off` are printable ASCII only (the game compares bytes; a
    look-alike letter would read as on in Recomp Hub and off in the game).
  - Refused extensions are `hub_manifest::MOD_REFUSED_EXTENSIONS`, also as the last part of a
    longer extension; `hub-mods` uses the same list for folder and zip contents.
- **Strict INI rule** (`hub_core::ini`, used for the master switch, graphics presets and Safe
  Mode). The settings file is read the way the simplest reader does: lines end at `\n`; spaces,
  tabs and `\r` around a line, key or value are trimmed; a trimmed line starting with `;` or `#`
  is a comment and there are no inline comments; `[name]` matches exactly (no case folding, no
  trimming inside the brackets); a BOM is not stripped; a key line is split at the first `=` and
  the key matches exactly; the last occurrence wins, also across repeated sections. On/off values
  are exact words only (the manifest's `on`/`off`, or `true 1 yes on` / `false 0 no off`).
  A write is refused, with the file left unchanged, when another reader could see something
  else for that key: an inline-comment look (`; ` or `# ` after a space, or a value starting with
  `;`), a header that differs only by case or spaces or has text after `]`, a BOM before the
  target section's header, a key in the section that differs only by case (a reader that
  lower-cases keys takes it as the key), or a Ctrl+Z byte (0x1A) anywhere in the file (a Windows
  C runtime reading in text mode stops there). The same ambiguities make the value unreadable
  (`hub_core::ini::read`): the master switch is then shown as "could not be read" with the
  reason, never as on or off, and no graphics preset is shown as current. Otherwise only the
  value bytes of the last occurrence change (a missing key goes after the section's last line, a
  missing section at the end, with the file's dominant line ending), through a synced temporary
  file renamed over, and success is reported only when the file read back holds the value.
- **Mod folders checked on disk.** `Kind::all` checks the resolved mods folder and every kind's
  folder, as written and through links and junctions, before any use. Each must not be the top
  of a drive or file system, nor be or contain the game folder, the game's data folder or the
  home folder (lying inside them is the ordinary layout); must
  not be, contain or lie inside Recomp Hub's mod store, its folder for this game or its data
  folder, nor the game's saves, portable data or cache folder; and must not contain the game's
  launch program. Otherwise every operation is refused with the rule that failed (this covers
  folders the manifest's lexical checks could not compare, such as `{appdata}` against `{home}`).
- **Nothing copied stays runnable.** Content that starts with `#!` (a script a unix system runs
  when its executable bit is set) is refused like `MZ` and `\x7fELF` in folder and file mods. On
  unix, every copied regular file has its executable, set-user-id and set-group-id bits cleared,
  and the copy is checked afterwards: a file that still has one fails the copy.
- **Windows names ending in a dot or space** found on disk are listed with state `BadName`
  (counted through their `\\?\` path, never through the plain path, which would show another
  mod's files) and are never moved, switched or removed; they are nobody's "in both places" twin.
  The player renames them first.
- **UI.** Closing the window is refused (with a note) while a mod change runs; quitting would
  leave it to the start-up recovery. Row buttons wait ("reading the mods again from disk") while
  the list is read again after a change. An add whose "already there" question comes back after
  the player left the Mods screen is reported as not added ("Add it again from Mods to choose
  Replace or Cancel"); nothing is replaced without the question being answered.

### Known limits (accepted, listed in STATUS.md)

- OneDrive and other cloud placeholder files are reparse points on Windows, so every check that
  refuses links (adding a source, copying across volumes) refuses them too, even when they are
  plain files to the player. Make them "always keep on this device" or copy them elsewhere first.
- Folder copies (add, cross-volume moves) are compared by file count and total size; zips also
  by SHA-256. A folder file changed to other bytes of the same size during the copy is not
  detected by the comparison (add's re-check still runs the full folder check).
- The game loads entries whose names start with `.` and follows links; Recomp Hub skips both.
  What Recomp Hub lists can therefore be less than what the game loads.
- Mod names containing `]` cannot use the ini toggle (refused as a section name); they are
  listed and can be removed.

## Out of scope for Phase 3

- Downloading mods (from GitHub or mod sites): needs trust rules for third-party files; not
  added until it can meet them.
- Changing load order by renaming (would change the game's cache names and ini sections).
- Per-part switches (they need the game's disc file list; the game's own menu does this).
- Mod profiles.
