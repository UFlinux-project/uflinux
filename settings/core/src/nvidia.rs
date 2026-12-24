//! NVIDIA driver availability: the PCI scan that decides whether the open
//! kernel module can be offered on this machine at all.
//!
//! The open modules talk to the GPU through the GSP firmware, which only exists
//! from Turing onward, so a Maxwell, Pascal or Volta card has to stay on
//! nouveau. Check both the first Turing device ID and RPM Fusion's
//! denylist so legacy hardware stays on nouveau and newer IDs can work
//! without a Settings update. The PCI `rev` field is not consulted; no distribution uses
//! it for this, and it does not separate the generations.
use crate::*;
use std::{collections::BTreeSet, fs, path::Path};

/// Vendored denylist of pre-Turing NVIDIA PCI device ids, AGPL-3.0, shipped by
/// `uflinux-settings-system`.
pub const DENYLIST: &str = "/usr/share/uflinux/nvidia-noopen-pciids.txt";
pub const NVDRIVER_PCI_IDS: &str = "/usr/share/uflinux/nvdriver-pciids.txt";
/// NVIDIA's PCI vendor id, as sysfs reports it.
const VENDOR: u16 = 0x10de;

/// Reads the denylist, treating a missing or unreadable file as an empty one so
/// that a machine without the system package still reports its GPUs as
/// compatible rather than as broken.
pub fn read_denylist(path: &Path) -> BTreeSet<u16> {
    fs::read_to_string(path)
        .map(|text| parse_denylist(&text))
        .unwrap_or_default()
}

/// One lowercase four-digit device id per line. Blank lines, `#` comments
/// (including one trailing an id) and malformed lines are skipped, so a partly
/// written or hand-edited file still says something useful.
pub fn parse_denylist(text: &str) -> BTreeSet<u16> {
    text.lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .filter(|id| id.len() == 4 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .filter_map(|id| u16::from_str_radix(id, 16).ok())
        .collect()
}

/// Every NVIDIA card in the machine, read from sysfs and checked against the
/// shipped denylist. `sysfs` is the root of the sysfs tree so that a test can
/// point it at a directory of its own.
pub fn scan_pci(sysfs: &Path) -> Vec<NvidiaGpu> {
    scan(sysfs, &read_denylist(Path::new(DENYLIST)))
}

/// The same scan against a caller-supplied denylist.
pub fn scan(sysfs: &Path, denylist: &BTreeSet<u16>) -> Vec<NvidiaGpu> {
    let mut gpus = fs::read_dir(sysfs.join("bus/pci/devices"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let read = |name| {
                fs::read_to_string(path.join(name))
                    .ok()
                    .and_then(|text| hex_id(text.trim()))
            };
            if read("vendor")? != VENDOR
                || !fs::read_to_string(path.join("class"))
                    .ok()?
                    .starts_with("0x03")
            {
                return None;
            }
            let device = read("device")?;
            Some(NvidiaGpu {
                pci_address: entry.file_name().to_string_lossy().into_owned(),
                unlock: None,
                device_id: format!("{device:04x}"),
                // sysfs carries no human-readable name; the daemon fills this
                // in from the package database or lspci when it has one.
                name: None,
                // Turing starts at 1e00. Older legacy branches are absent from the list.
                open_compatible: (0x1e00..0xffff).contains(&device) && !denylist.contains(&device),
            })
        })
        .collect::<Vec<_>>();
    gpus.sort_by(|a, b| (&a.device_id, &a.pci_address).cmp(&(&b.device_id, &b.pci_address)));
    gpus
}

/// The 16-bit id a sysfs `vendor` or `device` attribute holds, as four
/// lowercase digits with the `0x` prefix removed.
fn hex_id(text: &str) -> Option<u16> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    if digits.len() != 4 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(digits, 16).ok()
}

/// True when nothing holds the driver back, i.e. every detected card works with
/// the open module. A machine with no NVIDIA GPU at all counts as compatible;
/// `Nvidia::available` is what says there was nothing to install a driver for.
pub fn all_compatible(gpus: &[NvidiaGpu]) -> bool {
    gpus.iter().all(|gpu| gpu.open_compatible)
}

pub fn nvdriver_compatible(gpus: &[NvidiaGpu], ids: &BTreeSet<u16>) -> bool {
    !gpus.is_empty()
        && gpus
            .iter()
            .all(|gpu| hex_id(&gpu.device_id).is_some_and(|id| ids.contains(&id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A device id NVIDIA has not used yet, so it must count as open-ready.
    const UNKNOWN: &str = "2d00";

    /// Builds `sysfs/bus/pci/devices/<slot>/{vendor,device}` for one card.
    fn fake_device(root: &Path, slot: &str, vendor: &str, device: &str) {
        let dir = root.join("bus/pci/devices").join(slot);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("class"), "0x030000\n").unwrap();
        fs::write(dir.join("vendor"), format!("{vendor}\n")).unwrap();
        fs::write(dir.join("device"), format!("{device}\n")).unwrap();
    }

    fn temp_sysfs(tag: &str) -> std::path::PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "uflinux-nvidia-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn denylist_files_ignore_comments_and_junk() {
        let text = "# a comment\n\n0000\n1340 # trailing comment\n  1b00  \n\
                    nope\n134\n12345\n0a0b\n";
        let denylist = parse_denylist(text);
        assert_eq!(
            denylist,
            BTreeSet::from([0x0000, 0x1340, 0x1b00, 0x0a0b]),
            "blank lines, comments and non-hex words are skipped, case and \
             surrounding spaces are tolerated"
        );
        assert!(parse_denylist("").is_empty());
    }

    #[test]
    fn a_missing_denylist_file_reads_as_empty() {
        assert!(read_denylist(Path::new("/nonexistent/uflinux/pciids")).is_empty());
    }

    #[test]
    fn the_shipped_denylist_only_holds_pre_turing_ids() {
        let denylist = read_denylist(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/nvidia-noopen-pciids.txt"),
        );
        assert!(denylist.len() > 100, "the vendored file should be complete");
        assert!(
            denylist.iter().all(|id| *id < 0x1e00),
            "Turing and newer ids must not be listed"
        );
        assert!(denylist.contains(&0x1b00), "GP102, a Pascal GTX 1080");
        assert!(denylist.contains(&0x17fd), "GV100, a Volta Tesla V100");
    }

    #[test]
    fn an_nvidia_card_is_found_and_an_unknown_id_is_compatible() {
        let root = temp_sysfs("found");
        fake_device(&root, "0000:01:00.0", "0x10de", &format!("0x{UNKNOWN}"));
        let gpus = scan_pci(&root);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            gpus,
            vec![NvidiaGpu {
                pci_address: "0000:01:00.0".into(),
                unlock: None,
                device_id: UNKNOWN.into(),
                name: None,
                open_compatible: true,
            }],
            "an id the denylist has never seen must default to compatible"
        );
        assert!(all_compatible(&gpus));
    }

    #[test]
    fn a_denylisted_card_is_reported_as_nouveau_only() {
        let root = temp_sysfs("denylisted");
        fake_device(&root, "0000:01:00.0", "0x10de", "0x1340");
        let denylist = parse_denylist("1340\n");
        let gpus = scan(&root, &denylist);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(gpus.len(), 1);
        assert!(!gpus[0].open_compatible);
        assert!(!all_compatible(&gpus));
    }

    #[test]
    fn cards_from_other_vendors_and_broken_entries_are_ignored() {
        let root = temp_sysfs("mixed");
        fake_device(&root, "0000:00:02.0", "0x8086", "0xa780");
        fake_device(&root, "0000:01:00.0", "0x10de", "0x1eb8");
        fake_device(&root, "0000:01:00.1", "0x10de", "0x10f8");
        fs::write(
            root.join("bus/pci/devices/0000:01:00.1/class"),
            "0x040300\n",
        )
        .unwrap();
        let broken = root.join("bus/pci/devices/0000:02:00.0");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("vendor"), "0x10de\n").unwrap();
        let gpus = scan(&root, &BTreeSet::new());
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(gpus.len(), 1, "only the NVIDIA card with both attributes");
        assert_eq!(gpus[0].device_id, "1eb8");
    }

    #[test]
    fn several_cards_are_returned_in_device_id_order() {
        let root = temp_sysfs("several");
        fake_device(&root, "0000:02:00.0", "0x10de", "0x2204");
        fake_device(&root, "0000:01:00.0", "0x10de", "0x1b00");
        let denylist = read_denylist(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/nvidia-noopen-pciids.txt"),
        );
        let gpus = scan(&root, &denylist);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            gpus.iter()
                .map(|gpu| (gpu.device_id.as_str(), gpu.open_compatible))
                .collect::<Vec<_>>(),
            vec![("1b00", false), ("2204", true)]
        );
        assert!(!all_compatible(&gpus));
    }

    #[test]
    fn nvdriver_has_its_own_eligibility_list() {
        let root = temp_sysfs("nvdriver");
        fake_device(&root, "0000:01:00.0", "0x10de", "0x17fd");
        fake_device(&root, "0000:02:00.0", "0x10de", "0x1cb3");
        fake_device(&root, "0000:03:00.0", "0x10de", "0x1dba");
        let ids = parse_denylist(include_str!("../../data/nvdriver-pciids.txt"));
        let gpus = scan_pci(&root);
        assert!(nvdriver_compatible(&gpus, &ids));
        assert!(!all_compatible(&gpus));
        fake_device(&root, "0000:04:00.0", "0x10de", "0x0fc0");
        assert!(!nvdriver_compatible(&scan_pci(&root), &ids));
        assert!(!nvdriver_compatible(&[], &ids));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_machine_without_nvidia_yields_nothing() {
        let root = temp_sysfs("empty");
        fs::create_dir_all(root.join("bus/pci/devices")).unwrap();
        assert!(scan_pci(&root).is_empty());
        fs::remove_dir_all(&root).unwrap();
        // A sysfs with no PCI bus at all is not an error either.
        let bare = temp_sysfs("bare");
        assert!(scan_pci(&bare).is_empty());
        fs::remove_dir_all(&bare).unwrap();
        assert!(all_compatible(&[]));
    }

    #[test]
    fn snapshots_without_an_nvidia_section_are_accepted() {
        // A daemon built before this page existed still sends no nvidia key.
        let mut value = serde_json::to_value(Snapshot::default()).unwrap();
        value.as_object_mut().unwrap().remove("nvidia");
        let snapshot = serde_json::from_value::<Snapshot>(value).unwrap();
        assert!(!snapshot.nvidia.available);
        assert!(!snapshot.nvidia.installed);
        assert!(snapshot.nvidia.open_compatible);
        assert!(snapshot.nvidia.gpus.is_empty());
    }
}
