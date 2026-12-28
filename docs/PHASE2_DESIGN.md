# Phase 2 design: updates, diagnostics, safe mode, shaders

The contracts below are binding for the implementation. The skeleton signatures are in
`crates/hub-update`, `crates/hub-diagnostics` and `crates/hub-core/src/{system,safe_mode,shaders}.rs`.

## Updates (`crates/hub-update`)

### Flow

```
check   GitHub API -> releases -> pick(channel, current version, assets of this system)
          -> Candidate { release, asset, signature asset? }
download  <hub>/games/<id>/downloads/<tag>/<asset>.part   (resumable, Range)
          -> size == asset.size, SHA-256 == GitHub digest (required), minisign (if key)
          -> rename to <asset>
stage     archive: extract into <game_dir>/.recomp-hub/staging/<tag>/ (same volume as the game,
          so installing is renames), package root = folder holding the launch program
          single file (AppImage): staged as that one file
install   transaction (below) -> verify placed files -> version check (version_args) ->
          commit; on any failure: automatic rollback
rollback  one step back to the previous version, from the kept backup
recover   on start-up: an interrupted install (journal still "installing") is rolled back
```

### Safety rules (each must have a test)

1. **Network:** HTTPS only. API base `https://api.github.com`. Downloads are allowed only from
   `https://github.com/`, `https://objects.githubusercontent.com/`,
   `https://release-assets.githubusercontent.com/`, and redirects only to those hosts. Tests may
   construct a provider for `http://127.0.0.1:<port>` explicitly (`GitHub::for_test`). There is
   no environment variable that enables this in release builds.
2. **User-Agent:** `recomp-hub/<version>`. No personal data in any request.
3. **Integrity:** an asset without a GitHub `sha256:` digest is not installable ("no checksum").
   Size and SHA-256 are checked after download, before anything is extracted. With
   `signing_key`, the `<asset><signature_suffix>` asset must exist and verify (minisign).
4. **Disk space:** before downloading, the game folder's drive must have the asset size three
   times over (download, extraction and backup) plus 256 MiB free, and the download folder's
   drive the asset size plus 256 MiB. Otherwise fail with the numbers.
5. **Archives:** zip, tar.xz, tar.gz. Rejected: absolute paths, `..`, drive letters, NUL,
   symlinks, hard links, device or fifo entries, more than 100 000 entries, more than 16 GiB
   total, any entry with a compression ratio above 200:1 once it is larger than 64 MiB,
   names that collide case-insensitively, names ending in a space or dot (Windows), and
   Windows reserved names (CON, NUL, AUX, COM1...). Entries are written only below the staging
   folder, created fresh (an existing staging folder is removed first). On Unix a file gets
   0o755 if the archive gave it any execute bit, otherwise 0o644.
   Implementation limits on top of these: a tar header area (long names, PAX) above 1 MiB and
   more than 1 MiB after the tar end marker are refused; a `.tar.xz` whose single xz block would
   unpack to more than 1 GiB is refused (the xz decoder holds a whole block in memory), as are
   xz filter chains other than plain LZMA2. Zip entries must be stored or deflated and not
   encrypted.
6. **Never replaced (preserve set):** `updates.preserve`, `recomp-hub.portable`,
   `recomp-hub-data/`, `.recomp-hub/`, `*.recomp-hub-backup`, `paths.config`, `paths.mods`,
   `paths.portable_marker`, `paths.portable_data`, and any path of `paths.saves/logs/cache`
   or a chosen input that lies inside the game folder. Matching is case-insensitive on path
   components, and a preserved folder also preserves everything below it. The launcher and
   `recomp-hub.toml` have rules of their own, see "The launcher and its manifest".
7. **No deletion of old files** that the new version does not contain (they are left alone).
8. **Nothing from a package is executed**, except the installed game program with
   `version_args` and the package's launcher with `--version` (programs the player runs anyway). No install scripts, no shell.
9. **Not while playing:** the caller refuses to install or roll back while the game runs.

### Transaction

Work folder `<game_dir>/.recomp-hub/` (same volume, preserved):

```
.recomp-hub/staging/<tag>/...   extracted package (package root inside)
.recomp-hub/backup/...          the files the last update replaced (relative paths) + backup.json
.recomp-hub/backup-next/...     the backup being built by the running install
.recomp-hub/removed/...         files moved aside by a running rollback
.recomp-hub/retired/<n>/...     a launcher replaced while it ran (removed at a later start)
.recomp-hub/update.lock         locked while a transaction runs
.recomp-hub/journal.json        { kind: install|rollback, state, from, to, created_unix, locked }
.recomp-hub/journal.log         one line per step: "mv\t<src>\t<dst>" or "mkdir\t<dir>"
.recomp-hub/install.json        InstallRecord of the version Recomp Hub installed last
.recomp-hub/update.log          notes (files skipped, and why)
```

Journal states: `installing` / `rolling-back` (a transaction is running or was interrupted),
`committed`, `rolled-back` (an interrupted or failed transaction was undone).

Every step is a rename, and its `journal.log` line is written and flushed to disk **before**
the step runs, so after a crash every step that may have happened is in the log. Undo reads the
log backwards and renames `dst` back to `src`; a step whose `dst` is missing while its `src`
exists never ran and is skipped. `mkdir` lines let undo remove folders it created (when empty).
Paths in the log are relative to the game folder, with `/`.

Install: write journal (`install`, `installing`) → for each planned file: if the destination
exists, move it into `backup-next/`, then move the staged file into place → hash every placed
file against the staged hash → run the version check if configured (the program's first line
must be the release version) → write `backup.json` → swap `install.json` through logged
renames (`install.json.new` / `install.json.old`) → journal `committed` → replace `backup/`
with `backup-next/` and remove staging. The clean-up after `committed` can be repeated, and
`recover()` finishes it after a crash. Any failure before `committed` undoes the log; a failure
that was undone is reported as "Installing failed (...). Your previous version was restored."

A folder where the package has a file (or the reverse) fails the install and is undone. Every
folder an install creates is checked to stay inside the game folder.

Rollback (player's choice): its own journal (`rollback`, `rolling-back`); the files the update
added go to `removed/`, the backup files come back, `install.json` is restored (or removed),
and folders the update created are removed when empty (`backup.json` lists them in
`created_dirs`). Only one backup is kept. A new successful install replaces the previous backup,
except while the version the last update installed still has to be prepared again
(`UpdateState::prepare_pending`, see MANIFEST.md "After an update"): then the next install is
refused, so the backup stays the last version that was prepared.

`recover()` runs at start-up and before every update or rollback: a journal still in
`installing` or `rolling-back` is undone and marked `rolled-back`.

### The launcher and its manifest

Since 0.3.0 an update also replaces the running launcher (whatever its file is called) and
`recomp-hub.toml` (`hub-update/src/launcher.rs`), unless `updates.preserve` names them. A launcher
in the game folder that is not the running one is a file like any other.

- **Checks.** The staged launcher must start with `--version` and answer as a launcher. The
  manifest must be at most 256 KiB, be TOML and have the same `game.id`. If the launcher is not
  replaced too, the running one must accept the manifest in full; if it is, newer fields are
  allowed, since the package brings the launcher that knows them. A file that fails is left as it
  was, with a note in `update.log`; the game's files are still installed.
- **Order.** Both are swapped last, after the game's files were hashed and the version check
  passed: launcher first, then manifest.
- **The running program.** Windows can rename a running program but not delete it, nor rename a
  folder that holds it. So the backup gets a copy (hashed), the running file is moved to
  `retired/<n>/`, and the new one takes its place. The moves are ordinary log lines; the copy
  needs none. A rollback does the same in the other direction.
- **After a crash.** The manifest can be missing at that moment, so `recover_before_load()` runs
  before Recomp Hub looks for it. It acts only when the journal says its owner held `update.lock`
  and nobody holds it now, so it never undoes a transaction that is still running.
  **Limit:** a crash exactly between the two renames of the launcher leaves the folder without
  one. The old program is then in `.recomp-hub/retired/`; moved back, it undoes the rest.
- **Restart.** The running process is still the old launcher with the old manifest. The Updates
  page and the home screen say so and offer a restart (the game's lock is released first).
- `install.json` leaves both files out, so a launcher replaced by hand is not reported as damage.

### State

`hub_core::state::UpdateState` in the game's state.json: installed version (from the install
record or the version check), channel, auto-check, last check time and result (cached so the
home screen can show "Update available" offline). Automatic checks happen at most once every
24 hours and never during direct launch.

## Safe mode (`hub_core::safe_mode`)

`[safe_mode]` adds arguments and environment to one run and sets `config` values in the
settings file for that run. Before writing, the old values (or "absent") are saved in
`<hub>/games/<id>/safe-mode-restore.json`. After the game exits, each key is restored **only if
it still has the safe-mode value**. A change the player made in-game during the run is kept.
On start-up, a leftover restore file (crash, power loss) is applied the same way, and
`apply()` also applies one first, so the old values saved are never the safe-mode values.
Keys that were absent are removed again; a settings file that safe mode created is deleted when
nothing but section headers is left. The edit changes only the value characters or whole lines
and keeps each line's ending and a UTF-8 BOM, so a run with no in-game change gives the file
back byte for byte (it does not use `ini::set`, and makes no `.recomp-hub-backup`). A damaged
restore file is renamed to `.json.damaged`.

## Shaders (`hub_core::shaders`)

- Status: cache folder, number of files, bytes, and whether the GPU driver changed since the cache
  was last seen (stamp `<hub>/games/<id>/shader-driver.json`, recorded at each launch).
- Clear: deletes the **contents** of the cache folder. Refused if the resolved folder is a
  root, a symlink or junction, not strictly inside the game or data folder, or is (or contains)
  the game, data, home, saves, mods or settings folder; also refused inside `paths.saves` or
  `paths.mods`. Links inside the cache are removed as links, never followed. Recomp Hub never
  claims this prepares anything.
- Driver change: with `driver_sensitive`, the cache is cleared at launch when the stamp differs
  from the current driver fingerprint. With no stamp yet nothing is cleared (the change is
  unknown); the stamp is recorded at each launch.
- Prepare: only when `shaders.prepare` exists. It runs the game's own step through the same
  progress protocol as `[prepare]`; without it, `prepare()` returns an error and nothing runs.

## Diagnostics (`crates/hub-diagnostics`)

- System report: OS and version, Steam Deck / SteamOS / gamescope detection, CPU, architecture,
  memory, GPUs and driver versions, Recomp Hub version, game id/version, manifest validity,
  installation check, enabled mods (folder names under `paths.mods`), recent logs.
- Installation check: the program exists inside the folder, the manifest is valid, inputs and
  prepare results are present, and every file of the `InstallRecord` matches its hash (when
  Recomp Hub installed the game, i.e. `.recomp-hub/install.json` exists). A pending safe-mode
  restore and an unfinished update (journal state other than `committed`) are warnings. Free
  disk space is not part of the check.
- The game version in the report comes from `install.json`, else the manifest's `game.version`
  marked as such. Building a report never runs the game program.
- Redaction (on by default, shown in the preview): the user's home path becomes `~`, the user
  name becomes `<user>`, IPv4/IPv6 addresses other than loopback become `<ip>`, e-mail
  addresses become `<email>`, and chosen input paths are reduced to their file name. Since
  Phase 4 the player's online names (from the settings file, a pending Safe Mode restore, and
  the user names cleaned by the name rule) become `<name>`, and eight-group digit-only IPv6
  addresses are redacted too (PHASE4_DESIGN.md "Settled during implementation").
- Diagnostic ZIP: `<hub>/diagnostics/<game>-<unix time>.zip` with `report.txt`, the manifest,
  and the redacted tails (last 1 MiB) of the log files. It is created only when the player chooses
  to, shown in its folder, and never uploaded.
  Files with a NUL byte in their first 8 KiB are not included and are listed as such. The ZIP
  is written as `.zip.tmp` and renamed when complete.
- Maintenance: clear the shader cache or `paths.cache` (same rules as shader clear), reset the
  game settings (the file is renamed to `<name>.reset-<time>`, never deleted), restore the
  settings from `*.recomp-hub-backup` (the current file is first renamed to
  `<name>.before-restore-<time>`; the backup is copied, so it stays available).
