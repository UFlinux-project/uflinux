mod bluetooth_rules;
mod fonts;
mod haptics;
mod pointing;
mod power_limits;
mod themes;
mod tiling;
use crate::{
    DesktopEvent, HotkeyFeedback, audio, bluetooth, capture, devices, display, network, nvidia,
    printing, rdp, vpn,
};
use futures_util::future::join3;
use gio::prelude::*;
use glib::variant::ToVariant;
use settings_core::{bus, *};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct Pending {
    id: u64,
    previous: Vec<OutputConfig>,
    caller: String,
}

fn brightness_connector<'a>(displays: &'a Displays, device: &Brightness) -> Option<&'a str> {
    if device.ddc {
        return displays
            .monitors
            .iter()
            .find(|monitor| monitor.id == device.id)?
            .connector
            .as_deref();
    }

    let mut internal = displays.outputs.iter().filter(|output| {
        output.enabled
            && ["eDP-", "LVDS-", "DSI-"]
                .iter()
                .any(|prefix| output.name.starts_with(prefix))
    });
    let first = internal.next()?;
    internal.next().is_none().then_some(first.name.as_str())
}

#[test]
fn brightness_feedback_identifies_only_known_connectors() {
    let output = |name: &str| Output {
        name: name.into(),
        enabled: true,
        ..Default::default()
    };
    let mut displays = Displays {
        outputs: vec![output("DP-1"), output("eDP-1")],
        monitors: vec![MonitorInfo {
            id: "studio".into(),
            connector: Some("DP-1".into()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let backlight = Brightness::default();
    let external = Brightness {
        id: "studio".into(),
        ddc: true,
        ..Default::default()
    };
    assert_eq!(brightness_connector(&displays, &external), Some("DP-1"));
    assert_eq!(brightness_connector(&displays, &backlight), Some("eDP-1"));
    displays.outputs.push(output("DSI-1"));
    assert_eq!(brightness_connector(&displays, &backlight), None);
    displays.outputs[1].enabled = false;
    assert_eq!(brightness_connector(&displays, &backlight), Some("DSI-1"));
    displays.monitors[0].connector = None;
    assert_eq!(brightness_connector(&displays, &external), None);
}
struct Applying<'a>(&'a Cell<bool>);
impl Drop for Applying<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
struct App {
    bus: gio::DBusConnection,
    system: gio::DBusConnection,
    view: RefCell<Snapshot>,
    local_change: Option<Change>,
    desktop_event: Option<Box<dyn Fn(DesktopEvent)>>,
    lock_marker: PathBuf,
    /// Invalidates feedback from operations that were in flight when the screen locked.
    lock_generation: Cell<u64>,
    network: RefCell<Option<Rc<network::Client>>>,
    bluetooth: RefCell<Option<Rc<bluetooth::Client>>>,
    haptics: RefCell<Option<haptics::Worker>>,
    vpn: RefCell<Option<Rc<vpn::Client>>>,
    audio: RefCell<Option<Rc<audio::Client>>>,
    rules: bluetooth_rules::Rules,
    audio_retry: Cell<bool>,
    display: RefCell<Option<display::Client>>,
    pending: RefCell<Option<Pending>>,
    display_journal: PathBuf,
    reverting: Cell<bool>,
    applying: Cell<bool>,
    publishing: Cell<bool>,
    last_signal: RefCell<String>,
    refreshing: RefCell<std::collections::HashSet<String>>,
    restored: Cell<bool>,
    brightness_pending: Cell<bool>,
    /// Relative adjustments use the target published by the preceding write.
    brightness_changes: futures_util::lock::Mutex<()>,
    ddc_requested: Cell<bool>,
    ddc_pending: Cell<bool>,
    ddc_busy: Cell<bool>,
    ddc_dirty: Cell<bool>,
    /// Run one theme writer at a time.
    theme_sync: Cell<bool>,
    theme_dirty: Cell<bool>,
    theme_lock: futures_util::lock::Mutex<()>,
    /// A clock poll is already in flight; the next one waits for it.
    clock_pending: Cell<bool>,
    last_clock_read: Cell<Option<Instant>>,
    details_started: Cell<bool>,
    moonlight_change: Cell<bool>,
    moonlight_generation: Cell<u64>,
    /// A power read is in flight; events during it are retried once.
    power_pending: Cell<bool>,
    /// A power event arrived while a read was in flight.
    power_dirty: Cell<bool>,
    power_limits_lock: futures_util::lock::Mutex<()>,
    power_limits_epoch: Cell<u64>,
    power_limits_reads: Cell<u64>,
    /// A boot-entry read is in flight; the boot partition may have to be mounted.
    boot_pending: Cell<bool>,
    /// A boot event arrived while a read was in flight.
    boot_dirty: Cell<bool>,
}
type Change = Box<dyn Fn(&Snapshot)>;

/// Session state and registration owned by the desktop's main context.
pub struct Session {
    app: Rc<App>,
    registration: Option<gio::RegistrationId>,
    _power_monitors: Vec<gio::FileMonitor>,
    _devices: Option<devices::Monitor>,
    pointing_watch: glib::JoinHandle<()>,
    _theme: Option<gio::Settings>,
    _contrast: Option<gio::Settings>,
    _app_monitors: Vec<gio::FileMonitor>,
    _subscriptions: [gio::SignalSubscription; 2],
}

impl Session {
    pub fn forward_bluetooth(&self, key: &str, app: &str, title: &str, body: &str) {
        if let Some(client) = self.app.bluetooth.borrow().as_ref() {
            client.forward(key, app, title, body);
        }
    }

    pub async fn start(
        connection: gio::DBusConnection,
        local_change: Option<Change>,
        desktop_event: Option<Box<dyn Fn(DesktopEvent)>>,
    ) -> Result<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or(crate::mark("A user login session is required"))?;
        let runtime = PathBuf::from(runtime);
        let display_journal = runtime.join(format!(
            "uflinux-unconfirmed-display-{}.json",
            connection.guid()
        ));
        let pending = files::read_json::<Option<Pending>>(&display_journal);
        let system = gio::bus_get_future(gio::BusType::System)
            .await
            .map_err(|e| e.to_string())?;
        let theme = settings_core::theme::settings();
        let appearance = settings_core::theme::load_appearance(theme.as_ref());
        let screen_capture: ScreenCapture =
            files::read_json(&files::config_dir().join("screen-capture.json"));
        let screen_capture = capture::validate(&screen_capture)
            .map(|()| screen_capture)
            .unwrap_or_default();
        // The snapshot starts from defaults: About, clock, power and brightness are
        // probed off the main context below and published as soon as they arrive, so
        // acquiring the bus name never waits for a sysfs or /proc fan-out.
        let app = Rc::new(App {
            bus: connection.clone(),
            system,
            local_change,
            desktop_event,
            lock_marker: runtime.join("uflinux-locked"),
            lock_generation: Cell::new(0),
            view: RefCell::new(Snapshot {
                appearance,
                theme: theme::Preferences::load(),
                glass_available: theme::accelerated()
                    && std::env::var("UFLINUX_BACKGROUND_EFFECT").as_deref() == Ok("1"),
                hide_accounts: greeter::Policy::load().hide_accounts,
                window_tiling: tiling::load(),
                pointing: pointing::load(),
                screen_capture,
                localization: files::read_json(&files::config_dir().join("localization.json")),
                idle: files::read_json(&files::config_dir().join("idle.json")),
                ..Snapshot::default()
            }),
            network: RefCell::new(None),
            bluetooth: RefCell::new(None),
            haptics: RefCell::new(None),
            vpn: RefCell::new(None),
            audio: RefCell::new(None),
            rules: Default::default(),
            audio_retry: Cell::new(false),
            display: RefCell::new(None),
            pending: RefCell::new(pending),
            display_journal,
            reverting: Cell::new(false),
            applying: Cell::new(false),
            publishing: Cell::new(false),
            last_signal: RefCell::default(),
            refreshing: RefCell::default(),
            restored: Cell::new(false),
            brightness_pending: Cell::new(false),
            brightness_changes: futures_util::lock::Mutex::new(()),
            ddc_requested: Cell::new(false),
            ddc_pending: Cell::new(false),
            ddc_busy: Cell::new(false),
            ddc_dirty: Cell::new(false),
            theme_sync: Cell::new(false),
            theme_dirty: Cell::new(false),
            theme_lock: Default::default(),
            clock_pending: Cell::new(false),
            last_clock_read: Cell::new(None),
            details_started: Cell::new(false),
            moonlight_change: Cell::new(false),
            moonlight_generation: Cell::new(0),
            power_pending: Cell::new(false),
            power_dirty: Cell::new(false),
            power_limits_lock: Default::default(),
            power_limits_epoch: Cell::new(0),
            power_limits_reads: Cell::new(0),
            boot_pending: Cell::new(false),
            boot_dirty: Cell::new(false),
        });
        app.view.borrow_mut().displays.renderer = std::env::var("UFLINUX_RENDERER")
            .unwrap_or_else(|_| "User-selected / compositor default".into());
        let info = gio::DBusNodeInfo::for_xml(bus::SESSION_XML)
            .map_err(|e| e.to_string())?
            .interfaces()[0]
            .clone();
        let weak = Rc::downgrade(&app);
        let registration = connection
            .register_object(SESSION_PATH, &info)
            .method_call(
                move |connection, sender, _, _, method, parameters, invocation| {
                    if matches!(method, "GetAIState" | "ReloadAI") {
                        let config = ai::Config::load();
                        let can_search = config.active().is_some_and(ai::Profile::searchable);
                        let state = match config.state() {
                            ai::State::Ready => "ready",
                            ai::State::Disabled => "disabled",
                            ai::State::Unconfigured => "unconfigured",
                        };
                        if method == "ReloadAI" {
                            let _ = connection.emit_signal(
                                None,
                                SESSION_PATH,
                                SESSION_NAME,
                                "AIChanged",
                                Some(&(state, can_search).to_variant()),
                            );
                            invocation.return_value(None);
                        } else {
                            invocation.return_value(Some(&(state, can_search).to_variant()));
                        }
                        return;
                    }
                    let Some(app) = weak.upgrade() else {
                        return;
                    };
                    if matches!(method, "GetState" | "GetCachedState") {
                        if method == "GetState" {
                            app.start_details();
                            app.poll_clock();
                        }
                        invocation.return_value(Some(
                            &(serde_json::to_string(&*app.view.borrow()).unwrap_or_default(),)
                                .to_variant(),
                        ));
                        return;
                    }
                    if !matches!(method, "Execute" | "ExecuteHotkey") {
                        invocation.return_dbus_error(
                            "org.freedesktop.DBus.Error.UnknownMethod",
                            "Unknown operation",
                        );
                        return;
                    }
                    let Some((request,)) = parameters.get::<(String,)>() else {
                        invocation.return_dbus_error(
                            "org.uflinux.Settings.Error.Invalid",
                            crate::mark("Invalid request"),
                        );
                        return;
                    };
                    if request.len() > MAX_REQUEST {
                        invocation.return_dbus_error(
                            "org.uflinux.Settings.Error.Invalid",
                            "Request too large",
                        );
                        return;
                    }
                    let Ok(action) = serde_json::from_str::<Action>(&request) else {
                        invocation.return_dbus_error(
                            "org.uflinux.Settings.Error.Invalid",
                            crate::mark("Unknown typed operation"),
                        );
                        return;
                    };
                    let hotkey = method == "ExecuteHotkey";
                    if hotkey
                        && !matches!(
                            action,
                            Action::AdjustVolume { .. }
                                | Action::ToggleMute { .. }
                                | Action::AdjustBrightness { .. }
                        )
                    {
                        invocation.return_dbus_error(
                            "org.uflinux.Settings.Error.Invalid",
                            crate::mark("Unknown typed operation"),
                        );
                        return;
                    }
                    let feedback =
                        (hotkey && app.desktop_event.is_some() && !app.lock_marker.exists())
                            .then(|| app.lock_generation.get());
                    let sender = sender.unwrap_or_default().to_string();
                    glib::MainContext::default().spawn_local(async move {
                        let result = app.perform(action, &sender, feedback).await;
                        match result {
                            Ok(value) => {
                                invocation.return_value(Some(&(value.to_string(),).to_variant()))
                            }
                            Err(error) => invocation
                                .return_dbus_error("org.uflinux.Settings.Error.Failed", &error),
                        }
                    });
                },
            )
            .build()
            .map_err(|e| e.to_string())?;
        if let Err(error) = bus::request_name(&connection, SESSION_NAME) {
            let _ = connection.unregister_object(registration);
            return Err(error);
        }
        let weak = Rc::downgrade(&app);
        let owner_subscription = connection.subscribe_to_signal(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameOwnerChanged"),
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |gio::DBusSignalRef {
                      parameters: params, ..
                  }| {
                if let Some((name, _, new)) = params.get::<(String, String, String)>() {
                    if new.is_empty() {
                        if let Some(app) = weak.upgrade() {
                            let revert = app
                                .pending
                                .borrow()
                                .as_ref()
                                .is_some_and(|p| p.caller == name);
                            if revert {
                                let task = app.clone();
                                glib::MainContext::default().spawn_local(async move {
                                    let _ = task.revert().await;
                                });
                            }
                        }
                    }
                }
            },
        );
        app.start_audio();
        {
            let app = app.clone();
            glib::MainContext::default().spawn_local(async move {
                let weak = Rc::downgrade(&app);
                let network_client = network::Client::new(
                    &app.system,
                    Rc::new(move |network| {
                        if let Some(app) = weak.upgrade() {
                            app.view.borrow_mut().network = network;
                            app.publish();
                        }
                    }),
                );
                let weak = Rc::downgrade(&app);
                let bluetooth_client = bluetooth::Client::new(
                    &app.system,
                    &app.bus,
                    Rc::new(move |bluetooth| {
                        if let Some(app) = weak.upgrade() {
                            if app.view.borrow().bluetooth == bluetooth {
                                return;
                            }
                            app.bluetooth_changed(bluetooth);
                            app.publish();
                        }
                    }),
                );
                let weak = Rc::downgrade(&app);
                let vpn_client = vpn::Client::new(
                    &app.system,
                    Rc::new(move |vpn| {
                        if let Some(app) = weak.upgrade() {
                            app.view.borrow_mut().vpn = vpn;
                            app.publish();
                        }
                    }),
                );
                // Each client only registers itself with the system bus, so the three
                // round trips overlap instead of queueing behind each other.
                let (network, bluetooth, vpn) =
                    join3(network_client, bluetooth_client, vpn_client).await;
                match network {
                    Ok(client) => {
                        app.network.replace(Some(client));
                    }
                    Err(error) => eprintln!("uflinux desktop settings: {error}"),
                }
                if let Ok(client) = bluetooth {
                    app.bluetooth.replace(Some(client));
                }
                if let Ok(client) = vpn {
                    app.vpn.replace(Some(client));
                }
            });
        }
        // Built-in brightness and the clock feed the panel. Defer About
        // and DDC probes until a client requests those details.
        {
            let app = app.clone();
            glib::MainContext::default().spawn_local(async move {
                let (brightness, datetime) = futures_util::future::join(
                    gio::spawn_blocking(backlights),
                    clock::status_async(&app.system),
                )
                .await;
                {
                    let mut view = app.view.borrow_mut();
                    let mut built_in = brightness.unwrap_or_else(|_| backlights());
                    built_in.extend(
                        view.displays
                            .brightness
                            .iter()
                            .filter(|value| value.ddc)
                            .cloned(),
                    );
                    view.displays.brightness = built_in;
                    view.datetime = datetime;
                }
                app.publish();
            });
        }
        let (send, receive) = async_channel::bounded(16);
        match display::Client::start(send) {
            Ok(client) => {
                app.display.replace(Some(client));
            }
            Err(error) => app.view.borrow_mut().error = Some(error),
        }
        let weak = Rc::downgrade(&app);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(event) = receive.recv().await {
                let Some(app) = weak.upgrade() else {
                    break;
                };
                match event {
                    display::Event::Outputs(outputs) => {
                        let topology = |values: &[Output]| {
                            values
                                .iter()
                                .map(|o| (o.name.clone(), o.identity(), o.modes.clone()))
                                .collect::<Vec<_>>()
                        };
                        let changed =
                            topology(&app.view.borrow().displays.outputs) != topology(&outputs);
                        {
                            let mut view = app.view.borrow_mut();
                            // Report the compositor's state, including hotplug and rollback.
                            let active = outputs.iter().any(|o| o.enabled && o.hdr);
                            view.displays.hdr_requested = active;
                            view.displays.hdr_status = if active {
                                "HDR active"
                            } else if outputs.iter().any(|o| o.hdr_control) {
                                "HDR available"
                            } else {
                                "HDR unavailable"
                            }
                            .into();
                            view.displays.outputs = outputs;
                            view.displays.available = true;
                        }
                        let initial = !app.restored.replace(true);
                        if changed || initial {
                            app.queue_brightness(true);
                            let task = app.clone();
                            glib::MainContext::default().spawn_local(async move {
                                if task.pending.borrow().is_some() {
                                    let _ = task.revert().await;
                                }
                                let _ = task.restore_displays().await;
                            });
                        }
                        app.publish();
                    }
                    display::Event::Unavailable(reason) => {
                        app.view.borrow_mut().displays.available = false;
                        app.view.borrow_mut().displays.hdr_requested = false;
                        app.view.borrow_mut().displays.hdr_status = reason;
                        app.publish();
                    }
                }
            }
        });
        let mut power_monitors = Vec::new();
        if let Ok(monitor) = gio::File::for_path(&app.lock_marker)
            .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        {
            let weak = Rc::downgrade(&app);
            monitor.connect_changed(move |_, _, _, event| {
                if event == gio::FileMonitorEvent::Created
                    && let Some(app) = weak.upgrade()
                {
                    app.end_haptics();
                    app.lock_generation
                        .set(app.lock_generation.get().wrapping_add(1));
                    if let Some(bt) = app.bluetooth.borrow().as_ref() {
                        bt.lock();
                    }
                    if let Some(event) = &app.desktop_event {
                        event(DesktopEvent::Locked);
                    }
                }
            });
            power_monitors.push(monitor);
        }
        for path in ["/run/tlp", "/etc/uflinux"] {
            if let Ok(monitor) = gio::File::for_path(path)
                .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            {
                // /run/tlp only ever moves a power profile; /etc/uflinux also holds
                // boot.conf, whose change means the next boot differs from this one.
                let boot = path == "/etc/uflinux";
                let weak = Rc::downgrade(&app);
                monitor.connect_changed(move |_, file, other, _| {
                    if let Some(app) = weak.upgrade() {
                        if [Some(file), other].into_iter().flatten().any(|f| {
                            f.basename().as_deref() == Some(Path::new("bluetooth-enabled"))
                        }) {
                            if let Some(bt) = app.bluetooth.borrow().as_ref() {
                                bt.refresh();
                            }
                            return;
                        }
                        app.refresh_power();
                        if boot {
                            app.refresh_boot();
                        }
                    }
                });
                power_monitors.push(monitor);
            }
        }
        let weak = Rc::downgrade(&app);
        let _device_monitor = devices::Monitor::new(move |event| {
            if let Some(app) = weak.upgrade() {
                if event.backlight || event.drm {
                    app.queue_brightness(event.drm);
                }
                if event.drm {
                    app.invalidate_power_limits();
                }
                if event.bluetooth
                    && let Some(bt) = app.bluetooth.borrow().as_ref()
                {
                    bt.refresh();
                }
                if event.power {
                    app.refresh_power();
                }
            }
        })
        .map_err(|error| eprintln!("uflinux-settingsd: {error}"))
        .ok();
        let weak = Rc::downgrade(&app);
        let resume_subscription = app.system.subscribe_to_signal(
            Some("org.freedesktop.login1"),
            Some("org.freedesktop.login1.Manager"),
            Some("PrepareForSleep"),
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |gio::DBusSignalRef {
                      parameters: params, ..
                  }| {
                if params.get::<(bool,)>() == Some((true,))
                    && let Some(app) = weak.upgrade()
                {
                    app.end_haptics();
                }
                if params.get::<(bool,)>() == Some((false,)) {
                    if let Some(app) = weak.upgrade() {
                        app.queue_brightness(true);
                        app.refresh_power();
                        app.invalidate_power_limits();
                        if let Some(bt) = app.bluetooth.borrow().as_ref() {
                            bt.refresh();
                        }
                        let task = app.clone();
                        glib::MainContext::default().spawn_local(async move {
                            let _ = task.restore_displays().await;
                        });
                    }
                }
            },
        );
        let initial = app.clone();
        glib::MainContext::default().spawn_local(async move {
            let appearance = initial.view.borrow().appearance.clone();
            if let Err(error) = fonts::sync(&appearance) {
                initial.view.borrow_mut().error = Some(error);
                initial.publish();
            }
            initial.compositor_preferences();
            // Desktop preferences must load even if a removable wallpaper is missing.
            if let Err(error) = write_desktop(&appearance.desktop) {
                initial.view.borrow_mut().error = Some(error);
                initial.publish();
            }
        });
        if let Some(theme) = &theme {
            let weak = Rc::downgrade(&app);
            if theme
                .settings_schema()
                .is_some_and(|s| s.has_key(fonts::SCALE))
            {
                let weak = weak.clone();
                theme.connect_changed(Some(fonts::SCALE), move |settings, _| {
                    if let Some(app) = weak.upgrade() {
                        let scale = settings.double(fonts::SCALE);
                        let mut view = app.view.borrow_mut();
                        if view.appearance.text_scale == scale {
                            return;
                        }
                        view.appearance.text_scale = scale;
                        if let Err(error) = fonts::sync(&view.appearance) {
                            view.error = Some(error);
                        }
                        drop(view);
                        app.publish();
                    }
                });
                app.view.borrow_mut().appearance.text_scale = theme.double(fonts::SCALE);
            }
            if theme
                .settings_schema()
                .is_some_and(|s| s.has_key("font-name"))
            {
                let weak = weak.clone();
                theme.connect_changed(Some("font-name"), move |_, _| {
                    if let Some(app) = weak.upgrade() {
                        let appearance = app.view.borrow().appearance.clone();
                        if let Err(error) = fonts::sync(&appearance) {
                            app.view.borrow_mut().error = Some(error);
                            app.publish();
                        }
                    }
                });
                let _ = theme.string("font-name");
            }
            theme.connect_changed(Some(settings_core::theme::KEY), move |settings, _| {
                if let Some(app) = weak.upgrade() {
                    app.view.borrow_mut().appearance.color_scheme =
                        settings_core::theme::effective(Some(settings)).into();
                    app.sync_theme(Some(settings));
                    app.publish();
                }
            });
            // Reading the key on this Settings instance enables change notifications.
            app.view.borrow_mut().appearance.color_scheme =
                settings_core::theme::effective(Some(theme)).into();
        }
        let contrast = app.watch_contrast();
        let monitors = app.watch_themes(theme.as_ref());
        app.sync_theme(theme.as_ref());
        app.refresh_power();
        app.publish();
        let weak = Rc::downgrade(&app);
        let pointing_watch = glib::spawn_future_local(pointing::watch(move |devices| {
            if let Some(app) = weak.upgrade() {
                let mut view = app.view.borrow_mut();
                if view.pointing.devices != devices {
                    view.pointing.devices = devices;
                    drop(view);
                    app.publish();
                }
            }
        }));
        Ok(Self {
            app,
            registration: Some(registration),
            _power_monitors: power_monitors,
            _devices: _device_monitor,
            pointing_watch,
            _theme: theme,
            _contrast: contrast,
            _app_monitors: monitors,
            _subscriptions: [owner_subscription, resume_subscription],
        })
    }

    pub fn refresh_clock(&self) {
        self.app.poll_clock();
    }

    pub async fn execute(&self, action: Action) -> Result<serde_json::Value> {
        let caller = self.app.bus.unique_name().unwrap_or_default();
        self.app.perform(action, caller.as_str(), None).await
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.pointing_watch.abort();
        if let Some(registration) = self.registration.take() {
            let _ = self.app.bus.unregister_object(registration);
        }
    }
}

pub fn run_headless() -> Result<()> {
    let context = glib::MainContext::default();
    let _session = context.block_on(async {
        let connection = gio::bus_get_future(gio::BusType::Session)
            .await
            .map_err(|error| error.to_string())?;
        Session::start(connection, None, None).await
    })?;
    let main_loop = glib::MainLoop::new(Some(&context), false);
    for signal in [libc::SIGTERM, libc::SIGINT] {
        let quit = main_loop.clone();
        glib_unix::unix_signal_add_local_once(signal, move || quit.quit());
    }
    main_loop.run();
    Ok(())
}
impl App {
    fn start_details(self: &Rc<Self>) {
        if self.details_started.replace(true) {
            return;
        }
        for page in [
            "about",
            "screen-capture",
            "remote-desktop",
            "printing",
            "nvidia",
        ] {
            let app = self.clone();
            glib::MainContext::default().spawn_local(async move {
                app.refresh_detail(page).await;
            });
        }
        self.queue_ddc();
        self.refresh_boot();
    }

    async fn refresh_detail(self: &Rc<Self>, page: &str) {
        if !self.refreshing.borrow_mut().insert(page.to_owned()) {
            return;
        }
        match page {
            "about" => {
                if let Ok(about) = gio::spawn_blocking(information).await {
                    self.view.borrow_mut().about = about;
                }
            }
            "screen-capture" => {
                let caps = capture::probe().await;
                self.view.borrow_mut().capture_capabilities = caps;
            }
            "remote-desktop" => {
                let generation = self.moonlight_generation.get();
                let state = rdp::query(&self.system).await;
                self.update_rdp(state, generation);
            }
            "printing" => self.refresh_printing().await,
            "nvidia" => self.refresh_nvidia().await,
            // Called with one of the four ids above; an unknown one must not
            // abort the daemon, which is built with panic = "abort".
            other => {
                eprintln!("uflinux-settingsd: no detail source for page {other}");
                self.refreshing.borrow_mut().remove(page);
                return;
            }
        }
        self.refreshing.borrow_mut().remove(page);
        self.publish();
    }

    fn update_rdp(&self, mut state: Rdp, generation: u64) {
        let mut view = self.view.borrow_mut();
        if self.moonlight_generation.get() != generation || view.rdp.moonlight.starting {
            state.moonlight = view.rdp.moonlight.clone();
        }
        view.rdp = state;
    }

    async fn set_moonlight(
        self: &Rc<Self>,
        operation: &RdpSystemAction,
        enabled: bool,
        current: &Rdp,
    ) -> Result<serde_json::Value> {
        if self.moonlight_change.replace(true) {
            return Err(crate::mark("A Moonlight service change is already in progress").into());
        }
        let changing = Applying(&self.moonlight_change);
        let generation = self.moonlight_generation.get().wrapping_add(1);
        self.moonlight_generation.set(generation);
        if enabled {
            let mut view = self.view.borrow_mut();
            view.rdp.moonlight.enabled = true;
            view.rdp.moonlight.starting = true;
            view.rdp.moonlight.error = None;
            drop(view);
            self.publish();
        }

        let result = rdp::system(&self.system, operation, current).await;
        if enabled && result.is_ok() {
            let app = self.clone();
            glib::MainContext::default().spawn_local(async move {
                app.poll_moonlight_startup(generation).await;
            });
        } else {
            let mut status = rdp::moonlight(&self.system).await;
            if let Err(error) = &result {
                status.error = Some(error.clone());
            }
            self.view.borrow_mut().rdp.moonlight = status;
            self.publish();
        }
        drop(changing);
        result
    }

    async fn poll_moonlight_startup(self: &Rc<Self>, generation: u64) {
        let probe = async {
            while self.moonlight_generation.get() == generation {
                let mut status = rdp::moonlight(&self.system).await;
                if self.moonlight_generation.get() != generation {
                    return;
                }
                let retry = status.installed
                    && !status.listening
                    && (status.enabled || status.error.is_some());
                if retry {
                    status.enabled = true;
                    status.starting = true;
                }
                self.view.borrow_mut().rdp.moonlight = status;
                if !retry {
                    return;
                }
                glib::timeout_future(Duration::from_secs(1)).await;
            }
        };
        let timeout = glib::timeout_future(Duration::from_secs(15));
        futures_util::pin_mut!(probe, timeout);
        let _ = futures_util::future::select(probe, timeout).await;
        if self.moonlight_generation.get() == generation {
            self.moonlight_generation.set(generation.wrapping_add(1));
            let mut view = self.view.borrow_mut();
            let status = &mut view.rdp.moonlight;
            status.starting = false;
            if status.enabled && !status.listening && status.error.is_none() {
                status.error = Some(crate::mark("Wolf did not become ready in time").into());
            }
            drop(view);
            self.publish();
        }
    }

    fn poll_clock(self: &Rc<Self>) {
        if self
            .last_clock_read
            .get()
            .is_some_and(|read| read.elapsed() < Duration::from_secs(15))
            || self.clock_pending.replace(true)
        {
            return;
        }
        let app = self.clone();
        glib::MainContext::default().spawn_local(async move {
            app.refresh_clock().await;
            app.last_clock_read.set(Some(Instant::now()));
            app.clock_pending.set(false);
        });
    }

    fn queue_brightness(self: &Rc<Self>, ddc: bool) {
        if ddc && self.ddc_requested.get() {
            self.queue_ddc();
        }
        if self.brightness_pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(120), move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            app.brightness_pending.set(false);
            let mut next = backlights();
            next.extend(
                app.view
                    .borrow()
                    .displays
                    .brightness
                    .iter()
                    .filter(|b| b.ddc)
                    .cloned(),
            );
            if next != app.view.borrow().displays.brightness {
                app.view.borrow_mut().displays.brightness = next;
                app.publish();
            }
        });
    }
    fn queue_ddc(self: &Rc<Self>) {
        self.ddc_requested.set(true);
        if self.ddc_busy.get() {
            self.ddc_dirty.set(true);
            return;
        }
        if self.ddc_pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(250), move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            app.ddc_pending.set(false);
            app.ddc_busy.set(true);
            glib::MainContext::default().spawn_local(async move {
                let result = app
                    .system(&SystemAction::Monitor {
                        monitor: MonitorRequest::Inventory {},
                    })
                    .await
                    .and_then(|value| {
                        serde_json::from_value::<MonitorInventory>(value)
                            .map_err(|_| crate::mark("Invalid monitor inventory").into())
                    });
                {
                    let mut view = app.view.borrow_mut();
                    view.displays.brightness.retain(|b| !b.ddc);
                    match result {
                        Ok(inventory) => {
                            view.displays.brightness.extend(inventory.brightness);
                            view.displays.monitors = inventory.monitors;
                            view.displays.brightness_status = inventory.status;
                        }
                        Err(error) => {
                            view.displays.monitors.clear();
                            view.displays.brightness_status = error;
                        }
                    }
                }
                app.ddc_busy.set(false);
                app.publish();
                if app.ddc_dirty.replace(false) {
                    app.queue_ddc();
                }
            });
        });
    }
    /// Re-reads the clock without blocking the main context on timedatectl or ConnMan.
    async fn refresh_clock(self: &Rc<Self>) {
        let next = clock::status_async(&self.system).await;
        let changed = {
            let view = self.view.borrow();
            let old = &view.datetime;
            old.timezone != next.timezone
                || old.time_sync_enabled != next.time_sync_enabled
                || old.sntp_running != next.sntp_running
                || old.synchronized != next.synchronized
                || old.timeservers != next.timeservers
        };
        self.view.borrow_mut().datetime = next;
        if changed {
            self.publish();
        }
    }
    /// Re-reads what the boot entries will do next restart. The system helper
    /// may have to mount the boot partition, so the read is both off the main
    /// context and allowed only one at a time.
    fn refresh_boot(self: &Rc<Self>) {
        // One policy write is a temporary file, a rename and a boot entry rewrite,
        // so a single change arrives as a burst. The read started by the first of
        // those events can still see the previous file, so the events raised while
        // it runs are kept for one more read instead of being dropped.
        if self.boot_pending.replace(true) {
            self.boot_dirty.set(true);
            return;
        }
        let app = self.clone();
        glib::MainContext::default().spawn_local(async move {
            loop {
                let state = match app.system(&SystemAction::BootStatus {}).await {
                    Ok(value) => match serde_json::from_value(value) {
                        Ok(state) => state,
                        Err(_) => break,
                    },
                    // The helper may be unreachable, or the boot partition may be
                    // unreadable; what the user chose is still worth showing, both
                    // halves of it, rather than a switch snapping to a state the
                    // machine was never told to be in.
                    Err(error) => Boot {
                        configured: app.view.borrow().boot.configured,
                        reason: error.clone(),
                        menu: BootMenuState {
                            configured: app.view.borrow().boot.menu.configured,
                            reason: error,
                            ..BootMenuState::default()
                        },
                        ..Boot::default()
                    },
                };
                if app.view.borrow().boot != state {
                    app.view.borrow_mut().boot = state;
                    app.publish();
                }
                // An event raised while this read ran still needs fresh values, so
                // the flag is cleared only after the read it refers to has finished.
                if !app.boot_dirty.replace(false) {
                    app.boot_pending.set(false);
                    return;
                }
            }
            app.boot_pending.set(false);
        });
    }
    fn refresh_power(self: &Rc<Self>) {
        // A udev burst, a resume or a TLP daemon restart can raise a dozen events;
        // the sysfs fan-out runs once for all of them, away from the main context.
        if self.power_pending.replace(true) {
            self.power_dirty.set(true);
            return;
        }
        let app = self.clone();
        glib::MainContext::default().spawn_local(async move {
            loop {
                let state = match gio::spawn_blocking(power::status).await {
                    Ok(state) => state,
                    // The blocking pool only drops a task if its own thread died.
                    Err(_) => power::status(),
                };
                if app.view.borrow().power != state {
                    let invalidate = {
                        let view = app.view.borrow();
                        view.power.on_battery != state.on_battery
                            || view.power.profile != state.profile
                    };
                    app.view.borrow_mut().power = state;
                    if invalidate {
                        app.invalidate_power_limits();
                    }
                    app.publish();
                }
                // An event raised while this read ran still needs fresh values, so
                // the flag is cleared only after the read it refers to has finished.
                if !app.power_dirty.replace(false) {
                    app.power_pending.set(false);
                    return;
                }
            }
        });
    }
    fn compositor_preferences(&self) {
        if !crate::compositor::active() {
            return;
        }
        let view = self.view.borrow();
        let desktop = &view.appearance.desktop;
        let tiling = &view.window_tiling.tiling;
        let mut layouts = Vec::new();
        let choice = view.theme.choice.effective(view.high_contrast);
        let colors = choice.palette(view.appearance.color_scheme != theme::LIGHT);
        let options = std::collections::BTreeMap::from([
            ("themed", (!choice.stock()) as u32),
            (
                "overview-transparency",
                if choice.transparent(view.glass_available) {
                    u32::from(colors.level(theme::Surface::Overview))
                } else {
                    0
                },
            ),
            ("material", u32::from(choice.base())),
            ("surface", colors.window.0),
            ("card", colors.card.0),
            ("foreground", colors.text.0),
            ("accent", colors.accent.0),
            ("link", colors.link().0),
            ("priority", desktop.prioritize as u32),
            ("motion", desktop.motion() as u32),
            ("move-resize", desktop.move_resize as u32),
            ("super-overview", desktop.layout.split() as u32),
            ("speed", desktop.animation_speed),
            ("frame-scheduler", desktop.frame_scheduler),
            ("map", desktop.open as u32),
            ("destroy", desktop.close as u32),
            ("minimize", desktop.minimize as u32),
            ("workspace", desktop.slide as u32),
            ("overview", desktop.spread as u32),
            ("popups", desktop.popups as u32),
            ("indicator", (tiling.enabled && tiling.indicator) as u32),
            ("preview", tiling.preview as u32),
            ("shortcut", (tiling.enabled && tiling.shortcut) as u32),
            ("sensitivity", u32::from(tiling.sensitivity)),
        ]);
        self.bus.call(
            Some("org.uflinux.Compositor1"),
            "/org/uflinux/Compositor1",
            "org.uflinux.Compositor1",
            "Configure",
            Some(&(options,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            2000,
            gio::Cancellable::NONE,
            |_| {},
        );
        let rules: Vec<_> = desktop
            .window_rules
            .iter()
            .map(|r| (&r.app, &r.title, &r.output, r.workspace, r.placement))
            .collect();
        self.bus.call(
            Some("org.uflinux.Compositor1"),
            "/org/uflinux/Compositor1",
            "org.uflinux.Compositor1",
            "WindowRules",
            Some(&(rules,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            2000,
            gio::Cancellable::NONE,
            |_| {},
        );
        self.bus.call(
            Some("org.uflinux.Compositor1"),
            "/org/uflinux/Compositor1",
            "org.uflinux.Compositor1",
            "Bindings",
            Some(&(&desktop.shortcuts,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            2000,
            gio::Cancellable::NONE,
            |_| {},
        );
        if tiling.enabled {
            for layout in tiling.layouts.iter().filter(|l| l.visible) {
                if let Ok(nodes) = layout.nodes() {
                    let cells: Vec<_> = nodes
                        .iter()
                        .enumerate()
                        .filter(|(index, node)| node.end == index + 1)
                        .map(|(_, node)| {
                            let t = node.tile;
                            (t.left, t.top, t.right, t.bottom)
                        })
                        .collect();
                    layouts.push(cells);
                }
            }
        }
        let args = (
            view.appearance.window_previews,
            desktop.hot_corner,
            desktop.corner,
            desktop.delay,
            view.window_tiling.gaps,
            layouts,
        )
            .to_variant();
        self.bus.call(
            Some("org.uflinux.Compositor1"),
            "/org/uflinux/Compositor1",
            "org.uflinux.Compositor1",
            "Preferences",
            Some(&args),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            2000,
            gio::Cancellable::NONE,
            |reply| {
                if let Err(e) = reply {
                    eprintln!("Desktop preferences: {e}");
                }
            },
        );
    }

    fn publish(self: &Rc<Self>) {
        if self.publishing.replace(true) {
            return;
        }
        let this = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(40), move || {
            this.publishing.set(false);
            let raw = serde_json::to_string(&*this.view.borrow()).unwrap_or_default();
            if *this.last_signal.borrow() == raw {
                return;
            }
            this.last_signal.replace(raw.clone());
            if let Some(change) = &this.local_change {
                // Drop the borrow before delivering reentrant UI callbacks.
                let snapshot = this.view.borrow().clone();
                change(&snapshot);
            }
            let _ = this.bus.emit_signal(
                None,
                SESSION_PATH,
                SESSION_NAME,
                "Changed",
                Some(&(raw,).to_variant()),
            );
        });
    }
    fn start_audio(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        match audio::Client::new(Rc::new(move |audio| {
            if let Some(app) = weak.upgrade() {
                let unavailable = !audio.available;
                app.view.borrow_mut().audio = audio;
                app.apply_audio_rules();
                app.publish();
                if unavailable {
                    app.retry_audio();
                }
            }
        })) {
            Ok(audio) => {
                self.audio.replace(Some(audio));
            }
            Err(_) => {}
        }
        self.retry_audio();
    }
    fn retry_audio(self: &Rc<Self>) {
        if self.audio_retry.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            if let Some(app) = weak.upgrade() {
                app.audio_retry.set(false);
                if !app.audio.borrow().as_ref().is_some_and(|a| a.ready()) {
                    app.start_audio();
                }
            }
        });
    }
    async fn wait_for_audio(&self) -> Result<Rc<audio::Client>> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let audio = self.audio.borrow().clone();
            if let Some(audio) = audio.filter(|client| client.ready()) {
                return Ok(audio);
            }
            if std::time::Instant::now() >= deadline {
                return Err(crate::mark("Audio is unavailable").into());
            }
            glib::timeout_future(Duration::from_millis(100)).await;
        }
    }
    async fn system(&self, operation: &SystemAction) -> Result<serde_json::Value> {
        bus::execute_system(&self.system, operation).await
    }
    /// Sends one RDP mutation to the broker, then re-reads the published state
    /// so the panel refreshes without the UI asking for it.
    async fn rdp_apply(self: &Rc<Self>, request: serde_json::Value) -> Result<()> {
        let generation = self.moonlight_generation.get();
        rdp::execute(&self.system, request).await?;
        let state = rdp::query(&self.system).await;
        self.update_rdp(state, generation);
        self.publish();
        Ok(())
    }
    async fn refresh_printing(self: &Rc<Self>) {
        let state = printing::query(&self.system).await;
        self.view.borrow_mut().printing = state;
    }
    async fn refresh_nvidia(self: &Rc<Self>) {
        let state = nvidia::query(&self.system).await;
        self.view.borrow_mut().nvidia = state;
    }
    async fn perform(
        self: &Rc<Self>,
        action: Action,
        caller: &str,
        feedback: Option<u64>,
    ) -> Result<serde_json::Value> {
        // These reads also run automatically. Report failures to their caller
        // without clearing or replacing a different panel's error banner.
        if matches!(
            action,
            Action::Haptics {
                request: settings_core::haptics::Command::Inputs {}
            } | Action::BluetoothPoll { .. }
                | Action::Scan {}
        ) {
            return self.execute(action, caller, feedback).await;
        }
        self.view.borrow_mut().error = None;
        self.publish();
        let result = self.execute(action, caller, feedback).await;
        if let Err(error) = &result {
            self.view.borrow_mut().error = Some(error.clone());
            self.publish();
        }
        result
    }

    async fn execute(
        self: &Rc<Self>,
        action: Action,
        caller: &str,
        feedback: Option<u64>,
    ) -> Result<serde_json::Value> {
        match &action {
            Action::Haptics { request } => return self.haptic_request(caller, request).await,
            Action::SetLocalization { preferences } => {
                if !preferences.validate() {
                    return Err(crate::mark("Invalid language, region or keyboard layout").into());
                }
                files::save_json(
                    &files::config_dir().join("localization.json"),
                    preferences,
                    0o600,
                )?;
                self.view.borrow_mut().localization = preferences.clone();
                self.publish();
            }
            Action::SetIdle { policy } => {
                files::save_json(&files::config_dir().join("idle.json"), policy, 0o600)?;
                self.view.borrow_mut().idle = policy.clone();
                self.publish();
            }
            Action::RefreshPage { page } => {
                if matches!(
                    page.as_str(),
                    "about" | "screen-capture" | "remote-desktop" | "printing" | "nvidia"
                ) {
                    self.refresh_detail(page).await;
                    return Ok(serde_json::Value::Null);
                }
                if !self.refreshing.borrow_mut().insert(page.clone()) {
                    return Ok(serde_json::Value::Null);
                }
                match page.as_str() {
                    "datetime" if !self.clock_pending.replace(true) => {
                        self.refresh_clock().await;
                        self.last_clock_read.set(Some(Instant::now()));
                        self.clock_pending.set(false);
                    }
                    "network" => {
                        let client = self.network.borrow().clone();
                        if let Some(client) = client {
                            let _ = client.reload().await;
                        }
                    }
                    "displays" => {
                        self.ddc_requested.set(true);
                        self.queue_brightness(true);
                    }
                    "users" => {
                        self.view.borrow_mut().hide_accounts = greeter::Policy::load().hide_accounts
                    }
                    "performance" => self.refresh_boot(),
                    "power" => self.refresh_power(),
                    _ => {}
                }
                self.refreshing.borrow_mut().remove(page);
                self.publish();
            }
            Action::Refresh {} => {
                self.details_started.set(true);
                self.ddc_requested.set(true);
                self.view.borrow_mut().error = None;
                // About reads /proc and several sysfs trees; keep it off the main context.
                let about = match gio::spawn_blocking(information).await {
                    Ok(about) => about,
                    Err(_) => information(),
                };
                self.view.borrow_mut().about = about;
                if let Some(network) = self.network.borrow().clone() {
                    let _ = network.reload().await;
                }
                if let Some(bluetooth) = self.bluetooth.borrow().clone() {
                    let _ = bluetooth.reload().await;
                }
                if let Some(vpn) = self.vpn.borrow().clone() {
                    let _ = vpn.reload().await;
                }
                self.refresh_clock().await;
                self.refresh_power();
                self.refresh_boot();
                for page in ["screen-capture", "remote-desktop", "printing", "nvidia"] {
                    self.refresh_detail(page).await;
                }
                self.queue_brightness(true);
                self.publish();
            }
            Action::SetPowerProfile { profile } => {
                let value = self
                    .system(&SystemAction::SetPowerProfile { profile: *profile })
                    .await?;
                self.view.borrow_mut().power = serde_json::from_value(value)
                    .map_err(|_| crate::mark("Invalid power state"))?;
                self.invalidate_power_limits();
                self.publish();
            }
            Action::Networking { .. }
            | Action::Wifi { .. }
            | Action::Scan {}
            | Action::Connect { .. }
            | Action::Disconnect { .. }
            | Action::Forget { .. }
            | Action::AutoConnect { .. }
            | Action::ConfigureConnection { .. }
            | Action::AuthReply { .. }
            | Action::AuthCancel { .. }
            | Action::ConnectHidden { .. }
            | Action::VpnActivate {}
            | Action::VpnConnect { .. }
            | Action::VpnDisconnect { .. }
            | Action::VpnImport { .. }
            | Action::VpnRemove { .. } => {
                let network = self.network.borrow().clone();
                let vpn = self.vpn.borrow().clone();
                return settings_core::network::execute(
                    &self.system,
                    network.as_deref(),
                    vpn.as_deref(),
                    &action,
                )
                .await;
            }
            Action::BluetoothPoll { device } => {
                let client = self.bluetooth.borrow().clone();
                if let Some(client) = client {
                    client.poll(device.as_deref()).await?;
                }
            }
            Action::BluetoothActivity { device } => {
                let bluetooth = self
                    .bluetooth
                    .borrow()
                    .clone()
                    .ok_or(crate::mark("Bluetooth is unavailable"))?;
                return bluetooth.activity(device).await;
            }
            Action::BluetoothPower { .. }
            | Action::BluetoothScan {}
            | Action::BluetoothStopScan {}
            | Action::BluetoothReply { .. }
            | Action::BluetoothRename { .. }
            | Action::BluetoothCancelPair {}
            | Action::BluetoothRefresh { .. }
            | Action::BluetoothUnlock { .. }
            | Action::BluetoothPreferences { .. }
            | Action::BluetoothPreset { .. }
            | Action::BluetoothAlerts { .. }
            | Action::BluetoothControl { .. }
            | Action::BluetoothSend { .. }
            | Action::BluetoothTransfer { .. }
            | Action::BluetoothReceive { .. }
            | Action::BluetoothPair { .. }
            | Action::BluetoothUnpair { .. }
            | Action::BluetoothTrust { .. }
            | Action::BluetoothConnect { .. }
            | Action::BluetoothDisconnect { .. } => {
                let bluetooth = self
                    .bluetooth
                    .borrow()
                    .clone()
                    .ok_or(crate::mark("Bluetooth is unavailable"))?;
                match &action {
                    Action::BluetoothPower { enabled: false } => {
                        self.stop_bluetooth_haptics(None, false)
                    }
                    Action::BluetoothDisconnect { device } => {
                        self.stop_bluetooth_haptics(Some(device), false)
                    }
                    Action::BluetoothUnpair { device } => {
                        self.stop_bluetooth_haptics(Some(device), true)
                    }
                    _ => {}
                }
                if let Action::BluetoothPower { enabled } = action
                    && !bluetooth::fixture()
                {
                    self.system(&SystemAction::Bluetooth { enabled }).await?;
                    bluetooth.reload().await?;
                    if enabled {
                        bluetooth.execute(&action).await?;
                    }
                } else {
                    bluetooth.execute(&action).await?;
                }
            }
            Action::SetVolume { .. }
            | Action::SetMute { .. }
            | Action::SetDefault { .. }
            | Action::SetBalance { .. }
            | Action::SetPort { .. }
            | Action::SetProfile { .. }
            | Action::SetStream { .. }
            | Action::AdjustVolume { .. }
            | Action::ToggleMute { .. } => {
                let audio = self.wait_for_audio().await?;
                if let Some(applied) = audio.execute(&action).await? {
                    self.hotkey_feedback(feedback, applied);
                }
            }
            Action::Brightness { id, percent } => {
                let _change = self.brightness_changes.lock().await;
                self.brightness(id, *percent).await?;
            }
            Action::AdjustBrightness { delta } => {
                if !delta.is_finite() || delta.abs() > 100. {
                    return Err(crate::mark("Invalid brightness adjustment").into());
                }
                let _change = self.brightness_changes.lock().await;
                let b = self
                    .view
                    .borrow()
                    .displays
                    .brightness
                    .first()
                    .cloned()
                    .ok_or(crate::mark("No controllable brightness device"))?;
                let percent = self
                    .brightness(&b.id, (b.percent + delta).clamp(1., 100.))
                    .await?;
                if feedback.is_some() {
                    let connector =
                        brightness_connector(&self.view.borrow().displays, &b).map(str::to_owned);
                    self.hotkey_feedback(
                        feedback,
                        HotkeyFeedback::Brightness {
                            percent,
                            connector,
                            display: b.ddc.then(|| b.label()),
                        },
                    );
                }
            }
            Action::ApplyDisplays { outputs, hdr } => {
                return self.apply_displays(outputs.clone(), *hdr, caller).await;
            }
            Action::ConfirmDisplays { id } => {
                if self.reverting.get()
                    || !self
                        .pending
                        .borrow()
                        .as_ref()
                        .is_some_and(|p| p.id == *id && p.caller == caller)
                {
                    return Err(crate::mark(
                        "Display confirmation expired or belongs to another window",
                    )
                    .into());
                }
                let outputs = self.view.borrow().displays.outputs.clone();
                files::save_json(&files::config_dir().join("displays.json"), &outputs, 0o600)?;
                self.clear_display_journal()?;
                self.pending.take();
                self.view.borrow_mut().displays.pending = None;
                self.publish();
            }
            Action::RevertDisplays {} => {
                self.revert().await?;
            }
            Action::SetTextRendering { preset, scale } => {
                let previous = self.view.borrow().appearance.clone();
                let next = fonts::save(&previous, *preset, *scale)?;
                self.view.borrow_mut().appearance = next;
                self.publish();
            }
            Action::SetTheme { theme } => {
                self.set_theme(theme.clone()).await?;
            }
            Action::SetAppearance { appearance } => {
                self.set_appearance(appearance.clone()).await?;
            }
            Action::SetPointing { kind, setting } => {
                let mut profiles = self.view.borrow().pointing.profiles.clone();
                let profile = profiles.entry(*kind).or_default();
                profile.set(*kind, *setting)?;
                if *profile == Default::default() {
                    profiles.remove(kind);
                }
                let mut view = self.view.borrow_mut();
                pointing::save(&profiles, &view.pointing.mice)?;
                view.pointing.profiles = profiles;
                drop(view);
                self.publish();
            }
            Action::ResetPointing { kind } => {
                let mut profiles = self.view.borrow().pointing.profiles.clone();
                if profiles.remove(kind).is_some() {
                    let mut view = self.view.borrow_mut();
                    pointing::save(&profiles, &view.pointing.mice)?;
                    view.pointing.profiles = profiles;
                    drop(view);
                    self.publish();
                }
            }
            Action::SetMouse { mouse, setting } => {
                let mut view = self.view.borrow_mut();
                let device = view
                    .pointing
                    .mouse(mouse)
                    .ok_or(crate::mark("The selected mouse is no longer available"))?;
                if !device.controls.contains(&setting.control()) {
                    return Err(
                        crate::mark("This setting is unavailable for this device type").into(),
                    );
                }
                let mut mice = view.pointing.mice.clone();
                let profile = mice.entry(mouse.profile_id.clone()).or_default();
                profile.set(settings_core::pointing::Kind::Mouse, *setting)?;
                if *profile == Default::default() {
                    mice.remove(&mouse.profile_id);
                }
                pointing::save(&view.pointing.profiles, &mice)?;
                view.pointing.mice = mice;
                drop(view);
                self.publish();
            }
            Action::ResetMouse { mouse } => {
                let mut view = self.view.borrow_mut();
                if view.pointing.mouse(mouse).is_none() {
                    return Err(crate::mark("The selected mouse is no longer available").into());
                }
                let mut mice = view.pointing.mice.clone();
                if mice.remove(&mouse.profile_id).is_some() {
                    pointing::save(&view.pointing.profiles, &mice)?;
                    view.pointing.mice = mice;
                    drop(view);
                    self.publish();
                }
            }
            Action::SetTiling { .. } | Action::ResetTiling {} => {
                let settings = match action {
                    Action::SetTiling { settings } => settings.clone(),
                    _ => WindowTiling::default(),
                };
                tiling::save(&settings)?;
                self.view.borrow_mut().window_tiling = settings;
                self.compositor_preferences();
                self.publish();
            }
            Action::SetScreenCapture { screen_capture } => {
                capture::validate(screen_capture)?;
                files::save_json(
                    &files::config_dir().join("screen-capture.json"),
                    screen_capture,
                    0o600,
                )?;
                self.view.borrow_mut().screen_capture = screen_capture.clone();
                self.publish();
            }
            Action::ResetScreenCapture {} => {
                let defaults = ScreenCapture::default();
                files::save_json(
                    &files::config_dir().join("screen-capture.json"),
                    &defaults,
                    0o600,
                )?;
                self.view.borrow_mut().screen_capture = defaults;
                self.publish();
            }
            Action::ScreenCaptureCapabilities {} => {
                let caps = capture::probe().await;
                let value = serde_json::to_value(&caps)
                    .map_err(|_| crate::mark("Invalid capture state"))?;
                self.view.borrow_mut().capture_capabilities = caps;
                self.publish();
                return Ok(value);
            }
            Action::RdpStatus {} => {
                let generation = self.moonlight_generation.get();
                let rdp = rdp::query(&self.system).await;
                self.update_rdp(rdp, generation);
                let value = serde_json::to_value(&self.view.borrow().rdp)
                    .map_err(|_| crate::mark("Invalid RDP state"))?;
                self.publish();
                return Ok(value);
            }
            Action::SetRdpPorts { rdp_port, web_port } => {
                self.rdp_apply(rdp::ports_request(
                    rdp::disk_config(),
                    *rdp_port,
                    *web_port,
                )?)
                .await?;
            }
            Action::SetRdpWeb { enabled, port } => {
                self.rdp_apply(rdp::web_request(rdp::disk_config(), *enabled, *port)?)
                    .await?;
            }
            Action::SetRdpHttps { enabled } => {
                self.rdp_apply(rdp::https_request(rdp::disk_config(), *enabled)?)
                    .await?;
            }
            Action::SetRdpCertificate {
                mode,
                certificate_path,
                key_path,
            } => {
                let request = rdp::certificate_request(
                    rdp::disk_config(),
                    *mode,
                    certificate_path.as_deref(),
                    key_path.as_deref(),
                )?;
                self.rdp_apply(request).await?;
            }
            Action::SetRdpCodecs {
                allow_h264,
                allow_remotefx,
                hardware_acceleration,
            } => {
                let request = rdp::codecs_request(
                    rdp::disk_config(),
                    *allow_h264,
                    *allow_remotefx,
                    *hardware_acceleration,
                )?;
                self.rdp_apply(request).await?;
            }
            Action::SetRdpMaxSessions { max_sessions } => {
                self.rdp_apply(rdp::max_sessions_request(
                    rdp::disk_config(),
                    *max_sessions,
                )?)
                .await?;
            }
            Action::RdpDisconnect { session_id } => {
                self.rdp_apply(rdp::disconnect_request(session_id)?).await?;
            }
            Action::RdpSystem { operation } => {
                let current = self.view.borrow().rdp.clone();
                if let RdpSystemAction::MoonlightEnable { enabled } = operation {
                    return self.set_moonlight(operation, *enabled, &current).await;
                }
                let generation = self.moonlight_generation.get();
                if matches!(operation, RdpSystemAction::MoonlightRefresh {}) {
                    let status = rdp::moonlight(&self.system).await;
                    let value = serde_json::to_value(&status)
                        .map_err(|_| crate::mark("Invalid Moonlight state"))?;
                    if self.moonlight_generation.get() == generation
                        && !self.view.borrow().rdp.moonlight.starting
                    {
                        self.view.borrow_mut().rdp.moonlight = status;
                        self.publish();
                    }
                    return Ok(value);
                }
                let expected = match operation {
                    RdpSystemAction::Enable {} => Some(true),
                    RdpSystemAction::Disable {} => Some(false),
                    _ => None,
                };
                let value = rdp::system(&self.system, operation, &current).await?;
                let mut state = rdp::query(&self.system).await;
                // The broker notices the rewritten file on SIGHUP and handles that
                // signal asynchronously, so the first read can still carry the old
                // flag. Read again before the panel is redrawn.
                if expected.is_some_and(|want| state.enabled != want) {
                    let _ = glib::timeout_future(Duration::from_millis(600)).await;
                    state = rdp::query(&self.system).await;
                }
                self.update_rdp(state, generation);
                self.publish();
                return Ok(value);
            }
            Action::PrintingStatus {} => {
                let state = printing::query(&self.system).await;
                let value = serde_json::to_value(&state)
                    .map_err(|_| crate::mark("Invalid printing state"))?;
                self.view.borrow_mut().printing = state;
                self.publish();
                return Ok(value);
            }
            Action::PrintingSystem { operation } => {
                let expected = match operation {
                    PrintingSystemAction::Enable {} => Some(true),
                    PrintingSystemAction::Disable {} => Some(false),
                    _ => None,
                };
                let result = printing::system(&self.system, operation).await;
                let mut state = printing::query(&self.system).await;
                // OpenRC starts cupsd asynchronously, so the first read after an
                // enable can still miss the runlevel symlink. Read again before
                // the panel is redrawn.
                if expected.is_some_and(|want| state.enabled != want) {
                    let _ = glib::timeout_future(Duration::from_millis(600)).await;
                    state = printing::query(&self.system).await;
                }
                self.view.borrow_mut().printing = state;
                self.publish();
                return result;
            }
            Action::NvidiaStatus {} => {
                let state = nvidia::query(&self.system).await;
                let value = serde_json::to_value(&state)
                    .map_err(|_| crate::mark("Invalid NVIDIA state"))?;
                self.view.borrow_mut().nvidia = state;
                self.publish();
                return Ok(value);
            }
            Action::NvidiaSystem { operation } => {
                // A failed switch can leave the stock entry selected for
                // recovery. Refresh the view even when the helper returns an error.
                let result = nvidia::system(&self.system, operation).await;
                let state = nvidia::query(&self.system).await;
                self.view.borrow_mut().nvidia = state;
                self.publish();
                return result;
            }
            Action::System { operation } => {
                if let SystemAction::PowerLimits { request } = operation {
                    return self.power_limits(request).await;
                }
                if matches!(operation, SystemAction::DdcDiscover {}) {
                    self.ddc_requested.set(true);
                    self.queue_brightness(true);
                    return Ok(serde_json::json!([]));
                }
                let value = match self.system(operation).await {
                    Ok(value) => value,
                    Err(_) if matches!(operation, SystemAction::DdcDiscover {}) => {
                        self.view.borrow_mut().displays.brightness_status=crate::mark("External-display brightness is unavailable. An active local session and DDC/CI support are required.").into();
                        self.publish();
                        return Ok(serde_json::json!([]));
                    }
                    Err(error) => return Err(error),
                };
                if matches!(
                    operation,
                    SystemAction::Monitor {
                        monitor: MonitorRequest::Set { .. } | MonitorRequest::Restore { .. }
                    }
                ) {
                    self.queue_ddc();
                }
                if matches!(
                    operation,
                    SystemAction::PowerStatus {}
                        | SystemAction::SetPowerButtons { .. }
                        | SystemAction::SetPowerProfile { .. }
                ) {
                    self.view.borrow_mut().power = serde_json::from_value(value.clone())
                        .map_err(|_| crate::mark("Invalid power state"))?;
                    if matches!(operation, SystemAction::SetPowerProfile { .. }) {
                        self.invalidate_power_limits();
                    }
                    self.publish();
                }
                if matches!(operation, SystemAction::SetLoginPrivacy { .. }) {
                    self.view.borrow_mut().hide_accounts = greeter::Policy::load().hide_accounts;
                    self.publish();
                }
                if matches!(
                    operation,
                    SystemAction::BootStatus {}
                        | SystemAction::SetMitigations { .. }
                        | SystemAction::SetBootMenu { .. }
                ) {
                    self.view.borrow_mut().boot = serde_json::from_value(value.clone())
                        .map_err(|_| crate::mark("Invalid boot state"))?;
                    self.publish();
                }
                if matches!(
                    operation,
                    SystemAction::SetTimeSync { .. }
                        | SystemAction::SetTimezone { .. }
                        | SystemAction::SetTime { .. }
                ) {
                    if let Ok(value) = self.system(&SystemAction::Status {}).await {
                        if let Ok(status) = serde_json::from_value(value) {
                            self.view.borrow_mut().datetime = status;
                            self.publish();
                        }
                    }
                }
                return Ok(value);
            }
        }
        Ok(serde_json::json!({"ok":true}))
    }
    fn hotkey_feedback(&self, generation: Option<u64>, applied: HotkeyFeedback) {
        if generation == Some(self.lock_generation.get())
            && let Some(event) = &self.desktop_event
            && !self.lock_marker.exists()
        {
            event(DesktopEvent::Hotkey(applied));
        }
    }

    async fn brightness(self: &Rc<Self>, id: &str, percent: f64) -> Result<f64> {
        validate::percent(percent)?;
        let (target, applied) = if self
            .view
            .borrow()
            .displays
            .brightness
            .iter()
            .any(|b| b.id == id && b.ddc)
        {
            let response = self
                .system(&SystemAction::DdcBrightness {
                    id: id.into(),
                    percent,
                })
                .await?;
            let actual = response["percent"]
                .as_f64()
                .ok_or(crate::mark("Invalid system response"))?;
            validate::percent(actual)?;
            (actual, actual)
        } else {
            let device = id
                .strip_prefix("backlight:")
                .ok_or(crate::mark("Unknown brightness device"))?;
            let available = backlights();
            if !available.iter().any(|b| b.id == id) {
                return Err(crate::mark("Backlight disappeared").into());
            }
            let maximum = fs::read_to_string(
                Path::new("/sys/class/backlight")
                    .join(device)
                    .join("max_brightness"),
            )
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|value| *value > 0)
            .ok_or(crate::mark("Invalid backlight range"))?;
            let value = ((percent * maximum as f64 / 100.).round() as u32).clamp(1, maximum);
            bus::call(
                &self.system,
                "org.freedesktop.login1",
                "/org/freedesktop/login1/session/auto",
                "org.freedesktop.login1.Session",
                "SetBrightness",
                Some(&("backlight", device, value).to_variant()),
            )
            .await?;
            // Keep the requested percentage for successive relative steps.
            // The feedback reports the hardware step that logind accepted.
            (percent, f64::from(value) / f64::from(maximum) * 100.)
        };
        if let Some(b) = self
            .view
            .borrow_mut()
            .displays
            .brightness
            .iter_mut()
            .find(|b| b.id == id)
        {
            b.percent = target;
        }
        self.publish();
        Ok(applied)
    }
    async fn apply_displays(
        self: &Rc<Self>,
        mut outputs: Vec<OutputConfig>,
        hdr: bool,
        caller: &str,
    ) -> Result<serde_json::Value> {
        if self.applying.replace(true) {
            return Err(crate::mark("A display change is already being tested").into());
        }
        let _applying = Applying(&self.applying);
        if self.pending.borrow().is_some() {
            return Err(crate::mark("Confirm or revert the previous display change first").into());
        }
        // Legacy clients can request HDR globally. Preserve explicit per-output
        // choices in mixed configurations and validate before touching hardware.
        if hdr && !outputs.iter().any(|o| o.enabled && o.hdr) {
            for output in outputs.iter_mut().filter(|o| o.enabled) {
                output.hdr = true;
            }
        }
        validate::displays(&outputs, &self.view.borrow().displays.outputs)?;
        let client = self
            .display
            .borrow()
            .clone()
            .ok_or(crate::mark("Output management is unavailable"))?;
        let previous = self
            .view
            .borrow()
            .displays
            .outputs
            .iter()
            .map(Output::config)
            .collect();
        let id = files::unique();
        let pending = Pending {
            id,
            previous,
            caller: caller.into(),
        };
        // The supervisor can restart the shell while the compositor keeps the candidate
        // layout. Preserve the prior layout before the first compositor write.
        files::save_json(&self.display_journal, &pending, 0o600)?;
        if let Err(error) = client.apply(outputs).await {
            self.clear_display_journal()?;
            return Err(error);
        }
        self.pending.replace(Some(pending));
        self.view.borrow_mut().displays.pending = Some(id);
        self.publish();
        let owner = bus::call(
            &self.bus,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            Some(&(caller,).to_variant()),
        )
        .await?;
        if owner.get::<(bool,)>() != Some((true,)) {
            self.revert().await?;
            return Err(crate::mark(
                "The requesting application closed; the display change was reverted",
            )
            .into());
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(15), move || {
            if let Some(app) = weak.upgrade() {
                if app.pending.borrow().as_ref().is_some_and(|p| p.id == id) {
                    let task = app.clone();
                    glib::MainContext::default().spawn_local(async move {
                        let _ = task.revert().await;
                    });
                }
            }
        });
        Ok(serde_json::json!({"id":id,"confirmation_seconds":15}))
    }
    fn clear_display_journal(&self) -> Result<()> {
        match fs::remove_file(&self.display_journal) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }

    async fn revert(self: &Rc<Self>) -> Result<()> {
        let Some(pending) = self.pending.borrow().clone() else {
            return Ok(());
        };
        let current = self.view.borrow().displays.outputs.clone();
        if current.is_empty() || self.reverting.replace(true) {
            return Ok(());
        }
        let _reverting = Applying(&self.reverting);
        let mut configs = current
            .iter()
            .map(|output| {
                pending
                    .previous
                    .iter()
                    .find(|old| old.name == output.name)
                    .cloned()
                    .unwrap_or_else(|| output.config())
            })
            .collect::<Vec<_>>();
        if !configs.iter().any(|config| config.enabled) {
            configs = layout::fallback(&current)?;
        }
        let client = self
            .display
            .borrow()
            .clone()
            .ok_or(crate::mark("Output management disappeared"))?;
        // Whether the compositor answered is not whether it obeyed. The answer is the part
        // that is late while a layout is being rebuilt, and what the daemon hears about
        // afterwards is the layout the compositor settled on. Holding the marker because an
        // acknowledgement is missing left the confirmation sheet counting down forever over
        // a change that had already happened, and the next apply was refused as well, so the
        // marker goes either way and the failed write is what the caller is told.
        let applied = match client.apply(configs).await {
            Ok(()) => Ok(()),
            Err(first) => match client.apply(layout::fallback(&current)?).await {
                Ok(()) => Ok(()),
                Err(_) => Err(first),
            },
        };
        self.clear_display_journal()?;
        self.pending.take();
        {
            let mut view = self.view.borrow_mut();
            view.displays.pending = None;
        }
        self.publish();
        applied
    }

    async fn restore_displays(self: &Rc<Self>) -> Result<()> {
        if self.applying.get() || self.reverting.get() || self.pending.borrow().is_some() {
            return Ok(());
        }
        let saved = files::read_json::<Vec<Output>>(&files::config_dir().join("displays.json"));
        let current = self.view.borrow().displays.outputs.clone();
        if saved.is_empty() && current.iter().any(|o| o.enabled) {
            return Ok(());
        }
        if current.is_empty() {
            return Ok(());
        }
        let configs = layout::restore(&saved, &current)?;
        let client = self
            .display
            .borrow()
            .clone()
            .ok_or(crate::mark("Output management unavailable"))?;
        if client.apply(configs).await.is_err() {
            // A compositor can reject an individually valid saved combination.
            // Retry once with a single preferred-mode display, never in a loop.
            client
                .apply(layout::fallback(&self.view.borrow().displays.outputs)?)
                .await?;
        }
        Ok(())
    }

    async fn set_appearance(self: &Rc<Self>, appearance: Appearance) -> Result<()> {
        let previous_desktop = self.view.borrow().appearance.desktop.clone();
        let desktop_changed = previous_desktop != appearance.desktop;
        if desktop_changed {
            appearance.desktop.validate()?;
        }
        // The desktop draws the wallpaper, so this only has to decide whether
        // the request is safe to hand over. Nothing is spawned: a renderer that
        // is a child of the service dies with it, and the shell outlives it.
        let background_changed = {
            let view = self.view.borrow();
            view.appearance.wallpapers != appearance.wallpapers
                || view.appearance.color != appearance.color
                || view.appearance.solid_backgrounds != appearance.solid_backgrounds
        };
        let copy = appearance.clone();
        if background_changed {
            gio::spawn_blocking(move || {
                let valid_color = |color: &str| {
                    color.strip_prefix('#').is_some_and(|digits| {
                        digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())
                    })
                };
                if copy.wallpapers.len() > 16
                    || !valid_color(&copy.color)
                    || copy.solid_backgrounds.len() > 16
                    || copy.solid_backgrounds.iter().any(|(output, color)| {
                        output.is_empty()
                            || output.len() > 128
                            || output.contains('\0')
                            || !valid_color(color)
                    })
                {
                    return Err(crate::mark("Invalid background settings").to_string());
                }
                for wallpaper in &copy.wallpapers {
                    if !["fill", "fit", "stretch", "center", "tile"]
                        .contains(&wallpaper.fit.as_str())
                        || wallpaper.output.len() > 128
                        || wallpaper.output.contains('\0')
                    {
                        return Err(crate::mark("Invalid wallpaper layout").into());
                    }
                    let path = Path::new(&wallpaper.file);
                    let metadata = path
                        .metadata()
                        .map_err(|_| crate::mark("Wallpaper file is unavailable"))?;
                    if !metadata.is_file() || metadata.len() > 32 * 1024 * 1024 {
                        return Err(crate::mark(
                            "Wallpaper must be a regular image smaller than 32 MiB",
                        )
                        .into());
                    }
                    let dimensions = settings_core::image::probe_file(path)?;
                    if let settings_core::image::ImageDimensions::Pixels { width, height } =
                        dimensions
                    {
                        if u64::from(width) * u64::from(height) > 16_777_216 {
                            return Err(crate::mark(
                                "Wallpaper exceeds the 16 megapixel memory limit",
                            )
                            .into());
                        }
                    }
                }
                Ok(())
            })
            .await
            .map_err(|_| crate::mark("Wallpaper worker failed"))??;
        }
        // Wallpaper validation can yield while another client changes text preferences.
        let mut appearance = appearance;
        appearance.font_rendering = self.view.borrow().appearance.font_rendering;
        appearance.text_scale = self.view.borrow().appearance.text_scale;
        if desktop_changed {
            if crate::compositor::active()
                && previous_desktop.shortcuts != appearance.desktop.shortcuts
            {
                self.bus
                    .call_future(
                        Some("org.uflinux.Compositor1"),
                        "/org/uflinux/Compositor1",
                        "org.uflinux.Compositor1",
                        "Bindings",
                        Some(&(&appearance.desktop.shortcuts,).to_variant()),
                        None,
                        gio::DBusCallFlags::NO_AUTO_START,
                        2000,
                    )
                    .await
                    .map_err(|_| {
                        crate::mark("This shortcut is already in use or unavailable.").to_string()
                    })?;
            }
            if let Err(error) = write_desktop(&appearance.desktop) {
                self.compositor_preferences();
                return Err(error);
            }
        }
        {
            if let Err(error) = settings_core::theme::save_appearance(&appearance) {
                if desktop_changed {
                    let _ = write_desktop(&previous_desktop);
                    self.compositor_preferences();
                }
                return Err(error);
            }
        }
        let mut view = self.view.borrow_mut();
        appearance
            .color_scheme
            .clone_from(&view.appearance.color_scheme);
        view.appearance = appearance;
        drop(view);
        self.compositor_preferences();
        self.publish();
        Ok(())
    }
}
fn write_desktop(desktop: &settings_core::desktop::Desktop) -> Result<()> {
    desktop.validate()?;
    if crate::compositor::active() {
        let settings = gio::Settings::new("org.gnome.mutter");
        if settings.boolean("dynamic-workspaces") != desktop.dynamic {
            settings
                .set_boolean("dynamic-workspaces", desktop.dynamic)
                .map_err(|e| e.to_string())?;
        }
    }
    if let Some(settings) = settings_core::theme::settings()
        && settings
            .settings_schema()
            .is_some_and(|s| s.has_key("enable-animations"))
        && settings.boolean("enable-animations") != desktop.motion()
    {
        let _ = settings.set_boolean("enable-animations", desktop.motion());
    }
    Ok(())
}
fn backlights() -> Vec<Brightness> {
    devices::backlights(Path::new("/sys/class/backlight"))
}

fn information() -> BTreeMap<String, String> {
    let mut data = BTreeMap::new();
    let os = fs::read_to_string("/etc/os-release").unwrap_or_default();
    for line in os.lines() {
        if let Some((key, value)) = line.split_once('=') {
            if ["PRETTY_NAME", "VERSION_ID"].contains(&key) {
                data.insert(key.into(), value.trim_matches('"').into());
            }
        }
    }
    data.insert("Architecture".into(), std::env::consts::ARCH.into());
    data.insert(
        "Kernel".into(),
        fs::read_to_string("/proc/sys/kernel/osrelease")
            .unwrap_or_default()
            .trim()
            .into(),
    );
    data.insert(
        "Hostname".into(),
        fs::read_to_string("/proc/sys/kernel/hostname")
            .unwrap_or_default()
            .trim()
            .into(),
    );
    if let Some(cpu) = fs::read_to_string("/proc/cpuinfo")
        .unwrap_or_default()
        .lines()
        .find_map(|l| {
            l.split_once(':')
                .filter(|(k, _)| ["model name", "Processor", "cpu"].contains(&k.trim()))
                .map(|(_, v)| v.trim().to_string())
        })
    {
        data.insert("Processor".into(), cpu);
    }
    for line in fs::read_to_string("/proc/meminfo")
        .unwrap_or_default()
        .lines()
    {
        if let Some((key, value)) = line.split_once(':') {
            if ["MemTotal", "MemAvailable"].contains(&key) {
                data.insert(key.into(), value.trim().into());
            }
        }
    }
    let mut storage: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c"/".as_ptr(), &mut storage) } == 0 {
        let pool = std::fs::read_to_string("/run/uflinux-pool")
            .ok()
            .and_then(|line| {
                let (total, free) = line.trim().split_once(' ')?;
                Some((
                    total.parse::<f64>().ok()? / 1024.,
                    free.parse::<f64>().ok()? / 1024.,
                ))
            });
        data.insert(
            "Root storage".into(),
            format!(
                "{:.1} GiB available / {:.1} GiB total",
                (storage.f_bavail as f64 * storage.f_frsize as f64 / 1073741824.)
                    .min(pool.map_or(f64::INFINITY, |p| p.1)),
                pool.map_or(
                    storage.f_blocks as f64 * storage.f_frsize as f64 / 1073741824.,
                    |p| p.0
                )
            ),
        );
    }
    let session = "UFlinux / Mutter / Wayland";
    data.insert("Session".into(), session.into());
    data.insert("Settings".into(), env!("CARGO_PKG_VERSION").into());
    data
}
