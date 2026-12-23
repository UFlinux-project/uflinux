//! Linux metadata is sufficient for listing serial ports. In particular,
//! serialport::available_ports() may open every serial8250 port on glibc.
use buttplug_server::device::hardware::communication::{
    HardwareCommunicationManager, HardwareCommunicationManagerBuilder,
    HardwareCommunicationManagerEvent as Found,
};
use buttplug_server_device_config::{
    DeviceConfigurationManager, ProtocolCommunicationSpecifier, SerialSpecifier,
};
use buttplug_server_hwmgr_lovense_dongle::LovenseHIDDongleCommunicationManagerBuilder;
use buttplug_server_hwmgr_serial::SerialPortHardwareConnector;
use serialport::{SerialPortInfo, SerialPortType};
use std::{fs, os::unix::fs::FileTypeExt, path::Path, time::Duration};
use tokio::{
    sync::mpsc,
    time::{sleep, timeout},
};

use crate::{Candidate, SERIAL_PROFILES, Transport};

fn text(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn serial_name(name: &str, consoles: &str) -> bool {
    name != "ttyS0"
        && !consoles.split_whitespace().any(|console| name == console)
        && [
            "ttyUSB", "ttyACM", "ttyS", "ttyAMA", "ttyTHS", "ttymxc", "ttyXRUSB",
        ]
        .iter()
        .any(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
}

fn serial_candidate(name: &str, consoles: &str) -> Option<Candidate> {
    if !serial_name(name, consoles) {
        return None;
    }
    let address = format!("/dev/{name}");
    if !fs::symlink_metadata(&address)
        .ok()?
        .file_type()
        .is_char_device()
    {
        return None;
    }
    let path = fs::canonicalize(format!("/sys/class/tty/{name}/device")).ok()?;
    // Ignore placeholder motherboard UARTs. Inspect metadata only.
    if fs::canonicalize(path.join("driver")).is_ok_and(|p| p.ends_with("serial8250")) {
        return None;
    }
    let mut identity = path.display().to_string();
    let mut label = address.clone();
    if let Some(usb) = path.ancestors().find(|p| p.join("idVendor").is_file()) {
        let vendor = text(&usb.join("idVendor"));
        let product = text(&usb.join("idProduct"));
        let serial = text(&usb.join("serial"));
        let interface = path
            .ancestors()
            .find(|p| p.join("bInterfaceNumber").is_file())
            .map(|p| text(&p.join("bInterfaceNumber")))
            .unwrap_or_default();
        let model = text(&usb.join("product"));
        if !serial.is_empty() {
            identity = format!("{vendor}:{product}:{serial}:{interface}");
        } else {
            identity = format!("{vendor}:{product}:{identity}");
        }
        label = format!("{address} · {model} ({vendor}:{product})");
    }
    Some(Candidate {
        id: format!("serial:{identity}"),
        name: label,
        transport: Transport::Serial,
        address,
        protocol: None,
    })
}

pub(super) fn serial_ports() -> Result<Vec<Candidate>, String> {
    let consoles =
        fs::read_to_string("/sys/class/tty/console/active").map_err(|e| e.to_string())?;
    let entries = fs::read_dir("/sys/class/tty").map_err(|e| e.to_string())?;
    let mut ports: Vec<_> = entries
        .flatten()
        .filter_map(|entry| serial_candidate(entry.file_name().to_str()?, &consoles))
        .collect();
    ports.sort_by(|a, b| a.address.cmp(&b.address));
    Ok(ports)
}

pub(super) fn serial(
    candidate: &Candidate,
    config: &DeviceConfigurationManager,
) -> Result<Found, String> {
    let mut ports = serial_ports()?.into_iter().filter(|p| p.id == candidate.id);
    let Some(port) = ports.next() else {
        return Err("Serial device unavailable".into());
    };
    if ports.next().is_some() || port.address != candidate.address {
        return Err("Serial identity is ambiguous or has changed. Select the port again.".into());
    }
    serial_connector(&port.address, candidate.protocol.as_deref(), config)
}

pub(super) fn serial_connector(
    path: &str,
    protocol: Option<&str>,
    config: &DeviceConfigurationManager,
) -> Result<Found, String> {
    let &(profile, baud) = SERIAL_PROFILES
        .iter()
        .find(|(profile, _)| Some(*profile) == protocol)
        .ok_or("Select a supported serial protocol")?;
    let specifier =
        ProtocolCommunicationSpecifier::Serial(SerialSpecifier::new(path, baud, 8, 1, 'N'));
    config
        .add_user_communication_specifier(profile, &specifier)
        .map_err(|e| e.to_string())?;
    let connector = SerialPortHardwareConnector::new(&SerialPortInfo {
        port_name: path.into(),
        port_type: SerialPortType::Unknown,
    });
    Ok(Found::DeviceFound {
        name: profile.into(),
        address: path.into(),
        creator: Box::new(connector),
    })
}

fn check_dongle() -> Result<(), String> {
    let count = fs::read_dir("/sys/bus/usb/devices")
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|entry| {
            let path = entry.path();
            text(&path.join("idVendor")) == "1915" && text(&path.join("idProduct")) == "520a"
        })
        .count();
    match count {
        1 => Ok(()),
        0 => Err("Lovense USB HID adapter (1915:520a) not found".into()),
        _ => Err("Select a single Lovense USB adapter by unplugging the others".into()),
    }
}

pub(super) struct UsbPeer {
    pub candidate: Candidate,
    pub found: Found,
    // This manager owns both HID handles. It must outlive the connection.
    pub _manager: Box<dyn HardwareCommunicationManager>,
}

/// The dongle chooses the first responder or a previously connected device.
/// Verify its identity *before* handing the connector to Buttplug.
pub(super) async fn usb_peer() -> Result<UsbPeer, String> {
    check_dongle()?;
    let (sender, mut events) = mpsc::channel(8);
    let mut manager = LovenseHIDDongleCommunicationManagerBuilder::default().finish(sender);
    timeout(Duration::from_secs(2), async {
        while !manager.can_scan() {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| "Cannot open the Lovense adapter. Check its hidraw permissions.")?;
    manager.start_scanning().await.map_err(|e| e.to_string())?;
    let result = timeout(Duration::from_secs(10), async {
        // The upstream manager emits ScanningFinished *before* DeviceFound.
        while let Some(found) = events.recv().await {
            if let Found::DeviceFound { address, .. } = &found {
                if address.is_empty() || address.len() > 96 || address.chars().any(char::is_control)
                {
                    return Err("Invalid USB peer identifier".to_owned());
                }
                let candidate = Candidate {
                    id: format!("usb:lovense:{address}"),
                    name: "Lovense USB HID".into(),
                    transport: Transport::Usb,
                    address: address.clone(),
                    protocol: None,
                };
                return Ok((candidate, found));
            }
        }
        Err("Lovense adapter disconnected".into())
    })
    .await;
    let _ = manager.stop_scanning().await;
    let (candidate, found) = result.map_err(|_| "No peer on this Lovense adapter")??;
    Ok(UsbPeer {
        candidate,
        found,
        _manager: manager,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_real_non_console_ttys_are_eligible() {
        for name in [
            "ttyS0",
            "ttyS1",
            "ttyAMA0",
            "tty",
            "tty0",
            "ttyUSB",
            "ttyUSB1/../ttyS0",
            "console",
            "/dev/ttyUSB0",
            "hidraw4",
        ] {
            assert!(!serial_name(name, "tty0 ttyS1 ttyAMA0"));
        }
        for name in ["ttyACM1", "ttyUSB0", "ttyS4"] {
            assert!(serial_name(name, "tty0 ttyS0"));
        }
    }
}
