use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::gio::prelude::*;
use gtk::prelude::*;

use crate::devices::{auto_resolution, DeviceCatalog, MediaDevice};
use crate::i18n::tr;
use crate::settings::{
    AudioCodec, AudioSettings, QualityMode, Resolution, Settings, VideoCodec, VideoSettings,
    WebpSettings, MAX_COUNTDOWN,
};

pub(crate) const CAM_AUTO: &str = "__auto__";
pub(crate) const MIC_AUTO: &str = "__auto__";
pub(crate) const RES_AUTO: &str = "__auto__";
pub(crate) const FORMAT_AUTO: &str = "__auto__";

fn section_header(text: &str) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(text)));
    label.set_xalign(0.0);
    label.set_margin_top(6);
    label
}

fn hint_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_line_wrap(true);
    label.set_max_width_chars(64);
    label.set_opacity(0.72);
    label
}

pub(crate) fn form_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_valign(gtk::Align::Center);
    label
}

pub(crate) fn combo() -> gtk::ComboBoxText {
    let c = gtk::ComboBoxText::new();
    c.set_hexpand(true);
    c
}

fn mode_combo() -> gtk::ComboBoxText {
    let c = combo();
    c.append(Some("lossless"), &tr("Lossless"));
    c.append(Some("lossy"), &tr("Lossy"));
    c
}

fn spin(min: f64, max: f64, step: f64, value: u32) -> gtk::SpinButton {
    let s = gtk::SpinButton::with_range(min, max, step);
    s.set_digits(0);
    s.set_numeric(true);
    s.set_value(value as f64);
    s.set_width_chars(6);
    s
}

fn scale(min: f64, max: f64, step: f64, value: f64) -> gtk::Scale {
    let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
    s.set_digits(0);
    s.set_draw_value(true);
    s.set_value_pos(gtk::PositionType::Right);
    s.set_value(value);
    s.set_hexpand(true);
    s
}

fn scale_int(s: &gtk::Scale) -> i32 {
    s.value().round() as i32
}

fn tab_page() -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    page.set_margin_top(16);
    page.set_margin_bottom(16);
    page.set_margin_start(18);
    page.set_margin_end(18);
    page
}

fn resolution_id(r: Resolution) -> String {
    format!("{}x{}", r.width, r.height)
}

pub(crate) fn parse_resolution(id: &str) -> Option<Resolution> {
    if id == RES_AUTO {
        return None;
    }
    let (w, h) = id.split_once('x')?;
    Some(Resolution::new(w.parse().ok()?, h.parse().ok()?))
}

pub(crate) fn device_label(device: &MediaDevice) -> String {
    let details = device.details();
    if details.is_empty() || details == device.name {
        device.name.clone()
    } else {
        format!("{} — {}", device.name, details)
    }
}

fn existing_ancestor(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    while !existing.exists() {
        if !existing.pop() {
            break;
        }
    }
    if existing.as_os_str().is_empty() {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home);
        }
    }
    existing
}

fn display_path(path: &Path) -> String {
    let home = glib::home_dir();
    if let Ok(relative) = path.strip_prefix(&home) {
        if relative.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", relative.display());
    }
    path.display().to_string()
}

#[derive(Clone)]
pub(crate) struct FolderChooser {
    widget: gtk::Box,
    button: gtk::FileChooserButton,
    changed: Rc<Cell<bool>>,
}

impl FolderChooser {
    pub fn widget(&self) -> &gtk::Box {
        &self.widget
    }

    pub fn file(&self) -> Option<gtk::gio::File> {
        self.button.file()
    }

    pub fn changed(&self) -> bool {
        self.changed.get()
    }
}

pub(crate) fn folder_chooser(current: &Path) -> FolderChooser {
    let chooser = gtk::FileChooserButton::new(
        &tr("Choose folder…"),
        gtk::FileChooserAction::SelectFolder,
    );
    chooser.set_hexpand(true);
    chooser.set_current_folder(&existing_ancestor(current));

    let path_label = gtk::Label::new(Some(&display_path(current)));
    path_label.set_xalign(0.0);
    path_label.set_hexpand(true);
    path_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    path_label.set_max_width_chars(52);
    path_label.set_margin_start(4);
    path_label.set_opacity(0.68);
    path_label.set_tooltip_text(Some(&current.to_string_lossy()));

    let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
    widget.set_hexpand(true);
    widget.pack_start(&chooser, false, false, 0);
    widget.pack_start(&path_label, false, false, 0);

    let changed = Rc::new(Cell::new(false));
    {
        let changed = changed.clone();
        let path_label = path_label.clone();
        chooser.connect_file_set(move |chooser| {
            changed.set(true);
            if let Some(path) = chooser.file().and_then(|file| file.path()) {
                path_label.set_text(&display_path(&path));
                path_label.set_tooltip_text(Some(&path.to_string_lossy()));
            }
        });
    }
    FolderChooser {
        widget,
        button: chooser,
        changed,
    }
}

pub(crate) fn populate_resolutions(
    combo: &gtk::ComboBoxText,
    catalog: &DeviceCatalog,
    camera_id: Option<&str>,
    keep: Option<Resolution>,
) {
    combo.remove_all();
    combo.append(Some(RES_AUTO), &tr("Automatic (recommended)"));
    let Some(camera) = catalog.camera_for(camera_id) else {
        combo.set_active_id(Some(RES_AUTO));
        return;
    };
    let resolutions = camera.resolutions();
    for res in &resolutions {
        combo.append(Some(&resolution_id(*res)), &res.label());
    }
    if let Some(keep) = keep {
        if resolutions.contains(&keep) {
            combo.set_active_id(Some(&resolution_id(keep)));
            return;
        }
    }
    combo.set_active_id(Some(RES_AUTO));
}

pub(crate) fn populate_formats(
    combo: &gtk::ComboBoxText,
    catalog: &DeviceCatalog,
    camera_id: Option<&str>,
    resolution: Option<Resolution>,
    keep: Option<&str>,
) {
    combo.remove_all();
    combo.append(Some(FORMAT_AUTO), &tr("Automatic"));
    let Some(camera) = catalog.camera_for(camera_id) else {
        combo.set_active_id(Some(FORMAT_AUTO));
        return;
    };
    let effective = resolution.or_else(|| auto_resolution(camera));
    let formats = camera.formats_for_resolution(effective);
    for format in &formats {
        combo.append(Some(&format.fourcc), &format.label());
    }
    if let Some(keep) = keep {
        if let Some(format) = formats
            .iter()
            .find(|format| format.fourcc.eq_ignore_ascii_case(keep))
        {
            combo.set_active_id(Some(&format.fourcc));
            return;
        }
    }
    combo.set_active_id(Some(FORMAT_AUTO));
}

pub(crate) fn attach_row(grid: &gtk::Grid, row: i32, label: &str, widget: &impl IsA<gtk::Widget>) {
    let label = form_label(label);
    grid.attach(&label, 0, row, 1, 1);
    grid.attach(widget, 1, row, 1, 1);
}

/// Opens the modal settings dialog. `on_save` is called with the edited
/// settings only when the user confirms; the dialog closes itself.
pub fn show_settings_dialog<F, C>(
    parent: &gtk::Window,
    catalog: &DeviceCatalog,
    current: &Settings,
    on_save: F,
    on_close: C,
) where
    F: Fn(Settings) + 'static,
    C: Fn() + 'static,
{
    let dialog = gtk::Dialog::new();
    dialog.set_title(&tr("Preferences — easyCamera"));
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.set_default_size(720, 680);
    dialog.add_button(&tr("Cancel"), gtk::ResponseType::Cancel);
    dialog.add_button(&tr("Save"), gtk::ResponseType::Ok);
    dialog.set_default_response(gtk::ResponseType::Ok);

    let content = dialog.content_area();
    content.set_spacing(10);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);

    let notebook = gtk::Notebook::new();
    notebook.set_tab_pos(gtk::PositionType::Top);
    content.add(&notebook);

    // ---- General tab --------------------------------------------------------
    let general_page = tab_page();
    let general_grid = gtk::Grid::new();
    general_grid.set_row_spacing(12);
    general_grid.set_column_spacing(16);
    general_grid.set_hexpand(true);
    general_page.pack_start(&general_grid, false, false, 0);

    let countdown_spin = spin(
        0.0,
        MAX_COUNTDOWN as f64,
        1.0,
        current.photo_countdown.min(MAX_COUNTDOWN),
    );
    let countdown_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    countdown_box.pack_start(&countdown_spin, false, false, 0);
    countdown_box.pack_start(
        &form_label(&tr("seconds (0 = no countdown)")),
        false,
        false,
        0,
    );
    attach_row(&general_grid, 0, &tr("Photo countdown"), &countdown_box);

    let photo_chooser = folder_chooser(&current.photo_dir);
    attach_row(&general_grid, 1, &tr("Photos folder"), photo_chooser.widget());

    let video_chooser = folder_chooser(&current.video_dir);
    attach_row(&general_grid, 2, &tr("Videos folder"), video_chooser.widget());

    let open_gallery_check = gtk::CheckButton::with_label(&tr("Open gallery after saving"));
    open_gallery_check.set_active(current.open_gallery_on_save);
    general_grid.attach(&open_gallery_check, 0, 3, 2, 1);

    let check_updates_check =
        gtk::CheckButton::with_label(&tr("Check for new versions at startup"));
    check_updates_check.set_active(current.check_updates_on_startup);
    general_grid.attach(&check_updates_check, 0, 4, 2, 1);

    notebook.append_page(
        &general_page,
        Some(&gtk::Label::new(Some(&tr("General")))),
    );

    // ---- Sources tab --------------------------------------------------------
    let sources_page = tab_page();

    sources_page.pack_start(&section_header(&tr("Video")), false, false, 0);
    let source_video_grid = gtk::Grid::new();
    source_video_grid.set_row_spacing(12);
    source_video_grid.set_column_spacing(16);
    source_video_grid.set_hexpand(true);
    sources_page.pack_start(&source_video_grid, false, false, 0);

    let camera_combo = combo();
    camera_combo.append(Some(CAM_AUTO), &tr("Automatic detection"));
    for cam in &catalog.cameras {
        camera_combo.append(Some(&cam.id), &device_label(cam));
    }
    let selected_cam = current.camera_id.as_deref().unwrap_or(CAM_AUTO);
    if !camera_combo.set_active_id(Some(selected_cam)) {
        camera_combo.set_active_id(Some(CAM_AUTO));
    }
    attach_row(&source_video_grid, 0, &tr("Device"), &camera_combo);

    let resolution_combo = combo();
    let initial_cam_id = camera_combo.active_id();
    populate_resolutions(
        &resolution_combo,
        catalog,
        initial_cam_id.as_deref(),
        current.resolution,
    );
    attach_row(&source_video_grid, 1, &tr("Resolution"), &resolution_combo);

    let format_combo = combo();
    let initial_resolution = resolution_combo
        .active_id()
        .and_then(|id| parse_resolution(&id));
    populate_formats(
        &format_combo,
        catalog,
        camera_combo.active_id().as_deref(),
        initial_resolution,
        current.video_format.as_deref(),
    );
    attach_row(&source_video_grid, 2, &tr("Format"), &format_combo);

    {
        let resolution_combo = resolution_combo.clone();
        let format_combo = format_combo.clone();
        let catalog_clone = catalog.clone();
        camera_combo.connect_changed(move |combo| {
            let id = combo.active_id();
            let keep = parse_resolution(
                &resolution_combo.active_id().unwrap_or_default(),
            );
            populate_resolutions(&resolution_combo, &catalog_clone, id.as_deref(), keep);
            let resolution = resolution_combo
                .active_id()
                .and_then(|id| parse_resolution(&id));
            populate_formats(
                &format_combo,
                &catalog_clone,
                id.as_deref(),
                resolution,
                None,
            );
        });
    }
    {
        let camera_combo_for_formats = camera_combo.clone();
        let format_combo = format_combo.clone();
        let catalog_clone = catalog.clone();
        resolution_combo.connect_changed(move |combo| {
            let resolution = combo.active_id().and_then(|id| parse_resolution(&id));
            let camera_id = camera_combo_for_formats.active_id();
            // Changing resolution always resets the format to automatic.
            populate_formats(
                &format_combo,
                &catalog_clone,
                camera_id.as_deref(),
                resolution,
                None,
            );
        });
    }

    sources_page.pack_start(&section_header(&tr("Audio")), false, false, 0);
    let source_audio_grid = gtk::Grid::new();
    source_audio_grid.set_row_spacing(12);
    source_audio_grid.set_column_spacing(16);
    source_audio_grid.set_hexpand(true);
    sources_page.pack_start(&source_audio_grid, false, false, 0);

    let mic_combo = combo();
    mic_combo.append(Some(MIC_AUTO), &tr("Automatic detection"));
    for mic in &catalog.microphones {
        mic_combo.append(Some(&mic.id), &device_label(mic));
    }
    let selected_mic = current.microphone_id.as_deref().unwrap_or(MIC_AUTO);
    if !mic_combo.set_active_id(Some(selected_mic)) {
        mic_combo.set_active_id(Some(MIC_AUTO));
    }
    attach_row(&source_audio_grid, 0, &tr("Device"), &mic_combo);

    notebook.append_page(
        &sources_page,
        Some(&gtk::Label::new(Some(&tr("Sources")))),
    );

    // ---- Codec tab ----------------------------------------------------------
    let codec_page = tab_page();

    // WebP photo
    codec_page.pack_start(&section_header(&tr("WebP photos")), false, false, 0);
    let photo_grid = gtk::Grid::new();
    photo_grid.set_row_spacing(10);
    photo_grid.set_column_spacing(16);
    photo_grid.set_hexpand(true);
    codec_page.pack_start(&photo_grid, false, false, 0);

    let webp_mode = mode_combo();
    if current.webp.mode.is_lossless() {
        webp_mode.set_active_id(Some("lossless"));
    } else {
        webp_mode.set_active_id(Some("lossy"));
    }
    attach_row(&photo_grid, 0, &tr("Compression"), &webp_mode);

    let webp_quality = scale(
        1.0,
        100.0,
        1.0,
        current.webp.quality.clamp(1, 100) as f64,
    );
    attach_row(&photo_grid, 1, &tr("Quality (1–100)"), &webp_quality);

    {
        let quality = webp_quality.clone();
        webp_mode.connect_changed(move |combo| {
            let lossless = combo.active_id().as_deref() == Some("lossless");
            quality.set_sensitive(!lossless);
        });
        let lossless = current.webp.mode.is_lossless();
        webp_quality.set_sensitive(!lossless);
    }
    let webp_hint = hint_label(&tr("Lossless uses WebP VP8L (bit-exact RGB). Lossy uses VP8 with the selected quality."));
    photo_grid.attach(&webp_hint, 0, 2, 2, 1);

    // Video (WebM): AV1, VP9 or VP8
    codec_page.pack_start(&section_header(&tr("Video (WebM)")), false, false, 0);
    let video_grid = gtk::Grid::new();
    video_grid.set_row_spacing(10);
    video_grid.set_column_spacing(16);
    video_grid.set_hexpand(true);
    codec_page.pack_start(&video_grid, false, false, 0);

    let video_codec = combo();
    video_codec.append(Some("av1"), "AV1");
    video_codec.append(Some("vp9"), "VP9");
    video_codec.append(Some("vp8"), "VP8");
    let codec_id = match current.video.codec {
        VideoCodec::Av1 => "av1",
        VideoCodec::Vp9 => "vp9",
        VideoCodec::Vp8 => "vp8",
    };
    video_codec.set_active_id(Some(codec_id));
    attach_row(&video_grid, 0, &tr("Codec"), &video_codec);

    let video_mode = mode_combo();
    if current.video.mode.is_lossless() {
        video_mode.set_active_id(Some("lossless"));
    } else {
        video_mode.set_active_id(Some("lossy"));
    }
    attach_row(&video_grid, 1, &tr("Compression"), &video_mode);

    let initial_level = if current.video.mode.is_lossless() {
        0
    } else {
        current.video.level.clamp(1, 63)
    };
    let video_level = scale(0.0, 63.0, 1.0, initial_level as f64);
    attach_row(&video_grid, 2, &tr("Level (quantizer 0–63)"), &video_level);

    let video_speed = scale(0.0, 5.0, 1.0, current.video.speed.min(5) as f64);
    video_speed.set_tooltip_text(Some(&tr("0 = slower and better, 5 = faster")));
    attach_row(&video_grid, 3, &tr("Encoding speed (0–5)"), &video_speed);

    {
        let level = video_level.clone();
        video_mode.connect_changed(move |combo| {
            let lossless = combo.active_id().as_deref() == Some("lossless");
            if lossless {
                level.set_value(0.0);
                level.set_sensitive(false);
            } else {
                let v = scale_int(&level);
                if v == 0 {
                    level.set_value(32.0);
                }
                level.set_sensitive(true);
            }
        });
        let lossless = current.video.mode.is_lossless();
        video_level.set_sensitive(!lossless);
    }
    let video_hint = hint_label(&tr("Lossless uses quantizer 0; in lossy mode lower levels mean higher quality."));
    video_grid.attach(&video_hint, 0, 4, 2, 1);

    // Audio (WebM): Opus or Vorbis
    codec_page.pack_start(&section_header(&tr("Audio (WebM)")), false, false, 0);
    let audio_grid = gtk::Grid::new();
    audio_grid.set_row_spacing(10);
    audio_grid.set_column_spacing(16);
    audio_grid.set_hexpand(true);
    codec_page.pack_start(&audio_grid, false, false, 0);

    let audio_codec = combo();
    audio_codec.append(Some("opus"), "Opus");
    audio_codec.append(Some("vorbis"), "Vorbis");
    let audio_codec_id = match current.audio.codec {
        AudioCodec::Opus => "opus",
        AudioCodec::Vorbis => "vorbis",
    };
    audio_codec.set_active_id(Some(audio_codec_id));
    attach_row(&audio_grid, 0, &tr("Codec"), &audio_codec);

    let initial_vorbis = current.audio.codec == AudioCodec::Vorbis;
    let initial_bitrate_max = if initial_vorbis { 250.0 } else { 510.0 };
    let audio_bitrate = scale(
        32.0,
        initial_bitrate_max,
        1.0,
        current
            .audio
            .bitrate_kbps
            .clamp(32, initial_bitrate_max as u32) as f64,
    );
    let audio_bitrate_label = form_label(&tr(if initial_vorbis {
        "Bitrate (32–250 kbit/s)"
    } else {
        "Bitrate (32–510 kbit/s)"
    }));
    audio_grid.attach(&audio_bitrate_label, 0, 1, 1, 1);
    audio_grid.attach(&audio_bitrate, 1, 1, 1, 1);

    let audio_complexity = scale(0.0, 10.0, 1.0, current.audio.level.min(10) as f64);
    let audio_level_label = form_label(&tr(if initial_vorbis {
        "Quality (0–10)"
    } else {
        "Complexity (0–10)"
    }));
    audio_grid.attach(&audio_level_label, 0, 2, 1, 1);
    audio_grid.attach(&audio_complexity, 1, 2, 1, 1);

    {
        let bitrate = audio_bitrate.clone();
        let bitrate_label = audio_bitrate_label.clone();
        let level_label = audio_level_label.clone();
        audio_codec.connect_changed(move |combo| {
            let vorbis = combo.active_id().as_deref() == Some("vorbis");
            let upper = if vorbis { 250.0 } else { 510.0 };
            let adjustment = bitrate.adjustment();
            adjustment.set_upper(upper);
            if bitrate.value() > upper {
                bitrate.set_value(upper);
            }
            bitrate_label.set_text(&tr(if vorbis {
                "Bitrate (32–250 kbit/s)"
            } else {
                "Bitrate (32–510 kbit/s)"
            }));
            level_label.set_text(&tr(if vorbis {
                "Quality (0–10)"
            } else {
                "Complexity (0–10)"
            }));
        });
    }

    notebook.append_page(
        &codec_page,
        Some(&gtk::Label::new(Some(&tr("Codec")))),
    );

    content.show_all();

    let current = current.clone();
    let on_save = std::rc::Rc::new(on_save);
    let on_close = Rc::new(on_close);
    let closed = Rc::new(Cell::new(false));
    let close_on_response = on_close.clone();
    let closed_on_response = closed.clone();
    dialog.connect_response(move |dialog, response| {
        if response == gtk::ResponseType::Ok {
            let mut new_settings = current.clone();

            new_settings.camera_id = camera_combo
                .active_id()
                .map(|s| s.to_string())
                .filter(|id| id != CAM_AUTO);
            new_settings.resolution = resolution_combo
                .active_id()
                .and_then(|id| parse_resolution(&id));
            new_settings.microphone_id = mic_combo
                .active_id()
                .map(|s| s.to_string())
                .filter(|id| id != MIC_AUTO);
            new_settings.photo_countdown =
                countdown_spin.value_as_int().clamp(0, MAX_COUNTDOWN as i32) as u32;
            new_settings.open_gallery_on_save = open_gallery_check.is_active();
            new_settings.check_updates_on_startup = check_updates_check.is_active();

            if photo_chooser.changed() {
                if let Some(path) = photo_chooser
                    .file()
                    .and_then(|file| file.path())
                {
                    new_settings.photo_dir = path;
                }
            }
            if video_chooser.changed() {
                if let Some(path) = video_chooser
                    .file()
                    .and_then(|file| file.path())
                {
                    new_settings.video_dir = path;
                }
            }

            new_settings.video_format = format_combo
                .active_id()
                .map(|id| id.to_string())
                .filter(|id| id != FORMAT_AUTO);

            new_settings.webp = WebpSettings {
                mode: if webp_mode.active_id().as_deref() == Some("lossless") {
                    QualityMode::Lossless
                } else {
                    QualityMode::Lossy
                },
                quality: scale_int(&webp_quality).clamp(1, 100) as u8,
            };

            let v_lossless = video_mode.active_id().as_deref() == Some("lossless");
            let codec = match video_codec.active_id().as_deref() {
                Some("av1") => VideoCodec::Av1,
                Some("vp8") => VideoCodec::Vp8,
                _ => VideoCodec::Vp9,
            };
            new_settings.video = VideoSettings {
                codec,
                mode: if v_lossless {
                    QualityMode::Lossless
                } else {
                    QualityMode::Lossy
                },
                level: if v_lossless {
                    0
                } else {
                    scale_int(&video_level).clamp(1, 63) as u8
                },
                speed: scale_int(&video_speed).clamp(0, 5) as u8,
            };

            let a_vorbis = audio_codec.active_id().as_deref() == Some("vorbis");
            let max_audio_bitrate = if a_vorbis { 250 } else { 510 };
            new_settings.audio = AudioSettings {
                codec: if a_vorbis {
                    AudioCodec::Vorbis
                } else {
                    AudioCodec::Opus
                },
                bitrate_kbps: scale_int(&audio_bitrate).clamp(32, max_audio_bitrate) as u32,
                level: scale_int(&audio_complexity).clamp(0, 10) as u8,
            };

            new_settings.sanitize();
            on_save(new_settings);
        }
        if !closed_on_response.replace(true) {
            close_on_response();
        }
        dialog.close();
    });
    let close_on_destroy = on_close.clone();
    let closed_on_destroy = closed.clone();
    dialog.connect_destroy(move |_| {
        if !closed_on_destroy.replace(true) {
            close_on_destroy();
        }
    });

    dialog.show_all();
    dialog.present();
}

pub fn show_error(parent: &gtk::Window, message: &str) {
    let dialog = gtk::MessageDialog::builder()
        .message_type(gtk::MessageType::Error)
        .buttons(gtk::ButtonsType::Close)
        .text(tr("Error"))
        .secondary_text(message)
        .build();
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.connect_response(|d, _| d.close());
    dialog.show_all();
    dialog.present();
}
