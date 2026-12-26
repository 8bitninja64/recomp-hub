//! Opt-in check against the real GitHub API over HTTPS (read-only: lists releases, downloads
//! nothing). Not run by default because tests stay offline:
//!
//! ```text
//! RECOMP_HUB_LIVE_MANIFEST=<a game's recomp-hub.toml with [updates]> \
//!   cargo test -p hub-update --test live_github -- --ignored --nocapture
//! ```

use hub_core::{GameContext, SystemDirs};
use hub_update::github::GitHub;
use hub_update::CheckResult;

/// The manifest named by `RECOMP_HUB_LIVE_MANIFEST`: a real game's, whose `[updates]` repository
/// has releases.
fn adapter_context() -> GameContext {
    let path = std::env::var("RECOMP_HUB_LIVE_MANIFEST")
        .expect("set RECOMP_HUB_LIVE_MANIFEST to a game's recomp-hub.toml that has [updates]");
    let text = std::fs::read_to_string(&path).expect("manifest");
    GameContext {
        imported: None,
        manifest: hub_manifest::Manifest::parse(&text).expect("manifest parses"),
        game_dir: std::env::temp_dir(),
        system: SystemDirs { appdata: None, local_appdata: None, xdg_data: None, xdg_config: None, home: None },
    }
}

#[test]
#[ignore = "network: talks to api.github.com"]
fn real_releases_are_listed_with_checksums() {
    let ctx = adapter_context();
    let repo = ctx.manifest.updates.as_ref().expect("updates section").repository.clone();
    let github = GitHub::new();
    let releases = github.releases(&repo).expect("releases over HTTPS");
    assert!(!releases.is_empty(), "no releases listed");
    for r in releases.iter().take(3) {
        println!("{} (prerelease: {}) assets: {}", r.tag, r.prerelease, r.assets.len());
        for a in &r.assets {
            println!("  {} {} bytes sha256={}", a.name, a.size, a.sha256.as_deref().unwrap_or("none"));
        }
    }
    for experimental in [false, true] {
        match hub_update::check(&ctx, &github, Some("0.0.1"), experimental).expect("check") {
            CheckResult::Available(c) => {
                println!("experimental={experimental}: offered {} asset {}", c.release.tag, c.asset.name);
                assert!(c.asset.sha256.is_some(), "offered asset has no checksum");
            }
            other => panic!("experimental={experimental}: expected an update from 0.0.1, got {other:?}"),
        }
    }
}
