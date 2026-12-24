# easyCamera

A Rust + GTK3 desktop application for Linux that takes photos and records
video (with or without audio) from a webcam. On launch it auto-detects the
camera and shows it in the main window with three overlay buttons at the
bottom, rendered entirely on the GPU through OpenGL:

- **Photo** (camera icon): saves a WebP image with a configurable countdown.
- **Video** (record icon): records a WebM video (AV1, VP9 or VP8; default VP9) without audio.
- **Video + audio** (record + microphone icon): records a WebM video (AV1, VP9 or
  VP8; default VP9) with an Opus (default) or Vorbis audio track.

The application window has a menu bar with **File**, **Edit** (settings) and
**View** (gallery and fullscreen). The preview keeps the video
aspect ratio when the window is resized, with a black background in the
uncovered area.

## Requirements

### Build tools

- A recent Rust toolchain (`cargo`, `rustc`)
- `pkg-config`
- GNU gettext (`msgfmt`) — used at build time to compile the translations
- GTK3 and GStreamer development headers:
  - `libgtk-3-dev`
  - `libgstreamer1.0-dev`
  - `libgstreamer-plugins-base1.0-dev`

### Runtime dependencies (GStreamer)

- `gstreamer1.0-plugins-base` (`videoconvert`, `videoscale`, `audioconvert`,
  `audioresample`, `opusenc`, `playback`)
- `gstreamer1.0-plugins-good` (`v4l2`, `jpeg`, `webmmux`, `pulseaudio`, `vpx`)
- `gstreamer1.0-gtk3` (`gtkglsink`, `gtksink`)
- `gstreamer1.0-gl` (`glupload`, `glcolorconvert`)
- `gstreamer1.0-plugins-bad` (`av1enc` / AOM plugin)
- `gstreamer1.0-alsa`, `gstreamer1.0-pulseaudio` or `gstreamer1.0-pipewire`
  for audio capture
- System OpenGL/EGL libraries (Mesa or a proprietary driver)

Package names refer to Ubuntu/Debian; they may differ on other distributions.

## Build and run

```bash
cargo build --release
cargo run --release
```

The release binary is `target/release/easy-camera`.

Run the unit tests with:

```bash
cargo test
```

## Usage

1. On launch the app detects cameras and microphones and opens the webcam
   preview. On the very first run (when `settings.json` does not exist yet),
   the main window first shows an initial setup page to choose the default
   camera, resolution, microphone and photo/video folders; after confirming
   the settings are saved and the webcam preview starts.
2. The three buttons at the bottom start a photo, a video recording, or a
   video + audio recording. While recording, the corresponding button becomes
   a stop button and a HUD shows the elapsed time.
3. **Edit > Settings…** (or the `S`/`F2` key) opens the settings window.
   **Edit > Show framerate** (or `F12`) toggles a live capture framerate
   indicator (`NN FPS`) drawn in the top-left corner of the video overlay.
   This debugging option is runtime-only and is not stored in `settings.json`.
4. **View > Gallery** (or the `G`/`F9` key) toggles the collapsible gallery panel on
   the right. The gallery list is persisted in
   `$XDG_CONFIG_HOME/easyCamera/gallery.json` (`~/.config/easyCamera/gallery.json`
   by default): captured photos and videos are appended to it, files deleted
   from the gallery are removed from it, and entries whose files no longer
   exist are pruned when the gallery is refreshed (so files deleted outside the
   application are not shown). Double-clicking an entry opens it with the
   system `xdg-open` command; right-clicking it opens a context menu with
   **Open**, **Save As…** (copies the file to a chosen location) and **Delete**
   (removes the file after confirmation). When a recording is saved, its first
   frame is extracted as a small WebP thumbnail in the XDG cache directory
   (`$XDG_CACHE_HOME/easyCamera/thumbnails/`), referenced by `gallery.json` and
   shown in the gallery with an overlaid play button to distinguish videos from
   photos.
5. Files are saved in the configured folders with unique names:
   - Photos: `photo_YYYYMMDD_HHMMSS.webp`
   - Videos: `video_YYYYMMDD_HHMMSS.webm`

   By default photos go to `$XDG_PICTURES_DIR/easyCamera/` (the XDG user
   pictures directory, when configured and existing) or, as a fallback, to
   `$XDG_CONFIG_HOME/easyCamera/Pictures/`; videos go to
   `$XDG_VIDEOS_DIR/easyCamera/` (when configured and existing) or, as a
   fallback, to `$XDG_CONFIG_HOME/easyCamera/Recordings/`. When
   `XDG_CONFIG_HOME` is unset, `~/.config` is used. Both folders can be changed
   in the first-run setup and later in the settings.

### Keyboard shortcuts

| Key | Action |
| --- | --- |
| `Space`, `Enter`, `Keypad Enter` | Take a photo |
| `R` | Start/stop video recording |
| `A` or `M` | Start/stop video + audio recording |
| `G`, `F9` | Show/hide the gallery |
| `S` or `F2` | Open settings |
| `F11` | Toggle fullscreen |
| `F12` | Show/hide the capture framerate overlay |
| `Esc` | Leave fullscreen |
| `Ctrl+Q` | Quit the application |

### Settings

Settings are persisted in `~/.config/easyCamera/settings.json` (following the
XDG config directory). The preferences dialog is organized in three tabs:

- **General**: photo countdown (0–30 seconds, numeric input, default 3), photos folder and
  videos folder.
- **Sources**: split into **Video** (device, resolution and pixel format) and
  **Audio** (device) subsections, with auto-detection. The available
  resolutions are those exposed by the V4L2 device; for PipeWire/V4L2 cameras
  without an enumeration, a common set of resolutions is used. The **Format**
  option defaults to **Automatic**, which selects the first V4L2 format
  supported at the current resolution; otherwise it lists the formats available
  for that resolution (e.g. MJPG, YUYV). Changing resolution resets the format
  to Automatic. Audio monitor sources are filtered out.
- **Codec**:
  - **WebP photos**: lossy compression (VP8, quality 1–100, default 95) or
    lossless compression (VP8L, bit-exact RGB).
  - **Video (WebM)**: selectable codec **AV1**, **VP9** (default) or **VP8**,
    lossy compression (quantizer 0–63, default 32; lower values mean higher
    quality) or lossless compression (quantizer 0), and encoding speed 0–5
    (default 5, the fastest). AV1 uses `av1enc` with AOM constant-quality mode,
    automatic threading and `row-mt`; VP9/VP8 use `vp9enc`/`vp8enc` with
    constrained-quality mode, a fixed quantizer, realtime deadline, automatic
    threading and (VP9) `row-mt`.
  - **Audio (WebM)**: selectable codec **Opus** (default) or **Vorbis**. Opus
    uses VBR with bitrate 32–510 kbit/s (default 128) and complexity 0–10
    (default 10). Vorbis uses managed bitrate 32–250 kbit/s (default 128) and
    quality 0–10 (default 10, mapped to libvorbis quality 0.0–1.0). Losless
    settings are not exposed for audio codecs.

Every numeric range (quality, quantizer, speed, bitrate, complexity) uses a
`GtkScale` slider; the photo countdown uses a numeric spin input (0–30 s).

### Localization

Messages are localized with the standard GNU gettext library through the
`gettext-rs` crate. The active language always follows the system locale
(`LC_ALL`, `LC_MESSAGES`, `LANG`); there is no language selector in the
application.

Source strings are in English. Translation catalogues are standard `.po`
files under `po/`, compiled to `.mo` files at build time by `build.rs` (and
installed under `/usr/share/locale/<lang>/LC_MESSAGES/easy-camera.mo` by the
packages). Available languages:

Arabic, Bulgarian, Catalan, Chinese (Simplified and Traditional), Croatian,
Czech, Danish, Dutch, English, Finnish, French, German, Greek, Hebrew, Hindi,
Hungarian, Indonesian, Italian, Japanese, Korean, Lithuanian, Norwegian
Bokmål, Persian, Polish, Portuguese (Portugal and Brazil), Romanian, Russian,
Serbian, Slovak, Slovenian, Spanish, Swedish, Thai, Turkish, Ukrainian,
Vietnamese.

To update the translation template after changing source strings, run
`xgettext`/manually update `po/easy-camera.pot` and the `po/*.po` files, then
validate with `msgfmt --check` (or simply `make test` / `make locale`).

### "Lossless" semantics

- **WebP lossless**: uses VP8L and produces an RGB image identical to the
  captured pixels.
- **AV1 lossless**: sets the AOM encoder minimum and maximum quantizers to 0
  (`end-usage=q`), producing a mathematically lossless encode.
- **VP9/VP8 lossless**: sets `min-quantizer` and `max-quantizer` (and `cq-level`)
  to 0, enabling libvpx lossless mode.
- **Opus/Vorbis**: both are lossy codecs by design; audio quality is controlled
  by the bitrate and complexity/quality sliders (no lossless mode).

## Architecture and performance

- **Capture and preview**: GStreamer opens the source once and fans frames out
  through a `tee`. The preview branch uses
  `glupload ! glcolorconvert ! gtkglsink`, keeping buffers on the GPU
  (DMA-BUF/GLMemory) where supported. If `gtkglsink` cannot initialize, the app
  automatically falls back to the software `gtksink` sink. The sink widget is
  placed in a `GtkAspectFrame` so the preview stays letterboxed with a black
  background when the window is resized.
- **MJPEG sources**: for USB webcams that expose their higher resolutions only
  as Motion JPEG, the source is followed by `decodebin`, which transparently
  handles raw and JPEG streams.
- **GPU overlay**: the overlay UI is a transparent `GtkGLArea` layered above
  the video. Buttons, icons, the countdown ring and digits, the recording HUD,
  flash, spinner and confirmation badge are drawn by a single OpenGL fragment
  shader using SDF shapes (via the `glow` crate); no Cairo, GTK widgets or
  software compositing are used for the overlay.
- **Photo branch**: a `valve` with `drop-mode=forward-sticky-events` stays
  closed until a photo is taken; the `appsink` is configured with `async=false`
  so it does not block preroll. When the button is pressed the valve opens just
  long enough to pull one frame; YUV→RGB conversion is performed by
  `videoconvert` (SIMD/ORC path) and the Rust side only copies RGB rows. WebP
  encoding runs on a worker thread through the pure-Rust `image-webp` crate.
- **Recording branch**: during recording the preview keeps running in the same
  pipeline; video is converted to I420 and encoded with the selected encoder
  (`av1enc`, `vp9enc` or `vp8enc`), optional
  audio is converted to S16LE 48 kHz stereo and encoded with `opusenc`, and
  both are muxed into WebM with `webmmux`. Finalization (EOS and WebM index
  writing) runs on a worker thread so the UI stays responsive.
- **Threading**: device detection, photo capture and video finalization run
  outside the GTK thread; events return to the UI through an `mpsc` channel and
  a `glib` timer.

## Test mode

A physical webcam is not required. Setting the `EASYCAM_TEST_MODE=1`
environment variable creates synthetic sources:

```bash
EASYCAM_TEST_MODE=1 cargo run --release
```

In this mode a `videotestsrc` (ball pattern) is used as the camera and an
`audiotestsrc` (440 Hz sine) as the microphone.

## Packaging

The repository ships recipes for Debian, RPM, Snap and AppImage packages,
driven by the `Makefile`:

```bash
make deb       # build/easy-camera_<version>_<arch>.deb
make rpm       # build/rpm/RPMS/<arch>/easy-camera-<version>-1.<dist>.rpm
make snap      # easy-camera_<version>_<arch>.snap
make appimage  # build/easy-camera-<version>-<arch>.AppImage
```

- **deb** requires `dpkg-deb`, `msgfmt` and `cargo`; the control metadata is generated by
  the Makefile and lists the GTK3/GStreamer runtime dependencies.
- **rpm** requires `rpmbuild` and `msgfmt`; `packaging/rpm/easy-camera.spec` packages the
  release binary and desktop assets prepared by the Makefile.
- **snap** requires `snapcraft`; `snap/snapcraft.yaml` builds the binary from
  source and declares the camera, audio, OpenGL and desktop interfaces.
- **AppImage** requires `appimagetool` (or `APPIMAGETOOL=/path/to/appimagetool`);
  `packaging/appimage/build.sh` assembles the `AppDir` and runs the tool. The
  resulting AppImage uses the system GTK3/GStreamer runtime libraries.

The assets installed by every package are:

- `data/easy-camera.desktop`
- `data/icons/easy-camera.svg`

## Project layout

- `src/main.rs`: entry point and module declarations.
- `src/app.rs`: main window, menu bar, preview/recording lifecycle, events,
  keyboard shortcuts, gallery toggling.
- `src/pipeline.rs`: GStreamer preview and recording pipelines, video/Opus encoder
  configuration, photo capture.
- `src/overlay.rs`: OpenGL overlay and pointer input handling.
- `src/gallery.rs`: collapsible gallery panel and `gallery.json` index management.
- `src/devices.rs`: GStreamer device detection, synthetic sources, V4L2
  resolutions.
- `src/media.rs`: RGB frame extraction and WebP encoding/saving.
- `src/settings.rs`: settings schema, JSON load/save, unique file name
  generation.
- `src/settings_dialog.rs`: settings window and error dialogs.
- `src/setup.rs`: first-run setup page shown in the main window.
- `src/events.rs`: messages between worker/GStreamer threads and the UI.
- `src/i18n.rs`: gettext initialization and translation helpers.
- `build.rs`: compiles `po/*.po` to `.mo` files during the build.
- `po/`: translation template (`easy-camera.pot`) and catalogues for all
  supported languages.
- `data/`: desktop entry and application icon.
- `packaging/`: Debian/RPM/AppImage packaging helpers.
- `snap/`: Snapcraft manifest and desktop/icon assets.
- `Makefile`: build, install and packaging targets.
