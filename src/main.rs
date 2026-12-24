#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use gtk::prelude::*;
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};
#[cfg(unix)]
use std::{path::PathBuf, process::Command};

mod animated;
mod annotation;
mod clipboard;
mod disk_cache;
mod editor;
mod grid;
mod media;
mod png;
mod rotation;
mod rotation_ui;
mod slideshow;
#[cfg(unix)]
mod update;
mod video;
mod viewport;

const VERSION: &str = env!("CARGO_PKG_VERSION");

enum Source {
    File(gio::File),
    Clipboard(gtk::gdk::Texture),
}

#[cfg(test)]
static TEST_MAIN_CONTEXT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn show_thumbnail_menu(
    ui: &Rc<rotation_ui::RotationUi>,
    parent: &impl IsA<gtk::Widget>,
    position: (i32, i32),
    files: Vec<gio::File>,
) {
    if files.is_empty() {
        return;
    }
    let menu = gtk::Popover::new();
    menu.set_parent(parent);
    let entries = gtk::Box::new(gtk::Orientation::Vertical, 0);
    entries.append(&gtk::Label::new(Some(&format!("{} selected", files.len()))));
    for (label, turns) in [("Rotate Left", 3), ("Rotate Right", 1), ("Rotate 180°", 2)] {
        let button = gtk::Button::with_label(label);
        let ui = ui.clone();
        let files = files.clone();
        let menu = menu.downgrade();
        button.connect_clicked(move |_| {
            if let Some(menu) = menu.upgrade() {
                menu.popdown();
            }
            ui.rotate(files.clone(), turns);
        });
        entries.append(&button);
    }
    menu.set_child(Some(&entries));
    let weak_menu = menu.downgrade();
    let menu_open = ui.state.borrow().thumbnail_menu_open.clone();
    menu_open.set(true);
    menu.connect_closed(move |_| {
        menu_open.set(false);
        if let Some(menu) = weak_menu.upgrade() {
            menu.unparent();
        }
    });
    menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(
        position.0, position.1, 1, 1,
    )));
    menu.popup();
}

fn load_settings() -> glib::KeyFile {
    let settings = glib::KeyFile::new();
    let _ = settings.load_from_file(
        glib::user_config_dir().join("flick/settings.ini"),
        glib::KeyFileFlags::KEEP_COMMENTS,
    );
    settings
}

fn save_settings(edit: impl FnOnce(&glib::KeyFile)) {
    let directory = glib::user_config_dir().join("flick");
    if let Err(error) = std::fs::create_dir_all(&directory) {
        eprintln!("Could not save Flick settings: {error}");
        return;
    }
    let settings = load_settings();
    edit(&settings);
    if let Err(error) = settings.save_to_file(directory.join("settings.ini")) {
        eprintln!("Could not save Flick settings: {error}");
    }
}

fn save_filmstrip_settings(visible: bool, height: i32) {
    save_settings(|settings| {
        settings.set_boolean("Filmstrip", "visible", visible);
        settings.set_integer("Filmstrip", "height", height);
    });
}

fn save_grid_size(height: i32) {
    save_settings(|settings| settings.set_integer("Grid", "height", height));
}

#[derive(Default)]
struct State {
    images: Vec<gio::File>,
    clipboard_image: Option<gtk::gdk::Texture>,
    current: usize,
    selection: Option<gtk::MultiSelection>,
    selection_anchor: Option<String>,
    batch_selection: bool,
    thumbnail_menu_open: Rc<Cell<bool>>,
    pending: HashMap<String, rotation_ui::Pending>,
    folder_generation: u64,
    loader: Rc<media::Loader>,
    display_cancel: Option<gio::Cancellable>,
    display_generation: u64,
    display_ready: bool,
    display_hidden: bool,
    editor: Option<Rc<editor::Session>>,
    displayed_uri: Option<String>,
    slideshow: Option<Rc<slideshow::Slideshow>>,
    animation: Option<animated::Playback>,
    animation_frame: Option<gtk::gdk_pixbuf::Pixbuf>,
    zoom: Rc<Cell<f64>>,
    preload_cancel: HashMap<String, gio::Cancellable>,
    direction: isize,
    strip: Option<glib::WeakRef<gtk::ListView>>,
    strip_viewport: Option<glib::WeakRef<gtk::ScrolledWindow>>,
    strip_animation: Rc<Cell<u64>>,
    tiles: Rc<RefCell<Vec<glib::WeakRef<gtk::ListItem>>>>,
    folder_entries: Vec<FolderEntry>,
    image_model: Option<gtk::StringList>,
    grid_model: Option<gtk::StringList>,
    folder_task: Option<glib::JoinHandle<()>>,
    scan_folder: Option<gio::File>,
    retry_button: Option<glib::WeakRef<gtk::Button>>,
    scan_message: Option<glib::WeakRef<gtk::Label>>,
}

impl State {
    fn current_file(&self) -> Option<gio::File> {
        self.images.get(self.current).cloned()
    }

    fn suspend_display(&mut self) {
        self.display_hidden = true;
        self.display_generation = self.display_generation.wrapping_add(1);
        if let Some(cancel) = self.display_cancel.take() {
            cancel.cancel();
        }
        self.animation.take();
        self.animation_frame.take();
        for (_, cancel) in self.preload_cancel.drain() {
            cancel.cancel();
        }
    }

    fn editing(&self) -> bool {
        self.editor.is_some() || self.clipboard_image.is_some() || !self.pending.is_empty()
    }

    fn step(&mut self, direction: isize) -> bool {
        let Some(index) = self.current.checked_add_signed(direction) else {
            return false;
        };
        if index >= self.images.len() {
            return false;
        }
        self.current = index;
        true
    }
}

fn navigate(
    state: &Rc<RefCell<State>>,
    picture: &gtk::Picture,
    label: &gtk::Label,
    direction: isize,
) {
    let changed = {
        let mut state = state.borrow_mut();
        state.direction = direction;
        state.step(direction)
    };
    if changed {
        show(state, picture, label);
    }
}

fn is_image(name: &str) -> bool {
    name.rsplit('.')
        .next()
        .map(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "jpg"
                    | "jpeg"
                    | "png"
                    | "gif"
                    | "webp"
                    | "bmp"
                    | "tif"
                    | "tiff"
                    | "svg"
                    | "avif"
                    | "heic"
                    | "jxl"
            )
        })
        .unwrap_or(false)
}

fn is_video(name: &str) -> bool {
    name.rsplit('.').next().is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "mp4" | "m4v" | "mkv" | "webm" | "mov" | "avi" | "ogv" | "mpeg" | "mpg"
        )
    })
}

fn neighboring_images(state: &State) -> Vec<gio::File> {
    let direction = if state.direction < 0 { -1 } else { 1 };
    [direction, -direction, direction * 2, -direction * 2]
        .into_iter()
        .filter_map(|offset| state.current.checked_add_signed(offset))
        .filter_map(|index| state.images.get(index).cloned())
        .collect()
}

fn retain_preloads(preloads: &mut HashMap<String, gio::Cancellable>, files: &[gio::File]) {
    let nearby: HashSet<_> = files.iter().map(|file| file.uri().to_string()).collect();
    preloads.retain(|uri, cancel| {
        if !nearby.contains(uri) {
            cancel.cancel();
            false
        } else {
            !cancel.is_cancelled()
        }
    });
}

fn preload_neighbors(state: &Rc<RefCell<State>>) {
    if state.borrow().display_hidden {
        return;
    }
    let (loader, files) = {
        let mut state = state.borrow_mut();
        let files = neighboring_images(&state);
        retain_preloads(&mut state.preload_cancel, &files);
        (state.loader.clone(), files)
    };
    for file in files {
        let uri = file.uri().to_string();
        if state.borrow().preload_cancel.contains_key(&uri) || loader.has_cached_display(&uri) {
            continue;
        }
        let cancel = gio::Cancellable::new();
        state
            .borrow_mut()
            .preload_cancel
            .insert(uri.clone(), cancel.clone());
        let state = Rc::downgrade(state);
        let token = cancel.clone();
        loader.preload_display(file, cancel, move || {
            if let Some(state) = state.upgrade() {
                let mut state = state.borrow_mut();
                if state.preload_cancel.get(&uri) == Some(&token) {
                    state.preload_cancel.remove(&uri);
                }
            }
        });
    }
}

fn visible_scroll_target(
    current: f64,
    lower: f64,
    upper: f64,
    page: f64,
    left: f64,
    right: f64,
) -> f64 {
    let margin = 8.0_f64.min(page / 4.0);
    let delta = if left < margin {
        left - margin
    } else if right > page - margin {
        right - (page - margin)
    } else {
        0.0
    };
    (current + delta).clamp(lower, (upper - page).max(lower))
}

fn update_current_tile(state: &Rc<RefCell<State>>) {
    let (strip, viewport, index, tiles, animation) = {
        let state = state.borrow();
        (
            state.strip.as_ref().and_then(|weak| weak.upgrade()),
            state
                .strip_viewport
                .as_ref()
                .and_then(|weak| weak.upgrade()),
            state.current as u32,
            state.tiles.clone(),
            state.strip_animation.clone(),
        )
    };
    let mut selected = None;
    for item in tiles.borrow().iter().filter_map(|item| item.upgrade()) {
        if let Some(picture) = item.child().and_downcast::<gtk::Picture>() {
            if item.item().is_some() && item.position() == index {
                picture.add_css_class("flick-current");
                selected = Some(picture);
            } else {
                picture.remove_css_class("flick-current");
            }
        }
    }
    let serial = animation.get().wrapping_add(1);
    animation.set(serial);
    let (Some(strip), Some(viewport)) = (strip, viewport) else {
        return;
    };
    if !viewport.is_visible() || index >= strip.model().map(|model| model.n_items()).unwrap_or(0) {
        return;
    }
    let Some(bounds) = selected.and_then(|picture| picture.compute_bounds(&viewport)) else {
        strip.scroll_to(index, gtk::ListScrollFlags::NONE, None);
        return;
    };
    // Recycled tiles can be bound but not allocated yet, especially just
    // after the strip becomes visible again. Ask GTK to realize those tiles.
    if bounds.width() < 16.0 || bounds.height() < 16.0 {
        strip.scroll_to(index, gtk::ListScrollFlags::NONE, None);
        return;
    }
    let adjustment = viewport.hadjustment();
    let start = adjustment.value();
    let target = visible_scroll_target(
        start,
        adjustment.lower(),
        adjustment.upper(),
        adjustment.page_size(),
        bounds.x() as f64,
        (bounds.x() + bounds.width()) as f64,
    );
    if (target - start).abs() < 0.5 {
        return;
    }
    let animations_enabled =
        gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
    if !animations_enabled {
        adjustment.set_value(target);
        return;
    }
    let started = std::time::Instant::now();
    let last_value = Cell::new(start);
    viewport.add_tick_callback(move |_, _| {
        if animation.get() != serial {
            return glib::ControlFlow::Break;
        }
        // A wheel, touchpad or scrollbar movement belongs to the user.
        if (adjustment.value() - last_value.get()).abs() > 3.0 {
            return glib::ControlFlow::Break;
        }
        let enabled =
            gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
        let t = if enabled {
            (started.elapsed().as_secs_f64() / 0.14).min(1.0)
        } else {
            1.0
        };
        let eased = 1.0 - (1.0 - t).powi(3);
        let next = start + (target - start) * eased;
        adjustment.set_value(next);
        last_value.set(adjustment.value());
        if t >= 1.0 {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

fn sync_thumbnail_selection(state: &Rc<RefCell<State>>) {
    let (selection, index) = {
        let mut state = state.borrow_mut();
        if state.batch_selection {
            return;
        }
        state.selection_anchor = state
            .images
            .get(state.current)
            .map(|file| file.uri().to_string());
        (state.selection.clone(), state.current as u32)
    };
    if let Some(selection) = selection {
        if index < selection.n_items() {
            selection.select_item(index, true);
        }
    }
}

fn connection_error(native: bool, error: &glib::Error) -> bool {
    use gio::IOErrorEnum as Io;
    let connectivity = [
        Io::NotMounted,
        Io::Closed,
        Io::TimedOut,
        Io::HostNotFound,
        Io::HostUnreachable,
        Io::NetworkUnreachable,
        Io::ConnectionRefused,
        Io::BrokenPipe,
        Io::NotConnected,
        Io::DbusError,
    ];
    connectivity.iter().any(|kind| error.matches(*kind)) || (!native && error.matches(Io::Failed))
}

fn folder_open_error(label: &gtk::Label, detail: &str) {
    label.set_label("Cannot open folder");
    label.set_tooltip_text(Some(detail));
    let parent = label.root().and_downcast::<gtk::Window>();
    gtk::AlertDialog::builder()
        .message("Cannot open folder")
        .detail(detail)
        .build()
        .show(parent.as_ref());
}

async fn original_folder(image: &gio::File) -> Result<gio::File, String> {
    let folder = image
        .parent()
        .ok_or("The image has no containing folder.")?;
    let info = folder
        .query_info_future(
            "standard::type",
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await
        .map_err(|error| format!("The image’s folder is unavailable. {error}"))?;
    if folder.is_native() && info.file_type() != gio::FileType::Directory {
        return Err("The image’s original folder no longer exists.".into());
    }
    Ok(folder)
}

async fn open_image_folder(image: &gio::File) -> Result<(), String> {
    // Windows can select the file directly without a default app for inode/directory.
    if cfg!(windows) && image.is_native() {
        let launcher = gtk::FileLauncher::new(Some(image));
        if launcher
            .open_containing_folder_future(None::<&gtk::Window>)
            .await
            .is_ok()
        {
            return Ok(());
        }

        // If the image has moved, its original folder may still be available.
        let folder = original_folder(image).await?;
        return gtk::FileLauncher::new(Some(&folder))
            .launch_future(None::<&gtk::Window>)
            .await
            .map_err(|error| format!("File Explorer could not open the folder. {error}"));
    }

    let folder = original_folder(image).await?;
    gio::AppInfo::launch_default_for_uri_future(&folder.uri(), None::<&gio::AppLaunchContext>)
        .await
        .map_err(|error| error.to_string())
}

fn start_animation(
    state: &Rc<RefCell<State>>,
    picture: &gtk::Picture,
    file: gio::File,
    generation: u64,
) {
    let is_png = file.basename().is_some_and(|name| {
        name.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    });
    if is_png && !state.borrow().loader.is_animated_png(file.uri().as_str()) {
        return;
    }
    let Some(playback) = animated::start(file) else {
        return;
    };
    state.borrow_mut().animation = Some(playback);
    let state = Rc::downgrade(state);
    let picture = picture.downgrade();
    glib::timeout_add_local(std::time::Duration::from_millis(20), move || {
        let (Some(state), Some(picture)) = (state.upgrade(), picture.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        let mut state = state.borrow_mut();
        if state.display_generation != generation {
            return glib::ControlFlow::Break;
        }
        let Some(playback) = state.animation.as_ref() else {
            return glib::ControlFlow::Break;
        };
        match playback.frames.try_recv() {
            Ok(frame) => {
                let image = frame.into_pixbuf();
                picture.set_paintable(Some(&gtk::gdk::Texture::for_pixbuf(&image)));
                state.animation_frame = Some(image);
                glib::ControlFlow::Continue
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                state.animation.take();
                glib::ControlFlow::Break
            }
        }
    });
}

fn stop_slideshow(state: &Rc<RefCell<State>>) {
    let slideshow = state.borrow().slideshow.clone();
    if let Some(slideshow) = slideshow {
        slideshow.stop();
    }
}

fn display_resolved(state: &Rc<RefCell<State>>) {
    let slideshow = {
        let mut state = state.borrow_mut();
        state.display_ready = true;
        state.slideshow.clone()
    };
    if let Some(slideshow) = slideshow {
        slideshow.restart_timer();
    }
}

fn show(state: &Rc<RefCell<State>>, picture: &gtk::Picture, label: &gtk::Label) {
    if state.borrow().display_hidden {
        return;
    }
    let (file, pending, loader, generation, cancel) = {
        let mut state = state.borrow_mut();
        let Some(file) = state.current_file() else {
            return;
        };
        let uri = file.uri().to_string();
        if state.displayed_uri.as_deref() != Some(&uri) {
            state.zoom.set(1.0);
            picture.set_size_request(-1, -1);
            state.displayed_uri = Some(uri.clone());
        }
        if let Some(cancel) = state.display_cancel.take() {
            cancel.cancel();
        }
        state.animation.take();
        state.animation_frame.take();
        let nearby = neighboring_images(&state);
        retain_preloads(&mut state.preload_cancel, &nearby);
        state.display_generation = state.display_generation.wrapping_add(1);
        state.display_ready = false;
        let generation = state.display_generation;
        let pending = state.pending.get(&uri).and_then(|edit| edit.texture());
        let cancel = gio::Cancellable::new();
        state.display_cancel = Some(cancel.clone());
        (file, pending, state.loader.clone(), generation, cancel)
    };
    let slideshow = state.borrow().slideshow.clone();
    if let Some(slideshow) = slideshow {
        slideshow.image_changed(&file);
    }
    sync_thumbnail_selection(state);
    update_current_tile(state);
    let name = file
        .basename()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    label.set_label(&name);
    label.set_tooltip_text(None);
    if let Some(texture) = pending {
        picture.set_paintable(Some(&texture));
        display_resolved(state);
        return;
    }
    let uri = file.uri().to_string();
    if let Some(texture) = loader.cached_display(&uri) {
        picture.set_paintable(Some(&texture));
        preload_neighbors(state);
        start_animation(state, picture, file, generation);
        display_resolved(state);
        return;
    }
    if let Some(texture) = loader.cached_thumbnail(&uri) {
        picture.set_paintable(Some(&texture));
    } else {
        picture.set_paintable(None::<&gtk::gdk::Paintable>);
    }
    label.set_label(&format!("{name} — Loading…"));
    let state = state.clone();
    let picture = picture.clone();
    let label = label.clone();
    let native = file.is_native();
    let animation_file = file.clone();
    loader.read_display(file, cancel, move |result| {
        if state.borrow().display_generation != generation {
            return;
        }
        match result {
            Ok(texture) => {
                picture.set_paintable(Some(&texture));
                label.set_label(&name);
                preload_neighbors(&state);
                start_animation(&state, &picture, animation_file, generation);
            }
            Err(error) => {
                picture.set_paintable(None::<&gtk::gdk::Paintable>);
                label.set_label(&format!("Cannot open {name}: {error}"));
                if connection_error(native, &error) {
                    set_scan_error(&state, Some(&error.to_string()));
                }
            }
        }
        display_resolved(&state);
    });
}

struct FolderEntry {
    key: glib::FilenameCollationKey,
    uri: String,
    file: gio::File,
    image: bool,
}

impl FolderEntry {
    fn new(file: gio::File) -> Self {
        let name = file.basename().unwrap_or_default();
        let name = name.to_string_lossy();
        Self {
            key: glib::FilenameCollationKey::from(&name),
            uri: file.uri().to_string(),
            image: is_image(&name),
            file,
        }
    }
}

fn insert_folder_batch(
    entries: &mut Vec<FolderEntry>,
    additions: Vec<gio::File>,
) -> (Insertions, Insertions) {
    let compare =
        |a: &FolderEntry, b: &FolderEntry| a.key.cmp(&b.key).then_with(|| a.uri.cmp(&b.uri));
    let mut additions: Vec<_> = additions.into_iter().map(FolderEntry::new).collect();
    additions.sort_by(&compare);
    additions.dedup_by(|a, b| compare(a, b).is_eq());

    // Merge each sorted batch in one pass. Recounting all preceding images for
    // every new entry makes a large mixed folder increasingly expensive.
    let mut old = std::mem::take(entries).into_iter().peekable();
    let mut new = additions.into_iter().peekable();
    let mut merged = Vec::with_capacity(old.len() + new.len());
    let mut image_count = 0u32;
    let mut media_insertions = Vec::new();
    let mut image_insertions = Vec::new();
    loop {
        match (old.peek(), new.peek()) {
            (Some(existing), Some(addition)) if compare(existing, addition).is_le() => {
                if compare(existing, addition).is_eq() {
                    new.next();
                }
                let entry = old.next().unwrap();
                image_count += u32::from(entry.image);
                merged.push(entry);
            }
            (_, Some(_)) => {
                let entry = new.next().unwrap();
                media_insertions.push((merged.len() as u32, entry.uri.clone()));
                if entry.image {
                    image_insertions.push((image_count, entry.uri.clone()));
                    image_count += 1;
                }
                merged.push(entry);
            }
            (Some(_), None) => {
                let entry = old.next().unwrap();
                image_count += u32::from(entry.image);
                merged.push(entry);
            }
            (None, None) => break,
        }
    }
    *entries = merged;
    (media_insertions, image_insertions)
}

fn splice_insertions(model: &gtk::StringList, insertions: Vec<(u32, String)>) {
    let mut insertions = insertions.into_iter().peekable();
    while let Some((start, first)) = insertions.next() {
        let mut values = vec![first];
        while insertions
            .peek()
            .is_some_and(|(position, _)| *position == start + values.len() as u32)
        {
            values.push(insertions.next().unwrap().1);
        }
        let refs: Vec<_> = values.iter().map(String::as_str).collect();
        model.splice(start, 0, &refs);
    }
}

type Insertions = Vec<(u32, String)>;

impl State {
    fn merge_entries(
        &mut self,
        additions: Vec<gio::File>,
    ) -> Option<(Insertions, Insertions, bool)> {
        let current_uri = self.images.get(self.current).map(gio::File::uri);
        let old_current = self.current;
        let (media_insertions, image_insertions) =
            insert_folder_batch(&mut self.folder_entries, additions);
        if media_insertions.is_empty() {
            return None;
        }
        self.images = self
            .folder_entries
            .iter()
            .filter(|entry| entry.image)
            .map(|entry| entry.file.clone())
            .collect();
        self.current = current_uri
            .and_then(|uri| self.images.iter().position(|entry| entry.uri() == uri))
            .unwrap_or(0);
        Some((
            media_insertions,
            image_insertions,
            old_current != self.current,
        ))
    }
}

fn merge_folder_files(state: &Rc<RefCell<State>>, additions: Vec<gio::File>) {
    let (
        media_insertions,
        image_insertions,
        image_model,
        grid_model,
        current_changed,
        selected_ready,
    ) = {
        let mut state = state.borrow_mut();
        let Some((media_insertions, image_insertions, current_changed)) =
            state.merge_entries(additions)
        else {
            return;
        };
        (
            media_insertions,
            image_insertions,
            state.image_model.clone(),
            state.grid_model.clone(),
            current_changed,
            state.images.get(state.current).is_some_and(|file| {
                let uri = file.uri();
                state
                    .pending
                    .get(uri.as_str())
                    .and_then(|edit| edit.texture())
                    .is_some()
                    || state.loader.has_cached_display(uri.as_str())
            }),
        )
    };
    if let Some(model) = image_model {
        splice_insertions(&model, image_insertions);
    }
    if let Some(model) = grid_model {
        splice_insertions(&model, media_insertions);
    }
    if current_changed {
        sync_thumbnail_selection(state);
        update_current_tile(state);
    }
    let slideshow = state.borrow().slideshow.clone();
    if let Some(slideshow) = slideshow {
        slideshow.refresh();
    }
    if selected_ready {
        preload_neighbors(state);
    }
}

fn set_scan_error(state: &Rc<RefCell<State>>, error: Option<&str>) {
    let state = state.borrow();
    if let Some(button) = state
        .retry_button
        .as_ref()
        .and_then(|button| button.upgrade())
    {
        button.set_visible(error.is_some());
    }
    if let Some(label) = state
        .scan_message
        .as_ref()
        .and_then(|label| label.upgrade())
    {
        label.set_visible(error.is_some());
        if let Some(error) = error {
            label.set_label(&format!("Folder unavailable: {error}"));
        }
    }
}

fn show_saved_image(
    ui: &rotation_ui::RotationUi,
    model: &gtk::StringList,
    save_clipboard: &gtk::Button,
    target: gio::File,
) {
    save_clipboard.set_visible(false);
    let same_folder = target
        .parent()
        .zip(ui.state.borrow().scan_folder.clone())
        .is_some_and(|(a, b)| a.equal(&b));
    if !same_folder {
        open_file(
            target,
            ui.state.clone(),
            ui.picture.clone(),
            ui.label.clone(),
            model.clone(),
        );
        return;
    }
    let uri = target.uri();
    ui.state.borrow().loader.forget_revision(&uri);
    merge_folder_files(&ui.state, vec![target.clone()]);
    {
        let mut state = ui.state.borrow_mut();
        if let Some(index) = state.images.iter().position(|f| f.equal(&target)) {
            state.current = index;
            state.batch_selection = false;
        }
    }
    show(&ui.state, &ui.picture, &ui.label);
    for item in ui.items.borrow().iter().filter_map(|weak| weak.upgrade()) {
        if item.position() < model.n_items() && model.string(item.position()).as_ref() == Some(&uri)
        {
            media::bind_thumbnail(
                &item,
                &ui.state,
                &ui.thumbnail_tasks,
                ui.thumbnails_visible.get(),
            );
        }
    }
}

fn open_file(
    file: gio::File,
    state: Rc<RefCell<State>>,
    picture: gtk::Picture,
    label: gtk::Label,
    model: gtk::StringList,
) {
    open_location(file, false, state, picture, label, model);
}

fn open_location(
    file: gio::File,
    directory: bool,
    state: Rc<RefCell<State>>,
    picture: gtk::Picture,
    label: gtk::Label,
    model: gtk::StringList,
) {
    stop_slideshow(&state);
    let folder = if directory {
        Some(file.clone())
    } else {
        file.parent()
    };
    let generation = {
        let mut s = state.borrow_mut();
        if let Some(task) = s.folder_task.take() {
            task.abort();
        }
        s.clipboard_image = None;
        if directory {
            s.animation.take();
            s.animation_frame.take();
            if let Some(cancel) = s.display_cancel.take() {
                cancel.cancel();
            }
            for (_, cancel) in s.preload_cancel.drain() {
                cancel.cancel();
            }
            s.display_generation = s.display_generation.wrapping_add(1);
        }
        s.images = if directory {
            Vec::new()
        } else {
            vec![file.clone()]
        };
        s.selection_anchor = (!directory).then(|| file.uri().to_string());
        s.batch_selection = false;
        s.folder_entries = if directory {
            Vec::new()
        } else {
            vec![FolderEntry::new(file.clone())]
        };
        s.scan_folder = folder.clone();
        s.current = 0;
        s.displayed_uri = None;
        s.display_ready = false;
        s.folder_generation = s.folder_generation.wrapping_add(1);
        s.folder_generation
    };
    set_scan_error(&state, None);
    let initial_uri = file.uri();
    let initial = if directory {
        vec![]
    } else {
        vec![initial_uri.as_str()]
    };
    model.splice(0, model.n_items(), &initial);
    if let Some(grid_model) = &state.borrow().grid_model {
        grid_model.splice(0, grid_model.n_items(), &initial);
    }
    if !directory {
        state.borrow().loader.forget_revision(&initial_uri);
        picture.set_file(None::<&gio::File>);
        show(&state, &picture, &label);
    } else {
        picture.set_paintable(None::<&gtk::gdk::Paintable>);
    }
    let slideshow = state.borrow().slideshow.clone();
    if let Some(slideshow) = slideshow {
        slideshow.refresh();
    }
    let Some(parent) = folder else { return };
    let task_state = state.clone();
    let task = glib::MainContext::default().spawn_local(async move {
        let enumerator = match parent.enumerate_children_future(
            "standard::name,standard::type,standard::size,time::modified,time::modified-usec,etag::value",
            gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT,
        ).await {
            Ok(enumerator) => enumerator,
            Err(error) => { if task_state.borrow().folder_generation == generation { set_scan_error(&task_state, Some(&error.to_string())); } return; }
        };
        loop {
            let batch = match enumerator.next_files_future(128, glib::Priority::DEFAULT).await {
                Ok(batch) => batch,
                Err(error) => { if task_state.borrow().folder_generation == generation { set_scan_error(&task_state, Some(&error.to_string())); } break; }
            };
            if task_state.borrow().folder_generation != generation || batch.is_empty() { break; }
            let loader = task_state.borrow().loader.clone();
            let mut additions = Vec::new();
            for info in batch {
                if info.file_type() == gio::FileType::Regular && (is_image(&info.name().to_string_lossy()) || is_video(&info.name().to_string_lossy())) {
                    let entry = enumerator.child(&info); loader.observe_metadata(&entry, &info); additions.push(entry);
                }
            }
            if additions.is_empty() { continue; }
            merge_folder_files(&task_state, additions);
        }
    });
    state.borrow_mut().folder_task = Some(task);
}

#[cfg(unix)]
type Relaunch = Rc<RefCell<Option<(PathBuf, Option<glib::GString>)>>>;

fn version_label() -> gtk::Label {
    let version = gtk::Label::new(Some(&format!("v{VERSION}")));
    version.add_css_class("caption");
    version.add_css_class("dim-label");
    version.set_tooltip_text(Some("Running Flick version"));
    version
}

fn build_status(
    window: &gtk::ApplicationWindow,
    rotation: Option<&Rc<rotation_ui::RotationUi>>,
    windows: &Windows,
) -> gtk::Box {
    let status = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    status.set_margin_end(8);
    status.set_halign(gtk::Align::End);
    status.append(&version_label());

    #[cfg(unix)]
    if let Some(available) = update::Update::available() {
        let button = gtk::Button::with_label(&format!("Rebuild v{}", available.version));
        button.set_tooltip_text(Some("Build the newer local version and restart Flick"));
        let window = window.downgrade();
        let rotation = rotation.cloned();
        let rebuilding = windows.rebuilding.clone();
        let relaunch = windows.restart_request.clone();
        button.connect_clicked(move |button| {
            if rebuilding.get() {
                return;
            }
            let Some(available) = update::Update::available() else {
                button.set_label("Build is current");
                button.set_sensitive(false);
                return;
            };
            let Some(window) = window.upgrade() else {
                return;
            };
            let Some(app) = window.application() else {
                return;
            };
            if rotation.as_ref().is_some_and(|rotation| rotation.busy.get() || rotation.state.borrow().editing()) || app.windows().len() > 1 {
                gtk::AlertDialog::builder()
                    .message("Finish editing before rebuilding")
                    .detail("Apply or discard pending rotations and close other Flick windows, including annotation drafts, before restarting.")
                    .build()
                    .show(Some(&window));
                return;
            }
            rebuilding.set(true);
            button.set_sensitive(false);
            window.set_sensitive(false);
            let original_label = button.label();
            button.set_label("Building…");
            let button = button.clone();
            let rebuilding = rebuilding.clone();
            let relaunch = relaunch.clone();
            let rotation = rotation.clone();
            let hold = app.hold();
            glib::MainContext::default().spawn_local(async move {
                let result = gio::spawn_blocking(move || available.rebuild()).await;
                rebuilding.set(false);
                window.set_sensitive(true);
                match result {
                    Ok(Ok(executable)) => {
                        if rotation.as_ref().is_some_and(|rotation| rotation.busy.get() || rotation.state.borrow().editing()) || app.windows().len() > 1 {
                            gtk::AlertDialog::builder()
                                .message("Flick was rebuilt")
                                .detail("Finish editing and restart Flick to use the new build.")
                                .build()
                                .show(Some(&window));
                            button.set_label("Restart to update");
                            button.set_sensitive(false);
                            drop(hold);
                            return;
                        }
                        let uri = rotation.as_ref().and_then(|rotation| {
                            let state = rotation.state.borrow();
                            state.images.get(state.current).map(gio::File::uri)
                        });
                        relaunch.replace(Some((executable, uri)));
                        app.quit();
                    }
                    result => {
                        let detail = match result {
                            Ok(Err(error)) => error,
                            _ => "The build task ended unexpectedly.".into(),
                        };
                        gtk::AlertDialog::builder()
                            .message("Could not rebuild Flick")
                            .detail(detail)
                            .build()
                            .show(Some(&window));
                        button.set_label(original_label.as_deref().unwrap_or("Rebuild"));
                        button.set_sensitive(true);
                    }
                }
                drop(hold);
            });
        });
        status.append(&button);
    }
    #[cfg(windows)]
    status.append(&windows_update_button(
        window,
        rotation.cloned(),
        &windows.rebuilding,
    ));
    status
}

#[cfg(windows)]
fn update_blocked(
    window: &gtk::ApplicationWindow,
    viewer: Option<&rotation_ui::RotationUi>,
) -> bool {
    // Paste is disabled while the clipboard is being read, even on the welcome screen.
    !window.is_action_enabled("paste-image")
        || window
            .application()
            .is_none_or(|app| app.windows().len() > 1)
        || viewer.is_some_and(|ui| ui.busy.get() || ui.state.borrow().editing())
}

#[cfg(windows)]
fn windows_update_button(
    window: &gtk::ApplicationWindow,
    viewer: Option<Rc<rotation_ui::RotationUi>>,
    updating: &Rc<Cell<bool>>,
) -> gtk::Button {
    use flick::windows_update::Update;

    fn refresh(button: &gtk::Button) {
        let update = Update::available();
        button.set_visible(update.is_some());
        if let Some(update) = update {
            button.set_label(&format!("Update to v{} & Restart", update.version()));
        }
    }

    let button = gtk::Button::new();
    button.set_tooltip_text(Some("Install the newer project build and restart Flick"));
    refresh(&button);
    {
        let button = button.downgrade();
        let window = window.downgrade();
        let updating = updating.clone();
        glib::timeout_add_seconds_local(2, move || {
            let (Some(button), Some(window)) = (button.upgrade(), window.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            if !window.is_visible() {
                return glib::ControlFlow::Break;
            }
            if !updating.get() {
                refresh(&button);
            }
            glib::ControlFlow::Continue
        });
    }
    {
        let window = window.downgrade();
        let updating = updating.clone();
        button.connect_clicked(move |button| {
            if updating.get() {
                return;
            }
            let Some(update) = Update::available() else {
                refresh(button);
                return;
            };
            let Some(window) = window.upgrade() else {
                return;
            };
            let Some(app) = window.application() else {
                return;
            };
            if update_blocked(&window, viewer.as_deref()) {
                gtk::AlertDialog::builder()
                    .message("Finish editing before updating")
                    .detail("Save any pasted images, finish pending edits and close other Flick windows.")
                    .build()
                    .show(Some(&window));
                return;
            }
            updating.set(true);
            button.set_sensitive(false);
            button.set_label("Checking Build…");
            window.set_sensitive(false);
            let (button, viewer, updating) = (button.clone(), viewer.clone(), updating.clone());
            let hold = app.hold();
            glib::MainContext::default().spawn_local(async move {
                let result = match gio::spawn_blocking(move || update.prepare()).await {
                    Ok(Ok(prepared))
                        if window.is_visible() && !update_blocked(&window, viewer.as_deref()) =>
                    {
                        let uri = viewer.as_ref().and_then(|ui| {
                            let state = ui.state.borrow();
                            state.images.get(state.current).map(gio::File::uri)
                        });
                        prepared
                            .start(uri.as_deref())
                            .map_err(|error| error.to_string())
                    }
                    Ok(Ok(_)) => Err(
                        "Close the other Flick windows and finish editing before updating.".into(),
                    ),
                    Ok(Err(error)) => Err(error.to_string()),
                    Err(_) => Err("The update check ended unexpectedly.".into()),
                };
                if let Err(error) = result {
                    updating.set(false);
                    window.set_sensitive(true);
                    button.set_sensitive(true);
                    refresh(&button);
                    gtk::AlertDialog::builder()
                        .message("Could not update Flick")
                        .detail(error)
                        .build()
                        .show(Some(&window));
                } else {
                    if let Some(ui) = viewer {
                        stop_slideshow(&ui.state);
                    }
                    app.quit();
                }
                drop(hold);
            });
        });
    }
    button
}

fn main() -> glib::ExitCode {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--version")) {
        println!("{VERSION}");
        return glib::ExitCode::SUCCESS;
    }
    #[cfg(windows)]
    if let Ok(executable) = std::env::current_exe() {
        if let Some(directory) = executable.parent() {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let paths =
                std::iter::once(directory.to_path_buf()).chain(std::env::split_paths(&path));
            if let Ok(path) = std::env::join_paths(paths) {
                std::env::set_var("PATH", path);
            }
        }
    }
    let app = gtk::Application::builder()
        .application_id("io.github.flick.Viewer")
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|app| {
        let dark = load_settings().boolean("View", "dark").unwrap_or(true);
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(dark);
        }
        let theme = gio::SimpleAction::new_stateful("dark-theme", None, &dark.to_variant());
        theme.connect_change_state(|action, state| {
            let Some(dark) = state.and_then(glib::Variant::get::<bool>) else { return };
            if let Some(settings) = gtk::Settings::default() {
                settings.set_gtk_application_prefer_dark_theme(dark);
            }
            action.set_state(&dark.to_variant());
            save_settings(|settings| settings.set_boolean("View", "dark", dark));
        });
        app.add_action(&theme);
        if let Some(display) = gtk::gdk::Display::default() {
            let css = gtk::CssProvider::new();
            css.load_from_string(
                "listview.flick-filmstrip > row:selected { background-color: transparent; }
                 .flick-tile { border: 3px solid transparent; border-radius: 4px; }
                 .flick-tile.flick-selected { border-color: #85a5c6; }
                 .flick-tile.flick-current { border-color: #3584e4; outline: 2px solid white; outline-offset: -6px; }
                 .flick-fullscreen { background-color: black; }
                 .flick-tool { padding: 5px 7px; border-radius: 5px; }
                 .flick-tool:checked { color: white; background: #2066b0; border-color: #175699; }
                 .flick-video-badge { background-color: rgba(0,0,0,0.75); color: white; border-radius: 16px; padding: 6px; margin: 6px; }"
            );
            gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
    });
    let windows = Windows::default();
    #[cfg(unix)]
    let relaunch = windows.restart_request.clone();
    let startup = windows.clone();
    app.connect_activate(move |app| startup.open(app, None));
    app.connect_open(move |app, files, _| {
        if let Some(file) = files.first() {
            windows.open(app, Some(Source::File(file.clone())));
        }
    });
    let exit = app.run();
    #[cfg(unix)]
    if let Some((executable, uri)) = relaunch.take() {
        let mut command = Command::new(executable);
        if let Some(uri) = uri {
            command.arg(uri);
        }
        if let Err(error) = command.spawn() {
            eprintln!("Could not restart Flick: {error}");
            return glib::ExitCode::FAILURE;
        }
    }
    exit
}

#[derive(Clone, Default)]
struct Windows {
    rebuilding: Rc<Cell<bool>>,
    #[cfg(unix)]
    restart_request: Relaunch,
}

impl Windows {
    fn open(&self, app: &gtk::Application, source: Option<Source>) {
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Flick")
            .default_width(1000)
            .default_height(700)
            .build();
        let windows = self.clone();
        let welcome = source.is_none().then(|| build_status(&window, None, self));
        let empty = Cell::new(welcome.is_some());
        clipboard::connect(&window, welcome, move |window, image| {
            if windows.rebuilding.get() {
                return;
            }
            if empty.replace(false) {
                windows.viewer(window.clone(), image);
            } else if let Some(app) = window.application() {
                windows.open(&app, Some(image));
            }
        });
        if let Some(source) = source {
            self.viewer(window.clone(), source);
        }
        window.present();
    }

    fn viewer(&self, window: gtk::ApplicationWindow, source: Source) {
        let rebuilding = self.rebuilding.clone();
        let state = Rc::new(RefCell::new(State::default()));
        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_vexpand(true);
        let label = gtk::Label::new(None);
        let menu = gtk::Popover::new();
        menu.set_parent(&picture);
        let open_folder = gtk::Button::with_label("Open Folder");
        let menu_items = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let annotate_menu = gtk::Button::with_label("Annotate Image");
        menu_items.append(&annotate_menu);
        let paste = gtk::Button::with_label("Paste Image  (Ctrl+V)");
        paste.set_action_name(Some("win.paste-image"));
        let popover = menu.downgrade();
        paste.connect_clicked(move |_| {
            if let Some(menu) = popover.upgrade() {
                menu.popdown();
            }
        });
        menu_items.append(&paste);
        menu_items.append(&open_folder);
        menu.set_child(Some(&menu_items));
        {
            let state = state.clone();
            let label = label.clone();
            let menu = menu.clone();
            open_folder.connect_clicked(move |_| {
                menu.popdown();
                let Some(image) = state.borrow().current_file() else {
                    folder_open_error(&label, "The image has no containing folder.");
                    return;
                };
                let label = label.clone();
                glib::MainContext::default().spawn_local(async move {
                    if let Err(detail) = open_image_folder(&image).await {
                        folder_open_error(&label, &detail);
                    }
                });
            });
        }
        let keyboard_menu = menu.clone();
        let right_click = gtk::GestureClick::new();
        right_click.set_button(3);
        right_click.connect_pressed(move |_, _, x, y| {
            menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            menu.popup();
        });
        picture.add_controller(right_click);
        let model = gtk::StringList::new(&[]);
        state.borrow_mut().image_model = Some(model.clone());
        let settings = load_settings();
        let initial_height = settings
            .integer("Filmstrip", "height")
            .unwrap_or(80)
            .clamp(48, 144);
        let initial_visible = settings.boolean("Filmstrip", "visible").unwrap_or(true);
        let size = gtk::Adjustment::new(initial_height as f64, 48.0, 144.0, 8.0, 16.0, 0.0);
        let selection = gtk::MultiSelection::new(Some(model.clone()));
        state.borrow_mut().selection = Some(selection.clone());
        let factory = gtk::SignalListItemFactory::new();
        let rotation_items = state.borrow().tiles.clone();
        let item_registry = rotation_items.clone();
        let thumbnail_tasks: media::TileTasks = Rc::new(RefCell::new(HashMap::new()));
        let thumbnails_visible = Rc::new(Cell::new(initial_visible));
        let rotation_controller: Rc<RefCell<Option<std::rc::Weak<rotation_ui::RotationUi>>>> =
            Rc::new(RefCell::new(None));
        let controller_for_tiles = rotation_controller.clone();
        let thumbnail_size = size.clone();
        factory.connect_setup(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            // Selection is managed by our pointer gestures so a context click
            // cannot replace an existing batch before the menu opens.
            item.set_selectable(false);
            item.set_activatable(false);
            item_registry.borrow_mut().push(item.downgrade());
            let preview = gtk::Picture::new();
            let height = thumbnail_size.value() as i32;
            preview.set_size_request(height * 7 / 5, height);
            preview.set_can_shrink(true);
            preview.add_css_class("flick-tile");
            let select_click = gtk::GestureClick::new();
            select_click.set_button(1);
            select_click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak_item = item.downgrade();
            let controller = controller_for_tiles.clone();
            select_click.connect_pressed(move |gesture, _, _, _| {
                let Some(ui) = controller
                    .borrow()
                    .as_ref()
                    .and_then(std::rc::Weak::upgrade)
                else {
                    return;
                };
                let Some(item) = weak_item.upgrade() else {
                    return;
                };
                let position = item.position() as usize;
                let (selection, anchor) = {
                    let state = ui.state.borrow();
                    let Some(selection) = state.selection.clone() else {
                        return;
                    };
                    if position >= state.images.len() {
                        return;
                    }
                    let anchor = state
                        .selection_anchor
                        .as_ref()
                        .and_then(|uri| {
                            state
                                .images
                                .iter()
                                .position(|file| file.uri().as_str() == uri)
                        })
                        .unwrap_or(state.current);
                    (selection, anchor)
                };
                let modifiers = gesture.current_event_state();
                let shift = modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK);
                let control = modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK);
                ui.state.borrow_mut().batch_selection = shift || control;
                if shift {
                    let start = anchor.min(position);
                    let end = anchor.max(position);
                    selection.select_range(start as u32, (end - start + 1) as u32, !control);
                } else if control {
                    if selection.is_selected(position as u32) {
                        selection.unselect_item(position as u32);
                    } else {
                        selection.select_item(position as u32, false);
                    }
                } else {
                    ui.state.borrow_mut().current = position;
                    show(&ui.state, &ui.picture, &ui.label);
                }
                if let Some(strip) = ui
                    .state
                    .borrow()
                    .strip
                    .as_ref()
                    .and_then(|strip| strip.upgrade())
                {
                    strip.grab_focus();
                }
                gesture.set_state(gtk::EventSequenceState::Claimed);
            });
            preview.add_controller(select_click);
            item.connect_selected_notify(move |item| {
                if let Some(preview) = item.child().and_downcast::<gtk::Picture>() {
                    if item.is_selected() {
                        preview.add_css_class("flick-selected");
                    } else {
                        preview.remove_css_class("flick-selected");
                    }
                }
            });
            let tile_click = gtk::GestureClick::new();
            tile_click.set_button(3);
            tile_click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak_item = item.downgrade();
            let weak_picture = preview.downgrade();
            let controller = controller_for_tiles.clone();
            tile_click.connect_pressed(move |gesture, _, x, y| {
                let Some(ui) = controller
                    .borrow()
                    .as_ref()
                    .and_then(std::rc::Weak::upgrade)
                else {
                    return;
                };
                let (Some(item), Some(picture)) = (weak_item.upgrade(), weak_picture.upgrade())
                else {
                    return;
                };
                let position = item.position();
                let files = {
                    let state = ui.state.borrow();
                    let Some(selection) = &state.selection else {
                        return;
                    };
                    if selection.is_selected(position) {
                        rotation_ui::selected_files(&state)
                    } else {
                        state
                            .images
                            .get(position as usize)
                            .cloned()
                            .into_iter()
                            .collect()
                    }
                };
                if files.is_empty() {
                    return;
                }
                gesture.set_state(gtk::EventSequenceState::Claimed);
                show_thumbnail_menu(&ui, &picture, (x as i32, y as i32), files);
            });
            preview.add_controller(tile_click);
            let weak_preview = preview.downgrade();
            thumbnail_size.connect_value_changed(move |size| {
                if let Some(preview) = weak_preview.upgrade() {
                    let height = size.value() as i32;
                    preview.set_size_request(height * 7 / 5, height);
                }
            });
            item.set_child(Some(&preview));
        });
        {
            let state = state.clone();
            let tasks = thumbnail_tasks.clone();
            let visible = thumbnails_visible.clone();
            factory.connect_bind(move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                media::bind_thumbnail(item, &state, &tasks, visible.get());
                if let Some(picture) = item.child().and_downcast::<gtk::Picture>() {
                    if item.position() as usize == state.borrow().current {
                        picture.add_css_class("flick-current");
                    } else {
                        picture.remove_css_class("flick-current");
                    }
                    if item.is_selected() {
                        picture.add_css_class("flick-selected");
                    } else {
                        picture.remove_css_class("flick-selected");
                    }
                }
            });
        }
        {
            let tasks = thumbnail_tasks.clone();
            factory.connect_unbind(move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                if let Some(cancel) = tasks.borrow_mut().remove(&(item.as_ptr() as usize)) {
                    cancel.cancel();
                }
                if let Some(picture) = item.child().and_downcast::<gtk::Picture>() {
                    picture.set_paintable(None::<&gtk::gdk::Paintable>);
                    picture.remove_css_class("flick-current");
                    picture.remove_css_class("flick-selected");
                }
            });
        }
        let selected_count = gtk::Label::new(None);
        selected_count.add_css_class("caption");
        selected_count.set_visible(false);
        {
            let selected_count = selected_count.clone();
            selection.connect_selection_changed(move |selection, _, _| {
                let count = selection.selection().size();
                selected_count.set_visible(count > 1);
                selected_count.set_label(&format!("{count} selected"));
            });
        }
        let strip = gtk::ListView::new(Some(selection.clone()), Some(factory));
        strip.add_css_class("flick-filmstrip");
        state.borrow_mut().strip = Some(strip.downgrade());
        strip.set_orientation(gtk::Orientation::Horizontal);
        strip.set_single_click_activate(true);
        {
            let state = state.clone();
            let picture = picture.clone();
            let label = label.clone();
            strip.connect_activate(move |_, index| {
                {
                    let mut state = state.borrow_mut();
                    state.current = index as usize;
                    state.batch_selection = false;
                }
                show(&state, &picture, &label);
            });
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .child(&strip)
            .build();
        state.borrow_mut().strip_viewport = Some(scroll.downgrade());
        let strip_wheel =
            gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        strip_wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let scroll = scroll.clone();
            let animation = state.borrow().strip_animation.clone();
            strip_wheel.connect_scroll(move |controller, _, dy| {
                if dy == 0.0
                    || controller
                        .current_event_state()
                        .contains(gtk::gdk::ModifierType::CONTROL_MASK)
                {
                    return glib::Propagation::Proceed;
                }
                animation.set(animation.get().wrapping_add(1));
                let adjustment = scroll.hadjustment();
                let step = adjustment.step_increment().max(40.0);
                let max = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
                adjustment
                    .set_value((adjustment.value() + dy * step).clamp(adjustment.lower(), max));
                glib::Propagation::Stop
            });
        }
        scroll.add_controller(strip_wheel);
        let image_view = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .child(&picture)
            .build();
        let zoom = state.borrow().zoom.clone();
        let fit = gtk::Button::with_label("Fit");
        fit.set_tooltip_text(Some("Fit image to window (Ctrl+0)"));
        {
            let zoom = zoom.clone();
            let picture = picture.clone();
            fit.connect_clicked(move |_| {
                zoom.set(1.0);
                picture.set_size_request(-1, -1);
            });
        }
        {
            let zoom = zoom.clone();
            picture.connect_file_notify(move |picture| {
                zoom.set(1.0);
                picture.set_size_request(-1, -1);
            });
        }
        let initial_grid_size = settings
            .integer("Grid", "height")
            .unwrap_or(144)
            .clamp(96, 256);
        let folder_grid = grid::FolderGrid::new(state.clone(), initial_grid_size);
        state.borrow_mut().grid_model = Some(folder_grid.model.clone());
        let video = video::VideoPlayer::new(&label);
        let current_video: Rc<RefCell<Option<gio::File>>> = Rc::new(RefCell::new(None));
        let media_stack = gtk::Stack::new();
        let editor_host = gtk::Box::new(gtk::Orientation::Vertical, 0);
        media_stack.set_hhomogeneous(false);
        media_stack.set_vhomogeneous(false);
        media_stack.set_hexpand(true);
        media_stack.set_vexpand(true);
        media_stack.add_named(&image_view, Some("image"));
        media_stack.add_named(&folder_grid.widget, Some("grid"));
        media_stack.add_named(&video.widget, Some("video"));
        media_stack.add_named(&editor_host, Some("annotate"));
        media_stack.set_visible_child_name("image");
        let slideshow = slideshow::Slideshow::new(&state, &picture, &label, &settings);
        state.borrow_mut().slideshow = Some(slideshow.clone());
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let windowed_header = gtk::Box::new(gtk::Orientation::Vertical, 8);
        windowed_header.set_margin_bottom(8);
        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        toolbar.set_margin_start(8);
        toolbar.set_margin_end(8);
        toolbar.set_margin_top(8);
        let navigation = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        navigation.add_css_class("linked");
        let editing = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        editing.add_css_class("linked");
        let browse = gtk::Button::with_label("Browse");
        browse.set_tooltip_text(Some("Show folder contents (Enter)"));
        navigation.append(&browse);
        navigation.append(&fit);
        let retry = gtk::Button::with_label("Retry Folder");
        retry.set_visible(false);
        let scan_message = gtk::Label::new(None);
        scan_message.set_visible(false);
        scan_message.set_wrap(true);
        state.borrow_mut().retry_button = Some(retry.downgrade());
        state.borrow_mut().scan_message = Some(scan_message.downgrade());
        let annotate = gtk::Button::with_label("Annotate");
        editing.append(&annotate);
        let rotate_left = gtk::Button::with_label("Rotate Left");
        let rotate_right = gtk::Button::with_label("Rotate Right");
        let rotate_half = gtk::Button::with_label("Rotate 180°");
        let rotate_menu = gtk::MenuButton::builder().label("Rotate").build();
        let rotate_popover = gtk::Popover::new();
        let rotate_options = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for button in [&rotate_left, &rotate_right, &rotate_half] {
            rotate_options.append(button);
        }
        rotate_popover.set_child(Some(&rotate_options));
        rotate_menu.set_popover(Some(&rotate_popover));
        editing.append(&rotate_menu);
        let button_sizes = gtk::SizeGroup::new(gtk::SizeGroupMode::Both);
        button_sizes.add_widget(&browse);
        button_sizes.add_widget(&fit);
        button_sizes.add_widget(&annotate);
        button_sizes.add_widget(&rotate_menu);
        toolbar.append(&navigation);
        toolbar.append(&editing);
        let view = gtk::MenuButton::builder().label("View").build();
        let view_menu = gtk::Popover::new();
        let view_options = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let dark = gtk::CheckButton::with_label("Dark Theme");
        dark.set_action_name(Some("app.dark-theme"));
        view_options.append(&dark);
        let fullscreen = gtk::Button::with_label("Fullscreen");
        fullscreen.set_tooltip_text(Some("View fullscreen (F11)"));
        view_options.append(&fullscreen);
        view_menu.set_child(Some(&view_options));
        view.set_popover(Some(&view_menu));
        toolbar.append(&view);
        let windowed_slideshow = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        windowed_slideshow.append(&slideshow.menu);
        toolbar.append(&windowed_slideshow);
        let save_clipboard = gtk::Button::with_label("Save As…");
        save_clipboard.set_tooltip_text(Some("Save the clipboard image as a PNG (Ctrl+S)"));
        save_clipboard.set_visible(matches!(source, Source::Clipboard(_)));
        save_clipboard.add_css_class("suggested-action");
        toolbar.append(&save_clipboard);
        let mut file_controls = vec![
            browse.clone().upcast::<gtk::Widget>(),
            open_folder.upcast(),
            rotate_menu.clone().upcast(),
            slideshow.menu.clone().upcast(),
        ];
        let apply_rotations = gtk::Button::with_label("Apply Rotations");
        let discard_rotations = gtk::Button::with_label("Discard Rotations");
        apply_rotations.set_visible(false);
        discard_rotations.set_visible(false);
        let rotation_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        rotation_row.set_margin_start(8);
        rotation_row.append(&apply_rotations);
        rotation_row.append(&discard_rotations);
        apply_rotations
            .bind_property("visible", &rotation_row, "visible")
            .sync_create()
            .build();
        let error_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        error_row.set_margin_start(8);
        error_row.set_margin_end(8);
        error_row.append(&scan_message);
        error_row.append(&retry);
        scan_message
            .bind_property("visible", &error_row, "visible")
            .sync_create()
            .build();
        windowed_header.append(&toolbar);
        windowed_header.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        windowed_header.append(&rotation_row);
        windowed_header.append(&label);
        windowed_header.append(&error_row);
        content.append(&windowed_header);
        let presentation = gtk::Overlay::builder().child(&media_stack).build();
        let presentation_controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        presentation_controls.set_halign(gtk::Align::End);
        presentation_controls.set_valign(gtk::Align::Start);
        presentation_controls.set_margin_top(10);
        presentation_controls.set_margin_end(10);
        presentation_controls.set_visible(false);
        let fullscreen_slideshow = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        presentation_controls.append(&fullscreen_slideshow);
        let exit_fullscreen = gtk::Button::with_label("Exit Fullscreen");
        exit_fullscreen.set_tooltip_text(Some("Return to the window (Esc)"));
        presentation_controls.append(&exit_fullscreen);
        presentation.add_overlay(&presentation_controls);
        content.append(&presentation);
        content.append(&scroll);
        window.set_child(Some(&content));
        {
            let state = state.clone();
            let picture = picture.clone();
            let label = label.clone();
            let model = model.clone();
            let window = window.downgrade();
            retry.connect_clicked(move |button| {
                let (file, folder, generation) = {
                    let state = state.borrow();
                    (
                        state.images.get(state.current).cloned(),
                        state.scan_folder.clone(),
                        state.folder_generation,
                    )
                };
                let Some(folder) = folder else {
                    return;
                };
                let state = state.clone();
                let picture = picture.clone();
                let label = label.clone();
                let model = model.clone();
                let Some(window) = window.upgrade() else {
                    return;
                };
                let button = button.clone();
                button.set_sensitive(false);
                button.set_label("Reconnecting…");
                glib::MainContext::default().spawn_local(async move {
                    let result = if folder.is_native() {
                        Ok(())
                    } else {
                        let operation = gtk::MountOperation::new(Some(&window));
                        folder
                            .mount_enclosing_volume_future(
                                gio::MountMountFlags::NONE,
                                Some(&operation),
                            )
                            .await
                    };
                    button.set_sensitive(true);
                    button.set_label("Retry Folder");
                    if state.borrow().folder_generation != generation {
                        return;
                    }
                    match result {
                        Ok(()) => {}
                        Err(error) if error.matches(gio::IOErrorEnum::AlreadyMounted) => {}
                        Err(error) => {
                            set_scan_error(&state, Some(&error.to_string()));
                            return;
                        }
                    }
                    if let Some(file) = file {
                        open_file(file, state, picture, label, model);
                    } else {
                        open_location(folder, true, state, picture, label, model);
                    }
                });
            });
        }
        let set_image_actions: Rc<dyn Fn(bool)> = {
            let buttons = [fit.clone(), annotate.clone()];
            let rotate_menu = rotate_menu.clone();
            let state = state.clone();
            Rc::new(move |enabled| {
                if enabled {
                    state.borrow_mut().display_hidden = false;
                } else {
                    state.borrow_mut().suspend_display();
                }
                for button in &buttons {
                    button.set_sensitive(enabled);
                }
                rotate_menu.set_sensitive(enabled);
            })
        };
        let open_selected: Rc<dyn Fn(gio::File)> = {
            let grid = Rc::downgrade(&folder_grid);
            let stack = media_stack.downgrade();
            let video = video.clone();
            let state = state.clone();
            let picture = picture.clone();
            let label = label.clone();
            let current_video = current_video.clone();
            let set_image_actions = set_image_actions.clone();
            let browse = browse.downgrade();
            Rc::new(move |file: gio::File| {
                if let Some(browse) = browse.upgrade() {
                    browse.set_label("Browse");
                }
                let (Some(grid), Some(stack)) = (grid.upgrade(), stack.upgrade()) else {
                    return;
                };
                grid.hide();
                if is_video(&file.basename().unwrap_or_default().to_string_lossy()) {
                    current_video.replace(Some(file.clone()));
                    set_image_actions(false);
                    stack.set_visible_child_name("video");
                    video.open(file);
                } else {
                    video.stop();
                    current_video.replace(None);
                    let position = state
                        .borrow()
                        .images
                        .iter()
                        .position(|image| image.equal(&file));
                    if let Some(position) = position {
                        let mut state = state.borrow_mut();
                        state.current = position;
                        state.batch_selection = false;
                    }
                    set_image_actions(true);
                    stack.set_visible_child_name("image");
                    show(&state, &picture, &label);
                }
            })
        };
        let leave_grid: Rc<dyn Fn()> = {
            let grid = Rc::downgrade(&folder_grid);
            let stack = media_stack.downgrade();
            let state = state.clone();
            let video = video.clone();
            let label = label.clone();
            let picture = picture.clone();
            let current_video = current_video.clone();
            let set_image_actions = set_image_actions.clone();
            let browse = browse.downgrade();
            Rc::new(move || {
                let (Some(grid), Some(stack)) = (grid.upgrade(), stack.upgrade()) else {
                    return;
                };
                grid.hide();
                if let Some(browse) = browse.upgrade() {
                    browse.set_label("Browse");
                }
                if let Some(file) = current_video.borrow().clone() {
                    stack.set_visible_child_name("video");
                    set_image_actions(false);
                    video.open(file);
                } else {
                    stack.set_visible_child_name("image");
                    set_image_actions(true);
                    show(&state, &picture, &label);
                }
            })
        };
        {
            let grid = Rc::downgrade(&folder_grid);
            let stack = media_stack.downgrade();
            let state = state.clone();
            let video = video.clone();
            let label = label.clone();
            let current_video = current_video.clone();
            let set_image_actions = set_image_actions.clone();
            let leave_grid = leave_grid.clone();
            browse.connect_clicked(move |button| {
                let (Some(grid), Some(stack)) = (grid.upgrade(), stack.upgrade()) else {
                    return;
                };
                if stack.visible_child_name().as_deref() == Some("grid") {
                    leave_grid();
                    return;
                }
                button.set_label("Back");
                let uri = current_video
                    .borrow()
                    .as_ref()
                    .map(|file| file.uri().to_string())
                    .or_else(|| {
                        let state = state.borrow();
                        state
                            .images
                            .get(state.current)
                            .map(|file| file.uri().to_string())
                    });
                video.stop();
                set_image_actions(false);
                label.set_label("Folder contents");
                stack.set_visible_child_name("grid");
                grid.show(uri.as_deref());
            });
        }
        {
            let grid = Rc::downgrade(&folder_grid);
            let open_selected = open_selected.clone();
            folder_grid.view.connect_activate(move |_, index| {
                if let Some(grid) = grid.upgrade() {
                    if let Some(uri) = grid.model.string(index) {
                        open_selected(gio::File::for_uri(&uri));
                    }
                }
            });
        }
        let rotation_ui = Rc::new(rotation_ui::RotationUi {
            state: state.clone(),
            picture: picture.clone(),
            label: label.clone(),
            window: window.downgrade(),
            apply: apply_rotations.clone(),
            discard: discard_rotations.clone(),
            items: rotation_items.clone(),
            thumbnail_tasks: thumbnail_tasks.clone(),
            thumbnails_visible: thumbnails_visible.clone(),
            busy: Cell::new(false),
        });
        *rotation_controller.borrow_mut() = Some(Rc::downgrade(&rotation_ui));
        for (button, delta) in [(&rotate_left, 3), (&rotate_right, 1), (&rotate_half, 2)] {
            let ui = rotation_ui.clone();
            let rotate_popover = rotate_popover.downgrade();
            button.connect_clicked(move |_| {
                if let Some(popover) = rotate_popover.upgrade() {
                    popover.popdown();
                }
                let file = {
                    let state = ui.state.borrow();
                    state.images.get(state.current).cloned()
                };
                if let Some(file) = file {
                    ui.rotate(vec![file], delta);
                }
            });
            let context_button =
                gtk::Button::with_label(button.label().as_deref().unwrap_or("Rotate"));
            let source = button.clone();
            let menu = keyboard_menu.clone();
            context_button.connect_clicked(move |_| {
                menu.popdown();
                source.emit_clicked();
            });
            menu_items.append(&context_button);
            file_controls.push(context_button.upcast());
        }
        {
            let ui = rotation_ui.clone();
            let model = model.clone();
            save_clipboard.connect_clicked(move |button| {
                clipboard::save(&ui, &model, button);
            });
        }
        {
            let ui = rotation_ui.clone();
            apply_rotations.connect_clicked(move |_| ui.apply());
        }
        {
            let ui = rotation_ui.clone();
            discard_rotations.connect_clicked(move |_| {
                if !ui.busy.get() {
                    ui.state.borrow_mut().pending.clear();
                    ui.refresh();
                }
            });
        }
        {
            let ui = rotation_ui.clone();
            let video = video.clone();
            let grid = folder_grid.clone();
            window.connect_close_request(move |window| {
                let editor = ui.state.borrow().editor.clone();
                if let Some(editor) = editor {
                    editor.request_exit(true);
                    return glib::Propagation::Stop;
                }
                if ui.busy.get() {
                    return glib::Propagation::Stop;
                }
                if ui.state.borrow().pending.is_empty() {
                    stop_slideshow(&ui.state);
                    video.stop();
                    grid.hide();
                    for (_, cancel) in ui.thumbnail_tasks.borrow_mut().drain() {
                        cancel.cancel();
                    }
                    let mut state = ui.state.borrow_mut();
                    if let Some(task) = state.folder_task.take() {
                        task.abort();
                    }
                    state.suspend_display();
                    if state.clipboard_image.take().is_some() {
                        ui.picture.set_paintable(None::<&gtk::gdk::Paintable>);
                    }
                    return glib::Propagation::Proceed;
                }
                let dialog = gtk::AlertDialog::builder()
                    .message("Discard pending rotations?")
                    .buttons(["Keep Editing", "Discard"])
                    .cancel_button(0)
                    .default_button(0)
                    .build();
                let ui = ui.clone();
                let window = window.clone();
                dialog.choose(
                    Some(&window.clone()),
                    None::<&gio::Cancellable>,
                    move |result| {
                        if result == Ok(1) {
                            ui.state.borrow_mut().pending.clear();
                            window.close();
                        }
                    },
                );
                glib::Propagation::Stop
            });
        }
        {
            let ui = rotation_ui.clone();
            let stack = media_stack.clone();
            let rebuilding = rebuilding.clone();
            let model = model.clone();
            let set_image_actions = set_image_actions.clone();
            let save_clipboard = save_clipboard.clone();
            annotate.connect_clicked(move |_| {
                let Some(window) = ui.window.upgrade() else {
                    return;
                };
                if rebuilding.get()
                    || ui.busy.get()
                    || stack.visible_child_name().as_deref() != Some("image")
                {
                    return;
                }
                let (source, frame, animation) = {
                    let s = ui.state.borrow();
                    if s.editor.is_some() {
                        return;
                    }
                    if let Some(texture) = &s.clipboard_image {
                        (Source::Clipboard(texture.clone()), None, None)
                    } else {
                        let Some(file) = s.images.get(s.current) else {
                            return;
                        };
                        if s.pending.contains_key(file.uri().as_str()) {
                            ui.label.set_label(
                                "Apply or discard this image’s pending rotation before annotating.",
                            );
                            return;
                        }
                        (
                            Source::File(file.clone()),
                            s.animation_frame.clone(),
                            s.animation.as_ref().map(|_| file.clone()),
                        )
                    }
                };
                stop_slideshow(&ui.state);
                set_image_actions(false);
                stack.set_visible_child_name("annotate");
                let stack = stack.downgrade();
                let actions = set_image_actions.clone();
                let model = model.clone();
                let save_clipboard = save_clipboard.clone();
                let weak_ui = Rc::downgrade(&ui);
                let session = editor::Session::open(
                    &window,
                    &editor_host,
                    source,
                    frame.clone(),
                    move |saved, close| {
                        let (Some(ui), Some(stack)) = (weak_ui.upgrade(), stack.upgrade()) else {
                            return;
                        };
                        let Some(window) = ui.window.upgrade() else {
                            return;
                        };
                        ui.state.borrow_mut().editor.take();
                        actions(true);
                        stack.set_visible_child_name("image");
                        if let Some(target) = saved {
                            show_saved_image(&ui, &model, &save_clipboard, target);
                        } else if !ui.state.borrow().display_ready {
                            show(&ui.state, &ui.picture, &ui.label);
                        } else {
                            ui.state.borrow_mut().animation_frame = frame.clone();
                            if let Some(file) = &animation {
                                let generation = ui.state.borrow().display_generation;
                                start_animation(&ui.state, &ui.picture, file.clone(), generation);
                            }
                            preload_neighbors(&ui.state);
                        }
                        if close {
                            glib::idle_add_local_once(move || window.close());
                        }
                    },
                );
                ui.state.borrow_mut().editor = Some(session);
            });
        }
        {
            let annotate = annotate.clone();
            let menu = keyboard_menu.clone();
            annotate_menu.connect_clicked(move |_| {
                menu.popdown();
                annotate.emit_clicked();
            });
        }
        let status = build_status(&window, Some(&rotation_ui), self);
        let toggle = gtk::ToggleButton::with_label("Thumbnails");
        toggle.set_tooltip_text(Some("Show or hide thumbnails (Ctrl+T)"));
        toggle.set_active(initial_visible);
        let slider = gtk::Scale::new(gtk::Orientation::Horizontal, Some(&size));
        slider.set_size_request(120, -1);
        slider.set_draw_value(false);
        slider.set_tooltip_text(Some("Thumbnail size"));
        slider.set_visible(initial_visible);
        let strip_controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        strip_controls.append(&toggle);
        strip_controls.append(&slider);
        file_controls.push(strip_controls.clone().upcast());
        // A clipboard image has no folder, filmstrip or original file to rotate.
        // Saving it switches this same window to ordinary file navigation.
        for widget in file_controls {
            save_clipboard
                .bind_property("visible", &widget, "visible")
                .invert_boolean()
                .sync_create()
                .build();
        }
        let refresh_filmstrip = {
            let window = window.downgrade();
            let toggle = toggle.clone();
            let strip_controls = strip_controls.downgrade();
            let scroll = scroll.clone();
            let tasks = thumbnail_tasks.clone();
            let items = rotation_items.clone();
            let state = state.clone();
            let visible = thumbnails_visible.clone();
            let media_stack = media_stack.downgrade();
            Rc::new(move || {
                let showing = toggle.is_active()
                    && strip_controls.upgrade().is_some_and(|c| c.get_visible())
                    && window
                        .upgrade()
                        .is_some_and(|window| !window.is_fullscreen())
                    && media_stack.upgrade().is_some_and(|stack| {
                        stack.visible_child_name().as_deref() == Some("image")
                    });
                visible.set(showing);
                if showing == scroll.get_visible() {
                    return;
                }
                for item in items.borrow().iter().filter_map(|weak| weak.upgrade()) {
                    media::bind_thumbnail(&item, &state, &tasks, showing);
                }
                scroll.set_visible(showing);
                if showing {
                    let state = state.clone();
                    scroll.add_tick_callback(move |_, _| {
                        update_current_tile(&state);
                        glib::ControlFlow::Break
                    });
                }
            })
        };
        {
            let refresh_filmstrip = refresh_filmstrip.clone();
            strip_controls.connect_visible_notify(move |_| refresh_filmstrip());
        }
        {
            let refresh_filmstrip = refresh_filmstrip.clone();
            let slider = slider.clone();
            let size = size.clone();
            toggle.connect_toggled(move |button| {
                refresh_filmstrip();
                slider.set_visible(button.is_active());
                save_filmstrip_settings(button.is_active(), size.value() as i32);
            });
        }
        {
            let toggle = toggle.clone();
            size.connect_value_changed(move |size| {
                save_filmstrip_settings(toggle.is_active(), size.value() as i32);
            });
        }
        status.prepend(&selected_count);
        status.prepend(&strip_controls);
        content.append(&status);
        refresh_filmstrip();
        {
            let refresh_filmstrip = refresh_filmstrip.clone();
            let slideshow = slideshow.clone();
            let fullscreen = fullscreen.clone();
            let window = window.downgrade();
            let header = windowed_header.clone();
            let status = status.clone();
            let controls = presentation_controls.clone();
            media_stack.connect_visible_child_name_notify(move |stack| {
                let image_view = stack.visible_child_name().as_deref() == Some("image");
                let editing = stack.visible_child_name().as_deref() == Some("annotate");
                let full = window.upgrade().is_some_and(|w| w.is_fullscreen());
                header.set_visible(!full && !editing);
                status.set_visible(!full && !editing);
                controls.set_visible(full && !editing);
                fullscreen.set_sensitive(image_view);
                slideshow.set_image_view(image_view);
                refresh_filmstrip();
            });
        }
        {
            let window = window.downgrade();
            let view_menu = view_menu.downgrade();
            fullscreen.connect_clicked(move |_| {
                if let Some(menu) = view_menu.upgrade() {
                    menu.popdown();
                }
                if let Some(window) = window.upgrade() {
                    window.fullscreen();
                }
            });
        }
        {
            let window = window.downgrade();
            exit_fullscreen.connect_clicked(move |_| {
                if let Some(window) = window.upgrade() {
                    window.unfullscreen();
                }
            });
        }
        {
            let slideshow = slideshow.clone();
            let media_stack = media_stack.clone();
            window.connect_fullscreened_notify(move |window| {
                let fullscreened = window.is_fullscreen();
                slideshow.menu.popdown();
                if fullscreened {
                    if windowed_slideshow.first_child().is_some() {
                        windowed_slideshow.remove(&slideshow.menu);
                        fullscreen_slideshow.append(&slideshow.menu);
                    }
                    media_stack.add_css_class("flick-fullscreen");
                } else {
                    if fullscreen_slideshow.first_child().is_some() {
                        fullscreen_slideshow.remove(&slideshow.menu);
                        windowed_slideshow.append(&slideshow.menu);
                    }
                    media_stack.remove_css_class("flick-fullscreen");
                }
                let editing = media_stack.visible_child_name().as_deref() == Some("annotate");
                presentation_controls.set_visible(fullscreened && !editing);
                windowed_header.set_visible(!fullscreened && !editing);
                status.set_visible(!fullscreened && !editing);
                refresh_filmstrip();
            });
        }
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let state = state.clone();
            let picture = picture.clone();
            let label = label.clone();
            let toggle = toggle.clone();
            let picture = picture.clone();
            let menu = keyboard_menu.clone();
            let rotate_popover = rotate_popover.clone();
            let fit = fit.clone();
            let strip = strip.clone();
            let selection = selection.clone();
            let window = window.downgrade();
            let stack = media_stack.clone();
            let grid = folder_grid.clone();
            let video = video.clone();
            let browse = browse.clone();
            let open_selected = open_selected.clone();
            let current_video = current_video.clone();
            let set_image_actions = set_image_actions.clone();
            let leave_grid = leave_grid.clone();
            let rotation_ui = rotation_ui.clone();
            keys.connect_key_pressed(move |_, key, _, modifiers| {
                let editor = state.borrow().editor.clone();
                if let Some(editor) = editor {
                    return editor.key(key, modifiers);
                }
                if menu.is_mapped()
                    || rotate_popover.is_mapped()
                    || view_menu.is_mapped()
                    || slideshow.menu_is_open()
                    || state.borrow().thumbnail_menu_open.get()
                {
                    return glib::Propagation::Proceed;
                }
                let mode = stack.visible_child_name();
                let fullscreened = window
                    .upgrade()
                    .is_some_and(|window| window.is_fullscreen());
                if fullscreened && matches!(key, gtk::gdk::Key::Escape | gtk::gdk::Key::F11) {
                    if let Some(window) = window.upgrade() {
                        window.unfullscreen();
                    }
                    return glib::Propagation::Stop;
                }
                if key == gtk::gdk::Key::F11 && mode.as_deref() == Some("image") {
                    if let Some(window) = window.upgrade() {
                        window.fullscreen();
                    }
                    return glib::Propagation::Stop;
                }
                if mode.as_deref() == Some("grid") {
                    if key == gtk::gdk::Key::Escape {
                        leave_grid();
                        return glib::Propagation::Stop;
                    }
                    if key == gtk::gdk::Key::Return || key == gtk::gdk::Key::KP_Enter {
                        if let Some(file) = grid.selected_file() {
                            open_selected(file);
                        }
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
                if mode.as_deref() == Some("video") && key == gtk::gdk::Key::Escape {
                    video.stop();
                    set_image_actions(false);
                    label.set_label("Folder contents");
                    stack.set_visible_child_name("grid");
                    browse.set_label("Back");
                    let uri = current_video
                        .borrow()
                        .as_ref()
                        .map(|file| file.uri().to_string());
                    grid.show(uri.as_deref());
                    return glib::Propagation::Stop;
                }
                if !fullscreened
                    && browse.is_visible()
                    && (key == gtk::gdk::Key::Return || key == gtk::gdk::Key::KP_Enter)
                {
                    let button_focused = window
                        .upgrade()
                        .and_then(|window| gtk::prelude::GtkWindowExt::focus(&window))
                        .is_some_and(|focus| {
                            focus.is::<gtk::Button>()
                                || focus.is::<gtk::MenuButton>()
                                || focus.is::<gtk::Editable>()
                        });
                    if button_focused {
                        return glib::Propagation::Proceed;
                    }
                    browse.emit_clicked();
                    return glib::Propagation::Stop;
                }
                if mode.as_deref() == Some("video") {
                    return glib::Propagation::Proceed;
                }
                if save_clipboard.get_visible() && clipboard::shortcut(key, modifiers, 's') {
                    save_clipboard.emit_clicked();
                    return glib::Propagation::Stop;
                }
                let strip_focused = window
                    .upgrade()
                    .and_then(|window| gtk::prelude::GtkWindowExt::focus(&window))
                    .is_some_and(|focus| {
                        focus == *strip.upcast_ref::<gtk::Widget>() || focus.is_ancestor(&strip)
                    });
                if strip_focused
                    && key == gtk::gdk::Key::a
                    && modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK)
                {
                    state.borrow_mut().batch_selection = true;
                    selection.select_all();
                    return glib::Propagation::Stop;
                }
                if key == gtk::gdk::Key::Escape && state.borrow().batch_selection {
                    state.borrow_mut().batch_selection = false;
                    sync_thumbnail_selection(&state);
                    return glib::Propagation::Stop;
                }
                if key == gtk::gdk::Key::_0
                    && modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK)
                {
                    fit.emit_clicked();
                    return glib::Propagation::Stop;
                }
                if key == gtk::gdk::Key::F10
                    && modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK)
                {
                    if strip_focused {
                        let mut files = rotation_ui::selected_files(&state.borrow());
                        if files.is_empty() {
                            let current = state.borrow().current;
                            if state.borrow().images.get(current).is_some() {
                                selection.select_item(current as u32, true);
                                files = rotation_ui::selected_files(&state.borrow());
                            }
                        }
                        show_thumbnail_menu(
                            &rotation_ui,
                            &strip,
                            (strip.width() / 2, strip.height() / 2),
                            files,
                        );
                    } else {
                        menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(
                            picture.width() / 2,
                            picture.height() / 2,
                            1,
                            1,
                        )));
                        menu.popup();
                    }
                    return glib::Propagation::Stop;
                }
                if !fullscreened
                    && browse.is_visible()
                    && key == gtk::gdk::Key::t
                    && modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK)
                {
                    toggle.set_active(!toggle.is_active());
                    return glib::Propagation::Stop;
                }
                let direction = match key {
                    gtk::gdk::Key::Left => -1,
                    gtk::gdk::Key::Right => 1,
                    _ => return glib::Propagation::Proceed,
                };
                navigate(&state, &picture, &label, direction);
                glib::Propagation::Stop
            });
        }
        {
            let state = state.clone();
            keys.connect_key_released(move |_, key, _, _| {
                if key == gtk::gdk::Key::space {
                    let editor = state.borrow().editor.clone();
                    if let Some(editor) = editor {
                        editor.release_space();
                    }
                }
            });
        }
        window.add_controller(keys);
        let pointer = Rc::new(Cell::new((0.0_f64, 0.0_f64)));
        let motion = gtk::EventControllerMotion::new();
        {
            let pointer = pointer.clone();
            motion.connect_motion(move |_, x, y| pointer.set((x, y)));
        }
        picture.add_controller(motion);
        let pan_start = Rc::new(Cell::new(None::<(f64, f64)>));
        let pan = gtk::GestureDrag::new();
        pan.set_button(1);
        {
            let zoom = zoom.clone();
            let image_view = image_view.clone();
            let pan_start = pan_start.clone();
            let picture = picture.clone();
            pan.connect_drag_begin(move |gesture, _, _| {
                if zoom.get() <= 1.0 {
                    gesture.set_state(gtk::EventSequenceState::Denied);
                    return;
                }
                pan_start.set(Some((
                    image_view.hadjustment().value(),
                    image_view.vadjustment().value(),
                )));
                picture.set_cursor_from_name(Some("grabbing"));
                gesture.set_state(gtk::EventSequenceState::Claimed);
            });
        }
        {
            let image_view = image_view.clone();
            let pan_start = pan_start.clone();
            pan.connect_drag_update(move |_, dx, dy| {
                if let Some((x, y)) = pan_start.get() {
                    image_view.hadjustment().set_value(x - dx);
                    image_view.vadjustment().set_value(y - dy);
                }
            });
        }
        {
            let pan_start = pan_start.clone();
            let picture = picture.clone();
            pan.connect_drag_end(move |_, _, _| {
                pan_start.set(None);
                picture.set_cursor_from_name(None);
            });
        }
        picture.add_controller(pan);
        let zoom_serial = Rc::new(Cell::new(0_u64));
        let image_scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
        );
        {
            let state = state.clone();
            let picture = picture.clone();
            let label = label.clone();
            let zoom = zoom.clone();
            let image_view = image_view.clone();
            let pointer = pointer.clone();
            let zoom_serial = zoom_serial.clone();
            image_scroll.connect_scroll(move |controller, _, dy| {
                if dy != 0.0
                    && controller
                        .current_event_state()
                        .contains(gtk::gdk::ModifierType::CONTROL_MASK)
                {
                    let Some(paintable) = picture.paintable() else {
                        return glib::Propagation::Stop;
                    };
                    let width = paintable.intrinsic_width();
                    let height = paintable.intrinsic_height();
                    if width <= 0 || height <= 0 {
                        return glib::Propagation::Stop;
                    }
                    let old = zoom.get();
                    let next = (old * if dy < 0.0 { 1.2 } else { 1.0 / 1.2 }).clamp(1.0, 16.0);
                    if (old - next).abs() < f64::EPSILON {
                        return glib::Propagation::Stop;
                    }
                    let (pointer_x, pointer_y) = pointer.get();
                    let anchor = viewport::Transform::new(
                        (picture.width() as f64, picture.height() as f64),
                        (width as f64, height as f64),
                        1.0,
                        (0.0, 0.0),
                    )
                    .image_point((pointer_x, pointer_y));
                    let viewport_position = (
                        pointer_x - image_view.hadjustment().value(),
                        pointer_y - image_view.vadjustment().value(),
                    );
                    zoom.set(next);
                    if next <= 1.0 {
                        picture.set_size_request(-1, -1);
                    } else {
                        let scale = (image_view.width() as f64 / width as f64)
                            .min(image_view.height() as f64 / height as f64);
                        picture.set_size_request(
                            (width as f64 * scale * next) as i32,
                            (height as f64 * scale * next) as i32,
                        );
                    }
                    let serial = zoom_serial.get().wrapping_add(1);
                    zoom_serial.set(serial);
                    let image_view = image_view.clone();
                    let zoom_serial = zoom_serial.clone();
                    let frames = Cell::new(0);
                    picture.add_tick_callback(move |picture, _| {
                        if zoom_serial.get() != serial
                            || picture.paintable().as_ref() != Some(&paintable)
                        {
                            return glib::ControlFlow::Break;
                        }
                        if frames.get() == 0 {
                            frames.set(1);
                            return glib::ControlFlow::Continue;
                        }
                        {
                            let transform = viewport::Transform::new(
                                (picture.width() as f64, picture.height() as f64),
                                (width as f64, height as f64),
                                1.0,
                                (0.0, 0.0),
                            );
                            let new_position = transform.widget_point(anchor);
                            image_view
                                .hadjustment()
                                .set_value(new_position.0 - viewport_position.0);
                            image_view
                                .vadjustment()
                                .set_value(new_position.1 - viewport_position.1);
                        }
                        glib::ControlFlow::Break
                    });
                    return glib::Propagation::Stop;
                }
                if dy == 0.0
                    || controller
                        .current_event_state()
                        .contains(gtk::gdk::ModifierType::CONTROL_MASK)
                {
                    return glib::Propagation::Proceed;
                }
                navigate(&state, &picture, &label, if dy > 0.0 { 1 } else { -1 });
                glib::Propagation::Stop
            });
        }
        picture.add_controller(image_scroll);
        let file = match source {
            Source::Clipboard(texture) => {
                label.set_label(&format!(
                    "Clipboard image  ·  {} × {}",
                    texture.width(),
                    texture.height()
                ));
                picture.set_paintable(Some(&texture));
                let mut state = state.borrow_mut();
                state.clipboard_image = Some(texture);
                state.display_ready = true;
                return;
            }
            Source::File(file) => file,
        };
        // Resolve the destination once so folders and videos never start an
        // image decoder or a second, competing folder scan.
        let browse = browse.clone();
        let weak_window = window.downgrade();
        label.set_label("Opening…");
        set_image_actions(false);
        browse.set_sensitive(false);
        glib::MainContext::default().spawn_local(async move {
            let kind = file
                .query_info_future(
                    "standard::type",
                    gio::FileQueryInfoFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .await;
            if weak_window.upgrade().is_none_or(|w| !w.is_visible()) {
                return;
            }
            browse.set_sensitive(true);
            if kind.is_ok_and(|info| info.file_type() == gio::FileType::Directory) {
                browse.emit_clicked();
                open_location(file, true, state, picture, label, model);
            } else if is_video(&file.basename().unwrap_or_default().to_string_lossy()) {
                if let Some(parent) = file.parent() {
                    open_location(parent, true, state, picture, label, model);
                }
                open_selected(file);
            } else {
                set_image_actions(true);
                open_file(file, state, picture, label, model);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_folder_keeps_the_current_image_across_navigation() {
        let mut state = State::default();
        assert!(state.current_file().is_none());
        let image = gio::File::for_path("İzmir, Line 2.jpg");
        state.images = vec![gio::File::for_path("İzmir, Line 1.jpg"), image.clone()];
        state.current = 1;
        let target = state.current_file().unwrap();
        assert!(state.step(-1));
        assert!(target.equal(&image));
        assert!(!target.equal(&state.current_file().unwrap()));
    }

    #[test]
    fn moved_image_falls_back_only_to_an_available_folder() {
        let path = std::env::temp_dir().join(format!("flick-folder-{}", std::process::id()));
        let folder = gio::File::for_path(&path);
        let image = folder.child("moved.jpg");
        let context = glib::MainContext::new();
        std::fs::create_dir(&path).unwrap();
        let found = context.block_on(original_folder(&image)).unwrap();
        std::fs::remove_dir(&path).unwrap();
        assert!(found.equal(&folder));
        assert!(context.block_on(original_folder(&image)).is_err());
    }

    #[test]
    fn batches_insert_in_natural_order_without_duplicates() {
        let mut entries = vec![FolderEntry::new(gio::File::for_path(
            "/tmp/flick-test/10.png",
        ))];
        let (media, images) = insert_folder_batch(
            &mut entries,
            vec![
                gio::File::for_path("/tmp/flick-test/2.png"),
                gio::File::for_path("/tmp/flick-test/1.png"),
                gio::File::for_path("/tmp/flick-test/3.mp4"),
                gio::File::for_path("/tmp/flick-test/10.png"),
            ],
        );
        let names: Vec<_> = entries
            .iter()
            .map(|entry| {
                entry
                    .file
                    .basename()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, ["1.png", "2.png", "3.mp4", "10.png"]);
        assert_eq!(
            media.iter().map(|entry| entry.0).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(
            images.iter().map(|entry| entry.0).collect::<Vec<_>>(),
            [0, 1]
        );
    }

    #[test]
    fn a_copy_added_during_discovery_is_not_duplicated_or_mis_select_current() {
        let original = gio::File::for_path("/tmp/flick-shared/5.png");
        let copy = gio::File::for_path("/tmp/flick-shared/3-rotated.png");
        let mut state = State::default();
        state.images.push(original.clone());
        state
            .folder_entries
            .push(FolderEntry::new(original.clone()));
        state.merge_entries(vec![copy.clone()]).unwrap();
        let scan = vec![
            gio::File::for_path("/tmp/flick-shared/1.png"),
            copy.clone(),
            original.clone(),
            gio::File::for_path("/tmp/flick-shared/10.mp4"),
        ];
        let (media, images, changed) = state.merge_entries(scan).unwrap();
        assert!(changed);
        assert_eq!(media.len(), 2);
        assert_eq!(images.len(), 1);
        assert_eq!(state.folder_entries.len(), 4);
        assert_eq!(state.images.len(), 3);
        assert!(state.images[state.current].equal(&original));
        assert_eq!(
            state.images.iter().filter(|file| file.equal(&copy)).count(),
            1
        );
    }

    #[test]
    fn large_mixed_folder_batches_preserve_order_and_model_positions() {
        let mut entries = Vec::new();
        let mut media_model: Vec<String> = Vec::new();
        let mut image_model: Vec<String> = Vec::new();
        let files: Vec<_> = (0..10_000)
            .map(|i| {
                let n = (i * 7919) % 10_000;
                let ext = if n % 7 == 0 { "mp4" } else { "png" };
                gio::File::for_path(format!("/tmp/flick-merge-test/{n}.{ext}"))
            })
            .collect();
        for batch in files.chunks(128) {
            let mut additions = batch.to_vec();
            additions.push(batch[0].clone());
            if !entries.is_empty() {
                additions.push(files[0].clone());
            }
            let (media, images) = insert_folder_batch(&mut entries, additions);
            for (position, uri) in media {
                media_model.insert(position as usize, uri);
            }
            for (position, uri) in images {
                image_model.insert(position as usize, uri);
            }
            assert_eq!(
                media_model,
                entries
                    .iter()
                    .map(|entry| entry.uri.clone())
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                image_model,
                entries
                    .iter()
                    .filter(|entry| entry.image)
                    .map(|entry| entry.uri.clone())
                    .collect::<Vec<_>>()
            );
        }
        assert_eq!(entries.len(), 10_000);
        assert!(entries.windows(2).all(|pair| pair[0]
            .key
            .cmp(&pair[1].key)
            .then_with(|| pair[0].uri.cmp(&pair[1].uri))
            .is_lt()));
    }

    #[test]
    fn network_errors_offer_retry_without_treating_corrupt_local_images_as_disconnects() {
        let disconnected = glib::Error::new(gio::IOErrorEnum::NotConnected, "disconnected");
        let remote_failure = glib::Error::new(gio::IOErrorEnum::Failed, "backend unavailable");
        let corrupt = glib::Error::new(gio::IOErrorEnum::InvalidData, "bad image");
        let cancelled = glib::Error::new(gio::IOErrorEnum::Cancelled, "cancelled");
        assert!(connection_error(true, &disconnected));
        assert!(connection_error(false, &remote_failure));
        assert!(!connection_error(true, &remote_failure));
        assert!(!connection_error(false, &corrupt));
        assert!(!connection_error(false, &cancelled));
    }

    #[test]
    fn thumbnail_scroll_target_only_moves_enough_to_reveal_the_tile() {
        assert_eq!(
            visible_scroll_target(50.0, 0.0, 1000.0, 200.0, 10.0, 90.0),
            50.0
        );
        assert_eq!(
            visible_scroll_target(50.0, 0.0, 1000.0, 200.0, -20.0, 60.0),
            22.0
        );
        assert_eq!(
            visible_scroll_target(50.0, 0.0, 1000.0, 200.0, 140.0, 220.0),
            78.0
        );
        assert_eq!(
            visible_scroll_target(790.0, 0.0, 1000.0, 200.0, 190.0, 270.0),
            800.0
        );
    }

    #[test]
    fn navigation_retains_overlapping_preloads_and_cancels_obsolete_ones() {
        let keep = gio::File::for_path("/tmp/flick-neighbor-keep.png");
        let obsolete = gio::File::for_path("/tmp/flick-neighbor-obsolete.png");
        let keep_cancel = gio::Cancellable::new();
        let obsolete_cancel = gio::Cancellable::new();
        let already_cancelled = gio::Cancellable::new();
        already_cancelled.cancel();
        let cancelled_file = gio::File::for_path("/tmp/flick-neighbor-cancelled.png");
        let mut preloads = HashMap::from([
            (keep.uri().to_string(), keep_cancel.clone()),
            (obsolete.uri().to_string(), obsolete_cancel.clone()),
            (cancelled_file.uri().to_string(), already_cancelled),
        ]);
        retain_preloads(&mut preloads, &[keep.clone(), cancelled_file]);
        assert!(!keep_cancel.is_cancelled());
        assert!(obsolete_cancel.is_cancelled());
        assert_eq!(preloads.len(), 1);
        assert!(preloads.contains_key(keep.uri().as_str()));
    }

    #[test]
    fn discovery_schedules_neighbors_only_after_selected_image_is_ready() {
        let _lock = TEST_MAIN_CONTEXT_LOCK.lock().unwrap();
        let context = glib::MainContext::default();
        let _guard = context.acquire().expect("main context available");
        let first = gio::File::for_path("/tmp/flick-discovery-1.png");
        let second = gio::File::for_path("/tmp/flick-discovery-2.png");
        let third = gio::File::for_path("/tmp/flick-discovery-3.png");
        let state = Rc::new(RefCell::new(State::default()));
        {
            let mut state = state.borrow_mut();
            state.images.push(first.clone());
            state.folder_entries.push(FolderEntry::new(first.clone()));
        }
        merge_folder_files(&state, vec![second.clone()]);
        assert!(state.borrow().preload_cancel.is_empty());
        state.borrow().loader.seed_display_for_test(&first);
        merge_folder_files(&state, vec![third.clone()]);
        let state = state.borrow();
        assert!(state.preload_cancel.contains_key(second.uri().as_str()));
        assert!(state.preload_cancel.contains_key(third.uri().as_str()));
        for cancel in state.preload_cancel.values() {
            cancel.cancel();
        }
    }

    #[test]
    fn navigation_stops_at_both_ends() {
        let mut state = State {
            images: ["1.png", "2.png", "10.png"]
                .into_iter()
                .map(gio::File::for_path)
                .collect(),
            direction: 1,
            ..State::default()
        };
        assert!(!state.step(-1));
        assert!(state.step(1));
        assert!(state.step(1));
        assert!(!state.step(1));
        assert_eq!(state.current, 2);
        assert!(state.step(-1));
        assert!(state.step(-1));
        assert!(!state.step(-1));
        assert_eq!(state.current, 0);
    }
}
