use super::*;

pub fn show_detail(app: &Rc<App>, path: &str) {
    let state = app.state.borrow();
    let Some(d) = state.bluetooth.devices.iter().find(|d| d.path == path) else {
        app.error(flyout::mark("Device no longer available"));
        return;
    };
    let (dialog, body) = dialog(app, &display_name(&state, d));
    dialog.set_height(640);
    let title = dialog.downgrade();
    let target = dialog.downgrade();
    bind_detail(
        app,
        &body,
        path,
        Surface::Full,
        move |name| {
            if let Some(dialog) = title.upgrade() {
                dialog.set_title(name);
            }
        },
        move || {
            if let Some(d) = target.upgrade() {
                d.close();
            }
        },
    );
    dialog.present();
}

pub(super) fn bind_detail(
    app: &Rc<App>,
    body: &gtk::Box,
    path: &str,
    surface: Surface,
    heading: impl Fn(&str) + 'static,
    close: impl Fn() + 'static,
) {
    let quick = matches!(surface, Surface::Quick);
    let summary = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let state = list::line_label();
    summary.append(&state);
    let connect = gtk::Button::new();
    let p = path.to_owned();
    let weak = Rc::downgrade(app);
    let close = Rc::new(close);
    let dismiss = close.clone();
    connect.connect_clicked(move |b| {
        if let Some(app) = weak.upgrade() {
            let action = app
                .state
                .borrow()
                .bluetooth
                .devices
                .iter()
                .find(|d| d.path == p)
                .map(connection);
            if let Some(action) = action {
                if matches!(action, Action::BluetoothPair { .. }) {
                    dismiss();
                }
                app.execute(action, Some(b.clone().upcast()));
            }
        }
    });
    summary.append(&connect);
    let p = path.to_owned();
    let refresh = button(app, "Refresh", move || Action::BluetoothRefresh {
        device: p.clone(),
    });
    refresh.set_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some(&crate::widgets::tr("Refresh device controls")));
    refresh.add_css_class("flat");
    summary.append(&refresh);
    body.append(&summary);
    let status = description(NO_TEXT);
    body.append(&status);
    super::super::haptics::detail(app, body, path, surface);
    let batteries = column();
    let controls = column();
    let activity = column();
    let audio = column();
    let options = column();
    for child in [&batteries, &activity, &controls, &audio, &options] {
        body.append(child);
    }
    let updates = RefCell::new(ControlUpdates::new());
    let return_focus = RefCell::new(None);
    let previous = RefCell::new(None::<BluetoothDevice>);
    let previous_title = RefCell::new(String::new());
    let endpoints = RefCell::new(Vec::new());
    audio.set_visible(false);
    let path = path.to_string();
    let weak = Rc::downgrade(app);
    // Keep the detail widgets alive only for the lifetime of this view.
    let render = Rc::new(move |s: &Snapshot| {
        let Some(app) = weak.upgrade() else { return };
        let Some(d) = s
            .bluetooth
            .devices
            .iter()
            .find(|d| d.path == path && s.bluetooth.powered)
        else {
            close();
            return;
        };
        let title = display_name(s, d);
        if title != *previous_title.borrow() {
            heading(&title);
            previous_title.replace(title);
        }
        let mut last = previous.borrow_mut();
        if last.as_ref() != Some(d) {
            let (label, action) = if d.connected {
                ("Connected", "Disconnect")
            } else if d.paired {
                ("Saved", "Connect")
            } else {
                ("Nearby", "Pair")
            };
            state.set_text(&tr(label));
            connect.set_label(&tr(action));
            refresh.set_visible(d.connected && !d.module.is_empty());
            refresh.set_sensitive(!d.busy);
            controls.update_state(&[gtk::accessible::State::Busy(d.busy)]);
            status.set_visible(d.module_error);
            status.set_text(&tr(if d.module_error_reason.is_empty() {
                flyout::mark("Device controls unavailable")
            } else {
                &d.module_error_reason
            }));
            let parts = d.batteries();
            if last.as_ref().is_none_or(|old| old.batteries() != parts) {
                clear(&batteries);
                if !parts.is_empty() {
                    batteries.append(&battery::group(&parts, false));
                }
            }
            let available = |d: &BluetoothDevice| {
                d.connected
                    && d.paired
                    && d.controls
                        .iter()
                        .any(|c| matches!(c.id.as_str(), "activity" | "sensors"))
            };
            if last.as_ref().is_none_or(|old| {
                available(old) != available(d)
                    || old.preferences.step_history != d.preferences.step_history
                    || old.preferences.sensor_history != d.preferences.sensor_history
            }) {
                clear(&activity);
                activity.set_visible(available(d));
                if available(d) {
                    activity.append(&readings(&path, !quick));
                }
            }
            if let Some(old) = last.as_ref().filter(|old| same_controls(old, d)) {
                let updates = updates.borrow();
                for (prev, control) in old.controls.iter().zip(&d.controls) {
                    if (prev.value != control.value
                        || (old.busy && !d.busy)
                        || old.module_error != d.module_error)
                        && let Some(update) = updates.get(&control.id)
                    {
                        update(&control.value);
                    }
                }
            } else {
                clear(&controls);
                let mut updates = updates.borrow_mut();
                updates.clear();
                let card = module_controls(&app, d, quick, &mut updates);
                controls.set_visible(d.connected && card.first_child().is_some());
                controls.append(&card);
            }
            // GTK may move keyboard focus when a write disables the group.
            // Restore it only if the user hasn't moved to a different control.
            let focus = || controls.root().and_then(|root| root.focus());
            if d.busy && controls.is_sensitive() {
                let previous = focus().filter(|w| w.is_ancestor(&controls));
                controls.set_sensitive(false);
                return_focus
                    .replace(previous.map(|w| (w.downgrade(), focus().map(|w| w.downgrade()))));
            } else if !d.busy && !controls.is_sensitive() {
                controls.set_sensitive(true);
                if let Some((previous, fallback)) = return_focus.take()
                    && focus() == fallback.and_then(|w| w.upgrade())
                    && let Some(w) = previous.upgrade()
                    && w.is_mapped()
                {
                    w.grab_focus();
                }
            }
            if last.as_ref().is_none_or(|old| {
                old.object_push != d.object_push
                    || old.rssi != d.rssi
                    || old.preferences != d.preferences
                    || old.connected != d.connected
                    || old.paired != d.paired
                    || old.module != d.module
                    || old.trusted != d.trusted
                    || name(old) != name(d)
            }) {
                clear(&options);
                options::populate(&app, &options, d, quick);
                options.set_visible(options.first_child().is_some());
            }
            *last = Some(d.clone());
        }
        // The haptic card already falls back to the BlueZ battery reading.
        batteries.set_visible(verified(s, d).is_none() && batteries.first_child().is_some());
        let mut devices = vec![];
        for (input, items, default) in [
            (false, &s.audio.outputs, &s.audio.default_output),
            (true, &s.audio.inputs, &s.audio.default_input),
        ] {
            for item in items.iter().filter(|a| d.matches_audio(&a.name)) {
                devices.push((
                    item.name.clone(),
                    input,
                    !quick && item.muted,
                    !quick && item.name == *default,
                ));
            }
        }
        if *endpoints.borrow() != devices {
            clear(&audio);
            audio.set_visible(!devices.is_empty());
            for (device, input, muted, active) in devices.iter().cloned() {
                let name = match (quick, input) {
                    (true, true) => "Input volume",
                    (true, false) => "Output volume",
                    (false, true) => "Microphone",
                    (false, false) => "Volume",
                };
                let key = device.clone();
                let id = device.clone();
                let slider = slider_control(
                    &app,
                    surface,
                    name,
                    move |s| {
                        let items = if input {
                            &s.audio.inputs
                        } else {
                            &s.audio.outputs
                        };
                        items
                            .iter()
                            .find(|a| a.name == key)
                            .map_or(0., |a| a.volume)
                    },
                    move |percent| Action::SetVolume {
                        input,
                        device: id.clone(),
                        percent,
                    },
                );
                if quick {
                    let group = flyout::group();
                    let line = flyout::line();
                    line.add_css_class("quick-row");
                    let key = device.clone();
                    let id = device.clone();
                    let mute = audio::mute_button(
                        &app,
                        input,
                        &if input {
                            tr("Mute microphone")
                        } else {
                            tr("Mute output")
                        },
                        move |s| {
                            let devices = if input {
                                &s.audio.inputs
                            } else {
                                &s.audio.outputs
                            };
                            devices
                                .iter()
                                .find(|d| d.name == key)
                                .is_some_and(|d| d.muted)
                        },
                        move |muted| Action::SetMute {
                            input,
                            device: id.clone(),
                            muted,
                        },
                    );
                    line.append(&mute);
                    flyout::percent(&slider);
                    line.append(&slider);
                    let source = flyout::line();
                    source.add_css_class("quick-row");
                    let label = flyout::label(&if input { tr("Input") } else { tr("Output") });
                    label.add_css_class("heading");
                    source.append(&label);
                    let status = gtk::Stack::new();
                    let key = device.clone();
                    let set = button(&app, "Set Default", move || Action::SetDefault {
                        input,
                        device: key.clone(),
                    });
                    status.add_named(&set, Some("set"));
                    let check = gtk::Image::from_icon_name("object-select-symbolic");
                    check.add_css_class("accent");
                    check.set_halign(gtk::Align::End);
                    flyout::named(&check, &tr("(selected)"));
                    status.add_named(&check, Some("default"));
                    let target = status.downgrade();
                    app.bind_for(surface, &status, move |s| {
                        if let Some(status) = target.upgrade() {
                            let default = if input {
                                &s.audio.default_input
                            } else {
                                &s.audio.default_output
                            };
                            status.set_visible_child_name(if default == &device {
                                "default"
                            } else {
                                "set"
                            });
                        }
                    });
                    source.append(&status);
                    group.append(&source);
                    group.append(&line);
                    audio.append(&group);
                    continue;
                }
                let group = group_box(NO_TEXT);
                group.append_row(&row(name, &slider));
                let id = device.clone();
                let mute = button(
                    &app,
                    if muted {
                        flyout::mark("Unmute")
                    } else {
                        flyout::mark("Mute")
                    },
                    move || Action::SetMute {
                        input,
                        device: id.clone(),
                        muted: !muted,
                    },
                );
                let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                buttons.append(&mute);
                if !active {
                    buttons.append(&button(&app, "Set Default", move || Action::SetDefault {
                        input,
                        device: device.clone(),
                    }));
                }
                group.append_row(&row(if input { "Input" } else { "Output" }, &buttons));
                audio.append(&group);
            }
            endpoints.replace(devices);
        }
    });
    let weak = Rc::downgrade(&render);
    body.connect_destroy(move |_| {
        let _ = &render;
    });
    app.bind_for(surface, body, move |s| {
        if let Some(render) = weak.upgrade() {
            render(s)
        }
    });
}

fn values(v: &serde_json::Value) -> Vec<(&'static str, String)> {
    let mut result = vec![];
    for (key, name, unit) in [
        ("steps", "Steps today", ""),
        ("pulse", "Heart rate", " bpm"),
        ("cadence", "Cadence", " steps/min"),
        ("speed", "Speed", " m/s"),
    ] {
        if let Some(n) = v[key].as_u64() {
            let value = if key == "speed" {
                format!("{:.2}", n as f64 / 100.)
            } else {
                n.to_string()
            };
            result.push((name, format!("{value}{unit}")));
        }
    }
    result
}
fn readings(path: &str, show_history: bool) -> gtk::Box {
    let panel = column();
    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some(&crate::widgets::tr("Refresh live readings")));
    refresh.add_css_class("flat");
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let status = list::line_label();
    status.add_css_class("heading");
    header.append(&status);
    header.append(&refresh);
    panel.append(&header);
    let content = column();
    panel.append(&content);
    let target = content.downgrade();
    let path = path.to_owned();
    refresh.connect_clicked(move |b| {
        if !b.is_sensitive() {
            return;
        }
        b.set_sensitive(false);
        status.set_text(&crate::widgets::tr("Reading activity…"));
        let (button, target, device, status) =
            (b.downgrade(), target.clone(), path.clone(), status.clone());
        glib::MainContext::default().spawn_local(async move {
            let reading = bus::execute(&Action::BluetoothActivity { device }).await;
            let (Some(b), Some(content)) = (button.upgrade(), target.upgrade()) else {
                return;
            };
            b.set_sensitive(true);
            clear(&content);
            let Ok(value) = reading else {
                status.set_text(&crate::widgets::tr("No reading available"));
                return;
            };
            status.set_text(&crate::widgets::tr("Activity"));
            let group = group_box(NO_TEXT);
            for (name, v) in values(&value) {
                let label = gtk::Label::new(Some(&v));
                label.add_css_class("heading");
                group.append_row(&row(name, &label));
            }
            content.append(&group);
            if let Some(ok) = value["synced"].as_bool() {
                content.append(&description(if ok {
                    flyout::mark("Synced to folder")
                } else {
                    flyout::mark("Could not sync to folder")
                }));
            }
            if show_history {
                for (id, title) in [
                    ("history", flyout::mark("Step history")),
                    ("samples", flyout::mark("Recent sensor readings")),
                ] {
                    if let Some(past) = value[id].as_object().filter(|v| !v.is_empty()) {
                        let lines = past
                            .iter()
                            .rev()
                            .map(|(date, item)| {
                                let text = if id == "history" {
                                    item.to_string()
                                } else {
                                    values(item)
                                        .into_iter()
                                        .map(|(_, v)| v)
                                        .collect::<Vec<_>>()
                                        .join(" · ")
                                };
                                format!("{date}   ·   {text}")
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        let expander = gtk::Expander::new(Some(&tr(title)));
                        expander.set_child(Some(&description(&lines)));
                        content.append(&expander);
                    }
                }
            }
        });
    });
    let started = std::cell::Cell::new(false);
    panel.connect_map(move |_| {
        if !started.replace(true) {
            refresh.emit_clicked()
        }
    });
    panel
}
