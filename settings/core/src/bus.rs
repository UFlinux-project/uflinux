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
/// gives up with `Cannot autolaunch D-Bus without X11`. The address cannot be
/// guessed from the caller's user id either, because a session bus is not always
/// a socket in its runtime directory: the live session starts its own with
/// `dbus-run-session`, whose address is an abstract socket under `/tmp`. What
/// does carry it is the environment of the privilege tool itself, since that
/// process was started by the caller's own shell, so the address is read out of
/// the ancestors of this process, nearest one first.
pub fn adopt_caller_bus() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|value| !value.is_empty()) {
        return;
    }
    let address = nearest_caller_bus().or_else(invoke_user_bus);
    if let Some(address) = address {
        // Safety: still single-threaded, as `run` calls this before any bus work.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", address) };
    }
}

/// Walks the parent processes for the bus address the caller's shell had. A
/// privilege tool resets the environment of *its* child but cannot change the
/// environment visible in its own `/proc/<pid>/environ`, so the tool itself is
/// where the address is still readable. A few levels are walked because the
/// caller may have nested a login shell or a second privilege tool.
fn nearest_caller_bus() -> Option<String> {
    let mut pid = parent_process_id();
    for _ in 0..8 {
        let current = pid?;
        if let Ok(environ) = std::fs::read(format!("/proc/{current}/environ")) {
            if let Some(address) = bus_address_in(&environ) {
                return Some(address);
            }
        }
        pid = parent_of(&current);
    }
    None
}

fn bus_address_in(environ: &[u8]) -> Option<String> {
    const KEY: &str = "DBUS_SESSION_BUS_ADDRESS=";
    environ
        .split(|byte| *byte == 0)
        .filter_map(|entry| std::str::from_utf8(entry).ok())
        .filter_map(|entry| entry.strip_prefix(KEY))
        .find(|value| usable_bus_address(value))
        .map(|value| value.to_string())
}

/// A path-named socket has to be there; an abstract one leaves nothing to stat,
/// and the kernel answers for it. An address is a comma separated list of
/// settings, so only its first element names the socket.
fn usable_bus_address(value: &str) -> bool {
    match value.split(',').next().and_then(|key| key.strip_prefix("unix:path=")) {
        Some(path) => std::path::Path::new(path).exists(),
        None => value.contains(':'),
    }
}

fn parent_process_id() -> Option<u32> {
    parent_of(&std::process::id())
}

/// The parent from `/proc/<pid>/stat`, whose second field is the process name in
/// parentheses and may itself hold spaces, so the fields wanted are counted from
/// the closing parenthesis.
fn parent_of(pid: &u32) -> Option<u32> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let text = String::from_utf8_lossy(&stat);
    let fields = text.rsplit_once(')')?.1;
    fields
        .split_whitespace()
        .nth(1)
        .and_then(|field| field.parse().ok())
}

/// The last resort: the bus in the runtime directory of whoever invoked us, which
/// is where a seat manager that owns the login leaves it.
fn invoke_user_bus() -> Option<String> {
    let invoker = ["DOAS_USER", "SUDO_USER"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())?;
    let Ok(name) = std::ffi::CString::new(invoker) else { return None };
    // Safety: nothing else has started a thread at this point in the helper, so
    // the static passwd entry cannot be overwritten under the caller.
    let uid = unsafe {
        let entry = libc::getpwnam(name.as_ptr());
        if entry.is_null() {
            return None;
        }
        (*entry).pw_uid
    };
    let socket = std::path::Path::new("/run/user").join(uid.to_string()).join("bus");
    if socket.exists() {
        Some(format!("unix:path={}", socket.display()))
    } else {
        None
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
    fn the_bus_address_is_read_out_of_a_privilege_tools_environ() {
        // The live session's bus comes from `dbus-run-session`, so it is an
        // abstract socket with no hint of the user who owns it.
        let environ = b"PATH=/bin\0DBUS_SESSION_BUS_ADDRESS=unix:abstract=/tmp/dbus-Qq,guid=1\0HOME=/home/live\0";
        assert_eq!(
            bus_address_in(environ).as_deref(),
            Some("unix:abstract=/tmp/dbus-Qq,guid=1")
        );
        assert_eq!(bus_address_in(b"PATH=/bin\0"), None);
        assert_eq!(bus_address_in(b"DBUS_SESSION_BUS_ADDRESS=\0"), None);
    }

    #[test]
    fn a_bus_socket_that_is_gone_is_not_an_address() {
        assert!(usable_bus_address("unix:abstract=/tmp/dbus-Qq"));
        assert!(usable_bus_address(&format!(
            "unix:path={}/Cargo.toml",
            env!("CARGO_MANIFEST_DIR")
        )));
        assert!(usable_bus_address(&format!(
            "unix:path={}/Cargo.toml,guid=1",
            env!("CARGO_MANIFEST_DIR")
        )));
        assert!(!usable_bus_address("unix:path=/run/user/1000/absent"));
        assert!(!usable_bus_address("nonsense"));
    }

    #[test]
    fn the_parent_of_a_process_is_read_past_its_name() {
        // A comm field with a space must not shift the parent id, which is the
        // second field after the closing parenthesis.
        let stat = b"42 (doas:2) S 1 42 42 0 -1 4194304";
        let text = String::from_utf8_lossy(stat);
        let fields = text.rsplit_once(')').unwrap().1;
        assert_eq!(
            fields
                .split_whitespace()
                .nth(1)
                .and_then(|field| field.parse::<u32>().ok()),
            Some(1)
        );
        assert!(parent_process_id().is_some());
    }

    #[test]
    fn the_long_timeout_outlives_the_helper_it_calls() {
        // `uflinux-nvidia` install allows 600 s inside the helper, so the bus
        // budget has to be larger or the UI reports a timeout instead of the
        // helper's own answer.
        assert!(LONG_TIMEOUT > 600_000);
    }
}
