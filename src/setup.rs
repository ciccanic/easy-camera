//! First-run setup page shown in the main window before the webcam preview.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::gio::prelude::*;
use gtk::prelude::*;

use crate::devices::{DeviceCatalog, MediaDevice};
use crate::i18n::tr;
use crate::settings::{Resolution, Settings};
use crate::settings_dialog::{
    attach_row, combo, device_label, folder_chooser, parse_resolution, populate_formats,
    populate_resolutions, CAM_AUTO, FORMAT_AUTO, MIC_AUTO,
};

#[derive(Clone)]
pub struct FirstRunSetup {
    root: gtk::Box,
    catalog: Rc<RefCell<DeviceCatalog>>,
    camera_combo: gtk::ComboBoxText,
    resolution_combo: gtk::ComboBoxText,
    format_combo: gtk::ComboBoxText,
    mic_combo: gtk::ComboBoxText,
}

fn fill_device_combo(combo: &gtk::ComboBoxText, devices: &[MediaDevice], selected: Option<&str>) {
    combo.remove_all();
    combo.append(Some(CAM_AUTO), &tr("Automatic detection"));
    for device in devices {
        combo.append(Some(&device.id), &device_label(device));
    }
    let selected = selected.unwrap_or(CAM_AUTO);
    let selected = if selected == CAM_AUTO || devices.is_empty() {
        CAM_AUTO
    } else {
        selected
    };
    if !combo.set_active_id(Some(selected)) {
        combo.set_active_id(Some(CAM_AUTO));
    }
}

impl FirstRunSetup {
    pub fn new<F>(defaults: &Settings, catalog: &DeviceCatalog, on_confirm: F) -> Self
    where
        F: Fn(Settings) + 'static,
    {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.set_widget_name("setup_card");
        card.set_size_request(640, -1);
        card.set_margin_top(32);
        card.set_margin_bottom(32);
        card.set_margin_start(32);
        card.set_margin_end(32);
        card.set_halign(gtk::Align::Center);
        card.set_valign(gtk::Align::Center);

        let inner = gtk::Box::new(gtk::Orientation::Vertical, 14);
        inner.set_margin_top(26);
        inner.set_margin_bottom(24);
        inner.set_margin_start(28);
        inner.set_margin_end(28);
        card.pack_start(&inner, true, true, 0);

        let title = gtk::Label::new(Some(&tr("Initial setup")));
        title.set_xalign(0.0);
        title.style_context().add_class("setup-title");
        inner.pack_start(&title, false, false, 0);

        let description = gtk::Label::new(Some(&tr(
            "Choose the default sources and folders. You can change them later from Settings.",
        )));
        description.set_xalign(0.0);
        description.set_line_wrap(true);
        description.set_max_width_chars(72);
        description.style_context().add_class("setup-hint");
        inner.pack_start(&description, false, false, 0);

        let grid = gtk::Grid::new();
        grid.set_row_spacing(10);
        grid.set_column_spacing(16);
        grid.set_hexpand(true);
        inner.pack_start(&grid, false, false, 0);

        let camera_combo = combo();
        let resolution_combo = combo();
        let format_combo = combo();
        let mic_combo = combo();

        let initial_camera = defaults.camera_id.as_deref().unwrap_or(CAM_AUTO);
        let initial_mic = defaults.microphone_id.as_deref().unwrap_or(MIC_AUTO);
        fill_device_combo(&camera_combo, &catalog.cameras, Some(initial_camera));
        fill_device_combo(&mic_combo, &catalog.microphones, Some(initial_mic));
        populate_resolutions(
            &resolution_combo,
            catalog,
            camera_combo.active_id().as_deref(),
            defaults.resolution,
        );
        let initial_resolution = resolution_combo
            .active_id()
            .and_then(|id| parse_resolution(&id));
        populate_formats(
            &format_combo,
            catalog,
            camera_combo.active_id().as_deref(),
            initial_resolution,
            defaults.video_format.as_deref(),
        );

        attach_row(&grid, 0, &tr("Camera"), &camera_combo);
        attach_row(&grid, 1, &tr("Resolution"), &resolution_combo);
        attach_row(&grid, 2, &tr("Format"), &format_combo);
        attach_row(&grid, 3, &tr("Microphone"), &mic_combo);

        let photo_chooser = folder_chooser(&defaults.photo_dir);
        attach_row(&grid, 4, &tr("Photos folder"), photo_chooser.widget());

        let video_chooser = folder_chooser(&defaults.video_dir);
        attach_row(&grid, 5, &tr("Videos folder"), video_chooser.widget());

        let catalog_rc = Rc::new(RefCell::new(catalog.clone()));
        {
            let resolution = resolution_combo.clone();
            let format = format_combo.clone();
            let catalog = catalog_rc.clone();
            camera_combo.connect_changed(move |combo| {
                let keep = resolution
                    .active_id()
                    .and_then(|id| parse_resolution(&id));
                populate_resolutions(
                    &resolution,
                    &catalog.borrow(),
                    combo.active_id().as_deref(),
                    keep,
                );
                let current_res = resolution
                    .active_id()
                    .and_then(|id| parse_resolution(&id));
                populate_formats(
                    &format,
                    &catalog.borrow(),
                    combo.active_id().as_deref(),
                    current_res,
                    None,
                );
            });
        }
        {
            let camera = camera_combo.clone();
            let format = format_combo.clone();
            let catalog = catalog_rc.clone();
            resolution_combo.connect_changed(move |combo| {
                let current_res = combo.active_id().and_then(|id| parse_resolution(&id));
                let camera_id = camera.active_id();
                populate_formats(
                    &format,
                    &catalog.borrow(),
                    camera_id.as_deref(),
                    current_res,
                    None,
                );
            });
        }

        let start_button = gtk::Button::with_label(&tr("Start"));
        start_button.set_size_request(120, -1);
        start_button.style_context().add_class("suggested-action");
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        actions.set_halign(gtk::Align::End);
        actions.pack_end(&start_button, false, false, 0);
        inner.pack_start(&actions, false, false, 0);

        let defaults = defaults.clone();
        let on_confirm = Rc::new(on_confirm);
        {
            let camera_combo = camera_combo.clone();
            let resolution_combo = resolution_combo.clone();
            let format_combo = format_combo.clone();
            let mic_combo = mic_combo.clone();
            let photo_chooser = photo_chooser.clone();
            let video_chooser = video_chooser.clone();
            start_button.connect_clicked(move |_| {
                let mut new_settings = defaults.clone();
                new_settings.camera_id = camera_combo
                    .active_id()
                    .map(|s| s.to_string())
                    .filter(|id| id != CAM_AUTO);
                new_settings.resolution = resolution_combo
                    .active_id()
                    .and_then(|id| parse_resolution(&id));
                new_settings.video_format = format_combo
                    .active_id()
                    .map(|s| s.to_string())
                    .filter(|id| id != FORMAT_AUTO);
                new_settings.microphone_id = mic_combo
                    .active_id()
                    .map(|s| s.to_string())
                    .filter(|id| id != MIC_AUTO);
                if photo_chooser.changed() {
                    if let Some(path) = photo_chooser.file().and_then(|file| file.path()) {
                        new_settings.photo_dir = path;
                    }
                }
                if video_chooser.changed() {
                    if let Some(path) = video_chooser.file().and_then(|file| file.path()) {
                        new_settings.video_dir = path;
                    }
                }
                new_settings.sanitize();
                on_confirm(new_settings);
            });
        }

        Self {
            root: card,
            catalog: catalog_rc,
            camera_combo,
            resolution_combo,
            format_combo,
            mic_combo,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// Updates the device lists once asynchronous detection has finished,
    /// preserving the current automatic (or user-selected) choices.
    pub fn update_catalog(&self, catalog: &DeviceCatalog) {
        let keep_resolution: Option<Resolution> = self
            .resolution_combo
            .active_id()
            .and_then(|id| parse_resolution(&id));
        let selected_camera = self.camera_combo.active_id().map(|s| s.to_string());
        let selected_mic = self.mic_combo.active_id().map(|s| s.to_string());
        let selected_format = self.format_combo.active_id().map(|s| s.to_string());

        *self.catalog.borrow_mut() = catalog.clone();
        fill_device_combo(
            &self.camera_combo,
            &catalog.cameras,
            selected_camera.as_deref(),
        );
        fill_device_combo(
            &self.mic_combo,
            &catalog.microphones,
            selected_mic.as_deref(),
        );
        populate_resolutions(
            &self.resolution_combo,
            catalog,
            self.camera_combo.active_id().as_deref(),
            keep_resolution,
        );
        let current_resolution = self
            .resolution_combo
            .active_id()
            .and_then(|id| parse_resolution(&id));
        populate_formats(
            &self.format_combo,
            catalog,
            self.camera_combo.active_id().as_deref(),
            current_resolution,
            selected_format.as_deref(),
        );
    }
}
