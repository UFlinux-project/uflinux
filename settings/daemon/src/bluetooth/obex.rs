//! OBEX object push. Only local Settings decisions can release an incoming file.
use super::*;
use gio::prelude::*;
use std::path::PathBuf;
const OBEX: &str = "org.bluez.obex";
const ROOT: &str = "/org/bluez/obex";
const AGENT: &str = "/org/uflinux/Settings/Incoming";
const MANAGER: &str = "org.bluez.obex.AgentManager1";
const TRANSFER: &str = "org.bluez.obex.Transfer1";
const XML: &str = r#"<node><interface name="org.bluez.obex.Agent1">
<method name="AuthorizePush"><arg type="o"/><arg direction="out" type="s"/></method>
<method name="Cancel"/><method name="Release"/>
</interface></node>"#;
#[derive(Default)]
pub(super) struct Obex {
    subscriptions: RefCell<Vec<gio::SignalSubscription>>,
    registered: Cell<bool>,
    epoch: Cell<u64>,
    pending: RefCell<HashMap<String, (gio::DBusMethodInvocation, String)>>,
    staging: RefCell<HashMap<String, (PathBuf, PathBuf)>>,
    sizes: RefCell<HashMap<String, u64>>,
    sending: RefCell<HashSet<String>>,
    outgoing: RefCell<HashMap<String, ObjectPath>>,
}
fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.len() <= 200
        && !s.contains(['/', '\\'])
        && !s.chars().any(char::is_control)
}
pub(super) fn locked() -> bool {
    glib::user_runtime_dir().join("uflinux-locked").exists()
}
impl Client {
    async fn obex_call(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        args: &glib::Variant,
    ) -> Result<glib::Variant> {
        bus::call_with_timeout(
            &self.session,
            OBEX,
            path,
            interface,
            method,
            Some(args),
            30000,
        )
        .await
    }
    fn finish_transfer(&self, id: &str, success: bool) {
        if let Some((inv, _)) = self.obex.pending.borrow_mut().remove(id) {
            inv.return_dbus_error("org.bluez.obex.Error.Rejected", "Declined")
        }
        if let Some((staging, dest)) = self.obex.staging.borrow_mut().remove(id) {
            if success {
                let mut target = dest.clone();
                for n in 1..=1000 {
                    match fs::hard_link(&staging, &target) {
                        Ok(()) => break,
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => {
                            target = dest.with_file_name(format!(
                                "{n}-{}",
                                dest.file_name().unwrap().to_string_lossy()
                            ));
                        }
                        Err(_) => {
                            self.notice(
                                "Bluetooth",
                                crate::mark("Could not save the received file"),
                            );
                            break;
                        }
                    }
                }
            }
            let _ = fs::remove_file(staging);
        }
        self.obex.sizes.borrow_mut().remove(id);
        let removed = self.obex.outgoing.borrow_mut().remove(id);
        if let Some(session) = removed
            && !self.obex.sending.borrow().contains(session.as_str())
            && !self.obex.outgoing.borrow().values().any(|v| *v == session)
        {
            self.remove_session(session);
        }
        self.view.borrow_mut().transfers.retain(|t| t.id != id);
    }
    fn remove_session(&self, session: ObjectPath) {
        let bus = self.session.clone();
        glib::MainContext::default().spawn_local(async move {
            let _ = bus::call(
                &bus,
                OBEX,
                ROOT,
                "org.bluez.obex.Client1",
                "RemoveSession",
                Some(&(session,).to_variant()),
            )
            .await;
        });
    }
    pub(super) fn end_receive(&self) {
        self.obex.epoch.set(self.obex.epoch.get() + 1);
        let ids = self
            .obex
            .pending
            .borrow()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for id in ids {
            self.finish_transfer(&id, false);
        }
        if std::mem::take(&mut self.view.borrow_mut().receiving) {
            let bus = self.session.clone();
            glib::MainContext::default().spawn_local(async move {
                let _ = bus::call(
                    &bus,
                    OBEX,
                    ROOT,
                    MANAGER,
                    "UnregisterAgent",
                    Some(&(ObjectPath::try_from(AGENT).unwrap(),).to_variant()),
                )
                .await;
            });
        }
    }
    pub(super) fn stop_obex(&self) {
        self.end_receive();
        let transfers = self.view.borrow().transfers.clone();
        for t in transfers {
            self.finish_transfer(&t.id, false);
        }
        self.obex.subscriptions.borrow_mut().clear();
    }
    fn watch(self: &Rc<Self>) -> Result<()> {
        if !self.obex.registered.get() {
            let info = gio::DBusNodeInfo::for_xml(XML).unwrap().interfaces()[0].clone();
            let weak = Rc::downgrade(self);
            self.session
                .register_object(AGENT, &info)
                .method_call(move |_, sender, _, _, method, args, inv| {
                    let Some(this) = weak.upgrade() else { return };
                    let method = method.to_string();
                    let sender = sender.unwrap_or("").to_string();
                    glib::MainContext::default().spawn_local(async move {
                        let dbus = "org.freedesktop.DBus";
                        let owner = bus::call(
                            &this.session,
                            dbus,
                            "/org/freedesktop/DBus",
                            dbus,
                            "GetNameOwner",
                            Some(&(OBEX,).to_variant()),
                        )
                        .await;
                        if owner.ok().and_then(|v| v.get::<(String,)>()) != Some((sender,)) {
                            inv.return_dbus_error(
                                "org.bluez.obex.Error.Rejected",
                                "Unexpected caller",
                            );
                            return;
                        }
                        if method != "AuthorizePush" {
                            if method == "Release" {
                                this.view.borrow_mut().receiving = false;
                            }
                            let pending = this
                                .obex
                                .pending
                                .borrow()
                                .keys()
                                .cloned()
                                .collect::<Vec<_>>();
                            for id in pending {
                                this.finish_transfer(&id, false);
                            }
                            inv.return_value(None);
                            this.render();
                            return;
                        }
                        let id = args.child_get::<ObjectPath>(0).to_string();
                        let Ok((name, device)) = this.incoming(&id).await else {
                            inv.return_dbus_error(
                                "org.bluez.obex.Error.Rejected",
                                crate::mark("Not accepting this file"),
                            );
                            return;
                        };
                        this.view.borrow_mut().transfers.push(BluetoothTransfer {
                            id: id.clone(),
                            name: format!("{device} · {name}"),
                            status: TRANSFER_INCOMING.into(),
                            percent: None,
                        });
                        this.obex
                            .pending
                            .borrow_mut()
                            .insert(id.clone(), (inv, name));
                        this.notice(
                            crate::mark("Bluetooth file request"),
                            crate::mark("Open Bluetooth to accept or decline the file."),
                        );
                        this.render();
                        let weak = Rc::downgrade(&this);
                        glib::timeout_add_local_once(Duration::from_secs(30), move || {
                            if let Some(this) = weak.upgrade()
                                && this.obex.pending.borrow().contains_key(&id)
                            {
                                this.finish_transfer(&id, false);
                                this.render();
                            }
                        });
                    });
                })
                .build()
                .map_err(|e| e.to_string())?;
            self.obex.registered.set(true);
        }
        if self.obex.subscriptions.borrow().is_empty() {
            let weak = Rc::downgrade(self);
            self.obex
                .subscriptions
                .borrow_mut()
                .push(self.session.subscribe_to_signal(
                    Some(OBEX),
                    Some(PROPS),
                    Some("PropertiesChanged"),
                    None,
                    Some(TRANSFER),
                    gio::DBusSignalFlags::NONE,
                    move |s| {
                        if let Some(this) = weak.upgrade() {
                            this.progress(s.object_path, &s.parameters.child_get::<Properties>(1));
                        }
                    },
                ));
            let weak = Rc::downgrade(self);
            self.obex
                .subscriptions
                .borrow_mut()
                .push(self.session.subscribe_to_signal(
                    Some("org.freedesktop.DBus"),
                    Some("org.freedesktop.DBus"),
                    Some("NameOwnerChanged"),
                    None,
                    Some(OBEX),
                    gio::DBusSignalFlags::NONE,
                    move |s| {
                        if s.parameters.child_get::<String>(2).is_empty()
                            && let Some(this) = weak.upgrade()
                        {
                            this.view.borrow_mut().receiving = false;
                            this.stop_obex();
                            this.render();
                        }
                    },
                ));
        }
        Ok(())
    }
    fn progress(self: &Rc<Self>, id: &str, props: &Properties) {
        let mut v = self.view.borrow_mut();
        let Some(t) = v.transfers.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let status = bus::text(props, "Status");
        if matches!(status.as_str(), "complete" | "error") {
            drop(v);
            self.finish_transfer(id, status == "complete");
            self.notice(
                "Bluetooth",
                if status == "complete" {
                    crate::mark("File transfer complete")
                } else {
                    crate::mark("File transfer failed")
                },
            );
        } else {
            if let Some(size) = props.get("Size").and_then(|v| v.get()) {
                self.obex.sizes.borrow_mut().insert(id.into(), size);
            }
            if let Some(n) = props.get("Transferred").and_then(|v| v.get::<u64>())
                && let Some(size) = self.obex.sizes.borrow().get(id).filter(|s| **s > 0)
            {
                let percent = (n.saturating_mul(100) / size).min(100) as u8;
                if t.percent == Some(percent) {
                    return;
                }
                t.percent = Some(percent);
            } else {
                return;
            }
            drop(v);
        }
        (self.emit)(self.view.borrow().clone());
    }
    async fn incoming(&self, id: &str) -> Result<(String, String)> {
        let p = self
            .obex_call(id, PROPS, "GetAll", &(TRANSFER,).to_variant())
            .await?
            .child_get::<Properties>(0);
        let name = bus::text(&p, "Name");
        let path = p
            .get("Session")
            .and_then(|v| v.str())
            .ok_or(crate::mark("Unknown sender"))?;
        let session = self
            .obex_call(
                path,
                PROPS,
                "GetAll",
                &("org.bluez.obex.Session1",).to_variant(),
            )
            .await?
            .child_get::<Properties>(0);
        let addr = bus::text(&session, "Destination");
        let v = self.view.borrow();
        let dev = v
            .devices
            .iter()
            .find(|d| d.paired && !addr.is_empty() && d.address.eq_ignore_ascii_case(&addr))
            .ok_or(crate::mark("Pair first"))?;
        if !v.receiving || locked() || !safe_name(&name) || !self.obex.pending.borrow().is_empty() {
            return Err(crate::mark("Incoming transfer declined").into());
        }
        if let Some(size) = p.get("Size").and_then(|v| v.get::<u64>()) {
            self.obex.sizes.borrow_mut().insert(id.into(), size);
        }
        Ok((name, dev.alias.clone()))
    }
    pub(super) async fn transfer(self: &Rc<Self>, action: &Action) -> Result<()> {
        if !self.view.borrow().powered || locked() {
            return Err(crate::mark("Bluetooth is unavailable").into());
        }
        self.watch()?;
        match action {
            Action::BluetoothReceive { enabled } => {
                if !enabled {
                    self.end_receive();
                } else if !self.view.borrow().receiving {
                    let epoch = self.obex.epoch.get();
                    self.obex_call(
                        ROOT,
                        MANAGER,
                        "RegisterAgent",
                        &(ObjectPath::try_from(AGENT).unwrap(),).to_variant(),
                    )
                    .await?;
                    self.view.borrow_mut().receiving = true;
                    if epoch != self.obex.epoch.get() || locked() {
                        self.end_receive();
                    }
                    let weak = Rc::downgrade(self);
                    glib::timeout_add_local_once(Duration::from_secs(600), move || {
                        if let Some(this) = weak.upgrade()
                            && epoch == this.obex.epoch.get()
                        {
                            this.end_receive();
                            this.render()
                        }
                    });
                }
            }
            Action::BluetoothTransfer { id, accept } => {
                if !self.view.borrow().transfers.iter().any(|t| t.id == *id) {
                    return Err(crate::mark("Transfer expired").into());
                }
                if *accept {
                    if !self.view.borrow().receiving {
                        return Err(crate::mark("Receive window closed").into());
                    }
                    let dir = glib::user_special_dir(glib::UserDirectory::Downloads)
                        .unwrap_or_else(|| glib::home_dir().join("Downloads"));
                    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    let stage = dir.join(format!(".uflinux-{}.part", glib::uuid_string_random()));
                    let path = stage
                        .to_str()
                        .ok_or(crate::mark("Invalid Downloads directory"))?
                        .to_owned();
                    let (inv, name) = self
                        .obex
                        .pending
                        .borrow_mut()
                        .remove(id)
                        .ok_or(crate::mark("Request expired"))?;
                    self.obex
                        .staging
                        .borrow_mut()
                        .insert(id.clone(), (stage, dir.join(name)));
                    if let Some(t) = self
                        .view
                        .borrow_mut()
                        .transfers
                        .iter_mut()
                        .find(|t| &t.id == id)
                    {
                        t.status = crate::mark("Receiving").into();
                    }
                    inv.return_value(Some(&(path,).to_variant()));
                } else {
                    if !self.obex.pending.borrow().contains_key(id) {
                        self.obex_call(id, TRANSFER, "Cancel", &().to_variant())
                            .await?;
                    }
                    self.finish_transfer(id, false);
                }
            }
            Action::BluetoothSend { device, files } => {
                let addr = self
                    .view
                    .borrow()
                    .devices
                    .iter()
                    .find(|d| d.paired && &d.path == device)
                    .ok_or(crate::mark("Pair this device first"))?
                    .address
                    .clone();
                if files.is_empty() || files.len() > 64 {
                    return Err(crate::mark("Select 1–64 files").into());
                }
                let selected = files.clone();
                if !gio::spawn_blocking(move || {
                    selected.iter().all(|p| {
                        Path::new(p).is_absolute()
                            && !p.contains('\0')
                            && fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
                    })
                })
                .await
                .unwrap_or(false)
                {
                    return Err(crate::mark("Select regular files only").into());
                }
                let args = HashMap::from([("Target", "opp".to_variant())]);
                let session = self
                    .obex_call(
                        ROOT,
                        "org.bluez.obex.Client1",
                        "CreateSession",
                        &(addr, args).to_variant(),
                    )
                    .await?
                    .child_get::<ObjectPath>(0);
                self.obex.sending.borrow_mut().insert(session.to_string());
                let result = async {
                    for file in files {
                        if !self.view.borrow().powered || locked() {
                            return Err(crate::mark("Bluetooth unavailable").to_string());
                        }
                        let reply = self
                            .obex_call(
                                &session,
                                "org.bluez.obex.ObjectPush1",
                                "SendFile",
                                &(file,).to_variant(),
                            )
                            .await;
                        let Ok(reply) = reply else {
                            return Err(crate::mark("Device did not accept the transfer").into());
                        };
                        if !self.view.borrow().powered {
                            return Err(crate::mark("Bluetooth turned off").into());
                        }
                        let id = reply.child_get::<ObjectPath>(0).to_string();
                        self.obex
                            .outgoing
                            .borrow_mut()
                            .insert(id.clone(), session.clone());
                        self.view.borrow_mut().transfers.push(BluetoothTransfer {
                            id: id.clone(),
                            name: Path::new(file)
                                .file_name()
                                .unwrap()
                                .to_string_lossy()
                                .into(),
                            status: crate::mark("Sending").into(),
                            percent: Some(0),
                        });
                        self.progress(&id, &reply.child_get::<Properties>(1));
                        self.render();
                    }
                    Ok(())
                }
                .await;
                self.obex.sending.borrow_mut().remove(session.as_str());
                if !self.obex.outgoing.borrow().values().any(|v| *v == session) {
                    self.remove_session(session);
                }
                result?;
            }
            _ => return Err(crate::mark("Invalid transfer").into()),
        }
        self.render();
        Ok(())
    }
    pub(super) fn notice(&self, title: &str, body: &str) {
        let bus = self.session.clone();
        let args = (
            "Bluetooth",
            0u32,
            "bluetooth-active-symbolic",
            title,
            body,
            Vec::<String>::new(),
            Properties::new(),
            6000i32,
        )
            .to_variant();
        glib::MainContext::default().spawn_local(async move {
            let _ = bus::call(
                &bus,
                "org.freedesktop.Notifications",
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                "Notify",
                Some(&args),
            )
            .await;
        });
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn safe_incoming_names() {
        for s in ["", ".hidden", "../a", "a/b", "a\\b", "a\nb"] {
            assert!(!super::safe_name(s))
        }
        assert!(super::safe_name("Report.pdf"));
    }
}
