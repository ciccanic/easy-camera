use std::cell::RefCell;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gtk::gdk;
use gtk::prelude::*;

use crate::devices::{auto_resolution, probe_devices, DeviceCatalog, MediaDevice};
use crate::events::{AppEvent, PhotoResult, VideoResult};
use crate::gallery::Gallery;
use crate::i18n::{self, tr, tr_args};
use crate::media::save_webp_atomic;
use crate::overlay::{create_overlay, OverlayAction, OverlayController};
use crate::pipeline::{build_preview, build_recording, PreviewPipeline, RecordingPipeline, SinkKind};
use crate::settings::{config_file, unique_capture_path, Settings};
use crate::settings_dialog::{show_error, show_settings_dialog};
use crate::setup::FirstRunSetup;

type AppRef = Rc<RefCell<App>>;

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_session() -> u64 {
    SESSION_COUNTER.fetch_add(1, Ordering::Relaxed)
}

struct ActivePreview {
    pipeline: PreviewPipeline,
    session: u64,
}

struct RecordingState {
    pipeline: RecordingPipeline,
    session: u64,
    audio: bool,
    started: Instant,
    last_whole_secs: u64,
    playing_started: bool,
}

struct CountdownState {
    deadline: Instant,
}

struct App {
    window: gtk::Window,
    root_box: gtk::Box,
    menubar_slot: gtk::Box,
    content_box: gtk::Box,
    setup_page: Option<FirstRunSetup>,
    setup_visible: bool,
    gallery: Gallery,
    gallery_visible: bool,
    gallery_menu_item: Option<gtk::CheckMenuItem>,
    framerate_menu_item: Option<gtk::CheckMenuItem>,
    update_button: Option<gtk::Button>,
    update_check_started: bool,
    show_framerate: bool,
    overlay_visible: bool,
    overlay_ready: bool,
    overlay_root: gtk::Overlay,
    overlay: OverlayController,
    status_label: gtk::Label,
    video_widget: Option<gtk::Widget>,
    settings: Settings,
    catalog: DeviceCatalog,
    sink_kind: SinkKind,
    tx: Sender<AppEvent>,
    preview: Option<ActivePreview>,
    recording: Option<RecordingState>,
    finalizing: bool,
    finalizing_session: u64,
    countdown: Option<CountdownState>,
    photo_capturing: bool,
    photo_session: u64,
    devices_loaded: bool,
    settings_open: bool,
    pending_quit: bool,
    last_status_markup: String,
    fps_last_time: Instant,
    fps_last_frames: u64,
    fps_value: f32,
}

// ---------------------------------------------------------------------------
// UI construction
// ---------------------------------------------------------------------------

pub fn run() {
    i18n::init();
    gst::init().expect("Inizializzazione GStreamer fallita");
    gtk::init().expect("Inizializzazione GTK fallita");

    install_css();

    let first_run = !config_file().exists();
    let settings = Settings::load();
    // Make sure the default capture folders exist so the folder choosers in
    // the first-run setup and settings dialog display the actual destination.
    let _ = std::fs::create_dir_all(&settings.photo_dir);
    let _ = std::fs::create_dir_all(&settings.video_dir);

    let (tx, rx) = mpsc::channel::<AppEvent>();

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title(&tr("easyCamera"));
    window.set_default_size(1180, 760);
    window.set_size_request(560, 420);
    window.set_can_focus(true);

    let root_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    window.add(&root_box);

    let menubar_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root_box.pack_start(&menubar_slot, false, false, 0);

    let content_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root_box.pack_start(&content_box, true, true, 0);

    let overlay_root = gtk::Overlay::new();
    overlay_root.set_widget_name("video_area");
    overlay_root.set_hexpand(true);
    overlay_root.set_vexpand(true);
    content_box.pack_start(&overlay_root, true, true, 0);

    let gallery = Gallery::new();
    gallery.widget().set_hexpand(false);
    gallery.widget().set_vexpand(true);
    gallery.widget().set_halign(gtk::Align::Fill);
    gallery.widget().set_valign(gtk::Align::Fill);
    content_box.pack_start(gallery.widget(), false, true, 0);

    let status_label = gtk::Label::new(None);
    status_label.set_halign(gtk::Align::Center);
    status_label.set_valign(gtk::Align::Center);
    status_label.set_justify(gtk::Justification::Center);
    status_label.set_line_wrap(true);
    status_label.set_max_width_chars(72);
    status_label.set_margin_top(24);
    status_label.set_margin_bottom(24);
    status_label.set_margin_start(24);
    status_label.set_margin_end(24);
    overlay_root.add(&status_label);

    let (overlay, overlay_widget) = create_overlay();
    overlay_root.add_overlay(&overlay_widget);
    overlay_root.set_overlay_pass_through(&overlay_widget, false);

    let app = Rc::new(RefCell::new(App {
        window: window.clone(),
        root_box: root_box.clone(),
        menubar_slot: menubar_slot.clone(),
        content_box: content_box.clone(),
        setup_page: None,
        setup_visible: first_run,
        gallery,
        gallery_visible: false,
        gallery_menu_item: None,
        framerate_menu_item: None,
        update_button: None,
        update_check_started: false,
        show_framerate: false,
        overlay_visible: false,
        overlay_ready: false,
        overlay_root: overlay_root.clone(),
        overlay: overlay.clone(),
        status_label: status_label.clone(),
        video_widget: None,
        settings,
        catalog: DeviceCatalog::default(),
        sink_kind: SinkKind::Gl,
        tx: tx.clone(),
        preview: None,
        recording: None,
        finalizing: false,
        finalizing_session: 0,
        countdown: None,
        photo_capturing: false,
        photo_session: 0,
        devices_loaded: false,
        settings_open: false,
        pending_quit: false,
        last_status_markup: String::new(),
        fps_last_time: Instant::now(),
        fps_last_frames: 0,
        fps_value: 0.0,
    }));

    {
        let a = app.borrow();
        a.overlay.set_framerate(a.show_framerate, 0.0);
    }
    rebuild_menu(&app);

    if first_run {
        let defaults = app.borrow().settings.clone();
        let catalog = app.borrow().catalog.clone();
        let app_ref = app.clone();
        let setup = FirstRunSetup::new(&defaults, &catalog, move |new_settings| {
            confirm_initial_setup(&app_ref, new_settings);
        });
        root_box.pack_start(setup.widget(), true, true, 0);
        app.borrow_mut().setup_page = Some(setup);
    }

    // Overlay buttons → actions
    {
        let app = app.clone();
        overlay.set_action_handler(move |action| handle_action(&app, action));
    }

    // Keyboard shortcuts
    {
        let app = app.clone();
        window.connect_key_press_event(move |window, event| {
            handle_key(&app, window, event)
        });
    }

    // Window close / cleanup
    {
        let app = app.clone();
        window.connect_delete_event(move |_window, _event| {
            let (recording, finalizing) = {
                let mut a = app.borrow_mut();
                a.pending_quit = true;
                (a.recording.is_some(), a.finalizing)
            };
            if recording {
                stop_recording(&app);
                return glib::Propagation::Stop;
            }
            if finalizing {
                return glib::Propagation::Stop;
            }
            cleanup_before_quit(&app);
            glib::Propagation::Proceed
        });
    }
    {
        let app = app.clone();
        window.connect_destroy(move |_| {
            cleanup_before_quit(&app);
            gtk::main_quit();
        });
    }

    window.show_all();
    {
        let gallery = app.borrow().gallery.clone();
        gallery.set_visible(false);
    }
    if first_run {
        content_box.hide();
        if let Some(setup) = &app.borrow().setup_page {
            setup.widget().show_all();
        }
    }
    window.present();
    window.grab_focus();

    // Device detection off the GTK thread.
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let catalog = probe_devices();
            let _ = tx.send(AppEvent::DevicesProbed { catalog });
        });
    }

    // Poll worker/GStreamer events and drive the countdown/recording clock.
    {
        let app = app.clone();
        glib::timeout_add_local(Duration::from_millis(30), move || {
            drain_events(&app, &rx);
            tick_countdown(&app);
            tick_recording_clock(&app);
            tick_framerate(&app);
            tick_overlay_visibility(&app);
            glib::ControlFlow::Continue
        });
    }

    gtk::main();
}

fn install_css() {
    let Some(screen) = gdk::Screen::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    let css = br#"
        window { background-color: #05070b; }
        #video_area { background-color: #000000; }
        #video_area aspectframe { background-color: #000000; }
        label.status { color: #e8eef8; }
        dialog { background-color: #f6f7f9; }

        #setup_card {
            background-color: #f6f7f9;
            border-radius: 12px;
        }
        #setup_card label { color: #20242c; }
        #setup_card .setup-title {
            font-weight: bold;
            font-size: 165%;
        }
        #setup_card .setup-hint { color: #4a5260; }
        #setup_card button.suggested-action label { color: #ffffff; }

        #gallery_panel {
            background-color: #11151d;
            border-left: 1px solid rgba(255, 255, 255, 0.08);
        }
        #gallery_panel label { color: #e8eef8; }
        #gallery_panel .gallery-title {
            font-weight: bold;
            font-size: 115%;
        }
        #gallery_list { background-color: transparent; }
        #gallery_list row {
            background-color: #171c26;
            border-radius: 7px;
            margin: 2px 0;
        }
        #gallery_list row:hover { background-color: #202838; }
        #gallery_list row:selected { background-color: #2a3a55; }
        #gallery_play {
            background-color: rgba(0, 0, 0, 0.58);
            border: 1px solid rgba(255, 255, 255, 0.75);
            border-radius: 16px;
        }
    "#;
    if let Err(err) = provider.load_from_data(css) {
        eprintln!("CSS non caricato: {err}");
    }
    gtk::StyleContext::add_provider_for_screen(
        &screen,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

// ---------------------------------------------------------------------------
// Menu bar
// ---------------------------------------------------------------------------

/// Builds the label area of a menu item with the action name on the left and
/// the keyboard shortcuts right-aligned, like standard GTK accelerator labels.
fn menu_item_content(label: &str, shortcut: Option<&str>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let label = gtk::Label::new(Some(label));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    row.pack_start(&label, true, true, 0);
    if let Some(shortcut) = shortcut {
        let accel = gtk::Label::new(Some(shortcut));
        accel.set_xalign(1.0);
        accel.set_opacity(0.62);
        accel.set_margin_start(28);
        row.pack_start(&accel, false, false, 0);
    }
    row
}

fn menu_item_with_shortcut(label: &str, shortcut: Option<&str>) -> gtk::MenuItem {
    let item = gtk::MenuItem::new();
    item.add(&menu_item_content(label, shortcut));
    item
}

fn check_menu_item_with_shortcut(label: &str, shortcut: Option<&str>) -> gtk::CheckMenuItem {
    let item = gtk::CheckMenuItem::new();
    item.add(&menu_item_content(label, shortcut));
    item
}

fn rebuild_menu(app: &AppRef) {
    let slot = app.borrow().menubar_slot.clone();
    for child in slot.children() {
        slot.remove(&child);
    }

    let menubar = gtk::MenuBar::new();

    // File ------------------------------------------------------------------
    let file_item = gtk::MenuItem::with_label(&tr("File"));
    let file_menu = gtk::Menu::new();
    let quit_item = menu_item_with_shortcut(&tr("Quit"), Some("Ctrl+Q"));
    {
        let app = app.clone();
        quit_item.connect_activate(move |_| {
            let window = app.borrow().window.clone();
            window.close();
        });
    }
    file_menu.append(&quit_item);
    file_item.set_submenu(Some(&file_menu));
    menubar.append(&file_item);

    // Edit ------------------------------------------------------------------
    let edit_item = gtk::MenuItem::with_label(&tr("Edit"));
    let edit_menu = gtk::Menu::new();

    let settings_item = menu_item_with_shortcut(&tr("Settings…"), Some("S, F2"));
    {
        let app = app.clone();
        settings_item.connect_activate(move |_| open_settings(&app));
    }
    edit_menu.append(&settings_item);
    edit_menu.append(&gtk::SeparatorMenuItem::new());

    let framerate_item = check_menu_item_with_shortcut(&tr("Show framerate"), Some("F12"));
    framerate_item.set_active(app.borrow().show_framerate);
    {
        let app = app.clone();
        framerate_item.connect_toggled(move |item| {
            let enabled = item.is_active();
            if app.borrow().setup_visible {
                let current = app.borrow().show_framerate;
                if item.is_active() != current {
                    item.set_active(current);
                }
                return;
            }
            if enabled != app.borrow().show_framerate {
                set_show_framerate(&app, enabled);
            }
        });
    }
    edit_menu.append(&framerate_item);
    edit_item.set_submenu(Some(&edit_menu));
    menubar.append(&edit_item);

    // View ------------------------------------------------------------------
    let view_item = gtk::MenuItem::with_label(&tr("View"));
    let view_menu = gtk::Menu::new();

    let gallery_item = check_menu_item_with_shortcut(&tr("Gallery"), Some("F9, G"));
    gallery_item.set_active(app.borrow().gallery_visible);
    {
        let app = app.clone();
        gallery_item.connect_toggled(move |item| {
            let visible = item.is_active();
            if visible != app.borrow().gallery_visible {
                set_gallery_visible(&app, visible);
            }
        });
    }
    view_menu.append(&gallery_item);
    view_menu.append(&gtk::SeparatorMenuItem::new());

    let fullscreen_item = menu_item_with_shortcut(&tr("Fullscreen"), Some("F11"));
    {
        let app = app.clone();
        fullscreen_item.connect_activate(move |_| toggle_fullscreen(&app));
    }
    view_menu.append(&fullscreen_item);

    view_item.set_submenu(Some(&view_menu));
    menubar.append(&view_item);

    slot.pack_start(&menubar, true, true, 0);

    let update_button = gtk::Button::new();
    update_button.set_relief(gtk::ReliefStyle::None);
    update_button.set_focus_on_click(false);
    update_button.set_valign(gtk::Align::Center);
    update_button.set_margin_end(6);
    update_button.add(&gtk::Image::from_icon_name(
        Some("software-update-available-symbolic"),
        gtk::IconSize::Button,
    ));
    update_button.set_no_show_all(true);
    update_button.hide();
    {
        let app = app.clone();
        update_button.connect_clicked(move |_| open_release_page(&app));
    }
    slot.pack_end(&update_button, false, false, 0);

    menubar.show_all();
    {
        let mut a = app.borrow_mut();
        a.gallery_menu_item = Some(gallery_item);
        a.framerate_menu_item = Some(framerate_item);
        a.update_button = Some(update_button);
    }
}

fn toggle_framerate(app: &AppRef) {
    if app.borrow().setup_visible {
        return;
    }
    let enabled = !app.borrow().show_framerate;
    set_show_framerate(app, enabled);
}

fn set_show_framerate(app: &AppRef, enabled: bool) {
    let (menu_item, overlay) = {
        let mut a = app.borrow_mut();
        if a.show_framerate == enabled {
            return;
        }
        a.show_framerate = enabled;
        a.fps_last_time = Instant::now();
        a.fps_last_frames = 0;
        a.fps_value = 0.0;
        (a.framerate_menu_item.clone(), a.overlay.clone())
    };
    if let Some(item) = menu_item {
        if item.is_active() != enabled {
            item.set_active(enabled);
        }
    }
    overlay.set_framerate(enabled, 0.0);
}

fn toggle_gallery(app: &AppRef) {
    if app.borrow().setup_visible {
        return;
    }
    let visible = !app.borrow().gallery_visible;
    set_gallery_visible(app, visible);
}

fn set_gallery_visible(app: &AppRef, visible: bool) {
    let (settings, menu_item) = {
        let mut a = app.borrow_mut();
        a.gallery_visible = visible;
        a.gallery.set_visible(visible);
        (a.settings.clone(), a.gallery_menu_item.clone())
    };
    if visible {
        app.borrow().gallery.refresh(&settings);
    }
    if let Some(item) = menu_item {
        if item.is_active() != visible {
            item.set_active(visible);
        }
    }
}

fn maybe_check_updates(app: &AppRef) {
    let tx = {
        let mut a = app.borrow_mut();
        if !a.settings.check_updates_on_startup || a.update_check_started {
            return;
        }
        a.update_check_started = true;
        a.tx.clone()
    };
    std::thread::spawn(move || match crate::updates::check_for_update() {
        Ok(Some(version)) => {
            let _ = tx.send(AppEvent::UpdateAvailable { version });
        }
        Ok(None) => {}
        Err(err) => eprintln!("Controllo aggiornamenti non riuscito: {err}"),
    });
}

fn show_update_notification(app: &AppRef, version: &str) {
    let button = app.borrow().update_button.clone();
    if let Some(button) = button {
        let text = tr_args(
            "New version available: {version}",
            &[("{version}", version.to_string())],
        );
        button.set_tooltip_text(Some(&text));
        if let Some(accessible) = button.accessible() {
            accessible.set_name(&text);
        }
        button.show_all();
    }
}

fn open_release_page(app: &AppRef) {
    let parent = app.borrow().window.clone();
    let result = Command::new("xdg-open")
        .arg(crate::updates::RELEASES_URL)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Err(err) = result {
        show_error(
            &parent,
            &tr_args(
                "Could not open the release page: {err}",
                &[("{err}", err.to_string())],
            ),
        );
    }
}

fn toggle_fullscreen(app: &AppRef) {
    let window = app.borrow().window.clone();
    if window_is_fullscreen(&window) {
        window.unfullscreen();
    } else {
        window.fullscreen();
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn looks_like_gl_error(message: &str) -> bool {
    let m = message.to_lowercase();
    m.contains("opengl")
        || m.contains("glcontext")
        || m.contains("gtkglsink")
        || m.contains("glx")
        || m.contains("gdkgl")
        || m.contains("formato pixel")
        || m.contains("pixel format")
        || m.contains("egl")
}

fn set_status(app: &AppRef, title: &str, detail: &str) {
    let markup = format!(
        "<span foreground=\"#e8eef8\" size=\"x-large\" weight=\"bold\">{}</span>\n\n<span foreground=\"#b9c4d6\" size=\"large\">{}</span>",
        glib::markup_escape_text(title),
        glib::markup_escape_text(detail)
    );
    let mut a = app.borrow_mut();
    a.last_status_markup = markup.clone();
    a.status_label.set_markup(&markup);
    if a.status_label.parent().is_none() {
        a.overlay_root.add(&a.status_label);
        a.status_label.show_all();
    }
}

fn aspect_of(resolution: Option<crate::settings::Resolution>) -> f32 {
    resolution
        .map(|r| r.width as f32 / r.height.max(1) as f32)
        .filter(|a| a.is_finite() && *a > 0.1)
        .unwrap_or(16.0 / 9.0)
}

fn show_video_widget(app: &AppRef, widget: &gtk::Widget, aspect: f32) {
    let a = app.borrow();
    if a.status_label.parent().is_some() {
        a.overlay_root.remove(&a.status_label);
    }
    if let Some(old) = &a.video_widget {
        if old.parent().is_some() {
            a.overlay_root.remove(old);
        }
    }
    // Keep the captured video at its native aspect ratio: the AspectFrame
    // letterboxes the sink inside the black video area when the window is
    // resized to a different shape.
    let frame = gtk::AspectFrame::new(None, 0.5, 0.5, aspect, false);
    frame.set_shadow_type(gtk::ShadowType::None);
    frame.set_hexpand(true);
    frame.set_vexpand(true);
    widget.set_hexpand(true);
    widget.set_vexpand(true);
    frame.add(widget);
    a.overlay_root.add(&frame);
    frame.show_all();
    drop(a);
    app.borrow_mut().video_widget = Some(frame.upcast());
}

fn remove_video_widget(app: &AppRef) {
    let widget = app.borrow_mut().video_widget.take();
    if let Some(widget) = widget {
        if widget.parent().is_some() {
            let a = app.borrow();
            a.overlay_root.remove(&widget);
        }
    }
}

fn current_camera(app: &AppRef) -> Option<(MediaDevice, Option<crate::settings::Resolution>)> {
    let a = app.borrow();
    let camera = a.catalog.camera_for(a.settings.camera_id.as_deref())?.clone();
    let resolution = a
        .settings
        .resolution
        .or_else(|| auto_resolution(&camera));
    Some((camera, resolution))
}

// ---------------------------------------------------------------------------
// Preview lifecycle
// ---------------------------------------------------------------------------

fn hide_overlay(app: &AppRef) {
    let overlay = {
        let mut a = app.borrow_mut();
        a.overlay_visible = false;
        a.overlay_ready = false;
        a.overlay.clone()
    };
    overlay.set_enabled(false);
    overlay.hide_widget();
}

fn stop_preview(app: &AppRef) {
    let preview = app.borrow_mut().preview.take();
    if let Some(preview) = preview {
        preview.pipeline.stop();
        remove_video_widget(app);
    }
    hide_overlay(app);
}

fn start_preview(app: &AppRef) {
    stop_preview(app);

    let Some((camera, resolution)) = current_camera(app) else {
        set_status(
            app,
            &tr("No camera detected"),
            &tr("Connect a webcam and restart the application, or press S (or open Settings from the menu bar) to configure a source."),
        );
        return;
    };

    let kind = app.borrow().sink_kind;
    let video_format = app.borrow().settings.video_format.clone();
    loop {
        let session = next_session();
        let tx = app.borrow().tx.clone();
        match build_preview(
            &camera,
            resolution,
            video_format.as_deref(),
            kind,
            session,
            tx,
        ) {
            Ok((pipeline, widget)) => {
                // The sink widget must be mapped and realised before the
                // pipeline goes to PLAYING: gtkglsink creates its GL context
                // from the widget's GdkWindow and never prerolls otherwise.
                show_video_widget(app, &widget, aspect_of(resolution));
                let pipeline_handle = pipeline.pipeline.clone();
                {
                    let mut a = app.borrow_mut();
                    a.sink_kind = kind;
                    a.preview = Some(ActivePreview { pipeline, session });
                    a.overlay.set_enabled(false);
                    a.overlay_visible = false;
                    a.overlay_ready = false;
                    let show_fps = a.show_framerate;
                    a.overlay.set_framerate(show_fps, 0.0);
                    a.fps_last_time = Instant::now();
                    a.fps_last_frames = 0;
                    a.fps_value = 0.0;
                }
                eprintln!(
                    "Anteprima avviata: {} @ {} · {}",
                    camera.name,
                    resolution
                        .map(|r| r.label())
                        .unwrap_or_else(|| "auto".to_string()),
                    kind.label()
                );
                let app_handle = app.clone();
                glib::timeout_add_local_once(Duration::from_millis(100), move || {
                    let still_current = app_handle
                        .borrow()
                        .preview
                        .as_ref()
                        .is_some_and(|p| p.session == session);
                    if !still_current {
                        return;
                    }
                    if let Err(err) = gst::prelude::ElementExt::set_state(&pipeline_handle, gst::State::Playing) {
                        handle_pipeline_error(&app_handle, session, err.to_string());
                    }
                });
                return;
            }
            Err(err) => {
                set_status(
                    app,
                    &tr("Could not prepare the preview"),
                    &format!("{}\n\n{}", camera.name, err),
                );
                return;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn handle_action(app: &AppRef, action: OverlayAction) {
    match action {
        OverlayAction::Photo => trigger_photo(app),
        OverlayAction::RecordVideo => toggle_recording(app, false),
        OverlayAction::RecordAudio => toggle_recording(app, true),
    }
}

fn window_is_fullscreen(window: &gtk::Window) -> bool {
    window
        .window()
        .map(|w| w.state().contains(gdk::WindowState::FULLSCREEN))
        .unwrap_or(false)
}

fn handle_key(
    app: &AppRef,
    window: &gtk::Window,
    event: &gdk::EventKey,
) -> glib::Propagation {
    use gdk::keys::constants as key;
    let keyval = event.keyval();
    if event.state().contains(gdk::ModifierType::CONTROL_MASK)
        && matches!(keyval, key::q | key::Q)
    {
        window.close();
        return glib::Propagation::Stop;
    }
    match keyval {
        key::space | key::Return | key::KP_Enter => {
            trigger_photo(app);
            glib::Propagation::Stop
        }
        key::r | key::R => {
            toggle_recording(app, false);
            glib::Propagation::Stop
        }
        key::a | key::A | key::m | key::M => {
            toggle_recording(app, true);
            glib::Propagation::Stop
        }
        key::s | key::S | key::F2 => {
            open_settings(app);
            glib::Propagation::Stop
        }
        key::g | key::G | key::F9 => {
            toggle_gallery(app);
            glib::Propagation::Stop
        }
        key::F11 => {
            if window_is_fullscreen(window) {
                window.unfullscreen();
            } else {
                window.fullscreen();
            }
            glib::Propagation::Stop
        }
        key::F12 => {
            toggle_framerate(app);
            glib::Propagation::Stop
        }
        key::Escape => {
            if window_is_fullscreen(window) {
                window.unfullscreen();
            }
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    }
}

fn trigger_photo(app: &AppRef) {
    let start_now = {
        let mut a = app.borrow_mut();
        if a.preview.is_none()
            || a.recording.is_some()
            || a.finalizing
            || a.photo_capturing
            || a.countdown.is_some()
            || a.settings_open
        {
            return;
        }
        let countdown = a.settings.photo_countdown;
        if countdown > 0 {
            a.countdown = Some(CountdownState {
                deadline: Instant::now() + Duration::from_secs(countdown as u64),
            });
            a.overlay.start_countdown(countdown);
            false
        } else {
            true
        }
    };
    if start_now {
        start_photo_capture(app);
    }
}

fn tick_countdown(app: &AppRef) {
    let fire = {
        let mut a = app.borrow_mut();
        if let Some(cd) = &a.countdown {
            if Instant::now() >= cd.deadline {
                a.countdown = None;
                a.overlay.stop_countdown();
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if fire {
        start_photo_capture(app);
    }
}

fn start_photo_capture(app: &AppRef) {
    let info = {
        let mut a = app.borrow_mut();
        if a.photo_capturing || a.recording.is_some() || a.finalizing {
            return;
        }
        let Some(preview) = &a.preview else {
            return;
        };
        let photo = preview.pipeline.photo.clone();
        let session = preview.session;
        let webp = a.settings.webp.clone();
        let output_dir = a.settings.photo_dir.clone();
        if let Err(err) = std::fs::create_dir_all(&output_dir) {
            let parent = a.window.clone();
            drop(a);
            show_error(
                &parent,
                &format!("{} {}: {err}", tr("Could not create folder"), output_dir.display()),
            );
            return;
        }
        let path = unique_capture_path(&output_dir, "photo", "webp");
        a.photo_capturing = true;
        a.photo_session = session;
        a.overlay.flash();
        (photo, session, webp, path, a.tx.clone())
    };

    let (photo, session, webp, path, tx) = info;
    std::thread::spawn(move || {
        let result = photo
            .capture_rgb()
            .and_then(|(width, height, rgb)| {
                let bytes = save_webp_atomic(&path, width, height, &rgb, &webp)?;
                Ok(PhotoResult {
                    path: path.clone(),
                    bytes,
                })
            });
        let _ = tx.send(AppEvent::PhotoDone { session, result });
    });
}

fn toggle_recording(app: &AppRef, want_audio: bool) {
    let has_recording = app.borrow().recording.is_some();
    if has_recording {
        stop_recording(app);
        return;
    }
    start_recording(app, want_audio);
}

fn start_recording(app: &AppRef, want_audio: bool) {
    // Validate state first.
    {
        let a = app.borrow();
        if a.preview.is_none()
            || a.finalizing
            || a.countdown.is_some()
            || a.photo_capturing
            || a.settings_open
        {
            return;
        }
    }

    let Some((camera, resolution)) = current_camera(app) else {
        let parent = app.borrow().window.clone();
        show_error(&parent, &tr("No camera is available for recording."));
        return;
    };

    let microphone: Option<MediaDevice> = if want_audio {
        let a = app.borrow();
        match a.catalog.microphone_for(a.settings.microphone_id.as_deref()) {
            Some(mic) => Some(mic.clone()),
            None => {
                let parent = a.window.clone();
                drop(a);
                show_error(&parent, &tr("No microphone detected. Connect a microphone, select one in Settings, or record a video without audio."));
                return;
            }
        }
    } else {
        None
    };

    let (output_path, video_format, video_settings, audio_settings, tx, sink_kind) = {
        let a = app.borrow();
        let output_dir = a.settings.video_dir.clone();
        if let Err(err) = std::fs::create_dir_all(&output_dir) {
            let parent = a.window.clone();
            drop(a);
            show_error(
                &parent,
                &format!("{} {}: {err}", tr("Could not create folder"), output_dir.display()),
            );
            return;
        }
        let path = unique_capture_path(&output_dir, "video", "webm");
        (
            path,
            a.settings.video_format.clone(),
            a.settings.video.clone(),
            a.settings.audio.clone(),
            a.tx.clone(),
            a.sink_kind,
        )
    };

    // The camera can only be opened by one pipeline at a time.
    stop_preview(app);

    let build = |kind: SinkKind, session: u64| {
        build_recording(
            &camera,
            resolution,
            video_format.as_deref(),
            microphone.as_ref(),
            &output_path,
            &video_settings,
            &audio_settings,
            kind,
            session,
            tx.clone(),
        )
    };

    let mut kind = sink_kind;
    let mut started: Option<(RecordingPipeline, u64)> = None;
    let mut last_error: Option<String> = None;
    for attempt in 0..2 {
        let session = next_session();
        let (pipeline, widget) = match build(kind, session) {
            Ok(pair) => pair,
            Err(err) => {
                if attempt == 0 && kind == SinkKind::Gl && looks_like_gl_error(&err) {
                    eprintln!(
                        "gtkglsink non disponibile in registrazione ({err}); uso del sink software"
                    );
                    kind = SinkKind::Software;
                    app.borrow_mut().sink_kind = kind;
                    continue;
                }
                last_error = Some(format!("{}: {err}", tr("Could not prepare the recording")));
                break;
            }
        };
        show_video_widget(app, &widget, aspect_of(resolution));
        started = Some((pipeline, session));
        break;
    }

    let Some((pipeline, session)) = started else {
        let _ = std::fs::remove_file(&output_path);
        let parent = app.borrow().window.clone();
        show_error(
            &parent,
            last_error
                .as_deref()
                .unwrap_or(&tr("Could not start the recording.")),
        );
        start_preview(app);
        return;
    };

    let had_audio = pipeline.had_audio;
    let mode = if had_audio { 2u8 } else { 1u8 };
    let pipeline_handle = pipeline.pipeline.clone();
    {
        let mut a = app.borrow_mut();
        a.sink_kind = kind;
        a.recording = Some(RecordingState {
            pipeline,
            session,
            audio: had_audio,
            started: Instant::now(),
            last_whole_secs: 0,
            playing_started: false,
        });
        a.overlay.set_recording_mode(mode);
        a.overlay.set_recording_elapsed(0.0);
        a.overlay.set_enabled(false);
        a.overlay_visible = false;
        a.overlay_ready = false;
        let show_fps = a.show_framerate;
        a.overlay.set_framerate(show_fps, 0.0);
        a.fps_last_time = Instant::now();
        a.fps_last_frames = 0;
        a.fps_value = 0.0;
    }
    eprintln!(
        "Registrazione avviata: {} ({})",
        output_path.display(),
        if had_audio { "video + audio" } else { "solo video" }
    );
    let app_handle = app.clone();
    glib::timeout_add_local_once(Duration::from_millis(100), move || {
        let still_current = app_handle
            .borrow()
            .recording
            .as_ref()
            .is_some_and(|r| r.session == session);
        if !still_current {
            return;
        }
        match gst::prelude::ElementExt::set_state(&pipeline_handle, gst::State::Playing) {
            Ok(_) => {
                let mut a = app_handle.borrow_mut();
                if let Some(rec) = a.recording.as_mut() {
                    if rec.session == session {
                        rec.playing_started = true;
                        rec.started = Instant::now();
                    }
                }
            }
            Err(err) => handle_pipeline_error(&app_handle, session, err.to_string()),
        }
    });
}

fn stop_recording(app: &AppRef) {
    let rec = {
        let mut a = app.borrow_mut();
        if a.finalizing {
            return;
        }
        let Some(rec) = a.recording.take() else {
            return;
        };
        a.finalizing = true;
        a.finalizing_session = rec.session;
        a.overlay.set_recording_mode(0);
        a.overlay.set_enabled(false);
        a.overlay.set_busy(true);
        rec
    };
    // Keep the preview sink widget alive until finalization finishes: gtkglsink
    // needs its widget while the pipeline is still producing frames before EOS.
    let tx = app.borrow().tx.clone();
    let session = rec.session;
    let path = rec.pipeline.output_path.clone();
    let had_audio = rec.audio;
    let playing_started = rec.playing_started;
    std::thread::spawn(move || {
        let result = if playing_started {
            rec.pipeline.finalize()
        } else {
            rec.pipeline.stop_now();
            Err(tr("Recording interrupted before it started"))
        }
        .and_then(|_| {
            let meta = std::fs::metadata(&path).map_err(|e| {
                tr_args(
                    "Video file not found ({path}): {err}",
                    &[("{path}", path.display().to_string()), ("{err}", e.to_string())],
                )
            })?;
            if meta.len() == 0 {
                return Err(tr("The recording is empty: no frames received"));
            }
            let thumbnail = match crate::media::save_video_thumbnail(&path) {
                Ok(thumbnail) => Some(thumbnail),
                Err(err) => {
                    eprintln!(
                        "Anteprima video non creata per {}: {err}",
                        path.display()
                    );
                    None
                }
            };
            Ok(VideoResult {
                path: path.clone(),
                bytes: meta.len(),
                had_audio,
                thumbnail,
            })
        });
        let _ = tx.send(AppEvent::RecordingFinished { session, result });
    });
}

fn tick_recording_clock(app: &AppRef) {
    let update = {
        let mut a = app.borrow_mut();
        if let Some(rec) = a.recording.as_mut() {
            let secs = rec.started.elapsed().as_secs();
            if secs != rec.last_whole_secs {
                rec.last_whole_secs = secs;
                Some(secs as f64)
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(secs) = update {
        app.borrow().overlay.set_recording_elapsed(secs);
    }
}

fn confirm_initial_setup(app: &AppRef, new_settings: Settings) {
    if let Err(err) = new_settings.save() {
        let parent = app.borrow().window.clone();
        show_error(
            &parent,
            &format!("{}: {err}", tr("Could not save the settings")),
        );
        return;
    }
    let _ = std::fs::create_dir_all(&new_settings.photo_dir);
    let _ = std::fs::create_dir_all(&new_settings.video_dir);

    let (root_box, content_box, setup_widget, devices_loaded) = {
        let mut a = app.borrow_mut();
        a.settings = new_settings.clone();
        a.setup_visible = false;
        let setup_widget = a
            .setup_page
            .take()
            .map(|page| page.widget().clone());
        (
            a.root_box.clone(),
            a.content_box.clone(),
            setup_widget,
            a.devices_loaded,
        )
    };
    if let Some(widget) = setup_widget {
        root_box.remove(&widget);
    }
    content_box.show_all();
    {
        let a = app.borrow();
        a.gallery.set_visible(a.gallery_visible);
    }
    app.borrow().gallery.refresh(&new_settings);
    if devices_loaded {
        start_preview(app);
    }
    eprintln!("Impostazioni iniziali salvate.");
}

fn tick_overlay_visibility(app: &AppRef) {
    let (frames, visible, ready, overlay) = {
        let a = app.borrow();
        let frames = a
            .preview
            .as_ref()
            .map(|p| p.pipeline.frames.load(Ordering::Relaxed))
            .or_else(|| a.recording.as_ref().map(|r| r.pipeline.frames.load(Ordering::Relaxed)));
        (
            frames,
            a.overlay_visible,
            a.overlay_ready,
            a.overlay.clone(),
        )
    };
    let Some(frames) = frames else {
        return;
    };
    if !visible {
        // Wait for the webcam to actually deliver its first frame before
        // showing the overlay.
        if frames > 0 {
            overlay.show_widget();
            app.borrow_mut().overlay_visible = true;
        }
        return;
    }
    if !ready && overlay.has_allocation() {
        // Enable drawing only once the GLArea has been allocated at its real
        // size, avoiding a collapsed overlay during startup.
        app.borrow_mut().overlay_ready = true;
        overlay.set_enabled(true);
    }
}

fn tick_framerate(app: &AppRef) {
    let now = Instant::now();
    let (counter, show) = {
        let a = app.borrow();
        let counter = a
            .preview
            .as_ref()
            .map(|p| p.pipeline.frames.clone())
            .or_else(|| a.recording.as_ref().map(|r| r.pipeline.frames.clone()));
        (counter, a.show_framerate)
    };
    if !show {
        return;
    }
    let Some(counter) = counter else {
        let reset = {
            let mut a = app.borrow_mut();
            if a.fps_value != 0.0 {
                a.fps_value = 0.0;
                a.fps_last_frames = 0;
                a.fps_last_time = now;
                true
            } else {
                false
            }
        };
        if reset {
            let overlay = app.borrow().overlay.clone();
            overlay.set_framerate(true, 0.0);
        }
        return;
    };

    let (update, overlay) = {
        let mut a = app.borrow_mut();
        let elapsed = now.saturating_duration_since(a.fps_last_time).as_secs_f32();
        if elapsed < 0.5 {
            return;
        }
        let count = counter.load(Ordering::Relaxed);
        let delta = count.saturating_sub(a.fps_last_frames);
        let fps = delta as f32 / elapsed;
        a.fps_last_frames = count;
        a.fps_last_time = now;
        let changed = (a.fps_value - fps).abs() >= 0.05;
        a.fps_value = fps;
        (changed.then_some(fps), a.overlay.clone())
    };
    if let Some(fps) = update {
        overlay.set_framerate(true, fps);
    }
}

fn open_settings(app: &AppRef) {
    {
        let mut a = app.borrow_mut();
        if a.setup_visible
            || a.settings_open
            || a.recording.is_some()
            || a.finalizing
            || a.countdown.is_some()
            || a.photo_capturing
        {
            return;
        }
        a.settings_open = true;
    }

    let (parent, catalog, current) = {
        let a = app.borrow();
        (a.window.clone(), a.catalog.clone(), a.settings.clone())
    };
    let app_ref = app.clone();
    let app_close = app.clone();
    show_settings_dialog(&parent, &catalog, &current, move |new_settings| {
        let result = new_settings.save();
        let (changed_camera, old_window) = {
            let mut a = app_ref.borrow_mut();
            a.settings_open = false;
            if result.is_ok() {
                let changed = a.settings.camera_id != new_settings.camera_id
                    || a.settings.resolution != new_settings.resolution;
                a.settings = new_settings.clone();
                (changed, a.window.clone())
            } else {
                (false, a.window.clone())
            }
        };
        if let Err(err) = result {
            show_error(
                &old_window,
                &format!("{}: {err}", tr("Could not save the settings")),
            );
            return;
        }
        app_ref.borrow().gallery.refresh(&new_settings);
        maybe_check_updates(&app_ref);
        if changed_camera {
            start_preview(&app_ref);
        }
        eprintln!("Impostazioni salvate.");
    }, move || {
        app_close.borrow_mut().settings_open = false;
    });
}

// ---------------------------------------------------------------------------
// Background events
// ---------------------------------------------------------------------------

fn drain_events(app: &AppRef, rx: &Receiver<AppEvent>) {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    for event in events {
        match event {
            AppEvent::DevicesProbed { catalog } => {
                let (setup_page, setup_visible) = {
                    let mut a = app.borrow_mut();
                    if a.devices_loaded {
                        continue;
                    }
                    a.devices_loaded = true;
                    a.catalog = catalog.clone();
                    let cam_count = a.catalog.cameras.len();
                    let mic_count = a.catalog.microphones.len();
                    eprintln!(
                        "Dispositivi rilevati: {cam_count} telecamera/e, {mic_count} microfono/i"
                    );
                    (a.setup_page.clone(), a.setup_visible)
                };
                if let Some(page) = setup_page {
                    page.update_catalog(&catalog);
                }
                if !setup_visible {
                    start_preview(app);
                }
            }
            AppEvent::PipelineError { session, message } => {
                handle_pipeline_error(app, session, message);
            }
            AppEvent::UpdateAvailable { version } => {
                show_update_notification(app, &version);
            }
            AppEvent::PhotoDone { session, result } => {
                let expected = {
                    let mut a = app.borrow_mut();
                    let expected = a.photo_session == session;
                    if expected {
                        a.photo_capturing = false;
                    }
                    (expected, a.window.clone(), a.overlay.clone())
                };
                let (expected, window, overlay) = expected;
                if !expected {
                    continue;
                }
                match result {
                    Ok(photo) => {
                        eprintln!(
                            "Foto salvata: {} ({} byte)",
                            photo.path.display(),
                            photo.bytes
                        );
                        overlay.show_saved();
                        app.borrow().gallery.add_photo(&photo.path);
                        let open_gallery = app.borrow().settings.open_gallery_on_save;
                        if open_gallery {
                            set_gallery_visible(app, true);
                        } else {
                            let settings = app.borrow().settings.clone();
                            app.borrow().gallery.refresh(&settings);
                        }
                    }
                    Err(err) => {
                        let settings = app.borrow().settings.clone();
                        app.borrow().gallery.refresh(&settings);
                        show_error(&window, &format!("{}: {err}", tr("Photo capture failed")));
                    }
                }
            }
            AppEvent::RecordingFinished { session, result } => {
                let (matches, pending_quit, window) = {
                    let mut a = app.borrow_mut();
                    if !a.finalizing || a.finalizing_session != session {
                        continue;
                    }
                    a.finalizing = false;
                    a.overlay.set_busy(false);
                    (true, a.pending_quit, a.window.clone())
                };
                if !matches {
                    continue;
                }
                match result {
                    Ok(video) => {
                        eprintln!(
                            "Video salvato: {} ({} byte, {})",
                            video.path.display(),
                            video.bytes,
                            if video.had_audio { "video + audio" } else { "solo video" }
                        );
                        app.borrow()
                            .gallery
                            .add_video(&video.path, video.thumbnail.as_deref());
                        if !pending_quit {
                            app.borrow().overlay.show_saved();
                            let open_gallery = app.borrow().settings.open_gallery_on_save;
                            if open_gallery {
                                set_gallery_visible(app, true);
                            } else {
                                let settings = app.borrow().settings.clone();
                                app.borrow().gallery.refresh(&settings);
                            }
                        }
                    }
                    Err(err) => {
                        if !pending_quit {
                            show_error(
                                &window,
                                &format!("{}: {err}", tr("Recording failed")),
                            );
                        }
                    }
                }
                if pending_quit {
                    gtk::main_quit();
                } else {
                    start_preview(app);
                }
            }
        }
    }
}

fn handle_pipeline_error(app: &AppRef, session: u64, message: String) {
    // Errors emitted during finalization are reported by RecordingFinished.
    let (is_preview, is_finalizing, kind, window) = {
        let a = app.borrow();
        let is_preview = a.preview.as_ref().is_some_and(|p| p.session == session);
        let is_finalizing = a.finalizing && a.finalizing_session == session;
        (is_preview, is_finalizing, a.sink_kind, a.window.clone())
    };
    if is_finalizing {
        return;
    }
    if is_preview {
        if kind == SinkKind::Gl {
            // gtkglsink can fail at state change without exposing the GL
            // details in the bus message (e.g. on X servers without an ARGB
            // GLX visual); retry once with the software sink.
            eprintln!("gtkglsink non disponibile ({message}); uso del sink software");
            app.borrow_mut().sink_kind = SinkKind::Software;
            start_preview(app);
            return;
        }
        stop_preview(app);
        set_status(app, &tr("Webcam error"), &message);
        show_error(&window, &format!("{}: {message}", tr("Webcam error")));
        return;
    }
    let is_recording = app
        .borrow()
        .recording
        .as_ref()
        .is_some_and(|r| r.session == session);
    if is_recording {
        show_error(
            &window,
            &format!("{}: {message}", tr("Recording error")),
        );
        stop_recording(app);
    }
}

fn cleanup_before_quit(app: &AppRef) {
    stop_preview(app);
    // If a recording is still alive (should have been finalized by the delete
    // handler) make a best-effort stop so the camera is released.
    let rec = app.borrow_mut().recording.take();
    if let Some(rec) = rec {
        rec.pipeline.stop_now();
    }
}
