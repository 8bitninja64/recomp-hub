//! Placeholders in manifest strings: `{game_dir}`, `{data}`, `{input:game}`, ...
//!
//! A manifest never contains commands: only file names, argument templates and path templates.
//! Every placeholder is checked when the manifest is loaded, so an unknown one is a load error,
//! never something passed to a program as written.

/// A piece of a parsed template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    Var(Var),
}

/// The placeholders a manifest may use.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Var {
    /// The folder holding recomp-hub.toml (the game's release folder).
    GameDir,
    /// The game's own data folder (`[paths] data`).
    Data,
    /// Per-user folders of the operating system.
    AppData,
    LocalAppData,
    XdgData,
    XdgConfig,
    Home,
    /// The path the player chose for an input during setup.
    Input(String),
}

impl Var {
    fn parse(name: &str) -> Option<Var> {
        Some(match name {
            "game_dir" => Var::GameDir,
            "data" => Var::Data,
            "appdata" => Var::AppData,
            "local_appdata" => Var::LocalAppData,
            "xdg_data" => Var::XdgData,
            "xdg_config" => Var::XdgConfig,
            "home" => Var::Home,
            _ => {
                let id = name.strip_prefix("input:")?;
                if !crate::is_identifier(id) {
                    return None;
                }
                Var::Input(id.to_string())
            }
        })
    }

    /// Placeholders that name a folder a path may start from.
    pub fn is_base(&self) -> bool {
        !matches!(self, Var::Input(_))
    }
}

/// Splits `text` into literal text and placeholders. `{` and `}` are only allowed as
/// placeholder delimiters.
pub fn parse(text: &str) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find(['{', '}']) {
        if rest.as_bytes()[open] == b'}' {
            return Err(format!("unmatched '}}' in \"{text}\""));
        }
        if open > 0 {
            pieces.push(Piece::Text(rest[..open].to_string()));
        }
        let after = &rest[open + 1..];
        let close = after.find('}').ok_or_else(|| format!("unclosed '{{' in \"{text}\""))?;
        let name = &after[..close];
        let var = Var::parse(name).ok_or_else(|| format!("unknown placeholder {{{name}}} in \"{text}\""))?;
        pieces.push(Piece::Var(var));
        rest = &after[close + 1..];
    }
    if !rest.is_empty() {
        pieces.push(Piece::Text(rest.to_string()));
    }
    Ok(pieces)
}

/// A path template: optionally one base placeholder first, then relative segments without
/// `..`, absolute parts or drive letters. Without a base placeholder the path is relative to
/// `{game_dir}`. Returns the base and the relative remainder ('/' separated, may be empty).
pub fn parse_path(text: &str) -> Result<(Var, String), String> {
    let pieces = parse(text)?;
    let (base, rest) = match pieces.as_slice() {
        [Piece::Var(v), rest @ ..] if v.is_base() => (v.clone(), rest),
        rest => (Var::GameDir, rest),
    };
    let mut relative = String::new();
    for piece in rest {
        match piece {
            Piece::Text(t) => relative.push_str(t),
            Piece::Var(v) => {
                return Err(format!(
                    "\"{text}\": {v:?} may only appear at the start of a path"
                ));
            }
        }
    }
    let relative = relative.replace('\\', "/");
    let trimmed = relative.trim_start_matches('/');
    // A base placeholder is followed by '/'; without one, the path must be relative.
    if trimmed.len() != relative.len() && !pieces.first().is_some_and(|p| matches!(p, Piece::Var(_))) {
        return Err(format!("\"{text}\" is absolute: paths must start from a placeholder such as {{game_dir}}"));
    }
    check_relative(trimmed).map_err(|e| format!("\"{text}\": {e}"))?;
    Ok((base, trimmed.trim_end_matches('/').to_string()))
}

/// A relative path inside a folder: no `..`, no absolute parts, no drive letters, no NUL.
pub fn check_relative(path: &str) -> Result<(), String> {
    if path.contains('\0') {
        return Err("contains a NUL character".into());
    }
    if path.contains(':') {
        return Err("contains ':' (drive letters and streams are not allowed)".into());
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err("is absolute".into());
    }
    for segment in path.split(['/', '\\']) {
        if segment == ".." {
            return Err("leaves its folder ('..')".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_placeholders() {
        assert_eq!(
            parse("--disc={input:game}").unwrap(),
            vec![Piece::Text("--disc=".into()), Piece::Var(Var::Input("game".into()))]
        );
        assert!(parse("{nope}").is_err());
        assert!(parse("{input:}").is_err());
        assert!(parse("a}b").is_err());
        assert!(parse("{data").is_err());
    }

    #[test]
    fn paths_are_confined() {
        assert_eq!(parse_path("{data}/content").unwrap(), (Var::Data, "content".into()));
        assert_eq!(parse_path("mods").unwrap(), (Var::GameDir, "mods".into()));
        assert_eq!(parse_path("{game_dir}").unwrap(), (Var::GameDir, "".into()));
        assert!(parse_path("{data}/../../Windows").is_err());
        assert!(parse_path("/etc/passwd").is_err());
        assert!(parse_path("C:/Windows").is_err());
        assert!(parse_path("{data}/{home}").is_err());
        assert!(parse_path("{input:game}/x").is_err());
    }
}
