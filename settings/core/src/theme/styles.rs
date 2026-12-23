use super::{Choice, Color, Palette};
use std::fmt::Write;

impl Palette {
    fn roles(self, stock: bool) -> Vec<(&'static str, Color)> {
        let mut roles = vec![
            ("accent-bg-color", self.accent),
            (
                "accent-fg-color",
                if stock {
                    Color(0xffffff)
                } else {
                    self.accent.ink()
                },
            ),
            ("accent-color", self.link()),
        ];
        if !stock {
            // Keep standalone status labels legible against every custom surface.
            for (base, role, background, foreground) in [
                (
                    0x26a269,
                    "success-color",
                    "success-bg-color",
                    "success-fg-color",
                ),
                (
                    0xe5a50a,
                    "warning-color",
                    "warning-bg-color",
                    "warning-fg-color",
                ),
                (0xc01c28, "error-color", "error-bg-color", "error-fg-color"),
                (
                    0xc01c28,
                    "destructive-color",
                    "destructive-bg-color",
                    "destructive-fg-color",
                ),
            ] {
                let accent = Color(base);
                roles.extend([
                    (role, Palette { accent, ..self }.link()),
                    (background, accent),
                    (foreground, accent.ink()),
                ]);
            }
            roles.extend([
                ("window-bg-color", self.window),
                ("window-fg-color", self.text),
                ("view-bg-color", self.view),
                ("view-fg-color", self.text),
                ("headerbar-bg-color", self.header),
                ("headerbar-fg-color", self.text),
                ("headerbar-backdrop-color", self.window),
                ("sidebar-bg-color", self.sidebar),
                ("sidebar-fg-color", self.text),
                ("sidebar-backdrop-color", self.window),
                ("secondary-sidebar-bg-color", self.header),
                ("secondary-sidebar-fg-color", self.text),
                ("card-bg-color", self.card),
                ("card-fg-color", self.text),
                ("dialog-bg-color", self.window),
                ("dialog-fg-color", self.text),
                ("popover-bg-color", self.card),
                ("popover-fg-color", self.text),
                ("thumbnail-bg-color", self.card),
                ("thumbnail-fg-color", self.text),
            ]);
        }
        roles
    }
}
impl Choice {
    pub fn gtk_css(&self, dark: bool, gtk4: bool, glass: bool) -> String {
        self.style(dark, gtk4, glass, false)
    }

    /// Mask a palette already loaded by GtkSettings when the process started.
    pub fn live_css(&self, dark: bool, glass: bool, mask: bool) -> String {
        self.style(dark, true, glass, mask)
    }

    fn style(&self, dark: bool, gtk4: bool, glass: bool, mask: bool) -> String {
        let mut css = String::new();
        if mask || !self.stock() || self.accent != 0 {
            let p = self.palette(dark);
            let mut vars = String::new();
            for (name, c) in p.roles(self.stock() && !mask) {
                writeln!(
                    css,
                    "@define-color {} {};",
                    name.replace('-', "_"),
                    String::from(c)
                )
                .unwrap();
                if gtk4 {
                    writeln!(vars, "  --{name}: {};", String::from(c)).unwrap();
                }
            }
            css.push_str("@define-color theme_selected_bg_color @accent_bg_color;\n@define-color theme_selected_fg_color @accent_fg_color;\n");
            if !self.stock() || mask {
                css.push_str("@define-color theme_bg_color @window_bg_color;\n@define-color theme_fg_color @window_fg_color;\n@define-color theme_base_color @view_bg_color;\n@define-color theme_text_color @view_fg_color;\n");
            }
            if gtk4 {
                writeln!(
                    css,
                    "@media not (prefers-contrast: more) {{ :root {{\n{vars}}} }}"
                )
                .unwrap();
            }
        }
        if gtk4 && glass && self.blur {
            // GTK 4.24 maps background blur nodes to ext-background-effect.
            // Keep the content area opaque, including documents and web views.
            css.push_str("@media not (prefers-contrast: more) { popover > contents { background-color: alpha(var(--popover-bg-color, @theme_bg_color), .90); backdrop-filter: blur(12px); }
headerbar:not(.flat) { background-color: alpha(var(--headerbar-bg-color, @theme_bg_color), .88); backdrop-filter: blur(12px); } }\n");
        }
        css
    }
    pub fn browser_css(&self) -> String {
        let mut css = String::new();
        if self.stock() && self.accent == 0 {
            return css;
        }
        for dark in [false, true] {
            let p = self.palette(dark);
            writeln!(
                css,
                "@media (prefers-color-scheme: {}) {{ :root, :root:not([lwtheme]) {{",
                if dark { "dark" } else { "light" }
            )
            .unwrap();
            let mut vars = vec![
                ("accent-bg", p.accent),
                ("accent", p.link()),
                (
                    "accent-fg",
                    if self.stock() {
                        Color(0xffffff)
                    } else {
                        p.accent.ink()
                    },
                ),
            ];
            if !self.stock() {
                vars.extend([
                    ("window-background", p.window),
                    ("window-color", p.text),
                    ("view-background", p.view),
                    ("view-color", p.text),
                    ("sidebar-background", p.sidebar),
                    ("secondary-sidebar-background", p.header),
                    ("headerbar-background", p.header),
                    ("toolbar-background", p.header),
                    ("toolbar-icon-fill", p.text),
                    ("entry-background", p.view),
                    ("entry-color", p.text),
                    ("card-background", p.card),
                    ("menu-background", p.card),
                    ("menu-color", p.text),
                    ("tabbar-background", p.sidebar),
                    ("tabbar-tab-active-background", p.card),
                ]);
            }
            for (key, col) in vars {
                writeln!(css, "--gnome-{key}: {} !important;", String::from(col)).unwrap()
            }
            css.push_str("} }\n");
        }
        css
    }
}
