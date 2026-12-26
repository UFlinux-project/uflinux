//! X11 DBusMenu clients register their XID on the session bus. Wayland
//! clients also watch this name to decide when to export a menu.
use super::*;
use glib::variant::ObjectPath;

const NAME: &str = "com.canonical.AppMenu.Registrar";
const PATH: &str = "/com/canonical/AppMenu/Registrar";
const XML: &str = r#"<node><interface name="com.canonical.AppMenu.Registrar">
<method name="RegisterWindow"><arg type="u"/><arg type="o"/></method>
<method name="UnregisterWindow"><arg type="u"/></method>
<method name="GetMenuForWindow"><arg type="u"/><arg direction="out" type="s"/><arg direction="out" type="o"/></method>
<method name="GetMenus"><arg direction="out" type="a(uso)"/></method>
<signal name="WindowRegistered"><arg type="u"/><arg type="s"/><arg type="o"/></signal>
<signal name="WindowUnregistered"><arg type="u"/></signal>
</interface></node>"#;

pub(super) struct Registrar {
    bus: gio::DBusConnection,
    registration: Option<gio::RegistrationId>,
    owner: Option<gio::OwnerId>,
    windows: RefCell<HashMap<u32, (String, ObjectPath)>>,
    host: Weak<Host>,
}

impl Registrar {
    pub(super) fn start(host: &Rc<Host>) -> Result<Self, glib::Error> {
        let bus = host.bus.clone();
        let weak = Rc::downgrade(host);
        let info = gio::DBusNodeInfo::for_xml(XML)?.interfaces()[0].clone();
        let registration = bus
            .register_object(PATH, &info)
            .method_call(move |_, sender, _, _, method, params, invocation| {
                if let Some(host) = weak.upgrade()
                    && let Some(registrar) = host.registrar.borrow().as_ref()
                    && let Some(reply) =
                        registrar.request(sender.unwrap_or_default(), method, &params)
                {
                    invocation.return_value(Some(&reply));
                } else {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "Invalid window registration",
                    );
                }
            })
            .build()?;
        let owner = gio::bus_own_name(
            gio::BusType::Session,
            NAME,
            gio::BusNameOwnerFlags::NONE,
            |_, _| {},
            |_, _| {},
            |_, _| {},
        );
        Ok(Self {
            bus,
            registration: Some(registration),
            owner: Some(owner),
            windows: RefCell::default(),
            host: Rc::downgrade(host),
        })
    }
    pub(super) fn lookup(&self, xid: u32) -> Option<(String, String)> {
        self.windows
            .borrow()
            .get(&xid)
            .map(|(s, p)| (s.clone(), p.as_str().into()))
    }
    fn request(&self, sender: &str, method: &str, params: &glib::Variant) -> Option<glib::Variant> {
        match method {
            "RegisterWindow" => {
                let (id, path) = params.get::<(u32, ObjectPath)>()?;
                {
                    let mut entries = self.windows.borrow_mut();
                    if id == 0
                        || !gio::dbus_is_unique_name(sender)
                        || entries
                            .get(&id)
                            .map_or(entries.len() >= 4096, |(s, _)| s != sender)
                    {
                        return None;
                    }
                    entries.insert(id, (sender.into(), path.clone()));
                }
                self.changed(id, "WindowRegistered", &(id, sender, path).to_variant());
            }
            "UnregisterWindow" => {
                let (id,) = params.get::<(u32,)>()?;
                self.remove(id, sender);
            }
            "GetMenuForWindow" => {
                let (id,) = params.get::<(u32,)>()?;
                return Some(
                    self.windows
                        .borrow()
                        .get(&id)
                        .cloned()
                        .unwrap_or_else(|| (String::new(), ObjectPath::try_from("/").unwrap()))
                        .to_variant(),
                );
            }
            "GetMenus" => {
                let entries: Vec<_> = self
                    .windows
                    .borrow()
                    .iter()
                    .map(|(id, (s, p))| (*id, s.clone(), p.clone()))
                    .collect();
                return Some((entries,).to_variant());
            }
            _ => return None,
        }
        Some(().to_variant())
    }
    fn changed(&self, id: u32, signal: &str, params: &glib::Variant) {
        let _ = self.bus.emit_signal(None, PATH, NAME, signal, Some(params));
        if let Some(host) = self.host.upgrade()
            && host.xid.get() == id
        {
            host.refresh()
        }
    }
    fn remove(&self, id: u32, sender: &str) {
        if self
            .windows
            .borrow()
            .get(&id)
            .is_some_and(|(s, _)| s == sender)
        {
            self.windows.borrow_mut().remove(&id);
            self.changed(id, "WindowUnregistered", &(id,).to_variant());
        }
    }
    pub(super) fn disconnected(&self, sender: &str) {
        let ids: Vec<_> = self
            .windows
            .borrow()
            .iter()
            .filter_map(|(id, (s, _))| (sender == s).then_some(*id))
            .collect();
        for id in ids {
            self.remove(id, sender);
        }
    }
}
impl Drop for Registrar {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            gio::bus_unown_name(owner)
        }
        if let Some(id) = self.registration.take() {
            let _ = self.bus.unregister_object(id);
        }
    }
}
