use crate::{auth, background::Background, menu::Menu, panel::Panel};
use glib::variant::ToVariant;
use gtk::prelude::*;
use std::{cell::RefCell, rc::Rc, time::Instant};

/// Hand freed popup memory back to the kernel. Only GNU libc keeps freed
/// allocations mapped, and Alpine's musl has no equivalent, so this is a no-op
/// there rather than an emulated one.
#[cfg(target_env = "gnu")]
fn trim_allocator() {
    unsafe { libc::malloc_trim(0) };
}

#[cfg(not(target_env = "gnu"))]
fn trim_allocator() {}

/// Keep the resident heap small. Popup trees are the largest allocations this
/// process makes and they come and go, so a low trim threshold and a small
/// arena cap both reduce the anonymous memory the process keeps mapped.
fn tune_allocator() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 * 1024);
    }
}

pub struct App {
    pub application: gtk::Application,
    pub agent: RefCell<Option<auth::Agent>>,
    pub authorization_active: std::cell::Cell<bool>,
    menu: RefCell<Option<Rc<Menu>>>,
    panel: RefCell<Option<Rc<Panel>>>,
    background: RefCell<Option<Rc<Background>>>,
    pub quick: Rc<settings_ui::app::App>,
    pub refresh: Rc<crate::login_refresh::Refresh>,
    pub notifications: Rc<crate::notifications::Center>,
    portal: RefCell<Option<uflinux_portal::Service>>,
    session_settings: RefCell<Option<Rc<uflinux_settings_daemon::Session>>>,
    activation: RefCell<Instant>,
    output: RefCell<String>,
    clock_output: RefCell<Option<String>>,
    tray_output: RefCell<Option<String>>,
    task_output: RefCell<Option<String>>,
    quick_prepared: RefCell<std::collections::HashSet<String>>,
    trim_scheduled: Rc<std::cell::Cell<bool>>,
}

pub fn run() {
    tune_allocator();
    // GDK queries the Settings portal during startup. This process hosts that
    // service, so read the host settings directly and avoid self-activation.
    gtk::disable_portals();
    let application = gtk::Application::builder()
        .application_id("org.uflinux.Desktop")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let controller = Rc::new(RefCell::new(None::<Rc<App>>));
    let resident = Rc::new(RefCell::new(None));
    let hold = resident.clone();
    let slot = controller.clone();
    application.connect_startup(move |application| {
        hold.replace(Some(application.hold()));
        let css = gtk::CssProvider::new();
        css.load_from_string(&format!(
            "{}\n{}\n{}",
            crate::popup::CSS,
            include_str!("../../start-menu/src/style.css"),
            include_str!("panel.css")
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
            agent: RefCell::new(None),
            authorization_active: std::cell::Cell::new(false),
            session_settings: RefCell::new(None),
            menu: RefCell::new(None),
            panel: RefCell::new(None),
            background: RefCell::new(None),
            quick: settings_ui::app::App::for_desktop(application),
            refresh: Rc::default(),
            notifications: crate::notifications::Center::new(application),
            portal: RefCell::new(None),
            activation: RefCell::new(Instant::now()),
            output: RefCell::new(String::new()),
            clock_output: RefCell::new(None),
            tray_output: RefCell::new(None),
            task_output: RefCell::new(None),
            quick_prepared: RefCell::new(std::collections::HashSet::new()),
            trim_scheduled: Rc::new(std::cell::Cell::new(false)),
        });
        // Quick controls own their authorized actions, so they ask this process
        // to start the authorization agent instead of it being registered up
        // front for a session that may never authorize anything.
        let weak = Rc::downgrade(&app);
        app.quick.agent_request.replace(Some(Rc::new(move || {
            if let Some(app) = weak.upgrade() {
                app.ensure_agent();
            }
        })));
        let status = gio::SimpleAction::new_stateful(
            "status",
            None,
            &"{\"ready\":false,\"popup\":null,\"output\":null,\"background\":null}".to_variant(),
        );
        status.connect_change_state(|_, _| {});
        application.add_action(&status);
        app.menu.replace(Some(Menu::new(&app, String::new())));
        app.panel.replace(Some(Panel::new(&app)));
        // The wallpaper is drawn here rather than by a separate client, so the
        // appearance the service publishes has to reach these surfaces and the
        // surfaces have to exist before the first frame is asked for.
        let background = Background::new(application);
        // Monitor churn rebuilds the surfaces without a new appearance ever
        // arriving, so every change to them is a reason to report the state
        // again; otherwise what `--status` describes stays the one taken while
        // the output was gone.
        let weak = Rc::downgrade(&app);
        background.set_on_change(Rc::new(move || {
            if let Some(app) = weak.upgrade() {
                app.report_status();
            }
        }));
        app.background.replace(Some(background));
        let weak = Rc::downgrade(&app);
        app.quick.background_request.replace(Some(Rc::new(move || {
            if let Some(app) = weak.upgrade() {
                app.apply_appearance();
            }
        })));
        app.apply_appearance();
        let connection = application.dbus_connection();
        if let Some(connection) = &connection {
            if let Err(error) = app.notifications.register(connection) {
                eprintln!("uflinux-desktop notifications: {error}");
            }
        }
        let refresh = Rc::downgrade(&app.refresh);
        let shell = Rc::downgrade(&app);
        let weak = Rc::downgrade(&app.quick);
        glib::spawn_future_local(async move {
            let Some(connection) = connection else {
                if let Some(quick) = weak.upgrade() {
                    quick.error("No user D-Bus session is available");
                }
                return;
            };
            let on_change = weak.clone();
            let result = uflinux_settings_daemon::Session::start(
                connection,
                Some(Box::new(move |state| {
                    if let Some(refresh) = refresh.upgrade() {
                        refresh.network(&state.network);
                    }
                    if let Some(quick) = on_change.upgrade() {
                        quick.receive_snapshot(state);
                    }
                })),
            )
            .await;
            if let Some(quick) = weak.upgrade() {
                match result {
                    Ok(service) => {
                        let service = Rc::new(service);
                        if let Some(shell) = shell.upgrade() {
                            shell.session_settings.replace(Some(service.clone()));
                        }
                        quick.local_action.replace(Some(Rc::new(move |action| {
                            let service = service.clone();
                            Box::pin(async move { service.execute(action).await })
                        })));
                    }
                    Err(error) => {
                        quick.error(&error);
                        eprintln!("uflinux-desktop settings: {error}");
                    }
                }
            }
        });
        let action = gio::SimpleAction::new("hide", None);
        let weak = Rc::downgrade(&app);
        action.connect_activate(move |_, _| {
            if let Some(app) = weak.upgrade() {
                app.hide();
            }
        });
        application.add_action(&action);
        let action = gio::SimpleAction::new("start-menu", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(&app);
        action.connect_activate(move |_, value| {
            if let Some(app) = weak.upgrade() {
                app.toggle(value.and_then(|v| v.str()).unwrap_or_default());
            }
        });
        application.add_action(&action);
        let action = gio::SimpleAction::new("panel", Some(glib::VariantTy::new("(ss)").unwrap()));
        let weak = Rc::downgrade(&app);
        action.connect_activate(move |_, value| {
            if let (Some(app), Some((panel, output))) = (
                weak.upgrade(),
                value.and_then(|v| v.get::<(String, String)>()),
            ) {
                app.open_quick(&panel, &output);
            }
        });
        application.add_action(&action);
        let action = gio::SimpleAction::new("ensure-portal", None);
        let weak = Rc::downgrade(&app);
        action.connect_activate(move |_, _| {
            if let Some(app) = weak.upgrade() {
                app.ensure_portal();
            }
        });
        application.add_action(&action);
        let action = gio::SimpleAction::new("quit", None);
        let weak = application.downgrade();
        action.connect_activate(move |_, _| {
            if let Some(application) = weak.upgrade() {
                application.quit();
            }
        });
        application.add_action(&action);
        slot.replace(Some(app));
    });
    let slot = controller.clone();
    application.connect_command_line(move |application, line| {
        let Some(app) = slot.borrow().clone() else {
            return glib::ExitCode::FAILURE;
        };
        let args: Vec<_> = line
            .arguments()
            .iter()
            .map(|v| v.to_string_lossy().into_owned())
            .collect();
        if args
            .iter()
            .any(|arg| arg == "--ensure-portal" || arg == uflinux_portal::BUS_NAME)
        {
            app.ensure_portal();
        } else if args.iter().any(|arg| arg == "--quit") {
            application.quit();
        } else if args.iter().any(|arg| arg == "--hide") {
            app.hide();
        } else if let Some(panel) = args
            .iter()
            .position(|arg| arg == "--panel")
            .and_then(|i| args.get(i + 1))
        {
            let output = args
                .iter()
                .position(|arg| arg == "--output")
                .and_then(|i| args.get(i + 1))
                .map(String::as_str)
                .unwrap_or("");
            if !["network", "sound", "power"].contains(&panel.as_str()) {
                return glib::ExitCode::FAILURE;
            }
            app.open_quick(panel, output);
        } else if !args
            .iter()
            .any(|arg| arg == "--daemon" || arg == "--activate")
        {
            let output = args
                .iter()
                .position(|arg| arg == "--output")
                .and_then(|index| args.get(index + 1))
                .cloned()
                .unwrap_or_default();
            app.toggle(&output);
        }
        glib::ExitCode::SUCCESS
    });
    let slot = controller.clone();
    application.connect_activate(move |_| {
        if let Some(app) = slot.borrow().as_ref() {
            app.toggle("");
        }
    });
    // Only the primary process holds the application; forwarding clients exit.
    application.run();
    if let Some(app) = controller.borrow_mut().take() {
        if let Some(menu) = app.menu.borrow_mut().take() {
            menu.shutdown();
        }
    }
    resident.borrow_mut().take();
}

impl App {
    fn ensure_portal(&self) {
        if self
            .portal
            .borrow()
            .as_ref()
            .is_some_and(uflinux_portal::Service::is_running)
        {
            return;
        }
        match uflinux_portal::Service::start() {
            Ok(service) => {
                self.portal.replace(Some(service));
            }
            Err(error) => eprintln!("uflinux-desktop portal: {error}"),
        }
    }

    pub fn catalog_changed(&self, catalog: &crate::catalog::Catalog) {
        if let Some(panel) = self.panel.borrow().as_ref() {
            panel.set_catalog(catalog);
        }
    }
    pub fn toggle(&self, output: &str) {
        self.notifications.set_output(output);
        // Only the other surfaces are closed, and only once this dispatch is
        // over; see `defer_close`. The start menu is either already hidden (the
        // toggle closed it) or is being presented now, so it is kept either way.
        let visible = self
            .menu
            .borrow()
            .as_ref()
            .map(|menu| menu.window.is_visible() && menu.matches_output(output))
            .unwrap_or(false);
        if visible {
            if let Some(menu) = self.menu.borrow().as_ref() {
                menu.hide();
            }
            self.defer_close(None, None, None, false, false);
            return;
        }
        *self.activation.borrow_mut() = Instant::now();
        remote_action(
            "org.uflinux.Settings",
            "/org/uflinux/Settings",
            "close-quick",
        );
        self.output.replace(output.to_string());
        let Some(menu) = self.menu.borrow().as_ref().cloned() else {
            return;
        };
        menu.set_output(output);
        menu.present();
        self.defer_close(None, None, None, false, true);
    }
    fn prepare_quick(self: &Rc<Self>, panel: &str) {
        if self.quick_prepared.borrow().contains(panel) {
            return;
        }
        if let Some(window) = self.quick.prepare_desktop_quick(panel) {
            self.quick_prepared.borrow_mut().insert(panel.to_string());
            let weak = Rc::downgrade(self);
            window.connect_visible_notify(move |_| {
                if let Some(app) = weak.upgrade() {
                    app.report_status();
                }
            });
            self.report_status();
        }
    }
    pub fn open_quick(self: &Rc<Self>, panel: &str, output: &str) {
        self.notifications.set_output(output);
        if !["network", "sound", "power"].contains(&panel) {
            return;
        }
        self.prepare_quick(panel);
        // The flyout itself is the popup being opened, so it is kept; the rest
        // of the surfaces close on the next idle.
        self.defer_close(None, None, None, true, false);
        self.quick.open_quick(output.to_string(), panel);
        self.report_status();
    }
    pub fn show_clock(&self, clock: &gtk::Popover, output: &str) {
        if let Some(settings) = self.session_settings.borrow().as_ref() {
            settings.refresh_clock();
        }
        self.notifications.set_output(output);
        self.defer_close(None, Some(clock), None, false, false);
        self.clock_output.replace(Some(output.to_string()));
        self.report_status();
    }
    pub fn show_tray(&self, tray: &gtk::Popover, output: &str) {
        self.notifications.set_output(output);
        self.defer_close(None, None, Some(tray), false, false);
        self.tray_output.replace(Some(output.to_string()));
        self.report_status();
    }
    pub fn tray_closed(&self) {
        self.tray_output.replace(None);
        self.report_status();
    }
    pub fn task_opened(&self, output: &str) {
        self.notifications.set_output(output);
        self.task_output.replace(Some(output.to_string()));
        self.report_status();
    }
    pub fn task_closed(&self) {
        self.task_output.replace(None);
        self.report_status();
    }
    pub fn clock_closed(&self) {
        self.clock_output.replace(None);
        self.report_status();
    }
    pub fn hide(&self) {
        self.defer_close(None, None, None, false, false);
        self.schedule_trim();
    }
    /// Hides every surface except the task popover about to be shown. A panel
    /// that opens a menu or preview calls this instead of `hide`, because the
    /// deferred teardown would otherwise close the popup just opened.
    pub fn hide_except_task(&self, keep: &gtk::Popover) {
        self.defer_close(Some(keep), None, None, false, false);
        self.schedule_trim();
    }
    /// Closes the popups that are not the one currently being opened, but only
    /// once the current signal dispatch has finished. Popping a popover down
    /// from inside another popover's show handler re-enters the GTK popup
    /// machinery, which is both fragile and the suspected cause of the panel
    /// crashes; an idle runs after the handlers have unwound.
    fn defer_close(
        &self,
        except_menus: Option<&gtk::Popover>,
        except_clocks: Option<&gtk::Popover>,
        except_trays: Option<&gtk::Popover>,
        keep_quick: bool,
        keep_menu: bool,
    ) {
        let panel = self.panel.borrow().as_ref().map(Rc::downgrade);
        let except_menus = except_menus.cloned();
        let except_clocks = except_clocks.cloned();
        let except_trays = except_trays.cloned();
        if let Some(panel) = panel {
            glib::idle_add_local_once(move || {
                if let Some(panel) = panel.upgrade() {
                    panel.hide_task_menus(except_menus.as_ref());
                    panel.hide_clocks(except_clocks.as_ref());
                    panel.hide_trays(except_trays.as_ref());
                }
            });
        }
        if !keep_quick {
            let quick = Rc::downgrade(&self.quick);
            glib::idle_add_local_once(move || {
                if let Some(quick) = quick.upgrade() {
                    quick.hide_quick();
                }
            });
        }
        if !keep_menu {
            if let Some(menu) = self.menu.borrow().as_ref().map(Rc::downgrade) {
                glib::idle_add_local_once(move || {
                    if let Some(menu) = menu.upgrade() {
                        menu.hide();
                    }
                });
            }
        }
    }
    /// Once nothing is on screen, give the memory freed by the popup trees back
    /// to the kernel. This runs once the current dispatch finishes, so GTK can
    /// also tear down the widgets that are going away.
    fn schedule_trim(&self) {
        if self.trim_scheduled.replace(true) {
            return;
        }
        let scheduled = self.trim_scheduled.clone();
        glib::idle_add_local_once(move || {
            trim_allocator();
            scheduled.set(false);
        });
    }
    /// Repaints the wallpaper with the appearance the service published and
    /// reports what ended up on screen.
    fn apply_appearance(&self) {
        if let Some(panel) = self.panel.borrow().as_ref() {
            panel.set_previews_enabled(self.quick.appearance().window_previews);
        }
        if let Some(background) = self.background.borrow().as_ref() {
            background.set(self.quick.appearance());
        }
        self.report_status();
    }
    pub fn report_status(&self) {
        if let (Some(menu), Some(action)) = (
            self.menu.borrow().as_ref(),
            self.application
                .lookup_action("status")
                .and_downcast::<gio::SimpleAction>(),
        ) {
            let visible = menu.window.is_visible();
            let quick = self.quick.quick_details();
            let clock = self.clock_output.borrow().clone();
            let tray = self.tray_output.borrow().clone();
            let task = self.task_output.borrow().clone();
            let popup = if visible {
                Some("start".to_string())
            } else if let Some(quick) = quick.as_ref() {
                Some(quick.0.clone())
            } else {
                clock
                    .as_ref()
                    .map(|_| "clock".to_string())
                    .or_else(|| tray.as_ref().map(|_| "tray".to_string()))
                    .or_else(|| task.as_ref().map(|_| "windows".to_string()))
            };
            let output = if visible {
                self.output.borrow().clone()
            } else {
                quick
                    .map(|v| v.1)
                    .or(clock)
                    .or(tray)
                    .or(task)
                    .unwrap_or_default()
            };
            let output = if output.is_empty() {
                None
            } else {
                Some(output)
            };
            if popup.is_none() {
                self.schedule_trim();
            }
            action.set_state(
                &serde_json::json!({
                // Quick controls build their widget tree when first opened, so
                // only the application catalog has a readiness state to report.
                "ready": menu.ready(),
                    "popup": popup,
                    "output": output,
                    "background": self
                        .background
                        .borrow()
                        .as_ref()
                        .map(|background| background.status()),
                })
                .to_string()
                .to_variant(),
            );
        }
    }
    pub fn frame_start(&self) -> Instant {
        *self.activation.borrow()
    }
    pub fn parent(&self) -> Option<gtk::Window> {
        self.quick
            .quick_window()
            .map(|window| window.upcast())
            .or_else(|| {
                self.menu
                    .borrow()
                    .as_ref()
                    .filter(|menu| menu.window.is_visible())
                    .map(|menu| menu.window.clone().upcast())
            })
    }
    pub fn error(&self, message: &str) {
        if self.quick.quick_window().is_some() {
            self.quick.error(message);
        } else if let Some(menu) = self.menu.borrow().as_ref() {
            menu.failure(message);
        }
    }
    // The desktop owns the agent for the whole session.
    pub fn release_agent(&self) {}
    pub fn ensure_agent(self: &Rc<Self>) {
        if self.agent.borrow().is_none() {
            self.agent
                .replace(Some(auth::Agent::register(Rc::downgrade(self))));
        }
    }
    pub fn open_page(&self, page: &str) {
        match std::process::Command::new("uflinux-settings")
            .args(["--page", page])
            .spawn()
        {
            Ok(mut child) => {
                self.hide();
                // Reap the GApplication forwarding process without blocking GTK.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(error) => self.error(&format!("Could not open Settings: {error}")),
        }
    }
}

fn remote_action(name: &'static str, path: &'static str, action: &'static str) {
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
