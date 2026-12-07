use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

mod translation;
pub use translation::translate;
pub mod zones;

pub const BACKEND: &str = "/usr/libexec/uflinux-installer-backend";
pub const VERSION: u8 = 2;
pub const MIN_ROOT: u64 = 8 * 1024 * 1024 * 1024;
pub const MIN_DISK: u64 = MIN_ROOT + 1024 * 1024 * 1024 + 32 * 1024 * 1024;
pub const STEPS: [&str; 8] = [
    "Welcome",
    "Keyboard",
    "Installation source",
    "Time zone",
    "Storage",
    "Create your account",
    "Review your choices",
    "Install",
];

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Filesystem {
    #[default]
    Xfs,
    F2fs,
}

impl Filesystem {
    pub fn name(self) -> &'static str {
        match self {
            Self::Xfs => "xfs",
            Self::F2fs => "f2fs",
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Device {
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub size: u64,
    pub ro: bool,
    #[serde(default)]
    pub rota: bool,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub wwn: Option<String>,
    pub tran: Option<String>,
    #[serde(rename = "maj:min")]
    pub major_minor: String,
    pub fstype: Option<String>,
    pub uuid: Option<String>,
    pub parttype: Option<String>,
    pub partuuid: Option<String>,
    pub mountpoints: Option<Vec<Option<String>>>,
    pub pkname: Option<String>,
    #[serde(default)]
    pub children: Vec<Device>,
    #[serde(default)]
    pub diskseq: Option<u64>,
}

impl Device {
    pub fn label(&self) -> String {
        let model = self
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Drive");
        format!(
            "{model} · {:.1} GiB · {}{}",
            self.size as f64 / (1024_f64.powi(3)),
            self.path,
            self.tran
                .as_ref()
                .map(|t| format!(" · {t}"))
                .unwrap_or_default()
        )
    }

    pub fn tree(&self) -> Box<dyn Iterator<Item = &Device> + '_> {
        Box::new(std::iter::once(self).chain(self.children.iter().flat_map(Device::tree)))
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Disk {
    pub device: Device,
    pub fingerprint: String,
    pub unavailable: Option<String>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Discovery {
    pub version: u8,
    pub arch: String,
    pub mode: String,
    pub disks: Vec<Disk>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub name: String,
    pub user: String,
    pub hostname: String,
    pub password: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u8,
    pub storage: Storage,
    pub account: Account,
    pub locale: String,
    pub keyboard: String,
    pub timezone: String,
    pub online: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Storage {
    pub mode: String,
    pub disk: String,
    pub fingerprint: String,
    pub root: String,
    pub boot: String,
    pub filesystem: Filesystem,
}

#[derive(Deserialize, Serialize)]
pub struct Event {
    pub version: u8,
    pub event: String,
    pub message: String,
}

pub const BIOS_GUID: &str = "21686148-6449-6e6f-744e-656564454649";
pub const PREP_GUID: &str = "9e1a2d38-c612-4316-aa26-8b49521e5a8b";
pub const EFI_GUID: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";

impl Discovery {
    pub fn layout(&self) -> Result<(Vec<String>, u8, u8), String> {
        let layout = match (self.arch.as_str(), self.mode.as_str()) {
            ("x86_64" | "aarch64" | "riscv64", "uefi") => {
                (vec!["size=1G,type=U".into(), "type=L".into()], 1, 2)
            }
            ("x86_64", "bios") => (
                vec![
                    format!("size=1M,type={BIOS_GUID}"),
                    "size=1G,type=L".into(),
                    "type=L".into(),
                ],
                2,
                3,
            ),
            ("ppc64le", "native") => (
                vec![
                    format!("size=8M,type={PREP_GUID}"),
                    "size=1G,type=L".into(),
                    "type=L".into(),
                ],
                2,
                3,
            ),
            _ => return Err("Unsupported architecture or firmware mode".into()),
        };
        Ok(layout)
    }

    pub fn boot_fs(&self) -> &'static str {
        if self.mode == "native" {
            "ext4"
        } else {
            "vfat"
        }
    }

    pub fn partitions<'a>(&self, disk: &'a Disk, root: bool) -> Vec<&'a Device> {
        disk.device
            .children
            .iter()
            .filter(|part| {
                if part.kind != "part" {
                    return false;
                }
                if root {
                    matches!(part.fstype.as_deref(), Some("xfs" | "f2fs")) && part.size >= MIN_ROOT
                } else {
                    part.fstype.as_deref() == Some(self.boot_fs())
                        && (self.mode != "uefi"
                            || part.parttype.as_ref().is_some_and(|t| {
                                t.eq_ignore_ascii_case(EFI_GUID)
                                    || matches!(t.as_str(), "0xef" | "ef")
                            }))
                }
            })
            .collect()
    }

    pub fn validate_storage(&self, storage: &Storage) -> Result<&Disk, String> {
        self.layout()?;
        let disk = self
            .disks
            .iter()
            .find(|d| d.device.path == storage.disk && d.fingerprint == storage.fingerprint)
            .ok_or("Disk changed since review; review storage again")?;
        if let Some(reason) = &disk.unavailable {
            return Err(reason.clone());
        }
        match storage.mode.as_str() {
            "erase"
                if disk.device.size >= MIN_DISK
                    && storage.root.is_empty()
                    && storage.boot.is_empty() => {}
            "erase" => {
                return Err(
                    "Select a drive with room for an 8 GiB root and the boot partitions".into(),
                );
            }
            "prepared"
                if storage.root != storage.boot
                    && self.partitions(disk, true).iter().any(|p| {
                        p.path == storage.root
                            && p.fstype.as_deref() == Some(storage.filesystem.name())
                    })
                    && self
                        .partitions(disk, false)
                        .iter()
                        .any(|p| p.path == storage.boot) => {}
            _ => {
                return Err(
                    "Select separate compatible root and boot partitions on the selected disk"
                        .into(),
                );
            }
        }
        Ok(disk)
    }
}

pub struct Wizard {
    pub step: usize,
    pub reached: usize,
    pub czech: bool,
    pub keyboard: String,
    pub timezone: String,
    pub online: bool,
    pub discovery: Discovery,
    pub disk: Option<(String, String)>,
    pub prepared: bool,
    pub filesystem: Filesystem,
    pub root: String,
    pub boot: String,
    pub account: Account,
    pub repeat: String,
    pub acknowledgement: bool,
}

impl Default for Wizard {
    fn default() -> Self {
        Self {
            step: 0,
            reached: 0,
            czech: false,
            keyboard: "us".into(),
            timezone: std::fs::read_to_string("/etc/timezone")
                .unwrap_or_else(|_| "UTC".into())
                .trim()
                .into(),
            online: false,
            discovery: Discovery::default(),
            disk: None,
            prepared: false,
            filesystem: Filesystem::Xfs,
            root: String::new(),
            boot: String::new(),
            account: Account {
                hostname: "uflinux".into(),
                ..Default::default()
            },
            repeat: String::new(),
            acknowledgement: false,
        }
    }
}

impl Wizard {
    pub fn edit(&mut self, step: usize) {
        self.reached = self.reached.min(step);
        self.acknowledgement = false;
    }

    pub fn update_disks(&mut self, discovery: Discovery) {
        self.discovery = discovery;
        if self.disk.is_some()
            && self
                .selected_disk()
                .is_none_or(|disk| disk.unavailable.is_some())
        {
            self.disk = None;
            self.root.clear();
            self.boot.clear();
            self.edit(4);
            self.step = self.step.min(4);
        }
    }

    pub fn selected_disk(&self) -> Option<&Disk> {
        let (path, fingerprint) = self.disk.as_ref()?;
        self.discovery
            .disks
            .iter()
            .find(|d| d.device.path == *path && d.fingerprint == *fingerprint)
    }

    pub fn select_disk(&mut self, path: String, fingerprint: String) {
        if self
            .disk
            .as_ref()
            .is_some_and(|(p, f)| *p == path && *f == fingerprint)
        {
            return;
        }
        self.disk = Some((path, fingerprint));
        self.root.clear();
        self.boot.clear();
        self.edit(4);
    }

    pub fn storage(&self) -> Result<Storage, String> {
        let (disk, fingerprint) = self.disk.clone().ok_or("Select an available drive")?;
        let filesystem = if self.prepared {
            match self
                .selected_disk()
                .and_then(|d| d.device.children.iter().find(|p| p.path == self.root))
                .and_then(|p| p.fstype.as_deref())
            {
                Some("xfs") => Filesystem::Xfs,
                Some("f2fs") => Filesystem::F2fs,
                _ => return Err("Select a prepared root partition".into()),
            }
        } else {
            self.filesystem
        };
        let storage = Storage {
            mode: if self.prepared { "prepared" } else { "erase" }.into(),
            disk,
            fingerprint,
            filesystem,
            root: if self.prepared {
                self.root.clone()
            } else {
                String::new()
            },
            boot: if self.prepared {
                self.boot.clone()
            } else {
                String::new()
            },
        };
        self.discovery.validate_storage(&storage)?;
        Ok(storage)
    }

    pub fn validate(&self, step: usize) -> Result<(), String> {
        match step {
            3 if !zones::valid(&self.timezone) => Err("Choose a valid time zone".into()),
            4 => self.storage().map(|_| ()),
            5 => {
                validate_account(&self.account)?;
                if self.account.password != self.repeat {
                    return Err("Passwords do not match".into());
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub fn next_step(&mut self) -> Result<(), String> {
        self.validate(self.step)?;
        if self.step < 6 {
            self.step += 1;
            self.reached = self.reached.max(self.step);
        }
        Ok(())
    }

    pub fn request(&self) -> Result<Request, String> {
        for step in [3, 4, 5] {
            self.validate(step)?;
        }
        if !self.acknowledgement {
            return Err("I understand the listed disk changes".into());
        }
        Ok(Request {
            version: VERSION,
            storage: self.storage()?,
            account: self.account.clone(),
            locale: if self.czech {
                "cs_CZ.UTF-8"
            } else {
                "en_US.UTF-8"
            }
            .into(),
            keyboard: self.keyboard.clone(),
            timezone: self.timezone.clone(),
            online: self.online,
        })
    }

    pub fn review(&self) -> Result<Vec<(String, String)>, String> {
        let storage = self.storage()?;
        let tr = |s: &str| translate(s, self.czech);
        let mut rows = vec![
            (
                tr("Disk"),
                self.selected_disk()
                    .expect("storage validated")
                    .device
                    .label(),
            ),
            (
                tr("Installation method"),
                tr(if self.prepared {
                    "Use prepared partitions"
                } else {
                    "Erase disk and install UFLinux"
                }),
            ),
            (
                tr("Root filesystem"),
                storage.filesystem.name().to_uppercase(),
            ),
            (
                tr("Boot layout"),
                format!(
                    "{} · {}",
                    self.discovery.mode.to_uppercase(),
                    self.discovery.boot_fs()
                ),
            ),
        ];
        if self.prepared {
            rows.push((
                tr("Root and boot"),
                format!("{} · {}", storage.root, storage.boot),
            ));
        } else {
            let boot = match self.discovery.mode.as_str() {
                "uefi" => tr("EFI system partition (1 GiB)"),
                "bios" => tr("BIOS boot partition (1 MiB) and boot filesystem (1 GiB)"),
                _ => tr("PReP partition (8 MiB) and boot filesystem (1 GiB)"),
            };
            rows.push((
                tr("New partitions"),
                format!(
                    "{boot} · {} ({})",
                    storage.filesystem.name().to_uppercase(),
                    tr("remaining space")
                ),
            ));
        }
        rows.extend([
            (
                tr("Language"),
                if self.czech { "Čeština" } else { "English" }.into(),
            ),
            (tr("Keyboard layout"), self.keyboard.clone()),
            (
                tr("Installation source"),
                tr(if self.online {
                    "Media and Alpine mirrors"
                } else {
                    "Signed installation media"
                }),
            ),
            (tr("Time zone"), self.timezone.clone()),
            (
                tr("Account"),
                format!(
                    "{} · {}@{}",
                    self.account.name, self.account.user, self.account.hostname
                ),
            ),
        ]);
        Ok(rows)
    }
}

pub fn validate_account(account: &Account) -> Result<(), String> {
    fn forbidden(s: &str) -> bool {
        s.contains([':', '\n', '\r', '\0'])
    }
    let valid_lower = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    let user = account.user.as_bytes();
    if user.is_empty()
        || user.len() > 31
        || !(user[0].is_ascii_lowercase() || user[0] == b'_')
        || !user
            .iter()
            .all(|&c| valid_lower(c) || [b'_', b'-'].contains(&c))
        || matches!(account.user.as_str(), "root" | "live" | "greetd")
    {
        return Err("Invalid user name".into());
    }
    let hostname = account.hostname.as_bytes();
    if hostname.is_empty()
        || hostname.len() > 63
        || !valid_lower(hostname[0])
        || !hostname.iter().all(|&c| valid_lower(c) || c == b'-')
    {
        return Err("Invalid hostname".into());
    }
    if !(1..=128).contains(&account.name.chars().count()) || forbidden(&account.name) {
        return Err("Invalid display name".into());
    }
    if !(8..=1024).contains(&account.password.chars().count()) || forbidden(&account.password) {
        return Err("Invalid password".into());
    }
    Ok(())
}

pub fn keyboard_choices() -> Vec<(String, String)> {
    static KEYBOARDS: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    KEYBOARDS.get_or_init(load_keyboards).clone()
}

fn load_keyboards() -> Vec<(String, String)> {
    let rules = std::fs::read_to_string("/usr/share/X11/xkb/rules/base.lst").unwrap_or_default();
    let mut result = Vec::new();
    let mut layout = false;
    for line in rules.lines() {
        if line.starts_with('!') {
            layout = line.trim() == "! layout";
            continue;
        }
        if layout {
            let line = line.trim();
            if let Some((code, name)) = line.split_once(char::is_whitespace) {
                result.push((code.into(), format!("{} ({code})", name.trim())));
            }
        }
    }
    if result.is_empty() {
        result = vec![
            ("us".into(), "English (us)".into()),
            ("cz".into(), "Čeština (cz)".into()),
        ];
    }
    result
}

pub fn discover() -> Result<Discovery, String> {
    let output = Command::new(BACKEND)
        .arg("--discover")
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(serde_json::from_slice::<Event>(&output.stdout)
            .map(|ev| ev.message)
            .unwrap_or_else(|_| "Could not inspect disks.".into()));
    }
    let discovery: Discovery = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    if discovery.version != VERSION {
        return Err("Incompatible installer backend".into());
    }
    Ok(discovery)
}

pub fn install(request: Request, mut update: impl FnMut(Event)) -> Result<(), String> {
    let mut child = Command::new("doas")
        .args(["-n", BACKEND, "--install"])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let write = serde_json::to_writer(child.stdin.take().expect("piped stdin"), &request);
    drop(request);
    let mut complete = false;
    let mut error = None;
    for line in BufReader::new(child.stdout.take().expect("piped stdout"))
        .lines()
        .map_while(Result::ok)
    {
        let Ok(event) = serde_json::from_str::<Event>(&line) else {
            continue;
        };
        if event.version != VERSION {
            continue;
        }
        match event.event.as_str() {
            "complete" => complete = true,
            "error" => error = Some(event.message),
            _ => update(event),
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    write.map_err(|e| e.to_string())?;
    if status.success() && complete {
        Ok(())
    } else {
        Err(error.unwrap_or_else(|| "Installation failed. The target may be incomplete.".into()))
    }
}

pub fn reboot() -> std::io::Result<()> {
    Command::new("loginctl").arg("reboot").spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk() -> Disk {
        let partition = |path: &str, fs: &str, size, kind: &str| Device {
            path: path.into(),
            kind: "part".into(),
            fstype: Some(fs.into()),
            size,
            parttype: Some(kind.into()),
            ..Default::default()
        };
        Disk {
            device: Device {
                path: "/dev/nvme0n1".into(),
                size: MIN_DISK,
                kind: "disk".into(),
                children: vec![
                    partition("/dev/nvme0n1p1", "vfat", 1 << 30, EFI_GUID),
                    partition("/dev/nvme0n1p2", "f2fs", MIN_ROOT, ""),
                ],
                ..Default::default()
            },
            fingerprint: "reviewed".into(),
            unavailable: None,
        }
    }

    fn wizard() -> Wizard {
        let disk = disk();
        Wizard {
            discovery: Discovery {
                version: VERSION,
                arch: "x86_64".into(),
                mode: "uefi".into(),
                disks: vec![disk.clone()],
            },
            disk: Some((disk.device.path, disk.fingerprint)),
            timezone: "UTC".into(),
            account: Account {
                name: "Alice Example".into(),
                user: "alice".into(),
                hostname: "uflinux".into(),
                password: "example password".into(),
            },
            repeat: "example password".into(),
            ..Default::default()
        }
    }

    #[test]
    fn supported_firmware_layouts() {
        for (arch, mode, boot, root) in [
            ("x86_64", "uefi", 1, 2),
            ("aarch64", "uefi", 1, 2),
            ("riscv64", "uefi", 1, 2),
            ("x86_64", "bios", 2, 3),
            ("ppc64le", "native", 2, 3),
        ] {
            let state = Discovery {
                arch: arch.into(),
                mode: mode.into(),
                ..Default::default()
            };
            let (layout, b, r) = state.layout().unwrap();
            assert_eq!((b, r), (boot, root));
            assert_eq!(layout.len(), usize::from(root));
        }
        let unsupported = Discovery {
            arch: "aarch64".into(),
            mode: "native".into(),
            ..Default::default()
        };
        assert!(unsupported.layout().is_err());
    }

    #[test]
    fn guided_defaults_to_xfs_and_can_select_f2fs() {
        let mut wizard = wizard();
        assert_eq!(wizard.storage().unwrap().filesystem.name(), "xfs");
        wizard.filesystem = Filesystem::F2fs;
        assert_eq!(wizard.storage().unwrap().filesystem.name(), "f2fs");
        assert!(wizard.storage().unwrap().root.is_empty());
    }

    #[test]
    fn prepared_infers_filesystem_and_requires_esp() {
        let mut wizard = wizard();
        wizard.prepared = true;
        wizard.root = "/dev/nvme0n1p2".into();
        wizard.boot = "/dev/nvme0n1p1".into();
        assert_eq!(wizard.storage().unwrap().filesystem.name(), "f2fs");
        wizard.discovery.disks[0].device.children[0].parttype = Some("wrong".into());
        assert!(wizard.storage().is_err());
        wizard.boot = wizard.root.clone();
        assert!(wizard.storage().is_err());
    }

    #[test]
    fn changed_disk_clears_review_and_partition_selection() {
        let mut wizard = wizard();
        wizard.acknowledgement = true;
        wizard.step = 6;
        wizard.reached = 6;
        wizard.root = "old".into();
        let mut changed = wizard.discovery.clone();
        changed.disks[0].fingerprint = "changed".into();
        wizard.update_disks(changed);
        assert!(wizard.disk.is_none());
        assert!(wizard.root.is_empty());
        assert!(!wizard.acknowledgement);
        assert_eq!((wizard.step, wizard.reached), (4, 4));
    }

    #[test]
    fn undersized_or_busy_disk_is_rejected() {
        let mut wizard = wizard();
        wizard.discovery.disks[0].device.size = MIN_DISK - 1;
        assert!(wizard.storage().is_err());
        wizard.discovery.disks[0].device.size = MIN_DISK;
        wizard.discovery.disks[0].unavailable = Some("Drive is in use".into());
        assert!(wizard.storage().is_err());
    }

    #[test]
    fn request_requires_review_and_matching_password() {
        let mut wizard = wizard();
        assert!(wizard.request().is_err());
        wizard.acknowledgement = true;
        assert!(wizard.request().is_ok());
        wizard.repeat = "mismatch".into();
        assert!(wizard.request().is_err());
        wizard.edit(5);
        assert!(!wizard.acknowledgement);
    }

    #[test]
    fn reserved_users_and_password_delimiters_are_rejected() {
        let mut wizard = wizard();
        wizard.account.user = "root".into();
        assert!(validate_account(&wizard.account).is_err());
        wizard.account.user = "alice".into();
        wizard.account.password = "example:password".into();
        assert!(validate_account(&wizard.account).is_err());
    }

    #[test]
    fn time_zone_search_and_selection() {
        if zones::valid("Europe/Prague") {
            assert!(zones::search("Prague").any(|zone| zone.id == "Europe/Prague"));
            assert_eq!(zones::nearest(14.43, 50.08).unwrap().id, "Europe/Prague");
        }
        assert!(!zones::valid("../zoneinfo/UTC"));
        assert!(!zones::valid("zone.tab"));
        assert!(!zones::land().is_empty());
    }
}
