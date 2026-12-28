# Security policy

## Reporting a problem

Please report security problems **privately**, not in a public issue:

- Use GitHub's private vulnerability reporting on the repository
  (<https://github.com/8bitninja64/recomp-hub>, *Security* > *Report a vulnerability*).
- If that is not available, open a public issue that only asks for a private contact, without
  any details.

Include what an attacker controls (a manifest, a mod archive, a release file, a link...), what
happens, the Recomp Hub version or commit (Settings > About), and the system. A small manifest or
archive that shows the problem helps most. You will get an answer as soon as the maintainer can;
this is a volunteer project without guaranteed response times.

Fixes go into the next release; there are no separately
maintained older versions.

## Threat model

Recomp Hub runs with the player's own rights and starts the player's games. It treats everything
that comes from outside its own code as **untrusted data**. The design rules and their tests are
in the linked documents.

### Manifests (`recomp-hub.toml`)

A manifest may come from any download. It is data, never code ([MANIFEST.md, Security rules](docs/MANIFEST.md#security-rules)):

- No field runs a command. Programs are file names inside the game folder (`.exe` on Windows,
  native programs on Linux); scripts and shortcuts (`.bat .cmd .ps1 .sh .py .lnk .desktop ...`),
  absolute paths, `..` and placeholders in program names are refused, and the resolved file must
  still be inside the game folder after links are followed.
- Arguments are passed without a shell; only known placeholders are expanded.
- Environment variables that change how programs are found or loaded (`PATH`, `LD_PRELOAD`,
  `DYLD_*`, ...) are refused.
- Every path starts at a known folder and cannot leave it; folders that get cleared must be
  sub-folders, never a base folder.
- Settings writes are `section/key = value` lines of plain one-line values into one declared
  `.ini`/`.cfg` file; ambiguous files are never written.
- Links are `https://` only and open only when the player presses them; the support link shows
  its full address first.
- Text fields are length-limited and refuse control and text-direction override characters.
  Unknown keys are errors; the file is at most 256 KiB; `redact` patterns are compiled with
  size limits by a linear-time regex engine.
- Theme colors cannot make text unreadable (corrected at run time).

### Archives (game updates and mods)

Release packages and mod archives are untrusted ([hub-update `archive.rs`](crates/hub-update/src/archive.rs),
[hub-mods `check.rs`](crates/hub-mods/src/check.rs)):

- Refused: absolute paths, `..`, drive letters, links of any kind, devices, Windows reserved and
  8.3-style names, names equal ignoring case, encrypted or overlapping zip entries, oversized
  totals, entry counts, compression ratios and xz blocks.
- Files are written only below the target folder and created new.
- Mods: archives are checked and copied, never extracted; programs and scripts (by extension and
  by content: `MZ`, ELF, `#!`) are refused for every kind; links in mod folders are never
  followed or changed.

### Updates

Game updates come from the GitHub Releases named in the manifest ([hub-update](crates/hub-update/src/github.rs)):

- HTTPS only; API `api.github.com`; downloads and redirects only to GitHub's download hosts; no
  cookies, tokens or personal data in requests. A proxy with credentials in the environment is
  not used.
- A file is installed only when its size and the SHA-256 digest GitHub publishes match. With a
  `signing_key` in the manifest, its minisign signature must verify too.
- The install is one journaled transaction with rollback and recovery after a crash; player
  files (`preserve`, settings, saves, mods) are never replaced. With a
  `version_args`, the installed program must report the release's version or the install is
  undone.
- A package can also replace the launcher in the game folder and `recomp-hub.toml`, under the same
  checksum, signature and rollback rules. The new launcher is run once with `--version` before it
  is installed; the new manifest must be for the same game. A manifest can name another repository
  or `signing_key`, so whoever can publish a game's release decides where its later updates come
  from.
- Automatic checks are off until the player turns them on; nothing is installed without the
  player's choice.
- **Limits:** without a `signing_key`, the digest comes from the same GitHub release as the file,
  so a compromised maintainer account can publish a bad release that passes. Recomp Hub does not
  look for its own releases.

### Player files and privacy

- Player files are never changed silently: writes happen on the player's action, are read back
  before being shown as done, and the settings file gets a one-time backup.
- Diagnostic reports are made only on request, shown before saving, never sent; home folder,
  user name, game file paths, IP and e-mail addresses, tokens, online names, adapter names and
  manifest-declared secrets are replaced. The redaction cannot know every personal detail a game
  logs; the player reviews the preview.
- No telemetry and no network traffic except update checks and downloads and links the player
  opens.

### Release integrity

Release packages come with `SHA256SUMS`, signed with minisign when the maintainer has set up the
signing key (the release workflow says when a release is unsigned and never fakes a signature).
Windows programs are not code-signed (SmartScreen may warn). See
[docs/RELEASING.md](docs/RELEASING.md).

## Out of scope

- The games themselves and what they do when started (Recomp Hub starts the program the player's
  game folder contains; it does not sandbox it).
- An attacker who can already write to the game folder, Recomp Hub's data folder or the
  player's account.
- Malicious content inside a mod that the game loads (Recomp Hub blocks programs and scripts, not
  harmful data files).
- Denial of service by a manifest the player chose to use (for example a slow preparation step),
  beyond the limits above.
