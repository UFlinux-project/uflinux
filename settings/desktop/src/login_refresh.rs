use std::{cell::Cell, ffi::OsStr, path::Path, rc::Rc, time::Duration};

const HELPER: &str = "/usr/libexec/uflinux-software-refresh";

#[derive(Default)]
pub struct Refresh {
    painted: Cell<bool>,
    online: Cell<bool>,
    queued: Cell<bool>,
    attempts: Cell<u8>,
    deadline: Cell<Option<std::time::Instant>>,
}

impl Refresh {
    pub fn painted(self: &Rc<Self>) {
        if !self.painted.replace(true) {
            let _ = std::fs::write("/run/uflinux-first-frame", b"desktop");
            let _ = std::fs::write(
                glib::user_runtime_dir().join("uflinux-panel-painted"),
                b"ready",
            );
        }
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
        if Path::new("/run/uflinux-live").exists()
            || !self.painted.get()
            || !self.online.get()
            || self.attempts.get() >= 2
            || self.queued.replace(true)
        {
            return;
        }
        self.after(Duration::from_secs(10));
    }

    fn after(self: &Rc<Self>, delay: Duration) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(delay, move || {
            glib::spawn_future_local(async move {
                let Some(refresh) = weak.upgrade() else {
                    return;
                };
                if !refresh.online.get() || Path::new("/run/uflinux-live").exists() {
                    refresh.queued.set(false);
                    return;
                }
                let now = std::time::Instant::now();
                let deadline = refresh
                    .deadline
                    .get()
                    .unwrap_or(now + Duration::from_secs(120));
                refresh.deadline.set(Some(deadline));
                let busy = now < deadline
                    && (settings_core::memory::pressure() || crate::start_search::indexing().await);
                if !refresh.online.get() || Path::new("/run/uflinux-live").exists() {
                    refresh.queued.set(false);
                    return;
                }
                if let Some(wait) = defer(std::time::Instant::now(), deadline, busy) {
                    refresh.after(wait);
                    return;
                }
                refresh.queued.set(false);
                refresh.run();
            });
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
        let argv = [HELPER, "refresh", "--login"].map(OsStr::new);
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

fn defer(now: std::time::Instant, deadline: std::time::Instant, busy: bool) -> Option<Duration> {
    (busy && now < deadline).then(|| (deadline - now).min(Duration::from_secs(15)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pressure_deferrals_share_a_finite_deadline() {
        let now = std::time::Instant::now();
        let end = now + Duration::from_secs(120);
        assert_eq!(defer(now, end, false), None);
        assert_eq!(defer(now, end, true), Some(Duration::from_secs(15)));
        assert_eq!(
            defer(end - Duration::from_secs(2), end, true),
            Some(Duration::from_secs(2))
        );
        assert_eq!(defer(end, end, true), None);
    }
}
