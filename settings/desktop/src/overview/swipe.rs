use super::*;

// Mutter sends accumulated deltas. Lock to the first decisive axis and allow
// reversal back to the original view until the gesture is committed.
impl App {
    pub(crate) fn listen_swipes(self: &Rc<Self>) {
        let Some(bus) = self.application.dbus_connection() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let started = Cell::new(false);
        let horizontal = Cell::new(None);
        self.swipe.replace(Some(bus.subscribe_to_signal(
            Some(BUS),
            Some(BUS),
            Some("OverviewSwipe"),
            Some(PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |gio::DBusSignalRef { parameters, .. }| {
                let Some((x, y, phase, out)) = parameters.get::<(f64, f64, u32, String)>() else {
                    return;
                };
                let Some(app) = weak.upgrade() else { return };
                if phase == 0 {
                    started.set(false);
                    horizontal.set(None);
                    return;
                }
                if horizontal.get().is_none() && x.abs().max(y.abs()) > 9. {
                    horizontal.set(Some(x.abs() > y.abs()));
                    if y < 0.
                        && horizontal.get() == Some(false)
                        && app.activities.borrow().is_none()
                    {
                        started.set(true);
                        app.overview(&out, false);
                    }
                }
                let Some(across) = horizontal.get() else {
                    return;
                };
                let Some(v) = app.activities.borrow().clone() else {
                    return;
                };
                let progress = if across { x / 260. } else { y / 190. }.clamp(-1., 1.);
                if phase == 1 {
                    if v.speed.get() > 0 {
                        if started.get() {
                            v.window.set_opacity((-progress).clamp(0.01, 1.));
                        } else {
                            v.root.move_(
                                &v.stack,
                                if across { progress * 120. } else { 0. },
                                if across { 0. } else { progress * 100. },
                            );
                        }
                    }
                    return;
                }
                v.window.set_opacity(1.);
                v.root.move_(&v.stack, 0., 0.);
                let commit = phase == 2 && progress.abs() > 0.34;
                if started.get() {
                    if !commit || progress >= 0. {
                        v.dismiss();
                    }
                } else if commit {
                    if !across {
                        if y < 0. {
                            v.enter(View::Apps);
                        } else {
                            v.back();
                        }
                    }
                }
            },
        )));
    }
}

impl Overview {
    pub(super) fn step(self: &Rc<Self>, delta: i32) {
        if !self.entry.text().is_empty() {
            return;
        }
        if self.view.get() != View::Windows {
            let dest = self.page.get() as i32 + delta;
            if dest >= 0 {
                self.open_page(dest as usize);
            }
            return;
        }
        let state = self.state.borrow();
        let dest = state.0 as i32 + delta;
        if dest >= 0 && (dest as usize) < state.1.len() {
            self.send("WorkspaceAction", (0u64, dest as u32).to_variant());
        }
    }

    pub(super) fn connect_scroll(self: &Rc<Self>) {
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = Rc::downgrade(self);
        wheel.connect_scroll(move |_, dx, dy| {
            let Some(v) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !v.entry.text().is_empty() {
                return glib::Propagation::Proceed;
            }
            let amount = if dx.abs() > dy.abs() { dx } else { dy };
            let now = glib::monotonic_time();
            if now - v.last_scroll.get() > 240_000 && amount.abs() > 0.04 {
                v.last_scroll.set(now);
                v.step(if amount > 0. { 1 } else { -1 });
            }
            glib::Propagation::Stop
        });
        self.window.child().unwrap().add_controller(wheel);
    }
}
