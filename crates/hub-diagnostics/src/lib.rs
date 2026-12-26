//! Diagnostics (docs/PHASE2_DESIGN.md "Diagnostics"): a readable system report, an installation
//! check, privacy redaction, a diagnostic ZIP the player can attach to a bug report, and
//! maintenance actions. Nothing here sends anything anywhere.

pub mod bundle;
pub mod check;
pub mod maintenance;
pub mod redact;
pub mod report;

pub use check::{CheckItem, CheckLevel};
pub use redact::Redactor;
pub use report::Report;

#[cfg(test)]
pub(crate) mod test_util {
    use hub_core::GameContext;

    /// A temporary game folder with `manifest` as its recomp-hub.toml.
    pub(crate) fn game(manifest: &str) -> (tempfile::TempDir, GameContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("recomp-hub.toml"), manifest).unwrap();
        let ctx = GameContext::load(dir.path()).unwrap();
        (dir, ctx)
    }
}
