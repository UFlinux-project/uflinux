use super::*;
use std::cell::{Cell, RefCell};

fn scale_choices(supported: Option<&[f64]>, current: f64) -> (Vec<f64>, usize) {
    if let Some(values) = supported {
        // Keep the advertised doubles intact, including non-terminating ratios.
        let selected = settings_core::layout::nearest_scale(values, current);
        return match selected {
            Some(i) => (values.to_vec(), i),
            None => (vec![current], 0),
        };
    }
    // Older services and wlroots do not publish scale capabilities.
    let mut scales = (2..=16).map(|step| step as f64 / 4.).collect::<Vec<_>>();
    let selected = scales
        .binary_search_by(|scale| scale.total_cmp(&current))
        .unwrap_or_else(|index| {
            scales.insert(index, current);
            index
        });
    (scales, selected)
}

fn scale_label(scale: f64) -> String {
    let percent = format!("{:.2}", scale * 100.);
    format!("{}%", percent.trim_end_matches('0').trim_end_matches('.'))
}

struct ScaleSlider {
    widget: gtk::Scale,
    modes: Vec<ModeScales>,
    changed: Rc<dyn Fn(f64)>,
}

impl ScaleSlider {
    fn new(output: &Output, changed: impl Fn(f64) + 'static) -> Rc<Self> {
        let scale = gtk::Scale::new(gtk::Orientation::Horizontal, None::<&gtk::Adjustment>);
        scale.set_hexpand(true);
        scale.set_width_request(180);
        scale.set_valign(gtk::Align::Center);
        scale.set_draw_value(true);
        scale.set_value_pos(gtk::PositionType::Right);
        scale.set_digits(0);
        scale.set_round_digits(0);
        Rc::new(Self {
            widget: scale,
            modes: output.mode_scales.clone(),
            changed: Rc::new(changed),
        })
    }

    fn set_mode(&self, index: u32, config: &mut OutputConfig) {
        let supported = self
            .modes
            .get(index as usize)
            .map(|mode| mode.choices(&mut config.adaptive_sync));
        let (values, selected) = scale_choices(supported, config.scale);
        config.scale = values[selected];
        let scale = &self.widget;
        // Replace the adjustment and its callback together. A mode change
        // must never interpret an old slider index using the new stops.
        let adjustment =
            gtk::Adjustment::new(selected as f64, 0., (values.len() - 1) as f64, 1., 1., 0.);
        scale.clear_marks();
        scale.set_adjustment(&adjustment);
        scale.set_sensitive(values.len() > 1);
        for index in 0..values.len() {
            scale.add_mark(index as f64, gtk::PositionType::Bottom, None);
        }
        let labels = values.iter().copied().map(scale_label).collect::<Vec<_>>();
        scale.update_property(&[gtk::accessible::Property::ValueText(&labels[selected])]);
        scale.set_format_value_func(move |_, index| {
            labels
                .get(index.round() as usize)
                .cloned()
                .unwrap_or_default()
        });
        let target = scale.downgrade();
        let changed = self.changed.clone();
        adjustment.connect_value_changed(move |adjustment| {
            let Some(scale) = target.upgrade() else {
                return;
            };
            let value = values[adjustment.value().round() as usize];
            scale.update_property(&[gtk::accessible::Property::ValueText(&scale_label(value))]);
            changed(value);
        });
    }

    fn can_toggle_vrr(&self, index: u32) -> bool {
        self.modes
            .get(index as usize)
            .is_none_or(|m| !m.fixed.is_empty() && !m.variable.is_empty())
    }
}

fn update_vrr(
    #[cfg(uflinux_adwaita)] toggle: &adw::SwitchRow,
    #[cfg(not(uflinux_adwaita))] toggle: &gtk::Switch,
    adjustable: bool,
    active: bool,
) {
    toggle.set_sensitive(adjustable);
    toggle.set_active(active);
    #[cfg(uflinux_adwaita)]
    toggle.set_subtitle(&if adjustable {
        Default::default()
    } else {
        tr("This resolution and refresh rate allow only one refresh mode.")
    });
}

fn extent(c: &OutputConfig) -> (f64, f64) {
    let (w, h) = c.mode.as_ref().map_or((1024., 768.), |m| {
        (m.width as f64 / c.scale, m.height as f64 / c.scale)
    });
    if c.transform % 2 == 1 { (h, w) } else { (w, h) }
}

// Threshold is in preview pixels, independent of resolution.
fn snap(position: f64, size: f64, others: impl Iterator<Item = (f64, f64)>, factor: f64) -> i32 {
    let mut best = 8. / factor;
    let mut result = position;
    for (start, span) in others {
        for candidate in [
            start - size,
            start,
            start + (span - size) * 0.5,
            start + span - size,
            start + span,
        ] {
            let d = (candidate - position).abs();
            if d < best {
                best = d;
                result = candidate;
            }
        }
    }
    result.round().clamp(-32768., 32768.) as i32
}

pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    let arrangement = column();
    parent.append(&arrangement);
    let draft = Rc::new(RefCell::new(Vec::<OutputConfig>::new()));
    let dirty = gtk::ActionBar::new();
    dirty.set_revealed(false);
    let monitors = adw::ViewStack::builder().enable_transitions(false).build();
    monitors.set_widget_name("monitors");
    let switcher = flyout::scrolling_tabs(&flyout::inline_switcher(&monitors));
    type PositionControls = std::collections::BTreeMap<
        String,
        (
            glib::WeakRef<gtk::SpinButton>,
            glib::WeakRef<gtk::SpinButton>,
        ),
    >;
    let positions = Rc::new(RefCell::new(PositionControls::new()));
    let syncing = Rc::new(Cell::new(false));
    let canvas = gtk::DrawingArea::builder()
        .content_height(216)
        .hexpand(true)
        .build();
    let preview = gtk::Frame::builder().child(&canvas).build();
    preview.update_property(&[gtk::accessible::Property::Label(&crate::widgets::tr(
        "Display layout",
    ))]);
    preview.set_widget_name("Display layout");
    preview.add_css_class("preview");
    arrangement.append(&preview);
    arrangement.append(&switcher);
    let selected = monitors.downgrade();
    let target = canvas.downgrade();
    monitors.connect_visible_child_name_notify(move |_| {
        if let Some(view) = target.upgrade() {
            view.queue_draw();
        }
    });
    let rectangles = Rc::new(RefCell::new(Vec::<(String, f64, f64, f64, f64, f64)>::new()));
    let boxes = rectangles.clone();
    let configurations = draft.clone();
    canvas.set_draw_func(move |widget, cr, width, height| {
        let configs = configurations.borrow();
        let enabled = configs.iter().filter(|c| c.enabled).collect::<Vec<_>>();
        boxes.borrow_mut().clear();
        if enabled.is_empty() {
            return;
        }
        let current = selected.upgrade().and_then(|m| m.visible_child_name());
        #[cfg(uflinux_adwaita)]
        let accent = crate::app::accent();
        #[cfg(not(uflinux_adwaita))]
        let accent = widget.color();
        let left = enabled
            .iter()
            .map(|c| c.x as f64)
            .fold(f64::INFINITY, f64::min);
        let top = enabled
            .iter()
            .map(|c| c.y as f64)
            .fold(f64::INFINITY, f64::min);
        let right = enabled
            .iter()
            .map(|c| c.x as f64 + extent(c).0)
            .fold(f64::NEG_INFINITY, f64::max);
        let bottom = enabled
            .iter()
            .map(|c| c.y as f64 + extent(c).1)
            .fold(f64::NEG_INFINITY, f64::max);
        let scale = ((width as f64 - 24.) / (right - left).max(1.))
            .min((height as f64 - 24.) / (bottom - top).max(1.));
        for c in enabled {
            let (w, h) = extent(c);
            let x = (width as f64 - (right - left) * scale) / 2. + (c.x as f64 - left) * scale;
            let y = (height as f64 - (bottom - top) * scale) / 2. + (c.y as f64 - top) * scale;
            let active = current.as_deref() == Some(c.name.as_str());
            let fg = widget.color();
            let color = if active { accent } else { fg };
            let (r, g, b) = (
                color.red() as f64,
                color.green() as f64,
                color.blue() as f64,
            );
            let (pw, ph) = (w * scale, h * scale);
            let _ = cr.save();
            cr.rectangle(x + 2., y + 2., (pw - 4.).max(1.), (ph - 4.).max(1.));
            cr.set_source_rgba(r, g, b, if active { 0.24 } else { 0.06 });
            let _ = cr.fill_preserve();
            cr.set_source_rgba(r, g, b, if active { 1. } else { 0.45 });
            cr.set_line_width(if active { 3. } else { 1.5 });
            let _ = cr.stroke_preserve();
            cr.clip();
            cr.set_source_rgb(fg.red() as f64, fg.green() as f64, fg.blue() as f64);
            let index = configs
                .iter()
                .position(|o| o.name == c.name)
                .unwrap_or_default()
                + 1;
            let layout = widget.create_pango_layout(None);
            layout.set_width(((pw - 8.).max(1.) * gtk::pango::SCALE as f64) as i32);
            layout.set_ellipsize(gtk::pango::EllipsizeMode::End);
            layout.set_alignment(gtk::pango::Alignment::Center);
            layout.set_markup(&format!(
                "<span size='xx-large' weight='semibold'>{index}</span>\n{}",
                glib::markup_escape_text(&c.name)
            ));
            let snapshot = gtk::Snapshot::new();
            snapshot.append_layout(&layout, &fg);
            if let Some(node) = snapshot.to_node() {
                cr.translate(x + 4., y + (ph - layout.pixel_size().1 as f64) / 2.);
                node.draw(cr);
            }
            let _ = cr.restore();
            boxes
                .borrow_mut()
                .push((c.name.clone(), x, y, w * scale, h * scale, scale));
        }
    });
    let drag = gtk::GestureDrag::new();
    let picked = Rc::new(RefCell::new(None::<(String, i32, i32, f64)>));
    let active = picked.clone();
    let boxes = rectangles.clone();
    let configs = draft.clone();
    let selection = monitors.downgrade();
    drag.connect_drag_begin(move |_, x, y| {
        active.replace(None);
        let selected = boxes
            .borrow()
            .iter()
            .find(|(_, rx, ry, w, h, _)| x >= *rx && x <= rx + w && y >= *ry && y <= ry + h)
            .cloned();
        if let Some((name, _, _, _, _, factor)) = selected {
            if let Some(c) = configs.borrow().iter().find(|c| c.name == name) {
                if let Some(stack) = selection.upgrade() {
                    stack.set_visible_child_name(&name);
                }
                active.replace(Some((name, c.x, c.y, factor)));
            }
        }
    });
    let active = picked.clone();
    let configs = draft.clone();
    let changed = dirty.clone();
    let target = canvas.downgrade();
    let fields = positions.clone();
    let guard = syncing.clone();
    drag.connect_drag_update(move |_, dx, dy| {
        if let Some((name, x, y, factor)) = &*active.borrow() {
            let updated = {
                let mut draft = configs.borrow_mut();
                let index = draft.iter().position(|c| &c.name == name);
                index.map(|i| {
                    let (w, h) = extent(&draft[i]);
                    let others = draft.iter().filter(|o| o.enabled && &o.name != name);
                    let left = snap(
                        *x as f64 + dx / factor,
                        w,
                        others.clone().map(|o| (o.x as f64, extent(o).0)),
                        *factor,
                    );
                    let top = snap(
                        *y as f64 + dy / factor,
                        h,
                        others.map(|o| (o.y as f64, extent(o).1)),
                        *factor,
                    );
                    let c = &mut draft[i];
                    if (left, top) != (c.x, c.y) {
                        changed.set_revealed(true);
                    }
                    c.x = left;
                    c.y = top;
                    (c.x, c.y)
                })
            };
            if let (Some((x, y)), Some((horizontal, vertical))) =
                (updated, fields.borrow().get(name))
            {
                guard.set(true);
                if let Some(control) = horizontal.upgrade() {
                    control.set_value(x as f64);
                }
                if let Some(control) = vertical.upgrade() {
                    control.set_value(y as f64);
                }
                guard.set(false);
            }
            if let Some(canvas) = target.upgrade() {
                canvas.queue_draw();
            }
        }
    });
    canvas.add_controller(drag);
    let group = column();
    parent.append(&group);
    group.append(&monitors);
    let target = monitors.downgrade();
    let weak = Rc::downgrade(app);
    let configurations = draft.clone();
    let changed = dirty.clone();
    let drawing = canvas.downgrade();
    let signature = RefCell::new(None::<(bool, Vec<Output>)>);
    let pending = Cell::new(false);
    let controls = positions.clone();
    let controls_sync = syncing.clone();
    app.bind_for(Surface::Full, &group, move |s| {
        let settled = pending.replace(s.displays.pending.is_some()) && s.displays.pending.is_none();
        if settled {
            changed.set_revealed(false);
        }
        // Preserve edits across unrelated publishes. Compare the output
        // descriptions directly instead of formatting every mode per signal.
        let outputs = &s.displays.outputs;
        if !settled
            && signature.borrow().as_ref().is_some_and(|(available, old)| {
                *available == s.displays.available
                    && outputs.len() == old.len()
                    && old.iter().zip(outputs).all(|(a, b)| {
                        a.name == b.name
                            && a.modes == b.modes
                            && a.mode_scales == b.mode_scales
                            && a.make == b.make
                            && a.model == b.model
                            && a.adaptive_sync_control == b.adaptive_sync_control
                            && a.hdr_control == b.hdr_control
                            && a.six_bpc_control == b.six_bpc_control
                            && (changed.is_revealed()
                                || (a.enabled == b.enabled
                                    && a.current == b.current
                                    && a.x == b.x
                                    && a.y == b.y
                                    && a.transform == b.transform
                                    && a.scale == b.scale
                                    && a.hdr == b.hdr
                                    && a.six_bpc == b.six_bpc
                                    && a.adaptive_sync == b.adaptive_sync))
                    })
            })
        {
            return;
        }
        signature.replace(Some((s.displays.available, outputs.clone())));
        if let Some(canvas) = drawing.upgrade() {
            canvas.queue_draw();
        }
        let (Some(_app), Some(group)) = (weak.upgrade(), target.upgrade()) else {
            return;
        };
        let selected = group.visible_child_name();
        while let Some(w) = group.first_child() {
            group.remove(&w);
        }
        switcher.set_visible(s.displays.available && outputs.len() > 1);
        controls.borrow_mut().clear();
        if !s.displays.available {
            group.add(&empty("Display configuration unavailable"));
            return;
        }
        configurations.replace(s.displays.outputs.iter().map(Output::config).collect());
        changed.set_revealed(false);
        for (index, output) in s.displays.outputs.iter().enumerate() {
            let title = format!(
                "{} · {} {} {}",
                index + 1,
                output.name,
                output.make,
                output.model
            );
            let form = group_box(title.trim());
            let enabled = gtk::CheckButton::new();
            enabled.set_active(output.enabled);
            form.append(&row("Enabled", &enabled));
            let modes = output
                .modes
                .iter()
                .map(|m| {
                    if m.refresh == 0 {
                        return format!("{} × {}", m.width, m.height);
                    }
                    format!(
                        "{} × {} · {} Hz{}",
                        m.width,
                        m.height,
                        m.refresh as f64 / 1000.,
                        if m.preferred { " ★" } else { "" }
                    )
                })
                .collect::<Vec<_>>();
            let strings = modes.iter().map(String::as_str).collect::<Vec<_>>();
            // ComboRow does not emit a change when its initial row stays
            // selected. Seed the draft even for a currently disabled output.
            let initial = settings_core::layout::mode_index(output, output.current.as_ref());
            enabled.set_sensitive(initial.is_some());
            configurations.borrow_mut()[index].mode = initial.map(|i| output.modes[i].clone());
            let mode = combo_row(
                &form,
                "Resolution and refresh rate",
                &strings,
                initial.unwrap_or(0) as u32,
            );
            let name = output.name.clone();
            let state = configurations.clone();
            let dirty = changed.clone();
            let draw = drawing.clone();
            let scale = ScaleSlider::new(output, move |value| {
                if let Some(c) = state.borrow_mut().iter_mut().find(|c| c.name == name) {
                    c.scale = value;
                    dirty.set_revealed(true);
                }
                if let Some(draw) = draw.upgrade() {
                    draw.queue_draw();
                }
            });
            scale.set_mode(mode.selected(), &mut configurations.borrow_mut()[index]);
            form.append(&row("Scale", &scale.widget));
            let rotation = choose(
                &form,
                "Orientation",
                &[
                    ("0", flyout::mark("Normal")),
                    ("1", flyout::mark("90°")),
                    ("2", flyout::mark("180°")),
                    ("3", flyout::mark("270°")),
                    ("4", flyout::mark("Flipped")),
                    ("5", flyout::mark("Flipped 90°")),
                    ("6", flyout::mark("Flipped 180°")),
                    ("7", flyout::mark("Flipped 270°")),
                ],
                &output.transform.to_string(),
            );
            let mut color_modes = Vec::new();
            let mut vrr = None;
            for (supported, active, label, unavailable, set) in [
                (
                    output.adaptive_sync_control,
                    output.adaptive_sync,
                    flyout::mark("Variable refresh rate"),
                    None,
                    (|c: &mut OutputConfig, value| c.adaptive_sync = value)
                        as fn(&mut OutputConfig, bool),
                ),
                (
                    output.hdr_control,
                    output.hdr,
                    flyout::mark("High dynamic range (HDR)"),
                    Some(if output.name.starts_with("DP-") {
                        flyout::mark("No HDR mode is available. If DisplayPort MST is enabled, try SST.")
                    } else {
                        flyout::mark("No HDR mode is available on this connection.")
                    }),
                    |c, value| c.hdr = value,
                ),
                (
                    output.six_bpc_control,
                    output.six_bpc,
                    flyout::mark("6-bit color (SDR only)"),
                    None,
                    |c, value| c.six_bpc = value,
                ),
            ] {
                if !supported {
                    if let Some(reason) = unavailable {
                        form.append(&adw::ActionRow::builder()
                            .title(tr(label))
                            .subtitle(tr(reason))
                            .build());
                    }
                    continue;
                }
                #[cfg(uflinux_adwaita)]
                let toggle = {
                    let switch = adw::SwitchRow::builder()
                        .title(tr(label))
                        .active(active)
                        .build();
                    if label.starts_with("6-bit") {
                        switch.set_subtitle(&tr("Reduce color precision to allow higher resolutions or refresh rates on some displays."));
                    }
                    form.append(&switch);
                    switch
                };
                #[cfg(not(uflinux_adwaita))]
                let toggle = {
                    let switch = gtk::Switch::builder()
                        .active(active)
                        .valign(gtk::Align::Center)
                        .build();
                    form.append(&row(label, &switch));
                    switch
                };
                if label == "Variable refresh rate" {
                    update_vrr(&toggle, scale.can_toggle_vrr(mode.selected()), configurations.borrow()[index].adaptive_sync);
                    vrr = Some(toggle.downgrade());
                } else {
                    color_modes.push(toggle.clone());
                }
                let mode = mode.downgrade();
                let scale = scale.clone();
                let draw = drawing.clone();
                let name = output.name.clone();
                let state = configurations.clone();
                let dirty = changed.clone();
                toggle.connect_active_notify(move |switch| {
                    if let Some(c) = state.borrow_mut().iter_mut().find(|c| c.name == name) {
                        let was_variable = c.adaptive_sync;
                        set(c, switch.is_active());
                        if c.adaptive_sync != was_variable && let Some(mode) = mode.upgrade() {
                            scale.set_mode(mode.selected(), c);
                            if let Some(draw) = draw.upgrade() {
                                draw.queue_draw();
                            }
                        }
                        dirty.set_revealed(true);
                    }
                });
            }
            if let [hdr, reduced] = color_modes.as_slice() {
                for (active, other) in [(hdr, reduced), (reduced, hdr)] {
                    other.set_sensitive(!active.is_active());
                    let weak = other.downgrade();
                    active.connect_active_notify(move |s| {
                        if let Some(other) = weak.upgrade() {
                            other.set_sensitive(!s.is_active());
                        }
                    });
                }
            }
            #[cfg(uflinux_adwaita)]
            let position = {
                let expander = adw::ExpanderRow::builder().title(tr("Position")).build();
                form.append(&expander);
                expander
            };
            #[cfg(not(uflinux_adwaita))]
            let position = {
                let fields = column();
                let expander = gtk::Expander::builder()
                    .label(tr("Position"))
                    .child(&fields)
                    .build();
                form.append(&expander);
                fields
            };
            let x = gtk::SpinButton::with_range(-32768., 32768., 10.);
            x.set_value(output.x as f64);
            let y = gtk::SpinButton::with_range(-32768., 32768., 10.);
            y.set_value(output.y as f64);
            position.append(&row("Horizontal position", &x));
            position.append(&row("Vertical position", &y));
            x.update_property(&[gtk::accessible::Property::Label(&format!(
                "{} · {}",
                tr("Horizontal position"),
                output.name
            ))]);
            y.update_property(&[gtk::accessible::Property::Label(&format!(
                "{} · {}",
                tr("Vertical position"),
                output.name
            ))]);
            controls
                .borrow_mut()
                .insert(output.name.clone(), (x.downgrade(), y.downgrade()));
            let name = output.name.clone();
            let state = configurations.clone();
            let dirty = changed.clone();
            let draw = drawing.clone();
            enabled.connect_toggled(move |b| {
                if let Some(c) = state.borrow_mut().iter_mut().find(|c| c.name == name) {
                    c.enabled = b.is_active();
                    dirty.set_revealed(true);
                }
                if let Some(draw) = draw.upgrade() {
                    draw.queue_draw();
                }
            });
            let name = output.name.clone();
            let state = configurations.clone();
            let dirty = changed.clone();
            let available = output.modes.clone();
            let draw = drawing.clone();
            mode.connect_selected_notify(move |d| {
                let Some(m) = available.get(d.selected() as usize) else { return };
                let variable = {
                    let mut configs = state.borrow_mut();
                    let Some(c) = configs.iter_mut().find(|c| c.name == name) else { return };
                    c.mode = Some(m.clone());
                    scale.set_mode(d.selected(), c);
                    c.adaptive_sync
                };
                if let Some(toggle) = vrr.as_ref().and_then(|weak| weak.upgrade()) {
                    update_vrr(&toggle, scale.can_toggle_vrr(d.selected()), variable);
                }
                dirty.set_revealed(true);
                if let Some(draw) = draw.upgrade() {
                    draw.queue_draw();
                }
            });
            let name = output.name.clone();
            let state = configurations.clone();
            let dirty = changed.clone();
            let draw = drawing.clone();
            rotation.connect_selected_notify(move |b| {
                if let Some(c) = state.borrow_mut().iter_mut().find(|c| c.name == name) {
                    c.transform = b.selected();
                    dirty.set_revealed(true);
                }
                if let Some(draw) = draw.upgrade() {
                    draw.queue_draw();
                }
            });
            for (control, horizontal) in [(x, true), (y, false)] {
                let name = output.name.clone();
                let state = configurations.clone();
                let dirty = changed.clone();
                let draw = drawing.clone();
                let guard = controls_sync.clone();
                control.connect_value_changed(move |b| {
                    if guard.get() {
                        return;
                    }
                    if let Some(c) = state.borrow_mut().iter_mut().find(|c| c.name == name) {
                        if horizontal {
                            c.x = b.value_as_int();
                        } else {
                            c.y = b.value_as_int();
                        }
                        dirty.set_revealed(true);
                    }
                    if let Some(draw) = draw.upgrade() {
                        draw.queue_draw();
                    }
                });
            }
            let title = if s.displays.outputs.len() > 2 {
                (index + 1).to_string()
            } else {
                format!("{} · {}", index + 1, output.name)
            };
            group.add_titled_with_icon(&form, Some(&output.name), &title, "video-display-symbolic");
        }
        if let Some(selected) = selected
            && group.child_by_name(&selected).is_some()
        {
            group.set_visible_child_name(&selected);
        }
    });
    let configs = draft.clone();
    let apply = button(app, "Apply display settings", move || {
        Action::ApplyDisplays {
            outputs: configs.borrow().clone(),
            hdr: false,
        }
    });
    apply.add_css_class("suggested-action");
    dirty.pack_end(&apply);
    let cancel = gtk::Button::with_label(&crate::widgets::tr("Cancel"));
    let weak = Rc::downgrade(app);
    cancel.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            if app.state.borrow().displays.pending.is_some() {
                app.execute(Action::RevertDisplays {}, None);
            } else {
                app.rebuild_page("displays");
            }
        }
    });
    dirty.pack_start(&cancel);
    if let Some(frame) = parent
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_then(|w| w.parent())
        .and_downcast::<gtk::Box>()
    {
        frame.append(&dirty);
    } else {
        parent.append(&dirty);
    }
    brightness(app, parent, Surface::Full);
    #[cfg(uflinux_adwaita)]
    super::full::monitors::section(app, parent);
    app.execute(
        Action::System {
            operation: SystemAction::DdcDiscover {},
        },
        None,
    );
}
pub fn brightness(app: &Rc<App>, parent: &gtk::Box, surface: Surface) {
    let container = column();
    parent.append(&container);
    if matches!(surface, Surface::Quick) {
        let target = container.downgrade();
        app.bind_for(surface, &container, move |state| {
            if let Some(container) = target.upgrade() {
                container.set_visible(!state.displays.brightness.is_empty());
            }
        });
    }
    container.set_widget_name("Brightness");
    let quick = matches!(surface, Surface::Quick);
    let group = if quick {
        let heading = flyout::label(&tr("Brightness"));
        heading.add_css_class("heading");
        container.append(&heading);
        flyout::group()
    } else {
        section(&container, "Brightness");
        column()
    };
    container.append(&group);
    let target = group.downgrade();
    let weak = Rc::downgrade(app);
    let signature = RefCell::new(None);
    app.bind_for(surface, &group, move |s| {
        let next = s
            .displays
            .brightness
            .iter()
            .map(|b| (b.id.clone(), b.name.clone(), b.model.clone()))
            .collect::<Vec<_>>();
        let next = (next, s.displays.brightness_status.clone());
        if signature.borrow().as_ref() == Some(&next) {
            return;
        }
        signature.replace(Some(next));
        let (Some(app), Some(group)) = (weak.upgrade(), target.upgrade()) else {
            return;
        };
        clear(&group);
        if s.displays.brightness.is_empty() {
            group.append(&description(if s.displays.brightness_status.is_empty() {
                flyout::mark("No controllable backlight or DDC/CI display detected.")
            } else {
                &s.displays.brightness_status
            }));
        }
        for device in &s.displays.brightness {
            let id = device.id.clone();
            let source = id.clone();
            let name = device.label();
            let read = move |s: &Snapshot| {
                s.displays
                    .brightness
                    .iter()
                    .find(|b| b.id == source)
                    .map(|b| b.percent)
                    .unwrap_or(0.)
            };
            let write = move |percent| Action::Brightness {
                id: id.clone(),
                percent,
            };
            if quick {
                let row = flyout::line();
                row.add_css_class("quick-row");
                row.append(&gtk::Image::from_icon_name("display-brightness-symbolic"));
                let label = flyout::slider_label(device.short_label());
                label.set_tooltip_text(Some(&name));
                row.append(&label);
                let scale = slider_control(&app, surface, &name, read, write);
                flyout::percent(&scale);
                row.append(&scale);
                group.append(&row);
            } else {
                slider(
                    &app,
                    surface,
                    &group,
                    &name,
                    "display-brightness-symbolic",
                    read,
                    write,
                );
            }
        }
    });
}
/// What the sheet promises, with the time it has left in it. A sentence that says
/// "in 15 seconds" and then sits there for a quarter of a minute is a sentence the
/// user stops believing, and the promise is the reason the sheet is allowed to
/// decide for itself if nobody answers.
pub(crate) fn seconds_left(seconds: u32) -> String {
    glib::dngettext(
        Some("uflinux-settings"),
        "The previous configuration returns automatically in {count} second if you do not confirm.",
        "The previous configuration returns automatically in {count} seconds if you do not confirm.",
        libc::c_ulong::try_from(seconds).unwrap_or(libc::c_ulong::MAX),
    )
    .replace(
        "{count}",
        &uflinux_locale::format::number(seconds as f64, 0),
    )
}

pub fn confirmation(app: &Rc<App>, id: u64) {
    let (window, parent) = dialog(app, "Keep these display settings?");
    // No fixed height: the sentence below carries a number as well as a sentence,
    // and a sheet that clips it in a language longer than English has taken back
    // the warning it exists to give.
    let countdown = description(&seconds_left(15));
    countdown.set_wrap(true);
    parent.append(&countdown);
    let keep = button(app, "Keep settings", move || Action::ConfirmDisplays { id });
    keep.add_css_class("suggested-action");
    parent.append(&keep);
    parent.append(&button(app, "Revert", || Action::RevertDisplays {}));
    // Enter answers the question, and the answer a sheet about keeping a change
    // exists to hear is the one that keeps it.
    window.set_default(&keep);
    // Escape closes the sheet without answering. The change stays and reverts on
    // its own, which was only ever written on this sheet, so closing it quietly
    // left a display configured differently from what the user last saw, with no
    // sentence anywhere to say so.
    let dismissed = Rc::downgrade(app);
    window.on_close(move || {
        if let Some(app) = dismissed.upgrade() {
            if app.state.borrow().displays.pending == Some(id) {
                app.note(flyout::mark(
                    "The new settings stay until they revert on their own in a few seconds.",
                ));
            }
        }
    });
    let weak = window.downgrade();
    let application = Rc::downgrade(app);
    // The sheet waits for the service to report that the configuration is no
    // longer pending, which is also when the automatic revert has happened. The
    // wait has to end on its own: a session that stops publishing snapshots would
    // otherwise leave a 5 Hz timer running for the rest of the login. Sixteen
    // seconds is the promised revert plus one interval of slack.
    let ticks = std::cell::Cell::new(80_u32);
    let counting = countdown.downgrade();
    let shown = std::cell::Cell::new(15_u32);
    glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
        let (Some(window), Some(app)) = (weak.upgrade(), application.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        if app.state.borrow().displays.pending != Some(id) || ticks.get() == 0 {
            window.close();
            app.open_page("displays");
            return glib::ControlFlow::Break;
        }
        ticks.set(ticks.get() - 1);
        // Rewritten once a second, and only when the number actually moved.
        let left = (ticks.get() / 5).max(1);
        if shown.replace(left) != left {
            if let Some(countdown) = counting.upgrade() {
                countdown.set_text(&seconds_left(left));
            }
        }
        glib::ControlFlow::Continue
    });
    window.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compositor_scales_keep_precision_and_follow_mode_changes() {
        let fractional = f64::from(4f32 / 3.);
        let native = [1., 1.25, fractional, f64::from(5f32 / 3.), 2.];
        let (values, selected) = scale_choices(Some(&native), fractional);
        assert_eq!(values, native);
        assert_eq!(values[selected], fractional);
        assert_eq!(scale_label(values[selected]), "133.33%");
        assert_eq!(scale_label(values[3]), "166.67%");
        let (values, selected) = scale_choices(Some(&native), 1.5);
        assert!(!values.contains(&1.5));
        assert_eq!(values[selected], fractional);
        assert_eq!(scale_choices(Some(&[1.]), 1.25), (vec![1.], 0));
        assert_eq!(scale_choices(Some(&[]), 1.), (vec![1.], 0));
    }

    #[gtk::test]
    #[ignore = "requires a private GTK display"]
    fn slider_rebinds_to_resolution_and_refresh_mode_without_emitting_edits() {
        let fractional = f64::from(4f32 / 3.);
        let output = Output {
            scale: 1.5,
            mode_scales: vec![
                ModeScales {
                    fixed: vec![1., 1.25, 1.5],
                    variable: vec![1., fractional],
                },
                ModeScales {
                    fixed: vec![1.],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut config = output.config();
        let edits = Rc::new(RefCell::new(Vec::new()));
        let log = edits.clone();
        let slider = ScaleSlider::new(&output, move |v| log.borrow_mut().push(v));
        slider.set_mode(0, &mut config);
        assert!(slider.can_toggle_vrr(0));
        assert_eq!(slider.widget.value(), 2.);
        config.adaptive_sync = true;
        slider.set_mode(0, &mut config);
        assert_eq!(config.scale, fractional);
        assert_eq!(slider.widget.value(), 1.);
        assert!(edits.borrow().is_empty());
        slider.widget.set_value(0.);
        slider.widget.set_value(1.);
        assert_eq!(*edits.borrow(), [1., fractional]);
        slider.set_mode(1, &mut config);
        assert!(!slider.can_toggle_vrr(1));
        assert!(!config.adaptive_sync);
        assert_eq!(config.scale, 1.);
        assert!(!slider.widget.is_sensitive());
        assert_eq!(edits.borrow().len(), 2);
    }

    #[test]
    fn legacy_presets_and_custom_scales_round_trip() {
        let (scales, selected) = scale_choices(None, 1.25);
        assert_eq!(scales.len(), 15);
        assert_eq!(scale_label(scales[0]), "50%");
        assert_eq!(scale_label(scales[2]), "100%");
        assert_eq!(scale_label(scales[selected]), "125%");
        assert_eq!(scale_label(scales[14]), "400%");

        let (scales, selected) = scale_choices(None, 1.375);
        assert_eq!(scales[selected], 1.375);
        assert_eq!(scale_label(scales[selected]), "137.5%");
        assert!(scales.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn drag_snaps_to_edges_and_centers_only_inside_threshold() {
        for (position, want) in [
            (-298., -300),
            (4., 0),
            (353., 350),
            (695., 700),
            (1006., 1000),
            (520., 520),
        ] {
            assert_eq!(snap(position, 300., [(0., 1000.)].into_iter(), 1.), want);
        }
        assert_eq!(snap(1006., 300., [(0., 1000.)].into_iter(), 2.), 1006);
    }
}
