//! Explicit activation only. Opening a menu or reading preferences never starts AI.
use crate::{SESSION_NAME, SESSION_PATH, ai::*};
use glib::variant::ToVariant;
use std::time::Duration;

pub fn open(chat: bool) {
    let config = Config::load();
    if !config.enabled {
        return;
    }
    let args: &[&str] = if chat && config.active().is_some() {
        &["uflinux-settings", "--ai-chat"]
    } else {
        &["uflinux-settings", "--page", "ai"]
    };
    let args: Vec<_> = args.iter().map(std::ffi::OsStr::new).collect();
    let _ = gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE);
}
pub async fn bus() -> Result<gio::DBusConnection, String> {
    gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(|e| e.to_string())
}
async fn owned(bus: &gio::DBusConnection) -> bool {
    bus.call_future(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&(BUS,).to_variant()),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        1000,
    )
    .await
    .ok()
    .and_then(|v| v.get::<(bool,)>())
    .is_some_and(|v| v.0)
}
pub async fn notify() {
    if let Ok(b) = bus().await {
        let _ = b
            .call_future(
                Some(SESSION_NAME),
                SESSION_PATH,
                SESSION_NAME,
                "ReloadAI",
                None,
                None,
                gio::DBusCallFlags::NONE,
                3000,
            )
            .await;
    }
}
pub async fn call(body: serde_json::Value) -> Result<String, String> {
    let b = bus().await?;
    if !owned(&b).await {
        if Config::load().active().is_none()
            || matches!(
                body["method"].as_str(),
                Some("cancel" | "resolve" | "shutdown")
            )
        {
            return Err("AI is offline".into());
        }
        let _child =
            gio::Subprocess::newv(&[std::ffi::OsStr::new(SERVICE)], gio::SubprocessFlags::NONE)
                .map_err(|e| e.to_string())?;
        for _ in 0..100 {
            glib::timeout_future(Duration::from_millis(60)).await;
            if owned(&b).await {
                break;
            }
        }
    }
    b.call_future(
        Some(BUS),
        PATH,
        BUS,
        "Request",
        Some(&(body.to_string(),).to_variant()),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        600000,
    )
    .await
    .map_err(|mut e| {
        gio::DBusError::strip_remote_error(&mut e);
        e.to_string()
    })?
    .get::<(String,)>()
    .map(|r| r.0)
    .ok_or("Invalid AI response".into())
}
pub fn watch(f: impl Fn(State) + 'static) -> Option<gio::SignalSubscription> {
    let b = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    Some(b.subscribe_to_signal(
        Some(SESSION_NAME),
        Some(SESSION_NAME),
        Some("AIChanged"),
        Some(SESSION_PATH),
        None,
        gio::DBusSignalFlags::NONE,
        move |_| f(Config::load().state()),
    ))
}
