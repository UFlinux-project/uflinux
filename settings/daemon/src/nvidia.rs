//! NVIDIA driver panel support.
//!
//! The daemon links nothing from the driver and never runs `apk`: the package
//! manager is the system service's business, and a session process that shelled
//! out to it would fork a solver for every panel refresh. What the daemon can
//! read for itself it reads for itself, so a machine with no NVIDIA card costs
//! one sysfs directory listing and nothing else, and a machine with a card costs
//! that listing, one small denylist, one few-hundred-kilobyte text file and one
//! line from `/proc/modules`.
//!
//! Everything that needs privilege or the package manager comes from exactly one
//! read-only round trip to the system service, wrapped in
//! `SystemAction::Nvidia` so that the nvidia polkit action, not the datetime
//! fallback, decides who may install or remove the driver. A failed round trip
//! keeps every cheap fact and only fills in `error`, mirroring
//! `daemon/src/printing.rs`.

use glib::variant::ToVariant;
use serde::Deserialize;
use serde_json::Value;
use settings_core::{
    Nvidia, NvidiaDriverSelection, NvidiaSystemAction, NvidiaUnlock, NvidiaUnlockStatus, Result,
    bus, nvidia::all_compatible,
};
use std::{collections::BTreeMap, fs, path::Path};

/// apk's installed database. World readable, plain text, one stanza per
/// package. Reading the whole file is cheaper than forking `apk info`.
const APK_DB: &str = "/lib/apk/db/installed";
/// The driver package. Its splits (`-libs`, `-utils`, ...) are separate
/// stanzas and are deliberately not matched: the meta package is what the page
/// installs and removes, and it is the only one that pins the kernel flavour.
const PACKAGE: &str = "uflinux-nvidia";
/// The kernel flavour that carries the open modules, i.e. the `nvidia` target
/// in `config/kernels.json`. Any other running kernel means a reboot.
const NVIDIA_FLAVOUR: &str = "nvidia";
/// Loaded-module marker: `/proc/modules` lists `nvidia` before its size, so a
/// line starting with `nvidia ` is the base module and not `nvidia_modeset`.
const MODULE: &str = "nvidia ";
/// Nothing in this tree writes the running kernel's flavour anywhere
/// (checked: `aports/`, `config/`, `scripts/`), so the daemon normally leaves
/// `kernel_flavour` empty and takes it from the helper's `Status` reply, which
/// can ask apk which package owns the running kernel. Read anyway, so that an
/// image that does drop the file works without a Settings change.
const FLAVOUR_FILE: &str = "/etc/uflinux/kernel-flavour";
/// sysfs root, passed to the core scan so a test can point it elsewhere.
const SYSFS: &str = "/sys";

/// The helper's reply to `Status {}`. Mirrored permissively the way `rdp.rs`
/// mirrors its broker: unknown fields are ignored and every field is optional,
/// so a helper that knows less (or more) than this build still leaves the panel
/// usable. A field the helper omits keeps the value the daemon read itself;
/// a field it reports is authoritative, because the helper is the only process
/// allowed to query apk.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Observed {
    installed: Option<bool>,
    driver_version: Option<String>,
    kernel_flavour: Option<String>,
    modules_loaded: Option<bool>,
    gpu_unlock: Option<NvidiaUnlock>,
    driver_selection: Option<NvidiaDriverSelection>,
    gpu_unlock_cards: BTreeMap<String, NvidiaUnlockStatus>,
    /// Optional human-readable card names keyed by the same four-digit device
    /// id sysfs reported; sysfs has no names and the helper may have lspci.
    gpus: Vec<ObservedGpu>,
    error: Option<String>,
}

/// One card name from the helper. Anything else about a card comes from sysfs.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ObservedGpu {
    device_id: String,
    name: Option<String>,
}

/// The driver is published for 64-bit x86 alone: the kernel repository builds
/// the `nvidia` flavour for `x86_64` only, and `aports/uflinux-nvidia` is
/// `arch="x86_64"`. The daemon is compiled for the machine it runs on, so this
/// is the honest answer to "can this computer ever take the driver", and it is
/// what makes the page report "not available" rather than offering an install
/// that cannot resolve on aarch64, ppc64le or riscv64.
const PUBLISHED: bool = cfg!(target_arch = "x86_64");

/// Builds the panel state. The privileged round trip only happens on a machine
/// that actually has an NVIDIA card, so an Intel-only laptop never pays for it.
pub async fn query(system: &gio::DBusConnection) -> Nvidia {
    let Ok(state) = gio::spawn_blocking(local_state).await else {
        return Nvidia::default();
    };
    if state.gpus.is_empty() && !state.installed && state.driver_selection.is_none() {
        return state;
    }
    match observe(system).await {
        Ok(observed) => apply(state, observed),
        Err(error) => Nvidia {
            error: Some(error),
            ..state
        },
    }
}

fn local_state() -> Nvidia {
    let gpus = settings_core::nvidia::scan_pci(Path::new(SYSFS));
    let version = |package| {
        std::fs::File::open(APK_DB)
            .ok()
            .and_then(|file| version_from(std::io::BufReader::new(file), package))
    };
    let nvdriver_version = version("uflinux-nvdriver");
    let version = version(PACKAGE);
    if gpus.is_empty() && version.is_none() && nvdriver_version.is_none() {
        // No card means nothing to install a driver for: report the default
        // "not installed, nothing detected" state without touching the bus.
        return Nvidia::default();
    }
    let driver_selection = nvdriver_version.map(|version| NvidiaDriverSelection {
        selected: settings_core::NvidiaDriver::Nvdriver,
        running: None,
        reboot_required: false,
        nvdriver_compatible: false,
        nvdriver_available: None,
        nvdriver_version: Some(version),
    });
    let open_compatible = all_compatible(&gpus);
    let mut state = Nvidia {
        available: PUBLISHED,
        installed: version.is_some(),
        driver_version: version,
        kernel_flavour: kernel_flavour(),
        gpus,
        open_compatible,
        modules_loaded: modules_loaded(),
        driver_selection,
        ..Default::default()
    };
    state.reboot_required = reboot_required(&state);
    state
}

/// Merges what the helper saw into the flags the daemon gathered itself, then
/// recomputes the one derived flag from the merged pair of facts.
fn apply(mut state: Nvidia, mut observed: Observed) -> Nvidia {
    let installed = observed.installed.unwrap_or(state.installed);
    state.installed = installed;
    // A helper that reports the package absent has by definition no version to
    // report, so an omitted or null `driver_version` then clears what the daemon
    // read from the package database rather than leaving a version on screen for
    // a package that is not installed.
    state.driver_version = observed
        .driver_version
        .or_else(|| installed.then_some(state.driver_version).flatten());
    state.kernel_flavour = observed.kernel_flavour.or(state.kernel_flavour);
    state.modules_loaded = observed.modules_loaded.unwrap_or(state.modules_loaded);
    state.gpu_unlock = observed.gpu_unlock;
    state.driver_selection = observed.driver_selection.or(state.driver_selection);
    for gpu in state.gpus.iter_mut() {
        gpu.unlock = observed.gpu_unlock_cards.remove(&gpu.pci_address);
        if gpu.name.is_none() {
            gpu.name = observed
                .gpus
                .iter()
                .find(|seen| seen.device_id == gpu.device_id)
                .and_then(|seen| seen.name.clone());
        }
    }
    state.error = observed.error;
    state.reboot_required = reboot_required(&state);
    state
}

/// The driver is only usable on the kernel that carries it, so the package and
/// the running kernel disagree whenever the package is there and the modules
/// are not in use. Covers both halves of the story: a fresh install on the
/// stock kernel and an install whose module failed to load.
fn reboot_required(state: &Nvidia) -> bool {
    state.installed
        && (!state.modules_loaded
            || state
                .kernel_flavour
                .as_ref()
                .is_some_and(|flavour| flavour != NVIDIA_FLAVOUR))
}

/// One read-only round trip to the helper.
async fn observe(system: &gio::DBusConnection) -> Result<Observed> {
    let value = crate::nvidia::system(system, &NvidiaSystemAction::Status {}).await?;
    serde_json::from_value(value)
        .map_err(|_| crate::mark("The NVIDIA helper reported an unreadable state").into())
}

/// Forwards one privileged verb and returns the helper's reply.
pub async fn system(system: &gio::DBusConnection, operation: &NvidiaSystemAction) -> Result<Value> {
    // The helper speaks SystemAction, so the nvidia verb travels inside the
    // wrapper variant that owns its own polkit action.
    let request = serde_json::to_string(&settings_core::SystemAction::Nvidia {
        nvidia: operation.clone(),
    })
    .map_err(|_| crate::mark("Cannot encode the NVIDIA operation"))?;
    let reply = bus::call_with_timeout(
        system,
        settings_core::SYSTEM_NAME,
        settings_core::SYSTEM_PATH,
        settings_core::SYSTEM_NAME,
        "Execute",
        Some(&(request,).to_variant()),
        bus::timeout_for_system(&settings_core::SystemAction::Nvidia {
            nvidia: operation.clone(),
        }),
    )
    .await?;
    let raw = reply
        .get::<(String,)>()
        .ok_or(crate::mark("Invalid NVIDIA system response"))?
        .0;
    serde_json::from_str(&raw).map_err(|_| crate::mark("Invalid NVIDIA system response").into())
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

/// The version of `package` in an apk installed database, or None.
///
/// The database is a run of stanzas separated by blank lines, each holding one
/// `P:` (name) line and one `V:` (version) line in that order. Only a stanza
/// whose `P:` matches exactly counts, so `uflinux-nvidia-libs` never answers for
/// the driver itself. A missing, truncated or unreadable database, and a
/// matching stanza with no version, all read as "not installed" rather than as
/// an error: the worst case is that the page offers an install that apk then
/// reports as already satisfied.
#[cfg(test)]
fn installed_version(database: &str, package: &str) -> Option<String> {
    version_from(database.as_bytes(), package)
}

fn version_from(mut reader: impl std::io::BufRead, package: &str) -> Option<String> {
    let mut line = String::new();
    let mut matched = false;
    let mut version = String::new();
    loop {
        line.clear();
        let end = reader.read_line(&mut line).ok()? == 0;
        if end || line.trim().is_empty() {
            if matched && !version.is_empty() {
                return Some(driver_version(&version)).filter(|value| !value.is_empty());
            }
            if end {
                return None;
            }
            matched = false;
            version.clear();
        } else if let Some(value) = line.strip_prefix("P:") {
            matched = value.trim() == package;
        } else if let Some(value) = line.strip_prefix("V:") {
            version.clear();
            version.push_str(value.trim());
        }
    }
}

/// Turns an apk version such as `580.105.08-r0` into the driver version the
/// page shows, `580.105.08`. apk forbids `-` inside a pkgver, so the only
/// hyphen is the one before the `-rN` package revision.
fn driver_version(apk_version: &str) -> String {
    match apk_version.split_once("-r") {
        Some((version, revision)) if revision.bytes().all(|byte| byte.is_ascii_digit()) => {
            version.to_string()
        }
        _ => apk_version.to_string(),
    }
}

/// The running kernel's flavour, when something recorded it.
fn kernel_flavour() -> Option<String> {
    let text = read(FLAVOUR_FILE);
    let flavour = text.trim();
    (!flavour.is_empty()).then(|| flavour.to_string())
}

/// True while the base module is in the running kernel.
fn modules_loaded() -> bool {
    read("/proc/modules")
        .lines()
        .any(|line| line.starts_with(MODULE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use settings_core::NvidiaGpu;

    /// A slice of a real database: several packages, the driver among them.
    const WITH_DRIVER: &str = "C:Q1abc\nP:alpine-baselayout\nV:3.7.2-r0\nA:x86_64\n\n\
C:Q2def\nP:uflinux-nvidia\nV:580.105.08-r0\nA:x86_64\no:uflinux-nvidia\n\n\
C:Q3ghi\nP:uflinux-nvidia-libs\nV:580.105.08-r0\nA:x86_64\n\n";

    #[test]
    fn the_driver_stanza_gives_the_driver_version() {
        assert_eq!(
            installed_version(WITH_DRIVER, PACKAGE).as_deref(),
            Some("580.105.08"),
            "the package revision is dropped, the split packages are ignored"
        );
    }

    #[test]
    fn a_database_without_the_package_reads_as_not_installed() {
        let database = WITH_DRIVER.replace("P:uflinux-nvidia\nV:580.105.08-r0\n", "");
        assert_eq!(installed_version(&database, PACKAGE), None);
        assert_eq!(installed_version("", PACKAGE), None);
        assert_eq!(installed_version("garbage\n\n\n", PACKAGE), None);
    }

    #[test]
    fn a_stanza_with_no_version_line_reads_as_not_installed() {
        let database = "C:Q2def\nP:uflinux-nvidia\nA:x86_64\n\n";
        assert_eq!(installed_version(database, PACKAGE), None);
        // An empty V: is the same answer, and must not show as an empty version.
        assert_eq!(
            installed_version("P:uflinux-nvidia\nV:\n\n", PACKAGE),
            None,
            "a half-written stanza must not report a blank driver version"
        );
    }

    #[test]
    fn a_split_package_alone_does_not_count_as_installed() {
        let database = "P:uflinux-nvidia-libs\nV:580.105.08-r0\n\n";
        assert_eq!(installed_version(database, PACKAGE), None);
    }

    #[test]
    fn a_version_without_a_revision_survives_the_parser() {
        let database = "P:uflinux-nvidia\nV:580.105.08\n\n";
        assert_eq!(
            installed_version(database, PACKAGE).as_deref(),
            Some("580.105.08")
        );
        assert_eq!(driver_version("580.105.08-rc1"), "580.105.08-rc1");
    }

    fn state(installed: bool, modules_loaded: bool, flavour: Option<&str>) -> Nvidia {
        Nvidia {
            available: true,
            installed,
            kernel_flavour: flavour.map(str::to_string),
            modules_loaded,
            ..Default::default()
        }
    }

    #[test]
    fn a_driver_running_on_its_own_kernel_needs_no_reboot() {
        assert!(!reboot_required(&state(true, true, Some(NVIDIA_FLAVOUR))));
    }

    #[test]
    fn an_installed_driver_that_is_not_loaded_asks_for_a_reboot() {
        assert!(reboot_required(&state(true, false, Some(NVIDIA_FLAVOUR))));
        assert!(reboot_required(&state(true, false, None)));
    }

    #[test]
    fn a_driver_on_the_stock_kernel_asks_for_a_reboot_even_when_loaded() {
        assert!(reboot_required(&state(true, true, Some("x86_64"))));
        // An unknown flavour must not be read as the nvidia one.
        assert!(reboot_required(&state(true, true, Some(""))));
    }

    #[test]
    fn an_absent_driver_never_asks_for_a_reboot() {
        assert!(!reboot_required(&state(false, false, Some("x86_64"))));
        assert!(!reboot_required(&Nvidia::default()));
    }

    #[test]
    fn a_helper_that_reports_nothing_keeps_the_cheap_facts() {
        let cheap = Nvidia {
            available: true,
            installed: true,
            driver_version: Some("580.105.08".into()),
            gpus: vec![NvidiaGpu {
                pci_address: String::new(),
                unlock: None,
                device_id: "2204".into(),
                name: None,
                open_compatible: true,
            }],
            open_compatible: true,
            modules_loaded: true,
            ..Default::default()
        };
        let observed: Observed = serde_json::from_value(serde_json::json!({})).unwrap();
        let merged = apply(cheap.clone(), observed);
        assert!(merged.installed);
        assert_eq!(merged.driver_version.as_deref(), Some("580.105.08"));
        assert!(merged.modules_loaded);
        assert!(!merged.reboot_required);
        assert!(merged.error.is_none());
    }

    #[test]
    fn a_helper_that_disagrees_wins_and_names_the_card() {
        let cheap = Nvidia {
            available: true,
            installed: true,
            driver_version: Some("580.105.08".into()),
            gpus: vec![NvidiaGpu {
                pci_address: String::new(),
                unlock: None,
                device_id: "2204".into(),
                name: None,
                open_compatible: true,
            }],
            open_compatible: true,
            modules_loaded: true,
            ..Default::default()
        };
        let observed: Observed = serde_json::from_value(serde_json::json!({
            "installed": false,
            "driver_version": null,
            "kernel_flavour": "x86_64",
            "modules_loaded": false,
            "gpus": [{"device_id": "2204", "name": "NVIDIA GeForce RTX 3060"}],
            "error": null,
        }))
        .unwrap();
        let merged = apply(cheap, observed);
        assert!(!merged.installed);
        assert_eq!(merged.driver_version, None);
        assert!(!merged.reboot_required, "nothing is installed");
        assert_eq!(
            merged.gpus[0].name.as_deref(),
            Some("NVIDIA GeForce RTX 3060"),
            "sysfs has no card names, so the helper's name is used"
        );
    }

    #[test]
    fn identical_cards_get_separate_unlock_results() {
        let first = NvidiaGpu {
            pci_address: "0000:01:00.0".into(),
            unlock: None,
            device_id: "2204".into(),
            name: None,
            open_compatible: true,
        };
        let second = NvidiaGpu {
            pci_address: "0000:02:00.0".into(),
            ..first.clone()
        };
        let observed = serde_json::from_value(serde_json::json!({
            "gpu_unlock": {"enabled": true, "reboot_required": false},
            "gpu_unlock_cards": {
                "0000:01:00.0": {"status": "working"},
                "0000:02:00.0": {"status": "error", "reason": "Firmware load failed"}
            }
        }))
        .unwrap();
        let state = apply(
            Nvidia {
                gpus: vec![first, second],
                ..Nvidia::default()
            },
            observed,
        );
        assert!(state.gpu_unlock.unwrap().enabled);
        assert_eq!(state.gpus[0].unlock, Some(NvidiaUnlockStatus::Working));
        assert!(matches!(
            state.gpus[1].unlock,
            Some(NvidiaUnlockStatus::Error { .. })
        ));
    }

    #[test]
    fn an_unknown_helper_reply_field_does_not_break_the_panel() {
        let observed: Observed = serde_json::from_value(serde_json::json!({
            "installed": true,
            "modules_loaded": false,
            "kernel_flavour": "nvidia",
            "future_field": {"anything": 1},
        }))
        .unwrap();
        let merged = apply(
            Nvidia {
                available: true,
                ..Default::default()
            },
            observed,
        );
        assert!(merged.installed);
        assert!(merged.reboot_required, "installed but not loaded");
    }

    #[test]
    fn the_nvidia_verb_travels_inside_the_system_action_wrapper() {
        let request = serde_json::to_string(&settings_core::SystemAction::Nvidia {
            nvidia: NvidiaSystemAction::Install {},
        })
        .unwrap();
        assert_eq!(
            request,
            r#"{"operation":"nvidia","nvidia":{"operation":"install"}}"#
        );
    }
}
