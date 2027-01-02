use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

pub use settings_core::{
    desktop::{Layout as DesktopLayout, Personalization},
    network::service_state_label,
    theme::NAMES as THEMES,
};
pub mod backend;
pub mod live;
mod software;
pub use software::*;
use std::collections::BTreeSet;
use std::io::Write;
mod translation;
pub use translation::{catalog_domain, setup_process, translate, use_setup_catalog};
pub use uflinux_locale::{Kind, Language, Preferences};
pub mod zones;

pub mod setup;
pub use setup::*;

// Distinguish messages exclusive to each flow during gettext extraction.
pub const fn setup_msg(s: &str) -> &str {
    s
}
pub const fn install_msg(s: &str) -> &str {
    s
}

pub const BACKEND: &str = "/usr/libexec/uflinux-installer-backend";
pub const VERSION: u8 = 5;
// Keep AI setup in Settings only until onboarding is ready.
pub const SHOW_AI_SETUP: bool = false;
const MIB: u64 = 1 << 20;
pub const MIN_ROOT: u64 = 8192 * MIB;
// 1 GiB boot plus GPT, BIOS/PReP, alignment and PV headers on every layout.
const DISK_OVERHEAD: u64 = (1024 + 32) * MIB;
pub const MIN_DISK: u64 = DISK_OVERHEAD + 8488 * MIB;

// Mirror uflinux-storage sizes() on the conservative number of 4 MiB extents.
// The privileged storage helper checks the real disk again before erasure.
fn thin_capacity(bytes: u64) -> u64 {
    let total = bytes.saturating_sub(DISK_OVERHEAD) / (4 * MIB) * 4;
    let metadata = (total.div_ceil(2048) * 4).clamp(64, 15872);
    let reserve = (total / 200 * 4).min(2048);
    total.saturating_sub(2 * metadata + reserve) * MIB
}

pub const STEPS: [&str; 8] = [
    mark("Welcome"),
    mark("Region & Keyboard"),
    mark("Time zone"),
    install_msg("Storage"),
    mark("Create your account"),
    mark("Software suites"),
    mark("Review your choices"),
    install_msg("Install"),
];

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

pub fn gib(bytes: u64, region: &str) -> String {
    let n = bytes as f64 / 1024_f64.powi(3);
    uflinux_locale::format::render(region, 4, n).unwrap_or_else(|| format!("{n:.1}"))
}

impl Device {
    pub fn label(&self, region: &str) -> String {
        let model = self
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|name| format!("{name} · "))
            .unwrap_or_default();
        format!(
            "{model}{} GiB · {}{}",
            gib(self.size, region),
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
    #[serde(default)]
    pub ai: uflinux_ai_client::Setup,
    #[serde(default)]
    pub personalization: Personalization,
    #[serde(default)]
    pub oem: bool,
    pub version: u8,
    pub storage: Storage,
    pub account: Account,
    pub locale: String,
    pub keyboard: String,
    pub keyboard_variant: String,
    pub region: String,
    pub timezone: String,
    pub suites: BTreeSet<String>,
    pub nvidia: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Storage {
    pub mode: String,
    pub disk: String,
    pub fingerprint: String,
}

#[derive(Deserialize, Serialize)]
pub struct Event {
    #[serde(default)]
    pub version: u8,
    pub event: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
}

#[derive(Deserialize, Serialize, Default, Clone)]
pub struct Progress {
    pub percent: u8,
    pub stage: usize,
    #[serde(default)]
    pub operation: String,
    #[serde(default)]
    pub completed: u64,
    #[serde(default)]
    pub total: u64,
}
impl Progress {
    pub fn detail(&self, language: Language) -> String {
        let mut text = software_name(&self.operation, language);
        if self.total > 0 {
            text.push_str(&format!("  {}/{}", self.completed, self.total));
        }
        text
    }
}

pub const BIOS_GUID: &str = "21686148-6449-6e6f-744e-656564454649";
pub const PREP_GUID: &str = "9e1a2d38-c612-4316-aa26-8b49521e5a8b";
pub const EFI_GUID: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";

impl Discovery {
    pub fn layout(&self) -> Result<(Vec<String>, u8, u8), String> {
        let layout = match (self.arch.as_str(), self.mode.as_str()) {
            ("x86_64" | "aarch64" | "riscv64", "uefi") => (
                vec![
                    "size=1G,type=U".into(),
                    "type=E6D6D379-F507-44C2-A23C-238F2A3DF928".into(),
                ],
                1,
                2,
            ),
            ("x86_64", "bios") => (
                vec![
                    format!("size=1M,type={BIOS_GUID}"),
                    "size=1G,type=L".into(),
                    "type=E6D6D379-F507-44C2-A23C-238F2A3DF928".into(),
                ],
                2,
                3,
            ),
            ("ppc64le", "native") => (
                vec![
                    format!("size=8M,type={PREP_GUID}"),
                    "size=1G,type=L".into(),
                    "type=E6D6D379-F507-44C2-A23C-238F2A3DF928".into(),
                ],
                2,
                3,
            ),
            _ => return Err(install_msg("Unsupported architecture or firmware mode").into()),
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

    pub fn validate_storage(&self, storage: &Storage) -> Result<&Disk, String> {
        self.layout()?;
        let disk = self
            .disks
            .iter()
            .find(|d| d.device.path == storage.disk && d.fingerprint == storage.fingerprint)
            .ok_or(install_msg(
                "Disk changed since review; review storage again",
            ))?;
        if let Some(reason) = &disk.unavailable {
            return Err(reason.clone());
        }
        match storage.mode.as_str() {
            "erase"
                if disk.device.size >= MIN_DISK && thin_capacity(disk.device.size) >= MIN_ROOT => {}
            "erase" => {
                return Err(install_msg(
                    "Select a drive with room for an 8 GiB root and the boot partitions",
                )
                .into());
            }
            _ => {
                return Err(install_msg("Unsupported storage mode").into());
            }
        }
        Ok(disk)
    }
}

pub struct Wizard {
    pub ai: uflinux_ai_client::Setup,
    pub personalization: Personalization,
    pub mode: Mode,
    pub step: usize,
    pub reached: usize,
    pub language: Language,
    pub keyboard_chosen: bool,
    pub keyboard: String,
    pub keyboard_variant: String,
    pub region: String,
    pub timezone: String,
    pub suites: BTreeSet<String>,
    pub software: Software,
    pub sizes: Sizes,
    pub discovery: Discovery,
    pub disk: Option<(String, String)>,
    pub account: Account,
    pub repeat: String,
    pub acknowledgement: bool,
}

impl Default for Wizard {
    fn default() -> Self {
        Self {
            mode: Mode::Standard,
            personalization: Personalization::default(),
            step: 0,
            reached: 0,
            language: Language::session(),
            keyboard_chosen: false,
            keyboard: uflinux_locale::suggest_keyboard(Language::session().locale),
            keyboard_variant: String::new(),
            region: "auto".into(),
            timezone: std::fs::read_to_string("/etc/timezone")
                .unwrap_or_else(|_| "UTC".into())
                .trim()
                .into(),
            suites: BTreeSet::new(),
            ai: Default::default(),
            software: Software::default(),
            sizes: Sizes::default(),
            discovery: Discovery::default(),
            disk: None,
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
            self.edit(3);
            self.step = self.step.min(3);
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
        self.edit(3);
    }

    pub fn storage(&self) -> Result<Storage, String> {
        let (disk, fingerprint) = self
            .disk
            .clone()
            .ok_or(install_msg("Select an available drive"))?;
        let storage = Storage {
            mode: "erase".into(),
            disk,
            fingerprint,
        };
        self.discovery.validate_storage(&storage)?;
        Ok(storage)
    }

    pub fn preferences(&self) -> Preferences {
        Preferences {
            locale: self.language.locale.into(),
            region: self.region.clone(),
            keyboard: self.keyboard.clone(),
            variant: self.keyboard_variant.clone(),
        }
    }

    pub fn select(&mut self, kind: Kind, id: &str) {
        let mut p = self.preferences();
        p.select(kind, id);
        if kind == Kind::Keyboard {
            self.keyboard_chosen = true
        }
        if kind == Kind::Display && !self.keyboard_chosen {
            p.keyboard = uflinux_locale::suggest_keyboard(id);
        }
        self.language = Language::from_code(&p.locale);
        self.region = p.region;
        self.keyboard = p.keyboard;
        self.keyboard_variant = p.variant;
    }

    pub fn validate(&self, step: usize) -> Result<(), String> {
        match step {
            1 if !self.preferences().validate() => {
                Err(mark("Choose a valid region and keyboard layout").into())
            }
            2 if !zones::valid(&self.timezone) => Err(mark("Choose a valid time zone").into()),
            3 if self.mode == Mode::FirstBoot => Ok(()),
            3 => self.storage().map(|_| ()),
            5 => {
                validate_suites(&self.suites, &self.discovery.arch)?;
                if !self.suites.is_empty() && !self.software.connected {
                    return Err(OFFLINE.into());
                }
                Ok(())
            }
            4 => {
                if self.mode == Mode::FirstBoot {
                    validate_account_fields(&self.account)?;
                } else {
                    validate_account(&self.account)?;
                }
                if self.account.password != self.repeat {
                    return Err(mark("Passwords do not match").into());
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub fn next_step(&mut self) -> Result<(), String> {
        self.validate(self.step)?;
        if self.step < 6 {
            self.step = self
                .steps()
                .iter()
                .copied()
                .find(|&i| i > self.step)
                .unwrap_or(6);
            self.reached = self.reached.max(self.step);
        }
        Ok(())
    }

    pub fn request(&self) -> Result<Request, String> {
        if self.mode == Mode::FirstBoot {
            return Err(mark("Invalid installer request").into());
        }
        for &step in self.steps() {
            self.validate(step)?;
        }
        if !self.acknowledgement {
            return Err(install_msg("I understand the listed disk changes").into());
        }
        Ok(Request {
            ai: self.ai.clone(),
            personalization: self.personalization,
            oem: self.mode == Mode::Oem,
            version: VERSION,
            storage: self.storage()?,
            account: self.account.clone(),
            locale: self.language.locale.into(),
            keyboard: self.keyboard.clone(),
            keyboard_variant: self.keyboard_variant.clone(),
            region: self.region.clone(),
            timezone: self.timezone.clone(),
            suites: self.suites.clone(),
            nvidia: self.software.nvidia && self.software.connected,
        })
    }

    // Approximation from the full live package database. Kernel, filesystem
    // metadata and optional software downloads can alter the result.
    fn estimate(&self, _storage: &Storage) -> Option<(f64, f64)> {
        let disk = &self.selected_disk()?.device;
        let capacity = thin_capacity(disk.size);
        let installed = std::fs::read_to_string("/lib/apk/db/installed")
            .ok()?
            .lines()
            .filter_map(|line| line.strip_prefix("I:")?.parse::<u64>().ok())
            .sum::<u64>();
        if installed == 0 {
            return None;
        }
        let memory = std::fs::read_to_string("/proc/meminfo")
            .ok()?
            .lines()
            .find_map(|line| {
                line.strip_prefix("MemTotal:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })?;
        let extras = self
            .suites
            .iter()
            .map(|id| self.sizes.get(id).map(|p| p[1]))
            .sum::<Option<u64>>()?;
        if self.software.nvidia && self.software.connected {
            return None;
        }
        let available = capacity.saturating_sub(installed).saturating_sub(extras);
        let requested = (memory / 2048).clamp(2048, 8192) * MIB;
        let reserve = (capacity / 100 * 15).max(2048 * MIB);
        let swap = if memory / 1024 > 4096
            && !disk.path.starts_with("/dev/mmcblk")
            && disk.tran.as_deref() != Some("usb")
            && available >= reserve + requested
        {
            requested
        } else {
            0
        };
        let gib = (1024 * MIB) as f64;
        Some(((available - swap) as f64 / gib, swap as f64 / gib))
    }

    fn disk_review(&self) -> Result<Vec<(String, String)>, String> {
        let storage = self.storage()?;
        let install_tr = |s: &str| translate(s, self.language);
        let mut rows = vec![
            (
                install_tr("Disk"),
                self.selected_disk()
                    .expect("storage validated")
                    .device
                    .label(self.preferences().formats()),
            ),
            (
                install_tr("Installation method"),
                install_tr("Erase disk and install UFlinux"),
            ),
            (
                install_tr("Storage"),
                install_tr("System and home share available space on separate XFS thin volumes."),
            ),
            (
                install_tr("Boot layout"),
                format!(
                    "{} · {}",
                    self.discovery.mode.to_uppercase(),
                    self.discovery.boot_fs()
                ),
            ),
        ];
        {
            let boot = match self.discovery.mode.as_str() {
                "uefi" => install_tr("EFI system partition (1 GiB)"),
                "bios" => install_tr("BIOS boot partition (1 MiB) and boot filesystem (1 GiB)"),
                _ => install_tr("PReP partition (8 MiB) and boot filesystem (1 GiB)"),
            };
            rows.push((
                install_tr("New partitions"),
                format!("{boot} · {}", install_tr("LVM thin pool (remaining space)")),
            ));
        }
        if let Some((free, swap)) = self.estimate(&storage) {
            rows.push((
                install_tr("Estimated free space after installation and swap"),
                {
                    let p = self.preferences();
                    let decimal = |n| {
                        uflinux_locale::format::render(p.formats(), 4, n)
                            .unwrap_or_else(|| format!("{n:.1}"))
                    };
                    format!("≈ {} GiB (swap ≈ {} GiB)", decimal(free), decimal(swap))
                },
            ));
        }
        Ok(rows)
    }

    pub fn review(&self) -> Result<Vec<(String, String)>, String> {
        let tr = |s: &str| translate(s, self.language);
        let mut rows = if self.mode == Mode::FirstBoot {
            vec![]
        } else {
            self.disk_review()?
        };
        if self.mode == Mode::Oem {
            rows.push((tr(OEM), tr(OEM_NOTE)));
        } else {
            rows.extend([
                (tr("Language"), self.language.native()),
                (
                    tr("Regional formats"),
                    uflinux_locale::name(self.preferences().formats(), self.language.locale),
                ),
                (
                    tr("Keyboard layout"),
                    uflinux_locale::keyboard_name(
                        &self.preferences().keyboard_id(),
                        self.language.locale,
                    ),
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
            let p = self.personalization;
            rows.push((
                tr("Personalize your desktop"),
                format!(
                    "{} · {} · {}",
                    p.layout.name(),
                    THEMES.get(p.theme as usize).unwrap_or(&THEMES[0]),
                    tr(if p.light { mark("Light") } else { mark("Dark") })
                ),
            ));
            if SHOW_AI_SETUP {
                rows.push((
                    tr("UFlinux AI"),
                    self.ai.config.active().map_or_else(
                        || {
                            tr(if self.ai.config.enabled {
                                "Set up later"
                            } else {
                                "Disabled"
                            })
                        },
                        |p| p.provider.clone(),
                    ),
                ));
            }
            let selected = suites(&self.discovery.arch)
                .filter(|s| self.suites.contains(s.id))
                .map(|s| tr(s.name))
                .collect::<Vec<_>>();
            rows.push((
                tr("Software suites"),
                if selected.is_empty() {
                    tr(mark("None"))
                } else {
                    selected.join(", ")
                },
            ));
        }
        if self.software.nvidia {
            let note = if self.software.connected && self.mode == Mode::FirstBoot {
                setup_msg(
                    "UFLinux will download the NVIDIA driver. Restart after setup to use it. The stock kernel stays available in the boot menu.",
                )
            } else if self.software.connected {
                install_msg(
                    "UFlinux will download the NVIDIA driver and boot its kernel by default. The stock kernel stays available in the boot menu.",
                )
            } else {
                mark("Offline. Install the NVIDIA driver later in Settings.")
            };
            rows.push((tr(mark("NVIDIA graphics detected")), tr(note)));
        }
        Ok(rows)
    }
}

// Shared with the mounted installer. The live image also creates a temporary
// "user" account, so its passwd database is not the target account list.
pub fn validate_account(account: &Account) -> Result<(), String> {
    if include_str!("../reserved-logins")
        .lines()
        .any(|name| name == account.user)
    {
        return Err(mark("Invalid user name").into());
    }
    validate_account_fields(account)
}

// First boot checks the installed passwd database and its resumable journal.
fn validate_account_fields(account: &Account) -> Result<(), String> {
    use settings_core::users::{valid_login, valid_name, valid_password};
    let valid_lower = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    if !valid_login(&account.user) {
        return Err(mark("Invalid user name").into());
    }
    let hostname = account.hostname.as_bytes();
    if hostname.is_empty()
        || hostname.len() > 63
        || !valid_lower(hostname[0])
        || !hostname.iter().all(|&c| valid_lower(c) || c == b'-')
    {
        return Err(mark("Invalid hostname").into());
    }
    if !valid_name(&account.name) {
        return Err(mark("Invalid display name").into());
    }
    if !valid_password(&account.password) {
        return Err(mark("Invalid password").into());
    }
    Ok(())
}

pub fn discover() -> Result<Discovery, String> {
    let output = Command::new(BACKEND)
        .arg("--discover")
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(serde_json::from_slice::<Event>(&output.stdout)
            .map(|ev| ev.message)
            .unwrap_or_else(|_| install_msg("Could not inspect disks.").into()));
    }
    let discovery: Discovery = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    if discovery.version != VERSION {
        return Err(install_msg("Incompatible installer backend").into());
    }
    Ok(discovery)
}

pub fn install(
    request: Submission,
    mut update: impl FnMut(Event),
    replies: std::sync::mpsc::Receiver<bool>,
) -> Result<(), String> {
    let (backend, action) = match &request {
        Submission::Setup(_) => ("/usr/libexec/uflinux-oobe-backend", "--apply"),
        Submission::Install(_) => (BACKEND, "--install"),
    };
    let mut child = Command::new("doas")
        .args(["-n", backend, action])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut input = child.stdin.take().expect("piped stdin");
    let write = serde_json::to_writer(&mut input, &request)
        .and_then(|_| input.write_all(b"\n").map_err(serde_json::Error::io));
    drop(request);
    if let Err(error) = write {
        drop(input);
        let _ = child.wait();
        return Err(error.to_string());
    }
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
            "retry" => {
                update(event);
                let answer = if replies.recv().unwrap_or(false) {
                    "retry"
                } else {
                    "skip"
                };
                let _ = writeln!(input, "{answer}");
            }
            "complete" => complete = true,
            "error" => error = Some(event.message),
            _ => update(event),
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() && complete {
        Ok(())
    } else {
        Err(error.unwrap_or_else(|| {
            install_msg("Installation failed. The target may be incomplete.").into()
        }))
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
                    partition("/dev/nvme0n1p2", "LVM2_member", MIN_ROOT, ""),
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
    fn oem_skips_personal_pages_but_requires_disk_confirmation() {
        let mut w = wizard();
        w.choose_install(Mode::Oem);
        w.next_step().unwrap();
        assert_eq!(w.step, 3);
        assert!(w.next_step().is_err());
        w.select_disk("/dev/nvme0n1".into(), "reviewed".into());
        w.next_step().unwrap();
        assert_eq!(w.step, 6);
        assert!(w.submission().is_err());
        w.acknowledgement = true;
        let request = w.request().unwrap();
        assert!(
            request.oem && request.account.user.is_empty() && request.account.password.is_empty()
        );
        assert!(w.review().unwrap().iter().all(|(k, _)| k != "Account"));
        w.previous();
        assert_eq!(w.step, 3);
        w.previous();
        assert_eq!(w.step, 0);
    }

    #[test]
    fn setup_without_disks_uses_a_restricted_request() {
        let mut w = wizard();
        w.mode = Mode::FirstBoot;
        w.discovery.disks.clear();
        w.disk = None;
        w.software.nvidia = true;
        assert!(w.request().is_err());
        assert!(w.review().unwrap().iter().all(|(k, _)| k != "Disk"));
        assert!(
            w.review()
                .unwrap()
                .iter()
                .any(|(k, _)| k == "NVIDIA graphics detected")
        );
        let mut data = serde_json::to_value(w.submission().unwrap()).unwrap();
        assert!(w.review().unwrap().iter().all(|(k, _)| k != "UFlinux AI"));
        assert_eq!(data["ai"]["config"]["enabled"], false);
        assert!(data.get("storage").is_none() && data.get("nvidia").is_none());
        let mut request: SetupRequest = serde_json::from_value(data.clone()).unwrap();
        request.console = Some("../bad".into());
        assert!(request.validate("x86_64").is_err());
        data["target"] = "/dev/vda".into();
        assert!(serde_json::from_value::<SetupRequest>(data).is_err());
        w.repeat.clear();
        assert!(w.submission().is_err());
    }

    #[test]
    fn software_is_optional_and_architecture_checked() {
        let mut w = wizard();
        assert!(w.suites.is_empty());
        assert!(w.validate(5).is_ok());
        w.acknowledgement = true;
        w.update_software(Software {
            connected: true,
            nvidia: false,
        });
        assert!(w.acknowledgement);
        w.update_software(Software::default());
        assert!(w.acknowledgement);
        assert_eq!(suites("x86_64").count(), 11);
        for arch in ["aarch64", "ppc64le", "riscv64"] {
            assert_eq!(suites(arch).count(), 10);
            assert!(validate_suites(&BTreeSet::from(["compatibility".into()]), arch).is_ok());
            assert!(validate_suites(&BTreeSet::from(["gaming".into()]), arch).is_err());
        }
        for id in ["office", "graphics"] {
            assert!(validate_suites(&BTreeSet::from([id.into()]), "x86_64").is_err());
        }
        w.suites = BTreeSet::from([
            "office-productivity".into(),
            "gaming".into(),
            "email-client".into(),
        ]);
        assert_eq!(w.validate(5).unwrap_err(), OFFLINE);
        w.update_software(Software {
            connected: true,
            nvidia: true,
        });
        w.acknowledgement = true;
        let request = w.request().unwrap();
        assert!(!request.ai.config.enabled);
        assert!(w.review().unwrap().iter().all(|(k, _)| k != "UFlinux AI"));
        assert!(request.nvidia);
        assert_eq!(request.suites, w.suites);
        assert!(
            w.review()
                .unwrap()
                .iter()
                .any(|(_, v)| v.contains("stock kernel"))
        );
        w.update_software(Software {
            connected: false,
            nvidia: true,
        });
        assert!(!w.acknowledgement);
        w.suites.clear();
        w.acknowledgement = true;
        assert!(!w.request().unwrap().nvidia);
        w.suites.insert("arbitrary-package".into());
        assert!(w.request().is_err());
    }

    #[test]
    fn software_details_reflect_architecture_and_gaming_download_size() {
        for (arch, has_extras) in [
            ("x86_64", true),
            ("aarch64", true),
            ("ppc64le", true),
            ("riscv64", false),
        ] {
            let email = suites(arch)
                .find(|suite| suite.id == "email-client")
                .unwrap();
            assert_eq!(email.name, "Email client");
            assert!(email.icons(arch).eq(["hylki.png"]));
            for (id, extra, icon) in [
                ("video-animation-audio", "OBS Studio", "obs-studio.svg"),
                ("3d-cad-fabrication", "Blender", "blender.svg"),
            ] {
                let suite = suites(arch).find(|suite| suite.id == id).unwrap();
                assert_eq!(suite.description(arch).contains(extra), has_extras);
                assert_eq!(suite.icons(arch).any(|file| file == icon), has_extras);
            }
        }
        let mut w = wizard();
        w.suites = BTreeSet::from(["gaming".into(), "office-productivity".into()]);
        w.sizes
            .insert("office-productivity".into(), [64 << 20, 128 << 20]);
        assert_eq!(w.suite_download_bytes("gaming"), Some(1536 << 20));
        assert!(!w.sizes.contains_key("gaming"));
        let summary = w.software_summary();
        assert!(summary.contains("Download ≈ 1600 MiB"));
        assert!(!summary.contains("Some sizes unavailable"));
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
            let mut w = wizard();
            w.discovery.arch = arch.into();
            w.discovery.mode = mode.into();
            w.discovery.disks[0].device.size = 9544 * MIB;
            assert!(w.storage().is_ok());
            assert_eq!(thin_capacity(9544 * MIB), MIN_ROOT);
            for size in [9248 * MIB, MIN_DISK - 1] {
                w.discovery.disks[0].device.size = size;
                assert!(w.storage().is_err());
                assert!(thin_capacity(size) < MIN_ROOT);
            }
        }
        let unsupported = Discovery {
            arch: "aarch64".into(),
            mode: "native".into(),
            ..Default::default()
        };
        assert!(unsupported.layout().is_err());
    }

    #[test]
    fn changed_disk_clears_review_and_partition_selection() {
        let mut wizard = wizard();
        wizard.acknowledgement = true;
        wizard.step = 6;
        wizard.reached = 6;
        let mut changed = wizard.discovery.clone();
        changed.disks[0].fingerprint = "changed".into();
        wizard.update_disks(changed);
        assert!(wizard.disk.is_none());
        assert!(!wizard.acknowledgement);
        assert_eq!((wizard.step, wizard.reached), (3, 3));
    }

    #[test]
    fn undersized_or_busy_disk_is_rejected() {
        let mut wizard = wizard();
        wizard.discovery.disks[0].device.size = MIN_DISK - 1;
        assert!(wizard.storage().is_err());
        wizard.discovery.disks[0].device.size = MIN_DISK;
        wizard.discovery.disks[0].unavailable = Some(install_msg("Drive is in use").into());
        assert!(wizard.storage().is_err());
    }

    #[test]
    fn localization_survives_review_and_serialization() {
        let mut wizard = wizard();
        wizard.select(Kind::Display, "en_GB.UTF-8");
        wizard.select(Kind::Region, "cs_CZ.UTF-8");
        wizard.select(Kind::Keyboard, "cz:qwerty");
        wizard.acknowledgement = true;
        let request = wizard.request().unwrap();
        let data = serde_json::to_string(&request).unwrap();
        let restored: Request = serde_json::from_str(&data).unwrap();
        assert_eq!(restored.locale, "en_GB.UTF-8");
        assert_eq!(restored.region, "cs_CZ.UTF-8");
        assert_eq!(restored.keyboard_variant, "qwerty");
        assert_eq!(restored.keyboard, "cz");
        assert_eq!(gib(1 << 30, &restored.region), "1,0");
        wizard.keyboard_variant = "invalid".into();
        assert!(wizard.request().is_err());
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
        for name in [
            "root",
            "live",
            "guest",
            "mail",
            "games",
            "nobody",
            "messagebus",
            "polkitd",
        ] {
            wizard.account.user = name.into();
            assert!(validate_account(&wizard.account).is_err());
            assert!(wizard.validate(4).is_err());
        }
        wizard.account.user = "user".into();
        assert!(wizard.validate(4).is_ok());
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

const fn mark(s: &str) -> &str {
    s
}
