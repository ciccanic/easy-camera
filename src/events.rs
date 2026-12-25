use std::path::PathBuf;

use crate::devices::DeviceCatalog;

/// Messages sent from worker threads and GStreamer streaming threads back to
/// the GTK main loop. Polled by a lightweight timer in `app.rs`.
#[derive(Debug)]
pub enum AppEvent {
    DevicesProbed { catalog: DeviceCatalog },
    PipelineError {
        session: u64,
        message: String,
    },
    UpdateAvailable {
        version: String,
    },
    PhotoDone {
        session: u64,
        result: Result<PhotoResult, String>,
    },
    RecordingFinished {
        session: u64,
        result: Result<VideoResult, String>,
    },
}

#[derive(Debug)]
pub struct PhotoResult {
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Debug)]
pub struct VideoResult {
    pub path: PathBuf,
    pub bytes: u64,
    pub had_audio: bool,
    pub thumbnail: Option<PathBuf>,
}
