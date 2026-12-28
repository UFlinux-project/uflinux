//! Run blocking requests only on the existing dedicated display/taskbar workers.
//! A private context multiplexes D-Bus signals and the command pipe without polling.
use gio::glib;
use settings_core::Result;
use std::{
    io::Read,
    os::{fd::AsRawFd, unix::net::UnixStream},
};

pub fn active() -> bool {
    std::env::var("UFLINUX_COMPOSITOR").as_deref() == Ok("mutter")
}

pub struct Service {
    bus: gio::DBusConnection,
    interface: &'static str,
    path: &'static str,
}
impl Service {
    pub fn call(&self, method: &str, params: Option<&glib::Variant>) -> Result<glib::Variant> {
        self.call_within(method, params, 2000)
    }

    /// Ask the compositor something that is answered only once it has done the work.
    /// A reconfiguration is replied to after every surface of the new layout exists,
    /// which a compositor that renders in software takes seconds for, and an emulator
    /// or a panel that needs to re-sync is on top of that. The short timeout of `call`
    /// is right where the point of the question is to notice a compositor that is not
    /// answering, and wrong where the compositor is known to be busy.
    pub fn call_within(
        &self,
        method: &str,
        params: Option<&glib::Variant>,
        timeout_ms: i32,
    ) -> Result<glib::Variant> {
        self.bus
            .call_sync(
                Some(self.interface),
                self.path,
                self.interface,
                method,
                params,
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                timeout_ms,
                gio::Cancellable::NONE,
            )
            .map_err(|e| e.to_string())
    }
}

pub fn watch(
    mut reader: UnixStream,
    interface: &'static str,
    path: &'static str,
    signal: &str,
    mut process: impl FnMut(&Service, bool) -> Result<bool>,
) -> Result<()> {
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
                .map_err(|e| e.to_string())?;
            let dirty = std::rc::Rc::new(std::cell::Cell::new(true));
            let flag = dirty.clone();
            let _subscription = bus.subscribe_to_signal(
                Some(interface),
                Some(interface),
                Some(signal),
                Some(path),
                None,
                gio::DBusSignalFlags::NONE,
                move |_| flag.set(true),
            );
            let service = Service {
                bus,
                interface,
                path,
            };
            let wake = glib_unix::fd_source_new(
                reader.as_raw_fd(),
                glib::IOCondition::IN | glib::IOCondition::HUP,
                None,
                glib::Priority::DEFAULT,
                |_, _| glib::ControlFlow::Continue,
            );
            wake.attach(Some(&context));
            loop {
                let mut buf = [0; 256];
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => {
                        return Err(e.to_string());
                    }
                    _ => {}
                }
                if !process(&service, dirty.replace(false))? {
                    break;
                }
                context.iteration(true);
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?
}

/// Move freshly spawned applications before their first frame when GIO supplies a PID.
/// D-Bus activation can omit the PID, in which case the compositor handles first focus.
pub fn track_launch(context: &impl gio::prelude::IsA<gio::AppLaunchContext>) {
    use gio::prelude::AppLaunchContextExt;
    use std::{fs, path::Path};

    if !active() {
        return;
    }
    context.connect_launched(|_, _, data| {
        let Ok(Some(pid)) = glib::VariantDict::new(Some(data)).lookup::<i32>("pid") else {
            return;
        };
        if pid <= 1 {
            return;
        }
        let Ok(groups) = fs::read_to_string("/proc/self/cgroup") else {
            return;
        };
        let Some(base) = groups.lines().find(|line| line.starts_with("0::/uflinux-")) else {
            return;
        };
        let Some(session) = base[4..].strip_suffix("/base").filter(|s| !s.contains('/')) else {
            return;
        };
        let Ok(child) = fs::read_to_string(format!("/proc/{pid}/cgroup")) else {
            return;
        };
        if !child.lines().any(|line| line == base) {
            return;
        }
        let app = Path::new("/sys/fs/cgroup")
            .join(session)
            .join(format!("apps/app-{pid}"));
        if fs::create_dir(&app).is_ok()
            && fs::write(app.join("cgroup.procs"), pid.to_string()).is_err()
        {
            let _ = fs::remove_dir(app);
        }
    });
}
