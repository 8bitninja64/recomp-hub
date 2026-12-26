use super::*;

const GERMAN: &str = r#"msgid ""
msgstr ""
"Language: de\n"
"Plural-Forms: nplurals=2; plural=(n != 1);\n"

msgid "Play"
msgstr "Spielen"

msgid "Hello {name}"
msgstr "Hallo {name}"

msgctxt "verb"
msgid "Open"
msgstr "Öffnen"

msgid "Open"
msgstr "Offen"

msgid "Untranslated"
msgstr ""

#, fuzzy
msgid "Fuzzy"
msgstr "Unscharf"

msgid "{n} mod"
msgid_plural "{n} mods"
msgstr[0] "{n} Mod"
msgstr[1] "{n} Mods"

msgid "{n} file"
msgid_plural "{n} files"
msgstr[0] "{n} Datei"
msgstr[1] ""

#~ msgid "Gone"
#~ msgstr "Weg"
"#;

#[test]
fn lookups_and_fallback_to_english() {
    let c = Catalog::from_po(GERMAN).unwrap();
    assert_eq!(c.get(None, "Play"), Some("Spielen"));
    assert_eq!(c.get(Some("verb"), "Open"), Some("Öffnen"));
    assert_eq!(c.get(None, "Open"), Some("Offen"));
    assert_eq!(c.get(Some("other"), "Open"), None);
    // Missing, empty, fuzzy and obsolete entries are not translations.
    assert_eq!(c.get(None, "Missing"), None);
    assert_eq!(c.get(None, "Untranslated"), None);
    assert_eq!(c.get(None, "Fuzzy"), None);
    assert_eq!(c.get(None, "Gone"), None);
    // A plural entry is not a singular translation, and the reverse.
    assert_eq!(c.get(None, "{n} mod"), None);
    assert_eq!(c.get_plural(None, "Play", 2), None);
    assert_eq!(c.get_plural(None, "{n} mod", 1), Some("{n} Mod"));
    assert_eq!(c.get_plural(None, "{n} mod", 0), Some("{n} Mods"));
    // A partly translated plural is untranslated as a whole.
    assert_eq!(c.get_plural(None, "{n} file", 1), None);
}

/// A translation whose placeholders do not match its source would show a raw `{name}` or lose
/// a value: such an entry is left out, so that message falls back to English.
#[test]
fn a_translation_with_wrong_placeholders_falls_back_to_english() {
    let po = "msgid \"\"\nmsgstr \"Plural-Forms: nplurals=2; plural=(n != 1);\\n\"\n\n\
              msgid \"Hello {name}\"\nmsgstr \"Hallo {nom}\"\n\n\
              msgid \"Deleted {name}\"\nmsgstr \"Gelöscht\"\n\n\
              msgid \"Lone\"\nmsgstr \"Einsam {\"\n\n\
              msgid \"Good {name}\"\nmsgstr \"Gut {name}\"\n\n\
              msgid \"{n} mod in {game}\"\nmsgid_plural \"{n} mods in {game}\"\n\
              msgstr[0] \"Ein Mod in {game}\"\nmsgstr[1] \"{n} Mods in {spiel}\"\n\n\
              msgid \"{n} file\"\nmsgid_plural \"{n} files\"\nmsgstr[0] \"Eine Datei\"\nmsgstr[1] \"{n} Dateien\"\n\n\
              msgid \"{} of {}\"\nmsgstr \"{} von {}\"\n";
    let c = Catalog::from_po(po).unwrap();
    assert_eq!(c.get(None, "Hello {name}"), None, "a renamed placeholder");
    assert_eq!(c.get(None, "Deleted {name}"), None, "a dropped placeholder");
    assert_eq!(c.get(None, "Lone"), None, "a lone brace");
    assert_eq!(c.get(None, "Good {name}"), Some("Gut {name}"));
    assert_eq!(c.get_plural(None, "{n} mod in {game}", 1), None, "one bad form drops the whole entry");
    // {n} may be left out of a form (German form 0 is only ever 1).
    assert_eq!(c.get_plural(None, "{n} file", 1), Some("Eine Datei"));
    assert_eq!(c.get(None, "{} of {}"), Some("{} von {}"));
}

/// A damaged catalog cannot ship (`embedded_catalogs_parse`, the repository check, and
/// slint-build's own parser fail first); if one did, its language would be all English.
#[test]
fn a_damaged_catalog_gives_english() {
    for damaged in [
        "msgid \"Play\"\n",
        "msgid \"Play\"\nmsgstr \"Spielen\n",
        "msgid \"Play\"\nmsgstr \"Spielen\"\n\nmsgid \"Play\"\nmsgstr \"Nochmal\"\n",
        "msgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr \"x\"\n",
    ] {
        assert!(Catalog::from_po(damaged).is_err(), "{damaged}");
        let c = catalog_or_english(damaged);
        assert!(c.is_empty(), "{damaged}");
        assert_eq!(c.get(None, "Play"), None);
    }
    assert_eq!(catalog_or_english(GERMAN).get(None, "Play"), Some("Spielen"));
}

#[test]
fn french_plural_rule_from_the_header() {
    let fr = "msgid \"\"\nmsgstr \"Plural-Forms: nplurals=2; plural=(n > 1);\\n\"\n\n\
              msgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr[0] \"{n} mod (fr)\"\nmsgstr[1] \"{n} mods (fr)\"\n";
    let c = Catalog::from_po(fr).unwrap();
    assert_eq!(c.plural_rule(), PluralRule::GreaterThanOne);
    assert_eq!(c.get_plural(None, "{n} mod", 0), Some("{n} mod (fr)"));
    assert_eq!(c.get_plural(None, "{n} mod", 2), Some("{n} mods (fr)"));

    // An unknown rule falls back to English.
    let odd = fr.replace("plural=(n > 1)", "plural=(n%10==1 ? 0 : 1)");
    let c = Catalog::from_po(&odd).unwrap();
    assert_eq!(c.plural_rule(), PluralRule::NotOne);
    assert_eq!(c.get_plural(None, "{n} mod", 0), Some("{n} mods (fr)"));
}

#[test]
fn embedded_catalogs_parse() {
    for (code, text) in EMBEDDED {
        let file = po::parse(text).unwrap_or_else(|e| panic!("{code}: {e}"));
        assert_eq!(file.header_field("Language"), Some(*code));
        let rule = file.header_field("Plural-Forms").and_then(PluralRule::from_header);
        assert_eq!(rule, Some(PluralRule::for_language(code)), "{code}");
    }
    // No shipped translation is dropped for a placeholder mismatch (that would be silent
    // English; `hub-i18n-tool check` names the entry).
    for (code, text) in EMBEDDED {
        let file = po::parse(text).unwrap();
        let translated = file.active().filter(|e| e.is_translated()).count();
        assert_eq!(Catalog::from_po(text).unwrap().len(), translated, "{code}");
    }
    // Every offered language but English has a catalog, and the reverse.
    let offered: Vec<&str> = LANGUAGES.iter().map(|l| l.code).filter(|c| *c != ENGLISH).collect();
    let embedded: Vec<&str> = EMBEDDED.iter().map(|(c, _)| *c).collect();
    assert_eq!(offered, embedded);
}

#[test]
fn language_resolution() {
    assert_eq!(resolve("de"), "de");
    assert_eq!(resolve("de_DE.UTF-8"), "de");
    assert_eq!(resolve("fr-CA"), "fr");
    assert_eq!(resolve("C"), ENGLISH);
    assert_eq!(resolve("POSIX"), ENGLISH);
    assert_eq!(resolve(""), ENGLISH);
    assert_eq!(resolve("pt_BR"), ENGLISH, "a language without a translation is English");
    assert_eq!(resolve(PSEUDO_LOCALE), PSEUDO_LOCALE);
    assert_eq!(choose_language(Some("it")), "it");
    assert_eq!(choose_language(Some("pt")), ENGLISH);
    // The system language, whatever it is here, resolves to an offered language.
    let system = choose_language(None);
    assert!(LANGUAGES.iter().any(|l| l.code == system));
}

#[test]
fn translate_in_falls_back_to_english_and_never_to_empty() {
    // The shipped catalogs may not have these strings; English comes back either way.
    for lang in ["en", "de", "fr", "es", "it", "pt", "x-unknown"] {
        let text = translate_in(lang, None, "A message no catalog has");
        assert_eq!(text, "A message no catalog has");
        assert_eq!(translate_plural_in(lang, None, "{n} thing", "{n} things", 1), "{n} thing");
        assert_eq!(translate_plural_in(lang, None, "{n} thing", "{n} things", 0), "{n} things");
    }
    assert_eq!(translate_in(PSEUDO_LOCALE, None, "Play Game"), "[Ƥŀåý Ĝåɱé ~~~~]");
    assert_eq!(translate_plural_in(PSEUDO_LOCALE, None, "{n} mod", "{n} mods", 1), "[{n} ɱöð ~~~]");
}

/// The only test that changes the global language (tests run in parallel).
#[test]
fn macros_and_the_current_language() {
    assert_eq!(set_language("de_DE.UTF-8"), "de");
    assert_eq!(current_language(), "de");
    assert_eq!(set_language("pt_BR"), ENGLISH);
    assert_eq!(current_language(), ENGLISH);

    let name = String::from("Ada");
    assert_eq!(tr!("Plain text"), "Plain text");
    assert_eq!(tr!("Hello {name}", name = name), "Hello Ada");
    assert_eq!(tr!("{a} and {b}", b = 2, a = "one",), "one and 2");
    assert_eq!(tr!("menu" => "Open {file}", file = "x.iso"), "Open x.iso");
    assert_eq!(tr!("Braces {{kept}}"), "Braces {kept}");

    assert_eq!(trn!("{n} mod", "{n} mods", 1), "1 mod");
    assert_eq!(trn!("{n} mod", "{n} mods", 0usize), "0 mods");
    let count: u64 = 3;
    assert_eq!(trn!("{n} mod in {game}", "{n} mods in {game}", count, game = "Demo"), "3 mods in Demo");
    assert_eq!(trn!("ctx" => "One file", "{n} files", 1), "One file");

    set_language(PSEUDO_LOCALE);
    assert_eq!(tr!("Hello {name}", name = "Ada"), "[Ĥéŀŀö Ada ~~~~~]");
    assert_eq!(set_language("en"), ENGLISH);

    // A thread's own language wins on that thread only.
    assert_eq!(set_thread_language(Some("de_AT")), Some("de"));
    assert_eq!(current_language(), "de");
    std::thread::spawn(|| assert_eq!(current_language(), ENGLISH)).join().unwrap();
    assert_eq!(set_thread_language(None), None);
    assert_eq!(current_language(), ENGLISH);
}
