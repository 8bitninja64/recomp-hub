//! Interface sounds: WAV files the game's own program made from the player's game files
//! (`[sounds.prepared]`, docs/MANIFEST.md "Sounds"). None ship with Recomp Hub or a release.
//!
//! The files are untrusted: each is at most `MAX_FILE_BYTES`, `MAX_SECONDS` long, mono or
//! stereo, and is decoded on the sound thread (a decoder panic only loses that sound). The
//! sound device is opened only when a sound plays, and closed again after `IDLE_CLOSE` without
//! sound, so it is not held while the game runs. One sound plays at a time: a new one replaces
//! the last (a Back button's press sound gives way to the back sound).

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// The four interface sounds, in the order of `PreparedSounds::all`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    Navigate = 0,
    Confirm = 1,
    Back = 2,
    Start = 3,
}

pub const CUES: usize = 4;
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_SECONDS: u32 = 5;
const IDLE_CLOSE: Duration = Duration::from_secs(10);

/// A decoded sound: interleaved samples in -1..=1.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

/// Decodes a WAV file (PCM 8 to 32 bit, or 32-bit float).
pub fn decode(bytes: &[u8]) -> Result<Clip, String> {
    let reader = hound::WavReader::new(std::io::Cursor::new(bytes)).map_err(|e| format!("not a WAV file Recomp Hub can read ({e})"))?;
    let spec = reader.spec();
    if !(1..=2).contains(&spec.channels) {
        return Err(format!("{} channels; use mono or stereo", spec.channels));
    }
    if !(8_000..=192_000).contains(&spec.sample_rate) {
        return Err(format!("a sample rate of {} Hz; use 8000 to 192000", spec.sample_rate));
    }
    let frames = u64::from(reader.duration());
    if frames > u64::from(spec.sample_rate) * u64::from(MAX_SECONDS) {
        return Err(format!("longer than {MAX_SECONDS} seconds"));
    }
    let limit = (frames * u64::from(spec.channels)) as usize;
    let samples: Result<Vec<f32>, hound::Error> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, 32) => reader.into_samples::<f32>().take(limit).map(|s| s.map(|v| if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 })).collect(),
        (hound::SampleFormat::Int, bits @ 8..=32) => {
            let scale = 1.0 / (1u64 << (bits - 1)) as f32;
            reader.into_samples::<i32>().take(limit).map(|s| s.map(|v| (v as f32 * scale).clamp(-1.0, 1.0))).collect()
        }
        (_, bits) => return Err(format!("{bits}-bit samples of this kind are not supported")),
    };
    let samples = samples.map_err(|e| format!("damaged ({e})"))?;
    if samples.len() < usize::from(spec.channels) {
        return Err("no sound in it".into());
    }
    Ok(Clip { rate: spec.sample_rate, channels: spec.channels, samples })
}

/// Reads and decodes one file within the limits.
pub fn load(path: &std::path::Path) -> Result<Clip, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("cannot be read ({e})"))?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("cannot be read ({e})"))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!("larger than {} MiB", MAX_FILE_BYTES / (1024 * 1024)));
    }
    std::panic::catch_unwind(|| decode(&bytes)).unwrap_or_else(|_| Err("the decoder failed on it".into()))
}

/// The clip at the device's rate and channel count (linear resampling; mono goes to every
/// channel, stereo to the first two, or is mixed for a mono device).
pub fn convert(clip: &Clip, rate: u32, channels: u16) -> Vec<f32> {
    let src_ch = usize::from(clip.channels);
    let frames = clip.samples.len() / src_ch;
    let frame = |i: usize| &clip.samples[i * src_ch..(i + 1) * src_ch];
    let out_frames = ((frames as u64 * u64::from(rate)) / u64::from(clip.rate)).max(1) as usize;
    let step = clip.rate as f64 / rate as f64;
    let out_ch = usize::from(channels.max(1));
    let mut out = Vec::with_capacity(out_frames * out_ch);
    for n in 0..out_frames {
        let pos = n as f64 * step;
        let i = (pos as usize).min(frames - 1);
        let next = (i + 1).min(frames - 1);
        let t = (pos - i as f64) as f32;
        let at = |c: usize| frame(i)[c] + (frame(next)[c] - frame(i)[c]) * t;
        let (l, r) = if src_ch == 1 { (at(0), at(0)) } else { (at(0), at(1)) };
        if out_ch == 1 {
            out.push((l + r) * 0.5);
        } else {
            out.push(l);
            out.push(r);
            out.extend(std::iter::repeat_n(if src_ch == 1 { l } else { 0.0 }, out_ch - 2));
        }
    }
    out
}

/// The sound now playing.
pub struct Voice {
    samples: Arc<Vec<f32>>,
    pos: usize,
    gain: f32,
}

/// Fills a device buffer from the voice, silence after it; the voice is dropped once it ended.
pub fn fill<T: cpal::Sample + cpal::FromSample<f32>>(voice: &mut Option<Voice>, out: &mut [T]) {
    let mut written = 0;
    if let Some(v) = voice {
        let n = (v.samples.len() - v.pos).min(out.len());
        for (o, s) in out[..n].iter_mut().zip(&v.samples[v.pos..v.pos + n]) {
            *o = T::from_sample(s * v.gain);
        }
        v.pos += n;
        written = n;
        if v.pos >= v.samples.len() {
            *voice = None;
        }
    }
    for o in &mut out[written..] {
        *o = T::EQUILIBRIUM;
    }
}

/// Volume percent to gain (quadratic, so the steps sound even).
pub fn gain(volume: u32) -> f32 {
    let v = volume.min(100) as f32 / 100.0;
    v * v
}

/// What Settings shows: how many of the named sounds could be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    pub named: usize,
    pub ready: usize,
}

type Signature = Vec<Option<(PathBuf, u64, Option<SystemTime>)>>;

enum Command {
    Load([Option<PathBuf>; CUES]),
    Play(usize, f32),
}

/// The sound thread's handle. Without named sounds no thread starts and no device opens.
#[derive(Default)]
pub struct Sounds {
    tx: RefCell<Option<Sender<Command>>>,
    /// The files last sent and their size and time, so an unchanged set is not read again.
    sent: RefCell<Option<Signature>>,
    loaded: Arc<Mutex<(Loaded, [bool; CUES])>>,
}

impl Sounds {
    /// The game's sound files (None where the manifest names none). Reads them again only when
    /// a path, size or time changed (for example after preparation made them).
    pub fn set_files(&self, files: [Option<PathBuf>; CUES]) {
        let signature: Signature = files
            .iter()
            .map(|f| {
                f.as_ref().map(|p| {
                    let meta = std::fs::metadata(p).ok();
                    (p.clone(), meta.as_ref().map_or(0, |m| m.len()), meta.and_then(|m| m.modified().ok()))
                })
            })
            .collect();
        if self.sent.borrow().as_ref() == Some(&signature) {
            return;
        }
        *self.sent.borrow_mut() = Some(signature);
        let named = files.iter().filter(|f| f.is_some()).count();
        *self.loaded.lock().unwrap_or_else(|e| e.into_inner()) = (Loaded { named, ready: 0 }, [false; CUES]);
        let mut tx = self.tx.borrow_mut();
        if named == 0 && tx.is_none() {
            return;
        }
        if tx.is_none() {
            let (sender, rx) = mpsc::channel();
            let loaded = self.loaded.clone();
            if std::thread::Builder::new().name("sounds".into()).spawn(move || run(rx, loaded)).is_err() {
                crate::log("sounds: the sound thread could not be started");
                return;
            }
            *tx = Some(sender);
        }
        if let Some(tx) = tx.as_ref() {
            let _ = tx.send(Command::Load(files));
        }
    }

    pub fn loaded(&self) -> Loaded {
        self.loaded.lock().unwrap_or_else(|e| e.into_inner()).0.clone()
    }

    /// Plays a sound at `volume` percent; nothing when it is 0 or the sound is not ready.
    pub fn play(&self, cue: Cue, volume: u32) {
        let ready = self.loaded.lock().unwrap_or_else(|e| e.into_inner()).1[cue as usize];
        if volume == 0 || !ready {
            return;
        }
        if let Some(tx) = self.tx.borrow().as_ref() {
            let _ = tx.send(Command::Play(cue as usize, gain(volume)));
        }
    }
}

/// The open sound device.
struct Output {
    _stream: cpal::Stream,
    rate: u32,
    channels: u16,
    voice: Arc<Mutex<Option<Voice>>>,
    converted: [Option<Arc<Vec<f32>>>; CUES],
}

fn open() -> Result<Output, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let device = cpal::default_host().default_output_device().ok_or("no sound device")?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let voice: Arc<Mutex<Option<Voice>>> = Arc::default();
    fn build<T: cpal::SizedSample + cpal::FromSample<f32>>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        voice: Arc<Mutex<Option<Voice>>>,
    ) -> Result<cpal::Stream, String> {
        device
            .build_output_stream(
                config,
                move |data: &mut [T], _: &cpal::OutputCallbackInfo| match voice.try_lock() {
                    Ok(mut v) => fill(&mut v, data),
                    Err(_) => fill(&mut None, data),
                },
                |e| crate::log(&format!("sounds: device error: {e}")),
                None,
            )
            .map_err(|e| e.to_string())
    }
    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, config, voice.clone()),
        cpal::SampleFormat::I16 => build::<i16>(&device, config, voice.clone()),
        cpal::SampleFormat::U16 => build::<u16>(&device, config, voice.clone()),
        cpal::SampleFormat::I32 => build::<i32>(&device, config, voice.clone()),
        other => Err(format!("the device's sample format {other} is not supported")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Output { _stream: stream, rate: config.sample_rate, channels: config.channels, voice, converted: Default::default() })
}

fn run(rx: mpsc::Receiver<Command>, loaded: Arc<Mutex<(Loaded, [bool; CUES])>>) {
    let mut clips: [Option<Clip>; CUES] = Default::default();
    let mut output: Option<Output> = None;
    // A device that failed is not tried again until the next set of files.
    let mut failed = false;
    let mut last_play = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Command::Load(files)) => {
                output = None;
                failed = false;
                let mut ready = [false; CUES];
                for (i, file) in files.iter().enumerate() {
                    clips[i] = file.as_ref().and_then(|path| match load(path) {
                        Ok(clip) => Some(clip),
                        // A file the game has not made yet is normal.
                        Err(_) if !path.exists() => None,
                        Err(e) => {
                            crate::log(&format!("sounds: {} {e}", path.display()));
                            None
                        }
                    });
                    ready[i] = clips[i].is_some();
                }
                let mut l = loaded.lock().unwrap_or_else(|e| e.into_inner());
                l.0.ready = ready.iter().filter(|r| **r).count();
                l.1 = ready;
            }
            Ok(Command::Play(i, gain)) => {
                let Some(clip) = &clips[i] else { continue };
                if output.is_none() && !failed {
                    match open() {
                        Ok(o) => output = Some(o),
                        Err(e) => {
                            crate::log(&format!("sounds: the sound device could not be opened: {e}"));
                            failed = true;
                        }
                    }
                }
                let Some(out) = &mut output else { continue };
                let samples = out.converted[i].get_or_insert_with(|| Arc::new(convert(clip, out.rate, out.channels))).clone();
                *out.voice.lock().unwrap_or_else(|e| e.into_inner()) = Some(Voice { samples, pos: 0, gain });
                last_play = Instant::now();
            }
            Err(RecvTimeoutError::Timeout) => {
                if output.as_ref().is_some_and(|o| o.voice.lock().map_or(true, |v| v.is_none())) && last_play.elapsed() > IDLE_CLOSE {
                    output = None;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(spec: hound::WavSpec, frames: usize) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        let mut w = hound::WavWriter::new(&mut bytes, spec).unwrap();
        for n in 0..frames * usize::from(spec.channels) {
            match spec.sample_format {
                hound::SampleFormat::Float => w.write_sample(if n % 2 == 0 { 0.5f32 } else { -0.5 }).unwrap(),
                hound::SampleFormat::Int => w.write_sample(if n % 2 == 0 { 16384i16 } else { -16384 }).unwrap(),
            }
        }
        w.finalize().unwrap();
        bytes.into_inner()
    }

    fn spec(channels: u16, sample_rate: u32, bits: u16, format: hound::SampleFormat) -> hound::WavSpec {
        hound::WavSpec { channels, sample_rate, bits_per_sample: bits, sample_format: format }
    }

    #[test]
    fn wav_files_within_the_limits_are_read() {
        let clip = decode(&wav(spec(2, 22_050, 16, hound::SampleFormat::Int), 100)).unwrap();
        assert_eq!((clip.rate, clip.channels, clip.samples.len()), (22_050, 2, 200));
        assert_eq!(clip.samples[0], 0.5);
        assert_eq!(clip.samples[1], -0.5);
        let clip = decode(&wav(spec(1, 48_000, 32, hound::SampleFormat::Float), 10)).unwrap();
        assert_eq!(clip.samples, [0.5, -0.5].repeat(5));
    }

    #[test]
    fn files_outside_the_limits_are_refused() {
        let int = hound::SampleFormat::Int;
        assert!(decode(&wav(spec(3, 22_050, 16, int), 10)).unwrap_err().contains("3 channels"));
        assert!(decode(&wav(spec(1, 4_000, 16, int), 10)).unwrap_err().contains("4000 Hz"));
        assert!(decode(&wav(spec(1, 8_000, 16, int), 8_000 * 5 + 1)).unwrap_err().contains("5 seconds"));
        assert!(decode(&wav(spec(1, 8_000, 16, int), 0)).unwrap_err().contains("no sound"));
        assert!(decode(b"RIFF\x10\0\0\0WAVEjunkjunkjunk").is_err());
        assert!(decode(b"OggS not a wav").is_err());
        // A file cut short is damaged, not read as far as it goes.
        let mut cut = wav(spec(1, 8_000, 16, int), 100);
        cut.truncate(cut.len() - 51);
        assert!(decode(&cut).is_err());

        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big.wav");
        std::fs::write(&big, vec![0u8; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert!(load(&big).unwrap_err().contains("larger than 2 MiB"));
        let ok = dir.path().join("ok.wav");
        std::fs::write(&ok, wav(spec(1, 8_000, 16, int), 80)).unwrap();
        assert_eq!(load(&ok).unwrap().samples.len(), 80);
        assert!(load(&dir.path().join("missing.wav")).is_err());
    }

    #[test]
    fn clips_are_converted_to_the_devices_format() {
        let mono = Clip { rate: 8_000, channels: 1, samples: vec![0.0, 1.0, 0.0, -1.0] };
        // Twice the rate: twice the frames, in between values interpolated; to every channel.
        let out = convert(&mono, 16_000, 2);
        assert_eq!(out.len(), 16);
        assert_eq!(&out[..6], &[0.0, 0.0, 0.5, 0.5, 1.0, 1.0]);
        // Stereo to a mono device is mixed; to a 4-channel device the rest stay silent.
        let stereo = Clip { rate: 8_000, channels: 2, samples: vec![1.0, 0.0, 1.0, 0.0] };
        assert_eq!(convert(&stereo, 8_000, 1), [0.5, 0.5]);
        assert_eq!(convert(&stereo, 8_000, 4), [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        // Mono to 4 channels: on all of them.
        assert_eq!(convert(&mono, 8_000, 4)[..4], [0.0; 4]);
        assert_eq!(convert(&mono, 8_000, 4)[4..8], [1.0; 4]);
        // Half the rate keeps at least one frame.
        assert_eq!(convert(&Clip { rate: 48_000, channels: 1, samples: vec![0.25] }, 8_000, 1), [0.25]);
    }

    #[test]
    fn the_voice_plays_once_at_its_volume_then_silence() {
        let mut voice = Some(Voice { samples: Arc::new(vec![1.0, -1.0, 0.5]), pos: 0, gain: gain(50) });
        let mut buf = [9.0f32; 2];
        fill(&mut voice, &mut buf);
        assert_eq!(buf, [0.25, -0.25]);
        assert!(voice.is_some());
        let mut buf = [9.0f32; 3];
        fill(&mut voice, &mut buf);
        assert_eq!(buf, [0.125, 0.0, 0.0]);
        assert!(voice.is_none());
        let mut buf = [9i16; 2];
        fill(&mut None, &mut buf);
        assert_eq!(buf, [0, 0]);
        assert_eq!(gain(0), 0.0);
        assert_eq!(gain(100), 1.0);
        assert_eq!(gain(400), 1.0);
    }

    #[test]
    fn without_named_sounds_no_thread_starts_and_nothing_plays() {
        let s = Sounds::default();
        s.set_files(Default::default());
        assert!(s.tx.borrow().is_none());
        assert_eq!(s.loaded(), Loaded { named: 0, ready: 0 });
        s.play(Cue::Confirm, 100);
    }

    #[test]
    fn named_sounds_are_read_on_the_sound_thread() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("ok.wav");
        std::fs::write(&ok, wav(spec(1, 8_000, 16, hound::SampleFormat::Int), 80)).unwrap();
        let bad = dir.path().join("bad.wav");
        std::fs::write(&bad, b"not a wav").unwrap();
        let s = Sounds::default();
        s.set_files([Some(ok.clone()), Some(bad), Some(dir.path().join("not-made-yet.wav")), None]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while s.loaded().ready == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(s.loaded(), Loaded { named: 3, ready: 1 });
        // Unchanged files are not read again; a changed one is.
        let sent = s.sent.borrow().clone();
        s.set_files([Some(ok.clone()), Some(dir.path().join("bad.wav")), Some(dir.path().join("not-made-yet.wav")), None]);
        assert_eq!(*s.sent.borrow(), sent);
        std::fs::write(dir.path().join("not-made-yet.wav"), wav(spec(1, 8_000, 16, hound::SampleFormat::Int), 80)).unwrap();
        s.set_files([Some(ok), Some(dir.path().join("bad.wav")), Some(dir.path().join("not-made-yet.wav")), None]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while s.loaded().ready != 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(s.loaded(), Loaded { named: 3, ready: 2 });
    }

    /// Plays a short sound on this PC's real sound device and checks the device took all of it.
    /// Not run by default (CI has no sound device): `cargo test -p recomp-hub -- --ignored sound_device`.
    #[test]
    #[ignore]
    fn sound_device_plays_a_clip() {
        let mut out = open().expect("a sound device");
        let clip = Clip { rate: 44_100, channels: 1, samples: (0..4_410).map(|n| (n as f32 * 0.06).sin() * 0.05).collect() };
        let samples = Arc::new(convert(&clip, out.rate, out.channels));
        *out.voice.lock().unwrap() = Some(Voice { samples, pos: 0, gain: 1.0 });
        let deadline = Instant::now() + Duration::from_secs(3);
        while out.voice.lock().unwrap().is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(out.voice.lock().unwrap().is_none(), "the device did not take the sound (rate {}, channels {})", out.rate, out.channels);
        out.converted = Default::default();
    }
}
