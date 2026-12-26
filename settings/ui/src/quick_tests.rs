//! Exercise the resident GTK backend with deterministic hardware snapshots.
//! Run in a private Wayland session. No daemon or real hardware is needed.
use super::{app::App, popup};
use adw::prelude::*;
use settings_core::*;
use std::{cell::RefCell, rc::Rc, time::Duration};

#[path = "../../shared/test_snapshot.rs"]
mod test_snapshot;
use test_snapshot::{check_name, find};

fn fixture() -> Snapshot {
    let mut state = test_snapshot::fixture();
    if let Ok(theme) = std::env::var("TEST_SCHEME") {
        state.appearance.color_scheme = theme;
    }
    state
}

fn paint(name: &str) {
    glib::MainContext::default().block_on(glib::timeout_future(Duration::from_millis(180)));
    if let Some(dir) = std::env::var_os("UFLINUX_QUICK_SCREENSHOTS") {
        assert!(
            std::process::Command::new("grim")
                .arg(std::path::Path::new(&dir).join(format!("{name}.png")))
                .status()
                .unwrap()
                .success()
        );
    }
}

#[gtk::test]
#[ignore = "requires a private Wayland display and D-Bus session"]
fn network_addresses() {
    let app = quick_app("org.uflinux.QuickNetworkTest");
    let state = fixture();
    app.receive_snapshot(&state);
    app.open_quick(String::new(), "network");
    paint("network-addresses");
    let window = app.quick_window().unwrap().upcast::<gtk::Widget>();
    let card = find(&window, &|widget| {
        widget.has_css_class("uflinux-popup-card")
    })
    .unwrap();
    let stack = find(&card, &|widget| widget.is::<adw::InlineViewSwitcher>())
        .and_downcast::<adw::InlineViewSwitcher>()
        .unwrap()
        .stack()
        .unwrap();
    let mut addressed = state.clone();
    let wifi = &mut addressed.network.services[0];
    wifi.ipv4.insert("Address".into(), "192.0.2.2".into());
    wifi.ipv6.insert("Address".into(), "2001:db8::42".into());
    app.receive_snapshot(&addressed);
    paint("wifi-ipv6");
    let check = |address: &str| {
        let subtitle = find(&card, &|widget| {
            widget.downcast_ref::<gtk::Label>().is_some_and(|label| {
                label
                    .text()
                    .split_once('\n')
                    .is_some_and(|(status, ip)| !status.is_empty() && ip == address)
            })
        })
        .expect("address in quick subtitle");
        let details = subtitle.ancestor(gtk::Button::static_type()).unwrap();
        assert!(details.has_tooltip() && details.is_focusable());
        let tooltip = glib::Object::new::<gtk::Tooltip>();
        assert!(details.emit_by_name::<bool>("query-tooltip", &[&0i32, &0i32, &true, &tooltip]));
    };
    check("2001:db8::42");
    addressed.network.services[0]
        .ipv6
        .insert("Address".into(), "fe80::42".into());
    app.receive_snapshot(&addressed);
    paint("wifi-ipv4");
    check("192.0.2.2");
    addressed.network.services.push(Service {
        path: "/net/connman/service/ethernet_address_test".into(),
        name: "Wired address test".into(),
        state: "ready".into(),
        kind: "ethernet".into(),
        interface: "lo".into(),
        ..Default::default()
    });
    app.receive_snapshot(&addressed);
    stack.set_visible_child_name("ethernet");
    paint("ethernet-address");
    check_name(&card, "lo");
    // The test uses Linux's real loopback interface to exercise the asynchronous
    // address read and the lifetime of the kernel listener without privileges.
    let linux_loopback = find(&card, &|widget| {
        widget
            .downcast_ref::<gtk::Label>()
            .is_some_and(|label| label.text().contains("::1"))
    });
    check(if linux_loopback.is_some() {
        "::1"
    } else {
        "127.0.0.1"
    });
    let watch = app.network_addresses.get().unwrap();
    assert_eq!(watch.resources(), (true, true, false));
    app.hide_quick();
    assert_eq!(watch.resources(), (false, false, false));
    app.open_quick(String::new(), "network");
    paint("network-address-reopened");
    assert_eq!(watch.resources(), (true, true, false));
    app.receive_snapshot(&state);
    assert_eq!(watch.resources(), (false, false, false));
    stack.set_visible_child_name("wifi");
    paint("wifi-address-cleared");
    app.hide_quick();
}

/// The outer safety scroller must not compete with a scrollable list.
fn check_scroll(card: &gtk::Widget, expected: bool) {
    let overflow = |scroll: &gtk::ScrolledWindow| {
        let adj = scroll.vadjustment();
        adj.upper() > adj.page_size() + 1.
    };
    let outer = card
        .first_child()
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap();
    assert!(!overflow(&outer), "outer scroller took over");
    let inner = find(card, &|w| {
        w.downcast_ref::<gtk::ScrolledWindow>()
            .is_some_and(overflow)
    });
    assert_eq!(inner.is_some(), expected);
    if let Some(inner) = inner {
        let scroll = inner.downcast::<gtk::ScrolledWindow>().unwrap();
        let child = scroll.child().unwrap();
        let content = if child.is::<gtk::Viewport>() {
            child.first_child().unwrap()
        } else {
            child
        };
        if scroll.is_overlay_scrolling() {
            assert!(content.margin_end() >= 12);
            assert!(
                content.width() + content.margin_end() <= scroll.width(),
                "gutter missing on {} ({} + {} > {})",
                content.type_(),
                content.width(),
                content.margin_end(),
                scroll.width()
            );
        }
    }
}

fn sound_picker(
    app: &Rc<App>,
    card: &gtk::Widget,
    tabs: &adw::ViewStack,
    state: &mut Snapshot,
    actions: &RefCell<Vec<Action>>,
) {
    let choose = || {
        find(card, &|w| {
            w.downcast_ref::<gtk::Button>()
                .is_some_and(|b| b.icon_name().as_deref() == Some("go-next-symbolic"))
        })
        .and_downcast::<gtk::Button>()
        .unwrap()
    };
    let picker = || {
        find(card, &|w| w.has_css_class("audio-devices"))
            .unwrap()
            .downcast::<gtk::ListView>()
            .unwrap()
    };
    for suffix in ["Front", "Rear"] {
        state.audio.outputs.push(AudioDevice {
            name: format!("usb-{suffix}"),
            description: format!(
                "Professional USB Audio Interface • Studio Monitor Output ({suffix})"
            ),
            ..Default::default()
        });
    }
    let long = "alsa_output.usb-0123456789abcdef0123456789abcdef0123456789abcdef-00.analog-stereo";
    state.audio.outputs.push(AudioDevice {
        name: long.into(),
        ..Default::default()
    });
    app.receive_snapshot(state);
    let button = choose();
    button.emit_clicked();
    paint("devices");
    for device in &state.audio.outputs[2..4] {
        check_name(card, &device.description);
    }
    check_name(card, long);
    check_scroll(card, false);
    let view = picker();
    let model = view.model().unwrap();
    let first = model.item(0).unwrap();
    state.audio.outputs[0].volume = 53.;
    state.audio.outputs.remove(1);
    app.receive_snapshot(state);
    assert_eq!(model.item(0).unwrap(), first);
    view.emit_by_name::<()>("activate", &[&2u32]);
    paint("chosen");
    assert!(button.is_focus());
    assert!(
        actions.borrow().iter().any(
            |a| matches!(a, Action::SetDefault { input: false, device } if device == "usb-Rear")
        )
    );
    state.audio.default_output = "usb-Rear".into();
    app.receive_snapshot(state);
    paint("long-device");
    check_name(card, &state.audio.outputs[2].description);
    tabs.set_visible_child_name("input");
    paint("input-levels");
    choose().emit_clicked();
    paint("input-devices");
    let view = picker();
    view.emit_by_name::<()>("activate", &[&0u32]);
    paint("input-selected");
    assert!(choose().is_focus());
    assert_eq!(tabs.visible_child_name().as_deref(), Some("input"));
    choose().emit_clicked();
    state.audio.inputs.clear();
    app.receive_snapshot(state);
    paint("unplugged");
    assert!(!view.is_mapped());
    tabs.set_visible_child_name("output");
    for i in 0..22 {
        state.audio.outputs.push(AudioDevice {
            name: format!("Output {i}"),
            ..Default::default()
        });
    }
    app.receive_snapshot(state);
    choose().emit_clicked();
    paint("device-list");
    check_scroll(card, true);
    let back = find(card, &|w| {
        w.downcast_ref::<gtk::Button>()
            .is_some_and(|b| b.icon_name().as_deref() == Some("go-previous-symbolic"))
    })
    .unwrap();
    back.downcast::<gtk::Button>().unwrap().emit_clicked();
    paint("levels");
    assert!(button.is_focus());
}

fn quick_app(application_id: &str) -> Rc<App> {
    let application = gtk::Application::builder()
        .application_id(application_id)
        .build();
    application.register(gio::Cancellable::NONE).unwrap();
    let css = gtk::CssProvider::new();
    css.load_from_string(popup::CSS);
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().unwrap(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    App::for_desktop(&application)
}

#[gtk::test]
#[ignore = "requires a private GTK display and D-Bus session"]
fn quick_session_actions() {
    use desktop::Layout;
    let app = quick_app("org.uflinux.QuickSessionTest");
    let mut state = fixture();
    for layout in [
        Layout::Gnome,
        Layout::Gate,
        Layout::Ubuntu,
        Layout::Uflinux,
        Layout::Eleven,
    ] {
        state.appearance.desktop.layout = layout;
        app.receive_snapshot(&state);
        app.open_quick(String::new(), "power");
        paint(&format!("power-{}", layout.name()));
        let window = app.quick_window().unwrap().upcast::<gtk::Widget>();
        for (label, _, method) in crate::SESSION_ACTIONS {
            let item = find(&window, &|w| {
                w.downcast_ref::<gtk::Label>()
                    .is_some_and(|l| l.text() == label)
            });
            assert_eq!(
                item.is_some(),
                matches!(layout, Layout::Gnome | Layout::Ubuntu),
                "{layout:?} {label}"
            );
            if let Some(item) = item
                && method != "Suspend"
            {
                let button = item
                    .ancestor(gtk::Button::static_type())
                    .and_downcast::<gtk::Button>()
                    .unwrap();
                // Exercise confirmation even on CI machines without login1.
                button.emit_clicked();
                paint("power-confirm");
                let cancel = find(&window, &|w| {
                    w.downcast_ref::<gtk::Button>()
                        .is_some_and(|b| b.label().as_deref() == Some("Cancel"))
                })
                .and_downcast::<gtk::Button>()
                .unwrap();
                assert!(cancel.is_focus());
                assert!(
                    find(&window, &|w| w.has_css_class("destructive-action")
                        && w.downcast_ref::<gtk::Button>()
                            .is_some_and(|b| b.label().as_deref() == Some(label)))
                    .is_some()
                );
                cancel.emit_clicked();
                paint("power-cancelled");
                assert!(button.is_mapped());
                assert!(app.quick_window().is_some());
            }
        }
        app.hide_quick();
    }
}

#[gtk::test]
#[ignore = "requires a private GTK display and D-Bus session"]
fn quick_power_limits() {
    use settings_core::power_limits::{Request, Status};

    let app = quick_app("org.uflinux.QuickPowerLimitTest");
    let writes = Rc::new(RefCell::new(Vec::new()));
    let requests = writes.clone();
    app.local_action.replace(Some(Rc::new(move |action| {
        let mut reply = Ok(serde_json::Value::Null);
        if let Action::System {
            operation: SystemAction::PowerLimits { request },
        } = action
        {
            requests.borrow_mut().push(request.clone());
            if let Request::Set { microwatts, .. } = request {
                reply = if microwatts == 20_000_000 {
                    let mut status = test_snapshot::power_limits();
                    status.limits[1].current_uw = 19_750_000;
                    Ok(serde_json::to_value(status).unwrap())
                } else {
                    Err("fixture rejected the power limit".into())
                };
            }
        }
        Box::pin(async move { reply })
    })));
    let mut state = fixture();
    state.power_limits = Some(test_snapshot::power_limits());
    app.receive_snapshot(&state);
    app.open_quick(String::new(), "power");
    let surface = app.quick_window().unwrap().upcast::<gtk::Widget>();
    let card = find(&surface, &|widget| widget.widget_name() == "Power limit").unwrap();
    let picker = find(&card, &|widget| widget.is::<adw::ComboRow>())
        .and_downcast::<adw::ComboRow>()
        .unwrap();
    let scale = find(&card, &|widget| widget.is::<gtk::Scale>())
        .and_downcast::<gtk::Scale>()
        .unwrap();
    let settle =
        || glib::MainContext::default().block_on(glib::timeout_future(Duration::from_millis(250)));
    paint("power-limits");
    assert_eq!(picker.selected(), 1);
    assert_eq!(scale.value(), 18.);
    for _ in 0..2 {
        scale.emit_by_name::<()>("move-slider", &[&gtk::ScrollType::StepForward]);
    }
    settle();
    assert_eq!(scale.value(), 19.75);
    state.power_limits.as_mut().unwrap().limits[1].current_uw = 19_750_000;
    app.receive_snapshot(&state);
    scale.set_value(21.);
    settle();
    assert_eq!(scale.value(), 19.75);

    picker.set_selected(0);
    assert_eq!(scale.value(), 80.);
    scale.set_value(85.);
    picker.set_selected(1);
    settle();
    assert_eq!(scale.value(), 19.75);
    let writes_only = || {
        writes
            .borrow()
            .iter()
            .filter_map(|request| match request {
                Request::Set { id, microwatts } => Some((id.clone(), *microwatts)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        writes_only(),
        [("cpu".into(), 20_000_000), ("cpu".into(), 21_000_000)]
    );

    state.power_limits.as_mut().unwrap().limits.remove(0);
    app.receive_snapshot(&state);
    assert!(!picker.is_visible());
    assert_eq!(scale.value(), 19.75);
    let reads = writes.borrow().len();
    state.power_limits = None;
    app.receive_snapshot(&state);
    settle();
    assert_eq!(&writes.borrow()[reads..], &[Request::Status {}]);
    state.power_limits = Some(Status::default());
    app.receive_snapshot(&state);
    assert!(!card.is_visible());
    app.hide_quick();
}

#[gtk::test]
#[ignore = "requires a private Wayland display and D-Bus session"]
fn quick_panels() {
    let app = quick_app("org.uflinux.QuickTest");
    let actions = Rc::new(RefCell::new(Vec::new()));
    let writes = actions.clone();
    let hold_scan = Rc::new(std::cell::Cell::new(true));
    let scan_gate = hold_scan.clone();
    let fail_scan = Rc::new(std::cell::Cell::new(false));
    let failure = fail_scan.clone();
    let scans = || {
        actions
            .borrow()
            .iter()
            .filter(|a| matches!(a, Action::Scan {}))
            .count()
    };
    let polls = || {
        actions
            .borrow()
            .iter()
            .filter(|a| matches!(a, Action::BluetoothPoll { .. }))
            .count()
    };
    app.local_action.replace(Some(Rc::new(move |action| {
        let scan = matches!(action, Action::Scan {});
        let gate = scan_gate.clone();
        let fail = scan && failure.replace(false);
        writes.borrow_mut().push(action);
        Box::pin(async move {
            while scan && gate.get() {
                glib::timeout_future(Duration::from_millis(10)).await;
            }
            if fail {
                return Err("Scan failed".into());
            }
            Ok(serde_json::Value::Null)
        })
    })));
    let mut state = fixture();
    for panel in ["network", "sound", "power", "bluetooth"] {
        app.receive_snapshot(&Snapshot::default());
        app.open_quick(String::new(), panel);
        paint(&format!("{panel}-empty"));
        let empty = app.quick_window().unwrap().upcast::<gtk::Widget>();
        assert!(
            find(&empty, &|w| w.is::<adw::InlineViewSwitcher>()
                || w.is::<gtk::Switch>())
            .is_none()
        );
        app.receive_snapshot(&state);
        paint(panel);
        let window = app.quick_window().unwrap().upcast::<gtk::Widget>();
        let card = find(&window, &|w| w.has_css_class("uflinux-popup-card")).unwrap();
        let size = || (card.width(), card.height());
        let original = size();
        assert!(
            card.width() <= 400 && card.width() < window.width(),
            "{panel} {original:?}"
        );
        let header = find(&card, &|w| w.has_css_class("quick-header")).unwrap();
        let top = header.compute_bounds(&card).unwrap().y();
        assert!(top <= 8., "{panel} header starts at {top}");
        assert!(find(&header, &|w| w.has_css_class("circular")).is_some());
        if panel == "network" || panel == "bluetooth" {
            assert!(find(&header, &|w| w.is::<gtk::Switch>()).is_some());
            assert!(find(&card, &|w| w.is::<gtk::MenuButton>()).is_some());
        }
        match panel {
            "network" | "sound" => {
                let switcher = find(&card, &|w| w.is::<adw::InlineViewSwitcher>())
                    .unwrap()
                    .downcast::<adw::InlineViewSwitcher>()
                    .unwrap();
                assert!(switcher.has_css_class("round"));
                assert_eq!(
                    switcher.display_mode(),
                    adw::InlineViewSwitcherDisplayMode::Both
                );
                let stack = switcher.stack().unwrap();
                let theme = gtk::IconTheme::for_display(&card.display());
                for id in if panel == "network" {
                    &["wifi", "ethernet", "vpn"][..]
                } else {
                    &["output", "input"][..]
                } {
                    let page = stack.page(&stack.child_by_name(id).unwrap());
                    assert!(theme.has_icon(&page.icon_name().unwrap()));
                    assert!(page.title().is_some_and(|t| !t.is_empty()));
                }
                if panel == "network" {
                    assert_eq!(scans(), 1);
                    let refresh = find(&card, &|w| w.has_css_class("wifi-refresh"))
                        .unwrap()
                        .downcast::<gtk::Button>()
                        .unwrap();
                    assert!(find(refresh.upcast_ref(), &|w| w.is::<adw::Spinner>()).is_some());
                    assert!(!refresh.is_sensitive());
                    let bounds = refresh.compute_bounds(&card).unwrap();
                    stack.set_visible_child_name("ethernet");
                    stack.set_visible_child_name("wifi");
                    app.receive_snapshot(&state);
                    hold_scan.set(false);
                    paint("scan-ready");
                    assert_eq!(scans(), 1, "overlapping scan");
                    assert_eq!(
                        refresh.icon_name().as_deref(),
                        Some("view-refresh-symbolic")
                    );
                    assert!(refresh.is_sensitive());
                    assert_eq!(refresh.compute_bounds(&card).unwrap(), bounds);
                    assert_eq!(size(), original);
                    refresh.emit_clicked();
                    paint("manual-refresh");
                    assert_eq!(scans(), 2);
                    let mut connecting = state.clone();
                    connecting.network.services[1].state = "association".into();
                    app.receive_snapshot(&connecting);
                    paint("connecting");
                    assert_eq!(size(), original);
                    app.receive_snapshot(&state);
                }
                for page in if panel == "network" {
                    &["ethernet", "vpn", "wifi"][..]
                } else {
                    &["input", "output"][..]
                } {
                    stack.set_visible_child_name(page);
                    paint(page);
                    assert_eq!(size(), original, "switched to {page}");
                    if *page == "vpn" {
                        check_name(&card, &state.vpn.tunnels[0].name);
                        let import = crate::widgets::tr("Import WireGuard configuration…");
                        assert!(
                            find(&card, &|w| w.downcast_ref::<gtk::Button>().is_some_and(
                                |b| b.label().as_deref() == Some(import.as_str())
                            ))
                            .is_none()
                        );
                    }
                    if panel == "network" {
                        assert_eq!(
                            find(&header, &|w| w.is::<gtk::Switch>()).is_some(),
                            *page == "wifi"
                        );
                    }
                }
                if panel == "network" {
                    assert_eq!(scans(), 3);
                    check_name(&card, &state.network.services[1].name);
                    let mut crowded = state.clone();
                    for i in 0..28 {
                        crowded.network.services.push(Service {
                            name: format!("Guest network {i}"),
                            kind: "wifi".into(),
                            ..Default::default()
                        });
                    }
                    app.receive_snapshot(&crowded);
                    paint("networks");
                    check_scroll(&card, true);
                    let height = card.height();
                    stack.set_visible_child_name("vpn");
                    paint("vpn-long");
                    assert_eq!(height, card.height());
                    stack.set_visible_child_name("wifi");
                    app.receive_snapshot(&state);
                    paint("networks-short");
                    check_scroll(&card, false);
                    let wifi = find(&header, &|w| w.is::<gtk::Switch>())
                        .unwrap()
                        .downcast::<gtk::Switch>()
                        .unwrap();
                    let before = scans();
                    wifi.set_active(false);
                    state.network.technologies.truncate(1);
                    state.network.technologies[0].powered = false;
                    state.vpn.tunnels.clear();
                    app.receive_snapshot(&state);
                    paint("wifi-off");
                    assert!(find(&card, &|w| w.is::<adw::InlineViewSwitcher>()).is_none());
                    assert!(
                        actions
                            .borrow()
                            .iter()
                            .any(|a| matches!(a, Action::Wifi { enabled: false }))
                    );
                    state.network.technologies[0].powered = true;
                    state.network.authentication = Some(AuthRequest {
                        id: 1,
                        name: "Studio".into(),
                        fields: vec![AuthField {
                            name: "Passphrase".into(),
                            secret: true,
                            required: true,
                        }],
                        ..Default::default()
                    });
                    app.receive_snapshot(&state);
                    paint("auth");
                    assert!(find(&card, &|w| w.is::<adw::PasswordEntryRow>()).is_some());
                    assert_eq!(scans(), before, "scanned while off or authenticating");
                    state.network.authentication = None;
                    app.receive_snapshot(&state);
                    paint("wifi-resumed");
                    assert_eq!(scans(), before + 1);
                    state.network.wifi_hardware_blocked = true;
                    app.receive_snapshot(&state);
                    app.hide_quick();
                    app.open_quick(String::new(), "network");
                    paint("wifi-blocked");
                    assert_eq!(scans(), before + 1);
                    assert!(find(&card, &|w| w.has_css_class("wifi-refresh")).is_none());
                    assert!(!wifi.is_sensitive());
                    fail_scan.set(true);
                    state.network.wifi_hardware_blocked = false;
                    app.receive_snapshot(&state);
                    paint("wifi-failed");
                    assert_eq!(scans(), before + 2);
                    assert!(
                        find(&card, &|w| w.has_css_class("wifi-refresh"))
                            .unwrap()
                            .is_sensitive()
                    );
                    assert!(
                        find(&card, &|w| w
                            .downcast_ref::<adw::Banner>()
                            .is_some_and(adw::Banner::is_revealed))
                        .is_none()
                    );
                    app.hide_quick();
                    app.open_quick(String::new(), "network");
                    paint("wifi-reopened");
                    assert_eq!(scans(), before + 3);
                    let confirmed = Rc::new(std::cell::Cell::new(false));
                    let result = confirmed.clone();
                    crate::widgets::confirm(
                        &app,
                        "Remove this VPN connection?",
                        "Studio VPN",
                        "Remove",
                        move |_| result.set(true),
                    );
                    paint("quick-confirmation");
                    let alert = app.quick_confirmation.upgrade().unwrap();
                    assert!(app.quick_window().is_some());
                    assert_eq!(
                        adw::prelude::AlertDialogExt::default_response(&alert).as_deref(),
                        Some("cancel")
                    );
                    adw::prelude::AdwDialogExt::close(&alert);
                    paint("quick-confirmation-cancelled");
                    assert!(app.quick_window().is_some());
                    assert!(app.quick_confirmation.upgrade().is_none());
                    assert!(!confirmed.get());
                } else {
                    sound_picker(&app, &card, &stack, &mut state.clone(), &actions);
                    let mute = find(&card, &|w| {
                        w.has_css_class("circular") && w.is::<gtk::ToggleButton>()
                    })
                    .and_downcast::<gtk::ToggleButton>()
                    .unwrap();
                    mute.set_active(true);
                    state.audio.streams.clear();
                    app.receive_snapshot(&state);
                    paint("no-streams");
                    assert!(card.height() < original.1);
                    assert!(actions.borrow().iter().any(|a| matches!(
                        a,
                        Action::SetMute {
                            muted: true,
                            input: false,
                            ..
                        }
                    )));
                    let mut audio_change = state.clone();
                    audio_change.audio.default_output.clear();
                    app.receive_snapshot(&audio_change);
                    assert!(!mute.is_sensitive());
                    assert!(
                        find(&card, &|w| w.downcast_ref::<gtk::Button>().is_some_and(
                            |button| button.tooltip_text().as_deref()
                                == Some("Choose output device")
                                && button.is_sensitive()
                        ))
                        .is_some()
                    );
                    audio_change.audio.outputs.clear();
                    app.receive_snapshot(&audio_change);
                    paint("no-output");
                    assert!(
                        find(&card, &|w| w
                            .downcast_ref::<adw::StatusPage>()
                            .is_some_and(|status| status.title() == "No output devices"))
                        .is_some()
                    );
                    audio_change.audio.available = false;
                    app.receive_snapshot(&audio_change);
                    assert!(!switcher.is_mapped());
                    app.receive_snapshot(&state);
                    assert!(switcher.is_mapped() && mute.is_sensitive());
                }
            }
            "power" => {
                let group = find(&card, &|w| w.is::<adw::ToggleGroup>())
                    .and_downcast::<adw::ToggleGroup>()
                    .unwrap();
                assert!(group.has_css_class("round"));
                assert_eq!(group.active(), 1);
                let theme = gtk::IconTheme::for_display(&card.display());
                for (i, color) in ["success", "accent", "error"].into_iter().enumerate() {
                    let toggle = group.toggle(i as u32).unwrap();
                    let row = toggle.child().unwrap();
                    let symbol = find(&row, &|w| w.is::<gtk::Image>() && w.has_css_class(color))
                        .and_downcast::<gtk::Image>()
                        .unwrap();
                    let expected = format!("uflinux-{}-symbolic", toggle.name());
                    assert_eq!(symbol.icon_name().as_deref(), Some(expected.as_str()));
                    assert!(theme.has_icon(&expected));
                }
                let label = group
                    .prev_sibling()
                    .unwrap()
                    .last_child()
                    .unwrap()
                    .downcast::<gtk::Label>()
                    .unwrap();
                let choose = |mode: PowerProfile| group.set_active_name(Some(mode.name()));
                let assert_selected = |selected: Option<PowerProfile>| {
                    assert_eq!(
                        label.text(),
                        crate::widgets::tr(selected.map_or("", PowerProfile::label))
                    );
                    assert!(group.is_sensitive());
                    assert_eq!(
                        group.active_name().as_deref(),
                        selected.map(PowerProfile::name)
                    );
                };
                assert_selected(Some(PowerProfile::Balanced));
                for mode in [
                    PowerProfile::PowerSaver,
                    PowerProfile::Performance,
                    PowerProfile::Balanced,
                ] {
                    choose(mode);
                    assert_selected(Some(mode));
                    app.receive_snapshot(&state);
                    assert_selected(Some(mode));
                    if mode == PowerProfile::PowerSaver {
                        // The action succeeds before the service publishes its state.
                        glib::MainContext::default()
                            .block_on(glib::timeout_future(Duration::from_millis(350)));
                        app.receive_snapshot(&state);
                        assert_selected(Some(mode));
                    }
                    state.power.profile = Some(mode);
                    app.receive_snapshot(&state);
                    paint(mode.name());
                    assert!(actions.borrow().iter().any(|a| matches!(a,
                        Action::SetPowerProfile { profile } if *profile == mode)));
                    assert_eq!(size(), original);
                    assert_selected(Some(mode));
                }
                choose(PowerProfile::Balanced);
                // Rapid selections keep the final choice visible while an
                // earlier write and its delayed snapshot catch up.
                choose(PowerProfile::PowerSaver);
                choose(PowerProfile::Balanced);
                choose(PowerProfile::Performance);
                assert_selected(Some(PowerProfile::Performance));
                glib::MainContext::default()
                    .block_on(glib::timeout_future(Duration::from_millis(10)));
                state.power.profile = Some(PowerProfile::PowerSaver);
                app.receive_snapshot(&state);
                assert_selected(Some(PowerProfile::Performance));
                state.power.profile = Some(PowerProfile::Performance);
                app.receive_snapshot(&state);
                let writes = actions
                    .borrow()
                    .iter()
                    .filter_map(|a| match a {
                        Action::SetPowerProfile { profile } => Some(*profile),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(writes.len(), 5);
                assert_eq!(
                    writes[3..],
                    [PowerProfile::PowerSaver, PowerProfile::Performance]
                );

                let handler = app.local_action.replace(Some(Rc::new(|_| {
                    Box::pin(async { Err("Power profile change denied".into()) })
                })));
                choose(PowerProfile::PowerSaver);
                assert_selected(Some(PowerProfile::PowerSaver));
                paint("power-denied");
                assert_selected(Some(PowerProfile::Performance));
                app.local_action.replace(handler);
                state.power.profile = Some(PowerProfile::Balanced);
                app.receive_snapshot(&state);
                assert_selected(Some(PowerProfile::Balanced));
                state.power.profile = Some(PowerProfile::Performance);
                app.receive_snapshot(&state);
                paint("external");
                assert_selected(Some(PowerProfile::Performance));
                assert!(group.grab_focus());
                let focus = window.root().unwrap().focus().unwrap();
                assert!(group.child_focus(gtk::DirectionType::Left));
                assert_ne!(window.root().unwrap().focus(), Some(focus));
                state.power.profile = None;
                app.receive_snapshot(&state);
                assert_selected(None);
                state.power.available = false;
                app.receive_snapshot(&state);
                paint("no-modes");
                assert!(!group.is_mapped());
                state.power.available = true;
                state.power.profile = Some(PowerProfile::Balanced);
                app.receive_snapshot(&state);
                assert_selected(Some(PowerProfile::Balanced));
                assert_eq!(
                    actions
                        .borrow()
                        .iter()
                        .filter(|a| matches!(a, Action::SetPowerProfile { .. }))
                        .count(),
                    5
                );
                assert!(
                    find(&card, &|widget| widget
                        .downcast_ref::<gtk::Label>()
                        .is_some_and(|label| label.text() == "Studio monitor"
                            && label.tooltip_text().as_deref()
                                == Some("Studio monitor (card0-DP-2)")))
                    .is_some()
                );
                let scale = find(&card, &|w| w.is::<gtk::Scale>())
                    .unwrap()
                    .downcast::<gtk::Scale>()
                    .unwrap();
                scale.set_value(30.);
                glib::MainContext::default()
                    .block_on(glib::timeout_future(Duration::from_millis(250)));
                assert!(
                    actions
                        .borrow()
                        .iter()
                        .any(|a| matches!(a, Action::Brightness { percent: 30., .. }))
                );
            }
            _ => {
                assert_eq!(polls(), 1);
                assert!(
                    actions
                        .borrow()
                        .iter()
                        .any(|a| matches!(a, Action::BluetoothPoll { device: None }))
                );
                let device = find(&card, &|w| w.has_css_class("bt-device")).unwrap();
                device
                    .first_child()
                    .unwrap()
                    .downcast::<gtk::Button>()
                    .unwrap()
                    .emit_clicked();
                paint("detail");
                check_scroll(&card, false);
                let controls = &mut state.bluetooth.devices[0].controls;
                for (i, label) in [
                    "Noise cancellation",
                    "Transparency",
                    "Spatial audio",
                    "Auto pause",
                    "Wear detection",
                ]
                .iter()
                .enumerate()
                {
                    controls.push(BluetoothControl {
                        id: format!("switch{i}"),
                        label: (*label).into(),
                        quick: true,
                        choices: vec!["Off".into(), "On".into()],
                        value: "On".into(),
                        ..Default::default()
                    });
                }
                app.receive_snapshot(&state);
                paint("detail-expanded");
                if window.height() >= 720 {
                    assert!(card.height() > 420);
                    check_scroll(&card, false);
                } else if window.height() <= 480 {
                    check_scroll(&card, true);
                }
                let stable = size();
                let toggle = find(&card, &|w| w.is::<adw::SwitchRow>())
                    .and_downcast::<adw::SwitchRow>()
                    .unwrap();
                assert!(toggle.grab_focus());
                let bounds = toggle.compute_bounds(&card).unwrap();
                state.bluetooth.devices[0].busy = true;
                app.receive_snapshot(&state);
                paint("detail-writing");
                assert_eq!(size(), stable);
                assert_eq!(toggle.compute_bounds(&card).unwrap(), bounds);
                state.bluetooth.devices[0].busy = false;
                state.bluetooth.devices[0].controls[3].value = "Off".into();
                state.audio.default_output = state.audio.outputs[1].name.clone();
                app.receive_snapshot(&state);
                paint("detail-default");
                assert_eq!(size(), stable);
                assert!(toggle.is_mapped() && !toggle.is_active());
                assert!(toggle.is_focus(), "focus lost on write");
                assert_eq!(toggle.compute_bounds(&card).unwrap(), bounds);
                glib::MainContext::default()
                    .block_on(glib::timeout_future(Duration::from_millis(2100)));
                assert!(actions.borrow().iter().any(|a| matches!(a, Action::BluetoothPoll { device: Some(path) } if *path == state.bluetooth.devices[0].path)));
                assert!(!actions.borrow().iter().any(|a| matches!(
                    a,
                    Action::BluetoothScan {} | Action::BluetoothControl { .. }
                )));
                let mut choices = state.clone();
                choices.bluetooth.devices[0].controls.extend([
                    BluetoothControl {
                        id: "strength".into(),
                        label: "Strength".into(),
                        quick: true,
                        value: "Low".into(),
                        choices: ["Off", "Low", "High"].map(str::to_owned).into(),
                        ..Default::default()
                    },
                    BluetoothControl {
                        id: "long-mode".into(),
                        label: "Long mode".into(),
                        quick: true,
                        value: "Long first choice label".into(),
                        choices: ["Long first choice label", "Long second choice label"]
                            .map(str::to_owned)
                            .into(),
                        ..Default::default()
                    },
                ]);
                app.receive_snapshot(&choices);
                paint("bluetooth-choices");
                let modes = find(&card, &|w| w.is::<adw::ToggleGroup>())
                    .and_downcast::<adw::ToggleGroup>()
                    .unwrap();
                assert!(modes.has_css_class("round"));
                assert_eq!(modes.active(), 1);
                assert!(
                    find(&card, &|w| w
                        .downcast_ref::<adw::ComboRow>()
                        .is_some_and(|row| row.title() == "Long mode"))
                    .is_some()
                );
                choices.bluetooth.devices[0]
                    .controls
                    .iter_mut()
                    .find(|control| control.id == "strength")
                    .unwrap()
                    .value = "High".into();
                app.receive_snapshot(&choices);
                assert_eq!(modes.active(), 2);
                assert!(
                    !actions
                        .borrow()
                        .iter()
                        .any(|action| matches!(action, Action::BluetoothControl { .. }))
                );
                modes.set_active(0);
                paint("bluetooth-choice-write");
                assert!(actions.borrow().iter().any(|action| matches!(
                    action, Action::BluetoothControl { id, value, .. } if id == "strength" && value == "Off"
                )));
                let mut crowded = state.clone();
                let controls = &mut crowded.bluetooth.devices[0].controls;
                let toggle = controls.last().unwrap().clone();
                for i in 0..36 {
                    controls.push(BluetoothControl {
                        id: format!("option{i}"),
                        label: format!("Option {i}"),
                        ..toggle.clone()
                    });
                }
                app.receive_snapshot(&crowded);
                paint("detail-scroll");
                check_scroll(&card, true);
                assert!(card.height() <= window.height() - crate::popup::PANEL_HEIGHT - 24);
                let scroller = find(&card, &|w| {
                    w.downcast_ref::<gtk::ScrolledWindow>()
                        .is_some_and(|s| s.vadjustment().upper() > s.vadjustment().page_size())
                })
                .unwrap();
                let scroll = scroller
                    .downcast::<gtk::ScrolledWindow>()
                    .unwrap()
                    .vadjustment();
                scroll.set_value(120.);
                crowded.bluetooth.devices[0].controls[0].value = "81%".into();
                app.receive_snapshot(&crowded);
                paint("detail-reading");
                assert_eq!(scroll.value(), 120.);
                let back = find(&card, &|w| {
                    w.downcast_ref::<gtk::Button>()
                        .is_some_and(|b| b.icon_name().as_deref() == Some("go-previous-symbolic"))
                })
                .unwrap();
                back.downcast::<gtk::Button>().unwrap().emit_clicked();
                state.bluetooth.devices[0].name =
                    "Studio Buds • Wireless noise cancelling headphones".into();
                for index in 1..=12 {
                    state.bluetooth.devices.push(BluetoothDevice {
                        name: format!("Keyboard {index}"),
                        path: format!("/device/{index}"),
                        icon: "input-keyboard".into(),
                        ..Default::default()
                    });
                }
                app.receive_snapshot(&state);
                paint("many");
                check_name(&card, &state.bluetooth.devices[0].name);
                if window.height() <= 960 {
                    check_scroll(&card, true);
                }
                assert!(card.height() > original.1 && card.height() < window.height());
                state.bluetooth.pairing = Some(state.bluetooth.devices[0].path.clone());
                state.bluetooth.prompt = Some(BluetoothPrompt {
                    id: 3,
                    message: "123456".into(),
                    ..Default::default()
                });
                app.receive_snapshot(&state);
                paint("pair");
                assert!(
                    find(&card, &|w| w
                        .downcast_ref::<gtk::Label>()
                        .is_some_and(|l| l.text() == "123456"))
                    .is_some()
                );
                state.bluetooth.pairing = None;
                state.bluetooth.prompt = None;
                state.bluetooth.powered = false;
                state.bluetooth.enabled = false;
                state.bluetooth.blocked = true;
                app.receive_snapshot(&state);
                paint("off");
                assert!(card.height() < original.1);
                assert!(
                    !find(&card, &|w| w.widget_name() == "bluetooth-power")
                        .unwrap()
                        .is_sensitive()
                );
                let before = polls();
                state.bluetooth.blocked = false;
                state.bluetooth.enabled = true;
                state.bluetooth.powered = true;
                app.receive_snapshot(&state);
                paint("bt-resumed");
                assert_eq!(polls(), before + 1);
                app.hide_quick();
                glib::MainContext::default()
                    .block_on(glib::timeout_future(Duration::from_millis(2200)));
                assert_eq!(
                    polls(),
                    before + 1,
                    "Bluetooth polling continued while hidden"
                );
                assert!(
                    !actions
                        .borrow()
                        .iter()
                        .any(|a| matches!(a, Action::BluetoothPower { .. }))
                );
            }
        }
        app.hide_quick();
    }
}
