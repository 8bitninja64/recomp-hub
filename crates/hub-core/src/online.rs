//! Online setup (`[online]`, docs/PHASE4_DESIGN.md "Online setup"): the game's own multiplayer
//! keys in `paths.config` (resolved with [`GameContext::config_path`]), read and written with
//! the same strict rules as Recomp Options ([`crate::options`]): `crate::ini::read` /
//! `crate::ini::apply_file`, read-back verified, refused while the game runs or while a Safe
//! Mode restore holds the key, refused for a key the file holds ambiguously.
//!
//! Nothing here opens a port, changes or reads firewall rules, or sends network traffic. The
//! checks (`needs`) are read-only notes and never block a save. The game's friend code and
//! identity file are never read.

use crate::context::GameContext;
use crate::ini::{self, IniError, Values};
use crate::net::Adapter;
use crate::options::{OptionsError, RowState, SafeModeHold, TextRule};
use hub_manifest::{Need, Online, Protocol};
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;

/// An on/off key's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchState {
    On,
    Off,
    /// The key is missing.
    NotSet,
    /// A value that is neither the declared on/off word nor (when those are boolean words) an
    /// equal classic boolean word ([`crate::ini::classic_bool`]); raw, control characters removed.
    Custom { value: String },
    /// "Cannot be read safely: <reason>"; no writes offered.
    Unreadable { reason: String },
}

/// The on/off row of the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchRow {
    pub key: String,
    pub label: String,
    /// When `held_by_safe_mode`, the player's own value Safe Mode will put back.
    pub state: SwitchState,
    pub held_by_safe_mode: bool,
}

/// An extra switch (`[[online.extra]]`), by its index in the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraRow {
    pub index: usize,
    pub switch: SwitchRow,
    /// False when `only_for` names a network choice that is not the current one.
    pub visible: bool,
}

/// A network choice as shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkChoiceView {
    pub id: String,
    pub label: String,
    pub help: String,
}

/// A read-only check's note (`needs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckNote {
    pub need: Need,
    /// Steam: Some(true) a Steam client process runs, Some(false) none runs; firewall: None
    /// (Recomp Hub cannot know).
    pub ok: Option<bool>,
    /// The text shown (Steam: also says Recomp Hub cannot tell whether the player is signed
    /// in; firewall: [`firewall_text`]).
    pub text: String,
}

/// How players find each other (`[online.network]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkRow {
    pub key: String,
    pub choices: Vec<NetworkChoiceView>,
    /// `Choice { id }` (the choice whose `value` the key holds), `NotSet`, `Custom`
    /// (raw value under the key name) or `Unreadable`.
    pub state: crate::options::RowState,
    pub held_by_safe_mode: bool,
    /// Notes of the current choice's `needs`.
    pub notes: Vec<CheckNote>,
}

/// The address row's current value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressState {
    /// The key holds the manifest's `automatic` value.
    Automatic,
    /// An IPv4 address; `on_this_pc` false is shown "<addr> (not on this PC now)" and kept
    /// unless the player changes it.
    Address { address: Ipv4Addr, on_this_pc: bool },
    NotSet,
    /// Not the automatic value and not an IPv4 address (raw, control characters removed).
    Custom { value: String },
    Unreadable { reason: String },
}

/// Which address to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressChoice {
    Automatic,
    Address(Ipv4Addr),
}

/// Which of this PC's addresses the game uses (`[online.address]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressRow {
    pub key: String,
    /// The value meaning "let the game choose".
    pub automatic_value: String,
    /// What the game would pick now ([`crate::net::automatic`]), shown as "Automatic (...)".
    pub automatic: Option<Adapter>,
    /// This PC's usable addresses, each offered as a choice.
    pub adapters: Vec<Adapter>,
    pub state: AddressState,
    pub held_by_safe_mode: bool,
}

/// The player's online name (`[online.name]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameRow {
    pub key: String,
    pub rule: TextRule,
    /// `Text { value }`, `NotSet` or `Unreadable`.
    pub state: crate::options::RowState,
    pub held_by_safe_mode: bool,
}

/// Everything the online page shows, read from the config file now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlineState {
    pub label: String,
    pub description: String,
    pub enabled: SwitchRow,
    pub network: Option<NetworkRow>,
    pub address: Option<AddressRow>,
    pub name: Option<NameRow>,
    pub extras: Vec<ExtraRow>,
    /// Firewall guidance ([`firewall_text`]) when `[[online.ports]]` is not empty, else None.
    pub firewall: Option<String>,
    /// "Applies at the next start" after a change.
    pub restart: bool,
    pub note: String,
    pub guide_url: Option<String>,
    pub report_url: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum OnlineError {
    #[error("This game has no online setup.")]
    NoOnline,
    #[error("Unknown network choice \"{0}\".")]
    UnknownNetwork(String),
    #[error("Unknown switch {0}.")]
    UnknownExtra(usize),
    #[error("This game's online setup has no {0} setting.")]
    NotOffered(&'static str),
    /// The shared refusals and write errors (game running, held by Safe Mode, unreadable,
    /// empty name, INI refusal, read-back mismatch, I/O).
    #[error(transparent)]
    Options(#[from] OptionsError),
}

/// The page's state: reads the keys, lists this PC's addresses ([`crate::net::game_list`]) and
/// runs the read-only checks ([`steam_running`]).
pub fn state(ctx: &GameContext, held: &SafeModeHold) -> Result<OnlineState, OnlineError> {
    reread(ctx, held, &Env::Live)
}

/// [`state`] with the adapters and the Steam check given (for tests and for callers that
/// already have them). `adapters` is the list as the game sees it ([`crate::net::game_list`]):
/// "Automatic" is picked from all of it, the choices offered are its usable addresses
/// ([`crate::net::usable`]).
pub fn state_with(ctx: &GameContext, held: &SafeModeHold, adapters: Vec<Adapter>, steam_running: bool) -> Result<OnlineState, OnlineError> {
    build(ctx, held, adapters, &|| steam_running)
}

/// Writes `on`/`off` to `enabled_key`; returns the re-read state, Err unless it reads back.
pub fn set_enabled(ctx: &GameContext, held: &SafeModeHold, on: bool, game_running: bool) -> Result<OnlineState, OnlineError> {
    set_enabled_in(ctx, held, on, game_running, &Env::Live)
}

/// Writes the `value` of network choice `choice_id`; returns the re-read state, Err unless it
/// reads back.
pub fn set_network(ctx: &GameContext, held: &SafeModeHold, choice_id: &str, game_running: bool) -> Result<OnlineState, OnlineError> {
    set_network_in(ctx, held, choice_id, game_running, &Env::Live)
}

/// Writes the automatic value or an address. Only addresses of this PC are offered by the
/// screens, but any IPv4 address is accepted here (the configured one may be "not on this PC
/// now"). Returns the re-read state, Err unless it reads back.
pub fn set_address(ctx: &GameContext, held: &SafeModeHold, choice: AddressChoice, game_running: bool) -> Result<OnlineState, OnlineError> {
    set_address_in(ctx, held, choice, game_running, &Env::Live)
}

/// Cleans `text` with [`crate::options::clean_text`] (the game's `cleanName`), writes the
/// cleaned value, returns the re-read state, Err unless it reads back. An empty cleaned name is
/// refused.
pub fn set_name(ctx: &GameContext, held: &SafeModeHold, text: &str, game_running: bool) -> Result<OnlineState, OnlineError> {
    set_name_in(ctx, held, text, game_running, &Env::Live)
}

/// Writes `on`/`off` of extra switch `index`; returns the re-read state, Err unless it reads
/// back.
pub fn set_extra(ctx: &GameContext, held: &SafeModeHold, index: usize, on: bool, game_running: bool) -> Result<OnlineState, OnlineError> {
    set_extra_in(ctx, held, index, on, game_running, &Env::Live)
}

/// Whether a Steam client process is running (Windows: a process named `steam.exe`, ignoring
/// case; Linux: a process whose `/proc/<pid>/comm` is `steam`; other Unix systems without
/// `/proc`: `~/.steam/steam.pid` naming a live process of this user). Read-only; it reads only
/// the process list (and that pid file) and cannot tell whether the player is signed in.
pub fn steam_running() -> bool {
    steam::running()
}

/// Firewall guidance from `[[online.ports]]`: "allow <program_name> on your private network for
/// UDP ... and TCP ...", plus the guide's warning not to disable the firewall or forward the
/// ports to the internet. Recomp Hub never changes firewall rules.
pub fn firewall_text(online: &Online, program_name: &str) -> String {
    // Ports per protocol, in the manifest's order, each port once.
    let mut groups: Vec<(Protocol, Vec<u16>)> = Vec::new();
    for rule in &online.ports {
        let at = match groups.iter().position(|(p, _)| *p == rule.protocol) {
            Some(at) => at,
            None => {
                groups.push((rule.protocol, Vec::new()));
                groups.len() - 1
            }
        };
        for port in &rule.ports {
            if !groups[at].1.contains(port) {
                groups[at].1.push(*port);
            }
        }
    }
    let lists: Vec<String> = groups
        .iter()
        .filter(|(_, ports)| !ports.is_empty())
        .map(|(protocol, ports)| {
            let name = match protocol {
                Protocol::Udp => "UDP",
                Protocol::Tcp => "TCP",
            };
            let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
            format!("{name} {}", ports.join(", "))
        })
        .collect();
    let program = if program_name.is_empty() { "the game" } else { program_name };
    let allow = if lists.is_empty() {
        format!("Allow {program} through your firewall on your private (trusted) network.")
    } else {
        format!("Allow {program} through your firewall on your private (trusted) network for {}.", lists.join(" and "))
    };
    format!(
        "{allow} Do not turn your firewall off, and do not forward these ports to the internet. \
         Recomp Hub does not read or change firewall rules: make this setting yourself."
    )
}

/// Every text the game may use as the player's online name, for hiding it in diagnostics
/// (never shown or sent anywhere): from the settings file, each value of a `key = value` line
/// whose key equals the online name key's own key ignoring ASCII case, in any section (what any
/// reader could take), also cut at an inline `;` or `#`; the player's own value a pending Safe
/// Mode restore in `hub_game_dir` puts back; each of `also` (such as the computer's user name,
/// which a game may fall back to). Each also cleaned by the name rule (the form the game shows
/// and logs). Empty ones dropped, each once. Empty when the game has no `[online.name]`. Reads
/// only the settings file and the restore file.
pub fn names_to_hide(ctx: &GameContext, hub_game_dir: &std::path::Path, also: &[String]) -> Vec<String> {
    let Some(n) = ctx.manifest.online.as_ref().and_then(|o| o.name.as_ref()) else { return Vec::new() };
    let own_key = n.key.rsplit('/').next().unwrap_or(&n.key);
    let trim = |s: &str| s.trim_matches([' ', '\t', '\r']).to_string();
    let mut raw: Vec<String> = Vec::new();
    if let Ok(Some(path)) = ctx.config_path()
        && let Ok(bytes) = std::fs::read(&path)
    {
        for line in String::from_utf8_lossy(&bytes).lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let key = trim(key.trim_start_matches('\u{feff}'));
            if !key.eq_ignore_ascii_case(own_key) {
                continue;
            }
            let value = trim(value);
            if let Some(cut) = value.find([';', '#']) {
                raw.push(trim(&value[..cut]));
            }
            raw.push(value);
        }
    }
    if let Ok(held) = crate::safe_mode::held_keys(hub_game_dir)
        && let Some(Some(value)) = held.get(&n.key)
    {
        raw.push(trim(value));
    }
    raw.extend(also.iter().map(|a| trim(a)));
    let rule = TextRule::parse(&n.allowed, n.max_length);
    let mut out: Vec<String> = Vec::new();
    for value in raw {
        let cleaned = rule.as_ref().map(|r| crate::options::clean_text(r, &value));
        for v in std::iter::once(value).chain(cleaned) {
            if !v.is_empty() && !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Reading

/// Where the adapters and the Steam check come from when the state is re-read.
enum Env {
    /// This PC, now.
    Live,
    /// Given (tests).
    #[cfg_attr(not(test), allow(dead_code))]
    Fixed { adapters: Vec<Adapter>, steam: bool },
}

fn reread(ctx: &GameContext, held: &SafeModeHold, env: &Env) -> Result<OnlineState, OnlineError> {
    match env {
        Env::Live => {
            let online = online_of(ctx)?;
            let adapters = online
                .address
                .as_ref()
                .map(|a| crate::net::game_list(&a.vpn_names, &a.vpn_ranges))
                .unwrap_or_default();
            build(ctx, held, adapters, &steam_running)
        }
        Env::Fixed { adapters, steam } => build(ctx, held, adapters.clone(), &|| *steam),
    }
}

fn online_of(ctx: &GameContext) -> Result<&Online, OnlineError> {
    ctx.manifest.online.as_ref().ok_or(OnlineError::NoOnline)
}

/// The settings file's text as read now.
enum Source {
    Text(String),
    /// The file does not exist (every key is missing).
    Missing,
    /// Why nothing can be read safely.
    Problem(String),
}

fn config_file(ctx: &GameContext) -> Result<PathBuf, String> {
    match ctx.config_path() {
        Ok(Some(path)) => Ok(path),
        Ok(None) => Err("this game's manifest names no settings file".to_string()),
        Err(e) => Err(format!("the settings file's location is unknown ({e})")),
    }
}

fn read_source(ctx: &GameContext) -> Source {
    let path = match config_file(ctx) {
        Ok(path) => path,
        Err(reason) => return Source::Problem(reason),
    };
    match std::fs::read(&path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => Source::Text(text),
            Err(_) => Source::Problem(format!("{} is not a text settings file", path.display())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Source::Missing,
        Err(e) => Source::Problem(format!("{} cannot be read ({e})", path.display())),
    }
}

/// The value Safe Mode will put back for `key`, when its record names the key (exact match).
/// None also when the restore file cannot be read: then the file's current value is shown.
fn held_value(held: &SafeModeHold, key: &str) -> Option<Option<String>> {
    held.keys.get(key).cloned()
}

/// A key's raw value (strict reader), or why it cannot be read safely; plus whether Safe Mode
/// holds it (then the value is the player's own one that the restore puts back).
fn raw(source: &Source, held: &SafeModeHold, key: &str) -> (Result<Option<String>, String>, bool) {
    let holds = held.holds(key);
    if let Some(value) = held_value(held, key) {
        return (Ok(value), true);
    }
    let value = match source {
        Source::Text(text) => ini::read(text, key).map_err(|e| match e {
            IniError::Refused { reason, .. } => reason,
            other => other.to_string(),
        }),
        Source::Missing => Ok(None),
        Source::Problem(reason) => Err(reason.clone()),
    };
    (value, holds)
}

/// Control characters removed, for showing a raw value.
fn shown(value: &str) -> String {
    value.chars().filter(|c| !c.is_control()).collect()
}

/// Whether `value` is the declared word `want`, or (when every declared word of the key is a
/// classic boolean word) an equal classic boolean word.
fn same_word(value: &str, want: &str, words: &[&str]) -> bool {
    if value == want {
        return true;
    }
    let all_bool = words.iter().all(|w| ini::classic_bool(w).is_some());
    all_bool && ini::classic_bool(value).is_some() && ini::classic_bool(value) == ini::classic_bool(want)
}

fn switch_state(value: Result<Option<String>, String>, on: &str, off: &str) -> SwitchState {
    match value {
        Err(reason) => SwitchState::Unreadable { reason },
        Ok(None) => SwitchState::NotSet,
        Ok(Some(v)) if same_word(&v, on, &[on, off]) => SwitchState::On,
        Ok(Some(v)) if same_word(&v, off, &[on, off]) => SwitchState::Off,
        Ok(Some(v)) => SwitchState::Custom { value: shown(&v) },
    }
}

fn switch_row(source: &Source, held: &SafeModeHold, key: &str, label: &str, on: &str, off: &str) -> SwitchRow {
    let (value, held_by_safe_mode) = raw(source, held, key);
    SwitchRow { key: key.to_string(), label: label.to_string(), state: switch_state(value, on, off), held_by_safe_mode }
}

fn build(ctx: &GameContext, held: &SafeModeHold, adapters: Vec<Adapter>, steam: &dyn Fn() -> bool) -> Result<OnlineState, OnlineError> {
    let online = online_of(ctx)?;
    let source = read_source(ctx);

    let enabled = switch_row(&source, held, &online.enabled_key, &online.label, &online.on, &online.off);

    let network = online.network.as_ref().map(|net| {
        let (value, held_by_safe_mode) = raw(&source, held, &net.key);
        let values: Vec<&str> = net.choices.iter().map(|c| c.value.as_str()).collect();
        let state = match value {
            Err(reason) => RowState::Unreadable { reason },
            Ok(None) => RowState::NotSet,
            Ok(Some(v)) => match net.choices.iter().find(|c| same_word(&v, &c.value, &values)) {
                Some(choice) => RowState::Choice { id: choice.id.clone() },
                None => RowState::Custom { values: BTreeMap::from([(net.key.clone(), Some(shown(&v)))]) },
            },
        };
        let current = match &state {
            RowState::Choice { id } => net.choices.iter().find(|c| &c.id == id),
            _ => None,
        };
        let notes = current.map(|c| c.needs.iter().map(|need| note(*need, online, ctx, steam)).collect()).unwrap_or_default();
        NetworkRow {
            key: net.key.clone(),
            choices: net
                .choices
                .iter()
                .map(|c| NetworkChoiceView { id: c.id.clone(), label: c.label.clone(), help: c.help.clone() })
                .collect(),
            state,
            held_by_safe_mode,
            notes,
        }
    });

    let address = online.address.as_ref().map(|addr| {
        let (value, held_by_safe_mode) = raw(&source, held, &addr.key);
        let state = match value {
            Err(reason) => AddressState::Unreadable { reason },
            Ok(None) => AddressState::NotSet,
            Ok(Some(v)) if v == addr.automatic => AddressState::Automatic,
            Ok(Some(v)) => match v.parse::<Ipv4Addr>() {
                Ok(address) => AddressState::Address { address, on_this_pc: adapters.iter().any(|a| a.address == address) },
                Err(_) => AddressState::Custom { value: shown(&v) },
            },
        };
        AddressRow {
            key: addr.key.clone(),
            automatic_value: addr.automatic.clone(),
            automatic: crate::net::automatic(&adapters).cloned(),
            adapters: crate::net::usable(adapters.clone()),
            state,
            held_by_safe_mode,
        }
    });

    // A rule the vocabulary does not know cannot pass the manifest validation; such a row is
    // not offered rather than guessed.
    let name = online.name.as_ref().and_then(|n| {
        let rule = TextRule::parse(&n.allowed, n.max_length)?;
        let (value, held_by_safe_mode) = raw(&source, held, &n.key);
        let state = match value {
            Err(reason) => RowState::Unreadable { reason },
            Ok(None) => RowState::NotSet,
            Ok(Some(v)) => RowState::Text { value: shown(&v) },
        };
        Some(NameRow { key: n.key.clone(), rule, state, held_by_safe_mode })
    });

    let current_network = match network.as_ref().map(|n| &n.state) {
        Some(RowState::Choice { id }) => Some(id.as_str()),
        _ => None,
    };
    let extras = online
        .extra
        .iter()
        .enumerate()
        .map(|(index, extra)| ExtraRow {
            index,
            switch: switch_row(&source, held, &extra.key, &extra.label, &extra.on, &extra.off),
            visible: extra.only_for.as_deref().is_none_or(|only| current_network == Some(only)),
        })
        .collect();

    Ok(OnlineState {
        label: online.label.clone(),
        description: online.description.clone(),
        enabled,
        network,
        address,
        name,
        extras,
        firewall: (!online.ports.is_empty()).then(|| firewall_text(online, &program_name(ctx))),
        restart: online.restart,
        note: online.note.clone(),
        guide_url: online.guide_url.clone(),
        report_url: online.report_url.clone(),
    })
}

fn note(need: Need, online: &Online, ctx: &GameContext, steam: &dyn Fn() -> bool) -> CheckNote {
    match need {
        Need::Steam => {
            let running = steam();
            let text = if running {
                "Steam is running. Recomp Hub cannot tell whether you are signed in: sign in to Steam before you start the game."
            } else {
                "Steam is not running. Start Steam and sign in before you start the game."
            };
            CheckNote { need, ok: Some(running), text: text.to_string() }
        }
        Need::Firewall => CheckNote { need, ok: None, text: firewall_text(online, &program_name(ctx)) },
    }
}

/// The file name of the program the firewall must allow: the one that would be launched on this
/// system, else the first candidate's name, else the game's name.
fn program_name(ctx: &GameContext) -> String {
    let file_name = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
    let Some(program) = ctx.manifest.launch_program() else { return ctx.manifest.game.name.clone() };
    crate::launch::find_program(ctx, program)
        .ok()
        .and_then(|path| file_name(&path))
        .or_else(|| program.program.first().and_then(|first| file_name(std::path::Path::new(first))))
        .unwrap_or_else(|| ctx.manifest.game.name.clone())
}

// ---------------------------------------------------------------------------------------------
// Writing

/// Writes one value with the strict INI writer (one-time backup, atomic, read back), then reads
/// the key back from disk once more: Ok only when it holds exactly `value`. Refused while the
/// game runs and while Safe Mode holds the key; a file that is ambiguous for the key is left
/// unchanged ([`IniError::Refused`]).
fn write_value(ctx: &GameContext, held: &SafeModeHold, key: &str, value: &str, game_running: bool) -> Result<(), OptionsError> {
    if game_running {
        return Err(OptionsError::GameRunning);
    }
    if held.holds(key) {
        return Err(OptionsError::HeldBySafeMode { key: key.to_string() });
    }
    let path = config_file(ctx).map_err(OptionsError::NoConfig)?;
    let values: Values = BTreeMap::from([(key.to_string(), value.to_string())]);
    ini::apply_file(&path, &values, "; Settings file created by Recomp Hub.").map_err(|e| {
        match e.get_ref().and_then(|inner| inner.downcast_ref::<IniError>()) {
            Some(inner) => OptionsError::Ini(inner.clone()),
            None => OptionsError::Io(e),
        }
    })?;
    // Never show success that was not checked on disk.
    let text = String::from_utf8(std::fs::read(&path)?).map_err(|_| OptionsError::Unreadable {
        reason: format!("{} is not a text settings file", path.display()),
    })?;
    let found = ini::read(&text, key)?;
    if found.as_deref() != Some(value) {
        return Err(IniError::NotVerified { key: key.to_string(), wanted: value.to_string(), found }.into());
    }
    Ok(())
}

fn not_verified(key: &str, wanted: &str, found: String) -> OnlineError {
    OptionsError::Ini(IniError::NotVerified { key: key.to_string(), wanted: wanted.to_string(), found: Some(found) }).into()
}

fn set_enabled_in(ctx: &GameContext, held: &SafeModeHold, on: bool, game_running: bool, env: &Env) -> Result<OnlineState, OnlineError> {
    let online = online_of(ctx)?;
    let word = if on { &online.on } else { &online.off };
    write_value(ctx, held, &online.enabled_key, word, game_running)?;
    let state = reread(ctx, held, env)?;
    let want = if on { SwitchState::On } else { SwitchState::Off };
    if state.enabled.state != want {
        return Err(not_verified(&online.enabled_key, word, format!("{:?}", state.enabled.state)));
    }
    Ok(state)
}

fn set_network_in(ctx: &GameContext, held: &SafeModeHold, choice_id: &str, game_running: bool, env: &Env) -> Result<OnlineState, OnlineError> {
    let online = online_of(ctx)?;
    let net = online.network.as_ref().ok_or(OnlineError::NotOffered("network"))?;
    let choice = net
        .choices
        .iter()
        .find(|c| c.id == choice_id)
        .ok_or_else(|| OnlineError::UnknownNetwork(choice_id.to_string()))?;
    write_value(ctx, held, &net.key, &choice.value, game_running)?;
    let state = reread(ctx, held, env)?;
    match state.network.as_ref().map(|n| &n.state) {
        // The choice found first for the written value (two choices never share a value in a
        // valid manifest, but the value is what the game reads).
        Some(RowState::Choice { id }) if net.choices.iter().any(|c| &c.id == id && c.value == choice.value) => Ok(state),
        other => Err(not_verified(&net.key, &choice.value, format!("{other:?}"))),
    }
}

fn set_address_in(ctx: &GameContext, held: &SafeModeHold, choice: AddressChoice, game_running: bool, env: &Env) -> Result<OnlineState, OnlineError> {
    let online = online_of(ctx)?;
    let addr = online.address.as_ref().ok_or(OnlineError::NotOffered("address"))?;
    let value = match choice {
        AddressChoice::Automatic => addr.automatic.clone(),
        AddressChoice::Address(ip) => ip.to_string(),
    };
    write_value(ctx, held, &addr.key, &value, game_running)?;
    let state = reread(ctx, held, env)?;
    let ok = match (choice, state.address.as_ref().map(|a| &a.state)) {
        (AddressChoice::Automatic, Some(AddressState::Automatic)) => true,
        (AddressChoice::Address(ip), Some(AddressState::Address { address, .. })) => *address == ip,
        _ => false,
    };
    if !ok {
        let found = state.address.as_ref().map(|a| format!("{:?}", a.state)).unwrap_or_default();
        return Err(not_verified(&addr.key, &value, found));
    }
    Ok(state)
}

fn set_name_in(ctx: &GameContext, held: &SafeModeHold, text: &str, game_running: bool, env: &Env) -> Result<OnlineState, OnlineError> {
    let online = online_of(ctx)?;
    let name = online.name.as_ref().ok_or(OnlineError::NotOffered("online name"))?;
    let rule = TextRule::parse(&name.allowed, name.max_length).ok_or(OnlineError::NotOffered("online name"))?;
    let cleaned = crate::options::clean_text(&rule, text);
    if cleaned.is_empty() {
        return Err(OptionsError::EmptyText.into());
    }
    write_value(ctx, held, &name.key, &cleaned, game_running)?;
    let state = reread(ctx, held, env)?;
    match state.name.as_ref().map(|n| &n.state) {
        Some(RowState::Text { value }) if *value == cleaned => Ok(state),
        other => Err(not_verified(&name.key, &cleaned, format!("{other:?}"))),
    }
}

fn set_extra_in(ctx: &GameContext, held: &SafeModeHold, index: usize, on: bool, game_running: bool, env: &Env) -> Result<OnlineState, OnlineError> {
    let online = online_of(ctx)?;
    let extra = online.extra.get(index).ok_or(OnlineError::UnknownExtra(index))?;
    let word = if on { &extra.on } else { &extra.off };
    write_value(ctx, held, &extra.key, word, game_running)?;
    let state = reread(ctx, held, env)?;
    let want = if on { SwitchState::On } else { SwitchState::Off };
    match state.extras.iter().find(|e| e.index == index) {
        Some(row) if row.switch.state == want => Ok(state),
        other => Err(not_verified(&extra.key, word, format!("{:?}", other.map(|r| &r.switch.state)))),
    }
}

// ---------------------------------------------------------------------------------------------
// Steam check (read-only: lists processes, sends nothing)

#[cfg(windows)]
mod steam {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };

    pub(super) fn running() -> bool {
        // SAFETY: a process snapshot read with a correctly sized entry, closed afterwards.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
                return false;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut found = false;
            let mut more = Process32FirstW(snapshot, &mut entry) != 0;
            while more {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if super::is_steam_name(&name) {
                    found = true;
                    break;
                }
                more = Process32NextW(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
            found
        }
    }
}

#[cfg(unix)]
mod steam {
    use std::path::Path;

    use std::io::Read;
    use std::path::PathBuf;

    /// Most bytes a pid file may have (a pid and a line ending).
    const PID_FILE_MAX: u64 = 32;

    pub(super) fn running() -> bool {
        let pid_file = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(|home| PathBuf::from(home).join(".steam").join("steam.pid"));
        check(Path::new("/proc"), pid_file.as_deref())
    }

    /// Where `proc_dir` can be listed (Linux), only a process named `steam` counts: a pid file
    /// can be stale and its pid reused by another program. Elsewhere `pid_file` naming a live
    /// process of this user counts. Reads nothing but `<proc_dir>/<pid>/comm` and `pid_file`.
    pub(super) fn check(proc_dir: &Path, pid_file: Option<&Path>) -> bool {
        if std::fs::read_dir(proc_dir).is_ok() {
            return by_process_name(proc_dir);
        }
        pid_file.is_some_and(by_pid_file)
    }

    /// A process whose `/proc/<pid>/comm` is `steam`. Entries that cannot be read are skipped.
    pub(super) fn by_process_name(proc_dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(proc_dir) else { return false };
        entries.flatten().any(|e| {
            e.file_name().to_str().is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                && small_text(&e.path().join("comm"), 64).is_some_and(|comm| comm.trim_end_matches('\n') == "steam")
        })
    }

    /// A regular file's text when it has at most `max` bytes (a device, a folder or a larger
    /// file is not read).
    fn small_text(path: &Path, max: u64) -> Option<String> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > max {
            return None;
        }
        let mut text = String::new();
        std::fs::File::open(path).ok()?.take(max).read_to_string(&mut text).ok()?;
        Some(text)
    }

    /// `pid_file` naming a live process this user owns.
    fn by_pid_file(pid_file: &Path) -> bool {
        let Some(text) = small_text(pid_file, PID_FILE_MAX) else { return false };
        let Some(pid) = super::parse_pid(&text) else { return false };
        // Signal 0 checks that the process exists and may be signalled by this user; nothing is
        // sent to it. A process of another user (EPERM) is not this player's Steam.
        // SAFETY: kill with signal 0 has no effect on the process.
        unsafe { libc::kill(pid, 0) == 0 }
    }
}

#[cfg(not(any(windows, unix)))]
mod steam {
    pub(super) fn running() -> bool {
        false
    }
}

/// `steam.exe`, ignoring case (Windows process names).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn is_steam_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("steam.exe")
}

/// A positive process id from a pid file's text (surrounding whitespace allowed).
#[cfg_attr(not(any(unix, test)), allow(dead_code))]
fn parse_pid(text: &str) -> Option<i32> {
    let t = text.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse::<i32>().ok().filter(|p| *p > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::SystemDirs;
    use std::path::Path;

    const MANIFEST: &str = r#"
schema = 1
[game]
id = "t"
name = "T"
[launch.windows]
program = ["T.exe"]
[launch.linux]
program = ["t"]
[paths]
config = "{game_dir}/Game.ini"
[features]
multiplayer = true

[online]
label = "Multiplayer"
description = "Play with other PCs."
enabled_key = "multiplayer/enabled"
note = "While multiplayer is on, the game runs at 30 FPS."
guide_url = "https://example.org/guide"
report_url = "https://example.org/report"

[online.network]
key = "multiplayer/network"
[[online.network.choices]]
id = "lan"
value = "lan"
label = "LAN or VPN"
help = "Same house or a private VPN."
needs = ["firewall"]
[[online.network.choices]]
id = "steam"
value = "steam"
label = "Steam"
help = "Steam must be running."
needs = ["steam"]

[online.address]
key = "multiplayer/address"
automatic = "auto"
vpn_names = ["tailscale", "zt"]
vpn_ranges = ["100.64.0.0/10"]

[online.name]
key = "multiplayer/name"
max_length = 15
allowed = "letters digits space _ - ."

[[online.ports]]
protocol = "udp"
ports = [11000, 11001, 11004, 11010]
[[online.ports]]
protocol = "tcp"
ports = [11003]

[[online.extra]]
key = "multiplayer/steam_findable"
label = "Players who know my friend code can find me"
only_for = "steam"
"#;

    fn context(dir: &Path, manifest: &str) -> GameContext {
        std::fs::write(dir.join("recomp-hub.toml"), manifest).unwrap();
        let mut c = GameContext::load(dir).unwrap();
        c.system = SystemDirs::default();
        c
    }

    fn ip(text: &str) -> Ipv4Addr {
        text.parse().unwrap()
    }

    fn adapters() -> Vec<Adapter> {
        vec![
            Adapter { name: "Ethernet".into(), address: ip("192.168.1.20"), vpn: false },
            Adapter { name: "Tailscale".into(), address: ip("100.70.1.2"), vpn: true },
        ]
    }

    fn env() -> Env {
        Env::Fixed { adapters: adapters(), steam: true }
    }

    fn none() -> SafeModeHold {
        SafeModeHold::default()
    }

    struct Game {
        _dir: tempfile::TempDir,
        ctx: GameContext,
        ini: PathBuf,
    }

    fn game(ini: Option<&str>) -> Game {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path(), MANIFEST);
        let path = dir.path().join("Game.ini");
        if let Some(text) = ini {
            std::fs::write(&path, text).unwrap();
        }
        Game { _dir: dir, ctx, ini: path }
    }

    fn read(g: &Game) -> String {
        std::fs::read_to_string(&g.ini).unwrap()
    }

    const FILE: &str = "; game settings\r\n[display]\r\nwidth = 1280\r\n\r\n[multiplayer]\r\n; on/off\r\nenabled = false\r\nnetwork = lan\r\naddress = auto\r\nname = Ninja\r\nsteam_findable = true\r\n";

    #[test]
    fn reads_the_page_state() {
        let g = game(Some(FILE));
        let s = state_with(&g.ctx, &none(), adapters(), true).unwrap();
        assert_eq!(s.label, "Multiplayer");
        assert_eq!(s.enabled.state, SwitchState::Off);
        assert!(!s.enabled.held_by_safe_mode);
        let net = s.network.as_ref().unwrap();
        assert_eq!(net.state, RowState::Choice { id: "lan".into() });
        assert_eq!(net.choices.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["lan", "steam"]);
        // LAN needs the firewall: guidance only, Recomp Hub cannot know.
        assert_eq!(net.notes.len(), 1);
        assert_eq!(net.notes[0].need, Need::Firewall);
        assert_eq!(net.notes[0].ok, None);
        let addr = s.address.as_ref().unwrap();
        assert_eq!(addr.state, AddressState::Automatic);
        assert_eq!(addr.automatic.as_ref().unwrap().name, "Tailscale");
        assert_eq!(addr.adapters.len(), 2);
        assert_eq!(s.name.as_ref().unwrap().state, RowState::Text { value: "Ninja".into() });
        assert_eq!(s.name.as_ref().unwrap().rule.max_length, 15);
        // The Steam-only switch is hidden on LAN.
        assert_eq!(s.extras.len(), 1);
        assert_eq!(s.extras[0].switch.state, SwitchState::On);
        assert!(!s.extras[0].visible);
        assert!(s.restart);
        assert_eq!(s.guide_url.as_deref(), Some("https://example.org/guide"));
        let firewall = s.firewall.as_ref().unwrap();
        assert!(firewall.contains("UDP 11000, 11001, 11004, 11010 and TCP 11003"), "{firewall}");
    }

    #[test]
    fn steam_choice_shows_the_steam_note_and_its_switch() {
        let g = game(Some("[multiplayer]\nnetwork = steam\nsteam_findable = false\n"));
        let s = state_with(&g.ctx, &none(), adapters(), false).unwrap();
        let net = s.network.unwrap();
        assert_eq!(net.state, RowState::Choice { id: "steam".into() });
        assert_eq!(net.notes.len(), 1);
        assert_eq!(net.notes[0].need, Need::Steam);
        assert_eq!(net.notes[0].ok, Some(false));
        assert!(net.notes[0].text.contains("not running"), "{}", net.notes[0].text);
        let running = state_with(&g.ctx, &none(), adapters(), true).unwrap().network.unwrap();
        assert_eq!(running.notes[0].ok, Some(true));
        assert!(running.notes[0].text.contains("cannot tell whether you are signed in"), "{}", running.notes[0].text);
        assert!(s.extras[0].visible);
        assert_eq!(s.extras[0].switch.state, SwitchState::Off);
    }

    #[test]
    fn values_compare_exactly_except_classic_booleans() {
        let g = game(Some("[multiplayer]\nenabled = 1\nnetwork = Steam\naddress = 10.0.0.9\nsteam_findable = TRUE\n"));
        let s = state_with(&g.ctx, &none(), adapters(), true).unwrap();
        // "1" equals "true" (the declared words are classic booleans).
        assert_eq!(s.enabled.state, SwitchState::On);
        // "Steam" is not "steam": the game compares exactly.
        assert_eq!(
            s.network.unwrap().state,
            RowState::Custom { values: BTreeMap::from([("multiplayer/network".to_string(), Some("Steam".to_string()))]) }
        );
        // An address this PC does not have now is shown and kept.
        assert_eq!(s.address.unwrap().state, AddressState::Address { address: ip("10.0.0.9"), on_this_pc: false });
        assert_eq!(s.extras[0].switch.state, SwitchState::Custom { value: "TRUE".into() });

        let g = game(Some("[multiplayer]\naddress = 192.168.1.20\nname = A\u{7}B\naddress2 = x\n"));
        let s = state_with(&g.ctx, &none(), adapters(), true).unwrap();
        assert_eq!(s.address.unwrap().state, AddressState::Address { address: ip("192.168.1.20"), on_this_pc: true });
        // Control characters are not shown.
        assert_eq!(s.name.unwrap().state, RowState::Text { value: "AB".into() });

        let g = game(Some("[multiplayer]\naddress = AUTO\n"));
        let s = state_with(&g.ctx, &none(), adapters(), true).unwrap();
        assert_eq!(s.address.unwrap().state, AddressState::Custom { value: "AUTO".into() });
    }

    /// The adapters are given as the game lists them (`net::game_list`): "Automatic" names what
    /// the game would pick from that list, the choices are only the usable addresses.
    #[test]
    fn automatic_follows_the_games_list_and_choices_are_usable() {
        let g = game(Some("[multiplayer]\naddress = 127.0.0.5\n"));
        let list = vec![
            Adapter { name: "Ethernet".into(), address: ip("192.168.1.20"), vpn: false },
            Adapter { name: "zt-dummy".into(), address: ip("127.0.0.5"), vpn: true },
            Adapter { name: "Tailscale".into(), address: ip("100.70.1.2"), vpn: true },
        ];
        let s = state_with(&g.ctx, &none(), list, true).unwrap();
        let addr = s.address.unwrap();
        assert_eq!(addr.automatic.as_ref().unwrap().name, "zt-dummy");
        assert_eq!(addr.adapters.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Ethernet", "Tailscale"]);
        // The game finds that address on this PC.
        assert_eq!(addr.state, AddressState::Address { address: ip("127.0.0.5"), on_this_pc: true });
    }

    /// The game's `cleanName` (runtime/net/config.cpp), byte for byte: keep bytes that are
    /// `isalnum` in the "C" locale (ASCII only) or ' ', '_', '-', '.', stop after 15 kept bytes,
    /// then drop trailing and leading spaces.
    fn game_clean_name(text: &str) -> String {
        let mut name: Vec<u8> = Vec::new();
        for b in text.bytes() {
            if b.is_ascii_alphanumeric() || b == b' ' || b == b'_' || b == b'-' || b == b'.' {
                name.push(b);
            }
            if name.len() == 15 {
                break;
            }
        }
        while name.last() == Some(&b' ') {
            name.pop();
        }
        while name.first() == Some(&b' ') {
            name.remove(0);
        }
        String::from_utf8(name).unwrap()
    }

    #[test]
    fn name_cleaning_equals_the_games_clean_name_for_every_input_class() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path(), MANIFEST);
        let n = ctx.manifest.online.as_ref().unwrap().name.as_ref().unwrap();
        let rule = TextRule::parse(&n.allowed, n.max_length).unwrap();
        let corpus = [
            "",
            "Ninja",
            "  Ninja  ",
            "               X",
            "              XY",
            "   Kage Ninja The Great",
            "Kage Ninja The Great",
            "123456789012345678",
            "Ninja\tKage",
            "Ninja\r\nKage",
            "Grüße Müller",
            "Ünïcödé Ñame_",
            "日本語の名前",
            "名前Name名前Name名前Name名前",
            "Zoë.-_ x",
            "a;b#c[d]e=f\"g\\h",
            "a\u{0}b",
            "\u{a0}Nbsp\u{a0}",
            "\u{2003}Em space",
            "Ｆｕｌｌｗｉｄｔｈ",
            "               ",
            "              ü X",
            "emoji 🥷 ninja",
            "a              b c",
            "trailing at 15  x",
        ];
        for text in corpus {
            assert_eq!(crate::options::clean_text(&rule, text), game_clean_name(text), "{text:?}");
        }
    }

    /// For the diagnostics redactor: every value a reader could take as the online name.
    #[test]
    fn names_to_hide_cover_every_spelling_the_game_could_read() {
        let g = game(Some(
            "[multiplayer]\nname = Kage Ninja ; me\nNAME=Shadow\n[other]\n name =  Second Self \n[display]\nnamed = NotAName\n",
        ));
        let hub = tempfile::tempdir().unwrap();
        let restore = r#"{"config":"x","keys":{"multiplayer/name":["Old Self","Ninja"]},"created":false}"#;
        std::fs::write(hub.path().join(crate::safe_mode::RESTORE_FILE), restore).unwrap();
        let names = names_to_hide(&g.ctx, hub.path(), &["Ann-Marie O'Neil-Smithers".to_string()]);
        for want in ["Kage Ninja ; me", "Kage Ninja", "Shadow", "Second Self", "Old Self", "Ann-Marie ONeil", "Ann-Marie O'Neil-Smithers"] {
            assert!(names.iter().any(|n| n == want), "{want:?} missing from {names:?}");
        }
        assert!(!names.iter().any(|n| n == "NotAName"), "{names:?}");
        assert_eq!(names.len(), names.iter().collect::<std::collections::BTreeSet<_>>().len(), "each once: {names:?}");

        // A file that is not UTF-8 is still searched; a missing one gives only the extras.
        std::fs::write(&g.ini, b"[multiplayer]\nname = Kag\xffe\n").unwrap();
        let names = names_to_hide(&g.ctx, Path::new("/no/such/hub"), &[]);
        assert!(names.iter().any(|n| n == "Kag\u{fffd}e") && names.iter().any(|n| n == "Kage"), "{names:?}");
        std::fs::remove_file(&g.ini).unwrap();
        assert!(names_to_hide(&g.ctx, Path::new("/no/such/hub"), &[]).is_empty());

        // A game without an online name: nothing.
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path(), &MANIFEST.replace("[online.name]\nkey = \"multiplayer/name\"\nmax_length = 15\nallowed = \"letters digits space _ - .\"\n", ""));
        assert!(ctx.manifest.online.as_ref().unwrap().name.is_none());
        assert!(names_to_hide(&ctx, hub.path(), &["Robin".into()]).is_empty());
    }

    #[test]
    fn missing_file_and_keys_are_not_set() {
        let g = game(None);
        let s = state_with(&g.ctx, &none(), Vec::new(), true).unwrap();
        assert_eq!(s.enabled.state, SwitchState::NotSet);
        assert_eq!(s.network.as_ref().unwrap().state, RowState::NotSet);
        assert!(s.network.as_ref().unwrap().notes.is_empty());
        assert_eq!(s.address.as_ref().unwrap().state, AddressState::NotSet);
        assert_eq!(s.address.as_ref().unwrap().automatic, None);
        assert_eq!(s.name.as_ref().unwrap().state, RowState::NotSet);
        assert!(!s.extras[0].visible);
    }

    #[test]
    fn ambiguous_keys_cannot_be_read_or_written() {
        // A reader that lower-cases keys reads `Enabled`; the strict reader refuses to guess.
        let text = "[multiplayer]\nenabled = false\nEnabled = true\nnetwork = lan ; comment\n";
        let g = game(Some(text));
        let s = state_with(&g.ctx, &none(), adapters(), true).unwrap();
        assert!(matches!(s.enabled.state, SwitchState::Unreadable { .. }), "{:?}", s.enabled.state);
        assert!(matches!(s.network.unwrap().state, RowState::Unreadable { .. }));
        let e = set_enabled_in(&g.ctx, &none(), true, false, &env()).unwrap_err();
        assert!(matches!(e, OnlineError::Options(OptionsError::Ini(IniError::Refused { .. }))), "{e}");
        let e = set_network_in(&g.ctx, &none(), "steam", false, &env()).unwrap_err();
        assert!(matches!(e, OnlineError::Options(OptionsError::Ini(IniError::Refused { .. }))), "{e}");
        assert_eq!(read(&g), text);

        // A file that is not text.
        let g = game(None);
        std::fs::write(&g.ini, b"[multiplayer]\nenabled = \xff\n").unwrap();
        let s = state_with(&g.ctx, &none(), adapters(), true).unwrap();
        assert!(matches!(s.enabled.state, SwitchState::Unreadable { .. }));
        assert!(set_enabled_in(&g.ctx, &none(), true, false, &env()).is_err());
        assert_eq!(std::fs::read(&g.ini).unwrap(), b"[multiplayer]\nenabled = \xff\n");
    }

    #[test]
    fn writes_change_only_the_value_and_read_back() {
        let g = game(Some(FILE));
        let s = set_enabled_in(&g.ctx, &none(), true, false, &env()).unwrap();
        assert_eq!(s.enabled.state, SwitchState::On);
        assert_eq!(read(&g), FILE.replace("enabled = false", "enabled = true"));

        let s = set_network_in(&g.ctx, &none(), "steam", false, &env()).unwrap();
        assert_eq!(s.network.as_ref().unwrap().state, RowState::Choice { id: "steam".into() });
        assert!(s.extras[0].visible);

        let s = set_extra_in(&g.ctx, &none(), 0, false, false, &env()).unwrap();
        assert_eq!(s.extras[0].switch.state, SwitchState::Off);

        let s = set_address_in(&g.ctx, &none(), AddressChoice::Address(ip("100.70.1.2")), false, &env()).unwrap();
        assert_eq!(s.address.as_ref().unwrap().state, AddressState::Address { address: ip("100.70.1.2"), on_this_pc: true });
        let s = set_address_in(&g.ctx, &none(), AddressChoice::Address(ip("10.9.8.7")), false, &env()).unwrap();
        assert_eq!(s.address.as_ref().unwrap().state, AddressState::Address { address: ip("10.9.8.7"), on_this_pc: false });
        let s = set_address_in(&g.ctx, &none(), AddressChoice::Automatic, false, &env()).unwrap();
        assert_eq!(s.address.as_ref().unwrap().state, AddressState::Automatic);

        let s = set_name_in(&g.ctx, &none(), "Shadow", false, &env()).unwrap();
        assert_eq!(s.name.as_ref().unwrap().state, RowState::Text { value: "Shadow".into() });

        let expected = FILE
            .replace("enabled = false", "enabled = true")
            .replace("network = lan", "network = steam")
            .replace("steam_findable = true", "steam_findable = false")
            .replace("name = Ninja", "name = Shadow");
        assert_eq!(read(&g), expected);
        // The player's original file was backed up once, before the first change.
        assert_eq!(std::fs::read_to_string(g.ini.with_file_name("Game.ini.recomp-hub-backup")).unwrap(), FILE);
    }

    #[test]
    fn a_missing_file_is_created() {
        let g = game(None);
        let s = set_enabled_in(&g.ctx, &none(), true, false, &env()).unwrap();
        assert_eq!(s.enabled.state, SwitchState::On);
        assert_eq!(read(&g), "; Settings file created by Recomp Hub.\n[multiplayer]\nenabled = true\n");
    }

    #[test]
    fn names_are_cleaned_like_the_game() {
        let g = game(Some(FILE));
        // Only letters, digits, space, _ - . are kept, at most 15 (leading spaces count, as in
        // the game's cleanName), then trimmed.
        let s = set_name_in(&g.ctx, &none(), "  Ni;nja#[X] = 2000 and more", false, &env()).unwrap();
        assert_eq!(s.name.as_ref().unwrap().state, RowState::Text { value: "NinjaX  2000".into() });
        assert!(read(&g).contains("\r\nname = NinjaX  2000\r\n"), "{}", read(&g));
        let s = set_name_in(&g.ctx, &none(), "Kage_2.0-x", false, &env()).unwrap();
        assert_eq!(s.name.as_ref().unwrap().state, RowState::Text { value: "Kage_2.0-x".into() });
        let before = read(&g);
        let e = set_name_in(&g.ctx, &none(), " ;#[]=\u{e9}", false, &env()).unwrap_err();
        assert!(matches!(e, OnlineError::Options(OptionsError::EmptyText)), "{e}");
        assert_eq!(read(&g), before);
    }

    #[test]
    fn refused_while_the_game_runs() {
        let g = game(Some(FILE));
        let e = set_enabled_in(&g.ctx, &none(), true, true, &env()).unwrap_err();
        assert!(matches!(e, OnlineError::Options(OptionsError::GameRunning)), "{e}");
        assert!(set_network_in(&g.ctx, &none(), "steam", true, &env()).is_err());
        assert!(set_address_in(&g.ctx, &none(), AddressChoice::Automatic, true, &env()).is_err());
        assert!(set_name_in(&g.ctx, &none(), "X", true, &env()).is_err());
        assert!(set_extra_in(&g.ctx, &none(), 0, false, true, &env()).is_err());
        assert_eq!(read(&g), FILE);
        assert!(!g.ini.with_file_name("Game.ini.recomp-hub-backup").exists());
    }

    #[test]
    fn safe_mode_holds_are_shown_and_refuse_writes() {
        // Safe Mode wrote `enabled = false`; the player's own value `true` comes back later.
        let g = game(Some(FILE));
        let held = SafeModeHold { keys: BTreeMap::from([("multiplayer/enabled".to_string(), Some("true".to_string()))]), ..Default::default() };
        let s = state_with(&g.ctx, &held, adapters(), true).unwrap();
        assert!(s.enabled.held_by_safe_mode);
        assert_eq!(s.enabled.state, SwitchState::On);
        assert!(!s.network.as_ref().unwrap().held_by_safe_mode);
        let e = set_enabled_in(&g.ctx, &held, false, false, &env()).unwrap_err();
        assert!(matches!(e, OnlineError::Options(OptionsError::HeldBySafeMode { .. })), "{e}");
        assert_eq!(read(&g), FILE);
        // Other keys stay writable.
        set_network_in(&g.ctx, &held, "steam", false, &env()).unwrap();

        // A held key that was absent before Safe Mode shows as not set.
        let held = SafeModeHold { keys: BTreeMap::from([("multiplayer/name".to_string(), None)]), ..Default::default() };
        let s = state_with(&g.ctx, &held, adapters(), true).unwrap();
        assert_eq!(s.name.as_ref().unwrap().state, RowState::NotSet);
        assert!(s.name.as_ref().unwrap().held_by_safe_mode);
    }

    #[test]
    fn unknown_choices_and_missing_sections() {
        let g = game(Some(FILE));
        assert!(matches!(set_network_in(&g.ctx, &none(), "internet", false, &env()), Err(OnlineError::UnknownNetwork(_))));
        assert!(matches!(set_extra_in(&g.ctx, &none(), 3, true, false, &env()), Err(OnlineError::UnknownExtra(3))));
        assert_eq!(read(&g), FILE);

        let dir = tempfile::tempdir().unwrap();
        let bare = MANIFEST.split("[online.network]").next().unwrap().replace("multiplayer = true", "multiplayer = false");
        let ctx = context(dir.path(), &bare);
        let s = state_with(&ctx, &none(), adapters(), true).unwrap();
        assert!(s.network.is_none() && s.address.is_none() && s.name.is_none() && s.extras.is_empty() && s.firewall.is_none());
        assert!(matches!(set_network_in(&ctx, &none(), "lan", false, &env()), Err(OnlineError::NotOffered(_))));
        assert!(matches!(set_address_in(&ctx, &none(), AddressChoice::Automatic, false, &env()), Err(OnlineError::NotOffered(_))));
        assert!(matches!(set_name_in(&ctx, &none(), "X", false, &env()), Err(OnlineError::NotOffered(_))));

        let dir = tempfile::tempdir().unwrap();
        let none_at_all = MANIFEST.split("[features]").next().unwrap();
        let ctx = context(dir.path(), none_at_all);
        assert!(matches!(state_with(&ctx, &none(), Vec::new(), false), Err(OnlineError::NoOnline)));
        assert!(matches!(set_enabled_in(&ctx, &none(), true, false, &env()), Err(OnlineError::NoOnline)));
    }

    #[test]
    fn no_settings_file_path() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context(dir.path(), MANIFEST);
        ctx.manifest.paths.config = None;
        let s = state_with(&ctx, &none(), adapters(), true).unwrap();
        assert!(matches!(s.enabled.state, SwitchState::Unreadable { .. }));
        assert!(matches!(set_enabled_in(&ctx, &none(), true, false, &env()), Err(OnlineError::Options(OptionsError::NoConfig(_)))));
    }

    #[test]
    fn firewall_guidance() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path(), MANIFEST);
        let online = ctx.manifest.online.as_ref().unwrap();
        let text = firewall_text(online, "Game.exe");
        assert!(text.starts_with("Allow Game.exe through your firewall on your private (trusted) network for UDP 11000, 11001, 11004, 11010 and TCP 11003."), "{text}");
        assert!(text.contains("Do not turn your firewall off"), "{text}");
        assert!(text.contains("do not forward these ports to the internet"), "{text}");
        // The program that would be launched (its first candidate when none exists yet).
        let expected = if cfg!(windows) { "T.exe" } else { "t" };
        assert_eq!(program_name(&ctx), expected);
        // Repeated ports and rules of one protocol are merged.
        let mut more = online.clone();
        more.ports.push(hub_manifest::PortRule { protocol: Protocol::Udp, ports: vec![11000, 12000] });
        assert!(firewall_text(&more, "x").contains("UDP 11000, 11001, 11004, 11010, 12000 and TCP 11003"));
    }

    #[test]
    fn steam_process_rules() {
        assert!(is_steam_name("steam.exe"));
        assert!(is_steam_name("Steam.EXE"));
        assert!(!is_steam_name("steamwebhelper.exe"));
        assert!(!is_steam_name("steam"));
        assert_eq!(parse_pid("1234\n"), Some(1234));
        assert_eq!(parse_pid(" 77 "), Some(77));
        for bad in ["", "0", "-5", "+5", "12a", "99999999999"] {
            assert_eq!(parse_pid(bad), None, "{bad:?}");
        }
        // Smoke test: the check runs on this machine without error (either answer is fine).
        let _ = steam_running();
    }

    #[cfg(unix)]
    #[test]
    fn steam_by_proc_comm() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir_all(p.join("12")).unwrap();
        std::fs::write(p.join("12").join("comm"), "bash\n").unwrap();
        std::fs::create_dir_all(p.join("self")).unwrap();
        std::fs::write(p.join("self").join("comm"), "steam\n").unwrap();
        assert!(!steam::by_process_name(p));
        std::fs::create_dir_all(p.join("345")).unwrap();
        std::fs::write(p.join("345").join("comm"), "steamwebhelper\n").unwrap();
        assert!(!steam::by_process_name(p));
        std::fs::create_dir_all(p.join("678")).unwrap();
        std::fs::write(p.join("678").join("comm"), "steam\n").unwrap();
        assert!(steam::by_process_name(p));
    }

    /// Odd /proc entries (gone, unreadable, not text, a folder) are skipped without error.
    #[cfg(unix)]
    #[test]
    fn steam_by_proc_comm_skips_unreadable_entries() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir_all(p.join("10")).unwrap(); // no comm (the process ended)
        std::fs::create_dir_all(p.join("11").join("comm")).unwrap(); // comm is a folder
        std::fs::create_dir_all(p.join("12")).unwrap();
        std::fs::write(p.join("12").join("comm"), b"st\xffeam\n").unwrap(); // not UTF-8
        std::fs::write(p.join("13"), "a file, not a process folder").unwrap();
        std::fs::create_dir_all(p.join("14")).unwrap();
        std::fs::write(p.join("14").join("comm"), "Steam\n").unwrap(); // case matters
        assert!(!steam::check(p, None));
        std::fs::create_dir_all(p.join("15")).unwrap();
        std::fs::write(p.join("15").join("comm"), "steam").unwrap(); // no final newline
        assert!(steam::check(p, None));
    }

    /// The pid file is used only where there is no /proc to list, and only for a live process
    /// of this user; a stale or odd pid file never makes "Steam is running" up, nor hangs.
    #[cfg(unix)]
    #[test]
    fn steam_pid_file_cannot_fool_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let proc_dir = dir.path().join("proc");
        std::fs::create_dir_all(proc_dir.join("1")).unwrap();
        std::fs::write(proc_dir.join("1").join("comm"), "init\n").unwrap();
        let pid_file = dir.path().join("steam.pid");
        let own = std::process::id().to_string();

        // /proc lists no Steam: a pid file naming a live process (this test) does not count.
        std::fs::write(&pid_file, &own).unwrap();
        assert!(!steam::check(&proc_dir, Some(&pid_file)));

        // Without /proc, a pid file naming a live process of this user counts.
        let no_proc = dir.path().join("no-proc");
        assert!(steam::check(&no_proc, Some(&pid_file)));
        // A process this user may not signal is not this player's Steam (init, pid 1).
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            std::fs::write(&pid_file, "1\n").unwrap();
            assert!(!steam::check(&no_proc, Some(&pid_file)));
        }
        // A stale pid (a process that has ended).
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        std::fs::write(&pid_file, dead.to_string()).unwrap();
        assert!(!steam::check(&no_proc, Some(&pid_file)));
        // Not a pid, a folder, an endless device: no answer, no hang, no crash.
        std::fs::write(&pid_file, "steam").unwrap();
        assert!(!steam::check(&no_proc, Some(&pid_file)));
        std::fs::remove_file(&pid_file).unwrap();
        std::fs::create_dir_all(&pid_file).unwrap();
        assert!(!steam::check(&no_proc, Some(&pid_file)));
        let endless = dir.path().join("zero.pid");
        std::os::unix::fs::symlink("/dev/zero", &endless).unwrap();
        assert!(!steam::check(&no_proc, Some(&endless)));
        let huge = dir.path().join("huge.pid");
        std::fs::write(&huge, format!("{own}{}", " ".repeat(1 << 20))).unwrap();
        assert!(!steam::check(&no_proc, Some(&huge)), "only the first bytes are read");
        assert!(!steam::check(&no_proc, Some(&dir.path().join("missing.pid"))));
        assert!(!steam::check(&no_proc, None));
    }
}
