//! Release version tags: `v0.5.3`, `0.5.3`, `v0.5.3-beta.1`, `MyGame v1.2`.
//!
//! Numbers are compared numerically; a version with a pre-release suffix is older than the same
//! numbers without one (`0.5.3-beta.1 < 0.5.3`); two pre-releases compare by their suffix parts
//! (numeric parts numerically). A tag with no number is not a version.
//!
//! Missing numbers count as zero (`1.2` equals `1.2.0`). Build metadata after `+` is ignored.
//! Pre-release parts are compared ignoring ASCII case.

use std::cmp::Ordering;

#[derive(Debug, Clone)]
pub struct Version {
    pub numbers: Vec<u64>,
    /// Pre-release suffix parts (`["beta", "1"]`), empty for a final release.
    pub pre: Vec<String>,
}

/// Longest text accepted as a version token (guards against absurd input).
const MAX_TOKEN: usize = 64;

impl Version {
    /// Parses a tag or a version line printed by a game (`MyGame 0.5.3 (abc123)` gives 0.5.3:
    /// the first token that starts with a digit or `v` + digit).
    ///
    /// A token that starts like a version but is not one (`1a2b3c`) is skipped and the search
    /// goes on with the next token.
    pub fn parse(text: &str) -> Option<Version> {
        text.split_whitespace().find_map(parse_token)
    }
}

fn parse_token(token: &str) -> Option<Version> {
    // Surrounding punctuation as in "(v1.2)" or "1.2," is not part of the version.
    let token = token.trim_start_matches(['(', '[', '{', '"', '\'']);
    let token = token.trim_end_matches([')', ']', '}', '"', '\'', ',', ';', ':']);
    let rest = match token.strip_prefix(['v', 'V']) {
        Some(r) => r,
        None => token,
    };
    if !rest.starts_with(|c: char| c.is_ascii_digit()) || rest.len() > MAX_TOKEN {
        return None;
    }
    // Build metadata is ignored.
    let rest = rest.split('+').next().unwrap_or("");
    let (core, pre) = match rest.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (rest, None),
    };
    let mut numbers = Vec::new();
    for part in core.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        numbers.push(part.parse::<u64>().ok()?);
    }
    let mut pre_parts = Vec::new();
    if let Some(pre) = pre {
        for part in pre.split(['.', '-']) {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return None;
            }
            pre_parts.push(part.to_ascii_lowercase());
        }
    }
    Some(Version { numbers, pre: pre_parts })
}

fn cmp_pre_part(a: &str, b: &str) -> Ordering {
    let an = a.bytes().all(|c| c.is_ascii_digit());
    let bn = b.bytes().all(|c| c.is_ascii_digit());
    match (an, bn) {
        (true, true) => {
            // Compare digit strings numerically without overflow.
            let a = a.trim_start_matches('0');
            let b = b.trim_start_matches('0');
            a.len().cmp(&b.len()).then_with(|| a.cmp(b))
        }
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let len = self.numbers.len().max(other.numbers.len());
        for i in 0..len {
            let a = self.numbers.get(i).copied().unwrap_or(0);
            let b = other.numbers.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(&other.pre) {
                    match cmp_pre_part(a, b) {
                        Ordering::Equal => {}
                        o => return o,
                    }
                }
                self.pre.len().cmp(&other.pre.len())
            }
        }
    }
}

/// `latest` is newer than `current` (false when either is not a version).
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (Version::parse(latest), Version::parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Both name the same version (`v0.5.3` and `MyGame 0.5.3` match).
pub fn same(a: &str, b: &str) -> bool {
    matches!((Version::parse(a), Version::parse(b)), (Some(x), Some(y)) if x == y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap_or_else(|| panic!("{s} should parse"))
    }

    #[test]
    fn parses_common_tags() {
        assert_eq!(v("v0.5.3").numbers, vec![0, 5, 3]);
        assert!(v("v0.5.3").pre.is_empty());
        assert_eq!(v("0.5.3").numbers, vec![0, 5, 3]);
        assert_eq!(v("V2").numbers, vec![2]);
        assert_eq!(v("v1.2").numbers, vec![1, 2]);
        let b = v("0.5.3-beta.1");
        assert_eq!(b.numbers, vec![0, 5, 3]);
        assert_eq!(b.pre, vec!["beta".to_string(), "1".to_string()]);
        assert_eq!(v("1.0.0-RC-2").pre, vec!["rc".to_string(), "2".to_string()]);
        assert_eq!(v("1.0.0+build.5"), v("1.0.0"));
    }

    #[test]
    fn parses_version_lines() {
        assert_eq!(v("MyGame 0.5.3 (abc123)"), v("0.5.3"));
        assert_eq!(v("Game v1.2"), v("1.2.0"));
        assert_eq!(v("Game (v1.4.0)"), v("1.4"));
        assert_eq!(v("Game build 1a2b3c version 2.0"), v("2.0"));
        assert_eq!(v("Game 3.1.4, built today"), v("3.1.4"));
    }

    #[test]
    fn rejects_non_versions() {
        for s in ["latest", "nightly", "", "   ", "v", "vnext", "release-candidate", "1..2", "1.2.", ".1", "1.x", "1.2-", "1.2-beta..1", "v1.2-b@d"] {
            assert!(Version::parse(s).is_none(), "{s:?} should not parse");
        }
        assert!(Version::parse("99999999999999999999999").is_none(), "overflow is not a version");
        assert!(Version::parse(&format!("1.{}", "1".repeat(100))).is_none());
    }

    #[test]
    fn compares_numerically() {
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.2.10") > v("1.2.9"));
        assert!(v("2") > v("1.99.99"));
        assert_eq!(v("1.2"), v("1.2.0"));
        assert_eq!(v("1.2").cmp(&v("1.2.0.0")), Ordering::Equal);
        assert!(v("1.2.0.1") > v("1.2"));
    }

    #[test]
    fn pre_releases_are_older_than_finals() {
        assert!(v("0.5.3-beta.1") < v("0.5.3"));
        assert!(v("0.5.3-beta.1") > v("0.5.2"));
        assert!(v("0.5.3-alpha") < v("0.5.3-beta"));
        assert!(v("0.5.3-beta.2") < v("0.5.3-beta.10"));
        assert!(v("0.5.3-beta") < v("0.5.3-beta.1"));
        assert!(v("0.5.3-1") < v("0.5.3-alpha"));
        assert_eq!(v("0.5.3-Beta.01"), v("0.5.3-beta.1"));
        assert!(v("1.0.0-rc.99999999999999999999999") > v("1.0.0-rc.2"));
    }

    #[test]
    fn helpers() {
        assert!(is_newer("v0.5.4", "MyGame 0.5.3 (abc)"));
        assert!(!is_newer("v0.5.3", "0.5.3"));
        assert!(!is_newer("v0.5.3-beta.1", "0.5.3"));
        assert!(!is_newer("latest", "0.1"));
        assert!(!is_newer("1.0", "nightly"));
        assert!(same("v0.5.3", "MyGame 0.5.3"));
        assert!(same("v1.2", "1.2.0"));
        assert!(!same("v1.2", "1.2.1"));
        assert!(!same("nightly", "nightly"));
    }
}
