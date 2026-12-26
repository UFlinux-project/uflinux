//! One focused export for the whole desktop. Only its output gets widgets,
//! action proxies and update subscriptions. All asynchronous work is tied
//! to a particular focus so a delayed reply cannot replace a newer menu.
use super::*;
use glib::variant::ToVariant;
use std::cell::Cell;
#[path = "dbus_menu.rs"]
mod dbus_menu;
#[path = "registrar.rs"]
mod registrar;
use registrar::Registrar;

const COMPOSITOR: &str = "org.uflinux.Compositor1";
const CONTROL: &str = "/org/uflinux/Compositor1";
const DBUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
type GtkExport = (String, String, String, String, String);
type Info = (GtkExport, String, String, u32, u32, String);

pub(super) struct GlobalMenu {
    pub(super) root: gtk::ScrolledWindow,
    active: Rc<RefCell<Option<Rc<Focus>>>>,
}
impl GlobalMenu {
    pub(super) fn new() -> Self {
        // CenterBox allocates the remaining space beside Activities, the
        // clock and the status icons. Let the bar adapt to that allocation
        // without letting long menus change the panel's minimum size.
        let root = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .build();
        root.add_css_class("global-menu");
        let active = Rc::new(RefCell::new(None::<Rc<Focus>>));
        let current = Rc::downgrade(&active);
        root.hadjustment().connect_changed(move |adjustment| {
            let width = adjustment.page_size() as i32;
            if let Some(current) = current.upgrade()
                && let Some(view) = current.borrow().as_ref()
                && view.width.replace(width) != width
            {
                let weak = Rc::downgrade(view);
                glib::idle_add_local_once(move || {
                    if let Some(view) = weak.upgrade()
                        && view.width.get() == width
                    {
                        view.reflow();
                    }
                });
            }
        });
        Self { root, active }
    }
    fn clear(&self) {
        if self.active.take().is_some() {
            self.root.set_child(gtk::Widget::NONE)
        }
    }
}

pub(super) struct Host {
    panel: Weak<Panel>,
    bus: gio::DBusConnection,
    focus: Cell<Option<WindowId>>,
    generation: Cell<u64>,
    xid: Cell<u32>,
    registrar: RefCell<Option<Registrar>>,
    subscriptions: RefCell<Vec<gio::SignalSubscription>>,
    services: RefCell<Vec<String>>,
    enabled: bool,
}

impl Host {
    pub(super) fn sync(panel: &Rc<Panel>, groups: &[Group]) {
        let prefs = panel.prefs.borrow();
        let enabled = prefs.layout.global_menu(prefs.positions);
        if !enabled && prefs.layout != Layout::Gate {
            panel.menus.take();
            return;
        }
        let mut slot = panel.menus.borrow_mut();
        if slot.as_ref().is_some_and(|h| h.enabled != enabled) {
            slot.take();
        }
        if slot.is_none() {
            let Some(bus) = panel
                .app
                .upgrade()
                .and_then(|a| a.application.dbus_connection())
            else {
                return;
            };
            *slot = Some(Self::new(panel, bus, enabled));
        }
        let host = slot.as_ref().unwrap();
        let id = groups
            .iter()
            .flat_map(|g| &g.windows)
            .find(|w| w.focused)
            .map(|w| w.id);
        if host.focus.replace(id) != id {
            host.refresh()
        }
    }
    fn new(panel: &Rc<Panel>, bus: gio::DBusConnection, enabled: bool) -> Rc<Self> {
        let host = Rc::new(Self {
            bus,
            enabled,
            panel: Rc::downgrade(panel),
            focus: Cell::default(),
            generation: Cell::default(),
            xid: Cell::default(),
            registrar: RefCell::default(),
            subscriptions: RefCell::default(),
            services: RefCell::default(),
        });
        let weak = Rc::downgrade(&host);
        host.subscriptions
            .borrow_mut()
            .push(host.bus.subscribe_to_signal(
                Some(COMPOSITOR),
                Some(COMPOSITOR),
                Some("WindowMenuChanged"),
                Some(CONTROL),
                None,
                gio::DBusSignalFlags::NONE,
                move |_| {
                    if let Some(h) = weak.upgrade() {
                        h.refresh()
                    }
                },
            ));
        if enabled {
            match Registrar::start(&host) {
                Ok(r) => {
                    host.registrar.replace(Some(r));
                }
                Err(e) => eprintln!("AppMenu registrar: {e}"),
            }
            let weak = Rc::downgrade(&host);
            host.subscriptions
                .borrow_mut()
                .push(host.bus.subscribe_to_signal(
                    Some(DBUS),
                    Some(DBUS),
                    Some("NameOwnerChanged"),
                    Some(BUS_PATH),
                    None,
                    gio::DBusSignalFlags::NONE,
                    move |signal| {
                        if let Some(h) = weak.upgrade()
                            && let Some((name, _, new)) =
                                signal.parameters.get::<(String, String, String)>()
                        {
                            if new.is_empty()
                                && name.starts_with(':')
                                && let Some(r) = h.registrar.borrow().as_ref()
                            {
                                r.disconnected(&name)
                            }
                            if h.services.borrow().contains(&name) {
                                h.refresh()
                            }
                        }
                    },
                ));
        }
        host
    }
    pub(super) fn invalidate(&self) {
        self.focus.set(None);
        self.generation.set(self.generation.get().wrapping_add(1));
    }
    fn refresh(self: &Rc<Self>) {
        let Some(panel) = self.panel.upgrade() else {
            return;
        };
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        self.services.borrow_mut().clear();
        self.xid.set(0);
        for s in panel.surfaces.borrow().iter() {
            if let Some(m) = &s.global_menu {
                m.clear()
            }
        }
        let Some(id) = self.focus.get() else { return };
        let weak = Rc::downgrade(self);
        let bus = self.bus.clone();
        glib::spawn_future_local(async move {
            let Ok(reply) = bus
                .call_future(
                    Some(COMPOSITOR),
                    CONTROL,
                    COMPOSITOR,
                    "MenuInfo",
                    Some(&(id,).to_variant()),
                    None,
                    gio::DBusCallFlags::NO_AUTO_START,
                    1000,
                )
                .await
            else {
                return;
            };
            let Some((gtk, mut service, mut path, xid, pid, output)) = reply.get::<Info>() else {
                return;
            };
            let Some(host) = weak.upgrade().filter(|h| h.generation.get() == generation) else {
                return;
            };
            host.xid.set(xid);
            if xid != 0
                && let Some(entry) = host.registrar.borrow().as_ref().and_then(|r| r.lookup(xid))
            {
                (service, path) = entry;
            }
            let Some(active) = host.attach(id, &output) else {
                return;
            };
            if !host.enabled {
                return;
            }
            host.services.replace(vec![gtk.0.clone(), service.clone()]);
            drop(host);
            if gio::dbus_is_unique_name(&gtk.0)
                && (valid(&gtk.3) || valid(&gtk.4))
                && owner(&bus, &gtk.0, pid).await.is_some()
                && let Some(active) = active.upgrade()
            {
                active.gtk(&bus, gtk);
                return;
            }
            if valid(&path)
                && let Some(unique) = owner(&bus, &service, pid).await
                && let Some(active) = active.upgrade()
            {
                dbus_menu::connect(&active, &bus, unique, path);
            }
        });
    }
    fn attach(&self, id: WindowId, output: &str) -> Option<Weak<Focus>> {
        let panel = self.panel.upgrade()?;
        let surfaces = panel.surfaces.borrow();
        let menu = surfaces
            .iter()
            .find(|s| {
                s.monitor.connector().as_deref() == Some(output)
                    || (surfaces.len() == 1
                        && (output.is_empty() || s.monitor.connector().is_none()))
            })?
            .global_menu
            .as_ref()?;
        let group = panel
            .groups()
            .into_iter()
            .find(|g| g.windows.iter().any(|w| w.id == id && w.focused))?;
        let active = Focus::new(&panel, id, &group.name, menu);
        let weak = Rc::downgrade(&active);
        menu.active.replace(Some(active));
        Some(weak)
    }
}

fn valid(path: &str) -> bool {
    !path.is_empty() && path != "/" && glib::Variant::is_object_path(path)
}

// Bind to an exact connection, never guess from an app ID or title.
async fn owner(bus: &gio::DBusConnection, service: &str, pid: u32) -> Option<String> {
    if !gio::dbus_is_name(service) || pid == 0 {
        return None;
    }
    let call = |method: &str, name: &str| {
        bus.call_future(
            Some(DBUS),
            BUS_PATH,
            DBUS,
            method,
            Some(&(name,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1000,
        )
    };
    let unique = if gio::dbus_is_unique_name(service) {
        service.to_string()
    } else {
        call("GetNameOwner", service)
            .await
            .ok()?
            .get::<(String,)>()?
            .0
    };
    let (actual,) = call("GetConnectionUnixProcessID", &unique)
        .await
        .ok()?
        .get::<(u32,)>()?;
    (actual == pid).then_some(unique)
}

struct Focus {
    row: gtk::Box,
    button: gtk::MenuButton,
    width: Cell<i32>,
    app_model: RefCell<Option<gio::DBusMenuModel>>,
    source: RefCell<Option<gio::MenuModel>>,
    bar: gtk::PopoverMenuBar,
    remote: RefCell<Option<Rc<dbus_menu::Remote>>>,
}
impl Focus {
    fn new(panel: &Rc<Panel>, id: WindowId, name: &str, menu: &GlobalMenu) -> Rc<Self> {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("panel-strip");
        let label = gtk::Label::new(Some(name));
        label.set_max_width_chars(18);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.add_css_class("active-name");
        let button = gtk::MenuButton::builder()
            .child(&label)
            .has_frame(false)
            .build();
        let popup = gtk::Popover::builder().has_arrow(false).build();
        popup.add_css_class("uflinux-popup-surface");
        let weak = Rc::downgrade(panel);
        popup.connect_show(move |p| {
            if let Some(panel) = weak.upgrade()
                && let Some(group) = panel
                    .groups()
                    .into_iter()
                    .find(|g| g.windows.iter().any(|w| w.id == id))
                && let Some(content) = panel.task_menu(p, &group)
            {
                p.set_child(Some(&content));
            }
        });
        popup.connect_closed(|p| p.set_child(gtk::Widget::NONE));
        button.set_popover(Some(&popup));
        row.append(&button);
        let bar = gtk::PopoverMenuBar::from_model(Some(&gio::Menu::new()));
        row.append(&bar);
        menu.root.set_child(Some(&row));
        Rc::new(Self {
            row,
            button,
            bar,
            app_model: RefCell::default(),
            width: Cell::new(menu.root.width()),
            source: RefCell::default(),
            remote: RefCell::default(),
        })
    }
    fn gtk(
        self: &Rc<Self>,
        bus: &gio::DBusConnection,
        (owner, app, window, appmenu, bar): GtkExport,
    ) {
        for (prefix, path) in [("app", app), ("win", window)] {
            if valid(&path) {
                self.row.insert_action_group(
                    prefix,
                    Some(&gio::DBusActionGroup::get(bus, Some(&owner), &path)),
                );
            }
        }
        if valid(&appmenu) {
            let model = gio::DBusMenuModel::get(bus, Some(&owner), &appmenu);
            let weak = Rc::downgrade(self);
            let fallback = self.button.popover();
            let update = move |m: &gio::DBusMenuModel| {
                if let Some(active) = weak.upgrade() {
                    if m.n_items() > 0 {
                        active.button.set_menu_model(Some(m))
                    } else {
                        active.button.set_popover(fallback.as_ref())
                    }
                }
            };
            update(&model);
            model.connect_items_changed(move |m, _, _, _| update(m));
            self.app_model.replace(Some(model));
        }
        if valid(&bar) {
            let model = gio::DBusMenuModel::get(bus, Some(&owner), &bar);
            let weak = Rc::downgrade(self);
            model.connect_items_changed(move |_, _, _, _| {
                if let Some(active) = weak.upgrade() {
                    active.reflow()
                }
            });
            self.model(model.upcast());
        }
    }
    fn model(&self, model: gio::MenuModel) {
        self.source.replace(Some(model));
        self.reflow()
    }
    fn reflow(&self) {
        let source = self.source.borrow();
        let Some(model) = source.as_ref() else { return };
        let available = self.width.get() - self.button.measure(gtk::Orientation::Horizontal, -1).1;
        let measure = |label: &str| self.row.create_pango_layout(Some(label)).pixel_size().0 + 26;
        let more = crate::tr("More");
        let labels: Vec<_> = (0..model.n_items().min(512))
            .map(|i| {
                model
                    .item_attribute_value(i, "label", None)
                    .and_then(|v| v.get::<String>())
                    .unwrap_or_default()
            })
            .collect();
        let widths: Vec<_> = labels.iter().map(|s| measure(s)).collect();
        // PopoverMenuBar only accepts submenu headings. Keep other
        // top-level commands in their original order under More.
        let headings = (0..labels.len())
            .take_while(|i| model.item_link(*i as i32, "submenu").is_some())
            .count();
        let split = fit(&widths, available, measure(&more), headings);
        let shown = gio::Menu::new();
        let overflow = gio::Menu::new();
        for (i, label) in labels.iter().enumerate() {
            let item = gio::MenuItem::from_model(model, i as i32);
            if i < split {
                shown.append_item(&item);
            } else {
                if label.is_empty()
                    && let Some(section) = model.item_link(i as i32, "section")
                {
                    overflow.append_section(None, &section);
                } else {
                    overflow.append_item(&item)
                }
            }
        }
        if overflow.n_items() > 0 {
            shown.append_submenu(Some(&more), &overflow)
        }
        self.bar.set_menu_model(Some(&shown));
    }
}

fn fit(widths: &[i32], available: i32, more: i32, headings: usize) -> usize {
    if headings == widths.len() && widths.iter().sum::<i32>() <= available {
        return widths.len();
    }
    let mut remaining = available - more;
    widths[..headings]
        .iter()
        .take_while(|&&w| {
            remaining -= w;
            remaining >= 0
        })
        .count()
}
#[test]
fn overflow_reserves_more_only_when_needed() {
    assert_eq!(fit(&[50, 60, 40], 150, 55, 3), 3);
    assert_eq!(fit(&[50, 60, 40], 149, 55, 3), 1);
    assert_eq!(fit(&[60, 10], 90, 55, 1), 0);
    assert_eq!(fit(&[100], 80, 55, 1), 0);
}
