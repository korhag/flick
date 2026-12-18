//! Theme-colored vector icons keep tool buttons independent of the OS icon set.
use super::*;
use gtk::accessible::Property;

pub(super) fn button(tool: Tool, caption: &str, key: char) -> (gtk::ToggleButton, gtk::Label) {
    let icon = gtk::DrawingArea::builder()
        .content_width(20)
        .content_height(20)
        .valign(gtk::Align::Center)
        .build();
    icon.set_draw_func(move |area, cr, w, h| {
        let color = area.color();
        cr.set_source_rgba(
            color.red() as f64,
            color.green() as f64,
            color.blue() as f64,
            color.alpha() as f64,
        );
        cr.translate((w - 20) as f64 / 2., (h - 20) as f64 / 2.);
        cr.set_line_width(1.65);
        cr.set_line_join(cairo::LineJoin::Round);
        cr.set_line_cap(cairo::LineCap::Round);
        let path = |coords: &[(f64, f64)]| {
            cr.move_to(coords[0].0, coords[0].1);
            for &(x, y) in &coords[1..] {
                cr.line_to(x, y);
            }
        };
        match tool {
            Tool::Select => path(&[
                (3., 2.),
                (16., 10.),
                (10., 11.),
                (13., 17.),
                (10., 18.),
                (7., 12.),
                (3., 16.),
                (3., 2.),
            ]),
            Tool::Move => {
                cr.set_dash(&[2., 3.], 0.);
                cr.rectangle(1.5, 1.5, 12., 11.);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.);
                cr.rectangle(7., 7., 11., 10.);
            }
            Tool::Pen => {
                path(&[
                    (2., 17.),
                    (4., 12.),
                    (14., 2.),
                    (18., 6.),
                    (8., 16.),
                    (2., 17.),
                ]);
                path(&[(11., 5.), (15., 9.)]);
            }
            Tool::Arrow => {
                cr.move_to(2., 16.);
                cr.curve_to(5., 6., 10., 5., 17., 5.);
                path(&[(13., 1.5), (18., 5.), (14., 10.)]);
            }
            Tool::Line => path(&[(3., 17.), (17., 3.)]),
            Tool::Rectangle => cr.rectangle(2., 4., 16., 12.),
            Tool::Ellipse => {
                cr.translate(10., 10.);
                cr.scale(1., 0.76);
                cr.arc(0., 0., 8., 0., std::f64::consts::TAU);
            }
            Tool::Text => {
                path(&[(3., 6.), (3., 3.), (17., 3.), (17., 6.)]);
                path(&[(10., 3.), (10., 17.)]);
                path(&[(7., 17.), (13., 17.)]);
            }
            Tool::Eyedropper => {
                path(&[
                    (2., 18.),
                    (4., 12.),
                    (11., 5.),
                    (15., 9.),
                    (8., 16.),
                    (2., 18.),
                ]);
                path(&[(9., 4.), (16., 11.)]);
                path(&[(12., 6.), (16., 2.), (18., 4.), (14., 8.)]);
            }
        }
        let _ = cr.stroke();
    });
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    row.append(&icon);
    let label = gtk::Label::new(Some(caption));
    row.append(&label);
    let button = gtk::ToggleButton::builder()
        .child(&row)
        .focus_on_click(false)
        .build();
    button.update_property(&[Property::Label(caption)]);
    button.set_tooltip_text(Some(&format!("{caption}  ({})", key.to_ascii_uppercase())));
    button.add_css_class("flick-tool");
    (button, label)
}
