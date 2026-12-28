# Releasing Recomp Hub

Releases are made by `.github/workflows/release.yml`. It never publishes anything by itself: a
tag makes a **draft** GitHub release that a person reviews and publishes. Recomp Hub does not
look for its own releases; players get a new one with a game's update or by hand. Every version
must keep answering `--version` with `Recomp Hub <version>`: older launchers check that before
they let an update replace them.

## Before the first release (once)

- Check the pinned tool versions in `release.yml` and `ci.yml` in a dry run (cargo-about,
  cargo-deny, the apt packages). They were chosen without network access.
- appimagetool (AppImage/appimagetool 1.9.1) and the type2 runtime it embeds
  (AppImage/type2-runtime 20251108) are pinned by URL and SHA-256 in `release.yml`; the values are
  GitHub's published digests and were checked by download on 2026-12-17. To move to newer
  versions, take both from the projects' numbered releases (not `continuous`) and update the
  URLs and hashes together. A wrong value only makes the job fail.
- Optional signing: generate an **Ed25519** minisign key pair **without a password** on your own
  PC, for example `minisign -G -W` (check the options with `minisign -h` of your version; if it
  offers another algorithm by default, choose Ed25519: `package sign` refuses anything else).
  Store the whole secret key file as the repository secret `MINISIGN_SECRET_KEY` and the public
  key line (`RW...`) as the repository variable `MINISIGN_PUBLIC_KEY`. The release job signs with
  `package sign` (tools/package, minisign crate): it reads the key only from the environment,
  checks it against `MINISIGN_PUBLIC_KEY`, and verifies the written signature before naming it
  `SHA256SUMS.minisig`. Without the secret the release is unsigned and the job log says so; no
  signature is ever faked.

## Steps

1. Choose the version number. The workspace version (`Cargo.toml`, `[workspace.package]`) is
   `0.1.0` until the first release number is chosen.
2. In `CHANGELOG.md`, rename `## [Unreleased]` to `## [x.y.z] - YYYY-MM-DD` and start a new empty
   `## [Unreleased]` above it. The release notes are only the lines of that section, up to the
   next `## ` heading. For the first release, merge the `## Phase 1-4` sections into it (as
   `###` sub-headings) if the notes should include them.
3. Add `<release version="x.y.z" date="YYYY-MM-DD"/>` to the `<releases>` of
   `packaging/linux/io.github._8bitninja64.RecompHub.metainfo.xml` (a test checks that every
   released changelog version has one).
4. Set the workspace version to `x.y.z`, run `cargo test --workspace`, commit.
5. Dry run: Actions > Release > "Run workflow". It builds, tests and packages everything and
   uploads the files as workflow artifacts only. Check them.
6. Tag `vx.y.z` and push the tag. The workflow checks that the tag, the workspace version and the
   changelog section agree, builds on Windows and ubuntu-22.04 (glibc compatibility for
   SteamOS), generates `THIRD_PARTY_NOTICES.txt`, makes the packages, `SHA256SUMS` (and
   `SHA256SUMS.minisig` when signing is set up) and a draft release with the changelog section.
7. Review the draft release and publish it by hand.

## What CI does

`ci.yml` (started by hand only: Actions > CI > Run workflow, because Actions minutes are
limited; nothing runs on a push or pull request), on Windows and ubuntu-22.04: build, the
whole test suite (including the translation catalog check, the icon check, the package tests and
the UI snapshots), clippy with `-D warnings`, a release build, and on Windows `package check-exe`
(icon sizes, version information, application manifest). Separate jobs run
`cargo deny check licenses` and validate the Linux `.desktop` file and AppStream metainfo.

`release.yml` (a `v*.*.*` tag, or "Run workflow" as a dry run), jobs in order:

1. **Version check**: the tag equals the workspace version and `CHANGELOG.md` has its section
   (on a tag only).
2. **Third-party notices**: `cargo about generate --config about.toml ...` writes
   `THIRD_PARTY_NOTICES.txt` once for both platforms (`--config` is needed: with
   `--manifest-path` cargo-about would otherwise look for `about.toml` next to the app's
   manifest).
3. **Build** on Windows and ubuntu-22.04 with `RECOMP_HUB_COMMIT` set to the commit: tests,
   release build, `check-exe` (Windows), the archive (with `SOURCE_DATE_EPOCH` = commit time) and
   on Linux the AppDir and AppImage.
4. **Checksums and signature**: `SHA256SUMS` over all packages (checked again, and each expected
   file must be listed), `SHA256SUMS.minisig` when `MINISIGN_SECRET_KEY` exists, release notes
   from the changelog section (the dry run uses `[Unreleased]`). Everything is uploaded as a
   workflow artifact.
5. **Draft release** (tag only): `gh release create --draft --verify-tag` with the files and
   notes. Publishing is a person's decision.

The release jobs only read the repository, except the draft step (`contents: write`). Tools are
installed at pinned versions; appimagetool is checked against its SHA-256 before it runs.

## What is in a release

- `recomp-hub-<v>-windows-x64.zip`: `recomp-hub.exe`, `LICENSE`, `README.md`, `CHANGELOG.md`,
  `THIRD_PARTY_NOTICES.txt`, `adapters/`, in one top-level folder.
- `recomp-hub-<v>-linux-x64.tar.gz`: the program, the same documents, `adapters/`, the
  `.desktop` file, AppStream metainfo and icons under `share/`.
- `recomp-hub-<v>-x86_64.AppImage` (needs libfuse2 on the player's system, or
  `--appimage-extract-and-run`).
- `SHA256SUMS` (and `SHA256SUMS.minisig`).

Archives are reproducible: fixed file order, owner and modes, and every time set to the commit
time (`SOURCE_DATE_EPOCH`); the same program gives the same archive. The program itself is not
bit-reproducible: Windows builds link with `/Brepro` (no link time in the header), but two
builds still differ in code bytes. `package build` replaces the build machine's folders (home,
Rust and crate folders, repository, build output) with neutral names such as `/cargo`, keeps only
the `.pdb` file name, and refuses the program if one of those folders is still in it; a plain
`cargo build --release` would put the builder's user name into the program. The same archive can
be made locally:

```
cargo run --release -q -p package -- build
cargo run -p package -- archive --platform windows --binary target/release/recomp-hub.exe --out-dir dist
cargo run -p package -- list dist/recomp-hub-0.1.0-windows-x64.zip
```

(`cargo run -p package -- --help` lists every command: `archive`, `appdir`, `sums`, `sign`,
`list`, `version`, `check-exe`, `build`, `check-paths`.)
