use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// The Printing page is the only way to reach CUPS and SANE on UFLinux. Every
/// control sends the printing `Action` that owns the field it edits and is
/// redrawn from the published `Printing` block, so the daemon stays the single
/// writer and the page never has to guess whether cupsd actually came up.
pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    let (_, headline) = summary(
        app,
        parent,
        "Printing and scanning",
        "printer-symbolic",
        |s| s.printing.running,
    );
    let (status_group, body) = status(app, &headline);
    let printers = printer_section(app);
    let discovery = discovery_section(app);
    let scanners = scanner_section(app);
    parent.append(&status_group);
    for group in [&printers, &discovery, &scanners] {
        parent.append(group);
    }

    // Without the package there is nothing to switch on, and every section
    // below the headline would be an empty box.
    let sections = vec![
        body.upcast::<gtk::Widget>(),
        printers.upcast(),
        discovery.upcast(),
        scanners.upcast(),
    ];
    app.bind_for(Surface::Full, parent, move |state| {
        for widget in &sections {
            widget.set_visible(state.printing.installed);
        }
    });
}

/// Headline, the last helper error, the master switch and the service controls.
fn status(app: &Rc<App>, headline: &gtk::Label) -> (Group, gtk::Box) {
    let group = group_box(NO_TEXT);
    let problem = note("");
    problem.set_visible(false);
    group.append(&problem);
    let target = headline.downgrade();
    let trouble = problem.downgrade();
    app.bind_for(Surface::Full, &group, move |state| {
        let printing = &state.printing;
        if let Some(label) = target.upgrade() {
            label.set_text(&if !printing.checked && !printing.installed {
                tr("Checking printing and scanning…").into()
            } else if !printing.installed {
                tr("Printing and scanning are not installed on this system.").into()
            } else if !printing.enabled && !printing.running {
                tr("Printing is off. No print service is running and no port is open.").into()
            } else if !printing.enabled {
                tr("Printing is running. It will stay off after restart.").into()
            } else if !printing.running {
                tr("Printing is enabled at boot but the service is not running right now.").into()
            } else {
                let printers = match printing.queues.len() {
                    0 => tr("no printers are configured").into(),
                    1 => tr("1 printer is configured").into(),
                    count => {
                        tr("{count} printers are configured").replace("{count}", &count.to_string())
                    }
                };
                let scanners = match printing.scanners.len() {
                    0 => tr("no scanners detected").into(),
                    1 => tr("1 scanner detected").into(),
                    count => tr("{count} scanners detected").replace("{count}", &count.to_string()),
                };
                tr("Printing is on, {printers}, {scanners}.")
                    .replace("{printers}", &printers)
                    .replace("{scanners}", &scanners)
            });
        }
        if let Some(label) = trouble.upgrade() {
            label.set_text(&printing.error.clone().unwrap_or_default());
            label.set_visible(printing.error.is_some());
        }
    });

    let body = column();
    body.set_visible(false);
    group.append(&body);

    let enable = adw::SwitchRow::builder()
        .title(tr("Enable printing"))
        .build();
    let updating = Rc::new(Cell::new(false));
    let weak = Rc::downgrade(app);
    let guard = updating.clone();
    enable.connect_active_notify(move |widget| {
        let Some(app) = weak.upgrade().filter(|_| !guard.get()) else {
            return;
        };
        let requested = widget.is_active();
        let confirmed = app.state.borrow().printing.enabled;
        if requested == confirmed {
            return;
        }
        guard.set(true);
        widget.set_active(confirmed);
        guard.set(false);
        app.execute(
            Action::PrintingSystem {
                operation: if requested {
                    PrintingSystemAction::Enable {}
                } else {
                    PrintingSystemAction::Disable {}
                },
            },
            Some(widget.clone().upcast()),
        );
    });
    let target = enable.downgrade();
    app.bind_for(Surface::Full, &enable, move |state| {
        if let Some(widget) = target.upgrade() {
            updating.set(true);
            widget.set_active(state.printing.enabled);
            updating.set(false);
        }
    });
    body.append_row(&enable);
    let details = description(
        "Enabling printing starts discovery. Printer and scanner group access and the Document Scanner shortcut take effect at the next sign-in.",
    );
    body.append(&details);

    let controls = actions();
    controls.set_halign(gtk::Align::Start);
    body.append(&controls);
    let start = button(app, "Start service", || Action::PrintingSystem {
        operation: PrintingSystemAction::Start {},
    });
    let stop = button(app, "Stop service", || Action::PrintingSystem {
        operation: PrintingSystemAction::Stop {},
    });
    controls.append(&start);
    controls.append(&stop);
    let start_ref = start.downgrade();
    let stop_ref = stop.downgrade();
    app.bind_for(Surface::Full, &controls, move |state| {
        if let Some(start) = start_ref.upgrade() {
            start.set_visible(state.printing.enabled && !state.printing.running);
        }
        if let Some(stop) = stop_ref.upgrade() {
            stop.set_visible(state.printing.running);
        }
    });
    (group, body)
}

/// Configured queues with their per-printer controls, plus the entry point for
/// adding a printer.
fn printer_section(app: &Rc<App>) -> Group {
    let group = group_box("Printers");
    let list = column();
    group.append(&list);
    let last = RefCell::new(None);
    let target = list.downgrade();
    let weak = Rc::downgrade(app);
    app.bind_for(Surface::Full, &list, move |state| {
        let signature = state
            .printing
            .queues
            .iter()
            .map(|queue| {
                format!(
                    "{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
                    queue.name,
                    tr(queue.state.label()),
                    queue.uri,
                    queue.driver,
                    tr(queue.kind.label()),
                    queue.is_default,
                    queue.accepting
                )
            })
            .collect::<Vec<_>>()
            .join("\u{2}");
        if last.borrow().as_ref() == Some(&signature) {
            return;
        }
        last.replace(Some(signature));
        let Some(list) = target.upgrade() else {
            return;
        };
        clear(&list);
        let Some(app) = weak.upgrade() else {
            return;
        };
        if state.printing.queues.is_empty() {
            list.append(&empty("No printers are configured yet."));
        }
        for queue in &state.printing.queues {
            list.append_row(&printer_row(&app, queue));
        }
    });

    let add = gtk::Button::with_label(&tr("Add printer…"));
    primary(&add);
    let weak = Rc::downgrade(app);
    add.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            add_printer(&app, None);
        }
    });
    group.set_header_suffix(Some(&add));
    group
}

/// One queue: what it is, how it is reached, and the verbs that make sense for
/// a queue. Pause and Resume are one button because a queue is either usable
/// or it is not.
fn printer_row(app: &Rc<App>, queue: &PrinterQueue) -> adw::ExpanderRow {
    let mut headline = format!("{} — {}", queue.name, tr(queue.state.label()));
    if queue.is_default {
        headline.push_str(&tr(" · default"));
    }
    if !queue.accepting {
        headline.push_str(&tr(" · not accepting jobs"));
    }

    let mut detail = tr(queue.kind.label()).to_string();
    for part in [&queue.driver, &queue.uri, &queue.detail] {
        if !part.is_empty() {
            detail.push_str(" · ");
            detail.push_str(part);
        }
    }
    let box_row = adw::ExpanderRow::builder()
        .use_markup(false)
        .title(headline)
        .subtitle(detail)
        .build();
    box_row.add_css_class("device-row");
    box_row.add_prefix(&device_icon("printer-symbolic", queue.is_default));
    let usable = queue.state != PrinterState::Stopped && queue.accepting;
    let actions = actions();
    actions.set_margin_top(10);
    actions.set_margin_bottom(10);
    actions.set_margin_start(10);
    actions.set_margin_end(10);
    box_row.add_row(&actions);
    let name = queue.name.clone();
    let weak = Rc::downgrade(app);
    let test = gtk::Button::with_label(&tr("Print test page"));
    test.set_sensitive(usable);
    let target = name.clone();
    test.connect_clicked(move |button| {
        if let Some(app) = weak.upgrade() {
            app.execute(
                Action::PrintingSystem {
                    operation: PrintingSystemAction::TestPage {
                        name: target.clone(),
                        title: Some(tr("UFLinux test page").into()),
                    },
                },
                Some(button.clone().upcast()),
            );
        }
    });
    actions.append(&test);

    let weak = Rc::downgrade(app);
    let pause_label = if usable { tr("Pause") } else { tr("Resume") };
    let pause = gtk::Button::with_label(&pause_label);
    let target = name.clone();
    pause.connect_clicked(move |button| {
        if let Some(app) = weak.upgrade() {
            app.execute(
                Action::PrintingSystem {
                    operation: PrintingSystemAction::SetPrinterEnabled {
                        name: target.clone(),
                        enabled: !usable,
                    },
                },
                Some(button.clone().upcast()),
            );
        }
    });
    actions.append(&pause);

    if !queue.is_default {
        let weak = Rc::downgrade(app);
        let default = gtk::Button::with_label(&tr("Make default"));
        let target = name.clone();
        default.connect_clicked(move |button| {
            if let Some(app) = weak.upgrade() {
                app.execute(
                    Action::PrintingSystem {
                        operation: PrintingSystemAction::SetDefaultPrinter {
                            name: target.clone(),
                        },
                    },
                    Some(button.clone().upcast()),
                );
            }
        });
        actions.append(&default);
    }

    let weak = Rc::downgrade(app);
    let remove = gtk::Button::with_label(&tr("Remove"));
    let target = name;
    remove.connect_clicked(move |_| {
        let Some(app) = weak.upgrade() else { return };
        // A queue is something somebody set up: a driver chosen, a paper size,
        // maybe a location for the room it stands in. Removing it is not something
        // one click on the wrong row should be trusted with.
        let body = tr("{printer} will be removed from this computer, along with the queue set up for it. The printer itself is untouched, and adding it again is the same steps as the first time.")
            .replace("{printer}", &target);
        let name = target.clone();
        confirm(&app, mark("Remove this printer?"), &body, "Remove", move |app| {
            app.execute(
                Action::PrintingSystem {
                    operation: PrintingSystemAction::RemovePrinter { name },
                },
                None,
            );
        });
    });
    remove.add_css_class("destructive-action");
    actions.append(&remove);
    box_row
}

/// Sharing, and the devices that were found but have no queue yet.
fn discovery_section(app: &Rc<App>) -> Group {
    let group = group_box("Sharing and discovery");
    group.set_description(Some(&crate::widgets::tr(
        "Find nearby printers and share yours on this network.",
    )));
    let state = info("Network discovery", "", "printer-network-symbolic");
    group.add(&state);
    let target = state.downgrade();
    app.bind_for(Surface::Full, &group, move |state| {
        if let Some(label) = target.upgrade() {
            highlight_icon(&label, state.printing.discovery);
            let discovery = if state.printing.discovery {
                tr("Running")
            } else {
                tr("Stopped")
            };
            label.set_subtitle(discovery.as_str());
        }
    });
    toggle(
        app,
        Surface::Full,
        &group,
        mark("Share printers on this network"),
        |s| s.printing.shared,
        |shared| Action::PrintingSystem {
            operation: PrintingSystemAction::SetShared { shared },
        },
    );

    let list = column();
    group.append(&list);
    let last = RefCell::new(None);
    let target = list.downgrade();
    let weak = Rc::downgrade(app);
    app.bind_for(Surface::Full, &list, move |state| {
        let signature = state
            .printing
            .devices
            .iter()
            .map(|device| format!("{}\u{1}{}", device.uri, device.description))
            .collect::<Vec<_>>()
            .join("\u{2}");
        if last.borrow().as_ref() == Some(&signature) {
            return;
        }
        last.replace(Some(signature));
        let Some(list) = target.upgrade() else {
            return;
        };
        clear(&list);
        if state.printing.devices.is_empty() {
            list.append(&empty("No unconfigured devices were found."));
            return;
        }
        let Some(app) = weak.upgrade() else {
            return;
        };
        for device in &state.printing.devices {
            list.append_row(&discovered_row(&app, device));
        }
    });
    group
}

fn discovered_row(app: &Rc<App>, device: &DiscoveredDevice) -> adw::ActionRow {
    let box_row = info(&device.description, &device.uri, "printer-network-symbolic");
    let add = gtk::Button::with_label(&tr("Add…"));
    let weak = Rc::downgrade(app);
    let device = device.clone();
    add.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            add_printer(&app, Some(&device));
        }
    });
    add.set_valign(gtk::Align::Center);
    box_row.add_suffix(&add);
    box_row
}

/// The scanner list. A scanner needs no queue, so this section reports what
/// SANE found and points at the application that uses it.
fn scanner_section(app: &Rc<App>) -> Group {
    let group = group_box("Scanners");
    group.set_description(Some(&crate::widgets::tr(
        "Connect USB scanners before starting the service.",
    )));
    let list = column();
    group.append(&list);
    let last = RefCell::new(None);
    let target = list.downgrade();
    app.bind_for(Surface::Full, &list, move |state| {
        let signature = state
            .printing
            .scanners
            .iter()
            .map(|scanner| format!("{}\u{1}{}", scanner.name, scanner.title()))
            .collect::<Vec<_>>()
            .join("\u{2}");
        if last.borrow().as_ref() == Some(&signature) {
            return;
        }
        last.replace(Some(signature));
        let Some(list) = target.upgrade() else {
            return;
        };
        clear(&list);
        if state.printing.scanners.is_empty() {
            list.append(&empty("No scanners were detected."));
            return;
        }
        for scanner in &state.printing.scanners {
            list.append_row(&info(
                &scanner.title(),
                &format!("{} · {}", tr(scanner.kind.label()), scanner.name),
                "scanner-symbolic",
            ));
        }
    });
    let open = gtk::Button::with_label(&tr("Open Document Scanner"));
    open.set_halign(gtk::Align::Start);
    open.connect_clicked(|_| {
        // simple-scan is a session service of its own; the page must not wait
        // for it, and a missing package is not worth an error banner.
        let _ = std::process::Command::new("simple-scan").spawn();
    });
    group.append(&open);
    group
}

/// Adding a printer is the one operation with more than two fields, so it gets
/// its own dialog. The address stays editable because a user can always type an
/// IPP URL that discovery has not seen yet.
fn add_printer(app: &Rc<App>, device: Option<&DiscoveredDevice>) {
    let (window, parent) = dialog(app, "Add printer");
    parent.append(&description(
        "Pick a discovered device or type an address such as ipp://192.0.2.10/ipp/print. Leave the driver empty to use the printer's built-in driverless support.",
    ));
    let name = entry(&parent, "Printer name", "");
    let uri = entry(&parent, "Address", "");
    let driver = entry(&parent, "Driver (optional)", "");
    if let Some(device) = device {
        name.set_text(&suggested_name(&device.description));
        uri.set_text(&device.uri);
    }
    let devices = app.state.borrow().printing.devices.clone();
    if devices.len() > 1 {
        // Index 0 is a no-op entry so that opening the dialog from a device row
        // does not immediately overwrite the address that row provided.
        let texts = devices
            .iter()
            .map(|device| format!("{} — {}", device.description, device.uri))
            .collect::<Vec<_>>();
        let mut labels = vec![mark("Another discovered device…")];
        labels.extend(texts.iter().map(String::as_str));
        let pick = combo_row(&parent, "Another discovered device", &labels, 0);
        let address = uri.clone();
        let field = name.clone();
        pick.connect_selected_notify(move |pick| {
            let index = pick.selected();
            if index == 0 {
                return;
            }
            let Some(picked) = devices.get(index as usize - 1) else {
                return;
            };
            address.set_text(&picked.uri);
            field.set_text(&suggested_name(&picked.description));
        });
    }
    let trouble = note("");
    trouble.set_visible(false);
    parent.append(&trouble);
    let weak = Rc::downgrade(app);
    let window_for_click = window.clone();
    let name_field = name.clone();
    let uri_field = uri.clone();
    let driver_field = driver.clone();
    let trouble_ref = trouble.downgrade();
    let add = gtk::Button::with_label(&tr("Add printer"));
    add.set_halign(gtk::Align::Start);
    add.connect_clicked(move |button| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let queue = field_text(&name_field).trim().to_string();
        let address = field_text(&uri_field).trim().to_string();
        if let Some(text) = problem_with(&queue, &address) {
            if let Some(label) = trouble_ref.upgrade() {
                label.set_text(&text);
                label.set_visible(true);
            }
            return;
        }
        app.execute(
            Action::PrintingSystem {
                operation: PrintingSystemAction::AddPrinter {
                    name: queue,
                    uri: address,
                    driver: field_text(&driver_field).trim().to_string(),
                },
            },
            Some(button.clone().upcast()),
        );
        window_for_click.close();
    });
    parent.append(&add);
    name.grab_focus();
    window.present();
}

/// Mirrors the helper's own checks so a mistake is visible before the write is
/// refused.
fn problem_with(name: &str, uri: &str) -> Option<String> {
    if name.is_empty() {
        return Some(tr("A printer name is required").into());
    }
    if name.len() > 127
        || !name.starts_with(|first: char| first.is_ascii_alphanumeric())
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    {
        return Some(
            tr("Use 1 to 127 letters, digits, dot, underscore or hyphen, starting with a letter or digit").into(),
        );
    }
    if uri.is_empty() {
        return Some(tr("An address is required").into());
    }
    if uri.contains(char::is_whitespace) {
        return Some(tr("The address cannot contain spaces").into());
    }
    let scheme = uri.split(':').next().unwrap_or("");
    if !matches!(
        scheme,
        "ipp"
            | "ipps"
            | "https"
            | "http"
            | "socket"
            | "lpd"
            | "smb"
            | "dnssd"
            | "beh"
            | "usb"
            | "hp"
            | "hpnp"
            | "hpusb"
            | "usbhp"
            | "direct"
            | "ippusb"
    ) {
        return Some(
            mark("The address must start with ipp://, https://, socket://, lpd://, smb://, dnssd:// or hp:")
                .into(),
        );
    }
    None
}

/// Turns "EPSON WorkForce Pro WF-4820" into "WorkForce-Pro-WF-4820", the name a
/// user would otherwise have to type themselves.
fn suggested_name(description: &str) -> String {
    let mut out = String::new();
    for byte in description.bytes() {
        if byte.is_ascii_alphanumeric() {
            out.push(byte as char);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    let mut out = out.chars().take(63).collect::<String>();
    if out.is_empty() {
        out.push_str("Printer");
    }
    out
}

/// Secondary text inside a row: same look as a description, but not translated,
/// because it is always data the machine produced.
fn muted(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(&tr(text)));
    label.set_wrap(true);
    label.set_xalign(0.);
    label.add_css_class("description");
    label
}

fn note(text: &str) -> gtk::Label {
    let label = muted(text);
    label.remove_css_class("description");
    label.add_css_class("error");
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_mirrors_the_helper_name_and_address_rules() {
        assert!(problem_with("Office_Jet.1", "ipp://192.0.2.1/ipp/print").is_none());
        assert!(problem_with("", "ipp://h/p").is_some());
        assert!(problem_with("-Office", "ipp://h/p").is_some());
        assert!(problem_with("Office Jet", "ipp://h/p").is_some());
        assert!(problem_with("Office", "").is_some());
        assert!(problem_with("Office", "file:/etc/shadow").is_some());
        assert!(problem_with("Office", "ipp://host print").is_some());
        assert!(problem_with("Office", "dnssd://x").is_none());
    }

    #[test]
    fn a_description_becomes_a_usable_queue_name() {
        assert_eq!(
            suggested_name("EPSON WorkForce Pro WF-4820"),
            "EPSON-WorkForce-Pro-WF-4820"
        );
        assert_eq!(suggested_name("  --  "), "Printer");
        assert_eq!(suggested_name("").len(), 7);
        assert_eq!(suggested_name("HP LaserJet 1020").len(), 16);
    }
}
