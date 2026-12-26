//! Preferences shared by the shell, Settings and the compositor.
use serde::{Deserialize, Serialize};

/// Keep the installer steps and Settings navigation aligned at large text sizes.
pub const SIDEBAR_MIN: f64 = 220.0;
pub const SIDEBAR_MAX: f64 = 280.0;
pub const COMPACT_WIDTH: &str = "max-width: 720sp";

/// GTK suppresses these stack transitions when animations are disabled.
pub const PAGE_TRANSITION_MS: u32 = 180;
/// Keep the workspace slide and the Mutter Overview effect on the same timeline.
pub const OVERVIEW_MS: u32 = 250;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowRule {
    pub app: String,
    pub title: String,
    pub output: String,
    pub workspace: u32,
    pub placement: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Desktop {
    pub layout: Layout,
    pub positions: Positions,
    pub move_resize: bool,
    pub search: u32,
    pub start_menu_search: bool,
    pub files: bool,
    pub hidden: bool,
    pub content: bool,
    pub overview: bool,
    pub show_desktop: bool,
    pub all_desktops: bool,
    pub dynamic: bool,
    pub hot_corner: bool,
    pub corner: u32,
    pub delay: u32,
    pub reduced_motion: u32,
    pub open: bool,
    pub close: bool,
    pub minimize: bool,
    pub slide: bool,
    pub spread: bool,
    pub popups: bool,
    pub animation_speed: u32,
    /// Compositor mode in Settings order (Adaptive, Mutter, Immediate).
    pub frame_scheduler: u32,
    pub prioritize: bool,
    pub window_rules: Vec<WindowRule>,
    pub shortcuts: std::collections::BTreeMap<String, String>,
}
impl Default for Desktop {
    fn default() -> Self {
        Self {
            layout: Layout::default(),
            positions: Positions::default(),
            move_resize: true,
            search: 0,
            start_menu_search: false,
            files: true,
            hidden: false,
            content: false,
            overview: true,
            show_desktop: true,
            all_desktops: false,
            dynamic: false,
            hot_corner: false,
            corner: 0,
            delay: 200,
            reduced_motion: 0,
            open: true,
            close: true,
            minimize: true,
            slide: true,
            spread: true,
            popups: true,
            animation_speed: 1,
            frame_scheduler: 0,
            prioritize: true,
            window_rules: Vec::new(),
            shortcuts: Default::default(),
        }
    }
}
impl Desktop {
    pub fn motion(&self) -> bool {
        if self.reduced_motion == 0
            && std::env::var("UFLINUX_SOFTWARE_RENDERING").as_deref() == Ok("true")
        {
            return false;
        }
        self.motion_for(&std::env::var("UFLINUX_RENDERER").unwrap_or_default())
    }
    fn motion_for(&self, renderer: &str) -> bool {
        let name = renderer.trim().to_ascii_lowercase();
        match self.reduced_motion {
            1 => false,
            2 => true,
            _ => {
                !name.is_empty()
                    && ![
                        "llvmpipe",
                        "softpipe",
                        "swrast",
                        "lavapipe",
                        "swiftshader",
                        "software",
                        "unknown",
                        "cpu",
                    ]
                    .iter()
                    .any(|v| name.contains(v))
            }
        }
    }
    pub fn validate(&self) -> crate::Result<()> {
        if self.positions.gate == Edge::Top
            || self.positions.ubuntu == Edge::Top
            || self.animation_speed > 2
            || self.frame_scheduler > 2
            || self.search > 2
            || self.reduced_motion > 2
            || self.corner > 3
            || self.delay > 1000
        {
            return Err(crate::mark("Invalid desktop preferences").into());
        }
        if self.window_rules.len() > 64
            || self.window_rules.iter().any(|r| {
                r.app.trim().is_empty()
                    || r.workspace > 32
                    || r.placement > 4
                    || [&r.app, &r.title, &r.output]
                        .iter()
                        .any(|v| v.len() > 256 || v.chars().any(char::is_control))
            })
        {
            return Err(crate::mark("Invalid window rule").into());
        }
        let mut used = std::collections::BTreeSet::new();
        for (action, key) in &self.shortcuts {
            if !matches!(
                action.as_str(),
                "overview"
                    | "show-desktop"
                    | "minimize"
                    | "snap"
                    | "uflinux-files"
                    | "uflinux-settings"
            ) || key.len() > 80
                || !key.starts_with('<')
                || key.chars().any(char::is_control)
                || !used.insert(key.to_lowercase())
            {
                return Err(crate::mark("Invalid or duplicate keyboard shortcut").into());
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn start_menu_search_is_opt_in() {
        let legacy: Desktop = serde_json::from_str(r#"{"search":1}"#).unwrap();
        assert!(!Desktop::default().start_menu_search);
        assert!(!legacy.start_menu_search);
        assert_eq!(legacy.search, 1);
        let enabled = Desktop {
            start_menu_search: true,
            ..legacy
        };
        let saved = serde_json::to_string(&enabled).unwrap();
        assert_eq!(serde_json::from_str::<Desktop>(&saved).unwrap(), enabled);
    }

    #[test]
    fn dynamic_desktops_are_opt_in() {
        let defaults: Desktop = serde_json::from_str("{}").unwrap();
        assert!(!defaults.dynamic);
        assert!(defaults.validate().is_ok());
        let saved: Desktop = serde_json::from_str(r#"{"dynamic":true}"#).unwrap();
        assert!(saved.dynamic);
    }

    #[test]
    fn rule_and_shortcut_validation() {
        let mut d = Desktop::default();
        d.window_rules.push(WindowRule {
            app: "org.example.Editor".into(),
            ..Default::default()
        });
        assert!(d.validate().is_ok());
        d.window_rules[0].workspace = 33;
        assert!(d.validate().is_err());
        d.window_rules.clear();
        d.shortcuts.insert("overview".into(), "<Super>z".into());
        d.shortcuts.insert("snap".into(), "<Super>Z".into());
        assert!(d.validate().is_err());
    }

    #[test]
    fn frame_scheduler_preferences() {
        let mut desktop: Desktop = serde_json::from_str("{}").unwrap();
        assert_eq!(desktop.frame_scheduler, 0);
        for mode in 0..=2 {
            desktop.frame_scheduler = mode;
            assert!(desktop.validate().is_ok());
            let saved = serde_json::to_string(&desktop).unwrap();
            assert_eq!(serde_json::from_str::<Desktop>(&saved).unwrap(), desktop);
        }
        desktop.frame_scheduler = 3;
        assert!(desktop.validate().is_err());
    }

    #[test]
    fn motion_policy() {
        let mut d: Desktop = serde_json::from_str("{}").unwrap();
        assert_eq!(d.reduced_motion, 0);
        assert!(d.motion_for("AMD Radeon"));
        assert!(d.validate().is_ok());
        d = serde_json::from_str(r#"{"reduced_motion":0}"#).unwrap();
        for r in [
            "",
            "unknown",
            "llvmpipe (LLVM)",
            "Zink (lavapipe)",
            "SwiftShader",
        ] {
            assert!(!d.motion_for(r))
        }
        for r in ["Mesa Intel UHD", "zink Vulkan NVIDIA", "AMD Radeon"] {
            assert!(d.motion_for(r))
        }
        d.reduced_motion = 1;
        assert!(!d.motion_for("AMD Radeon"));
        d.reduced_motion = 2;
        assert!(d.motion_for("software"));
        d.corner = 4;
        assert!(d.validate().is_err());
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    #[default]
    Uflinux,
    Eleven,
    Gate,
    Gnome,
    Ubuntu,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    #[default]
    Bottom,
    Left,
    Right,
    Top,
}
impl Edge {
    pub fn vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
    pub const ALL: [Self; 4] = [Self::Bottom, Self::Left, Self::Right, Self::Top];
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Positions {
    pub uflinux: Edge,
    pub eleven: Edge,
    pub gate: Edge,
    pub ubuntu: Edge,
    pub gate_hide: bool,
    pub ubuntu_hide: bool,
    pub gate_global_menu: bool,
    pub gnome_global_menu: bool,
}
impl Default for Positions {
    fn default() -> Self {
        Self {
            uflinux: Edge::Bottom,
            eleven: Edge::Bottom,
            gate: Edge::Bottom,
            ubuntu: Edge::Left,
            gate_hide: true,
            ubuntu_hide: false,
            gate_global_menu: true,
            gnome_global_menu: false,
        }
    }
}
impl Layout {
    pub const ALL: [Self; 5] = [
        Self::Uflinux,
        Self::Eleven,
        Self::Gate,
        Self::Gnome,
        Self::Ubuntu,
    ];
    pub fn name(self) -> &'static str {
        ["UFlinux", "Eleven", "Gate", "GNOME", "Ubuntu"][self as usize]
    }
    pub fn split(self) -> bool {
        matches!(self, Self::Gate | Self::Ubuntu | Self::Gnome)
    }
    pub fn dock(self) -> bool {
        matches!(self, Self::Gate | Self::Ubuntu)
    }
    pub fn dock_extent(self) -> i32 {
        if self == Self::Gate { 84 } else { 56 }
    }
    pub fn edge(self, p: Positions) -> Edge {
        match self {
            Self::Uflinux => p.uflinux,
            Self::Eleven => p.eleven,
            Self::Gate => p.gate,
            Self::Ubuntu => p.ubuntu,
            Self::Gnome => Edge::Top,
        }
    }
    pub fn global_menu(self, p: Positions) -> bool {
        match self {
            Self::Gate => p.gate_global_menu,
            Self::Gnome => p.gnome_global_menu,
            _ => false,
        }
    }
    pub fn auto_hide(self, p: Positions) -> bool {
        match self {
            Self::Gate => p.gate_hide,
            Self::Ubuntu => p.ubuntu_hide,
            _ => false,
        }
    }
}
impl Desktop {
    pub fn panel(&self) -> Edge {
        if self.layout.split() {
            Edge::Top
        } else {
            self.layout.edge(self.positions)
        }
    }
    pub fn insets(&self) -> [i32; 4] {
        let mut r = [0; 4];
        r[self.panel() as usize] = if self.panel().vertical() { 56 } else { 40 };
        if self.layout.dock() && !self.layout.auto_hide(self.positions) {
            r[self.layout.edge(self.positions) as usize] = self.layout.dock_extent()
        }
        r
    }
}
#[test]
fn layout_migration() {
    let mut d: Desktop = serde_json::from_str(r#"{"reduced_motion":1}"#).unwrap();
    assert_eq!(d.insets(), [40, 0, 0, 0]);
    assert!(!d.motion_for("GPU"));
    d.layout = Layout::Ubuntu;
    assert_eq!(d.insets(), [0, 56, 0, 40]);
    d.layout = Layout::Gate;
    assert_eq!(d.insets(), [0, 0, 0, 40]);
    assert!(Layout::Gate.global_menu(d.positions));
    assert!(!Layout::Gnome.global_menu(d.positions));
    d.positions.gnome_global_menu = true;
    d.positions.gate_global_menu = false;
    let saved: Desktop = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
    assert!(Layout::Gnome.global_menu(saved.positions));
    assert!(!Layout::Gate.global_menu(saved.positions));
    assert!(!Layout::Ubuntu.global_menu(saved.positions));
    d.positions.gate_hide = false;
    assert_eq!(d.insets(), [84, 0, 0, 40]);
    d.positions.gate = Edge::Top;
    assert!(d.validate().is_err());
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Personalization {
    pub layout: Layout,
    pub theme: u8,
    pub light: bool,
}
impl Personalization {
    pub fn valid(self) -> bool {
        (self.theme as usize) < crate::theme::NAMES.len()
    }
}
