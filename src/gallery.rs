//! Collapsible media gallery shown next to the preview.
//!
//! The list of gallery files is stored in `gallery.json` inside the XDG config
//! directory (`~/.config/easyCamera/gallery.json` by default). Entries are
//! added when photos/videos are saved and removed when they are deleted; files
//! removed externally are detected and dropped from the list on refresh.
//! Photos get a real thumbnail; videos show a themed icon. Double-clicking an
//! entry (or choosing "Open" from its context menu) opens it with the system
//! `xdg-open` command; the context menu also allows saving a copy elsewhere or
//! deleting the file.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::process::{Command, Stdio};

use gtk::gdk;
use gtk::gio::prelude::*;
use gtk::prelude::*;
use serde::{Deserialize, Serialize};

use crate::i18n::{tr, tr_args};
use crate::settings::{config_dir, Settings};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum EntryKind {
    Photo,
    Video,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredEntry {
    path: PathBuf,
    kind: EntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thumbnail: Option<PathBuf>,
}

#[derive(Default, Serialize, Deserialize)]
struct GalleryIndex {
    #[serde(default)]
    entries: Vec<StoredEntry>,
}

struct Entry {
    path: PathBuf,
    kind: EntryKind,
    size: u64,
    thumbnail: Option<PathBuf>,
}

fn gallery_file() -> PathBuf {
    config_dir().join("gallery.json")
}

fn load_index() -> GalleryIndex {
    let path = gallery_file();
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
            eprintln!(
                "File della galleria non valido ({}): {err}",
                path.display()
            );
            GalleryIndex::default()
        }),
        Err(_) => GalleryIndex::default(),
    }
}

fn save_index(index: &GalleryIndex) -> Result<(), String> {
    let path = gallery_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Impossibile creare {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(index)
        .map_err(|e| format!("Impossibile serializzare la galleria: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("Impossibile scrivere {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path)
        .map_err(|e| format!("Impossibile salvare {}: {e}", path.display()))?;
    Ok(())
}

#[derive(Clone)]
pub struct Gallery {
    panel: gtk::Box,
    title: gtk::Label,
    empty: gtk::Label,
    list: gtk::ListBox,
    /// Paths of the rows currently shown, indexed by row position.
    paths: Rc<RefCell<Vec<PathBuf>>>,
    /// Settings last used to build the list (needed to refresh after delete).
    current_settings: Rc<RefCell<Option<Settings>>>,
    /// Keeps the last context menu alive until it is closed or replaced.
    context_menu: Rc<RefCell<Option<gtk::Menu>>>,
}

impl Gallery {
    pub fn new() -> Self {
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        panel.set_widget_name("gallery_panel");
        panel.set_size_request(300, -1);

        let title = gtk::Label::new(Some(&tr("Gallery")));
        title.set_xalign(0.0);
        title.set_margin_top(12);
        title.set_margin_bottom(8);
        title.set_margin_start(14);
        title.set_margin_end(14);
        title.style_context().add_class("gallery-title");

        let empty = gtk::Label::new(Some(&tr("No photos or videos yet.")));
        empty.set_xalign(0.0);
        empty.set_line_wrap(true);
        empty.set_margin_top(8);
        empty.set_margin_bottom(8);
        empty.set_margin_start(14);
        empty.set_margin_end(14);
        empty.set_opacity(0.72);

        let list = gtk::ListBox::new();
        list.set_widget_name("gallery_list");
        list.set_selection_mode(gtk::SelectionMode::Single);
        // Activate rows on double-click (or Enter), as requested for the gallery.
        list.set_activate_on_single_click(false);
        list.set_margin_top(4);
        list.set_margin_bottom(10);
        list.set_margin_start(8);
        list.set_margin_end(8);

        let scrolled = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_hexpand(true);
        scrolled.set_vexpand(true);
        scrolled.add(&list);

        panel.pack_start(&title, false, false, 0);
        panel.pack_start(&empty, false, false, 0);
        panel.pack_start(&scrolled, true, true, 0);

        panel.hide();

        let gallery = Self {
            panel,
            title,
            empty,
            list,
            paths: Rc::new(RefCell::new(Vec::new())),
            current_settings: Rc::new(RefCell::new(None)),
            context_menu: Rc::new(RefCell::new(None)),
        };

        let activation_gallery = gallery.clone();
        gallery.list.connect_row_activated(move |list, row| {
            let index = row.index() as usize;
            let path = activation_gallery.paths.borrow().get(index).cloned();
            let Some(path) = path else {
                return;
            };
            let parent = list
                .toplevel()
                .and_then(|widget| widget.downcast::<gtk::Window>().ok());
            open_with_xdg_open(&path, parent.as_ref());
        });

        let context_gallery = gallery.clone();
        gallery.list.connect_button_press_event(move |list, event| {
            if event.event_type() == gdk::EventType::ButtonPress && event.button() == 3 {
                let (_, y) = event.position();
                let Some(row) = list.row_at_y(y.round() as i32) else {
                    return glib::Propagation::Proceed;
                };
                let index = row.index() as usize;
                let path = context_gallery.paths.borrow().get(index).cloned();
                let settings = context_gallery.current_settings.borrow().clone();
                let (Some(path), Some(settings)) = (path, settings) else {
                    return glib::Propagation::Stop;
                };
                let parent = list
                    .toplevel()
                    .and_then(|widget| widget.downcast::<gtk::Window>().ok());
                show_context_menu(parent.as_ref(), &path, &context_gallery, &settings);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });

        gallery
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.panel
    }

    pub fn set_visible(&self, visible: bool) {
        // Show/hide instantly instead of animating the width: a sliding
        // transition resizes the GL video sink every frame and leaves visual
        // artifacts along the gallery edge.
        if visible {
            self.panel.show_all();
        } else {
            self.panel.hide();
        }
    }

    fn add_entry(&self, path: &Path, kind: EntryKind, thumbnail: Option<&Path>) {
        let mut index = load_index();
        if let Some(existing) = index.entries.iter_mut().find(|entry| entry.path == path) {
            existing.kind = kind;
            existing.thumbnail = thumbnail.map(Path::to_path_buf);
        } else {
            index.entries.push(StoredEntry {
                path: path.to_path_buf(),
                kind,
                thumbnail: thumbnail.map(Path::to_path_buf),
            });
        }
        if let Err(err) = save_index(&index) {
            eprintln!("Impossibile aggiornare {}: {err}", gallery_file().display());
        }
    }

    pub fn add_photo(&self, path: &Path) {
        self.add_entry(path, EntryKind::Photo, None);
    }

    pub fn add_video(&self, path: &Path, thumbnail: Option<&Path>) {
        self.add_entry(path, EntryKind::Video, thumbnail);
    }

    pub fn remove_entry(&self, path: &Path) {
        let mut index = load_index();
        let mut thumbnails = Vec::new();
        let before = index.entries.len();
        index.entries.retain(|entry| {
            if entry.path == path {
                if let Some(thumbnail) = &entry.thumbnail {
                    thumbnails.push(thumbnail.clone());
                }
                false
            } else {
                true
            }
        });
        if index.entries.len() != before {
            for thumbnail in thumbnails {
                let _ = fs::remove_file(thumbnail);
            }
            if let Err(err) = save_index(&index) {
                eprintln!("Impossibile aggiornare {}: {err}", gallery_file().display());
            }
        }
    }

    /// Rebuilds the list from `gallery.json`, dropping entries whose files no
    /// longer exist (the user may have deleted them outside the application).
    pub fn refresh(&self, settings: &Settings) {
        self.title.set_text(&tr("Gallery"));
        self.empty.set_text(&tr("No photos or videos yet."));
        self.paths.borrow_mut().clear();
        *self.current_settings.borrow_mut() = Some(settings.clone());

        for child in self.list.children() {
            self.list.remove(&child);
        }

        let loaded = load_index();
        let mut cleaned = GalleryIndex::default();
        let mut entries = Vec::new();
        let mut changed = false;
        for mut stored in loaded.entries {
            match fs::metadata(&stored.path) {
                Ok(metadata) if metadata.is_file() => {
                    if let Some(thumbnail) = &stored.thumbnail {
                        if !thumbnail.is_file() {
                            stored.thumbnail = None;
                            changed = true;
                        }
                    }
                    entries.push(Entry {
                        path: stored.path.clone(),
                        kind: stored.kind,
                        size: metadata.len(),
                        thumbnail: stored.thumbnail.clone(),
                    });
                    cleaned.entries.push(stored);
                }
                _ => {
                    if let Some(thumbnail) = &stored.thumbnail {
                        let _ = fs::remove_file(thumbnail);
                    }
                    changed = true;
                }
            }
        }
        if changed {
            if let Err(err) = save_index(&cleaned) {
                eprintln!("Impossibile aggiornare {}: {err}", gallery_file().display());
            }
        }

        // Newest captures are appended to the index: show them first.
        entries.reverse();
        entries.truncate(200);

        self.empty.set_visible(entries.is_empty());
        for entry in &entries {
            self.paths.borrow_mut().push(entry.path.clone());
            self.list.add(&build_row(entry));
        }
        self.list.show_all();
    }
}

fn build_row(entry: &Entry) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_activatable(true);
    row.set_tooltip_text(Some(&entry.path.to_string_lossy()));

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.set_margin_top(7);
    content.set_margin_bottom(7);
    content.set_margin_start(8);
    content.set_margin_end(8);

    let thumbnail = thumbnail(entry);
    thumbnail.set_size_request(96, 64);
    thumbnail.set_valign(gtk::Align::Center);
    content.pack_start(&thumbnail, false, false, 0);

    let text = gtk::Box::new(gtk::Orientation::Vertical, 3);
    text.set_valign(gtk::Align::Center);
    text.set_hexpand(true);

    let name = entry
        .path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| entry.path.to_string_lossy().to_string());
    let name_label = gtk::Label::new(Some(&name));
    name_label.set_xalign(0.0);
    name_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    name_label.set_max_width_chars(28);

    let kind = match entry.kind {
        EntryKind::Photo => tr("Photo"),
        EntryKind::Video => tr("Video"),
    };
    let detail = gtk::Label::new(Some(&format!("{kind} · {}", format_size(entry.size))));
    detail.set_xalign(0.0);
    detail.set_opacity(0.72);

    text.pack_start(&name_label, false, false, 0);
    text.pack_start(&detail, false, false, 0);
    content.pack_start(&text, true, true, 0);

    row.add(&content);

    row
}

fn open_with_xdg_open(path: &Path, parent: Option<&gtk::Window>) {
    let result = Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Err(err) = result {
        show_error(
            parent,
            &tr_args(
                "Could not open the file: {err}",
                &[("{err}", err.to_string())],
            ),
        );
    }
}

fn show_context_menu(
    parent: Option<&gtk::Window>,
    path: &Path,
    gallery: &Gallery,
    settings: &Settings,
) {
    let menu = gtk::Menu::new();

    let open_item = gtk::MenuItem::with_label(&tr("Open"));
    {
        let path = path.to_path_buf();
        let parent = parent.cloned();
        open_item.connect_activate(move |_| {
            open_with_xdg_open(&path, parent.as_ref());
        });
    }
    menu.append(&open_item);

    let save_item = gtk::MenuItem::with_label(&tr("Save As…"));
    {
        let path = path.to_path_buf();
        let parent = parent.cloned();
        save_item.connect_activate(move |_| {
            save_copy_as(&path, parent.as_ref());
        });
    }
    menu.append(&save_item);

    menu.append(&gtk::SeparatorMenuItem::new());

    let delete_item = gtk::MenuItem::with_label(&tr("Delete"));
    {
        let path = path.to_path_buf();
        let parent = parent.cloned();
        let gallery = gallery.clone();
        let settings = settings.clone();
        delete_item.connect_activate(move |_| {
            if confirm_delete(&path, parent.as_ref()) {
                if let Err(err) = std::fs::remove_file(&path) {
                    show_error(
                        parent.as_ref(),
                        &tr_args(
                            "Could not delete the file: {err}",
                            &[("{err}", err.to_string())],
                        ),
                    );
                } else {
                    gallery.remove_entry(&path);
                    gallery.refresh(&settings);
                }
            }
        });
    }
    menu.append(&delete_item);

    *gallery.context_menu.borrow_mut() = Some(menu.clone());
    menu.show_all();
    menu.popup_at_pointer(None);
}

fn save_copy_as(path: &Path, parent: Option<&gtk::Window>) {
    let title = tr("Save As…");
    let accept = tr("Save");
    let cancel = tr("Cancel");
    let chooser = gtk::FileChooserNative::new(
        Some(&title),
        parent,
        gtk::FileChooserAction::Save,
        Some(&accept),
        Some(&cancel),
    );
    chooser.set_do_overwrite_confirmation(true);
    if let Some(name) = path.file_name() {
        chooser.set_current_name(&name.to_string_lossy());
    }
    if let Some(dir) = path.parent() {
        if dir.is_dir() {
            chooser.set_current_folder(dir);
        }
    }

    let target = if chooser.run() == gtk::ResponseType::Accept {
        chooser.filename()
    } else {
        None
    };
    chooser.hide();

    let Some(target) = target else {
        return;
    };
    if target == path {
        return;
    }
    if let Err(err) = std::fs::copy(path, &target) {
        show_error(
            parent,
            &tr_args(
                "Could not save the file: {err}",
                &[("{err}", err.to_string())],
            ),
        );
    }
}

fn confirm_delete(path: &Path, parent: Option<&gtk::Window>) -> bool {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());
    let dialog = gtk::MessageDialog::builder()
        .message_type(gtk::MessageType::Question)
        .buttons(gtk::ButtonsType::None)
        .text(tr_args("Delete “{name}”?", &[("{name}", name)]))
        .secondary_text(tr("This action cannot be undone."))
        .build();
    if let Some(parent) = parent {
        dialog.set_transient_for(Some(parent));
    }
    dialog.set_modal(true);
    dialog.add_button(&tr("Cancel"), gtk::ResponseType::Cancel);
    dialog.add_button(&tr("Delete"), gtk::ResponseType::Yes);
    dialog.set_default_response(gtk::ResponseType::Cancel);
    dialog.show_all();
    let response = dialog.run();
    dialog.close();
    response == gtk::ResponseType::Yes
}

fn show_error(parent: Option<&gtk::Window>, message: &str) {
    let dialog = gtk::MessageDialog::builder()
        .message_type(gtk::MessageType::Error)
        .buttons(gtk::ButtonsType::Close)
        .text(tr("Error"))
        .secondary_text(message)
        .build();
    if let Some(parent) = parent {
        dialog.set_transient_for(Some(parent));
    }
    dialog.set_modal(true);
    dialog.connect_response(|d, _| d.close());
    dialog.show_all();
    dialog.present();
}

fn thumbnail(entry: &Entry) -> gtk::Widget {
    match entry.kind {
        EntryKind::Photo => {
            if let Ok(pixbuf) = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&entry.path, 192, 128, true)
            {
                return gtk::Image::from_pixbuf(Some(&pixbuf)).upcast();
            }
            gtk::Image::from_icon_name(Some("image-x-generic"), gtk::IconSize::LargeToolbar).upcast()
        }
        EntryKind::Video => {
            let image = entry
                .thumbnail
                .as_ref()
                .and_then(|thumbnail| {
                    gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(thumbnail, 192, 128, true).ok()
                })
                .map(|pixbuf| gtk::Image::from_pixbuf(Some(&pixbuf)))
                .unwrap_or_else(|| {
                    gtk::Image::from_icon_name(Some("video-x-generic"), gtk::IconSize::LargeToolbar)
                });
            let overlay = gtk::Overlay::new();
            overlay.add(&image);
            let play = gtk::EventBox::new();
            play.set_widget_name("gallery_play");
            play.set_size_request(32, 32);
            play.set_halign(gtk::Align::Center);
            play.set_valign(gtk::Align::Center);
            let glyph = gtk::Label::new(None);
            glyph.set_markup("<span foreground=\"#ffffff\" size=\"large\">▶</span>");
            glyph.set_halign(gtk::Align::Center);
            glyph.set_valign(gtk::Align::Center);
            play.add(&glyph);
            overlay.add_overlay(&play);
            overlay.set_overlay_pass_through(&play, true);
            overlay.upcast()
        }
    }
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    let bytes = bytes as f64;
    if bytes >= MB {
        format!("{:.1} MB", bytes / MB)
    } else if bytes >= KB {
        format!("{:.0} kB", bytes / KB)
    } else {
        format!("{bytes:.0} B")
    }
}
