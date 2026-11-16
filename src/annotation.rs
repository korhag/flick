//! Image-coordinate annotation objects shared by the editor and export renderer.
use gtk::cairo::{self, Context};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug)]
pub struct Style {
    pub color: (f64, f64, f64, f64),
    pub width: f64,
    pub text_size: f64,
}

#[derive(Clone, Debug)]
pub enum Geometry {
    Pen(Vec<Point>),
    Line(Point, Point),
    Arrow(Point, Point),
    Rectangle(Point, Point),
    Ellipse(Point, Point),
    Text(Point, String),
}

#[derive(Clone, Debug)]
pub struct Mark {
    pub geometry: Geometry,
    pub style: Style,
}

impl Mark {
    pub fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        let points: Vec<Point> = match &self.geometry {
            Geometry::Pen(points) => points.clone(),
            Geometry::Line(a, b)
            | Geometry::Arrow(a, b)
            | Geometry::Rectangle(a, b)
            | Geometry::Ellipse(a, b) => vec![*a, *b],
            Geometry::Text(origin, text) => vec![
                *origin,
                Point {
                    x: origin.x + text.chars().count() as f64 * self.style.text_size * 0.65,
                    y: origin.y - self.style.text_size,
                },
            ],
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
            Geometry::Line(a, b)
            | Geometry::Arrow(a, b)
            | Geometry::Rectangle(a, b)
            | Geometry::Ellipse(a, b) => vec![*a, *b],
            _ => Vec::new(),
        }
    }

    pub fn move_handle(&mut self, index: usize, point: Point) {
        match &mut self.geometry {
            Geometry::Line(a, b)
            | Geometry::Arrow(a, b)
            | Geometry::Rectangle(a, b)
            | Geometry::Ellipse(a, b) => match index {
                0 => *a = point,
                1 => *b = point,
                _ => {}
            },
            _ => {}
        }
    }

    pub fn translate(&mut self, dx: f64, dy: f64) {
        fn move_point(point: &mut Point, dx: f64, dy: f64) {
            point.x += dx;
            point.y += dy;
        }
        match &mut self.geometry {
            Geometry::Pen(points) => points.iter_mut().for_each(|p| move_point(p, dx, dy)),
            Geometry::Line(a, b)
            | Geometry::Arrow(a, b)
            | Geometry::Rectangle(a, b)
            | Geometry::Ellipse(a, b) => {
                move_point(a, dx, dy);
                move_point(b, dx, dy);
            }
            Geometry::Text(point, _) => move_point(point, dx, dy),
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
        let tolerance = tolerance.max(self.style.width / 2.0);
        match &self.geometry {
            Geometry::Pen(points) => {
                points
                    .windows(2)
                    .any(|pair| distance_to_segment(point, pair[0], pair[1]) <= tolerance)
                    || points
                        .first()
                        .is_some_and(|p| (point.x - p.x).hypot(point.y - p.y) <= tolerance)
            }
            Geometry::Line(a, b) | Geometry::Arrow(a, b) => {
                distance_to_segment(point, *a, *b) <= tolerance
            }
            Geometry::Rectangle(a, b) => {
                let left = a.x.min(b.x);
                let right = a.x.max(b.x);
                let top = a.y.min(b.y);
                let bottom = a.y.max(b.y);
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
                ((x.hypot(y) - 1.0) * rx.min(ry)).abs() <= tolerance
            }
            Geometry::Text(origin, text) => {
                // Refined with actual font metrics by the UI when available.
                point.x >= origin.x - tolerance
                    && point.x
                        <= origin.x + text.chars().count() as f64 * self.style.text_size + tolerance
                    && point.y >= origin.y - self.style.text_size - tolerance
                    && point.y <= origin.y + tolerance
            }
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
            Geometry::Line(start, end) | Geometry::Arrow(start, end) => {
                cr.move_to(start.x, start.y);
                cr.line_to(end.x, end.y);
                cr.stroke()?;
                if matches!(self.geometry, Geometry::Arrow(..)) {
                    let angle = (end.y - start.y).atan2(end.x - start.x);
                    let length = (self.style.width * 4.0).max(10.0);
                    for offset in [-0.5, 0.5] {
                        cr.move_to(end.x, end.y);
                        cr.line_to(
                            end.x - length * (angle + offset).cos(),
                            end.y - length * (angle + offset).sin(),
                        );
                    }
                    cr.stroke()?;
                }
            }
            Geometry::Rectangle(a, b) => {
                cr.rectangle(
                    a.x.min(b.x),
                    a.y.min(b.y),
                    (a.x - b.x).abs(),
                    (a.y - b.y).abs(),
                );
                cr.stroke()?;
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
                    cr.stroke()?;
                }
            }
            Geometry::Text(point, text) => {
                cr.set_font_size(self.style.text_size.max(1.0));
                cr.move_to(point.x, point.y);
                cr.show_text(text)?;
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
    fn handles_change_the_requested_endpoint_without_moving_the_other() {
        let start = Point { x: 3.0, y: 8.0 };
        let end = Point { x: 21.0, y: 30.0 };
        let mut mark = Mark {
            geometry: Geometry::Arrow(start, end),
            style: Style {
                color: (1.0, 0.0, 0.0, 1.0),
                width: 2.0,
                text_size: 12.0,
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
