use crate::{Result, SESSION_NAME, SESSION_PATH};
use glib::variant::ToVariant;
use std::collections::HashMap;

pub const SESSION_XML: &str = r#"<node><interface name="org.uflinux.Settings1">
<method name="GetState"><arg type="s" direction="out"/></method>
<method name="Execute"><arg type="s" direction="in"/><arg type="s" direction="out"/></method>
<signal name="Changed"><arg type="s"/></signal>
</interface></node>"#;
pub const SYSTEM_XML: &str = r#"<node><interface name="org.uflinux.Settings.System1">
<method name="Execute"><arg type="s" direction="in"/><arg type="s" direction="out"/></method>
</interface></node>"#;

/// Default per-call timeout. Every verb in the helper finishes in a few seconds,
/// so a call that takes longer than this is stuck rather than busy.
const TIMEOUT: i32 = 120_000;
/// Timeout for a call that can drive a package transaction. Installing the
/// NVIDIA driver downloads and unpacks a whole kernel plus the driver, and the
/// helper allows 600 s for it, so both bus legs crossing that call get a budget
/// above the helper's own, letting the helper report its own failure instead of
/// the bus reporting a timeout.
pub const LONG_TIMEOUT: i32 = 660_000;

/// The bus budget one action needs. Only the NVIDIA verbs run a package
/// transaction; every other action must keep the short timeout, which is what
/// turns a stuck helper into a visible error.
pub fn timeout_for(action: &crate::Action) -> i32 {
    match action {
        crate::Action::NvidiaSystem { operation } => {
            timeout_for_system(&crate::SystemAction::Nvidia {
                nvidia: operation.clone(),
            })
        }
        _ => TIMEOUT,
    }
}

/// The same budget for the daemon-to-helper leg, which carries the bare
/// `SystemAction` rather than the session-level `Action`.
pub fn timeout_for_system(operation: &crate::SystemAction) -> i32 {
    match operation {
        crate::SystemAction::Nvidia {
            nvidia: crate::NvidiaSystemAction::Install {} | crate::NvidiaSystemAction::Remove {},
        } => LONG_TIMEOUT,
        _ => TIMEOUT,
    }
}

pub async fn call(
    connection: &gio::DBusConnection,
    name: &str,
    path: &str,
    interface: &str,
    method: &str,
    parameters: Option<&glib::Variant>,
) -> Result<glib::Variant> {
    call_with_timeout(
        connection, name, path, interface, method, parameters, TIMEOUT,
    )
    .await
}

pub async fn call_with_timeout(
    connection: &gio::DBusConnection,
    name: &str,
    path: &str,
    interface: &str,
    method: &str,
    parameters: Option<&glib::Variant>,
    timeout: i32,
) -> Result<glib::Variant> {
    connection
        .call_future(
            Some(name),
            path,
            interface,
            method,
            parameters,
            None,
            gio::DBusCallFlags::NONE,
            timeout,
        )
        .await
        .map_err(|e| e.message().to_string())
}
/// Take over the session bus of whoever asked for privilege.
///
/// Every verb of the helper reaches the desktop's daemon over the *session* bus,
/// and the one invocation that lacks its address is the one a user types into a
/// terminal with `doas`: the privilege tool keeps the caller's bus out of root's
/// environment, and libdbus, finding neither an address nor an X display to ask,
/// gives up with `Cannot autolaunch D-Bus without X11`. Both privilege tools
/// leave a record of the invoking user, and that user's runtime directory holds
/// the bus of the very session that is asking, so the address is rebuilt from it.
pub fn adopt_caller_bus() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|value| !value.is_empty()) {
        return;
    }
    let invoker = ["DOAS_USER", "SUDO_USER"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty());
    let Some(invoker) = invoker else { return };
    let Ok(name) = std::ffi::CString::new(invoker) else { return };
    // Safety: nothing else has started a thread at this point in the helper, so
    // the static passwd entry cannot be overwritten under the caller.
    let uid = unsafe {
        let entry = libc::getpwnam(name.as_ptr());
        if entry.is_null() {
            return;
        }
        (*entry).pw_uid
    };
    let socket = std::path::Path::new("/run/user").join(uid.to_string()).join("bus");
    if socket.exists() {
        // Safety: still single-threaded, as above.
        unsafe {
            std::env::set_var(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", socket.display()),
            );
        }
    }
}

pub async fn session(method: &str, request: Option<&str>) -> Result<String> {
    session_with_timeout(method, request, TIMEOUT).await
}
pub async fn session_with_timeout(
    method: &str,
    request: Option<&str>,
    timeout: i32,
) -> Result<String> {
    let bus = gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(|e| e.to_string())?;
    let args = request.map(|s| (s,).to_variant());
    let reply = call_with_timeout(
        &bus,
        SESSION_NAME,
        SESSION_PATH,
        SESSION_NAME,
        method,
        args.as_ref(),
        timeout,
    )
    .await?;
    reply
        .get::<(String,)>()
        .map(|v| v.0)
        .ok_or_else(|| "Invalid Settings reply".into())
}
pub async fn execute(action: &crate::Action) -> Result<serde_json::Value> {
    let raw = serde_json::to_string(action).map_err(|e| e.to_string())?;
    let result = session_with_timeout("Execute", Some(&raw), timeout_for(action)).await?;
    serde_json::from_str(&result).map_err(|e| e.to_string())
}
pub type Properties = HashMap<String, glib::Variant>;
pub fn properties(v: &glib::Variant) -> Properties {
    v.get().unwrap_or_default()
}
pub fn text(p: &Properties, key: &str) -> String {
    p.get(key).and_then(|v| v.get()).unwrap_or_default()
}
pub fn boolean(p: &Properties, key: &str) -> bool {
    p.get(key).and_then(|v| v.get()).unwrap_or(false)
}
pub fn strings(p: &Properties, key: &str) -> Vec<String> {
    p.get(key).and_then(|v| v.get()).unwrap_or_default()
}
pub fn dict(p: &Properties, key: &str) -> Properties {
    p.get(key).map(properties).unwrap_or_default()
}
pub fn text_dict(p: &Properties, key: &str) -> std::collections::BTreeMap<String, String> {
    dict(p, key)
        .into_iter()
        .filter_map(|(k, v)| {
            v.get::<String>()
                .or_else(|| v.get::<u8>().map(|n| n.to_string()))
                .map(|s| (k, s))
        })
        .collect()
}
pub fn request_name(connection: &gio::DBusConnection, name: &str) -> Result<()> {
    let v = connection
        .call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            Some(&(name, 4u32).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
        )
        .map_err(|e| e.to_string())?;
    if v.get::<(u32,)>() != Some((1,)) {
        return Err("Settings service is already running".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, NvidiaSystemAction, SystemAction};

    #[test]
    fn only_a_package_transaction_gets_the_long_timeout() {
        for operation in [
            NvidiaSystemAction::Install {},
            NvidiaSystemAction::Remove {},
        ] {
            assert_eq!(
                timeout_for(&Action::NvidiaSystem {
                    operation: operation.clone()
                }),
                LONG_TIMEOUT
            );
            assert_eq!(
                timeout_for_system(&SystemAction::Nvidia { nvidia: operation }),
                LONG_TIMEOUT
            );
        }
        // A status read must not inherit the install budget: it is what tells the
        // user that the helper is wedged.
        assert_eq!(
            timeout_for(&Action::NvidiaSystem {
                operation: NvidiaSystemAction::Status {}
            }),
            TIMEOUT
        );
        assert_eq!(
            timeout_for_system(&SystemAction::Nvidia {
                nvidia: NvidiaSystemAction::Status {}
            }),
            TIMEOUT
        );
        assert_eq!(timeout_for(&Action::Refresh {}), TIMEOUT);
        assert_eq!(
            timeout_for_system(&SystemAction::SetTime { utc_seconds: 0 }),
            TIMEOUT
        );
    }

    #[test]
    fn the_long_timeout_outlives_the_helper_it_calls() {
        // `uflinux-nvidia` install allows 600 s inside the helper, so the bus
        // budget has to be larger or the UI reports a timeout instead of the
        // helper's own answer.
        assert!(LONG_TIMEOUT > 600_000);
    }
}
