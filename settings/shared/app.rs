#[path = "live_theme.rs"]
mod live_theme;
#[cfg(uflinux_adwaita)]
thread_local! {
    static ACCENT: std::cell::Cell<Option<gtk::gdk::RGBA>> = const { std::cell::Cell::new(None) };
}
#[cfg(uflinux_adwaita)]
pub fn accent() -> gtk::gdk::RGBA {
    ACCENT
        .get()
        .unwrap_or_else(|| adw::StyleManager::default().accent_color_rgba())
}

use crate::{auth, pages, widgets};
use adw::prelude::AdwDialogExt;
use glib::variant::ToVariant;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use settings_core::{bus, *};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

#[derive(Clone, Copy)]
pub enum Surface {
    Full,
    Quick,
}
type Binding = Box<dyn Fn(&Snapshot) -> bool>;
type LocalAction = Rc<
    dyn Fn(
        Action,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<serde_json::Value>>>>,
>;
pub struct App {
    pub application: gtk::Application,
    pub state: RefCell<Snapshot>,
    #[cfg(uflinux_adwaita)]
    pub bluetooth_item: glib::WeakRef<adw::SidebarItem>,
    #[cfg(uflinux_adwaita)]
    pub haptics_item: glib::WeakRef<adw::SidebarItem>,
    #[cfg(uflinux_adwaita)]
    pub search_entry: glib::WeakRef<gtk::SearchEntry>,
    /// The search index, built the first time this surface searches: every label
    /// in it is translated, so a process that never searches pays nothing for it.
    #[cfg(not(uflinux_adwaita))]
    searched: Rc<std::cell::LazyCell<Vec<search_index::Entry>>>,
    pub agent: RefCell<Option<auth::Agent>>,
    pub authorization_active: Cell<bool>,
    eviction_pending: Cell<bool>,
    quick_operations: Cell<usize>,
    pub submenu_open: Cell<bool>,
    pub submenu_epoch: Cell<u64>,
    pub(crate) quick_confirmation: glib::WeakRef<adw::AlertDialog>,
    #[cfg(uflinux_adwaita)]
    pub destination: Cell<Option<search_index::Destination>>,
    full: RefCell<Option<gtk::Window>>,
    quick: RefCell<Option<gtk::ApplicationWindow>>,
    pub stack: RefCell<Option<gtk::Stack>>,
    /// The pages whose widgets are alive, most recently shown first, each with the
    /// callbacks that keep it current. See `build_page`.
    built: RefCell<Vec<BuiltPage>>,
    /// The page whose widgets are being built right now, so that a `bind_for` from a
    /// page builder registers against that page and not against a flat list the next
    /// page switch would clear.
    building: RefCell<Option<String>>,
    /// Full-window callbacks made outside any page build, which no page owns.
    chrome_bindings: RefCell<Vec<Binding>>,
    quick_bindings: RefCell<Vec<Binding>>,
    /// One per built window frame, spinning while a write waits for the daemon. The
    /// control that started the write is insensitive and marked Busy, which says
    /// "an answer is still coming" to an AT; an insensitive switch says nothing of the
    /// kind to a person looking at it, and a write that takes the daemon's full 120 s
    /// to time out is long enough to wonder about.
    spinners: RefCell<Vec<gtk::Spinner>>,
    /// Writes accepted by the daemon and not yet answered.
    writes: Cell<u32>,
    banner: RefCell<Vec<widgets::Banner>>,
    quick_output: RefCell<String>,
    quick_panel: RefCell<String>,
    started: Instant,
    auth_id: Cell<u64>,
    pub quick_auth: RefCell<Option<gtk::Box>>,
    pub auth_window: RefCell<Option<widgets::Dialog>>,
    pub(crate) haptics_prompt: RefCell<Option<(u64, gtk::ApplicationWindow)>>,
    activation: Cell<Instant>,
    first_frame: Cell<bool>,
    loaded: Cell<bool>,
    bluetooth_send: RefCell<Option<Vec<String>>>,
    bluetooth_device: RefCell<Option<String>>,
    network_connection: RefCell<Option<String>>,
    desktop_mode: bool,
    pub(crate) network_addresses: std::cell::OnceCell<Rc<pages::network_addresses::Watch>>,
    desktop_quicks: RefCell<std::collections::HashMap<String, DesktopQuick>>,
    desktop_monitor: RefCell<Option<(gtk::gdk::Monitor, glib::SignalHandlerId)>>,
    desktop_ddc_discovered: Cell<bool>,
    subscriptions: RefCell<Vec<gio::SignalSubscription>>,
    /// Set by the host process that owns the authorization agent. In desktop
    /// mode that process registers the agent only once something needs it.
    pub agent_request: RefCell<Option<Rc<dyn Fn()>>>,
    /// Set by the desktop process, which draws the wallpaper. Appearance is
    /// validated and stored by the service, but the pixels belong to the shell.
    pub background_request: RefCell<Option<Rc<dyn Fn()>>>,
    pub local_action: RefCell<Option<LocalAction>>,
}
/// One page whose widgets are alive. A built page is its widgets plus the callbacks that
/// update them from a snapshot, so the cost of keeping one is real and the cache needs a
/// bound; the benefit is that leaving a page and coming back keeps the scroll position,
/// the expanded row and the row the user had selected, which is what a page switch feels
/// like from the inside.
struct BuiltPage {
    page: String,
    bindings: Vec<Binding>,
}

/// How many pages stay built after the user leaves them. Two is the pair a person is most
/// likely to alternate between; two more so that a search jump does not throw away the
/// page they came from. Every cached page is widgets the window carries while it is not
/// on screen, so this is a limit, not a target: the tail is torn down the moment the
/// cache is over it.
const PAGE_CACHE: usize = 4;

pub(crate) const fn mark(s: &str) -> &str {
    s
}

#[cfg(all(test, uflinux_adwaita))]
#[path = "../app/src/window_tests.rs"]
mod window_tests;

/// The search table both interfaces answer from: this module's page ids and
/// labels are what it indexes, and the plain GTK copy of the pages jumps to a
/// result rather than listing them.
#[path = "search_index.rs"]
pub mod search_index;

/// Page id, sidebar label, and whether entering the page asks the service for
/// just that page. Everything unflagged answers from the snapshot the service
/// already pushes, so a second read would only be traffic.
pub const PAGES: &[(&str, &str, bool)] = &[
    ("network", mark("Network"), true),
    ("bluetooth", mark("Bluetooth"), false),
    ("haptics", mark("Buttplug"), false),
    ("pointing-devices", mark("Pointing Devices"), false),
    ("displays", mark("Displays"), true),
    ("graphics", mark("Graphics"), true),
    ("audio", mark("Sound"), false),
    ("ai", mark("AI"), false),
    ("power", mark("Power"), true),
    ("performance", mark("Performance"), true),
    ("default-apps", mark("Default Applications"), false),
    ("datetime", mark("Date & Time"), true),
    ("language", mark("Language & Region"), false),
    ("users", mark("Users"), true),
    ("appearance", mark("Appearance"), false),
    ("desktop", mark("Desktop"), false),
    ("tiling", mark("Window Tiling"), false),
    ("screen-capture", mark("Screen Capture"), true),
    ("remote-desktop", mark("Remote Desktop"), true),
    ("printing", mark("Printing"), true),
    ("about", mark("About"), true),
];
/// The quick panels `--panel` accepts and the shell is willing to build. The
/// desktop shell validates a name it received over D-Bus against this list and
/// standalone Settings validates its own command line, so both processes have
/// to agree on what a panel is.
pub const QUICK_PANELS: [&str; 4] = ["network", "bluetooth", "sound", "power"];

/// The panel a request names, resolved to the name the shell builds it under.
/// `sound` is the panel's name and `audio` is the id of the page with the same
/// contents, and both spellings are already in use — `--page audio` works, so
/// `--panel audio` failing is a difference without a reason. Every caller that
/// validates a name (the command line, the D-Bus method, the shell's own opener)
/// goes through here so the two vocabularies cannot drift again.
pub fn quick_panel(name: &str) -> Option<&'static str> {
    let name = match name {
        "audio" => "sound",
        other => other,
    };
    QUICK_PANELS.into_iter().find(|panel| *panel == name)
}
fn init_controls() {
    adw::init().expect("initialize libadwaita");
    gio::resources_register_include!("quick-icons.gresource").expect("Quick Settings icons");
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::IconTheme::for_display(&display).add_resource_path("/org/uflinux/Quick/icons");
    }
    widgets::apply_color_scheme(settings_core::theme::effective(
        settings_core::theme::settings().as_ref(),
    ));
}

pub fn run() {
    let began = Instant::now();
    let application = gtk::Application::builder()
        .application_id("org.uflinux.Settings")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let controller: Rc<RefCell<Option<Rc<App>>>> = Rc::new(RefCell::new(None));
    let slot = controller.clone();
    application.connect_startup(move |application| {
        init_controls();
        let css = gtk::CssProvider::new();
        #[cfg(uflinux_adwaita)]
        let style = concat!(
            include_str!("setup.css"),
            include_str!("../app/src/settings.css")
        );
        #[cfg(not(uflinux_adwaita))]
        let style = "";
        css.load_from_string(&format!(
            "{}\n{}\n{style}",
            crate::popup::CSS,
            include_str!("style.css")
        ));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let app = Rc::new(App {
            application: application.clone(),
            state: RefCell::new(Snapshot::default()),
            agent: RefCell::new(None),
            authorization_active: Cell::new(false),
            eviction_pending: Cell::new(false),
            quick_operations: Cell::new(0),
            submenu_open: Cell::new(false),
            submenu_epoch: Cell::new(0),
            quick_confirmation: glib::WeakRef::new(),
            #[cfg(uflinux_adwaita)]
            destination: Cell::new(None),
            full: RefCell::new(None),
            #[cfg(uflinux_adwaita)]
            bluetooth_item: glib::WeakRef::new(),
            #[cfg(uflinux_adwaita)]
            haptics_item: glib::WeakRef::new(),
            #[cfg(uflinux_adwaita)]
            search_entry: glib::WeakRef::new(),
            #[cfg(not(uflinux_adwaita))]
            searched: Rc::new(std::cell::LazyCell::new(search_index::index)),
            quick: RefCell::new(None),
            stack: RefCell::new(None),
            built: RefCell::new(Vec::new()),
            building: RefCell::new(None),
            chrome_bindings: RefCell::new(Vec::new()),
            quick_bindings: RefCell::new(Vec::new()),
            spinners: RefCell::new(Vec::new()),
            writes: Cell::new(0),
            banner: RefCell::new(Vec::new()),
            quick_output: RefCell::new(String::new()),
            quick_panel: RefCell::new(String::new()),
            started: began,
            auth_id: Cell::new(0),
            quick_auth: RefCell::new(None),
            auth_window: RefCell::new(None),
            haptics_prompt: RefCell::new(None),
            activation: Cell::new(began),
            first_frame: Cell::new(true),
            loaded: Cell::new(false),
            bluetooth_send: RefCell::new(None),
            bluetooth_device: Default::default(),
            network_connection: Default::default(),
            desktop_mode: false,
            network_addresses: Default::default(),
            desktop_quicks: RefCell::new(std::collections::HashMap::new()),
            desktop_monitor: RefCell::new(None),
            desktop_ddc_discovered: Cell::new(false),
            subscriptions: RefCell::new(Vec::new()),
            agent_request: RefCell::new(None),
            background_request: RefCell::new(None),
            local_action: RefCell::new(None),
        });
        let action = gio::SimpleAction::new("close-quick", None);
        let weak = Rc::downgrade(&app);
        action.connect_activate(move |_, _| {
            if let Some(app) = weak.upgrade() {
                let window = app.quick.borrow_mut().take();
                if let Some(window) = window {
                    window.close();
                }
                app.quick_bindings.borrow_mut().clear();
            }
        });
        application.add_action(&action);
        app.connect();
        slot.replace(Some(app));
    });
    let slot = controller.clone();
    application.connect_command_line(move |_, line| {
        let Some(app) = slot.borrow().clone() else {
            return glib::ExitCode::FAILURE;
        };
        app.activation.set(Instant::now());
        let args = line
            .arguments()
            .iter()
            .map(|s| s.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        let value = |key: &str| {
            args.iter()
                .position(|s| s == key)
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        if args.get(1).map(String::as_str) == Some("--bluetooth-send") && args.len() > 2 {
            app.open_page("bluetooth");
            if app.loaded.get() {
                pages::bluetooth::send(&app, args[2..].to_vec());
            } else {
                app.bluetooth_send.replace(Some(args[2..].to_vec()));
            }
        } else if let Some(path) = value("--bluetooth-device") {
            app.open_bluetooth_device(&path);
        } else if let Some(path) = value("--network-connection") {
            app.open_network_connection(&path);
        } else if args.iter().any(|s| s == "--quick-settings") || value("--panel").is_some() {
            let asked = value("--panel").unwrap_or_else(|| "network".into());
            let Some(panel) = quick_panel(&asked) else {
                eprintln!("Unknown panel: {asked}");
                return glib::ExitCode::FAILURE;
            };
            app.open_quick(value("--output").unwrap_or_default(), panel);
        } else if value("--network-auth").is_some() {
            if app.parent().is_none() {
                app.open_quick(String::new(), "network");
            }
            app.show_auth();
        } else {
            let page = value("--page").unwrap_or_else(|| "network".into());
            app.open_page(&page);
            #[cfg(uflinux_adwaita)]
            if let Some(target) = value("--target")
                && let Some(dest) = search_index::index()
                    .into_iter()
                    .map(|e| e.destination)
                    .find(|d| d.page == page && d.target == target)
            {
                app.destination.set(Some(dest));
                crate::search::reveal(&app);
            }
        }
        glib::ExitCode::SUCCESS
    });
    let slot = controller.clone();
    application.connect_activate(move |_| {
        if let Some(app) = slot.borrow().clone() {
            // A second launch (a launcher icon, `gio open`) must not move the user
            // off the page they are reading. Raise the window that already exists;
            // only choose a page when there is no window yet.
            let open = app.full.borrow().clone();
            match open {
                Some(window) => {
                    widgets::show_full_page(&window);
                    window.present();
                    app.close_start();
                }
                None => app.open_page("network"),
            }
        }
    });
    application.run();
    controller.borrow_mut().take();
}
/// What a write that succeeded says, when the page it came from shows no answer
/// of its own. Everything not listed here refreshes from the service's snapshot,
/// which is the answer; a toast on top of it would only be noise.
fn confirmation(action: &Action) -> Option<&'static str> {
    use Action::*;
    match action {
        SetPowerProfile { .. } => Some(mark("Power mode saved")),
        SetProfile { .. } => Some(mark("Device profile saved")),
        SetAppearance { .. } => Some(mark("Appearance saved")),
        SetScreenCapture { .. } => Some(mark("Recorder settings saved")),
        System {
            operation: SystemAction::SetTimezone { .. },
        } => Some(mark("Time zone updated")),
        System {
            operation: SystemAction::SetTime { .. },
        } => Some(mark("Clock updated")),
        System {
            operation: SystemAction::SetMitigations { .. },
        } => Some(mark("Kernel mitigations updated")),
        System {
            operation: SystemAction::SetBootMenu { .. },
        } => Some(mark("Boot menu updated")),
        _ => None,
    }
}

impl App {
    /// Create quick controls inside the desktop's GTK process. Full Settings
    /// remains an independently launched application.
    pub fn for_desktop(application: &gtk::Application) -> Rc<Self> {
        init_controls();
        let began = Instant::now();
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let app = Rc::new(Self {
            application: application.clone(),
            state: RefCell::new(Snapshot::default()),
            agent: RefCell::new(None),
            authorization_active: Cell::new(false),
            eviction_pending: Cell::new(false),
            quick_operations: Cell::new(0),
            submenu_open: Cell::new(false),
            submenu_epoch: Cell::new(0),
            quick_confirmation: glib::WeakRef::new(),
            #[cfg(uflinux_adwaita)]
            destination: Cell::new(None),
            full: RefCell::new(None),
            #[cfg(uflinux_adwaita)]
            bluetooth_item: glib::WeakRef::new(),
            #[cfg(uflinux_adwaita)]
            haptics_item: glib::WeakRef::new(),
            #[cfg(uflinux_adwaita)]
            search_entry: glib::WeakRef::new(),
            #[cfg(not(uflinux_adwaita))]
            searched: Rc::new(std::cell::LazyCell::new(search_index::index)),
            quick: RefCell::new(None),
            stack: RefCell::new(None),
            built: RefCell::new(Vec::new()),
            building: RefCell::new(None),
            chrome_bindings: RefCell::new(Vec::new()),
            quick_bindings: RefCell::new(Vec::new()),
            spinners: RefCell::new(Vec::new()),
            writes: Cell::new(0),
            banner: RefCell::new(Vec::new()),
            quick_output: RefCell::new(String::new()),
            quick_panel: RefCell::new(String::new()),
            started: began,
            auth_id: Cell::new(0),
            quick_auth: RefCell::new(None),
            auth_window: RefCell::new(None),
            haptics_prompt: RefCell::new(None),
            activation: Cell::new(began),
            first_frame: Cell::new(true),
            loaded: Cell::new(false),
            bluetooth_send: RefCell::new(None),
            bluetooth_device: Default::default(),
            network_connection: Default::default(),
            desktop_mode: true,
            network_addresses: Default::default(),
            desktop_quicks: RefCell::new(std::collections::HashMap::new()),
            desktop_monitor: RefCell::new(None),
            desktop_ddc_discovered: Cell::new(false),
            subscriptions: RefCell::new(Vec::new()),
            agent_request: RefCell::new(None),
            background_request: RefCell::new(None),
            local_action: RefCell::new(None),
        });
        app
    }

    /// Ask the host process to register an authorization agent. Standalone
    /// Settings activates the desktop service itself, so it has no hook.
    fn request_agent(&self) {
        if let Some(request) = self.agent_request.borrow().as_ref() {
            request();
        }
    }

    /// The appearance the service last published, for the desktop's wallpaper.
    pub fn appearance(&self) -> Appearance {
        self.state.borrow().appearance.clone()
    }

    pub fn hide_quick(self: &Rc<Self>) {
        let window = self.quick.borrow_mut().take();
        if let Some(window) = window {
            self.dismiss_quick_confirmation();
            if self.desktop_mode {
                window.set_visible(false);
                self.park_quick();
                if *self.quick_panel.borrow() == "network" {
                    let request = self
                        .state
                        .borrow()
                        .network
                        .authentication
                        .as_ref()
                        .map(|request| request.id);
                    if let Some(id) = request {
                        self.execute(Action::AuthCancel { id }, None);
                    }
                }
                if let Some(area) = self.quick_auth.borrow().as_ref() {
                    widgets::clear(area);
                }
                self.auth_id.set(0);
                self.submenu_open.set(false);
                self.submenu_epoch
                    .set(self.submenu_epoch.get().wrapping_add(1));
                if let Some((monitor, id)) = self.desktop_monitor.borrow_mut().take() {
                    monitor.disconnect(id);
                }
            } else {
                window.close();
            }
        }
    }

    pub fn quick_window(&self) -> Option<gtk::ApplicationWindow> {
        self.quick
            .borrow()
            .as_ref()
            .filter(|w| w.is_visible())
            .cloned()
    }

    fn dismiss_quick_confirmation(&self) {
        if let Some(dialog) = self.quick_confirmation.upgrade() {
            self.quick_confirmation.set(None);
            dialog.close();
        }
    }

    pub fn quick_details(&self) -> Option<(String, String)> {
        self.quick_window().map(|_| {
            (
                self.quick_panel.borrow().clone(),
                self.quick_output.borrow().clone(),
            )
        })
    }

    pub fn release_agent_if_desktop(&self) {}
    pub fn parent(&self) -> Option<gtk::Window> {
        self.quick
            .borrow()
            .as_ref()
            .map(|w| w.clone().upcast())
            .or_else(|| self.full.borrow().as_ref().map(|w| w.clone().upcast()))
    }
    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move{
        let Some(app)=weak.upgrade()else{return;};
        match gio::bus_get_future(gio::BusType::Session).await{
            Ok(connection)=>{
                let weak=Rc::downgrade(&app);let changed = connection.subscribe_to_signal(Some(SESSION_NAME),Some(SESSION_NAME),Some("Changed"),Some(SESSION_PATH),None,gio::DBusSignalFlags::NONE,move |gio::DBusSignalRef { parameters, .. }|{
                    if let Some(app)=weak.upgrade(){if let Some((raw,))=parameters.get::<(String,)>(){app.update(&raw);}}
                });
                let weak = Rc::downgrade(&app);
                let owner = connection.subscribe_to_signal(Some("org.freedesktop.DBus"), Some("org.freedesktop.DBus"), Some("NameOwnerChanged"), Some("/org/freedesktop/DBus"), Some(SESSION_NAME), gio::DBusSignalFlags::NONE, move |gio::DBusSignalRef { parameters, .. }| {
                    let Some((name, _, owner)) = parameters.get::<(String, String, String)>() else { return };
                    if name != SESSION_NAME { return; }
                    if let Some(app) = weak.upgrade() {
                        if owner.is_empty() {
                            app.desktop_ddc_discovered.set(false);
                            if let Ok(raw) = serde_json::to_string(&Snapshot::default()) { app.update(&raw); }
                            app.error(mark("The settings service is unavailable."));
                        } else {
                            let weak = Rc::downgrade(&app);
                            glib::MainContext::default().spawn_local(async move {
                                if let (Some(app), Ok(raw)) = (weak.upgrade(), bus::session("GetCachedState", None).await) {
                                    app.update(&raw);
                                }
                            });
                        }
                    }
                });
                app.subscriptions.replace(vec![changed, owner]);
                // A single transient bus failure here used to leave the window
                // on the empty startup snapshot until some later Changed
                // signal arrived, so retry briefly before showing the banner.
                let mut loaded=None;
                for attempt in 0..5u64{
                    match bus::session("GetCachedState",None).await{
                        Ok(raw)=>{loaded=Some(raw);break;}
                        Err(_)=>{let _=glib::timeout_future(std::time::Duration::from_millis(200*(attempt+1))).await;}
                    }
                }
                match loaded{Some(raw)=>{app.update(&raw);},None=>app.error(mark("The settings service could not start. Check the session D-Bus and service package."))}
            }
            Err(_)=>app.error(mark("No user D-Bus session is available")),
        }
    });
    }
    fn update(self: &Rc<Self>, raw: &str) {
        let Ok(state) = serde_json::from_str::<Snapshot>(raw) else {
            return;
        };
        self.receive_snapshot(&state);
    }

    pub fn receive_snapshot(self: &Rc<Self>, state: &Snapshot) {
        let previous = self.state.replace(state.clone());
        #[cfg(uflinux_adwaita)]
        crate::search::refresh_availability(self, &previous.displays, &state.displays);
        if !self.loaded.get() || previous.appearance.color_scheme != state.appearance.color_scheme {
            widgets::apply_color_scheme(&state.appearance.color_scheme);
        }
        if !self.loaded.get()
            || previous.theme.choice != state.theme.choice
            || previous.high_contrast != state.high_contrast
            || previous.glass_available != state.glass_available
            || previous.appearance.color_scheme != state.appearance.color_scheme
        {
            #[cfg(uflinux_adwaita)]
            ACCENT.set(
                (!state.high_contrast && !state.theme.choice.stock()).then(|| {
                    let [r, g, b] = state
                        .theme
                        .choice
                        .palette(state.appearance.color_scheme != theme::LIGHT)
                        .accent
                        .rgb();
                    gtk::gdk::RGBA::new(r as f32, g as f32, b as f32, 1.)
                }),
            );
            live_theme::apply(
                &state.theme.choice,
                state.appearance.color_scheme != theme::LIGHT,
                state.glass_available,
                false,
                state.high_contrast,
            );
        }
        if (!self.loaded.get()
            || previous.appearance.font_rendering != state.appearance.font_rendering)
            && let Some(settings) = gtk::Settings::default()
        {
            settings.set_gtk_hint_font_metrics(
                state.appearance.font_rendering == FontRenderingPreset::Sharp,
            );
        }
        if self.desktop_mode && (!self.loaded.get() || previous.appearance != state.appearance) {
            if let Some(request) = self.background_request.borrow().as_ref() {
                request();
            }
        }
        #[cfg(uflinux_adwaita)]
        if let Some(item) = self.bluetooth_item.upgrade() {
            use adw::prelude::SidebarItemExt;
            if !self.loaded.get() || previous.bluetooth.available != state.bluetooth.available {
                item.set_visible(state.bluetooth.available);
            }
        }
        #[cfg(uflinux_adwaita)]
        if !self.loaded.get() || previous.haptics.visible() != state.haptics.visible() {
            use adw::prelude::SidebarItemExt;
            if let Some(item) = self.haptics_item.upgrade() {
                item.set_visible(state.haptics.visible());
            }
            if !state.haptics.visible()
                && let Some(stack) = self.stack.borrow().as_ref()
                && stack.visible_child_name().as_deref() == Some("haptics")
            {
                stack.set_visible_child_name(if state.bluetooth.available {
                    "bluetooth"
                } else {
                    "network"
                });
            }
            if let Some(entry) = self.search_entry.upgrade()
                && !entry.text().is_empty()
            {
                entry.emit_by_name::<()>("changed", &[]);
            }
        }
        let first = !self.loaded.replace(true);
        if first {
            let page = self
                .stack
                .borrow()
                .as_ref()
                .and_then(|s| s.visible_child_name());
            if let Some(page) = page {
                self.build_page(&page);
            }
            if let Some(files) = self.bluetooth_send.take() {
                pages::bluetooth::send(self, files);
            }
        }
        if let Some(path) = self.bluetooth_device.take() {
            pages::bluetooth::show_detail(self, &path);
        }
        // Every built page is dispatched on its own, and its list is taken out of the
        // cell before any of it runs: a callback can open a subpage or ask for a page to
        // be rebuilt, and that reaches into this same cache.
        for page in self.built_names() {
            let mut previous = self.take_full_bindings(&page);
            previous.retain(|callback| callback(state));
            self.restore_full_bindings(&page, previous);
        }
        if let Some(path) = self.network_connection.take() {
            self.show_network_connection(&path);
        }
        let mut chrome = self.chrome_bindings.take();
        chrome.retain(|callback| callback(state));
        self.chrome_bindings.borrow_mut().extend(chrome);
        self.refresh_quick_bindings(state);
        self.error(state.error.as_deref().unwrap_or_default());
        if self.desktop_mode {
            pages::haptics::sync_approval(self, &state.haptics);
        }
        if state.network.authentication.is_some() {
            // Answering the request can require polkit, so the agent has to be
            // registered before the passphrase is submitted.
            if self.desktop_mode {
                self.request_agent();
                self.show_auth();
            }
        } else {
            self.auth_id.set(0);
            if let Some(area) = &*self.quick_auth.borrow() {
                widgets::clear(area);
            }
            if let Some(window) = self.auth_window.borrow_mut().take() {
                window.destroy();
            }
        }
    }
    pub(crate) fn refresh_quick_bindings(&self, state: &Snapshot) {
        let mut bindings = self.quick_bindings.take();
        bindings.retain(|callback| callback(state));
        self.quick_bindings.borrow_mut().extend(bindings);
    }

    pub(crate) fn watch_network_addresses(self: &Rc<Self>, panel: &gtk::Box) {
        if self.desktop_mode {
            self.network_addresses
                .get_or_init(|| pages::network_addresses::Watch::new(self))
                .bind(self, panel);
        }
    }

    /// The pages whose widgets are alive, in cache order.
    fn built_names(&self) -> Vec<String> {
        self.built
            .borrow()
            .iter()
            .map(|built| built.page.clone())
            .collect()
    }

    /// The page a full-window callback belongs to: the one being built, or, for a
    /// subpage opened from a button rather than from a page builder, the one on screen.
    fn full_owner(&self) -> String {
        let building = self.building.borrow().clone();
        building
            .or_else(|| {
                self.stack
                    .borrow()
                    .as_ref()
                    .and_then(|stack| stack.visible_child_name().map(String::from))
            })
            .unwrap_or_default()
    }

    /// How many callbacks the owner has, so a subpage can take back the ones it added.
    #[cfg(uflinux_adwaita)]
    fn full_len(&self, owner: &str) -> usize {
        match self.built.borrow().iter().find(|built| built.page == owner) {
            Some(built) => built.bindings.len(),
            None => self.chrome_bindings.borrow().len(),
        }
    }

    fn push_full(&self, owner: &str, callback: Binding) {
        match self
            .built
            .borrow_mut()
            .iter_mut()
            .find(|built| built.page == owner)
        {
            Some(built) => built.bindings.push(callback),
            None => self.chrome_bindings.borrow_mut().push(callback),
        }
    }

    /// The owner's callbacks from `start` on, leaving the earlier ones where they are.
    #[cfg(uflinux_adwaita)]
    fn take_full(&self, owner: &str, start: usize) -> Vec<Binding> {
        match self
            .built
            .borrow_mut()
            .iter_mut()
            .find(|built| built.page == owner)
        {
            Some(built) => built.bindings.split_off(start),
            None => self.chrome_bindings.borrow_mut().split_off(start),
        }
    }

    fn take_full_bindings(&self, page: &str) -> Vec<Binding> {
        match self
            .built
            .borrow_mut()
            .iter_mut()
            .find(|built| built.page == page)
        {
            Some(built) => std::mem::take(&mut built.bindings),
            None => Vec::new(),
        }
    }

    /// Put a page's callbacks back, unless the dispatch that held them evicted or
    /// rebuilt the page: then their widgets are gone and so are they.
    fn restore_full_bindings(&self, page: &str, bindings: Vec<Binding>) {
        if let Some(built) = self
            .built
            .borrow_mut()
            .iter_mut()
            .find(|built| built.page == page)
        {
            built.bindings.extend(bindings);
        }
    }

    /// Keep a subpage's subscriptions alive only while it is on the
    /// navigation stack. Pop releases closures even before the next snapshot.
    #[cfg(uflinux_adwaita)]
    pub fn bind_subpage(&self, page: &adw::NavigationPage, build: impl FnOnce()) {
        let owner = self.full_owner();
        let start = self.full_len(&owner);
        build();
        let callbacks = self.take_full(&owner, start);
        if callbacks.is_empty() {
            return;
        }
        let owned = Rc::new(RefCell::new(callbacks));
        let weak = Rc::downgrade(&owned);
        page.connect_destroy(move |_| owned.borrow_mut().clear());
        self.push_full(
            &owner,
            Box::new(move |state| {
                let Some(callbacks) = weak.upgrade() else {
                    return false;
                };
                callbacks.borrow_mut().retain(|callback| callback(state));
                true
            }),
        );
    }

    pub fn bind_for(
        self: &Rc<Self>,
        surface: Surface,
        widget: &impl IsA<gtk::Widget>,
        callback: impl Fn(&Snapshot) + 'static,
    ) {
        callback(&self.state.borrow());
        let target = widget.as_ref().downgrade();
        let callback: Binding = Box::new(move |s| {
            let Some(widget) = target.upgrade() else {
                return false;
            };
            if matches!(surface, Surface::Quick)
                && widget
                    .root()
                    .and_downcast::<gtk::Window>()
                    .is_some_and(|w| !w.is_visible())
            {
                return true;
            }
            callback(s);
            true
        });
        match surface {
            Surface::Full => {
                let owner = self.full_owner();
                self.push_full(&owner, callback);
            }
            Surface::Quick => self.quick_bindings.borrow_mut().push(callback),
        };
    }
    pub fn error(&self, message: &str) {
        // The service answers in English; a failure strip is text the user reads, so it goes
        // through the catalogue like any other label.
        let message = widgets::tr(bus::error_message(message));
        self.banner.borrow_mut().retain(|banner| {
            banner.set_message(&message);
            banner.is_alive()
        });
    }
    /// Confirmation of a write, on the surface the user is looking at. Only the
    /// actions whose result is not on the page get one: everywhere else the page
    /// refreshes from the service's own snapshot, and a toast on every switch
    /// would be noise over an answer the user can already see.
    ///
    /// `origin` is the control the action came from. Its window takes the toast when
    /// it can carry one, so a confirmation for a write started inside a dialog is not
    /// left behind that dialog; with no origin, or from a surface that has no toast
    /// overlay at all, the main window is used, and failing that the message strip.
    pub fn toast_from(&self, origin: Option<&gtk::Window>, message: &str) {
        if widgets::toast(origin, message) {
            return;
        }
        if let Some(window) = &*self.full.borrow() {
            if widgets::toast(Some(window), message) {
                return;
            }
        }
        self.note(message);
    }
    pub fn toast(&self, message: &str) {
        self.toast_from(None, message);
    }
    /// A sentence on the strip that carries failures, which is the only surface the
    /// resident shell has. A write with no confirmation anywhere reads as a write
    /// that did not happen, and a decision left hanging reads the same way.
    pub fn note(&self, message: &str) {
        let message = widgets::tr(message);
        self.banner.borrow_mut().retain(|banner| {
            banner.set_note(&message);
            banner.is_alive()
        });
    }
    pub(crate) async fn network_request(&self, action: Action) -> Result<serde_json::Value> {
        bus::execute(&action).await
    }

    pub fn execute(self: &Rc<Self>, action: Action, button: Option<gtk::Widget>) {
        self.execute_with_completion(action, button, |_, _| {});
    }

    /// Background reads never need an authorization agent or a global banner.
    pub(crate) fn refresh_quick(&self, action: Action, done: impl FnOnce(Result<()>) + 'static) {
        let local = self.local_action.borrow().clone();
        glib::MainContext::default().spawn_local(async move {
            let result = match local {
                Some(execute) => execute(action).await,
                None => bus::execute(&action).await,
            };
            done(result.map(|_| ()));
        });
    }

    pub(crate) fn execute_with_completion(
        self: &Rc<Self>,
        action: Action,
        button: Option<gtk::Widget>,
        done: impl FnOnce(&Rc<Self>, bool) + 'static,
    ) {
        self.execute_with_reply(action, button, move |app, result| done(app, result.is_ok()));
    }

    pub(crate) fn execute_with_reply(
        self: &Rc<Self>,
        action: Action,
        button: Option<gtk::Widget>,
        done: impl FnOnce(&Rc<Self>, Result<serde_json::Value>) + 'static,
    ) {
        if let Some(widget) = &button {
            widget.set_sensitive(false);
            // Insensitive alone reads as a control the user cannot reach. Busy
            // is what tells an AT that the answer is still coming.
            widget.update_state(&[gtk::accessible::State::Busy(true)]);
        }
        self.write_started();
        let weak = Rc::downgrade(self);
        let desktop_mode = self.desktop_mode;
        let local = self.local_action.borrow().clone();
        if desktop_mode {
            self.quick_operations.set(self.quick_operations.get() + 1);
            self.request_agent();
        }
        glib::MainContext::default().spawn_local(async move {
            let result = async {
                if let Some(execute) = local {
                    return execute(action.clone()).await;
                }
                if !desktop_mode && !matches!(action, Action::SetLocalization { .. }) {
                    let connection = gio::bus_get_future(gio::BusType::Session)
                        .await
                        .map_err(|error| error.to_string())?;
                    connection
                        .call_future(
                            Some("org.freedesktop.DBus"),
                            "/org/freedesktop/DBus",
                            "org.freedesktop.DBus",
                            "StartServiceByName",
                            Some(&("org.uflinux.Desktop", 0u32).to_variant()),
                            None,
                            gio::DBusCallFlags::NONE,
                            5000,
                        )
                        .await
                        .map_err(|error| {
                            widgets::tr("Could not start desktop authorization agent: {error}")
                                .replace("{error}", &error.to_string())
                        })?;
                }
                bus::execute(&action).await
            }
            .await;
            // The surface the user acted in, taken while the control is still there.
            let origin = button
                .as_ref()
                .and_then(|widget| widget.root().and_downcast::<gtk::Window>());
            if let Some(widget) = button {
                widget.set_sensitive(true);
                widget.update_state(&[gtk::accessible::State::Busy(false)]);
            }
            if let Some(app) = weak.upgrade() {
                app.write_finished();
                if desktop_mode {
                    app.quick_operations.set(app.quick_operations.get() - 1);
                }
                match &result {
                    Err(error) => app.error(error),
                    Ok(value) => {
                        // Quick Settings already shows the selected profile. A success
                        // banner would shift the controls during consecutive changes.
                        if let Some(message) = confirmation(&action)
                            && !(matches!(action, Action::SetPowerProfile { .. })
                                && app.quick_window().is_some())
                        {
                            app.toast_from(origin.as_ref(), message);
                        }
                        if matches!(action, Action::ApplyDisplays { .. }) {
                            if let Some(id) = value.get("id").and_then(|v| v.as_u64()) {
                                pages::display_confirmation(&app, id);
                            }
                        }
                    }
                }
                done(&app, result);
            }
        });
    }
    fn launch_settings(self: &Rc<Self>, args: [&str; 2]) {
        self.hide_quick();
        match std::process::Command::new("uflinux-settings")
            .args(args)
            .spawn()
        {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(error) => self.error(
                &widgets::tr("Could not open Settings: {error}")
                    .replace("{error}", &error.to_string()),
            ),
        }
    }
    pub fn open_bluetooth_device(self: &Rc<Self>, path: &str) {
        if validate::bluetooth_device(path).is_err() {
            return;
        }
        if self.desktop_mode {
            self.launch_settings(["--bluetooth-device", path]);
            return;
        }
        self.open_page("bluetooth");
        if self.loaded.get() {
            pages::bluetooth::show_detail(self, path);
        } else {
            self.bluetooth_device.replace(Some(path.into()));
        }
    }
    pub fn open_network_connection(self: &Rc<Self>, path: &str) {
        if validate::service(path).is_err() {
            return;
        }
        if self.desktop_mode {
            self.launch_settings(["--network-connection", path]);
            return;
        }
        self.open_page("network");
        if self.loaded.get() {
            self.show_network_connection(path);
        } else {
            self.network_connection.replace(Some(path.into()));
        }
    }
    fn show_network_connection(self: &Rc<Self>, path: &str) {
        let service = self
            .state
            .borrow()
            .network
            .services
            .iter()
            .find(|service| service.path == path)
            .cloned();
        let Some(service) = service else {
            self.toast(mark("The connection is no longer available"));
            return;
        };
        #[cfg(uflinux_adwaita)]
        if let Some(page) = self
            .stack
            .borrow()
            .as_ref()
            .and_then(|s| s.child_by_name("network"))
            && let Some(tabs) = widgets::find_widget::<adw::ViewStack>(&page)
            && let Some(tab) = tabs.child_by_name(&service.kind)
            && tabs.page(&tab).is_visible()
        {
            tabs.set_visible_child(&tab);
        }
        pages::configure_network_connection(self, service);
    }
    pub fn open_page(self: &Rc<Self>, page: &str) {
        let page = if page == "mouse" {
            "pointing-devices"
        } else {
            page
        };
        if page == "haptics" && self.loaded.get() && !self.state.borrow().haptics.visible() {
            return;
        }
        if self.desktop_mode {
            self.launch_settings(["--page", page]);
            return;
        }
        self.network_connection.take();
        let quick = self.quick.borrow_mut().take();
        if let Some(window) = quick {
            window.close();
        }
        #[cfg(uflinux_adwaita)]
        let nvidia_link = page == "nvidia";
        let page = if page == "nvidia" { "graphics" } else { page };
        let page = if PAGES.iter().any(|p| p.0 == page) {
            page
        } else {
            "network"
        };
        #[cfg(uflinux_adwaita)]
        self.destination.set(None);
        if self.full.borrow().is_none() {
            self.create_full(page);
        }
        if let Some(stack) = &*self.stack.borrow() {
            stack.set_visible_child_name(page);
        }
        if let Some(window) = &*self.full.borrow() {
            widgets::show_full_page(window);
            window.present();
        }
        #[cfg(uflinux_adwaita)]
        if nvidia_link {
            self.destination.set(Some(search_index::Destination {
                page: "graphics",
                target: "nvidia",
            }));
            crate::search::reveal(self);
        }
        self.close_start();
    }
    fn create_full(self: &Rc<Self>, page: &str) {
        let shell = widgets::full_window(self);
        self.stack.replace(Some(shell.stack.clone()));
        self.full.replace(Some(shell.window.clone()));
        self.banner.borrow_mut().push(shell.banner);
        if shell.stack.visible_child_name().as_deref() == Some(page) {
            self.build_page(page);
        }
        self.report_first_frame(&shell.window);
    }
    #[cfg(not(uflinux_adwaita))]
    /// The header's search field jumps to the best page the query matches. The
    /// Settings window's result list and this one read the same index and the same
    /// ranking, so the two interfaces cannot disagree about what a word means, and
    /// a query in the user's own language is matched against the label they are
    /// reading rather than the English text behind it.
    pub fn search_match(self: &Rc<Self>, query: &str) {
        use search_index::{DisplayTargets, rank};
        let entries = self.searched.clone();
        let found = rank(&entries, query);
        if found.is_empty() {
            return;
        }
        let state = self.state.borrow();
        let monitors = DisplayTargets::new(&state.displays);
        for index in found {
            let page = entries[index].destination.page;
            // A result on a page that cannot answer is not an answer, which is the
            // filter the result list applies row by row.
            if (state.haptics.visible() || page != "haptics")
                && (state.bluetooth.available || page != "bluetooth")
                && monitors.includes(entries[index].destination)
            {
                drop(state);
                self.open_page(page);
                return;
            }
        }
    }
    /// The window is gone: drop the pages it held and every binding with them.
    pub fn close_full(&self) {
        self.full.borrow_mut().take();
        self.network_connection.take();
        self.stack.borrow_mut().take();
        self.built.borrow_mut().clear();
        self.chrome_bindings.borrow_mut().clear();
        self.spinners.borrow_mut().clear();
        self.writes.set(0);
    }
    /// Register a window frame's in-flight indicator, shown while the shell waits for the
    /// daemon to answer a write.
    pub fn add_busy_indicator(&self, spinner: &gtk::Spinner) {
        spinner.set_visible(false);
        self.spinners.borrow_mut().push(spinner.clone());
    }
    /// Show every frame's spinner while any write is outstanding.
    fn write_started(&self) {
        self.writes.set(self.writes.get() + 1);
        for spinner in self.spinners.borrow().iter() {
            spinner.set_visible(true);
            spinner.start();
        }
    }
    fn write_finished(&self) {
        let outstanding = self.writes.get().saturating_sub(1);
        self.writes.set(outstanding);
        if outstanding == 0 {
            for spinner in self.spinners.borrow().iter() {
                spinner.stop();
                spinner.set_visible(false);
            }
        }
    }
    /// Show a page, building it if the cache does not hold it. A page the cache holds is
    /// left exactly as the user left it: its scroll position, its expanded row and the row
    /// under the cursor are the page, and the snapshot the service pushes keeps it current
    /// from here, so rebuilding it would throw away an answer to a question nobody asked.
    /// A page flagged in `PAGES` still asks the service for its own data on every entry.
    pub fn build_page(self: &Rc<Self>, page: &str) {
        self.show_page(page, false);
    }
    /// Show a page and build it again even if the cache holds it. For the one place that
    /// changes what a page *is* rather than what it shows: the monitor page, after a
    /// configuration was kept or reverted, has different widgets to make.
    pub fn rebuild_page(self: &Rc<Self>, page: &str) {
        self.show_page(page, true);
    }
    fn show_page(self: &Rc<Self>, page: &str, rebuild: bool) {
        let Some(stack) = self.stack.borrow().clone() else {
            return;
        };
        let Some(container) = stack.child_by_name(page).and_downcast::<gtk::Box>() else {
            return;
        };
        if !self.touch(page) || rebuild {
            // Take this page's callbacks out of the cache before rebuilding it: the ones
            // whose widgets are about to be destroyed go with the widgets, and a page
            // rebuilt from a button handler must not keep firing dead closures.
            self.drop_page(page);
            self.build_into(page, &container);
        }
        if !self.loaded.get() {
            return;
        }
        // A search result that names something inside a page is revealed whether the page
        // was just built or has been alive the whole time, which is what it was before the
        // cache existed, because before the cache every entry built the page.
        #[cfg(uflinux_adwaita)]
        crate::search::reveal(self);
        if PAGES.iter().any(|(id, _, refresh)| *refresh && *id == page) {
            // Graphics includes the driver's snapshot, which the service refreshes by this id.
            let page = if page == "graphics" { "nvidia" } else { page };
            self.execute(Action::RefreshPage { page: page.into() }, None);
        }
    }
    /// The first snapshot has not arrived: the page shows that it is waiting, and is not
    /// cached, because there is nothing in it to keep.
    fn build_into(self: &Rc<Self>, page: &str, container: &gtk::Box) {
        widgets::clear(container);
        let (content, scroller) = widgets::page_body();
        container.append(&scroller);
        if !self.loaded.get() && page != "ai" {
            content.add_css_class("loading");
            content.append(&widgets::description("Loading settings…"));
            return;
        }
        self.built.borrow_mut().insert(
            0,
            BuiltPage {
                page: page.into(),
                bindings: Vec::new(),
            },
        );
        self.building.replace(Some(page.into()));
        pages::build(self, page, &content);
        self.building.replace(None);
        self.evict();
    }
    /// Move a cached page to the front of the cache. False when it is not cached.
    fn touch(&self, page: &str) -> bool {
        let mut built = self.built.borrow_mut();
        let index = match built.iter().position(|entry| entry.page == page) {
            Some(index) => index,
            None => return false,
        };
        let entry = built.remove(index);
        built.insert(0, entry);
        true
    }
    /// Destroy one page's widgets and forget its callbacks.
    fn drop_page(&self, page: &str) {
        self.built.borrow_mut().retain(|built| built.page != page);
        if let Some(container) = self
            .stack
            .borrow()
            .as_ref()
            .and_then(|stack| stack.child_by_name(page).and_downcast::<gtk::Box>())
        {
            widgets::clear(&container);
        }
    }
    /// Tear down everything the cache no longer has room for, least recent first. The
    /// page on screen is always at the front of the cache, so it is never the victim.
    fn evict(&self) {
        loop {
            let victim = {
                let built = self.built.borrow();
                if built.len() <= PAGE_CACHE {
                    None
                } else {
                    built.last().map(|entry| entry.page.clone())
                }
            };
            match victim {
                Some(page) => self.drop_page(&page),
                None => return,
            }
        }
    }
    fn close_start(&self) {
        if self.desktop_mode {
            return;
        }
        remote_action("org.uflinux.Desktop", "/org/uflinux/Desktop", "hide");
    }
    fn quick_content(self: &Rc<Self>, panel: &str) -> gtk::Box {
        let content = widgets::column();
        content.add_css_class("quick");
        let (banner, strip) = widgets::error_banner();
        // A collapsed banner still occupies a row gap in GtkBox.
        strip
            .bind_property("revealed", &strip, "visible")
            .sync_create()
            .build();
        content.append(&strip);
        self.banner.borrow_mut().push(banner);
        pages::quick(self, &content, panel);
        content
    }

    pub fn open_quick(self: &Rc<Self>, output: String, panel: &str) {
        if self.desktop_mode {
            // The resident shell does not run Settings' command-line handler.
            self.activation.set(Instant::now());
            self.first_frame.set(false);
            self.open_desktop_quick(output, panel);
            return;
        }
        let previous = self.quick.borrow_mut().take();
        if let Some(window) = previous {
            self.dismiss_quick_confirmation();
            window.close();
            if *self.quick_output.borrow() == output && *self.quick_panel.borrow() == panel {
                return;
            }
        }
        self.quick_bindings.borrow_mut().clear();
        self.quick_output.replace(output.clone());
        self.quick_panel.replace(panel.to_string());
        let window = gtk::ApplicationWindow::builder()
            .application(&self.application)
            .title(widgets::tr(match panel {
                "bluetooth" => "Bluetooth",
                "sound" => "Sound",
                "power" => "Power",
                _ => "Network",
            }))
            .default_width(400)
            .resizable(false)
            .decorated(false)
            .build();
        self.close_start();
        window.add_css_class("uflinux-settings");
        window.add_css_class("status-shell");
        window.connect_realize(|window| {
            if window
                .renderer()
                .is_some_and(|renderer| renderer.is::<gtk::gsk::CairoRenderer>())
            {
                window.add_css_class("software-renderer");
            }
        });
        if gtk4_layer_shell::is_supported() {
            window.set_resizable(true);
            window.set_default_size(0, 0);
            window.init_layer_shell();
            window.set_namespace(Some("uflinux-status-menu"));
            window.set_layer(Layer::Overlay);
            window.set_exclusive_zone(-1);
            for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                window.set_anchor(edge, true);
            }
            window.set_keyboard_mode(KeyboardMode::OnDemand);
        }
        let monitor = crate::popup::select_monitor(&window, &output);
        let geometry = monitor.as_ref().map(|m| m.geometry());
        let available_height = geometry
            .map(|g| pages::panel_height(g.height(), panel == "power"))
            .unwrap_or(536);
        let available_width = geometry.map(|g| (g.width() - 16).max(200)).unwrap_or(400);
        if let Some(monitor) = monitor {
            let target = window.downgrade();
            let id = monitor.connect_invalidate(move |_| {
                if let Some(window) = target.upgrade() {
                    window.close();
                }
            });
            let id = RefCell::new(Some(id));
            window.connect_close_request(move |_| {
                if let Some(id) = id.borrow_mut().take() {
                    monitor.disconnect(id);
                }
                glib::Propagation::Proceed
            });
        }
        let root = gtk::Overlay::new();
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 0);
        empty.set_hexpand(true);
        empty.set_vexpand(true);
        root.set_child(Some(&empty));
        let content = self.quick_content(panel);
        let scroll = pages::quick_scroll(&content);
        scroll.set_max_content_height(available_height);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("uflinux-popup-card");
        card.set_halign(gtk::Align::End);
        card.set_valign(gtk::Align::End);
        card.set_margin_end(8);
        card.set_margin_start(8);
        let prefs = self.appearance().desktop;
        crate::popup::position(&card, &prefs, true);
        card.set_size_request(available_width.min(400), -1);
        card.append(&scroll);
        root.add_overlay(&card);
        window.set_child(Some(&root));
        if gtk4_layer_shell::is_supported() {
            window.connect_realize(move |window| {
                let prefs = prefs.clone();
                if let Some(surface) = window.surface() {
                    surface.connect_layout(move |surface, width, height| {
                        crate::popup::set_input_region(surface, width, height, &prefs, None);
                    });
                }
            });
            let gesture = gtk::GestureClick::new();
            gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
            let target = window.downgrade();
            let target_card = card.downgrade();
            let target_root = root.downgrade();
            gesture.connect_pressed(move |gesture, _, x, y| {
                if let (Some(card), Some(root)) = (target_card.upgrade(), target_root.upgrade()) {
                    if card.compute_bounds(&root).is_some_and(|r| {
                        r.contains_point(&gtk::graphene::Point::new(x as f32, y as f32))
                    }) {
                        gesture.set_state(gtk::EventSequenceState::Denied);
                    } else {
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        if let Some(window) = target.upgrade() {
                            window.close();
                        }
                    }
                }
            });
            root.add_controller(gesture);
        }
        let keys = gtk::EventControllerKey::new();
        let target = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                if let Some(window) = target.upgrade() {
                    window.close();
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);
        let active = Rc::new(Cell::new(false));
        let application = Rc::downgrade(self);
        let closing = Rc::new(Cell::new(false));
        let dismissing = closing.clone();
        let target = window.downgrade();
        window.connect_is_active_notify(move |window| {
            if window.is_active() {
                active.set(true);
            } else if active.get()
                && !dismissing.get()
                && !application.upgrade().is_some_and(|app| {
                    app.submenu_open.get() || app.quick_confirmation.upgrade().is_some()
                })
            {
                // GtkWindow destruction hides the window and can emit this
                // notification. Never recursively close it from its hide path.
                let target = target.clone();
                let closing = dismissing.clone();
                let application = application.clone();
                glib::idle_add_local_once(move || {
                    if let Some(window) = target.upgrade() {
                        if !closing.get()
                            && !application.upgrade().is_some_and(|app| {
                                app.authorization_active.get()
                                    || app.quick_confirmation.upgrade().is_some()
                            })
                            && !window.is_active()
                            && window.is_visible()
                        {
                            window.close();
                        }
                    }
                });
            }
        });
        let weak = Rc::downgrade(self);
        window.connect_close_request(move |_| {
            closing.set(true);
            if let Some(app) = weak.upgrade() {
                app.quick.borrow_mut().take();
                app.dismiss_quick_confirmation();
                app.quick_auth.borrow_mut().take();
                app.quick_bindings.borrow_mut().clear();
                app.submenu_open.set(false);
                app.submenu_epoch
                    .set(app.submenu_epoch.get().wrapping_add(1));
            }
            glib::Propagation::Proceed
        });
        self.quick.replace(Some(window.clone()));
        if panel == "network" && self.state.borrow().network.authentication.is_some() {
            self.auth_id.set(0);
            self.show_auth();
        }
        window.present();
        self.report_first_frame(&window);
        if panel == "power" {
            self.execute(
                Action::System {
                    operation: SystemAction::DdcDiscover {},
                },
                None,
            );
        }
    }
    pub fn frame_start(&self) -> Instant {
        if self.first_frame.replace(false) {
            self.started
        } else {
            self.activation.get()
        }
    }
    fn report_first_frame<W: IsA<gtk::Widget>>(self: &Rc<Self>, window: &W) {
        // An unavailable settings backend may never send the first snapshot.
        // Do not keep a frame clock ticking just for benchmark instrumentation.
        if std::env::var_os("UFLINUX_SETTINGS_BENCH").is_none() {
            return;
        }
        let began = self.frame_start();
        let panel = self.quick_panel.borrow().clone();
        let app = Rc::downgrade(self);
        window.add_tick_callback(move |window, _| {
            if !app.upgrade().is_some_and(|app| app.loaded.get()) {
                return glib::ControlFlow::Continue;
            }
            if let Some(clock) = window.frame_clock() {
                let token = Rc::new(RefCell::new(None));
                let target = token.clone();
                let panel = panel.clone();
                let id = clock.connect_after_paint(move |clock| {
                    eprintln!("UFLINUX_FIRST_FRAME_MS={}", began.elapsed().as_millis());
                    eprintln!(
                        "UFLINUX_QUICK_PAINT_US={} panel={}",
                        glib::monotonic_time(),
                        panel
                    );
                    if let Some(id) = target.borrow_mut().take() {
                        clock.disconnect(id);
                    }
                });
                token.replace(Some(id));
            }
            glib::ControlFlow::Break
        });
    }
    pub fn show_auth(self: &Rc<Self>) {
        let Some(request) = self.state.borrow().network.authentication.clone() else {
            return;
        };
        if self.auth_id.replace(request.id) == request.id {
            return;
        }
        if self.desktop_mode
            && (self.quick_window().is_none() || *self.quick_panel.borrow() != "network")
        {
            self.application
                .activate_action("panel", Some(&("network", "").to_variant()));
        }
        pages::network_auth(self, request);
    }
}

// NO_AUTO_START avoids starting the other application just to dismiss it.
fn remote_action(name: &'static str, path: &'static str, action: &'static str) {
    use glib::variant::ToVariant;
    glib::MainContext::default().spawn_local(async move {
        if let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await {
            let parameters = (
                action,
                Vec::<glib::Variant>::new(),
                std::collections::HashMap::<String, glib::Variant>::new(),
            )
                .to_variant();
            let _ = bus
                .call_future(
                    Some(name),
                    path,
                    "org.gtk.Actions",
                    "Activate",
                    Some(&parameters),
                    None,
                    gio::DBusCallFlags::NO_AUTO_START,
                    1000,
                )
                .await;
        }
    });
}

include!("desktop_quick.rs");
