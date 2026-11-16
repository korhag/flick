use gtk::prelude::*;
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub struct VideoPlayer {
    pub widget: gtk::Video,
    label: gtk::Label,
    serial: Cell<u64>,
    read: RefCell<Option<gio::Cancellable>>,
}
impl VideoPlayer {
    pub fn new(label: &gtk::Label) -> Rc<Self> {
        let widget = gtk::Video::new();
        widget.set_autoplay(false);
        widget.set_hexpand(true);
        widget.set_vexpand(true);
        Rc::new(Self {
            widget,
            label: label.clone(),
            serial: Cell::new(0),
            read: RefCell::new(None),
        })
    }
    pub fn stop(&self) {
        self.serial.set(self.serial.get().wrapping_add(1));
        if let Some(cancel) = self.read.borrow_mut().take() {
            cancel.cancel();
        }
        if let Some(stream) = self.widget.media_stream() {
            stream.pause();
            if let Ok(file) = stream.downcast::<gtk::MediaFile>() {
                file.clear();
            }
        }
        self.widget.set_media_stream(None::<&gtk::MediaStream>);
    }
    fn update_status(&self, stream: &gtk::MediaFile, generation: u64, name: &str) {
        if generation != self.serial.get() {
            return;
        }
        if let Some(error) = stream.error() {
            self.label.set_label(&format!(
                "Cannot play {name}. Check the file or installed video codecs."
            ));
            self.label.set_tooltip_text(Some(&error.to_string()));
        } else if stream.is_prepared() {
            self.label.set_label(name);
            self.label.set_tooltip_text(None);
        } else {
            self.label.set_label(&format!("{name} — Loading video…"));
        }
    }

    pub fn open(self: &Rc<Self>, file: gio::File) {
        self.stop();
        let generation = self.serial.get();
        let name = file
            .basename()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.label.set_label(&format!("{name} — Loading video…"));
        self.label.set_tooltip_text(None);
        let cancel = gio::Cancellable::new();
        *self.read.borrow_mut() = Some(cancel.clone());
        let player = self.clone();
        file.read_async(glib::Priority::DEFAULT, Some(&cancel), move |result| {
            if generation != player.serial.get() {
                return;
            }
            match result {
                Ok(input) => {
                    let stream = gtk::MediaFile::for_input_stream(&input);
                    let weak_player = Rc::downgrade(&player);
                    let status_name = name.clone();
                    stream.connect_error_notify(move |stream| {
                        if let Some(player) = weak_player.upgrade() {
                            player.update_status(stream, generation, &status_name);
                        }
                    });
                    let weak_player = Rc::downgrade(&player);
                    let status_name = name.clone();
                    stream.connect_prepared_notify(move |stream| {
                        if let Some(player) = weak_player.upgrade() {
                            player.update_status(stream, generation, &status_name);
                        }
                    });
                    player.widget.set_media_stream(Some(&stream));
                    stream.pause();
                    player.update_status(&stream, generation, &name);
                }
                Err(error) => player
                    .label
                    .set_label(&format!("Cannot open {name}: {error}")),
            }
        });
    }
}
