use super::*;
use crate::annotation::{Fill, Rgba};

pub(super) struct Controls {
    pub work: gtk::Box,
    pub area: gtk::DrawingArea,
    pub entry: gtk::TextView,
    pub menu: gtk::Popover,
    tools: Vec<(Tool, gtk::ToggleButton)>,
    undo: gtk::Button,
    redo: gtk::Button,
    fit: gtk::Button,
    save: gtk::Button,
    save_as: gtk::Button,
    overwrite: gtk::Button,
    copy: gtk::Button,
    cancel: gtk::Button,
    color: gtk::ColorDialogButton,
    outline: gtk::CheckButton,
    fill_button: gtk::MenuButton,
    pub fill_menu: gtk::Popover,
    fill_label: gtk::Label,
    preview: gtk::DrawingArea,
    modes: [(Fill, gtk::CheckButton); 3],
    fill_color: gtk::ColorDialogButton,
    opacity: gtk::SpinButton,
    pick_fill: gtk::Button,
    width: gtk::SpinButton,
    text_size: gtk::SpinButton,
    bold: gtk::ToggleButton,
    italic: gtk::ToggleButton,
    underline: gtk::ToggleButton,
    wrap: gtk::CheckButton,
    line: gtk::Box,
    font: gtk::Box,
    snap: gtk::CheckButton,
    source: gtk::DropDown,
    duplicate: gtk::Button,
    delete: gtk::Button,
    cycle: gtk::Button,
    pick_repair: gtk::Button,
    clear: gtk::Button,
    automatic: gtk::Button,
    bar: gtk::Box,
    options: gtk::ScrolledWindow,
    entry_row: gtk::Box,
    apply: gtk::Button,
    dismiss: gtk::Button,
    prompt: gtk::Box,
    question: gtk::Label,
    keep: gtk::Button,
    confirm: gtk::Button,
    status: gtk::Label,
}

fn row() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, 6)
}
fn margins(widget: &impl IsA<gtk::Widget>) {
    widget.set_margin_start(10);
    widget.set_margin_end(10);
    widget.set_margin_top(5);
    widget.set_margin_bottom(5);
}
fn button(text: &str, hint: &str) -> gtk::Button {
    let btn = gtk::Button::with_label(text);
    btn.set_focus_on_click(false);
    btn.set_tooltip_text(Some(hint));
    btn
}
fn scroller(child: &gtk::Box) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .build()
}

impl Controls {
    pub fn new(root: &gtk::Box, has_file: bool, can_overwrite: bool) -> Self {
        let work = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let bar = row();
        margins(&bar);
        let tools_row = gtk::Box::new(gtk::Orientation::Horizontal, 3);
        let mut tools = Vec::new();
        let mut labels = Vec::new();
        let mut first = None;
        for (tool, name, key) in TOOLS {
            let (b, label) = icons::button(tool, name, key);
            if let Some(head) = &first {
                b.set_group(Some(head));
            } else {
                first = Some(b.clone());
            }
            label.set_visible(false);
            labels.push((tool, label));
            tools_row.append(&b);
            tools.push((tool, b));
        }
        let undo = button("Undo", "Undo (Ctrl+Z)");
        let redo = button("Redo", "Redo (Ctrl+Y)");
        let cancel = button("Cancel", "Return to the viewer (Esc)");
        let save = if has_file {
            button(
                "Save Copy",
                "Save a new numbered PNG beside the original (Ctrl+S)",
            )
        } else {
            button("Save As…", "Choose a new PNG filename (Ctrl+S)")
        };
        save.add_css_class("suggested-action");
        let save_as = button("Save As…", "Choose a new PNG filename (Ctrl+Shift+S)");
        let overwrite = button(
            "Overwrite Original…",
            "Replace the original after confirmation",
        );
        overwrite.set_visible(can_overwrite);
        let menu = gtk::Popover::new();
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 3);
        choices.append(&save_as);
        choices.append(&overwrite);
        menu.set_child(Some(&choices));
        let more = gtk::MenuButton::builder()
            .popover(&menu)
            .tooltip_text("More save options")
            .visible(has_file)
            .build();
        let saves = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        saves.add_css_class("linked");
        saves.append(&save);
        saves.append(&more);
        let history = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        history.add_css_class("linked");
        history.append(&undo);
        history.append(&redo);
        bar.append(&scroller(&tools_row));
        bar.append(&history);
        bar.append(&cancel);
        bar.append(&saves);
        let controls = row();
        margins(&controls);
        let fit = button("Fit", "Fit image to window (Ctrl+0)");
        let copy = button("Copy Image", "Copy the full edited image (Ctrl+Shift+C)");
        controls.append(&fit);
        controls.append(&copy);
        controls.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        let color = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
        color.set_tooltip_text(Some("Annotation color"));
        let width = gtk::SpinButton::with_range(1., 100., 1.);
        let text_size = gtk::SpinButton::with_range(6., 300., 1.);
        let line = row();
        line.append(&gtk::Label::new(Some("Width")));
        line.append(&width);
        let font = row();
        font.append(&gtk::Label::new(Some("Size")));
        font.append(&text_size);
        let formats = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        formats.add_css_class("linked");
        let format = |markup: &str, name: &str| {
            let label = gtk::Label::new(None);
            label.set_markup(markup);
            let button = gtk::ToggleButton::builder()
                .child(&label)
                .tooltip_text(name)
                .focus_on_click(false)
                .build();
            formats.append(&button);
            button
        };
        let bold = format("<b>B</b>", "Bold");
        let italic = format("<i>I</i>", "Italic");
        let underline = format("<u>U</u>", "Underline");
        let wrap = gtk::CheckButton::with_label("Word wrap");
        wrap.set_tooltip_text(Some(
            "Wrap words to fit the text box. Enter always starts a new line.",
        ));
        wrap.set_focus_on_click(false);
        font.append(&formats);
        font.append(&wrap);
        let snap = gtk::CheckButton::with_label("Snap");
        let source = gtk::DropDown::from_strings(&["Everything visible", "Original image only"]);
        source.set_tooltip_text(Some(
            "Source for new selections. Original image only leaves earlier edits in place.",
        ));
        snap.set_active(true);
        let cycle = button("Next boundary", "Cycle through nested panels and buttons");
        let duplicate = button("Duplicate", "Duplicate selection (Ctrl+D)");
        let delete = button("Delete", "Delete selected item (Del)");
        let pick_repair = button(
            "Pick fill",
            "Pick a color from the image for the original location",
        );
        let clear = button("Transparent", "Make the original location transparent");
        let automatic = button("Auto fill", "Restore sampled background");
        let outline = gtk::CheckButton::with_label("Outline");
        outline.set_tooltip_text(Some("Show the shape border"));
        let fill_menu = gtk::Popover::new();
        let fill_options = gtk::Box::new(gtk::Orientation::Vertical, 6);
        margins(&fill_options);
        let modes = [
            (Fill::None, gtk::CheckButton::with_label("No fill")),
            (Fill::Match, gtk::CheckButton::with_label("Match outline")),
            (Fill::Custom, gtk::CheckButton::with_label("Custom color")),
        ];
        for (_, mode) in &modes[1..] {
            mode.set_group(Some(&modes[0].1));
        }
        fill_options.append(&modes[0].1);
        fill_options.append(&modes[1].1);
        let custom = row();
        let dialog = gtk::ColorDialog::builder()
            .title("Fill color")
            .with_alpha(false)
            .build();
        let fill_color = gtk::ColorDialogButton::new(Some(dialog));
        fill_color.set_tooltip_text(Some("Choose a custom fill color"));
        modes[2].1.set_hexpand(true);
        custom.append(&modes[2].1);
        custom.append(&fill_color);
        fill_options.append(&custom);
        fill_options.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let opacity_row = row();
        let opacity = gtk::SpinButton::with_range(0., 100., 1.);
        opacity.set_numeric(true);
        opacity.set_tooltip_text(Some("Fill opacity in percent"));
        opacity_row.append(&gtk::Label::new(Some("Opacity")));
        opacity_row.append(&opacity);
        opacity_row.append(&gtk::Label::new(Some("%")));
        fill_options.append(&opacity_row);
        fill_menu.set_child(Some(&fill_options));
        let fill_button = gtk::MenuButton::builder()
            .popover(&fill_menu)
            .always_show_arrow(true)
            .tooltip_text("Choose a shape fill and its opacity")
            .build();
        let summary = row();
        let preview = gtk::DrawingArea::builder()
            .content_width(24)
            .content_height(18)
            .valign(gtk::Align::Center)
            .build();
        let fill_label = gtk::Label::new(None);
        summary.append(&preview);
        summary.append(&fill_label);
        fill_button.set_child(Some(&summary));
        let pick_fill = button("Pick Fill", "Sample the fill color from the image");
        controls.append(&outline);
        controls.append(&color);
        controls.append(&line);
        controls.append(&fill_button);
        controls.append(&pick_fill);
        controls.append(&font);
        controls.append(&source);
        controls.append(&snap);
        for b in [
            &cycle,
            &duplicate,
            &delete,
            &pick_repair,
            &automatic,
            &clear,
        ] {
            controls.append(b);
        }
        let options = scroller(&controls);
        let entry_row = row();
        margins(&entry_row);
        let entry = gtk::TextView::builder()
            .accepts_tab(false)
            .left_margin(6)
            .right_margin(6)
            .top_margin(4)
            .bottom_margin(4)
            .tooltip_text("Enter starts a new line. Ctrl+Enter applies the text.")
            .build();
        let input = gtk::ScrolledWindow::builder()
            .child(&entry)
            .has_frame(true)
            .min_content_height(54)
            .hexpand(true)
            .build();
        let apply = button("Apply text", "Apply (Ctrl+Enter)");
        apply.add_css_class("suggested-action");
        let dismiss = button("Cancel", "Cancel text editing (Esc)");
        entry_row.append(&input);
        entry_row.append(&dismiss);
        entry_row.append(&apply);
        let prompt = row();
        margins(&prompt);
        let question = gtk::Label::new(None);
        question.set_wrap(true);
        question.set_hexpand(true);
        question.set_xalign(0.);
        let keep = button("Keep Editing", "Return to the editor (Esc)");
        let confirm = button("Discard", "Confirm");
        confirm.add_css_class("destructive-action");
        prompt.append(&question);
        prompt.append(&keep);
        prompt.append(&confirm);
        let area = gtk::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .focusable(true)
            .build();
        area.connect_resize(move |_, width, _| {
            for (tool, label) in &labels {
                label.set_visible(
                    width >= 1160
                        || (width >= 875
                            && matches!(
                                tool,
                                Tool::Move | Tool::Select | Tool::Arrow | Tool::Text
                            )),
                );
            }
        });
        let status = gtk::Label::new(None);
        status.set_xalign(0.);
        status.set_ellipsize(gtk::pango::EllipsizeMode::End);
        status.set_width_chars(12);
        status.add_css_class("dim-label");
        margins(&status);
        work.append(&bar);
        work.append(&entry_row);
        work.append(&options);
        work.append(&prompt);
        work.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        work.append(&area);
        root.append(&work);
        root.append(&status);
        Self {
            work,
            area,
            entry,
            menu,
            tools,
            undo,
            redo,
            fit,
            save,
            save_as,
            overwrite,
            copy,
            cancel,
            color,
            outline,
            fill_button,
            fill_menu,
            fill_label,
            preview,
            modes,
            fill_color,
            opacity,
            pick_fill,
            width,
            text_size,
            bold,
            italic,
            underline,
            wrap,
            line,
            font,
            snap,
            source,
            duplicate,
            delete,
            cycle,
            pick_repair,
            clear,
            automatic,
            bar,
            options,
            entry_row,
            apply,
            dismiss,
            prompt,
            question,
            keep,
            confirm,
            status,
        }
    }
}

fn as_color(c: Rgba) -> gdk::RGBA {
    gdk::RGBA::new(c.0 as f32, c.1 as f32, c.2 as f32, c.3 as f32)
}

fn rgba(c: gdk::RGBA) -> Rgba {
    (
        c.red() as f64,
        c.green() as f64,
        c.blue() as f64,
        c.alpha() as f64,
    )
}

impl Editor {
    pub(super) fn hint(&self, text: &str) {
        self.ui.status.set_label(text);
        self.ui.status.set_tooltip_text(Some(text));
    }
    pub(super) fn refresh(&self) {
        let ui = &self.ui;
        if self.syncing.replace(true) {
            return;
        }
        let blocked = self.prompt.get().is_some();
        // Disabling the canvas can synchronously cancel a GTK drag. Do this
        // before borrowing the document for toolbar and hint updates.
        ui.area.set_sensitive(!blocked);
        let d = self.draft.borrow();
        let editing = d.editing_text();
        let current = d.doc.current();
        let cut = matches!(current.map(|m| &m.geometry), Some(Geometry::Cutout(_)));
        let repair =
            matches!(current.map(|m|&m.geometry),Some(Geometry::Cutout(c)) if c.repair.is_some());
        let text = editing
            || d.tool == Tool::Text
            || matches!(current.map(|m| &m.geometry), Some(Geometry::Text(..)));
        let styled = (!cut && current.is_some())
            || !matches!(d.tool, Tool::Move | Tool::Select | Tool::Eyedropper);
        let shape = matches!(d.tool, Tool::Rectangle | Tool::Ellipse)
            || matches!(
                current.map(|m| &m.geometry),
                Some(Geometry::Rectangle(..) | Geometry::Ellipse(..))
            );
        ui.prompt.set_visible(blocked);
        ui.bar.set_sensitive(!blocked);
        ui.bar.set_visible(!editing);
        ui.options.set_visible(!blocked);
        ui.copy.set_visible(!editing);
        ui.entry_row.set_visible(!blocked && editing);
        let active = if d.picker.is_some() {
            Tool::Eyedropper
        } else {
            d.tool
        };
        for (tool, button) in &ui.tools {
            button.set_active(*tool == active);
        }
        ui.undo.set_sensitive(d.doc.can_undo());
        ui.redo.set_sensitive(d.doc.can_redo());
        ui.color.set_visible(styled);
        ui.line.set_visible(styled && !text);
        ui.font.set_visible(text);
        let style = d.active_style();
        ui.outline.set_visible(shape);
        ui.fill_button.set_visible(shape);
        ui.pick_fill.set_visible(shape);
        ui.line.set_sensitive(!shape || style.outline);
        if shape {
            ui.outline.set_active(style.outline);
            for (mode, b) in &ui.modes {
                if *mode == style.fill {
                    b.set_active(true);
                }
            }
            let (r, g, b) = style.custom_color();
            ui.fill_color.set_rgba(&as_color((r, g, b, 1.)));
            ui.opacity.set_sensitive(style.fill != Fill::None);
            ui.opacity.set_value(style.opacity * 100.);
            if style.fill == Fill::None {
                ui.fill_label.set_label("No fill");
            } else {
                ui.fill_label
                    .set_label(&format!("Fill {:.0}%", style.opacity * 100.));
            }
            ui.preview.queue_draw();
        }
        ui.color.set_rgba(&as_color(style.color));
        ui.width.set_value(style.width);
        ui.text_size.set_value(style.text_size);
        ui.bold.set_active(style.bold);
        ui.italic.set_active(style.italic);
        ui.underline.set_active(style.underline);
        ui.wrap.set_active(style.wrap);
        ui.entry.set_wrap_mode(if style.wrap {
            gtk::WrapMode::WordChar
        } else {
            gtk::WrapMode::None
        });
        ui.cycle
            .set_visible(d.crop.is_some() && d.candidates.len() > 1);
        ui.source
            .set_visible(d.tool == Tool::Move || d.crop.is_some());
        ui.source.set_selected(u32::from(d.original_only));
        ui.snap
            .set_visible(cut || d.crop.is_some() || d.tool == Tool::Move);
        ui.duplicate
            .set_visible(!editing && (current.is_some() || d.crop.is_some()));
        ui.delete.set_visible(!editing && current.is_some());
        ui.delete.set_label(if d.doc.node.is_some() {
            "Delete bend"
        } else {
            "Delete"
        });
        for b in [&ui.pick_repair, &ui.clear, &ui.automatic] {
            b.set_visible(repair);
        }
        ui.area
            .set_cursor_from_name(Some(d.cursor(self.view(), self.pointer.get())));
        let tip = if self.busy.get() {
            None
        } else if blocked {
            Some("Esc to keep editing")
        } else if editing {
            Some("Drag handles to resize   ·   Enter for a new line   ·   Ctrl+Enter to apply   ·   Esc to cancel")
        } else if let Some(picker) = d.picker {
            Some(match picker {
                Picker::Color => "Click the image to sample a color   ·   Esc to cancel",
                Picker::ShapeFill => "Click the image to sample a fill color   ·   Esc to cancel",
                Picker::Repair => {
                    "Click a background color for the original location   ·   Esc to cancel"
                }
            })
        } else if d.crop.is_some() {
            Some(
                "Drag to move   ·   Ctrl+C copy   ·   Ctrl+X cut   ·   Ctrl+V paste at pointer   ·   Ctrl+D duplicate",
            )
        } else if cut {
            Some("Drag to move or resize   ·   Arrow keys to nudge   ·   Ctrl+C copy   ·   Ctrl+X cut   ·   Ctrl+V paste")
        } else if d.tool == Tool::Move {
            Some(if self.detecting.get() {
                "Finding interface boundaries…   Click a control or drag to select manually."
            } else {
                "Click a button or panel to select it, or drag a rectangle."
            })
        } else if shape && d.tool == Tool::Select {
            Some("Drag a handle to resize   ·   Use Outline and Fill to change the selected shape")
        } else if shape || d.tool == Tool::Line {
            Some(
                "Drag to draw again   ·   Drag a handle to resize   ·   V to edit an existing mark",
            )
        } else if matches!(current.map(|m| &m.geometry), Some(Geometry::Arrow(_))) {
            Some("Drag a blue dot to bend   ·   Double-click the arrow to add a point   ·   Delete removes a selected bend")
        } else if d.tool == Tool::Text {
            Some("Click to add text   ·   Drag a label to move it   ·   Double-click to edit")
        } else if text {
            Some("Double-click to edit text   ·   Drag to reposition")
        } else {
            Some("V  Select     M  Move UI     P  Pen     A  Arrow     T  Text     ·     Space + drag to pan     ·     Ctrl + scroll to zoom")
        };
        if let Some(text) = tip {
            self.hint(text);
        }
        drop(d);
        if let Some(error) = self.draft.borrow_mut().capture_error.take() {
            self.hint(&error);
        }
        self.syncing.set(false);
        ui.area.queue_draw();
    }

    pub(super) fn show_prompt(&self, prompt: Prompt) {
        self.prompt.set(Some(prompt));
        let (question,confirm)=match prompt {
            Prompt::Discard(_)=>("Discard unsaved annotations?","Discard"),
            Prompt::Overwrite=>("Overwrite the original? Edits will be flattened and metadata such as EXIF may be lost.","Overwrite"),
        };
        self.ui.question.set_label(question);
        self.ui.confirm.set_label(confirm);
        self.refresh();
        self.ui.keep.grab_focus();
    }
    pub(super) fn dismiss_prompt(&self) {
        self.prompt.take();
        self.refresh();
        self.focus_editor();
    }
    pub(super) fn focus_editor(&self) {
        if self.draft.borrow().editing_text() {
            self.ui.entry.grab_focus();
        } else {
            self.ui.area.grab_focus();
        }
    }
    pub(super) fn edit_text(&self, origin: Point, value: Option<String>) {
        let buffer = self.ui.entry.buffer();
        buffer.set_text(value.as_deref().unwrap_or(""));
        self.draft.borrow_mut().start_text(origin, value.is_some());
        self.refresh();
        self.ui.entry.grab_focus();
        buffer.select_range(&buffer.end_iter(), &buffer.start_iter());
    }
    pub(super) fn finish_text(&self, apply: bool) {
        let buffer = self.ui.entry.buffer();
        if apply
            && buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .trim()
                .is_empty()
        {
            self.hint("Enter text or press Esc to cancel.");
            self.ui.entry.grab_focus();
            return;
        }
        self.draft.borrow_mut().finish_text(apply);
        buffer.set_text("");
        self.refresh();
        self.ui.area.grab_focus();
    }
    fn style(&self, edit: impl Fn(&mut Style)) {
        if self.syncing.get() || self.draft.borrow().busy() {
            return;
        }
        self.draft.borrow_mut().edit_style(edit);
        self.refresh();
    }
    fn set_repair(&self, fill: Option<Repair>) {
        {
            let mut d = self.draft.borrow_mut();
            let Some(Mark {
                geometry: Geometry::Cutout(c),
                ..
            }) = d.doc.current()
            else {
                return;
            };
            let fill = fill.unwrap_or_else(|| d.image.repair(c.source));
            d.doc.edit(|m| {
                if let Geometry::Cutout(c) = &mut m.geometry {
                    c.repair = Some(fill);
                }
            });
            d.picker = None;
        }
        self.refresh();
    }
    pub(super) fn wire_controls(self: &Rc<Self>) {
        let ui = &self.ui;
        for &(tool, ref button) in &ui.tools {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to=e)]
                self,
                move |_| {
                    if !e.syncing.get() {
                        e.tool(tool);
                    }
                }
            ));
        }
        ui.color.connect_rgba_notify(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |b| e.style(|s| s.color = rgba(b.rgba()))
        ));
        ui.outline.connect_toggled(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |b| e.style(|s| s.set_outline(b.is_active()))
        ));
        for &(fill, ref button) in &ui.modes {
            button.connect_toggled(glib::clone!(
                #[weak(rename_to=e)]
                self,
                move |b| if b.is_active() {
                    e.style(|s| s.set_fill(fill));
                }
            ));
        }
        ui.fill_color.connect_rgba_notify(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |b| e.style(|s| s.set_custom_color(rgba(b.rgba())))
        ));
        ui.opacity.connect_value_changed(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |b| e.style(|s| s.set_opacity(b.value() / 100.))
        ));
        ui.preview.set_draw_func(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |_, cr, w, h| {
                for y in 0..(h + 4) / 5 {
                    for x in 0..(w + 4) / 5 {
                        let v = if (x + y) % 2 == 0 { 0.95 } else { 0.67 };
                        cr.set_source_rgb(v, v, v);
                        cr.rectangle((x * 5) as f64, (y * 5) as f64, 5., 5.);
                        let _ = cr.fill();
                    }
                }
                let mut style = e.draft.borrow().active_style().clone();
                style.width = 2.;
                let sample = Mark {
                    geometry: Geometry::Rectangle(
                        Point { x: 1., y: 1. },
                        Point {
                            x: w as f64 - 1.,
                            y: h as f64 - 1.,
                        },
                    ),
                    style,
                };
                let _ = sample.draw(cr);
            }
        ));
        ui.width.connect_value_changed(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |b| e.style(|s| s.width = b.value())
        ));
        ui.text_size.connect_value_changed(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |b| e.style(|s| s.text_size = b.value())
        ));
        for (button, set) in [
            (
                &ui.bold,
                (|s: &mut Style, v| s.bold = v) as fn(&mut Style, bool),
            ),
            (&ui.italic, |s, v| s.italic = v),
            (&ui.underline, |s, v| s.underline = v),
        ] {
            button.connect_toggled(glib::clone!(
                #[weak(rename_to=e)]
                self,
                move |b| e.style(|s| set(s, b.is_active()))
            ));
        }
        ui.wrap.connect_toggled(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |b| e.style(|s| s.wrap = b.is_active())
        ));
        ui.source.connect_selected_notify(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |b| {
                if !e.syncing.get() {
                    e.modify(|d| d.original_only = b.selected() == 1);
                }
            }
        ));
        ui.snap.connect_toggled(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |b| {
                e.draft.borrow_mut().snap = b.is_active();
            }
        ));
        ui.entry.buffer().connect_changed(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |buffer| {
                let value = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                e.draft.borrow_mut().update_text(value.to_string());
                e.ui.area.queue_draw();
            }
        ));
        macro_rules! clicked {
            ($field:ident,$e:ident,$action:expr) => {
                ui.$field.connect_clicked(glib::clone!(
                    #[weak(rename_to=$e)]
                    self,
                    move |_| {
                        $action;
                    }
                ));
            };
        }
        clicked!(cancel, e, e.request_exit(false));
        clicked!(undo, e, e.history(false));
        clicked!(redo, e, e.history(true));
        clicked!(fit, e, e.modify(Draft::fit));
        clicked!(cycle, e, e.modify(Draft::cycle));
        clicked!(duplicate, e, e.modify(Draft::duplicate));
        clicked!(delete, e, e.modify(|d| d.doc.delete()));
        clicked!(
            pick_fill,
            e,
            e.modify(|d| d.picker = Some(Picker::ShapeFill))
        );
        clicked!(
            pick_repair,
            e,
            e.modify(|d| d.picker = Some(Picker::Repair))
        );
        clicked!(automatic, e, e.set_repair(None));
        clicked!(
            clear,
            e,
            e.set_repair(Some(Repair::Solid((0., 0., 0., 0.))))
        );
        clicked!(apply, e, e.finish_text(true));
        clicked!(dismiss, e, e.finish_text(false));
        clicked!(keep, e, e.dismiss_prompt());
        clicked!(confirm, e, {
            match e.prompt.take() {
                Some(Prompt::Discard(close)) => {
                    if let Some(s) = e.session.upgrade() {
                        s.finish(None, close);
                    }
                }
                Some(Prompt::Overwrite) => {
                    e.refresh();
                    e.export(Job::Overwrite);
                }
                None => {}
            }
        });
        clicked!(save, e, e.export(Job::Quick));
        clicked!(copy, e, e.export(Job::Clipboard));
        clicked!(overwrite, e, {
            e.ui.menu.popdown();
            e.show_prompt(Prompt::Overwrite);
        });
        clicked!(save_as, e, {
            e.ui.menu.popdown();
            e.save_as();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::Rect;

    fn test_editor() -> (Rc<Session>, Rc<Editor>) {
        gtk::init().unwrap();
        let session = Rc::new(Session {
            root: gtk::Box::new(gtk::Orientation::Vertical, 0),
            window: glib::WeakRef::new(),
            file: None,
            editor: RefCell::new(None),
            cancel: gio::Cancellable::new(),
            done: Box::new(|_, _| {}),
        });
        let image =
            gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 300, 200).unwrap();
        image.fill(0x303030ff);
        image.new_subpixbuf(30, 20, 40, 30).fill(0xff0000ff);
        let clipboard = glib::Object::new::<gdk::Clipboard>();
        clipboard.set_texture(&gdk::Texture::for_pixbuf(&image));
        let editor = Editor::new(&session, Draft::new(image).unwrap(), None, clipboard);
        (session, editor)
    }

    #[test]
    #[ignore = "requires a GTK display and exclusive use of the main context"]
    fn toolbar_tracks_selection_without_copying_unrelated_defaults() {
        let (_session, editor) = test_editor();
        let ui = &editor.ui;
        ui.area.allocate(300, 200, -1, None);
        let gesture = ui
            .area
            .observe_controllers()
            .iter::<glib::Object>()
            .find_map(|c| c.unwrap().downcast::<gtk::GestureDrag>().ok())
            .unwrap();
        let drag = |x: f64, y: f64, dx: f64, dy: f64| {
            gesture.emit_by_name::<()>("drag-begin", &[&x, &y]);
            gesture.emit_by_name::<()>("drag-update", &[&dx, &dy]);
            gesture.emit_by_name::<()>("drag-end", &[&dx, &dy]);
        };
        editor.tool(Tool::Rectangle);
        drag(20., 20., 70., 40.);
        ui.width.set_value(6.);
        ui.outline.set_active(false);
        ui.opacity.set_value(40.);
        {
            let d = editor.draft.borrow();
            let style = &d.doc.marks[0].style;
            assert_eq!(style.width, 6.);
            assert!(!style.outline);
            assert_eq!(style.opacity, 0.4);
        }
        editor.tool(Tool::Text);
        drag(20., 100., 0., 0.);
        // The initial label is still empty. Widen it using its right edge.
        drag(120., 93., 30., 0.);
        ui.entry.buffer().set_text("First");
        editor.finish_text(true);
        assert_eq!(editor.draft.borrow().doc.marks[1].handles()[5].x, 150.);
        ui.text_size.set_value(24.);
        ui.color.set_rgba(&gdk::RGBA::RED);
        drag(180., 150., 0., 0.);
        ui.entry.buffer().set_text("Second");
        editor.finish_text(true);
        ui.text_size.set_value(32.);
        ui.color.set_rgba(&gdk::RGBA::BLUE);
        let mut moved = editor.draft.borrow().doc.marks[1].clone();
        moved.translate(25., 10.);
        drag(40., 95., 25., 10.);
        assert!(!editor.draft.borrow().editing_text());
        assert_eq!(ui.text_size.value(), 24.);
        assert_eq!(ui.color.rgba(), gdk::RGBA::RED);
        ui.text_size.set_value(36.);
        let d = editor.draft.borrow();
        assert_eq!(d.doc.marks[1].geometry, moved.geometry);
        assert_eq!(d.doc.marks[1].style.text_size, 36.);
        assert_eq!(d.doc.marks[2].style.text_size, 32.);
        assert_eq!(d.style.text_size, 36.);
        assert_eq!(d.style.color, rgba(gdk::RGBA::BLUE));
    }

    #[test]
    #[ignore = "requires a GTK display and exclusive use of the main context"]
    fn multiline_entry_and_formatting_apply_or_cancel_together() {
        let (_session, editor) = test_editor();
        let ui = &editor.ui;
        editor.tool(Tool::Text);
        let p = Point { x: 20., y: 60. };
        editor.edit_text(p, None);
        assert!(ui.area.is_sensitive() && ui.options.get_visible() && ui.font.get_visible());
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        assert_eq!(
            editor.key(gdk::Key::Return, gdk::ModifierType::empty()),
            glib::Propagation::Proceed
        );
        ui.entry.buffer().set_text("First\nSecond");
        ui.bold.set_active(true);
        ui.italic.set_active(true);
        ui.underline.set_active(true);
        ui.wrap.set_active(true);
        assert_eq!(editor.key(gdk::Key::Return, ctrl), glib::Propagation::Stop);
        let mark = editor.draft.borrow().doc.current().unwrap().clone();
        let style = &mark.style;
        assert!(style.bold && style.italic && style.underline && style.wrap);
        assert!(matches!(&mark.geometry, Geometry::Text(_, s) if s == "First\nSecond"));
        editor.edit_text(p, Some("First\nSecond".into()));
        ui.bold.set_active(false);
        ui.wrap.set_active(false);
        ui.entry.buffer().set_text("Cancel");
        editor.key(gdk::Key::Escape, gdk::ModifierType::empty());
        assert!(ui.bold.is_active() && ui.wrap.is_active());
        assert_eq!(editor.draft.borrow().doc.current(), Some(&mark));
    }

    #[test]
    #[ignore = "requires a GTK display and exclusive use of the main context"]
    fn selection_shortcuts_and_source_selector() {
        let (_session, editor) = test_editor();
        let clipboard = &editor.clipboard;
        assert!(!editor.ui.source.get_visible());
        editor.modify(|d| d.change_tool(Tool::Move));
        assert!(editor.ui.source.get_visible());
        assert_eq!(editor.ui.source.selected(), 0);
        editor.ui.source.set_selected(1);
        assert!(editor.draft.borrow().original_only);
        editor.ui.source.set_selected(0);
        assert!(!editor.draft.borrow().original_only);
        let area = Rect {
            x: 30,
            y: 20,
            w: 40,
            h: 30,
        };
        editor.modify(|d| d.crop = Some(area));
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        let context = glib::MainContext::default();
        let key = |k| {
            assert_eq!(editor.key(k, ctrl), glib::Propagation::Stop);
            while editor.busy.get() {
                context.iteration(true);
            }
        };
        key(gdk::Key::c);
        assert!(!editor.draft.borrow().doc.dirty());
        let texture = context
            .block_on(clipboard.read_texture_future())
            .unwrap()
            .unwrap();
        assert_eq!((texture.width(), texture.height()), (40, 30));
        // Read the PNG as a separate consumer would.
        let png = texture.save_to_png_bytes();
        let mut decode = cairo::ImageSurface::create_from_png(&mut png.as_ref()).unwrap();
        assert_eq!(
            u32::from_ne_bytes(decode.data().unwrap()[..4].try_into().unwrap()),
            0xffff0000
        );
        editor.ui.area.allocate(600, 400, -1, None);
        editor.pointer.set(Some((400., 200.)));
        key(gdk::Key::v);
        assert_eq!(
            editor.draft.borrow().doc.current().unwrap().bounds(),
            Some((180., 85., 220., 115.))
        );
        key(gdk::Key::x);
        assert!(!editor.draft.borrow().doc.dirty());
        key(gdk::Key::z);
        assert!(editor.draft.borrow().doc.dirty());
        editor.edit_text(Point { x: 10., y: 10. }, None);
        for k in [gdk::Key::c, gdk::Key::x, gdk::Key::v] {
            assert_eq!(editor.key(k, ctrl), glib::Propagation::Proceed);
        }
        editor.finish_text(false);
        assert_eq!(
            editor.key(gdk::Key::c, ctrl | gdk::ModifierType::SHIFT_MASK),
            glib::Propagation::Stop
        );
        while editor.busy.get() {
            context.iteration(true);
        }
        let texture = context
            .block_on(clipboard.read_texture_future())
            .unwrap()
            .unwrap();
        assert_eq!((texture.width(), texture.height()), (300, 200));
    }
}
