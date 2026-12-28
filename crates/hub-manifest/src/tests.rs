use super::*;

const GENERIC: &str = include_str!("../../../adapters/generic/recomp-hub.toml");

const MINIMAL: &str = r#"
schema = 1
[game]
id = "demo"
name = "Demo"
[launch.windows]
program = ["Demo.exe"]
[launch.linux]
program = ["demo"]
"#;

fn problems(text: &str) -> Vec<String> {
    match Manifest::parse(text) {
        Ok(_) => vec![],
        Err(Error::Invalid(p)) => p,
        Err(e) => vec![e.to_string()],
    }
}

fn with(extra: &str) -> String {
    format!("{MINIMAL}\n{extra}")
}

#[test]
fn shipped_manifests_are_valid() {
    Manifest::parse(TEST_GAME).unwrap();
    Manifest::parse(GENERIC).unwrap();
    Manifest::parse(MINIMAL).unwrap();
}

#[test]
fn launcher_name_is_optional_and_bounded() {
    assert_eq!(Manifest::parse(MINIMAL).unwrap().game.launcher_name, "");
    let named = MINIMAL.replace("name = \"Demo\"", "name = \"Demo\"\nlauncher_name = \"Demo Launcher\"");
    assert_eq!(Manifest::parse(&named).unwrap().game.launcher_name, "Demo Launcher");
    let long = MINIMAL.replace("name = \"Demo\"", &format!("name = \"Demo\"\nlauncher_name = \"{}\"", "x".repeat(61)));
    assert!(problems(&long).iter().any(|p| p.contains("game.launcher_name")));
}

#[test]
fn schema_is_required_and_versioned() {
    assert!(matches!(Manifest::parse(&MINIMAL.replace("schema = 1", "schema = 2")), Err(Error::NewerSchema { found: 2 })));
    assert!(!problems(&MINIMAL.replace("schema = 1", "")).is_empty());
}

#[test]
fn unknown_keys_are_rejected() {
    assert!(matches!(Manifest::parse(&with("[launch.commands]\nrun = \"rm -rf /\"")), Err(Error::Syntax(_))));
    assert!(matches!(Manifest::parse(&with("[mystery]\na = 1")), Err(Error::Syntax(_))));
}

#[test]
fn programs_must_be_plain_executables_in_the_game_folder() {
    let bad = [
        ("Setup.cmd", "script"),
        ("../other/Game.exe", "leaves"),
        ("C:/Windows/System32/cmd.exe", "drive"),
        ("/bin/sh", "absolute"),
        ("tool.ps1", "script"),
        ("{data}/Game.exe", "placeholder"),
        ("game", "Windows program is an .exe"),
    ];
    for (program, why) in bad {
        let text = MINIMAL.replace("program = [\"Demo.exe\"]", &format!("program = [{program:?}]"));
        assert!(!problems(&text).is_empty(), "{program} should be refused ({why})");
    }
    let linux_exe = MINIMAL.replace("program = [\"demo\"]", "program = [\"demo.exe\"]");
    assert!(!problems(&linux_exe).is_empty());
    let linux_sh = MINIMAL.replace("program = [\"demo\"]", "program = [\"run.sh\"]");
    assert!(!problems(&linux_sh).is_empty());
}

#[test]
fn arguments_only_use_known_placeholders() {
    assert!(problems(&with("[launch]\nargs = [\"{input:game}\"]")).iter().any(|p| p.contains("names no [[inputs]]")));
    assert!(!problems(&with("[launch]\nargs = [\"{shell}\"]")).is_empty());
    assert!(problems(&with("[launch]\nargs = [\"--fullscreen\", \"{game_dir}\"]")).is_empty());
}

#[test]
fn dangerous_environment_is_refused() {
    for key in ["PATH", "LD_PRELOAD", "DYLD_INSERT_LIBRARIES", "lower", "COMSPEC"] {
        let text = with(&format!("[launch]\nenv = {{ {key} = \"x\" }}"));
        assert!(!problems(&text).is_empty(), "{key}");
    }
    assert!(problems(&with("[launch]\nenv = { GAME_MODE = \"hub\" }")).is_empty());
}

#[test]
fn paths_cannot_escape() {
    for path in ["../saves", "{data}/../..", "/home/x", "C:\\\\x", "{data}/{home}"] {
        let text = with(&format!("[paths]\nsaves = {path:?}"));
        assert!(!problems(&text).is_empty(), "{path}");
    }
    assert!(!problems(&with("[paths]\ndata.windows = \"{data}/x\"")).is_empty());
}

#[test]
fn links_must_be_https() {
    for url in ["http://example.com", "javascript:alert(1)", "file:///C:/", "https://", "https://user@evil.com", "https://a b"] {
        let text = with(&format!("[[links]]\nlabel = \"x\"\nurl = {url:?}"));
        assert!(!problems(&text).is_empty(), "{url}");
    }
    assert!(problems(&with("[support]\nurl = \"https://ko-fi.com/example\"")).is_empty());
}

/// Labels a manifest leaves out are the named defaults, which the app translates.
#[test]
fn left_out_labels_are_the_named_defaults() {
    let m = Manifest::parse(&with("[support]\nurl = \"https://ko-fi.com/example\"")).unwrap();
    assert_eq!(m.support.unwrap().label, DEFAULT_SUPPORT_LABEL);
    let m = Manifest::parse(&with("[paths]\nconfig = \"g.ini\"\n[safe_mode]\nconfig = { \"mods/on\" = \"false\" }")).unwrap();
    assert_eq!(m.safe_mode.unwrap().label, DEFAULT_SAFE_MODE_LABEL);
}

#[test]
fn features_must_be_backed_by_data() {
    assert!(!problems(&with("[features]\nmods = true")).is_empty());
    assert!(!problems(&with("[features]\nupdates = true")).is_empty());
    assert!(!problems(&with("[features]\nfirst_time_setup = true")).is_empty());
}

#[test]
fn inputs_are_checked() {
    let input = "[[inputs]]\nid = \"game\"\nlabel = \"Disc\"\nkinds = [\"file\"]\nextensions = [\"iso\"]\n";
    assert!(problems(&with(input)).is_empty());
    assert!(!problems(&with(&input.replace("[\"iso\"]", "[\".ISO\"]"))).is_empty());
    assert!(!problems(&with(&format!("{input}[[inputs.known]]\nname = \"x\"\ncrc32 = \"xyz\""))).is_empty());
    assert!(!problems(&with(&format!("{input}[[inputs]]\nid = \"game\"\nlabel = \"Again\"\nkinds = [\"folder\"]"))).is_empty());
    assert!(!problems(&with(&input.replace("kinds = [\"file\"]", "kinds = [\"folder\"]\nfolder_requires = [\"../x\"]"))).is_empty());
}

#[test]
fn theme_colors() {
    assert!(!problems(&with("[theme]\naccent = \"red\"")).is_empty());
    assert_eq!(parse_color("#25394F"), Some((0x25, 0x39, 0x4F)));
}

#[test]
fn prepared_artwork_stays_in_the_games_folders() {
    let ok = with("[artwork.prepared]\nbackground = \"{data}/launcher/bg.png\"\nlogo = \"{game_dir}/user/logo.svg\"");
    assert_eq!(problems(&ok), Vec::<String>::new());
    let m = Manifest::parse(&ok).unwrap();
    assert_eq!(m.artwork.prepared.background.as_deref(), Some("{data}/launcher/bg.png"));
    for bad in [
        "background = \"{home}/bg.png\"",            // not a folder of the game
        "background = \"{appdata}/x.png\"",          // not a folder of the game
        "background = \"{data}/../../x.png\"",       // escapes
        "background = \"{data}\"",                   // a folder, not a picture
        "logo = \"{data}/launcher/logo.exe\"",       // not a picture
        "icon = \"C:/art/icon.png\"",                // absolute paths are refused
        "music = \"{data}/a.ogg\"",                  // unknown key
    ] {
        assert!(!problems(&with(&format!("[artwork.prepared]\n{bad}"))).is_empty(), "{bad}");
    }
}

#[test]
fn moving_backgrounds_are_frame_folders_in_the_games_folders() {
    let ok = with("[artwork.prepared]\nbackground_frames = \"{data}/launcher/frames\"\nbackground_fps = 12");
    assert_eq!(problems(&ok), Vec::<String>::new());
    let m = Manifest::parse(&ok).unwrap();
    assert_eq!(m.artwork.prepared.background_frames.as_deref(), Some("{data}/launcher/frames"));
    assert_eq!(m.artwork.prepared.background_fps, Some(12));
    assert_eq!(problems(&with("[artwork.prepared]\nbackground_frames = \"{game_dir}/user/bg\"")), Vec::<String>::new());
    for bad in [
        "background_frames = \"{home}/frames\"",             // not a folder of the game
        "background_frames = \"{data}/../frames\"",          // escapes
        "background_frames = \"{data}\"",                    // the whole data folder
        "background_frames = \"{game_dir}\"",                // the whole game folder
        "background_frames = \"C:/frames\"",                 // absolute
        "background_fps = 8",                                // fps without frames
        "background_frames = \"{data}/f\"\nbackground_fps = 0",
        "background_frames = \"{data}/f\"\nbackground_fps = 31",
    ] {
        assert!(!problems(&with(&format!("[artwork.prepared]\n{bad}"))).is_empty(), "{bad}");
    }
}

#[test]
fn prepared_sounds_are_wav_files_in_the_games_folders() {
    assert!(!Manifest::parse(&with("")).unwrap().sounds.prepared.any());
    let ok = with("[sounds.prepared]\nnavigate = \"{data}/launcher/move.wav\"\nstart = \"{game_dir}/user/Start.WAV\"");
    assert_eq!(problems(&ok), Vec::<String>::new());
    let m = Manifest::parse(&ok).unwrap();
    assert!(m.sounds.prepared.any());
    assert_eq!(m.sounds.prepared.all()[0], ("navigate", Some("{data}/launcher/move.wav")));
    assert_eq!(m.sounds.prepared.all()[1], ("confirm", None));
    for bad in [
        "navigate = \"{home}/move.wav\"",           // not a folder of the game
        "confirm = \"{appdata}/ok.wav\"",           // not a folder of the game
        "back = \"{data}/../../back.wav\"",         // escapes
        "back = \"{data}\"",                        // a folder, not a file
        "start = \"{data}/start.ogg\"",             // only WAV is read
        "start = \"{data}/start.exe\"",             // not a sound
        "start = \"C:/sounds/start.wav\"",          // absolute paths are refused
        "music = \"{data}/a.wav\"",                 // unknown key
    ] {
        assert!(!problems(&with(&format!("[sounds.prepared]\n{bad}"))).is_empty(), "{bad}");
    }
    // Sounds ship only as files the game makes: no release sounds.
    assert!(!problems(&with("[sounds]\nnavigate = \"sounds/move.wav\"")).is_empty());
}

#[test]
fn update_rules() {
    let base = "[updates]\nprovider = \"github\"\nrepository = \"o/n\"\n";
    assert!(problems(&with(&format!("{base}assets.windows = [\"G-windows.zip\"]\nassets.linux = [\"G.AppImage\", \"G.tar.xz\"]"))).is_empty());
    assert!(!problems(&with(base)).is_empty(), "assets required");
    for bad in ["../x.zip", "C:x.zip", "setup.bat", "a/b.zip", ".hidden.zip"] {
        assert!(!problems(&with(&format!("{base}assets.windows = [{bad:?}]"))).is_empty(), "{bad}");
    }
    assert!(!problems(&with(&format!("{base}assets.linux = [\"install.sh\"]"))).is_empty());
    assert!(!problems(&with(&format!("{base}assets.linux = [\"G.tar.xz\"]\npreserve = [\"../saves\"]"))).is_empty());
    assert!(!problems(&with(&format!("{base}assets.linux = [\"G.tar.xz\"]\nsigning_key = \"nope\""))).is_empty());
    assert!(problems(&with(&format!(
        "{base}assets.linux = [\"G.tar.xz\"]\nsigning_key = \"RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3\""
    )))
    .is_empty());
    assert!(!problems(&with(&format!("{base}assets.linux = [\"G.tar.xz\"]\nchannels = [\"nightly\"]"))).is_empty());
}

#[test]
fn safe_mode_shaders_diagnostics() {
    assert!(!problems(&with("[safe_mode]\nlabel = \"Safe\"")).is_empty(), "safe mode must change something");
    assert!(!problems(&with("[safe_mode]\nconfig = { \"mods/on\" = \"false\" }")).is_empty(), "needs paths.config");
    assert!(problems(&with("[paths]\nconfig = \"g.ini\"\n[safe_mode]\nconfig = { \"mods/on\" = \"false\" }")).is_empty());
    assert!(!problems(&with("[safe_mode]\nenv = { LD_PRELOAD = \"x\" }")).is_empty());
    assert!(!problems(&with("[paths]\nconfig = \"g.ini\"\n[safe_mode]\nconfig = { \"mods/on\" = \"false ; x\" }")).is_empty());

    assert!(problems(&with("[shaders]\ncache = \"{data}/cache/shaders\"")).is_empty());
    for root in ["{data}", "{game_dir}", "{appdata}/", "."] {
        assert!(!problems(&with(&format!("[shaders]\ncache = {root:?}"))).is_empty(), "{root}");
    }
    assert!(!problems(&with("[paths]\ncache = \"{data}\"")).is_empty());
    assert!(!problems(&with("[features]\nshader_preparation = true\n[shaders]\ncache = \"{data}/s\"")).is_empty());

    assert!(!problems(&with("[diagnostics]\nissues_url = \"http://x\"")).is_empty());
    assert!(problems(&with("[diagnostics]\nissues_url = \"https://x.org/issues\"\ncrash_reports = \"{data}/crashes\"")).is_empty());
}

/// `[diagnostics] redact`: game-specific secrets hidden in reports, as linear-time regexes.
#[test]
fn diagnostics_redact_patterns() {
    let text = with("[diagnostics]\nredact = ['\\b[0-9A-Z]{4}-[0-9A-Z]{4}\\b', '(?i)code=\\S+']");
    let manifest = Manifest::parse(&text).unwrap();
    let diag = manifest.diagnostics.as_ref().unwrap();
    assert_eq!(diag.redact.len(), 2);
    let compiled = diag.redact_patterns();
    assert_eq!(compiled.len(), 2);
    assert!(compiled[0].is_match("friend 4K7M-Q2XD joined"));
    assert!(compiled[1].is_match("CODE=abc"));
    // No [diagnostics] or no redact: nothing to hide.
    assert!(Manifest::parse(MINIMAL).unwrap().diagnostics.is_none());
    assert!(Manifest::parse(&with("[diagnostics]\nlogs = []")).unwrap().diagnostics.unwrap().redact.is_empty());

    // Limits: 16 patterns of 200 characters are fine, one more of either is not.
    let list = |n: usize, pattern: &str| format!("[diagnostics]\nredact = [{}]", vec![format!("'{pattern}'"); n].join(", "));
    assert!(problems(&with(&list(MAX_REDACT_PATTERNS, "abc"))).is_empty());
    assert!(!problems(&with(&list(MAX_REDACT_PATTERNS + 1, "abc"))).is_empty());
    let long = "é".repeat(MAX_REDACT_PATTERN_CHARS);
    assert!(problems(&with(&list(1, &long))).is_empty(), "characters are counted, not bytes");
    assert!(!problems(&with(&list(1, &format!("{long}x")))).is_empty());

    for bad in [
        "(",                 // invalid syntax
        "[z-a]",             // invalid range
        "",                  // empty
        "x*",                // matches the empty text: would garble every gap
        "(?m)^",             // likewise
        "\\w{1000}{1000}",   // over the size limit
        "\\pL{200}\\pL{200}", // likewise (large Unicode classes)
        "(a)\\1",            // backreferences do not exist in linear-time regexes
    ] {
        let found = problems(&with(&list(1, bad)));
        assert!(found.iter().any(|p| p.starts_with("diagnostics.redact")), "{bad:?}: {found:?}");
    }
    assert!(compile_redact_pattern("(").is_err());
    assert!(compile_redact_pattern("ab+").is_ok());
    // Even a manifest that skipped validation never yields more than the allowed number.
    let many = Diagnostics { redact: vec!["abc".into(); 1000], ..Default::default() };
    assert_eq!(many.redact_patterns().len(), MAX_REDACT_PATTERNS);

    // The test game shows the form.
    let test = Manifest::parse(TEST_GAME).unwrap();
    let patterns = test.diagnostics.as_ref().unwrap().redact_patterns();
    assert_eq!(patterns.len(), 1);
    assert_eq!(patterns[0].replace_all("code TG-AB12-CD34.", "[redacted]"), "code [redacted].");
}

/// `[diagnostics] logs`: each entry can bring up to 20 files of 1 MiB into the diagnostic ZIP,
/// so a hostile manifest could make it huge and slow to redact; the list is bounded.
#[test]
fn diagnostics_logs_are_bounded() {
    let list = |n: usize| {
        format!("[diagnostics]\nlogs = [{}]", (0..n).map(|i| format!("\"{{data}}/logs{i}\"")).collect::<Vec<_>>().join(", "))
    };
    assert!(problems(&with(&list(MAX_DIAGNOSTIC_LOGS))).is_empty());
    let found = problems(&with(&list(MAX_DIAGNOSTIC_LOGS + 1)));
    assert!(found.iter().any(|p| p.starts_with("diagnostics.logs")), "{found:?}");
}

#[test]
fn archive_names() {
    assert!(is_archive_name("Game-WINDOWS.ZIP"));
    assert!(is_archive_name("g.tar.xz"));
    assert!(!is_archive_name("g.AppImage"));
}

// ---- [mods] (docs/PHASE3_DESIGN.md "Validation") ----

const TEST_GAME: &str = include_str!("../../../examples/test-game/recomp-hub.toml");

const MOD_PATHS: &str = "[paths]\nconfig = \"{game_dir}/g.ini\"\nmods = \"{game_dir}/mods\"\n";

/// A valid `[mods]` with one ini kind; `kind` is appended to the kind's table.
fn mod_kind(kind: &str) -> String {
    with(&format!(
        "{MOD_PATHS}[mods]\nlog_prefix = \"[mods] \"\n[[mods.kinds]]\nid = \"files\"\nlabel = \"File mods\"\n{kind}\n"
    ))
}

const FILES_KIND: &str = "folder = \"files\"\nentries = [\"folder\", \"zip\"]\ntoggle = \"ini\"\nini = { file = \"mods.ini\", key = \"enabled\", on = \"true\", off = \"false\" }";
const TEXTURES_KIND: &str =
    "folder = \"textures\"\nentries = [\"folder\", \"file\"]\nextensions = [\".dds\"]\norder = \"none\"\ntoggle = \"move\"";

fn ok(text: &str) {
    let found = problems(text);
    assert!(found.is_empty(), "expected valid, got {found:?}\n{text}");
}

fn refused(text: &str, needle: &str) {
    let found = problems(text);
    assert!(found.iter().any(|p| p.contains(needle)), "expected a problem containing {needle:?}, got {found:?}\n{text}");
}

#[test]
fn shipped_mod_sections_match_the_games() {
    let test = Manifest::parse(TEST_GAME).unwrap();
    assert!(test.features.mods);
    assert_eq!(test.paths.mods.as_deref(), Some("{data}/mods"));
    let kind = &test.mods.as_ref().unwrap().kinds[0];
    assert_eq!((kind.folder.as_str(), kind.toggle, kind.switch.as_deref()), ("files", Toggle::Ini, Some("mods/file_mods")));
    assert_eq!(test.paths.logs.as_deref(), Some("{data}/logs"));
}

#[test]
fn mod_defaults() {
    let m = Manifest::parse(&mod_kind("folder = \"files\"\nentries = [\"folder\"]")).unwrap();
    let kind = &m.mods.unwrap().kinds[0];
    assert_eq!((kind.order, kind.conflicts, kind.toggle), (ModOrder::Alphabetical, false, Toggle::None));
    assert!(kind.extensions.is_empty() && kind.skip.is_empty() && kind.description.is_empty() && kind.switch.is_none());
    // entries is required; unknown keys are refused (no field can run a command).
    assert!(matches!(Manifest::parse(&mod_kind("folder = \"files\"")), Err(Error::Syntax(_))));
    assert!(matches!(Manifest::parse(&mod_kind(&format!("{FILES_KIND}\ninstall = \"setup.exe\""))), Err(Error::Syntax(_))));
    assert!(matches!(Manifest::parse(&mod_kind(&format!("{FILES_KIND}\nurl = \"https://x.org/m.zip\""))), Err(Error::Syntax(_))));
    assert!(matches!(Manifest::parse(&mod_kind("folder = \"files\"\nentries = [\"script\"]")), Err(Error::Syntax(_))));
    assert!(matches!(Manifest::parse(&mod_kind(&format!("{FILES_KIND}\norder = \"random\""))), Err(Error::Syntax(_))));
}

#[test]
fn feature_mods_needs_paths_and_kinds() {
    ok(&mod_kind(FILES_KIND));
    ok(&format!("{}\n[features]\nmods = true", mod_kind(FILES_KIND)));
    refused(&with("[features]\nmods = true\n[paths]\nmods = \"{game_dir}/mods\""), "at least one [[mods.kinds]]");
    refused(&with("[features]\nmods = true\n[paths]\nmods = \"{game_dir}/mods\"\n[mods]\nlog_prefix = \"x\""), "at least one");
    refused(&with("[features]\nmods = true"), "features.mods needs paths.mods");
    // A [mods] section without features.mods is allowed and validated, but not offered.
    ok(&with("[mods]\nlog_prefix = \"[mods] \""));
    refused(&mod_kind("folder = \"../x\"\nentries = [\"folder\"]"), "folder");
    // Kinds need paths.mods, which is a sub-folder (mods are added and removed in it).
    refused(&mod_kind(FILES_KIND).replace("mods = \"{game_dir}/mods\"\n", ""), "[mods] needs paths.mods");
    refused(&mod_kind(FILES_KIND).replace("{game_dir}/mods", "{game_dir}"), "paths.mods: must be a sub-folder");
    refused(&mod_kind(FILES_KIND).replace("{game_dir}/mods", "{data}"), "paths.mods: must be a sub-folder");
}

#[test]
fn mod_kind_ids_and_text() {
    for bad in ["Files", "", "a b", "-x", "files!"] {
        refused(&mod_kind(FILES_KIND).replace("id = \"files\"", &format!("id = {bad:?}")), ".id");
    }
    let two = format!("{}[[mods.kinds]]\nid = \"files\"\nlabel = \"Again\"\n{TEXTURES_KIND}\n", mod_kind(FILES_KIND));
    refused(&two, "used twice");
    ok(&two.replace("id = \"files\"\nlabel = \"Again\"", "id = \"textures\"\nlabel = \"Again\""));
    refused(&mod_kind(FILES_KIND).replace("label = \"File mods\"", "label = \"\""), "label: missing");
    refused(&mod_kind(&format!("{FILES_KIND}\ndescription = \"a\\u0007b\"")), "control characters");
    refused(&mod_kind(FILES_KIND).replace("log_prefix = \"[mods] \"", "log_prefix = \"a\\nb\""), "mods.log_prefix");
    refused(&mod_kind(FILES_KIND).replace("log_prefix = \"[mods] \"", "log_prefix = \"\""), "mods.log_prefix");
}

#[test]
fn mod_folders_are_plain_relative_paths() {
    for good in ["files", "a/b", "my mods", "Files-2"] {
        ok(&mod_kind(&FILES_KIND.replace("folder = \"files\"", &format!("folder = {good:?}"))));
    }
    for bad in [
        "", "..", "../x", "a/../b", "/abs", "C:/x", "C:x", "a\\b", "{data}/x", "{game_dir}", "a//b", "a/", ".", "./a", "a/.",
        "x.", "x ", " x", "a\u{1}b",
    ] {
        refused(&mod_kind(&FILES_KIND.replace("folder = \"files\"", &format!("folder = {bad:?}"))), "folder");
    }
}

#[test]
fn mod_folders_do_not_overlap() {
    let two = |a: &str, b: &str| {
        format!(
            "{}[[mods.kinds]]\nid = \"textures\"\nlabel = \"T\"\n{}\n",
            mod_kind(&FILES_KIND.replace("folder = \"files\"", &format!("folder = {a:?}"))),
            TEXTURES_KIND.replace("folder = \"textures\"", &format!("folder = {b:?}"))
        )
    };
    ok(&two("files", "textures"));
    ok(&two("files", "files2"));
    ok(&two("a/files", "a/textures"));
    refused(&two("files", "files"), "may not be or contain");
    refused(&two("files", "FILES"), "may not be or contain");
    refused(&two("files", "files/textures"), "may not be or contain");
    refused(&two("a/b/c", "a"), "may not be or contain");
}

#[test]
fn mod_ini_toggle() {
    let ini = |file: &str, key: &str, on: &str, off: &str| {
        mod_kind(&format!(
            "folder = \"files\"\nentries = [\"folder\"]\ntoggle = \"ini\"\nini = {{ file = {file:?}, key = {key:?}, on = {on:?}, off = {off:?} }}"
        ))
    };
    ok(&ini("mods.ini", "enabled", "true", "false"));
    ok(&ini("state/Mods.INI", "is enabled", "1", "0"));
    // file: plain relative path below paths.mods, an .ini file, not inside a kind's folder.
    for bad in ["../mods.ini", "/mods.ini", "C:/m.ini", "{data}/mods.ini", "a\\m.ini", "mods.txt", "mods", ".ini", "a//m.ini"] {
        refused(&ini(bad, "enabled", "true", "false"), "ini.file");
    }
    refused(&ini("files/mods.ini", "enabled", "true", "false"), "lies inside");
    refused(&ini("FILES/x/mods.ini", "enabled", "true", "false"), "lies inside");
    ok(&ini("files.ini", "enabled", "true", "false"));
    // key / on / off: survive the game's line parser.
    for bad in ["", "a=b", "[x", "x]", "a;b", "a#b", "a\nb", " x", "x ", "a\tb"] {
        refused(&ini("mods.ini", bad, "true", "false"), "ini.key");
        refused(&ini("mods.ini", "enabled", bad, "false"), "ini.on");
        refused(&ini("mods.ini", "enabled", "true", bad), "ini.off");
    }
    refused(&ini("mods.ini", "enabled", "true", "TRUE"), "must differ");
    refused(&ini("mods.ini", "enabled", "on", "on"), "must differ");
    // toggle = "ini" needs ini; ini needs toggle = "ini".
    refused(&mod_kind("folder = \"files\"\nentries = [\"folder\"]\ntoggle = \"ini\""), "needs ini");
    let stray = "ini = { file = \"mods.ini\", key = \"enabled\", on = \"true\", off = \"false\" }";
    refused(&mod_kind(&format!("folder = \"files\"\nentries = [\"folder\"]\ntoggle = \"move\"\n{stray}")), "only used with toggle");
    refused(&mod_kind(&format!("folder = \"files\"\nentries = [\"folder\"]\n{stray}")), "only used with toggle");
}

#[test]
fn mod_switch() {
    ok(&mod_kind(&format!("{FILES_KIND}\nswitch = \"mods/file_mods\"")));
    for bad in ["file_mods", "mods/", "/x", "a/b/c", "mods/file mods", "mods/x=y", ""] {
        refused(&mod_kind(&format!("{FILES_KIND}\nswitch = {bad:?}")), "switch");
    }
    refused(
        &mod_kind(&format!("{FILES_KIND}\nswitch = \"mods/file_mods\"")).replace("config = \"{game_dir}/g.ini\"\n", ""),
        "switch needs paths.config",
    );
}

#[test]
fn mod_extensions() {
    let file_kind = |exts: &str| mod_kind(&format!("folder = \"t\"\nentries = [\"file\"]\nextensions = {exts}\ntoggle = \"move\""));
    ok(&file_kind("[\".dds\"]"));
    ok(&file_kind("[\".dds\", \".png\", \".tar.gz\", \".x1\"]"));
    refused(&file_kind("[]"), "list the extensions");
    for bad in ["dds", ".", ".DDS", ".d-s", ".abcdefghijklmnop", "..dds", ".dds.", ".a..b", ".d s"] {
        refused(&file_kind(&format!("[{bad:?}]")), "extensions");
    }
    for exe in [
        ".exe", ".dll", ".so", ".sh", ".bat", ".cmd", ".ps1", ".com", ".scr", ".msi", ".appimage", ".py", ".js", ".vbs", ".lnk",
        ".desktop", ".tar.exe",
    ] {
        refused(&file_kind(&format!("[{exe:?}]")), "never installed as mods");
    }
    refused(&file_kind("[\".dds\", \".dds\"]"), "listed twice");
    // Extensions without "file" entries are unused; ".zip" is already a zip mod.
    refused(&mod_kind("folder = \"t\"\nentries = [\"folder\"]\nextensions = [\".dds\"]"), "only used when entries");
    refused(&mod_kind("folder = \"t\"\nentries = [\"zip\", \"file\"]\nextensions = [\".zip\"]"), "already a zip mod");
    ok(&mod_kind("folder = \"t\"\nentries = [\"file\"]\nextensions = [\".zip\"]"));
}

#[test]
fn mod_entries_order_conflicts_skip() {
    refused(&mod_kind("folder = \"files\"\nentries = []"), "entries");
    refused(&mod_kind("folder = \"files\"\nentries = [\"folder\", \"zip\", \"folder\"]"), "\"folder\" is listed twice");
    ok(&mod_kind("folder = \"files\"\nentries = [\"zip\"]"));
    // Conflicts need an order (who wins) and folder mods (zips are matched by the game).
    ok(&mod_kind(&format!("{FILES_KIND}\nconflicts = true")));
    refused(&mod_kind(&format!("{FILES_KIND}\nconflicts = true\norder = \"none\"")), "conflicts needs order");
    refused(&mod_kind("folder = \"files\"\nentries = [\"zip\"]\nconflicts = true"), "conflicts needs entries");
    ok(&mod_kind(&format!("{FILES_KIND}\norder = \"none\"")));
    // skip: plain names.
    ok(&mod_kind(&format!("{FILES_KIND}\nskip = [\"cache\", \"README.txt\", \".git\"]")));
    for bad in ["", "a/b", "a\\b", "C:", ".", "..", "a\u{7}"] {
        refused(&mod_kind(&format!("{FILES_KIND}\nskip = [{bad:?}]")), "skip");
    }
}

#[test]
fn many_mod_kinds_are_refused() {
    let mut text = with(&format!("{MOD_PATHS}[mods]\n"));
    for i in 0..17 {
        text.push_str(&format!("[[mods.kinds]]\nid = \"k{i}\"\nlabel = \"K\"\nfolder = \"k{i}\"\nentries = [\"folder\"]\n"));
    }
    refused(&text, "at most 16 kinds");
}

// --- A hostile manifest: the mod manager must stay in the mods folder and never take player or
// --- game files for mods.

/// One `toggle = "ini"` kind in folder `files`, with `paths` as the whole `[paths]` table.
fn mods_with_paths(paths: &str) -> String {
    with(&format!("[paths]\n{paths}\n[mods]\n[[mods.kinds]]\nid = \"files\"\nlabel = \"File mods\"\n{FILES_KIND}\n"))
}

#[test]
fn mods_folder_cannot_be_a_base_folder_in_disguise() {
    ok(&mods_with_paths("mods = \"{game_dir}/mods\""));
    ok(&mods_with_paths("mods = \"{data}/my mods\""));
    ok(&mods_with_paths("mods = \"{game_dir}\\\\mods\""));
    // "." parts, and parts Windows trims to nothing or to another name ("mods " is "mods",
    // "..." and " " are the folder itself).
    for bad in [
        "{data}/./.",
        "{game_dir}/./.",
        "{game_dir}/ ",
        "{game_dir}/...",
        "{game_dir}/mods/.",
        "{game_dir}/./mods",
        "{game_dir}/mods ",
        "{game_dir}/mods.",
        "{game_dir}/mods//files",
        "{game_dir}/NUL",
        "{game_dir}/con/mods",
        "{game_dir}/MODS~1",
        "{game_dir}/mo*ds",
    ] {
        refused(&mods_with_paths(&format!("mods = {bad:?}")), "paths.mods");
    }
}

#[test]
fn mod_paths_refuse_windows_aliases() {
    // Device names (with or without an extension), 8.3 short names (another folder's alias)
    // and characters Windows does not allow in names.
    for bad in [
        "CON", "nul", "Aux", "prn", "com1", "LPT9", "COM\u{b9}", "nul.txt", "a/con", "conin$", "FILES~1", "a~2/b", "a*b", "a?b",
        "a<b", "a>b", "a|b", "a\"b",
    ] {
        refused(&mod_kind(&FILES_KIND.replace("folder = \"files\"", &format!("folder = {bad:?}"))), "folder");
    }
    for bad in ["NUL.ini", "con/mods.ini", "MODS~1.INI", "m|ods.ini"] {
        refused(&mod_kind(&FILES_KIND.replace("file = \"mods.ini\"", &format!("file = {bad:?}"))), "ini.file");
    }
    // Ordinary names that only look similar stay allowed.
    for good in ["console", "nullmods", "com", "lpt", "a~b", "mods~"] {
        ok(&mod_kind(&FILES_KIND.replace("folder = \"files\"", &format!("folder = {good:?}"))));
    }
}

#[test]
fn mod_kind_ids_are_not_device_names() {
    // The id names a folder in Recomp Hub's store (`disabled/<id>`).
    for bad in ["con", "nul", "aux", "prn", "com1", "lpt3"] {
        refused(&mod_kind(FILES_KIND).replace("id = \"files\"", &format!("id = {bad:?}")), ".id");
    }
    // The game id names Recomp Hub's per-game folder.
    assert!(!problems(&MINIMAL.replace("id = \"demo\"", "id = \"nul\"")).is_empty());
}

#[test]
fn mod_folders_overlap_ignoring_unicode_case() {
    let two = |a: &str, b: &str| {
        format!(
            "{}[[mods.kinds]]\nid = \"textures\"\nlabel = \"T\"\n{}\n",
            mod_kind(&FILES_KIND.replace("folder = \"files\"", &format!("folder = {a:?}"))),
            TEXTURES_KIND.replace("folder = \"textures\"", &format!("folder = {b:?}"))
        )
    };
    // Windows folders compare ignoring case for every letter, not just A-Z.
    refused(&two("été", "ÉTÉ"), "may not be or contain");
    refused(&two("été/a", "ÉTÉ"), "may not be or contain");
    // Windows upper-cases the dotless i to I: "fıles" is "FILES" is "files".
    refused(&two("files", "f\u{131}les"), "may not be or contain");
    // ... and the long s to S.
    refused(&two("files", "file\u{17f}"), "may not be or contain");
    refused(&mod_kind(&FILES_KIND.replace("folder = \"files\"", "folder = \"été\"").replace("mods.ini", "ÉTÉ/mods.ini")), "lies inside");
    // A kind folder inside the ini "file" (which would then be a folder).
    refused(&mod_kind(&FILES_KIND.replace("folder = \"files\"", "folder = \"mods.ini/files\"")), "ini.file");
}

#[test]
fn mod_folders_never_hold_player_or_game_files() {
    // Saves, the data folder, the cache and the portable data folder may not be or lie inside
    // the mods folder (they would be listed, moved and removed as mods), and the mods folder may
    // not lie inside the saves or the cache (clearing the cache would delete mods).
    for bad in [
        "mods = \"{data}/saves\"\nsaves = \"{data}/saves\"",
        "mods = \"{data}/saves/mods\"\nsaves = \"{data}/saves\"",
        "mods = \"{data}/mods\"\nsaves = \"{data}/mods/files/saves\"",
        "mods = \"{data}/mods\"\nsaves = \"{data}/MODS\"",
        "mods = \"{game_dir}/mods\"\ncache = \"{game_dir}/mods\"",
        "mods = \"{game_dir}/c/mods\"\ncache = \"{game_dir}/c\"",
        "mods = \"{game_dir}/mods\"\ncache = \"{game_dir}/mods/files/cache\"",
        "mods = \"{game_dir}/mods\"\ndata.windows = \"{game_dir}/mods/files/data\"",
        "mods = \"{game_dir}/mods\"\ndata.linux = \"{game_dir}/mods\"",
        "mods = \"{game_dir}/mods\"\nportable_data = \"{game_dir}/mods/files\"\nportable_marker = \"p.txt\"",
        // {data} may be inside the game folder: the same folder under another name.
        "mods = \"{game_dir}/user/saves/mods\"\nsaves = \"{data}/saves\"",
        "mods = \"{data}/mods\"\nsaves = \"{game_dir}/user/mods/files\"",
        "mods = \"{data}/mods\"\ndata.windows = \"{appdata}/G\"\nsaves = \"{appdata}/G/mods/files/s\"",
        "mods = \"{game_dir}/p/mods\"\nportable_data = \"{game_dir}/p\"\nportable_marker = \"p.txt\"\nsaves = \"{data}/mods\"",
    ] {
        refused(&mods_with_paths(bad), "paths.mods");
    }
    // The settings file and the logs may not lie inside a kind's folder (they would be mods).
    refused(&mods_with_paths("mods = \"{game_dir}/mods\"\nconfig = \"{game_dir}/mods/files/g.ini\""), "paths.config");
    refused(&mods_with_paths("mods = \"{data}/mods\"\nlogs = \"{data}/mods/files\""), "paths.logs");
    refused(&mods_with_paths("mods = \"{data}/mods\"\nlogs = \"{data}/mods/Files/log\""), "paths.logs");
    // Normal layouts: data, logs or portable data around the mods folder; config next to it.
    ok(&mods_with_paths("mods = \"{data}/mods\"\nsaves = \"{data}/saves\"\nlogs = \"{data}\"\ncache = \"{data}/cache\""));
    ok(&mods_with_paths("mods = \"{game_dir}/mods\"\nconfig = \"{game_dir}/mods/g.ini\"\nlogs = \"{game_dir}\""));
    ok(&mods_with_paths(
        "mods = \"{data}/mods\"\nportable_data = \"{game_dir}/user\"\nportable_marker = \"p.txt\"\nsaves = \"{data}/content\"",
    ));
    ok(&mods_with_paths("mods = \"{game_dir}/mods\"\nsaves = \"{data}/saves\""));
}

#[test]
fn mod_folders_never_hold_the_game_program() {
    let program = |file: &str| mods_with_paths("mods = \"{game_dir}/bin\"").replace("program = [\"Demo.exe\"]", &format!("program = [{file:?}]"));
    ok(&program("Demo.exe"));
    ok(&program("bin2/Demo.exe"));
    refused(&program("bin/files/x/Demo.exe"), "paths.mods");
    refused(&program("BIN/Demo.exe"), "paths.mods");
    let linux = mods_with_paths("mods = \"{game_dir}/bin\"").replace("program = [\"demo\"]", "program = [\"bin/demo\"]");
    refused(&linux, "paths.mods");
    let working = format!("{}\n[launch]\nworking_directory = \"bin/files\"", mods_with_paths("mods = \"{game_dir}/bin\""));
    refused(&working, "working_directory");
}

#[test]
fn mod_folders_never_hold_recomp_hubs_own_data() {
    for bad in [
        "{game_dir}/.recomp-hub/mods",
        "{game_dir}/recomp-hub-data",
        "{game_dir}/Recomp-Hub-Data/games",
        "{appdata}/RecompHub",
        "{xdg_data}/recomphub/games/x",
        "{local_appdata}/RecompHub/x",
    ] {
        refused(&mods_with_paths(&format!("mods = {bad:?}")), "Recomp Hub");
    }
    refused(&mod_kind(&FILES_KIND.replace("folder = \"files\"", "folder = \"recomp-hub-data\"")), "Recomp Hub");
}

#[test]
fn mod_ini_values_are_plain_ascii() {
    // The game compares bytes: a look-alike value would be written and read back as "on" by
    // Recomp Hub, while the game reads it as off.
    let ini = |key: &str, on: &str, off: &str| {
        mod_kind(&format!(
            "folder = \"files\"\nentries = [\"folder\"]\ntoggle = \"ini\"\nini = {{ file = \"mods.ini\", key = \"{key}\", on = \"{on}\", off = \"{off}\" }}"
        ))
    };
    // (Written into the TOML as they are: `{:?}` would escape them the way Rust does, not TOML.)
    refused(&ini("enabled", "\u{ff54}rue", "false"), "ini.on");
    refused(&ini("en\u{200b}abled", "true", "false"), "ini.key");
    refused(&ini("enabled", "true", "fa\u{142}se"), "ini.off");
    refused(&ini("enabled", "true\u{2028}x", "false"), "ini.on");
    refused(&ini("enabled", "true", "false\u{85}"), "ini.off");
    ok(&ini("is enabled", "yes", "no"));
}

#[test]
fn mod_extensions_refuse_more_program_types() {
    let file_kind = |exts: &str| mod_kind(&format!("folder = \"t\"\nentries = [\"file\"]\nextensions = {exts}\ntoggle = \"move\""));
    for exe in [
        ".msp", ".mst", ".msix", ".appx", ".psd1", ".ps1xml", ".psc1", ".gadget", ".application", ".xbap", ".wsc", ".sct", ".scf",
        ".jnlp", ".pyw", ".pyz", ".pyc", ".mjs", ".cjs", ".csh", ".ksh", ".zsh", ".fish", ".command", ".ocx", ".xll", ".msc",
        ".diagcab", ".vb", ".run", ".cpl", ".inf.exe",
    ] {
        refused(&file_kind(&format!("[{exe:?}]")), "never installed as mods");
    }
    // Every refused extension is a valid extension shape (so the refusal is the reason given).
    for ext in MOD_REFUSED_EXTENSIONS {
        refused(&file_kind(&format!("[{ext:?}]")), "never installed as mods");
    }
}

#[test]
fn mod_skip_names_are_plain() {
    for bad in ["a/b", "a\\b", "C:x", "a\u{0}", "a\u{85}b"] {
        refused(&mod_kind(&format!("{FILES_KIND}\nskip = [{bad:?}]")), "skip");
    }
}

#[test]
fn mod_switch_cannot_inject_lines_or_sections() {
    for bad in ["mods/a\nb", "mods/a]\n[x", "mods]/x", "[mods/x", "mods/x=1", "mods/x;y", "mods/x\r", "mo ds/x", "mods/\u{e9}"] {
        refused(&mod_kind(&format!("{FILES_KIND}\nswitch = {bad:?}")), "switch");
    }
}

// ---- [options], [online], paths.*_appimage (docs/PHASE4_DESIGN.md) ----

const OPT_PATHS: &str = "[paths]\nconfig = \"{game_dir}/g.ini\"\n";

const FPS_ROW: &str = r#"
[[options.categories.rows]]
id = "frame_rate"
label = "Frame rate limit"
help = "30 is the original."
default = "60"
choices = [
  { id = "30", label = "30 (original)", set = { "display/frame_rate_limit" = "30" } },
  { id = "60", label = "60", set = { "display/frame_rate_limit" = "60" } },
]
"#;

const TEXT_ROW: &str = r#"
[[options.categories.rows]]
id = "title"
label = "Window title"
kind = "text"
key = "display/title"
max_length = 15
allowed = "letters digits space _ - ."
"#;

/// A valid `[options]` with one category holding `rows`.
fn options(rows: &str) -> String {
    with(&format!(
        "{OPT_PATHS}[options]\nformat = \"ini\"\nreset = true\n[[options.categories]]\nid = \"display\"\nlabel = \"Display\"\n{rows}"
    ))
}

#[test]
fn options_accept_valid_rows_and_have_defaults() {
    ok(&options(FPS_ROW));
    ok(&options(&format!("{FPS_ROW}{TEXT_ROW}")));
    let m = Manifest::parse(&options(&format!("{FPS_ROW}{TEXT_ROW}"))).unwrap();
    let o = m.options.unwrap();
    assert!(o.reset);
    let rows = &o.categories[0].rows;
    assert_eq!((rows[0].kind, rows[0].restart, rows[0].default.as_deref()), (RowKind::Choice, false, Some("60")));
    assert_eq!((rows[1].kind, rows[1].key.as_deref(), rows[1].max_length), (RowKind::Text, Some("display/title"), Some(15)));
    // reset is opt-in; unknown keys and formats are refused (no field runs a command).
    let m = Manifest::parse(&options(FPS_ROW).replace("reset = true\n", "")).unwrap();
    assert!(!m.options.unwrap().reset);
    assert!(matches!(Manifest::parse(&options(FPS_ROW).replace("format = \"ini\"", "format = \"json\"")), Err(Error::Syntax(_))));
    assert!(matches!(Manifest::parse(&options(&format!("{FPS_ROW}run = \"x\"\n"))), Err(Error::Syntax(_))));
    assert!(matches!(Manifest::parse(&options(&FPS_ROW.replace("label = \"60\",", "label = \"60\", command = \"x\","))), Err(Error::Syntax(_))));
    assert!(matches!(Manifest::parse(&options(&TEXT_ROW.replace("\"text\"", "\"dial\""))), Err(Error::Syntax(_))));
}

#[test]
fn options_need_the_config_file_categories_and_rows() {
    refused(&options(FPS_ROW).replace("config = \"{game_dir}/g.ini\"\n", ""), "options needs paths.config");
    refused(&with(&format!("{OPT_PATHS}[options]\nformat = \"ini\"")), "at least one category");
    refused(&options(""), "at least one row");
}

#[test]
fn option_ids_labels_and_limits() {
    for bad in ["", "Display", "dis-play", "a b", "_x", "x.y"] {
        refused(&options(FPS_ROW).replace("id = \"display\"", &format!("id = {bad:?}")), "options.categories[0].id");
        refused(&options(FPS_ROW).replace("id = \"frame_rate\"", &format!("id = {bad:?}")), "rows[0].id");
    }
    ok(&options(FPS_ROW).replace("id = \"frame_rate\"", "id = \"frame_rate_2\""));
    // Row ids are unique across all categories; category ids among categories.
    let second = format!("[[options.categories]]\nid = \"other\"\nlabel = \"Other\"\n{}", FPS_ROW.replace("frame_rate_limit", "x"));
    refused(&options(&format!("{FPS_ROW}{second}")), "used twice");
    ok(&options(&format!("{FPS_ROW}{}", second.replace("id = \"frame_rate\"", "id = \"other_rate\""))));
    let same_category = second.replace("id = \"other\"", "id = \"display\"").replace("id = \"frame_rate\"", "id = \"r2\"");
    refused(&options(&format!("{FPS_ROW}{same_category}")), "used twice");
    // Labels 1-60, help at most 300, no control characters.
    refused(&options(FPS_ROW).replace("label = \"Display\"", "label = \"\""), "label: missing");
    refused(&options(FPS_ROW).replace("label = \"Frame rate limit\"", &format!("label = {:?}", "x".repeat(61))), "at most 60");
    refused(&options(FPS_ROW).replace("help = \"30 is the original.\"", &format!("help = {:?}", "x".repeat(301))), "at most 300");
    refused(&options(FPS_ROW).replace("label = \"60\"", "label = \"\""), "label: missing");
    refused(&options(FPS_ROW).replace("label = \"60\"", "label = \"6\\u00070\""), "control characters");
    // At most 16 categories and 64 rows.
    let mut many = String::new();
    for i in 0..16 {
        many.push_str(&format!("[[options.categories]]\nid = \"c{i}\"\nlabel = \"C\"\n{}", FPS_ROW.replace("frame_rate", &format!("r{i}"))));
    }
    refused(&options(&format!("{FPS_ROW}{many}")), "at most 16 categories");
    let mut rows = String::new();
    for i in 0..65 {
        rows.push_str(&FPS_ROW.replace("frame_rate", &format!("r{i}")));
    }
    refused(&options(&rows), "at most 64 rows");
    ok(&options(&rows[..rows.find("[[options.categories.rows]]\nid = \"r64\"").unwrap()]));
}

#[test]
fn choice_rows_are_well_formed() {
    let one = FPS_ROW
        .replace("  { id = \"60\", label = \"60\", set = { \"display/frame_rate_limit\" = \"60\" } },\n", "")
        .replace("default = \"60\"\n", "");
    refused(&options(&one), "2-32 choices");
    let mut many = String::from("[[options.categories.rows]]\nid = \"many\"\nlabel = \"Many\"\nchoices = [\n");
    for i in 0..33 {
        many.push_str(&format!("  {{ id = \"c{i}\", label = \"C{i}\", set = {{ \"a/b\" = \"{i}\" }} }},\n"));
    }
    many.push_str("]\n");
    refused(&options(&many), "2-32 choices");
    ok(&options(&many.replace("  { id = \"c32\", label = \"C32\", set = { \"a/b\" = \"32\" } },\n", "")));
    // Choice ids and labels unique within the row; ids are identifiers.
    refused(&options(&FPS_ROW.replace("id = \"60\"", "id = \"30\"").replace("default = \"60\"", "default = \"30\"")), "used twice");
    refused(&options(&FPS_ROW.replace("label = \"60\"", "label = \"30 (original)\"")), "used twice");
    refused(&options(&FPS_ROW.replace("id = \"60\"", "id = \"Sixty\"").replace("default = \"60\"\n", "")), "choices[1].id");
    // Every choice sets something, and all choices of a row set the same keys.
    refused(&options(&FPS_ROW.replace("set = { \"display/frame_rate_limit\" = \"60\" }", "set = {}")), "choices[1].set");
    refused(&options(&FPS_ROW.replace("set = { \"display/frame_rate_limit\" = \"60\" }", "set = { \"display/vsync\" = \"true\" }")), "same keys");
    refused(
        &options(&FPS_ROW.replace(
            "set = { \"display/frame_rate_limit\" = \"60\" }",
            "set = { \"display/frame_rate_limit\" = \"60\", \"display/vsync\" = \"true\" }",
        )),
        "same keys",
    );
    // Two choices with the same values: which one is active would be undefined.
    refused(&options(&FPS_ROW.replace("\"display/frame_rate_limit\" = \"60\"", "\"display/frame_rate_limit\" = \"30\"")), "same values");
    let bools = |a: &str, b: &str| {
        options(&format!(
            "[[options.categories.rows]]\nid = \"vsync\"\nlabel = \"VSync\"\nchoices = [\n  {{ id = \"on\", label = \"On\", set = {{ \"display/vsync\" = \"{a}\" }} }},\n  {{ id = \"off\", label = \"Off\", set = {{ \"display/vsync\" = \"{b}\" }} }},\n]\n"
        ))
    };
    ok(&bools("true", "false"));
    ok(&bools("1", "0"));
    // Boolean words with the same meaning are the same value ("true" and "1" both read as on).
    refused(&bools("true", "1"), "same values");
    refused(&bools("no", "off"), "same values");
    // ...but only when all of a key's values are boolean words.
    ok(&bools("1", "2"));
    // default names one of the row's choices.
    refused(&options(&FPS_ROW.replace("default = \"60\"", "default = \"90\"")), "default \"90\"");
    ok(&options(&FPS_ROW.replace("default = \"60\"\n", "")));
    // Text-row fields are not used by choice rows.
    for field in ["key = \"display/x\"", "max_length = 4", "allowed = \"letters\""] {
        refused(&options(&format!("{FPS_ROW}{field}\n")), "kind = \"text\"");
    }
}

#[test]
fn option_keys_and_values_are_safe_ini() {
    let value = |v: &str| {
        options(&FPS_ROW.replace("\"display/frame_rate_limit\" = \"60\"", &format!("\"display/frame_rate_limit\" = \"{v}\"")))
    };
    ok(&value("1.5"));
    ok(&value("16:9"));
    ok(&value(""));
    // (Written into the TOML as they are; TOML escapes where needed.)
    for bad in ["60 ; x", "6#0", "[x]", "x]", "a\\nb", "a\\rb", " 60", "60 ", "60\\t", "a\u{85}b", "a\\u0001"] {
        refused(&value(bad), "display/frame_rate_limit");
    }
    let key = |k: &str| options(&FPS_ROW.replace("display/frame_rate_limit", k));
    for bad in ["frame_rate_limit", "display/", "/x", "a/b/c", "dis play/x", "[d]/x", "d/x=1", "d/x;y", "d/\u{e9}"] {
        refused(&key(bad), "section/key");
    }
    // Values in graphics presets and safe_mode.config follow the same rules.
    refused(
        &with("[paths]\nconfig = \"g.ini\"\n[graphics]\nformat = \"ini\"\n[[graphics.presets]]\nid = \"a\"\nlabel = \"A\"\nset = { \"d/x\" = \"[y]\" }"),
        "d/x",
    );
    refused(&with("[paths]\nconfig = \"g.ini\"\n[safe_mode]\nconfig = { \"mods/on\" = \" false\" }"), "mods/on");
}

#[test]
fn text_rows_are_well_formed() {
    ok(&options(TEXT_ROW));
    refused(&options(&TEXT_ROW.replace("key = \"display/title\"\n", "")), "key: a text row");
    refused(&options(&TEXT_ROW.replace("display/title", "title")), "section/key");
    refused(&options(&format!("{TEXT_ROW}choices = [{{ id = \"a\", label = \"A\", set = {{ \"a/b\" = \"1\" }} }}]\n")), "no choices");
    refused(&options(&format!("{TEXT_ROW}default = \"a\"\n")), "default");
    refused(&options(&TEXT_ROW.replace("max_length = 15\n", "")), "max_length");
    for bad in ["0", "65"] {
        refused(&options(&TEXT_ROW.replace("max_length = 15", &format!("max_length = {bad}"))), "max_length");
    }
    ok(&options(&TEXT_ROW.replace("max_length = 15", "max_length = 64")));
    ok(&options(&TEXT_ROW.replace("max_length = 15", "max_length = 1")));
    let allowed = |a: &str| options(&TEXT_ROW.replace("allowed = \"letters digits space _ - .\"", &format!("allowed = \"{a}\"")));
    for good in ["letters", "digits", "space letters", "_ - . ! ' ( ) , @", "letters  digits"] {
        ok(&allowed(good));
    }
    for bad in [
        "", " ", "emoji", "Letters", "ab", "a", "1", ";", "#", "[", "]", "=", "\\\"", "\\\\", "letters letters", "- -", "\u{e9}",
        "letters\\ndigits", "\\t",
    ] {
        refused(&allowed(bad), "allowed");
    }
    refused(&options(&TEXT_ROW.replace("allowed = \"letters digits space _ - .\"\n", "")), "allowed");
}

#[test]
fn a_key_belongs_to_one_row() {
    let other = FPS_ROW.replace("id = \"frame_rate\"", "id = \"frame_rate_2\"");
    refused(&options(&format!("{FPS_ROW}{other}")), "also written by");
    refused(&options(&format!("{FPS_ROW}{}", TEXT_ROW.replace("display/title", "display/frame_rate_limit"))), "also written by");
    // Graphics presets, Safe Mode and a mods switch may share a key with a row.
    let shared = format!(
        "{}\n[graphics]\nformat = \"ini\"\n[[graphics.presets]]\nid = \"fast\"\nlabel = \"Fast\"\nset = {{ \"display/frame_rate_limit\" = \"60\" }}\n[safe_mode]\nconfig = {{ \"display/frame_rate_limit\" = \"30\" }}\n",
        options(FPS_ROW)
    );
    ok(&shared);
    let switch = format!(
        "{}\n[mods]\n[[mods.kinds]]\nid = \"files\"\nlabel = \"F\"\n{FILES_KIND}\nswitch = \"display/frame_rate_limit\"\n",
        options(FPS_ROW).replace("[paths]\n", "[paths]\nmods = \"{game_dir}/mods\"\n")
    );
    ok(&switch);
}

const ONLINE: &str = r#"
[online]
enabled_key = "multiplayer/enabled"
guide_url = "https://example.org/guide"
report_url = "https://example.org/report"
note = "30 FPS while on."
[online.network]
key = "multiplayer/network"
[[online.network.choices]]
id = "lan"
value = "lan"
label = "LAN or VPN"
needs = ["firewall"]
[[online.network.choices]]
id = "steam"
value = "steam"
label = "Steam"
needs = ["steam"]
[online.address]
key = "multiplayer/address"
automatic = "auto"
vpn_names = ["tailscale", "zt"]
vpn_ranges = ["100.64.0.0/10", "25.0.0.0/8"]
[online.name]
key = "multiplayer/name"
max_length = 15
allowed = "letters digits space _ - ."
[[online.ports]]
protocol = "udp"
ports = [11000, 11001]
[[online.ports]]
protocol = "tcp"
ports = [11003]
[[online.extra]]
key = "multiplayer/steam_findable"
label = "Findable by friend code"
only_for = "steam"
"#;

fn online(text: &str) -> String {
    with(&format!("{OPT_PATHS}{text}"))
}

#[test]
fn online_accepts_the_design_and_has_defaults() {
    ok(&online(ONLINE));
    ok(&format!("{}\n[features]\nmultiplayer = true", online(ONLINE)));
    let m = Manifest::parse(&online(ONLINE)).unwrap();
    let o = m.online.unwrap();
    assert_eq!((o.label.as_str(), o.on.as_str(), o.off.as_str(), o.restart), ("Multiplayer", "true", "false", true));
    assert_eq!(o.network.as_ref().unwrap().choices[0].needs, [Need::Firewall]);
    assert_eq!(o.ports[0].protocol, Protocol::Udp);
    assert_eq!(o.extra[0].only_for.as_deref(), Some("steam"));
    // Only the enabled key is required.
    ok(&online("[online]\nenabled_key = \"mp/on\""));
    // No field names a server, a program or a command.
    for field in ["server = \"x.org\"", "program = \"vpn.exe\"", "command = \"netsh\"", "relay = \"x\""] {
        let text = online(&ONLINE.replace("note = ", &format!("{field}\nnote = ")));
        assert!(matches!(Manifest::parse(&text), Err(Error::Syntax(_))), "{field}");
    }
    assert!(matches!(Manifest::parse(&online(&ONLINE.replace("needs = [\"steam\"]", "needs = [\"upnp\"]"))), Err(Error::Syntax(_))));
    assert!(matches!(Manifest::parse(&online(&ONLINE.replace("\"tcp\"", "\"icmp\""))), Err(Error::Syntax(_))));
    assert!(matches!(Manifest::parse(&online(&ONLINE.replace("[11003]", "[70000]"))), Err(Error::Syntax(_))));
}

#[test]
fn online_needs_config_and_features_need_online() {
    refused(&with(ONLINE), "online needs paths.config");
    refused(&with("[features]\nmultiplayer = true"), "features.multiplayer needs [online]");
    refused(&with(&format!("{OPT_PATHS}[features]\nmultiplayer = true")), "features.multiplayer needs [online]");
}

#[test]
fn online_texts_links_and_switch_words() {
    for bad in ["http://example.org/guide", "javascript:x", "https://user@x.org"] {
        refused(&online(&ONLINE.replace("https://example.org/guide", bad)), "online.guide_url");
        refused(&online(&ONLINE.replace("https://example.org/report", bad)), "online.report_url");
    }
    refused(&online(&ONLINE.replace("note = \"30 FPS while on.\"", &format!("note = {:?}", "x".repeat(301)))), "online.note");
    refused(&online(&ONLINE.replace("note = ", "label = \"\"\nnote = ")), "online.label");
    refused(&online(&ONLINE.replace("note = ", "description = \"a\\u0007\"\nnote = ")), "online.description");
    refused(&online(&ONLINE.replace("multiplayer/enabled", "enabled")), "online.enabled_key");
    let words = |on: &str, off: &str| online(&ONLINE.replace("note = ", &format!("on = \"{on}\"\noff = \"{off}\"\nnote = ")));
    ok(&words("1", "0"));
    ok(&words("yes", "no"));
    for (on, off) in [
        ("true", "true"),
        ("true", "1"),
        ("on", "yes"),
        ("off", "0"),
        ("ON", "on"),
        ("", "false"),
        ("true", ""),
        ("a;b", "c"),
        (" on", "off"),
    ] {
        refused(&words(on, off), "online.");
    }
}

#[test]
fn online_network_choices() {
    let steam = "[[online.network.choices]]\nid = \"steam\"\nvalue = \"steam\"\nlabel = \"Steam\"\nneeds = [\"steam\"]\n";
    refused(&online(&ONLINE.replace(steam, "").replace("only_for = \"steam\"\n", "")), "2-16 choices");
    refused(&online(&ONLINE.replace("id = \"steam\"", "id = \"lan\"").replace("only_for = \"steam\"\n", "")), "used twice");
    refused(&online(&ONLINE.replace("value = \"steam\"", "value = \"lan\"")), "used twice");
    refused(&online(&ONLINE.replace("label = \"Steam\"", "label = \"LAN or VPN\"")), "used twice");
    refused(&online(&ONLINE.replace("id = \"steam\"", "id = \"Steam!\"").replace("only_for = \"steam\"\n", "")), "network.choices[1].id");
    for bad in ["", "st;eam", "[steam]", " steam"] {
        refused(&online(&ONLINE.replace("value = \"steam\"", &format!("value = \"{bad}\""))), "network.choices[1].value");
    }
    refused(&online(&ONLINE.replace("needs = [\"steam\"]", "needs = [\"steam\", \"steam\"]")), "listed twice");
    refused(&online(&ONLINE.replace("key = \"multiplayer/network\"", "key = \"network\"")), "online.network.key");
    refused(&online(&ONLINE.replace("label = \"Steam\"", "label = \"Steam\"\nhelp = \"a\\u0007\"")), "help");
}

#[test]
fn online_address_and_vpn_rules() {
    for bad in ["", "192.168.1.2", "a;b"] {
        refused(&online(&ONLINE.replace("automatic = \"auto\"", &format!("automatic = \"{bad}\""))), "online.address.automatic");
    }
    let long = "x".repeat(33);
    for bad in ["", "Tailscale", "tail scale", "a.b", long.as_str(), "zt\u{e9}"] {
        refused(&online(&ONLINE.replace("\"tailscale\", \"zt\"", &format!("\"tailscale\", \"{bad}\""))), "vpn_names");
    }
    refused(&online(&ONLINE.replace("\"tailscale\", \"zt\"", "\"zt\", \"zt\"")), "listed twice");
    let names: Vec<String> = (0..33).map(|i| format!("\"n{i}\"")).collect();
    refused(&online(&ONLINE.replace("\"tailscale\", \"zt\"", &names.join(", "))), "at most 32");
    ok(&online(&ONLINE.replace("\"tailscale\", \"zt\"", "\"wg0\", \"radmin-vpn\", \"my_vpn\"")));
    for good in ["26.0.0.0/8", "192.168.1.7/32", "10.0.0.0/8", "172.16.0.0/12"] {
        ok(&online(&ONLINE.replace("\"25.0.0.0/8\"", &format!("\"{good}\""))));
    }
    for bad in [
        "100.64.0.0", "100.64.0.1/10", "300.0.0.0/8", "10.0.0.0/33", "010.0.0.0/8", "10.0.0.0/+8", "10.0.0.0/0", "::1/128",
        "10.0.0/8", "10.0.0.0/08", "10.0.0.0/", " 10.0.0.0/8", "",
    ] {
        refused(&online(&ONLINE.replace("\"25.0.0.0/8\"", &format!("\"{bad}\""))), "vpn_ranges");
    }
    refused(&online(&ONLINE.replace("\"25.0.0.0/8\"", "\"100.64.0.0/10\"")), "listed twice");
    refused(&online(&ONLINE.replace("key = \"multiplayer/address\"", "key = \"a b/c\"")), "online.address.key");
}

#[test]
fn online_name_rules() {
    for bad in ["0", "65"] {
        refused(&online(&ONLINE.replace("max_length = 15", &format!("max_length = {bad}"))), "online.name.max_length");
    }
    for bad in ["", "letters ;", "all", "letters ="] {
        refused(&online(&ONLINE.replace("allowed = \"letters digits space _ - .\"", &format!("allowed = \"{bad}\""))), "online.name.allowed");
    }
    refused(&online(&ONLINE.replace("key = \"multiplayer/name\"", "key = \"name\"")), "online.name.key");
}

#[test]
fn online_ports_are_guidance_only_and_valid() {
    refused(&online(&ONLINE.replace("[11000, 11001]", "[0, 11001]")), "1-65535");
    refused(&online(&ONLINE.replace("[11000, 11001]", "[]")), "online.ports[0]");
    refused(&online(&ONLINE.replace("[11000, 11001]", "[11000, 11000]")), "listed twice");
    refused(&online(&ONLINE.replace("protocol = \"tcp\"", "protocol = \"udp\"").replace("[11003]", "[11001]")), "listed twice");
    ok(&online(&ONLINE.replace("protocol = \"tcp\"", "protocol = \"udp\"")));
    // The firewall check is guidance built from the ports: it needs them.
    let ports = "[[online.ports]]\nprotocol = \"udp\"\nports = [11000, 11001]\n[[online.ports]]\nprotocol = \"tcp\"\nports = [11003]\n";
    let no_ports = ONLINE.replace(ports, "");
    refused(&online(&no_ports), "firewall");
    ok(&online(&no_ports.replace("needs = [\"firewall\"]", "needs = []")));
}

#[test]
fn online_extra_switches() {
    refused(&online(&ONLINE.replace("only_for = \"steam\"", "only_for = \"wan\"")), "only_for \"wan\"");
    let no_network = "[online]\nenabled_key = \"mp/on\"\n[[online.extra]]\nkey = \"mp/x\"\nlabel = \"X\"\nonly_for = \"steam\"\n";
    refused(&online(no_network), "only_for");
    ok(&online(&no_network.replace("only_for = \"steam\"\n", "")));
    refused(&online(&ONLINE.replace("only_for = \"steam\"", "only_for = \"steam\"\non = \"yes\"\noff = \"on\"")), "online.extra[0]");
    refused(&online(&ONLINE.replace("label = \"Findable by friend code\"", "label = \"\"")), "online.extra[0].label");
    refused(&online(&ONLINE.replace("multiplayer/steam_findable", "x")), "online.extra[0].key");
    let mut many = String::from("[online]\nenabled_key = \"mp/on\"\n");
    for i in 0..9 {
        many.push_str(&format!("[[online.extra]]\nkey = \"mp/x{i}\"\nlabel = \"X\"\n"));
    }
    refused(&online(&many), "at most 8");
}

#[test]
fn online_keys_are_unique_and_not_option_rows() {
    refused(&online(&ONLINE.replace("multiplayer/steam_findable", "multiplayer/enabled")), "used twice");
    refused(&online(&ONLINE.replace("key = \"multiplayer/name\"", "key = \"multiplayer/address\"")), "used twice");
    let both = format!("{}\n{}", options(&TEXT_ROW.replace("display/title", "multiplayer/name")), ONLINE);
    refused(&both, "also written by");
    ok(&format!("{}\n{}", options(TEXT_ROW), ONLINE));
}

// paths.config_appimage / paths.mods_appimage (PHASE4_DESIGN.md "Linux AppImage config location")

fn appimage(paths: &str) -> String {
    with(&format!("[paths]\n{paths}\n")).replace("program = [\"demo\"]", "program = [\"demo.AppImage\", \"demo\"]")
}

#[test]
fn appimage_paths() {
    ok(&appimage("config = \"{game_dir}/g.ini\"\nconfig_appimage = \"{data}/g.ini\"\nmods = \"{game_dir}/mods\"\nmods_appimage = \"{data}/mods\""));
    ok(&appimage("config = \"{game_dir}/g.ini\"\nconfig_appimage = \"{data}/g.ini\"").replace("demo.AppImage", "Demo.APPIMAGE"));
    // Only together with the plain form.
    refused(&appimage("config_appimage = \"{data}/g.ini\""), "paths.config_appimage needs paths.config");
    refused(&appimage("mods_appimage = \"{data}/mods\""), "paths.mods_appimage needs paths.mods");
    // Same template rules as config and mods.
    for bad in ["../g.ini", "/etc/g.ini", "{data}/{home}/g.ini", "{nope}/g.ini"] {
        refused(&appimage(&format!("config = \"g.ini\"\nconfig_appimage = \"{bad}\"")), "paths.config_appimage");
    }
    // Never used without an AppImage program.
    refused(&with("[paths]\nconfig = \"g.ini\"\nconfig_appimage = \"{data}/g.ini\""), "no launch.linux program");
    refused(&with("[paths]\nmods = \"{game_dir}/m\"\nmods_appimage = \"{data}/m\""), "no launch.linux program");
}

#[test]
fn appimage_mods_folder_follows_the_mods_rules() {
    let kinds = |paths: &str| format!("{}[mods]\n[[mods.kinds]]\nid = \"files\"\nlabel = \"File mods\"\n{FILES_KIND}\n", appimage(paths));
    ok(&kinds("mods = \"{game_dir}/mods\"\nmods_appimage = \"{data}/mods\""));
    refused(&kinds("mods = \"{game_dir}/mods\"\nmods_appimage = \"{data}\""), "paths.mods_appimage: must be a sub-folder");
    refused(&kinds("mods = \"{game_dir}/mods\"\nmods_appimage = \"{data}/./.\""), "paths.mods_appimage");
    refused(&kinds("mods = \"{game_dir}/mods\"\nmods_appimage = \"{data}/recomp-hub-data\""), "Recomp Hub");
    refused(&kinds("mods = \"{game_dir}/mods\"\nmods_appimage = \"{appdata}/m\""), "paths.mods_appimage \"{appdata}/m\": must start with");
    refused(&kinds("mods = \"{game_dir}/mods\"\nmods_appimage = \"{data}/saves\"\nsaves = \"{data}/saves\""), "paths.mods_appimage");
    refused(
        &kinds("config = \"g.ini\"\nconfig_appimage = \"{data}/mods/files/g.ini\"\nmods = \"{game_dir}/mods\"\nmods_appimage = \"{data}/mods\""),
        "paths.config_appimage",
    );
}

#[test]
fn mods_folder_starts_in_the_games_folders() {
    // A mods folder is the game's: in its folder or its data folder (also the portable one).
    ok(&with("[paths]\nmods = \"{game_dir}/mods\""));
    ok(&with("[paths]\nmods = \"{data}/mods\""));
    ok(&with("[paths]\nmods = \"mods\""));
    ok(&with("[paths]\nportable_data = \"{home}/Portable\"\nportable_marker = \"p.txt\"\nmods = \"{home}/Portable/mods\""));
    for bad in ["{appdata}/G/mods", "{local_appdata}/m", "{xdg_data}/G/mods", "{xdg_config}/m", "{home}/mods"] {
        refused(&with(&format!("[paths]\nmods = \"{bad}\"")), "must start with {game_dir} or {data}");
        refused(&mods_with_paths(&format!("mods = \"{bad}\"")), "must start with {game_dir} or {data}");
    }
    refused(
        &with("[paths]\nportable_data = \"{home}/Portable\"\nportable_marker = \"p.txt\"\nmods = \"{home}/Other/mods\""),
        "must start with",
    );
}

// ---- The shipped manifests ----

#[test]
fn generic_template_examples_are_valid_when_uncommented() {
    // From "# [options]" to the end: the [options] and [online] examples.
    let start = GENERIC.find("# [options]").unwrap();
    let example: String = GENERIC[start..]
        .lines()
        .map(|l| l.strip_prefix("# ").or(l.strip_prefix('#')).unwrap_or(l))
        .filter(|l| !l.starts_with("Online setup") && !l.starts_with("multiplayer = true") && !l.contains("Recomp Hub only edits"))
        .collect::<Vec<_>>()
        .join("\n");
    let text = format!(
        "{}\n{example}\n",
        GENERIC[..start].replace("logs = \"{data}/logs\"", "logs = \"{data}/logs\"\nconfig = \"{game_dir}/MyGame.ini\"")
    )
    .replace("first_time_setup = true", "first_time_setup = true\nmultiplayer = true");
    let m = Manifest::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert!(m.options.is_some() && m.online.is_some());
}

#[test]
fn test_game_options_and_online() {
    let m = Manifest::parse(TEST_GAME).unwrap();
    assert!(m.features.multiplayer);
    let options = m.options.as_ref().unwrap();
    assert_eq!(options.categories.len(), 3);
    let rows: Vec<&OptionRow> = options.categories.iter().flat_map(|c| &c.rows).collect();
    assert!(rows.iter().any(|r| r.kind == RowKind::Text));
    assert!(rows.iter().any(|r| r.kind == RowKind::Choice && r.default.is_some()));
    let online = m.online.as_ref().unwrap();
    assert!(online.network.is_some() && online.address.is_some() && online.name.is_some() && !online.extra.is_empty());
    // The test game reports what it read from these sections (options-seen.txt).
    let mut keys: Vec<&str> = Vec::new();
    for row in &rows {
        keys.extend(row.key.as_deref());
        keys.extend(row.choices.iter().flat_map(|c| c.set.keys().map(String::as_str)));
    }
    keys.push(&online.enabled_key);
    for key in keys {
        let section = key.split('/').next().unwrap();
        assert!(["display", "graphics", "cheats", "multiplayer"].contains(&section), "{key}");
    }
}

// ---- Hostile manifests (review: manifest trust) ----

/// A manifest whose options row writes `display/frame_rate_limit` into `config`.
fn options_config(config: &str) -> String {
    options(FPS_ROW).replace("config = \"{game_dir}/g.ini\"", &format!("config = {config:?}"))
}

#[test]
fn written_settings_file_is_an_ini_file_outside_recomp_hubs_data() {
    for good in ["{game_dir}/g.ini", "g.INI", "{data}/settings.cfg", "{xdg_config}/MyGame/g.ini", "{appdata}/G/g.ini"] {
        ok(&options_config(good));
    }
    // A shell start-up file, an environment file or a desktop entry would turn a written
    // `key=value` line into a command: the settings file Recomp Hub writes is an .ini or .cfg.
    for bad in [
        "{home}/.bashrc", "{home}/.profile", "{xdg_config}/environment.d/g.conf", "{xdg_config}/autostart/g.desktop",
        "{game_dir}/g.json", "{game_dir}/g", "{game_dir}/.ini",
    ] {
        refused(&options_config(bad), "paths.config");
    }
    // Not a base folder, not a Windows device or short name, never Recomp Hub's own files.
    for bad in [
        "{data}", "{data}/. /", "{game_dir}/CON.ini", "{game_dir}/G~1/g.ini", "{appdata}/RecompHub/settings.ini",
        "{appdata}/RecompHub. /settings.ini", "{home}/.bashrc.", "{game_dir}/g.sh. ",
    ] {
        refused(&options_config(bad), "paths.config");
    }
    // Windows drops trailing dots and spaces: `g.ini.` is the file `g.ini`.
    ok(&options_config("{game_dir}/g.ini."));
    // Every writer of paths.config applies the rule: graphics, safe_mode.config, a mods switch, online.
    refused(
        &with("[paths]\nconfig = \"{home}/.bashrc\"\n[graphics]\nformat = \"ini\"\n[[graphics.presets]]\nid = \"a\"\nlabel = \"A\"\nset = { \"d/x\" = \"1\" }"),
        "paths.config",
    );
    refused(&with("[paths]\nconfig = \"{home}/.profile\"\n[safe_mode]\nconfig = { \"mods/on\" = \"false\" }"), "paths.config");
    refused(&mod_kind(&format!("{FILES_KIND}\nswitch = \"mods/on\"")).replace("{game_dir}/g.ini", "{home}/.zshrc"), "paths.config");
    refused(&online(ONLINE).replace("{game_dir}/g.ini", "{home}/.bashrc"), "paths.config");
    // The AppImage form follows the same rule.
    refused(
        &format!("{}[safe_mode]\nconfig = {{ \"mods/on\" = \"false\" }}\n", appimage("config = \"g.ini\"\nconfig_appimage = \"{data}/../.bashrc\"")),
        "paths.config_appimage",
    );
    refused(
        &format!("{}[safe_mode]\nconfig = {{ \"mods/on\" = \"false\" }}\n", appimage("config = \"g.ini\"\nconfig_appimage = \"{home}/.bashrc\"")),
        "paths.config_appimage",
    );
    // A settings file nothing writes may be any file (diagnostics only copies it).
    ok(&with("[paths]\nconfig = \"{game_dir}/settings.json\""));
}

#[test]
fn keys_differing_only_by_case_are_refused() {
    // The game lower-cases keys (and Recomp Hub refuses to write a key next to a case variant):
    // two rows writing `fps` and `FPS` would fight, and the second write is always refused.
    let other = FPS_ROW.replace("id = \"frame_rate\"", "id = \"frame_rate_2\"").replace("frame_rate_limit", "Frame_Rate_Limit");
    refused(&options(&format!("{FPS_ROW}{other}")), "differ only by case");
    let other_section = FPS_ROW.replace("id = \"frame_rate\"", "id = \"r2\"").replace("display/frame_rate_limit", "Display/other");
    refused(&options(&format!("{FPS_ROW}{other_section}")), "differ only by case");
    // Within one choice.
    refused(
        &options(&FPS_ROW.replace(
            "{ \"display/frame_rate_limit\" = \"30\" }",
            "{ \"display/frame_rate_limit\" = \"30\", \"display/FRAME_RATE_LIMIT\" = \"30\" }",
        )),
        "differ only by case",
    );
    // Across writers: online and options, graphics presets and Safe Mode.
    let both = format!("{}\n{}", options(TEXT_ROW), ONLINE.replace("multiplayer/name", "Display/Title"));
    refused(&both, "differ only by case");
    let shared = format!(
        "{}\n[safe_mode]\nconfig = {{ \"display/Frame_rate_limit\" = \"30\" }}\n",
        options(FPS_ROW)
    );
    refused(&shared, "differ only by case");
    // The same key spelled the same way is still fine where sharing is allowed.
    ok(&format!("{}\n[safe_mode]\nconfig = {{ \"display/frame_rate_limit\" = \"30\" }}\n", options(FPS_ROW)));
}

#[test]
fn written_values_are_plain_ascii() {
    // The game reads the file as bytes in its own code page: a non-ASCII value (a look-alike
    // letter, an invisible or direction-changing character) may read back as something else.
    let value = |v: &str| {
        options(&FPS_ROW.replace("\"display/frame_rate_limit\" = \"60\"", &format!("\"display/frame_rate_limit\" = \"{v}\"")))
    };
    for bad in ["6\u{d8}", "\u{43e}n", "60\u{200b}", "60\u{a0}", "\u{202e}06", "6\u{2028}0", "\u{feff}60"] {
        refused(&value(bad), "display/frame_rate_limit");
    }
    refused(&online(&ONLINE.replace("value = \"steam\"", "value = \"st\u{e9}am\"")), "network.choices[1].value");
    refused(&online(&ONLINE.replace("note = ", "on = \"\u{43e}n\"\nnote = ")), "online.on");
    refused(&online(&ONLINE.replace("automatic = \"auto\"", "automatic = \"\u{430}uto\"")), "online.address.automatic");
}

#[test]
fn links_are_plain_ascii_https_with_a_real_host() {
    for url in [
        "https://:443/x",
        "https://x.org:99999/",
        "https://x.org:/",
        "https://x.org:8a/",
        "https://-x.org/",
        "https://x.org/\u{202e}gpj.exe",
        "https://ex\u{e4}mple.org/",
        "https://x.org/p\u{e4}th",
        "https://user:pw@x.org/",
        "https://x.org\\@evil.org/",
    ] {
        refused(&with(&format!("[[links]]\nlabel = \"x\"\nurl = '{url}'")), "links[0].url");
        refused(&online(&ONLINE.replace("https://example.org/guide", &url.replace('\\', "\\\\"))), "online.guide_url");
    }
    for url in ["https://x.org:8443/a?b=c#d", "https://github.com/o/r/issues/new?template=multiplayer.yml", "https://a-b.example.org"] {
        ok(&with(&format!("[[links]]\nlabel = \"x\"\nurl = {url:?}")));
    }
}

#[test]
fn texts_refuse_direction_overrides() {
    // A right-to-left override makes a label read differently from what it says.
    for bad in ["\u{202e}evol", "a\u{2066}b", "a\u{2069}"] {
        refused(&options(FPS_ROW).replace("label = \"Frame rate limit\"", &format!("label = \"{bad}\"")), "rows[0].label");
        refused(&online(&ONLINE.replace("note = \"30 FPS while on.\"", &format!("note = \"{bad}\""))), "online.note");
    }
    ok(&options(FPS_ROW).replace("label = \"Frame rate limit\"", "label = \"Bildrate \u{e4}\u{f6}\u{fc} \u{65e5}\u{672c}\""));
}

#[test]
fn data_folder_is_not_a_whole_user_folder() {
    // `{data}` is the game's own folder: mods, the cache and the settings file are placed in it.
    for bad in ["{home}", "{appdata}", "{local_appdata}", "{xdg_data}", "{xdg_config}", "{home}/."] {
        refused(&with(&format!("[paths]\ndata.linux = {bad:?}")), "paths.data.linux");
        refused(&with(&format!("[paths]\ndata.windows = {bad:?}")), "paths.data.windows");
        refused(&with(&format!("[paths]\nportable_data = {bad:?}\nportable_marker = \"p.txt\"")), "paths.portable_data");
    }
    // The game's own folder may be its data folder (a portable game).
    ok(&with("[paths]\nportable_data = \"{game_dir}\"\nportable_marker = \"p.txt\""));
    ok(&with("[paths]\ndata.linux = \"{xdg_data}/G\"\ndata.windows = \"{appdata}/G\""));
}

#[test]
fn huge_counts_are_refused() {
    // Keys per preset, choice and Safe Mode run.
    let set: Vec<String> = (0..33).map(|i| format!("\"d/k{i}\" = \"1\"")).collect();
    let set = set.join(", ");
    refused(
        &with(&format!("[paths]\nconfig = \"g.ini\"\n[graphics]\nformat = \"ini\"\n[[graphics.presets]]\nid = \"a\"\nlabel = \"A\"\nset = {{ {set} }}")),
        "at most 32 keys",
    );
    refused(&with(&format!("[paths]\nconfig = \"g.ini\"\n[safe_mode]\nconfig = {{ {set} }}")), "at most 32 keys");
    let set0 = set.clone();
    let set1 = set.replace("= \"1\"", "= \"0\"");
    refused(
        &options(&format!(
            "[[options.categories.rows]]\nid = \"big\"\nlabel = \"Big\"\nchoices = [\n  {{ id = \"a\", label = \"A\", set = {{ {set0} }} }},\n  {{ id = \"b\", label = \"B\", set = {{ {set1} }} }},\n]\n"
        )),
        "at most 32 keys",
    );
    // Graphics presets and links.
    let mut presets = String::from("[paths]\nconfig = \"g.ini\"\n[graphics]\nformat = \"ini\"\n");
    for i in 0..33 {
        presets.push_str(&format!("[[graphics.presets]]\nid = \"p{i}\"\nlabel = \"P{i}\"\nset = {{ \"d/x\" = \"{i}\" }}\n"));
    }
    refused(&with(&presets), "at most 32 presets");
    let mut links = String::new();
    for i in 0..33 {
        links.push_str(&format!("[[links]]\nlabel = \"L{i}\"\nurl = \"https://x.org/{i}\"\n"));
    }
    refused(&with(&links), "at most 32 links");
    // The whole manifest text.
    let big = format!("{MINIMAL}\n# {}\n", "x".repeat(1024 * 1024));
    assert!(matches!(Manifest::parse(&big), Err(Error::Invalid(p)) if p[0].contains("too large")));
}

// ------------------------------------------------------------- recomplauncher.json import

const COMPAT: &str = r##"{
  "format": 1,
  "name": "Demo Game: Remix",
  "repo": "someone/demo-pc",
  "inputs": [{
    "id": "game", "label": "Your disc image", "help": "Built once.",
    "formats": [{ "type": "file", "extensions": ["ISO", "rvz"] }, { "type": "folder" }],
    "check": { "ids": ["ABCD01"] },
    "dumps": [{ "name": "USA", "size": 1234, "crc32": "B26AF6DB" }]
  }],
  "start": { "program": ["Demo.exe", "Demo-x64.AppImage", "demo"], "args": ["--disc", "{input:game}"] },
  "prepare": { "program": ["Demo.exe", "demo"], "args": ["--prepare", "{input:game}"], "label": "Building", "done": ["{data}/ready", "{install}/code.ok"] },
  "config": [{ "id": "main", "format": "ini", "file": [{ "path": "{data}/demo.ini" }] }],
  "settings": [
    { "id": "window", "label": "Window", "group": "Display",
      "choices": [{ "label": "Windowed", "set": { "display/fullscreen": "false" } }, { "label": "Fullscreen", "set": { "display/fullscreen": "true" } }],
      "defaults": { "display/fullscreen": "false" } },
    { "id": "hud", "label": "HUD", "group": "Display", "when": { "display/wide": "on" },
      "choices": [{ "label": "A", "set": { "display/hud": "a" } }, { "label": "B", "set": { "display/hud": "b" } }] },
    { "id": "volume", "label": "Volume", "slider": { "key": "audio/volume", "min": 0, "max": 100, "step": 5 } },
    { "id": "root", "label": "Root key", "choices": [{ "label": "On", "set": { "vsync": "1" } }, { "label": "Off", "set": { "vsync": "0" } }] },
    { "id": "dotted", "label": "Mixed", "choices": [{ "label": "On", "set": { "a/b": "1" } }, { "label": "Off", "set": { "a/c": "0" } }] },
    { "id": "again", "label": "Same key", "choices": [{ "label": "On", "set": { "display/fullscreen": "true" } }, { "label": "Off", "set": { "display/fullscreen": "false" } }] },
    { "id": "Lang", "label": "Language", "choices": [{ "label": "English", "set": { "game/language": "en" } }, { "label": "Français", "set": { "game/language": "fr" } }], "defaults": { "game/language": "fr" } }
  ],
  "saves": ["{data}/saves", "{data}/demo.ini"],
  "folders": { "logs": [{ "path": "{data}/logs" }] },
  "actions": [{ "id": "x", "clear": "cache" }],
  "system": { "windows": { "version": "10" } }
}"##;

#[test]
fn recomplauncher_json_is_translated_into_a_valid_manifest() {
    let imported = compat::import(COMPAT).unwrap();
    let m = &imported.manifest;
    assert_eq!(m.game.id, "demo-game-remix");
    assert_eq!(m.game.name, "Demo Game: Remix");
    assert_eq!(m.launch.windows.as_ref().unwrap().program, ["Demo.exe"]);
    assert_eq!(m.launch.linux.as_ref().unwrap().program, ["Demo-x64.AppImage", "demo"]);
    assert_eq!(m.launch.args, ["--disc", "{input:game}"]);
    assert_eq!(m.launch.env.get(compat::DATA_ENV).map(String::as_str), Some("{data}"));
    assert_eq!(m.paths.data.windows.as_deref(), Some("{appdata}/RecompHub/game-data/demo-game-remix"));
    assert_eq!(m.paths.config.as_deref(), Some("{data}/demo.ini"));
    assert_eq!(m.paths.saves.as_deref(), Some("{data}/saves"));
    assert_eq!(m.paths.logs.as_deref(), Some("{data}/logs"));
    let input = &m.inputs[0];
    assert_eq!(input.extensions, ["iso", "rvz"]);
    assert_eq!(input.kinds.len(), 2);
    assert_eq!(input.known[0].crc32.as_deref(), Some("b26af6db"));
    let prepare = m.prepare.as_ref().unwrap();
    assert_eq!(prepare.done, ["{data}/ready", "{game_dir}/code.ok"]);
    assert_eq!(prepare.progress, ProgressProtocol::None);
    let options = m.options.as_ref().unwrap();
    let rows: Vec<(&str, &str, Option<&str>)> = options
        .categories
        .iter()
        .flat_map(|c| c.rows.iter().map(move |r| (c.label.as_str(), r.id.as_str(), r.default.as_deref())))
        .collect();
    assert_eq!(rows, [("Display", "window", Some("c1")), ("Settings", "lang", Some("c2"))]);
    assert_eq!(m.diagnostics.as_ref().unwrap().issues_url.as_deref(), Some("https://github.com/someone/demo-pc/issues"));
    assert!(m.updates.is_none(), "updates are left to the game");
    for left_out in ["when", "slider", "\"vsync\"", "same keys", "another row", "inputs[0].check", "actions", "system"] {
        assert!(imported.notes.iter().any(|n| n.contains(left_out)), "{left_out}: {:?}", imported.notes);
    }
    // The generated TOML is itself a valid manifest.
    let again = Manifest::parse(&imported.toml).unwrap();
    assert_eq!(again.game.id, m.game.id);
}

#[test]
fn recomplauncher_json_gets_every_manifest_rule() {
    let swap = |from: &str, to: &str| COMPAT.replacen(from, to, 1);
    // Scripts are refused, as in a hand-written manifest.
    assert!(compat::import(&swap("\"Demo.exe\", \"Demo-x64", "\"Demo.cmd\", \"Demo-x64")).is_err());
    // Paths cannot leave the game's folders.
    assert!(compat::import(&swap("{data}/demo.ini", "{data}/../../x.ini")).is_err());
    assert!(compat::import(&swap("{data}/demo.ini", "C:/Windows/win.ini")).is_err());
    // Other formats, broken JSON and oversized files are refused.
    assert!(compat::import(&swap("\"format\": 1", "\"format\": 2")).is_err());
    assert!(compat::import("{").is_err());
    assert!(compat::import(&" ".repeat(MAX_MANIFEST_BYTES + 1)).is_err());
    // A name with nothing usable for an id.
    assert!(compat::import(&swap("Demo Game: Remix", "***")).is_err());
}

#[test]
fn flat_settings_files_use_keys_without_sections() {
    let flat_paths = "[paths]\nconfig = \"{game_dir}/g.ini\"\nconfig_style = \"flat\"\n";
    let flat = |rows: &str| {
        with(&format!(
            "{flat_paths}[options]\nformat = \"ini\"\nreset = true\n[[options.categories]]\nid = \"display\"\nlabel = \"Display\"\n{rows}"
        ))
    };
    let row = FPS_ROW.replace("display/frame_rate_limit", "video.frame_rate");
    ok(&flat(&row));
    let m = Manifest::parse(&flat(&row)).unwrap();
    assert_eq!(m.paths.config_style, ConfigStyle::Flat);
    assert_eq!(Manifest::parse(&options(FPS_ROW)).unwrap().paths.config_style, ConfigStyle::Sections);
    // Every key follows the file's style, in both directions.
    refused(&flat(FPS_ROW), "use a key without a section");
    refused(&options(&row), "config_style = \"flat\"");
    refused(
        &with(&format!("{flat_paths}[safe_mode]\nconfig = {{ \"mods/enabled\" = \"0\" }}")),
        "safe_mode.config \"mods/enabled\"",
    );
    ok(&with(&format!("{flat_paths}[safe_mode]\nconfig = {{ \"mods.enabled\" = \"0\" }}")));
    // Flat keys are as strict as sectioned ones, and case variants are refused.
    for bad in ["video frame", "video=1", "video;x", "[video]", "vid\u{e9}o", ""] {
        refused(&flat(&FPS_ROW.replace("display/frame_rate_limit", bad)), "options.categories");
    }
    refused(
        &with(&format!("{flat_paths}[safe_mode]\nconfig = {{ \"Video.Rate\" = \"0\", \"video.rate\" = \"1\" }}")),
        "differ only by case",
    );
    // The style needs the file it describes, and only the two known values exist.
    refused(&with("[paths]\nconfig_style = \"flat\"\n"), "config_style needs paths.config");
    assert!(Manifest::parse(&with("[paths]\nconfig = \"g.ini\"\nconfig_style = \"yaml\"\n")).is_err());
}

#[test]
fn recomplauncher_json_with_flat_keys_imports_a_flat_file() {
    let flat = COMPAT
        .replace("display/fullscreen", "video.fullscreen")
        .replace("display/wide", "video.wide")
        .replace("display/hud", "video.hud")
        .replace("audio/volume", "volume")
        .replace("\"a/b\"", "\"a.b\"")
        .replace("\"a/c\"", "\"a.c\"")
        .replace("game/language", "language");
    let imported = compat::import(&flat).unwrap();
    let m = &imported.manifest;
    assert_eq!(m.paths.config_style, ConfigStyle::Flat);
    let keys: Vec<&str> = m
        .options
        .iter()
        .flat_map(|o| &o.categories)
        .flat_map(|c| &c.rows)
        .flat_map(|r| &r.choices)
        .flat_map(|c| c.set.keys())
        .map(String::as_str)
        .collect();
    assert!(keys.contains(&"video.fullscreen") && keys.contains(&"vsync") && keys.contains(&"language"), "{keys:?}");
    assert!(Manifest::parse(&imported.toml).unwrap().paths.config_style == ConfigStyle::Flat);
    // The sectioned fixture stays sectioned and leaves its one bare key out.
    let sectioned = compat::import(COMPAT).unwrap();
    assert_eq!(sectioned.manifest.paths.config_style, ConfigStyle::Sections);
    assert!(sectioned.notes.iter().any(|n| n.contains("\"vsync\" is not \"section/key\"")), "{:?}", sectioned.notes);
}

const SLIDER_ROW: &str = r#"
[[options.categories.rows]]
id = "volume"
label = "Volume"
kind = "slider"
key = "audio/volume"
min = 0
max = 100
step = 5
default = "100"
"#;

#[test]
fn slider_rows_are_whole_number_ranges() {
    ok(&options(SLIDER_ROW));
    let m = Manifest::parse(&options(SLIDER_ROW)).unwrap();
    let row = &m.options.unwrap().categories[0].rows[0];
    assert_eq!(row.kind, RowKind::Slider);
    assert_eq!(row.slider_values().len(), 21);
    assert_eq!((row.slider_values()[0], row.slider_values()[20]), (0, 100));
    ok(&options(&SLIDER_ROW.replace("min = 0", "min = -50").replace("default = \"100\"", "default = \"-25\"")));
    ok(&options(&SLIDER_ROW.replace("default = \"100\"\n", "")));
    // The range: complete, whole numbers, ordered, on steps, not too many positions or digits.
    refused(&options(&SLIDER_ROW.replace("step = 5\n", "")), "gives min, max and step");
    assert!(Manifest::parse(&options(&SLIDER_ROW.replace("step = 5", "step = 2.5"))).is_err());
    refused(&options(&SLIDER_ROW.replace("min = 0", "min = 100")), "must be below max");
    refused(&options(&SLIDER_ROW.replace("step = 5", "step = 0")), "step");
    refused(&options(&SLIDER_ROW.replace("step = 5", "step = 7")), "multiple of step");
    refused(&options(&SLIDER_ROW.replace("max = 100", "max = 1000").replace("step = 5", "step = 1")), "positions");
    refused(&options(&SLIDER_ROW.replace("max = 100", "max = 2000000")), "stay within");
    // The default is one of the positions, as plain digits.
    for bad in ["33", "105", "0100", "+100", "100.0", " 100", "-0", "loud"] {
        refused(&options(&SLIDER_ROW.replace("default = \"100\"", &format!("default = {bad:?}"))), "default");
    }
    // A key, and nothing of the other kinds.
    refused(&options(&SLIDER_ROW.replace("key = \"audio/volume\"\n", "")), "names the key it writes");
    refused(&options(&SLIDER_ROW.replace("audio/volume", "audio/vol ume")), "key");
    refused(&options(&format!("{SLIDER_ROW}max_length = 3\n")), "only used by kind = \"text\"");
    refused(&options(&format!("{SLIDER_ROW}choices = [{{ id = \"a\", label = \"A\", set = {{ \"a/b\" = \"1\" }} }}]\n")), "no choices");
    refused(&options(&format!("{FPS_ROW}min = 1\n")), "only used by kind = \"slider\"");
    refused(&options(&format!("{TEXT_ROW}step = 1\n")), "only used by kind = \"slider\"");
    // One key belongs to one row.
    refused(&options(&format!("{SLIDER_ROW}{}", SLIDER_ROW.replace("id = \"volume\"", "id = \"volume2\""))), "a key belongs to one row");
}

const WIDE_ROWS: &str = r#"
[[options.categories.rows]]
id = "widescreen"
label = "Widescreen"
default = "on"
choices = [
  { id = "on", label = "Wide", set = { "display/widescreen" = "on" } },
  { id = "off", label = "4:3", set = { "display/widescreen" = "off" } },
]

[[options.categories.rows]]
id = "hud"
label = "HUD"
when = { row = "widescreen", choices = ["on"] }
choices = [
  { id = "edges", label = "At the edges", set = { "display/hud" = "edges" } },
  { id = "centered", label = "Centered", set = { "display/hud" = "centered" } },
]
"#;

#[test]
fn conditional_rows_name_another_row_and_its_choices() {
    ok(&options(WIDE_ROWS));
    let m = Manifest::parse(&options(WIDE_ROWS)).unwrap();
    let when = m.options.unwrap().categories[0].rows[1].when.clone().unwrap();
    assert_eq!((when.row.as_str(), when.choices.as_slice()), ("widescreen", ["on".to_string()].as_slice()));
    ok(&options(&WIDE_ROWS.replace(r#"choices = ["on"]"#, r#"choices = ["on", "off"]"#)));
    // A slider row's positions, as plain digits.
    ok(&options(&format!("{SLIDER_ROW}{}", WIDE_ROWS.replace(r#"row = "widescreen", choices = ["on"]"#, r#"row = "volume", choices = ["50", "100"]"#))));
    refused(
        &options(&format!("{SLIDER_ROW}{}", WIDE_ROWS.replace(r#"row = "widescreen", choices = ["on"]"#, r#"row = "volume", choices = ["33"]"#))),
        "is not a choice of row \"volume\"",
    );
    // The other row: exists, is not this one, is not a text row, has no when of its own.
    refused(&options(&WIDE_ROWS.replace(r#"row = "widescreen""#, r#"row = "nothing""#)), "no row has this id");
    refused(&options(&WIDE_ROWS.replace(r#"row = "widescreen", choices = ["on"]"#, r#"row = "hud", choices = ["edges"]"#)), "cannot depend on itself");
    refused(&options(&format!("{TEXT_ROW}{}", WIDE_ROWS.replace(r#"row = "widescreen", choices = ["on"]"#, r#"row = "title", choices = ["x"]"#))), "choice or slider row");
    let chained = format!("{WIDE_ROWS}{}", FPS_ROW.replace("help = \"30 is the original.\"", "when = { row = \"hud\", choices = [\"edges\"] }"));
    refused(&options(&chained), "has a when of its own");
    // Its choices: at least one, each once, each a choice of that row.
    refused(&options(&WIDE_ROWS.replace(r#"choices = ["on"]"#, "choices = []")), "at least one choice");
    refused(&options(&WIDE_ROWS.replace(r#"choices = ["on"]"#, r#"choices = ["on", "on"]"#)), "given twice");
    refused(&options(&WIDE_ROWS.replace(r#"choices = ["on"]"#, r#"choices = ["Wide"]"#)), "is not a choice of row");
    assert!(Manifest::parse(&options(&WIDE_ROWS.replace(r#"choices = ["on"] }"#, r#"choices = ["on"], key = "x" }"#))).is_err());
}

#[test]
fn recomplauncher_json_conditions_become_when_only_when_exact() {
    let wide = r#"{ "id": "wide", "label": "Widescreen", "choices": [{ "label": "Wide", "set": { "display/wide": "on" } }, { "label": "4:3", "set": { "display/wide": "off" } }], "defaults": { "display/wide": "on" } },
    { "id": "hud", "label": "HUD", "group": "Display", "when": { "display/wide": "on" },"#;
    let json = COMPAT.replace(r#"{ "id": "hud", "label": "HUD", "group": "Display", "when": { "display/wide": "on" },"#, wide);
    let imported = compat::import(&json).unwrap();
    let rows: Vec<&OptionRow> = imported.manifest.options.iter().flat_map(|o| &o.categories).flat_map(|c| &c.rows).collect();
    let hud = rows.iter().find(|r| r.id == "hud").unwrap_or_else(|| panic!("{:?}", imported.notes));
    let when = hud.when.as_ref().unwrap();
    assert_eq!((when.row.as_str(), when.choices.as_slice()), ("wide", ["c1".to_string()].as_slice()));
    // A value no choice writes, two keys, a key no single-key row writes: left out with a note.
    for (from, to) in [
        (r#""when": { "display/wide": "on" }"#, r#""when": { "display/wide": "ON" }"#),
        (r#""when": { "display/wide": "on" }"#, r#""when": { "display/wide": "on", "display/fullscreen": "true" }"#),
        (r#""when": { "display/wide": "on" }"#, r#""when": { "display/other": "on" }"#),
        (r#""when": { "display/wide": "on" }"#, r#""when": { "display/wide": 1 }"#),
    ] {
        let imported = compat::import(&json.replace(from, to)).unwrap();
        let rows: Vec<&OptionRow> = imported.manifest.options.iter().flat_map(|o| &o.categories).flat_map(|c| &c.rows).collect();
        assert!(!rows.iter().any(|r| r.id == "hud"), "{to}");
        assert!(rows.iter().any(|r| r.id == "wide"), "{to}");
        assert!(imported.notes.iter().any(|n| n.contains("\"HUD\"") && n.contains("when:")), "{to}: {:?}", imported.notes);
    }
    // A condition on a slider row names its position.
    let on_volume = json.replace(r#""when": { "display/wide": "on" }"#, r#""when": { "audio/volume": "50" }"#).replace(
        r#""slider": { "key": "audio/volume", "min": 0, "max": 100, "step": 5 } }"#,
        r#""slider": { "key": "audio/volume", "min": 0, "max": 100, "step": 5, "format": "%g" } }"#,
    );
    let imported = compat::import(&on_volume).unwrap();
    let hud = imported.manifest.options.iter().flat_map(|o| &o.categories).flat_map(|c| &c.rows).find(|r| r.id == "hud").cloned();
    let when = hud.unwrap_or_else(|| panic!("{:?}", imported.notes)).when.unwrap();
    assert_eq!((when.row.as_str(), when.choices.as_slice()), ("volume", ["50".to_string()].as_slice()));
}

#[test]
fn slider_numbers_are_plain_digits() {
    for (text, n) in [("0", Some(0)), ("100", Some(100)), ("-5", Some(-5)), ("1000000", Some(1_000_000))] {
        assert_eq!(parse_slider_number(text), n, "{text}");
    }
    for bad in ["", "-", "-0", "007", "+1", "1.0", "1e3", " 1", "1 ", "12345678", "\u{663}"] {
        assert_eq!(parse_slider_number(bad), None, "{bad:?}");
    }
}

#[test]
fn recomplauncher_json_sliders_become_slider_rows_only_when_exact() {
    let with_format = |format: &str| {
        COMPAT.replace(
            r#""slider": { "key": "audio/volume", "min": 0, "max": 100, "step": 5 } }"#,
            &format!(r#""slider": {{ "key": "audio/volume", "min": 0, "max": 100, "step": 5{format} }}, "defaults": {{ "audio/volume": "80" }} }}"#),
        )
    };
    for format in ["%.0f", "%g", "%d"] {
        let imported = compat::import(&with_format(&format!(", \"format\": \"{format}\""))).unwrap();
        let row = imported.manifest.options.iter().flat_map(|o| &o.categories).flat_map(|c| &c.rows).find(|r| r.id == "volume");
        let row = row.unwrap_or_else(|| panic!("{format}: {:?}", imported.notes));
        assert_eq!((row.kind, row.key.as_deref(), row.default.as_deref()), (RowKind::Slider, Some("audio/volume"), Some("80")));
        assert_eq!(row.slider_values().len(), 21);
    }
    // Formats that may write decimals, no format, or a fractional range: left out with a note.
    for slider in [
        r#""slider": { "key": "audio/volume", "min": 0, "max": 100, "step": 5, "format": "%.2f" } }"#,
        r#""slider": { "key": "audio/volume", "min": 0, "max": 1, "step": 0.1, "format": "%g" } }"#,
    ] {
        let json = COMPAT.replace(r#""slider": { "key": "audio/volume", "min": 0, "max": 100, "step": 5 } }"#, slider);
        let imported = compat::import(&json).unwrap();
        assert!(!imported.manifest.options.iter().flat_map(|o| &o.categories).flat_map(|c| &c.rows).any(|r| r.id == "volume"));
        assert!(imported.notes.iter().any(|n| n.contains("Volume") && n.contains("slider")), "{:?}", imported.notes);
    }
    let plain = compat::import(COMPAT).unwrap();
    assert!(plain.notes.iter().any(|n| n.contains("number format None")), "{:?}", plain.notes);
}

const STEPS: &str = r#"
[[inputs]]
id = "game"
label = "Disc"
kinds = ["file"]
extensions = ["iso"]
[[inputs]]
id = "dlc"
label = "Extra folder"
kinds = ["file", "folder"]
extensions = ["zip"]
[prepare]
label = "Preparing"
[[prepare.steps]]
id = "code"
label = "Game code"
args = ["--prepare=code", "--disc={input:game}"]
done = ["{data}/code.ok"]
stamp = ["{input:game}", "{game_dir}/data/main.pak"]
[[prepare.steps]]
id = "shaders"
label = "Shaders"
args = ["--prepare=shaders"]
done = ["{data}/shaders.ok"]
"#;

#[test]
fn preparation_steps_have_their_own_arguments_results_and_stamps() {
    ok(&with(STEPS));
    let m = Manifest::parse(&with(STEPS)).unwrap();
    let p = m.prepare.unwrap();
    assert!(p.args.is_empty() && p.done.is_empty());
    assert_eq!(p.steps.len(), 2);
    assert_eq!(p.steps[0].stamp, ["{input:game}", "{game_dir}/data/main.pak"]);
    assert!(p.steps[1].stamp.is_empty());
    // Not mixed with the single step, nor with per-system arguments that would replace each
    // step's own.
    refused(&with(&STEPS.replace("label = \"Preparing\"", "label = \"Preparing\"\nargs = [\"--prepare\"]")), "with steps, give args and done in each step");
    refused(&with(&STEPS.replace("label = \"Preparing\"", "label = \"Preparing\"\ndone = [\"{data}/x\"]")), "with steps, give args and done in each step");
    refused(
        &with(&STEPS.replace("[prepare]\n", "[prepare]\nwindows = { program = [\"Demo.exe\"], args = [\"--x\"] }\n")),
        "prepare.windows.args: with steps",
    );
    ok(&with(&STEPS.replace("[prepare]\n", "[prepare]\nwindows = { program = [\"Demo.exe\"] }\n")));
    // Ids, labels, results.
    refused(&with(&STEPS.replace("id = \"shaders\"", "id = \"code\"")), "is used twice");
    refused(&with(&STEPS.replace("id = \"shaders\"", "id = \"Shaders!\"")), "lower-case");
    refused(&with(&STEPS.replace("label = \"Shaders\"", "label = \"\"")), "prepare.steps[1].label: missing");
    refused(&with(&STEPS.replace("done = [\"{data}/shaders.ok\"]", "done = []")), "list the files that exist once this step succeeded");
    refused(&with(&STEPS.replace("{data}/shaders.ok", "../shaders.ok")), "prepare.steps[1].done");
    refused(&with(&STEPS.replace("--prepare=shaders", "--x={input:nothing}")), "names no [[inputs]] entry");
    assert!(Manifest::parse(&with(&STEPS.replace("done = [\"{data}/shaders.ok\"]", "done = [\"{data}/shaders.ok\"]\nrun = \"cmd\""))).is_err());
    // Stamps: file inputs, or files in the game's own folders; each once.
    for bad in ["{input:dlc}", "{input:nothing}", "{home}/x", "{appdata}/x", "{data}", "../x", "{input:game}/x"] {
        let text = with(&STEPS.replace("\"{game_dir}/data/main.pak\"", &format!("{bad:?}")));
        assert!(!problems(&text).is_empty(), "{bad}");
    }
    refused(&with(&STEPS.replace("\"{game_dir}/data/main.pak\"", "\"{input:game}\"")), "listed twice");
    ok(&with(&STEPS.replace("\"{game_dir}/data/main.pak\"", "\"data/main.pak\", \"{data}/cache/x.bin\"")));
    let many: Vec<String> = (0..=MAX_STAMP_FILES).map(|i| format!("\"{{data}}/f{i}\"")).collect();
    refused(&with(&STEPS.replace("\"{game_dir}/data/main.pak\"", &many.join(", "))), "at most");
    let step = "[[prepare.steps]]\nid = \"sN\"\nlabel = \"S\"\ndone = [\"{data}/sN\"]\n";
    let steps: String = (0..=MAX_PREPARE_STEPS).map(|i| step.replace("sN", &format!("s{i}"))).collect();
    refused(&with(&format!("{}{steps}", STEPS.split("[[prepare.steps]]").next().unwrap())), "at most 16 steps");
    // Without steps, the single step still needs its results.
    refused(&with("[prepare]\nlabel = \"P\"\nargs = [\"--p\"]\n"), "prepare.done");
}

#[test]
fn preparation_may_ask_for_free_space() {
    let m = Manifest::parse(&with(&STEPS.replace("label = \"Preparing\"", "label = \"Preparing\"\nspace_mb = 4096"))).unwrap();
    assert_eq!(m.prepare.unwrap().space_mb, Some(4096));
    for bad in ["0", "10000001", "-1", "1.5", "\"4096\""] {
        let text = with(&STEPS.replace("label = \"Preparing\"", &format!("label = \"Preparing\"\nspace_mb = {bad}")));
        assert!(!problems(&text).is_empty(), "{bad}");
    }
}

const COMPONENT: &str = r#"
[[components]]
id = "hd_textures"
label = "HD textures"
description = "Sharper textures."
url = "https://github.com/owner/pack/releases/download/v1.0/hd-textures.zip"
size = 1048576
sha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
folder = "{game_dir}/addons/hd"
license = "LICENSE.txt"
gpu = ["nvidia"]
"#;

#[test]
fn components_are_pinned_github_downloads_into_folders_of_their_own() {
    let m = Manifest::parse(&with(COMPONENT)).unwrap();
    let c = &m.components[0];
    assert_eq!((c.id.as_str(), c.size, c.gpu.as_slice()), ("hd_textures", 1048576, &["nvidia".to_string()][..]));
    assert_eq!(component_file_name(&c.url), Some("hd-textures.zip"));
    Manifest::parse(&with(&COMPONENT.replace("{game_dir}/addons/hd", "{data}/addons/hd"))).unwrap();

    let refused = |from: &str, to: &str| {
        let text = with(&COMPONENT.replace(from, to));
        assert!(!problems(&text).is_empty(), "accepted {to}");
    };
    // Only GitHub release downloads over HTTPS.
    for url in [
        "http://github.com/owner/pack/releases/download/v1.0/hd-textures.zip",
        "https://example.com/hd-textures.zip",
        "https://github.com.evil.org/owner/pack/releases/download/v1.0/hd.zip",
        "https://github.com/owner/pack/releases/download/v1.0/../hd.zip",
        "https://github.com/owner/pack/releases/download/v1.0/hd.zip?x=1",
        "https://github.com/owner/pack/archive/v1.0.zip",
        "https://user@github.com/owner/pack/releases/download/v1.0/hd.zip",
    ] {
        refused("https://github.com/owner/pack/releases/download/v1.0/hd-textures.zip", url);
    }
    for (from, to) in [
        ("size = 1048576", "size = 0"),
        ("size = 1048576", "size = 17179869185"),
        ("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", "0123"),
        ("id = \"hd_textures\"", "id = \"HD\""),
        ("label = \"HD textures\"", "label = \"\""),
        ("license = \"LICENSE.txt\"", "license = \"../LICENSE.txt\""),
        ("license = \"LICENSE.txt\"", "license = \"{game_dir}/LICENSE.txt\""),
        ("gpu = [\"nvidia\"]", "gpu = [\"voodoo\"]"),
        ("gpu = [\"nvidia\"]", "gpu = [\"amd\", \"amd\"]"),
        // The folder: a sub-folder of the game's or its data folder, holding nothing of the game.
        ("{game_dir}/addons/hd", "{game_dir}"),
        ("{game_dir}/addons/hd", "{game_dir}/."),
        ("{game_dir}/addons/hd", "{game_dir}/../hd"),
        ("{game_dir}/addons/hd", "{game_dir}/.recomp-hub/hd"),
        ("{game_dir}/addons/hd", "{config}/hd"),
        ("{game_dir}/addons/hd", "/opt/hd"),
        ("{game_dir}/addons/hd", "{game_dir}/user"),
        // Something the program must find.
        ("{game_dir}/addons/hd", "{game_dir}/Demo.exe"),
        ("url =", "command = \"run\"\nurl ="),
    ] {
        refused(from, to);
    }
    // Two components: unique ids, folders apart.
    let second = COMPONENT.replace("hd-textures.zip", "other.zip");
    assert!(!problems(&with(&format!("{COMPONENT}{second}"))).is_empty(), "same id twice");
    let second = second.replace("hd_textures", "other");
    assert!(!problems(&with(&format!("{COMPONENT}{second}"))).is_empty(), "same folder twice");
    let nested = second.replace("{game_dir}/addons/hd", "{game_dir}/addons/hd/more");
    assert!(!problems(&with(&format!("{COMPONENT}{nested}"))).is_empty(), "nested folders");
    let apart = second.replace("{game_dir}/addons/hd", "{game_dir}/addons/other");
    Manifest::parse(&with(&format!("{COMPONENT}{apart}"))).unwrap();
    // A component folder may not hold the settings file or the mods folder.
    let config = with(&format!("[paths]\nconfig = \"{{game_dir}}/addons/hd/game.ini\"\n{COMPONENT}"));
    assert!(problems(&config).iter().any(|p| p.contains("paths.config")), "{:?}", problems(&config));
    let mods = with(&format!("[paths]\nmods = \"{{game_dir}}/addons\"\n{COMPONENT}"));
    Manifest::parse(&mods).unwrap();
    let mods = with(&format!("[paths]\nmods = \"{{game_dir}}/addons/hd/mods\"\n{COMPONENT}"));
    assert!(problems(&mods).iter().any(|p| p.contains("paths.mods")), "{:?}", problems(&mods));
    // At most 16.
    let many: String = (0..17)
        .map(|i| COMPONENT.replace("hd_textures", &format!("c{i}")).replace("{game_dir}/addons/hd", &format!("{{game_dir}}/addons/c{i}")))
        .collect();
    assert!(problems(&with(&many)).iter().any(|p| p.contains("at most 16")));
}

#[test]
fn install_folder_is_one_plain_name() {
    let m = Manifest::parse(&with("[install]\nfolder = \"Demo Game\"")).unwrap();
    assert_eq!(m.install.unwrap().folder, "Demo Game");
    assert!(Manifest::parse(MINIMAL).unwrap().install.is_none());
    for bad in ["", "a/b", "..", ".hidden", "C:", "a\\\\b", "NUL", "FILES~1", "ends.", "{data}", "x?"] {
        assert!(!problems(&with(&format!("[install]\nfolder = \"{bad}\""))).is_empty(), "{bad:?}");
    }
    assert!(!problems(&with("[install]\nfolder = \"D\"\nrun = \"setup.exe\"")).is_empty());
}

#[test]
fn menu_style_and_fonts() {
    let m = Manifest::parse(&with(
        "[theme]\ncorners = \"square\"\nselection = \"bar\"\ncapitals = true\n[artwork]\nfont = \"assets/menu.otf\"\n[artwork.prepared]\nfont = \"{data}/launcher/font.ttf\"",
    ))
    .unwrap();
    assert_eq!((m.theme.corners, m.theme.selection, m.theme.capitals), (Corners::Square, Selection::Bar, true));
    let plain = Manifest::parse(MINIMAL).unwrap().theme;
    assert_eq!((plain.corners, plain.selection, plain.capitals), (Corners::Round, Selection::Plate, false));
    for bad in [
        "[theme]\ncorners = \"spiky\"",
        "[theme]\nselection = \"blink\"",
        "[artwork]\nfont = \"../x.ttf\"",
        "[artwork]\nfont = \"menu.exe\"",
        "[artwork.prepared]\nfont = \"{home}/font.ttf\"",
        "[artwork.prepared]\nfont = \"{data}/font.fon\"",
    ] {
        assert!(!problems(&with(bad)).is_empty(), "{bad}");
    }
}

// ---- button rows ([options.buttons], kind = "button") ----

const BUTTON_ROWS: &str = r#"
[[options.categories.rows]]
id = "jump"
label = "Jump"
kind = "button"
key = "controller/jump"
default = "a"
[[options.categories.rows]]
id = "aim"
label = "Aim"
kind = "button"
key = "controller/aim"
default = "lt"
"#;

fn button_words(words: &str) -> String {
    options(BUTTON_ROWS).replace("reset = true\n", &format!("reset = true\nbuttons = {{ {words} }}\n"))
}

#[test]
fn button_rows_name_a_key_and_a_known_button() {
    let m = Manifest::parse(&options(BUTTON_ROWS)).unwrap();
    assert_eq!(m.options.unwrap().pad_buttons().len(), PAD_BUTTONS.len());
    ok(&options(BUTTON_ROWS));
    refused(&options(BUTTON_ROWS).replace("default = \"a\"\n", ""), "names the button the game starts with");
    refused(&options(BUTTON_ROWS).replace("default = \"a\"", "default = \"guide\""), "not one of the game's controller buttons");
    refused(&options(BUTTON_ROWS).replace("key = \"controller/jump\"\n", ""), "names the key it writes");
    refused(&options(BUTTON_ROWS).replace("controller/aim", "controller/jump"), "a key belongs to one row");
    refused(&options(BUTTON_ROWS).replace("\"Jump\"", &format!("{:?}", "x".repeat(41))), "at most 40");
    refused(&options(BUTTON_ROWS).replace("default = \"a\"", "default = \"a\"\nmin = 1"), "min");
    refused(&options(BUTTON_ROWS).replace("default = \"a\"", "default = \"a\"\nwhen = { row = \"aim\", choices = [\"a\"] }"), "always applies");
}

#[test]
fn button_words_are_known_buttons_with_different_values() {
    let good = button_words("a = \"0\", b = \"1\", lt = \"LTrigger\"");
    ok(&good);
    let o = Manifest::parse(&good).unwrap().options.unwrap();
    assert_eq!(o.pad_buttons(), [("a", "0".to_string()), ("b", "1".to_string()), ("lt", "LTrigger".to_string())]);
    refused(&button_words("a = \"0\", lt = \"1\", guide = \"2\""), "is not a controller button");
    refused(&button_words("a = \"pad\", lt = \"PAD\""), "have the same value");
    refused(&button_words("a = \"0\", b = \"1\""), "not one of the game's controller buttons");
    refused(&button_words("a = \"\", lt = \"1\""), "options.buttons.a");
    refused(&options(FPS_ROW).replace("reset = true\n", "reset = true\nbuttons = { a = \"0\", b = \"1\" }\n"), "only used by kind");
}
