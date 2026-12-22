//! One editing session per viewer. Only system file and color pickers are transient.
use crate::annotation::{Geometry, Mark, Point, Repair, Style};
use crate::rotation::FormatKind;
use crate::Source;
use gtk::gdk::prelude::*;
use gtk::prelude::*;
use gtk::{cairo, gdk, gdk_pixbuf, gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

mod canvas;
mod document;
mod export;
mod icons;
mod input;
mod regions;
mod ui;

use canvas::Draft;
pub(crate) use export::{choose_png, save_new_png};
use export::{ExportFormat, ImageSnapshot};
use ui::Controls;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tool {
    Select,
    Move,
    Pen,
    Line,
    Arrow,
    Rectangle,
    Ellipse,
    Text,
    Eyedropper,
}

// Sampling is a temporary action layered over the current tool and selection.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Picker {
    Color,
    ShapeFill,
    Repair,
}

const TOOLS: [(Tool, &str, char); 9] = [
    (Tool::Select, "Select", 'v'),
    (Tool::Move, "Move UI", 'm'),
    (Tool::Pen, "Pen", 'p'),
    (Tool::Line, "Line", 'l'),
    (Tool::Arrow, "Arrow", 'a'),
    (Tool::Rectangle, "Rectangle", 'r'),
    (Tool::Ellipse, "Ellipse", 'e'),
    (Tool::Text, "Text", 't'),
    (Tool::Eyedropper, "Eyedropper", 'i'),
];

struct Loaded {
    image: ImageSnapshot,
    overwrite: Option<(FormatKind, String)>,
}

fn load(file: &gio::File, cancel: &gio::Cancellable) -> Result<Loaded, String> {
    let (bytes, revision) = file
        .load_contents(Some(cancel))
        .map_err(|e| e.to_string())?;
    let kind = crate::rotation::format_kind(&bytes)
        .ok()
        .filter(|k| *k != FormatKind::Png || crate::rotation::reject_animated_png(&bytes).is_ok());
    let data = match crate::png::first_frame(&bytes).ok().flatten() {
        Some(frame) => glib::Bytes::from_owned(frame),
        None => glib::Bytes::from_owned(bytes),
    };
    let stream = gio::MemoryInputStream::from_bytes(&data);
    let animation = gdk_pixbuf::PixbufAnimation::from_stream(&stream, Some(cancel))
        .map_err(|e| e.to_string())?;
    let image = animation
        .static_image()
        .ok_or("Image decoder returned no image")?;
    let image = crate::png::oriented(image, &data);
    let overwrite = kind
        .zip(revision)
        .filter(|_| {
            animation.is_static_image()
                && file
                    .query_info(
                        "access::can-write",
                        gio::FileQueryInfoFlags::NONE,
                        Some(cancel),
                    )
                    .is_ok_and(|info| {
                        info.has_attribute("access::can-write") && info.boolean("access::can-write")
                    })
        })
        .map(|(kind, revision)| (kind, revision.to_string()));
    Ok(Loaded {
        image: ImageSnapshot::capture(&image),
        overwrite,
    })
}

pub struct Session {
    root: gtk::Box,
    window: glib::WeakRef<gtk::ApplicationWindow>,
    file: Option<gio::File>,
    editor: RefCell<Option<Rc<Editor>>>,
    cancel: gio::Cancellable,
    done: Box<dyn Fn(Option<gio::File>, bool)>,
}
impl Session {
    pub fn open(
        window: &gtk::ApplicationWindow,
        root: &gtk::Box,
        source: Source,
        frame: Option<gdk_pixbuf::Pixbuf>,
        done: impl Fn(Option<gio::File>, bool) + 'static,
    ) -> Rc<Self> {
        let session = Rc::new(Self {
            root: root.clone(),
            window: window.downgrade(),
            file: match &source {
                Source::File(file) => Some(file.clone()),
                Source::Clipboard(_) => None,
            },
            editor: RefCell::new(None),
            cancel: gio::Cancellable::new(),
            done: Box::new(done),
        });
        let placeholder = gtk::Box::new(gtk::Orientation::Vertical, 12);
        placeholder.set_valign(gtk::Align::Center);
        placeholder.set_halign(gtk::Align::Center);
        placeholder.set_vexpand(true);
        let message = gtk::Label::new(Some("Preparing image…"));
        message.set_wrap(true);
        message.set_max_width_chars(60);
        let back = gtk::Button::with_label("Cancel");
        back.set_halign(gtk::Align::Center);
        back.connect_clicked(glib::clone!(
            #[weak]
            session,
            move |_| session.finish(None, false)
        ));
        placeholder.append(&message);
        placeholder.append(&back);
        root.append(&placeholder);
        back.grab_focus();
        let weak = Rc::downgrade(&session);
        let cancel = session.cancel.clone();
        glib::MainContext::default().spawn_local(async move {
            let result = match (source, frame) {
                (Source::Clipboard(texture), _) => {
                    ImageSnapshot::from_texture(&texture).map(|image| (image.into_pixbuf(), None))
                }
                (Source::File(_), Some(frame)) => Ok((frame, None)),
                (Source::File(file), None) => gio::spawn_blocking(move || load(&file, &cancel))
                    .await
                    .unwrap_or_else(|_| Err("Image loading failed".into()))
                    .map(|loaded| (loaded.image.into_pixbuf(), loaded.overwrite)),
            };
            let Some(session) = weak.upgrade() else {
                return;
            };
            if session.cancel.is_cancelled() {
                return;
            }
            match result.and_then(|(image, overwrite)| Draft::new(image).map(|d| (d, overwrite))) {
                Ok((draft, overwrite)) => {
                    session.root.remove(&placeholder);
                    let editor = Editor::new(&session, draft, overwrite, session.root.clipboard());
                    session.editor.replace(Some(editor));
                }
                Err(e) => {
                    message.set_label(&format!("Could not open image for annotation\n{e}"));
                    back.set_label("Back to viewer");
                }
            }
        });
        session
    }
    fn finish(&self, saved: Option<gio::File>, close: bool) {
        if self.cancel.is_cancelled() {
            return;
        }
        self.cancel.cancel();
        self.editor.take();
        while let Some(widget) = self.root.first_child() {
            self.root.remove(&widget);
        }
        (self.done)(saved, close);
    }
    pub fn request_exit(&self, close: bool) {
        let editor = self.editor.borrow().clone();
        if let Some(editor) = editor {
            editor.request_exit(close);
        } else {
            self.finish(None, close);
        }
    }
    pub fn key(&self, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        let editor = self.editor.borrow().clone();
        if let Some(editor) = editor {
            editor.key(key, mods)
        } else if key == gdk::Key::Escape {
            self.finish(None, false);
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    }
    pub fn release_space(&self) {
        if let Some(editor) = self.editor.borrow().as_ref() {
            if editor.draft.borrow().space {
                editor.draft.borrow_mut().space = false;
                editor.refresh();
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Prompt {
    Discard(bool),
    Overwrite,
}

struct Editor {
    session: Weak<Session>,
    clipboard: gdk::Clipboard,
    draft: RefCell<Draft>,
    overwrite: Option<(FormatKind, String)>,
    ui: Controls,
    syncing: Cell<bool>,
    busy: Cell<bool>,
    detecting: Cell<bool>,
    waiting: Cell<Option<Point>>,
    pointer: Cell<Option<(f64, f64)>>,
    prompt: Cell<Option<Prompt>>,
    text: Cell<Option<(Point, bool)>>,
}
enum Job {
    Quick,
    SaveAs(gio::File),
    Overwrite,
    Clipboard,
}
enum Output {
    Saved(gio::File),
    Copied(export::ClipboardImage),
}

impl Editor {
    fn new(
        session: &Rc<Session>,
        draft: Draft,
        overwrite: Option<(FormatKind, String)>,
        clipboard: gdk::Clipboard,
    ) -> Rc<Self> {
        let ui = Controls::new(&session.root, session.file.is_some(), overwrite.is_some());
        let editor = Rc::new(Self {
            session: Rc::downgrade(session),
            clipboard,
            draft: RefCell::new(draft),
            overwrite,
            ui,
            syncing: Cell::new(false),
            busy: Cell::new(false),
            detecting: Cell::new(false),
            waiting: Cell::new(None),
            pointer: Cell::new(None),
            prompt: Cell::new(None),
            text: Cell::new(None),
        });
        editor.wire_controls();
        editor.wire_canvas();
        editor.refresh();
        editor.ui.area.grab_focus();
        editor
    }
    fn request_exit(&self, close: bool) {
        if self.busy.get() {
            return;
        }
        self.draft.borrow_mut().cancel_drag();
        if self.draft.borrow().doc.dirty()
            || self.text.get().is_some() && !self.ui.entry.text().is_empty()
        {
            self.show_prompt(Prompt::Discard(close));
        } else if let Some(session) = self.session.upgrade() {
            session.finish(None, close);
        }
    }
    fn start_detector(self: &Rc<Self>) {
        if self.detecting.replace(true) {
            return;
        }
        let Some(session) = self.session.upgrade() else {
            return;
        };
        let cancel = session.cancel.clone();
        let image = self.draft.borrow().image.clone();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let found = gio::spawn_blocking(move || regions::detect(&image, &cancel)).await;
            let Some(editor) = weak.upgrade() else { return };
            editor.detecting.set(false);
            let mut d = editor.draft.borrow_mut();
            d.regions = found.unwrap_or_default();
            let pending = editor
                .waiting
                .take()
                .filter(|_| d.tool == Tool::Move && !d.busy());
            if let Some(p) = pending {
                d.select_region(p);
            }
            let missed = pending.is_some() && d.crop.is_none();
            drop(d);
            editor.refresh();
            if missed {
                editor.hint("No clear boundary here. Drag a rectangle around the element.");
            }
        });
    }
    fn save_as(self: &Rc<Self>) {
        let Some(session) = self.session.upgrade() else {
            return;
        };
        let Some(window) = session.window.upgrade() else {
            return;
        };
        if self.busy.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        choose_png(
            &window,
            session.file.as_ref(),
            Some(&session.cancel),
            move |result| {
                let Some(editor) = weak.upgrade() else { return };
                editor.busy.set(false);
                match result {
                    Ok(Some(target)) => editor.export(Job::SaveAs(target)),
                    Ok(None) => {}
                    Err(message) => editor.hint(&message),
                }
            },
        );
    }
    fn export(self: &Rc<Self>, job: Job) {
        let Some(session) = self.session.upgrade() else {
            return;
        };
        if matches!(job, Job::Quick) && session.file.is_none() {
            self.save_as();
            return;
        }
        if self.draft.borrow().busy() || self.busy.replace(true) {
            return;
        }
        let clipboard = matches!(job, Job::Clipboard);
        self.ui.work.set_sensitive(false);
        self.hint(if clipboard {
            "Copying image…"
        } else {
            "Saving annotation…"
        });
        let d = self.draft.borrow();
        let image = d.image.clone();
        let marks = d.doc.marks.clone();
        drop(d);
        let file = session.file.clone();
        let overwrite = self.overwrite.clone();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || -> Result<_, String> {
                if matches!(job, Job::Clipboard) {
                    return export::ClipboardImage::render(image, &marks).map(Output::Copied);
                }
                let format = if matches!(job, Job::Overwrite)
                    && matches!(overwrite, Some((FormatKind::Jpeg, _)))
                {
                    ExportFormat::Jpeg
                } else {
                    ExportFormat::Png
                };
                let bytes = image.render(&marks, format)?;
                let saved = match job {
                    Job::Clipboard => unreachable!(),
                    Job::Quick => export::new_copy(&file.ok_or("No original file")?, &bytes)?,
                    Job::SaveAs(target) => save_new_png(target, &bytes)?,
                    Job::Overwrite => {
                        let file = file.ok_or("No original file")?;
                        let (_, revision) = overwrite.ok_or("Original cannot be replaced")?;
                        crate::rotation::replace(&file, &bytes, Some(&revision))?;
                        file
                    }
                };
                Ok(Output::Saved(saved))
            })
            .await
            .unwrap_or_else(|_| Err("The render worker stopped unexpectedly.".into()));
            let Some(editor) = weak.upgrade() else { return };
            editor.busy.set(false);
            editor.ui.work.set_sensitive(true);
            editor.ui.area.grab_focus();
            match result {
                Ok(Output::Saved(saved)) => session.finish(Some(saved), false),
                Ok(Output::Copied(pixels)) => {
                    editor.clipboard.set_texture(&pixels.texture());
                    editor.hint("Image copied to clipboard");
                }
                Err(e) => editor.hint(&format!(
                    "{} — {e}",
                    if clipboard {
                        "Could not copy"
                    } else {
                        "Could not save"
                    }
                )),
            }
        });
    }
}
