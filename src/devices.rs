use std::collections::HashSet;
use std::ffi::CString;
use std::time::Duration;

use gstreamer as gst;
use gst::prelude::*;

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
// V4L2 resolution enumeration
// ---------------------------------------------------------------------------

const V4L2_BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
const V4L2_FRMSIZE_TYPE_DISCRETE: u32 = 1;
const V4L2_FRMSIZE_TYPE_STEPWISE: u32 = 2;

#[repr(C)]
struct V4l2FmtDesc {
    index: u32,
    type_: u32,
    flags: u32,
    description: [u8; 32],
    pixelformat: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FrmSizeDiscrete {
    width: u32,
    height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FrmSizeStepwise {
    min_width: u32,
    max_width: u32,
    step_width: u32,
    min_height: u32,
    max_height: u32,
    step_height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
union FrmSizeUnion {
    discrete: FrmSizeDiscrete,
    stepwise: FrmSizeStepwise,
    _pad: [u32; 6],
}

#[repr(C)]
struct V4l2FrmSizeEnum {
    index: u32,
    pixel_format: u32,
    type_: u32,
    size: FrmSizeUnion,
    reserved: [u32; 2],
}

const fn iowr(kind: u8, nr: u8, size: usize) -> libc::c_ulong {
    ((3u64 << 30) | ((size as u64) << 16) | ((kind as u64) << 8) | nr as u64) as libc::c_ulong
}

fn query_v4l2_resolutions(path: &str) -> Vec<Resolution> {
    let Ok(c_path) = CString::new(path) else {
        return Vec::new();
    };
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Vec::new();
    }

    let mut found: HashSet<(u32, u32)> = HashSet::new();
    let enum_fmt_req = iowr(b'V', 2, std::mem::size_of::<V4l2FmtDesc>());
    let enum_size_req = iowr(b'V', 74, std::mem::size_of::<V4l2FrmSizeEnum>());

    for fmt_index in 0..64u32 {
        let mut fmt = V4l2FmtDesc {
            index: fmt_index,
            type_: V4L2_BUF_TYPE_VIDEO_CAPTURE,
            flags: 0,
            description: [0; 32],
            pixelformat: 0,
            mbus_code: 0,
            reserved: [0; 3],
        };
        let rc = unsafe { libc::ioctl(fd, enum_fmt_req, &mut fmt as *mut _) };
        if rc != 0 {
            break;
        }

        for size_index in 0..128u32 {
            let mut size = V4l2FrmSizeEnum {
                index: size_index,
                pixel_format: fmt.pixelformat,
                type_: 0,
                size: FrmSizeUnion {
                    _pad: [0; 6],
                },
                reserved: [0; 2],
            };
            let rc = unsafe { libc::ioctl(fd, enum_size_req, &mut size as *mut _) };
            if rc != 0 {
                break;
            }
            if size.type_ == V4L2_FRMSIZE_TYPE_DISCRETE {
                let d = unsafe { size.size.discrete };
                if d.width >= 160 && d.height >= 120 {
                    found.insert((d.width, d.height));
                }
            } else if size.type_ == V4L2_FRMSIZE_TYPE_STEPWISE {
                let s = unsafe { size.size.stepwise };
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

    unsafe {
        libc::close(fd);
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
    fn v4l2_ioctl_layout_matches_kernel_headers() {
        assert_eq!(std::mem::size_of::<V4l2FmtDesc>(), 64);
        assert_eq!(std::mem::size_of::<V4l2FrmSizeEnum>(), 44);
        assert_eq!(
            iowr(b'V', 2, std::mem::size_of::<V4l2FmtDesc>()),
            0xC040_5602
        );
        assert_eq!(
            iowr(b'V', 74, std::mem::size_of::<V4l2FrmSizeEnum>()),
            0xC02C_564A
        );
    }

    #[test]
    fn auto_resolution_prefers_720p() {
        let catalog = synthetic_catalog();
        let cam = &catalog.cameras[0];
        assert_eq!(auto_resolution(cam), Some(Resolution::new(1280, 720)));
    }
}
