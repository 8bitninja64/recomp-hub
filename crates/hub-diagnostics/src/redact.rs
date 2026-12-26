//! Removing personal details from text that may be shared (on by default; the player sees the
//! result before saving).
//!
//! - the home folder path (any separator style, case-insensitive on Windows, and on Windows its
//!   8.3 short form such as `C:\Users\JOHNSM~1`) -> `~`
//! - the user name (from USERNAME / USER and the home folder's last component; only when at
//!   least 3 characters, whole-word matches) -> `<user>`
//! - IPv4 addresses except 127.x and 0.0.0.0, and IPv6 addresses except ::1 -> `<ip>`
//!   (version numbers such as 1.2.3.4 inside a word like "v1.2.3.4" or followed by more
//!   dot-number parts are NOT addresses: an address is exactly 4 parts, each 0-255, not
//!   preceded or followed by a letter, digit or '.')
//! - e-mail addresses -> `<email>`
//! - access tokens with a known prefix (`ghp_`, `github_pat_`, `glpat-`, `xoxb-` ...) -> `<hidden>`
//! - each chosen input path (the game disc) -> its file name only
//! - values of keys containing token, password, secret, key, auth (`name=value`, `name: value`)
//!   -> `<hidden>`
//!
//! - the player's online names (the game's settings file and Safe Mode restore, through
//!   [`Redactor::for_game`]; whole words, ASCII case ignored) -> `<name>`
//! - this PC's network adapter names (from `hub_core::net` when the redactor is made; whole
//!   words as plain text, ASCII case ignored; default names such as `Ethernet 2`, `Wi-Fi`,
//!   `eth0` and names shorter than 4 characters or with fewer than 2 letters/digits kept)
//!   -> `<adapter>`
//! - matches of the manifest's `[diagnostics] redact` patterns (game-specific secrets such as
//!   friend codes, through [`Redactor::for_game`]) -> `[redacted]`
//!
//! Order: inputs, home path, online names, adapter names, user name, known tokens, e-mail
//! addresses, IP addresses, secret values, and last the manifest patterns, all searched in the
//! same text (a pattern can only hide more; it cannot break a detail apart so that a built-in
//! rule misses it, and marks cannot pile up pattern after pattern).
//!
//! Details: an address followed by a '.' that ends a sentence ("... 10.0.0.2.") is still an
//! address; only '.' followed by a digit continues a version number. IPv6 needs at least two
//! colons, hex groups of at most 4 digits, at least two non-empty groups, and a hex letter, a
//! "::" or all eight groups (so times such as 12:30:45 are kept). Generic account names (user,
//! admin, root, deck, steam, ...), the placeholder words and names shorter than 3 characters
//! are not replaced as words: they identify nobody and would garble the text ("Steam Deck");
//! paths below the home folder are still replaced by `~`.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct Redactor {
    pub home: Option<PathBuf>,
    pub user: Option<String>,
    pub inputs: Vec<PathBuf>,
    /// The player's online names (`hub_core::online::names_to_hide`; filled by [`Redactor::for_game`]).
    pub names: Vec<String>,
    /// This PC's network adapter names (and Windows descriptions), read when the redactor is made
    /// ([`Redactor::from_env`], at report time): the game logs the adapter it binds.
    pub adapters: Vec<String>,
    /// The game manifest's `[diagnostics] redact` patterns (filled by [`Redactor::for_game`]).
    pub patterns: Vec<regex::Regex>,
}

/// Windows and Linux default adapter names (after trailing digits, spaces, '*' and '#' are cut):
/// they identify nobody and are common words in logs.
const GENERIC_ADAPTERS: &[&str] = &[
    "ethernet",
    "wi-fi",
    "wifi",
    "wlan",
    "lan",
    "eth",
    "lo",
    "local area connection",
    "wireless network connection",
    "bluetooth network connection",
];

/// Whether an adapter name or description is replaced: hideable as a word, not a default name,
/// at least 4 characters and at least 2 of them letters or digits. Shorter names ("Net", "VPN",
/// "wg0") identify nobody and are common log words; names of punctuation ("----") would hide
/// separator lines.
fn hideable_adapter(name: &str) -> bool {
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ' || c == '*' || c == '#');
    name.chars().count() >= 4
        && name.chars().filter(|c| c.is_alphanumeric()).count() >= 2
        && hideable(name)
        && !GENERIC_ADAPTERS.iter().any(|g| g.eq_ignore_ascii_case(base))
}

/// The adapter names and descriptions to hide, from [`hub_core::net`] (read-only, no traffic).
fn adapter_labels() -> Vec<String> {
    hub_core::net::labels()
}

/// Account names that are not personal and are common words.
const GENERIC_NAMES: &[&str] = &[
    "user", "users", "admin", "administrator", "root", "deck", "steam", "guest", "default", "public", "player",
    "owner", "home",
];

/// The words the redactor writes; a name equal to one would replace inside the placeholders.
const PLACEHOLDER_WORDS: &[&str] = &["user", "name", "ip", "email", "hidden", "adapter", "redacted"];

/// Whether `name` is replaced as a word: at least 3 characters, not generic, not a placeholder.
fn hideable(name: &str) -> bool {
    name.chars().count() >= 3 && !GENERIC_NAMES.iter().chain(PLACEHOLDER_WORDS).any(|g| g.eq_ignore_ascii_case(name))
}

impl Redactor {
    /// From the environment (home, user name) and the chosen inputs.
    pub fn from_env(inputs: Vec<PathBuf>) -> Redactor {
        let var = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let home = if cfg!(windows) { var("USERPROFILE").or_else(|| var("HOME")) } else { var("HOME") }
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let user = if cfg!(windows) { var("USERNAME").or_else(|| var("USER")) } else { var("USER").or_else(|| var("USERNAME")) }
            .or_else(|| home.as_deref().and_then(last_component));
        Redactor { home, user, inputs, names: Vec::new(), adapters: adapter_labels(), patterns: Vec::new() }
    }

    /// This redactor plus the game's online names ([`hub_core::online::names_to_hide`]: the
    /// settings file's name values, the one a Safe Mode restore in `hub_game_dir` puts back, and
    /// the user names cleaned by the game's name rule), and the manifest's `[diagnostics] redact`
    /// patterns.
    pub fn for_game(&self, ctx: &hub_core::GameContext, hub_game_dir: &Path) -> Redactor {
        let also: Vec<String> = self.user.iter().cloned().chain(self.home.as_deref().and_then(last_component)).collect();
        let mut out = self.clone();
        for name in hub_core::online::names_to_hide(ctx, hub_game_dir, &also) {
            if !out.names.contains(&name) {
                out.names.push(name);
            }
        }
        if let Some(diagnostics) = &ctx.manifest.diagnostics {
            for pattern in diagnostics.redact_patterns() {
                if !out.patterns.iter().any(|p| p.as_str() == pattern.as_str()) {
                    out.patterns.push(pattern);
                }
            }
        }
        out
    }

    pub fn redact(&self, text: &str) -> String {
        self.redact_with(text, cfg!(windows))
    }

    /// `paths_ci`: compare paths and the user name ignoring ASCII case (Windows).
    fn redact_with(&self, text: &str, paths_ci: bool) -> String {
        let mut out = text.to_string();

        // 1. Chosen inputs -> file name only (before the home folder: they often live below it).
        let mut inputs: Vec<(String, String)> = Vec::new();
        for input in &self.inputs {
            // The last component by the rules of the system being redacted for (`\` separates
            // only on Windows), not of the host, so Windows paths are handled on any host.
            let full = input.to_string_lossy();
            let separators: &[char] = if paths_ci { &['/', '\\'] } else { &['/'] };
            let name = full.trim_end_matches(separators).rsplit(separators).next().unwrap_or("").to_string();
            if name.is_empty() || name == "." || name == ".." {
                continue;
            }
            for form in path_forms(input) {
                if form.len() > name.len() {
                    inputs.push((form, name.clone()));
                }
            }
        }
        inputs.sort_by_key(|(form, _)| std::cmp::Reverse(form.len()));
        for (form, name) in &inputs {
            out = replace_matches(&out, form, name, paths_ci, |_, _| true, path_end_ok);
        }

        // 2. The home folder -> ~
        if let Some(home) = &self.home {
            let mut forms = path_forms(home);
            if paths_ci {
                // Windows also writes the profile folder as an 8.3 short name (JOHNSM~1).
                for short in short_home_paths(&home.to_string_lossy()) {
                    forms.extend(path_forms(Path::new(&short)));
                }
            }
            forms.retain(|f| f.len() >= 3);
            forms.sort_by_key(|f| std::cmp::Reverse(f.len()));
            for form in &forms {
                out = replace_matches(&out, form, "~", paths_ci, |_, _| true, path_end_ok);
            }
        }

        // 3. Online names, then the user name, as whole words -> <name>, <user> (an online name
        // often holds the user name: hidden whole first)
        let mut online: Vec<String> = Vec::new();
        for name in &self.names {
            let name = name.trim().to_string();
            if hideable(&name) && !online.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                online.push(name);
            }
        }
        online.sort_by_key(|n| std::cmp::Reverse(n.len()));
        let word_start = |text: &str, start: usize| !text[..start].chars().next_back().is_some_and(is_word_char);
        let word_end = |text: &str, end: usize| !text[end..].chars().next().is_some_and(is_word_char);
        for name in &online {
            out = replace_matches(&out, name, "<name>", true, word_start, word_end);
        }
        // Adapter names and descriptions (they may hold the user name: hidden whole first). A
        // name that starts or ends with a non-word character ("... [8056c2e2]") needs no
        // boundary on that side.
        let mut adapters: Vec<String> = Vec::new();
        for name in &self.adapters {
            let name = name.trim().to_string();
            if hideable_adapter(&name) && !adapters.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                adapters.push(name);
            }
        }
        adapters.sort_by_key(|n| std::cmp::Reverse(n.len()));
        for name in &adapters {
            let (first_word, last_word) =
                (name.chars().next().is_some_and(is_word_char), name.chars().next_back().is_some_and(is_word_char));
            out = replace_matches(
                &out,
                name,
                "<adapter>",
                true,
                |text, start| !first_word || word_start(text, start),
                |text, end| !last_word || word_end(text, end),
            );
        }
        let mut names: Vec<String> = Vec::new();
        for name in self.user.iter().cloned().chain(self.home.as_deref().and_then(last_component)) {
            let name = name.trim().to_string();
            if hideable(&name) && !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                names.push(name);
            }
        }
        names.sort_by_key(|n| std::cmp::Reverse(n.len()));
        for name in &names {
            out = replace_matches(&out, name, "<user>", paths_ci, word_start, word_end);
        }

        // 4. E-mail addresses (after tokens with a known prefix, which may stand before an '@'),
        // 5. IP addresses, 6. secret values.
        out = redact_known_tokens(&out);
        out = redact_emails(&out);
        out = redact_ipv4(&out);
        out = redact_ipv6(&out);
        out = redact_secrets(&out);

        // 7. The manifest's patterns -> [redacted], last: a pattern only ever hides more, so a
        // hostile one cannot split a detail the built-in rules would have found.
        redact_patterns(&out, &self.patterns)
    }
}

/// Replaces every match of any pattern with `[redacted]`. All patterns search the same text
/// (none sees another's mark, so the text cannot grow pass after pass); overlapping or touching
/// matches become one mark; empty matches are skipped, so nothing is inserted between
/// characters. Time: one linear search per pattern; memory: one flag per byte.
fn redact_patterns(text: &str, patterns: &[regex::Regex]) -> String {
    if patterns.is_empty() {
        return text.to_string();
    }
    let mut hidden = vec![false; text.len()];
    let mut any = false;
    for pattern in patterns {
        for m in pattern.find_iter(text).filter(|m| !m.is_empty()) {
            hidden[m.range()].fill(true);
            any = true;
        }
    }
    if !any {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        // Matches start and end on character boundaries, so every run does too.
        let run = hidden[i..].iter().position(|&h| h != hidden[i]).map_or(text.len(), |n| i + n);
        if hidden[i] {
            out.push_str("[redacted]");
        } else {
            out.push_str(&text[i..run]);
        }
        i = run;
    }
    out
}

/// The 8.3 short forms Windows gives a home folder whose last component is not a valid 8.3
/// name: `C:\Users\John Smith` -> `C:\Users\JOHNSM~1` (and `~2` to `~4`; later numbers use a
/// hash that cannot be predicted). Names with non-ASCII characters are left out (their short
/// form depends on the code page).
fn short_home_paths(home: &str) -> Vec<String> {
    let home = home.trim_end_matches(['/', '\\']);
    let Some(split) = home.rfind(['/', '\\']) else { return Vec::new() };
    let (parent, name) = (&home[..=split], &home[split + 1..]);
    if name.is_empty() || !name.is_ascii() {
        return Vec::new();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot + 1..]),
        _ => (name, ""),
    };
    let valid_83 = !name.contains(' ')
        && stem.len() <= 8
        && ext.len() <= 3
        && !stem.contains('.')
        && !name.contains(['+', ',', ';', '=', '[', ']']);
    if valid_83 {
        return Vec::new();
    }
    let clean = |s: &str| -> String {
        s.chars()
            .filter(|c| *c != ' ' && *c != '.')
            .map(|c| if "+,;=[]".contains(c) { '_' } else { c.to_ascii_uppercase() })
            .collect()
    };
    let base: String = clean(stem).chars().take(6).collect();
    if base.is_empty() {
        return Vec::new();
    }
    let ext: String = clean(ext).chars().take(3).collect();
    let ext = if ext.is_empty() { String::new() } else { format!(".{ext}") };
    (1..=4).map(|n| format!("{parent}{base}~{n}{ext}")).collect()
}

fn last_component(path: &Path) -> Option<String> {
    path.file_name().map(|n| n.to_string_lossy().into_owned())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A path match must not continue into a longer name ("C:\Users\bob" in "C:\Users\bobby").
fn path_end_ok(text: &str, end: usize) -> bool {
    !text[end..].chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

/// The ways a path appears in text: as is, with '/' or '\' separators, and JSON-escaped.
fn path_forms(path: &Path) -> Vec<String> {
    let raw = path.to_string_lossy();
    let base = raw.trim_end_matches(['/', '\\']).to_string();
    if base.is_empty() {
        return Vec::new();
    }
    let mut forms = vec![
        base.clone(),
        base.replace('\\', "/"),
        base.replace('/', "\\"),
        base.replace('/', "\\").replace('\\', "\\\\"),
    ];
    forms.sort();
    forms.dedup();
    forms
}

/// Replaces every match of `needle` (ASCII case ignored when `ci`) that passes both boundary
/// checks (given the whole text and the match start / end byte offsets).
fn replace_matches(
    text: &str,
    needle: &str,
    replacement: &str,
    ci: bool,
    start_ok: impl Fn(&str, usize) -> bool,
    end_ok: impl Fn(&str, usize) -> bool,
) -> String {
    let (hay, pat) = (text.as_bytes(), needle.as_bytes());
    if pat.is_empty() || hay.len() < pat.len() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    while i + pat.len() <= hay.len() {
        let window = &hay[i..i + pat.len()];
        let equal = if ci { window.eq_ignore_ascii_case(pat) } else { window == pat };
        if equal && text.is_char_boundary(i) && text.is_char_boundary(i + pat.len()) && start_ok(text, i) && end_ok(text, i + pat.len()) {
            out.push_str(&text[copied..i]);
            out.push_str(replacement);
            i += pat.len();
            copied = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// Rebuilds `text` replacing the byte ranges `found` returns for each position.
/// `found(text, i)` gives the end of a match starting at byte `i` (an ASCII char).
fn replace_scan(text: &str, replacement: &str, found: impl Fn(&str, usize) -> Option<usize>) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    while i < bytes.len() {
        if bytes[i].is_ascii()
            && let Some(end) = found(text, i)
        {
            out.push_str(&text[copied..i]);
            out.push_str(replacement);
            i = end;
            copied = end;
            continue;
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

fn prev_char(text: &str, i: usize) -> Option<char> {
    text[..i].chars().next_back()
}

fn next_char(text: &str, i: usize) -> Option<char> {
    text[i..].chars().next()
}

// ---- e-mail ----

fn is_local_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"._%+-".contains(&b)
}

fn is_domain_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'.' || b == b'-'
}

fn redact_emails(text: &str) -> String {
    replace_scan(text, "<email>", |text, i| {
        let b = text.as_bytes();
        // A match starts at the first character of the local part. A user name already
        // replaced in the local part ("<user>@example.com") still makes an address.
        let replaced_user = text[i..].starts_with("<user>");
        if !(replaced_user || is_local_char(b[i])) || b[i] == b'.' || (i > 0 && is_local_char(b[i - 1])) {
            return None;
        }
        let mut at = if replaced_user { i + "<user>".len() } else { i };
        while at < b.len() && is_local_char(b[at]) {
            at += 1;
        }
        if at >= b.len() || b[at] != b'@' || at == i || b[at - 1] == b'.' {
            return None;
        }
        let mut end = at + 1;
        while end < b.len() && is_domain_char(b[end]) {
            end += 1;
        }
        while end > at + 1 && (b[end - 1] == b'.' || b[end - 1] == b'-') {
            end -= 1;
        }
        let domain = &text[at + 1..end];
        let tld = domain.rsplit('.').next().unwrap_or("");
        let ok = domain.contains('.')
            && !domain.starts_with('.')
            && !domain.contains("..")
            && tld.len() >= 2
            && tld.bytes().all(|c| c.is_ascii_alphabetic());
        ok.then_some(end)
    })
}

// ---- IPv4 ----

/// Parses an IPv4 address starting at `i`. Returns the end and the four parts.
fn parse_ipv4(text: &str, i: usize) -> Option<(usize, [u32; 4])> {
    let b = text.as_bytes();
    let mut parts = [0u32; 4];
    let mut pos = i;
    for (n, part) in parts.iter_mut().enumerate() {
        if n > 0 {
            if pos >= b.len() || b[pos] != b'.' {
                return None;
            }
            pos += 1;
        }
        let start = pos;
        while pos < b.len() && b[pos].is_ascii_digit() && pos - start < 4 {
            pos += 1;
        }
        let digits = pos - start;
        if digits == 0 || digits > 3 {
            return None;
        }
        *part = text[start..pos].parse().ok()?;
        if *part > 255 {
            return None;
        }
    }
    Some((pos, parts))
}

fn redact_ipv4(text: &str) -> String {
    replace_scan(text, "<ip>", |text, i| {
        let b = text.as_bytes();
        if !b[i].is_ascii_digit() || prev_char(text, i).is_some_and(|c| c.is_alphanumeric() || c == '.') {
            return None;
        }
        let (end, parts) = parse_ipv4(text, i)?;
        // Not followed by a letter or digit, nor by '.' + digit (a longer version number).
        match next_char(text, end) {
            Some(c) if c.is_alphanumeric() => return None,
            Some('.') if b.get(end + 1).is_some_and(|c| c.is_ascii_digit()) => return None,
            _ => {}
        }
        let loopback = parts[0] == 127 || parts == [0, 0, 0, 0];
        (!loopback).then_some(end)
    })
}

// ---- IPv6 ----

fn redact_ipv6(text: &str) -> String {
    replace_scan(text, "<ip>", |text, i| {
        let b = text.as_bytes();
        let c = b[i];
        if !(c.is_ascii_hexdigit() || c == b':') {
            return None;
        }
        if prev_char(text, i).is_some_and(|p| p.is_alphanumeric() || p == '_' || p == ':' || p == '.') {
            return None;
        }
        let mut end = i;
        while end < b.len() && (b[end].is_ascii_hexdigit() || b[end] == b':') {
            end += 1;
        }
        if next_char(text, end).is_some_and(|n| n.is_alphanumeric() || n == '_') {
            return None;
        }
        is_ipv6(&text[i..end]).then_some(end)
    })
}

fn is_ipv6(s: &str) -> bool {
    if s.matches(':').count() < 2 || s.matches(":::").count() > 0 {
        return false;
    }
    let compressed = s.matches("::").count();
    if compressed > 1 {
        return false;
    }
    let core = s.replace("::", ":x:");
    let groups: Vec<&str> = core.split(':').filter(|g| !g.is_empty() && *g != "x").collect();
    // A lone ':' at either end is not part of an address ("a:b:c:" is not one).
    if compressed == 0 && (s.starts_with(':') || s.ends_with(':')) {
        return false;
    }
    if groups.len() < 2 || groups.len() > 8 || groups.iter().any(|g| g.len() > 4) {
        return false;
    }
    if compressed == 0 && groups.len() != 8 {
        return false;
    }
    let has_letter = s.bytes().any(|c| c.is_ascii_alphabetic());
    // Eight groups are an address even with digits only (2001:4860:4860:0:0:0:0:8888).
    if !(has_letter || compressed == 1 || groups.len() == 8) {
        return false;
    }
    // Loopback written in full.
    let values: Vec<u32> = groups.iter().filter_map(|g| u32::from_str_radix(g, 16).ok()).collect();
    let loopback = values.last() == Some(&1) && values[..values.len() - 1].iter().all(|v| *v == 0);
    !loopback
}

// ---- tokens with a known prefix ----

/// Prefixes of access tokens (GitHub, GitLab, Slack) and the fewest characters after them.
const TOKEN_PREFIXES: &[&str] = &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "glpat-", "xoxb-", "xoxp-"];
const TOKEN_MIN_BODY: usize = 20;

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn redact_known_tokens(text: &str) -> String {
    replace_scan(text, "<hidden>", |text, i| {
        let b = text.as_bytes();
        if i > 0 && is_token_char(b[i - 1]) {
            return None;
        }
        let prefix = TOKEN_PREFIXES.iter().find(|p| text[i..].starts_with(*p))?;
        let start = i + prefix.len();
        let mut end = start;
        while end < b.len() && is_token_char(b[end]) {
            end += 1;
        }
        (end - start >= TOKEN_MIN_BODY).then_some(end)
    })
}

// ---- secret values ----

const SECRET_WORDS: &[&str] = &["token", "password", "passwd", "secret", "key", "auth"];

/// Whether a key name looks like it holds a secret: one of its parts (split at non-alphanumeric
/// characters and lower-to-upper case changes) ends with a secret word, or starts with "auth".
fn is_secret_name(name: &str) -> bool {
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            prev_lower = false;
            continue;
        }
        if c.is_uppercase() && prev_lower && !current.is_empty() {
            parts.push(std::mem::take(&mut current));
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
        current.extend(c.to_lowercase());
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts.iter().any(|p| p == "pwd" || p.starts_with("auth") || SECRET_WORDS.iter().any(|w| p.ends_with(w)))
}

fn is_name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c == b'.'
}

fn redact_secrets(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        // A key name starts with a letter, not inside another name.
        if !b[i].is_ascii_alphabetic() || (i > 0 && is_name_char(b[i - 1])) {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < b.len() && is_name_char(b[end]) {
            end += 1;
        }
        let name = &text[i..end];
        let mut pos = end;
        if pos < b.len() && (b[pos] == b'"' || b[pos] == b'\'') {
            pos += 1; // a quoted JSON / YAML key
        }
        while pos < b.len() && (b[pos] == b' ' || b[pos] == b'\t') {
            pos += 1;
        }
        let separated = pos < b.len() && (b[pos] == b'=' || b[pos] == b':');
        if !separated || !is_secret_name(name) {
            i = end;
            continue;
        }
        pos += 1;
        while pos < b.len() && (b[pos] == b' ' || b[pos] == b'\t') {
            pos += 1;
        }
        let (value_start, value_end) = secret_value(text, pos);
        if value_end > value_start {
            out.push_str(&text[copied..value_start]);
            out.push_str("<hidden>");
            copied = value_end;
            i = value_end;
        } else {
            i = end;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// The byte range of a secret value starting at `start`: inside quotes (the quotes are kept), or
/// up to whitespace or a separator. "Bearer xyz" / "Basic xyz" include the following word.
fn secret_value(text: &str, start: usize) -> (usize, usize) {
    let b = text.as_bytes();
    if start >= b.len() {
        return (start, start);
    }
    if b[start] == b'"' || b[start] == b'\'' {
        let quote = b[start];
        let mut end = start + 1;
        while end < b.len() && b[end] != quote && b[end] != b'\n' {
            end += 1;
        }
        return (start + 1, end);
    }
    (start, secret_value_end(text, start))
}

fn secret_value_end(text: &str, start: usize) -> usize {
    let b = text.as_bytes();
    let word_end = |from: usize| {
        let mut end = from;
        while end < b.len() && !b[end].is_ascii_whitespace() && !b",;&\"')]}<>".contains(&b[end]) {
            end += 1;
        }
        end
    };
    let end = word_end(start);
    let word = &text[start..end];
    if ["bearer", "basic", "token"].iter().any(|w| word.eq_ignore_ascii_case(w)) {
        let mut next = end;
        while next < b.len() && (b[next] == b' ' || b[next] == b'\t') {
            next += 1;
        }
        if next > end {
            let after = word_end(next);
            if after > next {
                return after;
            }
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win() -> Redactor {
        Redactor {
            home: Some(PathBuf::from(r"C:\Users\Alice")),
            user: Some("Alice".into()),
            inputs: vec![PathBuf::from(r"C:\Users\Alice\Games\My Disc.iso"), PathBuf::from(r"E:\dumps\game.xex")],
            names: vec![],
            ..Default::default()
        }
    }

    fn unix() -> Redactor {
        Redactor { home: Some(PathBuf::from("/home/alice")), user: Some("alice".into()), inputs: vec![], names: vec![], ..Default::default() }
    }

    fn ip(s: &str) -> String {
        Redactor::default().redact_with(s, false)
    }

    #[test]
    fn home_path_in_every_form() {
        let r = win();
        assert_eq!(r.redact_with(r"log at C:\Users\Alice\AppData\x.log", true), r"log at ~\AppData\x.log");
        assert_eq!(r.redact_with("log at C:/Users/Alice/AppData/x.log", true), "log at ~/AppData/x.log");
        assert_eq!(r.redact_with(r#"path: "c:\users\alice\saves""#, true), r#"path: "~\saves""#);
        assert_eq!(r.redact_with(r#"{"dir": "C:\\Users\\Alice\\x"}"#, true), r#"{"dir": "~\\x"}"#);
        // A longer folder name is not the home folder; the user name inside it is not a word.
        assert_eq!(r.redact_with(r"C:\Users\Alicea\x", true), r"C:\Users\Alicea\x");
        // Case matters when paths are case-sensitive.
        let u = unix();
        assert_eq!(u.redact_with("/home/alice/.local/share/x", false), "~/.local/share/x");
        assert_eq!(u.redact_with("'/home/alice'", false), "'~'");
        assert_eq!(u.redact_with("/HOME/ALICE/x", false), "/HOME/ALICE/x");
    }

    /// Windows often writes a long or spaced profile folder as an 8.3 short name
    /// (`%TEMP%` = `C:\Users\JOHNSM~1\AppData\Local\Temp`), which carries most of the name.
    #[test]
    fn short_home_folder_names() {
        let r = Redactor { home: Some(PathBuf::from(r"C:\Users\John Smith")), user: Some("jsmith".into()), inputs: vec![], names: vec![], ..Default::default() };
        assert_eq!(r.redact_with(r"temp at C:\Users\JOHNSM~1\AppData\Local\Temp\x.log", true), r"temp at ~\AppData\Local\Temp\x.log");
        assert_eq!(r.redact_with("temp at c:/users/johnsm~2/x", true), "temp at ~/x");
        assert_eq!(r.redact_with(r"{'t': 'C:\\Users\\JOHNSM~1\\x'}", true), r"{'t': '~\\x'}");
        // Another account's short name is left alone.
        assert_eq!(r.redact_with(r"C:\Users\JANEDO~1\x", true), r"C:\Users\JANEDO~1\x");
        // A name that fits 8.3 has no short form.
        assert!(short_home_paths(r"C:\Users\Alice").is_empty());
        assert_eq!(short_home_paths(r"C:\Users\john.smith.x")[0], r"C:\Users\JOHNSM~1.X");
        assert_eq!(short_home_paths("C:/Users/Jo+Ann Lee/")[1], "C:/Users/JO_ANN~2");
        // Short names exist only on Windows.
        assert_eq!(r.redact_with(r"C:\Users\JOHNSM~1\x", false), r"C:\Users\JOHNSM~1\x");
    }

    #[test]
    fn user_name_whole_words_only() {
        let r = win();
        assert_eq!(r.redact_with("Signed in as Alice.", true), "Signed in as <user>.");
        assert_eq!(r.redact_with("alice@host? no: alice_x Malice Alicea alice", true), "<user>@host? no: alice_x Malice Alicea <user>");
        assert_eq!(unix().redact_with("Alice and alice", false), "Alice and <user>");
        // Short and generic names are left alone.
        let short = Redactor { home: Some(PathBuf::from("/home/al")), user: Some("al".into()), inputs: vec![], names: vec![], ..Default::default() };
        assert_eq!(short.redact_with("al went to Al", false), "al went to Al");
        let deck = Redactor { home: Some(PathBuf::from("/home/deck")), user: Some("deck".into()), inputs: vec![], names: vec![], ..Default::default() };
        assert_eq!(deck.redact_with("Steam Deck deck /home/deck/x", false), "Steam Deck deck ~/x");
        // The home folder's last component counts as a user name too.
        let other = Redactor { home: Some(PathBuf::from("/home/bobby")), user: Some("robert".into()), inputs: vec![], names: vec![], ..Default::default() };
        assert_eq!(other.redact_with("bobby robert", false), "<user> <user>");
    }

    #[test]
    fn online_names_are_hidden() {
        let r = Redactor { names: vec!["Kage Ninja".into(), "Shadow".into(), "Robin Hood".into()], ..unix() };
        assert_eq!(
            r.redact_with("[net] multiplayer on, name \"Kage Ninja\", joined shadow and Shadows", false),
            "[net] multiplayer on, name \"<name>\", joined <name> and Shadows"
        );
        // A name holding the user name is hidden whole, before the user name.
        let r = Redactor { names: vec!["Robin Hood".into()], user: Some("Robin".into()), ..Default::default() };
        assert_eq!(r.redact_with("Robin Hood and Robin", false), "<name> and <user>");
        // Too short, generic or placeholder names would garble the text and are left alone.
        let r = Redactor { names: vec!["ok".into(), "Steam".into(), "name".into(), "ip".into(), "email".into(), "".into()], ..Default::default() };
        let text = "ok Steam name 10.0.0.1 a@b.io";
        assert_eq!(r.redact_with(text, false), "ok Steam name <ip> <email>");
    }

    #[test]
    fn inputs_become_file_names() {
        let r = win();
        assert_eq!(r.redact_with(r#"--disc="C:\Users\Alice\Games\My Disc.iso""#, true), r#"--disc="My Disc.iso""#);
        assert_eq!(r.redact_with("--disc=c:/users/alice/games/my disc.iso", true), "--disc=My Disc.iso");
        assert_eq!(r.redact_with(r"E:\dumps\game.xex and E:\dumps\other.xex", true), r"game.xex and E:\dumps\other.xex");
    }

    #[test]
    fn ipv4_rules() {
        assert_eq!(ip("connect 192.168.1.20:8080 ok"), "connect <ip>:8080 ok");
        assert_eq!(ip("build 192.168.1.1"), "build <ip>");
        assert_eq!(ip("server was 10.0.0.2."), "server was <ip>.");
        assert_eq!(ip("(8.8.8.8)"), "(<ip>)");
        for kept in [
            "127.0.0.1",
            "localhost 127.10.0.1",
            "0.0.0.0",
            "1.2.3.4.5",
            "v10.0.26100.1",
            "v1.2.3.4",
            "10.0.26100.1",
            "1.2.3",
            "256.1.1.1",
            "1.2.3.4a",
            "x1.2.3.4",
            "version 1.2.3.4.0",
            "1.2.3.1000",
            "11.22.33.44.55.66",
        ] {
            assert_eq!(ip(kept), kept, "{kept}");
        }
    }

    #[test]
    fn ipv6_rules() {
        assert_eq!(ip("from fe80::1c2b:3d4e on eth0"), "from <ip> on eth0");
        assert_eq!(ip("[2001:db8:85a3:0:0:8a2e:370:7334]:443"), "[<ip>]:443");
        assert_eq!(ip("2001:0db8:0000:0000:0000:ff00:0042:8329"), "<ip>");
        assert_eq!(ip("addr 2001:db8::7"), "addr <ip>");
        for kept in [
            "::1",
            "0:0:0:0:0:0:0:1",
            "at 12:30:45",
            "12:30",
            "std::io::Error",
            "hub_core::status",
            "a:b:c",
            "aa:bb:cc:dd:ee:ff",
            "::",
        ] {
            assert_eq!(ip(kept), kept, "{kept}");
        }
        // Eight groups are an address even with digits only (Google DNS written in full).
        assert_eq!(ip("dns 2001:4860:4860:0000:0000:0000:0000:8888 ok"), "dns <ip> ok");
        assert_eq!(ip("1:2:3:4:5:6:7:8"), "<ip>");
        // IPv4-mapped and zoned forms.
        assert_eq!(ip("from ::ffff:192.168.1.20 and fe80::1%eth0"), "from ::ffff:<ip> and <ip>%eth0");
        // Seven or nine digit-only groups are not.
        assert_eq!(ip("1:2:3:4:5:6:7"), "1:2:3:4:5:6:7");
    }

    /// Addresses as the online page and a game's network log write them.
    #[test]
    fn online_addresses() {
        for (text, want) in [
            ("address = 192.168.1.20", "address = <ip>"),
            ("address=100.70.1.2\r\n", "address=<ip>\r\n"),
            ("[net] address 26.1.2.3 (Radmin VPN)", "[net] address <ip> (Radmin VPN)"),
            ("bind 169.254.10.1:11000", "bind <ip>:11000"),
            ("GAME_NET_JOIN=10.147.17.4", "GAME_NET_JOIN=<ip>"),
            ("leading zeros 192.168.001.020", "leading zeros <ip>"),
            ("100.64.0.0/10", "<ip>/10"),
            ("Automatic (Tailscale, 100.101.102.103)", "Automatic (Tailscale, <ip>)"),
            ("192.168.1.20 (not on this PC now)", "<ip> (not on this PC now)"),
        ] {
            assert_eq!(ip(text), want, "{text:?}");
        }
        // Loopback and the unspecified address identify nobody.
        assert_eq!(ip("this PC (test) 127.0.0.1, 0.0.0.0"), "this PC (test) 127.0.0.1, 0.0.0.0");
    }

    #[test]
    fn emails() {
        assert_eq!(ip("mail me: john.doe+x@example.co.uk."), "mail me: <email>.");
        assert_eq!(ip("<a@b.io>"), "<<email>>");
        for kept in ["user@localhost", "@handle", "a@b", "x@1.2"] {
            assert_eq!(ip(kept), kept, "{kept}");
        }
    }

    #[test]
    fn secret_values() {
        let r = Redactor::default();
        assert_eq!(r.redact_with("api_key=abc123 next=1", false), "api_key=<hidden> next=1");
        assert_eq!(r.redact_with("Password: hunter2", false), "Password: <hidden>");
        assert_eq!(r.redact_with(r#"{"authToken": "s3cr3t", "level": 2}"#, false), r#"{"authToken": "<hidden>", "level": 2}"#);
        assert_eq!(r.redact_with("Authorization: Bearer abc.def", false), "Authorization: <hidden>");
        assert_eq!(r.redact_with("https://x.test/?token=abc&page=2", false), "https://x.test/?token=<hidden>&page=2");
        assert_eq!(r.redact_with("client_secret = 'zz'", false), "client_secret = '<hidden>'");
        for kept in ["keyboard=us", "monkeys: 3", "key:", "token =", "volume=5", "players: 2"] {
            assert_eq!(r.redact_with(kept, false), kept, "{kept}");
        }
    }

    /// Access tokens with a well-known prefix are hidden even without a `key=` in front.
    #[test]
    fn known_token_shapes() {
        let r = Redactor::default();
        let gh = format!("ghp_{}", "a1B2".repeat(9));
        let pat = format!("github_pat_{}", "Z9_y".repeat(20));
        assert_eq!(r.redact_with(&format!("using {gh} now"), false), "using <hidden> now");
        assert_eq!(r.redact_with(&format!("git clone https://{pat}@github.com/o/r"), false), "git clone https://<hidden>@github.com/o/r");
        assert_eq!(r.redact_with(&format!("x-gitlab: glpat-{}", "q".repeat(20)), false), "x-gitlab: <hidden>");
        for kept in ["ghp_short", "my_ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "github_pattern", "glpat-"] {
            assert_eq!(r.redact_with(kept, false), kept, "{kept}");
        }
    }

    #[test]
    fn order_and_mixed_text() {
        let r = win();
        let text = "Alice opened C:\\Users\\Alice\\Games\\My Disc.iso from 192.168.0.4, mail alice@example.com, token=xyz, v1.2.3.4";
        assert_eq!(r.redact_with(text, true), "<user> opened My Disc.iso from <ip>, mail <email>, token=<hidden>, v1.2.3.4");
        // Non-ASCII text survives unchanged.
        assert_eq!(r.redact_with("Grüße 日本 – ok", true), "Grüße 日本 – ok");
    }

    /// The PC's adapter names (and Windows descriptions) as whole words -> `<adapter>`; default
    /// names that identify nobody are kept.
    #[test]
    fn adapter_names_are_hidden() {
        let r = Redactor {
            adapters: vec![
                "Alice Home LAN".into(),
                "ZeroTier One [8056c2e21c000001]".into(),
                "zt3jnxyz9".into(),
                "Ethernet 2".into(),
                "Wi-Fi".into(),
                "Local Area Connection* 10".into(),
                "eth0".into(),
                "ab".into(),
                "Intel(R) Ethernet Connection (7) I219-V".into(),
            ],
            user: Some("Alice".into()),
            ..Default::default()
        };
        assert_eq!(
            r.redact_with("[net] multiplayer on, mode LAN/VPN, address 10.0.0.2 (alice home lan), name \"Kage\"", false),
            "[net] multiplayer on, mode LAN/VPN, address <ip> (<adapter>), name \"Kage\""
        );
        assert_eq!(r.redact_with("via ZeroTier One [8056c2e21c000001] and zt3jnxyz9.", false), "via <adapter> and <adapter>.");
        assert_eq!(r.redact_with("nic Intel(R) Ethernet Connection (7) I219-V up", false), "nic <adapter> up");
        // Whole words only; default names and short names stay.
        assert_eq!(r.redact_with("zt3jnxyz9x Ethernet 2 Wi-Fi eth0 ab", false), "zt3jnxyz9x Ethernet 2 Wi-Fi eth0 ab");
        assert_eq!(r.redact_with("Local Area Connection* 10", false), "Local Area Connection* 10");
        // The user name outside the adapter name is still hidden.
        assert_eq!(r.redact_with("Alice on Alice Home LAN", false), "<user> on <adapter>");
    }

    /// Adapter names are matched as plain text (regular-expression characters mean nothing),
    /// and only names of at least 4 characters with at least 2 letters or digits are hidden:
    /// a PC with an adapter called "Net", "VPN" or "----" must not garble every "[net]" log
    /// prefix, "LAN/VPN" mode or separator line. Short names do not identify a person.
    #[test]
    fn adapter_names_are_plain_text_and_short_ones_stay() {
        let r = Redactor {
            adapters: vec![
                "Net".into(),
                "VPN".into(),
                "----".into(),
                "C++ (Work) [x]*".into(),
                "a.b|c".into(),
                "^$".into(),
                ".*".into(),
                "Bobs".into(),
            ],
            ..Default::default()
        };
        assert_eq!(
            r.redact_with("[net] mode LAN/VPN ---- via C++ (Work) [x]* and a.b|c; ^$ .* network axbxc Bobs bobsled", false),
            "[net] mode LAN/VPN ---- via <adapter> and <adapter>; ^$ .* network axbxc <adapter> bobsled"
        );
    }

    /// The manifest's `[diagnostics] redact` patterns -> `[redacted]`, after the built-in rules
    /// (a pattern for the secret's own shape, such as a friend code, is not affected by them).
    #[test]
    fn manifest_patterns() {
        let pattern = |p: &str| hub_manifest::compile_redact_pattern(p).unwrap();
        let r = Redactor { patterns: vec![pattern(r"\b[0-9A-Z]{4}-[0-9A-Z]{4}\b"), pattern(r"session=\w+")], ..unix() };
        assert_eq!(
            r.redact_with("[net] friend code 4K7M-Q2XD, session=abc123 at /home/alice/x", false),
            "[net] friend code [redacted], [redacted] at ~/x"
        );
        assert_eq!(r.redact_with("4K7M-Q2XD4K7M-Q2XD", false), "4K7M-Q2XD4K7M-Q2XD");
        // A pattern that matches empty text somewhere never inserts marks between characters.
        let r = Redactor { patterns: vec![regex::Regex::new(r"\bx*").unwrap()], ..Default::default() };
        assert_eq!(r.redact_with("ab xx cd", false), "ab [redacted] cd");
    }

    /// A hostile (or careless) manifest pattern cannot break a personal detail apart so that the
    /// built-in rules miss the rest of it: the built-in rules see the game's own text.
    #[test]
    fn manifest_patterns_cannot_undo_built_in_rules() {
        let pattern = |p: &str| hub_manifest::compile_redact_pattern(p).unwrap();
        let r = Redactor {
            patterns: ["\\.5\\b", "example", "Users", "@", ":7334", "=", "ghp"].map(pattern).to_vec(),
            names: vec!["Kagemaru".into()],
            adapters: vec!["Alice Home LAN".into()],
            ..win()
        };
        let text = "addr 192.168.1.5 v6 2001:db8::8a2e:370:7334 mail alice@example.com at C:\\Users\\Alice\\x \
                    token=s3cr3t name Kagemaru on Alice Home LAN key ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let out = r.redact_with(text, true);
        for leak in ["192.168", "2001:db8", "alice", "Alice", "s3cr3t", "Kagemaru", "Home LAN", "aaaaaaaa"] {
            assert!(!out.contains(leak), "{leak} leaked: {out}");
        }
    }

    /// Patterns are applied together to one text: a pattern never sees another's `[redacted]`,
    /// so 16 patterns cannot multiply the text (a run of matches becomes one mark).
    #[test]
    fn manifest_patterns_cannot_grow_the_text_without_bound() {
        let pattern = |p: &str| hub_manifest::compile_redact_pattern(p).unwrap();
        let r = Redactor { patterns: ["[a-z]", "[b-z]", "[c-z]", "[d-z]", "[\\[\\]]"].map(pattern).to_vec(), ..Default::default() };
        let text = "a b c d e f g [h] ".repeat(64);
        let out = r.redact_with(&text, false);
        assert!(out.len() <= 6 * text.len(), "{} -> {} bytes", text.len(), out.len());
        assert!(out.starts_with("[redacted] [redacted] "), "{out}");
        let r = Redactor { patterns: ["ab", "bc"].map(pattern).to_vec(), ..Default::default() };
        assert_eq!(r.redact_with("xabcx ab", false), "x[redacted]x [redacted]", "overlapping matches merge");
    }

    /// The most expensive patterns that pass validation, all 16 at once, over a 256 KiB log:
    /// linear time and bounded memory. Measured (release, 1 MiB, one pattern): 50-210 ms against
    /// 65 ms for the built-in rules alone. The bound here only catches a blow-up (debug build,
    /// busy test machine).
    #[test]
    fn hostile_patterns_stay_linear() {
        // Lazy-DFA state explosions, Unicode classes, nested and bounded repetition, and
        // single-character matches (the most output).
        let candidates = [
            r"[01]*1[01]{20}",
            r"\w*a\w{15}",
            r"(?:\w+\s+){1,20}x",
            r"(?i)[a-z]{0,50}[a-z]{0,50}[a-z]{0,50}q",
            r"(.*)(.*)(.*)(.*)(.*)(.*)z",
            r"(?:a|b|c|d|e|f|g|h)*[a-h]{18}z",
            r"\pL{3,20}\d",
            r"(?s).{50,90}Q",
            r"(?:[a-z]*a[a-z]{12}){2}",
            r"\w*[aé]\w{12}",
            r"(?:\w|\pS)*a(?:\w|\pS){10}",
            r"[\w\s]*a[\w\s]{14}",
            r"\b\w{5,12}\b",
            r"[^z]*a[^z]{20}",
            r"(?:\p{Greek}|\p{Han}|\w)*é[^\n]{20}",
            r"[a-c]",
        ];
        // Too big to compile: refused by validation.
        for p in [r"\w{1,30}@\w{1,30}", r"(?:\pL\pL?){10,20}", r"\w{200}"] {
            assert!(hub_manifest::compile_redact_pattern(p).is_err(), "{p}");
        }
        let patterns: Vec<regex::Regex> =
            candidates.iter().filter_map(|p| hub_manifest::compile_redact_pattern(p).ok()).take(16).collect();
        assert!(patterns.len() >= 14);
        // Pseudo-random letters, digits, spaces and multi-byte characters.
        let mut seed = 12345u64;
        let mut text = String::with_capacity(1 << 18);
        while text.len() < (1 << 18) {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let r = (seed >> 33) as u32;
            text.push(match r % 13 {
                0 => ' ',
                1 => '\n',
                2 => '0',
                3 => '1',
                4 => 'é',
                5 => '日',
                _ => (b'a' + (r % 8) as u8) as char,
            });
        }
        let r = Redactor { patterns, ..Default::default() };
        let started = std::time::Instant::now();
        let out = r.redact_with(&text, false);
        let took = started.elapsed();
        eprintln!("16 hostile patterns over {} bytes: {took:?}, {} bytes out", text.len(), out.len());
        assert!(took < std::time::Duration::from_secs(60), "{took:?}");
        assert!(out.len() <= 6 * text.len());
    }

    #[test]
    fn from_env_reads_home_and_user() {
        let r = Redactor::from_env(vec![PathBuf::from("x.iso")]);
        assert_eq!(r.inputs.len(), 1);
        if let Some(home) = &r.home {
            assert!(home.is_absolute());
        }
    }
}
