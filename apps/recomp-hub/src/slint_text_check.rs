//! Tests of the `ui/*.slint` sources: every quoted text literal a player can see goes through
//! `@tr(...)`; no component root hides itself with `accessible-role: none` (which makes every
//! use of it an unnamed accessibility node); every animation follows reduced motion.
//!
//! The text rule:
//! A literal counts as visible text when it is (part of) the value of a text-like property
//! (`text`, `hint`, `label`, `title`, `value`, `accessible-label`, ...) or the default of a
//! `property <string>`. Not flagged: the literals `@tr` itself takes (message, context,
//! plural), literals without a letter (glyphs, punctuation, numbers), operands of `==`/`!=`
//! (state keys such as `root.armed == "reset"`), and the short [`ALLOWED`] list of names that
//! are never translated (glossary: "Recomp Hub").

/// Properties whose value is shown to the player or read by a screen reader.
const TEXT_PROPERTIES: &[&str] = &[
    "text",
    "hint",
    "label",
    "title",
    "value",
    "detail",
    "message",
    "footer",
    "placeholder-text",
    "accessible-label",
    "accessible-description",
    "accessible-value",
    "accessible-placeholder-text",
];

/// Visible literals that are deliberately not translated.
const ALLOWED: &[&str] = &[
    // The product name (glossary: never translated), in the window title and the header.
    "Recomp Hub",
    " - Recomp Hub",
    "RECOMP HUB",
    // Key cap names on the keyboard prompt glyphs (defaults; Rust sets them), as printed on keys.
    "Enter",
    "Esc",
    // Font family names (Theme.mono).
    "Consolas",
    "monospace",
];

/// An unwrapped visible literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub line: usize,
    pub property: String,
    pub text: String,
}

struct Scan<'a> {
    src: &'a str,
    b: &'a [u8],
    pos: usize,
    /// Where the current statement (property binding) starts.
    statement: usize,
    out: Vec<Finding>,
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

impl<'a> Scan<'a> {
    fn starts(&self, s: &str) -> bool {
        self.b[self.pos..].starts_with(s.as_bytes())
    }

    fn skip_comment(&mut self) -> bool {
        if self.starts("//") {
            self.pos = self.src[self.pos..].find('\n').map_or(self.b.len(), |i| self.pos + i);
            true
        } else if self.starts("/*") {
            self.pos = self.src[self.pos + 2..].find("*/").map_or(self.b.len(), |i| self.pos + 2 + i + 2);
            true
        } else {
            false
        }
    }

    fn skip_space(&mut self) {
        loop {
            while self.pos < self.b.len() && self.b[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if !self.skip_comment() {
                return;
            }
        }
    }

    /// Code until the end (or, nested in a string template, until its closing `}`).
    fn code(&mut self, nested: bool) {
        let mut depth = 0usize;
        while self.pos < self.b.len() {
            if self.skip_comment() {
                continue;
            }
            match self.b[self.pos] {
                b'"' => {
                    let start = self.pos;
                    let text = self.string();
                    self.judge(start, self.pos, text);
                }
                b'@' if self.starts("@tr") && !self.b.get(self.pos + 3).copied().is_some_and(is_ident) => self.tr(),
                b'{' => {
                    depth += 1;
                    self.pos += 1;
                    if !nested {
                        self.statement = self.pos;
                    }
                }
                b'}' => {
                    if nested && depth == 0 {
                        return;
                    }
                    depth = depth.saturating_sub(1);
                    self.pos += 1;
                    if !nested {
                        self.statement = self.pos;
                    }
                }
                b';' => {
                    self.pos += 1;
                    if !nested {
                        self.statement = self.pos;
                    }
                }
                _ => self.pos += 1,
            }
        }
    }

    /// A string literal at `"`; returns its plain text (templates `\{ }` are scanned as code).
    fn string(&mut self) -> String {
        self.pos += 1;
        let mut text = String::new();
        while self.pos < self.b.len() {
            let c = self.src[self.pos..].chars().next().unwrap_or('"');
            match c {
                '\\' if self.b.get(self.pos + 1) == Some(&b'{') => {
                    self.pos += 2;
                    self.code(true);
                    self.pos += 1;
                }
                '\\' => {
                    if let Some(e) = self.src[self.pos + 1..].chars().next() {
                        text.push(e);
                        self.pos += 1 + e.len_utf8();
                    } else {
                        self.pos += 1;
                    }
                }
                '"' => {
                    self.pos += 1;
                    return text;
                }
                c => {
                    text.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        text
    }

    /// `@tr(`: its message, optional context and plural literals are wrapped; the arguments
    /// after them are scanned as code.
    fn tr(&mut self) {
        self.pos += 3;
        self.skip_space();
        if !self.starts("(") {
            return;
        }
        self.pos += 1;
        self.skip_space();
        if self.starts("\"") {
            self.string();
            self.skip_space();
            if self.starts("=>") {
                self.pos += 2;
                self.skip_space();
                if self.starts("\"") {
                    self.string();
                }
            }
            self.skip_space();
            if self.starts("|") && !self.starts("||") {
                self.pos += 1;
                self.skip_space();
                if self.starts("\"") {
                    self.string();
                }
            }
        }
    }

    fn line(&self, pos: usize) -> usize {
        self.b[..pos].iter().filter(|c| **c == b'\n').count() + 1
    }

    /// The property this statement binds: `name:` or `in property <string> name:`. `None` for
    /// other statements (callback code, assignments).
    fn property(&self, upto: usize) -> Option<(String, bool)> {
        let text = self.src[self.statement..upto].trim_start();
        let mut words = text;
        let mut declared_string = false;
        for prefix in ["in-out ", "in ", "out ", "private "] {
            if let Some(rest) = words.strip_prefix(prefix) {
                words = rest.trim_start();
                break;
            }
        }
        if let Some(rest) = words.strip_prefix("property") {
            let rest = rest.trim_start();
            let rest = rest.strip_prefix('<')?;
            let close = rest.find('>')?;
            declared_string = rest[..close].trim() == "string";
            words = rest[close + 1..].trim_start();
        }
        let name_len = words.bytes().take_while(|c| is_ident(*c)).count();
        if name_len == 0 {
            return None;
        }
        let (name, after) = words.split_at(name_len);
        let after = after.trim_start();
        // `name: value` (a binding), not `name := Element` or `name => {`.
        if after.starts_with(':') && !after.starts_with(":=") {
            Some((name.to_string(), declared_string))
        } else {
            None
        }
    }

    fn judge(&mut self, start: usize, end: usize, text: String) {
        if !text.chars().any(char::is_alphabetic) || ALLOWED.contains(&text.as_str()) {
            return;
        }
        let before = self.src[self.statement..start].trim_end();
        let after = self.src[end..].trim_start();
        if before.ends_with("==") || before.ends_with("!=") || after.starts_with("==") || after.starts_with("!=") {
            return;
        }
        if before.ends_with("@image-url(") || before.ends_with("from") {
            return;
        }
        let Some((property, declared_string)) = self.property(start) else { return };
        if declared_string || TEXT_PROPERTIES.contains(&property.as_str()) {
            self.out.push(Finding { line: self.line(start), property, text });
        }
    }
}

/// The visible literals of a `.slint` source that are not wrapped in `@tr`.
pub fn unwrapped(src: &str) -> Vec<Finding> {
    let mut scan = Scan { src, b: src.as_bytes(), pos: 0, statement: 0, out: Vec::new() };
    scan.code(false);
    scan.out
}

/// Components whose root element sets `accessible-role: none`.
///
/// Slint 1.19 leaves an element with `accessible-role: none` out of the accessibility tree, but
/// an element that *uses* such a component inherits the binding and becomes a node with no role
/// and no name (Windows UI Automation shows an empty "Custom" element, which screen readers
/// announce). Decorative components therefore leave their root without an accessible role and
/// set `accessible-role: none` on the parts inside that would be read (Text, Image).
pub fn roots_with_role_none(src: &str) -> Vec<String> {
    let b = src.as_bytes();
    let (mut i, mut depth, mut statement) = (0usize, 0usize, 0usize);
    // The component being read and the depth of its root element's body.
    let mut current: Option<(String, usize)> = None;
    let mut out = Vec::new();
    while i < b.len() {
        let comment_end = if src[i..].starts_with("//") {
            Some(src[i..].find('\n').map_or(b.len(), |n| i + n))
        } else if src[i..].starts_with("/*") {
            Some(src[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2))
        } else {
            None
        };
        if let Some(end) = comment_end {
            // A comment before a statement is not part of it.
            if src[statement..i].trim().is_empty() {
                statement = end;
            }
            i = end;
            continue;
        }
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'{' => {
                let head: Vec<&str> = src[statement..i].split_whitespace().collect();
                let head = head.strip_prefix(&["export"]).unwrap_or(&head);
                depth += 1;
                if current.is_none() && head.first() == Some(&"component") {
                    current = head.get(1).map(|name| (name.to_string(), depth));
                }
                i += 1;
                statement = i;
            }
            b'}' => {
                if current.as_ref().is_some_and(|(_, d)| *d == depth) {
                    current = None;
                }
                depth = depth.saturating_sub(1);
                i += 1;
                statement = i;
            }
            b';' => {
                let text: String = src[statement..i].chars().filter(|c| !c.is_whitespace()).collect();
                if let Some((name, d)) = &current
                    && *d == depth
                    && (text == "accessible-role:none" || text == "accessible-role:AccessibleRole.none")
                {
                    out.push(name.clone());
                }
                i += 1;
                statement = i;
            }
            _ => i += 1,
        }
    }
    out
}

/// Motion that reduced motion would not stop (design section 3: `Theme.anim` / `anim-slow` are
/// the only timings, and they are 0 under reduced motion): an `animate` whose duration is not
/// one of the tokens (a literal other than `0ms`), and an `animation-tick()` (endless motion)
/// whose nearest enclosing `if` does not test `!Theme.reduced-motion`. Returns line numbers.
pub fn motion_not_reduced(src: &str) -> Vec<usize> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        if code.trim_start().starts_with("animate ") {
            // The block may span lines: up to its closing brace.
            let block: String = lines[i..].iter().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join(" ");
            let block = &block[..block.find('}').unwrap_or(block.len())];
            let duration = block.split("duration:").nth(1).map(|d| d.split(';').next().unwrap_or("").to_string()).unwrap_or_default();
            let literal = duration
                .replace("0ms", "")
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
                .any(|w| w.ends_with("ms") && w.starts_with(|c: char| c.is_ascii_digit()));
            if !duration.contains("Theme.anim") || literal {
                out.push(i + 1);
            }
        }
        if code.contains("animation-tick()") {
            let guard = lines[..=i].iter().rev().map(|l| l.split("//").next().unwrap_or("")).find(|l| {
                let t = l.trim_start();
                t.starts_with("if ") && t.contains(':')
            });
            if !guard.is_some_and(|g| g.contains("!Theme.reduced-motion")) {
                out.push(i + 1);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_without_the_tokens_is_found() {
        let src = "R {\n    animate x { duration: Theme.anim; easing: ease-out; }\n    animate y { duration: 200ms; }\n    animate z {\n        duration: root.fast ? 0ms : Theme.anim-slow;\n    }\n    animate w { duration: root.fast ? 0ms : 90ms; }\n\
                   if root.busy && !Theme.reduced-motion: Rectangle {\n        x: mod(animation-tick() / 1ms, 1600);\n    }\n\
                   if root.busy: Rectangle {\n        x: mod(animation-tick() / 1ms, 1600);\n    }\n}\n";
        assert_eq!(motion_not_reduced(src), [3, 7, 12]);
    }

    /// Reduced motion stops every animation of the app's `.slint` files.
    #[test]
    fn every_animation_follows_reduced_motion() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        let mut problems = Vec::new();
        let mut animations = 0;
        for entry in std::fs::read_dir(&dir).expect("ui folder") {
            let path = entry.expect("ui entry").path();
            if path.extension().is_some_and(|e| e == "slint") {
                let src = std::fs::read_to_string(&path).expect("read .slint");
                animations += src.matches("animate ").count();
                for line in motion_not_reduced(&src) {
                    problems.push(format!("{}:{line}", path.display()));
                }
            }
        }
        assert!(animations >= 4, "expected the app's animations in {}", dir.display());
        assert!(problems.is_empty(), "motion that reduced motion does not stop (use Theme.anim / anim-slow):\n{}", problems.join("\n"));
    }

    fn texts(src: &str) -> Vec<String> {
        unwrapped(src).into_iter().map(|f| f.text).collect()
    }

    #[test]
    fn plain_text_literals_are_found() {
        assert_eq!(texts("Text { text: \"Hello\"; }"), ["Hello"]);
        assert_eq!(texts("HubButton { hint: \"Opens it\"; accessible-label: \"Close\"; }"), ["Opens it", "Close"]);
        assert_eq!(texts("Text {\n    text: cond ? \"Yes\" : @tr(\"No\");\n}"), ["Yes"]);
        assert_eq!(texts("Heading { text: \"Welcome to \" + root.name; }"), ["Welcome to "]);
        assert_eq!(texts("in property <string> play-label: \"Play\";"), ["Play"]);
        // An argument of @tr is not the message: it is checked like any other literal.
        assert_eq!(texts("Text { text: @tr(\"{0} done\", x ? \"Mods\" : \"\"); }"), ["Mods"]);
        // A literal in a string template.
        assert_eq!(texts("Text { text: \"\\{ x ? \"Yes\" : @tr(\"No\") }\"; }"), ["Yes"]);
        assert_eq!(unwrapped("A {\n  B {\n    text: \"Hi\";\n  }\n}")[0].line, 3);
    }

    #[test]
    fn wrapped_and_non_language_literals_are_not_found() {
        let ok = [
            "Text { text: @tr(\"Hello\"); }",
            "Text { text: @tr(\"menu\" => \"Open\"); }",
            "Text { text: @tr(\"{n} mod\" | \"{n} mods\" % count); }",
            "Text { text: root.armed == \"reset\" ? @tr(\"Press again\") : @tr(\"Reset\"); }",
            "Text { text: \"✓\"; }",
            "Text { text: i + 1 + \". \"; }",
            "HubButton { restore-key: \"home.setup\"; }",
            "Text { font-family: \"monospace\"; }",
            "Path { commands: \"M 1 1 L 9 9\"; }",
            "Window { title: root.game == \"\" ? \"Recomp Hub\" : root.game + \" - Recomp Hub\"; }",
            "import { Theme } from \"theme.slint\";",
            "Image { source: @image-url(\"icon.png\"); }",
            "// text: \"Commented out\";",
            "/* text: \"Commented out\"; */",
            "FocusScope { key-pressed(event) => { if (event.text == \"a\") { return accept; } return reject; } }",
            "Rectangle { clicked => { Focus.current = \"home.play\"; } }",
        ];
        for src in ok {
            assert_eq!(texts(src), Vec::<String>::new(), "{src}");
        }
    }

    #[test]
    fn component_roots_with_role_none_are_found() {
        let src = "// A decorative glyph.\n/* drawn */ export component Glyph inherits Rectangle {\n    // hidden\n    accessible-role: none;\n    Text { text: \"x\"; }\n}\n\
                   component Fine inherits Rectangle {\n    Rectangle { accessible-role: none; }\n    Text { accessible-role: none; }\n}\n\
                   // component Commented inherits Rectangle { accessible-role: none; }\n\
                   component Other inherits Text { accessible-role : AccessibleRole.none; text: \"{\"; }\n\
                   export component App inherits Window {\n    Rectangle { accessible-role: none; }\n}\n";
        assert_eq!(roots_with_role_none(src), ["Glyph", "Other"]);
    }

    /// Wherever a component with `accessible-role: none` on its root is used, Slint 1.19 makes
    /// an unnamed node of no role (see [`roots_with_role_none`]); found by the Windows UI
    /// Automation dump for the prompt glyphs.
    #[test]
    fn no_component_root_sets_role_none() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        let mut problems = Vec::new();
        for entry in std::fs::read_dir(&dir).expect("ui folder") {
            let path = entry.expect("ui entry").path();
            if path.extension().is_some_and(|e| e == "slint") {
                let src = std::fs::read_to_string(&path).expect("read .slint");
                for name in roots_with_role_none(&src) {
                    problems.push(format!("{}: component {name}", path.display()));
                }
            }
        }
        assert!(
            problems.is_empty(),
            "a component's root sets `accessible-role: none`; every use becomes an unnamed node. \
             Leave the root without a role and hide its texts/images instead:\n{}",
            problems.join("\n")
        );
    }

    /// The repository rule: no unwrapped visible text in the app's `.slint` files.
    #[test]
    fn every_visible_slint_literal_is_translatable() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        let mut problems = Vec::new();
        let mut files = 0;
        for entry in std::fs::read_dir(&dir).expect("ui folder") {
            let path = entry.expect("ui entry").path();
            if path.extension().is_some_and(|e| e == "slint") {
                files += 1;
                let src = std::fs::read_to_string(&path).expect("read .slint");
                for f in unwrapped(&src) {
                    problems.push(format!("{}:{}: {}: {:?}", path.display(), f.line, f.property, f.text));
                }
            }
        }
        assert!(files >= 3, "expected the app's .slint files in {}", dir.display());
        assert!(
            problems.is_empty(),
            "visible text not wrapped in @tr(...) (wrap it, or add a non-language name to ALLOWED):\n{}",
            problems.join("\n")
        );
    }

    /// No drawn text uses Block Elements or Geometric Shapes characters (U+2580 to U+25FF): the
    /// system UI font may not have them ("▸" was an empty box on Windows, 2026-12-19). Such
    /// marks are drawn (components.slint `Mark`). Comments may name them.
    #[test]
    fn no_shape_characters_in_slint_code() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        let mut problems = Vec::new();
        for entry in std::fs::read_dir(&dir).expect("ui folder") {
            let path = entry.expect("ui entry").path();
            if path.extension().is_some_and(|e| e == "slint") {
                let src = std::fs::read_to_string(&path).expect("read .slint");
                for (n, line) in src.lines().enumerate() {
                    let code = line.split("//").next().unwrap_or("");
                    if code.chars().any(|c| ('\u{2580}'..='\u{25FF}').contains(&c)) {
                        problems.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                    }
                }
            }
        }
        assert!(problems.is_empty(), "shape characters in Slint code (draw them with Mark):\n{}", problems.join("\n"));
    }

    /// Fixed-width text uses `Theme.mono`: Windows has no family called "monospace", so naming it
    /// in place gave proportional text there (seen in the report preview, 2026-12-19).
    #[test]
    fn font_families_come_from_the_theme() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        for entry in std::fs::read_dir(&dir).expect("ui folder") {
            let path = entry.expect("ui entry").path();
            if path.extension().is_some_and(|e| e == "slint") {
                let src = std::fs::read_to_string(&path).expect("read .slint");
                for (n, line) in src.lines().enumerate() {
                    let code = line.split("//").next().unwrap_or("");
                    assert!(!code.contains("font-family: \""), "{}:{}: use Theme.mono", path.display(), n + 1);
                }
            }
        }
    }
}
