//! Preferences shared by the shell, Settings and the compositor.
use serde::{Deserialize, Serialize};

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
    pub prioritize: bool,
    pub window_rules: Vec<WindowRule>,
    pub shortcuts: std::collections::BTreeMap<String, String>,
}
impl Default for Desktop {
    fn default() -> Self {
        Self {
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
            reduced_motion: 1,
            open: true,
            close: true,
            minimize: true,
            slide: true,
            spread: true,
            popups: true,
            animation_speed: 1,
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
        if self.animation_speed > 2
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
    fn motion_policy() {
        let mut d: Desktop = serde_json::from_str("{}").unwrap();
        assert_eq!(d.reduced_motion, 1);
        assert!(!d.motion_for("AMD Radeon"));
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
