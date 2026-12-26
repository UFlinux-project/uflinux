//! Visible for the lifetime of the built-in recorder's exported action group.
use crate::recording_bus;
use gtk::prelude::*;
use std::{cell::RefCell, rc::Rc, time::Duration};

pub struct Indicator {
    row: gtk::Overlay,
    watch: Option<gio::WatcherId>,
    timer: Rc<RefCell<Option<glib::SourceId>>>,
}

fn action_button(icon: &str, name: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .child(&gtk::Image::from_icon_name(icon))
        .tooltip_text(crate::tr(name))
        .css_classes(["flat", "circular"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label(&crate::tr(name))]);
    button
}

impl Indicator {
    pub fn new(axis: gtk::Orientation) -> Self {
        let controls = gtk::Box::new(axis, 0);
        controls.add_css_class("recording-controls");
        let row = crate::panel::backed_strip(&controls, "recording-base");
        row.set_visible(false);
        row.add_css_class("uflinux-recording");
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.set_halign(gtk::Align::Center);
        dot.set_valign(gtk::Align::Center);
        dot.add_css_class("recording-dot");
        controls.append(&dot);
        let elapsed = gtk::Label::new(None);
        controls.append(&elapsed);
        let pause = action_button("media-playback-pause-symbolic", "Pause recording");
        let stop = action_button("media-playback-stop-symbolic", "Stop recording");
        // Resolve clicks against the current owner even when the recorder
        // starts after the panel or the layout changes during a recording.
        let recorder = Rc::new(glib::WeakRef::<gio::DBusActionGroup>::new());
        for (button, name) in [(&pause, "pause"), (&stop, "stop")] {
            controls.append(button);
            let recorder = recorder.clone();
            button.connect_clicked(move |_| {
                if let Some(actions) = recorder.upgrade()
                    && actions.is_action_enabled(name)
                {
                    actions.activate_action(name, None);
                }
            });
        }

        let timer = Rc::new(RefCell::new(None));
        let watch = gio::bus_watch_name(
            gio::BusType::Session,
            recording_bus::NAME,
            gio::BusNameWatcherFlags::NONE,
            {
                let row = row.downgrade();
                let timer = timer.clone();
                move |bus, _, owner| {
                    let Some(row) = row.upgrade() else { return };
                    let actions = gio::DBusActionGroup::get(&bus, Some(owner), recording_bus::PATH);
                    recorder.set(Some(&actions));
                    actions.list_actions();
                    stop_timer(&timer);
                    let row = row.downgrade();
                    let elapsed = elapsed.clone();
                    let pause = pause.clone();
                    let stop = stop.clone();
                    let update = move || {
                        let Some(row) = row.upgrade() else { return };
                        let ready = actions.has_action("stop");
                        row.set_visible(ready);
                        if !ready {
                            return;
                        }
                        pause.set_sensitive(actions.is_action_enabled("pause"));
                        stop.set_sensitive(actions.is_action_enabled("stop"));
                        let timestamp = |key| {
                            actions
                                .action_state(key)
                                .and_then(|v| v.get::<i64>())
                                .unwrap_or_default()
                        };
                        let started = timestamp("started");
                        let paused_at = timestamp("paused-at");
                        let paused = paused_at > 0;
                        if paused != row.has_css_class("paused") {
                            let (icon, label) = if paused {
                                row.add_css_class("paused");
                                (
                                    "media-playback-start-symbolic",
                                    crate::tr("Resume recording"),
                                )
                            } else {
                                row.remove_css_class("paused");
                                (
                                    "media-playback-pause-symbolic",
                                    crate::tr("Pause recording"),
                                )
                            };
                            if let Some(image) = pause.child().and_downcast::<gtk::Image>() {
                                image.set_icon_name(Some(icon));
                            }
                            pause.set_tooltip_text(Some(&label));
                            pause.update_property(&[gtk::accessible::Property::Label(&label)]);
                        }
                        if started == 0 {
                            elapsed.set_text(&crate::tr("Starting…"));
                            return;
                        }
                        let end = if paused {
                            paused_at
                        } else {
                            glib::monotonic_time()
                        };
                        let seconds = (end - started).max(0) / 1_000_000;
                        elapsed.set_text(&format!("{}:{:02}", seconds / 60, seconds % 60));
                        let software = actions
                            .action_state("encoder")
                            .and_then(|v| v.get::<String>())
                            .as_deref()
                            == Some("software");
                        elapsed.set_tooltip_text(Some(&if software {
                            crate::tr("Software encoding")
                        } else {
                            crate::tr("Screen recording")
                        }));
                    };
                    update();
                    timer.replace(Some(glib::timeout_add_local(
                        Duration::from_millis(250),
                        move || {
                            update();
                            glib::ControlFlow::Continue
                        },
                    )));
                }
            },
            {
                let row = row.downgrade();
                let timer = timer.clone();
                move |_, _| {
                    stop_timer(&timer);
                    if let Some(row) = row.upgrade() {
                        row.set_visible(false);
                    }
                }
            },
        );
        Self {
            row,
            watch: Some(watch),
            timer,
        }
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.row
    }
}

fn stop_timer(timer: &RefCell<Option<glib::SourceId>>) {
    if let Some(timer) = timer.take() {
        timer.remove();
    }
}
impl Drop for Indicator {
    fn drop(&mut self) {
        if let Some(watch) = self.watch.take() {
            gio::bus_unwatch_name(watch);
        }
        stop_timer(&self.timer);
    }
}
