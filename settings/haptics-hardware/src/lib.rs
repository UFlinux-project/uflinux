//! An in-process Buttplug client/server for explicitly selected peripherals.
//! Scanning does not pass candidates to the server. Only Connect does so.
//! No pairing, auto-reconnect, activation on reconnect or disk persistence.
//!
//! A session is unsuitable for passive diagnostics. Depending on the protocol,
//! Buttplug may send initialization or keepalive commands. Both our cleanup
//! and the server's own shutdown attempt to stop every registered output,
//! even if the caller only requested the battery level.
mod backend;
mod ble;
mod features;
mod wired;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

pub use ble::ble_candidate;

/// Profiles supported by the pinned serial backend, all using 8N1.
pub const SERIAL_PROFILES: &[(&str, u32)] = &[
    ("tcode-v03", 115200),
    ("nextlevelracing", 115200),
    ("kizuna", 19200),
    ("nobra", 19200),
];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub enum Transport {
    Ble,
    Usb,
    Serial,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub name: String,
    pub transport: Transport,
    /// BlueZ object path, USB dongle peer identifier, or serial device node.
    pub address: String,
    /// Required for serial ports. Never guess a protocol by sending probes.
    pub protocol: Option<String>,
}

impl Candidate {
    /// Build a reference without opening a device or asking BlueZ to scan.
    pub fn ble(path: &str, name: &str) -> Option<Self> {
        let (adapter, address) = path.strip_prefix("/org/bluez/")?.split_once("/dev_")?;
        let index = adapter.strip_prefix("hci")?;
        if index.is_empty()
            || !index.bytes().all(|b| b.is_ascii_digit())
            || address.len() != 17
            || address.split('_').count() != 6
            || !address
                .split('_')
                .all(|byte| byte.len() == 2 && byte.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return None;
        }
        let address = address.to_ascii_uppercase();
        Some(Self {
            id: format!("ble:{adapter}:{}", address.replace('_', ":")),
            name: name.into(),
            transport: Transport::Ble,
            address: format!("/org/bluez/{adapter}/dev_{address}"),
            protocol: None,
        })
    }
}

/// The generation is unique for each connection, even if a port or index is reused.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct DeviceId {
    pub id: String,
    pub generation: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: DeviceId,
    pub name: String,
    pub candidate: Candidate,
    pub outputs: Vec<OutputInfo>,
    pub inputs: Vec<InputInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutputInfo {
    pub feature_index: u32,
    pub kind: String,
    pub description: String,
    pub min: i32,
    pub max: i32,
    pub duration_ms: Option<(u32, u32)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct InputInfo {
    pub feature_index: u32,
    pub kind: String,
    pub description: String,
    pub min: i32,
    pub max: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Target {
    pub device: DeviceId,
    pub feature_index: u32,
    pub kind: String,
    /// Normalized 0..=1, or -1..=1 for bidirectional outputs.
    pub value: f64,
    pub duration_ms: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Request {
    Scan(Transport),
    StopScan,
    Connect(Candidate),
    Disconnect(String),
    Output(Target),
    Stop(DeviceId),
    /// Force a zero write on the selected Mission 2 even when the last
    /// output was zero. This does not disable programs in device firmware.
    SuppressPreset(DeviceId),
    StopAll,
    ReadBattery(DeviceId),
    Shutdown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Event {
    Discovered(Candidate),
    Scanning(Transport, bool),
    Connected(DeviceInfo),
    Disconnected(String),
    Input {
        device: DeviceId,
        feature_index: u32,
        kind: String,
        values: Vec<i32>,
    },
    Error {
        id: Option<String>,
        message: String,
    },
    ShutdownComplete,
}

/// Start on a Tokio runtime. No hardware is accessed until a request arrives.
/// Dropping the sender also requests an orderly stop and shutdown.
pub fn start() -> (UnboundedSender<Request>, UnboundedReceiver<Event>) {
    let (send, requests) = mpsc::unbounded_channel();
    let (events, receive) = mpsc::unbounded_channel();
    tokio::spawn(backend::run(requests, events));
    (send, receive)
}
