//! On-demand activities surface. Mutter paints shared window textures inside
//! the buttons' logical rectangles. GTK owns focus, drag targets and search.
use crate::{
    app::App,
    start_search::{Options, Search},
};
use gtk::{gdk, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
const BUS: &str = "org.uflinux.Compositor1";
const PATH: &str = "/org/uflinux/Compositor1";
mod grid;
mod model;
mod results;
mod spread;
mod storage;
mod swipe;
pub(crate) use results::Terms;
pub(crate) use storage::GridStore;

use gtk::StackTransitionType as Transition;
use model::{Library, Slot};
use settings_core::desktop::Layout;
use settings_ui::app::search_index;
use uflinux_desktop::taskbar::Group;
type Window = (u64, String, String, i32, i32, i32, i32);
type Spaces = Vec<Vec<Window>>;
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Windows,
    Apps,
    Folder(usize),
}

type Rect = (u64, i32, i32, i32, i32);
// Retain just the landing page while looking at windows. Its icon
// paintables and input controllers can be reused on the next toggle.
struct LandingPage {
    stage: gtk::Fixed,
    targets: Vec<gtk::Button>,
    pages: usize,
    columns: usize,
    bounds: (i32, i32),
}

pub struct Overview {
    landing: RefCell<Option<LandingPage>>,
    app: Weak<App>,
    window: gtk::ApplicationWindow,
    monitor: gdk::Monitor,
    monitor_watch: RefCell<Option<glib::SignalHandlerId>>,
    inset: (i32, i32),
    stage: RefCell<gtk::Fixed>,
    stack: gtk::Stack,
    root: gtk::Fixed,
    dash: Option<gtk::Box>,
    strip: gtk::Fixed,
    thumbnail_count: Cell<u32>,
    page: Cell<usize>,
    pages: Cell<usize>,
    parent_page: Cell<usize>,
    loading: Cell<bool>,
    library: RefCell<Option<Library>>,
    settings: std::cell::OnceCell<Vec<search_index::Entry>>,
    origin: (i32, i32),
    speed: Cell<u32>,
    last_scroll: Cell<i64>,
    generation: Cell<u64>,
    rects: RefCell<Vec<Rect>>,
    preview_ready: Cell<bool>,
    last_groups: RefCell<Vec<(String, bool, bool)>>,
    drag: RefCell<Option<grid::Drag>>,
    menu: RefCell<Option<gtk::Popover>>,
    focus_name: glib::WeakRef<gtk::Entry>,

    bar: gtk::Overlay,
    semantic: gtk::ToggleButton,
    entry: gtk::SearchEntry,
    taskbar_search: Cell<bool>,
    view: Cell<View>,
    search: Rc<Search>,
    options: Cell<Options>,
    results_page: RefCell<Option<results::Page>>,
    results_queued: Cell<bool>,
    selection_lost: Cell<bool>,
    result_keys: RefCell<Vec<results::Key>>,
    chosen: RefCell<Option<results::Key>>,
    state: RefCell<(u32, Spaces)>,
    // Index in the active workspace, hit target and hover caption.
    titles: RefCell<Vec<(usize, gtk::Button, gtk::Label)>>,
    targets: RefCell<Vec<gtk::Button>>,
    selected: Cell<usize>,
    columns: Cell<usize>,
    bus: gio::DBusConnection,
    subscription: RefCell<Option<gio::SignalSubscription>>,
    pending: Cell<bool>,
    returning: Cell<bool>,
    dirty: Cell<bool>,
    size: (i32, i32),
}

impl App {
    pub fn close_overview(&self) {
        if let Some(view) = self.activities.take() {
            if let Some(panel) = self.panel.borrow().as_ref() {
                panel.overview_visible(&view.monitor, false);
            }
            view.subscription.take();
            view.close_menu();
            view.search.stop();
            if let Some(handler) = view.monitor_watch.take() {
                view.monitor.disconnect(handler);
            }
            view.window.destroy();
            // Expire the desktop cache independently of the surface.
            if let Some(app) = view.app.upgrade() {
                app.expire_overview_cache();
            }
        }
    }

    pub fn overview(self: &Rc<Self>, output: &str, apps: bool) {
        let current = self.activities.borrow().clone();
        if let Some(view) = current {
            if apps && (view.view.get() != View::Apps || !view.entry.text().is_empty()) {
                view.enter(View::Apps);
            } else {
                self.close_overview();
            }
            return;
        }
        self.hide();
        let Some(bus) = self.application.dbus_connection() else {
            return;
        };
        let window = gtk::ApplicationWindow::builder()
            .application(&self.application)
            .title(crate::tr("Overview"))
            .decorated(false)
            .build();
        window.add_css_class("activities");
        window.init_layer_shell();
        window.set_layer(Layer::Top);
        window.set_namespace(Some("uflinux-activities"));
        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        let Some(monitor) = crate::popup::select_monitor(&window, output) else {
            window.destroy();
            return;
        };
        window.set_monitor(Some(&monitor));
        let g = monitor.geometry();
        let entry = gtk::SearchEntry::builder()
            .placeholder_text(crate::tr("Search apps and files"))
            .build();
        let d = self.quick.appearance().desktop;
        let mut insets = d.insets();
        if d.layout.dock() {
            insets[d.layout.edge(d.positions) as usize] = d.layout.dock_extent();
        }
        let [bottom, left, right, top] = insets;
        let width = (g.width() - left - right).max(1);
        let height = (g.height() - top - bottom).max(1);
        entry.set_search_delay(60);
        let root = gtk::Fixed::new();
        root.set_overflow(gtk::Overflow::Hidden);
        let stack = gtk::Stack::new();
        stack.set_size_request(width, height);
        root.put(&stack, 0., 0.);
        let strip = gtk::Fixed::new();
        root.put(&strip, 0., 0.);
        let overlay = gtk::Overlay::new();
        if d.layout == Layout::Gate {
            overlay.add_css_class("floating-dock-area");
        }
        overlay.set_margin_start(left);
        overlay.set_margin_end(right);
        overlay.set_margin_top(top);
        overlay.set_margin_bottom(bottom);
        overlay.set_child(Some(&root));
        let dash = (d.layout == Layout::Gnome).then(|| {
            let dash = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            dash.add_css_class("dash");
            let scroll = gtk::ScrolledWindow::builder()
                .child(&dash)
                .propagate_natural_width(true)
                .max_content_width((width - 36).max(1))
                .vscrollbar_policy(gtk::PolicyType::Never)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::End)
                .margin_bottom(14)
                .build();
            overlay.add_overlay(&scroll);
            dash
        });
        let (bar, semantic) = crate::assistant::search_bar(&entry);
        bar.set_halign(gtk::Align::Center);
        bar.set_valign(gtk::Align::Start);
        bar.set_margin_top(if height < 660 { 12 } else { 24 });
        entry.add_css_class("overview-search");
        entry.set_width_request((width / 4).clamp(420, 560).min(width - 32));
        overlay.add_overlay(&bar);
        window.set_child(Some(&overlay));
        let v = Rc::new(Overview {
            landing: Default::default(),
            window,
            monitor: monitor.clone(),
            monitor_watch: Default::default(),
            inset: (left, top),
            app: Rc::downgrade(self),
            stage: Default::default(),
            root,
            stack,
            dash,
            strip,
            thumbnail_count: Default::default(),
            page: Default::default(),
            pages: Cell::new(1),
            parent_page: Default::default(),
            loading: Cell::new(false),
            library: Default::default(),
            settings: Default::default(),
            origin: (g.x() + left, g.y() + top),
            speed: Cell::new(0),
            last_scroll: Default::default(),
            generation: Default::default(),
            rects: Default::default(),
            preview_ready: Default::default(),
            last_groups: Default::default(),
            drag: Default::default(),
            menu: Default::default(),
            focus_name: Default::default(),
            bar,
            semantic,
            entry,
            taskbar_search: Cell::new(false),
            view: Cell::new(if apps { View::Apps } else { View::Windows }),
            search: Rc::default(),
            options: Default::default(),
            results_page: Default::default(),
            results_queued: Cell::new(false),
            selection_lost: Cell::new(false),
            result_keys: Default::default(),
            chosen: Default::default(),
            bus,
            size: (width, height),
            state: Default::default(),
            titles: Default::default(),
            targets: Default::default(),
            selected: Cell::new(0),
            columns: Cell::new(1),
            pending: Cell::new(false),
            returning: Cell::new(false),
            dirty: Cell::new(false),
            subscription: Default::default(),
        });
        self.activities.replace(Some(v.clone()));
        let weak = Rc::downgrade(&v);
        let handler = monitor.connect_invalidate(move |_| {
            if let Some(v) = weak.upgrade() {
                v.dismiss()
            }
        });
        v.monitor_watch.replace(Some(handler));
        v.connect();
        v.connect_scroll();
        if let Some(panel) = self.panel.borrow().as_ref() {
            panel.overview_visible(&v.monitor, true);
        }
        v.refresh_preferences(&d);
        v.window.present();
        v.focus_input();
        v.refresh();
    }
}

impl Overview {
    pub(crate) fn taskbar_query(&self, output: &str) -> Option<glib::GString> {
        (self.taskbar_search.get()
            && (output.is_empty() || self.monitor.connector().as_deref() == Some(output)))
        .then(|| self.entry.text())
        .filter(|text| !text.is_empty())
    }

    fn focus_input(&self) {
        if self.entry.get_visible() {
            self.entry.grab_focus();
        } else {
            self.window.child().unwrap().grab_focus();
        }
    }

    pub(crate) fn refresh_preferences(self: &Rc<Self>, prefs: &settings_core::desktop::Desktop) {
        let speed = if prefs.motion() && prefs.spread {
            [150, 100, 65][prefs.animation_speed.min(2) as usize]
        } else {
            0
        };
        if self.speed.replace(speed) != speed {
            if speed == 0 {
                self.window.set_opacity(1.);
                self.root.move_(&self.stack, 0., 0.);
                self.window.remove_css_class("motion");
            } else {
                self.window.add_css_class("motion");
            }
        }
        let options = Options {
            semantic: self.semantic.is_active(),
            apps: !self.semantic.is_active(),
            files: prefs.files || self.semantic.is_active(),
            hidden: prefs.hidden,
            content: prefs.content,
        };
        let previous = self.options.replace(options);
        if previous.files != options.files || !previous.apps {
            self.entry.set_placeholder_text(Some(&if options.files {
                crate::tr("Search apps and files")
            } else {
                crate::tr("Search apps")
            }));
        }
        // The split layouts have a dedicated Overview search field. Classic
        // layouts share the Start opt-in even when the bar can mirror a query.
        let enabled = prefs.layout.split() || (prefs.start_menu_search && prefs.search != 2);
        let changed = self.entry.get_visible() != enabled;
        if changed {
            self.window.child().unwrap().set_focusable(!enabled);
            self.bar.set_visible(enabled);
            self.entry.set_visible(enabled);
            if self.window.is_mapped() {
                self.focus_input();
            }
            if !enabled && !self.entry.text().is_empty() {
                // The changed handler cancels outstanding requests and repaints.
                self.entry.set_text("");
                return;
            }
        }
        let requery = previous != options && !self.entry.text().trim().is_empty();
        if requery {
            self.search.set_text(&self.entry.text(), options);
        }
        if (self.sync_search() || changed || requery) && self.window.is_mapped() {
            self.paint(Transition::None, 0);
        }
    }

    fn sync_search(&self) -> bool {
        // Keep keyboard focus, compose and paste on the exclusive overview
        // surface. When the taskbar renders the query, give its duplicate
        // neither paint nor pointer input.
        let on_bar = self.app.upgrade().is_some_and(|app| {
            app.panel
                .borrow()
                .as_ref()
                .is_some_and(|panel| panel.overview_query(&self.monitor, &self.entry.text()))
        });
        if self.taskbar_search.replace(on_bar) == on_bar {
            return false;
        }
        self.bar.set_can_target(!on_bar);
        self.bar.set_opacity(if on_bar { 0. } else { 1. });
        true
    }

    fn dismiss(&self) {
        if let Some(app) = self.app.upgrade() {
            app.close_overview();
        }
    }
    fn preview(&self, rects: &[Rect]) {
        self.send(
            "PreviewScene",
            (rects, self.thumbnail_count.get()).to_variant(),
        );
    }
    fn send(&self, method: &str, data: glib::Variant) {
        self.bus.call(
            Some(BUS),
            PATH,
            BUS,
            method,
            Some(&data),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1000,
            gio::Cancellable::NONE,
            |_| {},
        );
    }
    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.subscription.replace(Some(self.bus.subscribe_to_signal(
            Some(BUS),
            Some(BUS),
            Some("WindowsChanged"),
            Some(PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |_| {
                if let Some(v) = weak.upgrade() {
                    v.refresh()
                }
            },
        )));
        let weak = Rc::downgrade(self);
        self.search.on_changed(move || {
            if let Some(v) = weak.upgrade()
                && !v.entry.text().is_empty()
            {
                v.queue_results()
            }
        });
        let weak = Rc::downgrade(self);
        let me = weak.clone();
        self.semantic.connect_toggled(move |b| {
            if let Some(v) = me.upgrade() {
                let mut opts = v.options.get();
                opts.semantic = b.is_active();
                opts.apps = !opts.semantic;
                opts.files = true;
                v.options.set(opts);
                v.search.set_text(&v.entry.text(), opts);
            }
        });
        self.entry.connect_changed(move |entry| {
            let Some(v) = weak.upgrade() else { return };
            v.close_menu();
            v.sync_search();
            v.chosen.take();
            v.selection_lost.set(false);
            v.search.set_text(&entry.text(), v.options.get());
            if !entry.text().trim().is_empty() && v.results_page.borrow().is_some() {
                v.queue_results();
            } else if entry.text().chars().count() <= 1 {
                v.paint(Transition::Crossfade, 110);
            } else {
                v.paint(Transition::None, 0);
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |controller, key, _, mods| {
            let Some(v) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if v.menu.borrow().as_ref().is_some_and(|p| p.is_visible()) {
                return glib::Propagation::Proceed;
            }
            if v.focus_name.upgrade().is_some_and(|e| {
                e.has_focus()
                    || gtk::prelude::GtkWindowExt::focus(&v.window)
                        .is_some_and(|f| f.is_ancestor(&e))
            }) && key != gdk::Key::Escape
            {
                return glib::Propagation::Proceed;
            }
            let mut delta = 0;
            let empty = v.entry.text().is_empty();
            match key {
                gdk::Key::Escape => v.back(),
                gdk::Key::Page_Up | gdk::Key::Page_Down if empty => {
                    v.step(if key == gdk::Key::Page_Down { 1 } else { -1 })
                }
                gdk::Key::BackSpace if empty && matches!(v.view.get(), View::Folder(_)) => v.back(),
                gdk::Key::Return | gdk::Key::KP_Enter => {
                    v.flush_results();
                    if v.selection_lost.get() {
                        return glib::Propagation::Stop;
                    }
                    let b = v.targets.borrow().get(v.selected.get()).cloned();
                    if let Some(b) = b {
                        b.emit_clicked();
                    }
                }
                gdk::Key::Left if empty => delta = -1,
                gdk::Key::Right if empty => delta = 1,
                gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
                    delta = if mods.contains(gdk::ModifierType::SHIFT_MASK) {
                        -1
                    } else {
                        1
                    }
                }
                gdk::Key::Down => delta = v.columns.get() as i32,
                gdk::Key::Up => delta = -(v.columns.get() as i32),
                _ => {
                    if v.entry.get_visible()
                        && (key.to_unicode().is_some_and(|c| !c.is_control())
                            || key == gdk::Key::Multi_key
                            || key.name().is_some_and(|s| s.starts_with("dead_")))
                        && !mods.intersects(
                            gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK,
                        )
                    {
                        if !gtk::prelude::GtkWindowExt::focus(&v.window)
                            .is_some_and(|f| f.is_ancestor(&v.entry))
                        {
                            v.entry.grab_focus();
                            v.entry.set_position(-1);
                            // Forward the initial event to GtkText, preserving dead keys and compose state.
                            #[allow(deprecated)]
                            if let Some(target) = gtk::prelude::GtkWindowExt::focus(&v.window)
                                && controller.forward(&target)
                            {
                                return glib::Propagation::Stop;
                            }
                        }
                    }
                    return glib::Propagation::Proceed;
                }
            }
            if delta != 0 {
                v.flush_results();
                let targets = v.targets.borrow();
                if !targets.is_empty() {
                    let old = v.selected.get();
                    targets[old].remove_css_class("selected");
                    let i = if v.selection_lost.replace(false) {
                        if delta < 0 { targets.len() - 1 } else { 0 }
                    } else {
                        (old as i32 + delta).rem_euclid(targets.len() as i32) as usize
                    };
                    v.selected.set(i);
                    v.chosen.replace(v.result_keys.borrow().get(i).cloned());
                    targets[i].add_css_class("selected");
                    targets[i].grab_focus();
                }
            }
            glib::Propagation::Stop
        });
        self.window.child().unwrap().add_controller(keys);
        let weak = Rc::downgrade(self);
        self.entry.connect_stop_search(move |_| {
            if let Some(v) = weak.upgrade() {
                v.back()
            }
        });
        let weak = Rc::downgrade(self);
        self.stack.connect_transition_running_notify(move |stack| {
            if !stack.is_transition_running()
                && let Some(v) = weak.upgrade()
            {
                v.prune_pages();
            }
        });
    }
    fn refresh(self: &Rc<Self>) {
        if self.returning.get() {
            return;
        }
        if self.pending.replace(true) {
            self.dirty.set(true);
            return;
        }
        let weak = Rc::downgrade(self);
        self.bus.call(
            Some(BUS),
            PATH,
            BUS,
            "OverviewScene",
            None,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1500,
            gio::Cancellable::NONE,
            move |reply| {
                let Some(v) = weak.upgrade() else { return };
                v.pending.set(false);
                let Some(data) = reply.ok().and_then(|r| r.get::<(u32, Spaces)>()) else {
                    v.dismiss();
                    return;
                };
                let prev = v.state.borrow().0;
                if *v.state.borrow() != data {
                    let current = data.0;
                    let first = v.state.borrow().1.is_empty();
                    let previous = v.state.replace(data);
                    let query = v.entry.text();
                    let searching = !query.trim().is_empty();
                    let windows = v.view.get() == View::Windows;
                    let repaint = if searching {
                        !v.search_unchanged(&previous, &query)
                    } else {
                        windows && !v.update_titles(&previous)
                    };
                    if !first && searching && repaint {
                        v.queue_results();
                    } else if first || repaint {
                        let transition = if first || prev == current {
                            Transition::None
                        } else if prev < current {
                            Transition::SlideLeft
                        } else {
                            Transition::SlideRight
                        };
                        v.paint(transition, settings_core::desktop::OVERVIEW_MS);
                    } else if !windows && !searching {
                        v.update_dash();
                    }
                }
                if v.dirty.replace(false) {
                    v.refresh();
                }
            },
        );
    }
    fn put(&self, w: &impl IsA<gtk::Widget>, x: i32, y: i32, width: i32, height: i32) {
        w.set_size_request(width, height);
        self.stage.borrow().put(w, x as f64, y as f64);
    }
    fn target(&self, b: &gtk::Button) {
        if self.targets.borrow().is_empty() {
            b.add_css_class("selected");
        }
        self.targets.borrow_mut().push(b.clone());
    }
    fn launch(&self, id: &str, new_window: bool) {
        if let Some(app) = self.app.upgrade()
            && let Some(panel) = app.panel.borrow().as_ref()
        {
            panel.launch(id, new_window);
        }
    }
}
fn caption(name: &str, width: i32) -> gtk::Label {
    gtk::Label::builder()
        .label(name)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars((width / 10).max(1))
        .build()
}
fn icon(name: &str, size: i32) -> gtk::Image {
    let image = gtk::Image::from_icon_name("application-x-executable");
    if let Ok(i) = gio::Icon::for_string(name) {
        image.set_from_gicon(&i);
    }
    image.set_pixel_size(size);
    image
}

impl App {
    pub(crate) fn overview_search(self: &Rc<Self>, output: &str) {
        if self.activities.borrow().is_none() {
            self.overview(output, false);
        }
        if let Some(v) = self.activities.borrow().as_ref() {
            v.focus_input();
        }
    }
}
impl Overview {
    fn back(self: &Rc<Self>) {
        if !self.entry.text().is_empty() {
            self.entry.set_text("");
            return;
        }
        match self.view.get() {
            View::Windows => self.dismiss(),
            View::Apps => self.enter(View::Windows),
            View::Folder(_) => self.enter(View::Apps),
        }
    }
    fn enter(self: &Rc<Self>, next: View) {
        let old = self.view.replace(next);
        if matches!(next, View::Folder(_)) {
            self.parent_page.set(self.page.get());
        }
        self.page
            .set(if matches!(old, View::Folder(_)) && next == View::Apps {
                self.parent_page.get()
            } else {
                0
            });
        self.focus_input();
        if !self.entry.text().is_empty() {
            // The changed handler paints the new view when clearing search.
            self.entry.set_text("");
            return;
        }
        match (old, next) {
            (View::Windows, View::Apps) => {
                self.paint(Transition::SlideUp, settings_core::desktop::OVERVIEW_MS)
            }
            (_, View::Windows) => {
                self.paint(Transition::SlideDown, settings_core::desktop::OVERVIEW_MS)
            }
            _ => self.paint(
                Transition::Crossfade,
                settings_core::desktop::PAGE_TRANSITION_MS,
            ),
        }
    }
    pub(crate) fn focus_window(self: &Rc<Self>, id: u64) {
        if self.returning.replace(true) {
            return;
        }
        // Keep the layer and its preview transforms alive until Mutter has
        // raised the target. Dismissing first briefly exposes the old focus.
        let weak = Rc::downgrade(self);
        self.bus.call(
            Some(BUS),
            PATH,
            BUS,
            "WindowAction",
            Some(&(id, "overview-focus").to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1000,
            gio::Cancellable::NONE,
            move |result| {
                if let Some(view) = weak.upgrade() {
                    if result.is_err() {
                        view.send("WindowAction", (id, "focus").to_variant());
                    }
                    view.dismiss();
                }
            },
        );
    }
    pub(crate) fn toggle_spread(self: &Rc<Self>) {
        if self.view.get() == View::Windows && self.entry.text().is_empty() {
            self.dismiss();
        } else {
            self.enter(View::Windows);
        }
    }

    pub(crate) fn toggle_grid(self: &Rc<Self>) {
        self.enter(
            if self.view.get() == View::Apps && self.entry.text().is_empty() {
                View::Windows
            } else {
                View::Apps
            },
        );
    }
    fn groups(&self) -> Vec<Group> {
        self.app
            .upgrade()
            .and_then(|a| a.panel.borrow().as_ref().map(|p| p.groups()))
            .unwrap_or_default()
    }
    fn prune_pages(&self) {
        let mut child = self.stack.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            if self.stack.visible_child().as_ref() != Some(&c)
                && !self
                    .landing
                    .borrow()
                    .as_ref()
                    .is_some_and(|page| page.stage == c)
            {
                self.stack.remove(&c);
            }
        }
    }
    pub fn catalog_changed(self: &Rc<Self>) {
        self.landing.take();
        self.library.take();
        self.results_page.take();
        self.last_groups.borrow_mut().clear();
        if matches!(self.view.get(), View::Folder(_)) {
            self.view.set(View::Apps);
        }
        self.paint(Transition::None, 0);
    }
    fn paint(self: &Rc<Self>, transition: Transition, ms: u32) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if self.state.borrow().1.is_empty() {
            return;
        }
        self.results_queued.set(false);
        self.close_menu();
        self.drag.take();
        self.titles.borrow_mut().clear();
        self.result_keys.borrow_mut().clear();
        self.targets.borrow_mut().clear();
        self.selected.set(0);
        self.columns.set(1);
        let query = self.entry.text().trim().to_owned();
        if query.is_empty()
            && self.view.get() == View::Apps
            && !self.grid_ready(&app, transition, ms)
        {
            return;
        }
        let (w, h) = self.size;
        let mut rects = Vec::new();
        let top = if !self.entry.get_visible() || self.taskbar_search.get() {
            22
        } else if h < 660 {
            62
        } else {
            84
        };
        let bottom = h - if self.dash.is_none() {
            22
        } else if h < 660 {
            85
        } else {
            108
        };
        if !query.is_empty()
            && self
                .results_page
                .borrow()
                .as_ref()
                .is_some_and(|p| p.bounds == (top, bottom))
        {
            self.results(&app, &query, top, bottom);
            self.restore_selection();
            self.update_dash();
            return;
        }
        self.results_page.take();
        let spread = query.is_empty() && self.view.get() == View::Windows;
        // The tint belongs to the whole output, including the floating dock's
        // margins. Only the content inside it changes pages.
        if spread && app.quick.appearance().desktop.dynamic {
            self.window.add_css_class("spread");
        } else {
            self.window.remove_css_class("spread");
        }
        while let Some(child) = self.strip.first_child() {
            self.strip.remove(&child);
        }
        self.strip
            .set_visible(spread && app.quick.appearance().desktop.dynamic);
        self.thumbnail_count.set(0);
        let apps = query.is_empty() && self.view.get() == View::Apps && self.page.get() == 0;
        let cached = if apps {
            self.landing
                .take()
                .filter(|page| page.bounds == (top, bottom))
        } else {
            None
        };
        let stage = if let Some(page) = cached {
            self.targets.replace(page.targets);
            self.columns.set(page.columns);
            self.pages.set(page.pages);
            self.stage.replace(page.stage.clone());
            page.stage
        } else {
            let stage = gtk::Fixed::new();
            stage.set_overflow(gtk::Overflow::Hidden);
            stage.set_size_request(w, h);
            self.stage.replace(stage.clone());
            let bg = gtk::Button::new();
            bg.add_css_class("backdrop");
            bg.set_focusable(false);
            let weak = Rc::downgrade(self);
            bg.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    if matches!(v.view.get(), View::Folder(_)) || !v.entry.text().is_empty() {
                        v.back()
                    } else {
                        v.dismiss()
                    }
                }
            });
            self.put(&bg, 0, 0, w, h);
            if !query.is_empty() {
                self.results(&app, &query, top, bottom);
            } else if self.view.get() == View::Windows {
                self.windows(&app, top, bottom, &mut rects);
            } else {
                self.apps(&app, top, bottom);
            }
            self.stack.add_child(&stage);
            stage
        };
        if apps {
            self.landing.replace(Some(LandingPage {
                stage: stage.clone(),
                targets: self.targets.borrow().clone(),
                columns: self.columns.get(),
                pages: self.pages.get(),
                bounds: (top, bottom),
            }));
            for (i, button) in self.targets.borrow().iter().enumerate() {
                if i == 0 {
                    button.add_css_class("selected")
                } else {
                    button.remove_css_class("selected")
                }
            }
        }
        for (_, x, y, _, _) in &mut rects {
            *x += self.inset.0;
            *y += self.inset.1;
        }
        self.update_dash();
        // Use the same duration for both timelines, even if a preference
        // changes between installing the GTK page and submitting its frame.
        let duration = ms * self.speed.get() / 100;
        self.stack.set_transition_duration(duration);
        self.stack.set_transition_type(transition);
        self.stack.set_visible_child(&stage);
        self.restore_selection();
        let slide = if self.stack.is_transition_running() {
            match transition {
                Transition::SlideUp => -h,
                Transition::SlideDown => h,
                _ => 0,
            }
        } else {
            0
        };
        if !self.stack.is_transition_running() {
            self.prune_pages();
        }

        let weak = Rc::downgrade(self);
        let serial = self.generation.get().wrapping_add(1);
        self.generation.set(serial);
        self.root.add_tick_callback(move |_, clock| {
            let Some(v) = weak.upgrade().filter(|v| v.generation.get() == serial) else {
                return glib::ControlFlow::Break;
            };
            if v.preview_ready.replace(true) && rects.is_empty() && v.rects.borrow().is_empty() {
                return glib::ControlFlow::Break;
            }
            if slide != 0 {
                // Start the compositor timeline after GTK submits the first
                // frame. Icon decoding can otherwise put the previews ahead
                // of their badges. No per-frame D-Bus traffic.
                let weak = weak.clone();
                let id = Rc::new(RefCell::new(None));
                let current = id.clone();
                let signal = clock.connect_after_paint(move |clock| {
                    if let Some(id) = current.take() {
                        clock.disconnect(id);
                    }
                    if let Some(v) = weak.upgrade().filter(|v| v.generation.get() == serial) {
                        v.slide_previews(serial, slide, duration, top, bottom);
                    }
                });
                id.replace(Some(signal));
            } else {
                v.preview(&rects);
            }
            v.rects.replace(rects.clone());
            glib::ControlFlow::Break
        });
    }

    fn slide_previews(self: &Rc<Self>, serial: u64, distance: i32, ms: u32, top: i32, bottom: i32) {
        let data = (
            &*self.rects.borrow(),
            self.thumbnail_count.get(),
            distance,
            ms,
            top + self.inset.1,
            bottom + self.inset.1,
        )
            .to_variant();
        let weak = Rc::downgrade(self);
        self.bus.call(
            Some(BUS),
            PATH,
            BUS,
            "SlideScene",
            Some(&data),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1000,
            gio::Cancellable::NONE,
            move |result| {
                // During a rolling upgrade the old compositor can still be
                // running until logout. Never leave its previews onscreen.
                if result.is_err()
                    && let Some(v) = weak.upgrade().filter(|v| v.generation.get() == serial)
                {
                    v.preview(&v.rects.borrow());
                }
            },
        );
    }
}
