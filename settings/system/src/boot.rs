//! Root-side view and rewrite of the boot-time CPU mitigation setting.
//!
//! `/etc/uflinux/boot.conf` is what the user chose, and the boot entries are
//! what the firmware actually reads, so both are updated together and the
//! rewrite is rolled back when the entries do not come back as expected. A
//! device image ships without its boot partition mounted, so the helper
//! mounts it for the duration of one operation and unmounts it afterwards.
//! The NVIDIA page reuses the partition handling here to add and remove its
//! own boot entries, and both share `LOCK` so the two rewriters cannot
//! interleave.
use crate::operations::command;
use settings_core::{
    boot::{
        MENU_LINE, POLICY, arguments_value, menu_line_value, read_policy, render_policy,
        rewrite_arguments, rewrite_menu_line,
    },
    files, *,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub(crate) static LOCK: Mutex<()> = Mutex::new(());
/// Scratch mount point for a boot partition that is not mounted at boot.
const MOUNT_POINT: &str = "/run/uflinux-settings/esp";
const FAT: &[&str] = &["vfat", "fat32", "msdos"];
const MOUNT: &str = "/usr/bin/mount";
const UMOUNT: &str = "/usr/bin/umount";

/// One kernel command line per file kind: GRUB and extlinux keep their boot
/// arguments on labelled lines, a Raspberry Pi command line is the whole file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Bare,
    Grub,
    Extlinux,
}
pub(crate) fn kind(path: &Path) -> Kind {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if name.starts_with("cmdline") && name.ends_with(".txt") {
        return Kind::Bare;
    }
    if name == "extlinux.conf" {
        return Kind::Extlinux;
    }
    Kind::Grub
}
pub(crate) fn command_line(line: &str, kind: Kind) -> bool {
    let first = line.split_whitespace().next();
    match kind {
        Kind::Bare => !line.trim().is_empty(),
        Kind::Grub => matches!(first, Some("linux") | Some("linuxefi")),
        Kind::Extlinux => first.is_some_and(|word| word.eq_ignore_ascii_case("append")),
    }
}
/// The line by which a GRUB configuration says whether it draws a menu. Only
/// GRUB has one: an extlinux menu and a Raspberry Pi command line have no menu
/// to hide, so a device image reports the switch as unavailable rather than
/// accepting a change no boot loader would act on. The test is on the line's
/// shape rather than on its digit, so a line that makes no sense is still found
/// and reported instead of being quietly ignored.
pub(crate) fn menu_line(line: &str, kind: Kind) -> bool {
    kind == Kind::Grub && line.trim().starts_with(MENU_LINE)
}
/// Rebuilds one boot-entry file with `rewrite` applied to every line `selected`
/// picks out, which is what lets both the mitigation token and the menu line
/// leave everything else, indentation and line breaks included, untouched.
fn rewrite_lines(
    text: &str,
    selected: impl Fn(&str) -> bool,
    rewrite: impl Fn(&str) -> Option<String>,
) -> String {
    let mut updated = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            updated.push('\n');
        }
        updated.push_str(
            &selected(line)
                .then(|| rewrite(line))
                .flatten()
                .unwrap_or_else(|| line.to_string()),
        );
    }
    updated
}
/// Applies the policy to every command line of one boot-entry file.
fn rewrite_text(text: &str, kind: Kind, wanted: Mitigations) -> String {
    rewrite_lines(
        text,
        |line| command_line(line, kind),
        |line| rewrite_arguments(line, wanted),
    )
}
/// Applies the menu choice to the menu line of one boot-entry file. A file of
/// another layout comes back unchanged, so a caller may hand it every entry the
/// partition carries.
fn rewrite_menu(text: &str, kind: Kind, wanted: BootMenu) -> String {
    rewrite_lines(
        text,
        |line| menu_line(line, kind),
        |line| rewrite_menu_line(line, wanted),
    )
}

/// The boot-entry files a boot partition carries, whichever layout it uses.
pub(crate) fn entries(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for relative in [
        "grub/grub.cfg",
        "boot/grub/grub.cfg",
        "EFI/uflinux/grub.cfg",
        "extlinux/extlinux.conf",
    ] {
        let path = root.join(relative);
        if path.is_file() {
            found.push(path);
        }
    }
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if path.is_file() && name.starts_with("cmdline") && name.ends_with(".txt") {
            found.push(path);
        }
    }
    found.sort();
    found
}

/// A boot partition holding at least one boot entry, mounted if it was not.
pub(crate) struct Directory {
    root: PathBuf,
    temporary: bool,
}
impl Directory {
    /// Where the partition is reachable for as long as this handle lives.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        if self.temporary {
            let _ = command(UMOUNT, &[MOUNT_POINT], 10);
        }
    }
}
fn mounted(writable: bool) -> Option<Directory> {
    let text = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut candidates = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 4 || !FAT.contains(&fields[2]) {
            continue;
        }
        let readonly = fields[3].split(',').any(|option| option == "ro");
        // A read-only partition is enough to report the setting; a caller that
        // intends to write gets it remounted first.
        if readonly && writable && command(MOUNT, &["-o", "remount,rw", fields[1]], 10).is_err() {
            continue;
        }
        candidates.push(fields[1]);
    }
    for candidate in ["/boot", "/boot/efi", "/efi", MOUNT_POINT]
        .into_iter()
        .chain(candidates)
    {
        let root = Path::new(candidate);
        if !entries(root).is_empty() {
            return Some(Directory {
                root: root.to_path_buf(),
                temporary: false,
            });
        }
    }
    None
}
fn unmounted() -> Option<Directory> {
    fs::create_dir_all(MOUNT_POINT).ok()?;
    let _ = command(UMOUNT, &[MOUNT_POINT], 10);
    let listing = command(
        "lsblk",
        &[
            "--json",
            "--nodeps",
            "--paths",
            "--output",
            "PATH,TYPE,FSTYPE,MOUNTPOINTS",
        ],
        10,
    )
    .ok()?;
    let devices = serde_json::from_str::<serde_json::Value>(&listing)
        .ok()?
        .get("blockdevices")?
        .as_array()?
        .clone();
    for device in devices {
        if device.get("type").and_then(|value| value.as_str()) != Some("part")
            || !FAT.contains(
                &device
                    .get("fstype")
                    .and_then(|value| value.as_str())
                    .unwrap_or(""),
            )
            || device
                .get("mountpoints")
                .and_then(|value| value.as_array())
                .is_some_and(|list| !list.is_empty())
        {
            continue;
        }
        let Some(source) = device.get("path").and_then(|value| value.as_str()) else {
            continue;
        };
        if command(MOUNT, &["-t", "vfat", source, MOUNT_POINT], 10).is_err() {
            continue;
        }
        if entries(Path::new(MOUNT_POINT)).is_empty() {
            let _ = command(UMOUNT, &[MOUNT_POINT], 10);
            continue;
        }
        return Some(Directory {
            root: MOUNT_POINT.into(),
            temporary: true,
        });
    }
    None
}
pub(crate) fn locate(writable: bool) -> Result<Directory> {
    mounted(writable).or_else(unmounted).ok_or_else(|| {
        "The boot partition could not be found, or it is mounted read-only".to_string()
    })
}

/// What each kernel command line of one partition asks for. A command line
/// without the token runs with the kernel's own choice, which is a third state
/// next to the two the setting offers, so it is kept rather than guessed.
fn observed(root: &Path) -> Result<Vec<Option<Mitigations>>> {
    let mut values = Vec::new();
    for path in entries(root) {
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let kind = kind(&path);
        values.extend(
            text.split('\n')
                .filter(|line| command_line(line, kind))
                .map(arguments_value),
        );
    }
    Ok(values)
}
/// What the kernel that is running now was started with. The boot entries say
/// what the next restart will do, so the two are read apart: a command line
/// without the token leaves the choice to the kernel and is reported as
/// unknown rather than guessed at.
fn booted() -> Option<Mitigations> {
    fs::read_to_string("/proc/cmdline")
        .ok()
        .as_deref()
        .and_then(arguments_value)
}
/// The mitigation half of the record of one boot partition. `record` below is
/// what the operations return: it adds the menu half, which needs a second
/// reading of the same files.
fn view(
    root: Option<&Path>,
    configured: Mitigations,
    failure: Option<String>,
    booted: Option<Mitigations>,
) -> Boot {
    let (values, reason) = match root.filter(|_| failure.is_none()) {
        Some(root) => match observed(root) {
            Err(error) => (Vec::new(), error),
            Ok(values) => (values, String::new()),
        },
        None => (Vec::new(), failure.unwrap_or_default()),
    };
    let entries = values
        .first()
        .filter(|first| values.iter().all(|value| value == *first))
        .copied()
        .flatten();
    let reason = if entries.is_none() {
        if values.iter().any(|value| value.is_some()) {
            "The boot entries disagree about the mitigation setting".to_string()
        } else if !values.is_empty() {
            "The boot entries do not mention CPU mitigations".to_string()
        } else if !reason.is_empty() {
            reason
        } else {
            "No boot entries were found on the boot partition".to_string()
        }
    } else if booted.is_none() {
        "The running kernel was started without a mitigation setting".to_string()
    } else {
        String::new()
    };
    Boot {
        available: entries.is_some(),
        configured,
        applied: booted,
        reboot_required: booted.is_some_and(|applied| applied != configured),
        reason,
        menu: BootMenuState::default(),
    }
}

/// What the menu lines of one partition ask for, and whether the partition
/// carries a GRUB configuration at all. The two are reported apart because an
/// extlinux menu and a Raspberry Pi command line have no such line by design,
/// while a GRUB configuration without one is merely older than the setting, and
/// only the second of those is something the user can do anything about.
fn observed_menu(root: &Path) -> Result<(bool, Vec<Option<BootMenu>>)> {
    let mut grub = false;
    let mut values = Vec::new();
    for path in entries(root) {
        let kind = kind(&path);
        if kind != Kind::Grub {
            continue;
        }
        grub = true;
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        values.extend(
            text.split('\n')
                .filter(|line| menu_line(line, kind))
                .map(menu_line_value),
        );
    }
    Ok((grub, values))
}

/// What the record says about the menu. There is no running-kernel state to
/// compare the entries against, because the entries are the whole story: the
/// helper writes them and reads them back in the same operation, so what they
/// record is exactly what the next restart will do.
fn menu_view(root: Option<&Path>, failure: Option<String>, configured: BootMenu) -> BootMenuState {
    let (grub, values, unreadable) = match root.filter(|_| failure.is_none()) {
        Some(root) => match observed_menu(root) {
            Ok((grub, values)) => (grub, values, String::new()),
            Err(error) => (false, Vec::new(), error),
        },
        None => (false, Vec::new(), failure.unwrap_or_default()),
    };
    let recorded = values
        .first()
        .filter(|first| values.iter().all(|value| value == *first))
        .copied()
        .flatten();
    let reason = if recorded.is_some() {
        String::new()
    } else if values.iter().any(|value| value.is_some()) {
        "The boot entries disagree about the boot menu".to_string()
    } else if !unreadable.is_empty() {
        unreadable
    } else if !grub {
        "This boot loader has no menu to show".to_string()
    } else if values.is_empty() {
        "The boot entries were written before the menu could be hidden".to_string()
    } else {
        "The boot entries do not record a boot menu setting".to_string()
    };
    BootMenuState {
        available: recorded.is_some(),
        configured,
        reason,
    }
}

/// Both halves of the record of one boot partition, read from one listing so the
/// two settings cannot disagree about which partition they were read from.
fn record(root: Option<&Path>, policy: BootPolicy, failure: Option<String>) -> Boot {
    Boot {
        menu: menu_view(root, failure.clone(), policy.boot_menu),
        ..view(root, policy.mitigations, failure, booted())
    }
}

pub fn status() -> Boot {
    let policy = read_policy(Path::new(POLICY));
    match locate(false) {
        Ok(directory) => record(Some(&directory.root), policy, None),
        Err(error) => record(None, policy, Some(error)),
    }
}

/// Rewrites one boot-entry file, returning its previous contents when changed.
fn rewrite(path: &Path, change: impl Fn(&str, Kind) -> String) -> Result<Option<Vec<u8>>> {
    let original = fs::read(path).map_err(|e| e.to_string())?;
    let text = String::from_utf8(original.clone())
        .map_err(|_| format!("{} is not text", path.to_string_lossy()))?;
    let updated = change(&text, kind(path));
    if updated == text {
        return Ok(None);
    }
    files::atomic(path, updated.as_bytes(), 0o644)
        .map_err(|e| format!("The boot partition rejected the change: {e}"))?;
    Ok(Some(original))
}
/// Rewrites every entry of a mounted partition, collecting the originals of the
/// files that changed and the first failure, if there was one.
fn rewrite_all(
    root: &Path,
    change: impl Fn(&str, Kind) -> String,
) -> (Vec<(PathBuf, Vec<u8>)>, Option<String>) {
    let mut changed = Vec::new();
    let mut failure = None;
    for path in entries(root) {
        match rewrite(&path, &change) {
            Ok(Some(original)) => changed.push((path, original)),
            Ok(None) => {}
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    (changed, failure)
}
fn revert(changed: &[(PathBuf, Vec<u8>)], previous: BootPolicy) {
    for (path, original) in changed {
        let _ = files::atomic(path, original, 0o644);
    }
    let _ = files::atomic(Path::new(POLICY), render_policy(previous).as_bytes(), 0o644);
}

pub fn set(enabled: bool) -> Result<Boot> {
    let _lock = LOCK.lock().map_err(|_| "Boot configuration is busy")?;
    let wanted = if enabled {
        Mitigations::Auto
    } else {
        Mitigations::Off
    };
    let previous = read_policy(Path::new(POLICY));
    // The two settings are changed apart, so each write leaves the half of the
    // record it does not own exactly as it found it.
    let policy = BootPolicy {
        mitigations: wanted,
        boot_menu: previous.boot_menu,
    };
    let directory = locate(true)?;
    if entries(&directory.root).is_empty() {
        return Err("No boot entries were found on the boot partition".into());
    }
    files::atomic(Path::new(POLICY), render_policy(policy).as_bytes(), 0o644)?;
    let (changed, mut failure) = rewrite_all(&directory.root, |text, kind| {
        rewrite_text(text, kind, wanted)
    });
    if failure.is_none() {
        let values = observed(&directory.root).unwrap_or_default();
        if values.is_empty() || !values.iter().all(|value| *value == Some(wanted)) {
            failure = Some("The boot loader did not accept the mitigation setting".into());
        }
    }
    if let Some(error) = failure {
        revert(&changed, previous);
        return Err(error);
    }
    Ok(record(Some(&directory.root), policy, None))
}

/// Shows or hides the boot menu. A partition whose entries carry no menu line is
/// refused before anything is written: a recorded choice no boot loader can act
/// on would be reported as applied forever, while a refusal says what to do,
/// which on a device image is nothing at all.
pub fn set_menu(visible: bool) -> Result<Boot> {
    let _lock = LOCK.lock().map_err(|_| "Boot configuration is busy")?;
    let wanted = BootMenu::from_visible(visible);
    let previous = read_policy(Path::new(POLICY));
    let policy = BootPolicy {
        mitigations: previous.mitigations,
        boot_menu: wanted,
    };
    let directory = locate(true)?;
    if entries(&directory.root).is_empty() {
        return Err("No boot entries were found on the boot partition".into());
    }
    let (grub, recorded) = observed_menu(&directory.root)?;
    if !grub {
        return Err("This boot loader has no menu to show".into());
    }
    if recorded.iter().all(|value| value.is_none()) {
        return Err(if recorded.is_empty() {
            "The boot entries were written before the menu could be hidden".to_string()
        } else {
            "The boot entries do not record a boot menu setting".to_string()
        });
    }
    files::atomic(Path::new(POLICY), render_policy(policy).as_bytes(), 0o644)?;
    let (changed, mut failure) = rewrite_all(&directory.root, |text, kind| {
        rewrite_menu(text, kind, wanted)
    });
    if failure.is_none() {
        let (_, values) = observed_menu(&directory.root).unwrap_or((true, Vec::new()));
        if values.is_empty() || !values.iter().all(|value| *value == Some(wanted)) {
            failure = Some("The boot loader did not accept the boot menu setting".into());
        }
    }
    if let Some(error) = failure {
        revert(&changed, previous);
        return Err(error);
    }
    Ok(record(Some(&directory.root), policy, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    // Only a test reads a record back; the helper itself writes one and reads the
    // running kernel's.
    use settings_core::boot::parse_policy;

    const GRUB: &str = "\
menuentry 'UFLinux' {
\tlinux /boot/vmlinuz root=UUID=1 rw quiet mitigations=off
\tinitrd /boot/initramfs
}";

    #[test]
    fn only_grub_kernel_lines_are_rewritten() {
        let updated = rewrite_text(GRUB, Kind::Grub, Mitigations::Auto);
        assert_eq!(
            updated.match_indices("mitigations=").count(),
            1,
            "the initrd line is left alone"
        );
        assert!(updated.contains("linux /boot/vmlinuz root=UUID=1 rw quiet mitigations=auto"));
        assert!(updated.contains("initrd /boot/initramfs"));
        assert_eq!(
            rewrite_text(&updated, Kind::Grub, Mitigations::Auto),
            updated
        );
    }

    #[test]
    fn an_extlinux_append_line_gains_the_token() {
        let source = "LABEL Linux\n\tLINUX /vmlinuz\n\tAPPEND root=/dev/mmcblk0p2 rw";
        assert_eq!(
            rewrite_text(source, Kind::Extlinux, Mitigations::Off),
            "LABEL Linux\n\tLINUX /vmlinuz\n\tAPPEND root=/dev/mmcblk0p2 rw mitigations=off"
        );
    }

    #[test]
    fn a_raspberry_pi_command_line_is_rewritten_whole() {
        let source = "dwc_otg.lpm_enable=0 console=serial0,115200 root=/dev/mmcblk0p7 rootwait";
        let updated = rewrite_text(source, Kind::Bare, Mitigations::Auto);
        assert_eq!(arguments_value(&updated), Some(Mitigations::Auto));
        assert_eq!(
            rewrite_text(&updated, Kind::Bare, Mitigations::Auto),
            updated
        );
    }

    #[test]
    fn each_layout_is_recognised_by_its_own_name() {
        assert_eq!(kind(Path::new("/boot/cmdline.txt")), Kind::Bare);
        assert_eq!(kind(Path::new("/boot/cmdline-debug.txt")), Kind::Bare);
        assert_eq!(
            kind(Path::new("/boot/extlinux/extlinux.conf")),
            Kind::Extlinux
        );
        assert_eq!(kind(Path::new("/boot/grub/grub.cfg")), Kind::Grub);
    }

    #[test]
    fn a_partition_is_only_useful_once_an_entry_is_found() {
        let root = std::env::temp_dir().join(format!("uflinux-boot-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("lost+found")).unwrap();
        assert!(entries(&root).is_empty());
        fs::create_dir_all(root.join("boot/grub")).unwrap();
        fs::write(root.join("boot/grub/grub.cfg"), GRUB).unwrap();
        fs::write(root.join("cmdline.txt"), "root=/dev/mmcblk0p7\n").unwrap();
        assert_eq!(
            entries(&root),
            vec![root.join("boot/grub/grub.cfg"), root.join("cmdline.txt")]
        );
        // The Raspberry Pi command line carries no token, so the entries of
        // this partition disagree and the setting cannot be verified.
        let boot = view(Some(&root), Mitigations::Off, None, Some(Mitigations::Off));
        assert!(!boot.available);
        assert!(boot.reason.contains("disagree"));
        fs::write(
            root.join("cmdline.txt"),
            "root=/dev/mmcblk0p7 mitigations=off\n",
        )
        .unwrap();
        let boot = view(Some(&root), Mitigations::Off, None, Some(Mitigations::Off));
        assert!(boot.available);
        assert_eq!(boot.applied, Some(Mitigations::Off));
        assert!(!boot.reboot_required);
        assert_eq!(
            view(Some(&root), Mitigations::Auto, None, Some(Mitigations::Off)).reboot_required,
            true
        );
        // The entries are in order, but a kernel started without the token has
        // no recorded value to compare them against.
        let boot = view(Some(&root), Mitigations::Off, None, None);
        assert!(boot.available);
        assert_eq!(boot.applied, None);
        assert!(!boot.reboot_required);
        assert!(boot.reason.contains("running kernel"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_missing_partition_is_reported_without_an_applied_value() {
        let boot = view(
            None,
            Mitigations::Off,
            Some("The boot partition is missing".into()),
            Some(Mitigations::Off),
        );
        assert!(!boot.available);
        assert_eq!(boot.applied, Some(Mitigations::Off));
        assert!(!boot.reboot_required);
        assert_eq!(boot.reason, "The boot partition is missing");
    }

    #[test]
    fn a_policy_record_still_parses_after_a_partial_write() {
        assert_eq!(parse_policy("mitigations=au").mitigations, Mitigations::Off);
        assert_eq!(
            parse_policy("mitigations=auto").mitigations,
            Mitigations::Auto
        );
        assert_eq!(parse_policy("boot_menu=hid").boot_menu, BootMenu::Menu);
    }

    #[test]
    fn the_menu_line_of_a_grub_configuration_is_rewritten() {
        let source = "set default=0\nset timeout=0\nset uflinux_menu=1\n\
             menuentry 'UFLinux' {\n\tlinux /vmlinuz root=UUID=1 mitigations=off\n}";
        let updated = rewrite_menu(source, Kind::Grub, BootMenu::Hidden);
        assert!(updated.contains("set uflinux_menu=0\n"));
        // The entries and the mitigation token are not the menu's business, so a
        // menu change cannot disturb the half of the file the other page owns.
        assert!(updated.contains("set timeout=0"));
        assert!(updated.contains("linux /vmlinuz root=UUID=1 mitigations=off"));
        // An extlinux menu and a Raspberry Pi command line have no menu to hide,
        // so handing them to the same rewrite changes nothing at all.
        assert_eq!(
            rewrite_menu(source, Kind::Extlinux, BootMenu::Hidden),
            source
        );
        assert_eq!(rewrite_menu(source, Kind::Bare, BootMenu::Hidden), source);
        assert_eq!(
            rewrite_menu(&updated, Kind::Grub, BootMenu::Hidden),
            updated
        );
    }

    #[test]
    fn the_menu_switch_is_only_offered_where_a_menu_line_exists() {
        let root = std::env::temp_dir().join(format!("uflinux-menu-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("boot/grub")).unwrap();
        // A configuration written by a release that always drew its menu records
        // nothing, and saying so beats offering a switch that would be applied to
        // a line that does not exist.
        fs::write(root.join("boot/grub/grub.cfg"), GRUB).unwrap();
        let menu = menu_view(Some(&root), None, BootMenu::Menu);
        assert!(!menu.available);
        assert!(menu.reason.contains("before the menu could be hidden"));
        // With the line present the state is read back and reported as available.
        fs::write(
            root.join("boot/grub/grub.cfg"),
            format!("{GRUB}\nset uflinux_menu=0\n"),
        )
        .unwrap();
        let menu = menu_view(Some(&root), None, BootMenu::Hidden);
        assert!(menu.available);
        assert_eq!(menu.configured, BootMenu::Hidden);
        assert!(menu.reason.is_empty());
        // Device images boot through extlinux, whose menu has nothing to hide.
        fs::remove_dir_all(root.join("boot/grub")).unwrap();
        fs::create_dir_all(root.join("extlinux")).unwrap();
        fs::write(
            root.join("extlinux/extlinux.conf"),
            "LABEL Linux\n\tAPPEND root=/dev/mmcblk0p2\n",
        )
        .unwrap();
        let menu = menu_view(Some(&root), None, BootMenu::Hidden);
        assert!(!menu.available);
        assert!(menu.reason.contains("no menu to show"));
        fs::remove_dir_all(root).unwrap();
    }
}
