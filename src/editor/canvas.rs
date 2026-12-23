use super::*;
use crate::annotation::{midpoints, nearest_span, Content, Cutout, Rect, Repair, TextBox};
use crate::viewport::{pan_for_zoom, Transform};
use document::Document;
use export::ClipboardImage;
use std::sync::Arc;

enum Action {
    Pan((f64, f64)),
    Box,
    Crop(Rect, usize),
    Draw,
    Move,
    Handle(usize),
    Bend(usize),
}

struct Gesture {
    start: Point,
    action: Action,
    before: Option<Mark>,
    original_crop: Option<Rect>,
    previous_selection: Option<usize>,
}

// Keep typing, formatting and frame gestures together until Apply or Escape.
struct TextEdit {
    mark: Mark,
    existing: bool,
    defaults: Style,
}

pub(super) struct Draft {
    pub image: ImageSnapshot,
    source: cairo::Surface,
    pub doc: Document,
    pub style: Style,
    pub tool: Tool,
    pub crop: Option<Rect>,
    pub regions: Vec<Rect>,
    pub candidates: Vec<Rect>,
    pub space: bool,
    pub snap: bool,
    pub original_only: bool,
    pub capture_error: Option<String>,
    pub picker: Option<Picker>,
    drag: Option<Gesture>,
    text: Option<TextEdit>,
    guides: [Option<f64>; 2],
    zoom: f64,
    pan: (f64, f64),
}

impl Draft {
    pub fn new(image: gdk_pixbuf::Pixbuf) -> Result<Self, String> {
        let source = export::surface_for(&image)?;
        Ok(Self {
            image: ImageSnapshot::capture(&image),
            source,
            doc: Document::default(),
            style: Style::default(),
            tool: Tool::Select,
            crop: None,
            regions: Vec::new(),
            candidates: Vec::new(),
            space: false,
            snap: true,
            original_only: false,
            capture_error: None,
            picker: None,
            drag: None,
            text: None,
            guides: [None; 2],
            zoom: 1.,
            pan: (0., 0.),
        })
    }
    fn size(&self) -> (f64, f64) {
        (self.image.width as f64, self.image.height as f64)
    }
    pub(super) fn transform(&self, view: (f64, f64)) -> Transform {
        Transform::new(view, self.size(), self.zoom, self.pan)
    }
    pub fn fit(&mut self) {
        self.zoom = 1.;
        self.pan = (0., 0.);
    }
    pub fn zoom(&mut self, view: (f64, f64), pointer: (f64, f64), dy: f64) {
        if self.busy() {
            return;
        }
        let next = (self.zoom * if dy < 0. { 1.2 } else { 1. / 1.2 }).clamp(1., 16.);
        self.pan = if next == 1. {
            (0., 0.)
        } else {
            pan_for_zoom(view, self.size(), self.zoom, self.pan, next, pointer)
        };
        self.zoom = next;
    }
    pub fn busy(&self) -> bool {
        self.drag.is_some()
    }
    pub fn clear_crop(&mut self) {
        self.crop = None;
        self.candidates.clear();
    }
    pub fn change_tool(&mut self, t: Tool) {
        if t == Tool::Eyedropper {
            self.picker = Some(Picker::Color);
            return;
        }
        self.picker = None;
        if t == self.tool {
            return;
        }
        self.tool = t;
        if t != Tool::Select {
            self.doc.select(None);
            self.clear_crop();
        }
    }
    fn active_mark(&self) -> Option<&Mark> {
        self.text
            .as_ref()
            .map(|t| &t.mark)
            .or_else(|| self.doc.current())
    }
    pub fn active_style(&self) -> &Style {
        self.active_mark()
            .filter(|m| !matches!(m.geometry, Geometry::Cutout(_)))
            .map_or(&self.style, |m| &m.style)
    }
    pub fn edit_style(&mut self, edit: impl Fn(&mut Style)) {
        // Replay just the changed property so older marks don't replace unrelated defaults.
        let size = self.size();
        let apply = |m: &mut Mark| {
            if matches!(m.geometry, Geometry::Cutout(_)) {
                return;
            }
            edit(&mut m.style);
            if matches!(m.geometry, Geometry::Text(..)) {
                keep_inside(m, size);
            }
        };
        if let Some(text) = &mut self.text {
            edit(&mut text.defaults);
            apply(&mut text.mark);
        } else {
            edit(&mut self.style);
            self.doc.edit(apply);
        }
    }
    pub fn history(&mut self, redo: bool) {
        self.clear_crop();
        self.picker = None;
        self.doc.history(redo);
        if let Some(m) = self.doc.current() {
            if !matches!(
                (self.tool, &m.geometry),
                (Tool::Select, _)
                    | (Tool::Move, Geometry::Cutout(_))
                    | (Tool::Line, Geometry::Line(..))
                    | (Tool::Pen, Geometry::Pen(_))
                    | (Tool::Arrow, Geometry::Arrow(_))
                    | (Tool::Text, Geometry::Text(..))
                    | (Tool::Rectangle, Geometry::Rectangle(..))
                    | (Tool::Ellipse, Geometry::Ellipse(..))
            ) {
                self.doc.select(None);
            }
        }
    }
    pub fn select_region(&mut self, p: Point) {
        self.doc.select(None);
        self.candidates = self
            .regions
            .iter()
            .filter(|r| r.contains(p))
            .copied()
            .collect();
        self.crop = self.candidates.first().copied();
    }
    pub fn cycle(&mut self) {
        if !self.candidates.is_empty() {
            self.candidates.rotate_left(1);
            self.crop = self.candidates.first().copied();
        }
    }
    fn cutout(&self, r: Rect, content: Content) -> Mark {
        Mark {
            geometry: Geometry::Cutout(Cutout {
                content,
                source: r,
                target: r,
                repair: Some(self.image.repair(r)),
            }),
            style: self.style.clone(),
        }
    }

    fn capture(&self, r: Rect) -> Result<ClipboardImage, String> {
        let marks = if self.original_only {
            &[][..]
        } else {
            &self.doc.marks
        };
        ClipboardImage::region(&self.source, marks, r)
    }

    fn piece(&mut self, r: Rect) -> Option<Mark> {
        let content = if self.original_only {
            Content::Original
        } else {
            match self.capture(r) {
                Ok(pixels) => Content::Frozen(pixels.into_bytes()),
                Err(err) => {
                    self.capture_error = Some(format!("Could not capture selection — {err}"));
                    return None;
                }
            }
        };
        Some(self.cutout(r, content))
    }

    // A box samples the chosen layer. An already lifted piece owns its pixels.
    pub fn copy_selection(&self) -> Result<ClipboardImage, String> {
        if let Some(r) = self.crop {
            return self.capture(r);
        }
        if let Some(Mark {
            geometry: Geometry::Cutout(c),
            ..
        }) = self.doc.current()
        {
            return ClipboardImage::piece(&self.source, c);
        }
        Err("Select an area with Move UI first.".into())
    }

    pub fn cut_selection(&mut self) {
        if let Some(r) = self.crop {
            self.doc.add(self.cutout(
                r,
                Content::Hole {
                    original: self.original_only,
                },
            ));
            self.clear_crop();
            self.doc.select(None);
        } else if let Some(Mark {
            geometry: Geometry::Cutout(c),
            ..
        }) = self.doc.current()
        {
            if c.repair.is_some() {
                // Removing the destination must not bring back its original source.
                self.doc.edit(|m| {
                    if let Geometry::Cutout(c) = &mut m.geometry {
                        c.content = Content::Hole {
                            original: c.original(),
                        };
                    }
                });
                self.doc.select(None);
            } else {
                self.doc.delete();
            }
        }
    }

    pub fn paste_center(&self, view: (f64, f64), pointer: Option<(f64, f64)>) -> (f64, f64) {
        let t = self.transform(view);
        let (w, h) = self.size();
        if let Some((x, y)) = pointer.map(|p| t.image_point(p)) {
            if (0. ..w).contains(&x) && (0. ..h).contains(&y) {
                return (x, y);
            }
        }
        let (l, top) = t.image_point((0., 0.));
        let (r, b) = t.image_point(view);
        (
            (l.clamp(0., w) + r.clamp(0., w)) / 2.,
            (top.clamp(0., h) + b.clamp(0., h)) / 2.,
        )
    }

    pub fn paste(&mut self, pixels: ClipboardImage, center: (f64, f64)) {
        let (w, h) = pixels.size();
        let source = Rect { x: 0, y: 0, w, h };
        let scale = (self.image.width as f64 / w as f64)
            .min(self.image.height as f64 / h as f64)
            .min(1.);
        let w = (w as f64 * scale).round().max(1.) as i32;
        let h = (h as f64 * scale).round().max(1.) as i32;
        let target = Rect {
            x: ((center.0 - w as f64 / 2.).round() as i32).clamp(0, self.image.width - w),
            y: ((center.1 - h as f64 / 2.).round() as i32).clamp(0, self.image.height - h),
            w,
            h,
        };
        if self.tool != Tool::Move {
            self.change_tool(Tool::Select);
        }
        self.picker = None;
        self.clear_crop();
        self.doc.add(Mark {
            geometry: Geometry::Cutout(Cutout {
                source,
                target,
                content: Content::Frozen(pixels.into_bytes()),
                repair: None,
            }),
            style: self.style.clone(),
        });
    }

    pub fn editing_text(&self) -> bool {
        self.text.is_some()
    }
    pub fn start_text(&mut self, p: Point, existing: bool) {
        let mut mark = if existing {
            self.doc.current().expect("selected text").clone()
        } else {
            let frame = TextBox {
                origin: Point {
                    x: p.x,
                    y: p.y - self.style.text_size,
                },
                width: (self.size().0 / 3.).min(10. * self.style.text_size),
                height: 0.,
            };
            Mark {
                geometry: Geometry::Text(frame, String::new()),
                style: self.style.clone(),
            }
        };
        keep_inside(&mut mark, self.size());
        self.text = Some(TextEdit {
            mark,
            existing,
            defaults: self.style.clone(),
        });
    }
    pub fn update_text(&mut self, value: String) {
        let size = self.size();
        if let Some(text) = &mut self.text {
            if let Geometry::Text(_, content) = &mut text.mark.geometry {
                *content = value;
            }
            keep_inside(&mut text.mark, size);
        }
    }
    pub fn finish_text(&mut self, apply: bool) {
        let Some(text) = self.text.take() else { return };
        self.drag = None;
        if !apply {
            return;
        }
        self.style = text.defaults;
        if text.existing {
            self.doc.edit(|m| *m = text.mark);
        } else {
            self.doc.add(text.mark);
        }
    }
    #[cfg(test)]
    fn place_text(&mut self, p: Point, value: String, existing: bool) {
        self.start_text(p, existing);
        self.update_text(value);
        self.finish_text(true);
    }
    pub fn duplicate(&mut self) {
        let Some(mut m) = (match self.crop {
            Some(r) => self.piece(r),
            None => self.doc.current().cloned(),
        }) else {
            return;
        };
        if let Geometry::Cutout(piece) = &mut m.geometry {
            piece.repair = None;
        }
        self.clear_crop();
        m.translate(12., 12.);
        keep_inside(&mut m, self.size());
        self.doc.add(m);
    }
    pub fn nudge(&mut self, dx: f64, dy: f64) {
        let size = self.size();
        if let Some(r) = self.crop {
            let Some(mut m) = self.piece(r) else { return };
            m.translate(dx, dy);
            keep_inside(&mut m, size);
            if matches!(&m.geometry,Geometry::Cutout(c) if c.target!=r) {
                self.doc.add(m);
                self.clear_crop();
            }
        } else {
            let node = self.doc.node;
            self.doc.edit(|m| {
                if let Some(p) = node.and_then(|j| m.handles().get(j).copied()) {
                    m.move_handle(
                        node.unwrap(),
                        Point {
                            x: (p.x + dx).clamp(0., size.0),
                            y: (p.y + dy).clamp(0., size.1),
                        },
                    );
                } else {
                    m.translate(dx, dy);
                    keep_inside(m, size);
                }
            });
        }
    }
    fn hit(&self, p: Point, tol: f64) -> Option<usize> {
        // Match paint order. A visible repair hides earlier objects at this point.
        for (i, m) in self.doc.marks.iter().enumerate().rev() {
            if let Geometry::Cutout(c) = &m.geometry {
                if c.original() {
                    continue;
                }
                if !c.hole() && c.target.contains(p) {
                    return Some(i);
                }
                if c.repair.is_some() && c.source.contains(p) {
                    return None;
                }
            } else if m.hit_test(p, tol) {
                return Some(i);
            }
        }
        self.doc.marks.iter().rposition(|m| {
            matches!(&m.geometry, Geometry::Cutout(c) if c.original() && !c.hole() && c.target.contains(p))
        })
    }
    fn text_at(&self, p: Point, tolerance: f64) -> Option<usize> {
        self.hit(p, tolerance)
            .filter(|&i| matches!(self.doc.marks[i].geometry, Geometry::Text(..)))
    }
    fn clamp(&self, p: Point) -> Point {
        Point {
            x: p.x.clamp(0., self.size().0),
            y: p.y.clamp(0., self.size().1),
        }
    }

    fn handle_at(&self, p: Point, tolerance: f64) -> Option<(Action, Point)> {
        let nearest = |points: &[Point]| {
            points
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, q)| q.distance(p) <= tolerance)
                .min_by(|(_, a), (_, b)| a.distance(p).total_cmp(&b.distance(p)))
        };
        if let Some(r) = self.crop {
            return nearest(&r.handles()).map(|(i, q)| (Action::Crop(r, i), q));
        }
        let m = self.active_mark()?;
        if let Some((i, q)) = nearest(&m.handles()) {
            return Some((Action::Handle(i), q));
        }
        if let Geometry::Arrow(nodes) = &m.geometry {
            return midpoints(nodes)
                .enumerate()
                .find(|(_, q)| q.distance(p) <= tolerance)
                .map(|(i, q)| (Action::Bend(i + 1), q));
        }
        None
    }

    pub fn cursor(&self, view: (f64, f64), pointer: Option<(f64, f64)>) -> &'static str {
        if self.space {
            return "grab";
        }
        if self.picker.is_some() {
            return "crosshair";
        }
        let t = self.transform(view);
        if let Some(pointer) = pointer {
            let (x, y) = t.image_point(pointer);
            let p = Point { x, y };
            if let Some((action, _)) = self.handle_at(p, 8. / t.scale) {
                let i = match action {
                    Action::Crop(_, i) => i,
                    Action::Handle(i)
                        if self.active_mark().is_some_and(|m| {
                            matches!(
                                m.geometry,
                                Geometry::Cutout(_)
                                    | Geometry::Text(..)
                                    | Geometry::Rectangle(..)
                                    | Geometry::Ellipse(..)
                            )
                        }) =>
                    {
                        i
                    }
                    _ => return "grab",
                };
                return match i {
                    0 | 2 => "nwse-resize",
                    1 | 3 => "nesw-resize",
                    4 | 6 => "ns-resize",
                    _ => "ew-resize",
                };
            }
            if let Some(text) = &self.text {
                return if text.mark.hit_test(p, 0.) {
                    "move"
                } else {
                    "default"
                };
            }
            if self.crop.is_some_and(|r| r.contains(p))
                || self.doc.current().is_some_and(
                    |m| matches!(&m.geometry, Geometry::Cutout(c) if c.target.contains(p)),
                )
                || (matches!(self.tool, Tool::Text | Tool::Select)
                    && self.clamp(p) == p
                    && self.text_at(p, 8. / t.scale).is_some())
            {
                return "move";
            }
        }
        match self.tool {
            Tool::Select => "default",
            Tool::Text => "text",
            _ => "crosshair",
        }
    }

    fn sample(&mut self, picker: Picker, p: Point) {
        let color = self.image.color(p);
        match picker {
            Picker::Color => self.edit_style(|style| {
                // A transparent source pixel must not make the next mark invisible.
                style.color = (color.0, color.1, color.2, 1.);
            }),
            Picker::ShapeFill => self.edit_style(|style| style.set_custom_color(color)),
            Picker::Repair => self.doc.edit(|m| {
                if let Geometry::Cutout(c) = &mut m.geometry {
                    c.repair = Some(Repair::Solid(color));
                }
            }),
        }
    }

    // Return a text anchor to begin inline editing.
    pub fn begin(&mut self, view: (f64, f64), x: f64, y: f64) -> Option<Point> {
        let t = self.transform(view);
        let (x, y) = t.image_point((x, y));
        let p = Point { x, y };
        let mut g = Gesture {
            start: p,
            action: Action::Move,
            before: None,
            original_crop: self.crop,
            previous_selection: self.doc.selected,
        };
        let tolerance = 8. / t.scale;
        if self.space {
            g.action = Action::Pan(self.pan);
        } else if let Some(picker) = self.picker {
            if self.clamp(p) == p {
                self.picker = None;
                self.sample(picker, p);
            }
            return None;
        } else if let Some((action, handle)) = self.handle_at(p, tolerance) {
            // Apply the drag delta to the handle, even when grabbed a few pixels off center.
            g.start = handle;
            g.action = action;
            g.before = self.active_mark().cloned();
            self.doc.node = match (&g.action, self.doc.current().map(|m| &m.geometry)) {
                (Action::Handle(i), Some(Geometry::Arrow(nodes)))
                    if *i > 0 && *i + 1 < nodes.len() =>
                {
                    Some(*i)
                }
                _ => None,
            };
        } else if let Some(text) = &self.text {
            if !text.mark.hit_test(p, 0.) {
                return None;
            }
            g.before = Some(text.mark.clone());
        } else if self.clamp(p) != p {
            if self.tool == Tool::Select {
                self.doc.select(None);
                self.clear_crop();
            }
            return None;
        } else if let Some(r) = self.crop.filter(|r| r.contains(p)) {
            let piece = self.piece(r)?;
            self.clear_crop();
            self.doc.marks.push(piece);
            self.doc.select(Some(self.doc.marks.len() - 1));
        } else {
            match self.tool {
                Tool::Select | Tool::Text => {
                    let selection = if self.tool == Tool::Text {
                        let Some(i) = self.text_at(p, tolerance) else {
                            return Some(p);
                        };
                        Some(i)
                    } else {
                        self.hit(p, tolerance)
                    };
                    self.clear_crop();
                    self.doc.select(selection);
                    g.before = Some(self.doc.current()?.clone());
                }
                Tool::Move => {
                    if self.doc.current().is_some_and(
                        |m| matches!(&m.geometry, Geometry::Cutout(c) if c.target.contains(p)),
                    ) {
                        g.before = self.doc.current().cloned();
                    } else {
                        self.doc.select(None);
                        self.crop = None;
                        g.action = Action::Box;
                    }
                }
                tool => {
                    let geometry = match tool {
                        Tool::Pen => Geometry::Pen(Arc::new(vec![p])),
                        Tool::Arrow => Geometry::Arrow(vec![p, p]),
                        Tool::Line => Geometry::Line(p, p),
                        Tool::Rectangle => Geometry::Rectangle(p, p),
                        Tool::Ellipse => Geometry::Ellipse(p, p),
                        _ => unreachable!(),
                    };
                    self.doc.marks.push(Mark {
                        geometry,
                        style: self.style.clone(),
                    });
                    self.doc.select(Some(self.doc.marks.len() - 1));
                    g.action = Action::Draw;
                }
            }
        }
        self.drag = Some(g);
        None
    }

    pub fn double_click(&mut self, view: (f64, f64), x: f64, y: f64) -> Option<(Point, String)> {
        if !matches!(self.tool, Tool::Select | Tool::Text | Tool::Arrow)
            || self.editing_text()
            || self.space
            || self.picker.is_some()
        {
            return None;
        }
        if self.tool == Tool::Arrow {
            self.cancel_drag();
        }
        let t = self.transform(view);
        let (x, y) = t.image_point((x, y));
        let p = Point { x, y };
        let i = if self.tool == Tool::Text {
            self.text_at(p, 8. / t.scale)?
        } else {
            self.hit(p, 8. / t.scale)?
        };
        if self.tool == Tool::Arrow && self.doc.selected != Some(i) {
            return None;
        }
        let m = self.doc.marks[i].clone();
        if !matches!(m.geometry, Geometry::Arrow(_) | Geometry::Text(..)) {
            return None;
        }
        self.cancel_drag();
        self.clear_crop();
        self.doc.select(Some(i));
        match m.geometry {
            Geometry::Text(frame, value) => return Some((frame.origin, value)),
            Geometry::Arrow(nodes) => {
                if let Some((j, q, d)) = nearest_span(&nodes, p) {
                    if d <= (8. / t.scale).max(m.style.width / 2.)
                        && !nodes.iter().any(|n| n.distance(q) < 4. / t.scale)
                    {
                        self.doc.edit(|m| {
                            if let Geometry::Arrow(nodes) = &mut m.geometry {
                                nodes.insert(j + 1, q);
                            }
                        });
                        self.doc.node = Some(j + 1);
                    }
                }
            }
            _ => {}
        }
        None
    }

    pub fn update(&mut self, view: (f64, f64), dx: f64, dy: f64) {
        let Some(g) = self.drag.as_ref() else { return };
        let scale = self.transform(view).scale;
        let p = self.clamp(Point {
            x: g.start.x + dx / scale,
            y: g.start.y + dy / scale,
        });
        match g.action {
            Action::Pan((x, y)) => {
                self.pan = (x + dx, y + dy);
                return;
            }
            Action::Box => {
                self.crop = Some(Rect::between(g.start, p));
                return;
            }
            Action::Crop(r, i) => {
                self.crop = Some(r.resize(i, p));
                return;
            }
            _ => {}
        }
        let size = self.size();
        if let Some(text) = &mut self.text {
            let Some(before) = &g.before else { return };
            text.mark = before.clone();
            match g.action {
                Action::Handle(j) => text.mark.move_handle(j, p),
                Action::Move => text.mark.translate(dx / scale, dy / scale),
                _ => return,
            }
            keep_inside(&mut text.mark, size);
            return;
        }
        let Some(i) = self.doc.selected else { return };
        match g.action {
            Action::Draw => match &mut self.doc.marks[i].geometry {
                Geometry::Pen(points) => {
                    if points.last() != Some(&p) {
                        Arc::make_mut(points).push(p);
                    }
                }
                Geometry::Line(_, end)
                | Geometry::Ellipse(_, end)
                | Geometry::Rectangle(_, end) => *end = p,
                Geometry::Arrow(nodes) => nodes[1] = p,
                _ => {}
            },
            Action::Move => {
                // The repair is sampled just once at the start of a cut.
                let mut m = g.before.clone().unwrap_or_else(|| {
                    let mut piece = self.doc.marks[i].clone();
                    if let Geometry::Cutout(c) = &mut piece.geometry {
                        c.target = c.source;
                    }
                    piece
                });
                m.translate(dx / scale, dy / scale);
                if self.snap && matches!(m.geometry, Geometry::Cutout(_)) {
                    self.guides = snap(&mut m, i, &self.doc.marks, &self.regions, 5. / scale);
                }
                keep_inside(&mut m, size);
                self.doc.marks[i] = m;
            }
            Action::Handle(j) => {
                if let Some(old) = &g.before {
                    self.doc.marks[i] = old.clone();
                }
                self.doc.marks[i].move_handle(j, p);
                if matches!(self.doc.marks[i].geometry, Geometry::Text(..)) {
                    keep_inside(&mut self.doc.marks[i], size);
                }
            }
            Action::Bend(j) => {
                if let Some(old) = &g.before {
                    self.doc.marks[i] = old.clone();
                }
                if let Geometry::Arrow(nodes) = &mut self.doc.marks[i].geometry {
                    nodes.insert(j, p);
                    self.doc.node = Some(j);
                }
            }
            _ => {}
        }
    }

    pub fn cancel_drag(&mut self) {
        let Some(g) = self.drag.take() else { return };
        self.guides = [None; 2];
        match g.action {
            Action::Pan(pan) => self.pan = pan,
            Action::Box | Action::Crop(..) => {
                self.crop = g.original_crop;
                self.doc.select(g.previous_selection);
            }
            _ => {
                if let Some(text) = &mut self.text {
                    if let Some(before) = g.before {
                        text.mark = before;
                    }
                    return;
                }
                if let Some(i) = self.doc.selected {
                    if let Some(old) = g.before {
                        self.doc.marks[i] = old;
                    } else {
                        self.doc.marks.remove(i);
                        self.doc.select(g.previous_selection);
                        self.crop = g.original_crop;
                    }
                    self.doc.node = None;
                }
            }
        }
    }
    // Only a missed Move UI click needs to wait for boundary detection.
    pub fn end(&mut self) -> Option<Point> {
        let g = self.drag.take()?;
        self.guides = [None; 2];
        match g.action {
            Action::Pan(_) | Action::Crop(..) => return None,
            Action::Box => {
                if self.crop.is_none_or(|r| r.w < 3 || r.h < 3) {
                    self.select_region(g.start);
                    return self.crop.is_none().then_some(g.start);
                } else {
                    self.candidates.clear();
                }
                return None;
            }
            _ => {}
        }
        if self.editing_text() {
            return None;
        }
        let i = self.doc.selected?;
        let m = &self.doc.marks[i];
        let empty = match &m.geometry {
            Geometry::Cutout(c) => g.before.is_none() && c.source == c.target,
            Geometry::Line(a, b) => a == b,
            Geometry::Arrow(n) => n.len() == 2 && n[0] == n[1],
            Geometry::Rectangle(a, b) | Geometry::Ellipse(a, b) => a.x == b.x || a.y == b.y,
            _ => false,
        };
        if empty {
            self.drag = Some(g);
            self.cancel_drag();
            return None;
        }
        self.doc.record(i, g.before, Some(m.clone()));
        None
    }

    pub fn draw(&self, cr: &cairo::Context, w: i32, h: i32) -> Result<(), cairo::Error> {
        let t = self.transform((w as f64, h as f64));
        let unit = 1. / t.scale;
        cr.save()?;
        cr.translate(t.x, t.y);
        cr.scale(t.scale, t.scale);
        cr.save()?;
        cr.rectangle(0., 0., self.size().0, self.size().1);
        cr.clip();
        // Keep transparent repairs inside the image compositing group.
        cr.push_group();
        // Replace edited text in its original layer, leaving the document untouched.
        let marks = &self.doc.marks;
        if let Some(text) = &self.text {
            let (before, after) = match self.doc.selected {
                Some(i) if text.existing => (&marks[..i], &marks[i + 1..]),
                _ => (&marks[..], &[][..]),
            };
            let layers = before.iter().chain([&text.mark]).chain(after);
            export::paint_layers(cr, &self.source, layers)?;
        } else {
            export::paint_layers(cr, &self.source, marks.iter())?;
        }
        cr.pop_group_to_source()?;
        cr.paint()?;
        cr.set_line_width(unit);
        cr.set_source_rgba(1., 0.25, 0.65, 0.95);
        if let Some(x) = self.guides[0] {
            cr.move_to(x, 0.);
            cr.line_to(x, self.size().1);
        }
        if let Some(y) = self.guides[1] {
            cr.move_to(0., y);
            cr.line_to(self.size().0, y);
        }
        cr.stroke()?;
        cr.restore()?;
        let selected = self.active_mark();
        let bounds = self
            .crop
            .map(|r| {
                (
                    r.x as f64,
                    r.y as f64,
                    (r.x + r.w) as f64,
                    (r.y + r.h) as f64,
                )
            })
            .or_else(|| selected.and_then(Mark::bounds));
        if let Some((l, top, r, b)) = bounds {
            let exact = self.crop.is_some()
                || selected.is_some_and(|m| {
                    matches!(
                        m.geometry,
                        Geometry::Cutout(_)
                            | Geometry::Text(..)
                            | Geometry::Rectangle(..)
                            | Geometry::Ellipse(..)
                    )
                });
            let pad = if exact { 0. } else { 5. * unit };
            cr.set_source_rgb(0.14, 0.64, 1.);
            cr.set_line_width(1.5 * unit);
            cr.set_dash(&[4. * unit, 3. * unit], 0.);
            cr.rectangle(l - pad, top - pad, r - l + 2. * pad, b - top + 2. * pad);
            cr.stroke()?;
            cr.set_dash(&[], 0.);
            let handles = self
                .crop
                .map(|r| r.handles().to_vec())
                .or_else(|| selected.map(Mark::handles))
                .unwrap_or_default();
            for (i, p) in handles.into_iter().enumerate() {
                let radius = 4.5 * unit;
                cr.rectangle(p.x - radius, p.y - radius, radius * 2., radius * 2.);
                if self.doc.node == Some(i) {
                    cr.set_source_rgb(0.1, 0.45, 0.95);
                } else {
                    cr.set_source_rgb(1., 1., 1.);
                }
                cr.fill_preserve()?;
                cr.set_source_rgb(0.1, 0.55, 1.);
                cr.stroke()?;
            }
            if let Some(Mark {
                geometry: Geometry::Arrow(nodes),
                ..
            }) = selected
            {
                for p in midpoints(nodes) {
                    cr.arc(p.x, p.y, 5. * unit, 0., std::f64::consts::TAU);
                    cr.set_source_rgb(0.1, 0.55, 1.);
                    cr.fill_preserve()?;
                    cr.set_source_rgb(1., 1., 1.);
                    cr.stroke()?;
                }
            }
        }
        cr.restore()
    }
}

fn keep_inside(mark: &mut Mark, size: (f64, f64)) {
    if let Some((l, t, r, b)) = mark.bounds() {
        let dx = if r - l > size.0 {
            -l
        } else {
            (-l).max(0.).min(size.0 - r)
        };
        let dy = if b - t > size.1 {
            -t
        } else {
            (-t).max(0.).min(size.1 - b)
        };
        if dx != 0. || dy != 0. {
            mark.translate(dx, dy);
        }
    }
}

fn snap(
    mark: &mut Mark,
    index: usize,
    marks: &[Mark],
    regions: &[Rect],
    distance: f64,
) -> [Option<f64>; 2] {
    let Geometry::Cutout(c) = &mark.geometry else {
        return [None; 2];
    };
    let target = c.target;
    let axes = |r: Rect| {
        let [a, _, b, _] = r.corners();
        [[a.x, (a.x + b.x) / 2., b.x], [a.y, (a.y + b.y) / 2., b.y]]
    };
    let current = axes(target);
    let mut guides = [None; 2];
    let mut offsets = [distance; 2];
    let others = marks
        .iter()
        .enumerate()
        .filter_map(|(i, m)| match &m.geometry {
            Geometry::Cutout(p) if i != index && !p.hole() => Some(p.target),
            _ => None,
        });
    for rect in others.chain(regions.iter().copied().filter(|r| *r != c.source)) {
        let reference = axes(rect);
        for axis in 0..2 {
            for p in current[axis] {
                for q in reference[axis] {
                    if (q - p).abs() < offsets[axis].abs() {
                        offsets[axis] = q - p;
                        guides[axis] = Some(q);
                    }
                }
            }
        }
    }
    mark.translate(
        guides[0].map_or(0., |_| offsets[0]),
        guides[1].map_or(0., |_| offsets[1]),
    );
    guides
}

#[cfg(test)]
mod tests {
    use super::*;
    fn blank() -> Draft {
        let im = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 300, 200).unwrap();
        im.fill(0x303030ff);
        Draft::new(im).unwrap()
    }

    fn pixel(d: &Draft, x: i32, y: i32) -> u32 {
        let bytes = ClipboardImage::region(&d.source, &d.doc.marks, Rect { x, y, w: 1, h: 1 })
            .unwrap()
            .into_bytes();
        u32::from_ne_bytes(bytes[..4].try_into().unwrap())
    }

    #[test]
    fn reselecting_an_earlier_move_uses_the_chosen_source() {
        let image =
            gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 300, 200).unwrap();
        image.fill(0x303030ff);
        image.new_subpixbuf(30, 30, 20, 20).fill(0xff0000ff);
        image.new_subpixbuf(30, 100, 20, 20).fill(0x0000ffff);
        let mut d = Draft::new(image).unwrap();
        let view = (300., 200.);
        d.change_tool(Tool::Move);
        d.snap = false;
        // Move a blue panel over the original red one. Draw a fresh box over it.
        d.crop = Some(Rect {
            x: 20,
            y: 90,
            w: 40,
            h: 40,
        });
        d.nudge(0., -70.);
        d.doc.select(None);
        d.begin(view, 20., 20.);
        d.update(view, 40., 40.);
        d.end();
        let selected_color = |d: &Draft| {
            let im = d.copy_selection().unwrap();
            assert_eq!(im.size(), (40, 40));
            let offset = 4 * (20 * 40 + 20);
            u32::from_ne_bytes(im.into_bytes()[offset..offset + 4].try_into().unwrap())
        };
        assert_eq!(selected_color(&d), 0xff0000ff);
        d.original_only = true;
        assert_eq!(selected_color(&d), 0xffff0000);
        d.duplicate();
        assert_eq!(selected_color(&d), 0xffff0000);
        d.history(false);
        d.original_only = false;
        d.crop = Some(Rect {
            x: 20,
            y: 20,
            w: 40,
            h: 40,
        });
        d.begin(view, 40., 40.);
        d.update(view, 100., 0.);
        assert_eq!(pixel(&d, 140, 40), 0xff0000ff);
        d.end();
        assert_eq!(pixel(&d, 40, 40), 0xff303030);
        d.original_only = true;
        d.begin(view, 140., 40.);
        d.update(view, 50., 60.);
        d.end();
        assert_eq!(pixel(&d, 190, 100), 0xff0000ff);
        assert_eq!(pixel(&d, 140, 40), 0xff303030);
        let png = d
            .image
            .clone()
            .render(&d.doc.marks, ExportFormat::Png)
            .unwrap();
        let mut saved = cairo::ImageSurface::create_from_png(&mut png.as_slice()).unwrap();
        let preview = ClipboardImage::render(d.image.clone(), &d.doc.marks).unwrap();
        assert_eq!(&*saved.data().unwrap(), preview.into_bytes().as_ref());
        d.cut_selection();
        assert_eq!(pixel(&d, 190, 100), 0xff303030);
        assert_eq!(pixel(&d, 40, 40), 0xff303030);
        d.history(false);
        assert_eq!(pixel(&d, 190, 100), 0xff0000ff);
    }

    #[test]
    fn cut_masks_only_the_selected_part_of_an_arrow_and_is_reversible() {
        let mut d = blank();
        d.doc.add(Mark {
            geometry: Geometry::Arrow(vec![Point { x: 5., y: 30. }, Point { x: 155., y: 30. }]),
            style: Style {
                color: (1., 0., 0., 1.),
                width: 4.,
                ..Style::default()
            },
        });
        d.change_tool(Tool::Move);
        let area = Rect {
            x: 30,
            y: 10,
            w: 40,
            h: 40,
        };
        d.crop = Some(area);
        let copy = d.copy_selection().unwrap();
        assert_eq!(pixel(&d, 30, 30), 0xffff0000);
        d.cut_selection();
        for x in [29, 70] {
            assert_eq!(pixel(&d, x, 30), 0xffff0000);
        }
        for x in [30, 69] {
            assert_eq!(pixel(&d, x, 30), 0xff303030);
        }
        assert!(d.hit(Point { x: 50., y: 30. }, 1.).is_none());
        d.history(false);
        assert_eq!(pixel(&d, 30, 30), 0xffff0000);
        d.history(true);
        assert!(d.doc.current().is_none());
        d.paste(copy, (180., 120.));
        assert_eq!(pixel(&d, 180, 120), 0xffff0000);
        d.duplicate();
        assert_eq!(pixel(&d, 192, 132), 0xffff0000);
        d.history(false);
        assert_eq!(pixel(&d, 192, 132), 0xff303030);
    }

    #[test]
    fn paste_tracks_the_pointer_under_zoom_and_pan_and_keeps_edges_inside() {
        let mut d = blank();
        let view = (300., 200.);
        d.zoom = 2.;
        d.pan = (-30., 20.);
        let center = d.paste_center(view, Some((40., 80.)));
        assert_eq!(center, (110., 80.));
        assert_eq!(d.paste_center(view, None), (165., 90.));
        let r = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 30,
        };
        d.crop = Some(r);
        let copy = d.copy_selection().unwrap();
        d.paste(copy, center);
        assert!(d.crop.is_none());
        assert_eq!(
            d.doc.current().unwrap().bounds(),
            Some((90., 65., 130., 95.))
        );
        let copy = d.copy_selection().unwrap();
        d.paste(copy, (299., 1.));
        assert_eq!(
            d.doc.current().unwrap().bounds(),
            Some((260., 0., 300., 30.))
        );
        d.fit();
        assert_eq!(d.paste_center((400., 200.), Some((20., 90.))), (150., 100.));
    }
    #[test]
    fn repeated_drawing_sampling_and_history_preserve_the_active_tool() {
        let view = (300., 200.);
        for tool in [
            Tool::Line,
            Tool::Arrow,
            Tool::Pen,
            Tool::Rectangle,
            Tool::Ellipse,
            Tool::Text,
        ] {
            let mut d = blank();
            d.change_tool(tool);
            for (y, value) in [(30., 12.), (100., 16.)] {
                if let Some(origin) = d.begin(view, 20., y) {
                    d.place_text(origin, "Sample".into(), false);
                } else {
                    d.update(view, 100., 50.);
                    d.end();
                }
                assert_eq!(d.tool, tool);
                if tool == Tool::Text {
                    d.edit_style(|s| s.text_size = value);
                } else {
                    d.edit_style(|s| s.width = value);
                }
                d.change_tool(Tool::Eyedropper);
                assert_eq!(d.picker, Some(Picker::Color));
                d.begin(view, 200., 40.);
                assert_eq!(d.picker, None);
                assert_eq!(d.tool, tool);
                assert_eq!(d.doc.current().unwrap().style, d.style);
                assert_eq!(
                    d.active_style().color,
                    d.image.color(Point { x: 200., y: 40. })
                );
            }
            assert_eq!(d.doc.marks.len(), 2);
            for (mark, value) in d.doc.marks.iter().zip([12., 16.]) {
                if tool == Tool::Text {
                    assert_eq!(mark.style.text_size, value);
                } else {
                    assert_eq!(mark.style.width, value);
                }
            }
            d.duplicate();
            assert_eq!(d.tool, tool);
            d.history(false);
            assert_eq!(d.tool, tool);
            d.history(true);
            assert_eq!(d.tool, tool);
            assert_eq!(d.doc.marks.len(), 3);
        }
    }

    #[test]
    fn shape_handles_and_fill_controls_edit_the_current_shape() {
        let mut d = blank();
        let view = (300., 200.);
        d.change_tool(Tool::Rectangle);
        d.begin(view, 30., 20.);
        d.update(view, 80., 40.);
        d.end();
        d.picker = Some(Picker::ShapeFill);
        d.begin(view, 110., 40.);
        assert!(!d.busy());
        assert_eq!(d.tool, Tool::Rectangle);
        assert_eq!(d.style.color, Style::default().color);
        d.edit_style(|s| s.set_opacity(0.45));
        let next = d.style.clone();
        assert_eq!(next.fill, crate::annotation::Fill::Custom);
        assert_eq!(d.cursor(view, Some((110., 40.))), "ew-resize");
        d.begin(view, 111., 42.);
        d.update(view, 20., 17.);
        d.end();
        let first = d.doc.current().unwrap();
        assert_eq!(first.bounds(), Some((30., 20., 130., 60.)));
        assert_eq!(first.style, next);
        assert_eq!(d.tool, Tool::Rectangle);
        d.begin(view, 56., 36.);
        d.update(view, 18., 8.);
        d.end();
        assert_eq!(d.doc.marks.len(), 2);
        assert_eq!(d.doc.current().unwrap().style, next);
        d.change_tool(Tool::Select);
        d.edit_style(|s| s.set_outline(false));
        assert!(!d.active_style().outline);
        assert!(!d.style.outline);
        d.history(false);
        assert_eq!(*d.active_style(), next);
        d.history(true);
        assert!(!d.active_style().outline);
    }

    #[test]
    fn reselecting_a_rectangle_only_carries_over_the_changed_property() {
        let mut d = blank();
        let view = (300., 200.);
        let red = (1., 0., 0., 1.);
        let blue = (0., 0., 1., 1.);
        d.change_tool(Tool::Rectangle);
        d.edit_style(|s| s.color = red);
        d.begin(view, 20., 20.);
        d.update(view, 80., 40.);
        d.end();
        d.edit_style(|s| s.width = 2.);
        assert_eq!(d.doc.marks[0].style.width, 2.);
        d.change_tool(Tool::Select);
        d.begin(view, 200., 150.);
        d.end();
        d.edit_style(|s| s.color = blue);
        d.begin(view, 60., 20.);
        d.end();
        assert_eq!(d.active_style().color, red);
        assert_eq!(d.style.color, blue);
        d.edit_style(|s| s.width = 6.);
        assert_eq!(d.doc.marks[0].style.color, red);
        assert_eq!(d.doc.marks[0].style.width, 6.);
        d.history(false);
        assert_eq!(d.active_style().width, 2.);
        d.history(true);
        assert_eq!(d.active_style().width, 6.);
        d.change_tool(Tool::Rectangle);
        d.begin(view, 140., 90.);
        d.update(view, 80., 40.);
        d.end();
        assert_eq!(d.doc.marks[1].style.color, blue);
        assert_eq!(d.doc.marks[1].style.width, 6.);
    }

    #[test]
    fn wide_strokes_do_not_block_placing_text_next_to_a_label() {
        let mut d = blank();
        d.edit_style(|s| s.width = 100.);
        d.change_tool(Tool::Text);
        d.place_text(Point { x: 20., y: 80. }, "First".into(), false);
        let (_, top, right, bottom) = d.doc.marks[0].bounds().unwrap();
        let p = Point {
            x: right + 15.,
            y: (top + bottom) / 2.,
        };
        assert_eq!(d.begin((300., 200.), p.x, p.y), Some(p));
    }

    #[test]
    fn text_click_drag_and_double_click_reuse_the_existing_label() {
        let view = (300., 200.);
        for tool in [Tool::Text, Tool::Select] {
            let mut d = blank();
            d.change_tool(Tool::Text);
            let origin = d.begin(view, 90., 90.).unwrap();
            d.place_text(origin, "First".into(), false);
            let first = d.doc.marks[0].clone();
            let other = d.begin(view, 190., 150.).unwrap();
            d.place_text(other, "Other".into(), false);
            d.edit_style(|s| s.text_size = 16.);
            d.edit_style(|s| s.color = (0., 0., 1., 1.));
            let second = d.doc.marks[1].clone();
            d.change_tool(tool);
            d.zoom = 2.;
            let (l, t, r, b) = first.bounds().unwrap();
            let (x, y) = d.transform(view).widget_point(((l + r) / 2., (t + b) / 2.));
            assert_eq!(d.cursor(view, Some((x, y))), "move");
            assert_eq!(d.begin(view, x, y), None);
            d.end();
            assert_eq!(d.active_style(), &first.style);
            assert_eq!(d.style, second.style);
            assert_eq!(d.begin(view, x, y), None);
            d.update(view, 40., 20.);
            d.end();
            let mut moved = first.clone();
            moved.translate(20., 10.);
            assert_eq!(d.doc.current(), Some(&moved));
            d.history(false);
            assert_eq!(d.doc.current(), Some(&first));
            d.history(true);
            assert_eq!(d.doc.current(), Some(&moved));
            d.begin(view, x + 40., y + 20.);
            let (_, value) = d.double_click(view, x + 40., y + 20.).unwrap();
            assert_eq!(value, "First");
            assert!(!d.busy());
            assert_eq!(d.tool, tool);
            assert_eq!(d.doc.marks, vec![moved, second]);
        }
    }

    #[test]
    fn move_ui_resizes_regions_and_copies_and_keeps_repair_sampling_separate() {
        let mut d = blank();
        d.change_tool(Tool::Move);
        let view = (600., 400.);
        d.begin(view, 20., 40.);
        d.update(view, 160., 80.);
        assert!(d.end().is_none());
        assert_eq!(d.tool, Tool::Move);
        assert_eq!(d.cursor(view, Some((100., 120.))), "ns-resize");
        d.begin(view, 100., 120.);
        d.update(view, 24., 20.);
        d.end();
        let source = Rect {
            x: 10,
            y: 20,
            w: 80,
            h: 50,
        };
        assert_eq!(d.crop, Some(source));
        assert!(!d.doc.dirty());
        d.begin(view, 100., 90.);
        d.update(view, 180., 0.);
        assert!(d.end().is_none());
        d.picker = Some(Picker::Repair);
        d.begin(view, 10., 10.);
        assert_eq!(d.tool, Tool::Move);
        assert_eq!(d.picker, None);
        assert_eq!(d.style, Style::default());
        d.duplicate();
        let original = d.doc.current().unwrap().clone();
        let right = original.handles()[5];
        d.begin(view, right.x * 2., right.y * 2.);
        d.update(view, 40., 30.);
        d.end();
        let Geometry::Cutout(c) = &d.doc.current().unwrap().geometry else {
            panic!()
        };
        assert_eq!(c.source, source);
        assert!(c.repair.is_none());
        assert_eq!((c.target.w, c.target.h), (100, 50));
        assert_eq!(d.tool, Tool::Move);
        d.history(false);
        assert_eq!(d.doc.current(), Some(&original));
    }

    #[test]
    fn a_gesture_is_one_step_and_the_margin_is_not_editable() {
        let mut d = blank();
        d.change_tool(Tool::Pen);
        d.begin((300., 300.), 20., 10.);
        assert!(!d.busy());
        d.begin((300., 300.), 20., 60.);
        for dx in 0..100 {
            d.update((300., 300.), dx as f64, 20.);
        }
        d.end();
        assert_eq!(d.tool, Tool::Pen);
        d.doc.history(false);
        assert!(!d.doc.dirty());
        d.doc.history(true);
        assert_eq!(d.doc.marks.len(), 1);
    }
    #[test]
    fn region_selection_is_not_an_edit_and_moving_leaves_the_source_fixed() {
        let mut d = blank();
        let r = Rect {
            x: 10,
            y: 20,
            w: 80,
            h: 40,
        };
        d.regions.push(r);
        d.change_tool(Tool::Move);
        let view = (300., 200.);
        d.begin(view, 40., 40.);
        d.end();
        assert_eq!(d.crop, Some(r));
        assert!(!d.doc.dirty());
        d.begin(view, 40., 40.);
        d.update(view, 80., 50.);
        d.end();
        let Geometry::Cutout(c) = &d.doc.marks[0].geometry else {
            panic!()
        };
        assert_eq!(c.source, r);
        assert_eq!(c.target.x, 90);
        d.duplicate();
        assert!(matches!(
            d.doc.marks[1].geometry,
            Geometry::Cutout(Cutout { repair: None, .. })
        ));
        d.doc.history(false);
        d.doc.history(false);
        assert!(!d.doc.dirty());
    }
    #[test]
    fn manual_selection_can_snap_resize_and_nudge_with_separate_undo_steps() {
        let mut d = blank();
        let view = (300., 200.);
        d.change_tool(Tool::Move);
        d.begin(view, 10., 20.);
        d.update(view, 60., 40.);
        d.end();
        let source = Rect {
            x: 10,
            y: 20,
            w: 60,
            h: 40,
        };
        assert_eq!(d.crop, Some(source));
        d.regions.push(Rect {
            x: 110,
            y: 120,
            w: 60,
            h: 40,
        });
        d.begin(view, 40., 40.);
        d.update(view, 98., 1.);
        assert_eq!(d.guides[0], Some(110.));
        d.end();
        let rect = |d: &Draft| {
            let Geometry::Cutout(c) = &d.doc.current().unwrap().geometry else {
                panic!()
            };
            assert_eq!(c.source, source);
            c.target
        };
        let moved = Rect {
            x: 110,
            y: 21,
            ..source
        };
        assert_eq!(rect(&d), moved);
        d.begin(view, 170., 61.);
        d.update(view, 20., 10.);
        d.end();
        assert_eq!(
            rect(&d),
            Rect {
                w: 80,
                h: 50,
                ..moved
            }
        );
        d.nudge(1., 10.);
        assert_eq!(
            rect(&d),
            Rect {
                x: 111,
                y: 31,
                w: 80,
                h: 50
            }
        );
        d.doc.history(false);
        d.doc.history(false);
        assert_eq!(rect(&d), moved);
        d.doc.history(false);
        assert!(!d.doc.dirty());
    }
    #[test]
    fn text_preview_matches_apply_without_changing_history() {
        fn pixels(d: &Draft) -> Vec<u8> {
            let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 300, 200).unwrap();
            let cr = cairo::Context::new(&surface).unwrap();
            d.draw(&cr, 300, 200).unwrap();
            drop(cr);
            surface.take_data().unwrap().to_vec()
        }

        let mut d = blank();
        let blank_pixels = pixels(&d);
        let p = Point { x: 295., y: 2. };
        d.start_text(p, false);
        let frame = pixels(&d);
        assert!(frame != blank_pixels);
        assert_eq!(d.active_mark().unwrap().handles().len(), 8);
        d.update_text("Test".into());
        let first = pixels(&d);
        assert!(first != frame);
        assert!(!d.doc.dirty() && !d.doc.can_undo());
        d.finish_text(true);
        assert!(pixels(&d) == first);
        d.style.text_size = 60.;
        d.start_text(p, true);
        d.update_text(String::new());
        assert!(pixels(&d) == frame);
        d.update_text("New label".into());
        let edited = pixels(&d);
        assert!(edited != first);
        d.finish_text(false);
        assert!(pixels(&d) == first);
        d.place_text(p, "New label".into(), true);
        assert!(pixels(&d) == edited);
        d.doc.history(false);
        assert!(pixels(&d) == first);
    }

    #[test]
    fn text_frame_resize_and_formatting_are_one_cancellable_edit() {
        let mut d = blank();
        let view = (300., 200.);
        let p = Point { x: 20., y: 40. };
        d.start_text(p, false);
        let corner = d.active_mark().unwrap().handles()[2];
        d.begin(view, corner.x, corner.y);
        d.update(view, 90., 40.);
        d.end();
        let resized = d.active_mark().unwrap().handles()[2];
        assert_eq!(
            resized,
            Point {
                x: corner.x + 90.,
                y: corner.y + 40.
            }
        );
        d.update_text("A label\nTwo lines".into());
        d.edit_style(|s| s.wrap = true);
        d.edit_style(|s| s.bold = true);
        assert!(!d.doc.can_undo() && !d.style.bold);
        let preview = d.active_mark().unwrap().clone();
        d.finish_text(true);
        assert_eq!(d.doc.current(), Some(&preview));
        assert!(d.style.bold && d.style.wrap);
        d.history(false);
        assert!(!d.doc.dirty());
        d.history(true);
        d.start_text(p, true);
        d.update_text("Discard me".into());
        d.edit_style(|s| s.italic = true);
        d.begin(view, 60., 40.);
        d.update(view, 15., 20.);
        d.end();
        d.finish_text(false);
        assert!(!d.style.italic);
        assert_eq!(d.doc.current(), Some(&preview));
        let right = preview.handles()[5];
        d.begin(view, right.x, right.y);
        d.update(view, -50., 0.);
        d.end();
        assert_eq!(d.doc.current().unwrap().handles()[5].x, right.x - 50.);
        d.history(false);
        assert_eq!(d.doc.current(), Some(&preview));
    }

    #[test]
    fn text_near_the_upper_right_corner_stays_visible_after_editing() {
        let mut d = blank();
        let p = Point { x: 295., y: 2. };
        d.place_text(p, "Test".into(), false);
        d.place_text(p, "Longer label".into(), true);
        let (_, t, r, _) = d.doc.current().unwrap().bounds().unwrap();
        assert!(t >= 0. && r <= 300.);
        d.doc.history(false);
        assert!(matches!(&d.doc.current().unwrap().geometry,Geometry::Text(_,s) if s=="Test"));
        let before = d.doc.marks[0].clone();
        d.edit_style(|s| s.text_size = 55.);
        let (_, top, right, _) = d.doc.marks[0].bounds().unwrap();
        assert!(top >= 0. && right <= 300.);
        d.history(false);
        assert_eq!(d.doc.current(), Some(&before));
        d.history(true);
        assert_eq!(d.active_style().text_size, 55.);

        d.edit_style(|s| {
            s.bold = true;
            s.italic = true;
            s.underline = true;
            s.wrap = true;
            s.text_size = 20.;
        });
        d.place_text(p, "Test multiple words\nÇığ".into(), true);
        d.doc.select(None);
        let preview = cairo::ImageSurface::create(cairo::Format::ARgb32, 300, 200).unwrap();
        d.draw(&cairo::Context::new(&preview).unwrap(), 300, 200)
            .unwrap();
        let bytes = std::thread::spawn(move || d.image.render(&d.doc.marks, ExportFormat::Png))
            .join()
            .unwrap()
            .unwrap();
        let png = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).unwrap();
        assert!(preview.take_data().unwrap().as_ref() == png.take_data().unwrap().as_ref());
    }
    #[test]
    fn arrow_handles_bend_insert_and_undo() {
        let mut d = blank();
        let view = (300., 200.);
        d.change_tool(Tool::Arrow);
        d.begin(view, 40., 30.);
        d.update(view, 140., 0.);
        d.end();
        assert_eq!(d.tool, Tool::Arrow);
        d.begin(view, 110., 30.);
        d.update(view, 0., 70.);
        d.end();
        let m = d.doc.current().unwrap();
        assert_eq!(m.handles().len(), 3);
        let p = midpoints(&m.handles()).next().unwrap();
        d.double_click(view, p.x, p.y);
        assert_eq!(d.doc.current().unwrap().handles().len(), 4);
        d.doc.history(false);
        assert_eq!(d.doc.current().unwrap().handles().len(), 3);
    }
}
