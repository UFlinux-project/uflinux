use super::*;
use settings_core::bus;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs,
    io::Read,
};

pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    let status = description("Connecting to ConnMan…");
    parent.append(&status);
    let target = status.downgrade();
    app.bind_for(Surface::Full, &status, move |s| {
        if let Some(label) = target.upgrade() {
            label.set_text(if !s.network.available {
                "ConnMan is unavailable. Check its OpenRC service."
            } else if s.network.wifi_hardware_blocked {
                "Wi-Fi is disabled by a hardware switch. Enable it on the device before connecting."
            } else if s.network.wifi_software_blocked {
                "Wi-Fi is blocked in software. Turn Wi-Fi on to reconnect."
            } else {
                "ConnMan manages addresses, DNS and routes; iwd handles Wi-Fi authentication."
            });
        }
    });
    // No master Networking switch: each tab carries its own Wi-Fi/Ethernet
    // controls, and ConnMan's offline mode is only ever set from the CLI.
    tabs(app, parent, Surface::Full, false);
}

/// Wi-Fi / Ethernet / Bluetooth / VPN tabs over one size-homogeneous stack,
/// so switching tabs never resizes the page. A tab is built only once its
/// subsystem first appears in a snapshot and is hidden again if it vanishes;
/// absent subsystems cost no widgets and no bindings beyond this one.
pub fn tabs(app: &Rc<App>, parent: &gtk::Box, surface: Surface, compact: bool) {
    const TABS: [(&str, &str); 4] = [
        ("wifi", "Wi-Fi"),
        ("ethernet", "Ethernet"),
        ("bluetooth", "Bluetooth"),
        ("vpn", "VPN"),
    ];
    let stack = gtk::Stack::builder()
        .hhomogeneous(true)
        .vhomogeneous(true)
        .build();
    let updating = Rc::new(Cell::new(false));
    let changing = updating.clone();
    let weak = Rc::downgrade(app);
    stack.connect_visible_child_name_notify(move |stack| {
        if !changing.get()
            && stack.is_mapped()
            && stack.visible_child_name().as_deref() == Some("vpn")
        {
            if let Some(app) = weak.upgrade() {
                app.execute(Action::VpnActivate {}, None);
            }
        }
    });
    let switcher = gtk::StackSwitcher::new();
    switcher.set_stack(Some(&stack));
    let frame = column();
    frame.append(&switcher);
    frame.append(&stack);
    parent.append(&frame);
    let pages = Rc::new(RefCell::new(BTreeMap::<&'static str, gtk::StackPage>::new()));
    let weak = Rc::downgrade(app);
    let bound_stack = stack.clone();
    app.bind_for(surface, &stack, move |s| {
        let present = [
            s.network.technologies.iter().any(|t| t.kind == "wifi")
                || s.network.wifi_hardware_blocked
                || s.network.wifi_software_blocked,
            s.network.technologies.iter().any(|t| t.kind == "ethernet"),
            s.bluetooth.available,
            (s.vpn.available || s.vpn.activatable)
                && (matches!(surface, Surface::Full) || !s.vpn.tunnels.is_empty()),
        ];
        let Some(app) = weak.upgrade() else {
            return;
        };
        updating.set(true);
        for (index, (id, label)) in TABS.into_iter().enumerate() {
            if !pages.borrow().contains_key(id) && present[index] {
                let child = match id {
                    "wifi" => wifi_tab(&app, surface, compact),
                    "ethernet" => ethernet_tab(&app, surface, compact),
                    "bluetooth" => bluetooth_tab(&app, surface),
                    _ => vpn_tab(&app, surface),
                };
                let page = bound_stack.add_titled(&child, Some(id), label);
                pages.borrow_mut().insert(id, page);
            }
            if let Some(page) = pages.borrow().get(id) {
                page.set_visible(present[index]);
            }
        }
        updating.set(false);
    });
}

fn wifi_tab(app: &Rc<App>, surface: Surface, compact: bool) -> gtk::Box {
    let tab = column();
    toggle(
        app,
        surface,
        &tab,
        "Wi-Fi",
        |s| {
            s.network
                .technologies
                .iter()
                .any(|t| t.kind == "wifi" && t.powered)
        },
        |enabled| Action::Wifi { enabled },
    );
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.append(&button(app, "Scan", || Action::Scan {}));
    let hidden = gtk::Button::with_label("Join hidden network…");
    let weak = Rc::downgrade(app);
    hidden.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            hidden_network(&app);
        }
    });
    buttons.append(&hidden);
    let enterprise = gtk::Button::with_label("Enterprise Wi-Fi…");
    let weak = Rc::downgrade(app);
    enterprise.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            enterprise_network(&app);
        }
    });
    buttons.append(&enterprise);
    tab.append(&buttons);
    list(app, &tab, surface, compact, "wifi");
    tab
}

fn ethernet_tab(app: &Rc<App>, surface: Surface, compact: bool) -> gtk::Box {
    let tab = column();
    tab.append(&description(
        "ConnMan configures wired connections automatically.",
    ));
    list(app, &tab, surface, compact, "ethernet");
    tab
}

fn bluetooth_tab(app: &Rc<App>, surface: Surface) -> gtk::Box {
    let tab = column();
    toggle(
        app,
        surface,
        &tab,
        "Bluetooth",
        |s| s.bluetooth.powered,
        |enabled| Action::BluetoothPower { enabled },
    );
    tab.append(&button(app, "Scan", || Action::BluetoothScan {}));
    let devices = column();
    tab.append(&devices);
    let signature = Rc::new(RefCell::new(Vec::<String>::new()));
    let target = devices.downgrade();
    let weak = Rc::downgrade(app);
    app.bind_for(surface, &devices, move |s| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let listed = s.bluetooth.devices.iter().take(32).collect::<Vec<_>>();
        let now = listed
            .iter()
            .map(|d| {
                format!(
                    "{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{:?}\u{1}{:?}",
                    d.path, d.name, d.alias, d.paired, d.trusted, d.connected, d.rssi, d.battery
                )
            })
            .collect::<Vec<_>>();
        if *signature.borrow() == now {
            return;
        }
        let Some(devices) = target.upgrade() else {
            return;
        };
        *signature.borrow_mut() = now;
        clear(&devices);
        if listed.is_empty() {
            devices.append(&empty(
                "No Bluetooth devices found. Scan to look for nearby devices.",
            ));
            return;
        }
        for device in listed {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            line.add_css_class("settings-row");
            let text = column();
            text.set_hexpand(true);
            let name =
                gtk::Label::new(Some(if device.alias.is_empty() && device.name.is_empty() {
                    "Unnamed device"
                } else if device.alias.is_empty() {
                    &device.name
                } else {
                    &device.alias
                }));
            name.set_xalign(0.);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            name.add_css_class("network-name");
            text.append(&name);
            let mut status = vec![
                if device.connected {
                    "Connected"
                } else if device.paired {
                    "Paired"
                } else {
                    "Not paired"
                }
                .to_string(),
            ];
            if device.trusted {
                status.push("Trusted".into());
            }
            if let Some(battery) = device.battery {
                status.push(format!("{battery}% battery"));
            }
            if let Some(rssi) = device.rssi {
                status.push(format!("signal {rssi} dBm"));
            }
            text.append(&description(&status.join(" · ")));
            line.append(&text);
            let path = device.path.clone();
            if device.paired {
                let p = path.clone();
                line.append(&button(&app, "Unpair", move || Action::BluetoothUnpair {
                    device: p.clone(),
                }));
            } else {
                let p = path.clone();
                line.append(&button(&app, "Pair", move || Action::BluetoothPair {
                    device: p.clone(),
                }));
            }
            if device.paired {
                let p = path.clone();
                let connected = device.connected;
                line.append(&button(
                    &app,
                    if connected { "Disconnect" } else { "Connect" },
                    move || {
                        if connected {
                            Action::BluetoothDisconnect { device: p.clone() }
                        } else {
                            Action::BluetoothConnect { device: p.clone() }
                        }
                    },
                ));
            }
            let trust = gtk::CheckButton::with_label("Trusted");
            trust.set_active(device.trusted);
            let p = path.clone();
            let weak = Rc::downgrade(&app);
            trust.connect_toggled(move |b| {
                if let Some(app) = weak.upgrade() {
                    app.execute(
                        Action::BluetoothTrust {
                            device: p.clone(),
                            enabled: b.is_active(),
                        },
                        None,
                    );
                }
            });
            line.append(&trust);
            devices.append(&line);
        }
    });
    tab
}

fn vpn_tab(app: &Rc<App>, surface: Surface) -> gtk::Box {
    let tab = column();
    let activate = button(app, "Start VPN service", || Action::VpnActivate {});
    activate.set_visible(false);
    tab.append(&activate);
    app.bind_for(surface, &activate, {
        let activate = activate.downgrade();
        move |state| {
            if let Some(activate) = activate.upgrade() {
                activate.set_visible(state.vpn.activatable && !state.vpn.available);
            }
        }
    });
    let import = gtk::Button::with_label("Import WireGuard configuration…");
    let weak = Rc::downgrade(app);
    import.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            vpn_import(&app);
        }
    });
    tab.append(&import);
    let tunnels = column();
    tab.append(&tunnels);
    let signature = Rc::new(RefCell::new(Vec::<String>::new()));
    let target = tunnels.downgrade();
    let weak = Rc::downgrade(app);
    app.bind_for(surface, &tunnels, move |s| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let listed = s.vpn.tunnels.iter().take(32).collect::<Vec<_>>();
        let now = listed
            .iter()
            .map(|t| {
                format!(
                    "{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
                    t.path, t.name, t.kind, t.state, t.interface
                )
            })
            .collect::<Vec<_>>();
        if *signature.borrow() == now {
            return;
        }
        let Some(tunnels) = target.upgrade() else {
            return;
        };
        *signature.borrow_mut() = now;
        clear(&tunnels);
        if listed.is_empty() {
            tunnels.append(&empty(
                "No VPN connections yet. Import a WireGuard client configuration to add one.",
            ));
            return;
        }
        for tunnel in listed {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            line.add_css_class("settings-row");
            let text = column();
            text.set_hexpand(true);
            let name = gtk::Label::new(Some(if tunnel.name.is_empty() {
                "VPN connection"
            } else {
                &tunnel.name
            }));
            name.set_xalign(0.);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            name.add_css_class("network-name");
            text.append(&name);
            text.append(&description(&format!(
                "{} · {} · {}{}",
                tunnel.kind,
                tunnel.host,
                tunnel.state,
                if tunnel.interface.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", tunnel.interface)
                }
            )));
            line.append(&text);
            let active = ["ready", "configuration"].contains(&tunnel.state.as_str());
            let path = tunnel.path.clone();
            let p = path.clone();
            line.append(&button(
                &app,
                if active { "Disconnect" } else { "Connect" },
                move || {
                    if active {
                        Action::VpnDisconnect {
                            tunnel: path.clone(),
                        }
                    } else {
                        Action::VpnConnect {
                            tunnel: path.clone(),
                        }
                    }
                },
            ));
            line.append(&button(&app, "Remove", move || Action::VpnRemove {
                tunnel: p.clone(),
            }));
            tunnels.append(&line);
        }
    });
    tab
}

/// Parses a wg-quick style client configuration into the ConnMan WireGuard
/// session properties plus the endpoint host. Only the first [Peer] is used.
fn parse_wireguard(text: &str) -> std::result::Result<(String, BTreeMap<String, String>), String> {
    let mut section = String::new();
    let mut interface = BTreeMap::<String, String>::new();
    let mut peer = BTreeMap::<String, String>::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim().to_string());
        match section.as_str() {
            "interface" => {
                interface.entry(key).or_insert(value);
            }
            "peer" => {
                peer.entry(key).or_insert(value);
            }
            _ => {}
        }
    }
    let mut keys = BTreeMap::new();
    for (from, to, required) in [
        ("privatekey", "WireGuard.PrivateKey", true),
        ("address", "WireGuard.Address", true),
        ("listenport", "WireGuard.ListenPort", false),
    ] {
        match interface.get(from) {
            Some(value) => {
                keys.insert(to.to_string(), value.clone());
            }
            None if required => {
                return Err("The configuration is missing a [Interface] value".into());
            }
            None => {}
        }
    }
    for (from, to, required) in [
        ("publickey", "WireGuard.PublicKey", true),
        ("allowedips", "WireGuard.AllowedIPs", true),
        ("presharedkey", "WireGuard.PresharedKey", false),
        (
            "persistentkeepalive",
            "WireGuard.PersistentKeepalive",
            false,
        ),
    ] {
        match peer.get(from) {
            Some(value) => {
                keys.insert(to.to_string(), value.clone());
            }
            None if required => return Err("The configuration is missing a [Peer] value".into()),
            None => {}
        }
    }
    let endpoint = peer
        .get("endpoint")
        .ok_or("The configuration has no [Peer] Endpoint")?
        .clone();
    let (host, port) = match endpoint.strip_prefix('[') {
        Some(rest) => match (rest.find(']'), rest.rsplit_once(':')) {
            (Some(end), Some((_, port))) if port.len() < rest.len() - end => {
                (rest[..end].to_string(), Some(port.to_string()))
            }
            _ => (rest.split(']').next().unwrap_or("").to_string(), None),
        },
        None => match endpoint.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() => (host.to_string(), Some(port.to_string())),
            _ => (endpoint.clone(), None),
        },
    };
    if host.is_empty() {
        return Err("The [Peer] Endpoint has no host".into());
    }
    if let Some(port) = port {
        keys.insert("WireGuard.EndpointPort".into(), port);
    }
    Ok((host, keys))
}

fn vpn_import(app: &Rc<App>) {
    let weak = Rc::downgrade(app);
    glib::MainContext::default().spawn_local(async move {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let chooser = gtk::FileDialog::builder()
            .title("Import WireGuard configuration")
            .build();
        let Ok(file) = chooser.open_future(app.parent().as_ref()).await else {
            return;
        };
        let Some(path) = file.path() else {
            return;
        };
        let display = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let result = gio::spawn_blocking(move || {
            let file =
                fs::File::open(path).map_err(|_| "Cannot read the configuration".to_string())?;
            let mut text = String::new();
            file.take(64 * 1024 + 1)
                .read_to_string(&mut text)
                .map_err(|_| "The configuration must be UTF-8 text".to_string())?;
            if text.len() > 64 * 1024 {
                return Err("The configuration file is too large".to_string());
            }
            Ok(text)
        })
        .await
        .map_err(|_| "Cannot read the configuration".to_string());
        let (host, keys) = match result.flatten().and_then(|text| parse_wireguard(&text)) {
            Ok(parsed) => parsed,
            Err(error) => {
                app.error(&format!(
                    "{error}; expected a WireGuard client configuration with [Interface] and [Peer]"
                ));
                return;
            }
        };
        let name = display
            .rsplit_once(".conf")
            .map(|(stem, _)| stem.to_string())
            .unwrap_or(display);
        let (window, parent) = dialog(&app, "Confirm VPN connection");
        parent.append(&description(
            "Review the tunnel before saving. ConnMan stores it and connects on demand.",
        ));
        let profile = entry(&parent, "Name", &name);
        let endpoint = entry(&parent, "Endpoint host", &host);
        let mut fields = Vec::new();
        for (key, label, hidden) in [
            ("WireGuard.PrivateKey", "Private key", true),
            ("WireGuard.PublicKey", "Server public key", false),
            ("WireGuard.Address", "Tunnel address", false),
            ("WireGuard.AllowedIPs", "Allowed IPs", false),
            ("WireGuard.PresharedKey", "Preshared key (optional)", true),
            ("WireGuard.ListenPort", "Local port (optional)", false),
            ("WireGuard.EndpointPort", "Endpoint port (optional)", false),
            (
                "WireGuard.PersistentKeepalive",
                "Keepalive seconds (optional)",
                false,
            ),
        ] {
            let value = keys.get(key).map(String::as_str).unwrap_or("");
            let input = if hidden {
                secret(&parent, label, value)
            } else {
                entry(&parent, label, value)
            };
            fields.push((key, input));
        }
        parent.append(&button(&app, "Save VPN connection", move || {
            let mut keys = BTreeMap::new();
            for (key, input) in &fields {
                let value = field_text(&input).trim().to_string();
                if !value.is_empty() {
                    keys.insert((*key).to_string(), value);
                }
            }
            Action::VpnImport {
                name: field_text(&profile).to_string(),
                host: field_text(&endpoint).to_string(),
                keys,
            }
        }));
        window.present();
    });
}

pub fn list(app: &Rc<App>, parent: &gtk::Box, surface: Surface, compact: bool, kind: &str) {
    let model = gtk::StringList::new(&[]);
    let selection = gtk::NoSelection::new(Some(model.clone()));
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        item.set_child(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
    });
    let weak = Rc::downgrade(app);
    factory.connect_bind(move |_, object| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        let Some(value) = item.item().and_downcast::<gtk::StringObject>() else {
            return;
        };
        let Ok(service) = serde_json::from_str::<Service>(&value.string()) else {
            return;
        };
        let container = item.child().and_downcast::<gtk::Box>().unwrap();
        clear(&container);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.add_css_class("settings-row");
        let text = column();
        text.set_hexpand(true);
        let name = gtk::Label::new(Some(if service.name.is_empty() {
            "Unnamed / hidden network"
        } else {
            &service.name
        }));
        name.set_xalign(0.);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.add_css_class("network-name");
        text.append(&name);
        text.append(&description(&format!(
            "{} · {}{}",
            service.kind,
            service.state,
            if service.kind == "wifi" {
                format!(
                    " · {}% · {}",
                    service.strength,
                    service.security.join(" / ")
                )
            } else {
                String::new()
            }
        )));
        line.append(&text);
        let active =
            ["ready", "online", "association", "configuration"].contains(&service.state.as_str());
        let path = service.path.clone();
        line.append(&button(
            &app,
            if active { "Disconnect" } else { "Connect" },
            move || {
                if active {
                    Action::Disconnect {
                        service: path.clone(),
                    }
                } else {
                    Action::Connect {
                        service: path.clone(),
                    }
                }
            },
        ));
        if !compact {
            let details = gtk::Button::from_icon_name("emblem-system-symbolic");
            details.set_tooltip_text(Some("Connection settings"));
            let weak = Rc::downgrade(&app);
            details.connect_clicked(move |_| {
                if let Some(app) = weak.upgrade() {
                    connection(&app, service.clone());
                }
            });
            line.append(&details);
        }
        container.append(&line);
    });
    let list = gtk::ListView::new(Some(selection), Some(factory));
    list.set_single_click_activate(false);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(if compact { 96 } else { 180 })
        .max_content_height(if compact { 220 } else { 460 })
        .propagate_natural_height(true)
        .child(&list)
        .build();
    parent.append(&scroll);
    let signature = Rc::new(RefCell::new(Vec::<String>::new()));
    let weak_model = model.downgrade();
    let kind = kind.to_string();
    app.bind_for(surface, &list, move |s| {
        let services = s
            .network
            .services
            .iter()
            .filter(|service| service.kind == kind)
            .take(if compact { 32 } else { 128 })
            .collect::<Vec<_>>();
        let values = services
            .iter()
            .filter_map(|s| serde_json::to_string(s).ok())
            .collect::<Vec<_>>();
        let mut previous = signature.borrow_mut();
        if *previous == values {
            return;
        }
        if let Some(model) = weak_model.upgrade() {
            let prefix = previous
                .iter()
                .zip(&values)
                .take_while(|(a, b)| a == b)
                .count();
            let suffix = previous[prefix..]
                .iter()
                .rev()
                .zip(values[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            let refs = values[prefix..values.len() - suffix]
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            model.splice(
                prefix as u32,
                (previous.len() - prefix - suffix) as u32,
                &refs,
            );
        }
        *previous = values;
    });
}
pub fn authentication(app: &Rc<App>, request: AuthRequest) {
    let inline = app.quick_auth.borrow().clone();
    let (window, parent) = if let Some(parent) = inline {
        clear(&parent);
        (None, parent)
    } else {
        let (window, parent) = dialog(app, "Wi-Fi authentication");
        app.auth_window.replace(Some(window.clone()));
        (Some(window), parent)
    };
    parent.append(&description(&format!("Connect to {}", request.name)));
    let mut fields = Vec::new();
    for field in &request.fields {
        let input = if field.secret {
            secret(&parent, &field.name, "")
        } else {
            entry(&parent, &field.name, "")
        };
        fields.push((field.name.clone(), input));
    }
    let fields = Rc::new(fields);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let submitted = Rc::new(Cell::new(false));
    let submit = gtk::Button::with_label("Connect");
    submit.add_css_class("suggested-action");
    let weak = Rc::downgrade(app);
    let values = fields.clone();
    let done = submitted.clone();
    let id = request.id;
    submit.connect_clicked(move |button| {
        if let Some(app) = weak.upgrade() {
            let response = values
                .iter()
                .map(|(name, entry)| (name.clone(), field_text(&entry).to_string()))
                .collect();
            done.set(true);
            app.execute(
                Action::AuthReply {
                    id,
                    values: response,
                },
                Some(button.clone().upcast()),
            );
            for (_, entry) in values.iter() {
                set_field_text(entry, "");
            }
        }
    });
    buttons.append(&submit);
    buttons.append(&button(app, "Cancel", move || Action::AuthCancel { id }));
    parent.append(&buttons);
    if let Some(window) = window {
        let weak = Rc::downgrade(app);
        window.on_close(move || {
            if !submitted.get() {
                if let Some(app) = weak.upgrade() {
                    if app
                        .state
                        .borrow()
                        .network
                        .authentication
                        .as_ref()
                        .is_some_and(|r| r.id == id)
                    {
                        app.execute(Action::AuthCancel { id }, None);
                    }
                }
            }
        });
        window.present();
    }
    if let Some((_, entry)) = fields.first() {
        focus(entry);
    }
}
fn hidden_network(app: &Rc<App>) {
    let (window, parent) = dialog(app, "Join hidden Wi-Fi");
    let ssid = entry(&parent, "Network name (SSID)", "");
    let password = secret(&parent, "Password", "");
    parent.append(&description(
        "Leave the password empty for an open network. The exact network name is required.",
    ));
    parent.append(&button(app, "Connect", move || Action::ConnectHidden {
        ssid: field_text(&ssid).to_string(),
        passphrase: field_text(&password).to_string(),
    }));
    window.present();
}
fn connection(app: &Rc<App>, service: Service) {
    let (window, parent) = dialog(
        app,
        if service.name.is_empty() {
            "Connection"
        } else {
            &service.name
        },
    );
    parent.append(&description(&format!(
        "{} · {} · {}",
        service.interface, service.address, service.state
    )));
    parent.append(&description(&format!(
        "Current IPv4: {}\nCurrent IPv6: {}\nDNS: {}",
        service
            .ipv4
            .get("Address")
            .map(String::as_str)
            .unwrap_or("Unavailable"),
        service
            .ipv6
            .get("Address")
            .map(String::as_str)
            .unwrap_or("Unavailable"),
        service.dns.join(", ")
    )));
    let autoconnect = gtk::CheckButton::with_label("Connect automatically");
    autoconnect.set_active(service.autoconnect);
    parent.append(&autoconnect);
    let p = service.path.clone();
    let weak = Rc::downgrade(app);
    autoconnect.connect_toggled(move |b| {
        if let Some(app) = weak.upgrade() {
            app.execute(
                Action::AutoConnect {
                    service: p.clone(),
                    enabled: b.is_active(),
                },
                None,
            );
        }
    });
    let advanced = gtk::Expander::builder()
        .label("Addresses, DNS and proxy")
        .build();
    let form = column();
    advanced.set_child(Some(&form));
    parent.append(&advanced);
    let v4method = choose(
        &form,
        "IPv4",
        &[
            ("dhcp", "Automatic (DHCP)"),
            ("manual", "Manual"),
            ("off", "Disabled"),
        ],
        service
            .config
            .ipv4
            .get("Method")
            .map(String::as_str)
            .unwrap_or("dhcp"),
    );
    let v4address = entry(
        &form,
        "IPv4 address",
        service
            .config
            .ipv4
            .get("Address")
            .map(String::as_str)
            .unwrap_or(""),
    );
    let v4mask = entry(
        &form,
        "Netmask",
        service
            .config
            .ipv4
            .get("Netmask")
            .map(String::as_str)
            .unwrap_or("255.255.255.0"),
    );
    let v4gateway = entry(
        &form,
        "IPv4 gateway",
        service
            .config
            .ipv4
            .get("Gateway")
            .map(String::as_str)
            .unwrap_or(""),
    );
    let v6method = choose(
        &form,
        "IPv6",
        &[
            ("auto", "Automatic"),
            ("manual", "Manual"),
            ("off", "Disabled"),
        ],
        service
            .config
            .ipv6
            .get("Method")
            .map(String::as_str)
            .unwrap_or("auto"),
    );
    let v6address = entry(
        &form,
        "IPv6 address",
        service
            .config
            .ipv6
            .get("Address")
            .map(String::as_str)
            .unwrap_or(""),
    );
    let v6prefix = entry(
        &form,
        "Prefix length",
        service
            .config
            .ipv6
            .get("PrefixLength")
            .map(String::as_str)
            .unwrap_or("64"),
    );
    let v6gateway = entry(
        &form,
        "IPv6 gateway",
        service
            .config
            .ipv6
            .get("Gateway")
            .map(String::as_str)
            .unwrap_or(""),
    );
    let dns = entry(&form, "DNS servers", &service.config.dns.join(", "));
    let domains = entry(&form, "Search domains", &service.config.domains.join(", "));
    parent.append(&description(
        "Leave DNS and search domains empty to use the network’s automatic configuration.",
    ));
    let proxy = choose(
        &form,
        "Proxy",
        &[
            ("direct", "None"),
            ("auto", "Automatic (PAC)"),
            ("manual", "Manual"),
        ],
        &service.proxy.method,
    );
    let proxyurl = entry(&form, "PAC URL", &service.proxy.url);
    let servers = entry(&form, "Proxy servers", &service.proxy.servers.join(", "));
    let excludes = entry(
        &form,
        "Proxy exceptions",
        &service.proxy.excludes.join(", "),
    );
    let path = service.path.clone();
    parent.append(&button(app, "Apply connection settings", move || {
        let mut ipv4 = BTreeMap::from([(
            "Method".into(),
            ["dhcp", "manual", "off"][v4method.selected().min(2) as usize].into(),
        )]);
        if v4method.selected() == 1 {
            for (key, value) in [
                ("Address", field_text(&v4address)),
                ("Netmask", field_text(&v4mask)),
                ("Gateway", field_text(&v4gateway)),
            ] {
                if !value.is_empty() {
                    ipv4.insert(key.into(), value.to_string());
                }
            }
        }
        let mut ipv6 = BTreeMap::from([(
            "Method".into(),
            ["auto", "manual", "off"][v6method.selected().min(2) as usize].into(),
        )]);
        if v6method.selected() == 1 {
            for (key, value) in [
                ("Address", field_text(&v6address)),
                ("PrefixLength", field_text(&v6prefix)),
                ("Gateway", field_text(&v6gateway)),
            ] {
                if !value.is_empty() {
                    ipv6.insert(key.into(), value.to_string());
                }
            }
        }
        Action::ConfigureConnection {
            service: path.clone(),
            config: ConnectionConfig {
                ipv4,
                ipv6,
                dns: split(&field_text(&dns)),
                domains: split(&field_text(&domains)),
                proxy: Proxy {
                    method: ["direct", "auto", "manual"][proxy.selected().min(2) as usize].into(),
                    url: field_text(&proxyurl).to_string(),
                    servers: split(&field_text(&servers)),
                    excludes: split(&field_text(&excludes)),
                },
            },
        }
    }));
    let routes = gtk::Button::with_label("Additional routes…");
    let weak = Rc::downgrade(app);
    let s = service.clone();
    routes.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            route_dialog(&app, &s);
        }
    });
    parent.append(&routes);
    let path = service.path.clone();
    parent.append(&button(app, "Forget this connection", move || {
        Action::Forget {
            service: path.clone(),
        }
    }));
    window.present();
}
fn split(value: &str) -> Vec<String> {
    value
        .split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}
fn route_dialog(app: &Rc<App>, service: &Service) {
    let (window, parent) = dialog(app, "Additional routes");
    parent.append(&description("Routes are saved for this connection and restored when it connects. Only routes created by UFLinux Settings are removed."));
    let current = route_summary(&service.interface);
    parent.append(&description(&current));
    let rows = Rc::new(RefCell::new(Vec::<(Field, Field, Field)>::new()));
    let group = column();
    parent.append(&group);
    let add = gtk::Button::with_label("Add route");
    let list = rows.clone();
    let target = group.clone();
    add.connect_clicked(move |_| add_route(&target, &list, None));
    parent.append(&add);
    let path = service.path.clone();
    let values = rows.clone();
    parent.append(&button(app, "Save additional routes", move || {
        Action::System {
            operation: SystemAction::SetRoutes {
                service: path.clone(),
                routes: values
                    .borrow()
                    .iter()
                    .map(|(destination, gateway, metric)| Route {
                        destination: field_text(&destination).to_string(),
                        gateway: if field_text(&gateway).is_empty() {
                            None
                        } else {
                            Some(field_text(&gateway).to_string())
                        },
                        metric: field_text(&metric).parse().unwrap_or(u32::MAX),
                    })
                    .collect(),
            },
        }
    }));
    let path = service.path.clone();
    let target = group.clone();
    let list = rows.clone();
    let weak = Rc::downgrade(app);
    glib::MainContext::default().spawn_local(async move {
        match bus::execute(&Action::System {
            operation: SystemAction::GetRoutes { service: path },
        })
        .await
        {
            Ok(value) => {
                if let Ok(routes) = serde_json::from_value::<Vec<Route>>(value) {
                    for route in routes {
                        add_route(&target, &list, Some(route));
                    }
                }
            }
            Err(e) => {
                if let Some(app) = weak.upgrade() {
                    app.error(&e);
                }
            }
        }
    });
    window.present();
}
fn add_route(
    parent: &gtk::Box,
    rows: &Rc<RefCell<Vec<(Field, Field, Field)>>>,
    route: Option<Route>,
) {
    let group = group_box("");
    let destination = entry(
        &group,
        "Destination (CIDR)",
        route.as_ref().map(|r| r.destination.as_str()).unwrap_or(""),
    );
    let gateway = entry(
        &group,
        "Gateway (optional)",
        route
            .as_ref()
            .and_then(|r| r.gateway.as_deref())
            .unwrap_or(""),
    );
    let metric = entry(
        &group,
        "Metric",
        &route.as_ref().map(|r| r.metric).unwrap_or(100).to_string(),
    );
    rows.borrow_mut()
        .push((destination.clone(), gateway, metric));
    let remove = gtk::Button::with_label("Remove route");
    let list = rows.clone();
    let container = parent.downgrade();
    let target = group.downgrade();
    remove.connect_clicked(move |_| {
        list.borrow_mut().retain(|(d, _, _)| d != &destination);
        if let (Some(parent), Some(target)) = (container.upgrade(), target.upgrade()) {
            parent.remove(&target);
        }
    });
    group.append(&remove);
    parent.append(&group);
}
fn route_summary(interface: &str) -> String {
    let mut lines = Vec::new();
    for line in fs::read_to_string("/proc/net/route")
        .unwrap_or_default()
        .lines()
        .skip(1)
    {
        let p = line.split_whitespace().collect::<Vec<_>>();
        if p.len() < 8 || p[0] != interface {
            continue;
        }
        let ip = |s: &str| {
            u32::from_str_radix(s, 16)
                .ok()
                .map(|n| std::net::Ipv4Addr::from(n.to_le_bytes()))
        };
        if let (Some(destination), Some(gateway), Ok(mask)) =
            (ip(p[1]), ip(p[2]), u32::from_str_radix(p[7], 16))
        {
            lines.push(format!(
                "{}/{} via {} · metric {}",
                destination,
                mask.count_ones(),
                gateway,
                p[6]
            ));
        }
    }
    for line in fs::read_to_string("/proc/net/ipv6_route")
        .unwrap_or_default()
        .lines()
    {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.len() != 10 || fields[9] != interface {
            continue;
        }
        let address = |s: &str| {
            u128::from_str_radix(s, 16)
                .ok()
                .map(std::net::Ipv6Addr::from)
        };
        if let (Some(destination), Ok(prefix), Some(gateway), Ok(metric)) = (
            address(fields[0]),
            u8::from_str_radix(fields[1], 16),
            address(fields[4]),
            u32::from_str_radix(fields[5], 16),
        ) {
            lines.push(format!(
                "{destination}/{prefix} via {gateway} · metric {metric}"
            ));
        }
    }
    if lines.is_empty() {
        "No active routes for this interface.".into()
    } else {
        format!("Active routes:\n{}", lines.join("\n"))
    }
}
fn certificate(app: &Rc<App>, parent: &gtk::Box, label: &str) -> Rc<RefCell<String>> {
    let value = Rc::new(RefCell::new(String::new()));
    let button = gtk::Button::with_label("Choose file…");
    parent.append(&row(label, &button));
    let weak = Rc::downgrade(app);
    let data = value.clone();
    button.connect_clicked(move |button| {
        let weak = weak.clone();
        let data = data.clone();
        let target = button.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let chooser = gtk::FileDialog::builder()
                .title("Import certificate or private key")
                .build();
            if let Ok(file) = chooser.open_future(app.parent().as_ref()).await {
                if let Some(path) = file.path() {
                    let display = path
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let result = gio::spawn_blocking(move || {
                        let file = fs::File::open(path).map_err(|_| "Cannot read certificate")?;
                        let mut text = String::new();
                        file.take(128 * 1024 + 1)
                            .read_to_string(&mut text)
                            .map_err(|_| "Certificate must be PEM text")?;
                        if text.len() > 128 * 1024 {
                            return Err("Certificate file is too large");
                        }
                        Ok(text)
                    })
                    .await;
                    match result {
                        Ok(Ok(text)) => {
                            data.replace(text);
                            if let Some(button) = target.upgrade() {
                                button.set_label(&display);
                            }
                        }
                        _ => app.error(
                            "Cannot import certificate/key; use a PEM file smaller than 128 KiB",
                        ),
                    }
                }
            }
        });
    });
    value
}
fn enterprise_network(app: &Rc<App>) {
    let (window, parent) = dialog(app, "Enterprise Wi-Fi");
    parent.append(&description("Server verification is required. Obtain the CA certificate and server domain from your network administrator."));
    let ssid = entry(&parent, "Network name", "");
    let method = choose(
        &parent,
        "Authentication",
        &[
            ("PEAP", "PEAP / MSCHAPv2"),
            ("TTLS", "TTLS / PAP"),
            ("TLS", "TLS / certificate"),
        ],
        "PEAP",
    );
    let identity = entry(&parent, "Identity", "");
    let anonymous = entry(&parent, "Anonymous identity (optional)", "");
    let password = secret(&parent, "Password", "");
    let domain = entry(&parent, "Server domain", "");
    let ca = certificate(app, &parent, "CA certificate");
    let cert = certificate(app, &parent, "Client certificate (TLS)");
    let key = certificate(app, &parent, "Client key (TLS)");
    let key_password = secret(&parent, "Key password (optional)", "");
    parent.append(&button(app, "Save enterprise profile", move || {
        Action::System {
            operation: SystemAction::Enterprise {
                profile: Enterprise {
                    ssid: field_text(&ssid).to_string(),
                    method: ["PEAP", "TTLS", "TLS"][method.selected().min(2) as usize].into(),
                    identity: field_text(&identity).to_string(),
                    anonymous_identity: field_text(&anonymous).to_string(),
                    password: field_text(&password).to_string(),
                    server_domain: field_text(&domain).to_string(),
                    ca_pem: ca.borrow().clone(),
                    client_certificate_pem: cert.borrow().clone(),
                    private_key_pem: key.borrow().clone(),
                    key_password: field_text(&key_password).to_string(),
                },
            },
        }
    }));
    parent.append(&description("After saving, scan and connect using the connection list. ConnMan will manage the connection; iwd reads the protected profile."));
    window.present();
}

#[cfg(test)]
mod tests {
    use super::parse_wireguard;

    const SAMPLE: &str = "[Interface]
PrivateKey = aA5Z8c0g0I2Yq8rGkIsS0o3lWp6Zw1TfCvBnXm0KdUo=
Address = 10.0.0.2/32
ListenPort = 51820
DNS = 10.0.0.1

[Peer]
PublicKey = q3A9B0TgVZ3Yp1rGkIsS0o3lWp6Zw1TfCvBnXm0KdUm=
PresharedKey = Iy9xTv5B3n0mZ0eQ6rW8sA2cVd7Lp4KfYh1JtGxMbUo=
Endpoint = vpn.example.com:51820
AllowedIPs = 0.0.0.0/0, ::/0
PersistentKeepalive = 25
";

    #[test]
    fn parses_wg_quick_conf() {
        let (host, keys) = parse_wireguard(SAMPLE).expect("sample parses");
        assert_eq!(host, "vpn.example.com");
        assert_eq!(
            keys["WireGuard.PrivateKey"],
            "aA5Z8c0g0I2Yq8rGkIsS0o3lWp6Zw1TfCvBnXm0KdUo="
        );
        assert_eq!(keys["WireGuard.Address"], "10.0.0.2/32");
        assert_eq!(keys["WireGuard.ListenPort"], "51820");
        assert_eq!(
            keys["WireGuard.PublicKey"],
            "q3A9B0TgVZ3Yp1rGkIsS0o3lWp6Zw1TfCvBnXm0KdUm="
        );
        assert_eq!(
            keys["WireGuard.PresharedKey"],
            "Iy9xTv5B3n0mZ0eQ6rW8sA2cVd7Lp4KfYh1JtGxMbUo="
        );
        assert_eq!(keys["WireGuard.AllowedIPs"], "0.0.0.0/0, ::/0");
        assert_eq!(keys["WireGuard.PersistentKeepalive"], "25");
        assert_eq!(keys["WireGuard.EndpointPort"], "51820");
        assert!(!keys.contains_key("WireGuard.DNS"));
    }

    #[test]
    fn parses_ipv6_bracketed_endpoint() {
        let conf = "[Interface]\nPrivateKey = k\nAddress = fd00::2/128\n\n[Peer]\nPublicKey = p\nEndpoint = [2001:db8::1]:443\nAllowedIPs = ::/0\n";
        let (host, keys) = parse_wireguard(conf).expect("bracketed endpoint parses");
        assert_eq!(host, "2001:db8::1");
        assert_eq!(keys["WireGuard.EndpointPort"], "443");
    }

    #[test]
    fn rejects_incomplete_conf() {
        assert!(parse_wireguard("[Interface]\nPrivateKey = k\n").is_err());
        assert!(parse_wireguard(
            "[Interface]\nPrivateKey = k\nAddress = a\n\n[Peer]\nPublicKey = p\nAllowedIPs = x\n"
        )
        .is_err());
        assert!(parse_wireguard("garbage").is_err());
    }
}
