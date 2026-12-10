use serde::Deserialize;
use serde_json::json;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use uflinux_installer_core::*;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const LIVE: &str = "/run/uflinux-live";
const FIELDS: &str = "PATH,TYPE,SIZE,RO,ROTA,MODEL,SERIAL,WWN,TRAN,MAJ:MIN,FSTYPE,UUID,PARTTYPE,PARTUUID,MOUNTPOINTS,PKNAME";

fn event(kind: &str, message: &str) {
    // Cleanup must continue even if the frontend has disconnected.
    let mut out = io::stdout().lock();
    let _ = serde_json::to_writer(
        &mut out,
        &Event {
            version: VERSION,
            event: kind.into(),
            message: message.into(),
        },
    );
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn text(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program).args(args).output()?;
    if !output.status.success() {
        return Err(format!(
            "{program} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().into())
}

fn clean_log_line(line: &[u8], secret: &str) -> String {
    let decoded = String::from_utf8_lossy(line);
    let message = if secret.is_empty() {
        decoded.into_owned()
    } else {
        decoded.replace(secret, "[redacted]")
    };
    message
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(1024)
        .collect()
}

fn run(program: &str, args: &[&str], input: Option<&[u8]>, secret: &str) -> Result<()> {
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg("exec 2>&1; exec \"$@\"")
        .arg("uflinux-installer")
        .arg(program)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let write = input.map(|bytes| child.stdin.take().expect("piped stdin").write_all(bytes));
    let mut log = BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut line = Vec::new();
    loop {
        line.clear();
        // Drain one physical line with bounded memory. Oversized lines are discarded whole.
        let mut oversized = false;
        let mut read = false;
        loop {
            let buffer = log.fill_buf()?;
            if buffer.is_empty() {
                break;
            }
            read = true;
            let end = buffer.iter().position(|&b| b == b'\n');
            let count = end.map_or(buffer.len(), |i| i + 1);
            oversized |= line.len() + count > 8192;
            if !oversized {
                line.extend_from_slice(&buffer[..count]);
            }
            log.consume(count);
            if end.is_some() {
                break;
            }
        }
        if !read {
            break;
        }
        if oversized {
            continue;
        }
        let message = clean_log_line(&line, secret);
        if !message.is_empty() {
            event("log", &message);
        }
    }
    let status = child.wait()?;
    if let Some(write) = write {
        write?;
    }
    if !status.success() {
        return Err(format!("{program} failed ({status})").into());
    }
    Ok(())
}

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

fn unavailable(disk: &Device, swaps: &[PathBuf]) -> Result<Option<&'static str>> {
    if ["/dev/dasd", "/dev/zram", "/dev/ram"]
        .iter()
        .any(|prefix| disk.path.starts_with(prefix))
        || disk.diskseq.filter(|&n| n != 0).is_none()
    {
        return Ok(Some("Unsupported drive"));
    }
    for device in disk.tree() {
        if device.ro {
            return Ok(Some("Drive is read-only"));
        }
        if device
            .mountpoints
            .iter()
            .flatten()
            .flatten()
            .any(|m| !m.is_empty())
        {
            return Ok(Some("Drive contains mounted filesystems or live media"));
        }
        if !matches!(device.kind.as_str(), "disk" | "part")
            || !path_matches(device)
            || fs::read_dir(sys_device(device).join("holders"))?
                .next()
                .is_some()
            || fs::canonicalize(&device.path).is_ok_and(|path| swaps.contains(&path))
        {
            return Ok(Some("Drive is in use"));
        }
    }
    Ok(None)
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
    let swaps = fs::read_to_string("/proc/swaps")?
        .lines()
        .skip(1)
        .filter_map(|line| fs::canonicalize(line.split_whitespace().next()?).ok())
        .collect::<Vec<_>>();
    let mut disks = Vec::new();
    for mut device in block_devices(None)?
        .into_iter()
        .filter(|d| d.kind == "disk")
    {
        device.diskseq = sequence(&device);
        let reason =
            unavailable(&device, &swaps).unwrap_or(Some("Could not verify drive availability"));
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
    if request.version != VERSION
        || !matches!(request.locale.as_str(), "en_US.UTF-8" | "cs_CZ.UTF-8")
        || !zones::valid(&request.timezone)
        || !(1..=32).contains(&request.keyboard.len())
        || !request
            .keyboard
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    {
        return Err("Invalid installer request".into());
    }
    validate_account(&request.account)?;
    Ok(())
}

fn prepared_preflight(state: &Discovery, disk: &Device, boot: &str) -> Result<()> {
    if state.mode != "native"
        && text("blkid", &["--probe", "-s", "VERSION", "-o", "value", boot])? != "FAT32"
    {
        return Err("The boot partition must be FAT32".into());
    }
    if state.mode == "native"
        && !disk.children.iter().any(|p| {
            p.parttype.as_ref().is_some_and(|t| {
                t.eq_ignore_ascii_case(PREP_GUID) || matches!(t.as_str(), "41" | "0x41")
            })
        })
    {
        return Err("PowerPC requires a PReP boot partition".into());
    }
    if state.mode == "bios" {
        let data: serde_json::Value =
            serde_json::from_str(&text("sfdisk", &["--json", &disk.path])?)?;
        let table = &data["partitiontable"];
        let parts = table["partitions"]
            .as_array()
            .ok_or("Cannot inspect BIOS partitions")?;
        let sector = table["sectorsize"].as_u64().unwrap_or(512);
        let good = match table["label"].as_str() {
            Some("gpt") => {
                let mut bios = parts.iter().filter(|p| {
                    p["type"]
                        .as_str()
                        .is_some_and(|t| t.eq_ignore_ascii_case(BIOS_GUID))
                });
                bios.next().is_some_and(|p| {
                    p["size"].as_u64().unwrap_or(0).saturating_mul(sector) >= 1_048_576
                }) && bios.next().is_none()
            }
            Some("dos") => {
                !parts.is_empty()
                    && parts.iter().all(|p| {
                        p["start"].as_u64().unwrap_or(0).saturating_mul(sector) >= 1_048_576
                    })
            }
            _ => false,
        };
        if !good {
            return Err("The drive has no compatible BIOS boot layout".into());
        }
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
        return Err("Disk changed since review; review storage again".into());
    }
    Ok(())
}

fn wait_partitions(disk: &Device, paths: [&str; 2]) -> Result<()> {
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
            return Err("The target partitions did not appear".into());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn format_partition(disk: &Device, path: &str, fs: &str) -> Result<()> {
    check_disk(disk)?;
    let devices = block_devices(Some(&disk.path))?;
    if !devices.first().is_some_and(|d| {
        d.children.iter().any(|p| {
            p.path == path
                && !p.ro
                && p.mountpoints
                    .iter()
                    .flatten()
                    .flatten()
                    .all(|m| m.is_empty())
                && partition_identity(disk, p)
        })
    }) {
        return Err("The target partition changed".into());
    }
    let (tool, options) = match fs {
        "xfs" => ("mkfs.xfs", &["-f", "-K"][..]),
        "f2fs" => ("mkfs.f2fs", &["-f", "-t", "0"][..]),
        "ext4" => ("mkfs.ext4", &["-F", "-E", "nodiscard"][..]),
        "vfat" => ("mkfs.vfat", &["-F", "32"][..]),
        _ => return Err("Unsupported filesystem".into()),
    };
    let args = options.iter().copied().chain([path]).collect::<Vec<_>>();
    run(tool, &args, None, "")
}

fn erase(state: &Discovery, disk: &Device, fs: Filesystem) -> Result<(String, String)> {
    let (layout, boot_no, root_no) = state.layout()?;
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
            return Err("The target partition changed".into());
        }
        run("wipefs", &["--all", "--lock=yes", &part.path], None, "")?;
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
    )?;
    wait_partitions(disk, [&boot, &root])?;
    if disk.rota {
        format_partition(disk, &root, fs.name())?;
        format_partition(disk, &boot, state.boot_fs())?;
    } else {
        thread::scope(|scope| {
            let worker = scope.spawn(|| format_partition(disk, &boot, state.boot_fs()));
            let root_result = format_partition(disk, &root, fs.name());
            let boot_result = worker
                .join()
                .map_err(|_| "Boot formatter stopped unexpectedly")?;
            root_result.and(boot_result)
        })?;
    }
    Ok((boot, root))
}

fn lock() -> Result<File> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open("/run/uflinux-install.lock")?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("Another UFLinux installation is already running".into());
    }
    Ok(file)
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
        return Err("The installer backend requires the UFLinux live session".into());
    }
    validate_request(&request)?;
    let _lock = lock()?;
    let state = discover()?;
    let disk = &state.validate_storage(&request.storage)?.device;
    let repositories = fs::read_to_string("/etc/apk/repositories")?;
    let media: Vec<_> = repositories
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('/') && Path::new(line).join(".boot_repository").is_file())
        .collect();
    if media.is_empty() {
        return Err("Signed installation media repository is unavailable".into());
    }
    if matches!(state.arch.as_str(), "x86_64" | "aarch64")
        && !media.iter().any(|directory| {
            Path::new(directory)
                .join("kernels")
                .join(&state.arch)
                .join("Packages.adb")
                .is_file()
        })
    {
        return Err("Installation media is missing its kernel repository".into());
    }
    if state.mode == "uefi" && !Path::new("/sys/firmware/efi/efivars").is_dir() {
        return Err("UEFI variables are unavailable".into());
    }
    event("phase", "Preparing storage");
    let (boot, root) = if request.storage.mode == "erase" {
        erase(&state, disk, request.storage.filesystem)?
    } else {
        prepared_preflight(&state, disk, &request.storage.boot)?;
        (request.storage.boot.clone(), request.storage.root.clone())
    };
    wait_partitions(disk, [&boot, &root])?;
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
    let target = temp.as_path();
    let target_str = target.to_str().ok_or("Invalid target path")?;
    let boot_dir = target.join("boot");
    let boot_str = boot_dir.to_str().ok_or("Invalid boot path")?;
    if let Err(error) = run(
        "mount",
        &["-t", request.storage.filesystem.name(), &root, target_str],
        None,
        "",
    ) {
        let _ = fs::remove_dir(target);
        return Err(error);
    }
    let mut mounted_boot = false;
    let result = (|| -> Result<()> {
        for entry in fs::read_dir(target)? {
            if !matches!(entry?.file_name().to_str(), Some("boot" | "lost+found")) {
                return Err("Target root must be empty apart from boot and lost+found".into());
            }
        }
        match fs::symlink_metadata(&boot_dir) {
            Ok(meta) if !meta.file_type().is_dir() => {
                return Err("Target boot must be a normal directory".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(&boot_dir)?,
            Err(e) => return Err(e.into()),
        }
        run("mount", &["-t", state.boot_fs(), &boot, boot_str], None, "")?;
        mounted_boot = true;
        event("phase", "Installing system packages and bootloader");
        let payload = serde_json::to_vec(&json!({
            "target": target_str, "boot_disk": if state.mode == "uefi" { None } else { Some(&disk.path) },
            "boot_mode": state.mode, "filesystem": request.storage.filesystem, "account": request.account,
            "locale": request.locale, "keyboard": request.keyboard, "timezone": request.timezone,
            "online": request.online,
        }))?;
        run(
            "/usr/sbin/uflinux-install",
            &["--apply-mounted"],
            Some(&payload),
            &request.account.password,
        )?;
        event("phase", "Finishing installation");
        sync_mount(&boot_dir)?;
        sync_mount(target)?;
        Ok(())
    })();
    let boot_cleanup = if mounted_boot {
        run("umount", &[boot_str], None, "")
    } else {
        Ok(())
    };
    let root_cleanup = run("umount", &[target_str], None, "");
    if boot_cleanup.is_err() || root_cleanup.is_err() {
        event("log", "Could not unmount an installation filesystem");
    }
    let cleanup = boot_cleanup
        .and(root_cleanup)
        .and_then(|_| Ok(fs::remove_dir(target)?));
    result.and(cleanup)?;
    event("complete", "Installation complete");
    Ok(())
}

fn main() -> std::process::ExitCode {
    let result: Result<()> = (|| match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [arg] if arg == "--discover" => {
            serde_json::to_writer(io::stdout().lock(), &discover()?)?;
            Ok(())
        }
        [arg] if arg == "--install" => {
            let mut raw = Vec::new();
            io::stdin().take(65_537).read_to_end(&mut raw)?;
            if raw.len() > 65_536 {
                return Err("Installer request too large".into());
            }
            let request = serde_json::from_slice(&raw)?;
            execute(request)
        }
        _ => Err("Invalid backend operation".into()),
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
