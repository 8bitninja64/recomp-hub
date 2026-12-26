//! Plural rules of the shipped languages.
//!
//! A catalog's `Plural-Forms` header names its rule; only the rules below are understood. An
//! unknown rule falls back to English, so a damaged header never hides text.

/// The plural rules Recomp Hub knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluralRule {
    /// `nplurals=2; plural=(n != 1);` English, German, Spanish, Italian.
    NotOne,
    /// `nplurals=2; plural=(n > 1);` French (0 and 1 are singular).
    GreaterThanOne,
}

impl PluralRule {
    /// The form index for a count.
    pub fn index(self, n: i64) -> usize {
        match self {
            PluralRule::NotOne => usize::from(n != 1),
            PluralRule::GreaterThanOne => usize::from(n > 1),
        }
    }

    /// True when a form is used for one count only (English and German form 0: 1), so its text
    /// may leave out the count ("One file"). French form 0 is used for 0 and 1.
    pub fn single_count(self, index: usize) -> bool {
        matches!((self, index), (PluralRule::NotOne, 0))
    }

    /// Number of forms (`nplurals`).
    pub fn forms(self) -> usize {
        2
    }

    /// The `Plural-Forms` header value written for this rule.
    pub fn header(self) -> &'static str {
        match self {
            PluralRule::NotOne => "nplurals=2; plural=(n != 1);",
            PluralRule::GreaterThanOne => "nplurals=2; plural=(n > 1);",
        }
    }

    /// The rule a language should use (English's for a language not listed).
    pub fn for_language(code: &str) -> PluralRule {
        match code {
            "fr" => PluralRule::GreaterThanOne,
            _ => PluralRule::NotOne,
        }
    }

    /// Reads a `Plural-Forms` header value. None when it is not one of the known rules.
    pub fn from_header(value: &str) -> Option<PluralRule> {
        let mut nplurals = None;
        let mut plural = None;
        for part in value.split(';') {
            let Some((key, expr)) = part.split_once('=') else { continue };
            match key.trim() {
                "nplurals" => nplurals = expr.trim().parse::<usize>().ok(),
                "plural" => plural = Some(normalize(expr)),
                _ => {}
            }
        }
        let rule = match plural?.as_str() {
            "n!=1" => PluralRule::NotOne,
            "n>1" => PluralRule::GreaterThanOne,
            _ => return None,
        };
        (nplurals? == rule.forms()).then_some(rule)
    }
}

/// The expression without spaces and without outer parentheses.
fn normalize(expr: &str) -> String {
    let mut s: String = expr.chars().filter(|c| !c.is_whitespace()).collect();
    while s.starts_with('(') && s.ends_with(')') && s[1..s.len() - 1].find(['(', ')']).is_none() {
        s = s[1..s.len() - 1].to_string();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_of_each_language() {
        for code in ["en", "de", "es", "it"] {
            let rule = PluralRule::for_language(code);
            assert_eq!(rule, PluralRule::NotOne, "{code}");
            assert_eq!(rule.index(0), 1, "{code}: 0 is plural");
            assert_eq!(rule.index(1), 0, "{code}");
            assert_eq!(rule.index(2), 1, "{code}");
            assert_eq!(rule.index(21), 1, "{code}");
        }
        let fr = PluralRule::for_language("fr");
        assert_eq!(fr, PluralRule::GreaterThanOne);
        assert_eq!(fr.index(0), 0, "French: 0 is singular");
        assert_eq!(fr.index(1), 0);
        assert_eq!(fr.index(2), 1);
        assert_eq!(fr.index(-3), 0);
        assert_eq!(PluralRule::for_language("pt"), PluralRule::NotOne);
        assert!(PluralRule::NotOne.single_count(0));
        assert!(!PluralRule::NotOne.single_count(1));
        assert!(!fr.single_count(0), "French form 0 is 0 and 1");
        assert!(!fr.single_count(1));
    }

    #[test]
    fn headers() {
        assert_eq!(PluralRule::from_header("nplurals=2; plural=(n != 1);"), Some(PluralRule::NotOne));
        assert_eq!(PluralRule::from_header("nplurals=2; plural=n!=1;"), Some(PluralRule::NotOne));
        assert_eq!(PluralRule::from_header(" nplurals = 2 ; plural = ( n > 1 ) ;"), Some(PluralRule::GreaterThanOne));
        // Not on the list (Polish), wrong count, missing parts.
        assert_eq!(
            PluralRule::from_header(
                "nplurals=3; plural=(n==1 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);"
            ),
            None
        );
        assert_eq!(PluralRule::from_header("nplurals=3; plural=(n != 1);"), None);
        assert_eq!(PluralRule::from_header("plural=(n != 1);"), None);
        assert_eq!(PluralRule::from_header(""), None);
        for rule in [PluralRule::NotOne, PluralRule::GreaterThanOne] {
            assert_eq!(PluralRule::from_header(rule.header()), Some(rule));
        }
    }
}
