//! GitHub Releases: the release list, choosing a release, and the HTTPS agent shared with
//! downloads.
//!
//! Rules (docs/PHASE2_DESIGN.md): HTTPS only; API base `https://api.github.com`; downloads and
//! redirects only to [`DOWNLOAD_HOSTS`]; User-Agent `recomp-hub/<version>`; no personal data,
//! cookies or tokens in requests. Only [`GitHub::for_test`] allows plain http, and only to
//! 127.0.0.1; nothing in the environment can turn that on.
//!
//! A proxy from the environment (`HTTPS_PROXY` ...) is used only when it carries no user name or
//! password.

use crate::UpdateError;
use crate::version::Version;
use hub_manifest::{Channel, Updates};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

pub const API_BASE: &str = "https://api.github.com";
pub const DOWNLOAD_HOSTS: &[&str] =
    &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];
/// Release lists are capped at this many entries (one page).
pub const MAX_RELEASES: usize = 30;
/// A release list larger than this is refused.
pub const MAX_LIST_BYTES: u64 = 8 * 1024 * 1024;

/// Release notes longer than this (in characters) are cut.
const MAX_NOTES_CHARS: usize = 20_000;
/// Redirects followed for one download.
const MAX_REDIRECTS: usize = 5;
const RATE_LIMIT_MESSAGE: &str = "GitHub's hourly limit for this network was reached; try again later";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    /// `browser_download_url`.
    pub url: String,
    /// Lower-case hex SHA-256 from GitHub's `digest` field (`sha256:<hex>`), if published.
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub tag: String,
    pub name: String,
    pub prerelease: bool,
    /// ISO time as given by GitHub.
    pub published_at: String,
    /// Release notes (markdown as written; shown as plain text, never rendered as HTML).
    pub notes: String,
    pub html_url: String,
    pub assets: Vec<Asset>,
}

/// A release that can be installed on this system.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub release: Release,
    /// The file for this system (first matching name of `updates.assets.<system>`).
    pub asset: Asset,
    /// `<asset><signature_suffix>` when the manifest has a signing key. `None` with a signing key
    /// means the release has no signature file: the candidate is still returned (so the player
    /// can see the release exists), and installing it is refused by the signature check.
    pub signature: Option<Asset>,
    /// True when `asset` is an archive of the game folder; false for a single program file.
    pub archive: bool,
}

/// The HTTP side. Cheap to clone.
#[derive(Clone)]
pub struct GitHub {
    agent: ureq::Agent,
    api: String,
    /// `Some(port)`: plain http to 127.0.0.1:<port> only (tests).
    test_port: Option<u16>,
}

// rustls deprecates the ring provider only because it lacks post-quantum key exchange; the
// workspace chose ring (Cargo.toml: no C toolchain beyond cc, no OpenSSL).
#[allow(deprecated)]
fn build_agent(https_only: bool) -> ureq::Agent {
    use ureq::tls::{TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    // A proxy from the environment is fine, but never one that carries credentials.
    let proxy = if https_only {
        ureq::Proxy::try_from_env().filter(|p| p.username().is_none() && p.password().is_none())
    } else {
        None
    };
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .https_only(https_only)
        .max_redirects(0)
        .save_redirect_history(false)
        .proxy(proxy)
        .tls_config(tls)
        .user_agent(concat!("recomp-hub/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_resolve(Some(Duration::from_secs(15)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .timeout_per_write(Some(Duration::from_secs(60)))
        .build()
        .new_agent()
}

impl GitHub {
    /// The real GitHub.
    pub fn new() -> GitHub {
        GitHub { agent: build_agent(true), api: API_BASE.to_string(), test_port: None }
    }

    /// A provider whose API base and downloads are `http://127.0.0.1:<port>` (tests only).
    pub fn for_test(port: u16) -> GitHub {
        GitHub { agent: build_agent(false), api: format!("http://127.0.0.1:{port}"), test_port: Some(port) }
    }

    /// Releases of `owner/name`, newest first, drafts left out, at most [`MAX_RELEASES`].
    pub fn releases(&self, repository: &str) -> Result<Vec<Release>, UpdateError> {
        let (owner, name) = repository_parts(repository)
            .ok_or_else(|| UpdateError::BadResponse(format!("\"{repository}\" is not a valid repository name")))?;
        let url = format!("{}/repos/{owner}/{name}/releases?per_page={MAX_RELEASES}", self.api);
        let response = self
            .agent
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .config()
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .call()
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(api_status_error(status, response.headers()));
        }
        let mut bytes = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_LIST_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if bytes.len() as u64 > MAX_LIST_BYTES {
            return Err(UpdateError::BadResponse("the list is too large".into()));
        }
        self.parse_releases(&bytes)
    }

    fn parse_releases(&self, bytes: &[u8]) -> Result<Vec<Release>, UpdateError> {
        let list: Vec<GhRelease> =
            serde_json::from_slice(bytes).map_err(|e| UpdateError::BadResponse(e.to_string()))?;
        Ok(list
            .into_iter()
            .filter(|r| !r.draft && !r.tag_name.trim().is_empty())
            .take(MAX_RELEASES)
            .map(|r| Release {
                name: r.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| r.tag_name.clone()),
                tag: r.tag_name,
                prerelease: r.prerelease,
                published_at: r.published_at.unwrap_or_default(),
                notes: plain_notes(r.body.as_deref().unwrap_or("")),
                html_url: r.html_url,
                assets: r.assets.into_iter().filter_map(|a| self.asset(a)).collect(),
            })
            .collect())
    }

    fn asset(&self, a: GhAsset) -> Option<Asset> {
        if !safe_asset_name(&a.name) || !self.url_allowed(&a.browser_download_url) {
            return None;
        }
        let sha256 = a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).and_then(|hex| {
            (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hex.to_ascii_lowercase())
        });
        Some(Asset { name: a.name, size: a.size, url: a.browser_download_url, sha256 })
    }

    /// Whether this is [`GitHub::for_test`].
    pub(crate) fn is_test(&self) -> bool {
        self.test_port.is_some()
    }

    /// Whether `url` may be fetched (scheme and host rules above).
    pub fn url_allowed(&self, url: &str) -> bool {
        let Some(u) = parse_url(url) else { return false };
        if u.userinfo {
            return false;
        }
        match (u.scheme.as_str(), self.test_port) {
            ("https", _) => {
                (u.port.is_none() || u.port == Some(443)) && DOWNLOAD_HOSTS.iter().any(|h| *h == u.host)
            }
            ("http", Some(port)) => u.host == "127.0.0.1" && u.port == Some(port),
            _ => false,
        }
    }

    /// GET `url` for a download: follows at most 5 redirects, each checked with
    /// [`GitHub::url_allowed`]; sends `Range: bytes=<from>-` when `from > 0`.
    /// Returns the response status, the total length if known, and the body reader.
    ///
    /// `content_length` is the length of the whole file: `Content-Length` for 200, the total of
    /// `Content-Range` for 206. A 206 must start at `from`. Status 416 (range not satisfiable)
    /// is also returned (empty body) so the caller can restart; any other non-2xx status is an
    /// [`UpdateError::Http`].
    pub fn get_download(&self, url: &str, from: u64) -> Result<DownloadResponse, UpdateError> {
        let mut current = url.to_string();
        for _ in 0..=MAX_REDIRECTS {
            if !self.url_allowed(&current) {
                return Err(UpdateError::Http(format!("download address not allowed: {}", short_url(&current))));
            }
            let mut request = self.agent.get(&current).header("Accept-Encoding", "identity");
            if from > 0 {
                request = request.header("Range", format!("bytes={from}-"));
            }
            let response = request.call().map_err(|e| UpdateError::Network(e.to_string()))?;
            let status = response.status().as_u16();
            match status {
                301 | 302 | 303 | 307 | 308 => {
                    let location = response
                        .headers()
                        .get("location")
                        .and_then(|v| v.to_str().ok())
                        .ok_or_else(|| UpdateError::Http(format!("HTTP {status} without a new address")))?;
                    current = resolve_location(&current, location)
                        .ok_or_else(|| UpdateError::Http("redirect to an invalid address".into()))?;
                }
                200 => {
                    let content_length = response.body().content_length();
                    return Ok(DownloadResponse {
                        status,
                        content_length,
                        body: Box::new(response.into_body().into_reader()),
                    });
                }
                206 => {
                    let range = response
                        .headers()
                        .get("content-range")
                        .and_then(|v| v.to_str().ok())
                        .and_then(parse_content_range);
                    let Some((start, total)) = range else {
                        return Err(UpdateError::Http("partial answer without a valid Content-Range".into()));
                    };
                    if start != from {
                        return Err(UpdateError::Http(format!("asked to resume at {from}, the server answered from {start}")));
                    }
                    return Ok(DownloadResponse {
                        status,
                        content_length: total,
                        body: Box::new(response.into_body().into_reader()),
                    });
                }
                416 => {
                    return Ok(DownloadResponse { status, content_length: None, body: Box::new(std::io::empty()) });
                }
                403 | 429 if is_rate_limited(response.headers()) => {
                    return Err(UpdateError::Http(RATE_LIMIT_MESSAGE.into()));
                }
                404 => return Err(UpdateError::Http("file not found".into())),
                _ => return Err(UpdateError::Http(format!("HTTP {status}"))),
            }
        }
        Err(UpdateError::Http("too many redirects".into()))
    }
}

impl Default for GitHub {
    fn default() -> Self {
        GitHub::new()
    }
}

pub struct DownloadResponse {
    /// 200 (whole file) or 206 (resumed from the requested offset).
    pub status: u16,
    pub content_length: Option<u64>,
    pub body: Box<dyn std::io::Read + Send>,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    size: u64,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

fn repository_parts(repository: &str) -> Option<(&str, &str)> {
    let (owner, name) = repository.split_once('/')?;
    let ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s != "."
            && s != ".."
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
    };
    (ok(owner) && ok(name)).then_some((owner, name))
}

fn safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

/// Release notes as plain text: control characters other than line breaks and tabs removed,
/// at most [`MAX_NOTES_CHARS`] characters.
fn plain_notes(body: &str) -> String {
    body.chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .take(MAX_NOTES_CHARS)
        .collect()
}

fn header_str<'a>(headers: &'a ureq::http::HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn is_rate_limited(headers: &ureq::http::HeaderMap) -> bool {
    header_str(headers, "x-ratelimit-remaining").map(str::trim) == Some("0")
        || headers.contains_key("retry-after")
}

fn api_status_error(status: u16, headers: &ureq::http::HeaderMap) -> UpdateError {
    match status {
        403 | 429 if is_rate_limited(headers) => UpdateError::Http(RATE_LIMIT_MESSAGE.into()),
        404 => UpdateError::Http("repository not found".into()),
        _ => UpdateError::Http(format!("HTTP {status}")),
    }
}

/// `bytes <start>-<end>/<total or *>` -> (start, total).
fn parse_content_range(value: &str) -> Option<(u64, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let end: u64 = end.trim().parse().ok()?;
    if end < start {
        return None;
    }
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    Some((start, total))
}

struct ParsedUrl {
    scheme: String,
    userinfo: bool,
    host: String,
    port: Option<u16>,
}

/// Minimal, strict parser for absolute http(s) URLs: what [`GitHub::url_allowed`] checks.
fn parse_url(url: &str) -> Option<ParsedUrl> {
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    // Also refuse a backslash anywhere in the authority: some parsers treat it as a slash.
    if authority.contains('\\') {
        return None;
    }
    let userinfo = authority.contains('@');
    let hostport = authority.rsplit('@').next().unwrap_or("");
    // An IPv6 literal ("[::1]") is never an allowed host; it only has to be split correctly.
    let (host, port_text) = if hostport.starts_with('[') {
        let end = hostport.find(']')?;
        let rest = &hostport[end + 1..];
        let port = if rest.is_empty() { None } else { Some(rest.strip_prefix(':')?) };
        (&hostport[..=end], port)
    } else {
        match hostport.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (hostport, None),
        }
    };
    let port = match port_text {
        None => None,
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => Some(p.parse::<u16>().ok()?),
        Some(_) => return None,
    };
    if host.is_empty() {
        return None;
    }
    // Exactly as given (a trailing dot or other spelling is a different host).
    Some(ParsedUrl { scheme, userinfo, host: host.to_ascii_lowercase(), port })
}

/// Resolves a `Location` header against the URL that answered with it.
fn resolve_location(current: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() {
        return None;
    }
    let lower = location.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Some(location.to_string());
    }
    let (scheme, rest) = current.split_once("://")?;
    if let Some(net) = location.strip_prefix("//") {
        return Some(format!("{scheme}://{net}"));
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let origin = format!("{scheme}://{}", &rest[..authority_end]);
    if location.starts_with('/') {
        return Some(format!("{origin}{}", remove_dot_segments(location)));
    }
    if location.split(['/', '?', '#']).next().is_some_and(|first| first.contains(':')) {
        // Another scheme ("ftp://", "data:..."): never followed.
        return None;
    }
    let path = &rest[authority_end..];
    let path = path.split(['?', '#']).next().unwrap_or("");
    if location.starts_with('?') {
        return Some(format!("{origin}{path}{location}"));
    }
    let dir = match path.rfind('/') {
        Some(i) => &path[..=i],
        None => "/",
    };
    Some(format!("{origin}{}", remove_dot_segments(&format!("{dir}{location}"))))
}

/// RFC 3986 dot-segment removal on the path part (the query is kept as it is).
fn remove_dot_segments(target: &str) -> String {
    let split = target.find(['?', '#']).unwrap_or(target.len());
    let (path, tail) = target.split_at(split);
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    let mut out: Vec<&str> = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        let last = i + 1 == segments.len();
        match *seg {
            "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
        if last && (*seg == "." || *seg == "..") {
            out.push("");
        }
    }
    format!("/{}{tail}", out.join("/"))
}

/// Scheme and host of a URL, for messages (never the full query).
fn short_url(url: &str) -> String {
    match parse_url(url) {
        Some(u) => format!("{}://{}", u.scheme, u.host),
        None => "an invalid address".into(),
    }
}

/// Chooses what to install.
///
/// - Releases with `prerelease` are considered only if `experimental` is true AND the manifest's
///   channels include `experimental`.
/// - Only releases whose tag is a version (see `version.rs`) and newer than `installed` count
///   (any version counts when `installed` is None).
/// - For each such release, newest version first, the first name of
///   `updates.assets.<this system>` that the release has wins; a non-archive asset (AppImage,
///   exe) is used only when `program_name` (the file name of the program in use) is equal to the
///   asset name with any `-v<version>` part ignored, otherwise the next name is tried.
/// - `NothingForThisSystem` when no release has a usable file; `UpToDate` when the newest
///   usable release is not newer than `installed`.
///
/// An `installed` text that is not a version counts as None. With a signing key, the signature
/// asset is looked up by name; a missing one leaves `Candidate::signature` empty (see there).
pub fn pick(
    releases: &[Release],
    updates: &Updates,
    installed: Option<&str>,
    experimental: bool,
    program_name: Option<&str>,
) -> crate::CheckResult {
    pick_for(asset_names(updates), releases, updates, installed, experimental, program_name)
}

fn pick_for(
    names: &[String],
    releases: &[Release],
    updates: &Updates,
    installed: Option<&str>,
    experimental: bool,
    program_name: Option<&str>,
) -> crate::CheckResult {
    let allow_pre = experimental && updates.channels.contains(&Channel::Experimental);
    let mut versioned: Vec<(Version, &Release)> = releases
        .iter()
        .filter(|r| allow_pre || !r.prerelease)
        .filter_map(|r| Version::parse(&r.tag).map(|v| (v, r)))
        .collect();
    // Newest first; equal versions keep GitHub's order (newest published first).
    versioned.sort_by(|a, b| b.0.cmp(&a.0));
    let installed_version = installed.and_then(Version::parse);

    for (version, release) in versioned {
        let Some((asset, archive)) = usable_asset(release, names, program_name) else { continue };
        if let Some(current) = &installed_version
            && version <= *current
        {
            return crate::CheckResult::UpToDate {
                installed: installed.map(str::to_string),
                latest: release.tag.clone(),
            };
        }
        let signature = updates.signing_key.as_ref().and_then(|_| {
            let wanted = format!("{}{}", asset.name, updates.signature_suffix);
            release.assets.iter().find(|a| a.name == wanted).cloned()
        });
        return crate::CheckResult::Available(Candidate {
            release: release.clone(),
            asset: asset.clone(),
            signature,
            archive,
        });
    }
    crate::CheckResult::NothingForThisSystem
}

fn usable_asset<'a>(release: &'a Release, names: &[String], program_name: Option<&str>) -> Option<(&'a Asset, bool)> {
    for wanted in names {
        let Some(asset) = release.assets.iter().find(|a| &a.name == wanted) else { continue };
        if is_archive(&asset.name) {
            return Some((asset, true));
        }
        if program_name.is_some_and(|p| same_program_name(&asset.name, p)) {
            return Some((asset, false));
        }
    }
    None
}

fn is_archive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".zip", ".tar.xz", ".txz", ".tar.gz", ".tgz"].iter().any(|ext| lower.ends_with(ext))
}

/// Names equal ignoring ASCII case and any `-v<version>` / `-<version>` segment.
fn same_program_name(asset: &str, program: &str) -> bool {
    strip_versions(asset) == strip_versions(program)
}

fn is_version_text(s: &str) -> bool {
    let s = s.strip_prefix('v').unwrap_or(s);
    !s.is_empty() && s.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn strip_versions(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let tokens: Vec<&str> = lower.split('-').collect();
    let mut out = String::new();
    for (i, token) in tokens.iter().enumerate() {
        let last = i + 1 == tokens.len();
        let kept: String = if i > 0 && is_version_text(token) {
            continue;
        } else if i > 0 && last {
            // "v0.5.3.appimage": the version runs up to the extension.
            match version_prefix_len(token) {
                Some(n) => token[n..].to_string(),
                None => token.to_string(),
            }
        } else {
            token.to_string()
        };
        if !out.is_empty() && !kept.starts_with('.') {
            out.push('-');
        }
        out.push_str(&kept);
    }
    out
}

/// For `v1.2.3.ext` returns the length of `v1.2.3` (the rest starts with `.` and a non-digit).
fn version_prefix_len(token: &str) -> Option<usize> {
    let bytes = token.as_bytes();
    let mut i = usize::from(bytes.first() == Some(&b'v'));
    if !bytes.get(i).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    while i < bytes.len()
        && (bytes[i].is_ascii_digit() || (bytes[i] == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)))
    {
        i += 1;
    }
    (bytes.get(i) == Some(&b'.')).then_some(i)
}

/// The asset names for the system this was built for.
pub fn asset_names(updates: &Updates) -> &[String] {
    if cfg!(windows) { &updates.assets.windows } else { &updates.assets.linux }
}

/// A tiny HTTP/1.1 server for tests: fixed routes, Range support, one thread per connection.
#[cfg(test)]
pub(crate) mod test_server {
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    pub(crate) struct Route {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
        /// Answer `Range: bytes=N-` with 206 (or 416).
        pub ranges: bool,
        /// Send no Content-Length; the body ends when the connection closes.
        pub no_length: bool,
    }

    impl Route {
        pub fn ok(body: impl Into<Vec<u8>>) -> Route {
            Route { status: 200, body: body.into(), ..Route::default() }
        }
        pub fn file(body: impl Into<Vec<u8>>) -> Route {
            Route { status: 200, body: body.into(), ranges: true, ..Route::default() }
        }
        pub fn status(status: u16) -> Route {
            Route { status, ..Route::default() }
        }
        pub fn redirect(to: &str) -> Route {
            Route { status: 302, headers: vec![("Location".into(), to.into())], ..Route::default() }
        }
        pub fn header(mut self, name: &str, value: &str) -> Route {
            self.headers.push((name.into(), value.into()));
            self
        }
    }

    #[derive(Clone, Debug)]
    pub(crate) struct Request {
        pub path: String,
        /// Lower-case names.
        pub headers: Vec<(String, String)>,
    }

    impl Request {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
        }
    }

    #[derive(Clone)]
    pub(crate) struct Server {
        pub port: u16,
        routes: Arc<Mutex<HashMap<String, Route>>>,
        requests: Arc<Mutex<Vec<Request>>>,
    }

    impl Server {
        pub fn start() -> Server {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let port = listener.local_addr().expect("addr").port();
            let server = Server { port, routes: Arc::default(), requests: Arc::default() };
            let shared = server.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let s = shared.clone();
                    std::thread::spawn(move || s.handle(stream));
                }
            });
            server
        }

        pub fn route(&self, path: &str, route: Route) {
            self.routes.lock().unwrap().insert(path.to_string(), route);
        }

        pub fn url(&self, path: &str) -> String {
            format!("http://127.0.0.1:{}{path}", self.port)
        }

        pub fn requests(&self) -> Vec<Request> {
            self.requests.lock().unwrap().clone()
        }

        pub fn count(&self) -> usize {
            self.requests.lock().unwrap().len()
        }

        fn handle(&self, mut stream: TcpStream) {
            let mut head = Vec::new();
            let mut byte = [0u8; 1024];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 64 * 1024 {
                match stream.read(&mut byte) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => head.extend_from_slice(&byte[..n]),
                }
            }
            let text = String::from_utf8_lossy(&head).to_string();
            let mut lines = text.split("\r\n");
            let path = lines.next().unwrap_or("").split(' ').nth(1).unwrap_or("").to_string();
            let headers: Vec<(String, String)> = lines
                .take_while(|l| !l.is_empty())
                .filter_map(|l| l.split_once(':'))
                .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
                .collect();
            let request = Request { path: path.clone(), headers };
            let range = request.header("range").and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.strip_suffix('-'))
                .and_then(|r| r.parse::<usize>().ok());
            self.requests.lock().unwrap().push(request);
            let route = self.routes.lock().unwrap().get(&path).cloned().unwrap_or_else(|| Route::status(404));

            let mut status = route.status;
            let mut body = route.body.clone();
            let mut extra = route.headers.clone();
            if route.ranges
                && status == 200
                && let Some(start) = range
            {
                let len = route.body.len();
                if start >= len {
                    status = 416;
                    body.clear();
                    extra.push(("Content-Range".into(), format!("bytes */{len}")));
                } else {
                    status = 206;
                    body = route.body[start..].to_vec();
                    extra.push(("Content-Range".into(), format!("bytes {start}-{}/{len}", len - 1)));
                }
            }
            let mut out = format!("HTTP/1.1 {status} X\r\nConnection: close\r\n");
            if !route.no_length {
                out.push_str(&format!("Content-Length: {}\r\n", body.len()));
            }
            for (n, v) in &extra {
                out.push_str(&format!("{n}: {v}\r\n"));
            }
            out.push_str("\r\n");
            let _ = stream.write_all(out.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_server::{Route, Server};
    use super::*;
    use crate::CheckResult;

    const RELEASES_PATH: &str = "/repos/owner/game/releases?per_page=30";

    fn hash(c: char) -> String {
        std::iter::repeat_n(c, 64).collect()
    }

    // ---- url rules ----

    #[test]
    fn real_provider_allows_only_https_to_github_hosts() {
        let gh = GitHub::new();
        assert!(gh.url_allowed("https://github.com/o/n/releases/download/v1/a.zip"));
        assert!(gh.url_allowed("https://objects.githubusercontent.com/x?sig=1"));
        assert!(gh.url_allowed("https://release-assets.githubusercontent.com/x"));
        assert!(!gh.url_allowed("https://api.github.com/repos/o/n/releases"), "the API host serves no downloads");
        assert!(gh.url_allowed("HTTPS://GitHub.com/o"));
        assert!(gh.url_allowed("https://github.com:443/o"));
        for bad in [
            "http://github.com/o/n",
            "https://github.com.evil.org/o",
            "https://evilgithub.com/o",
            "https://evil.org/github.com/o",
            "https://user@github.com/o",
            "https://user:pw@github.com/o",
            "https://github.com@evil.org/o",
            "https://github.com:8443/o",
            "https://github.com:/o",
            "https://github.com./o",
            "https://github.com\\@evil.org/o",
            "https://[::1]/o",
            "ftp://github.com/o",
            "github.com/o",
            "https:///o",
            "https://git hub.com/o",
            "http://127.0.0.1:8080/x",
            "",
        ] {
            assert!(!gh.url_allowed(bad), "{bad} must be refused");
        }
    }

    /// Design rule 1 names exactly three download hosts; the API host serves JSON, not files.
    #[test]
    fn downloads_only_from_the_three_design_hosts() {
        let gh = GitHub::new();
        assert!(!gh.url_allowed("https://api.github.com/repos/o/n/releases/assets/1"));
        assert_eq!(DOWNLOAD_HOSTS, ["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"]);
        // Look-alike spellings of the allowed hosts.
        for bad in [
            "https://xn--github-8ya.com/o",
            "https://github.com%2eevil.org/o",
            "https://github%2ecom/o",
            "https://github.com;evil.org/o",
            "https://evil.org#@github.com/o",
            "https://evil.org?@github.com/o",
            "https://github.com:443:443/o",
            "https://github.com:0443x/o",
            "https://ｇithub.com/o",
            "https://github.com:65536/o",
        ] {
            assert!(!gh.url_allowed(bad), "{bad} must be refused");
        }
        // A redirect from an allowed host to an http address of an allowed host is refused.
        let to_http = resolve_location("https://github.com/o/n/a.zip", "http://objects.githubusercontent.com/x").unwrap();
        assert!(!gh.url_allowed(&to_http));
        let protocol_relative = resolve_location("https://github.com/o/a.zip", "//evil.org/x").unwrap();
        assert!(!gh.url_allowed(&protocol_relative));
    }

    #[test]
    fn test_provider_allows_only_its_local_port() {
        let gh = GitHub::for_test(4321);
        assert!(gh.url_allowed("http://127.0.0.1:4321/x"));
        assert!(gh.url_allowed("https://github.com/x"));
        assert!(!gh.url_allowed("http://127.0.0.1:4322/x"));
        assert!(!gh.url_allowed("http://127.0.0.1/x"));
        assert!(!gh.url_allowed("http://localhost:4321/x"));
        assert!(!gh.url_allowed("http://github.com/x"));
        assert!(!gh.url_allowed("http://u@127.0.0.1:4321/x"));
    }

    #[test]
    fn locations_resolve_against_the_current_url() {
        let cur = "http://127.0.0.1:9/a/b/file.zip?x=1";
        assert_eq!(resolve_location(cur, "/c").as_deref(), Some("http://127.0.0.1:9/c"));
        assert_eq!(resolve_location(cur, "d.zip").as_deref(), Some("http://127.0.0.1:9/a/b/d.zip"));
        assert_eq!(resolve_location(cur, "../../../e").as_deref(), Some("http://127.0.0.1:9/e"));
        assert_eq!(resolve_location(cur, "./f/./g/..").as_deref(), Some("http://127.0.0.1:9/a/b/f/"));
        assert_eq!(resolve_location(cur, "/x/../y?q=../z").as_deref(), Some("http://127.0.0.1:9/y?q=../z"));
        assert_eq!(resolve_location(cur, "?y=2").as_deref(), Some("http://127.0.0.1:9/a/b/file.zip?y=2"));
        assert_eq!(resolve_location(cur, "//github.com/x").as_deref(), Some("http://github.com/x"));
        assert_eq!(resolve_location(cur, "https://github.com/x").as_deref(), Some("https://github.com/x"));
        assert_eq!(resolve_location(cur, "data:text/html,hi"), None);
        assert_eq!(resolve_location(cur, "javascript:alert(1)"), None);
        assert_eq!(resolve_location(cur, ""), None);
    }

    #[test]
    fn content_range_is_parsed() {
        assert_eq!(parse_content_range("bytes 10-99/100"), Some((10, Some(100))));
        assert_eq!(parse_content_range("bytes 0-9/*"), Some((0, None)));
        assert_eq!(parse_content_range("bytes 9-1/100"), None);
        assert_eq!(parse_content_range("items 0-1/2"), None);
    }

    // ---- release list ----

    fn sample_list(server: &Server) -> String {
        let ok = server.url("/dl/Game-windows-x64.zip");
        serde_json::json!([
            {
                "tag_name": "v0.6.0", "name": null, "prerelease": false, "draft": true,
                "published_at": null, "body": null, "html_url": "https://github.com/owner/game/releases/tag/v0.6.0",
                "assets": []
            },
            {
                "tag_name": "v0.5.3", "name": "Version 0.5.3", "prerelease": false, "draft": false,
                "published_at": "2026-01-02T03:04:05Z", "body": "Fixes\r\n<b>bold</b>\u{0007}",
                "html_url": "https://github.com/owner/game/releases/tag/v0.5.3",
                "assets": [
                    { "name": "Game-windows-x64.zip", "size": 10, "browser_download_url": ok,
                      "digest": format!("sha256:{}", hash('A')), "extra": 1 },
                    { "name": "nodigest.zip", "size": 1, "browser_download_url": "https://github.com/a/b", "digest": null },
                    { "name": "md5.zip", "size": 1, "browser_download_url": "https://github.com/a/b", "digest": "md5:abc" },
                    { "name": "short.zip", "size": 1, "browser_download_url": "https://github.com/a/b", "digest": "sha256:abc" },
                    { "name": "../evil.zip", "size": 1, "browser_download_url": "https://github.com/a/b" },
                    { "name": "a/b.zip", "size": 1, "browser_download_url": "https://github.com/a/b" },
                    { "name": "a\\b.zip", "size": 1, "browser_download_url": "https://github.com/a/b" },
                    { "name": ".hidden", "size": 1, "browser_download_url": "https://github.com/a/b" },
                    { "name": "elsewhere.zip", "size": 1, "browser_download_url": "https://evil.example/a" },
                    { "name": "plainhttp.zip", "size": 1, "browser_download_url": "http://github.com/a" }
                ]
            },
            {
                "tag_name": "v0.5.3-beta.1", "name": "", "prerelease": true, "draft": false,
                "published_at": "2026-01-01T00:00:00Z", "body": "x".repeat(30_000),
                "html_url": "https://github.com/owner/game/releases/tag/v0.5.3-beta.1", "assets": []
            }
        ])
        .to_string()
    }

    #[test]
    fn releases_are_parsed_and_cleaned() {
        let server = Server::start();
        server.route(RELEASES_PATH, Route::ok(sample_list(&server)));
        let gh = GitHub::for_test(server.port);
        let list = gh.releases("owner/game").unwrap();
        assert_eq!(list.len(), 2, "the draft is left out");
        let r = &list[0];
        assert_eq!(r.tag, "v0.5.3");
        assert_eq!(r.name, "Version 0.5.3");
        assert!(!r.prerelease);
        assert_eq!(r.published_at, "2026-01-02T03:04:05Z");
        assert_eq!(r.notes, "Fixes\n<b>bold</b>", "plain text: control characters removed, markup kept as text");
        let names: Vec<&str> = r.assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Game-windows-x64.zip", "nodigest.zip", "md5.zip", "short.zip"]);
        assert_eq!(r.assets[0].sha256.as_deref(), Some(hash('a').as_str()), "digest is lower-cased");
        assert_eq!(r.assets[0].size, 10);
        assert_eq!(r.assets[0].url, server.url("/dl/Game-windows-x64.zip"));
        assert!(r.assets[1..].iter().all(|a| a.sha256.is_none()));
        let beta = &list[1];
        assert!(beta.prerelease);
        assert_eq!(beta.name, "v0.5.3-beta.1", "an empty name falls back to the tag");
        assert_eq!(beta.notes.chars().count(), 20_000);

        let req = &server.requests()[0];
        assert_eq!(req.path, RELEASES_PATH);
        assert_eq!(req.header("user-agent"), Some(concat!("recomp-hub/", env!("CARGO_PKG_VERSION"))));
        assert_eq!(req.header("accept"), Some("application/vnd.github+json"));
        assert_eq!(req.header("x-github-api-version"), Some("2022-11-28"));
        assert!(req.header("cookie").is_none() && req.header("authorization").is_none());
    }

    #[test]
    fn release_list_is_capped() {
        let server = Server::start();
        let many: Vec<serde_json::Value> = (0..40)
            .map(|i| serde_json::json!({ "tag_name": format!("v1.{i}"), "html_url": "", "assets": [] }))
            .collect();
        server.route(RELEASES_PATH, Route::ok(serde_json::Value::Array(many).to_string()));
        let list = GitHub::for_test(server.port).releases("owner/game").unwrap();
        assert_eq!(list.len(), MAX_RELEASES);
        assert_eq!(list[0].tag, "v1.0");
    }

    #[test]
    fn oversized_or_broken_lists_are_refused() {
        let server = Server::start();
        let gh = GitHub::for_test(server.port);
        server.route(RELEASES_PATH, Route::ok(vec![b' '; MAX_LIST_BYTES as usize + 1]));
        assert!(matches!(gh.releases("owner/game"), Err(UpdateError::BadResponse(_))));
        server.route(RELEASES_PATH, Route::ok("{\"not\": \"a list\"}"));
        assert!(matches!(gh.releases("owner/game"), Err(UpdateError::BadResponse(_))));
    }

    #[test]
    fn http_errors_have_clear_messages() {
        let server = Server::start();
        let gh = GitHub::for_test(server.port);
        let message = |route: Route| {
            server.route(RELEASES_PATH, route);
            match gh.releases("owner/game") {
                Err(UpdateError::Http(m)) => m,
                other => panic!("expected Http error, got {other:?}"),
            }
        };
        assert_eq!(message(Route::status(403).header("X-RateLimit-Remaining", "0")), RATE_LIMIT_MESSAGE);
        assert_eq!(message(Route::status(429).header("Retry-After", "60")), RATE_LIMIT_MESSAGE);
        assert_eq!(message(Route::status(403)), "HTTP 403");
        assert_eq!(message(Route::status(404)), "repository not found");
        assert_eq!(message(Route::status(500)), "HTTP 500");
    }

    #[test]
    fn bad_repository_names_send_no_request() {
        let server = Server::start();
        let gh = GitHub::for_test(server.port);
        for bad in ["owner", "owner/", "/game", "owner/game/extra", "../game", "owner/..", "own er/game", "owner/game?x=1", "o%2F/g"] {
            assert!(matches!(gh.releases(bad), Err(UpdateError::BadResponse(_))), "{bad}");
        }
        assert_eq!(server.count(), 0);
    }

    #[test]
    fn unreachable_server_is_a_network_error() {
        // Bind and drop to get a port nobody listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(matches!(GitHub::for_test(port).releases("owner/game"), Err(UpdateError::Network(_))));
    }

    // ---- downloads and redirects ----

    fn read_all(mut r: DownloadResponse) -> Vec<u8> {
        let mut v = Vec::new();
        r.body.read_to_end(&mut v).unwrap();
        v
    }

    #[test]
    fn redirects_to_allowed_addresses_are_followed() {
        let server = Server::start();
        server.route("/file", Route::file(b"0123456789".to_vec()));
        server.route("/rel/start", Route::redirect("../file"));
        server.route("/abs", Route::redirect(&server.url("/rel/start")));
        server.route("/root", Route::redirect("/abs"));
        let gh = GitHub::for_test(server.port);
        let resp = gh.get_download(&server.url("/root"), 0).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.content_length, Some(10));
        assert_eq!(read_all(resp), b"0123456789");
        let paths: Vec<String> = server.requests().into_iter().map(|r| r.path).collect();
        assert_eq!(paths, ["/root", "/abs", "/rel/start", "/file"]);
    }

    #[test]
    fn redirects_to_other_hosts_are_refused() {
        let server = Server::start();
        let gh = GitHub::for_test(server.port);
        for (path, to) in [
            ("/ext", "https://evil.example.com/x".to_string()),
            ("/plain", "http://github.com/x".to_string()),
            ("/port", "http://127.0.0.1:1/x".to_string()),
            ("/scheme", "file:///etc/passwd".to_string()),
        ] {
            server.route(path, Route::redirect(&to));
            assert!(matches!(gh.get_download(&server.url(path), 0), Err(UpdateError::Http(_))), "{to}");
        }
        assert_eq!(server.count(), 4, "nothing was fetched after a refused redirect");
    }

    #[test]
    fn redirect_loops_stop() {
        let server = Server::start();
        server.route("/loop", Route::redirect("/loop"));
        let gh = GitHub::for_test(server.port);
        match gh.get_download(&server.url("/loop"), 0) {
            Err(UpdateError::Http(m)) => assert_eq!(m, "too many redirects"),
            other => panic!("{:?}", other.map(|r| r.status)),
        }
        assert_eq!(server.count(), MAX_REDIRECTS + 1);
    }

    #[test]
    fn ranges_are_requested_and_checked() {
        let server = Server::start();
        server.route("/file", Route::file(b"0123456789".to_vec()));
        let gh = GitHub::for_test(server.port);
        let resp = gh.get_download(&server.url("/file"), 4).unwrap();
        assert_eq!(resp.status, 206);
        assert_eq!(resp.content_length, Some(10), "total length of the file");
        assert_eq!(read_all(resp), b"456789");
        assert_eq!(server.requests()[0].header("range"), Some("bytes=4-"));
        assert!(server.requests()[0].header("accept-encoding").is_some_and(|v| v == "identity"));
        assert_eq!(gh.get_download(&server.url("/file"), 10).unwrap().status, 416);

        server.route("/wrong", Route::status(206).header("Content-Range", "bytes 0-9/10"));
        assert!(matches!(gh.get_download(&server.url("/wrong"), 4), Err(UpdateError::Http(_))));
        assert!(matches!(gh.get_download(&server.url("/missing"), 0), Err(UpdateError::Http(_))));
    }

    #[test]
    fn disallowed_download_urls_send_nothing() {
        let server = Server::start();
        let gh = GitHub::for_test(server.port);
        assert!(gh.get_download("http://localhost:1/x", 0).is_err());
        assert_eq!(server.count(), 0);
        assert!(GitHub::new().get_download(&server.url("/x"), 0).is_err());
        assert_eq!(server.count(), 0, "the real provider never talks plain http");
    }

    // ---- pick ----

    fn updates(channels: &[&str], names: &[&str], signing_key: Option<&str>) -> Updates {
        serde_json::from_value(serde_json::json!({
            "provider": "github",
            "repository": "owner/game",
            "assets": { "windows": names, "linux": names },
            "channels": channels,
            "signing_key": signing_key,
            "signature_suffix": ".minisig",
        }))
        .unwrap()
    }

    fn asset(name: &str) -> Asset {
        Asset { name: name.into(), size: 1, url: format!("https://github.com/o/g/{name}"), sha256: Some(hash('0')) }
    }

    fn release(tag: &str, prerelease: bool, assets: &[&str]) -> Release {
        Release {
            tag: tag.into(),
            name: tag.into(),
            prerelease,
            published_at: String::new(),
            notes: String::new(),
            html_url: String::new(),
            assets: assets.iter().map(|a| asset(a)).collect(),
        }
    }

    fn available(result: CheckResult) -> Candidate {
        match result {
            CheckResult::Available(c) => c,
            other => panic!("expected Available, got {other:?}"),
        }
    }

    const ZIP: &str = "Game-x64.zip";

    #[test]
    fn channels_decide_about_prereleases() {
        let list = [release("v0.6.0-beta.1", true, &[ZIP]), release("v0.5.3", false, &[ZIP]), release("v0.5.2", false, &[ZIP])];
        let stable = updates(&[], &[ZIP], None);
        assert_eq!(available(pick(&list, &stable, Some("0.5.2"), true, None)).release.tag, "v0.5.3", "no channels: stable only");
        let both = updates(&["stable", "experimental"], &[ZIP], None);
        assert_eq!(available(pick(&list, &both, Some("0.5.2"), true, None)).release.tag, "v0.6.0-beta.1");
        assert_eq!(available(pick(&list, &both, Some("0.5.2"), false, None)).release.tag, "v0.5.3");
        let stable_named = updates(&["stable"], &[ZIP], None);
        assert_eq!(available(pick(&list, &stable_named, None, true, None)).release.tag, "v0.5.3");
    }

    #[test]
    fn installed_version_decides_up_to_date() {
        let list = [release("v0.5.2", false, &[ZIP]), release("v0.5.3", false, &[ZIP])];
        let u = updates(&[], &[ZIP], None);
        assert_eq!(available(pick(&list, &u, None, false, None)).release.tag, "v0.5.3", "newest first, whatever the order");
        assert_eq!(
            pick(&list, &u, Some("MyGame 0.5.3 (abc)"), false, None),
            CheckResult::UpToDate { installed: Some("MyGame 0.5.3 (abc)".into()), latest: "v0.5.3".into() }
        );
        assert!(matches!(pick(&list, &u, Some("0.6"), false, None), CheckResult::UpToDate { .. }));
        assert_eq!(available(pick(&list, &u, Some("unknown build"), false, None)).release.tag, "v0.5.3");
        let one_two = [release("v1.2", false, &[ZIP])];
        assert!(matches!(pick(&one_two, &u, Some("1.2.0"), false, None), CheckResult::UpToDate { .. }));
    }

    #[test]
    fn tags_that_are_not_versions_are_ignored() {
        let list = [release("nightly", false, &[ZIP]), release("latest", false, &[ZIP])];
        assert_eq!(pick(&list, &updates(&[], &[ZIP], None), None, false, None), CheckResult::NothingForThisSystem);
    }

    #[test]
    fn asset_preference_and_single_files() {
        let exe = "Game-x64.exe";
        let u = updates(&[], &[ZIP, exe], None);
        let both = [release("v2", false, &[exe, ZIP])];
        let c = available(pick(&both, &u, None, false, Some("game-x64.exe")));
        assert_eq!((c.asset.name.as_str(), c.archive), (ZIP, true), "the first listed name wins");

        let exe_only = [release("v2", false, &[exe]), release("v1", false, &[ZIP])];
        let c = available(pick(&exe_only, &u, None, false, Some("GAME-X64.EXE")));
        assert_eq!((c.asset.name.as_str(), c.archive, c.release.tag.as_str()), (exe, false, "v2"));
        let c = available(pick(&exe_only, &u, None, false, None));
        assert_eq!(c.release.tag, "v1", "a single file needs the program name; the older archive is used");
        let c = available(pick(&exe_only, &u, None, false, Some("Other.exe")));
        assert_eq!(c.release.tag, "v1");
        assert!(matches!(pick(&exe_only, &u, Some("1.0"), false, Some("Other.exe")), CheckResult::UpToDate { .. }));
        assert_eq!(pick(&exe_only[..1], &u, None, false, None), CheckResult::NothingForThisSystem);
        let none = [release("v3", false, &["Game-other.zip"])];
        assert_eq!(pick(&none, &u, None, false, None), CheckResult::NothingForThisSystem);
    }

    /// Every archive type the extractor accepts is picked as an archive, so a package is never
    /// skipped or mistaken for a single program file.
    #[test]
    fn every_extractor_archive_type_is_an_archive() {
        for name in ["Game.zip", "Game.tar.xz", "Game.txz", "Game.tar.gz", "Game.tgz", "GAME.TXZ"] {
            assert_eq!(is_archive(name), crate::archive::Kind::from_name(name).is_some(), "{name}");
            let list = [release("v1", false, &[name])];
            let c = available(pick(&list, &updates(&[], &[name], None), None, false, None));
            assert!(c.archive, "{name}");
        }
        for name in ["Game.exe", "Game.AppImage", "Game.tar.bz2", "Game.zip.minisig"] {
            assert_eq!(is_archive(name), crate::archive::Kind::from_name(name).is_some(), "{name}");
        }
    }

    /// Version tricks: none of these may make an older release look newer.
    #[test]
    fn older_releases_never_look_newer() {
        let u = updates(&["stable", "experimental"], &[ZIP], None);
        for (installed, tags) in [
            ("0.5.10", &["v0.5.9", "v0.5.10"][..]),
            ("v1.0", &["v1.0.0-rc1", "v1.0.0-rc.99", "1.0.0+build.9"][..]),
            ("1.0.0", &["v1.0", "V1", "v1.0.0.0", "v01.00.00"][..]),
            ("2.0.0-beta.2", &["v2.0.0-beta.1", "v2.0.0-beta", "v2.0.0-alpha.9", "v1.99.99"][..]),
        ] {
            for experimental in [false, true] {
                let list: Vec<Release> = tags.iter().map(|t| release(t, t.contains('-'), &[ZIP])).collect();
                assert!(
                    !matches!(pick(&list, &u, Some(installed), experimental, None), CheckResult::Available(_)),
                    "{tags:?} offered over {installed}"
                );
            }
        }
    }

    #[test]
    fn appimage_names_ignore_version_parts() {
        let versioned = "Game-v0.5.3-linux-x64.AppImage";
        let plain = "Game-linux-x64.AppImage";
        let list = [release("v0.5.3", false, &[versioned, plain])];
        let c = available(pick(&list, &updates(&[], &[versioned], None), None, false, Some(plain)));
        assert_eq!((c.asset.name.as_str(), c.archive), (versioned, false));
        let c = available(pick(&list, &updates(&[], &[plain], None), None, false, Some("Game-v0.5.2-linux-x64.AppImage")));
        assert_eq!(c.asset.name, plain);
        assert_eq!(
            pick(&list, &updates(&[], &[plain], None), None, false, Some("Game-linux-arm64.AppImage")),
            CheckResult::NothingForThisSystem
        );

        assert!(same_program_name("Game-v0.5.3.AppImage", "game.appimage"));
        assert!(same_program_name("Game-0.5.3-x64.AppImage", "Game-x64.AppImage"));
        assert!(same_program_name("Game-v1.2-x64", "Game-x64"));
        assert!(!same_program_name("Game2-x64.AppImage", "Game-x64.AppImage"));
        assert!(!same_program_name("Game-x64.AppImage", "Game-x86.AppImage"));
        assert!(!same_program_name("v1.2-x64.AppImage", "x64.AppImage"), "the first part is the name itself");
    }

    #[test]
    fn signature_asset_is_attached_when_a_key_is_set() {
        let key = Some("RWxxxx");
        let signed = [release("v1", false, &[ZIP, "Game-x64.zip.minisig"])];
        let c = available(pick(&signed, &updates(&[], &[ZIP], key), None, false, None));
        assert_eq!(c.signature.map(|s| s.name).as_deref(), Some("Game-x64.zip.minisig"));
        let c = available(pick(&signed, &updates(&[], &[ZIP], None), None, false, None));
        assert!(c.signature.is_none(), "no key: no signature needed");
        let unsigned = [release("v1", false, &[ZIP])];
        let c = available(pick(&unsigned, &updates(&[], &[ZIP], key), None, false, None));
        assert!(c.signature.is_none(), "still offered; verify_signature refuses it later");
    }
}
