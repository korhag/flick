//! Coordinate calculations for fitting, zooming, and panning images.
#[derive(Clone, Copy, Debug)]
pub struct Transform {
    pub scale: f64,
    pub x: f64,
    pub y: f64,
}

impl Transform {
    pub fn new(view: (f64, f64), image: (f64, f64), zoom: f64, pan: (f64, f64)) -> Self {
        let scale = (view.0 / image.0).min(view.1 / image.1).max(0.00001) * zoom;
        Self {
            scale,
            x: (view.0 - image.0 * scale) / 2.0 + pan.0,
            y: (view.1 - image.1 * scale) / 2.0 + pan.1,
        }
    }
    pub fn image_point(self, point: (f64, f64)) -> (f64, f64) {
        (
            (point.0 - self.x) / self.scale,
            (point.1 - self.y) / self.scale,
        )
    }
    pub fn widget_point(self, point: (f64, f64)) -> (f64, f64) {
        (self.x + point.0 * self.scale, self.y + point.1 * self.scale)
    }
}

pub fn pan_for_zoom(
    view: (f64, f64),
    image: (f64, f64),
    old_zoom: f64,
    pan: (f64, f64),
    new_zoom: f64,
    pointer: (f64, f64),
) -> (f64, f64) {
    let image_point = Transform::new(view, image, old_zoom, pan).image_point(pointer);
    let new_point = Transform::new(view, image, new_zoom, (0.0, 0.0)).widget_point(image_point);
    (pointer.0 - new_point.0, pointer.1 - new_point.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zoom_keeps_point_under_pointer_for_wide_and_tall_images() {
        for image in [(1200.0, 500.0), (400.0, 1100.0)] {
            let view = (800.0, 600.0);
            let pointer = (177.0, 394.0);
            let pan = (32.0, -17.0);
            let before = Transform::new(view, image, 1.8, pan).image_point(pointer);
            let new_pan = pan_for_zoom(view, image, 1.8, pan, 3.0, pointer);
            let after = Transform::new(view, image, 3.0, new_pan).image_point(pointer);
            assert!((before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9);
        }
    }
}
