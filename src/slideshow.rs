use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::{Rc, Weak},
    time::Duration,
};

use crate::{is_image, save_settings, show, State};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Playback {
    Stopped,
    Playing,
    Paused,
}

pub struct Slideshow {
    state: Weak<RefCell<State>>,
    picture: glib::WeakRef<gtk::Picture>,
    label: glib::WeakRef<gtk::Label>,
    image_view: Cell<bool>,
    playback: Cell<Playback>,
    visited: RefCell<HashSet<String>>,
    timer: RefCell<Option<glib::SourceId>>,
    pub menu: gtk::MenuButton,
    popover: gtk::Popover,
    play: gtk::Button,
    stop: gtk::Button,
    seconds: gtk::SpinButton,
    order: gtk::DropDown,
    looping: gtk::CheckButton,
}

impl Slideshow {
    pub fn new(
        state: &Rc<RefCell<State>>,
        picture: &gtk::Picture,
        label: &gtk::Label,
        settings: &glib::KeyFile,
    ) -> Rc<Self> {
        let play = gtk::Button::with_label("Play");
        let stop = gtk::Button::with_label("Stop");
        let seconds = gtk::SpinButton::with_range(1.0, 3600.0, 1.0);
        seconds.set_numeric(true);
        seconds.set_value(
            settings
                .integer("Slideshow", "seconds")
                .unwrap_or(5)
                .clamp(1, 3600) as f64,
        );
        let order = gtk::DropDown::from_strings(&["Ordered", "Shuffle"]);
        order.set_selected(u32::from(
            settings.boolean("Slideshow", "shuffle").unwrap_or(false),
        ));
        let looping = gtk::CheckButton::with_label("Loop");
        looping.set_active(settings.boolean("Slideshow", "loop").unwrap_or(true));

        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        for (text, widget) in [
            ("Seconds per image", seconds.upcast_ref::<gtk::Widget>()),
            ("Order", order.upcast_ref::<gtk::Widget>()),
        ] {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let caption = gtk::Label::new(Some(text));
            caption.set_hexpand(true);
            caption.set_xalign(0.0);
            caption.set_mnemonic_widget(Some(widget));
            row.append(&caption);
            row.append(widget);
            content.append(&row);
        }
        content.append(&looping);
        let playback = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        playback.append(&play);
        playback.append(&stop);
        content.append(&playback);
        let popover = gtk::Popover::new();
        popover.set_child(Some(&content));
        let menu = gtk::MenuButton::builder()
            .label("Slideshow")
            .popover(&popover)
            .build();
        let slideshow = Rc::new(Self {
            state: Rc::downgrade(state),
            picture: picture.downgrade(),
            label: label.downgrade(),
            image_view: Cell::new(true),
            playback: Cell::new(Playback::Stopped),
            visited: RefCell::new(HashSet::new()),
            timer: RefCell::new(None),
            menu,
            popover,
            play,
            stop,
            seconds,
            order,
            looping,
        });
        let weak = Rc::downgrade(&slideshow);
        slideshow.play.connect_clicked(move |_| {
            if let Some(slideshow) = weak.upgrade() {
                slideshow.toggle_playback();
                slideshow.menu.popdown();
            }
        });
        let weak = Rc::downgrade(&slideshow);
        slideshow.stop.connect_clicked(move |_| {
            if let Some(slideshow) = weak.upgrade() {
                slideshow.stop();
                slideshow.menu.popdown();
            }
        });
        let weak = Rc::downgrade(&slideshow);
        slideshow.seconds.connect_value_changed(move |seconds| {
            save_settings(|settings| {
                settings.set_integer("Slideshow", "seconds", seconds.value_as_int())
            });
            if let Some(slideshow) = weak.upgrade() {
                slideshow.restart_timer();
            }
        });
        let weak = Rc::downgrade(&slideshow);
        slideshow.order.connect_selected_notify(move |order| {
            save_settings(|settings| {
                settings.set_boolean("Slideshow", "shuffle", order.selected() == 1)
            });
            if let Some(slideshow) = weak.upgrade() {
                slideshow.visited.borrow_mut().clear();
                slideshow.restart_timer();
            }
        });
        slideshow.looping.connect_toggled(|looping| {
            save_settings(|settings| {
                settings.set_boolean("Slideshow", "loop", looping.is_active())
            });
        });
        slideshow.refresh();
        slideshow
    }

    pub fn menu_is_open(&self) -> bool {
        self.popover.is_mapped()
    }

    pub fn set_image_view(&self, image_view: bool) {
        self.image_view.set(image_view);
        if image_view {
            self.refresh();
        } else {
            self.stop();
        }
    }

    fn can_play(&self) -> bool {
        self.image_view.get()
            && self.state.upgrade().is_some_and(|state| {
                state
                    .borrow()
                    .images
                    .iter()
                    .filter(|file| eligible(file))
                    .nth(1)
                    .is_some()
            })
    }

    pub fn refresh(&self) {
        let can_play = self.can_play();
        self.menu.set_sensitive(can_play);
        let playback = self.playback.get();
        self.play.set_sensitive(can_play);
        self.stop.set_sensitive(playback != Playback::Stopped);
        self.play.set_label(match playback {
            Playback::Stopped => "Play",
            Playback::Playing => "Pause",
            Playback::Paused => "Resume",
        });
        self.menu.set_label(match playback {
            Playback::Stopped => "Slideshow",
            Playback::Playing => "Slideshow Playing",
            Playback::Paused => "Slideshow Paused",
        });
    }

    fn toggle_playback(self: &Rc<Self>) {
        if !self.can_play() {
            return;
        }
        let next = match self.playback.get() {
            Playback::Playing => Playback::Paused,
            Playback::Stopped | Playback::Paused => Playback::Playing,
        };
        self.playback.set(next);
        self.refresh();
        self.restart_timer();
    }

    pub fn stop(&self) {
        self.playback.set(Playback::Stopped);
        self.cancel_timer();
        self.visited.borrow_mut().clear();
        self.refresh();
    }

    fn cancel_timer(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
    }

    pub fn image_changed(&self, file: &gio::File) {
        self.cancel_timer();
        if self.playback.get() != Playback::Stopped && self.order.selected() == 1 {
            self.visited.borrow_mut().insert(file.uri().to_string());
        }
    }

    pub fn restart_timer(self: &Rc<Self>) {
        self.cancel_timer();
        if self.playback.get() != Playback::Playing {
            return;
        }
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let state = state.borrow();
        if let Some(file) = state
            .images
            .get(state.current)
            .filter(|_| self.order.selected() == 1)
        {
            self.visited.borrow_mut().insert(file.uri().to_string());
        }
        if !state.display_ready {
            return;
        }
        let weak = Rc::downgrade(self);
        let delay = Duration::from_secs(self.seconds.value_as_int() as u64);
        self.timer
            .replace(Some(glib::timeout_add_local_once(delay, move || {
                if let Some(slideshow) = weak.upgrade() {
                    slideshow.timer.take();
                    slideshow.advance();
                }
            })));
    }

    fn advance(&self) {
        let (Some(state), Some(picture), Some(label)) = (
            self.state.upgrade(),
            self.picture.upgrade(),
            self.label.upgrade(),
        ) else {
            self.stop();
            return;
        };
        let next = {
            let state = state.borrow();
            next_image(
                &state.images,
                state.current,
                self.order.selected() == 1,
                self.looping.is_active(),
                &mut self.visited.borrow_mut(),
            )
        };
        if let Some(next) = next {
            {
                let mut state = state.borrow_mut();
                state.direction = if next > state.current { 1 } else { -1 };
                state.current = next;
            }
            show(&state, &picture, &label);
        } else {
            self.stop();
        }
    }
}

impl Drop for Slideshow {
    fn drop(&mut self) {
        self.cancel_timer();
    }
}

fn eligible(file: &gio::File) -> bool {
    file.basename()
        .is_some_and(|name| is_image(&name.to_string_lossy()))
}

fn next_image(
    images: &[gio::File],
    current: usize,
    shuffle: bool,
    looping: bool,
    visited: &mut HashSet<String>,
) -> Option<usize> {
    let available = images
        .iter()
        .enumerate()
        .filter(|(index, file)| *index != current && eligible(file));
    if !shuffle {
        return available
            .clone()
            .find_map(|(index, _)| (index > current).then_some(index))
            .or_else(|| {
                looping
                    .then(|| available.map(|(index, _)| index).next())
                    .flatten()
            });
    }
    let mut remaining: Vec<_> = available
        .clone()
        .filter_map(|(index, file)| (!visited.contains(file.uri().as_str())).then_some(index))
        .collect();
    if remaining.is_empty() && looping {
        visited.clear();
        remaining.extend(available.map(|(index, _)| index));
    }
    let count = i32::try_from(remaining.len()).ok()?;
    (count > 0).then(|| remaining[glib::random_int_range(0, count) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_playback_skips_video_and_wraps_only_with_loop_enabled() {
        let images = ["a.png", "b.mp4", "c.webp"].map(gio::File::for_path);
        let mut visited = HashSet::new();
        assert_eq!(next_image(&images, 0, false, false, &mut visited), Some(2));
        assert_eq!(next_image(&images, 2, false, false, &mut visited), None);
        assert_eq!(next_image(&images, 2, false, true, &mut visited), Some(0));
    }

    #[test]
    fn shuffle_exhausts_unplayed_images_before_repeating() {
        let images = ["a.png", "b.gif", "c.webp", "d.jpg"].map(gio::File::for_path);
        let mut current = 0;
        let mut visited = HashSet::from([images[current].uri().to_string()]);
        for _ in 1..images.len() {
            current = next_image(&images, current, true, false, &mut visited).unwrap();
            assert!(visited.insert(images[current].uri().to_string()));
        }
        assert_eq!(
            next_image(&images, current, true, false, &mut visited),
            None
        );
        assert_ne!(
            next_image(&images, current, true, true, &mut visited),
            Some(current)
        );
    }
}
