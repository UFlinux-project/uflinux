//! Network actions used by the desktop session service and graphical setup.
use crate::{Action, Result, SystemAction, bus, connman, vpn};
use std::time::Duration;

/// Display label for a ConnMan service state.
pub fn service_state_label(state: &str) -> &'static str {
    match state {
        "online" => crate::mark("Connected"),
        "ready" => crate::mark("Limited connectivity"),
        "association" | "configuration" => crate::mark("Connecting…"),
        "disconnect" => crate::mark("Disconnecting…"),
        "failure" => crate::mark("Connection failed"),
        "idle" => crate::mark("Disconnected"),
        _ => crate::mark("Unknown"),
    }
}

pub async fn execute(
    system: &gio::DBusConnection,
    network: Option<&connman::Client>,
    vpn: Option<&vpn::Client>,
    action: &Action,
) -> Result<serde_json::Value> {
    match action {
        Action::Networking { .. }
        | Action::Wifi { .. }
        | Action::Scan {}
        | Action::Connect { .. }
        | Action::Disconnect { .. }
        | Action::Forget { .. }
        | Action::AutoConnect { .. }
        | Action::ConfigureConnection { .. }
        | Action::AuthReply { .. }
        | Action::AuthCancel { .. } => {
            let network = network.ok_or(crate::mark("ConnMan unavailable"))?;
            let forgotten = if let Action::Forget { service } = &action {
                network
                    .view
                    .borrow()
                    .services
                    .iter()
                    .find(|s| s.path == *service && s.kind == "wifi")
                    .map(|s| s.name.clone())
            } else {
                None
            };
            network.execute(action).await?;
            if let Some(ssid) = forgotten {
                bus::execute_system(system, &SystemAction::ForgetCredentials { ssid }).await?;
            }
        }
        Action::ConnectHidden { ssid, passphrase } => {
            bus::execute_system(
                system,
                &SystemAction::HiddenProfile {
                    ssid: ssid.clone(),
                    passphrase: passphrase.clone(),
                },
            )
            .await?;
            let network = network.ok_or(crate::mark("ConnMan unavailable"))?;
            // iwd's protected Hidden profile adds the SSID to directed scans.
            // The first scan can be passive; it must find the hidden BSS
            // before iwd includes provisioned SSIDs in a directed scan.
            let mut found = None;
            for attempt in 0..80 {
                if attempt % 12 == 0 {
                    if let Err(error) = network.execute(&Action::Scan {}).await {
                        if !["Busy", "InProgress", "in progress"]
                            .iter()
                            .any(|word| error.contains(word))
                        {
                            return Err(error);
                        }
                    }
                }
                network.reload().await?;
                found = network
                    .view
                    .borrow()
                    .services
                    .iter()
                    .find(|s| s.name == *ssid && s.kind == "wifi")
                    .map(|s| s.path.clone());
                if found.is_some() {
                    break;
                }
                glib::timeout_future(Duration::from_millis(250)).await;
            }
            let found=found.ok_or(crate::mark("Hidden network not found. Verify its name, signal and radio state, then scan again."))?;
            network.execute(&Action::Connect { service: found }).await?;
        }
        Action::VpnActivate {}
        | Action::VpnConnect { .. }
        | Action::VpnDisconnect { .. }
        | Action::VpnImport { .. }
        | Action::VpnRemove { .. } => {
            let vpn = vpn.ok_or(crate::mark("VPN is unavailable"))?;
            vpn.execute(action).await?;
        }
        Action::System { operation }
            if matches!(
                operation,
                SystemAction::GetRoutes { .. }
                    | SystemAction::SetRoutes { .. }
                    | SystemAction::Enterprise { .. }
            ) =>
        {
            return bus::execute_system(system, operation).await;
        }
        _ => return Err(crate::mark("Not a networking operation").into()),
    }
    Ok(serde_json::json!({"ok": true}))
}
