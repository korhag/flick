use super::*;

impl Editor {
    pub(super) fn modify(&self, action: impl FnOnce(&mut Draft)) {
        if self.draft.borrow().busy() {
            return;
        }
        self.waiting.set(None);
        action(&mut self.draft.borrow_mut());
        self.refresh();
        self.ui.area.grab_focus();
    }
    pub(super) fn tool(self: &Rc<Self>, tool: Tool) {
        if tool == Tool::Move && self.draft.borrow().regions.is_empty() {
            self.start_detector();
        }
        self.modify(|d| d.change_tool(tool));
    }
    pub(super) fn history(&self, redo: bool) {
        self.modify(|d| {
            d.clear_crop();
            d.fill_picker = false;
            d.doc.history(redo);
            if d.tool != Tool::Pen {
                d.tool = Tool::Select;
            }
            if let Some(m) = d.doc.current() {
                d.style = m.style.clone();
            }
        });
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
        if self.ui.menu.is_mapped() {
            return Proceed;
        }
        if self.prompt.get().is_some() {
            if key == gdk::Key::Escape {
                self.dismiss_prompt();
                return Stop;
            }
            return Proceed;
        }
        if self.text.get().is_some() {
            if key == gdk::Key::Escape {
                self.finish_text(false);
                return Stop;
            }
            return Proceed;
        }
        if key == gdk::Key::Escape {
            if self.draft.borrow().busy() {
                self.draft.borrow_mut().cancel_drag();
                self.refresh();
            } else if self.draft.borrow().crop.is_some() || self.draft.borrow().fill_picker {
                self.modify(|d| {
                    d.clear_crop();
                    d.change_tool(Tool::Select);
                });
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
    fn view(&self) -> (f64, f64) {
        (self.ui.area.width() as f64, self.ui.area.height() as f64)
    }
    fn point(&self, x: f64, y: f64) -> Point {
        let (x, y) = self
            .draft
            .borrow()
            .transform(self.view())
            .image_point((x, y));
        Point { x, y }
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
        let start = Rc::new(Cell::new(None));
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to=e)]
            self,
            #[strong]
            start,
            move |_, x, y| {
                e.ui.area.grab_focus();
                e.waiting.set(None);
                let p = e.point(x, y);
                let d = e.draft.borrow();
                start.set(
                    (!d.space
                        && d.tool == Tool::Move
                        && p.x >= 0.
                        && p.x < d.image.width as f64
                        && p.y >= 0.
                        && p.y < d.image.height as f64)
                        .then_some(p),
                );
                drop(d);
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
                let point = start.take();
                e.draft.borrow_mut().end();
                e.refresh();
                if point.is_some() && e.draft.borrow().tool == Tool::Move {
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
        let position = Rc::new(Cell::new((0., 0.)));
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(
            #[strong]
            position,
            move |_, x, y| position.set((x, y))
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
                    e.draft.borrow_mut().zoom(e.view(), position.get(), dy);
                    e.ui.area.queue_draw();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        area.add_controller(scroll);
    }
}
