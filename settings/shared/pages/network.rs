use crate::{
    app::{App, Surface},
    widgets::*,
};
use adw::prelude::*;
use gtk::{gio, glib};
use settings_core::*;
use std::rc::Rc;

#[path = "flyout.rs"]
#[cfg(uflinux_setup)]
mod setup_flyout;
#[cfg(not(uflinux_setup))]
use super::flyout;
#[path = "network_link.rs"]
mod link;
#[cfg(uflinux_setup)]
use setup_flyout as flyout;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs,
    io::Read,
};

pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    #[cfg(uflinux_adwaita)]
    let (_, status) = summary(
        app,
        parent,
        "Connections",
        "network-workgroup-symbolic",
        |s| {
            s.network.available
                && !s.network.offline
                && s.network
                    .services
                    .iter()
                    .any(|service| connected(&service.state))
        },
    );
    #[cfg(not(uflinux_adwaita))]
    let status = {
        let status = description(NO_TEXT);
        parent.append(&status);
        status
    };
    let target = status.downgrade();
    app.bind_for(Surface::Full, &status, move |s| {
        if let Some(label) = target.upgrade() {
            // The status sentence is composed by the service in English, so the parts it is built
            // from are looked up here, before the network's name is put in.
            let text = settings_core::panel::network_status_in(s, |part| tr(part).into());
            label.set_text(&text.1);
        }
    });
    // No master Networking switch: each tab carries its own Wi-Fi/Ethernet
    // controls, and ConnMan's offline mode is only ever set from the CLI.
    tabs(app, parent, Surface::Full, false);
}

/// Wi-Fi / Ethernet / VPN tabs over one size-homogeneous stack,
/// so switching tabs never resizes the page. A tab is built only once its
/// subsystem first appears in a snapshot and is hidden again if it vanishes;
/// absent subsystems cost no widgets and no bindings beyond this one.
pub fn tabs(app: &Rc<App>, parent: &gtk::Box, surface: Surface, compact: bool) {
    const TABS: [(&str, &str, &str); 3] = [
        ("wifi", flyout::mark("Wi-Fi"), "network-wireless-symbolic"),
        (
            "ethernet",
            flyout::mark("Ethernet"),
            "network-wired-symbolic",
        ),
        ("vpn", flyout::mark("VPN"), "network-vpn-symbolic"),
    ];
    let (stack, switcher) = flyout::tabs();
    stack.set_widget_name("page-tabs");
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
    if !compact {
        switcher.set_halign(gtk::Align::Center);
        #[cfg(uflinux_setup)]
        switcher.set_display_mode(adw::InlineViewSwitcherDisplayMode::Labels);
    }
    #[cfg(not(uflinux_setup))]
    let empty_state = compact.then(|| {
        let slot = flyout::header(app, parent, "network");
        slot.append(&gtk::Label::new(Some(&tr("Wi-Fi"))));
        let radio = flyout::switch(app, surface, &tr("Wi-Fi"), wifi_enabled, |enabled| {
            Action::Wifi { enabled }
        });
        slot.append(&radio);
        slot.set_visible(false);
        stack.connect_visible_child_name_notify(move |stack| {
            slot.set_visible(stack.visible_child_name().as_deref() == Some("wifi"));
        });
        let target = radio.downgrade();
        app.bind_for(surface, &radio, move |s| {
            if let Some(radio) = target.upgrade() {
                radio.set_sensitive(wifi_can_toggle(s));
            }
        });
        let empty = description(NO_TEXT);
        parent.append(&empty);
        empty
    });
    #[cfg(uflinux_setup)]
    let empty_state = {
        let empty = description(NO_TEXT);
        parent.append(&empty);
        Some(empty)
    };
    let frame = column();
    frame.append(&switcher);
    frame.append(&stack);
    parent.append(&frame);
    #[cfg(not(uflinux_setup))]
    if compact {
        app.watch_network_addresses(parent);
    }
    let weak = Rc::downgrade(app);
    let bound_stack = stack.downgrade();
    let frame = frame.downgrade();
    let tabs = switcher.downgrade();
    app.bind_for(surface, &stack, move |s| {
        let present = [
            s.network.technologies.iter().any(|t| t.kind == "wifi")
                || s.network.wifi_hardware_blocked
                || s.network.wifi_software_blocked,
            s.network.technologies.iter().any(|t| t.kind == "ethernet"),
            (s.vpn.available || s.vpn.activatable)
                && (matches!(surface, Surface::Full) || !s.vpn.tunnels.is_empty()),
        ];
        let (Some(app), Some(bound_stack), Some(frame), Some(tabs)) = (
            weak.upgrade(),
            bound_stack.upgrade(),
            frame.upgrade(),
            tabs.upgrade(),
        ) else {
            return;
        };
        let missing = !present.contains(&true);
        if let Some(empty) = &empty_state {
            let authenticating = s.network.authentication.is_some();
            empty.set_visible(missing && !authenticating);
            frame.set_visible(!missing && !authenticating);
            if missing {
                empty.set_text(&if !s.network.available {
                    tr("Network unavailable")
                } else if s.network.offline {
                    tr("Networking disabled")
                } else {
                    tr("No network adapters found")
                });
            }
        }
        tabs.set_visible(present.iter().filter(|v| **v).count() > 1);
        if missing {
            // Libadwaita 1.10 expects a selected page during selection changes.
            tabs.set_stack(None);
        }
        updating.set(true);
        // Show newly available pages before hiding the current selection.
        for ((id, label, icon), _) in TABS
            .into_iter()
            .zip(present)
            .filter(|(_, visible)| *visible)
        {
            if let Some(child) = bound_stack.child_by_name(id) {
                bound_stack.page(&child).set_visible(true);
                child.set_visible(true);
            } else {
                let child = match id {
                    "wifi" => wifi_tab(&app, surface, compact),
                    "ethernet" => ethernet_tab(&app, surface, compact),
                    _ => vpn_tab(&app, surface),
                };
                child.set_widget_name(id);
                bound_stack.add_titled_with_icon(&child, Some(id), &tr(label), icon);
            }
        }
        for ((id, _, _), _) in TABS
            .into_iter()
            .zip(present)
            .filter(|(_, visible)| !visible)
        {
            if let Some(child) = bound_stack.child_by_name(id) {
                bound_stack.page(&child).set_visible(false);
                child.set_visible(false);
            }
        }
        if !missing && tabs.stack().is_none() {
            tabs.set_stack(Some(&bound_stack));
        }
        updating.set(false);
    });
}

fn wifi_enabled(s: &Snapshot) -> bool {
    !s.network.wifi_hardware_blocked
        && !s.network.wifi_software_blocked
        && s.network
            .technologies
            .iter()
            .any(|t| t.kind == "wifi" && t.powered)
}

// GTK maps this button only when the panel, Wi-Fi tab and ready toolbar
// are all visible. A pending scan survives a quick tab switch or reopen.
#[cfg(not(uflinux_setup))]
fn quick_scan(app: &Rc<App>) -> gtk::Button {
    // The same verb the page's own button uses for `Action::Scan`.
    let refresh = flyout::icon_button("view-refresh-symbolic", &tr("Scan"));
    refresh.add_css_class("wifi-refresh");
    let spinner = adw::Spinner::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .width_request(16)
        .height_request(16)
        .build();
    let weak = Rc::downgrade(app);
    let start = Rc::new(move |button: &gtk::Button, manual: bool| {
        let Some(app) = weak.upgrade() else { return };
        if !button.is_mapped() || !button.is_sensitive() || !wifi_ready(&app.state.borrow()) {
            return;
        }
        button.set_sensitive(false);
        button.update_state(&[gtk::accessible::State::Busy(true)]);
        button.set_child(Some(&spinner));
        let button = button.downgrade();
        let weak = Rc::downgrade(&app);
        app.refresh_quick(Action::Scan {}, move |result| {
            if let Some(button) = button.upgrade() {
                button.set_icon_name("view-refresh-symbolic");
                button.update_state(&[gtk::accessible::State::Busy(false)]);
                button.set_sensitive(true);
                if manual
                    && button.is_mapped()
                    && let Err(error) = result
                    && let Some(app) = weak.upgrade()
                {
                    app.error(&error);
                }
            }
        });
    });
    let auto = start.clone();
    refresh.connect_map(move |button| auto(button, false));
    refresh.connect_clicked(move |button| start(button, true));
    refresh
}

fn wifi_can_toggle(s: &Snapshot) -> bool {
    s.network.available && !s.network.wifi_hardware_blocked
}

fn wifi_ready(s: &Snapshot) -> bool {
    wifi_can_toggle(s)
        && !s.network.offline
        && s.network.authentication.is_none()
        && wifi_enabled(s)
}

fn wifi_tab(
    app: &Rc<App>,
    surface: Surface,
    #[cfg_attr(uflinux_setup, allow(unused_variables))] compact: bool,
) -> gtk::Box {
    let tab = column();
    let warning = description(NO_TEXT);
    tab.append(&warning);
    let weak = warning.downgrade();
    app.bind_for(surface, &warning, move |s| {
        if let Some(label) = weak.upgrade() {
            let text = if s.network.wifi_hardware_blocked {
                tr("Use the hardware switch to enable Wi-Fi.")
            } else if s.network.wifi_software_blocked {
                tr("Wi-Fi is blocked. Turn Wi-Fi on to reconnect.")
            } else if !wifi_enabled(s) {
                tr("Wi-Fi disabled")
            } else {
                tr(NO_TEXT)
            };
            label.set_text(&text);
            label.set_visible(!text.is_empty());
        }
    });
    let hidden = gtk::Button::with_label(&crate::widgets::tr("Join hidden network…"));
    let weak = Rc::downgrade(app);
    hidden.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            hidden_network(&app);
        }
    });
    let enterprise = gtk::Button::with_label(&crate::widgets::tr("Enterprise Wi-Fi…"));
    let weak = Rc::downgrade(app);
    enterprise.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            enterprise_network(&app);
        }
    });
    #[cfg(not(uflinux_setup))]
    if compact {
        let toolbar = flyout::line();
        let heading = flyout::label(&tr("Available networks"));
        heading.add_css_class("heading");
        toolbar.append(&heading);
        toolbar.append(&quick_scan(app));
        toolbar.append(&flyout::more(app, &[&hidden, &enterprise]));
        tab.append(&toolbar);
        let networks = column();
        tab.append(&networks);
        list(app, &networks, surface, true, "wifi");
        let target = networks.downgrade();
        app.bind_for(surface, &networks, move |s| {
            if let Some(networks) = target.upgrade() {
                let ready = wifi_ready(s);
                networks.set_visible(ready);
                toolbar.set_visible(ready);
            }
        });
        return tab;
    }
    let radio = toggle_with_icon(
        app,
        surface,
        &tab,
        "Wi-Fi",
        "network-wireless-symbolic",
        true,
        wifi_enabled,
        |enabled| Action::Wifi { enabled },
    );
    #[cfg(uflinux_adwaita)]
    let buttons = actions();
    #[cfg(not(uflinux_adwaita))]
    let buttons = flyout::line();
    buttons.append(&button(app, "Scan", || Action::Scan {}));
    buttons.append(&hidden);
    buttons.append(&enterprise);
    let networks = column();
    networks.append(&buttons);
    tab.append(&networks);
    list(app, &networks, surface, false, "wifi");
    let radio = radio.downgrade();
    let target = networks.downgrade();
    app.bind_for(surface, &networks, move |s| {
        if let (Some(radio), Some(networks)) = (radio.upgrade(), target.upgrade()) {
            radio.set_sensitive(wifi_can_toggle(s));
            networks.set_visible(wifi_ready(s));
        }
    });
    tab
}

fn ethernet_tab(app: &Rc<App>, surface: Surface, compact: bool) -> gtk::Box {
    let tab = column();
    if !compact {
        tab.append(&description(
            "ConnMan configures wired connections automatically.",
        ));
    }
    list(app, &tab, surface, compact, "ethernet");
    tab
}

pub(super) fn connected(state: &str) -> bool {
    matches!(state, "ready" | "online")
}

// Measure both translated actions so a state change cannot rewrap the name.
fn connection_button(button: &gtk::Button, active: bool) {
    let labels = gtk::Stack::new();
    let connect = gtk::Label::new(Some(&tr("Connect")));
    let disconnect = gtk::Label::new(Some(&tr("Disconnect")));
    labels.add_child(&connect);
    labels.add_child(&disconnect);
    let current = if active { &disconnect } else { &connect };
    labels.set_visible_child(current);
    button.set_child(Some(&labels));
    button.update_property(&[gtk::accessible::Property::Label(&current.text())]);
    button.set_valign(gtk::Align::Center);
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
    if matches!(surface, Surface::Full) {
        let import =
            gtk::Button::with_label(&crate::widgets::tr("Import WireGuard configuration…"));
        let weak = Rc::downgrade(app);
        import.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                vpn_import(&app);
            }
        });
        tab.append(&import);
    }
    let tunnels = column();
    let native = matches!(surface, Surface::Quick).then(|| flyout::compound_list(&tunnels));
    if native.is_some() {
        tunnels.set_spacing(0);
        tab.append(&flyout::scroll(&tunnels));
    } else {
        tab.append(&tunnels);
    }
    let signature = RefCell::new(None);
    let cached = RefCell::new(BTreeMap::new());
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
                    "{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
                    t.path, t.name, t.kind, t.state, t.interface, t.host
                )
            })
            .collect::<Vec<_>>();
        if signature.borrow().as_ref() == Some(&now) {
            return;
        }
        let Some(tunnels) = target.upgrade() else {
            return;
        };
        let mut cache = cached.borrow_mut();
        if let Some(list) = &native {
            cache.retain(|key, row: &mut gtk::ListBoxRow| {
                let keep = now.contains(key);
                if !keep {
                    list.remove(row);
                }
                keep
            });
        } else {
            clear(&tunnels);
        }
        if listed.is_empty() && native.is_none() {
            signature.replace(Some(now));
            tunnels.append(&empty(
                "No VPN connections yet. Import a WireGuard client configuration to add one.",
            ));
            return;
        }
        for (index, (tunnel, key)) in listed.into_iter().zip(&now).enumerate() {
            if let Some(list) = &native
                && let Some(row) = cache.get(key)
            {
                if row.index() != index as i32 {
                    list.remove(row);
                    list.insert(row, index as i32);
                }
                continue;
            }
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            line.add_css_class("settings-row");
            let header = if matches!(surface, Surface::Full) {
                line.add_css_class("card");
                line.set_orientation(gtk::Orientation::Vertical);
                let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                line.append(&header);
                header
            } else {
                line.clone()
            };
            header.append(&device_icon(
                "network-vpn-symbolic",
                connected(&tunnel.state),
            ));
            let text = column();
            text.set_spacing(3);
            text.set_hexpand(true);
            let name = flyout::name_label(&tunnel.name);
            if tunnel.name.is_empty() {
                name.set_text(&tr("VPN connection"));
            }
            name.set_xalign(0.);
            name.add_css_class("heading");
            text.append(&name);
            if matches!(surface, Surface::Quick) {
                let status = match tunnel.state.as_str() {
                    "ready" | "online" => tr("Connected"),
                    "configuration" => tr("Connecting…"),
                    "failure" => tr("Connection failed"),
                    _ => tr("Disconnected"),
                };
                let subtitle = flyout::name_label(&format!("{} · {status}", tunnel.kind));
                subtitle.add_css_class("dim-label");
                subtitle.set_tooltip_text(Some(&format!("{} · {}", tunnel.host, tunnel.interface)));
                text.append(&subtitle);
            } else {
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
            }
            header.append(&text);
            let controls = if matches!(surface, Surface::Full) {
                let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                line.append(&controls);
                controls
            } else {
                line.clone()
            };
            let active = ["ready", "online", "configuration"].contains(&tunnel.state.as_str());
            let path = tunnel.path.clone();
            let p = path.clone();
            let connect = button(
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
            );
            connection_button(&connect, active);
            controls.append(&connect);
            // A profile the user imported is theirs, so it goes the same way a
            // printer or a saved network does: asked first.
            let remove = gtk::Button::with_label(&tr("Remove"));
            remove.add_css_class("destructive-action");
            let weak_app = Rc::downgrade(&app);
            let profile = tunnel.name.clone();
            remove.connect_clicked(move |_| {
                let Some(app) = weak_app.upgrade() else {
                    return;
                };
                let body = tr("{profile} will be removed from the list. The file you imported is left where it is, so you can add it back.")
                    .replace("{profile}", &profile);
                let tunnel = p.clone();
                confirm(&app, flyout::mark("Remove this VPN connection?"), &body, "Remove",
        move |app| {
                    app.execute(Action::VpnRemove { tunnel }, None);
                });
            });
            #[cfg(not(uflinux_setup))]
            if matches!(surface, Surface::Quick) {
                let menu = flyout::more(&app, &[&remove]);
                menu.set_valign(gtk::Align::Center);
                controls.append(&menu);
            } else {
                controls.append(&remove);
            }
            #[cfg(uflinux_setup)]
            controls.append(&remove);
            if let Some(list) = &native {
                let row = flyout::compound_row(&line);
                list.insert(&row, index as i32);
                cache.insert(key.clone(), row);
            } else {
                tunnels.append(&line);
            }
        }
        signature.replace(Some(now));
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
                return Err(
                    flyout::mark("The configuration is missing a [Interface] value").into(),
                );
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
            None if required => {
                return Err(flyout::mark("The configuration is missing a [Peer] value").into());
            }
            None => {}
        }
    }
    let endpoint = peer
        .get("endpoint")
        .ok_or(flyout::mark("The configuration has no [Peer] Endpoint"))?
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
        return Err(flyout::mark("The [Peer] Endpoint has no host").into());
    }
    if let Some(port) = port {
        keys.insert("WireGuard.EndpointPort".into(), port);
    }
    Ok((host, keys))
}

async fn open_network_file(app: &App, title: &str) -> Option<gio::File> {
    let parent = app.parent()?;
    #[cfg(not(uflinux_setup))]
    {
        gtk::FileDialog::builder()
            .title(tr(title))
            .build()
            .open_future(Some(&parent))
            .await
            .ok()
    }
    // The setup session can open a local chooser before a portal backend is running.
    #[cfg(uflinux_setup)]
    #[allow(deprecated)]
    {
        let chooser = gtk::FileChooserDialog::builder()
            .title(tr(title))
            .transient_for(&parent)
            .modal(true)
            .action(gtk::FileChooserAction::Open)
            .build();
        chooser.add_buttons(&[
            (&tr("Cancel"), gtk::ResponseType::Cancel),
            (&tr("Open"), gtk::ResponseType::Accept),
        ]);
        chooser.set_default_response(gtk::ResponseType::Accept);
        let response = chooser.run_future().await;
        let file = (response == gtk::ResponseType::Accept)
            .then(|| chooser.file())
            .flatten();
        chooser.destroy();
        file
    }
}

fn vpn_import(app: &Rc<App>) {
    let weak = Rc::downgrade(app);
    glib::MainContext::default().spawn_local(async move {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let Some(file) =
            open_network_file(&app, flyout::mark("Import WireGuard configuration")).await
        else {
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
            let file = fs::File::open(path)
                .map_err(|_| flyout::mark("Cannot read the configuration").to_owned())?;
            let mut text = String::new();
            file.take(64 * 1024 + 1)
                .read_to_string(&mut text)
                .map_err(|_| flyout::mark("The configuration must be UTF-8 text").to_owned())?;
            if text.len() > 64 * 1024 {
                return Err(flyout::mark("The configuration file is too large").into());
            }
            Ok(text)
        })
        .await
        .map_err(|_| flyout::mark("Cannot read the configuration").to_owned());
        let (host, keys) = match result.flatten().and_then(|text| parse_wireguard(&text)) {
            Ok(parsed) => parsed,
            Err(error) => {
                app.error(
                    &tr("{error}; expected a WireGuard client configuration with [Interface] and [Peer]")
                        .replace("{error}", &tr(&error)),
                );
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
            ("WireGuard.PrivateKey", flyout::mark("Private key"), true),
            ("WireGuard.PublicKey", flyout::mark("Server public key"), false),
            ("WireGuard.Address", flyout::mark("Tunnel address"), false),
            ("WireGuard.AllowedIPs", flyout::mark("Allowed IPs"), false),
            ("WireGuard.PresharedKey", flyout::mark("Preshared key (optional)"), true),
            ("WireGuard.ListenPort", flyout::mark("Local port (optional)"), false),
            ("WireGuard.EndpointPort", flyout::mark("Endpoint port (optional)"), false),
            (
                "WireGuard.PersistentKeepalive",
                flyout::mark("Keepalive seconds (optional)"),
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

/// The services a row list can draw right now, by object path. The model holds
/// only the paths; a row looks its service up here when it is bound.
type Shown = Rc<RefCell<BTreeMap<String, Service>>>;

/// Everything a row draws about one service, in one string. Two scans whose
/// marks agree draw the same list, so a scan that moves a few signal strengths
/// splices those rows and leaves the rest of a 128-row list alone. Serialising
/// every service to JSON in order to compare it, and re-parsing each row's JSON
/// in order to draw it, cost more than drawing the list did.
fn row_mark(service: &Service) -> String {
    format!(
        "\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
        service.path,
        service.display_name(),
        service.interface,
        service.state,
        service.strength,
        service.favorite,
        service.security.join(","),
        service.address
    )
}

pub fn list(app: &Rc<App>, parent: &gtk::Box, surface: Surface, compact: bool, kind: &str) {
    let model = gtk::StringList::new(&[]);
    let selection = gtk::NoSelection::new(Some(model.clone()));
    let shown: Shown = Rc::new(RefCell::new(BTreeMap::new()));
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        // A factory runs on rows the list may never bind, so nothing here is a
        // panic: a row that cannot be drawn is a row that is not drawn.
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        item.set_child(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
    });
    let weak = Rc::downgrade(app);
    let rows = shown.clone();
    factory.connect_bind(move |_, object| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let Some(item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(key) = item.item().and_downcast::<gtk::StringObject>() else {
            return;
        };
        let Some(service) = rows.borrow().get(&key.string().to_string()).cloned() else {
            return;
        };
        let Some(container) = item.child().and_downcast::<gtk::Box>() else {
            return;
        };
        clear(&container);
        let spacing = if compact { 8 } else { 12 };
        let line = gtk::Box::new(gtk::Orientation::Horizontal, spacing);
        line.add_css_class("settings-row");
        let identity = gtk::Box::new(gtk::Orientation::Horizontal, spacing);
        identity.set_hexpand(true);
        let text = column();
        text.set_spacing(3);
        let symbol = if service.kind == "wifi" {
            match service.strength {
                0..=24 => "network-wireless-signal-weak-symbolic",
                25..=49 => "network-wireless-signal-ok-symbolic",
                50..=74 => "network-wireless-signal-good-symbolic",
                _ => "network-wireless-signal-excellent-symbolic",
            }
        } else {
            "network-wired-symbolic"
        };
        let is_connected = connected(&service.state);
        identity.append(&device_icon(symbol, is_connected));
        text.set_hexpand(true);
        let name = flyout::name_label(service.display_name());
        if service.display_name().is_empty() {
            name.set_text(&tr("Unnamed / hidden network"));
        }
        name.set_xalign(0.);
        name.add_css_class("heading");
        text.append(&name);
        #[cfg(not(uflinux_setup))]
        let address_watch = if compact {
            app.network_addresses.get()
        } else {
            None
        };
        #[cfg(not(uflinux_setup))]
        let address_tooltip = address_watch.filter(|_| is_connected);
        #[cfg(not(uflinux_setup))]
        let wifi_details = if address_tooltip.is_some() && service.kind == "wifi" {
            wifi_status_parts(&service).collect::<Vec<_>>().join(" · ")
        } else {
            String::new()
        };
        let status = {
            let mut parts = vec![];
            match service.state.as_str() {
                "ready" | "online" => {}
                "association" | "configuration" => parts.push(tr("Connecting…").to_string()),
                "failure" => parts.push(tr("Connection failed").to_string()),
                _ if service.favorite => parts.push(tr("Saved").to_string()),
                _ if service.kind != "wifi" => parts.push(tr("Disconnected").to_string()),
                _ => {}
            }
            #[cfg(not(uflinux_setup))]
            if let Some(watch) = address_watch {
                if is_connected {
                    if let Some(primary) = watch.primary(&service) {
                        parts.push(primary.to_string());
                    }
                } else if service.kind == "wifi" {
                    parts.extend(wifi_status_parts(&service));
                }
                parts.join(" · ")
            } else {
                service_status_details(&service, parts)
            }
            #[cfg(uflinux_setup)]
            service_status_details(&service, parts)
        };
        let subtitle = if compact {
            let label = flyout::label(&status);
            label.add_css_class("dim-label");
            label
        } else {
            description(&status)
        };
        if is_connected {
            link::bind(&subtitle, &service, &status, compact);
        }
        text.append(&subtitle);
        identity.append(&text);
        let identity: gtk::Widget = identity.upcast();
        #[cfg(not(uflinux_setup))]
        let identity = if compact {
            let details = gtk::Button::builder()
                .child(&identity)
                .hexpand(true)
                .build();
            details.add_css_class("flat");
            details.add_css_class("quick-connection");
            details.update_property(&[
                gtk::accessible::Property::Label(&name.text()),
                gtk::accessible::Property::Description(&tr("Connection settings")),
            ]);
            let weak = Rc::downgrade(&app);
            let path = service.path.clone();
            details.connect_clicked(move |_| {
                if let Some(app) = weak.upgrade() {
                    app.open_network_connection(&path);
                }
            });
            details.upcast()
        } else {
            identity
        };
        line.append(&identity);
        let active =
            ["ready", "online", "association", "configuration"].contains(&service.state.as_str());
        let path = service.path.clone();
        let connect = button(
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
        );
        connection_button(&connect, active);
        line.append(&connect);
        if !compact {
            let details = gtk::Button::from_icon_name("emblem-system-symbolic");
            details.add_css_class("flat");
            details.set_valign(gtk::Align::Center);
            details.set_tooltip_text(Some(&crate::widgets::tr("Connection settings")));
            let weak = Rc::downgrade(&app);
            details.connect_clicked(move |_| {
                if let Some(app) = weak.upgrade() {
                    connection(&app, service.clone());
                }
            });
            line.append(&details);
        } else {
            #[cfg(not(uflinux_setup))]
            if let Some(watch) = address_tooltip {
                let watch = watch.clone();
                let weak = Rc::downgrade(&app);
                let path = service.path;
                identity.set_has_tooltip(true);
                identity.connect_query_tooltip(move |_, _, _, _, tooltip| {
                    let Some(app) = weak.upgrade() else {
                        return false;
                    };
                    let state = app.state.borrow();
                    let Some(service) = state
                        .network
                        .services
                        .iter()
                        .find(|service| service.path == path && connected(&service.state))
                    else {
                        return false;
                    };
                    let Some(details) = watch.tooltip(service, &wifi_details) else {
                        return false;
                    };
                    tooltip.set_text(Some(&details));
                    true
                });
            }
        }
        container.append(&line);
    });
    let list = gtk::ListView::new(Some(selection), Some(factory));
    list.set_single_click_activate(false);
    let scroll = if compact {
        list.set_show_separators(true);
        flyout::list_scroll(&list)
    } else {
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(180)
            .max_content_height(460)
            .propagate_natural_height(true)
            .child(&list)
            .build();
        scroll.add_css_class("card");
        list.add_css_class("background");
        list.set_show_separators(true);
        scroll
    };
    scroll.set_overflow(gtk::Overflow::Hidden);
    let message = if kind == "wifi" {
        flyout::mark("No Wi-Fi networks found")
    } else {
        flyout::mark("No wired connections")
    };
    let blank = if compact {
        let icon = if kind == "wifi" {
            "network-wireless-offline-symbolic"
        } else {
            "network-wired-disconnected-symbolic"
        };
        flyout::empty_state(icon, &tr(message)).upcast()
    } else {
        empty(message)
    };
    parent.append(&blank);
    let target = scroll.downgrade();
    let fallback = blank.downgrade();
    scroll.set_visible(false);
    model.connect_items_changed(move |model, _, _, _| {
        if let (Some(list), Some(blank)) = (target.upgrade(), fallback.upgrade()) {
            list.set_visible(model.n_items() > 0);
            blank.set_visible(model.n_items() == 0);
        }
    });
    parent.append(&scroll);
    // The list is capped, so the page says what it left out rather than showing
    // a list that quietly stops: a conference centre sees more networks than fit.
    let omitted = description(NO_TEXT);
    omitted.set_visible(false);
    parent.append(&omitted);
    let marks = Rc::new(RefCell::new(Vec::<String>::new()));
    let weak_model = model.downgrade();
    let kind = kind.to_string();
    let limit = if compact { 32 } else { 128 };
    #[cfg(not(uflinux_setup))]
    let address_watch = if compact {
        app.network_addresses.get().cloned()
    } else {
        None
    };
    app.bind_for(surface, &list, move |s| {
        let matching = || {
            s.network
                .services
                .iter()
                .filter(|service| service.kind == kind)
        };
        let next = matching().take(limit).cloned().collect::<Vec<_>>();
        let hidden = matching().count().saturating_sub(next.len());
        omitted.set_text(&if hidden == 0 {
            String::new()
        } else {
            glib::dngettext(
                Some("uflinux-settings"),
                "{count} more network is not listed",
                "{count} more networks are not listed",
                libc::c_ulong::try_from(hidden).unwrap_or(libc::c_ulong::MAX),
            )
            .replace("{count}", &uflinux_locale::format::number(hidden as f64, 0))
        });
        omitted.set_visible(hidden > 0);
        let values = next
            .iter()
            .map(|service| {
                let mark = row_mark(service);
                #[cfg(not(uflinux_setup))]
                if compact
                    && connected(&service.state)
                    && let Some(watch) = &address_watch
                {
                    let primary = watch.primary(service);
                    return format!(
                        "{mark}\u{1}{}",
                        primary.map(|ip| ip.to_string()).unwrap_or_default()
                    );
                }
                mark
            })
            .collect::<Vec<_>>();
        let keys = next
            .iter()
            .map(|service| service.path.clone())
            .collect::<Vec<_>>();
        let mut previous = marks.borrow_mut();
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
            // GTK can bind a row synchronously during the splice. Publish the
            // new services and release the table before the factory reads it.
            {
                let mut table = shown.borrow_mut();
                table.retain(|path, _| keys.iter().any(|key| key == path));
                for service in next {
                    table.insert(service.path.clone(), service);
                }
            }
            let refs = keys[prefix..keys.len() - suffix]
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            let removed = previous.len() - prefix - suffix;
            *previous = values;
            drop(previous);
            model.splice(prefix as u32, removed as u32, &refs);
        }
    });
}
fn service_status_details(service: &Service, mut parts: Vec<String>) -> String {
    if service.kind == "wifi" {
        parts.extend(wifi_status_parts(service));
    } else if !service.address.is_empty() {
        parts.push(service.address.clone());
    }
    parts.join(" · ")
}

fn wifi_status_parts(service: &Service) -> impl Iterator<Item = String> + '_ {
    std::iter::once(format!("{}%", service.strength))
        .chain(service.security.iter().map(|name| name.to_uppercase()))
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
    let heading = tr("Connect to {network}").replace("{network}", &request.name);
    if window.is_none() {
        let label = flyout::label(&heading);
        label.add_css_class("heading");
        parent.append(&label);
    } else {
        parent.append(&description(&heading));
    }
    let mut fields = Vec::new();
    for field in &request.fields {
        let label = match field.name.as_str() {
            "Passphrase" => flyout::mark("Passphrase"),
            "Password" => flyout::mark("Password"),
            name => name,
        };
        let input = if field.secret {
            secret(&parent, label, "")
        } else {
            entry(&parent, label, "")
        };
        fields.push((field.name.clone(), input));
    }
    let fields = Rc::new(fields);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let submitted = Rc::new(Cell::new(false));
    let submit = gtk::Button::with_label(&crate::widgets::tr("Connect"));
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
pub(crate) fn connection(app: &Rc<App>, service: Service) {
    let (window, parent) = dialog(
        app,
        if service.display_name().is_empty() {
            flyout::mark("Connection")
        } else {
            service.display_name()
        },
    );
    parent.append(&description(&format!(
        "{} · {} · {}",
        service.interface,
        service.address,
        tr(settings_core::network::service_state_label(&service.state))
    )));
    let addresses = crate::widgets::tr(flyout::mark(
        "Current IPv4: {v4}\nCurrent IPv6: {v6}\nDNS: {dns}",
    ));
    let addresses = addresses
        .replace(
            "{v4}",
            service
                .ipv4
                .get("Address")
                .map(String::as_str)
                .unwrap_or(flyout::mark("Unavailable")),
        )
        .replace(
            "{v6}",
            service
                .ipv6
                .get("Address")
                .map(String::as_str)
                .unwrap_or(flyout::mark("Unavailable")),
        )
        .replace("{dns}", &service.dns.join(", "));
    parent.append(&description(&addresses));
    let autoconnect = gtk::CheckButton::with_label(&crate::widgets::tr("Connect automatically"));
    autoconnect.set_active(service.autoconnect);
    parent.append(&autoconnect);
    // A draft, like every other field on this sheet: the answer is written when
    // the user applies the form, not on the click that moved the check. A write
    // the service refuses would otherwise leave a box checked with nothing behind
    // it, on a dialog whose other fields have not been sent either.
    let form = {
        let form = adw::ExpanderRow::builder()
            .title(tr("Addresses, DNS and proxy"))
            .build();
        parent.append_row(&form);
        form
    };
    let v4method = choose(
        &form,
        "IPv4",
        &IPV4_METHODS,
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
        &IPV6_METHODS,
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
    let proxy = choose(&form, "Proxy", &PROXY_METHODS, &service.proxy.method);
    let proxyurl = entry(&form, "PAC URL", &service.proxy.url);
    let servers = entry(&form, "Proxy servers", &service.proxy.servers.join(", "));
    let excludes = entry(
        &form,
        "Proxy exceptions",
        &service.proxy.excludes.join(", "),
    );
    let path = service.path.clone();
    let form = move || {
        let mut ipv4 = BTreeMap::from([(
            "Method".into(),
            selected_value(&IPV4_METHODS, v4method.selected()),
        )]);
        if selected_value(&IPV4_METHODS, v4method.selected()) == "manual" {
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
            selected_value(&IPV6_METHODS, v6method.selected()),
        )]);
        if selected_value(&IPV6_METHODS, v6method.selected()) == "manual" {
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
                    method: selected_value(&PROXY_METHODS, proxy.selected()),
                    url: field_text(&proxyurl).to_string(),
                    servers: split(&field_text(&servers)),
                    excludes: split(&field_text(&excludes)),
                },
            },
        }
    };
    // Written out rather than through `button`, because the form has two answers
    // to give: the settings themselves and, only if the user changed it, whether
    // the connection is made without asking.
    let apply = gtk::Button::with_label(&crate::widgets::tr("Apply connection settings"));
    let weak = Rc::downgrade(app);
    let saved = service.autoconnect;
    let draft = autoconnect.clone();
    let path = service.path.clone();
    apply.connect_clicked(move |button| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        app.execute(form(), Some(button.clone().upcast()));
        if draft.is_active() != saved {
            app.execute(
                Action::AutoConnect {
                    service: path.clone(),
                    enabled: draft.is_active(),
                },
                None,
            );
        }
    });
    parent.append(&apply);
    let routes = gtk::Button::with_label(&crate::widgets::tr("Additional routes…"));
    let weak = Rc::downgrade(app);
    let s = service.clone();
    routes.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            route_dialog(&app, &s);
        }
    });
    parent.append(&routes);
    let path = service.path.clone();
    let forget = gtk::Button::with_label(&crate::widgets::tr("Forget this connection"));
    forget.add_css_class("destructive-action");
    forget.connect_clicked({
        let app = app.clone();
        let sheet = window.downgrade();
        let name = if service.display_name().is_empty() {
            service.interface.clone()
        } else {
            service.display_name().to_owned()
        };
        move |_| {
            let body = crate::widgets::tr("{network} will be forgotten, along with the password saved for it. You will have to enter that again to reconnect.").replace("{network}", &name);
            let path = path.clone();
            let sheet = sheet.clone();
            confirm(
                &app,
                "Forget this connection",
                &body,
                "Remove",
                move |app| {
                    // The form goes with the connection: left open it would show
                    // the DNS and proxy values of a service that no longer exists,
                    // and its Apply button would write to nothing.
                    if let Some(sheet) = sheet.upgrade() {
                        sheet.close();
                    }
                    app.execute(Action::Forget { service: path }, None);
                },
            );
        }
    });
    parent.append(&forget);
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
/// The choice lists the connection form builds its dropdowns from, spelled once
/// with the value each row stands for. Reading a selection back through
/// `selected_value` is what keeps the two in step: a fourth row can no longer
/// land on the third value, and a dropdown with no selection reads as the list's
/// first row — the page's default — instead of its last.
const IPV4_METHODS: [(&str, &str); 3] = [
    ("dhcp", flyout::mark("Automatic (DHCP)")),
    ("manual", flyout::mark("Manual")),
    ("off", flyout::mark("Disabled")),
];
const IPV6_METHODS: [(&str, &str); 3] = [
    ("auto", flyout::mark("Automatic")),
    ("manual", flyout::mark("Manual")),
    ("off", flyout::mark("Disabled")),
];
const PROXY_METHODS: [(&str, &str); 3] = [
    ("direct", flyout::mark("None")),
    ("auto", flyout::mark("Automatic (PAC)")),
    ("manual", flyout::mark("Manual")),
];
const EAP_METHODS: [(&str, &str); 3] = [
    ("PEAP", flyout::mark("PEAP / MSCHAPv2")),
    ("TTLS", flyout::mark("TTLS / PAP")),
    ("TLS", flyout::mark("TLS / certificate")),
];
/// The value of a dropdown's selected row, from the list it was built with.
fn selected_value(choices: &[(&str, &str)], selected: u32) -> String {
    choices
        .get(selected as usize)
        .or_else(|| choices.first())
        .map_or_else(String::new, |(value, _)| (*value).to_string())
}
fn route_dialog(app: &Rc<App>, service: &Service) {
    let (window, parent) = dialog(app, "Additional routes");
    parent.append(&description("Routes are saved for this connection and restored when it connects. Only routes created by UFlinux Settings are removed."));
    // The kernel's own table. `/proc` is small, but it is still a read, and a
    // sheet that opens on a click should draw before it answers, so the sentence
    // is filled in when the read comes back rather than holding up the sheet.
    let current = description(&tr("Reading the routes on this connection…"));
    parent.append(&current);
    let interface = service.interface.clone();
    let target = current.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let text = gio::spawn_blocking(move || route_summary(&interface)).await;
        if let (Ok(text), Some(current)) = (text, target.upgrade()) {
            current.set_text(&text);
        }
    });
    let rows = Rc::new(RefCell::new(Vec::<(Field, Field, Field)>::new()));
    let group = column();
    parent.append(&group);
    let add = gtk::Button::with_label(&crate::widgets::tr("Add route"));
    let list = rows.clone();
    let target = group.clone();
    add.connect_clicked(move |_| add_route(&target, &list, None));
    parent.append(&add);
    let path = service.path.clone();
    let values = rows.clone();
    let save = gtk::Button::with_label(&crate::widgets::tr("Save additional routes"));
    let weak = Rc::downgrade(app);
    save.connect_clicked(move |button| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let mut routes = Vec::new();
        for (destination, gateway, metric) in values.borrow().iter() {
            let destination = field_text(destination);
            if destination.trim().is_empty() {
                app.error(flyout::mark("Every route needs a destination address."));
                return;
            }
            // A metric that is not a number is a typo, and `u32::MAX` is not an
            // answer to a typo: it is the lowest precedence there is, so the route
            // the user just typed would quietly lose to every other one.
            let Ok(metric) = field_text(metric).trim().parse::<u32>() else {
                app.error(flyout::mark(
                    "A route metric is a whole number, such as 100.",
                ));
                return;
            };
            let gateway = field_text(gateway);
            routes.push(Route {
                destination: destination.trim().to_string(),
                gateway: (!gateway.trim().is_empty()).then(|| gateway.trim().to_string()),
                metric,
            });
        }
        app.execute(
            Action::System {
                operation: SystemAction::SetRoutes {
                    service: path.clone(),
                    routes,
                },
            },
            Some(button.clone().upcast()),
        );
    });
    save.set_sensitive(false);
    parent.append(&save);
    // The list starts empty because what is already saved has to be read first,
    // and a sheet that cannot read it must not offer to write an empty one over
    // it. So the button waits, the reason is said, and the answer is a retry.
    let problem = description("The routes already saved for this connection could not be read.");
    problem.set_visible(false);
    parent.append(&problem);
    let retry = gtk::Button::with_label(&crate::widgets::tr("Read the saved routes again"));
    retry.add_css_class("flat");
    retry.set_visible(false);
    parent.append(&retry);
    let path = service.path.clone();
    let group = group.clone();
    let list = rows.clone();
    let weak = Rc::downgrade(app);
    let shown = problem.downgrade();
    let hidden = retry.downgrade();
    let read: Rc<dyn Fn()> = Rc::new(move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let (group, list, path) = (group.clone(), list.clone(), path.clone());
        let (shown, hidden, save) = (shown.clone(), hidden.clone(), save.downgrade());
        glib::MainContext::default().spawn_local(async move {
            let routes = app
                .network_request(Action::System {
                    operation: SystemAction::GetRoutes { service: path },
                })
                .await
                .and_then(|value| {
                    serde_json::from_value::<Vec<Route>>(value).map_err(|e| e.to_string())
                });
            match routes {
                Ok(routes) => {
                    for route in routes {
                        add_route(&group, &list, Some(route));
                    }
                    if let Some(save) = save.upgrade() {
                        save.set_sensitive(true);
                    }
                    if let (Some(shown), Some(hidden)) = (shown.upgrade(), hidden.upgrade()) {
                        shown.set_visible(false);
                        hidden.set_visible(false);
                    }
                }
                Err(error) => {
                    app.error(&error);
                    if let (Some(shown), Some(hidden)) = (shown.upgrade(), hidden.upgrade()) {
                        shown.set_visible(true);
                        hidden.set_visible(true);
                    }
                }
            }
        });
    });
    let again = read.clone();
    retry.connect_clicked(move |_| again());
    read();
    window.present();
}
fn add_route(
    parent: &gtk::Box,
    rows: &Rc<RefCell<Vec<(Field, Field, Field)>>>,
    route: Option<Route>,
) {
    let group = group_box(NO_TEXT);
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
    // Digits on the on-screen keyboard, and no room for a stray word: the field
    // is read as a number and a value that is not one is refused, not guessed.
    metric.set_property("input-purpose", gtk::InputPurpose::Digits);
    rows.borrow_mut()
        .push((destination.clone(), gateway, metric));
    let remove = gtk::Button::with_label(&crate::widgets::tr("Remove route"));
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
    let route =
        |destination: std::net::IpAddr, prefix: u32, gateway: std::net::IpAddr, metric: &str| {
            tr("{destination}/{prefix} via {gateway} · metric {metric}")
                .replace("{destination}", &destination.to_string())
                .replace("{prefix}", &prefix.to_string())
                .replace("{gateway}", &gateway.to_string())
                .replace("{metric}", metric)
        };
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
            lines.push(route(
                destination.into(),
                mask.count_ones(),
                gateway.into(),
                p[6],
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
            lines.push(route(
                destination.into(),
                prefix.into(),
                gateway.into(),
                &metric.to_string(),
            ));
        }
    }
    if lines.is_empty() {
        tr("No active routes for this interface.").into()
    } else {
        tr("Active routes:\n{routes}").replace("{routes}", &lines.join("\n"))
    }
}
fn certificate(app: &Rc<App>, parent: &gtk::Box, label: &str) -> Rc<RefCell<String>> {
    let value = Rc::new(RefCell::new(String::new()));
    let button = gtk::Button::with_label(&crate::widgets::tr("Choose file…"));
    parent.append_row(&row(label, &button));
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
            if let Some(file) =
                open_network_file(&app, flyout::mark("Import certificate or private key")).await
            {
                if let Some(path) = file.path() {
                    let display = path
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let result = gio::spawn_blocking(move || {
                        let file = fs::File::open(path)
                            .map_err(|_| flyout::mark("Cannot read certificate"))?;
                        let mut text = String::new();
                        file.take(128 * 1024 + 1)
                            .read_to_string(&mut text)
                            .map_err(|_| flyout::mark("Certificate must be PEM text"))?;
                        if text.len() > 128 * 1024 {
                            return Err(flyout::mark("Certificate file is too large"));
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
                        _ => app.error(flyout::mark(
                            "Cannot import certificate/key; use a PEM file smaller than 128 KiB",
                        )),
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
    let method = choose(&parent, "Authentication", &EAP_METHODS, "PEAP");
    let identity = entry(&parent, "Identity", "");
    let anonymous = entry(&parent, "Anonymous identity (optional)", "");
    let password = secret(&parent, "Password", "");
    let domain = entry(&parent, "Server domain", "");
    let ca = certificate(app, &parent, flyout::mark("CA certificate"));
    let cert = certificate(app, &parent, flyout::mark("Client certificate (TLS)"));
    let key = certificate(app, &parent, flyout::mark("Client key (TLS)"));
    let key_password = secret(&parent, "Key password (optional)", "");
    parent.append(&button(app, "Save enterprise profile", move || {
        Action::System {
            operation: SystemAction::Enterprise {
                profile: Enterprise {
                    ssid: field_text(&ssid).to_string(),
                    method: selected_value(&EAP_METHODS, method.selected()),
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
