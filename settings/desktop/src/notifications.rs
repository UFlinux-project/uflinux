use gio::prelude::*;
use glib::variant::ToVariant;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const LIMIT: usize = 100;
const BANNERS: usize = 3;
const XML: &str = r#"<node><interface name="org.freedesktop.Notifications">
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<method name="GetServerInformation"><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/></method>
<method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/></method>
<method name="CloseNotification"><arg type="u" direction="in"/></method>
<signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
<signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
</interface></node>"#;

#[derive(Default, Deserialize, Serialize)]
struct Preferences {
    do_not_disturb: bool,
    muted_banners: BTreeSet<String>,
}

struct Notice {
    id: u32,
    sender: String,
    app: String,
    app_key: String,
    icon: String,
    image: Option<gtk::gdk::Texture>,
    title: String,
    body: String,
    actions: Vec<(String, String)>,
    progress: Option<i32>,
    deadline: Option<Instant>,
    critical: bool,
    resident: bool,
    transient: bool,
    active: bool,
    banner: bool,
    time: String,
}

struct Model {
    notices: VecDeque<Notice>,
    next_id: u32,
}

impl Model {
    fn new() -> Self {
        Self {
            notices: VecDeque::new(),
            next_id: 0,
        }
    }

    fn id(&mut self, sender: &str, replacement: u32) -> u32 {
        if self
            .notices
            .iter()
            .any(|entry| entry.active && entry.id == replacement && entry.sender == sender)
        {
            self.notices.retain(|entry| entry.id != replacement);
            return replacement;
        }
        loop {
            self.next_id = self.next_id.wrapping_add(1).max(1);
            if self.notices.iter().all(|entry| entry.id != self.next_id) {
                return self.next_id;
            }
        }
    }
}

struct Registration {
    bus: gio::DBusConnection,
    id: Option<gio::RegistrationId>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            let _ = self.bus.unregister_object(id);
        }
    }
}

pub struct Center {
    application: gtk::Application,
    model: RefCell<Model>,
    preferences: RefCell<Preferences>,
    registration: RefCell<Option<Registration>>,
    window: RefCell<Option<gtk::ApplicationWindow>>,
    history: RefCell<Option<(glib::WeakRef<gtk::Box>, gtk::StringList)>>,
    output: RefCell<String>,
    timer: RefCell<Option<glib::SourceId>>,
    unread: Cell<usize>,
    badge: gtk::Label,
}

impl Center {
    pub fn new(application: &gtk::Application) -> Rc<Self> {
        let badge = gtk::Label::new(None);
        badge.add_css_class("uflinux-notification-badge");
        badge.set_valign(gtk::Align::Center);
        badge.set_visible(false);
        let center = Rc::new(Self {
            application: application.clone(),
            model: RefCell::new(Model::new()),
            preferences: RefCell::new(settings_core::files::read_json(&config_path())),
            registration: RefCell::new(None),
            window: RefCell::new(None),
            history: RefCell::new(None),
            output: RefCell::new(String::new()),
            timer: RefCell::new(None),
            unread: Cell::new(0),
            badge,
        });
        if let Some(display) = gtk::gdk::Display::default() {
            let weak = Rc::downgrade(&center);
            display.monitors().connect_items_changed(move |_, _, _, _| {
                if let Some(center) = weak.upgrade() {
                    center.refresh();
                }
            });
        }
        center
    }

    pub fn register(self: &Rc<Self>, bus: &gio::DBusConnection) -> Result<(), String> {
        let info = gio::DBusNodeInfo::for_xml(XML).map_err(|error| error.to_string())?;
        let weak = Rc::downgrade(self);
        let id = bus
            .register_object(PATH, &info.interfaces()[0])
            .method_call(move |_, sender, _, _, method, parameters, invocation| {
                let Some(center) = weak.upgrade() else {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.Failed",
                        "Desktop is shutting down",
                    );
                    return;
                };
                match method {
                    "GetCapabilities" => invocation.return_value(Some(
                        &(["actions", "body", "icon-static"].as_slice(),).to_variant(),
                    )),
                    "GetServerInformation" => invocation.return_value(Some(
                        &(
                            "UFLinux Desktop",
                            "UFLinux",
                            env!("CARGO_PKG_VERSION"),
                            "1.3",
                        )
                            .to_variant(),
                    )),
                    "Notify" => match center.notify(sender.unwrap_or_default(), &parameters) {
                        Some(id) => invocation.return_value(Some(&(id,).to_variant())),
                        None => invocation.return_dbus_error(
                            "org.freedesktop.DBus.Error.InvalidArgs",
                            "Invalid notification",
                        ),
                    },
                    "CloseNotification" => {
                        let id = parameters.child_get::<u32>(0);
                        if center.model.borrow().notices.iter().any(|entry| {
                            entry.id == id && entry.sender == sender.unwrap_or_default()
                        }) {
                            center.remove(id, 3);
                            center.refresh();
                        }
                        invocation.return_value(Some(&().to_variant()));
                    }
                    _ => invocation
                        .return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method),
                }
            })
            .build()
            .map_err(|error| error.to_string())?;
        let registration = Registration {
            bus: bus.clone(),
            id: Some(id),
        };
        settings_core::bus::request_name(bus, NAME).map_err(|error| format!("{NAME}: {error}"))?;
        self.registration.replace(Some(registration));
        Ok(())
    }

    fn notify(self: &Rc<Self>, sender: &str, parameters: &glib::Variant) -> Option<u32> {
        if parameters.size() > 256 * 1024 {
            return None;
        }
        type Notify = (
            String,
            u32,
            String,
            String,
            String,
            Vec<String>,
            HashMap<String, glib::Variant>,
            i32,
        );
        let (app, replaces, icon, title, body, raw_actions, hints, timeout) =
            parameters.get::<Notify>()?;
        let string_hint = |name| {
            hints
                .get(name)
                .and_then(|value| value.str())
                .filter(|s| !s.is_empty())
        };
        let hint = |name: &str| {
            hints
                .get(name)
                .and_then(|value| value.get::<bool>())
                .unwrap_or_default()
        };
        let urgency = hints
            .get("urgency")
            .and_then(|value| value.get::<u8>())
            .unwrap_or(1);
        let app = bounded(&app, 256);
        let app_key = bounded(string_hint("desktop-entry").unwrap_or(&app), 256);
        let prefs = self.preferences.borrow();
        let has_center = self.history.borrow().is_some();
        let banner = !has_center
            && !prefs.muted_banners.contains(&app_key)
            && (urgency == 2 || !prefs.do_not_disturb);
        drop(prefs);
        let ttl = match (urgency, timeout) {
            (2, _) | (_, 0) => None,
            (0, n) if n < 0 => Some(3000),
            (_, n) if n < 0 => Some(6000),
            (_, n) => Some(n as u64),
        };
        let mut model = self.model.borrow_mut();
        let id = model.id(sender, replaces);
        let image = ["image-data", "image_data", "icon_data"]
            .into_iter()
            .find_map(|key| hints.get(key).and_then(image_data));
        model.notices.push_front(Notice {
            id,
            sender: sender.to_string(),
            app,
            app_key,
            icon: bounded(
                string_hint("image-path")
                    .or_else(|| string_hint("image_path"))
                    .unwrap_or(&icon),
                1024,
            ),
            image,
            title: bounded(&title, 512),
            body: bounded(&body, 4096),
            actions: raw_actions
                .chunks_exact(2)
                .take(16)
                .map(|pair| (bounded(&pair[0], 256), bounded(&pair[1], 256)))
                .collect(),
            progress: hints
                .get("value")
                .and_then(|value| value.get::<i32>())
                .map(|value| value.clamp(0, 100)),
            deadline: ttl.map(|ms| Instant::now() + Duration::from_millis(ms)),
            critical: urgency == 2,
            resident: hint("resident"),
            transient: hint("transient"),
            active: true,
            banner,
            time: glib::DateTime::now_local()
                .and_then(|time| time.format("%H:%M"))
                .unwrap_or_default()
                .into(),
        });
        let mut retired = Vec::new();
        while model.notices.len() > LIMIT {
            let index = model
                .notices
                .iter()
                .rposition(|entry| !entry.active)
                .unwrap_or(model.notices.len() - 1);
            if let Some(entry) = model.notices.remove(index) {
                if entry.active {
                    retired.push(entry.id);
                }
            }
        }
        let mut banners = 0;
        for entry in &mut model.notices {
            if entry.banner {
                banners += 1;
                entry.banner = banners <= BANNERS;
            }
        }
        drop(model);
        for id in retired {
            self.closed(id, 4);
        }
        if !has_center {
            self.unread.set((self.unread.get() + 1).min(LIMIT));
        }
        self.refresh();
        Some(id)
    }

    fn action(self: &Rc<Self>, id: u32, key: &str) {
        let Some(resident) = self.model.borrow().notices.iter().find_map(|entry| {
            (entry.id == id && entry.active && entry.actions.iter().any(|(id, _)| id == key))
                .then_some(entry.resident)
        }) else {
            return;
        };
        self.signal("ActionInvoked", &(id, key).to_variant());
        if !resident {
            self.remove(id, 2);
            self.refresh();
        }
    }

    fn signal(&self, name: &str, value: &glib::Variant) {
        if let Some(registration) = self.registration.borrow().as_ref() {
            let _ = registration
                .bus
                .emit_signal(None, PATH, NAME, name, Some(value));
        }
    }

    fn closed(&self, id: u32, reason: u32) {
        self.signal("NotificationClosed", &(id, reason).to_variant());
    }

    fn remove(&self, id: u32, reason: u32) {
        let mut model = self.model.borrow_mut();
        let Some(index) = model.notices.iter().position(|entry| entry.id == id) else {
            return;
        };
        let entry = model.notices.remove(index).expect("matched index");
        drop(model);
        if entry.active {
            self.closed(id, reason);
        }
    }

    pub fn set_output(&self, output: &str) {
        if !output.is_empty() {
            self.output.replace(output.to_string());
        }
    }

    pub fn add_indicator(self: &Rc<Self>, box_: &gtk::Box) {
        let badge = gtk::Label::new(None);
        badge.add_css_class("uflinux-notification-badge");
        badge.set_valign(gtk::Align::Center);
        badge.set_visible(self.badge.is_visible());
        self.badge
            .bind_property("label", &badge, "label")
            .sync_create()
            .build();
        self.badge
            .bind_property("visible", &badge, "visible")
            .sync_create()
            .build();
        box_.append(&badge);
    }

    pub fn open(self: &Rc<Self>, container: &gtk::Box) {
        if container.first_child().is_some() {
            return;
        }
        let preferences = self.preferences.borrow();
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::builder()
            .label("Notifications")
            .hexpand(true)
            .xalign(0.0)
            .build();
        title.add_css_class("heading");
        header.append(&title);
        let dnd = gtk::ToggleButton::builder()
            .icon_name("notifications-disabled-symbolic")
            .tooltip_text("Do Not Disturb")
            .active(preferences.do_not_disturb)
            .build();
        drop(preferences);
        let weak = Rc::downgrade(self);
        dnd.connect_toggled(move |button| {
            if let Some(center) = weak.upgrade() {
                center.preferences.borrow_mut().do_not_disturb = button.is_active();
                center.save_preferences();
                center.refresh();
            }
        });
        header.append(&dnd);
        let clear = gtk::Button::with_label("Clear All");
        clear.add_css_class("flat");
        let weak = Rc::downgrade(self);
        clear.connect_clicked(move |_| {
            if let Some(center) = weak.upgrade() {
                let ids: Vec<_> = center
                    .model
                    .borrow()
                    .notices
                    .iter()
                    .map(|entry| entry.id)
                    .collect();
                for id in ids {
                    center.remove(id, 2);
                }
                center.refresh();
            }
        });
        header.append(&clear);
        container.append(&header);
        let history = gtk::StringList::new(&[]);
        if let Some(window) = self.window.take() {
            window.destroy();
        }
        self.history
            .replace(Some((container.downgrade(), history.clone())));
        let factory = gtk::SignalListItemFactory::new();
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(id) = item
                .item()
                .and_downcast::<gtk::StringObject>()
                .and_then(|id| id.string().parse::<u32>().ok())
            else {
                return;
            };
            let Some(center) = weak.upgrade() else { return };
            if let Some(entry) = center
                .model
                .borrow()
                .notices
                .iter()
                .find(|notice| notice.id == id)
            {
                item.set_child(Some(&center.card(entry, true)));
            };
        });
        factory.connect_unbind(|_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                item.set_child(gtk::Widget::NONE);
            }
        });
        let list = gtk::ListView::new(
            Some(gtk::NoSelection::new(Some(history.clone()))),
            Some(factory),
        );
        list.add_css_class("uflinux-notification-list");
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(300)
            .propagate_natural_height(true)
            .build();
        let empty = gtk::Label::new(Some("No notifications"));
        empty.add_css_class("dim-label");
        container.append(&empty);
        container.append(&scroll);
        clear.set_sensitive(false);
        scroll.set_visible(false);
        let empty = empty.downgrade();
        let scroll = scroll.downgrade();
        let clear = clear.downgrade();
        history.connect_items_changed(move |model, _, _, _| {
            let populated = model.n_items() != 0;
            if let Some(empty) = empty.upgrade() {
                empty.set_visible(!populated);
            }
            if let Some(scroll) = scroll.upgrade() {
                scroll.set_visible(populated);
            }
            if let Some(clear) = clear.upgrade() {
                clear.set_sensitive(populated);
            }
        });
        self.unread.set(0);
        for entry in &mut self.model.borrow_mut().notices {
            entry.banner = false;
        }
        self.refresh();
    }

    pub fn close(&self, container: &gtk::Box) {
        let current = self
            .history
            .borrow()
            .as_ref()
            .and_then(|(owner, _)| owner.upgrade());
        if current.as_ref() == Some(container) {
            self.history.take();
        }
        while let Some(child) = container.first_child() {
            container.remove(&child);
        }
    }

    fn save_preferences(&self) {
        if let Err(error) =
            settings_core::files::save_json(&config_path(), &*self.preferences.borrow(), 0o600)
        {
            eprintln!("uflinux-desktop notification preferences: {error}");
        }
    }

    fn expire(self: &Rc<Self>) {
        self.timer.take();
        let now = Instant::now();
        let mut expired = Vec::new();
        self.model.borrow_mut().notices.retain_mut(|entry| {
            if entry.active && entry.deadline.is_some_and(|deadline| deadline <= now) {
                expired.push(entry.id);
                entry.active = false;
                entry.banner = false;
                entry.deadline = None;
                entry.image = None;
                return !entry.transient;
            }
            true
        });
        for id in expired {
            self.closed(id, 1);
        }
        self.refresh();
    }

    fn refresh(self: &Rc<Self>) {
        if let Some(old) = self.timer.take() {
            old.remove();
        }
        if let Some(deadline) = self
            .model
            .borrow()
            .notices
            .iter()
            .filter_map(|entry| entry.deadline)
            .min()
        {
            let weak = Rc::downgrade(self);
            let delay = deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1));
            self.timer
                .replace(Some(glib::timeout_add_local_once(delay, move || {
                    if let Some(center) = weak.upgrade() {
                        center.expire();
                    }
                })));
        }
        let unread = self.unread.get();
        self.badge.set_label(&unread.to_string());
        self.badge.set_visible(unread != 0);
        let model = self.model.borrow();
        if let Some((_, history)) = self.history.borrow().as_ref() {
            let mut keys = BTreeSet::new();
            let ids: Vec<_> = model
                .notices
                .iter()
                .filter(|entry| !entry.transient && keys.insert(&entry.app_key))
                .flat_map(|group| {
                    model
                        .notices
                        .iter()
                        .filter(move |entry| !entry.transient && entry.app_key == group.app_key)
                })
                .map(|entry| entry.id.to_string())
                .collect();
            let ids: Vec<_> = ids.iter().map(String::as_str).collect();
            // The factory re-enters the model during splice.
            let history = history.clone();
            drop(model);
            history.splice(0, history.n_items(), &ids);
            return;
        }
        let prefs = self.preferences.borrow();
        let entries = model
            .notices
            .iter()
            .filter(|entry| {
                entry.banner
                    && !prefs.muted_banners.contains(&entry.app_key)
                    && (!prefs.do_not_disturb || entry.critical)
            })
            .collect::<Vec<_>>();
        let window = self.window.borrow_mut().take();
        if entries.is_empty() || !gtk4_layer_shell::is_supported() {
            if let Some(window) = window {
                window.destroy();
            }
            return;
        }
        let window = window.unwrap_or_else(|| {
            let window = gtk::ApplicationWindow::builder()
                .application(&self.application)
                .title("Notifications")
                .decorated(false)
                .resizable(false)
                .build();
            window.init_layer_shell();
            window.set_namespace(Some("uflinux-notifications"));
            window.set_layer(Layer::Overlay);
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_anchor(Edge::Bottom, true);
            window.set_anchor(Edge::Right, true);
            window.set_margin(Edge::Bottom, 12);
            window.set_margin(Edge::Right, 12);
            window.set_exclusive_zone(0);
            window.add_css_class("uflinux-notification-window");
            window
        });
        let monitors = gtk::prelude::WidgetExt::display(&window).monitors();
        let monitor = (0..monitors.n_items())
            .filter_map(|i| monitors.item(i).and_downcast::<gtk::gdk::Monitor>())
            .filter(gtk::gdk::Monitor::is_valid)
            .find(|monitor| monitor.connector().as_deref() == Some(self.output.borrow().as_str()))
            .or_else(|| {
                (0..monitors.n_items())
                    .filter_map(|i| monitors.item(i).and_downcast::<gtk::gdk::Monitor>())
                    .find(gtk::gdk::Monitor::is_valid)
            });
        let Some(monitor) = monitor else {
            window.destroy();
            return;
        };
        window.set_monitor(Some(&monitor));
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.set_width_request(350);
        for entry in entries.iter().rev() {
            root.append(&self.card(entry, false));
        }
        window.set_child(Some(&root));
        window.set_visible(true);
        self.window.replace(Some(window));
    }

    fn card(self: &Rc<Self>, entry: &Notice, in_history: bool) -> gtk::Box {
        let outer = gtk::Box::new(gtk::Orientation::Vertical, 6);
        outer.add_css_class("uflinux-notification-card");
        if entry.critical {
            outer.add_css_class("urgent");
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let image = if let Some(image) = entry.image.as_ref() {
            gtk::Image::from_paintable(Some(image))
        } else if !entry.icon.contains('/') && !entry.icon.is_empty() {
            gtk::Image::from_icon_name(&entry.icon)
        } else {
            gtk::Image::from_icon_name("dialog-information-symbolic")
        };
        image.set_pixel_size(24);
        row.append(&image);
        let app = gtk::Label::builder()
            .label(&entry.app)
            .hexpand(true)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        app.add_css_class("heading");
        row.append(&app);
        let time = gtk::Label::new(Some(&entry.time));
        time.add_css_class("dim-label");
        row.append(&time);
        let id = entry.id;
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.set_tooltip_text(Some("Dismiss notification"));
        let weak = Rc::downgrade(self);
        close.connect_clicked(move |_| {
            if let Some(center) = weak.upgrade() {
                center.remove(id, 2);
                center.refresh();
            }
        });
        row.append(&close);
        outer.append(&row);
        let title = gtk::Label::builder()
            .label(&entry.title)
            .xalign(0.0)
            .wrap(true)
            .lines(2)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        title.add_css_class("heading");
        if entry.active && entry.actions.iter().any(|(id, _)| id == "default") {
            let default = gtk::Button::builder().child(&title).build();
            default.add_css_class("flat");
            let weak = Rc::downgrade(self);
            default.connect_clicked(move |_| {
                if let Some(center) = weak.upgrade() {
                    center.action(id, "default");
                }
            });
            outer.append(&default);
        } else {
            outer.append(&title);
        }
        if !entry.body.is_empty() {
            let body = gtk::Label::builder()
                .label(&entry.body)
                .xalign(0.0)
                .wrap(true)
                .lines(3)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .selectable(in_history)
                .build();
            if in_history && entry.body.chars().count() > 140 {
                let expand = gtk::ToggleButton::with_label("Expand");
                expand.add_css_class("flat");
                let label = body.downgrade();
                expand.connect_toggled(move |button| {
                    let expanded = button.is_active();
                    if let Some(label) = label.upgrade() {
                        label.set_lines(if expanded { -1 } else { 3 });
                    }
                    button.set_label(if expanded { "Collapse" } else { "Expand" });
                });
                outer.append(&body);
                outer.append(&expand);
            } else {
                outer.append(&body);
            }
        }
        if let Some(progress) = entry.progress {
            outer.append(
                &gtk::ProgressBar::builder()
                    .fraction(progress as f64 / 100.0)
                    .build(),
            );
        }
        let actions = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(4)
            .row_spacing(4)
            .build();
        for (key, label) in entry
            .actions
            .iter()
            .filter(|(key, _)| key != "default" && entry.active)
            .take(if in_history { 16 } else { 3 })
        {
            let button = gtk::Button::with_label(label);
            let weak = Rc::downgrade(self);
            let key = key.clone();
            button.connect_clicked(move |_| {
                if let Some(center) = weak.upgrade() {
                    center.action(id, &key);
                }
            });
            actions.append(&button);
        }
        if in_history {
            let key = entry.app_key.clone();
            let button = gtk::ToggleButton::builder()
                .icon_name("notifications-disabled-symbolic")
                .tooltip_text("Mute banners from this app")
                .active(self.preferences.borrow().muted_banners.contains(&key))
                .build();
            let weak = Rc::downgrade(self);
            button.connect_toggled(move |button| {
                if let Some(center) = weak.upgrade() {
                    let mut prefs = center.preferences.borrow_mut();
                    if button.is_active() {
                        prefs.muted_banners.insert(key.clone());
                    } else {
                        prefs.muted_banners.remove(&key);
                    }
                    drop(prefs);
                    center.save_preferences();
                    center.refresh();
                }
            });
            actions.append(&button);
        }
        if actions.first_child().is_some() {
            outer.append(&actions);
        }
        outer
    }
}

impl Drop for Center {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        if let Some(window) = self.window.take() {
            window.destroy();
        }
    }
}

fn config_path() -> std::path::PathBuf {
    settings_core::files::config_dir().join("notifications.json")
}

fn bounded(value: &str, bytes: usize) -> String {
    value[..value.floor_char_boundary(bytes.min(value.len()))].to_string()
}

fn image_data(value: &glib::Variant) -> Option<gtk::gdk::Texture> {
    let (width, height, stride, alpha, bits, channels, data) =
        value.get::<(i32, i32, i32, bool, i32, i32, Vec<u8>)>()?;
    let format = match (alpha, channels, bits) {
        (true, 4, 8) => gtk::gdk::MemoryFormat::R8g8b8a8,
        (false, 3, 8) => gtk::gdk::MemoryFormat::R8g8b8,
        _ => return None,
    };
    if !(1..=128).contains(&width)
        || !(1..=128).contains(&height)
        || !(width * channels..=512).contains(&stride)
    {
        return None;
    }
    let full_size = (stride * height) as usize;
    let last_pixel = (stride * (height - 1) + width * channels) as usize;
    if !(last_pixel..=full_size).contains(&data.len()) {
        return None;
    }
    let mut data = data;
    data.resize(full_size, 0);
    Some(
        gtk::gdk::MemoryTexture::new(
            width,
            height,
            format,
            &glib::Bytes::from_owned(data),
            stride as usize,
        )
        .upcast(),
    )
}
