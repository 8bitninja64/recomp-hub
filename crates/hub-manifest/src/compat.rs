//! Reading a game's `recomplauncher.json` (format 1) as a Recomp Hub manifest
//! (docs/MANIFEST.md "Imported: recomplauncher.json").
//!
//! Several recompilations already publish this JSON file: their inputs and known dumps, the
//! programs that start and prepare the game, their INI settings file and settings rows. Recomp
//! Hub uses it when a game folder has no `recomp-hub.toml`. The file is untrusted data like a
//! manifest: it is translated into the same TOML structure and then checked by
//! [`Manifest::validate`] with every rule of a hand-written manifest.
//!
//! Only parts whose meaning is certain are translated. Everything else is left out and listed
//! in [`Imported::notes`] (never guessed): sliders with a fractional range, conditions (`when`)
//! that are not the one key of another row, custom actions, disc-ID checks (the game checks its
//! own disc), system requirements and exit-code texts.
//!
//! In this format `{data}` is a folder the launcher gives the game through the environment
//! variable `RECOMPLAUNCHER_DATA`. Recomp Hub does the same: an imported game gets its own data
//! folder in Recomp Hub's folder, so the game, its settings file and Recomp Hub agree on where
//! everything is. `{install}` is the game folder.

use crate::{Error, Manifest, MAX_MANIFEST_BYTES};
use serde_json::Value as Json;
use toml::{Table, Value};

/// The file name in a game folder.
pub const FILE_NAME: &str = "recomplauncher.json";

/// The environment variable that tells such a game its data folder.
pub const DATA_ENV: &str = "RECOMPLAUNCHER_DATA";

/// A manifest read from `recomplauncher.json`, and what was left out.
#[derive(Debug, Clone)]
pub struct Imported {
    pub manifest: Manifest,
    /// The TOML Recomp Hub built (a starting point for a hand-written `recomp-hub.toml`).
    pub toml: String,
    /// Parts of the file that were not used, in plain English for the log and Diagnostics.
    pub notes: Vec<String>,
}

/// Reads `<dir>/recomplauncher.json`.
pub fn load(path: &std::path::Path) -> Result<Imported, Error> {
    use std::io::Read;
    let read_error = |source| Error::Read { path: path.display().to_string(), source };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_MANIFEST_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(read_error)?;
    let text = String::from_utf8(bytes).map_err(|e| read_error(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
    import(&text)
}

/// Translates the JSON text; fails when it is not format 1 or the result is not a valid manifest.
pub fn import(text: &str) -> Result<Imported, Error> {
    if text.len() > MAX_MANIFEST_BYTES {
        return Err(Error::Invalid(vec![format!("{FILE_NAME} is larger than {} KB", MAX_MANIFEST_BYTES / 1024)]));
    }
    let json: Json = serde_json::from_str(text).map_err(|e| Error::Syntax(format!("{FILE_NAME}: {e}")))?;
    let mut notes = Vec::new();
    let table = translate(&json, &mut notes)?;
    let toml = toml::to_string(&table).map_err(|e| Error::Syntax(e.to_string()))?;
    let manifest: Manifest = Value::Table(table).try_into().map_err(|e: toml::de::Error| Error::Syntax(format!("{FILE_NAME}: {e}")))?;
    let problems = manifest.validate();
    if !problems.is_empty() {
        return Err(Error::Invalid(problems.into_iter().map(|p| format!("{FILE_NAME}: {p}")).collect()));
    }
    Ok(Imported { manifest, toml, notes })
}

fn s(v: impl Into<String>) -> Value {
    Value::String(v.into())
}

fn text<'a>(j: &'a Json, key: &str) -> Option<&'a str> {
    j.get(key).and_then(Json::as_str)
}

fn strings(j: Option<&Json>) -> Vec<String> {
    j.and_then(Json::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// `{install}` is the game folder; every other placeholder is kept for the manifest's own
/// validation (which refuses unknown ones).
fn template(t: &str) -> String {
    t.replace("{install}", "{game_dir}")
}

/// A lower-case identifier from free text: `Demo Game: Remix` -> `demo-game-remix`.
fn slug(text: &str, sep: char, max: usize) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with(sep) {
            out.push(sep);
        }
    }
    let mut out: String = out.trim_end_matches(sep).chars().take(max).collect();
    while out.ends_with(sep) {
        out.pop();
    }
    out
}

/// Splits program candidates by system: `.exe` for Windows, anything else for Linux.
/// Scripts are kept in the Linux or Windows list so validation names them (they are refused).
fn programs(list: &[String]) -> (Vec<String>, Vec<String>) {
    let lower = |p: &String| p.to_ascii_lowercase();
    let windows: Vec<String> = list.iter().filter(|p| [".exe", ".cmd", ".bat"].iter().any(|e| lower(p).ends_with(e))).cloned().collect();
    let linux: Vec<String> = list.iter().filter(|p| !windows.contains(p)).cloned().collect();
    (windows, linux)
}

fn program_tables(t: &mut Table, list: &[String]) {
    let (windows, linux) = programs(list);
    for (system, list) in [("windows", windows), ("linux", linux)] {
        if !list.is_empty() {
            let mut p = Table::new();
            p.insert("program".into(), Value::Array(list.into_iter().map(s).collect()));
            t.insert(system.into(), Value::Table(p));
        }
    }
}

fn first_path(j: &Json, folder: &str) -> Option<String> {
    j.get("folders")?.get(folder)?.as_array()?.first()?.get("path")?.as_str().map(template)
}

fn translate(j: &Json, notes: &mut Vec<String>) -> Result<Table, Error> {
    let invalid = |m: String| Error::Invalid(vec![format!("{FILE_NAME}: {m}")]);
    match j.get("format").and_then(Json::as_u64) {
        Some(1) => {}
        Some(n) => return Err(invalid(format!("format {n} is not supported (Recomp Hub reads format 1)"))),
        None => return Err(invalid("\"format\" is missing".into())),
    }
    let name = text(j, "name").ok_or_else(|| invalid("\"name\" is missing".into()))?;
    let id = slug(name, '-', 64);
    let mut m = Table::new();
    m.insert("schema".into(), Value::Integer(1));
    let mut game = Table::new();
    game.insert("id".into(), s(&id));
    game.insert("name".into(), s(name));
    m.insert("game".into(), Value::Table(game));

    // [launch]
    let start = j.get("start").ok_or_else(|| invalid("\"start\" is missing".into()))?;
    let mut launch = Table::new();
    program_tables(&mut launch, &strings(start.get("program")));
    launch.insert("args".into(), Value::Array(strings(start.get("args")).iter().map(|a| s(template(a))).collect()));
    let mut env = Table::new();
    env.insert(DATA_ENV.into(), s("{data}"));
    launch.insert("env".into(), Value::Table(env));
    if start.get("env").is_some() {
        notes.push("start.env: not used (only the data folder is passed to the game)".into());
    }
    m.insert("launch".into(), Value::Table(launch));

    // [paths]: the game's data folder is its own folder inside Recomp Hub's data.
    let mut paths = Table::new();
    let mut data = Table::new();
    data.insert("windows".into(), s(format!("{{appdata}}/RecompHub/game-data/{id}")));
    data.insert("linux".into(), s(format!("{{xdg_data}}/recomp-hub/game-data/{id}")));
    paths.insert("data".into(), Value::Table(data));
    let mut config_written = false;
    if let Some(configs) = j.get("config").and_then(Json::as_array) {
        for (i, c) in configs.iter().enumerate() {
            let path = c.get("file").and_then(Json::as_array).and_then(|f| f.first()).and_then(|f| text(f, "path"));
            match (i, text(c, "format"), path) {
                (0, Some("ini"), Some(path)) => {
                    paths.insert("config".into(), s(template(path)));
                    config_written = true;
                }
                _ => notes.push(format!("config[{i}]: only the first INI settings file is used")),
            }
            if c.get("game_path").is_some() {
                notes.push(format!("config[{i}].game_path: not used"));
            }
        }
    }
    // A file without sections: the rows' keys name no section (`video.fullscreen`).
    let flat = config_written && flat_keys(j);
    if flat {
        paths.insert("config_style".into(), s("flat"));
    }
    for (folder, key) in [("saves", "saves"), ("logs", "logs"), ("mods", "mods"), ("cache", "cache")] {
        if let Some(p) = first_path(j, folder) {
            paths.insert(key.into(), s(p));
        }
    }
    if !paths.contains_key("saves")
        && let Some(p) = strings(j.get("saves")).into_iter().find(|p| !p.rsplit('/').next().unwrap_or("").contains('.'))
    {
        paths.insert("saves".into(), s(template(&p)));
    }
    m.insert("paths".into(), Value::Table(paths));

    // [[inputs]]
    let mut inputs = Vec::new();
    for (i, input) in j.get("inputs").and_then(Json::as_array).into_iter().flatten().enumerate() {
        let mut t = Table::new();
        let id = text(input, "id").unwrap_or("game");
        t.insert("id".into(), s(id));
        t.insert("label".into(), s(text(input, "label").unwrap_or(id)));
        if let Some(help) = text(input, "help") {
            t.insert("help".into(), s(help));
        }
        let mut kinds = Vec::new();
        let mut extensions = Vec::new();
        for f in input.get("formats").and_then(Json::as_array).into_iter().flatten() {
            match text(f, "type") {
                Some("file") => {
                    kinds.push(s("file"));
                    extensions.extend(strings(f.get("extensions")).into_iter().map(|e| e.trim_start_matches('.').to_ascii_lowercase()));
                }
                Some("folder") => kinds.push(s("folder")),
                other => notes.push(format!("inputs[{i}].formats: type {other:?} not used")),
            }
        }
        kinds.dedup();
        t.insert("kinds".into(), Value::Array(kinds));
        t.insert("extensions".into(), Value::Array(extensions.into_iter().map(s).collect()));
        let mut known = Vec::new();
        for d in input.get("dumps").and_then(Json::as_array).into_iter().flatten() {
            let mut k = Table::new();
            k.insert("name".into(), s(text(d, "name").unwrap_or("Known copy")));
            if let Some(size) = d.get("size").and_then(Json::as_u64).and_then(|n| i64::try_from(n).ok()) {
                k.insert("size".into(), Value::Integer(size));
            }
            for key in ["crc32", "sha256"] {
                if let Some(v) = text(d, key) {
                    k.insert(key.into(), s(v.to_ascii_lowercase()));
                }
            }
            known.push(Value::Table(k));
        }
        if !known.is_empty() {
            t.insert("known".into(), Value::Array(known));
        }
        if input.get("check").is_some() {
            notes.push(format!("inputs[{i}].check: not checked by Recomp Hub (the game checks its own files when it prepares)"));
        }
        inputs.push(Value::Table(t));
    }
    let has_inputs = !inputs.is_empty();
    m.insert("inputs".into(), Value::Array(inputs));

    // [prepare]
    let mut has_prepare = false;
    if let Some(p) = j.get("prepare") {
        let mut t = Table::new();
        program_tables(&mut t, &strings(p.get("program")));
        t.insert("args".into(), Value::Array(strings(p.get("args")).iter().map(|a| s(template(a))).collect()));
        t.insert("label".into(), s(text(p, "label").unwrap_or("Preparing the game")));
        t.insert("done".into(), Value::Array(strings(p.get("done")).iter().map(|d| s(template(d))).collect()));
        // The game's progress output is not known to follow Recomp Hub's protocol.
        t.insert("progress".into(), s("none"));
        for key in ["env", "keeps_copy"] {
            if p.get(key).is_some() {
                notes.push(format!("prepare.{key}: not used"));
            }
        }
        m.insert("prepare".into(), Value::Table(t));
        has_prepare = true;
    }

    // [options] from "settings"
    if let Some(options) = settings(j, config_written, flat, notes) {
        m.insert("options".into(), Value::Table(options));
    }

    // [diagnostics] and [features]
    let mut features = Table::new();
    features.insert("first_time_setup".into(), Value::Boolean(has_inputs || has_prepare));
    if let Some(repo) = text(j, "repo").filter(|r| r.split('/').count() == 2 && r.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))) {
        let mut d = Table::new();
        d.insert("issues_url".into(), s(format!("https://github.com/{repo}/issues")));
        m.insert("diagnostics".into(), Value::Table(d));
        features.insert("diagnostics".into(), Value::Boolean(true));
        notes.push("repo: used for the issues link only; updates are left to the game itself".into());
    }
    m.insert("features".into(), Value::Table(features));

    for key in ["actions", "system", "exit_codes", "groups"] {
        if j.get(key).is_some() {
            notes.push(format!("{key}: not used"));
        }
    }
    Ok(m)
}

/// Adds `row` to the category of `group` (made when new); false when there are already as many
/// categories as allowed.
fn add_to_group(categories: &mut Vec<(String, String, Vec<Value>)>, group: &str, row: Table) -> bool {
    if let Some(c) = categories.iter_mut().find(|c| c.1 == group) {
        c.2.push(Value::Table(row));
        return true;
    }
    if categories.len() == super::MAX_OPTION_CATEGORIES {
        return false;
    }
    let mut cid = slug(group, '_', 60);
    if cid.is_empty() || categories.iter().any(|c| c.0 == cid) {
        cid = format!("group_{}", categories.len() + 1);
    }
    categories.push((cid, group.to_string(), vec![Value::Table(row)]));
    true
}

/// Turns each `when` (`{"key": "value"}`) into `when = { row, choices }`: the key must be the
/// only key of another imported row without a `when` of its own, and the value must be exactly
/// what some of its choices write. Rows whose condition cannot be translated are left out
/// (with a note), and so are categories left empty.
fn resolve_conditions(categories: &mut Vec<(String, String, Vec<Value>)>, pending: Vec<(String, String, Json)>, notes: &mut Vec<String>) {
    let dependent: std::collections::HashSet<&str> = pending.iter().map(|(id, _, _)| id.as_str()).collect();
    // key -> (row id, value -> choice ids), for rows that write exactly one key.
    let mut owners: std::collections::HashMap<String, (String, Vec<(String, String)>)> = std::collections::HashMap::new();
    for row in categories.iter().flat_map(|c| &c.2).filter_map(Value::as_table) {
        let id = row.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
        if dependent.contains(id.as_str()) {
            continue;
        }
        if row.get("kind").and_then(Value::as_str) == Some("slider") {
            let key = row.get("key").and_then(Value::as_str).unwrap_or_default().to_string();
            let int = |k: &str| row.get(k).and_then(Value::as_integer).unwrap_or_default();
            let (min, max, step) = (int("min"), int("max"), int("step").max(1));
            let values = (0..=(max - min) / step).map(|i| (min + i * step).to_string()).map(|v| (v.clone(), v)).collect();
            owners.insert(key, (id, values));
            continue;
        }
        let mut values = Vec::new();
        let mut key: Option<String> = None;
        let mut single = true;
        for c in row.get("choices").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_table) {
            let set = c.get("set").and_then(Value::as_table);
            match set.map(|t| t.iter().collect::<Vec<_>>()).as_deref() {
                Some([(k, v)]) if key.as_deref().is_none_or(|known| known == k.as_str()) => {
                    key = Some(k.to_string());
                    values.push((v.as_str().unwrap_or_default().to_string(), c.get("id").and_then(Value::as_str).unwrap_or_default().to_string()));
                }
                _ => single = false,
            }
        }
        if let (true, Some(key)) = (single, key) {
            owners.insert(key, (id, values));
        }
    }
    let mut drop = std::collections::HashSet::new();
    for (id, at, when) in pending {
        let resolved = match when.as_object().map(|m| m.iter().collect::<Vec<_>>()).as_deref() {
            Some([(key, Json::String(value))]) => match owners.get(key.as_str()) {
                Some((owner, values)) => {
                    let choices: Vec<Value> = values.iter().filter(|(v, _)| v == value).map(|(_, c)| s(c)).collect();
                    if choices.is_empty() {
                        Err(format!("when: \"{value}\" is not a value that row \"{owner}\" writes"))
                    } else {
                        let mut t = Table::new();
                        t.insert("row".into(), s(owner));
                        t.insert("choices".into(), Value::Array(choices));
                        Ok(t)
                    }
                }
                None => Err(format!("when: \"{key}\" is not the only key of another imported row without a when")),
            },
            _ => Err("when: not one key with one text value".into()),
        };
        match resolved {
            Ok(t) => {
                if let Some(row) = categories.iter_mut().flat_map(|c| c.2.iter_mut()).filter_map(Value::as_table_mut).find(|r| r.get("id").and_then(Value::as_str) == Some(id.as_str())) {
                    row.insert("when".into(), Value::Table(t));
                }
            }
            Err(why) => {
                notes.push(format!("{at}: {why}"));
                drop.insert(id);
            }
        }
    }
    for c in categories.iter_mut() {
        c.2.retain(|r| !r.get("id").and_then(Value::as_str).is_some_and(|id| drop.contains(id)));
    }
    categories.retain(|c| !c.2.is_empty());
}

/// Formats that write a whole number as plain digits (with whole-number ranges only).
const SLIDER_FORMATS: &[&str] = &["%.0f", "%g", "%d", "%i"];

/// A slider as a `kind = "slider"` row (without id, label and help), or why it is left out.
fn slider_row(r: &Json, slider: &Json, flat: bool) -> Result<Table, String> {
    let key = text(slider, "key").ok_or("a slider without a key")?;
    if !super::is_config_key(key) || key.contains('/') == flat {
        let form = if flat { "a key without a section, like the other rows" } else { "\"section/key\"" };
        return Err(format!("key \"{key}\" is not {form}"));
    }
    let whole = |name: &str| -> Option<i64> {
        let v = slider.get(name)?;
        v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0 && f.abs() <= 1e6).map(|f| f as i64))
    };
    let (Some(min), Some(max), Some(step)) = (whole("min"), whole("max"), whole("step")) else {
        return Err("the slider's range is not in whole numbers".into());
    };
    match text(slider, "format") {
        Some(f) if SLIDER_FORMATS.contains(&f) => {}
        other => return Err(format!("the slider's number format {other:?} is not one that writes plain whole numbers")),
    }
    let mut row = Table::new();
    row.insert("kind".into(), s("slider"));
    row.insert("key".into(), s(key));
    row.insert("min".into(), Value::Integer(min));
    row.insert("max".into(), Value::Integer(max));
    row.insert("step".into(), Value::Integer(step));
    if let Some(default) = r.get("defaults").and_then(|d| d.get(key)).and_then(Json::as_str)
        && super::parse_slider_number(default).is_some()
    {
        row.insert("default".into(), s(default));
    }
    Ok(row)
}

/// Whether the settings rows write a file without sections: some row sets keys, and no key
/// names a section. Mixed files are read as sectioned, and their bare keys are left out.
fn flat_keys(j: &Json) -> bool {
    let mut keys: Vec<&str> = Vec::new();
    for r in j.get("settings").and_then(Json::as_array).into_iter().flatten() {
        for c in r.get("choices").and_then(Json::as_array).into_iter().flatten() {
            keys.extend(c.get("set").and_then(Json::as_object).into_iter().flat_map(|m| m.keys().map(String::as_str)));
        }
        keys.extend(r.get("slider").and_then(|s| text(s, "key")));
    }
    !keys.is_empty() && keys.iter().all(|k| !k.contains('/'))
}

/// The settings rows as `[options]` categories (by `group`), left out where unsure.
fn settings(j: &Json, config_written: bool, flat: bool, notes: &mut Vec<String>) -> Option<Table> {
    let rows = j.get("settings")?.as_array()?;
    if !config_written {
        notes.push("settings: not used (no INI settings file is named)".into());
        return None;
    }
    let mut categories: Vec<(String, String, Vec<Value>)> = Vec::new();
    let mut row_ids = std::collections::HashSet::new();
    let mut keys_used = std::collections::HashSet::new();
    let mut total = 0;
    // Rows with a `when`: (row id, where, the JSON condition), resolved once every row is known.
    let mut pending: Vec<(String, String, Json)> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let label = text(r, "label").unwrap_or("");
        let at = format!("settings[{i}] \"{label}\"");
        if let Some(slider) = r.get("slider") {
            let row = match slider_row(r, slider, flat) {
                Ok(row) => row,
                Err(why) => {
                    notes.push(format!("{at}: {why}"));
                    continue;
                }
            };
            let key = text(slider, "key").unwrap_or_default().to_string();
            if keys_used.contains(&key) {
                notes.push(format!("{at}: a key is already changed by another row"));
                continue;
            }
            if total == super::MAX_OPTION_ROWS {
                notes.push(format!("{at}: more than {} rows", super::MAX_OPTION_ROWS));
                continue;
            }
            keys_used.insert(key);
            let mut row = row;
            let mut id = slug(text(r, "id").unwrap_or(label), '_', 60);
            if id.is_empty() {
                id = format!("row_{i}");
            }
            while !row_ids.insert(id.clone()) {
                id.push('_');
            }
            row.insert("id".into(), s(&id));
            row.insert("label".into(), s(label));
            if let Some(help) = text(r, "help") {
                row.insert("help".into(), s(help));
            }
            if add_to_group(&mut categories, text(r, "group").unwrap_or("Settings"), row) {
                total += 1;
                if let Some(when) = r.get("when") {
                    pending.push((id, at, when.clone()));
                }
            } else {
                notes.push(format!("{at}: more than {} groups", super::MAX_OPTION_CATEGORIES));
            }
            continue;
        }
        let choices = r.get("choices").and_then(Json::as_array).cloned().unwrap_or_default();
        let sets: Vec<Option<&serde_json::Map<String, Json>>> = choices.iter().map(|c| c.get("set").and_then(Json::as_object)).collect();
        let first_keys: Vec<&String> = sets.first().copied().flatten().map(|m| m.keys().collect()).unwrap_or_default();
        let usable = choices.len() >= 2
            && choices.len() <= super::MAX_ROW_CHOICES
            && sets.iter().all(|m| m.is_some_and(|m| m.keys().collect::<Vec<_>>() == first_keys && m.values().all(Json::is_string)))
            && !first_keys.is_empty();
        if !usable {
            notes.push(format!("{at}: its choices do not all set the same keys"));
            continue;
        }
        if let Some(bad) = first_keys.iter().find(|k| !super::is_config_key(k) || k.contains('/') == flat) {
            let form = if flat { "a key without a section, like the other rows" } else { "\"section/key\"" };
            notes.push(format!("{at}: key \"{bad}\" is not {form}"));
            continue;
        }
        if first_keys.iter().any(|k| keys_used.contains(*k)) {
            notes.push(format!("{at}: a key is already changed by another row"));
            continue;
        }
        if total == super::MAX_OPTION_ROWS {
            notes.push(format!("{at}: more than {} rows", super::MAX_OPTION_ROWS));
            continue;
        }
        let mut id = slug(text(r, "id").unwrap_or(label), '_', 60);
        if id.is_empty() {
            id = format!("row_{i}");
        }
        while !row_ids.insert(id.clone()) {
            id.push('_');
        }
        keys_used.extend(first_keys.iter().map(|k| (*k).clone()));
        let defaults = r.get("defaults").and_then(Json::as_object);
        let mut row = Table::new();
        row.insert("id".into(), s(&id));
        row.insert("label".into(), s(label));
        if let Some(help) = text(r, "help") {
            row.insert("help".into(), s(help));
        }
        let mut out = Vec::new();
        let mut default = None;
        for (n, c) in choices.iter().enumerate() {
            let set = sets[n].unwrap();
            let choice_id = format!("c{}", n + 1);
            if default.is_none() && defaults.is_some_and(|d| set.iter().all(|(k, v)| d.get(k) == Some(v))) {
                default = Some(choice_id.clone());
            }
            let mut t = Table::new();
            t.insert("id".into(), s(choice_id));
            t.insert("label".into(), s(text(c, "label").unwrap_or("")));
            t.insert("set".into(), Value::Table(set.iter().map(|(k, v)| (k.clone(), s(v.as_str().unwrap_or("")))).collect()));
            out.push(Value::Table(t));
        }
        if let Some(d) = default {
            row.insert("default".into(), s(d));
        }
        row.insert("choices".into(), Value::Array(out));
        if !add_to_group(&mut categories, text(r, "group").unwrap_or("Settings"), row) {
            notes.push(format!("{at}: more than {} groups", super::MAX_OPTION_CATEGORIES));
            continue;
        }
        total += 1;
        if let Some(when) = r.get("when") {
            pending.push((id, at, when.clone()));
        }
    }
    resolve_conditions(&mut categories, pending, notes);
    if categories.is_empty() {
        return None;
    }
    let mut t = Table::new();
    t.insert("format".into(), s("ini"));
    t.insert("reset".into(), Value::Boolean(true));
    let cats = categories
        .into_iter()
        .map(|(id, label, rows)| {
            let mut c = Table::new();
            c.insert("id".into(), s(id));
            c.insert("label".into(), s(label));
            c.insert("rows".into(), Value::Array(rows));
            Value::Table(c)
        })
        .collect();
    t.insert("categories".into(), Value::Array(cats));
    Some(t)
}
