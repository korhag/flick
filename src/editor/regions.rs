//! Detect the straight sides of screenshot controls without interpreting their text.
use super::ImageSnapshot;
use crate::annotation::{Point, Rect, Repair, Rgba};
use gtk::gio::{self, prelude::*};
use std::collections::HashMap;

impl ImageSnapshot {
    fn pixel(&self, x: i32, y: i32) -> [u8; 4] {
        let i = (y as usize * self.stride as usize) + x as usize * if self.alpha { 4 } else { 3 };
        let bytes = self.bytes.as_ref();
        [
            bytes[i],
            bytes[i + 1],
            bytes[i + 2],
            if self.alpha { bytes[i + 3] } else { 255 },
        ]
    }
    pub(super) fn color(&self, p: Point) -> Rgba {
        rgba(self.pixel(
            (p.x.floor() as i32).clamp(0, self.width - 1),
            (p.y.floor() as i32).clamp(0, self.height - 1),
        ))
    }

    /// Ignore isolated letters and icons when estimating each outer edge.
    pub(super) fn repair(&self, r: Rect) -> Repair {
        let side = |x: i32, y: i32, dx: i32, dy: i32, len: i32| {
            let mut colors = HashMap::new();
            let mut count = 0;
            for k in (0..len).step_by((len / 256).max(1) as usize) {
                let (x, y) = (x + dx * k, y + dy * k);
                if x >= 0 && y >= 0 && x < self.width && y < self.height {
                    let c = self.pixel(x, y);
                    *colors.entry(c).or_insert(0usize) += 1;
                    count += 1;
                }
            }
            colors
                .into_iter()
                .max_by_key(|&(c, n)| (n, c))
                .map(|(c, n)| (c, n * 2 >= count))
        };
        let sides = [
            side(r.x - 2, r.y, 0, 1, r.h),
            side(r.x + r.w + 1, r.y, 0, 1, r.h),
            side(r.x, r.y - 2, 1, 0, r.w),
            side(r.x, r.y + r.h + 1, 1, 0, r.w),
        ];
        // On a smooth gradient the two non-uniform sides may have the same
        // most frequent color. Only trust a mode that covers half its side.
        let samples: Vec<_> = sides
            .iter()
            .flatten()
            .filter_map(|&(c, uniform)| uniform.then_some(c))
            .collect();
        for &c in &samples {
            if samples.iter().filter(|&&p| delta(c, p) < 4).count() >= 2 {
                return Repair::Solid(rgba(c));
            }
        }
        for i in [2, 0] {
            if let (Some((a, true)), Some((b, true))) = (sides[i], sides[i + 1]) {
                if delta(a, b) < 80 {
                    return Repair::Gradient(rgba(a), rgba(b), i == 2);
                }
            }
        }
        Repair::Solid(rgba(
            samples
                .first()
                .copied()
                .or_else(|| sides.iter().flatten().next().map(|s| s.0))
                .unwrap_or([0; 4]),
        ))
    }
}

fn rgba(c: [u8; 4]) -> Rgba {
    let [r, g, b, a] = c.map(|v| v as f64 / 255.0);
    (r, g, b, a)
}
fn delta(a: [u8; 4], b: [u8; 4]) -> u8 {
    a[0].abs_diff(b[0])
        .max(a[1].abs_diff(b[1]))
        .max(a[2].abs_diff(b[2]))
        .max(a[3].abs_diff(b[3]))
}

#[derive(Clone, Copy, Debug)]
struct Edge {
    pos: i32,
    start: i32,
    end: i32,
}
impl Edge {
    fn len(self) -> i32 {
        self.end - self.start
    }
}

// Each edge is a sustained change between two rows or columns. Requiring
// continuity along the edge avoids treating a line of text as a border.
fn edges(image: &ImageSnapshot, vertical: bool, cancel: &gio::Cancellable) -> Vec<Edge> {
    let (across, along) = if vertical {
        (image.width, image.height)
    } else {
        (image.height, image.width)
    };
    let pixel = |a, b| {
        if vertical {
            image.pixel(a, b)
        } else {
            image.pixel(b, a)
        }
    };
    let mut result: Vec<Edge> = Vec::new();
    for pos in 1..across {
        if cancel.is_cancelled() {
            return Vec::new();
        }
        let mut start = 0;
        let mut last = None;
        for k in 0..=along {
            let pair = if k < along {
                Some((pixel(pos - 1, k), pixel(pos, k)))
            } else {
                None
            };
            if let Some((a, b)) = pair {
                if delta(a, b) >= 10 {
                    if let Some((p, q)) = last {
                        if delta(a, p) <= 16 && delta(b, q) <= 16 {
                            last = pair;
                            continue;
                        }
                    }
                }
            }
            if last.is_some() && k - start >= 10 {
                // Bridge short interruptions (a cursor, selection outline or
                // stroke crossing the control) only along long matching runs.
                let edge = Edge { pos, start, end: k };
                let join = result
                    .iter_mut()
                    .rev()
                    .take_while(|e| e.pos == pos && start - e.end <= 160)
                    .find(|e| {
                        if e.len().max(edge.len()) < 80
                            || start - e.end > (e.len().max(edge.len()) / 2).max(56)
                        {
                            return false;
                        }
                        let a = e.start + (e.len() / 2).min(12);
                        let b = edge.start + (edge.len() / 2).min(12);
                        delta(pixel(pos - 1, a), pixel(pos - 1, b)) <= 5
                            && delta(pixel(pos, a), pixel(pos, b)) <= 5
                    });
                if let Some(old) = join {
                    old.end = k;
                } else {
                    result.push(edge);
                }
                if result.len() >= 24_000 {
                    return result;
                }
            }
            start = k;
            last = pair.filter(|&(a, b)| delta(a, b) >= 10);
        }
    }
    result
}

// Pair parallel runs of similar length, then find the two perpendicular
// sides. Rounded corners need not intersect. An image edge can be a side.
fn rectangles(
    horizontal: &[Edge],
    vertical: &[Edge],
    size: (i32, i32),
    transpose: bool,
    found: &mut Vec<Rect>,
    cancel: &gio::Cancellable,
) {
    let (width, height) = size;
    for (i, top) in horizontal.iter().copied().enumerate() {
        if found.len() >= 4096 || cancel.is_cancelled() {
            return;
        }
        if top.len() < 16 {
            continue;
        }
        let mut pairs = 0;
        for &bottom in horizontal.iter().skip(i + 1).take(2048) {
            let h = bottom.pos - top.pos;
            let left = (top.start - bottom.start).abs();
            let right = (top.end - bottom.end).abs();
            if h < 14
                || left.min(right) > 6
                || left.max(right) > (top.len().max(bottom.len()) / 5).clamp(6, 64)
            {
                continue;
            }
            pairs += 1;
            if pairs > 16 {
                break;
            }
            let side = |x: i32, left: bool| {
                let lo = if left { x - 16 } else { x - 4 };
                let hi = if left { x + 4 } else { x + 16 };
                let start = vertical.partition_point(|v| v.pos < lo);
                let line = vertical[start..]
                    .iter()
                    .take_while(|v| v.pos <= hi)
                    .filter(|v| {
                        (v.start - top.pos).abs() <= 16
                            && (v.end - bottom.pos).abs() <= 16
                            && v.len() * 2 >= h
                            && (v.start + v.end - top.pos - bottom.pos).abs() <= 6
                    })
                    .min_by_key(|v| {
                        (v.start - top.pos).abs() + (v.end - bottom.pos).abs() + (v.pos - x).abs()
                    });
                line.map(|v| v.pos).or_else(|| {
                    if left && x <= 2 {
                        Some(0)
                    } else if !left && x >= width - 2 {
                        Some(width)
                    } else {
                        None
                    }
                })
            };
            let Some(l) = side(top.start.min(bottom.start), true) else {
                continue;
            };
            let Some(r) = side(top.end.max(bottom.end), false) else {
                continue;
            };
            // Include antialiasing and the outer edge of thin outlines.
            let (l, r, t, b) = (
                (l - 1).max(0),
                (r + 1).min(width),
                (top.pos - 1).max(0),
                (bottom.pos + 1).min(height),
            );
            let q = if transpose {
                Rect {
                    x: t,
                    y: l,
                    w: b - t,
                    h: r - l,
                }
            } else {
                Rect {
                    x: l,
                    y: t,
                    w: r - l,
                    h: b - t,
                }
            };
            if q.w < 14 || q.h < 14 {
                continue;
            }
            if let Some(old) = found.iter_mut().find(|p| {
                (p.x - q.x).abs() <= 4
                    && (p.y - q.y).abs() <= 4
                    && (p.x + p.w - q.x - q.w).abs() <= 4
                    && (p.y + p.h - q.y - q.h).abs() <= 4
            }) {
                let (x, y) = (old.x.min(q.x), old.y.min(q.y));
                *old = Rect {
                    x,
                    y,
                    w: (old.x + old.w).max(q.x + q.w) - x,
                    h: (old.y + old.h).max(q.y + q.h) - y,
                };
            } else {
                found.push(q);
            }
        }
    }
}

pub(super) fn detect(image: &ImageSnapshot, cancel: &gio::Cancellable) -> Vec<Rect> {
    let h = edges(image, false, cancel);
    let v = edges(image, true, cancel);
    let mut found = Vec::new();
    rectangles(
        &h,
        &v,
        (image.width, image.height),
        false,
        &mut found,
        cancel,
    );
    rectangles(
        &v,
        &h,
        (image.height, image.width),
        true,
        &mut found,
        cancel,
    );
    found.sort_by_key(|r| r.w as i64 * r.h as i64);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::glib;
    #[test]
    fn finds_nested_outline_and_solid_controls_even_when_clicked_on_text() {
        let mut data = vec![24u8; 300 * 160 * 3];
        for y in 10..150 {
            for x in 10..290 {
                let value = if x == 10 || x == 289 || y == 10 || y == 149 {
                    62
                } else if (40..120).contains(&x) && (40..80).contains(&y) {
                    if (75..85).contains(&x) && (55..65).contains(&y) {
                        255
                    } else {
                        170
                    }
                } else {
                    32
                };
                let i = (y * 300 + x) * 3;
                data[i..i + 3].fill(value);
            }
        }
        let image = ImageSnapshot {
            bytes: glib::Bytes::from_owned(data),
            stride: 900,
            width: 300,
            height: 160,
            alpha: false,
        };
        let regions = detect(&image, &gio::Cancellable::new());
        let matches: Vec<_> = regions
            .iter()
            .filter(|r| r.contains(Point { x: 80., y: 60. }))
            .collect();
        assert_eq!(matches.len(), 2, "{regions:?}");
        assert!((matches[0].w - 80).abs() <= 4);
        assert_eq!(
            image.repair(*matches[0]),
            Repair::Solid(rgba([32, 32, 32, 255]))
        );
        let cancel = gio::Cancellable::new();
        cancel.cancel();
        assert!(detect(&image, &cancel).is_empty());
    }

    #[test]
    fn gradient_fill_uses_the_two_uniform_sides() {
        let data: Vec<u8> = (0..64).flat_map(|y| [y; 96 * 3]).collect();
        let image = ImageSnapshot {
            bytes: glib::Bytes::from_owned(data),
            stride: 96 * 3,
            width: 96,
            height: 64,
            alpha: false,
        };
        let rect = Rect {
            x: 8,
            y: 10,
            w: 70,
            h: 32,
        };
        assert_eq!(
            image.repair(rect),
            Repair::Gradient(rgba([8, 8, 8, 255]), rgba([43, 43, 43, 255]), true)
        );
    }
    #[test]
    fn interrupted_button_edges_still_form_one_control() {
        let mut data = vec![30; 600 * 100 * 3];
        for y in 20..75 {
            for x in 30..570 {
                let i = (y * 600 + x) * 3;
                if (x == 30 || x == 569 || y == 20 || y == 74) && !(240..310).contains(&x) {
                    data[i..i + 3].fill(65);
                }
            }
        }
        let image = ImageSnapshot {
            bytes: glib::Bytes::from_owned(data),
            stride: 1800,
            width: 600,
            height: 100,
            alpha: false,
        };
        let regions = detect(&image, &gio::Cancellable::new());
        assert!(regions.iter().any(|r| r.contains(Point { x: 260., y: 45. })
            && (r.w - 540).abs() <= 4
            && (r.h - 55).abs() <= 4));
    }
}
