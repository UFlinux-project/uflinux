use super::*;
use crate::connectivity::{Link, Status};
use std::time::Instant;

#[derive(Default)]
pub(super) struct View {
    notice: Option<Notice>,
    suites: Option<(gtk::Label, Vec<SuiteCard>)>,
    review: Option<(adw::PreferencesGroup, Vec<adw::ActionRow>)>,
}

struct Notice {
    row: gtk::Box,
    message: gtk::Label,
    icon: gtk::Image,
    spinner: adw::Spinner,
    actions: adw::WrapBox,
}

struct SuiteCard {
    id: &'static str,
    button: gtk::ToggleButton,
    tick: gtk::Image,
    size: gtk::Label,
}

pub(super) fn watch_desktop(ui: &Ui) {
    let weak = Rc::downgrade(ui);
    let updates = ui.borrow().sender.clone();
    glib::spawn_future_local(async move {
        let Ok(bus) = gtk::gio::bus_get_future(gtk::gio::BusType::System).await else {
            return;
        };
        let observer = settings_core::connman::Client::with_role(
            &bus,
            Rc::new(move |network| {
                let _ = updates.try_send(Update::Link(Link::from(&network)));
            }),
            settings_core::connman::Role::Status,
        )
        .await;
        if let Some(ui) = weak.upgrade() {
            ui.borrow_mut().network_observer = observer.ok();
        }
    });
}

pub(super) fn probe(ui: &Ui) {
    if ui.borrow().embedded_network() {
        session::network_app(ui);
    }
    ui.borrow_mut().connectivity.ensure(Instant::now());
    request_sizes(ui);
    refresh(ui);
}

pub(super) fn retry(ui: &Ui) {
    ui.borrow_mut().connectivity.retry(Instant::now());
    refresh(ui);
}

fn request_sizes(ui: &Ui) {
    let mut state = ui.borrow_mut();
    if state.on_software_page()
        && state.connectivity.status() == Status::Online
        && !state.sizing
        && state.wizard.sizes.is_empty()
    {
        state.sizing = true;
        let sender = state.sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send_blocking(Update::Sizes(suite_sizes()));
        });
    }
}

fn poll(ui: &Ui) {
    let mut state = ui.borrow_mut();
    if let Some(wake) = state.network_wake.take() {
        wake.remove();
    }
    if state.runs || !state.watches_connectivity() {
        return;
    }
    let now = Instant::now();
    let Some(probe) = state.connectivity.begin(now) else {
        if let Some(due) = state.connectivity.due() {
            let weak = Rc::downgrade(ui);
            state.network_wake = Some(glib::timeout_add_local_once(
                due.saturating_duration_since(now),
                move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.borrow_mut().network_wake.take();
                        poll(&ui);
                    }
                },
            ));
        }
        return;
    };
    let sender = state.sender.clone();
    std::thread::spawn(move || {
        let _ = sender.send_blocking(Update::Network(probe, software_status()));
    });
}

pub(super) fn refresh(ui: &Ui) {
    {
        let state = ui.borrow();
        if state.runs {
            return;
        }
        forward(&state);
        if let Some(notice) = &state.software_view.notice {
            notice.update(state.connectivity.status(), state.wizard.language);
        }
        if let Some((summary, cards)) = &state.software_view.suites {
            summary.set_text(&state.wizard.software_summary());
            for card in cards {
                card.update(&state);
            }
        }
    }
    poll(ui);
}

pub(super) fn completed(ui: &Ui, probe: u64, result: Software) {
    let ack = {
        let mut state = ui.borrow_mut();
        let confirmed = state.connectivity.complete(probe, result, Instant::now());
        if state.runs || state.wizard.step == 7 {
            return;
        }
        if let Some(status) = confirmed {
            state.wizard.update_software(status);
        }
        state
            .review_ack
            .clone()
            .map(|check| (check, state.wizard.acknowledgement))
    };
    if let Some((check, value)) = ack {
        check.set_active(value);
    }
    request_sizes(ui);
    refresh_review(ui);
    refresh(ui);
}

pub(super) fn sizes_changed(ui: &Ui) {
    refresh_review(ui);
    refresh(ui);
}

pub(super) fn notice(ui: &Ui, page: &gtk::Box) {
    let (language, on_network, welcome) = {
        let state = ui.borrow();
        (
            state.wizard.language,
            state.on_network(),
            state.wizard.step == 0,
        )
    };
    let tr = |s| translate(s, language);
    if welcome && !on_network {
        page.append(&label(&tr(NETWORK_NOTE)));
    }
    let row = gtk::Box::new(gtk::Orientation::Vertical, 8);
    row.add_css_class("connection-note");
    let heading = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let icon = gtk::Image::from_icon_name("network-offline-symbolic");
    let spinner = adw::Spinner::new();
    let message = label("");
    message.set_hexpand(true);
    heading.append(&icon);
    heading.append(&spinner);
    heading.append(&message);
    row.append(&heading);
    let actions = widgets::actions();
    if !on_network {
        let button = gtk::Button::with_label(&tr(mark("Network setup")));
        let weak = Rc::downgrade(ui);
        button.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                session::open_network_setup(&ui);
            }
        });
        actions.append(&button);
    }
    let button = gtk::Button::with_label(&tr(CHECK));
    let weak = Rc::downgrade(ui);
    button.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            retry(&ui);
        }
    });
    actions.append(&button);
    row.append(&actions);
    page.append(&row);
    let notice = Notice {
        row,
        message,
        icon,
        spinner,
        actions,
    };
    let mut state = ui.borrow_mut();
    notice.update(state.connectivity.status(), language);
    state.software_view.notice = Some(notice);
}

impl Notice {
    fn update(&self, status: Status, language: Language) {
        let offline = status == Status::Offline;
        self.row.set_visible(status != Status::Online);
        self.icon.set_visible(offline);
        self.spinner
            .set_visible(!offline && status != Status::Online);
        self.actions.set_visible(offline);
        if offline {
            self.row.add_css_class("warning");
        } else {
            self.row.remove_css_class("warning");
        }
        self.message.set_text(&translate(
            match status {
                Status::Connecting => mark("Connecting…"),
                Status::Checking => CHECKING,
                Status::Offline => OFFLINE,
                Status::Online => return,
            },
            language,
        ));
    }
}

pub(super) fn review(ui: &Ui, page: &gtk::Box) {
    ui.borrow_mut().software_view.review = Some((group(page), Vec::new()));
    refresh_review(ui);
}

fn refresh_review(ui: &Ui) {
    let mut state = ui.borrow_mut();
    if state.on_network() || state.software_view.review.is_none() {
        return;
    }
    let setup = state.wizard.mode == Mode::FirstBoot;
    let data = state.wizard.review().unwrap_or_default();
    let Some((group, rows)) = &mut state.software_view.review else {
        return;
    };
    while rows.len() > data.len() {
        group.remove(&rows.pop().expect("surplus row"));
    }
    for (index, (title, value)) in data.into_iter().enumerate() {
        if let Some(row) = rows.get(index) {
            row.set_title(&title);
            row.set_subtitle(&value);
        } else {
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(value)
                .use_markup(false)
                .subtitle_selectable(!setup)
                .build();
            if setup {
                oobe::editable_review_row(ui, &row, index);
            }
            group.add(&row);
            rows.push(row);
        }
    }
}

pub(super) fn cards(ui: &Ui, page: &gtk::Box) {
    notice(ui, page);
    let state = ui.borrow();
    let w = &state.wizard;
    let tr = |s| translate(s, w.language);
    if SHOW_AI_SETUP && w.mode != Mode::Oem {
        let group = adw::PreferencesGroup::builder()
            .title(&tr("UFlinux AI"))
            .build();
        let enable = adw::SwitchRow::builder()
            .title(&tr("Enable AI"))
            .active(w.ai.config.enabled)
            .build();
        let button = adw::ActionRow::builder()
            .activatable(true)
            .title(&tr("Set up AI"))
            .subtitle(
                w.ai.config
                    .active()
                    .map_or("Optional · You can set this up later in Settings", |p| {
                        &p.provider
                    }),
            )
            .visible(w.ai.config.enabled)
            .build();
        button.add_prefix(&gtk::Image::from_icon_name("tools-wizard"));
        button.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        group.add(&enable);
        group.add(&button);
        page.append(&group);
        let weak = Rc::downgrade(ui);
        enable.connect_active_notify(glib::clone!(
            #[weak]
            button,
            move |row| {
                button.set_visible(row.is_active());
                if let Some(ui) = weak.upgrade() {
                    let mut state = ui.borrow_mut();
                    state.wizard.ai = Default::default();
                    state.wizard.ai.config.enabled = row.is_active();
                    button.set_subtitle("Optional · You can set this up later in Settings");
                }
            }
        ));
        let weak = Rc::downgrade(ui);
        button.connect_activated(move |row| {
            let Some(ui) = weak.upgrade() else { return };
            let password = ui.borrow().wizard.account.password.clone();
            let language = ui.borrow().wizard.language;
            crate::ai_wizard::show(
                row,
                Some(password),
                move |s| translate(s, language),
                glib::clone!(
                    #[weak]
                    row,
                    move |setup| {
                        row.set_subtitle(&setup.config.active().unwrap().provider);
                        ui.borrow_mut().wizard.ai = setup;
                    }
                ),
            );
        });
    }
    let summary = label(&w.software_summary());
    summary.add_css_class("dim-label");
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .min_children_per_line(1)
        .max_children_per_line(2)
        .homogeneous(true)
        .column_spacing(10)
        .row_spacing(10)
        .build();
    let mut cards = Vec::new();
    let icon_dir = if setup_process() { "oobe" } else { "installer" };
    for suite in suites(&w.discovery.arch) {
        let apps = tr(suite.description(&w.discovery.arch));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 7);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        let icons = adw::WrapBox::builder()
            .child_spacing(5)
            .line_spacing(5)
            .hexpand(true)
            .build();
        for name in suite.icons(&w.discovery.arch) {
            let icon = if name.ends_with(".svg") || name.ends_with(".png") {
                let file =
                    gtk::gio::File::for_path(format!("/usr/share/uflinux/{icon_dir}-icons/{name}"));
                gtk::Image::from_gicon(&gtk::gio::FileIcon::new(&file))
            } else {
                gtk::Image::from_icon_name(name)
            };
            icon.set_pixel_size(28);
            icon.add_css_class("suite-icon");
            icons.append(&icon);
        }
        header.append(&icons);
        let tick = gtk::Image::new();
        tick.set_valign(gtk::Align::Start);
        tick.add_css_class("accent");
        let selected = w.suites.contains(suite.id);
        header.append(&tick);
        content.append(&header);
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let name = label(&tr(suite.name));
        name.add_css_class("heading");
        name.set_hexpand(true);
        title.append(&name);
        let badge = label("");
        badge.add_css_class("caption");
        badge.add_css_class("suite-badge");
        title.append(&badge);
        content.append(&title);
        let description = label(&apps);
        description.set_max_width_chars(29);
        description.add_css_class("welcome-description");
        description.add_css_class("dim-label");
        content.append(&description);
        let card = gtk::ToggleButton::builder()
            .child(&content)
            .active(selected)
            .build();
        card.add_css_class("suite-card");
        card.update_property(&[
            gtk::accessible::Property::Label(&tr(suite.name)),
            gtk::accessible::Property::Description(&apps),
        ]);
        let link = Rc::downgrade(ui);
        card.connect_toggled(move |button| {
            if let Some(ui) = link.upgrade() {
                let on = button.is_active();
                edit(&ui, 5, |w| {
                    if on {
                        w.suites.insert(suite.id.into());
                    } else {
                        w.suites.remove(suite.id);
                    }
                });
                refresh(&ui);
            }
        });
        let controls = SuiteCard {
            id: suite.id,
            button: card.clone(),
            tick,
            size: badge,
        };
        controls.update(&state);
        cards.push(controls);
        grid.append(&card);
    }
    page.append(&summary);
    page.append(&grid);
    drop(state);
    ui.borrow_mut().software_view.suites = Some((summary, cards));
}

impl SuiteCard {
    fn update(&self, state: &Installer) {
        let online = state.connectivity.status() == Status::Online;
        let selected = self.button.is_active();
        self.button.set_sensitive(online || selected);
        self.tick.set_icon_name(Some(if selected {
            "object-select-symbolic"
        } else if online {
            "list-add-symbolic"
        } else {
            "changes-prevent-symbolic"
        }));
        let size = state.wizard.suite_download_bytes(self.id);
        self.size.set_visible(size.is_some());
        if let Some(bytes) = size {
            self.size
                .set_text(&format!("≈ {} MiB", bytes.div_ceil(1 << 20)));
        }
    }
}

pub(super) fn progress(state: &Installer, p: &Progress) {
    let w = &state.wizard;
    state.bar.set_fraction(f64::from(p.percent) / 100.0);
    state.detail.set_text(&p.detail(w.language));
    let mut lines = Vec::new();
    for i in 0..STAGES.len() {
        if (w.mode == Mode::FirstBoot && i < 2)
            || (i == 2 && !(w.software.nvidia && w.software.connected))
            || (i == 3 && w.suites.is_empty())
        {
            continue;
        }
        let glyph = if p.percent == 100 || i < p.stage {
            "✓"
        } else if i == p.stage {
            "●"
        } else {
            "○"
        };
        lines.push(format!(
            "{glyph}   {}",
            translate(stage_title(i), w.language)
        ));
    }
    state.stages.set_text(&lines.join("\n"));
}

#[test]
#[ignore = "requires a private GTK display"]
fn first_boot_keeps_driver_notice_read_only() {
    adw::init().unwrap();
    let app = adw::Application::builder()
        .application_id("org.uflinux.TestDriverReview")
        .build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    let ui = build(&app, true, None, keymap::Keymap::new(false));
    {
        let mut state = ui.borrow_mut();
        let w = &mut state.wizard;
        assert!(w.mode == Mode::FirstBoot);
        w.step = 6;
        w.reached = 6;
        w.software.nvidia = true;
        w.software.connected = true;
    }
    for connected in [true, false] {
        ui.borrow_mut().wizard.software.connected = connected;
        render(&ui);
        let state = ui.borrow();
        let rows = &state.software_view.review.as_ref().unwrap().1;
        let expected = state.wizard.review().unwrap();
        assert_eq!(rows.len(), 8);
        assert!(rows[..7].iter().all(|row| row.is_activatable()));
        assert!(!rows[7].is_activatable());
        assert_eq!(rows[7].title(), expected[7].0);
        assert_eq!(rows[7].subtitle().as_deref(), Some(expected[7].1.as_str()));
    }
}
