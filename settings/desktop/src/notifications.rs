use gio::prelude::*;

/// Flags a label this file hands straight to a GTK setter, so the message
/// extractor still picks it up; the label is translated at `tr` time.
const fn mark(text: &str) -> &str {
    text
}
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
    revision: u64,
    card: glib::WeakRef<gtk::Box>,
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
    revision: u64,
}

impl Model {
    fn new() -> Self {
        Self {
            notices: VecDeque::new(),
            next_id: 0,
            revision: 0,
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

// This sender is internal. A D-Bus sender always has a bus-assigned unique
// name, so a client cannot create a consent action via Notify or its hints.
const HAPTICS: &str = "@uflinux-haptics";

struct PendingConsent {
    id: u32,
    token: u64,
    quick: std::rc::Weak<settings_ui::app::App>,
    unread: Cell<bool>,
}

pub struct Center {
    consent: RefCell<Option<PendingConsent>>,
    application: gtk::Application,
    model: RefCell<Model>,
    pub settings: RefCell<Option<std::rc::Weak<uflinux_settings_daemon::Session>>>,
    preferences: RefCell<Preferences>,
    registration: RefCell<Option<Registration>>,
    window: RefCell<Option<gtk::ApplicationWindow>>,
    history: RefCell<Option<(glib::WeakRef<gtk::Box>, gtk::StringList)>>,
    output: RefCell<String>,
    timer: RefCell<Option<glib::SourceId>>,
    unread: Cell<usize>,
    badge: gtk::Label,
}

fn update_history(history: &gtk::StringList, keys: &[&str]) {
    let count = history.n_items() as usize;
    let matches = |i: usize, j: usize| history.string(i as u32).as_deref() == Some(keys[j]);
    let limit = count.min(keys.len());
    let prefix = (0..limit).take_while(|&i| matches(i, i)).count();
    let suffix = (0..limit - prefix)
        .take_while(|&i| matches(count - 1 - i, keys.len() - 1 - i))
        .count();
    if prefix + suffix != count || count != keys.len() {
        history.splice(
            prefix as u32,
            (count - prefix - suffix) as u32,
            &keys[prefix..keys.len() - suffix],
        );
    }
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
            consent: RefCell::new(None),
            settings: RefCell::new(None),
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
                        mark("Desktop is shutting down"),
                    );
                    return;
                };
                match method {
                    "GetCapabilities" => invocation.return_value(Some(
                        &(["actions", "body", "icon-static"].as_slice(),).to_variant(),
                    )),
                    "GetServerInformation" => invocation.return_value(Some(
                        &(
                            "UFlinux Desktop",
                            "UFlinux",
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

    pub fn report(self: &Rc<Self>, title: &str, body: &str) {
        let source = crate::tr("UFlinux Desktop");
        let args = (
            source.as_str(),
            0u32,
            "dialog-error-symbolic",
            title,
            body,
            Vec::<String>::new(),
            HashMap::<String, glib::Variant>::new(),
            6000i32,
        );
        self.notify("", &args.to_variant());
    }

    /// One private history entry for the live prompt. No second banner,
    /// forwarding, sound or durable action. The socket owns its timeout.
    pub fn sync_haptics(
        self: &Rc<Self>,
        quick: &Rc<settings_ui::app::App>,
        state: &settings_core::haptics::State,
    ) {
        let pending = state.pending_client();
        if self
            .consent
            .borrow()
            .as_ref()
            .is_some_and(|c| pending.is_some() && c.token == state.token)
        {
            return;
        }
        let previous = self.consent.take();
        if let Some(old) = previous {
            self.model
                .borrow_mut()
                .notices
                .retain(|entry| entry.id != old.id || entry.sender != HAPTICS);
            if old.unread.get() {
                self.unread.set(self.unread.get().saturating_sub(1));
            }
            self.refresh();
        }
        let Some(client) = pending else { return };
        // Same catalog and wording as the desktop prompt.
        let haptic_text = |key| glib::dgettext(Some("uflinux-haptics"), key).to_string();
        let hints = HashMap::from([
            (
                "desktop-entry".to_string(),
                "org.uflinux.Haptics".to_variant(),
            ),
            ("x-uflinux-private".to_string(), true.to_variant()),
            ("suppress-sound".to_string(), true.to_variant()),
        ]);
        let request = (
            haptic_text("Buttplug"),
            0u32,
            "uflinux-haptic-server-symbolic",
            haptic_text("Allow this application to control devices?"),
            client,
            vec![
                "deny".to_string(),
                haptic_text("Deny"),
                "allow".to_string(),
                haptic_text("Allow"),
            ],
            hints,
            0i32,
        );
        if let Some(id) = self.notify(HAPTICS, &request.to_variant()) {
            self.consent.replace(Some(PendingConsent {
                id,
                token: state.token,
                quick: Rc::downgrade(quick),
                unread: Cell::new(self.history.borrow().is_none()),
            }));
        }
    }

    fn answer_haptics(self: &Rc<Self>, id: u32, key: &str) {
        let allow = match key {
            "allow" => true,
            "deny" => false,
            _ => return,
        };
        let request = self
            .consent
            .borrow()
            .as_ref()
            .filter(|c| c.id == id)
            .and_then(|c| Some((c.quick.upgrade()?, c.token)));
        let Some((quick, token)) = request else {
            return;
        };
        {
            let state = quick.state.borrow();
            if state.haptics.token != token || state.haptics.pending_client().is_none() {
                return;
            }
        }
        self.remove(id, 2);
        self.refresh();
        quick.execute(
            settings_core::Action::Haptics {
                request: settings_core::haptics::Command::Approve { token, allow },
            },
            None,
        );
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
        if !prefs.do_not_disturb
            && !prefs.muted_banners.contains(&app_key)
            && !hint("transient")
            && !hint("suppress-sound")
            && !hint("x-uflinux-private")
            && !app_key.is_empty()
            && let Some(settings) = self
                .settings
                .borrow()
                .as_ref()
                .and_then(std::rc::Weak::upgrade)
        {
            settings.forward_bluetooth(&app_key, &app, &title, &body);
        }
        let has_center = self.history.borrow().is_some();
        let banner = sender != HAPTICS
            && !has_center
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
        model.revision = model.revision.wrapping_add(1);
        let revision = model.revision;
        model.notices.push_front(Notice {
            revision,
            card: glib::WeakRef::new(),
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
                .map(|time| {
                    uflinux_locale::format::wall_time(
                        time.to_unix(),
                        time.utc_offset().as_microseconds(),
                        0,
                    )
                    .unwrap_or_else(|| time.format("%H:%M").unwrap_or_default().to_string())
                })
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
        let Some((resident, haptics)) = self.model.borrow().notices.iter().find_map(|entry| {
            (entry.id == id && entry.active && entry.actions.iter().any(|(id, _)| id == key))
                .then_some((entry.resident, entry.sender == HAPTICS))
        }) else {
            return;
        };
        if haptics {
            return self.answer_haptics(id, key);
        }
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
        if let Some(pending) = self.consent.borrow().as_ref().filter(|c| c.id == id) {
            if pending.unread.replace(false) {
                self.unread.set(self.unread.get().saturating_sub(1));
            }
            return;
        }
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
        badge.set_halign(gtk::Align::Center);
        self.badge
            .bind_property("label", &badge, "label")
            .sync_create()
            .build();
        self.badge
            .bind_property("visible", &badge, "visible")
            .sync_create()
            .build();
        // Measure the largest count in the panel's own font. Only the
        // overlay changes, so even vertical clocks keep their allocation.
        let reserve = gtk::Label::builder()
            .label(LIMIT.to_string())
            .accessible_role(gtk::AccessibleRole::Presentation)
            .opacity(0.0)
            .build();
        reserve.add_css_class("uflinux-notification-badge");
        let slot = gtk::Overlay::new();
        slot.set_child(Some(&reserve));
        slot.add_overlay(&badge);
        box_.append(&slot);
    }

    pub fn open(self: &Rc<Self>, container: &gtk::Box) {
        if container.first_child().is_some() {
            return;
        }
        let preferences = self.preferences.borrow();
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::builder()
            .label(crate::tr("Notifications"))
            .hexpand(true)
            .xalign(0.0)
            .build();
        title.add_css_class("heading");
        header.append(&title);
        let dnd = gtk::ToggleButton::builder()
            .icon_name("notifications-disabled-symbolic")
            .tooltip_text(crate::tr("Do Not Disturb"))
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
        let clear = gtk::Button::with_label(&crate::tr("Clear All"));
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
                .and_then(|key| key.string().split_once(':')?.0.parse::<u32>().ok())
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
        let empty = gtk::Label::new(Some(&crate::tr("No notifications")));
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
        if let Some(consent) = self.consent.borrow().as_ref() {
            consent.unread.set(false);
        }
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
            // Group in arrival order. Replacements can keep their public ID,
            // so include the revision and the visible action state in each key.
            let prefs = self.preferences.borrow();
            let mut groups: Vec<Vec<String>> = Vec::new();
            let mut indexes = HashMap::new();
            for entry in model.notices.iter().filter(|e| !e.transient) {
                let index = indexes.entry(&entry.app_key).or_insert_with(|| {
                    groups.push(Vec::new());
                    groups.len() - 1
                });
                let muted = prefs.muted_banners.contains(&entry.app_key);
                groups[*index].push(format!(
                    "{}:{}:{}:{muted}",
                    entry.id, entry.revision, entry.active
                ));
            }
            let keys: Vec<_> = groups.iter().flatten().map(String::as_str).collect();
            drop(prefs);
            drop(model);
            // Splicing re-enters the model via the list item factory.
            update_history(history, &keys);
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
        if entries.is_empty()
            || (!gtk4_layer_shell::is_supported() && !uflinux_settings_daemon::compositor::active())
        {
            if let Some(window) = window {
                window.destroy();
            }
            return;
        }
        let window = window.unwrap_or_else(|| {
            let window = gtk::ApplicationWindow::builder()
                .application(&self.application)
                .title(crate::tr("Notifications"))
                .decorated(false)
                .resizable(false)
                .build();
            if gtk4_layer_shell::is_supported() {
                window.init_layer_shell();
                window.set_namespace(Some("uflinux-notifications"));
                window.set_layer(Layer::Overlay);
                window.set_keyboard_mode(KeyboardMode::None);
                window.set_anchor(Edge::Bottom, true);
                window.set_anchor(Edge::Right, true);
                window.set_margin(Edge::Bottom, crate::popup::PANEL_GAP);
                window.set_margin(Edge::Right, 12);
                window.set_exclusive_zone(0);
            }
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
        if gtk4_layer_shell::is_supported() {
            window.set_monitor(Some(&monitor));
        } else {
            window.set_title(Some(&format!(
                "uflinux:banner:{}",
                monitor.connector().unwrap_or_default()
            )));
        }
        let root = window
            .child()
            .and_downcast::<gtk::Box>()
            .unwrap_or_else(|| {
                let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
                root.set_width_request(350);
                window.set_child(Some(&root));
                root
            });
        let mut previous = None;
        for entry in entries.iter().rev() {
            let card = entry
                .card
                .upgrade()
                .filter(|card| card.parent().as_ref() == Some(root.upcast_ref()))
                .unwrap_or_else(|| {
                    let card = self.card(entry, false);
                    entry.card.set(Some(&card));
                    root.append(&card);
                    card
                });
            root.reorder_child_after(&card, previous.as_ref());
            previous = Some(card);
        }
        if let Some(last) = previous {
            while let Some(stale) = last.next_sibling() {
                root.remove(&stale);
            }
        }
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
        close.set_tooltip_text(Some(&crate::tr("Dismiss notification")));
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
            outer.append(&body);
            if entry.sender == HAPTICS {
                body.set_lines(-1);
                body.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            } else if in_history && entry.body.chars().count() > 140 {
                let expand = gtk::ToggleButton::with_label(&crate::tr("Expand"));
                expand.add_css_class("flat");
                let label = body.downgrade();
                expand.connect_toggled(move |button| {
                    let expanded = button.is_active();
                    if let Some(label) = label.upgrade() {
                        label.set_lines(if expanded { -1 } else { 3 });
                    }
                    let text = if expanded {
                        crate::tr("Collapse")
                    } else {
                        crate::tr("Expand")
                    };
                    button.set_label(&text);
                });
                outer.append(&expand);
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
        if in_history && entry.sender != HAPTICS {
            let key = entry.app_key.clone();
            let button = gtk::ToggleButton::builder()
                .icon_name("notifications-disabled-symbolic")
                .tooltip_text(crate::tr("Mute banners from this app"))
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

#[test]
#[ignore = "requires a private GTK display"]
fn haptics_notification_lifetime() {
    use settings_core::haptics::{Command, Device, State};

    gettextrs::setlocale(gettextrs::LocaleCategory::LcAll, "");
    if let Some(dir) = std::env::var_os("TEST_LOCALEDIR") {
        for domain in ["uflinux-settings", "uflinux-haptics"] {
            gettextrs::bindtextdomain(domain, std::path::Path::new(&dir)).unwrap();
            gettextrs::bind_textdomain_codeset(domain, "UTF-8").unwrap();
        }
    }
    let application = gtk::Application::builder()
        .application_id("org.uflinux.TestHapticNotifications")
        .build();
    application.register(gio::Cancellable::NONE).unwrap();
    let quick = settings_ui::app::App::for_desktop(&application);
    let center = Center::new(&application);
    let requests = Rc::new(RefCell::new(Vec::new()));
    let writes = requests.clone();
    quick.local_action.replace(Some(Rc::new(move |action| {
        if let settings_core::Action::Haptics { request } = action {
            writes.borrow_mut().push(request);
        }
        Box::pin(async move { Ok(serde_json::Value::Null) })
    })));
    let publish = |state: &State| {
        quick.state.borrow_mut().haptics = state.clone();
        center.sync_haptics(&quick, state);
    };
    let id = || center.consent.borrow().as_ref().unwrap().id;
    let settle = |millis| {
        let main = glib::MainLoop::new(None, false);
        let done = main.clone();
        glib::timeout_add_local_once(Duration::from_millis(millis), move || done.quit());
        main.run();
    };
    let mut state = State {
        devices: vec![Device::default()],
        server: true,
        token: 7,
        client: Some("https://example.test · Web client".into()),
        ..Default::default()
    };
    publish(&state);
    let old = id();
    publish(&state);
    assert_eq!(center.unread.get(), 1);
    {
        let model = center.model.borrow();
        assert_eq!(model.notices.len(), 1);
        let entry = &model.notices[0];
        assert!(!entry.banner && entry.active && !entry.transient);
        assert_eq!(entry.actions[0].0, "deny");
        assert_eq!(entry.actions[1].0, "allow");
        assert_eq!(entry.body, state.client.as_ref().unwrap().as_str());
    }
    let history = gtk::Box::new(gtk::Orientation::Vertical, 8);
    center.open(&history);
    let window = gtk::ApplicationWindow::builder()
        .application(&application)
        .default_width(400)
        .child(&history)
        .build();
    window.present();
    settle(500);
    fn shows_client(widget: &gtk::Widget, client: &str) -> bool {
        if widget
            .downcast_ref::<gtk::Label>()
            .is_some_and(|label| label.is_mapped() && label.text().as_str() == client)
        {
            return true;
        }
        let mut next = widget.first_child();
        while let Some(child) = next {
            if shows_client(&child, client) {
                return true;
            }
            next = child.next_sibling();
        }
        false
    }
    assert!(shows_client(
        history.upcast_ref(),
        state.client.as_deref().unwrap()
    ));
    assert_eq!(center.history.borrow().as_ref().unwrap().1.n_items(), 1);
    assert_eq!(center.unread.get(), 0);

    state.token = 8;
    publish(&state);
    center.action(old, "allow");
    let current = id();
    center.action(current, "allow");
    center.action(current, "deny");
    publish(&state);
    settle(30);
    assert!(matches!(
        requests.borrow().as_slice(),
        [Command::Approve {
            token: 8,
            allow: true
        }]
    ));
    assert!(center.model.borrow().notices.is_empty());
    state.approved = true;
    publish(&state);
    assert!(center.consent.borrow().is_none());

    state.approved = false;
    state.token = 9;
    publish(&state);
    center.action(id(), "deny");
    settle(30);
    assert!(matches!(
        requests.borrow().last(),
        Some(Command::Approve {
            token: 9,
            allow: false
        })
    ));
    center.close(&history);
    state.token = 10;
    publish(&state);
    assert_eq!(center.unread.get(), 1);
    let expired = id();
    state.client = None;
    publish(&state);
    center.action(expired, "allow");
    settle(30);
    assert_eq!(requests.borrow().len(), 2);
    assert!(center.model.borrow().notices.is_empty());
    assert_eq!(center.unread.get(), 0);
    window.destroy();
}

#[test]
#[ignore = "requires a private GTK display"]
fn calendar_badge_keeps_its_allocation() {
    gtk::init().unwrap();
    let app = gtk::Application::builder()
        .application_id("org.uflinux.TestCalendarBadge")
        .build();
    app.register(gio::Cancellable::NONE).unwrap();
    let center = Center::new(&app);
    let clock = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    clock.append(&gtk::Label::new(Some("12:34")));
    center.add_indicator(&clock);
    let badge = clock.last_child().unwrap().last_child().unwrap();
    for axis in [gtk::Orientation::Horizontal, gtk::Orientation::Vertical] {
        clock.set_orientation(axis);
        let size = clock.measure(axis, -1);
        for count in [1, 9, 10, 99, LIMIT, 0] {
            center.unread.set(count);
            center.refresh();
            assert_eq!(badge.is_visible(), count != 0);
            assert_eq!(clock.measure(axis, -1), size);
        }
    }
}
