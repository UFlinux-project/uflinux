//! All file operations run in one worker. Never follow links out of app-writable
//! Flatpak directories. Each personal stylesheet keeps its original contents.
use super::*;
use std::io::Read;
use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};
use theme::{ACCENTS, Choice, Preferences};

const BEGIN: &str = "/* UFlinux palette v1 */\n";
const END: &str = "/* End UFlinux palette */\n";

fn sheet(dir: &Path, file: &str, css: &str) -> Result<()> {
    if css.is_empty() && !dir.exists() {
        return Ok(());
    }
    let path = dir.join(file);
    let mut original = String::new();
    let mut mode = 0o600;
    match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&path)
    {
        Ok(f) => {
            use std::os::unix::fs::PermissionsExt;
            let info = f.metadata().map_err(|e| e.to_string())?;
            if !info.is_file() || info.len() > 1024 * 1024 {
                return Err(format!("Unsupported stylesheet {}", path.display()));
            }
            mode = info.permissions().mode() & 0o777;
            f.take(1024 * 1024 + 1)
                .read_to_string(&mut original)
                .map_err(|e| e.to_string())?;
            if original.len() > 1024 * 1024 {
                return Err("Stylesheet too large".into());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    let rest = if let Some(body) = original.strip_prefix(BEGIN) {
        body.split_once(END)
            .ok_or("Incomplete UFlinux stylesheet")?
            .1
    } else {
        &original
    };
    let next = if css.is_empty() {
        rest.to_owned()
    } else {
        format!("{BEGIN}{css}{END}{rest}")
    };
    if next == original {
        return Ok(());
    }
    if next.is_empty() {
        fs::remove_file(path).map_err(|e| e.to_string())
    } else {
        files::atomic(&path, next.as_bytes(), mode)
    }
}

// Pin each directory while opening its child. A sandbox can replace any
// component below its home between an existence check and the write.
fn app_sheet(home: &Path, id: &str, gtk: &str, css: &str) -> Result<()> {
    if !theme::valid_app(id) {
        return Err("Invalid application ID".into());
    }
    let mut folder = fs::File::open(home).map_err(|e| e.to_string())?;
    for part in [".var", "app", id, "config", gtk] {
        let path = PathBuf::from(format!("/proc/self/fd/{}/{part}", folder.as_raw_fd()));
        if !css.is_empty() {
            use std::os::unix::fs::DirBuilderExt;
            if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&path)
                && e.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(e.to_string());
            }
        }
        folder = match fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(path)
        {
            Ok(f) => f,
            Err(e) if css.is_empty() && e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
    }
    sheet(
        Path::new(&format!("/proc/self/fd/{}", folder.as_raw_fd())),
        "gtk.css",
        css,
    )
}
fn sheets(choice: &Choice, dark: bool, glass: bool) -> [(&'static str, String); 2] {
    [
        ("gtk-3.0", choice.gtk_css(dark, false, false)),
        ("gtk-4.0", choice.gtk_css(dark, true, glass)),
    ]
}
fn host(choice: &Choice, dark: bool, glass: bool) -> Result<()> {
    for (gtk, css) in sheets(choice, dark, glass) {
        sheet(&glib::user_config_dir().join(gtk), "gtk.css", &css)?;
    }
    let css = choice.browser_css();
    sheet(
        &files::config_dir(),
        "browser.css",
        &choice.browser_chrome(glass),
    )?;
    let internal = if css.is_empty() {
        String::new()
    } else {
        format!(
            r#"@-moz-document url("about:home"), url("about:newtab"), url("about:privatebrowsing"), url-prefix("about:preferences"), url-prefix("about:addons") {{
{css}
:root {{ --in-content-page-background: var(--gnome-window-background) !important; --in-content-page-color: var(--gnome-window-color) !important; --newtab-background-color: var(--gnome-window-background) !important; --newtab-text-primary-color: var(--gnome-window-color) !important; }}
}}
"#
        )
    };
    sheet(&files::config_dir(), "browser-content.css", &internal)
}

fn sandbox(prefs: &Preferences, dark: bool, glass: bool) -> Result<()> {
    let index = files::config_dir().join("themed-apps.json");
    let previous: Vec<String> = files::read_json(&index);
    let css = sheets(&prefs.choice, dark, glass);
    let targets = if prefs.skip_flatpaks || css.iter().all(|(_, v)| v.is_empty()) {
        vec![]
    } else {
        theme::flatpaks()?
            .into_iter()
            .filter(|id| !prefs.excluded.contains(id))
            .collect::<Vec<_>>()
    };
    let mut pending = targets.clone();
    let mut error = None;
    for id in targets.iter().chain(
        previous
            .iter()
            .filter(|id| targets.binary_search(id).is_err()),
    ) {
        let enabled = targets.binary_search(id).is_ok();
        for (gtk, body) in &css {
            if let Err(e) = app_sheet(&glib::home_dir(), id, gtk, if enabled { body } else { "" }) {
                if !enabled && !pending.contains(id) {
                    pending.push(id.clone())
                }
                error = Some(format!("{id}: {e}"));
            }
        }
    }
    if previous != pending {
        files::save_json(&index, &pending, 0o600)?
    }
    error.map_or(Ok(()), Err)
}

impl App {
    pub(super) fn watch_contrast(self: &Rc<Self>) -> Option<gio::Settings> {
        let schema = gio::SettingsSchemaSource::default()?
            .lookup("org.gnome.desktop.a11y.interface", true)?;
        if !schema.has_key("high-contrast") {
            return None;
        }
        let settings = gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None);
        let weak = Rc::downgrade(self);
        settings.connect_changed(Some("high-contrast"), move |s, key| {
            if let Some(app) = weak.upgrade() {
                app.view.borrow_mut().high_contrast = s.boolean(key);
                app.sync_theme(theme::settings().as_ref());
                app.publish();
            }
        });
        self.view.borrow_mut().high_contrast = settings.boolean("high-contrast");
        Some(settings)
    }

    pub(super) async fn set_theme(self: &Rc<Self>, prefs: Preferences) -> Result<()> {
        prefs.validate()?;
        let _guard = self.theme_lock.lock().await;
        let (old, dark, glass, hc) = {
            let v = self.view.borrow();
            (
                v.theme.choice.effective(v.high_contrast),
                v.appearance.color_scheme != theme::LIGHT,
                v.glass_available,
                v.high_contrast,
            )
        };
        let next = prefs.clone();
        gio::spawn_blocking(move || {
            let result = host(&next.choice.effective(hc), dark, glass).and_then(|_| {
                files::save_json(&files::config_dir().join("theme.json"), &next, 0o600)
            });
            if result.is_err() {
                let _ = host(&old, dark, glass);
            }
            result
        })
        .await
        .map_err(|_| "Theme worker failed")??;
        self.view.borrow_mut().theme = prefs;
        self.sync_theme(theme::settings().as_ref());
        self.publish();
        Ok(())
    }

    pub(super) fn watch_themes(
        self: &Rc<Self>,
        interface: Option<&gio::Settings>,
    ) -> Vec<gio::FileMonitor> {
        if let Some(s) = interface
            && let Some(i) = theme::accent(Some(s))
        {
            let mut view = self.view.borrow_mut();
            if view.theme.choice.stock() && s.user_value("accent-color").is_some() {
                view.theme.choice.accent = i
            }
            drop(view);
            let weak = Rc::downgrade(self);
            s.connect_changed(Some("accent-color"), move |s, _| {
                let Some(app) = weak.upgrade() else { return };
                let mut v = app.view.borrow_mut();
                if let Some(a) = theme::accent(Some(s))
                    && v.theme.choice.stock()
                    && a != v.theme.choice.accent
                {
                    v.theme.choice.accent = a;
                    let prefs = v.theme.clone();
                    drop(v);
                    app.sync_theme(Some(s));
                    app.publish();
                    glib::spawn_future_local(async move {
                        let _guard = app.theme_lock.lock().await;
                        if prefs != app.view.borrow().theme {
                            return;
                        }
                        let _ = gio::spawn_blocking(move || {
                            files::save_json(&files::config_dir().join("theme.json"), &prefs, 0o600)
                        })
                        .await;
                    });
                }
            });
            let _ = s.string("accent-color");
        }
        // libflatpak touches .changed at transaction completion, including
        // refs with no exported launcher. Coalesce bursts into one refresh.
        // GIO cannot watch the first transaction when the marker's parent
        // does not exist yet. Prepare only the user's installation root.
        let local = glib::user_data_dir().join("flatpak");
        if !local.exists() {
            use std::os::unix::fs::DirBuilderExt;
            let _ = fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&local);
        }
        let mut monitors = Vec::new();
        for root in [local, PathBuf::from("/var/lib/flatpak")] {
            if let Ok(m) = gio::File::for_path(root.join(".changed"))
                .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            {
                let weak = Rc::downgrade(self);
                m.set_rate_limit(500);
                m.connect_changed(move |_, _, _, _| {
                    if let Some(app) = weak.upgrade() {
                        app.queue_sheets()
                    }
                });
                monitors.push(m);
            }
        }
        monitors
    }
    pub(super) fn sync_theme(self: &Rc<Self>, interface: Option<&gio::Settings>) {
        let (choice, dark) = {
            let v = self.view.borrow();
            (
                v.theme.choice.clone(),
                v.appearance.color_scheme != theme::LIGHT,
            )
        };
        if let Some(s) = interface {
            if std::env::var_os("GTK_THEME").is_none()
                && s.settings_schema()
                    .is_some_and(|schema| schema.has_key("gtk-theme"))
            {
                let current = s.string("gtk-theme");
                let desired = if dark { "adw-gtk3-dark" } else { "adw-gtk3" };
                if matches!(current.as_str(), "adw-gtk3" | "adw-gtk3-dark") && current != desired {
                    let _ = s.set_string("gtk-theme", desired);
                }
            }
            if let Some(i) = theme::accent(Some(s)) {
                let desired = choice.palette(dark).accent.nearest();
                if i as usize != desired {
                    let _ = s.set_string("accent-color", ACCENTS[desired].0);
                }
            }
        }
        self.compositor_preferences();
        self.queue_sheets();
    }
    fn queue_sheets(self: &Rc<Self>) {
        if self.theme_sync.replace(true) {
            self.theme_dirty.set(true);
            return;
        }
        let app = self.clone();
        glib::spawn_future_local(async move {
            loop {
                let _guard = app.theme_lock.lock().await;
                app.theme_dirty.set(false);
                let (mut prefs, dark, glass, hc) = {
                    let v = app.view.borrow();
                    (
                        v.theme.clone(),
                        v.appearance.color_scheme != theme::LIGHT,
                        v.glass_available,
                        v.high_contrast,
                    )
                };
                prefs.choice = prefs.choice.effective(hc);
                let choice = prefs.choice.clone();
                let result = gio::spawn_blocking(move || host(&choice, dark, glass)).await;
                // Keep slow Flatpak enumeration outside the interactive apply lock.
                // This loop is the only writer of sandbox stylesheets.
                drop(_guard);
                let result = match result {
                    Ok(Ok(())) => gio::spawn_blocking(move || sandbox(&prefs, dark, glass)).await,
                    other => other,
                };
                if let Ok(Err(e)) = result {
                    app.view.borrow_mut().error = Some(e);
                    app.publish();
                }
                if !app.theme_dirty.get() {
                    break;
                }
            }
            app.theme_sync.set(false);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn themes_preserve_user_styles_and_skip_links() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("uf-theme-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let id = "org.test.Theme";
        let apply = |body: &str| app_sheet(&root, id, "gtk-4.0", body);
        apply("first\n").unwrap();
        let sheet = root.join(".var/app/org.test.Theme/config/gtk-4.0/gtk.css");
        let user = "/* my color */\n";
        fs::write(&sheet, user).unwrap();
        apply("first\n").unwrap();
        apply("second\n").unwrap();
        let before = fs::read_to_string(&sheet).unwrap();
        apply("second\n").unwrap();
        assert_eq!(fs::read_to_string(&sheet).unwrap(), before);
        assert!(!before.contains("first"));
        apply("").unwrap();
        assert_eq!(fs::read_to_string(&sheet).unwrap(), user);
        let outside = root.join("other");
        fs::rename(sheet.parent().unwrap(), &outside).unwrap();
        symlink(&outside, sheet.parent().unwrap()).unwrap();
        assert!(apply("third\n").is_err());
        assert_eq!(fs::read_to_string(outside.join("gtk.css")).unwrap(), user);
        fs::remove_dir_all(root).unwrap();
    }
}
