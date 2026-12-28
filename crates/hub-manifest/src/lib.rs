//! `recomp-hub.toml`, the game manifest of Recomp Hub (schema 1).
//!
//! A manifest is data from the game's release folder, possibly from an untrusted download.
//! It describes files and capabilities; it never contains commands. [`Manifest::load`] parses
//! it with unknown keys rejected and then [`Manifest::validate`]s every field, so the rest of
//! the launcher only ever sees a manifest that passed these rules:
//!
//! * program names are plain relative file names inside the game folder, never scripts;
//! * paths are templates that start from a known folder and cannot leave it (`..`);
//! * placeholders are from a fixed list, inputs referenced by arguments exist;
//! * links are `https://` only; colors are `#RRGGBB`; ids are short lower-case identifiers;
//! * environment variables that change how programs are found or loaded are refused.
//!
//! The full specification is `docs/MANIFEST.md`.

pub mod compat;
pub mod template;

use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use template::{Piece, Var};

/// The schema version this build understands.
pub const SCHEMA_VERSION: u32 = 1;
/// The manifest's file name in a game folder.
pub const FILE_NAME: &str = "recomp-hub.toml";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read {path}: {source}")]
    Read { path: String, source: std::io::Error },
    #[error("{0}")]
    Syntax(String),
    #[error("this game needs a newer Recomp Hub (manifest schema {found}; this version reads schema {SCHEMA_VERSION})")]
    NewerSchema { found: u32 },
    #[error("the game's manifest has {} problem(s):\n- {}", .0.len(), .0.join("\n- "))]
    Invalid(Vec<String>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub game: Game,
    pub launch: Launch,
    #[serde(default)]
    pub paths: Paths,
    #[serde(default)]
    pub inputs: Vec<Input>,
    pub prepare: Option<Prepare>,
    /// Offer to copy the game into a folder the player chooses (`docs/MANIFEST.md` "Install").
    pub install: Option<Install>,
    #[serde(default)]
    pub artwork: Artwork,
    #[serde(default)]
    pub theme: Theme,
    /// Interface sounds (`docs/MANIFEST.md` "Sounds").
    #[serde(default)]
    pub sounds: Sounds,
    #[serde(default)]
    pub features: Features,
    pub updates: Option<Updates>,
    pub graphics: Option<Graphics>,
    #[serde(default)]
    pub links: Vec<Link>,
    pub support: Option<Support>,
    pub safe_mode: Option<SafeMode>,
    pub shaders: Option<Shaders>,
    pub diagnostics: Option<Diagnostics>,
    /// The game's own mod system, described as data (`docs/PHASE3_DESIGN.md`).
    pub mods: Option<Mods>,
    /// Recomp Options: the game's own settings as rows of choices (`docs/PHASE4_DESIGN.md`).
    pub options: Option<Options>,
    /// Online setup page (`docs/PHASE4_DESIGN.md`).
    pub online: Option<Online>,
    /// Optional downloads the game can use (`docs/MANIFEST.md` "Components").
    #[serde(default)]
    pub components: Vec<Component>,
}

/// `[install]`: first-time setup offers to copy the release folder to a place the player chooses.
/// Recomp Hub copies files only; nothing of the game runs for it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Install {
    /// The name of the folder made for the game inside the place the player chooses.
    pub folder: String,
}

/// `[[components]]`: one optional download, pinned by address, size and SHA-256, placed in a
/// folder of its own. Recomp Hub downloads, checks, places and removes it; it never runs it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    /// `[a-z0-9_]`, unique among the components.
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    /// `https://github.com/<owner>/<repository>/releases/download/<tag>/<file>`. A `.zip`,
    /// `.tar.gz`/`.tgz` or `.tar.xz`/`.txz` file is unpacked into `folder`; anything else is
    /// placed there under its own name.
    pub url: String,
    /// The download's size in bytes.
    pub size: u64,
    /// The download's SHA-256 (hex).
    pub sha256: String,
    /// A sub-folder of `{game_dir}` or `{data}` that holds only this component.
    pub folder: String,
    /// The licence file, relative to `folder`, that the download must contain.
    pub license: String,
    /// Graphics vendors the component is made for (`nvidia`, `amd`, `intel`); empty for any.
    /// Only shown as a note when this PC has none of them.
    #[serde(default)]
    pub gpu: Vec<String>,
}

/// The most components a manifest may list.
pub const MAX_COMPONENTS: usize = 16;
/// The largest component download (16 GiB).
pub const MAX_COMPONENT_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// The graphics vendors `gpu` may name.
pub const GPU_VENDORS: &[&str] = &["nvidia", "amd", "intel"];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Game {
    /// Lower-case identifier, unique per game: `my-game`.
    pub id: String,
    pub name: String,
    /// Original platform, free text for display (`xbox360`, `n64`, ...).
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub developer: String,
    #[serde(default)]
    pub description: String,
    /// The launcher's name in its window, header, footer and texts (`My Game Launcher`), so it
    /// reads as the game's own launcher. Empty: "<name> Launcher". About still credits Recomp Hub.
    #[serde(default)]
    pub launcher_name: String,
}

/// Which file of the game folder starts the game, per operating system.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    pub windows: Option<Program>,
    pub linux: Option<Program>,
    /// Argument templates (`{input:game}`, `--fullscreen`). No shell is involved.
    #[serde(default)]
    pub args: Vec<String>,
    /// Working directory: a path template, `{game_dir}` when absent.
    pub working_directory: Option<String>,
    /// Extra environment variables for the game (values are templates).
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The game can be started without Recomp Hub (players may skip the launcher).
    #[serde(default = "yes")]
    pub supports_direct_launch: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    /// Candidates relative to the game folder; the first that exists is used
    /// (`["MyGame-linux-x64.AppImage", "MyGame"]`).
    pub program: Vec<String>,
    /// Arguments for this system only, used instead of `launch.args` when present.
    pub args: Option<Vec<String>>,
}

/// Where the game keeps its files. All are path templates (see [`template::parse_path`]).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paths {
    /// The game's data folder ({data}) per system; `{game_dir}/user` when absent.
    #[serde(default)]
    pub data: PerSystem,
    /// A file in the game folder that switches the game to portable mode...
    pub portable_marker: Option<String>,
    /// ...where its data folder is this one instead.
    pub portable_data: Option<String>,
    /// The game's settings file shared with its in-game menu.
    pub config: Option<String>,
    /// `config` when the program launched on this system is a `.AppImage` file (Linux).
    pub config_appimage: Option<String>,
    pub saves: Option<String>,
    pub mods: Option<String>,
    /// `mods` when the program launched on this system is a `.AppImage` file (Linux).
    pub mods_appimage: Option<String>,
    pub logs: Option<String>,
    pub cache: Option<String>,
    /// How the settings file (`config`, `config_appimage`) is laid out, which decides the key
    /// form every `[graphics]`, `[safe_mode]`, `[mods]`, `[options]` and `[online]` key uses.
    #[serde(default)]
    pub config_style: ConfigStyle,
}

/// The layout of the game's INI settings file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigStyle {
    /// `[section]` blocks; keys are written `section/key`.
    #[default]
    Sections,
    /// `key=value` lines without sections; keys are written `key` (`video.fullscreen`).
    Flat,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerSystem {
    pub windows: Option<String>,
    pub linux: Option<String>,
}

/// Something the player supplies during setup: their own copy of the game.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub help: String,
    /// `file`, `folder`, or both.
    pub kinds: Vec<InputKind>,
    /// Accepted file extensions, lower case without dot (`iso`, `xex`, `z64`).
    #[serde(default)]
    pub extensions: Vec<String>,
    /// For a folder: files that must exist in it (`default.xex`).
    #[serde(default)]
    pub folder_requires: Vec<String>,
    /// Known good copies. With `require_known`, anything else is refused.
    #[serde(default)]
    pub known: Vec<KnownDump>,
    #[serde(default)]
    pub require_known: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputKind {
    File,
    Folder,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownDump {
    pub name: String,
    pub size: Option<u64>,
    pub crc32: Option<String>,
    pub sha256: Option<String>,
}

/// The game's own preparation step (for example compiling game code from the player's disc).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prepare {
    /// Programs per system; the launch program when absent.
    pub windows: Option<Program>,
    pub linux: Option<Program>,
    /// The single step's arguments (not used with `steps`).
    #[serde(default)]
    pub args: Vec<String>,
    pub label: String,
    /// Files (path templates) that exist once preparation has completed (not used with `steps`,
    /// which list their own).
    #[serde(default)]
    pub done: Vec<String>,
    /// How the step reports progress on its standard output.
    #[serde(default)]
    pub progress: ProgressProtocol,
    /// Several steps run in order by the same program, each with its own arguments and results.
    #[serde(default)]
    pub steps: Vec<PrepareStep>,
    /// Free space (MB) the preparation needs on the drive of `{data}`; checked before it runs.
    pub space_mb: Option<u64>,
}

/// The largest `prepare.space_mb` (10 TB).
pub const MAX_PREPARE_SPACE_MB: u64 = 10_000_000;

/// The most steps `[prepare]` may have.
pub const MAX_PREPARE_STEPS: usize = 16;
/// The most stamp files a step may list.
pub const MAX_STAMP_FILES: usize = 16;

/// `[[prepare.steps]]`: one run of the preparation program.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepareStep {
    /// `[a-z0-9_]`, unique among the steps; the key of the step's stamp.
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Files (path templates) that exist once the step succeeded.
    pub done: Vec<String>,
    /// Files whose content decides whether the step runs again: `{input:<id>}` of a file input,
    /// or a path under `{game_dir}` or `{data}`. With a stamp, the program file counts too, and
    /// the step is done only while its stamp (kept by Recomp Hub) matches.
    #[serde(default)]
    pub stamp: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProgressProtocol {
    /// Lines `progress <0..1> <text>` and `wrong-input <input id> <message>`.
    #[default]
    Lines,
    /// No progress lines: an indeterminate bar.
    None,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artwork {
    pub background: Option<String>,
    pub cover: Option<String>,
    pub logo: Option<String>,
    pub icon: Option<String>,
    /// A font (`.ttf` or `.otf`) the release may ship, for the launcher's text.
    pub font: Option<String>,
    /// Pictures the game's own program makes from the player's game files (for example during
    /// `[prepare]`). They never ship with a release; Recomp Hub only reads them when they exist.
    #[serde(default)]
    pub prepared: PreparedArtwork,
}

/// `[artwork.prepared]`: path templates under `{data}` or `{game_dir}`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedArtwork {
    pub background: Option<String>,
    pub cover: Option<String>,
    pub logo: Option<String>,
    pub icon: Option<String>,
    /// A font (`.ttf` or `.otf`) made from the player's game files.
    pub font: Option<String>,
    /// A folder of `.png`/`.jpg` frames, shown in name order as a moving background
    /// (docs/THEME_SYSTEM.md "Moving backgrounds").
    pub background_frames: Option<String>,
    /// Frames per second of `background_frames`, 1 to `MAX_BACKGROUND_FPS` (default 8).
    pub background_fps: Option<u32>,
}

pub const MAX_BACKGROUND_FPS: u32 = 30;
pub const DEFAULT_BACKGROUND_FPS: u32 = 8;

/// `[sounds]`: interface sounds. Only sounds the game's own program makes from the player's game
/// files (`[sounds.prepared]`); none ship with a release.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sounds {
    #[serde(default)]
    pub prepared: PreparedSounds,
}

/// `[sounds.prepared]`: WAV files (path templates under `{data}` or `{game_dir}`), read only when
/// they exist.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedSounds {
    /// The focus moves to another button.
    pub navigate: Option<String>,
    /// A button is pressed.
    pub confirm: Option<String>,
    /// Back to the previous screen.
    pub back: Option<String>,
    /// The game starts.
    pub start: Option<String>,
}

impl PreparedSounds {
    /// Each sound's name and path template, in the order navigate, confirm, back, start.
    pub fn all(&self) -> [(&'static str, Option<&str>); 4] {
        [
            ("navigate", self.navigate.as_deref()),
            ("confirm", self.confirm.as_deref()),
            ("back", self.back.as_deref()),
            ("start", self.start.as_deref()),
        ]
    }

    pub fn any(&self) -> bool {
        self.all().iter().any(|(_, v)| v.is_some())
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    pub primary: Option<String>,
    pub accent: Option<String>,
    pub background: Option<String>,
    /// Accepted, not used: the launcher's shapes are always rounded.
    #[serde(default)]
    pub corners: Corners,
    /// Accepted, not used: the launcher's menu entry in focus is outlined.
    #[serde(default)]
    pub selection: Selection,
    /// Show the launcher's menu entries in capitals.
    #[serde(default)]
    pub capitals: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Corners {
    #[default]
    Round,
    Square,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Selection {
    /// A filled plate behind the entry.
    #[default]
    Plate,
    /// A bar beside the entry that fades out behind it.
    Bar,
    /// A line under the entry.
    Underline,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Features {
    #[serde(default)]
    pub first_time_setup: bool,
    #[serde(default)]
    pub updates: bool,
    #[serde(default)]
    pub shader_preparation: bool,
    #[serde(default)]
    pub mods: bool,
    #[serde(default)]
    pub multiplayer: bool,
    #[serde(default)]
    pub graphics_presets: bool,
    #[serde(default)]
    pub diagnostics: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Updates {
    pub provider: UpdateProvider,
    /// `owner/name` for GitHub.
    pub repository: String,
    /// Release asset names per system (exact names), in order of preference. An archive
    /// (.zip, .tar.xz, .tar.gz, .tgz) holds the game folder; any other asset is a single program
    /// file and is used only when the game's program in use has exactly that name (an AppImage).
    #[serde(default)]
    pub assets: PerSystemList,
    /// `stable` (releases) and/or `experimental` (pre-releases too). Default: stable only.
    #[serde(default)]
    pub channels: Vec<Channel>,
    /// Paths relative to the game folder that an update never replaces (settings, mods, the
    /// portable data folder). Recomp Hub adds its own files and the manifest's own paths.
    #[serde(default)]
    pub preserve: Vec<String>,
    /// Arguments that make the game's program print its version on the first line and exit
    /// (`["--version"]`). Used to know the installed version and to confirm an update.
    pub version_args: Option<Vec<String>>,
    /// A minisign public key (base64, "RW..."). When given, every downloaded asset must come
    /// with a valid signature asset `<asset name><signature_suffix>`; GitHub's checksum alone
    /// only proves the file was not damaged, a signature proves who made it.
    pub signing_key: Option<String>,
    #[serde(default = "minisig")]
    pub signature_suffix: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerSystemList {
    #[serde(default)]
    pub windows: Vec<String>,
    #[serde(default)]
    pub linux: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Stable,
    Experimental,
}

/// Starting the game with mods (or other extras) switched off, for troubleshooting.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafeMode {
    #[serde(default = "safe_mode_label")]
    pub label: String,
    #[serde(default)]
    pub description: String,
    /// Extra arguments for this run (templates).
    #[serde(default)]
    pub args: Vec<String>,
    /// Extra environment for this run (same rules as launch.env).
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// `section/key` values set in paths.config for this run only and restored afterwards.
    #[serde(default)]
    pub config: BTreeMap<String, String>,
}

/// The game's shader / pipeline cache.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shaders {
    /// The cache folder (path template). Must be a sub-folder: clearing it deletes its contents.
    pub cache: String,
    /// Clear the cache when the graphics driver changed since it was built (default true).
    #[serde(default = "yes")]
    pub driver_sensitive: bool,
    /// The game's own step that builds known shaders ahead of play, if it has one. Without it,
    /// Recomp Hub only reports and clears the cache: it never claims to prepare shaders.
    pub prepare: Option<ShaderPrepare>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShaderPrepare {
    pub args: Vec<String>,
    pub label: String,
    #[serde(default)]
    pub progress: ProgressProtocol,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostics {
    /// Where players report problems (https).
    pub issues_url: Option<String>,
    /// Folder with crash reports (path template).
    pub crash_reports: Option<String>,
    /// More log files or folders to offer in diagnostics (path templates), at most
    /// [`MAX_DIAGNOSTIC_LOGS`].
    #[serde(default)]
    pub logs: Vec<String>,
    /// Game-specific secrets the game writes into its logs (friend codes): regular expressions
    /// whose matches are replaced with `[redacted]` in the report and the diagnostic ZIP. At most
    /// [`MAX_REDACT_PATTERNS`], each at most [`MAX_REDACT_PATTERN_CHARS`] characters, compiled by
    /// [`compile_redact_pattern`] (linear time, size-limited); an invalid one rejects the manifest.
    #[serde(default)]
    pub redact: Vec<String>,
}

impl Diagnostics {
    /// The compiled `redact` patterns (a validated manifest has only valid ones; any other is
    /// left out). Never more than [`MAX_REDACT_PATTERNS`], even for a manifest that was not
    /// validated.
    pub fn redact_patterns(&self) -> Vec<regex::Regex> {
        self.redact.iter().take(MAX_REDACT_PATTERNS).filter_map(|p| compile_redact_pattern(p).ok()).collect()
    }
}

/// Most `[diagnostics] logs` entries (each can bring up to 20 files into the diagnostic ZIP).
pub const MAX_DIAGNOSTIC_LOGS: usize = 16;
/// Most `[diagnostics] redact` patterns.
pub const MAX_REDACT_PATTERNS: usize = 16;
/// Longest `[diagnostics] redact` pattern, in characters.
pub const MAX_REDACT_PATTERN_CHARS: usize = 200;
/// Compiled size limits of one redact pattern (program and lazy DFA cache), in bytes.
const REDACT_SIZE_LIMIT: usize = 1 << 20;
const REDACT_DFA_SIZE_LIMIT: usize = 1 << 20;

/// Compiles one `[diagnostics] redact` pattern with the `regex` crate (no backtracking, linear
/// time in the text) under size limits. Refused: syntax errors, patterns over the limits, empty
/// patterns, and patterns that match the empty text (they would mark every gap).
pub fn compile_redact_pattern(pattern: &str) -> Result<regex::Regex, String> {
    if pattern.is_empty() {
        return Err("is empty".into());
    }
    let chars = pattern.chars().count();
    if chars > MAX_REDACT_PATTERN_CHARS {
        return Err(format!("is {chars} characters long (at most {MAX_REDACT_PATTERN_CHARS})"));
    }
    let regex = regex::RegexBuilder::new(pattern)
        .size_limit(REDACT_SIZE_LIMIT)
        .dfa_size_limit(REDACT_DFA_SIZE_LIMIT)
        .build()
        .map_err(|e| match e {
            regex::Error::CompiledTooBig(_) => "is too complex (over the size limit)".to_string(),
            // The syntax error text spans lines (it points at the position); keep one line.
            other => format!("is not a valid regular expression: {}", other.to_string().lines().last().unwrap_or("").trim()),
        })?;
    if regex.is_match("") {
        return Err("matches the empty text".into());
    }
    Ok(regex)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateProvider {
    Github,
}

/// Graphics presets written into the game's own settings file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graphics {
    pub format: ConfigFormat,
    pub presets: Vec<Preset>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigFormat {
    Ini,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    /// `section/key` -> value.
    pub set: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub label: String,
    pub url: String,
}

/// An optional, voluntary donation link.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Support {
    pub url: String,
    #[serde(default = "support_label")]
    pub label: String,
    #[serde(default)]
    pub message: String,
}

/// The game's own mod system (`[mods]`). Recomp Hub offers the operations the game already
/// supports; it never invents a mod format.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mods {
    /// Lines of the game's log that report on mods start with this text.
    pub log_prefix: Option<String>,
    #[serde(default)]
    pub kinds: Vec<ModKind>,
}

/// One kind of mod: a folder below `paths.mods` and how its entries are switched.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModKind {
    /// `[a-z0-9_-]`, unique among kinds.
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    /// Below `paths.mods`: plain relative path, no templates, no `..`, not empty.
    pub folder: String,
    /// What one mod is.
    pub entries: Vec<EntryKind>,
    /// For `entries` containing `"file"`: accepted extensions (`.dds`).
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub order: ModOrder,
    /// Report files that several enabled folder mods both contain.
    #[serde(default)]
    pub conflicts: bool,
    /// Optional config key (`section/key` in `paths.config`) that turns the whole kind off.
    pub switch: Option<String>,
    #[serde(default)]
    pub toggle: Toggle,
    /// For `toggle = "ini"` only.
    pub ini: Option<IniToggle>,
    /// Entry names in `folder` that are not mods (compared ignoring case).
    #[serde(default)]
    pub skip: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Folder,
    Zip,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModOrder {
    /// Applied in alphabetical order of the names' UTF-8 bytes (case-sensitive: `Zeta` sorts
    /// before `alpha`); the later name wins.
    #[default]
    Alphabetical,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Toggle {
    /// A key in a section `[<mod name>]` of an ini file below `paths.mods`.
    Ini,
    /// Off means moved to Recomp Hub's disabled store.
    Move,
    /// Always on (the kind's `switch` is the only control).
    #[default]
    None,
}

/// `toggle = "ini"`: where the game keeps each mod's on/off state.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IniToggle {
    /// Plain relative path below `paths.mods`, ending in `.ini`.
    pub file: String,
    pub key: String,
    pub on: String,
    pub off: String,
}

/// `[options]`: Recomp Options, rows of choices (or validated text) written into
/// `paths.config` with the same INI writer as graphics presets.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    /// Only `ini`; requires `paths.config`.
    pub format: ConfigFormat,
    /// Offer "Reset to defaults" per category (uses each row's `default`).
    #[serde(default)]
    pub reset: bool,
    /// Button rows: controller button ([`PAD_BUTTONS`]) -> the word the game's settings file has
    /// for it. Empty: every button, under its own name.
    #[serde(default)]
    pub buttons: BTreeMap<String, String>,
    #[serde(default)]
    pub categories: Vec<OptionCategory>,
}

/// The controller buttons a button row can be on, named by position on an Xbox controller, in
/// the order the launcher lists them.
pub const PAD_BUTTONS: [&str; 16] = [
    "a", "b", "x", "y", "lb", "rb", "lt", "rt", "back", "start", "ls", "rs", "dpad_up", "dpad_down", "dpad_left", "dpad_right",
];

impl Options {
    /// The buttons the game knows, as (button, the game's word), in [`PAD_BUTTONS`] order.
    pub fn pad_buttons(&self) -> Vec<(&'static str, String)> {
        PAD_BUTTONS
            .into_iter()
            .filter_map(|b| if self.buttons.is_empty() { Some((b, b.to_string())) } else { self.buttons.get(b).map(|word| (b, word.clone())) })
            .collect()
    }
}

/// One page of Recomp Options.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptionCategory {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub help: String,
    #[serde(default)]
    pub rows: Vec<OptionRow>,
}

/// One setting: a list of choices, or (kind = "text") a validated text value.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptionRow {
    /// `[a-z0-9_]`, unique across all categories.
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub help: String,
    /// The change applies at the game's next start.
    #[serde(default)]
    pub restart: bool,
    /// The choice id used by "Reset to defaults" (slider rows: the default number).
    pub default: Option<String>,
    #[serde(default)]
    pub kind: RowKind,
    /// Choice rows only.
    #[serde(default)]
    pub choices: Vec<OptionChoice>,
    /// Text and slider rows: the key holding the value.
    pub key: Option<String>,
    /// Text rows only: at most this many characters.
    pub max_length: Option<u32>,
    /// Text rows only: allowed characters, classes from a fixed vocabulary
    /// (`letters digits space _ - .`).
    pub allowed: Option<String>,
    /// Slider rows only: whole numbers from `min` to `max` in steps of `step`.
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub step: Option<i64>,
    /// Shown greyed out, and not changed, unless another row is on one of these choices.
    pub when: Option<RowCondition>,
}

/// `when = { row = "widescreen", choices = ["on"] }`: the row applies only while choice or
/// slider row `row` (read from the settings file, or its default when its keys are missing) is
/// on one of `choices` (slider rows: positions as plain digits). The other row has no `when`
/// of its own.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowCondition {
    pub row: String,
    pub choices: Vec<String>,
}

impl OptionRow {
    /// A slider row's positions (`min`, `min + step`, ... `max`); empty for other rows and for
    /// ranges the validation refuses.
    pub fn slider_values(&self) -> Vec<i64> {
        match (self.kind, self.min, self.max, self.step) {
            (RowKind::Slider, Some(min), Some(max), Some(step))
                if step > 0 && min < max && (max - min) % step == 0 && (max - min) / step < MAX_SLIDER_POSITIONS as i64 =>
            {
                (0..=(max - min) / step).map(|i| min + i * step).collect()
            }
            _ => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RowKind {
    #[default]
    Choice,
    Text,
    /// A whole number in a range, written as plain decimal digits (`100`, `-5`).
    Slider,
    /// A game control and the controller button that drives it. The category's button rows are
    /// shown together, on a page with a picture of the controller.
    Button,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptionChoice {
    pub id: String,
    pub label: String,
    /// `section/key` -> value; every choice of a row sets the same keys.
    pub set: BTreeMap<String, String>,
}

/// `[online]`: the online setup page. Data only: it never names a server, a program or a
/// command, and Recomp Hub never opens ports or changes the firewall.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Online {
    #[serde(default = "online_label")]
    pub label: String,
    #[serde(default)]
    pub description: String,
    /// Boolean `section/key` that switches online play on.
    pub enabled_key: String,
    #[serde(default = "true_word")]
    pub on: String,
    #[serde(default = "false_word")]
    pub off: String,
    /// Changes apply at the game's next start.
    #[serde(default = "yes")]
    pub restart: bool,
    #[serde(default)]
    pub note: String,
    /// https only.
    pub guide_url: Option<String>,
    /// https only.
    pub report_url: Option<String>,
    pub network: Option<OnlineNetwork>,
    pub address: Option<OnlineAddress>,
    pub name: Option<OnlineName>,
    /// Shown as firewall guidance; never opened by Recomp Hub.
    #[serde(default)]
    pub ports: Vec<PortRule>,
    #[serde(default)]
    pub extra: Vec<OnlineSwitch>,
}

/// How players find each other.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnlineNetwork {
    pub key: String,
    pub choices: Vec<NetworkChoice>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkChoice {
    pub id: String,
    /// The value written to `network.key`.
    pub value: String,
    pub label: String,
    #[serde(default)]
    pub help: String,
    /// Read-only checks shown as notes.
    #[serde(default)]
    pub needs: Vec<Need>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Need {
    Firewall,
    Steam,
}

/// Which of this PC's addresses the game uses.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnlineAddress {
    pub key: String,
    /// The value meaning "let the game choose".
    pub automatic: String,
    /// Lower-case adapter name prefixes (or substrings, when longer than 3) of VPN adapters.
    #[serde(default)]
    pub vpn_names: Vec<String>,
    /// IPv4 CIDR ranges of VPN addresses (`100.64.0.0/10`).
    #[serde(default)]
    pub vpn_ranges: Vec<String>,
}

/// The player's online name.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnlineName {
    pub key: String,
    pub max_length: u32,
    /// Same vocabulary as `OptionRow::allowed`.
    pub allowed: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortRule {
    pub protocol: Protocol,
    pub ports: Vec<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Udp,
    Tcp,
}

/// An extra boolean switch of the online page.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnlineSwitch {
    pub key: String,
    pub label: String,
    #[serde(default = "true_word")]
    pub on: String,
    #[serde(default = "false_word")]
    pub off: String,
    /// Shown only when this network choice id is selected.
    pub only_for: Option<String>,
}

fn yes() -> bool {
    true
}
/// Labels used when a manifest does not set its own. The app shows its translation for them.
pub const DEFAULT_ONLINE_LABEL: &str = "Multiplayer";
pub const DEFAULT_SUPPORT_LABEL: &str = "Support the developer";
pub const DEFAULT_SAFE_MODE_LABEL: &str = "Play in Safe Mode";

fn online_label() -> String {
    DEFAULT_ONLINE_LABEL.into()
}
fn true_word() -> String {
    "true".into()
}
fn false_word() -> String {
    "false".into()
}
fn support_label() -> String {
    DEFAULT_SUPPORT_LABEL.into()
}
fn safe_mode_label() -> String {
    DEFAULT_SAFE_MODE_LABEL.into()
}
fn minisig() -> String {
    ".minisig".into()
}

/// The largest manifest Recomp Hub reads (the shipped ones are a few KiB).
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;

fn too_large() -> Error {
    Error::Invalid(vec![format!("the manifest is too large (at most {} KiB)", MAX_MANIFEST_BYTES / 1024)])
}

/// Archive asset types the updater can install as a game folder.
pub const ARCHIVE_SUFFIXES: &[&str] = &[".zip", ".tar.xz", ".tar.gz", ".tgz"];

pub fn is_archive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ARCHIVE_SUFFIXES.iter().any(|s| lower.ends_with(s))
}

/// Environment variables a manifest may not set: they change which code a program loads.
const FORBIDDEN_ENV: &[&str] = &[
    "PATH", "PATHEXT", "COMSPEC", "SYSTEMROOT", "WINDIR", "LD_PRELOAD", "LD_LIBRARY_PATH", "LD_AUDIT",
    "PYTHONPATH", "PYTHONHOME", "NODE_OPTIONS", "PERL5LIB", "RUBYOPT", "BASH_ENV", "ENV", "IFS", "HOME",
    "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "XDG_DATA_HOME", "XDG_CONFIG_HOME",
];
/// Extensions a program may never have: scripts and shortcuts run through an interpreter.
const SCRIPT_EXTENSIONS: &[&str] = &[
    "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi", "lnk", "url", "scr", "com",
    "pif", "sh", "bash", "py", "pl", "rb", "desktop", "jar", "reg", "hta", "cpl",
];
const FONT_EXTENSIONS: &[&str] = &["ttf", "otf"];
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "svg"];

pub(crate) fn is_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && s.as_bytes()[0].is_ascii_alphanumeric()
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && is_hex(&s[1..], 6)
}

/// Parses `#RRGGBB`.
pub fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    if !is_color(s) {
        return None;
    }
    let v = u32::from_str_radix(&s[1..], 16).ok()?;
    Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

fn extension(name: &str) -> String {
    Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

impl Manifest {
    /// Reads and validates a manifest file.
    pub fn load(path: &Path) -> Result<Manifest, Error> {
        use std::io::Read;
        let read_error = |source| Error::Read { path: path.display().to_string(), source };
        // Never read more than the largest manifest allowed (and one byte to notice a larger one).
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX_MANIFEST_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(read_error)?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(too_large());
        }
        let text = String::from_utf8(bytes)
            .map_err(|e| read_error(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
        Self::parse(&text)
    }

    /// Parses and validates manifest text.
    pub fn parse(text: &str) -> Result<Manifest, Error> {
        if text.len() > MAX_MANIFEST_BYTES {
            return Err(too_large());
        }
        // Look at the schema first so a newer manifest gets a clear message, not unknown-key errors.
        let raw: toml::Table = toml::from_str(text).map_err(|e| Error::Syntax(e.to_string()))?;
        match raw.get("schema").and_then(|v| v.as_integer()) {
            Some(found) if found > SCHEMA_VERSION as i64 => {
                return Err(Error::NewerSchema { found: found as u32 });
            }
            Some(found) if found < 1 => return Err(Error::Invalid(vec![format!("schema {found} does not exist")])),
            Some(_) => {}
            None => return Err(Error::Invalid(vec!["schema: missing (use schema = 1)".into()])),
        }
        let manifest: Manifest = toml::from_str(text).map_err(|e| Error::Syntax(e.to_string()))?;
        let problems = manifest.validate();
        if problems.is_empty() { Ok(manifest) } else { Err(Error::Invalid(problems)) }
    }

    /// Every rule a manifest must follow; empty when it is valid.
    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        let inputs: HashSet<&str> = self.inputs.iter().map(|i| i.id.as_str()).collect();

        // [game]
        if !is_identifier(&self.game.id) {
            p.push(format!("game.id \"{}\": use 1-64 lower-case letters, digits, '-' or '_'", self.game.id));
        } else if is_device_name(&self.game.id) {
            // It names Recomp Hub's per-game folder.
            p.push(format!("game.id \"{}\": a Windows device name cannot be a folder name", self.game.id));
        }
        check_text(&mut p, "game.name", &self.game.name, 1, 100);
        check_text(&mut p, "game.platform", &self.game.platform, 0, 40);
        check_text(&mut p, "game.version", &self.game.version, 0, 40);
        check_text(&mut p, "game.developer", &self.game.developer, 0, 100);
        check_text(&mut p, "game.launcher_name", &self.game.launcher_name, 0, 60);
        check_text(&mut p, "game.description", &self.game.description, 0, 2000);

        // [launch]
        if self.launch.windows.is_none() && self.launch.linux.is_none() {
            p.push("launch: give launch.windows and/or launch.linux".into());
        }
        for (system, program) in [("windows", &self.launch.windows), ("linux", &self.launch.linux)] {
            if let Some(program) = program {
                check_program(&mut p, &format!("launch.{system}"), program, system, &inputs);
            }
        }
        check_args(&mut p, "launch.args", &self.launch.args, &inputs);
        if let Some(dir) = &self.launch.working_directory {
            check_path(&mut p, "launch.working_directory", dir);
        }
        check_env(&mut p, "launch.env", &self.launch.env, &inputs);

        // [paths]
        for (name, value) in [
            ("paths.data.windows", &self.paths.data.windows),
            ("paths.data.linux", &self.paths.data.linux),
            ("paths.portable_data", &self.paths.portable_data),
            ("paths.config", &self.paths.config),
            ("paths.config_appimage", &self.paths.config_appimage),
            ("paths.saves", &self.paths.saves),
            ("paths.mods", &self.paths.mods),
            ("paths.mods_appimage", &self.paths.mods_appimage),
            ("paths.logs", &self.paths.logs),
            ("paths.cache", &self.paths.cache),
        ] {
            if let Some(value) = value {
                check_path(&mut p, name, value);
                // {data} cannot be defined in terms of itself.
                if name.starts_with("paths.data") && template::parse_path(value).is_ok_and(|(b, _)| b == Var::Data) {
                    p.push(format!("{name}: cannot start from {{data}}"));
                }
                // The game's data folder holds its mods, cache and settings: never a whole user
                // folder ({home}, {appdata}, ...). The game folder itself is allowed (portable games).
                if (name.starts_with("paths.data") || name == "paths.portable_data")
                    && template::parse_path(value).is_ok_and(|(b, r)| b != Var::GameDir && is_base_folder(&r))
                {
                    p.push(format!("{name} \"{value}\": a folder of the game's own inside it, not the whole folder"));
                }
            }
        }
        // The settings file Recomp Hub writes into (graphics presets, Recomp Options, online
        // setup, Safe Mode, a mods switch).
        let config_written = self.graphics.is_some()
            || self.options.is_some()
            || self.online.is_some()
            || self.safe_mode.as_ref().is_some_and(|s| !s.config.is_empty())
            || self.mods.as_ref().is_some_and(|m| m.kinds.iter().any(|k| k.switch.is_some()));
        for (name, value) in [("paths.config", &self.paths.config), ("paths.config_appimage", &self.paths.config_appimage)] {
            if let Some(file) = value {
                check_settings_file(&mut p, name, file, config_written);
            }
        }
        if let Some(marker) = &self.paths.portable_marker {
            if let Err(e) = template::check_relative(marker) {
                p.push(format!("paths.portable_marker \"{marker}\" {e}"));
            }
            if self.paths.portable_data.is_none() {
                p.push("paths.portable_marker needs paths.portable_data".into());
            }
        }
        // The AppImage forms: only together with the plain form, and only where they can be used.
        let appimage_program = self.launch.linux.as_ref().is_some_and(|l| {
            l.program.iter().any(|f| f.to_ascii_lowercase().ends_with(".appimage"))
        });
        for (name, value, plain_name, plain) in [
            ("paths.config_appimage", &self.paths.config_appimage, "paths.config", &self.paths.config),
            ("paths.mods_appimage", &self.paths.mods_appimage, "paths.mods", &self.paths.mods),
        ] {
            if value.is_none() {
                continue;
            }
            if plain.is_none() {
                p.push(format!("{name} needs {plain_name} (the location when the game is not an AppImage)"));
            }
            if !appimage_program {
                p.push(format!("{name}: no launch.linux program ends in .AppImage, so it is never used"));
            }
        }
        // A mods folder is the game's own: in its folder or its data folder, never elsewhere.
        for (name, value) in [("paths.mods", &self.paths.mods), ("paths.mods_appimage", &self.paths.mods_appimage)] {
            if let Some(dir) = value {
                check_mods_base(&mut p, name, dir, &self.paths);
            }
        }

        // [[inputs]]
        let mut seen = HashSet::new();
        for (i, input) in self.inputs.iter().enumerate() {
            let at = format!("inputs[{i}]");
            if !is_identifier(&input.id) {
                p.push(format!("{at}.id \"{}\" is not a valid identifier", input.id));
            }
            if !seen.insert(input.id.as_str()) {
                p.push(format!("{at}.id \"{}\" is used twice", input.id));
            }
            check_text(&mut p, &format!("{at}.label"), &input.label, 1, 300);
            check_text(&mut p, &format!("{at}.help"), &input.help, 0, 1000);
            if input.kinds.is_empty() {
                p.push(format!("{at}.kinds: give \"file\", \"folder\" or both"));
            }
            for ext in &input.extensions {
                if ext.is_empty() || ext.len() > 10 || !ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
                    p.push(format!("{at}.extensions: \"{ext}\" (lower case, no dot)"));
                }
            }
            if input.kinds.contains(&InputKind::File) && input.extensions.is_empty() {
                p.push(format!("{at}.extensions: a file input lists the extensions it accepts"));
            }
            for required in &input.folder_requires {
                if let Err(e) = template::check_relative(required) {
                    p.push(format!("{at}.folder_requires \"{required}\" {e}"));
                }
            }
            for (k, known) in input.known.iter().enumerate() {
                let kat = format!("{at}.known[{k}]");
                check_text(&mut p, &format!("{kat}.name"), &known.name, 1, 100);
                if known.size.is_none() && known.crc32.is_none() && known.sha256.is_none() {
                    p.push(format!("{kat}: give size, crc32 and/or sha256"));
                }
                if known.crc32.as_deref().is_some_and(|c| !is_hex(c, 8)) {
                    p.push(format!("{kat}.crc32: 8 hexadecimal digits"));
                }
                if known.sha256.as_deref().is_some_and(|c| !is_hex(c, 64)) {
                    p.push(format!("{kat}.sha256: 64 hexadecimal digits"));
                }
            }
            if input.require_known && input.known.is_empty() {
                p.push(format!("{at}.require_known needs known dumps"));
            }
        }

        // [prepare]
        if let Some(prepare) = &self.prepare {
            for (system, program) in [("windows", &prepare.windows), ("linux", &prepare.linux)] {
                if let Some(program) = program {
                    check_program(&mut p, &format!("prepare.{system}"), program, system, &inputs);
                }
            }
            check_args(&mut p, "prepare.args", &prepare.args, &inputs);
            check_text(&mut p, "prepare.label", &prepare.label, 1, 200);
            if prepare.space_mb.is_some_and(|mb| !(1..=MAX_PREPARE_SPACE_MB).contains(&mb)) {
                p.push(format!("prepare.space_mb: give 1-{MAX_PREPARE_SPACE_MB} (megabytes)"));
            }
            if prepare.steps.is_empty() {
                if prepare.done.is_empty() {
                    p.push("prepare.done: list the files that exist once preparation succeeded".into());
                }
                for done in &prepare.done {
                    check_path(&mut p, "prepare.done", done);
                }
            } else {
                check_prepare_steps(&mut p, prepare, &self.inputs, &inputs);
            }
        }

        // [artwork]
        for (name, value) in [
            ("artwork.background", &self.artwork.background),
            ("artwork.cover", &self.artwork.cover),
            ("artwork.logo", &self.artwork.logo),
            ("artwork.icon", &self.artwork.icon),
        ] {
            if let Some(value) = value {
                if let Err(e) = template::check_relative(value) {
                    p.push(format!("{name} \"{value}\" {e}"));
                } else if !IMAGE_EXTENSIONS.contains(&extension(value).as_str()) {
                    p.push(format!("{name} \"{value}\": use a .png, .jpg, .webp or .svg image"));
                }
            }
        }

        // Fonts: the same places as the pictures.
        if let Some(value) = &self.artwork.font {
            if let Err(e) = template::check_relative(value) {
                p.push(format!("artwork.font \"{value}\" {e}"));
            } else if !FONT_EXTENSIONS.contains(&extension(value).as_str()) {
                p.push(format!("artwork.font \"{value}\": use a .ttf or .otf font"));
            }
        }
        if let Some(value) = &self.artwork.prepared.font {
            let name = "artwork.prepared.font";
            match template::parse_path(value) {
                Err(e) => p.push(format!("{name}: {e}")),
                Ok((base, relative)) => {
                    if base != Var::Data && base != Var::GameDir {
                        p.push(format!("{name} \"{value}\": start from {{data}} or {{game_dir}}"));
                    } else if is_base_folder(&relative) || !FONT_EXTENSIONS.contains(&extension(value).as_str()) {
                        p.push(format!("{name} \"{value}\": name a .ttf or .otf font file"));
                    }
                }
            }
        }

        // [install]
        if let Some(install) = &self.install {
            check_text(&mut p, "install.folder", &install.folder, 1, 80);
            if let Err(e) = check_plain_relative(&install.folder) {
                p.push(format!("install.folder {e}"));
            } else if install.folder.contains('/') || install.folder.starts_with('.') {
                p.push("install.folder: give one folder name that does not start with a dot".into());
            }
        }

        // [artwork.prepared]: only folders the game itself writes, never a whole user folder.
        for (name, value) in [
            ("artwork.prepared.background", &self.artwork.prepared.background),
            ("artwork.prepared.cover", &self.artwork.prepared.cover),
            ("artwork.prepared.logo", &self.artwork.prepared.logo),
            ("artwork.prepared.icon", &self.artwork.prepared.icon),
        ] {
            let Some(value) = value else { continue };
            match template::parse_path(value) {
                Err(e) => p.push(format!("{name}: {e}")),
                Ok((base, relative)) => {
                    if base != Var::Data && base != Var::GameDir {
                        p.push(format!("{name} \"{value}\": start from {{data}} or {{game_dir}}"));
                    } else if is_base_folder(&relative) {
                        p.push(format!("{name} \"{value}\": name a picture file, not a folder"));
                    } else if !IMAGE_EXTENSIONS.contains(&extension(value).as_str()) {
                        p.push(format!("{name} \"{value}\": use a .png, .jpg, .webp or .svg image"));
                    }
                }
            }
        }

        if let Some(value) = &self.artwork.prepared.background_frames {
            let name = "artwork.prepared.background_frames";
            match template::parse_path(value) {
                Err(e) => p.push(format!("{name}: {e}")),
                Ok((base, relative)) => {
                    if base != Var::Data && base != Var::GameDir {
                        p.push(format!("{name} \"{value}\": start from {{data}} or {{game_dir}}"));
                    } else if is_base_folder(&relative) {
                        p.push(format!("{name} \"{value}\": name a folder of its own for the frames, not the whole folder"));
                    }
                }
            }
        }
        match self.artwork.prepared.background_fps {
            Some(fps) if self.artwork.prepared.background_frames.is_none() => {
                p.push(format!("artwork.prepared.background_fps = {fps} needs artwork.prepared.background_frames"))
            }
            Some(fps) if !(1..=MAX_BACKGROUND_FPS).contains(&fps) => {
                p.push(format!("artwork.prepared.background_fps: use 1 to {MAX_BACKGROUND_FPS}"))
            }
            _ => {}
        }

        // [sounds.prepared]: like [artwork.prepared], files the game itself writes.
        for (name, value) in self.sounds.prepared.all() {
            let Some(value) = value else { continue };
            let name = format!("sounds.prepared.{name}");
            match template::parse_path(value) {
                Err(e) => p.push(format!("{name}: {e}")),
                Ok((base, relative)) => {
                    if base != Var::Data && base != Var::GameDir {
                        p.push(format!("{name} \"{value}\": start from {{data}} or {{game_dir}}"));
                    } else if is_base_folder(&relative) {
                        p.push(format!("{name} \"{value}\": name a sound file, not a folder"));
                    } else if extension(value) != "wav" {
                        p.push(format!("{name} \"{value}\": use a .wav file"));
                    }
                }
            }
        }

        // [theme]
        for (name, value) in [
            ("theme.primary", &self.theme.primary),
            ("theme.accent", &self.theme.accent),
            ("theme.background", &self.theme.background),
        ] {
            if value.as_deref().is_some_and(|c| !is_color(c)) {
                p.push(format!("{name}: use \"#RRGGBB\""));
            }
        }

        // [features] must match what the manifest describes.
        let f = &self.features;
        if f.first_time_setup && self.inputs.is_empty() && self.prepare.is_none() {
            p.push("features.first_time_setup needs [[inputs]] or [prepare]".into());
        }
        if f.updates && self.updates.is_none() {
            p.push("features.updates needs [updates]".into());
        }
        if f.mods && self.paths.mods.is_none() {
            p.push("features.mods needs paths.mods".into());
        }
        if f.mods && self.mods.as_ref().is_none_or(|m| m.kinds.is_empty()) {
            p.push("features.mods needs a [mods] section with at least one [[mods.kinds]]".into());
        }
        if f.graphics_presets && self.graphics.is_none() {
            p.push("features.graphics_presets needs [graphics]".into());
        }
        if f.multiplayer && self.online.is_none() {
            p.push("features.multiplayer needs [online]".into());
        }

        // [updates]
        if let Some(updates) = &self.updates {
            let parts: Vec<&str> = updates.repository.split('/').collect();
            let ok_part = |s: &str| {
                !s.is_empty() && s.len() <= 100 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) && s != "." && s != ".."
            };
            if parts.len() != 2 || !parts.iter().all(|s| ok_part(s)) {
                p.push(format!("updates.repository \"{}\": use \"owner/name\"", updates.repository));
            }
            if updates.assets.windows.is_empty() && updates.assets.linux.is_empty() {
                p.push("updates.assets: name the release files for windows and/or linux".into());
            }
            for asset in updates.assets.windows.iter().chain(&updates.assets.linux) {
                if asset.is_empty() || asset.contains(['/', '\\', '\0', ':']) || asset.starts_with('.') || asset.len() > 200 {
                    p.push(format!("updates.assets \"{asset}\": a plain file name"));
                }
            }
            for asset in &updates.assets.windows {
                if !is_archive_name(asset) && !asset.to_ascii_lowercase().ends_with(".exe") {
                    p.push(format!("updates.assets.windows \"{asset}\": a .zip / .tar.xz / .tar.gz archive or an .exe"));
                }
            }
            for asset in &updates.assets.linux {
                let ext = extension(asset);
                if !is_archive_name(asset) && (ext == "exe" || SCRIPT_EXTENSIONS.contains(&ext.as_str())) {
                    p.push(format!("updates.assets.linux \"{asset}\": an archive or a native program (AppImage)"));
                }
            }
            for keep in &updates.preserve {
                if keep.is_empty() || template::check_relative(keep).is_err() || keep.contains(['{', '}']) {
                    p.push(format!("updates.preserve \"{keep}\": a relative path inside the game folder"));
                }
            }
            if let Some(args) = &updates.version_args {
                check_args(&mut p, "updates.version_args", args, &HashSet::new());
                if args.iter().any(|a| a.contains('{')) {
                    p.push("updates.version_args: no placeholders".into());
                }
            }
            if let Some(key) = &updates.signing_key {
                // A minisign public key: base64 of 42 bytes ("Ed" + key id + key), 56 characters.
                let ok = key.len() == 56 && key.starts_with("RW") && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b));
                if !ok {
                    p.push("updates.signing_key: a minisign public key (56 characters starting with RW)".into());
                }
            }
            if updates.signature_suffix.is_empty() || updates.signature_suffix.contains(['/', '\\']) || updates.signature_suffix.len() > 20 {
                p.push("updates.signature_suffix: a short file suffix such as .minisig".into());
            }
        }

        // [safe_mode]
        if let Some(safe) = &self.safe_mode {
            check_text(&mut p, "safe_mode.label", &safe.label, 1, 60);
            check_text(&mut p, "safe_mode.description", &safe.description, 0, 300);
            check_args(&mut p, "safe_mode.args", &safe.args, &inputs);
            check_env(&mut p, "safe_mode.env", &safe.env, &inputs);
            check_config_values(&mut p, "safe_mode.config", &safe.config);
            if !safe.config.is_empty() && self.paths.config.is_none() {
                p.push("safe_mode.config needs paths.config".into());
            }
            if safe.args.is_empty() && safe.env.is_empty() && safe.config.is_empty() {
                p.push("safe_mode: give args, env and/or config that switch mods off".into());
            }
        }

        // [shaders]
        if let Some(shaders) = &self.shaders {
            match template::parse_path(&shaders.cache) {
                Err(e) => p.push(format!("shaders.cache: {e}")),
                // Clearing deletes the folder's contents: never a base folder itself.
                Ok((_, relative)) if relative.is_empty() || relative == "." => {
                    p.push("shaders.cache: must be a sub-folder (it is cleared), not a base folder".into());
                }
                Ok(_) => {}
            }
            if let Some(prepare) = &shaders.prepare {
                check_args(&mut p, "shaders.prepare.args", &prepare.args, &inputs);
                check_text(&mut p, "shaders.prepare.label", &prepare.label, 1, 200);
            }
            if self.features.shader_preparation && shaders.prepare.is_none() {
                p.push("features.shader_preparation needs shaders.prepare (the game's own step)".into());
            }
        } else if self.features.shader_preparation {
            p.push("features.shader_preparation needs [shaders]".into());
        }
        if let Some(cache) = &self.paths.cache
            && template::parse_path(cache).is_ok_and(|(_, r)| r.is_empty() || r == ".")
        {
            p.push("paths.cache: must be a sub-folder (it can be cleared), not a base folder".into());
        }

        // [diagnostics]
        if let Some(diag) = &self.diagnostics {
            if let Some(url) = &diag.issues_url {
                check_url(&mut p, "diagnostics.issues_url", url);
            }
            if let Some(dir) = &diag.crash_reports {
                check_path(&mut p, "diagnostics.crash_reports", dir);
            }
            if diag.logs.len() > MAX_DIAGNOSTIC_LOGS {
                p.push(format!("diagnostics.logs: at most {MAX_DIAGNOSTIC_LOGS} entries"));
            }
            for log in diag.logs.iter().take(MAX_DIAGNOSTIC_LOGS) {
                check_path(&mut p, "diagnostics.logs", log);
            }
            if diag.redact.len() > MAX_REDACT_PATTERNS {
                p.push(format!("diagnostics.redact: at most {MAX_REDACT_PATTERNS} patterns"));
            }
            // Only the allowed number is compiled (bounded work on a hostile manifest).
            for (n, pattern) in diag.redact.iter().enumerate().take(MAX_REDACT_PATTERNS) {
                if let Err(why) = compile_redact_pattern(pattern) {
                    p.push(format!("diagnostics.redact[{n}] {why}"));
                }
            }
        }

        // [graphics]
        if let Some(graphics) = &self.graphics {
            if self.paths.config.is_none() {
                p.push("graphics needs paths.config (the settings file it writes)".into());
            }
            if graphics.presets.len() > MAX_PRESETS {
                p.push(format!("graphics.presets: at most {MAX_PRESETS} presets"));
            }
            let mut ids = HashSet::new();
            for (i, preset) in graphics.presets.iter().enumerate() {
                let at = format!("graphics.presets[{i}]");
                if !is_identifier(&preset.id) || !ids.insert(preset.id.as_str()) {
                    p.push(format!("{at}.id \"{}\" is missing, invalid or used twice", preset.id));
                }
                check_text(&mut p, &format!("{at}.label"), &preset.label, 1, 60);
                check_text(&mut p, &format!("{at}.description"), &preset.description, 0, 300);
                check_config_values(&mut p, &format!("{at}.set"), &preset.set);
            }
        }

        // [mods] (validated whenever present; only offered when features.mods is on)
        if let Some(mods) = &self.mods {
            check_mods(&mut p, mods, &self.paths, &self.launch);
        }

        // [options] and [online] (docs/PHASE4_DESIGN.md)
        let option_keys = match &self.options {
            Some(options) => check_options(&mut p, options, &self.paths),
            None => BTreeMap::new(),
        };
        if let Some(online) = &self.online {
            check_online(&mut p, online, &self.paths, &option_keys);
        }
        check_key_case(&mut p, &self.config_keys());
        check_key_style(&mut p, &self.paths, &self.config_keys());

        // [[components]]
        check_components(&mut p, self);

        // [[links]] and [support]
        if self.links.len() > MAX_LINKS {
            p.push(format!("links: at most {MAX_LINKS} links"));
        }
        for (i, link) in self.links.iter().enumerate() {
            check_text(&mut p, &format!("links[{i}].label"), &link.label, 1, 60);
            check_url(&mut p, &format!("links[{i}].url"), &link.url);
        }
        if let Some(support) = &self.support {
            check_url(&mut p, "support.url", &support.url);
            check_text(&mut p, "support.label", &support.label, 1, 60);
            check_text(&mut p, "support.message", &support.message, 0, 300);
        }
        p
    }

    /// Every `section/key` Recomp Hub may write into `paths.config`, with the field naming it.
    fn config_keys(&self) -> Vec<(String, &str)> {
        let mut keys: Vec<(String, &str)> = Vec::new();
        if let Some(graphics) = &self.graphics {
            for (i, preset) in graphics.presets.iter().enumerate() {
                keys.extend(preset.set.keys().map(|k| (format!("graphics.presets[{i}].set"), k.as_str())));
            }
        }
        if let Some(safe) = &self.safe_mode {
            keys.extend(safe.config.keys().map(|k| ("safe_mode.config".to_string(), k.as_str())));
        }
        if let Some(mods) = &self.mods {
            for (i, kind) in mods.kinds.iter().enumerate() {
                keys.extend(kind.switch.as_deref().map(|k| (format!("mods.kinds[{i}].switch"), k)));
            }
        }
        if let Some(options) = &self.options {
            for (c, category) in options.categories.iter().enumerate() {
                for (r, row) in category.rows.iter().enumerate() {
                    let at = format!("options.categories[{c}].rows[{r}]");
                    keys.extend(row.key.as_deref().map(|k| (format!("{at}.key"), k)));
                    for (k, choice) in row.choices.iter().enumerate() {
                        keys.extend(choice.set.keys().map(|key| (format!("{at}.choices[{k}].set"), key.as_str())));
                    }
                }
            }
        }
        if let Some(online) = &self.online {
            keys.push(("online.enabled_key".into(), &online.enabled_key));
            keys.extend(online.network.as_ref().map(|n| ("online.network.key".to_string(), n.key.as_str())));
            keys.extend(online.address.as_ref().map(|a| ("online.address.key".to_string(), a.key.as_str())));
            keys.extend(online.name.as_ref().map(|n| ("online.name.key".to_string(), n.key.as_str())));
            for (i, extra) in online.extra.iter().enumerate() {
                keys.push((format!("online.extra[{i}].key"), &extra.key));
            }
        }
        keys
    }

    /// The program entry for the running system.
    pub fn launch_program(&self) -> Option<&Program> {
        if cfg!(windows) { self.launch.windows.as_ref() } else { self.launch.linux.as_ref() }
    }

    /// The data folder template for the running system.
    pub fn data_template(&self) -> Option<&str> {
        if cfg!(windows) { self.paths.data.windows.as_deref() } else { self.paths.data.linux.as_deref() }
    }

    pub fn input(&self, id: &str) -> Option<&Input> {
        self.inputs.iter().find(|i| i.id == id)
    }
}

impl Prepare {
    pub fn program<'a>(&'a self, manifest: &'a Manifest) -> Option<&'a Program> {
        let own = if cfg!(windows) { self.windows.as_ref() } else { self.linux.as_ref() };
        own.or_else(|| manifest.launch_program())
    }
}

fn check_text(p: &mut Vec<String>, name: &str, value: &str, min: usize, max: usize) {
    let len = value.chars().count();
    if len < min {
        p.push(format!("{name}: missing"));
    } else if len > max {
        p.push(format!("{name}: at most {max} characters"));
    }
    if value.chars().any(|c| c.is_control() && c != '\n') {
        p.push(format!("{name}: contains control characters"));
    }
    // Direction overrides and isolates make shown text read differently from what it is.
    if value.chars().any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
        p.push(format!("{name}: contains text direction override characters"));
    }
}

fn check_env(p: &mut Vec<String>, name: &str, env: &BTreeMap<String, String>, inputs: &HashSet<&str>) {
    for (key, value) in env {
        let upper = key.to_ascii_uppercase();
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            || key.as_bytes()[0].is_ascii_digit()
        {
            p.push(format!("{name}.{key}: names are upper-case letters, digits and '_'"));
        } else if FORBIDDEN_ENV.contains(&upper.as_str()) || upper.starts_with("DYLD_") || upper.starts_with("LD_") {
            p.push(format!("{name}.{key}: this variable may not be set by a manifest"));
        }
        check_args(p, &format!("{name}.{key}"), std::slice::from_ref(value), inputs);
    }
}

/// `section/key` -> one-line value, as written into an INI settings file.
fn check_config_values(p: &mut Vec<String>, name: &str, values: &BTreeMap<String, String>) {
    if values.len() > MAX_SET_KEYS {
        p.push(format!("{name}: at most {MAX_SET_KEYS} keys"));
    }
    for (key, value) in values {
        if !is_config_key(key) {
            p.push(format!("{name} \"{key}\": use \"section/key\""));
        }
        check_config_value(p, &format!("{name} \"{key}\""), value);
    }
}

/// One value written into the game's INI file (`hub_core::ini`): it must read back exactly as
/// written, by Recomp Hub's strict reader and by the game's.
fn check_config_value(p: &mut Vec<String>, name: &str, value: &str) {
    if value.contains([';', '#', '[', ']']) || value.chars().any(char::is_control) {
        p.push(format!("{name}: one-line values without ';', '#', '[', ']' or control characters"));
    } else if !value.is_ascii() {
        // The game reads bytes in its own code page: a look-alike letter, an invisible or a
        // direction-changing character would read back as something else.
        p.push(format!("{name}: plain ASCII letters, digits, spaces and punctuation only"));
    }
    if value.trim_matches([' ', '\t']) != value {
        p.push(format!("{name}: no space at the start or end (values are written and read trimmed)"));
    }
    if value.len() > 200 {
        p.push(format!("{name}: at most 200 bytes"));
    }
}

/// A value Recomp Hub writes that must not be empty (`on`, `off`, a network value).
fn check_word(p: &mut Vec<String>, name: &str, value: &str) {
    if value.is_empty() {
        p.push(format!("{name}: missing"));
    } else {
        check_config_value(p, &format!("{name} \"{value}\""), value);
    }
}

/// A `section/key` field.
fn check_key(p: &mut Vec<String>, name: &str, key: &str) {
    if !is_config_key(key) {
        p.push(format!("{name} \"{key}\": use \"section/key\""));
    }
}

/// The classic boolean words (`hub_core::ini::classic_bool`): exact lower-case words only.
fn classic_bool(value: &str) -> Option<bool> {
    match value {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// The two values of a switch: present, valid, and not the same value to any reader (equal,
/// equal ignoring ASCII case, or boolean words with the same meaning).
fn check_on_off(p: &mut Vec<String>, at: &str, on: &str, off: &str) {
    check_word(p, &format!("{at}.on"), on);
    check_word(p, &format!("{at}.off"), off);
    let same_bool = classic_bool(on).is_some() && classic_bool(on) == classic_bool(off);
    if !on.is_empty() && (on.eq_ignore_ascii_case(off) || same_bool) {
        p.push(format!("{at}.on \"{on}\" and {at}.off \"{off}\" must be different values"));
    }
}

/// `section/key` of an INI settings file, each part `A-Z a-z 0-9 _ . -`.
/// `section/key`, or a flat-file `key` (which of the two a game uses is
/// `paths.config_style`, checked in [`check_key_style`]).
fn is_config_key(key: &str) -> bool {
    let ok = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    match key.split_once('/') {
        Some((s, k)) => ok(s) && ok(k),
        None => ok(key),
    }
}

/// Every key written into the settings file has the form `paths.config_style` says.
fn check_key_style(p: &mut Vec<String>, paths: &Paths, keys: &[(String, &str)]) {
    let flat = paths.config_style == ConfigStyle::Flat;
    if flat && paths.config.is_none() && paths.config_appimage.is_none() {
        p.push("paths.config_style needs paths.config (the settings file it describes)".into());
    }
    for (field, key) in keys {
        if !is_config_key(key) {
            continue; // reported where the key is
        }
        match (flat, key.contains('/')) {
            (true, true) => p.push(format!(
                "{field} \"{key}\": paths.config_style is \"flat\", so use a key without a section"
            )),
            (false, false) => p.push(format!(
                "{field} \"{key}\": use \"section/key\" (or paths.config_style = \"flat\" for a file without sections)"
            )),
            _ => {}
        }
    }
}

/// File extensions a mod kind may never accept: programs, scripts and shortcuts. The launcher
/// never installs a program as a "mod". Lower case, with the dot.
pub const MOD_REFUSED_EXTENSIONS: &[&str] = &[
    ".exe", ".dll", ".so", ".dylib", ".sh", ".bash", ".bat", ".cmd", ".ps1", ".psm1", ".com", ".scr", ".msi", ".appimage",
    ".py", ".pl", ".rb", ".js", ".jse", ".vbs", ".vbe", ".wsf", ".wsh", ".hta", ".cpl", ".jar", ".reg", ".pif", ".lnk",
    ".url", ".desktop",
    // Further types Windows, a script host or a shell runs or installs.
    ".msp", ".mst", ".msix", ".appx", ".psd1", ".ps1xml", ".psc1", ".gadget", ".application", ".xbap", ".wsc", ".sct",
    ".scf", ".jnlp", ".pyw", ".pyz", ".pyc", ".mjs", ".cjs", ".csh", ".ksh", ".zsh", ".fish", ".command", ".ocx", ".xll",
    ".msc", ".diagcab", ".vb", ".run",
];

/// Names of Recomp Hub's own folders (its per-user data folder, the portable one, and the
/// update work folder in a game folder), folded with [`fold_name`]. The mod manager moves and
/// removes entries below `paths.mods`: never there.
const HUB_FOLDER_NAMES: &[&str] = &["recomphub", "recomp-hub-data", ".recomp-hub"];

/// Folds a file name the way Windows compares names (its upper-case table covers every letter,
/// not only A-Z: `ı` and `ſ` upper-case to `I` and `S`), so names Windows takes for the same
/// folder fold to the same text. Over-folding only refuses more.
fn fold_name(name: &str) -> String {
    name.chars().flat_map(char::to_uppercase).flat_map(char::to_lowercase).collect()
}

/// A name Windows opens as a device (`CON`, `NUL`, `COM1`, ...), with or without an extension.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ').to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"].contains(&stem.as_str()) {
        return true;
    }
    let (prefix, digit) = (stem.get(..3), stem.get(3..));
    matches!(prefix, Some("COM" | "LPT"))
        && matches!(digit, Some(d) if d.chars().count() == 1 && d.chars().all(|c| c.is_ascii_digit() || "\u{b9}\u{b2}\u{b3}".contains(c)))
}

/// Why Windows would open `part` as something else than a plain folder or file of that name:
/// a device name, an 8.3 short name (`FILES~1` can be another folder's alias, so overlap checks
/// would miss it), or a character Windows does not allow (or treats as a wildcard).
fn windows_alias(part: &str) -> Option<&'static str> {
    if is_device_name(part) {
        return Some("is a Windows device name");
    }
    let bytes = part.as_bytes();
    if bytes.windows(2).any(|w| w[0] == b'~' && w[1].is_ascii_digit()) {
        return Some("looks like a short (8.3) name: '~' followed by a digit");
    }
    if part.contains(['<', '>', '"', '|', '?', '*']) {
        return Some("contains a character Windows does not allow in names (< > \" | ? *)");
    }
    None
}

/// Most kinds a manifest may describe (each is a section on the Mods screen).
const MAX_MOD_KINDS: usize = 16;
/// Most keys one graphics preset, Recomp Options choice or Safe Mode run sets.
const MAX_SET_KEYS: usize = 32;
/// Most graphics presets and links.
const MAX_PRESETS: usize = 32;
const MAX_LINKS: usize = 32;

/// Every `section/key` written into `paths.config` (field, key): no two may differ only by ASCII
/// case, in the section or the key. The game may fold the case (some games lower-case keys), and
/// Recomp Hub refuses to write a key next to a case variant, so one of the two could never be
/// written, and two controls would fight over one value.
fn check_key_case(p: &mut Vec<String>, keys: &[(String, &str)]) {
    let mut sections: BTreeMap<String, (&str, &str)> = BTreeMap::new();
    let mut full: BTreeMap<String, (&str, &str)> = BTreeMap::new();
    let mut found: Vec<String> = Vec::new();
    for (field, key) in keys {
        if !is_config_key(key) {
            continue; // reported where the key is
        }
        let Some((section, _)) = key.split_once('/') else {
            let (first_field, first_key) = *full.entry(key.to_ascii_lowercase()).or_insert((field, key));
            if first_key != *key {
                found.push(format!("{field} \"{key}\" and {first_field} \"{first_key}\": the keys differ only by case (use one spelling)"));
            }
            continue;
        };
        let (first_field, first_key) = *sections.entry(section.to_ascii_lowercase()).or_insert((field, key));
        let first_section = first_key.split_once('/').map(|(s, _)| s).unwrap_or_default();
        if first_section != section {
            found.push(format!(
                "{field} \"{key}\" and {first_field} \"{first_key}\": the sections differ only by case (use one spelling)"
            ));
            continue;
        }
        let (first_field, first_key) = *full.entry(key.to_ascii_lowercase()).or_insert((field, key));
        if first_key != *key {
            found.push(format!("{field} \"{key}\" and {first_field} \"{first_key}\": the keys differ only by case (use one spelling)"));
        }
    }
    for problem in found {
        if !p.contains(&problem) {
            p.push(problem);
        }
    }
}

/// A plain relative path below `paths.mods`: `/`-separated parts, each non-empty, not `.` or
/// `..`, without placeholders, `\`, `:`, control characters, or a trailing dot or space
/// (Windows drops those). Returns the reason when it is not.
fn check_plain_relative(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("is empty".into());
    }
    if path.len() > 200 {
        return Err("is longer than 200 bytes".into());
    }
    if path.chars().any(char::is_control) {
        return Err("contains control characters".into());
    }
    if path.contains(['{', '}']) {
        return Err("contains a placeholder (plain relative paths only)".into());
    }
    if path.contains('\\') {
        return Err("contains '\\' (separate folders with '/')".into());
    }
    if path.contains(':') {
        return Err("contains ':' (drive letters and streams are not allowed)".into());
    }
    if path.starts_with('/') {
        return Err("is absolute".into());
    }
    for part in path.split('/') {
        if part.is_empty() {
            return Err("has an empty part ('//' or a '/' at the end)".into());
        }
        if part == "." || part == ".." {
            return Err(format!("has a '{part}' part"));
        }
        if part.ends_with('.') || part.ends_with(' ') || part.starts_with(' ') {
            return Err(format!("part \"{part}\" starts with a space or ends with a dot or space"));
        }
        if let Some(why) = windows_alias(part) {
            return Err(format!("part \"{part}\" {why}"));
        }
    }
    Ok(())
}

/// The parts of a plain relative path, compared the way Windows compares names
/// ([`fold_name`]).
fn path_parts(path: &str) -> Vec<String> {
    path.split('/').map(fold_name).collect()
}

/// A path template as its base and [`fold_name`]d parts, for overlap checks, with `{data}`
/// replaced by `data` (itself a template that does not start from `{data}`). `.` parts and
/// empty parts are dropped, and trailing dots and spaces trimmed (Windows does both). `None`
/// when a template is invalid (reported elsewhere).
fn locate(template: &str, data: &str) -> Option<(Var, Vec<String>)> {
    fn parts(rest: &str) -> impl Iterator<Item = String> + '_ {
        rest.split('/').map(|s| s.trim_end_matches([' ', '.'])).filter(|s| !s.is_empty()).map(fold_name)
    }
    let (base, rest) = template::parse_path(template).ok()?;
    if base != Var::Data {
        return Some((base, parts(&rest).collect()));
    }
    let (data_base, data_rest) = template::parse_path(data).ok()?;
    if data_base == Var::Data {
        return None;
    }
    Some((data_base, parts(&data_rest).chain(parts(&rest)).collect()))
}

/// `inner` is `outer` or lies inside it (as [`locate`]d: same base, leading parts equal).
fn located_within(inner: &(Var, Vec<String>), outer: &(Var, Vec<String>)) -> bool {
    inner.0 == outer.0 && is_within(&inner.1, &outer.1)
}

/// `inner` is `outer` or lies inside it (both as [`path_parts`]).
fn is_within(inner: &[String], outer: &[String]) -> bool {
    inner.len() >= outer.len() && inner[..outer.len()] == *outer
}

/// One value of the mod ini toggle (`key`, `on`, `off`): it must survive the game's line parser
/// unchanged (`key = value`, split at the last `" = "`, trailing spaces trimmed, `#`/`;` comments).
fn check_ini_token(p: &mut Vec<String>, name: &str, value: &str) {
    if value.is_empty() {
        p.push(format!("{name}: missing"));
        return;
    }
    if value.len() > 100 {
        p.push(format!("{name}: at most 100 bytes"));
    }
    if value.contains(['=', '[', ']', ';', '#']) || value.chars().any(char::is_control) {
        p.push(format!("{name} \"{value}\": no '=', '[', ']', ';', '#', line breaks or control characters"));
    } else if !value.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        // The game compares bytes: a look-alike letter or an invisible character would be read
        // back as "on" by Recomp Hub and as off by the game.
        p.push(format!("{name} \"{value}\": plain ASCII letters, digits, spaces and punctuation only"));
    }
    if value.starts_with(char::is_whitespace) || value.ends_with(char::is_whitespace) {
        p.push(format!("{name} \"{value}\": no space at the start or end"));
    }
}

/// `[mods]`: every rule of `docs/PHASE3_DESIGN.md` "Validation".
fn check_mods(p: &mut Vec<String>, mods: &Mods, paths: &Paths, launch: &Launch) {
    if let Some(prefix) = &mods.log_prefix {
        check_text(p, "mods.log_prefix", prefix, 1, 60);
        if prefix.contains('\n') {
            p.push("mods.log_prefix: one line".into());
        }
    }
    // paths.mods (and its AppImage form), when the kinds use it and it is a valid sub-folder
    // (for the overlap rules).
    let mut mods_dirs: Vec<(&str, &str)> = Vec::new();
    if !mods.kinds.is_empty() {
        if paths.mods.is_none() {
            p.push("[mods] needs paths.mods (the folder the kinds' folders are in)".into());
        }
        for (name, value) in [("paths.mods", &paths.mods), ("paths.mods_appimage", &paths.mods_appimage)] {
            if let Some(dir) = value
                && check_mods_folder(p, name, dir)
            {
                mods_dirs.push((name, dir));
            }
        }
    }
    if mods.kinds.len() > MAX_MOD_KINDS {
        p.push(format!("mods.kinds: at most {MAX_MOD_KINDS} kinds"));
    }

    let mut ids = HashSet::new();
    // (index, folder parts) of the kinds whose folder is valid, for the overlap rule.
    let mut folders: Vec<(usize, Vec<String>)> = Vec::new();
    for (i, kind) in mods.kinds.iter().enumerate() {
        let at = format!("mods.kinds[{i}]");
        if !is_identifier(&kind.id) {
            p.push(format!("{at}.id \"{}\": use 1-64 lower-case letters, digits, '-' or '_'", kind.id));
        } else if is_device_name(&kind.id) {
            // It names a folder of Recomp Hub's store (`disabled/<id>`).
            p.push(format!("{at}.id \"{}\": a Windows device name cannot be a folder name", kind.id));
        } else if !ids.insert(kind.id.as_str()) {
            p.push(format!("{at}.id \"{}\" is used twice", kind.id));
        }
        check_text(p, &format!("{at}.label"), &kind.label, 1, 60);
        check_text(p, &format!("{at}.description"), &kind.description, 0, 300);

        // folder
        match check_plain_relative(&kind.folder) {
            Err(e) => p.push(format!("{at}.folder \"{}\" {e}", kind.folder)),
            Ok(()) if path_parts(&kind.folder).iter().any(|part| HUB_FOLDER_NAMES.contains(&part.as_str())) => {
                p.push(format!("{at}.folder \"{}\": Recomp Hub's own folder names are not mod folders", kind.folder));
            }
            Ok(()) => folders.push((i, path_parts(&kind.folder))),
        }

        // entries
        if kind.entries.is_empty() {
            p.push(format!("{at}.entries: give \"folder\", \"zip\" and/or \"file\""));
        }
        let mut seen = HashSet::new();
        for entry in &kind.entries {
            if !seen.insert(*entry) {
                let name = format!("{entry:?}").to_ascii_lowercase();
                p.push(format!("{at}.entries: \"{name}\" is listed twice"));
            }
        }
        let has_file = kind.entries.contains(&EntryKind::File);

        // extensions
        if has_file && kind.extensions.is_empty() {
            p.push(format!("{at}.extensions: entries with \"file\" list the extensions a mod file may have"));
        }
        if !has_file && !kind.extensions.is_empty() {
            p.push(format!("{at}.extensions: only used when entries has \"file\""));
        }
        let mut seen = HashSet::new();
        for ext in &kind.extensions {
            let shape_ok = ext.starts_with('.')
                && (2..=16).contains(&ext.len())
                && ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.')
                && !ext.contains("..")
                && !ext.ends_with('.');
            if !shape_ok {
                p.push(format!("{at}.extensions \"{ext}\": a dot and 1-15 of a-z 0-9 . (\".dds\")"));
            } else if MOD_REFUSED_EXTENSIONS.iter().any(|bad| ext.ends_with(bad)) {
                p.push(format!("{at}.extensions \"{ext}\": programs and scripts are never installed as mods"));
            } else if ext == ".zip" && kind.entries.contains(&EntryKind::Zip) {
                p.push(format!("{at}.extensions \".zip\": a .zip is already a zip mod (entries has \"zip\")"));
            }
            if !seen.insert(ext.as_str()) {
                p.push(format!("{at}.extensions \"{ext}\" is listed twice"));
            }
        }

        // conflicts: who wins is only known with an order, and only folder mods are compared.
        if kind.conflicts && kind.order != ModOrder::Alphabetical {
            p.push(format!("{at}.conflicts needs order = \"alphabetical\" (the later name wins)"));
        }
        if kind.conflicts && !kind.entries.contains(&EntryKind::Folder) {
            p.push(format!("{at}.conflicts needs entries with \"folder\" (only folder mods are compared)"));
        }

        // switch
        if let Some(switch) = &kind.switch {
            if !is_config_key(switch) {
                p.push(format!("{at}.switch \"{switch}\": use \"section/key\""));
            }
            if paths.config.is_none() {
                p.push(format!("{at}.switch needs paths.config (the settings file it is in)"));
            }
        }

        // toggle and ini
        match (kind.toggle, &kind.ini) {
            (Toggle::Ini, None) => p.push(format!("{at}: toggle = \"ini\" needs ini = {{ file, key, on, off }}")),
            (Toggle::Move | Toggle::None, Some(_)) => {
                p.push(format!("{at}.ini is only used with toggle = \"ini\""));
            }
            _ => {}
        }
        if let Some(ini) = &kind.ini {
            match check_plain_relative(&ini.file) {
                Err(e) => p.push(format!("{at}.ini.file \"{}\" {e}", ini.file)),
                Ok(()) if !ini.file.to_ascii_lowercase().ends_with(".ini") || ini.file.len() < 5 => {
                    p.push(format!("{at}.ini.file \"{}\": an .ini file", ini.file));
                }
                Ok(()) => {}
            }
            check_ini_token(p, &format!("{at}.ini.key"), &ini.key);
            check_ini_token(p, &format!("{at}.ini.on"), &ini.on);
            check_ini_token(p, &format!("{at}.ini.off"), &ini.off);
            if !ini.on.is_empty() && ini.on.eq_ignore_ascii_case(&ini.off) {
                p.push(format!("{at}.ini: on and off must differ"));
            }
        }

        // skip
        for name in &kind.skip {
            let ok = !name.is_empty()
                && name.len() <= 200
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\', ':'])
                && !name.chars().any(char::is_control);
            if !ok {
                p.push(format!("{at}.skip \"{name}\": a plain name without '/', '\\' or ':'"));
            }
        }
    }

    // Two kinds never share a folder, and no kind's folder lies inside another's.
    for (a, (i, outer)) in folders.iter().enumerate() {
        for (j, inner) in folders.iter().skip(a + 1) {
            if is_within(inner, outer) || is_within(outer, inner) {
                p.push(format!(
                    "mods.kinds[{i}].folder \"{}\" and mods.kinds[{j}].folder \"{}\": one kind's folder may not be or contain another's",
                    mods.kinds[*i].folder, mods.kinds[*j].folder
                ));
            }
        }
    }
    // An ini file inside a kind's folder would be listed (or moved) as a mod.
    for (k, kind) in mods.kinds.iter().enumerate() {
        let Some(ini) = &kind.ini else { continue };
        if check_plain_relative(&ini.file).is_err() {
            continue;
        }
        let file = path_parts(&ini.file);
        for (i, folder) in &folders {
            if is_within(&file, folder) {
                p.push(format!(
                    "mods.kinds[{k}].ini.file \"{}\" lies inside mods.kinds[{i}].folder \"{}\"",
                    ini.file, mods.kinds[*i].folder
                ));
            } else if is_within(folder, &file) {
                p.push(format!(
                    "mods.kinds[{i}].folder \"{}\" lies inside mods.kinds[{k}].ini.file \"{}\"",
                    mods.kinds[*i].folder, ini.file
                ));
            }
        }
    }

    for (name, mods_dir) in mods_dirs {
        check_mods_dir_neighbours(p, mods, &folders, name, mods_dir, paths, launch);
    }
}

/// `paths.mods` (or `paths.mods_appimage`) as the folder mods are added, moved and removed in:
/// never a base folder itself, also not one in disguise (`{data}/./.`, `{game_dir}/ `,
/// `{game_dir}/...` are the base folder on Windows), and never Recomp Hub's own data. True when
/// it is a valid sub-folder.
fn check_mods_folder(p: &mut Vec<String>, name: &str, dir: &str) -> bool {
    match template::parse_path(dir) {
        Err(_) => false, // reported with the other paths
        Ok((_, r)) if r.is_empty() || r == "." => {
            p.push(format!("{name}: must be a sub-folder (mods are added and removed in it), not a base folder"));
            false
        }
        Ok((_, r)) => match check_plain_relative(&r) {
            Err(e) => {
                p.push(format!("{name} \"{dir}\": the part after the placeholder {e}"));
                false
            }
            Ok(()) if path_parts(&r).iter().any(|part| HUB_FOLDER_NAMES.contains(&part.as_str())) => {
                p.push(format!("{name} \"{dir}\": lies in Recomp Hub's own data folder"));
                false
            }
            Ok(()) => true,
        },
    }
}

/// The relative part of a path template names the base folder itself (`""`, `.`, `./ .`):
/// Windows drops trailing dots and spaces, and `.` parts are the same folder.
fn is_base_folder(relative: &str) -> bool {
    relative.split('/').all(|part| part.trim_end_matches([' ', '.']).is_empty())
}

/// Extensions of a settings file Recomp Hub writes `key=value` lines into. Shell start-up files,
/// environment files (`.conf`) and desktop entries are refused: there a written line could run
/// a command.
const SETTINGS_FILE_EXTENSIONS: &[&str] = &["ini", "cfg"];

/// `paths.config` (or `paths.config_appimage`): a file below its base folder, with a plain
/// relative name, never in Recomp Hub's own data. When Recomp Hub writes into it (`written`), an
/// `.ini` or `.cfg` file.
fn check_settings_file(p: &mut Vec<String>, name: &str, file: &str, written: bool) {
    let Ok((_, relative)) = template::parse_path(file) else { return }; // reported with the other paths
    if is_base_folder(&relative) {
        p.push(format!("{name} \"{file}\": name the settings file, not a folder"));
        return;
    }
    // Parts as Windows opens them: trailing dots and spaces dropped, `.` parts skipped.
    let parts: Vec<&str> =
        relative.split('/').map(|s| s.trim_end_matches([' ', '.'])).filter(|s| !s.is_empty()).collect();
    if let Some((part, why)) = parts.iter().find_map(|part| windows_alias(part).map(|why| (part, why))) {
        p.push(format!("{name} \"{file}\": part \"{part}\" {why}"));
        return;
    }
    if parts.iter().any(|part| HUB_FOLDER_NAMES.contains(&fold_name(part).as_str())) {
        p.push(format!("{name} \"{file}\": lies in Recomp Hub's own data folder"));
        return;
    }
    let file_name = parts.last().copied().unwrap_or_default();
    let named = !file_name.starts_with('.') && SETTINGS_FILE_EXTENSIONS.contains(&extension(file_name).as_str());
    if written && !named {
        p.push(format!(
            "{name} \"{file}\": Recomp Hub writes settings into it, so it is an .ini or .cfg file (never a shell, environment or desktop file)"
        ));
    }
}

/// A mods folder starts from `{game_dir}` or `{data}`, or lies in `paths.portable_data`: the
/// game's own folders. A folder anywhere else (`{appdata}/...`, `{home}/...`) is refused.
fn check_mods_base(p: &mut Vec<String>, name: &str, dir: &str, paths: &Paths) {
    let Ok((base, _)) = template::parse_path(dir) else { return }; // reported with the other paths
    if matches!(base, Var::GameDir | Var::Data) {
        return;
    }
    // Compared as located paths ({data} cannot occur in `dir` here; its value is irrelevant).
    let in_portable = paths.portable_data.as_deref().is_some_and(|portable| {
        match (locate(dir, "{game_dir}/user"), locate(portable, "{game_dir}/user")) {
            (Some(inner), Some(outer)) => located_within(&inner, &outer),
            _ => false,
        }
    });
    if !in_portable {
        p.push(format!(
            "{name} \"{dir}\": must start with {{game_dir}} or {{data}} (or lie in paths.portable_data): the game's own folders"
        ));
    }
}

/// The mods folder and the kinds' folders never hold, or lie inside, player or game files that
/// are not mods: the mod manager lists, moves and removes what is in a kind's folder, and
/// clearing the cache deletes what is in it. Compared for each data folder `{data}` can be
/// (`paths.data` per system, `{game_dir}/user` when unset, and `paths.portable_data`), so
/// `{data}/x` and `{game_dir}/user/x` are the same folder. Folders named from different bases
/// (`{appdata}` and `{home}`) cannot be compared here; the mod manager checks again on disk.
fn check_mods_dir_neighbours(
    p: &mut Vec<String>,
    mods: &Mods,
    folders: &[(usize, Vec<String>)],
    field: &str,
    mods_dir: &str,
    paths: &Paths,
    launch: &Launch,
) {
    const DEFAULT_DATA: &str = "{game_dir}/user";
    let data_dirs = [
        paths.data.windows.as_deref().unwrap_or(DEFAULT_DATA),
        paths.data.linux.as_deref().unwrap_or(DEFAULT_DATA),
    ]
    .into_iter()
    .chain(paths.portable_data.as_deref());

    let mut found = Vec::new();
    for data in data_dirs {
        let Some(mods_at) = locate(mods_dir, data) else { continue };
        let kinds: Vec<(usize, (Var, Vec<String>))> = folders
            .iter()
            .map(|(i, parts)| {
                let mut all = mods_at.1.clone();
                all.extend(parts.iter().cloned());
                (*i, (mods_at.0.clone(), all))
            })
            .collect();

        // Player files and caches: never the mods folder, inside it, or around it.
        for (name, template) in [("paths.saves", &paths.saves), ("paths.cache", &paths.cache)] {
            let Some(other) = template.as_deref().and_then(|t| locate(t, data)) else { continue };
            if located_within(&other, &mods_at) || located_within(&mods_at, &other) {
                let what = if name == "paths.saves" { "the saves folder" } else { "the cache folder (clearing it deletes what is in it)" };
                found.push(format!(
                    "{field} \"{mods_dir}\" and {name} \"{}\": the mods folder may not be, contain or lie inside {what}",
                    template.as_deref().unwrap_or_default()
                ));
            }
        }
        // A data folder inside the mods folder would make all player files mods.
        for (name, template) in [
            ("paths.data.windows", &paths.data.windows),
            ("paths.data.linux", &paths.data.linux),
            ("paths.portable_data", &paths.portable_data),
        ] {
            let Some(other) = template.as_deref().and_then(|t| locate(t, data)) else { continue };
            if located_within(&other, &mods_at) {
                found.push(format!(
                    "{field} \"{mods_dir}\" holds {name} \"{}\": the data folder may not lie inside the mods folder",
                    template.as_deref().unwrap_or_default()
                ));
            }
        }
        // The game program (relative to {game_dir}) is never in the mods folder.
        for program in [&launch.windows, &launch.linux].into_iter().flatten().flat_map(|p| p.program.iter()) {
            let Some(at) = locate(program, data) else { continue };
            if located_within(&at, &mods_at) {
                found.push(format!("{field} \"{mods_dir}\" holds the game program \"{program}\""));
            }
        }
        // Files the game reads or writes itself are never inside a kind's folder (they would be
        // listed as mods), nor is the folder the game runs in.
        for (name, template) in [
            ("paths.config", &paths.config),
            ("paths.config_appimage", &paths.config_appimage),
            ("paths.logs", &paths.logs),
            ("launch.working_directory", &launch.working_directory),
        ] {
            let Some(other) = template.as_deref().and_then(|t| locate(t, data)) else { continue };
            for (i, kind_at) in &kinds {
                if located_within(&other, kind_at) {
                    found.push(format!(
                        "{name} \"{}\" lies inside mods.kinds[{i}].folder \"{}\" (it would be taken for a mod)",
                        template.as_deref().unwrap_or_default(),
                        mods.kinds[*i].folder
                    ));
                }
            }
        }
    }
    for problem in found {
        if !p.contains(&problem) {
            p.push(problem);
        }
    }
}

/// Most categories and rows of `[options]`, choices of a row, and longest text value.
const MAX_OPTION_CATEGORIES: usize = 16;
const MAX_OPTION_ROWS: usize = 64;
const MAX_ROW_CHOICES: usize = 32;
/// Most button rows of a category, and the longest label of one (it stands in a narrow column
/// beside the picture of the controller).
const MAX_BUTTON_ROWS: usize = 24;
const MAX_BUTTON_LABEL: usize = 40;
/// Most positions of a slider row (0 to 100 in steps of 1).
pub const MAX_SLIDER_POSITIONS: usize = 101;
/// Slider numbers stay within this, so every value is short and exact.
const MAX_SLIDER_MAGNITUDE: i64 = 1_000_000;
const MAX_TEXT_LENGTH: u32 = 64;
/// Most network choices, extra switches, VPN names and ranges, and port rules of `[online]`.
const MAX_NETWORK_CHOICES: usize = 16;
const MAX_ONLINE_EXTRAS: usize = 8;
const MAX_VPN_ENTRIES: usize = 32;
const MAX_PORT_RULES: usize = 16;
const MAX_PORTS_PER_RULE: usize = 32;

/// Ids of option categories and rows: 1-64 of `a-z 0-9 _`, starting with a letter or digit.
fn is_option_id(s: &str) -> bool {
    is_identifier(s) && !s.contains('-')
}

/// Punctuation a text value may never allow: it would end, comment or quote an INI line.
const TEXT_REFUSED_PUNCTUATION: &str = ";#[]=\"\\";

/// `allowed` of a text row or online name: space-separated classes from a fixed vocabulary,
/// `letters` (ASCII), `digits`, `space`, and single printable ASCII punctuation characters other
/// than `; # [ ] = " \`; at least one, none twice.
fn check_allowed(p: &mut Vec<String>, name: &str, allowed: &str) {
    if allowed.chars().any(char::is_control) {
        p.push(format!("{name}: no line breaks, tabs or control characters (separate classes with spaces)"));
        return;
    }
    let words: Vec<&str> = allowed.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        p.push(format!("{name}: give the allowed characters (letters, digits, space and/or punctuation such as _ - .)"));
    }
    let mut seen = HashSet::new();
    for word in words {
        let punctuation =
            word.len() == 1 && word.as_bytes()[0].is_ascii_punctuation() && !TEXT_REFUSED_PUNCTUATION.contains(word);
        if !matches!(word, "letters" | "digits" | "space") && !punctuation {
            p.push(format!(
                "{name}: \"{word}\" is not letters, digits, space or one punctuation character (not ; # [ ] = \" \\)"
            ));
        } else if !seen.insert(word) {
            p.push(format!("{name}: \"{word}\" is listed twice"));
        }
    }
}

/// `max_length` and `allowed` of a text value.
fn check_text_rule(p: &mut Vec<String>, at: &str, max_length: Option<u32>, allowed: Option<&str>) {
    match max_length {
        None => p.push(format!("{at}.max_length: give the longest text the game accepts (1-{MAX_TEXT_LENGTH})")),
        Some(n) if !(1..=MAX_TEXT_LENGTH).contains(&n) => p.push(format!("{at}.max_length: 1-{MAX_TEXT_LENGTH}")),
        Some(_) => {}
    }
    match allowed {
        None => p.push(format!("{at}.allowed: give the allowed characters (\"letters digits space _ - .\")")),
        Some(allowed) => check_allowed(p, &format!("{at}.allowed"), allowed),
    }
}

/// `[options]`: every rule of `docs/PHASE4_DESIGN.md`. Returns each written key with the row
/// that writes it (`[online]` may not write the same keys).
fn check_options(p: &mut Vec<String>, options: &Options, paths: &Paths) -> BTreeMap<String, String> {
    let mut owners: BTreeMap<String, (usize, String)> = BTreeMap::new();
    if paths.config.is_none() {
        p.push("options needs paths.config (the settings file it writes)".into());
    }
    if options.categories.is_empty() {
        p.push("options.categories: give at least one category".into());
    }
    if options.categories.len() > MAX_OPTION_CATEGORIES {
        p.push(format!("options.categories: at most {MAX_OPTION_CATEGORIES} categories"));
    }
    let total: usize = options.categories.iter().map(|c| c.rows.len()).sum();
    if total > MAX_OPTION_ROWS {
        p.push(format!("options: at most {MAX_OPTION_ROWS} rows in all categories together"));
    }
    check_pad_buttons(p, options);
    let mut category_ids = HashSet::new();
    let mut row_ids = HashSet::new();
    let mut row_number = 0;
    for (c, category) in options.categories.iter().enumerate() {
        let at = format!("options.categories[{c}]");
        if !is_option_id(&category.id) {
            p.push(format!("{at}.id \"{}\": use 1-64 lower-case letters, digits or '_'", category.id));
        } else if !category_ids.insert(category.id.as_str()) {
            p.push(format!("{at}.id \"{}\" is used twice", category.id));
        }
        check_text(p, &format!("{at}.label"), &category.label, 1, 60);
        check_text(p, &format!("{at}.help"), &category.help, 0, 300);
        if category.rows.is_empty() {
            p.push(format!("{at}.rows: give at least one row"));
        }
        if category.rows.iter().filter(|r| r.kind == RowKind::Button).count() > MAX_BUTTON_ROWS {
            p.push(format!("{at}.rows: at most {MAX_BUTTON_ROWS} button rows in a category"));
        }
        for (r, row) in category.rows.iter().enumerate() {
            let at = format!("{at}.rows[{r}]");
            row_number += 1;
            if !is_option_id(&row.id) {
                p.push(format!("{at}.id \"{}\": use 1-64 lower-case letters, digits or '_'", row.id));
            } else if !row_ids.insert(row.id.as_str()) {
                p.push(format!("{at}.id \"{}\" is used twice (row ids are unique across all categories)", row.id));
            }
            check_text(p, &format!("{at}.label"), &row.label, 1, 60);
            check_text(p, &format!("{at}.help"), &row.help, 0, 300);
            let keys = match row.kind {
                RowKind::Choice => check_choice_row(p, &at, row),
                RowKind::Text => check_text_row(p, &at, row),
                RowKind::Slider => check_slider_row(p, &at, row),
                RowKind::Button => check_button_row(p, &at, row, options),
            };
            // A key belongs to one row: two rows writing one key would fight.
            for key in keys {
                match owners.get(&key) {
                    Some((other, other_id)) if *other != row_number => {
                        p.push(format!("{at}: \"{key}\" is also written by row \"{other_id}\" (a key belongs to one row)"));
                    }
                    Some(_) => {}
                    None => {
                        owners.insert(key, (row_number, row.id.clone()));
                    }
                }
            }
        }
    }
    let all_rows: Vec<&OptionRow> = options.categories.iter().flat_map(|c| &c.rows).collect();
    for (c, category) in options.categories.iter().enumerate() {
        for (r, row) in category.rows.iter().enumerate() {
            if let Some(when) = &row.when {
                check_condition(p, &format!("options.categories[{c}].rows[{r}].when"), row, when, &all_rows);
            }
        }
    }
    owners.into_iter().map(|(key, (_, id))| (key, id)).collect()
}

/// A row's `when`: another choice or slider row without a `when` of its own, and some of its
/// choices (each once).
fn check_condition(p: &mut Vec<String>, at: &str, row: &OptionRow, when: &RowCondition, rows: &[&OptionRow]) {
    if when.row == row.id {
        p.push(format!("{at}.row: a row cannot depend on itself"));
        return;
    }
    let Some(other) = rows.iter().find(|r| r.id == when.row) else {
        p.push(format!("{at}.row \"{}\": no row has this id", when.row));
        return;
    };
    if matches!(other.kind, RowKind::Text | RowKind::Button) {
        p.push(format!("{at}.row \"{}\": give a choice or slider row", when.row));
        return;
    }
    if other.when.is_some() {
        p.push(format!("{at}.row \"{}\": that row has a when of its own (one level only)", when.row));
        return;
    }
    if when.choices.is_empty() {
        p.push(format!("{at}.choices: give at least one choice of row \"{}\"", when.row));
    }
    let mut seen = HashSet::new();
    for choice in &when.choices {
        let known = match other.kind {
            RowKind::Slider => parse_slider_number(choice).is_some_and(|n| other.slider_values().contains(&n)),
            _ => other.choices.iter().any(|c| &c.id == choice),
        };
        if !known {
            p.push(format!("{at}.choices: \"{choice}\" is not a choice of row \"{}\"", when.row));
        } else if !seen.insert(choice.as_str()) {
            p.push(format!("{at}.choices: \"{choice}\" is given twice"));
        }
    }
}

/// A choice row; returns the keys it writes.
fn check_choice_row(p: &mut Vec<String>, at: &str, row: &OptionRow) -> Vec<String> {
    if row.key.is_some() || row.max_length.is_some() || row.allowed.is_some() {
        p.push(format!("{at}: key, max_length and allowed are only used by kind = \"text\" rows"));
    }
    check_no_range(p, at, row);
    if !(2..=MAX_ROW_CHOICES).contains(&row.choices.len()) {
        p.push(format!("{at}.choices: give 2-{MAX_ROW_CHOICES} choices"));
    }
    let mut ids = HashSet::new();
    let mut labels = HashSet::new();
    for (k, choice) in row.choices.iter().enumerate() {
        let cat = format!("{at}.choices[{k}]");
        if !is_identifier(&choice.id) {
            p.push(format!("{cat}.id \"{}\": use 1-64 lower-case letters, digits, '-' or '_'", choice.id));
        } else if !ids.insert(choice.id.as_str()) {
            p.push(format!("{cat}.id \"{}\" is used twice in this row", choice.id));
        }
        check_text(p, &format!("{cat}.label"), &choice.label, 1, 60);
        if !choice.label.is_empty() && !labels.insert(choice.label.as_str()) {
            p.push(format!("{cat}.label \"{}\" is used twice in this row", choice.label));
        }
        if choice.set.is_empty() {
            p.push(format!("{cat}.set: give the section/key values this choice writes"));
        }
        check_config_values(p, &format!("{cat}.set"), &choice.set);
    }
    // Every choice sets the same keys, or "which choice is active" is undefined.
    let first_keys: Vec<&String> = row.choices.first().map(|c| c.set.keys().collect()).unwrap_or_default();
    let mut same_keys = true;
    for (k, choice) in row.choices.iter().enumerate().skip(1) {
        if !choice.set.keys().eq(first_keys.iter().copied()) {
            same_keys = false;
            p.push(format!("{at}.choices[{k}].set: every choice of a row sets the same keys (as choices[0] does)"));
        }
    }
    // No two choices set the same values (boolean words with the same meaning count as the same
    // value for a key whose values are all boolean words, as the reader compares them).
    if same_keys {
        let boolean: HashSet<&String> = first_keys
            .iter()
            .copied()
            .filter(|key| row.choices.iter().all(|c| c.set.get(*key).is_some_and(|v| classic_bool(v).is_some())))
            .collect();
        let normal: Vec<Vec<String>> = row
            .choices
            .iter()
            .map(|c| {
                c.set
                    .iter()
                    .map(|(key, value)| match classic_bool(value) {
                        Some(b) if boolean.contains(key) => b.to_string(),
                        _ => value.clone(),
                    })
                    .collect()
            })
            .collect();
        for a in 0..normal.len() {
            for b in a + 1..normal.len() {
                if normal[a] == normal[b] && !normal[a].is_empty() {
                    p.push(format!(
                        "{at}.choices[{a}] and choices[{b}] set the same values (which one is active would be undefined)"
                    ));
                }
            }
        }
    }
    if let Some(default) = &row.default
        && !row.choices.iter().any(|c| &c.id == default)
    {
        p.push(format!("{at}.default \"{default}\" names none of the row's choices"));
    }
    let mut keys: Vec<String> = row.choices.iter().flat_map(|c| c.set.keys().cloned()).collect();
    keys.sort();
    keys.dedup();
    keys.retain(|k| is_config_key(k));
    keys
}

/// A text row; returns the key it writes.
fn check_text_row(p: &mut Vec<String>, at: &str, row: &OptionRow) -> Vec<String> {
    if !row.choices.is_empty() {
        p.push(format!("{at}.choices: a text row has no choices"));
    }
    check_no_range(p, at, row);
    if row.default.is_some() {
        p.push(format!("{at}.default: a text row has no choices to reset to"));
    }
    check_text_rule(p, at, row.max_length, row.allowed.as_deref());
    match &row.key {
        None => {
            p.push(format!("{at}.key: a text row names the section/key it writes"));
            vec![]
        }
        Some(key) if !is_config_key(key) => {
            check_key(p, &format!("{at}.key"), key);
            vec![]
        }
        Some(key) => vec![key.clone()],
    }
}

/// min, max and step belong to slider rows.
fn check_no_range(p: &mut Vec<String>, at: &str, row: &OptionRow) {
    if row.min.is_some() || row.max.is_some() || row.step.is_some() {
        p.push(format!("{at}: min, max and step are only used by kind = \"slider\" rows"));
    }
}

/// A whole number as plain decimal digits: an optional `-`, no leading zeros, no `+`, no
/// spaces (`0`, `100`, `-5`), the only form a slider writes and recognises.
pub fn parse_slider_number(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let plain = !digits.is_empty() && digits.len() <= 7 && digits.bytes().all(|b| b.is_ascii_digit()) && (digits == "0" || !digits.starts_with('0'));
    if !plain || text == "-0" {
        return None;
    }
    text.parse().ok()
}

/// A slider row; returns the key it writes.
fn check_slider_row(p: &mut Vec<String>, at: &str, row: &OptionRow) -> Vec<String> {
    if !row.choices.is_empty() {
        p.push(format!("{at}.choices: a slider row has no choices (its positions come from min, max and step)"));
    }
    if row.max_length.is_some() || row.allowed.is_some() {
        p.push(format!("{at}: max_length and allowed are only used by kind = \"text\" rows"));
    }
    match (row.min, row.max, row.step) {
        (Some(min), Some(max), Some(step)) => {
            if min.abs() > MAX_SLIDER_MAGNITUDE || max.abs() > MAX_SLIDER_MAGNITUDE {
                p.push(format!("{at}: min and max stay within -{MAX_SLIDER_MAGNITUDE}..{MAX_SLIDER_MAGNITUDE}"));
            } else if min >= max {
                p.push(format!("{at}: min ({min}) must be below max ({max})"));
            } else if step < 1 {
                p.push(format!("{at}.step: give a whole number of at least 1"));
            } else if (max - min) % step != 0 {
                p.push(format!("{at}.step: max - min ({}) must be a multiple of step ({step})", max - min));
            } else if (max - min) / step >= MAX_SLIDER_POSITIONS as i64 {
                p.push(format!("{at}: at most {MAX_SLIDER_POSITIONS} positions (use a larger step)"));
            }
        }
        _ => p.push(format!("{at}: a slider row gives min, max and step (whole numbers)")),
    }
    if let Some(default) = &row.default {
        match parse_slider_number(default) {
            Some(n) if row.slider_values().contains(&n) => {}
            _ => p.push(format!("{at}.default \"{default}\": give one of the slider's positions as plain digits")),
        }
    }
    match &row.key {
        None => {
            p.push(format!("{at}.key: a slider row names the key it writes"));
            vec![]
        }
        Some(key) if !is_config_key(key) => {
            check_key(p, &format!("{at}.key"), key);
            vec![]
        }
        Some(key) => vec![key.clone()],
    }
}

/// `options.buttons`: known buttons, each with a value of its own (compared without case, as a
/// game may read it).
fn check_pad_buttons(p: &mut Vec<String>, options: &Options) {
    if options.buttons.is_empty() {
        return;
    }
    if !options.categories.iter().flat_map(|c| &c.rows).any(|r| r.kind == RowKind::Button) {
        p.push("options.buttons is only used by kind = \"button\" rows".into());
    }
    if options.buttons.len() < 2 {
        p.push("options.buttons: give at least two buttons".into());
    }
    let mut words: BTreeMap<String, &str> = BTreeMap::new();
    for (button, word) in &options.buttons {
        if !PAD_BUTTONS.contains(&button.as_str()) {
            p.push(format!("options.buttons: \"{button}\" is not a controller button ({})", PAD_BUTTONS.join(", ")));
        }
        check_word(p, &format!("options.buttons.{button}"), word);
        if let Some(other) = words.insert(word.to_ascii_lowercase(), button) {
            p.push(format!("options.buttons: \"{other}\" and \"{button}\" have the same value \"{word}\""));
        }
    }
}

/// A button row; returns the key it writes.
fn check_button_row(p: &mut Vec<String>, at: &str, row: &OptionRow, options: &Options) -> Vec<String> {
    if !row.choices.is_empty() {
        p.push(format!("{at}.choices: a button row has no choices (they are the controller's buttons)"));
    }
    if row.max_length.is_some() || row.allowed.is_some() {
        p.push(format!("{at}: max_length and allowed are only used by kind = \"text\" rows"));
    }
    check_no_range(p, at, row);
    if row.when.is_some() {
        p.push(format!("{at}.when: a button row always applies"));
    }
    if row.label.chars().count() > MAX_BUTTON_LABEL {
        p.push(format!("{at}.label: at most {MAX_BUTTON_LABEL} characters for a button row"));
    }
    match &row.default {
        None => p.push(format!("{at}.default: a button row names the button the game starts with")),
        Some(default) if !options.pad_buttons().iter().any(|(b, _)| b == default) => {
            p.push(format!("{at}.default \"{default}\" is not one of the game's controller buttons"));
        }
        Some(_) => {}
    }
    match &row.key {
        None => {
            p.push(format!("{at}.key: a button row names the key it writes"));
            vec![]
        }
        Some(key) if !is_config_key(key) => {
            check_key(p, &format!("{at}.key"), key);
            vec![]
        }
        Some(key) => vec![key.clone()],
    }
}

/// An IPv4 network in CIDR form: four decimal octets without leading zeros, `/`, a prefix
/// length 1-32 without leading zeros, and no address bits set beyond the prefix.
fn is_ipv4_cidr(text: &str) -> bool {
    let Some((address, prefix)) = text.split_once('/') else { return false };
    let decimal = |s: &str| !s.is_empty() && s.len() <= 3 && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
    if address.split('.').count() != 4 || !address.split('.').all(decimal) || !decimal(prefix) {
        return false;
    }
    let (Ok(address), Ok(prefix)) = (address.parse::<std::net::Ipv4Addr>(), prefix.parse::<u32>()) else { return false };
    if !(1..=32).contains(&prefix) {
        return false;
    }
    let mask = u32::MAX << (32 - prefix);
    u32::from(address) & !mask == 0
}

/// `[online]`: every rule of `docs/PHASE4_DESIGN.md`. `option_keys` are the keys `[options]`
/// rows write (key -> row id).
fn check_online(p: &mut Vec<String>, online: &Online, paths: &Paths, option_keys: &BTreeMap<String, String>) {
    if paths.config.is_none() {
        p.push("online needs paths.config (the settings file its keys are in)".into());
    }
    check_text(p, "online.label", &online.label, 1, 60);
    check_text(p, "online.description", &online.description, 0, 300);
    check_text(p, "online.note", &online.note, 0, 300);
    for (name, url) in [("online.guide_url", &online.guide_url), ("online.report_url", &online.report_url)] {
        if let Some(url) = url {
            check_url(p, name, url);
        }
    }
    // (field, key) of every key the page writes.
    let mut keys: Vec<(String, &str)> = Vec::new();
    check_key(p, "online.enabled_key", &online.enabled_key);
    keys.push(("online.enabled_key".into(), &online.enabled_key));
    check_on_off(p, "online", &online.on, &online.off);

    let mut network_ids = HashSet::new();
    let mut needs_firewall = false;
    if let Some(network) = &online.network {
        check_key(p, "online.network.key", &network.key);
        keys.push(("online.network.key".into(), &network.key));
        if !(2..=MAX_NETWORK_CHOICES).contains(&network.choices.len()) {
            p.push(format!("online.network.choices: give 2-{MAX_NETWORK_CHOICES} choices"));
        }
        let mut values = HashSet::new();
        let mut labels = HashSet::new();
        for (i, choice) in network.choices.iter().enumerate() {
            let at = format!("online.network.choices[{i}]");
            if !is_identifier(&choice.id) {
                p.push(format!("{at}.id \"{}\": use 1-64 lower-case letters, digits, '-' or '_'", choice.id));
            } else if !network_ids.insert(choice.id.as_str()) {
                p.push(format!("{at}.id \"{}\" is used twice", choice.id));
            }
            check_word(p, &format!("{at}.value"), &choice.value);
            if !choice.value.is_empty() && !values.insert(choice.value.as_str()) {
                p.push(format!("{at}.value \"{}\" is used twice", choice.value));
            }
            check_text(p, &format!("{at}.label"), &choice.label, 1, 60);
            if !choice.label.is_empty() && !labels.insert(choice.label.as_str()) {
                p.push(format!("{at}.label \"{}\" is used twice", choice.label));
            }
            check_text(p, &format!("{at}.help"), &choice.help, 0, 300);
            let mut seen = HashSet::new();
            for need in &choice.needs {
                if !seen.insert(*need) {
                    let name = format!("{need:?}").to_ascii_lowercase();
                    p.push(format!("{at}.needs: \"{name}\" is listed twice"));
                }
            }
            needs_firewall |= choice.needs.contains(&Need::Firewall);
        }
    }

    if let Some(address) = &online.address {
        check_key(p, "online.address.key", &address.key);
        keys.push(("online.address.key".into(), &address.key));
        check_word(p, "online.address.automatic", &address.automatic);
        if address.automatic.parse::<std::net::Ipv4Addr>().is_ok() {
            p.push(format!("online.address.automatic \"{}\": an address cannot mean \"automatic\"", address.automatic));
        }
        if address.vpn_names.len() > MAX_VPN_ENTRIES {
            p.push(format!("online.address.vpn_names: at most {MAX_VPN_ENTRIES}"));
        }
        let mut seen = HashSet::new();
        for name in &address.vpn_names {
            let shape = (1..=32).contains(&name.len())
                && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
            if !shape {
                p.push(format!("online.address.vpn_names \"{name}\": 1-32 lower-case letters, digits, '_' or '-'"));
            } else if !seen.insert(name.as_str()) {
                p.push(format!("online.address.vpn_names \"{name}\" is listed twice"));
            }
        }
        if address.vpn_ranges.len() > MAX_VPN_ENTRIES {
            p.push(format!("online.address.vpn_ranges: at most {MAX_VPN_ENTRIES}"));
        }
        let mut seen = HashSet::new();
        for range in &address.vpn_ranges {
            if !is_ipv4_cidr(range) {
                p.push(format!("online.address.vpn_ranges \"{range}\": an IPv4 network such as \"100.64.0.0/10\""));
            } else if !seen.insert(range.as_str()) {
                p.push(format!("online.address.vpn_ranges \"{range}\" is listed twice"));
            }
        }
    }

    if let Some(name) = &online.name {
        check_key(p, "online.name.key", &name.key);
        keys.push(("online.name.key".into(), &name.key));
        check_text_rule(p, "online.name", Some(name.max_length), Some(&name.allowed));
    }

    // Ports: firewall guidance only; Recomp Hub never opens them.
    if online.ports.len() > MAX_PORT_RULES {
        p.push(format!("online.ports: at most {MAX_PORT_RULES} rules"));
    }
    let mut seen = HashSet::new();
    for (i, rule) in online.ports.iter().enumerate() {
        let at = format!("online.ports[{i}]");
        if rule.ports.is_empty() || rule.ports.len() > MAX_PORTS_PER_RULE {
            p.push(format!("{at}.ports: give 1-{MAX_PORTS_PER_RULE} ports"));
        }
        for port in &rule.ports {
            if *port == 0 {
                p.push(format!("{at}.ports: ports are 1-65535"));
            } else if !seen.insert((rule.protocol, *port)) {
                let protocol = format!("{:?}", rule.protocol).to_ascii_lowercase();
                p.push(format!("{at}.ports: {protocol} {port} is listed twice"));
            }
        }
    }
    if needs_firewall && online.ports.is_empty() {
        p.push("online: a network choice needs \"firewall\", which shows [[online.ports]]: list them".into());
    }

    if online.extra.len() > MAX_ONLINE_EXTRAS {
        p.push(format!("online.extra: at most {MAX_ONLINE_EXTRAS} switches"));
    }
    for (i, extra) in online.extra.iter().enumerate() {
        let at = format!("online.extra[{i}]");
        check_key(p, &format!("{at}.key"), &extra.key);
        keys.push((format!("{at}.key"), &extra.key));
        check_text(p, &format!("{at}.label"), &extra.label, 1, 60);
        check_on_off(p, &at, &extra.on, &extra.off);
        if let Some(only_for) = &extra.only_for {
            if online.network.is_none() {
                p.push(format!("{at}.only_for needs [online.network] (the choice it names)"));
            } else if !network_ids.contains(only_for.as_str()) {
                p.push(format!("{at}.only_for \"{only_for}\" names no online.network choice"));
            }
        }
    }

    // Every key belongs to one control of the page, and not to an options row.
    let mut owners: BTreeMap<&str, &str> = BTreeMap::new();
    for (field, key) in &keys {
        if let Some(first) = owners.get(key) {
            p.push(format!("{field} \"{key}\" is used twice (also by {first})"));
        } else {
            owners.insert(key, field);
        }
        if let Some(row) = option_keys.get(*key) {
            p.push(format!("{field} \"{key}\" is also written by options row \"{row}\" (a key belongs to one control)"));
        }
    }
}

/// An `https://` address with a plain host name (no user name or password, which can make an
/// address look like another site's), an optional port 1-65535, and only printable ASCII (no
/// look-alike letters or direction overrides; a browser percent-encodes the rest anyway).
fn check_url(p: &mut Vec<String>, name: &str, url: &str) {
    let rest = url.strip_prefix("https://");
    let authority_ok = rest.is_some_and(|r| {
        let authority = r.split(['/', '?', '#', '\\']).next().unwrap_or("");
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        let host_ok = host.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b));
        let port_ok = port.is_none_or(|port| {
            !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|n| n > 0)
        });
        host_ok && port_ok && !r.contains('\\')
    });
    let plain = url.bytes().all(|b| b.is_ascii_graphic());
    if !authority_ok || !plain || url.len() > 2000 {
        p.push(format!("{name} \"{url}\": use an https:// web address"));
    }
}

/// The file name at the end of a component address, when the address is a GitHub release
/// download: `https://github.com/<owner>/<repository>/releases/download/<tag>/<file>`, plain
/// ASCII names without `..`, no query or fragment. The same hosts as updates (GitHub serves the
/// file and its redirects), so components add no new network rule.
pub fn component_file_name(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://github.com/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    let [owner, repository, "releases", "download", tag, file] = parts[..] else { return None };
    let name_ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 200
            && s != "."
            && s != ".."
            && !s.starts_with('.')
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
    };
    (name_ok(owner) && name_ok(repository) && name_ok(tag) && name_ok(file)).then_some(file)
}

/// `[[components]]`: ids, texts, pins, and folders that hold nothing else of the game's.
fn check_components(p: &mut Vec<String>, m: &Manifest) {
    if m.components.len() > MAX_COMPONENTS {
        p.push(format!("components: at most {MAX_COMPONENTS} components"));
    }
    let data = m.data_template().unwrap_or("{game_dir}/user");
    // Files Recomp Hub or the game must find in place: a component folder never holds them.
    let mut kept: Vec<(String, (Var, Vec<String>))> = Vec::new();
    for program in [&m.launch.windows, &m.launch.linux].into_iter().flatten() {
        for candidate in &program.program {
            kept.push((format!("the program {candidate}"), (Var::GameDir, path_parts(candidate))));
        }
    }
    for (what, path) in [("the data folder {data}", &Some("{data}".to_string())), ("paths.config", &m.paths.config), ("paths.mods", &m.paths.mods)] {
        if let Some(located) = path.as_deref().and_then(|t| locate(t, data)) {
            kept.push((what.to_string(), located));
        }
    }
    let mut ids = HashSet::new();
    let mut folders: Vec<(usize, (Var, Vec<String>))> = Vec::new();
    for (i, c) in m.components.iter().enumerate() {
        let at = format!("components[{i}]");
        if !is_option_id(&c.id) {
            p.push(format!("{at}.id \"{}\": use 1-64 lower-case letters, digits or '_'", c.id));
        } else if !ids.insert(c.id.as_str()) {
            p.push(format!("{at}.id \"{}\" is used twice", c.id));
        }
        check_text(p, &format!("{at}.label"), &c.label, 1, 60);
        check_text(p, &format!("{at}.description"), &c.description, 0, 500);
        if component_file_name(&c.url).is_none() {
            p.push(format!("{at}.url \"{}\": give a GitHub release download, https://github.com/<owner>/<repository>/releases/download/<tag>/<file>", c.url));
        }
        if !(1..=MAX_COMPONENT_BYTES).contains(&c.size) {
            p.push(format!("{at}.size: give the download's size in bytes (1-{MAX_COMPONENT_BYTES})"));
        }
        if !is_hex(&c.sha256, 64) {
            p.push(format!("{at}.sha256: give the download's SHA-256 as 64 hex digits"));
        }
        if let Err(e) = check_plain_relative(&c.license) {
            p.push(format!("{at}.license \"{}\": {e}", c.license));
        }
        let mut vendors = HashSet::new();
        for vendor in &c.gpu {
            if !GPU_VENDORS.contains(&vendor.as_str()) {
                p.push(format!("{at}.gpu \"{vendor}\": use {}", GPU_VENDORS.join(", ")));
            } else if !vendors.insert(vendor.as_str()) {
                p.push(format!("{at}.gpu: \"{vendor}\" is listed twice"));
            }
        }
        let name = format!("{at}.folder");
        match template::parse_path(&c.folder) {
            Err(e) => p.push(format!("{name}: {e}")),
            Ok((Var::GameDir | Var::Data, _)) if !check_mods_folder(p, &name, &c.folder) => {}
            Ok((Var::GameDir | Var::Data, _)) => match locate(&c.folder, data) {
                Some(here) => {
                    for (what, there) in &kept {
                        if located_within(there, &here) {
                            p.push(format!("{name} \"{}\": holds {what}; a component folder holds only the component", c.folder));
                        }
                    }
                    if let Some(other) = folders.iter().find(|(_, f)| located_within(f, &here) || located_within(&here, f)) {
                        p.push(format!("{name} \"{}\": overlaps components[{}].folder", c.folder, other.0));
                    }
                    folders.push((i, here));
                }
                None => p.push(format!("{name} \"{}\": cannot be placed", c.folder)),
            },
            Ok(_) => p.push(format!("{name} \"{}\": use a sub-folder of {{game_dir}} or {{data}}", c.folder)),
        }
    }
}

/// `[[prepare.steps]]`: instead of `prepare.args` and `prepare.done`, and of per-system program
/// arguments (which would replace every step's own).
fn check_prepare_steps(p: &mut Vec<String>, prepare: &Prepare, all_inputs: &[Input], inputs: &HashSet<&str>) {
    if !prepare.args.is_empty() || !prepare.done.is_empty() {
        p.push("prepare: with steps, give args and done in each step, not in [prepare]".into());
    }
    for (system, program) in [("windows", &prepare.windows), ("linux", &prepare.linux)] {
        if program.as_ref().is_some_and(|pr| pr.args.is_some()) {
            p.push(format!("prepare.{system}.args: with steps, give args in each step"));
        }
    }
    if prepare.steps.len() > MAX_PREPARE_STEPS {
        p.push(format!("prepare.steps: at most {MAX_PREPARE_STEPS} steps"));
    }
    let mut ids = HashSet::new();
    for (i, step) in prepare.steps.iter().enumerate() {
        let at = format!("prepare.steps[{i}]");
        if !is_option_id(&step.id) {
            p.push(format!("{at}.id \"{}\": use 1-64 lower-case letters, digits or '_'", step.id));
        } else if !ids.insert(step.id.as_str()) {
            p.push(format!("{at}.id \"{}\" is used twice", step.id));
        }
        check_text(p, &format!("{at}.label"), &step.label, 1, 200);
        check_args(p, &format!("{at}.args"), &step.args, inputs);
        if step.done.is_empty() {
            p.push(format!("{at}.done: list the files that exist once this step succeeded"));
        }
        for done in &step.done {
            check_path(p, &format!("{at}.done"), done);
        }
        if step.stamp.len() > MAX_STAMP_FILES {
            p.push(format!("{at}.stamp: at most {MAX_STAMP_FILES} files"));
        }
        let mut seen = HashSet::new();
        for stamp in &step.stamp {
            let name = format!("{at}.stamp");
            if !seen.insert(stamp.as_str()) {
                p.push(format!("{name}: \"{stamp}\" is listed twice"));
            }
            if let Some(id) = stamp.strip_prefix("{input:").and_then(|r| r.strip_suffix('}')) {
                match all_inputs.iter().find(|x| x.id == id) {
                    None => p.push(format!("{name}: {{input:{id}}} names no [[inputs]] entry")),
                    Some(x) if x.kinds != [InputKind::File] => {
                        p.push(format!("{name}: {{input:{id}}} may be a folder; only file inputs can be stamped"))
                    }
                    Some(_) => {}
                }
                continue;
            }
            match template::parse_path(stamp) {
                Err(e) => p.push(format!("{name}: {e}")),
                Ok((Var::GameDir | Var::Data, rest)) if !rest.is_empty() => {}
                Ok(_) => p.push(format!("{name}: \"{stamp}\": use {{input:<id>}} or a file under {{game_dir}} or {{data}}")),
            }
        }
    }
}

fn check_path(p: &mut Vec<String>, name: &str, value: &str) {
    if let Err(e) = template::parse_path(value) {
        p.push(format!("{name}: {e}"));
    }
}

fn check_args(p: &mut Vec<String>, name: &str, args: &[String], inputs: &HashSet<&str>) {
    for arg in args {
        if arg.contains(['\0', '\n', '\r']) {
            p.push(format!("{name}: \"{arg}\" contains control characters"));
        }
        match template::parse(arg) {
            Err(e) => p.push(format!("{name}: {e}")),
            Ok(pieces) => {
                for piece in pieces {
                    if let Piece::Var(Var::Input(id)) = piece
                        && !inputs.contains(id.as_str())
                    {
                        p.push(format!("{name}: {{input:{id}}} names no [[inputs]] entry"));
                    }
                }
            }
        }
    }
}

fn check_program(p: &mut Vec<String>, name: &str, program: &Program, system: &str, inputs: &HashSet<&str>) {
    if program.program.is_empty() {
        p.push(format!("{name}.program: list at least one file"));
    }
    for file in &program.program {
        if let Err(e) = template::check_relative(file) {
            p.push(format!("{name}.program \"{file}\" {e}"));
            continue;
        }
        if file.contains(['{', '}']) {
            p.push(format!("{name}.program \"{file}\": no placeholders in program names"));
        }
        let ext = extension(file);
        if SCRIPT_EXTENSIONS.contains(&ext.as_str()) {
            p.push(format!("{name}.program \"{file}\": scripts are not allowed, name the game's executable"));
        } else if system == "windows" && ext != "exe" {
            p.push(format!("{name}.program \"{file}\": a Windows program is an .exe"));
        } else if system == "linux" && ext == "exe" {
            p.push(format!("{name}.program \"{file}\": .exe is not a native Linux program"));
        }
    }
    if let Some(args) = &program.args {
        check_args(p, &format!("{name}.args"), args, inputs);
    }
}

#[cfg(test)]
mod tests;
