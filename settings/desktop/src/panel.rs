//! Taskbar, tray and clock for each desktop output.
/// Flags a label this file hands straight to a GTK setter, so the message
/// extractor still picks it up; the label is translated at `tr` time.
const fn mark(text: &str) -> &str {
    text
}

use crate::app_drag::{self, AppId, ShellMove};
use crate::desktop_grid::Movement;
use crate::menu_icons::button as task_button;
use crate::{app::App, catalog, tray::Tray};
use gtk::{gdk, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
};
use uflinux_desktop::{
    taskbar::{Activation, Group, Taskbar, WindowId},
    toplevel::{Client, Command},
};

/// Persisted taskbar favorites, so pins and drag-and-drop order survive a
/// logout. A missing or damaged file falls back to the default apps.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct TaskbarConfig {
    pinned: Vec<String>,
}
impl Default for TaskbarConfig {
    fn default() -> Self {
        Self {
            // The three apps the image ships in a fixed order: the web browser,
            // the file manager and the software centre. The browser entry is the
            // UFLinux web browser, which the apps repository indexes for every
            // architecture an image is built for, so the pin resolves on all of
            // them. A favourite whose desktop file is absent still draws, as a
            // button with a generic icon and the bare id as its label, so this
            // list has to name what every image actually installs.
            pinned: vec![
                "webbrowser.desktop".into(),
                "org.uflinux.Files.desktop".into(),
                "org.uflinux.Software.desktop".into(),
            ],
        }
    }
}
fn taskbar_config_path() -> std::path::PathBuf {
    settings_core::files::config_dir().join("taskbar.json")
}

#[path = "preview.rs"]
mod preview;
use preview::Preview;

/// Points the clock popover's calendar at a day.
///
/// `Calendar::set_date` is spelled two ways: the bindings take an optional date
/// while the build asks nothing of GTK past 4.18 and a required one from GTK 4.20
/// on, and which of the two is decided by the highest feature any crate in this
/// build asks of GTK rather than by what this crate asks. The three setters a
/// Calendar has carried since 4.14 do the same job behind a signature that has not
/// moved, so the shell asks for that floor and writes a date with them.
fn show_day(calendar: &gtk::Calendar, date: &glib::DateTime) {
    calendar.set_year(date.year());
    calendar.set_month(date.month() as i32 - 1);
    calendar.set_day(date.day_of_month());
}

pub(crate) const PANEL_BUTTON_WIDTH: i32 = crate::popup::PANEL_HEIGHT;
pub(crate) const SEARCH_WIDTH: i32 = 240;
pub(crate) const SEARCH_BOX_MIN_WIDTH: i32 = 920;

fn panel_icon_button(name: &str, size: i32) -> gtk::Button {
    let image = gtk::Image::from_icon_name(name);
    image.set_pixel_size(size);
    image.set_halign(gtk::Align::Center);
    image.set_valign(gtk::Align::Center);
    let button = gtk::Button::new();
    button.add_css_class("panel-icon");
    button.set_width_request(PANEL_BUTTON_WIDTH);
    button.set_child(Some(&image));
    button
}

/// Layout cell one tray icon occupies in the overflow flyout, so the grid can be
/// sized from the output width instead of overflowing a small monitor.
const TRAY_CELL: i32 = 44;
/// The flyout keeps a usable shape on a tiny output and stops widening at eight
/// columns on a large one, trading a little width for a shorter popup.
const TRAY_MIN_COLUMNS: i32 = 4;
const TRAY_MAX_COLUMNS: i32 = 8;
/// Beyond this many icons deep the flyout scrolls rather than growing upwards
/// past the panel and off the screen.
const TRAY_FLYOUT_MAX_HEIGHT: i32 = 240;
struct TaskButton {
    button: gtk::Button,
    image: gtk::Image,
    icon: String,
    label: Option<String>,
    open: bool,
    focused: bool,
    menu: gtk::Popover,
}
impl Drop for TaskButton {
    fn drop(&mut self) {
        // GTK aborts when a visible popover is destroyed, and a task button is
        // dropped as soon as its app stops advertising a window.
        self.menu.popdown();
        self.menu.unparent();
    }
}
struct TrayButton {
    button: gtk::Button,
    image: gtk::Image,
    popover: gtk::Popover,
    content: gtk::Box,
    revision: u64,
    title: Option<String>,
    /// Grid cell the icon currently occupies, so a render only re-attaches a
    /// button whose position actually moved.
    cell: (i32, i32),
}
#[derive(Default)]
struct Insertion {
    midpoints: Vec<(f64, gtk::Button)>,
    marker: Option<(gtk::Button, &'static str)>,
    allocation: Option<(i32, i32, f64)>,
}
impl Insertion {
    fn clear(&mut self) {
        if let Some((button, class)) = self.marker.take() {
            button.remove_css_class(class)
        }
    }
}
struct Surface {
    popup_buttons: Vec<(&'static str, gtk::Button)>,
    search: gtk::Button,
    search_label: gtk::Label,
    overview: gtk::Button,
    desktop: gtk::Button,
    _recording: crate::recording_indicator::Indicator,
    overflow: gtk::Button,
    overflow_popover: gtk::Popover,
    overflow_scroll: gtk::ScrolledWindow,
    overflow_grid: gtk::Grid,
    overflow_columns: i32,
    tray_buttons: HashMap<String, TrayButton>,
    monitor: gtk::gdk::Monitor,
    window: gtk::ApplicationWindow,
    tasks: gtk::Box,
    insertion: RefCell<Insertion>,
    preview: Rc<Preview>,
    buttons: HashMap<String, TaskButton>,
    clock: gtk::Popover,
    clock_label: gtk::Label,
    clock_time: gtk::Label,
}
pub struct Panel {
    prefs: RefCell<settings_core::desktop::Desktop>,
    previews_enabled: std::cell::Cell<bool>,
    app: Weak<App>,
    surfaces: RefCell<Vec<Surface>>,
    taskbar: RefCell<Taskbar>,
    tracker: RefCell<Option<Client>>,
    tray: RefCell<Option<Rc<Tray>>>,
    window_ids: RefCell<HashSet<WindowId>>,
    clock_timer: RefCell<Option<glib::SourceId>>,
    clock_watch: RefCell<Option<crate::clock_watch::ClockWatch>>,
    resume_subscription: RefCell<Option<gio::SignalSubscription>>,
}
impl Surface {
    fn controls(&self, p: &settings_core::desktop::Desktop) {
        let wide = p.search == 0 && self.monitor.geometry().width() >= SEARCH_BOX_MIN_WIDTH;
        self.search.set_visible(p.search != 2);
        self.search_label.set_visible(wide);
        self.search_label.set_text(&if p.files {
            crate::tr("Search apps and files")
        } else {
            crate::tr("Search apps")
        });
        self.search.set_width_request(if wide {
            SEARCH_WIDTH
        } else {
            PANEL_BUTTON_WIDTH
        });
        if wide {
            self.search.add_css_class("search-box")
        } else {
            self.search.remove_css_class("search-box")
        }
        self.overview.set_visible(p.overview);
        self.desktop.set_visible(p.show_desktop);
    }
}
impl Panel {
    pub fn preferences(self: &Rc<Self>, p: &settings_core::desktop::Desktop) {
        self.prefs.replace(p.clone());
        for s in self.surfaces.borrow().iter() {
            s.controls(p)
        }
        self.update_windows();
    }
    pub fn active_popup(&self, popup: Option<&str>, output: Option<&str>) {
        // A popup can close while its output is being removed.
        let Ok(surfaces) = self.surfaces.try_borrow() else {
            return;
        };
        for surface in surfaces.iter() {
            let on_output = output.map_or(surfaces.len() == 1, |name| {
                surface.monitor.connector().as_deref() == Some(name)
            });
            for (name, button) in &surface.popup_buttons {
                let active = on_output && popup == Some(*name);
                if button.has_css_class("popup-active") != active {
                    if active {
                        button.add_css_class("popup-active");
                    } else {
                        button.remove_css_class("popup-active");
                    }
                }
            }
        }
    }

    pub fn search_offset(&self, output: &str) -> Option<i32> {
        let surfaces = self.surfaces.try_borrow().ok()?;
        let s = surfaces
            .iter()
            .find(|s| output.is_empty() || s.monitor.connector().as_deref() == Some(output))?;
        if !s.search.is_visible() {
            return Some(8);
        }
        s.search
            .compute_bounds(&s.window)
            .map(|r| r.x().round() as i32)
            .filter(|x| *x > 0)
    }
    pub fn pinned(&self, id: &str) -> bool {
        self.taskbar.borrow().is_pinned(id)
    }
    pub fn toggle_pin(self: &Rc<Self>, id: &str) {
        let old = self.taskbar.borrow().pinned().to_vec();
        if self.pinned(id) {
            self.taskbar.borrow_mut().unpin(id)
        } else {
            self.taskbar.borrow_mut().pin(id)
        }
        self.commit_pins(old);
    }

    pub fn set_previews_enabled(&self, enabled: bool) {
        if self.previews_enabled.replace(enabled) != enabled {
            self.hide_task_menus(None);
        }
    }
    pub fn new(app: &Rc<App>) -> Rc<Self> {
        let panel = Rc::new(Self {
            prefs: RefCell::new(app.quick.appearance().desktop),
            previews_enabled: std::cell::Cell::new(true),
            app: Rc::downgrade(app),
            surfaces: RefCell::new(Vec::new()),
            taskbar: RefCell::new(Taskbar::new(
                settings_core::files::read_json::<TaskbarConfig>(&taskbar_config_path())
                    .pinned
                    .into_iter()
                    .map(|id| match id.as_str() {
                        "foot" | "foot.desktop" => "org.gnome.Ptyxis.desktop".into(),
                        _ => id,
                    })
                    .collect(),
            )),
            tracker: RefCell::new(None),
            tray: RefCell::new(None),
            window_ids: RefCell::new(HashSet::new()),
            clock_timer: RefCell::new(None),
            clock_watch: RefCell::new(None),
            resume_subscription: RefCell::new(None),
        });
        if let Some(display) = gtk::gdk::Display::default() {
            let monitors = display.monitors();
            let weak = Rc::downgrade(&panel);
            monitors.connect_items_changed(move |monitors, _, _, _| {
                if let Some(panel) = weak.upgrade() {
                    panel.sync(monitors);
                    if let Some(app) = panel.app.upgrade() {
                        app.quick.desktop_outputs_changed();
                    }
                }
            });
            panel.sync(&monitors);
        }
        if let Ok((tracker, notifications)) = Client::start() {
            panel.tracker.replace(Some(tracker));
            let weak = Rc::downgrade(&panel);
            glib::MainContext::default().spawn_local(async move {
                while notifications.recv().await.is_ok() {
                    let Some(panel) = weak.upgrade() else { break };
                    panel.update_windows();
                }
            });
        }
        let weak = Rc::downgrade(&panel);
        glib::MainContext::default().spawn_local(async move {
            let changed = weak.clone();
            match Tray::start(move || {
                if let Some(panel) = changed.upgrade() {
                    panel.render_tray();
                }
            })
            .await
            {
                Ok(tray) => {
                    if let Some(panel) = weak.upgrade() {
                        panel.tray.replace(Some(tray));
                        panel.render_tray();
                    }
                }
                Err(error) => eprintln!("Desktop tray unavailable: {error}"),
            }
        });
        panel.schedule_clock();
        if let Ok((watch, notifications)) = crate::clock_watch::ClockWatch::start() {
            panel.clock_watch.replace(Some(watch));
            let weak = Rc::downgrade(&panel);
            glib::MainContext::default().spawn_local(async move {
                while notifications.recv().await.is_ok() {
                    let Some(panel) = weak.upgrade() else { break };
                    panel.schedule_clock();
                }
            });
        }
        let weak = Rc::downgrade(&panel);
        glib::MainContext::default().spawn_local(async move {
            if let Ok(bus) = gio::bus_get_future(gio::BusType::System).await {
                let Some(panel) = weak.upgrade() else { return };
                let subscription = bus.subscribe_to_signal(
                    Some("org.freedesktop.login1"),
                    Some("org.freedesktop.login1.Manager"),
                    Some("PrepareForSleep"),
                    Some("/org/freedesktop/login1"),
                    None,
                    gio::DBusSignalFlags::NONE,
                    move |gio::DBusSignalRef { parameters, .. }| {
                        if parameters.get::<(bool,)>() == Some((false,)) {
                            if let Some(panel) = weak.upgrade() {
                                panel.schedule_clock();
                            }
                        }
                    },
                );
                panel.resume_subscription.replace(Some(subscription));
            }
        });
        panel
    }
    pub fn set_catalog(self: &Rc<Self>, catalog: &catalog::Catalog) {
        self.taskbar
            .borrow_mut()
            .set_applications(catalog.entries.clone());
        self.render();
    }
    fn update_clock(&self) {
        if let Ok(now) = glib::DateTime::now_local() {
            let (panel, header) = clock_text(&now);
            for surface in self.surfaces.borrow().iter() {
                surface.clock_label.set_text(&panel);
                surface.clock_time.set_text(&header);
            }
        }
    }
    fn schedule_clock(self: &Rc<Self>) {
        if let Some(timer) = self.clock_timer.borrow_mut().take() {
            timer.remove();
        }
        self.update_clock();
        let wait = glib::DateTime::now_local()
            .map(|n| 60_000_000 - i64::from(n.second()) * 1_000_000 - i64::from(n.microsecond()))
            .unwrap_or(60_000_000)
            .max(1);
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(
            std::time::Duration::from_micros(wait as u64),
            move || {
                if let Some(panel) = weak.upgrade() {
                    panel.clock_timer.borrow_mut().take();
                    panel.schedule_clock();
                }
            },
        );
        self.clock_timer.replace(Some(timer));
    }
    pub fn hide_clocks(&self, except: Option<&gtk::Popover>) {
        let clocks: Vec<_> = self
            .surfaces
            .borrow()
            .iter()
            .map(|s| s.clock.clone())
            .collect();
        for clock in clocks {
            if except != Some(&clock) {
                clock.popdown();
            }
        }
    }
    pub fn hide_trays(&self, except: Option<&gtk::Popover>) {
        let popovers: Vec<_> = self
            .surfaces
            .borrow()
            .iter()
            .flat_map(|s| {
                std::iter::once(s.overflow_popover.clone())
                    .chain(s.tray_buttons.values().map(|item| item.popover.clone()))
            })
            .collect();
        for popover in popovers {
            // An item menu lives inside the flyout, so the flyout is an
            // ancestor of it and has to stay open while that menu is up;
            // popping it would take the menu down with it.
            let keep =
                except.is_some_and(|except| except == &popover || except.is_ancestor(&popover));
            if !keep {
                popover.popdown();
            }
        }
    }
    pub fn hide_task_menus(&self, except: Option<&gtk::Popover>) {
        let surfaces = self.surfaces.borrow();
        for surface in surfaces.iter() {
            if except != Some(&surface.preview.popup) {
                surface.preview.close();
            }
            for item in surface.buttons.values() {
                if except != Some(&item.menu) && item.menu.is_visible() {
                    item.menu.popdown();
                }
            }
        }
    }
    /// Column count the flyout grid should use for an output of this width. The
    /// popup is clamped to the monitor so a handful of icons never stretch a
    /// small display's flyout past its edge.
    fn flyout_columns(monitor: &gtk::gdk::Monitor) -> i32 {
        let width = monitor.geometry().width();
        let available = (width / TRAY_CELL).min(TRAY_MAX_COLUMNS);
        available.max(TRAY_MIN_COLUMNS)
    }
    fn render_tray(self: &Rc<Self>) {
        let items = self
            .tray
            .borrow()
            .as_ref()
            .map(|tray| tray.items())
            .unwrap_or_default();
        let wanted: HashSet<_> = items.iter().map(|item| item.key.as_str()).collect();
        for surface in self.surfaces.borrow_mut().iter_mut() {
            surface.tray_buttons.retain(|id, item| {
                if wanted.contains(id.as_str()) {
                    true
                } else {
                    item.popover.unparent();
                    surface.overflow_grid.remove(&item.button);
                    false
                }
            });
            // Nothing to hide means no chevron at all, which keeps the panel at
            // the width it had before any tray app started.
            surface.overflow.set_visible(!items.is_empty());
            if items.is_empty() {
                surface.overflow_popover.popdown();
            }
            let label = match items.len() {
                1 => crate::tr(mark("Show 1 hidden icon")),
                count => crate::tr(mark("Show {count} hidden icons"))
                    .replace("{count}", &count.to_string()),
            };
            surface.overflow.set_tooltip_text(Some(&label));
            surface
                .overflow
                .update_property(&[gtk::accessible::Property::Label(&label)]);
            let columns = Self::flyout_columns(&surface.monitor);
            if columns != surface.overflow_columns {
                surface.overflow_columns = columns;
            }
            let columns = surface.overflow_columns;
            // A popover sizes to its content's natural width, which a
            // homogeneous grid reports as only a few columns. Pin the grid to
            // the width its icons actually need so a flyout of several icons is
            // never squeezed into a single clipped column.
            let used = (items.len() as i32).clamp(1, columns);
            surface.overflow_grid.set_size_request(used * TRAY_CELL, -1);
            surface
                .overflow_scroll
                .set_max_content_width(columns * TRAY_CELL);
            for (index, item) in items.iter().enumerate() {
                let cell = ((index as i32) % columns, (index as i32) / columns);
                let button = surface
                    .tray_buttons
                    .entry(item.key.clone())
                    .or_insert_with(|| {
                        let button = gtk::Button::new();
                        let image = gtk::Image::new();
                        image.set_pixel_size(18);
                        button.set_child(Some(&image));
                        button.add_css_class("uflinux-tray-icon");
                        let popover = gtk::Popover::new();
                        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
                        popover.set_child(Some(&content));
                        popover.set_parent(&button);
                        let weak = self.app.clone();
                        let output = surface
                            .monitor
                            .connector()
                            .map(|s| s.to_string())
                            .unwrap_or_default();
                        let target = popover.downgrade();
                        popover.connect_show(move |_| {
                            if let (Some(app), Some(popover)) = (weak.upgrade(), target.upgrade()) {
                                app.show_tray(&popover, &output);
                            }
                        });
                        let weak = self.app.clone();
                        popover.connect_hide(move |_| {
                            if let Some(app) = weak.upgrade() {
                                app.tray_closed();
                            }
                        });
                        let key = item.key.clone();
                        let weak = Rc::downgrade(self);
                        let menu = popover.clone();
                        let contents = content.clone();
                        button.connect_clicked(move |_| {
                            let Some(panel) = weak.upgrade() else { return };
                            if let Some(tray) = panel.tray.borrow().as_ref() {
                                if let Some(item) =
                                    tray.items().into_iter().find(|item| item.key == key)
                                {
                                    if item.item_is_menu {
                                        tray.show_menu(&item, &menu, &contents);
                                    } else {
                                        tray.activate(&item, "Activate", 0, 0);
                                    }
                                }
                            }
                        });
                        let key = item.key.clone();
                        let weak = Rc::downgrade(self);
                        let menu = popover.clone();
                        let contents = content.clone();
                        let click = gtk::GestureClick::new();
                        click.set_button(3);
                        click.connect_pressed(move |_, _, _, _| {
                            let Some(panel) = weak.upgrade() else { return };
                            if let Some(tray) = panel.tray.borrow().as_ref() {
                                if let Some(item) =
                                    tray.items().into_iter().find(|item| item.key == key)
                                {
                                    tray.show_menu(&item, &menu, &contents);
                                }
                            }
                        });
                        button.add_controller(click);
                        let key = item.key.clone();
                        let weak = Rc::downgrade(self);
                        let scroll = gtk::EventControllerScroll::new(
                            gtk::EventControllerScrollFlags::BOTH_AXES
                                | gtk::EventControllerScrollFlags::DISCRETE,
                        );
                        scroll.connect_scroll(move |_, dx, dy| {
                            let Some(panel) = weak.upgrade() else {
                                return glib::Propagation::Proceed;
                            };
                            if let Some(tray) = panel.tray.borrow().as_ref() {
                                if let Some(item) =
                                    tray.items().into_iter().find(|item| item.key == key)
                                {
                                    let horizontal = dx.abs() > dy.abs();
                                    let delta = if horizontal { dx } else { dy };
                                    tray.scroll(&item, (delta * 120.0) as i32, horizontal);
                                }
                            }
                            glib::Propagation::Stop
                        });
                        button.add_controller(scroll);
                        TrayButton {
                            button,
                            image,
                            popover,
                            content,
                            revision: item.menu_revision,
                            title: None,
                            cell,
                        }
                    });
                if button.revision != item.menu_revision {
                    button.revision = item.menu_revision;
                    if button.popover.is_visible() {
                        if let Some(tray) = self.tray.borrow().as_ref() {
                            tray.show_menu(item, &button.popover, &button.content);
                        }
                    }
                }
                if button.button.tooltip_text().as_deref() != Some(item.tooltip.as_str()) {
                    button.button.set_tooltip_text(Some(&item.tooltip));
                }
                if button.title.as_ref() != Some(&item.title) {
                    button
                        .button
                        .update_property(&[gtk::accessible::Property::Label(&item.title)]);
                    button.title = Some(item.title.clone());
                }
                if let Some(texture) = &item.pixmap {
                    if button.image.paintable().as_ref() != Some(texture.upcast_ref()) {
                        button.image.set_paintable(Some(texture));
                    }
                } else if button.image.icon_name().as_deref() != Some(item.icon.as_str()) {
                    button.image.set_icon_name(Some(&item.icon));
                }
                // Attaching a button that is already in the grid moves it, so a
                // registration or an output change re-lays the icons out without
                // rebuilding their menus or losing an open one.
                if button.cell != cell || button.button.parent().is_none() {
                    surface
                        .overflow_grid
                        .attach(&button.button, cell.0, cell.1, 1, 1);
                    button.cell = cell;
                }
            }
        }
    }
    fn update_windows(self: &Rc<Self>) {
        let snapshot = self.tracker.borrow().as_ref().map(Client::snapshot);
        let Some(mut snapshot) = snapshot else { return };
        if !self.prefs.borrow().all_desktops {
            snapshot.windows.retain(|w| w.current);
        }
        if self.taskbar.borrow().matches_windows(&snapshot.windows) {
            return;
        }
        let ids: HashSet<_> = snapshot.windows.iter().map(|w| w.id).collect();
        {
            let mut model = self.taskbar.borrow_mut();
            for id in self.window_ids.borrow().difference(&ids) {
                model.remove_window(*id);
            }
            for window in snapshot.windows {
                model.upsert_window(window);
            }
        }
        self.window_ids.replace(ids);
        self.render();
    }
    fn drop_target(self: &Rc<Self>, scroll: &gtk::ScrolledWindow) {
        let target = gtk::DropTarget::new(
            app_drag::app_type(),
            gdk::DragAction::COPY | gdk::DragAction::MOVE,
        );
        target.set_types(&[
            AppId::static_type(),
            ShellMove::static_type(),
            Movement::static_type(),
        ]);
        // Reject groups and standalone launchers before painting an insertion marker.
        target.connect_accept(|_, drop| {
            let formats = drop.formats();
            if formats.contains_type(Movement::static_type()) {
                return drop
                    .drag()
                    .and_then(|drag| drag.content().value(Movement::static_type()).ok())
                    .and_then(|v| v.get::<Movement>().ok())
                    .is_some_and(|batch| batch.0.app.is_some());
            }
            formats.contains_type(AppId::static_type())
                || formats.contains_type(ShellMove::static_type())
                || formats.contain_mime_type(app_drag::MIME)
        });
        let weak = Rc::downgrade(self);
        target.connect_motion(move |target, x, _| {
            if let Some(panel) = weak.upgrade() {
                panel.pin_gap(target, x, true);
            }
            if target
                .current_drop()
                .is_some_and(|d| d.actions().contains(gdk::DragAction::COPY))
            {
                gdk::DragAction::COPY
            } else {
                gdk::DragAction::MOVE
            }
        });
        let weak = Rc::downgrade(self);
        target.connect_leave(move |target| {
            if let Some(panel) = weak.upgrade() {
                panel.pin_gap(target, 0., false);
            }
        });
        let weak = Rc::downgrade(self);
        target.connect_drop(move |target, value, x, _| {
            let Some(panel) = weak.upgrade() else {
                return false;
            };
            let gap = panel.pin_gap(target, x, false);
            let (id, desktop) = if let Ok(AppId(id)) = value.get::<AppId>() {
                (id, None)
            } else if let Ok(ShellMove::Pin(id)) = value.get::<ShellMove>() {
                return panel.pinned(&id) && panel.insert_pin(&id, gap);
            } else if let Ok(Movement(batch)) = value.get::<Movement>() {
                let Some(app) = batch.app.clone() else {
                    return false;
                };
                (app, Some(batch.id.clone()))
            } else {
                return false;
            };
            if !app_drag::valid(&id)
                || !gio_unix::DesktopAppInfo::new(&id).is_some_and(|a| a.should_show())
                || !panel.insert_pin(&id, gap)
            {
                return false;
            }
            if let Some(item) = desktop {
                crate::desktop_icons::trash_pinned(item, id, panel.app.clone());
            }
            true
        });
        scroll.add_controller(target);
    }

    fn pin_gap(&self, target: &gtk::DropTarget, x: f64, show: bool) -> usize {
        let Some(widget) = target.widget() else {
            return 0;
        };
        let surfaces = self.surfaces.borrow();
        let Some(surface) = surfaces.iter().find(|s| s.tasks.is_ancestor(&widget)) else {
            return 0;
        };
        let mut state = surface.insertion.borrow_mut();
        let scroll = widget
            .downcast_ref::<gtk::ScrolledWindow>()
            .map_or(0., |w| w.hadjustment().value());
        let size = (widget.width(), surface.tasks.width(), scroll);
        if state.allocation != Some(size) {
            state.midpoints.clear();
            state
                .midpoints
                .extend(self.taskbar.borrow().pinned().iter().filter_map(|id| {
                    let button = &surface.buttons.get(id)?.button;
                    let rect = button.compute_bounds(&widget)?;
                    Some((f64::from(rect.x() + rect.width() / 2.), button.clone()))
                }));
            state.allocation = Some(size);
            surface.preview.close();
        }
        let gap = state.midpoints.iter().filter(|(at, _)| x >= *at).count();
        let next = if !show {
            None
        } else if let Some((_, b)) = state.midpoints.get(gap) {
            Some((b.clone(), "insert-before"))
        } else {
            state
                .midpoints
                .last()
                .map(|(_, b)| (b.clone(), "insert-after"))
        };
        if state.marker != next {
            state.clear();
            if let Some((b, class)) = &next {
                b.add_css_class(class)
            }
            state.marker = next;
        }
        if !show {
            state.midpoints.clear();
            state.allocation = None
        }
        gap
    }

    fn insert_pin(self: &Rc<Self>, id: &str, gap: usize) -> bool {
        let old = self.taskbar.borrow().pinned().to_vec();
        self.taskbar.borrow_mut().insert_pin(id, gap);
        self.commit_pins(old)
    }

    fn commit_pins(self: &Rc<Self>, old: Vec<String>) -> bool {
        if let Err(error) = self.save_pinned() {
            self.taskbar.borrow_mut().set_pinned(old);
            if let Some(app) = self.app.upgrade() {
                app.notifications
                    .report(&crate::tr("Could not save taskbar launchers"), &error);
            }
            return false;
        }
        self.render();
        true
    }

    fn render(self: &Rc<Self>) {
        let groups = self.taskbar.borrow().groups();
        let wanted: HashSet<_> = groups.iter().map(|group| group.id.as_str()).collect();
        for surface in self.surfaces.borrow_mut().iter_mut() {
            let insertion = surface.insertion.get_mut();
            insertion.clear();
            insertion.midpoints.clear();
            insertion.allocation = None;
            surface.buttons.retain(|id, item| {
                if wanted.contains(id.as_str()) {
                    true
                } else {
                    item.menu.popdown();
                    surface.tasks.remove(&item.button);
                    false
                }
            });
            let mut previous: Option<gtk::Button> = None;
            for group in &groups {
                let item = surface.buttons.entry(group.id.clone()).or_insert_with(|| {
                    let button = gtk::Button::new();
                    button.add_css_class("panel-task");
                    let menu = gtk::Popover::builder()
                        .position(gtk::PositionType::Top)
                        .has_arrow(false)
                        .build();
                    menu.add_css_class("uflinux-popup-surface");
                    menu.add_css_class("uflinux-task-popup");
                    menu.set_parent(&button);
                    let output = surface
                        .monitor
                        .connector()
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    let weak = Rc::downgrade(self);
                    menu.connect_hide(move |_| {
                        if let Some(panel) = weak.upgrade() {
                            if let Some(app) = panel.app.upgrade() {
                                app.task_closed();
                            }
                        }
                    });
                    surface.preview.attach(&button, &menu, &group.id);
                    let click = gtk::GestureClick::new();
                    click.set_button(3);
                    let context_id = group.id.clone();
                    let context_menu = menu.clone();
                    let context_preview = Rc::downgrade(&surface.preview);
                    let context_output = output.clone();
                    let weak = Rc::downgrade(self);
                    click.connect_pressed(move |_, _, _, _| {
                        let Some(panel) = weak.upgrade() else { return };
                        context_menu.popdown();
                        if let Some(preview) = context_preview.upgrade() {
                            preview.close();
                        }
                        let Some(group) = panel
                            .taskbar
                            .borrow()
                            .groups()
                            .into_iter()
                            .find(|g| g.id == context_id)
                        else {
                            return;
                        };
                        let Some(column) = panel.task_menu(&context_menu, &group) else {
                            return;
                        };
                        if let Some(app) = panel.app.upgrade() {
                            app.hide_except_task(&context_menu);
                            app.task_opened(&context_output);
                        }
                        context_menu.set_child(Some(&column));
                        context_menu.popup();
                    });
                    button.add_controller(click);
                    // A running app can be pinned after this button was made.
                    let drag = gtk::DragSource::new();
                    drag.set_actions(gdk::DragAction::MOVE);
                    let weak = Rc::downgrade(self);
                    let id = group.id.clone();
                    let preview = Rc::downgrade(&surface.preview);
                    drag.connect_prepare(move |source, _, _| {
                        let panel = weak.upgrade()?;
                        if !panel.pinned(&id) {
                            return None;
                        }
                        if let Some(preview) = preview.upgrade() {
                            preview.close();
                        }
                        let group = panel
                            .taskbar
                            .borrow()
                            .groups()
                            .into_iter()
                            .find(|g| g.id == id)?;
                        app_drag::icon(source, &source.widget()?, &group.icon);
                        Some(ShellMove::Pin(id.clone()).content())
                    });
                    button.add_controller(drag);
                    let image = gtk::Image::new();
                    image.set_pixel_size(24);
                    button.set_child(Some(&image));
                    let group_id = group.id.clone();
                    let weak = Rc::downgrade(self);
                    let preview = Rc::downgrade(&surface.preview);
                    button.connect_clicked(move |_| {
                        let Some(panel) = weak.upgrade() else { return };
                        if let Some(preview) = preview.upgrade() {
                            preview.close();
                        }
                        let action = panel
                            .taskbar
                            .borrow()
                            .groups()
                            .into_iter()
                            .find(|g| g.id == group_id)
                            .and_then(|g| g.activate());
                        match action {
                            Some(Activation::Launch(id)) => {
                                panel.launch(&id, false);
                            }
                            Some(Activation::Activate(id)) => {
                                if let Some(tracker) = panel.tracker.borrow_mut().as_mut() {
                                    let _ = tracker.send(Command::Activate(id));
                                }
                            }
                            Some(Activation::Minimize(id)) => {
                                if let Some(tracker) = panel.tracker.borrow_mut().as_mut() {
                                    let _ = tracker.send(Command::Minimize(id));
                                }
                            }
                            None => {}
                        }
                    });
                    surface.tasks.append(&button);
                    TaskButton {
                        button,
                        image,
                        icon: String::new(),
                        label: None,
                        open: false,
                        focused: false,
                        menu,
                    }
                });
                if item.icon != group.icon {
                    if let Ok(icon) = gio::Icon::for_string(&group.icon) {
                        item.image.set_from_gicon(&icon);
                    } else {
                        item.image.set_icon_name(Some("application-x-executable"));
                    }
                    item.icon.clone_from(&group.icon);
                }
                let open = !group.windows.is_empty();
                let renamed = item.label.as_ref() != Some(&group.name);
                if renamed {
                    item.button
                        .update_property(&[gtk::accessible::Property::Label(&group.name)]);
                    item.label = Some(group.name.clone());
                }
                if renamed || open != item.open {
                    item.button
                        .set_tooltip_text((!open).then_some(group.name.as_str()));
                }
                let focused = group.windows.iter().any(|w| w.focused);
                for (class, enabled, current) in [
                    ("open", open, &mut item.open),
                    ("focused", focused, &mut item.focused),
                ] {
                    if enabled != *current {
                        *current = enabled;
                        if enabled {
                            item.button.add_css_class(class);
                        } else {
                            item.button.remove_css_class(class);
                        }
                    }
                }
                if item.button.prev_sibling().as_ref() != previous.as_ref().map(|b| b.upcast_ref())
                {
                    surface
                        .tasks
                        .reorder_child_after(&item.button, previous.as_ref());
                }
                previous = Some(item.button.clone());
            }
            surface.preview.update(&groups);
        }
    }
    fn launch(&self, id: &str, new_window: bool) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let Some(info) = gio_unix::DesktopAppInfo::new(id) else {
            app.notifications.report(
                &crate::tr("Application unavailable"),
                &crate::tr("{id} could not be found. Right-click its icon to unpin it.")
                    .replace("{id}", id),
            );
            return;
        };
        let info = crate::graphics::prepare(info);
        let context = gtk::gdk::Display::default()
            .as_ref()
            .map(crate::graphics::launch_context);
        if new_window && info.list_actions().iter().any(|a| a == "new-window") {
            info.launch_action("new-window", context.as_ref());
            return;
        }
        let notices = app.notifications.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = info.launch_uris_future(&[], context.as_ref()).await {
                notices.report(
                    &format!("Could not open {}", info.display_name()),
                    &e.to_string(),
                );
            }
        });
    }

    /// Persist the favorites order so the taskbar survives a restart.
    fn save_pinned(&self) -> Result<(), String> {
        let pinned = self.taskbar.borrow().pinned().to_vec();
        settings_core::files::save_json(&taskbar_config_path(), &TaskbarConfig { pinned }, 0o644)
    }

    /// Contents for a task button's right-click menu, with
    /// one row per window plus the pin/launch/close-all actions. Returns `None`
    /// when there is nothing to show so the popover stays closed. The whole
    /// menu is rebuilt on demand and thrown away with the popover, keeping the
    /// panel's steady-state cost independent of how many menus a session opens.
    fn task_menu(self: &Rc<Self>, menu: &gtk::Popover, group: &Group) -> Option<gtk::Box> {
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.add_css_class("uflinux-task-menu");
        let heading = gtk::Label::new(Some(&group.name));
        heading.set_halign(gtk::Align::Start);
        heading.add_css_class("uflinux-task-heading");
        column.append(&heading);
        let application = group.pinned || group.id.contains('.');
        let mut windows = Vec::with_capacity(group.windows.len());
        for window in &group.windows {
            windows.push((window.id, window.title.clone()));
        }
        for (window_id, title) in &windows {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            let activate = task_button(
                if title.is_empty() { &group.name } else { title },
                "uflinux-menu-focus-windows-symbolic",
            );
            activate.set_hexpand(true);
            activate.set_halign(gtk::Align::Fill);
            activate.add_css_class("uflinux-task-row");
            let weak = Rc::downgrade(self);
            let popup = menu.clone();
            let window_id = *window_id;
            activate.connect_clicked(move |_| {
                popup.popdown();
                if let Some(panel) = weak.upgrade() {
                    if let Some(tracker) = panel.tracker.borrow_mut().as_mut() {
                        let _ = tracker.send(Command::Activate(window_id));
                    }
                }
            });
            row.append(&activate);
            let close = gtk::Button::from_icon_name("window-close-symbolic");
            close.set_tooltip_text(Some(&crate::tr("Close window")));
            close.add_css_class("flat");
            let weak = Rc::downgrade(self);
            let popup = menu.clone();
            close.connect_clicked(move |_| {
                popup.popdown();
                if let Some(panel) = weak.upgrade() {
                    if let Some(tracker) = panel.tracker.borrow_mut().as_mut() {
                        let _ = tracker.send(Command::Close(window_id));
                    }
                }
            });
            row.append(&close);
            column.append(&row);
        }
        if application {
            let can_create = gio_unix::DesktopAppInfo::new(&group.id)
                .is_some_and(|info| info.list_actions().iter().any(|a| a == "new-window"));
            let existing = group.windows.first().map(|w| w.id);
            let (label, symbol) = if can_create {
                (mark("New Window"), "uflinux-menu-new-window-symbolic")
            } else if existing.is_some() {
                (mark("Activate"), "uflinux-menu-focus-windows-symbolic")
            } else {
                (mark("Open"), "uflinux-menu-media-playback-start-symbolic")
            };
            let launch = task_button(&crate::tr(label), symbol);
            launch.set_halign(gtk::Align::Fill);
            launch.add_css_class("uflinux-task-row");
            let weak = Rc::downgrade(self);
            let popup = menu.clone();
            let id = group.id.clone();
            launch.connect_clicked(move |_| {
                popup.popdown();
                let Some(panel) = weak.upgrade() else { return };
                if let Some(id) = existing.filter(|_| !can_create) {
                    if let Some(tracker) = panel.tracker.borrow_mut().as_mut() {
                        let _ = tracker.send(Command::Activate(id));
                    }
                } else {
                    panel.launch(&id, can_create);
                }
            });
            column.append(&launch);

            let pin_label = if group.pinned {
                crate::tr("Unpin from taskbar")
            } else {
                crate::tr("Pin to taskbar")
            };
            let pin = task_button(
                &pin_label,
                if group.pinned {
                    "uflinux-menu-list-remove-symbolic"
                } else {
                    "uflinux-menu-view-pin-symbolic"
                },
            );
            pin.set_halign(gtk::Align::Fill);
            pin.add_css_class("uflinux-task-row");
            let weak = Rc::downgrade(self);
            let popup = menu.clone();
            let id = group.id.clone();
            pin.connect_clicked(move |_| {
                popup.popdown();
                let Some(panel) = weak.upgrade() else { return };
                panel.toggle_pin(&id);
            });
            column.append(&pin);
        }
        if windows.len() > 1 {
            let close_all = task_button(
                &crate::tr("Close all windows"),
                "uflinux-menu-window-close-symbolic",
            );
            close_all.set_halign(gtk::Align::Fill);
            close_all.add_css_class("uflinux-task-row");
            let weak = Rc::downgrade(self);
            let popup = menu.clone();
            let ids = windows.iter().map(|(id, _)| *id).collect::<Vec<_>>();
            close_all.connect_clicked(move |_| {
                popup.popdown();
                if let Some(panel) = weak.upgrade() {
                    if let Some(tracker) = panel.tracker.borrow_mut().as_mut() {
                        for window_id in &ids {
                            let _ = tracker.send(Command::Close(*window_id));
                        }
                    }
                }
            });
            column.append(&close_all);
        }
        if windows.is_empty() && !application {
            return None;
        }
        Some(column)
    }

    fn sync(self: &Rc<Self>, monitors: &gio::ListModel) {
        let current: Vec<_> = (0..monitors.n_items())
            .filter_map(|i| monitors.item(i)?.downcast::<gtk::gdk::Monitor>().ok())
            // A display whose compositor connection broke mid-hotplug keeps
            // the old monitor objects in the list, marked invalid, until the
            // whole list is rebuilt. Building a surface for one of those
            // addresses a wl_output the compositor already destroyed, which
            // the protocol answers by killing the client.
            .filter(|monitor| monitor.is_valid())
            .collect();
        self.surfaces.borrow_mut().retain(|surface| {
            let keep = current.contains(&surface.monitor);
            if !keep {
                for item in surface.tray_buttons.values() {
                    item.popover.unparent();
                }
                surface.overflow_popover.unparent();
                surface.preview.close();
                surface.window.close();
            }
            keep
        });
        for monitor in current {
            if self.surfaces.borrow().iter().any(|s| s.monitor == monitor) {
                continue;
            }
            if let Some(surface) = self.create(&monitor) {
                self.surfaces.borrow_mut().push(surface);
            }
        }
        self.render();
        self.render_tray();
    }
    fn create(self: &Rc<Self>, monitor: &gtk::gdk::Monitor) -> Option<Surface> {
        let app = self.app.upgrade()?;
        let window = gtk::ApplicationWindow::builder()
            .application(&app.application)
            .title(crate::tr("UFlinux panel"))
            .decorated(false)
            .build();
        if gtk4_layer_shell::is_supported() {
            window.init_layer_shell();
            window.set_namespace(Some("uflinux-desktop-panel"));
            window.set_layer(Layer::Top);
            window.set_monitor(Some(monitor));
            window.set_anchor(Edge::Bottom, true);
            window.set_anchor(Edge::Left, true);
            window.set_anchor(Edge::Right, true);
            window.set_exclusive_zone(crate::popup::PANEL_HEIGHT);
            window.set_keyboard_mode(KeyboardMode::None);
        } else if uflinux_settings_daemon::compositor::active() {
            if let Some(connector) = monitor.connector() {
                window.set_title(Some(&format!("uflinux:panel:{connector}")));
                window.set_default_size(monitor.geometry().width(), crate::popup::PANEL_HEIGHT);
            }
        }
        window.add_css_class("uflinux-panel");
        window.connect_realize(|window| {
            if window
                .renderer()
                .is_some_and(|renderer| renderer.is::<gtk::gsk::CairoRenderer>())
            {
                window.add_css_class("software-renderer");
            }
        });
        window.set_height_request(crate::popup::PANEL_HEIGHT);
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("panel-strip");
        let start = panel_icon_button("uflinux-start-symbolic", 24);
        let label = crate::tr("Start");
        start.set_tooltip_text(Some(&label));
        start.update_property(&[gtk::accessible::Property::Label(&label)]);
        let weak = self.app.clone();
        let output = monitor
            .connector()
            .map(|s| s.to_string())
            .unwrap_or_default();
        start.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.toggle(&output);
            }
        });
        root.append(&start);
        let search = gtk::Button::new();
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.set_valign(gtk::Align::Center);
        content.append(&gtk::Image::from_icon_name("system-search-symbolic"));
        let search_label = gtk::Label::new(None);
        search_label.set_xalign(0.);
        search_label.set_hexpand(true);
        search.set_hexpand(false);
        search_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        content.append(&search_label);
        search.set_child(Some(&content));
        search.set_tooltip_text(Some(&crate::tr("Search (Super+S)")));
        search.update_property(&[gtk::accessible::Property::Label(&crate::tr("Search"))]);
        let weak = self.app.clone();
        let output = monitor.connector().unwrap_or_default();
        search.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.open_menu(&output, true)
            }
        });
        root.append(&search);
        let mut popup_buttons = vec![("start", start), ("search", search.clone())];
        let overview = panel_icon_button("workspace-switcher-symbolic", 20);
        let desktop = gtk::Button::new();
        desktop.add_css_class("show-desktop");
        for (button, label, command) in [
            (
                &overview,
                crate::tr("Overview (Super+Tab)"),
                Command::Overview,
            ),
            (
                &desktop,
                crate::tr("Show desktop (Super+D)"),
                Command::ShowDesktop,
            ),
        ] {
            button.set_tooltip_text(Some(&label));
            button.update_property(&[gtk::accessible::Property::Label(&label)]);
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(panel) = weak.upgrade() {
                    if let Some(app) = panel.app.upgrade() {
                        app.hide()
                    }
                    if let Some(tracker) = panel.tracker.borrow_mut().as_mut() {
                        let _ = tracker.send(command);
                    }
                }
            });
        }
        root.append(&overview);
        let tasks = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        tasks.set_margin_start(4);
        let task_scroll = gtk::ScrolledWindow::builder()
            .child(&tasks)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let adjustment = task_scroll.hadjustment();
        wheel.connect_scroll(move |_, _, dy| {
            adjustment.set_value(adjustment.value() + dy * 44.);
            glib::Propagation::Stop
        });
        task_scroll.add_controller(wheel);
        self.drop_target(&task_scroll);
        root.append(&task_scroll);
        let preview = Preview::new(self, &tasks, monitor);

        // StatusNotifier icons live behind a single chevron, as on Windows, so a
        // dozen background apps do not push the clock off a small panel. The
        // chevron stays hidden until an item registers.
        let grid = gtk::Grid::new();
        grid.set_column_homogeneous(true);
        grid.set_row_homogeneous(true);
        grid.set_column_spacing(2);
        grid.set_row_spacing(2);
        grid.add_css_class("uflinux-tray-flyout");
        let scroll = gtk::ScrolledWindow::builder()
            .child(&grid)
            // The grid is at most TRAY_MAX_COLUMNS wide, so it always fits
            // horizontally and only ever needs to scroll vertically. An
            // External/Always policy here would clip the last column instead.
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_height(TRAY_FLYOUT_MAX_HEIGHT)
            .build();
        scroll.add_css_class("uflinux-tray-scroll");
        let overflow_popover = gtk::Popover::builder()
            .child(&scroll)
            .position(gtk::PositionType::Top)
            .has_arrow(false)
            .build();
        overflow_popover.add_css_class("uflinux-popup-surface");
        overflow_popover.add_css_class("uflinux-tray-popover");
        // A plain button rather than a MenuButton: GTK exposes a MenuButton as
        // a combo box with no accessibility action, which would leave the
        // chevron unreachable to assistive tech and to the a11y test harness.
        let overflow = gtk::Button::from_icon_name("pan-up-symbolic");
        overflow.add_css_class("uflinux-tray-chevron");
        overflow.set_tooltip_text(Some(&crate::tr("Hidden icons")));
        overflow_popover.set_parent(&overflow);
        overflow.set_visible(false);
        let weak = self.app.clone();
        let output = monitor
            .connector()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let target = overflow_popover.downgrade();
        overflow_popover.connect_show(move |_| {
            if let (Some(app), Some(popover)) = (weak.upgrade(), target.upgrade()) {
                app.show_tray(&popover, &output);
            }
        });
        let weak = self.app.clone();
        overflow_popover.connect_hide(move |_| {
            if let Some(app) = weak.upgrade() {
                app.tray_closed();
            }
        });
        let open = overflow.clone();
        overflow_popover.connect_show(move |_| open.add_css_class("open"));
        let closed = overflow.clone();
        overflow_popover.connect_hide(move |_| closed.remove_css_class("open"));
        let toggle = overflow_popover.clone();
        overflow.connect_clicked(move |_| {
            if toggle.is_visible() {
                toggle.popdown();
            } else {
                toggle.popup();
            }
        });
        root.append(&overflow);
        let recording = crate::recording_indicator::Indicator::new();
        root.append(recording.widget());
        let overflow_columns = Self::flyout_columns(monitor);
        scroll.set_max_content_width(overflow_columns * TRAY_CELL);
        let buttons = [
            ("network", "network-offline-symbolic"),
            ("bluetooth", "bluetooth-disabled-symbolic"),
            ("sound", "audio-volume-muted-symbolic"),
            ("power", "thunderbolt-symbolic"),
        ]
        .map(|(name, fallback)| {
            let button = gtk::Button::from_icon_name(fallback);
            let weak = self.app.clone();
            let output = monitor
                .connector()
                .map(|s| s.to_string())
                .unwrap_or_default();
            button.connect_clicked(move |_| {
                if let Some(app) = weak.upgrade() {
                    app.open_quick(name, &output);
                }
            });
            button.add_css_class("quick-button");
            root.append(&button);
            popup_buttons.push((name, button.clone()));
            button.downgrade()
        });
        // Derive all labels once per snapshot and output. A volume update
        // should not invalidate the other three buttons or their AT-SPI labels.
        app.quick
            .bind_for(settings_ui::app::Surface::Full, &root, move |snapshot| {
                // The service ships these in English; the shell translates them here.
                let [network, sound, power] =
                    settings_core::panel::status_in(snapshot, |text| crate::tr(text));
                let bt = &snapshot.bluetooth;
                let bluetooth = if bt.available {
                    let count = bt.devices.iter().filter(|d| d.connected).count();
                    Some(if !bt.powered {
                        (
                            "bluetooth-disabled-symbolic".into(),
                            mark("Bluetooth off").into(),
                        )
                    } else if count == 0 {
                        (
                            "bluetooth-active-symbolic".into(),
                            mark("Bluetooth on").into(),
                        )
                    } else {
                        (
                            "bluetooth-active-symbolic".into(),
                            crate::tr(mark("Bluetooth · {count} connected"))
                                .replace("{count}", &count.to_string()),
                        )
                    })
                } else {
                    None
                };
                for (target, status) in
                    buttons
                        .iter()
                        .zip([Some(network), bluetooth, Some(sound), Some(power)])
                {
                    let Some(button) = target.upgrade() else {
                        continue;
                    };
                    if button.get_visible() != status.is_some() {
                        button.set_visible(status.is_some());
                    }
                    let Some((icon, label)) = status else {
                        continue;
                    };
                    if button.icon_name().as_deref() != Some(icon.as_str()) {
                        button.set_icon_name(&icon);
                    }
                    if button.tooltip_text().as_deref() != Some(label.as_str()) {
                        button.set_tooltip_text(Some(&label));
                        button.update_property(&[gtk::accessible::Property::Label(&label)]);
                    }
                }
            });
        let clock_label = gtk::Label::new(None);
        clock_label.add_css_class("desktop-clock");
        let clock_time = gtk::Label::new(None);
        if let Ok(now) = glib::DateTime::now_local() {
            let (panel, header) = clock_text(&now);
            clock_label.set_text(&panel);
            clock_time.set_text(&header);
        }
        let weak_panel = Rc::downgrade(self);
        let last_zone = RefCell::new(String::new());
        app.quick.bind_for(
            settings_ui::app::Surface::Full,
            &clock_label,
            move |snapshot| {
                if *last_zone.borrow() != snapshot.datetime.timezone {
                    last_zone.replace(snapshot.datetime.timezone.clone());
                    if let Some(panel) = weak_panel.upgrade() {
                        panel.update_clock();
                    }
                }
            },
        );
        let button = gtk::MenuButton::new();
        let clock_contents = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        clock_contents.append(&clock_label);
        app.notifications.add_indicator(&clock_contents);
        button.set_child(Some(&clock_contents));
        button.set_tooltip_text(Some(&crate::tr("Date and time")));
        let clock = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Top)
            .build();
        clock.add_css_class("uflinux-popup-surface");
        let clock_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        clock_card.add_css_class("uflinux-clock-card");
        clock_card.set_size_request(360, -1);
        let today = glib::DateTime::now_local().ok();
        let format_date = |date: &glib::DateTime| {
            uflinux_locale::format::wall_time(
                date.to_unix(),
                date.utc_offset().as_microseconds(),
                2,
            )
            .or_else(|| {
                date.format("%A, %d %B %Y")
                    .ok()
                    .map(|text| text.to_string())
            })
            .unwrap_or_else(|| "Calendar".to_string())
        };
        let clock_header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let heading = gtk::Label::new(Some(
            &today
                .as_ref()
                .map_or_else(|| "Calendar".to_string(), &format_date),
        ));
        heading.add_css_class("uflinux-clock-heading");
        heading.set_hexpand(true);
        heading.set_xalign(0.0);
        clock_header.append(&heading);
        clock_time.add_css_class("uflinux-clock-time");
        clock_header.append(&clock_time);
        clock_card.append(&clock_header);
        let calendar = gtk::Calendar::builder().show_day_names(true).build();
        if let Some(today) = today.as_ref() {
            show_day(&calendar, today);
        }
        let today_button = gtk::Button::with_label(&crate::tr("Today"));
        today_button.add_css_class("flat");
        today_button.connect_clicked({
            let calendar = calendar.clone();
            move |_| {
                if let Ok(now) = glib::DateTime::now_local() {
                    show_day(&calendar, &now);
                }
            }
        });
        calendar.connect_day_selected(move |calendar| {
            heading.set_label(&format_date(&calendar.date()));
        });
        clock_card.append(&calendar);
        clock_card.append(&today_button);
        let notifications = gtk::Box::new(gtk::Orientation::Vertical, 6);
        clock_card.prepend(&gtk::Separator::new(gtk::Orientation::Horizontal));
        clock_card.prepend(&notifications);
        clock.set_child(Some(&clock_card));
        button.set_popover(Some(&clock));
        let weak = self.app.clone();
        let clock_weak = clock.downgrade();
        let output = monitor
            .connector()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let shown = notifications.clone();
        clock.connect_show(move |_| {
            if let Some(app) = weak.upgrade() {
                if let Some(clock) = clock_weak.upgrade() {
                    app.show_clock(&clock, &output);
                    app.notifications.open(&shown);
                }
            }
        });
        let weak = self.app.clone();
        clock.connect_hide(move |_| {
            if let Some(app) = weak.upgrade() {
                app.notifications.close(&notifications);
                app.clock_closed();
            }
        });
        root.append(&button);
        root.append(&desktop);
        window.set_child(Some(&root));
        let weak = self.app.clone();
        window.add_tick_callback(move |_, clock| {
            let paint = std::rc::Rc::new(std::cell::RefCell::new(None));
            let handler = paint.clone();
            let weak = weak.clone();
            let id = clock.connect_after_paint(move |clock| {
                if let Some(id) = handler.borrow_mut().take() {
                    clock.disconnect(id);
                }
                if let Some(app) = weak.upgrade() {
                    app.refresh.painted();
                    // External UDisks clients (including GNOME Disks) cannot
                    // call our private readiness method. Register once, off
                    // the UI thread, after the first frame has been presented.
                    app.ensure_agent();
                }
            });
            paint.replace(Some(id));
            glib::ControlFlow::Break
        });
        let surface = Surface {
            popup_buttons,
            search,
            search_label,
            overview,
            desktop,
            _recording: recording,
            overflow,
            overflow_popover,
            overflow_scroll: scroll,
            overflow_grid: grid,
            overflow_columns,
            tray_buttons: HashMap::new(),
            monitor: monitor.clone(),
            window,
            tasks,
            insertion: Default::default(),
            preview,
            buttons: HashMap::new(),
            clock,
            clock_label,
            clock_time,
        };
        let weak = Rc::downgrade(self);
        monitor.connect_notify_local(Some("geometry"), move |monitor, _| {
            if let Some(panel) = weak.upgrade()
                && let Ok(surfaces) = panel.surfaces.try_borrow()
            {
                for s in surfaces.iter().filter(|s| &s.monitor == monitor) {
                    s.controls(&panel.prefs.borrow());
                }
            }
        });
        surface.controls(&self.prefs.borrow());
        surface.window.present();
        Some(surface)
    }
}

fn clock_text(now: &glib::DateTime) -> (String, String) {
    let local = |style, fallback: &str| {
        uflinux_locale::format::wall_time(now.to_unix(), now.utc_offset().as_microseconds(), style)
            .unwrap_or_else(|| now.format(fallback).unwrap_or_default().into())
    };
    let time = local(0, "%H:%M");
    (format!("{time}\n{}", local(1, "%d/%m/%Y")), time)
}
