use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

use std::thread;
use std::time::{Duration, Instant};
use uflinux_installer_core::*;
use uflinux_locale::Language;

use uflinux_installer_core::backend::*;
const LIVE: &str = "/run/uflinux-live";
const DRIVE_IN_USE: &str = mark("Drive is in use");
const FIELDS: &str = "PATH,TYPE,SIZE,RO,ROTA,MODEL,SERIAL,WWN,TRAN,MAJ:MIN,FSTYPE,UUID,PARTTYPE,PARTUUID,MOUNTPOINTS,PKNAME";

#[derive(Deserialize)]
struct BlockDevices {
    blockdevices: Vec<Device>,
}

fn block_devices(disk: Option<&str>) -> Result<Vec<Device>> {
    let mut args = vec!["--json", "--tree", "--bytes", "--paths", "--output", FIELDS];
    if let Some(disk) = disk {
        args.extend(["--", disk]);
    }
    let result: BlockDevices = serde_json::from_str(&text("lsblk", &args)?)?;
    Ok(result.blockdevices)
}

fn sys_device(device: &Device) -> PathBuf {
    Path::new("/sys/dev/block").join(&device.major_minor)
}

fn sequence(device: &Device) -> Option<u64> {
    fs::read_to_string(sys_device(device).join("diskseq"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn fingerprint(device: &Device) -> Result<String> {
    // A review is a review of a drive, so it is keyed on which drive this is:
    // its node, the kernel's instance number for it, its size and the identifiers
    // the hardware reports. What the drive happens to hold is left out, because
    // an installation is precisely what changes that. A partition formatted
    // moments before the first write, or a mount the live session finished while
    // the review was being read, would otherwise report an untouched drive as a
    // replaced one. The state of the partitions is verified again at the point
    // where the installer is about to write to them.
    let identity = json!({
        "path": device.path,
        "majorMinor": device.major_minor,
        "diskseq": device.diskseq,
        "size": device.size,
        "model": device.model,
        "serial": device.serial,
        "wwn": device.wwn,
    });
    Ok(blake3::hash(&serde_json::to_vec(&identity)?)
        .to_hex()
        .to_string())
}

fn path_matches(device: &Device) -> bool {
    device.path.starts_with("/dev/")
        && fs::metadata(&device.path).is_ok_and(|info| {
            let id = info.rdev();
            info.file_type().is_block_device()
                && device.major_minor == format!("{}:{}", libc::major(id), libc::minor(id))
        })
}

enum DriveUse {
    Idle,
    Lvm(BTreeSet<String>),
    Unavailable(&'static str),
}

fn active_swaps() -> Result<Vec<PathBuf>> {
    Ok(fs::read_to_string("/proc/swaps")?
        .lines()
        .skip(1)
        .filter_map(|line| fs::canonicalize(line.split_whitespace().next()?).ok())
        .collect())
}

fn drive_use(disk: &Device, swaps: &[PathBuf]) -> Result<DriveUse> {
    if ["/dev/dasd", "/dev/zram", "/dev/ram"]
        .iter()
        .any(|prefix| disk.path.starts_with(prefix))
        || disk.diskseq.filter(|&n| n != 0).is_none()
    {
        return Ok(DriveUse::Unavailable(mark("Unsupported drive")));
    }
    for device in disk.tree() {
        // Thin pools can expose a read-only mapping on a writable drive.
        if device.ro && matches!(device.kind.as_str(), "disk" | "part") {
            return Ok(DriveUse::Unavailable(mark("Drive is read-only")));
        }
        if device
            .mountpoints
            .iter()
            .flatten()
            .flatten()
            .any(|m| !m.is_empty())
        {
            return Ok(DriveUse::Unavailable(mark(
                "Drive contains mounted filesystems or live media",
            )));
        }
        if !path_matches(device)
            || fs::canonicalize(&device.path).is_ok_and(|path| swaps.contains(&path))
        {
            return Ok(DriveUse::Unavailable(DRIVE_IN_USE));
        }
    }
    lvm_holders(disk)
}

fn lvm_holders(disk: &Device) -> Result<DriveUse> {
    let devices: HashMap<_, _> = disk.tree().map(|d| (d.major_minor.as_str(), d)).collect();
    let disk_sys = sys_device(disk).canonicalize()?;
    let mut groups = BTreeSet::new();
    for device in devices.values() {
        let sys = sys_device(device);
        for holder in fs::read_dir(sys.join("holders"))? {
            let id = fs::read_to_string(holder?.path().join("dev"))?;
            if !devices.get(id.trim()).is_some_and(|d| d.kind == "lvm") {
                return Ok(DriveUse::Unavailable(DRIVE_IN_USE));
            }
        }
        match device.kind.as_str() {
            "disk" if device.major_minor == disk.major_minor => {}
            "part" if sys.canonicalize()?.parent() == Some(disk_sys.as_path()) => {}
            "lvm" => {
                let uuid = fs::read_to_string(sys.join("dm/uuid"))?;
                let Some(id) = uuid
                    .trim()
                    .strip_prefix("LVM-")
                    .and_then(|id| id.get(..64))
                    .filter(|id| id.bytes().all(|b| b.is_ascii_alphanumeric()))
                else {
                    return Ok(DriveUse::Unavailable(DRIVE_IN_USE));
                };
                // The device-mapper UUID begins with the VG and LV IDs, without hyphens.
                groups.insert(id[..32].to_owned());
                for slave in fs::read_dir(sys.join("slaves"))? {
                    let id = fs::read_to_string(slave?.path().join("dev"))?;
                    if !devices.contains_key(id.trim()) {
                        return Ok(DriveUse::Unavailable(DRIVE_IN_USE));
                    }
                }
            }
            _ => return Ok(DriveUse::Unavailable(DRIVE_IN_USE)),
        }
    }
    // An inactive VG has no device-mapper holders.
    Ok(if groups.is_empty() && !disk.tree().any(is_pv) {
        DriveUse::Idle
    } else {
        DriveUse::Lvm(groups)
    })
}

fn discover() -> Result<Discovery> {
    let arch = text("apk", &["--print-arch"])?;
    let mode = if Path::new("/sys/firmware/efi").exists() {
        "uefi"
    } else if arch == "x86_64" {
        "bios"
    } else {
        "native"
    };
    let swaps = active_swaps()?;
    let mut disks = Vec::new();
    for mut device in block_devices(None)?
        .into_iter()
        .filter(|d| d.kind == "disk" && d.size != 0)
    {
        device.diskseq = sequence(&device);
        let reason = match drive_use(&device, &swaps) {
            Ok(DriveUse::Idle | DriveUse::Lvm(_)) => None,
            Ok(DriveUse::Unavailable(reason)) => Some(reason),
            Err(_) => Some(mark("Could not verify drive availability")),
        };
        disks.push(Disk {
            fingerprint: fingerprint(&device)?,
            device,
            unavailable: reason.map(str::to_owned),
        });
    }
    Ok(Discovery {
        version: VERSION,
        arch,
        mode: mode.into(),
        disks,
    })
}

fn validate_request(request: &Request) -> Result<()> {
    if !request.ai.valid()
        || (request.oem && request.ai.config != uflinux_ai_client::Config::default())
        || !request.personalization.valid()
        || request.version != VERSION
        || !uflinux_locale::valid(&request.locale)
        || !(request.region == "auto" || uflinux_locale::valid(&request.region))
        || !uflinux_locale::valid_keyboard(&request.keyboard, &request.keyboard_variant)
        || !zones::valid(&request.timezone)
    {
        return Err(mark("Invalid installer request").into());
    }
    if request.oem {
        if !request.suites.is_empty()
            || !request.account.user.is_empty()
            || !request.account.password.is_empty()
            || !request.account.name.is_empty()
        {
            return Err(mark("Invalid installer request").into());
        }
    } else {
        validate_account(&request.account)?;
    }
    Ok(())
}

fn partition_identity(disk: &Device, part: &Device) -> bool {
    path_matches(part)
        && sys_device(&part)
            .canonicalize()
            .ok()
            .zip(sys_device(disk).canonicalize().ok())
            .is_some_and(|(child, parent)| child.parent() == Some(parent.as_path()))
}

fn check_disk(disk: &Device) -> Result<()> {
    if !path_matches(disk) || sequence(disk) != disk.diskseq {
        return Err(mark("Disk changed since review; review storage again").into());
    }
    Ok(())
}

fn wait_partitions(disk: &Device, paths: &[&str]) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        check_disk(disk)?;
        if let Ok(devices) = block_devices(Some(&disk.path)) {
            if let Some(current) = devices.first() {
                if paths.iter().all(|path| {
                    current.children.iter().any(|part| {
                        part.path == *path && part.kind == "part" && partition_identity(disk, part)
                    })
                }) {
                    return Ok(());
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(mark("The target partitions did not appear").into());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

const PREP_BYTES: u64 = 8 * 1024 * 1024;

fn is_guided_prep(part: &Device) -> bool {
    part.kind == "part" && part.size == PREP_BYTES && part.parttype.as_deref() == Some(PREP_GUID)
}

fn format_partition(disk: &Device, path: &str, fs: &str) -> Result<()> {
    check_disk(disk)?;
    let devices = block_devices(Some(&disk.path))?;
    let Some(part) = devices.first().and_then(|d| {
        d.children.iter().find(|p| {
            p.path == path
                && !p.ro
                && p.mountpoints
                    .iter()
                    .flatten()
                    .flatten()
                    .all(|m| m.is_empty())
                && partition_identity(disk, p)
        })
    }) else {
        return Err(mark("The target partition changed").into());
    };
    // wipefs removes signatures, but GRUB checks the entire PReP area.
    // Only the guided erase path owns this newly created partition.
    if fs == "prep" {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        if !is_guided_prep(part) {
            return Err(mark("The target partition changed").into());
        }
        let mut file = File::options()
            .write(true)
            .custom_flags(libc::O_EXCL | libc::O_NOFOLLOW)
            .open(path)?;
        let info = file.metadata()?;
        let id = info.rdev();
        check_disk(disk)?;
        if !info.file_type().is_block_device()
            || part.major_minor != format!("{}:{}", libc::major(id), libc::minor(id))
        {
            return Err(mark("The target partition changed").into());
        }
        io::copy(&mut io::repeat(0).take(PREP_BYTES), &mut file)?;
        file.sync_all()?;
        return Ok(());
    }
    let (tool, options) = match fs {
        "ext4" => ("mkfs.ext4", &["-F", "-E", "nodiscard"][..]),
        "vfat" => ("mkfs.vfat", &["-F", "32"][..]),
        _ => return Err(mark("Unsupported filesystem").into()),
    };
    let args = options.iter().copied().chain([path]).collect::<Vec<_>>();
    run(tool, &args, None, "", None)
}

fn refresh_disk(reviewed: &Device) -> Result<Device> {
    check_disk(reviewed)?;
    block_devices(Some(&reviewed.path))?
        .into_iter()
        .find(|device| device.path == reviewed.path && device.kind == "disk")
        .filter(|device| device.major_minor == reviewed.major_minor)
        .ok_or_else(|| mark("Disk changed since review; review storage again").into())
        .map(|mut device| {
            device.diskseq = reviewed.diskseq;
            device
        })
}

fn is_pv(device: &Device) -> bool {
    device.fstype.as_deref() == Some("LVM2_member")
}

#[derive(Deserialize)]
struct LvmReport {
    report: [PvList; 1],
}

#[derive(Deserialize)]
struct PvList {
    pv: Vec<PhysicalVolume>,
}

#[derive(Deserialize)]
struct PhysicalVolume {
    pv_name: String,
    pv_uuid: String,
    vg_uuid: String,
    vg_missing_pv_count: String,
    pv_count: String,
}

// The scan is restricted to this disk. Any missing PV can therefore mean
// that erasing even an inactive VG would also damage another disk.
fn local_groups(disk: &Device, volumes: &[PhysicalVolume]) -> Result<HashMap<String, String>> {
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut groups = HashMap::new();
    for pv in volumes {
        let device = disk
            .tree()
            .find(|d| d.path == pv.pv_name && matches!(d.kind.as_str(), "disk" | "part"))
            .ok_or(DRIVE_IN_USE)?;
        if pv.pv_uuid.is_empty()
            || !seen.insert(&pv.pv_name)
            || !ids.insert(&pv.pv_uuid)
            || (is_pv(device) && device.uuid.as_ref().is_some_and(|id| id != &pv.pv_uuid))
        {
            return Err(DRIVE_IN_USE.into());
        }
        if pv.vg_uuid.is_empty() {
            continue; // An unassigned physical volume has no other members.
        }
        let id = pv.vg_uuid.replace('-', "");
        let count = volumes.iter().filter(|v| v.vg_uuid == pv.vg_uuid).count();
        if id.len() != 32
            || !id.bytes().all(|b| b.is_ascii_alphanumeric())
            || pv.vg_missing_pv_count != "0"
            || pv.pv_count.parse::<usize>() != Ok(count)
        {
            return Err(DRIVE_IN_USE.into());
        }
        groups.insert(id, pv.vg_uuid.clone());
    }
    if disk.tree().any(|d| is_pv(d) && !seen.contains(&d.path)) {
        return Err(DRIVE_IN_USE.into());
    }
    Ok(groups)
}

fn prepare_erase(reviewed: &Device) -> Result<Device> {
    for attempt in 0..2 {
        let disk = refresh_disk(reviewed)?;
        let active = match drive_use(&disk, &active_swaps()?)? {
            DriveUse::Unavailable(reason) => return Err(reason.into()),
            DriveUse::Idle => BTreeSet::new(),
            DriveUse::Lvm(groups) => groups,
        };
        let devices = disk
            .tree()
            .filter(|d| matches!(d.kind.as_str(), "disk" | "part"))
            .map(|d| d.path.as_str())
            .collect::<Vec<_>>()
            .join(",");
        // Query even when lsblk has no cached filesystem signature. Validate
        // every group before attempting to deactivate any of the active ones.
        let report = text(
            "pvs",
            &[
                "--readonly",
                "--devices",
                &devices,
                "--reportformat",
                "json",
                "-o",
                "pv_name,pv_uuid,vg_uuid,vg_missing_pv_count,pv_count",
            ],
        )?;
        let report: LvmReport = serde_json::from_str(&report)?;
        let local = local_groups(&disk, &report.report[0].pv)?;
        if active.is_empty() {
            check_disk(&disk)?;
            return Ok(disk);
        }
        if attempt != 0 || !active.iter().all(|id| local.contains_key(id)) {
            return Err(DRIVE_IN_USE.into());
        }
        for group in active {
            check_disk(&disk)?;
            let select = format!("vg_uuid={} && vg_missing_pv_count=0", local[&group]);
            text(
                "vgchange",
                &["--devices", &devices, "-an", "--select", &select],
            )?;
        }
    }
    Err(DRIVE_IN_USE.into())
}

fn erase(state: &Discovery, disk: &Device) -> Result<(String, String)> {
    let (layout, boot_no, root_no) = state.layout()?;
    let disk = &prepare_erase(disk)?;
    let separator = if disk.path.ends_with(|ch: char| ch.is_ascii_digit()) {
        "p"
    } else {
        ""
    };
    let boot = format!("{}{separator}{boot_no}", disk.path);
    let root = format!("{}{separator}{root_no}", disk.path);
    for part in &disk.children {
        check_disk(disk)?;
        if !partition_identity(disk, part) {
            return Err(mark("The target partition changed").into());
        }
        run(
            "wipefs",
            &["--all", "--lock=yes", &part.path],
            None,
            "",
            None,
        )?;
    }
    check_disk(disk)?;
    let table = format!("label: gpt\n{}\n", layout.join("\n"));
    run(
        "sfdisk",
        &[
            "--lock=yes",
            "--wipe",
            "always",
            "--wipe-partitions",
            "always",
            &disk.path,
        ],
        Some(table.as_bytes()),
        "",
        None,
    )?;
    if state.arch == "ppc64le" {
        let prep = format!("{}{separator}1", disk.path);
        wait_partitions(disk, &[&prep, &boot, &root])?;
        format_partition(disk, &prep, "prep")?;
    } else {
        wait_partitions(disk, &[&boot, &root])?;
    }
    format_partition(disk, &boot, state.boot_fs())?;
    Ok((boot, root))
}

fn sync_mount(path: &Path) -> Result<()> {
    let dir = File::open(path)?;
    if unsafe { libc::syncfs(dir.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

fn execute(request: Request) -> Result<()> {
    if unsafe { libc::geteuid() } != 0 || !Path::new(LIVE).exists() {
        return Err(mark("The installer backend requires the UFlinux live session").into());
    }
    validate_request(&request)?;
    let _lock = lock()?;
    let state = discover()?;
    validate_suites(&request.suites, &state.arch)?;
    if request.nvidia
        && (state.arch != "x86_64"
            || text("/usr/sbin/uflinux-install", &["--nvidia-supported"])? != "true")
    {
        return Err(mark("NVIDIA hardware changed since review").into());
    }
    let disk = &state.validate_storage(&request.storage)?.device;
    let repositories = fs::read_to_string("/etc/apk/repositories")?;
    let media: Vec<_> = repositories
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix("v3 "))
        .filter(|line| {
            line.starts_with('/')
                && Path::new(line).join(".boot_repository").is_file()
                && Path::new(line)
                    .join(&state.arch)
                    .join("Packages.adb")
                    .is_file()
        })
        .collect();
    if media.is_empty() {
        return Err(mark("Signed installation media repository is unavailable").into());
    }
    if matches!(state.arch.as_str(), "x86_64" | "aarch64" | "riscv64")
        && !media.iter().any(|directory| {
            Path::new(directory)
                .join("kernels")
                .join(&state.arch)
                .join("Packages.adb")
                .is_file()
        })
    {
        return Err(mark("Installation media is missing its kernel repository").into());
    }
    if state.mode == "uefi" && !Path::new("/sys/firmware/efi/efivars").is_dir() {
        return Err(mark("UEFI variables are unavailable").into());
    }
    event("phase", mark("Preparing storage"));
    const STORAGE: &str = "/usr/libexec/uflinux-storage";
    text(STORAGE, &["check", &disk.path])?;
    let (boot, pv) = erase(&state, disk)?;
    wait_partitions(disk, &[&boot, &pv])?;
    // Give the backend and its tools a private mount view.
    if unsafe { libc::unshare(libc::CLONE_NEWNS) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    if unsafe {
        libc::mount(
            std::ptr::null(),
            c"/".as_ptr(),
            std::ptr::null(),
            libc::MS_REC | libc::MS_PRIVATE,
            std::ptr::null(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let temp = tempfile::Builder::new()
        .prefix("uflinux-target-")
        .tempdir_in("/run")?
        .keep();
    check_disk(disk)?;
    let vg = text(STORAGE, &["create", &pv])?;
    struct Active(String);
    impl Drop for Active {
        fn drop(&mut self) {
            let _ = text("vgchange", &["-an", &self.0]);
        }
    }
    let _active = Active(vg.clone());
    let root = format!("/dev/{vg}/root");
    let home = format!("/dev/{vg}/home");
    let target = temp.as_path();
    let home_dir = target.join("home");
    let home_str = home_dir.to_str().ok_or(mark("Invalid home path"))?;
    let target_str = target.to_str().ok_or(mark("Invalid target path"))?;
    let boot_dir = target.join("boot");
    let boot_str = boot_dir.to_str().ok_or(mark("Invalid boot path"))?;
    if let Err(error) = run(
        "mount",
        &["-t", "xfs", "-o", "discard", &root, target_str],
        None,
        "",
        None,
    ) {
        let _ = fs::remove_dir(target);
        return Err(error);
    }
    let mut mounted_home = false;
    let mut mounted_boot = false;
    let result = (|| -> Result<()> {
        for entry in fs::read_dir(target)? {
            if !matches!(entry?.file_name().to_str(), Some("boot" | "lost+found")) {
                return Err(
                    mark("Target root must be empty apart from boot and lost+found").into(),
                );
            }
        }
        match fs::symlink_metadata(&boot_dir) {
            Ok(meta) if !meta.file_type().is_dir() => {
                return Err(mark("Target boot must be a normal directory").into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(&boot_dir)?,
            Err(e) => return Err(e.into()),
        }
        fs::create_dir(&home_dir)?;
        run(
            "mount",
            &["-t", "xfs", "-o", "discard", &home, home_str],
            None,
            "",
            None,
        )?;
        mounted_home = true;
        run(
            "mount",
            &["-t", state.boot_fs(), &boot, boot_str],
            None,
            "",
            None,
        )?;
        mounted_boot = true;
        event("phase", mark("Installing system packages and bootloader"));
        let payload = serde_json::to_vec(&json!({
            "ai":request.ai,"personalization":request.personalization, "oem": request.oem, "target": target_str, "boot_disk": if state.mode == "uefi" { None } else { Some(&disk.path) },
            "boot_mode": state.mode, "account": request.account,
            "locale": request.locale, "region":request.region, "keyboard_variant":request.keyboard_variant, "keyboard": request.keyboard, "timezone": request.timezone,
            "suites":request.suites, "nvidia":request.nvidia,
        }))?;
        run(
            "/usr/sbin/uflinux-install",
            &["--apply-mounted"],
            Some(&payload),
            &request.account.password,
            Some(Language::from_code(&request.locale)),
        )?;
        event("phase", mark("Finishing installation"));
        sync_mount(&home_dir)?;
        sync_mount(&boot_dir)?;
        sync_mount(target)?;
        Ok(())
    })();
    let boot_cleanup = if mounted_boot {
        run("umount", &[boot_str], None, "", None)
    } else {
        Ok(())
    };
    let home_cleanup = if mounted_home {
        run("umount", &[home_str], None, "", None)
    } else {
        Ok(())
    };
    let root_cleanup = run("umount", &[target_str], None, "", None);
    if boot_cleanup.is_err() || home_cleanup.is_err() || root_cleanup.is_err() {
        event("log", mark("Could not unmount an installation filesystem"));
    }
    let cleanup = boot_cleanup
        .and(home_cleanup)
        .and(root_cleanup)
        .and_then(|_| Ok(fs::remove_dir(target)?));
    result.and(cleanup)?;
    event("complete", mark("Installation complete"));
    Ok(())
}

fn main() -> std::process::ExitCode {
    let result: Result<()> = (|| match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [arg] if arg == "--discover" => {
            serde_json::to_writer(io::stdout().lock(), &discover()?)?;
            Ok(())
        }
        [arg] if arg == "--install" => execute(serde_json::from_slice(&request()?)?),
        _ => Err(mark("Invalid backend operation").into()),
    })();
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            event("error", &error.to_string());
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_expected_prep_partition_can_be_zeroed() {
        let mut part = Device {
            kind: "part".into(),
            size: PREP_BYTES,
            parttype: Some(PREP_GUID.into()),
            ..Default::default()
        };
        assert!(is_guided_prep(&part));
        part.kind = "disk".into();
        assert!(!is_guided_prep(&part));
        part.kind = "part".into();
        part.size *= 2;
        assert!(!is_guided_prep(&part));
        part.size = PREP_BYTES;
        part.parttype = Some(BIOS_GUID.into());
        assert!(!is_guided_prep(&part));
    }

    #[test]
    fn disk_identity_changes_the_fingerprint() {
        let mut disk = Device {
            diskseq: Some(12),
            path: "/dev/vda".into(),
            major_minor: "254:0".into(),
            ..Default::default()
        };
        let original = fingerprint(&disk).unwrap();
        // What the drive holds is the first thing an installation changes, so a
        // filesystem appearing on a partition, or the live session finishing a
        // mount of one, leaves the reviewed drive the drive it was shown.
        let formatted = Device {
            fstype: Some("gpt".into()),
            children: vec![Device {
                path: "/dev/vda1".into(),
                fstype: Some("vfat".into()),
                mountpoints: Some(vec![Some("/mnt".into())]),
                ..Default::default()
            }],
            ..disk.clone()
        };
        assert_eq!(original, fingerprint(&formatted).unwrap());
        disk.diskseq = Some(13);
        assert_ne!(original, fingerprint(&disk).unwrap());
        assert!(
            check_disk(&Device {
                path: "/tmp/never-a-block-device".into(),
                ..disk
            })
            .is_err()
        );
    }

    #[test]
    fn inactive_physical_volume_requires_metadata_check() {
        // Absolute fixture paths let sys_device() resolve the temporary tree with Path::join.
        // Probe the classifier only. No device nodes or storage commands are involved.
        let tree = tempfile::tempdir().unwrap();
        let disk_path = tree.path().join("vda");
        let pv_path = disk_path.join("vda1");
        fs::create_dir_all(disk_path.join("holders")).unwrap();
        fs::create_dir_all(pv_path.join("holders")).unwrap();
        let disk = Device {
            path: "/dev/vda".into(),
            kind: "disk".into(),
            size: 64 << 30,
            diskseq: Some(42),
            major_minor: disk_path.display().to_string(),
            children: vec![Device {
                kind: "part".into(),
                path: "/dev/vda1".into(),
                fstype: Some("LVM2_member".into()),
                uuid: Some("physical-volume-A".into()),
                major_minor: pv_path.display().to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let use_state = lvm_holders(&disk).unwrap();
        assert!(matches!(use_state, DriveUse::Lvm(groups) if groups.is_empty()));
    }

    #[test]
    fn all_group_members_must_be_accounted_for_on_the_selected_disk() {
        let disk = Device {
            kind: "disk".into(),
            children: [1, 2]
                .into_iter()
                .map(|n| Device {
                    path: format!("/dev/vda{n}"),
                    kind: "part".into(),
                    fstype: Some("LVM2_member".into()),
                    uuid: Some(format!("pv{n}")),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let pv = |n, group: &str, count: &str, missing: &str| PhysicalVolume {
            pv_name: format!("/dev/vda{n}"),
            pv_uuid: format!("pv{n}"),
            vg_uuid: group.repeat(32),
            pv_count: count.into(),
            vg_missing_pv_count: missing.into(),
        };
        assert!(local_groups(&disk, &[]).is_err());
        assert!(local_groups(&disk, &[pv(1, "a", "1", "0")]).is_err());
        for (count, missing) in [("2", "1"), ("2", "0"), ("1", "")] {
            assert!(
                local_groups(&disk, &[pv(1, "a", "1", "0"), pv(2, "b", count, missing)]).is_err()
            );
        }
        let groups = local_groups(&disk, &[pv(1, "a", "2", "0"), pv(2, "a", "2", "0")]).unwrap();
        assert_eq!(groups.len(), 1);
    }

    #[test]
    fn logs_are_redacted_before_truncation_and_control_removal() {
        let secret = "installation-password";
        let line = format!("{}\x1b{secret}\n", "a".repeat(1000));
        let cleaned = clean_log_line(line.as_bytes(), secret);
        assert!(cleaned.ends_with("[redacted]"));
        assert!(!cleaned.contains(secret));
        assert!(!cleaned.contains(char::is_control));
        assert_eq!(clean_log_line(&vec![b'a'; 2048], secret).len(), 1024);
    }
}

const fn mark(s: &str) -> &str {
    s
}
