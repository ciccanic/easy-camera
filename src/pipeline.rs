use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer_app as gst_app;
use gst::prelude::*;

use crate::devices::{format_caps, MediaDevice};
use crate::events::AppEvent;
use crate::i18n::{tr, tr_args};
use crate::media;
use crate::settings::{AudioCodec, AudioSettings, QualityMode, Resolution, VideoCodec, VideoSettings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SinkKind {
    /// GStreamer `gtkglsink`: uploads frames with `glupload` and renders them
    /// through an OpenGL texture (DMA-BUF / GLMemory buffers stay on the GPU).
    Gl,
    /// Software fallback used only when the GL sink cannot be initialised
    /// (for example on an X server without an ARGB GLX visual).
    Software,
}

impl SinkKind {
    pub fn label(self) -> &'static str {
        match self {
            SinkKind::Gl => "OpenGL (gtkglsink)",
            SinkKind::Software => "software (gtksink, fallback)",
        }
    }
}

/// Thread-safe handle to the photo capture branch of the preview pipeline.
#[derive(Clone)]
pub struct PhotoHandle {
    valve: gst::Element,
    appsink: gst_app::AppSink,
}

impl PhotoHandle {
    /// Grabs one RGB frame (already converted by GStreamer's `videoconvert`).
    /// The valve is only opened for the duration of the capture, so the branch
    /// stays dormant otherwise.
    pub fn capture_rgb(&self) -> Result<(u32, u32, Vec<u8>), String> {
        self.valve.set_property("drop", false);
        let result = (|| {
            let deadline = Instant::now() + Duration::from_secs(4);
            while Instant::now() < deadline {
                if let Some(sample) = self
                    .appsink
                    .try_pull_sample(Some(gst::ClockTime::from_nseconds(200_000_000)))
                {
                    return media::sample_to_rgb(&sample);
                }
            }
            Err(tr("No frame received from the webcam for the photo"))
        })();
        self.valve.set_property("drop", true);
        result
    }
}

pub struct PreviewPipeline {
    pub pipeline: gst::Pipeline,
    pub photo: PhotoHandle,
    /// Number of video buffers received from the camera since pipeline start.
    pub frames: Arc<AtomicU64>,
}

impl PreviewPipeline {
    pub fn stop(&self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

pub struct RecordingPipeline {
    pub pipeline: gst::Pipeline,
    pub output_path: PathBuf,
    pub had_audio: bool,
    /// Number of video buffers received from the camera since pipeline start.
    pub frames: Arc<AtomicU64>,
}

impl RecordingPipeline {
    /// Best-effort immediate stop without waiting for EOS (only used as a
    /// last-resort cleanup when the application is exiting unexpectedly).
    pub fn stop_now(&self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }

    /// Sends EOS, waits for the muxer to finish writing the WebM index and
    /// duration, then releases the pipeline. Must run off the GTK main thread.
    pub fn finalize(self) -> Result<(), String> {
        // Send EOS into each encoding branch just upstream of its queue, so
        // the event is ordered after buffered frames without touching the
        // live camera source or the preview sink. Each send happens on its own
        // thread so a blocked pad cannot prevent the timeout below.
        let mut eos_threads = Vec::new();
        let video_pad = self
            .pipeline
            .by_name("record_queue")
            .and_then(|queue| queue.static_pad("sink"))
            .and_then(|sink| sink.peer());
        if let Some(pad) = video_pad {
            eos_threads.push(std::thread::spawn(move || {
                let _ = pad.push_event(gst::event::Eos::new());
            }));
        }
        if let Some(source) = self.pipeline.by_name("audio_source") {
            eos_threads.push(std::thread::spawn(move || {
                let _ = source.send_event(gst::event::Eos::new());
            }));
        }
        if eos_threads.is_empty() {
            let pipeline = self.pipeline.clone();
            eos_threads.push(std::thread::spawn(move || {
                let _ = pipeline.send_event(gst::event::Eos::new());
            }));
        }
        let bus = self
            .pipeline
            .bus()
            .ok_or_else(|| tr("GStreamer bus not available"))?;

        let deadline = Instant::now() + Duration::from_secs(180);
        let mut error: Option<String> = None;
        loop {
            let now = Instant::now();
            if now >= deadline {
                error = Some(tr("Timeout while finalizing the video"));
                break;
            }
            let remaining = deadline.saturating_duration_since(now);
            match bus.timed_pop_filtered(
                Some(gst::ClockTime::from_nseconds(remaining.as_nanos() as u64)),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            ) {
                Some(msg) => match msg.view() {
                    gst::MessageView::Eos(_) => break,
                    gst::MessageView::Error(err) => {
                        error = Some(format_bus_error(&msg, &err));
                        break;
                    }
                    _ => {}
                },
                None => {
                    error = Some(tr("Timeout while finalizing the video"));
                    break;
                }
            }
        }
        let _ = self.pipeline.set_state(gst::State::Null);
        for thread in eos_threads {
            let _ = thread.join();
        }
        match error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

// ---------------------------------------------------------------------------
// Element helpers
// ---------------------------------------------------------------------------

fn add(pipeline: &gst::Pipeline, factory: &str, name: &str) -> Result<gst::Element, String> {
    let element = gst::ElementFactory::make(factory)
        .name(name)
        .build()
        .map_err(|e| {
            tr_args(
                "GStreamer element “{factory}” not available: {err}",
                &[("{factory}", factory.to_string()), ("{err}", e.to_string())],
            )
        })?;
    pipeline
        .add(&element)
        .map_err(|e| {
            tr_args(
                "Could not add “{name}” to the pipeline: {err}",
                &[("{name}", name.to_string()), ("{err}", e.to_string())],
            )
        })?;
    Ok(element)
}

fn link(a: &gst::Element, b: &gst::Element) -> Result<(), String> {
    gst::Element::link(a, b)
        .map_err(|_| {
            tr_args(
                "GStreamer link failed: {source} → {sink}",
                &[
                    ("{source}", a.name().to_string()),
                    ("{sink}", b.name().to_string()),
                ],
            )
        })
}

fn link_chain(elements: &[&gst::Element]) -> Result<(), String> {
    for pair in elements.windows(2) {
        link(pair[0], pair[1])?;
    }
    Ok(())
}

fn add_queue(
    pipeline: &gst::Pipeline,
    name: &str,
    leaky: bool,
    max_buffers: u32,
) -> Result<gst::Element, String> {
    let queue = add(pipeline, "queue", name)?;
    queue.set_property_from_str("leaky", if leaky { "downstream" } else { "no" });
    queue.set_property("max-size-buffers", max_buffers);
    queue.set_property("max-size-bytes", 0u32);
    queue.set_property("max-size-time", 0u64);
    Ok(queue)
}

fn video_source_caps(
    camera: &MediaDevice,
    resolution: Option<Resolution>,
    video_format: Option<&str>,
) -> gst::Caps {
    if camera.is_synthetic() {
        let mut builder = gst::Caps::builder("video/x-raw");
        if let Some(res) = resolution {
            builder = builder
                .field("width", res.width as i32)
                .field("height", res.height as i32);
        }
        return builder
            .field("framerate", gst::Fraction::new(30, 1))
            .build();
    }

    if camera.api == "v4l2" {
        let formats = camera.formats_for_resolution(resolution);
        if !formats.is_empty() {
            let selected = video_format
                .and_then(|requested| {
                    formats
                        .iter()
                        .find(|format| format.fourcc.eq_ignore_ascii_case(requested))
                })
                .or_else(|| formats.first());
            if let Some(format) = selected {
                if let Some(caps) = format_caps(&format.fourcc, resolution) {
                    return caps;
                }
            }
        }
    }

    // Fallback for non-V4L2 sources (or when enumeration is unavailable):
    // advertise both raw and JPEG caps and let `decodebin` adapt at runtime.
    let build = |format: &str| {
        let mut builder = gst::Caps::builder(format);
        if let Some(res) = resolution {
            builder = builder
                .field("width", res.width as i32)
                .field("height", res.height as i32);
        }
        builder.build()
    };
    let mut caps = build("video/x-raw");
    caps.merge(build("image/jpeg"));
    caps
}

/// Adds the camera source, its caps filter and (for real devices) a
/// `decodebin` that transparently handles raw and Motion JPEG streams, then
/// links the resulting raw video into the given `tee`.
fn add_video_source_to_tee(
    pipeline: &gst::Pipeline,
    camera: &MediaDevice,
    resolution: Option<Resolution>,
    video_format: Option<&str>,
    tee: &gst::Element,
) -> Result<(), String> {
    let src = camera.create_source()?;
    src.set_property("name", "video_source");
    pipeline
        .add(&src)
        .map_err(|e| {
            tr_args(
                "Could not add the video source: {err}",
                &[("{err}", e.to_string())],
            )
        })?;
    let caps_filter = add(pipeline, "capsfilter", "source_caps")?;
    caps_filter.set_property("caps", video_source_caps(camera, resolution, video_format));
    link(&src, &caps_filter)?;

    if camera.is_synthetic() {
        link(&caps_filter, tee)?;
        return Ok(());
    }

    let decodebin = add(pipeline, "decodebin", "video_decode")?;
    link(&caps_filter, &decodebin)?;
    let tee = tee.clone();
    decodebin.connect_pad_added(move |_decodebin, pad| {
        if pad.direction() != gst::PadDirection::Src {
            return;
        }
        let Some(tee_sink) = tee.static_pad("sink") else {
            return;
        };
        if tee_sink.is_linked() {
            return;
        }
        if let Err(err) = pad.link(&tee_sink) {
            eprintln!("Collegamento uscita decoder video fallito: {err}");
        }
    });
    Ok(())
}

/// Adds the preview branch after a tee and returns its first element and the
/// GTK widget that displays the video.
fn attach_frame_counter(queue: &gst::Element) -> Arc<AtomicU64> {
    let counter = Arc::new(AtomicU64::new(0));
    let Some(pad) = queue.static_pad("sink") else {
        return counter;
    };
    let counted = counter.clone();
    pad.add_probe(gst::PadProbeType::BUFFER, move |_pad, info| {
        if matches!(info.data, Some(gst::PadProbeData::Buffer(_))) {
            counted.fetch_add(1, Ordering::Relaxed);
        }
        gst::PadProbeReturn::Ok
    });
    counter
}

fn add_preview_branch(
    pipeline: &gst::Pipeline,
    sink_kind: SinkKind,
) -> Result<(gst::Element, gtk::Widget, Arc<AtomicU64>), String> {
    let queue = add_queue(pipeline, "preview_queue", true, 2)?;
    let sink = match sink_kind {
        SinkKind::Gl => {
            let upload = add(pipeline, "glupload", "gl_upload")?;
            let convert = add(pipeline, "glcolorconvert", "gl_colorconvert")?;
            let sink = add(pipeline, "gtkglsink", "video_sink")?;
            sink.set_property("force-aspect-ratio", false);
            sink.set_property("async", false);
            link_chain(&[&queue, &upload, &convert, &sink])?;
            sink
        }
        SinkKind::Software => {
            let convert = add(pipeline, "videoconvert", "preview_convert")?;
            let sink = add(pipeline, "gtksink", "video_sink")?;
            sink.set_property("force-aspect-ratio", false);
            sink.set_property("async", false);
            link_chain(&[&queue, &convert, &sink])?;
            sink
        }
    };
    let widget = sink
        .property::<glib::Object>("widget")
        .downcast::<gtk::Widget>()
        .map_err(|_| tr("The GStreamer sink did not provide a GTK widget"))?;
    let frames = attach_frame_counter(&queue);
    Ok((queue, widget, frames))
}

fn install_bus_handler(pipeline: &gst::Pipeline, session: u64, tx: Sender<AppEvent>) {
    let Some(bus) = pipeline.bus() else {
        return;
    };
    bus.set_sync_handler(move |_bus, msg| match msg.view() {
        gst::MessageView::Error(err) => {
            let _ = tx.send(AppEvent::PipelineError {
                session,
                message: format_bus_error(msg, &err),
            });
            // Keep it on the bus so a finalizer waiting for EOS can report it too.
            gst::BusSyncReply::Pass
        }
        gst::MessageView::Eos(_) => gst::BusSyncReply::Pass,
        _ => gst::BusSyncReply::Drop,
    });
}

fn format_bus_error(msg: &gst::Message, err: &gst::message::Error) -> String {
    let source = msg
        .src()
        .map(|s| s.path_string().to_string())
        .unwrap_or_else(|| "pipeline".to_string());
    match err.debug() {
        Some(debug) if !debug.is_empty() => format!("{}: {} [{debug}]", source, err.error()),
        _ => format!("{}: {}", source, err.error()),
    }
}

// ---------------------------------------------------------------------------
// Pipeline construction
// ---------------------------------------------------------------------------

/// Builds the always-on preview pipeline. The photo branch sits behind a
/// closed valve so it costs nothing until the shutter is pressed.
pub fn build_preview(
    camera: &MediaDevice,
    resolution: Option<Resolution>,
    video_format: Option<&str>,
    sink_kind: SinkKind,
    session: u64,
    tx: Sender<AppEvent>,
) -> Result<(PreviewPipeline, gtk::Widget), String> {
    let pipeline = gst::Pipeline::new();

    let tee = add(&pipeline, "tee", "t")?;
    add_video_source_to_tee(&pipeline, camera, resolution, video_format, &tee)?;

    let (preview_queue, widget, frames) = add_preview_branch(&pipeline, sink_kind)?;
    link(&tee, &preview_queue)?;

    let capture_queue = add_queue(&pipeline, "photo_queue", true, 4)?;
    let valve = add(&pipeline, "valve", "photo_valve")?;
    // Keep sticky events (caps, segment, stream-start) flowing even while the
    // valve drops buffers: the photo branch is then fully negotiated and the
    // first buffer after opening the valve is delivered immediately.
    valve.set_property_from_str("drop-mode", "forward-sticky-events");
    valve.set_property("drop", true);
    let convert = add(&pipeline, "videoconvert", "photo_convert")?;
    let caps_filter = add(&pipeline, "capsfilter", "photo_caps")?;
    // videoconvert performs the YUV -> RGB conversion with GStreamer's
    // optimised (SIMD/ORC) code path, so the Rust side only copies rows.
    caps_filter.set_property(
        "caps",
        gst::Caps::builder("video/x-raw")
            .field("format", "RGB")
            .build(),
    );
    let sink_el = gst::ElementFactory::make("appsink")
        .name("photo_sink")
        .property("emit-signals", false)
        // The photo branch sits behind a closed valve at startup: as a
        // non-async sink it must not block the pipeline preroll while it has
        // not received a frame yet.
        .property("async", false)
        .property("sync", false)
        .property("max-buffers", 1u32)
        .property("drop", true)
        .property("enable-last-sample", false)
        .build()
        .map_err(|e| {
            tr_args(
                "appsink not available: {err}",
                &[("{err}", e.to_string())],
            )
        })?;
    pipeline
        .add(&sink_el)
        .map_err(|e| {
            tr_args(
                "Could not add appsink: {err}",
                &[("{err}", e.to_string())],
            )
        })?;
    let appsink = sink_el
        .downcast::<gst_app::AppSink>()
        .map_err(|_| tr("Invalid appsink"))?;

    link(&tee, &capture_queue)?;
    link_chain(&[
        &capture_queue,
        &valve,
        &convert,
        &caps_filter,
        appsink.upcast_ref(),
    ])?;

    install_bus_handler(&pipeline, session, tx);

    Ok((
        PreviewPipeline {
            pipeline,
            photo: PhotoHandle { valve, appsink },
            frames,
        },
        widget,
    ))
}

fn video_quantizer(settings: &VideoSettings) -> u32 {
    match settings.mode {
        QualityMode::Lossless => 0,
        QualityMode::Lossy => u32::from(settings.level.clamp(1, 63)),
    }
}

fn configure_video_encoder(element: &gst::Element, settings: &VideoSettings) -> Result<(), String> {
    match settings.codec {
        VideoCodec::Av1 => configure_av1_encoder(element, settings),
        VideoCodec::Vp9 => configure_vpx_encoder(element, settings, true),
        VideoCodec::Vp8 => configure_vpx_encoder(element, settings, false),
    }
}

fn configure_av1_encoder(element: &gst::Element, settings: &VideoSettings) -> Result<(), String> {
    let quantizer = video_quantizer(settings);
    // Constant-quality mode with min == max quantizer is the portable way to
    // request mathematically lossless AV1 (quantizer 0) from GStreamer's aom
    // encoder: every block is coded with qindex 0 and no quantization loss.
    element.set_property_from_str("end-usage", "q");
    element.set_property("min-quantizer", quantizer);
    element.set_property("max-quantizer", quantizer);
    // target-bitrate is unused in constant-quality mode, but keep a sane value.
    element.set_property("target-bitrate", 1000u32);
    element.set_property("cpu-used", i32::from(settings.speed.min(5)));
    element.set_property("threads", 0u32);
    element.set_property("row-mt", true);
    Ok(())
}

fn configure_vpx_encoder(
    element: &gst::Element,
    settings: &VideoSettings,
    vp9: bool,
) -> Result<(), String> {
    let quantizer = video_quantizer(settings) as i32;
    // GstVPXEnc exposes only VBR, CBR and CQ. Constrained quality with the
    // quantizer fixed to min == max gives a constant-quality encode, and
    // quantizer 0 enables libvpx's lossless mode.
    element.set_property_from_str("end-usage", "cq");
    element.set_property("cq-level", quantizer);
    element.set_property("min-quantizer", quantizer);
    element.set_property("max-quantizer", quantizer);
    // 0 lets libvpx derive the bitrate from resolution and bits-per-pixel.
    element.set_property("target-bitrate", 0i32);
    element.set_property("cpu-used", i32::from(settings.speed.min(5)));
    // Realtime deadline; 0 = slower/better and 5 = faster still maps to cpu-used.
    element.set_property("deadline", 1i64);
    element.set_property("threads", 0i32);
    if vp9 {
        element.set_property("row-mt", true);
    }
    Ok(())
}

fn configure_audio_encoder(element: &gst::Element, settings: &AudioSettings) -> Result<(), String> {
    match settings.codec {
        AudioCodec::Opus => configure_opus_encoder(element, settings),
        AudioCodec::Vorbis => configure_vorbis_encoder(element, settings),
    }
}

fn configure_opus_encoder(element: &gst::Element, settings: &AudioSettings) -> Result<(), String> {
    let bitrate_bps = settings.bitrate_kbps.clamp(32, 510) * 1000;
    let complexity = u32::from(settings.level.min(10));
    element.set_property_from_str("bitrate-type", "vbr");
    element.set_property("bitrate", bitrate_bps.clamp(4000, 650_000) as i32);
    element.set_property("complexity", complexity as i32);
    Ok(())
}

fn configure_vorbis_encoder(element: &gst::Element, settings: &AudioSettings) -> Result<(), String> {
    let bitrate_bps = (settings.bitrate_kbps.clamp(32, 250) * 1000).min(250_000) as i32;
    let quality = (settings.level.min(10) as f32 / 10.0).clamp(0.0, 1.0);
    element.set_property("managed", true);
    element.set_property("bitrate", bitrate_bps);
    element.set_property("quality", quality);
    Ok(())
}

/// Builds a fresh pipeline for video (or video + audio) recording. The
/// recording pipeline also renders the preview, so the camera is only opened
/// once and frames fan out through a tee.
pub fn build_recording(
    camera: &MediaDevice,
    resolution: Option<Resolution>,
    video_format: Option<&str>,
    microphone: Option<&MediaDevice>,
    output_path: &Path,
    video_settings: &VideoSettings,
    audio_settings: &AudioSettings,
    sink_kind: SinkKind,
    session: u64,
    tx: Sender<AppEvent>,
) -> Result<(RecordingPipeline, gtk::Widget), String> {
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| {
            tr_args(
                "Could not create {path}: {err}",
                &[("{path}", parent.display().to_string()), ("{err}", e.to_string())],
            )
        })?;
    }

    let pipeline = gst::Pipeline::new();

    let tee = add(&pipeline, "tee", "t")?;
    add_video_source_to_tee(&pipeline, camera, resolution, video_format, &tee)?;

    let (preview_queue, widget, frames) = add_preview_branch(&pipeline, sink_kind)?;
    link(&tee, &preview_queue)?;

    // --- Video encoding branch: I420 -> selected codec (AV1/VP9/VP8) -> WebM ---
    let record_queue = add_queue(&pipeline, "record_queue", false, 12)?;
    let vconvert = add(&pipeline, "videoconvert", "record_convert")?;
    let vscale = add(&pipeline, "videoscale", "record_scale")?;
    // v4l2 MJPEG cameras can produce irregular timestamps (lost frames are
    // reported by v4l2src); normalising them prevents occasional AOM encoder
    // failures ("Failed to encode frame") with constant-quality AV1.
    let vrate = add(&pipeline, "videorate", "record_rate")?;
    vrate.set_property("skip-to-first", true);
    let vcaps = add(&pipeline, "capsfilter", "record_caps")?;
    vcaps.set_property(
        "caps",
        gst::Caps::builder("video/x-raw")
            .field("format", "I420")
            .field("framerate", gst::Fraction::new(30, 1))
            .build(),
    );
    let encoder_factory = match video_settings.codec {
        VideoCodec::Av1 => "av1enc",
        VideoCodec::Vp9 => "vp9enc",
        VideoCodec::Vp8 => "vp8enc",
    };
    let encoder = add(&pipeline, encoder_factory, "video_encoder")?;
    configure_video_encoder(&encoder, video_settings)?;
    let encoded_queue = add_queue(&pipeline, "encoded_queue", false, 120)?;

    link(&tee, &record_queue)?;
    link_chain(&[
        &record_queue,
        &vconvert,
        &vscale,
        &vrate,
        &vcaps,
        &encoder,
        &encoded_queue,
    ])?;

    let mux = add(&pipeline, "webmmux", "mux")?;
    mux.set_property("streamable", false);
    let video_pad = mux
        .request_pad_simple("video_0")
        .ok_or_else(|| tr("webmmux did not provide the video pad"))?;
    let encoded_src = encoded_queue
        .static_pad("src")
        .ok_or_else(|| tr("Video queue has no src pad"))?;
    encoded_src
        .link(&video_pad)
        .map_err(|e| {
            tr_args(
                "Could not link video to webmmux: {err}",
                &[("{err}", e.to_string())],
            )
        })?;

    // --- Optional audio encoding branch: 48 kHz stereo -> Opus or Vorbis ---
    let mut had_audio = false;
    if let Some(mic) = microphone {
        let asrc = mic.create_source()?;
        asrc.set_property("name", "audio_source");
        pipeline
            .add(&asrc)
            .map_err(|e| {
            tr_args(
                "Could not add the audio source: {err}",
                &[("{err}", e.to_string())],
            )
        })?;
        let (audio_format, audio_factory) = match audio_settings.codec {
            AudioCodec::Opus => ("S16LE", "opusenc"),
            AudioCodec::Vorbis => ("F32LE", "vorbisenc"),
        };
        let aconv = add(&pipeline, "audioconvert", "audio_convert")?;
        let ares = add(&pipeline, "audioresample", "audio_resample")?;
        let acaps = add(&pipeline, "capsfilter", "audio_caps")?;
        acaps.set_property(
            "caps",
            gst::Caps::builder("audio/x-raw")
                .field("format", audio_format)
                .field("rate", 48_000i32)
                .field("channels", 2i32)
                .build(),
        );
        let audio_encoder = add(&pipeline, audio_factory, "audio_encoder")?;
        configure_audio_encoder(&audio_encoder, audio_settings)?;
        let aqueue = add_queue(&pipeline, "audio_queue", false, 120)?;
        link_chain(&[&asrc, &aconv, &ares, &acaps, &audio_encoder, &aqueue])?;

        let audio_pad = mux
            .request_pad_simple("audio_0")
            .ok_or_else(|| tr("webmmux did not provide the audio pad"))?;
        let audio_src = aqueue.static_pad("src").ok_or_else(|| tr("Audio queue has no src pad"))?;
        audio_src
            .link(&audio_pad)
            .map_err(|e| {
            tr_args(
                "Could not link audio to webmmux: {err}",
                &[("{err}", e.to_string())],
            )
        })?;
        had_audio = true;
    }

    let filesink = add(&pipeline, "filesink", "file_sink")?;
    filesink.set_property("location", output_path.to_string_lossy().as_ref());
    filesink.set_property("sync", false);
    link(&mux, &filesink)?;

    install_bus_handler(&pipeline, session, tx);

    Ok((
        RecordingPipeline {
            pipeline,
            output_path: output_path.to_path_buf(),
            had_audio,
            frames,
        },
        widget,
    ))
}
