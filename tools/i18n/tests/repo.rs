//! The translation check of this repository, run by `cargo test`: CI fails when a string is
//! added without running `cargo run -p hub-i18n-tool -- extract` (or `merge`), or a catalog
//! is broken. Untranslated messages are printed as counts, not failures.

use std::path::PathBuf;

#[test]
fn repository_translations_are_consistent() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let report = hub_i18n_tool::check(&root);
    for c in &report.coverage {
        println!("{}: {}/{} translated", c.language, c.translated, c.total);
    }
    assert!(report.errors.is_empty(), "translation check failed:\n{}", report.errors.join("\n"));
}

/// Safety-relevant words keep one translation on every screen, so a player who reads
/// "deleted for good" on a button reads the same words in its confirmation and its result.
/// (English term, then the words each translation must contain, compared without case; `|`
/// separates accepted forms.)
const SAFETY_GLOSSARY: &[(&str, [(&str, &str); 4])] = &[
    ("Safe Mode", [("de", "abgesichert"), ("es", "modo seguro"), ("fr", "mode sans échec"), ("it", "modalità provvisoria")]),
    ("for good", [("de", "endgültig"), ("es", "definitiva"), ("fr", "définitiv"), ("it", "per sempre")]),
    ("Removed mods", [("de", "entfernte mods"), ("es", "mods quitados"), ("fr", "mods retirés"), ("it", "mod rimossi")]),
    ("not deleted", [("de", "nicht gelöscht"), ("es", "no se elimina|no eliminad"), ("fr", "sans être supprimé|pas supprimé"), ("it", "non eliminat")]),
    ("cannot be undone", [("de", "nicht rückgängig"), ("es", "no se puede deshacer"), ("fr", "irréversible"), ("it", "non si può annullare")]),
    ("Voluntary", [("de", "freiwillig"), ("es", "voluntario"), ("fr", "facultatif"), ("it", "facoltativo")]),
    ("Nothing is sent", [("de", "nichts gesendet"), ("es", "no se envía nada"), ("fr", "rien n'est envoyé"), ("it", "non viene inviato nulla")]),
    ("sends nothing", [("de", "sendet nichts"), ("es", "envía nada"), ("fr", "n'envoie rien"), ("it", "non invia nulla")]),
    ("opens no ports", [("de", "keine ports"), ("es", "no abre puertos"), ("fr", "aucun port"), ("it", "non apre porte")]),
    ("Nothing is installed without your choice", [("de", "ohne deine wahl"), ("es", "sin que lo elijas"), ("fr", "sans votre accord"), ("it", "senza il tuo consenso")]),
];

#[test]
fn safety_words_are_translated_the_same_everywhere() {
    use hub_i18n::po;
    let mut problems = Vec::new();
    for (lang, text) in hub_i18n::EMBEDDED {
        let file = po::parse(text).unwrap();
        for (english, words) in SAFETY_GLOSSARY {
            let word = words.iter().find(|(l, _)| l == lang).map(|(_, w)| *w).unwrap_or_else(|| panic!("{lang} missing for {english}"));
            for e in file.active().filter(|e| e.msgid.contains(english) && e.is_translated()) {
                for s in &e.msgstr {
                    if !word.split('|').any(|w| s.to_lowercase().contains(w)) {
                        problems.push(format!("{lang}: {:?} -> {s:?} does not say {word:?}", e.msgid));
                    }
                }
            }
        }
    }
    assert!(problems.is_empty(), "safety words differ:\n{}", problems.join("\n"));
}
