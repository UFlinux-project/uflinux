use super::*;

// A PCI device ID alone can cover several Radeon models. libdrm's table
// distinguishes their revisions without opening the GPU or probing Vulkan.
fn amd_model<'a>(ids: &'a str, device: &Path) -> Option<&'a str> {
    let read = |key| {
        let value = fs::read_to_string(device.join(key)).ok()?;
        u16::from_str_radix(value.trim().trim_start_matches("0x"), 16).ok()
    };
    let id = read("device")?;
    let revision = read("revision")?;
    ids.lines().find_map(|line| {
        let mut fields = line.splitn(3, ',').map(str::trim);
        if u16::from_str_radix(fields.next()?, 16).ok()? != id
            || u16::from_str_radix(fields.next()?, 16).ok()? != revision
        {
            return None;
        }
        fields.next().filter(|name| !name.is_empty())
    })
}

pub fn discover(sys: &Path) -> Vec<Device> {
    static AMD_IDS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        fs::read_to_string("/usr/share/libdrm/amdgpu.ids").unwrap_or_default()
    });
    discover_with_ids(sys, &AMD_IDS)
}

pub(super) fn discover_with_ids(sys: &Path, ids: &std::sync::LazyLock<String>) -> Vec<Device> {
    let mut devices = Vec::new();
    for monitor in entries(&sys.join("class/hwmon")) {
        let Ok(path) = monitor.canonicalize() else {
            continue;
        };
        if !path.starts_with(sys.join("devices")) {
            continue;
        }
        let Some(name) = fs::read_to_string(monitor.join("name")).ok() else {
            continue;
        };
        let name = name.trim();
        let physical = monitor
            .join("device")
            .canonicalize()
            .ok()
            .filter(|device| device.starts_with(sys.join("devices")));
        let path = physical.as_deref().unwrap_or(&path);
        let class = fs::read_to_string(path.join("class")).unwrap_or_default();
        let driver = path.join("driver").read_link().ok();
        if driver
            .as_deref()
            .and_then(Path::file_name)
            .is_some_and(|driver| driver == "nvidia")
        {
            continue;
        }
        let has_slow_ppt = name == "amdgpu"
            && fs::read_to_string(monitor.join("power2_label"))
                .is_ok_and(|label| label.trim() == "slowPPT");
        for cap in entries(&monitor) {
            let Some(channel) = cap
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix("power")?.strip_suffix("_cap"))
                .filter(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
            else {
                continue;
            };
            if (has_slow_ppt && channel == "1") || !writable(&cap) {
                continue;
            }
            let read = |suffix| number(&monitor.join(format!("power{channel}_cap_{suffix}")));
            let (Some(current), Some(minimum), Some(maximum)) =
                (number(&cap), read("min"), read("max"))
            else {
                continue;
            };
            let kind = if has_slow_ppt && channel == "2" {
                Kind::Cpu
            } else if name == "amdgpu" || class.trim().starts_with("0x03") {
                Kind::Gpu
            } else {
                Kind::Other
            };
            let label = if kind == Kind::Cpu {
                "APU".into()
            } else if name == "amdgpu"
                && let Some(model) = amd_model(ids, path)
            {
                model.to_owned()
            } else if let Some(slot) = path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|_| kind == Kind::Gpu && class.trim().starts_with("0x03"))
            {
                format!("{name} · {slot}")
            } else {
                name.into()
            };
            let label = if channel == "1" || kind == Kind::Cpu {
                label
            } else {
                format!("{label} · {channel}")
            };
            let default =
                read("default").filter(|value| *value > 0 && (minimum..=maximum).contains(value));
            let Ok(cap) = cap.canonicalize() else {
                continue;
            };
            if !cap.starts_with(sys.join("devices")) {
                continue;
            }
            if let Some(device) = Device::new(
                device_id("hwmon", path, channel),
                kind,
                label,
                current,
                (minimum.max(WATT), maximum),
                default,
                Backend::Sysfs {
                    path: cap,
                    tolerance_uw: WATT - 1,
                },
            ) {
                devices.push(device);
            }
        }
    }
    // Keep identical cards distinguishable without adding a bus address to
    // every model name in the quick panel.
    let mut counts = BTreeMap::new();
    for device in &devices {
        if device.limit.kind == Kind::Gpu {
            *counts.entry(device.limit.name.clone()).or_insert(0) += 1;
        }
    }
    for device in &mut devices {
        if device.limit.kind == Kind::Gpu
            && counts[&device.limit.name] > 1
            && let Backend::Sysfs { path, .. } = &device.backend
            && let Some(slot) = path.ancestors().nth(3).and_then(Path::file_name)
        {
            device
                .limit
                .name
                .push_str(&format!(" · {}", slot.to_string_lossy()));
        }
    }
    devices
}
