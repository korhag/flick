use super::*;

impl Editor {
    pub(super) fn modify(&self, action: impl FnOnce(&mut Draft)) {
        if self.draft.borrow().busy() {
            return;
        }
        self.waiting.set(None);
        action(&mut self.draft.borrow_mut());
        self.refresh();
        self.focus_editor();
    }
    pub(super) fn tool(self: &Rc<Self>, tool: Tool) {
        if tool == Tool::Move && self.draft.borrow().regions.is_empty() {
            self.start_detector();
        }
        self.modify(|d| d.change_tool(tool));
    }
    pub(super) fn history(&self, redo: bool) {
        self.modify(|d| d.history(redo));
    }
    pub(super) fn key(
        self: &Rc<Self>,
        key: gdk::Key,
        mods: gdk::ModifierType,
    ) -> glib::Propagation {
        use glib::Propagation::{Proceed, Stop};
        if self.busy.get() {
            return Stop;
        }
        if self.ui.menu.is_mapped() || self.ui.fill_menu.is_mapped() {
            return Proceed;
        }
        if self.prompt.get().is_some() {
            if key == gdk::Key::Escape {
                self.dismiss_prompt();
                return Stop;
            }
            return Proceed;
        }
        if self.draft.borrow().editing_text() {
            if key == gdk::Key::Escape {
                self.finish_text(false);
                return Stop;
            }
            if mods.contains(gdk::ModifierType::CONTROL_MASK)
                && matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
            {
                self.finish_text(true);
                return Stop;
            }
            return Proceed;
        }
        if key == gdk::Key::Escape {
            if self.draft.borrow().busy() {
                self.draft.borrow_mut().cancel_drag();
                self.refresh();
            } else if self.draft.borrow().picker.is_some() {
                self.modify(|d| d.picker = None);
            } else if self.draft.borrow().crop.is_some() {
                self.modify(Draft::clear_crop);
            } else {
                self.request_exit(false);
            }
            return Stop;
        }
        let focus = self
            .session
            .upgrade()
            .and_then(|s| s.window.upgrade())
            .and_then(|w| gtk::prelude::GtkWindowExt::focus(&w));
        if focus.as_ref().is_some_and(|f| f.is::<gtk::Editable>()) {
            return Proceed;
        }
        if self.draft.borrow().busy() {
            return Stop;
        }
        let control = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let ch = key.to_unicode().map(|c| c.to_ascii_lowercase());
        if mods.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK) {
            return Proceed;
        }
        if control {
            match ch {
                Some('z') => self.history(shift),
                Some('y') => self.history(true),
                Some('s') if shift => self.save_as(),
                Some('s') => self.export(Job::Quick),
                Some('c') if shift => self.export(Job::Clipboard),
                Some('c' | 'x') if !shift => self.copy_area(ch == Some('x')),
                Some('v') if !shift => self.paste_area(),
                Some('d') => self.modify(Draft::duplicate),
                Some('0') => self.modify(Draft::fit),
                _ => return Proceed,
            }
        } else if let Some(&(tool, _, _)) = TOOLS.iter().find(|(_, _, c)| Some(*c) == ch) {
            self.tool(tool);
        } else if matches!(key, gdk::Key::Delete | gdk::Key::BackSpace) {
            self.modify(|d| d.doc.delete());
        } else if key == gdk::Key::space {
            if focus.is_some_and(|f| f.is::<gtk::Button>() || f.is::<gtk::CheckButton>()) {
                return Proceed;
            }
            self.draft.borrow_mut().space = true;
            self.ui.area.set_cursor_from_name(Some("grab"));
        } else {
            let n = if shift { 10. } else { 1. };
            let (x, y) = match key {
                gdk::Key::Left => (-n, 0.),
                gdk::Key::Right => (n, 0.),
                gdk::Key::Up => (0., -n),
                gdk::Key::Down => (0., n),
                _ => return Proceed,
            };
            self.modify(|d| d.nudge(x, y));
        }
        Stop
    }
    fn copy_area(&self, cut: bool) {
        let pixels = self.draft.borrow().copy_selection();
        let result = pixels.and_then(|image| {
            let texture: gdk::Texture = image.texture().upcast();
            self.clipboard
                .set_content(Some(&gdk::ContentProvider::for_value(&texture.to_value())))
                .map_err(|e| e.to_string())
        });
        match result {
            Err(message) => self.hint(&message),
            Ok(()) if cut => {
                self.modify(Draft::cut_selection);
                self.hint("Selection cut. Point to a destination and press Ctrl+V.");
            }
            Ok(()) => self.hint("Selection copied. Point to a destination and press Ctrl+V."),
        }
    }

    fn paste_area(self: &Rc<Self>) {
        // Resolve the destination at keypress, before the asynchronous clipboard read.
        let center = self
            .draft
            .borrow()
            .paste_center(self.view(), self.pointer.get());
        let clipboard = self.clipboard.clone();
        let weak = Rc::downgrade(self);
        self.waiting.set(None);
        self.busy.set(true);
        self.ui.work.set_sensitive(false);
        self.hint("Pasting image…");
        glib::MainContext::default().spawn_local(async move {
            let result = clipboard.read_texture_future().await;
            let Some(editor) = weak.upgrade() else { return };
            editor.busy.set(false);
            editor.ui.work.set_sensitive(true);
            editor.ui.area.grab_focus();
            match result.ok().flatten() {
                Some(texture) => match export::ClipboardImage::from_texture(&texture) {
                    Ok(image) => editor.modify(|d| d.paste(image, center)),
                    Err(message) => editor.hint(&message),
                },
                None => editor.hint("Copy an image or a selection before pasting."),
            }
        });
    }

    pub(super) fn view(&self) -> (f64, f64) {
        (self.ui.area.width() as f64, self.ui.area.height() as f64)
    }
    pub(super) fn wire_canvas(self: &Rc<Self>) {
        let area = &self.ui.area;
        area.set_draw_func(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |_, cr, w, h| {
                if let Err(err) = e.draft.borrow().draw(cr, w, h) {
                    e.hint(&format!("Preview failed — {err}"));
                };
            }
        ));
        let drag = gtk::GestureDrag::new();
        let clicks = gtk::GestureClick::new();
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |_, x, y| {
                e.focus_editor();
                e.waiting.set(None);
                let editing = e.draft.borrow_mut().begin(e.view(), x, y);
                if let Some(p) = editing {
                    e.edit_text(p, None);
                } else {
                    e.ui.area.queue_draw();
                }
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |_, dx, dy| {
                e.draft.borrow_mut().update(e.view(), dx, dy);
                e.ui.area.queue_draw();
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |_, _, _| {
                let point = e.draft.borrow_mut().end();
                e.refresh();
                if point.is_some() {
                    if e.detecting.get() {
                        e.waiting.set(point);
                    } else {
                        e.hint("No clear boundary here. Drag a rectangle around the element.");
                    }
                }
            }
        ));
        drag.connect_cancel(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |_, _| {
                e.draft.borrow_mut().cancel_drag();
                e.refresh();
            }
        ));
        clicks.connect_pressed(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |_, count, x, y| {
                if count == 2 {
                    let result = e.draft.borrow_mut().double_click(e.view(), x, y);
                    if let Some((origin, value)) = result {
                        e.edit_text(origin, Some(value));
                    } else {
                        e.refresh();
                    }
                }
            }
        ));
        area.add_controller(drag.clone());
        area.add_controller(clicks.clone());
        drag.group_with(&clicks);
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |_, x, y| {
                e.pointer.set(Some((x, y)));
                let d = e.draft.borrow();
                if !d.busy() {
                    e.ui.area
                        .set_cursor_from_name(Some(d.cursor(e.view(), e.pointer.get())));
                }
            }
        ));
        motion.connect_leave(glib::clone!(
            #[weak(rename_to=e)]
            self,
            move |_| e.pointer.set(None)
        ));
        area.add_controller(motion);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.connect_scroll(glib::clone!(
            #[weak(rename_to=e)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |controller, _, dy| {
                if dy != 0.
                    && controller
                        .current_event_state()
                        .contains(gdk::ModifierType::CONTROL_MASK)
                {
                    e.draft
                        .borrow_mut()
                        .zoom(e.view(), e.pointer.get().unwrap_or_default(), dy);
                    e.refresh();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        area.add_controller(scroll);
    }
}
