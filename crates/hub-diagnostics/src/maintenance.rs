//! Repair actions. None deletes player files: settings are renamed aside, caches are the only
//! things deleted (with hub_core::shaders::clear_folder_contents's rules).

use hub_core::GameContext;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};

/// Suffix of the settings backup Recomp Hub makes before it first changes the settings.
const BACKUP_SUFFIX: &str = ".recomp-hub-backup";

/// Clears `paths.cache` (not the shader cache; see hub_core::shaders::clear). Bytes freed.
///
/// Without `paths.cache` the error is `ClearError::Resolve("This game has no cache folder.")`
/// (`ClearError::NotConfigured` speaks of the shader cache).
pub fn clear_cache(ctx: &GameContext) -> Result<u64, hub_core::shaders::ClearError> {
    use hub_core::shaders::ClearError;
    let Some(template) = &ctx.manifest.paths.cache else {
        return Err(ClearError::Resolve("This game has no cache folder.".into()));
    };
    let folder = ctx.resolve_path(template).map_err(|e| ClearError::Resolve(format!("The cache folder is unknown: {e}.")))?;
    hub_core::shaders::clear_folder_contents(ctx, &folder)
}

/// Renames the settings file to `<name>.reset-<unix time>` so the game writes fresh defaults.
/// Returns the new name of the old file. Error when there is no settings file.
pub fn reset_settings(ctx: &GameContext) -> std::io::Result<PathBuf> {
    let settings = settings_file(ctx)?;
    if !settings.is_file() {
        return Err(Error::new(ErrorKind::NotFound, "There is no settings file to reset."));
    }
    let aside = free_name(&settings, "reset");
    std::fs::rename(&settings, &aside).map_err(|e| Error::new(e.kind(), format!("The settings file could not be renamed: {e}.")))?;
    Ok(aside)
}

/// Puts back `<settings>.recomp-hub-backup` (made before Recomp Hub first changed the settings):
/// the current file is first renamed to `<name>.before-restore-<unix time>`.
///
/// Returns the settings file, which now holds the backup's content. The backup itself is kept
/// (copied, not moved), so it can be restored again.
pub fn restore_settings_backup(ctx: &GameContext) -> std::io::Result<PathBuf> {
    let settings = settings_file(ctx)?;
    let backup = backup_path(&settings);
    if !backup.is_file() {
        return Err(Error::new(ErrorKind::NotFound, "There is no settings backup made by Recomp Hub."));
    }
    // Copy first to a temporary file next to the settings, so a failed copy changes nothing.
    let tmp = append(&settings, ".recomp-hub-restore.tmp");
    if let Err(e) = std::fs::copy(&backup, &tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(Error::new(e.kind(), format!("The settings backup could not be read: {e}.")));
    }
    if settings.exists() {
        let aside = free_name(&settings, "before-restore");
        if let Err(e) = std::fs::rename(&settings, &aside) {
            let _ = std::fs::remove_file(&tmp);
            return Err(Error::new(e.kind(), format!("The current settings file could not be renamed: {e}.")));
        }
    }
    std::fs::rename(&tmp, &settings).map_err(|e| Error::new(e.kind(), format!("The settings backup could not be put back: {e}.")))?;
    Ok(settings)
}

/// Whether a settings backup made by Recomp Hub exists.
pub fn has_settings_backup(ctx: &GameContext) -> bool {
    settings_file(ctx).is_ok_and(|s| backup_path(&s).is_file())
}

/// `paths.config` (or `paths.config_appimage` for an AppImage), resolved by
/// [`GameContext::config_path`].
fn settings_file(ctx: &GameContext) -> std::io::Result<PathBuf> {
    ctx.config_path()
        .map_err(|e| Error::new(ErrorKind::NotFound, format!("The settings file location is unknown: {e}.")))?
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "This game has no settings file."))
}

fn append(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn backup_path(settings: &Path) -> PathBuf {
    append(settings, BACKUP_SUFFIX)
}

/// `<path>.<what>-<unix time>`, with `-2`, `-3`... added when that name is taken.
fn free_name(path: &Path, what: &str) -> PathBuf {
    let base = format!(".{what}-{}", hub_core::launch::unix_now());
    let mut candidate = append(path, &base);
    let mut n = 2;
    while candidate.exists() {
        candidate = append(path, &format!("{base}-{n}"));
        n += 1;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::game;

    const MANIFEST: &str = r#"
schema = 1
[game]
id = "demo"
name = "Demo"
[launch.windows]
program = ["Demo.exe"]
[launch.linux]
program = ["demo"]
[paths]
config = "{game_dir}/settings.ini"
cache = "{game_dir}/cache"
"#;

    const NO_PATHS: &str = r#"
schema = 1
[game]
id = "demo"
name = "Demo"
[launch.windows]
program = ["Demo.exe"]
[launch.linux]
program = ["demo"]
"#;

    #[test]
    fn reset_renames_never_deletes() {
        let (dir, ctx) = game(MANIFEST);
        let settings = dir.path().join("settings.ini");
        assert_eq!(reset_settings(&ctx).unwrap_err().kind(), ErrorKind::NotFound);

        std::fs::write(&settings, "a=1\n").unwrap();
        let aside = reset_settings(&ctx).unwrap();
        assert!(!settings.exists());
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "a=1\n");
        assert!(file_name(&aside).starts_with("settings.ini.reset-"));

        // A second reset in the same second does not overwrite the first.
        std::fs::write(&settings, "a=2\n").unwrap();
        let second = reset_settings(&ctx).unwrap();
        assert_ne!(second, aside);
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "a=1\n");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "a=2\n");
    }

    #[test]
    fn restore_keeps_the_current_file_and_the_backup() {
        let (dir, ctx) = game(MANIFEST);
        let settings = dir.path().join("settings.ini");
        assert!(!has_settings_backup(&ctx));
        assert_eq!(restore_settings_backup(&ctx).unwrap_err().kind(), ErrorKind::NotFound);

        std::fs::write(dir.path().join("settings.ini.recomp-hub-backup"), "original=1\n").unwrap();
        std::fs::write(&settings, "changed=1\n").unwrap();
        assert!(has_settings_backup(&ctx));
        assert_eq!(restore_settings_backup(&ctx).unwrap(), settings);
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "original=1\n");
        assert!(has_settings_backup(&ctx));
        let aside: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("settings.ini.before-restore-"))
            .collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read_to_string(dir.path().join(&aside[0])).unwrap(), "changed=1\n");
        assert!(!dir.path().join("settings.ini.recomp-hub-restore.tmp").exists());

        // Without a current file, the backup is simply put in place.
        std::fs::remove_file(&settings).unwrap();
        restore_settings_backup(&ctx).unwrap();
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "original=1\n");
    }

    #[test]
    fn games_without_settings_or_cache() {
        let (_dir, ctx) = game(NO_PATHS);
        assert!(!has_settings_backup(&ctx));
        let e = reset_settings(&ctx).unwrap_err();
        assert_eq!(e.to_string(), "This game has no settings file.");
        assert!(restore_settings_backup(&ctx).is_err());
        let e = clear_cache(&ctx).unwrap_err();
        assert_eq!(e.to_string(), "This game has no cache folder.");
    }

    #[test]
    fn clear_cache_deletes_contents_only() {
        let (dir, ctx) = game(MANIFEST);
        let cache = dir.path().join("cache");
        std::fs::create_dir_all(cache.join("sub")).unwrap();
        std::fs::write(cache.join("a.bin"), [0u8; 10]).unwrap();
        std::fs::write(cache.join("sub").join("b.bin"), [0u8; 5]).unwrap();
        assert_eq!(clear_cache(&ctx).unwrap(), 15);
        assert!(cache.is_dir());
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
    }

    fn file_name(p: &Path) -> String {
        p.file_name().unwrap().to_string_lossy().into_owned()
    }
}
