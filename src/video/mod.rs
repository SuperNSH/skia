#[cfg(target_os = "android")]
mod android;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple;
pub(crate) mod convert;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use nsh_core::{
    element::{JsError, Later},
    prelude::*,
};
use skia_safe::Image;

use crate::{
    errors,
    objects::{SkData, SkImage},
    skottie::SizeOut,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Metadata {
    pub width: i32,
    pub height: i32,
    pub duration_ms: f64,
    pub framerate: f64,
    pub rotation: i32,
}

pub(crate) struct Frame {
    pub image: Image,
    pub pts_ms: f64,
}

pub(crate) trait Decoder: Send {
    fn metadata(&self) -> Metadata;
    fn read_next(&mut self) -> Result<Option<Frame>, String>;
    fn seek(&mut self, ms: f64) -> Result<(), String>;
}

fn open_backend(path: &Path) -> Result<Box<dyn Decoder>, JsError> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let result = apple::AppleDecoder::open(path).map(|d| Box::new(d) as Box<dyn Decoder>);
    #[cfg(target_os = "linux")]
    let result = linux::LinuxDecoder::open(path).map(|d| Box::new(d) as Box<dyn Decoder>);
    #[cfg(windows)]
    let result = windows::WindowsDecoder::open(path).map(|d| Box::new(d) as Box<dyn Decoder>);
    #[cfg(target_os = "android")]
    let result = android::AndroidDecoder::open(path).map(|d| Box::new(d) as Box<dyn Decoder>);
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux", windows, target_os = "android")))]
    {
        let _ = path;
        return Err(errors::internal("video decoding is not supported on this platform"));
    }
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "linux", windows, target_os = "android"))]
    result.map_err(|message| errors::decode("video", message))
}

pub(crate) struct TempFile(PathBuf);

impl TempFile {
    fn create(bytes: &[u8]) -> Result<Self, JsError> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let ext = convert::extension(bytes);
        let path = std::env::temp_dir().join(format!("nsh-skia-video-{}-{id}.{ext}", std::process::id()));
        let file = Self(path);
        std::fs::write(&file.0, bytes).map_err(|e| errors::internal(format!("could not write temporary video: {e}")))?;
        Ok(file)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn percent_decode(input: &str) -> Result<String, JsError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2)) else {
                return Err(errors::validation("video URI has an incomplete percent-encoding"));
            };
            let hex = [hi, lo];
            let text =
                std::str::from_utf8(&hex).map_err(|_| errors::validation("video URI has an invalid percent-encoding"))?;
            let byte = u8::from_str_radix(text, 16)
                .map_err(|_| errors::validation("video URI has an invalid percent-encoding"))?;
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| errors::validation("video URI is not valid UTF-8"))
}

fn resolve_uri(uri: &str) -> Result<PathBuf, JsError> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return Err(errors::validation("video URI must not be empty"));
    }
    let bytes = trimmed.as_bytes();
    let has_http = bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://");
    let has_https = bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://");
    if has_http || has_https {
        return Err(errors::validation("video URI must be a local file path or file:// URL"));
    }
    let path = if let Some(rest) = trimmed.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").filter(|s| s.starts_with('/')).unwrap_or(rest);
        let decoded = percent_decode(rest)?;
        #[cfg(windows)]
        let decoded = {
            let bytes = decoded.as_bytes();
            if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
                decoded[1..].to_owned()
            } else {
                decoded
            }
        };
        PathBuf::from(decoded)
    } else {
        PathBuf::from(trimmed)
    };
    if !path.exists() {
        return Err(errors::decode("video", format!("video file not found: {}", path.display())));
    }
    Ok(path)
}

pub(crate) struct Player {
    meta: Metadata,
    playing: bool,
    looping: bool,
    volume: f32,
    anchor_ms: f64,
    clock_anchor: Option<Instant>,
    current_time_ms: f64,
    current: Option<Frame>,
    pending: Option<Frame>,
    eof: bool,
    decoder: Box<dyn Decoder>,
    _temp: Option<TempFile>,
}

impl Player {
    pub(crate) fn from_decoder(mut decoder: Box<dyn Decoder>, temp: Option<TempFile>) -> Result<Self, JsError> {
        let meta = decoder.metadata();
        let first = decoder
            .read_next()
            .map_err(|message| errors::decode("video", message))?
            .ok_or_else(|| errors::decode("video", "video contains no decodable frames"))?;
        Ok(Self {
            meta,
            playing: false,
            looping: false,
            volume: 1.0,
            anchor_ms: 0.0,
            clock_anchor: None,
            current_time_ms: 0.0,
            current: Some(first),
            pending: None,
            eof: false,
            decoder,
            _temp: temp,
        })
    }

    pub(crate) fn from_path(path: &Path, temp: Option<TempFile>) -> Result<Self, JsError> {
        let decoder = open_backend(path)?;
        Self::from_decoder(decoder, temp)
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, JsError> {
        let temp = TempFile::create(bytes)?;
        let path = temp.path().to_path_buf();
        Self::from_path(&path, Some(temp))
    }

    pub(crate) fn play(&mut self) {
        if self.eof {
            self.seek(0.0);
        }
        if !self.playing {
            self.playing = true;
            self.anchor_ms = self.current_time_ms;
            self.clock_anchor = Some(Instant::now());
        }
    }

    pub(crate) fn pause(&mut self) {
        if self.playing {
            let raw = self.anchor_ms + self.clock_anchor.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
            self.current_time_ms = if self.meta.duration_ms > 0.0 { raw.min(self.meta.duration_ms) } else { raw };
            self.anchor_ms = self.current_time_ms;
            self.clock_anchor = None;
            self.playing = false;
        }
    }

    pub(crate) fn seek(&mut self, ms: f64) {
        let clamped = if ms.is_finite() { ms.clamp(0.0, self.meta.duration_ms.max(0.0)) } else { 0.0 };
        if self.decoder.seek(clamped).is_err() {
            return;
        }
        self.pending = None;
        self.eof = false;
        let mut last = None;
        while let Ok(Some(frame)) = self.decoder.read_next() {
            let reached = frame.pts_ms >= clamped;
            last = Some(frame);
            if reached {
                break;
            }
        }
        if let Some(frame) = last {
            self.current = Some(frame);
        }
        self.current_time_ms = clamped;
        self.anchor_ms = clamped;
        if self.playing {
            self.clock_anchor = Some(Instant::now());
        }
    }

    pub(crate) fn current_time(&mut self) -> f64 {
        if self.playing {
            let raw = self.anchor_ms + self.clock_anchor.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
            self.current_time_ms = if self.meta.duration_ms > 0.0 {
                if self.looping { raw.rem_euclid(self.meta.duration_ms) } else { raw.min(self.meta.duration_ms) }
            } else {
                raw
            };
        }
        self.current_time_ms
    }

    pub(crate) fn set_volume(&mut self, volume: f32) {
        self.volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
    }

    pub(crate) fn next_image(&mut self) -> Option<Image> {
        if !self.playing {
            return self.current.as_ref().map(|f| f.image.clone());
        }
        let target = self.anchor_ms + self.clock_anchor.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
        let mut hit_eof = false;
        loop {
            let next = match self.pending.take() {
                Some(frame) => Some(frame),
                None => match self.decoder.read_next() {
                    Ok(frame) => frame,
                    Err(_) => {
                        hit_eof = true;
                        None
                    }
                },
            };
            match next {
                Some(frame) if frame.pts_ms <= target => {
                    self.current = Some(frame);
                }
                Some(frame) => {
                    self.pending = Some(frame);
                    break;
                }
                None => {
                    hit_eof = true;
                    break;
                }
            }
        }
        if hit_eof {
            if self.looping {
                if self.decoder.seek(0.0).is_ok()
                    && let Ok(Some(first)) = self.decoder.read_next()
                {
                    self.current = Some(first);
                }
                self.anchor_ms = 0.0;
                self.clock_anchor = Some(Instant::now());
                self.current_time_ms = 0.0;
            } else {
                self.eof = true;
                self.playing = false;
                self.clock_anchor = None;
                self.current_time_ms = self.meta.duration_ms.max(self.current_time_ms);
                self.anchor_ms = self.current_time_ms;
            }
        } else {
            self.current_time_ms =
                if self.meta.duration_ms > 0.0 { target.min(self.meta.duration_ms) } else { target };
        }
        self.current.as_ref().map(|f| f.image.clone())
    }
}

#[class]
pub struct SkVideo(Player);

#[class]
impl SkVideo {
    pub fn from_uri(uri: String) -> Later<Instance<SkVideo>> {
        Later::new(async move {
            let player = errors::off_thread(move || {
                let path = resolve_uri(&uri)?;
                Player::from_path(&path, None)
            })
            .await?;
            Ok::<_, JsError>(Instance::new(SkVideo(player)))
        })
    }
    pub fn from_data(data: &SkData) -> Later<Instance<SkVideo>> {
        let bytes = data.0.as_bytes().to_vec();
        Later::new(async move {
            let player = errors::off_thread(move || Player::from_bytes(&bytes)).await?;
            Ok::<_, JsError>(Instance::new(SkVideo(player)))
        })
    }
    pub fn duration(&self) -> f64 {
        self.0.meta.duration_ms
    }
    pub fn framerate(&self) -> f64 {
        self.0.meta.framerate
    }
    pub fn size(&self) -> SizeOut {
        SizeOut { width: self.0.meta.width as f32, height: self.0.meta.height as f32 }
    }
    pub fn rotation(&self) -> i32 {
        self.0.meta.rotation
    }
    pub fn current_time(&mut self) -> f64 {
        self.0.current_time()
    }
    pub fn is_playing(&self) -> bool {
        self.0.playing
    }
    pub fn play(&mut self) {
        self.0.play();
    }
    pub fn pause(&mut self) {
        self.0.pause();
    }
    pub fn seek(&mut self, time: f64) {
        self.0.seek(time);
    }
    pub fn set_looping(&mut self, looping: bool) {
        self.0.looping = looping;
    }
    pub fn set_volume(&mut self, volume: f32) {
        self.0.set_volume(volume);
    }
    pub fn next_image(&mut self) -> Option<Instance<SkImage>> {
        self.0.next_image().map(|image| Instance::new(SkImage(image)))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use skia_safe::ColorType;

    use super::*;

    fn pixel_of(image: &Image) -> [u8; 4] {
        let pixels = crate::objects::read_pixels(image).unwrap();
        [pixels[0], pixels[1], pixels[2], pixels[3]]
    }

    fn solid_frame(pts_ms: f64, rgba: [u8; 4]) -> Frame {
        let image = convert::raster(&rgba, 1, 1, 4, ColorType::RGBA8888).unwrap();
        Frame { image, pts_ms }
    }

    fn assert_error_field(err: &JsError, key: &str, expected: &str) {
        let JsError::Fields(fields) = err else { panic!("expected JsError::Fields, got {err:?}") };
        let (_, value) = fields.fields.iter().find(|(k, _)| *k == key).unwrap_or_else(|| panic!("missing field {key}"));
        assert_eq!(*value, expected);
    }

    struct MockDecoder {
        meta: Metadata,
        frames: Vec<(f64, [u8; 4])>,
        cursor: usize,
        seeks: Arc<Mutex<Vec<f64>>>,
        seek_empty: bool,
        watch_path: Option<(PathBuf, Arc<Mutex<Option<bool>>>)>,
    }

    impl MockDecoder {
        fn new(duration_ms: f64, frames: Vec<(f64, [u8; 4])>) -> (Self, Arc<Mutex<Vec<f64>>>) {
            let seeks = Arc::new(Mutex::new(Vec::new()));
            let decoder = Self {
                meta: Metadata { width: 1, height: 1, duration_ms, framerate: 10.0, rotation: 0 },
                frames,
                cursor: 0,
                seeks: seeks.clone(),
                seek_empty: false,
                watch_path: None,
            };
            (decoder, seeks)
        }
    }

    impl Decoder for MockDecoder {
        fn metadata(&self) -> Metadata {
            self.meta
        }
        fn read_next(&mut self) -> Result<Option<Frame>, String> {
            let Some((pts, rgba)) = self.frames.get(self.cursor).copied() else {
                return Ok(None);
            };
            self.cursor += 1;
            Ok(Some(solid_frame(pts, rgba)))
        }
        fn seek(&mut self, ms: f64) -> Result<(), String> {
            self.seeks.lock().unwrap().push(ms);
            if self.seek_empty {
                self.cursor = self.frames.len();
                return Ok(());
            }
            self.cursor = 0;
            Ok(())
        }
    }

    impl Drop for MockDecoder {
        fn drop(&mut self) {
            if let Some((path, exists)) = &self.watch_path {
                *exists.lock().unwrap() = Some(path.exists());
            }
        }
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    #[test]
    fn loads_first_frame_paused_and_rejects_empty_stream() {
        let (decoder, _) = MockDecoder::new(200.0, vec![(0.0, RED), (100.0, BLUE)]);
        let mut player = Player::from_decoder(Box::new(decoder), None).unwrap();
        assert!(!player.playing);
        assert_eq!(player.current_time(), 0.0);
        assert_eq!(pixel_of(&player.next_image().unwrap()), RED);

        let (empty, _) = MockDecoder::new(100.0, vec![]);
        let Err(err) = Player::from_decoder(Box::new(empty), None) else { panic!("expected decode error") };
        assert_error_field(&err, "name", "SkiaDecodeError");
        assert_error_field(&err, "format", "video");
    }

    #[test]
    fn seek_clamps_steps_forward_and_keeps_current_on_empty_seek() {
        let (decoder, seeks) = MockDecoder::new(300.0, vec![(0.0, RED), (100.0, GREEN), (200.0, BLUE)]);
        let mut player = Player::from_decoder(Box::new(decoder), None).unwrap();

        player.seek(150.0);
        assert_eq!(player.current_time(), 150.0);
        assert_eq!(pixel_of(&player.next_image().unwrap()), BLUE);

        player.seek(999.0);
        assert_eq!(player.current_time(), 300.0);
        assert_eq!(pixel_of(&player.next_image().unwrap()), BLUE);

        player.seek(-50.0);
        assert_eq!(player.current_time(), 0.0);
        assert_eq!(pixel_of(&player.next_image().unwrap()), RED);

        player.seek(f64::NAN);
        assert_eq!(player.current_time(), 0.0);
        player.seek(f64::INFINITY);
        assert_eq!(player.current_time(), 0.0);

        assert_eq!(*seeks.lock().unwrap(), vec![150.0, 300.0, 0.0, 0.0, 0.0]);

        let (mut empty_seek, _) = MockDecoder::new(200.0, vec![(0.0, GREEN), (100.0, BLUE)]);
        empty_seek.seek_empty = true;
        let mut player = Player::from_decoder(Box::new(empty_seek), None).unwrap();
        player.seek(100.0);
        assert_eq!(pixel_of(&player.next_image().unwrap()), GREEN);
    }

    #[test]
    fn play_reaches_eof_and_restarts_from_zero() {
        let (decoder, seeks) = MockDecoder::new(25.0, vec![(0.0, RED), (10.0, GREEN), (20.0, BLUE)]);
        let mut player = Player::from_decoder(Box::new(decoder), None).unwrap();
        player.play();
        assert!(player.playing);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(pixel_of(&player.next_image().unwrap()), BLUE);
        assert!(player.eof);
        assert!(!player.playing);
        assert_eq!(player.current_time(), 25.0);

        player.play();
        assert!(!player.eof);
        assert!(player.playing);
        assert_eq!(seeks.lock().unwrap().last().copied(), Some(0.0));
        player.pause();
        assert!(!player.playing);
        let frozen = player.current_time();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(player.current_time(), frozen);
    }

    #[test]
    fn looping_rewinds_at_eof_and_stays_playing() {
        let (decoder, seeks) = MockDecoder::new(20.0, vec![(0.0, RED), (10.0, BLUE)]);
        let mut player = Player::from_decoder(Box::new(decoder), None).unwrap();
        player.looping = true;
        player.play();
        std::thread::sleep(Duration::from_millis(45));
        assert_eq!(pixel_of(&player.next_image().unwrap()), RED);
        assert!(player.playing);
        assert!(!player.eof);
        assert_eq!(seeks.lock().unwrap().as_slice(), &[0.0]);
    }

    #[test]
    fn volume_clamps_to_unit_interval() {
        let (decoder, _) = MockDecoder::new(100.0, vec![(0.0, RED)]);
        let mut player = Player::from_decoder(Box::new(decoder), None).unwrap();
        player.set_volume(2.5);
        assert_eq!(player.volume, 1.0);
        player.set_volume(-1.0);
        assert_eq!(player.volume, 0.0);
        player.set_volume(0.4);
        assert_eq!(player.volume, 0.4);
        player.set_volume(f32::NAN);
        assert_eq!(player.volume, 0.0);
        player.set_volume(f32::INFINITY);
        assert_eq!(player.volume, 0.0);
    }

    #[test]
    fn resolve_uri_validates_and_decodes_file_urls() {
        assert_error_field(&resolve_uri("").unwrap_err(), "name", "SkiaValidationError");
        assert_error_field(&resolve_uri("   ").unwrap_err(), "name", "SkiaValidationError");
        assert_error_field(&resolve_uri("http://example.com/v.mp4").unwrap_err(), "name", "SkiaValidationError");
        assert_error_field(&resolve_uri("https://example.com/v.mp4").unwrap_err(), "name", "SkiaValidationError");
        assert_error_field(&resolve_uri("file:///%ZZ").unwrap_err(), "name", "SkiaValidationError");

        let missing = std::env::temp_dir().join(format!("nsh-skia-missing-{}.mp4", std::process::id()));
        let err = resolve_uri(missing.to_str().unwrap()).unwrap_err();
        assert_error_field(&err, "name", "SkiaDecodeError");
        assert_error_field(&err, "format", "video");

        let path = std::env::temp_dir().join(format!("nsh-skia-uri-{}-a b.tmp", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let resolved_raw = resolve_uri(path.to_str().unwrap()).unwrap();
        assert_eq!(resolved_raw, path);

        let encoded_path = path.to_str().unwrap().replace(' ', "%20");
        let file_url = if encoded_path.starts_with('/') {
            format!("file://{encoded_path}")
        } else {
            format!("file:///{encoded_path}")
        };
        let localhost_url = if encoded_path.starts_with('/') {
            format!("file://localhost{encoded_path}")
        } else {
            format!("file://localhost/{encoded_path}")
        };
        assert_eq!(resolve_uri(&file_url).unwrap(), path);
        assert_eq!(resolve_uri(&localhost_url).unwrap(), path);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn decoder_drops_before_temp_file_is_removed() {
        let temp = TempFile::create(b"\0\0\0\x20ftypisom").unwrap();
        let path = temp.path().to_path_buf();
        let existed_during_drop = Arc::new(Mutex::new(None));
        let (mut decoder, _) = MockDecoder::new(100.0, vec![(0.0, RED)]);
        decoder.watch_path = Some((path.clone(), existed_during_drop.clone()));
        let player = Player::from_decoder(Box::new(decoder), Some(temp)).unwrap();
        assert!(path.exists());
        drop(player);
        assert_eq!(*existed_during_drop.lock().unwrap(), Some(true));
        assert!(!path.exists());
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "linux", windows))]
    fn asset_bytes(name: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/tsx-app/assets").join(name);
        std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "linux", windows))]
    fn center_pixel(image: &Image) -> [u8; 4] {
        let pixels = crate::objects::read_pixels(image).unwrap();
        let w = image.width() as usize;
        let h = image.height() as usize;
        let idx = ((h / 2) * w + (w / 2)) * 4;
        [pixels[idx], pixels[idx + 1], pixels[idx + 2], pixels[idx + 3]]
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "linux", windows))]
    fn open_or_skip(name: &str) -> Option<Player> {
        let bytes = asset_bytes(name);
        match Player::from_bytes(&bytes) {
            Ok(player) => Some(player),
            Err(err) => {
                #[cfg(windows)]
                {
                    let text = match &err {
                        JsError::Type(m) | JsError::Range(m) | JsError::Error(m) => m.as_str(),
                        JsError::Fields(f) => f.message.as_str(),
                    }
                    .to_ascii_lowercase();
                    if ["0xc00d5212", "0xc00d36c4", "0xc00d36b9"].iter().any(|code| text.contains(code)) {
                        eprintln!("skipped {name} (missing codec): {text}");
                        return None;
                    }
                }
                panic!("failed to open {name}: {err:?}");
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "linux", windows))]
    #[test]
    fn decodes_red_blue_mp4_and_seeks() {
        let Some(mut player) = open_or_skip("red-blue.mp4") else { return };
        assert_eq!((player.meta.width, player.meta.height), (128, 96));
        assert!((player.meta.duration_ms - 2000.0).abs() <= 150.0, "duration={}", player.meta.duration_ms);
        assert!((player.meta.framerate - 10.0).abs() <= 1.0, "framerate={}", player.meta.framerate);
        assert_eq!(player.meta.rotation, 0);

        let first = center_pixel(&player.next_image().unwrap());
        assert!(first[0] > 200 && first[1] < 40 && first[2] < 40 && first[3] == 255, "frame0={first:?}");

        player.seek(1500.0);
        let sought = center_pixel(&player.next_image().unwrap());
        assert!(sought[0] < 40 && sought[1] < 40 && sought[2] > 200 && sought[3] == 255, "frame1500={sought:?}");

        player.seek(0.0);
        let rewound = center_pixel(&player.next_image().unwrap());
        assert!(rewound[0] > 200 && rewound[1] < 40 && rewound[2] < 40 && rewound[3] == 255, "rewound={rewound:?}");
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "linux", windows))]
    #[test]
    fn decodes_rotated_mp4_metadata() {
        let Some(mut player) = open_or_skip("rotated.mp4") else { return };
        assert_eq!((player.meta.width, player.meta.height), (128, 96));
        assert_eq!(player.meta.rotation, 90);
        assert!((player.meta.duration_ms - 1000.0).abs() <= 150.0, "duration={}", player.meta.duration_ms);
        assert!(player.next_image().is_some());
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "linux", windows))]
    #[test]
    fn invalid_bytes_return_video_decode_error() {
        let Err(err) = Player::from_bytes(&[1, 2, 3, 4]) else { panic!("expected decode error") };
        assert_error_field(&err, "name", "SkiaDecodeError");
        assert_error_field(&err, "format", "video");
    }
}
