//! The latest unsaved grid belongs to the desktop, even between Overview windows.
use super::Library;
use gio::prelude::*;
use settings_core::files;
use std::{
    cell::{Cell, RefCell},
    io::ErrorKind,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

fn path() -> PathBuf {
    files::config_dir().join("applications.json")
}

pub(super) fn load() -> Result<Library, String> {
    read(&path())
}

fn read(path: &Path) -> Result<Library, String> {
    match std::fs::read(path) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Library::default()),
        Err(e) => Err(e.to_string()),
    }
}

fn write(path: &Path, previous: &Library, grid: &Library) -> Result<(), String> {
    let data = serde_json::to_vec_pretty(grid).map_err(|e| e.to_string())?;
    files::atomic_checked(path, &data, 0o600, || {
        let current = read(path)?;
        if current == *previous || current == *grid {
            Ok(())
        } else {
            Err(crate::tr("The application layout changed on disk"))
        }
    })
}

#[derive(Default)]
pub(crate) struct GridStore {
    pending: RefCell<Option<Arc<Library>>>,
    saving: Cell<bool>,
    original: RefCell<Arc<Library>>,
    cached: RefCell<Option<Library>>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    version: Cell<u64>,
}

impl GridStore {
    pub(crate) fn invalidate(&self) {
        self.version.set(self.version.get().wrapping_add(1));
        self.cached.take();
    }

    pub(crate) fn has_cache(&self) -> bool {
        self.monitor.borrow().is_some() || !self.original.borrow().0.is_empty()
    }

    pub(crate) fn trim(&self) {
        if self.pending.borrow().is_none() {
            self.original.take();
        }
        self.invalidate();
        self.monitor.take();
    }

    pub(super) fn watch(self: &Rc<Self>) -> u64 {
        if self.monitor.borrow().is_none()
            && let Ok(monitor) = gio::File::for_path(path())
                .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        {
            let weak = Rc::downgrade(self);
            monitor.connect_changed(move |_, _, _, _| {
                if let Some(store) = weak.upgrade() {
                    store.invalidate();
                }
            });
            self.monitor.replace(Some(monitor));
        }
        self.version.get()
    }

    pub(super) fn current(&self, version: u64) -> bool {
        self.version.get() == version
    }

    pub(super) fn loaded(&self, list: &Library) {
        self.original.replace(Arc::new(list.clone()));
    }

    pub(super) fn remember(&self, list: &Library, version: u64) {
        if self.monitor.borrow().is_some()
            && self.version.get() == version
            && !settings_core::memory::pressure()
        {
            self.cached.replace(Some(list.clone()));
        }
    }

    pub(super) fn cached(&self) -> Option<Library> {
        self.cached.borrow().clone()
    }

    pub(super) fn pending(&self) -> Option<Library> {
        self.pending.borrow().as_deref().cloned()
    }

    pub(super) fn save(self: &Rc<Self>, grid: &Library, app: &super::App) {
        self.invalidate();
        self.pending.replace(Some(Arc::new(grid.clone())));
        self.retry(app);
    }

    pub(super) fn retry(self: &Rc<Self>, app: &super::App) {
        if self.pending.borrow().is_none() || self.saving.replace(true) {
            return;
        }
        let store = self.clone();
        let notices = Rc::downgrade(&app.notifications);
        glib::spawn_future_local(async move {
            let result = store.write_pending(path()).await;
            store.saving.set(false);
            if let Err(e) = result
                && let Some(center) = notices.upgrade()
            {
                center.report(&crate::tr("Could not save application layout"), &e);
            }
        });
    }

    async fn write_pending(&self, path: PathBuf) -> Result<(), String> {
        // Only one write may be in flight. If a newer edit arrived during fsync,
        // skip intermediate revisions and persist the most recent snapshot next.
        loop {
            let Some(grid) = self.pending.borrow().clone() else {
                return Ok(());
            };
            let snapshot = grid.clone();
            let dest = path.clone();
            let original = self.original.borrow().clone();
            let result = gio::spawn_blocking(move || write(&dest, &original, &snapshot))
                .await
                .map_err(|_| crate::tr("Application layout writer stopped"))?;
            if result.is_ok() {
                self.original.replace(grid.clone());
            }
            if self
                .pending
                .borrow()
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(p, &grid))
            {
                result?;
                self.pending.take();
                return Ok(());
            }
        }
    }

    pub(crate) fn finish(&self) {
        if self.pending.borrow().is_none() && !self.saving.get() {
            return;
        }
        // One deadline covers both the in-flight fsync and the retry.
        let result = glib::MainContext::default().block_on(glib::future_with_timeout(
            Duration::from_secs(2),
            async {
                while self.saving.get() {
                    glib::timeout_future(Duration::from_millis(10)).await;
                }
                self.write_pending(path()).await
            },
        ));
        match result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => eprintln!("uflinux-desktop: applications.json: {e}"),
            Err(_) => eprintln!("uflinux-desktop: applications.json: shutdown save timed out"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Slot;
    use super::*;
    #[test]
    fn failed_grid_save_retries_and_persists_latest_edit() {
        let dir = std::env::temp_dir().join(format!("uf-grid-{}", glib::uuid_string_random()));
        let path = dir.join("applications.json");
        std::fs::write(&dir, b"blocked").unwrap();
        let store = GridStore::default();
        let grid = |id: &str| Library(vec![Slot::App(id.into())]);
        let context = glib::MainContext::new();
        store.pending.replace(Some(Arc::new(grid("one"))));
        assert!(context.block_on(store.write_pending(path.clone())).is_err());
        assert_eq!(store.pending(), Some(grid("one")));
        std::fs::remove_file(&dir).unwrap();
        context.block_on(async {
            let save = store.write_pending(path.clone());
            let edit = async {
                store.pending.replace(Some(Arc::new(grid("two"))));
                store.pending.replace(Some(Arc::new(grid("three"))));
            };
            let (result, _) = futures_util::join!(save, edit);
            result.unwrap();
        });
        assert_eq!(files::read_json::<Library>(&path), grid("three"));
        assert!(store.pending().is_none());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn concurrent_and_malformed_edits_are_preserved() {
        let dir = std::env::temp_dir().join(format!("uf-grid-{}", glib::uuid_string_random()));
        let path = dir.join("applications.json");
        std::fs::create_dir(&dir).unwrap();
        let other = Library(vec![Slot::App("external".into())]);
        let local = Library(vec![Slot::App("local".into())]);
        files::save_json(&path, &other, 0o600).unwrap();
        assert!(write(&path, &Library::default(), &local).is_err());
        assert_eq!(read(&path).unwrap(), other);
        std::fs::write(&path, b"[").unwrap();
        assert!(write(&path, &other, &local).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"[");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
