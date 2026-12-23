use gio::prelude::*;

use crate::{files, model::Appearance};

pub const KEY: &str = "color-scheme";
pub const LIGHT: &str = "prefer-light";
pub const DARK: &str = "prefer-dark";

pub fn settings() -> Option<gio::Settings> {
    let schema =
        gio::SettingsSchemaSource::default()?.lookup("org.gnome.desktop.interface", true)?;
    schema
        .has_key(KEY)
        .then(|| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None))
}

pub fn effective(settings: Option<&gio::Settings>) -> &'static str {
    if settings.is_some_and(|settings| settings.string(KEY) == LIGHT) {
        LIGHT
    } else {
        DARK
    }
}

pub fn load_appearance(settings: Option<&gio::Settings>) -> Appearance {
    let path = files::config_dir().join("appearance.json");
    let mut appearance: Appearance = files::read_json(&path);
    let legacy = match appearance.color_scheme.as_str() {
        "force-light" | LIGHT => Some(LIGHT),
        "force-dark" | DARK => Some(DARK),
        _ => None,
    };
    if let (Some(settings), Some(legacy)) = (settings, legacy)
        && (settings.user_value(KEY).is_some() || settings.set_string(KEY, legacy).is_ok())
    {
        gio::Settings::sync();
        if let Err(error) = save_appearance(&appearance) {
            eprintln!("uflinux-settings: could not finish color scheme migration: {error}");
        }
    }
    appearance.color_scheme = effective(settings).into();
    appearance.text_scale = settings
        .filter(|s| {
            s.settings_schema()
                .is_some_and(|schema| schema.has_key("text-scaling-factor"))
        })
        .map_or(1.0, |s| s.double("text-scaling-factor"));
    appearance
}

pub fn save_appearance(appearance: &Appearance) -> crate::Result<()> {
    let mut stored = appearance.clone();
    // Text scaling belongs to GSettings, including custom values set by other clients.
    stored.text_scale = 1.0;
    stored.color_scheme = "default".into();
    files::save_json(&files::config_dir().join("appearance.json"), &stored, 0o600)
}

mod palette;
pub use palette::*;
mod styles;

pub fn flatpaks() -> crate::Result<Vec<String>> {
    flatpak_ids("--app")
}

pub fn gtk3_extensions_installed() -> bool {
    flatpak_ids("--runtime").is_ok_and(|ids| {
        [
            "org.gtk.Gtk3theme.adw-gtk3",
            "org.gtk.Gtk3theme.adw-gtk3-dark",
        ]
        .iter()
        .all(|theme| ids.iter().any(|id| id == theme))
    })
}

fn flatpak_ids(kind: &str) -> crate::Result<Vec<String>> {
    let result = std::process::Command::new("/usr/bin/flatpak")
        .args(["list", kind, "--columns=application"])
        .output()
        .map_err(|e| e.to_string())?;
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).to_string());
    }
    let mut ids = String::from_utf8_lossy(&result.stdout)
        .lines()
        .filter(|s| valid_app(s))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    ids.sort();
    ids.dedup();
    Ok(ids)
}
pub fn accent(settings: Option<&gio::Settings>) -> Option<u8> {
    let s = settings.filter(|s| {
        s.settings_schema()
            .is_some_and(|s| s.has_key("accent-color"))
    })?;
    let name = s.string("accent-color");
    ACCENTS
        .iter()
        .position(|(n, _)| *n == name.as_str())
        .map(|i| i as u8)
}
