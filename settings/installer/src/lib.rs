#[path = "../../shared/ai_wizard.rs"]
mod ai_wizard;
mod app;
#[path = "../../shared/append.rs"]
mod append;
mod connectivity;
#[path = "../../shared/gallery.rs"]
mod gallery;
mod keymap;
#[path = "../../shared/locale_ui.rs"]
mod locale_ui;
#[path = "../../shared/metrics.rs"]
mod metrics;
#[path = "../../shared/pages/network.rs"]
mod network_page;
mod oobe;
mod session;
#[path = "../../app/src/widgets.rs"]
mod widgets;
use session::ConnectionPage;
mod software;
#[path = "../../shared/timezone_ui.rs"]
mod timezone_ui;
use adw::prelude::*;
use gtk::glib;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use uflinux_installer_core::*;

type Ui = Rc<RefCell<Installer>>;
enum Update {
    Link(connectivity::Link),
    ConnectAttempt(bool),
    SignedIn(bool),
    Disks(Result<Discovery, String>),
    Phase(Event),
    Network(u64, Software),
    Sizes(Sizes),
    Logs,
    Finished(Result<(), String>),
    ZoneTime(String, String),
}

struct Installer {
    keymap: keymap::Keymap,
    live: Option<std::path::PathBuf>,
    connection_page: Option<ConnectionPage>,
    connect: gtk::Button,
    live_desktop: bool,
    setup: oobe::Setup,
    wizard: Wizard,
    // While Use defaults is on, the wizard holds the values to install
    // and this keeps the user's last custom selection for switching back.
    saved_customization: Option<Personalization>,
    window: adw::ApplicationWindow,
    sidebar: gtk::Box,
    sidebar_toggle: gtk::ToggleButton,
    page: gtk::Box,
    scroll: gtk::ScrolledWindow,
    back: gtk::Button,
    next: gtk::Button,
    footer: gtk::Box,
    error: gtk::Label,
    phase: gtk::Label,
    connectivity: connectivity::Connectivity,
    network_wake: Option<glib::SourceId>,
    network_observer: Option<Rc<settings_core::connman::Client>>,
    software_view: software::View,
    review_ack: Option<gtk::CheckButton>,
    sizing: bool,
    bar: gtk::ProgressBar,
    detail: gtk::Label,
    stages: gtk::Label,
    skipped: Vec<String>,
    network_transfer_failed: bool,
    reply: Option<std::sync::mpsc::Sender<bool>>,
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

impl Installer {
    fn embedded_network(&self) -> bool {
        self.live.is_some() || self.wizard.mode == Mode::FirstBoot
    }

    fn on_network(&self) -> bool {
        self.connection_page.is_some()
            || (self.wizard.mode == Mode::FirstBoot && self.wizard.step == 3)
    }

    fn on_software_page(&self) -> bool {
        self.wizard.step == 5 && !self.on_network()
    }

    fn watches_connectivity(&self) -> bool {
        self.on_network()
            || matches!(self.wizard.step, 5 | 6)
            || (!self.embedded_network() && self.wizard.step == 0)
    }
}

fn blocks_forward(state: &Installer) -> bool {
    use connectivity::Status::{Checking, Connecting};
    matches!(state.connectivity.status(), Checking | Connecting)
        && (state.on_network()
            || state.wizard.step == 6
            || (state.on_software_page() && !state.wizard.suites.is_empty()))
}

fn forward(state: &Installer) {
    let w = &state.wizard;
    let setup = w.mode == Mode::FirstBoot;
    let label = if state.on_network() {
        match state.connectivity.status() {
            connectivity::Status::Offline => mark("Continue offline"),
            _ if setup || state.connection_page == Some(ConnectionPage::Detour) => mark("Continue"),
            _ => mark("Next"),
        }
    } else {
        match w.step {
            6 if setup => APPLY,
            6 => install_msg("Install"),
            7 if setup => START,
            _ if setup => CONTINUE,
            _ => mark("Next"),
        }
    };
    state.next.set_label(&translate(label, w.language));
    state.next.set_sensitive(
        !state.runs
            && !blocks_forward(state)
            && (state.on_network() || w.step != 6 || setup || w.acknowledgement),
    );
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
        let before = (state.wizard.reached, state.wizard.language);
        apply(&mut state.wizard);
        state.wizard.edit(step);
        if !state.error.text().is_empty() {
            state.error.set_text("");
        }
        before != (state.wizard.reached, state.wizard.language)
    };
    if repaint_navigation {
        navigation(ui);
    }
}

fn navigation(ui: &Ui) {
    let state = ui.borrow();
    let w = &state.wizard;
    let tr = |key: &str| translate(key, w.language);
    while let Some(child) = state.sidebar.first_child() {
        state.sidebar.remove(&child);
    }
    if w.mode == Mode::FirstBoot {
        return oobe::navigation(&state);
    }
    let kiosk = state.live.is_some();
    let connecting = state.connection_page.is_some();
    if kiosk {
        state
            .connect
            .set_tooltip_text(Some(&tr(install_msg("Connect to a network"))));
        state
            .connect
            .set_sensitive(!state.runs && !connecting && w.step != 7);
    }
    if state.live_desktop {
        state
            .connect
            .set_tooltip_text(Some(&tr(install_msg("Connect to a network"))));
        state.connect.set_sensitive(!state.runs && w.step != 7);
    }
    session::power(&state);
    // Network is inserted before storage in the graphical live session only.
    let steps = w.steps().iter().flat_map(|&step| {
        let network = step == 3 && kiosk && w.mode == Mode::Standard;
        network
            .then_some((step, true))
            .into_iter()
            .chain([(step, false)])
    });
    for (i, network) in steps {
        let current = if connecting {
            network
        } else {
            i == w.step && !network
        };
        let title = if network {
            install_msg("Network")
        } else {
            w.title(i)
        };
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let icon =
            gtk::Image::from_icon_name(if i < w.step || (network && !connecting && w.step >= 3) {
                "object-select-symbolic"
            } else if current {
                "media-playback-start-symbolic"
            } else {
                "pan-end-symbolic"
            });
        row.append(&icon);
        row.append(&label(&tr(title)));
        row.add_css_class("installer-step");
        if current {
            row.add_css_class("installer-current");
        }
        if i > w.reached || current || w.step == 7 || connecting {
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
            if network {
                session::connect(&ui, ConnectionPage::BeforeStorage);
            } else if ui.borrow().wizard.step != i {
                ui.borrow_mut().wizard.step = i;
                ui.borrow_mut().setup.personalize = false;
                if matches!(i, 5 | 6) || (i == 0 && !kiosk) {
                    software::probe(&ui);
                }
                render(&ui);
            }
        });
        state.sidebar.append(&button);
    }
    state
        .window
        .set_title(Some(&tr(install_msg("Install UFlinux"))));
    state.back.set_label(&tr("Back"));
    forward(&state);
    if connecting {
        state.back.set_visible(true);
        state.next.set_visible(true);
        state.footer.set_visible(true);
        return;
    }
    state.back.set_visible(w.step > 0 && w.step < 7);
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

fn timezone(ui: &Ui, page: &gtk::Box, language: Language) {
    let tr = |s: &str| translate(s, language);
    let map = gtk::DrawingArea::builder()
        .height_request(if ui.borrow().wizard.mode == Mode::FirstBoot {
            160
        } else {
            245
        })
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
            edit(&ui, 2, |w| w.timezone = zone.clone());
            summary.set_text(&zone);
            map.queue_draw();
            zone_time(ui.borrow().sender.clone(), zone);
        }
    };
    let picker = timezone_ui::Picker::new(page, &ui.borrow().wizard.timezone, &tr, select.clone());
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
            picker.select(&zone.id);
        }
    });
    map.add_controller(gesture);
}

fn storage(ui: &Ui, page: &gtk::Box, language: Language) {
    let tr = |key: &str| translate(key, language);
    let regional = ui.borrow().wizard.preferences();
    let options = group(page);
    let load = ui.borrow().loading;
    action(
        page,
        &tr(if load {
            install_msg("Looking for disks…")
        } else {
            install_msg("Refresh drives")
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
                .unwrap_or(&tr(install_msg("Disk"))),
        );
        title.set_halign(gtk::Align::Center);
        title.add_css_class("heading");
        card.append(&title);
        let info = format!(
            "{} GiB · {}{}",
            gib(disk.device.size, regional.formats()),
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
        // The disk path and size must also identify this control to screen readers.
        button.update_property(&[gtk::accessible::Property::Label(&format!(
            "{} · {info}",
            title.text()
        ))]);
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
                edit(&ui, 3, |w| w.select_disk(path.clone(), fingerprint.clone()));
            });
        }
        flow.append(&button);
    }
    let state = ui.borrow();
    let w = &state.wizard;
    if w.discovery.disks.is_empty() && !state.loading {
        page.append(&label(&tr(install_msg("No available disks found."))));
    }
    options.add(&label(&tr(install_msg("Erase disk and install UFlinux"))));
}

fn locale_choice(ui: &Ui, page: &gtk::Box, kind: Kind, language: Language) {
    let weak = Rc::downgrade(ui);
    let p = ui.borrow().wizard.preferences();
    locale_ui::row(
        page,
        kind,
        &p,
        language.locale,
        catalog_domain(),
        Rc::new(move |s| translate(s, language)),
        move |id| {
            if let Some(ui) = weak.upgrade() {
                edit(&ui, if kind == Kind::Display { 0 } else { 1 }, |w| {
                    w.select(kind, &id)
                });
                glib::idle_add_local_once(move || keymap::sync(&ui));
            }
        },
    );
}

fn render(ui: &Ui) {
    let (page, step, language) = {
        let mut state = ui.borrow_mut();
        let steps = translate(install_msg("Steps"), state.wizard.language);
        state.sidebar_toggle.set_tooltip_text(Some(&steps));
        state
            .sidebar_toggle
            .update_property(&[gtk::accessible::Property::Label(&steps)]);
        if state.wizard.mode == Mode::FirstBoot {
            oobe::page(&mut state);
        }
        while let Some(child) = state.page.first_child() {
            state.page.remove(&child);
        }
        state.scroll.vadjustment().set_value(0.0);
        state.error.set_text("");
        state.zone_time = None;
        state.software_view = software::View::default();
        state.review_ack = None;
        (state.page.clone(), state.wizard.step, state.wizard.language)
    };
    navigation(ui);
    app::set_language(language);
    let tr = |key: &str| translate(key, language);
    let setup = ui.borrow().wizard.mode == Mode::FirstBoot;
    let kiosk = ui.borrow().live.is_some();
    let connecting = ui.borrow().connection_page.is_some();
    if kiosk {
        page.set_valign(if step == 0 && !connecting {
            gtk::Align::Center
        } else {
            gtk::Align::Fill
        });
    }
    if connecting {
        if setup {
            oobe::heading(&ui.borrow());
        } else {
            let title = label(&tr(install_msg("Connect to a network")));
            title.add_css_class("title-1");
            page.append(&title);
            page.append(&label(&tr(NETWORK_NOTE)));
        }
        session::network(ui, &page);
        return;
    }
    if setup {
        oobe::heading(&ui.borrow());
    } else {
        let headline = label(&tr(if step == 4 && ui.borrow().setup.personalize {
            mark("Personalize your desktop")
        } else if step == 0 {
            mark("Welcome to UFlinux")
        } else {
            STEPS[step]
        }));
        headline.add_css_class("title-1");
        if kiosk && step == 0 {
            headline.set_xalign(0.5);
            headline.set_margin_bottom(8);
        }
        page.append(&headline);
    }
    match step {
        0 => {
            locale_choice(ui, &page, Kind::Display, language);
            if language.fallback(catalog_domain()) {
                page.append(&label(&tr(if setup {
                    setup_msg("Setup will continue in English. Your desktop will use the selected language.")
                } else {
                    install_msg("The installer will use English. Your selected language will be installed.")
                })));
            }
            if setup {
                return;
            }
            if kiosk {
                locale_choice(ui, &page, Kind::Keyboard, language);
            }
            let choices = gtk::FlowBox::builder()
                .min_children_per_line(1)
                .selection_mode(gtk::SelectionMode::None)
                .homogeneous(true)
                .max_children_per_line(2)
                .column_spacing(14)
                .row_spacing(14)
                .build();
            for (install, title, description, icon) in [
                (
                    false,
                    install_msg("Try UFlinux"),
                    install_msg("Explore the live desktop without installing UFlinux."),
                    "video-display-symbolic",
                ),
                (
                    true,
                    install_msg("Install UFlinux"),
                    install_msg("Choose how to install UFlinux on this computer."),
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
                        ui.borrow_mut().wizard.choose_install(Mode::Standard);
                        if kiosk {
                            refresh(&ui);
                        }
                        advance(&ui);
                    } else {
                        session::desktop(&ui);
                    }
                });
                choices.append(&button);
            }
            page.append(&choices);
            let oem = adw::ActionRow::builder()
                .title(tr(OEM))
                .subtitle(tr(OEM_NOTE))
                .activatable(true)
                .build();
            oem.add_prefix(&gtk::Image::from_icon_name("computer-symbolic"));
            oem.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let weak = Rc::downgrade(ui);
            oem.connect_activated(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.borrow_mut().wizard.choose_install(Mode::Oem);
                    if kiosk {
                        refresh(&ui);
                    }
                    advance(&ui);
                }
            });
            group(&page).add(&oem);
            if !kiosk {
                software::notice(ui, &page);
            }
        }
        1 if setup && ui.borrow().setup.keyboard => {
            locale_choice(ui, &page, Kind::Keyboard, language);
            page.append(&locale_ui::keyboard_test_entry(&tr));
        }
        1 => {
            locale_choice(ui, &page, Kind::Region, language);
            let p = ui.borrow().wizard.preferences();
            let translate: locale_ui::Translate = Rc::new(move |s| translate(s, language));
            locale_ui::preview(&page, p.formats(), &translate);
            if !setup {
                locale_choice(ui, &page, Kind::Keyboard, language);
                if kiosk {
                    page.append(&locale_ui::keyboard_test_entry(&tr));
                }
            }
        }
        2 => timezone(ui, &page, language),
        3 if setup => session::network(ui, &page),
        3 => storage(ui, &page, language),
        4 if ui.borrow().setup.personalize => personalize(ui, &page, language),
        4 => {
            let form = group(&page);
            let state = ui.borrow();
            let account = &state.wizard.account;
            let username = adw::EntryRow::new();
            for (i, (title, value)) in [
                (mark("Your name"), &account.name),
                (mark("Username"), &account.user),
                (mark("Computer name"), &account.hostname),
                (mark("Password"), &account.password),
                (mark("Repeat password"), &state.wizard.repeat),
            ]
            .into_iter()
            .enumerate()
            {
                let link = Rc::downgrade(ui);
                let changed = move |value| {
                    if let Some(ui) = link.upgrade() {
                        edit(&ui, 4, |w| match i {
                            0 => w.account.name = value,
                            1 => w.account.user = value,
                            2 => w.account.hostname = value,
                            3 => {
                                if w.account.password != value && !w.ai.sealed.is_empty() {
                                    w.ai = Default::default();
                                }
                                w.account.password = value
                            }
                            _ => w.repeat = value,
                        });
                    }
                };
                if i < 3 {
                    let row = if i == 1 {
                        username.clone()
                    } else {
                        adw::EntryRow::new()
                    };
                    row.set_title(&tr(title));
                    row.set_text(value);
                    if setup && i == 0 {
                        let username = username.clone();
                        let previous = RefCell::new(suggested_user(value));
                        row.connect_changed(move |row| {
                            let suggestion = suggested_user(&row.text());
                            if username.text().is_empty()
                                || username.text().as_str() == previous.borrow().as_str()
                            {
                                username.set_text(&suggestion);
                            }
                            previous.replace(suggestion);
                        });
                    }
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
        5 => software::cards(ui, &page),
        6 => {
            if !setup || !ui.borrow().wizard.suites.is_empty() {
                software::notice(ui, &page);
            }
            software::review(ui, &page);
            if setup {
                return;
            }
            let mut state = ui.borrow_mut();
            if state.wizard.mode == Mode::Standard {
                page.append(&label(&tr(NETWORK_TRANSFER)));
            }
            let warning = label(&tr(install_msg(
                "All data on the selected disk will be erased.",
            )));
            warning.add_css_class("warning");
            page.append(&warning);
            let acknowledge = gtk::CheckButton::with_label(&tr(install_msg(
                "I understand the listed disk changes",
            )));
            acknowledge.set_active(state.wizard.acknowledgement);
            let link = Rc::downgrade(ui);
            acknowledge.connect_toggled(move |button| {
                if let Some(ui) = link.upgrade() {
                    let mut state = ui.borrow_mut();
                    state.wizard.acknowledgement = button.is_active();
                    forward(&state);
                }
            });
            page.append(&acknowledge);
            state.review_ack = Some(acknowledge);
        }
        _ => {
            let state = ui.borrow();
            if setup && state.setup.done {
                if !state.skipped.is_empty() {
                    page.append(&label(&format!(
                        "{} · {}",
                        tr(SKIPPED),
                        state.skipped.join(", ")
                    )));
                }
                return;
            }
            if state.phase.parent().is_none() {
                page.append(&state.phase);
            }
            state.bar.add_css_class("install-progress");
            state.stages.add_css_class("install-stages");
            state.detail.add_css_class("dim-label");
            page.append(&state.bar);
            page.append(&state.detail);
            page.append(&state.stages);
            if state.network_transfer_failed {
                let warning = label(&tr(NETWORK_TRANSFER_FAILED));
                warning.add_css_class("warning");
                page.append(&warning);
            }
            if !state.skipped.is_empty() {
                let warning = label(&format!("{} · {}", tr(SKIPPED), state.skipped.join(", ")));
                warning.add_css_class("warning");
                page.append(&warning);
            }
            if setup {
                return;
            }
            let log = gtk::TextView::builder()
                .buffer(&state.log)
                .editable(false)
                .cursor_visible(false)
                .monospace(true)
                .build();
            let details = gtk::Expander::builder()
                .label(tr(install_msg("Installation details")))
                .child(
                    &gtk::ScrolledWindow::builder()
                        .min_content_height(180)
                        .child(&log)
                        .build(),
                )
                .build();
            page.append(&details);
        }
    }
}

fn advance(ui: &Ui) {
    if blocks_forward(&ui.borrow()) {
        return;
    }
    if session::return_from_network(ui, false) {
        return;
    }
    let request = {
        let mut state = ui.borrow_mut();
        if state.wizard.mode == Mode::FirstBoot {
            if state.setup.done {
                drop(state);
                return oobe::sign_in(ui);
            }
            if state.wizard.step == 0 && state.setup.lock.is_none() {
                match claim() {
                    Ok(file) => state.setup.lock = Some(file),
                    Err(e) => {
                        state.error.set_text(&translate(&e, state.wizard.language));
                        return;
                    }
                }
            }
            if state.wizard.step == 1 && !state.setup.keyboard {
                state.setup.keyboard = true;
                drop(state);
                keymap::sync(ui);
                return;
            }
            if state.wizard.step == 3 {
                session::leave_network(&mut state);
            }
        }
        if state.wizard.step == 4 && !state.setup.personalize && state.wizard.validate(4).is_ok() {
            state.setup.personalize = true;
            drop(state);
            render(ui);
            return;
        }
        state.setup.personalize = false;
        if state.wizard.step < 6 {
            match state.wizard.next_step() {
                Ok(()) => {
                    if state.live.is_some()
                        && state.wizard.mode == Mode::Standard
                        && state.wizard.step == 3
                    {
                        drop(state);
                        return session::connect(ui, ConnectionPage::BeforeStorage);
                    }
                    let refresh = matches!(state.wizard.step, 5 | 6)
                        || (state.wizard.mode == Mode::FirstBoot && state.wizard.step == 3);
                    drop(state);
                    if refresh {
                        software::probe(ui);
                    }
                    render(ui);
                }
                Err(e) => state.error.set_text(&translate(&e, state.wizard.language)),
            }
            return;
        }
        if state.wizard.step != 6 {
            return;
        }
        match state.wizard.submission() {
            Ok(request) => {
                state.wizard.step = 7;
                if state.wizard.mode != Mode::FirstBoot {
                    state.wizard.account.password.clear();
                }
                state.wizard.repeat.clear();
                state.runs = true;
                state.network_transfer_failed = false;
                software::progress(&state, &Progress::default());
                state.phase.set_text(&translate(
                    if state.wizard.mode == Mode::FirstBoot {
                        setup_msg("Getting ready")
                    } else {
                        install_msg("Preparing storage")
                    },
                    state.wizard.language,
                ));
                request
            }
            Err(e) => {
                state.error.set_text(&translate(&e, state.wizard.language));
                return;
            }
        }
    };
    render(ui);
    let (sender, pending, language) = {
        let state = ui.borrow();
        (
            state.sender.clone(),
            state.pending_logs.clone(),
            state.wizard.language,
        )
    };
    let (reply, replies) = std::sync::mpsc::channel();
    ui.borrow_mut().reply = Some(reply);
    std::thread::spawn(move || {
        let result = install(
            request,
            |event| {
                if event.event == "log" {
                    let mut logs = pending.lock().expect("log buffer");
                    let empty = logs.is_empty();
                    if logs.len() >= 500 {
                        logs.pop_front();
                    }
                    logs.push_back(translate(&event.message, language));
                    if empty {
                        let _ = sender.try_send(Update::Logs);
                    }
                } else {
                    let _ = sender.send_blocking(Update::Phase(event));
                }
            },
            replies,
        );
        let _ = sender.send_blocking(Update::Finished(result));
    });
}

fn build(
    app: &adw::Application,
    first: bool,
    live: Option<std::path::PathBuf>,
    keymap: keymap::Keymap,
) -> Ui {
    let kiosk = live.is_some();
    let live_desktop = !kiosk && !first && std::path::Path::new("/run/uflinux-live").is_file();
    let setup = oobe::Setup::default();
    let view = adw::ToolbarView::new();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    if !first {
        view.set_content(Some(&content));
    }
    let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 5);
    sidebar.add_css_class("installer-sidebar");
    let sidebar_panel = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let brand = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    brand.add_css_class("installer-brand");
    let logo = gtk::Image::from_icon_name("uflinux");
    logo.set_pixel_size(34);
    brand.append(&logo);
    let name = label("UFlinux");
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
        .content(&view)
        .min_sidebar_width(settings_core::desktop::SIDEBAR_MIN)
        .max_sidebar_width(settings_core::desktop::SIDEBAR_MAX)
        .show_sidebar(true)
        .build();
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(install_msg("Install UFlinux"))
        .default_width(960)
        .default_height(680)
        .build();
    let breakpoint = adw::Breakpoint::new(
        adw::BreakpointCondition::parse(settings_core::desktop::COMPACT_WIDTH)
            .expect("valid breakpoint"),
    );
    breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
    breakpoint.add_setter(&split, "show-sidebar", Some(&false.to_value()));
    if kiosk {
        let panel = adw::BreakpointBin::builder()
            .width_request(320)
            .height_request(300)
            .child(&split)
            .build();
        panel.add_breakpoint(breakpoint);
        oobe::frame(&window, &panel, 960);
    } else if !first {
        window.set_content(Some(&split));
        window.add_breakpoint(breakpoint);
    }
    let header = adw::HeaderBar::new();
    let menu = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .build();
    if !first {
        let sidebar_action = gtk::gio::SimpleAction::new("sidebar", None);
        let target = split.downgrade();
        sidebar_action.connect_activate(move |_, _| {
            if let Some(split) = target.upgrade() {
                if split.is_collapsed() {
                    split.set_show_sidebar(!split.shows_sidebar());
                } else if let Some(sidebar) = split.sidebar() {
                    sidebar.child_focus(gtk::DirectionType::TabForward);
                }
            }
        });
        window.add_action(&sidebar_action);
        app.set_accels_for_action("win.sidebar", &["F9"]);
    }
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
    let connect = gtk::Button::from_icon_name("network-wireless-symbolic");
    if !first {
        setup.power.set_icon_name("system-shutdown-symbolic");
        header.pack_end(&setup.power);
    }
    if let Some(dir) = &live {
        header.set_show_start_title_buttons(false);
        header.set_show_end_title_buttons(false);
        header.pack_end(&connect);
        session::first_frame(&window, Some(dir.clone()));
    } else if first {
        session::first_frame(&window, None);
    } else if live_desktop {
        header.pack_end(&connect);
    }
    view.add_top_bar(&header);
    let page = gtk::Box::new(gtk::Orientation::Vertical, 16);
    page.add_css_class("installer-page");
    let clamp = adw::Clamp::builder().maximum_size(880).build();
    if first {
        setup
            .stack
            .set_transition_duration(settings_core::desktop::PAGE_TRANSITION_MS);
        setup
            .stack
            .connect_transition_running_notify(oobe::prune_pages);
        setup.stack.set_vhomogeneous(false);
        setup.stack.set_hhomogeneous(false);
        clamp.set_child(Some(&setup.stack));
        oobe::shell(&window, &content, &setup);
    } else {
        clamp.set_child(Some(&page));
    }
    let scroll = gtk::ScrolledWindow::builder()
        .child(&clamp)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    content.append(&scroll);
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    footer.add_css_class("installer-footer");
    let back = gtk::Button::with_label(mark("Back"));
    let next = gtk::Button::with_label(mark("Next"));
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
        keymap,
        live,
        connection_page: None,
        connect: connect.clone(),
        live_desktop,
        wizard: if first {
            Wizard::first_boot()
        } else {
            Wizard::default()
        },
        setup,
        saved_customization: Some(Personalization::default()),
        window: window.clone(),
        sidebar,
        sidebar_toggle: menu,
        page,
        scroll,
        back: back.clone(),
        next: next.clone(),
        footer,
        error,
        phase: label(""),
        connectivity: Default::default(),
        network_wake: None,
        network_observer: None,
        software_view: Default::default(),
        review_ack: None,
        sizing: false,
        bar: gtk::ProgressBar::builder().show_text(true).build(),
        detail: label(""),
        stages: label(""),
        skipped: Vec::new(),
        network_transfer_failed: false,
        reply: None,
        log: gtk::TextBuffer::new(None),
        loading: false,
        runs: false,
        sender,
        pending_logs: Default::default(),
        zone_time: None,
    }));
    if kiosk {
        let link = Rc::downgrade(&ui);
        connect.connect_clicked(move |_| {
            if let Some(ui) = link.upgrade() {
                session::connect(&ui, ConnectionPage::Detour);
            }
        });
    }
    if live_desktop {
        let link = Rc::downgrade(&ui);
        connect.connect_clicked(move |_| {
            if let Some(ui) = link.upgrade() {
                session::desktop_network(&ui);
            }
        });
    }
    if !kiosk && !first {
        let link = Rc::downgrade(&ui);
        window.connect_is_active_notify(move |window| {
            if window.is_active()
                && let Some(ui) = link.upgrade()
            {
                let retry = !ui.borrow().runs;
                if retry {
                    software::retry(&ui);
                }
            }
        });
    }
    back.connect_clicked({
        let link = Rc::downgrade(&ui);
        move |_| {
            if let Some(ui) = link.upgrade() {
                if session::return_from_network(&ui, true) {
                    return;
                }
                let step = ui.borrow().wizard.step;
                if kiosk && step == 3 && ui.borrow().wizard.mode == Mode::Standard {
                    return session::connect(&ui, ConnectionPage::BeforeStorage);
                }
                if step > 0 && step < 7 {
                    if first && step == 3 {
                        session::leave_network(&mut ui.borrow_mut());
                    }
                    {
                        let mut state = ui.borrow_mut();
                        if step == 4 && state.setup.personalize {
                            state.setup.personalize = false;
                        } else if first && step == 1 && state.setup.keyboard {
                            state.setup.keyboard = false;
                        } else {
                            state.wizard.previous();
                            state.setup.personalize = step == 5;
                            if first && step == 2 {
                                state.setup.keyboard = true;
                            }
                            if first && state.wizard.step == 0 {
                                // Let greetd restart a clean greeter session and release
                                // the ConnMan agent, lock and all personal form data.
                                let window = state.window.clone();
                                drop(state);
                                window.destroy();
                                return;
                            }
                        }
                    }
                    if step == 6 || (step == 1 && !kiosk) {
                        software::probe(&ui);
                    }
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
                if first || kiosk {
                    return glib::Propagation::Stop;
                }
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
                    Update::SignedIn(success) => {
                        let state = ui.borrow();
                        if success {
                            state.window.destroy();
                        } else {
                            let dialog = adw::AlertDialog::builder()
                                .heading(translate(
                                    setup_msg("Setup complete"),
                                    state.wizard.language,
                                ))
                                .body(translate(
                                    setup_msg("Sign in with your new account to continue."),
                                    state.wizard.language,
                                ))
                                .build();
                            dialog.add_response("ok", &translate(CONTINUE, state.wizard.language));
                            let window = state.window.clone();
                            dialog.connect_response(None, move |_, _| window.destroy());
                            dialog.present(Some(&state.window));
                        }
                    }
                    Update::Link(link) => {
                        let changed = ui
                            .borrow_mut()
                            .connectivity
                            .observe(link, std::time::Instant::now());
                        if changed {
                            software::refresh(&ui);
                        }
                    }
                    Update::ConnectAttempt(pending) => {
                        ui.borrow_mut()
                            .connectivity
                            .set_attempt(pending, std::time::Instant::now());
                        software::refresh(&ui);
                    }
                    Update::Disks(result) => {
                        let mut state = ui.borrow_mut();
                        state.loading = false;
                        let step = state.wizard.step;
                        let error = result.as_ref().err().cloned();
                        state.wizard.update_disks(result.unwrap_or_default());
                        let rerender = state.connection_page.is_none()
                            && (state.wizard.step != step || step == 3);
                        drop(state);
                        if rerender {
                            render(&ui);
                        }
                        if let Some(e) = error {
                            let state = ui.borrow();
                            state.error.set_text(&translate(&e, state.wizard.language));
                        }
                    }
                    Update::Network(probe, status) => software::completed(&ui, probe, status),
                    Update::Sizes(sizes) => {
                        let mut state = ui.borrow_mut();
                        state.sizing = false;
                        state.wizard.sizes = sizes;
                        drop(state);
                        software::sizes_changed(&ui);
                    }
                    Update::Phase(event) => {
                        let mut state = ui.borrow_mut();
                        let language = state.wizard.language;
                        let name = software_name(&event.message, language);
                        match event.event.as_str() {
                            "retry" => {
                                let dialog = adw::AlertDialog::builder()
                                    .heading(translate(FAILED, language))
                                    .body(name)
                                    .build();
                                dialog.add_response("skip", &translate(SKIP, language));
                                dialog.add_response("retry", &translate(RETRY, language));
                                dialog.set_close_response("skip");
                                dialog.set_default_response(Some("retry"));
                                let reply = state.reply.clone();
                                dialog.connect_response(None, move |_, answer| {
                                    if let Some(tx) = &reply {
                                        let _ = tx.send(answer == "retry");
                                    }
                                });
                                state.window.present();
                                dialog.present(Some(&state.window));
                            }
                            "skipped" => state.skipped.push(name),
                            "network-transfer-failed" => state.network_transfer_failed = true,
                            "progress" => {
                                if let Some(progress) = event.progress {
                                    software::progress(&state, &progress);
                                    state.phase.set_text(&translate(
                                        stage_title(progress.stage),
                                        language,
                                    ));
                                }
                            }
                            _ => state.phase.set_text(&translate(&event.message, language)),
                        }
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
                        let language = ui.borrow().wizard.language;
                        if first {
                            let mut state = ui.borrow_mut();
                            state.runs = false;
                            state.reply = None;
                            state.setup.done = result.is_ok();
                            if result.is_err() {
                                state.wizard.step = 4;
                                state.wizard.account.password.clear();
                            }
                            let message = state
                                .pending_logs
                                .lock()
                                .expect("log buffer")
                                .back()
                                .cloned()
                                .or_else(|| {
                                    state
                                        .log
                                        .text(&state.log.start_iter(), &state.log.end_iter(), false)
                                        .lines()
                                        .last()
                                        .map(str::to_owned)
                                })
                                .unwrap_or_default();
                            drop(state);
                            render(&ui);
                            if result.is_ok() {
                                ui.borrow().next.grab_focus();
                            }
                            if let Err(e) = result {
                                ui.borrow().error.set_text(&if message.is_empty() {
                                    translate(&e, language)
                                } else {
                                    message
                                });
                            }
                            continue;
                        }
                        {
                            let mut state = ui.borrow_mut();
                            state.runs = false;
                            state.reply = None;
                            if result.is_ok() {
                                software::progress(
                                    &state,
                                    &Progress {
                                        percent: 100,
                                        ..Default::default()
                                    },
                                );
                            }
                            state.phase.set_text(&translate(
                                if result.is_ok() {
                                    install_msg("Installation complete")
                                } else {
                                    install_msg(
                                        "Installation failed. The target may be incomplete.",
                                    )
                                },
                                language,
                            ));
                        }
                        render(&ui);
                        let state = ui.borrow();
                        match &result {
                            Err(e) => {
                                state.error.set_text(&translate(e, language));
                                if kiosk {
                                    let weak = Rc::downgrade(&ui);
                                    action(
                                        &state.page,
                                        &translate(install_msg("Return to installer"), language),
                                        move || {
                                            if let Some(ui) = weak.upgrade() {
                                                let mut state = ui.borrow_mut();
                                                let p = state.wizard.preferences();
                                                state.wizard = Wizard::default();
                                                state.saved_customization =
                                                    Some(Personalization::default());
                                                state.wizard.select(Kind::Display, &p.locale);
                                                state
                                                    .wizard
                                                    .select(Kind::Keyboard, &p.keyboard_id());
                                                state.wizard.select(Kind::Region, &p.region);
                                                state.skipped.clear();
                                                state.log.set_text("");
                                                drop(state);
                                                render(&ui);
                                            }
                                        },
                                    );
                                }
                            }
                            Ok(()) => {
                                // Keep both power choices above the expandable log on small displays.
                                let actions = session::power_actions(&state, true);
                                state.page.insert_child_after(&actions, Some(&state.bar));
                            }
                        }
                        if kiosk || result.is_ok() {
                            let weak = Rc::downgrade(&ui);
                            action(
                                &state.page,
                                &translate(install_msg("Continue live session"), language),
                                move || {
                                    if let Some(ui) = weak.upgrade() {
                                        session::desktop(&ui);
                                    }
                                },
                            );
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
    if first {
        let weak = Rc::downgrade(&ui);
        glib::timeout_add_seconds_local(1, move || {
            let Some(ui) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let state = ui.borrow();
            if state.setup.lock.is_none() && !pending() {
                state.window.destroy();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    } else if !kiosk {
        if std::path::Path::new("/run/uflinux-live").exists() {
            live::desktop_preferences(&mut ui.borrow_mut().wizard);
        }
        software::watch_desktop(&ui);
        software::probe(&ui);
        refresh(&ui);
    }
    keymap::sync(&ui);
    window.present();
    if !kiosk {
        std::thread::spawn(|| {
            zones::all();
            zones::land();
        });
    }
    ui
}

pub fn run(first: bool) -> glib::ExitCode {
    if first {
        use_setup_catalog();
    }
    if first && (!pending() || std::env::args_os().len() != 1) {
        return glib::ExitCode::FAILURE;
    }
    let kiosk = !first && std::env::args_os().skip(1).eq(["--live-session"]);
    let live = if kiosk {
        let Some(dir) = std::env::var_os("UFLINUX_LIVE_SESSION") else {
            return glib::ExitCode::FAILURE;
        };
        if !std::path::Path::new("/run/uflinux-live").is_file() {
            return glib::ExitCode::FAILURE;
        }
        Some(std::path::PathBuf::from(dir))
    } else {
        None
    };
    let keymap = RefCell::new(Some(keymap::Keymap::new(first || kiosk)));
    let app = adw::Application::builder()
        .application_id(if first {
            "org.uflinux.Setup"
        } else {
            "org.uflinux.Installer"
        })
        .build();
    app.connect_startup(|_| {
        // The live session can start before the desktop portal is available.
        let style = adw::StyleManager::default();
        if let Some(schema) = gtk::gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup("org.gnome.desktop.interface", true))
            .filter(|schema| schema.has_key("color-scheme"))
        {
            gtk::gio::Settings::new_full(&schema, gtk::gio::SettingsBackend::NONE, None)
                .bind("color-scheme", &style, "color-scheme")
                .get_only()
                .mapping(|value, _| {
                    let scheme = match value.str()? {
                        "prefer-light" => adw::ColorScheme::ForceLight,
                        "prefer-dark" => adw::ColorScheme::ForceDark,
                        _ => adw::ColorScheme::PreferDark,
                    };
                    Some(scheme.to_value())
                })
                .build();
        } else {
            style.set_color_scheme(adw::ColorScheme::PreferDark);
        }
        let css = gtk::CssProvider::new();
        css.load_from_string(concat!(
            include_str!("../../shared/setup.css"),
            include_str!("installer.css")
        ));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
    app.connect_activate(move |app| {
        if let Some(window) = app.windows().first() {
            window.present();
        } else if let Some(keymap) = keymap.take() {
            build(app, first, live.clone(), keymap);
        }
    });
    if first {
        app.run_with_args(&["uflinux-oobe"])
    } else if kiosk {
        app.run_with_args(&["uflinux-installer"])
    } else {
        app.run()
    }
}

const fn mark(s: &str) -> &str {
    s
}

fn personalize(ui: &Ui, page: &gtk::Box, language: Language) {
    let tr = |s| translate(s, language);
    let defaults = adw::SwitchRow::builder()
        .title(tr("Use defaults"))
        .subtitle(tr("Dark mode with the UFlinux layout and theme"))
        .active(ui.borrow().saved_customization.is_some())
        .build();
    group(page).add(&defaults);

    let choices = gtk::Box::new(gtk::Orientation::Vertical, 16);
    page.append(&choices);
    choices.set_sensitive(!defaults.is_active());
    appearance_choices(ui, &choices, language);

    let weak = Rc::downgrade(ui);
    defaults.connect_active_notify(move |row| {
        let Some(ui) = weak.upgrade() else { return };
        let use_defaults = row.is_active();
        let selection = {
            let mut state = ui.borrow_mut();
            if use_defaults {
                state.saved_customization = Some(state.wizard.personalization);
                Personalization::default()
            } else {
                state.saved_customization.take().unwrap_or_default()
            }
        };
        choices.set_sensitive(!use_defaults);
        if ui.borrow().wizard.personalization != selection {
            edit(&ui, 4, |w| w.personalization = selection);
            while let Some(child) = choices.first_child() {
                choices.remove(&child);
            }
            appearance_choices(&ui, &choices, language);
        }
    });
}

fn appearance_choices(ui: &Ui, page: &gtk::Box, language: Language) {
    let p = ui.borrow().wizard.personalization;
    let tr = |s| translate(s, language);
    let modes = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    modes.add_css_class("linked");
    modes.set_halign(gtk::Align::Center);
    page.append(&modes);
    for light in [false, true] {
        let button =
            gtk::ToggleButton::with_label(&tr(if light { mark("Light") } else { mark("Dark") }));
        button.set_active(p.light == light);
        let weak = Rc::downgrade(ui);
        button.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                edit(&ui, 4, |w| w.personalization.light = light);
                render(&ui);
            }
        });
        modes.append(&button);
    }
    for layouts in [true, false] {
        let title = label(&tr(if layouts {
            mark("Desktop layout")
        } else {
            mark("Theme")
        }));
        title.add_css_class("heading");
        page.append(&title);
        let flow = gallery::grid();
        flow.set_max_children_per_line(5);
        for i in 0..if layouts {
            DesktopLayout::ALL.len()
        } else {
            THEMES.len()
        } {
            let (button, area) = gallery::card(if layouts {
                DesktopLayout::ALL[i].name()
            } else {
                THEMES[i]
            });
            area.set_content_width(90);
            area.set_content_height(54);
            if layouts {
                let layout = DesktopLayout::ALL[i];
                button.set_active(layout == p.layout);
                gallery::layout_preview(
                    &area,
                    settings_core::theme::preset(p.theme as usize, !p.light, 0),
                    layout,
                    Default::default(),
                );
            } else {
                button.set_active(i == p.theme as usize);
                gallery::preview(&area, settings_core::theme::preset(i, !p.light, 0));
            }
            let weak = Rc::downgrade(ui);
            button.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    edit(&ui, 4, |w| {
                        if layouts {
                            w.personalization.layout = DesktopLayout::ALL[i]
                        } else {
                            w.personalization.theme = i as u8
                        }
                    });
                    render(&ui);
                }
            });
            flow.insert(&button, -1);
        }
        page.append(&flow);
    }
}

#[test]
#[ignore = "requires a private GTK display"]
fn personalization_gallery() {
    fn find<T: IsA<gtk::Widget>>(root: &gtk::Widget, matches: &impl Fn(&T) -> bool) -> Option<T> {
        if let Ok(widget) = root.clone().downcast::<T>()
            && matches(&widget)
        {
            return Some(widget);
        }
        let mut child = root.first_child();
        while let Some(w) = child {
            if let Some(b) = find(&w, matches) {
                return Some(b);
            }
            child = w.next_sibling();
        }
        None
    }
    adw::init().unwrap();
    let app = adw::Application::builder()
        .application_id("org.uflinux.TestPersonalization")
        .build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    for first in [false, true] {
        let ui = build(&app, first, None, keymap::Keymap::new(false));
        {
            let mut state = ui.borrow_mut();
            let w = &mut state.wizard;
            w.step = 4;
            w.reached = 4;
            w.account = Account {
                name: "Example".into(),
                user: "example".into(),
                hostname: "uflinux".into(),
                password: "example-password".into(),
            };
            w.repeat = w.account.password.clone();
        }
        advance(&ui);
        assert!(ui.borrow().setup.personalize);
        let defaults = || find::<adw::SwitchRow>(ui.borrow().page.upcast_ref(), &|_| true).unwrap();
        let tile = |name: &str| {
            find::<gtk::ToggleButton>(ui.borrow().page.upcast_ref(), &|b| {
                b.tooltip_text().as_deref() == Some(name) || b.label().as_deref() == Some(name)
            })
            .unwrap()
        };
        let standard = Personalization {
            layout: DesktopLayout::Uflinux,
            theme: 0,
            light: false,
        };
        assert_eq!(THEMES[standard.theme as usize], "UFlinux");
        assert!(defaults().is_active());
        assert_eq!(ui.borrow().wizard.personalization, standard);
        assert!(!tile("Ubuntu").is_sensitive());
        defaults().set_active(false);
        for name in ["Ubuntu", "Nord", "Light"] {
            let button = tile(name);
            assert!(button.is_sensitive());
            button.emit_clicked();
        }
        let p = ui.borrow().wizard.personalization;
        assert_eq!(p.layout, DesktopLayout::Ubuntu);
        assert_eq!(p.theme, 1);
        assert!(p.light);
        defaults().set_active(true);
        assert_eq!(ui.borrow().wizard.personalization, standard);
        assert!(!tile("Nord").is_sensitive());
        assert!(tile("Dark").is_active());
        advance(&ui);
        assert_eq!(ui.borrow().wizard.step, 5);
        let back = ui.borrow().back.clone();
        back.emit_clicked();
        assert!(ui.borrow().setup.personalize);
        assert!(defaults().is_active());
        assert_eq!(ui.borrow().wizard.personalization, standard);
        defaults().set_active(false);
        assert_eq!(ui.borrow().wizard.personalization, p);
        for name in ["Ubuntu", "Nord", "Light"] {
            assert!(tile(name).is_active());
        }
        advance(&ui);
        back.emit_clicked();
        assert!(!defaults().is_active());
        assert_eq!(ui.borrow().wizard.personalization, p);
        ui.borrow().window.destroy();
    }
}
