//! BlueZ enumeration and a single-peripheral connector. The upstream BLE
//! scanner sends every cached and new advertisement to the server. Keep that
//! decision here so discovery itself never leads to a connection.
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, OnceLock},
    time::Duration,
};

use async_trait::async_trait;
use btleplug::{
    api::{
        Central, CentralEvent, CentralState, CharPropFlags, Characteristic, Manager as _,
        Peripheral as _, PeripheralProperties, ScanFilter, ValueNotification, WriteType,
    },
    platform::{Adapter, Manager, Peripheral},
};
use buttplug_core::errors::ButtplugDeviceError;
use buttplug_server::device::hardware::{
    Hardware, HardwareConnector, HardwareSpecializer,
    communication::HardwareCommunicationManagerEvent as Found,
};
use buttplug_server_device_config::{
    BluetoothLESpecifier, Endpoint, ProtocolCommunicationSpecifier as Spec, load_protocol_configs,
};
use buttplug_server_hwmgr_btleplug::btleplug_hardware::BtlePlugHardware;
use futures_util::{StreamExt, stream::SelectAll};
use tokio::{
    sync::{
        mpsc::{Sender, UnboundedSender},
        oneshot,
    },
    time::timeout,
};

use crate::{Candidate, DeviceId, Event, InputInfo};

fn known(spec: &BluetoothLESpecifier) -> bool {
    static PROFILES: OnceLock<Vec<BluetoothLESpecifier>> = OnceLock::new();
    PROFILES
        .get_or_init(|| {
            let Ok(cfg) = load_protocol_configs(&None, &None, false).and_then(|mut b| b.finish())
            else {
                return Vec::new();
            };
            cfg.base_communication_specifiers()
                .values()
                .flatten()
                .filter_map(|s| match s {
                    Spec::BluetoothLE(ble) => Some(ble.clone()),
                    _ => None,
                })
                .collect()
        })
        .contains(spec)
}

/// A UI hint, not authorization. Re-check the actual advertisement on Connect.
pub fn ble_candidate(name: &str, uuids: &[String]) -> bool {
    let services: Vec<uuid::Uuid> = uuids.iter().filter_map(|s| s.parse().ok()).collect();
    known(&BluetoothLESpecifier::new_from_device(
        name,
        &HashMap::new(),
        &services,
    ))
}

fn advertisement(props: PeripheralProperties) -> Option<(String, BluetoothLESpecifier)> {
    // BlueZ aliases can be user-defined. Prefer the device's advertised name.
    let name = props
        .advertisement_name
        .or(props.local_name)
        .unwrap_or_default();
    let spec =
        BluetoothLESpecifier::new_from_device(&name, &props.manufacturer_data, &props.services);
    known(&spec).then_some((name, spec))
}

async fn adapters() -> Result<Vec<Adapter>, String> {
    let manager = Manager::new().await.map_err(|e| e.to_string())?;
    let adapters = manager.adapters().await.map_err(|e| e.to_string())?;
    let mut powered = vec![];
    for adapter in adapters {
        if matches!(adapter.adapter_state().await, Ok(CentralState::PoweredOn)) {
            powered.push(adapter);
        }
    }
    if powered.is_empty() {
        return Err("No powered Bluetooth adapter".into());
    }
    Ok(powered)
}

fn path(device: &Peripheral) -> String {
    format!("/org/bluez/{}", device.id())
}

pub(super) async fn scan(
    events: &UnboundedSender<Event>,
    stop: oneshot::Receiver<()>,
) -> Result<(), String> {
    let mut streams = SelectAll::new();
    let mut started = vec![];
    let mut seen = HashSet::new();
    let mut last_error = "Bluetooth discovery unavailable".to_string();
    for adapter in adapters().await? {
        let stream = match adapter.events().await {
            Ok(stream) => stream,
            Err(e) => {
                last_error = e.to_string();
                continue;
            }
        };
        if let Err(e) = adapter.start_scan(ScanFilter::default()).await {
            last_error = e.to_string();
            continue;
        }
        started.push(adapter.clone());
        streams.push(stream.map(move |event| (adapter.clone(), event)));
    }
    if started.is_empty() {
        return Err(last_error);
    }
    let discover = async {
        while let Some((adapter, event)) = streams.next().await {
            let (CentralEvent::DeviceDiscovered(id) | CentralEvent::DeviceUpdated(id)) = event
            else {
                continue;
            };
            let Ok(device) = adapter.peripheral(&id).await else {
                continue;
            };
            let Ok(Some(props)) = device.properties().await else {
                continue;
            };
            let Some((name, _)) = advertisement(props) else {
                continue;
            };
            if let Some(candidate) = Candidate::ble(&path(&device), &name)
                && seen.insert(candidate.id.clone())
                && events.send(Event::Discovered(candidate)).is_err()
            {
                break;
            }
        }
    };
    tokio::select! {
        _ = stop => (),
        _ = timeout(Duration::from_secs(12), discover) => (),
    }
    for adapter in started {
        let _ = timeout(Duration::from_secs(2), adapter.stop_scan()).await;
    }
    Ok(())
}

// A DeviceType timeout in the pinned Lovense driver falls back to the
// letters in the BLE name. In particular LVS-B12 and LVS-C15 can actually
// identify as BA and CA, with different outputs from B and C. Use the
// discovered service, independent of the name and advertisement cache.
#[derive(Clone, Debug, Default)]
pub(super) struct ModelCheck {
    expected: Arc<OnceLock<&'static str>>,
    mission: Arc<OnceLock<Mission>>,
}

impl ModelCheck {
    fn hardware_name<'a>(
        &self,
        name: &'a str,
        services: impl IntoIterator<Item = uuid::Uuid>,
    ) -> Result<&'a str, ButtplugDeviceError> {
        for service in services {
            let code = match service.as_u128() {
                0x4230_0001_0023_4bd4_bbd5_a692_0e4c_5653 => "B",
                0x4241_0001_0023_4bd4_bbd5_a692_0e4c_5653 => "BA",
                0x4330_0001_0023_4bd4_bbd5_a692_0e4c_5653 => "C",
                0x4341_0001_0023_4bd4_bbd5_a692_0e4c_5653 => "CA",
                0x454c_0001_0023_4bd4_bbd5_a692_0e4c_5653 => "EL",
                0x4e30_0001_0023_4bd4_bbd5_a692_0e4c_5653 => "N",
                0x5230_0001_0023_4bd4_bbd5_a692_0e4c_5653 => "R",
                0x5a30_0001_0023_4bd4_bbd5_a692_0e4c_5653
                | 0x5a30_0001_0024_4bd4_bbd5_a692_0e4c_5653 => "Z",
                _ => continue,
            };
            if *self.expected.get_or_init(|| code) != code {
                return Err(ButtplugDeviceError::DeviceConnectionError(
                    "Conflicting Lovense GATT services".into(),
                ));
            }
        }
        // The protocol resolver must get a real reply. This neutral label
        // disables its LVS-* timeout fallback without changing discovery.
        Ok(if self.expected.get().is_some() {
            "Lovense"
        } else {
            name
        })
    }

    pub(super) fn verify(
        &self,
        protocol: &str,
        model: Option<&str>,
    ) -> Result<Option<&Mission>, String> {
        if let Some(&expected) = self.expected.get()
            && (protocol != "lovense" || model != Some(expected))
        {
            return Err("Lovense DeviceType missing or inconsistent with GATT service".into());
        }
        Ok(self.mission.get())
    }
}

const CA_SERVICE: uuid::Uuid = uuid::Uuid::from_u128(0x4341_0001_0023_4bd4_bbd5_a692_0e4c_5653);
const CA_TX: uuid::Uuid = uuid::Uuid::from_u128(0x4341_0002_0023_4bd4_bbd5_a692_0e4c_5653);
const CA_RX: uuid::Uuid = uuid::Uuid::from_u128(0x4341_0003_0023_4bd4_bbd5_a692_0e4c_5653);

/// A vendor mode report is optional. Its numeric code gives no contact,
/// position or press/release information. Never invent an initial reading.
#[derive(Debug)]
struct Touch {
    device: DeviceId,
    feature_index: u32,
    sender: Sender<Event>,
}

impl Touch {
    fn descriptor(&self) -> InputInfo {
        InputInfo {
            feature_index: self.feature_index,
            kind: "TouchMode".into(),
            description: "Touch controls".into(),
            min: 0,
            max: 5,
        }
    }

    fn report(&self, data: &[u8]) {
        let data = data.strip_prefix(b":").unwrap_or(data);
        let data = data.strip_suffix(b";").unwrap_or(data);
        if let [digit @ (b'0'..=b'3' | b'5')] = data {
            // A stalled worker must never block the shared protocol stream.
            let _ = self.sender.try_send(Event::Input {
                device: self.device.clone(),
                feature_index: self.feature_index,
                kind: "TouchMode".into(),
                values: vec![i32::from(digit - b'0')],
            });
        }
    }
}

/// Only intercept the vendor namespace on the Mission 2 RX endpoint.
/// During identification Buttplug treats the first reply as DeviceType,
/// so discard unsolicited mode frames until the verified session listens.
fn filter_mode(listener: &OnceLock<Touch>, packet: ValueNotification) -> Option<ValueNotification> {
    if packet.service_uuid == CA_SERVICE && packet.uuid == CA_RX {
        let mut bytes = &packet.value[..];
        let padding = |b: &u8| *b == 0 || b.is_ascii_whitespace();
        while bytes.first().is_some_and(padding) {
            bytes = &bytes[1..];
        }
        while bytes.last().is_some_and(padding) {
            bytes = &bytes[..bytes.len() - 1];
        }
        if let Some(data) = bytes.strip_prefix(b"TouchMode") {
            if let Some(touch) = listener.get() {
                touch.report(data);
            }
            return None;
        }
    }
    Some(packet)
}

#[derive(Debug)]
pub(super) struct Mission {
    device: Peripheral,
    tx: Characteristic,
    listener: Arc<OnceLock<Touch>>,
}

impl Mission {
    pub(super) fn listen(
        &self,
        device: DeviceId,
        feature_index: u32,
        sender: Sender<Event>,
    ) -> Result<InputInfo, String> {
        let touch = Touch {
            device,
            feature_index,
            sender,
        };
        let descriptor = touch.descriptor();
        self.listener
            .set(touch)
            .map_err(|_| "Touch listener already active")?;
        Ok(descriptor)
    }

    fn silence_packet(properties: CharPropFlags) -> Result<(&'static [u8], WriteType), String> {
        let mode = if properties.contains(CharPropFlags::WRITE_WITHOUT_RESPONSE) {
            WriteType::WithoutResponse
        } else if properties.contains(CharPropFlags::WRITE) {
            WriteType::WithResponse
        } else {
            return Err("Mission 2 command endpoint is not writable".into());
        };
        Ok((b"Vibrate:0;", mode))
    }

    // Buttplug deduplicates identical outputs, including stops. Issue one
    // fixed write for each idle suppression request independently of its cache.
    pub(super) async fn silence(&self) -> Result<(), String> {
        let (packet, mode) = Self::silence_packet(self.tx.properties)?;
        self.device
            .write(&self.tx, packet, mode)
            .await
            .map_err(|e| e.to_string())
    }
}

pub(super) async fn select(
    candidate: &Candidate,
    model: ModelCheck,
) -> Result<(Found, Peripheral), String> {
    if Candidate::ble(&candidate.address, &candidate.name).as_ref() != Some(candidate) {
        return Err("Invalid Bluetooth identity".into());
    }
    for adapter in adapters().await? {
        let devices = adapter.peripherals().await.map_err(|e| e.to_string())?;
        let Some(device) = devices.into_iter().find(|p| path(p) == candidate.address) else {
            continue;
        };
        let props = device
            .properties()
            .await
            .map_err(|e| e.to_string())?
            .ok_or("Bluetooth advertisement unavailable")?;
        let (name, spec) = advertisement(props).ok_or("No matching Buttplug profile")?;
        let creator = Box::new(Selected {
            name: name.clone(),
            model,
            adapter,
            device: device.clone(),
            spec,
        });
        return Ok((
            Found::DeviceFound {
                name,
                address: format!("{:?}", device.id()),
                creator,
            },
            device,
        ));
    }
    Err("Selected Bluetooth device is not visible on its adapter".into())
}

#[derive(Clone, Debug)]
struct Selected {
    name: String,
    model: ModelCheck,
    adapter: Adapter,
    device: Peripheral,
    spec: BluetoothLESpecifier,
}

fn error(e: btleplug::Error) -> ButtplugDeviceError {
    ButtplugDeviceError::DeviceConnectionError(e.to_string())
}

#[async_trait]
impl HardwareConnector for Selected {
    fn specifier(&self) -> Spec {
        Spec::BluetoothLE(self.spec.clone())
    }

    async fn connect(&mut self) -> Result<Box<dyn HardwareSpecializer>, ButtplugDeviceError> {
        if !self.device.is_connected().await.map_err(error)? {
            self.device.connect().await.map_err(error)?;
        }
        // Already-connected BlueZ devices need their local characteristic
        // cache populated too, even though no connect call was necessary.
        self.device.discover_services().await.map_err(error)?;
        Ok(Box::new(self.clone()))
    }
}

#[async_trait]
impl HardwareSpecializer for Selected {
    async fn specialize(&mut self, specs: &[Spec]) -> Result<Hardware, ButtplugDeviceError> {
        let mut endpoints = HashMap::new();
        let mut uuid_map = HashMap::new();
        let services = self.device.services();
        let hardware_name = self
            .model
            .hardware_name(&self.name, services.iter().map(|s| s.uuid))?;
        for spec in specs {
            let Spec::BluetoothLE(ble) = spec else {
                continue;
            };
            if *ble != self.spec {
                continue;
            }
            for service in &services {
                let Some(mapping) = ble.services().get(&service.uuid) else {
                    continue;
                };
                for (&endpoint, uuid) in mapping {
                    if let Some(chr) = service.characteristics.iter().find(|c| c.uuid == *uuid) {
                        endpoints.insert(endpoint, chr.clone());
                        uuid_map.insert(*uuid, endpoint);
                    }
                }
            }
        }
        if !endpoints
            .keys()
            .any(|ep| !matches!(ep, Endpoint::RxBLEBattery | Endpoint::RxBLEModel))
        {
            return Err(ButtplugDeviceError::DeviceConnectionError(
                "Selected device lacks the profile's GATT characteristics".into(),
            ));
        }
        let keys: Vec<_> = endpoints.keys().copied().collect();
        let mut notifications = self.device.notifications().await.map_err(error)?;
        if self.model.expected.get() == Some(&"CA")
            && let (Some(rx), Some(tx)) =
                (endpoints.get(&Endpoint::Rx), endpoints.get(&Endpoint::Tx))
            && rx.service_uuid == CA_SERVICE
            && rx.uuid == CA_RX
            && tx.service_uuid == CA_SERVICE
            && tx.uuid == CA_TX
        {
            let listener = Arc::new(OnceLock::new());
            self.model
                .mission
                .set(Mission {
                    device: self.device.clone(),
                    tx: tx.clone(),
                    listener: listener.clone(),
                })
                .map_err(|_| {
                    ButtplugDeviceError::DeviceConnectionError(
                        "Duplicate Mission 2 endpoint".into(),
                    )
                })?;
            notifications = Box::pin(
                notifications
                    .filter_map(move |packet| std::future::ready(filter_mode(&listener, packet))),
            );
        }
        let hardware = BtlePlugHardware::new(
            self.device.clone(),
            &self.name,
            self.adapter.events().await.map_err(error)?,
            notifications,
            endpoints,
            uuid_map,
        );
        Ok(Hardware::new(
            hardware_name,
            &format!("{:?}", self.device.id()),
            &keys,
            &Some(Duration::from_millis(75)),
            false,
            Box::new(hardware),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(bytes: &[u8]) -> ValueNotification {
        ValueNotification {
            service_uuid: CA_SERVICE,
            uuid: CA_RX,
            value: bytes.to_vec(),
        }
    }

    #[test]
    fn mission_suppression_is_zero_only_even_when_repeated() {
        for (properties, mode) in [
            (CharPropFlags::WRITE, WriteType::WithResponse),
            (
                CharPropFlags::WRITE_WITHOUT_RESPONSE,
                WriteType::WithoutResponse,
            ),
            (
                CharPropFlags::WRITE | CharPropFlags::WRITE_WITHOUT_RESPONSE,
                WriteType::WithoutResponse,
            ),
        ] {
            for _ in 0..2 {
                assert_eq!(
                    Mission::silence_packet(properties).unwrap(),
                    (b"Vibrate:0;".as_slice(), mode)
                );
            }
        }
        assert!(Mission::silence_packet(CharPropFlags::NOTIFY).is_err());
    }

    #[test]
    fn mission_modes_require_strict_framing_and_a_verified_listener() {
        let listener = OnceLock::new();
        assert!(filter_mode(&listener, notification(b"TouchMode:2;")).is_none());
        let (sender, mut rx) = tokio::sync::mpsc::channel(2);
        let device = DeviceId {
            id: "test".into(),
            generation: 7,
        };
        let touch = Touch {
            device: device.clone(),
            feature_index: 3,
            sender,
        };
        assert_eq!(
            touch.descriptor(),
            InputInfo {
                feature_index: 3,
                kind: "TouchMode".into(),
                description: "Touch controls".into(),
                min: 0,
                max: 5,
            }
        );
        listener.set(touch).unwrap();
        assert!(rx.try_recv().is_err());
        for mode in [0, 1, 2, 3, 5, 5] {
            for frame in [
                format!("TouchMode{mode}"),
                format!("TouchMode:{mode}"),
                format!("TouchMode{mode};"),
                format!(" \0TouchMode:{mode};\r\n\0"),
            ] {
                assert!(filter_mode(&listener, notification(frame.as_bytes())).is_none());
                assert_eq!(
                    rx.try_recv().unwrap(),
                    Event::Input {
                        device: device.clone(),
                        feature_index: 3,
                        kind: "TouchMode".into(),
                        values: vec![mode],
                    }
                );
            }
        }
        for invalid in [
            "", ":", ":4;", "6;", "00;", " 1", "1 ;", "1;;", "::3;", "1;OK;", "1\x002",
        ] {
            let frame = format!("TouchMode{invalid}");
            assert!(filter_mode(&listener, notification(frame.as_bytes())).is_none());
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn mission_filter_preserves_other_replies_and_endpoints() {
        let listener = OnceLock::new();
        for data in [
            "OK;",
            "CA:15:test;",
            "72;",
            "s35;",
            "touchmode1;",
            "xTouchMode:1;",
        ] {
            let packet = notification(data.as_bytes());
            assert_eq!(filter_mode(&listener, packet.clone()), Some(packet));
        }
        let mode = notification(b"TouchMode:1;");
        for packet in [
            ValueNotification {
                uuid: CA_TX,
                ..mode.clone()
            },
            ValueNotification {
                service_uuid: uuid::Uuid::nil(),
                ..mode
            },
        ] {
            assert_eq!(filter_mode(&listener, packet.clone()), Some(packet));
        }
    }
    #[test]
    fn require_real_model_read_for_known_lovense_services() {
        for (name, prefix, code) in [
            ("LVS-B12", "4241", "BA"),
            ("LVS-C15", "4341", "CA"),
            ("LVS-R01", "5230", "R"),
            ("LVS-EL01", "454c", "EL"),
            ("LVS-N01", "4e30", "N"),
            ("LVS-Z5X301", "5a30", "Z"),
        ] {
            let check = ModelCheck::default();
            let uuid = format!("{prefix}0001-0023-4bd4-bbd5-a6920e4c5653")
                .parse()
                .unwrap();
            assert_eq!(
                check.clone().hardware_name(name, [uuid]).unwrap(),
                "Lovense"
            );
            assert!(check.verify("lovense", Some(code)).is_ok());
            for invalid in [None, Some("lovense"), Some("B"), Some("C")] {
                assert!(check.verify("lovense", invalid).is_err());
            }
            assert!(check.verify("other", Some(code)).is_err());
        }
    }

    #[test]
    fn unrelated_services_leave_identification_intact_but_conflicts_fail() {
        let check = ModelCheck::default();
        let battery = "0000180f-0000-1000-8000-00805f9b34fb".parse().unwrap();
        assert_eq!(check.hardware_name("other", [battery]).unwrap(), "other");
        assert!(check.verify("other", None).is_ok());
        let services = [
            "42410001-0023-4bd4-bbd5-a6920e4c5653".parse().unwrap(),
            "43410001-0023-4bd4-bbd5-a6920e4c5653".parse().unwrap(),
        ];
        assert!(check.hardware_name("LVS-B12", services).is_err());
    }

    #[test]
    fn exact_bluez_identity_includes_adapter() {
        let c = Candidate::ble("/org/bluez/hci3/dev_AA_02_03_04_B6_FF", "LVS-B12").unwrap();
        assert_eq!(c.id, "ble:hci3:AA:02:03:04:B6:FF");
        assert_ne!(
            c.id,
            Candidate::ble("/org/bluez/hci0/dev_AA_02_03_04_B6_FF", "LVS-B12")
                .unwrap()
                .id
        );
        for bad in [
            "AA:02:03:04:B6:FF",
            "/org/bluez/hci0/dev_00_00_00_00_00_AG",
            "/org/bluez/hci/dev_00_00_00_00_00_00",
            "/org/bluez/hci0/dev_00_00_00_00_00_00/service0001",
        ] {
            assert!(Candidate::ble(bad, "LVS-N01").is_none());
        }
    }
    #[test]
    fn candidates_require_a_profile() {
        assert!(ble_candidate("LVS-N01", &[]));
        assert!(ble_candidate(
            "",
            &["43410001-0023-4bd4-bbd5-a6920e4c5653".into()]
        ));
        assert!(!ble_candidate(
            "Keyboard",
            &["00001812-0000-1000-8000-00805f9b34fb".into()]
        ));
    }
}
