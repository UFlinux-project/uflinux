//! Run in an isolated graphical session with no daemon or hardware.
use super::*;
use adw::prelude::{ComboRowExt, PreferencesRowExt};
use std::time::Duration;

#[path = "../../shared/test_snapshot.rs"]
mod test_snapshot;
use test_snapshot::{check_name, find};

fn settle() {
    let main = glib::MainLoop::new(None, false);
    let timer = main.clone();
    glib::timeout_add_local_once(Duration::from_millis(250), move || timer.quit());
    main.run();
}

fn check_switcher(root: &gtk::Widget, ids: &[&str]) -> adw::InlineViewSwitcher {
    let switcher = find(root, &|widget| widget.is::<adw::InlineViewSwitcher>())
        .and_downcast::<adw::InlineViewSwitcher>()
        .unwrap();
    assert!(switcher.has_css_class("round"));
    assert_eq!(
        switcher.display_mode(),
        adw::InlineViewSwitcherDisplayMode::Both
    );
    for role in [gtk::AccessibleRole::TabList, gtk::AccessibleRole::Tab] {
        assert!(
            find(switcher.upcast_ref(), &|widget| widget.accessible_role()
                == role)
            .is_some()
        );
    }
    let stack = switcher.stack().unwrap();
    let theme = gtk::IconTheme::for_display(&switcher.display());
    for id in ids {
        let page = stack.page(&stack.child_by_name(id).unwrap());
        assert!(page.is_visible());
        assert!(page.title().is_some_and(|title| !title.is_empty()));
        assert!(theme.has_icon(&page.icon_name().unwrap()));
    }
    switcher
}

#[test]
#[ignore = "requires a private GTK display"]
fn settings_power_limits() {
    use settings_core::power_limits::{Request, Status};

    adw::init().unwrap();
    let application = gtk::Application::builder()
        .application_id("org.uflinux.TestPowerLimits")
        .build();
    application.register(gio::Cancellable::NONE).unwrap();
    let mut app = App::for_desktop(&application);
    Rc::get_mut(&mut app).unwrap().desktop_mode = false;
    let writes = Rc::new(RefCell::new(Vec::new()));
    let requests = writes.clone();
    app.local_action.replace(Some(Rc::new(move |action| {
        let mut reply = serde_json::Value::Null;
        if let Action::System {
            operation: SystemAction::PowerLimits { request },
        } = action
            && let Request::Restore { id } = request
        {
            requests.borrow_mut().push(id);
            let mut status = test_snapshot::power_limits();
            status.limits[1].current_uw = 25_000_000;
            reply = serde_json::to_value(status).unwrap();
        }
        Box::pin(async move { Ok(reply) })
    })));
    let mut state = test_snapshot::fixture();
    state.power_limits = Some(test_snapshot::power_limits());
    app.receive_snapshot(&state);
    app.open_page("power");
    settle();
    let window = app.full.borrow().clone().unwrap().upcast::<gtk::Widget>();
    let group = find(&window, &|widget| widget.widget_name() == "Power limits").unwrap();
    let cpu = find(&group, &|widget| {
        widget
            .downcast_ref::<adw::ActionRow>()
            .is_some_and(|row| row.title() == "CPU package 0")
    })
    .unwrap();
    let restore = find(&cpu, &|widget| {
        widget
            .downcast_ref::<gtk::Button>()
            .is_some_and(|button| button.icon_name().as_deref() == Some("edit-undo-symbolic"))
    })
    .and_downcast::<gtk::Button>()
    .unwrap();
    let scale = find(&cpu, &|widget| widget.is::<gtk::Scale>())
        .and_downcast::<gtk::Scale>()
        .unwrap();
    assert_eq!(scale.value(), 18.);
    assert!(restore.is_sensitive());
    restore.emit_clicked();
    settle();
    assert_eq!(writes.borrow().as_slice(), &["cpu"]);
    assert_eq!(scale.value(), 25.);
    assert!(!restore.is_sensitive());

    state.power_limits = Some(Status::default());
    app.receive_snapshot(&state);
    assert!(find(&group, &|widget| widget.is::<gtk::Scale>()).is_none());
}

#[test]
#[ignore = "requires a private GTK display"]
fn settings_window() {
    use adw::prelude::{AdwApplicationWindowExt, AdwDialogExt, AlertDialogExt, SidebarItemExt};

    gettextrs::setlocale(gettextrs::LocaleCategory::LcAll, "");
    adw::init().unwrap();
    let application = gtk::Application::builder()
        .application_id("org.uflinux.TestSettings")
        .build();
    application.register(gio::Cancellable::NONE).unwrap();
    let mut app = App::for_desktop(&application);
    Rc::get_mut(&mut app).unwrap().desktop_mode = false;
    let actions = Rc::new(std::cell::RefCell::new(Vec::new()));
    let reject_power = Rc::new(Cell::new(false));
    app.local_action.replace(Some(Rc::new({
        let actions = actions.clone();
        let reject_power = reject_power.clone();
        move |action| {
            let rejected = reject_power.get() && matches!(action, Action::SetPowerProfile { .. });
            actions.borrow_mut().push(action);
            Box::pin(async move {
                if rejected {
                    Err("Power mode change denied".into())
                } else {
                    Ok(serde_json::Value::Null)
                }
            })
        }
    })));
    let css = gtk::CssProvider::new();
    css.load_from_string(concat!(
        include_str!("../../shared/setup.css"),
        include_str!("settings.css")
    ));
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().unwrap(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let settings = gtk::Settings::default().unwrap();
    if let Ok(theme) = std::env::var("TEST_ICONS") {
        settings.set_gtk_icon_theme_name(Some(&theme));
    }
    if let Ok(font) = std::env::var("TEST_FONT") {
        settings.set_gtk_font_name(Some(&font));
    }
    let mut snapshot = test_snapshot::fixture();
    snapshot.printing.installed = true;
    snapshot.printing.running = true;
    snapshot.printing.enabled = true;
    snapshot.printing.queues.push(PrinterQueue {
        name: "Studio".into(),
        uri: "ipp://studio.local".into(),
        driver: String::new(),
        detail: String::new(),
        kind: DeviceKind::Network,
        is_default: true,
        accepting: true,
        state: PrinterState::Idle,
    });
    snapshot.nvidia.available = true;
    snapshot.nvidia.installed = true;
    snapshot.nvidia.modules_loaded = true;
    snapshot.nvidia.gpu_unlock = Some(NvidiaUnlock {
        enabled: true,
        reboot_required: true,
    });
    let results = [
        NvidiaUnlockStatus::Working,
        NvidiaUnlockStatus::Disabled,
        NvidiaUnlockStatus::Error {
            reason: "Firmware load failed".into(),
        },
    ];
    for (index, result) in results.into_iter().enumerate() {
        snapshot.nvidia.gpus.push(NvidiaGpu {
            pci_address: format!("0000:0{}:00.0", index + 1),
            unlock: Some(result),
            device_id: "2204".into(),
            name: Some("Studio GPU".into()),
            open_compatible: true,
        });
    }
    use settings_core::pointing::{Control as PointingControl, Device as PointingDevice, Kind};
    snapshot.pointing.devices = Some(vec![
        PointingDevice {
            kind: Kind::Mouse,
            connection_id: Some("connection-a".into()),
            profile_id: Some("a0".into()),
            name: "Studio mouse".into(),
            controls: vec![PointingControl::AccelProfile, PointingControl::AccelSpeed],
        },
        PointingDevice {
            kind: Kind::GraphicsTablet,
            connection_id: None,
            profile_id: None,
            name: "Studio pen tablet".into(),
            controls: vec![],
        },
    ]);
    snapshot.displays.available = true;
    let mode = Mode {
        width: 1920,
        height: 1080,
        refresh: 60_000,
        preferred: true,
    };
    snapshot.displays.outputs = ["HDMI-1", "DP-1"]
        .into_iter()
        .enumerate()
        .map(|(index, name)| Output {
            name: name.into(),
            enabled: true,
            x: index as i32 * 1920,
            scale: 1.0,
            adaptive_sync_control: name == "DP-1",
            hdr_control: name == "HDMI-1",
            current: Some(mode.clone()),
            modes: vec![mode.clone()],
            ..Default::default()
        })
        .collect();
    let buds = &mut snapshot.bluetooth.devices[0];
    buds.name = "Zařízení Buds4 uživatele Studio".into();
    buds.icon = "audio-headset".into();
    for (control, value) in buds.controls.iter_mut().zip(["100%", "99%", "0%"]) {
        control.value = value.into();
    }
    snapshot.bluetooth.devices.push(BluetoothDevice {
        path: "/org/bluez/hci0/dev_00_11_22_33_44_55".into(),
        address: "00:11:22:33:44:55".into(),
        name: "Mechanical Keyboard".into(),
        icon: "input-keyboard".into(),
        paired: true,
        ..Default::default()
    });
    snapshot.bluetooth.devices.push(BluetoothDevice {
        path: "/org/bluez/hci0/dev_00_11_22_33_44_56".into(),
        address: "00:11:22:33:44:56".into(),
        name: "North Studio • Bluetooth audio interface with a very long device name".into(),
        icon: "nonexistent-device".into(),
        ..Default::default()
    });
    app.create_full("network");
    let window = app.parent().unwrap();
    let sidebar = widgets::find_widget::<adw::Sidebar>(window.upcast_ref()).unwrap();
    assert_eq!(sidebar.sections().n_items(), 4);
    assert_eq!(sidebar.items().n_items() as usize, PAGES.len());
    for (index, category) in ["Connectivity", "Personalization", "Hardware", "System"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            sidebar.section(index as u32).unwrap().title(),
            Some(widgets::tr(category))
        );
    }
    if std::env::var_os("TEST_NARROW").is_some() {
        window.set_default_size(420, 620);
    }
    let settings_window = window.downcast_ref::<adw::ApplicationWindow>().unwrap();
    let wifi = &snapshot.network.services[0];
    app.open_network_connection(&wifi.path);
    assert!(settings_window.visible_dialog().is_none());
    app.receive_snapshot(&snapshot);
    settle();
    let dialog = settings_window.visible_dialog().unwrap();
    assert_eq!(dialog.title(), wifi.display_name());
    assert!(dialog.close());
    settle();
    let directory = std::env::var_os("UFLINUX_SETTINGS_SCREENSHOTS");
    for scheme in [theme::DARK, theme::LIGHT] {
        snapshot.appearance.color_scheme = scheme.into();
        app.receive_snapshot(&snapshot);
        for &(page, title, _) in PAGES {
            if page == "haptics" {
                continue;
            } // Covered separately with a connected fixture.
            eprintln!("{scheme} {page}");
            app.open_page(page);
            settle();
            let stack = app.stack.borrow().clone().unwrap();
            assert_eq!(stack.visible_child_name().as_deref(), Some(page));
            assert_eq!(
                sidebar.selected_item().unwrap().title(),
                Some(widgets::tr(title))
            );
            let root = stack.visible_child().unwrap();
            let reveal = |target| {
                app.destination
                    .set(Some(search_index::Destination { page, target }));
                crate::search::reveal(&app);
                settle();
            };
            let privacy = || {
                find(&root, &|widget| {
                    widget.downcast_ref::<adw::SwitchRow>().is_some_and(|row| {
                        row.title() == "Hide user accounts on the sign-in screen"
                    })
                })
                .and_downcast::<adw::SwitchRow>()
            };
            if page == "users" || page == "appearance" {
                assert!(privacy().is_none());
            }
            if page == "network" {
                let switcher = check_switcher(&root, &["wifi", "ethernet", "vpn"]);
                let tabs = switcher.stack().unwrap();
                check_name(&root, &snapshot.network.services[1].name);
                actions.borrow_mut().clear();
                reveal("ethernet");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("ethernet"));
                let mut network_change = snapshot.clone();
                network_change.network.services.push(Service {
                    path: "/net/connman/service/ethernet_test".into(),
                    kind: "ethernet".into(),
                    name: "Wired".into(),
                    interface: "eth0".into(),
                    state: "online".into(),
                    ..Default::default()
                });
                app.receive_snapshot(&network_change);
                settle();
                check_name(&root, "eth0");
                network_change
                    .network
                    .services
                    .last_mut()
                    .unwrap()
                    .interface = "enp1s0".into();
                app.receive_snapshot(&network_change);
                settle();
                check_name(&root, "enp1s0");
                tabs.set_visible_child_name("wifi");
                app.open_network_connection("/net/connman/service/ethernet_test");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("ethernet"));
                let dialog = settings_window.visible_dialog().unwrap();
                assert_eq!(dialog.title(), "enp1s0");
                assert!(dialog.close());
                settle();
                network_change.network.services.pop();
                network_change
                    .network
                    .technologies
                    .retain(|tech| tech.kind == "wifi");
                network_change.vpn = Vpn::default();
                app.receive_snapshot(&network_change);
                assert_eq!(tabs.visible_child_name().as_deref(), Some("wifi"));
                assert!(!switcher.is_mapped());
                network_change.network.technologies.clear();
                network_change.vpn = snapshot.vpn.clone();
                app.receive_snapshot(&network_change);
                assert_eq!(tabs.visible_child_name().as_deref(), Some("vpn"));
                settle();
                assert!(
                    !actions
                        .borrow()
                        .iter()
                        .any(|action| matches!(action, Action::VpnActivate {}))
                );
                network_change.vpn = Vpn::default();
                app.receive_snapshot(&network_change);
                assert!(tabs.visible_child_name().is_none());
                app.receive_snapshot(&snapshot);
                assert_eq!(tabs.visible_child_name().as_deref(), Some("wifi"));
                reveal("vpn");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("vpn"));
                assert!(
                    actions
                        .borrow()
                        .iter()
                        .any(|action| matches!(action, Action::VpnActivate {}))
                );
                reveal("wifi");
                let radio = find(&root, &|w| {
                    w.downcast_ref::<adw::SwitchRow>()
                        .is_some_and(|row| row.title() == "Wi-Fi")
                })
                .and_downcast::<adw::SwitchRow>()
                .unwrap();
                let scan = || {
                    find(&root, &|w| {
                        w.downcast_ref::<gtk::Button>()
                            .is_some_and(|button| button.label().as_deref() == Some("Scan"))
                    })
                };
                assert!(radio.is_sensitive() && scan().is_some());
                let mut blocked = snapshot.clone();
                blocked.network.wifi_hardware_blocked = true;
                app.receive_snapshot(&blocked);
                assert!(!radio.is_sensitive() && scan().is_none());
                assert!(!radio.is_active());
                blocked.network.wifi_hardware_blocked = false;
                blocked.network.wifi_software_blocked = true;
                app.receive_snapshot(&blocked);
                assert!(radio.is_sensitive() && scan().is_none());
                app.receive_snapshot(&snapshot);
                assert!(scan().is_some());
            }
            if page == "audio" {
                let switcher = check_switcher(&root, &["output", "input"]);
                let tabs = switcher.stack().unwrap();
                reveal("Mute microphone");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("input"));
                reveal("Mute output");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("output"));
                let mute = find(&root, &|w| {
                    w.downcast_ref::<adw::SwitchRow>()
                        .is_some_and(|row| row.title() == "Mute output")
                })
                .unwrap();
                let picker = find(&root, &|w| {
                    w.downcast_ref::<adw::ComboRow>()
                        .is_some_and(|row| row.title() == "Choose output device")
                })
                .unwrap();
                let mut audio_change = snapshot.clone();
                audio_change.audio.default_output.clear();
                app.receive_snapshot(&audio_change);
                assert!(picker.is_sensitive());
                assert!(!mute.is_sensitive());
                audio_change.audio.outputs.clear();
                app.receive_snapshot(&audio_change);
                assert!(!mute.is_mapped());
                assert!(
                    find(&root, &|w| w
                        .downcast_ref::<adw::StatusPage>()
                        .is_some_and(|status| status.title() == "No output devices"))
                    .is_some()
                );
                audio_change.audio.available = false;
                app.receive_snapshot(&audio_change);
                assert!(!switcher.is_mapped());
                app.receive_snapshot(&snapshot);
                assert!(switcher.is_mapped() && mute.is_sensitive());
            }
            if page == "displays" {
                let switcher = check_switcher(&root, &["HDMI-1", "DP-1"]);
                let tabs = switcher.stack().unwrap();
                assert_eq!(tabs.visible_child_name().as_deref(), Some("HDMI-1"));
                reveal("Variable refresh rate");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("DP-1"));
                reveal("High dynamic range (HDR)");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("HDMI-1"));
                reveal("Variable refresh rate");
                let mut unplugged = snapshot.clone();
                unplugged.displays.outputs.pop();
                app.receive_snapshot(&unplugged);
                assert_eq!(tabs.visible_child_name().as_deref(), Some("HDMI-1"));
                assert!(!switcher.is_mapped());
                assert!(
                    find(&root, &|w| w
                        .downcast_ref::<adw::PreferencesRow>()
                        .is_some_and(|row| row.title() == "Variable refresh rate"))
                    .is_none()
                );
                app.receive_snapshot(&snapshot);
                assert_eq!(tabs.visible_child_name().as_deref(), Some("HDMI-1"));
            }
            if page == "pointing-devices" {
                app.open_page("mouse");
                let switcher = check_switcher(&root, &["mouse", "graphics-tablet"]);
                let tabs = switcher.stack().unwrap();
                assert_eq!(tabs.visible_child_name().as_deref(), Some("mouse"));
                assert!(
                    !tabs
                        .page(&tabs.child_by_name("trackball").unwrap())
                        .is_visible()
                );
                reveal("graphics-tablet");
                assert_eq!(
                    tabs.visible_child_name().as_deref(),
                    Some("graphics-tablet")
                );
                let mut with_custom = snapshot.clone();
                let devices = with_custom.pointing.devices.as_mut().unwrap();
                for (kind, name) in [
                    (Kind::Touchpad, "Studio touchpad"),
                    (Kind::Trackpoint, "Studio pointing stick"),
                    (Kind::Trackball, "Studio trackball"),
                ] {
                    devices.push(PointingDevice {
                        connection_id: None,
                        profile_id: None,
                        kind,
                        name: name.into(),
                        controls: vec![],
                    });
                }
                app.receive_snapshot(&with_custom);
                assert_eq!(
                    tabs.visible_child_name().as_deref(),
                    Some("graphics-tablet")
                );
                let theme = gtk::IconTheme::for_display(&switcher.display());
                for id in [
                    "mouse",
                    "graphics-tablet",
                    "touchpad",
                    "trackpoint",
                    "trackball",
                ] {
                    let page = tabs.page(&tabs.child_by_name(id).unwrap());
                    assert!(page.is_visible());
                    let icon = page.icon_name().unwrap();
                    assert!(theme.has_icon(&icon));
                    let resolved = theme.lookup_icon(
                        &icon,
                        &[],
                        20,
                        1,
                        switcher.direction(),
                        gtk::IconLookupFlags::empty(),
                    );
                    let file = resolved.file().unwrap();
                    let uri = file.uri();
                    assert!(uri.contains("-symbolic."));
                    if matches!(id, "trackpoint" | "trackball") {
                        assert!(uri.starts_with("resource:///org/uflinux/Settings/icons/"));
                        assert!(uri.ends_with(&format!("uflinux-{id}-symbolic.svg")));
                    } else if theme.theme_name().starts_with("Papirus") {
                        let file = file.path().unwrap();
                        assert!(
                            file.components().any(|part| part
                                .as_os_str()
                                .to_string_lossy()
                                .starts_with("Papirus"))
                        );
                    }
                }
                reveal("mouse");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("mouse"));
                let mut both = snapshot.clone();
                let mut second = both.pointing.devices.as_ref().unwrap()[0].clone();
                second.connection_id = Some("connection-b".into());
                second.profile_id = Some("b0".into());
                both.pointing.devices.as_mut().unwrap().push(second);
                both.pointing.mice.insert(
                    "b0".into(),
                    settings_core::pointing::ProfileSettings {
                        accel_speed: Some(-0.3),
                        ..Default::default()
                    },
                );
                app.receive_snapshot(&both);
                settle();
                let picker = find(&root, &|widget| widget.widget_name() == "connected-mice")
                    .and_downcast::<gtk::FlowBox>()
                    .unwrap();
                for (index, name) in ["Studio mouse (1)", "Studio mouse (2)"].iter().enumerate() {
                    let card = picker.child_at_index(index as i32).unwrap();
                    assert_eq!(card.tooltip_text().as_deref(), Some(*name));
                }
                let scale = || {
                    find(&root, &|widget| widget.is::<gtk::Scale>())
                        .and_downcast::<gtk::Scale>()
                        .unwrap()
                };
                actions.borrow_mut().clear();
                scale().set_value(0.35);
                picker.select_child(&picker.child_at_index(1).unwrap());
                settle();
                assert_eq!(scale().value(), -0.3);
                assert!(matches!(actions.borrow().as_slice(),
                    [Action::SetMouse { mouse, setting: settings_core::pointing::Setting::AccelSpeed(Some(value)) }]
                    if mouse.profile_id == "a0" && *value == 0.35));
                actions.borrow_mut().clear();
                scale().set_value(0.65);
                let reset = find(&root, &|widget| {
                    widget
                        .downcast_ref::<gtk::Button>()
                        .is_some_and(|button| button.label().as_deref() == Some("Restore Defaults"))
                })
                .and_downcast::<gtk::Button>()
                .unwrap();
                reset.emit_clicked();
                settle();
                assert!(matches!(actions.borrow().as_slice(),
                    [Action::ResetMouse { mouse }] if mouse.profile_id == "b0"));
                let mut ambiguous = both.clone();
                ambiguous
                    .pointing
                    .devices
                    .as_mut()
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .profile_id = None;
                app.receive_snapshot(&ambiguous);
                settle();
                assert_eq!(picker.selected_children()[0].index(), 1);
                assert!(!scale().is_sensitive());
                let mut first_only = both.clone();
                first_only.pointing.devices.as_mut().unwrap().pop();
                app.receive_snapshot(&first_only);
                settle();
                assert!(picker.child_at_index(1).is_none());
                assert_eq!(picker.selected_children()[0].index(), 0);
                assert_eq!(scale().value(), 0.0);
                let mut unplugged = snapshot.clone();
                unplugged.pointing.devices.as_mut().unwrap().remove(0);
                app.receive_snapshot(&unplugged);
                assert!(
                    !tabs
                        .page(&tabs.child_by_name("mouse").unwrap())
                        .is_visible()
                );
                assert_eq!(
                    tabs.visible_child_name().as_deref(),
                    Some("graphics-tablet")
                );
                let mut empty = snapshot.clone();
                empty.pointing.devices = Some(vec![]);
                app.receive_snapshot(&empty);
                assert!(!tabs.is_visible());
                assert!(!switcher.is_mapped());
                let status = find(&root, &|widget| widget.is::<adw::StatusPage>())
                    .and_downcast::<adw::StatusPage>()
                    .unwrap();
                assert_eq!(status.title(), "No pointing devices connected");
                empty.pointing.devices = None;
                app.receive_snapshot(&empty);
                assert_eq!(
                    status.title(),
                    "Local pointing devices are unavailable in this session"
                );
                app.receive_snapshot(&snapshot);
                assert_eq!(tabs.visible_child_name().as_deref(), Some("mouse"));
                assert!(
                    find(&root, &|widget| widget
                        .downcast_ref::<gtk::Button>()
                        .is_some_and(
                            |button| button.label().as_deref() == Some("Replay")
                        ))
                    .is_none()
                );
                settle();
            }
            if page == "graphics" {
                reveal("Frame scheduler");
                let scheduler = find(&root, &|widget| {
                    widget
                        .downcast_ref::<adw::ComboRow>()
                        .is_some_and(|row| row.title() == "Frame scheduler")
                })
                .and_downcast::<adw::ComboRow>()
                .unwrap();
                assert_eq!(scheduler.selected(), 0);
                assert_eq!(scheduler.model().unwrap().n_items(), 3);
                for mode in [1, 2, 0] {
                    actions.borrow_mut().clear();
                    scheduler.set_selected(mode);
                    settle();
                    assert!(actions.borrow().iter().any(|a| matches!(a,
                        Action::SetAppearance { appearance } if appearance.desktop.frame_scheduler == mode
                    )));
                }
                let tabs = check_switcher(&root, &["applications", "nvidia"])
                    .stack()
                    .unwrap();
                reveal("NVIDIA graphics cards");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("nvidia"));
                assert!(find(&root, &|widget| widget.has_css_class("search-target")).is_some());
                tabs.set_visible_child_name("applications");
                app.open_page("nvidia");
                settle();
                assert_eq!(stack.visible_child_name().as_deref(), Some("graphics"));
                assert_eq!(tabs.visible_child_name().as_deref(), Some("nvidia"));
                assert!(
                    find(&root, &|widget| widget
                        .downcast_ref::<adw::SwitchRow>()
                        .is_some_and(
                            |row| row.title() == "GPU unlock" && row.is_active()
                        ))
                    .is_some()
                );
                let badges = ["success", "warning", "error"].map(|status| {
                    find(&root, &|widget| {
                        widget.has_css_class("gpu-unlock-status") && widget.has_css_class(status)
                    })
                    .unwrap()
                    .color()
                });
                assert_ne!(badges[0], badges[1]);
                assert_ne!(badges[1], badges[2]);
            }
            if page == "displays" {
                assert!(
                    find(&root, &|w| w.downcast_ref::<gtk::Label>().is_some_and(
                        |label| label.text() == "Studio monitor (card0-DP-2)"
                    ))
                    .is_some()
                );
            }
            if page == "power" {
                let profile = find(&root, &|w| {
                    w.has_css_class("icon-active")
                        && find(w, &|child| child.is::<gtk::CheckButton>()).is_some()
                })
                .unwrap();
                let mut switched = snapshot.clone();
                switched.power.profile = Some(PowerProfile::Performance);
                app.receive_snapshot(&switched);
                assert!(!profile.has_css_class("icon-active"));
                app.receive_snapshot(&snapshot);
                assert!(profile.has_css_class("icon-active"));
                let performance = find(&root, &|w| {
                    w.downcast_ref::<adw::ActionRow>()
                        .is_some_and(|row| row.title() == "Performance")
                })
                .unwrap();
                let option = find(&performance, &|w| w.is::<gtk::CheckButton>())
                    .and_downcast::<gtk::CheckButton>()
                    .unwrap();
                reject_power.set(true);
                option.set_active(true);
                assert!(option.is_active());
                settle();
                assert!(!option.is_active());
                assert!(profile.has_css_class("icon-active"));
                reject_power.set(false);
            }
            if page == "bluetooth" {
                for id in ["bluetooth-scan", "bluetooth-receive"] {
                    reveal(id);
                    assert!(
                        find(&root, &|w| w.widget_name() == id
                            && w.has_css_class("search-target"))
                        .is_some()
                    );
                }
                let power = find(&root, &|w| w.widget_name() == "bluetooth-power")
                    .and_downcast::<gtk::Switch>()
                    .unwrap();
                let mut blocked = snapshot.clone();
                blocked.bluetooth.blocked = true;
                blocked.bluetooth.powered = false;
                app.receive_snapshot(&blocked);
                assert!(!power.is_sensitive());
                assert!(!power.is_active());
                reveal("bluetooth-scan");
                assert!(power.has_css_class("search-target"));
                app.receive_snapshot(&snapshot);
                assert!(power.is_sensitive());
                let confirmed = Rc::new(Cell::new(false));
                let result = confirmed.clone();
                crate::widgets::confirm(
                    &app,
                    "Forget Device?",
                    "Studio Buds",
                    "Forget Device",
                    move |_| result.set(true),
                );
                settle();
                let alert = app
                    .parent()
                    .and_downcast::<adw::ApplicationWindow>()
                    .unwrap()
                    .visible_dialog()
                    .and_downcast::<adw::AlertDialog>()
                    .unwrap();
                assert_eq!(alert.default_response().as_deref(), Some("cancel"));
                assert_eq!(alert.close_response(), "cancel");
                let cancel = alert
                    .default_widget()
                    .and_downcast::<gtk::Button>()
                    .unwrap();
                assert_eq!(cancel.label().as_deref(), Some("Cancel"));
                cancel.emit_clicked();
                settle();
                assert!(!confirmed.get());
                for device in &snapshot.bluetooth.devices {
                    check_name(&root, &device.name);
                }
                let headset = find(&root, &|w| {
                    w.downcast_ref::<gtk::Image>()
                        .is_some_and(|i| i.icon_name().as_deref() == Some("audio-headset-symbolic"))
                })
                .unwrap();
                assert!(headset.has_css_class("icon-active"));
                let active_color = headset.color();
                assert!(
                    find(&root, &|w| w.downcast_ref::<gtk::Image>().is_some_and(
                        |i| i.icon_name().as_deref() == Some("bluetooth-active-symbolic")
                    ) && w.has_css_class("device-icon")
                        && !w.has_css_class("icon-active"))
                    .is_some()
                );
                let mut disconnected = snapshot.clone();
                disconnected.bluetooth.devices[0].connected = false;
                app.receive_snapshot(&disconnected);
                assert!(!headset.has_css_class("icon-active"));
                assert_ne!(headset.color(), active_color);
                app.receive_snapshot(&snapshot);
                assert!(headset.has_css_class("icon-active"));
                settle();
            }
            if page == "audio" {
                let icon = find(&root, &|w| {
                    w.has_css_class("device-icon") && w.has_css_class("icon-active")
                })
                .unwrap();
                let mut switched = snapshot.clone();
                switched.audio.default_output = switched.audio.outputs[1].name.clone();
                app.receive_snapshot(&switched);
                assert!(!icon.has_css_class("icon-active"));
                app.receive_snapshot(&snapshot);
                assert!(icon.has_css_class("icon-active"));
                settle();
            }
            let capture = |name: &str| {
                if let Some(dir) = &directory {
                    let file = std::path::Path::new(dir).join(format!("{scheme}-{name}.png"));
                    assert!(
                        std::process::Command::new("grim")
                            .arg(file)
                            .status()
                            .unwrap()
                            .success()
                    );
                }
            };
            capture(page);
            if page == "appearance" {
                let rendering = find(&root, &|w| {
                    w.downcast_ref::<adw::ComboRow>()
                        .is_some_and(|row| row.title() == "Font rendering")
                })
                .and_downcast::<adw::ComboRow>()
                .unwrap();
                assert_eq!(rendering.selected(), 1);
                let mut changed = snapshot.clone();
                changed.appearance.font_rendering = FontRenderingPreset::Sharp;
                changed.appearance.text_scale = 1.375;
                app.receive_snapshot(&changed);
                assert_eq!(rendering.selected(), 2);
                assert!(settings.is_gtk_hint_font_metrics());
                app.receive_snapshot(&snapshot);
                assert_eq!(rendering.selected(), 1);
            }
            if page == "users" {
                use adw::prelude::{
                    ActionRowExt, AdwApplicationWindowExt, AdwDialogExt, ComboRowExt,
                };
                let window = app
                    .parent()
                    .unwrap()
                    .downcast::<adw::ApplicationWindow>()
                    .unwrap();
                let tabs = check_switcher(&root, &["My Account", "Manage"])
                    .stack()
                    .unwrap();
                assert_eq!(tabs.visible_child_name().as_deref(), Some("My Account"));
                let users = settings_core::users::local().unwrap();
                let uid = unsafe { libc::getuid() };
                let account_rows = |root: &gtk::Widget| {
                    find(root, &|w| {
                        w.is::<adw::ActionRow>()
                            && find(w, &|child| child.is::<adw::Avatar>()).is_some()
                    })
                    .and_downcast::<adw::ActionRow>()
                };
                assert!(account_rows(&root).is_none());
                if users.iter().any(|u| u.uid == uid) {
                    for (title, shot) in [
                        ("Edit Profile", "users-edit"),
                        ("Change Password", "users-password"),
                    ] {
                        let row = find(&root, &|w| {
                            w.downcast_ref::<adw::ActionRow>()
                                .is_some_and(|r| r.title() == title)
                        })
                        .and_downcast::<adw::ActionRow>()
                        .unwrap();
                        ActionRowExt::activate(&row);
                        settle();
                        let dialog = window.visible_dialog().unwrap();
                        assert_eq!(dialog.title(), title);
                        assert_eq!(
                            find(dialog.upcast_ref(), &|w| w
                                .downcast_ref::<adw::PasswordEntryRow>()
                                .is_some_and(|r| r.title() == "Current password"))
                            .is_some(),
                            title == "Change Password"
                        );
                        capture(shot);
                        dialog.close();
                        settle();
                    }
                }
                tabs.set_visible_child_name("Manage");
                settle();
                let row = privacy().unwrap();
                assert!(!row.is_active());
                capture("users-manage");
                let background = find(&root, &|w| {
                    w.downcast_ref::<adw::ActionRow>()
                        .is_some_and(|row| row.title() == "Sign-in background")
                })
                .and_downcast::<adw::ActionRow>()
                .unwrap();
                ActionRowExt::activate(&background);
                settle();
                let picker = window.visible_dialog().unwrap();
                assert_eq!(picker.title(), "Sign-in background");
                let save = picker.default_widget().unwrap();
                assert!(!save.is_sensitive());
                if std::path::Path::new("/usr/share/backgrounds/uflinux/Road.jpg").is_file() {
                    let tile = find(picker.upcast_ref(), &|w| {
                        w.tooltip_text().as_deref() == Some("Road")
                    })
                    .and_downcast::<gtk::Button>()
                    .unwrap();
                    tile.emit_clicked();
                    for _ in 0..15 {
                        settle();
                        if save.is_sensitive() {
                            break;
                        }
                    }
                    assert!(save.is_sensitive());
                }
                capture("users-wallpaper");
                picker.close();
                settle();
                let mut hidden = snapshot.clone();
                hidden.hide_accounts = true;
                app.receive_snapshot(&hidden);
                assert!(row.is_active());
                settle();
                capture("users-private");
                app.receive_snapshot(&snapshot);
                assert!(!row.is_active());
                if let Some(other) = users.iter().find(|u| u.uid != uid) {
                    let row = account_rows(&root).unwrap();
                    assert_eq!(row.title(), other.name);
                    ActionRowExt::activate(&row);
                    settle();
                    let editor = window.visible_dialog().unwrap();
                    assert_eq!(editor.title(), "Manage User");
                    capture("users-other");
                    let reset = find(editor.upcast_ref(), &|w| {
                        w.downcast_ref::<adw::ActionRow>()
                            .is_some_and(|r| r.title() == "Reset Password")
                    })
                    .and_downcast::<adw::ActionRow>()
                    .unwrap();
                    ActionRowExt::activate(&reset);
                    settle();
                    let dialog = window.visible_dialog().unwrap();
                    assert_eq!(dialog.title(), "Reset Password");
                    capture("users-reset");
                    dialog.close();
                    settle();
                    editor.close();
                    settle();
                } else {
                    assert!(account_rows(&root).is_none());
                }
                let add = find(&root, &|w| {
                    w.downcast_ref::<adw::ButtonContent>()
                        .is_some_and(|content| content.label() == "Add User")
                })
                .unwrap();
                add.ancestor(gtk::Button::static_type())
                    .and_downcast::<gtk::Button>()
                    .unwrap()
                    .emit_clicked();
                settle();
                let dialog = window.visible_dialog().unwrap();
                let role = find(dialog.upcast_ref(), &|w| w.is::<adw::ComboRow>()).unwrap();
                assert_eq!(role.downcast_ref::<adw::ComboRow>().unwrap().selected(), 0);
                let field = |title: &str| {
                    find(dialog.upcast_ref(), &|w| {
                        w.downcast_ref::<adw::EntryRow>()
                            .is_some_and(|row| row.title() == title)
                    })
                    .unwrap()
                    .downcast::<adw::EntryRow>()
                    .unwrap()
                };
                field("Full name").set_text("Jamie Lee");
                assert_eq!(field("Username").text(), "jamielee");
                field("Username").set_text("jamie");
                field("Full name").set_text("Jamie Lin");
                assert_eq!(field("Username").text(), "jamie");
                settle();
                capture("add-user");
                // Invalid input is rejected locally, before any system bus call.
                field("Username").set_text("-invalid");
                dialog
                    .default_widget()
                    .unwrap()
                    .downcast::<gtk::Button>()
                    .unwrap()
                    .emit_clicked();
                settle();
                assert!(
                    find(dialog.upcast_ref(), &|w| w.is::<gtk::Label>()
                        && w.has_css_class("error")
                        && w.is_mapped())
                    .is_some()
                );
                dialog.close();
                settle();
                reveal("My Account");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("My Account"));
                assert!(privacy().is_none());
                reveal("Sign-in screen");
                assert_eq!(tabs.visible_child_name().as_deref(), Some("Manage"));
                assert!(privacy().is_some());
                tabs.set_visible_child_name("My Account");
                settle();
            }
        }
    }
}

#[test]
#[ignore = "requires a private GTK display"]
fn settings_haptics() {
    use adw::prelude::SidebarItemExt;
    use settings_core::haptics::{Command, Device, Feature, Gamepad, Group};
    gettextrs::setlocale(gettextrs::LocaleCategory::LcAll, "");
    if let Some(dir) = std::env::var_os("TEST_LOCALEDIR") {
        for domain in ["uflinux-settings", "uflinux-haptics"] {
            gettextrs::bindtextdomain(domain, std::path::Path::new(&dir)).unwrap();
            gettextrs::bind_textdomain_codeset(domain, "UTF-8").unwrap();
        }
    }
    adw::init().unwrap();
    let application = gtk::Application::builder()
        .application_id("org.uflinux.TestHaptics")
        .build();
    application.register(gio::Cancellable::NONE).unwrap();
    let mut app = App::for_desktop(&application);
    Rc::get_mut(&mut app).unwrap().desktop_mode = false;
    let requests = Rc::new(RefCell::new(Vec::new()));
    let writes = requests.clone();
    app.local_action.replace(Some(Rc::new(move |action| {
        if let Action::Haptics { request } = action {
            writes.borrow_mut().push(request);
        }
        Box::pin(async move { Ok(serde_json::Value::Null) })
    })));
    let mut state = test_snapshot::fixture();
    app.receive_snapshot(&state);
    app.open_page("network");
    settle();
    let visible = || app.haptics_item.upgrade().unwrap().is_visible();
    assert!(!visible());
    let feature = |kind: &str| Feature {
        kind: kind.into(),
        label: "Untranslated vendor prose".into(),
        max: 100,
        ..Default::default()
    };
    state.haptics.devices.push(Device {
        id: "test".into(),
        name: "Fixture".into(),
        inputs: vec![feature("Pressure")],
        outputs: vec![feature("Vibrate")],
        ..Default::default()
    });
    state
        .haptics
        .groups
        .insert("Group 1".into(), Group::default());
    state.haptics.pads.push(Gamepad {
        input: 4,
        name: "Fixture pad".into(),
        rumble: true,
    });
    app.receive_snapshot(&state);
    app.open_page("haptics");
    settle();
    assert!(visible());
    let stack = app.stack.borrow().clone().unwrap();
    assert_eq!(stack.visible_child_name().as_deref(), Some("haptics"));
    let root = stack.visible_child().unwrap();
    let get = |name: &str| find(&root, &|w| w.widget_name() == name).unwrap();
    assert!(
        find(&root, &|w| w.downcast_ref::<gtk::Label>().is_some_and(
            |l| l.text().contains("Untranslated vendor prose")
        ))
        .is_none()
    );
    if let Ok(expected) = std::env::var("TEST_STOP_ALL") {
        let stop = get("haptics-stop").downcast::<gtk::Button>().unwrap();
        assert_eq!(stop.label().as_deref(), Some(expected.as_str()));
    }
    let server = get("haptics-server").downcast::<gtk::Switch>().unwrap();
    assert!(!server.is_active());
    assert!(
        requests
            .borrow()
            .iter()
            .all(|op| matches!(op, Command::Inputs {}))
    );
    server.set_active(true);
    get("haptics-stop")
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    settle();
    assert!(
        requests
            .borrow()
            .contains(&Command::Server { enabled: true })
    );
    assert!(requests.borrow().contains(&Command::Stop { target: None }));
    state.haptics = Default::default();
    app.receive_snapshot(&state);
    settle();
    assert!(!visible());
    assert_ne!(stack.visible_child_name().as_deref(), Some("haptics"));
}

#[test]
#[ignore = "requires a private GTK display"]
fn settings_browser_consent() {
    use settings_core::haptics::{Command, Device, Feature};
    gettextrs::setlocale(gettextrs::LocaleCategory::LcAll, "");
    if let Some(dir) = std::env::var_os("TEST_LOCALEDIR") {
        for domain in ["uflinux-settings", "uflinux-haptics"] {
            gettextrs::bindtextdomain(domain, std::path::Path::new(&dir)).unwrap();
            gettextrs::bind_textdomain_codeset(domain, "UTF-8").unwrap();
        }
    }
    let application = gtk::Application::builder()
        .application_id("org.uflinux.TestBrowserConsent")
        .build();
    application.register(gio::Cancellable::NONE).unwrap();
    let app = App::for_desktop(&application);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let writes = actions.clone();
    app.local_action.replace(Some(Rc::new(move |action| {
        if let Action::Haptics { request } = action {
            writes.borrow_mut().push(request);
        }
        Box::pin(async move { Ok(serde_json::Value::Null) })
    })));
    let mut snapshot = test_snapshot::fixture();
    let bt = &mut snapshot.bluetooth.devices[0];
    bt.name = "LVS-B12".into();
    bt.controls.clear();
    let device = Device {
        id: "test".into(),
        name: "Lovense Solace Pro".into(),
        path: bt.path.clone(),
        battery: Some(70),
        outputs: vec![
            Feature {
                kind: "Oscillate".into(),
                max: 20,
                ..Default::default()
            },
            Feature {
                kind: "HwPositionWithDuration".into(),
                max: 100,
                duration: Some((1, 1000)),
                ..Default::default()
            },
        ],
        inputs: vec![Feature {
            kind: "Battery".into(),
            max: 100,
            ..Default::default()
        }],
        ..Default::default()
    };
    snapshot.haptics.devices.push(device);
    snapshot.haptics.server = true;
    app.receive_snapshot(&snapshot);
    assert!(app.haptics_prompt.borrow().is_none());
    snapshot.haptics.client = Some("https://example.test · Web client".into());
    snapshot.haptics.token = 7;
    app.receive_snapshot(&snapshot);
    settle();
    let prompt = || app.haptics_prompt.borrow().as_ref().unwrap().1.clone();
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 8);
    crate::pages::haptics::detail(
        &app,
        &panel,
        &snapshot.haptics.devices[0].path,
        Surface::Quick,
    );
    let preview = gtk::ApplicationWindow::builder()
        .application(&application)
        .default_width(408)
        .child(&panel)
        .build();
    preview.present();
    settle();
    let meter = find(panel.upcast_ref(), &|widget| {
        widget.widget_name() == "haptics-charge"
    })
    .and_downcast::<gtk::ProgressBar>()
    .unwrap();
    assert_eq!(meter.fraction(), 0.7);
    let theme = gtk::IconTheme::for_display(&panel.display());
    for name in [
        "stroke",
        "position",
        "rotation",
        "vibration",
        "battery",
        "pulse",
        "server",
        "group",
    ] {
        let icon = format!("uflinux-haptic-{name}-symbolic");
        assert!(theme.has_icon(&icon));
        if matches!(name, "stroke" | "position" | "battery") {
            assert!(
                find(panel.upcast_ref(), &|widget| widget
                    .downcast_ref::<gtk::Image>()
                    .is_some_and(
                        |image| image.icon_name().as_deref() == Some(icon.as_str())
                    ))
                .is_some()
            );
        }
    }
    preview.destroy();
    let first = prompt();
    app.receive_snapshot(&snapshot);
    assert_eq!(first, prompt());
    let allow = find(first.upcast_ref(), &|widget| {
        widget.widget_name() == "haptics-allow"
    })
    .and_downcast::<gtk::Button>()
    .unwrap();
    assert!(!allow.has_focus());
    assert!(actions.borrow().is_empty());
    allow.emit_clicked();
    settle();
    assert_eq!(
        &*actions.borrow(),
        &[Command::Approve {
            token: 7,
            allow: true
        }]
    );
    snapshot.haptics.approved = true;
    app.receive_snapshot(&snapshot);
    assert!(app.haptics_prompt.borrow().is_none());
    snapshot.haptics.approved = false;
    snapshot.haptics.token = 8;
    app.receive_snapshot(&snapshot);
    settle();
    let second = prompt();
    assert_ne!(first, second);
    let deny = find(second.upcast_ref(), &|widget| {
        widget.widget_name() == "haptics-deny"
    })
    .and_downcast::<gtk::Button>()
    .unwrap();
    deny.emit_clicked();
    settle();
    assert_eq!(
        actions.borrow().last(),
        Some(&Command::Approve {
            token: 8,
            allow: false
        })
    );
    snapshot.haptics.client = None;
    app.receive_snapshot(&snapshot);
    assert!(app.haptics_prompt.borrow().is_none());
}

/// Exercise the real widgets on a private display without modifying live hardware.
#[test]
#[ignore = "requires a private GTK display and UFLINUX_SETTINGS_SCREENSHOTS"]
fn compositor_gallery() {
    adw::init().unwrap();
    let application = gtk::Application::builder()
        .application_id("org.uflinux.TestGallery")
        .build();
    application.register(gio::Cancellable::NONE).unwrap();
    let mut app = App::for_desktop(&application);
    Rc::get_mut(&mut app).unwrap().desktop_mode = false;
    app.local_action.replace(Some(Rc::new(|_| {
        Box::pin(async { Ok(serde_json::Value::Null) })
    })));
    let css = gtk::CssProvider::new();
    css.load_from_string(concat!(
        include_str!("../../shared/setup.css"),
        include_str!("settings.css")
    ));
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().unwrap(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let mut state = test_snapshot::fixture();
    use settings_core::pointing::{Control, Device, Kind, ProfileSettings};
    state.pointing.devices = Some(
        ["Studio mouse", "Travel mouse"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| Device {
                name: name.into(),
                kind: Kind::Mouse,
                connection_id: Some(format!("connection-{index}")),
                profile_id: Some(format!("a{index}")),
                controls: vec![
                    Control::AccelProfile,
                    Control::AccelSpeed,
                    Control::ScrollFactor,
                    Control::NaturalScroll,
                    Control::LeftHanded,
                    Control::MiddleEmulation,
                ],
            })
            .collect(),
    );
    state.pointing.mice.insert(
        "a1".into(),
        ProfileSettings {
            accel_speed: Some(-0.3),
            ..Default::default()
        },
    );
    state.displays.available = true;
    state.appearance.desktop.reduced_motion = 2;
    state.rdp.installed = true;
    state.rdp.moonlight.installed = true;
    state.appearance.desktop.dynamic = true;
    state
        .appearance
        .desktop
        .window_rules
        .push(settings_core::desktop::WindowRule {
            app: "org.gnome.TextEditor".into(),
            placement: 1,
            workspace: 2,
            ..Default::default()
        });
    let mode = Mode {
        width: 2560,
        height: 1440,
        refresh: 144_000,
        preferred: true,
    };
    state.displays.outputs = vec![Output {
        name: "DP-1".into(),
        model: "Studio Display".into(),
        enabled: true,
        scale: 1.25,
        adaptive_sync: true,
        adaptive_sync_control: true,
        hdr_control: true,
        six_bpc_control: true,
        current: Some(mode.clone()),
        modes: vec![mode],
        ..Default::default()
    }];
    app.create_full("displays");
    let window = app.parent().unwrap();
    let directory =
        std::path::PathBuf::from(std::env::var_os("UFLINUX_SETTINGS_SCREENSHOTS").unwrap());
    std::fs::create_dir_all(&directory).unwrap();
    for (scheme, style) in [
        (theme::DARK, adw::ColorScheme::ForceDark),
        (theme::LIGHT, adw::ColorScheme::ForceLight),
    ] {
        state.appearance.color_scheme = scheme.into();
        app.receive_snapshot(&state);
        adw::StyleManager::default().set_color_scheme(style);
        for page in [
            "displays",
            "desktop",
            "tiling",
            "pointing-devices",
            "screen-capture",
            "remote-desktop",
        ] {
            window.set_default_size(1100, 900);
            app.open_page(page);
            settle();
            let root = app
                .stack
                .borrow()
                .as_ref()
                .unwrap()
                .visible_child()
                .unwrap();
            let scroll = root
                .ancestor(gtk::ScrolledWindow::static_type())
                .or_else(|| find(&root, &|w| w.is::<gtk::ScrolledWindow>()))
                .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok());
            let save = |suffix: &str| {
                settle();
                let paintable = gtk::WidgetPaintable::new(Some(&window));
                let snap = gtk::Snapshot::new();
                paintable.snapshot(&snap, window.width() as f64, window.height() as f64);
                let node = snap.to_node().unwrap();
                let texture = window.renderer().unwrap().render_texture(&node, None);
                texture
                    .save_to_png(directory.join(format!("{scheme}-{page}{suffix}.png")))
                    .unwrap();
            };
            if page == "pointing-devices" {
                let picker = find(&root, &|widget| widget.widget_name() == "connected-mice")
                    .and_downcast::<gtk::FlowBox>()
                    .unwrap();
                picker.select_child(&picker.child_at_index(1).unwrap());
            }
            save("");
            if let Some(scroll) = scroll {
                let adj = scroll.vadjustment();
                if adj.upper() > adj.page_size() + 10. {
                    if page == "desktop" {
                        adj.set_value((adj.upper() - adj.page_size()) / 2.);
                        save("-motion");
                    }
                    adj.set_value(adj.upper() - adj.page_size());
                    save("-more");
                    if page == "displays" {
                        for (title, suffix) in [
                            ("High dynamic range (HDR)", "-hdr"),
                            ("6-bit color (SDR only)", "-six-bit"),
                        ] {
                            let toggle = find(&root, &|widget| {
                                widget
                                    .downcast_ref::<adw::SwitchRow>()
                                    .is_some_and(|row| row.title() == title)
                            })
                            .and_downcast::<adw::SwitchRow>()
                            .unwrap();
                            toggle.set_active(true);
                            settle();
                            adj.set_value(adj.upper() - adj.page_size());
                            save(suffix);
                            toggle.set_active(false);
                        }
                    }
                    if page == "desktop" {
                        let add = find(&root, &|w| {
                            w.downcast_ref::<gtk::Button>()
                                .is_some_and(|b| b.label().as_deref() == Some("New Rule"))
                        })
                        .unwrap();
                        add.downcast::<gtk::Button>().unwrap().emit_clicked();
                        save("-rule");
                        let dialog =
                            find(window.upcast_ref(), &|w| w.is::<adw::AlertDialog>()).unwrap();
                        dialog.downcast::<adw::AlertDialog>().unwrap().close();
                        settle();
                        let label = find(&root, &|w| w.is::<adw::ShortcutLabel>()).unwrap();
                        let row = label.ancestor(adw::ActionRow::static_type()).unwrap();
                        row.downcast::<adw::ActionRow>().unwrap().activate();
                        save("-shortcut");
                        if let Some(dialog) =
                            find(window.upcast_ref(), &|w| w.is::<adw::AlertDialog>())
                        {
                            dialog.downcast::<adw::AlertDialog>().unwrap().close();
                        }
                        settle();
                    }
                    adj.set_value(0.);
                }
            }
        }
    }
}

#[test]
fn gpu_menu_symbols_are_bundled_without_a_system_icon_theme() {
    use crate::menu_icons::{choice, hardware};
    use settings_core::graphics::{Kind, Preference};
    let bytes = glib::Bytes::from_static(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/quick-icons.gresource"
    )));
    let resource = gio::Resource::from_data(&bytes).unwrap();
    for (group, name) in [
        ("actions", choice(&[], &Preference::Automatic)),
        ("status", choice(&[], &Preference::PowerSaving)),
        ("status", choice(&[], &Preference::HighPerformance)),
        ("actions", hardware(Kind::Integrated)),
        ("actions", hardware(Kind::Discrete)),
    ] {
        let path = format!("/org/uflinux/Quick/icons/scalable/{group}/{name}.svg");
        assert!(
            resource
                .lookup_data(&path, gio::ResourceLookupFlags::NONE)
                .is_ok(),
            "Missing bundled symbol {name}"
        );
    }
}

#[test]
#[ignore = "requires a private GTK display"]
fn theme_gallery() {
    use adw::prelude::{AdwApplicationWindowExt, AdwDialogExt};
    adw::init().unwrap();
    let application = gtk::Application::builder()
        .application_id("org.uflinux.TestThemes")
        .build();
    application.register(gio::Cancellable::NONE).unwrap();
    let mut app = App::for_desktop(&application);
    Rc::get_mut(&mut app).unwrap().desktop_mode = false;
    let selected = Rc::new(Cell::new(0));
    let writes = selected.clone();
    app.local_action.replace(Some(Rc::new(move |action| {
        if let Action::SetTheme { theme } = action {
            writes.set(theme.choice.preset);
        }
        Box::pin(async move { Ok(serde_json::Value::Null) })
    })));
    let mut state = test_snapshot::fixture();
    state.glass_available = true;
    app.receive_snapshot(&state);
    app.open_page("appearance");
    settle();
    let window = app
        .parent()
        .unwrap()
        .downcast::<adw::ApplicationWindow>()
        .unwrap();
    let root = window.upcast_ref::<gtk::Widget>();
    let nord = find(root, &|w| w.tooltip_text().as_deref() == Some("Nord"))
        .and_downcast::<gtk::ToggleButton>()
        .unwrap();
    nord.emit_clicked();
    settle();
    assert_eq!(selected.get(), 1);
    let provider = gtk::CssProvider::new();
    let errors = Rc::new(RefCell::new(Vec::new()));
    let issues = errors.clone();
    provider.connect_parsing_error(move |_, _, e| {
        if e.is::<gtk::CssParserError>() {
            issues.borrow_mut().push(e.to_string());
        }
    });
    let effect = find(root, &|w| {
        w.downcast_ref::<adw::SwitchRow>()
            .is_some_and(|r| r.title() == "Blur and transparency")
    })
    .and_downcast::<adw::SwitchRow>()
    .unwrap();
    for dark in [true, false] {
        state.appearance.color_scheme = if dark { theme::DARK } else { theme::LIGHT }.into();
        for id in (0..theme::NAMES.len() as u8).rev() {
            state.theme.choice.preset = id;
            state.theme.choice.blur = id != 0 && id < 8;
            provider.load_from_string(&state.theme.choice.gtk_css(dark, true, true));
            app.receive_snapshot(&state);
            assert_eq!(nord.is_active(), id == 1);
            assert_eq!(effect.is_sensitive(), id < 8);
            assert_eq!(effect.is_active(), id != 0);
        }
    }
    assert!(errors.borrow().is_empty(), "{:?}", errors.borrow());
    let duplicate = find(root, &|w| {
        w.downcast_ref::<gtk::Button>()
            .is_some_and(|b| b.label().as_deref() == Some("Create theme"))
    })
    .and_downcast::<gtk::Button>()
    .unwrap();
    duplicate.emit_clicked();
    settle();
    let dialog = window.visible_dialog().unwrap();
    assert_eq!(dialog.title(), "Custom theme");
    let level = find(dialog.upcast_ref(), &|w| {
        w.downcast_ref::<adw::SpinRow>()
            .is_some_and(|row| row.title() == "Sidebar transparency (%)")
    })
    .and_downcast::<adw::SpinRow>()
    .unwrap();
    assert_eq!(level.value(), 20.);
    level.set_value(45.);
    assert_eq!(level.value(), 45.);
    find(dialog.upcast_ref(), &|w| {
        w.downcast_ref::<gtk::Button>()
            .is_some_and(|b| b.label().as_deref() == Some("Reset transparency levels"))
    })
    .and_downcast::<gtk::Button>()
    .unwrap()
    .emit_clicked();
    assert_eq!(level.value(), 20.);
    dialog.close();
    settle();
    app.open_page("users");
    settle();
    find(root, &|w| w.widget_name() == "page-tabs")
        .and_downcast::<adw::ViewStack>()
        .unwrap()
        .set_visible_child_name("Manage");
    settle();
    let login = find(root, &|w| {
        w.downcast_ref::<adw::ActionRow>()
            .is_some_and(|row| row.title() == "Sign-in theme")
    })
    .and_downcast::<adw::ActionRow>()
    .unwrap();
    adw::prelude::ActionRowExt::activate(&login);
    settle();
    assert_eq!(window.visible_dialog().unwrap().title(), "Sign-in theme");
}

#[test]
#[ignore = "requires a private GTK display"]
fn enable_display_with_only_one_advertised_mode() {
    adw::init().unwrap();
    let application = gtk::Application::builder()
        .application_id("org.uflinux.TestReviewDisplay")
        .build();
    application.register(gio::Cancellable::NONE).unwrap();
    let mut app = App::for_desktop(&application);
    Rc::get_mut(&mut app).unwrap().desktop_mode = false;
    let writes = Rc::new(RefCell::new(None));
    let requests = writes.clone();
    app.local_action.replace(Some(Rc::new(move |action| {
        if let Action::ApplyDisplays { outputs, .. } = action {
            requests.replace(Some(outputs));
        }
        Box::pin(async move { Ok(serde_json::Value::Null) })
    })));
    let mut snapshot = test_snapshot::fixture();
    snapshot.displays.available = true;
    let mode = Mode {
        width: 1920,
        height: 1080,
        refresh: 60000,
        preferred: true,
    };
    snapshot.displays.outputs = ["DP-1", "HDMI-1"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| Output {
            name: name.into(),
            scale: 1.,
            enabled: i == 1,
            x: if i == 0 { 1920 } else { 0 },
            current: (i == 1).then(|| mode.clone()),
            modes: vec![mode.clone()],
            mode_scales: vec![settings_core::ModeScales {
                fixed: vec![1.],
                variable: vec![],
            }],
            ..Default::default()
        })
        .collect();
    app.receive_snapshot(&snapshot);
    app.open_page("displays");
    settle();
    let root = app.full.borrow().clone().unwrap().upcast::<gtk::Widget>();
    let stack = check_switcher(&root, &["DP-1", "HDMI-1"]).stack().unwrap();
    stack.set_visible_child_name("DP-1");
    settle();
    let tab = stack.child_by_name("DP-1").unwrap();
    let enabled = find(&tab, &|w| w.is::<gtk::CheckButton>())
        .and_downcast::<gtk::CheckButton>()
        .unwrap();
    assert!(!enabled.is_active());
    let selected = find(&tab, &|w| {
        w.downcast_ref::<adw::ComboRow>()
            .is_some_and(|r| r.title() == "Resolution and refresh rate")
    })
    .and_downcast::<adw::ComboRow>()
    .unwrap();
    assert_eq!(selected.selected(), 0);
    enabled.set_active(true);
    settle();
    let apply = find(&root, &|w| {
        w.downcast_ref::<gtk::Button>()
            .is_some_and(|b| b.label().as_deref() == Some("Apply display settings"))
    })
    .and_downcast::<gtk::Button>()
    .expect("apply button");
    apply.emit_clicked();
    settle();
    let writes = writes.borrow();
    let configs = writes.as_ref().expect("display request");
    assert!(configs[0].enabled);
    assert!(configs[0].mode.as_ref() == Some(&mode));
    assert!(settings_core::validate::displays(configs, &snapshot.displays.outputs).is_ok());
}
