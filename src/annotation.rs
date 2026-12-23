//! Image-coordinate annotation objects shared by the editor and export renderer.
use gtk::cairo::{self, Context};
use gtk::pango;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fill {
    None,
    Match,
    Custom,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub color: Rgba,
    pub width: f64,
    pub text_size: f64,
    pub wrap: bool,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub outline: bool,
    pub fill: Fill,
    pub fill_color: Option<(f64, f64, f64)>,
    pub opacity: f64,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            color: (1., 0.15, 0.12, 1.),
            width: 4.,
            text_size: 28.,
            wrap: false,
            bold: false,
            italic: false,
            underline: false,
            outline: true,
            fill: Fill::None,
            fill_color: None,
            opacity: 1.,
        }
    }
}

impl Style {
    pub fn custom_color(&self) -> (f64, f64, f64) {
        let (r, g, b, _) = self.color;
        self.fill_color.unwrap_or((r, g, b))
    }

    pub fn interior(&self) -> Option<Rgba> {
        let (r, g, b) = match self.fill {
            Fill::None => return None,
            Fill::Match => (self.color.0, self.color.1, self.color.2),
            Fill::Custom => self.custom_color(),
        };
        (self.opacity > 0.).then_some((r, g, b, self.opacity))
    }

    pub fn set_outline(&mut self, visible: bool) {
        self.outline = visible;
        if !visible {
            if self.fill == Fill::None {
                self.fill = Fill::Match;
            }
            if self.opacity == 0. {
                self.opacity = 1.;
            }
        }
    }

    pub fn set_fill(&mut self, fill: Fill) {
        self.fill = fill;
        if fill == Fill::Custom {
            self.fill_color = Some(self.custom_color());
        }
        if fill == Fill::None {
            self.outline = true;
        } else if self.opacity == 0. {
            self.opacity = 1.;
        }
    }

    pub fn set_custom_color(&mut self, (r, g, b, _): Rgba) {
        self.fill_color = Some((r, g, b));
        self.set_fill(Fill::Custom);
    }

    pub fn set_opacity(&mut self, opacity: f64) {
        self.opacity = opacity.clamp(0., 1.);
        if self.opacity == 0. {
            self.outline = true;
        }
    }

    fn paint_shape(&self, cr: &Context) -> Result<(), cairo::Error> {
        if let Some((r, g, b, alpha)) = self.interior() {
            cr.save()?;
            cr.set_source_rgba(r, g, b, alpha);
            cr.fill_preserve()?;
            cr.restore()?;
        }
        if self.outline {
            cr.stroke()?;
        } else {
            cr.new_path();
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    Pen(Arc<Vec<Point>>),
    Line(Point, Point),
    Arrow(Vec<Point>),
    Rectangle(Point, Point),
    Ellipse(Point, Point),
    Text(TextBox, String),
    Cutout(Cutout),
}

/// Requested frame in image coordinates. The visible frame grows to fit overflow
/// without losing the user's chosen wrap width when wrapping is switched off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextBox {
    pub origin: Point,
    pub width: f64,
    pub height: f64,
}

impl TextBox {
    fn layout(
        &self,
        text: &str,
        style: &Style,
    ) -> Result<(pango::Layout, Point, Point), cairo::Error> {
        // Lay out at image scale even when the canvas is zoomed. Export runs on
        // a worker, so only the plain text and style travel with the annotation.
        let cr = Context::new(cairo::RecordingSurface::create(
            cairo::Content::ColorAlpha,
            None,
        )?)?;
        let layout = pangocairo::functions::create_layout(&cr);
        let mut font = pango::FontDescription::from_string("Sans");
        font.set_absolute_size(style.text_size * pango::SCALE as f64);
        if style.bold {
            font.set_weight(pango::Weight::Bold);
        }
        if style.italic {
            font.set_style(pango::Style::Italic);
        }
        layout.set_font_description(Some(&font));
        if style.underline {
            let attrs = pango::AttrList::new();
            attrs.insert(pango::AttrInt::new_underline(pango::Underline::Single));
            layout.set_attributes(Some(&attrs));
        }
        const PAD: f64 = 4.;
        if style.wrap {
            layout.set_width(((self.width - 2. * PAD).max(1.) * pango::SCALE as f64) as i32);
            layout.set_wrap(pango::WrapMode::WordChar);
        }
        layout.set_text(text);
        let (ink, logical) = layout.pixel_extents();
        // Allow glyph overhangs to use the padding before expanding the box.
        let offset = Point {
            x: self.origin.x + PAD.max(-ink.x() as f64),
            y: self.origin.y + PAD.max(-ink.y() as f64),
        };
        let end = Point {
            x: (self.origin.x + self.width)
                .max(offset.x + PAD + logical.width() as f64)
                .max(offset.x + (ink.x() + ink.width()) as f64),
            y: (self.origin.y + self.height)
                .max(offset.y + PAD + logical.height() as f64)
                .max(offset.y + (ink.y() + ink.height()) as f64),
        };
        Ok((layout, offset, end))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub geometry: Geometry,
    pub style: Style,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

// Corners clockwise from top left, then the middle of each edge in the same order.
fn box_handles(a: Point, b: Point) -> [Point; 8] {
    let (l, r) = (a.x.min(b.x), a.x.max(b.x));
    let (t, b) = (a.y.min(b.y), a.y.max(b.y));
    let (x, y) = ((l + r) / 2., (t + b) / 2.);
    [
        Point { x: l, y: t },
        Point { x: r, y: t },
        Point { x: r, y: b },
        Point { x: l, y: b },
        Point { x, y: t },
        Point { x: r, y },
        Point { x, y: b },
        Point { x: l, y },
    ]
}

fn resize_box(mut a: Point, mut b: Point, index: usize, p: Point) -> (Point, Point) {
    // Keep the original orientation, including shapes drawn bottom to top or right to left.
    let (left, right) = if a.x <= b.x {
        (&mut a.x, &mut b.x)
    } else {
        (&mut b.x, &mut a.x)
    };
    let (top, bottom) = if a.y <= b.y {
        (&mut a.y, &mut b.y)
    } else {
        (&mut b.y, &mut a.y)
    };
    match index {
        0 | 3 | 7 => *left = p.x,
        1 | 2 | 5 => *right = p.x,
        _ => {}
    }
    match index {
        0 | 1 | 4 => *top = p.y,
        2 | 3 | 6 => *bottom = p.y,
        _ => {}
    }
    (a, b)
}

impl Rect {
    pub fn between(a: Point, b: Point) -> Self {
        let (x, y) = (a.x.round() as i32, a.y.round() as i32);
        let (u, v) = (b.x.round() as i32, b.y.round() as i32);
        Self {
            x: x.min(u),
            y: y.min(v),
            w: (x - u).abs(),
            h: (y - v).abs(),
        }
    }
    pub fn corners(self) -> [Point; 4] {
        let (x, y) = (self.x as f64, self.y as f64);
        let (r, b) = (x + self.w as f64, y + self.h as f64);
        [
            Point { x, y },
            Point { x: r, y },
            Point { x: r, y: b },
            Point { x, y: b },
        ]
    }
    pub fn handles(self) -> [Point; 8] {
        let [a, _, b, _] = self.corners();
        box_handles(a, b)
    }
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x as f64
            && p.y >= self.y as f64
            && p.x < (self.x + self.w) as f64
            && p.y < (self.y + self.h) as f64
    }
    pub fn resize(self, index: usize, p: Point) -> Self {
        let [a, _, b, _] = self.corners();
        let (a, b) = resize_box(a, b, index, p);
        let rect = Self::between(a, b);
        if rect.w < 2 || rect.h < 2 {
            self
        } else {
            rect
        }
    }
}

pub type Rgba = (f64, f64, f64, f64);
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Repair {
    Solid(Rgba),
    Gradient(Rgba, Rgba, bool),
}

/// Frozen pixels are native, premultiplied Cairo ARGB32 at source size.
/// Bytes are shared across duplicates, undo history and the export worker.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Original,
    Frozen(gtk::glib::Bytes),
    // A cut leaves only the repair, in the same layer as the removed piece.
    Hole { original: bool },
}

/// Source rectangles stay fixed even when the target is moved or resized.
/// Copies have no repair. Moving a piece never moves its repair.
#[derive(Clone, Debug, PartialEq)]
pub struct Cutout {
    pub content: Content,
    pub source: Rect,
    pub target: Rect,
    pub repair: Option<Repair>,
}

impl Cutout {
    pub fn original(&self) -> bool {
        matches!(
            self.content,
            Content::Original | Content::Hole { original: true }
        )
    }

    pub fn hole(&self) -> bool {
        matches!(self.content, Content::Hole { .. })
    }
}

impl Point {
    pub fn distance(self, other: Point) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }
    fn offset(self, dx: f64, dy: f64) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
        }
    }
}

// Interpolate the on-curve nodes with cubic Hermite spans. Shorten tangents
// at unevenly spaced bends so a short span cannot overshoot a long one.
fn span(nodes: &[Point], i: usize) -> [Point; 4] {
    let (a, b) = (nodes[i], nodes[i + 1]);
    let prev = nodes[i.saturating_sub(1)];
    let next = nodes[(i + 2).min(nodes.len() - 1)];
    let d = a.distance(b);
    let tangent = |p: Point, q: Point, len: f64| {
        let t = len / (3.0 * p.distance(q).max(1e-9));
        ((q.x - p.x) * t, (q.y - p.y) * t)
    };
    let (u, v) = tangent(prev, b, if i == 0 { d } else { d.min(prev.distance(a)) });
    let (s, t) = tangent(
        a,
        next,
        if i + 2 == nodes.len() {
            d
        } else {
            d.min(b.distance(next))
        },
    );
    [a, a.offset(u, v), b.offset(-s, -t), b]
}

fn at([a, b, c, d]: [Point; 4], t: f64) -> Point {
    let u = 1.0 - t;
    let f = |a, b, c, d| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
    Point {
        x: f(a.x, b.x, c.x, d.x),
        y: f(a.y, b.y, c.y, d.y),
    }
}

pub fn midpoints(nodes: &[Point]) -> impl Iterator<Item = Point> + '_ {
    (0..nodes.len().saturating_sub(1)).map(|i| at(span(nodes, i), 0.5))
}

pub fn nearest_span(nodes: &[Point], p: Point) -> Option<(usize, Point, f64)> {
    let mut best = None;
    for i in 0..nodes.len().saturating_sub(1) {
        let curve = span(nodes, i);
        let steps = if nodes.len() == 2 {
            1
        } else {
            (curve[0].distance(curve[3]).sqrt() * 2.0).clamp(16.0, 256.0) as usize
        };
        let mut a = curve[0];
        for n in 1..=steps {
            let b = at(curve, n as f64 / steps as f64);
            let (x, y) = (b.x - a.x, b.y - a.y);
            let t =
                (((p.x - a.x) * x + (p.y - a.y) * y) / (x * x + y * y).max(1e-12)).clamp(0.0, 1.0);
            let q = a.offset(x * t, y * t);
            let d = q.distance(p);
            if best.is_none_or(|(_, _, old)| d < old) {
                best = Some((i, q, d));
            }
            a = b;
        }
    }
    best
}

fn arrow_path(cr: &Context, nodes: &[Point], width: f64) {
    if nodes.len() < 2 {
        return;
    }
    cr.move_to(nodes[0].x, nodes[0].y);
    for i in 0..nodes.len() - 1 {
        let [_, a, b, c] = span(nodes, i);
        cr.curve_to(a.x, a.y, b.x, b.y, c.x, c.y);
    }
    let end = nodes[nodes.len() - 1];
    let Some(start) = nodes.iter().rev().find(|p| p.distance(end) > 1e-6) else {
        return;
    };
    let angle = (end.y - start.y).atan2(end.x - start.x);
    let length = (width * 4.0).max(10.0);
    for offset in [-0.5, 0.5] {
        cr.move_to(end.x, end.y);
        cr.line_to(
            end.x - length * (angle + offset).cos(),
            end.y - length * (angle + offset).sin(),
        );
    }
}

// Keep bounds, hit testing and the exported curve on exactly the same path.
fn measure() -> Option<Context> {
    Context::new(cairo::RecordingSurface::create(cairo::Content::ColorAlpha, None).ok()?).ok()
}

impl Mark {
    pub fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        let pair;
        let points: &[Point] = match &self.geometry {
            Geometry::Pen(points) => points,
            Geometry::Line(a, b) | Geometry::Rectangle(a, b) | Geometry::Ellipse(a, b) => {
                pair = [*a, *b];
                &pair
            }
            Geometry::Arrow(nodes) => {
                let cr = measure()?;
                arrow_path(&cr, nodes, self.style.width);
                return cr.path_extents().ok();
            }
            Geometry::Cutout(piece) => {
                let [a, _, b, _] = piece.target.corners();
                return Some((a.x, a.y, b.x, b.y));
            }
            Geometry::Text(frame, text) => {
                let (_, _, end) = frame.layout(text, &self.style).ok()?;
                return Some((frame.origin.x, frame.origin.y, end.x, end.y));
            }
        };
        let first = *points.first()?;
        let (mut left, mut top, mut right, mut bottom) = (first.x, first.y, first.x, first.y);
        for p in points.iter().skip(1) {
            left = left.min(p.x);
            right = right.max(p.x);
            top = top.min(p.y);
            bottom = bottom.max(p.y);
        }
        Some((left, top, right, bottom))
    }

    pub fn handles(&self) -> Vec<Point> {
        match &self.geometry {
            Geometry::Line(a, b) => vec![*a, *b],
            Geometry::Rectangle(a, b) | Geometry::Ellipse(a, b) => box_handles(*a, *b).to_vec(),
            Geometry::Arrow(nodes) => nodes.clone(),
            Geometry::Cutout(piece) => piece.target.handles().to_vec(),
            Geometry::Text(..) => self.bounds().map_or_else(Vec::new, |(x, y, r, b)| {
                box_handles(Point { x, y }, Point { x: r, y: b }).to_vec()
            }),
            _ => Vec::new(),
        }
    }

    pub fn move_handle(&mut self, index: usize, point: Point) {
        match &mut self.geometry {
            Geometry::Rectangle(a, b) | Geometry::Ellipse(a, b) => {
                (*a, *b) = resize_box(*a, *b, index, point);
            }
            Geometry::Line(a, b) => match index {
                0 => *a = point,
                1 => *b = point,
                _ => {}
            },
            Geometry::Arrow(nodes) => {
                if let Some(node) = nodes.get_mut(index) {
                    *node = point
                }
            }
            Geometry::Cutout(piece) => piece.target = piece.target.resize(index, point),
            Geometry::Text(frame, text) => {
                let Ok((_, _, end)) = frame.layout(text, &self.style) else {
                    return;
                };
                let (start, end) = resize_box(frame.origin, end, index, point);
                if matches!(index, 0..=3 | 5 | 7) {
                    frame.width = (end.x - start.x).max(16.);
                    if matches!(index, 0 | 3 | 7) {
                        frame.origin.x = end.x - frame.width;
                    }
                }
                if matches!(index, 0..=4 | 6) {
                    frame.height = (end.y - start.y).max(16.);
                    if matches!(index, 0 | 1 | 4) {
                        frame.origin.y = end.y - frame.height;
                    }
                }
            }
            _ => {}
        }
    }

    pub fn translate(&mut self, dx: f64, dy: f64) {
        fn move_point(point: &mut Point, dx: f64, dy: f64) {
            point.x += dx;
            point.y += dy;
        }
        match &mut self.geometry {
            Geometry::Arrow(nodes) => nodes.iter_mut().for_each(|p| move_point(p, dx, dy)),
            Geometry::Cutout(piece) => {
                piece.target.x += dx.round() as i32;
                piece.target.y += dy.round() as i32;
            }
            Geometry::Pen(points) => Arc::make_mut(points)
                .iter_mut()
                .for_each(|p| move_point(p, dx, dy)),
            Geometry::Line(a, b) | Geometry::Rectangle(a, b) | Geometry::Ellipse(a, b) => {
                move_point(a, dx, dy);
                move_point(b, dx, dy);
            }
            Geometry::Text(frame, _) => move_point(&mut frame.origin, dx, dy),
        }
    }

    /// Hit-test in image coordinates, with tolerance adjusted by the caller's zoom.
    pub fn hit_test(&self, point: Point, tolerance: f64) -> bool {
        fn distance_to_segment(p: Point, a: Point, b: Point) -> f64 {
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let length_squared = dx * dx + dy * dy;
            if length_squared == 0.0 {
                return (p.x - a.x).hypot(p.y - a.y);
            }
            let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / length_squared).clamp(0.0, 1.0);
            (p.x - (a.x + t * dx)).hypot(p.y - (a.y + t * dy))
        }
        let shape = matches!(
            self.geometry,
            Geometry::Rectangle(..) | Geometry::Ellipse(..)
        );
        // Text has no stroke, even when the drawing tool last used a thick line.
        let tolerance =
            if matches!(self.geometry, Geometry::Text(..)) || (shape && !self.style.outline) {
                tolerance
            } else {
                tolerance.max(self.style.width / 2.0)
            };
        match &self.geometry {
            Geometry::Pen(points) => {
                points
                    .windows(2)
                    .any(|pair| distance_to_segment(point, pair[0], pair[1]) <= tolerance)
                    || points
                        .first()
                        .is_some_and(|p| (point.x - p.x).hypot(point.y - p.y) <= tolerance)
            }
            Geometry::Arrow(nodes) => measure().is_some_and(|cr| {
                arrow_path(&cr, nodes, self.style.width);
                cr.set_line_width(tolerance * 2.0);
                cr.set_line_cap(cairo::LineCap::Round);
                cr.in_stroke(point.x, point.y).unwrap_or(false)
            }),
            Geometry::Cutout(piece) => piece.target.contains(point),
            Geometry::Line(a, b) => distance_to_segment(point, *a, *b) <= tolerance,
            Geometry::Rectangle(a, b) => {
                let left = a.x.min(b.x);
                let right = a.x.max(b.x);
                let top = a.y.min(b.y);
                let bottom = a.y.max(b.y);
                if self.style.interior().is_some()
                    && (left..=right).contains(&point.x)
                    && (top..=bottom).contains(&point.y)
                {
                    return true;
                }
                let corners = [
                    Point { x: left, y: top },
                    Point { x: right, y: top },
                    Point {
                        x: right,
                        y: bottom,
                    },
                    Point { x: left, y: bottom },
                    Point { x: left, y: top },
                ];
                corners
                    .windows(2)
                    .any(|pair| distance_to_segment(point, pair[0], pair[1]) <= tolerance)
            }
            Geometry::Ellipse(a, b) => {
                let rx = (a.x - b.x).abs() / 2.0;
                let ry = (a.y - b.y).abs() / 2.0;
                if rx == 0.0 || ry == 0.0 {
                    return distance_to_segment(point, *a, *b) <= tolerance;
                }
                let x = (point.x - (a.x + b.x) / 2.0) / rx;
                let y = (point.y - (a.y + b.y) / 2.0) / ry;
                let radius = x.hypot(y);
                (self.style.interior().is_some() && radius <= 1.)
                    || ((radius - 1.0) * rx.min(ry)).abs() <= tolerance
            }
            Geometry::Text(..) => self.bounds().is_some_and(|(l, t, r, b)| {
                point.x >= l - tolerance
                    && point.x <= r + tolerance
                    && point.y >= t - tolerance
                    && point.y <= b + tolerance
            }),
        }
    }

    pub fn draw(&self, cr: &Context) -> Result<(), cairo::Error> {
        cr.save()?;
        let (r, g, b, a) = self.style.color;
        cr.set_source_rgba(r, g, b, a);
        cr.set_line_width(self.style.width.max(0.1));
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        match &self.geometry {
            Geometry::Pen(points) => {
                if let Some((first, rest)) = points.split_first() {
                    cr.move_to(first.x, first.y);
                    for point in rest {
                        cr.line_to(point.x, point.y);
                    }
                    // A short segment ensures a single click makes a visible dot.
                    if rest.is_empty() {
                        cr.line_to(first.x + 0.001, first.y);
                    }
                    cr.stroke()?;
                }
            }
            Geometry::Line(start, end) => {
                cr.move_to(start.x, start.y);
                cr.line_to(end.x, end.y);
                cr.stroke()?;
            }
            Geometry::Arrow(nodes) => {
                arrow_path(cr, nodes, self.style.width);
                cr.stroke()?;
            }
            Geometry::Cutout(_) => {} // Composited in the image layer.
            Geometry::Rectangle(a, b) => {
                cr.rectangle(
                    a.x.min(b.x),
                    a.y.min(b.y),
                    (a.x - b.x).abs(),
                    (a.y - b.y).abs(),
                );
                self.style.paint_shape(cr)?;
            }
            Geometry::Ellipse(a, b) => {
                let rx = (a.x - b.x).abs() / 2.0;
                let ry = (a.y - b.y).abs() / 2.0;
                if rx > 0.0 && ry > 0.0 {
                    cr.save()?;
                    cr.translate((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                    cr.scale(rx, ry);
                    cr.arc(0.0, 0.0, 1.0, 0.0, std::f64::consts::TAU);
                    cr.restore()?;
                    self.style.paint_shape(cr)?;
                }
            }
            Geometry::Text(frame, text) => {
                let (layout, offset, _) = frame.layout(text, &self.style)?;
                cr.move_to(offset.x, offset.y);
                pangocairo::functions::show_layout(cr, &layout);
                cr.new_path();
            }
        }
        cr.restore()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::cairo::{Format, ImageSurface};

    #[test]
    fn text_wrap_reflows_without_changing_explicit_line_breaks() {
        let mut frame = TextBox {
            origin: Point { x: 0., y: 0. },
            width: 90.,
            height: 0.,
        };
        let mut style = Style {
            text_size: 20.,
            ..Style::default()
        };
        let text = "one two three four\nİstanbul";
        let (single, _, end) = frame.layout(text, &style).unwrap();
        assert_eq!(single.line_count(), 2);
        assert!(end.x > frame.width);
        style.wrap = true;
        let (wrapped, _, taller) = frame.layout(text, &style).unwrap();
        assert!(wrapped.line_count() > 2 && taller.y > end.y);
        let (unbroken, _, _) = frame.layout("verylongunbrokenword", &style).unwrap();
        assert!(unbroken.line_count() > 1);
        frame.width = 450.;
        let (wide, _, _) = frame.layout(text, &style).unwrap();
        assert_eq!(wide.line_count(), 2);
        assert_eq!(wide.text(), text);
    }

    #[test]
    fn box_handles_share_the_same_anchors_in_both_drawing_directions() {
        let a = Point { x: 10., y: 20. };
        let b = Point { x: 90., y: 60. };
        let rect = Rect::between(a, b);
        let expected = [
            (15., 25., 90., 60.),
            (10., 25., 15., 60.),
            (10., 20., 15., 25.),
            (15., 20., 90., 25.),
            (10., 25., 90., 60.),
            (10., 20., 15., 60.),
            (10., 20., 90., 25.),
            (15., 20., 90., 60.),
        ];
        for geometry in [
            Geometry::Rectangle(a, b),
            Geometry::Ellipse(b, a),
            Geometry::Cutout(Cutout {
                content: Content::Original,
                source: rect,
                target: rect,
                repair: None,
            }),
        ] {
            let original = Mark {
                geometry,
                style: Style::default(),
            };
            assert_eq!(original.handles(), rect.handles());
            for (i, bounds) in expected.iter().enumerate() {
                let mut m = original.clone();
                m.move_handle(i, Point { x: 15., y: 25. });
                assert_eq!(m.bounds(), Some(*bounds));
                if let Geometry::Cutout(c) = m.geometry {
                    assert_eq!(c.source, rect);
                }
            }
        }
    }

    #[test]
    fn fill_can_follow_the_outline_or_keep_its_own_color() {
        let mut s = Style::default();
        assert!(s.outline && s.interior().is_none());
        s.set_outline(false);
        assert_eq!(s.interior(), Some(s.color));
        s.color = (1., 0., 0., 1.);
        s.set_opacity(0.25);
        assert_eq!(s.interior(), Some((1., 0., 0., 0.25)));
        s.set_custom_color((0., 0., 1., 1.));
        s.color = (0., 1., 0., 1.);
        assert_eq!(s.interior(), Some((0., 0., 1., 0.25)));
        s.set_fill(Fill::None);
        assert!(s.outline && s.interior().is_none());
        s.set_fill(Fill::Custom);
        assert_eq!(s.interior(), Some((0., 0., 1., 0.25)));
        s.set_outline(false);
        s.set_opacity(0.);
        assert!(s.outline && s.interior().is_none());
        s.set_outline(false);
        assert!(s.interior().is_some());
    }

    #[test]
    fn only_filled_shapes_select_by_their_interior() {
        let a = Point { x: 10., y: 20. };
        let b = Point { x: 90., y: 60. };
        for geometry in [Geometry::Rectangle(a, b), Geometry::Ellipse(b, a)] {
            let mut mark = Mark {
                geometry,
                style: Style::default(),
            };
            let center = Point { x: 50., y: 40. };
            assert!(!mark.hit_test(center, 1.));
            mark.style.set_fill(Fill::Match);
            mark.style.set_opacity(0.3);
            assert!(mark.hit_test(center, 1.));
            mark.style.set_outline(false);
            assert!(mark.hit_test(center, 1.));
            if matches!(mark.geometry, Geometry::Ellipse(..)) {
                assert!(!mark.hit_test(a, 1.));
            }
            mark.style.set_opacity(0.);
            assert!(!mark.hit_test(center, 1.));
        }
    }

    #[test]
    fn handles_change_the_requested_endpoint_without_moving_the_other() {
        let start = Point { x: 3.0, y: 8.0 };
        let end = Point { x: 21.0, y: 30.0 };
        let mut mark = Mark {
            geometry: Geometry::Arrow(vec![start, end]),
            style: Style {
                color: (1.0, 0.0, 0.0, 1.0),
                width: 2.0,
                text_size: 12.0,
                ..Style::default()
            },
        };
        let replacement = Point { x: 14.0, y: 9.0 };
        mark.move_handle(1, replacement);
        assert_eq!(mark.handles(), vec![start, replacement]);
        assert!(mark.hit_test(start, 1.0));
        assert!(!mark.hit_test(end, 1.0));
    }

    #[test]
    fn draw_and_move_marks_in_image_coordinates() {
        let mut surface = ImageSurface::create(Format::ARgb32, 100, 100).unwrap();
        let context = Context::new(&surface).unwrap();
        let mut mark = Mark {
            geometry: Geometry::Line(Point { x: 10.0, y: 10.0 }, Point { x: 30.0, y: 10.0 }),
            style: Style {
                color: (1.0, 0.0, 0.0, 1.0),
                width: 4.0,
                text_size: 20.0,
                ..Style::default()
            },
        };
        mark.translate(0.0, 20.0);
        mark.draw(&context).unwrap();
        drop(context);
        surface.flush();
        let stride = surface.stride() as usize;
        let pixels = surface.data().unwrap();
        assert_eq!(pixels[10 * stride + 20 * 4 + 3], 0);
        assert!(pixels[30 * stride + 20 * 4 + 3] > 0);
    }
}
