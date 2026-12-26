//! ConnMan VPN client (net.connman.vpn, served by connman-vpnd). Mirrors
//! network.rs: event-driven cache, coalesced reload, published Vpn view. When
//! vpnd is dormant, publish its activation capability without starting it.
//!
//! The API (verified against ConnMan 2.0): Manager.Create(a{sv}) is async and
//! replies with the connection object path; unknown string keys in the dict
//! (WireGuard.*) are stored verbatim on the provider, so an import is a single
//! Create call. Connections expose GetProperties/SetProperty/Connect/Disconnect;
//! removal goes through Manager.Remove, which also deletes vpnd's own storage
//! file, so no root helper is involved.
use crate::{
    bus::{self, Properties},
    *,
};
use glib::variant::{ObjectPath, ToVariant};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

const NAME: &str = "net.connman.vpn";
const MANAGER: &str = "net.connman.vpn.Manager";
const CONNECTION: &str = "net.connman.vpn.Connection";
// The Manager interface is registered at "/" on the VPN bus name.
const MANAGER_PATH: &str = "/";
const KEYS: &[&str] = &[
    "WireGuard.PrivateKey",
    "WireGuard.PublicKey",
    "WireGuard.AllowedIPs",
    "WireGuard.Address",
    "WireGuard.PresharedKey",
    "WireGuard.ListenPort",
    "WireGuard.EndpointPort",
    "WireGuard.PersistentKeepalive",
];

pub struct Client {
    subscriptions: RefCell<Vec<gio::SignalSubscription>>,
    bus: gio::DBusConnection,
    view: RefCell<Vpn>,
    owner_generation: Cell<u64>,
    scheduled: Cell<bool>,
    again: Cell<bool>,
    emit: Rc<dyn Fn(Vpn)>,
}
impl Client {
    pub async fn new(system: &gio::DBusConnection, emit: Rc<dyn Fn(Vpn)>) -> Result<Rc<Self>> {
        let bus = system.clone();
        let this = Rc::new(Self {
            subscriptions: RefCell::new(Vec::new()),
            bus,
            view: RefCell::new(Vpn::default()),
            owner_generation: Cell::new(0),
            scheduled: Cell::new(false),
            again: Cell::new(false),
            emit,
        });
        let weak = Rc::downgrade(&this);
        let subscription = this.bus.subscribe_to_signal(
            Some(NAME),
            None,
            None,
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |_| {
                if let Some(this) = weak.upgrade() {
                    this.schedule();
                }
            },
        );
        this.subscriptions.borrow_mut().push(subscription);
        let weak = Rc::downgrade(&this);
        let subscription = this.bus.subscribe_to_signal(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameOwnerChanged"),
            Some("/org/freedesktop/DBus"),
            Some(NAME),
            gio::DBusSignalFlags::NONE,
            move |_| {
                if let Some(this) = weak.upgrade() {
                    let task = this.clone();
                    glib::MainContext::default().spawn_local(async move {
                        task.initialize().await;
                    });
                }
            },
        );
        this.subscriptions.borrow_mut().push(subscription);
        this.initialize().await;
        Ok(this)
    }
    fn publish(&self) {
        (self.emit)(self.view.borrow().clone());
    }
    fn schedule(self: &Rc<Self>) {
        if self.scheduled.replace(true) {
            self.again.set(true);
            return;
        }
        let this = self.clone();
        glib::idle_add_local_once(move || {
            glib::MainContext::default().spawn_local(async move {
                let _ = this.reload().await;
                this.scheduled.set(false);
                if this.again.replace(false) {
                    this.schedule();
                }
            });
        });
    }
    async fn initialize(self: &Rc<Self>) {
        let generation = self.owner_generation.get().wrapping_add(1);
        self.owner_generation.set(generation);
        let owner = bus::call(
            &self.bus,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetNameOwner",
            Some(&(NAME,).to_variant()),
        )
        .await;
        if self.owner_generation.get() != generation {
            return;
        }
        if owner.is_err() {
            let last_known = self.view.borrow().activatable;
            *self.view.borrow_mut() = Vpn {
                activatable: last_known,
                ..Vpn::default()
            };
            let activatable = bus::call(
                &self.bus,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "ListActivatableNames",
                None,
            )
            .await
            .ok()
            .and_then(|v| v.get::<(Vec<String>,)>())
            .is_some_and(|(names,)| names.iter().any(|name| name == NAME));
            if self.owner_generation.get() == generation && !self.view.borrow().available {
                *self.view.borrow_mut() = Vpn {
                    activatable,
                    ..Vpn::default()
                };
            }
            self.publish();
            return;
        }
        let _ = self.reload().await;
    }
    async fn manager(&self, method: &str, args: Option<&glib::Variant>) -> Result<glib::Variant> {
        bus::call(&self.bus, NAME, MANAGER_PATH, MANAGER, method, args).await
    }
    async fn connection_call(&self, path: &str, method: &str) -> Result<()> {
        validate::vpn_connection(path)?;
        if !self.view.borrow().tunnels.iter().any(|t| t.path == path) {
            return Err(crate::mark("The VPN connection is no longer available").into());
        }
        bus::call(&self.bus, NAME, path, CONNECTION, method, None)
            .await
            .map(|_| ())
    }
    pub async fn reload(&self) -> Result<()> {
        let generation = self.owner_generation.get();
        let reply = self
            .bus
            .call_future(
                Some(NAME),
                MANAGER_PATH,
                MANAGER,
                "GetConnections",
                None,
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                5_000,
            )
            .await
            .map_err(|error| error.to_string())?;
        let Some(connections) = reply.get::<(Vec<(ObjectPath, Properties)>,)>() else {
            return Err(crate::mark("Invalid VPN connection list").into());
        };
        let view = Vpn {
            available: true,
            activatable: self.view.borrow().activatable,
            tunnels: connections
                .0
                .into_iter()
                .map(|(path, p)| VpnTunnel {
                    path: path.to_string(),
                    name: bus::text(&p, "Name"),
                    kind: bus::text(&p, "Type"),
                    host: bus::text(&p, "Host"),
                    state: bus::text(&p, "State"),
                    interface: bus::text(&p, "Index"),
                })
                .collect(),
        };
        if self.owner_generation.get() != generation {
            return Ok(());
        }
        *self.view.borrow_mut() = view;
        self.publish();
        Ok(())
    }
    pub async fn execute(&self, action: &Action) -> Result<()> {
        if !self.view.borrow().available {
            bus::call_with_timeout(
                &self.bus,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "StartServiceByName",
                Some(&(NAME, 0u32).to_variant()),
                5_000,
            )
            .await?;
            self.reload().await?;
        }
        match action {
            Action::VpnActivate {} => return Ok(()),
            Action::VpnConnect { tunnel } => {
                validate::vpn_connection(tunnel)?;
                if !self.view.borrow().tunnels.iter().any(|t| t.path == *tunnel) {
                    return Err(crate::mark("The VPN connection is no longer available").into());
                }
                bus::call(&self.bus, NAME, tunnel, CONNECTION, "Connect", None).await?;
            }
            Action::VpnDisconnect { tunnel } => {
                self.connection_call(tunnel, "Disconnect").await?;
            }
            Action::VpnRemove { tunnel } => {
                validate::vpn_connection(tunnel)?;
                if !self.view.borrow().tunnels.iter().any(|t| t.path == *tunnel) {
                    return Err(crate::mark("The VPN connection is no longer available").into());
                }
                let path = ObjectPath::try_from(tunnel.clone())
                    .map_err(|_| crate::mark("Invalid VPN connection"))?;
                self.manager("Remove", Some(&(path,).to_variant())).await?;
            }
            Action::VpnImport { name, host, keys } => {
                if name.trim().is_empty() || name.len() > 64 {
                    return Err(
                        crate::mark("Give the VPN connection a name up to 64 characters").into(),
                    );
                }
                if !validate::server(host) {
                    return Err(crate::mark(
                        "The VPN endpoint is not a valid host name or address",
                    )
                    .into());
                }
                let mut dict: BTreeMap<String, String> = BTreeMap::new();
                for key in KEYS {
                    let value = keys
                        .get(*key)
                        .map(|v| v.trim().to_string())
                        .unwrap_or_default();
                    if value.is_empty() {
                        continue;
                    }
                    if value.len() > 512 || value.contains(['\n', '\r', '\0']) {
                        return Err(crate::mark("{key} is not a valid value")
                            .replace("{key}", key)
                            .into());
                    }
                    dict.insert((*key).to_string(), value);
                }
                for required in [
                    "WireGuard.PrivateKey",
                    "WireGuard.PublicKey",
                    "WireGuard.AllowedIPs",
                    "WireGuard.Address",
                ] {
                    if !dict.contains_key(required) {
                        return Err(crate::mark("The configuration is missing {required}")
                            .replace("{required}", required)
                            .into());
                    }
                }
                let mut create: Properties =
                    dict.into_iter().map(|(k, v)| (k, v.to_variant())).collect();
                create.insert("Type".into(), "wireguard".to_variant());
                create.insert("Name".to_string(), name.to_variant());
                create.insert("Host".into(), host.to_variant());
                // Manager.Create wants a plain (a{sv}) tuple body; VariantDict
                // serializes to a{sv} and tuple_from_iter keeps that type.
                let body = glib::VariantDict::new(None);
                for (key, value) in create {
                    body.insert_value(&key, &value);
                }
                let args = glib::Variant::tuple_from_iter([glib::Variant::from(body)]);
                bus::call(
                    &self.bus,
                    NAME,
                    MANAGER_PATH,
                    MANAGER,
                    "Create",
                    Some(&args),
                )
                .await?;
            }
            _ => return Err(crate::mark("Not a VPN action").into()),
        }
        Ok(())
    }
}
