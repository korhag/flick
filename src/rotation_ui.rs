use crate::{rotation, show, State};
use gtk::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

const PREVIEW_EDGE: i32 = 1280;

// Only the source bytes are retained at full resolution. Preview decoding runs
// on a worker and never expands a smaller image just to display it.
struct PreviewPixels {
    data: Vec<u8>,
    width: i32,
    height: i32,
    stride: i32,
    alpha: bool,
}

fn decode_preview(data: &[u8]) -> Result<PreviewPixels, String> {
    let loader = gdk_pixbuf::PixbufLoader::new();
    loader.connect_size_prepared(|loader, width, height| {
        let max = width.max(height);
        if max > PREVIEW_EDGE {
            let width = ((width as i64 * PREVIEW_EDGE as i64) / max as i64).max(1) as i32;
            let height = ((height as i64 * PREVIEW_EDGE as i64) / max as i64).max(1) as i32;
            loader.set_size(width, height);
        }
    });
    loader.write(data).map_err(|error| error.to_string())?;
    loader.close().map_err(|error| error.to_string())?;
    let image = loader.pixbuf().ok_or("Image decoder produced no preview")?;
    let image = image.apply_embedded_orientation().unwrap_or(image);
    Ok(PreviewPixels {
        data: image.read_pixel_bytes().as_ref().to_vec(),
        width: image.width(),
        height: image.height(),
        stride: image.rowstride(),
        alpha: image.has_alpha(),
    })
}

impl PreviewPixels {
    fn into_pixbuf(self) -> gdk_pixbuf::Pixbuf {
        gdk_pixbuf::Pixbuf::from_bytes(
            &glib::Bytes::from_owned(self.data),
            gdk_pixbuf::Colorspace::Rgb,
            self.alpha,
            8,
            self.width,
            self.height,
            self.stride,
        )
    }
}

pub struct Pending {
    pub original: Arc<[u8]>,
    pub revision: Option<String>,
    image: gdk_pixbuf::Pixbuf,
    preview: Option<gdk::Texture>,
    pub turns: u8,
}

impl Pending {
    pub fn texture(&self) -> Option<gdk::Texture> {
        self.preview.clone()
    }

    fn update_preview(&mut self) {
        let angle = match self.turns {
            1 => gdk_pixbuf::PixbufRotation::Clockwise,
            2 => gdk_pixbuf::PixbufRotation::Upsidedown,
            3 => gdk_pixbuf::PixbufRotation::Counterclockwise,
            _ => gdk_pixbuf::PixbufRotation::None,
        };
        self.preview = self
            .image
            .rotate_simple(angle)
            .map(|image| gdk::Texture::for_pixbuf(&image));
    }
}

pub struct RotationUi {
    pub state: Rc<RefCell<State>>,
    pub picture: gtk::Picture,
    pub label: gtk::Label,
    pub window: glib::WeakRef<gtk::ApplicationWindow>,
    pub apply: gtk::Button,
    pub discard: gtk::Button,
    pub items: Rc<RefCell<Vec<glib::WeakRef<gtk::ListItem>>>>,
    pub thumbnail_tasks: crate::media::TileTasks,
    pub thumbnails_visible: Rc<Cell<bool>>,
    pub busy: Cell<bool>,
}

impl RotationUi {
    pub fn refresh(&self) {
        let state = self.state.borrow();
        let count = state.pending.len();
        self.apply.set_label(&format!("Apply Rotations ({count})"));
        self.apply.set_visible(count > 0);
        self.discard.set_visible(count > 0);
        self.apply.set_sensitive(!self.busy.get());
        self.discard.set_sensitive(!self.busy.get());
        drop(state);
        let mut items = self.items.borrow_mut();
        items.retain(|weak| {
            let Some(item) = weak.upgrade() else {
                return false;
            };
            crate::media::bind_thumbnail(
                &item,
                &self.state,
                &self.thumbnail_tasks,
                self.thumbnails_visible.get(),
            );
            true
        });
        drop(items);
        show(&self.state, &self.picture, &self.label);
    }

    pub fn rotate(self: &Rc<Self>, files: Vec<gio::File>, delta: u8) {
        if self.busy.replace(true) {
            return;
        }
        let ui = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let mut failures = Vec::new();
            for file in files {
                let uri = file.uri().to_string();
                let existing = ui.state.borrow().pending.contains_key(&uri);
                if !existing {
                    let (bytes, revision) = match file.load_contents_future().await {
                        Ok(v) => v,
                        Err(e) => {
                            failures.push(format!("{}: {e}", file.parse_name()));
                            continue;
                        }
                    };
                    let format = match rotation::format_kind(&bytes) {
                        Ok(format) => format,
                        Err(error) => {
                            failures.push(format!("{}: {error}", file.parse_name()));
                            continue;
                        }
                    };
                    if format == rotation::FormatKind::Png {
                        if let Err(error) = rotation::reject_animated_png(&bytes) {
                            failures.push(format!("{}: {error}", file.parse_name()));
                            continue;
                        }
                    }
                    let data: Arc<[u8]> = Arc::from(bytes.as_ref());
                    let source = data.clone();
                    let image = match gio::spawn_blocking(move || decode_preview(&source)).await {
                        Ok(Ok(image)) => image.into_pixbuf(),
                        Ok(Err(error)) => {
                            failures.push(format!("{}: {error}", file.parse_name()));
                            continue;
                        }
                        Err(_) => {
                            failures.push(format!("{}: preview worker failed", file.parse_name()));
                            continue;
                        }
                    };
                    ui.state.borrow_mut().pending.insert(
                        uri.clone(),
                        Pending {
                            original: data,
                            revision: revision.map(|v| v.to_string()),
                            image,
                            preview: None,
                            turns: 0,
                        },
                    );
                }
                let mut state = ui.state.borrow_mut();
                let edit = state.pending.get_mut(&uri).unwrap();
                edit.turns = (edit.turns + delta) % 4;
                if edit.turns == 0 {
                    state.pending.remove(&uri);
                } else {
                    edit.update_preview();
                }
                drop(state);
                ui.refresh();
            }
            ui.busy.set(false);
            ui.refresh();
            if !failures.is_empty() {
                ui.error("Some images could not be loaded", &failures.join("\n"));
            }
        });
    }

    pub fn error(&self, title: &str, detail: &str) {
        if let Some(window) = self.window.upgrade() {
            gtk::AlertDialog::builder()
                .message(title)
                .detail(detail)
                .build()
                .show(Some(&window));
        }
    }

    pub fn apply(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let count = self.state.borrow().pending.len();
        if count == 0 {
            return;
        }
        let dialog = gtk::AlertDialog::builder()
            .message(format!("Apply rotations to {count} images?"))
            .detail("Copies keep the originals. Replacing originals writes each file separately.")
            .buttons(["Cancel", "Save Copies", "Replace Originals"])
            .cancel_button(0)
            .default_button(1)
            .build();
        let ui = self.clone();
        dialog.choose(Some(&window), None::<&gio::Cancellable>, move |response| {
            let replace = match response {
                Ok(1) => false,
                Ok(2) => true,
                _ => return,
            };
            ui.save(replace);
        });
    }

    fn save(self: &Rc<Self>, replace: bool) {
        if self.busy.replace(true) {
            return;
        }
        let edits: Vec<_> = self
            .state
            .borrow()
            .pending
            .iter()
            .map(|(uri, edit)| {
                (
                    uri.clone(),
                    edit.original.clone(),
                    edit.revision.clone(),
                    edit.turns,
                )
            })
            .collect();
        let total = edits.len();
        let ui = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let mut failures = Vec::new();
            let mut succeeded = Vec::new();
            for (index, (uri, original, revision, turns)) in edits.into_iter().enumerate() {
                ui.apply
                    .set_label(&format!("Saving {}/{total}…", index + 1));
                let task_uri = uri.clone();
                let result = gio::spawn_blocking(move || {
                    let bytes = rotation::rotate(&original, turns)?;
                    let file = gio::File::for_uri(&task_uri);
                    if replace {
                        rotation::replace(&file, &bytes, revision.as_deref())?;
                        Ok(file)
                    } else {
                        rotation::save_copy(&file, &bytes)
                    }
                })
                .await;
                match result {
                    Ok(Ok(saved)) => {
                        let add_copy = {
                            let mut state = ui.state.borrow_mut();
                            state.pending.remove(&uri);
                            if replace {
                                state.loader.forget_revision(&uri);
                            }
                            !replace
                                && saved
                                    .parent()
                                    .zip(state.scan_folder.clone())
                                    .is_some_and(|(parent, folder)| parent.equal(&folder))
                        };
                        if add_copy {
                            crate::merge_folder_files(&ui.state, vec![saved.clone()]);
                        }
                        succeeded.push(saved.parse_name().to_string());
                    }
                    Ok(Err(error)) => failures.push(format!(
                        "{}: {error}",
                        gio::File::for_uri(&uri).parse_name()
                    )),
                    Err(_) => failures.push(format!("{uri}: rotation worker failed")),
                }
            }
            ui.busy.set(false);
            ui.refresh();
            let mut summary = format!("Saved {} of {total} images.", succeeded.len());
            if !succeeded.is_empty() {
                summary.push_str(&format!("\n\nSaved:\n{}", succeeded.join("\n")));
            }
            if !failures.is_empty() {
                summary.push_str(&format!("\n\nStill pending:\n{}", failures.join("\n")));
            }
            ui.error("Rotation results", &summary);
        });
    }
}

pub fn selected_files(state: &State) -> Vec<gio::File> {
    let Some(selection) = &state.selection else {
        return Vec::new();
    };
    state
        .images
        .iter()
        .enumerate()
        .filter_map(|(index, file)| selection.is_selected(index as u32).then(|| file.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_preview_limits_large_images_without_enlarging_small_ones() {
        for (width, height, expected) in [(3200, 1600, (1280, 640)), (48, 96, (48, 96))] {
            let image =
                gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, width, height)
                    .unwrap();
            image.fill(0xff000080);
            let encoded = image.save_to_bufferv("png", &[]).unwrap();
            let preview = decode_preview(&encoded).unwrap().into_pixbuf();
            assert_eq!((preview.width(), preview.height()), expected);
            assert!(preview.has_alpha());
            assert_eq!(&preview.read_pixel_bytes()[..4], &[255, 0, 0, 128]);
        }
    }

    #[test]
    fn rotation_preview_rejects_corrupt_input() {
        assert!(decode_preview(b"not an image").is_err());
    }
}
