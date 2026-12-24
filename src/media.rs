use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use image_webp::{ColorType, EncoderParams, WebPEncoder};

use crate::i18n::{tr, tr_args};
use crate::settings::{QualityMode, WebpSettings, CONFIG_DIR_NAME};

const THUMBNAIL_WIDTH: i32 = 192;
const THUMBNAIL_HEIGHT: i32 = 108;
const THUMBNAIL_DISCARD_FRAMES: usize = 5;
const THUMBNAIL_MAX_CANDIDATES: usize = 20;

/// Extracts the next frame from a packed RGB appsink. The YUV -> RGB
/// conversion is performed upstream by GStreamer's `videoconvert` (SIMD
/// accelerated); here we only strip any row padding.
pub fn sample_to_rgb(sample: &gst::Sample) -> Result<(u32, u32, Vec<u8>), String> {
    let caps = sample.caps().ok_or_else(|| tr("Frame without caps"))?;
    let info = gst_video::VideoInfo::from_caps(&caps)
        .map_err(|e| tr_args("Invalid video caps: {err}", &[("{err}", e.to_string())]))?;
    if info.format() != gst_video::VideoFormat::Rgb {
        return Err(tr_args(
            "Unexpected video format: {format:?} (expected RGB)",
            &[("{format:?}", format!("{:?}", info.format()))],
        ));
    }
    let width = info.width() as usize;
    let height = info.height() as usize;
    let stride = info.stride()[0];
    if stride < 0 {
        return Err(tr("Negative video stride not supported"));
    }
    let stride = stride as usize;
    let row_bytes = width * 3;
    if stride < row_bytes {
        return Err(tr("Video stride shorter than the row"));
    }
    let buffer = sample.buffer_owned().ok_or_else(|| tr("Frame without buffer"))?;
    let frame = gst_video::VideoFrame::from_buffer_readable(buffer, &info)
        .map_err(|_| tr("Could not map the video frame"))?;
    let data = frame
        .plane_data(0)
        .map_err(|e| tr_args("RGB plane: {err}", &[("{err}", e.to_string())]))?;
    if stride == row_bytes {
        let expected = row_bytes * height;
        if data.len() < expected {
            return Err(tr("Truncated RGB frame"));
        }
        return Ok((width as u32, height as u32, data[..expected].to_vec()));
    }
    let mut rgb = vec![0u8; row_bytes * height];
    for row in 0..height {
        let src = &data[row * stride..row * stride + row_bytes];
        rgb[row * row_bytes..(row + 1) * row_bytes].copy_from_slice(src);
    }
    Ok((width as u32, height as u32, rgb))
}

pub fn encode_webp(
    rgb: &[u8],
    width: u32,
    height: u32,
    settings: &WebpSettings,
) -> Result<Vec<u8>, String> {
    let mut params = EncoderParams::default();
    params.use_lossy = !settings.mode.is_lossless();
    params.lossy_quality = settings.quality.clamp(1, 100);
    // Keep the lossless path deterministic and independent of lossy settings.
    if settings.mode.is_lossless() {
        params.use_predictor_transform = true;
    }

    let mut output = Vec::new();
    {
        let mut encoder = WebPEncoder::new(&mut output);
        encoder.set_params(params);
        encoder
            .encode(rgb, width, height, ColorType::Rgb8)
            .map_err(|e| tr_args("WebP encoding failed: {err}", &[("{err}", e.to_string())]))?;
    }
    Ok(output)
}

/// Encodes a captured RGB frame as WebP and writes it atomically.
pub fn save_webp_atomic(
    path: &Path,
    width: u32,
    height: u32,
    rgb: &[u8],
    settings: &WebpSettings,
) -> Result<u64, String> {
    let bytes = encode_webp(rgb, width, height, settings)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| {
                tr_args(
                    "Could not create {path}: {err}",
                    &[("{path}", parent.display().to_string()), ("{err}", e.to_string())],
                )
            })?;
    }
    let tmp = path.with_extension("webp.tmp");
    fs::write(&tmp, &bytes).map_err(|e| {
        tr_args(
            "Could not write {path}: {err}",
            &[("{path}", tmp.display().to_string()), ("{err}", e.to_string())],
        )
    })?;
    fs::rename(&tmp, path).map_err(|e| {
        tr_args(
            "Could not save {path}: {err}",
            &[("{path}", path.display().to_string()), ("{err}", e.to_string())],
        )
    })?;
    Ok(bytes.len() as u64)
}

fn frame_score(rgb: &[u8]) -> f64 {
    let pixels = (rgb.len() / 3).max(1) as f64;
    let mut sum = 0u64;
    let mut sum_sq = 0u64;
    for pixel in rgb.chunks_exact(3) {
        let luma = (54 * pixel[0] as u64 + 183 * pixel[1] as u64 + 19 * pixel[2] as u64) >> 8;
        sum += luma;
        sum_sq += luma * luma;
    }
    let mean = sum as f64 / pixels;
    let variance = (sum_sq as f64 / pixels - mean * mean).max(0.0);
    mean * (variance.sqrt() + 1.0)
}

fn video_thumbnail_path(video_path: &Path) -> PathBuf {
    let dir = glib::user_cache_dir()
        .join(CONFIG_DIR_NAME)
        .join("thumbnails");
    let stem = video_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("video");
    dir.join(format!("{stem}.webp"))
}

/// Extracts the first video frame after saving a recording and stores it as a
/// small WebP thumbnail in the XDG cache directory.
pub fn save_video_thumbnail(video_path: &Path) -> Result<PathBuf, String> {
    let pipeline = gst::Pipeline::new();
    let make = |factory: &str, name: &str| -> Result<gst::Element, String> {
        gst::ElementFactory::make(factory)
            .name(name)
            .build()
            .map_err(|e| tr_args(
                "GStreamer element “{factory}” not available: {err}",
                &[("{factory}", factory.to_string()), ("{err}", e.to_string())],
            ))
    };
    let filesrc = make("filesrc", "thumb_source")?;
    filesrc.set_property("location", video_path.to_string_lossy().as_ref());
    let decodebin = make("decodebin", "thumb_decode")?;
    // Force software decoding for thumbnails: hardware decoders such as VA-API
    // may expose buffers that get corrupted when converted to system RGB.
    decodebin.set_property("force-sw-decoders", true);
    let convert = make("videoconvert", "thumb_convert")?;
    let scale = make("videoscale", "thumb_scale")?;
    scale.set_property("add-borders", true);
    let caps_filter = make("capsfilter", "thumb_caps")?;
    caps_filter.set_property(
        "caps",
        gst::Caps::builder("video/x-raw")
            .field("format", "RGB")
            .field("width", THUMBNAIL_WIDTH)
            .field("height", THUMBNAIL_HEIGHT)
            .build(),
    );
    let sink_el = make("appsink", "thumb_sink")?;
    sink_el.set_property("emit-signals", false);
    sink_el.set_property("sync", false);
    sink_el.set_property("async", false);
    sink_el.set_property("max-buffers", 4u32);
    sink_el.set_property("drop", true);
    let appsink = sink_el
        .clone()
        .downcast::<gst_app::AppSink>()
        .map_err(|_| tr("Invalid appsink"))?;

    pipeline
        .add_many([&filesrc, &decodebin, &convert, &scale, &caps_filter, sink_el.upcast_ref()])
        .map_err(|e| tr_args("Could not add “{name}” to the pipeline: {err}", &[("{name}", "thumbnail".to_string()), ("{err}", e.to_string())]))?;
    gst::Element::link(&filesrc, &decodebin)
        .map_err(|_| tr("GStreamer link failed: {source} → {sink}").replace("{source}", "filesrc").replace("{sink}", "decodebin"))?;
    gst::Element::link_many([&convert, &scale, &caps_filter, appsink.upcast_ref()])
        .map_err(|_| "thumbnail pipeline link failed".to_string())?;

    let convert_sink = convert
        .static_pad("sink")
        .ok_or_else(|| tr("The GStreamer sink did not provide a GTK widget"))?;
    decodebin.connect_pad_added(move |_decodebin, pad| {
        if pad.direction() != gst::PadDirection::Src {
            return;
        }
        let caps = pad.query_caps(None);
        let is_video = caps
            .structure(0)
            .map(|s| s.name().starts_with("video/x-raw"))
            .unwrap_or(false);
        if is_video {
            let _ = pad.link(&convert_sink);
        }
    });

    pipeline
        .set_state(gst::State::Playing)
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut frame_index = 0usize;
    let total_to_inspect = THUMBNAIL_DISCARD_FRAMES + THUMBNAIL_MAX_CANDIDATES;
    // (score, width, height, rgb)
    let mut best_candidate: Option<(f64, u32, u32, Vec<u8>)> = None;
    let mut best_early: Option<(f64, u32, u32, Vec<u8>)> = None;
    while Instant::now() < deadline && frame_index < total_to_inspect {
        let Some(sample) =
            appsink.try_pull_sample(gst::ClockTime::from_nseconds(200_000_000))
        else {
            if appsink.is_eos() {
                break;
            }
            continue;
        };
        let (width, height, rgb) = sample_to_rgb(&sample)?;
        let score = frame_score(&rgb);
        let candidate = (score, width, height, rgb);
        if frame_index < THUMBNAIL_DISCARD_FRAMES {
            if best_early
                .as_ref()
                .is_none_or(|(best_score, ..)| score > *best_score)
            {
                best_early = Some(candidate);
            }
        } else if best_candidate
            .as_ref()
            .is_none_or(|(best_score, ..)| score > *best_score)
        {
            best_candidate = Some(candidate);
        }
        frame_index += 1;
    }
    let _ = pipeline.set_state(gst::State::Null);
    let (_, width, height, rgb) = best_candidate
        .or(best_early)
        .ok_or_else(|| tr("No frame received from the webcam for the photo"))?;

    let thumb_path = video_thumbnail_path(video_path);
    if let Some(parent) = thumb_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let settings = WebpSettings {
        mode: QualityMode::Lossy,
        quality: 78,
    };
    let bytes = encode_webp(&rgb, width, height, &settings)?;
    let tmp = thumb_path.with_extension("webp.tmp");
    fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &thumb_path).map_err(|e| e.to_string())?;
    Ok(thumb_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_lossy_and_lossless_webp() {
        let mut rgb = Vec::new();
        for y in 0..32u8 {
            for x in 0..48u8 {
                rgb.extend_from_slice(&[x * 5, y * 7, (x ^ y) * 4]);
            }
        }
        let lossy = encode_webp(
            &rgb,
            48,
            32,
            &WebpSettings {
                mode: crate::settings::QualityMode::Lossy,
                quality: 80,
            },
        )
        .unwrap();
        assert_eq!(&lossy[0..4], b"RIFF");
        assert_eq!(&lossy[8..12], b"WEBP");
        assert!(lossy.windows(4).any(|w| w == b"VP8 "));

        let lossless = encode_webp(
            &rgb,
            48,
            32,
            &WebpSettings {
                mode: crate::settings::QualityMode::Lossless,
                quality: 80,
            },
        )
        .unwrap();
        assert_eq!(&lossless[0..4], b"RIFF");
        assert!(lossless.windows(4).any(|w| w == b"VP8L"));

        // Decode the lossless image and check exact round-trip.
        let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(&lossless)).unwrap();
        let mut decoded = vec![0u8; decoder.output_buffer_size().unwrap()];
        decoder.read_image(&mut decoded).unwrap();
        assert_eq!(decoded, rgb);
    }
}
