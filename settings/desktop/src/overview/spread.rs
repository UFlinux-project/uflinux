use super::*;
use gtk::{graphene, gsk};

// Draw the gaps around workspaces as native render nodes. A Cairo mask the
// size of a 4K monitor needs a 32 MiB upload every time the spread changes.
fn shade(
    w: i32,
    h: i32,
    mut row: Vec<(i32, i32, i32, i32)>,
    start: i32,
    radius: f32,
) -> gtk::Picture {
    let snapshot = gtk::Snapshot::new();
    let color = gdk::RGBA::new(0.028, 0.038, 0.063, 0.80);
    row.sort_by_key(|s| s.0);
    // Keep the solid area behind the search box independent of the cutouts.
    let above = row[0].1;
    snapshot.append_color(
        &color,
        &graphene::Rect::new(0., start as f32, w as f32, (above - start) as f32),
    );
    let end = h;
    let start = above;
    let mut left = 0;
    for (i, &(x, y, width, height)) in row.iter().enumerate() {
        let right = row.get(i + 1).map_or(w, |next| (x + width + next.0) / 2);
        let area = graphene::Rect::new(
            left as f32,
            start as f32,
            (right - left) as f32,
            (end - start) as f32,
        );
        let hole = gsk::RoundedRect::from_rect(
            graphene::Rect::new(x as f32, y as f32, width as f32, height as f32),
            radius,
        );
        let spread = (x - left)
            .max(right - x - width)
            .max(y - start)
            .max(end - y - height);
        snapshot.push_clip(&area);
        snapshot.append_outset_shadow(&hole, &color, 0., 0., spread as f32 * 2. + radius, 0.);
        snapshot.pop();
        left = right;
    }
    let paint = snapshot.to_paintable(Some(&graphene::Size::new(w as f32, h as f32)));
    let picture = gtk::Picture::new();
    picture.set_paintable(paint.as_ref());
    picture.set_can_target(false);
    picture
}

impl Overview {
    pub(super) fn update_titles(&self, previous: &(u32, Spaces)) -> bool {
        let state = self.state.borrow();
        if previous.0 != state.0 || !model::same_layout(&previous.1, &state.1) {
            return false;
        }
        let active = state.0 as usize;
        let Some(items) = state.1.get(active) else {
            return false;
        };
        for (i, button, label) in self.titles.borrow().iter() {
            let title = &items[*i].1;
            if title != &previous.1[active][*i].1 {
                label.set_label(title);
                button.update_property(&[gtk::accessible::Property::Label(title)]);
            }
        }
        true
    }

    pub(super) fn windows(
        self: &Rc<Self>,
        app: &App,
        mut top: i32,
        bottom: i32,
        rects: &mut Vec<Rect>,
    ) {
        let state = self.state.borrow();
        let active = state.0 as usize;
        let Some(items) = state.1.get(active) else {
            return;
        };
        let (w, h) = self.size;
        let dynamic = app.quick.appearance().desktop.dynamic;
        let mut slots = Vec::new();
        let mut mini = Vec::new();
        let count = state.1.len() as i32;
        let mut seam = 0;
        if dynamic {
            let step = ((w - 28) / count.max(1)).min(110);
            let mh = ((step - 8) * h / w).clamp(22, 58);
            for (i, space) in state.1.iter().enumerate() {
                let x = (w - count * step) / 2 + i as i32 * step + 3;
                let b = self.space_button(i);
                if i == active {
                    b.add_css_class("active-space");
                }
                // Include the visual gap in both click and drop targets.
                b.set_size_request(step, mh);
                self.strip.put(&b, (x - 3) as f64, top as f64);
                slots.push((b, x - 3, top, step, mh, i));
                mini.push((x, top, step - 6, mh));
                for (id, _, _, wx, wy, ww, wh) in space.iter().rev() {
                    let bw = (ww * (step - 10) / w).clamp(1, (step - 10).max(1));
                    let bh = (wh * (mh - 4) / h).clamp(1, mh - 4);
                    rects.push((
                        *id,
                        x + 2
                            + ((wx - self.origin.0) * (step - 10) / w)
                                .clamp(0, (step - 10 - bw).max(0)),
                        top + 2 + ((wy - self.origin.1) * (mh - 4) / h).clamp(0, mh - 4 - bh),
                        bw,
                        bh,
                    ));
                }
            }
            top += mh + 16;
            seam = top - 8;
            let header = shade(w, seam, mini, 0, 7.);
            header.set_size_request(w, seam);
            self.strip.put(&header, 0., 0.);
            self.thumbnail_count.set(rects.len() as u32);
        }
        let edge = if dynamic { (w / 14).clamp(44, 134) } else { 0 };
        let height = (bottom - top).max(1);
        let width = w - 2 * edge;
        if dynamic {
            let mut surfaces = vec![(edge, top, width, height)];
            for (i, x) in [(active as i32 - 1, 0), (active as i32 + 1, w - edge + 18)] {
                if i < 0 || i >= count {
                    continue;
                }
                let b = self.space_button(i as usize);
                self.put(&b, x, top, edge - 18, height);
                surfaces.push((x, top, edge - 18, height));
                slots.push((b, x, top, edge - 18, height, i as usize));
            }
            let shade = shade(w, h, surfaces, seam, 21.);
            self.put(&shade, 0, 0, w, h);
        }
        let slots = Rc::new(slots);
        let groups = self.groups();
        let positions = model::spread(items, width - 48, height - 46);
        self.columns.set(
            positions
                .windows(2)
                .position(|p| p[1].1 <= p[0].1)
                .map_or(items.len().max(1), |n| n + 1),
        );
        for (i, left, y, ww, wh) in positions {
            let (id, title, app_id, ..) = &items[i];
            let id = *id;
            let x = edge + 24 + left;
            let y = top + 20 + y;
            let b = gtk::Button::new();
            b.add_css_class("window-hit");
            b.set_child(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
            b.update_property(&[gtk::accessible::Property::Label(title)]);
            let weak = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.focus_window(id)
                }
            });
            let size = if ww < 120 || wh < 90 { 20 } else { 38 };
            let image = groups
                .iter()
                .find(|g| g.windows.iter().any(|win| win.id == id))
                .map_or(app_id.as_str(), |g| g.icon.as_str());
            let badge = icon(image, size);
            badge.add_css_class("badge");
            badge.set_can_target(false);
            self.put(&b, x - 4, y - 4, ww + 8, wh + size / 2 + 12);
            self.target(&b);
            self.put(
                &badge,
                x + (ww - size) / 2 - 4,
                y + wh + 2,
                size + 8,
                size + 8,
            );
            rects.push((id, x, y, ww, wh));
            let close = gtk::Button::new();
            close.set_child(Some(&gtk::Image::from_icon_name("window-close-symbolic")));
            close.add_css_class("window-close");
            close.set_tooltip_text(Some(&crate::tr("Close")));
            close.set_opacity(0.);
            let weak = Rc::downgrade(self);
            close.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.send("WindowAction", (id, "close").to_variant())
                }
            });
            self.put(&close, x + ww - 14, y - 14, 28, 28);
            let tw = ww.clamp(112, 310);
            let label = caption(title, tw - 24);
            self.titles.borrow_mut().push((i, b.clone(), label.clone()));
            label.add_css_class("window-title");
            label.set_can_target(false);
            label.set_opacity(0.);
            self.put(
                &label,
                (x + (ww - tw) / 2).clamp(0, (w - tw).max(0)),
                y - 32,
                tw,
                28,
            );
            for widget in [&b, &close] {
                let base = b.downgrade();
                let exit = close.downgrade();
                let label = label.clone();
                widget.connect_state_flags_changed(move |_, _| {
                    let (Some(b), Some(c)) = (base.upgrade(), exit.upgrade()) else {
                        return;
                    };
                    let active = (b.state_flags() | c.state_flags())
                        .intersects(gtk::StateFlags::PRELIGHT | gtk::StateFlags::FOCUS_VISIBLE);
                    let alpha = if active { 1. } else { 0. };
                    c.set_opacity(alpha);
                    label.set_opacity(alpha);
                });
            }
            if dynamic {
                let drag = gtk::GestureDrag::new();
                drag.set_propagation_phase(gtk::PropagationPhase::Capture);
                let dest = Rc::new(Cell::new(None::<usize>));
                let current = dest.clone();
                let spaces = slots.clone();
                let weak = Rc::downgrade(self);
                let index = rects.len() - 1;
                // Keep hit testing synchronous, but only submit the latest pointer
                // position to Mutter once per display frame.
                let pending = Rc::new(Cell::new(None));
                let queued = pending.clone();
                let scale = (160. / ww as f64).min(100. / wh as f64).min(1.);
                let (preview_w, preview_h) =
                    ((ww as f64 * scale) as i32, (wh as f64 * scale) as i32);
                drag.connect_drag_update(move |gesture, dx, dy| {
                    if dx.abs() + dy.abs() < 8. && current.get().is_none() {
                        return;
                    }
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    let Some((sx, sy)) = gesture.start_point() else {
                        return;
                    };
                    let px = x - 4 + (sx + dx) as i32;
                    let py = y - 4 + (sy + dy) as i32;
                    let hit = spaces.iter().position(|(_, l, t, w, h, _)| {
                        px >= *l && px < l + w && py >= *t && py < t + h
                    });
                    if current.get() != hit {
                        if let Some(i) = current.replace(hit) {
                            spaces[i].0.remove_css_class("destination");
                        }
                        if let Some(i) = hit {
                            spaces[i].0.add_css_class("destination");
                        }
                    }
                    if queued.replace(Some((px, py))).is_none()
                        && let Some(button) = gesture.widget()
                    {
                        let weak = weak.clone();
                        let latest = queued.clone();
                        button.add_tick_callback(move |_, _| {
                            if let Some((px, py)) = latest.take()
                                && let Some(v) = weak.upgrade()
                            {
                                let rects = v.rects.borrow();
                                if rects.get(index).is_some_and(|r| r.0 == id) {
                                    let mut frame = rects.clone();
                                    frame[index] = (
                                        id,
                                        v.inset.0 + (px - preview_w / 2).clamp(0, w - preview_w),
                                        v.inset.1 + (py - preview_h / 2).clamp(0, h - preview_h),
                                        preview_w,
                                        preview_h,
                                    );
                                    v.preview(&frame);
                                }
                            }
                            glib::ControlFlow::Break
                        });
                    }
                });
                let weak = Rc::downgrade(self);
                let slots = slots.clone();
                drag.connect_drag_end(move |_, _, _| {
                    pending.take();
                    let Some(v) = weak.upgrade() else { return };
                    v.preview(&v.rects.borrow());
                    if let Some(i) = dest.take() {
                        slots[i].0.remove_css_class("destination");
                        v.send("WorkspaceAction", (id, slots[i].5 as u32).to_variant());
                    }
                });
                b.add_controller(drag);
            }
        }
    }

    fn space_button(self: &Rc<Self>, i: usize) -> gtk::Button {
        let b = gtk::Button::new();
        b.add_css_class("space");
        b.set_child(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        b.set_tooltip_text(Some(&(i + 1).to_string()));
        let weak = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.send("WorkspaceAction", (0u64, i as u32).to_variant());
            }
        });
        b
    }
}
