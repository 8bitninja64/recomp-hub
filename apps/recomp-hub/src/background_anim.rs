//! Moving backgrounds: frames the game's own program made from the player's game files
//! (`[artwork.prepared] background_frames`, docs/THEME_SYSTEM.md "Moving backgrounds").
//!
//! The frames are checked (`hub_core::theme::animation_frames`) and decoded on a worker thread,
//! within the theme's pixel limits; the window keeps the static background until they are ready.
//! They are shown one after another with a timer, which stops with Reduced motion (the first
//! frame stays), with high contrast (no background), and while the game runs.

use crate::{log, post, App};
use hub_core::theme;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

type Frames = Vec<SharedPixelBuffer<Rgba8Pixel>>;

/// Decodes one checked frame (PNG or JPEG) to RGBA, with the decoder's own limits as well.
pub fn decode_frame(path: &Path) -> Result<SharedPixelBuffer<Rgba8Pixel>, String> {
    let mut reader = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(theme::MAX_PICTURE_SIDE);
    limits.max_image_height = Some(theme::MAX_PICTURE_SIDE);
    limits.max_alloc = Some(theme::MAX_ANIMATION_PIXELS * 4);
    reader.limits(limits);
    let rgba = reader.decode().map_err(|e| e.to_string())?.into_rgba8();
    Ok(SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
}

/// Checks and decodes every frame of the folder. Err(None): the game has not made them yet.
pub fn load(folder: &Path) -> Result<Frames, Option<String>> {
    let paths = theme::animation_frames(folder)?;
    let mut frames = Vec::with_capacity(paths.len());
    let size = |b: &SharedPixelBuffer<Rgba8Pixel>| (b.width(), b.height());
    for p in &paths {
        let frame = std::panic::catch_unwind(|| decode_frame(p))
            .unwrap_or_else(|_| Err("the decoder failed on it".into()))
            .map_err(|e| Some(format!("{}: {e}", p.display())))?;
        // The header said one size for every frame; the decoded pictures must agree.
        if frames.first().is_some_and(|f| size(f) != size(&frame)) {
            return Err(Some(format!("{}: not the same size as the first frame", p.display())));
        }
        frames.push(frame);
    }
    Ok(frames)
}

/// What decides whether the frames must be read again: the folder, and each file's name, size
/// and time (the game may make them again during preparation).
fn signature(folder: &Path) -> Vec<(PathBuf, u64, Option<SystemTime>)> {
    let mut v: Vec<_> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let m = e.metadata().ok()?;
                    Some((e.path(), m.len(), m.modified().ok()))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v.insert(0, (folder.to_path_buf(), 0, None));
    v
}

#[derive(Default)]
pub struct BackgroundAnimation {
    key: Option<Vec<(PathBuf, u64, Option<SystemTime>)>>,
    folder: PathBuf,
    generation: u64,
    frames: Vec<Image>,
    index: usize,
    fps: u32,
    timer: slint::Timer,
}

impl BackgroundAnimation {
    pub fn showing(&self) -> bool {
        !self.frames.is_empty()
    }
}

impl App {
    /// Follows the resolved theme: reads the frames when they are new or changed, else shows the
    /// current one and starts or stops the timer. Called after the static pictures were set.
    pub(crate) fn update_animation(&self, animation: Option<&theme::Animation>) {
        let wanted = animation.filter(|_| !self.settings.high_contrast);
        let Some(a) = wanted else {
            let mut anim = self.animation.borrow_mut();
            anim.timer.stop();
            anim.frames.clear();
            anim.key = None;
            return;
        };
        let key = signature(&a.folder);
        {
            let mut anim = self.animation.borrow_mut();
            anim.fps = a.fps;
            if anim.key.as_ref() == Some(&key) {
                drop(anim);
                return self.animation_playback();
            }
            anim.timer.stop();
            anim.frames.clear();
            anim.index = 0;
            anim.key = Some(key);
            anim.folder = a.folder.clone();
            anim.generation += 1;
        }
        let generation = self.animation.borrow().generation;
        let folder = a.folder.clone();
        let started = std::thread::Builder::new().name("background-frames".into()).spawn(move || {
            let result = load(&folder);
            post(move |app| app.animation_loaded(generation, result));
        });
        if started.is_err() {
            log("theme: the moving background could not be read (no thread)");
        }
    }

    fn animation_loaded(&mut self, generation: u64, result: Result<Frames, Option<String>>) {
        {
            let mut anim = self.animation.borrow_mut();
            if anim.generation != generation {
                return;
            }
            match result {
                Ok(frames) => {
                    log(&format!("theme: moving background, {} frames at {} per second", frames.len(), anim.fps));
                    anim.frames = frames.into_iter().map(Image::from_rgba8).collect();
                }
                // Not made yet: the static background stays, as for a missing picture.
                Err(None) => return,
                Err(Some(why)) => {
                    log(&format!("theme: moving background {} is not used: {why}", anim.folder.display()));
                    return;
                }
            }
        }
        self.animation_playback();
        self.refresh_theme_rows();
    }

    /// Shows the current frame; runs the timer unless motion is reduced or the game runs.
    pub(crate) fn animation_playback(&self) {
        let mut anim = self.animation.borrow_mut();
        if anim.frames.is_empty() {
            return;
        }
        let still = self.settings.reduced_motion || self.playing();
        if self.settings.reduced_motion {
            anim.index = 0;
        }
        let ui = self.ui();
        ui.set_background_art(anim.frames[anim.index].clone());
        ui.set_has_background(true);
        if still {
            anim.timer.stop();
        } else if !anim.timer.running() {
            let interval = Duration::from_millis(1000 / u64::from(anim.fps.clamp(1, hub_manifest::MAX_BACKGROUND_FPS)));
            anim.timer.start(slint::TimerMode::Repeated, interval, || {
                crate::with_app(|app| app.next_frame());
            });
        }
    }

    fn next_frame(&self) {
        if self.playing() || self.settings.reduced_motion {
            return self.animation_playback();
        }
        let mut anim = self.animation.borrow_mut();
        if anim.frames.is_empty() {
            anim.timer.stop();
            return;
        }
        anim.index = (anim.index + 1) % anim.frames.len();
        self.ui().set_background_art(anim.frames[anim.index].clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(dir: &Path, name: &str, w: u32, h: u32, shade: u8) -> PathBuf {
        let path = dir.join(name);
        let mut e = png::Encoder::new(std::fs::File::create(&path).unwrap(), w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        let mut w8 = e.write_header().unwrap();
        w8.write_image_data(&vec![shade; (w * h * 4) as usize]).unwrap();
        w8.finish().unwrap();
        path
    }

    #[test]
    fn frames_are_decoded_in_order() {
        let d = tempfile::tempdir().unwrap();
        png(d.path(), "2.png", 8, 4, 200);
        png(d.path(), "1.png", 8, 4, 100);
        let frames = load(d.path()).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0].width(), frames[0].height()), (8, 4));
        assert_eq!(frames[0].as_slice()[0].r, 100);
        assert_eq!(frames[1].as_slice()[0].r, 200);
    }

    #[test]
    fn a_frame_that_does_not_decode_refuses_the_animation() {
        let d = tempfile::tempdir().unwrap();
        png(d.path(), "1.png", 8, 4, 1);
        let bad = png(d.path(), "2.png", 8, 4, 1);
        // The header is right (it passes the size check), the picture data is not.
        let mut bytes = std::fs::read(&bad).unwrap();
        let n = bytes.len();
        bytes.truncate(n - 20);
        std::fs::write(&bad, bytes).unwrap();
        let why = load(d.path()).unwrap_err().unwrap();
        assert!(why.contains("2.png"), "{why}");
        assert_eq!(load(&d.path().join("not-made")).unwrap_err(), None);
    }

    #[test]
    fn the_signature_changes_when_a_frame_changes() {
        let d = tempfile::tempdir().unwrap();
        png(d.path(), "1.png", 8, 4, 1);
        let a = signature(d.path());
        assert_eq!(signature(d.path()), a);
        png(d.path(), "2.png", 8, 4, 1);
        assert_ne!(signature(d.path()), a);
    }
}
