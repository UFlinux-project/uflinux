use gio_unix::DesktopAppInfo;
use gtk::prelude::*;
use settings_core::graphics as gpu;
use std::{
    ffi::{OsStr, OsString},
    sync::OnceLock,
};

pub const ADWAITA_PORTAL_ENV: &str = "ADW_DISABLE_PORTAL";
static INHERITED_ADWAITA_PORTAL: OnceLock<Option<OsString>> = OnceLock::new();

pub fn use_local_adwaita_settings() {
    INHERITED_ADWAITA_PORTAL.get_or_init(|| {
        let inherited = std::env::var_os(ADWAITA_PORTAL_ENV);
        // Libadwaita has its own synchronous Settings portal client. The desktop
        // must finish starting before it can answer requests as the backend.
        // SAFETY: Called from main before GTK, GIO, or desktop workers start.
        unsafe { std::env::set_var(ADWAITA_PORTAL_ENV, "1") };
        inherited
    });
}

pub fn inherited_adwaita_portal() -> Option<&'static OsStr> {
    INHERITED_ADWAITA_PORTAL.get().and_then(Option::as_deref)
}

pub fn launch_context(display: &gtk::gdk::Display) -> gtk::gdk::AppLaunchContext {
    let context = display.app_launch_context();
    if let Some(value) = inherited_adwaita_portal() {
        context.setenv(ADWAITA_PORTAL_ENV, value);
    } else {
        context.unsetenv(ADWAITA_PORTAL_ENV);
    }
    context
}

pub fn app_argv(program: &str) -> Vec<&str> {
    if gpu::managed() {
        vec![gpu::LAUNCHER, "app", program]
    } else {
        vec![program]
    }
}

fn preferred_entry(info: &DesktopAppInfo) -> Option<DesktopAppInfo> {
    let key = gpu::entry(&info.filename()?, &info.id()?)?;
    DesktopAppInfo::from_keyfile(&key)
}

pub fn prepare(info: DesktopAppInfo) -> DesktopAppInfo {
    preferred_entry(&info).unwrap_or(info)
}

pub async fn open_uri(uri: &str, context: &gtk::gdk::AppLaunchContext) -> Result<(), glib::Error> {
    if (gpu::managed() || gpu::path().exists())
        && let Ok(handler) = gio::File::for_uri(uri)
            .query_default_handler_future(glib::Priority::DEFAULT)
            .await
        && let Ok(app) = handler.downcast::<DesktopAppInfo>()
        && let Some(preferred) = preferred_entry(&app)
    {
        return preferred.launch_uris_future(&[uri], Some(context)).await;
    }
    gio::AppInfo::launch_default_for_uri_future(uri, Some(context)).await
}
