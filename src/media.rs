use std::fs;
use std::path::Path;

use gstreamer as gst;
use gstreamer_video as gst_video;
use image_webp::{ColorType, EncoderParams, WebPEncoder};

use crate::i18n::{tr, tr_args};
use crate::settings::WebpSettings;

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
