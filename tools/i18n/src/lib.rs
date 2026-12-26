//! Recomp Hub's translation tool.
//!
//! - `extract`: writes `apps/recomp-hub/translations/recomp-hub.pot` from every `@tr(...)` in
//!   `apps/recomp-hub/ui/**/*.slint` and every `tr!`/`trn!` in `apps/recomp-hub/src/**/*.rs`.
//! - `merge`: extract, then bring every `.po` in line with the template (new messages added
//!   untranslated, removed ones kept as obsolete `#~` entries, translations kept).
//! - `check`: fails on a stale msgid, a placeholder mismatch, a plural form without `{n}` that
//!   the language uses for several counts, a line break at the start or end that differs from
//!   the source, a wrong plural count, a wrong header or an out-of-date template. Untranslated
//!   messages are counted, not failures.
//!   Runs as a `cargo test` of this crate (`tests/repo.rs`).
//! - `pseudo`: writes the pseudo-locale catalog for layout tests.

pub mod scan;

use hub_i18n::PluralRule;
use hub_i18n::placeholders::placeholders;
use hub_i18n::po::{self, Entry, PoFile};
use scan::Found;
use std::path::{Path, PathBuf};

pub use hub_i18n::DOMAIN;

/// Where the app's files are, relative to the repository root.
pub const APP_DIR: &str = "apps/recomp-hub";

/// A message of the template, with where it is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub msgctxt: Option<String>,
    pub msgid: String,
    pub msgid_plural: Option<String>,
    /// `file:line` references.
    pub refs: Vec<String>,
    /// Translator notes (`// TRANSLATORS:` comments), each once.
    pub notes: Vec<String>,
}

pub fn translations_dir(root: &Path) -> PathBuf {
    root.join(APP_DIR).join("translations")
}

pub fn pot_path(root: &Path) -> PathBuf {
    translations_dir(root).join(format!("{DOMAIN}.pot"))
}

pub fn po_path(root: &Path, language: &str) -> PathBuf {
    translations_dir(root).join(language).join("LC_MESSAGES").join(format!("{DOMAIN}.po"))
}

fn files_with_extension(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            files_with_extension(&path, ext, out)?;
        } else if path.extension().is_some_and(|e| e == ext) {
            out.push(path);
        }
    }
    Ok(())
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// Every message use in the app's sources, in file-name order.
pub fn collect(root: &Path) -> Result<Vec<Found>, Vec<String>> {
    let app = root.join(APP_DIR);
    let mut files = Vec::new();
    let mut errors = Vec::new();
    for (dir, ext) in [(app.join("src"), "rs"), (app.join("ui"), "slint")] {
        if let Err(e) = files_with_extension(&dir, ext, &mut files) {
            errors.push(format!("{}: {e}", dir.display()));
        }
    }
    let mut files: Vec<(String, PathBuf)> = files.into_iter().map(|p| (relative(root, &p), p)).collect();
    files.sort();
    let mut found = Vec::new();
    for (name, path) in files {
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                errors.push(format!("{name}: {e}"));
                continue;
            }
        };
        let result = if name.ends_with(".rs") { scan::scan_rust(&name, &text) } else { scan::scan_slint(&name, &text) };
        match result {
            Ok(f) => found.extend(f),
            Err(e) => errors.push(e.to_string()),
        }
    }
    if errors.is_empty() { Ok(found) } else { Err(errors) }
}

/// Merges uses into messages (first use first). Fails when one msgid is used both as a plural
/// and a singular (or with two plurals), or has a broken placeholder.
pub fn messages(found: &[Found]) -> Result<Vec<Message>, Vec<String>> {
    let mut out: Vec<Message> = Vec::new();
    let mut errors = Vec::new();
    for f in found {
        let reference = format!("{}:{}", f.file, f.line);
        for text in std::iter::once(&f.msgid).chain(f.msgid_plural.iter()) {
            if let Err(e) = placeholders(text) {
                errors.push(format!("{reference}: {text:?}: {e}"));
            }
        }
        if f.msgid.is_empty() {
            errors.push(format!("{reference}: an empty message"));
            continue;
        }
        match out.iter_mut().find(|m| m.msgctxt == f.msgctxt && m.msgid == f.msgid) {
            Some(m) if m.msgid_plural != f.msgid_plural => errors.push(format!(
                "{reference}: {:?} is used with plural {:?} here and {:?} at {}; give one a context",
                f.msgid, f.msgid_plural, m.msgid_plural, m.refs[0]
            )),
            Some(m) => {
                m.refs.push(reference);
                for note in &f.notes {
                    if !m.notes.contains(note) {
                        m.notes.push(note.clone());
                    }
                }
            }
            None => out.push(Message {
                msgctxt: f.msgctxt.clone(),
                msgid: f.msgid.clone(),
                msgid_plural: f.msgid_plural.clone(),
                refs: vec![reference],
                notes: f.notes.clone(),
            }),
        }
    }
    if errors.is_empty() { Ok(out) } else { Err(errors) }
}

const POT_HEADER: &str = "# Recomp Hub interface text: the template for translations.\n\
# Generated by `cargo run -p hub-i18n-tool -- extract`. Do not edit by hand.\n\
msgid \"\"\n\
msgstr \"\"\n\
\"Project-Id-Version: recomp-hub\\n\"\n\
\"MIME-Version: 1.0\\n\"\n\
\"Content-Type: text/plain; charset=UTF-8\\n\"\n\
\"Content-Transfer-Encoding: 8bit\\n\"\n\
\"Plural-Forms: nplurals=INTEGER; plural=EXPRESSION;\\n\"\n";

/// The template text for the messages.
pub fn render_pot(messages: &[Message]) -> String {
    let mut out = String::from(POT_HEADER);
    for m in messages {
        out.push('\n');
        let entry = Entry {
            msgctxt: m.msgctxt.clone(),
            msgid: m.msgid.clone(),
            msgid_plural: m.msgid_plural.clone(),
            msgstr: if m.msgid_plural.is_some() { vec![String::new(); 2] } else { vec![String::new()] },
            indexed: m.msgid_plural.is_some(),
            comments: m.notes.iter().map(|n| format!("#. {n}")).chain(m.refs.iter().map(|r| format!("#: {r}"))).collect(),
            ..Default::default()
        };
        po::write_entry(&mut out, &entry);
    }
    out
}

/// The template as it should be now.
pub fn expected_pot(root: &Path) -> Result<String, Vec<String>> {
    let found = collect(root)?;
    Ok(render_pot(&messages(&found)?))
}

/// The languages with a catalog under `translations/`, sorted.
pub fn languages(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(translations_dir(root))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("LC_MESSAGES").join(format!("{DOMAIN}.po")).is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

type Key = (Option<String>, String);

fn key(e: &Entry) -> Key {
    (e.msgctxt.clone(), e.msgid.clone())
}

fn describe(e: &Entry) -> String {
    match &e.msgctxt {
        Some(c) => format!("{:?} (context {c:?})", e.msgid),
        None => format!("{:?}", e.msgid),
    }
}

fn sorted_placeholders(text: &str, drop_n: bool) -> Result<Vec<String>, String> {
    let mut p = placeholders(text)?;
    if drop_n {
        p.retain(|n| n != "n");
    }
    p.sort();
    Ok(p)
}

/// Compares the template with the sources' messages (references are not compared, so moving
/// code does not make the template out of date).
pub fn check_pot(expected: &str, actual: &str) -> Vec<String> {
    let parse = |text: &str, what: &str| po::parse(text).map_err(|e| format!("{what}: {e}"));
    let (expected, actual) = match (parse(expected, "generated template"), parse(actual, "recomp-hub.pot")) {
        (Ok(e), Ok(a)) => (e, a),
        (Err(e), _) | (_, Err(e)) => return vec![e],
    };
    let summary = |f: &PoFile| -> Vec<(Key, Option<String>)> { f.active().map(|e| (key(e), e.msgid_plural.clone())).collect() };
    let (want, have) = (summary(&expected), summary(&actual));
    if want == have {
        return Vec::new();
    }
    let missing: Vec<String> = want.iter().filter(|w| !have.contains(w)).map(|(k, _)| format!("{:?}", k.1)).collect();
    let extra: Vec<String> = have.iter().filter(|h| !want.contains(h)).map(|(k, _)| format!("{:?}", k.1)).collect();
    vec![format!(
        "recomp-hub.pot is out of date with the sources (run `cargo run -p hub-i18n-tool -- extract`): \
         missing [{}], no longer used [{}]{}",
        missing.join(", "),
        extra.join(", "),
        if missing.is_empty() && extra.is_empty() { ", order changed" } else { "" }
    )]
}

/// Untranslated messages of one catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    pub language: String,
    pub translated: usize,
    pub total: usize,
}

/// Checks one language's catalog against the template. Returns the errors and its coverage.
pub fn check_po(language: &str, pot: &str, po_text: &str) -> (Vec<String>, Coverage) {
    let mut errors = Vec::new();
    let mut coverage = Coverage { language: language.to_string(), translated: 0, total: 0 };
    let name = format!("{language}/LC_MESSAGES/{DOMAIN}.po");
    let template = match po::parse(pot) {
        Ok(t) => t,
        Err(e) => return (vec![format!("recomp-hub.pot: {e}")], coverage),
    };
    let file = match po::parse(po_text) {
        Ok(f) => f,
        Err(e) => return (vec![format!("{name}: {e}")], coverage),
    };

    if file.header_field("Language") != Some(language) {
        errors.push(format!("{name}: the Language header must be {language:?}, found {:?}", file.header_field("Language")));
    }
    let expected_rule = PluralRule::for_language(language);
    let rule = file.header_field("Plural-Forms").and_then(PluralRule::from_header);
    if rule != Some(expected_rule) {
        errors.push(format!(
            "{name}: Plural-Forms must be {:?} for this language, found {:?}",
            expected_rule.header(),
            file.header_field("Plural-Forms")
        ));
    }
    let forms = expected_rule.forms();

    for e in file.active() {
        let at = format!("{name}:{}: {}", e.line, describe(e));
        let Some(t) = template.find(e.msgctxt.as_deref(), &e.msgid) else {
            errors.push(format!("{at}: stale msgid, not in recomp-hub.pot (run `merge`, or remove it)"));
            continue;
        };
        if t.msgid_plural != e.msgid_plural {
            errors.push(format!("{at}: msgid_plural {:?} differs from the template's {:?}", e.msgid_plural, t.msgid_plural));
            continue;
        }
        if e.msgid_plural.is_some() && e.msgstr.len() != forms {
            errors.push(format!("{at}: {} plural forms, this language has {forms}", e.msgstr.len()));
            continue;
        }
        let filled = e.msgstr.iter().filter(|s| !s.is_empty()).count();
        if e.msgid_plural.is_some() && filled != 0 && filled != e.msgstr.len() {
            errors.push(format!("{at}: some plural forms are empty; fill all or none"));
        }
        // Placeholders must match the source text.
        let (reference, plural) = match &e.msgid_plural {
            Some(p) => (p.as_str(), true),
            None => (e.msgid.as_str(), false),
        };
        let source_has_n = plural
            && (placeholders(&e.msgid).unwrap_or_default().iter().any(|p| p == "n")
                || placeholders(reference).unwrap_or_default().iter().any(|p| p == "n"));
        let want = match sorted_placeholders(reference, plural) {
            Ok(w) => w,
            Err(err) => {
                errors.push(format!("{at}: source text: {err}"));
                continue;
            }
        };
        for (i, s) in e.msgstr.iter().enumerate().filter(|(_, s)| !s.is_empty()) {
            let form = if e.indexed { format!("msgstr[{i}]") } else { "msgstr".to_string() };
            match sorted_placeholders(s, plural) {
                Err(err) => errors.push(format!("{at}: {form}: {err}")),
                Ok(have) if have != want => {
                    errors.push(format!("{at}: {form} has placeholders {have:?}, the source text has {want:?}"))
                }
                Ok(_) => {}
            }
            let has_n = placeholders(s).unwrap_or_default().iter().any(|p| p == "n");
            if plural && !source_has_n && has_n {
                errors.push(format!("{at}: {form} uses {{n}}, the source text does not"));
            }
            // A form used for several counts must show which (French form 0 is 0 and 1).
            if plural && source_has_n && !has_n && !expected_rule.single_count(i) {
                errors.push(format!("{at}: {form} has no {{n}}, but this language uses it for more than one count"));
            }
            // A line break at the start or end is part of the layout (gettext `msgfmt -c`).
            let source = if i == 0 { e.msgid.as_str() } else { reference };
            let edges = |t: &str| (t.starts_with('\n'), t.ends_with('\n'));
            if edges(s) != edges(source) {
                errors.push(format!("{at}: {form} starts or ends with a line break where the source text does not, or the reverse"));
            }
        }
    }

    for t in template.active() {
        coverage.total += 1;
        if file.find(t.msgctxt.as_deref(), &t.msgid).is_some_and(|e| e.is_translated()) {
            coverage.translated += 1;
        }
    }
    (errors, coverage)
}

/// The result of `check`.
#[derive(Debug, Default)]
pub struct Report {
    pub errors: Vec<String>,
    pub coverage: Vec<Coverage>,
}

/// Checks the template and every catalog of the repository at `root`.
pub fn check(root: &Path) -> Report {
    let mut report = Report::default();
    let pot = match std::fs::read_to_string(pot_path(root)) {
        Ok(t) => t,
        Err(e) => {
            report.errors.push(format!("{}: {e}", pot_path(root).display()));
            return report;
        }
    };
    match expected_pot(root) {
        Ok(expected) => report.errors.extend(check_pot(&expected, &pot)),
        Err(errors) => report.errors.extend(errors),
    }

    let found = languages(root);
    let embedded: Vec<&str> = hub_i18n::EMBEDDED.iter().map(|(c, _)| *c).collect();
    for lang in &found {
        if !embedded.contains(&lang.as_str()) {
            report.errors.push(format!(
                "translations/{lang}: Slint would bundle this language but hub-i18n does not embed it (add it to EMBEDDED and LANGUAGES)"
            ));
        }
    }
    for lang in &embedded {
        if !found.iter().any(|f| f == lang) {
            report.errors.push(format!("translations/{lang}/LC_MESSAGES/{DOMAIN}.po is missing"));
        }
    }
    for lang in &found {
        match std::fs::read_to_string(po_path(root, lang)) {
            Ok(text) => {
                let (errors, coverage) = check_po(lang, &pot, &text);
                report.errors.extend(errors);
                report.coverage.push(coverage);
            }
            Err(e) => report.errors.push(format!("{lang}: {e}")),
        }
    }
    report
}

/// Brings a catalog in line with the template: messages in template order, translations,
/// translator comments and flags kept, references from the template, new messages empty,
/// messages no longer used kept as obsolete `#~` entries.
pub fn merge(pot: &str, po_text: &str) -> Result<String, String> {
    let template = po::parse(pot).map_err(|e| format!("recomp-hub.pot: {e}"))?;
    let file = po::parse(po_text).map_err(|e| e.to_string())?;
    let forms = file.header_field("Plural-Forms").and_then(PluralRule::from_header).map_or(2, |r| r.forms());
    let mut entries = Vec::new();
    for t in template.active() {
        let mut comments: Vec<String> = Vec::new();
        // A message used again revives its obsolete translation.
        let previous = file
            .find(t.msgctxt.as_deref(), &t.msgid)
            .or_else(|| file.entries.iter().find(|e| e.obsolete && key(e) == key(t)));
        let mut entry = match previous {
            Some(old) => {
                comments.extend(old.comments.iter().filter(|c| *c == "#" || c.starts_with("# ") || c.starts_with("#,")).cloned());
                let mut e = old.clone();
                if e.msgid_plural != t.msgid_plural {
                    // The source changed between singular and plural: start this one again.
                    e.msgstr.clear();
                    e.fuzzy = false;
                    comments.retain(|c| !c.starts_with("#,"));
                }
                e
            }
            None => Entry::default(),
        };
        comments.extend(t.comments.iter().filter(|c| c.starts_with("#.") || c.starts_with("#:")).cloned());
        entry.msgctxt = t.msgctxt.clone();
        entry.msgid = t.msgid.clone();
        entry.msgid_plural = t.msgid_plural.clone();
        entry.indexed = t.msgid_plural.is_some();
        let count = if entry.indexed { forms } else { 1 };
        entry.msgstr.resize(count, String::new());
        entry.comments = comments;
        entry.obsolete = false;
        entries.push(entry);
    }
    for old in &file.entries {
        if old.obsolete {
            if template.find(old.msgctxt.as_deref(), &old.msgid).is_none() {
                entries.push(old.clone());
            }
        } else if template.find(old.msgctxt.as_deref(), &old.msgid).is_none() {
            let mut e = old.clone();
            e.obsolete = true;
            e.comments.retain(|c| c == "#" || c.starts_with("# ") || c.starts_with("#,"));
            entries.push(e);
        }
    }
    Ok(po::write(&PoFile { header: file.header, entries }))
}

#[cfg(test)]
mod tests;
