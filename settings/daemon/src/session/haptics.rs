//! A bounded, private pipe to the on-demand worker. Only the settings windows
//! may start devices. Sensor updates are returned solely to the calling UI.
use super::*;
use settings_core::haptics::{Command as Op, Samples, Update};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender};

pub(super) struct Worker {
    tx: SyncSender<Op>,
    serial: u64,
    samples: Samples,
}

impl App {
    fn start_haptics(self: &Rc<Self>) -> Result<Worker> {
        let mut child = Command::new("/usr/libexec/uflinux-haptics")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| crate::mark("Could not start the haptics service"))?;
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = mpsc::sync_channel::<Op>(64);
        let (events, updates) = async_channel::bounded(32);
        std::thread::spawn(move || {
            while let Ok(op) = rx.recv() {
                if serde_json::to_writer(&mut input, &op).is_err()
                    || input.write_all(b"\n").is_err()
                {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            let mut line = Vec::new();
            while let Ok(n) = output
                .by_ref()
                .take(MAX_REQUEST as u64 + 1)
                .read_until(b'\n', &mut line)
            {
                if n == 0 || n > MAX_REQUEST {
                    break;
                }
                let Ok(msg) = serde_json::from_slice::<Update>(&line) else {
                    break;
                };
                if events.send_blocking(msg).is_err() {
                    break;
                }
                line.clear();
            }
            drop(events);
            drop(output);
            let _ = child.wait();
        });
        let serial = files::unique();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(update) = updates.recv().await {
                let Some(app) = weak.upgrade() else { return };
                let mut worker = app.haptics.borrow_mut();
                let Some(live) = worker.as_mut().filter(|w| w.serial == serial) else {
                    return;
                };
                match update {
                    Update::State(state) => {
                        // Do not return old readings while a new generation initializes.
                        let mut view = app.view.borrow_mut();
                        live.samples.retain(|id, _| {
                            state.devices.iter().any(|d| {
                                d.id == *id
                                    && view
                                        .haptics
                                        .devices
                                        .iter()
                                        .any(|old| old.id == *id && old.generation == d.generation)
                            })
                        });
                        view.haptics = state;
                        drop(view);
                        drop(worker);
                        app.publish();
                    }
                    Update::Samples(values) => live.samples = values,
                }
            }
            if let Some(app) = weak.upgrade()
                && app
                    .haptics
                    .borrow()
                    .as_ref()
                    .is_some_and(|w| w.serial == serial)
            {
                app.end_haptics();
            }
        });
        Ok(Worker {
            tx,
            serial,
            samples: Samples::default(),
        })
    }
    pub(super) fn end_haptics(self: &Rc<Self>) {
        if let Some(worker) = self.haptics.take() {
            let _ = worker.tx.try_send(Op::Shutdown {});
            self.view.borrow_mut().haptics = Default::default();
            self.publish();
        }
    }
    pub(super) fn stop_bluetooth_haptics(&self, path: Option<&str>, forget: bool) {
        let Some(ref worker) = *self.haptics.borrow() else {
            return;
        };
        for d in &self.view.borrow().haptics.devices {
            if d.path.starts_with("/org/bluez/") && path.is_none_or(|p| p == d.path) {
                let id = d.id.clone();
                let _ = worker.tx.try_send(if forget {
                    Op::Forget { id }
                } else {
                    Op::Disconnect { id }
                });
            }
        }
    }
    async fn haptic_caller(&self, caller: &str) -> bool {
        if self.bus.unique_name().as_deref() == Some(caller) {
            return true;
        }
        let result = bus::call_with_timeout(
            &self.bus,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetConnectionUnixProcessID",
            Some(&(caller,).to_variant()),
            2000,
        )
        .await;
        let Some((pid,)) = result.ok().and_then(|v| v.get::<(u32,)>()) else {
            return false;
        };
        fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|p| {
            p == Path::new("/usr/bin/uflinux-settings")
                || p == Path::new("/usr/bin/uflinux-desktop")
        })
    }
    pub(super) async fn haptic_request(
        self: &Rc<Self>,
        caller: &str,
        request: &Op,
    ) -> Result<serde_json::Value> {
        if !matches!(request, Op::Stop { .. })
            && (!self.haptic_caller(caller).await
                || self.lock_marker.exists()
                || std::env::var("UFLINUX_RDS_SESSION").as_deref() == Ok("1"))
        {
            return Err(crate::mark("Open Settings in an unlocked local session").into());
        }
        if matches!(request, Op::Inputs {}) {
            return Ok(self
                .haptics
                .borrow()
                .as_ref()
                .map(|w| serde_json::json!(w.samples))
                .unwrap_or_else(|| serde_json::json!({})));
        }
        if let Op::Bluetooth { path, name } = request
            && !self
                .view
                .borrow()
                .bluetooth
                .devices
                .iter()
                .any(|d| d.path == *path && d.name == *name)
        {
            return Err(crate::mark("Bluetooth device is no longer available").into());
        }
        if self.haptics.borrow().is_none() {
            if !matches!(request, Op::Scan { .. } | Op::Bluetooth { .. }) {
                return Err(crate::mark("No haptic device connected").into());
            }
            self.haptics.replace(Some(self.start_haptics()?));
        }
        let busy = self
            .haptics
            .borrow()
            .as_ref()
            .is_none_or(|w| w.tx.try_send(request.clone()).is_err());
        if busy {
            self.end_haptics();
            return Err(crate::mark("Haptics service busy").into());
        }
        Ok(serde_json::json!({"ok":true}))
    }
}
