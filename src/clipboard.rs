use crate::{is_image, Source};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::rc::Rc;

fn image_file(files: Vec<gio::File>) -> Option<gio::File> {
    files.into_iter().find(|file| {
        file.is_native()
            && file
                .basename()
                .is_some_and(|name| is_image(&name.to_string_lossy()))
    })
}

async fn read_image(clipboard: &gdk::Clipboard) -> Result<Source, String> {
    // Prefer the actual pixels over a link or file also offered by the owner.
    let texture = clipboard.read_texture_future().await;
    if let Ok(Some(texture)) = texture {
        return Ok(Source::Clipboard(texture));
    }
    let formats = clipboard.formats();
    if formats.contains_type(gdk::FileList::static_type())
        || formats.contain_mime_type("text/uri-list")
    {
        let value = clipboard
            .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(file) = value
            .get::<gdk::FileList>()
            .ok()
            .and_then(|list| image_file(list.files()))
        {
            return Ok(Source::File(file));
        }
    }
    if formats.contains_type(gdk::Texture::static_type()) {
        if let Err(err) = texture {
            return Err(err.to_string());
        }
    }
    Err("Copy an image or take a screenshot, then press Ctrl+V.".into())
}

pub fn shortcut(key: gdk::Key, modifiers: gdk::ModifierType, letter: char) -> bool {
    modifiers & gtk::accelerator_get_default_mod_mask() == gdk::ModifierType::CONTROL_MASK
        && key
            .to_unicode()
            .is_some_and(|c| c.eq_ignore_ascii_case(&letter))
}

pub fn save(
    ui: &Rc<crate::rotation_ui::RotationUi>,
    model: &gtk::StringList,
    button: &gtk::Button,
) {
    let Some(window) = ui.window.upgrade() else {
        return;
    };
    let Some(image) = ui.state.borrow().clipboard_image.clone() else {
        return;
    };
    if ui.busy.replace(true) {
        return;
    }
    let ui = ui.clone();
    let model = model.clone();
    let button = button.clone();
    crate::editor::choose_png(&window, None, None, move |result| {
        let target = match result {
            Ok(Some(target)) => target,
            other => {
                ui.busy.set(false);
                if let Err(detail) = other {
                    ui.error("Could not save image", &detail);
                }
                return;
            }
        };
        let Some(window) = ui.window.upgrade() else {
            return;
        };
        window.set_sensitive(false);
        button.set_label("Saving…");
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || {
                crate::editor::save_new_png(target, &image.save_to_png_bytes())
            })
            .await
            .unwrap_or_else(|_| Err("Image saving failed".into()));
            ui.busy.set(false);
            window.set_sensitive(true);
            button.set_label("Save As…");
            match result {
                Ok(file) => crate::show_saved_image(&ui, &model, &button, file),
                Err(detail) => ui.error("Could not save image", &detail),
            }
        });
    });
}

pub fn connect(
    window: &gtk::ApplicationWindow,
    welcome_status: Option<gtk::Box>,
    open: impl Fn(&gtk::ApplicationWindow, Source) + 'static,
) {
    let open = Rc::new(open);
    let paste = gio::SimpleAction::new("paste-image", None);
    let weak_window = window.downgrade();
    let on_paste = open.clone();
    paste.connect_activate(move |action, _| {
        let Some(window) = weak_window.upgrade() else {
            return;
        };
        action.set_enabled(false);
        let clipboard = window.clipboard();
        let window = window.downgrade();
        let action = action.clone();
        let open = on_paste.clone();
        glib::MainContext::default().spawn_local(async move {
            let result = read_image(&clipboard).await;
            action.set_enabled(true);
            let Some(window) = window.upgrade().filter(|w| w.is_visible()) else {
                return;
            };
            match result {
                Ok(source) => open(&window, source),
                Err(detail) => gtk::AlertDialog::builder()
                    .message("Couldn’t paste an image")
                    .detail(detail)
                    .build()
                    .show(Some(&window)),
            }
        });
    });
    window.add_action(&paste);

    // Let text entries (including annotation text) handle their own paste.
    let keys = gtk::EventControllerKey::new();
    let weak_window = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        if !shortcut(key, modifiers, 'v') {
            return glib::Propagation::Proceed;
        }
        if weak_window
            .upgrade()
            .and_then(|w| gtk::prelude::GtkWindowExt::focus(&w))
            .is_some_and(|f| f.is::<gtk::Editable>() || f.is::<gtk::TextView>())
        {
            return glib::Propagation::Proceed;
        }
        paste.activate(None);
        glib::Propagation::Stop
    });
    window.add_controller(keys);

    if let Some(status) = welcome_status {
        welcome(window, &status, move |window, file| {
            open(window, Source::File(file))
        });
    }
}

fn welcome(
    window: &gtk::ApplicationWindow,
    status: &gtk::Box,
    open: impl Fn(&gtk::ApplicationWindow, gio::File) + 'static,
) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let center = gtk::Box::new(gtk::Orientation::Vertical, 12);
    center.set_vexpand(true);
    center.set_valign(gtk::Align::Center);
    center.set_halign(gtk::Align::Center);
    let icon = glib::Bytes::from_static(include_bytes!(
        "../assets/icons/hicolor/128x128/apps/io.github.flick.Viewer.png"
    ));
    if let Ok(texture) = gdk::Texture::from_bytes(&icon) {
        let logo = gtk::Image::from_paintable(Some(&texture));
        logo.set_pixel_size(80);
        center.append(&logo);
    }
    let title = gtk::Label::new(Some("Flick"));
    title.add_css_class("title-1");
    center.append(&title);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    buttons.set_margin_top(10);
    buttons.set_homogeneous(true);
    let choose = gtk::Button::with_label("Open File…");
    let paste = gtk::Button::with_label("Paste Image");
    paste.set_action_name(Some("win.paste-image"));
    paste.add_css_class("suggested-action");
    for (button, shortcut) in [(&choose, "Ctrl+O"), (&paste, "Ctrl+V")] {
        let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
        column.append(button);
        let label = gtk::Label::new(Some(shortcut));
        label.add_css_class("dim-label");
        column.append(&label);
        buttons.append(&column);
    }
    center.append(&buttons);
    page.append(&center);
    status.set_margin_bottom(8);
    page.append(status);
    window.set_child(Some(&page));

    let open = Rc::new(open);
    let weak_window = window.downgrade();
    choose.connect_clicked(move |_| {
        let Some(window) = weak_window.upgrade() else {
            return;
        };
        let weak = window.downgrade();
        let open = open.clone();
        gtk::FileDialog::new().open(Some(&window), gio::Cancellable::NONE, move |result| {
            if let (Some(window), Ok(file)) = (weak.upgrade(), result) {
                open(&window, file);
            }
        });
    });
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        if shortcut(key, modifiers, 'o') {
            choose.emit_clicked();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    page.add_controller(keys);
}

#[cfg(test)]
mod tests {
    use super::*;

    // GTK owns the default main context for the lifetime of this thread. Run
    // separately from the loader tests, which also acquire that context.
    #[test]
    #[ignore = "requires a GTK display and exclusive use of the main context"]
    fn clipboard_viewer_widgets() {
        fn labels(root: &gtk::Widget) -> Vec<String> {
            let mut result = Vec::new();
            let mut child = root.first_child();
            while let Some(widget) = child {
                if widget.get_visible() && widget.is_child_visible() {
                    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
                        result.push(label.text().to_string());
                    }
                    result.extend(labels(&widget));
                }
                child = widget.next_sibling();
            }
            result
        }
        gtk::init().unwrap();
        let app = gtk::Application::builder()
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let windows = crate::Windows::default();
        windows.open(&app, None);
        let window = app.windows()[0]
            .clone()
            .downcast::<gtk::ApplicationWindow>()
            .unwrap();
        let welcome = labels(window.upcast_ref());
        let version = format!("v{}", env!("CARGO_PKG_VERSION"));
        assert!(welcome.contains(&version));
        assert!(welcome.contains(&"Open File…".to_owned()));
        assert!(welcome.contains(&"Paste Image".to_owned()));
        assert!(welcome.contains(&"Ctrl+O".to_owned()));
        assert!(welcome.contains(&"Ctrl+V".to_owned()));
        assert!(window.has_action("paste-image"));
        #[cfg(windows)]
        {
            let update = window
                .child()
                .and_then(|page| page.last_child())
                .and_then(|footer| footer.last_child())
                .and_downcast::<gtk::Button>()
                .expect("welcome footer has an update button");
            assert!(!update.get_visible());
            // If a build disappears before the click, return to the welcome screen.
            update.set_visible(true);
            update.emit_clicked();
            assert!(!update.get_visible());
            assert!(!windows.rebuilding.get());
            assert!(!crate::update_blocked(&window, None));
            let paste = window
                .lookup_action("paste-image")
                .unwrap()
                .downcast::<gio::SimpleAction>()
                .unwrap();
            paste.set_enabled(false);
            assert!(crate::update_blocked(&window, None));
            paste.set_enabled(true);
            let other = gtk::ApplicationWindow::new(&app);
            assert!(crate::update_blocked(&window, None));
            other.destroy();
            assert!(!crate::update_blocked(&window, None));
        }
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        assert!(shortcut(gdk::Key::v, ctrl, 'v'));
        assert!(shortcut(
            gdk::Key::V,
            ctrl | gdk::ModifierType::LOCK_MASK,
            'v'
        ));
        assert!(!shortcut(gdk::Key::v, gdk::ModifierType::empty(), 'v'));
        assert!(!shortcut(
            gdk::Key::v,
            ctrl | gdk::ModifierType::ALT_MASK,
            'v'
        ));
        // GTK registers image stream conversions at startup. Test the same
        // PNG-only offer an external screenshot tool might provide.
        let clipboard = glib::Object::new::<gdk::Clipboard>();
        let png =
            gdk::ContentProvider::for_bytes("image/png", &sample_texture().save_to_png_bytes());
        clipboard.set_content(Some(&png)).unwrap();
        let source = glib::MainContext::default()
            .block_on(read_image(&clipboard))
            .unwrap();
        let Source::Clipboard(decoded) = &source else {
            panic!("Expected PNG pixels")
        };
        let mut download = gdk::TextureDownloader::new(decoded);
        download.set_format(gdk::MemoryFormat::R8g8b8a8);
        assert_eq!(
            &download.download_bytes().0[..8],
            &[255, 0, 0, 128, 0, 0, 255, 255]
        );

        windows.viewer(window.clone(), source);
        let viewer = labels(window.upcast_ref());
        assert!(viewer.contains(&version));
        assert!(!viewer.contains(&"Open File…".to_owned()));
        assert!(viewer.contains(&"Clipboard image  ·  2 × 1".to_owned()));
        assert!(viewer.contains(&"Save As…".to_owned()));
        assert!(!viewer.contains(&"Browse".to_owned()));
        assert!(!viewer.contains(&"Thumbnails".to_owned()));
        window.destroy();
    }

    fn sample_texture() -> gdk::MemoryTexture {
        gdk::MemoryTexture::new(
            2,
            1,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_static(&[255, 0, 0, 128, 0, 0, 255, 255]),
            8,
        )
    }

    #[test]
    fn paste_reads_pixels_and_local_image_files_but_ignores_text() {
        // A private GDK clipboard keeps the user's desktop clipboard untouched.
        let context = glib::MainContext::new();
        context.block_on(async {
            let clipboard = glib::Object::new::<gdk::Clipboard>();
            let texture = sample_texture();
            clipboard.set_texture(&texture);
            let Source::Clipboard(image) = read_image(&clipboard).await.unwrap() else {
                panic!("Expected clipboard pixels");
            };
            assert_eq!(image, texture);

            let file = gio::File::for_path("screenshot.PNG");
            clipboard.set(&gdk::FileList::from_array(&[
                gio::File::for_path("notes.txt"),
                gio::File::for_uri("https://example.org/image.png"),
                file.clone(),
            ]));
            let Source::File(pasted) = read_image(&clipboard).await.unwrap() else {
                panic!("Expected an image file");
            };
            assert!(pasted.equal(&file));
            clipboard.set_text("screenshot.PNG");
            assert!(read_image(&clipboard).await.is_err());
        });
    }
}
