//! Human-readable status and themed symbolic icon names for the panel.
//!
//! The crate has no catalogue of its own, so the text is built here and translated by whoever draws
//! it: `status_in` and `network_status_in` take that process's translate function, and a sentence
//! that carries a number or a network name is looked up as a template with a `{placeholder}`, then
//! filled. The plain `status` and `network_status` leave the text in the source language, which is
//! what a test or a log wants.
use crate::{Snapshot, power};

/// The panel's network icon and label, translated by `tr`.
pub fn network_status_in(s: &Snapshot, tr: impl Fn(&str) -> String) -> (String, String) {
    let network = &s.network;
    let vpn_up = s
        .vpn
        .tunnels
        .iter()
        .any(|t| ["ready", "online"].contains(&t.state.as_str()));
    let active = network
        .services
        .iter()
        .filter(|s| ["online", "ready"].contains(&s.state.as_str()))
        .min_by_key(|s| if s.kind == "ethernet" { 0 } else { 1 });
    let connecting = network
        .services
        .iter()
        .find(|s| ["association", "configuration"].contains(&s.state.as_str()));
    let (net_icon, net_text) = if !network.available {
        (
            "network-error-symbolic".to_string(),
            tr(crate::mark("Network unavailable")),
        )
    } else if network.offline {
        (
            "network-offline-symbolic".to_string(),
            tr(crate::mark("Networking disabled")),
        )
    } else if let Some(service) = active {
        let icon = if service.kind == "ethernet" {
            "network-wired-symbolic".into()
        } else if service.kind == "wifi" {
            let level = match service.strength {
                0 => "none",
                1..=25 => "weak",
                26..=50 => "ok",
                51..=75 => "good",
                _ => "excellent",
            };
            format!("network-wireless-signal-{level}-symbolic")
        } else {
            "network-transmit-receive-symbolic".into()
        };
        let mut text = if service.display_name().is_empty() {
            service.kind.clone()
        } else {
            service.display_name().to_owned()
        };
        if service.state == "ready" {
            text = tr(crate::mark("{name} · limited connectivity")).replace("{name}", &text);
        }
        if vpn_up {
            text = tr(crate::mark("{name} · VPN")).replace("{name}", &text);
        }
        (icon, text)
    } else if let Some(service) = connecting {
        (
            if service.kind == "ethernet" {
                "network-wired-acquiring-symbolic"
            } else {
                "network-wireless-acquiring-symbolic"
            }
            .into(),
            tr(crate::mark("Connecting to {name}")).replace("{name}", service.display_name()),
        )
    } else if network.wifi_hardware_blocked
        || network.wifi_software_blocked
        || network.technologies.iter().any(|t| t.kind == "wifi")
            && !network
                .technologies
                .iter()
                .any(|t| t.kind == "wifi" && t.powered)
    {
        (
            "network-wireless-disabled-symbolic".into(),
            tr(crate::mark("Wi-Fi disabled")).into(),
        )
    } else {
        (
            "network-offline-symbolic".into(),
            tr(crate::mark("Disconnected")).into(),
        )
    };
    (net_icon, net_text)
}

/// The panel's network icon and label in the source language.
pub fn network_status(s: &Snapshot) -> (String, String) {
    network_status_in(s, |text| text.to_string())
}

/// The panel's network, sound and power icons and labels, translated by `tr`.
pub fn status_in(s: &Snapshot, tr: impl Fn(&str) -> String) -> [(String, String); 3] {
    let (net_icon, net_text) = network_status_in(s, &tr);
    let device = s
        .audio
        .outputs
        .iter()
        .find(|d| d.name == s.audio.default_output);
    let (sound_icon, sound_text) = match device {
        None => (
            "audio-volume-muted-symbolic",
            tr(crate::mark("Audio unavailable")),
        ),
        Some(d) if d.muted => (
            "audio-volume-muted-symbolic",
            tr(crate::mark("Sound muted")),
        ),
        Some(d) => (
            if d.volume < 33. {
                "audio-volume-low-symbolic"
            } else if d.volume < 67. {
                "audio-volume-medium-symbolic"
            } else {
                "audio-volume-high-symbolic"
            },
            tr(crate::mark("Volume {volume}%")).replace("{volume}", &format!("{:.0}", d.volume)),
        ),
    };
    let batteries = &s.power.batteries;
    let (power_icon, power_text) = if batteries.is_empty() {
        (
            "thunderbolt-symbolic".into(),
            tr(crate::mark("External power")),
        )
    } else {
        let charging = batteries.iter().any(|b| b.status == "Charging");
        match power::battery_percent(batteries) {
            Some(p) => {
                let level = (u16::from(p) + 5) / 10 * 10;
                let icon = if level == 100 && charging {
                    "battery-full-charging-symbolic".into()
                } else if level == 100 && batteries.iter().all(|b| b.status == "Full") {
                    "battery-level-100-charged-symbolic".into()
                } else {
                    format!(
                        "battery-level-{level}{}-symbolic",
                        if charging { "-charging" } else { "" }
                    )
                };
                let state = if charging {
                    crate::mark("Battery {percent}% · charging")
                } else if s.power.on_battery {
                    crate::mark("Battery {percent}% · discharging")
                } else if batteries.iter().all(|b| b.status == "Full") {
                    crate::mark("Battery {percent}% · fully charged")
                } else {
                    crate::mark("Battery {percent}% · not charging")
                };
                (icon, tr(state).replace("{percent}", &p.to_string()))
            }
            None => (
                "battery-symbolic".into(),
                tr(crate::mark("Battery level unavailable")),
            ),
        }
    };
    [
        (net_icon, net_text),
        (sound_icon.into(), sound_text),
        (power_icon, power_text),
    ]
}

/// The panel's three buttons in the source language.
pub fn status(s: &Snapshot) -> [(String, String); 3] {
    status_in(s, |text| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioDevice, Battery, Service, VpnTunnel};
    #[test]
    fn wired_status_survives_wifi_block() {
        let mut state = Snapshot::default();
        state.network.available = true;
        state.network.wifi_hardware_blocked = true;
        state.network.services.push(Service {
            kind: "ethernet".into(),
            name: "Wired".into(),
            state: "configuration".into(),
            ..Default::default()
        });
        assert_eq!(network_status(&state).1, "Connecting to Wired");
        state.network.services[0].interface = "enp3s0".into();
        assert_eq!(network_status(&state).1, "Connecting to enp3s0");
        state.network.services[0].state = "ready".into();
        assert_eq!(network_status(&state).1, "enp3s0 · limited connectivity");
        state.network.services[0].state = "online".into();
        assert_eq!(network_status(&state).1, "enp3s0");
    }

    #[test]
    fn panel_tracks_connections_audio_and_battery() {
        let mut s = Snapshot::default();
        assert_eq!(status(&s)[0].1, crate::mark("Network unavailable"));
        assert_eq!(status(&s)[2].0, "thunderbolt-symbolic");
        s.network.available = true;
        s.network.services.push(Service {
            kind: "wifi".into(),
            name: "Home".into(),
            state: "online".into(),
            strength: 55,
            ..Default::default()
        });
        assert_eq!(status(&s)[0].0, "network-wireless-signal-good-symbolic");
        s.network.services.push(Service {
            kind: "ethernet".into(),
            state: "ready".into(),
            ..Default::default()
        });
        assert_eq!(status(&s)[0].0, "network-wired-symbolic");
        assert!(status(&s)[0].1.contains("limited"));
        s.vpn.tunnels.push(VpnTunnel {
            state: "ready".into(),
            ..Default::default()
        });
        assert!(status(&s)[0].1.contains("VPN"));
        s.vpn.tunnels.clear();
        s.audio.default_output = "speakers".into();
        s.audio.outputs.push(AudioDevice {
            name: "speakers".into(),
            muted: true,
            volume: 80.,
            ..Default::default()
        });
        assert_eq!(status(&s)[1].0, "audio-volume-muted-symbolic");
        s.audio.outputs[0].muted = false;
        assert_eq!(status(&s)[1].0, "audio-volume-high-symbolic");
        s.power.batteries.push(Battery {
            name: "BAT0".into(),
            percent: Some(54),
            status: "Charging".into(),
            energy_full: Some(100),
        });
        assert_eq!(status(&s)[2].0, "battery-level-50-charging-symbolic");
        s.power.batteries[0].percent = None;
        assert_eq!(status(&s)[2].1, crate::mark("Battery level unavailable"));
    }
}
