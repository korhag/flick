use crate::{is_video, media, State};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

pub struct FolderGrid {
    pub widget: gtk::Box,
    pub view: gtk::GridView,
    pub selection: gtk::SingleSelection,
    pub model: gtk::StringList,
    visible: Rc<Cell<bool>>,
    items: Rc<RefCell<Vec<glib::WeakRef<gtk::ListItem>>>>,
    tasks: media::TileTasks,
    state: Rc<RefCell<State>>,
}

fn update_tile(
    item: &gtk::ListItem,
    state: &Rc<RefCell<State>>,
    tasks: &media::TileTasks,
    visible: bool,
) {
    let key = item.as_ptr() as usize;
    if let Some(cancel) = tasks.borrow_mut().remove(&key) {
        cancel.cancel();
    }
    let Some(value) = item.item().and_downcast::<gtk::StringObject>() else {
        return;
    };
    let Some(container) = item.child().and_downcast::<gtk::Box>() else {
        return;
    };
    let Some(overlay) = container.first_child().and_downcast::<gtk::Overlay>() else {
        return;
    };
    let Some(picture) = overlay.child().and_downcast::<gtk::Picture>() else {
        return;
    };
    let Some(badge) = overlay.last_child().and_downcast::<gtk::Image>() else {
        return;
    };
    let Some(label) = container.last_child().and_downcast::<gtk::Label>() else {
        return;
    };
    let uri = value.string().to_string();
    let file = gio::File::for_uri(&uri);
    let video = is_video(&file.basename().unwrap_or_default().to_string_lossy());
    label.set_label(&file.basename().unwrap_or_default().to_string_lossy());
    badge.set_visible(video);
    let (loader, pending) = {
        let state = state.borrow();
        (
            state.loader.clone(),
            state.pending.get(&uri).and_then(|edit| edit.texture()),
        )
    };
    if let Some(texture) = pending.or_else(|| loader.cached_thumbnail(&uri)) {
        picture.set_paintable(Some(&texture));
        return;
    }
    picture.set_paintable(None::<&gdk::Paintable>);
    if !visible {
        return;
    }
    let cancel = gio::Cancellable::new();
    tasks.borrow_mut().insert(key, cancel.clone());
    let weak_item = item.downgrade();
    let state = state.clone();
    let captured_uri = uri.clone();
    let finish = move |result: Result<gdk::Texture, glib::Error>| {
        let Some(item) = weak_item.upgrade() else {
            return;
        };
        let Some(value) = item.item().and_downcast::<gtk::StringObject>() else {
            return;
        };
        if value.string() != captured_uri || state.borrow().pending.contains_key(&captured_uri) {
            return;
        }
        let Some(container) = item.child().and_downcast::<gtk::Box>() else {
            return;
        };
        let Some(overlay) = container.first_child().and_downcast::<gtk::Overlay>() else {
            return;
        };
        let Some(picture) = overlay.child().and_downcast::<gtk::Picture>() else {
            return;
        };
        match result {
            Ok(texture) => picture.set_paintable(Some(&texture)),
            Err(_) => {
                let theme =
                    gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&picture));
                let icon = theme.lookup_icon(
                    if video {
                        "video-x-generic-symbolic"
                    } else {
                        "image-missing-symbolic"
                    },
                    &[],
                    48,
                    1,
                    gtk::TextDirection::None,
                    gtk::IconLookupFlags::empty(),
                );
                picture.set_paintable(Some(&icon));
            }
        }
    };
    if video {
        loader.read_video_thumbnail(file, cancel, finish);
    } else {
        loader.read_thumbnail(file, cancel, finish);
    }
}

impl FolderGrid {
    pub fn new(state: Rc<RefCell<State>>, initial_size: i32) -> Rc<Self> {
        let model = gtk::StringList::new(&[]);
        let selection = gtk::SingleSelection::new(Some(model.clone()));
        selection.set_autoselect(true);
        let factory = gtk::SignalListItemFactory::new();
        let visible = Rc::new(Cell::new(false));
        let tasks: media::TileTasks = Rc::new(RefCell::new(HashMap::new()));
        let items: Rc<RefCell<Vec<glib::WeakRef<gtk::ListItem>>>> =
            Rc::new(RefCell::new(Vec::new()));
        let size = gtk::Adjustment::new(initial_size as f64, 96.0, 256.0, 8.0, 16.0, 0.0);
        {
            let items = items.clone();
            let size = size.clone();
            factory.connect_setup(move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                items.borrow_mut().push(item.downgrade());
                let container = gtk::Box::new(gtk::Orientation::Vertical, 4);
                let overlay = gtk::Overlay::new();
                let picture = gtk::Picture::new();
                picture.set_can_shrink(true);
                picture.set_content_fit(gtk::ContentFit::Contain);
                let height = size.value() as i32;
                picture.set_size_request(height * 4 / 3, height);
                let weak_picture = picture.downgrade();
                size.connect_value_changed(move |size| {
                    if let Some(picture) = weak_picture.upgrade() {
                        let height = size.value() as i32;
                        picture.set_size_request(height * 4 / 3, height);
                    }
                });
                overlay.set_child(Some(&picture));
                let badge = gtk::Image::from_icon_name("media-playback-start-symbolic");
                badge.set_halign(gtk::Align::End);
                badge.set_valign(gtk::Align::End);
                badge.add_css_class("flick-video-badge");
                overlay.add_overlay(&badge);
                let label = gtk::Label::new(None);
                label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                label.set_max_width_chars(22);
                container.append(&overlay);
                container.append(&label);
                item.set_child(Some(&container));
            });
        }
        {
            let state = state.clone();
            let tasks = tasks.clone();
            let visible = visible.clone();
            factory.connect_bind(move |_, item| {
                update_tile(
                    item.downcast_ref::<gtk::ListItem>().unwrap(),
                    &state,
                    &tasks,
                    visible.get(),
                )
            });
        }
        {
            let tasks = tasks.clone();
            factory.connect_unbind(move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                if let Some(cancel) = tasks.borrow_mut().remove(&(item.as_ptr() as usize)) {
                    cancel.cancel();
                }
            });
        }
        let view = gtk::GridView::new(Some(selection.clone()), Some(factory));
        view.set_min_columns(1);
        view.set_max_columns(20);
        view.set_single_click_activate(true);
        view.set_vexpand(true);
        let scroll = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .vexpand(true)
            .child(&view)
            .build();
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let hint = gtk::Label::new(Some("Folder contents"));
        hint.set_hexpand(true);
        hint.set_halign(gtk::Align::Start);
        header.append(&hint);
        header.append(&gtk::Label::new(Some("Thumbnail size")));
        let scale = gtk::Scale::new(gtk::Orientation::Horizontal, Some(&size));
        scale.set_size_request(150, -1);
        scale.set_draw_value(false);
        header.append(&scale);
        size.connect_value_changed(move |size| crate::save_grid_size(size.value() as i32));
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 8);
        widget.append(&header);
        widget.append(&scroll);
        Rc::new(Self {
            widget,
            view,
            selection,
            model,
            visible,
            items,
            tasks,
            state,
        })
    }
    pub fn show(&self, uri: Option<&str>) {
        self.visible.set(true);
        if let Some(uri) = uri {
            if let Some(index) = (0..self.model.n_items())
                .find(|index| self.model.string(*index).as_deref() == Some(uri))
            {
                self.selection.set_selected(index);
                self.view
                    .scroll_to(index, gtk::ListScrollFlags::FOCUS, None);
            }
        }
        for item in self.items.borrow().iter().filter_map(|weak| weak.upgrade()) {
            update_tile(&item, &self.state, &self.tasks, true);
        }
        self.view.grab_focus();
    }
    pub fn hide(&self) {
        self.visible.set(false);
        for (_, cancel) in self.tasks.borrow_mut().drain() {
            cancel.cancel();
        }
    }
    pub fn selected_file(&self) -> Option<gio::File> {
        self.selection
            .selected_item()
            .and_downcast::<gtk::StringObject>()
            .map(|value| gio::File::for_uri(&value.string()))
    }
}
