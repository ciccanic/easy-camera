use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MAX_COUNTDOWN: u32 = 30;
pub const CONFIG_DIR_NAME: &str = "easyCamera";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QualityMode {
    Lossless,
    #[default]
    Lossy,
}

impl QualityMode {
    pub fn is_lossless(self) -> bool {
        matches!(self, QualityMode::Lossless)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

impl Resolution {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    pub fn label(self) -> String {
        format!("{} × {}", self.width, self.height)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WebpSettings {
    pub mode: QualityMode,
    /// 1..=100. Used when `mode` is `Lossy`.
    pub quality: u8,
}

impl Default for WebpSettings {
    fn default() -> Self {
        Self {
            mode: QualityMode::Lossy,
            quality: 95,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    Av1,
    #[default]
    Vp9,
    Vp8,
}


#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VideoSettings {
    pub codec: VideoCodec,
    pub mode: QualityMode,
    /// Video quantizer: 0 is lossless, 63 is the coarsest level.
    pub level: u8,
    /// Codec speed (0 = slowest / best quality, 5 = fastest).
    pub speed: u8,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            codec: VideoCodec::Vp9,
            mode: QualityMode::Lossy,
            level: 32,
            speed: 5,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    #[default]
    Opus,
    Vorbis,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AudioSettings {
    pub codec: AudioCodec,
    /// Audio target bitrate, in kbit/s (32..=510 for Opus, 32..=250 for Vorbis).
    pub bitrate_kbps: u32,
    /// Opus complexity or Vorbis quality, 0..=10.
    pub level: u8,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            codec: AudioCodec::Opus,
            bitrate_kbps: 128,
            level: 10,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// `None` selects the first/default camera automatically.
    pub camera_id: Option<String>,
    /// `None` lets the application choose a good resolution for the camera.
    pub resolution: Option<Resolution>,
    /// Selected V4L2 pixel format (FourCC), or `None` for automatic.
    pub video_format: Option<String>,
    /// `None` auto-detects the default microphone whenever audio is recorded.
    pub microphone_id: Option<String>,
    pub photo_countdown: u32,
    /// Open the gallery automatically after saving a photo or video.
    pub open_gallery_on_save: bool,
    /// Check GitHub for a newer release at startup.
    pub check_updates_on_startup: bool,
    /// Where new photos are written.
    pub photo_dir: PathBuf,
    /// Where new videos are written.
    pub video_dir: PathBuf,
    pub webp: WebpSettings,
    pub video: VideoSettings,
    pub audio: AudioSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            camera_id: None,
            resolution: None,
            video_format: None,
            microphone_id: None,
            photo_countdown: 3,
            open_gallery_on_save: true,
            check_updates_on_startup: true,
            photo_dir: default_photo_dir(),
            video_dir: default_video_dir(),
            webp: WebpSettings::default(),
            video: VideoSettings::default(),
            audio: AudioSettings::default(),
        }
    }
}

pub fn config_dir() -> PathBuf {
    glib::user_config_dir().join(CONFIG_DIR_NAME)
}

/// Returns the XDG user directory for `kind` only when it is configured and
/// actually exists; otherwise callers fall back to the XDG config directory.
fn existing_xdg_user_dir(kind: glib::UserDirectory) -> Option<PathBuf> {
    glib::user_special_dir(kind).filter(|dir| !dir.as_os_str().is_empty() && dir.is_dir())
}

pub fn default_photo_dir() -> PathBuf {
    if let Some(pictures) = existing_xdg_user_dir(glib::UserDirectory::Pictures) {
        return pictures.join("easyCamera");
    }
    config_dir().join("Pictures")
}

pub fn default_video_dir() -> PathBuf {
    if let Some(videos) = existing_xdg_user_dir(glib::UserDirectory::Videos) {
        return videos.join("easyCamera");
    }
    config_dir().join("Recordings")
}

pub fn config_file() -> PathBuf {
    config_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        let path = config_file();
        let mut settings = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Settings>(&text).ok())
            .unwrap_or_default();
        settings.sanitize();
        settings
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_file();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Impossibile creare {}: {e}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Impossibile serializzare le impostazioni: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| format!("Impossibile scrivere {}: {e}", tmp.display()))?;
        fs::rename(&tmp, &path)
            .map_err(|e| format!("Impossibile salvare {}: {e}", path.display()))?;
        Ok(())
    }

    pub fn sanitize(&mut self) {
        self.photo_countdown = self.photo_countdown.min(MAX_COUNTDOWN);
        if self.photo_dir.as_os_str().is_empty() {
            self.photo_dir = default_photo_dir();
        }
        if self.video_dir.as_os_str().is_empty() {
            self.video_dir = default_video_dir();
        }
        self.webp.quality = self.webp.quality.clamp(1, 100);
        self.video.level = self.video.level.min(63);
        self.video.speed = self.video.speed.min(5);
        let max_audio_bitrate = match self.audio.codec {
            AudioCodec::Opus => 510,
            AudioCodec::Vorbis => 250,
        };
        self.audio.bitrate_kbps = self.audio.bitrate_kbps.clamp(32, max_audio_bitrate);
        self.audio.level = self.audio.level.min(10);
        if let Some(res) = self.resolution {
            if res.width < 64 || res.height < 64 {
                self.resolution = None;
            }
        }
        self.video_format = self
            .video_format
            .take()
            .map(|format| format.trim().to_string())
            .filter(|format| !format.is_empty());
    }
}

/// Returns a non-existing path inside `dir` for a new capture.
pub fn unique_capture_path(dir: &Path, prefix: &str, extension: &str) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
    let base = format!("{prefix}_{stamp}");
    let mut candidate = dir.join(format!("{base}.{extension}"));
    let mut counter = 1;
    while candidate.exists() {
        candidate = dir.join(format!("{base}_{counter}.{extension}"));
        counter += 1;
    }
    candidate
}
