//! The system language.
//!
//! Windows: `GetUserDefaultLocaleName` (`de-DE`). Unix: the first set, non-empty of `LC_ALL`,
//! `LC_MESSAGES`, `LANG` (`de_DE.UTF-8`). `C` and `POSIX` mean English.

/// The language part of a locale name, lower case: `de_DE.UTF-8` → `de`, `fr-CA` → `fr`,
/// `sr@latin` → `sr`. None for `C`, `POSIX` and empty names.
pub fn language_of_locale(locale: &str) -> Option<String> {
    let locale = locale.trim();
    let base = locale.split(['.', '@']).next().unwrap_or("");
    if base.is_empty() || base.eq_ignore_ascii_case("C") || base.eq_ignore_ascii_case("POSIX") {
        return None;
    }
    let lang = base.split(['_', '-']).next().unwrap_or("");
    let valid = (2..=3).contains(&lang.len()) && lang.bytes().all(|b| b.is_ascii_alphabetic());
    valid.then(|| lang.to_ascii_lowercase())
}

/// The locale from Unix environment variables, in POSIX order: the first set, non-empty one
/// of `LC_ALL`, `LC_MESSAGES`, `LANG`.
pub fn locale_from_env(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(|name| get(name).filter(|v| !v.trim().is_empty()))
}

/// The system's locale name, if the system says.
#[cfg(windows)]
pub fn system_locale() -> Option<String> {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    // LOCALE_NAME_MAX_LENGTH is 85.
    let mut buffer = [0u16; 85];
    // SAFETY: the buffer is valid for its length; the function writes at most that many
    // UTF-16 units including the terminating zero, and returns 0 on failure.
    let len = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    if len <= 1 {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..len as usize - 1]))
}

/// The system's locale name, if the system says.
#[cfg(not(windows))]
pub fn system_locale() -> Option<String> {
    locale_from_env(|name| std::env::var(name).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_names() {
        assert_eq!(language_of_locale("de_DE.UTF-8").as_deref(), Some("de"));
        assert_eq!(language_of_locale("de-DE").as_deref(), Some("de"));
        assert_eq!(language_of_locale("fr_CA").as_deref(), Some("fr"));
        assert_eq!(language_of_locale("it").as_deref(), Some("it"));
        assert_eq!(language_of_locale("ES").as_deref(), Some("es"));
        assert_eq!(language_of_locale("de_DE@euro").as_deref(), Some("de"));
        assert_eq!(language_of_locale("pt_BR").as_deref(), Some("pt"));
        assert_eq!(language_of_locale("C"), None);
        assert_eq!(language_of_locale("C.UTF-8"), None);
        assert_eq!(language_of_locale("POSIX"), None);
        assert_eq!(language_of_locale(""), None);
        assert_eq!(language_of_locale("  "), None);
        assert_eq!(language_of_locale("x"), None);
        assert_eq!(language_of_locale("../etc"), None);
    }

    #[test]
    fn environment_order() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
        };
        assert_eq!(locale_from_env(env(&[("LANG", "de_DE.UTF-8")])).as_deref(), Some("de_DE.UTF-8"));
        assert_eq!(
            locale_from_env(env(&[("LANG", "de_DE.UTF-8"), ("LC_MESSAGES", "fr_FR"), ("LC_ALL", "it_IT")])).as_deref(),
            Some("it_IT")
        );
        assert_eq!(locale_from_env(env(&[("LANG", "de_DE.UTF-8"), ("LC_MESSAGES", "fr_FR")])).as_deref(), Some("fr_FR"));
        // An empty variable is skipped.
        assert_eq!(locale_from_env(env(&[("LC_ALL", ""), ("LANG", "es_ES")])).as_deref(), Some("es_ES"));
        // "C" is a choice: English, not a reason to look further.
        assert_eq!(locale_from_env(env(&[("LC_ALL", "C"), ("LANG", "de_DE")])).as_deref(), Some("C"));
        assert_eq!(locale_from_env(env(&[])), None);
    }
}
