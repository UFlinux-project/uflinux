use adw::prelude::*;
use gtk::glib;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use uflinux_installer_core::*;

type Ui = Rc<RefCell<Installer>>;
enum Update {
    Disks(Result<Discovery, String>),
    Phase(String),
    Logs,
    Finished(Result<(), String>),
    ZoneTime(String, String),
}

struct Installer {
    wizard: Wizard,
    window: adw::ApplicationWindow,
    sidebar: gtk::Box,
    title: gtk::Label,
    page: gtk::Box,
    scroll: gtk::ScrolledWindow,
    back: gtk::Button,
    next: gtk::Button,
    footer: gtk::Box,
    error: gtk::Label,
    phase: gtk::Label,
    log: gtk::TextBuffer,
    loading: bool,
    runs: bool,
    sender: async_channel::Sender<Update>,
    pending_logs: std::sync::Arc<std::sync::Mutex<VecDeque<String>>>,
    zone_time: Option<gtk::Label>,
}

fn label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .build()
}

fn group(page: &gtk::Box) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    page.append(&group);
    group
}

fn text_row(group: &adw::PreferencesGroup, title: &str, subtitle: &str) {
    group.add(
        &adw::ActionRow::builder()
            .title(title)
            .subtitle(subtitle)
            .use_markup(false)
            .subtitle_selectable(true)
            .build(),
    );
}

fn choice(
    group: &adw::PreferencesGroup,
    title: &str,
    options: Vec<(String, String)>,
    selected: &str,
    cb: impl Fn(String) + 'static,
) {
    let labels: Vec<_> = options.iter().map(|(_, label)| label.as_str()).collect();
    let model = gtk::StringList::new(&labels);
    let row = adw::ComboRow::builder().title(title).model(&model).build();
    row.set_selected(
        options
            .iter()
            .position(|(id, _)| id == selected)
            .map_or(gtk::INVALID_LIST_POSITION, |i| i as u32),
    );
    row.connect_selected_notify(move |row| {
        if let Some((id, _)) = options.get(row.selected() as usize) {
            cb(id.clone());
        }
    });
    group.add(&row);
}

fn action(page: &gtk::Box, title: &str, callback: impl Fn() + 'static) -> gtk::Button {
    let button = gtk::Button::with_label(title);
    button.set_halign(gtk::Align::Start);
    button.connect_clicked(move |_| callback());
    page.append(&button);
    button
}

fn edit(ui: &Ui, step: usize, apply: impl FnOnce(&mut Wizard)) {
    let repaint_navigation = {
        let mut state = ui.borrow_mut();
        let before = (state.wizard.reached, state.wizard.czech);
        apply(&mut state.wizard);
        state.wizard.edit(step);
        if !state.error.text().is_empty() {
            state.error.set_text("");
        }
        before != (state.wizard.reached, state.wizard.czech)
    };
    if repaint_navigation {
        navigation(ui);
    }
}

fn navigation(ui: &Ui) {
    let state = ui.borrow();
    let w = &state.wizard;
    let tr = |key: &str| translate(key, w.czech);
    while let Some(child) = state.sidebar.first_child() {
        state.sidebar.remove(&child);
    }
    for (i, title) in STEPS.iter().enumerate() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let icon = gtk::Image::from_icon_name(if i < w.step {
            "object-select-symbolic"
        } else if i == w.step {
            "media-playback-start-symbolic"
        } else {
            "pan-end-symbolic"
        });
        row.append(&icon);
        row.append(&label(&tr(title)));
        row.add_css_class("installer-step");
        if i == w.step {
            row.add_css_class("installer-current");
        }
        if i > w.reached || i == w.step || w.step == 7 {
            state.sidebar.append(&row);
            continue;
        }
        let button = gtk::Button::builder().child(&row).build();
        button.add_css_class("flat");
        let link = Rc::downgrade(ui);
        button.connect_clicked(move |_| {
            let Some(ui) = link.upgrade() else {
                return;
            };
            if ui.borrow().wizard.step != i {
                ui.borrow_mut().wizard.step = i;
                render(&ui);
            }
        });
        state.sidebar.append(&button);
    }
    state.title.set_text(&tr(STEPS[w.step]));
    state.back.set_label(&tr("Back"));
    state.back.set_visible(w.step > 0 && w.step < 7);
    state
        .next
        .set_label(&tr(if w.step == 6 { "Install" } else { "Next" }));
    state.next.set_visible((1..7).contains(&w.step));
    state.footer.set_visible(w.step != 0);
}

fn refresh(ui: &Ui) {
    {
        let mut state = ui.borrow_mut();
        if state.loading {
            return;
        }
        state.loading = true;
    }
    let sender = ui.borrow().sender.clone();
    std::thread::spawn(move || {
        let _ = sender.send_blocking(Update::Disks(discover()));
    });
}

fn zone_time(sender: async_channel::Sender<Update>, zone: String) {
    std::thread::spawn(move || {
        let time = zones::local_time(&zone);
        let _ = sender.send_blocking(Update::ZoneTime(zone, time));
    });
}

fn timezone(ui: &Ui, page: &gtk::Box, czech: bool) {
    let tr = |s: &str| translate(s, czech);
    let map = gtk::DrawingArea::builder()
        .height_request(245)
        .hexpand(true)
        .build();
    map.add_css_class("installer-map");
    let link = Rc::downgrade(ui);
    map.set_draw_func(move |_, cr, width, height| {
        let (w, h) = (f64::from(width), f64::from(height));
        let to_screen = |x: f64, y: f64| ((x + 180.0) * w / 360.0, (90.0 - y) * h / 180.0);
        let dark = adw::StyleManager::default().is_dark();
        let base = if dark {
            (0.10, 0.16, 0.19)
        } else {
            (0.86, 0.92, 0.94)
        };
        let land = if dark {
            (0.25, 0.38, 0.41)
        } else {
            (0.60, 0.74, 0.71)
        };
        cr.set_source_rgb(base.0, base.1, base.2);
        let _ = cr.paint();
        cr.set_source_rgb(land.0, land.1, land.2);
        for ring in zones::land() {
            if let Some((first, rest)) = ring.split_first() {
                let (x, y) = to_screen(first.0, first.1);
                cr.move_to(x, y);
                for &(lon, lat) in rest {
                    let (x, y) = to_screen(lon, lat);
                    cr.line_to(x, y);
                }
                cr.close_path();
            }
        }
        let _ = cr.fill();
        if let Some(ui) = link.upgrade() {
            let state = ui.borrow();
            if let Some((lon, lat)) = zones::all()
                .iter()
                .find(|zone| zone.id == state.wizard.timezone)
                .and_then(|z| z.point)
            {
                let (x, y) = to_screen(lon, lat);
                cr.set_source_rgb(1.0, 1.0, 1.0);
                cr.arc(x, y, 7.0, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
                cr.set_source_rgb(0.13, 0.34, 0.7);
                cr.arc(x, y, 5.0, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
            }
        }
    });
    page.append(&map);
    let summary = label(&ui.borrow().wizard.timezone);
    summary.add_css_class("heading");
    page.append(&summary);
    ui.borrow_mut().zone_time = Some(summary.clone());
    zone_time(
        ui.borrow().sender.clone(),
        ui.borrow().wizard.timezone.clone(),
    );

    let search = gtk::SearchEntry::builder()
        .placeholder_text(tr("Find a city or time zone"))
        .build();
    page.append(&search);
    let model = gtk::StringList::new(&[]);
    let selection = gtk::SingleSelection::new(Some(model.clone()));
    selection.set_autoselect(false);
    selection.set_can_unselect(true);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let Some(item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let row = label("");
        row.set_margin_top(7);
        row.set_margin_bottom(7);
        row.set_margin_start(10);
        item.set_child(Some(&row));
    });
    factory.connect_bind(|_, object| {
        let Some(item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        if let (Some(row), Some(value)) = (
            item.child().and_downcast::<gtk::Label>(),
            item.item().and_downcast::<gtk::StringObject>(),
        ) {
            row.set_label(&value.string().replace('_', " "));
        }
    });
    let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
    list.add_css_class("boxed-list");
    let zone_scroll = gtk::ScrolledWindow::builder()
        .min_content_height(100)
        .max_content_height(175)
        .propagate_natural_height(true)
        .child(&list)
        .build();
    page.append(&zone_scroll);
    let populate = |model: &gtk::StringList, query: &str| {
        let names = zones::search(query)
            .map(|zone| zone.id.as_str())
            .collect::<Vec<_>>();
        model.splice(0, model.n_items(), &names);
    };
    populate(&model, "");
    if let Some(i) = zones::all()
        .iter()
        .position(|z| z.id == ui.borrow().wizard.timezone)
    {
        selection.set_selected(i as u32);
    }
    search.connect_search_changed({
        let model = model.clone();
        move |entry| populate(&model, &entry.text())
    });
    let select = {
        let link = Rc::downgrade(ui);
        let map = map.clone();
        move |zone: String| {
            let Some(ui) = link.upgrade() else {
                return;
            };
            if ui.borrow().wizard.timezone == zone {
                return;
            }
            edit(&ui, 3, |w| w.timezone = zone.clone());
            summary.set_text(&zone);
            map.queue_draw();
            zone_time(ui.borrow().sender.clone(), zone);
        }
    };
    list.connect_activate({
        let select = select.clone();
        let model = model.clone();
        move |_, index| {
            if let Some(zone) = model.string(index) {
                select(zone.into());
            }
        }
    });
    list.set_single_click_activate(true);
    let gesture = gtk::GestureClick::new();
    gesture.connect_released(move |gesture, _, x, y| {
        let Some(widget) = gesture.widget() else {
            return;
        };
        if let Some(zone) = zones::nearest(
            x / f64::from(widget.width()) * 360.0 - 180.0,
            90.0 - y / f64::from(widget.height()) * 180.0,
        ) {
            select(zone.id.clone());
            if let Some(i) = (0..model.n_items())
                .find(|&i| model.string(i).is_some_and(|s| s == zone.id.as_str()))
            {
                selection.set_selected(i);
            }
        }
    });
    map.add_controller(gesture);
}

fn storage(ui: &Ui, page: &gtk::Box, czech: bool) {
    let tr = |key: &str| translate(key, czech);
    let options = group(page);
    let load = ui.borrow().loading;
    action(
        page,
        &tr(if load {
            "Looking for disks…"
        } else {
            "Refresh drives"
        }),
        {
            let link = Rc::downgrade(ui);
            move || {
                if let Some(ui) = link.upgrade() {
                    refresh(&ui);
                }
            }
        },
    )
    .set_sensitive(!load);
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(3)
        .min_children_per_line(1)
        .column_spacing(10)
        .row_spacing(10)
        .homogeneous(true)
        .build();
    page.append(&flow);
    let disks = ui.borrow().wizard.discovery.disks.clone();
    let mut previous: Option<gtk::ToggleButton> = None;
    for disk in disks {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let icon = gtk::Image::from_icon_name("drive-harddisk-symbolic");
        icon.set_pixel_size(42);
        card.append(&icon);
        let title = label(
            disk.device
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Drive"),
        );
        title.set_halign(gtk::Align::Center);
        title.add_css_class("heading");
        card.append(&title);
        let info = format!(
            "{:.1} GiB · {}{}",
            disk.device.size as f64 / 1024_f64.powi(3),
            disk.device.path,
            disk.device
                .tran
                .as_ref()
                .map(|s| format!(" · {s}"))
                .unwrap_or_default()
        );
        let meta = label(&info);
        meta.set_halign(gtk::Align::Center);
        meta.add_css_class("dim-label");
        card.append(&meta);
        let button = gtk::ToggleButton::builder().child(&card).build();
        button.add_css_class("drive-card");
        if let Some(reason) = disk.unavailable {
            let message = label(&tr(&reason));
            message.add_css_class("warning");
            card.append(&message);
            button.set_sensitive(false);
        } else {
            if let Some(item) = &previous {
                button.set_group(Some(item));
            }
            previous = Some(button.clone());
            button.set_active(
                ui.borrow()
                    .wizard
                    .selected_disk()
                    .is_some_and(|selected| selected.fingerprint == disk.fingerprint),
            );
            let link = Rc::downgrade(ui);
            let path = disk.device.path;
            let fingerprint = disk.fingerprint;
            button.connect_toggled(move |button| {
                let Some(ui) = link.upgrade() else {
                    return;
                };
                if !button.is_active() {
                    let button = button.downgrade();
                    let weak = Rc::downgrade(&ui);
                    let fingerprint = fingerprint.clone();
                    glib::idle_add_local_once(move || {
                        if let (Some(button), Some(ui)) = (button.upgrade(), weak.upgrade()) {
                            let selected = ui
                                .borrow()
                                .wizard
                                .selected_disk()
                                .is_some_and(|disk| disk.fingerprint == fingerprint);
                            if selected {
                                button.set_active(true);
                            }
                        }
                    });
                    return;
                }
                edit(&ui, 4, |w| w.select_disk(path.clone(), fingerprint.clone()));
                if ui.borrow().wizard.prepared {
                    glib::idle_add_local_once(move || render(&ui));
                }
            });
        }
        flow.append(&button);
    }
    let state = ui.borrow();
    let w = &state.wizard;
    if w.discovery.disks.is_empty() && !state.loading {
        page.append(&label(&tr("No available disks found.")));
    }
    let link = Rc::downgrade(ui);
    choice(
        &options,
        &tr("Installation method"),
        vec![
            ("erase".into(), tr("Erase disk and install UFLinux")),
            ("prepared".into(), tr("Use prepared partitions")),
        ],
        if w.prepared { "prepared" } else { "erase" },
        move |value| {
            if let Some(ui) = link.upgrade() {
                edit(&ui, 4, |w| w.prepared = value == "prepared");
                glib::idle_add_local_once(move || render(&ui));
            }
        },
    );
    if w.prepared {
        for (root, title, value) in [
            (true, "Root partition", &w.root),
            (false, "Boot partition", &w.boot),
        ] {
            let partitions = w
                .selected_disk()
                .map(|disk| w.discovery.partitions(disk, root))
                .unwrap_or_default();
            let link = Rc::downgrade(ui);
            choice(
                &options,
                &tr(title),
                partitions
                    .into_iter()
                    .map(|p| {
                        (
                            p.path.clone(),
                            format!(
                                "{} · {} · {:.1} GiB",
                                p.path,
                                p.fstype.as_deref().unwrap_or(""),
                                p.size as f64 / 1024_f64.powi(3)
                            ),
                        )
                    })
                    .collect(),
                value,
                move |value| {
                    if let Some(ui) = link.upgrade() {
                        edit(
                            &ui,
                            4,
                            |w| if root { w.root = value } else { w.boot = value },
                        );
                    }
                },
            );
        }
    } else {
        let link = Rc::downgrade(ui);
        choice(
            &options,
            &tr("Root filesystem"),
            vec![("xfs".into(), "XFS".into()), ("f2fs".into(), "F2FS".into())],
            w.filesystem.name(),
            move |value| {
                if let Some(ui) = link.upgrade() {
                    edit(&ui, 4, |w| {
                        w.filesystem = if value == "f2fs" {
                            Filesystem::F2fs
                        } else {
                            Filesystem::Xfs
                        }
                    });
                }
            },
        );
    }
}

fn render(ui: &Ui) {
    let (page, step, czech) = {
        let mut state = ui.borrow_mut();
        while let Some(child) = state.page.first_child() {
            state.page.remove(&child);
        }
        state.scroll.vadjustment().set_value(0.0);
        state.error.set_text("");
        state.zone_time = None;
        (state.page.clone(), state.wizard.step, state.wizard.czech)
    };
    navigation(ui);
    let tr = |key: &str| translate(key, czech);
    let headline = label(&tr(if step == 0 {
        "Welcome to UFLinux"
    } else {
        STEPS[step]
    }));
    headline.add_css_class("title-1");
    page.append(&headline);
    match step {
        0 => {
            let link = Rc::downgrade(ui);
            choice(
                &group(&page),
                "Language / Jazyk",
                vec![
                    ("en".into(), "English".into()),
                    ("cs".into(), "Čeština".into()),
                ],
                if czech { "cs" } else { "en" },
                move |value| {
                    if let Some(ui) = link.upgrade() {
                        edit(&ui, 0, |w| w.czech = value == "cs");
                        glib::idle_add_local_once(move || render(&ui));
                    }
                },
            );
            let choices = gtk::FlowBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .homogeneous(true)
                .max_children_per_line(2)
                .column_spacing(14)
                .row_spacing(14)
                .build();
            for (install, title, description, icon) in [
                (
                    false,
                    "Try UFLinux",
                    "Explore the live desktop without installing UFLinux.",
                    "video-display-symbolic",
                ),
                (
                    true,
                    "Install UFLinux",
                    "Choose how to install UFLinux on this computer.",
                    "drive-harddisk-symbolic",
                ),
            ] {
                let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
                let image = gtk::Image::from_icon_name(icon);
                image.set_pixel_size(40);
                card.append(&image);
                let heading = gtk::Label::new(Some(&tr(title)));
                heading.add_css_class("title-3");
                card.append(&heading);
                let description = gtk::Label::builder()
                    .label(tr(description))
                    .wrap(true)
                    .max_width_chars(27)
                    .justify(gtk::Justification::Center)
                    .build();
                description.add_css_class("welcome-description");
                card.append(&description);
                let button = gtk::Button::builder().child(&card).build();
                button.update_property(&[gtk::accessible::Property::Label(&tr(title))]);
                button.add_css_class("welcome-choice");
                if install {
                    button.add_css_class("suggested-action");
                }
                let link = Rc::downgrade(ui);
                button.connect_clicked(move |_| {
                    let Some(ui) = link.upgrade() else {
                        return;
                    };
                    if install {
                        advance(&ui);
                    } else {
                        let window = ui.borrow().window.clone();
                        window.close();
                    }
                });
                choices.append(&button);
            }
            page.append(&choices);
        }
        1 => {
            let link = Rc::downgrade(ui);
            choice(
                &group(&page),
                &tr("Keyboard layout"),
                keyboard_choices(),
                &ui.borrow().wizard.keyboard,
                move |value| {
                    if let Some(ui) = link.upgrade() {
                        edit(&ui, 1, |w| w.keyboard = value);
                    }
                },
            );
        }
        2 => {
            page.append(&label(&tr("The signed installation media is used by default. Online packages require an existing connection.")));
            let link = Rc::downgrade(ui);
            choice(
                &group(&page),
                &tr("Installation source"),
                vec![
                    ("media".into(), tr("Signed installation media")),
                    ("online".into(), tr("Media and Alpine mirrors")),
                ],
                if ui.borrow().wizard.online {
                    "online"
                } else {
                    "media"
                },
                move |value| {
                    if let Some(ui) = link.upgrade() {
                        edit(&ui, 2, |w| w.online = value == "online");
                    }
                },
            );
        }
        3 => timezone(ui, &page, czech),
        4 => storage(ui, &page, czech),
        5 => {
            let form = group(&page);
            let state = ui.borrow();
            let account = &state.wizard.account;
            for (i, (title, value)) in [
                ("Your name", &account.name),
                ("Username", &account.user),
                ("Computer name", &account.hostname),
                ("Password", &account.password),
                ("Repeat password", &state.wizard.repeat),
            ]
            .into_iter()
            .enumerate()
            {
                let link = Rc::downgrade(ui);
                let changed = move |value| {
                    if let Some(ui) = link.upgrade() {
                        edit(&ui, 5, |w| match i {
                            0 => w.account.name = value,
                            1 => w.account.user = value,
                            2 => w.account.hostname = value,
                            3 => w.account.password = value,
                            _ => w.repeat = value,
                        });
                    }
                };
                if i < 3 {
                    let row = adw::EntryRow::builder()
                        .title(tr(title))
                        .text(value)
                        .build();
                    row.connect_changed(move |row| changed(row.text().into()));
                    form.add(&row);
                } else {
                    let row = adw::PasswordEntryRow::builder()
                        .title(tr(title))
                        .text(value)
                        .build();
                    row.connect_changed(move |row| changed(row.text().into()));
                    form.add(&row);
                }
            }
        }
        6 => {
            let state = ui.borrow();
            let summary = group(&page);
            if let Ok(rows) = state.wizard.review() {
                for (title, value) in rows {
                    text_row(&summary, &title, &value);
                }
            }
            let warning = label(&tr(if state.wizard.prepared {
                "Boot files and bootloader sectors may be replaced."
            } else {
                "All data on the selected disk will be erased."
            }));
            warning.add_css_class("warning");
            page.append(&warning);
            let acknowledge =
                gtk::CheckButton::with_label(&tr("I understand the listed disk changes"));
            acknowledge.set_active(state.wizard.acknowledgement);
            let link = Rc::downgrade(ui);
            acknowledge.connect_toggled(move |button| {
                if let Some(ui) = link.upgrade() {
                    ui.borrow_mut().wizard.acknowledgement = button.is_active();
                }
            });
            page.append(&acknowledge);
        }
        _ => {
            let state = ui.borrow();
            if state.phase.parent().is_none() {
                page.append(&state.phase);
            }
            let log = gtk::TextView::builder()
                .buffer(&state.log)
                .editable(false)
                .cursor_visible(false)
                .monospace(true)
                .build();
            let details = gtk::Expander::builder()
                .label(tr("Installation details"))
                .child(
                    &gtk::ScrolledWindow::builder()
                        .min_content_height(180)
                        .child(&log)
                        .build(),
                )
                .build();
            page.append(&details);
            if state.runs {
                page.prepend(&adw::Spinner::new());
            }
        }
    }
}

fn advance(ui: &Ui) {
    let request = {
        let mut state = ui.borrow_mut();
        if state.wizard.step < 6 {
            match state.wizard.next_step() {
                Ok(()) => {
                    drop(state);
                    render(ui);
                }
                Err(e) => state.error.set_text(&translate(&e, state.wizard.czech)),
            }
            return;
        }
        if state.wizard.step != 6 {
            return;
        }
        match state.wizard.request() {
            Ok(request) => {
                state.wizard.step = 7;
                state.wizard.account.password.clear();
                state.wizard.repeat.clear();
                state.runs = true;
                state
                    .phase
                    .set_text(&translate("Preparing storage", state.wizard.czech));
                request
            }
            Err(e) => {
                state.error.set_text(&translate(&e, state.wizard.czech));
                return;
            }
        }
    };
    render(ui);
    let sender = ui.borrow().sender.clone();
    let pending = ui.borrow().pending_logs.clone();
    std::thread::spawn(move || {
        let result = install(request, |event| {
            if event.event == "log" {
                let mut logs = pending.lock().expect("log buffer");
                let empty = logs.is_empty();
                if logs.len() >= 500 {
                    logs.pop_front();
                }
                logs.push_back(event.message);
                if empty {
                    let _ = sender.try_send(Update::Logs);
                }
            } else {
                let _ = sender.send_blocking(Update::Phase(event.message));
            }
        });
        let _ = sender.send_blocking(Update::Finished(result));
    });
}

fn build(app: &adw::Application) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 5);
    sidebar.add_css_class("installer-sidebar");
    let sidebar_panel = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let brand = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    brand.add_css_class("installer-brand");
    let logo = gtk::Image::from_icon_name("uflinux");
    logo.set_pixel_size(34);
    brand.append(&logo);
    let name = label("UFLinux");
    name.add_css_class("title-3");
    brand.append(&name);
    sidebar_panel.append(&brand);
    sidebar_panel.add_css_class("installer-sidebar-panel");
    sidebar_panel.append(
        &gtk::ScrolledWindow::builder()
            .child(&sidebar)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build(),
    );
    let split = adw::OverlaySplitView::builder()
        .sidebar(&sidebar_panel)
        .content(&content)
        .min_sidebar_width(210.0)
        .max_sidebar_width(244.0)
        .show_sidebar(true)
        .build();
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Install UFLinux")
        .default_width(960)
        .default_height(680)
        .content(&split)
        .build();
    let breakpoint = adw::Breakpoint::new(
        adw::BreakpointCondition::parse("max-width: 700px").expect("valid breakpoint"),
    );
    breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
    breakpoint.add_setter(&split, "show-sidebar", Some(&false.to_value()));
    window.add_breakpoint(breakpoint);
    let title = label("");
    title.add_css_class("heading");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    let menu = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .tooltip_text("Steps")
        .build();
    split
        .bind_property("show-sidebar", &menu, "active")
        .bidirectional()
        .sync_create()
        .build();
    split
        .bind_property("collapsed", &menu, "visible")
        .sync_create()
        .build();
    let compact_logo = gtk::Image::from_icon_name("uflinux");
    compact_logo.set_pixel_size(26);
    split
        .bind_property("collapsed", &compact_logo, "visible")
        .sync_create()
        .build();
    header.pack_start(&compact_logo);
    header.pack_start(&menu);
    content.append(&header);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 16);
    page.add_css_class("installer-page");
    let clamp = adw::Clamp::builder().maximum_size(880).child(&page).build();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&clamp)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    content.append(&scroll);
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    footer.add_css_class("installer-footer");
    let back = gtk::Button::with_label("Back");
    let next = gtk::Button::with_label("Next");
    next.add_css_class("suggested-action");
    let error = label("");
    error.set_hexpand(true);
    error.add_css_class("error");
    footer.append(&back);
    footer.append(&error);
    footer.append(&next);
    content.append(&footer);
    let (sender, receiver) = async_channel::unbounded();
    let ui = Rc::new(RefCell::new(Installer {
        wizard: Wizard::default(),
        window: window.clone(),
        sidebar,
        title,
        page,
        scroll,
        back: back.clone(),
        next: next.clone(),
        footer,
        error,
        phase: label(""),
        log: gtk::TextBuffer::new(None),
        loading: false,
        runs: false,
        sender,
        pending_logs: Default::default(),
        zone_time: None,
    }));
    back.connect_clicked({
        let link = Rc::downgrade(&ui);
        move |_| {
            if let Some(ui) = link.upgrade() {
                let step = ui.borrow().wizard.step;
                if step > 0 && step < 7 {
                    ui.borrow_mut().wizard.step -= 1;
                    render(&ui);
                }
            }
        }
    });
    next.connect_clicked({
        let link = Rc::downgrade(&ui);
        move |_| {
            if let Some(ui) = link.upgrade() {
                advance(&ui);
            }
        }
    });
    window.connect_close_request({
        let link = Rc::downgrade(&ui);
        move |win| {
            if let Some(ui) = link.upgrade() {
                let state = ui.borrow();
                if state.runs {
                    win.set_visible(false);
                    return glib::Propagation::Stop;
                }
                state.sender.close();
            }
            glib::Propagation::Proceed
        }
    });
    let status = Rc::downgrade(&ui);
    window.connect_destroy(move |_| {
        if let Some(ui) = status.upgrade() {
            ui.borrow().sender.close();
        }
    });
    glib::spawn_future_local({
        let ui = ui.clone();
        async move {
            while let Ok(update) = receiver.recv().await {
                match update {
                    Update::Disks(result) => {
                        let mut state = ui.borrow_mut();
                        state.loading = false;
                        let step = state.wizard.step;
                        let error = result.as_ref().err().cloned();
                        state.wizard.update_disks(result.unwrap_or_default());
                        let rerender = state.wizard.step != step || step == 4;
                        drop(state);
                        if rerender {
                            render(&ui);
                        }
                        if let Some(e) = error {
                            let state = ui.borrow();
                            state.error.set_text(&translate(&e, state.wizard.czech));
                        }
                    }
                    Update::Phase(phase) => {
                        let state = ui.borrow();
                        state.phase.set_text(&translate(&phase, state.wizard.czech));
                    }
                    Update::Logs => {
                        let weak = Rc::downgrade(&ui);
                        glib::timeout_add_local_once(
                            std::time::Duration::from_millis(60),
                            move || {
                                if let Some(ui) = weak.upgrade() {
                                    let state = ui.borrow();
                                    let lines = state
                                        .pending_logs
                                        .lock()
                                        .expect("log buffer")
                                        .drain(..)
                                        .collect::<Vec<_>>();
                                    state.log.insert(
                                        &mut state.log.end_iter(),
                                        &(lines.join("\n") + "\n"),
                                    );
                                    let excess = state.log.line_count().saturating_sub(501);
                                    if excess > 0 {
                                        if let Some(mut end) = state.log.iter_at_line(excess) {
                                            state.log.delete(&mut state.log.start_iter(), &mut end);
                                        }
                                    }
                                }
                            },
                        );
                    }
                    Update::Finished(result) => {
                        let czech = ui.borrow().wizard.czech;
                        {
                            let mut state = ui.borrow_mut();
                            state.runs = false;
                            state.phase.set_text(&translate(
                                if result.is_ok() {
                                    "Installation complete"
                                } else {
                                    "Installation failed. The target may be incomplete."
                                },
                                czech,
                            ));
                        }
                        render(&ui);
                        let state = ui.borrow();
                        match result {
                            Err(e) => state.error.set_text(&translate(&e, czech)),
                            Ok(()) => {
                                let window = state.window.downgrade();
                                action(&state.page, &translate("Restart now", czech), {
                                    let weak = Rc::downgrade(&ui);
                                    move || {
                                        if let Err(e) = reboot() {
                                            if let Some(ui) = weak.upgrade() {
                                                ui.borrow().error.set_text(&e.to_string());
                                            }
                                        }
                                    }
                                })
                                .add_css_class("suggested-action");
                                action(
                                    &state.page,
                                    &translate("Continue live session", czech),
                                    move || {
                                        if let Some(window) = window.upgrade() {
                                            window.close();
                                        }
                                    },
                                );
                            }
                        }
                        state.window.present();
                    }
                    Update::ZoneTime(zone, time) => {
                        let state = ui.borrow();
                        if state.wizard.timezone == zone {
                            if let Some(label) = &state.zone_time {
                                label.set_text(&format!("{zone}  ·  {time}"));
                            }
                        }
                    }
                }
            }
        }
    });
    render(&ui);
    window.present();
    refresh(&ui);
    std::thread::spawn(|| {
        zones::all();
        zones::land();
    });
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id("org.uflinux.Installer")
        .build();
    app.connect_startup(|_| {
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("installer.css"));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
    app.connect_activate(|app| {
        if let Some(window) = app.windows().first() {
            window.present();
        } else {
            build(app);
        }
    });
    app.run()
}
