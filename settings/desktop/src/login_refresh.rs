use std::{cell::Cell, ffi::OsStr, path::Path, rc::Rc, time::Duration};

const HELPER: &str = "/usr/libexec/uflinux-software-refresh";

#[derive(Default)]
pub struct Refresh {
    painted: Cell<bool>,
    online: Cell<bool>,
    queued: Cell<bool>,
    attempts: Cell<u8>,
}

impl Refresh {
    pub fn painted(self: &Rc<Self>) {
        self.painted.set(true);
        self.schedule();
    }

    pub fn network(self: &Rc<Self>, network: &settings_core::Network) {
        self.online.set(
            network.available
                && !network.offline
                && matches!(network.state.as_str(), "ready" | "online"),
        );
        self.schedule();
    }

    fn schedule(self: &Rc<Self>) {
        if !self.painted.get()
            || !self.online.get()
            || self.attempts.get() >= 2
            || self.queued.replace(true)
        {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(refresh) = weak.upgrade() {
                refresh.queued.set(false);
                if refresh.online.get() {
                    refresh.run();
                }
            }
        });
    }

    fn run(self: &Rc<Self>) {
        if !Path::new(HELPER).is_file() {
            self.attempts.set(2);
            return;
        }
        self.attempts.set(self.attempts.get() + 1);
        self.queued.set(true);
        let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDERR_MERGE);
        launcher.set_stdout_file_path(Some(
            glib::user_runtime_dir().join("uflinux-software-refresh.log"),
        ));
        let argv = ["nice", "-n", "10", HELPER, "refresh", "--login"].map(OsStr::new);
        match launcher.spawn(&argv) {
            Ok(child) => {
                let weak = Rc::downgrade(self);
                child.wait_check_async(gio::Cancellable::NONE, move |result| {
                    let Some(refresh) = weak.upgrade() else {
                        return;
                    };
                    if result.is_ok() || refresh.attempts.get() >= 2 {
                        refresh.attempts.set(2);
                        refresh.queued.set(false);
                        return;
                    }
                    let weak = Rc::downgrade(&refresh);
                    glib::timeout_add_local_once(Duration::from_secs(15), move || {
                        if let Some(refresh) = weak.upgrade() {
                            refresh.queued.set(false);
                            refresh.schedule();
                        }
                    });
                });
            }
            Err(error) => {
                eprintln!("uflinux software refresh: {error}");
                self.queued.set(false);
                self.attempts.set(2);
            }
        }
    }
}
