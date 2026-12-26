//! Recomp Hub localization for Rust code.
//!
//! One gettext catalog per language serves both the Slint interface (`@tr`, bundled by
//! slint-build) and Rust (`tr!`, `trn!` here), so a msgid means the same in both. English is
//! the source language. The `.po` files are embedded at compile time and parsed once; nothing is
//! read from disk at run time.
//!
//! ```
//! use hub_i18n::{tr, trn};
//! let name = "Ada";
//! assert_eq!(tr!("Hello {name}", name = name), "Hello Ada");
//! assert_eq!(trn!("{n} mod", "{n} mods", 3), "3 mods");
//! ```
//!
//! Placeholders are checked at compile time: a `{name}` without a value, or a value the text
//! does not use, does not compile.
//!
//! ```compile_fail
//! let _ = hub_i18n::tr!("Hello {name}");
//! ```
//! ```compile_fail
//! let _ = hub_i18n::trn!("{n} mod", "{n} mods", 2, game = "unused");
//! ```
//!
//! A missing or empty translation, a fuzzy one, or a language without a catalog gives the
//! English text, never an empty string.

pub mod locale;
pub mod placeholders;
pub mod plural;
pub mod po;
pub mod pseudo;

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

pub use placeholders::format_named;
pub use plural::PluralRule;
pub use pseudo::{PSEUDO_LOCALE, pseudo, pseudo_po};

/// The gettext domain: Slint's bundled translations use the app's package name.
pub const DOMAIN: &str = "recomp-hub";

/// The source language.
pub const ENGLISH: &str = "en";

/// Environment variable that selects the pseudo-locale (development only).
pub const PSEUDO_LOCALE_ENV: &str = "RECOMP_HUB_PSEUDO_LOCALE";

/// A language of the interface, shown by its own name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Language {
    pub code: &'static str,
    pub name: &'static str,
}

/// The languages offered, English first. Each other one has an embedded catalog.
pub const LANGUAGES: &[Language] = &[
    Language { code: "en", name: "English" },
    Language { code: "de", name: "Deutsch" },
    Language { code: "es", name: "Español" },
    Language { code: "fr", name: "Français" },
    Language { code: "it", name: "Italiano" },
];

/// The embedded catalogs (`apps/recomp-hub/translations/<lang>/LC_MESSAGES/recomp-hub.po`).
pub const EMBEDDED: &[(&str, &str)] = &[
    ("de", include_str!("../../../apps/recomp-hub/translations/de/LC_MESSAGES/recomp-hub.po")),
    ("es", include_str!("../../../apps/recomp-hub/translations/es/LC_MESSAGES/recomp-hub.po")),
    ("fr", include_str!("../../../apps/recomp-hub/translations/fr/LC_MESSAGES/recomp-hub.po")),
    ("it", include_str!("../../../apps/recomp-hub/translations/it/LC_MESSAGES/recomp-hub.po")),
];

#[derive(Debug, Clone)]
struct Message {
    plural: bool,
    forms: Vec<String>,
}

/// Translations of one language, ready for lookups.
#[derive(Debug, Clone)]
pub struct Catalog {
    rule: PluralRule,
    messages: HashMap<(Option<String>, String), Message>,
}

impl Catalog {
    /// A catalog without translations (everything stays English).
    pub fn empty() -> Catalog {
        Catalog { rule: PluralRule::NotOne, messages: HashMap::new() }
    }

    /// Builds a catalog from `.po` text. Fuzzy, empty and obsolete entries are left out, and so
    /// is an entry whose placeholders do not match its source (it would lose a value or show a
    /// raw `{name}`): those messages stay English. An unknown plural rule falls back to
    /// English's.
    pub fn from_po(text: &str) -> Result<Catalog, po::ParseError> {
        let file = po::parse(text)?;
        let rule = file.header_field("Plural-Forms").and_then(PluralRule::from_header).unwrap_or(PluralRule::NotOne);
        let messages = file
            .active()
            .filter(|e| e.is_translated())
            .filter(|e| e.msgstr.iter().all(|s| placeholders::translation_fits(&e.msgid, e.msgid_plural.as_deref(), s)))
            .map(|e| {
                let key = (e.msgctxt.clone(), e.msgid.clone());
                (key, Message { plural: e.msgid_plural.is_some(), forms: e.msgstr.clone() })
            })
            .collect();
        Ok(Catalog { rule, messages })
    }

    pub fn plural_rule(&self) -> PluralRule {
        self.rule
    }

    /// The translation of a message, if there is one.
    pub fn get(&self, msgctxt: Option<&str>, msgid: &str) -> Option<&str> {
        let m = self.messages.get(&(msgctxt.map(str::to_string), msgid.to_string()))?;
        (!m.plural).then(|| m.forms.first().map(String::as_str)).flatten().filter(|s| !s.is_empty())
    }

    /// The translation of a plural message for a count, if there is one.
    pub fn get_plural(&self, msgctxt: Option<&str>, singular: &str, n: i64) -> Option<&str> {
        let m = self.messages.get(&(msgctxt.map(str::to_string), singular.to_string()))?;
        if !m.plural {
            return None;
        }
        m.forms.get(self.rule.index(n)).map(String::as_str).filter(|s| !s.is_empty())
    }

    /// How many messages are translated.
    pub fn len(&self) -> usize {
        self.messages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }
}

/// The catalog of `.po` text; a damaged one gives English (no translations), never missing
/// text. The test `embedded_catalogs_parse` keeps a damaged catalog from shipping.
fn catalog_or_english(text: &str) -> Catalog {
    Catalog::from_po(text).unwrap_or_else(|_| Catalog::empty())
}

fn catalogs() -> &'static HashMap<&'static str, Catalog> {
    static CATALOGS: OnceLock<HashMap<&'static str, Catalog>> = OnceLock::new();
    CATALOGS.get_or_init(|| EMBEDDED.iter().map(|(code, text)| (*code, catalog_or_english(text))).collect())
}

/// A language code Recomp Hub can show: an offered language, the pseudo-locale, else English.
/// Accepts locale names too (`de_DE.UTF-8`, `fr-CA`).
pub fn resolve(code: &str) -> &'static str {
    if code.trim() == PSEUDO_LOCALE {
        return PSEUDO_LOCALE;
    }
    locale::language_of_locale(code)
        .and_then(|lang| LANGUAGES.iter().find(|l| l.code == lang))
        .map(|l| l.code)
        .unwrap_or(ENGLISH)
}

/// The system's language if it is offered, else English.
pub fn system_language() -> &'static str {
    locale::system_locale().map(|l| resolve(&l)).unwrap_or(ENGLISH)
}

/// The language to use: the player's choice (`HubSettings.language`), else the system's.
pub fn choose_language(setting: Option<&str>) -> &'static str {
    match setting.filter(|s| !s.trim().is_empty()) {
        Some(code) => resolve(code),
        None => system_language(),
    }
}

/// True when `RECOMP_HUB_PSEUDO_LOCALE=1` asks for the pseudo-locale.
pub fn pseudo_locale_requested() -> bool {
    std::env::var(PSEUDO_LOCALE_ENV).is_ok_and(|v| v.trim() == "1")
}

const PSEUDO_INDEX: usize = usize::MAX;
static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// Sets the language of `tr!`/`trn!` and returns the code actually used (English for one
/// without a catalog). Slint's bundled translation is selected separately by the app.
pub fn set_language(code: &str) -> &'static str {
    let resolved = resolve(code);
    CURRENT.store(language_index(resolved), Ordering::Relaxed);
    resolved
}

thread_local! {
    static THREAD: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

fn language_index(resolved: &str) -> usize {
    if resolved == PSEUDO_LOCALE { PSEUDO_INDEX } else { LANGUAGES.iter().position(|l| l.code == resolved).unwrap_or(0) }
}

/// For tests: sets the language of `tr!`/`trn!` on this thread only (`None` follows
/// [`set_language`] again), so a test can switch languages while other tests run in parallel.
/// The app itself uses [`set_language`].
pub fn set_thread_language(code: Option<&str>) -> Option<&'static str> {
    let resolved = code.map(resolve);
    THREAD.set(resolved.map(language_index));
    resolved
}

/// The language `tr!`/`trn!` use now.
pub fn current_language() -> &'static str {
    match THREAD.get().unwrap_or_else(|| CURRENT.load(Ordering::Relaxed)) {
        PSEUDO_INDEX => PSEUDO_LOCALE,
        i => LANGUAGES.get(i).map(|l| l.code).unwrap_or(ENGLISH),
    }
}

/// Translates a message into a given language (English text when there is no translation).
pub fn translate_in(language: &str, msgctxt: Option<&str>, msgid: &str) -> String {
    if language == PSEUDO_LOCALE {
        return pseudo(msgid);
    }
    catalogs().get(language).and_then(|c| c.get(msgctxt, msgid)).unwrap_or(msgid).to_string()
}

/// Translates a plural message into a given language.
pub fn translate_plural_in(language: &str, msgctxt: Option<&str>, singular: &str, plural: &str, n: i64) -> String {
    let english = if PluralRule::NotOne.index(n) == 0 { singular } else { plural };
    if language == PSEUDO_LOCALE {
        return pseudo(english);
    }
    catalogs().get(language).and_then(|c| c.get_plural(msgctxt, singular, n)).unwrap_or(english).to_string()
}

/// The launcher's own name in its texts.
pub const PRODUCT_NAME: &str = "Recomp Hub";

static LAUNCHER_NAME: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

/// Sets the name the launcher goes by for the open game ("<game> Launcher" or its `launcher_name`);
/// empty restores "Recomp Hub".
/// `tr!`/`trn!` then show it wherever their text names the launcher.
pub fn set_launcher_name(name: &str) {
    *LAUNCHER_NAME.write().unwrap_or_else(|e| e.into_inner()) = name.trim().to_string();
}

/// The name the launcher goes by: the one set for the open game, else "Recomp Hub".
pub fn launcher_name() -> String {
    let name = LAUNCHER_NAME.read().unwrap_or_else(|e| e.into_inner());
    if name.is_empty() { PRODUCT_NAME.to_string() } else { name.clone() }
}

/// Puts the launcher's name in place of "Recomp Hub" in a shown text.
pub fn with_launcher_name(text: String) -> String {
    let name = LAUNCHER_NAME.read().unwrap_or_else(|e| e.into_inner());
    if name.is_empty() || !text.contains(PRODUCT_NAME) { text } else { text.replace(PRODUCT_NAME, &name) }
}

/// Translates a message into the current language.
pub fn translate(msgctxt: Option<&str>, msgid: &str) -> String {
    with_launcher_name(translate_in(current_language(), msgctxt, msgid))
}

/// Translates a plural message into the current language.
pub fn translate_plural(msgctxt: Option<&str>, singular: &str, plural: &str, n: i64) -> String {
    with_launcher_name(translate_plural_in(current_language(), msgctxt, singular, plural, n))
}

/// A count for `trn!`: any integer.
pub trait Count {
    fn count(&self) -> i64;
}

macro_rules! impl_count {
    ($($t:ty),*) => {$(
        impl Count for $t {
            fn count(&self) -> i64 {
                i64::try_from(*self).unwrap_or(i64::MAX)
            }
        }
    )*};
}
impl_count!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

impl<T: Count + ?Sized> Count for &T {
    fn count(&self) -> i64 {
        (**self).count()
    }
}

/// Translates a message: `tr!("Play")`, `tr!("Hello {name}", name = x)`,
/// `tr!("context" => "Open")`. Placeholders are checked at compile time.
#[macro_export]
macro_rules! tr {
    ($ctx:literal => $msgid:literal $(, $name:ident = $value:expr)* $(,)?) => {{
        const {
            if let ::core::option::Option::Some(e) =
                $crate::placeholders::check(&[$msgid], &[$(::core::stringify!($name)),*], false)
            {
                ::core::panic!("{}", e)
            }
        };
        $crate::format_named(
            &$crate::translate(::core::option::Option::Some($ctx), $msgid),
            &[$((::core::stringify!($name), &$value as &dyn ::core::fmt::Display)),*],
        )
    }};
    ($msgid:literal $(, $name:ident = $value:expr)* $(,)?) => {{
        const {
            if let ::core::option::Option::Some(e) =
                $crate::placeholders::check(&[$msgid], &[$(::core::stringify!($name)),*], false)
            {
                ::core::panic!("{}", e)
            }
        };
        $crate::format_named(
            &$crate::translate(::core::option::Option::None, $msgid),
            &[$((::core::stringify!($name), &$value as &dyn ::core::fmt::Display)),*],
        )
    }};
}

/// Translates a plural message: `trn!("{n} mod", "{n} mods", count)`, with more named values
/// after the count. `{n}` is the count. Placeholders are checked at compile time.
#[macro_export]
macro_rules! trn {
    ($ctx:literal => $one:literal, $many:literal, $n:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        const {
            if let ::core::option::Option::Some(e) =
                $crate::placeholders::check(&[$one, $many], &[$(::core::stringify!($name)),*], true)
            {
                ::core::panic!("{}", e)
            }
        };
        let __hub_i18n_n = $n;
        $crate::format_named(
            &$crate::translate_plural(
                ::core::option::Option::Some($ctx),
                $one,
                $many,
                $crate::Count::count(&__hub_i18n_n),
            ),
            &[("n", &__hub_i18n_n as &dyn ::core::fmt::Display) $(, (::core::stringify!($name), &$value as &dyn ::core::fmt::Display))*],
        )
    }};
    ($one:literal, $many:literal, $n:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        const {
            if let ::core::option::Option::Some(e) =
                $crate::placeholders::check(&[$one, $many], &[$(::core::stringify!($name)),*], true)
            {
                ::core::panic!("{}", e)
            }
        };
        let __hub_i18n_n = $n;
        $crate::format_named(
            &$crate::translate_plural(::core::option::Option::None, $one, $many, $crate::Count::count(&__hub_i18n_n)),
            &[("n", &__hub_i18n_n as &dyn ::core::fmt::Display) $(, (::core::stringify!($name), &$value as &dyn ::core::fmt::Display))*],
        )
    }};
}

#[cfg(test)]
mod tests;
