use gtk::prelude::*;
use settings_core::theme::{Color, Palette, Surface as Layer};
// Keep previews independent of the current application stylesheet.
pub fn draw(c: &gtk::cairo::Context, w: i32, h: i32, p: Palette) {
    let (w, h) = (w as f64, h as f64);
    let rect = |x: f64, y: f64, width: f64, height: f64, r: f64, color: Color, a: f64| {
        let [red, g, b] = color.rgb();
        c.set_source_rgba(red, g, b, a);
        let q = std::f64::consts::FRAC_PI_2;
        c.new_sub_path();
        for (i, (cx, cy)) in [
            (x + width - r, y + r),
            (x + width - r, y + height - r),
            (x + r, y + height - r),
            (x + r, y + r),
        ]
        .into_iter()
        .enumerate()
        {
            c.arc(cx, cy, r, (i as f64 - 1.) * q, i as f64 * q);
        }
        c.close_path();
        let _ = c.fill();
    };
    rect(0., 0., w, h, 8., p.accent, 1.);
    rect(0., 0., w, h, 8., p.window, p.opacity(Layer::Window));
    rect(
        4.,
        4.,
        w - 8.,
        h * 0.19,
        4.,
        p.header,
        p.opacity(Layer::Header),
    );
    rect(w - 15., h * 0.095 + 1., 6., 6., 3., p.text, 0.5);
    // Give the preview a contrasting backdrop to show how much comes through.
    rect(4., h * 0.27, w * 0.28, h * 0.73 - 4., 4., p.accent, 0.55);
    rect(
        4.,
        h * 0.27,
        w * 0.28,
        h * 0.73 - 4.,
        4.,
        p.sidebar,
        p.sidebar_opacity(),
    );
    rect(7., h * 0.38, w * 0.28 - 6., h * 0.14, 3., p.accent, 0.55);
    rect(
        w * 0.34,
        h * 0.27,
        w * 0.66 - 4.,
        h * 0.73 - 4.,
        4.,
        p.view,
        p.opacity(Layer::Content),
    );
    rect(
        w * 0.39,
        h * 0.36,
        w * 0.51,
        h * 0.2,
        3.,
        p.card,
        p.opacity(Layer::Card),
    );
    rect(w * 0.42, h * 0.43, w * 0.27, 3., 1.5, p.text, 0.75);
    rect(
        w * 0.63,
        h * 0.66,
        w * 0.27,
        h * 0.17,
        4.,
        p.accent,
        p.opacity(Layer::Control),
    );
}
pub fn sample() -> gtk::DrawingArea {
    gtk::DrawingArea::builder()
        .content_width(108)
        .content_height(72)
        .hexpand(true)
        .build()
}
pub fn preview(area: &gtk::DrawingArea, p: Palette) {
    area.set_draw_func(move |_, c, w, h| draw(c, w, h, p))
}

pub fn card(name: &str) -> (gtk::ToggleButton, gtk::DrawingArea) {
    let col = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let area = sample();
    col.append(&area);
    col.append(
        &gtk::Label::builder()
            .label(name)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(14)
            .build(),
    );
    let b = gtk::ToggleButton::builder()
        .child(&col)
        .tooltip_text(name)
        .css_classes(["theme-tile", "flat"])
        .build();
    b.update_property(&[gtk::accessible::Property::Label(name)]);
    (b, area)
}

pub fn grid() -> gtk::FlowBox {
    gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(4)
        .column_spacing(4)
        .row_spacing(4)
        .build()
}

pub fn layout_preview(
    area: &gtk::DrawingArea,
    p: Palette,
    layout: settings_core::desktop::Layout,
    positions: settings_core::desktop::Positions,
) {
    use settings_core::desktop::{Edge, Layout};
    area.set_draw_func(move |_, c, w, h| {
        let w = w as f64;
        let h = h as f64;
        let rect = |x: f64, y: f64, width: f64, height: f64, color: Color, a: f64| {
            let [r, g, b] = color.rgb();
            c.set_source_rgba(r, g, b, a);
            c.rectangle(x, y, width, height);
            let _ = c.fill();
        };
        rect(0., 0., w, h, p.accent, 0.38);
        rect(w * 0.24, h * 0.23, w * 0.55, h * 0.52, p.view, 1.);
        rect(w * 0.24, h * 0.23, w * 0.55, 7., p.header, 1.);
        rect(
            w * 0.24,
            h * 0.23 + 7.,
            w * 0.15,
            h * 0.52 - 7.,
            p.sidebar,
            1.,
        );
        rect(w * 0.43, h * 0.49, w * 0.29, 3., p.text, 0.42);
        rect(w * 0.43, h * 0.59, w * 0.19, 3., p.accent, 1.);
        let edge = layout.edge(positions);
        let bar = |side: Edge, dock: bool| {
            let vertical = side.vertical();
            let offset = if vertical && dock { 8. } else { 0. };
            let length = if vertical { h - offset } else { w };
            let x = if side == Edge::Right { w - 9. } else { 0. };
            let y = if side == Edge::Bottom { h - 9. } else { offset };
            let paint = |u: f64, v: f64, a: f64, b: f64, color, alpha| {
                if vertical {
                    rect(x + v, y + u, b, a, color, alpha)
                } else {
                    rect(x + u, y + v, a, b, color, alpha)
                }
            };
            let pad = if dock && layout == Layout::Gate {
                (length - 42.) / 2.
            } else {
                0.
            };
            paint(pad, 0., length - 2. * pad, 9., p.window, 1.);
            if !dock {
                for n in 0..4 {
                    paint(length - 5. - n as f64 * 4., 3., 2., 3., p.text, 0.8);
                }
            }
            if layout.split() && !dock {
                paint(3., 3., 10., 3., p.text, 0.8);
                if layout.global_menu(positions) {
                    let x = if layout == Layout::Gate { 34. } else { 16. };
                    for n in 0..3 {
                        paint(x + n as f64 * 8., 3., 6., 3., p.text, 0.65);
                    }
                }
                if layout == Layout::Gate {
                    paint(16., 3., 15., 3., p.text, 0.6);
                    paint(length - 30., 3., 10., 3., p.text, 0.7);
                } else {
                    paint(length / 2. - 5., 3., 10., 3., p.text, 0.6);
                }
            } else {
                let start = if matches!(layout, Layout::Eleven | Layout::Gate) {
                    length / 2. - 18.
                } else {
                    3.
                };
                if dock {
                    let end = if layout == Layout::Gate {
                        start + 33.
                    } else {
                        length - 7.
                    };
                    for u in [0., 3.] {
                        for v in [2., 5.] {
                            paint(end + u, v, 2., 2., p.text, 1.);
                        }
                    }
                }
                for n in 0..if dock { 4 } else { 5 } {
                    paint(
                        start + n as f64 * 8.,
                        2.,
                        5.,
                        5.,
                        if n % 2 == 0 { p.accent } else { p.text },
                        0.95,
                    );
                }
            }
        };
        bar(if layout.split() { Edge::Top } else { edge }, false);
        if layout.dock() {
            bar(edge, true);
        }
    });
}
