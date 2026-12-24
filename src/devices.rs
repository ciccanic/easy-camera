use std::collections::HashSet;
use std::time::Duration;

use gstreamer as gst;
use gst::prelude::*;
use kodecs_v4l::framesize::FrameSizeEnum;
use kodecs_v4l::Device;

use crate::i18n::tr_args;
use crate::settings::Resolution;

pub const TEST_MODE_ENV: &str = "EASYCAM_TEST_MODE";

pub const COMMON_RESOLUTIONS: &[Resolution] = &[
    Resolution::new(3840, 2160),
    Resolution::new(2560, 1440),
    Resolution::new(1920, 1080),
    Resolution::new(1600, 900),
    Resolution::new(1366, 768),
    Resolution::new(1280, 800),
    Resolution::new(1280, 720),
    Resolution::new(1024, 768),
    Resolution::new(800, 600),
    Resolution::new(640, 480),
    Resolution::new(320, 240),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Audio,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyntheticSource {
    TestVideo,
    TestAudio,
}

#[derive(Clone, Debug)]
pub enum DeviceBackend {
    Gst(gst::Device),
    Synthetic(SyntheticSource),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoFormat {
    pub fourcc: String,
    pub description: String,
}

impl VideoFormat {
    pub fn label(&self) -> String {
        let description = self.description.trim();
        if description.is_empty() || description.eq_ignore_ascii_case(&self.fourcc) {
            self.fourcc.clone()
        } else {
            format!("{} — {}", self.fourcc, description)
        }
    }
}

#[derive(Clone, Debug)]
pub struct MediaDevice {
    pub id: String,
    pub name: String,
    pub api: String,
    pub path: Option<String>,
    pub is_default: bool,
    pub is_monitor: bool,
    pub kind: MediaKind,
    pub backend: DeviceBackend,
}

impl MediaDevice {
    pub fn is_synthetic(&self) -> bool {
        matches!(self.backend, DeviceBackend::Synthetic(_))
    }

    pub fn details(&self) -> String {
        match (&self.path, self.api.as_str()) {
            (Some(path), api) => format!("{api} · {path}"),
            (None, "test") => "sorgente sintetica".to_string(),
            (None, api) => api.to_string(),
        }
    }

    /// Creates the live GStreamer source element for this device.
    pub fn create_source(&self) -> Result<gst::Element, String> {
        match &self.backend {
            DeviceBackend::Synthetic(SyntheticSource::TestVideo) => {
                let src = gst::ElementFactory::make("videotestsrc")
                    .property("is-live", true)
                    .build()
                    .map_err(|e| format!("videotestsrc non disponibile: {e}"))?;
                src.set_property_from_str("pattern", "ball");
                Ok(src)
            }
            DeviceBackend::Synthetic(SyntheticSource::TestAudio) => {
                let src = gst::ElementFactory::make("audiotestsrc")
                    .property("is-live", true)
                    .property("freq", 440.0f64)
                    .property("volume", 0.12f64)
                    .build()
                    .map_err(|e| format!("audiotestsrc non disponibile: {e}"))?;
                src.set_property_from_str("wave", "sine");
                Ok(src)
            }
            DeviceBackend::Gst(device) => device
                .create_element(None)
                .map_err(|e| {
                    tr_args(
                        "Could not open “{name}”: {err}",
                        &[("{name}", self.name.clone()), ("{err}", e.to_string())],
                    )
                }),
        }
    }

    /// Lists the video pixel formats supported at `resolution`. For a `None`
    /// resolution, lists every format exposed by the device.
    pub fn formats_for_resolution(&self, resolution: Option<Resolution>) -> Vec<VideoFormat> {
        if self.kind != MediaKind::Video || self.is_synthetic() || self.api != "v4l2" {
            return Vec::new();
        }
        let Some(path) = &self.path else {
            return Vec::new();
        };
        query_v4l2_formats(path, resolution)
    }

    pub fn resolutions(&self) -> Vec<Resolution> {
        if self.kind != MediaKind::Video {
            return Vec::new();
        }
        if self.is_synthetic() {
            return vec![
                Resolution::new(1920, 1080),
                Resolution::new(1280, 720),
                Resolution::new(640, 480),
            ];
        }
        if self.api == "v4l2" {
            if let Some(path) = &self.path {
                let sizes = query_v4l2_resolutions(path);
                if !sizes.is_empty() {
                    return sizes;
                }
            }
        }
        COMMON_RESOLUTIONS.to_vec()
    }
}

#[derive(Clone, Default, Debug)]
pub struct DeviceCatalog {
    pub cameras: Vec<MediaDevice>,
    pub microphones: Vec<MediaDevice>,
}

impl DeviceCatalog {
    pub fn camera_for(&self, id: Option<&str>) -> Option<&MediaDevice> {
        if let Some(id) = id {
            if let Some(device) = self.cameras.iter().find(|d| d.id == id) {
                return Some(device);
            }
        }
        self.cameras.first()
    }

    pub fn microphone_for(&self, id: Option<&str>) -> Option<&MediaDevice> {
        if let Some(id) = id {
            if let Some(device) = self.microphones.iter().find(|d| d.id == id) {
                return Some(device);
            }
        }
        self.microphones
            .iter()
            .find(|d| d.is_default)
            .or_else(|| self.microphones.first())
    }
}

pub fn test_mode_enabled() -> bool {
    std::env::var_os(TEST_MODE_ENV).is_some_and(|value| {
        let value = value.to_string_lossy();
        !value.is_empty() && value != "0" && !value.eq_ignore_ascii_case("false")
    })
}

pub fn probe_devices() -> DeviceCatalog {
    if test_mode_enabled() {
        return synthetic_catalog();
    }

    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Video/Source"), None);
    monitor.add_filter(Some("Audio/Source"), None);
    if let Err(err) = monitor.start() {
        eprintln!("DeviceMonitor: {err}");
        return DeviceCatalog::default();
    }

    // Device providers are asynchronous. Give fast providers (v4l2, pulse, pipewire)
    // a moment to publish their devices, then take the snapshot.
    std::thread::sleep(Duration::from_millis(450));
    let devices = monitor.devices();
    monitor.stop();

    let mut catalog = DeviceCatalog::default();
    let mut seen_ids: HashSet<String> = HashSet::new();

    for device in devices {
        let kind = if device.has_classes("Video/Source") {
            MediaKind::Video
        } else if device.has_classes("Audio/Source") {
            MediaKind::Audio
        } else {
            continue;
        };
        let props = device.properties();
        let get_str = |key: &str| -> Option<String> {
            props
                .as_ref()
                .and_then(|p| p.get::<&str>(key).ok())
                .map(|s| s.to_string())
        };
        let name = device.display_name().to_string();
        let api = get_str("device.api").unwrap_or_else(|| "unknown".to_string());
        let path = get_str("device.path")
            .or_else(|| get_str("api.v4l2.path"))
            .or_else(|| get_str("v4l2.device"))
            .or_else(|| {
                get_str("device.string").filter(|s| s.starts_with("/dev/"))
            });
        let is_default = props
            .as_ref()
            .and_then(|p| p.get::<bool>("is-default").ok())
            .unwrap_or(false);
        let is_monitor = get_str("device.class").is_some_and(|c| c == "monitor");

        let raw_key = path
            .clone()
            .or_else(|| get_str("device.string"))
            .unwrap_or_else(|| name.clone());
        let mut id = format!(
            "{}:{}:{}",
            match kind {
                MediaKind::Video => "video",
                MediaKind::Audio => "audio",
            },
            api,
            raw_key
        );
        if !seen_ids.insert(id.clone()) {
            let mut suffix = 2;
            loop {
                let candidate = format!("{id}#{suffix}");
                if seen_ids.insert(candidate.clone()) {
                    id = candidate;
                    break;
                }
                suffix += 1;
            }
        }

        let display_name = if name.trim().is_empty() || name.eq_ignore_ascii_case("unknown") {
            path.clone().unwrap_or_else(|| raw_key.clone())
        } else {
            name
        };

        let media = MediaDevice {
            id,
            name: display_name,
            api,
            path,
            is_default,
            is_monitor,
            kind,
            backend: DeviceBackend::Gst(device),
        };

        match kind {
            MediaKind::Video => catalog.cameras.push(media),
            MediaKind::Audio => catalog.microphones.push(media),
        }
    }

    // Prefer PipeWire cameras (portal + DMA-BUF friendly), then regular V4L2 devices.
    catalog.cameras.sort_by(|a, b| {
        let rank = |d: &MediaDevice| match d.api.as_str() {
            "pipewire" => 0,
            "v4l2" => 1,
            _ => 2,
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    // Hide monitor (loopback) audio devices: recording from them is rarely intended.
    catalog.microphones.retain(|d| !d.is_monitor);
    catalog.microphones.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    catalog
}

pub fn synthetic_catalog() -> DeviceCatalog {
    DeviceCatalog {
        cameras: vec![MediaDevice {
            id: "video:test:videotestsrc".to_string(),
            name: "Telecamera di prova (videotestsrc)".to_string(),
            api: "test".to_string(),
            path: None,
            is_default: true,
            is_monitor: false,
            kind: MediaKind::Video,
            backend: DeviceBackend::Synthetic(SyntheticSource::TestVideo),
        }],
        microphones: vec![MediaDevice {
            id: "audio:test:audiotestsrc".to_string(),
            name: "Microfono di prova (audiotestsrc)".to_string(),
            api: "test".to_string(),
            path: None,
            is_default: true,
            is_monitor: false,
            kind: MediaKind::Audio,
            backend: DeviceBackend::Synthetic(SyntheticSource::TestAudio),
        }],
    }
}

/// Picks a sensible default resolution for a camera when the user left it on
/// "Automatica": 720p when available, otherwise the best size up to 1080p.
pub fn auto_resolution(device: &MediaDevice) -> Option<Resolution> {
    let available = device.resolutions();
    if available.is_empty() {
        return None;
    }
    if available.contains(&Resolution::new(1280, 720)) {
        return Some(Resolution::new(1280, 720));
    }
    available
        .iter()
        .copied()
        .filter(|r| r.width <= 1920 && r.height <= 1080)
        .max_by_key(|r| r.width * r.height)
        .or_else(|| available.iter().copied().min_by_key(|r| r.width * r.height))
}

// ---------------------------------------------------------------------------
// V4L2 resolution enumeration (via the safe `v4l` crate)
// ---------------------------------------------------------------------------

fn frame_size_supports(size: &FrameSizeEnum, resolution: Resolution) -> bool {
    match size {
        FrameSizeEnum::Discrete(d) => {
            d.width == resolution.width && d.height == resolution.height
        }
        FrameSizeEnum::Stepwise(s) => {
            let w_ok = resolution.width >= s.min_width
                && resolution.width <= s.max_width
                && (s.step_width == 0
                    || (resolution.width - s.min_width) % s.step_width == 0);
            let h_ok = resolution.height >= s.min_height
                && resolution.height <= s.max_height
                && (s.step_height == 0
                    || (resolution.height - s.min_height) % s.step_height == 0);
            w_ok && h_ok
        }
    }
}

fn query_v4l2_formats(path: &str, resolution: Option<Resolution>) -> Vec<VideoFormat> {
    let Ok(device) = Device::with_path(path) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut formats = Vec::new();
    for fmt in device.formats().flatten() {
        let fourcc = String::from_utf8_lossy(&fmt.fourcc.repr).to_string();
        if fourcc.is_empty() || !seen.insert(fourcc.clone()) {
            continue;
        }
        if format_caps(&fourcc, resolution).is_none() {
            continue;
        }
        let supported = match resolution {
            Some(res) => device
                .frame_sizes(fmt.fourcc)
                .flatten()
                .any(|size| frame_size_supports(&size, res)),
            None => {
                let mut sizes = device.frame_sizes(fmt.fourcc).flatten().peekable();
                sizes.peek().is_some()
            }
        };
        if supported {
            formats.push(VideoFormat {
                fourcc,
                description: fmt.description,
            });
        }
    }
    formats
}

/// Maps a V4L2 FourCC to the GStreamer caps used by `v4l2src`.
pub fn format_caps(fourcc: &str, resolution: Option<Resolution>) -> Option<gst::Caps> {
    let raw_caps = |format: &str| -> gst::Caps {
        let mut builder = gst::Caps::builder("video/x-raw").field("format", format);
        if let Some(res) = resolution {
            builder = builder
                .field("width", res.width as i32)
                .field("height", res.height as i32);
        }
        builder.build()
    };
    let compressed_caps = |name: &str| -> gst::Caps {
        let mut builder = gst::Caps::builder(name);
        if let Some(res) = resolution {
            builder = builder
                .field("width", res.width as i32)
                .field("height", res.height as i32);
        }
        builder.build()
    };
    let mpeg_caps = |version: i32, systemstream: Option<bool>| -> gst::Caps {
        let mut builder = gst::Caps::builder("video/mpeg").field("mpegversion", version);
        if let Some(systemstream) = systemstream {
            builder = builder.field("systemstream", systemstream);
        }
        if let Some(res) = resolution {
            builder = builder
                .field("width", res.width as i32)
                .field("height", res.height as i32);
        }
        builder.build()
    };
    let upper = fourcc.to_ascii_uppercase();
    let d = upper.as_str();
    match d {
        "MJPG" | "JPEG" => Some(compressed_caps("image/jpeg")),
        "YUYV" | "YUY2" => Some(raw_caps("YUY2")),
        "UYVY" => Some(raw_caps("UYVY")),
        "YVYU" => Some(raw_caps("YVYU")),
        "NV12" => Some(raw_caps("NV12")),
        "NV21" => Some(raw_caps("NV21")),
        "NV16" => Some(raw_caps("NV16")),
        "NV61" => Some(raw_caps("NV61")),
        "NV24" => Some(raw_caps("NV24")),
        "YU12" | "I420" => Some(raw_caps("I420")),
        "YV12" => Some(raw_caps("YV12")),
        "Y42B" | "422P" => Some(raw_caps("Y42B")),
        "Y41B" | "411P" => Some(raw_caps("Y41B")),
        "YUV9" => Some(raw_caps("YUV9")),
        "RGB3" => Some(raw_caps("RGB")),
        "BGR3" => Some(raw_caps("BGR")),
        "RGB4" => Some(raw_caps("xBGR")),
        "BGR4" => Some(raw_caps("BGRx")),
        "RGBP" | "RGB565" => Some(raw_caps("RGB16")),
        "RGBO" | "RGB555" => Some(raw_caps("RGB15")),
        "GREY" | "Y800" | "Y8" => Some(raw_caps("GRAY8")),
        "MPG1" => Some(mpeg_caps(1, None)),
        "MPG2" | "MPEG" => Some(mpeg_caps(2, None)),
        "MPG4" => Some(mpeg_caps(4, Some(false))),
        "H264" => {
            let mut builder = gst::Caps::builder("video/x-h264")
                .field("stream-format", "byte-stream")
                .field("alignment", "au");
            if let Some(res) = resolution {
                builder = builder
                    .field("width", res.width as i32)
                    .field("height", res.height as i32);
            }
            Some(builder.build())
        }
        "H265" | "HEVC" => Some(compressed_caps("video/x-h265")),
        "VP80" => Some(compressed_caps("video/x-vp8")),
        "VP90" => Some(compressed_caps("video/x-vp9")),
        _ => None,
    }
}

fn query_v4l2_resolutions(path: &str) -> Vec<Resolution> {
    let Ok(device) = Device::with_path(path) else {
        return Vec::new();
    };

    let mut found: HashSet<(u32, u32)> = HashSet::new();
    for format in device.formats().flatten() {
        for size in device.frame_sizes(format.fourcc).flatten() {
            match size {
                FrameSizeEnum::Discrete(d) => {
                    if d.width >= 160 && d.height >= 120 {
                        found.insert((d.width, d.height));
                    }
                }
                FrameSizeEnum::Stepwise(s) => {
                    for candidate in COMMON_RESOLUTIONS {
                        let w_ok = candidate.width >= s.min_width
                            && candidate.width <= s.max_width
                            && (s.step_width == 0
                                || (candidate.width - s.min_width) % s.step_width == 0);
                        let h_ok = candidate.height >= s.min_height
                            && candidate.height <= s.max_height
                            && (s.step_height == 0
                                || (candidate.height - s.min_height) % s.step_height == 0);
                        if w_ok && h_ok {
                            found.insert((candidate.width, candidate.height));
                        }
                    }
                }
            }
        }
    }

    let mut sizes: Vec<Resolution> = found
        .into_iter()
        .map(|(w, h)| Resolution::new(w, h))
        .collect();
    sizes.sort_by(|a, b| (b.width * b.height).cmp(&(a.width * a.height)));
    sizes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_resolution_prefers_720p() {
        let catalog = synthetic_catalog();
        let cam = &catalog.cameras[0];
        assert_eq!(auto_resolution(cam), Some(Resolution::new(1280, 720)));
    }
}
