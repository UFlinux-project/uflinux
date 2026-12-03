//! NVIDIA driver installation behind the Graphics page.
//!
//! UFlinux ships the open kernel module as an ordinary opt-in package, so the
//! privileged half of the page is a transactional `apk` call plus one boot
//! entry. The kernel flavour that carries the modules arrives as a dependency
//! and the stock kernel stays installed throughout, so neither direction can
//! leave the machine unbootable; what the transaction alone cannot do is make
//! the new kernel reachable. UFlinux writes its themed `grub.cfg` once, at
//! install time, and records `disable_trigger=1` in `/etc/update-grub.conf`,
//! which makes the distribution's grub trigger a no-op. Nothing else would add
//! an entry for the second kernel, so an `apk add` on its own installs a kernel
//! that no menu offers, and this module adds and removes that entry itself.
//!
//! The entry has to be added rather than regenerated: calling the boot menu
//! generator a second time would duplicate its preamble, its firmware and
//! memtest entries and its menu ids, so only the `menuentry` blocks are kept,
//! they are rebranded so their ids, hotkeys and labels cannot collide with the
//! installed ones, and they are fenced by a pair of comment lines that make the
//! whole addition removable. The block goes in ahead of the stock entries, which
//! is what makes it the entry GRUB picks, since the configuration opens with
//! `set default=0` and that index counts entries in definition order. The kernel
//! and initramfs are copied onto the boot partition too, because nothing mounts
//! that partition once the system is up and `apk` therefore writes them into an
//! empty directory on the root filesystem.
//!
//! The version coupling is what needs care and it is not this module's job to
//! enforce it. `uflinux-nvidia` declares
//! `depends="linux-uflinux-nvidia-nvidia-open=$_driverver"`, an exact pin on the
//! driver package built for one kernel, because the vendor's shared libraries
//! and the GPU kernel modules speak an internal ABI and refuse to work together
//! when the two disagree. A plain `apk add` of that one package therefore
//! installs a matching pair or, when the repository has not caught up with the
//! recipe, installs nothing at all and reports a dependency error. `apk fix` or
//! a second package name here would only widen the window in which a mismatched
//! pair can be installed.
//!
//! Nothing the caller sends is ever interpolated into a command line: both
//! verbs run a fixed argv with a fixed package name, so no request can point
//! `apk` at something else. The one command that does take a computed argument
//! is the boot menu generator, and every value it is handed is read back from
//! the boot partition's own entries rather than from the request.

use crate::boot::{self, Kind, command_line};
use crate::operations::command;
use serde_json::{Value, json};
use settings_core::{NvidiaSystemAction, Result, files};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    sync::atomic::Ordering,
};

/// The only package this module knows about. Its name is a constant, never an
/// argument, so the two verbs cannot be pointed at something else.
const PACKAGE: &str = "uflinux-nvidia";
/// The kernel flavour the driver needs, i.e. the target slug of the kernel
/// whose package carries the open modules.
const FLAVOUR: &str = "nvidia";
/// The base kernel module of the driver, which shares the flavour's name.
const MODULE: &str = "nvidia";
/// apk's own record of what is installed. Read directly rather than through
/// `apk info -e`, which would need a second call for the version and would exit
/// non-zero on the ordinary not-installed path, where `command` reports a
/// failure. This file is the very database apk writes, one read costs no
/// subprocess or timeout, and it is the only source that carries the version.
const APK_DB: &str = "/lib/apk/db/installed";
const PROC_MODULES: &str = "/proc/modules";
/// The running kernel's `uname -r`, the same source the About panel uses. The
/// kernel repository builds every flavour with `LOCALVERSION=-uflinux-<target>`
/// and `LOCALVERSION_AUTO` off, so the text after that token *is* the flavour
/// and no database lookup is needed to name the kernel the machine is in.
const OS_RELEASE: &str = "/proc/sys/kernel/osrelease";
/// The token every UFlinux kernel release string carries, and with it the
/// flavour. A kernel without it is not one this image installed.
const FLAVOUR_TOKEN: &str = "-uflinux-";
/// apk is the /sbin binary root always has on PATH, including under the
/// environment D-Bus activation hands this service.
const APK: &str = "apk";
/// An install downloads and unpacks a whole kernel plus the driver, on a
/// possibly slow link, so this is deliberately far above every other timeout in
/// the helper.
const INSTALL_TIMEOUT: u64 = 600;
/// A removal rewrites the database, runs the trigger that regenerates the stock
/// initramfs, and puts the boot partition back the way it was found.
const REMOVE_TIMEOUT: u64 = 120;

/// The boot menu generator, shipped by uflinux-defaults and the only renderer of
/// UFlinux boot entries, so the new entry is written in exactly the same
/// shape as the installed ones and reads the mitigation policy from the same
/// file the Performance page writes.
const MENU: &str = "/usr/libexec/uflinux-boot-menu";
const MENU_TIMEOUT: u64 = 30;
const KERNEL: &str = "vmlinuz-uflinux-nvidia";
const INITRAMFS: &str = "initramfs-uflinux-nvidia";
/// Where the kernel packages install their boot files. That directory is the
/// mount point of the boot partition, which is unmounted while the system runs,
/// so on an installed machine these are ordinary files on the root filesystem
/// and no boot loader can see them.
const STAGING: &str = "/boot";
/// The boot partition is laid out either as the GRUB root itself or with the
/// whole tree under `boot/`, which is what the device images use.
const LAYOUTS: [&str; 2] = ["", "boot"];
const BEGIN: &str = "# uflinux-nvidia begin";
const END: &str = "# uflinux-nvidia end";
const ENTRY: &str = "menuentry 'UFLinux (";
/// The generator writes an entry's identity as two words, `--id` and the name.
const ID: &str = "--id";
const ID_PREFIX: &str = "uflinux-";
const HOTKEY: &str = "--hotkey=";
const INITRD: &str = "initrd ";

/// Two overlapping apk transactions would corrupt the package database, and the
/// service happily runs up to eight requests at once, so the verbs are guarded
/// rather than serialised: waiting behind a five minute install would look like
/// a hang, while a refusal says exactly what to do about it.
static BUSY: AtomicBool = AtomicBool::new(false);

/// Releases the guard even if the transaction panics, so a failure can never
/// wedge the page.
struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

fn acquired() -> Result<Guard> {
    BUSY.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map(|_| Guard)
        .map_err(|_| "A driver operation is already running".to_string())
}

/// Runs one NVIDIA verb. The caller already authorised it through polkit.
pub fn execute(action: &NvidiaSystemAction) -> Result<Value> {
    match action {
        NvidiaSystemAction::Status {} => Ok(status()),
        NvidiaSystemAction::Install {} => {
            let _guard = acquired()?;
            command(APK, &["add", "--no-cache", PACKAGE], INSTALL_TIMEOUT)?;
            install_boot()?;
            Ok(status())
        }
        NvidiaSystemAction::Remove {} => {
            let _guard = acquired()?;
            // The boot entry goes first. If the partition cannot be written the
            // removal still happens, because a machine left on the stock kernel
            // with the package gone is a working machine, while a refusal to
            // remove the package at all is not what was asked for.
            let failure = boot_cleanup();
            // Deliberately just `apk del`, with no second package named. apk
            // deletes the listed package together with any dependency that was
            // pulled in for it and is now orphaned, which is exactly the
            // return-to-stock path: the nvidia kernel flavour arrived as a
            // dependency of this one package and so is pruned, while the stock
            // kernel was an explicit part of the image and is therefore not an
            // orphan. Naming the flavour here would remove it even when the
            // user asked for nothing of the kind, and `apk fix` would
            // re-resolve the whole world.
            command(APK, &["del", PACKAGE], REMOVE_TIMEOUT)?;
            failure?;
            Ok(status())
        }
    }
}

/// The boot partition is rewritten by the Performance page too, and the two
/// writers must not interleave, so they share one lock rather than each keeping
/// its own.
fn boot_lock() -> Result<std::sync::MutexGuard<'static, ()>> {
    boot::LOCK
        .lock()
        .map_err(|_| "Boot configuration is busy".to_string())
}

/// Takes the partition down to the state a machine without the driver should be
/// in, and reports the first thing that went wrong, if any.
fn boot_cleanup() -> Result<()> {
    let _lock = boot_lock()?;
    let directory = boot::locate(true)?;
    clean(directory.root())
}

/// Mounts the boot partition and adds the driver's entry to it.
fn install_boot() -> Result<()> {
    let _lock = boot_lock()?;
    let directory = boot::locate(true)?;
    install_at(directory.root())
}

/// Adds the driver's boot entry and puts the kernel it points at where the boot
/// loader can read it. Both halves are needed: the entry alone would boot a
/// missing file, and the files alone would offer nothing to boot.
///
/// Writing is idempotent, so an earlier attempt that stopped partway is repaired
/// by the next one rather than offered twice.
fn install_at(root: &Path) -> Result<()> {
    let Some(directory) = layout(root) else {
        return Err("No boot entries were found on the boot partition".to_string());
    };
    let config = boot_config(root, directory);
    let text = fs::read_to_string(&config).map_err(|e| e.to_string())?;
    let base = if contains_block(&text) {
        strip_block(&text)
    } else {
        text
    };
    let (ucode, arguments) = stock_entry(&base, Kind::Grub)
        .ok_or("The boot entries do not look like a UFlinux configuration")?;
    let kernel = format!("/{KERNEL}");
    let mut initrds = ucode;
    initrds.push(format!("/{INITRAMFS}"));
    let initrds = initrds.join(" ");
    let generated = command(
        MENU,
        &[
            kernel.as_str(),
            initrds.as_str(),
            "",
            arguments.as_str(),
            directory,
        ],
        MENU_TIMEOUT,
    )?;
    let block = entry_block(&generated);
    if block.is_empty() {
        return Err("The boot menu generator produced no entries".to_string());
    }
    for name in [KERNEL, INITRAMFS] {
        copy_onto(name, root, directory)?;
    }
    let updated = insert_block(&base, &block);
    write(&config, &updated)?;
    if fs::read_to_string(&config).ok().as_deref() != Some(updated.as_str()) {
        let _ = write(&config, &base);
        discard(root, directory);
        return Err("The boot loader did not accept the new entry".to_string());
    }
    Ok(())
}

/// Removes the driver's boot entry and the two files it points at. A partition
/// with no configuration at all has nothing left to undo, which is the state
/// after a second removal.
fn clean(root: &Path) -> Result<()> {
    let Some(directory) = layout(root) else {
        return Ok(());
    };
    discard(root, directory);
    let config = boot_config(root, directory);
    let text = fs::read_to_string(&config).map_err(|e| e.to_string())?;
    if !contains_block(&text) {
        return Ok(());
    }
    write(&config, &strip_block(&text))
}

/// The layout in use, i.e. the directory that holds `grub/grub.cfg` and is
/// therefore the root the entries' paths are relative to.
fn layout(root: &Path) -> Option<&'static str> {
    LAYOUTS
        .into_iter()
        .find(|relative| boot_config(root, relative).is_file())
}
fn boot_config(root: &Path, directory: &str) -> PathBuf {
    root.join(directory).join("grub/grub.cfg")
}

/// Copies one boot file onto the boot partition. The source is the unmounted
/// mount point, which is where `apk` put the file, and the destination is the
/// root of the entries' own paths, so the entry reaches the copy by the same
/// name. A partition already mounted at that mount point copies onto itself,
/// which is a harmless rewrite of identical bytes.
fn copy_onto(name: &str, root: &Path, directory: &str) -> Result<()> {
    let source = Path::new(STAGING).join(name);
    let bytes = fs::read(&source).map_err(|_| format!("The boot directory has no {name}"))?;
    files::atomic(&root.join(directory).join(name), &bytes, 0o644)
        .map_err(|e| format!("The boot partition rejected {name}: {e}"))
}
fn discard(root: &Path, directory: &str) {
    for name in [KERNEL, INITRAMFS] {
        let _ = fs::remove_file(root.join(directory).join(name));
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    files::atomic(path, text.as_bytes(), 0o644)
        .map_err(|e| format!("The boot partition rejected the change: {e}"))
}

fn contains_block(text: &str) -> bool {
    text.split('\n').any(|line| line.trim_end() == BEGIN)
}

/// The configuration with the entry block placed immediately before the first
/// stock entry, and any earlier block dropped, so the result never holds the
/// block twice.
///
/// The position is what makes the new entry the one GRUB picks: the file the
/// installer wrote opens with `set default=0`, and that index counts the entries
/// in the order they are defined, so the first defined entry is the default.
/// Putting the driver's entry first therefore needs no change to the preamble,
/// and dropping the block again restores the previous default on its own.
fn insert_block(text: &str, block: &[String]) -> String {
    let mut updated = String::with_capacity(text.len());
    let mut inserted = false;
    let mut first = true;
    for line in text.split('\n') {
        if !first {
            updated.push('\n');
        }
        first = false;
        if !inserted && line.starts_with(ENTRY) {
            inserted = true;
            for entry in block {
                updated.push_str(entry);
                updated.push('\n');
            }
        }
        updated.push_str(line);
    }
    // A configuration whose entries the marker line cannot recognise keeps the
    // block at the end, where it is still valid; the caller has already refused
    // anything it cannot extend.
    if !inserted {
        updated = updated.trim_end_matches('\n').to_string();
        updated.push('\n');
        for entry in block {
            updated.push_str(entry);
            updated.push('\n');
        }
    }
    updated
}

/// The configuration without the entry block. The fenced lines are dropped
/// together with the newline that introduced them, so the file is put back byte
/// for byte however the block was placed in it.
fn strip_block(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut inside = false;
    let mut first = true;
    for line in text.split('\n') {
        if !inside && line.trim_end() == BEGIN {
            inside = true;
        }
        if inside {
            if line.trim_end() == END {
                inside = false;
            }
            continue;
        }
        if !first {
            kept.push('\n');
        }
        kept.push_str(line);
        first = false;
    }
    kept
}

/// The `menuentry` blocks of freshly generated output, fenced and rebranded.
/// Everything else in the output is dropped: the preamble would be a second
/// copy of settings already at the top of the file, and the firmware and memtest
/// entries would be second copies of entries the menu already offers.
fn entry_block(text: &str) -> Vec<String> {
    let mut block = Vec::new();
    let mut inside = false;
    for line in text.split('\n') {
        if inside {
            if line == "}" {
                inside = false;
                block.push(line.to_string());
                block.push(END.to_string());
            } else {
                block.push(line.to_string());
            }
            continue;
        }
        if line.starts_with(ENTRY) {
            inside = true;
            block.push(BEGIN.to_string());
            block.push(rebrand(line));
        }
    }
    block
}

/// Renames one generated entry so it cannot collide with the installed triple:
/// the id gains the driver's name, the hotkey is dropped, and the label says
/// which kernel it boots. The generator separates words with single spaces, so
/// rebuilding the line from its words loses nothing.
fn rebrand(line: &str) -> String {
    let labelled = line.replacen("UFLinux (", "UFLinux (NVIDIA driver, ", 1);
    let mut words = Vec::new();
    let mut identifier = false;
    for word in labelled.split_whitespace() {
        if word.starts_with(HOTKEY) {
            continue;
        }
        if identifier {
            identifier = false;
            words.push(match word.strip_prefix(ID_PREFIX) {
                Some(mode) => format!("{ID_PREFIX}nvidia-{mode}"),
                None => word.to_string(),
            });
            continue;
        }
        identifier = word == ID;
        words.push(word.to_string());
    }
    words.join(" ")
}

/// The CPU microcode files and boot arguments of the stock entry, read back from
/// the configuration that is already there. Reusing them is what keeps the
/// new entry honest about the machine: the root device comes from the
/// installer, the microcode files are only listed when the partition really has
/// them, and the arguments are what the generator itself would have written,
/// since it strips and re-adds exactly the tokens the Performance page owns.
fn stock_entry(text: &str, kind: Kind) -> Option<(Vec<String>, String)> {
    let mut kernel = None;
    let mut arguments = None;
    let mut ucode = None;
    for line in text.split('\n') {
        let line = line.trim();
        if command_line(line, kind) {
            if kernel.is_none() {
                kernel = line.split_whitespace().nth(1).map(str::to_string);
                arguments = Some(
                    line.split_whitespace()
                        .skip(2)
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
        } else if ucode.is_none() {
            if let Some(list) = line.strip_prefix(INITRD) {
                ucode = Some(
                    list.split_whitespace()
                        .filter(|path| path.ends_with("-ucode.img"))
                        .map(str::to_string)
                        .collect(),
                );
            }
        }
    }
    let kernel = kernel?;
    let arguments = arguments?;
    (!kernel.is_empty() && !arguments.is_empty()).then(|| (ucode.unwrap_or_default(), arguments))
}

/// The read-only state, built from three world-readable files and no
/// subprocess. The daemon owns the GPU list and the compatibility verdict; this
/// is only what root has to say about the package and the running kernel.
fn status() -> Value {
    let database = fs::read_to_string(APK_DB).ok();
    let recorded = database
        .as_deref()
        .and_then(|text| apk_version(text, PACKAGE));
    let installed = recorded.is_some();
    let kernel_flavour = fs::read_to_string(OS_RELEASE)
        .ok()
        .and_then(|text| kernel_flavour(&text));
    let modules_loaded = fs::read_to_string(PROC_MODULES)
        .ok()
        .is_some_and(|text| modules_loaded(&text));
    let mut state = json!({
        "installed": installed,
        "driver_version": recorded.as_deref().map(strip_revision),
        "kernel_flavour": kernel_flavour,
        "modules_loaded": modules_loaded,
        // The package is installed while a kernel that does not carry it is
        // running, which is the state right after an install and right after a
        // removal, and the only thing the page can ask for in it is a reboot.
        "reboot_required": installed && kernel_flavour.as_deref() != Some(FLAVOUR),
    });
    if database.is_none() {
        state["error"] = json!("The package database is unreadable");
    }
    state
}

/// The `V:` line of one package's stanza, or None when the package is not
/// installed. Stanzas are blank-line separated and every line is a two-letter
/// tag, so `P:` is the name and `V:` the version; the lowercase `p:` provides
/// line must not be mistaken for the name.
fn apk_version(text: &str, package: &str) -> Option<String> {
    text.split("\n\n")
        .filter(|stanza| {
            stanza
                .lines()
                .any(|line| line.strip_prefix("P:") == Some(package))
        })
        .find_map(|stanza| {
            stanza
                .lines()
                .find_map(|line| line.strip_prefix("V:"))
                .map(str::to_string)
        })
}

/// The version as the page should show it, i.e. without apk's `-r<revision>`
/// suffix, which is a rebuild counter and not part of the driver release.
fn strip_revision(version: &str) -> String {
    match version.rsplit_once("-r") {
        Some((head, tail))
            if !head.is_empty()
                && !tail.is_empty()
                && tail.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            head.to_string()
        }
        _ => version.to_string(),
    }
}

/// The flavour of the running kernel, i.e. the target slug its release string
/// was built with. Kept whole rather than split on hyphens, because several
/// slugs contain one, e.g. `virt-x86_64`.
fn kernel_flavour(osrelease: &str) -> Option<String> {
    let (_, flavour) = osrelease.trim().split_once(FLAVOUR_TOKEN)?;
    (!flavour.is_empty()).then(|| flavour.to_string())
}

/// True while the driver is actually in use. The base module is what matters:
/// `nvidia-modeset`, `-drm`, `-uvm` and `-peermem` all depend on it, and a name
/// that merely starts with it, `nvidiafb` for one, is a different driver.
fn modules_loaded(text: &str) -> bool {
    text.lines()
        .any(|line| line.split_whitespace().next() == Some(MODULE))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trimmed slice of a real installed database: three stanzas, the last one
    /// without a trailing blank line, as apk writes it.
    const DATABASE: &str = "C:Q1abcdef\nP:musl\nV:1.2.5-r0\nA:x86_64\n\n\
        P:linux-uflinux-nvidia\nV:6.18.5-r0\nA:x86_64\no:UFlinux\n\n\
        P:uflinux-nvidia\nV:580.105.08-r0\nA:x86_64\no:UFlinux\n\
        p:so:libGL.so.1=1\nprovider=uflinux-nvidia-libs\nF:usr\nR:lib\n";

    #[test]
    fn an_installed_package_reads_as_its_own_version() {
        assert_eq!(
            apk_version(DATABASE, PACKAGE).as_deref(),
            Some("580.105.08-r0"),
            "the stanza is found even when the file does not end with a blank line"
        );
        assert_eq!(
            apk_version(DATABASE, "linux-uflinux-nvidia").as_deref(),
            Some("6.18.5-r0")
        );
    }

    #[test]
    fn an_absent_package_reads_as_nothing_installed() {
        assert_eq!(apk_version(DATABASE, "linux-uflinux-x86_64"), None);
        assert_eq!(apk_version("", PACKAGE), None);
        // A `p:` provides line naming the same package must not count as the
        // stanza of the package itself.
        assert_eq!(
            apk_version("C:Q1\nP:some-mesa\nV:25.0-r1\np:uflinux-nvidia\n", PACKAGE),
            None
        );
    }

    #[test]
    fn only_a_trailing_revision_is_stripped() {
        assert_eq!(strip_revision("580.105.08-r0"), "580.105.08");
        assert_eq!(strip_revision("1.2.3_alpha0-r12"), "1.2.3_alpha0");
        assert_eq!(strip_revision("580.105.08"), "580.105.08");
        // A pre-release is part of the version, not a rebuild counter.
        assert_eq!(strip_revision("1.0-rc1"), "1.0-rc1");
    }

    #[test]
    fn the_running_flavour_is_the_whole_target_slug() {
        assert_eq!(
            kernel_flavour("6.18.5-uflinux-nvidia\n").as_deref(),
            Some("nvidia")
        );
        assert_eq!(
            kernel_flavour("6.18.5-uflinux-x86_64").as_deref(),
            Some("x86_64")
        );
        assert_eq!(
            kernel_flavour("6.18.5-uflinux-virt-x86_64").as_deref(),
            Some("virt-x86_64"),
            "a slug containing a hyphen survives"
        );
        // A kernel this image did not build has no flavour to report.
        assert_eq!(kernel_flavour("6.18.5-200.fc43.x86_64"), None);
        assert_eq!(kernel_flavour("6.18.5-uflinux-"), None);
        assert_eq!(kernel_flavour(""), None);
    }

    /// What the boot menu generator writes for an x86_64 machine with both
    /// microcode files on the partition, trimmed to the parts that matter.
    const GRUB: &str = "set default=0\n\tset timeout=0\n\tset uflinux_menu=1\n\
        \tif [ \"$uflinux_menu\" = 1 ]; then\n\t    set timeout=5\n\tfi\n\
        menuentry 'UFLinux (Standard)' --id uflinux-standard --hotkey=s {\n\
        \tlinux /vmlinuz-uflinux-x86_64 root=UUID=1f6c rootfstype=xfs rw mitigations=off quiet splash\n\
        \tinitrd /amd-ucode.img /intel-ucode.img /initramfs-uflinux-x86_64\n\
        }\n\
        menuentry 'UFLinux (Debug)' --id uflinux-debug --hotkey=d {\n\
        \tlinux /vmlinuz-uflinux-x86_64 root=UUID=1f6c rootfstype=xfs rw mitigations=off loglevel=7\n\
        \tinitrd /amd-ucode.img /intel-ucode.img /initramfs-uflinux-x86_64\n\
        }\n\
        menuentry 'UEFI Firmware Settings' --id firmware { fwsetup; }\n";

    /// The `menuentry` part of a fresh generator run, i.e. what the new
    /// block is built from.
    const GENERATED: &str = "set default=0\n\
        set timeout=0\n\
        set uflinux_menu=0\n\
        menuentry 'UFLinux (Standard)' --id uflinux-standard --hotkey=s {\n\
        \tlinux /vmlinuz-uflinux-nvidia root=UUID=1f6c rootfstype=xfs rw mitigations=off quiet splash\n\
        \tinitrd /amd-ucode.img /intel-ucode.img /initramfs-uflinux-nvidia\n\
        }\n\
        menuentry 'UFLinux (TTY only)' --id uflinux-tty --hotkey=t {\n\
        \tlinux /vmlinuz-uflinux-nvidia root=UUID=1f6c rootfstype=xfs rw mitigations=off rc_runlevel=tty\n\
        \tinitrd /amd-ucode.img /intel-ucode.img /initramfs-uflinux-nvidia\n\
        }\n\
        menuentry 'Memtest86+' --id memtest --hotkey=m { linux16 /grub/memtest86plus; }\n";

    #[test]
    fn the_stock_entry_supplies_the_arguments_and_microcode() {
        let (ucode, arguments) = stock_entry(GRUB, Kind::Grub).unwrap();
        assert_eq!(ucode, ["/amd-ucode.img", "/intel-ucode.img"]);
        assert_eq!(
            arguments,
            "root=UUID=1f6c rootfstype=xfs rw mitigations=off quiet splash"
        );
        // A configuration with no kernel line at all cannot be extended.
        assert!(stock_entry("set default=0\n", Kind::Grub).is_none());
        // A kernel line with no arguments would produce an entry that boots
        // with a default root, which is not a machine this page understands.
        assert!(stock_entry("linux /vmlinuz\n", Kind::Grub).is_none());
        // No microcode on the partition is ordinary on a machine with neither
        // CPU vendor's package installed.
        let (ucode, _) = stock_entry(
            "linux /vmlinuz root=/dev/sda2\n\tinitrd /initramfs\n",
            Kind::Grub,
        )
        .unwrap();
        assert!(ucode.is_empty());
    }

    #[test]
    fn only_the_generated_entries_are_kept() {
        let block = entry_block(GENERATED);
        assert_eq!(block.first().map(String::as_str), Some(BEGIN));
        assert_eq!(block.last().map(String::as_str), Some(END));
        let text = block.join("\n");
        // The preamble and the memtest entry are dropped, because the file
        // already has both. The menu line matters most of all here: a second
        // copy would override the choice the Performance page recorded for the
        // machine, and a driver install must not make that choice twice.
        assert!(!text.contains("set default=0"));
        assert!(!text.contains("set timeout"));
        assert!(!text.contains("uflinux_menu"));
        assert!(!text.contains("memtest"));
        // Every entry is rebranded, so no id or hotkey appears twice.
        assert_eq!(text.matches("--id uflinux-nvidia-").count(), 2);
        assert!(!text.contains("--hotkey="));
        assert!(text.contains("menuentry 'UFLinux (NVIDIA driver, Standard)'"));
        // The body is untouched, so the entry still boots the driver kernel
        // with the microcode the stock entry uses.
        assert!(text.contains("\tlinux /vmlinuz-uflinux-nvidia root=UUID=1f6c"));
        assert!(
            text.contains("\tinitrd /amd-ucode.img /intel-ucode.img /initramfs-uflinux-nvidia")
        );
    }

    #[test]
    fn a_generated_config_with_no_entries_yields_no_block() {
        assert!(entry_block("set default=0\n}\n").is_empty());
    }

    #[test]
    fn a_new_entry_becomes_the_default_and_leaves_no_trace_when_removed() {
        let block = entry_block(GENERATED);
        let updated = insert_block(GRUB, &block);
        // The block goes in under the installer's own preamble, so the `set
        // default=0` the installer wrote now selects the driver kernel while the
        // menu line in that same preamble still decides whether any of it is
        // drawn at all.
        assert!(updated.find("set uflinux_menu=").unwrap() < updated.find(BEGIN).unwrap());
        assert!(updated.find(BEGIN).unwrap() < updated.find("uflinux-standard").unwrap());
        // The stock entry follows the block with no blank line in between, so
        // the file gained exactly the block and nothing else.
        assert!(updated.contains(&format!("{END}\nmenuentry 'UFLinux (Standard)'")));
        assert!(contains_block(&updated));
        assert_eq!(strip_block(&updated), GRUB);
        // Replacing an existing block is the same as inserting into a clean
        // file, which is what makes a half-finished install repairable.
        assert_eq!(insert_block(&strip_block(&updated), &block), updated);
        // A file that never had a block is left alone, byte for byte.
        assert!(!contains_block(GRUB));
        assert_eq!(strip_block(GRUB), GRUB);
    }

    #[test]
    fn a_config_without_recognisable_entries_still_takes_the_block() {
        // The fallback keeps the block valid, and it still round-trips.
        let block = entry_block(GENERATED);
        let updated = insert_block("set default=0\n", &block);
        assert!(updated.starts_with("set default=0\n"));
        assert!(contains_block(&updated));
        assert_eq!(strip_block(&updated), "set default=0\n");
    }

    #[test]
    fn a_block_between_entries_is_removed_without_merging_the_file() {
        let text = format!(
            "set default=0\n{}\nmenuentry 'Other' {{ }}\n",
            entry_block(GENERATED).join("\n")
        );
        assert_eq!(strip_block(&text), "set default=0\nmenuentry 'Other' { }\n");
    }

    #[test]
    fn removal_takes_a_partition_back_to_what_it_was() {
        let root = std::env::temp_dir().join(format!("uflinux-nvidia-boot-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        // The device-image layout, i.e. everything under `boot/`.
        fs::create_dir_all(root.join("boot/grub")).unwrap();
        let config = root.join("boot/grub/grub.cfg");
        fs::write(&config, GRUB).unwrap();
        assert_eq!(layout(&root), Some("boot"));
        // Nothing was ever installed here: no block, and no files to delete.
        assert_eq!(clean(&root), Ok(()));
        assert_eq!(fs::read_to_string(&config).unwrap(), GRUB);

        let updated = insert_block(GRUB, &entry_block(GENERATED));
        fs::write(&config, &updated).unwrap();
        for name in [KERNEL, INITRAMFS] {
            fs::write(root.join("boot").join(name), "x").unwrap();
        }
        assert_eq!(clean(&root), Ok(()));
        assert_eq!(fs::read_to_string(&config).unwrap(), GRUB);
        for name in [KERNEL, INITRAMFS] {
            assert!(!root.join("boot").join(name).exists(), "{name} survived");
        }
        // A second removal has nothing left to do and still succeeds.
        assert_eq!(clean(&root), Ok(()));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_partition_without_entries_has_no_layout() {
        let root =
            std::env::temp_dir().join(format!("uflinux-nvidia-empty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("lost+found")).unwrap();
        assert_eq!(layout(&root), None);
        assert_eq!(clean(&root), Ok(()));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_the_base_module_counts_as_the_driver() {
        assert!(modules_loaded(
            "nvidia 58000000 25 nvidia_modeset,Live 0x0\nnvidia_drm 100000 0 - Live 0x0\n"
        ));
        assert!(
            !modules_loaded("nvidia_uvm 4000000 0 - Live 0x0\n"),
            "a companion module alone is not the driver"
        );
        assert!(!modules_loaded("nvidiafb 40960 0 - Live 0x0\n"));
        assert!(!modules_loaded("nouveau 2000000 1 - Live 0x0\n"));
        assert!(!modules_loaded(""));
    }
}
