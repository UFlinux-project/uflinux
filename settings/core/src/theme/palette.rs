//! Shared, data-only colors. Never insert a theme name or unparsed value into CSS.
use crate::{Result, files, mark};
use serde::{Deserialize, Serialize};
use std::path::Path;
pub const LOGIN: &str = "/etc/uflinux/sign-in-theme.json";
pub const ACCENTS: [(&str, u32); 9] = [
    ("blue", 0x3584e4),
    ("teal", 0x2190a4),
    ("green", 0x3a944a),
    ("yellow", 0xc88800),
    ("orange", 0xed5b00),
    ("red", 0xe62d42),
    ("pink", 0xd56199),
    ("purple", 0x9141ac),
    ("slate", 0x6f8396),
];
pub const NAMES: [&str; 11] = [
    "UFlinux",
    "Nord",
    "Catppuccin",
    "Gruvbox",
    "Rosé Pine",
    "Solarized",
    "Everforest",
    "Ten",
    "Eleven",
    "Gate",
    "Glass",
];
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color(pub u32);
impl From<Color> for String {
    fn from(c: Color) -> String {
        format!("#{:06x}", c.0)
    }
}
impl TryFrom<String> for Color {
    type Error = String;
    fn try_from(v: String) -> Result<Self> {
        v.strip_prefix('#')
            .filter(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .map(Self)
            .ok_or_else(|| mark("Use a color in #RRGGBB format.").into())
    }
}
impl Color {
    pub fn rgb(self) -> [f64; 3] {
        [16, 8, 0].map(|s| f64::from((self.0 >> s) & 255) / 255.)
    }
    fn luminance(self) -> f64 {
        let [r, g, b] = self.rgb().map(|x| {
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    fn contrast(self, other: Self) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    pub fn ink(self) -> Self {
        if self.luminance() > 0.179 {
            Self(0)
        } else {
            Self(0xffffff)
        }
    }
    pub fn nearest(self) -> usize {
        ACCENTS
            .iter()
            .enumerate()
            .min_by_key(|(_, (_, c))| {
                self.rgb()
                    .into_iter()
                    .zip(Color(*c).rgb())
                    .map(|(a, b)| ((a - b) * 255.).round() as i32)
                    .map(|d| d * d)
                    .sum::<i32>()
            })
            .unwrap()
            .0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    #[default]
    Follow,
    On,
    Off,
}
impl Policy {
    pub fn for_preset(id: u8) -> Self {
        if matches!(id, 8..=10) {
            Self::On
        } else {
            Self::Follow
        }
    }
}
fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    v == &T::default()
}

// Stable order in version 1 files. Sidebar retains its historical field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Window,
    Content,
    Header,
    Card,
    Taskbar,
    Start,
    Search,
    Quick,
    Menu,
    Dialog,
    Notification,
    Osd,
    Control,
    Overview,
    Login,
    Sidebar,
}
fn default_levels() -> [u8; 15] {
    [0, 0, 12, 0, 16, 16, 16, 16, 10, 0, 16, 16, 0, 4, 10]
}
fn legacy_levels(v: &[u8; 15]) -> bool {
    *v == default_levels()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Palette {
    #[serde(default = "default_levels", skip_serializing_if = "legacy_levels")]
    pub transparency: [u8; 15],
    #[serde(
        default = "default_sidebar_transparency",
        skip_serializing_if = "is_default_transparency"
    )]
    pub sidebar_transparency: u8,
    pub window: Color,
    pub text: Color,
    pub view: Color,
    pub sidebar: Color,
    pub header: Color,
    pub card: Color,
    pub accent: Color,
}
fn default_sidebar_transparency() -> u8 {
    20
}

fn is_default_transparency(value: &u8) -> bool {
    *value == default_sidebar_transparency()
}

impl Palette {
    pub fn level(self, role: Surface) -> u8 {
        if role == Surface::Sidebar {
            self.sidebar_transparency
        } else {
            self.transparency[role as usize]
        }
    }
    pub fn set_level(&mut self, role: Surface, value: u8) {
        if role == Surface::Sidebar {
            self.sidebar_transparency = value
        } else {
            self.transparency[role as usize] = value
        }
    }
    pub fn opacity(self, role: Surface) -> f64 {
        f64::from(100u8.saturating_sub(self.level(role))) / 100.
    }

    pub fn sidebar_opacity(self) -> f64 {
        f64::from(100u8.saturating_sub(self.sidebar_transparency)) / 100.
    }

    pub fn validate(self) -> Result<()> {
        if self.sidebar_transparency > 100 || self.transparency.iter().any(|&v| v > 100) {
            return Err(mark("Transparency must be between 0 and 100 percent.").into());
        }
        if [self.window, self.view, self.sidebar, self.header, self.card]
            .iter()
            .any(|c| self.text.contrast(*c) < 4.5)
        {
            return Err(mark("Text needs at least 4.5:1 contrast on every surface.").into());
        }
        Ok(())
    }
    pub fn link(self) -> Color {
        // Blend toward readable text until the standalone accent works on every surface.
        for step in 0..=20 {
            let mut rgb = 0;
            for (a, b) in self.accent.rgb().into_iter().zip(self.text.rgb()) {
                rgb = (rgb << 8) | ((a + (b - a) * step as f64 / 20.) * 255.).round() as u32;
            }
            if [self.window, self.view, self.header, self.sidebar, self.card]
                .iter()
                .all(|c| Color(rgb).contrast(*c) >= 4.5)
            {
                return Color(rgb);
            }
        }
        self.text
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Family {
    #[serde(default, skip_serializing_if = "is_default")]
    pub policy: Policy,
    #[serde(default, skip_serializing_if = "is_default")]
    pub base: u8,
    pub version: u8,
    pub name: String,
    pub light: Palette,
    pub dark: Palette,
}
impl Family {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1
            || self.name.trim().is_empty()
            || self.name.len() > 80
            || self.name.chars().any(char::is_control)
            || self.base as usize >= NAMES.len()
            || NAMES[..7].contains(&self.name.as_str())
        {
            return Err(mark("Choose a unique theme name and a version 1 palette.").into());
        }
        self.light.validate()?;
        self.dark.validate()
    }
    pub fn read(path: &Path) -> Result<Self> {
        let f: Self = read(path, 16384)?;
        f.validate()?;
        Ok(f)
    }
}
pub fn read<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    if f.metadata().is_ok_and(|m| m.is_file())
        && f.take(limit + 1).read_to_end(&mut data).is_ok()
        && data.len() as u64 <= limit
    {
        return serde_json::from_slice(&data).map_err(|e| e.to_string());
    }
    Err(mark("Invalid theme file").into())
}

pub fn preset(id: usize, dark: bool, accent: u8) -> Palette {
    // window, text, view, sidebar, header, card, accent
    let [window, text, view, sidebar, header, card, accent] = match (id, dark) {
        (1, false) => [
            0xeceff4, 0x2e3440, 0xf9fbff, 0xdde5ee, 0xe5e9f0, 0xffffff, 0x456990,
        ],
        (1, true) => [
            0x2e3440, 0xeceff4, 0x272d38, 0x353d4c, 0x3b4252, 0x414b5e, 0x88c0d0,
        ],
        (2, false) => [
            0xeff1f5, 0x4c4f69, 0xf9faff, 0xe6e9ef, 0xececf6, 0xffffff, 0x8839ef,
        ],
        (2, true) => [
            0x1e1e2e, 0xcdd6f4, 0x181825, 0x242438, 0x29293e, 0x313244, 0xcba6f7,
        ],
        (3, false) => [
            0xfbf1c7, 0x3c3836, 0xfff8de, 0xebdbb2, 0xf2e5bc, 0xfffbeb, 0xaf3a03,
        ],
        (3, true) => [
            0x282828, 0xebdbb2, 0x1d2021, 0x32302f, 0x383432, 0x3c3836, 0xfe8019,
        ],
        (4, false) => [
            0xfaf4ed, 0x514c67, 0xfffaf3, 0xf2e9e1, 0xf6ede8, 0xfffcf8, 0xb4637a,
        ],
        (4, true) => [
            0x191724, 0xe0def4, 0x151320, 0x1f1d2e, 0x242134, 0x29263b, 0xebbcba,
        ],
        (5, false) => [
            0xfdf6e3, 0x40585e, 0xfffaeb, 0xeee8d5, 0xf4eedc, 0xfffdf5, 0x007e77,
        ],
        (5, true) => [
            0x002b36, 0xc1d4d4, 0x00232c, 0x06333e, 0x073642, 0x103f49, 0x42c7b9,
        ],
        (6, false) => [
            0xf3f1df, 0x414e45, 0xfdfbed, 0xe6ead8, 0xeef0d9, 0xfffef5, 0x597832,
        ],
        (6, true) => [
            0x2d353b, 0xd3c6aa, 0x252d31, 0x303d3b, 0x343f40, 0x394549, 0xa7c080,
        ],
        (7, false) => [
            0xf2f2f2, 0x101010, 0xffffff, 0xe6e6e6, 0xffffff, 0xffffff, 0x0078d7,
        ],
        (7, true) => [
            0x202020, 0xffffff, 0x121212, 0x292929, 0x1f1f1f, 0x333333, 0x0078d7,
        ],
        (8, false) => [
            0xf3f3f3, 0x1a1a1a, 0xffffff, 0xe9eef6, 0xf5f7fc, 0xfdfdfd, 0x0067c0,
        ],
        (8, true) => [
            0x202020, 0xfafafa, 0x191919, 0x252831, 0x24262c, 0x2d2d2d, 0x60cdff,
        ],
        (9, false) => [
            0xf5f5f7, 0x1d1d1f, 0xffffff, 0xdbe3ee, 0xeff1f6, 0xfefeff, 0x007aff,
        ],
        (9, true) => [
            0x242428, 0xf5f5f7, 0x1c1c1e, 0x303540, 0x303036, 0x38383c, 0x0a84ff,
        ],
        (10, false) => [
            0xe0f3ff, 0x102336, 0xf2fbff, 0xc0e5f7, 0xe5faff, 0xfaffff, 0x007f9c,
        ],
        (10, true) => [
            0x102136, 0xeafaff, 0x0a1929, 0x1d394d, 0x244057, 0x28465c, 0x68e4ff,
        ],
        (_, false) => [
            0xfafafb,
            0x2e2e32,
            0xffffff,
            0xebebed,
            0xffffff,
            0xffffff,
            ACCENTS[usize::from(accent).min(8)].1,
        ],
        (_, true) => [
            0x222226,
            0xffffff,
            0x1d1d20,
            0x2e2e32,
            0x2e2e32,
            0x353539,
            ACCENTS[usize::from(accent).min(8)].1,
        ],
    }
    .map(Color);
    let (sidebar_transparency, transparency) = match id {
        7 => (15, [0, 0, 5, 0, 25, 15, 10, 15, 10, 0, 10, 15, 0, 10, 10]),
        8 => (20, [5, 0, 12, 5, 20, 18, 15, 20, 15, 5, 15, 20, 5, 15, 15]),
        9 => (
            35,
            [12, 5, 25, 12, 35, 28, 25, 30, 25, 15, 25, 30, 10, 25, 20],
        ),
        10 => (
            65,
            [45, 30, 55, 35, 70, 55, 50, 55, 50, 35, 45, 55, 25, 50, 35],
        ),
        _ => (default_sidebar_transparency(), default_levels()),
    };
    Palette {
        sidebar_transparency,
        transparency,
        window,
        text,
        view,
        sidebar,
        header,
        card,
        accent,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Choice {
    pub preset: u8,
    pub custom: Option<Family>,
    pub accent: u8,
    pub blur: bool,
}
impl Choice {
    pub fn base(&self) -> u8 {
        self.custom.as_ref().map_or(self.preset, |f| f.base)
    }
    pub fn policy(&self) -> Policy {
        self.custom
            .as_ref()
            .map_or_else(|| Policy::for_preset(self.preset), |f| f.policy)
    }
    pub fn transparent(&self, available: bool) -> bool {
        available
            && match self.policy() {
                Policy::Follow => self.blur,
                Policy::On => true,
                Policy::Off => false,
            }
    }
    pub fn effective(&self, high_contrast: bool) -> Self {
        if high_contrast {
            Self::default()
        } else {
            self.clone()
        }
    }
    pub fn validate(&self) -> Result<()> {
        if self.preset as usize >= NAMES.len() || self.accent >= 9 {
            return Err(mark("Unknown theme or accent").into());
        }
        if let Some(c) = &self.custom {
            c.validate()?
        }
        Ok(())
    }
    pub fn palette(&self, dark: bool) -> Palette {
        self.custom
            .as_ref()
            .map(|f| if dark { f.dark } else { f.light })
            .unwrap_or_else(|| preset(self.preset.into(), dark, self.accent))
    }
    pub fn stock(&self) -> bool {
        self.preset == 0 && self.custom.is_none()
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub choice: Choice,
    pub skip_flatpaks: bool,
    pub excluded: Vec<String>,
}
impl Preferences {
    pub fn validate(&self) -> Result<()> {
        if self.excluded.len() > 512 || self.excluded.iter().any(|s| !valid_app(s)) {
            return Err(mark("Invalid application selection").into());
        }
        self.choice.validate()
    }
    pub fn load() -> Self {
        read::<Self>(&files::config_dir().join("theme.json"), 160000)
            .ok()
            .filter(|v| v.validate().is_ok())
            .unwrap_or_default()
    }
}
pub fn valid_app(s: &str) -> bool {
    s.len() <= 255
        && s.split('.').count() >= 3
        && s.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Login {
    pub choice: Choice,
    pub light: bool,
}
impl Login {
    pub fn load() -> Self {
        read::<Self>(Path::new(LOGIN), 16384)
            .ok()
            .filter(|l| l.choice.validate().is_ok())
            .unwrap_or_default()
    }
}
pub fn accelerated() -> bool {
    std::env::var("UFLINUX_SOFTWARE_RENDERING").as_deref() == Ok("false")
        && std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var("GSK_RENDERER").as_deref() != Ok("cairo")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn themes_and_accents() {
        for (i, (_, rgb)) in ACCENTS.into_iter().enumerate() {
            assert_eq!(Color(rgb).nearest(), i);
        }
        for id in 0..NAMES.len() {
            for dark in [false, true] {
                let p = preset(id, dark, 0);
                p.validate()
                    .unwrap_or_else(|e| panic!("{} {dark}: {e}", NAMES[id]));
                assert!(p.link().contrast(p.window) >= 4.5);
                let choice = Choice {
                    preset: id as u8,
                    blur: true,
                    ..Default::default()
                };
                assert!(!choice.gtk_css(dark, false, true).contains("blur"));
                assert!(!choice.gtk_css(dark, true, false).contains("blur"));
                assert!(choice.gtk_css(dark, true, true).contains("blur"));
                if id != 0 {
                    assert!(choice.browser_css().contains(&String::from(p.window)))
                }
            }
        }
        assert_eq!(Choice::default().gtk_css(true, true, true), "");
    }

    #[test]
    fn contrast_suspends_colors_and_blur_without_resetting_preferences() {
        let choice = Choice {
            preset: 3,
            blur: true,
            ..Default::default()
        };
        let suspended = choice.effective(true);
        assert!(suspended.gtk_css(true, true, true).is_empty());
        assert!(suspended.browser_css().is_empty());
        assert_eq!(choice.effective(false), choice);
    }
    #[test]
    fn sidebar_transparency_round_trip_and_fallbacks() {
        let mut family = Family {
            base: 0,
            policy: Policy::Follow,
            name: "Dusk".into(),
            version: 1,
            light: preset(1, false, 0),
            dark: preset(1, true, 0),
        };
        let legacy = serde_json::to_string(&family).unwrap();
        assert!(!legacy.contains("sidebar_transparency"));
        let old: Family = serde_json::from_str(&legacy).unwrap();
        assert_eq!(old.light.sidebar_transparency, 20);
        family.light.sidebar_transparency = 0;
        family.dark.sidebar_transparency = 65;
        let json = serde_json::to_string(&family).unwrap();
        let choice = Choice {
            custom: Some(serde_json::from_str(&json).unwrap()),
            blur: true,
            ..Default::default()
        };
        choice.validate().unwrap();
        assert!(
            choice
                .gtk_css(true, true, true)
                .contains("@theme_bg_color), 0.35)")
        );
        assert!(
            choice
                .gtk_css(false, true, true)
                .contains("@theme_bg_color), 1.00)")
        );
        assert!(
            !choice
                .gtk_css(true, true, false)
                .contains("alpha(var(--sidebar-bg-color")
        );
        assert!(!choice.gtk_css(true, false, true).contains(".sidebar-pane"));
        assert!(
            !choice
                .effective(true)
                .gtk_css(true, true, true)
                .contains(".sidebar-pane")
        );
        family.dark.sidebar_transparency = 100;
        assert_eq!(family.dark.sidebar_opacity(), 0.);
        family.dark.sidebar_transparency = 101;
        assert!(family.validate().is_err());
    }

    #[test]
    fn forced_policies_and_levels() {
        for preset in 7..=10 {
            let mut choice = Choice {
                preset,
                ..Default::default()
            };
            assert_eq!(choice.transparent(true), preset != 7);
            assert!(!choice.transparent(false));
            assert!(!choice.effective(true).transparent(true));
            choice.blur = true;
            assert!(choice.transparent(true));
            assert!(!choice.gtk_css(true, true, false).contains("blur("));
        }
        let mut f = Family {
            version: 1,
            name: "Mist".into(),
            base: 10,
            policy: Policy::Off,
            light: preset(10, false, 0),
            dark: preset(10, true, 0),
        };
        for role in [
            Surface::Window,
            Surface::Content,
            Surface::Header,
            Surface::Card,
            Surface::Taskbar,
            Surface::Start,
            Surface::Search,
            Surface::Quick,
            Surface::Menu,
            Surface::Dialog,
            Surface::Notification,
            Surface::Osd,
            Surface::Control,
            Surface::Overview,
            Surface::Login,
            Surface::Sidebar,
        ] {
            f.light.set_level(role, 101);
            assert!(f.validate().is_err());
            f.light.set_level(role, 100);
            f.dark.set_level(role, 0);
        }
        f.validate().unwrap();
        let data = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<Family>(&data).unwrap(), f);
        let mut choice = Choice {
            custom: Some(f),
            blur: true,
            ..Default::default()
        };
        assert!(!choice.transparent(true));
        choice.custom.as_mut().unwrap().policy = Policy::On;
        choice.blur = false;
        assert!(
            choice
                .gtk_css(false, true, true)
                .contains("@theme_bg_color), 0.00)")
        );
        assert!(!choice.gtk_css(true, true, true).contains("blur("));
        assert!(choice.browser_chrome(true).contains("#e0f3ff00"));
        assert!(!choice.browser_css().contains("#e0f3ff00"));
    }
    #[test]
    fn split_headers_and_native_window_controls() {
        for preset in 7..=10 {
            let choice = Choice {
                preset,
                blur: true,
                ..Default::default()
            };
            for dark in [false, true] {
                let css = choice.gtk_css(dark, true, true);
                assert!(css.contains("--overview-bg-color:"));
                assert!(css.contains("--overview-fg-color:"));
                assert!(css.contains(
                    "taboverview > .overview { background-color: alpha(var(--overview-bg-color"
                ));
                assert!(!css.contains(".sidebar-pane > toolbarview > :not(.top-bar)"));
                for split in ["navigation-split-view", "overlay-split-view"] {
                    assert!(
                        css.contains(&format!("{split} > .sidebar-pane toolbarview > .top-bar"))
                    );
                    assert!(css.contains(&format!("{split} toolbarview > .top-bar headerbar")));
                }
                for selector in css.lines().filter(|line| line.contains("button:not(")) {
                    for class in ["close", "minimize", "maximize", "titlebutton"] {
                        assert!(selector.contains(&format!(":not(.{class})")));
                    }
                }
            }
        }
    }

    #[test]
    fn launcher_lists_share_the_popup_background() {
        let glass = Choice {
            preset: 10,
            ..Default::default()
        };
        for css in [
            glass.gtk_css(true, true, true),
            glass.live_css(false, true, false),
            Choice::default().live_css(true, true, true),
        ] {
            // GtkSettings can still have Glass loaded after switching to stock.
            assert!(css.contains(".view:not(:selected),"));
            let (_, lists) = css
                .split_once(".uflinux-start-menu listview.start-apps,")
                .unwrap();
            let rule = lists.split_once('}').unwrap().0;
            assert!(rule.contains("popover listview.view"));
            assert!(rule.contains("background: transparent; backdrop-filter: none;"));
            assert!(!rule.contains("row"));
        }
    }

    #[test]
    fn clock_history_and_calendar_share_one_surface() {
        for preset in 7..=10 {
            let choice = Choice {
                preset,
                blur: true,
                ..Default::default()
            };
            for dark in [false, true] {
                let css = choice.gtk_css(dark, true, true);
                assert!(!css.contains("alpha(white,"));
                assert!(css.contains(".uflinux-clock-card calendar.view"));
                let opacity = choice.palette(dark).opacity(Surface::Notification);
                assert!(css.contains(&format!("popover.uflinux-clock-popup > contents {{ background-color: alpha(var(--window-bg-color, @theme_bg_color), {opacity:.2})")));
                assert!(!css.contains(".uflinux-notification-card { background-color: alpha"));
            }
        }
    }

    #[test]
    fn theme_data_only() {
        let mut item = Family {
            base: 0,
            policy: Policy::Follow,
            version: 1,
            name: "Twilight".into(),
            light: preset(1, false, 0),
            dark: preset(1, true, 0),
        };
        let value = serde_json::to_string(&item).unwrap();
        assert_eq!(serde_json::from_str::<Family>(&value).unwrap(), item);
        assert!(serde_json::from_str::<Family>(&value.replace("#eceff4", "url(file)")).is_err());
        item.light.text = item.light.window;
        assert!(item.validate().is_err());
        assert!(!valid_app("../bad.path"));
        assert!(valid_app("org.example.Test"));
    }
}
