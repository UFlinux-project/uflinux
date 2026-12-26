use crate::Result;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Empty preference means "$XDG_PICTURES_DIR/Screenshots", falling back to
/// "$HOME/Pictures/Screenshots" when the user dir is not configured.
pub fn screenshot_dir(configured: &str) -> PathBuf {
    if !configured.is_empty() {
        return PathBuf::from(configured);
    }
    glib::user_special_dir(glib::UserDirectory::Pictures)
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| glib::home_dir().join("Pictures"))
        .join("Screenshots")
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        })
        .join("uflinux")
}
pub fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
/// Same-directory, no-follow temporary file; readers see complete old or new data.
pub fn atomic(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    atomic_checked(path, data, mode, || Ok(()))
}

/// Run the caller's final validation after syncing the temporary file,
/// immediately before replacing the destination.
pub fn atomic_checked(
    path: &Path,
    data: &[u8],
    mode: u32,
    validate: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let parent = path
        .parent()
        .ok_or(crate::mark("Missing parent directory"))?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temporary = parent.join(format!(".uflinux-{}-{}", std::process::id(), unique()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temporary)
            .map_err(|e| e.to_string())?;
        file.write_all(data)
            .and_then(|_| file.sync_all())
            .map_err(|e| e.to_string())?;
        file.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|e| e.to_string())?;
        validate()?;
        fs::rename(&temporary, path).map_err(|e| e.to_string())?;
        fs::File::open(parent)
            .and_then(|d| d.sync_all())
            .map_err(|e| e.to_string())
    })();
    let _ = fs::remove_file(temporary);
    result
}
pub fn save_json(path: &Path, value: &impl serde::Serialize, mode: u32) -> Result<()> {
    atomic(
        path,
        &serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?,
        mode,
    )
}
pub fn unique() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod preview_tests {
    #[test]
    fn solid_background_overrides_inherited_wallpaper_for_one_output() {
        let mut appearance = crate::model::Appearance::default();
        appearance
            .solid_backgrounds
            .insert("DP-1".into(), "#804020".into());
        assert_eq!(appearance.background("DP-1").1, "#804020");
        assert!(appearance.background("DP-1").0.is_none());
        assert!(appearance.background("DP-2").0.is_some());

        let wallpaper = appearance.wallpapers.pop().unwrap();
        appearance
            .solid_backgrounds
            .insert("*".into(), "#401080".into());
        appearance.wallpapers.push(crate::model::Wallpaper {
            output: "DP-2".into(),
            ..wallpaper
        });
        assert_eq!(appearance.background("DP-3").1, "#401080");
        assert!(appearance.background("DP-2").0.is_some());
    }

    #[test]
    fn existing_appearance_defaults_previews_on() {
        let appearance: crate::model::Appearance =
            serde_json::from_str(r##"{"wallpapers":[],"color":"#000000"}"##).unwrap();
        assert!(appearance.window_previews);
    }
}
