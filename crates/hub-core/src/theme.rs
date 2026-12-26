//! The look of a game's pages: colors and pictures from layers, each with a known source
//! (docs/THEME_SYSTEM.md).
//!
//! Colors: a built-in Recomp Hub theme when the player chose one, else the game's `[theme]`;
//! then the player's accent color on top.
//!
//! Pictures, first that is usable wins:
//! 1. the player's own background picture (background only);
//! 2. pictures the game's own program made from the player's files (`[artwork.prepared]`), unless
//!    the player turned game pictures off;
//! 3. pictures shipped with the game's release (`[artwork]`).
//!
//! A moving background (`background_frames`) comes from the game's files too, and takes the place
//! of the static game background while it can be shown (see [`animation_frames`]).
//!
//! A picture is used only after [`check_picture`] accepted it; a picture that is missing or
//! refused falls back to the next layer, and the refusal is reported (never silently).
//! Recomp Hub only reads these files; it never decodes console formats and never writes game
//! art anywhere.

use crate::GameContext;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Where a color or picture comes from, shown on the theme page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Recomp Hub's own default or a built-in theme.
    BuiltIn,
    /// Shipped with the game's release (`[theme]`, `[artwork]`).
    Release,
    /// Made by the game's own program from the player's game files (`[artwork.prepared]`).
    GameFiles,
    /// Chosen by the player.
    Player,
}

/// A built-in theme: original colors, no game art.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltInTheme {
    pub id: &'static str,
    pub primary: &'static str,
    pub accent: &'static str,
    /// None: derived from the primary color, as for a game without `theme.background`.
    pub background: Option<&'static str>,
}

/// Recomp Hub's own themes. `recomp-hub` is the default look (its colors are the defaults of
/// the palette); the others are original color sets. Names are translated in the app.
pub const BUILT_IN: &[BuiltInTheme] = &[
    BuiltInTheme { id: "recomp-hub", primary: "#2B3A55", accent: "#7FB2FF", background: None },
    BuiltInTheme { id: "night", primary: "#1E2A44", accent: "#5FD3F3", background: Some("#0E1322") },
    BuiltInTheme { id: "ember", primary: "#4A2420", accent: "#FF9A57", background: Some("#1A0F0D") },
    BuiltInTheme { id: "forest", primary: "#1F3A2E", accent: "#8FD694", background: Some("#0D1A14") },
    BuiltInTheme { id: "violet", primary: "#3A2550", accent: "#E0A0FF", background: Some("#170F22") },
    BuiltInTheme { id: "paper", primary: "#D9D2C3", accent: "#9C4A1A", background: Some("#F3EFE6") },
];

pub fn built_in(id: &str) -> Option<&'static BuiltInTheme> {
    BUILT_IN.iter().find(|t| t.id == id)
}

/// Accent colors offered on the theme page (the player can also keep the theme's own).
pub const ACCENTS: &[&str] = &["#F2B84B", "#FF7A59", "#E85D75", "#C792EA", "#7FB2FF", "#4FC3C9", "#8FD694"];

/// The player's theme choices for one game, kept in its `GameState`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeChoice {
    /// A built-in theme id; None uses the game's own colors.
    #[serde(deserialize_with = "lenient")]
    pub preset: Option<String>,
    /// `#RRGGBB`; None keeps the theme's accent.
    #[serde(deserialize_with = "lenient")]
    pub accent: Option<String>,
    /// Use the game's pictures (from its release and from the player's game files).
    #[serde(deserialize_with = "lenient_bool_true")]
    pub game_art: bool,
    /// The player's own background picture.
    #[serde(deserialize_with = "lenient")]
    pub background: Option<PathBuf>,
}

impl Default for ThemeChoice {
    fn default() -> Self {
        ThemeChoice { preset: None, accent: None, game_art: true, background: None }
    }
}

fn lenient<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

fn lenient_bool_true<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(lenient::<D, bool>(d)?.unwrap_or(true))
}

/// A usable picture and where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub path: PathBuf,
    pub source: Source,
}

/// A color and where it comes from; None means the palette's default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Color {
    pub hex: Option<String>,
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub primary: Color,
    pub accent: Color,
    pub background: Color,
    pub background_picture: Option<Picture>,
    pub logo: Option<Picture>,
    pub cover: Option<Picture>,
    pub icon: Option<Picture>,
    /// The game's font, checked by [`check_font`].
    pub font: Option<Picture>,
    /// The game's moving background: only with game pictures on and no background picture of
    /// the player's. Its frames are checked when they are read ([`animation_frames`]).
    pub background_animation: Option<Animation>,
    /// Pictures or choices that were set but could not be used, in plain words.
    pub problems: Vec<String>,
}

/// A folder of frames made from the player's game files (`[artwork.prepared]
/// background_frames`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Animation {
    pub folder: PathBuf,
    pub fps: u32,
}

/// Frames of a moving background: at least 2, at most this many.
pub const MAX_FRAMES: usize = 60;
/// All frames together, in pixels (4 bytes each once decoded): about 96 MB.
pub const MAX_ANIMATION_PIXELS: u64 = 24_000_000;

/// The frames of a moving background, in file name order: the `.png`, `.jpg` and `.jpeg` files
/// directly in the folder (other files are ignored). Each must pass [`check_picture`], all must
/// be the same size, and together they stay under `MAX_FRAMES` and `MAX_ANIMATION_PIXELS`.
/// Err(None): the folder does not exist yet (the game has not made it); Err(Some(why)) for the log.
pub fn animation_frames(folder: &Path) -> Result<Vec<PathBuf>, Option<String>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(None),
        Err(e) => return Err(Some(format!("cannot be read ({e})"))),
    };
    let mut frames: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            PLAYER_PICTURE_EXTENSIONS.contains(&ext.as_str()) && p.is_file()
        })
        .collect();
    frames.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    if frames.len() < 2 {
        return Err(Some(format!("has {} frame(s); a moving background needs at least 2", frames.len())));
    }
    if frames.len() > MAX_FRAMES {
        return Err(Some(format!("has {} frames; at most {MAX_FRAMES}", frames.len())));
    }
    let mut size = None;
    for f in &frames {
        let s = picture_size(f).map_err(|e| Some(format!("{}: {e}", f.display())))?;
        match size {
            None => size = Some(s),
            Some(first) if first != s => {
                return Err(Some(format!("{} is {}x{}, the first frame {}x{}: all frames must be the same size", f.display(), s.0, s.1, first.0, first.1)))
            }
            _ => {}
        }
    }
    let (w, h) = size.unwrap_or_default();
    let total = u64::from(w) * u64::from(h) * frames.len() as u64;
    if total > MAX_ANIMATION_PIXELS {
        return Err(Some(format!("{} frames of {w}x{h} are too many pixels together (at most {MAX_ANIMATION_PIXELS}); use smaller or fewer frames", frames.len())));
    }
    Ok(frames)
}

/// Largest picture file read (bytes).
pub const MAX_PICTURE_BYTES: u64 = 16 * 1024 * 1024;
/// Largest SVG file read (bytes): an SVG is drawn, not just decoded.
pub const MAX_SVG_BYTES: u64 = 2 * 1024 * 1024;
/// Largest width or height of a PNG or JPEG picture, so a small file cannot decode into a huge
/// image.
pub const MAX_PICTURE_SIDE: u32 = 8192;

/// Extensions a player-chosen picture may have.
pub const PLAYER_PICTURE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];

/// Why a picture is not used. `Display` is English for the log; the app translates the kinds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PictureError {
    #[error("not found")]
    NotFound,
    #[error("not a file")]
    NotAFile,
    #[error("larger than {0} MB")]
    TooLarge(u64),
    #[error("cannot be read")]
    Unreadable,
    #[error("not a .png, .jpg, .webp or .svg picture, or damaged")]
    NotAPicture,
    #[error("{0}x{1} pixels (at most {MAX_PICTURE_SIDE} on each side)")]
    TooManyPixels(u32, u32),
}

/// Checks that a file is a picture Recomp Hub will hand to the image decoder: a regular file of
/// a known type, not too large, and (PNG, JPEG) not too many pixels. WebP is accepted only by
/// size (as before), SVG only by size.
pub fn check_picture(path: &Path) -> Result<(), PictureError> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "svg" || ext == "webp" {
        let meta = std::fs::metadata(path).map_err(|_| PictureError::NotFound)?;
        if !meta.is_file() {
            return Err(PictureError::NotAFile);
        }
        let limit = if ext == "svg" { MAX_SVG_BYTES } else { MAX_PICTURE_BYTES };
        if meta.len() > limit {
            return Err(PictureError::TooLarge(limit / (1024 * 1024)));
        }
        return Ok(());
    }
    picture_size(path).map(|_| ())
}

/// The checks of [`check_picture`] for a PNG or JPEG picture, and its width and height.
pub fn picture_size(path: &Path) -> Result<(u32, u32), PictureError> {
    let meta = std::fs::metadata(path).map_err(|_| PictureError::NotFound)?;
    if !meta.is_file() {
        return Err(PictureError::NotAFile);
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if meta.len() > MAX_PICTURE_BYTES {
        return Err(PictureError::TooLarge(MAX_PICTURE_BYTES / (1024 * 1024)));
    }
    let mut head = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(256 * 1024).read_to_end(&mut head)).map_err(|_| PictureError::Unreadable)?;
    let (w, h) = match ext.as_str() {
        "png" => png_size(&head).ok_or(PictureError::NotAPicture)?,
        "jpg" | "jpeg" => jpeg_size(&head).ok_or(PictureError::NotAPicture)?,
        _ => return Err(PictureError::NotAPicture),
    };
    if w == 0 || h == 0 || w > MAX_PICTURE_SIDE || h > MAX_PICTURE_SIDE {
        return Err(PictureError::TooManyPixels(w, h));
    }
    Ok((w, h))
}

/// Largest font file read (bytes).
pub const MAX_FONT_BYTES: u64 = 16 * 1024 * 1024;

/// Checks that a file is a TrueType or OpenType font before the font reader sees it: a regular
/// file of at most [`MAX_FONT_BYTES`] that starts like one. Collections (`.ttc`) are refused.
pub fn check_font(path: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(path).map_err(|_| "not found".to_string())?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > MAX_FONT_BYTES {
        return Err(format!("larger than {} MB", MAX_FONT_BYTES / (1024 * 1024)));
    }
    let mut head = [0u8; 4];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).map_err(|_| "cannot be read".to_string())?;
    match &head {
        [0, 1, 0, 0] | b"OTTO" | b"true" => Ok(()),
        _ => Err("not a .ttf or .otf font".into()),
    }
}

fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if b.len() < 24 || &b[..8] != SIG || &b[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(b[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(b[20..24].try_into().ok()?);
    Some((w, h))
}

/// Finds the frame size in the first start-of-frame marker of a JPEG.
fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 4 || b[0] != 0xFF || b[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let marker = b[i + 1];
        if marker == 0xFF {
            i += 1; // fill byte
            continue;
        }
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if len < 2 {
            return None;
        }
        // SOF0..SOF15 except DHT (C4), JPG (C8) and DAC (CC).
        if (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC {
            if i + 9 > b.len() {
                return None;
            }
            let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
            let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
            return Some((w, h));
        }
        i += 2 + len;
    }
    None
}

fn pick(problems: &mut Vec<String>, what: &str, candidates: Vec<(Option<PathBuf>, Source)>) -> Option<Picture> {
    for (path, source) in candidates {
        let Some(path) = path else { continue };
        match check_picture(&path) {
            Ok(()) => return Some(Picture { path, source }),
            // A prepared picture that does not exist yet is normal (the game has not made it).
            Err(_) if source == Source::GameFiles && !path.exists() => {}
            Err(e) => problems.push(format!("{what} {}: {e}", path.display())),
        }
    }
    None
}

/// The theme of a game page (or of the hub without a game) for the player's choices.
pub fn resolve(ctx: Option<&GameContext>, choice: &ThemeChoice) -> Resolved {
    let mut problems = Vec::new();
    let from_manifest = |v: Option<&String>| Color { hex: v.cloned(), source: Source::Release };
    let builtin_color = |v: &str| Color { hex: Some(v.to_string()), source: Source::BuiltIn };
    let preset = match choice.preset.as_deref() {
        None => None,
        Some(id) => match built_in(id) {
            Some(t) => Some(t),
            None => {
                problems.push(format!("theme \"{id}\" is not a Recomp Hub theme; the game's colors are used"));
                None
            }
        },
    };
    let (mut primary, mut accent, background) = match (preset, ctx) {
        (Some(t), _) => (builtin_color(t.primary), builtin_color(t.accent), Color { hex: t.background.map(str::to_string), source: Source::BuiltIn }),
        (None, Some(ctx)) => {
            let t = &ctx.manifest.theme;
            (from_manifest(t.primary.as_ref()), from_manifest(t.accent.as_ref()), from_manifest(t.background.as_ref()))
        }
        (None, None) => {
            let none = || Color { hex: None, source: Source::BuiltIn };
            (none(), none(), none())
        }
    };
    if primary.hex.is_none() {
        primary.source = Source::BuiltIn;
    }
    if accent.hex.is_none() {
        accent.source = Source::BuiltIn;
    }
    if let Some(hex) = &choice.accent {
        if hub_manifest::parse_color(hex).is_some() {
            accent = Color { hex: Some(hex.clone()), source: Source::Player };
        } else {
            problems.push(format!("accent color \"{hex}\" is not #RRGGBB; the theme's accent is used"));
        }
    }
    let background = if background.hex.is_none() { Color { source: Source::BuiltIn, ..background } } else { background };

    let release = |rel: Option<&String>| ctx.and_then(|c| c.artwork(rel.map(String::as_str)));
    let prepared = |t: Option<&String>| ctx.zip(t).and_then(|(c, t)| c.resolve_path(t).ok());
    let art = ctx.map(|c| &c.manifest.artwork);
    let game = choice.game_art;
    let layers = |own: Option<&String>, prep: Option<&String>| {
        let mut v = Vec::new();
        if game {
            v.push((prepared(prep), Source::GameFiles));
            v.push((release(own), Source::Release));
        }
        v
    };

    let mut bg_layers = vec![(choice.background.clone(), Source::Player)];
    bg_layers.extend(layers(art.and_then(|a| a.background.as_ref()), art.and_then(|a| a.prepared.background.as_ref())));
    if let Some(p) = &choice.background {
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if !PLAYER_PICTURE_EXTENSIONS.contains(&ext.as_str()) {
            problems.push(format!("background picture {}: choose a .png or .jpg picture", p.display()));
            bg_layers.remove(0);
        }
    }
    let background_picture = pick(&mut problems, "background picture", bg_layers);
    let logo = pick(&mut problems, "logo", layers(art.and_then(|a| a.logo.as_ref()), art.and_then(|a| a.prepared.logo.as_ref())));
    let cover = pick(&mut problems, "cover", layers(art.and_then(|a| a.cover.as_ref()), art.and_then(|a| a.prepared.cover.as_ref())));
    // The window icon always comes from the game when it has one: it identifies the window.
    let icon_layers = vec![
        (prepared(art.and_then(|a| a.prepared.icon.as_ref())), Source::GameFiles),
        (release(art.and_then(|a| a.icon.as_ref())), Source::Release),
    ];
    let icon = pick(&mut problems, "icon", icon_layers);
    let mut font = None;
    if game {
        for (path, source) in [
            (prepared(art.and_then(|a| a.prepared.font.as_ref())), Source::GameFiles),
            (release(art.and_then(|a| a.font.as_ref())), Source::Release),
        ] {
            let Some(path) = path else { continue };
            match check_font(&path) {
                Ok(()) => {
                    font = Some(Picture { path, source });
                    break;
                }
                // Not made yet: normal, as for pictures.
                Err(_) if source == Source::GameFiles && !path.exists() => {}
                Err(e) => problems.push(format!("font {}: {e}", path.display())),
            }
        }
    }
    let background_animation = match (game && choice.background.is_none(), art) {
        (true, Some(a)) => a.prepared.background_frames.as_ref().and_then(|t| prepared(Some(t))).map(|folder| Animation {
            folder,
            fps: a.prepared.background_fps.unwrap_or(hub_manifest::DEFAULT_BACKGROUND_FPS),
        }),
        _ => None,
    };
    Resolved { primary, accent, background, background_picture, logo, cover, icon, font, background_animation, problems }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::tests::context;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        v.extend(w.to_be_bytes());
        v.extend(h.to_be_bytes());
        v.extend([8, 6, 0, 0, 0]);
        v
    }

    fn jpeg(w: u16, h: u16) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46];
        v.extend([0xFF, 0xC0, 0x00, 0x11, 0x08]);
        v.extend(h.to_be_bytes());
        v.extend(w.to_be_bytes());
        v.extend([0x03; 12]);
        v
    }

    const BASE: &str = r#"
schema = 1
[game]
id = "t"
name = "T"
[launch]
[launch.windows]
program = ["t.exe"]
[launch.linux]
program = ["t"]
[paths]
data.windows = "{appdata}/T"
data.linux = "{xdg_data}/T"
"#;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hub-theme-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn png_and_jpeg_sizes_are_read_and_limited() {
        let d = tmp("sizes");
        std::fs::write(d.join("ok.png"), png(1920, 1080)).unwrap();
        std::fs::write(d.join("huge.png"), png(20000, 10)).unwrap();
        std::fs::write(d.join("ok.jpg"), jpeg(640, 480)).unwrap();
        std::fs::write(d.join("fake.png"), b"not a picture").unwrap();
        std::fs::write(d.join("x.bmp"), png(1, 1)).unwrap();
        assert_eq!(check_picture(&d.join("ok.png")), Ok(()));
        assert_eq!(check_picture(&d.join("ok.jpg")), Ok(()));
        assert_eq!(check_picture(&d.join("huge.png")), Err(PictureError::TooManyPixels(20000, 10)));
        assert!(check_picture(&d.join("fake.png")).is_err());
        assert!(check_picture(&d.join("x.bmp")).is_err());
        assert!(check_picture(&d.join("missing.png")).is_err());
        assert!(check_picture(&d).is_err());
        assert_eq!(jpeg_size(&jpeg(3, 7)), Some((3, 7)));
    }

    #[test]
    fn oversized_files_are_refused() {
        let d = tmp("big");
        let mut big = png(10, 10);
        big.resize((MAX_SVG_BYTES + 1) as usize, 0);
        std::fs::write(d.join("a.svg"), &big).unwrap();
        assert_eq!(check_picture(&d.join("a.svg")), Err(PictureError::TooLarge(2)));
    }

    #[test]
    fn no_game_uses_recomp_hub_defaults() {
        let r = resolve(None, &ThemeChoice::default());
        assert_eq!(r.primary, Color { hex: None, source: Source::BuiltIn });
        assert!(r.background_picture.is_none() && r.problems.is_empty());
    }

    #[test]
    fn layers_fall_back_in_order() {
        let d = tmp("layers");
        let m = format!("{BASE}[theme]\naccent = \"#112233\"\n[artwork]\nbackground = \"art/bg.png\"\nlogo = \"art/logo.png\"\n[artwork.prepared]\nbackground = \"{{data}}/launcher/bg.png\"\n");
        let ctx = context(&d, &m);
        std::fs::create_dir_all(d.join("art")).unwrap();
        std::fs::write(d.join("art/bg.png"), png(100, 100)).unwrap();
        // Release only (the game has not made its picture yet): no problem reported.
        let r = resolve(Some(&ctx), &ThemeChoice::default());
        assert_eq!(r.background_picture.as_ref().unwrap().source, Source::Release);
        assert_eq!(r.accent, Color { hex: Some("#112233".into()), source: Source::Release });
        assert!(r.logo.is_none());
        assert!(r.problems.is_empty(), "{:?}", r.problems);
        // The game's own picture wins once it exists.
        let prepared = ctx.data_dir().unwrap().join("launcher");
        std::fs::create_dir_all(&prepared).unwrap();
        std::fs::write(prepared.join("bg.png"), png(100, 100)).unwrap();
        let r = resolve(Some(&ctx), &ThemeChoice::default());
        assert_eq!(r.background_picture.as_ref().unwrap().source, Source::GameFiles);
        // A damaged prepared picture is reported and the release picture is used.
        std::fs::write(prepared.join("bg.png"), b"broken").unwrap();
        let r = resolve(Some(&ctx), &ThemeChoice::default());
        assert_eq!(r.background_picture.as_ref().unwrap().source, Source::Release);
        assert_eq!(r.problems.len(), 1);
        // The player's picture wins over everything; game art off leaves only the player's.
        std::fs::write(d.join("mine.jpg"), jpeg(800, 600)).unwrap();
        let choice = ThemeChoice { background: Some(d.join("mine.jpg")), ..Default::default() };
        assert_eq!(resolve(Some(&ctx), &choice).background_picture.unwrap().source, Source::Player);
        let choice = ThemeChoice { game_art: false, ..Default::default() };
        assert!(resolve(Some(&ctx), &choice).background_picture.is_none());
    }

    #[test]
    fn presets_and_accent_override_the_game_colors() {
        let d = tmp("colors");
        let ctx = context(&d, &format!("{BASE}[theme]\nprimary = \"#010203\"\n"));
        let choice = ThemeChoice { preset: Some("ember".into()), accent: Some("#ABCDEF".into()), ..Default::default() };
        let r = resolve(Some(&ctx), &choice);
        assert_eq!(r.primary, Color { hex: Some("#4A2420".into()), source: Source::BuiltIn });
        assert_eq!(r.accent, Color { hex: Some("#ABCDEF".into()), source: Source::Player });
        // Unknown preset and bad accent: reported, game colors kept.
        let choice = ThemeChoice { preset: Some("nope".into()), accent: Some("red".into()), ..Default::default() };
        let r = resolve(Some(&ctx), &choice);
        assert_eq!(r.primary.hex.as_deref(), Some("#010203"));
        assert_eq!(r.accent.source, Source::BuiltIn);
        assert_eq!(r.problems.len(), 2);
    }

    #[test]
    fn player_background_must_be_png_or_jpeg() {
        let d = tmp("player-ext");
        std::fs::write(d.join("a.svg"), b"<svg/>").unwrap();
        let choice = ThemeChoice { background: Some(d.join("a.svg")), ..Default::default() };
        let r = resolve(None, &choice);
        assert!(r.background_picture.is_none());
        assert_eq!(r.problems.len(), 1);
    }

    #[test]
    fn choice_reads_leniently() {
        let c: ThemeChoice = serde_json::from_str(r##"{"preset": 5, "accent": "#FFFFFF", "game_art": "yes"}"##).unwrap();
        assert_eq!(c, ThemeChoice { preset: None, accent: Some("#FFFFFF".into()), game_art: true, background: None });
        let c: ThemeChoice = serde_json::from_str(r#"{"game_art": false}"#).unwrap();
        assert!(!c.game_art);
    }

    #[test]
    fn built_in_ids_are_unique_and_colors_valid() {
        for (i, t) in BUILT_IN.iter().enumerate() {
            assert!(BUILT_IN[i + 1..].iter().all(|o| o.id != t.id));
            for c in [Some(t.primary), Some(t.accent), t.background].into_iter().flatten() {
                assert!(hub_manifest::parse_color(c).is_some(), "{c}");
            }
        }
        assert!(ACCENTS.iter().all(|c| hub_manifest::parse_color(c).is_some()));
    }

    #[test]
    fn moving_backgrounds_need_game_pictures_and_no_player_background() {
        let d = tmp("animation");
        let m = format!("{BASE}[artwork.prepared]\nbackground_frames = \"{{data}}/launcher/frames\"\nbackground_fps = 12\n");
        let ctx = context(&d, &m);
        let r = resolve(Some(&ctx), &ThemeChoice::default());
        let a = r.background_animation.unwrap();
        assert_eq!(a.fps, 12);
        assert_eq!(a.folder, ctx.data_dir().unwrap().join("launcher/frames"));
        assert!(resolve(Some(&ctx), &ThemeChoice { game_art: false, ..Default::default() }).background_animation.is_none());
        let choice = ThemeChoice { background: Some(d.join("mine.jpg")), ..Default::default() };
        assert!(resolve(Some(&ctx), &choice).background_animation.is_none());
        // Without background_fps: the default.
        let ctx = context(&d, &format!("{BASE}[artwork.prepared]\nbackground_frames = \"{{data}}/f\"\n"));
        assert_eq!(resolve(Some(&ctx), &ThemeChoice::default()).background_animation.unwrap().fps, hub_manifest::DEFAULT_BACKGROUND_FPS);
        assert!(resolve(None, &ThemeChoice::default()).background_animation.is_none());
    }

    #[test]
    fn animation_frames_are_checked_pictures_of_one_size_in_name_order() {
        let d = tmp("frames");
        let f = d.join("frames");
        // Not made yet: not a problem to report.
        assert_eq!(animation_frames(&f), Err(None));
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("b.png"), png(64, 32)).unwrap();
        assert!(animation_frames(&f).unwrap_err().unwrap().contains("at least 2"));
        std::fs::write(f.join("a.PNG"), png(64, 32)).unwrap();
        std::fs::write(f.join("c.jpg"), jpeg(64, 32)).unwrap();
        // Other files are ignored, also pictures of other kinds and folders.
        std::fs::write(f.join("notes.txt"), b"x").unwrap();
        std::fs::write(f.join("d.svg"), b"<svg/>").unwrap();
        std::fs::create_dir_all(f.join("e.png")).unwrap();
        let names: Vec<_> = animation_frames(&f).unwrap().iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["a.PNG", "b.png", "c.jpg"]);
        std::fs::remove_dir(f.join("e.png")).unwrap();
        // A frame of another size, or a damaged one, refuses the whole animation.
        std::fs::write(f.join("d.png"), png(32, 32)).unwrap();
        assert!(animation_frames(&f).unwrap_err().unwrap().contains("same size"));
        std::fs::write(f.join("d.png"), b"broken").unwrap();
        assert!(animation_frames(&f).unwrap_err().unwrap().contains("d.png"));
        std::fs::remove_file(f.join("d.png")).unwrap();
        // Too many frames, or too many pixels together.
        for i in 0..MAX_FRAMES {
            std::fs::write(f.join(format!("x{i:03}.png")), png(64, 32)).unwrap();
        }
        assert!(animation_frames(&f).unwrap_err().unwrap().contains("at most 60"));
        let g = d.join("big");
        std::fs::create_dir_all(&g).unwrap();
        for i in 0..4 {
            std::fs::write(g.join(format!("{i}.png")), png(4000, 2000)).unwrap();
        }
        assert!(animation_frames(&g).unwrap_err().unwrap().contains("too many pixels"));
        std::fs::remove_file(g.join("3.png")).unwrap();
        assert_eq!(animation_frames(&g).unwrap().len(), 3);
    }
}
