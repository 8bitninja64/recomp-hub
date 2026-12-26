use super::*;
use crate::scan::{scan_rust, scan_slint};

fn ids(found: &[Found]) -> Vec<(Option<&str>, &str, Option<&str>, usize)> {
    found.iter().map(|f| (f.msgctxt.as_deref(), f.msgid.as_str(), f.msgid_plural.as_deref(), f.line)).collect()
}

const SLINT: &str = r#"// @tr("in a line comment") is not a message
/* @tr("in a block comment") neither */
export component Home inherits Rectangle {
    in property <int> count;
    Text { text: @tr("Play"); }
    Text { text: @tr ( "verb" => "Open" ); }
    Text { text: "not translated \"@tr(\"inside a string\")\""; }
    Text { text: @tr("{} of {}", 1, 2); }
    Text { text: @tr("{n} file" | "{n} files" % root.count); }
    Text { text: @tr("ctx" => "{n} mod" | "{n} mods" % count, root.count); }
    Text { text: @tr("Quote \" backslash \\ newline \n unicode \u{e9}"); }
    Text { text: "template \{ @tr("Inside a template") } end"; }
    Text { text: @tr("Play"); }
    Text { text: tr("not the at-form"); }
}
"#;

#[test]
fn slint_fixture() {
    let found = scan_slint("ui/home.slint", SLINT).unwrap();
    assert_eq!(
        ids(&found),
        vec![
            (None, "Play", None, 5),
            (Some("verb"), "Open", None, 6),
            (None, "{} of {}", None, 8),
            (None, "{n} file", Some("{n} files"), 9),
            (Some("ctx"), "{n} mod", Some("{n} mods"), 10),
            (None, "Quote \" backslash \\ newline \n unicode é", None, 11),
            (None, "Inside a template", None, 12),
            (None, "Play", None, 13),
        ]
    );
    assert_eq!(found[0].file, "ui/home.slint");
}

#[test]
fn slint_errors() {
    for (src, expected) in [
        ("x: @tr(some-property);", "plain string literal"),
        ("x: @tr(\"a \\{b}\");", "template"),
        ("x: @tr(\"a\" | \"b\");", "expected `%`"),
        ("x: \"never closed", "unterminated string"),
        ("x: @tr(\"bad \\q\");", "unknown escape"),
    ] {
        let e = scan_slint("a.slint", src).expect_err(src);
        assert!(e.message.contains(expected), "{src}: {e}");
    }
}

const RUST: &str = r##"// tr!("in a comment") is not a message
/// Doc: tr!("in a doc comment")
/* nested /* tr!("x") */ still a comment tr!("y") */
use hub_i18n::{tr, trn};
fn f<'a>(name: &'a str, n: usize) -> String {
    let _c = '"';
    let _e = '\'';
    let _s = "a string with tr!(\"inside\") in it";
    let _r = r#"raw "tr!("inside raw")" text"#;
    let _a = tr!("Hello {name}", name = name);
    let _b = hub_i18n::tr!("verb" => "Open");
    let _p = trn!("{n} mod", "{n} mods", n);
    let _q = trn!(
        "ctx" => "One file in {dir}",
        "{n} files in {dir}",
        n,
        dir = name,
    );
    let _raw = tr!(r"Raw \n stays");
    let _esc = tr!("Tab\tquote\" é\u{e9} \
                    continued");
    attr!("not a message");
    tr!("Hello {name}", name = "again")
}
"##;

#[test]
fn rust_fixture() {
    let found = scan_rust("src/main.rs", RUST).unwrap();
    assert_eq!(
        ids(&found),
        vec![
            (None, "Hello {name}", None, 10),
            (Some("verb"), "Open", None, 11),
            (None, "{n} mod", Some("{n} mods"), 12),
            (Some("ctx"), "One file in {dir}", Some("{n} files in {dir}"), 13),
            (None, "Raw \\n stays", None, 19),
            (None, "Tab\tquote\" éé continued", None, 20),
            (None, "Hello {name}", None, 23),
        ]
    );
}

#[test]
fn rust_errors() {
    for (src, expected) in [
        ("let x = tr!(TEXT);", "plain string literal"),
        ("let x = trn!(\"a\" \"b\", n);", "expected `,`"),
        ("let x = tr!(\"never closed);", "unterminated"),
        ("/* never closed", "unterminated comment"),
    ] {
        let e = scan_rust("a.rs", src).expect_err(src);
        assert!(e.message.contains(expected), "{src}: {e}");
    }
}

#[test]
fn messages_merge_uses_and_reject_conflicts() {
    let mut found = scan_rust("src/a.rs", "tr!(\"Play\"); trn!(\"{n} mod\", \"{n} mods\", n);").unwrap();
    found.extend(scan_slint("ui/b.slint", "x: @tr(\"Play\");").unwrap());
    let m = messages(&found).unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(m[0].refs, vec!["src/a.rs:1", "ui/b.slint:1"]);

    found.extend(scan_slint("ui/c.slint", "x: @tr(\"{n} mod\");").unwrap());
    let e = messages(&found).unwrap_err();
    assert!(e[0].contains("give one a context"), "{e:?}");

    let bad = scan_slint("ui/d.slint", "x: @tr(\"lone {\");").unwrap();
    assert!(messages(&bad).is_err());
}

#[test]
fn pot_rendering() {
    let found = scan_rust("src/a.rs", "tr!(\"ctx\" => \"Line\\nbreak\");\ntrn!(\"{n} mod\", \"{n} mods\", n);").unwrap();
    let pot = render_pot(&messages(&found).unwrap());
    assert!(pot.starts_with("# Recomp Hub interface text"));
    assert!(pot.contains("#: src/a.rs:1\nmsgctxt \"ctx\"\nmsgid \"\"\n\"Line\\n\"\n\"break\"\nmsgstr \"\"\n"), "{pot}");
    assert!(pot.contains("#: src/a.rs:2\nmsgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr[0] \"\"\nmsgstr[1] \"\"\n"));
    let parsed = po::parse(&pot).unwrap();
    assert_eq!(parsed.active().count(), 2);
    assert_eq!(parsed.header_field("Content-Type"), Some("text/plain; charset=UTF-8"));
}

#[test]
fn translator_notes_become_extracted_comments() {
    let rust = "// TRANSLATORS: the top of the file browser.\n\
                let a = tr!(\"Places\");\n\
                // TRANSLATORS: fills {when} in a sentence:\n\
                // \"Last checked {when}.\"\n\
                \n\
                let b = tr!(\"just now\");\n\
                let c = tr!(\"No note\");\n\
                // TRANSLATORS: too far away.\n\
                \n\n\n\n\
                let d = tr!(\"Far\");\n\
                // An ordinary comment\n\
                let e = tr!(\"Plain\");\n\
                let f = tr!(\"Places\");\n";
    let found = scan_rust("src/a.rs", rust).unwrap();
    let notes: Vec<(&str, Vec<String>)> = found.iter().map(|f| (f.msgid.as_str(), f.notes.clone())).collect();
    assert_eq!(
        notes,
        vec![
            ("Places", vec!["the top of the file browser.".to_string()]),
            ("just now", vec!["fills {when} in a sentence: \"Last checked {when}.\"".to_string()]),
            ("No note", vec![]),
            ("Far", vec![]),
            ("Plain", vec![]),
            ("Places", vec![]),
        ]
    );
    let slint = "// TRANSLATORS: a button.\nText { text: @tr(\"Play\"); }\n";
    assert_eq!(scan_slint("ui/a.slint", slint).unwrap()[0].notes, vec!["a button.".to_string()]);

    let pot = render_pot(&messages(&found).unwrap());
    assert!(pot.contains("#. the top of the file browser.\n#: src/a.rs:2\n#: src/a.rs:16\nmsgid \"Places\""), "{pot}");
    // A merged catalog keeps the note from the template.
    let merged = merge(&pot, &header("de", "nplurals=2; plural=(n != 1);")).unwrap();
    assert!(merged.contains("#. the top of the file browser.\n"), "{merged}");
}

const POT: &str = "msgid \"\"\nmsgstr \"\"\n\n\
                   msgid \"Hello {name}\"\nmsgstr \"\"\n\n\
                   msgid \"{} of {}\"\nmsgstr \"\"\n\n\
                   msgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr[0] \"\"\nmsgstr[1] \"\"\n\n\
                   msgid \"Untranslated\"\nmsgstr \"\"\n";

fn header(lang: &str, plural: &str) -> String {
    format!("msgid \"\"\nmsgstr \"\"\n\"Language: {lang}\\n\"\n\"Plural-Forms: {plural}\\n\"\n")
}

#[test]
fn a_good_catalog_passes_and_counts_untranslated() {
    let po = header("de", "nplurals=2; plural=(n != 1);")
        + "\nmsgid \"Hello {name}\"\nmsgstr \"Hallo {name}\"\n\
           \nmsgid \"{} of {}\"\nmsgstr \"{} von {}\"\n\
           \nmsgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr[0] \"Ein Mod\"\nmsgstr[1] \"{n} Mods\"\n\
           \n#~ msgid \"Old\"\n#~ msgstr \"Alt\"\n";
    let (errors, coverage) = check_po("de", POT, &po);
    assert_eq!(errors, Vec::<String>::new());
    assert_eq!(coverage, Coverage { language: "de".into(), translated: 3, total: 4 });

    // French with its own rule; header-only catalogs pass with nothing translated.
    let (errors, coverage) = check_po("fr", POT, &header("fr", "nplurals=2; plural=(n > 1);"));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(coverage.translated, 0);
}

fn errors_of(lang: &str, po: &str) -> Vec<String> {
    check_po(lang, POT, po).0
}

#[test]
fn checker_failures() {
    let de = header("de", "nplurals=2; plural=(n != 1);");
    let cases: Vec<(String, &str)> = vec![
        (de.clone() + "\nmsgid \"Gone from the sources\"\nmsgstr \"Weg\"\n", "stale msgid"),
        (de.clone() + "\nmsgid \"Hello {name}\"\nmsgstr \"Hallo {nom}\"\n", "placeholders"),
        (de.clone() + "\nmsgid \"Hello {name}\"\nmsgstr \"Hallo\"\n", "placeholders"),
        (de.clone() + "\nmsgid \"{} of {}\"\nmsgstr \"{} von\"\n", "placeholders"),
        (de.clone() + "\nmsgid \"Hello {name}\"\nmsgstr \"Hallo {name\"\n", "without"),
        (
            de.clone() + "\nmsgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr[0] \"{n} Mod\"\nmsgstr[1] \"{n} Mods\"\nmsgstr[2] \"{n} Modz\"\n",
            "3 plural forms",
        ),
        (de.clone() + "\nmsgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr[0] \"{n} Mod\"\n", "1 plural forms"),
        (de.clone() + "\nmsgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr[0] \"{n} Mod\"\nmsgstr[1] \"\"\n", "some plural forms are empty"),
        (de.clone() + "\nmsgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr[0] \"{n} Mod {x}\"\nmsgstr[1] \"{n} Mods {x}\"\n", "placeholders"),
        (de.clone() + "\nmsgid \"{n} mod\"\nmsgstr \"{n} Mod\"\n", "msgid_plural"),
        (header("de", "nplurals=2; plural=(n > 1);"), "Plural-Forms"),
        (header("de", "nplurals=3; plural=(n==1 ? 0 : 1);"), "Plural-Forms"),
        (header("fr", "nplurals=2; plural=(n != 1);"), "Language"),
        ("msgid \"a\"\n".to_string(), "no msgstr"),
    ];
    for (po, expected) in cases {
        let errors = errors_of("de", &po);
        assert!(errors.iter().any(|e| e.contains(expected)), "expected {expected:?} for\n{po}\ngot {errors:?}");
    }
    // The French rule in a French catalog, checked with the wrong language folder.
    let errors = errors_of("de", &header("de", "nplurals=2; plural=(n != 1);"));
    assert!(errors.is_empty());
}

/// A plural form used for more than one count must show the count. German form 0 is only
/// ever 1, so it may say "Ein Mod"; French form 0 is also used for 0, so "Un mod" would be
/// wrong there; every language's form 1 covers 0, 2, 3, ...
#[test]
fn plural_forms_that_cover_several_counts_show_the_count() {
    let plural = |lang: &str, rule: &str, one: &str, many: &str| {
        header(lang, rule) + &format!("\nmsgid \"{{n}} mod\"\nmsgid_plural \"{{n}} mods\"\nmsgstr[0] \"{one}\"\nmsgstr[1] \"{many}\"\n")
    };
    let de = "nplurals=2; plural=(n != 1);";
    let fr = "nplurals=2; plural=(n > 1);";
    assert_eq!(errors_of("de", &plural("de", de, "Ein Mod", "{n} Mods")), Vec::<String>::new());
    assert_eq!(errors_of("fr", &plural("fr", fr, "{n} mod", "{n} mods")), Vec::<String>::new());

    let errors = errors_of("fr", &plural("fr", fr, "Un mod", "{n} mods"));
    assert!(errors.iter().any(|e| e.contains("msgstr[0]") && e.contains("more than one count")), "{errors:?}");
    let errors = errors_of("de", &plural("de", de, "{n} Mod", "Viele Mods"));
    assert!(errors.iter().any(|e| e.contains("msgstr[1]") && e.contains("more than one count")), "{errors:?}");

    // English "The check is fine." / "All {n} checks are fine.": the singular has no {n}, but
    // French form 0 still needs it.
    let pot = "msgid \"\"\nmsgstr \"\"\n\nmsgid \"One check\"\nmsgid_plural \"{n} checks\"\nmsgstr[0] \"\"\nmsgstr[1] \"\"\n";
    let po = header("fr", fr) + "\nmsgid \"One check\"\nmsgid_plural \"{n} checks\"\nmsgstr[0] \"Une vérification\"\nmsgstr[1] \"{n} vérifications\"\n";
    assert!(check_po("fr", pot, &po).0.iter().any(|e| e.contains("more than one count")));
    let po = po.replace("Une vérification", "{n} vérification");
    assert_eq!(check_po("fr", pot, &po).0, Vec::<String>::new());
}

/// A line break at the start or end of the source text must be kept (gettext's `msgfmt -c`
/// rule): the code that joins these texts relies on it.
#[test]
fn line_breaks_at_the_edges_match_the_source() {
    let pot = "msgid \"\"\nmsgstr \"\"\n\nmsgid \"Title\\n\"\nmsgstr \"\"\n\nmsgid \"\\nTail\"\nmsgstr \"\"\n\nmsgid \"Mid\\ndle\"\nmsgstr \"\"\n";
    let de = header("de", "nplurals=2; plural=(n != 1);");
    let good = de.clone() + "\nmsgid \"Title\\n\"\nmsgstr \"Titel\\n\"\n\nmsgid \"\\nTail\"\nmsgstr \"\\nEnde\"\n\nmsgid \"Mid\\ndle\"\nmsgstr \"Mitte\"\n";
    assert_eq!(check_po("de", pot, &good).0, Vec::<String>::new());
    for bad in [
        de.clone() + "\nmsgid \"Title\\n\"\nmsgstr \"Titel\"\n",
        de.clone() + "\nmsgid \"\\nTail\"\nmsgstr \"Ende\"\n",
        de.clone() + "\nmsgid \"Mid\\ndle\"\nmsgstr \"Mitte\\n\"\n",
    ] {
        let errors = check_po("de", pot, &bad).0;
        assert!(errors.iter().any(|e| e.contains("line break")), "{bad}\n{errors:?}");
    }
}

/// Every syntax the app's sources use, in the shapes rustfmt and hand-written Slint produce.
#[test]
fn extractor_handles_every_syntax_in_use() {
    let rust = r##"fn f(name: &str, n: usize, e: &str) {
    let a = tr!(
        "Could not open {folder}: {error}",
        folder = format!("{}/{}", "a", name),
        error = e.replace('"', "'"),
    );
    let b = tr!("Outer {inner}", inner = tr!("Inner \"quoted\" text"));
    let c = trn![
        "ctx" =>
        "{n} file in {dir}",
        "{n} files in {dir}",
        n,
        dir = tr!("Home"),
    ];
    let d = tr! { "Braces form" };
    let e = some::path::tr!("Path form");
    let f = tr!("Ends with a brace {{}}");
    let g = tr!(r#"Raw with "quotes""#);
}
"##;
    let found = scan_rust("src/a.rs", rust).unwrap();
    assert_eq!(
        ids(&found),
        vec![
            (None, "Could not open {folder}: {error}", None, 2),
            (None, "Outer {inner}", None, 7),
            (None, "Inner \"quoted\" text", None, 7),
            (Some("ctx"), "{n} file in {dir}", Some("{n} files in {dir}"), 8),
            (None, "Home", None, 13),
            (None, "Braces form", None, 15),
            (None, "Path form", None, 16),
            (None, "Ends with a brace {{}}", None, 17),
            (None, "Raw with \"quotes\"", None, 18),
        ]
    );

    let slint = "Text {\n    text: @tr(\n        \"ctx\" =>\n        \"{n} mod with \\\"quotes\\\"\"\n        | \"{n} mods with \\\"quotes\\\"\"\n        % root.count,\n        root.count\n    );\n    accessible-label: @tr(\"{0}: {1}\", @tr(\"Nested\"), \"x\");\n}\n";
    let found = scan_slint("ui/a.slint", slint).unwrap();
    assert_eq!(
        ids(&found),
        vec![
            (Some("ctx"), "{n} mod with \"quotes\"", Some("{n} mods with \"quotes\""), 2),
            (None, "{0}: {1}", None, 9),
            (None, "Nested", None, 9),
        ]
    );
    // Slint refuses a line break inside a string literal; so does the extractor.
    assert!(scan_slint("ui/b.slint", "x: @tr(\"two\nlines\");").unwrap_err().message.contains("line break"));
}

#[test]
fn outdated_template() {
    let found = scan_rust("src/a.rs", "tr!(\"Play\");\ntr!(\"New\");").unwrap();
    let expected = render_pot(&messages(&found).unwrap());
    // References differ (code moved): still current.
    assert!(check_pot(&expected, &expected.replace("src/a.rs:1", "src/a.rs:40")).is_empty());

    let old = render_pot(&messages(&scan_rust("src/a.rs", "tr!(\"Play\");\ntr!(\"Removed\");").unwrap()).unwrap());
    let errors = check_pot(&expected, &old);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("out of date") && errors[0].contains("\"New\"") && errors[0].contains("\"Removed\""), "{errors:?}");
}

fn repo_fixture(rust: &str, slint: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join(APP_DIR);
    std::fs::create_dir_all(app.join("src/sub")).unwrap();
    std::fs::create_dir_all(app.join("ui")).unwrap();
    std::fs::write(app.join("src/sub/view.rs"), rust).unwrap();
    std::fs::write(app.join("ui/app.slint"), slint).unwrap();
    std::fs::write(app.join("ui/notes.txt"), "@tr(\"not a slint file\")").unwrap();
    for (lang, rule) in hub_i18n::EMBEDDED.iter().map(|(l, _)| (*l, PluralRule::for_language(l))) {
        let path = po_path(dir.path(), lang);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, header(lang, rule.header())).unwrap();
    }
    dir
}

#[test]
fn whole_repository_check_extract_and_merge() {
    let dir = repo_fixture("fn f() { tr!(\"Rust text\"); }", "x: @tr(\"Slint text\");");
    let root = dir.path();

    // No template yet.
    assert!(!check(root).errors.is_empty());

    let pot = expected_pot(root).unwrap();
    assert!(pot.contains("#: apps/recomp-hub/src/sub/view.rs:1\nmsgid \"Rust text\""));
    assert!(pot.contains("#: apps/recomp-hub/ui/app.slint:1\nmsgid \"Slint text\""));
    assert!(!pot.contains("not a slint file"));
    std::fs::write(pot_path(root), &pot).unwrap();
    let report = check(root);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.coverage.len(), 4);
    assert!(report.coverage.iter().all(|c| c.total == 2 && c.translated == 0));

    // A string added without extraction fails the check.
    std::fs::write(root.join(APP_DIR).join("ui/app.slint"), "x: @tr(\"Slint text\");\ny: @tr(\"Added\");").unwrap();
    let report = check(root);
    assert!(report.errors.iter().any(|e| e.contains("out of date") && e.contains("Added")), "{:?}", report.errors);

    // A catalog for a language hub-i18n does not embed fails too.
    let extra = po_path(root, "pt");
    std::fs::create_dir_all(extra.parent().unwrap()).unwrap();
    std::fs::write(&extra, header("pt", "nplurals=2; plural=(n != 1);")).unwrap();
    assert!(check(root).errors.iter().any(|e| e.contains("does not embed")));
}

#[test]
fn merge_keeps_translations_and_obsoletes_removed_messages() {
    let pot = "msgid \"\"\nmsgstr \"\"\n\n#: src/a.rs:1\nmsgid \"Keep\"\nmsgstr \"\"\n\n\
               #: src/a.rs:2\nmsgid \"New\"\nmsgstr \"\"\n\n\
               msgid \"{n} mod\"\nmsgid_plural \"{n} mods\"\nmsgstr[0] \"\"\nmsgstr[1] \"\"\n\n\
               msgid \"Back\"\nmsgstr \"\"\n";
    let po = "# Glossary: keep me\nmsgid \"\"\nmsgstr \"\"\n\"Language: fr\\n\"\n\"Plural-Forms: nplurals=2; plural=(n > 1);\\n\"\n\n\
              # translator note\n#, fuzzy\n#: src/old.rs:9\nmsgid \"Keep\"\nmsgstr \"Garder\"\n\n\
              msgid \"Removed\"\nmsgstr \"Supprimé\"\n\n\
              #~ msgid \"Back\"\n#~ msgstr \"Retour\"\n";
    let merged = merge(pot, po).unwrap();
    let file = po::parse(&merged).unwrap();
    assert_eq!(file.header.as_ref().unwrap().comments, vec!["# Glossary: keep me"]);
    let keep = file.find(None, "Keep").unwrap();
    assert_eq!(keep.msgstr, vec!["Garder"]);
    assert!(keep.fuzzy);
    assert_eq!(keep.comments, vec!["# translator note", "#, fuzzy", "#: src/a.rs:1"]);
    assert_eq!(file.find(None, "New").unwrap().msgstr, vec![""]);
    assert_eq!(file.find(None, "{n} mod").unwrap().msgstr, vec!["", ""]);
    assert_eq!(file.find(None, "Back").unwrap().msgstr, vec!["Retour"], "revived from obsolete");
    assert!(file.find(None, "Removed").is_none());
    assert!(file.entries.iter().any(|e| e.obsolete && e.msgid == "Removed"));
    assert_eq!(file.entries.iter().filter(|e| e.msgid == "Back").count(), 1);
    let (errors, coverage) = check_po("fr", pot, &merged);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(coverage.translated, 1);
    // Merging again changes nothing.
    assert_eq!(merge(pot, &merged).unwrap(), merged);
}
