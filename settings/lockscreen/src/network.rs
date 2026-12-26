use super::*;
#[path = "../../shared/pages/network_link.rs"]
mod link;
use settings_core::{
    Action, Network,
    connman::{Client, Role},
};

pub struct Panel {
    status: Column,
    pub toggle: gtk::Button,
    client: RefCell<Option<Rc<Client>>>,
    list: gtk::ListBox,
    note: gtk::Label,
    scan: gtk::Button,
    selected: RefCell<Option<String>>,
    prompt: Cell<Option<u64>>,
    key: adw::PasswordEntryRow,
    join: gtk::Button,
    prompt_box: Column,
}

impl Panel {
    pub fn new() -> Self {
        Self {
            status: Column::new(Vertical, 3),
            toggle: icon("network-offline-symbolic", "Network"),
            client: RefCell::default(),
            list: gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .css_classes(["boxed-list"])
                .build(),
            note: label("", "dim-label"),
            scan: button("Scan"),
            selected: RefCell::default(),
            prompt: Cell::default(),
            key: adw::PasswordEntryRow::builder()
                .title(tr("Wi-Fi password"))
                .build(),
            join: button("Connect"),
            prompt_box: Column::new(Vertical, 8),
        }
    }

    pub fn bind_status(&self, image: &gtk::Image) {
        self.toggle
            .bind_property("icon-name", image, "icon-name")
            .sync_create()
            .build();
        let status = self.status.clone();
        image.set_has_tooltip(true);
        image.connect_query_tooltip(move |_, _, _, _, tooltip| {
            tooltip.set_custom(Some(&status));
            status.first_child().is_some()
        });
    }

    fn update_status(&self, status: &str, active: Option<&settings_core::Service>) {
        // Keep the locked session read-only and omit SSIDs and addresses.
        while let Some(child) = self.status.first_child() {
            self.status.remove(&child);
        }
        self.status.append(&label(status, "heading"));
        if let Some(service) = active {
            let info = label("", "dim-label");
            link::bind(&info, service, "", false);
            self.status.append(&info);
        }
    }

    pub fn leave(&self) {
        self.selected.take();
        clear_secret(&self.key);
        self.note.set_text("");
        if let Some(id) = self.prompt.take() {
            self.run(Action::AuthCancel { id });
        }
    }

    fn run(&self, action: Action) {
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let note = self.note.downgrade();
        glib::spawn_future_local(async move {
            if client.execute(&action).await.is_err()
                && let Some(note) = note.upgrade()
            {
                note.set_text(&tr("Connection failed. Try again."));
            }
        });
    }

    fn reply(&self) {
        if let Some(id) = self.prompt.take() {
            self.note.set_text("");
            let values = [("Passphrase".to_owned(), self.key.text().to_string())].into();
            clear_secret(&self.key);
            self.run(Action::AuthReply { id, values });
        }
    }
}

impl Ui {
    pub fn setup_network(self: &Rc<Self>) {
        if self.mode == Mode::Remote {
            return;
        }
        let net = &self.net;
        if self.mode != Mode::Lock {
            let body = Column::new(Vertical, 10);
            body.add_css_class("inner");
            let title = Column::new(gtk::Orientation::Horizontal, 8);
            title.append(&label(&tr("Network"), "title-2"));
            title.append(&spacer());
            title.append(&net.scan);
            body.append(&title);
            body.append(&net.list);
            let form = adw::PreferencesGroup::new();
            form.add(&net.key);
            net.prompt_box.append(&form);
            net.join.add_css_class("suggested-action");
            net.prompt_box.append(&net.join);
            net.prompt_box.set_visible(false);
            body.append(&net.note);
            body.append(&net.prompt_box);
            subpage(self, &body, "network");
            action(&net.scan, self, |ui| ui.net.run(Action::Scan {}));
            action(&net.join, self, |ui| ui.net.reply());
            let weak = Rc::downgrade(self);
            net.key.connect_entry_activated(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.net.reply()
                }
            });
            action(&net.toggle, self, |ui| {
                if ui.page.get() == Page::Network {
                    ui.show(Page::Login);
                    return;
                }
                ui.show(Page::Network);
                if ui.mode == Mode::Preview {
                    let mut view = Network {
                        available: true,
                        ..Default::default()
                    };
                    for (name, state) in [("Studio", "online"), ("Orchard", "idle")] {
                        view.services.push(settings_core::Service {
                            name: name.into(),
                            kind: "wifi".into(),
                            state: state.into(),
                            ..Default::default()
                        });
                    }
                    ui.update_network(view);
                } else {
                    let view = ui
                        .net
                        .client
                        .borrow()
                        .as_ref()
                        .map(|c| c.view.borrow().clone())
                        .unwrap_or_default();
                    ui.update_network(view);
                }
            });
        }
        if self.mode == Mode::Preview {
            net.toggle
                .set_icon_name("network-wireless-signal-excellent-symbolic");
            return;
        }
        let weak = Rc::downgrade(self);
        let role = if self.mode == Mode::Lock {
            Role::Status
        } else {
            Role::Greeter
        };
        glib::spawn_future_local(async move {
            let Ok(bus) = gio::bus_get_future(gio::BusType::System).await else {
                return;
            };
            let target = weak.clone();
            let client = Client::with_role(
                &bus,
                Rc::new(move |view| {
                    if let Some(ui) = target.upgrade() {
                        ui.update_network(view);
                    }
                }),
                role,
            )
            .await;
            if let Some(ui) = weak.upgrade() {
                ui.net.client.replace(client.ok());
            }
        });
    }

    fn update_network(self: &Rc<Self>, view: Network) {
        let net = &self.net;
        let online = |kind: &str| {
            view.services
                .iter()
                .find(|s| s.kind == kind && matches!(s.state.as_str(), "online" | "ready"))
        };
        let active = view
            .available
            .then(|| online("ethernet").or_else(|| online("wifi")))
            .flatten();
        let (symbol, status) = match active {
            Some(s) if s.kind == "ethernet" => (
                "network-wired-symbolic",
                if s.interface.is_empty() {
                    tr("Wired")
                } else {
                    s.interface.clone()
                },
            ),
            Some(_) => ("network-wireless-signal-excellent-symbolic", tr("Wi-Fi")),
            None if view.available => ("network-offline-symbolic", tr("Disconnected")),
            None => ("network-offline-symbolic", tr("Network unavailable")),
        };
        if self.mode == Mode::Lock {
            net.update_status(&status, active);
        }
        net.toggle.set_icon_name(symbol);
        let text = format!("{} · {}", tr("Network"), status);
        net.toggle.set_tooltip_text(Some(&text));
        net.toggle
            .update_property(&[gtk::accessible::Property::Label(&text)]);
        let request = view.authentication.as_ref();
        if let Some(auth) = request
            && (self.page.get() != Page::Network
                || net.selected.borrow().as_ref() != Some(&auth.service)
                || !auth.fields.iter().any(|f| f.name == "Passphrase")
                || auth
                    .fields
                    .iter()
                    .any(|f| f.required && f.name != "Passphrase"))
        {
            net.run(Action::AuthCancel { id: auth.id });
            return;
        }
        if self.page.get() != Page::Network {
            return;
        }
        net.scan.set_visible(request.is_none());
        net.scan.set_sensitive(
            view.technologies
                .iter()
                .any(|t| t.kind == "wifi" && t.powered),
        );
        net.list.set_visible(request.is_none());
        net.prompt_box.set_visible(request.is_some());
        if let Some(auth) = request {
            if net.prompt.replace(Some(auth.id)) != Some(auth.id) {
                clear_secret(&net.key);
                net.note.set_text(&auth.name);
                net.key.grab_focus();
            }
            return;
        }
        if net.prompt.take().is_some() {
            clear_secret(&net.key);
            net.note.set_text("");
        }
        while let Some(row) = net.list.first_child() {
            net.list.remove(&row);
        }
        if !view.available {
            net.note.set_text(&tr("Network unavailable"));
            return;
        }
        if net.note.text() == tr("Network unavailable") {
            net.note.set_text("");
        }
        let row = |name: &str, service: Option<&settings_core::Service>, info: &str| {
            let row = adw::ActionRow::new();
            row.set_use_markup(true);
            row.set_title(&glib::markup_escape_text(name));
            if let Some(service) = service {
                link::watch(&row, service, "", false, |row, markup| {
                    row.set_subtitle(markup)
                });
            } else {
                row.set_subtitle(&glib::markup_escape_text(info));
            }
            row.set_title_lines(1);
            row.set_activatable(false);
            net.list.append(&row);
            row
        };
        let wired = view.services.iter().filter(|s| s.kind == "ethernet");
        if wired.clone().next().is_none() {
            row(&tr("Wired"), None, &tr("Disconnected"))
                .add_prefix(&gtk::Image::from_icon_name("network-wired-symbolic"));
        }
        for service in wired {
            let connected = matches!(service.state.as_str(), "online" | "ready");
            row(
                service.display_name(),
                connected.then_some(service),
                &tr("Disconnected"),
            )
            .add_prefix(&gtk::Image::from_icon_name("network-wired-symbolic"));
        }
        for service in view
            .services
            .iter()
            .filter(|s| s.kind == "wifi" && !s.name.is_empty())
        {
            let connected = matches!(service.state.as_str(), "online" | "ready");
            let security = if service.security.iter().any(|k| k != "none") {
                tr("Secured")
            } else {
                tr("Open")
            };
            let entry = row(&service.name, connected.then_some(service), &security);
            let b = if connected {
                button("Disconnect")
            } else {
                button("Connect")
            };
            b.set_valign(Align::Center);
            b.set_sensitive(self.mode != Mode::Preview);
            let service = service.path.clone();
            action(&b, self, move |ui| {
                ui.net.note.set_text("");
                let service = service.clone();
                if connected {
                    ui.net.run(Action::Disconnect { service });
                } else {
                    ui.net.selected.replace(Some(service.clone()));
                    ui.net.run(Action::Connect { service });
                }
            });
            entry.add_prefix(&gtk::Image::from_icon_name("network-wireless-symbolic"));
            entry.add_suffix(&b);
        }
    }
}

#[cfg(test)]
impl Panel {
    pub fn check_preview(&self) {
        let row = self
            .list
            .row_at_index(1)
            .unwrap()
            .downcast::<adw::ActionRow>()
            .unwrap();
        assert_eq!(row.title(), "Studio");
        assert_eq!(
            row.subtitle().unwrap(),
            format!("<b>{}</b>", tr("Connected"))
        );
    }
}

#[test]
#[ignore = "requires a private GTK display and an active Ethernet interface"]
fn lock_link_status() {
    adw::init().unwrap();
    let interface = std::env::var("UFLINUX_TEST_INTERFACE").unwrap();
    let speed = fs::read_to_string(format!("/sys/class/net/{interface}/speed")).unwrap();
    let panel = Panel::new();
    let service = settings_core::Service {
        kind: "ethernet".into(),
        interface: interface.clone(),
        ..Default::default()
    };
    panel.update_status(&interface, Some(&service));
    let window = gtk::Window::builder().child(&panel.status).build();
    window.present();
    let main = glib::MainLoop::new(None, false);
    let timer = main.clone();
    glib::timeout_add_local_once(Duration::from_secs(1), move || timer.quit());
    main.run();
    let info = panel
        .status
        .last_child()
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap();
    let rate = speed.trim().parse::<u32>().unwrap() * 10;
    assert!(rate > 0);
    println!("{}", info.text());
    assert!(
        info.text()
            .ends_with(&link::rate_label(rate).replace(' ', "\u{a0}"))
    );
    panel.update_status("Disconnected", None);
    assert!(!info.is_mapped());
    window.destroy();
}
