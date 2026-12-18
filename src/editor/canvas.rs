use super::*;
use crate::annotation::{midpoints, nearest_span, Cutout, Rect, Repair};
use crate::viewport::{pan_for_zoom, Transform};
use document::Document;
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
    pub fill_picker: bool,
    drag: Option<Gesture>,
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
            style: Style {
                color: (1., 0.15, 0.12, 1.),
                width: 4.,
                text_size: 28.,
            },
            tool: Tool::Select,
            crop: None,
            regions: Vec::new(),
            candidates: Vec::new(),
            space: false,
            snap: true,
            fill_picker: false,
            drag: None,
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
        self.fill_picker = false;
        self.tool = t;
        if t != Tool::Select {
            self.doc.select(None);
            self.clear_crop();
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
        if self.crop.is_some() {
            self.tool = Tool::Select;
        }
    }
    pub fn cycle(&mut self) {
        if !self.candidates.is_empty() {
            self.candidates.rotate_left(1);
            self.crop = self.candidates.first().copied();
        }
    }
    fn piece(&self, r: Rect) -> Mark {
        Mark {
            geometry: Geometry::Cutout(Cutout {
                source: r,
                target: r,
                repair: Some(self.image.repair(r)),
            }),
            style: self.style.clone(),
        }
    }
    pub fn place_text(&mut self, origin: Point, value: String, existing: bool) {
        let geometry = Geometry::Text(origin, value);
        let size = self.size();
        if existing {
            self.doc.edit(|m| {
                m.geometry = geometry;
                keep_inside(m, size);
            });
        } else {
            let mut m = Mark {
                style: self.style.clone(),
                geometry,
            };
            keep_inside(&mut m, size);
            self.doc.add(m);
        }
        self.tool = Tool::Select;
    }
    pub fn duplicate(&mut self) {
        let Some(mut m) = self
            .crop
            .map(|r| self.piece(r))
            .or_else(|| self.doc.current().cloned())
        else {
            return;
        };
        if let Geometry::Cutout(piece) = &mut m.geometry {
            piece.repair = None;
        }
        self.clear_crop();
        m.translate(12., 12.);
        keep_inside(&mut m, self.size());
        self.doc.add(m);
        self.tool = Tool::Select;
    }
    pub fn nudge(&mut self, dx: f64, dy: f64) {
        let size = self.size();
        if let Some(r) = self.crop {
            let mut m = self.piece(r);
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
        // Annotations are displayed above all moved image fragments.
        for cutouts in [false, true] {
            if let Some(i) = self.doc.marks.iter().rposition(|m| {
                matches!(m.geometry, Geometry::Cutout(_)) == cutouts && m.hit_test(p, tol)
            }) {
                return Some(i);
            }
        }
        None
    }
    fn clamp(&self, p: Point) -> Point {
        Point {
            x: p.x.clamp(0., self.size().0),
            y: p.y.clamp(0., self.size().1),
        }
    }

    // Return a text anchor to begin inline editing.
    pub fn begin(&mut self, view: (f64, f64), x: f64, y: f64) -> Option<Point> {
        let t = self.transform(view);
        let (x, y) = t.image_point((x, y));
        let p = Point { x, y };
        if self.space {
            self.drag = Some(Gesture {
                start: p,
                action: Action::Pan(self.pan),
                before: None,
                original_crop: None,
            });
            return None;
        }
        let tolerance = 8. / t.scale;
        if self.clamp(p) != p {
            if self.tool == Tool::Select {
                self.doc.select(None);
                self.clear_crop();
            }
            return None;
        }
        let mut before = None;
        let original_crop = self.crop;
        let action = match self.tool {
            Tool::Eyedropper => {
                let color = self.image.color(p);
                if self.fill_picker {
                    self.doc.edit(|m| {
                        if let Geometry::Cutout(c) = &mut m.geometry {
                            c.repair = Some(Repair::Solid(color));
                        }
                    });
                    self.fill_picker = false;
                } else {
                    self.style.color = color;
                }
                self.tool = Tool::Select;
                return None;
            }
            Tool::Text => return Some(p),
            Tool::Move => {
                self.crop = None;
                Action::Box
            }
            Tool::Select => {
                self.doc.node = None;
                if let Some(r) = self.crop {
                    if let Some(i) = r.corners().iter().position(|h| h.distance(p) <= tolerance) {
                        self.drag = Some(Gesture {
                            start: p,
                            action: Action::Crop(r, i),
                            before: None,
                            original_crop,
                        });
                        return None;
                    }
                    self.clear_crop();
                    if r.contains(p) {
                        self.doc.marks.push(self.piece(r));
                        self.doc.select(Some(self.doc.marks.len() - 1));
                        self.drag = Some(Gesture {
                            start: p,
                            action: Action::Move,
                            before: None,
                            original_crop,
                        });
                        return None;
                    }
                }
                let handle = self.doc.current().and_then(|m| {
                    if let Some(i) = m.handles().iter().position(|q| q.distance(p) <= tolerance) {
                        return Some(Action::Handle(i));
                    }
                    if let Geometry::Arrow(nodes) = &m.geometry {
                        return midpoints(nodes)
                            .position(|q| q.distance(p) <= tolerance)
                            .map(|i| Action::Bend(i + 1));
                    }
                    None
                });
                let action = if let Some(handle) = handle {
                    handle
                } else {
                    self.doc.select(self.hit(p, tolerance));
                    Action::Move
                };
                before = self.doc.current().cloned();
                let m = before.as_ref()?;
                if !matches!(m.geometry, Geometry::Cutout(_)) {
                    self.style = m.style.clone();
                }
                if let (Action::Handle(i), Geometry::Arrow(nodes)) = (&action, &m.geometry) {
                    if *i > 0 && *i + 1 < nodes.len() {
                        self.doc.node = Some(*i);
                    }
                }
                action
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
                Action::Draw
            }
        };
        self.drag = Some(Gesture {
            start: p,
            action,
            before,
            original_crop,
        });
        None
    }

    pub fn double_click(&mut self, view: (f64, f64), x: f64, y: f64) -> Option<(Point, String)> {
        if self.tool != Tool::Select || self.space {
            return None;
        }
        let t = self.transform(view);
        let (x, y) = t.image_point((x, y));
        let p = Point { x, y };
        let i = self.hit(p, 8. / t.scale)?;
        let m = self.doc.marks[i].clone();
        if !matches!(m.geometry, Geometry::Arrow(_) | Geometry::Text(..)) {
            return None;
        }
        self.cancel_drag();
        self.clear_crop();
        self.doc.select(Some(i));
        match m.geometry {
            Geometry::Text(origin, value) => return Some((origin, value)),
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
        let Some(i) = self.doc.selected else { return };
        let size = self.size();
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
            Action::Box | Action::Crop(..) => self.crop = g.original_crop,
            _ => {
                if let Some(i) = self.doc.selected {
                    if let Some(old) = g.before {
                        self.doc.marks[i] = old;
                    } else {
                        self.doc.marks.remove(i);
                        self.doc.select(None);
                        self.crop = g.original_crop;
                    }
                    self.doc.node = None;
                }
            }
        }
    }
    pub fn end(&mut self) {
        let Some(g) = self.drag.take() else { return };
        self.guides = [None; 2];
        match g.action {
            Action::Pan(_) | Action::Crop(..) => return,
            Action::Box => {
                if self.crop.is_none_or(|r| r.w < 3 || r.h < 3) {
                    self.select_region(g.start);
                } else {
                    self.candidates.clear();
                    self.tool = Tool::Select;
                }
                return;
            }
            _ => {}
        }
        let Some(i) = self.doc.selected else { return };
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
            return;
        }
        self.doc.record(i, g.before, Some(m.clone()));
        if self.tool != Tool::Pen {
            self.tool = Tool::Select;
        }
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
        export::paint_layers(cr, &self.source, &self.doc.marks)?;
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
        let selected = self.doc.current();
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
                || selected.is_some_and(|m| matches!(m.geometry, Geometry::Cutout(_)));
            let pad = if exact { 0. } else { 5. * unit };
            cr.set_source_rgb(0.14, 0.64, 1.);
            cr.set_line_width(1.5 * unit);
            cr.set_dash(&[4. * unit, 3. * unit], 0.);
            cr.rectangle(l - pad, top - pad, r - l + 2. * pad, b - top + 2. * pad);
            cr.stroke()?;
            cr.set_dash(&[], 0.);
            let handles = self
                .crop
                .map(|r| r.corners().to_vec())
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
            Geometry::Cutout(p) if i != index => Some(p.target),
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
        let Geometry::Cutout(c) = d.doc.marks[0].geometry else {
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
            let Geometry::Cutout(c) = d.doc.current().unwrap().geometry else {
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
    fn text_near_the_upper_right_corner_stays_visible_after_editing() {
        let mut d = blank();
        let p = Point { x: 295., y: 2. };
        d.place_text(p, "Test".into(), false);
        d.place_text(p, "Longer label".into(), true);
        let (_, t, r, _) = d.doc.current().unwrap().bounds().unwrap();
        assert!(t >= 0. && r <= 300.);
        d.doc.history(false);
        assert!(matches!(&d.doc.current().unwrap().geometry,Geometry::Text(_,s) if s=="Test"));
    }
    #[test]
    fn arrow_handles_bend_insert_and_undo() {
        let mut d = blank();
        let view = (300., 200.);
        d.change_tool(Tool::Arrow);
        d.begin(view, 40., 30.);
        d.update(view, 140., 0.);
        d.end();
        assert_eq!(d.tool, Tool::Select);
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
