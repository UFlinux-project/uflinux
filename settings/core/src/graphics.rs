//! Per-application render preferences. No environment changes in the launcher.
use crate::files;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Preference {
    #[default]
    Automatic,
    PowerSaving,
    HighPerformance,
    Device {
        id: String,
        name: String,
    },
}
pub type Preferences = BTreeMap<String, Preference>;

pub fn path() -> PathBuf {
    files::config_dir().join("graphics.json")
}
pub fn load() -> Preferences {
    files::read_json(&path())
}
pub fn save(key: &str, choice: &Preference) -> Result<(), String> {
    let mut prefs: Preferences = match fs::read(path()) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Preferences::new(),
        Err(e) => return Err(e.to_string()),
    };
    if *choice == Preference::Automatic {
        prefs.remove(key);
    } else {
        prefs.insert(key.into(), choice.clone());
    }
    files::save_json(&path(), &prefs, 0o600)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Integrated,
    Discrete,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gpu {
    pub id: String,
    pub name: String,
    pub driver: String,
    pub kind: Kind,
}
impl Gpu {
    pub fn preference(&self) -> Preference {
        Preference::Device {
            id: self.id.clone(),
            name: self.name.clone(),
        }
    }
    fn targetable(&self, cards: &[Gpu]) -> bool {
        match self.driver.as_str() {
            "nvidia" => cards.iter().filter(|c| c.driver == "nvidia").count() == 1,
            "i915" | "xe" | "amdgpu" | "radeon" | "nouveau" => self.id.starts_with("pci-"),
            _ => false,
        }
    }
}

pub fn resolve<'a>(cards: &'a [Gpu], choice: &Preference) -> Option<&'a Gpu> {
    if cards.len() < 2 {
        return None;
    }
    cards.iter().find(|c| {
        c.targetable(cards)
            && match choice {
                Preference::Automatic => false,
                Preference::PowerSaving => c.kind == Kind::Integrated,
                Preference::HighPerformance => c.kind == Kind::Discrete,
                Preference::Device { id, .. } => c.id == *id,
            }
    })
}

pub fn choices(cards: &[Gpu]) -> Vec<Preference> {
    let mut options = vec![Preference::Automatic];
    for choice in [Preference::PowerSaving, Preference::HighPerformance] {
        if resolve(cards, &choice).is_some() {
            options.push(choice);
        }
    }
    if cards.len() > 1 {
        options.extend(
            cards
                .iter()
                .filter(|c| c.targetable(cards))
                .map(Gpu::preference),
        );
    }
    options
}

pub fn environment(cards: &[Gpu], choice: &Preference) -> Vec<String> {
    let Some(gpu) = resolve(cards, choice) else {
        return vec![];
    };
    if gpu.driver == "nvidia" {
        return [
            "__NV_PRIME_RENDER_OFFLOAD=1",
            "__GLX_VENDOR_LIBRARY_NAME=nvidia",
            "__VK_LAYER_NV_optimus=NVIDIA_only",
        ]
        .map(String::from)
        .to_vec();
    }
    let Some(address) = gpu.id.split('/').next() else {
        return vec![];
    };
    let mut vars = vec![format!("DRI_PRIME={address}")];
    if cards.iter().any(|g| g.driver == "nvidia") {
        vars.extend(
            [
                "__NV_PRIME_RENDER_OFFLOAD=0",
                "__GLX_VENDOR_LIBRARY_NAME=mesa",
                "__VK_LAYER_NV_optimus=non_NVIDIA_only",
            ]
            .map(String::from),
        );
    }
    vars
}

// Vulkan discovery is restricted to the Settings page. Launching and opening
// menus only read kernel metadata and the last known names and device types.
type Models = BTreeMap<String, (String, Kind)>;
fn cache() -> PathBuf {
    glib::user_cache_dir().join("uflinux/graphics-models.json")
}
fn models(text: &str) -> Models {
    let mut out = Models::new();
    for block in text.split("\nGPU").skip(1) {
        let field = |k: &str| {
            block
                .lines()
                .filter_map(|s| s.split_once('='))
                .find(|(key, _)| key.trim() == k)
                .map(|(_, v)| v.trim())
        };
        let (Some(v), Some(d), Some(name)) =
            (field("vendorID"), field("deviceID"), field("deviceName"))
        else {
            continue;
        };
        let kind = match field("deviceType") {
            Some("PHYSICAL_DEVICE_TYPE_DISCRETE_GPU" | "VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU") => {
                Kind::Discrete
            }
            Some(
                "PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU" | "VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU",
            ) => Kind::Integrated,
            _ => continue,
        };
        let key = format!(
            "{}:{}",
            v.trim_start_matches("0x"),
            d.trim_start_matches("0x")
        )
        .to_uppercase();
        out.insert(key, (name.to_owned(), kind));
    }
    out
}
pub fn probe() {
    // App catalogue updates should not wake a discrete GPU once identified.
    if devices().iter().all(|card| card.kind != Kind::Unknown) {
        return;
    }
    if let Ok(output) = std::process::Command::new("/usr/bin/timeout")
        .args(["5", "/usr/bin/vulkaninfo", "--summary"])
        .env("LC_ALL", "C")
        .output()
        && output.status.success()
    {
        let mut known: Models = files::read_json(&cache());
        known.extend(models(&String::from_utf8_lossy(&output.stdout)));
        let _ = files::save_json(&cache(), &known, 0o600);
    }
}
pub fn devices() -> Vec<Gpu> {
    scan(Path::new("/sys/class/drm"), &files::read_json(&cache()))
}
fn scan(root: &Path, known: &Models) -> Vec<Gpu> {
    let mut cards = Vec::new();
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if !name
            .to_string_lossy()
            .strip_prefix("renderD")
            .is_some_and(|s| s.parse::<u32>().is_ok())
        {
            continue;
        }
        let Ok(line) = fs::read_to_string(entry.path().join("device/uevent")) else {
            continue;
        };
        let field = |key: &str| line.lines().find_map(|s| s.strip_prefix(key));
        let Some(driver) = field("DRIVER=") else {
            continue;
        };
        if matches!(driver, "vkms" | "vgem" | "simple-framebuffer") {
            continue;
        }
        let model = field("PCI_ID=").unwrap_or("");
        let id = if let Some(bus) = field("PCI_SLOT_NAME=") {
            format!("pci-{}/{model}", bus.replace([':', '.'], "_"))
        } else {
            let Ok(path) = entry.path().join("device").canonicalize() else {
                continue;
            };
            path.display().to_string()
        };
        let (name, kind) = known.get(model).cloned().unwrap_or_else(|| {
            let vendor = match model.split(':').next() {
                Some("1002") => "AMD",
                Some("8086") => "Intel",
                Some("10DE") => "NVIDIA",
                _ => driver,
            };
            (format!("{vendor} {model}").trim().to_owned(), Kind::Unknown)
        });
        cards.push(Gpu {
            id,
            name,
            driver: driver.into(),
            kind,
        });
    }
    cards.sort_by(|a, b| a.id.cmp(&b.id));
    cards.dedup_by(|a, b| a.id == b.id);
    let names: Vec<_> = cards.iter().map(|c| c.name.clone()).collect();
    for card in &mut cards {
        if names.iter().filter(|name| **name == card.name).count() > 1 {
            let address = card.id.split('/').next().unwrap_or_default();
            card.name.push_str(&format!(" ({address})"));
        }
    }
    cards
}

pub fn app_key(id: &str, path: &Path, flatpak: Option<&str>) -> String {
    match flatpak {
        Some(app) => {
            let scope = if path.starts_with(glib::user_data_dir()) {
                "user"
            } else {
                "system"
            };
            format!("flatpak:{scope}:{app}")
        }
        None => format!("native:{id}"),
    }
}

pub const LAUNCHER: &str = "/usr/libexec/uflinux-workload";

pub fn managed() -> bool {
    std::env::var("UFLINUX_COMPOSITOR").as_deref() == Ok("mutter") && Path::new(LAUNCHER).is_file()
}

// Return a temporary desktop entry. GIO still expands URI, icon and file
// placeholders and handles activation tokens. The installed entry is untouched.
pub fn entry(file: &Path, id: &str) -> Option<glib::KeyFile> {
    let group = managed();
    if !group && !path().exists() {
        return None;
    }
    const MAIN: &str = "Desktop Entry";
    let key = glib::KeyFile::new();
    key.load_from_file(file, glib::KeyFileFlags::KEEP_TRANSLATIONS)
        .ok()?;
    let flatpak = key.string(MAIN, "X-Flatpak").ok();
    let vars = load()
        .get(&app_key(id, file, flatpak.as_deref()))
        .filter(|choice| **choice != Preference::Automatic)
        .map(|choice| environment(&devices(), choice))
        .unwrap_or_default();
    rewrite(&key, file, &vars, flatpak.is_some(), group).then_some(key)
}

fn rewrite(
    key: &glib::KeyFile,
    path: &Path,
    vars: &[String],
    flatpak: bool,
    group_apps: bool,
) -> bool {
    // Bus activation has no direct child. Preserve it unless a GPU
    // preference already requires an explicit Exec launch.
    if vars.is_empty()
        && (!group_apps
            || key
                .boolean("Desktop Entry", "DBusActivatable")
                .unwrap_or(false))
    {
        return false;
    }
    let mut modified = false;
    for group in key
        .groups()
        .iter()
        .filter(|s| s.as_str() == "Desktop Entry" || s.starts_with("Desktop Action "))
    {
        let Ok(exec) = key.string(group, "Exec") else {
            continue;
        };
        let command = if vars.is_empty() {
            exec.to_string()
        } else if flatpak {
            let Some((head, args)) = exec.split_once(" run ") else {
                continue;
            };
            if !matches!(head, "/usr/bin/flatpak" | "flatpak") {
                continue;
            }
            let flags = vars
                .iter()
                .map(|v| format!("--env={v}"))
                .collect::<Vec<_>>()
                .join(" ");
            // Flatpak exports may omit the installation. Preserve explicit
            // selectors and disambiguate a user and system copy of the same ID.
            let scope = if args
                .split_ascii_whitespace()
                .take_while(|s| s.starts_with('-'))
                .any(|s| matches!(s, "--system" | "--user") || s.starts_with("--installation="))
            {
                ""
            } else if path.starts_with(glib::user_data_dir().join("flatpak/exports")) {
                "--user "
            } else if path.starts_with("/var/lib/flatpak/exports") {
                "--system "
            } else {
                ""
            };
            format!("{head} run {scope}{flags} {args}")
        } else {
            format!("/usr/bin/env {} {exec}", vars.join(" "))
        };
        let command = command.replace(
            "%k",
            &glib::shell_quote(path).to_string_lossy().replace('%', "%%"),
        );
        let command = if group_apps {
            format!("{LAUNCHER} app {command}")
        } else {
            command
        };
        key.set_string(group, "Exec", &command);
        modified |= group.as_str() == "Desktop Entry";
    }
    if modified && !vars.is_empty() {
        key.set_boolean("Desktop Entry", "DBusActivatable", false);
        key.set_boolean("Desktop Entry", "PrefersNonDefaultGPU", false);
    }
    modified
}

#[cfg(test)]
mod tests {
    use super::*;
    fn card(index: u8, driver: &str, kind: Kind) -> Gpu {
        Gpu {
            id: format!("pci-0000_{index:02}_00_0/1002:1234"),
            name: format!("Card {index}"),
            kind,
            driver: driver.into(),
        }
    }
    #[test]
    fn hybrid() {
        for driver in ["i915", "xe", "amdgpu"] {
            let cards = [
                card(0, driver, Kind::Integrated),
                card(1, "amdgpu", Kind::Discrete),
            ];
            assert_eq!(
                environment(&cards, &Preference::PowerSaving),
                ["DRI_PRIME=pci-0000_00_00_0"]
            );
            assert_eq!(
                environment(&cards, &Preference::HighPerformance),
                ["DRI_PRIME=pci-0000_01_00_0"]
            );
            assert!(environment(&cards, &Preference::Automatic).is_empty());
            assert!(environment(&cards[..1], &cards[1].preference()).is_empty());
            let mut nv = cards.to_vec();
            nv[1].driver = "nvidia".into();
            assert!(
                environment(&nv, &Preference::HighPerformance)
                    .contains(&"__NV_PRIME_RENDER_OFFLOAD=1".to_string())
            );
            assert!(
                environment(&nv, &Preference::PowerSaving)
                    .contains(&"__NV_PRIME_RENDER_OFFLOAD=0".to_string())
            );
            nv.push(card(2, "nvidia", Kind::Discrete));
            assert!(resolve(&nv, &nv[1].preference()).is_none());
        }
    }
    #[test]
    fn reconnect() {
        let mut cards = vec![
            card(0, "amdgpu", Kind::Unknown),
            card(1, "amdgpu", Kind::Discrete),
        ];
        let egpu = card(2, "radeon", Kind::Discrete);
        let pref = egpu.preference();
        let data = serde_json::to_string(&pref).unwrap();
        assert_eq!(serde_json::from_str::<Preference>(&data).unwrap(), pref);
        assert!(resolve(&cards, &pref).is_none());
        assert!(resolve(&cards, &Preference::PowerSaving).is_none());
        cards.push(egpu);
        assert_eq!(resolve(&cards, &pref), cards.last());
        assert_eq!(choices(&cards[..1]), [Preference::Automatic]);
    }
    #[test]
    fn distinct_sources() {
        let name = "org.test.App";
        let user = glib::user_data_dir().join("flatpak/exports/share/applications/foo.desktop");
        let system = Path::new("/var/lib/flatpak/exports/share/applications/foo.desktop");
        assert_eq!(app_key("foo.desktop", system, None), "native:foo.desktop");
        assert_eq!(
            app_key("foo.desktop", system, Some(name)),
            "flatpak:system:org.test.App"
        );
        assert_eq!(
            app_key("foo.desktop", &user, Some(name)),
            "flatpak:user:org.test.App"
        );
    }
    #[test]
    fn direct_launch_groups_actions_and_preserves_fields() {
        let entry = glib::KeyFile::new();
        let path = Path::new("/usr/share/applications/Test App.desktop");
        entry.set_string("Desktop Entry", "Exec", "editor %k %U");
        entry.set_string("Desktop Action new-window", "Exec", "editor --new %F");
        entry.set_boolean("Desktop Entry", "PrefersNonDefaultGPU", true);
        assert!(!rewrite(&entry, path, &[], false, false));
        assert!(rewrite(&entry, path, &[], false, true));
        assert_eq!(
            entry.string("Desktop Entry", "Exec").unwrap().as_str(),
            "/usr/libexec/uflinux-workload app editor '/usr/share/applications/Test App.desktop' %U"
        );
        assert_eq!(
            entry
                .string("Desktop Action new-window", "Exec")
                .unwrap()
                .as_str(),
            "/usr/libexec/uflinux-workload app editor --new %F"
        );
        assert!(
            entry
                .boolean("Desktop Entry", "PrefersNonDefaultGPU")
                .unwrap()
        );
    }

    #[test]
    fn desktop_entry() {
        let entry = glib::KeyFile::new();
        let path = Path::new("/usr/share/applications/Editor.desktop");
        let data = "[Desktop Entry]\nDBusActivatable=true\nExec=editor --open %U\n[Desktop Action new-window]\nExec=editor --new %F";
        entry
            .load_from_data(data, glib::KeyFileFlags::NONE)
            .unwrap();
        assert!(!rewrite(&entry, path, &[], false, true));
        let env = vec!["DRI_PRIME=pci-0000_01_00_0".into()];
        assert!(rewrite(&entry, path, &env, false, false));
        assert_eq!(
            entry.string("Desktop Entry", "Exec").unwrap().as_str(),
            "/usr/bin/env DRI_PRIME=pci-0000_01_00_0 editor --open %U"
        );
        assert!(
            entry
                .string("Desktop Action new-window", "Exec")
                .unwrap()
                .ends_with("editor --new %F")
        );
        assert!(!entry.boolean("Desktop Entry", "DBusActivatable").unwrap());
        entry.set_string(
            "Desktop Entry",
            "Exec",
            "/usr/bin/flatpak run --branch=beta --arch=x86_64 org.test.App @@u %U @@",
        );
        assert!(rewrite(&entry, path, &env, true, false));
        assert_eq!(
            entry.string("Desktop Entry", "Exec").unwrap().as_str(),
            "/usr/bin/flatpak run --env=DRI_PRIME=pci-0000_01_00_0 --branch=beta --arch=x86_64 org.test.App @@u %U @@"
        );
    }
    #[test]
    fn flatpak_export_scope() {
        let path = glib::user_data_dir().join("flatpak/exports/share/applications/Editor.desktop");
        let entry = glib::KeyFile::new();
        entry.set_string(
            "Desktop Entry",
            "Exec",
            "flatpak run --branch=stable org.test.App %U",
        );
        assert!(rewrite(
            &entry,
            &path,
            &["DRI_PRIME=pci-0000_01_00_0".into()],
            true,
            false
        ));
        assert_eq!(
            entry.string("Desktop Entry", "Exec").unwrap().as_str(),
            "flatpak run --user --env=DRI_PRIME=pci-0000_01_00_0 --branch=stable org.test.App %U"
        );
    }
    #[test]
    fn inventory() {
        let summary = "Devices:\nGPU0:\n vendorID = 0x1002\n deviceID = 0x744c\n deviceType = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU\n deviceName = AMD Radeon\nGPU1:\n vendorID = 0x10005\n deviceID = 0x0000\n deviceType = PHYSICAL_DEVICE_TYPE_CPU\n deviceName = llvmpipe";
        let map = models(summary);
        assert_eq!(map.len(), 1);
        let root =
            std::env::temp_dir().join(format!("uflinux-graphics-{}", glib::uuid_string_random()));
        fs::create_dir(&root).unwrap();
        let node = root.join("renderD128/device");
        fs::create_dir_all(&node).unwrap();
        fs::write(
            node.join("uevent"),
            "DRIVER=amdgpu\nPCI_SLOT_NAME=0000:03:00.0\nPCI_ID=1002:744C\n",
        )
        .unwrap();
        let before = scan(&root, &map);
        assert_eq!(before[0].kind, Kind::Discrete);
        fs::rename(root.join("renderD128"), root.join("renderD129")).unwrap();
        assert_eq!(scan(&root, &map), before);
        fs::remove_dir_all(root).unwrap();
    }
}
