use crate::{auth, background::Background, menu::Menu, panel::Panel};
use glib::variant::ToVariant;
use gtk::prelude::*;
use std::{cell::RefCell, rc::Rc, time::Instant};

/// Flags a label this file hands to a surface that translates it later, so the
/// message extractor still picks it up.
const fn mark(text: &str) -> &str {
    text
}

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
    pub(crate) panel: RefCell<Option<Rc<Panel>>>,
    background: RefCell<Option<Rc<Background>>>,
    pub quick: Rc<settings_ui::app::App>,
    pub refresh: Rc<crate::login_refresh::Refresh>,
    pub notifications: Rc<crate::notifications::Center>,
    osd: Rc<crate::osd::Osd>,
    portal: RefCell<Option<uflinux_portal::Service>>,
    session_settings: RefCell<Option<Rc<uflinux_settings_daemon::Session>>>,
    activation: RefCell<Instant>,
    output: RefCell<String>,
    clock_output: RefCell<Option<String>>,
    tray_output: RefCell<Option<String>>,
    task_output: RefCell<Option<String>>,
    pub(crate) swipe: RefCell<Option<gio::SignalSubscription>>,
    pub(crate) activities: RefCell<Option<Rc<crate::overview::Overview>>>,
    pub(crate) catalog: RefCell<Option<Rc<crate::catalog::Catalog>>>,
    pub(crate) search_terms: RefCell<Option<Vec<crate::overview::Terms>>>,
    pub(crate) grid_store: Rc<crate::overview::GridStore>,
    catalog_epoch: std::cell::Cell<u64>,
    menu_timer: RefCell<Option<glib::SourceId>>,
    cache_timer: RefCell<Option<glib::SourceId>>,
    app_monitor: gio::AppInfoMonitor,
    trim_scheduled: Rc<std::cell::Cell<bool>>,
}

pub fn run() {
    tune_allocator();
    // GDK queries the Settings portal during startup. This process hosts that
    // service, so read the host settings directly and avoid self-activation.
    gtk::disable_portals();
    // GtkApplication adds its resource base /icons to the theme fallback paths.
    gio::resources_register_include!("icons.gresource").expect("Invalid desktop icon resource");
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
        let theme = settings_core::theme::settings();
        let appearance = settings_core::theme::load_appearance(theme.as_ref());
        let css = gtk::CssProvider::new();
        css.load_from_string(&format!(
            ":root {{ --panel-gap: {}px; }}\n{}\n{}\n{}",
            crate::popup::PANEL_GAP,
            crate::popup::CSS,
            concat!(
                include_str!("../../start-menu/src/style.css"),
                "\n",
                include_str!("../../start-menu/src/search.css")
            ),
            include_str!("panel.css")
        ));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            // Keep the overview's transparent hit areas above the palette's
            // generic button rules. Colors still resolve from the live theme.
            let overview = gtk::CssProvider::new();
            overview.load_from_string(concat!(
                include_str!("overview/style.css"),
                "\n",
                include_str!("panel-controls.css")
            ));
            gtk::style_context_add_provider_for_display(
                &display,
                &overview,
                gtk::STYLE_PROVIDER_PRIORITY_USER + 2,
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
            osd: Rc::default(),
            portal: RefCell::new(None),
            activation: RefCell::new(Instant::now()),
            output: RefCell::new(String::new()),
            clock_output: RefCell::new(None),
            tray_output: RefCell::new(None),
            task_output: RefCell::new(None),
            swipe: Default::default(),
            activities: Default::default(),
            catalog: RefCell::default(),
            search_terms: Default::default(),
            grid_store: Rc::default(),
            catalog_epoch: Default::default(),
            menu_timer: RefCell::default(),
            cache_timer: Default::default(),
            app_monitor: gio::AppInfoMonitor::get(),
            trim_scheduled: Rc::new(std::cell::Cell::new(false)),
        });
        // Quick controls can request authorization before the first panel
        // frame. Both paths share the session's single agent.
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
        let weak = Rc::downgrade(&app);
        app.app_monitor.connect_changed(move |_| {
            if let Some(app) = weak.upgrade() {
                app.reload_catalog();
            }
        });
        app.listen_swipes();
        app.reload_catalog();
        app.panel.replace(Some(Panel::new(&app)));
        // The wallpaper is drawn here rather than by a separate client, so the
        // appearance the service publishes has to reach these surfaces and the
        // surfaces have to exist before the first frame is asked for.
        let background = Background::new(application, &app.notifications);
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
                app.apply_appearance(app.quick.appearance());
            }
        })));
        app.apply_appearance(appearance);
        let connection = application.dbus_connection();
        if let Some(connection) = &connection {
            if let Err(error) = auth::export(connection, Rc::downgrade(&app)) {
                eprintln!("uflinux-desktop authorization: {error}");
            }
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
                    quick.error(mark("No user D-Bus session is available"));
                }
                return;
            };
            let on_change = weak.clone();
            let on_event = shell.clone();
            let center = shell.clone();
            let idle = crate::idle::Idle::default();
            let result = uflinux_settings_daemon::Session::start(
                connection,
                Some(Box::new(move |state| {
                    if let Some(refresh) = refresh.upgrade() {
                        refresh.network(&state.network);
                        idle.update(&state.idle, state.power.on_battery);
                    }
                    if let Some(quick) = on_change.upgrade() {
                        quick.receive_snapshot(state);
                        if let Some(app) = center.upgrade() {
                            app.notifications.sync_haptics(&quick, &state.haptics);
                        }
                    }
                })),
                Some(Box::new(move |event| {
                    use uflinux_settings_daemon::DesktopEvent;
                    if let Some(app) = on_event.upgrade() {
                        match event {
                            DesktopEvent::Hotkey(feedback) => {
                                app.osd.show(&app.application, feedback);
                            }
                            DesktopEvent::Locked => app.osd.dismiss(),
                        }
                    }
                })),
            )
            .await;
            if let Some(quick) = weak.upgrade() {
                match result {
                    Ok(service) => {
                        let service = Rc::new(service);
                        if let Some(shell) = shell.upgrade() {
                            shell
                                .notifications
                                .settings
                                .replace(Some(Rc::downgrade(&service)));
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
        let action = gio::SimpleAction::new("applications", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(&app);
        action.connect_activate(move |_, v| {
            if let Some(app) = weak.upgrade() {
                app.overview(v.and_then(|v| v.str()).unwrap_or_default(), true)
            }
        });
        application.add_action(&action);
        let action = gio::SimpleAction::new("overview", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(&app);
        action.connect_activate(move |_, v| {
            if let Some(app) = weak.upgrade() {
                app.overview(v.and_then(|v| v.str()).unwrap_or_default(), false)
            }
        });
        application.add_action(&action);
        let action = gio::SimpleAction::new("search", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(&app);
        action.connect_activate(move |_, value| {
            if let Some(app) = weak.upgrade() {
                app.open_menu(value.and_then(|v| v.str()).unwrap_or_default(), true)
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
            let Some(panel) = settings_ui::app::quick_panel(panel) else {
                return glib::ExitCode::FAILURE;
            };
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
            if args
                .iter()
                .any(|s| s == "--overview" || s == "--applications")
            {
                app.overview(&output, args.iter().any(|s| s == "--applications"));
            } else {
                app.open_menu(&output, args.iter().any(|s| s == "--search"));
            }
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
    let app = controller.borrow_mut().take();
    if let Some(app) = app {
        app.close_overview();
        app.grid_store.finish();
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
        let _ = uflinux_portal::portals::compositor::FRAME.set(portal_frame);
        let _ = uflinux_portal::portals::compositor::CAPTURE.set(portal_screenshot);
        match uflinux_portal::Service::start() {
            Ok(service) => {
                self.portal.replace(Some(service));
            }
            Err(error) => eprintln!("uflinux-desktop portal: {error}"),
        }
    }

    pub fn reload_catalog(self: &Rc<Self>) {
        let epoch = self.catalog_epoch.get().wrapping_add(1);
        self.catalog_epoch.set(epoch);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if epoch > 1 {
                glib::timeout_future(std::time::Duration::from_millis(100)).await;
            }
            if !weak
                .upgrade()
                .is_some_and(|app| app.catalog_epoch.get() == epoch)
            {
                return;
            }
            let result = gio::spawn_blocking(crate::catalog::load).await;
            let Some(app) = weak
                .upgrade()
                .filter(|app| app.catalog_epoch.get() == epoch)
            else {
                return;
            };
            let Ok(data) = result else {
                app.error(&crate::tr("Applications could not be loaded"));
                return;
            };
            let data = Rc::new(data);
            if let Some(panel) = app.panel.borrow().as_ref() {
                panel.set_catalog(&data);
            }
            app.search_terms.take();
            app.grid_store.invalidate();
            app.catalog.replace(Some(data.clone()));
            if let Some(view) = app.activities.borrow().clone() {
                view.catalog_changed();
            }
            if let Some(menu) = app.menu.borrow().as_ref() {
                menu.set_catalog(data);
            }
            app.report_status();
        });
    }

    pub(crate) fn expire_overview_cache(self: &Rc<Self>) {
        if let Some(id) = self.cache_timer.take() {
            id.remove();
        }
        if self.search_terms.borrow().is_none() && !self.grid_store.has_cache() {
            return;
        }
        let weak = Rc::downgrade(self);
        let closed = Instant::now();
        let limit = if settings_core::memory::constrained() {
            60
        } else {
            300
        };
        self.cache_timer
            .replace(Some(glib::timeout_add_seconds_local(15, move || {
                let Some(app) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if app.activities.borrow().is_none() {
                    if closed.elapsed().as_secs() < limit && !settings_core::memory::pressure() {
                        return glib::ControlFlow::Continue;
                    }
                    app.search_terms.take();
                    app.grid_store.trim();
                    app.schedule_trim();
                }
                app.cache_timer.take();
                glib::ControlFlow::Break
            })));
    }

    fn ensure_menu(self: &Rc<Self>) {
        if self.menu.borrow().is_some() {
            return;
        }
        let menu = Menu::new(self, String::new());
        menu.preferences(&self.quick.appearance().desktop);
        if let Some(data) = self.catalog.borrow().clone() {
            menu.set_catalog(data);
        }
        let weak = Rc::downgrade(self);
        menu.window.connect_visible_notify(move |window| {
            let Some(app) = weak.upgrade() else { return };
            if let Some(timer) = app.menu_timer.take() {
                timer.remove();
            }
            if window.is_visible() {
                return;
            }
            let weak = weak.clone();
            let hidden = Instant::now();
            let grace = if settings_core::memory::constrained() {
                60
            } else {
                300
            };
            app.menu_timer
                .replace(Some(glib::timeout_add_seconds_local(15, move || {
                    let Some(app) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    if hidden.elapsed().as_secs() < grace && !settings_core::memory::pressure() {
                        return glib::ControlFlow::Continue;
                    }
                    if !app.menu.borrow().as_ref().is_some_and(|m| m.can_release()) {
                        return glib::ControlFlow::Continue;
                    }
                    app.menu_timer.take();
                    let old = app.menu.take();
                    if let Some(menu) = old {
                        menu.shutdown();
                    }
                    glib::ControlFlow::Break
                })));
        });
        self.menu.replace(Some(menu));
    }

    pub fn toggle(self: &Rc<Self>, output: &str) {
        self.open_menu(output, false)
    }
    pub fn open_menu(self: &Rc<Self>, output: &str, search: bool) {
        use settings_core::desktop::Layout;
        if matches!(
            self.quick.appearance().desktop.layout,
            Layout::Gnome | Layout::Ubuntu
        ) {
            if search {
                self.overview_search(output)
            } else {
                self.overview(output, true)
            }
            return;
        }
        let query = self
            .activities
            .borrow()
            .as_ref()
            .filter(|_| search)
            .and_then(|view| view.taskbar_query(output));
        self.close_overview();
        self.ensure_menu();
        self.notifications.set_output(output);
        // Only the other surfaces are closed, and only once this dispatch is
        // over; see `defer_close`. The start menu is either already hidden (the
        // toggle closed it) or is being presented now, so it is kept either way.
        let visible = self
            .menu
            .borrow()
            .as_ref()
            .map(|menu| {
                menu.window.is_visible()
                    && menu.matches_output(output)
                    && menu.is_search() == search
            })
            .unwrap_or(false);
        if visible {
            if let Some(menu) = self.menu.borrow().as_ref() {
                menu.hide();
            }
            self.defer_close(None, None, None, false, true);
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
        menu.set_mode(search);
        menu.set_output(output);
        menu.present(query.as_deref());
        self.defer_close(None, None, None, false, true);
    }
    fn prepare_quick(self: &Rc<Self>, panel: &str) {
        if self.quick.has_desktop_quick(panel) {
            return;
        }
        if let Some(window) = self.quick.prepare_desktop_quick(panel) {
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
        self.close_overview();
        self.notifications.set_output(output);
        let Some(panel) = settings_ui::app::quick_panel(panel) else {
            return;
        };
        self.prepare_quick(panel);
        // The flyout itself is the popup being opened, so it is kept; the rest
        // of the surfaces close on the next idle.
        self.defer_close(None, None, None, true, false);
        self.quick.open_quick(output.to_string(), panel);
        self.report_status();
    }
    pub fn show_clock(&self, clock: &gtk::Popover, output: &str) {
        self.close_overview();
        if let Some(settings) = self.session_settings.borrow().as_ref() {
            settings.refresh_clock();
        }
        self.notifications.set_output(output);
        self.defer_close(None, Some(clock), None, false, false);
        self.clock_output.replace(Some(output.to_string()));
        self.report_status();
    }
    pub fn show_tray(&self, tray: &gtk::Popover, output: &str) {
        self.close_overview();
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
    pub fn dismiss_launcher(&self) {
        if let Some(menu) = self.menu.borrow().as_ref() {
            menu.hide();
        }
    }
    pub fn hide(&self) {
        self.close_overview();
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
            if let Some(menu) = self.menu.borrow().as_ref() {
                menu.defer_hide();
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
    fn apply_appearance(&self, appearance: settings_core::Appearance) {
        let prefs = &appearance.desktop;
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_enable_animations(prefs.motion());
        }
        if let Some(menu) = self.menu.borrow().as_ref() {
            menu.preferences(prefs);
        }

        if let Some(panel) = self.panel.borrow().as_ref() {
            panel.preferences(prefs);
            panel.set_previews_enabled(appearance.window_previews);
        }
        if let Some(view) = self.activities.borrow().as_ref() {
            view.refresh_preferences(prefs);
        }
        if let Some(background) = self.background.borrow().as_ref() {
            background.set(appearance);
        }
        self.report_status();
    }
    pub fn report_status(&self) {
        if let Some(action) = self
            .application
            .lookup_action("status")
            .and_downcast::<gio::SimpleAction>()
        {
            let menu = self.menu.borrow().clone();
            let visible = menu.as_ref().is_some_and(|m| m.window.is_visible());
            let quick = self.quick.quick_details();
            let clock = self.clock_output.borrow().clone();
            let tray = self.tray_output.borrow().clone();
            let task = self.task_output.borrow().clone();
            let popup = if visible {
                Some(
                    if menu.as_ref().is_some_and(|m| m.is_search()) {
                        "search"
                    } else {
                        "start"
                    }
                    .to_string(),
                )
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
            if let Some(panel) = self.panel.borrow().as_ref() {
                let monitor = menu
                    .as_ref()
                    .filter(|_| visible && output.is_none())
                    .and_then(|m| m.monitor_connector());
                panel.active_popup(popup.as_deref(), output.as_deref().or(monitor.as_deref()));
            }
            if popup.is_none() {
                self.schedule_trim();
            }
            action.set_state(
                &serde_json::json!({
                // Quick controls build their widget tree when first opened, so
                // only the application catalog has a readiness state to report.
                "ready": self.catalog.borrow().is_some(),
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
        self.open_setting(page, "");
    }
    pub fn open_setting(&self, page: &str, target: &str) {
        self.dismiss_launcher();
        let argv = crate::graphics::app_argv("uflinux-settings");
        let mut command = std::process::Command::new(argv[0]);
        command.args(&argv[1..]);
        if !target.is_empty() {
            command.args(["--target", target]);
        }
        if let Some(value) = crate::graphics::inherited_adwaita_portal() {
            command.env(crate::graphics::ADWAITA_PORTAL_ENV, value);
        } else {
            command.env_remove(crate::graphics::ADWAITA_PORTAL_ENV);
        }
        match command.args(["--page", page]).spawn() {
            Ok(mut child) => {
                self.hide();
                // Reap the GApplication forwarding process without blocking GTK.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(error) => self.notifications.report(
                &crate::tr("Settings"),
                &crate::tr("Could not open Settings: {error}")
                    .replace("{error}", &error.to_string()),
            ),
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

// Called on the portal worker after the user has accepted the request.
fn portal_frame() -> Result<(i32, i32, Vec<u8>), String> {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut client = crate::wayland_capture::Client::connect(&cancel)?;
    client.output_frame("", false, None, &cancel)
}

fn portal_screenshot() -> Result<String, String> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let (w, h, rgba) = portal_frame()?;
    let texture = gtk::gdk::MemoryTexture::new(
        w,
        h,
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(rgba),
        w as usize * 4,
    );
    let png = texture.save_to_png_bytes();
    let path = glib::user_runtime_dir().join(format!("uflinux-{}.png", glib::uuid_string_random()));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| e.to_string())?;
    if let Err(e) = file.write_all(&png) {
        let _ = std::fs::remove_file(&path);
        return Err(e.to_string());
    }
    Ok(gio::File::for_path(path).uri().to_string())
}
