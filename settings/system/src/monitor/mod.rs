use settings_core::*;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CStr, c_char, c_int, c_void},
    fs,
    io::Read,
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

type Handle = *mut c_void;
const MAX_OUTPUT: u64 = 512 * 1024;
static DDC: Mutex<()> = Mutex::new(());

#[repr(C)]
struct Record {
    index: c_int,
    usb: c_int,
    device: c_int,
    product: u16,
    major: u8,
    minor: u8,
    edid: [u8; 128],
    manufacturer: [u8; 4],
    model: [u8; 14],
    serial: [u8; 14],
    connector: [u8; 32],
}

#[repr(C)]
struct Metadata {
    flags: u16,
    count: u8,
    values: [u8; 255],
    name: [u8; 96],
    description: [u8; 256],
    choices: [[u8; 64]; 255],
}

unsafe extern "C" {
    fn monitor_init(mst: c_int) -> c_int;
    fn monitor_count() -> c_int;
    fn monitor_info(index: c_int, record: *mut Record) -> c_int;
    fn monitor_open(index: c_int, handle: *mut Handle) -> c_int;
    fn monitor_close(handle: Handle);
    fn monitor_capabilities(handle: Handle, raw: *mut u8, size: usize, codes: *mut u8) -> c_int;
    fn monitor_metadata(index: c_int, code: u8, metadata: *mut Metadata) -> c_int;
    fn monitor_read(handle: Handle, code: u8, value: *mut u16, max: *mut u16) -> c_int;
    fn monitor_table(handle: Handle, code: u8, bytes: *mut u8, size: usize) -> c_int;
    fn monitor_write(handle: Handle, code: u8, value: u16) -> c_int;
    fn monitor_error(status: c_int) -> *const c_char;
}

pub fn request(request: &MonitorRequest) -> Result<serde_json::Value> {
    let _guard = DDC
        .lock()
        .map_err(|_| crate::mark("Monitor worker is unavailable"))?;
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    let input = serde_json::to_string(request).map_err(|e| e.to_string())?;
    let mut child = Command::new(executable)
        .arg("--monitor-worker")
        .arg(input)
        .env("HOME", "/root")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let pipe = child
        .stdout
        .take()
        .ok_or(crate::mark("Missing monitor worker output"))?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.take(MAX_OUTPUT + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let started = Instant::now();
    let deadline = if matches!(request, MonitorRequest::Restore { .. }) {
        45
    } else {
        22
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = reader
                    .join()
                    .map_err(|_| crate::mark("Monitor worker output failed"))?
                    .map_err(|e| e.to_string())?;
                if !status.success() || output.len() as u64 > MAX_OUTPUT {
                    return Err(crate::mark("Monitor worker failed").into());
                }
                return serde_json::from_slice::<Result<serde_json::Value>>(&output)
                    .map_err(|_| crate::mark("Invalid monitor worker response").to_string())?;
            }
            Ok(None) if started.elapsed() < Duration::from_secs(deadline) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            outcome => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(outcome.err().map_or_else(
                    || crate::mark("The monitor did not respond in time").into(),
                    |e| e.to_string(),
                ));
            }
        }
    }
}

pub fn worker(input: &str) -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(crate::mark("Monitor hardware access requires root").into());
    }
    let request =
        serde_json::from_str(input).map_err(|_| crate::mark("Invalid monitor request"))?;
    let result = run(request);
    println!(
        "{}",
        serde_json::to_string(&result).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn checked(status: c_int) -> Result<()> {
    if status == 0 {
        return Ok(());
    }
    let message = unsafe { monitor_error(status) };
    if message.is_null() {
        return Err(crate::mark("Monitor operation failed ({status})")
            .replace("{status}", &status.to_string())
            .into());
    }
    Err(unsafe { CStr::from_ptr(message) }
        .to_string_lossy()
        .into_owned())
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.split(|b| *b == 0).next().unwrap_or_default())
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .collect()
}

fn descriptor(edid: &[u8], tag: u8) -> String {
    edid.get(54..126)
        .into_iter()
        .flat_map(|data| data.chunks_exact(18))
        .find(|data| data[..5] == [0, 0, 0, tag, 0])
        .map(|data| text(&data[5..]))
        .unwrap_or_default()
}

struct Connector {
    name: String,
    edid: Vec<u8>,
    bus: Option<String>,
}

fn connectors() -> Vec<Connector> {
    fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if fs::read_to_string(path.join("status")).ok()?.trim() != "connected" {
                return None;
            }
            let edid = fs::read(path.join("edid")).ok()?;
            let bus = path
                .join("ddc")
                .canonicalize()
                .ok()
                .and_then(|path| path.file_name()?.to_str().map(str::to_owned));
            Some(Connector {
                name: entry.file_name().to_string_lossy().into_owned(),
                edid,
                bus,
            })
        })
        .collect()
}

fn serial_match(left: &[u8], right: &[u8]) -> bool {
    if left.get(8..10).is_none() || left.get(8..10) != right.get(8..10) {
        return false;
    }
    let model = descriptor(left, 0xfc);
    let serial = descriptor(left, 0xff);
    !model.is_empty()
        && !serial.is_empty()
        && !serial.chars().all(|c| matches!(c, '0' | ' ' | '-'))
        && model == descriptor(right, 0xfc)
        && serial == descriptor(right, 0xff)
}

fn connector_name(record: &Record, all: &[Record], connectors: &[Connector]) -> Option<String> {
    let library = text(&record.connector);
    let bus = format!("i2c-{}", record.device);
    let unique = |predicate: &dyn Fn(&Connector) -> bool| {
        let mut matches = connectors.iter().filter(|entry| predicate(entry));
        let found = matches.next()?;
        matches.next().is_none().then(|| found.name.clone())
    };
    unique(&|entry| entry.name == library)
        .or_else(|| {
            if record.usb == 0 {
                unique(&|entry| entry.bus.as_deref() == Some(&bus))
            } else {
                None
            }
        })
        .or_else(|| {
            (all.iter().filter(|other| other.edid == record.edid).count() == 1)
                .then(|| unique(&|entry| entry.edid.get(..128) == Some(&record.edid)))
                .flatten()
        })
        .or_else(|| {
            (all.iter()
                .filter(|other| serial_match(&record.edid, &other.edid))
                .count()
                == 1)
                .then(|| unique(&|entry| serial_match(&record.edid, &entry.edid)))
                .flatten()
        })
}

struct Monitor {
    index: c_int,
    info: MonitorInfo,
}

struct Display(Handle);
impl Drop for Display {
    fn drop(&mut self) {
        unsafe { monitor_close(self.0) };
    }
}

impl Monitor {
    fn open(&self) -> Result<Display> {
        let mut handle = std::ptr::null_mut();
        checked(unsafe { monitor_open(self.index, &mut handle) })?;
        Ok(Display(handle))
    }

    fn metadata(&self, code: u8) -> Metadata {
        let mut metadata: Metadata = unsafe { std::mem::zeroed() };
        unsafe { monitor_metadata(self.index, code, &mut metadata) };
        metadata
    }

    fn feature(
        &self,
        display: &Display,
        code: u8,
        advertised: bool,
        probe: bool,
    ) -> MonitorFeature {
        const READABLE: u16 = 0x0500;
        const WRITABLE: u16 = 0x0300;
        let metadata = self.metadata(code);
        let flags = metadata.flags;
        let kind = if flags & 0x0080 != 0 {
            MonitorFeatureKind::Range
        } else if flags & 0x0020 != 0 && metadata.count != 0 {
            MonitorFeatureKind::Choice
        } else if matches!(code, 0x04 | 0x05 | 0x06 | 0x08) && flags & 0x0200 != 0 {
            MonitorFeatureKind::Action
        } else if flags & 0x0006 != 0 {
            MonitorFeatureKind::Table
        } else {
            MonitorFeatureKind::Raw
        };
        let mut name = text(&metadata.name);
        if name.is_empty() {
            name = format!("VCP 0x{code:02X}");
        }
        let readable = flags == 0 || flags & READABLE != 0;
        let mut feature = MonitorFeature {
            code,
            name,
            description: text(&metadata.description),
            readable,
            writable: flags & WRITABLE != 0
                && !matches!(kind, MonitorFeatureKind::Raw | MonitorFeatureKind::Table)
                && !(0xe0..=0xff).contains(&code),
            advertised,
            kind,
            value: None,
            maximum: None,
            text: None,
            available: advertised,
            choices: metadata
                .values
                .iter()
                .zip(metadata.choices.iter())
                .take(metadata.count as usize)
                .map(|(value, label)| (u16::from(*value), text(label)))
                .collect(),
        };
        if probe && readable {
            if kind == MonitorFeatureKind::Table {
                let mut bytes = [0; 4096];
                let count =
                    unsafe { monitor_table(display.0, code, bytes.as_mut_ptr(), bytes.len()) };
                feature.available = count >= 0;
                if count >= 0 {
                    feature.text = Some(hex(&bytes[..count as usize]));
                }
            } else {
                match read(display, code) {
                    Ok((value, maximum)) => {
                        feature.available = true;
                        feature.value = Some(if kind == MonitorFeatureKind::Choice {
                            value & 255
                        } else {
                            value
                        });
                        feature.maximum = Some(maximum);
                        if kind == MonitorFeatureKind::Raw {
                            feature.text = Some(format!("0x{value:04X} (maximum 0x{maximum:04X})"));
                        }
                        if kind == MonitorFeatureKind::Range && (maximum == 0 || value > maximum) {
                            feature.writable = false;
                            feature.text = Some(format!(
                                "The monitor returned {value} with maximum {maximum}"
                            ));
                        }
                    }
                    Err(reason) => {
                        feature.available = false;
                        feature.writable = false;
                        feature.text = Some(reason);
                    }
                }
            }
        }
        feature
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for byte in bytes {
        let _ = write!(result, "{byte:02x}");
    }
    result
}

fn read(display: &Display, code: u8) -> Result<(u16, u16)> {
    let (mut value, mut max) = (0, 0);
    checked(unsafe { monitor_read(display.0, code, &mut value, &mut max) })?;
    Ok((value, max))
}

fn brightness(display: &Display) -> Result<(u16, u16)> {
    let (value, max) = read(display, 0x10)?;
    if max == 0 || value > max {
        return Err(crate::mark("The monitor returned an invalid brightness range").into());
    }
    Ok((value, max))
}

const COMMON: &[u8] = &[
    0x10, 0x12, 0x14, 0x16, 0x18, 0x1a, 0x60, 0x62, 0x87, 0xc9, 0xd6, 0xdf,
];
const PROFILE: &[u8] = &[0x10, 0x12, 0x14, 0x16, 0x18, 0x1a, 0x6c, 0x6e, 0x70, 0x87];

struct Capabilities {
    raw: String,
    features: BTreeMap<u8, Vec<u16>>,
    warning: Option<String>,
}

// Some monitors advertise valid VCP entries before the first malformed
// token. Recover complete entries only, leaving unparsed data in diagnostics.
fn advertised_features(raw: &str) -> BTreeMap<u8, Vec<u16>> {
    fn code(value: &str) -> Option<u8> {
        (value.len() == 2)
            .then(|| u8::from_str_radix(value, 16).ok())
            .flatten()
    }
    let mut features = BTreeMap::new();
    let Some((_, mut rest)) = raw.split_once("vcp(") else {
        return features;
    };
    loop {
        rest = rest.trim_start();
        let end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '(' || c == ')')
            .unwrap_or(rest.len());
        let Some(feature) = code(&rest[..end]) else {
            break;
        };
        rest = rest[end..].trim_start();
        let values = if let Some(after) = rest.strip_prefix('(') {
            let Some((values, next)) = after.split_once(')') else {
                break;
            };
            let Some(values) = values
                .split_whitespace()
                .map(code)
                .collect::<Option<Vec<_>>>()
            else {
                break;
            };
            rest = next;
            values.into_iter().map(u16::from).collect()
        } else {
            Vec::new()
        };
        features.insert(feature, values);
    }
    features
}

fn capabilities(display: &Display) -> Capabilities {
    let mut raw = [0; 16384];
    let mut codes = [0; 256];
    let result =
        unsafe { monitor_capabilities(display.0, raw.as_mut_ptr(), raw.len(), codes.as_mut_ptr()) };
    let raw = text(&raw);
    let mut features = advertised_features(&raw);
    for (code, flag) in codes.into_iter().enumerate() {
        if flag != 0 {
            features.entry(code as u8).or_default();
        }
    }
    let warning = (result != 0).then(|| crate::mark("The monitor did not return a complete capabilities list. Common controls are checked directly.").into());
    Capabilities {
        raw,
        features,
        warning,
    }
}

fn describe(
    monitor: &Monitor,
    display: &Display,
    code: u8,
    caps: &Capabilities,
    probe: bool,
) -> MonitorFeature {
    let advertised = caps.features.get(&code);
    let mut feature = monitor.feature(display, code, advertised.is_some(), probe);
    if feature.kind == MonitorFeatureKind::Choice
        && feature
            .value
            .is_some_and(|value| !feature.choices.iter().any(|(known, _)| *known == value))
        && advertised.is_none_or(|values| values.is_empty())
    {
        feature.writable = false;
    }
    if feature.kind == MonitorFeatureKind::Choice
        && let Some(values) = advertised.filter(|values| !values.is_empty())
    {
        feature.choices.retain(|(value, _)| values.contains(value));
        feature.writable &= !feature.choices.is_empty();
    }
    feature
}

fn set(
    monitor: &Monitor,
    display: &Display,
    code: u8,
    value: u16,
    caps: &Capabilities,
) -> Result<()> {
    let feature = describe(monitor, display, code, caps, true);
    if !feature.writable
        || (!feature.available && !matches!(feature.kind, MonitorFeatureKind::Action))
    {
        return Err(
            crate::mark("The monitor does not expose a writable control for this feature").into(),
        );
    }
    validate_value(&feature, value)?;
    checked(unsafe { monitor_write(display.0, code, value) })?;
    if feature.readable && !matches!(code, 0x60 | 0xd6) {
        let (actual, _) = read(display, code)?;
        let actual = if feature.kind == MonitorFeatureKind::Choice {
            actual & 255
        } else {
            actual
        };
        if actual != value {
            return Err(crate::mark("The monitor reported {actual} after the write")
                .replace("{actual}", &actual.to_string())
                .into());
        }
    }
    Ok(())
}

fn validate_value(feature: &MonitorFeature, value: u16) -> Result<()> {
    use MonitorFeatureKind::*;
    let valid = match feature.kind {
        Range => feature.maximum.is_some_and(|max| max > 0 && value <= max),
        Choice => feature.choices.iter().any(|(code, _)| *code == value),
        Action => feature.advertised && value == 1,
        Raw | Table => false,
    };
    if valid {
        Ok(())
    } else {
        Err(crate::mark("Value is outside the supported monitor control range").into())
    }
}

fn has_mst_adapter(root: &std::path::Path) -> bool {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            fs::read_to_string(entry.path().join("name")).is_ok_and(|name| name.trim() == "DPMST")
        })
}

fn inventory_monitors(mst: bool) -> Result<Vec<Monitor>> {
    checked(unsafe { monitor_init(mst.into()) })?;
    let records: Vec<_> = (0..unsafe { monitor_count() })
        .take(24)
        .filter_map(|index| {
            let mut record: Record = unsafe { std::mem::zeroed() };
            (unsafe { monitor_info(index, &mut record) } == 0 && record.device >= 0)
                .then_some(record)
        })
        .collect();
    let connectors = connectors();
    Ok(records
        .iter()
        .map(|record| {
            let (transport, prefix) = if record.usb != 0 {
                ("usb", "/dev/usb/hiddev")
            } else {
                ("i2c", "/dev/i2c-")
            };
            let fingerprint = format!("{:x}", Sha256::digest(record.edid));
            let id = format!("ddc:{transport}:{}:{fingerprint}", record.device);
            Monitor {
                index: record.index,
                info: MonitorInfo {
                    id,
                    fingerprint,
                    manufacturer: text(&record.manufacturer),
                    model: text(&record.model),
                    serial: text(&record.serial),
                    device: format!("{prefix}{}", record.device),
                    connector: connector_name(record, &records, &connectors),
                    product: record.product,
                    mccs: format!("{}.{}", record.major, record.minor),
                },
            }
        })
        .collect())
}

pub fn inventory() -> Result<MonitorInventory> {
    serde_json::from_value(request(&MonitorRequest::Inventory {})?).map_err(|e| e.to_string())
}

pub fn adjust(id: &str, percent: f64) -> Result<serde_json::Value> {
    settings_core::validate::percent(percent)?;
    // The internal request is carried through the same bounded worker as discovery.
    request(&MonitorRequest::Brightness {
        id: id.into(),
        percent,
    })
}

fn run(request: MonitorRequest) -> Result<serde_json::Value> {
    use MonitorRequest::*;
    // Each operation uses a new worker. Use the same discovery options for
    // reads and writes, including after a hub has been disconnected.
    let mst = has_mst_adapter(std::path::Path::new("/sys/class/i2c-dev"));
    let monitors = inventory_monitors(mst)?;
    if matches!(request, Inventory {}) {
        let mut inventory = MonitorInventory {
            monitors: Vec::new(),
            brightness: Vec::new(),
            status: String::new(),
        };
        if mst && monitors.is_empty() && connectors().iter().any(|c| c.name.contains("-DP-")) {
            inventory.status = crate::mark(
                "No DDC/CI response over DisplayPort MST. Check the monitor’s DDC/CI setting or try a direct connection.",
            ).into();
        }
        for monitor in monitors {
            match monitor.open().and_then(|display| brightness(&display)) {
                Ok((value, max)) => inventory.brightness.push(settings_core::Brightness {
                    id: monitor.info.id.clone(),
                    name: monitor
                        .info
                        .connector
                        .clone()
                        .unwrap_or_else(|| monitor.info.device.clone()),
                    model: (!monitor.info.model.is_empty()).then(|| monitor.info.model.clone()),
                    percent: f64::from(value) / f64::from(max) * 100.,
                    ddc: true,
                }),
                Err(reason) => inventory.status = format!("{}: {reason}", monitor.info.label()),
            }
            inventory.monitors.push(monitor.info);
        }
        return serde_json::to_value(inventory).map_err(|e| e.to_string());
    }
    let id = match &request {
        Inventory {} => unreachable!(),
        Details { id }
        | Read { id, .. }
        | Set { id, .. }
        | Export { id }
        | Restore { id, .. }
        | Brightness { id, .. } => id,
    };
    let monitor = monitors
        .into_iter()
        .find(|monitor| &monitor.info.id == id)
        .ok_or(crate::mark(
            "The monitor disconnected or its identity changed",
        ))?;
    let display = monitor.open()?;
    let value = match request {
        Inventory {} => unreachable!(),
        Brightness { percent, .. } => {
            settings_core::validate::percent(percent)?;
            let (_, max) = brightness(&display)?;
            let target = (percent * f64::from(max) / 100.).round() as u16;
            checked(unsafe { monitor_write(display.0, 0x10, target.clamp(1, max)) })?;
            let (current, max) = brightness(&display)?;
            if current != target.clamp(1, max) {
                return Err(
                    crate::mark("The monitor did not apply the requested brightness").into(),
                );
            }
            return Ok(serde_json::json!({"percent": f64::from(current) * 100. / f64::from(max)}));
        }
        Details { .. } => {
            let caps = capabilities(&display);
            let mut codes: BTreeSet<u8> = caps.features.keys().copied().collect();
            codes.extend(COMMON);
            let features = codes
                .into_iter()
                .map(|code| describe(&monitor, &display, code, &caps, COMMON.contains(&code)))
                .collect();
            serde_json::to_value(MonitorDetails {
                monitor: monitor.info,
                features,
                capabilities: caps.raw,
                warning: caps.warning,
            })
        }
        Read { code, .. } => {
            let caps = capabilities(&display);
            serde_json::to_value(describe(&monitor, &display, code, &caps, true))
        }
        Set { code, value, .. } => {
            let caps = capabilities(&display);
            set(&monitor, &display, code, value, &caps)?;
            Ok(serde_json::json!({"ok":true}))
        }
        Export { .. } => {
            let caps = capabilities(&display);
            let values = PROFILE
                .iter()
                .filter_map(|code| {
                    let feature = describe(&monitor, &display, *code, &caps, true);
                    let value = feature.value?;
                    (feature.writable && validate_value(&feature, value).is_ok())
                        .then_some(MonitorProfileValue { code: *code, value })
                })
                .collect::<Vec<_>>();
            serde_json::to_value(MonitorProfile {
                version: 1,
                fingerprint: monitor.info.fingerprint,
                values,
            })
        }
        Restore { profile, .. } => {
            if profile.version != 1
                || profile.fingerprint != monitor.info.fingerprint
                || profile.values.is_empty()
            {
                return Err(crate::mark("This profile does not match the selected display").into());
            }
            let caps = capabilities(&display);
            let mut seen = BTreeSet::new();
            for entry in &profile.values {
                let MonitorProfileValue { code, value } = *entry;
                if !seen.insert(code) {
                    return Err(
                        crate::mark("The profile contains a duplicate monitor feature").into(),
                    );
                }
                if !PROFILE.contains(&code) {
                    return Err(crate::mark(
                        "The profile contains a feature that cannot be restored",
                    )
                    .into());
                }
                let feature = describe(&monitor, &display, code, &caps, true);
                if !feature.writable || !feature.available {
                    return Err(crate::mark("VCP {code} is unavailable")
                        .replace("{code}", &format!("0x{code:02X}"))
                        .into());
                }
                validate_value(&feature, value)?;
            }
            let mut result = MonitorProfileResult {
                applied: Vec::new(),
                failure: None,
            };
            for MonitorProfileValue { code, value } in profile.values {
                match set(&monitor, &display, code, value, &caps) {
                    Ok(()) => result.applied.push(code),
                    Err(error) => {
                        result.failure = Some(format!("VCP 0x{code:02X}: {error}"));
                        break;
                    }
                }
            }
            serde_json::to_value(result)
        }
    };
    value.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mst_detection_tracks_adapter_hotplug() {
        let root = std::env::temp_dir().join(format!("uflinux-ddc-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let adapter = root.join("i2c-7");
        fs::create_dir(&adapter).unwrap();
        fs::write(adapter.join("name"), "AUX C/DDI C/PHY C\n").unwrap();
        assert!(!has_mst_adapter(&root));
        fs::write(adapter.join("name"), "DPMST\n").unwrap();
        assert!(has_mst_adapter(&root));
        fs::remove_dir_all(&root).unwrap();
        assert!(!has_mst_adapter(&root));
    }

    #[test]
    fn profile_restore_survives_nested_session_serialization() {
        let request = Action::System {
            operation: SystemAction::Monitor {
                monitor: MonitorRequest::Restore {
                    id: "ddc:i2c:3:edid".into(),
                    profile: MonitorProfile {
                        version: 1,
                        fingerprint: "edid".into(),
                        values: vec![MonitorProfileValue {
                            code: 0x12,
                            value: 40,
                        }],
                    },
                },
            },
        };
        let json = serde_json::to_string(&request).unwrap();
        let decoded: Action = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&decoded).unwrap(), json);
    }

    #[test]
    fn malformed_capabilities_keep_complete_monitor_features() {
        let caps =
            advertised_features("(prot(monitor)vcp(02 10 12 14(05 08) 60(11 0F) mccs_ver(2.2))");
        assert_eq!(caps[&0x60], vec![0x11, 0x0f]);
        assert!(caps.contains_key(&0x10));
        assert_eq!(caps[&0x14], vec![5, 8]);
        assert!(!advertised_features("(vcp(60(11 BAD) 10))").contains_key(&0x60));
    }

    #[test]
    fn mock_monitor_rejects_out_of_range_raw_and_unknown_choices() {
        let mut feature = MonitorFeature {
            code: 0x10,
            name: "Brightness".into(),
            description: String::new(),
            readable: true,
            writable: true,
            advertised: true,
            available: true,
            kind: MonitorFeatureKind::Range,
            value: Some(25),
            maximum: Some(50),
            text: None,
            choices: vec![],
        };
        assert!(validate_value(&feature, 26).is_ok());
        assert!(validate_value(&feature, 51).is_err());
        feature.kind = MonitorFeatureKind::Choice;
        feature.choices = vec![(15, "DisplayPort".into())];
        assert!(validate_value(&feature, 15).is_ok());
        assert!(validate_value(&feature, 17).is_err());
        feature.kind = MonitorFeatureKind::Table;
        assert!(validate_value(&feature, 15).is_err());
    }

    #[test]
    fn connector_matching_tolerates_product_codes_but_not_ambiguous_edids() {
        let mut record: Record = unsafe { std::mem::zeroed() };
        record.edid[8..12].copy_from_slice(&[0x4c, 0x2d, 0x17, 0x76]);
        record.edid[54..59].copy_from_slice(&[0, 0, 0, 0xfc, 0]);
        record.edid[59..68].copy_from_slice(b"LS27D60xU");
        record.edid[72..77].copy_from_slice(&[0, 0, 0, 0xff, 0]);
        record.edid[77..87].copy_from_slice(b"HK2L203948");
        let mut edid = record.edid.to_vec();
        edid[10] = 0x19;
        let mut connectors = vec![Connector {
            name: "card0-DP-2".into(),
            edid: edid.clone(),
            bus: None,
        }];
        assert_eq!(
            connector_name(&record, std::slice::from_ref(&record), &connectors).as_deref(),
            Some("card0-DP-2")
        );
        connectors.push(Connector {
            name: "card0-DP-3".into(),
            edid,
            bus: None,
        });
        assert!(connector_name(&record, std::slice::from_ref(&record), &connectors).is_none());
    }
}
