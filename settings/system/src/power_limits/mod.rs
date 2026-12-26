mod hwmon;
mod nvidia;
mod powercap;
mod ryzen_smu;

use settings_core::{
    Result, files,
    power_limits::{Kind, Limit, MICROWATTS_PER_WATT as WATT, Request, Status},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::PermissionsExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

static LOCK: Mutex<()> = Mutex::new(());
const ORIGINALS: &str = "/run/uflinux-power-limits.json";

enum Backend {
    Sysfs { path: PathBuf, tolerance_uw: u64 },
    Nvidia(String),
    RyzenSmu,
}

struct Device {
    limit: Limit,
    backend: Backend,
}

fn write_cap(file: &mut impl Write, value: u64) -> io::Result<()> {
    // Each sysfs write is a complete request. Formatting directly into the
    // file can send a second, invalid request containing just the newline.
    let request = format!("{value}\n");
    if file.write(request.as_bytes())? != request.len() {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "short power cap write",
        ));
    }
    Ok(())
}

impl Device {
    fn new(
        id: String,
        kind: Kind,
        name: String,
        current: u64,
        bounds: (u64, u64),
        default: Option<u64>,
        backend: Backend,
    ) -> Option<Self> {
        let minimum = bounds.0.max(1);
        let maximum = default.map_or(bounds.1, |value| bounds.1.min(value));
        if current == 0 || minimum >= maximum {
            return None;
        }
        Some(Self {
            limit: Limit {
                id,
                kind,
                name,
                current_uw: current,
                min_uw: minimum,
                max_uw: maximum,
                restore_uw: default,
                factory_default: default.is_some(),
            },
            backend,
        })
    }

    fn set(&self, value: u64) -> Result<u64> {
        let (actual, tolerance) = match &self.backend {
            Backend::Sysfs { path, tolerance_uw } => {
                OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(path)
                    .and_then(|mut file| write_cap(&mut file, value))
                    .map_err(|error| {
                        eprintln!(
                            "uflinux-settings-system: writing {}: {error}",
                            path.display()
                        );
                        crate::mark("The driver refused the power limit")
                    })?;
                (
                    number(path).ok_or(crate::mark("Could not read back the power limit"))?,
                    *tolerance_uw,
                )
            }
            Backend::Nvidia(uuid) => (nvidia::set(uuid, value)?, 10_000),
            Backend::RyzenSmu => (ryzen_smu::set(value)?, 1_000),
        };
        if actual == 0 || actual.abs_diff(value) > tolerance {
            return Err(crate::mark("The hardware did not keep the requested power limit").into());
        }
        Ok(actual)
    }
}

pub fn execute(request: Request) -> Result<Status> {
    let _guard = LOCK
        .lock()
        .map_err(|_| crate::mark("Power limits are busy"))?;
    run(request, Path::new("/sys"), Path::new(ORIGINALS))
}

fn run(request: Request, sys: &Path, originals_path: &Path) -> Result<Status> {
    let mut originals: BTreeMap<String, u64> = files::read_json(originals_path);
    let mut devices = inventory(sys, &originals);
    if let Request::Set { id, .. } | Request::Restore { id } = &request {
        let device = devices
            .iter_mut()
            .find(|device| &device.limit.id == id)
            .ok_or(crate::mark("This power limit is no longer available"))?;
        let limit = &device.limit;
        let value = match request {
            Request::Set { microwatts, .. } => microwatts,
            _ => limit
                .restore_uw
                .ok_or(crate::mark("There is no original power limit to restore"))?,
        };
        if !(limit.min_uw..=limit.max_uw).contains(&value) {
            return Err(
                crate::mark("The requested power limit is outside the adjustable range").into(),
            );
        }
        if value != limit.current_uw {
            if !limit.factory_default && !originals.contains_key(&limit.id) {
                originals.insert(limit.id.clone(), limit.current_uw);
                files::save_json(originals_path, &originals, 0o600)
                    .map_err(|_| crate::mark("Could not save the original power limit"))?;
            }
            let actual = device.set(value)?;
            device.limit.current_uw = actual;
            add_original(&mut device.limit, &originals);
        }
    }
    Ok(Status {
        limits: devices.into_iter().map(|device| device.limit).collect(),
        error: None,
    })
}

fn inventory(sys: &Path, originals: &BTreeMap<String, u64>) -> Vec<Device> {
    let mut devices = hwmon::discover(sys);
    devices.extend(powercap::discover(sys, originals));
    if !devices.iter().any(|device| device.limit.kind == Kind::Cpu)
        && let Some(device) = ryzen_smu::discover(sys, originals)
    {
        devices.push(device);
    }
    devices.extend(nvidia::discover(sys));
    for device in &mut devices {
        add_original(&mut device.limit, originals);
    }
    devices.sort_by(|a, b| {
        (&a.limit.kind, &a.limit.name, &a.limit.id).cmp(&(
            &b.limit.kind,
            &b.limit.name,
            &b.limit.id,
        ))
    });
    devices.dedup_by(|a, b| a.limit.id == b.limit.id);
    devices
}

fn add_original(limit: &mut Limit, originals: &BTreeMap<String, u64>) {
    if !limit.factory_default {
        limit.restore_uw = originals
            .get(&limit.id)
            .copied()
            .filter(|value| (limit.min_uw..=limit.max_uw).contains(value));
    }
}

fn number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn writable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o200 != 0)
}

fn entries(path: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
}

fn device_id(prefix: &str, path: &Path, channel: &str) -> String {
    let digest = Sha256::digest(path.as_os_str().as_encoded_bytes());
    format!("{prefix}:{digest:x}:{channel}")
}

fn watts(value: &str) -> Option<u64> {
    let (whole, fraction) = value.trim().split_once('.').unwrap_or((value.trim(), ""));
    let whole = whole.parse::<u64>().ok()?.checked_mul(WATT)?;
    if fraction.len() > 6 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let fraction_uw = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()? * 10u64.pow(6 - fraction.len() as u32)
    };
    whole.checked_add(fraction_uw)
}

/// Bounded output and deadline for the two fixed vendor tools. Drain while the
/// command runs so a large result cannot leave it blocked on a full pipe.
fn command(program: &Path, args: &[&str], smu: bool) -> Result<String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    if smu {
        // The sysfs driver is checked before invoking RyzenAdj. Also drop
        // access to /dev/mem from the child before it executes.
        unsafe {
            command.pre_exec(|| {
                const CAP_SYS_RAWIO: libc::c_ulong = 17;
                if libc::prctl(libc::PR_CAPBSET_DROP, CAP_SYS_RAWIO, 0, 0, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let failure = crate::mark("The power management tool failed");
    let mut child = command.spawn().map_err(|error| {
        eprintln!(
            "uflinux-settings-system: starting {}: {error}",
            program.display()
        );
        failure
    })?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let result = (|| {
        if unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(failure);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut output = Vec::new();
        loop {
            let status = child.try_wait().map_err(|_| failure)?;
            let eof = match (&mut stdout)
                .take(131_073 - output.len() as u64)
                .read_to_end(&mut output)
            {
                Ok(_) => true,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => false,
                Err(_) => return Err(failure),
            };
            if output.len() > 131_072 {
                return Err(failure);
            }
            if eof && let Some(status) = status {
                if !status.success() {
                    return Err(failure);
                }
                return String::from_utf8(output).map_err(|_| failure);
            }
            if Instant::now() >= deadline {
                return Err(crate::mark("The power management tool timed out"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result.map_err(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    pub(super) struct Fixture {
        pub path: PathBuf,
    }

    impl Fixture {
        pub fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "uflinux-power-limits-{}-{}",
                std::process::id(),
                files::unique()
            ));
            fs::create_dir(&path).unwrap();
            Self { path }
        }

        fn write(&self, relative: &str, value: &str) {
            let path = self.path.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, value).unwrap();
        }

        fn link(&self, class: &str, target: &str) {
            let path = self.path.join(class);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(self.path.join(target), path).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn sysfs_cap_is_one_complete_request() {
        #[derive(Default)]
        struct Capture(Vec<Vec<u8>>);
        impl Write for Capture {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                self.0.push(data.to_vec());
                Ok(data.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut cap = Capture::default();
        write_cap(&mut cap, 230 * WATT).unwrap();
        assert_eq!(cap.0, [b"230000000\n"]);
    }

    #[test]
    fn radeon_caps_use_device_and_revision_and_distinguish_matching_cards() {
        let root = Fixture::new();
        let ids: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            "731F,\tC0,\tOther revision\n731F,\tC1,\tAMD Radeon RX 5700 XT\n".to_owned()
        });
        for index in 1..=2 {
            let slot = format!("devices/pci0000:00/0000:0{index}:00.0");
            let hwmon = format!("{slot}/hwmon/hwmon{index}");
            root.write(&format!("{slot}/class"), "0x030000");
            root.write(&format!("{slot}/device"), "0x731f\n");
            root.write(&format!("{slot}/revision"), "0xc1\n");
            root.write(&format!("{hwmon}/name"), "amdgpu");
            root.write(&format!("{hwmon}/power1_cap"), "240000000");
            root.write(&format!("{hwmon}/power1_cap_min"), "120000000");
            root.write(&format!("{hwmon}/power1_cap_max"), "240000000");
            root.link(&format!("{hwmon}/device"), &slot);
            root.link(&format!("class/hwmon/hwmon{index}"), &hwmon);
            let cards = hwmon::discover_with_ids(&root.path, &ids);
            assert_eq!(cards.len(), index);
            if index == 1 {
                assert_eq!(cards[0].limit.name, "AMD Radeon RX 5700 XT");
            } else {
                assert_ne!(cards[0].limit.name, cards[1].limit.name);
                assert!(
                    cards
                        .iter()
                        .all(|c| c.limit.name.starts_with("AMD Radeon RX 5700 XT · 0000:0"))
                );
            }
        }
    }

    #[test]
    fn hwmon_exposes_bounded_caps_and_groups_apu_slow_ppt() {
        let root = Fixture::new();
        let base = "devices/pci0000:00/0000:01:00.0/hwmon/hwmon4";
        root.write(&format!("{base}/name"), "amdgpu");
        root.link("class/hwmon/hwmon4", base);
        for (channel, label) in [(1, "fastPPT"), (2, "slowPPT"), (3, "unused")] {
            root.write(&format!("{base}/power{channel}_label"), label);
            root.write(&format!("{base}/power{channel}_cap"), "18000000");
            root.write(&format!("{base}/power{channel}_cap_max"), "20000000");
            root.write(&format!("{base}/power{channel}_cap_default"), "16000000");
            if channel != 3 {
                root.write(&format!("{base}/power{channel}_cap_min"), "5000000");
            }
        }
        let devices = hwmon::discover(&root.path);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].limit.kind, Kind::Cpu);
        assert_eq!(devices[0].limit.max_uw, 16 * WATT);
        fs::set_permissions(
            root.path.join(format!("{base}/power2_cap")),
            fs::Permissions::from_mode(0o444),
        )
        .unwrap();
        assert!(hwmon::discover(&root.path).is_empty());
    }

    #[test]
    fn rapl_writes_only_the_long_term_limit_and_restores_the_original() {
        let root = Fixture::new();
        let base = "devices/virtual/powercap/intel-rapl/intel-rapl:0";
        root.write(&format!("{base}/name"), "package-0");
        root.write(&format!("{base}/enabled"), "1");
        root.write(&format!("{base}/constraint_0_name"), "short_term");
        root.write(&format!("{base}/constraint_0_power_limit_uw"), "50000000");
        root.write(&format!("{base}/constraint_1_name"), "long_term");
        root.write(&format!("{base}/constraint_1_power_limit_uw"), "25000000");
        root.link(
            "class/powercap/intel-rapl",
            "devices/virtual/powercap/intel-rapl",
        );
        root.link("class/powercap/intel-rapl:0", base);
        let originals = root.path.join("originals.json");
        let run = |request| super::run(request, &root.path, &originals);
        let status = run(Request::Status {}).unwrap();
        assert_eq!(status.limits.len(), 1);
        let limit = &status.limits[0];
        let id = limit.id.clone();
        assert_eq!(limit.min_uw, 12_500_000);
        assert_eq!(limit.restore_uw, None);
        assert!(!originals.exists());
        assert!(
            run(Request::Set {
                id: id.clone(),
                microwatts: 10 * WATT
            })
            .is_err()
        );

        let changed = run(Request::Set {
            id: id.clone(),
            microwatts: 15 * WATT,
        })
        .unwrap();
        assert_eq!(changed.limits[0].current_uw, 15 * WATT);
        assert_eq!(changed.limits[0].restore_uw, Some(25 * WATT));
        assert_eq!(
            number(
                &root
                    .path
                    .join(format!("{base}/constraint_0_power_limit_uw"))
            ),
            Some(50 * WATT)
        );
        let restored = run(Request::Restore { id: id.clone() }).unwrap();
        assert_eq!(restored.limits[0].current_uw, 25 * WATT);
        root.write(&format!("{base}/enabled"), "0");
        assert!(run(Request::Status {}).unwrap().limits.is_empty());
        root.write(&format!("{base}/enabled"), "1");
        fs::remove_file(
            root.path
                .join(format!("{base}/constraint_1_power_limit_uw")),
        )
        .unwrap();
        assert!(run(Request::Restore { id }).is_err());
    }
}
