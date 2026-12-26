use super::*;
use std::{cell::RefCell, io::Read};

pub fn section(app: &Rc<App>, parent: &gtk::Box) {
    let group = group_box("Monitor controls");
    let rows = column();
    group.append(&rows);
    parent.append(&group);
    let list = rows.downgrade();
    // The group stays on the page when there is nothing to show, because a section
    // that vanishes answers nothing about why. Two sentences, since "this machine
    // has no monitor information" and "the service has not answered" are different
    // answers, and a hidden group left the user to guess which one had happened.
    let none = description(NO_TEXT);
    none.set_wrap(true);
    none.set_visible(false);
    group.append(&none);
    let weak = Rc::downgrade(app);
    let previous = RefCell::new(Vec::new());
    app.bind_for(Surface::Full, &rows, move |snapshot| {
        let monitors = &snapshot.displays.monitors;
        none.set_text(&if snapshot.displays.available {
            tr("No monitor reports its capabilities to the display service.")
        } else {
            tr("The display service has not answered, so no monitor is listed.")
        });
        none.set_visible(monitors.is_empty());
        if *previous.borrow() == *monitors {
            return;
        }
        previous.replace(monitors.clone());
        let (Some(list), Some(app)) = (list.upgrade(), weak.upgrade()) else {
            return;
        };
        clear(&list);
        for monitor in monitors {
            let item = info(
                &monitor.label(),
                &monitor.manufacturer,
                "video-display-symbolic",
            );
            item.set_activatable(true);
            item.add_suffix(&icon("go-next-symbolic", 16));
            let monitor = monitor.clone();
            let weak = Rc::downgrade(&app);
            item.connect_activated(move |row| {
                let Some(app) = weak.upgrade() else { return };
                let Some(nav) = row
                    .ancestor(adw::NavigationView::static_type())
                    .and_downcast::<adw::NavigationView>()
                else {
                    return;
                };
                let (body, scroll) = page_body();
                let view = adw::ToolbarView::new();
                view.add_top_bar(&adw::HeaderBar::new());
                view.set_content(Some(&scroll));
                let page = adw::NavigationPage::new(&view, &monitor.label());
                let content = column();
                body.append(&content);
                let details = Rc::new(Panel {
                    app: Rc::downgrade(&app),
                    monitor: monitor.clone(),
                    content: content.downgrade(),
                });
                let observed = details.clone();
                let present = std::cell::Cell::new(true);
                app.bind_for(Surface::Full, &content, move |state| {
                    let connected = state
                        .displays
                        .monitors
                        .iter()
                        .any(|monitor| monitor.id == observed.monitor.id);
                    let was_connected = present.replace(connected);
                    if !connected
                        && was_connected
                        && let Some(content) = observed.content.upgrade()
                    {
                        clear(&content);
                        content.append(&description("The monitor is disconnected."));
                    } else if connected && !was_connected {
                        observed.load();
                    }
                });
                nav.push(&page);
                details.load();
            });
            list.append_row(&item);
        }
    });
}

async fn monitor_request<T: serde::de::DeserializeOwned>(
    app: &App,
    monitor: MonitorRequest,
) -> Result<T> {
    let value = app
        .network_request(Action::System {
            operation: SystemAction::Monitor { monitor },
        })
        .await?;
    serde_json::from_value(value).map_err(|error| error.to_string())
}

struct Panel {
    app: std::rc::Weak<App>,
    monitor: MonitorInfo,
    content: glib::WeakRef<gtk::Box>,
}

impl Panel {
    fn load(self: &Rc<Self>) {
        let Some(content) = self.content.upgrade() else {
            return;
        };
        clear(&content);
        let busy = gtk::Spinner::new();
        busy.set_spinning(true);
        content.append(&busy);
        content.append(&description("Reading monitor controls…"));
        let panel = self.clone();
        glib::spawn_future_local(async move {
            let Some(app) = panel.app.upgrade() else {
                return;
            };
            let result = monitor_request::<MonitorDetails>(
                &app,
                MonitorRequest::Details {
                    id: panel.monitor.id.clone(),
                },
            )
            .await;
            let Some(content) = panel.content.upgrade() else {
                return;
            };
            if !app
                .state
                .borrow()
                .displays
                .monitors
                .iter()
                .any(|m| m.id == panel.monitor.id)
            {
                clear(&content);
                content.append(&description("The monitor is disconnected."));
                return;
            }
            clear(&content);
            match result {
                Ok(details) => panel.render(&app, &content, details),
                Err(error) => {
                    content.append(&description(&error));
                    panel.refresh_button(&content);
                }
            }
        });
    }

    fn refresh_button(self: &Rc<Self>, content: &gtk::Box) {
        let refresh = gtk::Button::with_label(&tr("Refresh monitor"));
        refresh.set_halign(gtk::Align::Start);
        let panel = self.clone();
        refresh.connect_clicked(move |_| panel.load());
        content.append(&refresh);
    }

    fn render(self: &Rc<Self>, app: &App, content: &gtk::Box, details: MonitorDetails) {
        self.refresh_button(content);
        if let Some(warning) = &details.warning {
            content.append(&description(warning));
        }
        let status = description(NO_TEXT);
        status.set_visible(false);
        content.append(&status);
        let picture = group_box("Picture and sound");
        let inputs = group_box("Input and power");
        let advanced = group_box("Advanced VCP controls");
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some(&tr("Search by feature name or VCP code")));
        advanced.append(&search);
        let probe = adw::EntryRow::builder()
            .title(tr("Read feature by hex code"))
            .build();
        let probe_button = gtk::Button::with_label(&tr("Read"));
        probe_button.set_valign(gtk::Align::Center);
        probe.add_suffix(&probe_button);
        advanced.append_row(&probe);
        let feature_rows = column();
        advanced.append(&feature_rows);
        let panel = self.clone();
        let target = feature_rows.downgrade();
        let notice = status.downgrade();
        probe_button.connect_clicked(move |button| {
            let code = u8::from_str_radix(probe.text().trim().trim_start_matches("0x"), 16);
            let (Ok(code), Some(app), Some(row), Some(status)) = (
                code,
                panel.app.upgrade(),
                target.upgrade(),
                notice.upgrade(),
            ) else {
                return;
            };
            let (panel, button) = (panel.clone(), button.clone());
            button.set_sensitive(false);
            glib::spawn_future_local(async move {
                match monitor_request::<MonitorFeature>(
                    &app,
                    MonitorRequest::Read {
                        id: panel.monitor.id.clone(),
                        code,
                    },
                )
                .await
                {
                    Ok(feature) => row.append_row(&panel.feature_row(&feature, &status, true)),
                    Err(error) => {
                        status.set_text(&error);
                        status.set_visible(true);
                    }
                }
                button.set_sensitive(true);
            });
        });
        let mut searchable = Vec::new();

        for feature in &details.features {
            if feature.available && feature.value.is_some() {
                let common = match feature.code {
                    0x10 | 0x12 | 0x14 | 0x16 | 0x18 | 0x1a | 0x62 | 0x87 => Some(&picture),
                    0x60 | 0xd6 => Some(&inputs),
                    _ => None,
                };
                if let Some(group) = common {
                    group.add(&self.feature_row(feature, &status, false));
                }
            }
            if feature.advertised || feature.available {
                let label = format!("{:02x} {}", feature.code, feature.name.to_lowercase());
                let row = self.feature_row(feature, &status, true);
                feature_rows.append_row(&row);
                searchable.push((label, row.downgrade()));
            }
        }
        search.connect_search_changed(move |entry| {
            let query = entry.text().to_lowercase();
            for (name, row) in &searchable {
                if let Some(row) = row.upgrade() {
                    row.set_visible(name.contains(query.trim().trim_start_matches("0x")));
                }
            }
        });
        if details.features.iter().any(|f| {
            f.available
                && f.value.is_some()
                && matches!(
                    f.code,
                    0x10 | 0x12 | 0x14 | 0x16 | 0x18 | 0x1a | 0x62 | 0x87
                )
        }) {
            content.append(&picture);
        }
        if details
            .features
            .iter()
            .any(|f| f.available && f.value.is_some() && matches!(f.code, 0x60 | 0xd6))
        {
            content.append(&inputs);
        }

        let info_group = group_box("Monitor information");
        let monitor = &details.monitor;
        for (label, value) in [
            (mark("Manufacturer"), monitor.manufacturer.clone()),
            (mark("Model"), monitor.model.clone()),
            (mark("Serial number"), monitor.serial.clone()),
            (
                mark("Connector"),
                monitor.connector.clone().unwrap_or_default(),
            ),
            (mark("Device"), monitor.device.clone()),
            (mark("MCCS version"), monitor.mccs.clone()),
            (mark("Product code"), format!("0x{:04X}", monitor.product)),
        ] {
            if !value.is_empty() {
                info_group.add(&info(label, &value, ""));
            }
        }
        for (code, label) in [
            (0xc9, mark("Firmware version")),
            (0x60, mark("Current input")),
            (0xd6, "Power mode"),
        ] {
            if let Some(feature) = details
                .features
                .iter()
                .find(|f| f.code == code && f.value.is_some())
            {
                let value = if code == 0xc9 {
                    let value = feature.value.unwrap_or_default();
                    format!("{}.{}", value >> 8, value & 255)
                } else {
                    feature_value(feature)
                };
                info_group.add(&info(label, &value, ""));
            }
        }
        if let Some(connector) = monitor.connector.as_deref() {
            let connector = connector
                .split_once('-')
                .map_or(connector, |(_, output)| output);
            let snapshot = app.state.borrow();
            if let Some(output) = snapshot
                .displays
                .outputs
                .iter()
                .find(|output| output.name == connector)
            {
                if let Some(mode) = &output.current {
                    info_group.add(&info(
                        "Desktop resolution and refresh rate",
                        &format!(
                            "{} × {} · {:.3} Hz",
                            mode.width,
                            mode.height,
                            f64::from(mode.refresh) / 1000.,
                        ),
                        "",
                    ));
                }
                let state = |active| {
                    if output.enabled && active {
                        mark("On")
                    } else {
                        mark("Off")
                    }
                };
                if output.adaptive_sync_control {
                    info_group.add(&info(
                        "Desktop variable refresh rate",
                        state(output.adaptive_sync),
                        "",
                    ));
                }
                info_group.add(&info(
                    "Desktop HDR status",
                    if output.hdr_control {
                        state(output.hdr)
                    } else {
                        mark("Unavailable on this connection")
                    },
                    "",
                ));
            }
        }
        content.append(&info_group);

        let advanced_expander = adw::ExpanderRow::builder()
            .title(tr("Advanced VCP controls"))
            .build();
        advanced_expander.add_row(&advanced);
        let advanced_group = group_box(NO_TEXT);
        advanced_group.add(&advanced_expander);
        content.append(&advanced_group);
        self.files(content, &status, details);
    }

    fn feature_row(
        self: &Rc<Self>,
        feature: &MonitorFeature,
        status: &gtk::Label,
        advanced: bool,
    ) -> adw::ActionRow {
        let title = if advanced {
            format!("0x{:02X} · {}", feature.code, feature.name)
        } else {
            feature.name.clone()
        };
        let row = info(&title, &feature_value(feature), "");
        if !feature.description.is_empty() {
            row.set_tooltip_text(Some(&feature.description));
        }
        if feature.available && feature.writable {
            match feature.kind {
                MonitorFeatureKind::Range => {
                    if let (Some(value), Some(maximum)) = (feature.value, feature.maximum) {
                        let adjustment = gtk::Adjustment::new(
                            f64::from(value),
                            0.,
                            f64::from(maximum),
                            1.,
                            5.,
                            0.,
                        );
                        let scale =
                            gtk::Scale::new(gtk::Orientation::Horizontal, Some(&adjustment));
                        scale.set_size_request(118, -1);
                        scale.set_draw_value(true);
                        scale.set_digits(0);
                        scale.update_property(&[gtk::accessible::Property::Label(&title)]);
                        let apply = gtk::Button::with_label(&tr("Apply"));
                        apply.set_valign(gtk::Align::Center);
                        apply.set_sensitive(false);
                        let button = apply.downgrade();
                        scale.connect_value_changed(move |scale| {
                            if let Some(button) = button.upgrade() {
                                button.set_sensitive(scale.value() as u16 != value);
                            }
                        });
                        let input = scale.clone();
                        self.on_write(feature, status, &row, &apply, move || {
                            Some(input.value().round() as u16)
                        });
                        row.add_suffix(&scale);
                        row.add_suffix(&apply);
                    }
                }
                MonitorFeatureKind::Choice if binary_switch(feature).is_some() => {
                    let (disabled, enabled, current) = binary_switch(feature).unwrap();
                    let control = gtk::Switch::builder()
                        .active(current == enabled)
                        .valign(gtk::Align::Center)
                        .build();
                    control.update_property(&[gtk::accessible::Property::Label(&title)]);
                    let apply = gtk::Button::with_label(&tr("Apply"));
                    apply.set_valign(gtk::Align::Center);
                    apply.set_sensitive(false);
                    let target = apply.downgrade();
                    control.connect_active_notify(move |toggle| {
                        if let Some(apply) = target.upgrade() {
                            apply.set_sensitive(toggle.is_active() != (current == enabled));
                        }
                    });
                    let input = control.clone();
                    self.on_write(feature, status, &row, &apply, move || {
                        Some(if input.is_active() { enabled } else { disabled })
                    });
                    row.add_suffix(&control);
                    row.add_suffix(&apply);
                }
                MonitorFeatureKind::Choice => {
                    let labels: Vec<_> = feature
                        .choices
                        .iter()
                        .map(|(_, label)| label.as_str())
                        .collect();
                    let select = gtk::DropDown::from_strings(&labels);
                    select.set_valign(gtk::Align::Center);
                    select.update_property(&[gtk::accessible::Property::Label(&title)]);
                    select.set_selected(
                        feature
                            .choices
                            .iter()
                            .position(|(code, _)| Some(*code) == feature.value)
                            .map_or(gtk::INVALID_LIST_POSITION, |i| i as u32),
                    );
                    let apply = gtk::Button::with_label(&tr("Apply"));
                    apply.set_valign(gtk::Align::Center);
                    let choices = feature.choices.clone();
                    apply.set_sensitive(false);
                    let selected = select.selected();
                    let apply_target = apply.downgrade();
                    select.connect_selected_notify(move |choice| {
                        if let Some(apply) = apply_target.upgrade() {
                            apply.set_sensitive(
                                choice.selected() != gtk::INVALID_LIST_POSITION
                                    && choice.selected() != selected,
                            );
                        }
                    });
                    let input = select.clone();
                    self.on_write(feature, status, &row, &apply, move || {
                        choices
                            .get(input.selected() as usize)
                            .map(|(value, _)| *value)
                    });
                    row.add_suffix(&select);
                    row.add_suffix(&apply);
                }
                MonitorFeatureKind::Action => {
                    let button = gtk::Button::with_label(&tr("Run"));
                    button.set_valign(gtk::Align::Center);
                    self.on_write(feature, status, &row, &button, || Some(1));
                    row.add_suffix(&button);
                }
                MonitorFeatureKind::Raw | MonitorFeatureKind::Table => {}
            }
        } else if advanced && feature.readable && feature.value.is_none() {
            let button = gtk::Button::with_label(&tr("Read"));
            button.set_valign(gtk::Align::Center);
            let code = feature.code;
            let panel = self.clone();
            let row_target = row.downgrade();
            let notice = status.downgrade();
            button.connect_clicked(move |button| {
                let (Some(app), Some(row)) = (panel.app.upgrade(), row_target.upgrade()) else {
                    return;
                };
                let id = panel.monitor.id.clone();
                let button = button.clone();
                let panel = panel.clone();
                let notice = notice.clone();
                button.set_sensitive(false);
                glib::spawn_future_local(async move {
                    let result =
                        monitor_request::<MonitorFeature>(&app, MonitorRequest::Read { id, code })
                            .await;
                    if let Ok(feature) = result.as_ref() {
                        row.set_subtitle(&feature_value(feature));
                        if feature.available
                            && feature.writable
                            && let Some(status) = notice.upgrade()
                        {
                            let refreshed = panel.feature_row(feature, &status, true);
                            if let Some(list) = row.parent().and_downcast::<gtk::ListBox>() {
                                list.insert(&refreshed, row.index());
                                list.remove(&row);
                            }
                        }
                    } else if let Err(error) = result {
                        row.set_subtitle(&error);
                    }
                    button.set_sensitive(true);
                });
            });
            row.add_suffix(&button);
        }
        row
    }

    fn on_write(
        self: &Rc<Self>,
        feature: &MonitorFeature,
        status: &gtk::Label,
        row: &adw::ActionRow,
        button: &gtk::Button,
        value: impl Fn() -> Option<u16> + 'static,
    ) {
        let panel = self.clone();
        let status = status.downgrade();
        let code = feature.code;
        let row = row.downgrade();
        let confirm = matches!(code, 0x60 | 0xd6) || feature.kind == MonitorFeatureKind::Action;
        button.connect_clicked(move |button| {
            let (Some(value), Some(app)) = (value(), panel.app.upgrade()) else {
                return;
            };
            let (panel, status, row, button) =
                (panel.clone(), status.clone(), row.clone(), button.clone());
            button.set_sensitive(false);
            glib::spawn_future_local(async move {
                if confirm
                    && !confirm_change(
                        &app,
                        mark("Change monitor setting?"),
                        mark("The monitor may switch inputs, turn off, or reset its settings."),
                    )
                    .await
                {
                    button.set_sensitive(true);
                    return;
                }
                let result = monitor_request::<serde_json::Value>(
                    &app,
                    MonitorRequest::Set {
                        id: panel.monitor.id.clone(),
                        code,
                        value,
                    },
                )
                .await;
                if result.is_ok()
                    && !confirm
                    && let Some(row) = row.upgrade()
                    && let Ok(current) = monitor_request::<MonitorFeature>(
                        &app,
                        MonitorRequest::Read {
                            id: panel.monitor.id.clone(),
                            code,
                        },
                    )
                    .await
                {
                    row.set_subtitle(&feature_value(&current));
                }
                if let Some(status) = status.upgrade() {
                    status.set_text(&match result {
                        Ok(_) => tr("Monitor setting applied.").into(),
                        Err(error) => error,
                    });
                    status.set_visible(true);
                }
                button.set_sensitive(true);
            });
        });
    }

    fn files(self: &Rc<Self>, content: &gtk::Box, status: &gtk::Label, details: MonitorDetails) {
        let files = group_box("Profiles and diagnostics");
        let export = gtk::Button::with_label(&tr("Export monitor profile"));
        let import = gtk::Button::with_label(&tr("Restore monitor profile"));
        let diagnostics = gtk::Button::with_label(&tr("Export diagnostics"));
        let copy = gtk::Button::with_label(&tr("Copy capabilities"));
        let buttons = actions();
        for button in [&export, &import, &diagnostics, &copy] {
            buttons.append(button);
        }
        files.append(&buttons);
        content.append(&files);
        let panel = self.clone();
        let status_target = status.downgrade();
        export.connect_clicked(move |_| {
            let Some(app) = panel.app.upgrade() else {
                return;
            };
            let (id, status) = (panel.monitor.id.clone(), status_target.clone());
            glib::spawn_future_local(async move {
                let result = async {
                    let profile =
                        monitor_request::<MonitorProfile>(&app, MonitorRequest::Export { id })
                            .await?;
                    if profile.values.is_empty() {
                        return Err(mark("The monitor has no readable profile controls").into());
                    }
                    save_json(&app, "monitor-profile.json", &profile).await
                }
                .await;
                show_file_result(status, result);
            });
        });
        let panel = self.clone();
        let status_target = status.downgrade();
        import.connect_clicked(move |_| {
            let Some(app) = panel.app.upgrade() else {
                return;
            };
            let panel = panel.clone();
            let status = status_target.clone();
            glib::spawn_future_local(async move {
                let result = async {
                    let dialog = gtk::FileDialog::builder()
                        .title(tr("Open monitor profile"))
                        .build();
                    let parent = app.parent();
                    let Ok(file) = dialog.open_future(parent.as_ref()).await else {
                        return Ok(());
                    };
                    let path = file.path().ok_or(mark("Choose a local profile file"))?;
                    let profile: MonitorProfile = gio::spawn_blocking(move || {
                        let mut data = Vec::new();
                        std::fs::File::open(path)
                            .map_err(|e| e.to_string())?
                            .take(65537)
                            .read_to_end(&mut data)
                            .map_err(|e| e.to_string())?;
                        if data.len() > 65536 {
                            return Err(mark("Monitor profile is too large").to_owned());
                        }
                        serde_json::from_slice(&data).map_err(|e| e.to_string())
                    })
                    .await
                    .map_err(|_| mark("Could not read the monitor profile"))??;
                    if profile.fingerprint != panel.monitor.fingerprint {
                        return Err(mark("This profile is for a different monitor").into());
                    }
                    let summary = profile
                        .values
                        .iter()
                        .map(|entry| format!("0x{:02X} → {}", entry.code, entry.value))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !confirm_change(
                        &app,
                        mark("Restore monitor profile?"),
                        &format!("{}\n{summary}", panel.monitor.label()),
                    )
                    .await
                    {
                        return Ok(());
                    }
                    let result: MonitorProfileResult = monitor_request(
                        &app,
                        MonitorRequest::Restore {
                            id: panel.monitor.id.clone(),
                            profile,
                        },
                    )
                    .await?;
                    if let Some(error) = result.failure {
                        return Err(tr(
                            "Applied {applied} controls before the restore stopped. {error}",
                        )
                        .replace("{applied}", &result.applied.len().to_string())
                        .replace("{error}", &error));
                    }
                    panel.load();
                    Ok(())
                }
                .await;
                show_file_result(status, result);
            });
        });
        let weak = self.app.clone();
        let status_target = status.downgrade();
        let capabilities = details.capabilities.clone();
        copy.set_sensitive(!capabilities.is_empty());
        copy.connect_clicked(move |button| button.display().clipboard().set_text(&capabilities));
        diagnostics.connect_clicked(move |_| {
            let Some(app) = weak.upgrade() else { return };
            let status = status_target.clone();
            let details = details.clone();
            glib::spawn_future_local(async move {
                show_file_result(
                    status,
                    save_json(&app, "monitor-diagnostics.json", &details).await,
                );
            });
        });
    }
}

fn binary_switch(feature: &MonitorFeature) -> Option<(u16, u16, u16)> {
    if feature.choices.len() != 2 {
        return None;
    }
    let choice = |terms: &[&str]| {
        feature.choices.iter().find_map(|(value, label)| {
            terms
                .contains(&label.trim().to_ascii_lowercase().as_str())
                .then_some(*value)
        })
    };
    let enabled = choice(&["on", "enabled"])?;
    let disabled = choice(&["off", "disabled"])?;
    let current = feature.value?;
    (current == enabled || current == disabled).then_some((disabled, enabled, current))
}

fn feature_value(feature: &MonitorFeature) -> String {
    if let Some(text) = &feature.text {
        return text.clone();
    }
    let Some(value) = feature.value else {
        return tr(if feature.readable {
            mark("Read the current value")
        } else {
            mark("Write-only command")
        })
        .into();
    };
    if let Some((_, name)) = feature.choices.iter().find(|(code, _)| *code == value) {
        return name.clone();
    }
    match feature
        .maximum
        .filter(|_| feature.kind == MonitorFeatureKind::Range)
    {
        Some(max) => format!("{value} / {max}"),
        None => format!("0x{value:04X}"),
    }
}

async fn confirm_change(app: &App, title: &str, body: &str) -> bool {
    let Some(parent) = app.parent() else {
        return false;
    };
    let dialog = adw::AlertDialog::new(Some(&tr(title)), Some(body));
    dialog.add_response("cancel", &tr("Cancel"));
    dialog.add_response("apply", &tr("Apply"));
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.choose_future(Some(&parent)).await == "apply"
}

async fn save_json(app: &App, name: &str, data: &impl serde::Serialize) -> Result<()> {
    let dialog = gtk::FileDialog::builder()
        .title(tr("Save monitor data"))
        .initial_name(name)
        .build();
    let parent = app.parent();
    let Ok(file) = dialog.save_future(parent.as_ref()).await else {
        return Ok(());
    };
    let path = file.path().ok_or(mark("Choose a local destination"))?;
    let bytes = serde_json::to_vec_pretty(data).map_err(|error| error.to_string())?;
    gio::spawn_blocking(move || std::fs::write(path, bytes).map_err(|error| error.to_string()))
        .await
        .map_err(|_| mark("Could not save monitor data"))?
}

fn show_file_result(status: glib::WeakRef<gtk::Label>, result: Result<()>) {
    if let (Some(status), Err(error)) = (status.upgrade(), result) {
        status.set_text(&tr(&error));
        status.set_visible(true);
    }
}
