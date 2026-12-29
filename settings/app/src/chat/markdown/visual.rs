//! Render validated visual answers with native read-only widgets.
use crate::widgets::tr;
use adw::{AccentColor, prelude::*};
use settings_core::ai::visual::{Kind, MAX_PARTS, Visual};
use std::f64::consts::{FRAC_PI_2, TAU};

pub(super) fn widget(view: &Visual) -> gtk::Widget {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["card"])
        .build();
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(14)
        .margin_end(14)
        .margin_top(8)
        .margin_bottom(14)
        .build();
    card.append(&body);
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title = label(&view.title);
    title.add_css_class("heading");
    title.set_hexpand(true);
    header.append(&title);
    let copy = gtk::Button::from_icon_name("edit-copy-symbolic");
    copy.add_css_class("flat");
    copy.set_tooltip_text(Some(&tr("Copy data")));
    let mut text = view.title.clone();
    for (k, v) in &view.rows {
        text.push_str(&format!("\n{k}\t{v}"));
    }
    copy.connect_clicked(move |b| b.clipboard().set_text(&text));
    header.append(&copy);
    body.append(&header);
    match view.kind {
        Kind::Bars => {
            for ((name, value), &fraction) in view.rows.iter().zip(&view.fractions) {
                let item = gtk::Box::new(gtk::Orientation::Vertical, 4);
                item.append(&pair(name, value));
                let bar = gtk::ProgressBar::builder().fraction(fraction).build();
                bar.update_property(&[
                    gtk::accessible::Property::Label(name),
                    gtk::accessible::Property::ValueText(value),
                ]);
                item.append(&bar);
                body.append(&item);
            }
        }
        Kind::Share => {
            body.append(&ring(view.fractions.clone()));
            for (i, (k, v)) in view.rows.iter().enumerate() {
                let row = pair(k, v);
                if !v.ends_with('%') {
                    let share = label(&format!("{:.1}%", view.fractions[i] * 100.));
                    share.add_css_class("dim-label");
                    share.set_width_chars(7);
                    share.set_xalign(1.);
                    row.append(&share);
                }
                let swatch = gtk::DrawingArea::builder()
                    .content_width(12)
                    .content_height(12)
                    .build();
                swatch.set_draw_func(move |_, ctx, w, h| {
                    color(ctx, COLORS[i]);
                    ctx.arc(w as f64 / 2., h as f64 / 2., 5., 0., TAU);
                    let _ = ctx.fill();
                });
                row.prepend(&swatch);
                body.append(&row);
            }
        }
        Kind::Trend => {
            let plot = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let scale = gtk::Box::new(gtk::Orientation::Vertical, 0);
            for (bound, align) in [(1., gtk::Align::Start), (0., gtk::Align::End)] {
                if let Some(i) = view.fractions.iter().position(|v| *v == bound) {
                    let tick = label(&view.rows[i].1);
                    tick.add_css_class("caption");
                    tick.add_css_class("dim-label");
                    tick.set_valign(align);
                    tick.set_vexpand(true);
                    tick.set_wrap(false);
                    tick.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    tick.set_width_chars((view.rows[i].1.chars().count() as i32 + 1).min(10));
                    tick.set_max_width_chars(10);
                    tick.set_tooltip_text(Some(&view.rows[i].1));
                    scale.append(&tick);
                }
            }
            plot.append(&scale);
            plot.append(&trend(view.fractions.clone()));
            body.append(&plot);
            let first = &view.rows[0];
            let last = view.rows.last().unwrap();
            body.append(&pair(
                &format!("{} · {}", first.0, first.1),
                &format!("{} · {}", last.0, last.1),
            ));
            let data = gtk::Box::new(gtk::Orientation::Vertical, 6);
            data.set_margin_top(8);
            for (k, v) in &view.rows {
                data.append(&pair(k, v));
            }
            body.append(
                &gtk::Expander::builder()
                    .label(tr("All values"))
                    .child(&data)
                    .build(),
            );
        }
        Kind::Facts | Kind::Steps => {
            card.remove_css_class("card");
            body.set_margin_start(0);
            body.set_margin_end(0);
            body.set_margin_bottom(4);
            let list = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .show_separators(true)
                .css_classes(["boxed-list"])
                .build();
            for (i, (k, v)) in view.rows.iter().enumerate() {
                if view.kind == Kind::Facts {
                    list.append(
                        &adw::ActionRow::builder()
                            .use_markup(false)
                            .title(k)
                            .subtitle(v)
                            .title_selectable(true)
                            .subtitle_selectable(true)
                            .build(),
                    );
                } else {
                    let number = i + 1;
                    let heading = if k.eq_ignore_ascii_case(&format!("Step {number}")) {
                        format!("{} {number}", tr("Step"))
                    } else {
                        format!("{number}. {k}")
                    };
                    let row = adw::ExpanderRow::builder()
                        .use_markup(false)
                        .title(heading)
                        .build();
                    row.add_row(
                        &adw::ActionRow::builder()
                            .use_markup(false)
                            .title(v)
                            .title_selectable(true)
                            .build(),
                    );
                    row.set_expanded(i == 0);
                    list.append(&row);
                }
            }
            card.append(&list);
        }
    }
    card.upcast()
}

fn label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .xalign(0.)
        .build()
}
fn pair(name: &str, value: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let key = label(name);
    key.set_hexpand(true);
    row.append(&key);
    let amount = label(value);
    amount.set_xalign(1.);
    amount.add_css_class("numeric");
    amount.add_css_class("heading");
    row.append(&amount);
    row
}

const COLORS: [AccentColor; MAX_PARTS] = [
    AccentColor::Blue,
    AccentColor::Orange,
    AccentColor::Teal,
    AccentColor::Purple,
    AccentColor::Yellow,
    AccentColor::Pink,
];

fn color(ctx: &gtk::cairo::Context, accent: AccentColor) {
    let rgba = accent.to_standalone_rgba(adw::StyleManager::default().is_dark());
    ctx.set_source_rgb(rgba.red() as f64, rgba.green() as f64, rgba.blue() as f64);
}
fn ring(parts: Vec<f64>) -> gtk::DrawingArea {
    let plot = gtk::DrawingArea::builder().content_height(120).build();
    plot.set_draw_func(move |_, ctx, w, h| {
        let mut start = -FRAC_PI_2;
        ctx.set_line_width(18.);
        for (i, part) in parts.iter().enumerate() {
            let end = start + TAU * part;
            color(ctx, COLORS[i]);
            ctx.arc(w as f64 / 2., h as f64 / 2., 48., start, end);
            let _ = ctx.stroke();
            start = end;
        }
    });
    plot
}
fn trend(values: Vec<f64>) -> gtk::DrawingArea {
    let plot = gtk::DrawingArea::builder()
        .hexpand(true)
        .content_height(112)
        .build();
    plot.set_draw_func(move |_, ctx, w, h| {
        let point = |i: usize, y: f64| {
            (
                6. + (w as f64 - 12.) * i as f64 / (values.len() - 1) as f64,
                6. + (h as f64 - 12.) * (1. - y),
            )
        };
        let style = adw::StyleManager::default();
        let accent = style.accent_color();
        let c = accent.to_standalone_rgba(style.is_dark());
        ctx.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 0.18);
        ctx.set_line_width(1.);
        for level in [0., 0.5, 1.] {
            let (x, y) = point(0, level);
            ctx.move_to(x, y);
            ctx.line_to(w as f64 - x, y);
        }
        let _ = ctx.stroke();
        color(ctx, accent);
        ctx.set_line_width(2.5);
        ctx.set_line_join(gtk::cairo::LineJoin::Round);
        for (i, &v) in values.iter().enumerate() {
            let (x, y) = point(i, v);
            ctx.line_to(x, y);
        }
        let _ = ctx.stroke();
        for (i, &v) in values.iter().enumerate() {
            let (x, y) = point(i, v);
            ctx.arc(x, y, 4., 0., TAU);
            let _ = ctx.fill();
        }
    });
    plot
}
