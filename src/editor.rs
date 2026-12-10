use crate::annotation::{Geometry, Mark, Point, Style};
use gtk::gdk::prelude::*;
use gtk::prelude::*;
use gtk::{cairo, gdk, gdk_pixbuf, gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Select,
    Pen,
    Line,
    Arrow,
    Rectangle,
    Ellipse,
    Text,
    Eyedropper,
}

struct Draft {
    image: gdk_pixbuf::Pixbuf,
    marks: Vec<Mark>,
    selected: Option<usize>,
    tool: Tool,
    style: Style,
    drag_start: Option<Point>,
    drag_last: Option<Point>,
    drag_handle: Option<usize>,
    dirty: bool,
    saving: bool,
    zoom: f64,
    pan: (f64, f64),
    space_down: bool,
    panning: bool,
    pan_start: (f64, f64),
}

fn transform(width: i32, height: i32, draft: &Draft) -> crate::viewport::Transform {
    crate::viewport::Transform::new(
        (width as f64, height as f64),
        (draft.image.width() as f64, draft.image.height() as f64),
        draft.zoom,
        draft.pan,
    )
}

fn point(area: &gtk::DrawingArea, draft: &Draft, x: f64, y: f64) -> Point {
    let (x, y) = transform(area.width(), area.height(), draft).image_point((x, y));
    Point { x, y }
}

#[derive(Clone, Copy)]
enum ExportFormat {
    Png,
    Jpeg,
}

fn render_format(
    image: &gdk_pixbuf::Pixbuf,
    marks: &[Mark],
    format: ExportFormat,
) -> Result<Vec<u8>, String> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, image.width(), image.height())
        .map_err(|e| e.to_string())?;
    let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
    if matches!(format, ExportFormat::Jpeg) {
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.paint().map_err(|e| e.to_string())?;
    }
    cr.set_source_pixbuf(image, 0.0, 0.0);
    cr.paint().map_err(|e| e.to_string())?;
    for mark in marks {
        mark.draw(&cr).map_err(|e| e.to_string())?;
    }
    drop(cr);
    let mut bytes = Vec::new();
    match format {
        ExportFormat::Png => surface
            .write_to_png(&mut bytes)
            .map_err(|e| e.to_string())?,
        ExportFormat::Jpeg => {
            let width = u16::try_from(image.width()).map_err(|_| "Image is too wide for JPEG")?;
            let height = u16::try_from(image.height()).map_err(|_| "Image is too tall for JPEG")?;
            let stride = surface.stride() as usize;
            let mut surface = surface;
            surface.flush();
            let pixels = surface.data().map_err(|e| e.to_string())?;
            let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
            for y in 0..height as usize {
                for x in 0..width as usize {
                    let i = y * stride + x * 4;
                    let pixel = u32::from_ne_bytes(pixels[i..i + 4].try_into().unwrap());
                    rgb.extend_from_slice(&[(pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8]);
                }
            }
            jpeg_encoder::Encoder::new(&mut bytes, 95)
                .encode(&rgb, width, height, jpeg_encoder::ColorType::Rgb)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(bytes)
}

#[cfg(test)]
fn render(image: &gdk_pixbuf::Pixbuf, marks: &[Mark]) -> Result<Vec<u8>, String> {
    render_format(image, marks, ExportFormat::Png)
}

pub fn open(
    parent: &gtk::ApplicationWindow,
    file: &gio::File,
    displayed_frame: Option<gdk_pixbuf::Pixbuf>,
    on_saved: Rc<dyn Fn(gio::File)>,
) {
    let parent = parent.clone();
    let file = file.clone();
    glib::MainContext::default().spawn_local(async move {
        // The visible animated frame is already an immutable full-resolution
        // snapshot. A copy export does not need to re-read the source file.
        if let Some(image) = displayed_frame {
            open_loaded(&parent, &file, image, None, None, on_saved);
            return;
        }
        let (bytes, revision) = match file.load_contents_future().await {
            Ok(value) => value,
            Err(error) => {
                gtk::AlertDialog::builder()
                    .message("Cannot open image for annotation")
                    .detail(error.to_string())
                    .build()
                    .show(Some(&parent));
                return;
            }
        };
        let kind = crate::rotation::format_kind(&bytes).ok();
        let static_format = match kind {
            Some(crate::rotation::FormatKind::Png) => {
                crate::rotation::reject_animated_png(&bytes).is_ok()
            }
            Some(crate::rotation::FormatKind::Jpeg) => true,
            None => false,
        };
        let (image, is_static) = {
            let image_bytes = match crate::png::first_frame(&bytes).ok().flatten() {
                Some(frame) => glib::Bytes::from_owned(frame),
                None => glib::Bytes::from_owned(bytes),
            };
            let stream = gio::MemoryInputStream::from_bytes(&image_bytes);
            let animation = match gdk_pixbuf::PixbufAnimation::from_stream_future(&stream).await {
                Ok(value) => value,
                Err(error) => {
                    gtk::AlertDialog::builder()
                        .message("Cannot decode image for annotation")
                        .detail(error.to_string())
                        .build()
                        .show(Some(&parent));
                    return;
                }
            };
            let Some(image) = animation.static_image() else {
                gtk::AlertDialog::builder()
                    .message("Cannot decode image for annotation")
                    .build()
                    .show(Some(&parent));
                return;
            };
            let is_static = animation.is_static_image() && static_format;
            (
                image.apply_embedded_orientation().unwrap_or(image),
                is_static,
            )
        };
        let writable = if is_static && revision.is_some() {
            file.query_info_future(
                "access::can-write",
                gio::FileQueryInfoFlags::NONE,
                glib::Priority::DEFAULT,
            )
            .await
            .map(|info| {
                info.has_attribute("access::can-write") && info.boolean("access::can-write")
            })
            .unwrap_or(false)
        } else {
            false
        };
        let overwrite = if is_static && writable && revision.is_some() {
            kind
        } else {
            None
        };
        open_loaded(
            &parent,
            &file,
            image,
            revision.map(|v| v.to_string()),
            overwrite,
            on_saved,
        );
    });
}

fn open_loaded(
    parent: &gtk::ApplicationWindow,
    file: &gio::File,
    image: gdk_pixbuf::Pixbuf,
    revision: Option<String>,
    overwrite: Option<crate::rotation::FormatKind>,
    on_saved: Rc<dyn Fn(gio::File)>,
) {
    let draft = Rc::new(RefCell::new(Draft {
        image,
        marks: Vec::new(),
        selected: None,
        tool: Tool::Select,
        style: Style {
            color: (1.0, 0.15, 0.12, 1.0),
            width: 4.0,
            text_size: 28.0,
        },
        drag_start: None,
        drag_last: None,
        drag_handle: None,
        dirty: false,
        saving: false,
        zoom: 1.0,
        pan: (0.0, 0.0),
        space_down: false,
        panning: false,
        pan_start: (0.0, 0.0),
    }));
    let window = gtk::Window::builder()
        .title("Annotate Image")
        .transient_for(parent)
        .modal(true)
        .default_width(900)
        .default_height(700)
        .build();
    if let Some(application) = parent.application() {
        window.set_application(Some(&application));
    }
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let area = gtk::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .focusable(true)
        .build();
    let text = gtk::Entry::builder()
        .placeholder_text("Text to add")
        .width_chars(15)
        .build();
    let mut first_tool: Option<gtk::ToggleButton> = None;
    for (name, tool) in [
        ("Select", Tool::Select),
        ("Pen", Tool::Pen),
        ("Line", Tool::Line),
        ("Arrow", Tool::Arrow),
        ("Rectangle", Tool::Rectangle),
        ("Ellipse", Tool::Ellipse),
        ("Text", Tool::Text),
        ("Eyedropper", Tool::Eyedropper),
    ] {
        let button = gtk::ToggleButton::with_label(name);
        if let Some(first) = &first_tool {
            button.set_group(Some(first));
        } else {
            button.set_active(true);
            first_tool = Some(button.clone());
        }
        let draft = draft.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                draft.borrow_mut().tool = tool;
            }
        });
        tools.append(&button);
    }
    let syncing_style = Rc::new(Cell::new(false));
    let color = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
    color.set_rgba(&gdk::RGBA::new(1.0, 0.15, 0.12, 1.0));
    color.set_tooltip_text(Some("Annotation color"));
    {
        let draft = draft.clone();
        let area = area.clone();
        let syncing_style = syncing_style.clone();
        color.connect_rgba_notify(move |button| {
            if syncing_style.get() {
                return;
            }
            let color = button.rgba();
            let rgba = (
                color.red() as f64,
                color.green() as f64,
                color.blue() as f64,
                color.alpha() as f64,
            );
            let mut d = draft.borrow_mut();
            d.style.color = rgba;
            if let Some(index) = d.selected {
                d.marks[index].style.color = rgba;
                d.dirty = true;
            }
            area.queue_draw();
        });
    }
    let width = gtk::SpinButton::with_range(1.0, 100.0, 1.0);
    width.set_value(4.0);
    width.set_tooltip_text(Some("Stroke width"));
    {
        let draft = draft.clone();
        let area = area.clone();
        let syncing_style = syncing_style.clone();
        width.connect_value_changed(move |spin| {
            if syncing_style.get() {
                return;
            }
            let mut d = draft.borrow_mut();
            d.style.width = spin.value();
            if let Some(index) = d.selected {
                d.marks[index].style.width = spin.value();
                d.dirty = true;
            }
            area.queue_draw();
        });
    }
    let text_size = gtk::SpinButton::with_range(6.0, 300.0, 1.0);
    text_size.set_value(28.0);
    text_size.set_tooltip_text(Some("Text size"));
    {
        let draft = draft.clone();
        let area = area.clone();
        let syncing_style = syncing_style.clone();
        text_size.connect_value_changed(move |spin| {
            if syncing_style.get() {
                return;
            }
            let mut d = draft.borrow_mut();
            d.style.text_size = spin.value();
            if let Some(index) = d.selected {
                d.marks[index].style.text_size = spin.value();
                d.dirty = true;
            }
            area.queue_draw();
        });
    }
    controls.append(&color);
    controls.append(&width);
    controls.append(&text_size);
    controls.append(&text);
    let delete = gtk::Button::with_label("Delete");
    {
        let draft = draft.clone();
        let area = area.clone();
        delete.connect_clicked(move |_| {
            let mut d = draft.borrow_mut();
            if let Some(index) = d.selected.take() {
                d.marks.remove(index);
                d.dirty = true;
                area.queue_draw();
            }
        });
    }
    controls.append(&delete);
    let fit = gtk::Button::with_label("Fit");
    {
        let draft = draft.clone();
        let area = area.clone();
        fit.connect_clicked(move |_| {
            let mut d = draft.borrow_mut();
            d.zoom = 1.0;
            d.pan = (0.0, 0.0);
            area.queue_draw();
        });
    }
    fit.set_tooltip_text(Some("Fit image to window (Ctrl+0)"));
    controls.append(&fit);
    let cancel = gtk::Button::with_label("Cancel");
    cancel.set_tooltip_text(Some("Close annotation editor (Esc)"));
    {
        let window = window.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        });
    }
    controls.append(&cancel);
    let apply = gtk::Button::with_label("Apply…");
    controls.append(&apply);
    root.append(&tools);
    root.append(&controls);
    root.append(&area);
    window.set_child(Some(&root));
    {
        let draft = draft.clone();
        area.set_draw_func(move |_, cr, width, height| {
            let d = draft.borrow();
            let transform = transform(width, height, &d);
            let (scale, x, y) = (transform.scale, transform.x, transform.y);
            let _ = cr.save();
            cr.translate(x, y);
            cr.scale(scale, scale);
            cr.set_source_pixbuf(&d.image, 0.0, 0.0);
            let _ = cr.paint();
            for mark in &d.marks {
                let _ = mark.draw(cr);
            }
            if let Some((left, top, right, bottom)) =
                d.selected.and_then(|index| d.marks[index].bounds())
            {
                let padding = 5.0 / scale;
                cr.set_source_rgb(0.2, 0.65, 1.0);
                cr.set_line_width(1.5 / scale);
                cr.set_dash(&[4.0 / scale, 3.0 / scale], 0.0);
                cr.rectangle(
                    left - padding,
                    top - padding,
                    right - left + 2.0 * padding,
                    bottom - top + 2.0 * padding,
                );
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
                for handle in d.marks[d.selected.unwrap()].handles() {
                    let radius = 4.5 / scale;
                    cr.rectangle(
                        handle.x - radius,
                        handle.y - radius,
                        radius * 2.0,
                        radius * 2.0,
                    );
                    cr.set_source_rgb(1.0, 1.0, 1.0);
                    let _ = cr.fill_preserve();
                    cr.set_source_rgb(0.2, 0.65, 1.0);
                    let _ = cr.stroke();
                }
            }
            let _ = cr.restore();
        });
    }
    let drag = gtk::GestureDrag::new();
    {
        let draft = draft.clone();
        let area = area.clone();
        let text = text.clone();
        let color = color.clone();
        let width = width.clone();
        let text_size = text_size.clone();
        let syncing_style = syncing_style.clone();
        drag.connect_drag_begin(move |_, x, y| {
            area.grab_focus();
            let mut d = draft.borrow_mut();
            if d.space_down {
                d.panning = true;
                d.pan_start = d.pan;
                area.set_cursor_from_name(Some("grabbing"));
                return;
            }
            d.panning = false;
            let p = point(&area, &d, x, y);
            d.drag_start = Some(p);
            d.drag_last = Some(p);
            d.drag_handle = None;
            if d.tool == Tool::Eyedropper {
                let x = p.x.floor() as i32;
                let y = p.y.floor() as i32;
                if x >= 0 && y >= 0 && x < d.image.width() && y < d.image.height() {
                    let bytes = d.image.read_pixel_bytes();
                    let channels = d.image.n_channels() as usize;
                    let index = y as usize * d.image.rowstride() as usize + x as usize * channels;
                    let pixels = bytes.as_ref();
                    if index + channels <= pixels.len() {
                        let rgba = gdk::RGBA::new(
                            pixels[index] as f32 / 255.0,
                            pixels[index + 1] as f32 / 255.0,
                            pixels[index + 2] as f32 / 255.0,
                            if channels == 4 {
                                pixels[index + 3] as f32 / 255.0
                            } else {
                                1.0
                            },
                        );
                        d.selected = None;
                        drop(d);
                        color.set_rgba(&rgba);
                        area.queue_draw();
                        return;
                    }
                }
                return;
            } else if d.tool == Tool::Select {
                let scale = transform(area.width(), area.height(), &d).scale;
                if let Some(index) = d.selected {
                    d.drag_handle = d.marks[index]
                        .handles()
                        .iter()
                        .position(|handle| (p.x - handle.x).hypot(p.y - handle.y) <= 8.0 / scale);
                }
                if d.drag_handle.is_none() {
                    d.selected = d
                        .marks
                        .iter()
                        .rposition(|mark| mark.hit_test(p, 8.0 / scale));
                }
                if let Some(style) = d.selected.map(|index| d.marks[index].style.clone()) {
                    d.style = style.clone();
                    drop(d);
                    syncing_style.set(true);
                    color.set_rgba(&gdk::RGBA::new(
                        style.color.0 as f32,
                        style.color.1 as f32,
                        style.color.2 as f32,
                        style.color.3 as f32,
                    ));
                    width.set_value(style.width);
                    text_size.set_value(style.text_size);
                    syncing_style.set(false);
                    area.queue_draw();
                    return;
                }
            } else {
                let geometry = match d.tool {
                    Tool::Pen => Geometry::Pen(vec![p]),
                    Tool::Line => Geometry::Line(p, p),
                    Tool::Arrow => Geometry::Arrow(p, p),
                    Tool::Rectangle => Geometry::Rectangle(p, p),
                    Tool::Ellipse => Geometry::Ellipse(p, p),
                    Tool::Text => Geometry::Text(p, text.text().to_string()),
                    Tool::Select | Tool::Eyedropper => unreachable!(),
                };
                d.selected = None;
                if !matches!(&geometry, Geometry::Text(_, value) if value.is_empty()) {
                    let style = d.style.clone();
                    d.marks.push(Mark { geometry, style });
                    d.selected = Some(d.marks.len() - 1);
                    d.dirty = true;
                }
            }
            area.queue_draw();
        });
    }
    {
        let draft = draft.clone();
        let area = area.clone();
        drag.connect_drag_update(move |gesture, dx, dy| {
            let Some((x, y)) = gesture.start_point() else {
                return;
            };
            let mut d = draft.borrow_mut();
            if d.panning {
                d.pan = (d.pan_start.0 + dx, d.pan_start.1 + dy);
                area.queue_draw();
                return;
            }
            let p = point(&area, &d, x + dx, y + dy);
            if d.tool == Tool::Eyedropper {
                return;
            }
            let Some(index) = d.selected else {
                return;
            };
            if d.tool == Tool::Select {
                if let Some(handle) = d.drag_handle {
                    d.marks[index].move_handle(handle, p);
                    d.dirty = true;
                } else if let Some(last) = d.drag_last {
                    d.marks[index].translate(p.x - last.x, p.y - last.y);
                    d.dirty = true;
                }
            } else {
                match &mut d.marks[index].geometry {
                    Geometry::Pen(points) => points.push(p),
                    Geometry::Line(_, end)
                    | Geometry::Arrow(_, end)
                    | Geometry::Rectangle(_, end)
                    | Geometry::Ellipse(_, end) => *end = p,
                    Geometry::Text(..) => {}
                }
            }
            d.drag_last = Some(p);
            area.queue_draw();
        });
    }
    {
        let draft = draft.clone();
        let area = area.clone();
        drag.connect_drag_end(move |_, _, _| {
            draft.borrow_mut().panning = false;
            area.set_cursor_from_name(None);
        });
    }
    area.add_controller(drag.clone());
    let position = Rc::new(Cell::new((0.0_f64, 0.0_f64)));
    let motion = gtk::EventControllerMotion::new();
    {
        let position = position.clone();
        motion.connect_motion(move |_, x, y| position.set((x, y)));
    }
    area.add_controller(motion);
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    {
        let draft = draft.clone();
        let area = area.clone();
        let position = position.clone();
        wheel.connect_scroll(move |controller, _, dy| {
            if dy == 0.0
                || !controller
                    .current_event_state()
                    .contains(gdk::ModifierType::CONTROL_MASK)
            {
                return glib::Propagation::Proceed;
            }
            let mut d = draft.borrow_mut();
            let next = (d.zoom * if dy < 0.0 { 1.2 } else { 1.0 / 1.2 }).clamp(1.0, 16.0);
            let view = (area.width() as f64, area.height() as f64);
            let image = (d.image.width() as f64, d.image.height() as f64);
            d.pan = if next == 1.0 {
                (0.0, 0.0)
            } else {
                crate::viewport::pan_for_zoom(view, image, d.zoom, d.pan, next, position.get())
            };
            d.zoom = next;
            area.queue_draw();
            glib::Propagation::Stop
        });
    }
    area.add_controller(wheel);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let draft = draft.clone();
        let area = area.clone();
        let window = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            if key == gdk::Key::Escape {
                if let Some(window) = window.upgrade() {
                    window.close();
                }
                return glib::Propagation::Stop;
            }
            if window
                .upgrade()
                .and_then(|window| gtk::prelude::GtkWindowExt::focus(&window))
                .is_some_and(|focus| focus.is::<gtk::Editable>())
            {
                return glib::Propagation::Proceed;
            }
            if key == gdk::Key::Delete || key == gdk::Key::BackSpace {
                let mut d = draft.borrow_mut();
                if let Some(index) = d.selected.take() {
                    d.marks.remove(index);
                    d.dirty = true;
                    area.queue_draw();
                    return glib::Propagation::Stop;
                }
            }
            if key == gdk::Key::space {
                draft.borrow_mut().space_down = true;
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::_0 && modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
                let mut d = draft.borrow_mut();
                d.zoom = 1.0;
                d.pan = (0.0, 0.0);
                area.queue_draw();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    {
        let draft = draft.clone();
        keys.connect_key_released(move |_, key, _, _| {
            if key == gdk::Key::space {
                draft.borrow_mut().space_down = false;
            }
        });
    }
    window.add_controller(keys);
    let clicks = gtk::GestureClick::new();
    {
        let draft = draft.clone();
        let area = area.clone();
        let window = window.clone();
        clicks.connect_pressed(move |_, count, x, y| {
            if count != 2 {
                return;
            }
            let selected = {
                let d = draft.borrow();
                if d.tool != Tool::Select {
                    return;
                }
                let p = point(&area, &d, x, y);
                let scale = transform(area.width(), area.height(), &d).scale;
                d.marks.iter().enumerate().rev().find_map(|(index, mark)| {
                    if mark.hit_test(p, 8.0 / scale) {
                        if let Geometry::Text(_, value) = &mark.geometry {
                            return Some((index, value.clone()));
                        }
                    }
                    None
                })
            };
            let Some((index, value)) = selected else {
                return;
            };
            let dialog = gtk::Window::builder()
                .title("Edit text")
                .transient_for(&window)
                .modal(true)
                .default_width(360)
                .build();
            if let Some(application) = window.application() {
                dialog.set_application(Some(&application));
            }
            let layout = gtk::Box::new(gtk::Orientation::Vertical, 12);
            layout.set_margin_top(16);
            layout.set_margin_bottom(16);
            layout.set_margin_start(16);
            layout.set_margin_end(16);
            let input = gtk::Entry::builder().text(&value).build();
            let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            actions.set_halign(gtk::Align::End);
            let cancel = gtk::Button::with_label("Cancel");
            let save = gtk::Button::with_label("Apply");
            actions.append(&cancel);
            actions.append(&save);
            layout.append(&input);
            layout.append(&actions);
            dialog.set_child(Some(&layout));
            let weak_dialog = dialog.downgrade();
            cancel.connect_clicked(move |_| {
                if let Some(dialog) = weak_dialog.upgrade() {
                    dialog.close();
                }
            });
            let draft = draft.clone();
            let area = area.clone();
            let weak_dialog = dialog.downgrade();
            save.connect_clicked(move |_| {
                let mut d = draft.borrow_mut();
                if let Some(mark) = d.marks.get_mut(index) {
                    if let Geometry::Text(_, value) = &mut mark.geometry {
                        *value = input.text().to_string();
                        d.dirty = true;
                    }
                }
                area.queue_draw();
                if let Some(dialog) = weak_dialog.upgrade() {
                    dialog.close();
                }
            });
            dialog.present();
        });
    }
    area.add_controller(clicks.clone());
    drag.group_with(&clicks);
    {
        let draft = draft.clone();
        let window = window.downgrade();
        let file = file.clone();
        let on_saved = on_saved.clone();
        apply.connect_clicked(move |_| {
            let Some(window) = window.upgrade() else {
                return;
            };
            let dialog = gtk::AlertDialog::builder()
                .message("Apply annotations?")
                .detail("Annotations will be flattened into the saved image.")
                .buttons(if overwrite.is_some() {
                    vec!["Cancel", "Save a Copy", "Overwrite Original"]
                } else {
                    vec!["Cancel", "Save a Copy"]
                })
                .cancel_button(0)
                .default_button(1)
                .build();
            let draft = draft.clone();
            let file = file.clone();
            let on_saved = on_saved.clone();
            let revision = revision.clone();
            let weak_window = window.downgrade();
            dialog.choose(Some(&window), None::<&gio::Cancellable>, move |response| {
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                match response {
                    Ok(1) => save_copy_dialog(&window, &file, draft, on_saved),
                    Ok(2) if overwrite.is_some() => {
                        let confirmation = gtk::AlertDialog::builder()
                            .message("Overwrite the original image?")
                            .detail(
                                "Annotations will be flattened. Metadata such as EXIF may be lost.",
                            )
                            .buttons(["Cancel", "Overwrite"])
                            .cancel_button(0)
                            .default_button(0)
                            .build();
                        let weak_window = window.downgrade();
                        confirmation.choose(
                            Some(&window),
                            None::<&gio::Cancellable>,
                            move |result| {
                                if result != Ok(1) {
                                    return;
                                }
                                let Some(window) = weak_window.upgrade() else {
                                    return;
                                };
                                let format = match overwrite.unwrap() {
                                    crate::rotation::FormatKind::Png => ExportFormat::Png,
                                    crate::rotation::FormatKind::Jpeg => ExportFormat::Jpeg,
                                };
                                save_result(&window, file, draft, on_saved, format, revision);
                            },
                        );
                    }
                    _ => {}
                }
            });
        });
    }
    {
        let draft = draft.clone();
        let closing = Rc::new(Cell::new(false));
        window.connect_close_request(move |window| {
            let draft_state = draft.borrow();
            if draft_state.saving {
                return glib::Propagation::Stop;
            }
            if !draft_state.dirty || closing.get() {
                return glib::Propagation::Proceed;
            }
            drop(draft_state);
            let dialog = gtk::AlertDialog::builder()
                .message("Discard unsaved annotations?")
                .buttons(["Keep Editing", "Discard"])
                .cancel_button(0)
                .default_button(0)
                .build();
            let window = window.clone();
            let closing = closing.clone();
            dialog.choose(
                Some(&window.clone()),
                None::<&gio::Cancellable>,
                move |response| {
                    if response == Ok(1) {
                        closing.set(true);
                        window.close();
                    }
                },
            );
            glib::Propagation::Stop
        });
    }
    window.present();
}

fn save_copy_dialog(
    window: &gtk::Window,
    source: &gio::File,
    draft: Rc<RefCell<Draft>>,
    on_saved: Rc<dyn Fn(gio::File)>,
) {
    let dialog = gtk::FileDialog::new();
    if let Some(parent) = source.parent() {
        dialog.set_initial_folder(Some(&parent));
    }
    let name = source.basename().unwrap_or_default();
    let stem = std::path::Path::new(&name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    dialog.set_initial_name(Some(&format!("{stem}-annotated.png")));
    let weak_window = window.downgrade();
    let source = source.clone();
    dialog.save(Some(window), None::<&gio::Cancellable>, move |result| {
        let (Ok(target), Some(window)) = (result, weak_window.upgrade()) else {
            return;
        };
        if target.equal(&source) {
            gtk::AlertDialog::builder()
                .message("Choose a separate PNG copy")
                .build()
                .show(Some(&window));
            return;
        }
        save_result(&window, target, draft, on_saved, ExportFormat::Png, None);
    });
}

struct ImageSnapshot {
    bytes: glib::Bytes,
    width: i32,
    height: i32,
    stride: i32,
    alpha: bool,
}

impl ImageSnapshot {
    fn capture(image: &gdk_pixbuf::Pixbuf) -> Self {
        Self {
            bytes: image.read_pixel_bytes(),
            width: image.width(),
            height: image.height(),
            stride: image.rowstride(),
            alpha: image.has_alpha(),
        }
    }

    fn render(self, marks: &[Mark], format: ExportFormat) -> Result<Vec<u8>, String> {
        let image = gdk_pixbuf::Pixbuf::from_bytes(
            &self.bytes,
            gdk_pixbuf::Colorspace::Rgb,
            self.alpha,
            8,
            self.width,
            self.height,
            self.stride,
        );
        render_format(&image, marks, format)
    }
}

fn save_result(
    window: &gtk::Window,
    target: gio::File,
    draft: Rc<RefCell<Draft>>,
    on_saved: Rc<dyn Fn(gio::File)>,
    format: ExportFormat,
    revision: Option<String>,
) {
    let (image, marks) = {
        let mut draft = draft.borrow_mut();
        if draft.saving {
            return;
        }
        draft.saving = true;
        (ImageSnapshot::capture(&draft.image), draft.marks.clone())
    };
    let window = window.clone();
    let original_title = window.title();
    window.set_title(Some("Saving annotation…"));
    window.set_sensitive(false);
    glib::MainContext::default().spawn_local(async move {
        let rendered = gio::spawn_blocking(move || image.render(&marks, format)).await;
        let bytes = match rendered {
            Ok(Ok(bytes)) => bytes,
            result => {
                let error = match result {
                    Ok(Err(error)) => error,
                    Err(_) => "The rendering worker ended unexpectedly.".into(),
                    _ => unreachable!(),
                };
                draft.borrow_mut().saving = false;
                window.set_title(original_title.as_deref());
                window.set_sensitive(true);
                gtk::AlertDialog::builder()
                    .message("Could not render annotation")
                    .detail(error)
                    .build()
                    .show(Some(&window));
                return;
            }
        };
        let result = target
            .replace_contents_future(
                bytes,
                revision.as_deref(),
                false,
                gio::FileCreateFlags::NONE,
            )
            .await;
        draft.borrow_mut().saving = false;
        window.set_title(original_title.as_deref());
        window.set_sensitive(true);
        match result {
            Ok(_) => {
                draft.borrow_mut().dirty = false;
                window.close();
                on_saved(target);
            }
            Err((_, error)) => gtk::AlertDialog::builder()
                .message("Could not save annotation")
                .detail(error.to_string())
                .build()
                .show(Some(&window)),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_snapshot_renders_the_same_pixels_and_alpha() {
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 64, 48).unwrap();
        image.fill(0);
        let mark = Mark {
            geometry: Geometry::Line(Point { x: 5.0, y: 12.0 }, Point { x: 40.0, y: 12.0 }),
            style: Style {
                color: (1.0, 0.0, 0.0, 1.0),
                width: 4.0,
                text_size: 12.0,
            },
        };
        let expected = render(&image, std::slice::from_ref(&mark)).unwrap();
        let snapshot = ImageSnapshot::capture(&image);
        let output =
            std::thread::spawn(move || snapshot.render(&[mark], ExportFormat::Png).unwrap())
                .join()
                .unwrap();
        assert_eq!(output, expected);
    }

    #[test]
    fn jpeg_export_is_decodable_and_keeps_dimensions_and_marks() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 32, 24).unwrap();
        image.fill(0);
        let mark = Mark {
            geometry: Geometry::Line(Point { x: 5.0, y: 12.0 }, Point { x: 26.0, y: 12.0 }),
            style: Style {
                color: (1.0, 0.0, 0.0, 1.0),
                width: 6.0,
                text_size: 12.0,
            },
        };
        let jpeg = render_format(&image, &[mark], ExportFormat::Jpeg).unwrap();
        let mut convert = Command::new(if cfg!(windows) { "magick" } else { "convert" })
            .args(["jpeg:-", "-depth", "8", "rgb:-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        convert.stdin.take().unwrap().write_all(&jpeg).unwrap();
        let result = convert.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let rgb = result.stdout;
        assert_eq!(rgb.len(), 32 * 24 * 3);
        assert!(rgb[0] > 240 && rgb[1] > 240 && rgb[2] > 240);
        let index = (12 * 32 + 15) * 3;
        assert!(rgb[index] > 200 && rgb[index + 1] < 80 && rgb[index + 2] < 80);
    }

    #[test]
    fn png_export_preserves_size_transparency_and_marks() {
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 32, 24).unwrap();
        image.fill(0);
        let mark = Mark {
            geometry: Geometry::Line(Point { x: 5.0, y: 12.0 }, Point { x: 25.0, y: 12.0 }),
            style: Style {
                color: (1.0, 0.0, 0.0, 1.0),
                width: 4.0,
                text_size: 12.0,
            },
        };
        let bytes = render(&image, &[mark]).unwrap();
        let mut result =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).unwrap();
        assert_eq!((result.width(), result.height()), (32, 24));
        result.flush();
        let stride = result.stride() as usize;
        let data = result.data().unwrap();
        assert_eq!(data[3], 0);
        assert!(data[12 * stride + 15 * 4 + 3] > 200);
    }
}
