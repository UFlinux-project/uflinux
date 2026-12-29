//! Translate a small set of explicit MCP operations to the same typed requests
//! as native Settings. Neither complete snapshots nor wire requests go to the LLM.
use super::{command, displays, launch, proxy};
use crate::agent::{Action, Session};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use settings_core::{
    Action as Change, PrintingSystemAction as Print, RdpSystemAction as Rdp, Snapshot,
    pointing::Setting,
};

const PAGES: &[&str] = &[
    "network",
    "bluetooth",
    "haptics",
    "pointing-devices",
    "displays",
    "graphics",
    "audio",
    "ai",
    "power",
    "performance",
    "default-apps",
    "datetime",
    "language",
    "users",
    "appearance",
    "desktop",
    "tiling",
    "screen-capture",
    "remote-desktop",
    "printing",
    "about",
];

fn page(name: &str) -> &str {
    match name {
        "sound" | "volume" => "audio",
        "display" | "monitor" => "displays",
        "mouse" | "pointing" | "touchpad" => "pointing-devices",
        "capture" => "screen-capture",
        "rdp" => "remote-desktop",
        "theme" => "appearance",
        "wifi" | "wi-fi" => "network",
        "power-profile" | "battery" => "power",
        "date-time" | "time" => "datetime",
        "printer" => "printing",
        _ => name,
    }
}

fn audio(s: &Snapshot, all: bool) -> Value {
    let a = &s.audio;
    let summary = |devices: &[settings_core::AudioDevice], default: &str| {
        devices
            .iter()
            .filter(|device| all || (!default.is_empty() && device.name == default))
            .take(12)
            .map(|device| {
                json!({
                    "device":device.description,
                    "default":device.name==default,
                    "percent":device.volume.round(),
                    "muted":device.muted
                })
            })
            .collect::<Vec<_>>()
    };
    json!({
        "available":a.available,
        "outputs":summary(&a.outputs,&a.default_output),
        "inputs":summary(&a.inputs,&a.default_input)
    })
}

fn inspect(s: &Snapshot, name: &str) -> Result<Value> {
    let d = &s.appearance.desktop;
    let n = &s.network;
    let b = &s.bluetooth;
    let c = &s.screen_capture;
    let p = &s.printing;
    let r = &s.rdp;
    Ok(match page(name) {
        "" | "summary" => json!({"network":n.state,"bluetooth":b.powered,"power":s.power.profile,"layout":d.layout,"color_scheme":s.appearance.color_scheme,"displays":displays::describe(&json!(s.displays),false).ok()}),
        "network" => json!({
            "available": n.available,
            "state": n.state,
            "offline": n.offline,
            "wifi_blocked": n.wifi_hardware_blocked||n.wifi_software_blocked,
            "technologies": n.technologies.iter().map(|t|json!({"type": t.kind,"powered": t.powered,"connected": t.connected})).collect::<Vec<_>>(),
        }),
        "connections" => json!(n.services.iter().take(15).map(|x|json!({"name":x.name,"type":x.kind,"state":x.state,"strength":x.strength,"saved":x.favorite})).collect::<Vec<_>>()),
        "bluetooth" => json!({
            "available": b.available,
            "powered": b.powered,
            "discovering": b.discovering,
            "devices": b.devices.iter().take(15).map(|x|json!({"name": x.alias,"connected": x.connected,"paired": x.paired,"battery": x.battery})).collect::<Vec<_>>(),
        }),
        "vpn" => json!({
            "available": s.vpn.available,
            "tunnels": s.vpn.tunnels.iter().take(12).map(|x|json!({"name": x.name,"state": x.state,"type": x.kind})).collect::<Vec<_>>(),
        }),
        "audio" => audio(s,false),
        "power" | "performance" => json!({
            "profile": s.power.profile,
            "battery_power": s.power.on_battery,
            "batteries": s.power.batteries,
            "can_suspend": s.power.can_suspend,
            "idle_minutes_dim_off_suspend": {"ac": s.idle.timers(false),"battery": s.idle.timers(true)},
        }),
        "displays" => json!({
            "outputs":displays::describe(&json!(s.displays),false)?,
            "brightness":s.displays.brightness.iter().map(|b|json!({"display":b.short_label(),"percent":b.percent})).collect::<Vec<_>>(),
        }),
        "graphics" => json!({
            "renderer": s.displays.renderer,
            "hdr": s.displays.hdr_requested,
            "nvidia_installed": s.nvidia.installed,
            "driver": s.nvidia.driver_version,
            "reboot_required": s.nvidia.reboot_required,
        }),
        "datetime" => json!({
            "timezone": s.datetime.timezone,
            "synchronized": s.datetime.synchronized,
            "time_sync": s.datetime.time_sync_enabled,
        }),
        "language" => json!({
            "locale": s.localization.locale,
            "region": s.localization.region,
            "keyboard": s.localization.keyboard,
        }),
        "desktop" | "appearance" => json!({
            "layout": d.layout,
            "color_scheme": s.appearance.color_scheme,
            "text_scale": s.appearance.text_scale,
            "window_previews": s.appearance.window_previews,
            "hot_corner": d.hot_corner,
            "dynamic_workspaces": d.dynamic,
            "show_desktop_button": d.show_desktop,
        }),
        "tiling" => json!({"gap":s.window_tiling.gaps}),
        "pointing-devices" => json!({
            "profiles": s.pointing.profiles,
            "connected": s.pointing.devices.iter().flatten().map(|device|device.kind).collect::<Vec<_>>(),
        }),
        "screen-capture" => json!({
            "format": c.image_format,
            "delay_seconds": c.delay_seconds,
            "target": c.target,
            "clipboard": c.copy_to_clipboard,
            "cursor": c.include_cursor,
            "flash": c.flash,
            "fps": c.fps,
            "audio": c.audio_source,
        }),
        "printing" => json!({
            "checked": p.checked,
            "installed": p.installed,
            "enabled": p.enabled,
            "running": p.running,
            "default": p.default,
            "queues": p.queues.iter().take(12).map(|q|&q.name).collect::<Vec<_>>(),
            "scanners": p.scanners.len(),
        }),
        "remote-desktop" => json!({
            "installed": r.installed,
            "enabled": r.enabled,
            "rdp_port": r.rdp_port,
            "web": r.web_enabled,
            "https": r.https,
            "max_sessions": r.max_sessions,
            "active_sessions": r.sessions.len(),
        }),
        "about" => json!({"os": std::env::consts::OS,"architecture":std::env::consts::ARCH}),
        "ai" | "users" | "default-apps" | "haptics" => json!({"open_in_settings":page(name)}),
        _ => bail!("Unknown page. Use settings pages for available IDs."),
    })
}

fn boolean(s: &str) -> Result<bool> {
    match s {
        "true" | "on" | "enable" | "enabled" => Ok(true),
        "false" | "off" | "disable" | "disabled" => Ok(false),
        _ => bail!("Specify true or false"),
    }
}

fn number(t: &str, min: f64, max: f64) -> Result<f64> {
    let n = t.trim_end_matches('%').parse::<f64>()?;
    ensure!((min..=max).contains(&n), "Expected {min} to {max}");
    Ok(n)
}

// Models can supply either a percentage alone, or a device label and a
// percentage. Normalize before deduplication and before the user sees it.
pub(crate) fn normalize(domain: &str, a: &mut Action) -> Result<()> {
    match (domain, a.operation.as_str()) {
        ("audio", "volume" | "microphone-volume") => {
            let t = a.target.trim();
            let v = a.value.trim();
            let (amount, device) = if let Ok(n) = number(t, 0., 100.) {
                ensure!(
                    v.is_empty() || number(v, 0., 100.).is_ok_and(|second| n == second),
                    "Conflicting volume targets"
                );
                (n, "")
            } else {
                ensure!(
                    t.trim_end_matches('%').parse::<f64>().is_err(),
                    "Invalid percentage"
                );
                (number(v, 0., 100.)?, t)
            };
            let device = device.to_owned();
            a.target = amount.to_string();
            a.value = device;
        }
        ("capture", "format") => {
            let t = a.target.trim().to_ascii_lowercase();
            let v = a.value.trim().to_ascii_lowercase();
            let format = if t.is_empty() || t == "screenshot" {
                v
            } else {
                ensure!(v.is_empty() || t == v, "Conflicting formats");
                t
            };
            ensure!(
                matches!(format.as_str(), "png" | "jpeg" | "webp"),
                "Use capture status to read the format. Changes require png, jpeg or webp."
            );
            a.target = format;
            a.value.clear();
        }
        _ => {}
    }
    Ok(())
}

// Do not accept object paths guessed by a model or silently choose the first
// of two different devices with the same label.
fn named<'a>(mut items: impl Iterator<Item = (&'a str, &'a str)>, name: &str) -> Result<String> {
    ensure!(!name.trim().is_empty(), "Specify an exact device name");
    let mut hits = items.by_ref().filter(|(label, _)| *label == name);
    let id = hits.next().context("No matching device or connection")?.1;
    ensure!(
        hits.next().is_none(),
        "Ambiguous name. Use Settings to select a device."
    );
    Ok(id.into())
}

fn change(s: Snapshot, domain: &str, a: &Action) -> Result<Change> {
    let op = a.operation.as_str();
    let t = a.target.trim();
    let v = a.value.trim();
    Ok(match (domain, op) {
        ("settings", "wifi") => Change::Wifi {
            enabled: boolean(t)?,
        },
        ("settings", "networking") => Change::Networking {
            enabled: boolean(t)?,
        },
        ("settings", "bluetooth-power") => Change::BluetoothPower {
            enabled: boolean(t)?,
        },
        ("settings", "set-power-profile") => Change::SetPowerProfile {
            profile: serde_json::from_value(json!(t))?,
        },
        ("settings", "dim-after" | "display-off-after" | "suspend-after") => {
            let mut policy = s.idle;
            let source = match t {
                "ac" => &mut policy.ac,
                "battery" => &mut policy.battery,
                _ => bail!("Choose ac or battery"),
            };
            let minutes = v.parse::<u16>()?;
            ensure!(minutes <= 1440, "Specify 0 to 1440 minutes");
            let index = match op {
                "dim-after" => 0,
                "display-off-after" => 2,
                _ => {
                    ensure!(minutes == 0 || s.power.can_suspend, "Suspend unavailable");
                    3
                }
            };
            source[index] = minutes;
            Change::SetIdle { policy }
        }
        ("settings", "adjust-volume") => Change::AdjustVolume {
            delta: number(t, -100., 100.)?,
        },
        ("settings", "adjust-brightness") => Change::AdjustBrightness {
            delta: number(t, -100., 100.)?,
        },
        ("settings", "set-brightness") => {
            let mut devices = s
                .displays
                .brightness
                .iter()
                .filter(|x| v.is_empty() || x.short_label() == v);
            let device = devices.next().context("No available brightness control")?;
            ensure!(devices.next().is_none(), "Specify a display name in value");
            Change::Brightness {
                id: device.id.clone(),
                percent: number(t, 0., 100.)?,
            }
        }
        ("settings", "toggle-mute") => Change::ToggleMute { input: false },
        ("settings", "set-text-scale") => Change::SetTextRendering {
            preset: s.appearance.font_rendering,
            scale: if t.ends_with('%') {
                number(t, 80., 200.)? / 100.
            } else {
                number(t, 0.8, 2.)?
            },
        },
        ("audio", "volume" | "microphone-volume") => {
            let input = op == "microphone-volume";
            let device = if v.is_empty() {
                String::new()
            } else {
                let devices = if input {
                    &s.audio.inputs
                } else {
                    &s.audio.outputs
                };
                named(
                    devices
                        .iter()
                        .map(|x| (x.description.as_str(), x.name.as_str())),
                    v,
                )?
            };
            Change::SetVolume {
                input,
                device,
                percent: number(t, 0., 100.)?,
            }
        }
        ("audio", "mute" | "microphone-mute") => Change::SetMute {
            input: op == "microphone-mute",
            device: String::new(),
            muted: boolean(t)?,
        },
        ("audio", "balance") => Change::SetBalance {
            input: false,
            device: String::new(),
            balance: number(t, -1., 1.)?,
        },
        ("audio", "default-input" | "default-output") => {
            let input = op == "default-input";
            let devices = if input {
                &s.audio.inputs
            } else {
                &s.audio.outputs
            };
            let device = named(
                devices
                    .iter()
                    .map(|x| (x.description.as_str(), x.name.as_str())),
                t,
            )?;
            Change::SetDefault { input, device }
        }
        ("appearance", "tiling-gap") => {
            let mut settings = s.window_tiling;
            settings.gaps = t.parse()?;
            settings.validate().map_err(anyhow::Error::msg)?;
            Change::SetTiling { settings }
        }
        ("appearance", "reset-tiling") => Change::ResetTiling {},
        ("appearance", _) => {
            let mut appearance = s.appearance;
            match op {
                "wallpaper" => {
                    let output = if v.is_empty() { "*" } else { v };
                    ensure!(
                        output == "*"
                            || s.displays
                                .outputs
                                .iter()
                                .any(|o| o.enabled && o.name == output),
                        "Unknown display"
                    );
                    appearance.solid_backgrounds.remove(output);
                    appearance.wallpapers.retain(|w| w.output != output);
                    appearance.wallpapers.push(settings_core::Wallpaper {
                        output: output.into(),
                        file: t.into(),
                        fit: "fill".into(),
                    });
                }
                "layout" => {
                    appearance.desktop.layout =
                        serde_json::from_value(json!(t.to_ascii_lowercase()))?
                }
                "hot-corner" => appearance.desktop.hot_corner = boolean(t)?,
                "window-previews" => appearance.window_previews = boolean(t)?,
                "dynamic-workspaces" => appearance.desktop.dynamic = boolean(t)?,
                "show-desktop-button" => appearance.desktop.show_desktop = boolean(t)?,
                _ => bail!("Unsupported appearance setting"),
            }
            Change::SetAppearance { appearance }
        }
        ("pointing", _) => {
            let kind = serde_json::from_value(json!(t))?;
            if op == "reset" {
                return Ok(Change::ResetPointing { kind });
            }
            let setting = match op {
                "speed" => Setting::AccelSpeed(Some(number(v, -1., 1.)?)),
                "left-handed" => Setting::LeftHanded(Some(boolean(v)?)),
                "natural-scroll" => Setting::NaturalScroll(Some(boolean(v)?)),
                "tap" => Setting::Tap(Some(boolean(v)?)),
                "disable-while-typing" => Setting::DisableWhileTyping(Some(boolean(v)?)),
                _ => bail!("Unsupported pointing control"),
            };
            ensure!(
                setting.control().applies_to(kind),
                "Unsupported control for this device"
            );
            Change::SetPointing { kind, setting }
        }
        ("network", "scan") => Change::Scan {},
        ("network", "bluetooth-scan") => Change::BluetoothScan {},
        ("network", "bluetooth-stop-scan") => Change::BluetoothStopScan {},
        ("network", "bluetooth-connect" | "bluetooth-disconnect") => {
            let device = named(
                s.bluetooth
                    .devices
                    .iter()
                    .filter(|x| x.paired)
                    .map(|x| (x.alias.as_str(), x.path.as_str())),
                t,
            )?;
            if op == "bluetooth-connect" {
                Change::BluetoothConnect { device }
            } else {
                Change::BluetoothDisconnect { device }
            }
        }
        ("network", "connect" | "disconnect" | "auto-connect") => {
            let service = named(
                s.network
                    .services
                    .iter()
                    .filter(|x| op == "disconnect" || x.favorite)
                    .map(|x| (x.name.as_str(), x.path.as_str())),
                t,
            )?;
            match op {
                "auto-connect" => Change::AutoConnect {
                    service,
                    enabled: boolean(v)?,
                },
                "connect" => Change::Connect { service },
                _ => Change::Disconnect { service },
            }
        }
        ("network", "vpn-connect" | "vpn-disconnect") => {
            let tunnel = named(
                s.vpn
                    .tunnels
                    .iter()
                    .map(|x| (x.name.as_str(), x.path.as_str())),
                t,
            )?;
            if op == "vpn-connect" {
                Change::VpnConnect { tunnel }
            } else {
                Change::VpnDisconnect { tunnel }
            }
        }
        ("capture", "reset") => Change::ResetScreenCapture {},
        ("capture", _) => {
            let mut screen_capture = s.screen_capture;
            match op {
                "default-target" => screen_capture.target = serde_json::from_value(json!(t))?,
                "format" => {
                    screen_capture.image_format =
                        serde_json::from_value(json!(t.to_ascii_lowercase()))?
                }
                "cursor" => screen_capture.include_cursor = boolean(t)?,
                "delay" => screen_capture.delay_seconds = t.parse()?,
                "fps" => screen_capture.fps = t.parse()?,
                "clipboard" => screen_capture.copy_to_clipboard = boolean(t)?,
                "flash" => screen_capture.flash = boolean(t)?,
                _ => bail!("Unsupported capture setting"),
            }
            ensure!(
                screen_capture.delay_seconds <= settings_core::MAX_DELAY_SECONDS
                    && (1..=settings_core::MAX_FPS).contains(&screen_capture.fps),
                "Invalid delay or FPS"
            );
            Change::SetScreenCapture { screen_capture }
        }
        ("printing", _) => Change::PrintingSystem {
            operation: match op {
                "enable" => Print::Enable {},
                "disable" => Print::Disable {},
                "start" => Print::Start {},
                "stop" => Print::Stop {},
                "default-printer" => Print::SetDefaultPrinter { name: t.into() },
                "test-page" => Print::TestPage {
                    name: t.into(),
                    title: None,
                },
                _ => bail!("Unsupported printing action"),
            },
        },
        ("remote-desktop", _) => Change::RdpSystem {
            operation: match op {
                "enable" => Rdp::Enable {},
                "disable" => Rdp::Disable {},
                "start" => Rdp::Start {},
                "stop" => Rdp::Stop {},
                _ => bail!("Unsupported remote desktop action"),
            },
        },
        _ => bail!("Unsupported Settings operation"),
    })
}

// Compare locally, without sending a second snapshot or extra device data
// to the provider. A missing or stale read-back never retries the mutation.
fn verification(request: &Change) -> Option<impl Fn(&Snapshot) -> bool + '_> {
    let check: Box<dyn Fn(&Snapshot) -> bool + Send + Sync + '_> = match request {
        Change::SetVolume {
            input,
            percent,
            device,
        } => Box::new(move |s| {
            let endpoint = if device.is_empty() {
                default_audio(s, *input)
            } else {
                let devices = if *input {
                    &s.audio.inputs
                } else {
                    &s.audio.outputs
                };
                devices.iter().find(|d| &d.name == device)
            };
            endpoint.is_some_and(|d| (d.volume - percent).abs() < 0.5)
        }),
        Change::SetMute { input, muted, .. } => {
            Box::new(move |s| default_audio(s, *input).is_some_and(|d| d.muted == *muted))
        }
        Change::SetBalance { input, balance, .. } => Box::new(move |s| {
            default_audio(s, *input).is_some_and(|d| (d.balance - balance).abs() < 0.01)
        }),
        Change::SetDefault { input, device } => {
            Box::new(move |s| default_audio(s, *input).is_some_and(|d| &d.name == device))
        }
        Change::SetPowerProfile { profile } => Box::new(move |s| s.power.profile == Some(*profile)),
        Change::SetIdle { policy } => Box::new(move |s| s.idle == *policy),
        Change::Brightness { id, percent } => Box::new(move |s| {
            s.displays
                .brightness
                .iter()
                .any(|d| &d.id == id && (d.percent - percent).abs() < 0.5)
        }),
        Change::SetTextRendering { scale, .. } => {
            Box::new(move |s| (s.appearance.text_scale - scale).abs() < 0.001)
        }
        Change::SetTiling { settings } => Box::new(move |s| s.window_tiling == *settings),
        Change::SetAppearance { appearance } => Box::new(move |s| s.appearance == *appearance),
        Change::SetScreenCapture { screen_capture } => {
            Box::new(move |s| s.screen_capture == *screen_capture)
        }
        Change::BluetoothPower { enabled } => {
            Box::new(move |s| s.bluetooth.available && s.bluetooth.powered == *enabled)
        }
        _ => return None,
    };
    Some(check)
}

fn default_audio(s: &Snapshot, input: bool) -> Option<&settings_core::AudioDevice> {
    let a = &s.audio;
    let (devices, default) = if input {
        (&a.inputs, &a.default_input)
    } else {
        (&a.outputs, &a.default_output)
    };
    devices
        .iter()
        .find(|d| !default.is_empty() && d.name == *default)
}

pub(super) async fn execute(s: &Session, domain: &str, a: &Action) -> Result<Value> {
    let op = a.operation.as_str();
    let t = a.target.trim();
    match (domain, op) {
        ("settings", "pages") => return Ok(json!(PAGES)),
        ("settings" | "remote-desktop", "open") => {
            let id = if domain == "remote-desktop" {
                domain
            } else {
                page(t)
            };
            ensure!(PAGES.contains(&id), "Unknown Settings page");
            return launch("/usr/bin/uflinux-settings", &["--page", id]);
        }
        ("settings", "panel") => {
            let id = if t == "audio" { "sound" } else { t };
            ensure!(
                matches!(id, "sound" | "power" | "network" | "bluetooth"),
                "Unknown panel"
            );
            return command("/usr/bin/uflinux-desktop", &["--panel", id]).await;
        }
        ("appearance", "color-scheme") => {
            let scheme = match t {
                "dark" | "prefer-dark" => "prefer-dark",
                "light" | "prefer-light" => "prefer-light",
                _ => bail!("Choose light or dark"),
            };
            command(
                "/usr/bin/gsettings",
                &["set", "org.gnome.desktop.interface", "color-scheme", scheme],
            )
            .await?;
            return Ok(json!({"color_scheme":scheme}));
        }
        ("capture", "open") => return launch("/usr/bin/uflinux-screencapture", &[]),
        ("capture", "screenshot" | "record") => {
            ensure!(
                matches!(t, "area" | "window" | "screen"),
                "Choose screen, window or area"
            );
            return launch(
                "/usr/bin/uflinux-screencapture",
                &[&format!("--{op}"), "--target", t],
            );
        }
        ("capture", "stop") => return launch("/usr/bin/uflinux-screencapture", &["--stop"]),
        ("printing", "scanner") => return launch("/usr/bin/simple-scan", &[]),
        _ => {}
    }
    let settings = proxy(
        &s.bus,
        settings_core::SESSION_NAME,
        settings_core::SESSION_PATH,
    )
    .await?;
    // These pages load lazily. Cached defaults alone can make an installed
    // service look absent until someone has opened the corresponding page.
    let section = match (domain, op) {
        ("settings", "inspect") => page(t),
        (_, "status") => domain,
        _ => "",
    };
    let refresh = match section {
        "remote-desktop" => Some(Change::RdpStatus {}),
        "printing" => Some(Change::PrintingStatus {}),
        _ => None,
    };
    if let Some(request) = refresh {
        let _: String = settings
            .call("Execute", &(serde_json::to_string(&request)?,))
            .await?;
    }
    let raw: String = settings.call("GetCachedState", &()).await?;
    let state: Snapshot =
        serde_json::from_str(&raw).context("Cannot read the Settings snapshot")?;
    match (domain, op) {
        ("settings", "display-modes") => {
            return Ok(json!(displays::describe(
                &json!(state.displays),
                a.value != "current"
            )?));
        }
        ("audio", "devices") => return Ok(audio(&state, true)),
        ("settings", "inspect") => return inspect(&state, t),
        ("network", "connections" | "bluetooth" | "vpn") => return inspect(&state, op),
        ("diagnostics", "battery" | "graphics") => return inspect(&state, op),
        (_, "status") => return inspect(&state, domain),
        _ => {}
    }
    if (domain, op) == ("appearance", "wallpaper") {
        let path = std::path::Path::new(t);
        ensure!(
            s.profile.images
                && crate::index::approved(path, &s.profile)
                && path.is_file()
                && matches!(
                    path.extension().and_then(|e| e.to_str()),
                    Some("jpg" | "jpeg" | "png" | "webp")
                ),
            "Choose an image from an approved folder"
        );
    }
    let request = change(state, domain, a)?;
    let _: String = settings
        .call("Execute", &(serde_json::to_string(&request)?,))
        .await?;
    let mut reply = json!({"accepted":op,"target":t});
    if let Some(matches) = verification(&request) {
        let check = async {
            for delay in [0, 150, 350] {
                if delay != 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                }
                let Ok(raw) = settings.call::<_, _, String>("GetCachedState", &()).await else {
                    break;
                };
                if serde_json::from_str::<Snapshot>(&raw).is_ok_and(|s| matches(&s)) {
                    return true;
                }
            }
            false
        };
        reply["verified"] = json!(
            tokio::time::timeout(std::time::Duration::from_secs(2), check)
                .await
                .unwrap_or(false)
        );
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uflinux_ai_client::tools::DOMAINS;

    #[test]
    fn normalize_volume_before_approval_and_check_the_requested_device() {
        let mut a = Action {
            operation: "volume".into(),
            target: "Speakers".into(),
            value: "37%".into(),
        };
        normalize("audio", &mut a).unwrap();
        assert_eq!((&*a.target, &*a.value), ("37", "Speakers"));
        let mut s = Snapshot::default();
        assert!(change(s.clone(), "audio", &a).is_err());
        s.audio.outputs.push(settings_core::AudioDevice {
            name: "usb".into(),
            description: "Speakers".into(),
            volume: 37.,
            ..Default::default()
        });
        let request = change(s.clone(), "audio", &a).unwrap();
        assert!(verification(&request).unwrap()(&s));
        a.target = "37".into();
        a.value = "38".into();
        assert!(normalize("audio", &mut a).is_err());
        a.operation = "format".into();
        a.target.clear();
        a.value.clear();
        assert!(normalize("capture", &mut a).is_err());
    }

    #[test]
    fn checks_the_default_device_and_distinguishes_acceptance_from_verification() {
        let mut s = Snapshot::default();
        let change = Change::SetVolume {
            input: false,
            device: String::new(),
            percent: 42.,
        };
        let check = verification(&change).unwrap();
        assert!(!check(&s));
        s.audio.outputs.push(settings_core::AudioDevice {
            name: "usb".into(),
            volume: 41.9999,
            ..Default::default()
        });
        assert!(!check(&s));
        s.audio.default_output = "usb".into();
        assert!(check(&s));
        s.audio.outputs[0].volume = 43.;
        assert!(!check(&s));
        assert!(verification(&Change::Scan {}).is_none());
    }

    #[test]
    fn settings_page_ids_match_native_ui() {
        let pages = include_str!("../../../shared/app.rs")
            .split_once("pub const PAGES:")
            .unwrap()
            .1
            .split_once("];")
            .unwrap()
            .0;
        let ids = pages
            .lines()
            .filter_map(|line| line.trim().strip_prefix("(\"")?.split('"').next())
            .collect::<Vec<_>>();
        assert_eq!(PAGES, ids);
    }

    #[test]
    fn reads_do_not_disclose_unrelated_state() {
        let mut s = Snapshot::default();
        s.rdp.custom_key_path = Some("/private/test".into());
        s.screen_capture.screenshot_dir = "/private/pictures".into();
        s.appearance.wallpapers[0].file = "/private/wallpaper".into();
        s.audio.default_output = "private".into();
        s.audio.outputs.push(settings_core::AudioDevice {
            name: "other".into(),
            volume: 100.,
            ..Default::default()
        });
        s.audio.outputs.push(settings_core::AudioDevice {
            name: "private".into(),
            description: "Speakers".into(),
            ..Default::default()
        });
        for name in [
            "remote-desktop",
            "screen-capture",
            "appearance",
            "audio",
            "summary",
        ] {
            assert!(!inspect(&s, name).unwrap().to_string().contains("private"));
        }
        assert_eq!(audio(&s, true)["outputs"].as_array().unwrap().len(), 2);
        assert_eq!(audio(&s, false)["outputs"].as_array().unwrap().len(), 1);
        assert_eq!(
            inspect(&s, "sound").unwrap()["outputs"][0]["device"],
            "Speakers"
        );
    }

    #[test]
    fn validated_actions_match_native_requests() {
        for (domain, op, target, value, action) in [
            ("settings", "display-off-after", "ac", "15", "set-idle"),
            ("audio", "volume", "42%", "", "set-volume"),
            ("audio", "microphone-mute", "true", "", "set-mute"),
            ("capture", "format", "PNG", "", "set-screen-capture"),
            ("pointing", "tap", "touchpad", "true", "set-pointing"),
            ("network", "bluetooth-scan", "", "", "bluetooth-scan"),
            ("appearance", "layout", "eleven", "", "set-appearance"),
            ("printing", "start", "", "", "printing-system"),
            ("remote-desktop", "stop", "", "", "rdp-system"),
            (
                "settings",
                "set-text-scale",
                "125%",
                "",
                "set-text-rendering",
            ),
        ] {
            let d = DOMAINS.iter().find(|d| d.name == domain).unwrap();
            assert!(d.actions.contains(&op) && d.confirm(op, true));
            let a = Action {
                operation: op.into(),
                target: target.into(),
                value: value.into(),
            };
            let request = change(Snapshot::default(), domain, &a).unwrap();
            assert_eq!(json!(request)["action"], action);
        }
    }

    #[test]
    fn reject_invalid_or_ambiguous_targets() {
        for (domain, op, target) in [
            ("audio", "volume", "NaN"),
            ("audio", "volume", "101"),
            ("audio", "mute", "sometimes"),
            ("appearance", "tiling-gap", "129"),
            ("settings", "suspend-after", "unknown"),
            ("capture", "delay", "31"),
            ("capture", "fps", "0"),
            ("settings", "wifi", "--help"),
            ("network", "connect", "/invented/path"),
            ("remote-desktop", "shell", "echo"),
        ] {
            let a = Action {
                operation: op.into(),
                target: target.into(),
                ..Default::default()
            };
            assert!(
                change(Snapshot::default(), domain, &a).is_err(),
                "{domain} {op} {target}"
            );
        }
        assert!(
            named(
                [("Speaker", "one"), ("Speaker", "two")].into_iter(),
                "Speaker"
            )
            .is_err()
        );
    }
}
